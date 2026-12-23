#!/usr/bin/env python3
"""Read the visible macOS Grok Bot roster without opening or controlling it.

Keep grokbot.swift adjacent. No arguments, profile access or arbitrary input.
The public packet has only scoped opaque member IDs and explicit relationships.
"""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

SWIFT = Path(__file__).resolve().with_suffix(".swift")
ID = re.compile("gb-[0-9a-f]{32}")
STATES = {"ok", "partial", "not_running", "permission_unavailable", "not_visible", "unsupported", "failed"}
FIELDS = {"version", "observed_at", "source", "state", "hierarchy", "members", "links", "truncated"}
MAX_PACKET = 65536


class Invalid(ValueError):
    pass


def require(ok):
    if not ok:
        raise Invalid()


def empty(state):
    return {"version": 1, "observed_at": int(time.time()), "source": "accessibility",
            "state": state, "hierarchy": "unknown", "members": [], "links": [], "truncated": False}


def unique(pairs):
    item = dict(pairs)
    require(len(item) == len(pairs))
    return item


def validate(raw, now):
    require(len(raw) <= MAX_PACKET)
    data = json.loads(raw.decode("utf8"), object_pairs_hook=unique, parse_constant=lambda _: require(False))
    require(isinstance(data, dict) and data.keys() == FIELDS)
    require(type(data["version"]) is int and data["version"] == 1
            and type(data["observed_at"]) is int and abs(now - data["observed_at"]) <= 30
            and data["source"] == "accessibility" and isinstance(data["state"], str) and data["state"] in STATES
            and type(data["truncated"]) is bool and (data["state"] != "ok" or not data["truncated"]))
    # This sidebar format exposes individual agents only. A primary badge,
    # a shared Bot or visual grouping never creates a reporting relationship.
    require(data["links"] == [] and data["hierarchy"] == "unknown")
    members = data["members"]
    require(isinstance(members, list) and len(members) <= 256
            and bool(members) == (data["state"] in ("ok", "partial")))
    previous = ""
    for item in members:
        require(isinstance(item, dict) and item.keys() == {"kind", "id"} and item["kind"] == "agent"
                and isinstance(item["id"], str) and ID.fullmatch(item["id"]) and item["id"] > previous)
        previous = item["id"]
    return data


def observe():
    if sys.platform != "darwin":
        return empty("unsupported")
    # Check the selected developer tools first. Running an unconfigured
    # Swift launcher can otherwise show an installation prompt.
    options = dict(env={"PATH": "/usr/bin:/bin"}, cwd="/", stderr=subprocess.DEVNULL)
    try:
        # A broken install is not an unsupported host.
        if SWIFT.is_symlink() or not SWIFT.is_file():
            print("grokbot.swift is missing or is a link; restore the file beside grokbot.py, then retry",
                  file=sys.stderr)
            raise Invalid()
        tools = subprocess.run(["/usr/bin/xcode-select", "--print-path"], **options,
                               stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, timeout=2, check=False)
        # A check killed by a signal says nothing about the host.
        require(tools.returncode >= 0)
        if tools.returncode:
            print("roster reader found no Apple developer tools; run xcode-select --install, then retry",
                  file=sys.stderr)
            return empty("unsupported")
        # The selection can outlive a deleted or moved Xcode.
        if not os.path.isdir(tools.stdout.rstrip(b"\n")):
            print("selected Apple developer tools are missing; run sudo xcode-select --reset, then retry",
                  file=sys.stderr)
            return empty("unsupported")
        # The path may have become a link during the tools check. Never run its target.
        # Windows has no such flag. It gets here only in tests.
        flag = getattr(os, "O_NOFOLLOW", 0)
        with open(SWIFT, "rb", opener=lambda path, flags: os.open(path, flags | flag)) as helper:
            result = subprocess.run(["/usr/bin/swift", "-"], stdin=helper, stdout=subprocess.PIPE,
                                    timeout=25, check=True, **options)
        data = validate(result.stdout, int(time.time()))
        # The helper's own stderr is discarded, so name the setting here.
        if data["state"] == "permission_unavailable":
            print("roster reader lacks Accessibility access; allow the app running it in System Settings > "
                  "Privacy & Security > Accessibility, then retry", file=sys.stderr)
        return data
    except (OSError, subprocess.SubprocessError, ValueError, RecursionError):
        return empty("failed")


if __name__ == "__main__":
    if len(sys.argv) != 1:
        sys.exit("roster reader takes no arguments")
    print(json.dumps(observe(), separators=(",", ":")))
