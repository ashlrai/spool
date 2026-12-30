#!/usr/bin/env python3
"""Show what a customer's own computers and plans would have cost at Spool's prices.

Read one JSON object from standard input, for example

    {"customer_id": "usr_1", "plan_id": "pro", "period": {"start": 0, "end": 86400},
     "records": [{"id": "r1", "user_id": "usr_1", "resource_id": "mac", "kind": "computer",
                  "start": 0, "end": 90, "billable": false},
                 {"id": "r2", "user_id": "usr_1", "resource_id": "vm", "kind": "spool",
                  "start": 60, "end": 180, "billable": true}],
     "pricing": {"overage_usd": {"compute_minute": 0.01}, "payg_usd": {"compute_minute": 0.012},
                 "plans": [{"id": "pro", "billing": {"plan": true, "usage": true, "outcome": false}}]}}

"pricing" is all of site/pricing.json. Its other fields are ignored. "kind" is
computer, local_model, subscription or spool, and only spool is a computer of
Spool. Times are seconds on one clock. Only what lies within the period counts,
and the time of each resource is rounded up to a whole minute once, at the end.

A record that is there twice counts once. Records of another customer are left
out, and "left_out" only says how many there were.

Print

    {"customer_id": "usr_1", "rate_usd": 0.01, "illustration": true,
     "own": [{"resource_id": "mac", "kind": "computer", "minutes": 2, "avoided_usd": 0.02}],
     "own_minutes": 2, "avoided_usd": 0.02, "own_charge_usd": 0,
     "spool": {"minutes": 2, "billable_minutes": 2}, "left_out": 0}

"avoided_usd" uses the price of Pay as you go for that plan, and the price
beyond what is included for any other. It is only an illustration. It is no
credit and changes no invoice. Bad input gives an error, no output and exit
code 2.
"""

from decimal import Decimal
import json
import sys

OWN = ("computer", "local_model", "subscription")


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


def amount(row, name, what):
    """A number from 0, exact."""
    value = field(row, name, (int, Decimal), what)
    # What no month and no price comes near would only take long to count with.
    if not 0 <= value <= 10**12:
        raise ValueError(f"{name} of {what} is not valid")
    return value


def span(row, what):
    start, end = amount(row, "start", what), amount(row, "end", what)
    if start > end:
        raise ValueError(f"{what} ends before it starts")
    return start, end


def rate(data):
    """The price of a minute for this plan."""
    pricing, wanted = field(data, "pricing", dict, "the input"), field(data, "plan_id", str, "the input")
    for plan in field(pricing, "plans", list, "pricing"):
        if field(plan, "id", str, "a plan") == wanted:
            billing = field(plan, "billing", dict, wanted)
            single = field(billing, "usage", bool, wanted) and not field(billing, "plan", bool, wanted)
            prices = "payg_usd" if single else "overage_usd"
            return Decimal(amount(field(pricing, prices, dict, "pricing"), "compute_minute", prices))
    raise ValueError("the prices have no such plan")


def minutes(seconds):
    return int(seconds // 60) + (seconds % 60 > 0)


def report(data):
    customer, price = field(data, "customer_id", str, "the input"), rate(data)
    first, last = span(field(data, "period", dict, "the input"), "the period")
    records, left_out = {}, 0
    for row in field(data, "records", list, "the input"):
        if field(row, "user_id", str, "a record") != customer:
            left_out += 1
            continue
        kind = field(row, "kind", str, "a record")
        if kind not in OWN and kind != "spool":
            raise ValueError("a record has an unknown kind")
        fact = (kind, field(row, "resource_id", str, "a record"), field(row, "billable", bool, "a record"), *span(row, "a record"))
        if records.setdefault(field(row, "id", str, "a record"), fact) != fact:
            raise ValueError("two records with one id differ")
    used, billed = {}, {}
    for kind, resource, billable, start, end in records.values():
        seconds = max(0, min(end, last) - max(start, first))
        used[resource, kind] = used.get((resource, kind), 0) + seconds
        if kind == "spool" and billable:
            billed[resource] = billed.get(resource, 0) + seconds
    own = [{"resource_id": resource, "kind": kind, "minutes": minutes(seconds), "avoided_usd": minutes(seconds) * price}
           for (resource, kind), seconds in sorted(used.items()) if seconds and kind in OWN]
    return {"customer_id": customer, "rate_usd": price, "illustration": True, "own": own,
            "own_minutes": sum(row["minutes"] for row in own), "avoided_usd": sum((row["avoided_usd"] for row in own), Decimal(0)), "own_charge_usd": 0,
            "spool": {"minutes": sum(minutes(seconds) for (_, kind), seconds in used.items() if kind == "spool"),
                      "billable_minutes": sum(map(minutes, billed.values()))}, "left_out": left_out}


def plain(value):
    return int(value) if value == value.to_integral_value() else float(value)


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant, parse_float=Decimal)
        output = json.dumps(report(data), default=plain)
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
