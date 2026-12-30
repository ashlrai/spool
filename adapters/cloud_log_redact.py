#!/usr/bin/env python3
"""Write one redacted JSON log line for each cloud API event.

Read one JSON object per line from standard input. Write one JSON object per
line with request_id, user_id, factory_id, route, status, duration_ms and
time. Fields named authorization, cookie, token, secret, key, password,
device_code or signature are removed at any depth. Bearer tokens, `sk_` and
`whsec_` strings, and long hex or base64 strings in free text become
`[removed]`. A line that is not JSON becomes an error line with no copy of
the input.
"""

import json
import re
import sys

KEEP = ("request_id", "user_id", "factory_id", "route", "status", "duration_ms", "time")
DROP = {
    "authorization",
    "cookie",
    "token",
    "secret",
    "key",
    "password",
    "device_code",
    "signature",
}
TEXT = re.compile(
    r"(?i)(bearer\s+\S+|sk_[A-Za-z0-9]+|whsec_[A-Za-z0-9]+|"
    r"\b[0-9a-f]{32,}\b|\b[A-Za-z0-9+/]{32,}={0,2}\b)"
)


def scrub(value):
    if isinstance(value, dict):
        return {
            key: scrub(item)
            for key, item in value.items()
            if key.lower() not in DROP
        }
    if isinstance(value, list):
        return [scrub(item) for item in value]
    if isinstance(value, str):
        return TEXT.sub("[removed]", value)
    return value


def line(raw):
    try:
        event = json.loads(raw)
    except json.JSONDecodeError:
        return {"error": "not JSON"}
    if not isinstance(event, dict):
        return {"error": "not JSON"}
    cleaned = scrub(event)
    return {key: cleaned[key] for key in KEEP if key in cleaned}


def main():
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        sys.stdout.write(json.dumps(line(raw), separators=(",", ":")) + "\n")


if __name__ == "__main__":
    main()
