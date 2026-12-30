#!/usr/bin/env python3
"""Report worker time and avoidable idle share from one JSON object on stdin.

    {"start": 0, "end": 60, "workers": [
      {"id": "a", "intervals": [
        {"start": 0, "end": 45, "state": "busy"},
        {"start": 45, "end": 50, "state": "idle", "reason": "waiting_work"},
        {"start": 50, "end": 60, "state": "offline"}]}]}

Times are seconds, including fractions. Each worker has a unique nonempty
string id. Intervals may arrive in any order within the report period.
Only idle intervals take a reason, one of waiting_work, no_work or unknown.
Exact duplicates count once. All other overlaps are errors.

Output lists workers by id and totals their seconds. The target is met when
waiting_work accounts for less than 5% of busy plus idle seconds. Gaps are
unknown_seconds. Idle time with an unknown reason stays in idle_by_reason.
Either makes target_met null. With no online time, share and target are null.
"""

from collections import Counter
from decimal import Decimal
from fractions import Fraction
import json
import math
import sys


REASONS = ("waiting_work", "no_work", "unknown")


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("duplicate JSON field")
    return row


def fractional_seconds(text):
    # Keep boundaries exact through subtraction and the strict 5% comparison.
    value = Decimal(text)
    if not value:
        return 0
    if not 0 < abs(float(value)) < math.inf:
        raise ValueError("seconds outside the supported range")
    # A set keeps the first copy. Give 10 and 10.0 the same JSON spelling.
    return int(value) if value == value.to_integral_value() else Fraction(value)


def fields(row, name, *keys):
    if not isinstance(row, dict) or row.keys() != set(keys):
        raise ValueError(f"{name} must have exactly these fields: {', '.join(keys)}")


def bounds(row):
    start, end = row["start"], row["end"]
    if type(start) not in (int, Fraction) or type(end) not in (int, Fraction):
        raise ValueError("start and end must be finite numbers")
    if start >= end:
        raise ValueError("end must be later than start")
    return start, end


def measure(intervals, start, end):
    if not isinstance(intervals, list):
        raise ValueError("intervals must be an array")
    spans = set()
    for row in intervals:
        state = row.get("state") if isinstance(row, dict) else None
        if state == "idle":
            fields(row, "idle interval", "start", "end", "state", "reason")
            bucket = row["reason"]
            if bucket not in REASONS:
                raise ValueError("idle reason must be waiting_work, no_work or unknown")
        elif state in ("busy", "offline"):
            fields(row, "interval", "start", "end", "state")
            bucket = state
        else:
            raise ValueError("interval state must be busy, idle or offline")
        left, right = bounds(row)
        if left < start or right > end:
            raise ValueError("interval outside the report period")
        spans.add((left, right, bucket))

    counts = Counter()
    cursor = start
    for left, right, bucket in sorted(spans):
        if left < cursor:
            raise ValueError("overlapping intervals must be identical")
        counts["uncovered"] += left - cursor
        counts[bucket] += right - left
        cursor = right
    counts["uncovered"] += end - cursor
    return counts


def summary(counts):
    reasons = {reason: counts[reason] for reason in REASONS}
    idle = sum(reasons.values())
    online = counts["busy"] + idle
    waiting = reasons["waiting_work"]
    known = online > 0 and not counts["uncovered"] and not reasons["unknown"]
    return dict(
        busy_seconds=counts["busy"],
        offline_seconds=counts["offline"],
        idle_seconds=idle,
        idle_by_reason=reasons,
        unknown_seconds=counts["uncovered"],
        avoidable_idle_share=waiting / online if online else None,
        target_met=100 * waiting < 5 * online if known else None,
    )


def report(data):
    fields(data, "report", "start", "end", "workers")
    start, end = bounds(data)
    if not isinstance(data["workers"], list):
        raise ValueError("workers must be an array")
    workers = {}
    totals = Counter()
    for worker in data["workers"]:
        fields(worker, "worker", "id", "intervals")
        name = worker["id"]
        if not isinstance(name, str) or not name.strip():
            raise ValueError("worker id must be a nonempty string")
        name.encode("utf-8")  # The JSON decoder accepts unpaired surrogates.
        if name in workers:
            raise ValueError("duplicate worker id")
        counts = measure(worker["intervals"], start, end)
        workers[name] = dict(id=name, **summary(counts))
        totals.update(counts)
    return dict(
        start=start,
        end=end,
        workers=[workers[key] for key in sorted(workers)],
        totals=summary(totals),
    )


def main():
    try:
        data = json.load(sys.stdin.buffer, object_pairs_hook=unique, parse_float=fractional_seconds)
        output = json.dumps(report(data), sort_keys=True, allow_nan=False, default=float)
    except ValueError as error:
        sys.exit(f"Invalid idle capacity input: {error}")
    except (ArithmeticError, RecursionError):
        sys.exit("Invalid idle capacity input: number or nesting too large")
    print(output)


if __name__ == "__main__":
    main()
