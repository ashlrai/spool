#!/usr/bin/env python3
"""Check a failover ledger without changing either host.

Pass one JSON object on standard input to python3 -B failover_ledger.py.

    {"epoch": 2, "jobs": ["build"], "events": [
      {"id": "a", "job": "build", "host": "primary", "epoch": 1, "kind": "started"},
      {"id": "b", "job": "build", "host": "standby", "epoch": 2, "kind": "completed"}]}

Use exactly the fields shown. Epochs are nonnegative integers. Job IDs, event
IDs and hosts are nonblank strings. List each pre-failover job once and give
events in arrival order. Only "started" and "completed" are allowed. Replays
must match the first event with that ID.

In the JSON report, "jobs" maps each job to lost, pending, completed or
duplicate, including jobs first seen in the events. "missing" lists jobs
with no events. "duplicates" and "repeated_starts" list jobs at their second
distinct completion and start respectively.

An event is "invalid" if its epoch exceeds the current authority epoch (the
outer "epoch") and "stale" if below the highest epoch seen so far across
both hosts. Both lists give event IDs in arrival order. Exit 1 for any
finding, 0 for none and 2 for bad input.
"""

from collections import Counter
import json
import sys


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("a JSON field occurs twice")
    return obj


def nonblank(value):
    return isinstance(value, str) and bool(value.strip())


def check_epoch(value, field):
    if type(value) is not int or value < 0:
        raise ValueError(f"{field} must be a nonnegative integer")


def distinct_events(events):
    seen = {}
    for index, event in enumerate(events):
        where = f"events[{index}]"
        if not isinstance(event, dict) or event.keys() != {"id", "job", "host", "epoch", "kind"}:
            raise ValueError(f"{where} needs exactly id, job, host, epoch and kind")
        for field in ("id", "job", "host"):
            if not nonblank(event[field]):
                raise ValueError(f"{where}.{field} must be a nonblank string")
        check_epoch(event["epoch"], f"{where}.epoch")
        if event["kind"] not in ("started", "completed"):
            raise ValueError(f"{where}.kind must be started or completed")

        key = event["id"]
        if key not in seen:
            seen[key] = event
            yield event
        elif seen[key] != event:
            raise ValueError(f"{where} reuses an event id with different content")


def report(data):
    if not isinstance(data, dict) or data.keys() != {"epoch", "jobs", "events"}:
        raise ValueError("expected an object with exactly epoch, jobs and events")
    check_epoch(data["epoch"], "epoch")
    if not isinstance(data["jobs"], list) or not all(map(nonblank, data["jobs"])):
        raise ValueError("jobs must be a list of nonblank strings")
    jobs = dict.fromkeys(data["jobs"], "lost")
    if len(jobs) != len(data["jobs"]):
        raise ValueError("a job id occurs twice in jobs")
    if not isinstance(data["events"], list):
        raise ValueError("events must be a list")

    newest = 0
    invalid, stale = [], []
    starts, completions = Counter(), Counter()
    repeated_starts, duplicates = [], []
    for event in distinct_events(data["events"]):
        epoch = event["epoch"]
        if epoch > data["epoch"]:
            invalid.append(event["id"])
        if epoch < newest:
            stale.append(event["id"])
        newest = max(newest, epoch)

        # A late or invalid record can still be evidence of a second run.
        job = event["job"]
        if event["kind"] == "started":
            starts[job] += 1
            if starts[job] == 2:
                repeated_starts.append(job)
            if not completions[job]:
                jobs[job] = "pending"
        else:
            completions[job] += 1
            if completions[job] == 2:
                duplicates.append(job)
            jobs[job] = "duplicate" if completions[job] > 1 else "completed"

    missing = [job for job, status in jobs.items() if status == "lost"]
    return dict(jobs=jobs, missing=missing, duplicates=duplicates,
                repeated_starts=repeated_starts, invalid=invalid, stale=stale)


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique)
        result = report(data)
    except (ValueError, RecursionError) as error:
        print(f"Invalid ledger: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result))
    findings = ("missing", "duplicates", "repeated_starts", "invalid", "stale")
    return int(any(result[key] for key in findings))


if __name__ == "__main__":
    sys.exit(main())
