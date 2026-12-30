#!/usr/bin/env python3
"""Say what a customer has to do next until their first job runs in the cloud.

Read one JSON object from standard input, for example

    {"user_id": "usr_1", "session": true,
     "entitlement": {"user_id": "usr_1", "plan": "pro", "status": "active"},
     "checkout": {"user_id": "usr_1", "returned": true, "confirmed": false},
     "github": [{"user_id": "usr_1", "installed": true, "selected_repos": 2}],
     "factories": [{"user_id": "usr_1", "factory_id": "f1"}],
     "computers": [{"user_id": "usr_1", "computer_id": "mac"}],
     "spend_left_usd": 10}

"session" is whether the server found a valid one. "entitlement" and "checkout"
may be null. "returned" says that the browser came back from paying, and
"confirmed" that the server heard so from Stripe. Only "confirmed" and the
entitlement count, because a browser can claim anything. "spend_left_usd" is
what the plan still includes or the person still allows, or null for no limit.
Other fields are ignored, and so is every record of another user.

"next" is the first of these that is not done:

    sign_in              there is no valid session
    choose_plan          no plan with a hosted factory is active
    waiting_for_payment  the same, but a payment waits for the word of Stripe
    choose_repositories  the GitHub App may read no repository yet
    create_factory       no factory is linked or created
    start_job            all of it is done

Print what is done, that step and a sentence for the customer, such as

    {"completed": ["sign_in"], "next": "waiting_for_payment",
     "explanation": "Your payment is not confirmed yet. ..."}

Nothing is changed or sent. Bad input gives an error, no output and exit code 2.
"""

import json
import math
import sys

ACTIVE = ("active", "trialing")
# A plan without a hosted factory, or none.
FREE = ("", "local")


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
    if not isinstance(value, kind) or (isinstance(value, bool) and kind is not bool):
        raise ValueError(f"{name} of {what} is not valid")
    return value


def of_user(user, records, what):
    """Only the records of this user. Not even a mistake in another one's is told."""
    for row in records:
        if field(row, "user_id", str, what) == user:
            yield row


def state(data):
    user = field(data, "user_id", (str, type(None)), "the input")
    session = field(data, "session", bool, "the input")
    entitlement, checkout = (next(of_user(user, [row] if row is not None else [], name), None) for name, row in (
        (name, field(data, name, (dict, type(None)), "the input")) for name in ("entitlement", "checkout")))
    plan = field(entitlement, "plan", str, "the entitlement") if entitlement else ""
    status = field(entitlement, "status", str, "the entitlement") if entitlement else "none"
    paying = bool(checkout) and field(checkout, "returned", bool, "the checkout") and not field(checkout, "confirmed", bool, "the checkout")
    repositories = 0
    for row in of_user(user, field(data, "github", list, "the input"), "an installation"):
        count = field(row, "selected_repos", int, "an installation")
        if count < 0:
            raise ValueError("selected_repos of an installation is not valid")
        repositories += count if field(row, "installed", bool, "an installation") else 0
    factories = list(of_user(user, field(data, "factories", list, "the input"), "a factory"))
    computers = list(of_user(user, field(data, "computers", list, "the input"), "a computer"))
    left = field(data, "spend_left_usd", (int, float, type(None)), "the input")
    if left is not None and (not math.isfinite(left) or left < 0):
        raise ValueError("spend_left_usd of the input is not valid")
    if session and not user:
        raise ValueError("a session needs a user_id")

    has_plan = status in ACTIVE and plan not in FREE
    if has_plan:
        choose = None
    elif paying:
        choose = ("waiting_for_payment", "Your payment is not confirmed yet. This usually takes a minute, and you need not pay again.")
    elif status == "past_due":
        choose = ("choose_plan", "Your last payment failed. Renew it under Manage billing, then your plan goes on.")
    else:
        choose = ("choose_plan", "Choose a plan with a hosted factory. It keeps working when your computer is off.")
    if computers:
        runs = "It can run on your own computers" + (" and in the cloud." if left != 0 else ". Nothing is left to spend in the cloud.")
    else:
        runs = "It runs in the cloud, so you need no computer of your own." if left != 0 else (
            "Nothing is left to spend in the cloud, so raise your limit or connect a computer of your own first.")
    steps = (
        ("sign_in", session, ("sign_in", "Sign in with GitHub to begin.")),
        ("choose_plan", has_plan, choose),
        ("choose_repositories", repositories > 0, ("choose_repositories", "Install the GitHub App and choose at least one repository that Spool may work on.")),
        ("create_factory", bool(factories), ("create_factory", "Create a hosted factory, or link the one on your computer. You need no computer for a hosted one.")),
    )
    completed = []
    for name, done, step in steps:
        if not done:
            return {"completed": completed, "next": step[0], "explanation": step[1]}
        completed.append(name)
    return {"completed": completed, "next": "start_job", "explanation": f"Everything is ready for your first job. {runs}"}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant)
        output = json.dumps(state(data))
    except (ValueError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
