#!/usr/bin/env python3
"""Convert a fresh provider snapshot into JSON for spool observe.

Use Claude Code or Antigravity status-line JSON, a Codex app-server
account/rateLimits/read result, agy usage --json output, or the usage/refresh
result of muse serve. Feed fresh events directly. These formats do not establish when a saved copy was
captured. Every mapping is required. By default read stdin only. With
--fetch use a trusted, already signed-in Codex, agy or Muse Code.

Reset times must be in the future. Claude Code (resets_at) and Codex
(resetsAt) use Unix seconds. Muse Code (resetsAtMs) uses Unix milliseconds.
Antigravity and agy (reset_time) use RFC 3339 with Z or a UTC offset.
"""

import argparse
from contextlib import suppress
from datetime import datetime
from decimal import Decimal
from fractions import Fraction
from functools import lru_cache
import json
import os
from os import pathsep
import re
import shutil
import signal
import subprocess
import sys
import tempfile
from threading import Timer
import time


if not globals().get("READY"):
    import runpy
    from pathlib import Path

    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

MAX_BYTES = 2 * 1024 * 1024


class Reason(Exception):
    """Why there is no reading and what to do. Spool shows this to the person, so
    it never holds anything that a provider sent."""


class Arguments(ValueError):
    """The command line is invalid. Never repeat it: it may hold private data."""


def emit(text, code=1):
    """Write the one line of output. A reader that stopped waiting, as Spool
    may after a late CLI, gets neither shutdown noise nor another exit code."""
    if sys.stdout is not None:
        with suppress(OSError):
            print(text, flush=True)
            return
        with suppress(OSError):
            devnull = os.open(os.devnull, os.O_WRONLY)
            os.dup2(devnull, sys.stdout.fileno())
            os.close(devnull)
    if sys.stderr is not None:
        with suppress(OSError):
            print("No observation. Writing to standard output failed.", file=sys.stderr, flush=True)
    sys.exit(code)


def refuse(reason, code=1):
    emit(json.dumps({"version": 1, "reason": str(reason)}), code)
    return code


def require(condition):
    if not condition:
        raise ValueError()


def require_args(condition):
    if not condition:
        raise Arguments()


def unique(pairs):
    return unique_pairs(pairs, lambda: require(False))


def integer(text):
    # Bound parsing work even on Python versions without an integer digit limit.
    require(len(text) <= 64)
    return int(text)


def decode(raw):
    # Equal balances can have different exponents, so cache the original text.
    return decode_object(
        raw,
        MAX_BYTES,
        lambda: require(False),
        empty=True,
        parse_int=lru_cache(maxsize=64)(integer),
        parse_float=lru_cache(maxsize=64)(Decimal),
        object_only=False,
    )


def remaining_bps(value, *, fraction=False):
    # Avoid binary floats and rounded subtraction near a basis-point boundary.
    require(type(value) in (int, Decimal))
    require(0 <= value <= (1 if fraction else 100))
    if type(value) is Decimal:
        require(abs(value.as_tuple().exponent) <= 128)
        exact = int(value)
        value = exact if exact == value else Fraction(value)
    return int(value * 10000 if fraction else 10000 - value * 100)


_STAMP = re.compile(
    r"([0-9]{4}-[0-9]{2}-[0-9]{2})[Tt]([0-9]{2}:[0-9]{2}:[0-9]{2})"
    r"(?:\.[0-9]+)?([Zz]|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])"
)


@lru_cache(maxsize=64)
def _reset_instant(stamp):
    return int(datetime.fromisoformat(stamp).timestamp())


@lru_cache(maxsize=64)
def reset_seconds(text):
    # Absolute RFC 3339 timestamps only. A countdown in an old snapshot
    # would incorrectly extend the window if added to the current time.
    match = _STAMP.fullmatch(text)
    require(match)
    date, clock, offset = match.groups()
    if offset[0] in "Zz":
        offset = "+00:00"
    return _reset_instant(date + "T" + clock + offset)


# Either cache can skip the conversion, so clear both together.
_clear_reset_text = reset_seconds.cache_clear


def _clear_reset_caches():
    _clear_reset_text()
    _reset_instant.cache_clear()


