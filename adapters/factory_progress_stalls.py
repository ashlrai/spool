#!/usr/bin/env python3
"""Flag running factory jobs that stopped making progress.

Read one JSON object from standard input:

    {"now": 1000, "default_stall_seconds": 300,
     "stage_stall_seconds": {"build": 120},
     "jobs": [{"id": "fix-1", "status": "running", "stage": "build",
               "started_at": 800, "last_progress_at": 800,
               "last_heartbeat_at": 999, "checkpoint_at": null}]}

Times are nonnegative seconds on one clock. "default_stall_seconds" and
each value of "stage_stall_seconds" are positive numbers of seconds;
the map keys are nonblank stage names. Each job has exactly the fields
above: "id", "status" and "stage" are nonblank strings, ids are unique,
"started_at" is a timestamp, and "last_progress_at",
"last_heartbeat_at" and "checkpoint_at" are timestamps or null. Every
timestamp must satisfy started_at <= time <= now.

Only jobs whose status is "running" are considered; every other status
is ignored. A running job's last activity is the latest of its start,
last progress and checkpoint times. A heartbeat never counts as
activity. A job is stalled once now minus its last activity reaches the
threshold of its stage, or "default_stall_seconds" when the stage has
no entry.

Write one JSON object on standard output:

    {"stalled": [{"job": "fix-1", "stage": "build", "idle_seconds": 200,
                  "threshold_seconds": 120, "heartbeat_recent": true}],
     "next_stall_at": 1110}

"stalled" lists stalled jobs by longest time without progress, then by
job id. "idle_seconds" is now minus last activity, "threshold_seconds"
is the threshold that applied, and "heartbeat_recent" is true when a
heartbeat arrived within the 15 second blip window of docs/cloud.md —
a live worker does not excuse stalled progress. "next_stall_at" is the
earliest time a still-healthy running job would stall if nothing
progresses, or null when no such job exists, so the caller can schedule
one wake-up. No job is restarted and nothing outside standard output
changes. Malformed input writes an error to standard error, exits 2 and
writes nothing to standard output.
"""

import json
import math
import sys

BLIP = 15  # A worker beat this fresh still counts as alive; docs/cloud.md.
FIELDS = {"now", "jobs", "stage_stall_seconds", "default_stall_seconds"}
JOB_FIELDS = {"id", "status", "stage", "started_at", "last_progress_at",
              "last_heartbeat_at", "checkpoint_at"}
TIMES = ("last_progress_at", "last_heartbeat_at", "checkpoint_at")


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("a JSON field occurs twice")
    return obj


def invalid_constant(value):
    raise ValueError(f"{value} is not a JSON number")


def nonblank(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    value.encode("utf-8")  # Reject lone surrogates before another reader does.
    return value


def seconds(value, field, allow_none=False):
    if value is None and allow_none:
        return None
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ValueError(f"{field} must be a number of seconds")
    if not math.isfinite(value) or value < 0:
        raise ValueError(f"{field} must be a nonnegative, finite time")
    return value


def threshold(value, field):
    value = seconds(value, field)
    if not value:
        raise ValueError(f"{field} must be positive")
    return value


def job(row, index):
    where = f"jobs[{index}]"
    if not isinstance(row, dict) or row.keys() != JOB_FIELDS:
        raise ValueError(f"{where} needs exactly {', '.join(sorted(JOB_FIELDS))}")
    return {
        "id": nonblank(row["id"], f"{where}.id"),
        "status": nonblank(row["status"], f"{where}.status"),
        "stage": nonblank(row["stage"], f"{where}.stage"),
        "started_at": seconds(row["started_at"], f"{where}.started_at"),
        "last_progress_at": seconds(row["last_progress_at"], f"{where}.last_progress_at", True),
        "last_heartbeat_at": seconds(row["last_heartbeat_at"], f"{where}.last_heartbeat_at", True),
        "checkpoint_at": seconds(row["checkpoint_at"], f"{where}.checkpoint_at", True),
    }


def report(data):
    if not isinstance(data, dict) or data.keys() != FIELDS:
        raise ValueError(f"expected an object with exactly {', '.join(sorted(FIELDS))}")
    now = seconds(data["now"], "now")
    if not isinstance(data["jobs"], list):
        raise ValueError("jobs must be a list")
    if not isinstance(data["stage_stall_seconds"], dict):
        raise ValueError("stage_stall_seconds must map stages to seconds")
    limits = {nonblank(stage, "stage_stall_seconds stage"):
              threshold(value, f"stage_stall_seconds[{stage!r}]")
              for stage, value in data["stage_stall_seconds"].items()}
    default = threshold(data["default_stall_seconds"], "default_stall_seconds")

    jobs, seen = [], set()
    for index, row in enumerate(data["jobs"]):
        rec = job(row, index)
        if rec["id"] in seen:
            raise ValueError(f"jobs[{index}] repeats an id")
        seen.add(rec["id"])
        if rec["started_at"] > now:
            raise ValueError(f"jobs[{index}].started_at is after now")
        for key in TIMES:
            at = rec[key]
            if at is not None and not rec["started_at"] <= at <= now:
                raise ValueError(f"jobs[{index}].{key} must lie between started_at and now")
        jobs.append(rec)

    stalled, next_stall = [], None
    for rec in jobs:
        if rec["status"] != "running":
            continue
        activity = max(at for at in
                       (rec["started_at"], rec["last_progress_at"], rec["checkpoint_at"])
                       if at is not None)
        limit = limits.get(rec["stage"], default)
        idle = now - activity
        if idle >= limit:
            beat = rec["last_heartbeat_at"]
            stalled.append({"job": rec["id"], "stage": rec["stage"],
                            "idle_seconds": idle, "threshold_seconds": limit,
                            "heartbeat_recent": beat is not None and now - beat <= BLIP})
        else:
            deadline = activity + limit
            if next_stall is None or deadline < next_stall:
                next_stall = deadline
    stalled.sort(key=lambda row: (-row["idle_seconds"], row["job"]))
    return {"stalled": stalled, "next_stall_at": next_stall}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          object_pairs_hook=unique, parse_constant=invalid_constant)
        result = report(data)
    except (ValueError, RecursionError) as error:
        print(f"factory progress stalls: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
