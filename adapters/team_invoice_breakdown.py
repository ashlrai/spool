#!/usr/bin/env python3
"""Break a team's cloud invoice down by factory, person and repository.

Read one JSON object from standard input, for example

    {"team_id": "org_1", "period": "2026-12",
     "lines": [{"id": "l1", "kind": "plan", "cents": 7800},
               {"id": "l2", "kind": "usage", "cents": 100, "meter": "agent_run"},
               {"id": "l3", "kind": "outcome", "cents": 200,
                "member_id": "m1", "factory_id": "f1", "repository": "team/shop"},
               {"id": "l4", "kind": "credit", "cents": -810}],
     "usage": [{"member_id": "m1", "factory_id": "f1", "repository": "team/shop",
                "weights": {"agent_run": 3, "compute_minute": 40}},
               {"member_id": "m2", "factory_id": "f1", "repository": "team/site",
                "weights": {"agent_run": 1}}]}

The fee of the plan stays with the team. A usage line is split by the weights
of its meter, and an outcome goes to whom it names. A credit is spread over all
of these in proportion, the fee included. When a line does not divide evenly,
the cents that are left go to the largest remainders, and of equal ones to the
first. Usage of a meter that nobody has a weight for stays "unallocated".

Print one row for each member, factory and repository, in that order

    {"team_id": "org_1", "period": "2026-12", "total_cents": 7290,
     "shared": {"plan_cents": 7800, "credit_cents": -780, "total_cents": 7020},
     "rows": [{"member_id": "m1", "factory_id": "f1", "repository": "team/shop",
               "usage_cents": 75, "outcome_cents": 200, "credit_cents": -28, "total_cents": 247},
              {"member_id": "m2", "factory_id": "f1", "repository": "team/site",
               "usage_cents": 25, "outcome_cents": 0, "credit_cents": -2, "total_cents": 23}],
     "unallocated": {"usage_cents": 0, "credit_cents": 0, "total_cents": 0}}

All totals together are the invoice, to the cent. A credit that has nothing to
be spread over is unallocated too. Nothing is charged. Bad input gives an
error, no output and exit code 2.
"""

from decimal import Decimal
from fractions import Fraction
import json
import sys

WHOM = ("member_id", "factory_id", "repository")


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


def split(cents, weights):
    """This amount in whole cents, in proportion to the weights."""
    whole = sum(weights)
    exact = [Fraction(abs(cents)) * Fraction(weight) / Fraction(whole) for weight in weights]
    parts = [int(part) for part in exact]
    order = sorted(range(len(parts)), key=lambda at: (parts[at] - exact[at], at))
    for at in order[:abs(cents) - sum(parts)]:
        parts[at] += 1
    return [part if cents >= 0 else -part for part in parts]


def breakdown(data):
    out = {name: field(data, name, str, "the input") for name in ("team_id", "period")}
    weights = {}
    for record in field(data, "usage", list, "the input"):
        whom = tuple(field(record, name, str, "a usage record") for name in WHOM)
        given, mine = field(record, "weights", dict, "a usage record"), weights.setdefault(whom, {})
        for meter in given:
            mine[meter] = mine.get(meter, 0) + amount(given, meter, "the weights")

    rows = {whom: {"usage_cents": 0, "outcome_cents": 0, "credit_cents": 0} for whom in weights}
    shared, rest = {"plan_cents": 0, "credit_cents": 0}, {"usage_cents": 0, "credit_cents": 0}
    seen, credits, total = set(), [], 0
    for line in field(data, "lines", list, "the input"):
        name, kind = field(line, "id", str, "a line"), field(line, "kind", str, "a line")
        cents = field(line, "cents", int, "a line")
        if name in seen or kind not in ("plan", "usage", "outcome", "credit") or abs(cents) > 10**12 or (cents < 0 and kind != "credit"):
            raise ValueError("a line is there twice or not valid")
        seen.add(name)
        total += cents
        if kind == "plan":
            shared["plan_cents"] += cents
        elif kind == "outcome":
            whom = tuple(field(line, name, str, "an outcome line") for name in WHOM)
            rows.setdefault(whom, {"usage_cents": 0, "outcome_cents": 0, "credit_cents": 0})["outcome_cents"] += cents
        elif kind == "credit":
            credits.append(cents)
        else:
            meter = field(line, "meter", str, "a usage line")
            users = sorted(whom for whom, mine in weights.items() if mine.get(meter))
            if not users:
                rest["usage_cents"] += cents
                continue
            for whom, part in zip(users, split(cents, [weights[whom][meter] for whom in users])):
                rows[whom]["usage_cents"] += part

    # What each owes before any credit decides about all of them.
    places = [shared, *(rows[whom] for whom in sorted(rows))]
    owed = [sum(place.values()) for place in places]
    for cents in credits:
        if not any(owed):
            rest["credit_cents"] += cents
            continue
        for place, part in zip(places, split(cents, owed)):
            place["credit_cents"] += part

    def closed(place):
        return {**place, "total_cents": sum(place.values())}
    return {**out, "total_cents": total, "shared": closed(shared), "unallocated": closed(rest),
            "rows": [{**dict(zip(WHOM, whom)), **closed(rows[whom])} for whom in sorted(rows)]}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant, parse_float=Decimal)
        output = json.dumps(breakdown(data))
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