reset_seconds.cache_clear = _clear_reset_caches


def checked_record(record):
    require(isinstance(record, dict) and "error" not in record)
    return record


def require_codex_access(record):
    # A non-empty time window does not override a provider-side block.
    checked_record(record)
    for flag, value in record.items():
        if flag in ("spendControlReached", "disabled", "permissionDenied"):
            require(value is None or value is False)
        elif flag in ("hasPermission", "enabled"):
            require(value is None or value is True)


def codex_out(record):
    allowed = record.get("ordinaryUsageAllowed")
    require(allowed is None or type(allowed) is bool)
    return allowed is False or record.get("rateLimitReachedType") is not None


def require_codex_reason(data, views, readings):
    """A plan that is used up has to show the window with nothing left. Only
    that one tells when it comes back."""
    out = [codex_out(view) for view in (data, data.get("result"), *views) if view is not None]
    require(not any(out) or any(reading["remaining_bps"] == 0 for reading in readings))


def codex_limits(data, limit_id):
    require_codex_access(data)
    result = data.get("result", data)
    if result is not data:
        require_codex_access(result)
    default = result.get("rateLimits")
    buckets = result.get("rateLimitsByLimitId")
    require(buckets is None or isinstance(buckets, dict))
    if limit_id is None and default is None and buckets:
        raise Reason("Codex reported no default bucket. Use --limit-id with a bucket ID "
                     "from rateLimitsByLimitId.")
    key = limit_id
    if limit_id is None or buckets is None:
        require_codex_access(default)
        key = default.get("limitId")
        # Legacy responses can be selected by ID only if the ID is explicit.
        require(limit_id in (None, key))
        if not key or buckets is None or key not in buckets:
            return default, None
    # Cross-check only a known alias. Never substitute a different bucket.
    bucket = buckets[key]
    require_codex_access(bucket)
    require(bucket.get("limitId", key) == key)
    if limit_id is None:
        return default, bucket
    if isinstance(default, dict) and default.get("limitId") == limit_id:
        require_codex_access(default)
        return bucket, default
    return bucket, None


def codex_window(window, now):
    require_codex_access(window)
    duration = window.get("windowDurationMins")
    # The report repeats this number, so bound it like a reset time.
    require(duration is None or (type(duration) is int and 0 < duration <= 253402300799))
    reset = window["resetsAt"]
    require(type(reset) is int and now < reset <= 253402300799)
    remaining = remaining_bps(window["usedPercent"])
    require(not codex_out(window) or remaining == 0)
    return remaining, reset, duration


def codex_sources(limits, alias):
    # Inventory and strict collection require the same shape in either order.
    # A missing or null secondary means the bucket has just one window.
    require(isinstance(limits.get("primary"), dict))
    dual = limits.get("secondary") is not None
    if alias is not None:
        require(isinstance(alias.get("primary"), dict))
        require((alias.get("secondary") is not None) == dual)
    return ("primary", "secondary") if dual else ("primary",)


def codex_reading(limits, alias, source, now):
    remaining, reset, duration = codex_window(limits[source], now)
    if alias is not None and alias.get(source) is not None:
        other, deadline, minutes = codex_window(alias[source], now)
        require(duration is None or minutes is None or duration == minutes)
        # Tolerate minor drift without granting extra time or capacity.
        return min(remaining, other), min(reset, deadline), duration or minutes
    return remaining, reset, duration


def codex_inventory(data, now):
    # Starter profiles always select this exact bucket. No account fields or
    # top-level windows are emitted, so this report cannot authorize work.
    limits, alias = codex_limits(data, "codex")
    report = {}
    for source in codex_sources(limits, alias):
        remaining, reset, duration = codex_reading(limits, alias, source, now)
        report[source] = {"remaining_bps": remaining, "reset_at": reset}
        if duration is not None:
            report[source]["duration_minutes"] = duration
    require_codex_reason(data, (limits, alias), report.values())
    return {"version": 1, "source": "codex", "observed_at": now, **report}


