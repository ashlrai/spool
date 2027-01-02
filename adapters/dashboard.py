#!/usr/bin/env python3
"""Extract fresh, narrowly scoped readings from a supported macOS browser page.

Open the provider's usage page, select the right account and refresh it.
Only labeled meters or the grant table on the focused page are eligible.
Use an IANA timezone matching the display. No background sign-in or requests.
"""

import argparse
import contextlib
from datetime import datetime, timedelta
import errno
import fcntl
from fractions import Fraction
from functools import cache, lru_cache
import hashlib
import io
import json
import os
from pathlib import Path
import re
import runpy
import sys
import time
from zoneinfo import ZoneInfo


MONTHS = tuple("Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split())
WEEKDAYS = tuple("Monday Tuesday Wednesday Thursday Friday Saturday Sunday".split())


def require(ok):
    if not ok:
        raise ValueError()


def require_text(value, limit=128, compact=False):
    require(isinstance(value, str) and 0 < len(value) <= limit and value.isprintable())
    require(not compact or value == " ".join(value.split()))


def dollars(value):
    require(
        re.fullmatch(
            r"\$(?:0|[1-9][0-9]{0,9}|[1-9][0-9]{0,2}(?:,[0-9]{3}){1,3})(?:\.[0-9]{2})?",
            value,
        )
    )
    whole, _, cents = value[1:].partition(".")
    return int(whole.replace(",", "")) * 100 + int(cents or "0")


def cents_pair(text, separator, *, parse=None):
    if parse is None:
        parse = dollars
    a, b = map(parse, text.split(separator))
    require(a <= b > 0)
    return a, b


def timestamp(local, zone):
    # Reject missing or doubled wall-clock instants at DST boundaries.
    first = local.replace(tzinfo=zone, fold=0)
    require(first.utcoffset() == first.replace(fold=1).utcoffset())
    return int(first.timestamp())


def zone_names(local, zone):
    # A browser writes EST, but GMT+1 or GMT+5:30 outside North America.
    # Only newer ones write GMT as GMT+0.
    local = local.replace(tzinfo=zone)
    offset = local.strftime("%z")
    offset = f"GMT{offset[0]}{int(offset[1:3])}:{offset[3:]}".removesuffix(":00")
    return local.tzname(), offset, offset.removesuffix("+0")


def zone_matches(shown, local, zone):
    local = local.replace(tzinfo=zone)
    if shown == local.tzname():
        return True
    offset = local.strftime("%z")
    offset = f"GMT{offset[0]}{int(offset[1:3])}:{offset[3:]}".removesuffix(":00")
    return shown in (offset, offset.removesuffix("+0"))


@lru_cache(maxsize=128)
def offset_key(value):
    parts = re.fullmatch(
        r"(?:GMT|UTC)([+-])([01]?[0-9]|2[0-3])(?::([0-5][0-9]))?",
        value,
    )
    if not parts:
        return value
    sign, hour, minute = parts.groups()
    hour, minute = int(hour), int(minute or "0")
    negative = sign == "-" and (hour or minute) != 0
    key = f"GMT{'-' if negative else '+'}{hour}"
    return key if minute == 0 else f"{key}:{minute:02d}"


def date_time(value, zone):
    # Credit pages may display only the date. Stop at the start of that
    # date rather than assuming the grant can be used throughout it.
    parts = re.fullmatch(r"([A-Z][a-z]{2}) ([0-9]{1,2}), ([0-9]{4})", value)
    if parts:
        # If midnight is skipped or repeated, fold=0 is the date's first instant.
        month, day, year = parts.groups()
        first = datetime(int(year), MONTHS.index(month) + 1, int(day))
        aware = first.replace(tzinfo=zone, fold=0)
        epoch = int(aware.timestamp())
        offset = aware.utcoffset()
        if offset is None or offset != aware.replace(fold=1).utcoffset():
            require(datetime.fromtimestamp(epoch, zone).date() == first.date())
        return epoch
    clock, shown = value.rsplit(" ", 1)
    shown = offset_key(shown)
    parts = re.fullmatch(
        r"([A-Z][a-z]{2}) ([0-9]{1,2}), ([0-9]{4}), ([0-9]{1,2}):([0-9]{2}) ([AP]M)",
        clock,
    )
    require(parts)
    month, day, year, hour, minute, marker = parts.groups()
    hour = int(hour)
    require(1 <= hour <= 12)
    local = datetime(
        int(year),
        MONTHS.index(month) + 1,
        int(day),
        hour % 12 + (12 if marker == "PM" else 0),
        int(minute),
    )
    if not zone_matches(shown, local, zone) and not zone_matches(shown, local.replace(fold=1), zone):
        require(
            re.fullmatch(
                r"(?:[A-Za-z]{2,5}|(?:GMT|UTC)[+-](?:[01]?[0-9]|2[0-3])(?::[0-5][0-9])?)",
                shown,
            )
        )
        key = getattr(zone, "key", str(zone))
        raise TimeZoneMismatch(
            f"displayed time zone does not match --timezone {key!r}"
        )
    return timestamp(local, zone)


def next_reset(line, zone, now, *, today=None):
    match = re.fullmatch(
        r"Resets (?:(?:at)|([A-Za-z]{3,9})) ([0-9]{1,2}:[0-9]{2} [AP]M)", line
    )
    require(match)
    day, label = match.groups()
    hour, minute = label[:-3].split(":")
    hour = int(hour)
    require(1 <= hour <= 12)
    clock = datetime(
        2000, 1, 1, hour % 12 + (12 if label.endswith("PM") else 0), int(minute)
    ).time()
    if today is None:
        today = datetime.fromtimestamp(now, zone).date()
    for offset in range(8):
        date = today + timedelta(days=offset)
        name = WEEKDAYS[date.weekday()]
        if day and day not in (name, name[:3]):
            continue
        local = datetime.combine(date, clock)
        try:
            reset = timestamp(local, zone)
        except ValueError:
            # An earlier skipped or repeated clock time should not block
            # tomorrow's reset. Every real instant must be safely past.
            # A skipped spring-forward label is past once the clock jumps.
            real = []
            bounds = []
            for fold in (0, 1):
                aware = local.replace(tzinfo=zone, fold=fold)
                epoch = aware.timestamp()
                bounds.append(int(epoch))
                if datetime.fromtimestamp(epoch, zone).replace(tzinfo=None) == local:
                    real.append(epoch)
            # An hour that comes twice has this time twice, and the earlier one gives nothing
            # away. Between them nobody knows which one it is.
            if len(real) == 2 and now < int(min(real)):
                return int(min(real))
            if offset:
                raise
            if real:
                if max(real) // 60 < now // 60:
                    continue
                if any(epoch // 60 == now // 60 for epoch in real):
                    raise ResetDue()
            else:
                lo, hi = min(bounds), max(bounds)
                end_of_minute = (now // 60) * 60 + 59
                if end_of_minute >= hi or (
                    end_of_minute > lo
                    and datetime.fromtimestamp(end_of_minute, zone).utcoffset()
                    != datetime.fromtimestamp(lo, zone).utcoffset()
                ):
                    continue
            raise
        # A minute-only label cannot distinguish a pending reset from a stale one.
        if reset // 60 == now // 60:
            raise ResetDue()
        if reset > now:
            return reset
    raise ValueError()


def claude_meter(value, *, parse=None):
    if value.endswith("% used"):
        used = value[:-6]
        require(re.fullmatch(r"(?:0|[1-9][0-9]{0,2})(?:\.[0-9]{1,6})?", used))
        left = 10000 - Fraction(used) * 100
        require(0 <= left <= 10000)
        return int(left)
    require(value.endswith(" USD used"))
    used, total = cents_pair(value[:-9], " / ", parse=parse)
    return (total - used) * 10000 // total


def meter_row(row):
    require(
        isinstance(row, (list, tuple))
        and len(row) == 3
        and all(isinstance(cell, str) for cell in row)
    )
    return row


def fingerprint(data):
    raw = json.dumps(data, separators=(",", ":"), ensure_ascii=True).encode()
    return hashlib.sha256(raw).hexdigest()


def redirect_fd(source, fd, *, inheritable):
    # Linux dup3 rejects equal descriptors.
    if source == fd:
        os.set_inheritable(fd, inheritable)
    else:
        os.dup2(source, fd, inheritable=inheritable)


@contextlib.contextmanager
def discard_output():
    streams = (sys.stdout, sys.stderr, sys.__stdout__, sys.__stderr__)
    for stream in streams:
        with contextlib.suppress(AttributeError, OSError, ValueError):
            stream.flush()
    copies = {}
    closed = []
    try:
        for fd in (1, 2):
            try:
                copies[fd] = (
                    os.get_inheritable(fd),
                    fcntl.fcntl(fd, fcntl.F_DUPFD_CLOEXEC, 3),
                )
            except OSError as error:
                if error.errno != errno.EBADF:
                    raise
                closed.append(fd)
        null = os.open(os.devnull, os.O_WRONLY)
        try:
            if null < 3:
                duplicate = fcntl.fcntl(null, fcntl.F_DUPFD_CLOEXEC, 3)
                os.close(null)
                null = duplicate
            for fd, (inheritable, _) in copies.items():
                redirect_fd(null, fd, inheritable=inheritable)
            with open(null, "w", closefd=False, errors="replace") as sink, \
                    contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
                # The original streams may write somewhere other than descriptors 1 and 2.
                sys.__stdout__ = sys.__stderr__ = sink
                yield
        finally:
            sys.__stdout__, sys.__stderr__ = streams[2:]
            os.close(null)
    finally:
        for fd in closed:
            try:
                os.close(fd)
            except OSError as error:
                if error.errno != errno.EBADF:
                    raise
        # Text still buffered here would otherwise follow the restored descriptors.
        for stream in streams:
            with contextlib.suppress(AttributeError, OSError, ValueError):
                stream.flush()
        for fd, (inheritable, copy) in copies.items():
            redirect_fd(copy, fd, inheritable=inheritable)
            os.close(copy)


class DashboardError(ValueError):
    def explain(self):
        return self.message.format(str(self))


class InvalidCommand(DashboardError):
    """The command can never succeed as written, whatever the page shows."""

    def explain(self):
        detail = "".join(
            ch if ch.isprintable() else repr(ch)[1:-1] for ch in str(self)
        ).rstrip(".")
        if len(detail) > 256:
            detail = detail[:253] + "..."
        return (
            f"The page was not read because the command is invalid: {detail}. "
            "Run --help to list valid options."
        )


class ReaderUnavailable(DashboardError):
    """The page reader beside this file is missing or damaged."""
    message = (
        "The page was not read because visible.py could not be loaded. "
        "Restore it beside dashboard.py."
    )


class CaptureFailed(DashboardError):
    """The page reader raised an error before returning any readings."""
    message = (
        "The page reader raised an error before returning readings. "
        "Check the browser connection and the focused page, then run again."
    )


class OutputRedirectionFailed(DashboardError):
    """Reader output could not be redirected away from observation and log streams."""
    message = (
        "The observation was not written because output redirection failed. "
        "Close unused files or programs, then run again. "
        "If it repeats, report a bug in dashboard.py."
    )


class ReadingsMalformed(DashboardError):
    """The page reader returned rows outside the provider's format."""
    message = (
        "The page was read, but its rows do not match the provider's format. "
        "Check the focused page, account, grant and displayed time zone."
    )


class MeterMissing(DashboardError):
    """A mapped meter label does not appear on the focused page."""
    message = (
        "The page was read, but no meter labeled {0!r} is visible. "
        "Focus the provider's usage page or correct the LABEL in --map."
    )


class DuplicateMeter(DashboardError):
    """A mapped meter label appears more than once on the focused page."""
    message = (
        "The page was read, but more than one meter labeled {0!r} is visible. "
        "Narrow the focused page or choose a unique LABEL in --map."
    )


class TimeZoneMismatch(DashboardError):
    """A displayed time zone suffix does not match the chosen IANA zone."""
    message = (
        "The page was read, but {0}. "
        "Correct --timezone to match the page, then run again."
    )


class ResetDue(DashboardError):
    """A meter resets this minute, so its reading may be from either window."""
    message = (
        "The page was read, but a meter resets this minute. "
        "Refresh the page after a minute and run again."
    )


class GrantMissing(DashboardError):
    """The grant table was read, but no API grant matches --grant."""
    message = (
        "The grant table was read, but no API grant named {0!r} is visible. "
        "Select the right account or correct --grant."
    )


class NoEligibleGrant(DashboardError):
    """A scoped table was read, but it supplies no positive, current grant."""
    message = (
        "The grant table was read, but every matching grant is spent, inactive or expired. "
        "Select an account or grant with available credit, then run again."
    )


class GrantBalanceTooSmall(DashboardError):
    """A positive grant balance rounds down to zero basis points."""
    message = (
        "The earliest expiring grant with a positive balance has less than 0.01% left. "
        "Wait for it to expire or select another account or grant."
    )


class ObservationUnwritten(DashboardError):
    """The completed observation could not be written to standard output."""
    message = (
        "The page was read, but the completed observation "
        "could not be written to standard output. "
        "Check the output destination or pipe, then run again."
    )


# What `browser/read.js` lets through in place of a date.
NO_END = ("-", "\u2013", "\u2014", "Never", "None", "N/A")


def grants(source, rows, zone, now, grant, *, evidence=None):
    """Choose one independently attributable grant from a complete table."""
    require(source in ("anthropic", "openai"))
    require(isinstance(rows, list) and len(rows) <= 32)
    if source == "anthropic":
        require_text(grant)
    seen = set()
    matched = source == "openai"
    first = None
    issued = {}
    @cache
    def when(value):
        return date_time(value, zone)

    amount = cache(dollars)

    @cache
    def cents(text):
        return cents_pair(text, " of " if source == "anthropic" else " / ", parse=amount)

    @cache
    def grant_scopes(text):
        parts = [part.strip() for part in text.split(",")]
        require(all(parts) and len(set(parts)) == len(parts))
        return sorted(parts)

    @cache
    def cell_text(value):
        require_text(value, 256)

    for row in rows:
        require(isinstance(row, list) and len(row) == (5 if source == "anthropic" else 4))
        row = tuple(row)
        for cell in row:
            require(isinstance(cell, str))
            cell_text(cell)
        require(row not in seen)
        seen.add(row)
        if source == "anthropic":
            name, balance, scope, expires, received = row
            left, total = cents(balance)
            if name != grant:
                continue
            scopes = grant_scopes(scope)
            if "API" not in scopes:
                continue
        else:
            received, state, balance, expires = row
            left, total = cents(balance)
            if state in ("Inactive", "Expired"):
                # Some providers omit the expiration of an inactive or expired award.
                start = when(received)
                require(start <= now)
                if expires not in NO_END:
                    end = when(expires)
                    require(start < end and (state != "Expired" or end <= now))
                continue
            require(state == "Active")
            scopes = ["API"]
        matched = True
        start = when(received)
        end = when(expires)
        require(start <= now and start < end)
        if end <= now:
            continue
        # A zero and a positive row sharing an expiry are ambiguous too.
        # Never turn a small positive sum rounded to 0 bps into zero proof.
        require(end not in issued)
        issued[end] = (left, start, total, scopes)
        if left and (first is None or end < first):
            first = end
    if not matched:
        raise GrantMissing(grant)
    if first is None:
        raise NoEligibleGrant()
    left, _, total, _ = issued[first]
    bps = left * 10000 // total
    # A single unscoped meter can report zero *usable* basis points.
    # A sub-unit balance never proves depletion for rollover, and cannot
    # be skipped to select a different grant.
    if bps == 0 and (evidence is not None or len(issued) != 1):
        raise GrantBalanceTooSmall()
    if evidence is not None:
        def identity(end):
            _, start, total, scopes = issued[end]
            return fingerprint(["row-v1", evidence["scope_sha256"], start, end, total, scopes])

        evidence["row_sha256"] = identity(first)
        evidence["depleted"] = sorted(identity(end) for end in issued if end < first and not issued[end][0])
    return bps, first


def destinations(source, mappings):
    """Check everything about the mappings that does not need a page."""
    found = {}
    used = set()
    require(source in ("claude", "grok", "openai", "anthropic"))
    require(isinstance(mappings, (list, tuple)) and mappings)
    for mapping in mappings:
        require(isinstance(mapping, str))
        parts = mapping.split("=")
        require(len(parts) > 1)
        key, dest = "=".join(parts[:-1]), parts[-1]
        try:
            require_text(key, compact=True)
        except ValueError:
            raise InvalidCommand(
                "--map LABEL must be 1-128 printable characters with single spaces"
            ) from None
        require(re.fullmatch("[a-zA-Z0-9_-]{1,96}", dest))
        size = len(found)
        found[key] = dest
        if len(found) == size:
            raise InvalidCommand(f"--map repeats LABEL {key!r}. Map each label only once")
        size = len(used)
        used.add(dest)
        if len(used) == size:
            raise InvalidCommand(
                f"--map repeats WINDOW {dest!r}. Give each label a different window"
            )
        require(source == "claude" or key == ("weekly" if source == "grok" else "credit"))
    return found


def normalize(source, rows, zone, now, mappings, grant=None, account=None, *, mapped=None):
    windows = {}
    if mapped is None:
        mapped = destinations(source, mappings)
    if source in ("claude", "grok"):
        by_label = {}
        amount = cache(dollars)

        @cache
        def meter_bps(value):
            if value.endswith("% used"):
                return claude_meter(value)
            return claude_meter(value, parse=amount)

        today = None

        @cache
        def reset_end(value):
            nonlocal today
            if today is None:
                today = datetime.fromtimestamp(now, zone).date()
            return next_reset(value, zone, now, today=today)

        require(isinstance(rows, (list, tuple)))
        for row in rows:
            label = meter_row(row)[0]
            if label in mapped:
                size = len(by_label)
                by_label[label] = row
                if len(by_label) == size:
                    raise DuplicateMeter(label)
    for key, dest in mapped.items():
        evidence = None
        if source in ("claude", "grok"):
            try:
                _, value, reset = by_label[key]
            except KeyError:
                raise MeterMissing(key) from None
            if source == "claude":
                bps = meter_bps(value)
                if key == "24-hour limit" and not reset and bps == 10000:
                    # Its time starts with the first use, and until then the page names no
                    # end. This one only stands in until the next reading.
                    end = now + 900
                else:
                    end = reset_end(reset)
                if key == "24-hour limit" and end > now + 86400:
                    end_local = datetime.fromtimestamp(end, zone).replace(tzinfo=None)
                    now_local = datetime.fromtimestamp(now, zone).replace(tzinfo=None)
                    require(end_local <= now_local + timedelta(days=1))
            else:
                require(value.endswith("% used"))
                match = re.fullmatch(
                    r"Resets ([A-Z][a-z]{2} [0-9]{1,2}, [0-9]{4}) \(UTC\)", reset
                )
                require(match)
                end = date_time(match[1], ZoneInfo("UTC"))
                if end <= now < end + 86400:
                    # The page names only the day. The week ends at some hour of it that nobody
                    # says here, and it still runs while the page names today. So this end only
                    # stands in until the next reading.
                    end = min(now + 900, end + 86400)
                require(now < end <= now + 7 * 86400)
                bps = claude_meter(value)
        else:
            if account is not None:
                require_text(account, compact=True)
                evidence = {"scope_sha256": fingerprint(["grant-v1", source, account, grant, zone.key, dest])}
            bps, end = grants(source, rows, zone, now, grant, evidence=evidence)
        windows[dest] = {"remaining_bps": bps, "reset_at": end}
        if evidence is not None:
            windows[dest]["grant"] = evidence
    return {"version": 1, "observed_at": now, "windows": windows}


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise InvalidCommand(message)


def main():
    cli = Parser(description=__doc__, allow_abbrev=False)
    cli.add_argument("source", choices=("claude", "grok", "anthropic", "openai"))
    cli.add_argument("--browser", required=True, choices=("chrome", "safari"))
    cli.add_argument("--timezone", required=True)
    cli.add_argument("--account", help="exact organization button label for API grants")
    cli.add_argument("--grant", help="exact Anthropic API grant name")
    cli.add_argument(
        "--map",
        action="append",
        required=True,
        metavar="LABEL=WINDOW",
        help="meter label=window (use weekly=WINDOW for grok, credit=WINDOW for anthropic and openai); "
        "WINDOW is 1-96 letters, digits, '_' or '-',"
    )
    args = cli.parse_args()
    if (args.account is not None) != (args.source in ("anthropic", "openai")):
        raise InvalidCommand(
            "--account is required for anthropic and openai and not allowed for claude or grok"
        )
    if (args.grant is not None) != (args.source == "anthropic"):
        raise InvalidCommand(
            "--grant is required for anthropic and not allowed for other sources"
        )
    for value, compact, message in (
        (args.account, True, "--account must be 1-128 printable characters with single spaces"),
        (args.grant, False, "--grant must be 1-128 printable characters"),
    ):
        if value is not None:
            try:
                require_text(value, compact=compact)
            except ValueError:
                raise InvalidCommand(message)
    try:
        require(re.fullmatch(r"[A-Za-z0-9_+-]+(?:/[A-Za-z0-9_+-]+)*", args.timezone))
        zone = ZoneInfo(args.timezone)
    except Exception:
        raise InvalidCommand(
            f"--timezone {args.timezone!r} is not a valid IANA time zone"
        )
    try:
        # A mapping that can never be accepted must not cost a capture on every run.
        mapped = destinations(args.source, args.map)
    except InvalidCommand:
        raise
    except Exception:
        raise InvalidCommand(
            "--map must use unique LABEL=WINDOW pairs whose WINDOW is 1-96 letters, "
            "digits, '_' or '-' (weekly=WINDOW for grok, credit=WINDOW for anthropic and openai)"
        )
    try:
        with discard_output():
            try:
                capture = runpy.run_path(str(Path(__file__).with_name("visible.py")))[
                    "capture_dashboard"
                ]
                require(callable(capture))
            except (Exception, SystemExit):
                raise ReaderUnavailable() from None
    except OSError:
        raise OutputRedirectionFailed() from None
    # A slow capture must not carry old usage past a reset into the next window.
    now = int(time.time())
    try:
        with discard_output():
            try:
                rows = capture(args.browser, args.source, args.account)
            except (Exception, SystemExit):
                raise CaptureFailed() from None
    except OSError:
        raise OutputRedirectionFailed() from None
    try:
        observation = json.dumps(
            normalize(args.source, rows, zone, now, args.map, args.grant, args.account, mapped=mapped)
        )
    except ValueError as error:
        if type(error) is ValueError:
            raise ReadingsMalformed() from None
        raise
    try:
        # print() silently skips missing stdout and ignores short writes.
        require(sys.stdout is not None)
        written = sys.stdout.write(observation + "\n")
        require(written == len(observation) + 1)
        sys.stdout.flush()
    except (OSError, ValueError):
        raise ObservationUnwritten()


if __name__ == "__main__":
    message = None
    try:
        main()
    except DashboardError as error:
        message = f"No observation. {error.explain()}"
    except Exception:
        message = (
            "No observation. Check the focused page, account, grant and displayed time zone."
        )
    if message is not None:
        sys.exit(message)
