#!/usr/bin/env python3
"""Plan one step of a hosted rollout without changing a lease or running a job.

Read one UTF-8 JSON object from standard input.

    {"now": 1000, "target_version": "2.0", "max_updating": 2,
     "recent_failures": 0, "failure_limit": 3,
     "factories": [{"user": "u1", "factory": "f1", "version": "1.0",
                    "state": "running", "lease_epoch": 7, "checkpoint_epoch": null,
                    "running_jobs": 3, "standby_ready": false, "last_action_at": null}]}

All fields are required. IDs and versions are nonblank strings. Counts, limits
and epochs are nonnegative integers. Times are nonnegative seconds, with
last_action_at at or before now, or null for no previous action. checkpoint_epoch
is the confirmed epoch (at most lease_epoch) or null. standby_ready is a boolean
for the target coordinator at this lease epoch. The caller supplies the recent
failure count for this rollout.

Write one JSON object to standard output, in input order.

    {"actions": [{"user": "u1", "factory": "f1", "target_version": "2.0",
                  "lease_epoch": 7, "action": "checkpoint"}]}

Omit stopped factories and those already at the target version. A running
factory begins with checkpoint, even with jobs in flight. Mark it updating
once requested. When the current epoch is confirmed, start_standby requests
the new coordinator. Mark it starting while it boots. Only a ready standby
with a current checkpoint gets handoff. Both updating and starting occupy
slots until completion. A wait action includes a reason of "standby" while
booting, "limit" when slots are full or "failures" when recent_failures
reaches failure_limit. The latter two only delay new updates.

Identical rows for a user and factory count once. Conflicting rows or other
malformed input produce an error on standard error, exit 2 and no output.
"""

import json
import math
import sys

FIELDS = {"now", "target_version", "max_updating", "recent_failures", "failure_limit", "factories"}
FACTORY_FIELDS = {"user", "factory", "version", "state", "lease_epoch", "checkpoint_epoch",
                  "running_jobs", "standby_ready", "last_action_at"}


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def nonblank(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    value.encode("utf-8")  # Reject lone surrogates before a reader replaces them.


def integer(value, field):
    if type(value) is not int or value < 0:
        raise ValueError(f"{field} must be a nonnegative integer")


def seconds(value, field):
    if type(value) is not int and not (type(value) is float and math.isfinite(value)):
        raise ValueError(f"{field} must be finite seconds")
    if value < 0:
        raise ValueError(f"{field} must be nonnegative")


def factories(rows, now):
    if not isinstance(rows, list):
        raise ValueError("factories must be a list")
    seen = {}
    for index, row in enumerate(rows):
        where = f"factories[{index}]"
        if not isinstance(row, dict) or row.keys() != FACTORY_FIELDS:
            raise ValueError(f"{where} needs exactly {', '.join(sorted(FACTORY_FIELDS))}")
        for field in ("user", "factory", "version"):
            nonblank(row[field], f"{where}.{field}")
        if row["state"] not in ("running", "updating", "starting", "stopped"):
            raise ValueError(f"{where}.state must be running, updating, starting or stopped")
        for field in ("lease_epoch", "running_jobs"):
            integer(row[field], f"{where}.{field}")
        if row["checkpoint_epoch"] is not None:
            integer(row["checkpoint_epoch"], f"{where}.checkpoint_epoch")
            if row["checkpoint_epoch"] > row["lease_epoch"]:
                raise ValueError(f"{where}.checkpoint_epoch is newer than the lease")
        if type(row["standby_ready"]) is not bool:
            raise ValueError(f"{where}.standby_ready must be a boolean")
        if row["last_action_at"] is not None:
            seconds(row["last_action_at"], f"{where}.last_action_at")
            if row["last_action_at"] > now:
                raise ValueError(f"{where}.last_action_at is in the future")

        key = (row["user"], row["factory"])
        if key in seen and seen[key] != row:
            raise ValueError(f"{where} conflicts with an earlier factory observation")
        seen[key] = row
    return seen.values()


def plan(data):
    if not isinstance(data, dict) or data.keys() != FIELDS:
        raise ValueError(f"expected an object with exactly {', '.join(sorted(FIELDS))}")
    seconds(data["now"], "now")
    target = data["target_version"]
    nonblank(target, "target_version")
    for field in ("max_updating", "recent_failures", "failure_limit"):
        integer(data[field], field)

    pending = [row for row in factories(data["factories"], data["now"])
               if row["state"] != "stopped" and row["version"] != target]
    # Reserve every active slot before admitting even the first new factory.
    slots = data["max_updating"] - sum(row["state"] != "running" for row in pending)
    paused = data["recent_failures"] >= data["failure_limit"]
    actions = []
    for row in pending:
        action = dict(user=row["user"], factory=row["factory"], target_version=target,
                      lease_epoch=row["lease_epoch"])
        if row["state"] == "running":
            if paused or slots <= 0:
                action.update(action="wait", reason="failures" if paused else "limit")
            else:
                action.update(action="checkpoint")
                slots -= 1
        elif row["checkpoint_epoch"] != row["lease_epoch"]:
            action.update(action="checkpoint")
        elif row["standby_ready"]:
            action.update(action="handoff")
        elif row["state"] == "starting":
            action.update(action="wait", reason="standby")
        else:
            action.update(action="start_standby")
        actions.append(action)
    return {"actions": actions}


if __name__ == "__main__":
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique)
        print(json.dumps(plan(data), separators=(",", ":")))
    except (ValueError, RecursionError) as error:
        print(f"cloud rollout plan: {error}", file=sys.stderr)
        sys.exit(2)
