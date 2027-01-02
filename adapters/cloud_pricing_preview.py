#!/usr/bin/env python3
"""Estimate the proposed V2 Spool Cloud offer, offline.

This is not the live catalog (site/pricing.json V1), Checkout, an entitlement,
or a bill. The proposed offer needs capacity and billing qualification.
Call with one JSON object on stdin. All inputs are projected whole units.

{"month_days":31,"enabled_days":31,"worker_minutes":1000,
 "byo_minutes":8000,"seats":1,"extra_budget_cents":0}

The extra budget excludes the subscription. PAYG has no subscription and
the whole cost counts toward that budget. Zero budget never implies
permission to start work or charge anything. Taxes and fees are excluded.
No model quota is sold. Only projected standard Spool worker minutes are
included; customer-paid compute and subscription units are not rebilled.
Platform-caused duplicate and failed worker time is not a customer unit.
A customer job's test failure does not make correctly delivered worker
time free. An enabled day means a UTC calendar day under hosted control,
not necessarily 24 hours of worker time. This is a month estimate, not
a proration or metering algorithm. No calls or account reads are made.
"""

import json
import sys

# Private-beta offer preview version 2, not used by live pricing or billing.
# A mill is one thousandth of one USD. Round the total once, half up.
OFFER = {
    "version": 2,
    "status": "preview",
    "currency": "USD",
    "active": False,
    "qualification": "capacity_and_billing_pending",
    "plans": {
        "local": {"monthly_mills": 0, "included_worker_minutes": 0},
        "payg": {"monthly_mills": 0, "enabled_day_mills": 500, "worker_minute_mills": 25},
        "pro": {"monthly_mills": 29000, "included_worker_minutes": 1000,
                "extra_worker_minute_mills": 20},
        "team": {"monthly_mills_per_seat": 39000, "min_seats": 2,
                 "included_worker_minutes_per_seat": 2000, "extra_worker_minute_mills": 20},
    },
    "enterprise": "contact",
    "taxes_and_fees_included": False,
    "model_quota_included": False,
    "byo_compute_billed": False,
}

MAX_PROJECTED_UNITS = 10**9


def integer(data, key, default=None):
    value = data.get(key, default)
    if type(value) is not int or not 0 <= value <= MAX_PROJECTED_UNITS:
        raise ValueError(f"{key} must be a whole number from 0 through {MAX_PROJECTED_UNITS}")
    return value


def cents(mills):
    return (mills + 5) // 10


def quote(data):
    """Return the inactive offer and estimates from a synthetic request."""
    if not isinstance(data, dict):
        raise ValueError("expected an object")
    expected = {"month_days", "enabled_days", "worker_minutes", "byo_minutes",
                "seats", "extra_budget_cents"}
    if data.keys() - expected:
        raise ValueError("unknown input field")
    month = integer(data, "month_days")
    days = integer(data, "enabled_days")
    minutes = integer(data, "worker_minutes")
    own = integer(data, "byo_minutes", 0)
    seats = integer(data, "seats")
    budget = integer(data, "extra_budget_cents", 0)
    if month not in (28, 29, 30, 31) or days > month or seats == 0 or (minutes and not days):
        raise ValueError("invalid month, enabled days, worker minutes, or seats")

    local, payg, pro, team = (OFFER["plans"][p] for p in ("local", "payg", "pro", "team"))
    team_seats = max(seats, team["min_seats"])
    team_minutes = team_seats * team["included_worker_minutes_per_seat"]
    plans = (
        ("local", "hosted_usage" if days or minutes else None, 0, local["monthly_mills"],
         local["included_worker_minutes"], 0),
        ("payg", "seats" if seats != 1 else None, 1, payg["monthly_mills"], 0,
         days * payg["enabled_day_mills"] + minutes * payg["worker_minute_mills"]),
        ("pro", "seats" if seats != 1 else None, 1, pro["monthly_mills"],
         pro["included_worker_minutes"],
         max(0, minutes - pro["included_worker_minutes"]) * pro["extra_worker_minute_mills"]),
        ("team", None, team_seats, team_seats * team["monthly_mills_per_seat"], team_minutes,
         max(0, minutes - team_minutes) * team["extra_worker_minute_mills"]),
    )
    estimates = []
    for plan, reason, billed_seats, base, included, extra in plans:
        row = {"plan": plan, "fits": reason is None}
        if reason:
            row["reason"] = reason
        else:
            row.update(billed_seats=billed_seats, plan_cents=cents(base),
                       included_worker_minutes=included, extra_cents=cents(extra),
                       total_cents=cents(base + extra), within_extra_budget=extra <= budget * 10)
        estimates.append(row)
    return {"offer": OFFER, "estimate": True, "authorization": False,
            "month_days": month, "enabled_days": days, "worker_minutes": minutes,
            "byo_minutes": own, "byo_charge_cents": 0, "requested_seats": seats,
            "extra_budget_cents": budget, "estimates": estimates}


def unique(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("a field is there twice")
    return result


def main():
    try:
        request = json.loads(sys.stdin.read(), object_pairs_hook=unique)
        result = quote(request)
    except (ValueError, RecursionError) as error:
        print(f"Cannot estimate: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
