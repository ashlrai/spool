#!/usr/bin/env python3
"""Say whether a hosted factory may start, and when a past-due one stops.

    {"status": "active", "plan": "pro", "hosted_factory": true, "credit": 0,
     "unpaid": 0, "cap": 10, "past_due_at": null, "stopped_at": null, "now": 100}

Start only when status is active and the plan is hosted, or when Pay as you go
has credit or an unpaid metered balance still under the cap. Past due keeps
the factory during the grace window (default 259200 seconds). After that the
answer is drain and stop. The volume is deleted only after the keep time
(default 604800 seconds) has passed since the stop. Canceled stops. Status
none never starts.

Malformed input writes a message on stderr, exits 2, and prints nothing.
"""

import json
import sys

GRACE = 259200
KEEP = 604800
STATUSES = ("none", "active", "past_due", "canceled")


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def number(value, name, allow_none=False):
    if value is None and allow_none:
        return None
    if not isinstance(value, (int, float)) or isinstance(value, bool):
        fail(f"{name} must be a number")
    return value


def decide(data):
    if not isinstance(data, dict):
        fail("input is not an object")
    status = data.get("status")
    if status not in STATUSES:
        fail("unknown entitlement status")
    plan = data.get("plan")
    hosted = data.get("hosted_factory")
    if hosted not in (True, False):
        fail("hosted_factory must be true or false")
    credit = number(data.get("credit", 0), "credit")
    unpaid = number(data.get("unpaid", 0), "unpaid")
    cap = number(data.get("cap", 0), "cap")
    now = number(data.get("now"), "now")
    past_due_at = number(data.get("past_due_at"), "past_due_at", allow_none=True)
    stopped_at = number(data.get("stopped_at"), "stopped_at", allow_none=True)
    grace = number(data.get("grace_seconds", GRACE), "grace_seconds")
    keep = number(data.get("volume_keep_seconds", KEEP), "volume_keep_seconds")

    action = "none"
    start = False
    run = False
    if status == "none":
        action = "none"
    elif status == "canceled":
        action = "stop"
    elif status == "past_due":
        if past_due_at is None:
            fail("past_due needs past_due_at")
        if now - past_due_at < grace:
            action = "keep"
            run = True
        else:
            action = "drain"
    elif status == "active":
        payg = plan == "payg"
        if payg:
            start = credit > 0 or unpaid < cap
        else:
            start = bool(hosted)
        if start:
            action = "start"
            run = True

    delete_volume = False
    if stopped_at is not None and now - stopped_at >= keep:
        delete_volume = True
    if action in ("drain", "stop") and stopped_at is None:
        delete_volume = False

    return {
        "start": start,
        "run": run,
        "action": action,
        "delete_volume": delete_volume,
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
