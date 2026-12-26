#!/usr/bin/env python3
"""What is known of Grok Build without a task: its command, and the models of its cloud.

  python3 -I -S grok.py inventory [--usage]
  python3 -I -S grok.py cloud

A session in that cloud is started by hosted.py.
"""

import argparse
import concurrent.futures
import http.client
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time


if not globals().get("READY"):
    import runpy
    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

BUILD = "api.cursor.com"
KEY = "GROK_BUILD_API_KEY"
LIMIT = 1024 * 1024
WINDOWS = os.name == "nt"
MODEL = r"(?:grok|composer)-[1-9][0-9]{0,2}(?:\.[0-9]{1,3}){0,2}"
INDENT_END = re.compile(rb"[^ \t]").search
TOKEN_END = re.compile(rb"[^A-Za-z0-9_]").search
TOKEN_START = re.compile(rb"[A-Za-z0-9_\n]").search
PLAN_WORD = re.compile(rb"\bplan\b", re.IGNORECASE).search


class Problem(Exception):
    """All exposed errors are constant codes."""


def require(condition, reason="invalid_response"):
    if not condition:
        raise Problem(reason)


def decode(raw):
    def integer(s):
        require(len(s) <= 24)
        return int(s)

    def invalid():
        raise Problem("invalid_response")

    return decode_object(raw, LIMIT, invalid, parse_int=integer)


def bounded(fn, seconds):
    # Bound resolution and stalled pipes as well as socket operations.
    if seconds <= 0:
        raise concurrent.futures.TimeoutError
    return background(fn).result(timeout=seconds)


def plan_step(byte, at):
    # 4 waits for a boundary, 5 accepts the word, and 6 skips a longer token.
    if 65 <= byte <= 90:
        byte += 32
    token = 48 <= byte <= 57 or 97 <= byte <= 122 or byte == 95
    if at == 5:
        return 5
    if at == 4:
        return 5 if not token else 6
    if at == 6:
        return 0 if not token else 6
    if byte == b"plan"[at]:
        return at + 1
    return 6 if token else 0


class UsageScan:
    # One help line: indented WORD, a column gap, then text that contains "plan" as a word.
    # A column gap is a tab or two spaces. One space is prose, not a command.
    WORD = b"usage"
    LINE = re.compile(rb"^[ \t]+usage(?:\t|[ \t]{2})[^\n]*?\b(?i:plan)\b", re.MULTILINE).search

    def __init__(self):
        self.reset()
        self.found = False

    def reset(self):
        self.state = self.at = self.plan = self.gap = 0

    def feed(self, chunk):
        if self.found:
            return
        pos = 0
        fast = isinstance(chunk, bytes)
        while pos < len(chunk):
            if fast and self.state == 0:
                match = self.LINE(chunk, pos)
                if match is not None and match.end() < len(chunk):
                    self.found = True
                    return
                if match is not None:
                    self.state = self.plan = 4
                    return
                last_nl = chunk.rfind(10, pos)
                if last_nl >= 0:
                    pos = last_nl + 1
                    if pos >= len(chunk):
                        return
            if self.state == 5:
                # The rest of this line cannot matter. Jump to its end.
                pos = chunk.find(10, pos)
                if pos < 0:
                    return
            if fast and self.state == 1:
                indent = INDENT_END(chunk, pos)
                if indent is None:
                    return
                pos = indent.start()
            if fast and self.state == 4 and self.plan in (0, 6):
                newline = chunk.find(10, pos)
                limit = newline if newline >= 0 else len(chunk)
                if newline >= 0 or limit - pos > 5:
                    at = pos
                    while True:
                        match = PLAN_WORD(chunk, at, limit)
                        if match is None:
                            if newline >= 0:
                                self.plan = 0
                                pos = newline
                            else:
                                pos = limit - 5
                                self.plan = 0 if TOKEN_END(chunk, pos - 1, pos) is not None else 6
                            break
                        if match.start() != 0 or self.plan == 0:
                            if match.end() < len(chunk):
                                self.found = True
                                return
                            self.plan = 4
                            return
                        at = match.end()
                if self.plan == 6:
                    finish = TOKEN_END(chunk, pos)
                    if finish is None:
                        return
                    self.plan = 0
                    pos = finish.start()
                if chunk[pos] != 10:
                    start = TOKEN_START(chunk, pos)
                    if start is None:
                        return
                    pos = start.start()
            byte = chunk[pos]
            pos += 1
            if byte == 10:
                if self.plan == 4:
                    self.found = True
                    return
                self.reset()
                continue
            if self.state == 0:
                self.state = 1 if byte in b" \t" else 5
            elif self.state == 1:
                if byte == self.WORD[0]:
                    self.state = 2
                    self.at = 1
                elif byte not in b" \t":
                    self.state = 5
            elif self.state == 2:
                if byte == self.WORD[self.at]:
                    self.at += 1
                    if self.at == len(self.WORD):
                        self.state = 3
                else:
                    self.state = 5
            elif self.state == 3:
                if byte in b" \t":
                    self.gap += 2 if byte == 9 else 1
                    if self.gap >= 2:
                        self.state = 4
                else:
                    self.state = 5
            else:
                self.plan = plan_step(byte, self.plan)
                if self.plan == 5:
                    self.found = True
                    return

    def end(self):
        return self.found or self.plan == 4

    def done(self):
        return self.found


