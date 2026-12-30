#!/usr/bin/env python3
"""Choose the next number of concurrent workers without starting any jobs.

Read one JSON object from standard input, for example

    {"current_concurrency": 4, "running_jobs": 4, "waiting_jobs": 10,
     "free_memory_percent": 40, "min_free_memory_percent": 10,
     "free_disk": 50, "min_free_disk": 5, "remaining_included_usage": 20,
     "spend_cap_reached": false, "provider_refusal": false}

All fields are required. Concurrency and job counts are nonnegative integers.
Memory percentages range from 0 to 100. Disk readings use the same unit.
Disk and remaining usage are nonnegative numbers. Both flags are booleans.

Write one JSON object to standard output, for example

    {"next_concurrency": 8, "reason": "waiting_jobs"}

The first applicable reason wins. "spend_cap" stops dispatch at zero.
"provider_refusal", "low_memory" and "low_disk" halve concurrency once,
rounding down with a floor of one. "no_waiting_jobs" and "no_included_usage"
leave it unchanged. "waiting_jobs" doubles concurrency or starts at one
from zero. If that exceeds running plus waiting jobs, "job_limit" returns
their sum instead.

Invalid input writes an error to standard error and exits 2 without output.
"""

from decimal import Decimal
import json
import math
import sys


def unique(pairs):
    data = dict(pairs)
    if len(data) != len(pairs):
        raise ValueError("duplicate JSON field")
    return data


def finite_number(text):
    # Keep a reading just below a threshold from rounding up to it.
    value = Decimal(text)
    if not math.isfinite(value):
        raise ValueError("expected a finite number")
    return value


def validate(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    for field in ("current_concurrency", "running_jobs", "waiting_jobs"):
        value = data.get(field)
        if type(value) is not int or value < 0:
            raise ValueError(f"{field} must be a nonnegative integer")
    for field in ("free_memory_percent", "min_free_memory_percent"):
        value = data.get(field)
        if type(value) not in (int, Decimal) or not 0 <= value <= 100:
            raise ValueError(f"{field} must be a percentage from 0 to 100")
    for field in ("free_disk", "min_free_disk", "remaining_included_usage"):
        value = data.get(field)
        if type(value) not in (int, Decimal) or value < 0:
            raise ValueError(f"{field} must be a nonnegative number")
    for field in ("spend_cap_reached", "provider_refusal"):
        if type(data.get(field)) is not bool:
            raise ValueError(f"{field} must be a boolean")


def decide(data):
    validate(data)
    if data["spend_cap_reached"]:
        return 0, "spend_cap"

    current = data["current_concurrency"]
    half = max(1, current // 2)
    if data["provider_refusal"]:
        return half, "provider_refusal"
    if data["free_memory_percent"] < data["min_free_memory_percent"]:
        return half, "low_memory"
    if data["free_disk"] < data["min_free_disk"]:
        return half, "low_disk"

    if data["waiting_jobs"] == 0:
        return current, "no_waiting_jobs"
    if data["remaining_included_usage"] == 0:
        return current, "no_included_usage"
    target = max(1, current * 2)
    jobs = data["running_jobs"] + data["waiting_jobs"]
    if jobs < target:
        return jobs, "job_limit"
    return target, "waiting_jobs"


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=unique,
                          parse_float=finite_number, parse_constant=finite_number)
        count, reason = decide(data)
        output = json.dumps({"next_concurrency": count, "reason": reason})
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"invalid input: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
