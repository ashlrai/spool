#!/usr/bin/env python3
"""Spend GitHub API quota where work is most likely to have changed.

Read one UTF-8 JSON object from standard input, for example

    {"now": 1200, "reserved": 10,
     "rest": {"remaining": 40, "reset_at": 3600, "reset_allowance": 5000},
     "graphql": {"remaining": 90, "reset_at": 3600, "reset_allowance": 500},
     "targets": [{"id": "events", "api": "rest", "priority": 1,
                  "last_poll": 1100, "interval": 60, "etag": "\"abc\""},
                 {"id": "search", "api": "both", "priority": 2,
                  "last_poll": 900, "interval": 300}]}

`now`, `reset_at`, `last_poll` and `interval` are seconds. `remaining` and
`reset_allowance` count calls; once `now` reaches `reset_at` a pool plans
against `reset_allowance`, which defaults to `remaining`. `reserved` calls in
each pool are never planned. A target is due when `now` reaches
`last_poll` + `interval`. `api` is `rest`, `graphql` or `both`; `both` uses
GraphQL while it can and falls back to REST. `priority` orders due targets
(high first), then the most overdue, then `id`. `etag` is optional.

Write one JSON object to standard output. For the example above

    {"polls": [{"id": "search", "api": "graphql"},
               {"id": "events", "api": "rest",
                "headers": {"If-None-Match": "\"abc\""}}],
     "deferred": [],
     "next_poll_at": 1260}

Each planned poll spends one call of its pool. A REST poll with an etag asks
with `If-None-Match`. `deferred` lists due targets the quota could not pay
for. `next_poll_at` is the earliest time a planned target turns due again, a
waiting target turns due, or a spent pool resets, and null when nothing is
left to wait for. A repeated target id is polled once.

Malformed input writes a message on stderr, exits 2 and prints nothing.
Nothing here talks to the network or changes state outside this process.
"""

import json
import sys


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def number(row, field, name):
    value = row.get(field)
    if not isinstance(value, (int, float)) or isinstance(value, bool):
        fail(f"{name} {field} must be a number")
    return value


def count(row, field, name, default=None):
    value = row.get(field, default)
    if type(value) is not int or value < 0:
        fail(f"{name} {field} must be a nonnegative integer")
    return value


def pool(data, name):
    raw = data.get(name)
    if not isinstance(raw, dict):
        fail(f"{name} must be an object")
    remaining = count(raw, "remaining", name)
    reset_at = number(raw, "reset_at", name)
    allowance = count(raw, "reset_allowance", name, remaining)
    return {"remaining": remaining, "reset_at": reset_at, "reset_allowance": allowance}


def target(raw):
    if not isinstance(raw, dict):
        fail("each target must be an object")
    tid = raw.get("id")
    if not isinstance(tid, str) or not tid.strip():
        fail("target id must be a nonblank string")
    api = raw.get("api")
    if api not in ("rest", "graphql", "both"):
        fail(f"{tid} api must be rest, graphql or both")
    priority = raw.get("priority")
    if type(priority) is not int:
        fail(f"{tid} priority must be an integer")
    last = number(raw, "last_poll", tid)
    interval = number(raw, "interval", tid)
    if interval < 0:
        fail(f"{tid} interval must be nonnegative")
    etag = raw.get("etag")
    if etag is not None and (not isinstance(etag, str) or not etag.strip()):
        fail(f"{tid} etag must be a nonblank string")
    return {"id": tid, "api": api, "priority": priority,
            "last_poll": last, "interval": interval, "etag": etag}


def decide(data):
    if not isinstance(data, dict):
        fail("input is not an object")
    for field in ("now", "rest", "graphql", "reserved", "targets"):
        if field not in data:
            fail(f"missing {field}")
    now = number(data, "now", "input")
    reserved = count(data, "reserved", "input")
    pools = {name: pool(data, name) for name in ("rest", "graphql")}
    if not isinstance(data["targets"], list):
        fail("targets must be a list")

    for raw in pools.values():
        total = raw["reset_allowance"] if now >= raw["reset_at"] else raw["remaining"]
        raw["spendable"] = max(0, total - reserved)

    due, waiting = [], []
    seen = set()
    for raw in data["targets"]:
        item = target(raw)
        if item["id"] in seen:
            continue
        seen.add(item["id"])
        item["due_at"] = item["last_poll"] + item["interval"]
        (due if now >= item["due_at"] else waiting).append(item)

    due.sort(key=lambda item: (-item["priority"], item["due_at"], item["id"]))

    polls, deferred, useful = [], [], []
    for item in due:
        apis = ("graphql", "rest") if item["api"] == "both" else (item["api"],)
        chosen = next((api for api in apis if pools[api]["spendable"] > 0), None)
        if chosen is None:
            deferred.append({"id": item["id"], "reason": "quota"})
            resets = [pools[api]["reset_at"] for api in apis if pools[api]["reset_at"] > now]
            if resets:
                useful.append(min(resets))
            continue
        pools[chosen]["spendable"] -= 1
        poll = {"id": item["id"], "api": chosen}
        if chosen == "rest" and item["etag"] is not None:
            poll["headers"] = {"If-None-Match": item["etag"]}
        polls.append(poll)
        useful.append(now + item["interval"])
    useful += [item["due_at"] for item in waiting]
    return {"polls": polls, "deferred": deferred,
            "next_poll_at": min(useful) if useful else None}


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(decide(data), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
