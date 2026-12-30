#!/usr/bin/env python3
"""Render the read-only live view one share link of a cloud factory allows.

Reads one JSON object from standard input and writes one JSON object to
standard output:

    {"now": 1000, "share_id": "shr_1", "op": "read",
     "shares": [{"id": "shr_1", "user_id": "u1", "factory_id": "f1",
                 "expires_at": 2000, "revoked": false}],
     "factory": {"user_id": "u1", "factory_id": "f1",
                 "name": "Ridge factory",
                 "tasks": [{"title": "Fix the queue", "state": "running"}],
                 "verified_per_hour": 2.5, "throughput": 9}}

`now` is a time in seconds, `share_id` the share link the caller asked
for, `op` the requested operation (only "read" is allowed), `shares` the
share records and `factory` a snapshot of the factory.

An unknown, expired or revoked share, a share whose user_id or factory_id
does not match the snapshot, and a share record that cannot be read all
return {"status": "unavailable", "read_only": true}, the same object, so a
caller cannot tell which condition occurred. Any op other than "read"
returns {"status": "refused", "read_only": true}.

A good share returns {"status": "ok", "read_only": true} plus whitelisted
fields only: name, tasks (each task reduced to title and state) and, when
present, verified_per_hour and throughput. Task bodies, logs, repositories,
computer names, billing data, grants and tokens are never returned.

Malformed input writes one line to stderr, nothing to stdout, and exits 2.
"""

import json
import sys

TASK_KEEP = ("title", "state")
FACTORY_KEEP = ("name", "verified_per_hour", "throughput")


class Bad(ValueError):
    pass


def unavailable():
    return {"status": "unavailable", "read_only": True}


def share(data):
    for record in data["shares"]:
        if isinstance(record, dict) and record.get("id") == data["share_id"]:
            break
    else:
        return None
    for field in ("user_id", "factory_id"):
        if not isinstance(record.get(field), str) or not record[field]:
            return None
    if (
        not isinstance(record.get("expires_at"), (int, float))
        or isinstance(record["expires_at"], bool)
        or not isinstance(record.get("revoked"), bool)
    ):
        return None
    return record


def view(raw):
    if not isinstance(raw, dict):
        raise Bad("input must be a JSON object")
    if isinstance(raw.get("now"), bool) or not isinstance(raw.get("now"), (int, float)):
        raise Bad("now must be a number")
    if not isinstance(raw.get("share_id"), str) or not raw["share_id"]:
        raise Bad("share_id must be a non-empty string")
    if not isinstance(raw.get("op"), str) or not raw["op"]:
        raise Bad("op must be a non-empty string")
    if not isinstance(raw.get("shares"), list):
        raise Bad("shares must be a list")
    if not isinstance(raw.get("factory"), dict):
        raise Bad("factory must be an object")

    if raw["op"] != "read":
        return {"status": "refused", "read_only": True}

    link = share(raw)
    if link is None or link["revoked"] or raw["now"] >= link["expires_at"]:
        return unavailable()
    factory = raw["factory"]
    if (
        factory.get("user_id") != link["user_id"]
        or factory.get("factory_id") != link["factory_id"]
    ):
        return unavailable()

    out = {"status": "ok", "read_only": True}
    for key in FACTORY_KEEP:
        if key in factory:
            out[key] = factory[key]
    tasks = factory.get("tasks")
    if isinstance(tasks, list):
        out["tasks"] = [
            {key: task[key] for key in TASK_KEEP if key in task}
            for task in tasks
            if isinstance(task, dict)
        ]
    return out


def main():
    try:
        raw = json.load(sys.stdin)
        out = view(raw)
    except (Bad, json.JSONDecodeError, UnicodeDecodeError) as err:
        print(err if isinstance(err, Bad) else "input is not valid JSON", file=sys.stderr)
        return 2
    json.dump(out, sys.stdout, separators=(",", ":"))
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
