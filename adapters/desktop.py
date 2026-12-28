#!/usr/bin/env python3
"""Check Devin's included quota or normalize a trusted reading.

Usage: python3 -I desktop.py devin [--plan pro|max [--demo|--stdin|--unavailable]]

With --demo, print a synthetic example and its conversion. With --stdin,
read one complete included balance from a trusted source using the example
input format. Supply integer remaining basis points and exact Unix reset
seconds observed within the last 30 seconds. Pro requires daily and weekly
limits. Max requires only weekly. Never include on-demand credits. With
--unavailable, emit a failure report for spool observe --unavailable.
These three modes work offline without a desktop app on any platform.

Without a mode, read a visible macOS panel. Keep desktop.swift beside
this file. With Apple developer tools and
Accessibility already available, open Settings > Usage & limits, select
Overview and keep the panel frontmost. Keep the English heading and rows
through On-demand usage visible. Other app versions or layouts may fail.
The reader cannot check the selected account or how recently the panel
refreshed. It performs no navigation or sign-in. Rounded reset text is
display-only and cannot authorize work through spool observe.
"""

import json
import os
from pathlib import Path
import re
import select
import signal
import stat
import sys
import time

HELPER = Path(__file__).resolve().with_suffix(".swift")
LABELS = {"Weekly quota": "weekly", "Daily quota": "daily"}
PLANS = {
    "pro": {"daily": "devin-pro-day", "weekly": "devin-pro-week"},
    "max": {"weekly": "devin-max-week"},
}
# Bound each interval to its calendar period plus one hour for a clock change.
MAX_PERIOD = {"daily": 25 * 3600, "weekly": 169 * 3600}
UNITS = {"day": 86400, "hour": 3600, "minute": 60}
MAX_BYTES = 4096
# Blank and byte order mark bytes may come before the byte that starts an object, the only input.
JSON_LEADING = b" \t\r\n\xef\xbb\xbf"
JSON_STARTS = b"{"
USED_RE = re.compile(r"(0|[1-9][0-9]{0,2})(?:\.([0-9]{1,6}))?% used")
RESET_RE = re.compile(r"Resets in ([1-9][0-9]{0,4}) (day|hour|minute)(s?)")


class Failure(ValueError):
    pass


TOOLS_ERROR = (
    "No display reading. Apple developer tools are not ready. Run xcode-select --install."
)
TOOLS_READY = False
ERROR_MAPS = {}


def error_map():
    process = sys.modules.get("subprocess")
    mapping = ERROR_MAPS.get(process)
    if mapping is None:
        # Missing or unconfigured Apple developer tools are named after a shim failure.
        mapping = {FileNotFoundError: TOOLS_ERROR}
        if process is not None:
            mapping[process.CalledProcessError] = TOOLS_ERROR
            # The tools check or Swift helper never finished, so the panel may be fine.
            mapping[process.TimeoutExpired] = (
                "No display reading. The macOS reader timed out. "
                "Try again or use an offline mode listed in --help."
            )
        ERROR_MAPS[process] = mapping
    return mapping


def require(ok):
    if not ok:
        raise ValueError()


def regular_file(path):
    # lstat so a symlink, writable helper, or writable folder cannot run beside this adapter.
    try:
        info = path.lstat()
    except FileNotFoundError:
        return None
    except OSError:
        return False
    writable = stat.S_IWGRP | stat.S_IWOTH
    owners = (0, os.geteuid())
    if (
        not stat.S_ISREG(info.st_mode)
        or info.st_uid not in owners
        or info.st_mode & writable
        or not os.access(path, os.R_OK)
    ):
        return False
    for i, folder in enumerate(path.absolute().parents):
        try:
            info = folder.lstat()
        except OSError:
            return False
        if (
            not stat.S_ISDIR(info.st_mode)
            or info.st_uid not in owners
            or (info.st_mode & writable and (i == 0 or not info.st_mode & stat.S_ISVTX))
        ):
            return False
    return True


