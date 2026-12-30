#!/usr/bin/env python3
"""Order ready changes into merge groups so the oldest never starves.

Read one JSON object from standard input, for example

    {"now": 100,
     "in_flight": [{"files": ["src/old"]}],
     "ready": [{"id": "docs", "files": ["docs/x"], "ready_at": 10,
                "repairs_main": false},
               {"id": "fix", "files": ["docs/x"], "ready_at": 90,
                "repairs_main": true},
               {"id": "api", "files": ["src/api"], "ready_at": 60,
                "repairs_main": false}]}

"now" is a nonnegative time in seconds. "ready" lists changes waiting for a
merge group; each needs a unique nonblank string "id", a nonempty list of
nonempty "files" paths, a nonnegative "ready_at" time and a "repairs_main"
boolean. "in_flight" lists the changes already being merged; each needs the
same kind of "files" list. Other fields are ignored.

Changes that repair main form the first priority class, the rest the
second. Within a class, the earlier "ready_at" sorts first and ties break
by id. Working through that order, each change joins the earliest group
that comes after every group holding an earlier change that shares a file.
The in-flight changes are the initial group: a change overlapping one of
them starts in a later group, while a disjoint one may go at once. Groups
have no size or count limit, so disjoint changes always share a group and a
later change never overtakes an earlier one that touches the same file.

Write the groups in order and how long each change already waited

    {"groups": [["fix", "api"], ["docs"]],
     "waiting": {"docs": 90, "fix": 10, "api": 40}}

"waiting" maps each ready id to "now" minus "ready_at", never below zero.
Malformed input prints an error on stderr, exits 2 and writes nothing on
stdout.
"""

import json
import math
import sys


def unique_fields(pairs):
    # A repeated field could silently replace part of the request.
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def invalid_number(value):
    raise ValueError(f"invalid JSON number {value}")


def items(record, field):
    values = record.get(field)
    if not isinstance(values, list):
        raise ValueError(f"{field} must be a list")
    return values


def text(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    return value


def files_of(record, field):
    names = set()
    for i, name in enumerate(items(record, field)):
        if not isinstance(name, str) or not name.strip() or "\0" in name:
            raise ValueError(f"{field}[{i}] must be a nonempty path")
        names.add(name)
    return names


def seconds_of(record, field):
    value = record.get(field)
    if type(value) not in (int, float) or not math.isfinite(value):
        raise ValueError(f"{field} must be a finite number")
    if value < 0:
        raise ValueError(f"{field} must be nonnegative")
    return value


def in_flight_files(request):
    held = set()
    for i, change in enumerate(items(request, "in_flight")):
        try:
            if not isinstance(change, dict):
                raise ValueError("expected an object")
            held |= files_of(change, "files")
        except ValueError as error:
            raise ValueError(f"in_flight[{i}]: {error}") from error
    return held


def ready_changes(request):
    seen = set()
    rows = []
    for i, change in enumerate(items(request, "ready")):
        try:
            if not isinstance(change, dict):
                raise ValueError("expected an object")
            identifier = text(change.get("id"), "id")
            if identifier in seen:
                raise ValueError("duplicate change id")
            seen.add(identifier)
            repairs = change.get("repairs_main")
            if type(repairs) is not bool:
                raise ValueError("repairs_main must be a boolean")
            rows.append({
                "id": identifier,
                "files": files_of(change, "files"),
                "ready_at": seconds_of(change, "ready_at"),
                "repairs_main": repairs,
            })
        except ValueError as error:
            raise ValueError(f"ready[{i}]: {error}") from error
    return rows


def plan(request):
    if not isinstance(request, dict):
        raise ValueError("expected a JSON object")
    now = seconds_of(request, "now")
    held = in_flight_files(request)
    ready = ready_changes(request)
    ready.sort(key=lambda c: (not c["repairs_main"], c["ready_at"], c["id"]))

    groups = []
    for change in ready:
        # Group 0 runs beside what is in flight, so an overlap forces one later.
        target = 1 if change["files"] & held else 0
        for index, group in enumerate(groups):
            if change["files"] & group["files"]:
                target = max(target, index + 1)
        while len(groups) <= target:
            groups.append({"ids": [], "files": set()})
        groups[target]["ids"].append(change["id"])
        groups[target]["files"] |= change["files"]

    return {
        "groups": [group["ids"] for group in groups if group["ids"]],
        "waiting": {
            change["id"]: max(0, now - change["ready_at"]) for change in ready
        },
    }


def main():
    try:
        request = json.load(sys.stdin.buffer, object_pairs_hook=unique_fields,
                            parse_constant=invalid_number)
        result = plan(request)
    except (ValueError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
