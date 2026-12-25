#!/usr/bin/env python3
"""Check Devin's included quota or normalize a trusted reading.

Usage: python3 -I desktop.py devin [--plan pro|max [--demo|--stdin|--unavailable]]

With --demo, print a synthetic example and its conversion. With --stdin,
read one complete included balance from a trusted source using the example
input format. Supply integer remaining basis points and exact Unix reset
seconds observed within the last 30 seconds. Pro requires daily and weekly
limits. Max requires only weekly. Never include on-demand credits. With
--unavailable, emit a failure report for spool observe --unavailable.
These three modes work offline without a desktop app on any platform.

Without a mode, read a visible macOS panel. Keep desktop.swift beside
this file. With Apple developer tools and
Accessibility already available, open Settings > Usage & limits, select
Overview and keep the panel frontmost. Keep the English heading and rows
through On-demand usage visible. Other app versions or layouts may fail.
The reader cannot check the selected account or how recently the panel
refreshed. It performs no navigation or sign-in. Rounded reset text is
display-only and cannot authorize work through spool observe.
"""

import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys
import time

HELPER = Path(__file__).resolve().with_suffix(".swift")
LABELS = {"Weekly quota": "weekly", "Daily quota": "daily"}
PLANS = {
    "pro": {"daily": "devin-pro-day", "weekly": "devin-pro-week"},
    "max": {"weekly": "devin-max-week"},
}
# Bound each interval to its calendar period plus one hour for a clock change.
MAX_PERIOD = {"daily": 25 * 3600, "weekly": 169 * 3600}
UNITS = {"day": 86400, "hour": 3600, "minute": 60}
MAX_BYTES = 4096
USED_RE = re.compile(r"(0|[1-9][0-9]{0,2})(?:\.([0-9]{1,6}))?% used")
RESET_RE = re.compile(r"Resets in ([1-9][0-9]{0,2}) (day|hour|minute)(s?)")


class Stale(ValueError):
    pass


class Reset(ValueError):
    pass


class DuplicateKey(ValueError):
    pass


class HelperOutput(ValueError):
    pass


class PlanMismatch(ValueError):
    pass


TOOLS_ERROR = (
    "No display reading. Apple developer tools are not ready. Run xcode-select --install."
)
TOOLS_READY = False

ERRORS = {
    # The demo clock is historical, so comparing with --demo cannot fix this.
    Stale: (
        "No reading. observed_at is not within the last 30 seconds. "
        "Read the balance again and send that time in Unix seconds."
    ),
    # The input was well formed, but its balance belongs to a period that has ended.
    Reset: "No reading. A limit reset after it was read. Read the balance again.",
    DuplicateKey: (
        "No reading. The input contains a duplicate key. "
        "Remove it and send the included balance shown in --demo."
    ),
    # Missing or unconfigured Apple developer tools fail before the panel is read.
    subprocess.CalledProcessError: TOOLS_ERROR,
    FileNotFoundError: TOOLS_ERROR,
    # The tools check or Swift helper never finished, so the panel may be fine.
    subprocess.TimeoutExpired: "No display reading. The macOS reader timed out. Try again.",
    # Oversized helper output is a desktop.swift problem, not a panel problem.
    HelperOutput: "No display reading. desktop.swift printed more than 512 bytes.",
    # Valid panel rows that do not match --plan point to the wrong plan, not a broken panel.
    PlanMismatch: (
        "No display reading. The visible quota rows do not match the selected --plan. "
        "Check --plan or run without it."
    ),
}


def require(ok):
    if not ok:
        raise ValueError()


def regular_file(path):
    # lstat so a symlink, writable helper, or writable folder cannot run beside this adapter.
    try:
        info = path.lstat()
    except OSError:
        return None
    try:
        folder = path.parent.lstat()
    except OSError:
        return False
    writable = stat.S_IWGRP | stat.S_IWOTH
    owners = (0, os.geteuid())
    return (
        stat.S_ISREG(info.st_mode)
        and stat.S_ISDIR(folder.st_mode)
        and os.access(path, os.R_OK)
        and info.st_uid in owners
        and folder.st_uid in owners
        and not (info.st_mode & writable)
        and not (folder.st_mode & writable)
    )


def read_rows():
    global TOOLS_READY
    options = {
        "stdin": subprocess.DEVNULL,
        "stderr": subprocess.DEVNULL,
        "env": {"PATH": "/usr/bin:/bin"},
        "cwd": "/",
    }
    # Check that developer tools already exist before invoking the Swift shim.
    if not TOOLS_READY:
        subprocess.run(
            ["/usr/bin/xcode-select", "--print-path"],
            stdout=subprocess.DEVNULL,
            timeout=2,
            check=True,
            **options,
        )
        TOOLS_READY = True
    with subprocess.Popen(
        ["/usr/bin/swift", str(HELPER)],
        stdout=subprocess.PIPE,
        # swift runs the script in a child process, so a timeout must stop the group.
        start_new_session=True,
        **options,
    ) as child:
        try:
            code = child.wait(timeout=15)
        except BaseException:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
            raise
        require(code == 0)
        raw = os.read(child.stdout.fileno(), 513)
    if len(raw) > 512:
        raise HelperOutput()
    return json.loads(raw.decode("utf-8"))


