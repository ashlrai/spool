#!/usr/bin/env python3
"""Convert a fresh provider snapshot into JSON for spool observe.

Use Claude Code or Antigravity status-line JSON, a Codex app-server
account/rateLimits/read result, agy usage --json output, or the usage/refresh
result of muse serve. Feed fresh events directly. These formats do not establish when a saved copy was
captured. Every mapping is required. By default read stdin only. With
--fetch use a trusted, already signed-in Codex, Antigravity or Muse Code.
"""

import argparse
from contextlib import suppress
from datetime import datetime
from decimal import Decimal
from fractions import Fraction
from functools import lru_cache
import json
import os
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


class Reason(ValueError):
    """Why there is no reading and what to do. Spool shows this to the person, so
    it never holds anything that a provider sent."""


class Arguments(ValueError):
    """The command line is invalid. Never repeat it: it may hold private data."""


def emit(text, code=1):
    """Write the one line of output. A reader that stopped waiting, as Spool
    may after a late CLI, gets neither shutdown noise nor another exit code."""
    try:
        print(text, flush=True)
    except (OSError, ValueError):
        with suppress(OSError, ValueError):
            descriptor = sys.stdout.fileno()
            devnull = os.open(os.devnull, os.O_WRONLY)
            os.dup2(devnull, descriptor)
            os.close(devnull)
        with suppress(OSError, ValueError):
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


@lru_cache(maxsize=64)
def integer(text):
    # Bound parsing work even on Python versions without an integer digit limit.
    require(len(text) <= 64)
    return int(text)


@lru_cache(maxsize=64)
def decimal(text):
    # Bound exact conversion work for provider-supplied decimal balances.
    require(len(text) <= 256)
    return Decimal(text)


def decode(raw):
    return decode_object(
        raw,
        MAX_BYTES,
        lambda: require(False),
        empty=True,
        parse_int=integer,
        parse_float=decimal,
        object_only=False,
    )


@lru_cache(maxsize=64)
def exact_fraction(value):
    return Fraction(value)


def remaining_bps(value, *, fraction=False):
    # Avoid binary floats and rounded subtraction near a basis-point boundary.
    require(type(value) in (int, Decimal))
    require(0 <= value <= (1 if fraction else 100))
    if type(value) is Decimal:
        require(abs(value.as_tuple().exponent) <= 128)
        value = exact_fraction(value)
    return int(value * 10000 if fraction else 10000 - value * 100)


_STAMP = re.compile(
    r"([0-9]{4}-[0-9]{2}-[0-9]{2})[Tt]([0-9]{2}:[0-9]{2}:[0-9]{2})"
    r"(?:\.([0-9]{1,9}))?([Zz]|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])"
)


@lru_cache(maxsize=64)
def reset_seconds(text):
    # Absolute RFC 3339 timestamps only. A countdown in an old snapshot
    # would incorrectly extend the window if added to the current time.
    match = _STAMP.fullmatch(text)
    require(match)
    date, clock, fraction, offset = match.groups()
    if fraction is not None:
        clock += "." + (fraction + "000000")[:6]
    if offset[0] in "Zz":
        offset = "+00:00"
    return int(datetime.fromisoformat(date + "T" + clock + offset).timestamp())


def require_codex_access(record):
    # A non-empty time window does not override a provider-side block.
    require(isinstance(record, dict) and "error" not in record)
    for flag in ("spendControlReached", "disabled", "permissionDenied"):
        require(record.get(flag, False) is False)
    for flag in ("hasPermission", "enabled"):
        require(record.get(flag, True) is True)


def codex_out(record):
    allowed = record.get("ordinaryUsageAllowed", True)
    require(type(allowed) is bool)
    return allowed is False or record.get("rateLimitReachedType") is not None


