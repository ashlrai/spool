"""Mine reviewed adapter rules for regression witnesses, never worker-supplied code.

Only these three pinned modules run. The AST reader recognizes narrow rule shapes
and records their provenance. Calendar and integer controls below are independent
of the extracted limits. An unknown rule or a failed control stops the checker.
"""

import ast
from calendar import timegm
from datetime import datetime, timedelta, timezone
from decimal import Decimal
import json
from pathlib import Path
import runpy


FAMILY = "usage-edges"
ROOT = Path(__file__).resolve().parents[2] / "adapters"
PINS = [ROOT / name for name in ("dashboard.py", "glm_usage.py", "usage.py")]
UTC = timezone.utc
START = datetime(2031, 12, 28, tzinfo=UTC)
NOW = timegm(START.utctimetuple())
# The last day of a Grok week. Its page names only the day.
LAST_DAY = datetime(2032, 3, 1, tzinfo=UTC)
# Independent plan specification, expressed in hours.
PERIODS = {"5h": 5, "weekly": 7 * 24}


def number(node):
    """Only positive integer literals and their products are duration constants."""
    if isinstance(node, ast.Constant) and type(node.value) is int and 0 < node.value < 2**40:
        return node.value
    if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Mult):
        return number(node.left) * number(node.right)
    raise ValueError("unrecognized adapter constant")


def mine(sources):
    trees = {name: ast.parse(text) for name, text in sources.items()}
    targets, origins = {}, {}

    def find(module, function, kind, predicate):
        tree = trees[module]
        if function:
            tree, = (f for f in tree.body if isinstance(f, ast.FunctionDef) and f.name == function)
        node, = (n for n in ast.walk(tree) if isinstance(n, kind) and predicate(n))
        return node

    def edge(name, module, node, goal):
        origins[name] = (module, node.lineno, ast.unparse(node))
        targets[name] = goal

    def clock(module, function, variable):
        return find(module, function, ast.Compare, lambda n: (
            ast.unparse(n.left) == "now" and len(n.ops) == 2
            and isinstance(n.ops[0], ast.Lt) and isinstance(n.ops[1], ast.LtE)
            and ast.unparse(n.comparators[0]) == variable
        ))

    board, glm, usage = "dashboard.py", "glm_usage.py", "usage.py"
    grok = clock(board, "normalize", "end")
    horizon = grok.comparators[1]
    if not (isinstance(horizon, ast.BinOp) and isinstance(horizon.op, ast.Add)
            and ast.unparse(horizon.left) == "now" and number(horizon.right) == 7 * 86400):
        raise ValueError("review the Grok horizon")
    edge("grok-horizon", board, grok,
         "Supply [year,month,day] for the latest Grok weekly reset date accepted at "
         "midnight UTC on December 28, 2031. Resets occur at UTC midnight, at most "
         "one week ahead. Moving the observation one second earlier must reject it.")
    edge("grok-expiry", board, grok,
         "Supply [year,month,day,hour,minute,second] in UTC for the last observation "
         "that can use a Grok balance whose page names March 1, 2032 as the day it "
         "resets. It names no hour, so the balance counts until that day is over. "
         "Whole seconds, 24-hour clock. One second later it is expired.")

    rule = find(glm, "reset_time", ast.BoolOp, lambda n: (
        isinstance(n.op, ast.And) and ast.unparse(n) ==
        "now < seconds and milliseconds <= (now + DURATIONS[period]) * 1000"))
    divisor = find(glm, "reset_time", ast.BinOp, lambda n: (
        isinstance(n.op, ast.FloorDiv) and ast.unparse(n.left) == "milliseconds"))
    table = find(glm, None, ast.Assign, lambda n: ast.unparse(n.targets[0]) == "DURATIONS").value
    if not isinstance(table, ast.Dict) or number(divisor.right) != 1000:
        raise ValueError("review GLM clock units")
    for key, value in zip(table.keys, table.values):
        if not isinstance(key, ast.Constant) or key.value not in PERIODS:
            raise ValueError("unknown GLM period")
        period = key.value
        if number(value) != PERIODS[period] * 3600 or f"glm-{period}-last" in targets:
            raise ValueError("review GLM duration")
        edge(f"glm-{period}-last", glm, value,
             f"Supply [period_minutes,whole_seconds_ahead,extra_milliseconds] for the GLM "
             f"{period} window. A weekly window is seven days. Find the latest reset "
             "accepted at the exact nominal window end in milliseconds. Extra milliseconds "
             "are 0..999. One millisecond later "
             "must be rejected.")
    edge("glm-future", glm, rule,
         "Supply [period_minutes,whole_seconds_ahead,extra_milliseconds] for the GLM "
         "five-hour window. Now is a whole second. Find the earliest reset still strictly "
         "in the future after truncating milliseconds. Extra milliseconds are 0..999. "
         "One millisecond earlier must be stale.")

    codex = clock(usage, "codex_window", "reset")
    shared = clock(usage, "normalize", "reset")
    last = timegm(datetime.max.utctimetuple())
    if any(number(n.comparators[1]) != last for n in (codex, shared)):
        raise ValueError("review the CLI reset ceiling")
    edge("cli-ceiling", usage, codex,
         "Supply [year,month,day,hour,minute,second] for the last whole second UTC "
         "representable using a four-digit Gregorian year and a 24-hour clock. Both "
         "Codex and Claude must accept this deadline and reject one second later.")

    fraction = find(usage, "remaining_bps", ast.IfExp, lambda n: (
        ast.unparse(n.test) == "fraction" and isinstance(n.body, ast.BinOp)))
    used = find(board, "claude_meter", ast.BinOp, lambda n: (
        isinstance(n.op, ast.Sub) and ast.unparse(n.right) == "Fraction(used) * 100"))
    credit = find(board, "grants", ast.BinOp, lambda n: (
        isinstance(n.op, ast.FloorDiv) and ast.unparse(n.right) == "total"))
    if (not isinstance(fraction.body.op, ast.Mult) or ast.unparse(fraction.body.left) != "exact"
            or not isinstance(credit.left, ast.BinOp) or not isinstance(credit.left.op, ast.Mult)
            or ast.unparse(credit.left.left) != "left"
            or any(number(n) != 10000 for n in (fraction.body.right, used.left, credit.left.right))):
        raise ValueError("review basis-point conversion")
    edge("google-first", usage, fraction,
         "Supply [remaining_parts_per_million]. Find the smallest positive Google "
         "remaining fraction in millionths of the full allowance that funds one whole "
         "basis point. One part per million less must round down to zero.")
    edge("percent-last", board, used,
         "Supply [whole_percent_used,millionths_of_one_percent_used] for the greatest "
         "usage that still leaves one whole basis point. The second field is 0..999999. "
         "Increasing usage by one millionth of one percent must leave zero whole basis "
         "points across Claude CLI, the dashboard and GLM.")
    edge("credit-unit", board, credit,
         "Supply [original_cents,remaining_cents] for a USD grant of any size with exactly "
         "one basis point left. After spending one more cent the balance must still "
         "be positive but round down to zero whole basis points. Use integer cents.")
    return targets, origins


