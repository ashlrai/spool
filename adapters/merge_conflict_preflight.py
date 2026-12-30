#!/usr/bin/env python3
"""Drop ready changes that already conflict, before shared checks start.

Read one JSON object from standard input, for example

    {"ready": [{"id": "a", "paths": ["src/a"], "head": "a-head"},
               {"id": "b", "paths": ["src/a"], "head": "b-head"},
               {"id": "c", "paths": ["src/a"], "head": "c-head"}],
     "results": [{"changes": ["a", "b"],
                  "heads": {"a": "a-head", "b": "b-head"},
                  "conflict": true}]}

ready lists the changes in queue order. Each has a unique nonblank string
id, a list of nonempty changed paths, and head, the change's current head
identifier, a nonblank string. results lists pairwise merge outcomes tried
before: changes names two different change ids, heads gives the head
identifier each of them had at the time, and conflict is a boolean. A
result is current only while both changes still sit at the recorded heads.

Changes are kept in queue order. A change is deferred when a current
conflict names it and an earlier kept change; every earlier kept change
that caused the deferral is recorded. A result recorded against a head
that moved on is stale and ignored, so it neither defers a change nor
counts as a merge check. Two kept changes that touch the same path
without a current result both stay and their pair is asked for a merge
check; disjoint changes need none. A deferred change defers nothing
itself. Nothing is merged.

Write one JSON object

    {"kept": ["a", "c"],
     "deferred": [{"id": "b", "blocked_by": ["a"]}],
     "checks": [["a", "c"]]}

Malformed input prints an error on stderr, exits 2 and writes nothing on
stdout.
"""

import json
import sys


def unique_fields(pairs):
    # A repeated field could silently replace the ready queue.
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


def paths(record, field):
    names = []
    for i, name in enumerate(items(record, field)):
        if not isinstance(name, str) or not name.strip() or "\0" in name:
            raise ValueError(f"{field}[{i}] must be a nonempty path")
        names.append(name)
    return names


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
            files = paths(change, "paths")
            head = text(change.get("head"), "head")
        except ValueError as error:
            raise ValueError(f"ready[{i}]: {error}") from error
        rows.append({"id": identifier, "paths": files, "head": head})
    return rows


def merge_results(request):
    rows = []
    for i, outcome in enumerate(items(request, "results")):
        try:
            if not isinstance(outcome, dict):
                raise ValueError("expected an object")
            pair = items(outcome, "changes")
            if len(pair) != 2:
                raise ValueError("changes must name exactly two changes")
            a = text(pair[0], "changes[0]")
            b = text(pair[1], "changes[1]")
            if a == b:
                raise ValueError("changes must name two different changes")
            heads = outcome.get("heads")
            if not isinstance(heads, dict) or set(heads) != {a, b}:
                raise ValueError("heads must name exactly the two changes")
            for name in (a, b):
                text(heads[name], f"heads.{name}")
            conflict = outcome.get("conflict")
            if type(conflict) is not bool:
                raise ValueError("conflict must be a boolean")
        except ValueError as error:
            raise ValueError(f"results[{i}]: {error}") from error
        rows.append((frozenset((a, b)), heads, conflict))
    return rows


def current_results(ready, results):
    head_of = {change["id"]: change["head"] for change in ready}
    current = {}
    for pair, heads, conflict in results:
        a, b = pair
        if a not in head_of or b not in head_of:
            continue
        if heads[a] != head_of[a] or heads[b] != head_of[b]:
            continue
        previous = current.get(pair)
        if previous is not None and previous != conflict:
            raise ValueError(f"results disagree on {a} and {b}")
        current[pair] = conflict
    return current


def plan(request):
    if not isinstance(request, dict):
        raise ValueError("expected a JSON object")
    ready = ready_changes(request)
    current = current_results(ready, merge_results(request))
    paths_of = {change["id"]: set(change["paths"]) for change in ready}

    kept = []
    deferred = []
    checks = []
    for change in ready:
        identifier = change["id"]
        own = paths_of[identifier]
        blocked_by = []
        unchecked = []
        for other in kept:
            outcome = current.get(frozenset((other, identifier)))
            if outcome is True:
                blocked_by.append(other)
            elif outcome is None and own & paths_of[other]:
                unchecked.append([other, identifier])
        if blocked_by:
            deferred.append({"id": identifier, "blocked_by": blocked_by})
            continue
        kept.append(identifier)
        checks.extend(unchecked)
    return {"kept": kept, "deferred": deferred, "checks": checks}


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
