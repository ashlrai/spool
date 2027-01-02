#!/usr/bin/env python3
"""Bridge a single pinned team thread using Slack's official Web API.

The local engine owns the claim and receipt. This adapter neither polls an
entire workspace nor turns service replies into model or command requests.
"""
import argparse
from email.utils import format_datetime, parsedate_to_datetime
import hashlib
import html
import http.client
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
import unicodedata
from urllib.parse import urlencode


if not globals().get("READY"):
    import runpy
    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

ORIGIN = "slack.com"
LIMIT = 512 * 1024
STAMP = r"[0-9]{10,12}\.[0-9]{6}"
SCOPE = r"[0-9a-f]{64}"
FILE = "(A file came with this. It is only in Slack.)"
EMPTY = "(This has no text that can be shown here. It is only in Slack.)"
REST = "\n(The rest is only in Slack.)"
LONGEST = 4096
NAME = r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}"
# x after a Latin, Greek or Cyrillic letter is inside a word. Some other scripts use no spaces.
# A URL escape such as %3D, or a written \n, \r or \t, ends a word too.
SLACK_TOKEN = r"(?:(?<![A-Za-z0-9\u00c0-\u052f\u1e00-\u1fff])|(?<=%[0-9A-Fa-f]{2})|(?<=\\[nrt]))x(?:ox[a-z](?:\.xox[a-z])?|app)-[A-Za-z0-9][A-Za-z0-9._-]{9,}"
SLACK_WEBHOOK = r"(?i:https://hooks\.slack\.com)(?::443)?/services/[A-Z0-9]{7,23}/[A-Z0-9]{7,23}/[A-Za-z0-9_-]{20,}"
SLACK_SECRET = "(?:" + SLACK_TOKEN + "|" + SLACK_WEBHOOK + ")"
# What Slack says when it did not take a message. The first have a state of their own.
STATES = ("not_in_channel", "channel_not_found", "missing_scope", "invalid_auth", "token_revoked")
REFUSALS = ("access_denied", "cannot_reply_to_message", "ekm_access_denied", "is_archived",
            "message_limit_exceeded", "msg_too_long", "no_permission", "no_text",
            "not_allowed_token_type", "org_login_required", "restricted_action", "team_access_not_granted")


class Hold(Exception):
    """An operator-facing state from a closed vocabulary."""

    def __init__(self, state, **details):
        super().__init__(state)
        self.details = details


class Refused(Hold):
    """Slack said no, so nothing of it stands there."""


def check(ok, why="invalid_receipt"):
    if not ok:
        raise Hold(why)


def decode(body):
    try:
        return decode_object(body, LIMIT, lambda: check(False), empty=True, parse_constant=False)
    except (UnicodeDecodeError, ValueError):
        raise Hold("invalid_receipt")


def service_time(header):
    """One canonical HTTP Date from the fixed HTTPS origin. Never use a body field."""
    if isinstance(header, str) and len(header) == 29:
        try:
            stamp = parsedate_to_datetime(header)
            if format_datetime(stamp, usegmt=True) == header:
                return int(stamp.timestamp())
        except (ValueError, OverflowError, OSError):
            pass
    return None



_CONNECTION = None


def _connection():
    global _CONNECTION
    if _CONNECTION is None:
        _CONNECTION = http.client.HTTPSConnection(ORIGIN, 443, timeout=15, context=trust())
    return _CONNECTION


def _drop(connection):
    global _CONNECTION
    if _CONNECTION is connection:
        _CONNECTION = None
    connection.close()


def _retry_details(response):
    retry = response.getheader("Retry-After")
    if isinstance(retry, str) and re.fullmatch(r"[0-9]{1,10}", retry):
        return {"retry_after_seconds": int(retry)}
    return {}


