#!/usr/bin/env python3
"""Turn many heartbeats of factories into few rows to write. No database is contacted.

Read one JSON object from standard input, for example

    {"now": 1000, "max_delay_seconds": 5, "max_rows": 500,
     "leases": [{"user": "ann", "factory": "f1", "epoch": 3}],
     "stored": [{"user": "ann", "factory": "f1", "host": "mac", "received_at": 985}],
     "pending": [{"user": "ann", "factory": "f1", "host": "mac", "epoch": 3, "received_at": 993},
                 {"user": "ann", "factory": "f1", "host": "mac", "epoch": 3, "received_at": 998}]}

Times are in seconds on the clock of the service. A factory belongs to its user, so one
factory ID of two users means two factories. pending can be in any order.

Print one JSON object:

    {"transactions": [[{"user": "ann", "factory": "f1", "host": "mac", "epoch": 3,
                        "received_at": 998}]],
     "deferred": [],
     "factories": [{"user": "ann", "factory": "f1",
                    "rejected": 0, "discarded": 0, "replaced": 1}]}

Each row is the newest heartbeat of one host. A host's row is written now if nothing is
stored for it yet, or if its oldest pending heartbeat has waited for max_delay_seconds.
Rows that could still wait are written too when they fill a transaction of max_rows, the
oldest first. All others are deferred. A deferred row also has waiting_since, the time of
the oldest heartbeat that it stands for. Give it back as it is with the next pending ones,
and no heartbeat of before is needed.

rejected counts heartbeats of another epoch than the current lease of their factory, or
without a lease. discarded counts those that are not newer than what is stored, and
replaced those that a newer one makes needless. Nothing here changes who holds a lease.

A standby takes over when it has seen no heartbeat for a while, and with a row that waits
it sees one later. So max_delay_seconds has to stay well below that time.

Input that cannot be read ends with exit code 2, a message on standard error and nothing
on standard output.
"""

import json
import math
import sys


def invalid(value):
    raise ValueError(f"{value} is not a JSON number")


def number(value, path):
    if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
        raise ValueError(f"{path} must be a number from 0")
    return value


def whole(value, path, least):
    if type(value) is not int or value < least:
        raise ValueError(f"{path} must be a whole number from {least}")
    return value


def rows(data, name, keys):
    """The objects of a list, each with its place in the input and who it is about."""
    found = data.get(name)
    if not isinstance(found, list) or not all(isinstance(row, dict) for row in found):
        raise ValueError(f"{name} must be a list of objects")
    for index, row in enumerate(found):
        path = f"{name}[{index}]"
        for key in keys:
            if not isinstance(row.get(key), str) or not row[key].strip():
                raise ValueError(f"{path}.{key} must be a nonempty string")
        yield path, tuple(row[key] for key in keys), row


def only(data, name, keys, read):
    """What a list says about each, where nothing may be said twice."""
    found = {}
    for path, who, row in rows(data, name, keys):
        if who in found:
            raise ValueError(f"{path} repeats another row")
        found[who] = read(row, path)
    return found


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object with now, pending, stored and leases")
    now = number(data.get("now"), "now")
    delay = number(data.get("max_delay_seconds"), "max_delay_seconds")
    most = whole(data.get("max_rows"), "max_rows", 1)
    factory, host = ("user", "factory"), ("user", "factory", "host")
    epochs = only(data, "leases", factory, lambda row, path: whole(row.get("epoch"), f"{path}.epoch", 0))
    before = only(data, "stored", host, lambda row, path: number(row.get("received_at"), f"{path}.received_at"))
    counts, newest, oldest = {}, {}, {}
    for path, who, row in rows(data, "pending", host):
        epoch, at = whole(row.get("epoch"), f"{path}.epoch", 0), number(row.get("received_at"), f"{path}.received_at")
        if at > now:
            raise ValueError(f"{path}.received_at must not be after now")
        count = counts.setdefault(who[:2], {"rejected": 0, "discarded": 0, "replaced": 0})
        if epochs.get(who[:2]) != epoch:
            count["rejected"] += 1
        elif at <= before.get(who, -1):
            count["discarded"] += 1
        else:
            count["replaced"] += who in newest
            newest[who] = max(newest.get(who, at), at)
            since = row.get("waiting_since")
            if since is not None and number(since, f"{path}.waiting_since") > at:
                raise ValueError(f"{path}.waiting_since must not be after received_at")
            oldest[who] = min(oldest.get(who, at), at if since is None else since)
    due = {who for who, at in oldest.items() if who not in before or now - at >= delay}
    # Those that have to go come first, so whatever fills up a transaction could have waited.
    order = sorted(newest, key=lambda who: (who not in due, oldest[who], who))
    row = {who: {**dict(zip(host, who)), "epoch": epochs[who[:2]], "received_at": newest[who]} for who in order}
    full = len(order) - len(order) % most
    parts = [order[at:at + most] for at in range(0, full, most)]
    rest = [who for who in order[full:] if who in due]
    return {"transactions": [[row[who] for who in part] for part in [*parts, rest] if part],
            "deferred": [{**row[who], "waiting_since": oldest[who]} for who in order[full:] if who not in due],
            "factories": [{**dict(zip(factory, who)), **counts[who]} for who in sorted(counts)]}


def main():
    try:
        text = sys.stdin.buffer.read().decode("utf-8")
        found = json.dumps(plan(json.loads(text, parse_constant=invalid)), allow_nan=False)
    except (ValueError, OverflowError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(found)
    return 0


if __name__ == "__main__":
    sys.exit(main())