def require_agy_success(data):
    require(data["status"] == "SUCCESS" and "error" not in data)
    require(type(data["num_turns"]) is int and data["num_turns"] == 0)
    command = data["command"]
    require(command["name"] == "usage" and "error" not in command)
    groups = checked_record(command["data"]).get("groups")
    require(isinstance(groups, list))
    return groups


def agy_groups(data, wanted=None):
    groups = require_agy_success(data)
    if wanted is None:  # Only inventory has a group limit.
        require(1 <= len(groups) <= 32)
    # Select by exact name only after ruling out ambiguous labels.
    names = set()
    selected = None
    for group in groups:
        name = group["name"]
        require(isinstance(name, str))
        folded = name.casefold()
        require(folded not in names)
        names.add(folded)
        if name == wanted:
            selected = group
    return groups if wanted is None else selected


def agy_limits(data, group):
    require(group is not None)
    selected = agy_groups(data, group)
    if selected is None:
        raise Reason("The configured agy group is not in the usage report. List the exact "
                     "group names with --inventory.")
    disabled = selected.get("disabled", False)
    require("error" not in selected and type(disabled) is bool)
    if disabled:
        raise Reason("The configured agy group is disabled. Use --inventory instead of "
                     "--group and --map to find an enabled group.")
    buckets = selected["buckets"]
    require(isinstance(buckets, list))
    if not buckets:
        raise Reason("The configured agy group has no quota windows. Use --inventory instead of "
                     "--group and --map to check other groups.")
    return unique([(item["window"], item) for item in buckets])


def agy_reading(bucket, disabled, now, balances=None):
    # Keep display-only partial readings separate from the collector's
    # all-or-nothing mappings. A disabled row can retain a stale fraction.
    if "error" in bucket:
        return {"state": "unknown"}
    disabled = disabled or bucket.get("disabled", False)
    if disabled is True:
        return {"state": "disabled"}
    try:
        require(disabled is False)
        fraction = bucket.get("remaining_fraction")
        if fraction is None:
            return {"state": "unknown"}
        if balances is None or type(fraction) is not Decimal:
            bps = remaining_bps(fraction, fraction=True)
        else:
            # Equal decimals can have different exponents. Only one may be valid.
            key = fraction.as_tuple()
            if key not in balances:
                balances[key] = remaining_bps(fraction, fraction=True)
            bps = balances[key]
        result = {"remaining_bps": bps}
        stamp = bucket.get("reset_time")
        if stamp is not None:
            reset = reset_seconds(stamp)
            require(now < reset <= 253402300799)
            result["reset_at"] = reset
    except (ValueError, TypeError, OverflowError, OSError):
        return {"state": "unknown"}
    # A positive fraction below one basis point still isn't an explicit zero.
    if fraction == 0:
        result["state"] = "exhausted"
    else:
        result["state"] = "reported" if "reset_at" in result else "reset_unknown"
    return result


_GROUP = re.compile(r"[A-Za-z0-9][A-Za-z0-9 .,()_+&-]{0,95}")


def agy_inventory(data, now):
    groups = agy_groups(data)
    balances = {}
    rows = []
    for group in groups:
        name = group["name"]
        require(_GROUP.fullmatch(name))
        require(name == name.strip())
        disabled = group.get("disabled", False)
        require(type(disabled) is bool)
        buckets = group.get("buckets", [] if "error" in group else None)
        require(isinstance(buckets, list) and len(buckets) <= 32)
        selected = unique(
            [(window, b) for b in buckets if (window := b.get("window")) in ("5h", "weekly")]
        )
        if "error" in group:
            selected = {}
            disabled = False
        row = {"name": name}
        for period in ("5h", "weekly"):
            row[period] = agy_reading(selected.get(period, {}), disabled, now, balances)
        rows.append(row)
    # Deliberately no top-level windows. This report cannot fund dispatch.
    return {"version": 1, "source": "agy", "observed_at": now, "groups": rows}


_TARGET = re.compile(r"[A-Za-z0-9_-]{1,96}")


