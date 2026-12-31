#!/usr/bin/env python3
"""Seal and unwrap cloud grants. The laptop vault is never uploaded.

A cloud grant is a scoped copy of one key the person allowed. Each grant has
its own data key, wrapped by SPOOL_CLOUD_KMS_KEY, so the stored row alone is
useless. This unwraps a grant only in memory, on that user's factory runtime:
it reads one line of JSON on stdin and answers with one line on stdout:

  {"op": "seal", "user_id": "usr_…", "grant_id": "gr_…", "scope": "token",
   "grant": {"secret": "…", "hosts": ["api.example.com"]}}
  {"op": "unwrap", "user_id": "usr_…", "grant_id": "gr_…", "scope": "token",
   "ciphertext": "…"}

The seal answer is {"ciphertext": "…"}, the unwrap answer {"grant": {…}}.
Anything refused ends the program without a key value on either stream.

site/api/cloud/grants.mjs speaks this same spool-grant-v1 envelope.
"""

import base64
import binascii
import hmac
import json
import os
import re
import secrets
import struct
import sys

VERSION = 1
NONCE = 12
TAG = 16
DATA_KEY = 32
WRAPPED = DATA_KEY + TAG
HOST = re.compile(r"[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?(?::[0-9]{1,5})?\Z", re.I)


class Invalid(Exception):
    """The key, the ciphertext or the request is not usable. Say no more."""


def _rotl(value, bits):
    return ((value << bits) | (value >> (32 - bits))) & 0xFFFFFFFF


def _quarter(state, a, b, c, d):
    state[a] = (state[a] + state[b]) & 0xFFFFFFFF
    state[d] = _rotl(state[d] ^ state[a], 16)
    state[c] = (state[c] + state[d]) & 0xFFFFFFFF
    state[b] = _rotl(state[b] ^ state[c], 12)
    state[a] = (state[a] + state[b]) & 0xFFFFFFFF
    state[d] = _rotl(state[d] ^ state[a], 8)
    state[c] = (state[c] + state[d]) & 0xFFFFFFFF
    state[b] = _rotl(state[b] ^ state[c], 7)


def _block(key, counter, nonce):
    """One 64-byte ChaCha20 block, RFC 8439 2.3."""
    state = list(struct.unpack("<8I", key))
    state = [0x61707865, 0x3320646E, 0x79622D32, 0x6B206574] + state
    state += [counter & 0xFFFFFFFF]
    state += list(struct.unpack("<3I", nonce))
    working = state[:]
    for _ in range(10):
        _quarter(working, 0, 4, 8, 12)
        _quarter(working, 1, 5, 9, 13)
        _quarter(working, 2, 6, 10, 14)
        _quarter(working, 3, 7, 11, 15)
        _quarter(working, 0, 5, 10, 15)
        _quarter(working, 1, 6, 11, 12)
        _quarter(working, 2, 7, 8, 13)
        _quarter(working, 3, 4, 9, 14)
    return struct.pack(
        "<16I", *((working[i] + state[i]) & 0xFFFFFFFF for i in range(16))
    )


def _stream(key, nonce, data, counter=1):
    out = bytearray()
    for at in range(0, len(data), 64):
        block = _block(key, counter, nonce)
        counter = (counter + 1) & 0xFFFFFFFF
        out += bytes(a ^ b for a, b in zip(data[at : at + 64], block))
    return bytes(out)


def _poly1305(key, message):
    """One-time authenticator, RFC 8439 2.5. The message here is always padded."""
    r = int.from_bytes(key[:16], "little") & 0x0FFFFFFC0FFFFFFC0FFFFFFC0FFFFFFF
    s = int.from_bytes(key[16:], "little")
    acc, prime = 0, (1 << 130) - 5
    for at in range(0, len(message), 16):
        acc = ((acc + int.from_bytes(message[at : at + 16] + b"\x01", "little")) * r) % prime
    return ((acc + s) % (1 << 128)).to_bytes(16, "little")


def _pad(data):
    return b"\x00" * (-len(data) % 16)


def _mac_data(aad, ciphertext):
    return aad + _pad(aad) + ciphertext + _pad(ciphertext) + struct.pack(
        "<QQ", len(aad), len(ciphertext)
    )


def _seal(key, nonce, aad, plain):
    """ChaCha20-Poly1305, RFC 8439 2.8, as node:crypto's chacha20-poly1305."""
    tag_key = _block(key, 0, nonce)[:32]
    ciphertext = _stream(key, nonce, plain)
    return ciphertext + _poly1305(tag_key, _mac_data(aad, ciphertext))


def _open(key, nonce, aad, data):
    if len(data) < TAG + 1:
        raise Invalid()
    ciphertext, tag = data[:-TAG], data[-TAG:]
    tag_key = _block(key, 0, nonce)[:32]
    if not hmac.compare_digest(_poly1305(tag_key, _mac_data(aad, ciphertext)), tag):
        raise Invalid()
    return _stream(key, nonce, ciphertext)


def _aad_wrap(user_id, grant_id):
    # "|" cannot appear in an id or scope, so the fields cannot blur together.
    return f"spool-cloud-grant-wrap-v1|{user_id}|{grant_id}".encode()


