#!/usr/bin/env python3
"""Plan GitHub polls so quota stays above a reserve. Nothing is sent.

Read one JSON object from standard input:

    {"now": 100,
     "rest": {"remaining": 20, "reset": 10000, "reset_allowance": 100},
     "graphql": {"remaining": 20, "reset": 10000, "reset_allowance": 100},
     "reserved": 5,
     "targets": [{"id": "issues", "api": "rest", "priority": 1,
                  "last_poll": 0, "interval": 60, "etag": "abc"}]}

Times are seconds on the same clock. `now`, `reset`, `last_poll` and
`interval` are numbers. `interval` is greater than zero. `remaining`,
`reset_allowance` and `reserved` are nonnegative integers. REST and GraphQL
each keep their own remaining count, reset time and reset allowance. When
`now` is at or after that API's reset, remaining is the supplied reset
allowance. `reserved` is the floor kept on each API: a call is planned only
while remaining is still above that floor, and each planned call costs 1.

Each target has a unique nonempty string `id`. `api` is `rest`, `graphql` or
`both`. A `both` target uses GraphQL when GraphQL still has a call above the
reserve, otherwise REST. Higher `priority` is planned first. Ties go to the
target that is more overdue (`now - last_poll - interval`), then to `id`.
A target is due when `now >= last_poll + interval`. Targets that are not due
are skipped.

A REST poll whose target has a nonempty string `etag` includes
`If-None-Match`. GraphQL polls do not.

Output:

    {"polls": [{"id": "issues", "api": "rest",
                "headers": {"If-None-Match": "abc"}}],
     "deferred": [],
     "next_poll_at": 160}

`polls` are the planned calls in plan order. `deferred` are due targets that
could not be planned without spending the reserve, in the same order.
`next_poll_at` is the earliest later time a poll could help: a skipped
target's due time, a planned target's next interval, or the reset of an API
a deferred target still needs. With no targets it is `now`.

Malformed input writes a message on stderr, exits 2, and prints nothing.
"""

import json
import sys


APIS = ("rest", "graphql", "both")


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def number(value, name):
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        fail(f"{name} must be a number")
    return value


def whole(value, name):
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        fail(f"{name} must be a nonnegative integer")
    return value


def text(value, name):
    if not isinstance(value, str) or not value:
        fail(f"{name} must be a nonempty string")
    return value


def quota(raw, name, now):
    if not isinstance(raw, dict):
        fail(f"{name} must be an object")
    for field in ("remaining", "reset", "reset_allowance"):
        if field not in raw:
            fail(f"{name} is missing {field}")
    remaining = whole(raw["remaining"], f"{name}.remaining")
    reset = number(raw["reset"], f"{name}.reset")
    allowance = whole(raw["reset_allowance"], f"{name}.reset_allowance")
    if now >= reset:
        remaining = allowance
    return {"remaining": remaining, "reset": reset}


def target(raw, seen):
    if not isinstance(raw, dict):
        fail("target must be an object")
    for field in ("id", "api", "priority", "last_poll", "interval"):
        if field not in raw:
            fail(f"target is missing {field}")
    ident = text(raw["id"], "target.id")
    if ident in seen:
        fail(f"target id {ident} repeats")
    seen.add(ident)
    api = raw["api"]
    if api not in APIS:
        fail("target.api must be rest, graphql or both")
    priority = raw["priority"]
    if isinstance(priority, bool) or not isinstance(priority, int):
        fail("target.priority must be an integer")
    last_poll = number(raw["last_poll"], "target.last_poll")
    interval = number(raw["interval"], "target.interval")
    if interval <= 0:
        fail("target.interval must be greater than zero")
    etag = raw.get("etag")
    if etag is not None and not isinstance(etag, str):
        fail("target.etag must be a string")
    return {
        "id": ident,
        "api": api,
        "priority": priority,
        "last_poll": last_poll,
        "interval": interval,
        "etag": etag or "",
    }


def due_at(row):
    return row["last_poll"] + row["interval"]


def overdue(row, now):
    return now - due_at(row)


def spare(bucket, reserved):
    return bucket["remaining"] > reserved


def choose(api, rest, graphql, reserved):
    if api in ("graphql", "both") and spare(graphql, reserved):
        return "graphql"
    if api in ("rest", "both") and spare(rest, reserved):
        return "rest"
    return None


def poll(row, api):
    item = {"id": row["id"], "api": api}
    if api == "rest" and row["etag"]:
        item["headers"] = {"If-None-Match": row["etag"]}
    return item


def next_time(row, now, planned, rest, graphql):
    if planned:
        return now + row["interval"]
    ready = due_at(row)
    if ready > now:
        return ready
    resets = []
    if row["api"] in ("rest", "both"):
        resets.append(rest["reset"])
    if row["api"] in ("graphql", "both"):
        resets.append(graphql["reset"])
    future = [reset for reset in resets if reset > now]
    return min(future) if future else now


def decide(data):
    if not isinstance(data, dict):
        fail("input is not an object")
    for field in ("now", "rest", "graphql", "reserved", "targets"):
        if field not in data:
            fail(f"missing {field}")
    now = number(data["now"], "now")
    reserved = whole(data["reserved"], "reserved")
    rest = quota(data["rest"], "rest", now)
    graphql = quota(data["graphql"], "graphql", now)
    rows = data["targets"]
    if not isinstance(rows, list):
        fail("targets must be a list")
    seen = set()
    targets = [target(row, seen) for row in rows]
    due = [row for row in targets if due_at(row) <= now]
    due.sort(key=lambda row: (-row["priority"], -overdue(row, now), row["id"]))
    polls = []
    deferred = []
    planned = set()
    for row in due:
        api = choose(row["api"], rest, graphql, reserved)
        if api is None:
            deferred.append(row["id"])
            continue
        if api == "rest":
            rest["remaining"] -= 1
        else:
            graphql["remaining"] -= 1
        polls.append(poll(row, api))
        planned.add(row["id"])
    times = [
        next_time(row, now, row["id"] in planned, rest, graphql) for row in targets
    ]
    return {
        "polls": polls,
        "deferred": deferred,
        "next_poll_at": min(times) if times else now,
    }


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(decide(data), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
