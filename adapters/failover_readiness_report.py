#!/usr/bin/env python3
"""Show which hosted factories are not ready to fail over.

Read one JSON object from standard input:

    {"now": 1000, "max_checkpoint_age": 300,
     "factories": [{"user": "u1", "factory": "f1", "entitlement": "active",
                    "hosted": true, "primary_heartbeat_at": 990,
                    "standby": "running", "standby_heartbeat_at": 995,
                    "checkpoint_at": 985, "lease_epoch": 7,
                    "standby_epoch": 7}]}

Times are nonnegative seconds on one clock. "max_checkpoint_age" is how old
the last confirmed checkpoint may be before a takeover could not finish
within budget. "user" and "factory" are nonblank strings. "entitlement" is
none, active, past_due or canceled. "hosted" is true when the plan includes
a hosted factory. "primary_heartbeat_at", "standby_heartbeat_at" and
"checkpoint_at" are null or a timestamp. "standby" is running, starting,
stopped or crashed. "lease_epoch" and "standby_epoch" are nonnegative
integers.

Only an active factory whose plan is hosted is evaluated; anything else is
"not_applicable". An evaluated factory is "ready" when the standby is
running, its heartbeat is at most 15 seconds old, its epoch matches the
lease, and its checkpoint is at most max_checkpoint_age old. Every missing
condition is listed in "reasons". When the primary heartbeat is more than
25 seconds old and the standby is not ready, the factory is "urgent",
since a failure now could not be covered.

Output is one JSON object: "factories" sorted urgent first, then
not_ready, then ready, then not_applicable, with ties by user and factory;
"totals" counts each state. The report uses no network and changes no
external state. Malformed input writes an error to standard error, exits 2
and writes nothing to standard output.
"""

import json
import math
import sys

BLIP = 15  # A standby beat this fresh can take over inside 30 seconds.
OFFLINE = 25  # A primary this quiet is gone per docs/cloud.md.
ENTITLEMENTS = ("none", "active", "past_due", "canceled")
STATES = ("running", "starting", "stopped", "crashed")
FIELDS = {"user", "factory", "entitlement", "hosted",
          "primary_heartbeat_at", "standby", "standby_heartbeat_at",
          "checkpoint_at", "lease_epoch", "standby_epoch"}
STATUS_ORDER = {"urgent": 0, "not_ready": 1, "ready": 2, "not_applicable": 3}


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("a JSON field occurs twice")
    return obj


def nonblank(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    value.encode("utf-8")  # Reject lone surrogates before another reader does.
    return value


def seconds(value, field, allow_none=True):
    if value is None and allow_none:
        return None
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ValueError(f"{field} must be a number of seconds")
    if not math.isfinite(value) or value < 0:
        raise ValueError(f"{field} must be a nonnegative, finite time")
    return value


def epoch(value, field):
    if type(value) is not int or value < 0:
        raise ValueError(f"{field} must be a nonnegative integer")
    return value


def record(row, index):
    where = f"factories[{index}]"
    if not isinstance(row, dict) or row.keys() != FIELDS:
        raise ValueError(f"{where} needs exactly {', '.join(sorted(FIELDS))}")
    rec = {
        "user": nonblank(row["user"], f"{where}.user"),
        "factory": nonblank(row["factory"], f"{where}.factory"),
        "entitlement": row["entitlement"],
        "hosted": row["hosted"],
        "primary_heartbeat_at": seconds(row["primary_heartbeat_at"], f"{where}.primary_heartbeat_at"),
        "standby": row["standby"],
        "standby_heartbeat_at": seconds(row["standby_heartbeat_at"], f"{where}.standby_heartbeat_at"),
        "checkpoint_at": seconds(row["checkpoint_at"], f"{where}.checkpoint_at"),
        "lease_epoch": epoch(row["lease_epoch"], f"{where}.lease_epoch"),
        "standby_epoch": epoch(row["standby_epoch"], f"{where}.standby_epoch"),
    }
    if rec["entitlement"] not in ENTITLEMENTS:
        raise ValueError(f"{where}.entitlement must be one of {', '.join(ENTITLEMENTS)}")
    if type(rec["hosted"]) is not bool:
        raise ValueError(f"{where}.hosted must be a boolean")
    if rec["standby"] not in STATES:
        raise ValueError(f"{where}.standby must be one of {', '.join(STATES)}")
    return rec


def evaluate(now, max_checkpoint_age, rec):
    if rec["entitlement"] != "active" or not rec["hosted"]:
        reasons = []
        if rec["entitlement"] != "active":
            reasons.append(f"entitlement is {rec['entitlement']}, not active")
        if not rec["hosted"]:
            reasons.append("plan has no hosted factory")
        return dict(user=rec["user"], factory=rec["factory"],
                    status="not_applicable", reasons=reasons)
    reasons = []
    if rec["standby"] != "running":
        reasons.append(f"standby is {rec['standby']}, not running")
    beat = rec["standby_heartbeat_at"]
    if beat is None:
        reasons.append("standby heartbeat is missing")
    elif now - beat > BLIP:
        reasons.append(f"standby heartbeat is {now - beat} seconds old")
    if rec["standby_epoch"] != rec["lease_epoch"]:
        reasons.append(f"standby epoch {rec['standby_epoch']} does not match "
                       f"lease epoch {rec['lease_epoch']}")
    checkpoint = rec["checkpoint_at"]
    if checkpoint is None:
        reasons.append("no confirmed checkpoint")
    elif now - checkpoint > max_checkpoint_age:
        reasons.append(f"checkpoint is {now - checkpoint} seconds old, over "
                       f"the {max_checkpoint_age} second limit")
    primary = rec["primary_heartbeat_at"]
    primary_gone = primary is None or now - primary > OFFLINE
    if reasons:
        status = "urgent" if primary_gone else "not_ready"
    else:
        status = "ready"
    return dict(user=rec["user"], factory=rec["factory"],
                status=status, reasons=reasons)


def report(data):
    if not isinstance(data, dict) or data.keys() != {"now", "max_checkpoint_age", "factories"}:
        raise ValueError("expected an object with exactly now, max_checkpoint_age and factories")
    now = seconds(data["now"], "now", allow_none=False)
    max_checkpoint_age = seconds(data["max_checkpoint_age"], "max_checkpoint_age", allow_none=False)
    if not isinstance(data["factories"], list):
        raise ValueError("factories must be a list")
    rows = [evaluate(now, max_checkpoint_age, record(row, index))
            for index, row in enumerate(data["factories"])]
    rows.sort(key=lambda row: (STATUS_ORDER[row["status"]], row["user"], row["factory"]))
    totals = {"urgent": 0, "not_ready": 0, "ready": 0, "not_applicable": 0}
    for row in rows:
        totals[row["status"]] += 1
    totals["total"] = len(rows)
    return {"factories": rows, "totals": totals}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          object_pairs_hook=unique)
        result = report(data)
    except (ValueError, RecursionError) as error:
        print(f"failover readiness report: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
