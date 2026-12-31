#!/usr/bin/env python3
"""Choose which home computer stands by for the factory.

Read one JSON object from standard input:

    {"now": 100, "standby": "air", "candidates": [
        {"id": "air", "reachable": true, "signed_in_agents": 2,
         "free_memory_mb": 8000, "holds_lease": true}]}

Only a reachable candidate can be chosen. The one with more signed-in agents
goes first, then more free memory, then id. If the current standby is
reachable and holds the lease, it stays, so two computers never both run the
factory. If none is reachable, the choice is none and the hosted factory is
needed. Bad input writes a message to stderr, nothing to stdout, and exits 2.
"""

import json
import sys


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def number(value, name):
    if not isinstance(value, (int, float)):
        fail(f"{name} must be a number")
    return value


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    if not isinstance(data, dict) or not isinstance(data.get("candidates"), list):
        fail("input needs candidates")
    ready = []
    for item in data["candidates"]:
        if not isinstance(item, dict) or not isinstance(item.get("id"), str) or not item["id"]:
            fail("each candidate needs an id")
        if item.get("reachable") is True:
            ready.append(item)
    current = data.get("standby")
    held = next(
        (
            item
            for item in ready
            if item["id"] == current and item.get("holds_lease") is True
        ),
        None,
    )
    if held:
        chosen = held["id"]
        reason = "holds the lease"
    elif not ready:
        chosen = None
        reason = "hosted factory needed"
    else:
        ready.sort(
            key=lambda item: (
                -number(item.get("signed_in_agents"), "signed_in_agents"),
                -number(item.get("free_memory_mb"), "free_memory_mb"),
                item["id"],
            )
        )
        chosen = ready[0]["id"]
        reason = "most signed-in agents"
    json.dump({"standby": chosen, "reason": reason}, sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
