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
from collections import namedtuple
from concurrent.futures import TimeoutError as FutureTimeout
from decimal import Decimal, InvalidOperation
# Fractional quota percentages are calculated with integer ratios.
from functools import lru_cache
import http.client
import json
import os
import re
import signal
import socket
import stat
import sys
import threading
import time
from types import MappingProxyType


if not globals().get("READY"):
    import runpy
    from pathlib import Path

    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

MAX_BYTES = 256 * 1024
WINDOWS = os.name == "nt"
DURATIONS = {"5h": 5 * 3600, "weekly": 7 * 86400}
WINDOW_NAME = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_-]{0,95}")
DEVICE_NAME = re.compile(r"(?:CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])", re.IGNORECASE)
NO_READING = "The quota service did not return a reading. Try again later."
CUT_SHORT = "The quota response was cut short. Check your connection and try again."
RETRY_FETCH = "Pipe in the original JSON response or try again with --fetch."
MISSING_FIELD = "The quota response is missing a required field. " + RETRY_FETCH
TOO_LARGE = "The quota response is too large. " + RETRY_FETCH
PLAN_KEY_GUIDANCE = "Set ZAI_CODING_PLAN_KEY to the personal Coding Plan key without a prefix."
# Spool shows a reason to somebody who never started this script.
LOOK = "Look at both with python3 -I glm_usage.py --fetch --summary in the folder of pool.json."
# The environment belongs to the process: one thread must not restore it while another loads.
TRUST_LOCK = threading.Lock()


def isolated_trust(load=trust):
    with TRUST_LOCK:
        saved = {
            name: os.environ.pop(name)
            for name in ("SSL_CERT_FILE", "SSL_CERT_DIR", "SSLKEYLOGFILE")
            if name in os.environ
        }
        try:
            return load()
        finally:
            for name, value in saved.items():
                os.environ.setdefault(name, value)


# Every fetch of this process shares one context.
trust = lru_cache(maxsize=None)(isolated_trust)


class QuotaError(ValueError):
    """Fixed operator guidance only. Never interpolate provider data or arguments."""


def require(ok):
    if not ok:
        raise QuotaError("The quota response is malformed. " + RETRY_FETCH)


class Deadline(Exception):
    """Not an OSError: connecting would catch it and try the next address."""


def deadline(*_):
    raise Deadline()


def close_connection(connection):
    try:
        connection.close()
    except (Deadline, OSError, http.client.HTTPException):
        pass  # Cleanup must not hide the timeout or quota result.


def windows_fetch(timeout):
    # Windows has no SIGALRM. Keep the one-shot process bounded even if the
    # server keeps sending just enough bytes to reset the socket timeout.
    connections = []
    key = os.environ.get("ZAI_CODING_PLAN_KEY", "")

    def work():
        try:
            return fetch(connections, key=key)
        except BaseException:
            connections.clear()  # A failed fetch has already closed its connection.
            raise

    pending = background(work)
    try:
        return pending.result(timeout=timeout)
    except BaseException:
        # However the wait ends, the thread must not send the key later.
        connections.append(None)  # Stops a thread that has not listed its connection yet.
        for connection in filter(None, connections):
            connection.auto_open = 0  # A closed connection would reconnect to send the key.
            close_connection(connection)
        raise


def alarm_in_use():
    if signal.getsignal(signal.SIGALRM) != signal.SIG_DFL:
        return True
    try:
        # A blocked signal is inherited from the parent, and its deadline never arrives.
        return (signal.SIGALRM in signal.pthread_sigmask(signal.SIG_BLOCK, ())
                or signal.getitimer(signal.ITIMER_REAL)[0] != 0)
    except (AttributeError, OSError):
        return True