def api(token, method, params):
    """The origin and method set are fixed. Redirects and retries are disabled."""
    check(method in ("auth.test", "conversations.info", "chat.postMessage",
                     "conversations.history", "conversations.replies"))
    check(isinstance(token, str) and token and token.isascii() and token.isprintable()
          and not any(c.isspace() for c in token) and len(token) < 2048, "missing_oauth")
    conn = _connection()
    try:
        headers = {"Authorization": "Bearer " + token, "Accept": "application/json"}
        path = "/api/" + method
        if method in {"chat.postMessage", "auth.test"}:
            headers["Content-Type"] = "application/json; charset=utf-8"
            conn.request("POST", path, json.dumps(params).encode("utf8"), headers)
        else:
            conn.request("GET", path + "?" + urlencode(params), headers=headers)
        response = conn.getresponse()
        if response.status == 429:
            raise Refused("rate_limited", **_retry_details(response))
        check(response.status == 200, "service_unavailable")
        body = response.read(LIMIT + 1)
        # read(n) does not raise when the connection closes before Content-Length is met.
        left = getattr(response, "length", None)
        check(len(body) > LIMIT or type(left) is not int or left == 0, "service_unavailable")
        data = decode(body)
        if data.get("ok") is not True:
            code = data.get("error")
            # Each of these needs a new token, so name the credential as the cause.
            if code in ("token_expired", "account_inactive", "not_authed"):
                code = "invalid_auth"
            elif code in ("ratelimited", "rate_limited"):
                # The same state as an HTTP 429.
                raise Refused("rate_limited", **_retry_details(response))
            details = {}
            if code == "missing_scope":
                details["next"] = "grant_scope"
                needed = data.get("needed")
                if (isinstance(needed, str)
                        and re.fullmatch(r"[a-z][a-z0-9_.:-]{0,63}", needed)):
                    details["needed_scope"] = needed
            elif code == "not_in_channel":
                details["next"] = "invite_sender"
            if code in STATES:
                raise Refused(code, **details)
            if isinstance(code, str) and code.startswith(REFUSALS):
                raise Refused("service_declined")
            # The same state as an HTTP 5xx: Slack failed, it did not refuse.
            failed = code in ("internal_error", "fatal_error", "request_timeout", "service_unavailable")
            raise Hold("service_unavailable" if failed else "service_declined")
        if method == "conversations.info":
            data["_service_time"] = service_time(response.getheader("Date"))
        if method == "auth.test":
            data["_scopes"] = response.getheader("X-OAuth-Scopes")
        if getattr(response, "will_close", False) is True:
            _drop(conn)
        return data
    except (http.client.HTTPException, OSError):
        _drop(conn)
        raise Hold("service_unavailable")
    except Exception:
        _drop(conn)
        raise


def _label(labels, key, value):
    # Names are private display hints from the two checks we already make.
    # Keep arbitrary formatting, links and service error text out of reviews.
    if (labels is not None and isinstance(value, str) and 0 < len(value) <= 80
            and value == value.strip() and any(c.isalnum() for c in value)
            and all(c.isalnum() or c in " ._-" for c in value)
            and not re.search(SLACK_TOKEN, value)):
        labels[key] = value


def identity(token, workspace, labels=None, writing=False):
    auth = api(token, "auth.test", {})
    check(auth.get("team_id") == workspace, "different_workspace")
    scopes = auth.get("_scopes")
    if writing and isinstance(scopes, str) and scopes.strip():
        # The last three are of older tokens, and one of them holds all.
        check(any(scope.strip().startswith("chat:write") or scope.strip() in ("bot", "client", "post")
                  for scope in scopes.split(",")), "missing_scope")
    user = auth.get("user_id")
    check(isinstance(user, str) and re.fullmatch(r"[UW][A-Z0-9]{7,23}", user), "unknown_sender")
    _label(labels, "workspace_name", auth.get("team"))
    _label(labels, "sender_name", auth.get("user"))
    return user


def connected(token, workspace, target, labels=None, *, writing=False, posting=False, expected=None):
    user = identity(token, workspace, labels, writing or posting)
    if expected is not None:
        check(user == expected, "different_sender")
    response = api(token, "conversations.info", {"channel": target})
    info = response.get("channel")
    if not isinstance(info, dict) or info.get("id") != target:
        raise Hold("channel_not_approved", cause="channel_mismatch", next="rebind_channel")
    # A direct message has no is_member and nobody to invite, so name it first.
    if any(info.get(key) is not None and info.get(key) is not False for key in ("is_im", "is_mpim")):
        raise Hold("channel_not_approved", cause="direct_message", next="rebind_channel")
    # An archived channel cannot be invited to, so name it before is_member.
    if info.get("is_archived") is not False:
        raise Hold("channel_not_approved", cause="channel_archived", next="rebind_channel")
    # A shared channel must be rebound, not joined, so name it before is_member.
    if (info.get("is_ext_shared") is not False
            or any(info.get(key) is not None and info.get(key) is not False
                   for key in ("is_shared", "is_org_shared", "is_pending_ext_shared"))
            or any(info.get(key) is not None and info.get(key) != []
                   for key in ("pending_shared", "pending_connected_team_ids",
                               "connected_team_ids", "connected_limited_team_ids",
                               "shared_team_ids"))):
        raise Hold("channel_not_approved", cause="shared_channel", next="rebind_channel")
    if info.get("is_member") is not True:
        raise Hold("channel_not_approved", cause="not_in_channel", next="invite_sender")
    _label(labels, "channel_name", info.get("name"))
    if posting:
        # Bind the sender and a recent lower bound from Slack's clock in
        # one local transaction. A missing Date never blocks read-only sync.
        stamp = response.get("_service_time")
        if type(stamp) is not int:
            raise Hold("clock_mismatch", cause="missing_service_time", next="retry")
        skew = stamp - int(time.time())
        if abs(skew) > 5:
            raise Hold("clock_mismatch", service_time_skew_seconds=skew, next="sync_clock")
        return user, stamp
    return user


