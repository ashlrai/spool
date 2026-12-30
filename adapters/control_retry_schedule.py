#!/usr/bin/env python3
"""Plan cloud control retries without running operations or changing the queue.

Read one UTF-8 JSON object from standard input. All fields are required.

    {"now": 100, "base_delay": 10, "max_delay": 60, "max_attempts": 5,
     "operations": [
        {"id": "a", "user_id": "u", "factory_id": "f", "kind": "checkpoint",
         "status": "failed", "failure_class": "temporary", "attempt_count": 1,
         "last_attempt_at": 100, "idempotency_key": "save"}]}

IDs and keys are nonblank strings. Repeated operation IDs must agree. Kinds
are provision, start, stop, checkpoint and meter_flush. Times are nonnegative
Unix seconds. Delays are positive seconds and max_attempts a positive integer.
Attempt counts are nonnegative integers. A failed or pending retry has a
temporary or permanent failure_class, at least one attempt and a last_attempt_at.
A new pending operation has zero attempts and both fields null. Completed and
running operations are skipped and may have null failure and time fields.

Write one JSON object to standard output. For example, a mixed queue can give

    {"ready": ["b"], "future": [{"id": "a", "retry_at": 110.4}],
     "failed": [{"id": "c", "reason": "permanent"}]}

Keep one operation per (user_id, idempotency_key) in first-seen key order.
Completed or running work blocks the key. Permanent failure takes precedence,
then the most attempts, then the latest attempt, then the greatest ID.
Failure reasons are permanent and max_attempts. New work is ready immediately.
The first temporary failure waits base_delay. Each further failure doubles
the delay. Add 0 to 10 percent based on the ID and cap the total at max_delay.
The retry is ready at or after retry_at.

Malformed input writes an error to standard error, exits 2 and prints nothing.
"""

import hashlib
import json
import math
import sys


FIELDS = {"now", "operations", "base_delay", "max_delay", "max_attempts"}
OPERATION = {"id", "user_id", "factory_id", "kind", "status", "failure_class",
             "attempt_count", "last_attempt_at", "idempotency_key"}


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def seconds(value, field):
    if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
        raise ValueError(f"{field} must be finite nonnegative seconds")


def validate(row):
    if not isinstance(row, dict) or row.keys() != OPERATION:
        raise ValueError("invalid operation fields")
    for field in ("id", "user_id", "factory_id", "idempotency_key"):
        if not isinstance(row[field], str) or not row[field].strip():
            raise ValueError(f"{field} must be a nonblank string")
        row[field].encode("utf-8")
    if row["kind"] not in ("provision", "start", "stop", "checkpoint", "meter_flush"):
        raise ValueError("unknown operation kind")
    if row["status"] not in ("pending", "failed", "running", "completed"):
        raise ValueError("unknown operation status")
    if row["failure_class"] not in (None, "temporary", "permanent"):
        raise ValueError("unknown failure class")
    count = row["attempt_count"]
    if type(count) is not int or count < 0:
        raise ValueError("attempt_count must be a nonnegative integer")
    last = row["last_attempt_at"]
    if last is not None:
        seconds(last, "last_attempt_at")
    if row["status"] == "pending" and count == 0:
        if last is not None or row["failure_class"] is not None:
            raise ValueError("new operations cannot have a previous failure or attempt")
    elif row["status"] in ("pending", "failed"):
        if not count or last is None or row["failure_class"] is None:
            raise ValueError("a retry needs a failure class, attempt count and time")


def priority(row):
    # A stale copy must not restart finished work or reset its attempt budget.
    return (row["status"] in ("completed", "running"), row["failure_class"] == "permanent",
            row["attempt_count"], row["last_attempt_at"] or 0, row["id"])


def retry_delay(row, base, maximum):
    try:
        delay = math.ldexp(base, row["attempt_count"] - 1)
    except OverflowError:
        # Even an enormous attempt count only needs the capped delay.
        return maximum
    percent = hashlib.sha256(row["id"].encode()).digest()[0] % 11
    return min(maximum, delay + delay * (percent / 100))


def plan(data):
    if not isinstance(data, dict) or data.keys() != FIELDS:
        raise ValueError(f"expected exactly {', '.join(sorted(FIELDS))}")
    seconds(data["now"], "now")
    for field in ("base_delay", "max_delay"):
        seconds(data[field], field)
        if not data[field]:
            raise ValueError(f"{field} must be positive")
    if type(data["max_attempts"]) is not int or data["max_attempts"] < 1:
        raise ValueError("max_attempts must be a positive integer")
    if not isinstance(data["operations"], list):
        raise ValueError("operations must be a list")

    by_id = {}
    by_key = {}
    for row in data["operations"]:
        validate(row)
        if by_id.setdefault(row["id"], row) != row:
            raise ValueError("conflicting operation ID")
        key = (row["user_id"], row["idempotency_key"])
        if key not in by_key or priority(row) > priority(by_key[key]):
            by_key[key] = row

    ready, future, failed = [], [], []
    for row in by_key.values():
        if row["status"] in ("completed", "running"):
            continue
        name = row["id"]
        if row["failure_class"] == "permanent":
            failed.append(dict(id=name, reason="permanent"))
        elif row["attempt_count"] >= data["max_attempts"]:
            failed.append(dict(id=name, reason="max_attempts"))
        elif row["attempt_count"] == 0:
            ready.append(name)
        else:
            at = row["last_attempt_at"] + retry_delay(row, data["base_delay"], data["max_delay"])
            if at <= data["now"]:
                ready.append(name)
            else:
                future.append(dict(id=name, retry_at=at))
    return dict(ready=ready, future=future, failed=failed)


if __name__ == "__main__":
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique)
        print(json.dumps(plan(data), allow_nan=False, separators=(",", ":")))
    except (ValueError, OverflowError, RecursionError) as error:
        print(f"control retry: {error}", file=sys.stderr)
        sys.exit(2)
