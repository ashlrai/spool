"""Normalize only Claude's visible offer labels and meter rows.

Input comes from the scoped Usage dialog. This process never changes an
account or reads a browser profile. Meter arithmetic lives in dashboard.py.
"""
import importlib.util
import json
import os
import re
import sys
import time
import zoneinfo
from datetime import datetime
from functools import lru_cache
from pathlib import Path
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

ROOT = Path(__file__).resolve().parent
# The import loader keeps the compiled code, so each run does not compile it again.
_DASHBOARD_PATH = ROOT / "dashboard.py"
_SPEC = importlib.util.spec_from_file_location("offers_dashboard", _DASHBOARD_PATH)
_DASHBOARD = sys.modules[_SPEC.name] = importlib.util.module_from_spec(_SPEC)
try:
    _SPEC.loader.exec_module(_DASHBOARD)
except FileNotFoundError:
    if _DASHBOARD_PATH.is_file():
        raise
    sys.exit("adapters/dashboard.py is missing. Restore it and run the command again.")
except SyntaxError:  # An interrupted write can leave dashboard.py cut short.
    sys.exit("adapters/dashboard.py is incomplete. Restore it and run the command again.")
METER = dict(vars(_DASHBOARD))
require = METER.get("require")
if require is None:  # An interrupted write can leave it empty too.
    sys.exit("adapters/dashboard.py is incomplete. Restore it and run the command again.")

MONTHS = {name: number for number, name in enumerate(
    ("Jan", "Feb", "Mar", "Apr", "May", "Jun",
     "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"), 1)}


@lru_cache(maxsize=64)
def plain_spaces(text):
    """Browsers may show a no-break space, such as before AM or PM."""
    if text.isascii():
        return text
    return re.sub("[\u00a0\u202f]", " ", text)


@lru_cache(maxsize=64)
def _claude_meter(text):
    try:
        return METER["claude_meter"](text)
    except ValueError:
        return None  # Cache partial amounts too. lru_cache does not keep exceptions.


@lru_cache(maxsize=64)
def _zone(name):
    require(name.isprintable())
    # ZoneInfo's own path check lets "../_/name" leave the time zone folder, and
    # "." or empty parts, as in "./America/New_York", open a zone under another name.
    # Drive syntax such as "C:/name" can leave the folder on Windows.
    # Windows can ignore trailing spaces and recognize device names in any folder.
    for part in name.split("/"):
        require(part and not part.endswith(" "))
        require(not re.fullmatch(r"CON|PRN|AUX|NUL|CLOCK\$|CONIN\$|CONOUT\$|(?:COM|LPT)[0-9⁰¹²³]+", part, re.I))
    require("." not in name and "\\" not in name and ":" not in name)
    for folder in map(Path, zoneinfo.TZPATH):
        candidate = folder / name
        if candidate.exists():
            resolved = candidate.resolve()
            require(resolved.is_file() and folder.resolve() in resolved.parents)
            break
    return ZoneInfo(name)


@lru_cache(maxsize=64)
def _resolve_year(year, stamp, tz, zone):
    try:
        month = MONTHS.get(stamp[:3], 0)
        local = datetime.strptime(f"{year} {month} {stamp[4:-3]}", "%Y %m %d %I:%M")
        hour = local.hour % 12 + (12 if stamp.endswith("PM") else 0)
        local = local.replace(hour=hour)
        if tz and tz not in METER["zone_names"](local, zone):
            return None
        return METER["timestamp"](local, zone)
    except ValueError:
        return None  # A clock change in one year must not reject the other.


@lru_cache(maxsize=64)
def _date_parts(label):
    parts = re.fullmatch(
        r"([A-Z][a-z]{2} [1-9][0-9]?), ([1-9][0-9]?)(:[0-9]{2})? ([AP]M) (\S+)",
        label
    )
    require(parts)
    return parts.groups()


def _end_time(label, zone, now, *, pacific=False):
    """Resolve a yearless, minute-granularity promotional deadline."""
    day, hour, minutes, am_pm, tz = _date_parts(plain_spaces(label))
    if pacific:
        require(tz == "PT")
        zone, tz = _zone("America/Los_Angeles"), None
    else:
        require(minutes is not None)
    stamp = f"{day} {hour}{minutes or ':00'} {am_pm}"
    first = datetime.fromtimestamp(now, zone)
    resolved = True
    passed = False
    for year in [first.year, first.year + 1]:
        end = _resolve_year(year, stamp, tz, zone)
        if end is None:
            resolved = False
        elif now < end <= now + 100 * 86400:
            return end
        elif now < end:
            break
        else:
            passed = True
    if day == "Feb 29" and not (resolved or passed):
        resolved = _resolve_year(2024, stamp, tz, zone) is not None
    require(resolved or passed)
    raise ValueError("date not within 100 days")


