#!/usr/bin/env python3
"""Show what each plan of Spool Cloud would cost for one month, the cheapest first.

Read one JSON object from standard input, for example

    {"seats": 1, "linked_repos": 2, "verified_outcomes": 0,
     "usage": {"hosted_factory_hour": {"spool": 730, "own": 0},
               "agent_run": {"spool": 120, "own": 80},
               "compute_minute": {"spool": 0, "own": 9000}},
     "pricing": {
       "overage_usd": {"hosted_factory_hour": 0.08, "agent_run": 0.12, "compute_minute": 0.01},
       "payg_usd": {"hosted_factory_hour": 0.1, "agent_run": 0.15, "compute_minute": 0.012},
       "outcome": {"price_usd": 2, "monthly_cap": 50},
       "plans": [{"id": "pro", "monthly_usd": 29, "per_seat": false, "min_seats": 1, "checkout": true,
                  "included": {"hosted_factory_hours": 730, "agent_runs": 200, "compute_minutes": 4000,
                               "linked_repos": 5, "seats": 1},
                  "billing": {"plan": true, "usage": true, "outcome": false}}]}}

"pricing" is all of site/pricing.json. Its other fields are ignored. "usage" is
one month for all seats together. "spool" is what ran on computers of Spool and
"own" on those of the customer. Both kinds of hours and runs count. Spool charges
no minutes of the customer's own computers.

Plans with subscription checkout, and the hosted pay-as-you-go plan that
has no subscription checkout, are compared. This estimates list prices only:
being listed here does not make a plan available or grant an entitlement.
A plan for each seat costs and includes its amounts once a seat, for at least its
fewest seats. What goes beyond is paid at "overage_usd". A plan without a fee
of its own pays "payg_usd" for every unit. Where "billing.outcome" of a plan is
true, each verified outcome costs "outcome.price_usd", up to
"outcome.monthly_cap" dollars a month.

Print an estimate for each plan that fits, by its total and then by its id

    {"estimates": [{"plan": "pro", "seats": 1, "plan_usd": 29.0, "usage_usd": 0.0,
                    "outcome_usd": 0.0, "total_usd": 29.0}],
     "estimate": true, "skipped": [{"plan": "payg", "reason": "linked_repos"}]}

"skipped" names a plan with too few repositories ("linked_repos") or with room
for fewer people ("seats"). Nothing is bought. Bad input gives an error, no
output and exit code 2.
"""

from decimal import Decimal, ROUND_HALF_UP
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
    if not isinstance(value, kind) or (isinstance(value, bool) and kind is not bool):
        raise ValueError(f"{name} of {what} is not valid")
    return value


def amount(row, name, what, whole=False, none=False):
    """A number from 0, exact. With `none`, null means that there is no limit."""
    value = field(row, name, (int, Decimal, type(None)) if none else int if whole else (int, Decimal), what)
    # What no month and no price comes near would only take long to count with.
    if value is not None and not 0 <= value <= 10**12:
        raise ValueError(f"{name} of {what} is not valid")
    return value


def cents(value):
    return value.quantize(Decimal("0.01"), ROUND_HALF_UP)


def compare(data):
    pricing = field(data, "pricing", dict, "the input")
    people = amount(data, "seats", "the input", whole=True)
    if not people:
        raise ValueError("seats of the input is at least 1")
    repositories = amount(data, "linked_repos", "the input", whole=True)
    outcomes = amount(data, "verified_outcomes", "the input", whole=True)
    usage, used = field(data, "usage", dict, "the input"), {}
    for meter in METERS:
        row = field(usage, meter, dict, "usage")
        own = amount(row, "own", meter)
        used[meter] = amount(row, "spool", meter) + (0 if meter == "compute_minute" else own)
    beyond, single = (field(pricing, name, dict, "pricing") for name in ("overage_usd", "payg_usd"))
    outcome = field(pricing, "outcome", dict, "pricing")

    estimates, skipped, seen = [], [], set()
    for plan in field(pricing, "plans", list, "pricing"):
        name = field(plan, "id", str, "a plan")
        if name in seen:
            raise ValueError("a plan is there twice")
        seen.add(name)
        if not field(plan, "checkout", bool, name):
            # Pay as you go has no subscription price or Checkout button. It is
            # still an estimate candidate, not an offer to open checkout.
            if (name != "payg" or plan.get("hosted_factory") is not True
                    or plan.get("contact") is not False):
                continue
            metered = field(plan, "billing", dict, name)
            if (field(metered, "plan", bool, name) or not field(metered, "usage", bool, name)
                    or amount(plan, "monthly_usd", name) != 0):
                continue
        included, billing = field(plan, "included", dict, name), field(plan, "billing", dict, name)
        each = field(plan, "per_seat", bool, name)
        seats = max(people, amount(plan, "min_seats", name, whole=True)) if each else 1
        room, places = amount(included, "linked_repos", name, none=True), amount(included, "seats", name, none=True)
        reason = ("linked_repos" if room is not None and room < repositories else
                  "seats" if not each and places is not None and places < people else None)
        if reason:
            skipped.append({"plan": name, "reason": reason})
            continue
        fee = Decimal(amount(plan, "monthly_usd", name)) * seats
        has_fee, extra = field(billing, "plan", bool, name), Decimal(0)
        for meter, title in METERS.items():
            free = amount(included, title, name, none=True)
            units = 0 if free is None else max(0, used[meter] - free * seats)
            extra += units * amount(beyond if has_fee else single, meter, "the prices")
        owed = Decimal(0)
        if field(billing, "outcome", bool, name):
            owed = min(outcomes * Decimal(amount(outcome, "price_usd", "outcome")), Decimal(amount(outcome, "monthly_cap", "outcome")))
        parts = [cents(part) for part in (fee, extra, owed)]
        estimates.append((sum(parts), name, seats, parts))
    return {"estimate": True, "skipped": sorted(skipped, key=lambda row: row["plan"]), "estimates": [
        {"plan": name, "seats": seats, "plan_usd": float(fee), "usage_usd": float(extra), "outcome_usd": float(owed), "total_usd": float(total)}
        for total, name, seats, (fee, extra, owed) in sorted(estimates)]}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant, parse_float=Decimal)
        output = json.dumps(compare(data))
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
