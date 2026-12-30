#!/usr/bin/env python3
"""Plan restarts of crashed hosted brains without touching any lease.

Read one JSON object from standard input:

    {"now": 1000,
     "factories": [{"user": "u1", "factory": "f1", "entitlement": "active",
                    "container": "crashed", "exits": [995, 990],
                    "lease": {"holder": "laptop", "expires": 1010}}]}

Times are seconds. "now" is a nonnegative number. "user" and "factory" are
nonblank strings. "entitlement" is none, active, past_due or canceled, and
only an active entitlement restarts. "container" is running, starting,
stopped or crashed, and only a crashed container restarts. "exits" lists
recent container exit times. "lease" is null or an object with "holder"
(null or a nonblank string) and "expires" (null or seconds). The plan reads
the lease but never grants or moves one: a start always precedes any later
claim, so a second writer cannot appear.

Output is one JSON object, {"actions": [...]}, in input order. Each action
names "user", "factory" and "action". A crashed entitled factory gets
{"action": "start", "delay": seconds}: the delay is 1 second and doubles
for each exit in the last ten minutes, up to 30. Five or more exits in ten
minutes gets {"action": "repair", "exits": count} instead, since another
immediate start would likely crash again. Duplicate records for the same
user and factory merge their exits into one action; the same factory id
under another user stays separate.

Malformed input writes an error to standard error, exits 2, and prints
nothing. The plan uses no network and changes no external state.
"""

import json
import math
import sys

WINDOW = 600
MAX_DELAY = 30
REPAIR_AFTER = 5
ENTITLEMENTS = ("none", "active", "past_due", "canceled")
STATES = ("running", "starting", "stopped", "crashed")
FIELDS = {"user", "factory", "entitlement", "container", "exits", "lease"}


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("a JSON field occurs twice")
    return obj


def nonblank(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    return value


def seconds(value, field):
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ValueError(f"{field} must be a number of seconds")
    if not math.isfinite(value):
        raise ValueError(f"{field} must be finite")
    return value


def record(row, index):
    where = f"factories[{index}]"
    if not isinstance(row, dict) or row.keys() != FIELDS:
        raise ValueError(f"{where} needs exactly {', '.join(sorted(FIELDS))}")
    user = nonblank(row["user"], f"{where}.user")
    factory = nonblank(row["factory"], f"{where}.factory")
    if row["entitlement"] not in ENTITLEMENTS:
        raise ValueError(f"{where}.entitlement must be one of {', '.join(ENTITLEMENTS)}")
    if row["container"] not in STATES:
        raise ValueError(f"{where}.container must be one of {', '.join(STATES)}")
    exits = row["exits"]
    if not isinstance(exits, list):
        raise ValueError(f"{where}.exits must be a list of seconds")
    for at in exits:
        seconds(at, f"{where}.exits")
    lease = row["lease"]
    if lease is not None:
        if not isinstance(lease, dict) or lease.keys() != {"holder", "expires"}:
            raise ValueError(f"{where}.lease must be null or hold holder and expires")
        if lease["holder"] is not None:
            nonblank(lease["holder"], f"{where}.lease.holder")
        if lease["expires"] is not None:
            seconds(lease["expires"], f"{where}.lease.expires")
    return dict(user=user, factory=factory, entitlement=row["entitlement"],
                container=row["container"], exits=list(exits))


def plan(data):
    if not isinstance(data, dict) or data.keys() != {"now", "factories"}:
        raise ValueError("expected an object with exactly now and factories")
    now = seconds(data["now"], "now")
    if now < 0:
        raise ValueError("now must be nonnegative")
    if not isinstance(data["factories"], list):
        raise ValueError("factories must be a list")

    # Records are observations of one brain per user and factory, so records
    # that name the same pair collapse into a single action.
    merged = {}
    for index, row in enumerate(data["factories"]):
        rec = record(row, index)
        key = (rec["user"], rec["factory"])
        if key in merged:
            first = merged[key]
            first["exits"].extend(rec["exits"])
            if rec["container"] == "crashed":
                first["container"] = "crashed"
        else:
            merged[key] = rec

    actions = []
    for rec in merged.values():
        if rec["entitlement"] != "active" or rec["container"] != "crashed":
            continue
        recent = sum(1 for at in rec["exits"] if 0 <= now - at <= WINDOW)
        action = {"user": rec["user"], "factory": rec["factory"]}
        if recent >= REPAIR_AFTER:
            action.update(action="repair", exits=recent)
        else:
            action.update(action="start", delay=min(MAX_DELAY, 2 ** max(recent - 1, 0)))
        actions.append(action)
    return {"actions": actions}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          object_pairs_hook=unique)
        result = plan(data)
    except (ValueError, RecursionError) as error:
        print(f"container restart plan: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