def sender_key(packet, user):
    # Scope author comparisons to a single local thread. No Slack member ID
    # needs to travel with a receipt, inbox entry or page transaction.
    check(isinstance(user, str) and re.fullmatch(r"[UW][A-Z0-9]{7,23}", user), "unknown_sender")
    parts = ["spool-slack-sender-v1", packet["pool_sha256"], packet["workspace"],
             packet["target"], packet.get("thread_root", packet["id"]), user]
    return hashlib.sha256(json.dumps(parts, separators=(",", ":")).encode("utf8")).hexdigest()


def pending_sender(packet, token, labels=None, expected=None):
    key = packet.get("sender_sha256")
    check(isinstance(key, str) and re.fullmatch(SCOPE, key), "sender_unbound")
    if expected is not None:
        check(sender_key(packet, expected) == key, "different_sender")
    user = connected(token, packet["workspace"], packet["target"], labels, expected=expected)
    if expected is None:
        check(sender_key(packet, user) == key, "different_sender")
    return user


class Local:
    def __init__(self, args):
        self.scope = args.expect_pool
        check(re.fullmatch(SCOPE, self.scope), "pool_changed")
        for path in (args.pool, args.spool):
            try:
                ok = path.is_absolute() and path.is_file() and not path.is_symlink()
            except OSError:
                ok = False
            check(ok, "invalid_paths")
        self.argv = [str(args.spool), "--pool", str(args.pool), "bus", "--expect-pool", self.scope]
        self.environment = {name: os.environ[name] for name in ("SystemRoot", "TMP", "TEMP", "TMPDIR")
                            if name in os.environ}

    def call(self, action, msg, digest=None, data=None, *, sender_sha256=None, service_time=None):
        check(re.fullmatch(NAME, msg))
        argv = [*self.argv, action, "--id", msg]
        if digest:
            check(re.fullmatch(SCOPE, digest))
            argv.extend(["--expect", digest])
        if sender_sha256 is not None:
            check(action == "claim" and re.fullmatch(SCOPE, sender_sha256))
            argv.extend(["--sender-sha256", sender_sha256])
        if service_time is not None:
            check(sender_sha256 and type(service_time) is int)
            argv.extend(["--service-time", str(service_time)])
        body = json.dumps(data).encode("utf-8") if data else b""
        try:
            completed = subprocess.run(argv, input=body, env=self.environment, stdout=subprocess.PIPE,
                                       stderr=subprocess.DEVNULL, timeout=10, check=False)
        except (subprocess.TimeoutExpired, OSError):
            raise Hold("local_hold")
        if completed.returncode == 1 and action == "receive-page":
            item = decode(completed.stdout)
            check(item.get("version") == 1 and item.get("pool_sha256") == self.scope
                  and item.get("id") == msg and item.get("check_local_receipt") is True
                  and item.get("state") in ("mailbox_full", "page_changed", "reconcile_required"))
            if item["state"] == "reconcile_required":
                pending = item.get("pending_id")
                check(isinstance(pending, str) and re.fullmatch(NAME, pending) and pending != msg)
                raise Hold("reconcile_required", id=pending)
            raise Hold(item["state"])
        check(completed.returncode == 0, "local_hold")
        item = decode(completed.stdout)
        check(item.get("version") == 1 and item.get("pool_sha256") == self.scope, "pool_changed")
        if action in ("preview", "claim", "thread", "pending"):
            check(item.get("id") == msg and item.get("transport") == "slack"
                  and all(isinstance(item.get(key), str) and re.fullmatch(pattern, item[key])
                          for key, pattern in (("workspace", r"T[A-Z0-9]{7,23}"),
                                               ("target", r"[CDG][A-Z0-9]{7,23}"),
                                               ("expect", SCOPE))))
        return item


