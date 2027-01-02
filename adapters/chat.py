#!/usr/bin/env python3
"""Carry private messages between one chat service and the local engine.

The engine decides who may speak and what a message does. This only moves
text. It reads one JSON setup line on stdin, then one JSON line for each
reply or stored cursor. It writes one JSON line for each message or change
of state. A secret arrives on stdin alone, and no service error text is
ever passed on.
"""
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


def say(**row):
    print(json.dumps(row), flush=True)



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
            conn, reused = factory(host, 443, timeout=timeout, context=trust()), False
        try:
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
            raise Trouble("offline") from None
        if keep:
            pool[host] = (factory, conn)
        else:
            pool.pop(host, None)
            conn.close()
        break
    if status == 429:
        if retry is None:
            # Telegram and Discord say how long in the body.
            try:
                data = json.loads(raw)
                retry = data.get("parameters", {}).get("retry_after")
                if retry is None:
                    retry = data.get("retry_after")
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


def piece_spans(text, size):
    start, end = 0, len(text)
    while end - start > size:
        half = start + size // 2
        cut = text.rfind(" ", half, start + size)
        cut = max(cut, text.rfind("\n", max(cut + 1, half), start + size))
        cut = cut if cut > start else start + size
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


def post_pieces(text, size, post):
    """Post each piece and say when the last one stood there. A failure carries the text
    that was not sent yet."""
    rest, at = text.strip(), None
    for part, start in piece_spans(rest, size):
        try:
            at = stood(post(part))
        except Trouble as e:
            e.rest = rest[start:]
            raise
    return at


def messages_or_cursor(found, cursor, moved):
    if found:
        found[-1]["cursor"] = cursor
    elif moved:
        return [dict(event="cursor", cursor=cursor)]
    return found


def stood(posted):
    """Since when a message is there, by the clock of the service. The engine compares that
    with the time of an answer. None where a service does not say it."""
    try:
        if "date" in posted:
            return int(posted["date"])
        if "ts" in posted:
            return int(float(posted["ts"]))
        return ((int(posted["id"]) >> 22) + Discord.epoch) // 1000
    except STRANGE:
        return None


def field(setup, key, pattern, state, clean=lambda s: s):
    value = setup.get(key)
    if not isinstance(value, str):
        raise Trouble(state)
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
        self.after = int(setup.get("cursor") or 0)
        self.pending = self.after
        self.gate = threading.Condition()

    def confirm(self, cursor):
        try:
            cursor = int(cursor)
        except (TypeError, ValueError):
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
                self.gate.wait(0.05)
                if self.pending > self.after:
                    return
            offset = self.after
        rows = self.api("getUpdates", offset=offset, timeout=25, allowed_updates=["message"])
        high, found = offset, []
        stamped = ((int(row["update_id"]) + 1, row) for row in rows)
        for update, row in sorted(stamped, key=lambda pair: pair[0]):
            if update <= high:
                continue
            high = update
            m = row.get("message") or {}
            who, chat = m.get("from") or {}, m.get("chat") or {}
            text = m.get("text") or m.get("caption")
            # A group has other readers. Only a private chat is one person.
            if chat.get("type") == "private" and who.get("id") and not who.get("is_bot") and text:
                found.append(dict(
                    id=str(row["update_id"]), sender=str(who["id"]), chat=str(chat["id"]),
                    at=m["date"], text=text, cursor=str(update)))
        if high == offset:
            return
        self.pending = high
        # Trailing updates that were not messages still have to be stored.
        yield from messages_or_cursor(found, str(high), True)

    @staticmethod
    def recipient(chat):
        if isinstance(chat, str) and re.fullmatch(r"[1-9][0-9]*", chat):
            chat = int(chat)
        elif isinstance(chat, float) and chat.is_integer():
            chat = int(chat)
        if isinstance(chat, bool) or not isinstance(chat, int) or chat <= 0:
            raise ValueError("bad recipient")
        return chat

    def send(self, chat, text, _reply):
        chat = self.recipient(chat)
        return post_pieces(text, 4000, lambda part: self.api(
            "sendMessage", chat_id=chat, text=part,
            link_preview_options={"is_disabled": True}))

    def typing(self, chat):
        self.api("sendChatAction", chat_id=self.recipient(chat), action="typing")


