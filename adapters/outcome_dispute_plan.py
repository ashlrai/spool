#!/usr/bin/env python3
"""Hold disputed outcome charges until the evidence resolves them. Send nothing.

Read one JSON object from standard input, for example

    {"now": 700000,
     "charges": [{"id": "c1", "user_id": "u1", "pull_request_id": 7,
                  "amount": 5, "status": "unbilled", "checks_passed": true,
                  "merged_at": 1000, "reverted_at": null}],
     "disputes": [{"id": "d1", "user_id": "u1", "charge_id": "c1"}],
     "resolutions": [{"dispute_id": "d1", "decision": "reject"}]}

IDs are integers or nonblank strings, and a charge id names one charge. An
amount is a nonnegative number. Status is unbilled, held, billed or credited;
only unbilled and held charges can be held back or released, and a credited
charge never earns a second credit. checks_passed covers the required checks.
merged_at and reverted_at are nonnegative Unix seconds or null, with a revert
no earlier than the merge. Only events through now count as evidence; what an
agent says happened is never evidence.

A dispute holds a charge only when its user_id is the charge's. Repeats of
one dispute or resolution count once; conflicting repeats are errors. A
resolution's decision is accept or reject, keyed by dispute_id.

Write one JSON object with four lists, each sorted by charge or dispute id:

    held      unbilled charges kept back while a dispute is open or recorded
              evidence cannot verify the merge: charge_id, amount, disputes
    released  charges freed to bill, every dispute rejected while recorded
              checks passed, the change merged and no revert landed:
              charge_id, amount, disputes
    credit    one entry per charge whose dispute ends for the customer, on a
              recorded revert or an accepted dispute: charge_id, amount,
              reason (reverted or accepted)
    ignored   disputes and resolutions with no effect: dispute_id and reason
              (unknown_charge, different_user or unknown_dispute)

Nothing is billed, sent or written. Malformed input writes an error to
stderr, exits 2 and leaves stdout empty.
"""

from decimal import Decimal, Inexact, localcontext
import json
from pathlib import Path
import sys

if __package__:
    from . import outcome_credit as credit
else:
    # Isolated Python omits the script directory from the import path.
    if __name__ == "__main__":
        sys.dont_write_bytecode = True
        sys.path.insert(0, str(Path(__file__).resolve().parent))
    import outcome_credit as credit

STATUSES = {"unbilled", "held", "billed", "credited"}
DECISIONS = {"accept", "reject"}


def identifier(value):
    if type(value) is not int and not (isinstance(value, str) and value.strip()):
        raise ValueError("expected an integer or nonblank ID")
    return value


def records(data, field):
    rows = data[field]
    if not isinstance(rows, list) or not all(isinstance(row, dict) for row in rows):
        raise ValueError(f"{field} must be a list of objects")
    return rows


def deduped(table, key, facts, what):
    if table.setdefault(key, facts) != facts:
        raise ValueError(f"conflicting {what} with the same id")


def charges(data):
    found = {}
    for row in records(data, "charges"):
        key = identifier(row["id"])
        charge = {"id": key, "user_id": identifier(row["user_id"]),
                  "pull_request_id": identifier(row["pull_request_id"]),
                  "amount": credit.amount(row["amount"], "amount"),
                  "status": row["status"], "checks_passed": row["checks_passed"],
                  "merged_at": row["merged_at"], "reverted_at": row["reverted_at"]}
        if charge["status"] not in STATUSES:
            raise ValueError("unknown charge status")
        if type(charge["checks_passed"]) is not bool:
            raise ValueError("checks_passed must be a boolean")
        merged, reverted = charge["merged_at"], charge["reverted_at"]
        if merged is not None:
            credit.seconds(merged, "merged_at")
        if reverted is not None:
            credit.seconds(reverted, "reverted_at")
            if merged is None or reverted < merged:
                raise ValueError("reverted_at requires a merge at or before it")
        deduped(found, key, charge, "charges")
    return found


def disputes(data):
    found = {}
    for row in records(data, "disputes"):
        dispute = {"id": identifier(row["id"]),
                   "user_id": identifier(row["user_id"]),
                   "charge_id": identifier(row["charge_id"])}
        deduped(found, dispute["id"], dispute, "disputes")
    return found


def resolutions(data):
    found = {}
    for row in records(data, "resolutions"):
        resolution = {"dispute_id": identifier(row["dispute_id"]),
                      "decision": row["decision"]}
        if resolution["decision"] not in DECISIONS:
            raise ValueError("decision must be accept or reject")
        deduped(found, resolution["dispute_id"], resolution, "resolutions")
    return found


def ordering(value):
    return isinstance(value, str), value


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    now = credit.seconds(data["now"], "now")
    charges_by_id = charges(data)
    disputes_by_id = disputes(data)
    decisions = resolutions(data)

    out = {"held": [], "released": [], "credit": [], "ignored": []}
    accepted = {}
    for dispute in sorted(disputes_by_id.values(), key=lambda d: ordering(d["id"])):
        charge = charges_by_id.get(dispute["charge_id"])
        if charge is None:
            out["ignored"].append({"dispute_id": dispute["id"], "reason": "unknown_charge"})
        elif dispute["user_id"] != charge["user_id"]:
            out["ignored"].append({"dispute_id": dispute["id"], "reason": "different_user"})
        else:
            accepted.setdefault(dispute["charge_id"], []).append(dispute["id"])
    for dispute_id in sorted(decisions, key=ordering):
        if not any(dispute_id in ids for ids in accepted.values()):
            out["ignored"].append({"dispute_id": dispute_id, "reason": "unknown_dispute"})

    for charge in sorted(charges_by_id.values(), key=lambda c: ordering(c["id"])):
        ids = accepted.get(charge["id"])
        if not ids or charge["status"] == "credited":
            continue
        merged = charge["merged_at"] is not None and charge["merged_at"] <= now
        reverted = charge["reverted_at"] is not None and charge["reverted_at"] <= now
        verified = charge["checks_passed"] and merged and not reverted
        verdicts = [decisions[d]["decision"] for d in ids if d in decisions]
        if reverted or "accept" in verdicts:
            reason = "reverted" if reverted else "accepted"
            out["credit"].append({"charge_id": charge["id"], "amount": charge["amount"],
                                  "reason": reason})
        elif charge["status"] in ("unbilled", "held"):
            entry = {"charge_id": charge["id"], "amount": charge["amount"],
                     "disputes": sorted(ids, key=ordering)}
            out["released" if len(verdicts) == len(ids) and verified else "held"].append(entry)
    return out


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=credit.unique_fields,
                          parse_float=Decimal, parse_constant=credit.invalid_constant)
        with localcontext() as context:
            context.prec = 10_000
            context.traps[Inexact] = True
            output = credit.encode(plan(data))
    except (KeyError, TypeError, ValueError, ArithmeticError, OSError, RecursionError) as error:
        print(f"Invalid outcome input: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
