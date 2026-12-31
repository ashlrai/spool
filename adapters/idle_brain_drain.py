#!/usr/bin/env python3
"""Plan idle shutdown of a hosted brain. Perform none of the actions.

Read one JSON object from standard input:

    {"now": 100, "idle_seconds": 30, "factories": [{
        "id": "one",
        "container": "running",
        "lease_holder": "laptop",
        "lease_expires_at": 200,
        "laptop_heartbeat_at": 95,
        "checkpoint_confirmed_at": 90,
        "idle_since": 40,
        "running_jobs": [],
        "pending": []}]}

`container` is `running` or `stopped`. `lease_holder`, timestamps and lists
may be null or empty. `pending` may name `start`, `claim` or `checkpoint`.

A brain may drain only when the laptop holds an unexpired lease, the laptop
heartbeat is at most 15 seconds old, a checkpoint is confirmed, no hosted
job is running, no start, claim or checkpoint is pending, and the factory
has been idle for `idle_seconds`. If the laptop is late or missing, the
answer is `keep` when the container is running and `start` when it is not,
so failover can still meet 30 seconds.

Write one JSON object: `{"factories": [{"id", "action", "reason"}]}`.
Actions are `keep`, `start` or `drain`. Malformed input writes a message to
stderr, exits 2, and writes nothing to stdout.
"""

import json
import sys

HEARTBEAT = 15
PENDING = ("start", "claim", "checkpoint")
CONTAINERS = ("running", "stopped")


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def number(value, name, allow_none=False):
    if value is None and allow_none:
        return None
    if not isinstance(value, (int, float)) or isinstance(value, bool):
        fail(f"{name} must be a number")
    return value


def text(value, name, allow_none=False):
    if value is None and allow_none:
        return None
    if not isinstance(value, str) or not value:
        fail(f"{name} must be a nonempty string")
    return value


def strings(value, name):
    if not isinstance(value, list) or any(not isinstance(item, str) or not item for item in value):
        fail(f"{name} must be a list of nonempty strings")
    return value


def laptop_ready(now, factory):
    holder = factory["lease_holder"]
    expiry = factory["lease_expires_at"]
    beat = factory["laptop_heartbeat_at"]
    if holder != "laptop" or expiry is None or beat is None:
        return False
    return expiry > now and now - beat <= HEARTBEAT


def decide(now, idle_seconds, factory):
    if not laptop_ready(now, factory):
        if factory["container"] == "stopped":
            return "start", "laptop is late or missing"
        return "keep", "laptop is late or missing"
    if factory["checkpoint_confirmed_at"] is None:
        return "keep", "checkpoint is not confirmed"
    if factory["running_jobs"]:
        return "keep", "hosted jobs are running"
    if any(item in PENDING for item in factory["pending"]):
        return "keep", "a control operation is pending"
    idle_since = factory["idle_since"]
    if idle_since is None or now - idle_since < idle_seconds:
        return "keep", "idle period has not elapsed"
    if factory["container"] != "running":
        return "keep", "hosted brain is already stopped"
    return "drain", "laptop holds the lease and the factory is idle"


def factory(now, idle_seconds, item):
    if not isinstance(item, dict):
        fail("each factory must be an object")
    row = {
        "id": text(item.get("id"), "id"),
        "container": item.get("container"),
        "lease_holder": text(item.get("lease_holder"), "lease_holder", allow_none=True),
        "lease_expires_at": number(item.get("lease_expires_at"), "lease_expires_at", allow_none=True),
        "laptop_heartbeat_at": number(item.get("laptop_heartbeat_at"), "laptop_heartbeat_at", allow_none=True),
        "checkpoint_confirmed_at": number(
            item.get("checkpoint_confirmed_at"), "checkpoint_confirmed_at", allow_none=True
        ),
        "idle_since": number(item.get("idle_since"), "idle_since", allow_none=True),
        "running_jobs": strings(item.get("running_jobs"), "running_jobs"),
        "pending": strings(item.get("pending"), "pending"),
    }
    if row["container"] not in CONTAINERS:
        fail("container must be running or stopped")
    action, reason = decide(now, idle_seconds, row)
    return {"id": row["id"], "action": action, "reason": reason}


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    if not isinstance(data, dict):
        fail("input must be an object")
    now = number(data.get("now"), "now")
    idle_seconds = number(data.get("idle_seconds"), "idle_seconds")
    factories = data.get("factories")
    if not isinstance(factories, list):
        fail("factories must be a list")
    json.dump({"factories": [factory(now, idle_seconds, item) for item in factories]}, sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