class Discord:
    host, pause = "discord.com", 3
    epoch = 1420070400000

    def __init__(self, setup):
        token = field(setup, "secret", r"[A-Za-z0-9._-]{40,120}", "bad_secret")
        self.person = field(setup, "person", r"[0-9]{16,20}", "bad_person")
        self.headers = {"Authorization": "Bot " + token, "User-Agent": AGENT}
        # Opening is tried again until it works. These answers stay the same.
        self.once = lru_cache(maxsize=2)(lambda path, key: self.api("GET", path)[key])
        recent = (int(time.time() * 1000) - 600_000 - self.epoch) << 22
        self.after = int(setup.get("cursor") or recent)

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
        app = self.once("/applications/@me", "id")
        say(event="invite", link="https://discord.com/oauth2/authorize?" + urlencode(
            dict(client_id=app, scope="bot", permissions=0)))
        me = self.once("/users/@me", "username")
        self.room = self.channel(
            self.api("POST", "/users/@me/channels", {"recipient_id": self.person})["id"]
        )
        return dict(name=me, link="https://discord.com/channels/@me/" + self.room,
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
                if m["author"]["id"] == self.person and m.get("content"):
                    found.append(dict(
                        id=m["id"], sender=self.person, chat=room,
                        at=((snowflake >> 22) + self.epoch) // 1000,
                        text=m["content"], cursor=str(after)))
            self.after = after
            yield from messages_or_cursor(found, str(self.after), self.after != start)
            if len(rows) < 100 or self.after == start:
                break

    def check_room(self, chat):
        if self.channel(chat) != self.room:
            raise ValueError("bad recipient")

    def send(self, chat, text, _reply):
        self.check_room(chat)
        return post_pieces(text, 1900, lambda part: self.api(
            "POST", f"/channels/{self.room}/messages",
            dict(content=part, allowed_mentions={"parse": []}, flags=4)))

    def typing(self, chat):
        self.check_room(chat)
        self.api("POST", f"/channels/{self.room}/typing", {})


class Slack:
    host, pause = "slack.com", 3
    escaped = str.maketrans({"&": "&amp;", "<": "&lt;", ">": "&gt;"})
    states = {"invalid_auth": "bad_secret", "token_revoked": "bad_secret",
              "account_inactive": "bad_secret", "not_authed": "bad_secret",
              "missing_scope": "missing_scope", "user_not_found": "bad_person",
              "channel_not_found": "cannot_reach_you", "ratelimited": "slow_down"}

    def __init__(self, setup):
        token = field(setup, "secret", r"xoxb-[A-Za-z0-9-]{20,200}", "bad_secret")
        self.person = field(setup, "person", r"[UW][A-Z0-9]{7,23}", "bad_person")
        self.headers = {"Authorization": "Bearer " + token}
        self.team, self.name = None, None
        self.after = setup.get("cursor") or f"{int(time.time()) - 600}.000000"

    def api(self, method, get=False, **params):
        path = "/api/" + method
        if get:
            path += "?" + urlencode(params)
        _, data = call(self.host, "GET" if get else "POST", path, self.headers, None if get else params)
        if data.get("ok") is not True:
            raise Trouble(self.states.get(data.get("error"), "refused"))
        return data

    def open(self):
        if not self.team or not self.name:
            me = self.api("auth.test")
            self.team, self.name = me["team_id"], me["user"]
        self.room = self.api("conversations.open", users=self.person)["channel"]["id"]
        link = "https://slack.com/app_redirect?" + urlencode(
            dict(team=self.team, channel=self.room))
        return dict(name=self.name, chat=self.room, link=link)

    def read(self):
        # The newest page comes back first. Read every page back to the cursor
        # before delivering, or a long pause keeps the latest page and loses
        # the older ones.
        rows, cursor, seen = [], "", set()
        while cursor not in seen:
            seen.add(cursor)
            query = dict(channel=self.room, oldest=self.after, limit=500)
            if cursor:
                query["cursor"] = cursor
            data = self.api("conversations.history", get=True, **query)
            rows.extend(data["messages"])
            meta = data.get("response_metadata") or {}
            cursor = str(meta.get("next_cursor") or "")
            if (cursor and cursor in seen) or (not cursor and data.get("has_more") is True):
                raise Trouble("offline")
        start, found = self.after, []
        latest, after = start, float(start)
        stamped = ((float(m["ts"]), m) for m in rows)
        for ts, m in sorted(stamped, key=lambda pair: pair[0]):
            if ts <= after:
                continue
            latest, after = m["ts"], ts
            if (m.get("user") == self.person
                    and m.get("subtype") in (None, "file_share", "thread_broadcast")
                    and m.get("text")):
                # Slack escapes exactly these three.
                text = re.sub(r"&lt;|&gt;|&amp;", lambda match: {
                    "&lt;": "<", "&gt;": ">", "&amp;": "&"
                }[match.group()], m["text"])
                found.append(dict(
                    id=m["ts"], sender=self.person, chat=self.room,
                    at=int(ts), text=text, cursor=latest))
        self.after = latest
        yield from messages_or_cursor(found, self.after, self.after != start)

    def send(self, chat, text, _reply):
        if chat != self.room:
            raise ValueError("bad recipient")
        def post(part):
            part = part.translate(self.escaped)
            return self.api("chat.postMessage", channel=chat, text=part, mrkdwn=False,
                            unfurl_links=False, unfurl_media=False)

        return post_pieces(text, 3500, post)

    def typing(self, _chat):
        pass


def html_text(raw):
    """Words a person would read. Styles, scripts and marked quotes are not."""

    class Plain(HTMLParser):
        skip = {"script", "style", "head", "template", "title"}
        blocks = {"p", "div", "tr", "li", "h1", "h2", "h3", "h4", "table"}
        # These do not end. Leaving <br> on the stack would hide the rest.
        void = {"br", "img", "hr", "meta", "link", "wbr"}

        def __init__(self):
            super().__init__(convert_charrefs=True)
            self.parts, self.hidden, self.kept = [], [], 0

        def handle_data(self, data):
            if not self.hidden:
                self.parts.append(data)
                if data.strip():
                    self.kept += len(" ".join(data.split()))

        def handle_starttag(self, tag, attrs):
            if tag in self.void:
                if not self.hidden and tag == "br":
                    self.parts.append("\n")
                return
            # HTML lets a mail leave `</head>` out. The body ends it.
            if "head" in self.hidden and (tag == "body" or tag in self.blocks):
                while self.hidden.pop() != "head":
                    pass
            if self.hidden or tag in self.skip or tag == "blockquote" or self._marked(attrs):
                self.hidden.append(tag)
            elif tag in self.blocks:
                self.parts.append("\n")

        def handle_startendtag(self, tag, attrs):
            self.handle_starttag(tag, attrs)

        def handle_endtag(self, tag):
            if tag in self.void:
                return
            if tag in self.hidden:
                # Mail often leaves inner tags open. The outer one ends them.
                while self.hidden.pop() != tag:
                    pass
            elif not self.hidden and tag in self.blocks:
                self.parts.append("\n")

        @staticmethod
        def _marked(attrs):
            blob = " ".join(
                value or "" for key, value in attrs if key.lower() in ("class", "id")
            ).lower()
            # Gmail marks the copied thread this way instead of a blockquote.
            return "gmail_quote" in blob or "gmail_attr" in blob

    parser = Plain()
    for start in range(0, len(raw), 4096):
        parser.feed(raw[start:start + 4096])
        if parser.kept > TEXT:
            break
    else:
        parser.close()
    lines = [" ".join(line.split()) for line in "".join(parser.parts).splitlines()]
    return re.sub(r"\n{3,}", "\n\n", "\n".join(lines).strip())


def top_uid(data):
    depth = 0
    for match in re.finditer(rb"[()]|(?<=[ (])UID ([0-9]+)(?=[ )])", data, re.IGNORECASE):
        token = match.group(0)
        if token == b"(":
            depth += 1
        elif token == b")":
            depth -= 1
        elif depth == 1:
            return int(match.group(1))
    return None


class Email:
    """A secret address that only its owner knows, on a mailbox they own.

    From is easy to forge, so a message must also be addressed to the secret
    tag. Mail that the provider itself marked as failing is refused.
    """
    pause, fetches, batch = 15, 3, 10
    known = {
        "gmail.com": ("imap.gmail.com", "smtp.gmail.com"),
        "googlemail.com": ("imap.gmail.com", "smtp.gmail.com"),
        "icloud.com": ("imap.mail.me.com", "smtp.mail.me.com"),
        "me.com": ("imap.mail.me.com", "smtp.mail.me.com"),
        "mac.com": ("imap.mail.me.com", "smtp.mail.me.com"),
        "fastmail.com": ("imap.fastmail.com", "smtp.fastmail.com"),
        "fastmail.fm": ("imap.fastmail.com", "smtp.fastmail.com"),
    }

    def __init__(self, setup):
        # Only a missing or non-string person takes priority over a bad secret.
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
        self.validity, self.after, self.misses, self.ready = None, 0, {}, {}
        self.box, self.out = None, None
        raw = setup.get("cursor")
        if raw:
            first, sep, uid = str(raw).partition(":")
            self.validity = int(first) if sep else None
            self.after = int(uid if sep else first)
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

    def open(self):
        self.leave(self.inbox())
        self.box = None
        server = self.outgoing()
        self.out = None
        try:
            server.quit()
        except (smtplib.SMTPException, OSError):
            server.close()
        return dict(name=self.tagged, link=f"mailto:{quote(self.tagged, safe='@+')}?subject=Spool",
                    chat=self.me)

    def position(self):
        return str(self.after) if self.validity is None else f"{self.validity}:{self.after}"

    @staticmethod
    def generation(box, name):
        _kind, data = box.response(name)
        for item in reversed(data or []):
            try:
                value = int(item.split()[0] if isinstance(item, (bytes, str)) else item)
                # UIDVALIDITY and UIDNEXT are nonzero unsigned 32-bit numbers.
                if not 0 < value < 2 ** 32:
                    raise Trouble("offline")
                return value
            except (IndexError, TypeError, ValueError):
                continue
        raise Trouble("offline")

    def sync(self, box):
        validity, nxt = self.generation(box, "UIDVALIDITY"), self.generation(box, "UIDNEXT")
        changed = self.validity != validity
        if self.validity not in (None, validity):
            # The mailbox was rebuilt. Those UIDs belong to another life, so
            # everything already in it is in the past.
            self.after = max(0, nxt - 1)
            self.misses.clear()
            self.ready.clear()
        self.validity = validity
        return changed, nxt

    # One FETCH command and its parts, or offline.
    @staticmethod
    def fetch_parts(box, *args):
        try:
            status, parts = box.uid("FETCH", *args)
        except (imaplib.IMAP4.error, OSError):
            raise Trouble("offline") from None
        if status != "OK":
            raise Trouble("offline")
        return list(parts or ())

    def fetch(self, box, uid):
        items = self.fetch_parts(box, str(uid), "(BODY.PEEK[]<0.262144>)")
        return next((part[1] for part in items if isinstance(part, tuple) and len(part) > 1), None)

    def fetch_many(self, box, uids):
        if len(uids) == 1:
            return {uids[0]: self.fetch(box, uids[0])}
        items = self.fetch_parts(box, ",".join(map(str, uids)), "(UID BODY.PEEK[]<0.262144>)")
        found = {}
        for i, part in enumerate(items):
            if not isinstance(part, tuple) or len(part) <= 1:
                continue
            head = part[0]
            if isinstance(head, str):
                head = head.encode()
            if not isinstance(head, bytes):
                raise Trouble("offline")
            data = head
            if i + 1 < len(items):
                tail = items[i + 1]
                if isinstance(tail, str):
                    tail = tail.encode()
                if isinstance(tail, bytes):
                    data += tail
            number = top_uid(data)
            if number is None:
                raise Trouble("offline")
            found[number] = part[1]
        return {uid: found.get(uid) for uid in uids}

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
                "SEARCH", None, "UID", f"{self.after + 1}:*", "TO", f'"{self.tagged}"'
            )
            # An empty search returns b"". A missing result must not move the cursor.
            if status != "OK" or not found or found[0] is None:
                raise Trouble("offline")
            try:
                uids = sorted(int(n) for n in found[0].split())
            except (AttributeError, TypeError, ValueError):
                raise Trouble("offline") from None
            if uids and uids[0] < 1:
                raise Trouble("offline")
            waiting = [uid for uid in uids if uid > self.after]
            hole = False
            for start in range(0, len(waiting), self.batch):
                group = waiting[start:start + self.batch]
                missing = [uid for uid in group if uid not in self.ready]
                if missing:
                    for uid, raw in self.fetch_many(box, missing).items():
                        if raw is not None:
                            self.ready[uid] = raw
                for uid in group:
                    if uid <= self.after:
                        continue
                    raw = self.ready.get(uid)
                    if raw is None:
                        # A hole has to be tried again. One that never arrives must
                        # not hold back every later letter.
                        self.misses[uid] = self.misses.get(uid, 0) + 1
                        if self.misses[uid] < self.fetches:
                            hole = True
                            break
                    self.misses.pop(uid, None)
                    self.after = uid
                    row = self.parse(raw) if raw is not None else None
                    self.ready.pop(uid, None)
                    yield dict(row or dict(event="cursor"), cursor=self.position())
                if hole:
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

    def rejected(self, m):
        to = [a.lower() for _, a in getaddresses([str(v) for v in m.get_all("To", [])])]
        sender = [a.lower() for _, a in getaddresses([str(v) for v in m.get_all("From", [])])]
        # The provider writes the first one. Later ones came with the mail.
        verdict = str(m.get("Authentication-Results", "")).lower()
        failed = bool(re.search(r"\bdmarc\s*=\s*fail\b", verdict))
        automatic = any(
            str(v or "no").lower() != "no" for v in m.get_all("Auto-Submitted", [])
        ) or bool(m.get_all("X-Spool"))
        return sender != [self.me] or self.tagged not in to or failed or automatic

    def parse(self, raw):
        try:
            if len(raw) > TEXT:
                end = re.search(rb"(?:\r\n|\r|\n)(?:\r\n|\r|\n)", raw)
                if end is not None:
                    probe = email.message_from_bytes(
                        raw[:end.end()], policy=email.policy.default)
                    if self.rejected(probe):
                        return None
            m = email.message_from_bytes(raw, policy=email.policy.default)
            if self.rejected(m):
                return None
            at = int(parsedate_to_datetime(str(m["Date"])).timestamp())
            text = ""
            if (part := m.get_body(("plain", "html"))) is not None:
                text = part.get_content()
                if part.get_content_subtype() == "html":
                    text = html_text(text)
            subject, key = str(m["Subject"] or "Spool"), str(m["Message-ID"] or "")
        except STRANGE + (LookupError, OverflowError, RuntimeError, AssertionError):
            return None
        if key:
            # An empty body still needs the full subject below.
            self.subjects[key] = re.sub(r"[\r\n]+", " ", subject)[:200]
            if len(self.subjects) > 64:
                self.subjects.pop(next(iter(self.subjects)))
        text = self.fresh(text)
        # Nobody wrote the subject of a reply. Without any words the engine says so.
        if not text and not m["In-Reply-To"] and not subject.lower().startswith("re:"):
            text = subject
        return dict(id=key, sender=self.me, chat=self.me, at=at, text=text)

    @staticmethod
    def fresh(text):
        """Only what was just written, without the quoted thread or signature."""
        kept, start, end = [], 0, len(text)
        left = TEXT + 1
        stop = (">", "Sent from my ")
        while start < end and left > 0:
            # A whole quoted thread can be one line. Stop before looking for its end,
            # unless it stands first. Some put the answer below what they quote.
            quoted = text.startswith(">", start)
            if text.startswith(stop, start) and (kept or not quoted):
                break
            cut = text.find("\n", start)
            if cut < 0:
                cut = end
            if quoted:
                start = cut + 1
                continue
            if cut - start > left:
                head = text[start:min(cut, start + 16)]
                if ("\r" not in head
                        and not head.startswith(("On ", "-"))
                        and not head[:1].isspace()):
                    piece = text[start:start + left]
                    if "\r" not in piece:
                        kept.append(piece)
                        break
            line = text[start:cut]
            if "\r" in line:
                line = line.replace("\r", "")
                if line.startswith(stop) and (kept or not line.startswith(">")):
                    break
            # Mail apps wrap a long "On ... wrote:" onto a second line.
            intro, below = line.startswith("On "), cut + 1
            if intro:
                intro = line.rstrip().endswith("wrote:")
                if not intro and cut < end:
                    more = text.find("\n", cut + 1)
                    if more < 0:
                        more = end
                    intro = text[cut + 1:more].replace("\r", "").rstrip().endswith("wrote:")
                    below = more + 1
            if not kept and (line.startswith(">") or intro and text[below:below + 9].lstrip().startswith(">")):
                start = below
                continue
            # Outlook and some phones copy the thread unmarked below this line.
            copied = re.fullmatch(r"\s*-{2,} ?original message ?-{2,}\s*", line, re.IGNORECASE)
            if line.rstrip() == "--" or intro or copied:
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
            self.out.close()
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
                server.close()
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
        subject = self.subjects.get(reply, "Spool")
        if reply and not subject.lower().startswith("re:"):
            subject = "Re: " + subject
        m["Subject"], m["To"] = subject, chat
        m["From"], m["Reply-To"] = f"Spool <{self.me}>", f"Spool <{self.tagged}>"
        letter_id = make_msgid("spool", self.me.partition("@")[2])
        # These stop this program, and other automatic ones, from answering.
        m["Message-ID"], m["X-Spool"], m["Auto-Submitted"] = letter_id, "1", "auto-replied"
        if reply and re.fullmatch(r"<[!-;=?-~]{3,250}>", reply):
            m["In-Reply-To"] = m["References"] = reply
        m.set_content(text)
        return m

    def send(self, chat, text, reply):
        if not isinstance(chat, str) or chat.lower() != self.me:
            raise ValueError("bad recipient")
        letter, server = self.letter(chat, text, reply), self.outgoing()
        try:
            server.send_message(letter)
        except BaseException as e:
            server.close()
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
    """Whether a reply arrived. None if there was none, or if nobody can know."""
    if "ack" in row:
        confirm = getattr(link, "confirm", None)
        if confirm:
            confirm(row["ack"])
        return None
    text = row.get("text")
    for attempt in range(3):
        try:
            if row.get("typing"):
                link.typing(row["chat"])
                return None
            row["at"] = link.send(row["chat"], text, row.get("reply") or "")
            return True
        except Trouble as e:
            # Sending twice is worse than not sending, so only a service
            # that said "later" is asked again.
            state = str(e)
            if row.get("typing"):
                return None
            if state != "slow_down" or attempt == 2:
                say(event="trouble", state=state)
                return False
            if ended.wait(e.wait):
                return None
            # Parts that already arrived are not sent again.
            text = e.rest or text
        except STRANGE:
            if row.get("typing"):
                return None
            say(event="trouble", state="unexpected_reply")
            return False
    return None


