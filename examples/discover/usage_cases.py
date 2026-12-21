"""Check small numerical witnesses against the trusted offline usage reader."""

from datetime import datetime, timezone
import json
from pathlib import Path
import runpy


FAMILY = "usage-consistency"
PINS = [Path(__file__).resolve().parents[2] / "adapters/usage.py"]
TARGETS = {
    "codex-flags": (
        "Supply [flags], a six-bit integer 0..63. Bits 1, 2, 4 mean ordinary usage "
        "allowed, has permission, enabled. Bits 8, 16, 32 mean spend control reached, "
        "disabled, permission denied. Start with all three permissions on and all three "
        "blocks off. Flip exactly one bit so one view must veto a positive balance."
    ),
    "agy-collision": (
        "Supply [first,second], two different uppercase masks for the six letters of "
        "gemini. Bits 1,2,4,8,16,32 select letters left to right. Each integer 1..63 "
        "must select exactly two letters. Select exactly one letter in common. The "
        "resulting case-insensitive group collision must invalidate an otherwise "
        "eligible reading when the second group is disabled."
    ),
    "codex-duration": (
        "Supply [short_minutes,long_minutes,seconds_left]. Two Codex views agree on "
        "the reset but disagree on the duration. Use a short duration of 1..300 minutes "
        "and a strictly larger whole multiple up to 10080 minutes. Choose the last "
        "whole second strictly inside the shorter duration, measured from now."
    ),
    "agy-envelope": (
        "Supply [short_bps,week_bps,short_minutes,week_minutes] for a positive Google "
        "quota snapshot. The short balance must be twice the weekly balance, both "
        "1..9999 basis points. The short reset is 1..300 minutes away. Put the weekly "
        "reset exactly two days after that. Either a command or top-level error must "
        "veto this otherwise valid snapshot."
    ),
    "agy-disabled": (
        "Supply [short_ppm,week_ppm,hours,minutes,seconds]. Fractions are in millionths "
        "(1000000 is full). The disabled five-hour bucket still displays more than "
        "half but no more than full. Leave a positive weekly fraction smaller than one "
        "basis point (100 millionths). Weekly reset is in 120..167 hours plus 1..59 "
        "minutes and 1..59 seconds. Only a true weekly zero can explain the disabled bucket."
    ),
    "agy-offset": (
        "Supply [hour,minute,second,millisecond,west_hours,west_minutes] for a local "
        "reset on Dec 31 2029. Use 24-hour time, hour 0..23, minute and second 0..59, "
        "millisecond 1..999. The zone is behind UTC by 1..12 hours plus 15, 30 or 45 "
        "minutes. Choose a time that becomes Jan 1 2030 00:00:00 UTC plus those "
        "milliseconds. Discarding fractions makes it stale at midnight. One second "
        "later it must pass."
    ),
}

RETRY = {
    "codex-flags": "Return one integer inside an array. Start from 7 and XOR with "
                   "a single power of two from 1 through 32.",
    "agy-envelope": "Use exactly four integers. The fourth equals the third plus "
                    "2880 minutes. The first equals twice the second in basis points.",
}

NOW = 1893456000  # Jan 1 2030, 00:00:00 UTC
READER = runpy.run_path(str(PINS[0]))


def check(function, args, expected):
    # Only a deliberate reader rejection satisfies a negative control. A broken
    # adapter is a failed oracle check, never an invitation to edit the input.
    try:
        value = READER[function](*args)
    except ValueError as exc:
        if expected is None:
            return
        raise AssertionError("reader rejected a valid control") from exc
    except Exception as exc:
        raise AssertionError("reader failed during a control") from exc
    if expected is None or json.dumps(value, sort_keys=True) != json.dumps(
        expected, sort_keys=True
    ):
        raise AssertionError("reader disagrees with the usage contract")


def decode(data):
    try:
        return READER["decode"](json.dumps(data).encode("ascii"))
    except Exception as exc:
        raise AssertionError("reader failed to decode a valid document") from exc


def reading(bps, reset):
    return {"remaining_bps": bps, "reset_at": reset}


def codex(default, named, reset, valid):
    def view(changes):
        return {"limitId": "codex", "primary": {"usedPercent": 25, "resetsAt": reset}, **changes}

    obj = decode({"rateLimits": view(default), "rateLimitsByLimitId": {"codex": view(named)}})
    expected = None
    if valid:
        expected = {"version": 1, "observed_at": NOW, "windows": {"p": reading(7500, reset)}}
    for selector in (None, "codex"):
        check("normalize", (obj, "codex", {"primary": "p"}, selector, None, NOW), expected)


def codex_flags(mask):
    fields = (
        "ordinaryUsageAllowed",
        "hasPermission",
        "enabled",
        "spendControlReached",
        "disabled",
        "permissionDenied",
    )
    flags = {name: bool(mask & (1 << i)) for i, name in enumerate(fields)}
    codex(flags, {}, NOW + 3600, False)
    codex({}, flags, NOW + 3600, False)
    allowed = {name: i < 3 for i, name in enumerate(fields)}
    codex(allowed, allowed, NOW + 3600, True)


def codex_duration(short, long, seconds):
    reset = NOW + seconds

    def duration(minutes):
        return {"primary": {"usedPercent": 25, "resetsAt": reset, "windowDurationMins": minutes}}

    codex(duration(short), duration(long), reset, False)
    for invalid in (True, 0, float(short)):
        codex(duration(short), duration(invalid), reset, False)
    for other in (duration(short), duration(None), {}):
        codex(duration(short), other, reset, True)