def require_codex_reason(data, views, sources):
    """A plan that is used up has to show the window with nothing left. Only
    that one tells when it comes back."""
    out = [codex_out(view) for view in (data, data.get("result", data), *views) if view is not None]
    require(not any(out) or any(
        isinstance(view.get(source), dict) and view[source].get("usedPercent") == 100
        for view in views if view is not None for source in sources
    ))


def codex_limits(data, limit_id):
    require_codex_access(data)
    result = data.get("result", data)
    if result is not data:
        require_codex_access(result)
    default = result.get("rateLimits")
    buckets = result.get("rateLimitsByLimitId")
    require(buckets is None or isinstance(buckets, dict))
    if default is None and buckets is None:
        raise Reason("The Codex usage report has no rateLimits object. Check that Codex is "
                     "signed in and up to date, or pipe a fresh account/rateLimits/read result.")
    key = limit_id
    if limit_id is None or buckets is None:
        require_codex_access(default)
        key = default.get("limitId")
        require(key is None or (type(key) is str and key != ""))
        # Legacy responses can be selected by ID only if the ID is explicit.
        if limit_id in (None, key) and (not key or buckets is None or key not in buckets):
            return default, None
    # Cross-check only a known alias. Never substitute a different bucket.
    if limit_id not in (None, key) or key not in buckets:
        raise Reason("The Codex usage report lacks the selected limit bucket. Check --limit-id "
                     "and that Codex is signed in to the right plan.")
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
    require(duration is None or (type(duration) is int and 0 < duration <= 10080))
    reset = window["resetsAt"]
    require(type(reset) is int and now < reset <= 253402300799)
    used = window["usedPercent"]
    remaining = remaining_bps(used)
    require(not codex_out(window) or used == 100)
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
    other_window = alias.get(source) if alias is not None else None
    if other_window is not None:
        other, deadline, minutes = codex_window(other_window, now)
        require(duration is None or minutes is None or duration == minutes)
        # Tolerate minor drift without granting extra time or capacity.
        remaining, reset = min(remaining, other), min(reset, deadline)
        if duration is None:
            duration = minutes
    return remaining, reset, duration


def codex_inventory(data, now):
    # Starter profiles always select this exact bucket. No account fields or
    # top-level windows are emitted, so this report cannot authorize work.
    limits, alias = codex_limits(data, "codex")
    sources = codex_sources(limits, alias)
    report = {
        "version": 1,
        "source": "codex",
        "observed_at": now,
        "recommended_track": "codex-dual" if "secondary" in sources else "codex",
    }
    for source in sources:
        remaining, reset, duration = codex_reading(limits, alias, source, now)
        report[source] = {"remaining_bps": remaining, "reset_at": reset}
        if duration is not None:
            report[source]["duration_minutes"] = duration
    require_codex_reason(data, (limits, alias), sources)
    return report


def agy_groups(data, wanted=None, *, inventory=False):
    require(data["status"] == "SUCCESS" and "error" not in data)
    require(data.get("disabled", False) is False)
    turns = data["num_turns"]
    require(type(turns) is int and turns == 0)
    command = data["command"]
    require(command["name"] == "usage" and "error" not in command)
    require(command.get("disabled", False) is False)
    report = command["data"]
    require("error" not in report)
    require(report.get("disabled", False) is False)
    groups = report["groups"]
    require(isinstance(groups, list) and len(groups) <= 32)
    if inventory:
        require(groups)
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


def agy_inventory_step(fetched):
    if fetched:
        return "Run usage.py agy --inventory --fetch"
    return "Pipe the same snapshot into usage.py agy --inventory"


def agy_limits(data, group, *, fetched=False):
    require(group is not None)
    selected = agy_groups(data, group)
    if selected is None:
        raise Reason("The configured agy group is not in the usage report. "
                     f"{agy_inventory_step(fetched)} to list the exact group names.")
    require("error" not in selected and selected.get("disabled", False) is False)
    buckets = selected["buckets"]
    require(isinstance(buckets, list) and len(buckets) <= 32)
    return unique([(item["window"], item) for item in buckets])


