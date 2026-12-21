#!/usr/bin/env python3
"""Show individual Z.ai GLM Coding Plan quotas from one fresh JSON response.

Read the original quota response from stdin, or explicitly pass --fetch
to make a single GET using ZAI_CODING_PLAN_KEY. No model call is made.
By default show reported windows with null for unverified reset times.
Use --map 5h=glm-short --map weekly=glm-week for spool observe. Each
selected window must have a future reset. Never replay saved responses.

Provider contracts in https://github.com/zai-org/ZCode/blob/main/
  docs/bigmodel-coding-plan-usage-quota.md
  packages/ui/src/lib/codingPlanQuotaPresentation.ts
"""

import argparse
from decimal import Decimal
from fractions import Fraction
import http.client
import json
import os
import re
import signal
import ssl
import sys
import time

MAX_BYTES = 256 * 1024
WINDOWS = os.name == "nt"
DURATIONS = {"5h": 5 * 3600, "weekly": 7 * 86400}


def require(ok):
    if not ok:
        raise ValueError()


def deadline(*_):
    raise TimeoutError()


def windows_fetch(timeout):
    # Windows has no SIGALRM. Keep the one-shot process bounded even if the
    # server keeps sending just enough bytes to reset the socket timeout.
    from concurrent.futures import Future
    from threading import Thread

    result = Future()

    def request():
        try:
            result.set_result(fetch())
        except Exception as error:
            result.set_exception(error)

    Thread(target=request, daemon=True).start()
    return result.result(timeout=timeout)


def fetch():
    key = os.environ["ZAI_CODING_PLAN_KEY"]
    require(0 < len(key) <= 1024 and key.isascii() and key.isprintable() and " " not in key)
    # A dedicated TLS context verifies the hostname and certificate without
    # enabling SSLKEYLOGFILE. http.client has no proxy or redirect handler.
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_default_certs()
    connection = http.client.HTTPSConnection("api.z.ai", timeout=6, context=context)
    try:
        # The monitor endpoint takes the raw plan key, without a Bearer prefix.
        connection.request("GET", "/api/monitor/usage/quota/limit", headers={"Authorization": key})
        response = connection.getresponse()
        require(response.status == 200)
        size = response.length
        require(size is None or 0 < size <= MAX_BYTES)
        raw = response.read(MAX_BYTES + 1)
        require(size is None or len(raw) == size)
        return raw
    finally:
        connection.close()


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs))
    return obj


def number(text):
    require(len(text) <= 64)
    if re.fullmatch(r"-?[0-9]+", text):
        return int(text)
    value = Decimal(text)
    require(value.is_finite() and abs(value.as_tuple().exponent) <= 128)
    return value


def limits(raw):
    require(0 < len(raw) <= MAX_BYTES)
    data = json.loads(
        raw.decode("utf-8"),
        object_pairs_hook=unique,
        parse_int=number,
        parse_float=number,
        parse_constant=number,
    )
    require(isinstance(data, dict) and "error" not in data)
    require("code" in data or "success" in data)
    if "code" in data:
        require(type(data["code"]) is int and data["code"] in (0, 200))
    require(data.get("success", True) is True)
    rows = data["data"]["limits"]
    require(isinstance(rows, list) and 1 <= len(rows) <= 32)
    return rows


def reset_time(milliseconds, now, period):
    # nextResetTime is optional. Expire at the start of the reported
    # second and reject timestamps outside this plan window.
    if type(milliseconds) is int:
        seconds = milliseconds // 1000
        if now < seconds <= now + DURATIONS[period]:
            return seconds
    return None


def readings(rows, now):
    windows = {}
    for row in rows:
        require(isinstance(row, dict) and isinstance(row["type"], str))
        if row["type"] not in ("TOKENS_LIMIT", "CREDIT_LIMIT"):
            continue  # MCP calls and unrelated allowances never fund model work.
        unit = row["unit"]
        require(type(unit) is int)
        if unit == 3:
            require(type(row["number"]) is int and row["number"] == 5)
            period = "5h"
        elif unit == 6:
            require(type(row.get("number", 1)) is int and row.get("number", 1) == 1)
            period = "weekly"
        else:
            continue
        require(period not in windows and row.get("disabled", False) is False)
        used = row["percentage"]
        require(type(used) in (int, Decimal) and 0 <= used <= 100)
        remaining = int((100 - Fraction(used)) * 100)
        windows[period] = {
            "remaining_bps": remaining,
            "reset_at": reset_time(row.get("nextResetTime"), now, period),
        }
    require(windows)
    return windows


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise ValueError()


def observe(argv):
    parser = Parser(
        description=__doc__,
        allow_abbrev=False,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--fetch", action="store_true", help="read the Z.ai quota endpoint")
    parser.add_argument("--map", action="append", default=[], metavar="PERIOD=WINDOW")
    args = parser.parse_args(argv)
    mappings = {}
    for mapping in args.map:
        period, target = mapping.split("=")
        require(period in DURATIONS and period not in mappings)
        require(re.fullmatch(r"[A-Za-z0-9_-]{1,96}", target) and target not in mappings.values())
        mappings[period] = target

    if args.fetch and WINDOWS:
        raw = windows_fetch(10)
    elif args.fetch:
        # A socket timeout alone would restart on every incoming byte.
        previous = signal.signal(signal.SIGALRM, deadline)
        try:
            signal.alarm(10)
            raw = fetch()
        finally:
            signal.alarm(0)
            signal.signal(signal.SIGALRM, previous)
    else:
        raw = sys.stdin.buffer.read(MAX_BYTES + 1)
    now = int(time.time())
    windows = readings(limits(raw), now)
    sample = {"version": 1, "observed_at": now}
    if mappings:
        selected = {target: windows[period] for period, target in mappings.items()}
        require(all(row["reset_at"] is not None for row in selected.values()))
        return dict(sample, windows=selected)
    return dict(sample, source="glm-coding-plan", windows=windows)


def main(argv):
    try:
        print(json.dumps(observe(argv), separators=(",", ":")))
        return 0
    except Exception:
        # Headers, provider messages, bodies and arguments are private.
        print(
            "No GLM quota reading. Check the plan, response and selected windows.", file=sys.stderr
        )
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