# The --json flag's help line has the same shape.
class JsonScan(UsageScan):
    WORD = b"--json"
    LINE = re.compile(rb"^[ \t]+--json(?:\t|[ \t]{2})[^\n]*?\b(?i:plan)\b", re.MULTILINE).search


def local_process(binary, args, cwd, env, deadline, consume):
    require(time.monotonic() < deadline, "timeout")
    try:
        child = subprocess.Popen(
            [binary, "--no-auto-update", *args],
            env=env,
            cwd=cwd,
            start_new_session=not WINDOWS,
            umask=-1 if WINDOWS else 0o077,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        )
    except (FileNotFoundError, PermissionError):
        raise Problem("missing") from None
    except TimeoutError:
        raise Problem("timeout") from None
    except OSError:
        raise Problem("failed") from None

    def read():
        with child.stdout:
            # A matched probe stops the CLI; every other consume checks its exit.
            return consume(child)

    try:
        return bounded(read, deadline - time.monotonic())
    except (concurrent.futures.TimeoutError, TimeoutError, subprocess.TimeoutExpired):
        raise Problem("timeout") from None
    except OSError:
        raise Problem("failed") from None
    finally:
        stop_child(child)


def local_command(binary, args, cwd, env, deadline):
    def consume(child):
        raw = child.stdout.read(128 * 1024 + 1)
        require(len(raw) <= 128 * 1024, "oversized")
        require(child.wait(timeout=max(0, deadline - time.monotonic())) == 0, "failed")
        return raw

    return local_process(binary, args, cwd, env, deadline, consume)


def local_scan(binary, args, cwd, env, deadline, scan):
    def consume(child):
        left = 128 * 1024 + 1
        while left:
            chunk = child.stdout.read1(min(4096, left))
            if not chunk:
                break
            left -= len(chunk)
            require(left, "oversized")
            scan.feed(chunk)
            if scan.done():
                # The matched line is the evidence. Stop the CLI there.
                return True
        return child.wait(timeout=max(0, deadline - time.monotonic())) == 0 and scan.end()

    return local_process(binary, args, cwd, env, deadline, consume)


def metadata():
    return dict(
        version=1,
        observed_at=int(time.time()),
        cloud_key=bool(os.environ.get(KEY, "").strip()),
        billing="unknown",
    )


