#!/usr/bin/env python3
"""Plan cloud sessions without starting or stopping anything.

Read one JSON object from standard input, for example

    {"now": 1000,
     "providers": [{"id": "a", "max_sessions": 3, "remaining": 1.5,
                    "allowed": true, "sessions": [
                        {"id": "s", "state": "idle", "idle_since": 600}]}],
     "queued": [{"id": "j", "providers": ["a"]}]}

IDs are nonempty strings, unique within each list of records. Times are in
seconds. Each session is busy, idle or starting, with idle_since null if
unknown or inapplicable. A provider needs a whole unit of remaining capacity
per job. Null means unknown, so the provider gets no work.

Output lists assignments in queue order. Each names the job, provider and
session (null for a new session). Starts name the job and provider, stops
name the provider and session, and unassigned lists the waiting job IDs.
"""

from collections import deque
from dataclasses import dataclass
from decimal import Decimal, InvalidOperation
from fractions import Fraction
import json
import math
import sys

IDLE_SECONDS = 300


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


def records(parent, field):
    rows = parent[field]
    if not isinstance(rows, list):
        raise ValueError(f"{field} must be a list")
    seen = set()
    for row in rows:
        if not isinstance(row, dict) or not identifier(row.get("id")):
            raise ValueError(f"{field} must contain objects with nonempty string IDs")
        if row["id"] in seen:
            raise ValueError(f"duplicate id in {field}")
        seen.add(row["id"])
        yield row


@dataclass
class Provider:
    id: str
    capacity: Fraction
    slots: int
    available: deque
    used: int = 0

    def can_assign(self):
        return self.used < self.slots and self.used + 1 <= self.capacity

    def priority(self):
        # The smallest share used leaves the greatest share remaining.
        return not self.available, self.used / self.capacity, self.id


def provider(row):
    slots = row["max_sessions"]
    if type(slots) is not int or slots < 0:
        raise ValueError("max_sessions must be a nonnegative integer")
    if type(row["allowed"]) is not bool:
        raise ValueError("allowed must be a boolean")
    remaining = row["remaining"]
    units = 0 if remaining is None else number(remaining, "remaining")
    capacity = Fraction(units if row["allowed"] and units >= 1 else 0)
    available = []
    for session in records(row, "sessions"):
        if session["idle_since"] is not None:
            number(session["idle_since"], "idle_since")
        if session["state"] == "busy":
            slots -= 1
        elif session["state"] in ("idle", "starting"):
            available.append(session)
        else:
            raise ValueError("state must be busy, idle or starting")
    # An idle session can take work immediately, ahead of one still starting.
    available.sort(key=lambda s: (s["state"], s["id"]))
    return Provider(row["id"], capacity, slots, deque(available))


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    now = number(data["now"], "now")
    providers = {row["id"]: provider(row) for row in records(data, "providers")}
    assignments, starts, stops, unassigned = [], [], [], []
    for job in records(data, "queued"):
        names = job["providers"]
        if not isinstance(names, list) or not all(map(identifier, names)):
            raise ValueError("job providers must be a list of nonempty string IDs")
        choices = [providers[name] for name in names
                   if name in providers and providers[name].can_assign()]
        if not choices:
            unassigned.append(job["id"])
            continue
        chosen = min(choices, key=Provider.priority)
        chosen.used += 1
        if chosen.available:
            session = chosen.available.popleft()["id"]
        else:
            session = None
            starts.append({"job": job["id"], "provider": chosen.id})
        assignments.append({"job": job["id"], "provider": chosen.id, "session": session})

    # Compare against one exact cutoff so a tiny positive timestamp stays positive.
    cutoff = Fraction(now) - IDLE_SECONDS if now >= IDLE_SECONDS else -1
    for name in sorted(providers):
        for session in providers[name].available:
            since = session["idle_since"]
            if session["state"] == "idle" and since is not None and since <= cutoff:
                stops.append({"provider": name, "session": session["id"]})
    return dict(assignments=assignments, starts=starts, stops=stops, unassigned=unassigned)


if __name__ == "__main__":
    try:
        data = json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=unique,
                          parse_float=decimal, parse_constant=decimal)
        result = plan(data)
    except KeyError as error:
        sys.exit(f"cloud scale plan: missing field {error}")
    except (ValueError, RecursionError) as error:
        sys.exit(f"cloud scale plan: invalid input: {error}")
    print(json.dumps(result, separators=(",", ":")))
