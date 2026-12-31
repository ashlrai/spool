#!/usr/bin/env python3
"""Place queued cloud jobs on workers in the regions their customer allows.
Nothing is started.

Read one JSON object from standard input, for example

    {"jobs": [{"id": "j", "user_id": "u", "allowed_regions": ["eu"],
               "preferred_region": "eu", "data_gb": 2}],
     "workers": [{"id": "w", "region": "eu", "slots": 1, "healthy": true,
                  "owner_user_id": null}],
     "regions": [{"id": "eu", "transfer_cost_per_gb": 0.02, "latency_ms": 30}]}

IDs are nonblank strings, unique within each list. `preferred_region` may be
null. `slots` counts the free slots of a worker. A worker with a null
`owner_user_id` is shared, and any other serves only that user. `regions` gives
the cost of moving a gigabyte to each region and the latency there, and lists
every region that a worker is in.

Output:

    {"assignments": [{"job_id": "j", "worker_id": "w", "region": "eu",
                      "transfer_cost": 0.04}],
     "unassigned": []}

Jobs are placed in input order, and each takes one slot. Of the healthy workers
a job may use, it gets one in its preferred region, then the lowest transfer
cost, the lowest latency, the most free slots and the smallest ID. A job left
over says why: "no allowed region" when no worker it may use is in one,
"no healthy worker" or "no available slot". There is no limit across all jobs.

Malformed input gives a message on stderr, exit 2 and nothing on stdout.
"""

import json
import math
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


def number(value, field):
    if type(value) not in (int, float) or not 0 <= value <= 1e12:
        raise ValueError(f"{field} must be a number from 0 to 1e12")
    return value


def records(data, field):
    values = data[field]
    if not isinstance(values, list) or not all(isinstance(v, dict) for v in values):
        raise ValueError(f"{field} must be a list of objects")
    seen = set()
    for row in values:
        if text(row["id"], f"{field} id") in seen:
            raise ValueError(f"duplicate id in {field}")
        seen.add(row["id"])
    return values


def place(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    regions = {}
    for row in records(data, "regions"):
        regions[row["id"]] = (number(row["transfer_cost_per_gb"], "transfer_cost_per_gb"),
                              number(row["latency_ms"], "latency_ms"))
    workers, free = records(data, "workers"), {}
    for worker in workers:
        if text(worker["region"], "region") not in regions:
            raise ValueError("a worker is in a region that regions does not list")
        if type(worker["slots"]) is not int or worker["slots"] < 0:
            raise ValueError("slots must be a nonnegative integer")
        if type(worker["healthy"]) is not bool:
            raise ValueError("healthy must be a boolean")
        if worker["owner_user_id"] is not None:
            text(worker["owner_user_id"], "owner_user_id")
        free[worker["id"]] = worker["slots"]

    jobs = records(data, "jobs")
    for job in jobs:
        text(job["user_id"], "user_id")
        if not isinstance(job["allowed_regions"], list):
            raise ValueError("allowed_regions must be a list")
        for region in job["allowed_regions"]:
            text(region, "allowed region")
        if job["preferred_region"] is not None:
            text(job["preferred_region"], "preferred_region")
        number(job["data_gb"], "data_gb")

    assignments, unassigned = [], []
    for job in jobs:
        allowed = set(job["allowed_regions"])
        near = [w for w in workers if w["region"] in allowed
                and w["owner_user_id"] in (None, job["user_id"])]
        well = [w for w in near if w["healthy"]]
        open_workers = [w for w in well if free[w["id"]]]
        if not open_workers:
            reason = ("no allowed region" if not near else
                      "no healthy worker" if not well else "no available slot")
            unassigned.append({"job_id": job["id"], "reason": reason})
            continue

        def rank(worker):
            cost, latency = regions[worker["region"]]
            return (worker["region"] != job["preferred_region"], job["data_gb"] * cost,
                    latency, -free[worker["id"]], worker["id"])

        chosen = min(open_workers, key=rank)
        free[chosen["id"]] -= 1
        assignments.append({
            "job_id": job["id"], "worker_id": chosen["id"], "region": chosen["region"],
            "transfer_cost": round(job["data_gb"] * regions[chosen["region"]][0], 6)})
    return {"assignments": assignments, "unassigned": unassigned}


if __name__ == "__main__":
    try:
        report = place(json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=unique))
    except (KeyError, ValueError, RecursionError) as error:
        detail = f"missing field {error}" if isinstance(error, KeyError) else error
        print(f"cloud region placement: {detail}", file=sys.stderr)
        sys.exit(2)
    print(json.dumps(report, separators=(",", ":")))