def read_rows():
    global TOOLS_READY
    import subprocess

    options = {
        "stdin": subprocess.DEVNULL,
        "stderr": subprocess.DEVNULL,
        "env": {"PATH": "/usr/bin:/bin"},
        "cwd": "/",
    }
    # A working Swift shim is itself proof that developer tools are ready.
    with subprocess.Popen(
        ["/usr/bin/swift", str(HELPER)],
        stdout=subprocess.PIPE,
        # swift runs the script in a child process, so a timeout must stop the group.
        start_new_session=True,
        **options,
    ) as child:
        def stop():
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass

        try:
            code = child.wait(timeout=15)
        except BaseException:
            stop()
            raise
        if code < 0:
            raise Failure(
                "No display reading. The macOS reader was terminated by a signal. "
                "Try again or use an offline mode listed in --help."
            )
        if code != 0 and not TOOLS_READY:
            try:
                subprocess.run(
                    ["/usr/bin/xcode-select", "--print-path"],
                    stdout=subprocess.DEVNULL,
                    timeout=2,
                    check=True,
                    **options,
                )
            except subprocess.CalledProcessError as error:
                if error.returncode >= 0:
                    raise
                # A stopped check says nothing about whether the tools are installed.
                raise Failure(
                    "No display reading. The Apple developer tools check was terminated by a signal. "
                    + TRY_OFFLINE
                ) from None
            except subprocess.TimeoutExpired:
                raise Failure(
                    "No display reading. The Apple developer tools check timed out. Try again."
                ) from None
            except FileNotFoundError:
                raise
            except OSError:
                raise Failure(
                    "No display reading. The Apple developer tools check could not start. "
                    "Try again or use an offline mode listed in --help."
                ) from None
        TOOLS_READY = True
        require(code == 0)
        raw = b""
        deadline = time.monotonic() + 15
        while len(raw) <= 512:
            ready, _, _ = select.select([child.stdout], [], [], max(0, deadline - time.monotonic()))
            if not ready:
                stop()
                raise subprocess.TimeoutExpired(child.args, 15)
            try:
                chunk = os.read(child.stdout.fileno(), 513 - len(raw))
            except OSError:
                raise Failure(
                    "No display reading. The macOS reader's output could not be read. Try again."
                )
            if not chunk:
                break
            raw += chunk
        if len(raw) > 512:
            stop()
            # Oversized helper output is a desktop.swift problem, not a panel problem.
            raise Failure(
                "No display reading. desktop.swift printed more than 512 bytes. "
                "Restore the original file or use an offline mode listed in --help."
            )
    return json.loads(raw.decode("utf-8"))


