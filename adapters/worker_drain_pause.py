#!/usr/bin/env python3
"""Plan a factory's maintenance pause without changing any jobs.

Read one UTF-8 JSON object from standard input.

    {"now": 100, "drain_deadline": 90,
     "workers": [{"id": "a", "maintenance_requested": true}],
     "jobs": [{"id": "x", "worker_id": "a", "status": "running", "started_at": 10},
              {"id": "y", "worker_id": "a", "status": "queued", "started_at": null}]}

Times are nonnegative Unix seconds. Omit drain_deadline or use null for no
deadline. IDs are nonblank strings. Repeated rows with the same ID must agree.
maintenance_requested is a boolean. Job status is queued, running or completed.
Queued jobs have a null started_at and may have a null worker_id if unassigned.
All other jobs require a listed worker and a started_at no later than now.

Write one JSON object to standard output, sorted by worker ID and then job ID.

    {"workers": [{"id": "a", "accepts_new_jobs": false,
                  "ready_for_maintenance": false, "running_jobs": ["x"],
                  "reassignable_jobs": ["y"], "checkpoint_jobs": ["x"]}]}

Only requested workers pause new starts and offer queued jobs for reassignment.
When now exceeds drain_deadline their running jobs need checkpoints and
continue running. A requested worker is ready once its last running job
finishes. Malformed input writes an error to standard error, exits 2 and
produces no standard output.
"""

from collections import defaultdict
from decimal import Decimal, InvalidOperation
import json
import sys


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def seconds(value, field):
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError(f"{field} must be nonnegative seconds")
    return value


def records(data, name, fields):
    if not isinstance(data[name], list):
        raise ValueError(f"{name} must be a list")
    for row in data[name]:
        if not isinstance(row, dict) or row.keys() != fields:
            raise ValueError(f"invalid fields in {name}")
        if not isinstance(row["id"], str) or not row["id"].strip():
            raise ValueError(f"{name} need nonblank string IDs")
        row["id"].encode("utf-8")  # Reject lone surrogates before emitting an ID.
        yield row


def validate_job(job, workers, now):
    status = job["status"]
    if status not in ("queued", "running", "completed"):
        raise ValueError("unknown job status")
    worker = job["worker_id"]
    if worker is not None or status != "queued":
        if not isinstance(worker, str) or worker not in workers:
            raise ValueError("unknown worker_id")
    if status == "queued":
        if job["started_at"] is not None:
            raise ValueError("queued jobs must have a null started_at")
    elif seconds(job["started_at"], "started_at") > now:
        raise ValueError("started_at is in the future")


def plan(data):
    if not isinstance(data, dict) or data.keys() - {"drain_deadline"} != {"now", "workers", "jobs"}:
        raise ValueError("expected now, workers, jobs and an optional drain_deadline")
    now = seconds(data["now"], "now")
    deadline = data.get("drain_deadline")
    overdue = deadline is not None and now > seconds(deadline, "drain_deadline")

    workers = {}
    for row in records(data, "workers", {"id", "maintenance_requested"}):
        requested = row["maintenance_requested"]
        if type(requested) is not bool:
            raise ValueError("maintenance_requested must be a boolean")
        if workers.setdefault(row["id"], requested) != requested:
            raise ValueError("conflicting worker ID")

    jobs = {}
    for row in records(data, "jobs", {"id", "worker_id", "status", "started_at"}):
        validate_job(row, workers, now)
        if jobs.setdefault(row["id"], row) != row:
            raise ValueError("conflicting job ID")

    running = defaultdict(list)
    reassignable = defaultdict(list)
    for job_id, job in jobs.items():
        worker = job["worker_id"]
        if job["status"] == "running":
            running[worker].append(job_id)
        elif job["status"] == "queued" and workers.get(worker):
            reassignable[worker].append(job_id)

    result = []
    for worker, requested in sorted(workers.items()):
        active = sorted(running[worker])
        result.append(dict(id=worker, accepts_new_jobs=not requested,
                           ready_for_maintenance=requested and not active,
                           running_jobs=active, reassignable_jobs=sorted(reassignable[worker]),
                           checkpoint_jobs=active if requested and overdue else []))
    return {"workers": result}


if __name__ == "__main__":
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique,
                          parse_float=Decimal)
        print(json.dumps(plan(data), separators=(",", ":")))
    except (ValueError, InvalidOperation, RecursionError) as error:
        print(f"worker drain pause: {error}", file=sys.stderr)
        sys.exit(2)
