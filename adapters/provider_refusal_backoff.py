#!/usr/bin/env python3
"""Say when each provider can be tried again after it refused. No provider is contacted.

Read one JSON object from standard input, for example

    {"now": 100,
     "providers": [{"id": "a", "events": [
         {"at": 40, "kind": "success"},
         {"at": 90, "kind": "rate_limit", "retry_after": 20},
         {"at": 95, "kind": "quota", "resets_at": 4000}]}]}

IDs are nonempty strings that do not repeat. Events are in time order, none after now.
A kind is "rate_limit", "quota", "auth", "other" or "success". Times are in seconds on
the same clock, and retry_after is in seconds from its event. That and resets_at can be
null or left out.

Print one row for each provider, in input order, with exactly one of these:

    {"id": "a", "ready": true}         it can be tried now
    {"id": "a", "retry_at": 4000}      not before then
    {"id": "a", "needs_owner": true}   it refused the sign-in, so trying again is no use

Only refusals since the last success count. A provider waits until the time it named last,
in retry_after or resets_at. When its last refusal named none, it also waits 30 seconds,
doubled for each refusal in a row, up to 15 minutes. Input that cannot be read ends with
exit code 2, a message on standard error and nothing on standard output.
"""

import json
import math
import sys

KINDS = ("rate_limit", "quota", "auth", "other", "success")
FIRST, MOST = 30, 15 * 60


def invalid(value):
    raise ValueError(f"{value} is not a JSON number")


def rows(value, path):
    if not isinstance(value, list) or not all(isinstance(row, dict) for row in value):
        raise ValueError(f"{path} must be a list of objects")
    return value


def number(row, key, path, optional=False):
    value = row.get(key)
    if optional and value is None:
        return None
    if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
        raise ValueError(f"{path}{key} must be a number from 0")
    return value


def answer(events, now, path):
    """What the events of one provider come to."""
    before, refusals, signed_out, named, until = 0, 0, False, 0, 0
    for index, event in enumerate(rows(events, path)):
        where = f"{path}[{index}]."
        at = number(event, "at", where)
        if not before <= at <= now:
            raise ValueError(f"{where}at must not be before the last event or after now")
        before = at
        if event.get("kind") not in KINDS:
            raise ValueError(f"{where}kind must be one of {', '.join(KINDS)}")
        after = number(event, "retry_after", where, optional=True)
        reset = number(event, "resets_at", where, optional=True)
        if event["kind"] == "success":
            refusals, signed_out, named, until = 0, False, 0, 0
            continue
        refusals += 1
        # A call that was still on its way can end after this one. Only a success clears it.
        signed_out |= event["kind"] == "auth"
        if event["kind"] == "quota" and reset is not None and reset > at:
            named = until = reset
        elif after is not None:
            named = until = at + after
        else:
            # Few doublings reach the longest wait, however many refusals there were.
            until = max(named, at + min(FIRST * 2 ** min(refusals - 1, 10), MOST))
    if signed_out:
        return {"needs_owner": True}
    return {"retry_at": until} if until > now else {"ready": True}


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object with now and providers")
    now, seen, found = number(data, "now", ""), set(), []
    for index, provider in enumerate(rows(data.get("providers"), "providers")):
        path, name = f"providers[{index}]", provider.get("id")
        if not isinstance(name, str) or not name.strip():
            raise ValueError(f"{path} needs a nonempty string id")
        if name in seen:
            raise ValueError(f"{path} repeats an id")
        seen.add(name)
        found.append({"id": name, **answer(provider.get("events"), now, f"{path}.events")})
    return {"providers": found}


def main():
    try:
        text = sys.stdin.buffer.read().decode("utf-8")
        found = json.dumps(plan(json.loads(text, parse_constant=invalid)), allow_nan=False)
    except (ValueError, OverflowError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(found)
    return 0


if __name__ == "__main__":
    sys.exit(main())