def mappings_for(provider, mappings):
    allowed = {"claude": ("five_hour", "seven_day", "spend_limit"),
               "codex": ("primary", "secondary"),
               "muse": ("window", "weekly")}.get(provider)
    result = {}
    targets = set()
    for mapping in mappings:
        source, _, target = mapping.rpartition("=")
        require_args(source and source.isprintable() and source not in result)
        require_args(_TARGET.fullmatch(target))
        if target in targets:
            raise Arguments("No observation. Two mappings cannot share a Spool window. "
                            "Give each window a different name.")
        if allowed is not None and source not in allowed:
            raise Arguments(
                f"No observation. Unknown {provider} --map source. "
                f"Use one of: {', '.join(allowed)}."
            )
        result[source] = target
        targets.add(target)
    require_args(result)
    return result


def normalize(data, provider, mappings, limit_id, group, now, *, require_complete=False):
    checked_record(data)
    observed = now
    absent = []
    if provider == "codex":
        limits, alias = codex_limits(data, limit_id)
        single = None
        if require_complete:
            sources = codex_sources(limits, alias)
            if len(sources) > len(mappings):
                # Only a pool from before December 30 does not know both.
                raise Reason("Your plan has a second limit, which this pool does not know. "
                             "Start over in a new folder with spool init.")
            if len(sources) < len(mappings):
                # Codex calls the only limit primary, whatever its length.
                single = codex_reading(limits, alias, "primary", now)
                _, _, minutes = single
                short = minutes is not None and minutes < 24 * 60
                absent = [mappings["secondary" if short else "primary"]]
                mappings = {"primary": mappings["primary" if short else "secondary"]}
    elif provider == "agy":
        limits = agy_limits(data, group)
    elif provider == "muse":
        limits = checked_record(data["usage"])
        # Meta says when it counted, which is not always now.
        observed_ms = limits["observedAtMs"]
        require(type(observed_ms) is int)
        observed = observed_ms // 1000
        # The clock of a computer is often a few seconds off.
        if abs(observed - now) <= 30:
            observed = now
        require(0 < observed <= now)
    else:
        limits = checked_record(data["rate_limits" if provider == "claude" else "quota"])

    windows = {}
    disabled = []
    exhausted = False
    for source, target in mappings.items():
        window = checked_record(limits[source])
        if provider == "claude":
            remaining = remaining_bps(window["used_percentage"])
            reset = window["resets_at"]
        elif provider == "codex":
            remaining, reset, _ = single or codex_reading(limits, alias, source, now)
        elif provider == "muse":
            used = window["usedPercent"]
            require(type(used) is int)
            reset_ms = window["resetsAtMs"]
            require(type(reset_ms) is int)
            remaining = remaining_bps(min(used, 100))  # It counts on beyond the plan.
            reset = reset_ms // 1000
        else:
            flag = window.get("disabled", False)
            if provider == "agy" and flag is True:
                # When weekly quota is gone the CLI can omit the shorter
                # reset and still show a positive, unusable fraction.
                disabled.append(target)
                continue
            require(flag is False)
            # remaining_amount alone gives no denominator for a percentage.
            fraction = window["remaining_fraction"]
            remaining = remaining_bps(fraction, fraction=True)
            exhausted = exhausted or (provider == "agy" and fraction == 0)
            reset = reset_seconds(window["reset_time"])
        require(type(reset) is int and now < reset <= 253402300799)  # through year 9999
        windows[target] = {"remaining_bps": remaining, "reset_at": reset}
    if provider == "codex":
        require_codex_reason(data, (limits, alias), windows.values())
    result = {"version": 1, "observed_at": observed, "windows": windows}
    if disabled:
        # Only a simultaneous explicit zero in the same group justifies
        # this form. Never synthesize a reset for the disabled sibling.
        require(exhausted)
        result["disabled_windows"] = disabled
    if absent:
        # This plan does not have that limit.
        result["absent_windows"] = absent
    return result


def reply(raw, *, codex=True):
    frame = decode(raw)
    require(isinstance(frame, dict))
    error = frame.get("error")
    if codex and isinstance(error, dict) and str(error.get("message")).endswith(
        "authentication required to read rate limits"
    ):
        raise Reason("Codex is signed out, or signed in with an API key. Sign in to "
                     "your plan with codex login.")
    require("error" not in frame)
    return frame