def _aad_data(user_id, grant_id, scope):
    return f"spool-cloud-grant-v1|{user_id}|{grant_id}|{scope}".encode()


def kms_key(env=None):
    """The 32-byte key, base64, from SPOOL_CLOUD_KMS_KEY. Nothing weaker."""
    text = (os.environ if env is None else env).get("SPOOL_CLOUD_KMS_KEY", "")
    if not isinstance(text, str):
        raise Invalid()
    try:
        key = base64.b64decode(text, validate=True)
    except binascii.Error:
        raise Invalid() from None
    if len(key) != 32:
        raise Invalid()
    return key


def _ident(text):
    return (
        isinstance(text, str)
        and 1 <= len(text) <= 64
        and text[0] in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
        and all(ch.isascii() and (ch.isalnum() or ch in "_-") for ch in text)
    )


def _scope(text):
    return (
        isinstance(text, str)
        and 1 <= len(text) <= 64
        and all(ch.isascii() and (ch.isalnum() or ch in "_.:-") for ch in text)
    )


def grant_shape(value):
    """The sealed fields: the key itself and the hosts it may reach."""
    if not isinstance(value, dict) or set(value) - {"hosts", "secret"}:
        raise Invalid()
    secret, hosts = value.get("secret"), value.get("hosts")
    if not isinstance(secret, str) or not 0 < len(secret) <= 8192:
        raise Invalid()
    if (
        not isinstance(hosts, list)
        or not 0 < len(hosts) <= 32
        or any(
            not isinstance(host, str) or not HOST.fullmatch(host)
            for host in hosts
        )
    ):
        raise Invalid()
    return {"hosts": sorted({host.lower() for host in hosts}), "secret": secret}


def seal(key, user_id, grant_id, scope, grant):
    """The row's ciphertext: version, wrapped data key, sealed grant."""
    if not (len(key) == 32 and _ident(user_id) and _ident(grant_id) and _scope(scope)):
        raise Invalid()
    plain = json.dumps(
        grant_shape(grant), sort_keys=True, separators=(",", ":")
    ).encode()
    data = bytearray(secrets.token_bytes(DATA_KEY))
    wrap_nonce, data_nonce = secrets.token_bytes(NONCE), secrets.token_bytes(NONCE)
    wrapped = wrap_nonce + _seal(key, wrap_nonce, _aad_wrap(user_id, grant_id), data)
    body = data_nonce + _seal(
        data, data_nonce, _aad_data(user_id, grant_id, scope), plain
    )
    data[:] = bytes(DATA_KEY)
    return base64.b64encode(bytes([VERSION]) + wrapped + body).decode()


def unwrap(key, user_id, grant_id, scope, ciphertext):
    """The grant, held in memory only. A wrong key, row or byte is refused."""
    if not (
        len(key) == 32
        and _ident(user_id)
        and _ident(grant_id)
        and _scope(scope)
        and isinstance(ciphertext, str)
    ):
        raise Invalid()
    try:
        raw = base64.b64decode(ciphertext, validate=True)
    except binascii.Error:
        raise Invalid() from None
    if (
        len(raw) < 1 + NONCE + WRAPPED + NONCE + TAG + 1
        or raw[0] != VERSION
        or base64.b64encode(raw).decode() != ciphertext
    ):
        raise Invalid()
    data = bytearray(
        _open(key, raw[1 : 1 + NONCE], _aad_wrap(user_id, grant_id), raw[1 + NONCE : 1 + NONCE + WRAPPED])
    )
    rest = 1 + NONCE + WRAPPED
    try:
        plain = _open(data, raw[rest : rest + NONCE], _aad_data(user_id, grant_id, scope), raw[rest + NONCE :])
    finally:
        data[:] = bytes(DATA_KEY)
    try:
        return grant_shape(json.loads(plain))
    except (json.JSONDecodeError, UnicodeDecodeError):
        raise Invalid() from None


def _entry(line):
    """One request on stdin, checked before any key work."""
    try:
        call = json.loads(line)
    except json.JSONDecodeError:
        raise Invalid() from None
    if not isinstance(call, dict):
        raise Invalid()
    op, known = call.get("op"), {"op", "user_id", "grant_id", "scope"}
    if op == "seal":
        if set(call) - known - {"grant"} or "grant" not in call:
            raise Invalid()
        grant = grant_shape(call["grant"])
        return {"ciphertext": seal(kms_key(), call["user_id"], call["grant_id"], call["scope"], grant)}
    if op == "unwrap":
        if set(call) - known - {"ciphertext"} or not isinstance(call.get("ciphertext"), str):
            raise Invalid()
        return {"grant": unwrap(kms_key(), call["user_id"], call["grant_id"], call["scope"], call["ciphertext"])}
    raise Invalid()


def main():
    try:
        line = sys.stdin.readline()
        if not line:
            raise Invalid()
        print(json.dumps(_entry(line), sort_keys=True, separators=(",", ":")), flush=True)
    except (Invalid, binascii.Error, ValueError, TypeError, KeyError):
        print("spool cloud grant: refused", file=sys.stderr)
        raise SystemExit(1) from None


if __name__ == "__main__":
    main()
