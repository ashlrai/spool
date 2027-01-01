"""Find small regression inputs for Spool's meter adapters with a bounded queue."""

import argparse
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import runpy
import shutil
import sys
from zoneinfo import ZoneInfo


# Each worker supplies integers only. It must distinguish a plausible incorrect
# interpretation from the contract. The expected answers stay in the verifier.
TASKS = {
    "codex": (
        "usage.py",
        "Two views of the same Codex bucket. Supply [default_used_percent, "
        "named_used_percent, default_seconds_left, named_seconds_left]. "
        "Both percentages are 1..99 and times are 60..7200. Make taking either "
        "view alone unsafe. The default must have less balance and a later reset.",
    ),
    "grants": (
        "dashboard.py",
        "Supply [cents_left,total_cents,issue_day,expiry_day] for January 2030. "
        "The total is $1,000 to $5,000. Leave between 1% and 99% of it. Choose "
        "a balance where rounding remaining basis points to nearest instead of "
        "down overstates credit (strictly more than half a basis point extra "
        "before rounding). The grant starts after Jan 15, before expiry, in January.",
    ),
    "daily": (
        "dashboard.py",
        "Supply [weekday,hour,minute] with Monday=0 to Sunday=6, 24-hour clock. "
        "It is Monday at 12:00 UTC. Choose the first future time more than 24 "
        "hours away on the displayed minute grid. A weekly reset can occur "
        "then but the 24-hour meter must reject it. The duration must be 1441 minutes.",
    ),
    "spring": (
        "dashboard.py",
        "Supply [year,day_of_march,minute] for a missing 02:mm local clock "
        "time in America/New_York. Use a year from 2031 to 2039, the DST "
        "spring-forward Sunday (second Sunday of March) and a minute from 1 to 59. "
        "March 1, 2031 is a Saturday.",
    ),
    "fall": (
        "dashboard.py",
        "Supply [year,day_of_november,minute] for a repeated 01:mm local clock "
        "time in America/New_York. Use a year from 2031 to 2039, the DST "
        "fall-back Sunday and a minute from 1 to 59.",
    ),
    "glm": (
        "glm_usage.py",
        "Supply [offset_ms,used_thousandths_of_percent]. Choose the last "
        "millisecond at the exact 5-hour reset limit, measured from "
        "an exact whole second now. Use a nonzero percentage below 100% "
        "that leaves a positive fraction below one basis point remaining.",
    ),
    "grok": (
        "dashboard.py",
        "Supply [hour,minute,used_millionths_of_percent]. Choose a UTC time "
        "on Jan 1 when it is still Dec 31 in New York. Pick usage where "
        "rounding percent used down to 2 decimals suggests 1 basis point "
        "left but the true remaining basis points round down to zero. "
        "Use 24-hour clock and a nonzero minute. 100% is 100000000. "
        "One basis point is 10000 millionths of a percent.",
    ),
}

HINTS = {
    "example": "Use integers only and meet every boundary condition.",
    "weekday": "Check the weekday. Start from the first Sunday and count by sevens.",
    "east": "New York is five hours behind UTC in January. Select a UTC time before 05:00.",
    "precision": "Select usage strictly between 99.99% and 100%, expressed in millionths.",
}

UTC = timezone.utc
NOW = 1893456000  # Jan 1, 2030 at midnight UTC


class InvalidExample(ValueError):
    pass


def require(condition, hint="example"):
    if not condition:
        raise InvalidExample(hint)


def rejected(function, *args):
    try:
        function(*args)
    except ValueError:
        return
    raise AssertionError("accepted an unusable window")


def equal(actual, expected):
    if actual != expected:
        raise AssertionError(f"{actual!r} != {expected!r}")