def read_muse(child):
    """What is left of Meta's plan, which costs no prompt. Asking for it is an
    experimental part of Meta's protocol, so the client has to say that it knows."""
    send, ask = rpc_client(
        child, MAX_BYTES, lambda raw: reply(raw, codex=False), require, lambda value: json.dumps({"jsonrpc": "2.0", **value}).encode()
    )
    client = {"name": "spool", "version": "1"}
    checked_record(ask("initialize", 1, {"clientInfo": client, "capabilities": {"experimentalApi": True}}))
    send("initialized")
    return ask("usage/refresh", 2, {}), {}


_MODEL = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,95}")
_EFFORT = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,31}")


def read_codex(child, *, want_models=True):
    send, ask = rpc_client(
        child, MAX_BYTES, reply, require, lambda value: json.dumps(value).encode()
    )
    client = {"name": "spool", "title": "Spool", "version": "1"}
    checked_record(ask("initialize", 1, {"clientInfo": client}))
    send("initialized")
    limits, models = ask("account/rateLimits/read", 2, {}), {}
    require_codex_access(limits)
    if want_models and os.environ.get("SPOOL_MODELS") == "1":
        # Codex never says in a call which model it uses. Spool starts it without
        # the settings of its user, so it takes the default of this list. The
        # limits count without it.
        with suppress(Exception):
            found = {}
            names = set()
            # Spool's worker always goes to OpenAI, whatever the settings name.
            listing = ask("model/list", 3, {"modelProvider": "openai"})
            require_codex_access(listing)
            for place, row in enumerate(listing["data"]):
                require(len(found) < 800)
                require_codex_access(row)
                model = row["model"]
                effort = row["defaultReasoningEffort"]
                default = row.get("isDefault", False)
                require(type(default) is bool)
                require(isinstance(model, str) and model != "default" and _MODEL.fullmatch(model))
                require(model not in names)
                names.add(model)
                # Ultra is max with helpers, and Spool's worker lets Codex start none.
                # Persistent works on for hours. A new model with only those is left out,
                # and the others are as good as before.
                skip = ("ultra", "persistent")
                default_tier = row.get("defaultServiceTier")
                require(default_tier is None or isinstance(default_tier, str))
                fast = default_tier in ("fast", "priority")
                faster = False
                tiers = row.get("serviceTiers")
                require(tiers is None or isinstance(tiers, list))
                for tier in tiers or ():
                    require_codex_access(tier)
                    tier_id = tier.get("id")
                    require(isinstance(tier_id, str) or (fast and tier_id is None))
                    if not fast and not faster:
                        faster = tier_id == "priority"
                supported = row.get("supportedReasoningEfforts")
                require(supported is None or isinstance(supported, list))
                needs_max = effort in skip
                if not needs_max:
                    require(isinstance(effort, str) and _EFFORT.fullmatch(effort))
                efforts = []
                seen = set(skip)
                for item in supported or ():
                    require_codex_access(item)
                    level = item["reasoningEffort"]
                    require(isinstance(level, str))
                    if level not in seen:
                        seen.add(level)
                        efforts.append(level)
                        if not needs_max and level != effort:
                            require(_EFFORT.fullmatch(level))
                if needs_max:
                    if "max" not in seen:
                        require(not default)  # Skipping it could hide a second default.
                        continue
                    effort = "max"
                    require(_EFFORT.fullmatch(effort))
                    for level in efforts:
                        if level != effort:
                            require(_EFFORT.fullmatch(level))
                uses = {"model": model, "effort": effort, "fast": fast, "place": place,
                        "efforts": efforts, "faster": faster}
                found[model] = uses
                if default:
                    require("default" not in found)
                    found["default"] = uses
            require("default" in found)
            models = found
    return limits, models


def spawn(command, cwd, env, *, pipe=False):
    return subprocess.Popen(
        command,
        cwd=cwd,
        env=env,
        start_new_session=not WINDOWS,
        stdin=subprocess.PIPE if pipe else subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )


_AGY_MODEL = re.compile(rb"^[ \t]*(gemini-[a-z0-9-]{1,80})[ \t]+", re.MULTILINE)
_MODEL_ROWS = 2000


