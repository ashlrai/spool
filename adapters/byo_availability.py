#!/usr/bin/env python3
"""Follow the weekly hours a customer lends each computer.

Read one JSON object from standard input:

    {"now": 1772951400, "drain_seconds": 900, "computers": [
      {"id": "mac", "tz": "America/New_York", "paused": false,
       "jobs": ["j1"],
       "windows": [{"weekday": 4, "start": "22:00", "end": "06:00"}]}]}

`now` is a UTC unix time. `drain_seconds` is how long before a window ends
that a busy computer should drain. Each computer has an IANA `tz`, a
`paused` flag, running job ids in `jobs`, and weekly `windows`. `weekday`
is 0 for Monday through 6 for Sunday. `start` and `end` are local `HH:MM`.
If `end` is not after `start`, the window crosses midnight.

A paused computer is `unavailable`. Otherwise a computer inside a window is
`available`, or `drain` when jobs are running and the current window ends
within `drain_seconds`. Outside every window it is `unavailable`.

Window bounds are turned into UTC instants with zoneinfo, so a daylight
saving change moves the instant rather than the local clock. A local time
that does not exist maps to the later UTC interpretation of that clock
reading. An ambiguous local time uses the earlier offset.

`next_transition` is the next UTC instant within eight days when that
computer's state changes, or null if it does not change.

Write `{"computers": [{"id", "state", "next_transition"}, ...]}`.
Malformed input writes a message on stderr, nothing on stdout, and exits 2.
"""

from datetime import datetime, timedelta, timezone
import json
import sys
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

HORIZON = 8 * 24 * 3600
DAYS = ("mon", "tue", "wed", "thu", "fri", "sat", "sun")


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def parse_hhmm(text):
    if not isinstance(text, str) or len(text) != 5 or text[2] != ":":
        fail("window times must be HH:MM")
    try:
        hour = int(text[:2])
        minute = int(text[3:])
    except ValueError:
        fail("window times must be HH:MM")
    if not (0 <= hour <= 23 and 0 <= minute <= 59):
        fail("window times must be HH:MM")
    return hour, minute


def weekday_of(value):
    if isinstance(value, int) and not isinstance(value, bool) and 0 <= value <= 6:
        return value
    if isinstance(value, str) and value.lower()[:3] in DAYS:
        return DAYS.index(value.lower()[:3])
    fail("weekday must be 0-6 or a day name")


def to_utc(tz, local):
    first = local.replace(tzinfo=tz, fold=0)
    back = first.astimezone(timezone.utc).astimezone(tz).replace(tzinfo=None)
    if back != local:
        return local.replace(tzinfo=tz, fold=0).timestamp()
    return first.timestamp()


def intervals(computer, tz, start_day, days):
    found = []
    for offset in range(days):
        day = start_day + timedelta(days=offset)
        for window in computer["windows"]:
            if window["weekday"] != day.weekday():
                continue
            sh, sm = window["start"]
            eh, em = window["end"]
            start_local = datetime(day.year, day.month, day.day, sh, sm)
            end_day = day if (eh, em) > (sh, sm) else day + timedelta(days=1)
            end_local = datetime(end_day.year, end_day.month, end_day.day, eh, em)
            start = to_utc(tz, start_local)
            end = to_utc(tz, end_local)
            # When the clocks go forward, a short window can lie in the hour that is left out.
            if end > start:
                found.append((start, end))
    return found


def covering_end(spans, now):
    ends = [end for start, end in spans if start <= now < end]
    return max(ends) if ends else None


def state_at(computer, spans, now, drain_seconds):
    if computer["paused"]:
        return "unavailable"
    end = covering_end(spans, now)
    if end is None:
        return "unavailable"
    if computer["jobs"] and end - now <= drain_seconds:
        return "drain"
    return "available"


def next_change(computer, spans, now, drain_seconds):
    current = state_at(computer, spans, now, drain_seconds)
    candidates = set()
    limit = now + HORIZON
    for start, end in spans:
        for instant in (start, end, end - drain_seconds):
            if now < instant <= limit:
                candidates.add(instant)
    for instant in sorted(candidates):
        if state_at(computer, spans, instant, drain_seconds) != current:
            return instant
    return None


def load_computer(raw):
    if not isinstance(raw, dict):
        fail("each computer must be an object")
    if not isinstance(raw.get("id"), str) or not raw["id"]:
        fail("computer id must be a nonempty string")
    try:
        tz = ZoneInfo(raw.get("tz"))
    except (ZoneInfoNotFoundError, TypeError, ValueError):
        fail("tz must be an IANA time zone")
    paused = raw.get("paused", False)
    if paused not in (True, False):
        fail("paused must be true or false")
    jobs = raw.get("jobs", [])
    if not isinstance(jobs, list) or any(not isinstance(job, str) for job in jobs):
        fail("jobs must be a list of strings")
    windows = raw.get("windows")
    if not isinstance(windows, list):
        fail("windows must be a list")
    parsed = []
    for window in windows:
        if not isinstance(window, dict):
            fail("each window must be an object")
        parsed.append(
            {
                "weekday": weekday_of(window.get("weekday")),
                "start": parse_hhmm(window.get("start")),
                "end": parse_hhmm(window.get("end")),
            }
        )
    return {"id": raw["id"], "tz": tz, "paused": paused, "jobs": jobs, "windows": parsed}


def decide(data):
    if not isinstance(data, dict):
        fail("input is not an object")
    now = data.get("now")
    drain = data.get("drain_seconds")
    computers = data.get("computers")
    if not isinstance(now, (int, float)) or isinstance(now, bool):
        fail("now must be a number")
    if not isinstance(drain, (int, float)) or isinstance(drain, bool) or drain < 0:
        fail("drain_seconds must be a nonnegative number")
    if not isinstance(computers, list):
        fail("computers must be a list")
    rows = []
    for raw in computers:
        computer = load_computer(raw)
        local_now = datetime.fromtimestamp(now, computer["tz"])
        start_day = (local_now - timedelta(days=1)).date()
        spans = intervals(computer, computer["tz"], start_day, 10)
        state = state_at(computer, spans, now, drain)
        nxt = None if computer["paused"] else next_change(computer, spans, now, drain)
        rows.append({"id": computer["id"], "state": state, "next_transition": nxt})
    return {"computers": rows}


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(decide(data), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
