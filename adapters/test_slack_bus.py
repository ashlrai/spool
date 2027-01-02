"""Offline delivery proofs through the official API boundary and real local CLI."""
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import ANY, patch

import slack_bus as bus


TOKEN = "synthetic-readonly"
USER = "U0000000000"
ROUTE = dict(transport="slack", workspace="T0000000000", target="C0000000000")
BODY = "PRIVATE_HANDOFF"
BIN = Path(os.getenv("SPOOL_BIN", "target/debug/spool")).absolute()


class SlackTests(unittest.TestCase):
    def setUp(self):
        bus._CONNECTION = None
        self.addCleanup(setattr, bus, "_CONNECTION", None)

    def test_channel_time_comes_from_one_https_date_and_not_the_json_body(self):
        header = "Sun, 06 Nov 1994 08:49:37 GMT"
        self.assertEqual(bus.service_time(header), 784111777)
        for value in [None, 123, header + ", " + header, "?" * 29, header.replace("GMT", "UTC")]:
            self.assertIsNone(bus.service_time(value))
        # Use the real transport code with an isolated HTTP fixture.
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":true,"_service_time":123}'
            response.getheader.return_value = header
            self.assertEqual(bus.api(TOKEN, "conversations.info", {})["_service_time"], 784111777)
            response.getheader.assert_called_once_with("Date")
            response.getheader.return_value = None
            self.assertIsNone(bus.api(TOKEN, "conversations.info", {})["_service_time"])

    def test_display_names_skip_slack_tokens_and_keep_ordinary_words(self):
        labels = {}
        bus._label(labels, "workspace_name", "ops xapp-1234567890")
        bus._label(labels, "sender_name", "xoxb-123456789012-abcdefghijklmnop")
        bus._label(labels, "channel_name", "linuxapp-configuration")
        self.assertEqual(labels, {"channel_name": "linuxapp-configuration"})

    def test_private_display_names_are_optional_and_never_allow_links_or_controls(self):
        labels = {}
        for value in ("", " ", " #unexpected", "<@U0000001>", "a\nb", "https://example.org/",
                      "x" * 81, "team\u202eops", "qa\u200b", 0, {}, None):
            bus._label(labels, "channel_name", value)
        self.assertEqual(labels, {})
        bus._label(labels, "channel_name", "développement_42")
        self.assertEqual(labels, {"channel_name": "développement_42"})


    def test_clear_mail_lengths_do_not_copy_text_to_count_utf8_bytes(self):
        calls = []

        class Counted(str):
            def encode(self, encoding="utf8", errors="strict"):
                calls.append(len(self))
                return super().encode(encoding, errors)

        cases = [(Counted("answer"), True),
                 (Counted("π" * (bus.LONGEST // 4)), True),
                 (Counted("x" * (bus.LONGEST + 1)), False)]
        for text, expected in cases:
            with self.subTest(length=len(text)):
                self.assertIs(bus.mailable(text), expected)
        self.assertEqual(calls, [])
        exact = Counted("π" * (bus.LONGEST // 2))
        self.assertTrue(bus.mailable(exact))
        self.assertEqual(calls, [bus.LONGEST // 2])

    def test_printable_mail_skips_per_character_iteration(self):
        steps = 0

        class Counted(str):
            def __iter__(self):
                nonlocal steps
                for ch in super().__iter__():
                    steps += 1
                    yield ch

        self.assertTrue(bus.mailable(Counted("a" * bus.LONGEST)))
        self.assertEqual(steps, 0)
        self.assertTrue(bus.mailable(Counted("line one\n\tline two")))
        self.assertFalse(bus.mailable(Counted("answer\x1b[2J")))

    def test_clock_mismatch_names_missing_time_or_skew_and_the_next_step(self):
        channel = dict(id=ROUTE["target"], is_member=True, is_archived=False, is_ext_shared=False)
        cases = [(None, {"cause": "missing_service_time", "next": "retry"}),
                 (1699999970, {"service_time_skew_seconds": -30, "next": "sync_clock"})]
        for stamp, details in cases:
            responses = [{"team_id": ROUTE["workspace"], "user_id": USER},
                         {"channel": channel, "_service_time": stamp}]
            with self.subTest(stamp=stamp), patch.object(bus, "api", side_effect=responses), \
                    patch.object(bus.time, "time", return_value=1700000000):
                with self.assertRaisesRegex(bus.Hold, "clock_mismatch") as held:
                    bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"], posting=True)
            self.assertEqual(held.exception.details, details)

    def test_channel_not_approved_names_the_cause_and_the_next_step(self):
        base = dict(id=ROUTE["target"], is_member=True, is_archived=False, is_ext_shared=False)
        cases = [
            ({"id": "C2222222222"}, {"cause": "channel_mismatch", "next": "rebind_channel"}),
            ({"is_member": False}, {"cause": "not_in_channel", "next": "invite_sender"}),
            ({"is_archived": True}, {"cause": "channel_archived", "next": "rebind_channel"}),
            ({"is_im": True}, {"cause": "direct_message", "next": "rebind_channel"}),
            ({"is_ext_shared": True}, {"cause": "shared_channel", "next": "rebind_channel"}),
            # Nobody can be invited to an archived channel, so that cause comes first.
            ({"is_member": False, "is_archived": True}, {"cause": "channel_archived", "next": "rebind_channel"}),
            # A shared channel must be rebound, not joined, so that cause comes first.
            ({"is_member": False, "is_ext_shared": True}, {"cause": "shared_channel", "next": "rebind_channel"}),
        ]
        for override, details in cases:
            with self.subTest(override=override), \
                    patch.object(bus, "identity", return_value=USER), \
                    patch.object(bus, "api", return_value={"channel": dict(base, **override)}):
                with self.assertRaisesRegex(bus.Hold, "channel_not_approved") as held:
                    bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"])
            self.assertEqual(held.exception.details, details)
        # Slack's IM object has is_im and no is_member, so there is nobody to invite.
        im = {"id": ROUTE["target"], "is_im": True}
        details = {"cause": "direct_message", "next": "rebind_channel"}
        with patch.object(bus, "identity", return_value=USER), \
                patch.object(bus, "api", return_value={"channel": im}):
            with self.assertRaisesRegex(bus.Hold, "channel_not_approved") as held:
                bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"])
        self.assertEqual(held.exception.details, details)


    def test_a_direct_message_id_reaches_the_channel_approval_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            pool = root / "pool.json"
            spool = root / "spool"
            pool.write_text("{}")
            spool.write_text("")
            local = bus.Local(SimpleNamespace(expect_pool="0" * 64, pool=pool, spool=spool))
            target = "D0000000000"
            packet = dict(ROUTE, version=1, pool_sha256="0" * 64, id="issue",
                          target=target, text=BODY, expect="2" * 64)
            completed = SimpleNamespace(returncode=0, stdout=json.dumps(packet).encode("utf8"))
            channel = {"id": target, "is_im": True}
            responses = {"auth.test": {"team_id": ROUTE["workspace"], "user_id": USER},
                         "conversations.info": {"channel": channel}}

            def service(token, method, params):
                return responses[method]

            with patch.object(bus.subprocess, "run", return_value=completed), \
                    patch.object(bus, "api", side_effect=service) as api:
                with self.assertRaisesRegex(bus.Hold, "channel_not_approved") as held:
                    bus.publish(local, TOKEN, "issue", packet["expect"], USER)
            self.assertEqual(held.exception.details,
                             {"cause": "direct_message", "next": "rebind_channel"})
            self.assertEqual([call.args[1] for call in api.call_args_list],
                             ["auth.test", "conversations.info"])

    def test_receive_parses_the_root_and_saved_cursor_once_each(self):
        root, after = (f"1700000000.00000{n}" for n in "12")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=after, expect="2" * 64)

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": []}) as api, \
                patch.object(bus, "stamp", wraps=bus.stamp) as stamps:
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(stamps.call_count, 2)
        self.assertEqual(api.call_args[0][2]["oldest"], after)
        self.assertEqual((result["matched"], result["after"]), (0, after))

    def test_threaded_posts_scan_their_parent_thread_from_the_post_boundary(self):
        parent = "1700000000.000001"
        posted = "1700000000.000100"
        answer = "1700000000.000101"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=posted,
                      thread=parent, text=BODY, page_sha256="1" * 64, after=None,
                      expect="2" * 64)
        parent_row = dict(ts=parent, thread_ts=parent, text="thread start")
        outbound = dict(ts=posted, thread_ts=parent, text=BODY)
        reply = dict(ts=answer, thread_ts=parent, text="answer")
        pages = []
        requests = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append((digest, data))
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        def service(token, method, args):
            self.assertEqual((token, method), (TOKEN, "conversations.replies"))
            requests.append(args)
            if args["ts"] != parent:
                return {"messages": []}
            after = args.get("oldest")
            rows = [parent_row] + [row for row in (outbound, reply)
                                   if after is None or row["ts"] > after]
            return {"messages": rows}

        local = SimpleNamespace(call=call)
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", side_effect=service):
            result = bus.receive(local, TOKEN, "issue")
        self.assertEqual(result["imported"], 1)
        self.assertEqual(result["after"], answer)
        self.assertEqual(requests[0]["ts"], parent)
        self.assertEqual(requests[0]["oldest"], posted)
        self.assertEqual(requests[0]["inclusive"], "false")
        self.assertEqual(pages[0][1]["rows"],
                         [dict(ROUTE, external_id=answer, thread=parent, text="answer")])


    def test_replies_without_the_thread_parent_never_enter_local_mail(self):
        root, answer = (f"1700000000.00000{n}" for n in "12")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        calls = []

        def call(action, msg, digest=None, data=None):
            calls.append(action)
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        row = dict(ts=answer, thread_ts=root, text="answer")
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": [row]}):
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(calls, ["thread"])

    def test_a_thread_parent_from_the_wrong_channel_holds_the_page(self):
        parent, posted, answer = ("1700000000.00000" + n for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=posted, thread=parent,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        rows = [dict(ts=parent, thread_ts=parent, text="start", channel="C9999999999"),
                dict(ts=answer, thread_ts=parent, text="answer")]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(pages, [])

    def test_an_edited_parent_from_another_author_does_not_block_the_thread(self):
        parent, posted, answer = ("1700000000.00000" + n for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=posted, thread=parent,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        rows = [dict(ts=parent, thread_ts=parent, text="start", edited={"ts": answer}),
                dict(ts=answer, thread_ts=parent, text="answer")]
        local = SimpleNamespace(call=call)
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(local, TOKEN, "issue")
            self.assertEqual((result["imported"], result["after"]), (1, answer))
            # An edit to our own post still holds the page.
            packet.update(external_id=parent, thread=None)
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.receive(local, TOKEN, "issue")

    def test_an_edited_reply_is_received_while_an_edited_post_still_holds_the_page(self):
        root, answer, later = (f"1700000000.00000{n}" for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        # A person fixes a typo before the next read, so Slack marks the reply edited.
        rows = [dict(ts=root, text=BODY),
                dict(ts=answer, thread_ts=root, text="fixed typo", user=USER, edited={"ts": later}),
                dict(ts=later, thread_ts=root, text="answer")]
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (2, later))
        self.assertEqual([row["text"] for row in pages[0]["rows"]], ["fixed typo", "answer"])
        self.assertEqual(pages[0]["rows"][0]["sender_sha256"], bus.sender_key(packet, USER))
        # Our own post must stay unedited.
        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
            bus.proof(packet, dict(ts=root, text=BODY, edited={"ts": answer}))

    def test_only_replies_with_slack_token_prefixes_need_a_redaction_scan(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        plain = ["example output " * 250 + str(n) for n in range(14)]

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            self.assertEqual([row["text"] for row in data["rows"]], plain + ["[redacted]"])
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        for token in ("xoxb-1234567890", "xapp-1234567890"):
            rows = [dict(ts=root, text=BODY)]
            rows.extend(dict(ts=f"1700000000.{n:06d}", thread_ts=root, text=text)
                        for n, text in enumerate(plain + [token], 2))
            with self.subTest(token=token), patch.object(bus, "connected", return_value=USER), \
                    patch.object(bus, "api", return_value={"messages": rows}), \
                    patch.object(bus, "re", wraps=bus.re) as regex:
                result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
                self.assertEqual(result["imported"], 15)
                self.assertEqual(regex.sub.call_count, 1)

    def test_slack_tokens_are_redacted_without_matching_inside_words(self):
        root, first, second, third = (f"1700000000.00000{n}" for n in "1234")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        key = "xoxb-123456789012-abcdefghijklmnop"
        prefix = "a" * (bus.LONGEST - len(bus.REST) - len(" [redacted]"))
        kept = "use branch linuxapp-configuration caféxapp-configuration cafe\u0301xapp-configuration"
        rows = [dict(ts=root, text=BODY),
                dict(ts=first, thread_ts=root, text=f"key: {key} 鍵は{key}"),
                dict(ts=second, thread_ts=root, text=kept),
                dict(ts=third, thread_ts=root, text=f"{prefix} {key} " + "b" * 100)]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (3, third))
        self.assertEqual([row["text"] for row in pages[0]["rows"]],
                         ["key: [redacted] 鍵は[redacted]", kept, prefix + " [redacted]" + bus.REST])

    def test_slack_webhook_urls_are_redacted_before_local_mail(self):
        hook = ("https://hooks.slack.com/services/T0000000000/B0000000000/"
                "abcdefghijklmnopqrstuvwx")
        self.assertEqual(bus.shown("post hook: " + hook, False), "post hook: [redacted]")
        ordinary = ("https://example.com/services/T0000000000/B0000000000/"
                    "abcdefghijklmnopqrstuvwx")
        self.assertEqual(bus.shown(ordinary, False), ordinary)

    def test_slack_webhook_scheme_and_host_are_redacted_in_any_letter_case(self):
        hook = ("HTTPS://HOOKS.SLACK.COM/services/T0000000000/B0000000000/"
                "abcdefghijklmnopqrstuvwx")
        self.assertEqual(bus.shown("post hook: " + hook, False),
                         "post hook: [redacted]")

    def test_slack_webhook_urls_with_explicit_https_port_are_redacted(self):
        for prefix in ("https://hooks.slack.com:443", "HTTPS://HOOKS.SLACK.COM:443"):
            hook = prefix + "/services/T0000000000/B0000000000/abcdefghijklmnopqrstuvwx"
            with self.subTest(prefix=prefix):
                self.assertEqual(bus.shown("post hook: " + hook, False),
                                 "post hook: [redacted]")

    def test_slack_tokens_after_url_or_log_escapes_are_redacted(self):
        key = "xoxb-123456789012-abcdefghijklmnop"
        for before in ("token%3D", "Bearer%20", "first\\n", "first\\r", "value\\t"):
            with self.subTest(before=before):
                self.assertEqual(bus.shown(before + key, False), before + "[redacted]")
        kept = "see a%20linuxapp-configuration"
        self.assertEqual(bus.shown(kept, False), kept)

    def test_long_replies_encode_only_the_part_local_mail_can_keep(self):
        calls = []

        class Counted(str):
            def __getitem__(self, key):
                return Counted(super().__getitem__(key))

            def encode(self, encoding="utf8", errors="strict"):
                calls.append(len(self))
                return super().encode(encoding, errors)

        text = "a" * 100000
        with patch.object(bus, "legible", side_effect=lambda value: Counted(value)):
            answer = bus.shown(text, False)
        self.assertEqual(calls, [bus.LONGEST])
        self.assertEqual(len(answer.encode("utf8")), bus.LONGEST)
        self.assertTrue(answer.endswith(bus.REST))

    def test_well_formed_unicode_replies_skip_the_decode_round_trip(self):
        calls = []

        class CountedBytes(bytes):
            def decode(self, encoding="utf8", errors="strict"):
                calls.append(len(self))
                return super().decode(encoding, errors)

        class Counted(str):
            def __getitem__(self, key):
                return Counted(super().__getitem__(key))

            def encode(self, encoding="utf8", errors="strict"):
                return CountedBytes(super().encode(encoding, errors))

        text = Counted("π" * (bus.LONGEST // 2))
        with patch.object(bus, "legible", side_effect=lambda value: value):
            self.assertEqual(bus.shown(text, False), text)
        self.assertEqual(calls, [])

    def test_plain_ascii_reply_pages_skip_utf8_encoding(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        calls = []

        class Counted(str):
            def __getitem__(self, key):
                return Counted(super().__getitem__(key))

            def encode(self, encoding="utf8", errors="strict"):
                calls.append(len(self))
                return super().encode(encoding, errors)

        plain = [Counted(f"example output {n}") for n in range(15)]
        rows = [dict(ts=root, text=BODY)]
        rows.extend(dict(ts=f"1700000000.{n:06d}", thread_ts=root, text=text)
                    for n, text in enumerate(plain, 2))

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            self.assertEqual([row["text"] for row in data["rows"]], plain)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "legible", side_effect=lambda value: value), \
                patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(result["imported"], 15)
        self.assertEqual(calls, [])

    def test_only_replies_with_ampersands_need_entity_decoding(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        calls = []

        class Counted(str):
            def replace(self, old, new, count=-1):
                calls.append(old)
                return Counted(super().replace(old, new, count))

        plain = [f"example output {n}" for n in range(14)]
        rows = [dict(ts=root, text=BODY)]
        rows.extend(dict(ts=f"1700000000.{n:06d}", thread_ts=root, text=Counted(text))
                    for n, text in enumerate(plain + ["a &lt; b &amp;&amp; c &gt; d"], 2))

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            self.assertEqual([row["text"] for row in data["rows"]], plain + ["a < b && c > d"])
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(result["imported"], 15)
        self.assertEqual(calls, ["&lt;", "&gt;", "&amp;"])

    def test_repeated_reply_senders_are_keyed_once_per_page(self):
        root = "1700000000.000001"
        first, second, third = (f"1700000000.00000{n}" for n in "234")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        rows = [dict(ts=root, text=BODY),
                dict(ts=first, thread_ts=root, text="first", user=USER),
                dict(ts=second, thread_ts=root, text="second", user=USER),
                dict(ts=third, thread_ts=root, text="third", user="U9999999999")]
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}), \
                patch.object(bus, "sender_key", wraps=bus.sender_key) as keys:
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(result["imported"], 3)
        self.assertEqual(keys.call_count, 2)
        first_key, second_key, third_key = (row["sender_sha256"] for row in pages[0]["rows"])
        self.assertEqual(first_key, second_key)
        self.assertNotEqual(first_key, third_key)

    def test_a_full_reply_page_without_an_end_marker_continues_from_the_last_receipt(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        rows = [dict(ts=root, text=BODY)]
        rows.extend(dict(ts=f"1700000000.0000{n:02d}", thread_ts=root, text=f"row-{n}")
                    for n in range(2, 17))
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api") as api:
            for count, more in ((13, False), (14, True), (15, True)):
                with self.subTest(replies=count):
                    api.return_value = {"messages": rows[:count + 1]}
                    result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
                    self.assertEqual((result["matched"], result["imported"]), (count, count))
                    self.assertEqual(result["after"], rows[count]["ts"])
                    self.assertIs(result["more"], more)
                    self.assertIs(pages[-1]["more"], more)

    def test_replies_also_sent_to_the_channel_are_received_and_do_not_block_the_thread(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        shared = dict(ts="1700000000.000002", thread_ts=root, text="shared", subtype="thread_broadcast")
        plain = dict(ts="1700000000.000003", thread_ts=root, text="plain")
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": [dict(ts=root, text=BODY), shared, plain]}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (2, plain["ts"]))
        self.assertEqual([row["text"] for row in pages[0]["rows"]], ["shared", "plain"])
        # Our own posts are never broadcast, so their receipts stay strict.
        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
            bus.proof(dict(packet, thread=root), dict(shared, text=BODY))

    def test_a_link_or_a_file_in_a_reply_does_not_stop_the_thread(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        reply = lambda n, text, **more: dict(ts=f"1700000000.00000{n}", thread_ts=root, text=text, **more)
        link = "See <https://example.com/log>"
        rows = [dict(ts=root, text=BODY),
                # Slack adds the preview. The sender wrote nothing of it.
                reply(2, link, attachments=[dict(title="PREVIEW", text="PREVIEW")]),
                reply(3, "", files=[dict(name="PRIVATE.log")], subtype="file_share"),
                reply(4, "The log.", files=[dict(name="PRIVATE.log")]),
                reply(5, "go on")]
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (4, rows[-1]["ts"]))
        file = "(A file came with this. It is only in Slack.)"
        self.assertEqual([row["text"] for row in pages[0]["rows"]],
                         [link, file, f"The log.\n{file}", "go on"])
        self.assertNotIn("PREVIEW", str(pages))
        self.assertNotIn("PRIVATE", str(pages))

    def test_a_file_note_survives_when_a_long_reply_is_shortened(self):
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        row = dict(ts="1700000000.000002", thread_ts=packet["external_id"],
                   text="a" * bus.LONGEST, files=[dict(name="PRIVATE.log")])
        text = bus.proof(packet, row, True)["text"]
        self.assertLessEqual(len(text.encode("utf8")), bus.LONGEST)
        self.assertTrue(text.endswith(bus.FILE + bus.REST))
        self.assertNotIn("PRIVATE", text)

    def test_identity_and_external_shares_are_checked_before_release(self):
        with patch.object(bus, "api", return_value={"team_id": "T1111111111"}) as api:
            with self.assertRaisesRegex(bus.Hold, "different_workspace"):
                bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"])
            self.assertEqual(api.call_count, 1)
        original = {"id": ROUTE["target"], "is_member": True, "is_ext_shared": False, "is_archived": False}
        for invalid in [{"id": "C2222222222"}, {"is_member": False}, {"is_archived": True},
                        {"is_ext_shared": True}, {"is_shared": True}, {"is_org_shared": True},
                        {"is_pending_ext_shared": True}, {"is_im": True}, {"is_mpim": True},
                        {"is_shared": 0}, {"is_im": []}, {"pending_shared": ""},
                        {"connected_team_ids": {}}]:
            with patch.object(bus, "api", return_value={"channel": dict(original, **invalid)}), \
                    patch.object(bus, "identity", return_value=USER):
                with self.assertRaisesRegex(bus.Hold, "channel_not_approved"):
                    bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"])

    def test_pending_external_team_lists_block_posting_job_text(self):
        packet = dict(ROUTE, text=BODY, expect="2" * 64)
        base = {"id": ROUTE["target"], "is_member": True, "is_archived": False,
                "is_ext_shared": False, "is_pending_ext_shared": False}
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kwargs: packet)
        for extra in ({}, {"pending_shared": []}, {"pending_connected_team_ids": []}):
            channel = dict(base, **extra)
            with self.subTest(extra=tuple(sorted(extra))), \
                    patch.object(bus, "identity", return_value=USER), \
                    patch.object(bus, "api", return_value={"channel": channel}):
                self.assertEqual(bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"]), USER)
        for key in ("pending_shared", "pending_connected_team_ids"):
            channel = dict(base, **{key: ["T9999999999"]})
            calls = []

            def service(token, method, params, channel=channel, calls=calls):
                calls.append((method, params))
                if method == "auth.test":
                    return {"team_id": ROUTE["workspace"], "user_id": USER}
                self.assertEqual(method, "conversations.info")
                return {"channel": channel}

            with self.subTest(key=key), patch.object(bus, "api", side_effect=service):
                with self.assertRaisesRegex(bus.Hold, "channel_not_approved"):
                    bus.publish(local, TOKEN, "issue", packet["expect"], USER)
                self.assertEqual([item[0] for item in calls], ["auth.test", "conversations.info"])
                self.assertNotIn(BODY, json.dumps([item[1] for item in calls]))

    def test_connected_external_team_lists_block_posting_job_text(self):
        packet = dict(ROUTE, text=BODY, expect="2" * 64)
        base = {"id": ROUTE["target"], "is_member": True, "is_archived": False,
                "is_ext_shared": False, "is_pending_ext_shared": False}
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kwargs: packet)
        for key in ("connected_team_ids", "connected_limited_team_ids", "shared_team_ids"):
            with self.subTest(empty=key), \
                    patch.object(bus, "identity", return_value=USER), \
                    patch.object(bus, "api", return_value={"channel": dict(base, **{key: []})}):
                self.assertEqual(bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"]), USER)
            calls = []

            def service(token, method, params, key=key, calls=calls):
                calls.append((method, params))
                if method == "auth.test":
                    return {"team_id": ROUTE["workspace"], "user_id": USER}
                self.assertEqual(method, "conversations.info")
                return {"channel": dict(base, **{key: ["T9999999999"]})}

            with self.subTest(key=key), patch.object(bus, "api", side_effect=service):
                with self.assertRaisesRegex(bus.Hold, "channel_not_approved"):
                    bus.publish(local, TOKEN, "issue", packet["expect"], USER)
                self.assertEqual([item[0] for item in calls], ["auth.test", "conversations.info"])
                self.assertNotIn(BODY, json.dumps([item[1] for item in calls]))

    def test_broken_connections_hold_as_service_unavailable(self):
        for method, failure in [
            ("request", TimeoutError()),
            ("getresponse", bus.http.client.HTTPException("closed")),
            ("read", ConnectionResetError()),
        ]:
            with self.subTest(method=method), patch.object(bus.http.client, "HTTPSConnection") as http:
                conn = http.return_value
                if method == "read":
                    conn.getresponse.return_value.status = 200
                    conn.getresponse.return_value.read.side_effect = failure
                else:
                    getattr(conn, method).side_effect = failure
                with self.assertRaisesRegex(bus.Hold, "service_unavailable"):
                    bus.api(TOKEN, "auth.test", {})
                conn.close.assert_called_once()

    def test_a_response_cut_off_mid_body_holds_as_service_unavailable(self):
        head = b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n"
        for sent in (b"", b'{"ok"'):
            sock = SimpleNamespace(makefile=lambda *args, sent=sent: io.BytesIO(head + sent))
            response = bus.http.client.HTTPResponse(sock)
            response.begin()
            with self.subTest(sent=sent), patch.object(bus.http.client, "HTTPSConnection") as http:
                http.return_value.getresponse.return_value = response
                with self.assertRaisesRegex(bus.Hold, "service_unavailable"):
                    bus.api(TOKEN, "auth.test", {})
                http.return_value.close.assert_called_once()

    def test_api_reuses_one_tls_context_across_calls(self):
        with patch.object(bus, "_CONTEXT", None, create=True), \
                patch.object(bus, "trust", wraps=bus.trust) as trust, \
                patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":true}'
            for _ in range(20):
                bus.api(TOKEN, "auth.test", {})
            self.assertEqual(http.call_count, 1)
            self.assertEqual(http.return_value.request.call_count, 20)
            http.return_value.close.assert_not_called()
            self.assertEqual(trust.call_count, 1)

    def test_json_rate_limits_keep_the_retry_delay(self):
        for code in ("ratelimited", "rate_limited"):
            with self.subTest(code=code), patch.object(bus.http.client, "HTTPSConnection") as http:
                response = http.return_value.getresponse.return_value
                response.status = 200
                response.read.return_value = json.dumps({"ok": False, "error": code}).encode("utf8")
                response.getheader.return_value = "17"
                with self.assertRaisesRegex(bus.Hold, "rate_limited") as held:
                    bus.api(TOKEN, "auth.test", {})
                self.assertEqual(held.exception.details, {"retry_after_seconds": 17})

    def test_rate_limit_output_carries_the_retry_after_second_count(self):
        stdout = io.StringIO()
        argv = ["slack_bus.py", "--spool", "/spool", "--pool", "/pool",
                "--expect-pool", "0" * 64, "--id", "issue", "check"]
        with patch.object(bus, "Local") as factory, \
                patch.object(bus.os, "getenv", return_value=TOKEN), \
                patch.object(bus.http.client, "HTTPSConnection") as http, \
                patch.object(sys, "argv", argv), \
                patch.object(sys, "stdout", stdout):
            factory.return_value.call.return_value = dict(ROUTE, text=BODY)
            response = http.return_value.getresponse.return_value
            response.status = 429
            response.getheader.return_value = "17"
            self.assertEqual(bus.main(), 2)
        self.assertEqual(json.loads(stdout.getvalue()), {
            "state": "rate_limited", "check_local_receipt": True, "retry_after_seconds": 17})

    def test_reconcile_required_output_keeps_the_pending_id_before_the_check_flag(self):
        stdout = io.StringIO()
        argv = ["slack_bus.py", "--spool", "/spool", "--pool", "/pool",
                "--expect-pool", "0" * 64, "--id", "issue", "replies"]
        with patch.object(bus, "Local"), \
                patch.object(bus, "receive", side_effect=bus.Hold("reconcile_required", id="pending")), \
                patch.object(sys, "argv", argv), \
                patch.object(sys, "stdout", stdout):
            self.assertEqual(bus.main(), 2)
        self.assertEqual(stdout.getvalue(),
                         '{"state": "reconcile_required", "id": "pending", "check_local_receipt": true}\n')

    def test_blank_or_whitespace_tokens_hold_as_missing_oauth_before_connecting(self):
        for token in (None, "", "   ", "xoxb-token ", " xoxb-token", "xoxb token", "xoxb\ntoken"):
            with self.subTest(token=token), patch.object(bus.http.client, "HTTPSConnection") as http:
                with self.assertRaisesRegex(bus.Hold, "missing_oauth"):
                    bus.api(token, "auth.test", {})
                http.assert_not_called()

    def test_missing_scope_names_the_scope_and_the_next_step(self):
        body = json.dumps({"ok": False, "error": "missing_scope",
                           "needed": "channels:read"}).encode("utf8")
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = body
            with self.assertRaisesRegex(bus.Hold, "missing_scope") as held:
                bus.api(TOKEN, "conversations.info", {})
        self.assertEqual(held.exception.details,
                         {"next": "grant_scope", "needed_scope": "channels:read"})

    def test_not_in_channel_names_the_invite_step_even_after_a_claim(self):
        body = json.dumps({"ok": False, "error": "not_in_channel"}).encode("utf8")
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = body
            with self.assertRaisesRegex(bus.Hold, "not_in_channel") as held:
                bus.api(TOKEN, "conversations.replies", {})
            self.assertEqual(held.exception.details, {"next": "invite_sender"})
            packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64)
            local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kw: packet)
            with patch.object(bus, "connected", return_value=(USER, 1700000000)):
                with self.assertRaisesRegex(bus.Hold, "not_in_channel") as held:
                    bus.publish(local, TOKEN, "issue", packet["expect"], USER)
            self.assertEqual(held.exception.details, {"next": "invite_sender"})

    def test_malformed_json_or_utf8_bodies_hold_as_invalid_receipt(self):
        for body in (b"", b"<html>error</html>", b'{"ok":', b"\xff"):
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.decode(body)

    def test_unusable_tokens_hold_as_invalid_auth_and_unknown_errors_stay_generic(self):
        for code, state in [("token_expired", "invalid_auth"), ("account_inactive", "invalid_auth"),
                            ("not_authed", "invalid_auth"), ("ratelimited", "rate_limited"),
                            ("internal_error", "service_unavailable"), ("fatal_error", "service_unavailable"),
                            ("service_unavailable", "service_unavailable"),
                            ("request_timeout", "service_unavailable"),
                            ("PRIVATE_ERROR", "service_declined")]:
            with self.subTest(code=code), patch.object(bus.http.client, "HTTPSConnection") as http:
                response = http.return_value.getresponse.return_value
                response.status = 200
                response.read.return_value = json.dumps({"ok": False, "error": code}).encode("utf8")
                with self.assertRaises(bus.Hold) as held:
                    bus.api(TOKEN, "auth.test", {})
                self.assertEqual(str(held.exception), state)

    def test_missing_or_non_string_message_fields_hold_as_invalid_receipt(self):
        for row in (dict(text=BODY), dict(ts=1700000000, text=BODY)):
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.proof(dict(ROUTE, text=BODY), row)
        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
            bus.proof(dict(ROUTE, text=BODY, thread=1700000000),
                      dict(ts="1700000000.000001", text=BODY))
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id="1700000000.000001",
                      thread=None, text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        local = SimpleNamespace(call=lambda *a, **kw: packet)
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"ok": True}):
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.receive(local, TOKEN, "issue")

    def test_missing_thread_external_id_holds_as_invalid_receipt(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        local = SimpleNamespace(call=lambda *a, **kw: packet)
        with patch.object(bus, "connected") as connected, patch.object(bus, "api") as api:
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.receive(local, TOKEN, "issue")
            connected.assert_not_called()
            api.assert_not_called()

    def test_replies_never_carry_terminal_or_format_controls_into_local_mail(self):
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        base = dict(ts="1700000000.000002", thread_ts=packet["external_id"])
        shown = lambda text, **more: bus.proof(packet, dict(base, text=text, **more), True)["text"]
        for text, plain in (("answer\x1b[2J", "answer[2J"), ("answer\u202eops", "answerops"),
                            ("answer\ufeff", "answer")):
            self.assertEqual(shown(text), plain)
        for text in ("line one\nline two", "\tindented"):
            self.assertEqual(shown(text), text)
        # Our own post is still compared as it is.
        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
            bus.proof(dict(packet, text="answer\ufeff"), dict(ts=base["ts"], text="answer\ufeff"))

    def test_an_ordinary_answer_in_any_language_does_not_stop_the_thread(self):
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        base = dict(ts="1700000000.000002", thread_ts=packet["external_id"])
        shown = lambda text, **more: bus.proof(packet, dict(base, text=text, **more), True)["text"]
        self.assertEqual(shown("R\u00e9sultat\u00a0: oui"), "R\u00e9sultat : oui")
        # Two people joined to one sign, and a Persian word with a joiner in it.
        self.assertEqual(shown("ok \U0001f469\u200d\U0001f4bb"), "ok \U0001f469\U0001f4bb")
        self.assertEqual(shown("\u0645\u06cc\u200c\u062e"), "\u0645\u06cc\u062e")
        self.assertEqual(shown("one\u2028two"), "one\ntwo")
        self.assertEqual(shown("if a &lt; b &amp;&amp; c &gt; d, write &amp;lt;"), "if a < b && c > d, write &lt;")
        rest = "\n(The rest is only in Slack.)"
        for sign in ("a", "\u0436", "\U0001f469"):
            text = shown(sign * 5000)
            self.assertLessEqual(len(text.encode("utf8")), 4096)
            self.assertGreater(len(text.encode("utf8")), 4090)
            self.assertEqual(set(text.removesuffix(rest)), {sign})
        # An app can post blocks alone, and Slack says so when a message is gone.
        empty = "(This has no text that can be shown here. It is only in Slack.)"
        for text in ("", " \u200b", None):
            self.assertEqual(shown(text, subtype="bot_message"), empty)
        self.assertEqual(shown("This message was deleted.", subtype="tombstone"), "This message was deleted.")
        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
            shown(["text"])

    def test_posts_escape_control_characters_and_receipts_keep_the_original_text(self):
        text = "a < b && c > d <!channel>"
        escaped = "a &lt; b &amp;&amp; c &gt; d &lt;!channel&gt;"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=text, expect="2" * 64)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kw:
                                data if action == "deliver" else packet)
        sent = dict(user=USER, ts="1700000000.000001", text=escaped)
        response = dict(message=sent, channel=ROUTE["target"], ts=sent["ts"])
        with patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                patch.object(bus, "api", return_value=response) as api:
            receipt = bus.publish(local, TOKEN, "issue", packet["expect"], USER)
            self.assertEqual(api.call_args[0][2]["text"], escaped)
            self.assertEqual(receipt["text"], text)
            with self.assertRaisesRegex(bus.Hold, "changed_body"):
                bus.proof(packet, dict(sent, text=escaped + "!"))
            api.reset_mock()
            packet["text"] = "&" * 1000
            with self.assertRaisesRegex(bus.Hold, "message_too_long"):
                bus.publish(local, TOKEN, "issue", packet["expect"], USER)
            api.assert_not_called()

    def test_publish_keys_the_sender_once_for_claim_and_receipt(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64)
        sent = dict(user=USER, ts="1700000000.000001", text=BODY)
        response = dict(message=sent, channel=ROUTE["target"], ts=sent["ts"])
        claimed = []

        def call(action, msg, digest=None, data=None, **kw):
            if action == "claim":
                claimed.append(kw["sender_sha256"])
            return data if action == "deliver" else packet

        with patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                patch.object(bus, "api", return_value=response), \
                patch.object(bus, "sender_key", wraps=bus.sender_key) as keys:
            receipt = bus.publish(SimpleNamespace(call=call), TOKEN, "issue", packet["expect"], USER)
        self.assertEqual(keys.call_count, 1)
        self.assertEqual(claimed, [bus.sender_key(packet, USER)])
        self.assertEqual(receipt["sender_sha256"], claimed[0])

    def test_publish_escapes_post_text_only_once(self):
        text = "PRIVATE_<HANDOFF>"
        escaped = "PRIVATE_&lt;HANDOFF&gt;"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=text, expect="2" * 64)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kw:
                                data if action == "deliver" else packet)
        sent = dict(user=USER, ts="1700000000.000001", text=escaped)
        response = dict(message=sent, channel=ROUTE["target"], ts=sent["ts"])
        with patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                patch.object(bus, "api", return_value=response), \
                patch.object(bus.html, "escape", wraps=bus.html.escape) as escape:
            receipt = bus.publish(local, TOKEN, "issue", packet["expect"], USER)
        self.assertEqual(receipt["text"], text)
        self.assertEqual(escape.call_count, 1)

    def test_a_post_is_confirmed_by_the_answer_of_slack_however_its_text_looks_there(self):
        body = "The release is out \U0001f389 1\ufe0f\u20e3 & more"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=body, expect="2" * 64,
                      thread=None, submitted=1700000000)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kw:
                                data if action == "deliver" else packet)
        # Slack gives an emoji back as its name.
        seen = "The release is out :tada: :one: &amp; more"
        for text in (seen, "answer" + chr(0xD800)):
            sent = dict(user=USER, ts="1700000000.000001", text=text)
            answer = dict(message=sent, channel=ROUTE["target"], ts=sent["ts"])
            with patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                    patch.object(bus, "api", return_value=answer):
                receipt = bus.publish(local, TOKEN, "issue", packet["expect"], USER)
            self.assertEqual((receipt["external_id"], receipt["text"]), (sent["ts"], body))
            with patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                    patch.object(bus, "api", return_value=dict(answer, channel="C9999999999")):
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt") as held:
                    bus.publish(local, TOKEN, "issue", packet["expect"], USER)
            self.assertEqual(held.exception.details, {"next": "reconcile"})
        # A post that is looked up later is known by its words.
        for text, state in ((seen, None), (seen.replace("out", "late"), "changed_body")):
            row = dict(user=USER, ts="1700000000.000001", text=text)
            with patch.object(bus, "pending_sender", return_value=USER), \
                    patch.object(bus, "api", return_value={"messages": [row]}):
                find = lambda: bus.reconcile(local, TOKEN, "issue", packet["expect"], row["ts"], USER)
                if state is None:
                    self.assertEqual(find()["text"], body)
                    continue
                with self.assertRaisesRegex(bus.Hold, state):
                    find()

    def test_a_missing_post_scope_keeps_the_grant_step_after_the_claim(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64)
        calls = []

        def call(action, msg, digest=None, data=None, **kw):
            calls.append(action)
            return packet

        failure = bus.Hold("missing_scope", next="grant_scope", needed_scope="chat:write")
        local = SimpleNamespace(call=call)
        with patch.object(bus, "connected", return_value=(USER, 1700000000)):
            with patch.object(bus, "api", side_effect=failure):
                with self.assertRaisesRegex(bus.Hold, "missing_scope") as held:
                    bus.publish(local, TOKEN, "issue", packet["expect"], USER)
        self.assertEqual(calls, ["preview", "claim"])
        self.assertEqual(held.exception.details,
                         {"next": "grant_scope", "needed_scope": "chat:write"})

    def test_a_failure_after_the_claim_says_to_reconcile(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64)
        sent = dict(user=USER, ts="1700000000.000001", text=BODY)
        response = dict(message=sent, channel=ROUTE["target"], ts=sent["ts"])

        def call(action, msg, digest=None, data=None, **kw):
            if action == "deliver":
                raise bus.Hold("local_hold")
            return packet

        for outcome, details in [(bus.Hold("rate_limited", retry_after_seconds=17),
                                  {"retry_after_seconds": 17, "next": "reconcile"}),
                                 (response, {"next": "reconcile"})]:
            with self.subTest(details=details), \
                    patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                    patch.object(bus, "api", side_effect=[outcome]):
                with self.assertRaises(bus.Hold) as held:
                    bus.publish(SimpleNamespace(call=call), TOKEN, "issue", packet["expect"], USER)
                self.assertEqual(held.exception.details, details)

    def test_a_clear_no_takes_the_claim_back_and_everything_else_keeps_it(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64)
        reply = lambda code: (200, json.dumps(dict(ok=False, error=code)).encode())
        for answer, state, back in [
                ((429, b""), "rate_limited", True), (reply("ratelimited"), "rate_limited", True),
                (reply("missing_scope"), "missing_scope", True),
                (reply("restricted_action_read_only_channel"), "service_declined", True),
                (reply("something_new"), "service_declined", False),
                (reply("fatal_error"), "service_unavailable", False),
                (reply(["is_archived"]), "service_declined", False),
                ((503, b""), "service_unavailable", False), ((200, b"<html>"), "invalid_receipt", False)]:
            calls = []

            def call(action, msg, digest=None, data=None, **kw):
                calls.append(action)
                return dict(state="awaiting_review") if action == "unclaim" else packet

            with self.subTest(answer=answer), \
                    patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                    patch.object(bus.http.client, "HTTPSConnection") as http:
                bus._CONNECTION = None
                response = http.return_value.getresponse.return_value
                response.status, response.read.return_value = answer
                with self.assertRaises(bus.Hold) as held:
                    bus.publish(SimpleNamespace(call=call), TOKEN, "issue", packet["expect"], USER)
                self.assertEqual(str(held.exception), state)
                self.assertEqual(calls, ["preview", "claim"] + ["unclaim"] * back)
                after = "grant_scope" if state == "missing_scope" else None if back else "reconcile"
                self.assertEqual(held.exception.details.get("next"), after)

    def test_an_app_that_may_not_write_hears_it_before_the_post(self):
        channel = dict(id=ROUTE["target"], is_member=True, is_archived=False, is_ext_shared=False)
        for scopes, writes in [("channels:read, channels:history", False), ("channels:read,chat:write", True),
                               ("identify,bot", True), ("chat:write:user", True), ("", True), (None, True)]:
            with self.subTest(scopes=scopes), patch.object(bus.http.client, "HTTPSConnection") as http:
                bus._CONNECTION = None
                response = http.return_value.getresponse.return_value
                response.status = 200
                response.getheader.side_effect = lambda name: scopes if name == "X-OAuth-Scopes" else None
                response.read.return_value = json.dumps(dict(
                    ok=True, team_id=ROUTE["workspace"], user_id=USER, channel=channel, _scopes="none")).encode()
                look = lambda **more: bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"], **more)
                # Reading the answers needs no such right.
                self.assertEqual(look(), USER)
                if writes:
                    self.assertEqual(look(writing=True), USER)
                    continue
                for more in (dict(writing=True), dict(posting=True)):
                    with self.assertRaisesRegex(bus.Hold, "missing_scope"):
                        look(**more)

    def test_claim_mismatch_after_claiming_says_to_reconcile(self):
        preview = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64)
        claimed = dict(preview, text=BODY + "!")

        def call(action, msg, digest=None, data=None, **kw):
            return claimed if action == "claim" else preview

        with patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                patch.object(bus, "api") as api:
            with self.assertRaisesRegex(bus.Hold, "preview_changed") as held:
                bus.publish(SimpleNamespace(call=call), TOKEN, "issue", preview["expect"], USER)
        self.assertEqual(held.exception.details, {"next": "reconcile"})
        api.assert_not_called()

    def test_unreceiptable_post_text_holds_before_claiming_or_calling_slack(self):
        cases = [
            ("empty", "", None), ("blank", "   ", None), ("control", "answer\x1b[2J", "U+001B"),
            ("oversize", "π" * 2049, None), ("surrogate", "answer" + chr(0xD800), "U+D800"),
            ("non_string", None, None), ("space", "Is it done\xa0?", "U+00A0 NO-BREAK SPACE"),
            ("family", "\U0001f469\u200d\U0001f4bb", "U+200D ZERO WIDTH JOINER"),
            ("old line end", "one\rtwo", "U+000D"),
        ]
        base = dict(ROUTE, pool_sha256="0" * 64, id="issue", expect="2" * 64)
        for name, text, sign in cases:
            packet = dict(base, text=text)
            calls = []

            def call(action, msg, digest=None, data=None, **kw):
                calls.append(action)
                return packet

            local = SimpleNamespace(call=call)
            with self.subTest(text=name):
                with patch.object(bus, "connected", return_value=(USER, 1700000000)) as connected:
                    with patch.object(bus, "api") as api:
                        with self.assertRaisesRegex(bus.Hold, "hidden_sign" if sign else "invalid_receipt") as held:
                            bus.publish(local, TOKEN, "issue", packet["expect"], USER)
                        # A person has to know which one it is.
                        self.assertEqual(held.exception.details, {"sign": sign} if sign else {})
                        self.assertEqual(calls, ["preview"])
                        connected.assert_not_called()
                        api.assert_not_called()

    def test_untrusted_service_bodies_never_enter_mail_or_trigger_redirects(self):
        with self.assertRaises(bus.Hold):
            bus.decode(b'{"ok":true,"ok":false}')
        for code in [302, 429, 500]:
            with patch.object(bus.http.client, "HTTPSConnection") as http:
                req = http.return_value
                req.getresponse.return_value.status = code
                with self.assertRaises(bus.Hold):
                    bus.api(TOKEN, "auth.test", {})
                http.assert_called_once_with("slack.com", 443, timeout=15, context=ANY)
                self.assertTrue(http.call_args.kwargs["context"].check_hostname)
                self.assertEqual(req.request.call_count, 1)
                req.close.assert_called_once()
        with self.assertRaises(bus.Hold):
            bus.api(TOKEN, "https://example.invalid/", {})
        for extra in [dict(edited=True), dict(files=[1]), dict(subtype="message_changed"),
                      dict(type="reaction_added"), dict(attachments=[{}]), dict(text="altered"),
                      dict(thread_ts="1700000000.000002")]:
            with self.assertRaises(bus.Hold):
                bus.proof(dict(ROUTE, text=BODY), dict(dict(ts="1700000000.000001", text=BODY), **extra))

    def test_reconcile_falls_back_to_submitted_when_service_time_is_null(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                      submitted=1700000000, service_time=None, thread=None)
        sent = dict(ts="1700000001.000000", user=USER, text=BODY)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None:
                                data if action == "deliver" else packet)
        with patch.object(bus, "pending_sender", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": [sent]}):
            receipt = bus.reconcile(local, TOKEN, "issue", packet["expect"], sent["ts"], USER)
            self.assertEqual(receipt["external_id"], sent["ts"])
            with self.assertRaisesRegex(bus.Hold, "different_sender_or_time"):
                bus.reconcile(local, TOKEN, "issue", packet["expect"], "1699999999.999999", USER)

    def test_reconcile_reuses_the_pending_sender_key_for_the_receipt(self):
        stamp = "1700000001.000000"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                      submitted=1700000000, service_time=None, thread=None)
        packet["sender_sha256"] = bus.sender_key(packet, USER)
        sent = dict(ts=stamp, user=USER, text=BODY)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None:
                                data if action == "deliver" else packet)
        channel = dict(id=ROUTE["target"], is_member=True, is_archived=False, is_ext_shared=False)
        responses = {"auth.test": {"team_id": ROUTE["workspace"], "user_id": USER},
                     "conversations.info": {"channel": channel},
                     "conversations.history": {"messages": [sent]}}

        def service(token, method, params):
            return responses[method]

        with patch.object(bus, "api", side_effect=service), \
                patch.object(bus, "sender_key", wraps=bus.sender_key) as keys:
            receipt = bus.reconcile(local, TOKEN, "issue", packet["expect"], stamp, USER)
        self.assertEqual(keys.call_count, 1)
        self.assertEqual(receipt["sender_sha256"], packet["sender_sha256"])

    def test_reconcile_holds_missing_submitted_time_before_calling_slack(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                      service_time=None, thread=None)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None: packet)
        with patch.object(bus, "pending_sender") as sender, patch.object(bus, "api") as api:
            with self.assertRaisesRegex(bus.Hold, "different_sender_or_time"):
                bus.reconcile(local, TOKEN, "issue", packet["expect"], "1700000001.000000", USER)
            sender.assert_not_called()
            api.assert_not_called()

    def test_reconcile_holds_missing_post_text_before_calling_slack(self):
        stamp = "1700000001.000000"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", expect="2" * 64,
                      submitted=1700000000, service_time=None, thread=None)
        sent = dict(ts=stamp, user=USER, text=BODY)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None: packet)
        with patch.object(bus, "pending_sender", return_value=USER) as sender, \
                patch.object(bus, "api", return_value={"messages": [sent]}) as api:
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.reconcile(local, TOKEN, "issue", packet["expect"], stamp, USER)
            sender.assert_not_called()
            api.assert_not_called()

    def test_invalid_thread_timestamp_holds_before_claiming_or_calling_slack(self):
        for bad in ("not-a-timestamp", 1700000000, "1700000000.12345"):
            packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY,
                          expect="2" * 64, thread=bad)
            calls = []

            def call(action, msg, digest=None, data=None, **kw):
                calls.append(action)
                return packet

            local = SimpleNamespace(call=call)
            with self.subTest(thread=bad), patch.object(bus, "connected") as connected, \
                    patch.object(bus, "api") as api:
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.publish(local, TOKEN, "issue", packet["expect"], USER)
                self.assertEqual(calls, ["preview"])
                connected.assert_not_called()
                api.assert_not_called()

    def test_reconcile_holds_invalid_thread_timestamps_before_calling_slack(self):
        stamp = "1700000001.000000"
        for bad in ("not-a-timestamp", 1700000000, stamp):
            packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                          submitted=1700000000, service_time=None, thread=bad)
            local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, packet=packet: packet)
            with self.subTest(thread=bad), patch.object(bus, "pending_sender") as sender, \
                    patch.object(bus, "api") as api:
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.reconcile(local, TOKEN, "issue", packet["expect"], stamp, USER)
                sender.assert_not_called()
                api.assert_not_called()

    def test_reconcile_holds_non_string_timestamps_as_invalid_receipt(self):
        local = SimpleNamespace(call=lambda *args, **kwargs: self.fail("should not call local"))
        for bad in (None, 1700000001):
            with self.subTest(stamp=bad), patch.object(bus, "pending_sender") as sender, \
                    patch.object(bus, "api") as api:
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.reconcile(local, TOKEN, "issue", "2" * 64, bad, USER)
                sender.assert_not_called()
                api.assert_not_called()

    def test_reconcile_holds_stale_timestamps_before_calling_slack(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                      submitted=1700000000, service_time=1700000005, thread=None,
                      sender_sha256=bus.sender_key(
                          dict(ROUTE, pool_sha256="0" * 64, id="issue"), USER))
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None: packet)
        channel = dict(id=ROUTE["target"], is_member=True, is_archived=False, is_ext_shared=False)
        responses = {"auth.test": {"team_id": ROUTE["workspace"], "user_id": USER},
                     "conversations.info": {"channel": channel}}
        with patch.object(bus, "api", side_effect=lambda token, method, params: responses[method]) as api:
            for seconds in range(1699999995, 1700000005):
                with self.assertRaisesRegex(bus.Hold, "different_sender_or_time"):
                    bus.reconcile(local, TOKEN, "issue", packet["expect"], f"{seconds}.999999", USER)
            self.assertEqual(api.call_count, 0)

    def test_reconcile_holds_mismatched_senders_before_calling_slack(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                      submitted=1700000000, service_time=1700000005, thread=None,
                      sender_sha256=bus.sender_key(
                          dict(ROUTE, pool_sha256="0" * 64, id="issue"), USER))
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None: packet)
        channel = dict(id=ROUTE["target"], is_member=True, is_archived=False, is_ext_shared=False)
        responses = {"auth.test": {"team_id": ROUTE["workspace"], "user_id": USER},
                     "conversations.info": {"channel": channel}}
        with patch.object(bus, "api", side_effect=lambda token, method, params: responses[method]) as api:
            for n in range(1, 11):
                with self.assertRaisesRegex(bus.Hold, "different_sender"):
                    bus.reconcile(local, TOKEN, "issue", packet["expect"], "1700000006.000000", f"U{n:010d}")
            self.assertEqual(api.call_count, 0)

    def test_mismatched_token_sender_holds_before_checking_the_channel(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                      submitted=1700000000, service_time=1700000005, thread=None,
                      sender_sha256=bus.sender_key(
                          dict(ROUTE, pool_sha256="0" * 64, id="issue"), USER))
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kw: packet)
        with patch.object(bus, "api", return_value={"team_id": ROUTE["workspace"], "user_id": "U9999999999"}) as api:
            with self.assertRaisesRegex(bus.Hold, "different_sender"):
                bus.publish(local, TOKEN, "issue", packet["expect"], USER)
            self.assertEqual([call.args[1] for call in api.call_args_list], ["auth.test"])
            api.reset_mock()
            with self.assertRaisesRegex(bus.Hold, "different_sender"):
                bus.reconcile(local, TOKEN, "issue", packet["expect"], "1700000006.000000", USER)
            self.assertEqual([call.args[1] for call in api.call_args_list], ["auth.test"])

    def test_malformed_sender_holds_before_calling_slack(self):
        stamp = "1700000001.000000"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                      submitted=1700000000, service_time=None, thread=None)
        for bad in ("", "bot", "U123", "@U0000000000", "u0000000000"):
            calls = []

            def call(action, msg, digest=None, data=None, **kw):
                calls.append(action)
                return packet

            local = SimpleNamespace(call=call)
            with self.subTest(action="publish", sender=bad), \
                    patch.object(bus, "connected") as connected, \
                    patch.object(bus, "api") as api:
                with self.assertRaisesRegex(bus.Hold, "different_sender"):
                    bus.publish(local, TOKEN, "issue", packet["expect"], bad)
                self.assertEqual(calls, ["preview"])
                connected.assert_not_called()
                api.assert_not_called()
            calls.clear()
            with self.subTest(action="reconcile", sender=bad), \
                    patch.object(bus, "pending_sender") as pending, \
                    patch.object(bus, "api") as api:
                with self.assertRaisesRegex(bus.Hold, "different_sender"):
                    bus.reconcile(local, TOKEN, "issue", packet["expect"], stamp, bad)
                self.assertEqual(calls, ["pending"])
                pending.assert_not_called()
                api.assert_not_called()

    def test_timed_out_or_failed_local_calls_hold_as_local_hold(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            pool = root / "pool.json"
            spool = root / "spool"
            pool.write_text("{}")
            spool.write_text("")
            local = bus.Local(SimpleNamespace(expect_pool="0" * 64, pool=pool, spool=spool))
            for failure in (subprocess.TimeoutExpired(["spool"], 10), OSError("gone")):
                with self.subTest(failure=type(failure).__name__), \
                        patch.object(bus.subprocess, "run", side_effect=failure):
                    with self.assertRaisesRegex(bus.Hold, "local_hold"):
                        local.call("preview", "issue")

    def test_unreadable_local_paths_hold_as_invalid_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            args = SimpleNamespace(expect_pool="0" * 64, pool=root / "pool.json", spool=root / "spool")
            with patch.object(Path, "is_file", side_effect=PermissionError("denied")):
                with self.assertRaisesRegex(bus.Hold, "invalid_paths"):
                    bus.Local(args)

    def test_malformed_local_route_fields_hold_as_invalid_receipt(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            pool = root / "pool.json"
            spool = root / "spool"
            pool.write_text("{}")
            spool.write_text("")
            local = bus.Local(SimpleNamespace(expect_pool="0" * 64, pool=pool, spool=spool))
            base = dict(ROUTE, version=1, pool_sha256="0" * 64, id="issue", expect="2" * 64)
            for key in ("workspace", "target", "expect"):
                for bad in (None, 123, "missing"):
                    item = dict(base)
                    if bad == "missing":
                        del item[key]
                    else:
                        item[key] = bad
                    completed = SimpleNamespace(returncode=0, stdout=json.dumps(item).encode("utf8"))
                    with self.subTest(key=key, bad=bad), \
                            patch.object(bus.subprocess, "run", return_value=completed):
                        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                            local.call("preview", "issue")


@unittest.skipUnless(BIN.is_file(), "build the engine before the Slack receipt tests")
class BridgeTests(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        root = Path(home.name).resolve()
        self.root = root
        p = root / "pool.json"
        p.write_text(json.dumps(dict(version=1, default="one", groups={"lab": dict(slots=1, limit=8, billing="local")},
                                     resources={"test": dict(group="lab", units=1, context_bytes=8096, command=["unused"])},
                                     actions={"one": dict(writer="test")})))
        self.prefix = [str(BIN), "--pool", str(p)]
        initial = self.run_spool("team init --share-all")
        packet = root / "members.json"
        packet.write_text(json.dumps(dict(version=1, agents=[
            dict(id="room", channel="slack", role="agent", provider="slack")])))
        args = ["team", "import", str(packet)]
        preview = self.run_spool(args)
        self.run_spool([*args, "--expect", preview["preview_sha256"]])
        self.run_spool("bus bind --agent room", ROUTE)
        self.run_spool("team send --from operator --to room --id issue", {"text": BODY})
        self.local = bus.Local(SimpleNamespace(expect_pool=initial["pool_sha256"], pool=p, spool=BIN))
        self.digest = self.local.call("preview", "issue")["expect"]
        self.posts = []
        self.mode = "ok"
        self.sent = None
        mock = patch.object(bus, "api", side_effect=self.provider)
        mock.start()
        self.addCleanup(mock.stop)

    def run_spool(self, args, data=None):
        cmd = args.split() if isinstance(args, str) else args
        out = subprocess.run([*self.prefix, *cmd], input=json.dumps(data) if data else "",
                             text=True, capture_output=True, check=False)
        self.assertEqual(out.returncode, 0, out.stderr)
        return json.loads(out.stdout)

    def provider(self, token, method, args):
        self.assertEqual(token, TOKEN)
        if method == "auth.test":
            return dict(team_id=ROUTE["workspace"], user_id=USER)
        self.assertEqual(args.get("channel"), ROUTE["target"])
        if method == "conversations.info":
            return {"channel": dict(id=ROUTE["target"], is_member=True, is_archived=False, is_ext_shared=False),
                    "_service_time": getattr(self, "clock", int(time.time()))}
        if method == "chat.postMessage":
            self.assertFalse(args.get("mrkdwn"))
            self.assertFalse(args.get("unfurl_links"))
            self.assertEqual(args["text"], BODY)
            self.posts.append(args["text"])
            self.sent = dict(user=USER, text=BODY, ts=f"{int(time.time())}.100000")
            if self.mode == "lost":
                raise TimeoutError()
            return dict(message=self.sent, channel=ROUTE["target"], ts=self.sent["ts"])
        if method == "conversations.history":
            self.assertEqual(args["limit"], 1)
            self.assertEqual(args["oldest"], self.sent["ts"])
            self.assertEqual(args["latest"], self.sent["ts"])
            return {"messages": [self.sent]}
        self.assertEqual(method, "conversations.replies")
        self.assertEqual(args["ts"], self.sent["ts"])
        return {"messages": [self.sent, dict(thread_ts=self.sent["ts"], ts=self.sent["ts"][:-6]+"200000",
                                             user="U9999999999", text="A scoped reply")]}

    def test_live_boundary_is_pinned_before_post_and_duplicate_replies_converge(self):
        for digest, sender in [("0"*64, USER), (self.digest, "U7777777777")]:
            with self.assertRaises(bus.Hold):
                bus.publish(self.local, TOKEN, "issue", digest, sender)
        self.assertFalse(self.posts)
        done = bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        self.assertEqual(done["state"], "delivered")
        self.assertEqual(bus.receive(self.local, TOKEN, "issue")["imported"], 1)
        self.assertEqual(bus.receive(self.local, TOKEN, "issue", replay=True)["imported"], 0)
        self.assertEqual(self.run_spool("team inbox --agent operator")["total"], 1)
        self.assertEqual(self.posts, [BODY])

    def test_interrupted_post_reconciles_by_timestamp_without_resending(self):
        self.mode = "lost"
        with self.assertRaises(TimeoutError):
            bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        with self.assertRaises(bus.Hold):
            bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        self.assertEqual(self.run_spool("bus status")["deliveries"][0]["state"], "submitted")
        state = bus.reconcile(self.local, TOKEN, "issue", self.digest, self.sent["ts"], USER)
        self.assertEqual(state["state"], "delivered")
        self.assertEqual(self.posts, [BODY])

    def test_unconfirmed_clock_never_consumes_a_claim(self):
        now = int(time.time())
        for clock in [None, True, str(now), now - 30, now + 30]:
            self.clock = clock
            with self.assertRaisesRegex(bus.Hold, "clock_mismatch"):
                bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        self.assertFalse(self.posts)
        self.assertEqual(self.run_spool("bus status")["deliveries"], [])

    def test_clock_skew_uses_the_exact_preflight_floor_even_after_interruption(self):
        self.clock = int(time.time()) - 2
        self.mode = "lost"
        with self.assertRaises(TimeoutError):
            bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        held = self.local.call("pending", "issue")
        self.assertLess(self.clock, held["submitted"])
        self.assertEqual(held["service_time"], self.clock)
        self.sent["ts"] = f"{self.clock-1}.999999"
        with self.assertRaisesRegex(bus.Hold, "different_sender_or_time"):
            bus.reconcile(self.local, TOKEN, "issue", self.digest, self.sent["ts"], USER)
        with self.assertRaises(bus.Hold):
            self.local.call("deliver", "issue", self.digest, bus.proof(held, self.sent))
        self.sent["ts"] = f"{self.clock}.000001"
        receipt = bus.reconcile(self.local, TOKEN, "issue", self.digest, self.sent["ts"], USER)
        self.assertEqual(receipt["state"], "delivered")
        self.assertEqual(self.posts, [BODY])

    def test_a_corrected_answer_comes_back_unless_it_was_used(self):
        bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        rows = {}
        text = lambda n, words: rows.update({n: dict(
            thread_ts=self.sent["ts"], ts=f"{self.sent['ts'][:-6]}20000{n}", user="U9999999999", text=words)})
        service = lambda token, method, args: (
            {"messages": [self.sent, *rows.values()]} if method == "conversations.replies"
            else self.provider(token, method, args))
        read = lambda **more: bus.receive(self.local, TOKEN, "issue", **more)
        inbox = lambda: {row["id"]: row for row in self.run_spool("team inbox --agent operator")["messages"]}
        for n in (1, 2, 3):
            text(n, "Yes, delete them")
        with patch.object(bus, "api", side_effect=service):
            self.assertEqual(read()["imported"], 3)
            open_, answered, relayed = inbox()
            self.run_spool("team ack --agent operator --id " + open_)
            self.run_spool("team send --from operator --to room --id fine --reply-to " + answered, {"text": "Fine"})
            team = self.run_spool("team status")
            self.run_spool(f"team add-client --id qa --revision {team['revision']}")
            relay = f"bus --expect-pool {team['pool_sha256']} relay --agent qa --source {relayed}"
            self.run_spool(f"{relay} --expect {self.run_spool(relay)['expect']}")
            head = self.run_spool("bus status")["head"]
            self.assertFalse({"corrected", "too_late"} & read(replay=True).keys())
            for n in (1, 2, 3):
                text(n, "No, do not delete them!")
            for corrected in (1, None):
                got = read(replay=True)
                self.assertEqual((got["matched"], got["imported"], got.get("corrected")), (3, 0, corrected))
                self.assertEqual(sorted(got["too_late"]), sorted([answered, relayed]))
            events = self.run_spool(f"bus events --after {head}")["events"]
            self.assertEqual([(row["kind"], row["id"]) for row in events], [("received", open_)])
            mail = inbox()
            self.assertEqual(mail[open_]["text"], "No, do not delete them!")
            self.assertGreater(mail[open_]["corrected_at"], 0)
            self.assertEqual(mail[answered]["text"], "Yes, delete them")
            self.assertNotIn("corrected_at", mail[answered])

    def test_page_boundary_uses_exact_ts_and_only_the_original_thread(self):
        bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        root = self.sent["ts"]
        first, second = root[:-6] + "100001", root[:-6] + "100002"
        requested = []

        def service(token, method, args):
            if method != "conversations.replies":
                return self.provider(token, method, args)
            requested.append(args)
            self.assertEqual(args["channel"], ROUTE["target"])
            self.assertEqual(args["ts"], root)
            stamp = first if "oldest" not in args else second
            return {"messages": [self.sent, dict(thread_ts=root, ts=stamp, text=stamp)],
                    "response_metadata": {"next_cursor": "next" if stamp == first else ""}}

        with patch.object(bus, "api", side_effect=service):
            a = bus.receive(self.local, TOKEN, "issue", None)
            b = bus.receive(self.local, TOKEN, "issue")
        self.assertEqual(a, dict(state="checked", more=True, after=first, matched=1, imported=1, replay=False))
        self.assertEqual(b, dict(state="checked", more=False, after=second, matched=1, imported=1, replay=False))
        self.assertEqual(requested[1]["oldest"], first)
        self.assertEqual(requested[1]["inclusive"], "false")
        self.assertEqual(self.run_spool("team inbox --agent operator")["total"], 2)
        self.assertEqual(self.posts, [BODY])

    def test_ambiguous_pages_never_advance_or_import_partial_rows(self):
        bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        root = self.sent["ts"]
        first = dict(ts=root[:-6] + "100001", thread_ts=root, text="PRIVATE_REPLY")
        second = dict(first, ts=root[:-6] + "100002")
        for rows in [
            [], [self.sent], [first, first], [second, first], [first, self.sent],
            [first, dict(second, team="T9999999999")],
            [first, dict(second, channel="C9999999999")],
            [first, dict(second, thread_ts="1700000000.000001")],
            [dict(self.sent, edited={"ts": root}), first],
        ]:
            with self.subTest(rows=len(rows)), patch.object(bus, "connected", return_value=USER), \
                    patch.object(bus, "api", return_value={"messages": rows, "has_more": True}):
                with self.assertRaises(bus.Hold):
                    bus.receive(self.local, TOKEN, "issue", None)
        with patch.object(bus, "api") as api:
            with self.assertRaises(bus.Hold):
                bus.receive(self.local, TOKEN, "issue", root)
            api.assert_not_called()
        self.assertEqual(self.run_spool("team inbox --agent operator")["total"], 0)
        self.assertEqual(self.posts, [BODY])

    def test_steady_reads_continue_after_restart_and_history_cannot_move_the_boundary(self):
        bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        root = self.sent["ts"]
        entries = [dict(ts=root[:-6] + str(100000+i), thread_ts=root, text=f"row-{i:02d}")
                   for i in range(1, 35)]
        requests = []
        initial = self.run_spool("bus status")

        def api(token, method, params):
            if method != "conversations.replies":
                return self.provider(token, method, params)
            after = params.get("oldest", root)
            requests.append(after)
            self.assertEqual(params["ts"], root)
            self.assertEqual(params["limit"], 15)
            if "oldest" in params:
                self.assertEqual(params["inclusive"], "false")
            page = [r for r in entries if r["ts"] > after]
            return dict(messages=[self.sent] + page[:15], has_more=len(page) > 15)

        def read(after=None, replay=False):
            client = bus.Local(SimpleNamespace(expect_pool=self.local.scope, pool=self.root / "pool.json", spool=BIN))
            with patch.object(bus, "api", side_effect=api):
                return bus.receive(client, TOKEN, "issue", after, replay)

        for n, more in [(15, True), (15, True), (4, False)]:
            page = read()
            self.assertEqual((page["matched"], page["imported"], page["more"], page["replay"]),
                             (n, n, more, False))
            status = self.run_spool("bus status")
            self.assertIs(status["deliveries"][0]["more"], more)
            self.assertGreater(status["deliveries"][0]["checked_at"], 0)
            for private in [BODY, ROUTE["workspace"], ROUTE["target"], page["after"], "row-"]:
                self.assertNotIn(private, json.dumps(status))
        self.assertEqual(requests, [root, entries[14]["ts"], entries[29]["ts"]])
        final = entries[-1]["ts"]
        saved = self.local.call("thread", "issue")
        self.assertEqual(saved["after"], final)
        self.assertEqual(read(replay=True)["imported"], 0)
        self.assertEqual(read(entries[14]["ts"])["imported"], 0)
        self.assertEqual(self.local.call("thread", "issue"), saved)
        self.assertEqual(read(), dict(state="checked", matched=0, imported=0, after=final,
                                      replay=False, more=False))
        entries.append(dict(ts=root[:-6] + "100035", thread_ts=root, text="row-35"))
        self.assertEqual(read()["imported"], 1)
        self.assertEqual(requests[-2:], [final, final])
        inbox = self.run_spool("team inbox --agent operator")
        ordered = list(inbox["messages"])
        while inbox["next_offset"] is not None:
            inbox = self.run_spool(f'team inbox --agent operator --revision {inbox["revision"]} '
                                   f'--offset {inbox["next_offset"]}')
            ordered.extend(inbox["messages"])
        self.assertEqual([m["text"] for m in ordered], [r["text"] for r in entries])
        events = self.run_spool(f'bus events --after {initial["head"]}')["events"]
        self.assertEqual([e["id"] for e in events if e["kind"] == "received"], [m["id"] for m in ordered])
        self.assertEqual(len({m["id"] for m in ordered}), len(entries))

    def test_a_page_is_one_commit_and_can_only_advance_from_its_own_snapshot(self):
        bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        packet = self.local.call("thread", "issue")
        root = self.sent["ts"]

        def row(n, text=None):
            return dict(ROUTE, thread=root, external_id=root[:-6] + str(100000+n),
                        text=text or f"row-{n}")

        def record(p, rows, **kw):
            data = dict(version=1, page_sha256=p["page_sha256"], replay=False, more=False,
                        after=p["after"], rows=rows)
            data.update(kw)
            return self.local.call("receive-page", "issue", self.digest, data)

        # Exercise the complete 15 x 4096-byte page, including JSON escaping.
        before = self.run_spool("team status")
        rows = [row(n, "π" * 2048) for n in range(2, 17)]
        self.assertEqual(record(packet, rows)["imported"], 15)
        self.assertEqual(self.run_spool("team status")["revision"], before["revision"] + 1)
        latest = self.local.call("thread", "issue")
        state = self.root / ".spool" / "team" / self.local.scope / "state.json"
        committed = state.read_bytes()
        for p, page, extra, hold in [
            (packet, [row(18)], {}, "page_changed"),
            (latest, [row(18)], dict(after=None), "page_changed"),
            (latest, [row(17), dict(row(18), target="C1111111111")], {}, "local_hold"),
            (latest, [row(17), dict(row(18), thread=row(1)["external_id"])], {}, "local_hold"),
            (latest, [row(17), row(17)], {}, "local_hold"),
            (latest, [row(17), row(16)], {}, "local_hold"),
            (latest, [row(17), list(row(18).values())], {}, "local_hold"),
            (latest, [row(i) for i in range(17, 33)], {}, "local_hold"),
            (latest, [], dict(more=True), "local_hold"),
        ]:
            with self.subTest(hold=hold), self.assertRaisesRegex(bus.Hold, hold):
                record(p, page, **extra)
            self.assertEqual(state.read_bytes(), committed)
        # Filling a historical gap cannot move the incremental read position.
        filled = record(latest, [row(1), row(2, "changed")], replay=True, after=None)
        self.assertEqual((filled["imported"], filled["corrected"]), (1, 1))
        self.assertEqual(self.local.call("thread", "issue"), latest)
        self.assertEqual(self.run_spool("team inbox --agent operator")["messages"][0]["text"], "row-1")

    def test_capacity_holds_the_whole_page_and_ack_does_not_delete_receipts(self):
        bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        path = self.root / ".spool" / "team" / self.local.scope / "state.json"
        team = json.loads(path.read_text())
        old = team["messages"]["issue"]
        for i in range(2046):
            team["messages"][f"ack-{i}"] = dict(old, text="done", acknowledged_at=old["at"])
        path.write_text(json.dumps(team))
        before = path.read_bytes()
        self.assertEqual(self.run_spool("bus status")["mailbox"]["remaining"], 1)
        root = self.sent["ts"]
        page = [self.sent] + [dict(ts=root[:-6] + str(100000+i), thread_ts=root, text=f"row-{i}")
                              for i in (1, 2)]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": page}):
            with self.assertRaisesRegex(bus.Hold, "mailbox_full"):
                bus.receive(self.local, TOKEN, "issue")
        self.assertEqual(path.read_bytes(), before)
        self.assertIsNone(self.local.call("thread", "issue")["after"])
        self.assertEqual(self.run_spool("team inbox --agent operator")["total"], 0)

    def test_cursor_needs_a_saved_receipt_and_revocation_during_read_prevents_import(self):
        bus.publish(self.local, TOKEN, "issue", self.digest, USER)
        self.assertEqual(bus.receive(self.local, TOKEN, "issue")["imported"], 1)
        path = self.root / ".spool" / "team" / self.local.scope / "state.json"
        saved = path.read_bytes()
        altered = json.loads(saved)
        root = self.sent["ts"]
        missing = root[:-6] + "200001"
        altered["bus"]["deliveries"]["issue"]["scan"]["after"] = missing
        path.write_text(json.dumps(altered))
        with self.assertRaisesRegex(bus.Hold, "local_hold"):
            self.local.call("thread", "issue")
        path.write_bytes(saved)

        def revoke(token, method, params):
            self.assertEqual(method, "conversations.replies")
            revision = self.run_spool("team status")["revision"]
            self.run_spool(f"team sharing local --revision {revision}")
            return {"messages": [self.sent,
                                 dict(ts=missing, thread_ts=root, text="PRIVATE_AFTER_REVOCATION")]}

        with patch.object(bus, "connected", return_value=USER), patch.object(bus, "api", side_effect=revoke):
            with self.assertRaisesRegex(bus.Hold, "local_hold"):
                bus.receive(self.local, TOKEN, "issue")
        self.assertNotIn(b"PRIVATE_AFTER_REVOCATION", path.read_bytes())
        self.assertEqual(json.loads(path.read_bytes())["bus"]["deliveries"], json.loads(saved)["bus"]["deliveries"])
        self.assertEqual(self.run_spool("team inbox --agent operator")["total"], 1)


if __name__ == "__main__":
    unittest.main()
