#!/usr/bin/env python3
"""Show individual Z.ai GLM Coding Plan quotas from one fresh JSON response.

Read the original quota response from stdin, or explicitly pass --fetch
to make a single GET using ZAI_CODING_PLAN_KEY. No model call is made.
By default show reported windows with null for unverified reset times.
Use --summary to diagnose both periods without creating an observation.
Use --map 5h=glm-short --map weekly=glm-week for spool observe. Each
selected window must have a future reset. Never replay saved responses.

Provider contracts in https://github.com/zai-org/ZCode/blob/main/
  docs/bigmodel-coding-plan-usage-quota.md
  packages/ui/src/lib/codingPlanQuotaPresentation.ts
"""

import argparse
from concurrent.futures import TimeoutError as FutureTimeout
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


class QuotaError(ValueError):
    """Fixed operator guidance only. Never interpolate provider data or arguments."""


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


def trust():
    """Verify every certificate, without SSLKEYLOGFILE."""
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_default_certs()
    # Python from python.org comes to a Mac with no root certificates. Use the
    # set that macOS itself maintains, so a fresh computer can connect.
    if (
        sys.platform == "darwin"
        and not context.cert_store_stats()["x509_ca"]
        and not ssl.get_default_verify_paths().capath
    ):
        context.load_verify_locations("/etc/ssl/cert.pem")
    return context


def refuse(status):
    """Explain a refusal, sent as the HTTP status or as the envelope code."""
    if status in (401, 403):
        raise QuotaError("Check that the personal Coding Plan key is active and authorized.")
    if status == 429:
        raise QuotaError("Quota checks are rate limited. Wait before checking again.")


def fetch():
    key = os.environ.get("ZAI_CODING_PLAN_KEY", "")
    if not (0 < len(key) <= 1024 and key.isascii() and key.isprintable() and " " not in key):
        raise QuotaError(
            "Set ZAI_CODING_PLAN_KEY to the personal Coding Plan key without a prefix."
        )
    # A dedicated TLS context verifies the hostname and certificate without
    # enabling SSLKEYLOGFILE. http.client has no proxy or redirect handler.
    connection = http.client.HTTPSConnection("api.z.ai", timeout=6, context=trust())
    try:
        # The monitor endpoint takes the raw plan key, without a Bearer prefix.
        connection.request("GET", "/api/monitor/usage/quota/limit", headers={"Authorization": key})
        response = connection.getresponse()
        refuse(response.status)
        if response.status != 200:
            raise QuotaError("The quota service did not return a reading. Try again later.")
        size = response.length
        require(size is None or 0 < size <= MAX_BYTES)
        try:
            raw = response.read(MAX_BYTES + 1)
        except http.client.IncompleteRead:
            raise QuotaError(
                "The quota response was cut short. Check your connection and try again."
            )
        if size is not None and len(raw) != size:
            # A bounded read returns early without an error when the server hangs up.
            raise QuotaError(
                "The quota response was cut short. Check your connection and try again."
            )
        return raw
    finally:
        connection.close()


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs))
    return obj


def integer(text):
    require(len(text) <= 64)
    return int(text)


def number(text):
    require(len(text) <= 64)
    value = Decimal(text)
    require(value.is_finite() and abs(value.as_tuple().exponent) <= 128)
    return value


def limits(raw):
    require(0 < len(raw) <= MAX_BYTES)
    data = json.loads(
        raw.decode("utf-8"),
        object_pairs_hook=unique,
        parse_int=integer,
        parse_float=number,
        parse_constant=number,
    )
    require(isinstance(data, dict) and "error" not in data)
    require("code" in data or "success" in data)
    if "code" in data:
        require(type(data["code"]) is int)
        refuse(data["code"])
        require(data["code"] in (0, 200))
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


def summary_state(row, reset, now, period):
    if reset is not None:
        return "exhausted" if row["percentage"] == 100 else "reported"
    milliseconds = row.get("nextResetTime")
    if milliseconds is None:
        return "reset_missing"
    if type(milliseconds) is int and now - DURATIONS[period] <= milliseconds // 1000 <= now:
        return "reset_elapsed"
    return "reset_invalid"


