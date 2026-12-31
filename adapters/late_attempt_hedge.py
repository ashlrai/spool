#!/usr/bin/env python3
"""Propose a second attempt without starting or stopping any work.

Read one JSON object from standard input, for example

    {"now": 100, "stuck_timeout": 30,
     "jobs": [{"id": "fix", "kind": "build", "started_at": 79,
               "last_progress_at": 99, "attempts": [{"id": "fix-1"}],
               "state": "running", "repeatable": true}],
     "durations": {"build": [8, 10, 90]},
     "free_routes": [{"id": "spare", "kind": "build", "included": true}]}

IDs and kinds are nonblank strings. IDs are unique within each list.
Each job has at least one attempt. State defaults to "running" and may
also be "checking", "merging" or "finished". Repeatable defaults to true.
Times are nonnegative seconds on one clock, with started_at <= last_progress_at
<= now. Durations are recent completed times by kind. The timeout is positive.

Only repeatable running jobs with one attempt qualify. Elapsed time must
exceed twice the kind's median (at least three samples), or time since
progress must reach the timeout. In job order, take the first unused
included route of the same kind. Use the first unused attempt ID of the
form job-2, job-3, etc.

Write one JSON object on standard output, for example

    {"hedges": [{"job": "fix", "attempt": "fix-2", "route": "spare"}],
     "skipped": []}

Each skipped job has a "job" ID and a "reason". Invalid input or arithmetic
that would round at 10,000 significant digits exits 2 with an error on
standard error and nothing on standard output.
"""

from collections import defaultdict, deque
from decimal import Decimal, DecimalException, Inexact, localcontext
import json
from statistics import median
import sys


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def invalid_constant(value):
    raise ValueError(f"{value} is not a JSON number")


def label(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    return value


def seconds(value, field):
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError(f"{field} must be a nonnegative number")
    return Decimal(value)


def records(rows, field):
    if not isinstance(rows, list):
        raise ValueError(f"{field} must be a list")
    seen = set()
    for row in rows:
        if not isinstance(row, dict):
            raise ValueError(f"{field} must contain objects")
        identifier = label(row.get("id"), f"{field} id")
        if identifier in seen:
            raise ValueError(f"{field} repeats an id")
        seen.add(identifier)
    return rows


def duration_limits(durations):
    if not isinstance(durations, dict):
        raise ValueError("durations must map kinds to lists of seconds")
    limits = {}
    for kind, samples in durations.items():
        label(kind, "duration kind")
        if not isinstance(samples, list):
            raise ValueError("expected a list of durations for each kind")
        values = [seconds(sample, "duration") for sample in samples]
        if len(values) >= 3:
            limits[kind] = 2 * median(values)
    return limits


def existing_attempts(jobs, now):
    used = set()
    for job in jobs:
        label(job.get("kind"), "job kind")
        start = seconds(job.get("started_at"), "started_at")
        progress = seconds(job.get("last_progress_at"), "last_progress_at")
        if not start <= progress <= now:
            raise ValueError("expected started_at <= last_progress_at <= now")
        if job.get("state", "running") not in ("running", "checking", "merging", "finished"):
            raise ValueError("unknown job state")
        if not isinstance(job.get("repeatable", True), bool):
            raise ValueError("repeatable must be a boolean")
        attempts = records(job.get("attempts"), "attempts")
        if not attempts:
            raise ValueError("each job needs an original attempt")
        used.update(attempt["id"] for attempt in attempts)
    return used


def skip_reason(job, now, timeout, limit, routes):
    if job.get("state", "running") != "running":
        return job["state"]
    if not job.get("repeatable", True):
        return "not repeatable"
    if len(job["attempts"]) >= 2:
        return "attempt limit"
    late = limit is not None and now - job["started_at"] > limit
    stuck = now - job["last_progress_at"] >= timeout
    if not (late or stuck):
        return "within limits"
    if not routes:
        return "no included route"
    return None


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object")
    now = seconds(data.get("now"), "now")
    timeout = seconds(data.get("stuck_timeout"), "stuck_timeout")
    if not timeout:
        raise ValueError("stuck_timeout must be positive")
    limits = duration_limits(data.get("durations"))
    jobs = records(data.get("jobs"), "jobs")
    used = existing_attempts(jobs, now)
    routes = defaultdict(deque)
    for route in records(data.get("free_routes"), "free_routes"):
        kind = label(route.get("kind"), "route kind")
        if not isinstance(route.get("included"), bool):
            raise ValueError("included must be a boolean")
        if route["included"]:
            routes[kind].append(route["id"])

    hedges, skipped = [], []
    for job in jobs:
        identifier, kind = job["id"], job["kind"]
        reason = skip_reason(job, now, timeout, limits.get(kind), routes[kind])
        if reason:
            skipped.append({"job": identifier, "reason": reason})
            continue
        number = 2
        while f"{identifier}-{number}" in used:
            number += 1
        attempt = f"{identifier}-{number}"
        used.add(attempt)
        hedges.append({"job": identifier, "attempt": attempt, "route": routes[kind].popleft()})
    return {"hedges": hedges, "skipped": skipped}


def main():
    try:
        raw = sys.stdin.buffer.read().decode("utf-8")
        data = json.loads(raw, parse_float=Decimal, parse_constant=invalid_constant,
                          object_pairs_hook=unique)
        # Keep fractional seconds exact at both thresholds.
        with localcontext() as context:
            context.prec = 10_000
            context.traps[Inexact] = True
            result = plan(data)
    except (ValueError, RecursionError, DecimalException) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