def agy_reading(bucket, disabled, now):
    # Keep display-only partial readings separate from the collector's
    # all-or-nothing mappings. A disabled row can retain a stale fraction.
    if disabled:
        return {"state": "disabled"}
    if "error" in bucket:
        return {"state": "unknown"}
    disabled = bucket.get("disabled", False)
    if disabled is True:
        return {"state": "disabled"}
    try:
        require(disabled is False)
        fraction = bucket.get("remaining_fraction")
        result = {"remaining_bps": remaining_bps(fraction, fraction=True)}
        stamp = bucket.get("reset_time")
        if stamp is not None:
            reset = reset_seconds(stamp)
            require(now < reset <= 253402300799)
            result["reset_at"] = reset
    except (ValueError, TypeError, OverflowError, OSError):
        return {"state": "unknown"}
    # A positive fraction below one basis point still isn't an explicit zero.
    result["state"] = "reported" if "reset_at" in result else "reset_unknown"
    if fraction == 0:
        result["state"] = "exhausted"
    return result


_GROUP = re.compile(r"[A-Za-z0-9][A-Za-z0-9 .,()_+&-]{0,95}")


def agy_inventory(data, now):
    groups = agy_groups(data, inventory=True)
    rows = []
    for group in groups:
        require("error" not in group)
        name = group["name"]
        require(_GROUP.fullmatch(name))
        require(name == name.strip())
        disabled = group.get("disabled", False)
        require(type(disabled) is bool)
        buckets = group["buckets"]
        require(isinstance(buckets, list) and len(buckets) <= 32)
        selected = unique(
            [(b["window"], b) for b in buckets]
        )
        rows.append({"name": name, **{period: agy_reading(selected.get(period, {}), disabled, now) for period in ("5h", "weekly")}})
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
        require_args(_TARGET.fullmatch(target) and target not in targets)
        require_args(allowed is None or source in allowed)
        result[source] = target
        targets.add(target)
    require_args(result)
    return result