def shown(text, file):
    """An answer as local mail can hold it. It stands in Slack as it was, and one that cannot
    be taken would hold up everything after it."""
    # Slack writes only these three as entities, and the ampersand last.
    if "&" in text:
        text = text.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
    text = legible(text)
    # Redact before the byte limit can split a token.
    if ("xox" in text or "xapp-" in text
            or ("/services/" in text and "hooks.slack.com" in text.casefold())):
        text = re.sub(SLACK_SECRET, "[redacted]", text)
    if not text.strip():
        if not file:
            return EMPTY
        text = ""
    suffix = (("\n" if text else "") + FILE) if file else ""
    extra = len(suffix)
    if len(text) + extra <= LONGEST and text.isascii():
        return text + suffix
    part = text[:LONGEST]
    try:
        raw = part.encode("utf8")
        exact = True
    except UnicodeEncodeError:
        raw = part.encode("utf8", "replace")
        exact = False
    if len(text) <= LONGEST and len(raw) + extra <= LONGEST:
        return (text if exact else raw.decode("utf8")) + suffix
    end = LONGEST - len(REST) - extra
    return raw[:end].decode("utf8", "ignore") + suffix + REST


def mailable(text):
    # What local mail can hold: shown signs, tabs or newlines, and within the byte limit.
    return (isinstance(text, str) and len(text) <= LONGEST
            and text.strip() != ""
            and (text.isprintable() or all(c.isprintable() or c in "\n\t" for c in text))
            and (len(text) <= LONGEST // 4 or text.isascii()
                 or len(text.encode("utf8")) <= LONGEST))


def words(text):
    """What of a text is no emoji. Slack gives one back as its name, such as :tada:."""
    text = re.sub(r":[a-z0-9_+'-]+:|[0-9#*]\ufe0f?\u20e3", "", text)
    return "".join(sign for sign in text if sign.isascii() or sign.isspace()
                   or sign.isalnum() and sign != "\u2139")


def proof(packet, row, reply=False, senders=None):
    # Only our own post must stay unedited. Another author may edit a reply too.
    check(isinstance(row, dict) and (reply or not row.get("edited"))
          and row.get("team", packet["workspace"]) == packet["workspace"]
          and row.get("channel", packet["target"]) == packet["target"]
          and row.get("type") in (None, "message")
          # A reply also sent to the channel is still a reply in this thread.
          # and one of an app or of Slack itself, about a message that is gone, is none less.
          and (row.get("subtype") in (None, "bot_message")
               or reply and isinstance(row.get("subtype"), str))
          # Slack adds a preview to any reply with a link. Its words are not the
          # sender's, so they stay out, but they must not hold up the thread.
          and (reply or not row.get("files") and not row.get("attachments")))
    message = row.get("text")
    if reply:
        # An app can post blocks alone, without any text.
        message = "" if message is None else message
        check(isinstance(message, str))
        message = shown(message, bool(row.get("files")))
    # Slack returns &, < and > as entities. Only our own text is restored.
    elif (isinstance(message, str) and message != packet["text"]
          and words(message) == words(html.escape(packet["text"], quote=False))):
        message = packet["text"]
    check(mailable(message))
    stamp = row.get("ts")
    check(isinstance(stamp, str) and re.fullmatch(STAMP, stamp))
    thread = packet.get("thread")
    if reply:
        thread = packet["external_id"] if thread is None else thread
    else:
        check(message == packet["text"], "changed_body")
        check(thread is None or isinstance(thread, str) and re.fullmatch(STAMP, thread))
    if thread is None:
        check(row.get("thread_ts") in (None, stamp))
    else:
        check(row.get("thread_ts") == thread and stamp != thread)
    item = {"transport": "slack", "workspace": packet["workspace"], "target": packet["target"],
            "external_id": stamp, "thread": thread, "text": message}
    if row.get("user") is not None:
        user = row["user"]
        key = senders.get(user) if senders is not None and isinstance(user, str) else None
        if key is None:
            key = sender_key(packet, user)
            if senders is not None:
                senders[user] = key
        item["sender_sha256"] = key
    return item


