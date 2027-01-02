#!/usr/bin/env python3
"""What is known of Grok Build without a task: its command, and the models of its cloud.

  python3 -I -S grok.py inventory [--usage]
  python3 -I -S grok.py cloud

A session in that cloud is started by hosted.py.
"""

import argparse
import concurrent.futures
import errno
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
MAX_MODEL_LENGTH = len("composer-nnn.nnn.nnn")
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
    return background(fn).result(timeout=max(0, seconds))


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
    LINE = re.compile(rb"^[ \t]+usage(?:\t|[ \t]{2})", re.MULTILINE).search

    def __init__(self):
        self.reset()
        self.found = False

    def reset(self):
        self.state = self.at = self.plan = 0
        self.gap = 0

    def feed(self, chunk):
        if self.found:
            return
        pos = 0
        fast = isinstance(chunk, bytes)
        if fast and b"\r" in chunk:
            chunk = chunk.replace(b"\r", b"\n")
        while pos < len(chunk):
            if fast and self.state == 0:
                match = self.LINE(chunk, pos)
                if match is not None:
                    self.state = 4
                    self.plan = 0
                    pos = match.end()
                    continue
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
            elif self.state in (1, 2):
                if self.state == 1 and byte in b" \t":
                    continue
                if byte == self.WORD[self.at]:
                    self.at += 1
                    self.state = 3 if self.at == len(self.WORD) else 2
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
    LINE = re.compile(rb"^[ \t]+--json(?:\t|[ \t]{2})", re.MULTILINE).search


def local_process(binary, args, cwd, env, deadline, consume):
    require(time.monotonic() < deadline, "timeout")
    try:
        child = subprocess.Popen(
            [binary, "--no-auto-update", *args],
            env=env,
            cwd=cwd,
            start_new_session=not WINDOWS,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        )
    except (FileNotFoundError, IsADirectoryError, NotADirectoryError, PermissionError):
        raise Problem("missing") from None
    except OSError as exc:
        if exc.errno == errno.ENOEXEC:
            raise Problem("unsupported") from None
        raise

    def read():
        with child.stdout:
            # A matched probe stops the CLI; every other consume checks its exit.
            return consume(child)

    try:
        return bounded(read, deadline - time.monotonic())
    except (concurrent.futures.TimeoutError, TimeoutError, subprocess.TimeoutExpired):
        raise Problem("timeout") from None
    finally:
        stop_child(child)


def local_command(binary, args, cwd, env, deadline):
    def consume(child):
        raw = child.stdout.read(128 * 1024 + 1)
        require(len(raw) <= 128 * 1024, "oversized")
        require(child.wait(timeout=max(0, deadline - time.monotonic())) == 0)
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
        # EOF can supply the final word boundary for "plan".
        if scan.end():
            return True
        require(child.wait(timeout=max(0, deadline - time.monotonic())) == 0)
        return False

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
        # A slash at the end changes nothing. Any other spelling can lead elsewhere through a link.
        entries = list(
            dict.fromkeys(
                normal
                for entry in os.environ.get("PATH", "").split(os.pathsep)
                if os.path.isabs(entry)
                if (normal := os.path.normpath(entry)) in (entry, entry.rstrip(os.sep))
            )
        )
        name = "grok.exe" if WINDOWS else "grok"
        candidates = (shutil.which(os.path.join(entry, name)) for entry in entries)
        binary = next(filter(None, candidates), None)
        if not binary:
            return unavailable("missing")
        require(os.path.isabs(binary))
        if WINDOWS:
            binary = os.path.realpath(binary)
            require(binary.lower().endswith(".exe"))
        deadline = time.monotonic() + 14
        with tempfile.TemporaryDirectory(prefix="spool-grok-") as cwd:
            env = {"HOME": cwd, "PATH": os.pathsep.join(entries), "TMPDIR": cwd}
            if WINDOWS:
                systemroot = os.environ.get("SYSTEMROOT")
                require(systemroot and os.path.isabs(systemroot) and os.path.isdir(systemroot))
                env.update(USERPROFILE=cwd, SYSTEMROOT=systemroot, TEMP=cwd, TMP=cwd)

            def run(*args):
                return local_command(binary, args, cwd, env, deadline)

            try:
                raw = run("--version")
            except Problem as exc:
                if str(exc) == "invalid_response":
                    return unavailable("unsupported")
                raise
            version = re.fullmatch(
                rb"grok ([0-9]{1,6}(?:\.[0-9]{1,6}){2})(?: \([a-f0-9]{7,40}\))?(?: \[[a-z]+\])?",
                raw.strip(),
            )
            if not version:
                return unavailable("unsupported")
            info.update(cli="ok", cli_version=version[1].decode("ascii"))
            if not usage:
                return info
            homes = (os.environ.get("USERPROFILE") if WINDOWS else None, os.environ.get("HOME"))
            absolute = (path for path in homes if path and os.path.isabs(path))
            home = next(filter(os.path.isdir, absolute), None)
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
            raw = run("usage", "--json")
            try:
                decode(raw)
            except (Problem, ValueError):
                info["usage"] = "invalid_response"
                return info
            info["usage"] = "unrecognized"
    except Problem as exc:
        reason = str(exc)
        if info["cli"] == "ok" and reason in ("timeout", "invalid_response", "oversized"):
            info["usage"] = "invalid_response" if reason == "oversized" else reason
        elif reason in ("missing", "timeout", "unsupported"):
            return unavailable(reason)
        elif reason == "oversized":
            return unavailable("unsupported")
    except Exception:
        pass
    return info