def normalize(data, provider, mappings, limit_id, group, now, *,
              require_complete=False, fetched=False):
    require(isinstance(data, dict) and "error" not in data)
    observed = now
    if provider in ("claude", "antigravity", "muse"):
        require(data.get("disabled", False) is False)
    if provider == "codex":
        limits, alias = codex_limits(data, limit_id)
        if require_complete:
            sources = codex_sources(limits, alias)
            again = "Start over in a new folder with "
            if len(sources) > len(mappings):
                raise Reason(f"Your plan has a second limit. {again}codex-dual in place of codex.")
            if len(sources) < len(mappings):
                raise Reason(f"Your plan has only one limit. {again}codex in place of codex-dual.")
    elif provider == "agy":
        limits = agy_limits(data, group, fetched=fetched)
    elif provider == "muse":
        limits = data["usage"]
        require(isinstance(limits, dict) and "error" not in limits)
        require(limits.get("disabled", False) is False)
        # Meta says when it counted, which is not always now.
        observed = limits["observedAtMs"]
        require(type(observed) is int)
        observed //= 1000
        require(0 < observed <= now)
    else:
        key = "rate_limits" if provider == "claude" else "quota"
        limits = data.get(key)
        name = "Claude Code" if provider == "claude" else "Antigravity"
        if not isinstance(limits, dict):
            raise Reason(f"The snapshot has no {name} {key} object. Pipe the fresh "
                         f"status-line snapshot that {name} produces into this command.")
        require("error" not in limits)
        require(limits.get("disabled", False) is False)

    windows = {}
    disabled = []
    exhausted = False
    for source, target in mappings.items():
        if provider == "agy" and source not in limits:
            raise Reason("The configured agy window is not in the usage report. "
                         f"{agy_inventory_step(fetched)} to list the group's windows.")
        window = limits.get(source)
        if window is None:
            raise Reason("The configured window is not in the usage report. Check the --map "
                         "source names.")
        require(isinstance(window, dict))
        if provider != "codex":  # codex_window checks its own.
            require("error" not in window)
            if provider == "agy" and window.get("disabled") is True:
                # When weekly quota is gone the CLI can omit the shorter
                # reset and still show a positive, unusable fraction.
                disabled.append(target)
                continue
            require(window.get("disabled", False) is False)
        if provider == "claude":
            remaining = remaining_bps(window["used_percentage"])
            reset = window["resets_at"]
        elif provider == "codex":
            remaining, reset, _ = codex_reading(limits, alias, source, now)
        elif provider == "muse":
            used, reset = window["usedPercent"], window["resetsAtMs"]
            require(type(used) is int and type(reset) is int)
            remaining = remaining_bps(min(used, 100))  # It counts on beyond the plan.
            reset //= 1000
        else:
            # remaining_amount alone gives no denominator for a percentage.
            fraction = window["remaining_fraction"]
            remaining = remaining_bps(fraction, fraction=True)
            exhausted = exhausted or fraction == 0
            reset = reset_seconds(window["reset_time"])
        if provider in ("claude", "antigravity") and type(reset) is int and reset <= now:
            raise Reason("The snapshot's reset time has already passed. Pipe a fresh "
                         f"{name} status-line snapshot into this command.")
        require(type(reset) is int and now < reset <= 253402300799)  # through year 9999
        windows[target] = {"remaining_bps": remaining, "reset_at": reset}
    if provider == "codex":
        require_codex_reason(data, (limits, alias), mappings)
    result = {"version": 1, "observed_at": observed, "windows": windows}
    if disabled:
        # Only a simultaneous explicit zero in the same group justifies
        # this form. Never synthesize a reset for the disabled sibling.
        require(exhausted)
        result["disabled_windows"] = disabled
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
    ask("initialize", 1, {"clientInfo": {"name": "spool", "version": "1"}, "capabilities": {"experimentalApi": True}})
    send("initialized")
    return ask("usage/refresh", 2, {}), {}


_MODEL = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,95}")
_MODELS = re.compile(_MODEL.pattern + r"(?:\n" + _MODEL.pattern + r")*")
_EFFORT = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,31}")


def kill_group(child):
    # A read has no timeout of its own, so end the CLI instead.
    with suppress(OSError):
        if WINDOWS:
            child.kill()
        else:
            os.killpg(child.pid, signal.SIGKILL)


def read_codex(child, *, want_models=True, limit_id=None):
    send, ask = rpc_client(
        child, MAX_BYTES, reply, require, lambda value: json.dumps(value).encode()
    )
    ask("initialize", 1, {"clientInfo": {"name": "spool", "title": "Spool", "version": "1"}})
    send("initialized")
    limits, models = ask("account/rateLimits/read", 2, {}), {}
    if want_models and os.environ.get("SPOOL_MODELS") == "1":
        # Codex never says in a call which model it uses. Spool starts it without
        # the settings of its user, so it takes the default of this list. The
        # limits count without it.
        with suppress(Exception):
            selected = limit_id
            if selected is None:
                default = limits.get("rateLimits", {})
                require(isinstance(default, dict))
                selected = default.get("limitId")
            require(selected in (None, "codex"))
            found = {}
            names = []
            named, checked = set(), None  # Models share a few effort names.
            # Spool's worker always goes to OpenAI, whatever the settings name.
            expired = []

            def expire():
                expired.append(1)
                kill_group(child)

            timer = Timer(10, expire)
            timer.start()
            try:
                rows = ask("model/list", 3, {"modelProvider": "openai"})["data"]
            finally:
                timer.cancel()
                timer.join()
            require(not expired)
            require(isinstance(rows, list) and len(rows) <= 800)
            for place, row in enumerate(rows):
                model = row["model"]
                effort = row["defaultReasoningEffort"]
                require(isinstance(model, str) and model != "default")
                require(model not in found)
                names.append(model)
                fast = row.get("defaultServiceTier") in ("fast", "priority")
                uses = {"model": model, "effort": effort, "fast": fast, "place": place}
                # Ultra is max with helpers, and Spool's worker lets Codex start none.
                # Persistent works on for hours.
                require(effort not in ("ultra", "persistent"))
                require(isinstance(effort, str) and (effort == checked or _EFFORT.fullmatch(effort)))
                checked = effort
                efforts = []
                seen = set()
                for item in row.get("supportedReasoningEfforts") or ():
                    level = item["reasoningEffort"]
                    if level in ("ultra", "persistent"):
                        continue
                    require(isinstance(level, str))
                    size = len(seen)
                    seen.add(level)
                    if len(seen) > size:
                        efforts.append(level)
                named |= seen
                uses["efforts"] = efforts
                uses["faster"] = not fast and any(tier["id"] in ("fast", "priority") for tier in row.get("serviceTiers") or ())
                found[model] = uses
                default = row.get("isDefault", False)
                require(type(default) is bool)
                if default is True:
                    require("default" not in found)
                    found["default"] = uses
            joined = "\n".join(names)
            require(joined.count("\n") == len(names) - 1)
            require(_MODELS.fullmatch(joined))
            require("default" in found)
            require(all(map(_EFFORT.fullmatch, named)))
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


