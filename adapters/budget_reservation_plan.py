#!/usr/bin/env python3
"""Plan parallel starts against one user's billing period without writing state.

Read one UTF-8 JSON object from stdin, for example

    {"now": 100, "user_id": "u1", "period": "p1",
     "cap_cents": 100, "settled_cents": 20,
     "reservations": [{"job_id": "a", "amount_cents": 30, "expires_at": 110}],
     "requests": [{"job_id": "b", "user_id": "u1", "estimated_cents": 60},
                  {"job_id": "c", "user_id": "u1", "estimated_cents": 40}]}

IDs and period are nonblank strings. Money is in nonnegative integer cents.
Times are nonnegative Unix seconds. Reservations default to the input user_id
and period. Only matching reservations with expires_at > now count. Active
copies for the same job must agree. Requests must belong to the input user.

Write one JSON object to stdout. For the example above the result is

    {"new_reservations": [{"job_id": "c", "user_id": "u1", "period": "p1",
                           "amount_cents": 40}],
     "existing_reservations": [{"job_id": "a", "user_id": "u1", "period": "p1",
                                "amount_cents": 30, "expires_at": 110}],
     "deferred": [{"job_id": "b", "reason": "spend_cap"}],
     "remaining_cents": 10}

Each job appears once. Active reservations take precedence, then requests in
input order. Zero cents represents customer-owned work. At zero remaining
cents even that work waits. The caller sets expiry when saving new reservations.
Malformed input writes an error to stderr, leaves stdout empty and exits 2.
"""

import json
import sys


def identifier(row, field, default=None):
    value = row.get(field, default)
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    return value


def integer(row, field):
    value = row.get(field)
    if type(value) is not int or value < 0:
        raise ValueError(f"{field} must be a nonnegative integer")
    return value


def rows(data, field):
    items = data.get(field)
    if not isinstance(items, list) or not all(isinstance(row, dict) for row in items):
        raise ValueError(f"{field} must be a list of objects")
    return items


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object")
    now = integer(data, "now")
    user = identifier(data, "user_id")
    period = identifier(data, "period")
    balance = integer(data, "cap_cents") - integer(data, "settled_cents")

    active = {}
    for row in rows(data, "reservations"):
        job = identifier(row, "job_id")
        owner = identifier(row, "user_id", user)
        billing_period = identifier(row, "period", period)
        amount = integer(row, "amount_cents")
        expiry = integer(row, "expires_at")
        if owner != user or billing_period != period or expiry <= now:
            continue
        held = dict(job_id=job, user_id=user, period=period,
                    amount_cents=amount, expires_at=expiry)
        if active.setdefault(job, held) != held:
            raise ValueError("conflicting active reservations for a job")

    remaining = max(0, balance - sum(row["amount_cents"] for row in active.values()))
    seen = set(active)
    new, deferred = [], []
    for row in rows(data, "requests"):
        job = identifier(row, "job_id")
        if identifier(row, "user_id") != user:
            raise ValueError("request belongs to a different user")
        cost = integer(row, "estimated_cents")
        if job in seen:
            continue
        seen.add(job)
        if remaining == 0 or cost > remaining:
            deferred.append(dict(job_id=job, reason="spend_cap"))
            continue
        new.append(dict(job_id=job, user_id=user, period=period, amount_cents=cost))
        remaining -= cost

    return dict(new_reservations=new, existing_reservations=list(active.values()),
                deferred=deferred, remaining_cents=remaining)


def unique_fields(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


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
    except (ValueError, RecursionError) as error:
        print(f"invalid input ({error})", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