_END_TIMES = {}


def _store(cache, key, value):
    if key not in cache and len(cache) >= 64:
        del cache[next(iter(cache))]
    cache[key] = value


def _reuse(cache, key, now):
    hit = cache.get(key)
    if hit is not None and hit[0] <= now < hit[1]:
        cache[key] = (now, *hit[1:])
        return hit[-1]


def end_time(label, zone, now, *, pacific=False):
    """Reuse a resolved deadline while time moves toward it."""
    require(isinstance(label, str) and 8 <= len(label) <= 40)
    key = (label, zone, pacific)
    end = _reuse(_END_TIMES, key, now)
    if end is not None:
        return end
    end = _end_time(label, zone, now, pacific=pacific)
    _store(_END_TIMES, key, (now, end))
    return end


_NEXT_RESETS = {}


def next_reset(label, zone, now):
    """Reuse a resolved meter reset while time moves toward it."""
    key = (label, zone)
    reset = _reuse(_NEXT_RESETS, key, now)
    if reset is not None:
        return reset
    reset = METER["next_reset"](label, zone, now)
    _store(_NEXT_RESETS, key, (now, reset))
    return reset


_DUET_WINDOWS = {}


def _duet_windows(duet_rows, zone, now):
    """Reuse normalized Duet windows while time moves toward their resets."""
    key = (tuple(tuple(row) for row in duet_rows), zone)
    cached = _reuse(_DUET_WINDOWS, key, now)
    if cached is not None:
        return {name: dict(win) for name, win in cached.items()}
    windows = ["Claude Duet credit=duet-week", "24-hour limit=duet-day"][:len(duet_rows)]
    result = METER["normalize"]("claude", duet_rows, zone, now, windows)["windows"]
    earliest = min(win["reset_at"] for win in result.values())
    _store(_DUET_WINDOWS, key,
           (now, earliest, {name: dict(win) for name, win in result.items()}))
    return result


@lru_cache(maxsize=64)
def _row_cells(first, second, third):
    require(all(len(v) <= 85 for v in (first, second, third)))
    row = [plain_spaces(v) for v in (first, second, third)]
    require(all(v.isprintable() for v in row))
    row = [v.strip() for v in row]
    require(row[0] in {"This week", "Claude Duet credit", "24-hour limit", "Fable", "Claude Fable"})
    return tuple(row)


class IncompleteWeeklyRow(ValueError):
    pass


def parse(panel, now):
    require(isinstance(panel, dict))
    require(set(panel) == {"timezone", "rows", "weekly_reset", "boost_until", "claim_by"})
    tz = panel["timezone"]
    require(type(tz) is str and 1 <= len(tz) <= 96)
    zone = _zone(tz)
    rows = panel["rows"]
    require(isinstance(rows, list) and len(rows) <= 5)
    keys = {}
    for row in rows:
        require(isinstance(row, list) and len(row) == 3)
        require(all(type(v) is str for v in row))
        row = list(_row_cells(*row))
        require(row[0] not in keys)
        keys[row[0]] = row
    weekly = keys.get("This week")
    if weekly is None or not weekly[1]:
        raise IncompleteWeeklyRow
    require(weekly[1].endswith("% used"))
    bps = _claude_meter(weekly[1])
    require(bps is not None)
    # Its time starts with the first use, as with Duet's day below.
    if not weekly[2] and bps != 10000:
        raise IncompleteWeeklyRow
    reset = next_reset(weekly[2], zone, now) if weekly[2] else now + 900
    require(all(type(panel[k]) is str for k in ["weekly_reset", "boost_until", "claim_by"]))
    expires = end_time(panel["weekly_reset"], zone, now) if panel["weekly_reset"] else None
    boost = deadline = None
    if panel["boost_until"] or panel["claim_by"]:
        boost = end_time(panel["boost_until"], zone, now, pacific=True)
        deadline = (expires if expires is not None and panel["claim_by"] == panel["weekly_reset"]
                    else end_time(panel["claim_by"], zone, now))
        require(deadline <= boost)
        require(expires in (None, deadline))
    # Both Duet windows are required. They are separate from the account's
    # weekly subscription, and never provide evidence for a reset.
    duet = {}
    credit = keys.get("Claude Duet credit")
    day = keys.get("24-hour limit")
    if credit and all(credit) and day:
        _, used, end = day
        # The 24 hours start with the first use. Until then the page shows no end
        # for them, and this reading only stands in until the next one.
        unused = bool(used) and not end and _claude_meter(used) == 10000
        if all(day) or unused:
            duet_rows = [credit] if unused else [credit, day]
            duet = _duet_windows(duet_rows, zone, now)
            if unused:
                duet["duet-day"] = {"remaining_bps": 10000, "reset_at": now + 900}
    return {"version": 1, "observed_at": now, "remaining_bps": bps, "reset_at": reset,
            "weekly_expires_at": expires, "boost_until": boost,
            "holiday_weekly": expires is not None and expires == deadline, "duet": duet}


