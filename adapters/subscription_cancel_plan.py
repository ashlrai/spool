#!/usr/bin/env python3
"""Plan cancellation and reactivation of paid cloud subscriptions.

Read one JSON object from standard input:

    {"now": 1500, "subscriptions": [
      {"user_id": "usr_1", "factory_id": "fac_1", "paid_through": 2000,
       "state": "active",
       "requests": [{"id": "req_1", "at": 1200, "kind": "cancel_at_period_end"},
                    {"id": "req_2", "at": 1300, "kind": "reactivate"}]}]}

`now`, `paid_through` and each request's `at` are nonnegative seconds on one
clock. `user_id`, `factory_id` and request `id` are nonempty strings, and a
(user_id, factory_id) pair appears at most once. `state` is "active" while
the factory runs or "stopped" once it has stopped. A request's `kind` is
"cancel_at_period_end" or "reactivate".

A subscription's requests apply in `at` order, ties broken by `id`, and the
latest request is the customer's intent. While `now` is before
`paid_through` the factory keeps running and a cancel intent is only
recorded, due at `paid_through`. A reactivation before `paid_through`
removes that record. At or after `paid_through` a cancel intent plans the
steps checkpoint, drain, stop — once: an already stopped subscription is
left alone. After `paid_through` any other intent needs a new confirmed
payment before the factory may start, so the plan is to wait for one.

Write one JSON object with one action per subscription, in input order:

    {"actions": [
      {"user_id": "usr_1", "factory_id": "fac_1", "action": "keep",
       "cancel_at": 2000, "steps": []}]}

`action` is one of:

    keep           the paid period still runs; `cancel_at` is
                   `paid_through` when a cancellation is scheduled, else null
    stop           the paid period ended on a cancel intent; `steps` is
                   ["checkpoint", "drain", "stop"]
    start          stopped while paid time remains and the latest intent is
                   reactivate; that payment still covers it
    await_payment  the paid period ended without a cancel intent; a new
                   confirmed payment is required before starting
    none           already stopped; never stopped again

No plan deletes data. The planner uses no network and changes no external
state. Malformed input writes an error to standard error, exits 2 and
writes nothing to standard output.
"""

import json
import math
import sys

TOP = {"now", "subscriptions"}
SUBSCRIPTION = {"user_id", "factory_id", "paid_through", "state", "requests"}
REQUEST = {"id", "at", "kind"}
STATES = ("active", "stopped")
KINDS = ("cancel_at_period_end", "reactivate")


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
    return value


def seconds(value, field):
    if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
        raise ValueError(f"{field} must be a nonnegative number")
    return value


def load_request(raw):
    if not isinstance(raw, dict) or set(raw) != REQUEST:
        raise ValueError("each request needs id, at and kind")
    text(raw["id"], "request id")
    if raw["kind"] not in KINDS:
        raise ValueError("request kind must be cancel_at_period_end or reactivate")
    return {"id": raw["id"], "at": seconds(raw["at"], "request at"),
            "kind": raw["kind"]}


def load_subscription(raw, seen):
    if not isinstance(raw, dict) or set(raw) != SUBSCRIPTION:
        raise ValueError("each subscription needs user_id, factory_id, "
                         "paid_through, state and requests")
    key = (text(raw["user_id"], "user_id"),
           text(raw["factory_id"], "factory_id"))
    if key in seen:
        raise ValueError("duplicate subscription")
    seen.add(key)
    if raw["state"] not in STATES:
        raise ValueError("state must be active or stopped")
    if not isinstance(raw["requests"], list):
        raise ValueError("requests must be a list")
    return {"user_id": raw["user_id"], "factory_id": raw["factory_id"],
            "paid_through": seconds(raw["paid_through"], "paid_through"),
            "state": raw["state"],
            "requests": [load_request(row) for row in raw["requests"]]}


def intent(requests):
    """The kind of the latest request, ties broken by request id."""
    if not requests:
        return None
    return max(requests, key=lambda row: (row["at"], row["id"]))["kind"]


def decide(subscription, now):
    latest = intent(subscription["requests"])
    stopped = subscription["state"] == "stopped"
    if now < subscription["paid_through"]:
        if not stopped:
            due = subscription["paid_through"] if latest == "cancel_at_period_end" else None
            return "keep", due, []
        return ("start", None, []) if latest == "reactivate" else ("none", None, [])
    if latest == "cancel_at_period_end":
        return ("none", None, []) if stopped else ("stop", None, ["checkpoint", "drain", "stop"])
    return "await_payment", None, []


def plan(data):
    if not isinstance(data, dict) or set(data) != TOP:
        raise ValueError("expected now and subscriptions")
    now = seconds(data["now"], "now")
    if not isinstance(data["subscriptions"], list):
        raise ValueError("subscriptions must be a list")
    seen, actions = set(), []
    for raw in data["subscriptions"]:
        subscription = load_subscription(raw, seen)
        action, cancel_at, steps = decide(subscription, now)
        actions.append({"user_id": subscription["user_id"],
                        "factory_id": subscription["factory_id"],
                        "action": action, "cancel_at": cancel_at,
                        "steps": steps})
    return {"actions": actions}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          parse_constant=invalid_constant,
                          object_pairs_hook=unique)
        result = plan(data)
    except (ValueError, RecursionError, UnicodeDecodeError) as error:
        print(f"subscription cancel plan: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
