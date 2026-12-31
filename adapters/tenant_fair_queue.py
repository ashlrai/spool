#!/usr/bin/env python3
"""Dispatch queued jobs fairly across tenants without a concurrency cap.

Read one JSON object from standard input, for example

    {"slots": 3, "cursor": "bob",
     "tenants": [{"user": "amy", "entitled": true,
                  "jobs": [{"id": "j1", "cost": 1.5}, {"id": "j2", "cost": 3}]},
                 {"user": "bob", "entitled": false, "jobs": []}]}

`slots` is the number of worker slots to fill this round. Each tenant names
a user id, an `entitled` flag, and its queued jobs in dispatch order, each
with a nonempty string id and a nonnegative cost estimate. User ids are
unique across tenants and job ids are unique within a tenant. `cursor` is
optional: absent or null starts the rotation at the first tenant, a user id
starts it at that tenant (the value the previous round returned).

Output is one JSON object, for example

    {"dispatch": [{"tenant": "amy", "job": "j1", "cost": 1.5}],
     "skipped": ["bob"], "cursor": "amy"}

Entitled tenants share the slots by weighted round-robin: a tenant's weight
is the number of queued jobs, and each pick goes to the tenant that has
used the smallest share of its weight, scanning from the cursor on ties.
Each tenant's jobs keep their queue order. Every slot is filled while an
entitled tenant still has jobs; there is no per-tenant or global
concurrency cap. `skipped` lists the unentitled tenant user ids, which get
no dispatch. `cursor` names the tenant the next round resumes from, and is
the input cursor unchanged when nothing was dispatched.

Malformed input: an error on standard error, exit code 2, nothing on
standard output.
"""

from decimal import Decimal, InvalidOperation
from fractions import Fraction
import json
import math
import sys


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def decimal(text):
    try:
        value = Decimal(text)
    except InvalidOperation:
        raise ValueError("number out of range") from None
    if not math.isfinite(value):
        raise ValueError("expected a finite number")
    return value


def number(value, field):
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError(f"{field} must be a nonnegative number")
    return value


def identifier(value):
    return isinstance(value, str) and bool(value.strip())


def check_tenant(row):
    if not isinstance(row, dict) or not identifier(row.get("user")):
        raise ValueError("tenants must contain objects with nonempty string users")
    if type(row["entitled"]) is not bool:
        raise ValueError("entitled must be a boolean")
    jobs = row["jobs"]
    if not isinstance(jobs, list):
        raise ValueError("jobs must be a list")
    seen = set()
    for entry in jobs:
        if not isinstance(entry, dict) or not identifier(entry.get("id")):
            raise ValueError("jobs must contain objects with nonempty string IDs")
        if entry["id"] in seen:
            raise ValueError("duplicate job id within a tenant")
        seen.add(entry["id"])
        number(entry["cost"], "cost")


def compact(cost):
    return int(cost) if cost == int(cost) else float(cost)


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    slots = data["slots"]
    if type(slots) is not int or slots < 0:
        raise ValueError("slots must be a nonnegative integer")
    rows = data["tenants"]
    if not isinstance(rows, list):
        raise ValueError("tenants must be a list")
    users = set()
    for row in rows:
        check_tenant(row)
        if row["user"] in users:
            raise ValueError("duplicate user in tenants")
        users.add(row["user"])

    cursor = data.get("cursor")
    start = 0
    if cursor is not None:
        if not identifier(cursor):
            raise ValueError("cursor must be null or a user id")
        if cursor not in users:
            raise ValueError("cursor names an unknown tenant")
        start = next(i for i, row in enumerate(rows) if row["user"] == cursor)

    order = rows[start:] + rows[:start]
    weight = {row["user"]: len(row["jobs"]) for row in rows if row["entitled"]}
    used = dict.fromkeys(weight, 0)
    position = {row["user"]: i for i, row in enumerate(rows)}
    dispatch, last = [], -1
    for _ in range(slots):
        pick, share = None, None
        for row in order:
            user = row["user"]
            if user not in weight or used[user] == weight[user]:
                continue
            current = Fraction(used[user], weight[user])
            if share is None or current < share:
                pick, share = row, current
        if pick is None:
            break
        user = pick["user"]
        entry = pick["jobs"][used[user]]
        used[user] += 1
        dispatch.append({"tenant": user, "job": entry["id"],
                         "cost": compact(entry["cost"])})
        last = position[user]

    skipped = [row["user"] for row in rows if not row["entitled"]]
    if last >= 0:
        cursor = rows[(last + 1) % len(rows)]["user"]
    return dict(dispatch=dispatch, skipped=skipped, cursor=cursor)


if __name__ == "__main__":
    try:
        data = json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=unique,
                          parse_float=decimal, parse_constant=decimal)
        result = plan(data)
    except KeyError as error:
        sys.stderr.write(f"tenant fair queue: missing field {error}\n")
        sys.exit(2)
    except (ValueError, RecursionError) as error:
        sys.stderr.write(f"tenant fair queue: invalid input: {error}\n")
        sys.exit(2)
    print(json.dumps(result, separators=(",", ":")))
