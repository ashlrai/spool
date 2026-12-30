#!/usr/bin/env python3
"""Plan cleanup of expired cloud data after a factory is canceled.

Read one JSON object from standard input, for example

    {"now": 1000000,
     "volume_retention_seconds": 604800,
     "factories": [{"user_id": "u1", "factory_id": "f1",
                    "entitlement_status": "canceled", "stopped_at": 395200,
                    "running": false, "hold": false,
                    "volumes": [{"id": "v1"}]}],
     "checkpoints": [{"id": "c1", "user_id": "u1", "factory_id": "f1",
                      "volume_id": "v1"}],
     "sessions": [{"id": "s1", "user_id": "u1", "expires_at": 1000000}],
     "billing": [{"id": "b1", "user_id": "u1", "retention_until": 1000010}]}

now is a nonnegative time in seconds. volume_retention_seconds is optional
and defaults to 604800. IDs are nonblank strings. entitlement_status is
none, active, past_due or canceled. stopped_at is a time or null. running
and hold are booleans. A factory is unique by user_id and factory_id.
Volume, checkpoint, session and billing ids are unique in their lists.
A checkpoint names a factory and a volume of that factory.

Write one JSON object to standard output

    {"remove": [{"user_id": "u1",
                 "volumes": [{"id": "v1", "factory_id": "f1"}],
                 "checkpoints": [{"id": "c1", "factory_id": "f1",
                                  "volume_id": "v1"}],
                 "sessions": [{"id": "s1"}],
                 "billing": []}],
     "retained": [{"kind": "billing", "id": "b1", "user_id": "u1",
                   "reason": "billing retention"}]}

A volume is planned for removal only when its factory is canceled, fully
stopped, not held, and the retention time since stopping has elapsed.
Volumes and checkpoints of active, past-due or reactivated factories, and
of anything with a hold, stay. A checkpoint is planned for removal only
when its volume is. Session metadata is planned for removal at or after
expires_at. Billing records stay until retention_until. remove is grouped
by user. retained lists kept items with reasons. Nothing is deleted, no
network is used and no external state changes.

Malformed input writes an error to standard error, exits 2 and prints
nothing.
"""

import json
import math
import sys

KEEP = 604800
STATUSES = ("none", "active", "past_due", "canceled")
ROOT_FIELDS = {"now", "factories", "checkpoints", "sessions", "billing"}
OPTIONAL_ROOT = {"volume_retention_seconds"}
FACTORY_FIELDS = {"user_id", "factory_id", "entitlement_status", "stopped_at",
                  "running", "hold", "volumes"}
VOLUME_FIELDS = {"id"}
CHECKPOINT_FIELDS = {"id", "user_id", "factory_id", "volume_id"}
SESSION_FIELDS = {"id", "user_id", "expires_at"}
BILLING_FIELDS = {"id", "user_id", "retention_until"}


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("a JSON field occurs twice")
    return row


