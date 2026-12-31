#!/usr/bin/env python3
"""Update one customer's routing weights from verified outcomes.

Read one JSON object from standard input, for example

    {"user": "u1",
     "routes": [{"id": "fast", "kind": "build", "weight": 0.6},
                {"id": "slow", "kind": "build", "weight": 0.4}],
     "outcomes": [{"id": "o1", "user": "u1", "route": "fast",
                   "kind": "build", "checks_passed": true, "merged": true,
                   "reverted": false, "seconds": 300}]}

The user id is an integer or a nonblank string, and every outcome must
belong to it; a record for another customer fails the whole update. Each
route has an integer or nonblank string id, a nonblank kind and a finite
nonnegative weight. Each outcome has an integer or nonblank string id, a
route that names a known route and a kind matching that route's kind. The
checks_passed, merged and reverted flags are booleans and seconds is a
finite nonnegative number; a null flag or null seconds marks an outcome
still pending, which is ignored. Reverted requires merged. Identical
repeats of a route or outcome count once; conflicting ids are rejected.

For each route the verified rate is successful outcomes per completed
hour, smoothed by one extra success over one extra hour. A success has
checks passed, merged and not reverted. Pending outcomes add neither
successes nor time. Write one JSON object mapping each job kind to routes
with weights normalized so each kind sums to one, plus per-route outcome
and success counts, for example

    {"counts": {"build": {"fast": {"outcomes": 3, "successes": 2},
                          "slow": {"outcomes": 1, "successes": 0}}},
     "weights": {"build": {"fast": 0.75, "slow": 0.25}}}

Nothing is read or written besides the streams: stored state is unchanged.
Malformed input writes an error to standard error and exits with code 2.
"""

from collections import defaultdict
from decimal import Decimal
from fractions import Fraction
import json
import math
import sys


def unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def finite_fraction(text):
    # Keep decimal ties exact, but bound exponents before expanding a fraction.
    number = Decimal(text)
    if not math.isfinite(number) or (number and not float(number)):
        raise ValueError("expected a finite number in range")
    return Fraction(number)


def identifier(value, field):
    if type(value) is not int and not (isinstance(value, str) and value.strip()):
        raise ValueError(f"{field} must be an integer or a nonblank string")
    return value


def routes(rows):
    if not isinstance(rows, list):
        raise ValueError("routes must be a list")
    known = {}
    for index, row in enumerate(rows):
        if not isinstance(row, dict):
            raise ValueError(f"routes[{index}] must be an object")
        route_id = identifier(row.get("id"), f"routes[{index}].id")
        kind = row.get("kind")
        if not isinstance(kind, str) or not kind.strip():
            raise ValueError(f"routes[{index}].kind must be a nonblank string")
        weight = row.get("weight")
        if type(weight) not in (int, Fraction) or weight < 0:
            raise ValueError(f"routes[{index}].weight must be finite and nonnegative")
        if route_id in known:
            if known[route_id] != (kind, weight):
                raise ValueError(f"routes[{index}] conflicts with another route with the same id")
            continue
        known[route_id] = (kind, weight)
    return known


def outcomes(rows, user, known):
    if not isinstance(rows, list):
        raise ValueError("outcomes must be a list")
    seen = {}
    for index, row in enumerate(rows):
        if not isinstance(row, dict):
            raise ValueError(f"outcomes[{index}] must be an object")
        outcome_id = identifier(row.get("id"), f"outcomes[{index}].id")
        if row.get("user") != user:
            raise ValueError(f"outcomes[{index}] belongs to another user")
        route = row.get("route")
        if route not in known:
            raise ValueError(f"outcomes[{index}].route must be a known route")
        if row.get("kind") != known[route][0]:
            raise ValueError(f"outcomes[{index}].kind does not match the route's kind")
        for field in ("checks_passed", "merged", "reverted"):
            if row.get(field) is not None and type(row.get(field)) is not bool:
                raise ValueError(f"outcomes[{index}].{field} must be a boolean")
        if row.get("reverted") and not row.get("merged"):
            raise ValueError(f"outcomes[{index}] cannot be reverted before merging")
        seconds = row.get("seconds")
        if seconds is not None and (type(seconds) not in (int, Fraction) or seconds < 0):
            raise ValueError(f"outcomes[{index}].seconds must be finite and nonnegative")
        if outcome_id in seen:
            if seen[outcome_id] != row:
                raise ValueError(f"outcomes[{index}] conflicts with another outcome with the same id")
            continue
        seen[outcome_id] = row
        yield row


def learn(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    user = identifier(data.get("user"), "user")
    known = routes(data.get("routes"))
    completed = {route_id: [0, 0, Fraction(0)] for route_id in known}
    for row in outcomes(data.get("outcomes"), user, known):
        fields = row.get("checks_passed"), row.get("merged"), row.get("reverted")
        if None in fields or row.get("seconds") is None:
            continue
        totals = completed[row["route"]]
        totals[0] += 1
        totals[1] += fields[0] and fields[1] and not fields[2]
        totals[2] += row["seconds"]

    kinds = defaultdict(list)
    for route_id, (kind, _weight) in known.items():
        kinds[kind].append(route_id)
    weights, counts = {}, {}
    for kind, route_ids in kinds.items():
        # One smoothed success over one smoothed hour gives unseen routes a
        # neutral rate instead of an infinite or zero one.
        rates = {}
        for route_id in route_ids:
            total, successes, seconds = completed[route_id]
            rates[route_id] = Fraction((successes + 1) * 3600, seconds + 3600)
            counts.setdefault(kind, {})[route_id] = {
                "outcomes": total, "successes": successes}
        rates_sum = sum(rates.values())
        weights[kind] = {route_id: float(rates[route_id] / rates_sum)
                         for route_id in route_ids}
    return {"counts": counts, "weights": weights}


def main():
    try:
        data = json.load(sys.stdin.buffer, object_pairs_hook=unique_fields,
                         parse_float=finite_fraction, parse_constant=finite_fraction)
        output = json.dumps(learn(data), sort_keys=True, allow_nan=False)
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"Invalid routing weight input: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
