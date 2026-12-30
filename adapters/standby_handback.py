#!/usr/bin/env python3
"""Plan a standby handback without moving or starting any jobs.

Read one UTF-8 JSON object from standard input with these fields.

    {"primary": "first", "standby": "second", "epoch": 7,
     "standby_fenced_epoch": 7,
     "jobs": [{"id": "build", "state": "running", "checkpoint": true}]}

The two names are distinct nonblank strings. The epoch is an integer and
standby_fenced_epoch is an integer or null. Each job has a unique nonblank
string id, a state (queued, running, completed or unknown) and an optional
boolean checkpoint that defaults to false.

If the fence does not match the epoch, print a plan with status "wait",
the current epoch, a reason and an empty jobs list. Otherwise status "ready"
gives the next epoch and one action per job in id order. Only jobs that
will run have a target.
"""

import json
import sys


def unique(pairs):
    # A repeated fence or checkpoint must not silently replace the first one.
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON key")
    return obj


def name(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    # JSON escapes can encode lone surrogates that other readers replace.
    try:
        value.encode("utf-8")
    except UnicodeEncodeError:
        raise ValueError(f"{field} must be valid Unicode") from None
    return value


def action(job, primary, standby):
    state = job["state"]
    if state == "queued":
        return {"action": "move_to_primary", "target": primary}
    if state == "running":
        if job.get("checkpoint", False):
            return {"action": "resume_from_checkpoint", "target": primary}
        return {"action": "finish_on_standby", "target": standby}
    if state == "completed":
        return {"action": "keep_completed"}
    return {"action": "hold_for_reconciliation"}


def plan(data):
    fields = {"primary", "standby", "epoch", "standby_fenced_epoch", "jobs"}
    if not isinstance(data, dict) or data.keys() != fields:
        raise ValueError("expected an object with primary, standby, epoch, standby_fenced_epoch and jobs")
    primary = name(data["primary"], "primary")
    standby = name(data["standby"], "standby")
    if primary == standby:
        raise ValueError("primary and standby must be distinct")
    epoch, fence = data["epoch"], data["standby_fenced_epoch"]
    # In Python a boolean can compare equal to epoch 0 or 1.
    if type(epoch) is not int:
        raise ValueError("epoch must be an integer")
    if fence is not None and type(fence) is not int:
        raise ValueError("standby_fenced_epoch must be an integer or null")
    if not isinstance(data["jobs"], list):
        raise ValueError("jobs must be an array")

    jobs = {}
    for index, job in enumerate(data["jobs"]):
        if not isinstance(job, dict) or not job.keys() <= {"id", "state", "checkpoint"}:
            raise ValueError(f"jobs[{index}] must be an object with id, state and optional checkpoint")
        job_id = name(job.get("id"), f"jobs[{index}].id")
        if job_id in jobs:
            raise ValueError(f"duplicate job id at jobs[{index}]")
        if job.get("state") not in ("queued", "running", "completed", "unknown"):
            raise ValueError(f"jobs[{index}].state must be queued, running, completed or unknown")
        if type(job.get("checkpoint", False)) is not bool:
            raise ValueError(f"jobs[{index}].checkpoint must be a boolean")
        jobs[job_id] = job

    if fence != epoch:
        return {"status": "wait", "epoch": epoch, "jobs": [],
                "reason": f"standby is not fenced for epoch {epoch}"}
    return {"status": "ready", "epoch": epoch + 1,
            "jobs": [{"id": key, **action(jobs[key], primary, standby)} for key in sorted(jobs)]}


if __name__ == "__main__":
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique)
        print(json.dumps(plan(data), sort_keys=True))
    except (ValueError, RecursionError) as error:
        sys.exit(f"Invalid handback input: {error}")
