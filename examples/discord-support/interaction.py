"""Offline Discord interaction boundary. No listener, credentials or outgoing messages."""
import json
import re
import shutil
import subprocess
from time import time

from support import reply


# The repository already requires Node. Use its Ed25519 verifier with a fixed
# program and a binary stdin frame: 32 public bytes, 64 signature bytes, message.
_VERIFY = """
const { createPublicKey, verify } = require('node:crypto')
const bytes = require('node:fs').readFileSync(0)
const x = bytes.subarray(0, 32).toString('base64url')
const key = createPublicKey({format: 'jwk', key: {kty: 'OKP', crv: 'Ed25519', x}})
if (verify(null, bytes.subarray(96), key, bytes.subarray(32, 96))) process.stdout.write('ok')
"""


def _id(value):
    return (isinstance(value, str) and re.fullmatch(r"[1-9][0-9]{0,19}", value)
            and int(value) < 2 ** 64)


def _unique(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError
    return fields


def _reject(value):
    raise ValueError


def _authenticate(headers, body, public_key):
    if not isinstance(headers, (tuple, list)):
        return 401
    try:
        names = ("x-signature-ed25519", "x-signature-timestamp", "content-type")
        if not all(isinstance(k, str) and isinstance(v, str) and k == k.strip() for k, v in headers):
            return 401
        fields = _unique([(k.lower(), v) for k, v in headers if k.lower() in names])
    except (ValueError, TypeError):
        return 401
    signature = fields.get("x-signature-ed25519")
    stamp = fields.get("x-signature-timestamp")
    if not (isinstance(signature, str) and re.fullmatch(r"[a-fA-F0-9]{128}", signature)
            and isinstance(stamp, str) and re.fullmatch(r"[1-9][0-9]{0,11}", stamp)
            and abs(int(time()) - int(stamp)) <= 60):
        return 401
    media = fields.get("content-type")
    if not isinstance(media, str) or not re.fullmatch(r"application/json(?:; *charset=utf-8)?", media.lower()):
        return 415
    node = shutil.which("node")
    if not node:
        return 503
    frame = bytes.fromhex(public_key + signature) + stamp.encode("ascii") + body
    try:
        result = subprocess.run([node, "-e", _VERIFY], input=frame, env={}, timeout=1,
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True)
    except (OSError, subprocess.SubprocessError):
        return 503
    return 200 if result.stdout == b"ok" else 401


def interaction(method, headers, body, *, public_key=None, application_id=None,
                guild_id=None, channel_id=None):
    """Return (HTTP status, inline JSON object or None) for one raw Discord POST."""
    room = dict(application_id=application_id, guild_id=guild_id, channel_id=channel_id)
    if not (all(map(_id, room.values())) and isinstance(public_key, str)
            and re.fullmatch(r"[a-fA-F0-9]{64}", public_key) and int(public_key, 16)):
        return 503, None
    if method != "POST":
        return 405, None
    if type(body) is not bytes or not body:
        return 400, None
    if len(body) > 65536:
        return 413, None
    status = _authenticate(headers, body, public_key)
    if status != 200:
        return status, None
    try:
        event = json.loads(body.decode("utf-8"), object_pairs_hook=_unique,
                           parse_constant=_reject, parse_float=_reject)
    except (ValueError, RecursionError):
        return 400, None
    if (not isinstance(event, dict) or not _id(event.get("id"))
            or type(event.get("version")) is not int or event["version"] != 1
            or type(event.get("type")) is not int):
        return 400, None
    if event.get("application_id") != application_id:
        return 403, None
    if event["type"] == 1:
        # A platform ping has no command or server destination.
        if (set(event) - {"type", "id", "application_id", "version", "token", "app_permissions",
                          "entitlements", "attachment_size_limit", "authorizing_integration_owners"}
                or event.get("authorizing_integration_owners", {}) != {}):
            return 400, None
        return 200, {"type": 1}

    # Reject conflicting context before discarding Discord's routing metadata.
    data = event.get("data")
    if (event["type"] != 2 or {"message", "content", "user"}.intersection(event)
            or not isinstance(data, dict) or not _id(data.pop("id", None))):
        return 400, None
    if "guild" in event and (not isinstance(event["guild"], dict)
                             or event["guild"].get("id") != guild_id):
        return 403, None
    if "channel" in event:
        channel = event["channel"]
        if (not isinstance(channel, dict) or channel.get("id") != channel_id
                or channel.get("guild_id", guild_id) != guild_id
                or type(channel.get("type")) is not int or channel["type"] != 0):
            return 403, None
    # Only signed fields reach the existing exact-match handler. Missing scope
    # stays missing. Never fill it from configuration or pass user metadata.
    reduced = {k: event.get(k) for k in (*room, "type", "context", "authorizing_integration_owners", "data")}
    answer = reply(reduced, **room)
    return (200, answer) if answer is not None else (403, None)
