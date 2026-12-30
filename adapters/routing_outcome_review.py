#!/usr/bin/env python3
"""Compare routes by verified results per hour without changing any settings.

Read one JSON object from standard input, for example

    {"attempts": [{"id": "1", "family": "build", "route": "local",
                   "seconds": 90.5, "merged": true, "verified": true,
                   "reverted": false}]}

Each id is a nonblank string or an integer, unique across families and routes.
Identical repeats count once. Family and route are nonblank strings, seconds
is a finite nonnegative number, and the three outcome flags are booleans.

Write a routes list sorted by family and route, with a 95% Wilson lower bound
as a fraction. The recommendations object maps each family to a route or null
when none has at least five attempts and positive total time.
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


def unique_attempts(data):
    if not isinstance(data, dict) or not isinstance(data.get("attempts"), list):
        raise ValueError("expected an object with an attempts array")
    seen = {}
    for index, row in enumerate(data["attempts"]):
        if not isinstance(row, dict):
            raise ValueError(f"attempts[{index}] must be an object")
        for field in ("id", "family", "route"):
            value = row.get(field)
            if field == "id" and type(value) is int:
                continue
            if not isinstance(value, str) or not value.strip():
                raise ValueError(f"attempts[{index}] needs a nonblank {field}")
        for field in ("merged", "verified", "reverted"):
            if not isinstance(row.get(field), bool):
                raise ValueError(f"attempts[{index}].{field} must be a boolean")
        seconds = row.get("seconds")
        if type(seconds) not in (int, Fraction) or seconds < 0:
            raise ValueError(f"attempts[{index}].seconds must be finite and nonnegative")

        key = row["id"]
        if key in seen:
            if seen[key] != row:
                raise ValueError(f"attempts[{index}] conflicts with another attempt with the same id")
            continue
        seen[key] = row
        yield row


def wilson_lower_bound(successes, count):
    z = 1.96
    middle = successes + z * z / 2
    spread = z * math.sqrt(successes * (count - successes) / count + z * z / 4)
    return (middle - spread) / (count + z * z)


def review(data):
    families = defaultdict(lambda: defaultdict(list))
    for row in unique_attempts(data):
        families[row["family"]][row["route"]].append(row)

    routes = []
    recommendations = {}
    for family, groups in sorted(families.items()):
        eligible = []
        for route, attempts in sorted(groups.items()):
            count = len(attempts)
            successes = sum(a["merged"] and a["verified"] and not a["reverted"] for a in attempts)
            seconds = sum(a["seconds"] for a in attempts)
            rate = Fraction(successes * 3600, seconds) if seconds else None
            lower = wilson_lower_bound(successes, count)
            routes.append({
                "family": family,
                "route": route,
                "attempts": count,
                "successes": successes,
                "reversions": sum(a["reverted"] for a in attempts),
                "verified_results_per_hour": float(rate) if rate is not None else None,
                "wilson_lower_bound": lower,
            })
            if count >= 5 and rate is not None:
                eligible.append((-rate, -lower, route))
        recommendations[family] = min(eligible)[2] if eligible else None
    return {"routes": routes, "recommendations": recommendations}


def main():
    try:
        data = json.load(sys.stdin.buffer, object_pairs_hook=unique_fields,
                         parse_float=finite_fraction, parse_constant=finite_fraction)
        output = json.dumps(review(data), sort_keys=True, allow_nan=False)
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"Invalid routing input: {error}", file=sys.stderr)
        return 1
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