def refuse(status):
    """Explain a refusal, sent as the HTTP status or as the envelope code."""
    if status in (401, 403):
        raise QuotaError("Z.ai does not take this key. Set ZAI_CODING_PLAN_KEY to the key under Plan Overview of your Personal Coding Plan, then try again.")
    if status == 429:
        raise QuotaError("Quota checks are rate limited. Wait before checking again.")
    if status == 404:
        raise QuotaError("The quota endpoint was not found. Check Z.ai's quota API documentation before retrying.")
    if status in (408, 504):
        raise QuotaError("The quota service timed out. Try again later.")


def fetch(connections=None, *, key=None):
    if key is None:
        key = os.environ.get("ZAI_CODING_PLAN_KEY", "")
    key = key.strip()  # A pasted key often brings a line break or a space along.
    if not key:
        raise QuotaError("ZAI_CODING_PLAN_KEY is not set. " + PLAN_KEY_GUIDANCE)
    if not (len(key) <= 1024 and key.isascii() and key.isprintable() and " " not in key):
        raise QuotaError("ZAI_CODING_PLAN_KEY is not valid. " + PLAN_KEY_GUIDANCE)
    # A dedicated TLS context verifies the hostname and certificate without
    # enabling SSLKEYLOGFILE. http.client has no proxy or redirect handler.
    connection = http.client.HTTPSConnection("api.z.ai", timeout=6, context=trust())
    # An inherited HTTP debug level would print the Authorization header.
    connection.set_debuglevel(0)
    try:
        if connections is not None:
            if None in connections:
                raise TimeoutError()  # The caller gave up before this connected.
            connections.append(connection)
            connection.connect()
            if None in connections:
                raise TimeoutError()  # The caller gave up while this was connecting.
        # The monitor endpoint takes the raw plan key, without a Bearer prefix.
        connection.request("GET", "/api/monitor/usage/quota/limit", headers={"Authorization": key})
        response = connection.getresponse()
        status = response.status
        refuse(status)
        if status in (301, 302, 303, 307, 308):
            raise QuotaError("The quota endpoint returned a redirect. Check Z.ai's quota API documentation before retrying.")
        if status != 200:
            raise QuotaError(NO_READING)
        size = response.length
        if size is not None and size > MAX_BYTES:
            raise QuotaError(TOO_LARGE)
        require(size is None or size >= 0)
        try:
            raw = response.read(MAX_BYTES + 1)
        except http.client.IncompleteRead as error:
            if len(error.partial) > MAX_BYTES:
                raise QuotaError(TOO_LARGE)
            raise QuotaError(CUT_SHORT)
        received = len(raw)
        if received > MAX_BYTES:
            raise QuotaError(TOO_LARGE)
        if size is not None and received != size:
            # A bounded read returns early without an error when the server hangs up.
            raise QuotaError(CUT_SHORT)
        if received == 0:
            # An empty 200 is no reading, not a bad response for somebody to check.
            raise QuotaError(NO_READING)
        return raw
    finally:
        close_connection(connection)


@lru_cache(maxsize=32)
def short_string(text):
    text.encode("utf-8")  # A lone surrogate raises, so it is never kept.
    return text


# Share long text only while decoding one bounded response.
@lru_cache(maxsize=None)
def long_string(text):
    if not text.isascii():  # ASCII has no surrogates, so it needs no encoded copy.
        text.encode("utf-8")
    return text


def checked(text):
    return short_string(text) if len(text) <= 64 else long_string(text)


def unique(pairs):
    obj = {}
    for key, value in pairs:
        try:
            key = checked(key)
            if type(value) is str:
                value = checked(value)
        except UnicodeEncodeError:
            constant(None)
        if key in obj:
            raise QuotaError("The quota response has duplicate JSON fields. " + RETRY_FETCH)
        obj[key] = value
    return obj


@lru_cache(maxsize=128)
def integer(text):
    if len(text) > 64:
        require(False)
    return int(text)


Real = namedtuple("Real", "text")


@lru_cache(maxsize=32)
def real(text):
    return Real(text)


def constant(_):
    raise json.JSONDecodeError("Invalid JSON constant", "", 0)


