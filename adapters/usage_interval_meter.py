#!/usr/bin/env python3
"""Turn execution records on stdin into usage per user and billing period.

Input is one UTF-8 JSON object with unique field names, such as

    {"periods": [{"id": "p1", "start": 0, "end": 3600}],
     "records": [{"event_id": "e1", "user_id": "u1", "kind": "worker",
                  "source": "spool", "start": 0, "end": 90}]}

IDs are nonblank strings. Intervals are half-open [start, end) in whole
nonnegative Unix seconds. Periods have unique IDs and cannot overlap.
Time outside the supplied periods is ignored. Repeated records with the
same user_id and event_id must agree and count once.

Each kind identifies what the source means.

* worker measures spool compute. customer_owned, local_model and
  included_subscription workers add no minutes.
* factory measures hosted_coordinator and hosted_standby uptime.
  idle_stopped and local add no hours.
* attempt names the dispatcher, hosted or local, independent of the
  worker. Only hosted starts count. An attempt may end at its start.
* model_tokens from any source are ignored.

Stdout contains one JSON object, ordered by user_id then period start.
Each period touched by a worker, factory or attempt start has all three
meters as decimal strings. Seconds are summed before division, which
uses Decimal's default precision of 28 significant digits.

    {"totals": [{"user_id": "u1", "period": "p1",
                 "meters": {"hosted_factory_hour": "0", "agent_run": "0",
                            "compute_minute": "1.5"}}]}

Malformed input writes an error to stderr, leaves stdout empty and exits 2.
"""

from bisect import bisect_right
from collections import defaultdict
from dataclasses import dataclass
from decimal import Decimal
import json
import sys


SOURCES = {
    "worker": {"spool", "customer_owned", "local_model", "included_subscription"},
    "factory": {"hosted_coordinator", "hosted_standby", "idle_stopped", "local"},
    "attempt": {"hosted", "local"},
}


@dataclass
class Usage:
    factory_seconds: int = 0
    runs: int = 0
    worker_seconds: int = 0

    def meters(self):
        return {
            "hosted_factory_hour": format(Decimal(self.factory_seconds) / 3600, "f"),
            "agent_run": str(self.runs),
            "compute_minute": format(Decimal(self.worker_seconds) / 60, "f"),
        }


def rows(data, name):
    items = data.get(name)
    if not isinstance(items, list) or not all(isinstance(row, dict) for row in items):
        raise ValueError(f"{name} must be a list of objects")
    return items


def text(row, name):
    value = row.get(name)
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{name} must be a nonblank string")
    return value


def interval(row, allow_empty=False):
    start, end = row.get("start"), row.get("end")
    if type(start) is not int or type(end) is not int or start < 0 or end < 0:
        raise ValueError("start and end must be nonnegative whole seconds")
    if end < start or (end == start and not allow_empty):
        raise ValueError("invalid start and end order")
    return start, end


def billing_periods(items):
    periods = []
    seen = set()
    for item in items:
        name = text(item, "id")
        if name in seen:
            raise ValueError("duplicate period id")
        seen.add(name)
        periods.append((*interval(item), name))
    periods.sort()
    for previous, current in zip(periods, periods[1:]):
        if previous[1] > current[0]:
            raise ValueError("billing periods overlap")
    return periods


def unique_records(items):
    seen = {}
    for item in items:
        event_id = text(item, "event_id")
        user = text(item, "user_id")
        kind = text(item, "kind")
        source = text(item, "source")
        if kind != "model_tokens" and source not in SOURCES.get(kind, ()):
            raise ValueError("unknown kind or source")
        start, end = interval(item, allow_empty=kind == "attempt")
        key = user, event_id
        if key in seen:
            if item != seen[key]:
                raise ValueError("conflicting records for the same user_id and event_id")
            continue
        seen[key] = item
        if kind != "model_tokens":
            yield user, kind, source, start, end


def meter(data):
    if not isinstance(data, dict):
        raise ValueError("input must be an object")
    periods = billing_periods(rows(data, "periods"))
    ends = [end for _, end, _ in periods]
    totals = defaultdict(Usage)
    for user, kind, source, start, end in unique_records(rows(data, "records")):
        # A period ending at the start of a record cannot contain it.
        first = bisect_right(ends, start)
        if kind == "attempt":
            if first < len(periods) and periods[first][0] <= start:
                totals[user, first].runs += int(source == "hosted")
            continue
        for i in range(first, len(periods)):
            left, right, _ = periods[i]
            if left >= end:
                break
            seconds = min(end, right) - max(start, left)
            usage = totals[user, i]
            if kind == "worker" and source == "spool":
                usage.worker_seconds += seconds
            elif kind == "factory" and source in ("hosted_coordinator", "hosted_standby"):
                usage.factory_seconds += seconds
    return {
        "totals": [
            {"user_id": user, "period": periods[i][2], "meters": usage.meters()}
            for (user, i), usage in sorted(totals.items())
        ]
    }


def unique_fields(pairs):
    # Taking the last source could turn an owned worker into a paid one.
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def invalid_number(value):
    raise ValueError("invalid JSON number")


def main():
    try:
        data = json.loads(
            sys.stdin.buffer.read().decode("utf-8"),
            object_pairs_hook=unique_fields,
            parse_constant=invalid_number,
        )
        result = meter(data)
    except (json.JSONDecodeError, UnicodeDecodeError, RecursionError):
        print("input is not valid JSON", file=sys.stderr)
        return 2
    except ValueError as error:
        print(error, file=sys.stderr)
        return 2
    json.dump(result, sys.stdout)
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
