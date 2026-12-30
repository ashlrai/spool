#!/usr/bin/env python3
"""Plan simultaneous standby restores without acquiring any leases.

Read one UTF-8 JSON object from standard input.

    {"now": 100, "restore_capacity": 1, "factories": [
        {"user_id": "u1", "factory_id": "f1", "primary_heartbeat_at": 75,
         "standby_ready": true, "estimated_restore_seconds": 5,
         "lease_expires_at": 100}]}

All fields are required. IDs are nonblank strings, times and durations are
nonnegative seconds, standby_ready is a boolean and restore_capacity is a
nonnegative integer. Repeated observations of a user and factory must agree
and count once.

Write one JSON object to standard output.

    {"scheduled": [{"user_id": "u1", "factory_id": "f1", "at_risk": false}],
     "deferred": [], "not_ready": [], "still_healthy": []}

Every entry names user_id and factory_id. A heartbeat less than 25 seconds
old or an unexpired lease keeps a factory in still_healthy. Otherwise a
standby that needs startup goes in not_ready with needs_startup set to true.
Ready factories fill scheduled up to capacity, then deferred, in deadline,
user_id and factory_id order. A scheduled restore is at_risk if it would
finish more than 30 seconds after the last primary heartbeat. The caller
must still acquire the lease. Bad input exits 2 with an error on standard
error and nothing on standard output.
"""

from decimal import Context, Decimal, ROUND_DOWN
import json
from operator import itemgetter
import sys


OFFLINE = 25
BUDGET = 30
FACTORY_FIELDS = {"user_id", "factory_id", "primary_heartbeat_at", "standby_ready",
                  "estimated_restore_seconds", "lease_expires_at"}


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def seconds(value, field):
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError(f"{field} must be nonnegative seconds")


def factories(rows):
    if not isinstance(rows, list):
        raise ValueError("factories must be a list")
    seen = {}
    for row in rows:
        if not isinstance(row, dict) or row.keys() != FACTORY_FIELDS:
            raise ValueError("invalid factory fields")
        for field in ("user_id", "factory_id"):
            if not isinstance(row[field], str) or not row[field].strip():
                raise ValueError(f"{field} must be a nonblank string")
            row[field].encode("utf-8")
        for field in ("primary_heartbeat_at", "estimated_restore_seconds", "lease_expires_at"):
            seconds(row[field], field)
        if type(row["standby_ready"]) is not bool:
            raise ValueError("standby_ready must be a boolean")
        key = (row["user_id"], row["factory_id"])
        if seen.setdefault(key, row) != row:
            raise ValueError("conflicting observations of one factory")
    return seen.values()


def identity(row):
    return dict(user_id=row["user_id"], factory_id=row["factory_id"])


def plan(data):
    if not isinstance(data, dict) or data.keys() != {"now", "restore_capacity", "factories"}:
        raise ValueError("expected now, restore_capacity and factories")
    now = data["now"]
    seconds(now, "now")
    capacity = data["restore_capacity"]
    if type(capacity) is not int or capacity < 0:
        raise ValueError("restore_capacity must be a nonnegative integer")

    # Never round a short heartbeat gap up to the offline threshold.
    clock = Context(rounding=ROUND_DOWN)
    ready, not_ready, still_healthy = [], [], []
    for row in factories(data["factories"]):
        age = clock.subtract(now, row["primary_heartbeat_at"])
        if age < OFFLINE or row["lease_expires_at"] > now:
            still_healthy.append(identity(row))
        elif not row["standby_ready"]:
            not_ready.append(dict(identity(row), needs_startup=True))
        else:
            ready.append(row)

    # Every deadline is the last heartbeat plus the same 30 seconds.
    ready.sort(key=itemgetter("primary_heartbeat_at", "user_id", "factory_id"))
    scheduled = []
    for row in ready[:capacity]:
        deadline = row["primary_heartbeat_at"] + BUDGET
        finish = now + row["estimated_restore_seconds"]
        scheduled.append(dict(identity(row), at_risk=deadline < finish))
    deferred = [identity(row) for row in ready[capacity:]]
    return dict(scheduled=scheduled, deferred=deferred, not_ready=not_ready,
                still_healthy=still_healthy)


if __name__ == "__main__":
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique,
                          parse_float=Decimal)
        print(json.dumps(plan(data)))
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"failover burst plan: {error}", file=sys.stderr)
        sys.exit(2)
