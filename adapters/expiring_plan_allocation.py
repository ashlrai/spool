#!/usr/bin/env python3
"""Propose jobs for included capacity. Nothing runs and no plan is contacted.

Read one JSON object from standard input, for example

    {"now": 100,
     "plans": [{"id": "p", "remaining": 2.5, "resets_at": 160, "free_slots": 1,
                "allowed": true, "capabilities": ["test"], "billing": "subscription"}],
     "jobs": [{"id": "j", "cost": 1, "duration": 30, "requires": ["test"],
               "priority": 2}]}

IDs are nonempty strings, unique within each list. Capabilities and requirements
are lists of nonempty strings. Times are in seconds on the same clock. Times,
costs and balances are nonnegative numbers. A null balance is unknown. Slots
are nonnegative integers and priorities are integers. Billing is "subscription"
or "paid". All jobs could start now and must finish strictly before reset.
Decimal arithmetic that would round at 10,000 significant digits is rejected.

Print assignments and unassigned jobs in descending priority order, breaking
ties in priority and reset time by input order. The plans list gives each
remaining balance (null after reset) and free slot count in input order.
"""

from decimal import Decimal, DecimalException, Inexact, localcontext
import json
import sys


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("a JSON key repeats")
    return obj


def invalid_constant(value):
    raise ValueError(f"{value} is not a JSON number")


def name(value):
    return isinstance(value, str) and value.strip()


def number(value, field):
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError(f"{field} must be a nonnegative number")


def records(data, group, labels):
    rows = data.get(group)
    if not isinstance(rows, list):
        raise ValueError(f"{group} must be a list")
    seen = set()
    for index, row in enumerate(rows):
        path = f"{group}[{index}]"
        if not isinstance(row, dict) or not name(row.get("id")):
            raise ValueError(f"{path} needs a nonempty string id")
        if row["id"] in seen:
            raise ValueError(f"{path} repeats an id")
        seen.add(row["id"])
        if not isinstance(row.get(labels), list) or not all(map(name, row[labels])):
            raise ValueError(f"{path}.{labels} must be a list of nonempty strings")
        yield path, row


def validate(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object with now, plans and jobs")
    number(data.get("now"), "now")
    for path, plan in records(data, "plans", "capabilities"):
        number(plan.get("resets_at"), f"{path}.resets_at")
        if "remaining" not in plan or plan["remaining"] is not None:
            number(plan.get("remaining"), f"{path}.remaining")
        if type(plan.get("free_slots")) is not int or plan["free_slots"] < 0:
            raise ValueError(f"{path}.free_slots must be a nonnegative integer")
        if type(plan.get("allowed")) is not bool:
            raise ValueError(f"{path}.allowed must be a boolean")
        if plan.get("billing") not in ("subscription", "paid"):
            raise ValueError(f"{path}.billing must be subscription or paid")
    for path, job in records(data, "jobs", "requires"):
        number(job.get("cost"), f"{path}.cost")
        number(job.get("duration"), f"{path}.duration")
        if type(job.get("priority")) is not int:
            raise ValueError(f"{path}.priority must be an integer")


def choose(plans, job, now):
    """Explain the first constraint that rules out all remaining plans."""
    if not plans:
        return None, "no eligible subscription"
    needs = set(job["requires"])
    capable = [p for p in plans if needs <= p["capabilities"]]
    if not capable:
        return None, "missing capabilities"
    finish = now + job["duration"]
    timely = [p for p in capable if finish < p["resets_at"]]
    if not timely:
        return None, "cannot finish before reset"
    available = [p for p in timely if p["free_slots"]]
    if not available:
        return None, "no free slots"
    funded = [p for p in available if p["remaining"] >= job["cost"]]
    if not funded:
        return None, "insufficient allowance"
    return min(funded, key=lambda p: p["resets_at"]), None


def allocate(data):
    validate(data)
    now = data["now"]
    plans = []
    eligible = []
    for row in data["plans"]:
        plan = dict(row, capabilities=set(row["capabilities"]))
        if plan["resets_at"] <= now:
            plan["remaining"] = None
        plans.append(plan)
        if plan["allowed"] and plan["billing"] == "subscription" and plan["remaining"] is not None:
            eligible.append(plan)

    assignments, unassigned = [], []
    for job in sorted(data["jobs"], key=lambda j: -j["priority"]):
        plan, reason = choose(eligible, job, now)
        if plan is None:
            unassigned.append({"job": job["id"], "reason": reason})
            continue
        plan["remaining"] -= job["cost"]
        plan["free_slots"] -= 1
        assignments.append({"job": job["id"], "plan": plan["id"]})

    balances = [{k: p[k] for k in ("id", "remaining", "free_slots")} for p in plans]
    return {"assignments": assignments, "plans": balances, "unassigned": unassigned}


def encode(value):
    # json.dumps cannot write Decimal as a number. Converting it to float
    # can give a plan back more than it has left.
    if isinstance(value, Decimal):
        return str(value)
    if isinstance(value, list):
        return "[" + ",".join(map(encode, value)) + "]"
    if isinstance(value, dict):
        fields = (json.dumps(k) + ":" + encode(v) for k, v in value.items())
        return "{" + ",".join(fields) + "}"
    return json.dumps(value, allow_nan=False)


def main():
    try:
        raw = sys.stdin.buffer.read().decode("utf-8")
        data = json.loads(raw, parse_float=Decimal, parse_constant=invalid_constant,
                          object_pairs_hook=unique)
        # Exponent notation can need many more digits than the input contains.
        # Bound the work and refuse to round a balance or a deadline.
        with localcontext() as context:
            context.prec = 10_000
            context.traps[Inexact] = True
            result = allocate(data)
        output = encode(result)
    except DecimalException:
        sys.exit("Invalid input: numbers exceed the supported precision")
    except (ValueError, RecursionError) as error:
        sys.exit(f"Invalid input: {error}")
    print(output)


if __name__ == "__main__":
    main()
