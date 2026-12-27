#!/usr/bin/env python3
"""Carry private messages between one chat service and the local engine.

The engine decides who may speak and what a message does. This only moves
text. It reads one JSON setup line on stdin, then one JSON line for each
reply or stored cursor. It writes one JSON line for each message or change
of state. A secret arrives on stdin alone, and no service error text is
ever passed on.
"""
from decimal import Decimal, ROUND_DOWN
import email
import email.policy
from email.message import EmailMessage
from email.utils import getaddresses, make_msgid, parsedate_to_datetime
from functools import lru_cache
from html.parser import HTMLParser
import http.client
import imaplib
import json
import os
import queue
import re
import select
import smtplib
import sys

import threading
import time
from urllib.parse import quote, urlencode


if not globals().get("READY"):
    import runpy
    from pathlib import Path

    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

trust = lru_cache(maxsize=1)(trust)

LIMIT = 4 * 1024 * 1024
TEXT = 8192
AGENT = "DiscordBot (https://github.com/ashlrai/spool, 1)"
# The service answered in a shape this does not know.
# Mail would otherwise carry this computer's name, after a slow search for it.
HERE = "[127.0.0.1]"
STRANGE = (KeyError, TypeError, ValueError, AttributeError, IndexError)


class Trouble(Exception):
    """A state from a closed vocabulary. `wait` is how long to hold off."""

    def __init__(self, state, wait=15):
        super().__init__(state)
        self.wait = wait
        self.rest = None
        self.unsent = False


def say(**row):
    line = json.dumps(row)
    with _OUT:
        sys.stdout.write(line + "\n")
        sys.stdout.flush()



_OUT = threading.Lock()
_POOL = threading.local()


def call(host, method, path, headers, body=None, timeout=20):
    """One request to a fixed HTTPS host. Redirects are never followed."""
    factory = http.client.HTTPSConnection
    pool = getattr(_POOL, "conns", None)
    if pool is None:
        pool = _POOL.conns = {}
    payload = None
    if body is not None:
        payload = json.dumps(body).encode()
        headers = dict(headers, **{"Content-Type": "application/json; charset=utf-8"})
    for _ in range(2):
        entry = pool.get(host)
        if entry is not None and entry[0] is factory:
            conn, reused = entry[1], True
            conn.timeout = timeout
            sock = getattr(conn, "sock", None)
            if sock is not None:
                try:
                    sock.settimeout(timeout)
                    # A link the server shut while idle reads as ready and empty.
                    # A reply sent on it would be lost, so open a new one.
                    dead = bool(select.select([sock], [], [], 0)[0])
                except (OSError, ValueError):
                    dead = True
                if dead:
                    pool.pop(host, None)
                    conn.close()
                    continue
        else:
            try:
                conn, reused = factory(host, 443, timeout=timeout, context=trust()), False
            except (OSError, http.client.HTTPException):
                e = Trouble("offline")
                e.unsent = True
                raise e from None
        sent = False
        try:
            # Connect on its own, so a failure here is known to have sent nothing.
            if not reused:
                conn.connect()
            sent = True
            conn.request(method, path, payload, headers)
            response = conn.getresponse()
            raw = response.read(LIMIT + 1)
            status, retry = response.status, response.getheader("Retry-After")
            keep = not getattr(response, "will_close", False) and len(raw) <= LIMIT and status < 500
        except (OSError, http.client.HTTPException):
            pool.pop(host, None)
            conn.close()
            if reused and method == "GET":
                continue
            e = Trouble("offline")
            e.unsent = not sent
            raise e from None
        if keep:
            pool[host] = (factory, conn)
        else:
            pool.pop(host, None)
            conn.close()
        break
    if status == 429:
        if retry is None:
            # Telegram says how long in the body.
            try:
                body = json.loads(raw)
                retry = body.get("retry_after")
                if retry is None:
                    retry = (body.get("parameters") or {}).get("retry_after")
            except STRANGE + (RecursionError,):
                pass
        try:
            seconds = float(30 if retry is None else retry)
            if seconds != seconds or abs(seconds) == float("inf"):
                raise ValueError("non-finite")
            wait = min(300, max(1, seconds))
        except (TypeError, ValueError, OverflowError):
            try:
                when = parsedate_to_datetime(str(retry)).timestamp() - time.time()
                wait = min(300, max(1, when))
            except (TypeError, ValueError, OverflowError, OSError):
                wait = 30
        raise Trouble("slow_down", wait)
    if status >= 500 or len(raw) > LIMIT:
        raise Trouble("offline")
    try:
        data = json.loads(raw) if raw else {}
    except (ValueError, RecursionError):
        raise Trouble("offline") from None
    return status, data


