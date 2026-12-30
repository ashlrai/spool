#!/usr/bin/env python3
"""Compare the usage that Spool Cloud recorded with what Stripe has, before an invoice is final.

Read one JSON object from standard input, for example

    {"tolerance": {"agent_run": 0, "hosted_factory_hour": 0.01},
     "local": [{"user_id": "usr_1", "meter": "agent_run", "period": "2026-12", "sequence": 1, "quantity": 3}],
     "external": [{"user_id": "usr_1", "meter": "agent_run", "period": "2026-12", "sequence": 1, "quantity": 3}]}

Two records are the same if user_id, meter, period and sequence are. "tolerance"
is how far their quantities may lie apart. A meter that it does not name has
none. An amount like 0.1 is taken as it is written.

Print, each list by user, meter, period and sequence,

    retry    recorded here and missing there. It is safe to send again with the
             same "key", because a flush with a key that arrived counts once
    review   for a person to decide: "quantity" where the two differ too much,
             "duplicate" where Stripe has a record more than once
    unknown  Stripe has it, and nothing here says why
    matched  how many are the same

Nothing is sent, and nothing at Stripe is ever proposed to be taken away. Bad
input gives an error, no output and exit code 2.
"""

from decimal import Decimal
import json
import sys

NAME = ("user_id", "meter", "period", "sequence")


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
    if not isinstance(value, kind) or isinstance(value, bool):
        raise ValueError(f"{name} of {what} is not valid")
    return value


def amount(row, name, what):
    value = field(row, name, (int, Decimal), what)
    if value < 0:
        raise ValueError(f"{name} of {what} is not valid")
    return value


def records(data, name):
    """The quantities of each record, by what makes it the same as another."""
    found = {}
    for row in field(data, name, list, "the input"):
        what = f"a record of {name}"
        key = tuple(field(row, part, str, what) for part in NAME[:3]) + (field(row, "sequence", int, what),)
        if not all(key[:3]) or key[3] < 0:
            raise ValueError(f"{what} is not valid")
        found.setdefault(key, []).append(amount(row, "quantity", what))
    return found


def reconcile(data):
    tolerance = field(data, "tolerance", dict, "the input")
    allowed = {meter: amount(tolerance, meter, "the tolerance") for meter in tolerance}
    local, external = records(data, "local"), records(data, "external")
    if any(len(quantities) > 1 for quantities in local.values()):
        raise ValueError("a record of local is there twice")
    out = {"retry": [], "review": [], "unknown": [], "matched": 0}
    for key in sorted({*local, *external}):
        row, there = dict(zip(NAME, key)), external.get(key, [])
        here = local[key][0] if key in local else None
        if not there:
            out["retry"].append({**row, "quantity": here, "key": json.dumps(key, separators=(",", ":"), ensure_ascii=False)})
        elif len(there) > 1:
            out["review"].append({**row, "reason": "duplicate", "local": here, "external": there})
        elif here is None:
            out["unknown"].append({**row, "quantity": there[0]})
        elif abs(there[0] - here) > allowed.get(row["meter"], 0):
            out["review"].append({**row, "reason": "quantity", "local": here, "external": there})
        else:
            out["matched"] += 1
    return out


def plain(value):
    return int(value) if value == value.to_integral_value() else float(value)


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant, parse_float=Decimal)
        output = json.dumps(reconcile(data), default=plain)
    except (ValueError, ArithmeticError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
