#!/usr/bin/env python3
"""Carry private messages between one chat service and the local engine.

The engine decides who may speak and what a message does. This only moves
text. It reads one JSON setup line on stdin, then one JSON line for each
reply. It writes one JSON line for each message or change of state. A secret
arrives on stdin alone, and no service error text is ever passed on.
"""
import email
import email.policy
from email.message import EmailMessage
from email.utils import getaddresses, make_msgid, parsedate_to_datetime
import http.client
import imaplib
import json
import os
import queue
import re
import smtplib
import ssl
import sys
import threading
import time
from urllib.parse import quote, urlencode

LIMIT = 4 * 1024 * 1024
TEXT = 8192
AGENT = "DiscordBot (https://github.com/ashlrai/spool, 1)"
# The service answered in a shape this does not know.
STRANGE = (KeyError, TypeError, ValueError, AttributeError, IndexError)


class Trouble(Exception):
    """A state from a closed vocabulary. `wait` is how long to hold off."""

    def __init__(self, state, wait=15):
        super().__init__(state)
        self.wait = wait


def say(**row):
    print(json.dumps(row), flush=True)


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


def call(host, method, path, headers, body=None, timeout=20):
    """One request to a fixed HTTPS host. Redirects are never followed."""
    conn = http.client.HTTPSConnection(host, 443, timeout=timeout, context=trust())
    try:
        payload = None
        if body is not None:
            payload = json.dumps(body).encode()
            headers = dict(headers, **{"Content-Type": "application/json; charset=utf-8"})
        conn.request(method, path, payload, headers)
        response = conn.getresponse()
        raw = response.read(LIMIT + 1)
        status, retry = response.status, response.getheader("Retry-After")
    except (OSError, http.client.HTTPException):
        raise Trouble("offline") from None
    finally:
        conn.close()
    if status == 429:
        try:
            wait = min(300, max(1, float(retry or 30)))
        except ValueError:
            wait = 30
        raise Trouble("slow_down", wait)
    if status >= 500 or len(raw) > LIMIT:
        raise Trouble("offline")
    try:
        data = json.loads(raw) if raw else {}
    except ValueError:
        raise Trouble("offline") from None
    return status, data


