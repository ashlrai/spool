#!/usr/bin/env python3
"""Turn already-verified Stripe events into the entitlement row.

    {"entitlement": {"status": "none"}, "events": [
      {"id": "evt_1", "type": "checkout.session.completed", "created": 10,
       "plan": "pro", "interval": "month", "status": "active", "period_end": 99}]}

Events apply in `created` order, then id. An event id already applied changes
nothing. An older event that arrives after a newer one does not undo the newer
state. Status is one of none, active, past_due, canceled.

`checkout.session.completed` and `customer.subscription.updated` with an active
subscription give `active`. `past_due` and `canceled` map to those statuses.
`customer.subscription.deleted` gives `canceled`.

Malformed input writes a message on stderr, exits 2, and prints nothing.
"""

import json
import sys

STATUSES = ("none", "active", "past_due", "canceled")


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def blank():
    return {
        "status": "none",
        "plan": None,
        "interval": None,
        "period_end": None,
        "applied": [],
        "last_created": None,
        "last_id": None,
    }


def load_entitlement(raw):
    row = blank()
    if raw is None:
        return row
    if not isinstance(raw, dict):
        fail("entitlement is not an object")
    status = raw.get("status", "none")
    if status not in STATUSES:
        fail("unknown entitlement status")
    row["status"] = status
    row["plan"] = raw.get("plan")
    row["interval"] = raw.get("interval")
    row["period_end"] = raw.get("period_end")
    applied = raw.get("applied") or []
    if not isinstance(applied, list) or any(not isinstance(item, str) for item in applied):
        fail("applied ids must be strings")
    row["applied"] = list(applied)
    row["last_created"] = raw.get("last_created")
    row["last_id"] = raw.get("last_id")
    return row


def apply_event(row, event):
    kind = event["type"]
    status = event.get("status")
    if kind == "customer.subscription.deleted":
        row["status"] = "canceled"
    elif kind in ("checkout.session.completed", "customer.subscription.updated"):
        if status in ("active", "past_due", "canceled"):
            row["status"] = status
        elif kind == "checkout.session.completed":
            row["status"] = "active"
        else:
            fail("subscription update needs a status")
    else:
        return
    if "plan" in event:
        row["plan"] = event.get("plan")
    if "interval" in event:
        row["interval"] = event.get("interval")
    if "period_end" in event:
        row["period_end"] = event.get("period_end")


def decide(data):
    if not isinstance(data, dict):
        fail("input is not an object")
    events = data.get("events")
    if not isinstance(events, list):
        fail("events must be a list")
    row = load_entitlement(data.get("entitlement"))
    cleaned = []
    for event in events:
        if not isinstance(event, dict):
            fail("each event must be an object")
        for key in ("id", "type", "created"):
            if key not in event:
                fail(f"event is missing {key}")
        if not isinstance(event["id"], str) or not event["id"]:
            fail("event id must be a nonempty string")
        if not isinstance(event["created"], (int, float)):
            fail("event created must be a number")
        cleaned.append(event)
    cleaned.sort(key=lambda event: (event["created"], event["id"]))
    applied = set(row["applied"])
    for event in cleaned:
        if event["id"] in applied:
            continue
        newer = row["last_created"] is None or (event["created"], event["id"]) >= (
            row["last_created"],
            row["last_id"] or "",
        )
        if newer:
            apply_event(row, event)
            row["last_created"] = event["created"]
            row["last_id"] = event["id"]
        applied.add(event["id"])
        row["applied"].append(event["id"])
    return {
        "status": row["status"],
        "plan": row["plan"],
        "interval": row["interval"],
        "period_end": row["period_end"],
        "applied": row["applied"],
        "last_created": row["last_created"],
        "last_id": row["last_id"],
    }


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(decide(data), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
