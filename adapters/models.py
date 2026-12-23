#!/usr/bin/env python3
"""Read model IDs from one CLI or loopback server, or check public catalogs.

  python3 -I -S models.py codex
  python3 -I -S models.py agy
  python3 -I -S models.py local --port 8000
  python3 -I -S models.py ollama [--port 11434]
  python3 -I -S models.py releases

No prompts, provider API keys, model downloads or billing changes. CLI
inventory uses the current local installation. Public catalogs are hints
only. A listed model does not establish account access or a usable quota.
"""

from concurrent.futures import Future, wait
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
from urllib.parse import urlsplit


LIMIT = 2 * 1024 * 1024
MAX_MODELS = 256
TIMEOUT = 15
SOURCES = {
    "codex": "https://developers.openai.com/api/docs/models.md",
    "claude": "https://platform.claude.com/docs/en/models/overview.md",
    "agy": "https://aistudio.google.com/docs/models.md",
    "grok": "https://docs.grok.com/developers/models.md",
    "glm": "https://docs.z.ai/api-reference/llm/chat-completion.md",
}
WINDOWS = os.name == "nt"


def require(value):
    if not value:
        raise ValueError()


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs))
    return obj


def decode(raw):
    def number(value):
        require(len(value) <= 32)
        return int(value)

    def invalid(_):
        raise ValueError()

    require(len(raw) <= LIMIT)
    obj = json.loads(
        raw.decode("utf-8"), object_pairs_hook=unique, parse_int=number, parse_constant=invalid
    )
    require(isinstance(obj, dict) and "error" not in obj)
    return obj


def task(fn, *args):
    # A socket timeout alone cannot bound DNS or a slowly trickling response.
    # Daemon workers never keep a finished one-shot adapter alive.
    future = Future()

    def run():
        try:
            future.set_result(fn(*args))
        except Exception as exc:
            future.set_exception(exc)

    Thread(target=run, daemon=True).start()
    return future


def inventory(rows):
    require(0 < len(rows) <= MAX_MODELS)
    seen = set()
    models = []
    for name, channels in rows:
        require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._+:/-]{0,127}", name))
        require(".." not in name and "//" not in name and name not in seen)
        seen.add(name)
        models.append({"id": name, "channels": channels})
    return models


def codex(child):
    budget = LIMIT

    def send(method, **fields):
        child.stdin.write(json.dumps(dict(method=method, **fields)).encode() + b"\n")
        child.stdin.flush()

    def request(method, index, params):
        nonlocal budget
        send(method, id=index, params=params)
        while True:
            raw = child.stdout.readline(budget + 1)
            budget -= len(raw)
            require(budget >= 0 and raw.endswith(b"\n"))
            frame = decode(raw)
            if "id" not in frame and isinstance(frame.get("method"), str):
                continue
            require(type(frame.get("id")) is int and frame["id"] == index)
            require("method" not in frame and isinstance(frame.get("result"), dict))
            return frame["result"]

    client = {"name": "spool", "title": "Spool", "version": "1"}
    request("initialize", 1, {"clientInfo": client})
    send("initialized")
    # The bundled Codex worker selects OpenAI. Never borrow a custom
    # provider's picker as evidence that the same name works in this account.
    params = {"modelProvider": "openai", "includeHidden": False, "limit": 64}
    rows, cursors = [], set()
    for index in range(2, 18):
        page = request("model/list", index, params)
        require(isinstance(page["data"], list) and len(page["data"]) <= MAX_MODELS)
        for item in page["data"]:
            require(type(item["hidden"]) is bool and type(item["isDefault"]) is bool)
            if item["hidden"]:
                continue
            model = item["model"]
            require(model == item["id"])
            if re.fullmatch(r"(?:gpt-|o)[0-9][a-z0-9.-]*", model) and not model.endswith("-latest"):
                rows.append((model, ["default"] if item["isDefault"] else []))
        cursor = page["nextCursor"]
        if cursor is None:
            require(sum(bool(channels) for _, channels in rows) <= 1)
            return inventory(rows)
        require(isinstance(cursor, str) and 0 < len(cursor) <= 4096 and cursor not in cursors)
        cursors.add(cursor)
        params["cursor"] = cursor
    raise ValueError()


def agy(raw):
    # The first column is the actual --model slug. The label is display
    # text. It may rule out a channel but never creates a model or default.
    require(len(raw) <= LIMIT)
    rows, latest = [], {}
    for line in raw.decode("utf-8").splitlines():
        if not line.strip():
            continue
        match = re.fullmatch(
            r"[ \t]*([a-z0-9][a-z0-9.-]{0,127})[ \t]+([^\x00-\x1f\x7f]{1,256})", line
        )
        require(match)
        slug, label = match.groups()
        if not re.fullmatch(r"gemini-[a-z0-9-]{1,80}", slug) or "orchestrator" in slug:
            continue
        rows.append((slug, []))
        # Only follow documented family/effort pairs and explicit integer
        # generations. Picker position and a plan-specific default can change.
        pin = re.fullmatch(
            r"gemini-([1-9][0-9]*)-(neon|carbon|hydrogen)-(low|medium|high|xhigh)", slug
        )
        if not pin:
            continue
        major, family, effort = pin.groups()
        if family == "carbon" and effort == "xhigh":
            continue
        level = "XHigh" if effort == "xhigh" else effort.title()
        if label.strip() != f"Gemini {family.title()} ({level})":
            continue
        channel = f"{family}-{effort}"
        if channel not in latest or int(major) > latest[channel][0]:
            latest[channel] = (int(major), len(rows) - 1)
    for channel, (_, index) in latest.items():
        rows[index][1].append(channel)
    return inventory(rows)