_AGY_MODEL = re.compile(r"(?m)^[ \t]*(gemini-[a-z0-9-]{1,80})[ \t]+\S")
_AGY_PREFIX = re.compile(rb"(?m)^[ \t]*(gemini-[a-z0-9-]{1,80})[ \t]+\S")
_MODEL_ROWS = 2000


def agy_models(binary, cwd, env, timeout=10):
    """The models in the group that Spool reads the limits of. Others of Antigravity
    draw from a group of their own. The effort is a part of each name."""
    child = spawn([binary, "models"], cwd, env)
    expired = []

    def expire():
        expired.append(1)
        kill_group(child)

    timer = Timer(timeout, expire)
    try:
        timer.start()
        said = child.stdout.read(MAX_BYTES + 1)
        require(len(said) <= MAX_BYTES and child.wait() == 0)
    finally:
        try:
            timer.cancel()
            if timer.is_alive():  # One that never started cannot be joined.
                timer.join()
            stop(child)
        except TimeoutError:
            # The fetch's alarm can cut this cleanup short. Leave nothing running.
            kill_group(child)
            raise
    require(not expired)
    models = {}
    seen = set()
    start = 0
    while True:
        hit = said.find(b"gemini-", start)
        if hit < 0:
            break
        nl = said.rfind(b"\n", start, hit)
        line_start = start if nl < 0 else nl + 1
        end = said.find(b"\n", hit)
        if end < 0:
            end = len(said)
        start = end + 1
        prefix = _AGY_PREFIX.match(said, line_start, end)
        if prefix is None:
            continue
        raw = prefix.group(1)
        if b"orchestrator" in raw or raw in seen:
            continue
        if 0x20 < said[prefix.end() - 1] < 0x80:
            name = said[prefix.start(1):prefix.end(1)].decode()
        else:
            # Include a whole UTF-8 character so text whitespace rules still apply.
            line = said[prefix.start(1):min(end, prefix.end() + 3)]
            match = _AGY_MODEL.match(line.decode(errors="replace"))
            if match is None:
                continue
            name = match.group(1)
        models[name] = {"model": name, "place": len(models)}
        seen.add(raw)
        if len(models) == _MODEL_ROWS:
            break
    return models


def not_started(name):
    raise Reason(f"Could not start {name}. Check that it is installed and on PATH.")


def stop(child):
    # Let app-server shut down on EOF before escalating. A hung process
    # may have children holding a pipe, so signal the private process group.
    if child.stdin:
        with suppress(OSError, ValueError):
            child.stdin.close()
    with suppress(OSError, ValueError):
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
    with suppress(subprocess.TimeoutExpired):
        child.wait(timeout=0.5)