@lru_cache(maxsize=8)
def number(text):
    require(len(text) <= 64)
    try:
        value = Decimal(text)
    except InvalidOperation:
        require(False)
    require(value.is_finite() and abs(value.as_tuple().exponent) <= 128)
    return value


# Share long tokens only while decoding one bounded response.
@lru_cache(maxsize=None)
def long_real(text):
    return Real(text)


def parse_real(text):
    return real(text) if len(text) <= 64 else long_real(text)


DECODER = json.JSONDecoder(
    object_pairs_hook=unique,
    parse_int=integer,
    parse_float=parse_real,
    parse_constant=constant,
)
ENCODER = json.JSONEncoder(separators=(",", ":"))


@lru_cache(maxsize=32)
def error_reply(reason):
    return ENCODER.encode({"version": 1, "reason": reason})


# The caches belong to one response: another thread must not clear them while it is decoded.
DECODE_LOCK = threading.Lock()


def decoded(raw):
    try:
        data = DECODER.decode(raw.decode("utf-8"))
        pending = [data]
        while pending:
            value = pending.pop()
            if isinstance(value, dict):
                pending.extend(value.values())
            elif isinstance(value, list):
                for item in value:
                    if type(item) is str:
                        try:
                            checked(item)
                        except UnicodeEncodeError:
                            constant(None)
                    else:
                        pending.append(item)
    except RecursionError:
        raise QuotaError("The quota response is too deeply nested. " + RETRY_FETCH)
    finally:
        long_real.cache_clear()
        long_string.cache_clear()
        short_string.cache_clear()  # Provider text must not outlive its response.
    return data


def limits(raw):
    if len(raw) > MAX_BYTES:
        raise QuotaError(TOO_LARGE)
    require(len(raw) > 0)
    with DECODE_LOCK:
        data = decoded(raw)
    require(isinstance(data, dict))
    # Only a reply with a code may omit success. JSON cannot produce Ellipsis.
    default = ...
    if "code" in data:
        code = data["code"]
        require(type(code) is int)
        refuse(code)
        if code not in (0, 200):
            raise QuotaError(NO_READING)
        default = True
    success = data.get("success", default)
    require(success is not ...)
    if success is False:
        raise QuotaError(NO_READING)
    if data.get("error") is not None:
        raise QuotaError("The quota service reported an error. Try again later.")
    require(success is True)
    section = data.get("data")
    rows = section.get("limits") if isinstance(section, dict) else None
    if not isinstance(rows, list):
        raise QuotaError(NO_READING)
    require(len(rows) <= 32)
    return rows


@lru_cache(maxsize=8)
def reset_seconds(milliseconds):
    return milliseconds // 1000


def reset_time(milliseconds, now, period):
    # nextResetTime is optional. Expire at the start of the reported
    # second and reject timestamps outside this plan window.
    if type(milliseconds) is int:
        if (int(now) + 1) * 1000 <= milliseconds <= (now + DURATIONS[period]) * 1000:
            return reset_seconds(milliseconds)


def summary_state(milliseconds, used, reset, now, period):
    if reset is not None:
        return "exhausted" if used == 100 else "reported"
    if milliseconds is None:
        return "unused" if used == 0 else "reset_missing"
    if type(milliseconds) is int and (now - DURATIONS[period]) * 1000 <= milliseconds < (int(now) + 1) * 1000:
        return "reset_elapsed"
    return "reset_invalid"


@lru_cache(maxsize=8)
def remaining_bps(used):
    numerator, denominator = used.as_integer_ratio()
    return (100 * denominator - numerator) * 100 // denominator


@lru_cache(maxsize=8)
def quota_period(unit, count):
    return {(3, 5): "5h", (6, 1): "weekly"}.get((unit, count))


