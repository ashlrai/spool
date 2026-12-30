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

Moves are in assignment order. Unchanged entries have "check" and "shard"
IDs in input order. Finish times are absolute, or now if no work remains.
The first estimate assumes the original assignments can run. The second
excludes waiting checks with no healthy match, whose IDs are in unassigned.
Bad input writes an error to stderr, nothing to stdout and exits 2.
"""

from collections import Counter, defaultdict
from decimal import Decimal, DecimalException, Inexact, localcontext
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


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object")
    now = seconds(data, "now")
    end, healthy = {}, {}
    for name, shard in records(data, "shards").items():
        end[name] = max(now, seconds(shard, "available_at"))
        platform = text(shard.get("platform"), "platform")
        if type(shard.get("healthy")) is not bool:
            raise ValueError("healthy must be a boolean")
        if shard["healthy"]:
            healthy[name] = platform

    checks = records(data, "checks")
    count = Counter()
    waiting = []
    for check in checks.values():
        source = text(check.get("shard"), "shard")
        if source not in end:
            raise ValueError("unknown shard")
        if check.get("state") not in ("waiting", "running", "done"):
            raise ValueError("state must be waiting, running or done")
        duration = seconds(check, "seconds")
        if not isinstance(check.get("platforms"), list):
            raise ValueError("platforms must be a list")
        for platform in check["platforms"]:
            text(platform, "platform")
        if check["state"] != "done":
            end[source] += duration
            count[source] += 1
        if check["state"] == "waiting":
            waiting.append(check)

    def finish():
        # A future availability matters only if the shard has work.
        return max((end[s] for s in end if count[s]), default=now)

    def earliest(check):
        choices = (s for s in healthy if healthy[s] in check["platforms"])
        return min(choices, key=lambda s: (end[s], s), default=None)

    moves, unassigned = [], []

    def assign(check, target):
        end[target] += check["seconds"]
        count[target] += 1
        moves.append({"check": check["id"], "from": check["shard"], "to": target})

    before = finish()
    required = []
    optional = defaultdict(list)
    # Remove all invalid assignments before comparing destinations.
    for check in sorted(waiting, key=lambda c: (-c["seconds"], c["id"])):
        source = check["shard"]
        if healthy.get(source) in check["platforms"]:
            optional[source].append(check)
        else:
            end[source] -= check["seconds"]
            count[source] -= 1
            required.append(check)
    for check in required:
        target = earliest(check)
        if target is None:
            unassigned.append(check["id"])
        else:
            assign(check, target)

    # Only removing work from the single last shard can shorten the run.
    # Reconsider earlier candidates whenever a different shard falls behind.
    while True:
        after = finish()
        last = [s for s in end if count[s] and end[s] == after]
        if len(last) != 1:
            break
        source = last[0]
        for check in optional[source]:
            duration = check["seconds"]
            if not duration and count[source] > 1:
                continue
            target = earliest(check)
            if end[target] + duration < after:
                end[source] -= duration
                count[source] -= 1
                optional[source].remove(check)
                assign(check, target)
                break
        else:
            break

    changed = {move["check"] for move in moves} | set(unassigned)
    unchanged = [{"check": name, "shard": row["shard"]}
                 for name, row in checks.items() if name not in changed]
    return {"moves": moves, "unchanged": unchanged, "unassigned": unassigned,
            "finish_before": before, "finish_after": after}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), parse_float=Decimal,
                          object_pairs_hook=unique)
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