def outgoing(packet):
    """The text as Slack gets it. A person hears here what keeps it from going out."""
    text = packet.get("text")
    check(isinstance(text, str) and text.strip())
    for sign in text:
        if not sign.isprintable() and sign not in "\n\t":
            name = f"U+{ord(sign):04X} {unicodedata.name(sign, '')}"
            raise Hold("hidden_sign", sign=name.strip())
    check(len(text.encode("utf8")) <= LONGEST)
    text = html.escape(text, quote=False)
    check(len(text) <= 4000, "message_too_long")
    return text


def publish(local, token, msg, digest, sender):
    preview = local.call("preview", msg)
    check(preview["expect"] == digest, "preview_changed")
    text = outgoing(preview)
    thread = preview.get("thread")
    check(thread is None or isinstance(thread, str) and re.fullmatch(STAMP, thread))
    check(isinstance(sender, str) and re.fullmatch(r"[UW][A-Z0-9]{7,23}", sender), "different_sender")
    user, floor = connected(token, preview["workspace"], preview["target"], posting=True, expected=sender)
    key = sender_key(preview, user)
    # From here on only a clear no permits a second post. Recovery uses a readback.
    packet = local.call("claim", msg, digest, sender_sha256=key, service_time=floor)
    try:
        check(packet == preview, "preview_changed")
        body = {
            "channel": packet["target"], "text": text, "mrkdwn": False,
            "parse": "none", "unfurl_links": False, "unfurl_media": False,
        }
        if thread is not None:
            body.update(thread_ts=thread, reply_broadcast=False)
        response = api(token, "chat.postMessage", body)
        sent = response.get("message")
        check(response.get("channel") == packet["target"] and isinstance(sent, dict)
              and sent.get("ts") == response.get("ts") and sent.get("user") == user)
        # Slack took it. How the text looks there now proves nothing more.
        return local.call("deliver", msg, digest, proof(packet, dict(sent, text=packet["text"]),
                                                          senders={user: key}))
    except Hold as err:
        if not isinstance(err, Refused) or not unclaimed(local, msg, digest):
            err.details.setdefault("next", "reconcile")
        raise


def unclaimed(local, msg, digest):
    try:
        return local.call("unclaim", msg, digest).get("state") == "awaiting_review"
    except Hold:
        return False


def reconcile(local, token, msg, digest, stamp, sender):
    check(isinstance(stamp, str) and re.fullmatch(STAMP, stamp))
    packet = local.call("pending", msg)
    check(packet["expect"] == digest, "preview_changed")
    root = packet.get("thread")
    if root is not None:
        check(isinstance(root, str) and re.fullmatch(STAMP, root) and stamp != root)
    check(isinstance(sender, str) and re.fullmatch(r"[UW][A-Z0-9]{7,23}", sender), "different_sender")
    floor = packet.get("service_time")
    if floor is None:
        floor = packet.get("submitted")
    check(type(floor) is int and int(stamp.split(".")[0]) >= floor, "different_sender_or_time")
    check(mailable(packet.get("text")))
    user = pending_sender(packet, token, expected=sender)
    fields = {"channel": packet["target"], "latest": stamp,
              "oldest": stamp, "inclusive": "true", "limit": 1}
    if root is not None:
        # Thread replies normally do not appear on a channel's timeline.
        fields.update(ts=root, limit=2)
    method = "conversations.history" if root is None else "conversations.replies"
    rows = api(token, method, fields).get("messages")
    check(isinstance(rows, list) and len(rows) <= fields["limit"]
          and all(isinstance(row, dict) for row in rows))
    rows = [row for row in rows if row.get("ts") != root]
    check(len(rows) == 1 and rows[0].get("ts") == stamp and rows[0].get("user") == user)
    senders = {user: packet.get("sender_sha256")}
    return local.call("deliver", msg, digest, proof(packet, rows[0], senders=senders))


def stamp(value):
    # These are opaque Slack IDs with exact microseconds. Floats can collapse
    # two distinct reply boundaries, especially for longer timestamps.
    check(isinstance(value, str) and re.fullmatch(STAMP, value))
    seconds, micros = value.split(".")
    return int(seconds), int(micros)


