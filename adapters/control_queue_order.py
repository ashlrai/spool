#!/usr/bin/env python3
"""Plan one drain of the hosted control queue without changing it.

Read one JSON object from standard input, for example

    {"now": 100, "operations": [
        {"id": "a", "user_id": "u", "factory_id": "f", "kind": "start",
         "sequence": 1, "state": "pending", "lease_expires_at": null}]}

IDs are nonblank strings. Operation IDs are global and repeats must agree.
Kinds are provision, start, stop, checkpoint and meter_flush. Sequence is a
nonnegative integer. State is pending, running or completed. Times are
nonnegative Unix seconds. Only running operations require a non-null expiry.

Write one JSON object such as {"ready": ["a"], "combined": {}} to stdout.
Ready IDs can run in parallel, one per (user_id, factory_id) in sorted order.
The first unfinished operation by (sequence, id) is ready unless any running
lease for that factory expires after now. An expired retry keeps its ID.
For each run of pending starts, combined maps each later ID to the first,
even if it is still waiting. Complete those IDs with the retained start.
"""

from collections import defaultdict
from decimal import Decimal, InvalidOperation
import json
from operator import itemgetter
import sys


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def check_time(value):
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError("expected a nonnegative time")


def validate(row):
    fields = {"id", "user_id", "factory_id", "kind", "sequence", "state", "lease_expires_at"}
    if not isinstance(row, dict) or row.keys() != fields:
        raise ValueError("invalid operation fields")
    for field in ("id", "user_id", "factory_id"):
        if not isinstance(row[field], str) or not row[field].strip():
            raise ValueError(f"{field} must be a nonblank string")
    if row["kind"] not in ("provision", "start", "stop", "checkpoint", "meter_flush"):
        raise ValueError("unknown operation kind")
    if type(row["sequence"]) is not int or row["sequence"] < 0:
        raise ValueError("sequence must be a nonnegative integer")
    if row["state"] not in ("pending", "running", "completed"):
        raise ValueError("unknown operation state")
    if row["state"] == "running" or row["lease_expires_at"] is not None:
        check_time(row["lease_expires_at"])


def plan(data):
    if not isinstance(data, dict) or data.keys() != {"now", "operations"}:
        raise ValueError("expected now and operations")
    check_time(data["now"])
    if not isinstance(data["operations"], list):
        raise ValueError("operations must be a list")

    by_id = {}
    for row in data["operations"]:
        validate(row)
        if by_id.setdefault(row["id"], row) != row:
            raise ValueError("conflicting operation ID")

    queues = defaultdict(list)
    for row in by_id.values():
        queues[row["user_id"], row["factory_id"]].append(row)

    ready = []
    combined = {}
    for factory in sorted(queues):
        queue = queues[factory]
        queue.sort(key=itemgetter("sequence", "id"))
        # A live lease anywhere in the queue also blocks an earlier pending row.
        busy = any(row["state"] == "running" and row["lease_expires_at"] > data["now"]
                   for row in queue)
        first_start = None
        for row in queue:
            if not busy and row["state"] != "completed":
                ready.append(row["id"])
                busy = True

            # Even a completed stop or checkpoint separates two runs of starts.
            if row["state"] != "pending" or row["kind"] != "start":
                first_start = None
            elif first_start is None:
                first_start = row["id"]
            else:
                combined[row["id"]] = first_start
    return dict(ready=ready, combined=combined)


if __name__ == "__main__":
    try:
        data = json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=unique,
                          parse_float=Decimal)
        result = plan(data)
    except (ValueError, InvalidOperation, RecursionError) as error:
        print(f"control queue: {error}", file=sys.stderr)
        sys.exit(2)
    print(json.dumps(result, separators=(",", ":")))
