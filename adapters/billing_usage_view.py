#!/usr/bin/env python3
"""Turn one billing period into the JSON of GET /api/billing/usage.

Reads one JSON object from stdin and writes one JSON object to stdout.
The account page shows these numbers. It does not compute the bill.

Input:
  plan, seats, period_start, period_end, now, plan_fee,
  meters: used amounts of hosted_factory_hour, agent_run, compute_minute,
  included: included amounts of those meters,
  overage_rates: price of one extra unit of each meter,
  credit: prepaid credit left at the start of this reading,
  spend_cap: hard cap in dollars for overage owed,
  alert_percents: thresholds such as 50, 80 and 100.

Included units are spent first. Extra units times the rate are the overage
cost. Credit draws down before any overage is owed, and never below zero.
projection is the plan fee plus overage so far, scaled by the share of the
period that has elapsed. At the period start it equals the plan fee.
alerts lists each included meter and the spend cap whose reached percent is
in alert_percents. cap_reached is true when overage owed is at least the cap.

Malformed input writes one line to stderr, nothing to stdout, and exits 2.
"""

import json
import sys

METERS = ("hosted_factory_hour", "agent_run", "compute_minute")


class Bad(ValueError):
    pass


def number(value, name, integer=False):
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise Bad(f"{name} must be a number")
    if integer and not isinstance(value, int):
        raise Bad(f"{name} must be a whole number")
    if value < 0:
        raise Bad(f"{name} must not be negative")
    return value


def amounts(raw, name):
    if not isinstance(raw, dict):
        raise Bad(f"{name} must be an object")
    out = {}
    for meter in METERS:
        if meter not in raw:
            raise Bad(f"{name} is missing {meter}")
        out[meter] = number(raw[meter], f"{name}.{meter}")
    return out


def reached(used, whole, percents):
    if whole <= 0:
        return []
    pct = used * 100 / whole
    return [p for p in percents if pct >= p]


def view(raw):
    if not isinstance(raw, dict):
        raise Bad("input must be a JSON object")
    plan = raw.get("plan")
    if not isinstance(plan, str) or not plan:
        raise Bad("plan must be a non-empty string")
    seats = number(raw.get("seats"), "seats", integer=True)
    if seats < 1:
        raise Bad("seats must be at least 1")
    start = number(raw.get("period_start"), "period_start")
    end = number(raw.get("period_end"), "period_end")
    now = number(raw.get("now"), "now")
    if end <= start:
        raise Bad("period_end must be after period_start")
    if now < start or now > end:
        raise Bad("now must be inside the period")
    fee = number(raw.get("plan_fee"), "plan_fee")
    used = amounts(raw.get("meters"), "meters")
    included = amounts(raw.get("included"), "included")
    rates = amounts(raw.get("overage_rates"), "overage_rates")
    credit = number(raw.get("credit"), "credit")
    cap = number(raw.get("spend_cap"), "spend_cap")
    percents = raw.get("alert_percents")
    if not isinstance(percents, list) or not percents:
        raise Bad("alert_percents must be a non-empty list")
    alert_percents = []
    for i, item in enumerate(percents):
        alert_percents.append(number(item, f"alert_percents[{i}]"))
    meters = {}
    overage = 0.0
    alerts = []
    for meter in METERS:
        extra = max(0.0, used[meter] - included[meter])
        cost = extra * rates[meter]
        overage += cost
        meters[meter] = {
            "used": used[meter],
            "included": included[meter],
            "overage": extra,
            "rate": rates[meter],
            "cost": cost,
        }
        for pct in reached(used[meter], included[meter], alert_percents):
            alerts.append({"kind": "included", "meter": meter, "percent": pct})
    drawn = min(credit, overage)
    owed = overage - drawn
    left = credit - drawn
    for pct in reached(owed, cap, alert_percents):
        alerts.append({"kind": "cap", "percent": pct})
    elapsed = now - start
    span = end - start
    if elapsed == 0:
        projection = fee
    else:
        projection = fee + overage * (span / elapsed)
    return {
        "plan": plan,
        "seats": seats,
        "meters": meters,
        "overage": overage,
        "credit": credit,
        "credit_left": left,
        "owed": owed,
        "spend_cap": cap,
        "cap_reached": owed >= cap and cap > 0,
        "alerts": alerts,
        "projection": projection,
    }


def main():
    try:
        raw = json.load(sys.stdin)
        out = view(raw)
    except (Bad, json.JSONDecodeError, UnicodeDecodeError) as err:
        print(err if isinstance(err, Bad) else "input is not valid JSON", file=sys.stderr)
        return 2
    json.dump(out, sys.stdout, separators=(",", ":"))
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
