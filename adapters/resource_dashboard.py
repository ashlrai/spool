#!/usr/bin/env python3
"""Build the rows of the cloud resource dashboard.

Read one JSON object from standard input:

    {"now": 1000, "resources": [
        {"id": "mac", "name": "Air", "kind": "computer",
         "last_seen": 990, "remaining": 3, "resets_at": 2000, "job": "j1"}]}

Write JSON rows sorted by kind, then name, then id. A resource seen within
60 seconds is `answered`. An older one is `silent`. One never seen is
`unknown`. Missing remaining stays `unknown`, not zero. Fields whose names
look like a token, key, secret, cookie, password or ciphertext are dropped.
Bad input writes a message to stderr, nothing to stdout, and exits 2.
"""

import json
import sys

SECRET = ("token", "key", "secret", "cookie", "password", "ciphertext")
KEEP = ("id", "name", "kind", "last_seen", "remaining", "resets_at", "job", "state")


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def secret(name):
    lowered = name.lower()
    return any(part in lowered for part in SECRET)


def state(now, seen):
    if seen is None:
        return "unknown"
    if not isinstance(seen, (int, float)):
        fail("last_seen must be a number")
    return "answered" if now - seen <= 60 else "silent"


def row(now, item):
    if not isinstance(item, dict):
        fail("each resource must be an object")
    for field in ("id", "name", "kind"):
        if not isinstance(item.get(field), str) or not item[field]:
            fail(f"resource {field} must be a nonempty string")
    out = {key: item[key] for key in KEEP if key in item and not secret(key)}
    out["state"] = state(now, item.get("last_seen"))
    if "remaining" not in item or item["remaining"] is None:
        out["remaining"] = "unknown"
    return out


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    if not isinstance(data, dict) or not isinstance(data.get("now"), (int, float)):
        fail("input needs now and resources")
    resources = data.get("resources")
    if not isinstance(resources, list):
        fail("resources must be a list")
    rows = [row(data["now"], item) for item in resources]
    rows.sort(key=lambda item: (item["kind"], item["name"], item["id"]))
    json.dump(rows, sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