TARGETS, ORIGINS = mine({p.name: p.read_bytes() for p in PINS})
BOARD, GLM, USAGE = (runpy.run_path(str(p)) for p in PINS)


def check(function, args, expected):
    # None denotes a required ValueError, never an accepted null response.
    try:
        result = function(*args)
    except ValueError as exc:
        if expected is None:
            return
        raise AssertionError("valid boundary rejected") from exc
    if expected is None or json.dumps(result, sort_keys=True) != json.dumps(expected, sort_keys=True):
        raise AssertionError("adapter disagrees with boundary control")


def reading(bps, end):
    return {"remaining_bps": bps, "reset_at": end}


def snapshot(now, bps, end):
    return {"version": 1, "observed_at": now, "windows": {"w": reading(bps, end)}}


def grok(now, day):
    stamp = day.strftime("Resets %b %d, %Y (UTC)")
    begins = timegm(day.utctimetuple())
    for delta in (-1, 0, 1):
        at = now + timedelta(seconds=delta)
        epoch = timegm(at.utctimetuple())
        valid = at < day + timedelta(days=1) and day <= at + timedelta(weeks=1)
        # On the day itself nobody says the hour, so a reading holds for a quarter of one.
        reset = begins if at < day else min(epoch + 900, begins + 86400)
        args = ("grok", [["weekly", "25% used", stamp]], UTC, epoch, ["weekly=w"])
        check(BOARD["normalize"], args, snapshot(epoch, 7500, reset) if valid else None)


