"""Normalize only Claude's visible offer labels and meter rows.

Input comes from the scoped Usage dialog. This process never changes an
account or reads a browser profile. Meter arithmetic lives in dashboard.py.
"""
import json
import re
import runpy
import sys
import time
from datetime import datetime, timedelta
from pathlib import Path
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

ROOT = Path(__file__).resolve().parent
METER = runpy.run_path(str(ROOT / "dashboard.py"))
require = METER["require"]


def end_time(label, zone, now, *, pacific=False):
    """Resolve a yearless, minute-granularity promotional deadline."""
    require(isinstance(label, str) and 8 <= len(label) <= 40)
    parts = re.fullmatch(
        r"([A-Z][a-z]{2} [1-9][0-9]?), ([0-9]{1,2})(:[0-9]{2})? ([AP]M) ([A-Z]{2,6})", label
    )
    require(parts)
    day, hour, minutes, am_pm, tz = parts.groups()
    if pacific:
        require(tz == "PT")
        zone = ZoneInfo("America/Los_Angeles")
    else:
        require(minutes is not None)
    first = datetime.fromtimestamp(now, zone)
    matches = []
    for year in [first.year, first.year + 1]:
        try:
            local = datetime.strptime(
                f"{year} {day} {hour}{minutes or ':00'} {am_pm}", "%Y %b %d %I:%M %p"
            )
        except ValueError:
            continue
        if not pacific and local.replace(tzinfo=zone).tzname() != tz:
            continue
        try:
            end = METER["timestamp"](local, zone)
        except ValueError:
            continue  # A clock change in one year must not reject the other.
        if now < end <= now + int(timedelta(days=100).total_seconds()):
            matches.append(end)
    require(len(matches) == 1)
    return matches[0]


def parse(panel, now):
    require(isinstance(panel, dict))
    require(set(panel) == {"timezone", "rows", "weekly_reset", "boost_until", "claim_by"})
    require(type(panel["timezone"]) is str and 1 <= len(panel["timezone"]) <= 96)
    zone = ZoneInfo(panel["timezone"])
    rows = panel["rows"]
    require(isinstance(rows, list) and 1 <= len(rows) <= 5)
    keys = {}
    for row in rows:
        require(isinstance(row, list) and len(row) == 3)
        require(all(type(v) is str and len(v) <= 85 and v.isprintable() for v in row))
        require(row[0] in {"This week", "Claude Duet credit", "24-hour limit", "Fable", "Claude Fable"})
        require(row[0] not in keys)
        # A blank Duet cell must not hide the separate weekly meter.
        require(all(row) or row[0] in {"Claude Duet credit", "24-hour limit"})
        keys[row[0]] = row
    weekly = keys["This week"]
    require(weekly[1].endswith("% used"))
    bps = METER["claude_meter"](weekly[1])
    reset = METER["next_reset"](weekly[2], zone, now)
    for k in ["weekly_reset", "boost_until", "claim_by"]:
        require(type(panel[k]) is str)
    expires = end_time(panel["weekly_reset"], zone, now) if panel["weekly_reset"] else None
    boost = deadline = None
    if panel["boost_until"] or panel["claim_by"]:
        boost = end_time(panel["boost_until"], zone, now, pacific=True)
        deadline = end_time(panel["claim_by"], zone, now)
        require(deadline <= boost)
        if expires is not None:
            require(deadline == expires)
    # Both Duet windows are required. They are separate from the account's
    # weekly subscription, and never provide evidence for a reset.
    duet = {}
    if {"Claude Duet credit", "24-hour limit"} <= set(keys) and all(map(all, rows)):
        try:
            duet = METER["normalize"]("claude", rows, zone, now,
                                       ["Claude Duet credit=duet-week", "24-hour limit=duet-day"])["windows"]
        except (KeyError, ValueError, TypeError, OverflowError):
            pass
    return {"version": 1, "observed_at": now, "remaining_bps": bps, "reset_at": reset,
            "weekly_expires_at": expires, "boost_until": boost,
            "holiday_weekly": expires is not None and expires == deadline, "duet": duet}


if __name__ == "__main__":
    try:
        raw = sys.stdin.buffer.read(8193)
        require(len(raw) <= 8192)
        print(json.dumps(parse(json.loads(raw), int(time.time())), separators=(",", ":")))
    except (json.JSONDecodeError, UnicodeDecodeError):
        sys.exit("Claude offer labels arrived empty or cut short. Read the Usage dialog again.")
    except ZoneInfoNotFoundError:
        sys.exit("Claude offer time zone was not found. Send a name such as America/New_York, "
                 "or install this computer's time zone data.")
    except Exception:
        sys.exit("Could not confirm Claude offer labels.")
