"""Do what the README tells a new person to do, on every system, and say in one
issue where it fails. `.github/workflows/install.yml` runs `try` on each system
and `report` at the end.
"""

import argparse
from functools import cache
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile
import unicodedata
from urllib.parse import quote

REPO = "ashlrai/spool"
BOT = "github-actions[bot]"
# One step may take this long. It is well beyond what any of them needs, also where
# apt brings all that the app is built on.
SECONDS = 300

# Where the installer puts the app.
MAC = "~/Applications/Spool.app/Contents/MacOS/spool-desktop"
DEBIAN = "/usr/bin/spool-desktop"
WIN = r"%LOCALAPPDATA%\Spool\spool-desktop.exe"

def on_x64_and_arm(system, *values):
    return {f"{system} on {arch}": values for arch in ("x64", "Arm")}


# Each system, with the shell a person has there and the place of the app, if it has
# one. An image means a fresh container.
SYSTEMS = {
    "macOS on Apple silicon": ("sh", None, MAC),
    "macOS on Intel": ("sh", None, MAC),
    **on_x64_and_arm("Ubuntu 24.04", "sh", None, DEBIAN),
    **on_x64_and_arm("Ubuntu 22.04", "sh", "ubuntu:22.04", DEBIAN),
    **on_x64_and_arm("Debian 12", "sh", "debian:12", DEBIAN),
    **on_x64_and_arm("Debian 11", "sh", "debian:11", None),
    **on_x64_and_arm("Alpine", "sh", "alpine:3.22", None),
    **on_x64_and_arm("Fedora", "sh", "fedora:latest", None),
    **on_x64_and_arm("AlmaLinux 9", "sh", "almalinux:9", None),
    **on_x64_and_arm("Windows PowerShell 5.1", "powershell", None, WIN),
    **on_x64_and_arm("PowerShell 7", "pwsh", None, WIN),
}

# The line from the README, how to put Spool in the path as the installer says,
# where the installer puts it, and the line that also brings the app.
UNIX = ("curl -fsSL https://spoolsf.com/install.sh | sh",
        'export PATH="$HOME/.local/bin:$PATH"', "~/.local/bin/spool",
        "curl -fsSL https://spoolsf.com/install.sh | sh -s -- --app")
WINDOWS = ("irm https://spoolsf.com/install.ps1 | iex",
           r'$env:Path = "$env:LOCALAPPDATA\Programs\Spool;$env:Path"', r"%LOCALAPPDATA%\Programs\Spool\spool.exe",
           "$env:SPOOL_APP = 1; irm https://spoolsf.com/install.ps1 | iex")

# A bare image lacks what the README asks for, Git and Python, and some lack what
# the line itself needs, curl and certificates. The images with dnf have those two.
# The packages of Debian 11 have moved to Debian's archive.
PREPARE = ("if grep -q bullseye /etc/os-release; then "
           "sed -i -e s/deb.debian.org/archive.debian.org/ "
           "-e s/security.debian.org/archive.debian.org/ /etc/apt/sources.list || exit; fi; "
           "if command -v apk; then apk add --no-cache ca-certificates curl git python3; "
           "elif command -v dnf; then dnf -y install git python3; else apt-get update && "
           "apt-get install -y --no-install-recommends ca-certificates curl git python3; fi")

LOOK = """
import hashlib, json, os, stat, sys
path = os.path.expandvars(os.path.expanduser(sys.argv[1]))
try:
    meta = os.stat(path)
except (FileNotFoundError, NotADirectoryError):
    meta = None
if meta is not None and stat.S_ISREG(meta.st_mode):
    digest = hashlib.sha256()
    try:
        with open(path, "rb") as file:
            for piece in iter(lambda: file.read(2**16), b""):
                digest.update(piece)
    except (FileNotFoundError, NotADirectoryError, IsADirectoryError):
        pass
    else:
        print(json.dumps([path, meta.st_mtime_ns, digest.hexdigest(), meta.st_mode, meta.st_ctime_ns]))
"""

