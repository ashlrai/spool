#!/usr/bin/env python3
"""Extract fresh, narrowly scoped readings from a supported macOS browser page.

Open the provider's usage page, select the right account and refresh it.
Only labeled meters or the grant table on the focused page are eligible.
Use an IANA timezone matching the display. No background sign-in or requests.
"""

import argparse
import contextlib
from datetime import datetime, timedelta, timezone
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
MONTH_NUMBERS = {text: i + 1 for i, text in enumerate(MONTHS)}
WEEKDAYS = tuple("Monday Tuesday Wednesday Thursday Friday Saturday Sunday".split())
WEEKDAY_NUMBERS = {text: i for i, name in enumerate(WEEKDAYS) for text in (name, name[:3])}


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
    whole = whole.replace(",", "") if "," in whole else whole
    require(len(whole) <= 10)
    return int(whole) * 100 + int(cents or "0")


def cents_pair(text, separator, *, parse):
    a, b = map(parse, text.split(separator))
    require(a <= b > 0)
    return a, b


def grant_scopes(text):
    parts = [part.strip() for part in text.split(",")]
    require(all(parts) and len(set(parts)) == len(parts))
    return tuple(parts)


def timestamp(local, zone):
    # Reject missing or doubled wall-clock instants at DST boundaries.
    first = local.replace(tzinfo=zone, fold=0)
    if first.utcoffset() != first.replace(fold=1).utcoffset():
        raise UnclearDeadline()
    return int(first.timestamp())


def zone_names(local, zone):
    # A browser writes EST, but GMT+1 or GMT+5:30 outside North America.
    # Only newer ones write GMT as GMT+0.
    local = local.replace(tzinfo=zone)
    offset = local.strftime("%z")
    offset = f"GMT{offset[0]}{int(offset[1:3])}:{offset[3:5]}".removesuffix(":00")
    return local.tzname(), offset, offset.removesuffix("+0")


def clock_hour(hour, marker):
    hour = int(hour)
    require(1 <= hour <= 12 and marker in ("AM", "PM"))
    return hour % 12 + (12 if marker == "PM" else 0)


def date_time(value, zone):
    # Credit pages may display only the date. Stop at the start of that
    # date rather than assuming the grant can be used throughout it.
    parts = re.fullmatch(r"([A-Z][a-z]{2}) ([0-9]{1,2}), ([0-9]{4})", value)
    if parts:
        # If midnight is skipped or repeated, fold=0 is the date's first instant.
        month, day, year = parts.groups()
        first = datetime(int(year), MONTH_NUMBERS.get(month, 0), int(day))
        midnight = first.replace(tzinfo=zone, fold=0)
        epoch = int(midnight.timestamp())
        if type(zone) not in (ZoneInfo, timezone) or midnight.utcoffset() != midnight.replace(fold=1).utcoffset():
            require(datetime.fromtimestamp(epoch, zone).date() == first.date())
        return epoch
    clock, shown = value.rsplit(" ", 1)
    parts = re.fullmatch(
        r"([A-Z][a-z]{2}) ([0-9]{1,2}), ([0-9]{4}), ([0-9]{1,2}):([0-9]{2}) ([AP]M)",
        clock,
    )
    require(parts)
    month, day, year, hour, minute, marker = parts.groups()
    local = datetime(
        int(year),
        MONTH_NUMBERS.get(month, 0),
        int(day),
        clock_hour(hour, marker),
        int(minute),
    )
    if (
        shown != local.replace(tzinfo=zone).tzname()
        and shown not in zone_names(local, zone)
        and shown not in zone_names(local.replace(fold=1), zone)
    ):
        require(
            re.fullmatch(
                r"(?:[A-Za-z]{2,5}|(?:GMT|UTC)[+-][0-9]{1,2}(?::[0-9]{2})?)",
                shown,
            )
        )
        key = getattr(zone, "key", None) or str(zone)
        raise TimeZoneMismatch(
            f"displayed time zone does not match --timezone {key!r}"
        )
    return timestamp(local, zone)


