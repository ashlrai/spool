#!/usr/bin/env python3
"""Measure failover and handback from a heartbeat and lease log.

Pass one JSON object on standard input to python3 -B failover_timeline.py.

    {"events": [
      {"kind": "beat", "at": 0, "host": "laptop"},
      {"kind": "claim", "at": 10, "host": "standby"},
      {"kind": "dispatch", "at": 27, "host": "standby", "job": "build"},
      {"kind": "job_done", "at": 40, "job": "build"},
      {"kind": "return", "at": 50, "host": "laptop"},
      {"kind": "standby_idle", "at": 62}]}

Events are in time order. Times are nonnegative seconds. Kinds are beat,
claim, dispatch, return, standby_idle and job_done. A beat, claim or
return names a host. A dispatch or job_done names a job.

Failover seconds run from the last laptop beat to the first standby
dispatch after the claim. Handback seconds run from the laptop's return
to the standby becoming idle. Each is within budget when it is at most
30 seconds. A missing span is null and not within budget.

A job is lost when it was dispatched and never finished. A job id that
appears in more than one dispatch is listed in `duplicate_jobs`.

Exit 2 for bad input, with a message on stderr and nothing on stdout.
"""

import json
import sys

BUDGET = 30
KINDS = {"beat", "claim", "dispatch", "return", "standby_idle", "job_done"}


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def measure(data):
    if not isinstance(data, dict) or not isinstance(data.get("events"), list):
        fail("events must be a list")
    last_beat = None
    claimed_at = None
    first_dispatch = None
    returned_at = None
    idle_at = None
    dispatched = {}
    done = set()
    previous = None
    for event in data["events"]:
        if not isinstance(event, dict):
            fail("each event must be an object")
        kind = event.get("kind")
        at = event.get("at")
        if kind not in KINDS:
            fail("unknown event kind")
        if not isinstance(at, (int, float)) or isinstance(at, bool) or at < 0:
            fail("event time must be a nonnegative number")
        if previous is not None and at < previous:
            fail("events must be in time order")
        previous = at
        if kind in {"beat", "claim", "return"}:
            host = event.get("host")
            if not isinstance(host, str) or not host.strip():
                fail("host must be a nonblank string")
        if kind in {"dispatch", "job_done"}:
            job = event.get("job")
            if not isinstance(job, str) or not job.strip():
                fail("job must be a nonblank string")
        if kind == "beat" and event.get("host") == "laptop":
            last_beat = at
        elif kind == "claim":
            claimed_at = at
        elif kind == "dispatch":
            job = event["job"]
            dispatched[job] = dispatched.get(job, 0) + 1
            if claimed_at is not None and first_dispatch is None and event.get("host") == "standby" and at >= claimed_at:
                first_dispatch = at
        elif kind == "job_done":
            done.add(event["job"])
        elif kind == "return" and event.get("host") == "laptop":
            returned_at = at
        elif kind == "standby_idle" and returned_at is not None and idle_at is None:
            idle_at = at
    failover = None if last_beat is None or first_dispatch is None else first_dispatch - last_beat
    handback = None if returned_at is None or idle_at is None else idle_at - returned_at
    return {
        "failover_seconds": failover,
        "failover_within": failover is not None and failover <= BUDGET,
        "handback_seconds": handback,
        "handback_within": handback is not None and handback <= BUDGET,
        "lost_jobs": sorted(job for job in dispatched if job not in done),
        "duplicate_jobs": sorted(job for job, count in dispatched.items() if count > 1),
    }


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(measure(data), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
