#!/usr/bin/env python3
"""Preview one invoice for combined plan, usage and outcome billing.

    python3 -B adapters/hybrid_invoice_preview.py < input.json

Read one JSON object from standard input. The pricing value has the shape
of site/pricing.json:

    {"pricing": {"plans": [{"id": "pro", "monthly_usd": 29,
                            "annual_usd": 290, "per_seat": false,
                            "included": {"agent_runs": 200},
                            "billing": {"plan": true, "usage": true,
                                        "outcome": true}}],
                 "overage_usd": {"agent_run": 0.12},
                 "payg_usd": {"agent_run": 0.15},
                 "outcome": {"price_usd": 2, "monthly_cap": 50}},
     "user_id": "u1",
     "plan_id": "pro",
     "seats": 2,
     "interval": "monthly",
     "subscription_due": true,
     "usage": {"hosted_factory_hour": 800, "agent_run": 210,
               "compute_minute": 4500, "customer_owned_compute_minute": 900},
     "verified_outcomes": 12,
     "prepaid_credit_usd": 10,
     "credit_adjustments": [{"label": "revert refund", "amount_usd": 2}]}

user_id and plan_id are integers or nonblank strings. seats is a positive
integer. interval is "monthly" or "annual". subscription_due is a boolean.
usage maps meter names to nonnegative totals; meters with no price in the
config, such as customer-owned compute, are ignored. verified_outcomes is a
nonnegative count. prepaid_credit_usd is a nonnegative USD amount.
credit_adjustments are credits from earlier invoices; each has a nonblank
label and a nonnegative amount_usd.

All prices and billing switches come from the supplied pricing
configuration. A plan whose contact flag is set cannot be priced and is
refused. When billing.plan is enabled, the subscription line uses
monthly_usd or annual_usd for the interval, times seats only when the plan
is per_seat; an annual subscription appears only in a period where
subscription_due is true. When billing.usage is enabled, each meter's
included monthly amount (times seats on a per-seat plan) comes off the
total and the rest bills at overage_usd; when billing.plan is off the plan
is pay as you go and every unit bills at payg_usd. When billing.outcome is
enabled, verified outcomes bill at outcome.price_usd, admitting only whole
fees under outcome.monthly_cap.

Each line rounds to cents with ROUND_HALF_EVEN. Credits apply in order —
prior adjustments first, then prepaid credit — and never make the amount
due negative. Write one JSON object:

    {"preview": true, "charged": false, "user_id": "u1", "plan_id": "pro",
     "interval": "monthly", "seats": 2, "subscription_due": true,
     "lines": [{"kind": "subscription"|"usage"|"outcome", ...,
                "quantity": n, "unit_price_usd": p, "amount_usd": a}],
     "subtotal_usd": s,
     "credits": [{"kind": "adjustment"|"prepaid", "label": l,
                  "amount_usd": a}],
     "credits_applied_usd": c, "amount_due_usd": d, "unused_credit_usd": u}

credits lists each credit applied, in order. This is a preview only: no
charge is created, the network is never used and nothing outside the
process changes. Malformed input writes an error to stderr, exits 2 and
leaves stdout empty.
"""

from decimal import Decimal, ROUND_HALF_EVEN, localcontext
import json
from pathlib import Path
import sys

if __package__:
    from . import outcome_credit as credit
else:
    # Isolated Python omits the script directory from the import path.
    if __name__ == "__main__":
        sys.dont_write_bytecode = True
        sys.path.insert(0, str(Path(__file__).resolve().parent))
    import outcome_credit as credit

CENTS = Decimal("0.01")
ZERO = Decimal("0")


def cents(value):
    return Decimal(value).quantize(CENTS, rounding=ROUND_HALF_EVEN)


def identifier(value, field):
    if type(value) is not int and not (isinstance(value, str) and value.strip()):
        raise ValueError(f"{field} must be an integer or a nonblank string")
    return value


def units(value, field):
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError(f"{field} must be a nonnegative amount")
    return value


def flag(value, field):
    if type(value) is not bool:
        raise ValueError(f"{field} must be a boolean")
    return value


def plan_named(pricing, plan_id):
    plans = pricing.get("plans")
    if not isinstance(plans, list):
        raise ValueError("pricing is missing plans")
    for plan in plans:
        if isinstance(plan, dict) and plan.get("id") == plan_id:
            return plan
    raise ValueError(f"unknown plan {plan_id}")


def line(kind, quantity, unit, **extra):
    return {"kind": kind, **extra, "quantity": quantity,
            "unit_price_usd": unit, "amount_usd": cents(unit * quantity)}


