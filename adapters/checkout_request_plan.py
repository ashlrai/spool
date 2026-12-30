#!/usr/bin/env python3
"""Plan a cloud checkout without reading the environment or contacting Stripe.

Read one JSON object from stdin. The server supplies pricing (site/pricing.json),
the signed-in user_id and subscription (null or an object with status "none",
"active", "past_due" or "canceled"). Both IDs are nonblank strings. For example,
with the pricing object omitted for brevity:

    {"user_id": "u1", "client_request_id": "r1", "subscription": null,
     "purchase": {"kind": "plan", "plan": "team", "interval": "year", "seats": 2}}

Use "month" or "year" and an integer seat count. For a prepaid pack replace
purchase with {"kind": "credit", "amount_usd": 50}. No other purchase fields
are allowed.

Write one JSON object to stdout. A successful plan looks like

    {"ok": true, "idempotency_key": "checkout:...",
     "request": {"mode": "subscription", "client_reference_id": "u1",
                 "plan": "team", "interval": "year",
                 "line_items": [{"price_env": "STRIPE_PRICE_TEAM_ANNUAL",
                                 "quantity": 2}]}}

The key depends only on user_id and client_request_id. A credit request has
only mode "payment", client_reference_id and amount_usd. The catalog lists
pack amounts without price environment names.

A refused purchase returns {"ok": false, "error": "use_plan_change"} or
another refusal reason. Malformed input writes an error to stderr, exits 2
and leaves stdout empty.
"""

import hashlib
import json
import re
import sys


PRICE_FIELDS = {"month": "stripe_price_monthly_env", "year": "stripe_price_annual_env"}


def nonblank(row, field):
    value = row.get(field) if isinstance(row, dict) else None
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    return value


def plan_table(plans):
    if not isinstance(plans, list):
        raise ValueError("plans must be a list")
    table = {}
    for plan in plans:
        name = nonblank(plan, "id")
        if name in table:
            raise ValueError("duplicate plan id")
        table[name] = plan
    return table


def valid_seats(plan, seats):
    minimum = plan.get("min_seats", 1)
    maximum = plan.get("max_seats")
    per_seat = plan.get("per_seat", False)
    if type(minimum) is not int or minimum < 1 or type(per_seat) is not bool:
        raise ValueError("invalid plan seat rules")
    if maximum is not None and (type(maximum) is not int or maximum < minimum):
        raise ValueError("invalid max_seats")
    return (type(seats) is int and seats >= minimum
            and (maximum is None or seats <= maximum)
            and (per_seat or seats == 1))


def checkout(data):
    user = nonblank(data, "user_id")
    request_id = nonblank(data, "client_request_id")
    pricing = data["pricing"]
    if not isinstance(pricing, dict):
        raise ValueError("pricing must be an object")
    subscription = data["subscription"]
    status = "none" if subscription is None else nonblank(subscription, "status")
    if status not in ("none", "active", "past_due", "canceled"):
        raise ValueError("unknown subscription status")

    purchase = data["purchase"]
    kind = nonblank(purchase, "kind")
    if kind == "plan":
        if purchase.keys() - {"kind", "plan", "interval", "seats"}:
            return {"ok": False, "error": "unexpected_purchase_field"}
        plan_id = nonblank(purchase, "plan")
        interval = nonblank(purchase, "interval")
        seats = purchase["seats"]
        plan = plan_table(pricing["plans"]).get(plan_id)
        if status == "active":
            return {"ok": False, "error": "use_plan_change"}
        if not plan or plan.get("checkout") is not True:
            return {"ok": False, "error": "checkout_unsupported"}
        if interval not in PRICE_FIELDS:
            return {"ok": False, "error": "invalid_interval"}
        if not valid_seats(plan, seats):
            return {"ok": False, "error": "invalid_seats"}
        price = plan.get(PRICE_FIELDS[interval])
        if not price:
            return {"ok": False, "error": "plan_unpriced"}
        if not isinstance(price, str) or not re.fullmatch("[A-Z_][A-Z0-9_]*", price):
            raise ValueError("expected a price environment variable name")
        request = {
            "mode": "subscription", "plan": plan_id, "interval": interval,
            "line_items": [{"price_env": price, "quantity": seats}],
        }
    elif kind == "credit":
        if purchase.keys() - {"kind", "amount_usd"}:
            return {"ok": False, "error": "unexpected_purchase_field"}
        packs = pricing["credit_packs_usd"]
        if not isinstance(packs, list) or any(type(p) is not int or p <= 0 for p in packs):
            raise ValueError("credit_packs_usd must list positive integer amounts")
        amount = purchase["amount_usd"]
        if type(amount) is not int or amount not in packs:
            return {"ok": False, "error": "invalid_credit_pack"}
        request = {"mode": "payment", "amount_usd": amount}
    else:
        raise ValueError("purchase kind must be plan or credit")

    request["client_reference_id"] = user
    identity = json.dumps([user, request_id], separators=(",", ":")).encode()
    return {"ok": True, "request": request,
            "idempotency_key": "checkout:" + hashlib.sha256(identity).hexdigest()}


def reject_constant(value):
    raise ValueError("expected a finite JSON number")


def main():
    try:
        data = json.load(sys.stdin.buffer, parse_constant=reject_constant)
        print(json.dumps(checkout(data)))
    except (ValueError, KeyError, RecursionError) as err:
        print(f"invalid checkout: {err}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
