#!/usr/bin/env python3
"""Choose another working way to a provider when one fails. No provider is contacted.

Read one JSON object from standard input, for example

    {"now": 1000,
     "jobs": [{"user": "ann", "id": "fix-1", "provider": "claude", "fallbacks": ["codex"]}],
     "connections": [
         {"user": "ann", "provider": "claude", "remaining": 40, "transports": [
             {"kind": "api", "available": true, "free_slots": 2,
              "failed_at": 990, "cooldown_seconds": 60},
             {"kind": "cli", "available": true, "free_slots": 1}]}],
     "attempts": [{"user": "ann", "job": "fix-0", "active": true}]}

A job wants one provider. With fallbacks it may also go to those, in that order. A
connection is one account of a user, with what is left of its plan in any unit and its
transports in the order in which they are tried. A kind is a word such as api, cli,
desktop, web or messages, once in each connection. failed_at and cooldown_seconds come
together. Without them, or with null, nothing failed. Times are in seconds on one clock.

Print one JSON object. Jobs keep the order of the input:

    {"assignments": [{"user": "ann", "job": "fix-1", "connection": 0,
                      "provider": "claude", "transport": "cli"}],
     "running": [{"user": "ann", "job": "..."}],
     "unassigned": [{"user": "ann", "job": "...", "reason": "...", "retry_at": 1050}]}

connection counts from 0 in the input. Only connections of the job's own user count.
running holds jobs with an active attempt, which get no second one. A transport is passed
by while it is not available, for as long as its cooldown lasts, or if nothing is left of
the plan. The next provider comes only when that holds for every transport of the one
before. A transport that is only full comes free, so the job waits for it. The reasons:

    no_free_slot      a transport works, and all its slots are taken
    all_unavailable   no transport works. retry_at says when the first cooldown ends
    no_connection     the user has none to any provider that the job may use

Input that cannot be read ends with exit code 2, a message on standard error and nothing
on standard output.
"""

import json
import math
import sys


def invalid(value):
    raise ValueError(f"{value} is not a JSON number")


def rows(value, path):
    if not isinstance(value, list) or not all(isinstance(row, dict) for row in value):
        raise ValueError(f"{path} must be a list of objects")
    return value


def word(value, path):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{path} must be a nonempty string")
    return value


def number(value, path):
    if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
        raise ValueError(f"{path} must be a number from 0")
    return value


def flag(value, path):
    if not isinstance(value, bool):
        raise ValueError(f"{path} must be true or false")
    return value


def transport(row, now, path):
    """How many jobs it takes, and from when on. None if nobody can say when."""
    kind, slots = word(row.get("kind"), f"{path}.kind"), row.get("free_slots")
    if type(slots) is not int or slots < 0:
        raise ValueError(f"{path}.free_slots must be a whole number from 0")
    failed, rest = row.get("failed_at"), row.get("cooldown_seconds")
    if (failed is None) != (rest is None):
        raise ValueError(f"{path} needs failed_at and cooldown_seconds together")
    ready = now
    if failed is not None:
        if number(failed, f"{path}.failed_at") > now:
            raise ValueError(f"{path}.failed_at must not be after now")
        ready = max(now, failed + number(rest, f"{path}.cooldown_seconds"))
    works = flag(row.get("available"), f"{path}.available")
    return {"kind": kind, "slots": slots, "ready": ready if works else None}


def connections(data, now):
    """Each user's ways to each provider, in the order in which they are tried."""
    found = {}
    for index, row in enumerate(rows(data.get("connections"), "connections")):
        path = f"connections[{index}]"
        who = word(row.get("user"), f"{path}.user"), word(row.get("provider"), f"{path}.provider")
        left = number(row.get("remaining"), f"{path}.remaining")
        ways = rows(row.get("transports"), f"{path}.transports")
        ways = [transport(way, now, f"{path}.transports[{at}]") for at, way in enumerate(ways)]
        if len({way["kind"] for way in ways}) < len(ways):
            raise ValueError(f"{path} repeats a kind of transport")
        for way in ways:
            way["connection"] = index
            if not left:
                way["ready"] = None
        found.setdefault(who, []).extend(ways)
    return found


def place(user, wanted, ways, now):
    """Take a slot for a job of this user, or say why there is none."""
    known, ends = False, []
    for provider in wanted:
        known |= (user, provider) in ways
        there = [way for way in ways.get((user, provider), []) if way["ready"] is not None]
        works = [way for way in there if way["ready"] <= now]
        for way in works:
            if way["slots"]:
                way["slots"] -= 1
                return True, {"connection": way["connection"], "provider": provider,
                              "transport": way["kind"]}
        if works:
            return False, {"reason": "no_free_slot"}
        ends += [way["ready"] for way in there]
    if not known:
        return False, {"reason": "no_connection"}
    return False, {"reason": "all_unavailable", **({"retry_at": min(ends)} if ends else {})}


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object with now, jobs, connections and attempts")
    now = number(data.get("now"), "now")
    active = set()
    for index, row in enumerate(rows(data.get("attempts"), "attempts")):
        path = f"attempts[{index}]"
        who = word(row.get("user"), f"{path}.user"), word(row.get("job"), f"{path}.job")
        if flag(row.get("active"), f"{path}.active"):
            active.add(who)
    ways, seen = connections(data, now), set()
    found = {"assignments": [], "running": [], "unassigned": []}
    for index, row in enumerate(rows(data.get("jobs"), "jobs")):
        path = f"jobs[{index}]"
        user, name = word(row.get("user"), f"{path}.user"), word(row.get("id"), f"{path}.id")
        if (user, name) in seen:
            raise ValueError(f"{path} repeats a job")
        seen.add((user, name))
        others = row.get("fallbacks")
        if others is None:
            others = []
        if not isinstance(others, list):
            raise ValueError(f"{path}.fallbacks must be a list")
        wanted = [word(row.get("provider"), f"{path}.provider")]
        wanted += [word(other, f"{path}.fallbacks") for other in others]
        job = {"user": user, "job": name}
        if (user, name) in active:
            found["running"].append(job)
            continue
        given, says = place(user, dict.fromkeys(wanted), ways, now)
        found["assignments" if given else "unassigned"].append({**job, **says})
    return found


def main():
    try:
        text = sys.stdin.buffer.read().decode("utf-8")
        found = json.dumps(plan(json.loads(text, parse_constant=invalid)), allow_nan=False)
    except (ValueError, OverflowError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(found)
    return 0


if __name__ == "__main__":
    sys.exit(main())
