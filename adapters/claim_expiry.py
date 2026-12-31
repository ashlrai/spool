#!/usr/bin/env python3
"""Find issues that somebody claimed and nobody works on.

Read one JSON object from standard input, for example

    {"now": 9000, "max_age": 3600,
     "issues": [{"number": 7, "state": "open", "labels": ["agent ready"],
                 "comments": [{"body": "Taking this.", "at": 1000, "by": "ada"}]}],
     "pull_requests": [{"state": "merged", "issues": [6]}],
     "branches": [{"name": "ada/7-start", "pushed_at": 900}]}

Times are in seconds on the same clock. max_age is optional and is an hour
without it. A comment that begins with "Taking this" is a claim, and the
latest one of an issue counts. States of a pull request are open, merged or
closed, and "issues" holds the numbers it names. Other fields are ignored.

An open issue is stale when its claim is older than max_age, no open or merged
pull request names it, and no branch with its number in the name was pushed
since the claim. Print the stale issues, oldest claim first

    {"stale": [{"number": 7, "claimed_at": 1000, "claimed_by": "ada"}]}

Nothing is posted. Bad input gives an error, no output and exit code 2.
"""

import json
import math
import re
import sys

HOUR = 3600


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


def time(row, name, what):
    value = field(row, name, (int, float), what)
    if not math.isfinite(value) or value < 0:
        raise ValueError(f"{name} of {what} is not a time")
    return value


def number(value):
    if type(value) is not int or value < 1:
        raise ValueError("the number of an issue is a whole number from 1")
    return value


def state(row, known, what):
    value = field(row, "state", str, what)
    if value not in known:
        raise ValueError(f"state of {what} is one of {', '.join(known)}")
    return value


def claim(issue, now):
    """When this issue was last claimed and by whom, or None."""
    claims = []
    for comment in field(issue, "comments", list, "an issue"):
        body, at = field(comment, "body", str, "a comment"), time(comment, "at", "a comment")
        by = field(comment, "by", str, "a comment")
        if at > now:
            raise ValueError("a comment is later than now")
        if body.startswith("Taking this"):
            claims.append((at, by))
    return max(claims, key=lambda one: one[0], default=None)


def report(data):
    now = time(data, "now", "the input")
    max_age = time(data, "max_age", "the input") if "max_age" in data else HOUR
    named = set()
    for pull in field(data, "pull_requests", list, "the input"):
        issues = [number(one) for one in field(pull, "issues", list, "a pull request")]
        if state(pull, ("open", "merged", "closed"), "a pull request") != "closed":
            named.update(issues)
    pushed = [(field(branch, "name", str, "a branch"), time(branch, "pushed_at", "a branch"))
              for branch in field(data, "branches", list, "the input")]
    seen, stale = set(), []
    for issue in field(data, "issues", list, "the input"):
        this = number(field(issue, "number", int, "an issue"))
        if this in seen:
            raise ValueError(f"issue {this} is there twice")
        seen.add(this)
        is_open, claimed = state(issue, ("open", "closed"), "an issue") == "open", claim(issue, now)
        if not is_open or not claimed or this in named or now - claimed[0] <= max_age:
            continue
        # 7 is not in the name `ada/17-start`.
        own = re.compile(rf"(?<!\d){this}(?!\d)")
        if not any(at >= claimed[0] and own.search(name) for name, at in pushed):
            stale.append({"number": this, "claimed_at": claimed[0], "claimed_by": claimed[1]})
    return {"stale": sorted(stale, key=lambda row: (row["claimed_at"], row["number"]))}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant)
        output = json.dumps(report(data), sort_keys=True)
    except (ValueError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