def report(rows, now, plan=None):
    require(isinstance(rows, list) and 1 <= len(rows) <= 2)
    windows = {}
    for row in rows:
        require(isinstance(row, list) and len(row) == 3)
        label, value, hint = row
        key = LABELS[label]
        require(key not in windows)
        match = USED_RE.fullmatch(value)
        require(match)
        used = int(match[1]) * 1_000_000 + int((match[2] or "").ljust(6, "0"))
        require(used <= 100_000_000)
        timing = RESET_RE.fullmatch(hint)
        require(timing and bool(timing[3]) == (timing[1] != "1"))
        require(int(timing[1]) * UNITS[timing[2]] <= MAX_PERIOD[key])
        windows[key] = {"remaining_bps": (100_000_000 - used) // 10_000, "reset_hint": hint}
    require("weekly" in windows)
    if plan is not None and windows.keys() != PLANS[plan].keys():
        raise PlanMismatch()
    return {"version": 1, "source": "devin-desktop", "observed_at": now, "windows": windows}


def unique(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise DuplicateKey()
        obj[key] = value
    return obj


def normalize(data, plan, now):
    require(
        isinstance(data, dict) and data.keys() == {"version", "plan", "observed_at", "included"}
    )
    require(type(data["version"]) is int and data["version"] == 1 and data["plan"] == plan)
    observed = data["observed_at"]
    require(type(observed) is int)
    included = data["included"]
    require(isinstance(included, dict) and included.keys() == PLANS[plan].keys())
    if not (0 < observed <= now and now - observed <= 30):
        raise Stale()
    windows = {}
    ended = False
    for period, name in PLANS[plan].items():
        row = included[period]
        require(isinstance(row, dict) and row.keys() == {"remaining_bps", "reset_at"})
        remaining, reset = row["remaining_bps"], row["reset_at"]
        require(type(remaining) is int and 0 <= remaining <= 10_000)
        require(type(reset) is int and observed <= reset <= observed + MAX_PERIOD[period])
        ended = ended or reset <= now
        windows[name] = {"remaining_bps": remaining, "reset_at": reset}
    if ended:
        raise Reset()
    return {"version": 1, "observed_at": observed, "windows": windows}


DEMOS = {}
DEMO_JSON = {}


def demo(plan):
    cached = DEMOS.get(plan)
    if cached is not None:
        return cached
    # Use a fixed historical clock and an envelope rejected by spool observe.
    now = 1_700_000_000
    example = {
        "version": 1,
        "plan": plan,
        "observed_at": now,
        "included": {"weekly": {"remaining_bps": 6300, "reset_at": now + 4 * 86400}},
    }
    if plan == "pro":
        example["included"]["daily"] = {"remaining_bps": 8750, "reset_at": now + 3600}
    result = {"demo": True, "input": example, "output": normalize(example, plan, now)}
    DEMOS[plan] = result
    return result


def main(argv):
    if argv in (["--help"], ["-h"], ["devin", "--help"], ["devin", "-h"]):
        print(__doc__)
        return 0
    message = "No display reading. The command is not one listed in --help."
    try:
        plan = None
        output = None
        if argv != ["devin"]:
            require(len(argv) in (3, 4) and argv[:2] == ["devin", "--plan"] and argv[2] in PLANS)
            plan = argv[2]
        if len(argv) == 4:
            message = "No reading. Check the plan and fresh included limits against --demo."
            if argv[3] == "--demo":
                output = DEMO_JSON.get(plan)
                if output is None:
                    output = json.dumps(demo(plan), separators=(",", ":"))
                    DEMO_JSON[plan] = output
            elif argv[3] == "--stdin":
                try:
                    raw = sys.stdin.buffer.read(MAX_BYTES + 1)
                except (OSError, ValueError):
                    message = (
                        "No reading. Standard input could not be read. "
                        "Run again with it open and readable."
                    )
                    raise ValueError()
                if len(raw) > MAX_BYTES:
                    message = (
                        f"No reading. The input is larger than {MAX_BYTES} bytes. "
                        "Send only the included balance shown in --demo."
                    )
                    raise ValueError()
                try:
                    data = json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
                except (UnicodeDecodeError, json.JSONDecodeError):
                    message = "No reading. The input is not one UTF-8 JSON document. Compare it with --demo."
                    raise
                result = normalize(data, plan, time.time())
            elif argv[3] == "--unavailable":
                result = {
                    "version": 1,
                    "observed_at": int(time.time()),
                    "windows": list(PLANS[plan].values()),
                }
            else:
                message = "No reading. The mode is not one listed in --help."
                raise ValueError()
        else:
            message = (
                "No display reading. This computer is not macOS. "
                "Use an offline mode listed in --help."
            )
            require(sys.platform == "darwin")
            status = regular_file(HELPER)
            if not status:
                # Tell a missing helper from one refused for what it is.
                if status is None:
                    message = (
                        "No display reading. desktop.swift is missing beside this adapter. "
                        "Restore the original file there or use an offline mode listed in --help."
                    )
                else:
                    message = (
                        "No display reading. desktop.swift beside this adapter is a link, is not "
                        "readable, or others can write or replace it. Restore the original file "
                        "and run chmod u+r,go-w on it and chmod go-w on its folder."
                    )
                raise ValueError()
            message = "No display reading. Check Devin's focused Usage & limits panel and --help."
            try:
                rows = read_rows()
            except (UnicodeDecodeError, json.JSONDecodeError):
                message = "No display reading. desktop.swift did not print one UTF-8 JSON document."
                raise
            result = report(rows, int(time.time()), plan)
        if output is None:
            output = json.dumps(result, separators=(",", ":"))
        try:
            print(output, flush=True)
        except (OSError, ValueError):
            message = (
                "No output. The report could not be written to standard output. "
                "Run again with it open and writable."
            )
            raise ValueError()
        return 0
    except Exception as exc:
        print(ERRORS.get(type(exc), message), file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