def agy_models(binary, cwd, env, timeout=10):
    """The models in the group that Spool reads the limits of. Others of Antigravity
    draw from a group of their own. The effort is a part of each name."""
    child = spawn([binary, "models"], cwd, env)
    expired = []

    def expire():
        expired.append(1)
        # A read has no timeout of its own, so after ten seconds end the CLI instead.
        with suppress(OSError):
            if WINDOWS:
                child.kill()
            else:
                os.killpg(child.pid, signal.SIGKILL)

    deadline = time.monotonic() + timeout
    timer = Timer(timeout, expire)
    timer.start()
    try:
        try:
            said = child.stdout.read(MAX_BYTES + 1)
        finally:
            timer.cancel()
            timer.join()
        require(len(said) <= MAX_BYTES)
        require(child.wait(timeout=max(0, deadline - time.monotonic())) == 0)
    finally:
        stop(child)
    # A helper can hold stdout open after the CLI exits successfully.
    require(not expired)
    models = {}
    for match in _AGY_MODEL.finditer(said):
        # The first character of the label takes at most four UTF-8 bytes.
        start = match.end()
        if start == len(said):
            continue
        first = said[start]
        label = chr(first) if first < 128 else said[start:start + 4].decode(errors="replace")[0]
        if label.isspace():
            continue
        name = match.group(1).decode()
        if "orchestrator" in name or name in models:
            continue
        models[name] = {"model": name, "place": len(models)}
        if len(models) == _MODEL_ROWS:
            break
    return models


def not_started(name):
    raise Reason(f"Could not start {name}. Check that it is installed and executable. "
                 "List its directory in PATH using an absolute path.")


def stop(child):
    # Let app-server shut down on EOF before escalating. A hung process
    # may have children holding a pipe, so signal the private process group.
    if child.stdin:
        with suppress(OSError):
            child.stdin.close()
    with suppress(OSError):
        child.stdout.close()
    if WINDOWS:
        try:
            child.wait(timeout=0.5)
        except subprocess.TimeoutExpired:
            with suppress(OSError):
                child.kill()
            with suppress(subprocess.TimeoutExpired):
                child.wait(timeout=1)
        return
    def group_exists():
        child.poll()
        try:
            os.killpg(child.pid, 0)
        except (ProcessLookupError, PermissionError):
            # macOS refuses instead when all that is left has already ended.
            return False
        return True

    with suppress(subprocess.TimeoutExpired):
        child.wait(timeout=0.5)
    for sig in (signal.SIGTERM, signal.SIGKILL):
        if not group_exists():
            return
        with suppress(ProcessLookupError, PermissionError):
            os.killpg(child.pid, sig)
        until = time.monotonic() + 0.5
        delay = 0.01
        while (remaining := until - time.monotonic()) > 0:
            if not group_exists():
                return
            time.sleep(min(delay, remaining))
            delay *= 4
    # A child stuck in kernel I/O may not exit promptly after SIGKILL.
    with suppress(subprocess.TimeoutExpired):
        child.wait(timeout=1)


