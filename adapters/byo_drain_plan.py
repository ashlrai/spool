#!/usr/bin/env python3
"""Plan how lent computers leave service before their offered time ends.

Read one JSON object from standard input:

    {"now": 1900, "checkpoint_grace_seconds": 100,
     "computers": [{"user_id": "u1", "id": "mac", "offered_until": 2000,
                    "paused": false, "disconnected": false,
                    "jobs": [{"id": "j1", "user_id": "u1",
                              "estimated_remaining_seconds": 40,
                              "last_confirmed_checkpoint": null}]}]}

`now`, `offered_until`, `checkpoint_grace_seconds` and
`estimated_remaining_seconds` are nonnegative seconds on one clock.
`last_confirmed_checkpoint` is that clock or null when none is confirmed.
User, computer and job ids are nonempty strings. Computer ids are unique,
and job ids are unique across the input. `paused` and `disconnected` are
booleans. A job's `user_id` matches the computer that holds it.

Write one JSON object with per-computer and per-job actions, in input order:

    {"computers": [{"id": "mac", "user_id": "u1",
                    "accept_jobs": false, "release": false}],
     "jobs": [{"id": "j1", "computer": "mac", "user_id": "u1",
               "action": "finish"}]}

A computer accepts new jobs only while it is not paused or disconnected and
more than `checkpoint_grace_seconds` remain before `offered_until`. Entering
that grace period, a pause, a disconnect, or the offered end stops new jobs.
Drain starts at `offered_until - checkpoint_grace_seconds` when that instant
has arrived, otherwise at `now` when the owner has paused or disconnected.

A running job may finish when the computer is still connected and
`now + estimated_remaining_seconds` is before `offered_until`. Otherwise the
job is asked to checkpoint. Reassignment keeps the original job id and is
planned only when `last_confirmed_checkpoint` is at or after drain start.
The first option stays in that user's compute pool; Spool-provided compute
is a separate second option. Release is allowed only when the computer has
no running jobs and is disconnected or past `offered_until`.

The planner uses no network and changes no external state. Malformed input
writes an error to standard error, exits 2 and writes nothing to standard
output.
"""

import json
import math
import sys

TOP = {"now", "checkpoint_grace_seconds", "computers"}
COMPUTER = {"user_id", "id", "offered_until", "paused", "disconnected", "jobs"}
JOB = {"id", "user_id", "estimated_remaining_seconds", "last_confirmed_checkpoint"}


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
    value.encode("utf-8")


def seconds(value, field):
    if type(value) not in (int, float) or isinstance(value, bool):
        raise ValueError(f"{field} must be a nonnegative number")
    if not math.isfinite(value) or value < 0:
        raise ValueError(f"{field} must be a nonnegative number")
    return value


def flag(value, field):
    if type(value) is not bool:
        raise ValueError(f"{field} must be true or false")
    return value


def load_job(raw, computer_user, seen):
    if not isinstance(raw, dict) or set(raw) != JOB:
        raise ValueError("each job needs id, user_id, estimated_remaining_seconds and last_confirmed_checkpoint")
    text(raw["id"], "job id")
    text(raw["user_id"], "job user_id")
    if raw["id"] in seen:
        raise ValueError("duplicate job id")
    seen.add(raw["id"])
    if raw["user_id"] != computer_user:
        raise ValueError("job user_id must match the computer")
    remaining = seconds(raw["estimated_remaining_seconds"], "estimated_remaining_seconds")
    checkpoint = raw["last_confirmed_checkpoint"]
    if checkpoint is not None:
        checkpoint = seconds(checkpoint, "last_confirmed_checkpoint")
    return {
        "id": raw["id"],
        "user_id": raw["user_id"],
        "remaining": remaining,
        "checkpoint": checkpoint,
    }


def load_computer(raw, seen_computers, seen_jobs):
    if not isinstance(raw, dict) or set(raw) != COMPUTER:
        raise ValueError("each computer needs user_id, id, offered_until, paused, disconnected and jobs")
    text(raw["user_id"], "user_id")
    text(raw["id"], "computer id")
    if raw["id"] in seen_computers:
        raise ValueError("duplicate computer id")
    seen_computers.add(raw["id"])
    if not isinstance(raw["jobs"], list):
        raise ValueError("jobs must be a list")
    jobs = [load_job(job, raw["user_id"], seen_jobs) for job in raw["jobs"]]
    return {
        "user_id": raw["user_id"],
        "id": raw["id"],
        "offered_until": seconds(raw["offered_until"], "offered_until"),
        "paused": flag(raw["paused"], "paused"),
        "disconnected": flag(raw["disconnected"], "disconnected"),
        "jobs": jobs,
    }


def drain_start(computer, now, grace):
    grace_at = computer["offered_until"] - grace
    started = []
    if now >= grace_at:
        started.append(grace_at)
    if computer["paused"] or computer["disconnected"]:
        started.append(now if now < grace_at else grace_at)
    return min(started) if started else None


def job_action(computer, job, now, started):
    if started is None:
        return "continue"
    can_finish = (not computer["disconnected"]
                  and now + job["remaining"] < computer["offered_until"])
    if can_finish:
        return "finish"
    checkpoint = job["checkpoint"]
    if checkpoint is not None and checkpoint >= started and checkpoint <= now:
        return "reassign"
    return "checkpoint"


def plan(data):
    if not isinstance(data, dict) or set(data) != TOP:
        raise ValueError("expected now, checkpoint_grace_seconds and computers")
    now = seconds(data["now"], "now")
    grace = seconds(data["checkpoint_grace_seconds"], "checkpoint_grace_seconds")
    if not isinstance(data["computers"], list):
        raise ValueError("computers must be a list")
    seen_computers, seen_jobs = set(), set()
    computers = [load_computer(row, seen_computers, seen_jobs) for row in data["computers"]]

    computer_rows, job_rows = [], []
    for computer in computers:
        started = drain_start(computer, now, grace)
        remaining = computer["offered_until"] - now
        accept = (not computer["paused"] and not computer["disconnected"]
                  and remaining > grace)
        done = not computer["jobs"]
        release = done and (computer["disconnected"] or now >= computer["offered_until"])
        computer_rows.append({
            "id": computer["id"],
            "user_id": computer["user_id"],
            "accept_jobs": accept,
            "release": release,
        })
        for job in computer["jobs"]:
            action = job_action(computer, job, now, started)
            row = {
                "id": job["id"],
                "computer": computer["id"],
                "user_id": job["user_id"],
                "action": action,
            }
            if action == "reassign":
                row["options"] = [{"compute": "user_pool"}, {"compute": "spool"}]
            job_rows.append(row)
    return {"computers": computer_rows, "jobs": job_rows}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          parse_constant=invalid_constant, object_pairs_hook=unique)
        result = plan(data)
    except (ValueError, RecursionError, UnicodeDecodeError) as error:
        print(f"byo drain plan: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
