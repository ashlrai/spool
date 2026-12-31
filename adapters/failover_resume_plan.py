#!/usr/bin/env python3
"""Plan the new lease holder's work without starting any jobs.

Read one UTF-8 JSON object from standard input.

    {"epoch": 5, "checkpoint_epoch": 3,
     "jobs": [{"id": "build", "attempt": 2, "checkpoint": true},
              {"id": "test", "attempt": 1}],
     "receipts": [{"job": "build", "epoch": 4, "attempt": 3,
                   "kind": "failed", "confirmed": true}],
     "pull_requests": [{"job": "test", "number": 17, "state": "open"}]}

Epochs are nonnegative integers. Neither the checkpoint nor any receipt
may be newer than the lease (epoch). Attempts and PR numbers start at 1.
Each job has a unique nonblank string id, an attempt, an optional state
("running" by default or "completed") and an optional boolean checkpoint
(true for a confirmed checkpoint, false by default).

Receipts and pull requests name a job in the snapshot. A receipt has an
epoch, an attempt, a kind ("completed", "checkpoint" or "failed") and a
boolean confirmed. Only confirmed receipts count. A PR has a number, a
state ("open", "merged" or "closed") and an optional boolean verified
(default false).

Write one JSON object with the lease epoch and one action per job in id order.

    {"epoch": 5, "jobs": [
      {"id": "build", "action": "resume", "checkpoint_epoch": 3,
       "checkpoint_attempt": 2, "next_attempt": 4},
      {"id": "test", "action": "continue_pr", "pr": 17}]}

Completion in the snapshot, a confirmed completion receipt or a verified
merge gives {"id": "build", "action": "done"}. Otherwise continue the
lowest numbered open PR. Without an open PR, resume the latest confirmed
checkpoint by epoch and attempt. Without either, the result would be
{"id": "build", "action": "restart", "next_attempt": 4}. Only resume and
restart get a next_attempt, one above the highest confirmed attempt.
Invalid input exits 2 with an error on standard error and no plan.
"""

from dataclasses import dataclass
import json
import sys
from typing import Optional


@dataclass
class Job:
    attempt: int
    done: bool
    checkpoint: Optional[tuple[int, int]] = None
    pr: Optional[int] = None

    def action(self):
        if self.done:
            return {"action": "done"}
        if self.pr is not None:
            return {"action": "continue_pr", "pr": self.pr}
        if self.checkpoint is not None:
            epoch, attempt = self.checkpoint
            return {"action": "resume", "checkpoint_epoch": epoch,
                    "checkpoint_attempt": attempt, "next_attempt": self.attempt + 1}
        return {"action": "restart", "next_attempt": self.attempt + 1}


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON key")
    return obj


def integer(value, field, minimum=1):
    if type(value) is not int or value < minimum:
        raise ValueError(f"{field} must be an integer of at least {minimum}")
    return value


def checked_epoch(value, field, lease):
    epoch = integer(value, field, 0)
    if epoch > lease:
        raise ValueError(f"{field} is newer than the current lease")
    return epoch


def rows(data, field, allowed):
    if not isinstance(data[field], list):
        raise ValueError(f"{field} must be an array")
    for index, row in enumerate(data[field]):
        where = f"{field}[{index}]"
        if not isinstance(row, dict) or not row.keys() <= allowed:
            raise ValueError(f"{where} must be an object with only the allowed fields")
        yield where, row


def observations(data, field, allowed, jobs):
    for where, row in rows(data, field, allowed):
        if not isinstance(row.get("job"), str) or row["job"] not in jobs:
            raise ValueError(f"{where}.job must name a checkpoint job")
        yield where, row, jobs[row["job"]]


def snapshot_jobs(data, lease):
    snapshot = checked_epoch(data["checkpoint_epoch"], "checkpoint_epoch", lease)
    jobs = {}
    for where, row in rows(data, "jobs", {"id", "attempt", "state", "checkpoint"}):
        key = row.get("id")
        if not isinstance(key, str) or not key.strip():
            raise ValueError(f"{where}.id must be a nonblank string")
        key.encode("utf-8")  # Reject lone surrogates before another reader replaces them.
        if key in jobs:
            raise ValueError(f"duplicate job id at {where}")
        attempt = integer(row.get("attempt"), f"{where}.attempt")
        state = row.get("state", "running")
        if state not in ("running", "completed"):
            raise ValueError(f"{where}.state must be running or completed")
        if type(row.get("checkpoint", False)) is not bool:
            raise ValueError(f"{where}.checkpoint must be a boolean")
        checkpoint = (snapshot, attempt) if row.get("checkpoint") else None
        jobs[key] = Job(attempt, state == "completed", checkpoint)
    return jobs


def apply_receipts(data, jobs, lease):
    fields = {"job", "epoch", "attempt", "kind", "confirmed"}
    for where, row, job in observations(data, "receipts", fields, jobs):
        epoch = checked_epoch(row.get("epoch"), f"{where}.epoch", lease)
        attempt = integer(row.get("attempt"), f"{where}.attempt")
        if row.get("kind") not in ("completed", "checkpoint", "failed"):
            raise ValueError(f"{where}.kind must be completed, checkpoint or failed")
        if type(row.get("confirmed")) is not bool:
            raise ValueError(f"{where}.confirmed must be a boolean")
        if not row["confirmed"]:
            continue
        # A later failed attempt consumes its number but keeps the last good checkpoint.
        job.attempt = max(job.attempt, attempt)
        if row["kind"] == "completed":
            job.done = True
        elif row["kind"] == "checkpoint":
            if job.checkpoint is None or (epoch, attempt) > job.checkpoint:
                job.checkpoint = (epoch, attempt)


def apply_pull_requests(data, jobs):
    fields = {"job", "number", "state", "verified"}
    for where, row, job in observations(data, "pull_requests", fields, jobs):
        number = integer(row.get("number"), f"{where}.number")
        if row.get("state") not in ("open", "merged", "closed"):
            raise ValueError(f"{where}.state must be open, merged or closed")
        if type(row.get("verified", False)) is not bool:
            raise ValueError(f"{where}.verified must be a boolean")
        if row["state"] == "merged" and row.get("verified"):
            job.done = True
        elif row["state"] == "open" and (job.pr is None or number < job.pr):
            job.pr = number


def plan(data):
    fields = {"epoch", "checkpoint_epoch", "jobs", "receipts", "pull_requests"}
    if not isinstance(data, dict) or data.keys() != fields:
        raise ValueError("expected an object with epoch, checkpoint_epoch, jobs, receipts and pull_requests")
    lease = integer(data["epoch"], "epoch", 0)
    jobs = snapshot_jobs(data, lease)
    apply_receipts(data, jobs, lease)
    apply_pull_requests(data, jobs)
    return {"epoch": lease, "jobs": [{"id": key, **jobs[key].action()} for key in sorted(jobs)]}


if __name__ == "__main__":
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique)
        print(json.dumps(plan(data), sort_keys=True))
    except (ValueError, RecursionError) as error:
        print(f"Invalid failover input: {error}", file=sys.stderr)
        sys.exit(2)
