#!/usr/bin/env python3
"""Flag sudden jumps in metered usage before the invoice is final.

Input is one UTF-8 JSON object with unique field names, such as

    {"window": 5, "multiplier": 3,
     "min_increase": {"compute_minute": 100, "agent_run": 10},
     "buckets": [{"user_id": "u1", "factory_id": "f1",
                  "meter": "compute_minute", "start": 0, "quantity": 12}]}

"buckets" lists usage readings. "window" is how many earlier buckets make up
a bucket's baseline. "multiplier" is how far above that baseline a bucket
has to lie, and "min_increase" the least absolute rise that counts, per
meter; a meter it does not name has 0.

IDs are nonblank strings. "start" is a nonnegative whole Unix second, and no
(user_id, factory_id, meter) may name the same "start" twice. "quantity" is
a nonnegative number, taken as it is written. "window" is a positive whole
number and "multiplier" a positive number.

Each user, factory and meter runs on its own, its buckets read in time
order. A bucket is flagged only when at least "window" buckets came before
it, its quantity lies above the median of the preceding "window" buckets
times "multiplier", and the rise over that median is at least the meter's
"min_increase". The bucket never counts toward its own baseline, while a
flagged bucket still counts toward the baselines that follow.

Stdout is one JSON object, ordered by user, factory, meter and start:

    {"anomalies": [{"user_id": "u1", "factory_id": "f1",
                    "meter": "compute_minute", "start": 3600,
                    "quantity": 400, "baseline": 12, "increase": 388,
                    "reason": "spike"}]}

Nothing is charged and no external state changes. Malformed input writes an
error to stderr, leaves stdout empty and exits 2.
"""

from collections import defaultdict
from decimal import Decimal
import json
from statistics import median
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


def number(row, name, floor=0):
    value = row.get(name)
    if isinstance(value, bool) or not isinstance(value, (int, Decimal)):
        raise ValueError(f"{name} must be a number")
    value = Decimal(value)
    if value < floor:
        raise ValueError(f"{name} must be at least {floor}")
    return value


def report(data):
    if not isinstance(data, dict):
        raise ValueError("input must be an object")
    window = data.get("window")
    if type(window) is not int or window < 1:
        raise ValueError("window must be a positive whole number")
    multiplier = number(data, "multiplier")
    if multiplier == 0:
        raise ValueError("multiplier must be above 0")
    minimums = data.get("min_increase")
    if not isinstance(minimums, dict):
        raise ValueError("min_increase must be an object")
    floors = {meter: number(minimums, meter) for meter in minimums}
    groups = defaultdict(list)
    for row in rows(data, "buckets"):
        key = text(row, "user_id"), text(row, "factory_id"), text(row, "meter")
        start = row.get("start")
        if type(start) is not int or start < 0:
            raise ValueError("start must be a nonnegative whole second")
        groups[key].append((start, number(row, "quantity")))
    anomalies = []
    for (user, factory, meter), series in groups.items():
        series.sort()
        if len({start for start, _ in series}) != len(series):
            raise ValueError("a bucket start is there twice")
        for i in range(window, len(series)):
            baseline = median(quantity for _, quantity in series[i - window:i])
            start, quantity = series[i]
            increase = quantity - baseline
            if quantity > baseline * multiplier and increase >= floors.get(meter, 0):
                anomalies.append({
                    "user_id": user, "factory_id": factory, "meter": meter,
                    "start": start, "quantity": quantity, "baseline": baseline,
                    "increase": increase, "reason": "spike",
                })
    order = lambda row: (row["user_id"], row["factory_id"], row["meter"], row["start"])
    return {"anomalies": sorted(anomalies, key=order)}


def plain(value):
    return int(value) if value == value.to_integral_value() else float(value)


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
            parse_float=Decimal,
        )
        result = report(data)
    except (json.JSONDecodeError, UnicodeDecodeError, RecursionError):
        print("input is not valid JSON", file=sys.stderr)
        return 2
    except (ValueError, ArithmeticError) as error:
        print(error, file=sys.stderr)
        return 2
    json.dump(result, sys.stdout, default=plain)
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