def next_reset(line, zone, now, *, today=None):
    match = re.fullmatch(
        r"Resets (?:at|([A-Za-z]{3,9})) ([0-9]{1,2}):([0-9]{2}) ([AP]M)", line
    )
    require(match)
    day, hour, minute, marker = match.groups()
    clock = datetime(2000, 1, 1, clock_hour(hour, marker), int(minute)).time()
    if today is None:
        today = datetime.fromtimestamp(now, zone).date()
    offsets = range(8)
    if day:
        require(day in WEEKDAY_NUMBERS)
        offsets = range((WEEKDAY_NUMBERS[day] - today.weekday()) % 7, 8, 7)
    for offset in offsets:
        date = today + timedelta(days=offset)
        local = datetime.combine(date, clock)
        real = []
        if offset == 0:
            # An earlier skipped or repeated clock time should not block
            # tomorrow's reset. Every real instant must be safely past.
            # A skipped spring-forward label is past once the clock jumps.
            bounds = []
            for fold in (0, 1):
                aware = local.replace(tzinfo=zone, fold=fold)
                epoch = aware.timestamp()
                if epoch in bounds:
                    continue
                bounds.append(int(epoch))
                if datetime.fromtimestamp(epoch, zone).replace(tzinfo=None) == local:
                    real.append(epoch)
            if real:
                if max(real) // 60 < now // 60:
                    continue
                if any(epoch // 60 == now // 60 for epoch in real):
                    raise ResetDue()
            else:
                lo, hi = min(bounds), max(bounds)
                if hi // 60 < now // 60:
                    continue
                if lo // 60 > now // 60:
                    # The jump is still ahead, wherever it falls between the bounds.
                    raise UnclearDeadline()
                base = datetime.fromtimestamp(lo, zone).utcoffset()
                while hi - lo > 1:
                    mid = (lo + hi) // 2
                    same = datetime.fromtimestamp(mid, zone).utcoffset() == base
                    lo, hi = (mid, hi) if same else (lo, mid)
                if hi // 60 < now // 60:
                    continue
                if hi // 60 == now // 60:
                    raise ResetDue()
        reset = int(real[0]) if len(real) == 1 else timestamp(local, zone)
        # A minute-only label cannot distinguish a pending reset from a stale one.
        if reset // 60 == now // 60:
            raise ResetDue()
        if reset > now:
            return reset
    raise ValueError()


def claude_meter(value, *, parse=dollars):
    if value.endswith("% used"):
        used = value[:-6]
        require(re.fullmatch(r"[0-9]{1,3}(?:\.[0-9]{1,6})?", used))
        left = 10000 - Fraction(used) * 100 if "." in used else 10000 - int(used) * 100
        require(0 <= left <= 10000)
        return int(left)
    require(value.endswith(" USD used"))
    used, total = cents_pair(value[:-9], " / ", parse=dollars if parse is None else parse)
    return (total - used) * 10000 // total


def meter_row(row, check=require_text):
    require(isinstance(row, (list, tuple)) and len(row) == 3)
    cells = []
    for cell in tuple(row):
        require(isinstance(cell, str))
        if "\u202f" in cell:
            # Newer browsers may write this narrow space before AM or PM.
            cell = str.replace(cell, "\u202f", " ")
        check(cell)
        if type(cell) is not str:
            cell = "".join((cell, ""))
            check(cell)
        cells.append(cell)
    return tuple(cells)


def fingerprint(data):
    return hashlib.sha256(json.dumps(data, separators=(",", ":"), ensure_ascii=True).encode()).hexdigest()


@contextlib.contextmanager
def discard_output():
    streams = {id(stream): stream for stream in (
        sys.stdout, sys.stderr, sys.__stdout__, sys.__stderr__
    )}.values()

    def flush():
        for stream in streams:
            if stream is not None:
                with contextlib.suppress(AttributeError, OSError, TypeError, ValueError):
                    stream.flush()

    copies = {}
    reclose = set()
    flush()
    try:
        for fd in (1, 2):
            try:
                copies[fd] = os.get_inheritable(fd), fcntl.fcntl(fd, fcntl.F_DUPFD_CLOEXEC, 3)
            except OSError as error:
                if error.errno != errno.EBADF:
                    raise
        null = os.open(os.devnull, os.O_WRONLY)
        try:
            if null < 3:
                duplicate = fcntl.fcntl(null, fcntl.F_DUPFD_CLOEXEC, 3)
                os.close(null)
                null = duplicate
            for fd in copies:
                os.dup2(null, fd)
            missing = [fd for fd in (1, 2) if fd not in copies]
            if missing:
                guard = os.open(os.devnull, os.O_RDONLY)
                try:
                    if guard < 3:
                        duplicate = fcntl.fcntl(guard, fcntl.F_DUPFD_CLOEXEC, 3)
                        os.close(guard)
                        guard = duplicate
                    for fd in missing:
                        os.dup2(guard, fd)
                        reclose.add(fd)
                finally:
                    os.close(guard)
            with open(null, "w", errors="ignore", closefd=False) as sink, \
                    contextlib.redirect_stdout(sink), contextlib.redirect_stderr(sink):
                try:
                    yield
                finally:
                    flush()
        finally:
            os.close(null)
    finally:
        def close(fd):
            with contextlib.suppress(OSError):
                os.close(fd)

        with contextlib.ExitStack() as cleanup:
            for fd in reclose:
                cleanup.callback(close, fd)
            for fd, (flag, copy) in copies.items():
                cleanup.callback(os.close, copy)
                cleanup.callback(os.dup2, copy, fd, inheritable=flag)


class InvalidCommand(ValueError):
    """The command can never succeed as written, whatever the page shows."""


class ReaderUnavailable(ValueError):
    """The page reader beside this file is missing or damaged."""


class CaptureFailed(ValueError):
    """The page reader raised an error before returning any readings."""


class ReadingsMalformed(ValueError):
    """The page reader returned rows outside the provider's format."""


class TimeZoneUnreadable(ValueError):
    """The local time zone database could not be read."""


class MeterMissing(ValueError):
    """A mapped meter label does not appear on the focused page."""


class DuplicateMeter(ValueError):
    """A mapped meter label appears more than once on the focused page."""


class TimeZoneMismatch(ValueError):
    """A displayed time zone suffix does not match the chosen IANA zone."""


class UnclearDeadline(ValueError):
    """A displayed deadline falls in a skipped or repeated local time."""


class ResetDue(ValueError):
    """A meter's reset is due or past, so its reading may be from an old window."""


class GrantMissing(ValueError):
    """The grant table was read, but no API grant matches --grant."""


class NoEligibleGrant(ValueError):
    """A scoped table was read, but it supplies no positive, current grant."""


class AmbiguousGrant(ValueError):
    """Grants are identical or share a current expiry, so their credit cannot be told apart."""


class GrantTooSmall(ValueError):
    """A positive grant balance is too small to measure in basis points."""


class ObservationUnwritten(ValueError):
    """The completed observation could not be written to standard output."""


def grants(source, rows, zone, now, grant, *, evidence=None):
    """Choose one independently attributable grant from a complete table."""
    require(source in ("anthropic", "openai"))
    require(isinstance(rows, list) and len(rows) <= 32)
    if source == "anthropic":
        require_text(grant)
    seen = set()
    matched = False
    first = None
    issued = {}
    when = cache(lambda value: date_time(value, zone))

    amount = cache(dollars)

    @cache
    def cents(text):
        return cents_pair(text, " of " if source == "anthropic" else " / ", parse=amount)

    scope_parts = cache(grant_scopes)
    cell_text = cache(require_text)

    for row in rows:
        require(isinstance(row, list) and len(row) == (5 if source == "anthropic" else 4))
        row = tuple(row)
        require(all(isinstance(cell, str) for cell in row))
        # Newer browsers may write a narrow space before AM or PM.
        row = tuple(str.replace(cell, "\u202f", " ") for cell in row)
        for cell in row:
            cell_text(cell, 256)
        if row in seen:
            raise AmbiguousGrant()
        seen.add(row)
        if source == "anthropic":
            name, balance, scope, expires, received = row
            left, total = cents(balance)
            scopes = scope_parts(scope)
            if name != grant or "API" not in scopes:
                continue
            matched = True
        else:
            received, state, balance, expires = row
            left, total = cents(balance)
            if state in ("Inactive", "Expired"):
                # Some providers omit the expiration of an inactive or expired award.
                start = when(received)
                require(start <= now)
                if expires != "-":
                    end = when(expires)
                    require(start <= end and (state != "Expired" or end <= now))
                continue
            require(state == "Active")
            scopes = ("API",)
        start = when(received)
        end = when(expires)
        require(start <= now and start <= end)
        if end <= now:
            continue
        # A zero and a positive row sharing an expiry are ambiguous too.
        # Never turn a small positive sum rounded to 0 bps into zero proof.
        if end in issued:
            raise AmbiguousGrant()
        issued[end] = (left, start, total, scopes)
        if left and (first is None or end < first):
            first = end
    if not matched and source == "anthropic":
        raise GrantMissing(grant)
    if first is None:
        raise NoEligibleGrant(
            "every matching grant is spent, inactive or expired. "
            "Select an account or grant with available credit" if rows
            else "it has no rows (the page may still be loading). "
            "Refresh the page and let it finish loading"
        )
    left, _, total, _ = issued[first]
    bps = left * 10000 // total
    # A single unscoped meter can report zero *usable* basis points.
    # A sub-unit balance never proves depletion for rollover, and cannot
    # be skipped to select a different grant.
    if bps == 0 and (evidence is not None or len(issued) != 1):
        raise GrantTooSmall()
    if evidence is not None:
        ordered = cache(sorted)

        def identity(end):
            _, start, total, scopes = issued[end]
            return fingerprint(["row-v1", evidence["scope_sha256"], start, end, total, ordered(scopes)])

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
        key, dest = mapping.rsplit("=", 1)
        require_text(key, compact=True)
        require(re.fullmatch("[a-zA-Z0-9_-]{1,96}", dest))
        require(key not in found and dest not in used)
        require(source == "claude" or key == ("weekly" if source == "grok" else "credit"))
        found[key] = dest
        used.add(dest)
    return found


def normalize(source, rows, zone, now, mappings, grant=None, account=None, *, mapped=None):
    windows = {}
    if mapped is None:
        mapped = destinations(source, mappings)
    if source in ("claude", "grok"):
        require(grant is None and account is None)
        by_label = {}
        resets = {}
        amount = cache(dollars)
        @cache
        def meter_bps(value):
            if value.endswith(" USD used"):
                return claude_meter(value, parse=amount)
            return claude_meter(value)
        today = None
        require(isinstance(rows, (list, tuple)))
        checked_rows = {}
        check = lru_cache(maxsize=32)(require_text)
        duplicated = {}
        try:
            for row in rows:
                key = id(row)
                if type(row) is tuple and len(row) == 3:
                    if all(type(cell) is str for cell in row):
                        key = row
                _, checked = checked_rows.pop(key, (None, None))
                if checked is None:
                    checked = meter_row(row, check)
                if isinstance(row, tuple):
                    if len(checked_rows) == 32:
                        del checked_rows[next(iter(checked_rows))]
                    checked_rows[key] = row, checked
                label = checked[0]
                if label in mapped:
                    if label in by_label:
                        duplicated[label] = None
                        if len(duplicated) == len(mapped):
                            break
                    by_label[label] = checked
        except ValueError:
            if not duplicated:
                raise
        if duplicated:
            raise DuplicateMeter(*duplicated)
        missing = [key for key in mapped if key not in by_label]
        if missing:
            raise MeterMissing(", ".join(map(repr, missing)))
    for key, dest in mapped.items():
        evidence = None
        if source in ("claude", "grok"):
            _, value, reset = by_label[key]
            if source == "claude":
                bps = meter_bps(value)
                end = resets.get(reset)
                if end is None:
                    if today is None:
                        today = datetime.fromtimestamp(now, zone).date()
                    end = resets[reset] = next_reset(reset, zone, now, today=today)
                if key == "24-hour limit":
                    require(
                        end <= now + 86400
                        or datetime.fromtimestamp(end, zone).replace(tzinfo=None)
                        <= datetime.fromtimestamp(now, zone).replace(tzinfo=None) + timedelta(days=1)
                    )
            else:
                require(value.endswith("% used"))
                match = re.fullmatch(
                    r"Resets ([A-Z][a-z]{2} [0-9]{1,2}, [0-9]{4}) \(UTC\)", reset
                )
                require(match)
                end = date_time(match[1], timezone.utc)
                if end // 60 <= now // 60:
                    raise ResetDue()
                require(now < end <= now + 7 * 86400)
                bps = claude_meter(value)
        else:
            require(source == "anthropic" or grant is None)
            if account is not None:
                require_text(account, compact=True)
                key = getattr(zone, "key", None) or str(zone)
                evidence = {"scope_sha256": fingerprint(["grant-v1", source, account, grant, key, dest])}
            bps, end = grants(source, rows, zone, now, grant, evidence=evidence)
        windows[dest] = {"remaining_bps": bps, "reset_at": end}
        if evidence is not None:
            windows[dest]["grant"] = evidence
    return {"version": 1, "observed_at": now, "windows": windows}


@contextlib.contextmanager
def reader_errors(kind):
    try:
        yield
    except BaseException as error:
        if type(error) is KeyboardInterrupt and not error.args:
            # Its traceback would also print the reader error it interrupted.
            raise error from None
        if isinstance(error, OSError) and error.errno in (errno.EMFILE, errno.ENFILE):
            raise
        raise kind() from None


class Parser(argparse.ArgumentParser):
    def error(self, message):
        for reason in (": invalid choice", ": ignored explicit argument"):
            if reason in message:
                message = message.split(reason, 1)[0] + reason
        raise InvalidCommand(message)


def main():
    cli = Parser(prog="dashboard.py", description=__doc__, allow_abbrev=False)
    cli.add_argument("source", choices=("claude", "grok", "anthropic", "openai"))
    cli.add_argument("--browser", required=True, choices=("chrome", "safari"))
    cli.add_argument(
        "--timezone", required=True,
        help="IANA time zone matching the page, for example America/New_York",
    )
    cli.add_argument("--account", help="exact organization button label for API grants")
    cli.add_argument("--grant", help="exact Anthropic API grant name")
    cli.add_argument(
        "--map",
        action="append",
        required=True,
        metavar="LABEL=WINDOW",
        help="meter label=window (use weekly=WINDOW for grok, credit=WINDOW for anthropic and openai); "
        "WINDOW is 1-96 letters, digits, '_' or '-'",
    )
    args, unknown = cli.parse_known_args()
    if unknown:
        # After the first unknown option, even a hyphen-prefixed word may be private.
        first = next((i for i, arg in enumerate(unknown) if arg.startswith("-")), None)
        raise InvalidCommand("unrecognized arguments: " + " ".join(
            arg.split("=", 1)[0] if i == first else "VALUE"
            for i, arg in enumerate(unknown)
        ))
    if (args.account is not None) != (args.source in ("anthropic", "openai")):
        raise InvalidCommand(
            "--account is required for anthropic and openai and not allowed for claude or grok"
        )
    if (args.grant is not None) != (args.source == "anthropic"):
        raise InvalidCommand(
            "--grant is required for anthropic and not allowed for other sources"
        )
    for value, compact, message in (
        (args.account, True, "--account must be 1-128 printable characters with single spaces and no leading or trailing spaces"),
        (args.grant, False, "--grant must be 1-128 printable characters"),
    ):
        if value is not None:
            try:
                require_text(value, compact=compact)
            except ValueError:
                raise InvalidCommand(message)
    invalid = f"--timezone {args.timezone!r} is not a valid IANA time zone"
    if not re.fullmatch(r"[A-Za-z0-9_+-]+(?:/[A-Za-z0-9_+-]+)*", args.timezone):
        raise InvalidCommand(invalid)
    try:
        zone = ZoneInfo(args.timezone)
    except (IsADirectoryError, NotADirectoryError):
        # A region such as America or a path below a zone, where the tzdata package is installed.
        raise InvalidCommand(invalid)
    except Exception as error:
        with reader_errors(TimeZoneUnreadable):
            if isinstance(error, (OSError, ValueError)):
                raise
            # Every database has UTC. Without it, no name could be found.
            ZoneInfo("UTC")
        raise InvalidCommand(invalid)
    try:
        # A mapping that can never be accepted must not cost a capture on every run.
        mapped = destinations(args.source, args.map)
    except Exception:
        raise InvalidCommand(
            "--map must use unique LABEL=WINDOW pairs. "
            "LABEL must be 1-128 printable characters with single spaces and no leading or trailing spaces; "
            "WINDOW is 1-96 letters, "
            "digits, '_' or '-' (weekly=WINDOW for grok, credit=WINDOW for anthropic and openai)"
        )
    with discard_output():
        with reader_errors(ReaderUnavailable):
            capture = runpy.run_path(str(Path(__file__).resolve().with_name("visible.py")))[
                "capture_dashboard"
            ]
            require(callable(capture))
        # A slow capture must not carry old usage past a reset into the next window.
        now = int(time.time())
        with reader_errors(CaptureFailed):
            rows = capture(args.browser, args.source, args.account)
        try:
            observation = json.dumps(
                normalize(args.source, rows, zone, now, args.map, args.grant, args.account, mapped=mapped)
            )
        except ValueError as error:
            if type(error) is ValueError:
                raise ReadingsMalformed() from None
            raise
        except BaseException:
            with reader_errors(ReadingsMalformed):
                raise
    try:
        # print() silently does nothing when standard output was closed at startup.
        require(sys.stdout is not None)
        output = observation + "\n"
        written = sys.stdout.write(output)
        while 0 <= written < len(output):
            more = sys.stdout.write(output[written:])
            if more <= 0:
                break
            written += more
        require(written == len(output))
        sys.stdout.flush()
    except (AttributeError, OSError, TypeError, ValueError):
        # Drop unsent text, or exit flushes it again, adds a traceback and changes the status.
        with contextlib.suppress(AttributeError, OSError, TypeError, ValueError):
            sys.stdout.close()
        raise ObservationUnwritten()


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        if isinstance(error, InvalidCommand):
            escaped = cache(repr)
            detail = "".join(
                ch if ch.isprintable() else escaped(ch)[1:-1]
                for ch in str(error).rstrip(".")[:257]
            )
            if len(detail) > 256:
                detail = detail[:253] + "..."
            message = (
                f"The page was not read because the command is invalid: {detail}. "
                "Run --help to list valid options."
            )
        elif isinstance(error, OSError) and error.errno in (errno.EMFILE, errno.ENFILE):
            message = (
                "The file descriptor limit was reached. "
                "Close unused files or programs, then run again."
            )
        elif isinstance(error, OSError):
            # Only discard_output() lets any other system error through.
            message = (
                "Output from the page reader could not be suppressed. "
                f"Check that {os.devnull} exists and is readable and writable, then run again."
            )
        else:
            templates = {
                ReaderUnavailable: (
                    "The page was not read because visible.py could not be loaded. "
                    "Restore it beside dashboard.py."
                ),
                CaptureFailed: (
                    "The page reader raised an error before returning readings. "
                    "Check the browser connection. Open the provider's usage page "
                    "in the selected browser, focus it and refresh it, then run again."
                ),
                ReadingsMalformed: (
                    "The page was read, but its rows do not match the provider's format. "
                    "Check the focused page and displayed time zone "
                    "(for API grants, also --account and any --grant). "
                    "Refresh the page, then run again."
                ),
                TimeZoneUnreadable: (
                    "The page was not read because the local time zone database "
                    "could not be read. Restore the system time zone data, then run again."
                ),
                MeterMissing: (
                    "The page was read, but no meter labeled {0} is visible. "
                    "Focus the provider's usage page, refresh it and let it finish loading, "
                    "or, for claude, correct the LABEL in --map. Then run again."
                ),
                DuplicateMeter: (
                    "The page was read, but more than one meter labeled {0} is visible. "
                    "Narrow the focused page or, for claude, choose a unique LABEL in --map."
                ),
                UnclearDeadline: (
                    "The page was read, but a clock change makes a displayed deadline ambiguous. "
                    "Refresh the page after the clock change and run again. "
                    "If the same time is still shown, set the computer's time zone to UTC, "
                    "refresh the page and run with --timezone UTC."
                ),
                ResetDue: (
                    "The page was read, but a meter resets this minute or its shown reset has passed. "
                    "Refresh the page after that reset and run again."
                ),
                GrantMissing: (
                    "The grant table was read, but no API grant named {0!r} is visible. "
                    "Select the right account or correct --grant. "
                    "Refresh the page and let it finish loading, then run again."
                ),
                NoEligibleGrant: (
                    "The grant table was read, but {0}, then run again."
                ),
                AmbiguousGrant: (
                    "The grant table was read, but two or more grants are identical or current grants "
                    "share an expiration time, "
                    "so their credit cannot be told apart. Refresh the page and run again. "
                    "If they are still shown, select an account or grant with an unshared "
                    "expiration time, then run again."
                ),
                GrantTooSmall: (
                    "The grant table was read, but a positive balance is too small "
                    "to measure in basis points. Select an account or grant with at least "
                    "0.01% of its credit remaining, then run again."
                ),
                ObservationUnwritten: (
                    "The page was read, but the completed observation "
                    "could not be written to standard output. Check that standard output "
                    "is open and writable, then run again."
                ),
                TimeZoneMismatch: (
                    "The page was read, but {0}. "
                    "Correct --timezone to match the page, then run again."
                ),
            }
            message = templates.get(
                type(error),
                "Check the focused page, account, grant and displayed time zone.",
            )
            if "{0" in message:
                message = message.format(
                    ", ".join(map(repr, error.args)) if isinstance(error, DuplicateMeter) else str(error)
                )
        sys.exit(f"No observation. {message}")