def fetch(provider, timeout, *, want_models=True, limit_id=None):
    command = {"codex": ["codex", "app-server"], "agy": ["agy", "usage", "--json"], "muse": ["muse", "serve"]}[provider]
    read = {"codex": read_codex, "muse": read_muse}.get(provider)
    env = {"HOME": os.environ.get("HOME"), "PATH": os.environ.get("PATH") or ""}
    # A relative entry can resolve into an untrusted folder during the lookup or later.
    env["PATH"] = os.path.pathsep.join(filter(os.path.isabs, env["PATH"].split(os.path.pathsep)))
    if not env["PATH"]:
        not_started(provider)
    # Keep shell launchers on Windows and relative PATH entries out of the trusted command path.
    binary = shutil.which(command[0] + (".exe" if WINDOWS else ""), path=env["PATH"])
    if binary is None:
        not_started(provider)
    # A relative lookup can resolve into an untrusted folder.
    if not os.path.isabs(binary) or (WINDOWS and not binary.lower().endswith(".exe")):
        raise Reason("The CLI path is not trusted. Put its installed executable on an absolute PATH entry.")
    command[0] = binary
    if WINDOWS:
        env["HOME"] = env["HOME"] or os.environ.get("USERPROFILE")
        env.update(SYSTEMROOT=os.environ.get("SYSTEMROOT"), USERPROFILE=env["HOME"])
    if not env["HOME"]:
        raise Reason("HOME is not set. Set HOME so the CLI can find your sign-in.")
    if WINDOWS and not env["SYSTEMROOT"]:
        raise Reason("SYSTEMROOT is not set. Set SYSTEMROOT so Windows can start the CLI.")
    try:
        temporary = tempfile.TemporaryDirectory(prefix="spool-usage-")
    except OSError:
        raise Reason("Could not create a private working folder for the CLI. Check that "
                     "the system temporary folder exists, is writable and has free space.")
    with temporary as cwd:
        try:
            child = spawn(command, cwd, env, pipe=bool(read))
        except OSError:
            not_started(provider)
        # One deadline for the entire exchange, including slow output.
        # Spool's Windows job also supervises the CLI's descendants.
        deadline = time.monotonic() + timeout
        expired = []
        in_cleanup = False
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
                if not in_cleanup:
                    raise TimeoutError()

            signal.signal(signal.SIGALRM, expire)
            signal.alarm(timeout)
        try:
            if read:
                result = read_codex(child, want_models=want_models, limit_id=limit_id) if read is read_codex else read(child)
            else:
                data, models = decode(child.stdout.read(MAX_BYTES + 1)), {}
                require(child.wait() == 0)
                if want_models and os.environ.get("SPOOL_MODELS") == "1":
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise TimeoutError()
                    with suppress(Exception):  # The limits count without it.
                        with tempfile.TemporaryDirectory(prefix="spool-usage-") as model_cwd:
                            models = agy_models(command[0], model_cwd, env, min(10, remaining))
                result = data, models
            # A late reply or model list can reach the deadline before the timer fires.
            if time.monotonic() >= deadline:
                raise TimeoutError()
            return result
        except (Reason, TimeoutError):
            raise
        except Exception:
            # Never echo the reply, which may contain private data.
            raise Reason("The CLI stopped or sent no usable reading. Check that it is signed in "
                         "and up to date.")
        finally:
            in_cleanup = True
            if WINDOWS:
                timer.cancel()
                timer.join()
            else:
                signal.alarm(0)
            stop(child)
            # A model list may swallow the deadline's error. Late is still late.
            if expired:
                raise TimeoutError()


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # Never echo unrecognized arguments, which may contain private data.
        raise Arguments()


