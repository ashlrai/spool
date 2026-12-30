#!/usr/bin/env python3
"""Turn a pricing config into the plan table the pricing page will show.

    python3 -B adapters/pricing_catalog.py --config PATH

The config has the shape of site/pricing.json: a `plans` list, `byo_compute_billed`
and `billing.outcome`. Output is JSON with one row per plan, in file order:

    id, name, monthly, annual, per_seat, min_seats, hosted_factory,
    hosted_factory_hours, agent_runs, compute_minutes, linked_repos, failover,
    support, stripe_monthly_env, stripe_annual_env,
    byo_compute_billed, outcome_billing

`monthly` and `annual` are price text. Local is `$0`. Pay as you go is `$0 plus
meters`. A paid plan is `$29 a month` or `$39 a seat a month`. Enterprise is
`contact` and has no price. Stripe ids are never printed, only the env var names
from the config.

A missing `plans` list, a duplicate plan id, or a negative price writes a
message on stderr, exits 2, and prints nothing on stdout.
"""

import argparse
import json
import sys


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def money(amount):
    if amount == int(amount):
        return f"${int(amount)}"
    return f"${amount}"


def price_text(plan, period, config):
    if plan.get("contact"):
        return "contact"
    amount = plan.get(f"{period}_usd")
    if amount is None:
        return "contact"
    if amount < 0:
        fail(f"negative price for {plan.get('id', '?')}")
    usage = (plan.get("billing") or {}).get("usage")
    paid_plan = (plan.get("billing") or {}).get("plan")
    if amount == 0 and usage and not paid_plan:
        return "$0 plus meters"
    text = money(amount)
    if plan.get("per_seat"):
        text += " a seat"
    if period == "monthly":
        return text + " a month" if amount else text
    return text + " a year" if amount else text


def row(plan, config):
    included = plan.get("included") or {}
    billing = plan.get("billing") or {}
    top = config.get("billing") or {}
    return {
        "id": plan["id"],
        "name": plan.get("name", plan["id"]),
        "monthly": price_text(plan, "monthly", config),
        "annual": price_text(plan, "annual", config),
        "per_seat": bool(plan.get("per_seat")),
        "min_seats": plan.get("min_seats", 1),
        "hosted_factory": bool(plan.get("hosted_factory")),
        "hosted_factory_hours": included.get("hosted_factory_hours"),
        "agent_runs": included.get("agent_runs"),
        "compute_minutes": included.get("compute_minutes"),
        "linked_repos": included.get("linked_repos"),
        "failover": bool(plan.get("failover")),
        "support": plan.get("support"),
        "stripe_monthly_env": plan.get("stripe_price_monthly_env") or "",
        "stripe_annual_env": plan.get("stripe_price_annual_env") or "",
        "byo_compute_billed": bool(config.get("byo_compute_billed")),
        "outcome_billing": bool(billing.get("outcome", top.get("outcome"))),
    }


def catalog(config):
    plans = config.get("plans")
    if not isinstance(plans, list):
        fail("config is missing plans")
    seen = set()
    rows = []
    for plan in plans:
        if not isinstance(plan, dict) or "id" not in plan:
            fail("each plan needs an id")
        plan_id = plan["id"]
        if plan_id in seen:
            fail(f"duplicate plan id {plan_id}")
        seen.add(plan_id)
        rows.append(row(plan, config))
    return rows


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", required=True)
    args = parser.parse_args(argv)
    try:
        with open(args.config, encoding="utf-8") as handle:
            config = json.load(handle)
    except (OSError, json.JSONDecodeError) as err:
        fail(f"cannot read config: {err}")
    if not isinstance(config, dict):
        fail("config is missing plans")
    json.dump(catalog(config), sys.stdout, indent=2)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
