#!/usr/bin/env python3
"""Split the checks a change needs across shards.

Pass one JSON object on standard input to python3 -B check_shards.py.

    {"checks": [{"id": "lint", "files": ["src/**"], "duration": 4}],
     "changed": ["src/main.rs"], "shards": 2}

A file pattern that ends in `/**` matches every path under that folder.
Any other pattern matches that path exactly. A check runs when a changed
file matches one of its patterns. Checks that do not run are listed in
`skipped`, in input order.

Checks that run are placed longest first. Each goes into the shard whose
time so far is least; a tie keeps the earlier shard. The output lists
`shards`, each with `checks` and `seconds`, and `skipped`. Empty shards
stay in the list when there are more shards than checks.

Exit 2 for bad input, with a message on stderr and nothing on stdout.
"""

import json
import sys


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def matches(pattern, path):
    if pattern.endswith("/**"):
        prefix = pattern[:-3]
        return path == prefix or path.startswith(prefix + "/")
    return path == pattern


def reads(check, changed):
    return any(matches(pattern, path) for pattern in check["files"] for path in changed)


def plan(data):
    if not isinstance(data, dict):
        fail("input must be an object")
    checks = data.get("checks")
    changed = data.get("changed")
    shards = data.get("shards")
    if not isinstance(checks, list) or not isinstance(changed, list):
        fail("checks and changed must be lists")
    if not isinstance(shards, int) or isinstance(shards, bool) or shards < 1:
        fail("shards must be a positive integer")
    if any(not isinstance(path, str) or not path for path in changed):
        fail("changed files must be nonblank strings")
    seen = set()
    ready = []
    skipped = []
    for check in checks:
        if not isinstance(check, dict):
            fail("each check must be an object")
        identifier = check.get("id")
        files = check.get("files")
        duration = check.get("duration")
        if not isinstance(identifier, str) or not identifier.strip():
            fail("check id must be a nonblank string")
        if identifier in seen:
            fail("check id occurs twice")
        seen.add(identifier)
        if not isinstance(files, list) or any(not isinstance(item, str) or not item for item in files):
            fail("check files must be nonblank strings")
        if not isinstance(duration, (int, float)) or isinstance(duration, bool) or duration < 0:
            fail("check duration must be a nonnegative number")
        if reads(check, changed):
            ready.append((identifier, duration))
        else:
            skipped.append(identifier)
    ready.sort(key=lambda item: (-item[1], item[0]))
    bins = [{"checks": [], "seconds": 0} for _ in range(shards)]
    for identifier, duration in ready:
        target = min(range(shards), key=lambda index: (bins[index]["seconds"], index))
        bins[target]["checks"].append(identifier)
        bins[target]["seconds"] += duration
    return {"shards": bins, "skipped": skipped}


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(plan(data), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
