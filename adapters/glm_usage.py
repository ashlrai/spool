#!/usr/bin/env python3
"""Show individual Z.ai GLM Coding Plan quotas from one fresh JSON response.

Read the original quota response from stdin, or explicitly pass --fetch
to make a single GET using ZAI_CODING_PLAN_KEY. No model call is made.
By default show reported windows with null for unverified reset times.
Use --summary to diagnose both periods without creating an observation.
Use --map 5h=glm-short --map weekly=glm-week for spool observe. Each
selected window must have a future reset, or be unused and name none: its
time starts with the first use. Never replay saved responses.

Provider contracts in https://github.com/zai-org/ZCode/blob/main/
  docs/bigmodel-coding-plan-usage-quota.md
  packages/ui/src/lib/codingPlanQuotaPresentation.ts
"""

import argparse
from collections import namedtuple
from concurrent.futures import TimeoutError as FutureTimeout
from contextlib import ExitStack
from decimal import Decimal
from functools import lru_cache
import http.client
import json
import os
import re
import signal
import socket
import ssl
import stat
import sys
import time


if not globals().get("READY"):
    import runpy
    from pathlib import Path

    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

MAX_BYTES = 256 * 1024
MAX_NUMBER_CHARS = 64
WINDOWS = os.name == "nt"
DURATIONS = {"5h": 5 * 3600, "weekly": 7 * 86400}
WINDOW_NAME = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_-]{0,95}")
NO_READING = "The quota service did not return a reading. Try again later."
CUT_SHORT = "The quota response was cut short. Check your connection and try again."
INVALID_JSON = (
    "The quota response is not valid JSON. "
    "Use one UTF-8 JSON object without a byte order mark."
)
MISSING = object()
# Spool shows a reason to somebody who never started this script.
LOOK = "Look at both with python3 -I glm_usage.py --fetch --summary in the folder of pool.json."
# Every fetch of this process shares one context.
trust = lru_cache(maxsize=None)(trust)


class QuotaError(ValueError):
    """Fixed operator guidance only. Never interpolate provider data or arguments."""


def plan_error(message):
    return QuotaError(message + " Check the plan in Z.ai before retrying.")


def require(ok):
    if not ok:
        raise ValueError()


class Deadline(BaseException):
    """Not an OSError: socket.create_connection would drop it and try the next address."""


def deadline(*_):
    raise Deadline()


def windows_fetch(timeout):
    # Windows has no SIGALRM. Keep the one-shot process bounded even if the
    # server keeps sending just enough bytes to reset the socket timeout.
    # The first entry is the connection, or None if the timeout came first.
    connections = []
    key = plan_key()  # A delayed worker must not read another job's key.
    pending = background(lambda: None if connections else fetch(connections, key))
    try:
        return pending.result(timeout=timeout)
    except FutureTimeout:
        connections.append(None)
        connection = connections[0]
        if connection is not None:
            connection.auto_open = False  # close() alone lets request() reconnect.
            close_quietly(connection.close)
        raise


def alarm_in_use():
    if signal.getsignal(signal.SIGALRM) != signal.SIG_DFL:
        return True
    try:
        return signal.getitimer(signal.ITIMER_REAL) != (0, 0)
    except (AttributeError, OSError):
        return True


def refuse(status):
    """Explain a refusal, sent as the HTTP status or as the envelope code."""
    if status in (401, 403):
        raise QuotaError("Z.ai does not take this key. Copy the one under Plan Overview of your Personal Coding Plan.")
    if status == 429:
        raise QuotaError("Quota checks are rate limited. Wait before checking again.")
    raise QuotaError(NO_READING)


def plan_key():
    return os.environ.get("ZAI_CODING_PLAN_KEY", "")


def close_quietly(close):
    try:
        close()
    except OSError:
        pass


