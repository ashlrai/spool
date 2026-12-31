#!/usr/bin/env python3
"""Measure how long each paid cloud factory had a writer.

Read one UTF-8 JSON object from standard input, for example

    {"start": 0, "end": 120,
     "factories": [{"user_id": "u1", "factory_id": "f1",
                    "entitled": [{"start": 10, "end": 110}]}],
     "writers": [{"user_id": "u1", "factory_id": "f1", "host": "laptop",
                  "start": 0, "end": 50},
                 {"user_id": "u1", "factory_id": "f1", "host": "standby",
                  "start": 40, "end": 70}]}

Times are nonnegative seconds on one clock. Each interval includes its
start and excludes its later end. IDs and hosts are nonblank strings.
Each (user_id, factory_id) appears once in factories. Writers must refer
to a listed pair. The arrays may be empty or in any order.

Write one JSON object to standard output, sorted by user_id and factory_id.
Only entitled time in the report window counts. Each second counts once,
even if several entitlements or writers cover it. availability_percent is
null without entitled time. Outages and simultaneous writers are listed
in time order. A change of hosts starts a new overlap.

    {"factories": [{"user_id": "u1", "factory_id": "f1",
                    "entitled_seconds": 100, "available_seconds": 60,
                    "unavailable_seconds": 40, "availability_percent": 60,
                    "outages": [{"start": 70, "end": 110, "duration_seconds": 40,
                                 "over_30_seconds": true}],
                    "writer_overlaps": [{"start": 40, "end": 50,
                                         "hosts": ["laptop", "standby"]}]}]}

Malformed input writes an error to stderr, leaves stdout empty and exits 2.
"""

from collections import Counter
from decimal import Decimal, localcontext
import json
import math
from operator import itemgetter
import sys


def unique_fields(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def finite_number(text):
    value = Decimal(text)
    # Bound exponents before using the number of decimal places as precision.
    if not math.isfinite(value) or (value and not float(value)):
        raise ValueError("JSON number out of range")
    return value or 0


def rows(obj, field):
    items = obj.get(field)
    if not isinstance(items, list) or not all(isinstance(row, dict) for row in items):
        raise ValueError(f"{field} must be an array of objects")
    return items


def name(row, field):
    value = row.get(field)
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    return value


def factory_key(row):
    return name(row, "user_id"), name(row, "factory_id")


def interval(row):
    start, end = row.get("start"), row.get("end")
    if any(type(t) not in (int, Decimal) or t < 0 for t in (start, end)) or start >= end:
        raise ValueError("expected nonnegative seconds with start before end")
    return start, end


def add_interval(events, row, window, host=None):
    start, end = interval(row)
    start, end = max(start, window[0]), min(end, window[1])
    if start < end:
        events.append((start, host, 1))
        events.append((end, host, -1))


def record(spans, start, end, hosts=None):
    # Renewals can leave the same outage or set of writers uninterrupted.
    if spans and spans[-1]["end"] == start and spans[-1].get("hosts") == hosts:
        start = spans.pop()["start"]
    if hosts is None:
        duration = end - start
        spans.append(dict(start=start, end=end, duration_seconds=duration,
                          over_30_seconds=duration > 30))
    else:
        spans.append(dict(start=start, end=end, hosts=hosts))


def measure(events):
    available = unavailable = 0
    outages, overlaps = [], []
    entitled = 0
    writers = Counter()
    previous = 0
    for at, host, delta in sorted(events, key=itemgetter(0)):
        # All changes at the same instant take effect before the next span.
        if entitled and previous < at:
            if writers:
                available += at - previous
                if len(writers) > 1:
                    record(overlaps, previous, at, sorted(writers))
            else:
                unavailable += at - previous
                record(outages, previous, at)
        if host is None:
            entitled += delta
        else:
            writers[host] += delta
            if not writers[host]:
                del writers[host]
        previous = at
    total = available + unavailable
    return dict(entitled_seconds=total, available_seconds=available,
                unavailable_seconds=unavailable,
                availability_percent=100 * available / total if total else None,
                outages=outages, writer_overlaps=overlaps)


def report(data):
    if not isinstance(data, dict):
        raise ValueError("expected a report object")
    window = interval(data)
    events = {}
    for factory in rows(data, "factories"):
        key = factory_key(factory)
        if key in events:
            raise ValueError("duplicate factory for user")
        events[key] = []
        for span in rows(factory, "entitled"):
            add_interval(events[key], span, window)
    for writer in rows(data, "writers"):
        key = factory_key(writer)
        if key not in events:
            raise ValueError("unknown factory for writer")
        add_interval(events[key], writer, window, name(writer, "host"))

    factories = []
    whole_digits = Decimal(window[1]).adjusted() + 1
    for (user, factory), history in sorted(events.items()):
        # Keep this factory's fractional seconds even for a gap as long as the window.
        places = max((-at.as_tuple().exponent for at, _, _ in history
                      if isinstance(at, Decimal)), default=0)
        with localcontext() as context:
            context.prec = max(context.prec, whole_digits + max(0, places))
            totals = measure(history)
        factories.append(dict(user_id=user, factory_id=factory, **totals))
    return {"factories": factories}


def encode(value):
    # A float can erase nanoseconds from the end of an outage.
    if isinstance(value, Decimal):
        return str(value)
    if isinstance(value, list):
        return "[" + ",".join(map(encode, value)) + "]"
    if isinstance(value, dict):
        fields = (json.dumps(key) + ":" + encode(item) for key, item in value.items())
        return "{" + ",".join(fields) + "}"
    return json.dumps(value, allow_nan=False)


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          object_pairs_hook=unique_fields, parse_float=finite_number,
                          parse_constant=finite_number)
        output = encode(report(data))
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"invalid input: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