def preview(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    pricing = data["pricing"]
    if not isinstance(pricing, dict):
        raise ValueError("pricing must be an object")
    plan = plan_named(pricing, identifier(data["plan_id"], "plan_id"))
    if plan.get("contact"):
        raise ValueError(f"plan {plan['id']} is contact only")
    user = identifier(data["user_id"], "user_id")
    seats = data["seats"]
    if type(seats) is not int or seats < 1:
        raise ValueError("seats must be a positive integer")
    interval = data["interval"]
    if interval not in ("monthly", "annual"):
        raise ValueError("interval must be monthly or annual")
    due = flag(data["subscription_due"], "subscription_due")
    usage = data["usage"]
    if not isinstance(usage, dict):
        raise ValueError("usage must be an object of meter totals")
    for meter, total in usage.items():
        units(total, f"usage.{meter}")
    outcomes = data["verified_outcomes"]
    if type(outcomes) is not int or outcomes < 0:
        raise ValueError("verified_outcomes must be a nonnegative integer")
    prepaid = cents(credit.amount(data["prepaid_credit_usd"], "prepaid_credit_usd"))
    rows = data["credit_adjustments"]
    if not isinstance(rows, list):
        raise ValueError("credit_adjustments must be a list")
    adjustments = []
    for row in rows:
        if not isinstance(row, dict):
            raise ValueError("each credit adjustment must be an object")
        label = row.get("label", "credit adjustment")
        if not isinstance(label, str) or not label.strip():
            raise ValueError("credit adjustment label must be a nonblank string")
        amount = cents(credit.amount(row["amount_usd"], "credit adjustment"))
        adjustments.append((label.strip(), amount))

    billing = plan.get("billing") or {}
    if not isinstance(billing, dict):
        raise ValueError("plan billing must be an object")
    for key in ("plan", "usage", "outcome"):
        flag(billing.get(key, False), f"billing.{key}")
    seats_billed = seats if plan.get("per_seat") else 1

    lines = []
    if billing.get("plan") and (interval == "monthly" or due):
        price = credit.amount(plan.get(interval + "_usd"), interval + "_usd")
        lines.append(line("subscription", seats_billed, price,
                          plan_id=plan["id"], interval=interval))

    if billing.get("usage"):
        on_plan = billing.get("plan")
        rates = pricing.get("overage_usd" if on_plan else "payg_usd")
        if not isinstance(rates, dict):
            raise ValueError("pricing is missing usage rates")
        included = plan.get("included") or {}
        if not isinstance(included, dict):
            raise ValueError("plan included must be an object")
        for meter, rate in rates.items():
            price = credit.amount(rate, f"rate for {meter}")
            total = usage.get(meter, ZERO)
            free = ZERO
            if on_plan:
                free = units(included.get(meter + "s") or 0,
                             f"included.{meter}") * seats_billed
            billable = max(total - free, ZERO)
            if billable:
                lines.append(line("usage", billable, price, meter=meter))

    if billing.get("outcome"):
        settings = pricing.get("outcome")
        if not isinstance(settings, dict):
            raise ValueError("pricing is missing outcome settings")
        price = credit.amount(settings.get("price_usd"), "outcome.price_usd")
        cap = credit.amount(settings.get("monthly_cap"), "outcome.monthly_cap")
        billable = outcomes if price == 0 else min(outcomes, int(cap // price))
        if billable:
            lines.append(line("outcome", billable, price,
                              meter="verified_outcome"))

    subtotal = sum((row["amount_usd"] for row in lines), ZERO)
    remaining = subtotal
    applied = []
    for label, amount in adjustments:
        used = cents(min(remaining, amount))
        if used:
            applied.append({"kind": "adjustment", "label": label,
                            "amount_usd": used})
        remaining -= used
    used = cents(min(remaining, prepaid))
    if used:
        applied.append({"kind": "prepaid", "label": "prepaid credit",
                        "amount_usd": used})
    remaining -= used
    supplied = sum((amount for _, amount in adjustments), prepaid)
    spent = sum((row["amount_usd"] for row in applied), ZERO)
    return {"preview": True, "charged": False, "user_id": user,
            "plan_id": plan["id"], "interval": interval, "seats": seats,
            "subscription_due": due, "lines": lines, "subtotal_usd": subtotal,
            "credits": applied, "credits_applied_usd": spent,
            "amount_due_usd": remaining,
            "unused_credit_usd": supplied - spent}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode(),
                          object_pairs_hook=credit.unique_fields,
                          parse_float=Decimal,
                          parse_constant=credit.invalid_constant)
        with localcontext() as context:
            context.prec = 10_000
            output = credit.encode(preview(data))
    except (KeyError, TypeError, ValueError, ArithmeticError, OSError,
            RecursionError) as error:
        print(f"Invalid preview input: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