# What LOOK prints, in its order.
LOOKED = ("path", "modification time", "checksum", "mode", "change time")

STEPS = {
    "install": "The line that installs it fails.",
    "version": "`spool --version` is not the newest release.",
    "origin": "The file did not pass `gh attestation verify`.",
    "again": "The same line, run again, fails or changes the file.",
    "demo": "`spool up spool-demo` does not end with a proven change.",
    "app": "The line that also installs the app fails, or changes it when it runs again.",
    "result": ("No usable result.json arrived. If there are no details below, open the run log. "
               "Fix the cause, then run the workflow again."),
}
TITLE = "What people install does not work on every system"
# The issue shows no more characters of one log, so result.json keeps no more.
MOST = 2000
# The names we make up for a container and a directory. Without their random part,
# the same failure has the same log on every system, and the issue shows it once.
MADE_UP = re.compile(r"spool-newcomer-\w+")
# Stands in a comment for a log that its issue has already.
SEEN = "This is not new. Its log is further up or in the run."
# What an issue or a comment said last, for the next run to compare with. Nothing
# in a log can look like it, because every line of a log is indented.
STATE = re.compile(r"^<!-- newcomer (.*) -->\r?$", re.M)
ESCAPES = re.compile(r"(?:\x1b\[|\x9b)[0-?]*[ -/]*[@-~]?|(?:\x1b[\]PX^_]|[\x90\x98\x9d-\x9f])[^\x07\x1b\x9c\n]*(?:\x07|\x9c|\x1b\\)?|\x1b[ -/]*[0-~]|\x1b[^\x1b\n]")

PLAIN_ASCII = re.compile(r"[\n\t -~]*")

# What is needed of what this workflow wrote, and how many comments an issue has.
# Only the first line of a text can hold its state, so the logs below it stay behind.
AUTHORED = (f'.[] | select(.user.login == "{BOT}" and .pull_request == null) | '
            '{number, body: ((.body // "") | split("\\n")[0] // ""), comments}')


def visible(text):
    category = cache(unicodedata.category)
    # Only what is not plain is looked at one by one.
    return re.sub(r"[^\n\t -~]", lambda c: "" if category(c[0])[0] == "C" else c[0], text)


# Without escape sequences and control characters, and with plain line ends.
def plain(text):
    if PLAIN_ASCII.fullmatch(text):
        return text
    return visible(ESCAPES.sub("", text).replace("\r\n", "\n").replace("\r", "\n"))


# A line starting with `::` is a workflow command in GitHub Actions logs, and so is `##[` anywhere in one.
def inert(text):
    return plain(text).replace("::", ":\u200b:").replace("##[", "##\u200b[")


def start(*argv, **options):
    """Run it and show what it says. Return its exit code, its answer and its log."""
    # Files, not pipes: a process it leaves running would hold a pipe open.
    try:
        said, complained = tempfile.TemporaryFile(), tempfile.TemporaryFile()
    except OSError as error:
        # Raised, it would discard the failures that earlier steps found.
        log = (f"$ {' '.join(argv)}\nCannot make a temporary file for its output: {error}\n"
               "Fix the temporary directory, then run try again.\n")
        print(inert(log), flush=True)
        return 1, "", log
    with said, complained:
        note = ""
        try:
            code = subprocess.run(argv, stdin=subprocess.DEVNULL, stdout=said, stderr=complained,
                                  timeout=SECONDS, **options).returncode
        except subprocess.TimeoutExpired:
            code, note = 1, (f"\nIt took more than {SECONDS} seconds. "
                             "Check the command and output above for the cause of the delay, then run try again.")
        except OSError as error:
            code, note = 1, f"{error}\nFix the command error above, then run try again.\n"
        said.seek(0)
        complained.seek(0)
        out, err = (file.read().decode("utf-8", "replace") for file in (said, complained))
    if code and not (out or err or note):
        note = (f"It exited {code} without output. "
                "Fix what made it fail, then run try again.\n")
    # On the same line, an escape sequence that `out` left unfinished would hide the error.
    gap = "\n" if out and err and not out.endswith("\n") else ""
    log = f"$ {' '.join(argv)}\n{out}{gap}{err}{note}\n"
    print(inert(log), flush=True)
    return code, out, log