def identifier(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    return value


def seconds(value, field, allow_none=False):
    if value is None and allow_none:
        return None
    if isinstance(value, bool) or not isinstance(value, (int, float)) \
            or not math.isfinite(value) or value < 0:
        raise ValueError(f"{field} must be a nonnegative number")
    return value


def flag(value, field):
    if not isinstance(value, bool):
        raise ValueError(f"{field} must be true or false")
    return value


def exact(row, fields, where):
    if not isinstance(row, dict) or set(row) != fields:
        raise ValueError(f"{where} needs exactly {', '.join(sorted(fields))}")
    return row


def volume_reason(factory, now, keep):
    """Why a volume stays, or None when it may go."""
    if factory["hold"]:
        return "hold"
    if factory["running"]:
        return "running"
    status = factory["entitlement_status"]
    if status == "active":
        return "active"
    if status == "past_due":
        return "past due"
    if status != "canceled":
        return "not canceled"
    stopped_at = factory["stopped_at"]
    if stopped_at is None:
        return "not stopped"
    if now - stopped_at < keep:
        return "retention"
    return None


def factories_of(rows):
    if not isinstance(rows, list):
        raise ValueError("factories must be a list")
    found = {}
    volumes = {}
    for index, raw in enumerate(rows):
        where = f"factories[{index}]"
        row = exact(raw, FACTORY_FIELDS, where)
        user_id = identifier(row["user_id"], f"{where}.user_id")
        factory_id = identifier(row["factory_id"], f"{where}.factory_id")
        key = (user_id, factory_id)
        if key in found:
            raise ValueError(f"{where} repeats a factory")
        status = row["entitlement_status"]
        if status not in STATUSES:
            raise ValueError(f"{where}.entitlement_status is unknown")
        if not isinstance(row["volumes"], list):
            raise ValueError(f"{where}.volumes must be a list")
        owned = []
        for offset, item in enumerate(row["volumes"]):
            place = f"{where}.volumes[{offset}]"
            volume = exact(item, VOLUME_FIELDS, place)
            volume_id = identifier(volume["id"], f"{place}.id")
            if volume_id in volumes:
                raise ValueError(f"{place}.id repeats")
            volumes[volume_id] = key
            owned.append(volume_id)
        found[key] = {
            "user_id": user_id,
            "factory_id": factory_id,
            "entitlement_status": status,
            "stopped_at": seconds(row["stopped_at"], f"{where}.stopped_at",
                                  allow_none=True),
            "running": flag(row["running"], f"{where}.running"),
            "hold": flag(row["hold"], f"{where}.hold"),
            "volumes": owned,
        }
    return found, volumes


def records(rows, fields, name, time_field=None):
    if not isinstance(rows, list):
        raise ValueError(f"{name} must be a list")
    seen = set()
    parsed = []
    for index, raw in enumerate(rows):
        where = f"{name}[{index}]"
        row = exact(raw, fields, where)
        item_id = identifier(row["id"], f"{where}.id")
        if item_id in seen:
            raise ValueError(f"{where}.id repeats")
        seen.add(item_id)
        item = {"id": item_id, "user_id": identifier(row["user_id"], f"{where}.user_id")}
        if "factory_id" in fields:
            item["factory_id"] = identifier(row["factory_id"], f"{where}.factory_id")
        if "volume_id" in fields:
            item["volume_id"] = identifier(row["volume_id"], f"{where}.volume_id")
        if time_field:
            item[time_field] = seconds(row[time_field], f"{where}.{time_field}")
        parsed.append(item)
    return parsed


def grouped(users):
    remove = []
    for user_id in sorted(users):
        row = users[user_id]
        if not any(row[kind] for kind in ("volumes", "checkpoints", "sessions", "billing")):
            continue
        remove.append({
            "user_id": user_id,
            "volumes": sorted(row["volumes"], key=lambda item: item["id"]),
            "checkpoints": sorted(row["checkpoints"], key=lambda item: item["id"]),
            "sessions": sorted(row["sessions"], key=lambda item: item["id"]),
            "billing": sorted(row["billing"], key=lambda item: item["id"]),
        })
    return remove


def empty_user():
    return {"volumes": [], "checkpoints": [], "sessions": [], "billing": []}


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object")
    keys = set(data)
    if not ROOT_FIELDS <= keys or keys - ROOT_FIELDS - OPTIONAL_ROOT:
        raise ValueError(
            "expected now, factories, checkpoints, sessions and billing")
    now = seconds(data["now"], "now")
    keep = KEEP
    if "volume_retention_seconds" in data:
        keep = seconds(data["volume_retention_seconds"], "volume_retention_seconds")

    factories, volumes = factories_of(data["factories"])
    checkpoints = records(data["checkpoints"], CHECKPOINT_FIELDS, "checkpoints")
    sessions = records(data["sessions"], SESSION_FIELDS, "sessions", "expires_at")
    billing = records(data["billing"], BILLING_FIELDS, "billing", "retention_until")

    users = {}
    retained = []
    gone = set()

    for factory in factories.values():
        reason = volume_reason(factory, now, keep)
        bucket = users.setdefault(factory["user_id"], empty_user())
        for volume_id in factory["volumes"]:
            if reason is None:
                gone.add(volume_id)
                bucket["volumes"].append(
                    {"id": volume_id, "factory_id": factory["factory_id"]})
            else:
                retained.append({
                    "kind": "volume", "id": volume_id,
                    "user_id": factory["user_id"],
                    "factory_id": factory["factory_id"], "reason": reason,
                })

    for checkpoint in checkpoints:
        key = (checkpoint["user_id"], checkpoint["factory_id"])
        factory = factories.get(key)
        if factory is None:
            raise ValueError("checkpoint names an unknown factory")
        owner = volumes.get(checkpoint["volume_id"])
        if owner != key:
            raise ValueError("checkpoint names an unknown volume")
        bucket = users.setdefault(checkpoint["user_id"], empty_user())
        if checkpoint["volume_id"] in gone:
            bucket["checkpoints"].append({
                "id": checkpoint["id"],
                "factory_id": checkpoint["factory_id"],
                "volume_id": checkpoint["volume_id"],
            })
        else:
            reason = "hold" if factory["hold"] else "volume kept"
            retained.append({
                "kind": "checkpoint", "id": checkpoint["id"],
                "user_id": checkpoint["user_id"],
                "factory_id": checkpoint["factory_id"],
                "volume_id": checkpoint["volume_id"], "reason": reason,
            })

    for session in sessions:
        bucket = users.setdefault(session["user_id"], empty_user())
        if now >= session["expires_at"]:
            bucket["sessions"].append({"id": session["id"]})
        else:
            retained.append({
                "kind": "session", "id": session["id"],
                "user_id": session["user_id"], "reason": "not expired",
            })

    for record in billing:
        bucket = users.setdefault(record["user_id"], empty_user())
        if now >= record["retention_until"]:
            bucket["billing"].append({"id": record["id"]})
        else:
            retained.append({
                "kind": "billing", "id": record["id"],
                "user_id": record["user_id"], "reason": "billing retention",
            })

    retained.sort(key=lambda item: (item["kind"], item["user_id"], item["id"]))
    return {"remove": grouped(users), "retained": retained}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          object_pairs_hook=unique)
        result = plan(data)
    except (ValueError, RecursionError, UnicodeDecodeError) as error:
        print(f"cloud data retention plan: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
