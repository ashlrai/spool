"""Offline delivery proofs through the official API boundary and real local CLI."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import slack_bus as bus


TOKEN = "synthetic-readonly"
USER = "U0000000000"
ROUTE = dict(transport="slack", workspace="T0000000000", target="C0000000000")
BODY = "PRIVATE_HANDOFF"
BIN = Path(os.getenv("SPOOL_BIN", "target/debug/spool")).absolute()


class SlackTests(unittest.TestCase):
    def test_identity_and_external_shares_are_checked_before_release(self):
        with patch.object(bus, "api", return_value={"team_id": "T1111111111"}) as api:
            with self.assertRaisesRegex(bus.Hold, "different_workspace"):
                bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"])
            self.assertEqual(api.call_count, 1)
        original = {"id": ROUTE["target"], "is_member": True, "is_ext_shared": False, "is_archived": False}
        for invalid in [{"id": "C2222222222"}, {"is_member": False}, {"is_archived": True},
                        {"is_ext_shared": True}, {"is_im": True}, {"is_mpim": True}]:
            with patch.object(bus, "api", return_value={"channel": dict(original, **invalid)}), \
                    patch.object(bus, "identity", return_value=USER):
                with self.assertRaisesRegex(bus.Hold, "channel_not_approved"):
                    bus.connected(TOKEN, ROUTE["workspace"], ROUTE["target"])

    def test_untrusted_service_bodies_never_enter_mail_or_trigger_redirects(self):
        with self.assertRaises(bus.Hold):
            bus.decode(b'{"ok":true,"ok":false}')
        for code in [302, 429, 500]:
            with patch.object(bus.http.client, "HTTPSConnection") as http:
                req = http.return_value
                req.getresponse.return_value.status = code
                with self.assertRaises(bus.Hold):
                    bus.api(TOKEN, "auth.test", {})
                http.assert_called_once_with("slack.com", 443, timeout=15)
                self.assertEqual(req.request.call_count, 1)
                req.close.assert_called_once()
        with self.assertRaises(bus.Hold):
            bus.api(TOKEN, "https://example.invalid/", {})
        for extra in [dict(edited=True), dict(files=[1]), dict(subtype="message_changed"),
                      dict(attachments=[{}]), dict(text="altered"), dict(thread_ts="1700000000.000002")]:
            with self.assertRaises(bus.Hold):
                bus.proof(dict(ROUTE, text=BODY), dict(dict(ts="1700000000.000001", text=BODY), **extra))


@unittest.skipUnless(BIN.is_file(), "build the engine before the Slack receipt tests")
class BridgeTests(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        root = Path(home.name).resolve()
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
            return {"channel": dict(id=ROUTE["target"], is_member=True, is_archived=False, is_ext_shared=False)}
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
        for _ in range(2):
            self.assertEqual(bus.receive(self.local, TOKEN, "issue", None)["matched"], 1)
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
            b = bus.receive(self.local, TOKEN, "issue", a["after"])
        self.assertEqual(a, dict(state="checked", more=True, after=first, matched=1))
        self.assertEqual(b, dict(state="checked", more=False, after=second, matched=1))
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


if __name__ == "__main__":
    unittest.main()