def need(*argv, **options):
    code, out, log = start(*argv, **options)
    if code:
        raise RuntimeError(f"Cannot get ready: {log}\nFix the command error above, then run try again.")
    return out.strip()


def need_twice(*argv):
    try:
        return need(*argv)
    except RuntimeError:
        # One dropped connection must not count this system as failing.
        return need(*argv)


class Person:
    """Someone at a computer that never had Spool."""

    def __init__(self, shell, image, app):
        self.line, self.path, self.program, self.app_line = UNIX if shell == "sh" else WINDOWS
        self.app = app
        self.shell = [shell, "-c"] if shell == "sh" else [shell, "-NoProfile", "-Command"]
        self.python = sys.executable
        self.inside = []
        # They have no account. A secret may have any name, so they only get what
        # the install line and its shell need.
        needed = ("PATH", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL", "LC_CTYPE",
                  "LC_MESSAGES", "TERM", "TMPDIR", "TEMP", "TMP", "SYSTEMROOT", "WINDIR",
                  "COMSPEC", "PATHEXT", "USERNAME", "USERPROFILE", "HOMEDRIVE", "HOMEPATH",
                  "APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "PROCESSOR_ARCHITECTURE",
                  "PROCESSOR_ARCHITEW6432")
        env = {k: v for k, v in os.environ.items() if k.upper() in needed}
        self.at = {"cwd": tempfile.mkdtemp(prefix="spool-newcomer-"), "env": env}
        if image:
            # Each later call has to reach the same Docker. None of this enters the container.
            env.update({k: v for k, v in os.environ.items() if k.startswith("DOCKER_")})
            # Nothing stops it. GitHub throws the whole computer away.
            name = f"spool-newcomer-{os.urandom(8).hex()}"
            run = ("docker", "run", "--detach", "--name", name, "--workdir", "/root", image, "sleep", "2147483647")
            try:
                self.container = need_twice(*run)
            except RuntimeError as error:
                # A timed-out start may have made the container without saying so.
                try:
                    self.container = need("docker", "start", name)
                except RuntimeError:
                    # There is none to start, so why it was not made is what matters.
                    raise error
            # By its name, which MADE_UP finds in a log. Docker's own ID looks like a checksum.
            self.inside, self.python = ["docker", "exec", name], "python3"
            need_twice(*self.inside, *self.shell, PREPARE)
        elif app == DEBIAN:
            # Every desktop does this by itself once a day.
            need_twice("sudo", "apt-get", "update")

    def install(self, line, program):
        code, _, log = start(*self.inside, *self.shell, line, **self.at)
        try:
            return code, None if code else self.look(program), log
        except (OSError, RuntimeError) as error:
            raise RuntimeError(f"{log}{error}\nFix the inspection error above, then run try again.") from error

    def spool(self, words):
        return start(*self.inside, *self.shell, f"{self.path}; spool {words}", **self.at)

    def look(self, program):
        """The path of the program, its time stamps, checksum and mode, or None."""
        told = need(*self.inside, self.python, "-I", "-c", LOOK, program, **self.at)
        try:
            if not told:
                return None
            result = json.loads(told)
            # In the order of LOOKED.
            if (not isinstance(result, list) or [type(value) for value in result] != [str, int, str, int, int]
                    or not result[0]):
                raise ValueError("not file metadata")
            return result
        except ValueError as error:
            raise RuntimeError(f"Cannot inspect {program}: {told}") from error

    def verify(self, path):
        options = {}
        if self.inside:
            copy = os.path.join(self.at["cwd"], "spool")
            code, out, log = start("docker", "cp", "--follow-link", f"{self.inside[-1]}:{path}", copy)
            if code:
                log += (f"Docker could not copy {path} out of the container, so `gh attestation verify` never ran. "
                        "Fix the Docker error above, then run try again.\n")
                return code, out, log
            path = copy
        else:
            # What was installed may have left settings that send the token of gh elsewhere.
            try:
                options["env"] = {**os.environ, "GH_CONFIG_DIR": tempfile.mkdtemp()}
            except OSError as error:
                return 1, "", (f"Cannot make a directory for the settings of gh: {error}\n"
                               "Fix the temporary directory, then run try again.\n")
        argv = ("gh", "attestation", "verify", os.path.abspath(path), "--repo", REPO, "--source-ref", "refs/heads/main",
                "--signer-workflow", f"{REPO}/.github/workflows/release.yml", "--deny-self-hosted-runners")
        checked = start(*argv, **options)
        # One dropped connection must not count this file as failing.
        return start(*argv, **options) if checked[0] else checked


