"""Shared helpers for Spool adapters. Standard library only.

A copy sent on stdin already has this file in front, marked by READY. A file
beside the adapter loads it by path, including under python3 -I -S.
"""

from concurrent.futures import Future
import json
import os
import ssl
import sys
from threading import Thread
import unicodedata


READY = True
WINDOWS = os.name == "nt"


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


def way_to(host):
    """Where to connect to reach this host, and the headers for a proxy there, or None without
    one. That one only hands on what is encrypted for the host. Python speaks to no other kind
    than http://, so with another one the connection is direct."""
    from base64 import b64encode
    from urllib.parse import unquote, urlsplit
    from urllib.request import getproxies_environment, proxy_bypass_environment

    proxies = getproxies_environment()
    proxy = proxies.get("https") or proxies.get("all") or ""
    proxy = urlsplit(proxy if "://" in proxy else "http://" + proxy)
    if proxy.scheme != "http" or not proxy.hostname or proxy_bypass_environment(host, proxies):
        return host, None
    name, password = (unquote(part or "") for part in (proxy.username, proxy.password))
    sign_in = b64encode(f"{name}:{password}".encode()).decode()
    address = proxy.netloc.rpartition("@")[2]
    address = address if proxy.port else f"{address.rstrip(':')}:80"
    return address, {"Proxy-Authorization": "Basic " + sign_in} if name else {}


def unique_pairs(pairs, fail):
    result = dict(pairs)
    if len(result) != len(pairs):
        fail()
    return result


def decode_object(
    raw,
    limit,
    fail,
    *,
    encoding="utf-8",
    empty=False,
    parse_int=None,
    parse_float=None,
    parse_constant=True,
    catch=False,
    object_only=True,
):
    if empty:
        if len(raw) > limit:
            fail()
    elif not 0 < len(raw) <= limit:
        fail()
    options = dict(object_pairs_hook=lambda pairs: unique_pairs(pairs, fail))
    if parse_constant:
        options["parse_constant"] = lambda _: fail()
    if parse_int is not None:
        options["parse_int"] = parse_int
    if parse_float is not None:
        options["parse_float"] = parse_float
    try:
        value = json.loads(raw.decode(encoding), **options)
    except (UnicodeDecodeError, json.JSONDecodeError, RecursionError, ValueError):
        if catch:
            fail()
        raise
    if object_only and not isinstance(value, dict):
        fail()
    return value


def canonical(value):
    return json.dumps(
        value, ensure_ascii=True, allow_nan=False, sort_keys=True, separators=(",", ":")
    ).encode()


def background(fn, *args):
    future = Future()

    def run():
        try:
            future.set_result(fn(*args))
        except Exception as exc:
            future.set_exception(exc)

    Thread(target=run, daemon=True).start()
    return future


def read_upto(stream, limit):
    data = bytearray()
    while len(data) <= limit:
        chunk = stream.read(min(65536, limit + 1 - len(data)))
        if not chunk:
            break
        data.extend(chunk)
    return bytes(data)


def sync_directory(path):
    if WINDOWS:
        return
    fd = os.open(path, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0))
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def rpc_client(child, budget, decode, require, encode):
    """One JSON-RPC reader with a shared byte budget."""

    def send(method, **fields):
        child.stdin.write(encode(dict(method=method, **fields)) + b"\n")
        child.stdin.flush()

    def ask(method, seq, params, *, reject_error=False):
        nonlocal budget
        send(method, id=seq, params=params)
        while True:
            raw = child.stdout.readline(budget + 1)
            budget -= len(raw)
            require(budget >= 0 and raw.endswith(b"\n"))
            frame = decode(raw)
            if "id" not in frame and isinstance(frame.get("method"), str):
                continue
            require(type(frame.get("id")) is int and frame["id"] == seq and "method" not in frame)
            if reject_error:
                require("error" not in frame)
            else:
                require(isinstance(frame.get("result"), dict))
            return frame["result"]

    return send, ask


def legible(text):
    """What a person wrote, without signs that hide or move other text. A space of another
    kind and a sign that only joins two others are ordinary in many languages and emoji."""
    signs = []
    for sign in text:
        kind = unicodedata.category(sign)
        if sign.isprintable() or sign in "\n\t":
            signs.append(sign)
        elif kind == "Zs":
            signs.append(" ")
        elif kind in ("Zl", "Zp"):
            signs.append("\n")
        # The others have no width, turn the direction of what follows, or control a terminal.
    return "".join(signs)


def write_once(path, raw):
    # Never overwrite an existing record or follow a destination symlink.
    fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY | getattr(os, "O_BINARY", 0), 0o600)
    with os.fdopen(fd, "wb") as stream:
        stream.write(raw)
        stream.flush()
        os.fsync(stream.fileno())


def stop_child(child, group=True):
    if child.poll() is not None:
        return
    try:
        if group and not WINDOWS:
            os.killpg(child.pid, 9)
        else:
            child.kill()
    except OSError:
        pass
    try:
        child.wait(timeout=1)
    except Exception:
        pass
