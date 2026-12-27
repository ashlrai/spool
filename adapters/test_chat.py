"""Offline tests of the chat adapter against recorded service shapes."""
import io
import json
import re
import socket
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

    def connect(self):
        pass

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
            # The cursor covers skipped updates too, but Telegram is not told
            # until the engine says it has stored that cursor.
            self.assertEqual([(m["text"], m["sender"], m["chat"], m["cursor"]) for m in got],
                             [("m5", "7", "70", "9")])
            self.assertEqual(len(wire.sent), 1)
            bot.confirm(got[0]["cursor"])
            list(bot.read())
            self.assertEqual(wire.sent[1][3]["offset"], 9)
            bot.send("70", "hi", "")
        self.assertEqual({row[0] for row in wire.sent}, {"api.telegram.org"})
        self.assertEqual(wire.sent[2][3]["text"], "hi")

    def test_telegram_does_not_acknowledge_until_the_engine_stores_it(self):
        def update(n, text="hi"):
            return dict(update_id=n, message=dict(
                **{"from": dict(id=7, is_bot=False), "chat": dict(id=70, type="private"),
                   "date": 1000, "text": text}))
        wire, on = through((200, dict(ok=True, result=[update(5, "one"), update(6, "two")])),
                           (200, dict(ok=True, result=[update(7, "three")])))
        bot = chat.Telegram(TELEGRAM)
        with on, patch.object(bot.gate, "wait"):
            self.assertEqual([m["text"] for m in bot.read()], ["one", "two"])
            self.assertEqual(list(bot.read()), [])
            self.assertEqual(len(wire.sent), 1)
            bot.confirm("6")
            self.assertEqual(list(bot.read()), [])
            self.assertEqual(len(wire.sent), 1)
            chat.deliver(bot, {"ack": "7"}, type("Wait", (), {"wait": lambda *_: None})())
            self.assertEqual([m["text"] for m in bot.read()], ["three"])
            self.assertEqual(wire.sent[-1][3]["offset"], 7)
        # A batch of nothing worth reading still needs a stored cursor.
        wire, on = through((200, dict(ok=True, result=[dict(update_id=9)])),
                           (200, dict(ok=True, result=[])))
        bot = chat.Telegram(dict(TELEGRAM, cursor="8"))
        with on, patch.object(bot.gate, "wait"):
            self.assertEqual(list(bot.read()), [dict(event="cursor", cursor="10")])
            self.assertEqual(list(bot.read()), [])
            self.assertEqual(len(wire.sent), 1)
            bot.confirm("10")
            self.assertEqual(list(bot.read()), [])
            self.assertEqual(wire.sent[-1][3]["offset"], 10)

    def test_telegram_ignores_an_ack_for_a_cursor_it_never_sent(self):
        def update(n, text):
            return dict(update_id=n, message=dict(
                **{"from": dict(id=7, is_bot=False), "chat": dict(id=70, type="private"),
                   "date": 1000, "text": text}))

        wire, on = through((200, dict(ok=True, result=[update(5, "one")])),
                           (200, dict(ok=True, result=[])))
        bot = chat.Telegram(TELEGRAM)
        with on:
            self.assertEqual([m["text"] for m in bot.read()], ["one"])
            bot.confirm("6")
            bot.confirm("100")
            self.assertEqual(list(bot.read()), [])
        self.assertEqual(wire.sent[-1][3]["offset"], 6)

    def test_telegram_skips_duplicate_and_acknowledged_updates(self):
        def update(n):
            return dict(update_id=n, message=dict(
                **{"from": dict(id=7, is_bot=False), "chat": dict(id=70, type="private"),
                   "date": 1000, "text": f"m{n}"}))

        bot = chat.Telegram(dict(TELEGRAM, cursor="6"))
        rows = [update(5), update(6), update(6), dict(update_id=7)]
        with patch.object(bot, "api", return_value=rows):
            got = list(bot.read())
        self.assertEqual([m["text"] for m in got], ["m6"])
        self.assertEqual(got[0]["cursor"], "8")
        self.assertEqual(bot.after, 6)
        bot.confirm("8")
        self.assertEqual(bot.after, 8)

    def test_telegram_negative_cursor_does_not_discard_pending_messages(self):
        for cursor in (-1, "-100"):
            bot = chat.Telegram(dict(TELEGRAM, cursor=cursor))
            row = dict(update_id=5, message={
                "from": dict(id=7, is_bot=False),
                "chat": dict(id=70, type="private"),
                "date": 1000, "text": "status"})
            with patch.object(bot, "api", return_value=[row]) as api:
                self.assertEqual([m["text"] for m in bot.read()], ["status"])
            api.assert_called_once_with("getUpdates", offset=0, timeout=25,
                                        allowed_updates=["message"])

    def test_telegram_boolean_cursors_do_not_discard_pending_messages(self):
        row = dict(update_id=0, message={
            "from": dict(id=7, is_bot=False),
            "chat": dict(id=70, type="private"),
            "date": 1000, "text": "status"})
        for cursor in (True, False):
            bot = chat.Telegram(dict(TELEGRAM, cursor=cursor))
            with patch.object(bot, "api", return_value=[row]) as api:
                got = list(bot.read())
            self.assertEqual([m["text"] for m in got], ["status"])
            api.assert_called_once_with("getUpdates", offset=0, timeout=25,
                                        allowed_updates=["message"])
            self.assertEqual(bot.after, 0)
            bot.confirm(got[0]["cursor"])
            self.assertEqual(bot.after, 1)

    def test_telegram_wakes_once_a_second_while_a_cursor_is_not_stored(self):
        bot = chat.Telegram(TELEGRAM)
        bot.pending = 1
        waits = []
        with patch.object(bot.gate, "wait", side_effect=waits.append), \
             patch.object(bot, "api") as api:
            while sum(waits) < 10:
                self.assertEqual(list(bot.read()), [])
        self.assertEqual(len(waits), 10)
        api.assert_not_called()

    def test_telegram_ignores_boolean_acknowledgments(self):
        bot = chat.Telegram(TELEGRAM)
        bot.pending = 1
        for cursor in (True, False):
            bot.confirm(cursor)
            self.assertEqual(bot.after, 0)
        bot.confirm("1")
        self.assertEqual(bot.after, 1)

    def test_telegram_ignores_an_infinite_acknowledgment(self):
        bot = chat.Telegram(dict(TELEGRAM, cursor="5"))
        bot.pending = 6
        for cursor in (float("inf"), float("-inf")):
            bot.confirm(cursor)
            self.assertEqual(bot.after, 5)
        bot.confirm("6")
        self.assertEqual(bot.after, 6)

    def test_telegram_skips_forwarded_instructions_but_stores_the_cursor(self):
        rows = []
        for n, more in enumerate(({}, {"forward_origin": {"type": "hidden_user"}},
                                   {"forward_date": 900}), 5):
            rows.append(dict(update_id=n, message=dict(
                {"from": dict(id=7, is_bot=False), "chat": dict(id=70, type="private"),
                 "date": 1000, "text": "status" if n == 5 else "stop"}, **more)))
        bot = chat.Telegram(TELEGRAM)
        with patch.object(bot, "api", return_value=rows):
            got = list(bot.read())
        self.assertEqual([m["text"] for m in got], ["status"])
        self.assertEqual(got[0]["cursor"], "8")
        bot.confirm("8")
        self.assertEqual(bot.after, 8)

    def test_telegram_skips_inline_bot_text_but_stores_the_cursor(self):
        rows = []
        for n, more in enumerate(({}, {"via_bot": dict(id=99, is_bot=True)}), 5):
            rows.append(dict(update_id=n, message=dict(
                {"from": dict(id=7, is_bot=False), "chat": dict(id=70, type="private"),
                 "date": 1000, "text": "status" if n == 5 else "stop"}, **more)))
        bot = chat.Telegram(TELEGRAM)
        with patch.object(bot, "api", return_value=rows):
            got = list(bot.read())
        self.assertEqual([m["text"] for m in got], ["status"])
        self.assertEqual(got[0]["cursor"], "7")
        bot.confirm("7")
        self.assertEqual(bot.after, 7)
        with patch.object(bot, "api", return_value=[dict(rows[1], update_id=7)]):
            self.assertEqual(list(bot.read()), [dict(event="cursor", cursor="8")])

    def test_telegram_converts_each_update_once(self):
        def update(n, text=None):
            row = dict(update_id=n)
            if text is not None:
                row["message"] = dict(
                    **{"from": dict(id=7, is_bot=False), "chat": dict(id=70, type="private"),
                       "date": 1000, "text": text})
            return row

        rows = [update(5, "one"), update(6), update(7, "three")]
        calls, real = 0, int

        def counting(value):
            nonlocal calls
            calls += 1
            return real(value)

        wire, on = through((200, dict(ok=True, result=rows)))
        bot = chat.Telegram(TELEGRAM)
        with on, patch.dict(chat.__dict__, int=counting):
            self.assertEqual([m["text"] for m in bot.read()], ["one", "three"])
        self.assertEqual(calls, len(rows))

    def test_telegram_skips_malformed_text_and_waits_for_stored_cursors(self):
        def update(n, text):
            return dict(update_id=n, message={
                "from": dict(id=7, is_bot=False), "chat": dict(id=70, type="private"),
                "date": 1000, "text": text})

        for text in (["bad"], {"bad": "text"}, 1, True):
            with self.subTest(text=text):
                bot = chat.Telegram(dict(TELEGRAM, cursor="5"))
                pages = [[update(5, "first"), update(6, text), update(7, "second")],
                         [update(8, text)], [update(9, "later")]]
                with patch.object(bot, "api", side_effect=pages) as api, patch.object(bot.gate, "wait"):
                    got = list(bot.read())
                    self.assertEqual([m["text"] for m in got], ["first", "second"])
                    self.assertEqual(got[-1]["cursor"], "8")
                    self.assertEqual(bot.after, 5)
                    self.assertEqual(bot.pending, 8)
                    self.assertEqual(list(bot.read()), [])
                    self.assertEqual(api.call_count, 1)
                    bot.confirm("8")
                    self.assertEqual(list(bot.read()), [dict(event="cursor", cursor="9")])
                    self.assertEqual(bot.after, 8)
                    self.assertEqual(bot.pending, 9)
                    self.assertEqual(list(bot.read()), [])
                    self.assertEqual(api.call_count, 2)
                    bot.confirm("9")
                    self.assertEqual([m["text"] for m in bot.read()], ["later"])
                    self.assertEqual(bot.pending, 10)
                self.assertEqual([call.kwargs["offset"] for call in api.call_args_list],
                                 [5, 8, 9])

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

    def test_a_slack_reply_refused_as_rate_limited_is_sent_again(self):
        class Never:
            def wait(self, _):
                pass

        wire, on = through((200, dict(ok=False, error="rate_limited")), (200, dict(ok=True)))
        bot = chat.Slack(SLACK)
        bot.room = "D1"
        with on, patch.object(chat, "say") as said:
            chat.deliver(bot, dict(chat="D1", text="hi"), Never())
        self.assertEqual([row[3]["text"] for row in wire.sent], ["hi", "hi"])
        said.assert_not_called()

    def test_a_slack_member_who_cannot_be_messaged_is_a_bad_person(self):
        for error in ("cannot_dm_bot", "user_disabled"):
            _, on = through((200, dict(ok=True, user="spool", team_id="T1")),
                            (200, dict(ok=False, error=error)))
            with on:
                self.trouble("bad_person", chat.Slack(SLACK).open)

    def test_slack_reports_http_401_as_a_bad_secret(self):
        bot = chat.Slack(SLACK)
        _, on = through((401, {}))
        with on:
            self.trouble("bad_secret", lambda: bot.api("auth.test"))

    def test_an_expired_slack_token_is_a_bad_secret(self):
        _, on = through((200, dict(ok=False, error="token_expired")))
        with on:
            self.trouble("bad_secret", chat.Slack(SLACK).open)

    def test_slack_escapes_a_reply_in_one_scan(self):
        class Counted(str):
            scanned = 0

            def __getitem__(self, key):
                part = super().__getitem__(key)
                if not isinstance(key, slice):
                    return part
                return Counted(part)

            def strip(self):
                return Counted(super().strip())

            def replace(self, old, new, count=-1):
                Counted.scanned += len(self)
                return Counted(super().replace(old, new, count))

            def translate(self, table):
                Counted.scanned += len(self)
                return Counted(super().translate(table))

        text = Counted("<&>" * 1000)
        Counted.scanned = 0
        wire, on = through(*[(200, dict(ok=True))] * 4)
        bot = chat.Slack(SLACK)
        bot.room = "D1"
        with on:
            bot.send("D1", text, "")
        self.assertEqual(Counted.scanned, len(text))
        sent = [row[3]["text"] for row in wire.sent]
        self.assertEqual("".join(sent), "&lt;&amp;&gt;" * 1000)
        self.assertTrue(all(len(part) <= 3500 for part in sent))
        self.assertEqual(len(sent), 4)

    def test_slack_decodes_each_message_in_one_scan(self):
        class Counted(str):
            scanned = 0

            def replace(self, old, new, count=-1):
                Counted.scanned += len(self)
                return Counted(super().replace(old, new, count))

        text = Counted("&lt;&gt;&amp;lt;" * 100)
        rows = [dict(ts="1001.000001", user=SLACK["person"], text=text)]
        bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
        bot.room = "D1"
        real = chat.re.sub

        def counting(pattern, replacement, value, *args, **kwargs):
            Counted.scanned += len(value)
            return real(pattern, replacement, value, *args, **kwargs)

        with patch.object(bot, "api", return_value=dict(messages=rows)), \
             patch.object(chat.re, "sub", side_effect=counting):
            self.assertEqual([m["text"] for m in bot.read()], ["<>&lt;" * 100])
        self.assertEqual(Counted.scanned, len(text))

    def test_slack_skips_entity_regex_on_plain_messages(self):
        rows = [dict(ts=f"1001.{i:06d}", user=SLACK["person"], text=f"message {i}")
                for i in range(100)]
        bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
        bot.room = "D1"
        with patch.object(bot, "api", return_value=dict(messages=rows)), \
             patch.object(chat.re, "sub", wraps=chat.re.sub) as decoded:
            got = list(bot.read())
        self.assertEqual([m["text"] for m in got], [f"message {i}" for i in range(100)])
        self.assertEqual(decoded.call_count, 0)

    def test_slack_reads_every_page_back_to_the_cursor_oldest_first(self):
        now = int(time.time())

        def msg(i, text):
            return dict(ts=f"{now}.{i:06d}", user=SLACK["person"], text=text)

        wire, on = through(
            (200, dict(ok=True, messages=[msg(5, "new"), msg(4, "mid")], has_more=True,
                       response_metadata=dict(next_cursor="PAGE2"))),
            (200, dict(ok=True, messages=[msg(2, "older"), msg(3, "old")], has_more=False,
                       response_metadata=dict(next_cursor=""))),
        )
        bot = chat.Slack(SLACK)
        bot.room = "D1"
        with on:
            self.assertEqual([m["text"] for m in bot.read()], ["older", "old", "mid", "new"])
        self.assertEqual(len(wire.sent), 2)
        self.assertIn("cursor=PAGE2", wire.sent[1][2])
        self.assertNotIn("has_more", wire.sent[0][2])

    def test_slack_follows_a_history_cursor_without_has_more(self):
        older = dict(ts="1001.000001", user=SLACK["person"], text="older")
        newer = dict(ts="1002.000001", user=SLACK["person"], text="newer")
        wire, on = through(
            (200, dict(ok=True, messages=[newer], response_metadata=dict(next_cursor="PAGE2"))),
            (200, dict(ok=True, messages=[older])),
        )
        bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
        bot.room = "D1"
        with on:
            self.assertEqual([m["text"] for m in bot.read()], ["older", "newer"])
        self.assertIn("cursor=PAGE2", wire.sent[1][2])

    def test_slack_does_not_advance_when_pagination_stalls(self):
        for cursor in ("", "PAGE2"):
            page = dict(ok=True, messages=[dict(ts="1001.000001", user=SLACK["person"], text="new")],
                        has_more=True, response_metadata=dict(next_cursor=cursor))
            replies = [(200, page)] if not cursor else [(200, page), (200, page)]
            wire, on = through(*replies)
            bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
            bot.room = "D1"
            with on:
                self.trouble("offline", lambda: list(bot.read()))
            self.assertEqual(bot.after, "1000.000000")

    def test_slack_reads_each_page_once_when_every_page_is_refused_first(self):
        bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
        bot.room = "D1"
        refused, read, got = set(), [], []

        def api(_method, get, **query):
            page = int(query.get("cursor", 0))
            if page not in refused:
                refused.add(page)
                raise chat.Trouble("slow_down" if page % 2 else "offline", 0)
            read.append(page)
            return dict(messages=[dict(ts=f"{1020 - page}.000001", user=SLACK["person"],
                                       text=f"m{page}")],
                        response_metadata=dict(next_cursor=str(page + 1) if page < 19 else ""))

        with patch.object(bot, "api", side_effect=api):
            while not got:
                try:
                    got = list(bot.read())
                except chat.Trouble:
                    self.assertEqual(bot.after, "1000.000000")
        self.assertEqual([m["text"] for m in got], [f"m{page}" for page in range(19, -1, -1)])
        self.assertEqual(read, list(range(20)))
        self.assertEqual(bot.after, "1020.000001")

    def test_slack_starts_over_when_a_page_cursor_is_refused(self):
        bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
        bot.room = "D1"
        row = dict(ts="1001.000001", user=SLACK["person"], text="status")
        first = dict(messages=[row], response_metadata=dict(next_cursor="PAGE2"))
        with patch.object(bot, "api", side_effect=[
                first, chat.Trouble("slow_down"), chat.Trouble("refused"),
                dict(messages=[row])]) as api:
            self.trouble("slow_down", lambda: list(bot.read()))
            self.trouble("refused", lambda: list(bot.read()))
            self.assertEqual([m["text"] for m in bot.read()], ["status"])
        self.assertEqual([call.kwargs.get("cursor") for call in api.call_args_list],
                         [None, "PAGE2", "PAGE2", None])

    def test_slack_converts_each_timestamp_once(self):
        now = int(time.time())
        rows = [dict(ts=f"{now}.{i:06d}", user=SLACK["person"], text=f"m{i}")
                for i in range(3, 0, -1)]
        calls, real = 0, chat.Decimal

        def counting(value):
            nonlocal calls
            calls += 1
            return real(value)

        wire, on = through((200, dict(ok=True, messages=rows)))
        bot = chat.Slack(SLACK)
        bot.room = "D1"
        with on, patch.dict(chat.__dict__, Decimal=counting):
            self.assertEqual([m["text"] for m in bot.read()], ["m1", "m2", "m3"])
        self.assertEqual(calls, len(rows) + 1)

    def test_slack_keeps_distinct_microseconds_at_large_timestamps(self):
        bot = chat.Slack(dict(SLACK, cursor="9999999999.000000"))
        bot.room = "D1"
        rows = [dict(ts="9999999999.000001", user=SLACK["person"], text="first"),
                dict(ts="9999999999.000002", user=SLACK["person"], text="second")]
        with patch.object(bot, "api", return_value=dict(messages=rows)):
            got = list(bot.read())
        self.assertEqual([m["text"] for m in got], ["first", "second"])
        self.assertEqual(bot.after, "9999999999.000002")

    def test_discord_keeps_its_cursor_when_a_page_is_malformed(self):
        bot = chat.Discord(dict(DISCORD, cursor="1"))
        bot.room = "55"
        first = dict(id="2", content="first", author=dict(id=DISCORD["person"]))
        second = dict(id="3", content="second", author=dict(id=DISCORD["person"]))
        with patch.object(bot, "api", side_effect=[[first, dict(id="3")], [first, second]]):
            with self.assertRaises(KeyError):
                list(bot.read())
            self.assertEqual(bot.after, 1)
            self.assertEqual([m["text"] for m in bot.read()], ["first", "second"])
        self.assertEqual(bot.after, 3)

    def test_discord_keeps_its_cursor_when_message_text_is_malformed(self):
        bot = chat.Discord(dict(DISCORD, cursor="1"))
        bot.room = "55"
        first = dict(id="2", content="first", author=dict(id=DISCORD["person"]))
        second = dict(id="3", content="second", author=dict(id=DISCORD["person"]))
        bad = dict(second, content=["second"])
        with patch.object(bot, "api", side_effect=[[first, bad], [first, second]]):
            with self.assertRaises(TypeError):
                list(bot.read())
            self.assertEqual(bot.after, 1)
            self.assertEqual([m["text"] for m in bot.read()], ["first", "second"])
        self.assertEqual(bot.after, 3)

    def test_slack_keeps_its_cursor_when_a_page_is_malformed(self):
        bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
        bot.room = "D1"
        first = dict(ts="1001.000001", user=SLACK["person"], text="first")
        second = dict(ts="1002.000001", user=SLACK["person"], text="second")
        bad = dict(ts="1002.000001", user=SLACK["person"], text=["second"])
        pages = [dict(messages=[first, bad]), dict(messages=[first, second])]
        with patch.object(bot, "api", side_effect=pages):
            with self.assertRaises(TypeError):
                list(bot.read())
            self.assertEqual(bot.after, "1000.000000")
            self.assertEqual([m["text"] for m in bot.read()], ["first", "second"])
        self.assertEqual(bot.after, "1002.000001")

    def test_slack_malformed_timestamps_do_not_reach_the_stored_cursor(self):
        bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
        bot.room = "D1"
        for ts in ("1001.000001\n", " 1001.000001", "nan", "1e3",
                   1001.000001, True):
            row = dict(ts=ts, user=SLACK["person"], text="stop")
            with patch.object(bot, "api", return_value=dict(messages=[row])):
                with self.assertRaises(TypeError):
                    list(bot.read())
            self.assertEqual(bot.after, "1000.000000")
        row = dict(ts="1001.000001", user=SLACK["person"], text="status")
        with patch.object(bot, "api", return_value=dict(messages=[row])):
            self.assertEqual([m["text"] for m in bot.read()], ["status"])
        self.assertEqual(bot.after, "1001.000001")

    def test_discord_converts_each_snowflake_once(self):
        now = int(time.time())
        snow = ((now * 1000 - chat.Discord.epoch) << 22)
        rows = [dict(id=str(snow + 2), content="second", author=dict(id=DISCORD["person"])),
                dict(id=str(snow + 1), content="first", author=dict(id=DISCORD["person"])),
                dict(id=str(snow + 3), content="my own reply", author=dict(id="999"))]
        calls, real = 0, int

        def counting(value):
            nonlocal calls
            calls += 1
            return real(value)

        wire, on = through((200, rows))
        bot = chat.Discord(DISCORD)
        bot.room = "55"
        with on, patch.dict(chat.__dict__, int=counting):
            self.assertEqual([m["text"] for m in bot.read()], ["first", "second"])
        self.assertEqual(calls, len(rows))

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
        stamp = format_datetime(datetime.fromtimestamp(1700000007, timezone.utc), usegmt=True)
        _, on = through((429, {}, {"Retry-After": stamp}))
        with on, patch.object(chat.time, "time", return_value=1700000000):
            self.assertEqual(self.trouble("slow_down", lambda: bot.api("getMe")).wait, 7)
        for header in ("soon", "NaN"):
            _, on = through((429, {}, {"Retry-After": header}))
            with on:
                self.assertEqual(self.trouble("slow_down", lambda: bot.api("getMe")).wait, 30)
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

    def test_mail_from_another_sender_does_not_parse_recipients(self):
        box = chat.Email(EMAIL)
        recipients = [box.tagged] + [f"person{i}@example.com" for i in range(99)]
        raw = self.letter(box, From="other@example.com", To=", ".join(recipients))
        with patch.object(chat, "getaddresses", wraps=chat.getaddresses) as parsed:
            self.assertIsNone(box.parse(raw))
        parsed.assert_called_once_with(["other@example.com"])

    def test_mail_to_another_address_stops_after_reading_recipients(self):
        box = chat.Email(EMAIL)
        raw = self.letter(box, To="me@gmail.com")
        m = chat.email.message_from_bytes(raw, policy=chat.email.policy.default)
        with patch.object(chat.email, "message_from_bytes", return_value=m), \
             patch.object(m, "get_all", wraps=m.get_all) as scanned, \
             patch.object(m, "get", wraps=m.get) as checked:
            for _ in range(20):
                self.assertIsNone(box.parse(raw))
        self.assertEqual([call.args[0] for call in scanned.call_args_list],
                         ["From", "To"] * 20)
        checked.assert_not_called()

    def test_mail_with_a_spaced_dmarc_failure_is_ignored(self):
        box = chat.Email(EMAIL)
        for verdict in ("dmarc = fail", "dmarc= fail", "DMARC\t=\tFAIL"):
            raw = self.letter(box, Authentication_Results="mx.google.com; " + verdict)
            self.assertIsNone(box.parse(raw), verdict)
        self.assertEqual(box.subjects, {})

    def test_mail_that_fails_dmarc_in_a_later_provider_header_is_ignored(self):
        box = chat.Email(EMAIL)
        for ours, theirs, want in ((b"fail", "pass", None), (b"pass", "fail", "status")):
            raw = (b"Authentication-Results: bimi.icloud.com; bimi=skipped\n"
                   b"Authentication-Results: dmarc.icloud.com; dmarc=" + ours + b"\n"
                   + self.letter(box, Authentication_Results="other; dmarc=" + theirs))
            self.assertEqual((box.parse(raw) or {}).get("text"), want, ours)

    def test_a_pass_that_came_with_the_mail_does_not_hide_a_failure(self):
        box = chat.Email(EMAIL)
        for last, want in (("fail", None), ("pass", "status")):
            raw = (b"Authentication-Results: bimi.icloud.com; bimi=skipped\n"
                   b"Authentication-Results: mx.example.org; dmarc=pass\n"
                   + self.letter(box, Authentication_Results="mx.example.org; dmarc=" + last))
            self.assertEqual((box.parse(raw) or {}).get("text"), want, last)

    def test_mail_reads_the_first_verdict_without_collecting_all_verdicts(self):
        box = chat.Email(EMAIL)
        raw = self.letter(box, Authentication_Results="mx.google.com; dmarc=pass")
        m = chat.email.message_from_bytes(raw, policy=chat.email.policy.default)
        for _ in range(100):
            m["Authentication-Results"] = "other; dmarc=fail"
        with patch.object(chat.email, "message_from_bytes", return_value=m), \
             patch.object(m, "get_all", wraps=m.get_all) as scanned:
            self.assertEqual(box.parse(raw)["text"], "status")
        self.assertEqual(sum(
            call.args[0].lower() == "authentication-results"
            for call in scanned.call_args_list
        ), 0)

    def test_dmarc_failure_does_not_collect_automatic_headers(self):
        box = chat.Email(EMAIL)
        raw = self.letter(box, Authentication_Results="mx.google.com; dmarc=fail")
        m = chat.email.message_from_bytes(raw, policy=chat.email.policy.default)
        for _ in range(100):
            m["X-Spool"] = "1"
        collected, get_all = [], m.get_all

        def counting(name, *args):
            values = get_all(name, *args)
            if name in ("Auto-Submitted", "X-Spool"):
                collected.extend(values or [])
            return values

        with patch.object(chat.email, "message_from_bytes", return_value=m), \
             patch.object(m, "get_all", side_effect=counting):
            self.assertIsNone(box.parse(raw))
        self.assertEqual(len(collected), 0)
        self.assertEqual(box.subjects, {})

    def test_automatic_mail_does_not_collect_spool_headers(self):
        box = chat.Email(EMAIL)
        raw = self.letter(box, X_Spool="")
        m = chat.email.message_from_bytes(raw, policy=chat.email.policy.default)
        for _ in range(100):
            m["X-Spool"] = "1"
        with patch.object(chat.email, "message_from_bytes", return_value=m), \
             patch.object(m, "get_all", wraps=m.get_all) as collected:
            for _ in range(20):
                self.assertIsNone(box.parse(raw))
        self.assertEqual(sum(
            call.args[0].lower() == "x-spool"
            for call in collected.call_args_list
        ), 0)
        self.assertEqual(box.subjects, {})

    def test_mail_with_an_impossible_date_is_ignored(self):
        box = chat.Email(EMAIL)
        raw = re.sub(rb"Date: [^\r\n]*", b"Date: Mon, 1 Jan 99999999999 00:00:00 +0000",
                     self.letter(box))
        self.assertIsNone(box.parse(raw))

    def test_mail_date_outside_the_system_range_is_ignored(self):
        box = chat.Email(EMAIL)
        raw = self.letter(box)
        with patch.object(chat, "parsedate_to_datetime") as parsed:
            parsed.return_value.timestamp.side_effect = OSError("date out of range")
            self.assertIsNone(box.parse(raw))
        self.assertEqual(box.subjects, {})
        self.assertEqual(box.parse(raw)["text"], "status")

    def test_mail_in_an_unknown_character_set_keeps_its_words(self):
        box = chat.Email(EMAIL)
        for raw in (self.letter(box, body="prüf pause\n"),
                    self.html(box, "<p>prüf pause</p>")):
            self.assertIn(b'"utf-8"', raw)
            got = box.parse(raw.replace(b'"utf-8"', b'"x-unknown"'))
            self.assertIsNotNone(got)
            self.assertEqual(got["text"], "prüf pause")

    def test_mail_too_deep_to_parse_is_ignored(self):
        box = chat.Email(EMAIL)
        with patch.object(chat.email, "message_from_bytes", side_effect=RecursionError):
            self.assertIsNone(box.parse(self.letter(box)))

    def test_every_apple_mail_address_finds_its_servers(self):
        for domain in ("icloud.com", "me.com", "mac.com"):
            box = chat.Email(dict(EMAIL, person="me@" + domain))
            self.assertEqual((box.imap, box.smtp), ("imap.mail.me.com", "smtp.mail.me.com"))
            self.assertEqual(box.tagged, "me+spool-ab12cd34ef56@" + domain)

    def test_mail_setup_reports_secret_before_malformed_address(self):
        for secret in (None, 123, "", "bad\tsecret"):
            self.trouble("bad_secret", lambda: chat.Email(dict(EMAIL, person="malformed", secret=secret)))
        setup = dict(EMAIL, person="malformed")
        del setup["secret"]
        self.trouble("bad_secret", lambda: chat.Email(setup))
        self.trouble("bad_person", lambda: chat.Email(dict(EMAIL, person=None, secret=None)))
        self.trouble("bad_person", lambda: chat.Email(dict(EMAIL, person="malformed")))

    def test_a_mail_secret_cannot_carry_imap_commands(self):
        for secret in ("pass\r\nNOOP\r\n", "pass\nlogin x y", "pass\t"):
            self.trouble("bad_secret", lambda: chat.Email(dict(EMAIL, secret=secret)))

    def test_a_mail_tag_cannot_change_the_search_command(self):
        for tag in ('injected" OR 1:', "injected\r\nNOOP", "injectedtag\\"):
            self.trouble("bad_person", lambda: chat.Email(dict(EMAIL, tag=tag)))

    def test_html_only_mail_keeps_the_words_and_drops_marked_quotes(self):
        box = chat.Email(EMAIL)
        html = """<html><head><title>unlink</title><style>pause { color: red }</style>
            <script>run()</script></head><body><p>status</p><blockquote><p>stop</blockquote>
            <div class="gmail_quote">On Mon, Dec 21, 2026 someone wrote:<br>cancel</div>
            <p>On Friday we ship.</p></body></html>"""
        text = box.parse(self.html(box, html))["text"]
        self.assertEqual(text, "status\n\nOn Friday we ship.")
        for word in ("unlink", "pause", "run", "stop", "cancel"):
            self.assertNotIn(word, text)
        both = EmailMessage()
        both["From"], both["To"] = "Me <me@gmail.com>", box.tagged
        both["Date"] = format_datetime(datetime.now(timezone.utc))
        both["Message-ID"], both["Subject"] = "<both@mail>", "Spool"
        both.set_content("jobs")
        both.add_alternative("<p>run</p>", subtype="html")
        self.assertEqual(box.parse(bytes(both))["text"], "jobs")

    def test_plain_mail_blank_check_does_not_copy_the_body(self):
        class Counted(str):
            copies = 0

            def strip(self):
                result = super().strip()
                Counted.copies += len(result)
                return result

        box = chat.Email(EMAIL)
        raw = self.letter(box)
        m = chat.email.message_from_bytes(raw, policy=chat.email.policy.default)
        part = m.get_body(("plain",))
        text = Counted(" " + "word " * 20000)
        with patch.object(chat.email, "message_from_bytes", return_value=m), \
             patch.object(part, "get_content", return_value=text):
            got = box.parse(raw)
        self.assertEqual(got["text"], chat.Email.fresh(str(text)))
        self.assertEqual(Counted.copies, 0)

    def test_blank_plain_mail_falls_back_to_the_html_part(self):
        box = chat.Email(EMAIL)
        m = EmailMessage()
        m["From"], m["To"] = "Me <me@gmail.com>", box.tagged
        m["Date"] = format_datetime(datetime.now(timezone.utc))
        m["Message-ID"], m["Subject"] = "<blank-plain@mail>", "Spool"
        m.set_content("  \n")
        m.add_alternative("<p>status</p>", subtype="html")
        self.assertEqual(box.parse(bytes(m))["text"], "status")

    def test_an_inline_file_is_not_read_as_the_owners_words(self):
        box = chat.Email(EMAIL)
        for body, kind, file, want in (("<p>status</p>", "html", "plain", "status"),
                                       ("", "plain", "html", "jobs")):
            m = EmailMessage()
            m["From"], m["To"] = "Me <me@gmail.com>", box.tagged
            m["Date"] = format_datetime(datetime.now(timezone.utc))
            m["Subject"] = "jobs"
            m.set_content(body, subtype=kind)
            m.add_attachment("stop\n", subtype=file, filename="notes", disposition="inline")
            self.assertEqual(box.parse(bytes(m))["text"], want, file)

    def test_an_inline_file_with_an_empty_filename_is_not_read(self):
        box = chat.Email(EMAIL)
        m = EmailMessage()
        m["From"], m["To"] = "Me <me@gmail.com>", box.tagged
        m["Date"] = format_datetime(datetime.now(timezone.utc))
        m.set_content("<p>status</p>", subtype="html")
        m.add_attachment("stop\n", filename="", disposition="inline")
        self.assertEqual(box.parse(bytes(m))["text"], "status")

    def test_html_without_styles_does_not_run_the_hidden_style_regex(self):
        page = "<span>status</span>" * 100
        with patch.object(chat.re, "search", wraps=chat.re.search) as searched:
            self.assertEqual(chat.html_text(page), "status" * 100)
        self.assertEqual(searched.call_count, 0)

    def test_html_mail_does_not_read_hidden_elements(self):
        box = chat.Email(EMAIL)
        page = "<p>status</p><div hidden><p>stop</p></div><p>done</p>"
        self.assertEqual(box.parse(self.html(box, page))["text"], "status\n\ndone")

    def test_html_mail_does_not_read_text_hidden_by_inline_styles(self):
        box = chat.Email(EMAIL)
        for style in ("display:none", "display : none !important",
                      "visibility: hidden", "DISPLAY: NONE"):
            page = (f"<p>status</p><div style=\"{style}\">"
                    "<p>stop</p></div><p>done</p>")
            self.assertEqual(box.parse(self.html(box, page))["text"],
                             "status\n\ndone", style)

    def test_html_mail_does_not_read_collapsed_table_rows(self):
        box = chat.Email(EMAIL)
        for style in ("visibility:collapse", "VISIBILITY: collapse !important"):
            page = ("<table><tr><td>status</td></tr>"
                    f'<tr style="{style}"><td>stop</td></tr>'
                    "<tr><td>done</td></tr></table>")
            self.assertEqual(box.parse(self.html(box, page))["text"],
                             "status\n\ndone", style)

    def test_outlook_copied_thread_is_not_read_as_new_mail(self):
        box = chat.Email(EMAIL)
        page = ("<p>status</p><div id=\"divRplyFwdMsg\"><p>stop</p></div>"
                "<p>done</p>")
        self.assertEqual(box.parse(self.html(box, page))["text"], "status\n\ndone")

    def test_nested_hidden_html_does_not_search_each_stack(self):
        class Counted(list):
            searched = 0

            def __contains__(self, value):
                Counted.searched += len(self)
                return super().__contains__(value)

        real = chat.HTMLParser.feed

        def counting(parser, data):
            if not isinstance(parser.hidden, Counted):
                parser.hidden = Counted(parser.hidden)
            return real(parser, data)

        page = "<blockquote>" + "<div>" * 100 + "stop" + "</div>" * 100
        page += "</blockquote><p>status</p>"
        with patch.object(chat.HTMLParser, "feed", counting):
            self.assertEqual(chat.html_text(page), "status")
        self.assertEqual(Counted.searched, 0)

    def test_unmatched_html_end_tags_do_not_search_the_hidden_stack(self):
        class Counted(list):
            searched = 0

            def __contains__(self, value):
                Counted.searched += len(self)
                return super().__contains__(value)

        real = chat.HTMLParser.feed

        def counting(parser, data):
            if not isinstance(parser.hidden, Counted):
                parser.hidden = Counted(parser.hidden)
            return real(parser, data)

        page = "<blockquote>" + "<div>" * 40 + "stop"
        page += "</span>" * 40 + "</div>" * 40 + "</blockquote><p>status</p>"
        with patch.object(chat.HTMLParser, "feed", counting):
            self.assertEqual(chat.html_text(page), "status")
        self.assertEqual(Counted.searched, 0)

    def test_html_void_elements_do_not_hide_the_following_words(self):
        box = chat.Email(EMAIL)
        for tag in ("area", "base", "col", "embed", "input", "param", "source", "track"):
            page = f"<p>status</p><{tag} hidden><p>done</p>"
            self.assertEqual(box.parse(self.html(box, page))["text"], "status\n\ndone", tag)

    def test_html_horizontal_rules_separate_words(self):
        box = chat.Email(EMAIL)
        for rule in ("<hr>", "<hr/>"):
            page = "status" + rule + "now<blockquote>stop<hr>cancel</blockquote>"
            self.assertEqual(chat.html_text(page), "status\nnow")
            self.assertEqual(box.parse(self.html(box, page))["text"], "status\nnow")

    def test_html_table_cells_separate_words(self):
        box = chat.Email(EMAIL)
        page = ("<table><tr><th>pause</th><td>auth</td><td>now</td></tr>"
                "<tr><td>done</td></tr></table>")
        self.assertEqual(box.parse(self.html(box, page))["text"], "pause auth now\n\ndone")

    def test_html_mail_does_not_read_template_text(self):
        box = chat.Email(EMAIL)
        page = "<p>status</p><template><p>stop</p></template><p>done</p>"
        self.assertEqual(box.parse(self.html(box, page))["text"], "status\n\ndone")

    def test_html_mail_keeps_head_templates_hidden(self):
        box = chat.Email(EMAIL)
        page = "<head><template><div>stop</div></template><body><p>status</p></body>"
        self.assertEqual(box.parse(self.html(box, page))["text"], "status")

    def test_a_self_closed_quote_does_not_reveal_its_contents(self):
        box = chat.Email(EMAIL)
        page = "<p>status</p><blockquote/>stop</blockquote>"
        self.assertEqual(box.parse(self.html(box, page))["text"], "status")

    def test_html_mail_with_no_head_end_still_keeps_the_words(self):
        box = chat.Email(EMAIL)
        for page in ("<html><head><title>unlink</title><body><p>status</p></body></html>",
                     "<html><head><title>unlink</title><div>status</div></html>"):
            text = box.parse(self.html(box, page))["text"]
            self.assertEqual(text, "status", page)
            self.assertNotIn("unlink", text)

    def test_any_body_tag_ends_a_head_left_open(self):
        box = chat.Email(EMAIL)
        for tag in ("span", "b", "a", "center", "section"):
            page = ("<html><head><title>unlink</title><noscript><i>stop</i></noscript>"
                    f"<style>pause {{}}</style><{tag}>status</{tag}></html>")
            self.assertEqual(box.parse(self.html(box, page))["text"], "status", tag)

    def test_html_the_parser_rejects_does_not_hold_back_later_mail(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        mail = self.mailbox(8, 7, {5: self.html(box, "<p>broken</p>"), 6: self.letter(box)})
        for error in (AssertionError, NotImplementedError):
            box.after = 4
            with patch.object(box, "inbox", return_value=mail), \
                 patch.object(chat.HTMLParser, "feed", side_effect=error):
                got = list(box.read())
            self.assertEqual([(row.get("text"), row["cursor"]) for row in got],
                             [(None, "8:5"), ("status", "8:6")])

    def html(self, box, html):
        m = EmailMessage()
        m["From"], m["To"] = "Me <me@gmail.com>", box.tagged
        m["Date"] = format_datetime(datetime.now(timezone.utc))
        m["Message-ID"], m["Subject"] = "<html@mail>", "ignored subject"
        m.set_content(html, subtype="html")
        return bytes(m)

    def test_mail_searches_forward_from_the_uid_and_restarts_when_the_mailbox_does(self):
        box = chat.Email(dict(EMAIL, cursor="40"))
        kept = self.letter(box)
        mail = self.mailbox(8, 100, {41: kept})
        with patch.object(box, "inbox", return_value=mail):
            got = list(box.read())
        messages = [m for m in got if "text" in m]
        self.assertEqual([m["text"] for m in messages], ["status"])
        self.assertEqual(messages[0]["cursor"], "8:41")
        self.assertEqual(got[0]["cursor"], "8:40")
        self.assertIn("UID", mail.searches[0])
        self.assertIn("41:*", mail.searches[0])
        self.assertNotIn("SINCE", mail.searches[0])
        self.assertIn("TO", mail.searches[0])
        # An old cursor has no generation. Adopting the current one must not
        # skip the mail that was already waiting.
        self.assertEqual(box.after, 99)

        box = chat.Email(dict(EMAIL, cursor="5:40"))
        mail = self.mailbox(9, 10, {4: kept, 11: kept})
        with patch.object(box, "inbox", return_value=mail):
            got = list(box.read())
        self.assertEqual([m["cursor"] for m in got if "text" in m], ["9:11"])
        self.assertEqual(got[0]["cursor"], "9:9")
        self.assertIn("10:*", mail.searches[0])
        self.assertNotIn(4, mail.fetches)

    def test_mail_searches_the_senders_address_before_fetching_bodies(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        valid = self.letter(box, Message_ID="<valid@mail>")
        rows = {5: valid}
        for number in range(6, 37):
            rows[number] = self.letter(box, From="Other <other@example.com>",
                                       Message_ID=f"<forged{number}@mail>")
        mail = self.mailbox(8, 37, rows)
        real = mail.uid

        def uid(command, *args):
            if command != "SEARCH":
                return real(command, *args)
            mail.searches.append(args)
            wanted = ""
            if "FROM" in args:
                wanted = args[args.index("FROM") + 1].strip('"')
            listed = []
            for number, raw in sorted(rows.items()):
                if wanted:
                    m = chat.email.message_from_bytes(raw, policy=chat.email.policy.default)
                    senders = [a.lower() for _, a in chat.getaddresses(
                        [str(v) for v in m.get_all("From", [])])]
                    if not any(wanted in sender for sender in senders):
                        continue
                listed.append(str(number).encode())
            return ("OK", [b" ".join(listed)])

        mail.uid = uid
        with patch.object(box, "inbox", return_value=mail):
            got = list(box.read())
        self.assertEqual([m["text"] for m in got if "text" in m], ["status"])
        self.assertEqual(mail.fetches, [5])
        self.assertGreaterEqual(len(rows), 10 * len(mail.fetches))
        self.assertEqual(box.after, 36)

    def test_a_failed_fetch_is_retried_then_stepped_over(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        mail = self.mailbox(8, 20, {5: None, 6: self.letter(box)})
        with patch.object(box, "inbox", return_value=mail):
            for _ in range(chat.Email.fetches - 1):
                self.assertEqual(list(box.read()), [])
                self.assertEqual(box.after, 4)
            rows = list(box.read())
        self.assertEqual([m["text"] for m in rows if "text" in m], ["status"])
        self.assertEqual(mail.fetches, [5, 6] + [5] * (chat.Email.fetches - 1))
        self.assertGreaterEqual(box.after, 6)
        self.assertTrue(any(m.get("event") == "cursor" and m["cursor"] == "8:5" for m in rows))

    def test_many_failed_fetches_hold_a_letter_back_no_longer_than_one(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        holes = range(5, 25)
        mail = self.mailbox(8, 26, {**dict.fromkeys(holes), 25: self.letter(box)})
        got, polls = [], 0
        with patch.object(box, "inbox", return_value=mail):
            while not got and polls < 100:
                self.assertEqual(box.after, 4)
                polls += 1
                got = [m for m in box.read() if "text" in m]
        self.assertEqual([(m["text"], m["cursor"]) for m in got], [("status", "8:25")])
        self.assertEqual(polls, chat.Email.fetches)
        # Each hole still gets every try, and the letter is fetched once.
        self.assertEqual([mail.fetches.count(uid) for uid in holes],
                         [chat.Email.fetches] * len(holes))
        self.assertEqual(mail.fetches.count(25), 1)
        self.assertEqual(box.misses, {})

    def test_waiting_mail_is_fetched_in_one_batch(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        rows = {uid: self.letter(box, Message_ID=f"<m{uid}@mail>")
                for uid in range(5, 37)}
        mail = self.mailbox(8, 37, rows)
        with patch.object(box, "inbox", return_value=mail):
            got = list(box.read())
        self.assertEqual([m["text"] for m in got if "text" in m], ["status"] * 32)
        self.assertEqual(mail.fetch_calls, 1)
        self.assertEqual(box.after, 36)

    def test_mail_reads_a_batch_with_uid_before_or_after_the_body(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        first = self.letter(box, body="first\n", Message_ID="<first@mail>")
        second = self.letter(box, body="second\n", Message_ID="<second@mail>")
        mail = self.mailbox(8, 7, {5: first, 6: second})
        real = mail.uid

        def uid(command, *args):
            if command == "FETCH":
                self.assertEqual(args[0], "5,6")
                return ("OK", [
                    (b"1 (BODY[]<0> {%d}" % len(first), first), b" UID 5)",
                    (b"2 (UID 6 BODY[]<0> {%d}" % len(second), second), b")"])
            return real(command, *args)

        with patch.object(mail, "uid", side_effect=uid) as called, \
             patch.object(box, "inbox", return_value=mail):
            got = list(box.read())
        self.assertEqual([(m["text"], m["cursor"]) for m in got],
                         [("first", "8:5"), ("second", "8:6")])
        self.assertEqual(called.call_count, 2)
        self.assertEqual(box.misses, {})
        self.assertEqual(box.after, 6)

    def test_mail_fetch_ignores_unrequested_uids(self):
        box = chat.Email(EMAIL)
        mail = self.mailbox(8, 7, {})
        mail.uid = lambda *_args: ("OK", [
            (b"1 (UID 5 BODY[]<0> {1}", b"requested"),
            (b"2 (UID 6 BODY[]<0> {1}", b"unsolicited")])
        self.assertEqual(box.fetch(mail, [5]), {5: b"requested"})

    def test_mail_parse_failure_does_not_advance_the_cursor(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        mail = self.mailbox(8, 6, {5: self.letter(box)})
        parse = box.parse
        with patch.object(box, "inbox", return_value=mail), \
             patch.object(box, "parse", side_effect=[ValueError("bad mail"), parse(self.letter(box))]):
            with self.assertRaises(ValueError):
                list(box.read())
            self.assertEqual(box.after, 4)
            self.assertEqual([row["text"] for row in box.read()], ["status"])
        self.assertEqual(mail.fetches, [5, 5])

    def test_a_refused_fetch_is_offline_and_not_a_hole(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        mail = self.mailbox(8, 6, {5: self.letter(box)})
        mail.left = 0
        mail.logout = lambda: setattr(mail, "left", mail.left + 1)
        real = mail.uid

        def uid(command, *args):
            if command == "FETCH":
                mail.fetches.append(int(args[0]))
                raise chat.imaplib.IMAP4.error("unavailable")
            return real(command, *args)

        mail.uid = uid
        with patch.object(box, "inbox", return_value=mail):
            self.trouble("offline", lambda: list(box.read()))
        self.assertEqual(box.after, 4)
        self.assertEqual(mail.fetches, [5])
        self.assertEqual(mail.left, 1)

    def test_a_non_ok_fetch_is_offline_and_not_a_hole(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        mail = self.mailbox(8, 6, {5: self.letter(box)})
        mail.left = 0
        mail.logout = lambda: setattr(mail, "left", mail.left + 1)
        real = mail.uid

        def uid(command, *args):
            if command == "FETCH":
                mail.fetches.append(int(args[0]))
                return ("NO", [b"unavailable"])
            return real(command, *args)

        mail.uid = uid
        with patch.object(box, "inbox", return_value=mail):
            self.trouble("offline", lambda: list(box.read()))
        self.assertEqual(box.after, 4)
        self.assertEqual(box.misses, {})
        self.assertEqual(mail.fetches, [5])
        self.assertEqual(mail.left, 1)

    def mailbox(self, validity, uidnext, rows):
        class Mailbox:
            def __init__(self):
                self.searches, self.fetches, self.fetch_calls = [], [], 0

            def response(self, name):
                values = {"UIDVALIDITY": validity, "UIDNEXT": uidnext}
                if name not in values:
                    return ("OK", [None])
                return ("OK", [str(values[name]).encode()])

            def uid(self, command, *args):
                if command == "SEARCH":
                    self.searches.append(args)
                    listed = b" ".join(str(uid).encode() for uid in sorted(rows))
                    return ("OK", [listed])
                if command == "FETCH":
                    self.fetch_calls += 1
                    uids = [int(uid) for uid in args[0].split(",")]
                    self.fetches.extend(uids)
                    parts = []
                    for number, uid in enumerate(uids, 1):
                        body = rows.get(uid)
                        if body is not None:
                            parts.append((b"%d (UID %d BODY[]<0> {1}" % (number, uid), body))
                    return ("OK", parts or [None])
                raise AssertionError(command)

            def logout(self):
                pass

        return Mailbox()

    def test_mail_replies_keep_their_thread_and_never_answer_themselves(self):
        box = chat.Email(EMAIL)
        box.parse(self.letter(box, Subject="Fix\tauth"))
        with patch("socket.getfqdn", side_effect=AssertionError):
            reply = box.letter("me@gmail.com", "Two jobs left.", "<a1@mail>")
            with patch("smtplib.SMTP_SSL.connect", return_value=(220, b"")), patch("smtplib.SMTP_SSL.login"):
                box.outgoing().close()
        self.assertRegex(reply["Message-ID"], r"^<[^@]+@gmail\.com>$")
        self.assertEqual(reply["In-Reply-To"], "<a1@mail>")
        self.assertTrue(reply["Subject"].startswith("Re: "))
        self.assertIn(box.tagged, reply["Reply-To"])
        reply.replace_header("To", box.tagged)
        self.assertIsNone(box.parse(bytes(reply)))

    def test_a_line_break_in_a_subject_does_not_lose_the_reply(self):
        box = chat.Email(EMAIL)
        raw = self.letter(box, Subject="marker").replace(
            b"Subject: marker", b"Subject: =?utf-8?q?Fix=E2=80=A8auth?=")
        self.assertEqual(box.parse(raw)["text"], "status")
        reply = box.letter("me@gmail.com", "Two jobs left.", "<a1@mail>")
        self.assertEqual(reply["Subject"], "Re: Fix auth")

    def test_mail_replies_only_go_to_the_owner(self):
        box = chat.Email(EMAIL)
        with patch.object(box, "outgoing") as outgoing:
            with self.assertRaises(ValueError):
                box.send("other@example.com", "hi", "")
        outgoing.assert_not_called()

    def test_only_new_words_count_in_a_reply(self):
        fresh = chat.Email.fresh
        for mark in ("-----Original Message-----", "-------- Original message --------",
                     "---------- Forwarded message ---------"):
            self.assertEqual(fresh(f"pause\r\n\r\n{mark}\r\nFrom: Other\r\n\r\nstop"), "pause")
            box = chat.Email(EMAIL)
            page = f"<p>pause</p><div>{mark}</div><p>stop</p>"
            self.assertEqual(box.parse(self.html(box, page))["text"], "pause")
        self.assertEqual(fresh("Resend the original message\nnow"), "Resend the original message\nnow")
        self.assertEqual(fresh("run 4h\n\nOn Mon, Dec 21, 2026 at 9:00 PM Spool\n<me@x> wrote:\n> stop"), "run 4h")
        self.assertEqual(fresh("pause\n--\nMe"), "pause")
        self.assertEqual(fresh("stop\r\n\r\nSent from my iPhone"), "stop")
        self.assertEqual(fresh("On Friday we ship.\nReady?"), "On Friday we ship.\nReady?")

    def test_a_ruled_outlook_thread_ends_new_mail(self):
        box = chat.Email(EMAIL)
        rule = "_" * 32
        text = f"pause\r\n\r\n{rule}\r\nFrom: Spool <me@gmail.com>\r\nSent: Monday\r\n\r\nstop"
        self.assertEqual(chat.Email.fresh(text), "pause")
        self.assertEqual(box.parse(self.letter(box, body=text))["text"], "pause")
        divided = f"pause\n{rule}\nthen run"
        self.assertEqual(chat.Email.fresh(divided), divided)
        # The rule is longer than what is left of the text budget.
        full = "x" * (chat.TEXT - 10)
        for end in ("\n", "\r\n"):
            text = end.join((full, rule, "From: Spool", "stop"))
            self.assertEqual(chat.Email.fresh(text), full)

    def test_an_outlook_header_block_without_a_rule_ends_new_mail(self):
        box = chat.Email(EMAIL)
        for second in ("Sent", "Date"):
            text = f"pause\r\n\r\nFrom: Other <other@x>\r\n{second}: Monday\r\n\r\nstop"
            self.assertEqual(chat.Email.fresh(text), "pause")
            self.assertEqual(box.parse(self.letter(box, body=text))["text"], "pause")
            page = (f"<p>pause</p><div><p><b>From:</b> Other<br>\n<b>{second}:</b> Monday<br>\n"
                    "<b>Subject:</b> Fix</p></div><p>stop</p>")
            self.assertEqual(box.parse(self.html(box, page))["text"], "pause")
        words = "From: now on\nrun at night"
        self.assertEqual(chat.Email.fresh(words), words)

    def test_indented_signature_separators_end_new_mail(self):
        box = chat.Email(EMAIL)
        for separator in ("  -- ", "\t-- "):
            text = "status\n\n" + separator + "\nMy signature"
            self.assertEqual(chat.Email.fresh(text), "status")
            self.assertEqual(box.parse(self.letter(box, body=text))["text"], "status")

    def test_indented_quotes_and_phone_signatures_end_new_mail(self):
        box = chat.Email(EMAIL)
        for ending in ("  > stop", "\t> stop", "  Sent from my iPhone"):
            text = "status\n\n" + ending + "\nold instructions"
            self.assertEqual(chat.Email.fresh(text), "status")
            self.assertEqual(box.parse(self.letter(box, body=text))["text"], "status")

    def test_an_indented_reply_header_ends_new_mail(self):
        text = "status\n\n  On Mon, Dec 21, 2026 at 9:00 PM Spool <me@x> wrote:\nold instructions"
        self.assertEqual(chat.Email.fresh(text), "status")
        box = chat.Email(EMAIL)
        self.assertEqual(box.parse(self.letter(box, body=text))["text"], "status")

    def test_only_the_words_before_a_quote_are_copied(self):
        class Counted(str):
            copies = 0

            def __getitem__(self, key):
                part = super().__getitem__(key)
                if not isinstance(key, slice):
                    return part
                Counted.copies += len(part)
                return Counted(part)

            def replace(self, old, new, count=-1):
                Counted.copies += len(self)
                return Counted(super().replace(old, new, count))

            def split(self, sep=None, maxsplit=-1):
                Counted.copies += len(self)
                return super().split(sep, maxsplit)

        text = Counted("status\r\n> copied\r\n" + "word " * 4000)
        Counted.copies = 0
        self.assertEqual(chat.Email.fresh(text), "status")
        self.assertLess(Counted.copies, len(text) // 10)

    def test_a_crlf_line_is_not_copied_to_drop_its_carriage_return(self):
        class Counted(str):
            copies = 0

            def __getitem__(self, key):
                part = super().__getitem__(key)
                if not isinstance(key, slice):
                    return part
                Counted.copies += len(part)
                return Counted(part)

            def replace(self, old, new, count=-1):
                Counted.copies += len(self)
                return Counted(super().replace(old, new, count))

        words = "word " * 1000
        text = Counted(words + "\r\n")
        Counted.copies = 0
        self.assertEqual(chat.Email.fresh(text), words.strip())
        self.assertLessEqual(Counted.copies, len(text))

    def test_a_long_plain_line_search_stops_at_the_text_limit(self):
        class Counted(str):
            searched = 0

            def find(self, sub, start=0, end=None):
                stop = len(self) if end is None else end
                Counted.searched += stop - start
                return super().find(sub, start, stop)

        text = Counted("x" * 200000)
        self.assertEqual(chat.Email.fresh(text), "x" * chat.TEXT)
        self.assertEqual(Counted.searched, chat.TEXT + 1)
        self.assertLess(Counted.searched, len(text) // 10)

    def test_a_long_quoted_line_is_not_searched(self):
        class Counted(str):
            searched = 0

            def find(self, sub, start=0, end=None):
                stop = len(self) if end is None else end
                Counted.searched += stop - start
                return super().find(sub, start, stop)

        text = Counted(">" + "x" * 100000)
        self.assertEqual(chat.Email.fresh(text), "")
        self.assertEqual(Counted.searched, 0)

    def test_a_long_quoted_line_is_not_copied(self):
        class Counted(str):
            copies = 0

            def __getitem__(self, key):
                part = super().__getitem__(key)
                if isinstance(key, slice):
                    Counted.copies += len(part)
                    return Counted(part)
                return part

        text = Counted(">" + "x" * 100000)
        self.assertEqual(chat.Email.fresh(text), "")
        self.assertLess(Counted.copies, len(text) // 10)

    def test_an_indented_long_quoted_line_is_not_searched_or_copied(self):
        class Counted(str):
            searched = 0
            copies = 0

            def find(self, sub, start=0, end=None):
                stop = len(self) if end is None else end
                Counted.searched += stop - start
                return super().find(sub, start, stop)

            def __getitem__(self, key):
                part = super().__getitem__(key)
                if isinstance(key, slice):
                    Counted.copies += len(part)
                    return Counted(part)
                return part

        text = Counted("  >" + "x" * 100000)
        self.assertEqual(chat.Email.fresh(text), "")
        self.assertEqual(Counted.searched, 0)
        self.assertEqual(Counted.copies, 0)

    def test_only_the_words_the_engine_can_send_are_copied(self):
        class Counted(str):
            copies = 0

            def __getitem__(self, key):
                part = super().__getitem__(key)
                if not isinstance(key, slice):
                    return part
                Counted.copies += len(part)
                return Counted(part)

            def replace(self, old, new, count=-1):
                Counted.copies += len(self)
                return Counted(super().replace(old, new, count))

        text = Counted(("word " * 20 + "\n") * 1000)
        Counted.copies = 0
        self.assertEqual(chat.Email.fresh(text), str(text).strip()[:chat.TEXT])
        self.assertLess(Counted.copies, len(text) // 10)

    def test_long_replies_split_where_a_reader_would(self):
        text = "\n".join(f"line {n} " + "word " * 12 for n in range(80))
        for size in (300, 1900):
            parts = list(chat.pieces(text, size))
            self.assertTrue(all(0 < len(p) <= size for p in parts))
            self.assertEqual(re.sub(r"\s+", "", "".join(parts)), re.sub(r"\s+", "", text))
        self.assertEqual(list(chat.pieces("x" * 25, 10)), ["x" * 10, "x" * 10, "x" * 5])
        self.assertEqual(list(chat.pieces("  ", 10)), [])

    def test_a_long_reply_is_not_copied_again_for_every_piece(self):
        class Counted(str):
            copies = 0

            def __getitem__(self, key):
                part = super().__getitem__(key)
                if not isinstance(key, slice):
                    return part
                Counted.copies += len(part)
                return Counted(part)

            def strip(self):
                return Counted(super().strip())

            def lstrip(self):
                return Counted(super().lstrip())

        text = Counted("x" * 15000)
        Counted.copies = 0
        parts = list(chat.pieces(text, 100))
        self.assertEqual("".join(parts), str(text))
        self.assertEqual(Counted.copies, len(text))
        sent = []
        Counted.copies = 0
        chat.post_pieces(text, 100, sent.append)
        self.assertEqual("".join(sent), str(text))
        self.assertLessEqual(Counted.copies, 2 * len(text))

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

    def test_an_empty_reply_is_reported_instead_of_disappearing(self):
        class Never:
            def wait(self, _):
                pass

        wire, on = through((200, dict(ok=True, result={})))
        bot = chat.Telegram(TELEGRAM)
        with on, patch.object(chat, "say") as said:
            chat.deliver(bot, dict(chat="70", text="   "), Never())
        said.assert_called_once_with(event="trouble", state="unexpected_reply")
        self.assertEqual(wire.sent, [])

    def test_an_infinite_recipient_does_not_stop_later_replies(self):
        ended = chat.threading.Event()
        bot = chat.Telegram(TELEGRAM)
        wire, on = through((200, dict(ok=True, result={})))
        with on, patch.object(chat, "say") as said:
            chat.deliver(bot, dict(chat=float("inf"), text="bad"), ended)
            chat.deliver(bot, dict(chat="70", text="hi"), ended)
        said.assert_called_once_with(event="trouble", state="unexpected_reply")
        self.assertEqual(len(wire.sent), 1)
        self.assertEqual(wire.sent[0][3]["text"], "hi")

    def test_an_unexpected_answer_to_a_reply_is_reported(self):
        class Never:
            def wait(self, _):
                pass

        wire, on = through((200, dict(ok=True)))
        bot = chat.Telegram(TELEGRAM)
        with on, patch.object(chat, "say") as said:
            chat.deliver(bot, dict(chat="70", text="hi"), Never())
        said.assert_called_once_with(event="trouble", state="unexpected_reply")

    def test_a_reply_still_refused_after_the_last_retry_is_reported(self):
        class Waiting:
            def __init__(self):
                self.waits = []

            def wait(self, seconds):
                self.waits.append(seconds)

        class Busy:
            def send(self, *_):
                raise chat.Trouble("slow_down", 7)

        ended = Waiting()
        with patch.object(chat, "say") as said:
            chat.deliver(Busy(), dict(chat="1", text="hi"), ended)
        self.assertEqual(ended.waits, [7, 7])
        said.assert_called_once_with(event="trouble", state="slow_down")

    def test_mail_open_checks_the_inbox_once_while_smtp_is_down(self):
        counts = dict(opens=0, logins=0, logouts=0)

        class FakeIMAP:
            def login(self, *_):
                counts["logins"] += 1
                return ("OK", [b"logged in"])

            def select(self, *_args, **_kwargs):
                return ("OK", [b"1"])

            def logout(self):
                counts["logouts"] += 1

        def connect(*_args, **_kwargs):
            counts["opens"] += 1
            return FakeIMAP()

        box = chat.Email(EMAIL)
        with patch.object(chat.imaplib, "IMAP4_SSL", side_effect=connect), \
             patch("smtplib.SMTP_SSL.connect", side_effect=OSError("down")):
            for _ in range(5):
                self.trouble("offline", box.open)
        self.assertEqual(counts, dict(opens=1, logins=1, logouts=1))

    def test_mail_open_recovers_when_smtp_closes_on_quit(self):
        class FakeSMTP:
            closed = False

            def quit(self):
                raise chat.smtplib.SMTPServerDisconnected("gone")

            def close(self):
                self.closed = True

        box, smtp = chat.Email(EMAIL), FakeSMTP()
        with patch.object(box, "inbox", return_value=None), \
             patch.object(box, "leave"), \
             patch.object(box, "outgoing", return_value=smtp):
            about = box.open()
        self.assertEqual(about["chat"], "me@gmail.com")
        self.assertTrue(smtp.closed)

    def test_a_close_failure_does_not_hide_a_dropped_mail_connection(self):
        class FakeSMTP:
            def send_message(self, _letter):
                raise chat.smtplib.SMTPServerDisconnected("gone")

            def close(self):
                raise OSError("close failed")

        box, server = chat.Email(EMAIL), FakeSMTP()
        box.out = server
        with patch.object(box, "outgoing", return_value=server):
            self.trouble("offline", lambda: box.send("me@gmail.com", "hi", ""))
        self.assertIsNone(box.out)

    def test_a_rate_limited_reply_resumes_at_the_refused_part(self):
        class Never:
            def wait(self, _):
                pass

        text = "\n".join(letter * 3000 for letter in "abc")
        for kind, setup, size, key in [(chat.Telegram, TELEGRAM, 4000, "text"),
                                       (chat.Discord, DISCORD, 1900, "content"),
                                       (chat.Slack, SLACK, 3500, "text")]:
            parts = list(chat.pieces(text, size))
            self.assertGreater(len(parts), 2)
            fine = (200, dict(ok=True, result={}))
            wire, on = through(fine, (429, {}, {"Retry-After": "1"}), *[fine] * (len(parts) * 2))
            with on:
                bot = kind(setup)
                if kind is not chat.Telegram:
                    bot.room = "70"
                chat.deliver(bot, dict(chat="70", text=text), Never())
            # Only the refused part is asked for twice.
            self.assertEqual([row[3][key] for row in wire.sent], parts[:2] + parts[1:])

    def test_a_dropped_mail_sign_in_is_offline_and_not_a_bad_password(self):
        class FakeIMAP:
            left = 0

            def __init__(self, error):
                self.error = error

            def login(self, *_):
                raise self.error

            def logout(self):
                self.left += 1

        box = chat.Email(EMAIL)
        for error, state in [(chat.imaplib.IMAP4.abort("gone"), "offline"),
                             (chat.imaplib.IMAP4.error("refused"), "bad_secret")]:
            mail = FakeIMAP(error)
            with patch.object(chat.imaplib, "IMAP4_SSL", return_value=mail):
                self.trouble(state, box.inbox)
            self.assertEqual(mail.left, 1)

    def test_a_busy_mail_server_is_not_a_bad_password(self):
        box, error = chat.Email(EMAIL), chat.imaplib.IMAP4.error
        for answer, state in [(b"[UNAVAILABLE] try later", "slow_down"),
                              (b"[INUSE] mailbox busy", "slow_down"),
                              (b"[limit] too many connections", "slow_down"),
                              (b"[AUTHENTICATIONFAILED] no", "bad_secret")]:
            with patch.object(chat.imaplib, "IMAP4_SSL") as make:
                make.return_value.login.side_effect = error(answer)
                self.trouble(state, box.inbox)
            self.assertEqual(make.return_value.logout.call_count, 1)
        # Refused in the greeting, before any password was sent.
        with patch.object(chat.imaplib, "IMAP4_SSL", side_effect=error("* BYE busy")):
            self.trouble("offline", box.inbox)

    def test_a_temporary_smtp_sign_in_refusal_is_retried(self):
        class Never:
            def wait(self, _):
                pass

        box = chat.Email(EMAIL)
        busy = chat.smtplib.SMTPAuthenticationError(454, b"try later")
        wrong = chat.smtplib.SMTPAuthenticationError(535, b"bad password")
        with patch("smtplib.SMTP_SSL.connect", return_value=(220, b"")):
            for error, state in [(busy, "slow_down"), (wrong, "bad_secret")]:
                with patch("smtplib.SMTP_SSL.login", side_effect=error):
                    self.trouble(state, box.outgoing)
            with patch("smtplib.SMTP_SSL.login", side_effect=[busy, None]), \
                 patch("smtplib.SMTP_SSL.send_message") as sent:
                chat.deliver(box, dict(chat="me@gmail.com", text="hi"), Never())
        self.assertEqual(sent.call_count, 1)

    def test_a_mail_reply_is_sent_after_the_server_could_not_be_reached(self):
        class Never:
            def wait(self, _):
                pass

        with patch("smtplib.SMTP_SSL.connect", side_effect=[OSError("down"), (220, b"")]), \
             patch("smtplib.SMTP_SSL.login"), \
             patch("smtplib.SMTP_SSL.send_message") as sent, \
             patch.object(chat, "say") as said:
            chat.deliver(chat.Email(EMAIL), dict(chat="me@gmail.com", text="hi"), Never())
        self.assertEqual(sent.call_count, 1)
        said.assert_not_called()

    def test_a_chat_reply_is_sent_after_the_service_could_not_be_reached(self):
        class Down(Wire):
            down = True

            def connect(self):
                if self.down:
                    self.down = False
                    raise OSError("down")

            def request(self, *args):
                # The real one connects first when nobody has.
                self.connect()
                super().request(*args)

        class Never:
            def wait(self, _):
                pass

        wire = Down((200, dict(ok=True, result={})))
        with patch.object(chat.http.client, "HTTPSConnection", wire), \
             patch.object(chat, "say") as said:
            chat.deliver(chat.Telegram(TELEGRAM), dict(chat="70", text="hi"), Never())
        self.assertEqual([row[3]["text"] for row in wire.sent], ["hi"])
        said.assert_not_called()

    def test_a_busy_smtp_greeting_is_retried(self):
        class Never:
            def wait(self, _):
                pass

        replies = [(421, b"try later"), (220, b"")]
        with patch("smtplib.SMTP_SSL.connect", side_effect=replies), \
             patch("smtplib.SMTP_SSL.login"), \
             patch("smtplib.SMTP_SSL.send_message") as sent:
            chat.deliver(chat.Email(EMAIL), dict(chat="me@gmail.com", text="hi"), Never())
        self.assertEqual(sent.call_count, 1)

    def test_a_mail_reply_refused_for_now_is_sent_again(self):
        class Never:
            def wait(self, _):
                pass

        me, smtp = "me@gmail.com", chat.smtplib
        for error, tries in [(smtp.SMTPSenderRefused(421, b"busy", me), 2),
                             (smtp.SMTPRecipientsRefused({me: (451, b"later")}), 2),
                             (smtp.SMTPDataError(452, b"later"), 2),
                             (smtp.SMTPRecipientsRefused({me: (550, b"no")}), 1),
                             (smtp.SMTPDataError(554, b"no"), 1),
                             (smtp.SMTPServerDisconnected("gone"), 1)]:
            with patch("smtplib.SMTP_SSL.connect", return_value=(220, b"")), \
                 patch("smtplib.SMTP_SSL.login"), \
                 patch("smtplib.SMTP_SSL.send_message", side_effect=[error, {}]) as sent:
                chat.deliver(chat.Email(EMAIL), dict(chat=me, text="hi"), Never())
            self.assertEqual(sent.call_count, tries, repr(error))

    def test_a_failed_outgoing_sign_in_closes_the_socket(self):
        class FakeSMTP:
            def __init__(self):
                self.closed = 0

            def starttls(self, context=None):
                raise chat.smtplib.SMTPException("tls")

            def login(self, *_):
                raise chat.smtplib.SMTPAuthenticationError(535, b"no")

            def close(self):
                self.closed += 1

        ssl = FakeSMTP()
        with patch.object(chat.smtplib, "SMTP_SSL", return_value=ssl):
            self.trouble("bad_secret", chat.Email(EMAIL).outgoing)
        self.assertEqual(ssl.closed, 1)
        plain = FakeSMTP()
        with patch.object(chat.smtplib, "SMTP", return_value=plain):
            self.trouble("offline", chat.Email(dict(EMAIL, person="me@icloud.com")).outgoing)
        self.assertEqual(plain.closed, 1)

    def test_utf8_input_is_read_when_stdin_uses_another_encoding(self):
        class Fake:
            pause = 0.01

            def __init__(self):
                self.sent = []

            def open(self):
                return dict(name="spool", link="", chat=None)

            def read(self):
                return []

            def send(self, _chat, text, _reply):
                self.sent.append(text)

        link, left = Fake(), chat.threading.Event()
        text = "prüf pause"
        lines = (b'{"service": "fake"}\n' + json.dumps(
            dict(chat="1", text=text), ensure_ascii=False).encode("utf-8") + b"\n")
        stream = io.TextIOWrapper(io.BytesIO(lines), "ascii")
        with patch.dict(chat.SERVICES, fake=lambda _setup: link), \
             patch.object(chat.sys, "stdin", stream), \
             patch.object(chat.os, "_exit", lambda _code: left.set()), \
             patch.object(chat, "say"):
            chat.main()
            self.assertTrue(left.wait(5))
        self.assertEqual(link.sent, [text])

    def test_a_line_cut_short_by_the_engine_does_not_keep_the_adapter_alive(self):
        class Fake:
            pause, reads = 0.01, 0

            def __init__(self):
                self.sent = []

            def open(self):
                return dict(name="spool", link="", chat=None)

            def read(self):
                self.reads += 1
                if self.reads > 200:
                    raise AssertionError("still polling after the engine left")
                return []

            def send(self, _chat, text, _reply):
                self.sent.append(text)

        link, left = Fake(), chat.threading.Event()
        lines = b'{"service": "fake"}\n' \
                b'{"chat": "1", "te\n{"chat": "1", "text": "hi"}\n{"chat": "1", "text": "by\xc3'
        with patch.dict(chat.SERVICES, fake=lambda _setup: link), \
             patch.object(chat.sys, "stdin", io.TextIOWrapper(io.BytesIO(lines), "utf-8")), \
             patch.object(chat.os, "_exit", lambda _code: left.set()), \
             patch.object(chat, "say"):
            chat.main()
            self.assertTrue(left.wait(5))
        self.assertEqual(link.sent, ["hi"])

    def test_a_rate_limited_reply_stops_retrying_on_shutdown(self):
        class Fake:
            tries = 0

            def send(self, *_):
                self.tries += 1
                raise chat.Trouble("slow_down", 30)

        ended = chat.threading.Event()
        ended.set()
        fake = Fake()
        with patch.object(chat, "say") as said:
            chat.deliver(fake, dict(chat="1", text="hi"), ended)
        self.assertEqual(fake.tries, 1)
        said.assert_called_once_with(event="trouble", state="slow_down")

    def test_a_rate_limit_waits_as_long_as_the_body_says(self):
        _, on = through((429, dict(ok=False, parameters=dict(retry_after=45))))
        with on:
            bot = chat.Telegram(TELEGRAM)
            self.assertEqual(self.trouble("slow_down", lambda: bot.api("getMe")).wait, 45)

    def test_a_rate_limit_waits_as_long_as_a_service_body_says(self):
        _, on = through((429, dict(message="slow down", retry_after=4)))
        with on:
            bot = chat.Discord(DISCORD)
            trouble = self.trouble("slow_down", lambda: bot.api("GET", "/users/@me"))
        self.assertEqual(trouble.wait, 4)

    def test_a_zero_retry_after_waits_one_second_instead_of_thirty(self):
        _, on = through((429, dict(ok=False, parameters=dict(retry_after=0))))
        with on:
            bot = chat.Telegram(TELEGRAM)
            self.assertEqual(self.trouble("slow_down", lambda: bot.api("getMe")).wait, 1)

    def test_a_rate_limit_with_no_usable_delay_waits_thirty_seconds(self):
        bot = chat.Telegram(TELEGRAM)
        for delay in ([1], {"seconds": 1}, 10 ** 400, "nan", "inf", "-inf"): 
            _, on = through((429, dict(ok=False, parameters=dict(retry_after=delay))))
            with on:
                self.assertEqual(self.trouble("slow_down", lambda: bot.api("getMe")).wait, 30)

    def test_a_state_line_is_written_in_one_piece(self):
        class Out:
            def __init__(self):
                self.writes = []

            def write(self, text):
                self.writes.append(text)
                return len(text)

            def flush(self):
                pass

        out = Out()
        with patch.object(chat.sys, "stdout", out):
            chat.say(event="trouble", state="offline")
        line = json.dumps(dict(event="trouble", state="offline")) + "\n"
        self.assertEqual(out.writes, [line])

    def test_trust_loads_root_certificates_once(self):
        if hasattr(chat.trust, "cache_clear"):
            chat.trust.cache_clear()
            self.addCleanup(chat.trust.cache_clear)
        _, on = through((200, {}), (200, {}), (200, {}))
        with on, patch.object(chat.ssl, "SSLContext", wraps=chat.ssl.SSLContext) as make:
            for _ in range(3):
                chat.call("api.telegram.org", "GET", "/bot/getMe", {})
        self.assertEqual(make.call_count, 1)

    def test_a_rejected_inbox_select_is_offline_and_closes_the_connection(self):
        class FakeIMAP:
            left = 0

            def login(self, *_):
                return ("OK", [b"logged in"])

            def select(self, *_args, **_kwargs):
                return ("NO", [b"mailbox unavailable"])

            def logout(self):
                self.left += 1

        mail = FakeIMAP()
        with patch.object(chat.imaplib, "IMAP4_SSL", return_value=mail):
            self.trouble("offline", chat.Email(EMAIL).inbox)
        self.assertEqual(mail.left, 1)

    def test_a_rejected_mail_search_is_offline_and_closes_the_connection(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        mail = self.mailbox(8, 20, {})
        mail.left = 0
        mail.logout = lambda: setattr(mail, "left", mail.left + 1)
        mail.uid = lambda *_args: ("NO", [b"search unavailable"])
        with patch.object(box, "inbox", return_value=mail):
            self.trouble("offline", lambda: list(box.read()))
        self.assertEqual(mail.left, 1)

    def test_missing_mail_search_result_is_retried(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        mail = self.mailbox(8, 6, {5: self.letter(box)})
        uid = mail.uid
        for missing in ([], [None]):
            mail.uid = lambda *_args: ("OK", missing)
            with patch.object(box, "inbox", return_value=mail):
                self.trouble("offline", lambda: list(box.read()))
            self.assertEqual(box.after, 4)
        mail.uid = uid
        with patch.object(box, "inbox", return_value=mail):
            self.assertEqual([row["text"] for row in box.read()], ["status"])

    def test_idle_mail_polls_do_not_search_when_uidnext_has_not_moved(self):
        box = chat.Email(dict(EMAIL, cursor="8:40"))
        mail = self.mailbox(8, 41, {})
        with patch.object(box, "inbox", return_value=mail):
            for _ in range(3):
                self.assertEqual(list(box.read()), [])
        self.assertEqual(len(mail.searches), 0)

    def test_unrelated_mail_advances_the_cursor_and_stops_repeated_searches(self):
        box = chat.Email(dict(EMAIL, cursor="8:40"))
        mail = self.mailbox(8, 45, {})
        with patch.object(box, "inbox", return_value=mail):
            first = list(box.read())
            for _ in range(3):
                self.assertEqual(list(box.read()), [])
        self.assertEqual(first, [dict(event="cursor", cursor="8:44")])
        self.assertEqual(box.after, 44)
        self.assertEqual(len(mail.searches), 1)

    def test_ignored_mail_advances_the_stored_cursor(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        ignored = self.letter(box, Auto_Submitted="auto-replied")
        mail = self.mailbox(8, 6, {5: ignored})
        with patch.object(box, "inbox", return_value=mail):
            rows = list(box.read())
        self.assertEqual(rows, [dict(event="cursor", cursor="8:5")])
        self.assertEqual(box.after, 5)

    def test_closing_stdin_stops_retrying_a_failed_open(self):
        class Fake:
            opens = 0

            def open(self):
                self.opens += 1
                raise chat.Trouble("offline", 30)

        link, left = Fake(), chat.threading.Event()
        lines = b'{"service": "fake"}\n'
        with patch.dict(chat.SERVICES, fake=lambda _setup: link), \
             patch.object(chat.sys, "stdin", io.TextIOWrapper(io.BytesIO(lines), "utf-8")), \
             patch.object(chat.os, "_exit", lambda _code: left.set()), \
             patch.object(chat, "say"):
            chat.main()
            self.assertTrue(left.wait(5))
        self.assertLessEqual(link.opens, 1)

    def test_a_lasting_trouble_is_said_once_until_the_service_answers(self):
        done, left = chat.threading.Event(), chat.threading.Event()

        class Fake:
            pause, reads = 0, 0

            def open(self):
                return dict(name="spool", link="", chat=None)

            def read(self):
                self.reads += 1
                if self.reads == 41:
                    return []
                if self.reads == 42:
                    done.set()
                raise chat.Trouble("offline", 0)

        class Engine:
            def __iter__(self):
                done.wait(5)
                return iter(())

        with patch.dict(chat.SERVICES, fake=lambda _setup: Fake()), \
             patch.object(chat.sys, "stdin", Engine()), \
             patch.object(chat.os, "_exit", lambda _code: left.set()), \
             patch.object(chat, "say") as said:
            chat.serve(dict(service="fake"))
            self.assertTrue(left.wait(5))
        states = [call.kwargs["state"] for call in said.call_args_list
                  if call.kwargs["event"] == "trouble"]
        self.assertEqual(states, ["offline", "offline"])

    def test_a_backed_up_typing_mark_is_not_sent(self):
        calls = []
        queued, sent, left = (chat.threading.Event() for _ in range(3))

        class Fake:
            pause = 0.01

            def open(self):
                queued.wait(5)
                return dict(name="spool", link="", chat=None)

            def read(self):
                return []

            def typing(self, _chat):
                calls.append("typing")

            def send(self, *_):
                calls.append("send")
                sent.set()

        class Engine:
            def __iter__(self):
                yield '{"chat": "1", "typing": true}\n'
                yield '{"chat": "1", "typing": true}\n'
                yield '{"chat": "1", "text": "hi"}\n'
                queued.set()
                sent.wait(5)

        with patch.dict(chat.SERVICES, fake=lambda _setup: Fake()), \
             patch.object(chat.sys, "stdin", Engine()), \
             patch.object(chat.os, "_exit", lambda _code: left.set()), \
             patch.object(chat, "say"):
            chat.serve(dict(service="fake"))
            self.assertTrue(left.wait(5))
        self.assertEqual(calls, ["send"])

    def test_another_chat_or_an_ack_is_not_skipped_as_a_typing_mark(self):
        calls = []
        queued, sent, left = (chat.threading.Event() for _ in range(3))

        class Fake:
            pause = 0.01

            def open(self):
                queued.wait(5)
                return dict(name="spool", link="", chat=None)

            def read(self):
                return []

            def confirm(self, _cursor):
                calls.append("ack")

            def typing(self, _chat):
                calls.append("typing")

            def send(self, *_):
                calls.append("send")
                sent.set()

        class Engine:
            def __iter__(self):
                yield '{"chat": "1", "typing": true}\n'
                yield '{"ack": "5", "typing": true}\n'
                yield '{"chat": "2", "text": "hi"}\n'
                queued.set()
                sent.wait(5)

        with patch.dict(chat.SERVICES, fake=lambda _setup: Fake()), \
             patch.object(chat.sys, "stdin", Engine()), \
             patch.object(chat.os, "_exit", lambda _code: left.set()), \
             patch.object(chat, "say"):
            chat.serve(dict(service="fake"))
            self.assertTrue(left.wait(5))
        self.assertEqual(calls, ["typing", "ack", "send"])

    def test_input_waits_until_the_link_is_open(self):
        calls, sent, left = [], chat.threading.Event(), chat.threading.Event()

        class Fake:
            pause, opens = 0.01, 0

            def open(self):
                self.opens += 1
                if self.opens == 1:
                    time.sleep(0.2)
                    raise chat.Trouble("offline", 0)
                calls.append("open")
                return dict(name="spool", link="", chat=None)

            def read(self):
                return []

            def confirm(self, _cursor):
                calls.append("ack")

            def send(self, *_):
                calls.append("send")
                sent.set()

        class Engine:
            def reconfigure(self, **_):
                pass

            def readline(self):
                return '{"service": "fake"}\n'

            def __iter__(self):
                yield '{"ack": "5"}\n'
                yield '{"chat": "1", "text": "hi"}\n'
                sent.wait(5)

        with patch.dict(chat.SERVICES, fake=lambda _setup: Fake()), \
             patch.object(chat.sys, "stdin", Engine()), \
             patch.object(chat.os, "_exit", lambda _code: left.set()), \
             patch.object(chat, "say"):
            chat.main()
            self.assertTrue(left.wait(5))
        self.assertEqual(calls, ["open", "ack", "send"])

    def test_discord_rejects_a_channel_id_that_could_change_the_request_path(self):
        bot = chat.Discord(DISCORD)
        for bad in ("../users/@me", "55/pins#x", "55?limit=1", "55\n"):
            wire, on = through((200, {}), (200, {}))
            with on:
                with self.assertRaises(ValueError):
                    bot.send(bad, "hi", "")
                with self.assertRaises(ValueError):
                    bot.typing(bad)
                bot.room = bad
                with self.assertRaises(ValueError):
                    list(bot.read())
            self.assertEqual(wire.sent, [])
        wire, on = through((200, dict(id="1")), (200, dict(username="spool")),
                           (200, dict(id="../users/@me")))
        with on, patch.object(chat, "say"):
            with self.assertRaises(ValueError):
                bot.open()
        self.assertEqual(len(wire.sent), 3)

    def test_discord_asks_who_it_is_once_while_it_cannot_reach_you(self):
        wire, on = through((200, dict(id="1")), (200, dict(username="spool")),
                           (403, {}), (403, {}), (200, dict(id="55")))
        bot = chat.Discord(DISCORD)
        with on, patch.object(chat, "say"):
            for _ in range(2):
                self.trouble("cannot_reach_you", bot.open)
            self.assertEqual(bot.open()["name"], "spool")
        self.assertEqual([row[2] for row in wire.sent],
                         ["/api/v10/applications/@me", "/api/v10/users/@me"]
                         + ["/api/v10/users/@me/channels"] * 3)

    def test_discord_says_its_invite_once_while_it_cannot_reach_you(self):
        wire, on = through((200, dict(id="1")), (200, dict(username="spool")),
                           *[(403, {})] * 10, (200, dict(id="55")))
        bot = chat.Discord(DISCORD)
        with on, patch.object(chat, "say") as said:
            for _ in range(10):
                self.trouble("cannot_reach_you", bot.open)
            self.assertEqual(bot.open()["chat"], "55")
        said.assert_called_once_with(
            event="invite",
            link="https://discord.com/oauth2/authorize?client_id=1&scope=bot&permissions=0")

    def test_slack_asks_who_it_is_once_while_it_cannot_reach_you(self):
        closed = (200, dict(ok=False, error="channel_not_found"))
        wire, on = through((200, dict(ok=True, user="spool", team_id="T1")), closed, closed,
                           (200, dict(ok=True, channel=dict(id="D1"))))
        bot = chat.Slack(SLACK)
        with on:
            for _ in range(2):
                self.trouble("cannot_reach_you", bot.open)
            self.assertEqual(bot.open(), dict(
                name="spool", chat="D1",
                link="https://slack.com/app_redirect?team=T1&channel=D1"))
        self.assertEqual([row[2] for row in wire.sent],
                         ["/api/auth.test"] + ["/api/conversations.open"] * 3)

    def test_service_json_too_deep_to_parse_is_offline(self):
        _, on = through((200, b"[]"))
        with on, patch.object(chat.json, "loads", side_effect=RecursionError):
            self.trouble("offline", lambda: chat.call(
                "api.telegram.org", "GET", "/x", {}))

    def test_a_rate_limit_with_json_too_deep_to_parse_waits_thirty_seconds(self):
        _, on = through((429, b"[]"))
        with on, patch.object(chat.json, "loads", side_effect=RecursionError):
            self.assertEqual(
                self.trouble("slow_down", lambda: chat.call(
                    "api.telegram.org", "POST", "/bot/getMe", {})).wait,
                30,
            )

    def test_a_reply_recovers_when_https_setup_fails_before_sending(self):
        wire = Wire((200, dict(ok=True, result={})))
        wire.host = "api.telegram.org"
        ended = chat.threading.Event()
        with patch.object(chat.http.client, "HTTPSConnection",
                          side_effect=[OSError("unavailable"), wire]) as make, \
             patch.object(ended, "wait", return_value=False), \
             patch.object(chat, "say") as said:
            chat.deliver(chat.Telegram(TELEGRAM), dict(chat="70", text="hi"), ended)
        self.assertEqual(make.call_count, 2)
        self.assertEqual([row[3]["text"] for row in wire.sent], ["hi"])
        said.assert_not_called()

    def test_a_failed_https_connection_is_offline_and_the_next_request_works(self):
        with patch.object(chat.http.client, "HTTPSConnection", side_effect=OSError("unavailable")):
            self.trouble("offline", lambda: chat.call("discord.com", "GET", "/api/v10/x", {}))
        wire, on = through((200, dict(ok=True)))
        with on:
            self.assertEqual(chat.call("discord.com", "GET", "/api/v10/x", {}),
                             (200, dict(ok=True)))
        self.assertEqual(len(wire.sent), 1)

    def test_call_reuses_https_connection_across_requests(self):
        class CountingWire(Wire):
            opens = 0

            def __call__(self, host, port, timeout, context):
                self.opens += 1
                return super().__call__(host, port, timeout, context)

        wire = CountingWire(*[(200, dict(ok=True))] * 20)
        with patch.object(chat.http.client, "HTTPSConnection", wire):
            for _ in range(20):
                self.assertEqual(chat.call("discord.com", "GET", "/api/v10/users/@me", {}),
                                 (200, dict(ok=True)))
        self.assertEqual(wire.opens, 1)
        self.assertEqual(len(wire.sent), 20)

    def test_an_oserror_during_inbox_sign_in_closes_the_connection(self):
        class FakeIMAP:
            left = 0

            def login(self, *_):
                raise OSError("timed out")

            def logout(self):
                self.left += 1

        mail = FakeIMAP()
        with patch.object(chat.imaplib, "IMAP4_SSL", return_value=mail):
            self.trouble("offline", chat.Email(EMAIL).inbox)
        self.assertEqual(mail.left, 1)

    def test_a_shut_idle_link_is_replaced_and_never_asked(self):
        # A link the server shut while it waited: ready to read and empty.
        class Shut:
            asked = 0

            def __init__(self):
                end, self.sock = socket.socketpair()
                end.close()

            def request(self, *_):
                self.asked += 1

            def getresponse(self):
                raise chat.http.client.RemoteDisconnected("shut")

            def close(self):
                self.sock.close()

        wire, on = through((200, dict(ok=True)))
        shut = Shut()
        with on:
            chat._POOL.conns = {"discord.com": (wire, shut)}
            # A reply is a POST and is not asked again, so it must not go on a
            # link that will get no answer.
            self.assertEqual(chat.call("discord.com", "POST", "/api/v10/x", {}),
                             (200, dict(ok=True)))
        self.assertEqual(shut.asked, 0)
        self.assertEqual(wire.sent, [("discord.com", "POST", "/api/v10/x", None, {})])

    def test_closing_stdin_with_queued_input_stops_when_open_fails(self):
        class Fake:
            def open(self):
                raise chat.Trouble("offline", 30)

            def send(self, *_):
                raise AssertionError("sent before open")

        link, left = Fake(), chat.threading.Event()
        lines = b'{"service": "fake"}\n{"chat": "1", "text": "hi"}\n'
        with patch.dict(chat.SERVICES, fake=lambda _setup: link), \
             patch.object(chat.sys, "stdin", io.TextIOWrapper(io.BytesIO(lines), "utf-8")), \
             patch.object(chat.os, "_exit", lambda _code: left.set()), \
             patch.object(chat, "say"):
            chat.main()
            self.assertTrue(left.wait(1))

    def test_email_reuses_imap_connection_across_polls(self):
        counts = dict(opens=0, logins=0, selects=0, logouts=0)
        created = []

        class FakeIMAP:
            def __init__(self):
                self.broken = False

            def login(self, *_):
                counts["logins"] += 1
                return ("OK", [b"logged in"])

            def select(self, *_args, **_kwargs):
                counts["selects"] += 1
                if self.broken:
                    raise chat.imaplib.IMAP4.abort("gone")
                return ("OK", [b"1"])

            def response(self, name):
                values = {"UIDVALIDITY": b"8", "UIDNEXT": b"41"}
                return ("OK", [values.get(name)])

            def logout(self):
                counts["logouts"] += 1

        def connect(*_args, **_kwargs):
            counts["opens"] += 1
            mail = FakeIMAP()
            created.append(mail)
            return mail

        box = chat.Email(dict(EMAIL, cursor="8:40"))
        with patch.object(chat.imaplib, "IMAP4_SSL", side_effect=connect):
            for _ in range(20):
                self.assertEqual(list(box.read()), [])
            self.assertEqual(counts, dict(opens=1, logins=1, selects=20, logouts=0))
            # A link dropped while idle is closed and replaced on the next poll.
            created[0].broken = True
            self.assertEqual(list(box.read()), [])
        self.assertEqual(counts, dict(opens=2, logins=2, selects=22, logouts=1))

    def test_mail_open_clears_the_cached_imap_connection_after_logout(self):
        class FakeIMAP:
            def __init__(self):
                self.logged_out = False
                self.selects = 0

            def login(self, *_):
                return ("OK", [b"logged in"])

            def select(self, *_args, **_kwargs):
                self.selects += 1
                if self.logged_out:
                    raise AssertionError("selected a logged-out connection")
                return ("OK", [b"1"])

            def logout(self):
                self.logged_out = True

        class FakeSMTP:
            def quit(self):
                pass

        first, second = FakeIMAP(), FakeIMAP()
        box = chat.Email(EMAIL)
        with patch.object(chat.imaplib, "IMAP4_SSL", side_effect=[first, second]), \
             patch.object(box, "outgoing", return_value=FakeSMTP()):
            box.open()
            self.assertIsNone(box.box)
            self.assertIs(box.inbox(), second)
        self.assertTrue(first.logged_out)
        self.assertEqual(first.selects, 1)

    def test_non_object_json_on_stdin_does_not_stop_replies_or_shutdown(self):
        class Fake:
            pause, reads = 0.01, 0

            def __init__(self):
                self.sent = []

            def open(self):
                return dict(name="spool", link="", chat=None)

            def read(self):
                self.reads += 1
                if self.reads > 200:
                    raise AssertionError("still polling after the engine left")
                return []

            def send(self, _chat, text, _reply):
                self.sent.append(text)

        link, left = Fake(), chat.threading.Event()
        deep = "[" * 10000 + "]" * 10000 + "\n"
        lines = (b'{"service": "fake"}\n[]\nnull\n' + deep.encode("ascii")
                 + b'{"chat": "1", "text": "hi"}\n')
        loads = json.loads

        def decode(line):
            if line == deep:
                raise RecursionError
            return loads(line)

        with patch.object(chat.json, "loads", side_effect=decode), \
             patch.dict(chat.SERVICES, fake=lambda _setup: link), \
             patch.object(chat.sys, "stdin", io.TextIOWrapper(io.BytesIO(lines), "utf-8")), \
             patch.object(chat.os, "_exit", lambda _code: left.set()), \
             patch.object(chat, "say"):
            chat.main()
            self.assertTrue(left.wait(5))
        self.assertEqual(link.sent, ["hi"])

    def test_email_reuses_smtp_connection_across_replies(self):
        counts = dict(opens=0, logins=0, noops=0, sent=0, closes=0)
        created = []

        class FakeSMTP:
            def __init__(self):
                self.broken = False

            def login(self, *_):
                counts["logins"] += 1

            def noop(self):
                counts["noops"] += 1
                if self.broken:
                    raise chat.smtplib.SMTPServerDisconnected("gone")
                return (250, b"ok")

            def send_message(self, _letter):
                counts["sent"] += 1

            def close(self):
                counts["closes"] += 1

        def connect(*_args, **_kwargs):
            counts["opens"] += 1
            server = FakeSMTP()
            created.append(server)
            return server

        box = chat.Email(EMAIL)
        with patch.object(chat.smtplib, "SMTP_SSL", side_effect=connect):
            for _ in range(20):
                box.send("me@gmail.com", "hi", "")
            self.assertEqual(counts, dict(opens=1, logins=1, noops=19, sent=20, closes=0))
            # A link dropped while idle is closed and replaced on the next reply.
            created[0].broken = True
            box.send("me@gmail.com", "hi", "")
        self.assertEqual(counts, dict(opens=2, logins=2, noops=20, sent=21, closes=1))

    def test_a_closed_idle_link_is_replaced_and_never_asked(self):
        class Closed:
            asked = 0

            def __init__(self):
                end, self.sock = socket.socketpair()
                end.close()
                self.sock.close()

            def request(self, *_):
                self.asked += 1

            def close(self):
                self.sock.close()

        wire, on = through((200, dict(ok=True)))
        closed = Closed()
        with on:
            chat._POOL.conns = {"discord.com": (wire, closed)}
            self.assertEqual(chat.call("discord.com", "POST", "/api/v10/x", {}),
                             (200, dict(ok=True)))
        self.assertEqual(closed.asked, 0)
        self.assertEqual(wire.sent, [("discord.com", "POST", "/api/v10/x", None, {})])

    def test_slack_catchup_reads_five_hundred_messages_in_one_request(self):
        now = int(time.time())
        all_rows = [dict(ts=f"{now}.{i:06d}", user=SLACK["person"], text=f"m{i}")
                    for i in range(500, 0, -1)]
        calls = 0

        class PagedSlack(Wire):
            def request(self, method, path, body, headers):
                nonlocal calls
                calls += 1
                super().request(method, path, body, headers)
                query = dict(part.split("=", 1) for part in path.split("?", 1)[1].split("&"))
                limit = int(query["limit"])
                start = int(query.get("cursor", "0"))
                page = all_rows[start:start + limit]
                more = start + limit < len(all_rows)
                nxt = str(start + limit) if more else ""
                self.replies.append((200, dict(
                    ok=True, messages=page, has_more=more,
                    response_metadata=dict(next_cursor=nxt),
                )))

        wire = PagedSlack()
        bot = chat.Slack(SLACK)
        bot.room = "D1"
        with patch.object(chat.http.client, "HTTPSConnection", wire):
            got = list(bot.read())
        self.assertEqual(len(got), 500)
        self.assertEqual(got[0]["text"], "m1")
        self.assertEqual(got[-1]["text"], "m500")
        self.assertEqual(calls, 1)

    def test_mail_without_a_message_id_does_not_overwrite_the_default_subject(self):
        box = chat.Email(EMAIL)
        m = EmailMessage()
        m["From"], m["To"] = "Me <me@gmail.com>", box.tagged
        m["Date"] = format_datetime(datetime.now(timezone.utc))
        m["Subject"] = "Fix auth"
        m.set_content("status\n")
        self.assertEqual(box.parse(bytes(m))["text"], "status")
        reply = box.letter("me@gmail.com", "Two jobs left.", "")
        self.assertEqual(reply["Subject"], "Spool")

    def test_an_imap_error_during_inbox_select_is_offline_and_not_a_bad_password(self):
        class FakeIMAP:
            left = 0

            def login(self, *_):
                return ("OK", [b"logged in"])

            def select(self, *_args, **_kwargs):
                raise chat.imaplib.IMAP4.error("mailbox error")

            def logout(self):
                self.left += 1

        mail = FakeIMAP()
        with patch.object(chat.imaplib, "IMAP4_SSL", return_value=mail):
            self.trouble("offline", chat.Email(EMAIL).inbox)
        self.assertEqual(mail.left, 1)

    def test_a_busy_inbox_select_is_slow_down_and_not_a_bad_password(self):
        class FakeIMAP:
            left = 0

            def login(self, *_):
                return ("OK", [b"logged in"])

            def select(self, *_args, **_kwargs):
                raise chat.imaplib.IMAP4.error("[UNAVAILABLE] try later")

            def logout(self):
                self.left += 1

        mail = FakeIMAP()
        with patch.object(chat.imaplib, "IMAP4_SSL", return_value=mail):
            trouble = self.trouble("slow_down", chat.Email(EMAIL).inbox)
            self.assertEqual(trouble.wait, 30)
        self.assertEqual(mail.left, 1)

    def test_trailing_skipped_chat_messages_are_stored(self):
        now = int(time.time())
        snow = ((now * 1000 - chat.Discord.epoch) << 22)
        rows = [dict(id=str(snow + 1), content="first", author=dict(id=DISCORD["person"])),
                dict(id=str(snow + 2), content="my own reply", author=dict(id="999"))]
        wire, on = through((200, rows))
        bot = chat.Discord(DISCORD)
        bot.room = "55"
        with on:
            got = list(bot.read())
        self.assertEqual([(row.get("text"), row["cursor"]) for row in got],
                         [("first", str(snow + 2))])

        rows = [dict(ts=f"{now}.000100", user="U99999999", text="bot"),
                dict(ts=f"{now}.000200", user=SLACK["person"], subtype="channel_join", text="x")]
        wire, on = through((200, dict(ok=True, messages=rows)))
        bot = chat.Slack(SLACK)
        bot.room = "D1"
        with on:
            self.assertEqual(list(bot.read()),
                             [dict(event="cursor", cursor=f"{now}.000200")])

    def test_telegram_rejects_a_recipient_that_would_be_changed(self):
        bot = chat.Telegram(TELEGRAM)
        with patch.object(bot, "api") as api:
            for bad in (True, 70.9):
                with self.assertRaises(ValueError):
                    bot.send(bad, "hi", "")
                with self.assertRaises(ValueError):
                    bot.typing(bad)
            api.assert_not_called()
            bot.send(70, "hi", "")
            bot.typing("70")
        self.assertEqual(api.call_count, 2)

    def test_replies_cannot_be_sent_to_a_group_or_another_room(self):
        wire, on = through((200, dict(ok=True, result={})))
        bot = chat.Telegram(TELEGRAM)
        with on:
            with self.assertRaises(ValueError):
                bot.send("-70", "hi", "")
            with self.assertRaises(ValueError):
                bot.typing("-70")
        self.assertEqual(wire.sent, [])

        wire, on = through((200, {}))
        bot = chat.Discord(DISCORD)
        bot.room = "55"
        with on:
            with self.assertRaises(ValueError):
                bot.send("66", "hi", "")
            with self.assertRaises(ValueError):
                bot.typing("66")
        self.assertEqual(wire.sent, [])

        wire, on = through((200, dict(ok=True)))
        bot = chat.Slack(SLACK)
        bot.room = "D1"
        with on:
            with self.assertRaises(ValueError):
                bot.send("D2", "hi", "")
        self.assertEqual(wire.sent, [])

    def test_discord_catchup_reads_five_hundred_messages_in_one_poll(self):
        now = int(time.time())
        snow = ((now * 1000 - chat.Discord.epoch) << 22)
        all_rows = [dict(id=str(snow + i), content=f"m{i}", author=dict(id=DISCORD["person"]))
                    for i in range(1, 501)]

        class PagedDiscord(Wire):
            def request(self, method, path, body, headers):
                super().request(method, path, body, headers)
                query = dict(part.split("=", 1) for part in path.split("?", 1)[1].split("&"))
                after, limit = int(query["after"]), int(query["limit"])
                page = [row for row in all_rows if int(row["id"]) > after][:limit]
                self.replies.append((200, list(reversed(page))))

        wire = PagedDiscord()
        bot = chat.Discord(dict(DISCORD, cursor=str(snow)))
        bot.room = "55"
        got, polls = [], 0
        with patch.object(chat.http.client, "HTTPSConnection", wire):
            while len(got) < 500:
                polls += 1
                got.extend(bot.read())
        self.assertEqual(polls, 1)
        self.assertEqual(len(got), 500)
        self.assertEqual(got[0]["text"], "m1")
        self.assertEqual(got[-1]["text"], "m500")
        self.assertEqual(bot.after, snow + 500)


    def test_mail_replies_stay_threaded_after_a_restart(self):
        box = chat.Email(EMAIL)
        box.parse(self.letter(box, Subject="Fix auth"))
        restarted = chat.Email(EMAIL)
        reply = restarted.letter("me@gmail.com", "Two jobs left.", "<a1@mail>")
        self.assertEqual(reply["In-Reply-To"], "<a1@mail>")
        self.assertEqual(reply["References"], "<a1@mail>")

    def test_truncated_or_empty_setup_line_exits_cleanly(self):
        for raw in (b"", b'{"service": "te', b"null\n", b"[]\n"):
            with patch.object(chat.sys, "stdin", io.TextIOWrapper(io.BytesIO(raw), "utf-8")), \
                 patch.object(chat, "say") as said:
                chat.main()
            said.assert_not_called()

    def test_setup_json_too_deep_to_parse_exits_cleanly(self):
        raw = ("[" * 10000 + "]" * 10000 + "\n").encode("ascii")
        with patch.object(chat.sys, "stdin", io.TextIOWrapper(io.BytesIO(raw), "utf-8")), \
             patch.object(chat.json, "loads", side_effect=RecursionError), \
             patch.object(chat, "say") as said, \
             patch.object(chat, "serve") as served:
            chat.main()
        said.assert_not_called()
        served.assert_not_called()

    def test_unknown_or_missing_service_in_setup_exits_cleanly(self):
        for raw in (b"{}\n", b'{"service": "unknown"}\n', b'{"service": []}\n'):
            with patch.object(chat.sys, "stdin", io.TextIOWrapper(io.BytesIO(raw), "utf-8")), \
                 patch.object(chat, "say") as said:
                chat.main()
            said.assert_not_called()

    def test_duplicate_automatic_mail_headers_are_still_ignored(self):
        box = chat.Email(EMAIL)
        for headers in ((("Auto-Submitted", "no"), ("Auto-Submitted", "auto-replied")),
                        (("X-Spool", ""), ("X-Spool", "1"))):
            m = EmailMessage()
            m["From"], m["To"] = "Me <me@gmail.com>", box.tagged
            m["Date"] = format_datetime(datetime.now(timezone.utc))
            m["Message-ID"], m["Subject"] = "<auto@mail>", "Spool"
            for key, value in headers:
                m[key] = value
            m.set_content("status\n")
            self.assertIsNone(box.parse(bytes(m)), headers)

    def test_mail_generation_splits_only_the_number_from_trailing_text(self):
        class Counted(str):
            pieces = 0

            def split(self, *args, **kwargs):
                parts = super().split(*args, **kwargs)
                Counted.pieces += len(parts)
                return parts

        mail = self.mailbox(8, 20, {})
        value = Counted("8" + " note" * 1000)
        mail.response = lambda _name: ("OK", [value])
        self.assertEqual(chat.Email.generation(mail, "UIDVALIDITY"), 8)
        self.assertEqual(Counted.pieces, 2)

    def test_malformed_mail_generation_is_offline_and_closes_the_connection(self):
        for bad in (b"", b"   ", b"bad", b"0", b"-1"):
            box = chat.Email(dict(EMAIL, cursor="8:4"))
            mail = self.mailbox(8, 20, {})
            mail.left = 0
            mail.logout = lambda m=mail: setattr(m, "left", m.left + 1)
            mail.response = lambda _name, v=bad: ("OK", [v])
            with patch.object(box, "inbox", return_value=mail):
                self.trouble("offline", lambda: list(box.read()))
            self.assertEqual(mail.left, 1, bad)

    def test_invalid_newest_mail_generation_does_not_fall_back_to_an_older_one(self):
        for bad in (b"0", b"-1", b"", b"   ", b"bad", None):
            box = chat.Email(dict(EMAIL, cursor="8:4"))
            mail = self.mailbox(8, 20, {})
            mail.left = 0
            mail.logout = lambda m=mail: setattr(m, "left", m.left + 1)
            mail.response = lambda _name, v=bad: ("OK", [b"9", v])
            with patch.object(box, "inbox", return_value=mail):
                self.trouble("offline", lambda: list(box.read()))
            self.assertEqual(box.validity, 8, bad)
            self.assertEqual(box.after, 4, bad)
            self.assertEqual(mail.left, 1, bad)

    def test_a_rebuilt_mailbox_clears_old_fetch_misses(self):
        box = chat.Email(dict(EMAIL, cursor="8:4"))
        old = self.mailbox(8, 6, {5: None})
        with patch.object(box, "inbox", return_value=old):
            for _ in range(chat.Email.fetches - 1):
                self.assertEqual(list(box.read()), [])
        rebuilt = self.mailbox(9, 5, {5: None})
        with patch.object(box, "inbox", return_value=rebuilt):
            rows = list(box.read())
        self.assertEqual(rows, [dict(event="cursor", cursor="9:4")])
        self.assertEqual(box.after, 4)
        self.assertEqual(box.misses, {5: 1})

    def test_rejected_mail_does_not_parse_its_html_body(self):
        box = chat.Email(EMAIL)
        with patch.object(chat, "html_text", wraps=chat.html_text) as parsed:
            for changes in (dict(From="Other <other@example.com>"),
                            dict(To="me@gmail.com"),
                            dict(Authentication_Results="mx.google.com; dmarc=fail"),
                            dict(Auto_Submitted="auto-replied"),
                            dict(X_Spool="1")):
                m = EmailMessage()
                rows = {"From": "Me <me@gmail.com>", "To": box.tagged, "Subject": "Spool",
                        "Date": format_datetime(datetime.now(timezone.utc)), "Message-ID": "<a1@mail>"}
                for key, value in {**rows, **{k.replace("_", "-"): v for k, v in changes.items()}}.items():
                    m[key] = value
                m.set_content("<p>status</p>", subtype="html")
                self.assertIsNone(box.parse(bytes(m)), changes)
        self.assertEqual(parsed.call_count, 0)

    def test_missing_or_non_string_setup_fields_report_trouble(self):
        for kind, setup, state in [
            (chat.Telegram, dict(service="telegram"), "bad_secret"),
            (chat.Telegram, dict(TELEGRAM, secret=None), "bad_secret"),
            (chat.Discord, dict(service="discord", person=DISCORD["person"]), "bad_secret"),
            (chat.Discord, dict(service="discord", secret=DISCORD["secret"]), "bad_person"),
            (chat.Slack, dict(service="slack", person=SLACK["person"]), "bad_secret"),
            (chat.Slack, dict(service="slack", secret=SLACK["secret"]), "bad_person"),
            (chat.Email, dict(EMAIL, person=None), "bad_person"),
            (chat.Email, dict(EMAIL, secret=None), "bad_secret"),
            (chat.Email, dict(EMAIL, tag=None), "bad_person"),
        ]:
            self.trouble(state, lambda kind=kind, setup=setup: kind(setup))

    def test_html_mail_stops_parsing_once_it_has_enough_text(self):
        fed = 0
        real = chat.HTMLParser.feed

        def counting(parser, data):
            nonlocal fed
            fed += len(data)
            return real(parser, data)

        raw = ("<p>" + "word " * 20 + "</p>\n") * 2000
        with patch.object(chat.HTMLParser, "feed", counting):
            text = chat.html_text(raw)
        self.assertEqual(chat.Email.fresh(text), chat.Email.fresh(
            (("word " * 20).strip() + "\n\n") * 200
        ))
        self.assertLess(fed, len(raw) // 10)

    def test_a_long_html_tag_is_not_read_again_for_every_chunk(self):
        scanned = 0
        real = chat.HTMLParser.feed

        def counting(parser, data):
            nonlocal scanned
            # What an earlier chunk left unfinished is read again with this one.
            scanned += len(parser.rawdata) + len(data)
            return real(parser, data)

        page = ('<p>status</p><img src="data:image/png;base64,' + "A" * 200000
                + '"><p>done</p>')
        with patch.object(chat.HTMLParser, "feed", counting):
            self.assertEqual(chat.html_text(page), "status\n\ndone")
        self.assertLess(scanned, 2 * len(page))

    def test_mail_leave_closes_the_socket_when_logout_fails(self):
        class FakeIMAP:
            closed = 0

            def __init__(self, error):
                self.error = error

            def logout(self):
                raise self.error

            def shutdown(self):
                self.closed += 1

        for error in (chat.imaplib.IMAP4.abort("gone"), OSError("broken pipe")):
            mail = FakeIMAP(error)
            chat.Email.leave(mail)
            self.assertEqual(mail.closed, 1)

    def test_fresh_skips_original_message_regex_on_normal_lines(self):
        text = "\n".join(f"line {i}" for i in range(100))
        with patch.object(chat.re, "fullmatch", wraps=chat.re.fullmatch) as matched:
            self.assertEqual(chat.Email.fresh(text), text)
        self.assertEqual(matched.call_count, 0)

    def test_discord_skips_messages_at_or_before_the_cursor(self):
        now = int(time.time())
        snow = ((now * 1000 - chat.Discord.epoch) << 22)
        rows = [dict(id=str(snow), content="seen", author=dict(id=DISCORD["person"])),
                dict(id=str(snow - 1), content="older", author=dict(id=DISCORD["person"])),
                dict(id=str(snow + 1), content="new", author=dict(id=DISCORD["person"])),
                dict(id=str(snow + 1), content="dup", author=dict(id=DISCORD["person"]))]
        _, on = through((200, rows))
        bot = chat.Discord(dict(DISCORD, cursor=str(snow)))
        bot.room = "55"
        with on:
            got = list(bot.read())
        self.assertEqual([m["text"] for m in got], ["new"])
        self.assertEqual(bot.after, snow + 1)

    def test_discord_skips_forwarded_text_but_stores_the_cursor(self):
        bot = chat.Discord(dict(DISCORD, cursor="1"))
        bot.room = "55"
        rows = [dict(id="2", content="status", author=dict(id=DISCORD["person"])),
                dict(id="3", content="stop", author=dict(id=DISCORD["person"]),
                     message_reference=dict(type=1, message_id="99", channel_id="66"),
                     message_snapshots=[dict(message=dict(content="stop"))])]
        with patch.object(bot, "api", return_value=rows):
            got = list(bot.read())
        self.assertEqual([m["text"] for m in got], ["status"])
        self.assertEqual(got[0]["cursor"], "3")
        self.assertEqual(bot.after, 3)
        with patch.object(bot, "api", return_value=[dict(rows[1], id="4")]):
            self.assertEqual(list(bot.read()), [dict(event="cursor", cursor="4")])

    def test_discord_reads_from_an_explicit_zero_cursor(self):
        bot = chat.Discord(dict(DISCORD, cursor=0))
        bot.room = "55"
        row = dict(id="1", content="saved", author=dict(id=DISCORD["person"]))
        with patch.object(bot, "api", return_value=[row]):
            self.assertEqual([m["text"] for m in bot.read()], ["saved"])
        self.assertEqual(bot.after, 1)

    def test_discord_negative_fractional_cursors_fall_back_to_a_fresh_start(self):
        with patch.object(chat.time, "time", return_value=1700000000):
            recent = (1700000000 * 1000 - 600_000 - chat.Discord.epoch) << 22
            for cursor in (-0.5, -0.000001, -1.5):
                bot = chat.Discord(dict(DISCORD, cursor=cursor))
                self.assertEqual(bot.after, recent)

    def test_discord_boolean_cursors_fall_back_to_a_fresh_start(self):
        with patch.object(chat.time, "time", return_value=1700000000):
            recent = (1700000000 * 1000 - 600_000 - chat.Discord.epoch) << 22
            for cursor in (True, False):
                bot = chat.Discord(dict(DISCORD, cursor=cursor))
                self.assertEqual(bot.after, recent)

    def test_slack_boolean_cursors_fall_back_to_a_fresh_start(self):
        with patch.object(chat.time, "time", return_value=1700000000):
            for cursor in (True, False):
                bot = chat.Slack(dict(SLACK, cursor=cursor))
                self.assertEqual(bot.after, "1699999400.000000")

    def test_slack_numeric_cursors_are_sent_in_timestamp_form(self):
        for cursor, want in (("1e3", "1000.000000"), (1000, "1000.000000"),
                             ("1000.5", "1000.500000"), ("1000.0000009", "1000.000000"),
                             (1000.0000009, "1000.000000"),
                             ("1700000000.000100", "1700000000.000100")):
            self.assertEqual(chat.Slack(dict(SLACK, cursor=cursor)).after, want)

    def test_slack_skips_bot_messages_but_stores_the_cursor(self):
        bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
        bot.room = "D1"
        rows = [dict(ts="1001.000001", user=SLACK["person"], text="status"),
                dict(ts="1002.000001", user=SLACK["person"], bot_id="B00000001", text="stop")]
        with patch.object(bot, "api", return_value=dict(messages=rows)):
            got = list(bot.read())
        self.assertEqual([m["text"] for m in got], ["status"])
        self.assertEqual(got[0]["cursor"], "1002.000001")
        self.assertEqual(bot.after, "1002.000001")
        with patch.object(bot, "api", return_value=dict(messages=[dict(rows[1], ts="1003.000001")])):
            self.assertEqual(list(bot.read()), [dict(event="cursor", cursor="1003.000001")])

    def test_slack_skips_text_an_app_posted_as_the_owner(self):
        bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
        bot.room = "D1"
        rows = [dict(ts="1001.000001", user=SLACK["person"], text="status"),
                dict(ts="1002.000001", user=SLACK["person"], app_id="A00000001",
                     text="stop")]
        with patch.object(bot, "api", return_value=dict(messages=rows)):
            got = list(bot.read())
        self.assertEqual([m["text"] for m in got], ["status"])
        self.assertEqual(got[0]["cursor"], "1002.000001")
        self.assertEqual(bot.after, "1002.000001")

    def test_slack_reads_the_words_on_a_file_the_owner_sends(self):
        bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
        bot.room = "D1"
        rows = [dict(ts="1001.000001", user=SLACK["person"], subtype="file_share",
                     files=[dict(id="F00000001")], text="status"),
                dict(ts="1002.000001", user=SLACK["person"], subtype="channel_join",
                     text="stop")]
        with patch.object(bot, "api", return_value=dict(messages=rows)):
            got = list(bot.read())
        self.assertEqual([m["text"] for m in got], ["status"])
        self.assertEqual(got[0]["cursor"], "1002.000001")

    def test_slack_reads_a_thread_reply_also_sent_to_the_chat(self):
        bot = chat.Slack(dict(SLACK, cursor="1000.000000"))
        bot.room = "D1"
        rows = [dict(ts="1001.000001", user=SLACK["person"], subtype="thread_broadcast",
                     thread_ts="999.000001", text="status"),
                dict(ts="1002.000001", user=SLACK["person"], subtype="thread_broadcast",
                     thread_ts="999.000001", app_id="A00000001", text="stop")]
        with patch.object(bot, "api", return_value=dict(messages=rows)):
            got = list(bot.read())
        self.assertEqual([m.get("text") for m in got], ["status"])
        self.assertEqual(got[0]["cursor"], "1002.000001")

    def test_a_malformed_cursor_falls_back_to_a_fresh_start(self):
        for bad in ("bad", "nan", "inf", [], -1, "-1"):
            self.assertEqual(chat.Telegram(dict(TELEGRAM, cursor=bad)).after, 0)
            discord = chat.Discord(dict(DISCORD, cursor=bad))
            self.assertIsInstance(discord.after, int)
            self.assertGreater(discord.after, 0)
            slack = chat.Slack(dict(SLACK, cursor=bad))
            self.assertRegex(slack.after, r"^[0-9]+\.000000$")
            mail = chat.Email(dict(EMAIL, cursor=bad))
            self.assertIsNone(mail.validity)
            self.assertEqual(mail.after, 0)
        for bad in ("8:bad", "-8:4", "8:-4", "0:4"):
            mail = chat.Email(dict(EMAIL, cursor=bad))
            self.assertIsNone(mail.validity)
            self.assertEqual(mail.after, 0)


if __name__ == "__main__":
    unittest.main()
