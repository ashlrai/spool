"""Reads what is left of a plan from the tool's own screen.

Usage: python3 -I screen_usage.py grok|devin --map weekly=WINDOW [--host NAME]

Grok Build and Devin CLI tell their weekly limit nowhere else. This starts the tool in
a terminal of its own, waits for the limit and ends it. In Grok it types /usage. It
types nothing else, answers no question, starts no job and works in no folder of yours.
Devin starts in the empty folder that it trusts, ~/spool-home/devin or --folder. With
--host all this happens on that computer, with the ssh of this one.

It prints one observation for `collectors` in pool.json. With exit code 75 it prints why
it has none, and the last one counts until it is too old.
"""
import argparse
from datetime import datetime, timedelta
import errno
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import shlex
import shutil
import signal
import struct
import subprocess
import sys
import termios
import time

ROWS, COLUMNS = 50, 150
SECONDS = 25
# So long a page has to ask for a sign-in. One with earlier sessions can still be on its way.
ASKING = 3
SSH = ["ssh", "-T", "-oBatchMode=yes", "-oForwardAgent=no", "-oStrictHostKeyChecking=yes", "-oConnectTimeout=8", "-oControlMaster=no", "--"]
PATHS = 'PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"'
QUIET = {"GROK_SHARED_DAEMON": "0", "GROK_DISABLE_AUTOUPDATER": "1", "GROK_CLAUDE_HOOKS_ENABLED": "0",
         "GROK_CURSOR_HOOKS_ENABLED": "0", "GROK_CLAUDE_MCPS_ENABLED": "0", "GROK_CURSOR_MCPS_ENABLED": "0"}


class Reason(Exception):
    """Why there is no reading, for a person."""


class Screen:
    """What a terminal shows after all that a tool has written, as far as these two
    need it. Text that does not change is not written again, so the last screen
    cannot be found in the last lines."""

    def __init__(self):
        self.cells = [[" "] * COLUMNS for _ in range(ROWS)]
        self.row = self.column = 0
        self.rest = ""

    def feed(self, text):
        """Draws it, and returns what a terminal answers."""
        text, answer, at = self.rest + text, "", 0
        self.rest = ""
        while at < len(text):
            char = text[at]
            if char == "\x1b":
                order = re.compile(r"\x1b(?:\[([?<>=!]?)([0-9;:]*)[ -/]*([@-~])|[\]P_^X].*?(?:\x07|\x1b\\)|[()*+#].|[^\[\]P_^X()*+#])",
                                   re.S).match(text, at)
                if not order:  # The rest is still on its way.
                    self.rest = text[at:]
                    break
                if order[3] and not order[1]:
                    answer += self.order(order[3], [int(part.split(":")[0] or 0) for part in order[2].split(";")])
                at = order.end()
                continue
            at += 1
            if char == "\r":
                self.column = 0
            elif char == "\n":
                self.down()
            elif char == "\b":
                self.column = max(0, self.column - 1)
            elif char >= " ":
                if self.column == COLUMNS:
                    self.column = 0
                    self.down()
                self.cells[self.row][self.column] = char
                self.column += 1
        return answer

    def down(self):
        if self.row < ROWS - 1:
            self.row += 1
        else:
            self.cells = [*self.cells[1:], [" "] * COLUMNS]

    def order(self, kind, numbers):
        first, second, step = numbers[0], (numbers + [0])[1], max(1, numbers[0])
        if kind in "Hf":
            self.row, self.column = min(ROWS, step) - 1, min(COLUMNS, max(1, second)) - 1
        elif kind in "AF":
            self.row = max(0, self.row - step)
        elif kind in "BE":
            self.row = min(ROWS - 1, self.row + step)
        elif kind == "C":
            self.column = min(COLUMNS - 1, self.column + step)
        elif kind == "D":
            self.column = max(0, self.column - step)
        elif kind == "G":
            self.column = min(COLUMNS, step) - 1
        elif kind == "d":
            self.row = min(ROWS, step) - 1
        elif kind == "K":
            self.clear(self.row, 0 if first else self.column, self.column + 1 if first == 1 else COLUMNS)
        elif kind == "J":
            for row in range(0 if first else self.row, self.row + 1 if first == 1 else ROWS):
                self.clear(row, 0 if first or row > self.row else self.column,
                           min(COLUMNS, self.column + 1) if first == 1 and row == self.row else COLUMNS)
        elif kind == "X":
            self.clear(self.row, self.column, min(COLUMNS, self.column + step))
        elif kind == "n" and first == 6:
            return f"\x1b[{self.row + 1};{min(COLUMNS, self.column + 1)}R"
        elif kind == "c":
            return "\x1b[?1;2c"
        if kind in "EF":
            self.column = 0
        return ""

    def clear(self, row, start, end):
        self.cells[row][start:end] = [" "] * (end - start)

    def text(self):
        return "\n".join("".join(row).rstrip() for row in self.cells)


