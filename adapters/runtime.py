"""Shared helpers for Spool adapters. Standard library only.

A copy sent on stdin already has this file in front, marked by READY. A file
beside the adapter loads it by path, including under python3 -I -S.
"""

from concurrent.futures import Future
import os
import ssl
import sys
from threading import Thread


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


def unique_pairs(pairs, fail):
    result = dict(pairs)
    if len(result) != len(pairs):
        fail()
    return result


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
