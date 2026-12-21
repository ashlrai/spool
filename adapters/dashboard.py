#!/usr/bin/env python3
"""Extract fresh, narrowly scoped readings from a supported macOS browser page.

Open the provider's usage page, select the right account and refresh it.
Only labeled meters or the grant table on the focused page are eligible.
Use an IANA timezone matching the display. No background sign-in or requests.
"""

import argparse
from datetime import datetime, timedelta
from fractions import Fraction
import json
from pathlib import Path
import re
import runpy
import sys
import time
from zoneinfo import ZoneInfo


def require(ok):
    if not ok:
        raise ValueError()


def dollars(value):
    require(
        re.fullmatch(
            r"\$(?:0|[1-9][0-9]{0,9}|[1-9][0-9]{0,2}(?:,[0-9]{3}){1,3})(?:\.[0-9]{2})?",
            value,
        )
    )
    return int(Fraction(value[1:].replace(",", "")) * 100)


def cents_pair(text, separator):
    left, right = text.split(separator)
    a, b = dollars(left), dollars(right)
    require(a <= b and b > 0)
    return a, b


def timestamp(local, zone):
    # Reject missing or doubled wall-clock instants at DST boundaries.
    first = local.replace(tzinfo=zone, fold=0)
    require(first.utcoffset() == first.replace(fold=1).utcoffset())
    epoch = int(first.timestamp())
    require(datetime.fromtimestamp(epoch, zone).replace(tzinfo=None) == local)
    return epoch


def date_time(value, zone):
    # Credit pages may display only the date. Stop at the start of that
    # date rather than assuming the grant can be used throughout it.
    if re.fullmatch(r"[A-Z][a-z]{2} \d{1,2}, \d{4}", value):
        return timestamp(datetime.strptime(value, "%b %d, %Y"), zone)
    clock, abbreviation = value.rsplit(" ", 1)
    local = datetime.strptime(clock, "%b %d, %Y, %I:%M %p")
    require(local.replace(tzinfo=zone).tzname() == abbreviation)
    return timestamp(local, zone)


def next_reset(line, zone, now):
    match = re.fullmatch(
        r"Resets (?:(?:at)|([A-Za-z]{3,9})) (\d{1,2}:\d\d [AP]M)", line
    )
    require(match)
    day, label = match.groups()
    clock = datetime.strptime(label, "%I:%M %p").time()
    today = datetime.fromtimestamp(now, zone).date()
    for offset in range(8):
        date = today + timedelta(days=offset)
        if day and day not in (date.strftime("%A"), date.strftime("%a")):
            continue
        local = datetime.combine(date, clock)
        if offset == 0:
            # An earlier skipped or repeated clock time should not block
            # tomorrow's reset. Both possible instants must be safely past.
            latest = max(local.replace(tzinfo=zone, fold=f).timestamp() for f in (0, 1))
            if latest // 60 < now // 60:
                continue
        reset = timestamp(local, zone)
        # A minute-only label cannot distinguish a pending reset from a stale one.
        require(reset // 60 != now // 60)
        if reset > now:
            return reset
    raise ValueError()


def claude_meter(value):
    if value.endswith("% used"):
        used = value[:-6]
        require(re.fullmatch(r"[0-9]{1,3}(?:\.[0-9]{1,6})?", used))
        require(Fraction(used) <= 100)
        return int(10000 - Fraction(used) * 100)
    require(value.endswith(" USD used"))
    used, total = cents_pair(value[:-9], " / ")
    return (total - used) * 10000 // total


def grants(source, rows, zone, now, grant):
    active = []
    for row in rows:
        if source == "anthropic":
            name, balance, scope, expires, received = row
            if name != grant:
                continue
            require("API" in [part.strip() for part in scope.split(",")])
            left, total = cents_pair(balance, " of ")
        else:
            received, state, balance, expires = row
            if state in ("Inactive", "Expired"):
                continue
            require(state == "Active")
            left, total = cents_pair(balance, " / ")
        if left:
            end = date_time(expires, zone)
            require(date_time(received, zone) <= now < end)
            active.append((left * 10000 // total, end))
    # Without a unique, unexpired grant there is no defensible reset time.
    require(len(active) == 1)
    return active[0]


def normalize(source, rows, zone, now, mappings, grant=None):
    windows = {}
    names = set()
    require(rows and mappings)
    for mapping in mappings:
        key, dest = mapping.split("=")
        require(re.fullmatch("[a-zA-Z0-9_-]{1,96}", dest))
        require(key not in names and dest not in windows)
        names.add(key)
        if source == "claude":
            ((_, value, reset),) = [row for row in rows if row[0] == key]
            bps, end = claude_meter(value), next_reset(reset, zone, now)
            if key == "24-hour limit":
                require(end <= now + 86400)
        elif source == "grok":
            require(key == "weekly" and len(rows) == 1)
            label, value, reset = rows[0]
            require(label == "weekly" and value.endswith("% used"))
            match = re.fullmatch(
                r"Resets ([A-Z][a-z]{2} [0-9]{1,2}, [0-9]{4}) \(UTC\)", reset
            )
            require(match)
            end = date_time(match[1], ZoneInfo("UTC"))
            require(now < end <= now + 7 * 86400)
            bps = claude_meter(value)
        else:
            require(key == "credit" and source in ("openai", "anthropic"))
            bps, end = grants(source, rows, zone, now, grant)
        windows[dest] = {"remaining_bps": bps, "reset_at": end}
    return {"version": 1, "observed_at": now, "windows": windows}


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise ValueError()


def main():
    cli = Parser(description=__doc__, allow_abbrev=False)
    cli.add_argument("source", choices=("claude", "anthropic", "openai"))
    cli.add_argument("--browser", required=True, choices=("chrome", "safari"))
    cli.add_argument("--timezone", required=True)
    cli.add_argument("--account", help="exact organization button label for API grants")
    cli.add_argument("--grant", help="exact Anthropic API grant name")
    cli.add_argument("--map", action="append", required=True, metavar="LABEL=WINDOW")
    args = cli.parse_args()
    require(bool(args.account) == (args.source != "claude"))
    require(bool(args.grant) == (args.source == "anthropic"))
    zone = ZoneInfo(args.timezone)
    capture = runpy.run_path(str(Path(__file__).with_name("visible.py")))[
        "capture_dashboard"
    ]
    rows = capture(args.browser, args.source, args.account)
    print(
        json.dumps(
            normalize(args.source, rows, zone, int(time.time()), args.map, args.grant)
        )
    )


if __name__ == "__main__":
    try:
        main()
    except Exception:
        sys.exit(
            "No observation. Check the focused page, account, grant and displayed time zone."
        )