def fetch(provider, timeout, *, want_models=True, group=None, mappings=None):
    command = {"codex": ["codex", "app-server"], "agy": ["agy", "usage", "--json"], "muse": ["muse", "serve"]}[provider]
    read = {"codex": read_codex, "muse": read_muse}.get(provider)
    # The last ones say how this computer reaches the internet, see `network` in src/transport.rs.
    names = "HTTPS_PROXY ALL_PROXY NO_PROXY https_proxy all_proxy no_proxy SSL_CERT_FILE SSL_CERT_DIR NODE_EXTRA_CA_CERTS"
    env = {"HOME": os.environ.get("HOME"), "PATH": os.environ.get("PATH")}
    env.update((name, os.environ[name]) for name in names.split() if os.environ.get(name))
    # The settings folder of a second account. It is here only if the pool names it.
    if provider == "codex" and os.environ.get("CODEX_HOME"):
        env["CODEX_HOME"] = os.environ["CODEX_HOME"]
    if not env["PATH"]:
        not_started(provider)
    # Keep shell launchers on Windows and relative PATH entries out of the trusted command path.
    env["PATH"] = pathsep.join(
        entry for entry in env["PATH"].split(pathsep)
        if os.path.isabs(entry) and (not WINDOWS or os.path.splitdrive(entry)[0])
    )
    binary = shutil.which(command[0] + (".exe" if WINDOWS else ""), path=env["PATH"])
    if binary is None:
        not_started(provider)
    # A relative lookup can resolve into an untrusted folder.
    require(os.path.isabs(binary) and (not WINDOWS or binary.lower().endswith(".exe")))
    command[0] = binary
    if WINDOWS:
        env["HOME"] = env["HOME"] or os.environ.get("USERPROFILE")
        env.update(SYSTEMROOT=os.environ.get("SYSTEMROOT"), USERPROFILE=env["HOME"])
    if not env["HOME"]:
        setting = "HOME or USERPROFILE" if WINDOWS else "HOME"
        raise Reason(f"{setting} is not set. Set {setting} so the CLI can find your sign-in.")
    if WINDOWS and not env["SYSTEMROOT"]:
        raise Reason("SYSTEMROOT is not set. Set SYSTEMROOT so Windows can start the CLI.")
    with tempfile.TemporaryDirectory(prefix="spool-usage-") as cwd:
        try:
            child = spawn(command, cwd, env, pipe=bool(read))
        except OSError:
            not_started(provider)
        # One deadline for the entire exchange, including slow output.
        # Spool's Windows job also supervises the CLI's descendants.
        deadline = time.monotonic() + timeout
        expired = []
        if WINDOWS:
            def expire():
                expired.append(1)
                with suppress(OSError):
                    child.kill()

            timer = Timer(timeout, expire)
            timer.start()
        else:
            def expire(*_):
                expired.append(1)
                raise TimeoutError()

            signal.signal(signal.SIGALRM, expire)
            signal.alarm(timeout)
        stopped = False
        try:
            if read:
                return read_codex(child, want_models=False) if read is read_codex and not want_models else read(child)
            result, models = decode(child.stdout.read(MAX_BYTES + 1)), {}
            groups = require_agy_success(result)
            require(child.wait() == 0)
            # The reading arrived, so the deadline does not run while the group ends.
            if WINDOWS:
                timer.cancel()
            else:
                left = signal.alarm(0)
            began = time.monotonic()
            # A reaped CLI frees its process group's ID. End the group's helpers
            # now, before a model request gives that ID time to be another job's.
            stop(child)
            stopped = True
            deadline += time.monotonic() - began
            if not WINDOWS:
                signal.alarm(left)
            if groups and want_models and os.environ.get("SPOOL_MODELS") == "1":
                if group is not None:
                    # A slow model list must not turn a refusal into a timeout.
                    limits = agy_limits(result, group)
                    for source in mappings or ():
                        if source not in limits or "error" in limits[source]:
                            return result, models
                remaining = deadline - time.monotonic()
                if remaining > 0:
                    with suppress(Exception):  # The limits count without it.
                        with tempfile.TemporaryDirectory(prefix="spool-usage-") as model_cwd:
                            models = agy_models(command[0], model_cwd, env, min(10, remaining))
            return result, models
        except (Reason, TimeoutError):
            raise
        except Exception:
            # Never echo the reply, which may contain private data.
            raise Reason("The CLI stopped or sent no usable reading. Check that it is signed in "
                         "and up to date.")
        finally:
            if WINDOWS:
                timer.cancel()
                timer.join()
            else:
                signal.alarm(0)
            # The timer may fire late, or a model list may swallow its error.
            late = time.monotonic() >= deadline
            if not stopped:
                stop(child)
            if expired or late:
                raise TimeoutError()


class AddMapping(argparse.Action):
    def __call__(self, parser, namespace, values, option_string=None):
        if namespace.map is None:
            namespace.map = []
        namespace.map.append(values)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # Never echo unrecognized arguments, which may contain private data.
        raise Arguments()


