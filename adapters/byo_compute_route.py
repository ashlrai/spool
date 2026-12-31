#!/usr/bin/env python3
"""Propose cloud job assignments from one JSON object on standard input.

    {"now": 100, "user_id": "u1", "allow_paid_compute": false,
     "jobs": [{"id": "a", "required_os": "linux", "capabilities": ["test"],
               "estimated_units": 1.5},
              {"id": "b", "required_os": "linux", "capabilities": ["build"],
               "estimated_units": 1}],
     "resources": [{"id": "r", "owner_user_id": "u1", "kind": "computer",
                    "online": true, "last_heartbeat": 95, "os": "linux",
                    "capabilities": ["build", "test"], "free_slots": 1,
                    "remaining_units": 3, "resets_at": 200}]}

IDs, OS names and capabilities are nonempty strings. IDs are unique within
each list. Times are seconds on one clock. Times and units are nonnegative
numbers and slots are nonnegative integers. A null heartbeat or balance is
unknown and cannot be used. Reject arithmetic that would round at 10,000
significant digits.

Assign jobs in input order to the user's online resources with a heartbeat
in the last 60 seconds and a reset still ahead. Prefer computer and
local_model, then subscription, then spool if allowed. Within each group
use the earliest reset first, breaking ties by input order.

Write one JSON object with job and resource IDs. Only spool is billable.

    {"assignments": [{"job": "a", "resource": "r", "billable": false}],
     "unassigned": [{"job": "b", "reason": "insufficient capacity"}]}

Malformed input writes an error to stderr, nothing to stdout, and exits 2.
"""

from decimal import Decimal, DecimalException, Inexact, localcontext
import json
import sys

PREFERENCE = {"computer": 0, "local_model": 0, "subscription": 1, "spool": 2}


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def invalid_constant(value):
    raise ValueError(f"{value} is not a JSON number")


def text(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonempty string")
    value.encode("utf-8")  # Reject unpaired surrogates accepted by json.loads.


def number(row, field, *, nullable=False):
    value = row.get(field)
    if nullable and field in row and value is None:
        return None
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError(f"{field} must be a nonnegative number")
    return value


def records(data, group, os_field):
    rows = data.get(group)
    if not isinstance(rows, list):
        raise ValueError(f"{group} must be a list")
    seen = set()
    for row in rows:
        if not isinstance(row, dict):
            raise ValueError(f"{group} must contain objects")
        text(row.get("id"), "id")
        if row["id"] in seen:
            raise ValueError(f"duplicate id in {group}")
        seen.add(row["id"])
        text(row.get(os_field), os_field)
        if not isinstance(row.get("capabilities"), list):
            raise ValueError("capabilities must be a list")
        for label in row["capabilities"]:
            text(label, "capability")
        yield dict(row, capabilities=set(row["capabilities"]))


def available(data):
    now = data["now"]
    for row in records(data, "resources", "os"):
        text(row.get("owner_user_id"), "owner_user_id")
        text(row.get("kind"), "kind")
        if row["kind"] not in PREFERENCE:
            raise ValueError("unknown resource kind")
        if type(row.get("online")) is not bool:
            raise ValueError("online must be a boolean")
        if type(row.get("free_slots")) is not int or row["free_slots"] < 0:
            raise ValueError("free_slots must be a nonnegative integer")
        reset = number(row, "resets_at")
        beat = number(row, "last_heartbeat", nullable=True)
        remaining = number(row, "remaining_units", nullable=True)

        if row["owner_user_id"] != data["user_id"] or not row["online"]:
            continue
        if beat is None or not 0 <= now - beat <= 60:
            continue
        if remaining is not None and reset > now:
            yield row


def choose(resources, job, allow_paid):
    reason = "no matching online resource"
    for row in resources:
        if row["os"] != job["required_os"] or not job["capabilities"] <= row["capabilities"]:
            continue
        if not row["free_slots"] or row["remaining_units"] < job["estimated_units"]:
            reason = "insufficient capacity"
            continue
        # Paid workers sort last, so all included options have been tried.
        if row["kind"] == "spool" and not allow_paid:
            return None, "paid compute not allowed"
        return row, None
    return None, reason


def route(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    text(data.get("user_id"), "user_id")
    number(data, "now")
    if type(data.get("allow_paid_compute")) is not bool:
        raise ValueError("allow_paid_compute must be a boolean")
    resources = sorted(available(data), key=lambda r: (PREFERENCE[r["kind"]], r["resets_at"]))

    assignments, unassigned = [], []
    for job in records(data, "jobs", "required_os"):
        units = number(job, "estimated_units")
        row, reason = choose(resources, job, data["allow_paid_compute"])
        if row is None:
            unassigned.append({"job": job["id"], "reason": reason})
            continue
        row["free_slots"] -= 1
        row["remaining_units"] -= units
        assignments.append({"job": job["id"], "resource": row["id"],
                            "billable": row["kind"] == "spool"})
    return {"assignments": assignments, "unassigned": unassigned}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), parse_float=Decimal,
                          parse_constant=invalid_constant, object_pairs_hook=unique)
        # As in plan allocation, never round a balance into a paid fallback.
        with localcontext() as context:
            context.prec = 10_000
            context.traps[Inexact] = True
            result = route(data)
    except (ValueError, DecimalException, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
