#!/usr/bin/env python3
"""Keep the best verified attempt of each job.

Pass one JSON object on standard input to python3 -B parallel_attempts.py.

    {"jobs": [{"id": "fix", "attempts": [
      {"id": "a", "worker": "ann", "checks_passed": true, "reverted": false,
       "seconds": 10, "lines_changed": 12}]}]}

An attempt counts only when `checks_passed` is true and `reverted` is false.
A worker saying it succeeded is not an input. Among counted attempts, keep
the one with fewer lines changed, then fewer seconds, then the smaller id.
Other attempts of that job are listed in `dropped`. A job with no counted
attempt has `kept` null and a `why`.

The output lists `jobs` in input order. Exit 2 for bad input, with a
message on stderr and nothing on stdout.
"""

import json
import sys


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def number(value, name):
    if not isinstance(value, (int, float)) or isinstance(value, bool) or value < 0:
        fail(f"{name} must be a nonnegative number")
    return value


def choose(job):
    identifier = job.get("id")
    attempts = job.get("attempts")
    if not isinstance(identifier, str) or not identifier.strip():
        fail("job id must be a nonblank string")
    if not isinstance(attempts, list):
        fail("attempts must be a list")
    counted = []
    dropped = []
    seen = set()
    for attempt in attempts:
        if not isinstance(attempt, dict):
            fail("each attempt must be an object")
        attempt_id = attempt.get("id")
        worker = attempt.get("worker")
        if not isinstance(attempt_id, str) or not attempt_id.strip():
            fail("attempt id must be a nonblank string")
        if attempt_id in seen:
            fail("attempt id occurs twice")
        seen.add(attempt_id)
        if not isinstance(worker, str) or not worker.strip():
            fail("worker must be a nonblank string")
        if not isinstance(attempt.get("checks_passed"), bool) or not isinstance(attempt.get("reverted"), bool):
            fail("checks_passed and reverted must be true or false")
        seconds = number(attempt.get("seconds"), "seconds")
        lines = number(attempt.get("lines_changed"), "lines_changed")
        if attempt["checks_passed"] and not attempt["reverted"]:
            counted.append((lines, seconds, attempt_id))
        else:
            dropped.append(attempt_id)
    if not counted:
        return {"id": identifier, "kept": None, "why": "no verified attempt", "dropped": dropped}
    counted.sort()
    kept = counted[0][2]
    dropped.extend(item[2] for item in counted[1:])
    return {"id": identifier, "kept": kept, "dropped": dropped}


def plan(data):
    if not isinstance(data, dict) or not isinstance(data.get("jobs"), list):
        fail("jobs must be a list")
    return {"jobs": [choose(job) if isinstance(job, dict) else fail("each job must be an object") for job in data["jobs"]]}


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(plan(data), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
