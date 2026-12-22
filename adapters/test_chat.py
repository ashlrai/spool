"""Offline tests of the chat adapter against recorded service shapes."""
import json
import re
import time
import unittest
from email.message import EmailMessage
from email.utils import format_datetime
from datetime import datetime, timezone
from unittest.mock import patch

import chat

TELEGRAM = dict(service="telegram", secret="12345678:" + "a" * 35)
DISCORD = dict(service="discord", secret="x" * 60, person="123456789012345678")
SLACK = dict(service="slack", secret="xoxb-" + "1" * 30, person="U00000001")
EMAIL = dict(service="email", secret="abcd efgh ijkl mnop", person="Me@Gmail.com", tag="AB12cd34ef56")


class Wire:
    """Stands in for HTTPS. Records each request and gives one reply."""

    def __init__(self, *replies):
        self.replies, self.sent = list(replies), []

    def __call__(self, host, _port, timeout, context):
        assert context.check_hostname
        self.host = host
        return self

    def request(self, method, path, body, headers):
        self.sent.append((self.host, method, path, json.loads(body) if body else None, headers))

    def getresponse(self):
        self.status, self.body, self.headers = (self.replies.pop(0) + ({},))[:3]
        return self

    def read(self, _limit):
        return self.body if isinstance(self.body, bytes) else json.dumps(self.body).encode()

    def getheader(self, name):
        return self.headers.get(name)

    def close(self):
        pass


def through(*replies):
    wire = Wire(*replies)
    return wire, patch.object(chat.http.client, "HTTPSConnection", wire)