def proven(out):
    try:
        told = json.loads(out)
        return told["status"] == "verified" and told["promoted"] is True
    except (ValueError, KeyError, TypeError, RecursionError):
        return False


def repeat(person, line, program, first):
    """Run an installer again and say if it failed or changed the file."""
    try:
        code, second, log = person.install(line, program)
    except (OSError, RuntimeError) as error:
        return f"Cannot inspect the repeated install: {error}"
    if code:
        # Best-effort inspection must not discard the failed installer's log.
        try:
            second = person.look(program)
        except (OSError, RuntimeError) as error:
            second = f"Unknown: {error}"
    if code or second != first:
        log += f"Before: {first}\nAfter:  {second}"
        if not code:
            did = "removed the file"
            if second:
                changed = [name for name, old, new in zip(LOOKED, first, second) if old != new]
                did = "changed the file's " + ", ".join(changed)
            log += f"\nIt exited 0, and {did}. The line has to leave an installed file as it is.\n"
        return log


def attempt(person, newest):
    """Each step that fails, with its log."""
    failed = {}
    code, first, log = person.install(person.line, person.program)
    if code or not first:
        # A shell calls it a success when curl gave it nothing to run.
        if not code:
            log += f"It exited 0, and nothing is at {person.program}. The line has to put the program there.\n"
        return {"install": log}
    code, out, log = person.spool("--version")
    if code or out.split() != ["spool", newest.lstrip("v")]:
        log += f"The newest release is {newest}."
        if code:
            log += " `spool --version` failed. Fix why the installed program does not run, then run try again.\n"
        else:
            log += " The line has to install that one. Fix which release it downloads, then run try again.\n"
        failed["version"] = log
    code, _, log = person.verify(first[0])
    if code:
        failed["origin"] = log
    if error := repeat(person, person.line, person.program, first):
        failed["again"] = error
    code, out, log = person.spool("up spool-demo")
    if code or not proven(out):
        if not code:
            log += ('It exited 0, without JSON having "status": "verified" and "promoted": true.\n'
                    'Check the demo log above, fix why the change was not verified and promoted, then run try again.\n')
        failed["demo"] = log
    if person.app:
        try:
            code, first, log = person.install(person.app_line, person.app)
        except (OSError, RuntimeError) as error:
            failed["app"] = f"Cannot inspect the app install: {error}"
        else:
            if code or not first:
                if not code:
                    log += f"It exited 0, and nothing is at {person.app}. The line has to put the app there.\n"
                failed["app"] = log
            elif error := repeat(person, person.app_line, person.app, first):
                failed["app"] = error
    return failed


def trouble(results):
    """What fails on each system. One that sent no result counts, or nobody would hear of it."""
    told = {row["system"]: row["failed"] for row in results}
    return {system: failed for system in SYSTEMS if (failed := told.get(system, {"result": ""}))}


