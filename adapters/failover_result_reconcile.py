#!/usr/bin/env python3
"""Say what to do with worker results that arrive after a factory fails over.
Nothing is changed and no pull request is opened.

Read one JSON object from standard input, for example

    {"epoch": 2,
     "jobs": [{"id": "j", "accepted_result_id": null}],
     "attempts": [{"id": "a", "job_id": "j", "epoch": 1, "status": "verified"}],
     "pull_requests": [{"id": "7", "job_id": "j", "state": "open"}],
     "results": [{"result_id": "r", "job_id": "j", "attempt_id": "a", "epoch": 1}]}

`epoch` is the current lease epoch. IDs are nonblank strings, unique among jobs,
among attempts and among pull requests. An attempt's `status` is a nonblank
string, and only a "verified" one can be accepted. A pull request's `state` is
open, merged or closed.

Output:

    {"actions": [{"action": "record_pull_request", "job_id": "j",
                  "result_id": "r", "pull_request_id": "7"}],
     "discarded": []}

An action accepts one result for a job. It is "record_pull_request" when the job
has an open or merged pull request, a merged one first, and otherwise
"open_pull_request". A closed pull request does not count. A job gets at most
one action: the result with the newest epoch, then the smallest ID. Older
epochs can still fill a job that has no accepted result.

Every other result is in `discarded` with its reason, in input order: duplicate,
conflicting result id, unknown job, unknown attempt, attempt of another job,
wrong epoch, future epoch, not verified, job already has a result, or another
result chosen.

Malformed input gives a message on stderr, exit 2 and nothing on stdout.
"""

import json
import sys


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def text(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    value.encode()  # A lone surrogate cannot be written out.
    return value


def epoch(value, field):
    if type(value) is not int or value < 0:
        raise ValueError(f"{field} must be a nonnegative integer")
    return value


def rows(data, field):
    values = data[field]
    if not isinstance(values, list) or not all(isinstance(v, dict) for v in values):
        raise ValueError(f"{field} must be a list of objects")
    return values


def by_id(data, field):
    found = {}
    for row in rows(data, field):
        key = text(row["id"], f"{field} id")
        if key in found:
            raise ValueError(f"duplicate id in {field}")
        found[key] = row
    return found


def reconcile(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    lease = epoch(data["epoch"], "epoch")
    jobs = by_id(data, "jobs")
    done = set()
    for job in jobs.values():
        if job["accepted_result_id"] is not None:
            done.add(text(job["accepted_result_id"], "accepted_result_id"))
    attempts = by_id(data, "attempts")
    for attempt in attempts.values():
        text(attempt["job_id"], "attempt job_id")
        epoch(attempt["epoch"], "attempt epoch")
        text(attempt["status"], "attempt status")
    pulls = {}
    for pull in by_id(data, "pull_requests").values():
        job = text(pull["job_id"], "pull request job_id")
        if pull["state"] not in ("open", "merged", "closed"):
            raise ValueError("pull request state must be open, merged or closed")
        if pull["state"] != "closed":
            rank = (pull["state"] != "merged", pull["id"])
            pulls[job] = min(rank, pulls.get(job, rank))

    results, shapes = [], {}
    for row in rows(data, "results"):
        result = (text(row["result_id"], "result_id"), text(row["job_id"], "job_id"),
                  text(row["attempt_id"], "attempt_id"), epoch(row["epoch"], "result epoch"))
        results.append(result)
        shapes.setdefault(result[0], set()).add(result)

    reasons, candidates, seen = {}, {}, set()
    for index, (result_id, job_id, attempt_id, at) in enumerate(results):
        attempt = attempts.get(attempt_id)
        if result_id in done:
            reasons[index] = "duplicate"
        elif len(shapes[result_id]) > 1:
            reasons[index] = "conflicting result id"
        elif result_id in seen:
            reasons[index] = "duplicate"
        elif job_id not in jobs:
            reasons[index] = "unknown job"
        elif attempt is None:
            reasons[index] = "unknown attempt"
        elif attempt["job_id"] != job_id:
            reasons[index] = "attempt of another job"
        elif attempt["epoch"] != at:
            reasons[index] = "wrong epoch"
        elif at > lease:
            reasons[index] = "future epoch"
        elif attempt["status"] != "verified":
            reasons[index] = "not verified"
        elif jobs[job_id]["accepted_result_id"] is not None:
            reasons[index] = "job already has a result"
        else:
            candidates.setdefault(job_id, []).append((-at, result_id, index))
        seen.add(result_id)

    actions = []
    for job_id in sorted(candidates):
        first, *others = sorted(candidates[job_id])
        action = {"action": "open_pull_request", "job_id": job_id, "result_id": first[1]}
        if job_id in pulls:
            action.update(action="record_pull_request", pull_request_id=pulls[job_id][1])
        actions.append(action)
        reasons.update((other[2], "another result chosen") for other in others)
    return {
        "actions": actions,
        "discarded": [{"result_id": results[i][0], "reason": reasons[i]} for i in sorted(reasons)],
    }


if __name__ == "__main__":
    try:
        report = reconcile(json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=unique))
    except (KeyError, ValueError, RecursionError) as error:
        detail = f"missing field {error}" if isinstance(error, KeyError) else error
        print(f"failover result reconcile: {detail}", file=sys.stderr)
        sys.exit(2)
    print(json.dumps(report, separators=(",", ":")))
