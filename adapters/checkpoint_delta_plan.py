#!/usr/bin/env python3
"""Plan or apply a delta between two confirmed cloud checkpoints.

Read one JSON object from standard input.

Plan (default, or `"operation": "plan"`):

    {"operation": "plan",
     "confirmed": {"sequence": 3, "epoch": 2,
                   "queue_jobs": [{"id": "a"}], "receipts": [],
                   "run_records": [], "plans": []},
     "current": {"epoch": 2, "queue_jobs": [{"id": "a"}, {"id": "b"}],
                 "receipts": [], "run_records": [], "plans": []},
     "lease_epoch": 2}

`confirmed` is the last confirmed checkpoint: sequence, epoch, and records
grouped as `queue_jobs`, `receipts`, `run_records` and `plans`. Each record
has an `id`. `current` has the same groups and epoch. `lease_epoch` is the
current writer lease.

Only those four groups are allowed. Any other group is malformed. Duplicate
ids in one group are malformed. `current.epoch` must equal `lease_epoch`.

Print either `{"delta": null}` when nothing changed, or

    {"delta": {"base_sequence": 3, "sequence": 4,
               "additions": {"queue_jobs": [{"id": "b"}], ...},
               "replacements": {"queue_jobs": [], ...},
               "deletions": {"queue_jobs": [], ...}}}

Additions and replacements are full records. Deletions are ids. Each list
is sorted by id.

Apply (`"operation": "apply"`):

    {"operation": "apply", "confirmed": {...}, "delta": {...}}

Apply the delta to the last confirmed checkpoint. `delta.base_sequence`
must equal `confirmed.sequence`. Print `{"checkpoint": {...}}` with the
next sequence, the same epoch, and the four groups.

Malformed input: a message on stderr, exit 2, and nothing on stdout. The
message never quotes the input.
"""

import json
import sys

GROUPS = ("queue_jobs", "receipts", "run_records", "plans")


def unique(pairs):
    found = dict(pairs)
    if len(found) != len(pairs):
        raise ValueError("a name is there twice")
    return found


def constant(_):
    raise ValueError("not a JSON number")


def whole(value, name):
    if type(value) is not int or value < 0:
        raise ValueError(f"{name} is not valid")
    return value


def group(checkpoint, name):
    rows = checkpoint.get(name, [])
    if not isinstance(rows, list):
        raise ValueError("a group is not a list")
    seen = {}
    for row in rows:
        if not isinstance(row, dict) or not isinstance(row.get("id"), str) or not row["id"]:
            raise ValueError("a record needs an id")
        if row["id"] in seen:
            raise ValueError("an id is there twice")
        seen[row["id"]] = row
    return seen


def checkpoint_of(value, sequence):
    if not isinstance(value, dict):
        raise ValueError("a checkpoint is a JSON object")
    allowed = set(GROUPS) | {"epoch"} | ({"sequence"} if sequence else set())
    if set(value) - allowed:
        raise ValueError("a group is not allowed")
    epoch = whole(value.get("epoch"), "epoch")
    body = {"epoch": epoch}
    if sequence:
        body["sequence"] = whole(value.get("sequence"), "sequence")
    for name in GROUPS:
        body[name] = group(value, name)
    return body


def sorted_rows(rows):
    return [rows[key] for key in sorted(rows)]


def delta_of(confirmed, current):
    additions, replacements, deletions = {}, {}, {}
    changed = False
    for name in GROUPS:
        before, after = confirmed[name], current[name]
        additions[name] = sorted_rows({key: after[key] for key in after if key not in before})
        replacements[name] = sorted_rows({
            key: after[key] for key in after if key in before and after[key] != before[key]
        })
        deletions[name] = sorted(key for key in before if key not in after)
        changed = changed or additions[name] or replacements[name] or deletions[name]
    if not changed:
        return None
    return {
        "base_sequence": confirmed["sequence"],
        "sequence": confirmed["sequence"] + 1,
        "additions": additions,
        "replacements": replacements,
        "deletions": deletions,
    }


def apply_delta(confirmed, delta):
    if not isinstance(delta, dict):
        raise ValueError("a delta is a JSON object")
    if whole(delta.get("base_sequence"), "base_sequence") != confirmed["sequence"]:
        raise ValueError("the base sequence does not match")
    sequence = whole(delta.get("sequence"), "sequence")
    out = {"sequence": sequence, "epoch": confirmed["epoch"]}
    for name in GROUPS:
        rows = dict(confirmed[name])
        for key in delta.get("deletions", {}).get(name, []):
            if not isinstance(key, str) or key not in rows:
                raise ValueError("a deletion is not valid")
            del rows[key]
        for kind in ("replacements", "additions"):
            incoming = delta.get(kind, {}).get(name, [])
            if not isinstance(incoming, list):
                raise ValueError("a group is not a list")
            for row in incoming:
                if not isinstance(row, dict) or not isinstance(row.get("id"), str) or not row["id"]:
                    raise ValueError("a record needs an id")
                rows[row["id"]] = row
        out[name] = sorted_rows(rows)
    return out


def planned(data):
    if not isinstance(data, dict):
        raise ValueError("input is a JSON object")
    operation = data.get("operation", "plan")
    if operation not in ("plan", "apply"):
        raise ValueError("the operation is not valid")
    confirmed = checkpoint_of(data.get("confirmed"), True)
    if operation == "apply":
        return {"checkpoint": apply_delta(confirmed, data.get("delta"))}
    current = checkpoint_of(data.get("current"), False)
    lease = whole(data.get("lease_epoch"), "lease_epoch")
    if current["epoch"] != lease:
        raise ValueError("the checkpoint epoch is not the lease epoch")
    return {"delta": delta_of(confirmed, current)}


def main():
    try:
        data = json.loads(
            sys.stdin.buffer.read().decode("utf-8"),
            object_pairs_hook=unique, parse_constant=constant)
        out = json.dumps(planned(data), allow_nan=False)
    except (ValueError, RecursionError, TypeError, KeyError):
        print("checkpoint_delta_plan: stdin is not a checkpoint delta in JSON", file=sys.stderr)
        return 2
    print(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