def readings(rows, now, *, summary=False, mapped=False):
    windows = {}
    for row in rows:
        require(isinstance(row, dict))
        kind = row["type"]
        require(isinstance(kind, str))
        if kind not in ("TOKENS_LIMIT", "CREDIT_LIMIT"):
            continue  # MCP calls and unrelated allowances never fund model work.
        unit = row["unit"]
        require(type(unit) is int)
        period = None
        if unit in (3, 6):
            # Only a weekly row may omit its count.
            count = row["number"] if unit == 3 else row.get("number", 1)
            require(type(count) is int)
            period = quota_period(unit, count)
        if period is None:
            raise QuotaError(
                "An unrecognized model quota is present. Check the plan in Z.ai before retrying."
            )
        if period in windows:
            raise QuotaError("Duplicate quota periods. Check the plan in Z.ai before retrying.")
        disabled = row.get("disabled", False)
        if disabled is True:
            windows[period] = {"state": "disabled"}
            continue
        require(disabled is False)
        used = row["percentage"]
        if type(used) is Real:
            used = number(used.text)
        require(type(used) in (int, Decimal) and 0 <= used <= 100)
        milliseconds = row.get("nextResetTime")
        reset = reset_time(milliseconds, now, period)
        windows[period] = {"remaining_bps": remaining_bps(used), "reset_at": reset}
        if summary or (mapped and reset is None):  # A mapped window needs a state only for its refusal.
            windows[period]["state"] = summary_state(milliseconds, used, reset, now, period)
    if not windows:
        raise QuotaError("No model quota found. Set ZAI_CODING_PLAN_KEY to the key under Plan Overview of your Personal Coding Plan, then try again with --fetch.")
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


Arguments = namedtuple("Arguments", "fetch summary")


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
            or target.casefold() in {name.casefold() for name in mappings.values()}
            or DEVICE_NAME.fullmatch(target)
        ):
            raise QuotaError(
                "A --map value was not accepted. Use --map 5h=WINDOW or --map weekly=WINDOW, "
                "with each period once and window names that differ by more than letter case. "
                "Name windows with 1 to 96 letters, digits, "
                "underscores or hyphens, not starting with a hyphen or naming a Windows device."
            )
        mappings[period] = target
    return Arguments(args.fetch, args.summary), MappingProxyType(mappings)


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
                try:
                    signal.alarm(0)
                finally:  # The deadline can still arrive while the alarm stops.
                    signal.signal(signal.SIGALRM, previous)
    else:
        suffix = " Pipe in a fresh response or add --fetch."
        try:
            stream = sys.stdin
            descriptor = stream.fileno()
            mode = os.fstat(descriptor).st_mode
            if stat.S_ISCHR(mode) and stream.isatty():  # A pipe is never a terminal.
                problem = "Standard input is a terminal, not a quota response."
            elif stat.S_ISREG(mode):
                problem = "Standard input is a saved file, not a fresh quota response."
            elif not (stat.S_ISFIFO(mode) or stat.S_ISSOCK(mode) or stat.S_ISCHR(mode)):
                raise ValueError()
            else:
                blocking = WINDOWS or os.get_blocking(descriptor)
                if not blocking:
                    os.set_blocking(descriptor, True)  # Or a slow writer reads as none.
                abandoned = threading.Event()
                try:
                    raw = background(lambda stream=stream.buffer: (
                        b"" if abandoned.is_set() else stream.read(MAX_BYTES + 1)
                    )).result(timeout=10)
                except FutureTimeout:
                    # An idle pipe must not hold the one-shot process open, as with --fetch.
                    problem = "No quota response arrived on stdin. The read timed out."
                else:
                    problem = None if raw else "No quota response arrived on stdin."
                finally:
                    abandoned.set()  # A queued reader must not consume a later job's input.
                    if not blocking:
                        os.set_blocking(descriptor, blocking)
        except InterruptedError:
            raise
        except (AttributeError, OSError, ValueError):
            raise QuotaError("Could not read standard input." + suffix)
        if problem:
            raise QuotaError(problem + suffix)
    now = time.time()  # A period that began this second ends within its last second.
    try:
        rows = limits(raw)
        windows = readings(rows, now, summary=args.summary, mapped=bool(mappings))
    except KeyError:
        raise QuotaError(MISSING_FIELD)
    sample = {"version": 1, "observed_at": int(now)}
    if args.summary:
        # Never use the ledger's windows field, even when both periods look complete.
        return dict(sample, source="glm-coding-plan", periods=windows)
    if mappings:
        selected, refused = {}, {}
        for period, target in mappings.items():
            selected[target] = window = windows.get(period, {"state": "missing"})
            if window.get("reset_at") is None:
                refused[period] = window["state"]
        if refused:
            # Say what --summary would, so nobody has to fetch again to learn it.
            found = " This reading: " + ", ".join(period + " " + state for period, state in refused.items()) + "."
            if "disabled" in refused.values():
                raise QuotaError("A quota period is disabled. " + LOOK + found)
            raise QuotaError(
                "A selected period or future reset is missing. " + LOOK
                + (" An unused period has no reset yet: use the plan once, then try again." if "unused" in refused.values() else "")
                + (" A used period has no reset time: check its reset in Z.ai, then try again with --fetch." if "reset_missing" in refused.values() else "")
                + (" A reset time has already passed: pipe in a fresh quota response or try again with --fetch." if "reset_elapsed" in refused.values() else "")
                + (" A reset time is invalid for its quota period: pipe in a fresh quota response or try again with --fetch." if "reset_invalid" in refused.values() else "")
                + found
            )
        return dict(sample, windows=selected)
    # A disabled period has no reading. Leave it out, like a missing one.
    windows = {
        period: window for period, window in windows.items() if window.get("state") != "disabled"
    }
    if not windows:
        raise QuotaError("A quota period is disabled. " + LOOK)
    return dict(sample, source="glm-coding-plan", windows=windows)