def _unique_object(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs))
    return obj


if __name__ == "__main__":
    try:
        if len(sys.argv) > 1:
            sys.exit("adapters/offers.py reads JSON from standard input and takes no arguments. "
                     "Pipe the Usage dialog labels to stdin.")
        try:
            if sys.stdin.isatty():
                sys.exit("adapters/offers.py reads JSON from standard input. "
                         "Pipe the Usage dialog labels to stdin.")
            raw = bytearray()
            while len(raw) < 8193:
                chunk = sys.stdin.buffer.read(8193 - len(raw))
                if chunk is None:  # A non-blocking pipe can pause after a complete object.
                    raise BlockingIOError
                if not chunk:
                    break
                raw.extend(chunk)
        except (AttributeError, OSError, ValueError):  # Standard input is closed or cannot be read.
            sys.exit("Claude offer labels could not be read from standard input. "
                     "Pipe the Usage dialog object to it and run the command again.")
        if len(raw) > 8192:
            sys.exit("Claude offer labels were longer than 8192 bytes. "
                     "Send only labels from the Usage dialog.")
        if b"\x00" in raw:
            sys.exit("Claude offer labels were not valid UTF-8 JSON. "
                     "Encode the Usage dialog object as UTF-8 and run the command again.")
        offer = json.loads(raw.decode("utf-8-sig"), object_pairs_hook=_unique_object)
        if not isinstance(offer, dict):
            sys.exit("Claude offer labels were not a JSON object. "
                     "Pipe the Usage dialog object itself to standard input.")
        output = json.dumps(parse(offer, int(time.time())), separators=(",", ":"))
        try:
            print(output)
            sys.stdout.flush()
        except (AttributeError, OSError, ValueError) as exc:  # Standard output is closed or cannot be written.
            try:
                fd = sys.stdout.fileno()
            except (AttributeError, OSError, ValueError):
                pass
            else:
                devnull = os.open(os.devnull, os.O_WRONLY)
                try:
                    os.dup2(devnull, fd)
                finally:
                    os.close(devnull)
            if isinstance(exc, BrokenPipeError):
                sys.exit("Claude offer output could not be written because the output reader closed. "
                         "Run the command again.")
            sys.exit("Claude offer output could not be written. "
                     "Check the output destination and run the command again.")
    except (json.JSONDecodeError, UnicodeDecodeError) as exc:
        if isinstance(exc, json.JSONDecodeError):
            if exc.msg == "Extra data":
                sys.exit("Claude offer JSON was followed by extra data. "
                         "Pipe one Usage dialog object per run.")
            if (exc.pos < len(exc.doc)
                    and not exc.msg.startswith("Unterminated string")
                    and not (exc.msg == "Invalid \\uXXXX escape"
                             and re.fullmatch(r"\\?u[0-9a-fA-F]{0,4}", exc.doc[exc.pos:]))
                    and not (exc.msg == "Expecting value"
                             and any(word.startswith(exc.doc[exc.pos:])
                                     for word in ("true", "false", "null")))):
                sys.exit("Claude offer labels were not valid JSON. "
                         "Pipe a valid Usage dialog JSON object to standard input.")
        if isinstance(exc, UnicodeDecodeError) and exc.reason != "unexpected end of data":
            sys.exit("Claude offer labels were not valid UTF-8. "
                     "Encode the Usage dialog object as UTF-8 and run the command again.")
        sys.exit("Claude offer labels arrived empty or cut short. Read the Usage dialog again.")
    except IncompleteWeeklyRow:
        sys.exit('The "This week" row is missing or incomplete. '
                 "Send the full row from the Claude Usage dialog, "
                 "including the percentage used and reset time when shown.")
    except ZoneInfoNotFoundError:
        sys.exit("Claude offer time zone was not found. Send a name such as America/New_York, "
                 "or install this computer's time zone data.")
    except Exception as exc:
        if exc.args == ("date not within 100 days",):
            sys.exit("A Claude offer date is not within the next 100 days in this time zone. "
                     "Read the Usage dialog again and send the labels shown now.")
        sys.exit("Could not confirm Claude offer labels. "
                 "Check the Usage dialog format or update adapters/offers.py.")