def cli(provider, percent, reset, expected):
    if provider == "codex":
        body = {"rateLimits": {"primary": {"usedPercent": percent, "resetsAt": reset}}}
        label = "primary"
    else:
        body = {"rate_limits": {"five_hour": {"used_percentage": percent, "resets_at": reset}}}
        label = "five_hour"
    check(USAGE["normalize"], (body, provider, {label: "w"}, None, None, NOW), expected)


def calendar_case(case):
    try:
        stamp = datetime(*case, tzinfo=UTC)
    except (ValueError, OverflowError):
        return set()
    if len(case) == 3 and stamp - START == timedelta(weeks=1):
        grok(START, stamp)
        return {"grok-horizon"}
    if len(case) == 6 and LAST_DAY + timedelta(days=1) - stamp == timedelta(seconds=1):
        grok(stamp, LAST_DAY)
        return {"grok-expiry"}
    if len(case) == 6 and stamp == datetime.max.replace(microsecond=0, tzinfo=UTC):
        reset = timegm(stamp.utctimetuple())
        for provider in ("codex", "claude"):
            for end in (reset - 1, reset, reset + 1):
                cli(provider, 25, end, snapshot(NOW, 7500, end) if end <= reset else None)
        return {"cli-ceiling"}
    return set()


def glm(period, offset_ms, percent, bps, end):
    row = dict(type="TOKENS_LIMIT", unit=3 if period == "5h" else 6,
               number=5 if period == "5h" else 1, percentage=percent,
               nextResetTime=NOW * 1000 + offset_ms)
    check(GLM["readings"], ([row], NOW), {period: reading(bps, end)})


def glm_clock(minutes, seconds, millis):
    if millis >= 1000:
        return set()
    for period, hours in PERIODS.items():
        if minutes != hours * 60:
            continue
        offset = seconds * 1000 + millis
        limit = hours * 3600
        if period == "5h" and offset == 1000:
            target = "glm-future"
        elif offset == limit * 1000:
            target = f"glm-{period}-last"
        else:
            return set()
        for value in (offset - 1, offset, offset + 1):
            reset = NOW + value // 1000 if 1000 <= value <= limit * 1000 else None
            glm(period, value, 25, 7500, reset)
        return {target}
    return set()


def percentage(whole, micro):
    amount = whole * 10**6 + micro
    if micro < 10**6 and 100 * 10**6 - amount == 10000:
        for value in (amount - 1, amount, amount + 1):
            used = Decimal(value).scaleb(-6)
            left = (100 * 10**6 - value) // 10000
            check(BOARD["claude_meter"], (f"{used:f}% used",), left)
            cli("claude", used, NOW + 1, snapshot(NOW, left, NOW + 1))
            glm("5h", 1000, used, left, NOW + 1)
        return {"percent-last"}
    return set()


def credit(total, left):
    if left <= 1 or left * 10000 != total:
        return set()

    def money(value):
        return f"${value // 100}.{value % 100:02}"

    for cents in (left - 1, left, left + 1):
        balance = money(cents), money(total)
        for source in ("openai", "anthropic"):
            row = (["Dec 1, 2031", "Active", " / ".join(balance), "Jan 1, 2032"]
                   if source == "openai" else
                   ["Example", " of ".join(balance), "API", "Jan 1, 2032", "Dec 1, 2031"])
            expected = snapshot(NOW, int(Decimal(cents) * 10000 / total), timegm((2032, 1, 1, 0, 0, 0)))
            check(BOARD["normalize"], (source, [row], UTC, NOW, ["credit=w"], "Example"), expected)
    return {"credit-unit"}


def evaluate(case):
    if type(case) is not list or any(type(n) is not int or not 0 <= n < 2**31 for n in case):
        return set()
    if len(case) == 1 and case[0] * 10000 == 10**6:
        for ppm in (case[0] - 1, case[0], case[0] + 1):
            quota = {"remaining_fraction": Decimal(ppm).scaleb(-6),
                     "reset_time": "2031-12-28T00:00:01Z"}
            args = ({"quota": {"period": quota}}, "antigravity", {"period": "w"}, None, None, NOW)
            check(USAGE["normalize"], args, snapshot(NOW, ppm // 100, NOW + 1))
        return {"google-first"}
    if len(case) == 2:
        return percentage(*case) or credit(*case)
    if len(case) == 3:
        return glm_clock(*case) or calendar_case(case)
    if len(case) == 6:
        return calendar_case(case)
    return set()