def show(line):
    try:
        if sys.stdout is None:
            raise ValueError()
        print(line, flush=True)
    except (OSError, ValueError):
        try:
            sys.stdout.close()  # Or exit flushes the line again and ends with status 120.
        except (AttributeError, OSError, ValueError):
            pass
        try:
            print("Could not write the quota result to standard output. Check the output destination and try again.", file=sys.stderr)
        except (OSError, ValueError):
            pass
        return False
    return True


def main(argv):
    try:
        output = ENCODER.encode(observe(argv))
    except QuotaError as error:
        reason = str(error)
    except (Deadline, TimeoutError, FutureTimeout, socket.timeout):
        reason = "Quota check timed out. Check connectivity to api.z.ai and try again."
    except (InterruptedError, KeyboardInterrupt):
        reason = "The quota check was interrupted. Try again."
    except socket.gaierror:
        reason = "Could not resolve api.z.ai. Check your network and DNS settings, then try again."
    except http.client.RemoteDisconnected:
        reason = "The quota server closed the connection before sending a response. Try again."
    except http.client.LineTooLong:
        reason = "The quota server sent an oversized HTTP line. Try again later."
    except http.client.HTTPException:  # Also more headers than http.client accepts.
        reason = "The quota server sent a malformed HTTP response. Try again later."
    except ConnectionRefusedError:
        reason = "The connection to api.z.ai was refused. Check your network and firewall settings, then try again."
    except (ConnectionError, ssl.SSLEOFError, ssl.SSLZeroReturnError):
        reason = "The connection to api.z.ai dropped during the quota check. Try again."
    except OSError:
        reason = "Could not read the quota response. Check your connection and TLS settings."
    except (UnicodeDecodeError, json.JSONDecodeError):
        reason = "The quota response is not valid JSON. " + RETRY_FETCH
    except Exception:
        reason = (
            "The quota check failed unexpectedly. Pipe in a fresh response or "
            "try again with --fetch. If it still fails, repair glm_usage.py."
        )
    else:
        return 0 if show(output) else 1
    # Spool shows this to the person.
    show(error_reply(reason))
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
