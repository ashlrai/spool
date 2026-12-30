#!/usr/bin/env python3
"""Draft issues for repeated failures. Read one JSON object from standard input.

    {"now": 100000,
     "failures": [{"check": "build", "fingerprint": "timeout", "at": 96000,
                   "repaired": false, "message": "optional text"}],
     "existing": [{"state": "open", "body": "issue text"}]}

Times are nonnegative whole Unix seconds. Both ends of the past 24 hours
count. Check and fingerprint must each match [A-Za-z0-9_.-]{1,80}. The
optional message is ignored. Issue states are open or closed, ignoring case.

Print {"drafts": [...]} in order of the second failure, then marker. Each
draft has a title, body, labels, marker and overdue flag. Nothing is posted.
"""

from collections import defaultdict
import json
import re
import sys


HOUR = 3600
IDENTIFIER = r"[A-Za-z0-9_.-]{1,80}"
# A colon cannot occur in either identifier, so distinct pairs stay distinct.
MARKER = "<!-- spool-repeated-failure:{}:{} -->"
MARKERS = re.compile(MARKER.format(f"({IDENTIFIER})", f"({IDENTIFIER})"))


def seconds(value, field):
    if type(value) is not int or value < 0:
        raise ValueError(f"{field} must be nonnegative whole Unix seconds")
    return value


def open_pairs(existing):
    pairs = set()
    for issue in existing:
        if not isinstance(issue, dict) or not isinstance(issue.get("body"), str):
            raise ValueError("each existing issue needs a text body")
        state = issue.get("state")
        if not isinstance(state, str) or state.lower() not in ("open", "closed"):
            raise ValueError("issue state must be open or closed")
        if state.lower() == "open":
            pairs.update(MARKERS.findall(issue["body"]))
    return pairs


def drafts(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object with now, failures and existing")
    now = seconds(data.get("now"), "now")
    if not isinstance(data.get("failures"), list) or not isinstance(data.get("existing"), list):
        raise ValueError("failures and existing must be arrays")
    opened = open_pairs(data["existing"])
    groups = defaultdict(list)
    for failure in data["failures"]:
        if not isinstance(failure, dict):
            raise ValueError("each failure must be an object")
        for field in ("check", "fingerprint"):
            value = failure.get(field)
            if not isinstance(value, str) or not re.fullmatch(IDENTIFIER, value):
                raise ValueError(f"{field} must match {IDENTIFIER}")
        at = seconds(failure.get("at"), "at")
        if not isinstance(failure.get("repaired"), bool):
            raise ValueError("repaired must be a boolean")
        if not isinstance(failure.get("message", ""), str):
            raise ValueError("message must be text")
        pair = failure["check"], failure["fingerprint"]
        if not failure["repaired"] and 0 <= now - at <= 24 * HOUR and pair not in opened:
            groups[pair].append(at)

    ordered = []
    for (check, fingerprint), times in groups.items():
        if len(times) < 2:
            continue
        times.sort()
        marker = MARKER.format(check, fingerprint)
        draft = {
            "title": f"Repair {check} ({fingerprint})",
            "body": (f"Check `{check}`\n\nFingerprint `{fingerprint}`\n\nFailures {len(times)}\n\n"
                     f"First {times[0]}\n\nLast {times[-1]}\n\n{marker}"),
            "labels": ["agent ready"],
            "marker": marker,
            "overdue": now - times[1] >= HOUR,
        }
        ordered.append((times[1], marker, draft))
    return [draft for _, _, draft in sorted(ordered)]


def unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def reject_constant(value):
    raise ValueError("invalid JSON number")


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          object_pairs_hook=unique_fields, parse_constant=reject_constant)
    except (ValueError, RecursionError):
        sys.exit("Invalid JSON input")
    try:
        result = drafts(data)
    except ValueError as error:
        sys.exit(f"Invalid input ({error})")
    print(json.dumps({"drafts": result}, sort_keys=True))


if __name__ == "__main__":
    main()