class ChatTests(unittest.TestCase):
    def trouble(self, state, work):
        with self.assertRaises(chat.Trouble) as caught:
            work()
        self.assertEqual(str(caught.exception), state)
        return caught.exception

    def test_telegram_reads_one_person_and_never_a_group(self):
        def update(n, kind="private", **more):
            return dict(update_id=n, message=dict(
                {"from": dict(id=7, is_bot=False), "chat": dict(id=70, type=kind),
                 "date": 1000, "text": f"m{n}"}, **more))
        rows = [update(5), update(6, "supergroup"), update(7, text=None), dict(update_id=8)]
        wire, on = through((200, dict(ok=True, result=rows)), (200, dict(ok=True, result=[])),
                           (200, dict(ok=True, result={})))
        bot = chat.Telegram(TELEGRAM)
        with on:
            got = list(bot.read())
            self.assertEqual([(m["text"], m["sender"], m["chat"], m["cursor"]) for m in got],
                             [("m5", "7", "70", "6")])
            list(bot.read())
            # Everything seen is confirmed, including what was skipped.
            self.assertEqual(wire.sent[1][3]["offset"], 9)
            bot.send("70", "hi", "")
        self.assertEqual({row[0] for row in wire.sent}, {"api.telegram.org"})
        self.assertEqual(wire.sent[2][3]["text"], "hi")

    def test_discord_and_slack_read_only_their_owner(self):
        now = int(time.time())
        snow = ((now * 1000 - chat.Discord.epoch) << 22)
        rows = [dict(id=str(snow + 2), content="second", author=dict(id=DISCORD["person"])),
                dict(id=str(snow + 1), content="first", author=dict(id=DISCORD["person"])),
                dict(id=str(snow + 3), content="my own reply", author=dict(id="999"))]
        wire, on = through((200, rows), (200, {}))
        bot = chat.Discord(DISCORD)
        bot.room = "55"
        with on:
            got = list(bot.read())
            self.assertEqual([m["text"] for m in got], ["first", "second"])
            self.assertEqual(got[0]["at"], now)
            self.assertEqual(bot.after, snow + 3)
            bot.send("55", "@everyone hi", "")
        self.assertEqual(wire.sent[1][3]["allowed_mentions"], {"parse": []})
        self.assertTrue(wire.sent[0][4]["Authorization"].startswith("Bot "))

        ts = f"{now}.000100"
        rows = [dict(ts=ts, user=SLACK["person"], text="a &lt;b&gt; &amp;amp;"),
                dict(ts=f"{now}.000200", user="U99999999", text="bot"),
                dict(ts=f"{now}.000300", user=SLACK["person"], subtype="channel_join", text="x")]
        wire, on = through((200, dict(ok=True, messages=rows)), (200, dict(ok=True)))
        bot = chat.Slack(SLACK)
        bot.room = "D1"
        with on:
            self.assertEqual([m["text"] for m in bot.read()], ["a <b> &amp;"])
            bot.send("D1", "<!channel> & <b>", "")
        sent = wire.sent[1][3]
        self.assertEqual(sent["text"], "&lt;!channel&gt; &amp; &lt;b&gt;")
        self.assertIs(sent["mrkdwn"], False)

    def test_failures_are_a_closed_list_and_carry_no_service_text(self):
        bot = chat.Telegram(TELEGRAM)
        for status, body, state in [(401, {}, "bad_secret"), (409, {}, "used_elsewhere"),
                                    (403, {}, "blocked"), (500, {}, "offline"),
                                    (200, dict(ok=False, description="PRIVATE"), "refused"),
                                    (200, b"<html>", "offline")]:
            _, on = through((status, body))
            with on:
                self.trouble(state, lambda: bot.api("getMe"))
        _, on = through((429, {}, {"Retry-After": "7"}))
        with on:
            self.assertEqual(self.trouble("slow_down", lambda: bot.api("getMe")).wait, 7)
        # A redirect is an answer, not a place to send the token.
        wire, on = through((302, {}, {"Location": "https://evil.example"}))
        with on:
            self.trouble("refused", lambda: bot.api("getMe"))
        self.assertEqual(len(wire.sent), 1)
        for kind, setup in [(chat.Telegram, dict(TELEGRAM, secret="a/../b")),
                            (chat.Discord, dict(DISCORD, secret="x\r\nHost: y")),
                            (chat.Slack, dict(SLACK, secret="xoxp-" + "1" * 30))]:
            self.trouble("bad_secret", lambda: kind(setup))
        self.trouble("bad_person", lambda: chat.Discord(dict(DISCORD, person="mason")))
        self.trouble("unknown_mail_server",
                     lambda: chat.Email(dict(EMAIL, person="me@example.test")))

    def letter(self, box, **changes):
        m = EmailMessage()
        rows = {"From": "Me <me@gmail.com>", "To": box.tagged, "Subject": "Spool",
                "Date": format_datetime(datetime.now(timezone.utc)), "Message-ID": "<a1@mail>"}
        body = changes.pop("body", "status\n")
        for key, value in {**rows, **{k.replace("_", "-"): v for k, v in changes.items()}}.items():
            m[key] = value
        m.set_content(body)
        return bytes(m)

    def test_mail_needs_the_secret_address_and_the_owner(self):
        box = chat.Email(EMAIL)
        self.assertEqual(box.tagged, "me+spool-ab12cd34ef56@gmail.com")
        self.assertEqual(box.parse(self.letter(box))["text"], "status")
        for changes in [dict(To="me@gmail.com"), dict(To="me+spool-000000000000@gmail.com"),
                        dict(From="Me <other@example.com>"), dict(Auto_Submitted="auto-replied"),
                        dict(Authentication_Results="mx.google.com; dmarc=fail (p=NONE)"),
                        dict(X_Spool="1"), dict(Date="soon")]:
            self.assertIsNone(box.parse(self.letter(box, **changes)), changes)
        self.assertIsNone(box.parse(b"\xff\x00 not mail"))
        # With no text, a phone's subject line is the message.
        self.assertEqual(box.parse(self.letter(box, body="", Subject="pause"))["text"], "pause")

    def test_mail_replies_keep_their_thread_and_never_answer_themselves(self):
        box = chat.Email(EMAIL)
        box.parse(self.letter(box, Subject="Fix\tauth"))
        reply = box.letter("me@gmail.com", "Two jobs left.", "<a1@mail>")
        self.assertEqual(reply["In-Reply-To"], "<a1@mail>")
        self.assertTrue(reply["Subject"].startswith("Re: "))
        self.assertIn(box.tagged, reply["Reply-To"])
        reply.replace_header("To", box.tagged)
        self.assertIsNone(box.parse(bytes(reply)))

    def test_only_new_words_count_in_a_reply(self):
        fresh = chat.Email.fresh
        self.assertEqual(fresh("run 4h\n\nOn Mon, Dec 21, 2026 at 9:00 PM Spool\n<me@x> wrote:\n> stop"), "run 4h")
        self.assertEqual(fresh("pause\n--\nMe"), "pause")
        self.assertEqual(fresh("stop\r\n\r\nSent from my iPhone"), "stop")
        self.assertEqual(fresh("On Friday we ship.\nReady?"), "On Friday we ship.\nReady?")

    def test_long_replies_split_where_a_reader_would(self):
        text = "\n".join(f"line {n} " + "word " * 12 for n in range(80))
        for size in (300, 1900):
            parts = list(chat.pieces(text, size))
            self.assertTrue(all(0 < len(p) <= size for p in parts))
            self.assertEqual(re.sub(r"\s+", "", "".join(parts)), re.sub(r"\s+", "", text))
        self.assertEqual(list(chat.pieces("x" * 25, 10)), ["x" * 10, "x" * 10, "x" * 5])
        self.assertEqual(list(chat.pieces("  ", 10)), [])

    def test_a_reply_is_retried_only_when_the_service_said_later(self):
        class Fake:
            def __init__(self, *states):
                self.states, self.tries = list(states), 0

            def send(self, *_):
                self.tries += 1
                if self.states:
                    raise chat.Trouble(self.states.pop(0), 0)

        class Never:
            def wait(self, _):
                pass
        row = dict(chat="1", text="hi")
        for states, tries in [([], 1), (["slow_down"], 2), (["offline"], 1), (["slow_down"] * 9, 3)]:
            fake = Fake(*states)
            chat.deliver(fake, row, Never())
            self.assertEqual(fake.tries, tries, states)


if __name__ == "__main__":
    unittest.main()