def fetch(connections=None, key=None):
    if key is None:
        key = plan_key()
    if not (0 < len(key) <= 1024 and key.isascii() and key.isprintable() and " " not in key):
        raise QuotaError(
            "ZAI_CODING_PLAN_KEY is missing or invalid. Use the personal Coding Plan key "
            "(1 to 1024 printable ASCII characters) without a prefix, spaces or line breaks."
        )
    # A dedicated TLS context verifies the hostname and certificate without
    # enabling SSLKEYLOGFILE. http.client has no redirect handler.
    address, proxy = way_to("api.z.ai")
    connection = http.client.HTTPSConnection(address, timeout=6, context=trust())
    if proxy is not None:
        connection.set_tunnel("api.z.ai", headers=proxy)
    response_close = MISSING
    try:
        if connections is not None:
            connections.append(connection)
            if connections[0] is None:  # Timed out while preparing TLS.
                raise TimeoutError()
        connection.set_debuglevel(0)  # Inherited HTTP tracing would print the key.
        # The monitor endpoint takes the raw plan key, without a Bearer prefix.
        connection.request("GET", "/api/monitor/usage/quota/limit", headers={"Authorization": key})
        if connections is not None and connections[-1] is None:
            raise TimeoutError()  # Timed out while sending the request.
        response = connection.getresponse()
        # With Connection: close, the response owns the socket.
        response_close = response.close
        if connections is not None and connections[-1] is None:
            raise TimeoutError()  # Timed out while waiting for headers.
        if 300 <= response.status < 400:
            raise QuotaError(
                "The quota service redirected the request. Check whether the Z.ai quota endpoint changed."
            )
        if response.status != 200:
            refuse(response.status)
        size = response.length
        if size is not None and size > MAX_BYTES:
            raise QuotaError("The quota response is too large.")
        if size is not None and size < 0:
            raise QuotaError(NO_READING)  # A negative length would make read() unbounded.
        try:
            raw = b"" if size == 0 else response.read(MAX_BYTES + 1)
        except (http.client.IncompleteRead, ConnectionResetError):
            raise QuotaError(CUT_SHORT)
        if size is not None and len(raw) != size:
            # A bounded read returns early without an error when the server hangs up.
            raise QuotaError(CUT_SHORT)
        if not raw:
            # An empty 200 is no reading, not a bad response for somebody to check.
            raise QuotaError(NO_READING)
        return raw
    finally:
        try:
            if response_close is not MISSING:
                close_quietly(response_close)
        finally:
            close_quietly(connection.close)


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise QuotaError("The quota response contains duplicate JSON keys.")
    return obj


@lru_cache(maxsize=32)
def integer(text):
    return int(text)


Real = namedtuple("Real", "text")
cached_real = lru_cache(maxsize=32)(Real)


def integer_token(text):
    # An oversized reset still counts as a supplied time. Keep it out of the cache.
    return integer(text) if len(text) <= MAX_NUMBER_CHARS else Real(text)


def decimal_token(text):
    # An unused decimal can span most of the response. Keep it out of the cache.
    return cached_real(text) if len(text) <= MAX_NUMBER_CHARS else Real(text)


def constant(_):
    raise QuotaError(INVALID_JSON)


@lru_cache(maxsize=32)
def number(text):
    require(len(text) <= MAX_NUMBER_CHARS)
    value = Decimal(text)
    require(value.is_finite() and abs(value.as_tuple().exponent) <= 128)
    return value


DECODER = json.JSONDecoder(
    object_pairs_hook=unique,
    parse_int=integer_token,
    parse_float=decimal_token,
    parse_constant=constant,
)
ENCODER = json.JSONEncoder(separators=(",", ":"))


@lru_cache(maxsize=32)
def reason_json(reason):
    return ENCODER.encode({"version": 1, "reason": reason})


def limits(raw):
    if len(raw) > MAX_BYTES:
        raise QuotaError("The quota response is too large.")
    require(len(raw) > 0)
    try:
        data = DECODER.decode(raw.decode("utf-8"))
    except RecursionError:
        raise QuotaError(
            "The quota response is nested too deeply to read. "
            "Use the unmodified response from Z.ai."
        )
    if not isinstance(data, dict):
        raise QuotaError(
            "The quota response must be a JSON object. "
            "Use the full response from Z.ai."
        )
    try:
        code = data["code"]
    except KeyError:
        code = MISSING
    else:
        if type(code) is not int:
            raise QuotaError("The code field in the quota response must be an integer.")
        if code not in (0, 200):
            refuse(code)
    success = data.get("success", MISSING)
    if success is False:
        raise QuotaError(NO_READING)
    if "error" in data:
        raise QuotaError("The quota service reported an error. Try again later.")
    if code is MISSING and success is MISSING:
        raise QuotaError(
            "The quota response is missing both the code and success fields. "
            "Use the full response from Z.ai."
        )
    if success is not True and success is not MISSING:
        raise QuotaError(
            "Invalid success flag in the quota response. "
            "Check for true or false without quotes."
        )
    payload = data.get("data")
    rows = payload.get("limits") if isinstance(payload, dict) else None
    if not isinstance(rows, list) or len(rows) > 32:
        raise QuotaError("The quota response must contain a data.limits list with at most 32 entries.")
    return rows


def reset_time(milliseconds, now, period):
    # nextResetTime is optional. Expire at the start of the reported
    # second and reject timestamps outside this plan window.
    if type(milliseconds) is int:
        seconds = milliseconds // 1000
        if now < seconds and milliseconds <= (now + DURATIONS[period]) * 1000:
            return seconds
    return None


