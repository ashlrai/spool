#!/usr/bin/env python3
"""Plan how many hosted worker machines to create, keep or retire. No machine is changed.

Read one JSON object from standard input, for example

    {"now": 1000, "waiting": 2, "warm_target": 0, "spend_allowance": 3,
     "idle_timeout": 600,
     "machines": [{"id": "m1", "state": "running", "jobs": 0, "idle_since": 100}]}

Times are in seconds, and counts go up to 10000. `waiting` counts the waiting jobs, and one machine takes
one of them. `state` is starting or running. `jobs` counts the jobs on a machine,
0 for one that is starting. `idle_since` is when a machine last became idle, or
null when that is unknown or does not apply. `warm_target` is the number of spare
machines to hold, SPOOL_WARM_MACHINES, and is 0 when left out. `spend_allowance`
is how many more machines the customer's remaining spend pays for; null means
unknown, so none is created. `idle_timeout` is in seconds.

Output:

    {"create": [{"reason": "waiting job"}],
     "keep": [{"id": "m1", "reason": "waiting job"}],
     "retire": [], "unfunded": 0}

A starting machine and a running one with no jobs are both available. Waiting
jobs take them first, and the warm target holds the next ones. A machine is
created for each job or warm place left over, as far as the allowance goes, and
`unfunded` counts the rest. Only a running machine with no jobs, idle for longer
than the timeout and not needed for either, is retired, the longest idle first.

Malformed input gives a message on stderr, exit 2 and nothing on stdout.
"""

import json
import math
import sys

LIMIT = 10000


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def number(value, field):
    if type(value) not in (int, float) or not 0 <= value < math.inf:
        raise ValueError(f"{field} must be a nonnegative number")
    return value


def count(value, field):
    if type(value) is not int or not 0 <= value <= LIMIT:
        raise ValueError(f"{field} must be an integer from 0 to {LIMIT}")
    return value


def machines(rows):
    if not isinstance(rows, list):
        raise ValueError("machines must be a list")
    seen = set()
    for row in rows:
        if not isinstance(row, dict) or not isinstance(row.get("id"), str) or not row["id"].strip():
            raise ValueError("each machine needs a nonempty string id")
        if row["id"] in seen:
            raise ValueError("duplicate machine id")
        seen.add(row["id"])
        if row["state"] not in ("starting", "running"):
            raise ValueError("state must be starting or running")
        if count(row["jobs"], "jobs") and row["state"] == "starting":
            raise ValueError("a starting machine has no jobs")
        if row["idle_since"] is not None:
            number(row["idle_since"], "idle_since")
    return rows


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    now = number(data["now"], "now")
    waiting = count(data["waiting"], "waiting")
    warm = count(data.get("warm_target", 0), "warm_target")
    allowance = data["spend_allowance"]
    allowance = 0 if allowance is None else count(allowance, "spend_allowance")
    timeout = number(data["idle_timeout"], "idle_timeout")
    rows = machines(data["machines"])

    available = [m for m in rows if not m["jobs"]]

    def expired(m):
        since = m["idle_since"]
        return m["state"] == "running" and since is not None and now - since > timeout

    spare = max(0, len(available) - waiting - warm)
    retired = sorted((m for m in available if expired(m)),
                     key=lambda m: (m["idle_since"], m["id"]))[:spare]
    gone = {m["id"] for m in retired}

    # Waiting jobs take the running machines before the ones still starting.
    kept = sorted((m for m in available if m["id"] not in gone),
                  key=lambda m: (m["state"] != "running", m["id"]))
    reasons = {}
    for place, machine in enumerate(kept):
        if place < waiting:
            reasons[machine["id"]] = "waiting job"
        elif place < waiting + warm:
            reasons[machine["id"]] = "warm target"
        elif machine["state"] == "starting":
            reasons[machine["id"]] = "starting"
        else:
            reasons[machine["id"]] = "not past the idle timeout"

    jobs_short = max(0, waiting - len(available))
    warm_short = max(0, warm - max(0, len(available) - waiting))
    made_for_jobs = min(jobs_short, allowance)
    made_for_warm = min(warm_short, allowance - made_for_jobs)
    return {
        "create": [{"reason": "waiting job"}] * made_for_jobs
        + [{"reason": "warm target"}] * made_for_warm,
        "keep": [{"id": m["id"], "reason": "busy" if m["jobs"] else reasons[m["id"]]}
                 for m in rows if m["id"] not in gone],
        "retire": [{"id": m["id"], "reason": "idle past the timeout"} for m in retired],
        "unfunded": jobs_short + warm_short - made_for_jobs - made_for_warm,
    }


if __name__ == "__main__":
    try:
        result = plan(json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=unique))
    except (KeyError, ValueError, OverflowError, RecursionError) as error:
        detail = f"missing field {error}" if isinstance(error, KeyError) else error
        print(f"warm capacity plan: {detail}", file=sys.stderr)
        sys.exit(2)
    print(json.dumps(result, separators=(",", ":")))