def report(rows, now, plan=None):
    require(isinstance(rows, list) and 1 <= len(rows) <= 2)
    windows = {}
    for row in rows:
        require(isinstance(row, list) and len(row) == 3)
        label, value, hint = row
        if not all(isinstance(part, str) for part in row):
            raise Failure(
                "No display reading. desktop.swift printed a quota row with a nontext value. "
                "Restore the original file or use an offline mode listed in --help."
            )
        # A failed lookup would carry unknown panel text in its KeyError.
        require(label in LABELS)
        key = LABELS[label]
        require(key not in windows)
        match = USED_RE.fullmatch(value)
        require(match)
        used = int(match[1]) * 1_000_000 + int((match[2] or "").ljust(6, "0"))
        require(used <= 100_000_000)
        timing = RESET_RE.fullmatch(hint)
        require(timing and bool(timing[3]) == (timing[1] != "1"))
        require(int(timing[1]) * UNITS[timing[2]] <= MAX_PERIOD[key])
        windows[key] = {"remaining_bps": (100_000_000 - used) // 10_000, "reset_hint": hint}
    require("weekly" in windows)
    if plan is not None and windows.keys() != PLANS[plan].keys():
        # Valid panel rows that do not match --plan point to the wrong plan, not a broken panel.
        raise Failure(
            "No display reading. The visible quota rows do not match the selected --plan. "
            "Check --plan or run without it."
        )
    windows = {key: windows[key] for key in ("daily", "weekly") if key in windows}
    return {"version": 1, "source": "devin-desktop", "observed_at": now, "windows": windows}


def reject_constant(value):
    raise json.JSONDecodeError("Invalid JSON constant", value, 0)


def unique(pairs):
    obj = {}
    size = 0
    setdefault = obj.setdefault
    length = len
    for key, value in pairs:
        size += 1
        setdefault(key, value)
        if length(obj) != size:
            raise Failure(
                "No reading. The input contains a duplicate key. "
                "Remove it and send the included balance shown in --demo."
            )
    return obj


def normalize(data, plan, now):
    if not isinstance(data, dict):
        raise Failure(
            "No reading. The input must be a JSON object. "
            "Send the included balance in the input format shown in --demo."
        )
    if data.get("demo") is True:
        raise Failure(
            "No reading. The input is a --demo example. "
            "Send a fresh included balance in the input format shown in --demo."
        )
    if data.get("source") == "devin-desktop":
        raise Failure(
            "No reading. The input is a devin-desktop display report "
            "with rounded reset times. Send exact Unix reset_at seconds "
            "in the input format shown in --demo."
        )
    if "windows" in data and "included" not in data:
        raise Failure(
            "No reading. The input is already a normalized report. "
            "Send a fresh included balance in the input format shown in --demo."
        )
    if data.keys() != {"version", "plan", "observed_at", "included"}:
        raise Failure(
            "No reading. The input must have exactly version, plan, observed_at "
            "and included. Use the input format shown in --demo."
        )
    if type(data["version"]) is not int or data["version"] != 1:
        raise Failure(
            "No reading. The input version must be integer 1. "
            "Use the input format shown in --demo."
        )
    if data["plan"] != plan:
        raise Failure(
            f"No reading. The input plan does not match --plan {plan}. "
            "Pass the matching --plan or send a balance for that plan."
        )
    observed = data["observed_at"]
    if type(observed) is not int:
        raise Failure(
            "No reading. observed_at must be integer Unix seconds. "
            "Use the input format shown in --demo."
        )
    included = data["included"]
    periods = PLANS[plan]
    require(isinstance(included, dict))
    if included.keys() != periods.keys():
        raise Failure(
            f"No reading. The input included limits do not match --plan {plan}. "
            "Send exactly the included periods shown in --demo."
        )
    if not (0 < observed <= now and now - observed <= 30):
        # The demo clock is historical, so comparing with --demo cannot fix this.
        raise Failure(
            "No reading. observed_at is not within the last 30 seconds. "
            "Read the balance again and send that time in Unix seconds."
        )
    windows = {}
    ended = False
    for period, name in periods.items():
        row = included[period]
        if not isinstance(row, dict) or row.keys() != {"remaining_bps", "reset_at"}:
            raise Failure(
                f"No reading. The {period} limit must be an object with exactly "
                "remaining_bps and reset_at. Use the input format shown in --demo."
            )
        remaining, reset = row["remaining_bps"], row["reset_at"]
        if type(remaining) is not int or not 0 <= remaining <= 10_000:
            raise Failure(
                f"No reading. The {period} remaining_bps must be an integer from 0 to 10000. "
                "Send basis points, where 6300 means 63% remaining, as shown in --demo."
            )
        if type(reset) is not int:
            raise Failure(
                f"No reading. The {period} reset_at must be integer Unix seconds. "
                "Send exact reset_at seconds in the input format shown in --demo."
            )
        if reset < observed:
            raise Failure(
                f"No reading. The {period} reset_at is earlier than observed_at. "
                "Read the balance again and send exact Unix reset_at seconds."
            )
        if reset > observed + MAX_PERIOD[period]:
            raise Failure(
                f"No reading. The {period} reset_at is later than its quota period allows. "
                "Send exact Unix reset_at seconds in the input format shown in --demo."
            )
        ended = ended or reset <= now
        windows[name] = {"remaining_bps": remaining, "reset_at": reset}
    if ended:
        # The input was well formed, but its balance belongs to a period that has ended.
        raise Failure("No reading. A limit reset after it was read. Read the balance again.")
    return {"version": 1, "observed_at": observed, "windows": windows}


DEMOS = {}
DEMO_JSON = {}


def demo(plan):
    import copy

    cached = DEMOS.get(plan)
    if cached is not None:
        return cached
    # Use a fixed historical clock and an envelope rejected by spool observe.
    now = 1_700_000_000
    example = {
        "version": 1,
        "plan": plan,
        "observed_at": now,
        "included": {"weekly": {"remaining_bps": 6300, "reset_at": now + 4 * 86400}},
    }
    if plan == "pro":
        example["included"]["daily"] = {"remaining_bps": 8750, "reset_at": now + 3600}
    result = {"demo": True, "input": example, "output": normalize(example, plan, now)}
    DEMOS[plan] = result
    return result


def main(argv):
    message = "No display reading. The command is not one listed in --help."
    try:
        plan = None
        output = None
        if argv[-1:] in (["--help"], ["-h"]):
            # -OO strips the docstring, and a help request must still never read the panel.
            output = __doc__ or "No help text under -OO. Run again without it."
        elif argv != ["devin"]:
            require(len(argv) in (3, 4) and argv[:2] == ["devin", "--plan"] and argv[2] in PLANS)
            plan = argv[2]
        if output is not None:
            pass
        elif sys.stdout is None:
            # No report can be delivered, so launch no reader and consume no input.
            output = ""
        elif output is None and len(argv) == 4:
            message = "No reading. Check the plan and fresh included limits against --demo."
            if argv[3] == "--demo":
                output = DEMO_JSON.get(plan)
                if output is None:
                    output = DEMO_JSON[plan] = json.dumps(demo(plan), separators=(",", ":"))
            elif argv[3] == "--stdin":
                import threading

                try:
                    raw = bytearray()
                    extend = raw.extend
                    stream = sys.stdin.buffer
                    # A timed-out reader must not hold stdin's buffered shutdown lock.
                    stream = getattr(stream, "raw", stream)
                    read = stream.read
                    outcome = []
                    stopped = threading.Event()
                    is_stopped = stopped.is_set
                    monotonic = time.monotonic

                    def read_stdin():
                        try:
                            limit = MAX_BYTES + 1
                            size = 0
                            head = b""
                            # A stop can arrive during the append, so check before each read too.
                            while not is_stopped():
                                chunk = read(limit - size)
                                if chunk is None:
                                    raise OSError("Standard input would block")
                                if is_stopped():
                                    break
                                if chunk:
                                    extend(chunk)
                                    size = len(raw)
                                # No later byte can turn a wrong start into an object, so wait for none.
                                if (
                                    not chunk or size >= limit
                                    or (not head and (head := chunk.lstrip(JSON_LEADING)[:1])
                                        and head not in JSON_STARTS)
                                ):
                                    outcome.append((monotonic(), None))
                                    break
                        except BaseException as exc:
                            outcome.append((monotonic(), exc))

                    reader = threading.Thread(target=read_stdin, daemon=True)
                    deadline = monotonic() + 15
                    reader.start()
                    try:
                        reader.join(max(0, deadline - monotonic()))
                    finally:
                        stopped.set()
                    # A stopped reader also exits, so only its own record shows complete input.
                    timed_out = not outcome or outcome[0][0] > deadline
                    if not timed_out and outcome[0][1] is not None:
                        raise OSError("Standard input could not be read") from None
                except (AttributeError, OSError, ValueError, RuntimeError):
                    raise Failure(
                        "No reading. Standard input could not be read. "
                        "Run again with it open and readable."
                    )
                if timed_out:
                    raise Failure(
                        "No reading. Standard input did not finish within 15 seconds. "
                        "Close it after the included balance shown in --demo."
                    )
                if len(raw) > MAX_BYTES:
                    raise Failure(
                        f"No reading. The input is larger than {MAX_BYTES} bytes. "
                        "Send only the included balance shown in --demo."
                    )
                # Drop an accepted byte order mark in place, so one alone is still empty input.
                if raw.startswith(b"\xef\xbb\xbf"):
                    del raw[:3]
                # A blank that JSON does not allow stops the reader, so it is not empty input.
                if not raw or (raw.isspace() and raw[-1:] in JSON_LEADING):
                    raise Failure(
                        "No reading. Standard input contains no balance. "
                        "Send the included balance shown in --demo, then close standard input."
                    )
                try:
                    data = json.loads(
                        raw.decode("utf-8"), object_pairs_hook=unique, parse_constant=reject_constant
                    )
                except RecursionError:
                    raise Failure(
                        "No reading. The input JSON is nested too deeply. Compare it with --demo."
                    )
                except (UnicodeDecodeError, json.JSONDecodeError):
                    raise Failure(
                        "No reading. The input is not one UTF-8 JSON document. Compare it with --demo."
                    )
                result = normalize(data, plan, time.time())
            elif argv[3] == "--unavailable":
                result = {
                    "version": 1,
                    "observed_at": int(time.time()),
                    "windows": list(PLANS[plan].values()),
                }
            else:
                raise Failure("No reading. The mode is not one listed in --help.")
        else:
            message = (
                "No display reading. This computer is not macOS. "
                "Use an offline mode listed in --help."
            )
            require(sys.platform == "darwin")
            status = regular_file(HELPER)
            if not status:
                # Tell a missing helper from one refused for what it is.
                raise Failure(
                    "No display reading. desktop.swift is missing beside this adapter. "
                    "Restore the original file there or use an offline mode listed in --help."
                    if status is None
                    else "No display reading. desktop.swift beside this adapter is a link, is not "
                    "readable, or the helper, its folder or an ancestor directory is not trusted. "
                    "Restore the original helper in a trusted private location, or use an offline mode listed in --help."
                )
            message = "No display reading. Check Devin's focused Usage & limits panel and --help."
            try:
                rows = read_rows()
            except (UnicodeDecodeError, json.JSONDecodeError):
                raise Failure(
                    "No display reading. desktop.swift did not print one UTF-8 JSON document. "
                    "Restore the original file or use an offline mode listed in --help."
                )
            result = report(rows, int(time.time()), plan)
        if output is None:
            output = json.dumps(result, separators=(",", ":"))
        try:
            require(sys.stdout is not None)
            print(output, flush=True)
        except (OSError, ValueError):
            # Closing drops unwritten text, which shutdown would flush again and exit 120.
            try:
                sys.stdout.close()
            except (AttributeError, OSError, ValueError):
                pass
            raise Failure(
                "No output. The report could not be written to standard output. "
                "Run again with it open and writable."
            ) from None
        return 0
    except Exception as exc:
        print(exc if isinstance(exc, Failure) else error_map().get(type(exc), message), file=sys.stderr)
        return 1


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except KeyboardInterrupt:
        # End quietly, as the other signals do, rather than print a traceback.
        sys.exit(128 + signal.SIGINT)