def main():
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("provider", choices=("claude", "codex", "antigravity", "agy", "muse"))
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--map", metavar="SOURCE=WINDOW", action="append",
                      help="source names: claude five_hour/seven_day/spend_limit; codex primary/secondary; "
                           "muse window/weekly; antigravity quota keys; for agy windows run "
                           "usage.py agy --inventory --fetch")
    mode.add_argument("--inventory", action="store_true", help="show Codex profile or agy group quotas")
    parser.add_argument("--limit-id", action="append", help="select a Codex rate limit bucket")
    parser.add_argument("--require-complete", action="store_true",
                        help="map all Codex windows and require same-bucket views to agree on them; "
                             "find your profile with usage.py codex --inventory --fetch")
    parser.add_argument("--group", action="append",
                        help="exact agy model group; list names with usage.py agy --inventory --fetch")
    parser.add_argument("--fetch", action="store_true", help="contact Codex, agy or Muse Code for usage")
    parser.add_argument("--timeout", type=int, help="fetch deadline in seconds (1-30, default 30)")
    args = parser.parse_args()
    if args.fetch and args.provider not in ("codex", "agy", "muse"):
        raise Reason("--fetch works only with codex, agy or muse. Feed this provider's "
                     "snapshot on standard input without --fetch.")
    require_args(not args.limit_id or (args.provider == "codex" and len(args.limit_id) == 1))
    require_args(not args.inventory or args.provider in ("codex", "agy"))
    require_args(not args.inventory or args.limit_id in (None, ["codex"]))
    require_args((args.group is not None) == (args.provider == "agy" and not args.inventory))
    require_args(not args.group or len(args.group) == 1)
    require_args(args.timeout is None or (args.fetch and 1 <= args.timeout <= 30))
    selected = args.limit_id[0] if args.limit_id else None
    group = args.group[0] if args.group else None
    require_args(all(name and name.isprintable() for name in (selected, group) if name is not None))
    mappings = None if args.inventory else mappings_for(args.provider, args.map)
    if args.require_complete:
        require_args(args.provider == "codex" and mappings and "primary" in mappings)
    if args.fetch:
        # The model lists go with agy's Gemini group and Codex's codex bucket, not other limits.
        data, models = fetch(args.provider, args.timeout or 30,
                             want_models=not args.inventory and group in (None, "Gemini Models")
                             and selected in (None, "codex"), limit_id=selected)
    else:
        try:
            raw = sys.stdin.buffer.read(MAX_BYTES + 1)
        except (AttributeError, OSError, ValueError):  # None if closed at startup.
            raise Reason("Could not read the snapshot from standard input. Pipe a fresh provider "
                         "snapshot into this command again.")
        if not raw or raw.isspace():
            raise Reason("No snapshot arrived on standard input. Pipe a fresh provider snapshot "
                         "into this command.")
        data, models = decode(raw), {}
    now = int(time.time())
    if args.inventory:
        result = codex_inventory(data, now) if args.provider == "codex" else agy_inventory(data, now)
    else:
        result = normalize(data, args.provider, mappings, selected, group, now,
                           require_complete=args.require_complete, fetched=args.fetch)
        if models:
            result["models"] = {args.provider: models}
    wire = json.dumps(result, separators=(",", ":"))
    if len(wire) + 1 > 65536 and "models" in result:
        del result["models"]
        wire = json.dumps(result, separators=(",", ":"))
    require(len(wire) + 1 <= 65536)
    emit(wire)


if __name__ == "__main__":
    try:
        main()
    except Reason as why:
        sys.exit(refuse(why))
    except Arguments:
        sys.exit("No observation. The command line is invalid. Check it with --help.")
    except TimeoutError:
        # With 75 Spool goes on with the last reading until that is too old.
        sys.exit(refuse("The CLI did not answer before the deadline. Check that it is "
                        "online and signed in.", 75))
    except Exception:
        # One generic error, including for malformed JSON and missing windows.
        sys.exit("No observation. Check the snapshot, mappings and reset times with --help.")