def summary_state(milliseconds, used, reset, now, period):
    if reset is not None:
        return "exhausted" if used == 100 else "reported"
    if milliseconds is None:
        return "reported" if used == 0 else "reset_missing"
    if (
        type(milliseconds) is int
        and (now - DURATIONS[period]) * 1000 <= milliseconds
        and milliseconds // 1000 <= now
    ):
        return "reset_elapsed"
    return "reset_invalid"


def readings(rows, now, *, summary=False, mapped=False):
    windows = {}
    periods = set()
    for row in rows:
        if not isinstance(row, dict):
            raise plan_error("A quota entry must be an object.")
        try:
            kind = row["type"]
        except KeyError:
            kind = None
        if not isinstance(kind, str):
            raise plan_error("A quota entry type is missing or is not a string.")
        if kind not in ("TOKENS_LIMIT", "CREDIT_LIMIT"):
            continue  # MCP calls and unrelated allowances never fund model work.
        unit = row.get("unit")
        # Only a weekly row may omit its count.
        count = row.get("number", 1 if unit == 6 else None)
        period = None
        if type(unit) is int and type(count) is int:
            period = {(3, 5): "5h", (6, 1): "weekly"}.get((unit, count))
        if period is None:
            raise plan_error("An unrecognized model quota is present.")
        if period in periods:
            raise plan_error("Duplicate quota periods.")
        periods.add(period)
        disabled = row.get("disabled", False)
        if disabled is True:
            if summary or mapped:
                windows[period] = {"state": "disabled"}
            continue
        if disabled is not False:
            raise QuotaError(
                "Invalid disabled flag on a model quota. Check for true or false without quotes."
            )
        used = row.get("percentage")
        if type(used) is Real:
            try:
                used = number(used.text)
            except (ArithmeticError, ValueError):
                used = None
        if type(used) not in (int, Decimal) or not (0 <= used <= 100):
            raise plan_error("A model quota percentage is missing or invalid.")
        numerator, denominator = used.as_integer_ratio()
        remaining = (100 * denominator - numerator) * 100 // denominator
        milliseconds = row.get("nextResetTime")
        reset = reset_time(milliseconds, now, period)
        if mapped and used == 0 and milliseconds is None:
            # Keep this. Z.ai names a reset only after the first use. Without a reading Spool
            # gives the plan no job, so nothing uses it, and no reading would ever come.
            # It claims no reset. It stands in until the next reading.
            reset = int(now) + 300
        windows[period] = {"remaining_bps": remaining, "reset_at": reset}
        if summary:
            windows[period]["state"] = summary_state(milliseconds, used, reset, now, period)
    if not periods:
        raise QuotaError("No model quota found. Check the personal Coding Plan and key type.")
    if all(window.get("state") == "disabled" for window in windows.values()):
        raise QuotaError(
            "All reported model quotas are disabled. Check Plan Overview in Z.ai before retrying."
        )
    if summary:
        return {period: windows.get(period, {"state": "missing"}) for period in DURATIONS}
    return windows


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise QuotaError(
            "Arguments were not accepted. Use standard input or --fetch for a fresh response. "
            "Use --summary for display or --map PERIOD=WINDOW for collection."
        )


PARSER = Parser(
    description=__doc__,
    allow_abbrev=False,
    formatter_class=argparse.RawDescriptionHelpFormatter,
)
PARSER.add_argument("--fetch", action="store_true", help="read the Z.ai quota endpoint")
mode = PARSER.add_mutually_exclusive_group()
mode.add_argument("--map", action="append", default=[], metavar="PERIOD=WINDOW")
mode.add_argument("--summary", action="store_true", help="show both periods and reset issues")


@lru_cache(maxsize=8)
def parse_arguments(argv):
    args = PARSER.parse_args(argv)
    mappings = {}
    for mapping in args.map:
        period, _, target = mapping.partition("=")
        if (
            period not in DURATIONS
            or period in mappings
            or not WINDOW_NAME.fullmatch(target)
            or target in mappings.values()
        ):
            raise QuotaError(
                "A --map value was not accepted. Use --map 5h=WINDOW or --map weekly=WINDOW, "
                "with each period and window once. Name windows with 1 to 96 ASCII letters, digits, "
                "underscores or hyphens, not starting with a hyphen."
            )
        mappings[period] = target
    return args, mappings


