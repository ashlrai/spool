#!/usr/bin/env python3
"""Say what a subscription still includes this month, also when it is paid by the year.

Read one JSON object from standard input, for example

    {"now": 1772100000,
     "subscription": {"plan_id": "pro", "interval": "year", "seats": 1,
                      "start": 1769817600, "end": 1801353600},
     "usage": [{"meter": "agent_run", "at": 1772000000, "quantity": 210}],
     "pricing": {"plans": [{"id": "pro", "per_seat": false, "min_seats": 1,
       "included": {"hosted_factory_hours": 730, "agent_runs": 200, "compute_minutes": 4000}}]}}

"pricing" is all of site/pricing.json. Its other fields are ignored. Times are
Unix seconds. A month begins on the day of the month, and at the time of day in
UTC, at which the subscription started. In a month without that day it is the
last day, and the month after goes back to the first one: January 31, February
28, March 31. The last window ends with the subscription.

Every month includes the same, whether the plan is paid by the month or by the
year, once a seat where it goes by seats. Only usage of this window counts.

Print

    {"status": "active", "window": {"start": 1769817600, "end": 1772236800},
     "meters": {"agent_run": {"included": 200, "used": 210, "remaining": 0, "overage": 10}}}

with each of the three meters. Before the start and from the end on it is
"inactive", with no window and no meters. A plan with no limit has null for
"included" and "remaining". Bad input gives an error, no output and exit code 2.
"""

from calendar import monthrange
from datetime import datetime, timezone
from decimal import Decimal
import json
import sys

# Each meter with the name of its amount in a plan.
METERS = {"hosted_factory_hour": "hosted_factory_hours", "agent_run": "agent_runs", "compute_minute": "compute_minutes"}
# The year 9000. Beyond it the calendar of Python ends soon.
LATEST = 221_845_392_000


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("a field is there twice")
    return row


def constant(name):
    raise ValueError(f"{name} is not a number")


def field(row, name, kind, what):
    """This field of a record, if it is of this kind."""
    if not isinstance(row, dict) or name not in row:
        raise ValueError(f"{what} needs {name}")
    value = row[name]
    if not isinstance(value, kind) or (isinstance(value, bool) and kind is not bool) or value == "":
        raise ValueError(f"{name} of {what} is not valid")
    return value


def amount(row, name, what, whole=False, none=False):
    """A number from 0, exact. With `none`, null means that there is no limit."""
    value = field(row, name, (int, Decimal, type(None)) if none else int if whole else (int, Decimal), what)
    # What no month and no price comes near would only take long to count with.
    if value is not None and not 0 <= value <= 10**12:
        raise ValueError(f"{name} of {what} is not valid")
    return value


def time(row, name, what):
    value = amount(row, name, what, whole=True)
    if value > LATEST:
        raise ValueError(f"{name} of {what} is not a time")
    return value


def month(start, count):
    """The time so many months after the start."""
    first = datetime.fromtimestamp(start, timezone.utc)
    year, at = divmod(first.year * 12 + first.month - 1 + count, 12)
    day = min(first.day, monthrange(year, at + 1)[1])
    return int(first.replace(year=year, month=at + 1, day=day).timestamp())


def windows(data):
    now, pricing = time(data, "now", "the input"), field(data, "pricing", dict, "the input")
    row = field(data, "subscription", dict, "the input")
    wanted, seats = field(row, "plan_id", str, "the subscription"), amount(row, "seats", "the subscription", whole=True)
    start, end = time(row, "start", "the subscription"), time(row, "end", "the subscription")
    if field(row, "interval", str, "the subscription") not in ("month", "year") or not seats or start >= end:
        raise ValueError("the subscription is not valid")
    plan = next((plan for plan in field(pricing, "plans", list, "pricing") if field(plan, "id", str, "a plan") == wanted), None)
    if plan is None:
        raise ValueError("the prices have no such plan")
    times = max(seats, amount(plan, "min_seats", wanted, whole=True)) if field(plan, "per_seat", bool, wanted) else 1
    gives, usage = field(plan, "included", dict, wanted), []
    for record in field(data, "usage", list, "the input"):
        meter = field(record, "meter", str, "a usage record")
        if meter not in METERS:
            raise ValueError("a meter is not known")
        usage.append((meter, time(record, "at", "a usage record"), amount(record, "quantity", "a usage record")))
    each = {meter: amount(gives, name, wanted, none=True) for meter, name in METERS.items()}
    if not start <= now < end:
        return {"status": "inactive", "window": None, "meters": {}}

    first, today = (datetime.fromtimestamp(at, timezone.utc) for at in (start, now))
    count = (today.year - first.year) * 12 + today.month - first.month
    count -= month(start, count) > now
    window = {"start": month(start, count), "end": min(month(start, count + 1), end)}
    meters = {}
    for meter, units in each.items():
        included = None if units is None else units * times
        used = sum(quantity for name, at, quantity in usage if name == meter and window["start"] <= at < window["end"])
        meters[meter] = {"included": included, "used": used, "remaining": None if included is None else max(0, included - used),
                         "overage": 0 if included is None else max(0, used - included)}
    return {"status": "active", "window": window, "meters": meters}


def plain(value):
    return int(value) if value == value.to_integral_value() else float(value)


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant, parse_float=Decimal)
        output = json.dumps(windows(data), default=plain)
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