def inventory(usage):
    info = dict(
        metadata(),
        cli="failed",
        cli_version=None,
        usage="failed" if usage else "offline",
        used_percent=None,
        reset_at=None,
    )
    def unavailable(reason):
        info["cli"] = reason
        info["cli_version"] = None
        if usage:
            info["usage"] = reason
        return info

    try:
        name = "grok.exe" if WINDOWS else "grok"
        binary = None
        seen = set()
        for entry in dict.fromkeys(os.environ.get("PATH", "").split(os.pathsep)):
            if not os.path.isabs(entry):
                continue
            if os.pardir in entry and os.pardir in Path(entry).parts:
                continue
            entry = os.path.normpath(entry)
            if entry in seen:
                continue
            seen.add(entry)
            binary = shutil.which(os.path.join(entry, name))
            if binary:
                break
        if not binary:
            return unavailable("missing")
        require(os.path.isabs(binary))
        if WINDOWS:
            binary = os.path.realpath(binary)
            require(binary.lower().endswith(".exe"))
        deadline = time.monotonic() + 14
        with tempfile.TemporaryDirectory(prefix="spool-grok-") as cwd:
            env = {"HOME": cwd, "PATH": os.path.dirname(binary), "TMPDIR": cwd}
            if WINDOWS:
                systemroot = os.environ.get("SYSTEMROOT")
                if not (
                    systemroot
                    and os.path.isabs(systemroot)
                    and os.pardir not in Path(systemroot).parts
                    and os.path.isdir(systemroot)
                ):
                    return unavailable("missing_systemroot")
                env.update(USERPROFILE=cwd, SYSTEMROOT=systemroot, TEMP=cwd, TMP=cwd)

            def run(*args):
                return local_command(binary, args, cwd, env, deadline)

            version = re.fullmatch(
                rb"grok ([0-9]{1,6}(?:\.[0-9]{1,6}){2})(?: \([a-f0-9]{7,40}\))?",
                run("--version").strip(),
            )
            if not version:
                return unavailable("unsupported")
            info.update(cli="ok", cli_version=version[1].decode("ascii"))
            if not usage:
                return info
            homes = (os.environ.get("USERPROFILE") if WINDOWS else None, os.environ.get("HOME"))
            home = next((
                path for path in homes
                if path and os.path.isabs(path)
                and (os.pardir not in path or os.pardir not in Path(path).parts)
                and os.path.isdir(path)
            ), None)
            if not home:
                info["usage"] = "missing_home"
                return info
            # Never pass a session/turn id or treat generic token statistics
            # as the user's subscription balance.
            for args, scan in (
                (("--help",), UsageScan),
                (("usage", "--help"), JsonScan),
            ):
                if not local_scan(binary, args, cwd, env, deadline, scan()):
                    info["usage"] = "unsupported"
                    return info
            env["HOME"] = home
            if WINDOWS:
                env["USERPROFILE"] = home
            # This installed CLI advertises JSON but no stable weekly field
            # schema is documented. Only a confirmed plan shape may fund work.
            # What the probes left behind must not be the signed-in command's project.
            with tempfile.TemporaryDirectory(prefix="spool-grok-") as clean:
                env.update((key, clean) for key in ("TMPDIR", "TEMP", "TMP") if key in env)
                raw = local_command(binary, ("usage", "--json"), clean, env, deadline)
            try:
                decode(raw)
            except (Problem, ValueError):
                info["usage"] = "invalid_response"
                return info
            info["usage"] = "unrecognized"
    except Problem as exc:
        reason = str(exc)
        if reason == "missing" or (reason == "timeout" and info["cli"] != "ok"):
            return unavailable(reason)
        if info["cli"] != "ok":
            if reason in ("failed", "oversized", "invalid_response"):
                return unavailable("unsupported")
        elif reason == "timeout":
            info["usage"] = "timeout"
        elif reason in ("invalid_response", "oversized"):
            info["usage"] = "invalid_response"
    except Exception:
        pass
    return info