def pieces(text, size):
    """Split a long reply where a reader would."""
    text = text.strip()
    while len(text) > size:
        cut = max(text.rfind("\n", size // 2, size), text.rfind(" ", size // 2, size))
        cut = cut if cut > 0 else size
        yield text[:cut].rstrip()
        text = text[cut:].lstrip()
    if text:
        yield text


class Telegram:
    host, pause = "api.telegram.org", 0

    def __init__(self, setup):
        self.token = setup["secret"]
        if not re.fullmatch(r"[0-9]{5,20}:[A-Za-z0-9_-]{20,100}", self.token):
            raise Trouble("bad_secret")
        self.after = int(setup.get("cursor") or 0)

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
        for row in self.api("getUpdates", offset=self.after, timeout=25,
                            allowed_updates=["message"]):
            self.after = max(self.after, row["update_id"] + 1)
            m = row.get("message") or {}
            who, chat = m.get("from") or {}, m.get("chat") or {}
            # A group has other readers. Only a private chat is one person.
            if chat.get("type") == "private" and not who.get("is_bot") and m.get("text"):
                yield dict(id=str(row["update_id"]), sender=str(who["id"]), chat=str(chat["id"]),
                           at=m["date"], text=m["text"], cursor=str(self.after))

    def send(self, chat, text, _reply):
        for part in pieces(text, 4000):
            self.api("sendMessage", chat_id=int(chat), text=part,
                     link_preview_options={"is_disabled": True})

    def typing(self, chat):
        self.api("sendChatAction", chat_id=int(chat), action="typing")


class Discord:
    host, pause = "discord.com", 3
    epoch = 1420070400000

    def __init__(self, setup):
        self.person, token = setup["person"], setup["secret"]
        if not re.fullmatch(r"[A-Za-z0-9._-]{40,120}", token):
            raise Trouble("bad_secret")
        if not re.fullmatch(r"[0-9]{16,20}", self.person):
            raise Trouble("bad_person")
        self.headers = {"Authorization": "Bot " + token, "User-Agent": AGENT}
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

    def open(self):
        app = self.api("GET", "/applications/@me")
        say(event="invite", link="https://discord.com/oauth2/authorize?" + urlencode(
            dict(client_id=app["id"], scope="bot", permissions=0)))
        me = self.api("GET", "/users/@me")
        self.room = self.api("POST", "/users/@me/channels", {"recipient_id": self.person})["id"]
        return dict(name=me["username"], link="https://discord.com/channels/@me/" + self.room,
                    chat=self.room)

    def read(self):
        rows = self.api("GET", f"/channels/{self.room}/messages?after={self.after}&limit=50")
        for m in sorted(rows, key=lambda m: int(m["id"])):
            self.after = max(self.after, int(m["id"]))
            if m["author"]["id"] == self.person and m.get("content"):
                yield dict(id=m["id"], sender=self.person, chat=self.room,
                           at=((int(m["id"]) >> 22) + self.epoch) // 1000,
                           text=m["content"], cursor=str(self.after))

    def send(self, chat, text, _reply):
        for part in pieces(text, 1900):
            self.api("POST", f"/channels/{chat}/messages",
                     dict(content=part, allowed_mentions={"parse": []}, flags=4))

    def typing(self, chat):
        self.api("POST", f"/channels/{chat}/typing", {})


class Slack:
    host, pause = "slack.com", 3
    states = {"invalid_auth": "bad_secret", "token_revoked": "bad_secret",
              "account_inactive": "bad_secret", "not_authed": "bad_secret",
              "missing_scope": "missing_scope", "user_not_found": "bad_person",
              "channel_not_found": "cannot_reach_you", "ratelimited": "slow_down"}

    def __init__(self, setup):
        self.person, token = setup["person"], setup["secret"]
        if not re.fullmatch(r"xoxb-[A-Za-z0-9-]{20,200}", token):
            raise Trouble("bad_secret")
        if not re.fullmatch(r"[UW][A-Z0-9]{7,23}", self.person):
            raise Trouble("bad_person")
        self.headers = {"Authorization": "Bearer " + token}
        self.after = setup.get("cursor") or f"{int(time.time()) - 600}.000000"

    def api(self, method, get=False, **params):
        path = "/api/" + method
        if get:
            _, data = call(self.host, "GET", path + "?" + urlencode(params), self.headers)
        else:
            _, data = call(self.host, "POST", path, self.headers, params)
        if data.get("ok") is not True:
            raise Trouble(self.states.get(data.get("error"), "refused"))
        return data

    def open(self):
        me = self.api("auth.test")
        self.room = self.api("conversations.open", users=self.person)["channel"]["id"]
        link = "https://slack.com/app_redirect?" + urlencode(
            dict(team=me["team_id"], channel=self.room))
        return dict(name=me["user"], chat=self.room, link=link)

    def read(self):
        data = self.api("conversations.history", get=True, channel=self.room,
                        oldest=self.after, limit=50)
        for m in sorted(data["messages"], key=lambda m: float(m["ts"])):
            if float(m["ts"]) <= float(self.after):
                continue
            self.after = m["ts"]
            if m.get("user") == self.person and not m.get("subtype") and m.get("text"):
                # Slack escapes exactly these three.
                text = m["text"].replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
                yield dict(id=m["ts"], sender=self.person, chat=self.room,
                           at=int(float(m["ts"])), text=text, cursor=self.after)

    def send(self, chat, text, _reply):
        for part in pieces(text, 3500):
            part = part.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
            self.api("chat.postMessage", channel=chat, text=part, mrkdwn=False,
                     unfurl_links=False, unfurl_media=False)

    def typing(self, _chat):
        pass


class Email:
    """A secret address that only its owner knows, on a mailbox they own.

    From is easy to forge, so a message must also be addressed to the secret
    tag. Mail that the provider itself marked as failing is refused.
    """
    pause = 15
    known = {
        "gmail.com": ("imap.gmail.com", "smtp.gmail.com"),
        "googlemail.com": ("imap.gmail.com", "smtp.gmail.com"),
        "icloud.com": ("imap.mail.me.com", "smtp.mail.me.com"),
        "me.com": ("imap.mail.me.com", "smtp.mail.me.com"),
        "fastmail.com": ("imap.fastmail.com", "smtp.fastmail.com"),
    }

    def __init__(self, setup):
        self.me, self.secret = setup["person"].lower(), setup["secret"].replace(" ", "")
        if not re.fullmatch(r"[a-z0-9._%-]{1,64}@[a-z0-9-]+(\.[a-z0-9-]+)+", self.me):
            raise Trouble("bad_person")
        name, domain = self.me.split("@")
        hosts = self.known.get(domain, (None, None))
        self.imap, self.smtp = setup.get("imap") or hosts[0], setup.get("smtp") or hosts[1]
        if not self.imap or not self.smtp:
            raise Trouble("unknown_mail_server")
        self.tagged = f"{name}+spool-{setup['tag'].lower()}@{domain}"
        self.after = int(setup.get("cursor") or 0)
        self.subjects = {}

    def inbox(self):
        box = None
        try:
            box = imaplib.IMAP4_SSL(self.imap, 993, ssl_context=trust(),
                                    timeout=20)
            box.login(self.me, self.secret)
            # Read only: a note to Spool must not change what is unread.
            box.select("INBOX", readonly=True)
            return box
        except imaplib.IMAP4.error:
            if box:
                self.leave(box)
            raise Trouble("bad_secret", 300) from None
        except OSError:
            raise Trouble("offline") from None

    @staticmethod
    def leave(box):
        try:
            box.logout()
        except (imaplib.IMAP4.error, OSError):
            pass

    def open(self):
        self.leave(self.inbox())
        self.outgoing().quit()
        return dict(name=self.tagged, link=f"mailto:{quote(self.tagged, safe='@+')}?subject=Spool",
                    chat=self.me)

    def read(self):
        box = self.inbox()
        try:
            since = time.strftime("%d-%b-%Y", time.gmtime(time.time() - 86400))
            _, found = box.uid("SEARCH", None, "SINCE", since, "TO", f'"{self.tagged}"')
            for uid in sorted(int(n) for n in (found[0] or b"").split()):
                if uid <= self.after:
                    continue
                _, parts = box.uid("FETCH", str(uid), "(BODY.PEEK[]<0.262144>)")
                self.after = uid
                raw = next((p[1] for p in parts if isinstance(p, tuple)), None)
                row = self.parse(raw) if raw else None
                if row:
                    yield dict(row, cursor=str(uid))
        except (imaplib.IMAP4.error, OSError):
            raise Trouble("offline") from None
        finally:
            self.leave(box)

    def parse(self, raw):
        m = email.message_from_bytes(raw, policy=email.policy.default)
        try:
            to = [a.lower() for _, a in getaddresses([str(v) for v in m.get_all("To", [])])]
            sender = [a.lower() for _, a in getaddresses([str(v) for v in m.get_all("From", [])])]
            at = int(parsedate_to_datetime(str(m["Date"])).timestamp())
            part = m.get_body(("plain",))
            text = part.get_content() if part else ""
            subject, key = str(m["Subject"] or "Spool"), str(m["Message-ID"] or "")
            # The provider writes the first one. Later ones came with the mail.
            verdict = str(next(iter(m.get_all("Authentication-Results", [])), "")).lower()
            automatic = str(m["Auto-Submitted"] or "no").lower() != "no" or m["X-Spool"]
        except STRANGE + (LookupError,):
            return None
        if sender != [self.me] or self.tagged not in to or "dmarc=fail" in verdict or automatic:
            return None
        self.subjects[key] = subject
        if len(self.subjects) > 64:
            self.subjects.pop(next(iter(self.subjects)))
        return dict(id=key, sender=self.me, chat=self.me, at=at,
                    text=self.fresh(text) or subject)

    @staticmethod
    def fresh(text):
        """Only what was just written, without the quoted thread or signature."""
        lines, kept = text.replace("\r", "").split("\n"), []
        for n, line in enumerate(lines):
            # Mail apps wrap a long "On ... wrote:" onto a second line.
            intro = line.startswith("On ") and any(
                part.rstrip().endswith("wrote:") for part in lines[n:n + 2])
            if line.startswith((">", "Sent from my ")) or line.rstrip() == "--" or intro:
                break
            kept.append(line)
        return "\n".join(kept).strip()

    def outgoing(self):
        try:
            context = trust()
            if self.smtp == "smtp.mail.me.com":
                server = smtplib.SMTP(self.smtp, 587, timeout=20)
                server.starttls(context=context)
            else:
                server = smtplib.SMTP_SSL(self.smtp, 465, timeout=20, context=context)
            server.login(self.me, self.secret)
            return server
        except smtplib.SMTPAuthenticationError:
            raise Trouble("bad_secret", 300) from None
        except (smtplib.SMTPException, OSError):
            raise Trouble("offline") from None

    def letter(self, chat, text, reply):
        m = EmailMessage()
        subject = re.sub(r"[\r\n]+", " ", self.subjects.get(reply, "Spool"))[:200]
        if reply and not subject.lower().startswith("re:"):
            subject = "Re: " + subject
        m["Subject"], m["To"] = subject, chat
        m["From"], m["Reply-To"] = f"Spool <{self.me}>", f"Spool <{self.tagged}>"
        # These stop this program, and other automatic ones, from answering.
        m["Message-ID"], m["X-Spool"], m["Auto-Submitted"] = make_msgid("spool"), "1", "auto-replied"
        if reply in self.subjects and re.fullmatch(r"<[!-;=?-~]{3,250}>", reply):
            m["In-Reply-To"] = m["References"] = reply
        m.set_content(text)
        return m

    def send(self, chat, text, reply):
        letter, server = self.letter(chat, text, reply), self.outgoing()
        try:
            server.send_message(letter)
        except (smtplib.SMTPException, OSError):
            raise Trouble("offline") from None
        finally:
            server.close()

    def typing(self, _chat):
        pass


SERVICES = dict(telegram=Telegram, discord=Discord, slack=Slack, email=Email)


def deliver(link, row, ended):
    for _ in range(3):
        try:
            if row.get("typing"):
                return link.typing(row["chat"])
            return link.send(row["chat"], row["text"], row.get("reply") or "")
        except Trouble as e:
            # Sending twice is worse than not sending, so only a service
            # that said "later" is asked again.
            if str(e) != "slow_down" or row.get("typing"):
                return None
            ended.wait(e.wait)
        except STRANGE:
            return None
    return None


def serve(setup):
    link = SERVICES[setup["service"]](setup)
    outbox, ended = queue.Queue(), threading.Event()

    def listen():
        for line in sys.stdin:
            outbox.put(json.loads(line))
        # The engine closed this. Finish what it asked for, then leave at once.
        # A poll left open would block the next run from reading this bot.
        ended.set()
        outbox.put(None)
        poster.join(10)
        os._exit(0)

    def post():
        # Its own thread, so a reply never waits for the next poll to end.
        while (row := outbox.get()) is not None:
            deliver(link, row, ended)

    ready = False
    while not ended.is_set():
        try:
            if not ready:
                about = link.open()
                say(event="ready", **about)
                if setup.get("check"):
                    return
                poster = threading.Thread(target=post, daemon=True)
                poster.start()
                threading.Thread(target=listen, daemon=True).start()
                ready = True
            for row in link.read():
                say(event="message", **dict(row, text=row["text"][:TEXT]))
            ended.wait(link.pause)
        except Trouble as e:
            say(event="trouble", state=str(e))
            if setup.get("check") or str(e) in ("bad_secret", "bad_person"):
                return
            ended.wait(e.wait)
        except STRANGE:
            say(event="trouble", state="unexpected_reply")
            if setup.get("check"):
                return
            ended.wait(30)


def main():
    try:
        serve(json.loads(sys.stdin.readline()))
    except Trouble as e:
        say(event="trouble", state=str(e))
    except (BrokenPipeError, KeyboardInterrupt):
        pass


if __name__ == "__main__":
    main()
