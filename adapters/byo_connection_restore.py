#!/usr/bin/env python3
"""Reconcile a reconnected customer computer without starting owned jobs again.

Read one JSON object from standard input, for example

    {"now": 1000,
     "computer": {"user_id": "u1", "id": "mac", "revoked": false},
     "reported_jobs": [{"id": "j1", "attempt_id": "a1", "state": "completed",
                        "result_id": "r1"}],
     "cloud_jobs": [{"id": "j1", "user_id": "u1", "attempt_id": "a1",
                     "state": "interrupted", "assigned_computer": "mac"}]}

now is a nonnegative time in seconds. IDs are nonblank strings. revoked is a
boolean. result_id and assigned_computer are a nonblank string or null.
reported state is running, completed, interrupted or failed. cloud state is
queued, running, interrupted or completed. Job ids are unique in each list.

Write one JSON object to standard output

    {"rejected": false, "available": true, "user_id": "u1",
     "computer_id": "mac", "owned_jobs": [],
     "actions": [{"job_id": "j1", "action": "reconcile", "attempt_id": "a1",
                  "result_id": "r1"}],
     "ignored": []}

A revoked computer rejects the whole report: available is false and no work
is restored. Reported jobs of another user, and jobs unknown to the cloud,
are ignored. When the cloud already treats the current attempt as
interrupted, a completed report with a result id is kept for reconciliation.
Otherwise an unfinished job returns to the queue only if no other attempt
owns it. A job another attempt already owns stays with that attempt, and a
duplicate start from the reconnecting computer is discarded. After the
reports are reconciled the computer is available, with the jobs it still
owns. Actions are ordered by job id. Nothing is started, no network is used
and no external state changes.

Malformed input writes an error to standard error, exits 2 and prints
nothing.
"""

import json
import math
import sys

ROOT_FIELDS = {"now", "computer", "reported_jobs", "cloud_jobs"}
COMPUTER_FIELDS = {"user_id", "id", "revoked"}
REPORTED_FIELDS = {"id", "attempt_id", "state", "result_id"}
CLOUD_FIELDS = {"id", "user_id", "attempt_id", "state", "assigned_computer"}
REPORTED_STATES = ("running", "completed", "interrupted", "failed")
CLOUD_STATES = ("queued", "running", "interrupted", "completed")


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("a JSON field occurs twice")
    return row


def identifier(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    return value


def optional_id(value, field):
    if value is None:
        return None
    return identifier(value, field)


def seconds(value, field):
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


def computer_of(raw):
    row = exact(raw, COMPUTER_FIELDS, "computer")
    return {
        "user_id": identifier(row["user_id"], "computer.user_id"),
        "id": identifier(row["id"], "computer.id"),
        "revoked": flag(row["revoked"], "computer.revoked"),
    }


def reported_of(rows):
    if not isinstance(rows, list):
        raise ValueError("reported_jobs must be a list")
    seen = set()
    parsed = []
    for index, raw in enumerate(rows):
        where = f"reported_jobs[{index}]"
        row = exact(raw, REPORTED_FIELDS, where)
        job_id = identifier(row["id"], f"{where}.id")
        if job_id in seen:
            raise ValueError(f"{where}.id repeats")
        seen.add(job_id)
        state = row["state"]
        if state not in REPORTED_STATES:
            raise ValueError(f"{where}.state is unknown")
        parsed.append({
            "id": job_id,
            "attempt_id": identifier(row["attempt_id"], f"{where}.attempt_id"),
            "state": state,
            "result_id": optional_id(row["result_id"], f"{where}.result_id"),
        })
    return parsed


def cloud_of(rows):
    if not isinstance(rows, list):
        raise ValueError("cloud_jobs must be a list")
    found = {}
    for index, raw in enumerate(rows):
        where = f"cloud_jobs[{index}]"
        row = exact(raw, CLOUD_FIELDS, where)
        job_id = identifier(row["id"], f"{where}.id")
        if job_id in found:
            raise ValueError(f"{where}.id repeats")
        state = row["state"]
        if state not in CLOUD_STATES:
            raise ValueError(f"{where}.state is unknown")
        found[job_id] = {
            "id": job_id,
            "user_id": identifier(row["user_id"], f"{where}.user_id"),
            "attempt_id": identifier(row["attempt_id"], f"{where}.attempt_id"),
            "state": state,
            "assigned_computer": optional_id(
                row["assigned_computer"], f"{where}.assigned_computer"),
        }
    return found


def verified(report):
    return report["state"] == "completed" and report["result_id"] is not None


def other_owner(job, report, computer_id):
    if job["attempt_id"] != report["attempt_id"]:
        return True
    assigned = job["assigned_computer"]
    return assigned is not None and assigned != computer_id


def plan(data):
    if not isinstance(data, dict) or set(data) != ROOT_FIELDS:
        raise ValueError(
            "expected now, computer, reported_jobs and cloud_jobs")
    seconds(data["now"], "now")
    computer = computer_of(data["computer"])
    reports = reported_of(data["reported_jobs"])
    cloud = cloud_of(data["cloud_jobs"])

    empty = {
        "rejected": True,
        "available": False,
        "user_id": computer["user_id"],
        "computer_id": computer["id"],
        "owned_jobs": [],
        "actions": [],
        "ignored": [],
    }
    if computer["revoked"]:
        return empty

    actions = []
    ignored = []
    owned = []
    for report in reports:
        job = cloud.get(report["id"])
        if job is None:
            ignored.append({"job_id": report["id"], "reason": "unknown"})
            continue
        if job["user_id"] != computer["user_id"]:
            ignored.append({"job_id": report["id"], "reason": "other user"})
            continue
        if other_owner(job, report, computer["id"]):
            actions.append({
                "job_id": report["id"],
                "action": "keep",
                "attempt_id": job["attempt_id"],
                "discard_attempt_id": report["attempt_id"],
            })
            continue
        if job["state"] == "interrupted":
            if verified(report):
                actions.append({
                    "job_id": report["id"],
                    "action": "reconcile",
                    "attempt_id": report["attempt_id"],
                    "result_id": report["result_id"],
                })
            else:
                actions.append({
                    "job_id": report["id"],
                    "action": "requeue",
                    "attempt_id": report["attempt_id"],
                })
            continue
        if job["state"] == "running" and job["assigned_computer"] == computer["id"]:
            owned.append(report["id"])
            actions.append({
                "job_id": report["id"],
                "action": "resume",
                "attempt_id": report["attempt_id"],
            })
            continue
        if job["state"] in ("queued", "interrupted") or not verified(report):
            actions.append({
                "job_id": report["id"],
                "action": "requeue",
                "attempt_id": report["attempt_id"],
            })
            continue
        actions.append({
            "job_id": report["id"],
            "action": "reconcile",
            "attempt_id": report["attempt_id"],
            "result_id": report["result_id"],
        })

    actions.sort(key=lambda row: row["job_id"])
    ignored.sort(key=lambda row: row["job_id"])
    owned.sort()
    return {
        "rejected": False,
        "available": True,
        "user_id": computer["user_id"],
        "computer_id": computer["id"],
        "owned_jobs": owned,
        "actions": actions,
        "ignored": ignored,
    }


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          object_pairs_hook=unique)
        result = plan(data)
    except (ValueError, RecursionError, UnicodeDecodeError) as error:
        print(f"byo connection restore: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