def ending(log, most):
    """The last lines of a log that an issue has room for, as plain text."""
    log = log.rstrip()
    ascii_log = log.isascii()
    end = len(log)
    start = max(0, end - most)
    line = end + 1
    while True:
        # No escape sequence crosses a line, so only this line can hold the start of one.
        if start < line:
            # `bare` is how far this line is known to hold no escape.
            line, bare = log.rfind("\n", 0, start) + 1, 0
        while start > bare:
            esc = log.rfind("\x1b", line, start)
            if not ascii_log:
                # Only a later one matters, so the line before `esc` is not searched again.
                for introducer in "\x90\x98\x9b\x9d\x9e\x9f":
                    esc = max(esc, log.rfind(introducer, max(line, esc), start))
            if esc == -1:
                bare = start
                break
            match = ESCAPES.match(log, esc)
            if not match or match.end() <= start:
                break
            start = esc
        part = plain(log[start:end]).strip()
        # Only 20 lines are shown. With one more, the first of them is whole.
        if len(part) >= most or not start or part.count("\n") >= 20:
            break
        start = max(0, end - 2 * (end - start))
    return "\n".join(part[-most:].splitlines()[-20:])


def tail(log, most):
    """The end of a log as text that GitHub shows and does not act on."""
    # Indented, a line stays code whatever it holds. A fence could be closed.
    # Code notifies nobody, and the invisible space makes sure of it.
    return "\n".join("    " + line.replace("@", "@\u200b") for line in ending(log, most).splitlines())


def state(failing):
    return json.dumps({system: sorted(failed) for system, failed in failing.items()}, sort_keys=True)