def serve(setup):
    link = SERVICES[setup["service"]](setup)
    outbox, ended = queue.Queue(), threading.Event()
    opened, failed = threading.Event(), False
    # Which way does not work right now, and what it said when it opened.
    down, about = set(), {}

    def works(way):
        # Without this somebody would read of an old trouble until the next start.
        if way in down:
            down.discard(way)
            if not down:
                # The chat was greeted already.
                say(event="ready", **dict(about, chat=None))

    def listen():
        for line in sys.stdin:
            try:
                row = json.loads(line)
            except ValueError:
                # The engine died while writing this. Read on to the end, or
                # this would keep polling with nobody left to hear it.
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
            arrived = deliver(link, row, ended)
            if arrived:
                works("send")
                if "notice" in row:
                    # Without this the engine says it again later. An older one knows no time.
                    when = dict(at=row["at"]) if row["at"] and row.get("stamp") else {}
                    say(event="arrived", notice=row["notice"], **when)
            elif arrived is False:
                down.add("send")

    if not setup.get("check"):
        poster = threading.Thread(target=post, daemon=True)
        poster.start()
        threading.Thread(target=listen, daemon=True).start()
    tried = False
    # Input that ends early still gets one attempt to open and deliver it.
    try:
        while not (tried and ended.is_set()):
            try:
                tried = True
                if not opened.is_set():
                    about.update(link.open())
                    down.discard("read")
                    say(event="ready", **about)
                    if setup.get("check"):
                        return
                    opened.set()
                for row in link.read():
                    if row.get("event") == "cursor":
                        say(event="cursor", cursor=row["cursor"])
                    else:
                        say(event="message", **dict(row, text=row["text"][:TEXT]))
                works("read")
                ended.wait(link.pause)
            except Trouble as e:
                say(event="trouble", state=str(e))
                down.add("read")
                if setup.get("check") or str(e) in ("bad_secret", "bad_person"):
                    return
                ended.wait(e.wait)
            except STRANGE:
                say(event="trouble", state="unexpected_reply")
                down.add("read")
                if setup.get("check"):
                    return
                ended.wait(30)
    finally:
        if not opened.is_set():
            failed = True
            opened.set()
    if not failed:
        poster.join(10)


def main():
    try:
        try:
            setup = json.loads(sys.stdin.readline())
        except ValueError:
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
