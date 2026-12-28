#!/usr/bin/env python3
"""Bridge a single pinned team thread using Slack's official Web API.

The local engine owns the claim and receipt. This adapter neither polls an
entire workspace nor turns service replies into model or command requests.
"""
import argparse
from email.utils import format_datetime, parsedate_to_datetime
import functools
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
from urllib.parse import urlencode


if not globals().get("READY"):
    import runpy
    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

ORIGIN = "slack.com"
LIMIT = 512 * 1024
_PRINTABLE = str.maketrans("", "", "\n\t\u00a0\u1680\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200a\u202f\u205f\u3000")
STAMP = r"[0-9]{10,12}\.[0-9]{6}"
SCOPE = r"[0-9a-f]{64}"
NAME = r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}"

trust = functools.lru_cache(maxsize=1)(trust)


class Hold(Exception):
    """An operator-facing state from a closed vocabulary."""

    def __init__(self, state, **details):
        super().__init__(state)
        self.details = details


def check(ok, why="invalid_receipt"):
    if not ok:
        raise Hold(why)


def _matches(pattern, value):
    return isinstance(value, str) and re.fullmatch(pattern, value)


def decode(body):
    try:
        return decode_object(body, LIMIT, lambda: check(False), empty=True, parse_constant=False)
    except (UnicodeDecodeError, ValueError):
        raise Hold("invalid_receipt")


