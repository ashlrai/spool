#!/usr/bin/env python3
"""Batch cloud database writes without splitting one customer's changes.

Read one JSON object from standard input, for example

    {"groups": [
       {"id": "g1", "user_id": "u1", "factory_id": "f1", "sequence": 1,
        "operations": [{"op": "put"}], "bytes": 20},
       {"id": "g2", "user_id": "u1", "factory_id": "f2", "sequence": 1,
        "operations": [{"op": "put"}, {"op": "put"}], "bytes": 30}],
     "max_operations": 10, "max_bytes": 100}

Each group is one customer's write for one factory. `id`, `user_id` and
`factory_id` are nonempty strings. `sequence` is a positive integer and
rises within each user and factory, in input order. `operations` is a list
and is kept whole. `bytes` is the encoded size, a nonnegative integer.
`max_operations` and `max_bytes` are positive integers.

Write one JSON object to standard output

    {"transactions": [{"groups": ["g1", "g2"], "operations": 3, "bytes": 50}],
     "rejected": [], "deferred": []}

Groups stay in input order. A group is added to the current transaction
until the next group would pass either limit, then a new transaction
starts. Different factories may share a transaction. A group larger than
either limit is rejected and never split. Later groups for that same user
and factory are deferred so their order stays. Nothing is written to a
database, and the network is not used.

Malformed input writes an error to standard error, exits 2 and prints
nothing.
"""

import json
import sys


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def text(value, name):
    if not isinstance(value, str) or not value.strip():
        fail(f"{name} must be a nonempty string")
    return value


def whole(value, name, least):
    if type(value) is not int or value < least:
        fail(f"{name} must be an integer of at least {least}")
    return value


def load():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input must be one JSON object")
    if not isinstance(data, dict):
        fail("input must be one JSON object")
    groups = data.get("groups")
    if not isinstance(groups, list):
        fail("groups must be a list")
    limit_ops = whole(data.get("max_operations"), "max_operations", 1)
    limit_bytes = whole(data.get("max_bytes"), "max_bytes", 1)
    seen = set()
    last = {}
    rows = []
    for index, raw in enumerate(groups):
        if not isinstance(raw, dict):
            fail(f"groups[{index}] must be an object")
        row = {
            "id": text(raw.get("id"), f"groups[{index}].id"),
            "user_id": text(raw.get("user_id"), f"groups[{index}].user_id"),
            "factory_id": text(raw.get("factory_id"), f"groups[{index}].factory_id"),
            "sequence": whole(raw.get("sequence"), f"groups[{index}].sequence", 1),
            "operations": raw.get("operations"),
            "bytes": whole(raw.get("bytes"), f"groups[{index}].bytes", 0),
        }
        if not isinstance(row["operations"], list):
            fail(f"groups[{index}].operations must be a list")
        if row["id"] in seen:
            fail(f"groups[{index}].id is repeated")
        seen.add(row["id"])
        key = (row["user_id"], row["factory_id"])
        if key in last and row["sequence"] <= last[key]:
            fail(f"groups[{index}].sequence must rise for its factory")
        last[key] = row["sequence"]
        rows.append(row)
    return rows, limit_ops, limit_bytes


def plan(groups, limit_ops, limit_bytes):
    transactions = []
    rejected = []
    deferred = []
    blocked = set()
    current = None

    def fits(row, batch):
        return (batch["operations"] + len(row["operations"]) <= limit_ops
                and batch["bytes"] + row["bytes"] <= limit_bytes)

    for row in groups:
        key = (row["user_id"], row["factory_id"])
        if key in blocked:
            deferred.append(row["id"])
            continue
        ops = len(row["operations"])
        if ops > limit_ops or row["bytes"] > limit_bytes:
            rejected.append(row["id"])
            blocked.add(key)
            continue
        if current is None or not fits(row, current):
            current = {"groups": [], "operations": 0, "bytes": 0}
            transactions.append(current)
        current["groups"].append(row["id"])
        current["operations"] += ops
        current["bytes"] += row["bytes"]
    return {"transactions": transactions, "rejected": rejected, "deferred": deferred}


def main():
    groups, limit_ops, limit_bytes = load()
    json.dump(plan(groups, limit_ops, limit_bytes), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
