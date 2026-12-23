#!/usr/bin/env python3
"""What is known of Grok Build without a task: its command, and the models of its cloud.

  python3 -I -S grok.py inventory [--usage]
  python3 -I -S grok.py cloud

A session in that cloud is started by hosted.py.
"""

import argparse
from concurrent.futures import Future
from contextlib import suppress
import http.client
import json
import os
import re
import shutil
import signal
import ssl
import subprocess
import sys
import tempfile
from threading import Thread
import time


BUILD = "api.cursor.com"
KEY = "GROK_BUILD_API_KEY"
LIMIT = 1024 * 1024
WINDOWS = os.name == "nt"
MODEL = r"(?:grok|composer)-[1-9][0-9]{0,2}(?:\.[0-9]{1,3}){0,2}"


class Problem(Exception):
    """All exposed errors are constant codes."""


def require(condition, reason="invalid_response"):
    if not condition:
        raise Problem(reason)


def encoded(value):
    return json.dumps(
        value, ensure_ascii=True, allow_nan=False, sort_keys=True, separators=(",", ":")
    ).encode()


def decode(raw):
    def unique(pairs):
        result = dict(pairs)
        require(len(result) == len(pairs))
        return result

    def integer(s):
        require(len(s) <= 24)
        return int(s)

    def invalid(_):
        raise Problem("invalid_response")

    require(0 < len(raw) <= LIMIT)
    value = json.loads(
        raw.decode("utf-8"), object_pairs_hook=unique, parse_int=integer, parse_constant=invalid
    )
    require(isinstance(value, dict))
    return value


def bounded(fn, seconds):
    # Bound resolution and stalled pipes as well as socket operations.
    future = Future()

    def run():
        try:
            future.set_result(fn())
        except Exception as exc:
            future.set_exception(exc)

    Thread(target=run, daemon=True).start()
    return future.result(timeout=max(0, seconds))


def local_command(binary, args, cwd, env, deadline):
    require(time.monotonic() < deadline)
    child = subprocess.Popen(
        [binary, "--no-auto-update", *args],
        env=env,
        cwd=cwd,
        start_new_session=not WINDOWS,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )

    def read():
        with child.stdout:
            raw = child.stdout.read(128 * 1024 + 1)
            require(len(raw) <= 128 * 1024 and child.wait(timeout=1) == 0)
            return raw

    try:
        return bounded(read, deadline - time.monotonic())
    finally:
        if child.poll() is None:
            with suppress(OSError):
                if WINDOWS:
                    child.kill()
                else:
                    os.killpg(child.pid, signal.SIGKILL)
            child.wait(timeout=1)


def metadata():
    return dict(
        version=1,
        observed_at=int(time.time()),
        cloud_key=bool(os.environ.get(KEY)),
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
    try:
        binary = shutil.which("grok.exe" if WINDOWS else "grok")
        if not binary:
            info["cli"] = "missing"
            if usage:
                info["usage"] = "missing"
            return info
        require(os.path.isabs(binary))
        if WINDOWS:
            binary = os.path.realpath(binary)
            require(binary.lower().endswith(".exe"))
        deadline = time.monotonic() + 14
        with tempfile.TemporaryDirectory(prefix="spool-grok-") as cwd:
            env = {"HOME": cwd, "PATH": os.environ["PATH"]}
            if WINDOWS:
                env.update(USERPROFILE=cwd, SYSTEMROOT=os.environ["SYSTEMROOT"])

            def run(*args):
                return local_command(binary, args, cwd, env, deadline)

            version = re.fullmatch(
                rb"grok ([0-9]{1,6}(?:\.[0-9]{1,6}){2})(?: \([a-f0-9]{7,40}\))?",
                run("--version").strip(),
            )
            if not version:
                info["cli"] = "unsupported"
                if usage:
                    info["usage"] = "unsupported"
                return info
            info.update(cli="ok", cli_version=version[1].decode("ascii"))
            if not usage:
                return info
            # Never pass a session/turn id or treat generic token statistics
            # as the user's subscription balance.
            if not re.search(rb"(?m)^[ \t]+usage[ \t]+[^\n]*plan", run("--help")):
                info["usage"] = "unsupported"
                return info
            help_text = run("usage", "--help")
            if (
                not re.search(rb"(?m)^[ \t]+--json(?:[ \t]|\r?$)", help_text)
                or b"plan" not in help_text
            ):
                info["usage"] = "unsupported"
                return info
            home = os.environ.get("HOME") or (os.environ.get("USERPROFILE") if WINDOWS else None)
            require(home and os.path.isabs(home))
            env["HOME"] = home
            if WINDOWS:
                env["USERPROFILE"] = home
            # This installed CLI advertises JSON but no stable weekly field
            # schema is documented. Only a confirmed plan shape may fund work.
            decode(run("usage", "--json"))
            info["usage"] = "unrecognized"
    except Exception:
        pass
    return info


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


def exchange(path):
    key = os.environ.get(KEY)
    require(key, "missing")
    require(re.fullmatch(r"[a-zA-Z0-9._-]{8,512}", key), "unauthorized")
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
                codes = {401: "unauthorized", 403: "forbidden", 429: "rate_limited"}
                raise Problem(codes.get(response.status, "failed"))
            require(response.getheader("Content-Encoding", "identity") == "identity")
            require(
                response.getheader("Content-Type", "").split(";")[0].strip().lower()
                == "application/json"
            )
            size = response.length
            require(size is None or 0 < size <= LIMIT)
            raw = response.read(LIMIT + 1)
            require(size is None or size == len(raw))
            return decode(raw)
        finally:
            conn.close()

    return bounded(send, 14)


def cloud():
    info = dict(metadata(), state="failed", models=[])
    if not info["cloud_key"]:
        info["state"] = "missing"
        return info
    try:
        rows = exchange("/v1/models")["items"]
        require(isinstance(rows, list) and len(rows) <= 512)
        found = set()
        for row in rows:
            model = row["id"]
            require(isinstance(model, str))
            if re.fullmatch(MODEL, model):
                found.add(model)
        require(len(found) <= 128)
        info.update(state="ok", models=sorted(found))
    except Problem as exc:
        if str(exc) in ("unauthorized", "forbidden", "rate_limited"):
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
    local = commands.add_parser("inventory", allow_abbrev=False, help="Read local CLI metadata")
    local.add_argument("--usage", action="store_true", help="Ask the CLI for its plan-level JSON")
    commands.add_parser("cloud", allow_abbrev=False, help="Read Grok Build's cloud model list")
    return parser.parse_args(args)


def execute(args):
    if args.operation == "inventory":
        return inventory(args.usage)
    return cloud()


def main(args):
    try:
        result = execute(parse(args))
    except Problem as exc:
        result = dict(version=1, state=str(exc))
        print(encoded(result).decode())
        return 1
    except Exception:
        print('{"state":"failed","version":1}')
        return 1
    print(encoded(result).decode())
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
