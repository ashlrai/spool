#!/usr/bin/env python3
"""Choose the next cloud control event for each factory, once and in order.

Read one JSON object from standard input, for example

    {"now": 100,
     "events": [{"id": "a1", "user_id": "u1", "factory_id": "fa",
                 "sequence": 1, "status": "pending"}],
     "acked": [{"user_id": "u1", "factory_id": "fa", "sequence": 0}],
     "leases": [{"event_id": "a1", "owner": "worker-a", "expires_at": 150}]}

`now` and lease expiry are nonnegative Unix seconds. Event ids, user ids,
factory ids and lease owners are nonblank strings. Sequence is a nonnegative
integer. Status is `pending`, `leased` or `delivered`.

Events are grouped by user id and factory id. Only the next contiguous
sequence after that factory's last acknowledgment can be selected. A missing
sequence, or an earlier undelivered event, blocks later events of the same
factory and is reported as a gap. An unexpired delivery lease skips the
event. An expired lease makes the same event id eligible again. Identical
repeated events are kept once. Conflicting events with the same factory and
sequence are malformed.

Print one JSON object:

    {"selected": [...], "groups": [[...]], "gaps": [{"user_id": "...",
     "factory_id": "...", "expected": 2}]}

`selected` holds at most one event per factory. `groups` puts those events
in one parallel group, sorted by user id, factory id and sequence. Nothing
is delivered and no external state changes.

Malformed input: a message on stderr, exit 2, and nothing on stdout. The
message never quotes the input.
"""

from collections import defaultdict
import json
import sys

STATUSES = ("pending", "leased", "delivered")


def unique(pairs):
    found = dict(pairs)
    if len(found) != len(pairs):
        raise ValueError("a name is there twice")
    return found


def constant(_):
    raise ValueError("not a JSON number")


def text(value, name):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{name} is not valid")
    return value


def whole(value, name):
    if type(value) is not int or value < 0:
        raise ValueError(f"{name} is not valid")
    return value


def event_of(row):
    if not isinstance(row, dict):
        raise ValueError("an event is a JSON object")
    return {
        "id": text(row.get("id"), "id"),
        "user_id": text(row.get("user_id"), "user_id"),
        "factory_id": text(row.get("factory_id"), "factory_id"),
        "sequence": whole(row.get("sequence"), "sequence"),
        "status": row.get("status"),
    }


def planned(data):
    if not isinstance(data, dict):
        raise ValueError("input is a JSON object")
    now = whole(data.get("now"), "now")
    if not isinstance(data.get("events"), list) or not isinstance(data.get("acked"), list) or not isinstance(data.get("leases"), list):
        raise ValueError("events, acked and leases must be lists")

    by_id = {}
    by_slot = {}
    for raw in data["events"]:
        row = event_of(raw)
        if row["status"] not in STATUSES:
            raise ValueError("unknown event status")
        if row["id"] in by_id and by_id[row["id"]] != row:
            raise ValueError("conflicting event id")
        by_id[row["id"]] = row
        slot = (row["user_id"], row["factory_id"], row["sequence"])
        if slot in by_slot and by_slot[slot] != row:
            raise ValueError("conflicting factory sequence")
        by_slot[slot] = row

    acked = {}
    for raw in data["acked"]:
        if not isinstance(raw, dict):
            raise ValueError("an acknowledgment is a JSON object")
        key = (text(raw.get("user_id"), "user_id"), text(raw.get("factory_id"), "factory_id"))
        sequence = whole(raw.get("sequence"), "sequence")
        if key in acked and acked[key] != sequence:
            raise ValueError("conflicting acknowledgment")
        acked[key] = sequence

    held = {}
    for raw in data["leases"]:
        if not isinstance(raw, dict):
            raise ValueError("a lease is a JSON object")
        event_id = text(raw.get("event_id"), "event_id")
        text(raw.get("owner"), "owner")
        expires = whole(raw.get("expires_at"), "expires_at")
        held[event_id] = max(held.get(event_id, 0), expires)

    factories = defaultdict(list)
    for row in by_id.values():
        factories[row["user_id"], row["factory_id"]].append(row)

    selected, gaps = [], []
    for key in sorted(factories):
        last = acked.get(key, 0)
        expected = last + 1
        rows = {row["sequence"]: row for row in factories[key]}
        later = [sequence for sequence in rows if sequence > last]
        if expected not in rows:
            if later:
                gaps.append({"user_id": key[0], "factory_id": key[1], "expected": expected})
            continue
        row = rows[expected]
        if row["status"] == "delivered":
            continue
        if held.get(row["id"], 0) > now:
            continue
        selected.append(row)

    selected.sort(key=lambda row: (row["user_id"], row["factory_id"], row["sequence"], row["id"]))
    gaps.sort(key=lambda row: (row["user_id"], row["factory_id"], row["expected"]))
    return {"selected": selected, "groups": [selected] if selected else [], "gaps": gaps}


def main():
    try:
        data = json.loads(
            sys.stdin.buffer.read().decode("utf-8"),
            object_pairs_hook=unique, parse_constant=constant)
        out = json.dumps(planned(data), allow_nan=False)
    except (ValueError, RecursionError, TypeError, KeyError):
        print("cloud_control_outbox: stdin is not an outbox plan in JSON", file=sys.stderr)
        return 2
    print(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
