#!/usr/bin/env python3
"""Measure how fast each Repair main issue was taken and closed.

Read one JSON object from standard input, for example

    {"now": 9000,
     "issues": [{"number": 7, "opened": 1000, "taken": 1300, "closed": 2200,
                 "closed_by": "github-actions[bot]"}]}

Times are in seconds on the same clock. "opened" is when GitHub opened the
issue, "taken" the time of its first comment "Taking this", and "closed" when
it was closed. "taken" and "closed" are null while that has not happened.
"closed_by" names who closed it, or is null if that is not known.

An issue is taken late after more than 10 minutes and closed late after more
than 30. Until it is taken or closed, the time up to now counts, so an open
one can be late already. One that closes before anybody takes it was not
waiting any longer, so only the time until then counts.

Print one row for each issue in the order given, and a summary. Minutes have
two decimals and are null if it has not happened. The median is that of the
closed issues

    {"issues": [{"number": 7, "minutes_to_take": 5.0, "minutes_to_close": 20.0,
                 "taken_late": false, "fixed_late": false,
                 "closed_by": "github-actions[bot]"}],
     "summary": {"count": 1, "median_minutes_to_close": 20.0,
                 "taken_late": 0, "fixed_late": 0}}

Bad input gives an error, no output and exit code 2.
"""

import json
import math
from statistics import median
import sys

TAKE, CLOSE = 10 * 60, 30 * 60


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("a field is there twice")
    return row


def constant(name):
    raise ValueError(f"{name} is not a number")


def fields(row, what, *names):
    if not isinstance(row, dict) or row.keys() != set(names):
        raise ValueError(f"{what} has exactly these fields: {', '.join(names)}")


def time(value, what):
    if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
        raise ValueError(f"{what} is not a time")
    return value


def minutes(seconds):
    return None if seconds is None else round(seconds / 60, 2)


def measure(issue, now):
    fields(issue, "an issue", "number", "opened", "taken", "closed", "closed_by")
    number, by = issue["number"], issue["closed_by"]
    if type(number) is not int or number < 1:
        raise ValueError("the number of an issue is a whole number from 1")
    opened = time(issue["opened"], "opened")
    taken, closed = (None if issue[name] is None else time(issue[name], name) for name in ("taken", "closed"))
    if any(at is not None and not opened <= at <= now for at in (opened, taken, closed)):
        raise ValueError(f"the times of issue {number} are not between its opening and now")
    if by is not None and (closed is None or not isinstance(by, str) or not by.strip()):
        raise ValueError(f"closed_by of issue {number} names nobody who closed it")
    end = now if closed is None else closed
    # Somebody can say so after it is closed. Until then nobody had taken it.
    waited = min(end, end if taken is None else taken) - opened
    return waited > TAKE, end - opened > CLOSE, {
        "number": number, "closed_by": by,
        "minutes_to_take": minutes(None if taken is None else taken - opened),
        "minutes_to_close": minutes(None if closed is None else closed - opened)}


def report(data):
    fields(data, "the input", "now", "issues")
    now = time(data["now"], "now")
    if not isinstance(data["issues"], list):
        raise ValueError("issues is a list")
    rows, took = [], []
    for issue in data["issues"]:
        taken_late, fixed_late, row = measure(issue, now)
        rows.append({**row, "taken_late": taken_late, "fixed_late": fixed_late})
        if issue["closed"] is not None:
            took.append(issue["closed"] - issue["opened"])
    if len({row["number"] for row in rows}) != len(rows):
        raise ValueError("an issue is there twice")
    return {"issues": rows, "summary": {
        "count": len(rows), "median_minutes_to_close": minutes(median(took) if took else None),
        "taken_late": sum(row["taken_late"] for row in rows), "fixed_late": sum(row["fixed_late"] for row in rows)}}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant)
        output = json.dumps(report(data), sort_keys=True)
    except (ValueError, OverflowError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