def run_cli(command, cwd, env, deadline, *, rpc=False, help_only=False):
    require(time.monotonic() < deadline)
    child = subprocess.Popen(
        command,
        cwd=cwd,
        env=env,
        start_new_session=not WINDOWS,
        stdin=subprocess.PIPE if rpc else subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT if help_only else subprocess.DEVNULL,
    )

    def read():
        # The reader owns both pipes even when the controller times out.
        # Closing a pipe from another thread can block behind a pending read.
        with child.stdout:
            if rpc:
                with child.stdin:
                    return codex(child)
            raw = child.stdout.read(LIMIT + 1)
            require(len(raw) <= LIMIT and child.wait(timeout=1) == 0)
            return raw

    job = task(read)
    try:
        return job.result(timeout=deadline - time.monotonic())
    finally:
        try:
            child.wait(timeout=0.5)
            # A helper can hold the pipe open after its launcher exits.
            stalled = not job.done()
        except subprocess.TimeoutExpired:
            stalled = True
        if stalled:
            with suppress(OSError):
                if WINDOWS:
                    child.kill()
                else:
                    os.killpg(child.pid, signal.SIGKILL)
            child.wait(timeout=1)
        wait([job], timeout=0.25)


def cli(source):
    # Use a fresh working directory, native executables and the same narrow
    # environment as the installed usage collectors. Never launch a shell.
    home = os.environ.get("HOME") or (os.environ.get("USERPROFILE") if WINDOWS else None)
    require(home and os.path.isabs(home))
    entries = [entry for entry in os.environ["PATH"].split(os.pathsep) if os.path.isabs(entry)]
    env = {"HOME": home, "PATH": os.pathsep.join(entries)}
    if WINDOWS:
        env.update(USERPROFILE=home, SYSTEMROOT=os.environ["SYSTEMROOT"])
    tool = source + (".exe" if WINDOWS else "")
    # Given a bare name, Windows looks in the current directory before PATH.
    found = (shutil.which(os.path.join(entry, tool)) for entry in entries)
    binary = next(filter(None, found), None)
    if not binary:
        raise FileNotFoundError(tool)
    require(os.path.isabs(binary))
    if WINDOWS:
        binary = os.path.realpath(binary)
        require(binary.lower().endswith(".exe"))
    is_codex = source == "codex"
    subcommand = "app-server" if is_codex else "models"
    with tempfile.TemporaryDirectory(prefix="spool-models-") as cwd:
        deadline = time.monotonic() + TIMEOUT
        # Older releases can treat an unrecognized subcommand as a prompt.
        help_text = run_cli([binary, "--help"], cwd, env, deadline, help_only=True)
        if not re.search(rb"(?m)^[ \t]+" + subcommand.encode() + rb"[ \t]+\S", help_text):
            raise NotImplementedError(subcommand)
        reply = run_cli([binary, subcommand], cwd, env, deadline, rpc=is_codex)
        return reply if is_codex else agy(reply)


def get(connection, path):
    try:
        connection.request("GET", path, headers={"Accept-Encoding": "identity"})
        response = connection.getresponse()
        # Reject redirects, partial content, rate limits and error bodies.
        require(response.status == 200)
        require(response.getheader("Content-Encoding", "identity") == "identity")
        size = response.length
        require(size is None or 0 < size <= LIMIT)
        raw = response.read(LIMIT + 1)
        require(len(raw) <= LIMIT and (size is None or size == len(raw)))
        return raw
    finally:
        connection.close()


def local(source, port):
    ollama = source == "ollama"
    raw = get(
        http.client.HTTPConnection("127.0.0.1", port, timeout=3),
        "/api/tags" if ollama else "/v1/models",
    )
    body = decode(raw)
    require(not any(body.get(key) for key in ("has_more", "next", "next_page", "next_page_token")))
    data = body["models" if ollama else "data"]
    require(isinstance(data, list) and len(data) <= MAX_MODELS)
    rows = []
    for item in data:
        model = item.get("name", item.get("model")) if ollama else item["id"]
        # Avoid emitting private filesystem paths or advertising Ollama's
        # cloud-backed models as local. Ollama also serves /v1/models, so check
        # both sources. Keep the exact advertised tag.
        if model.startswith("/") or re.match(r"^[A-Za-z]:[\\/]", model) or model == "default_model":
            continue
        if (
            item.get("remote_host")
            or item.get("remote_model")
            or model.lower().endswith(("-cloud", ":cloud"))
            or model.lower().rsplit(":", 1)[0].endswith("-cloud")
        ):
            continue
        rows.append((model, []))
    return inventory(rows)


