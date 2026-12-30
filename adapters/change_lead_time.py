#!/usr/bin/env python3
"""Measure lead time from pull request to installed release.

Pass one JSON object on standard input to python3 -B change_lead_time.py.

    {"changes": [
      {"id": "one", "pr_opened": 10, "merged": 40, "released": 70, "installed": 100},
      {"id": "waiting", "pr_opened": 10, "merged": 40}]}

Each change has an id and optional Unix timestamps: pr_opened, merged,
released and installed. A change is complete when all four are present.
Complete changes report pr_opened-to-merged, merged-to-released,
released-to-installed and total seconds. An incomplete change names the
first missing stage and is left out of the completed totals.

The output lists each change, the completed count, median and nearest-rank
p95 for each stage and for the total, and the stage with the largest
median. Timestamps that go backward are rejected.

Exit 2 for bad input, with a message on stderr and nothing on stdout.
"""

import json
import math
import sys

STAGES = ("pr_opened", "merged", "released", "installed")
SPANS = (
    ("pr_opened_to_merged", "pr_opened", "merged"),
    ("merged_to_released", "merged", "released"),
    ("released_to_installed", "released", "installed"),
)


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def timestamp(value, name):
    if not isinstance(value, (int, float)) or isinstance(value, bool) or value < 0:
        fail(f"{name} must be a nonnegative number")
    return value


def median(values):
    ordered = sorted(values)
    middle = len(ordered) // 2
    if len(ordered) % 2:
        return ordered[middle]
    return (ordered[middle - 1] + ordered[middle]) / 2


def p95(values):
    ordered = sorted(values)
    rank = max(1, math.ceil(0.95 * len(ordered)))
    return ordered[rank - 1]


def summarize(values):
    if not values:
        return {"median": None, "p95": None}
    return {"median": median(values), "p95": p95(values)}


def measure(data):
    if not isinstance(data, dict) or not isinstance(data.get("changes"), list):
        fail("changes must be a list")
    rows = []
    buckets = {name: [] for name, _, _ in SPANS}
    totals = []
    seen = set()
    for change in data["changes"]:
        if not isinstance(change, dict):
            fail("each change must be an object")
        identifier = change.get("id")
        if not isinstance(identifier, str) or not identifier.strip():
            fail("change id must be a nonblank string")
        if identifier in seen:
            fail("change id occurs twice")
        seen.add(identifier)
        times = {}
        previous = None
        missing = None
        for stage in STAGES:
            if stage not in change or change[stage] is None:
                if missing is None:
                    missing = stage
                continue
            if missing is not None:
                fail("a later stage cannot appear before an earlier one")
            value = timestamp(change[stage], stage)
            if previous is not None and value < previous:
                fail("timestamps go backward")
            times[stage] = value
            previous = value
        if missing is not None:
            rows.append({"id": identifier, "complete": False, "missing": missing})
            continue
        row = {"id": identifier, "complete": True}
        for name, start, end in SPANS:
            seconds = times[end] - times[start]
            row[name] = seconds
            buckets[name].append(seconds)
        row["total"] = times["installed"] - times["pr_opened"]
        totals.append(row["total"])
        rows.append(row)
    stages = {name: summarize(buckets[name]) for name, _, _ in SPANS}
    stages["total"] = summarize(totals)
    slowest = None
    best = None
    for name, _, _ in SPANS:
        value = stages[name]["median"]
        if value is None:
            continue
        if best is None or value > best:
            best = value
            slowest = name
    return {
        "changes": rows,
        "completed": len(totals),
        "stages": stages,
        "slowest": slowest,
    }


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(measure(data), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
