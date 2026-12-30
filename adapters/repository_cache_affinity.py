#!/usr/bin/env python3
"""Send each queued job to the worker whose caches let it finish soonest.

Read one JSON object from standard input, for example

    {"checkout_seconds": 60, "build_seconds": 300,
     "jobs": [{"id": "j1", "repository": "app", "environment": "linux",
               "lock_hash": "h1", "seconds": 120}],
     "workers": [{"id": "w1", "environments": ["linux"], "slots": 2, "speed": 1.5,
                  "cached": [{"repository": "app", "lock_hash": "h1"}]}]}

Jobs wait in priority order, which is their order in "jobs". Each needs a
unique id (a nonblank string or an integer), the repository it builds, the
environment it requires, the hash of its lock file and an estimated run time
of nonnegative "seconds". Each worker needs a unique id, the "environments"
it supports as nonblank strings, a nonnegative integer count of free "slots",
a positive "speed" factor and the repositories it already holds in "cached",
each with the lock-file hash last built there. "checkout_seconds" is what a
checkout of a repository the worker does not have costs; "build_seconds" is
what a build whose lock file changed costs. Both are nonnegative numbers.

A job may go only to a worker that supports its environment and has a free
slot. Its completion time there is its run time divided by the worker's
speed, plus "checkout_seconds" when the repository is absent and
"build_seconds" when the cached lock-file hash differs; an absent repository
needs both. Each job goes to the worker with the lowest completion time,
ties broken by the lowest worker id with integers before strings, and takes
one slot. The worker then holds the repository at the job's lock-file hash
for the later jobs of the same plan.

Write one JSON object with the assignments in job order and the jobs that
found no worker

    {"assignments": [{"job": "j1", "worker": "w1", "seconds": 80.0,
                      "saved_seconds": 360}],
     "unassigned": [{"job": "j2", "reason": "unsupported environment"}]}

"seconds" is the job's estimated completion time on the worker it got, and
"saved_seconds" is what its caches avoid: "checkout_seconds" when the worker
holds the repository and "build_seconds" when its lock-file hash still
matches. An unassigned job says "unsupported environment" when no worker
supports it and "no free slots" when those that do are full.

Malformed input writes a message to standard error, exits 2 and writes
nothing to standard output. The plan reads nothing else and changes nothing
outside its answer.
"""

import json
import math
import sys


def unique_fields(pairs):
    # A repeated field could silently replace a list of cached repositories.
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def invalid_number(value):
    raise ValueError(f"invalid JSON number {value}")


def items(record, field):
    values = record.get(field)
    if not isinstance(values, list):
        raise ValueError(f"{field} must be a list")
    return values


def identifier(value, field):
    if type(value) is int or (isinstance(value, str) and value.strip()):
        return value
    raise ValueError(f"{field} must be a nonblank string or integer")


def nonblank(value, field):
    if not (isinstance(value, str) and value.strip()):
        raise ValueError(f"{field} must be a nonblank string")
    return value


def number(record, field):
    value = record.get(field)
    if type(value) not in (int, float) or not 0 <= value < math.inf:
        raise ValueError(f"{field} must be a nonnegative number")
    return value


def order(identifier):
    # Sort integers before strings so mixed ids still order deterministically.
    return (isinstance(identifier, str), identifier)


def parse(request):
    if not isinstance(request, dict):
        raise ValueError("expected a JSON object")

    jobs, seen = [], set()
    for i, record in enumerate(items(request, "jobs")):
        try:
            if not isinstance(record, dict):
                raise ValueError("expected an object")
            jid = identifier(record.get("id"), "id")
            if jid in seen:
                raise ValueError("duplicate job id")
            seen.add(jid)
            jobs.append({"id": jid,
                         "repository": nonblank(record.get("repository"), "repository"),
                         "environment": nonblank(record.get("environment"), "environment"),
                         "lock_hash": nonblank(record.get("lock_hash"), "lock_hash"),
                         "seconds": number(record, "seconds")})
        except ValueError as error:
            raise ValueError(f"jobs[{i}]: {error}") from error

    workers, seen = [], set()
    for i, record in enumerate(items(request, "workers")):
        try:
            if not isinstance(record, dict):
                raise ValueError("expected an object")
            wid = identifier(record.get("id"), "id")
            if wid in seen:
                raise ValueError("duplicate worker id")
            seen.add(wid)
            environments = items(record, "environments")
            if not all(isinstance(e, str) and e.strip() for e in environments):
                raise ValueError("environments must be a list of nonblank strings")
            slots = record.get("slots")
            if type(slots) is not int or slots < 0:
                raise ValueError("slots must be a nonnegative integer")
            speed = number(record, "speed")
            if not speed:
                raise ValueError("speed must be positive")
            cached = {}
            for j, entry in enumerate(items(record, "cached")):
                if not isinstance(entry, dict):
                    raise ValueError(f"cached[{j}] must be an object")
                repository = nonblank(entry.get("repository"), f"cached[{j}].repository")
                if repository in cached:
                    raise ValueError(f"cached[{j}] repeats a repository")
                cached[repository] = nonblank(entry.get("lock_hash"), f"cached[{j}].lock_hash")
            workers.append({"id": wid, "environments": set(environments),
                            "slots": slots, "speed": speed, "cached": cached})
        except ValueError as error:
            raise ValueError(f"workers[{i}]: {error}") from error
    return jobs, workers, number(request, "checkout_seconds"), number(request, "build_seconds")


def added(job, worker, checkout, build):
    """The cold start a worker still pays: checkout, build, both or neither."""
    cached = worker["cached"].get(job["repository"])
    if cached is None:
        return checkout + build
    return build if cached != job["lock_hash"] else 0


def plan(request):
    jobs, workers, checkout, build = parse(request)
    assignments, unassigned = [], []
    for job in jobs:
        supported = [w for w in workers if job["environment"] in w["environments"]]
        free = [w for w in supported if w["slots"]]
        if not free:
            reason = "no free slots" if supported else "unsupported environment"
            unassigned.append({"job": job["id"], "reason": reason})
            continue
        cost = lambda w: job["seconds"] / w["speed"] + added(job, w, checkout, build)
        best = min(free, key=lambda w: (cost(w), order(w["id"])))
        assignments.append({"job": job["id"], "worker": best["id"],
                            "seconds": cost(best),
                            "saved_seconds": checkout + build - added(job, best, checkout, build)})
        best["slots"] -= 1
        best["cached"][job["repository"]] = job["lock_hash"]
    return {"assignments": assignments, "unassigned": unassigned}


def main():
    try:
        request = json.load(sys.stdin.buffer, object_pairs_hook=unique_fields,
                            parse_constant=invalid_number)
        result = plan(request)
    except (ValueError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
