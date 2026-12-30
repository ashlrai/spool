#!/usr/bin/env python3
"""Fit the most useful project context into an agent's first prompt.

Read one UTF-8 JSON object from stdin, for example

    {"max_bytes": 9,
     "files": ["src/main.py"],
     "candidates": [{"path": "AGENTS.md", "text": "rules", "required": true, "relevance": 0.1},
                    {"path": "src/main.py", "text": "code", "required": false, "relevance": 0.9},
                    {"path": "docs/x.md", "text": "notes", "required": false, "relevance": 0.4}]}

`max_bytes` is a nonnegative integer, the most UTF-8 bytes the selection may
take. `files` names the paths the job itself asked for, most wanted first;
an empty or missing list names none. Each candidate in `candidates` has a
nonempty `path`, its whole `text`, a boolean `required` flag (default false)
and a finite numeric `relevance` score (default 0).

Required candidates come first, in input order. If they alone exceed the
budget the run is an error rather than a truncated answer. Files the job
named follow in the order given, then the remaining candidates by descending
relevance, ties broken by path. Whole files only: a candidate that does not
fit is skipped, and a smaller one later still may fit. Two candidates with
the same path must carry the same text; the merged entry is required if
either is and keeps the higher score. A named file with no candidate is
omitted, and no path is offered twice.

Write one JSON object to stdout. For the example above the result is

    {"included": [{"path": "AGENTS.md", "text": "rules", "bytes": 5},
                  {"path": "src/main.py", "text": "code", "bytes": 4}],
     "omitted": [{"path": "docs/x.md", "reason": "over_budget"}],
     "total_bytes": 9}

`included` keeps the selection order and each entry has `path`, `text` and
its UTF-8 `bytes`. `omitted` gives every skipped path once, with `reason`
`over_budget` or `no_candidate`. `total_bytes` is the sum of included bytes.

Malformed input, conflicting text for one path, or required context that
does not fit writes an error to stderr, leaves stdout empty and exits 2.
Nothing but the streams is read or written: no network, no files, no state.
"""

import json
import math
import sys


class Refused(Exception):
    """Well formed input that cannot be satisfied."""


def nonempty(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonempty string")
    return value


def parse(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object")
    budget = data.get("max_bytes")
    if type(budget) is not int or budget < 0:
        raise ValueError("max_bytes must be a nonnegative integer")
    named = data.get("files", [])
    if not isinstance(named, list):
        raise ValueError("files must be a list of nonempty strings")
    for path in named:
        nonempty(path, "files")
    offered = data.get("candidates", [])
    if not isinstance(offered, list) or not all(isinstance(row, dict) for row in offered):
        raise ValueError("candidates must be a list of objects")
    merged = {}
    for row in offered:
        path = nonempty(row.get("path"), "path")
        text = row.get("text")
        if not isinstance(text, str):
            raise ValueError("text must be a string")
        required = row.get("required", False)
        if type(required) is not bool:
            raise ValueError("required must be a boolean")
        relevance = row.get("relevance", 0)
        if type(relevance) not in (int, float) or not math.isfinite(relevance):
            raise ValueError("relevance must be a finite number")
        found = merged.get(path)
        if found is None:
            merged[path] = dict(path=path, text=text, required=required,
                                relevance=relevance, bytes=len(text.encode("utf-8")))
        elif found["text"] != text:
            raise ValueError("conflicting text for one path")
        else:
            found["required"] = found["required"] or required
            found["relevance"] = max(found["relevance"], relevance)
    return budget, named, merged


def plan(data):
    budget, named, merged = parse(data)
    included, omitted, used, seen = [], [], 0, set()
    required = [row for row in merged.values() if row["required"]]
    if sum(row["bytes"] for row in required) > budget:
        raise Refused("required context does not fit the budget")

    def offer(path):
        nonlocal used
        if path in seen:
            return
        seen.add(path)
        row = merged.get(path)
        if row is None:
            omitted.append(dict(path=path, reason="no_candidate"))
        elif used + row["bytes"] > budget:
            omitted.append(dict(path=path, reason="over_budget"))
        else:
            included.append(dict(path=path, text=row["text"], bytes=row["bytes"]))
            used += row["bytes"]

    for row in required:
        offer(row["path"])
    for path in named:
        offer(path)
    rest = sorted((row for row in merged.values() if not row["required"]),
                  key=lambda row: (-row["relevance"], row["path"]))
    for row in rest:
        offer(row["path"])
    return dict(included=included, omitted=omitted, total_bytes=used)


def unique_fields(pairs):
    found = dict(pairs)
    if len(found) != len(pairs):
        raise ValueError("a JSON key appears more than once")
    return found


def invalid_number(value):
    raise ValueError("invalid JSON number")


def main():
    try:
        data = json.loads(
            sys.stdin.buffer.read().decode("utf-8"),
            object_pairs_hook=unique_fields,
            parse_constant=invalid_number,
        )
        result = plan(data)
    except Refused as error:
        print(f"cannot satisfy ({error})", file=sys.stderr)
        return 2
    except (ValueError, RecursionError) as error:
        print(f"invalid input ({error})", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
