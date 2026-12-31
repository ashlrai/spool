#!/usr/bin/env python3
"""Send a customer's routine jobs to their own local models. No model is loaded
and nothing is started.

Read one JSON object from standard input, for example

    {"user_id": "u",
     "jobs": [{"id": "j", "user_id": "u", "kind": "routine", "context_tokens": 4000,
               "capabilities": ["code"], "locations": ["local"]}],
     "models": [{"id": "m", "user_id": "u", "slots": 1, "context_tokens": 8000,
                 "capabilities": ["code"], "memory_mb": 6000, "loaded": false,
                 "host_id": "h"}],
     "hosts": [{"id": "h", "free_memory_mb": 8000, "online": true}]}

IDs, kinds, capabilities and locations are nonblank strings. IDs are unique
within each list. A job may run on a local model when its `locations` has
"local". `slots` counts the free slots of a model. `free_memory_mb` is what is
free now, so a model that is `loaded` needs no more, and any other takes its
`memory_mb` once, with its first job. A host serves the one user whose models
are on it.

Output:

    {"assignments": [{"job_id": "j", "model_id": "m", "host_id": "h",
                      "compute": "customer_owned", "spool_compute_charge": 0}],
     "unassigned": []}

Jobs are placed in input order, only "routine" ones, and each takes one slot of
the compatible model with the most slots left, then the smallest ID. The others
are left for the ordinary router, each with its reason: "not routine", "local
not allowed", "no compatible model", "host offline", "no free slot" or "not
enough host memory". Jobs and models of other users are left out.

Malformed input gives a message on stderr, exit 2 and nothing on stdout. So does
a host with the models of two users.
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


def count(value, field):
    if type(value) is not int or value < 0:
        raise ValueError(f"{field} must be a nonnegative integer")
    return value


def flag(value, field):
    if type(value) is not bool:
        raise ValueError(f"{field} must be a boolean")
    return value


def words(value, field):
    if not isinstance(value, list):
        raise ValueError(f"{field} must be a list")
    return {text(item, field) for item in value}


def records(data, field):
    values = data[field]
    if not isinstance(values, list) or not all(isinstance(v, dict) for v in values):
        raise ValueError(f"{field} must be a list of objects")
    found = {}
    for row in values:
        if text(row["id"], f"{field} id") in found:
            raise ValueError(f"duplicate id in {field}")
        found[row["id"]] = row
    return found


def route(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    user = text(data["user_id"], "user_id")
    hosts = records(data, "hosts")
    for host in hosts.values():
        count(host["free_memory_mb"], "free_memory_mb")
        flag(host["online"], "online")
    models, owners = records(data, "models"), {}
    for model in models.values():
        host = text(model["host_id"], "host_id")
        if host not in hosts:
            raise ValueError("a model is on a host that hosts does not list")
        owner = text(model["user_id"], "user_id")
        if owners.setdefault(host, owner) != owner:
            raise ValueError("a host has the models of two users")
        count(model["slots"], "slots")
        count(model["context_tokens"], "context_tokens")
        count(model["memory_mb"], "memory_mb")
        flag(model["loaded"], "loaded")
        words(model["capabilities"], "capabilities")
    jobs = records(data, "jobs")
    for job in jobs.values():
        text(job["user_id"], "user_id")
        text(job["kind"], "kind")
        count(job["context_tokens"], "context_tokens")
        words(job["capabilities"], "capabilities")
        words(job["locations"], "locations")

    mine = [m for m in models.values() if m["user_id"] == user]
    slots = {m["id"]: m["slots"] for m in mine}
    memory = {name: host["free_memory_mb"] for name, host in hosts.items()}
    active = {m["id"] for m in mine if m["loaded"]}
    assignments, unassigned = [], []

    def fits(model):
        return model["id"] in active or model["memory_mb"] <= memory[model["host_id"]]

    def choose(job):
        if job["kind"] != "routine":
            return "not routine", None
        if "local" not in job["locations"]:
            return "local not allowed", None
        left = [m for m in mine if m["context_tokens"] >= job["context_tokens"]
                and set(job["capabilities"]) <= set(m["capabilities"])]
        for reason, ok in (("no compatible model", lambda m: True),
                           ("host offline", lambda m: hosts[m["host_id"]]["online"]),
                           ("no free slot", lambda m: slots[m["id"]]),
                           ("not enough host memory", fits)):
            left = [m for m in left if ok(m)]
            if not left:
                return reason, None
        return None, min(left, key=lambda m: (-slots[m["id"]], m["id"]))

    for job in jobs.values():
        if job["user_id"] != user:
            continue
        reason, model = choose(job)
        if model is None:
            unassigned.append({"job_id": job["id"], "reason": reason})
            continue
        if model["id"] not in active:
            memory[model["host_id"]] -= model["memory_mb"]
            active.add(model["id"])
        slots[model["id"]] -= 1
        assignments.append({"job_id": job["id"], "model_id": model["id"],
                            "host_id": model["host_id"], "compute": "customer_owned",
                            "spool_compute_charge": 0})
    return {"assignments": assignments, "unassigned": unassigned}


if __name__ == "__main__":
    try:
        report = route(json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=unique))
    except (KeyError, ValueError, RecursionError) as error:
        detail = f"missing field {error}" if isinstance(error, KeyError) else error
        print(f"byo local model route: {detail}", file=sys.stderr)
        sys.exit(2)
    print(json.dumps(report, separators=(",", ":")))
