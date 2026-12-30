#!/usr/bin/env python3
"""Name the factory stage that keeps ready jobs waiting longest.

Pass one JSON object on standard input to python3 -B factory_bottleneck_report.py.

    {"now": 1000,
     "jobs": [
       {"id": "one", "repository": "spool",
        "events": [{"stage": "ready", "at": 10},
                   {"stage": "started", "at": 40},
                   {"stage": "pr_opened", "at": 70},
                   {"stage": "checks_finished", "at": 90},
                   {"stage": "merged", "at": 95},
                   {"stage": "installed", "at": 100}]}]}

Each job has an id, a repository and a list of events in the order they
were recorded. An event has a stage - one of ready, started, pr_opened,
checks_finished, merged or installed - and a nonnegative Unix timestamp
at. A job is finished once an installed event is recorded. An unfinished
job names the stage it waits in with current_stage; when that is missing,
the stage of its last event is used.

The report measures each wait between two consecutive events and charges
it to the stage the job was in, and the elapsed wait of an unfinished job,
from its last event to now, to its current stage. Waits are grouped by
stage and by repository. Each group reports total seconds, count, median
and nearest-rank p95. The bottleneck is the stage with the largest total
seconds; a tie breaks by stage name.

An identical event recorded twice counts once. A job whose event
timestamps go backward, and an unfinished job whose last event is after
now, are inconsistent: their ids are listed under inconsistent and they
are left out of the statistics.

The output is one JSON object:

    {"stages": {"ready": {"seconds": 150, "count": 2, "median": 75, "p95": 80}},
     "repositories": {"spool": {"seconds": 220, "count": 2, "median": 110, "p95": 140}},
     "bottleneck": "ready",
     "inconsistent": ["two"]}

Exit 2 for bad input, with a message on stderr and nothing on stdout.
"""

import json
import math
import sys

STAGES = ("ready", "started", "pr_opened", "checks_finished", "merged", "installed")


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def timestamp(value, name):
    if not isinstance(value, (int, float)) or isinstance(value, bool) or value < 0:
        fail(f"{name} must be a nonnegative number")
    return value


def nonblank(value, name):
    if not isinstance(value, str) or not value.strip():
        fail(f"{name} must be a nonblank string")
    return value


def median(values):
    ordered = sorted(values)
    middle = len(ordered) // 2
    if len(ordered) % 2:
        return ordered[middle]
    return (ordered[middle - 1] + ordered[middle]) / 2


def p95(values):
    ordered = sorted(values)
    rank = max(1, math.ceil(0.95 * len(ordered)))
    return ordered[rank - 1]


def summarize(values):
    return {
        "seconds": sum(values),
        "count": len(values),
        "median": median(values),
        "p95": p95(values),
    }


def events_of(job):
    events = job.get("events")
    if not isinstance(events, list):
        fail("events must be a list")
    seen = set()
    unique = []
    for item in events:
        if not isinstance(item, dict):
            fail("each event must be an object")
        stage = item.get("stage")
        if stage not in STAGES:
            fail("event stage must be one of " + ", ".join(STAGES))
        at = timestamp(item.get("at"), "event at")
        if (stage, at) not in seen:
            seen.add((stage, at))
            unique.append((stage, at))
    return unique


def measure(data):
    if not isinstance(data, dict) or not isinstance(data.get("jobs"), list):
        fail("jobs must be a list")
    now = timestamp(data.get("now"), "now")
    stages = {}
    repositories = {}
    inconsistent = []
    ids = set()

    def charge(stage, repository, seconds):
        stages.setdefault(stage, []).append(seconds)
        repositories.setdefault(repository, []).append(seconds)

    for job in data["jobs"]:
        if not isinstance(job, dict):
            fail("each job must be an object")
        identifier = nonblank(job.get("id"), "job id")
        if identifier in ids:
            fail("job id occurs twice")
        ids.add(identifier)
        repository = nonblank(job.get("repository"), "repository")
        current = job.get("current_stage")
        if current is not None and current not in STAGES:
            fail("current_stage must be a stage name")
        events = events_of(job)
        finished = any(stage == "installed" for stage, _ in events)
        out_of_order = any(
            events[i][1] < events[i - 1][1] for i in range(1, len(events)))
        if out_of_order or (events and not finished and events[-1][1] > now):
            inconsistent.append(identifier)
            continue
        for (stage, start), (_, end) in zip(events, events[1:]):
            charge(stage, repository, end - start)
        if events and not finished:
            charge(current or events[-1][0], repository, now - events[-1][1])

    bottleneck = None
    if stages:
        bottleneck = min(stages, key=lambda name: (-sum(stages[name]), name))
    return {
        "stages": {
            name: summarize(stages[name]) for name in STAGES if name in stages},
        "repositories": {
            name: summarize(repositories[name]) for name in sorted(repositories)},
        "bottleneck": bottleneck,
        "inconsistent": inconsistent,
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
