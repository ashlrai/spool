#!/usr/bin/env python3
"""Say how a checkout stands for the customer who comes back from it.

Read one JSON object from standard input, for example

    {"now": 1772100000, "user_id": "u1",
     "checkout": {"id": "c1", "user_id": "u1", "plan": "pro", "credit_pack_usd": null,
                  "created": 1772099900, "browser": "success", "provider": "complete"},
     "entitlement": {"user_id": "u1", "plan": "pro", "status": "active"},
     "payments": [{"checkout_id": "c1", "user_id": "u1", "kind": "plan", "status": "confirmed"}]}

"user_id" is who is signed in. "checkout" and "entitlement" can be null. A
checkout is for a plan or for a credit pack, and the other one is null. "browser"
is how the customer came back: "success", "canceled" or null for not yet.
"provider" is what the payment provider says: "open", "complete", "failed",
"canceled" or "expired". A payment that the server confirmed is of the kind
"plan", or of the kind "credit" with its "amount_usd". Its "status" is
"confirmed", or another word for one that is not. Times are Unix seconds.

Print

    {"status": "confirmed", "checkout_id": "c1", "plan": "pro",
     "credit_pack_usd": null, "check_again": false}

"confirmed" needs a confirmed payment for this checkout and this customer. For a
plan the entitlement has to be active with that plan too. A browser that says
"success" proves nothing, because everybody can open that address. "failed" and
"canceled" are the other ends. Anything else is "waiting", and after 15 minutes
"delayed". Then "check_again" asks the server to look at the provider once more.

A checkout that is not there or belongs to somebody else is {"status":
"not_found"} and nothing else. This view gives nobody a plan and starts nothing.
Bad input gives an error, no output and exit code 2.
"""

import json
import sys

# From then on it takes longer than it should.
LATE = 15 * 60
BROWSER = ("success", "canceled")
PROVIDER = ("open", "complete", "failed", "canceled", "expired")
ENTITLEMENT = ("none", "active", "past_due", "canceled")


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("a field is there twice")
    return row


def constant(name):
    raise ValueError(f"{name} is not a number")


def field(row, name, kind, what, none=False):
    """This field of a record, if it is of this kind. With `none`, it can also be null."""
    if not isinstance(row, dict) or name not in row:
        raise ValueError(f"{what} needs {name}")
    value = row[name]
    if none and value is None:
        return None
    if not isinstance(value, kind) or (isinstance(value, bool) and kind is not bool):
        raise ValueError(f"{name} of {what} is not valid")
    if kind is str and not value.strip() or kind is int and value < 0:
        raise ValueError(f"{name} of {what} is not valid")
    return value


def word(row, name, words, what, none=False):
    value = field(row, name, str, what, none)
    if value is not None and value not in words:
        raise ValueError(f"{name} of {what} is not known")
    return value


def view(data):
    now, who = field(data, "now", int, "the input"), field(data, "user_id", str, "the input")
    checkout = field(data, "checkout", dict, "the input", none=True)
    entitlement = field(data, "entitlement", dict, "the input", none=True)
    has = None
    if entitlement is not None:
        what = "the entitlement"
        owner, plan = field(entitlement, "user_id", str, what), field(entitlement, "plan", str, what, none=True)
        if word(entitlement, "status", ENTITLEMENT, what) == "active" and owner == who:
            has = plan
    paid = set()
    for payment in field(data, "payments", list, "the input"):
        what = "a payment"
        key = field(payment, "checkout_id", str, what), field(payment, "user_id", str, what)
        kind = word(payment, "kind", ("plan", "credit"), what)
        amount = field(payment, "amount_usd", int, what) if kind == "credit" else None
        if field(payment, "status", str, what) == "confirmed":
            paid.add((*key, kind, amount))
    if checkout is None:
        return {"status": "not_found"}

    what = "the checkout"
    name, owner = field(checkout, "id", str, what), field(checkout, "user_id", str, what)
    plan, credit = field(checkout, "plan", str, what, none=True), field(checkout, "credit_pack_usd", int, what, none=True)
    created = field(checkout, "created", int, what)
    browser = word(checkout, "browser", BROWSER, what, none=True)
    provider = word(checkout, "provider", PROVIDER, what)
    if (plan is None) == (credit is None) or created > now:
        raise ValueError("the checkout is not valid")
    if owner != who:
        return {"status": "not_found"}

    if plan is not None:
        done = (name, who, "plan", None) in paid and has == plan
    else:
        done = (name, who, "credit", credit) in paid
    if done:
        status = "confirmed"
    elif provider == "failed":
        status = "failed"
    elif provider in ("canceled", "expired") or browser == "canceled" and provider == "open":
        status = "canceled"
    else:
        status = "delayed" if now - created >= LATE else "waiting"
    return {"status": status, "checkout_id": name, "plan": plan, "credit_pack_usd": credit, "check_again": status == "delayed"}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant)
        output = json.dumps(view(data))
    except (ValueError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