def receive(local, token, msg, after=None, replay=False):
    packet = local.call("thread", msg)
    root = packet.get("external_id")
    thread = packet.get("thread")
    if thread is None:
        thread = root
    page_key = packet.get("page_sha256")
    check(isinstance(page_key, str) and re.fullmatch(SCOPE, page_key) and "after" in packet)
    replay = replay or after is not None
    if not replay:
        after = packet["after"]
    boundary = stamp(root)
    args = {"ts": thread, "channel": packet["target"], "limit": 15}
    if thread != root:
        check(stamp(thread) <= boundary)
        args.update(oldest=root, inclusive="false")
    if after is not None:
        current = stamp(after)
        check(current > boundary)
        boundary = current
        args.update(oldest=after, inclusive="false")
    connected(token, packet["workspace"], packet["target"])
    data = api(token, "conversations.replies", args)
    rows = data.get("messages")
    # Slack leaves out what is not after `oldest`, and that can be the parent too.
    check(isinstance(rows, list) and len(rows) <= 16
          and ("oldest" in args or rows and isinstance(rows[0], dict) and rows[0].get("ts") == thread))
    receipts = []
    senders = {}
    for index, row in enumerate(rows):
        if isinstance(row, dict) and row.get("ts") == thread:
            # Only our own post must stay unedited. Another author may edit theirs.
            check(index == 0 and not (thread == root and row.get("edited"))
                  and row.get("thread_ts") in (None, thread)
                  and row.get("team", packet["workspace"]) == packet["workspace"]
                  and row.get("channel", packet["target"]) == packet["target"])
            continue
        item = proof(packet, row, True, senders)
        current = stamp(item["external_id"])
        check(current > boundary)
        boundary = current
        receipts.append(item)
    metadata = data.get("response_metadata", {})
    check(isinstance(metadata, dict) and isinstance(metadata.get("next_cursor", ""), str)
          and isinstance(data.get("has_more", False), bool))
    # The parent can count toward the page limit without being a receipt.
    more = bool(data.get("has_more") or metadata.get("next_cursor")
                or (len(rows) >= args["limit"] and "has_more" not in data
                    and "next_cursor" not in metadata))
    # Never advertise a next page that would just request this page again.
    check(len(receipts) <= 15 and (not more or receipts))
    # One engine transaction also checks the previous private cursor. A lost
    # result or competing read cannot partially commit or rewind that cursor.
    result = local.call("receive-page", msg, packet["expect"], {
        "version": 1, "page_sha256": page_key, "replay": replay,
        "after": after, "more": more, "rows": receipts,
    })
    imported = result.get("imported")
    check(result.get("state") == "recorded" and result.get("id") == msg
          and type(imported) is int and 0 <= imported <= len(receipts))
    # Said only when somebody corrected an answer that was read before.
    anew = {key: result[key] for key in ("corrected", "too_late") if result.get(key)}
    return {"state": "checked", "matched": len(receipts), "more": more,
            "imported": imported, "replay": replay,
            "after": receipts[-1]["external_id"] if receipts else after, **anew}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--spool", required=True, type=Path)
    p.add_argument("--pool", required=True, type=Path)
    p.add_argument("--expect-pool", required=True)
    p.add_argument("--id", required=True)
    actions = p.add_subparsers(dest="action", required=True)
    inspect = actions.add_parser("check")
    inspect.add_argument("--pending", action="store_true")
    inspect.add_argument("--labels", action="store_true")
    for action in ("post", "reconcile"):
        cmd = actions.add_parser(action)
        cmd.add_argument("--expect", required=True)
        cmd.add_argument("--sender", required=True)
        if action == "reconcile":
            cmd.add_argument("--timestamp", required=True)
    page = actions.add_parser("replies").add_mutually_exclusive_group()
    page.add_argument("--after")
    page.add_argument("--replay", action="store_true")
    args = p.parse_args()
    try:
        local = Local(args)
        token = os.getenv("SPOOL_SLACK_TOKEN")
        if args.action == "check":
            packet = local.call("pending" if args.pending else "preview", args.id)
            if not args.pending:
                outgoing(packet)
            labels = {} if args.labels else None
            user = (pending_sender(packet, token, labels) if args.pending else
                    connected(token, packet["workspace"], packet["target"], labels, writing=True))
            result = {"state": "connected", "sender": user, **(labels or {})}
        elif args.action == "post":
            result = publish(local, token, args.id, args.expect, args.sender)
        elif args.action == "reconcile":
            result = reconcile(local, token, args.id, args.expect, args.timestamp, args.sender)
        else:
            result = receive(local, token, args.id, args.after, args.replay)
        print(json.dumps(result))
        return 0
    except Hold as err:
        state = str(err)
        details = err.details
    except Exception:
        state = "unavailable"
        details = {}
    output = {"state": state}
    if state == "reconcile_required":
        output["id"] = details["id"]
    print(json.dumps({**output, "check_local_receipt": True, **details}))
    return 2


if __name__ == "__main__":
    sys.exit(main())
