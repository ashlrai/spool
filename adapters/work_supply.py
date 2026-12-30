#!/usr/bin/env python3
"""Count the issues for agents that are free to take, so that more are written in time.

Read one JSON object from standard input, for example

    {"now": 100000,
     "issues": [{"number": 7, "state": "open", "labels": ["agent ready"],
                 "body": "Blocked on #6.",
                 "comments": [{"body": "Taking this.", "at": 99000}]}],
     "pull_requests": [{"state": "open", "issues": [5]}]}

Times are in seconds on the same clock. States of a pull request are open,
merged or closed, and "issues" holds the numbers it names. A body may be null.
Other fields are ignored, so the input of claim_expiry.py works here too once
its issues have a body.

Only open issues with the label "agent ready" count, each once, as the first
of these that holds:

    has_pr   an open pull request names it
    blocked  its body or a comment says "blocked on #6" or "blocked by #6",
             and that issue is in the input and open
    claimed  a comment of the last day begins with "Taking this"
    free     none of these

Print the counts and the numbers of the free issues

    {"blocked": 0, "claimed": 1, "free": 0, "free_issues": [], "has_pr": 0}

Nothing is posted. Bad input gives an error, no output and exit code 2.
"""

import json
import math
import re
import sys

DAY = 86400
LABEL = "agent ready"
# An issue by its number or its address. "Blocked on #6 and #8" names two, and a sentence
# that says it is not blocked, or no longer, names none.
ISSUE = r"(?:issue |#|https://github\.com/[\w.-]+/[\w.-]+/issues/)(\d+)\b"
BLOCKED = re.compile(rf"(?<!\bnot )(?<!\blonger )\bblocked (?:on|by):? {ISSUE}(?:(?:,|,? and|,? or) {ISSUE})*", re.I)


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


def blockers(text):
    """The issues that this text says it is blocked on."""
    for found in BLOCKED.finditer(text):
        yield from (int(one) for one in re.findall(ISSUE, found[0], re.I))


def report(data):
    now = time(data, "now", "the input")
    named = set()
    for pull in field(data, "pull_requests", list, "the input"):
        issues = [number(one) for one in field(pull, "issues", list, "a pull request")]
        if state(pull, ("open", "merged", "closed"), "a pull request") == "open":
            named.update(issues)
    all_open, ready = set(), []
    seen = set()
    for issue in field(data, "issues", list, "the input"):
        this = number(field(issue, "number", int, "an issue"))
        if this in seen:
            raise ValueError(f"issue {this} is there twice")
        seen.add(this)
        labels = field(issue, "labels", list, "an issue")
        if not all(isinstance(label, str) for label in labels):
            raise ValueError("a label is a text")
        texts, claims = [field(issue, "body", (str, type(None)), "an issue") or ""], []
        for comment in field(issue, "comments", list, "an issue"):
            text, at = field(comment, "body", str, "a comment"), time(comment, "at", "a comment")
            if at > now:
                raise ValueError("a comment is later than now")
            texts.append(text)
            if text.startswith("Taking this"):
                claims.append(at)
        if state(issue, ("open", "closed"), "an issue") == "open":
            all_open.add(this)
            if LABEL in labels:
                ready.append((this, texts, claims))
    groups = {"blocked": [], "claimed": [], "free": [], "has_pr": []}
    for this, texts, claims in sorted(ready):
        waits_for = {one for text in texts for one in blockers(text)} - {this}
        groups["has_pr" if this in named else "blocked" if waits_for & all_open else
               "claimed" if any(now - at <= DAY for at in claims) else "free"].append(this)
    return {**{name: len(issues) for name, issues in groups.items()}, "free_issues": groups["free"]}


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
