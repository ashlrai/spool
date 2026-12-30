#!/usr/bin/env python3
"""Quote a prorated change between cloud plans and seats.

    ... | python3 -B adapters/plan_change_quote.py

Read one JSON object from standard input:

    {"pricing": {"currency": "usd", "plans": [
       {"id": "pro", "checkout": true, "monthly_usd": 29, "annual_usd": 290},
       {"id": "team", "checkout": true, "monthly_usd": 39, "annual_usd": 390,
        "per_seat": true, "min_seats": 2}]},
     "current": {"plan": "pro", "interval": "month", "seats": 1},
     "requested": {"plan": "team", "interval": "month", "seats": 2},
     "period_start": 1000, "period_end": 2000, "now": 1500}

`pricing` is a pricing configuration with the same shape as site/pricing.json:
prices are read from each plan's `monthly_usd` / `annual_usd` (times `seats`
when `per_seat` is true) and the seat floor from `min_seats`. `interval` is
"month" or "year", `seats` a positive integer, and the times are nonnegative
seconds on the same clock with period_start <= now <= period_end.

When both intervals are equal the quote credits the unused share of the
current period, `(period_end - now) / (period_end - period_start)`, and
charges the same remaining share of the requested plan, so the immediate
amount is `charge - credit` (negative means money back). When the intervals
differ the change waits for period end and nothing is charged now. Decimal
arithmetic is used throughout; final amounts are rounded to cents with
ROUND_HALF_EVEN and printed as strings.

Output on standard out is one JSON object. A quotable change looks like:

    {"ok": true, "currency": "usd",
     "effective": "now" | "period_end", "effective_at": 1500,
     "immediate": {"amount": "24.50", "kind": "charge" | "credit" | "none",
                   "credit": "14.50", "charge": "39.00"},
     "next": {"plan": "team", "interval": "month", "seats": 2,
              "amount": "78.00", "at": 2000}}

A requested plan whose `checkout` flag is false, seats below `min_seats`, or
a price the config does not set is refused instead:

    {"ok": false, "error": "checkout_unsupported" | "seats_below_minimum" |
      "plan_unpriced", ...}

This is a quote only: nothing creates a checkout and nothing is charged.
Malformed input writes an error to standard error, exits 2, and prints
nothing on standard out.
"""

from decimal import Decimal, ROUND_HALF_EVEN
import json
import sys


CENT = Decimal("0.01")
INTERVALS = {"month": "monthly_usd", "year": "annual_usd"}


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def reject_constant(value):
    fail(f"{value} is not a JSON number")


def side(data, key):
    row = data.get(key)
    if not isinstance(row, dict):
        fail(f"{key} must be an object")
    plan_id = row.get("plan")
    if not isinstance(plan_id, str) or not plan_id.strip():
        fail(f"{key}.plan must be a nonempty string")
    if row.get("interval") not in INTERVALS:
        fail(f"{key}.interval must be month or year")
    seats = row.get("seats", 1)
    if type(seats) is not int or seats < 1:
        fail(f"{key}.seats must be a positive integer")
    return {"plan": plan_id, "interval": row["interval"], "seats": seats}


def moment(data, key):
    value = data.get(key)
    if type(value) not in (int, Decimal) or value < 0:
        fail(f"{key} must be a nonnegative number")
    return value


def plan_table(pricing):
    plans = pricing.get("plans")
    if not isinstance(plans, list):
        fail("pricing is missing plans")
    table = {}
    for plan in plans:
        if not isinstance(plan, dict) or not isinstance(plan.get("id"), str):
            fail("each plan needs a string id")
        if plan["id"] in table:
            fail(f"duplicate plan id {plan['id']}")
        table[plan["id"]] = plan
    return table


def price(plan, interval, seats):
    amount = plan.get(INTERVALS[interval])
    if amount is None:
        return None
    if type(amount) not in (int, Decimal):
        fail(f"price for {plan.get('id', '?')} must be a number")
    if amount < 0:
        fail(f"negative price for {plan.get('id', '?')}")
    return amount * seats if plan.get("per_seat") else amount


def cents(amount):
    return str(Decimal(amount).quantize(CENT, rounding=ROUND_HALF_EVEN))


def plain(value):
    return value if type(value) is int else float(value)


def quote(data):
    if not isinstance(data, dict):
        fail("expected an object with pricing, current, requested and times")
    pricing = data.get("pricing")
    if not isinstance(pricing, dict):
        fail("pricing must be an object")
    table = plan_table(pricing)
    current = side(data, "current")
    requested = side(data, "requested")
    start = moment(data, "period_start")
    end = moment(data, "period_end")
    now = moment(data, "now")
    if not start < end:
        fail("period_start must be before period_end")
    if not start <= now <= end:
        fail("now must be inside the period")
    for key, row in (("current", current), ("requested", requested)):
        if row["plan"] not in table:
            fail(f"unknown {key}.plan {row['plan']}")
    req_plan = table[requested["plan"]]
    if not req_plan.get("checkout"):
        return {"ok": False, "error": "checkout_unsupported", "plan": requested["plan"]}
    min_seats = req_plan.get("min_seats", 1)
    if type(min_seats) is int and requested["seats"] < min_seats:
        return {"ok": False, "error": "seats_below_minimum",
                "plan": requested["plan"], "seats": requested["seats"], "min_seats": min_seats}
    cur_price = price(table[current["plan"]], current["interval"], current["seats"])
    req_price = price(req_plan, requested["interval"], requested["seats"])
    if cur_price is None:
        return {"ok": False, "error": "plan_unpriced",
                "plan": current["plan"], "interval": current["interval"]}
    if req_price is None:
        return {"ok": False, "error": "plan_unpriced",
                "plan": requested["plan"], "interval": requested["interval"]}
    if current["interval"] != requested["interval"]:
        credit = charge = immediate = Decimal(0)
        effective, effective_at = "period_end", end
    else:
        share = Decimal(end - now) / Decimal(end - start)
        credit = cur_price * share
        charge = req_price * share
        immediate = charge - credit
        effective, effective_at = "now", now
    kind = "charge" if immediate > 0 else "credit" if immediate < 0 else "none"
    return {
        "ok": True,
        "currency": pricing.get("currency", "usd"),
        "effective": effective,
        "effective_at": plain(effective_at),
        "immediate": {
            "amount": cents(immediate),
            "kind": kind,
            "credit": cents(credit),
            "charge": cents(charge),
        },
        "next": {
            "plan": requested["plan"],
            "interval": requested["interval"],
            "seats": requested["seats"],
            "amount": cents(req_price),
            "at": plain(end),
        },
    }


def main():
    try:
        data = json.loads(sys.stdin.read(), parse_float=Decimal,
                          parse_int=int, parse_constant=reject_constant)
    except json.JSONDecodeError as err:
        fail(f"cannot read input: {err}")
    json.dump(quote(data), sys.stdout, indent=2)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
