#!/usr/bin/env python3
"""Bisect a failed merge batch. Nothing is checked or merged.

Read one JSON object from standard input, for example

    {"failed": ["a", "b", "c", "d"],
     "results": [{"members": ["a", "b"], "passed": true}]}

failed is the batch that failed, in order. Each change ID is a nonblank
string or an integer, and IDs in that batch are unique. results lists earlier
batch outcomes. Each item has members, a nonempty list of IDs, and passed, a
boolean. The same members may appear more than once only when every copy
agrees on passed.

Split failed into two halves and propose both. An odd batch puts the larger
half first. A half whose members already passed, in that order, is left out.
A failed batch of one names that change as the cause and proposes nothing.

Print the next batches and any causes found

    {"batches": [["c", "d"]], "causes": []}
"""

import json
import sys


def unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def invalid_number(value):
    raise ValueError(f"invalid JSON number {value}")


def change_id(value, field):
    if type(value) is int or (isinstance(value, str) and value.strip()):
        return value
    raise ValueError(f"{field} must be a nonblank string or integer")


def members(values, field, allow_empty=False):
    if not isinstance(values, list):
        raise ValueError(f"{field} must be a list")
    if not values and not allow_empty:
        raise ValueError(f"{field} must not be empty")
    ids = [change_id(value, f"{field}[{i}]") for i, value in enumerate(values)]
    return ids


def earlier(results):
    if not isinstance(results, list):
        raise ValueError("results must be a list")
    known = {}
    for i, row in enumerate(results):
        if not isinstance(row, dict):
            raise ValueError(f"results[{i}] must be an object")
        batch = tuple(members(row.get("members"), f"results[{i}].members"))
        passed = row.get("passed")
        if type(passed) is not bool:
            raise ValueError(f"results[{i}].passed must be a boolean")
        previous = known.get(batch)
        if previous is not None and previous != passed:
            raise ValueError(f"results[{i}] disagrees with an earlier result")
        known[batch] = passed
    return known


def halves(batch):
    # Odd length: the extra change stays with the first half.
    cut = (len(batch) + 1) // 2
    return batch[:cut], batch[cut:]


def plan(request):
    if not isinstance(request, dict):
        raise ValueError("expected a JSON object")
    failed = members(request.get("failed"), "failed")
    if len(failed) != len(set(failed)):
        raise ValueError("failed IDs must be unique")
    known = earlier(request.get("results"))
    if len(failed) == 1:
        return {"batches": [], "causes": failed}
    batches = []
    for half in halves(failed):
        if known.get(tuple(half)) is True:
            continue
        batches.append(half)
    return {"batches": batches, "causes": []}


def main():
    try:
        request = json.load(sys.stdin.buffer, object_pairs_hook=unique_fields,
                            parse_constant=invalid_number)
        result = plan(request)
    except (ValueError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