def exchange(path):
    key = os.environ.get(KEY, "").strip()
    require(key, "missing")
    require(re.fullmatch(r"[a-zA-Z0-9._-]{8,512}", key), "invalid_key")
    headers = {
        "Accept": "application/json",
        "User-Agent": "Spool-Grok/1",
        "Authorization": "Bearer " + key,
    }

    def send():
        conn = http.client.HTTPSConnection(BUILD, timeout=12, context=trust())
        try:
            conn.request("GET", path, headers=headers)
            response = conn.getresponse()
            if response.status != 200:
                codes = {401: "unauthorized", 403: "forbidden", 408: "timeout", 429: "rate_limited", 504: "timeout"}
                raise Problem(codes.get(response.status, "failed"))
            content_encoding = response.getheader("Content-Encoding", "identity")
            require(content_encoding.strip().lower() == "identity")
            content_types = response.headers.get_all("Content-Type", [])
            require(len(content_types) <= 1)
            content_type = content_types[0] if content_types else ""
            require("," not in content_type and content_type.split(";")[0].strip().lower() == "application/json")
            transfers = response.headers.get_all("Transfer-Encoding", [])
            require(len(transfers) <= 1)
            transfer = transfers[0] if transfers else None
            require(transfer is None or transfer.strip().lower() == "chunked")
            lengths = response.headers.get_all("Content-Length", [])
            require(len(lengths) <= 1)
            length = lengths[0] if lengths else None
            require(length is None or transfer is None)
            declared = None
            if length is not None:
                length = length.strip()
                require(re.fullmatch(r"[0-9]{1,24}", length))
                declared = int(length)
                require(0 < declared <= LIMIT)
            size = response.length
            require(size is None or 0 < size <= LIMIT)
            require(size is None or declared is None or size == declared)
            bound = size if size is not None else declared
            raw = response.read(bound + 1 if bound is not None else LIMIT + 1)
            require(size is None or size == len(raw))
            require(declared is None or declared == len(raw))
            try:
                return decode(raw)
            except ValueError:
                raise Problem("invalid_response") from None
        finally:
            conn.close()

    try:
        return bounded(send, 14)
    except (concurrent.futures.TimeoutError, TimeoutError, socket.timeout):
        raise Problem("timeout") from None
    except OSError:
        raise Problem("offline") from None
    except http.client.HTTPException:
        raise Problem("invalid_response") from None


def cloud():
    info = dict(metadata(), state="failed", models=[])
    if not info["cloud_key"]:
        info["state"] = "missing"
        return info
    try:
        payload = exchange("/v1/models")
        require(isinstance(payload, dict))
        rows = payload.get("items")
        require(isinstance(rows, list) and len(rows) <= 512)
        found = set()
        seen = set()
        for row in rows:
            require(isinstance(row, dict))
            model = row.get("id")
            require(isinstance(model, str))
            if model not in seen and model.startswith(("grok-", "composer-")):
                seen.add(model)
                if re.fullmatch(MODEL, model):
                    found.add(model)
                    require(len(found) <= 128)
        info.update(state="ok", models=sorted(found))
    except Problem as exc:
        if str(exc) in ("missing", "unauthorized", "invalid_key", "forbidden", "rate_limited", "invalid_response", "offline", "timeout"):
            info["state"] = str(exc)
    except Exception:
        pass
    return info


class Arguments(argparse.ArgumentParser):
    def error(self, message):
        # Never echo unknown arguments. They may contain a pasted credential.
        raise Problem("arguments")


def parse(args):
    parser = Arguments(prog="grok.py", allow_abbrev=False, add_help=False)
    commands = parser.add_subparsers(dest="operation", required=True)
    local = commands.add_parser("inventory", allow_abbrev=False, add_help=False, help="Read local CLI metadata")
    local.add_argument("--usage", action="store_true", help="Ask the CLI for its plan-level JSON")
    commands.add_parser("cloud", allow_abbrev=False, add_help=False, help="Read Grok Build's cloud model list")
    return parser.parse_args(args)


def main(args):
    code = 1
    try:
        parsed = parse(args)
        result = inventory(parsed.usage) if parsed.operation == "inventory" else cloud()
        code = 0
    except Problem as exc:
        result = dict(version=1, state=str(exc))
    except Exception:
        result = dict(version=1, state="failed")
    try:
        print(canonical(result).decode(), flush=True)
    except OSError:
        try:
            sys.stdout.close()
        except OSError:
            pass
        return 1
    return code


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