def _valid_text(text):
    if not isinstance(text, str) or (size := len(text)) > 4096 or not size or text.isspace():
        return False
    # A lone surrogate is never printable, so it only has to survive the length count.
    return ((size <= 4096 // 4 or text.isascii() or len(text.encode("utf8", "surrogatepass")) <= 4096)
            and (text.isprintable() or text.translate(_PRINTABLE).isprintable()))


def service_time(header):
    """One canonical HTTP Date from the fixed HTTPS origin. Never use a body field."""
    if isinstance(header, str) and len(header) == 29:
        try:
            stamp = parsedate_to_datetime(header)
            if format_datetime(stamp, usegmt=True) == header:
                return int(stamp.timestamp())
        except (TypeError, ValueError, OverflowError, OSError):
            pass



_CONNECTION = None


def _drop(connection):
    global _CONNECTION
    if _CONNECTION is connection:
        _CONNECTION = None
    try:
        connection.close()
    except OSError:
        pass


def _retry_details(response):
    retry = response.getheader("Retry-After")
    if _matches(r"[0-9]{1,10}", retry):
        return {"retry_after_seconds": int(retry)}
    retry_stamp = service_time(retry)
    if retry_stamp is not None:
        sent_stamp = service_time(response.getheader("Date"))
        if sent_stamp is not None:
            return {"retry_after_seconds": max(0, retry_stamp - sent_stamp)}
    return {}


def api(token, method, params):
    """The origin and method set are fixed. Redirects are disabled. Reads may retry once."""
    check(method in ("auth.test", "conversations.info", "chat.postMessage",
                     "conversations.history", "conversations.replies"))
    if not (isinstance(token, str) and token and len(token) < 2048
            and token.isascii() and token.isprintable() and " " not in token):
        raise Hold("missing_oauth", variable="SPOOL_SLACK_TOKEN", next="set_token",
                   cause="missing_token" if not isinstance(token, str) or not token else "invalid_token")
    global _CONNECTION
    if method == "chat.postMessage" and _CONNECTION is not None:
        # A post never retries, so do not risk it on a connection that went stale.
        _drop(_CONNECTION)
    reused = _CONNECTION is not None
    if _CONNECTION is None:
        try:
            _CONNECTION = http.client.HTTPSConnection(ORIGIN, 443, timeout=15, context=trust())
        except (http.client.HTTPException, OSError):
            raise Hold("service_unavailable")
    conn = _CONNECTION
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
            raise Hold("rate_limited", **_retry_details(response))
        if response.status != 200:
            raise Hold("service_unavailable", http_status=response.status)
        body = response.read(LIMIT + 1)
        check(not isinstance(response.length, int) or response.length == 0)
        data = decode(body)
        if data.get("ok") is not True:
            code = data.get("error")
            check(isinstance(code, str))
            # Each of these needs a new token, so name the credential as the cause.
            if code in ("token_expired", "account_inactive", "not_authed", "not_allowed_token_type"):
                code = "invalid_auth"
            elif code in ("ratelimited", "rate_limited"):
                # The same state as an HTTP 429.
                raise Hold("rate_limited", **_retry_details(response))
            elif code in ("internal_error", "fatal_error", "request_timeout"):
                # The same state as an HTTP 5xx: Slack failed, it did not refuse.
                code = "service_unavailable"
            if code in ("invalid_auth", "token_revoked", "missing_scope"):
                details = {"variable": "SPOOL_SLACK_TOKEN", "next": "set_token"}
                needed = data.get("needed")
                if (code == "missing_scope"
                        and _matches(r"[a-z][a-z0-9:._-]{0,63}(?:,[a-z][a-z0-9:._-]{0,63}){0,15}", needed)
                        and token not in needed):
                    details["needed_scope"] = needed
                raise Hold(code, **details)
            # Slack hides a private channel from an app that has not joined it.
            if code in ("not_in_channel", "channel_not_found"):
                raise Hold(code, next="join_channel")
            if code == "is_archived":
                raise Hold("channel_not_approved")
            raise Hold(code if code == "service_unavailable" else "service_declined")
        if method == "conversations.info":
            data["_service_time"] = service_time(response.getheader("Date"))
        if getattr(response, "will_close", False) is True:
            _drop(conn)
        return data
    except (http.client.HTTPException, OSError):
        _drop(conn)
        if reused and method != "chat.postMessage":
            return api(token, method, params)
        raise Hold("service_unavailable")
    except Exception:
        _drop(conn)
        raise


def _label(labels, key, value, secret=None):
    # Names are private display hints from the two checks we already make.
    # Keep arbitrary formatting, links and service error text out of reviews.
    if (labels is not None and isinstance(value, str) and 0 < len(value) <= 80
            and value == value.strip() and any(c.isalnum() for c in value)
            and all(c.isalnum() or c in " ._-" for c in value)
            and (not secret or secret not in value)):
        labels[key] = value


def identity(token, workspace, labels=None):
    auth = api(token, "auth.test", {})
    check(auth.get("team_id") == workspace, "different_workspace")
    user = auth.get("user_id")
    check(_matches(r"[UW][A-Z0-9]{7,23}", user), "unknown_sender")
    _label(labels, "workspace_name", auth.get("team"), token)
    _label(labels, "sender_name", auth.get("user"), token)
    return user


def connected(token, workspace, target, labels=None, *, posting=False, who=None):
    user = (who or identity)(token, workspace, labels)
    response = api(token, "conversations.info", {"channel": target})
    info = response.get("channel")
    check(isinstance(info, dict) and info.get("id") == target
          and info.get("is_archived") is False and info.get("is_ext_shared") is False
          and all(info.get(key) in (None, workspace)
                  for key in ("context_team_id", "conversation_host_id"))
          and all(info.get(key) is None or info.get(key) is False
                  for key in ("is_shared", "is_org_shared", "is_pending_ext_shared",
                              "is_im", "is_mpim"))
          and all(info.get(key) in (None, []) for key in ("pending_shared", "pending_connected_team_ids",
                              "connected_team_ids", "connected_limited_team_ids",
                              "shared_team_ids", "internal_team_ids")), "channel_not_approved")
    # Checked last, so we only advise joining when that is all it takes.
    if info.get("is_member") is False:
        raise Hold("channel_not_approved", next="join_channel")
    check(info.get("is_member") is True, "channel_not_approved")
    _label(labels, "channel_name", info.get("name"), token)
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
    check(_matches(r"[UW][A-Z0-9]{7,23}", user), "unknown_sender")
    parts = ["spool-slack-sender-v1", packet["pool_sha256"], packet["workspace"],
             packet["target"], packet.get("thread_root", packet["id"]), user]
    return hashlib.sha256(json.dumps(parts, separators=(",", ":")).encode("utf8")).hexdigest()


def pending_sender(packet, token, labels=None):
    key = packet.get("sender_sha256")
    check(_matches(SCOPE, key), "sender_unbound")
    user = connected(token, packet["workspace"], packet["target"], labels)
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
        if digest is not None:
            check(_matches(SCOPE, digest))
            argv.extend(["--expect", digest])
        if sender_sha256 is not None:
            check(action == "claim" and re.fullmatch(SCOPE, sender_sha256))
            argv.extend(["--sender-sha256", sender_sha256])
        if service_time is not None:
            check(sender_sha256 and type(service_time) is int)
            argv.extend(["--service-time", str(service_time)])
        body = json.dumps(data, ensure_ascii=False).encode("utf-8") if data else b""
        try:
            completed = subprocess.run(argv, input=body, env=self.environment, stdout=subprocess.PIPE,
                                       stderr=subprocess.DEVNULL, timeout=10, check=False)
        except (subprocess.TimeoutExpired, OSError):
            raise Hold("local_hold")
        if completed.returncode == 1 and action == "receive-page":
            item = decode(completed.stdout)
            check(type(item.get("version")) is int and item["version"] == 1
                  and item.get("pool_sha256") == self.scope
                  and item.get("id") == msg and item.get("check_local_receipt") is True
                  and item.get("state") in ("mailbox_full", "page_changed", "reconcile_required"))
            if item["state"] == "reconcile_required":
                pending = item.get("pending_id")
                check(_matches(NAME, pending) and pending != msg)
                raise Hold("reconcile_required", id=pending, next="reconcile")
            if item["state"] == "page_changed":
                # Another read moved the cursor first. Nothing was saved, so a new run is safe.
                raise Hold("page_changed", next="retry")
            raise Hold(item["state"])
        check(completed.returncode == 0, "local_hold")
        item = decode(completed.stdout)
        check(type(item.get("version")) is int and item["version"] == 1
              and item.get("pool_sha256") == self.scope, "pool_changed")
        if action in ("preview", "claim", "thread", "pending"):
            check(item.get("id") == msg and item.get("transport") == "slack"
                  and all(_matches(pattern, item.get(key)) for key, pattern in (
                      ("workspace", r"T[A-Z0-9]{7,23}"), ("target", r"[CG][A-Z0-9]{7,23}"),
                      ("expect", SCOPE))))
        return item


def _scoped_row(packet, row):
    profile = row.get("user_profile", {})
    bot = row.get("bot_profile", {})
    return (row.get("team", packet["workspace"]) == packet["workspace"]
            and all(row.get(key) in (None, packet["workspace"]) for key in ("source_team", "user_team"))
            and isinstance(profile, dict)
            and profile.get("team") in (None, packet["workspace"])
            and isinstance(bot, dict)
            and (bot.get("team_id") == packet["workspace"]
                 or (not bot and row.get("bot_id") is None
                     and row.get("subtype") != "bot_message"))
            and row.get("channel", packet["target"]) == packet["target"])


def proof(packet, row, reply=False, senders=None, escaped=None, parent=None, current=None, ts=None):
    # Only our own post must stay unedited. Another author may edit a reply too.
    check(isinstance(row, dict) and (reply or row.get("edited") is None)
          and (row.get("hidden") is None or row.get("hidden") is False)
          and _scoped_row(packet, row)
          and row.get("type") in (None, "message")
          # A reply also sent to the channel is still a reply in this thread.
          and (row.get("subtype") in (None, "bot_message")
               or reply and row.get("subtype") in ("thread_broadcast", "file_share", "me_message"))
          and (reply or not row.get("files") and not row.get("attachments")))
    message = row.get("text")
    # A shared file or attachment is never imported, but it must not hold the replies after it.
    shared = row.get("files") or row.get("subtype") == "file_share"
    if reply and (shared or row.get("attachments")) and (message in (None, "") or isinstance(message, str) and message.isspace()):
        message = "[file not imported]" if shared else "[attachment not imported]"
    # Slack returns &, < and > as entities. Only our own exact text is restored.
    if not reply and message != packet["text"] and message == (escaped if escaped is not None else html.escape(packet["text"], quote=False)):
        message = packet["text"]
    check(_valid_text(message))
    stamp = row.get("ts") if ts is None else ts
    check(current or _matches(STAMP, stamp))  # `current` was parsed by stamp(), which checks it.
    thread = packet.get("thread")
    if reply:
        thread = packet["external_id"] if thread is None else thread
    else:
        check(message == packet["text"], "changed_body")
    check(thread is None or parent or _matches(STAMP, thread))
    if thread is None:
        check(row.get("thread_ts") in (None, stamp))
    else:
        check(row.get("thread_ts") == thread
              and (current or tuple(map(int, stamp.split(".")))) > (parent or tuple(map(int, thread.split(".")))))
    item = {"transport": "slack", "workspace": packet["workspace"], "target": packet["target"],
            "external_id": stamp, "thread": thread, "text": message}
    user = row.get("user")
    if user is not None:
        check(_matches(r"[UW][A-Z0-9]{7,23}", user))
        senders = {} if senders is None else senders
        if senders.get(user) is None:
            senders[user] = sender_key(packet, user)
        item["sender_sha256"] = senders[user]
    return item


def publish(local, token, msg, digest, sender):
    preview = local.call("preview", msg)
    check(preview["expect"] == digest, "preview_changed")
    text = preview.get("text")
    check(_valid_text(text))
    check(not token or token not in text, "token_in_message")
    text = html.escape(text, quote=False)
    check(len(text) <= 4000, "message_too_long")
    thread = preview.get("thread")
    check(thread is None or _matches(STAMP, thread))
    check(_matches(r"[UW][A-Z0-9]{7,23}", sender), "different_sender")
    user, floor = connected(token, preview["workspace"], preview["target"], posting=True)
    check(user == sender, "different_sender")
    # From here on no error permits a second post. Recovery uses a readback.
    try:
        key = sender_key(preview, user)
        packet = local.call("claim", msg, digest, sender_sha256=key, service_time=floor)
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
        return local.call("deliver", msg, digest, proof(packet, sent, senders={user: key}, escaped=text))
    except Exception as err:
        err.details = {**getattr(err, "details", {}), "next": "reconcile"}
        raise


def reconcile(local, token, msg, digest, stamp, sender):
    check(_matches(STAMP, stamp))
    current = tuple(map(int, stamp.split(".")))
    packet = local.call("pending", msg)
    check(packet["expect"] == digest, "preview_changed")
    check(_valid_text(packet.get("text")))
    root = packet.get("thread")
    parent = None
    if root is not None:
        check(_matches(STAMP, root))
        parent = tuple(map(int, root.split(".")))
        check(current > parent)
    check(_matches(r"[UW][A-Z0-9]{7,23}", sender), "different_sender")
    floor = packet.get("service_time")
    if floor is None:
        floor = packet.get("submitted")
    check(type(floor) is int, "invalid_receipt")
    check(current[0] >= floor, "different_sender_or_time")
    user = pending_sender(packet, token)
    check(user == sender, "different_sender")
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
    return local.call("deliver", msg, digest,
                      proof(packet, rows[0], senders={user: packet.get("sender_sha256")},
                            parent=parent, current=current, ts=stamp))


def stamp(value):
    # These are opaque Slack IDs with exact microseconds. Floats can collapse
    # two distinct reply boundaries, especially for longer timestamps.
    check(_matches(STAMP, value))
    return tuple(map(int, value.split(".")))


def receive(local, token, msg, after=None, replay=False, skip=None, packet=None, who=None, read=None, escape=None):
    requested = stamp(after) if after is not None else None
    packet = packet or (read or local.call)("thread", msg)
    root = packet.get("external_id")
    thread = packet.get("thread")
    if thread is None:
        thread = root
    page_key = packet.get("page_sha256")
    check(_matches(SCOPE, page_key) and "after" in packet)
    replay = replay or after is not None
    if not replay:
        after = packet["after"]
    boundary = stamp(root)
    parent = boundary if thread == root else stamp(thread)
    check(parent <= boundary)
    args = {"ts": thread, "channel": packet["target"], "limit": 15}
    if thread != root:
        args.update(oldest=root, inclusive="false")
    if after is not None:
        previous = boundary
        boundary = requested or stamp(after)
        check(boundary > previous)
        args.update(oldest=after, inclusive="false")
    if skip is not None:
        boundary = stamp(skip)
        args.update(oldest=skip, inclusive="false", limit=200)
    if skip is None:
        connected(token, packet["workspace"], packet["target"], who=who)
    waited = None
    while True:
        try:
            data = api(token, "conversations.replies", args)
            break
        except Hold as err:
            wait = err.details.get("retry_after_seconds")
            if str(err) == "invalid_receipt" and args["limit"] > 15:
                # A long page can outgrow the body limit, so read an ordinary one.
                args["limit"] = 15
            # The position past deleted replies lives only in this run, so wait here to keep it.
            # Once for each page size, so a lasting limit still ends the run.
            elif skip is None or waited == args["limit"] or wait is None or wait > 60:
                raise
            else:
                waited = args["limit"]
                time.sleep(wait)
    rows = data.get("messages")
    # Slack leaves out what is not after `oldest`, and that can be the parent too.
    check(isinstance(rows, list) and len(rows) <= args["limit"] + 1
          and ("oldest" in args or rows and isinstance(rows[0], dict) and rows[0].get("ts") == thread))
    if skip is not None:
        # Keep only the page of 15 that holds the first reply not deleted.
        head = int(bool(rows) and isinstance(rows[0], dict) and rows[0].get("ts") == thread)
        live = next((n for n, row in enumerate(rows[head:])
                     if not isinstance(row, dict) or row.get("subtype") != "tombstone"), len(rows))
        end = head + (live // 15 + 1) * 15
        if len(rows) > end:
            rows, data["has_more"] = rows[:end], True
    receipts = []
    senders = {}
    escaped_token = (escape or html.escape)(token, quote=False)
    for index, row in enumerate(rows):
        check(isinstance(row, dict))
        ts = row.get("ts")
        if ts == thread:
            # Another author may delete the message that started the thread. It is never imported.
            if index == 0 and thread != root and row.get("subtype") == "tombstone" and _scoped_row(packet, row):
                continue
            # Only our own post must stay unedited. Another author may edit theirs.
            check(index == 0 and (thread != root or (row.get("edited") is None
                  and not row.get("files") and not row.get("attachments")))
                  and row.get("type") in (None, "message")
                  and (row.get("subtype") in (None, "bot_message")
                       # Another author may start a thread with any kind of message. It is never imported.
                       or thread != root)
                  and (row.get("hidden") is None or row.get("hidden") is False)
                  and row.get("thread_ts") in (None, thread)
                  and _scoped_row(packet, row))
            continue
        current = stamp(ts)
        # A saved cursor from the far future would hide every later reply.
        numerator, denominator = time.time().as_integer_ratio()
        check(boundary < current and
              ((current[0] - 86400) * 1000000 + current[1]) * denominator < numerator * 1000000)
        boundary = current
        if row.get("subtype") == "tombstone":
            check(row.get("thread_ts") == thread and _scoped_row(packet, row))
            continue
        item = proof(packet, row, True, senders, parent=parent, current=current, ts=ts)
        # Anyone can paste our token into the thread. Other jobs read local mail.
        item["text"] = item["text"].replace(escaped_token, "[redacted]")
        if escaped_token != token:
            item["text"] = item["text"].replace(token, "[redacted]")
        check(token not in item["text"] and escaped_token not in item["text"])
        # proof() already checked the text, so only a redacted one needs another scan.
        check(item["text"] == row.get("text") or _valid_text(item["text"]), "message_too_long")
        receipts.append(item)
    metadata = data.get("response_metadata", {})
    check(isinstance(metadata, dict) and isinstance(metadata.get("next_cursor", ""), str)
          and isinstance(data.get("has_more", False), bool))
    more = bool(data.get("has_more") or metadata.get("next_cursor")
                or (len(rows) >= args["limit"] and "has_more" not in data and "next_cursor" not in metadata))
    # A page of only deleted replies has nothing to save as a cursor, so read past it now.
    if more and not receipts and rows and rows[-1].get("subtype") == "tombstone" and rows[-1].get("ts") != thread:
        return receive(local, token, msg, after if replay else None, replay, rows[-1]["ts"], packet, escape=escape)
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
    return {"state": "checked", "matched": len(receipts), "more": more,
            "imported": imported, "replay": replay,
            "after": receipts[-1]["external_id"] if receipts else after}


def drain(local, token, msg, after=None, replay=False):
    """Read up to ten pages in one run. Each page keeps its own checks and commit."""
    # One token has one identity, so ask once in this run. Each page still checks its channel.
    who = functools.lru_cache(maxsize=1)(identity)
    escape = functools.lru_cache(maxsize=1)(html.escape)
    # A replay never moves the saved cursor, so its thread is read once too.
    read = (functools.lru_cache(maxsize=1)(lambda action, msg: local.call(action, msg))
            if replay or after is not None else None)
    total = receive(local, token, msg, after, replay, who=who, read=read, escape=escape)
    for _ in range(9):
        if not total["more"]:
            break
        try:
            page = receive(local, token, msg, total["after"] if total["replay"] else None,
                           total["replay"], who=who, read=read, escape=escape)
        except Hold:
            # Earlier pages are saved, so report them. The next run names a hold that lasts.
            break
        for key in ("matched", "imported"):
            page[key] += total[key]
        total = page
    return total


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
            labels = {} if args.labels else None
            user = (pending_sender(packet, token, labels) if args.pending else
                    connected(token, packet["workspace"], packet["target"], labels))
            result = {"state": "connected", "sender": user, **(labels or {})}
        elif args.action == "post":
            result = publish(local, token, args.id, args.expect, args.sender)
        elif args.action == "reconcile":
            result = reconcile(local, token, args.id, args.expect, args.timestamp, args.sender)
        else:
            result = drain(local, token, args.id, args.after, args.replay)
        print(json.dumps(result))
        return 0
    except Exception as err:
        state = str(err) if isinstance(err, Hold) else "unavailable"
        details = getattr(err, "details", {})
    output = {"state": state}
    if state == "reconcile_required":
        output["id"] = details["id"]
    print(json.dumps({**output, "check_local_receipt": True, **details}))
    return 2


if __name__ == "__main__":
    sys.exit(main())