def grok(text, now):
    """The box of /usage: "Weekly limit (SuperGrok Heavy)", "8%", "Resets: December 27, 20:21"."""
    if re.search(r"Couldn't load usage|No billing data available", text):
        raise Reason("Grok Build could not load its usage. Try again later.")
    limit = re.search(r"Weekly limit\b[^%]*?(?<![\d.,])(\d{1,3})%.*?Resets: ([A-Z][a-z]+ \d{1,2}), (\d{1,2}:\d{2})(?!\d| ?[AP]M)", text, re.S)
    if not limit:
        return None
    # It names no year. A week can end in the next one.
    today = datetime.fromtimestamp(now)
    for year in (today.year, today.year + 1):
        reset = datetime.strptime(f"{year} {limit[2]} {limit[3]}", "%Y %B %d %H:%M")
        if today < reset <= today + timedelta(days=8):
            return 100 - int(limit[1]), int(reset.timestamp())
    raise Reason("Grok Build names a reset that is not within a week.")


def devin(text, now):
    """Its first screen: "Max · 72% remaining (resets in 4d 5h)"."""
    limit = re.search(r"\bMax · (\d{1,3})% remaining \(resets in (?:(\d+)d ?)?(?:(\d+)h ?)?(?:(\d+)m)?\)", text)
    if not limit or not any(limit.groups()[1:]):
        return None
    days, hours, minutes = (int(part or 0) for part in limit.groups()[1:])
    # The rest is cut off, and the limit starts over at a full hour.
    least = now + ((days * 24 + hours) * 60 + minutes) * 60
    return int(limit[1]), -(-least // 3600) * 3600


TOOLS = {
    # Its words, its folder, what it shows once /usage can be typed, and how to sign in.
    "grok": ("Grok Build", ["grok", "--no-auto-update", "dashboard"], "/", "Enter:create", grok, "grok login"),
    "devin": ("Devin CLI", ["devin"], "~/spool-home/devin", None, devin, "devin auth login"),
}
SIGNED_OUT = re.compile(r"How would you like to log in\?|Sign in to|You are not authenticated|Log in to", re.I)


def read(tool, folder=None):
    """The share that is left and when it starts over."""
    name, words, usual, ready, parse, sign_in = TOOLS[tool]
    program, folder = shutil.which(words[0]), os.path.expanduser(folder or usual)
    if not program:
        raise Reason(f"{name} is not installed.")
    if not os.path.isdir(folder):
        raise Reason(f"{name} needs an empty folder that it trusts: {usual}, or the one after --folder.")
    env = {"HOME": os.environ["HOME"], "PATH": os.environ["PATH"], "TERM": "xterm-256color", "LC_ALL": "en_US.UTF-8",
           **(QUIET if tool == "grok" else {})}
    if tool == "grok" and os.environ.get("GROK_HOME"):  # The settings folder of a second account.
        env["GROK_HOME"] = os.environ["GROK_HOME"]
    child, terminal = pty.fork()
    if not child:
        try:
            os.chdir(folder)
            os.execve(program, words, env)
        finally:
            os._exit(127)
    try:
        fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLUMNS, 0, 0))
        screen, end, typed, asks = Screen(), time.monotonic() + SECONDS, 0, None
        while time.monotonic() < end:
            if select.select([terminal], [], [], 0.2)[0]:
                try:
                    got = os.read(terminal, 65536)
                except OSError as error:
                    if error.errno != errno.EIO:
                        raise
                    got = b""
                if not got:
                    raise Reason(f"{name} ended before it showed its limit.")
                answer = screen.feed(got.decode("utf-8", "replace"))
                if answer:
                    os.write(terminal, answer.encode())
                continue
            # Nothing came for a moment, so the screen is whole.
            text = screen.text()
            found = parse(text, int(time.time()))
            if found:
                return found
            # An earlier session can have such a name. Where one can type /usage, somebody is signed in.
            if typed or ready and ready in text or not SIGNED_OUT.search(text):
                asks = None
            else:
                asks = asks or time.monotonic()
                if time.monotonic() - asks > ASKING:
                    break
            if ready and typed == 0 and ready in text:
                os.write(terminal, b"/usage")
                typed = 1
            elif typed == 1 and re.search(r"/usage\s+View usage", text):
                os.write(terminal, b"\r")
                typed = 2
        if asks:
            raise Reason(f"Nobody is signed in to {name}. Run {sign_in}.")
        raise Reason(f"{name} did not show its limit in the form that Spool knows.")
    finally:
        os.close(terminal)
        for sign in (signal.SIGHUP, signal.SIGKILL):
            try:
                os.killpg(child, sign)
            except (ProcessLookupError, PermissionError):
                break
            time.sleep(0.3)
        os.waitpid(child, 0)


