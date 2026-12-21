#!/usr/bin/env python3
"""Display the included quota in Devin Desktop on macOS.

Usage: python3 -I adapters/desktop.py devin

Keep desktop.swift beside this file. With Apple developer tools and
Accessibility already available, open Settings > Usage & limits, select
Overview and keep the panel frontmost. Keep the English heading and rows
through On-demand usage visible. Other app versions or layouts may fail.
The reader cannot check the selected account or how recently the panel
refreshed. It performs no navigation or sign-in. Rounded reset text is
display-only and cannot authorize work through spool observe.
"""

from fractions import Fraction
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

HELPER = Path(__file__).resolve().with_suffix(".swift")
LABELS = {"Weekly quota": "weekly", "Daily quota": "daily"}


def require(ok):
    if not ok:
        raise ValueError()


def read_rows():
    require(sys.platform == "darwin" and HELPER.is_file())
    options = {
        "stdin": subprocess.DEVNULL,
        "stderr": subprocess.DEVNULL,
        "env": {"PATH": "/usr/bin:/bin"},
        "cwd": "/",
    }
    # Check that developer tools already exist before invoking the Swift shim.
    subprocess.run(
        ["/usr/bin/xcode-select", "--print-path"],
        stdout=subprocess.DEVNULL,
        timeout=2,
        check=True,
        **options,
    )
    with subprocess.Popen(
        ["/usr/bin/swift", str(HELPER)],
        stdout=subprocess.PIPE,
        **options,
    ) as child:
        try:
            require(child.wait(timeout=15) == 0)
        except subprocess.TimeoutExpired:
            child.kill()
            raise
        raw = os.read(child.stdout.fileno(), 513)
    require(len(raw) <= 512)
    return json.loads(raw.decode("utf-8"))


def report(rows, now):
    require(isinstance(rows, list) and 1 <= len(rows) <= 2)
    windows = {}
    for row in rows:
        require(isinstance(row, list) and len(row) == 3)
        label, value, hint = row
        key = LABELS[label]
        require(key not in windows)
        match = re.fullmatch(r"((?:0|[1-9][0-9]{0,2})(?:\.[0-9]{1,6})?)% used", value)
        require(match)
        used = Fraction(match[1])
        require(used <= 100)
        timing = re.fullmatch(r"Resets in ([1-9][0-9]{0,2}) (day|hour|minute)(s?)", hint)
        require(timing and bool(timing[3]) == (timing[1] != "1"))
        windows[key] = {"remaining_bps": int((100 - used) * 100), "reset_hint": hint}
    return {"version": 1, "source": "devin-desktop", "observed_at": now, "windows": windows}


def main(argv):
    if argv in (["--help"], ["-h"]):
        print(__doc__)
        return 0
    try:
        require(argv == ["devin"])
        rows = read_rows()
        print(json.dumps(report(rows, int(time.time())), separators=(",", ":")))
        return 0
    except Exception:
        print(
            "No display reading. Check Devin's focused Usage & limits panel and --help.",
            file=sys.stderr,
        )
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