def piece_spans(text, size, width=None):
    start, end = 0, len(text)
    while start < end:
        limit = start + size
        if width is not None:
            used, limit = 0, start
            while limit < end:
                step = width(text[limit])
                if used + step > size and limit > start:
                    break
                used += step
                limit += 1
        if limit >= end:
            break
        cut = max(text.rfind("\n", start + (limit - start) // 2, limit),
                  text.rfind(" ", start + (limit - start) // 2, limit))
        cut = cut if cut > start else limit
        keep = cut
        while keep > start and text[keep - 1].isspace():
            keep -= 1
        yield text[start:keep], start
        start = cut
        while start < end and text[start].isspace():
            start += 1
    if end > start:
        yield text[start:end], start


def pieces(text, size):
    """Split a long reply where a reader would."""
    for part, _start in piece_spans(text.strip(), size):
        yield part


def post_pieces(text, size, post, width=None):
    """Post each piece. A failure carries the text that was not sent yet."""
    rest = text.strip()
    if not rest:
        raise ValueError("empty reply")
    for part, start in piece_spans(rest, size, width):
        try:
            post(part)
        except Trouble as e:
            e.rest = rest[start:]
            raise


def messages_or_cursor(found, cursor, moved):
    if found:
        found[-1]["cursor"] = cursor
    elif moved:
        return [dict(event="cursor", cursor=cursor)]
    return found


def field(setup, key, pattern, state, clean=None):
    value = setup.get(key)
    if not isinstance(value, str):
        raise Trouble(state)
    if clean:
        value = clean(value)
    if not re.fullmatch(pattern, value):
        raise Trouble(state)
    return value


class Telegram:
    host, pause = "api.telegram.org", 0

    def __init__(self, setup):
        self.token = field(setup, "secret", r"[0-9]{5,20}:[A-Za-z0-9_-]{20,100}", "bad_secret")
        # `after` is the offset Telegram has been allowed to forget.
        # `pending` has been handed to the engine and is not stored yet.
        try:
            if isinstance(setup.get("cursor"), bool):
                raise ValueError("boolean cursor")
            self.after = max(0, int(setup.get("cursor") or 0))
        except (TypeError, ValueError, OverflowError):
            self.after = 0
        self.pending = self.after
        self.gate = threading.Condition()

    def confirm(self, cursor):
        try:
            if isinstance(cursor, bool):
                return
            cursor = int(cursor)
        except (TypeError, ValueError, OverflowError):
            return
        with self.gate:
            if self.after < cursor <= self.pending:
                self.after = cursor
                self.gate.notify_all()

    def api(self, method, **params):
        status, data = call(self.host, "POST", f"/bot{self.token}/{method}", {}, params,
                            timeout=params.get("timeout", 0) + 20)
        if status in (401, 404):
            raise Trouble("bad_secret")
        if status == 409:
            raise Trouble("used_elsewhere", 30)
        if status == 403:
            raise Trouble("blocked")
        if data.get("ok") is not True:
            raise Trouble("refused")
        return data["result"]

    def open(self):
        me = self.api("getMe")
        return dict(name=me["username"], link="https://t.me/" + me["username"], chat=None)

    def read(self):
        # getUpdates forgets every update below offset. Do not move it until
        # the engine has stored the cursor, or a crash here drops the message.
        with self.gate:
            if self.pending > self.after:
                # `confirm` wakes this at once, so a longer wait delays nothing.
                self.gate.wait(1)
                if self.pending > self.after:
                    return
            offset = self.after
        rows = self.api("getUpdates", offset=offset, timeout=25, allowed_updates=["message"])
        high, found, seen = offset, [], set()
        for row in rows:
            update = int(row["update_id"]) + 1
            if update <= offset or update in seen:
                continue
            seen.add(update)
            high = max(high, update)
            m = row.get("message") or {}
            who, chat = m.get("from") or {}, m.get("chat") or {}
            # A group has other readers. Only a private chat is one person.
            if (chat.get("type") == "private" and not who.get("is_bot") and m.get("text")
                    and "forward_origin" not in m and "forward_date" not in m
                    and "via_bot" not in m):
                if not isinstance(m["text"], str):
                    continue
                found.append(dict(
                    id=str(row["update_id"]), sender=str(who["id"]), chat=str(chat["id"]),
                    at=m["date"], text=m["text"], cursor=str(update)))
        if high == offset:
            return
        self.pending = high
        # Trailing updates that were not messages still have to be stored.
        yield from messages_or_cursor(found, str(high), True)

    @staticmethod
    def recipient(value):
        if isinstance(value, str) and re.fullmatch(r"[0-9]+", value):
            value = int(value)
        if isinstance(value, bool) or not isinstance(value, int) or value <= 0:
            raise ValueError("bad recipient")
        return value

    def send(self, chat, text, _reply):
        chat = self.recipient(chat)
        post_pieces(text, 4000, lambda part: self.api(
            "sendMessage", chat_id=chat, text=part,
            link_preview_options={"is_disabled": True}))

    def typing(self, chat):
        chat = self.recipient(chat)
        self.api("sendChatAction", chat_id=chat, action="typing")


class Discord:
    host, pause = "discord.com", 3
    epoch = 1420070400000

    def __init__(self, setup):
        token = field(setup, "secret", r"[A-Za-z0-9._-]{40,120}", "bad_secret")
        self.person = field(setup, "person", r"[0-9]{16,20}", "bad_person")
        self.headers = {"Authorization": "Bot " + token, "User-Agent": AGENT}
        self.app = self.name = None
        recent = (int(time.time() * 1000) - 600_000 - self.epoch) << 22
        cursor = setup.get("cursor")
        try:
            if isinstance(cursor, bool):
                raise ValueError("boolean cursor")
            self.after = int(recent if cursor is None else cursor)
            if self.after < 0 or (isinstance(cursor, float) and cursor < 0):
                raise ValueError("negative cursor")
        except (TypeError, ValueError, OverflowError):
            self.after = recent

    def api(self, method, path, body=None):
        status, data = call(self.host, method, "/api/v10" + path, self.headers, body)
        if status == 401:
            raise Trouble("bad_secret")
        if status in (400, 403, 404):
            # Usually no server in common yet, or the person closed their DMs.
            raise Trouble("cannot_reach_you", 30)
        if status >= 300:
            raise Trouble("refused")
        return data

    @staticmethod
    def channel(value):
        text = str(value)
        if not re.fullmatch(r"[0-9]{1,20}", text):
            raise ValueError("bad channel")
        return text

    def open(self):
        # Retried until the person can be reached, so keep what does not change.
        if self.app is None:
            self.app = self.api("GET", "/applications/@me")["id"]
            say(event="invite", link="https://discord.com/oauth2/authorize?" + urlencode(
                dict(client_id=self.app, scope="bot", permissions=0)))
        if self.name is None:
            self.name = self.api("GET", "/users/@me")["username"]
        self.room = self.channel(
            self.api("POST", "/users/@me/channels", {"recipient_id": self.person})["id"]
        )
        return dict(name=self.name, link="https://discord.com/channels/@me/" + self.room,
                    chat=self.room)

    def read(self):
        room = self.channel(self.room)
        while True:
            rows = self.api("GET", f"/channels/{room}/messages?after={self.after}&limit=100")
            start, found = self.after, []
            after = start
            stamped = ((int(m["id"]), m) for m in rows)
            for snowflake, m in sorted(stamped, key=lambda pair: pair[0]):
                if snowflake <= after:
                    continue
                after = snowflake
                if (m["author"]["id"] == self.person and m.get("content")
                        and "message_snapshots" not in m):
                    if not isinstance(m["content"], str):
                        raise TypeError("bad text")
                    found.append(dict(
                        id=m["id"], sender=self.person, chat=room,
                        at=((snowflake >> 22) + self.epoch) // 1000,
                        text=m["content"], cursor=str(after)))
            self.after = after
            yield from messages_or_cursor(found, str(self.after), self.after != start)
            if len(rows) < 100 or self.after == start:
                break

    def mine(self, chat):
        if self.channel(chat) != self.room:
            raise ValueError("bad recipient")
        return self.room

    def send(self, chat, text, _reply):
        room = self.mine(chat)
        post_pieces(text, 1900, lambda part: self.api(
            "POST", f"/channels/{room}/messages",
            dict(content=part, allowed_mentions={"parse": []}, flags=4)))

    def typing(self, chat):
        self.api("POST", f"/channels/{self.mine(chat)}/typing", {})


class Slack:
    host, pause = "slack.com", 3
    escaped = str.maketrans({"&": "&amp;", "<": "&lt;", ">": "&gt;"})
    states = {"invalid_auth": "bad_secret", "token_revoked": "bad_secret",
              "account_inactive": "bad_secret", "not_authed": "bad_secret",
              "token_expired": "bad_secret",
              "missing_scope": "missing_scope", "user_not_found": "bad_person",
              "cannot_dm_bot": "bad_person", "user_disabled": "bad_person",
              "channel_not_found": "cannot_reach_you", "ratelimited": "slow_down",
              "rate_limited": "slow_down"}

    def __init__(self, setup):
        token = field(setup, "secret", r"xoxb-[A-Za-z0-9-]{20,200}", "bad_secret")
        self.person = field(setup, "person", r"[UW][A-Z0-9]{7,23}", "bad_person")
        self.headers = {"Authorization": "Bearer " + token}
        self.identity = self.pages = None
        recent = f"{int(time.time()) - 600}.000000"
        cursor = setup.get("cursor")
        try:
            if isinstance(cursor, bool):
                raise ValueError("boolean cursor")
            ts = float(cursor)
            if ts != ts or abs(ts) == float("inf"):
                raise ValueError("non-finite")
            if ts < 0:
                raise ValueError("negative cursor")
            # Rounding up would skip messages just after the stored cursor.
            exact = Decimal(str(cursor)).quantize(Decimal("0.000001"), ROUND_DOWN)
            self.after = f"{exact:f}"
        except (TypeError, ValueError, ArithmeticError):
            self.after = recent

    def api(self, method, get=False, **params):
        path = "/api/" + method
        if get:
            path += "?" + urlencode(params)
        status, data = call(self.host, "GET" if get else "POST", path, self.headers, None if get else params)
        if status == 401:
            raise Trouble("bad_secret")
        if data.get("ok") is not True:
            raise Trouble(self.states.get(data.get("error"), "refused"))
        return data

    def open(self):
        # Retried until the person can be reached, so keep what does not change.
        if self.identity is None:
            me = self.api("auth.test")
            self.identity = me["user"], me["team_id"]
        name, team = self.identity
        self.room = self.api("conversations.open", users=self.person)["channel"]["id"]
        link = "https://slack.com/app_redirect?" + urlencode(
            dict(team=team, channel=self.room))
        return dict(name=name, chat=self.room, link=link)

    def read(self):
        # The newest page comes back first. Read every page back to the cursor
        # before delivering, or a long pause keeps the latest page and loses
        # the older ones.
        rows, cursor, seen = self.pages or ([], "", set())
        self.pages = None
        while cursor not in seen:
            query = dict(channel=self.room, oldest=self.after, limit=500)
            if cursor:
                query["cursor"] = cursor
            try:
                data = self.api("conversations.history", get=True, **query)
            except Trouble as e:
                # Go on from this page next time. Any other state may mean the
                # page cursor itself is no good, so that starts over.
                if str(e) in ("offline", "slow_down"):
                    self.pages = rows, cursor, seen
                raise
            seen.add(cursor)
            rows.extend(data["messages"])
            meta = data.get("response_metadata") or {}
            cursor = str(meta.get("next_cursor") or "")
            if (cursor and cursor in seen) or (not cursor and data.get("has_more") is True):
                raise Trouble("offline")
        start, found = self.after, []
        after = Decimal(self.after)
        latest = self.after

        def stamp(m):
            ts = m["ts"]
            if (not isinstance(ts, str)
                    or not re.fullmatch(r"[0-9]{1,20}\.[0-9]{1,6}", ts)):
                raise TypeError("bad timestamp")
            return Decimal(ts), m

        for ts, m in sorted(map(stamp, rows), key=lambda pair: pair[0]):
            if ts <= after:
                continue
            latest = m["ts"]
            after = ts
            if (m.get("user") == self.person
                    and m.get("subtype") in (None, "", "file_share", "thread_broadcast")
                    and not m.get("bot_id") and not m.get("app_id")
                    and m.get("text")):
                # Slack escapes exactly these three.
                text = m["text"]
                if not isinstance(text, str):
                    raise TypeError("bad text")
                if "&" in text:
                    text = re.sub(r"&(lt|gt|amp);", lambda match:
                                  {"lt": "<", "gt": ">", "amp": "&"}[match.group(1)], text)
                found.append(dict(
                    id=m["ts"], sender=self.person, chat=self.room,
                    at=int(ts), text=text, cursor=latest))
        self.after = latest
        yield from messages_or_cursor(found, latest, latest != start)

    def send(self, chat, text, _reply):
        if chat != self.room:
            raise ValueError("bad recipient")
        def post(part):
            part = part.translate(self.escaped)
            self.api("chat.postMessage", channel=chat, text=part, mrkdwn=False,
                     unfurl_links=False, unfurl_media=False)

        post_pieces(text, 3500, post,
                    lambda char: len(self.escaped.get(ord(char), char)))

    def typing(self, _chat):
        pass


def html_text(raw):
    """Words a person would read. Styles, scripts and marked quotes are not."""

    class Plain(HTMLParser):
        skip = {"script", "style", "head", "template", "title"}
        blocks = {"p", "div", "tr", "li", "h1", "h2", "h3", "h4", "table"}
        # These do not end. Leaving <br> on the stack would hide the rest.
        void = {"area", "base", "br", "col", "embed", "hr", "img", "input",
                "link", "meta", "param", "source", "track", "wbr"}

        def __init__(self):
            super().__init__(convert_charrefs=True)
            self.parts, self.hidden, self.kept = [], [], 0
            self.hiding = {}

        def hide(self, tag):
            self.hidden.append(tag)
            self.hiding[tag] = self.hiding.get(tag, 0) + 1

        def unhide(self):
            tag = self.hidden.pop()
            self.hiding[tag] -= 1
            if not self.hiding[tag]:
                del self.hiding[tag]
            return tag

        def handle_data(self, data):
            if not self.hidden:
                self.parts.append(data)
                self.kept += len(" ".join(data.split()))

        def handle_starttag(self, tag, attrs):
            if tag in self.void:
                if not self.hidden and tag in ("br", "hr"):
                    self.parts.append("\n")
                return
            # HTML lets a mail leave `</head>` out. The body ends it, and so
            # does any tag that cannot be in a head.
            if self.hidden[-1:] == ["head"] and tag not in self.skip and tag != "noscript":
                self.unhide()
            if (self.hidden or tag in self.skip or tag == "blockquote"
                    or any(key == "hidden" for key, _ in attrs)
                    or self._invisible(attrs) or self._marked(attrs)):
                self.hide(tag)
            elif tag in ("td", "th"):
                self.parts.append(" ")
            elif tag in self.blocks:
                self.parts.append("\n")

        handle_startendtag = handle_starttag

        def handle_endtag(self, tag):
            if tag in self.void:
                return
            if tag in self.hiding:
                # Mail often leaves inner tags open. The outer one ends them.
                while self.unhide() != tag:
                    pass
            elif not self.hidden and tag in self.blocks:
                self.parts.append("\n")

        @staticmethod
        def _invisible(attrs):
            style = " ".join(
                value or "" for key, value in attrs if key.lower() == "style"
            ).lower()
            return bool(style and re.search(
                r"(?:^|;)\s*(?:display\s*:\s*none|visibility\s*:\s*(?:hidden|collapse))"
                r"(?:\s*!\s*important)?\s*(?:;|$)", style))

        @staticmethod
        def _marked(attrs):
            blob = " ".join(
                value or "" for key, value in attrs if key.lower() in ("class", "id")
            ).lower()
            # Mail apps mark the copied thread this way instead of a blockquote.
            return ("gmail_quote" in blob or "gmail_attr" in blob
                    or "divrplyfwdmsg" in blob)

    parser = Plain()
    start = 0
    while start < len(raw):
        # The parser reads a tag cut in two again from its start, so end after one.
        end = raw.find(">", start + 4096) + 1 or len(raw)
        parser.feed(raw[start:end])
        if parser.kept > TEXT:
            break
        start = end
    else:
        parser.close()
    lines = [" ".join(line.split()) for line in "".join(parser.parts).splitlines()]
    return re.sub(r"\n{3,}", "\n\n", "\n".join(lines).strip())


class Email:
    """A secret address that only its owner knows, on a mailbox they own.

    From is easy to forge, so a message must also be addressed to the secret
    tag. Mail that the provider itself marked as failing is refused.
    """
    pause, fetches = 15, 3
    known = {
        "gmail.com": ("imap.gmail.com", "smtp.gmail.com"),
        "googlemail.com": ("imap.gmail.com", "smtp.gmail.com"),
        "icloud.com": ("imap.mail.me.com", "smtp.mail.me.com"),
        "mac.com": ("imap.mail.me.com", "smtp.mail.me.com"),
        "me.com": ("imap.mail.me.com", "smtp.mail.me.com"),
        "fastmail.com": ("imap.fastmail.com", "smtp.fastmail.com"),
    }

    def __init__(self, setup):
        if not isinstance(setup.get("person"), str):
            raise Trouble("bad_person")
        self.secret = field(setup, "secret", r"[!-~]+", "bad_secret", lambda s: s.replace(" ", ""))
        self.me = field(setup, "person", r"[a-z0-9._%-]{1,64}@[a-z0-9-]+(\.[a-z0-9-]+)+", "bad_person", str.lower)
        name, domain = self.me.split("@")
        hosts = self.known.get(domain, (None, None))
        self.imap, self.smtp = setup.get("imap") or hosts[0], setup.get("smtp") or hosts[1]
        if not self.imap or not self.smtp:
            raise Trouble("unknown_mail_server")
        tag = field(setup, "tag", r"[a-z0-9]+", "bad_person", str.lower)
        self.tagged = f"{name}+spool-{tag}@{domain}"
        # A cursor from before generations were stored is just the UID.
        self.validity, self.after, self.misses, self.box, self.out = None, 0, {}, None, None
        self.inbox_checked = False
        self.waiting = {}
        raw = setup.get("cursor")
        if raw:
            first, sep, uid = str(raw).partition(":")
            try:
                self.validity, self.after = (int(first) if sep else None,
                                            int(uid if sep else first))
                if self.after < 0 or (self.validity is not None and self.validity <= 0):
                    raise ValueError("bad cursor")
            except (ValueError, OverflowError):
                self.validity, self.after = None, 0
        self.subjects = {}

    def inbox(self):
        if self.box is not None:
            try:
                # Re-selecting refreshes UIDVALIDITY and UIDNEXT on the same link.
                if self.box.select("INBOX", readonly=True)[0] == "OK":
                    return self.box
            except (imaplib.IMAP4.error, OSError):
                pass
            self.leave(self.box)
            self.box = None
        box, signed_in = None, False
        try:
            box = imaplib.IMAP4_SSL(self.imap, 993, ssl_context=trust(),
                                    timeout=20)
            box.login(self.me, self.secret)
            signed_in = True
            # Read only: a note to Spool must not change what is unread.
            if box.select("INBOX", readonly=True)[0] != "OK":
                self.leave(box)
                raise Trouble("offline")
            self.box = box
            return box
        except (imaplib.IMAP4.error, OSError) as e:
            if box:
                self.leave(box)
            # A dropped or refused connection says nothing about the password.
            if not box or isinstance(e, (imaplib.IMAP4.abort, OSError)):
                raise Trouble("offline") from None
            # These codes mean later. The password may be fine.
            if re.search(r"\[(UNAVAILABLE|INUSE|LIMIT)\]", str(e).upper()):
                raise Trouble("slow_down", 30) from None
            # Once signed in, a failure says nothing about the password.
            if signed_in:
                raise Trouble("offline") from None
            raise Trouble("bad_secret", 300) from None

    @staticmethod
    def leave(box):
        try:
            box.logout()
        except (imaplib.IMAP4.error, OSError):
            shutdown = getattr(box, "shutdown", None)
            if shutdown is not None:
                try:
                    shutdown()
                except (imaplib.IMAP4.error, OSError):
                    pass

    @staticmethod
    def close(server):
        try:
            server.close()
        except (smtplib.SMTPException, OSError):
            pass

    def open(self):
        if not self.inbox_checked:
            self.leave(self.inbox())
            self.box = None
            self.inbox_checked = True
        server = self.outgoing()
        self.out = None
        try:
            server.quit()
        except (smtplib.SMTPException, OSError):
            self.close(server)
        return dict(name=self.tagged, link=f"mailto:{quote(self.tagged, safe='@+')}?subject=Spool",
                    chat=self.me)

    def position(self):
        return str(self.after) if self.validity is None else f"{self.validity}:{self.after}"

    @staticmethod
    def generation(box, name):
        _kind, data = box.response(name)
        try:
            item = data[-1] if data else None
            value = int(item.split(None, 1)[0] if isinstance(item, (bytes, str)) else item)
        except (IndexError, TypeError, ValueError):
            raise Trouble("offline") from None
        if value <= 0:
            raise Trouble("offline")
        return value

    def sync(self, box):
        validity, nxt = self.generation(box, "UIDVALIDITY"), self.generation(box, "UIDNEXT")
        changed = self.validity != validity
        if self.validity not in (None, validity):
            # The mailbox was rebuilt. Those UIDs belong to another life, so
            # everything already in it is in the past.
            self.after = max(0, nxt - 1)
            self.misses.clear()
            self.waiting.clear()
        self.validity = validity
        return changed, nxt

    def fetch(self, box, uids):
        try:
            status, parts = box.uid(
                "FETCH", ",".join(str(uid) for uid in uids),
                "(UID BODY.PEEK[]<0.262144>)"
            )
        except (imaplib.IMAP4.error, OSError):
            raise Trouble("offline") from None
        if status != "OK":
            raise Trouble("offline")
        found, raw = {}, None
        for part in parts or ():
            if isinstance(part, tuple) and len(part) > 1:
                head, raw = part[0], part[1]
            else:
                head = part
            if isinstance(head, str):
                head = head.encode()
            if not isinstance(head, bytes):
                continue
            match = re.search(rb"\bUID\s+([0-9]+)\b", head, re.I)
            if match and raw is not None:
                uid = int(match.group(1))
                if uid in uids:
                    found[uid] = raw
                raw = None
        return found

    def read(self):
        box = self.inbox()
        try:
            # Store the generation even when nothing new arrived, or a later
            # rebuild looks like a cursor that never had one.
            changed, nxt = self.sync(box)
            if changed:
                yield dict(event="cursor", cursor=self.position())
            if not changed and nxt <= self.after + 1:
                return
            status, found = box.uid(
                "SEARCH", None, "UID", f"{self.after + 1}:*", "TO", f'"{self.tagged}"',
                "FROM", f'"{self.me}"'
            )
            if status != "OK" or not found or found[0] is None:
                raise Trouble("offline")
            uids = [
                uid for uid in sorted(int(n) for n in found[0].split()) if uid > self.after
            ]
            for start in range(0, len(uids), 32):
                group = uids[start:start + 32]
                needed = [uid for uid in group if uid not in self.waiting]
                if needed:
                    self.waiting.update(self.fetch(box, needed))
                    # Count every hole now, or each waits for the one before it.
                    for uid in needed:
                        if uid not in self.waiting:
                            self.misses[uid] = self.misses.get(uid, 0) + 1
                for uid in group:
                    raw = self.waiting.pop(uid, None)
                    # A hole has to be tried again. One that never arrives must
                    # not hold back every later letter.
                    if raw is None and self.misses.get(uid, 0) < self.fetches:
                        break
                    self.misses.pop(uid, None)
                    row = self.parse(raw) if raw is not None else None
                    self.after = uid
                    yield dict(row or dict(event="cursor"), cursor=self.position())
                else:
                    continue
                break
            else:
                if nxt - 1 > self.after:
                    self.after = nxt - 1
                    yield dict(event="cursor", cursor=self.position())
        except BaseException as e:
            self.leave(box)
            if self.box is box:
                self.box = None
            if isinstance(e, (imaplib.IMAP4.error, OSError)):
                raise Trouble("offline") from None
            raise

    @staticmethod
    def content(part):
        try:
            return part.get_content()
        except LookupError:
            # The mail names a character set Python does not know.
            return part.get_payload(decode=True).decode("utf-8", "replace")

    def parse(self, raw):
        try:
            m = email.message_from_bytes(raw, policy=email.policy.default)
            sender = [a.lower() for _, a in getaddresses([str(v) for v in m.get_all("From", [])])]
            if sender != [self.me]:
                return None
            to = [a.lower() for _, a in getaddresses([str(v) for v in m.get_all("To", [])])]
            if self.tagged not in to:
                return None
            # The provider writes the first ones, and may use one for each check.
            # Those after its DMARC verdict, or from another domain, may have come
            # with the mail. A pass there proves nothing, so look on for a failure.
            provider = None
            for key, value in m.raw_items():
                if key.lower() == "authentication-results":
                    verdict = str(value).lower().lstrip()
                    writer = re.match(r"[^\s;]*", verdict).group().split(".")[-2:]
                    provider = provider or writer
                    if re.search(r"\bdmarc\s*=\s*fail\b", verdict):
                        return None
                    if writer == provider and re.search(r"\bdmarc\s*=", verdict):
                        break
            if any(
                str(v or "no").lower() != "no" for v in m.get_all("Auto-Submitted", [])
            ) or "X-Spool" in m:
                return None
            at = int(parsedate_to_datetime(str(m["Date"])).timestamp())
            for part in m.walk():
                # An attached file is not the owner's words, even when shown inline.
                if part.get_filename() is not None:
                    del part["Content-Disposition"]
                    part["Content-Disposition"] = "attachment"
            part = m.get_body(("plain",))
            text = self.content(part) if part is not None else ""
            if not text or text.isspace():
                part = m.get_body(("html",))
                if part is not None:
                    text = html_text(self.content(part))
            subject, key = str(m["Subject"] or "Spool"), str(m["Message-ID"] or "")
        # HTMLParser raises the last two on some malformed `<![` sections.
        except STRANGE + (LookupError, OverflowError, RecursionError, OSError,
                          AssertionError, NotImplementedError):
            return None
        if key:
            self.subjects[key] = subject
            if len(self.subjects) > 64:
                self.subjects.pop(next(iter(self.subjects)))
        return dict(id=key, sender=self.me, chat=self.me, at=at,
                    text=self.fresh(text) or subject)

    @staticmethod
    def fresh(text):
        """Only what was just written, without the quoted thread or signature."""
        kept, start, end = [], 0, len(text)
        left = TEXT + 1
        while start < end and left > 0:
            lead = start
            while lead < end and text[lead] not in "\r\n" and text[lead].isspace():
                lead += 1
            if text.startswith((">", "Sent from my "), lead):
                break
            # An ordinary line needs no search beyond the words we can keep.
            if not text.startswith(("On ", "-", "________", "From:"), lead):
                base = lead if not kept else start
                stop = base + left
                if stop <= end and text.find("\n", start, stop) < 0:
                    piece = text[base:stop]
                    if "\r" not in piece:
                        kept.append(piece)
                        break
            cut = text.find("\n", start)
            if cut < 0:
                cut = end
            stop = cut
            if stop > start and text[stop - 1] == "\r":
                stop -= 1
            line = text[start:stop]
            if "\r" in line:
                line = line.replace("\r", "")
            # Mail apps wrap a long "On ... wrote:" onto a second line.
            stripped = line.lstrip()
            intro = stripped.startswith("On ")
            if intro:
                intro = line.rstrip().endswith("wrote:")
                if not intro and cut < end:
                    more = text.find("\n", cut + 1)
                    if more < 0:
                        more = end
                    intro = text[cut + 1:more].replace("\r", "").rstrip().endswith("wrote:")
            # Outlook and some phones copy the thread unmarked below this line.
            copied = stripped.startswith("--") and bool(
                re.fullmatch(r"-{2,} ?(?:original|forwarded) message ?-{2,}", stripped.rstrip().lower())
            )
            # Outlook's plain part draws a line, then names who wrote the copied thread.
            ruled = (stripped.startswith("________") and not stripped.rstrip().strip("_")
                     and text.startswith("From:", cut + 1))
            # Desktop Outlook draws no line in text. Its header block starts the thread.
            headed = stripped.startswith("From:") and bool(
                re.compile(r"\s*(?:Sent|Date):").match(text, cut + 1))
            if stripped.startswith((">", "Sent from my ")) or stripped.rstrip() == "--" or intro or copied or ruled or headed:
                break
            if not kept:
                line = line.lstrip()
                if not line:
                    start = cut + 1
                    continue
            if len(line) >= left:
                kept.append(line[:left])
                break
            kept.append(line)
            left -= len(line) + 1
            start = cut + 1
        return "\n".join(kept).strip()[:TEXT]

    def outgoing(self):
        if self.out is not None:
            try:
                if self.out.noop()[0] == 250:
                    return self.out
            except (smtplib.SMTPException, OSError):
                pass
            self.close(self.out)
            self.out = None
        server = None
        try:
            context = trust()
            if self.smtp == "smtp.mail.me.com":
                server = smtplib.SMTP(self.smtp, 587, HERE, timeout=20)
                server.starttls(context=context)
            else:
                server = smtplib.SMTP_SSL(self.smtp, 465, HERE, timeout=20, context=context)
            server.login(self.me, self.secret)
            self.out = server
            return server
        except (smtplib.SMTPException, OSError) as e:
            if server:
                self.close(server)
            if isinstance(e, smtplib.SMTPAuthenticationError):
                # A 4xx answer means later. It says nothing about the password.
                if e.smtp_code < 500:
                    raise Trouble("slow_down", 30) from None
                raise Trouble("bad_secret", 300) from None
            if 400 <= getattr(e, "smtp_code", 0) < 500:
                raise Trouble("slow_down", 30) from None
            raise Trouble("offline") from None

    def letter(self, chat, text, reply):
        m = EmailMessage()
        subject = " ".join(self.subjects.get(reply, "Spool").splitlines())[:200]
        if reply and not subject.lower().startswith("re:"):
            subject = "Re: " + subject
        m["Subject"], m["To"] = subject, chat
        m["From"], m["Reply-To"] = f"Spool <{self.me}>", f"Spool <{self.tagged}>"
        # These stop this program, and other automatic ones, from answering.
        m["Message-ID"], m["X-Spool"], m["Auto-Submitted"] = make_msgid("spool", self.me.partition("@")[2]), "1", "auto-replied"
        if reply and re.fullmatch(r"<[!-;=?-~]{3,250}>", reply):
            m["In-Reply-To"] = m["References"] = reply
        m.set_content(text)
        return m

    def send(self, chat, text, reply):
        if not isinstance(chat, str) or chat.lower() != self.me:
            raise ValueError("bad recipient")
        letter = self.letter(chat, text, reply)
        try:
            server = self.outgoing()
        except Trouble as e:
            # No letter has left yet, so trying again cannot send it twice.
            e.unsent = str(e) == "offline"
            raise
        try:
            server.send_message(letter)
        except BaseException as e:
            self.close(server)
            if self.out is server:
                self.out = None
            if not isinstance(e, (smtplib.SMTPException, OSError)):
                raise
            codes = [code for code, _ in getattr(e, "recipients", {}).values()]
            # A 4xx answer means later, and that the letter was not taken. A
            # dropped connection has no code, and the letter may have arrived.
            if all(400 <= code < 500 for code in codes or [getattr(e, "smtp_code", 0)]):
                raise Trouble("slow_down", 30) from None
            raise Trouble("offline") from None

    def typing(self, _chat):
        pass


SERVICES = dict(telegram=Telegram, discord=Discord, slack=Slack, email=Email)


def deliver(link, row, ended):
    if "ack" in row:
        confirm = getattr(link, "confirm", None)
        if confirm:
            confirm(row["ack"])
        return None
    text = row.get("text")
    for attempt in range(3):
        try:
            if row.get("typing"):
                return link.typing(row["chat"])
            return link.send(row["chat"], text, row.get("reply") or "")
        except Trouble as e:
            # Sending twice is worse than not sending, so try again only if a
            # service said "later" or nothing was sent.
            state = str(e)
            if row.get("typing"):
                return None
            if not (state == "slow_down" or e.unsent) or attempt == 2 or ended.wait(e.wait):
                say(event="trouble", state=state)
                return None
            # Parts that already arrived are not sent again.
            text = e.rest or text
        except STRANGE + (OverflowError,):
            if not row.get("typing"):
                say(event="trouble", state="unexpected_reply")
            return None


def serve(setup):
    link = SERVICES[setup["service"]](setup)
    outbox, ended = queue.Queue(), threading.Event()
    opened, failed = threading.Event(), False

    def listen():
        for line in sys.stdin:
            try:
                row = json.loads(line)
            except (ValueError, RecursionError):
                # Read on after a line that cannot be parsed, so EOF still
                # stops polling.
                continue
            if not isinstance(row, dict):
                continue
            # A stored cursor must not wait behind a reply that is still sending.
            if "ack" in row and opened.is_set() and not failed:
                deliver(link, row, ended)
            else:
                outbox.put(row)
        # The engine closed this. Finish what it asked for, then leave at once.
        # A poll left open would block the next run from reading this bot.
        ended.set()
        outbox.put(None)
        poster.join(10)
        os._exit(0)

    def post():
        # Its own thread, so a reply never waits for the next poll to end.
        while (row := outbox.get()) is not None:
            # Nothing is asked of a service before it has opened.
            opened.wait()
            if failed:
                return
            # A typing mark with more for its chat behind it is replaced at once.
            if row.get("typing") and "ack" not in row:
                with outbox.mutex:
                    replaced = any(later and "ack" not in later and later.get("chat") == row.get("chat")
                                   for later in outbox.queue)
                if replaced:
                    continue
            deliver(link, row, ended)

    if not setup.get("check"):
        poster = threading.Thread(target=post, daemon=True)
        poster.start()
        threading.Thread(target=listen, daemon=True).start()
    tried, told = False, None
    # Input that ends early still gets one attempt to open and deliver it.
    try:
        while not (tried and ended.is_set()):
            try:
                tried = True
                if not opened.is_set():
                    about = link.open()
                    say(event="ready", **about)
                    told = None
                    if setup.get("check"):
                        return
                    opened.set()
                for row in link.read():
                    if "event" not in row:
                        row = {"event": "message", **row, "text": row["text"][:TEXT]}
                    say(**row)
                told = None
                ended.wait(link.pause)
            except STRANGE + (Trouble,) as e:
                state, wait = ((str(e), e.wait) if isinstance(e, Trouble)
                               else ("unexpected_reply", 30))
                if told != state:
                    told = state
                    say(event="trouble", state=told)
                if setup.get("check") or state in ("bad_secret", "bad_person"):
                    return
                ended.wait(wait)
    finally:
        if not opened.is_set():
            failed = True
            opened.set()
    if not failed:
        poster.join(10)


def main():
    try:
        # A line cut inside a character must not stop the reader before the end.
        sys.stdin.reconfigure(encoding="utf-8", errors="replace")
        try:
            setup = json.loads(sys.stdin.readline())
        except (ValueError, RecursionError):
            return
        if not isinstance(setup, dict) or not isinstance(setup.get("service"), str) or setup["service"] not in SERVICES:
            return
        serve(setup)
    except Trouble as e:
        say(event="trouble", state=str(e))
    except (BrokenPipeError, KeyboardInterrupt):
        pass


if __name__ == "__main__":
    main()