def elsewhere(host, words):
    """The same on another computer. This text goes there over ssh and stays nowhere."""
    order = f"export {PATHS}; exec python3 -I -S - {shlex.join(words)}"
    done = subprocess.run([*SSH, host, order], input=Path(__file__).read_bytes(), stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, timeout=SECONDS + 15, check=False)
    if done.returncode == 255:
        raise Reason(f"{host} does not answer over ssh.")
    # The shell there can greet at every login, before the answer.
    said = json.loads(re.sub(rb"\A[^{].*?\n(?={)", b"", done.stdout, flags=re.S))
    if done.returncode:
        raise Reason(f"On {host}: {said['reason']}")
    return said["windows"]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter, allow_abbrev=False)
    parser.add_argument("tool", choices=TOOLS)
    parser.add_argument("--map", required=True, metavar="weekly=WINDOW", help="the window in pool.json")
    parser.add_argument("--host", help="the ssh name of another computer")
    parser.add_argument("--folder", help="the empty folder that Devin trusts")
    args = parser.parse_args()
    if not re.fullmatch(r"weekly=[A-Za-z0-9_-]{1,96}", args.map) or args.host and not re.fullmatch(r"\w[\w.-]*", args.host):
        parser.error("expected weekly=WINDOW and a plain ssh name")
    # The clock of this computer counts, and the reading is not older than this.
    now = int(time.time())
    if args.host:
        folder = ["--folder", args.folder] if args.folder else []
        windows = elsewhere(args.host, [args.tool, "--map", args.map, *folder])
    else:
        left, reset = read(args.tool, args.folder)
        windows = {args.map.split("=")[1]: {"remaining_bps": left * 100, "reset_at": reset}}
    print(json.dumps({"version": 1, "observed_at": now, "windows": windows}))


if __name__ == "__main__":
    try:
        main()
    except (Reason, OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        why = str(error) if isinstance(error, Reason) else "Its screen could not be read."
        print(json.dumps({"version": 1, "reason": why}))
        sys.exit(75)
