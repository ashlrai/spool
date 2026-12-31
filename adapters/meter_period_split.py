#!/usr/bin/env python3
"""Split running execution intervals across billing periods.

Input is one UTF-8 JSON object with unique field names, such as

    {"periods": [{"user_id": "u1", "id": "p1", "start": 0, "end": 3600},
                 {"user_id": "u1", "id": "p2", "start": 3600, "end": 7200}],
     "intervals": [{"id": "i1", "user_id": "u1", "factory_id": "f1",
                    "meter": "compute_minute", "start": 3000, "end": 4000}],
     "recorded": ["segment:..."]}

"periods" and "intervals" are required lists of objects; "recorded" is an
optional list of segment ids already written, and defaults to empty.

IDs are nonblank strings. Times are half-open [start, end) in whole
nonnegative Unix seconds. A period must have start < end; an interval may be
empty. One user's periods cannot overlap, and a user cannot have two periods
with the same id. Periods of different users are independent. Two intervals
with the same user_id and id must agree and count once.

Each interval is cut at the boundaries of its own user's periods. A covered
piece becomes a segment; segments are never empty and together keep the
interval's exact elapsed seconds. A piece no period of the user covers is
unallocated and reported, never silently billed.

A segment's id is "segment:" plus the SHA-256 of the JSON of
[user_id, interval_id, period_id], so the same split names the same segments.
A segment whose id is in "recorded" is not emitted again.

Stdout is one JSON object:

    {"segments": [{"id": "segment:...", "user_id": "u1", "interval_id": "i1",
                   "factory_id": "f1", "meter": "compute_minute",
                   "period": "p1", "start": 3000, "end": 3600, "seconds": 600}],
     "totals": [{"user_id": "u1", "period": "p1", "meter": "compute_minute",
                 "seconds": 600}],
     "unallocated": [{"user_id": "u1", "interval_id": "i1",
                      "factory_id": "f1", "meter": "compute_minute",
                      "start": 3600, "end": 4000, "seconds": 400}]}

"totals" sums the emitted segments by user, period and meter, so what was
recorded before is not billed again. Lists are ordered by user, then interval
or period, then start or meter.

Malformed input writes an error to stderr, leaves stdout empty and exits 2.
Nothing is sent and no external state changes.
"""

from collections import defaultdict
import hashlib
import json
import sys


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
    """Each user's periods by start, with no overlap or repeated id."""
    by_user = defaultdict(list)
    for item in items:
        by_user[text(item, "user_id")].append((*interval(item), text(item, "id")))
    for user, periods in by_user.items():
        periods.sort()
        names = [name for _, _, name in periods]
        if len(set(names)) != len(names):
            raise ValueError("duplicate period id")
        for previous, current in zip(periods, periods[1:]):
            if previous[1] > current[0]:
                raise ValueError("billing periods overlap")
    return by_user


def intervals(items):
    seen = {}
    for item in items:
        key = text(item, "user_id"), text(item, "id")
        if key in seen:
            if item != seen[key]:
                raise ValueError("conflicting intervals for the same user_id and id")
            continue
        seen[key] = item
        start, end = interval(item, allow_empty=True)
        yield {
            "id": key[1], "user_id": key[0],
            "factory_id": text(item, "factory_id"), "meter": text(item, "meter"),
            "start": start, "end": end,
        }


def segment_id(user, interval_id, period_id):
    payload = json.dumps([user, interval_id, period_id], separators=(",", ":")).encode()
    return "segment:" + hashlib.sha256(payload).hexdigest()


def cut(row, periods):
    """Pieces of the interval as (period id or None, start, end), never empty."""
    pieces = []
    cursor, end = row["start"], row["end"]
    for left, right, name in periods:
        if right <= cursor:
            continue
        if left >= end:
            break
        if left > cursor:
            pieces.append((None, cursor, left))
        start, stop = max(cursor, left), min(end, right)
        if start < stop:
            pieces.append((name, start, stop))
            cursor = stop
    if cursor < end:
        pieces.append((None, cursor, end))
    return pieces


def split(data):
    if not isinstance(data, dict):
        raise ValueError("input must be an object")
    periods = billing_periods(rows(data, "periods"))
    recorded = data.get("recorded", [])
    if not isinstance(recorded, list) or not all(isinstance(name, str) for name in recorded):
        raise ValueError("recorded must be a list of strings")
    seen = set(recorded)
    segments, unallocated = [], []
    totals = defaultdict(int)
    for row in intervals(rows(data, "intervals")):
        for name, start, end in cut(row, periods.get(row["user_id"], ())):
            base = {"user_id": row["user_id"], "interval_id": row["id"],
                    "factory_id": row["factory_id"], "meter": row["meter"],
                    "start": start, "end": end, "seconds": end - start}
            if name is None:
                unallocated.append(base)
                continue
            ident = segment_id(row["user_id"], row["id"], name)
            if ident in seen:
                continue
            seen.add(ident)
            segments.append(dict(id=ident, period=name, **base))
            totals[row["user_id"], name, row["meter"]] += end - start
    order = lambda row: (row["user_id"], row["interval_id"], row["start"])
    return {
        "segments": sorted(segments, key=order),
        "totals": [{"user_id": user, "period": name, "meter": meter, "seconds": seconds}
                   for (user, name, meter), seconds in sorted(totals.items())],
        "unallocated": sorted(unallocated, key=order),
    }


def unique_fields(pairs):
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
        result = split(data)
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
