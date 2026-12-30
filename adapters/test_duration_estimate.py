#!/usr/bin/env python3
"""Order waiting checks by the median duration of their latest passing runs.

Read one JSON object from standard input, for example

    {"waiting": [{"id": "a", "check": "build"}],
     "runs": [{"check": "build", "seconds": 12, "finished_at": 100, "result": "passed"}],
     "default_seconds": 5, "history_limit": 3}

IDs and check names are nonblank strings. Waiting IDs must be unique.
Durations and finish times are nonnegative seconds. For each name, take
up to history_limit (a positive integer) runs with result "passed", newest
first by finished_at. Ignore "failed" and "canceled" runs.

Write one JSON object to standard output, for example

    {"checks": [{"id": "a", "check": "build", "seconds": 12, "runs_used": 1,
                 "fallback": false, "changed": false}]}

Checks come longest first. Equal estimates and equal finish times keep
input order. A check with no passing runs uses default_seconds and sets
fallback. Only a latest passing run over twice the median sets changed.
Bad input writes an error to stderr, nothing to stdout and exits 2.
"""

from decimal import Decimal, DecimalException, Inexact, localcontext
from heapq import nlargest
import json
import math
from operator import itemgetter
from statistics import median
import sys


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def invalid_constant(value):
    raise ValueError(f"{value} is not a JSON number")


def records(data, field):
    rows = data.get(field)
    if not isinstance(rows, list):
        raise ValueError(f"{field} must be a list")
    for row in rows:
        if not isinstance(row, dict):
            raise ValueError(f"{field} must contain objects")
        yield row


def text(row, field):
    value = row.get(field)
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    value.encode("utf-8")
    return value


def seconds(row, field):
    value = row.get(field)
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError(f"{field} must be a nonnegative number")
    return Decimal(value)


def estimate(runs, limit, default):
    """A zero median is still an estimate and can reveal a slowdown.

    >>> estimate([(1, 30), (4, 1), (2, 0), (3, 0)], 3, 10)
    {'seconds': 0, 'runs_used': 3, 'fallback': False, 'changed': True}
    """
    recent = nlargest(limit, runs, key=itemgetter(0))
    durations = [duration for _, duration in recent]
    duration = median(durations) if durations else default
    return {"seconds": duration, "runs_used": len(durations), "fallback": not durations,
            "changed": bool(durations) and durations[0] > 2 * duration}


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object")
    default = seconds(data, "default_seconds")
    limit = data.get("history_limit")
    if type(limit) is not int or limit < 1:
        raise ValueError("history_limit must be a positive integer")

    waiting = {}
    for row in records(data, "waiting"):
        identifier = text(row, "id")
        if identifier in waiting:
            raise ValueError("duplicate waiting id")
        waiting[identifier] = text(row, "check")

    passing = {name: [] for name in waiting.values()}
    for run in records(data, "runs"):
        name = text(run, "check")
        finished = seconds(run, "finished_at")
        duration = seconds(run, "seconds")
        result = run.get("result")
        if result not in ("passed", "failed", "canceled"):
            raise ValueError("result must be passed, failed or canceled")
        if result == "passed" and name in passing:
            passing[name].append((finished, duration))

    estimates = {name: estimate(runs, limit, default) for name, runs in passing.items()}
    checks = [{"id": ident, "check": name, **estimates[name]} for ident, name in waiting.items()]
    checks.sort(key=itemgetter("seconds"), reverse=True)
    return {"checks": checks}


def json_number(value):
    if not math.isfinite(value):
        raise ValueError("duration out of range")
    return int(value) if value == value.to_integral_value() else float(value)


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), parse_float=Decimal,
                          parse_constant=invalid_constant, object_pairs_hook=unique)
        # Rounding a fractional median could break a tie or flag a false slowdown.
        with localcontext() as context:
            context.traps[Inexact] = True
            report = json.dumps(plan(data), default=json_number, allow_nan=False)
    except (ValueError, DecimalException, RecursionError, OverflowError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(report)
    return 0


def load_tests(loader, tests, pattern):
    # The adapter checks run unittest discovery on each test_*.py, including this command.
    import doctest

    tests.addTests(doctest.DocTestSuite())
    return tests


if __name__ == "__main__":
    sys.exit(main())
