#!/usr/bin/env python3
"""Plan which usage records to flush, once each. Nothing is sent.

    {"now": 400, "last_flush": 0, "period_end": 1000, "flushed": [],
     "records": [{"user_id": "u1", "meter": "agent_run", "period": "2026-12",
                  "sequence": 1, "units": 3}]}

A flush is due when 300 seconds passed since the last flush, or the period
ended. Each record is named by `(user_id, meter, period, sequence)`. A record
already flushed is left out, so a retry sends nothing twice.

Output: `{"due": true, "records": [...]}`. When no flush is due, `due` is
false and `records` is empty.

Malformed input writes a message on stderr, exits 2, and prints nothing.
"""

import json
import sys

INTERVAL = 300


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def key(row):
    return (row["user_id"], row["meter"], row["period"], row["sequence"])


def record(raw, name):
    if not isinstance(raw, dict):
        fail(f"{name} must be an object")
    for field in ("user_id", "meter", "period", "sequence"):
        if field not in raw:
            fail(f"{name} is missing {field}")
    if name == "record" and "units" not in raw:
        fail("record is missing units")
    return raw


def decide(data):
    if not isinstance(data, dict):
        fail("input is not an object")
    for field in ("now", "last_flush", "period_end", "records"):
        if field not in data:
            fail(f"missing {field}")
    now = data["now"]
    last = data["last_flush"]
    end = data["period_end"]
    if not all(isinstance(value, (int, float)) and not isinstance(value, bool) for value in (now, last, end)):
        fail("now, last_flush and period_end must be numbers")
    records = data["records"]
    if not isinstance(records, list):
        fail("records must be a list")
    flushed = data.get("flushed") or []
    if not isinstance(flushed, list):
        fail("flushed must be a list")
    seen = {key(record(row, "flushed")) for row in flushed}
    due = (now - last) >= INTERVAL or now >= end
    planned = []
    if due:
        for row in records:
            item = record(row, "record")
            ident = key(item)
            if ident in seen:
                continue
            seen.add(ident)
            planned.append(
                {
                    "user_id": item["user_id"],
                    "meter": item["meter"],
                    "period": item["period"],
                    "sequence": item["sequence"],
                    "units": item["units"],
                }
            )
    return {"due": due, "records": planned}


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(decide(data), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