def describe(failing, link):
    # GitHub takes 65,536 characters. `tail` may come back nearly twice `most`, by
    # indents and by `@`. This leaves room if everything fails everywhere.
    # A log that several failures share is written once, so it counts once.
    logs = [log for failed in failing.values() for log in failed.values()]
    most = min(MOST, 16000 // (len(set(logs)) + logs.count(None)))
    parts = [f"<!-- newcomer {state(failing)} -->\nWe did what the README says on {len(SYSTEMS)} systems. "
             f"It fails on {len(failing)}. [The run]({link}) has the whole log of each."]
    grouped = {}
    for system, failed in failing.items():
        grouped.setdefault(tuple(sorted(failed.items())), []).append(system)
    shown = {}
    for systems in grouped.values():
        names = ", ".join(systems)
        parts.append("### " + names)
        for step, log in failing[systems[0]].items():
            parts.append(STEPS[step])
            part = SEEN if log is None else shown.get(log)
            if part is None:
                part = tail(log, most)
                # The heading above starts with this system and names the others.
                shown[log] = f"    The same log as for {systems[0]} above." if part else ""
            if part:
                parts.append(part)
    return "\n\n".join(parts)


def news(failing, last):
    """The same failures, without the logs of those that the last state names."""
    try:
        told = json.loads(last)
        if not isinstance(told, dict) or any(not isinstance(steps, list) for steps in told.values()):
            raise ValueError("not a state")
        known = {(system, step) for system, steps in told.items() for step in steps}
    except (ValueError, AttributeError, TypeError):
        # A state that cannot be read must not hide a log.
        known = set()
    return {system: {step: None if log and (system, step) in known else log for step, log in failed.items()}
            for system, failed in failing.items()}


def latest(said):
    for text in reversed(said):
        end = len(text)
        while end:
            start = text.rfind("\n<!-- newcomer ", 0, end) + 1
            if not start and not text.startswith("<!-- newcomer ", 0, end):
                break
            line_end = text.find("\n", start, end)
            if told := STATE.findall(text[start:end if line_end < 0 else line_end]):
                return told[-1]
            end = start
    return None


def decide(failing, issues, link):
    """The calls to GitHub that are due. `issues` holds the number of each open issue and what we said there."""
    # Lazy, so no thread is read after the issue in use.
    ours = ((number, last) for number, said in issues if (last := latest(said)) is not None)
    calls = []
    if not failing:
        empty = state(failing)
        done = (f"<!-- newcomer {empty} -->\nEverything works again. "
                f"[This run]({link}) tried all {len(SYSTEMS)} systems.")
        for number, last in ours:
            if last != empty:
                calls.append(("POST", f"issues/{number}/comments", {"body": done}))
            calls.append(("PATCH", f"issues/{number}", {"state": "closed", "state_reason": "completed"}))
        return calls
    number, last = next(ours, (None, None))
    if number is None:
        return [("POST", "issues", {"title": TITLE, "body": describe(failing, link)})]
    if last != state(failing):
        calls.append(("POST", f"issues/{number}/comments", {"body": describe(news(failing, last), link)}))
    for extra, _ in ours:
        calls.append(("PATCH", f"issues/{extra}", {"state": "closed", "state_reason": "duplicate"}))
    return calls


def github(route, *options, **more):
    argv = ["gh", "api", f"repos/{REPO}/{route}", *options]
    # Closing an issue twice does no harm. A second POST could say the same thing twice.
    tries = 1 if "POST" in options else 2
    for attempt in range(tries):
        try:
            return subprocess.check_output(argv, stderr=subprocess.PIPE, encoding="utf-8", timeout=60, **more)
        except (OSError, UnicodeError, subprocess.SubprocessError):
            if attempt + 1 == tries:
                raise


def written(route):
    """What this workflow wrote there, oldest first. Anyone can copy its words, nobody its name."""
    # A route that names its page is read alone.
    options = () if "?page=" in route else ("--paginate",)
    text = github(f"{route}per_page=100", *options, "--jq", AUTHORED)
    # Not splitlines, because JSON may hold other line breaks, like U+2028, as they are.
    rows = [json.loads(row) for row in text.split("\n") if row]
    if any(not isinstance(row, dict) or not isinstance(row.get("body"), str) for row in rows):
        raise ValueError("GitHub returned an issue or comment without a text body")
    return rows


def thread(row):
    """The newest state that starts a comment, or else the body, if any does."""
    number, total = row["number"], row.get("comments")
    if total is not None and (type(total) is not int or total < 0):
        raise ValueError("GitHub returned an invalid comment count")
    # Without a count, all pages are read at once.
    pages = [""] if total is None else (f"page={page}&" for page in range((total + 99) // 100, 0, -1))
    for page in pages:
        # As in `threads`, a state further down may be text copied from outside.
        for comment in reversed(written(f"issues/{number}/comments?{page}")): 
            if match := STATE.match(comment["body"]):
                return [match.group(0)]
    match = STATE.match(row["body"])
    return [match.group(0)] if match else []


def received(folder, errors=None):
    """Each result that can be read. A system whose file was cut short counts as one without a result."""
    root = Path(folder).resolve()
    for system in SYSTEMS:
        path = Path(folder) / system / "result.json"
        try:
            try:
                meta = path.lstat()
            except (FileNotFoundError, NotADirectoryError):
                continue
            if not stat.S_ISREG(meta.st_mode):
                raise ValueError("not a regular file")
            if meta.st_nlink != 1:
                raise ValueError("linked to another file")
            # `try` keeps no more than MOST characters of a log, and JSON needs at most 12 bytes for one.
            limit = 12 * MOST * len(STEPS)
            if meta.st_size > limit:
                raise ValueError("larger than any result")
            if path.resolve() != root / system / "result.json":
                raise ValueError("points to another file")
            # The file may grow after lstat. Bound the read itself in bytes.
            with path.open("rb") as file:
                text = file.read(limit + 1)
            if len(text) > limit:
                raise ValueError("larger than any result")
            row = json.loads(text.decode("utf-8"))
            if (not isinstance(row, dict)
                    or not isinstance(row.get("failed"), dict)
                    or row.get("system") != system
                    or any(step not in STEPS or not isinstance(log, str)
                           for step, log in row["failed"].items())):
                raise ValueError("not a result")
            yield row
        except (OSError, ValueError, RuntimeError) as error:
            message = (f"Cannot read {path}: {error}\n"
                       "Fix the cause above, then run the workflow again.")
            if errors is not None:
                errors[system] = message
            print(inert(message))


def threads(rows, failing):
    """The first issue's thread, and only the state line of each extra."""
    first = True
    for row in rows:
        # Ours starts with it. Further down it may be text that another job copied from outside.
        match = STATE.match(row["body"])
        if not match:
            continue
        if type(row.get("number")) is not int or row["number"] < 1:
            raise ValueError("GitHub returned an invalid issue number")
        yield row["number"], thread(row) if first or not failing else [match.group(0)]
        first = False


def report(folder):
    run_id = os.environ.get("GITHUB_RUN_ID")
    if not run_id:
        return "GITHUB_RUN_ID is not set. Set it to the GitHub Actions run ID before running report."
    if not (run_id.isascii() and run_id.isdigit()):
        return "GITHUB_RUN_ID must be digits only. Set it to the numeric GitHub Actions run ID, then run report again."
    if not Path(folder).is_dir():
        return inert(f"{folder} is not a directory. Pass the directory with the result.json files.")
    errors = {}
    failing = trouble(received(folder, errors))
    for system, message in errors.items():
        failing[system]["result"] = message
    link = f"https://github.com/{REPO}/actions/runs/{run_id}"
    try:
        issues = threads(written(f"issues?state=open&direction=asc&creator={quote(BOT, safe='')}&"), failing)
        for method, route, fields in decide(failing, issues, link):
            print(method, route)
            github(route, "--method", method, "--input", "-", input=json.dumps(fields))
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        detail = getattr(error, "stderr", None)
        if isinstance(detail, bytes):
            detail = detail.decode("utf-8", "replace")
        detail = detail.strip() if isinstance(detail, str) else ""
        message = f"Cannot reach GitHub: {error}" + (f"\n{detail}" if detail else "")
        return inert(message + "\nFix the GitHub error above, then run report again with the same result directory.")


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("try", help="Install Spool here and write result.json").add_argument("system", choices=SYSTEMS)
    commands.add_parser("report", help="Open, extend or close the issue").add_argument("folder")
    options = parser.parse_args(argv)
    if options.command == "report":
        return report(options.folder)
    try:
        newest = need_twice("gh", "api", f"repos/{REPO}/releases/latest", "--jq", ".tag_name")
        if not newest:
            raise RuntimeError("GitHub returned no tag for the latest release. Check that the latest release has a tag, then run try again.")
        failed = attempt(Person(*SYSTEMS[options.system]), newest)
    except (OSError, RuntimeError) as error:
        # Without this, the issue could not say why there is no result.
        failed = {"result": str(error)}
    # The run log has the whole of what each command said, but not yet what we found wrong with it.
    kept = {log: ending(MADE_UP.sub("spool-newcomer", log), MOST) for log in set(failed.values())}
    kept = {step: kept[log] for step, log in failed.items()}
    for step, log in kept.items():
        print(inert(f"{STEPS[step]}\n{log}"), flush=True)
    try:
        fd, temp = tempfile.mkstemp(dir=".", prefix="result.json.")
        os.close(fd)
        try:
            Path(temp).write_text(json.dumps({"system": options.system, "failed": kept}), encoding="utf-8")
            os.replace(temp, "result.json")
        except OSError:
            try:
                os.unlink(temp)
            except OSError:
                pass
            raise
    except OSError as error:
        return inert(f"Cannot write result.json: {error}. Fix the filesystem error, then run try again from a writable directory.")
    return "It fails: " + ", ".join(failed) if failed else None


if __name__ == "__main__":
    # Windows would refuse to print what its old alphabets lack.
    sys.stdout.reconfigure(encoding="utf-8")
    sys.exit(main(sys.argv[1:]))
