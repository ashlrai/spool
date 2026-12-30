#!/usr/bin/env python3
"""Share waiting jobs over the cloud session slots of every provider. Starts nothing.

Read one JSON object from standard input, for example

    {"providers": [{"id": "a", "allowed": true, "slots": 4, "free_slots": 2,
                    "remaining": 12.5, "paid_overage": false}],
     "jobs": [{"id": "j", "providers": ["a", "b"], "priority": 2}]}

IDs are nonempty strings, unique within each list. A provider has slots in
all, and free_slots of them are free now. remaining is what is left of its
usage in a unit of your own, or null if nobody knows. paid_overage says whether
a start would be paid for beyond the plan. Priorities are whole numbers.

Jobs with a higher priority come first, and equal ones in the order given. A
job goes to that one of its providers that has the largest share of its slots
still free, then to the one with more left, then to the one named first in the
input. A provider gets no job if it is not allowed, has no free slot, has
nothing left or would be paid for beyond the plan.

Print where each job goes, in the order of placing, and why the others wait

    {"assignments": [{"job": "j", "provider": "a"}],
     "waiting": [{"id": "k", "reason": "a has no free slot, b is not in the list"}]}

Bad input gives an error, no output and exit code 2.
"""

from fractions import Fraction
import json
import math
import sys


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("a field is there twice")
    return row


def constant(name):
    raise ValueError(f"{name} is not a number")


def fields(row, what, *names):
    if not isinstance(row, dict) or row.keys() != set(names):
        raise ValueError(f"{what} has exactly these fields: {', '.join(names)}")


def name(value, what):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"the ID of {what} is a text that is not empty")
    return value


def count(value, what):
    if type(value) is not int or value < 0:
        raise ValueError(f"{what} is a whole number from 0")
    return value


def no(provider):
    """Why this provider gets no job now, or None."""
    if not provider["allowed"]:
        return "is not allowed"
    if provider["paid_overage"]:
        return "would be paid for beyond its plan"
    if provider["remaining"] == 0:
        return "has nothing left"
    return None if provider["free_slots"] else "has no free slot"


def read_providers(rows):
    if not isinstance(rows, list):
        raise ValueError("providers is a list")
    providers = {}
    for row in rows:
        fields(row, "a provider", "id", "allowed", "slots", "free_slots", "remaining", "paid_overage")
        this, left = name(row["id"], "a provider"), row["remaining"]
        if this in providers:
            raise ValueError("two providers have the same ID")
        if type(row["allowed"]) is not bool or type(row["paid_overage"]) is not bool:
            raise ValueError("allowed and paid_overage are true or false")
        if count(row["free_slots"], "free_slots") > count(row["slots"], "slots"):
            raise ValueError("a provider has more free slots than slots")
        if left is not None and (type(left) not in (int, float) or not math.isfinite(left) or left < 0):
            raise ValueError("remaining is a number from 0, or null")
        providers[this] = {**row, "place": len(providers)}
    return providers


def read_jobs(rows):
    if not isinstance(rows, list):
        raise ValueError("jobs is a list")
    seen = set()
    for row in rows:
        fields(row, "a job", "id", "providers", "priority")
        if name(row["id"], "a job") in seen:
            raise ValueError("two jobs have the same ID")
        seen.add(row["id"])
        if type(row["priority"]) is not int:
            raise ValueError("a priority is a whole number")
        if not isinstance(row["providers"], list):
            raise ValueError("providers of a job is a list")
        for one in row["providers"]:
            name(one, "a provider")
    return sorted(rows, key=lambda job: -job["priority"])


def plan(data):
    fields(data, "the input", "providers", "jobs")
    providers, assignments, waiting = read_providers(data["providers"]), [], []

    def room(provider):
        left = provider["remaining"]
        return Fraction(provider["free_slots"], provider["slots"]), -1 if left is None else left, -provider["place"]

    for job in read_jobs(data["jobs"]):
        asked = list(dict.fromkeys(job["providers"]))
        fit = [providers[one] for one in asked if one in providers and not no(providers[one])]
        if fit:
            best = max(fit, key=room)
            best["free_slots"] -= 1
            assignments.append({"job": job["id"], "provider": best["id"]})
        else:
            why = [f"{one} {no(providers[one]) if one in providers else 'is not in the list'}" for one in asked]
            waiting.append({"id": job["id"], "reason": ", ".join(why) or "it names no provider"})
    return {"assignments": assignments, "waiting": waiting}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant)
        output = json.dumps(plan(data), sort_keys=True)
    except (ValueError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