def readings(rows, now, *, summary=False):
    windows = {}
    for row in rows:
        require(isinstance(row, dict) and isinstance(row["type"], str))
        if row["type"] not in ("TOKENS_LIMIT", "CREDIT_LIMIT"):
            continue  # MCP calls and unrelated allowances never fund model work.
        unit = row["unit"]
        require(type(unit) is int)
        period = None
        if unit in (3, 6):
            # Only a weekly row may omit its count.
            count = row["number"] if unit == 3 else row.get("number", 1)
            require(type(count) is int)
            period = {(3, 5): "5h", (6, 1): "weekly"}.get((unit, count))
        if period is None:
            raise QuotaError(
                "An unrecognized model quota is present. Check the plan in Z.ai before retrying."
            )
        if period in windows:
            raise QuotaError("Duplicate quota periods. Check the plan in Z.ai before retrying.")
        if row.get("disabled") is True:
            windows[period] = {"state": "disabled"}
            continue
        require(row.get("disabled", False) is False)
        used = row["percentage"]
        require(type(used) in (int, Decimal) and 0 <= used <= 100)
        remaining = int((100 - Fraction(used)) * 100)
        reset = reset_time(row.get("nextResetTime"), now, period)
        windows[period] = {"remaining_bps": remaining, "reset_at": reset}
        if summary:
            windows[period]["state"] = summary_state(row, reset, now, period)
    if not windows:
        raise QuotaError("No model quota found. Check the personal Coding Plan and key type.")
    if summary:
        return {period: windows.get(period, {"state": "missing"}) for period in DURATIONS}
    return windows


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise QuotaError("Use --summary for display or --map PERIOD=WINDOW for collection.")


def observe(argv):
    parser = Parser(
        description=__doc__,
        allow_abbrev=False,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--fetch", action="store_true", help="read the Z.ai quota endpoint")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--map", action="append", default=[], metavar="PERIOD=WINDOW")
    mode.add_argument("--summary", action="store_true", help="show both periods and reset issues")
    args = parser.parse_args(argv)
    mappings = {}
    for mapping in args.map:
        period, _, target = mapping.partition("=")
        if (
            period not in DURATIONS
            or period in mappings
            or not re.fullmatch(r"[A-Za-z0-9_-]{1,96}", target)
            or target in mappings.values()
        ):
            raise QuotaError(
                "A --map value was not accepted. Use --map 5h=WINDOW or --map weekly=WINDOW, "
                "with each period and window once. Name windows with 1 to 96 letters, digits, "
                "underscores or hyphens."
            )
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
        if not raw:
            raise QuotaError(
                "No quota response arrived on stdin. Pipe in a fresh response or add --fetch."
            )
    now = int(time.time())
    windows = readings(limits(raw), now, summary=args.summary)
    sample = {"version": 1, "observed_at": now}
    if args.summary:
        # Never use the ledger's windows field, even when both periods look complete.
        return dict(sample, source="glm-coding-plan", periods=windows)
    if mappings:
        selected = {target: windows.get(period, {}) for period, target in mappings.items()}
        if any(window.get("state") == "disabled" for window in selected.values()):
            raise QuotaError("A quota period is disabled. Inspect with --summary.")
        if any(window.get("reset_at") is None for window in selected.values()):
            raise QuotaError(
                "A selected period or future reset is missing. Inspect with --summary."
            )
        return dict(sample, windows=selected)
    # A disabled period has no reading. Leave it out, like a missing one.
    windows = {
        period: window for period, window in windows.items() if window.get("state") != "disabled"
    }
    if not windows:
        raise QuotaError("A quota period is disabled. Inspect with --summary.")
    return dict(sample, source="glm-coding-plan", windows=windows)


def main(argv):
    try:
        print(json.dumps(observe(argv), separators=(",", ":")))
        return 0
    except QuotaError as error:
        reason = str(error)
    except (TimeoutError, FutureTimeout):
        reason = "Quota check timed out. Check connectivity to api.z.ai and try again."
    except (OSError, http.client.HTTPException):
        reason = "Could not read the quota response. Check your connection and TLS settings."
    except Exception:
        reason = "Check the fresh quota response and selected windows."
    print("No GLM quota reading.", reason, file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
