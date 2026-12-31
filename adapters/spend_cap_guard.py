#!/usr/bin/env python3
"""Say whether the hosted factory may dispatch one more unit under a spend cap.

    {"cap": 10, "overage_owed": 9, "credit_left": 0, "next_unit_cost": 2,
     "own_compute": false}

Work on the person's own computer or included subscription is always allowed
and is not counted. Hosted dispatch is allowed while overage owed plus the
next unit, after credit, stays at or under the cap. The answer never raises
the cap.

Output: `{"allowed": true, "cap": 10}` or
`{"allowed": false, "reason": "spend_cap", "cap": 10}`.

Malformed input writes a message on stderr, exits 2, and prints nothing.
"""

from decimal import Decimal, InvalidOperation
import json
import sys


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def money(value, name):
    try:
        amount = Decimal(str(value))
    except (InvalidOperation, ValueError):
        fail(f"{name} is not a number")
    if not amount.is_finite() or amount < 0:
        fail(f"{name} is not a usable amount")
    return amount


def decide(data):
    if not isinstance(data, dict):
        fail("input is not an object")
    for key in ("cap", "overage_owed", "credit_left", "next_unit_cost", "own_compute"):
        if key not in data:
            fail(f"missing {key}")
    cap = money(data["cap"], "cap")
    shown = int(cap) if cap == cap.to_integral() else float(cap)
    if data["own_compute"] is True:
        return {"allowed": True, "cap": shown}
    if data["own_compute"] is not False:
        fail("own_compute must be true or false")
    owed = money(data["overage_owed"], "overage_owed")
    credit = money(data["credit_left"], "credit_left")
    nxt = money(data["next_unit_cost"], "next_unit_cost")
    after = owed + nxt - credit
    if after < 0:
        after = Decimal(0)
    allowed = after <= cap
    out = {"allowed": allowed, "cap": shown}
    if not allowed:
        out["reason"] = "spend_cap"
    return out


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(decide(data), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