def google(short=8000, week=5000, first=3600, last=86400, name="Gemini Models"):
    def bucket(period, bps, delay):
        stamp = datetime.fromtimestamp(NOW + delay, timezone.utc).isoformat()
        return {"window": period, "remaining_fraction": bps / 10000, "reset_time": stamp}

    group = {"name": name, "buckets": [bucket("5h", short, first), bucket("weekly", week, last)]}
    command = {"name": "usage", "data": {"groups": [group]}}
    return {"status": "SUCCESS", "num_turns": 0, "command": command}


def agy(data, short, week, *, disabled=False, exhausted=False, other=False):
    """Check both the dispatch observation and the separate display interpretation."""
    obj = decode(data)
    name = data["command"]["data"]["groups"][0]["name"]
    sample = inventory = None
    if week is not None:
        fast = {"state": "disabled" if disabled else "unknown"}
        if short is not None:
            fast = dict(short, state="reported")
            sample = {"version": 1, "observed_at": NOW, "windows": {"s": short, "w": week}}
        slow = dict(week, state="exhausted" if exhausted else "reported")
        row = {"name": name, "5h": fast, "weekly": slow}
        rows = [row]
        inventory = {"version": 1, "source": "agy", "observed_at": NOW, "groups": rows}
        if other:
            blocked = {"state": "disabled"}
            rows.append({"name": "Preview", "5h": blocked, "weekly": blocked})
        if disabled and exhausted:
            sample = {
                "version": 1,
                "observed_at": NOW,
                "windows": {"w": week},
                "disabled_windows": ["s"],
            }
    check("normalize", (obj, "agy", {"5h": "s", "weekly": "w"}, None, name, NOW), sample)
    check("agy_inventory", (obj, NOW), inventory)


def agy_collision(first, second):
    def label(mask):
        return "".join(c.upper() if mask & (1 << i) else c for i, c in enumerate("gemini"))

    data = google(name=label(first))
    groups = data["command"]["data"]["groups"]
    groups.append(dict(groups[0], name=label(second), disabled=True))
    agy(data, None, None)
    groups[-1]["name"] = "Preview"
    agy(data, reading(8000, NOW + 3600), reading(5000, NOW + 86400), other=True)


def agy_envelope(short, week, first, last):
    data = google(short, week, first * 60, last * 60)
    agy(data, reading(short, NOW + first * 60), reading(week, NOW + last * 60))
    for section in (data, data["command"]):
        section["error"] = {"message": "synthetic error"}
        agy(data, None, None)
        del section["error"]


def agy_disabled(short, tiny, hours, minutes, seconds):
    delay = hours * 3600 + minutes * 60 + seconds
    data = google(last=delay)
    fast, slow = data["command"]["data"]["groups"][0]["buckets"]
    fast.update(disabled=True, remaining_fraction=short / 1000000)
    del fast["reset_time"]
    # Both fractions round down to 0 bps. Only the second is an explicit zero.
    for ppm in (tiny, 0):
        slow["remaining_fraction"] = ppm / 1000000
        agy(data, None, reading(0, NOW + delay), disabled=True, exhausted=ppm == 0)


def agy_offset(hour, minute, second, ms, west, extra):
    data = google()
    fast = data["command"]["data"]["groups"][0]["buckets"][0]
    week = reading(5000, NOW + 86400)
    for step in (0, 1):
        fast["reset_time"] = (
            f"2029-12-31T{hour:02}:{minute:02}:{second + step:02}.{ms:03}-{west:02}:{extra:02}"
        )
        agy(data, reading(8000, NOW + 1) if step else None, week)


def evaluate(case):
    if type(case) is not list or not 1 <= len(case) <= 16:
        return set()
    if not all(type(n) is int and 0 <= n < 2**31 for n in case):
        return set()
    if len(case) == 1:
        if (case[0] ^ 7) in (1, 2, 4, 8, 16, 32):
            codex_flags(*case)
            return {"codex-flags"}
    elif len(case) == 2:
        a, b = case
        if (
            a < 64
            and b < 64
            and all(bin(m).count("1") == n for m, n in ((a, 2), (b, 2), (a & b, 1)))
        ):
            agy_collision(*case)
            return {"agy-collision"}
    elif len(case) == 3:
        a, b, seconds = case
        if 1 <= a < b <= 10080 and a <= 300 and b % a == 0 and seconds == a * 60 - 1:
            codex_duration(*case)
            return {"codex-duration"}
    elif len(case) == 4:
        short, week, first, last = case
        if 0 < short == 2 * week < 10000 and 1 <= first <= 300 and last == first + 2880:
            agy_envelope(*case)
            return {"agy-envelope"}
    elif len(case) == 5:
        short, tiny, h, m, s = case
        if (
            500000 < short <= 1000000
            and 1 <= tiny < 100
            and 120 <= h <= 167
            and 1 <= m <= 59
            and 1 <= s <= 59
        ):
            agy_disabled(*case)
            return {"agy-disabled"}
    elif len(case) == 6:
        h, m, s, ms, west, extra = case
        if (
            h < 24
            and m < 60
            and s == 0
            and 1 <= ms <= 999
            and 1 <= west <= 12
            and extra in (15, 30, 45)
            and (h + west) * 60 + m + extra == 1440
        ):
            agy_offset(*case)
            return {"agy-offset"}
    return set()