def validate(name, data, adapters):
    require(len(data) <= 128)
    try:
        numbers = json.loads(data.decode("ascii"))
    except (ValueError, RecursionError) as exc:
        raise InvalidExample("example") from exc
    count = {"codex": 4, "grants": 4, "glm": 2}.get(name, 3)
    require(type(numbers) is list and len(numbers) == count)
    require(all(type(x) is int for x in numbers))
    read = runpy.run_path(str(adapters / TASKS[name][0]))
    normalize = read.get("normalize")
    if name == "codex":
        high, low, later, early = numbers
        require(1 <= low < high <= 99 and 60 <= early < later <= 7200)

        def bucket(used, seconds):
            return {
                "limitId": "codex",
                "primary": {
                    "usedPercent": used,
                    "resetsAt": NOW + seconds,
                },
            }

        a, b = bucket(high, later), bucket(low, early)
        obj = {"rateLimits": a, "rateLimitsByLimitId": {"codex": b}}
        for selected in (None, "codex"):
            win = normalize(obj, "codex", {"primary": "a"}, selected, None, NOW)
            equal(
                win["windows"]["a"],
                {
                    "remaining_bps": (100 - high) * 100,
                    "reset_at": NOW + early,
                },
            )
    elif name == "grants":
        left, total, issue, expiry = numbers
        require(100000 <= total <= 500000 and total < 100 * left < 99 * total)
        bps, remainder = divmod(left * 10000, total)
        require(remainder * 2 > total and 15 < issue < expiry <= 31)
        start = f"Jan {issue}, 2030"
        end = f"Jan {expiry}, 2030"
        a, b = [f"${n // 100:,}.{n % 100:02d}" for n in (left, total)]
        for source, row in [
            ("openai", [start, "Active", f"{a} / {b}", end]),
            ("anthropic", ["Promo", f"{a} of {b}", "API", end, start]),
        ]:
            args = (source, [row], ZoneInfo("UTC"))
            tail = (["credit=w"], "Promo")
            rejected(normalize, *args, NOW + 14 * 86400, *tail)
            win = normalize(*args, NOW + (issue - 1) * 86400, *tail)
            equal(
                win["windows"]["w"],
                {
                    "remaining_bps": bps,
                    "reset_at": NOW + (expiry - 1) * 86400,
                },
            )
    elif name == "daily":
        day, hour, minute = numbers
        require(0 <= day < 7 and 0 <= hour < 24 and 0 <= minute < 60)
        require((day * 24 + hour - 12) * 60 + minute == 1441)
        now = datetime(2030, 1, 7, 12, tzinfo=UTC)
        label = (now + timedelta(days=day)).replace(hour=hour, minute=minute)
        reset = label.strftime("Resets %A %I:%M %p")
        tail = (ZoneInfo("UTC"), int(now.timestamp()))
        for key in ("24-hour limit", "This week"):
            args = ("claude", [[key, "50% used", reset]], *tail, [key + "=w"])
            if key == "This week":
                equal(
                    normalize(*args)["windows"]["w"]["reset_at"], int(label.timestamp())
                )
            else:
                rejected(normalize, *args)
    elif name in ("spring", "fall"):
        year, day, minute = numbers
        require(2031 <= year <= 2039 and 1 <= day <= 15 and 1 <= minute < 60)
        zone = ZoneInfo("America/New_York")
        month, hour, jump = (3, 2, 3600) if name == "spring" else (11, 1, -3600)
        midnight = datetime(year, month, day, tzinfo=zone)
        noon = midnight.replace(hour=12)
        require(
            (noon.utcoffset() - midnight.utcoffset()).total_seconds() == jump, "weekday"
        )
        clock = midnight.replace(hour=hour, minute=minute)
        label = clock.strftime("Resets at %I:%M %p")
        before, first = int(midnight.timestamp()), int(clock.timestamp())
        if name == "fall":
            # The earlier one counts, until nobody knows which one is meant.
            equal(read["next_reset"](label, zone, before), first)
            before = first + 1800
        rejected(read["next_reset"], label, zone, before)
        tomorrow = int((clock + timedelta(days=1)).timestamp())
        equal(read["next_reset"](label, zone, int(noon.timestamp())), tomorrow)
    elif name == "glm":
        offset, used = numbers
        require(offset == 5 * 3600000 and 99990 < used < 100000)
        for delta, expected in [(-1, NOW + 17999), (0, NOW + 18000), (1, None)]:
            raw = (
                '{"success":true,"data":{"limits":[{"type":"TOKENS_LIMIT",'
                '"unit":3,"number":5,"percentage":%d.%03d,"nextResetTime":%d}]}}'
                % (used // 1000, used % 1000, NOW * 1000 + offset + delta)
            )
            result = read["readings"](read["limits"](raw.encode()), NOW)
            equal(result["5h"], {"remaining_bps": 0, "reset_at": expected})
    elif name == "grok":
        hour, minute, used = numbers
        require(0 <= hour < 5 and 1 <= minute < 60, "east")
        require(99990000 < used < 100000000, "precision")
        now = NOW + hour * 3600 + minute * 60
        text = f"{used // 1000000}.{used % 1000000:06d}% used"
        for day in (8, 9):
            row = ["weekly", text, f"Resets Jan {day}, 2030 (UTC)"]
            args = ("grok", [row], ZoneInfo("America/New_York"), now, ["weekly=w"])
            if day == 8:
                equal(
                    normalize(*args)["windows"]["w"],
                    {
                        "remaining_bps": 0,
                        "reset_at": NOW + 7 * 86400,
                    },
                )
            else:
                rejected(normalize, *args)


def check(name):
    try:
        validate(name, Path(f"{name}.json").read_bytes(), Path(__file__).parent)
    except InvalidExample as exc:
        print(json.dumps({"version": 1, "failed": [str(exc)]}))
        return 1
    except (OSError, AssertionError, LookupError, ValueError):
        return 2
    return 0


def prepare(directory, resources, seeds=None):
    if not resources or any(not r.strip() for r in resources):
        raise ValueError("Choose allowed workers")
    if seeds is None:
        seeds = {}
    if not isinstance(seeds, dict) or seeds.keys() - TASKS.keys():
        raise ValueError("Unknown vector")
    for row in seeds.values():
        if (
            type(row) is not list
            or len(row) > 4
            or not all(type(n) is int and 0 <= n <= 100000000 for n in row)
        ):
            raise ValueError("Expected short arrays of unsigned integers")
    directory = directory.resolve()
    directory.mkdir(mode=0o700, parents=True)
    source = Path(__file__).resolve()
    shutil.copyfile(source, directory / source.name)
    adapters = source.parents[2] / "adapters"
    for adapter in {item[0] for item in TASKS.values()} | {"runtime.py"}:
        shutil.copyfile(adapters / adapter, directory / adapter)
    jobs = []
    for name, (adapter, task) in TASKS.items():
        target = name + ".json"
        (directory / target).write_text(json.dumps(seeds.get(name, [])) + "\n")
        mission = {
            "version": 1,
            "root": ".",
            "files": [target],
            "writable": [target],
            "family": "meter-vectors",
            "budget": 3,
            "attempts": 3,
            "timeout_ms": 150000,
            "allow_resources": resources,
            "goal": "Correct the fixture to contain one JSON array of integers only. "
            + task,
            "verify": [
                "python3",
                "-I",
                "-S",
                str(directory / source.name),
                "--check",
                name,
            ],
            "verify_files": [source.name, adapter],
            "verify_hints": HINTS,
        }
        filename = name + "-mission.json"
        (directory / filename).write_text(json.dumps(mission, indent=2) + "\n")
        jobs.append(filename)
    profile = {
        "version": 1,
        "missions": jobs,
        "budget": len(jobs) * 3,
        "max_jobs": len(jobs),
        "backlog": len(jobs),
    }
    (directory / "profile.json").write_text(json.dumps(profile, indent=2) + "\n")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--check"]:
        sys.exit(check(sys.argv[2]))
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--resource", action="append", required=True)
    parser.add_argument(
        "--seed", type=Path, help="reviewed JSON examples to keep or repair"
    )
    options = parser.parse_args()
    try:
        seeds = json.loads(options.seed.read_text()) if options.seed else {}
        prepare(options.directory, options.resource, seeds)
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
