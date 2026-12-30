#!/usr/bin/env python3
"""Report verified outcomes and credits without charging anything.

Read one JSON object from standard input, for example

    {"now": 2000, "revert_window_seconds": 604800, "price": 5, "monthly_cap": 50,
     "pull_requests": [{"id": 7, "merged_at": 1000, "checks_passed": true,
                        "reverted_at": 1060, "billed": true}]}

Times are nonnegative Unix seconds (integers), with null for no merge or
revert. Only events through now count. The window includes its last second
and defaults to seven days. The optional billed flag records prior billing
and defaults to false. IDs are integers or nonblank strings. Repeats with
the same facts count once. Price and cap are nonnegative in the same units.

Write JSON with verified_outcome (count), credit_owed (total) and outcomes
in first-seen order. Each id has counted, over_cap and credit_owed. A timely
revert cancels a checked merge and earns one price if previously billed.
Counted merges use the cap in merge order within each UTC calendar month,
breaking ties by input order. Those past the cap still count. Both charged
and billing.outcome are always false.
"""

from collections import Counter
from datetime import datetime, timezone
from decimal import Decimal, Inexact, localcontext
import json
import sys


def unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def invalid_constant(value):
    raise ValueError(f"{value} is not a JSON number")


def seconds(value, field):
    if type(value) is not int or value < 0:
        raise ValueError(f"{field} must be a nonnegative integer")
    return value


def amount(value, field):
    if type(value) not in (int, Decimal) or value < 0:
        raise ValueError(f"{field} must be a nonnegative amount")
    return value


def pull_requests(rows):
    if not isinstance(rows, list):
        raise ValueError("pull_requests must be a list")
    seen = {}
    for row in rows:
        if not isinstance(row, dict):
            raise ValueError("each pull request must be an object")
        key = row["id"]
        if type(key) is not int and not (isinstance(key, str) and key.strip()):
            raise ValueError("id must be an integer or a nonblank string")
        merged, reverted = row["merged_at"], row["reverted_at"]
        if merged is not None:
            seconds(merged, "merged_at")
        if reverted is not None:
            seconds(reverted, "reverted_at")
            if merged is None or reverted < merged:
                raise ValueError("reverted_at requires a merge at or before it")
        passed, billed = row["checks_passed"], row.get("billed", False)
        if type(passed) is not bool or type(billed) is not bool:
            raise ValueError("checks_passed and billed must be booleans")
        facts = merged, passed, reverted, billed
        if seen.setdefault(key, facts) != facts:
            raise ValueError("conflicting records for the same id")
    return seen


def report(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    now = seconds(data["now"], "now")
    window = seconds(data.get("revert_window_seconds", 604_800), "revert_window_seconds")
    price = amount(data["price"], "price")
    cap = amount(data["monthly_cap"], "monthly_cap")
    requests = pull_requests(data["pull_requests"])

    outcomes, counted = [], []
    credits = 0
    for key, (merged, passed, reverted, billed) in requests.items():
        verified = passed and merged is not None and merged <= now
        undone = verified and reverted is not None and reverted <= min(now, merged + window)
        credit = undone and billed
        credits += credit
        outcome = dict(id=key, counted=verified and not undone, over_cap=False,
                       credit_owed=price if credit else 0)
        outcomes.append(outcome)
        if outcome["counted"]:
            counted.append((merged, outcome))

    # Apply the cap after cancellations so a reverted merge leaves room for another.
    used = Counter()
    for merged, outcome in sorted(counted, key=lambda item: item[0]):
        date = datetime.fromtimestamp(merged, timezone.utc)
        month = date.year, date.month
        used[month] += 1
        outcome["over_cap"] = used[month] * price > cap

    return dict(verified_outcome=len(counted), credit_owed=credits * price,
                outcomes=outcomes, charged=False, billing={"outcome": False})


def encode(value):
    # Keep decimal amounts as JSON numbers without rounding them through float.
    if isinstance(value, Decimal):
        return str(value)
    if isinstance(value, list):
        return "[" + ",".join(map(encode, value)) + "]"
    if isinstance(value, dict):
        fields = (json.dumps(k) + ":" + encode(v) for k, v in value.items())
        return "{" + ",".join(fields) + "}"
    return json.dumps(value)


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=unique_fields,
                          parse_float=Decimal, parse_constant=invalid_constant)
        with localcontext() as context:
            context.prec = 10_000
            context.traps[Inexact] = True
            output = encode(report(data))
    except (KeyError, ValueError, ArithmeticError, OSError, RecursionError) as error:
        print(f"Invalid outcome input: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