def main():
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("provider", choices=("claude", "codex", "antigravity", "agy", "muse"))
    mode = parser.add_mutually_exclusive_group(required=True)
    # Each invocation gets a fresh list. argparse's append copies all earlier mappings.
    mode.add_argument("--map", metavar="SOURCE=WINDOW", action=AddMapping,
                      help="map a provider limit to a Spool window. To map both Codex "
                           "limits, use --map primary=short --map secondary=week")
    mode.add_argument("--inventory", action="store_true", help="show Codex profile or agy group quotas")
    parser.add_argument("--limit-id", action="append", help="select a Codex rate limit bucket")
    parser.add_argument("--require-complete", action="store_true",
                        help="map all Codex windows and require same-bucket views to agree on them")
    parser.add_argument("--group", action="append",
                        help="agy --map requires the exact name of an enabled group. "
                             "Use --inventory instead of --group and --map to check group "
                             "names and quotas")
    parser.add_argument("--fetch", action="store_true", help="contact Codex, agy or Muse Code for usage")
    parser.add_argument("--timeout", type=int, help="fetch deadline in seconds (1-30, default 30)")
    args = parser.parse_args()
    if args.fetch and args.provider not in ("codex", "agy", "muse"):
        raise Reason("--fetch works only with codex, agy or muse. Feed this provider's "
                     "snapshot on standard input without --fetch.")
    require_args(not args.limit_id or (args.provider == "codex" and len(args.limit_id) == 1))
    require_args(not args.inventory or args.provider in ("codex", "agy"))
    require_args(not args.inventory or args.limit_id in (None, ["codex"]))
    require_args(args.group is None or (args.provider == "agy" and not args.inventory))
    if args.provider == "agy" and not args.inventory and args.group is None:
        raise Arguments("No observation. agy --map requires --group with the exact name "
                        "of an enabled group. List the exact group names with --inventory.")
    require_args(not args.group or len(args.group) == 1)
    if args.timeout is not None and not args.fetch:
        raise Arguments("No observation. --timeout requires --fetch. "
                        "Omit --timeout when piping a snapshot.")
    require_args(args.timeout is None or 1 <= args.timeout <= 30)
    selected = args.limit_id[0] if args.limit_id else None
    group = args.group[0] if args.group else None
    require_args(all(name and name.isprintable() for name in (selected, group) if name is not None))
    mappings = None if args.inventory else mappings_for(args.provider, args.map)
    if args.require_complete:
        require_args(args.provider == "codex" and mappings and "primary" in mappings)
    if args.fetch:
        data, models = fetch(args.provider, args.timeout or 30, want_models=not args.inventory,
                             group=group, mappings=mappings)
    else:
        # A terminal sends no snapshot, and reading one would wait without a word.
        raw = b"" if sys.stdin is None or sys.stdin.isatty() else sys.stdin.buffer.read(MAX_BYTES + 1)
        if not raw or raw.isspace():
            raise Reason("No snapshot arrived on standard input. Pipe a fresh provider snapshot "
                         "into this command.")
        data, models = decode(raw), {}
    now = int(time.time())
    if args.inventory:
        result = codex_inventory(data, now) if args.provider == "codex" else agy_inventory(data, now)
    else:
        result = normalize(data, args.provider, mappings, selected, group, now,
                           require_complete=args.require_complete)
        # At 41 bytes or more per entry, a full agy list cannot fit in 64 KiB.
        if models and (args.provider != "agy" or len(models) < _MODEL_ROWS):
            result["models"] = {args.provider: models}
    wire = json.dumps(result, separators=(",", ":"))
    if len(wire) + 1 > 65536 and "models" in result:
        del result["models"]
        wire = json.dumps(result, separators=(",", ":"))
    require(len(wire) + 1 <= 65536)
    emit(wire)


def cli():
    try:
        main()
    except Reason as why:
        sys.exit(refuse(why))
    except Arguments as why:
        sys.exit(str(why) or "No observation. The command line is invalid. Check it with --help.")
    except TimeoutError:
        # With 75 Spool goes on with the last reading until that is too old.
        sys.exit(refuse("The CLI did not answer before the deadline. Check that it is "
                        "online and signed in.", 75))
    except Exception:
        # One generic error, including for malformed JSON and missing windows.
        sys.exit("No observation. Check the snapshot, mappings and reset times with --help.")


if __name__ == "__main__":
    cli()
