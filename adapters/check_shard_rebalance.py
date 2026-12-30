#!/usr/bin/env python3
"""Move waiting checks to healthy shards that can finish them sooner.

Read one JSON object from standard input, for example

    {"now": 100,
     "shards": [{"id": "a", "platform": "linux", "healthy": false, "available_at": 90},
                {"id": "b", "platform": "linux", "healthy": true, "available_at": 102}],
     "checks": [{"id": "lint", "shard": "a", "state": "waiting",
                 "seconds": 5, "platforms": ["linux", "mac"]}]}

IDs and platforms are nonblank strings. IDs are unique within each list.
Times are nonnegative seconds. A shard starts at the later of now and
available_at. Add the estimated seconds left for each running or waiting
check in sequence. Done checks take no time. Only a platform in the check's
list may take waiting work. An empty list allows none.

Write one JSON object to standard output

    {"moves": [{"check": "lint", "from": "a", "to": "b"}],
     "unchanged": [], "finish_before": 105, "finish_after": 107, "unassigned": []}

Place checks without a valid shard first. Then move a check only if it
shortens the whole run. Consider longer checks first, breaking ties by ID,
and choose the earliest finish, then shard ID. Moves give final destinations
in order of first reassignment. Unchanged entries have "check" and "shard"
IDs in input order. Finish times are absolute, or now if no work remains.
The first estimate assumes the original assignments can run. The second
excludes waiting checks with no healthy match, whose IDs are in unassigned.
Bad input writes an error to stderr, nothing to stdout and exits 2.
"""

from bisect import insort
from decimal import Decimal, DecimalException, Inexact, localcontext
import json
import sys


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def invalid_constant(value):
    raise ValueError(f"{value} is not a JSON number")


def text(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    value.encode("utf-8")
    return value


def seconds(row, field):
    value = row.get(field)
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError(f"{field} must be a nonnegative number")
    return value


def records(data, field):
    rows = data.get(field)
    if not isinstance(rows, list):
        raise ValueError(f"{field} must be a list")
    result = {}
    for row in rows:
        if not isinstance(row, dict):
            raise ValueError(f"{field} must contain objects")
        name = text(row.get("id"), "id")
        if name in result:
            raise ValueError(f"duplicate id in {field}")
        result[name] = row
    return result


def read_input(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object")
    now = seconds(data, "now")
    start, healthy = {}, {}
    for name, shard in records(data, "shards").items():
        start[name] = max(now, seconds(shard, "available_at"))
        platform = text(shard.get("platform"), "platform")
        if type(shard.get("healthy")) is not bool:
            raise ValueError("healthy must be a boolean")
        if shard["healthy"]:
            healthy[name] = platform

    checks = records(data, "checks")
    for check in checks.values():
        source = text(check.get("shard"), "shard")
        if source not in start:
            raise ValueError("unknown shard")
        if check.get("state") not in ("waiting", "running", "done"):
            raise ValueError("state must be waiting, running or done")
        seconds(check, "seconds")
        if not isinstance(check.get("platforms"), list):
            raise ValueError("platforms must be a list")
        for platform in check["platforms"]:
            text(platform, "platform")
    return now, start, healthy, checks


def plan(data):
    now, start, healthy, checks = read_input(data)
    original = {}
    end = start.copy()
    running = set()
    waiting = {s: [] for s in start}
    stranded = []
    for name, check in checks.items():
        if check["state"] == "done":
            continue
        source, duration = check["shard"], check["seconds"]
        original[source] = original.get(source, start[source]) + duration
        if check["state"] == "running":
            running.add(source)
        elif healthy.get(source) in check["platforms"]:
            waiting[source].append((-duration, name))
        else:
            stranded.append((-duration, name))
            continue
        end[source] += duration
    for queue in waiting.values():
        queue.sort()

    assigned = {}

    def earliest(name):
        choices = (s for s in healthy if healthy[s] in checks[name]["platforms"])
        return min(choices, key=lambda s: (end[s], s), default=None)

    def assign(job, target):
        _, name = job
        assigned[name] = target
        if target is not None:
            end[target] += checks[name]["seconds"]
            insort(waiting[target], job)

    for job in sorted(stranded):
        assign(job, earliest(job[1]))

    # Only removing work from the single last shard can shorten the run.
    # Reconsider earlier candidates whenever a different shard falls behind.
    while True:
        active = [s for s in end if s in running or waiting[s]]
        after = max((end[s] for s in active), default=now)
        last = [s for s in active if end[s] == after]
        if len(last) != 1:
            break
        source = last[0]
        queue = waiting[source]
        for index, job in enumerate(queue):
            _, name = job
            duration = checks[name]["seconds"]
            if not duration and (source in running or len(queue) > 1):
                continue
            target = earliest(name)
            if end[target] + duration < after:
                end[source] -= duration
                assign(queue.pop(index), target)
                break
        else:
            break

    # A check may have changed queues more than once. Report it just once.
    moves = [{"check": name, "from": checks[name]["shard"], "to": target}
             for name, target in assigned.items()
             if target is not None and target != checks[name]["shard"]]
    unassigned = [name for name, target in assigned.items() if target is None]
    unchanged = [{"check": name, "shard": row["shard"]}
                 for name, row in checks.items() if assigned.get(name, row["shard"]) == row["shard"]]
    return {"moves": moves, "unchanged": unchanged, "unassigned": unassigned,
            "finish_before": max(original.values(), default=now), "finish_after": after}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), parse_float=Decimal,
                          parse_constant=invalid_constant, object_pairs_hook=unique)
        # A rounding error must not turn an equal finish into an improvement.
        with localcontext() as context:
            context.traps[Inexact] = True
            report = json.dumps(plan(data), default=float, allow_nan=False)
    except (ValueError, DecimalException, RecursionError, OverflowError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(report)
    return 0


if __name__ == "__main__":
    sys.exit(main())