def observe(argv):
    args, mappings = parse_arguments(tuple(argv))

    if args.fetch and (WINDOWS or alarm_in_use()):
        raw = windows_fetch(10)
    elif args.fetch:
        # A socket timeout alone would restart on every incoming byte.
        try:
            previous = signal.signal(signal.SIGALRM, deadline)
        except ValueError:
            raw = windows_fetch(10)
        else:
            try:
                signal.alarm(10)
                raw = fetch()
            finally:
                signal.alarm(0)
                signal.signal(signal.SIGALRM, previous)
    else:
        suffix = " Pipe in a fresh response or add --fetch."
        try:
            stdin = sys.stdin.buffer
            if stdin.isatty():
                problem = "Standard input is a terminal, not a quota response."
            else:
                descriptor = stdin.fileno()
                before = os.fstat(descriptor)
                mode = before.st_mode
                if stat.S_ISREG(mode):
                    problem = "Standard input is a saved file, not a fresh quota response."
                else:
                    require(stat.S_ISFIFO(mode) or stat.S_ISSOCK(mode))
                    with ExitStack() as cleanup:
                        cleanup.callback(os.close, os.dup(descriptor))
                        try:
                            read = stdin.read
                            # A late worker must not take the next response from the same pipe.
                            timed_out = False
                            pending = background(lambda: None if timed_out else read(MAX_BYTES + 1))
                            raw = pending.result(timeout=10)
                            after = os.fstat(descriptor)
                            require(
                                (after.st_dev, after.st_ino, after.st_mode)
                                == (before.st_dev, before.st_ino, before.st_mode)
                            )
                        except FutureTimeout:
                            timed_out = True
                            # An idle pipe must not hold the one-shot process open, as with --fetch.
                            problem = "No complete response arrived on stdin within 10 seconds."
                            suffix = " Close the pipe after sending one fresh response or add --fetch."
                        else:
                            problem = None if raw else "No quota response arrived on stdin."
        except (AttributeError, OSError, ValueError):
            raise QuotaError("Could not read standard input." + suffix)
        if problem:
            raise QuotaError(problem + suffix)
    now = time.time()  # Keep milliseconds when checking the end of the window.
    windows = readings(limits(raw), now, summary=args.summary, mapped=bool(mappings))
    sample = {"version": 1, "observed_at": int(now)}
    if args.summary:
        # Never use the ledger's windows field, even when both periods look complete.
        return dict(sample, source="glm-coding-plan", periods=windows)
    if mappings:
        selected = {target: windows.get(period, {}) for period, target in mappings.items()}
        states = {
            window.get("state")
            for window in selected.values()
            if window.get("reset_at") is None
        }
        if "disabled" in states:
            raise QuotaError("A quota period is disabled. " + LOOK)
        if states:
            raise QuotaError("A selected period or future reset is missing. " + LOOK)
        return dict(sample, windows=selected)
    return dict(sample, source="glm-coding-plan", windows=windows)


def show(line, out, err):
    try:
        require(out is not None)
        line += "\n"
        require(out.write(line) == len(line))
        out.flush()
    except (OSError, TypeError, ValueError):
        try:
            if err is not None:  # print(file=None) would write to stdout.
                print("Could not write the quota result to standard output.", file=err)
        except (OSError, TypeError, ValueError):
            pass
        return False
    return True


def main(argv):
    # Another job may redirect either stream while we wait for a response.
    out, err = sys.stdout, sys.stderr
    try:
        closed = getattr(out, "closed", False)
    except (OSError, TypeError, ValueError):
        closed = False  # Let show() try the write if the stream cannot report its state.
    try:
        accepts_text = (
            out is not None and closed is not True and out.write("") == 0
        )
    except (AttributeError, OSError, TypeError, ValueError):
        accepts_text = False
    if not accepts_text:  # Do not consume a fresh response we cannot return.
        show(None, None, err)
        return 1
    try:
        output = ENCODER.encode(observe(argv))
    except QuotaError as error:
        reason = str(error)
    except (Deadline, TimeoutError, FutureTimeout, socket.timeout):
        reason = "Quota check timed out. Check connectivity to api.z.ai and try again."
    except socket.gaierror:
        reason = "Could not resolve api.z.ai. Check DNS settings and try again."
    except http.client.RemoteDisconnected:
        reason = "api.z.ai closed the connection before replying. Try again later."
    except ssl.SSLCertVerificationError:
        reason = (
            "The certificate from api.z.ai could not be verified. "
            "Check this computer's clock and CA certificates."
        )
    except (OSError, http.client.HTTPException):
        reason = "Could not read the quota response. Check your connection, proxy and TLS settings."
    except (UnicodeDecodeError, json.JSONDecodeError):
        reason = INVALID_JSON
    except Exception:
        reason = "Check the fresh quota response and selected windows."
    else:
        return 0 if show(output, out, err) else 1
    # Spool shows this to the person.
    show(reason_json(reason), out, err)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