def exchange(path):
    key = os.environ.get(KEY, "").strip()
    require(key, "missing")
    require(re.fullmatch(r"[a-zA-Z0-9._-]{8,512}", key), "unauthorized")
    headers = {
        "Accept": "application/json",
        "User-Agent": "Spool-Grok/1",
        "Authorization": "Bearer " + key,
    }

    connections = []
    expired = False

    def close(conn):
        sock = conn.sock
        if sock is not None:
            try:
                sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
        conn.close()

    def send():
        address, proxy = way_to(BUILD)
        conn = http.client.HTTPSConnection(address, timeout=12, context=trust())
        if proxy is not None:
            conn.set_tunnel(BUILD, headers=proxy)
        connections.append(conn)
        try:
            require(not expired, "timeout")
            conn.request("GET", path, headers=headers)
            response = conn.getresponse()
            if response.status != 200:
                codes = {
                    401: "unauthorized",
                    403: "forbidden",
                    408: "timeout",
                    429: "rate_limited",
                    504: "timeout",
                }
                raise Problem(codes.get(response.status, "failed"))
            header = response.getheader
            transfer_encoding = header("Transfer-Encoding", None)
            chunked = (transfer_encoding or "").strip().lower() == "chunked"
            require(transfer_encoding is None or chunked)
            if chunked and not response.chunked:
                response.chunked = True
                response.chunk_left = None
                response.length = None
            content_encoding = header("Content-Encoding", "identity")
            require(content_encoding.strip().lower() == "identity")
            content_type = header("Content-Type", "")
            require("," not in content_type)
            require(content_type.split(";")[0].strip().lower() == "application/json")
            size = response.length
            if size is None:
                # http.client also leaves length unset for a malformed Content-Length.
                require(header("Content-Length", None) is None)
            else:
                length = header("Content-Length", "").rstrip(" \t")
                require(re.fullmatch(r"[0-9]+", length))
                require(0 < size <= LIMIT)
            raw = response.read(size + 1 if size is not None else LIMIT + 1)
            require(size is None or size == len(raw))
            try:
                return decode(raw)
            except ValueError:
                raise Problem("invalid_response") from None
        finally:
            conn.close()

    try:
        return bounded(send, 14)
    except (concurrent.futures.TimeoutError, TimeoutError, socket.timeout):
        expired = True
        for conn in connections:
            close(conn)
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
            if len(model) > MAX_MODEL_LENGTH or model in seen:
                continue
            seen.add(model)
            if not model.startswith(("grok-", "composer-")):
                continue
            version = model.partition("-")[2][:1]
            if "1" <= version <= "9" and re.fullmatch(MODEL, model):
                found.add(model)
                require(len(found) <= 128)
        info.update(state="ok", models=sorted(found))
    except Problem as exc:
        if str(exc) in ("unauthorized", "forbidden", "rate_limited", "invalid_response", "offline", "timeout"):
            info["state"] = str(exc)
    except Exception:
        pass
    return info


class Arguments(argparse.ArgumentParser):
    def error(self, message):
        # Never echo unknown arguments. They may contain a pasted credential.
        raise Problem("arguments")


def parse(args):
    parser = Arguments(prog="grok.py", allow_abbrev=False)
    commands = parser.add_subparsers(dest="operation", required=True)
    local_help = (
        "Read local CLI metadata. "
        "If cli reports 'missing', install grok (or grok.exe on Windows) "
        "in an absolute PATH directory."
    )
    local = commands.add_parser("inventory", allow_abbrev=False, help=local_help, description=local_help)
    usage_help = (
        "Ask the CLI for its plan-level JSON. "
        "If usage reports 'missing_home', set HOME (or USERPROFILE on Windows) "
        "to a home directory."
    )
    local.add_argument("--usage", action="store_true", help=usage_help)
    cloud_help = (
        "Read Grok Build's cloud model list. "
        f"If cloud reports 'missing', set {KEY} in your environment."
    )
    commands.add_parser("cloud", allow_abbrev=False, help=cloud_help, description=cloud_help)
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
    print(canonical(result).decode())
    return code


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
