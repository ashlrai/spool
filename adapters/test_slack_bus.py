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
from unittest.mock import ANY, Mock, patch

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

    def test_unreadable_http_dates_are_ignored_when_python_3_9_raises_type_error(self):
        with patch.object(bus, "parsedate_to_datetime", side_effect=TypeError):
            self.assertIsNone(bus.service_time("?" * 29))

    def test_private_display_names_are_optional_and_never_allow_links_or_controls(self):
        labels = {}
        for value in ("", " ", " #unexpected", "<@U0000001>", "a\nb", "https://example.org/",
                      "x" * 81, "team\u202eops", "qa\u200b", 0, {}, None):
            bus._label(labels, "channel_name", value)
        self.assertEqual(labels, {})
        bus._label(labels, "channel_name", "développement_42")
        self.assertEqual(labels, {"channel_name": "développement_42"})


    def test_display_names_holding_the_slack_token_are_not_written_to_logs(self):
        labels = {}
        auth = {"team_id": ROUTE["workspace"], "user_id": USER,
                "team": "ops " + TOKEN, "user": "operator"}
        with patch.object(bus, "api", return_value=auth):
            self.assertEqual(bus.identity(TOKEN, ROUTE["workspace"], labels), USER)
        self.assertEqual(labels, {"sender_name": "operator"})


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


    def test_reply_pages_reach_the_engine_without_unicode_escapes(self):
        local = bus.Local.__new__(bus.Local)
        local.scope, local.argv, local.environment = "0" * 64, ["spool"], {}
        data = {"rows": [{"text": "π" * 2048}] * 15}
        completed = SimpleNamespace(returncode=0, stdout=json.dumps(
            {"version": 1, "pool_sha256": local.scope}).encode("utf8"))
        with patch.object(bus.subprocess, "run", return_value=completed) as run:
            local.call("receive-page", "issue", "2" * 64, data)
        body = run.call_args.kwargs["input"]
        self.assertEqual(json.loads(body), data)
        self.assertLess(len(body), 15 * 4096 + 1000)

    def test_malformed_digests_hold_before_running_the_engine(self):
        local = bus.Local.__new__(bus.Local)
        local.argv = ["spool"]
        for digest in ("", 0, False, 123, ["bad"], {"bad": 1}):
            with self.subTest(digest=digest), patch.object(bus.subprocess, "run") as run:
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    local.call("deliver", "issue", digest)
                run.assert_not_called()

    def test_a_reply_page_blocked_by_a_pending_post_says_to_reconcile_it(self):
        local = bus.Local.__new__(bus.Local)
        local.scope, local.argv, local.environment = "0" * 64, ["spool"], {}
        item = dict(version=1, pool_sha256=local.scope, id="issue", check_local_receipt=True,
                    state="reconcile_required", pending_id="pending")
        completed = SimpleNamespace(returncode=1, stdout=json.dumps(item).encode("utf8"))
        with patch.object(bus.subprocess, "run", return_value=completed):
            with self.assertRaisesRegex(bus.Hold, "reconcile_required") as held:
                local.call("receive-page", "issue", "2" * 64, {"rows": []})
        self.assertEqual(held.exception.details, {"id": "pending", "next": "reconcile"})

    def test_a_reply_page_that_lost_to_another_read_says_to_retry(self):
        local = bus.Local.__new__(bus.Local)
        local.scope, local.argv, local.environment = "0" * 64, ["spool"], {}
        for state, details in (("page_changed", {"next": "retry"}), ("mailbox_full", {})):
            item = dict(version=1, pool_sha256=local.scope, id="issue", check_local_receipt=True,
                        state=state)
            completed = SimpleNamespace(returncode=1, stdout=json.dumps(item).encode("utf8"))
            with self.subTest(state=state), \
                    patch.object(bus.subprocess, "run", return_value=completed):
                with self.assertRaisesRegex(bus.Hold, state) as held:
                    local.call("receive-page", "issue", "2" * 64, {"rows": []})
                self.assertEqual(held.exception.details, details)

    def test_malformed_after_is_rejected_before_reading_local_state(self):
        for after in ("not-a-timestamp", "1700000000.12345", 1700000000):
            local = Mock()
            with self.subTest(after=after):
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.drain(local, TOKEN, "issue", after=after)
                local.call.assert_not_called()

    def test_reply_boundaries_are_parsed_once(self):
        root, after = "1700000000.000001", "1700000000.000002"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=after, expect="2" * 64)

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": []}), \
                patch.object(bus, "stamp", wraps=bus.stamp) as stamps:
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(result["after"], after)
        self.assertEqual(sum(call.args == (root,) for call in stamps.call_args_list), 1)
        self.assertEqual(sum(call.args == (after,) for call in stamps.call_args_list), 1)

    def test_a_reply_page_parses_its_thread_parent_once(self):
        splits = []

        class Text(str):
            def split(self, *args, **kwargs):
                splits.append(1)
                return super().split(*args, **kwargs)

        root = Text("1700000000.000001")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        rows = [dict(ts=root, text=BODY)]
        rows.extend(dict(ts=f"1700000000.0000{n:02d}", thread_ts=root, text="answer")
                    for n in range(2, 17))

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(result["imported"], 15)
        self.assertEqual(len(splits), 1)

    def test_a_reply_page_parses_each_reply_timestamp_once(self):
        splits = []

        class Text(str):
            def split(self, *args, **kwargs):
                splits.append(str(self))
                return super().split(*args, **kwargs)

        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        replies = [Text(f"1700000000.0000{n:02d}") for n in range(2, 17)]
        rows = [dict(ts=root, text=BODY)]
        rows.extend(dict(ts=ts, thread_ts=root, text="answer") for ts in replies)

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(result["imported"], 15)
        self.assertEqual(splits, replies)

    def test_a_reply_page_checks_each_reply_timestamp_format_once(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        replies = [f"1700000000.0000{n:02d}" for n in range(2, 17)]
        rows = [dict(ts=root, text=BODY)]
        rows.extend(dict(ts=ts, thread_ts=root, text="answer") for ts in replies)

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}), \
                patch.object(bus, "_matches", wraps=bus._matches) as matches:
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(result["imported"], 15)
        checked = [item.args[1] for item in matches.call_args_list
                   if item.args[0] == bus.STAMP and item.args[1] in replies]
        self.assertEqual(checked, replies)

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

    def test_original_post_with_attachments_holds_the_reply_page(self):
        root, answer = (f"1700000000.00000{n}" for n in "12")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        for key in ("files", "attachments"):
            calls = []

            def call(action, msg, digest=None, data=None):
                calls.append(action)
                return packet

            rows = [dict(ts=root, text=BODY, **{key: [{}]}),
                    dict(ts=answer, thread_ts=root, text="answer")]
            with self.subTest(key=key), patch.object(bus, "connected", return_value=USER), \
                    patch.object(bus, "api", return_value={"messages": rows}):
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

    def test_messages_from_another_source_or_user_team_hold_the_page(self):
        root, answer = (f"1700000000.00000{n}" for n in "12")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        for key in ("source_team", "user_team"):
            for rows in (
                [dict(ts=root, text=BODY, **{key: "T9999999999"}),
                 dict(ts=answer, thread_ts=root, text="answer")],
                [dict(ts=root, text=BODY),
                 dict(ts=answer, thread_ts=root, text="answer", **{key: "T9999999999"})],
            ):
                pages = []

                def call(action, msg, digest=None, data=None, pages=pages):
                    if action == "thread":
                        return packet
                    pages.append(data)
                    return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

                with self.subTest(key=key, parent=key in rows[0]), \
                        patch.object(bus, "connected", return_value=USER), \
                        patch.object(bus, "api", return_value={"messages": rows}):
                    with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                        bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
                self.assertEqual(pages, [])

    def test_messages_with_another_workspace_user_profile_hold_the_page(self):
        root, answer = (f"1700000000.00000{n}" for n in "12")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        for profile in ({"team": "T9999999999"}, "T9999999999", None):
            for rows in (
                [dict(ts=root, text=BODY, user_profile=profile),
                 dict(ts=answer, thread_ts=root, text="answer")],
                [dict(ts=root, text=BODY),
                 dict(ts=answer, thread_ts=root, text="answer", user_profile=profile)],
            ):
                pages = []

                def call(action, msg, digest=None, data=None, pages=pages):
                    if action == "thread":
                        return packet
                    pages.append(data)
                    return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

                with self.subTest(profile=profile, parent="user_profile" in rows[0]), \
                        patch.object(bus, "connected", return_value=USER), \
                        patch.object(bus, "api", return_value={"messages": rows}):
                    with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                        bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
                self.assertEqual(pages, [])
        rows = [dict(ts=root, text=BODY, user_profile={"team": ROUTE["workspace"]}),
                dict(ts=answer, thread_ts=root, text="answer", user_profile={})]
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(result["imported"], 1)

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

    def test_a_thread_started_by_sharing_a_file_still_delivers_its_replies(self):
        parent, posted, answer = ("1700000000.00000" + n for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=posted, thread=parent,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        rows = [dict(ts=parent, thread_ts=parent, text="", subtype="file_share", files=[{}]),
                dict(ts=answer, thread_ts=parent, text="answer")]
        local = SimpleNamespace(call=call)
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(local, TOKEN, "issue")
            self.assertEqual((result["imported"], result["after"]), (1, answer))
            # Our own post is never a file share.
            packet.update(external_id=parent, thread=None)
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.receive(local, TOKEN, "issue")

    def test_a_thread_started_by_any_kind_of_message_still_delivers_its_replies(self):
        parent, posted, answer = ("1700000000.00000" + n for n in "123")

        for subtype in ("me_message", "channel_join", "channel_topic"):
            packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=posted, thread=parent,
                          text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)

            def call(action, msg, digest=None, data=None, packet=packet):
                if action == "thread":
                    return packet
                return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

            rows = [dict(ts=parent, thread_ts=parent, text=BODY, subtype=subtype),
                    dict(ts=answer, thread_ts=parent, text="answer")]
            local = SimpleNamespace(call=call)
            with self.subTest(subtype=subtype), patch.object(bus, "connected", return_value=USER), \
                    patch.object(bus, "api", return_value={"messages": rows}):
                result = bus.receive(local, TOKEN, "issue")
                self.assertEqual((result["imported"], result["after"]), (1, answer))
                # Our own post is always an ordinary message.
                packet.update(external_id=parent, thread=None)
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.receive(local, TOKEN, "issue")

    def test_a_deleted_thread_starter_from_another_author_still_delivers_replies(self):
        parent, posted, answer = ("1700000000.00000" + n for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=posted, thread=parent,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        rows = [dict(ts=parent, thread_ts=parent, text="This message was deleted.",
                     subtype="tombstone", hidden=True, user="USLACKBOT"),
                dict(ts=answer, thread_ts=parent, text="answer")]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (1, answer))

    def test_a_deleted_reply_does_not_block_later_replies(self):
        root, deleted, answer = (f"1700000000.00000{n}" for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        rows = [dict(ts=root, text=BODY),
                dict(ts=deleted, thread_ts=root, text="This message was deleted.",
                     subtype="tombstone", hidden=True),
                dict(ts=answer, thread_ts=root, text="answer")]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (1, answer))

    def test_a_page_of_only_deleted_replies_does_not_block_later_replies(self):
        root, answer = "1700000000.000001", "1700000000.000016"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        deleted = [dict(ts=f"1700000000.0000{n:02d}", thread_ts=root, subtype="tombstone")
                   for n in range(2, 16)]
        parent = dict(ts=root, text=BODY)
        responses = [{"messages": [parent, *deleted], "has_more": True},
                     {"messages": [parent, dict(ts=answer, thread_ts=root, text="answer")],
                      "has_more": False}]
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER) as connect, \
                patch.object(bus, "api", side_effect=responses) as api:
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"], result["replay"]), (1, answer, False))
        self.assertEqual(connect.call_count, 1)
        self.assertEqual(api.call_args.args[2]["oldest"], deleted[-1]["ts"])
        self.assertEqual([(page["after"], page["replay"]) for page in pages], [(None, False)])

    def test_reading_past_many_deleted_replies_takes_few_reads(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        thread = [dict(ts=f"1700000000.{n:06d}", thread_ts=root, subtype="tombstone")
                  for n in range(2, 6002)]
        thread.append(dict(ts="1700000000.006002", thread_ts=root, text="answer"))
        actions = []

        def call(action, msg, digest=None, data=None):
            actions.append(action)
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        def service(token, method, args):
            rows = [row for row in thread if row["ts"] > args.get("oldest", root)]
            return {"messages": [dict(ts=root, text=BODY), *rows[:args["limit"]]],
                    "has_more": len(rows) > args["limit"]}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", side_effect=service) as api:
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (1, thread[-1]["ts"]))
        self.assertEqual(api.call_count, 31)
        self.assertEqual(actions, ["thread", "receive-page"])

    def test_a_short_scan_past_deleted_replies_does_not_look_for_more(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        parent = dict(ts=root, text=BODY)
        first = dict(ts="1700000000.000002", thread_ts=root, subtype="tombstone")
        skipped = [dict(ts=f"1700000000.{n:06d}", thread_ts=root, subtype="tombstone")
                   for n in range(3, 22)]
        responses = [{"messages": [parent, first], "has_more": True},
                     {"messages": [parent, *skipped]},
                     {"messages": [parent], "has_more": False}]
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER):
            with patch.object(bus, "api", side_effect=responses) as api:
                result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["more"]), (0, False))
        self.assertEqual(api.call_count, 2)
        self.assertEqual(pages[0]["rows"], [])

    def test_a_long_page_that_is_too_large_is_read_again_at_the_ordinary_size(self):
        root, deleted, answer = (f"1700000000.00000{n}" for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        parent = dict(ts=root, text=BODY)
        responses = [{"messages": [parent, dict(ts=deleted, thread_ts=root, subtype="tombstone")],
                      "has_more": True},
                     bus.Hold("invalid_receipt"),
                     {"messages": [parent, dict(ts=answer, thread_ts=root, text="answer")]}]

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", side_effect=responses) as api:
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (1, answer))
        self.assertEqual(api.call_args.args[2]["limit"], 15)

    def test_a_rate_limit_after_a_deleted_page_is_waited_out(self):
        root, deleted, answer = (f"1700000000.00000{n}" for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        parent = dict(ts=root, text=BODY)
        responses = [{"messages": [parent, dict(ts=deleted, thread_ts=root, subtype="tombstone")],
                      "has_more": True},
                     bus.Hold("rate_limited", retry_after_seconds=60),
                     {"messages": [parent, dict(ts=answer, thread_ts=root, text="answer")]}]

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", side_effect=responses), \
                patch.object(bus.time, "sleep") as sleep:
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (1, answer))
        sleep.assert_called_once_with(60)

    def test_a_long_page_that_is_too_large_and_rate_limited_is_still_read(self):
        root, deleted, answer = (f"1700000000.00000{n}" for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        parent = dict(ts=root, text=BODY)
        limited = bus.Hold("rate_limited", retry_after_seconds=60)
        responses = [{"messages": [parent, dict(ts=deleted, thread_ts=root, subtype="tombstone")],
                      "has_more": True},
                     limited, bus.Hold("invalid_receipt"), limited,
                     {"messages": [parent, dict(ts=answer, thread_ts=root, text="answer")]}]

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", side_effect=responses), \
                patch.object(bus.time, "sleep") as sleep:
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (1, answer))
        self.assertEqual(sleep.call_count, 2)

    def test_a_reply_repeating_the_slack_token_is_saved_without_it(self):
        root, answer = (f"1700000000.00000{n}" for n in "12")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        rows = [dict(ts=root, text=BODY),
                dict(ts=answer, thread_ts=root, text=f"key: {TOKEN} again: {TOKEN}")]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (1, answer))
        self.assertEqual(pages[0]["rows"][0]["text"], "key: [redacted] again: [redacted]")

    def test_a_reply_page_checks_text_again_only_after_a_redaction(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        rows = [dict(ts=root, text=BODY)]
        rows.extend(dict(ts=f"1700000000.0000{n:02d}", thread_ts=root, text=f"row-{n}")
                    for n in range(2, 17))
        rows[-1]["text"] = "key: " + TOKEN
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}), \
                patch.object(bus, "_valid_text", wraps=bus._valid_text) as checks:
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(result["imported"], 15)
        self.assertEqual(pages[0]["rows"][-1]["text"], "key: [redacted]")
        self.assertEqual([item.args[0] for item in checks.call_args_list],
                         [row["text"] for row in rows[1:]] + ["key: [redacted]"])

    def test_redaction_that_outgrows_the_text_limit_holds_before_writing_mail(self):
        root, answer = "1700000000.000001", "1700000000.000002"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        local = Mock()
        local.call.return_value = packet
        rows = [dict(ts=root, text=BODY),
                dict(ts=answer, thread_ts=root, text="x" * 4096)]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            with self.assertRaisesRegex(bus.Hold, "message_too_long"):
                bus.receive(local, "x", "issue")
        local.call.assert_called_once_with("thread", "issue")

    def test_a_redaction_marker_holding_the_token_never_enters_local_mail(self):
        root, answer = "1700000000.000001", "1700000000.000002"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        local = Mock()
        local.call.return_value = packet
        rows = [dict(ts=root, text=BODY),
                dict(ts=answer, thread_ts=root, text="key: redacted")]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.receive(local, "redacted", "issue")
        local.call.assert_called_once_with("thread", "issue")

    def test_an_entity_escaped_slack_token_is_saved_without_it(self):
        root, answer = (f"1700000000.00000{n}" for n in "12")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        token = "synthetic<&readonly"
        rows = [dict(ts=root, text=BODY),
                dict(ts=answer, thread_ts=root, text="key: synthetic&lt;&amp;readonly")]
        with patch.object(bus, "connected", return_value=USER):
            with patch.object(bus, "api", return_value={"messages": rows}):
                result = bus.receive(SimpleNamespace(call=call), token, "issue")
        self.assertEqual((result["imported"], result["after"]), (1, answer))
        self.assertEqual(pages[0]["rows"][0]["text"], "key: [redacted]")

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

    def test_replies_sharing_a_file_are_received_without_the_file(self):
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        base = dict(ts="1700000000.000002", thread_ts=packet["external_id"],
                    files=[{"name": "PRIVATE_FILE"}])
        for extra, text in (({"text": "see this"}, "see this"),
                            ({"text": "see this", "subtype": "file_share"}, "see this"),
                            ({"text": "", "subtype": "file_share"}, "[file not imported]"),
                            ({}, "[file not imported]"),
                            ({"subtype": "file_share"}, "[file not imported]"),
                            ({"text": None}, "[file not imported]"),
                            ({"text": None, "subtype": "file_share"}, "[file not imported]")):
            with self.subTest(extra=extra):
                receipt = bus.proof(packet, dict(base, **extra), True)
                self.assertEqual(receipt["text"], text)
                self.assertNotIn("PRIVATE_FILE", json.dumps(receipt))
        row = dict(base, subtype="file_share")
        del row["files"]
        receipt = bus.proof(packet, row, True)
        self.assertEqual(receipt["text"], "[file not imported]")

    def test_a_file_reply_with_only_whitespace_does_not_block_later_replies(self):
        root, shared, answer = (f"1700000000.00000{n}" for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        rows = [dict(ts=root, text=BODY),
                dict(ts=shared, thread_ts=root, text=" \n", subtype="file_share", files=[{}]),
                dict(ts=answer, thread_ts=root, text="answer")]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (2, answer))
        self.assertEqual([row["text"] for row in pages[0]["rows"]], ["[file not imported]", "answer"])

    def test_a_reply_with_only_an_attachment_does_not_block_later_replies(self):
        root, shared, answer = (f"1700000000.00000{n}" for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        for extra in ({"text": ""}, {"text": " \n"}, {"text": None}, {}):
            pages = []

            def call(action, msg, digest=None, data=None, pages=pages):
                if action == "thread":
                    return packet
                pages.append(data)
                return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

            rows = [dict(ts=root, text=BODY),
                    dict(ts=shared, thread_ts=root, subtype="bot_message",
                         bot_profile={"team_id": ROUTE["workspace"]},
                         attachments=[{"text": "PRIVATE_PREVIEW"}], **extra),
                    dict(ts=answer, thread_ts=root, text="answer")]
            with self.subTest(extra=extra), patch.object(bus, "connected", return_value=USER), \
                    patch.object(bus, "api", return_value={"messages": rows}):
                result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
                self.assertEqual((result["imported"], result["after"]), (2, answer))
                self.assertEqual([row["text"] for row in pages[0]["rows"]],
                                 ["[attachment not imported]", "answer"])
                self.assertNotIn("PRIVATE_PREVIEW", json.dumps(pages))

    def test_reply_attachments_are_ignored_but_post_attachments_still_hold(self):
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        reply = dict(ts="1700000000.000002", thread_ts=packet["external_id"],
                     text="answer", attachments=[{"text": "PRIVATE_PREVIEW"}])
        receipt = bus.proof(packet, reply, True)
        self.assertEqual(receipt["text"], "answer")
        self.assertNotIn("PRIVATE_PREVIEW", json.dumps(receipt))
        post = dict(ts=packet["external_id"], text=BODY, attachments=[{}])
        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
            bus.proof(packet, post)

    def test_receipt_senders_are_read_once_per_row(self):
        reads = []

        class Row(dict):
            def get(self, key, default=None):
                if key == "user":
                    reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                if key == "user":
                    reads.append(key)
                return super().__getitem__(key)

        root = "1700000000.000001"
        packet = dict(ROUTE, external_id=root, thread=None, text=BODY)
        row = Row(ts="1700000000.000002", thread_ts=root, text="answer", user=USER)
        key = "1" * 64
        for _ in range(15):
            self.assertEqual(bus.proof(packet, row, True, {USER: key})["sender_sha256"], key)
        self.assertEqual(len(reads), 15)

    def test_reply_pages_do_not_repeat_timestamp_reads(self):
        reads = []

        class Row(dict):
            def get(self, key, default=None):
                if key == "ts":
                    reads.append(key)
                return super().get(key, default)

        root, after = "1700000000.000001", "1700000000.000002"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=after, expect="2" * 64)
        rows = [Row(ts=f"1700000000.0000{n:02d}", thread_ts=root, text="answer")
                for n in range(3, 18)]

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER):
            with patch.object(bus, "api", return_value={"messages": rows}):
                result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(result["imported"], 15)
        self.assertEqual(len(reads), 15)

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
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["matched"], result["imported"], result["more"]), (15, 15, True))
        self.assertEqual(result["after"], rows[-1]["ts"])
        self.assertTrue(pages[0]["more"])

    def test_full_initial_page_without_an_end_marker_checks_for_more(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        rows = [dict(ts=root, text=BODY)]
        rows.extend(dict(ts=f"1700000000.0000{n:02d}", thread_ts=root, text=f"row-{n}")
                    for n in range(2, 16))
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["more"]), (14, True))
        self.assertEqual(result["after"], rows[-1]["ts"])
        self.assertTrue(pages[0]["more"])

        packet["after"] = rows[1]["ts"]
        rows[1:] = rows[2:] + [dict(ts="1700000000.000016", thread_ts=root, text="row-16")]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}) as api:
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(api.call_args.args[2]["oldest"], packet["after"])
        self.assertEqual((result["imported"], result["more"]), (14, True))
        self.assertEqual(result["after"], rows[-1]["ts"])
        self.assertTrue(pages[1]["more"])

    def test_a_reply_from_the_far_future_never_moves_the_saved_cursor(self):
        root, future = "1700000000.000001", "999999999999.000000"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        for subtype in (None, "tombstone"):
            calls = []

            def call(action, msg, digest=None, data=None, calls=calls):
                calls.append(action)
                if action == "thread":
                    return packet
                return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

            rows = [dict(ts=root, text=BODY),
                    dict(ts=future, thread_ts=root, text="answer", subtype=subtype)]
            with self.subTest(subtype=subtype), patch.object(bus, "connected", return_value=USER), \
                    patch.object(bus, "api", return_value={"messages": rows}):
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
                self.assertEqual(calls, ["thread"])

    def test_the_one_day_reply_margin_keeps_the_fraction_of_the_clock(self):
        root, near, far = "1700000000.000001", "1700086400.500000", "1700086400.900001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        rows = [dict(ts=root, text=BODY), dict(ts=near, thread_ts=root, text="answer")]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}), \
                patch.object(bus.time, "time", return_value=1700000000.9):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
            self.assertEqual((result["imported"], result["after"]), (1, near))
            rows[1]["ts"] = "1700086400.900000"
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
            self.assertEqual((result["imported"], result["after"]), (1, rows[1]["ts"]))
            rows[1]["ts"] = far
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.receive(SimpleNamespace(call=call), TOKEN, "issue")

    def test_action_replies_do_not_block_later_replies(self):
        root, action, answer = (f"1700000000.00000{n}" for n in "123")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        rows = [dict(ts=root, text=BODY),
                dict(ts=action, thread_ts=root, text="checks the repair", subtype="me_message"),
                dict(ts=answer, thread_ts=root, text="answer")]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            result = bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual((result["imported"], result["after"]), (2, answer))
        self.assertEqual([row["text"] for row in pages[0]["rows"]],
                         ["checks the repair", "answer"])
        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
            bus.proof(packet, dict(ts=root, text=BODY, subtype="me_message"))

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

    def test_other_workspace_channel_fields_block_posting_job_text(self):
        packet = dict(ROUTE, text=BODY, expect="2" * 64)
        base = {"id": ROUTE["target"], "is_member": True, "is_archived": False,
                "is_ext_shared": False, "is_pending_ext_shared": False}
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kwargs: packet)
        for extra in ({"context_team_id": ROUTE["workspace"]},
                      {"conversation_host_id": ROUTE["workspace"]},
                      {"internal_team_ids": []}):
            with self.subTest(allowed=tuple(sorted(extra))), \
                    patch.object(bus, "identity", return_value=USER), \
                    patch.object(bus, "api", return_value={"channel": dict(base, **extra)}):
                self.assertEqual(bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"]), USER)
        for extra in ({"context_team_id": "T9999999999"}, {"context_team_id": 123},
                      {"conversation_host_id": "T9999999999"}, {"conversation_host_id": 123},
                      {"internal_team_ids": ["T9999999999"]}, {"internal_team_ids": {}}):
            calls = []

            def service(token, method, params, extra=extra, calls=calls):
                calls.append((method, params))
                if method == "auth.test":
                    return {"team_id": ROUTE["workspace"], "user_id": USER}
                self.assertEqual(method, "conversations.info")
                return {"channel": dict(base, **extra)}

            with self.subTest(extra=extra), patch.object(bus, "api", side_effect=service):
                with self.assertRaisesRegex(bus.Hold, "channel_not_approved"):
                    bus.publish(local, TOKEN, "issue", packet["expect"], USER)
                self.assertEqual([item[0] for item in calls], ["auth.test", "conversations.info"])
                self.assertNotIn(BODY, json.dumps([item[1] for item in calls]))

    def test_read_only_calls_retry_once_when_a_reused_connection_drops(self):
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            first = Mock(name="first")
            second = Mock(name="second")
            http.side_effect = [first, second]
            response = first.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":true}'
            params = {"channel": ROUTE["target"]}
            self.assertTrue(bus.api(TOKEN, "conversations.info", params)["ok"])
            first.request.side_effect = TimeoutError()
            response = second.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":true}'
            self.assertTrue(bus.api(TOKEN, "conversations.info", params)["ok"])
            self.assertEqual(http.call_count, 2)
            first.close.assert_called_once()
            second.request.assert_called_once()

    def test_posts_never_use_a_connection_that_went_stale_after_the_checks(self):
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            first = Mock(name="first")
            second = Mock(name="second")
            http.side_effect = [first, second]
            for conn in (first, second):
                response = conn.getresponse.return_value
                response.status = 200
                response.read.return_value = b'{"ok":true}'
            params = {"channel": ROUTE["target"]}
            self.assertTrue(bus.api(TOKEN, "conversations.info", params)["ok"])
            first.request.side_effect = ConnectionResetError()
            self.assertTrue(bus.api(TOKEN, "chat.postMessage", params)["ok"])
            self.assertEqual(http.call_count, 2)
            first.request.assert_called_once()
            first.close.assert_called_once()
            second.request.assert_called_once()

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

    def test_failed_http_responses_name_the_status_slack_returned(self):
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 503
            with self.assertRaisesRegex(bus.Hold, "service_unavailable") as held:
                bus.api(TOKEN, "auth.test", {})
        self.assertEqual(held.exception.details, {"http_status": 503})

    def test_connection_setup_failures_hold_and_allow_the_next_call(self):
        for failure in (OSError("setup failed"), bus.http.client.HTTPException("setup failed")):
            with self.subTest(failure=type(failure).__name__), \
                    patch.object(bus.http.client, "HTTPSConnection") as http:
                conn = http.return_value
                http.side_effect = [failure, conn]
                response = conn.getresponse.return_value
                response.status = 200
                response.read.return_value = b'{"ok":true}'
                with self.assertRaisesRegex(bus.Hold, "service_unavailable"):
                    bus.api(TOKEN, "auth.test", {})
                self.assertIsNone(bus._CONNECTION)
                conn.request.assert_not_called()
                self.assertTrue(bus.api(TOKEN, "auth.test", {})["ok"])
                self.assertEqual(http.call_count, 2)
                bus._CONNECTION = None

    def test_close_failure_does_not_mask_a_connection_error(self):
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            conn = http.return_value
            conn.request.side_effect = TimeoutError()
            conn.close.side_effect = OSError("close failed")
            with self.assertRaisesRegex(bus.Hold, "service_unavailable"):
                bus.api(TOKEN, "auth.test", {})
            self.assertIsNone(bus._CONNECTION)
            conn.close.assert_called_once()

    def test_truncated_response_holds_and_drops_the_connection(self):
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":true}'
            response.length = 10
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.api(TOKEN, "auth.test", {})
            http.return_value.close.assert_called_once()
            self.assertIsNone(bus._CONNECTION)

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

    def test_replacement_connections_reuse_one_checked_tls_context(self):
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":true}'
            response.will_close = True
            for _ in range(10):
                self.assertTrue(bus.api(TOKEN, "auth.test", {})["ok"])
            contexts = [call.kwargs["context"] for call in http.call_args_list]
            self.assertEqual(http.call_count, 10)
            self.assertEqual(len(set(contexts)), 1)

    def test_one_command_receives_ten_pages_of_waiting_replies(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        thread = [dict(ts=f"1700000000.{n:06d}", thread_ts=root, text=f"row-{n}")
                  for n in range(2, 152)]
        argv = ["slack_bus.py", "--spool", "/spool", "--pool", "/pool",
                "--expect-pool", "0" * 64, "--id", "issue", "replies"]

        def service(token, method, args):
            rows = [row for row in thread if row["ts"] > args.get("oldest", root)]
            return {"messages": [dict(ts=root, text=BODY), *rows[:args["limit"]]],
                    "has_more": len(rows) > args["limit"]}

        for extra in ([], ["--replay"]):
            packet["after"] = None
            pages = []

            def call(action, msg, digest=None, data=None, pages=pages):
                if action == "thread":
                    return dict(packet)
                pages.append(data)
                if not data["replay"]:
                    packet["after"] = data["rows"][-1]["external_id"]
                return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

            stdout = io.StringIO()
            with self.subTest(extra=extra), patch.object(bus, "Local") as factory, \
                    patch.object(bus.os, "getenv", return_value=TOKEN), \
                    patch.object(bus, "connected", return_value=USER) as connected, \
                    patch.object(bus, "api", side_effect=service), \
                    patch.object(sys, "argv", argv + extra), \
                    patch.object(sys, "stdout", stdout):
                factory.return_value.call = call
                self.assertEqual(bus.main(), 0)
                self.assertEqual(json.loads(stdout.getvalue()), dict(
                    state="checked", matched=150, imported=150, more=False,
                    replay=bool(extra), after=thread[-1]["ts"]))
                # Every page keeps its own channel check and its own small commit.
                self.assertEqual(connected.call_count, 10)
                self.assertEqual([len(page["rows"]) for page in pages], [15] * 10)
                self.assertEqual([row["external_id"] for page in pages for row in page["rows"]],
                                 [row["ts"] for row in thread])
                self.assertEqual(packet["after"], None if extra else thread[-1]["ts"])

    def test_ten_reply_pages_check_the_identity_once_and_the_channel_every_time(self):
        root = "1700000000.000001"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        thread = [dict(ts=f"1700000000.{n:06d}", thread_ts=root, text=f"row-{n}")
                  for n in range(2, 152)]
        channel = dict(id=ROUTE["target"], is_member=True, is_archived=False, is_ext_shared=False)
        methods = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return dict(packet)
            if data["rows"]:
                packet["after"] = data["rows"][-1]["external_id"]
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        def service(token, method, args):
            methods.append(method)
            if method == "auth.test":
                return {"team_id": ROUTE["workspace"], "user_id": USER}
            if method == "conversations.info":
                return {"channel": channel}
            rows = [row for row in thread if row["ts"] > args.get("oldest", root)]
            return {"messages": [dict(ts=root, text=BODY), *rows[:args["limit"]]],
                    "has_more": len(rows) > args["limit"]}

        local = SimpleNamespace(call=call)
        with patch.object(bus, "api", side_effect=service):
            result = bus.drain(local, TOKEN, "issue")
            self.assertEqual((result["imported"], result["more"]), (150, False))
            self.assertEqual(methods.count("auth.test"), 1)
            self.assertEqual(methods.count("conversations.info"), 10)
            self.assertEqual(methods.count("conversations.replies"), 10)
            # The next run trusts nothing from this one.
            self.assertEqual(bus.drain(local, TOKEN, "issue")["imported"], 0)
        self.assertEqual(methods[-3:], ["auth.test", "conversations.info", "conversations.replies"])

    def test_ten_replayed_pages_read_the_saved_thread_once(self):
        root = "1700000000.000001"
        thread = [dict(ts=f"1700000000.{n:06d}", thread_ts=root, text=f"row-{n}")
                  for n in range(2, 152)]

        def service(token, method, args):
            rows = [row for row in thread if row["ts"] > args.get("oldest", root)]
            return {"messages": [dict(ts=root, text=BODY), *rows[:args["limit"]]],
                    "has_more": len(rows) > args["limit"]}

        for after, replay, matched, reads in ((None, True, 150, 1),
                                              (thread[0]["ts"], False, 149, 1),
                                              (None, False, 150, 10)):
            packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                          text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
            actions = []

            def call(action, msg, digest=None, data=None, packet=packet, actions=actions):
                actions.append(action)
                if action == "thread":
                    return dict(packet)
                if not data["replay"]:
                    packet["after"] = data["rows"][-1]["external_id"]
                return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

            with self.subTest(after=after, replay=replay), \
                    patch.object(bus, "connected", return_value=USER) as connected, \
                    patch.object(bus, "api", side_effect=service):
                result = bus.drain(SimpleNamespace(call=call), TOKEN, "issue", after, replay)
                self.assertEqual((result["matched"], result["more"]), (matched, False))
                self.assertEqual(result["after"], thread[-1]["ts"])
                self.assertEqual(connected.call_count, 10)
                self.assertEqual(actions.count("receive-page"), 10)
                self.assertEqual(actions.count("thread"), reads)

    def test_ten_reply_pages_escape_the_token_once_per_run(self):
        root = "1700000000.000001"
        token = "synthetic<&readonly"
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        thread = [dict(ts=f"1700000000.{n:06d}", thread_ts=root,
                       text="key: synthetic&lt;&amp;readonly synthetic<&readonly")
                  for n in range(2, 152)]
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return dict(packet)
            pages.append(data)
            if data["rows"]:
                packet["after"] = data["rows"][-1]["external_id"]
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        def service(token, method, args):
            rows = [row for row in thread if row["ts"] > args.get("oldest", root)]
            return {"messages": [dict(ts=root, text=BODY), *rows[:args["limit"]]],
                    "has_more": len(rows) > args["limit"]}

        local = SimpleNamespace(call=call)
        with patch.object(bus, "connected", return_value=USER) as connected, \
                patch.object(bus, "api", side_effect=service), \
                patch.object(bus.html, "escape", wraps=bus.html.escape) as escape:
            result = bus.drain(local, token, "issue")
            self.assertEqual((result["imported"], result["more"]), (150, False))
            self.assertEqual(escape.call_count, 1)
            self.assertEqual(connected.call_count, 10)
            self.assertEqual([len(page["rows"]) for page in pages], [15] * 10)
            self.assertEqual([row["text"] for page in pages for row in page["rows"]],
                             ["key: [redacted] [redacted]"] * 150)
            self.assertEqual(bus.drain(local, token, "issue")["imported"], 0)
            self.assertEqual(escape.call_count, 2)

    def test_a_hold_on_a_later_page_still_reports_the_saved_pages(self):
        page = dict(state="checked", matched=15, more=True, imported=15, replay=False,
                    after="1700000000.000016")
        held = bus.Hold("rate_limited", retry_after_seconds=60)
        with patch.object(bus, "receive", side_effect=[dict(page), held]) as receive:
            self.assertEqual(bus.drain(None, TOKEN, "issue"), page)
        self.assertEqual(receive.call_count, 2)
        with patch.object(bus, "receive", side_effect=held):
            with self.assertRaisesRegex(bus.Hold, "rate_limited"):
                bus.drain(None, TOKEN, "issue")

    def test_rate_limit_output_carries_the_retry_after_second_count(self):
        stdout = io.StringIO()
        argv = ["slack_bus.py", "--spool", "/spool", "--pool", "/pool",
                "--expect-pool", "0" * 64, "--id", "issue", "check"]
        with patch.object(bus, "Local") as factory, \
                patch.object(bus.os, "getenv", return_value=TOKEN), \
                patch.object(bus.http.client, "HTTPSConnection") as http, \
                patch.object(sys, "argv", argv), \
                patch.object(sys, "stdout", stdout):
            factory.return_value.call.return_value = dict(ROUTE)
            response = http.return_value.getresponse.return_value
            response.status = 429
            response.getheader.return_value = "17"
            self.assertEqual(bus.main(), 2)
        self.assertEqual(json.loads(stdout.getvalue()), {
            "state": "rate_limited", "check_local_receipt": True, "retry_after_seconds": 17})

    def test_rate_limit_error_bodies_carry_the_retry_after_second_count(self):
        for code in ("ratelimited", "rate_limited"):
            with self.subTest(code=code), patch.object(bus.http.client, "HTTPSConnection") as http:
                response = http.return_value.getresponse.return_value
                response.status = 200
                response.read.return_value = json.dumps({"ok": False, "error": code}).encode("utf8")
                response.getheader.return_value = "17"
                with self.assertRaisesRegex(bus.Hold, "rate_limited") as held:
                    bus.api(TOKEN, "auth.test", {})
                self.assertEqual(held.exception.details, {"retry_after_seconds": 17})

    def test_rate_limit_dates_use_the_service_date_as_their_start(self):
        headers = {"Retry-After": "Sun, 06 Nov 1994 08:50:07 GMT",
                   "Date": "Sun, 06 Nov 1994 08:49:37 GMT"}
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 429
            response.getheader.side_effect = headers.get
            with self.assertRaisesRegex(bus.Hold, "rate_limited") as held:
                bus.api(TOKEN, "auth.test", {})
        self.assertEqual(held.exception.details, {"retry_after_seconds": 30})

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

    def test_oversized_tokens_hold_without_scanning_their_contents(self):
        scans = []

        class Token(str):
            def isprintable(self):
                scans.append(1)
                return super().isprintable()

        with patch.object(bus.http.client, "HTTPSConnection") as http:
            for size in (2048, 100000):
                for _ in range(10):
                    with self.assertRaisesRegex(bus.Hold, "missing_oauth"):
                        bus.api(Token("x" * size), "auth.test", {})
            http.assert_not_called()
        self.assertEqual(scans, [])

    def test_long_token_validation_does_not_iterate_over_characters(self):
        class Token(str):
            def __iter__(self):
                raise AssertionError("token validation iterated over characters")

        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":true}'
            self.assertTrue(bus.api(Token("x" * 2000), "auth.test", {})["ok"])

    def test_long_message_validation_does_not_iterate_over_characters(self):
        class Text(str):
            def __iter__(self):
                raise AssertionError("message validation iterated over characters")

        body = Text("line one\n\t" + "x" * 3900)
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=body)
        row = dict(ts="1700000000.000002", thread_ts=packet["external_id"], text=body)
        self.assertEqual(bus.proof(packet, row, True)["text"], body)
        preview = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=body, expect="2" * 64)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kw:
                                data if action == "deliver" else preview)
        sent = dict(user=USER, ts="1700000000.000001", text=body)
        response = dict(message=sent, channel=ROUTE["target"], ts=sent["ts"])
        with patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                patch.object(bus, "api", return_value=response):
            self.assertEqual(bus.publish(local, TOKEN, "issue", preview["expect"], USER)["text"], body)

    def test_oversized_text_holds_without_scanning_its_contents(self):
        scans = []

        class Text(str):
            def strip(self, *args, **kwargs):
                scans.append("strip")
                return super().strip(*args, **kwargs)

            def isprintable(self):
                scans.append("isprintable")
                return super().isprintable()

        text = Text("x" * 4097)
        root = "1700000000.000001"
        packet = dict(ROUTE, external_id=root, thread=None, text=BODY)
        row = dict(ts="1700000000.000002", thread_ts=root, text=text)
        preview = dict(ROUTE, text=text, expect="2" * 64)
        local = SimpleNamespace(call=lambda *args, **kwargs: preview)
        with patch.object(bus, "connected") as connected, patch.object(bus, "api") as api:
            for _ in range(10):
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.proof(packet, row, True)
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.publish(local, TOKEN, "issue", preview["expect"], USER)
            connected.assert_not_called()
            api.assert_not_called()
        self.assertEqual(scans, [])

    def test_nonblank_text_checks_do_not_copy_trimmed_messages(self):
        trims = []

        class Text(str):
            def strip(self, *args, **kwargs):
                trims.append(1)
                return super().strip(*args, **kwargs)

        root = "1700000000.000001"
        text = Text(" " + "x" * 3998 + " ")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root,
                      thread=None, text=text, expect="2" * 64)
        row = dict(ts="1700000000.000002", thread_ts=root, text=text)
        for _ in range(15):
            self.assertEqual(bus.proof(packet, row, True)["text"], text)
        self.assertEqual(trims, [])
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kw:
                                data if action == "deliver" else packet)
        sent = dict(user=USER, ts=root, text=text)
        response = dict(message=sent, channel=ROUTE["target"], ts=root)
        with patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                patch.object(bus, "api", return_value=response):
            self.assertEqual(bus.publish(local, TOKEN, "issue", packet["expect"], USER)["text"], text)
        self.assertEqual(trims, [])
        for blank in ("", " ", "\t\n", "\u2003"):
            with self.subTest(blank=blank):
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.proof(packet, dict(row, text=blank), True)
                packet["text"] = blank
                with patch.object(bus, "connected") as connected:
                    with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                        bus.publish(local, TOKEN, "issue", packet["expect"], USER)
                    connected.assert_not_called()

    def test_long_surrogate_text_holds_as_invalid_receipt(self):
        text = "x" * 1024 + chr(0xD800)
        root = "1700000000.000001"
        packet = dict(ROUTE, external_id=root, thread=None, text=BODY)
        row = dict(ts="1700000000.000002", thread_ts=root, text=text)
        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
            bus.proof(packet, row, True)
        preview = dict(ROUTE, text=text, expect="2" * 64)
        local = SimpleNamespace(call=lambda *args, **kwargs: preview)
        with patch.object(bus, "connected") as connected, patch.object(bus, "api") as api:
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.publish(local, TOKEN, "issue", preview["expect"], USER)
            connected.assert_not_called()
            api.assert_not_called()

    def test_text_validation_reads_length_once_including_empty_text(self):
        reads = []

        class Text(str):
            def __len__(self):
                reads.append(1)
                return super().__len__()

        for value, valid in (("", False), (" \n", False), ("answer", True),
                             ("x" * 4096, True), ("π" * 2048, True),
                             ("x" * 4097, False)):
            with self.subTest(value=value[:10]):
                reads.clear()
                for _ in range(15):
                    self.assertEqual(bus._valid_text(Text(value)), valid)
                self.assertEqual(reads, [1] * 15)

    def test_plain_text_lengths_do_not_copy_utf8_bytes(self):
        copied = []

        class Text(str):
            def encode(self, *args, **kwargs):
                data = super().encode(*args, **kwargs)
                copied.append(len(data))
                return data

        text = Text("x" * 4096)
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        row = dict(ts="1700000000.000002", thread_ts=packet["external_id"], text=text)
        for _ in range(15):
            self.assertEqual(bus.proof(packet, row, True)["text"], text)
        self.assertEqual(copied, [])

    def test_blank_or_whitespace_tokens_hold_as_missing_oauth_before_connecting(self):
        cases = [(None, "missing_token"), ("", "missing_token"), ("   ", "invalid_token"),
                 ("xoxb-token ", "invalid_token"), (" xoxb-token", "invalid_token"),
                 ("xoxb token", "invalid_token"), ("xoxb\ntoken", "invalid_token")]
        for token, cause in cases:
            with self.subTest(token=token), patch.object(bus.http.client, "HTTPSConnection") as http:
                with self.assertRaisesRegex(bus.Hold, "missing_oauth") as held:
                    bus.api(token, "auth.test", {})
                self.assertEqual(held.exception.details,
                                 {"variable": "SPOOL_SLACK_TOKEN", "next": "set_token",
                                  "cause": cause})
                http.assert_not_called()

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

    def test_non_string_service_error_codes_hold_as_invalid_receipt(self):
        for code in (None, 123, [], {}):
            with self.subTest(code=code), patch.object(bus.http.client, "HTTPSConnection") as http:
                response = http.return_value.getresponse.return_value
                response.status = 200
                response.read.return_value = json.dumps({"ok": False, "error": code}).encode("utf8")
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.api(TOKEN, "auth.test", {})

    def test_missing_channel_membership_names_the_next_step(self):
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":false,"error":"not_in_channel"}'
            with self.assertRaisesRegex(bus.Hold, "not_in_channel") as held:
                bus.api(TOKEN, "conversations.info", {"channel": ROUTE["target"]})
        self.assertEqual(held.exception.details, {"next": "join_channel"})

    def test_a_private_channel_hidden_from_the_app_says_to_join_it(self):
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":false,"error":"channel_not_found"}'
            with self.assertRaisesRegex(bus.Hold, "channel_not_found") as held:
                bus.api(TOKEN, "conversations.info", {"channel": ROUTE["target"]})
        self.assertEqual(held.exception.details, {"next": "join_channel"})

    def test_archived_channel_errors_hold_as_channel_not_approved(self):
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":false,"error":"is_archived"}'
            with self.assertRaisesRegex(bus.Hold, "channel_not_approved"):
                bus.api(TOKEN, "chat.postMessage", {"channel": ROUTE["target"]})

    def test_an_approved_channel_not_yet_joined_says_to_join_it(self):
        channel = dict(id=ROUTE["target"], is_member=False, is_archived=False, is_ext_shared=False)
        for extra, details in (({}, {"next": "join_channel"}), ({"is_ext_shared": True}, {}),
                               ({"is_member": None}, {}), ({"is_member": 0}, {})):
            with self.subTest(extra=extra), patch.object(bus, "identity", return_value=USER), \
                    patch.object(bus, "api", return_value={"channel": dict(channel, **extra)}):
                with self.assertRaisesRegex(bus.Hold, "channel_not_approved") as held:
                    bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"])
            self.assertEqual(held.exception.details, details)

    def test_missing_scopes_name_the_credential_and_next_step(self):
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":false,"error":"missing_scope"}'
            with self.assertRaisesRegex(bus.Hold, "missing_scope") as held:
                bus.api(TOKEN, "auth.test", {})
            self.assertEqual(held.exception.details,
                             {"variable": "SPOOL_SLACK_TOKEN", "next": "set_token"})

    def test_missing_scope_output_names_the_scope_slack_says_is_needed(self):
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b'{"ok":false,"error":"missing_scope","needed":"chat:write"}'
            with self.assertRaisesRegex(bus.Hold, "missing_scope") as held:
                bus.api(TOKEN, "auth.test", {})
            self.assertEqual(held.exception.details,
                             {"variable": "SPOOL_SLACK_TOKEN", "next": "set_token",
                              "needed_scope": "chat:write"})

    def test_missing_scope_does_not_expose_the_token(self):
        token = "chat:write"
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = json.dumps(
                {"ok": False, "error": "missing_scope", "needed": token}).encode("utf8")
            with self.assertRaisesRegex(bus.Hold, "missing_scope") as held:
                bus.api(token, "auth.test", {})
        self.assertEqual(held.exception.details,
                         {"variable": "SPOOL_SLACK_TOKEN", "next": "set_token"})

    def test_missing_scope_lists_name_every_required_permission(self):
        needed = "channels:read,groups:read"
        with patch.object(bus.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = json.dumps(
                {"ok": False, "error": "missing_scope", "needed": needed}).encode("utf8")
            with self.assertRaisesRegex(bus.Hold, "missing_scope") as held:
                bus.api(TOKEN, "conversations.info", {})
        self.assertEqual(held.exception.details,
                         {"variable": "SPOOL_SLACK_TOKEN", "next": "set_token",
                          "needed_scope": needed})

    def test_rejected_tokens_name_the_credential_and_next_step(self):
        for code in ("invalid_auth", "token_revoked", "token_expired", "account_inactive", "not_authed",
                     "not_allowed_token_type"):
            with self.subTest(code=code), patch.object(bus.http.client, "HTTPSConnection") as http:
                response = http.return_value.getresponse.return_value
                response.status = 200
                response.read.return_value = json.dumps({"ok": False, "error": code}).encode("utf8")
                with self.assertRaises(bus.Hold) as held:
                    bus.api(TOKEN, "auth.test", {})
                self.assertEqual(str(held.exception),
                                 "token_revoked" if code == "token_revoked" else "invalid_auth")
                self.assertEqual(held.exception.details,
                                 {"variable": "SPOOL_SLACK_TOKEN", "next": "set_token"})

    def test_missing_or_non_string_message_fields_hold_as_invalid_receipt(self):
        for row in (dict(text=BODY), dict(ts=1700000000, text=BODY)):
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.proof(dict(ROUTE, text=BODY), row)
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id="1700000000.000001",
                      thread=None, text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        local = SimpleNamespace(call=lambda *a, **kw: packet)
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"ok": True}):
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.receive(local, TOKEN, "issue")

    def test_receipts_must_follow_their_thread_parent(self):
        parent = "1700000001.000002"
        packet = dict(ROUTE, text=BODY, thread=parent, external_id=parent)
        for reply in (False, True):
            for timestamp in ("1700000000.999999", "1700000001.000001", parent):
                row = dict(ts=timestamp, thread_ts=parent, text=BODY)
                with self.subTest(reply=reply, timestamp=timestamp):
                    with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                        bus.proof(packet, row, reply)
            row = dict(ts="1700000001.000003", thread_ts=parent, text=BODY)
            self.assertEqual(bus.proof(packet, row, reply)["external_id"], row["ts"])

    def test_malformed_reply_parents_hold_as_invalid_receipt(self):
        for parent in (1700000000, True, [], {}, "not-a-timestamp", "1700000000.12345"):
            for threaded in (False, True):
                packet = dict(ROUTE, text=BODY, external_id=parent,
                              thread=parent if threaded else None)
                row = dict(ts="1700000000.000002", thread_ts=parent, text="answer")
                with self.subTest(parent=parent, threaded=threaded):
                    with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                        bus.proof(packet, row, True)

    def test_non_string_receipt_threads_hold_as_invalid_receipt(self):
        row = dict(ts="1700000000.000002", text=BODY)
        for thread in (1700000000, True, [], {}):
            packet = dict(ROUTE, text=BODY, thread=thread)
            with self.subTest(thread=thread), self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.proof(packet, row)

    def test_hidden_thread_parents_hold_the_whole_reply_page(self):
        parent, posted, answer = (f"1700000000.00000{n}" for n in "123")
        for thread in (None, parent):
            root = parent if thread is None else posted
            packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root,
                          thread=thread, text=BODY, page_sha256="1" * 64,
                          after=None, expect="2" * 64)
            calls = []

            def call(action, msg, digest=None, data=None):
                calls.append(action)
                if action == "thread":
                    return packet
                return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

            rows = [dict(ts=parent, text=BODY, hidden=True),
                    dict(ts=answer, thread_ts=parent, text="answer")]
            with self.subTest(thread=thread), \
                    patch.object(bus, "connected", return_value=USER), \
                    patch.object(bus, "api", return_value={"messages": rows}):
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
            self.assertEqual(calls, ["thread"])

    def test_deleted_thread_parents_hold_the_whole_reply_page(self):
        root, answer = (f"1700000000.00000{n}" for n in "12")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root,
                      thread=None, text=BODY, page_sha256="1" * 64,
                      after=None, expect="2" * 64)
        calls = []

        def call(action, msg, digest=None, data=None):
            calls.append(action)
            if action == "thread":
                return packet
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        rows = [dict(type="message", subtype="tombstone", ts=root,
                     text="This message was deleted."),
                dict(ts=answer, thread_ts=root, text="answer")]
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": rows}):
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(calls, ["thread"])

    def test_falsey_edit_markers_hold_the_whole_receipt(self):
        packet = dict(ROUTE, text=BODY)
        row = dict(ts="1700000000.000001", text=BODY)
        for marker in (dict(edited={}), dict(edited=False)):
            with self.subTest(marker=marker), self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.proof(packet, dict(row, **marker))

        root, answer = (f"1700000000.00000{n}" for n in "12")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", external_id=root, thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        rows = [dict(ts=root, text=BODY, edited={}),
                dict(ts=answer, thread_ts=root, text="answer")]
        pages = []

        def call(action, msg, digest=None, data=None):
            if action == "thread":
                return packet
            pages.append(data)
            return {"state": "recorded", "id": msg, "imported": len(data["rows"])}

        with patch.object(bus, "connected", return_value=USER):
            with patch.object(bus, "api", return_value={"messages": rows}):
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.receive(SimpleNamespace(call=call), TOKEN, "issue")
        self.assertEqual(pages, [])

    def test_foreign_bot_profiles_never_enter_local_mail(self):
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        row = dict(ts="1700000000.000002", thread_ts=packet["external_id"],
                   text="answer", subtype="bot_message")
        for profile in ({"team_id": "T9999999999"}, {"id": "B0000000000"},
                        "T9999999999", None):
            with self.subTest(profile=profile), self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.proof(packet, dict(row, bot_profile=profile), True)
        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
            bus.proof(packet, row, True)
        proven = dict(row, bot_profile={"team_id": ROUTE["workspace"]})
        self.assertEqual(bus.proof(packet, proven, True)["text"], "answer")

    def test_malformed_reply_senders_hold_as_invalid_receipt(self):
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        base = dict(ts="1700000000.000002", thread_ts=packet["external_id"], text="answer")
        for user in ("", "bot", "U123", "@U0000000000", "u0000000000", 0, [], {}):
            with self.subTest(user=user), self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.proof(packet, dict(base, user=user), True)

    def test_hidden_replies_never_enter_local_mail(self):
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        row = dict(ts="1700000000.000002", thread_ts=packet["external_id"], text="answer")
        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
            bus.proof(packet, dict(row, hidden=True), True)
        for visible in (row, dict(row, hidden=False)):
            self.assertEqual(bus.proof(packet, visible, True)["text"], "answer")

    def test_replies_never_carry_terminal_or_format_controls_into_local_mail(self):
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        base = dict(ts="1700000000.000002", thread_ts=packet["external_id"])
        for text in ("answer\x1b[2J", "answer\u202eops", "answer\ufeff"):
            with self.subTest(text=text), self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.proof(packet, dict(base, text=text), True)
        for text in ("line one\nline two", "\tindented"):
            self.assertEqual(bus.proof(packet, dict(base, text=text), True)["text"], text)

    def test_replies_with_unicode_spaces_are_received(self):
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        base = dict(ts="1700000000.000002", thread_ts=packet["external_id"])
        for text in ("10\u00a0km", "10\u202fkm", "a\u2009b", "a\u3000b"):
            with self.subTest(text=text):
                self.assertEqual(bus.proof(packet, dict(base, text=text), True)["text"], text)

    def test_allowed_whitespace_is_normalized_once_during_printable_checks(self):
        packet = dict(ROUTE, external_id="1700000000.000001", thread=None, text=BODY)
        base = dict(ts="1700000000.000002", thread_ts=packet["external_id"])
        copies = []

        class Text(str):
            def replace(self, *args, **kwargs):
                copies.append(1)
                return type(self)(super().replace(*args, **kwargs))

            def translate(self, *args, **kwargs):
                copies.append(1)
                return type(self)(super().translate(*args, **kwargs))

        for text in (Text("line one\nline two"), Text("\tindented")):
            self.assertEqual(bus.proof(packet, dict(base, text=text), True)["text"], text)
        self.assertEqual(len(copies), 2)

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

    def test_unchanged_receipt_text_does_not_repeat_html_escaping(self):
        packet = dict(ROUTE, text=BODY)
        row = dict(ts="1700000000.000001", text=BODY)
        with patch.object(bus.html, "escape", wraps=bus.html.escape) as escape:
            for _ in range(15):
                self.assertEqual(bus.proof(packet, row)["text"], BODY)
        self.assertEqual(escape.call_count, 0)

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

    def test_job_text_holding_the_slack_token_is_never_claimed_or_posted(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text="key: " + TOKEN, expect="2" * 64)
        calls = []

        def call(action, msg, digest=None, data=None, **kw):
            calls.append(action)
            return packet

        with patch.object(bus, "connected", return_value=(USER, 1700000000)) as connected, \
                patch.object(bus, "api") as api:
            with self.assertRaisesRegex(bus.Hold, "token_in_message"):
                bus.publish(SimpleNamespace(call=call), TOKEN, "issue", packet["expect"], USER)
        self.assertEqual(calls, ["preview"])
        connected.assert_not_called()
        api.assert_not_called()

    def test_publish_keys_the_sender_only_once(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kw:
                                data if action == "deliver" else packet)
        sent = dict(user=USER, ts="1700000000.000001", text=BODY)
        response = dict(message=sent, channel=ROUTE["target"], ts=sent["ts"])
        with patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                patch.object(bus, "api", return_value=response), \
                patch.object(bus, "sender_key", wraps=bus.sender_key) as keys:
            receipt = bus.publish(local, TOKEN, "issue", packet["expect"], USER)
        self.assertEqual(receipt["sender_sha256"], bus.sender_key(packet, USER))
        self.assertEqual(keys.call_count, 1)

    def test_unencodable_post_text_is_an_invalid_receipt_that_must_reconcile(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None, **kw:
                                data if action == "deliver" else packet)
        sent = dict(user=USER, ts="1700000000.000001", text="answer" + chr(0xD800))
        response = dict(message=sent, channel=ROUTE["target"], ts=sent["ts"])
        with patch.object(bus, "connected", return_value=(USER, 1700000000)):
            with patch.object(bus, "api", return_value=response):
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt") as held:
                    bus.publish(local, TOKEN, "issue", packet["expect"], USER)
        self.assertEqual(held.exception.details, {"next": "reconcile"})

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

    def test_an_unexpected_failure_after_the_claim_says_to_reconcile(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64)
        stdout = io.StringIO()
        argv = ["slack_bus.py", "--spool", "/spool", "--pool", "/pool",
                "--expect-pool", "0" * 64, "--id", "issue", "post",
                "--expect", packet["expect"], "--sender", USER]
        with patch.object(bus, "Local") as factory, \
                patch.object(bus.os, "getenv", return_value=TOKEN), \
                patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                patch.object(bus, "api", side_effect=RecursionError("nested body")) as api, \
                patch.object(sys, "argv", argv), \
                patch.object(sys, "stdout", stdout):
            factory.return_value.call.return_value = packet
            self.assertEqual(bus.main(), 2)
        self.assertEqual(api.call_count, 1)
        self.assertEqual(json.loads(stdout.getvalue()), {
            "state": "unavailable", "check_local_receipt": True, "next": "reconcile"})

    def test_uncertain_claim_says_to_reconcile_without_posting(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64)

        def call(action, msg, digest=None, data=None, **kw):
            if action == "claim":
                raise bus.Hold("local_hold")
            return packet

        with patch.object(bus, "connected", return_value=(USER, 1700000000)), \
                patch.object(bus, "api") as api:
            with self.assertRaisesRegex(bus.Hold, "local_hold") as held:
                bus.publish(SimpleNamespace(call=call), TOKEN, "issue", packet["expect"], USER)
        self.assertEqual(held.exception.details, {"next": "reconcile"})
        api.assert_not_called()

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
            ("empty", ""), ("blank", "   "), ("control", "answer\x1b[2J"),
            ("oversize", "π" * 2049), ("surrogate", "answer" + chr(0xD800)),
            ("non_string", None),
        ]
        base = dict(ROUTE, pool_sha256="0" * 64, id="issue", expect="2" * 64)
        for name, text in cases:
            packet = dict(base, text=text)
            calls = []

            def call(action, msg, digest=None, data=None, **kw):
                calls.append(action)
                return packet

            local = SimpleNamespace(call=call)
            with self.subTest(text=name):
                with patch.object(bus, "connected", return_value=(USER, 1700000000)) as connected:
                    with patch.object(bus, "api") as api:
                        with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                            bus.publish(local, TOKEN, "issue", packet["expect"], USER)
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

    def test_reconcile_holds_unreceiptable_pending_text_before_calling_slack(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=None, expect="2" * 64,
                      submitted=1700000000, service_time=None, thread=None)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None: packet)
        sent = dict(ts="1700000001.000000", user=USER, text=BODY)
        with patch.object(bus, "pending_sender", return_value=USER) as sender:
            with patch.object(bus, "api", return_value={"messages": [sent]}) as api:
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.reconcile(local, TOKEN, "issue", packet["expect"], sent["ts"], USER)
                sender.assert_not_called()
                api.assert_not_called()

    def test_reconcile_parses_the_post_and_thread_timestamps_once(self):
        splits = []

        class Text(str):
            def split(self, *args, **kwargs):
                splits.append(str(self))
                return super().split(*args, **kwargs)

        root = Text("1700000000.000001")
        posted = Text("1700000000.000002")
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                      submitted=1700000000, service_time=None, thread=root)
        sent = dict(ts=posted, user=USER, text=BODY, thread_ts=root)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None:
                                data if action == "deliver" else packet)
        with patch.object(bus, "pending_sender", return_value=USER):
            with patch.object(bus, "api", return_value={"messages": [sent]}):
                receipt = bus.reconcile(local, TOKEN, "issue", packet["expect"], posted, USER)
        self.assertEqual(receipt["external_id"], posted)
        self.assertEqual(splits.count(str(root)), 1)
        self.assertEqual(splits.count(str(posted)), 1)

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

    def test_a_pending_receipt_without_a_time_floor_holds_as_invalid_receipt(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                      service_time=None, thread=None)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None: packet)
        with patch.object(bus, "pending_sender") as sender, \
                patch.object(bus, "api") as api:
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.reconcile(local, TOKEN, "issue", packet["expect"],
                              "1700000001.000000", USER)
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

    def test_reconcile_holds_non_string_timestamps_before_doing_work(self):
        for value in (None, 1700000000, True, [], {}):
            with self.subTest(timestamp=value), patch.object(bus, "Local") as local, \
                    patch.object(bus, "pending_sender") as sender, \
                    patch.object(bus, "api") as api:
                with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                    bus.reconcile(local, TOKEN, "issue", "2" * 64, value, USER)
                local.call.assert_not_called()
                sender.assert_not_called()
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

    def test_reconcile_holds_timestamps_before_the_thread_parent(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                      submitted=1700000000, thread="1700000001.000002")
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None: packet)
        with patch.object(bus, "pending_sender") as sender, \
                patch.object(bus, "api") as api:
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.reconcile(local, TOKEN, "issue", packet["expect"],
                              "1700000001.000001", USER)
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

    def test_reconcile_keys_the_sender_only_once(self):
        base = dict(ROUTE, pool_sha256="0" * 64, id="issue", text=BODY, expect="2" * 64,
                    submitted=1700000000, service_time=1700000000, thread=None)
        expected_key = bus.sender_key(base, USER)
        packet = dict(base, sender_sha256=expected_key)
        sent = dict(ts="1700000001.000000", user=USER, text=BODY)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None:
                                data if action == "deliver" else packet)
        with patch.object(bus, "connected", return_value=USER), \
                patch.object(bus, "api", return_value={"messages": [sent]}), \
                patch.object(bus, "sender_key", wraps=bus.sender_key) as keys:
            receipt = bus.reconcile(local, TOKEN, "issue", packet["expect"], sent["ts"], USER)
        self.assertEqual(receipt["sender_sha256"], expected_key)
        self.assertEqual(keys.call_count, 1)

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

    def test_unreadable_local_paths_hold_as_invalid_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            pool = root / "pool.json"
            spool = root / "spool"
            pool.write_text("{}")
            spool.write_text("")
            for method in ("is_file", "is_symlink"):
                with self.subTest(method=method), \
                        patch.object(Path, method, side_effect=PermissionError("denied")):
                    with self.assertRaisesRegex(bus.Hold, "invalid_paths"):
                        bus.Local(SimpleNamespace(expect_pool="0" * 64, pool=pool, spool=spool))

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

    def test_malformed_local_route_fields_hold_as_invalid_receipt(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            pool = root / "pool.json"
            spool = root / "spool"
            pool.write_text("{}")
            spool.write_text("")
            local = bus.Local(SimpleNamespace(expect_pool="0" * 64, pool=pool, spool=spool))
            base = dict(ROUTE, version=1, pool_sha256="0" * 64, id="issue", expect="2" * 64)
            for version in (True, 1.0):
                for action, returncode, state in (("preview", 0, "pool_changed"),
                                                 ("receive-page", 1, "invalid_receipt")):
                    item = dict(base, version=version, state="mailbox_full", check_local_receipt=True)
                    completed = SimpleNamespace(returncode=returncode,
                                                stdout=json.dumps(item).encode("utf8"))
                    with self.subTest(version=version, action=action), \
                            patch.object(bus.subprocess, "run", return_value=completed):
                        with self.assertRaisesRegex(bus.Hold, state):
                            local.call(action, "issue")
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

    def test_missing_thread_external_id_holds_as_invalid_receipt(self):
        packet = dict(ROUTE, pool_sha256="0" * 64, id="issue", thread=None,
                      text=BODY, page_sha256="1" * 64, after=None, expect="2" * 64)
        local = SimpleNamespace(call=lambda action, msg, digest=None, data=None: packet)
        with patch.object(bus, "connected") as connected, patch.object(bus, "api") as api:
            with self.assertRaisesRegex(bus.Hold, "invalid_receipt"):
                bus.receive(local, TOKEN, "issue")
        connected.assert_not_called()
        api.assert_not_called()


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
            (latest, [row(1), row(2, "changed")], dict(replay=True, after=None), "local_hold"),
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
        self.assertEqual(record(latest, [row(1)], replay=True, after=None)["imported"], 1)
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
