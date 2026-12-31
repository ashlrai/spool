#!/usr/bin/env python3
"""Plan how a billing period ends: send the last usage, then open the next one.

Read one JSON object from standard input, for example

    {"now": 2000, "customer_id": "usr_1", "plan_id": "pro", "seats": 1, "credit_cents": 500,
     "period": {"id": "2026-12", "start": 1000, "end": 2000},
     "next_period": {"id": "2027-01", "start": 2000, "end": 3000},
     "meters": {"agent_run": {"total": 205, "flushed": 200, "final_sequence": 9}},
     "acknowledged": [], "closed_periods": ["2026-11"],
     "pricing": {"plans": [{"id": "pro", "per_seat": false, "min_seats": 1,
       "included": {"hosted_factory_hours": 730, "agent_runs": 200, "compute_minutes": 4000}}]}}

"pricing" is all of site/pricing.json. Its other fields are ignored. "total" is
what a meter counted in this period and "flushed" what Stripe has of it.
"acknowledged" names the meters whose last flush of this period has arrived.
Times are seconds on one clock.

Print what to do, with one of these as "status":

    running  the period has not ended. There is nothing to do
    waiting  send each of "flushes", and ask again once Stripe has them
    renewed  Stripe has all usage. Close this period and open "next_period"
    closed   that was done before, so nothing is done again

    {"status": "waiting", "unacknowledged": ["agent_run"], "next_period": null,
     "flushes": [{"customer_id": "usr_1", "meter": "agent_run", "period": "2026-12",
                  "sequence": 9, "quantity": 5}]}

A flush is safe to send again, because its customer, meter, period and sequence
are the same. "next_period" has what the plan includes, once a seat where it
goes by seats, and the prepaid credit as it is. Included usage that is left ends
with its period. Nothing is sent. Bad input gives an error, no output and exit
code 2.
"""

from decimal import Decimal
import json
import sys

# Each meter with the name of its amount in a plan.
METERS = {"hosted_factory_hour": "hosted_factory_hours", "agent_run": "agent_runs", "compute_minute": "compute_minutes"}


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


def period(data, name):
    row = field(data, name, dict, "the input")
    out = {"id": field(row, "id", str, name), "start": amount(row, "start", name), "end": amount(row, "end", name)}
    if out["start"] >= out["end"]:
        raise ValueError(f"{name} ends before it starts")
    return out


def names(data, name):
    found = field(data, name, list, "the input")
    if not all(isinstance(one, str) and one for one in found):
        raise ValueError(f"{name} of the input is not valid")
    return found


def included(data):
    """What the plan gives for one period."""
    wanted, seats = field(data, "plan_id", str, "the input"), amount(data, "seats", "the input", whole=True)
    if not seats:
        raise ValueError("seats of the input is at least 1")
    for plan in field(field(data, "pricing", dict, "the input"), "plans", list, "pricing"):
        if field(plan, "id", str, "a plan") == wanted:
            times = max(seats, amount(plan, "min_seats", wanted, whole=True)) if field(plan, "per_seat", bool, wanted) else 1
            gives = field(plan, "included", dict, wanted)
            each = {meter: amount(gives, name, wanted, none=True) for meter, name in METERS.items()}
            return {meter: None if units is None else units * times for meter, units in each.items()}
    raise ValueError("the prices have no such plan")


def rollover(data):
    now, customer = amount(data, "now", "the input"), field(data, "customer_id", str, "the input")
    this, following = period(data, "period"), period(data, "next_period")
    if following["start"] != this["end"] or following["id"] == this["id"]:
        raise ValueError("next_period does not follow period")
    gives, credit = included(data), amount(data, "credit_cents", "the input", whole=True)
    arrived, closed = names(data, "acknowledged"), names(data, "closed_periods")
    meters, flushes = field(data, "meters", dict, "the input"), []
    if not set(arrived) <= set(meters) <= set(METERS):
        raise ValueError("a meter is not known")
    for meter in sorted(meters):
        row = field(meters, meter, dict, "meters")
        total, sent, last = amount(row, "total", meter), amount(row, "flushed", meter), amount(row, "final_sequence", meter, whole=True)
        if sent > total:
            raise ValueError(f"more of {meter} was sent than was used")
        if total > sent and meter not in arrived:
            flushes.append({"customer_id": customer, "meter": meter, "period": this["id"], "sequence": last, "quantity": total - sent})
    status = "running" if now < this["end"] else "closed" if this["id"] in closed else "waiting" if flushes else "renewed"
    if status != "waiting":
        flushes = []
    return {"status": status, "flushes": flushes, "unacknowledged": [row["meter"] for row in flushes],
            "next_period": {**following, "included": gives, "credit_cents": credit} if status == "renewed" else None}


def plain(value):
    return int(value) if value == value.to_integral_value() else float(value)


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant, parse_float=Decimal)
        output = json.dumps(rollover(data), default=plain)
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