def candidates(source, text):
    # Match only the provider's ID fields. Do not return page excerpts,
    # release notes, display names or any URL found in a response.
    lines = text.splitlines()
    if source == "glm":
        # Scope these exact API IDs to the enum of the model property. Other
        # examples, deprecated names and pricing prose cannot add candidates.
        field = lines.index("        model:")
        enum = lines.index("          enum:", field + 1)
        require(all(line.startswith("          ") for line in lines[field + 1 : enum]))
        lines = lines[enum + 1 :]
    ids = {}
    in_models = False
    for line in lines:
        if len(line) > 4096:
            continue
        if source == "claude":
            if re.match(r"^\|\s*Claude API ID\s*\|", line):
                for name in re.findall(r"\x60(claude-[a-z]+-\d+(?:-\d+){0,3})\x60", line, re.ASCII):
                    ids[name] = None
                break
            continue
        if source == "codex":
            if re.match(r"#{1,2} ", line):
                in_models = line.strip() == "## Featured models"
            if not in_models:
                continue
            match = re.match(
                r"^- \[[^\]]{1,120}\]\(/api/docs/models/((?:gpt-|o)[0-9][a-z0-9.-]*)\.md\)", line
            )
        elif source == "grok":
            if re.match(r"#{1,3} ", line):
                in_models = line.strip() == "### Text API Pricing"
            if not in_models:
                continue
            match = re.match(r"^\|\s*(grok-[0-9][a-z0-9.-]*)\s*(?:\([^|)]{1,120}\)\s*)?\|", line)
        elif source == "agy":
            match = re.fullmatch(r"\s*\*\s+\*Model code\*\s+\x60(gemini-[a-z0-9.-]+)\x60\s*", line)
            if match and set(match[1].split("-")) & {
                "audio",
                "image",
                "embedding",
                "live",
                "tts",
                "translate",
                "robotics",
            }:
                continue
        else:
            if not line.startswith("            - "):
                break
            match = re.fullmatch(r"            - (glm-[0-9][a-z0-9.-]*)\s*", line)
        if match and not match[1].endswith("-latest"):
            ids[match[1]] = None
        require(len(ids) <= MAX_MODELS)
    return [row["id"] for row in inventory([(name, []) for name in ids])]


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


def catalog(source):
    url = urlsplit(SOURCES[source])
    # Fixed origins, no redirects, cookies, proxy settings or SSL key logging.
    connection = http.client.HTTPSConnection(url.hostname, timeout=6, context=trust())
    return candidates(source, get(connection, url.path).decode("utf-8"))


def releases():
    jobs = {key: task(catalog, key) for key in SOURCES}
    done, _ = wait(jobs.values(), timeout=TIMEOUT)
    providers = {}
    remaining = MAX_MODELS
    for key, job in jobs.items():
        ids = job.result() if job in done and not job.exception() else []
        if len(ids) > remaining:
            ids = []
        remaining -= len(ids)
        providers[key] = {"ids": ids, "url": SOURCES[key], "ok": bool(ids)}
    return providers


def main(args):
    if args in (["--help"], ["-h"]):
        print(__doc__)
        return 0
    try:
        if args == ["releases"]:
            data = {"providers": releases()}
        elif args in (["codex"], ["agy"]):
            data = {"models": cli(args[0])}
        else:
            if args == ["ollama"]:
                port = 11434
            else:
                require(len(args) == 3 and args[0] in ("local", "ollama") and args[1] == "--port")
                require(re.fullmatch("[1-9][0-9]{0,4}", args[2]) and int(args[2]) <= 65535)
                port = int(args[2])
            data = {"models": task(local, args[0], port).result(timeout=5)}
        output = json.dumps(
            dict(version=1, observed_at=int(time.time()), **data), separators=(",", ":")
        )
        try:
            print(output, flush=True)
        except (OSError, ValueError):
            print("Could not write the model inventory to standard output.", file=sys.stderr)
            return 1
        return 0
    except FileNotFoundError:
        print(
            f"{args[0]} is not installed or not on PATH. Install it or fix PATH, then retry.",
            file=sys.stderr,
        )
        return 1
    except NotImplementedError as exc:
        print(
            f"The installed {args[0]} does not list the {exc} command in --help. "
            f"Update {args[0]}, then retry.",
            file=sys.stderr,
        )
        return 1
    except ConnectionRefusedError:
        print(
            f"Nothing is listening on 127.0.0.1:{port}. "
            f"Start the {args[0]} server or correct --port, then retry.",
            file=sys.stderr,
        )
        return 1
    except Exception:
        print(
            "No reliable model inventory. Check --help and the selected provider.", file=sys.stderr
        )
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
