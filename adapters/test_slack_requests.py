"""Channel mentions become draft missions; nothing is posted and nothing queued."""
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import slack_requests as sr


CHANNEL = "C0000000000"
OTHER_CHANNEL = "C0000000001"
WORKSPACE = "T0000000000"
BOT = "U0000000BOT"
PERSON = "U0000000001"
STRANGER = "U0000000002"
ROOT = "1700000000.000000"
TS1 = "1700000000.000001"
TS2 = "1700000000.000002"
TOKEN = "xoxb-synthetic-readonly"


def row(text=None, user=PERSON, ts=TS1, channel=CHANNEL, **extra):
    base = {"type": "message", "channel": channel, "ts": ts}
    if user is not None:
        base["user"] = user
    if text is not None:
        base["text"] = text
    base.update(extra)
    return base


def mention(body, template="fix-bug", bot=BOT):
    return f"<@{bot}> {template} {body}"


TEMPLATE = {"version": 1, "family": "fix", "root": ".", "goal": "Fix it.",
            "files": ["a.py"], "writable": ["a.py"], "verify": ["true"], "budget": 2}
TEMPLATE2 = {"version": 1, "family": "docs", "root": ".", "goal": "Write docs.",
             "files": ["b.md"], "writable": ["b.md"], "verify": ["true"], "budget": 1}


class Requests(unittest.TestCase):
    def setUp(self):
        self.home = tempfile.TemporaryDirectory()
        self.addCleanup(self.home.cleanup)
        base = Path(self.home.name)
        self.templates = base / "templates"
        self.templates.mkdir()
        (self.templates / "fix-bug.json").write_text(json.dumps(TEMPLATE))
        (self.templates / "docs-run.json").write_text(json.dumps(TEMPLATE2))
        self.drafts = base / "drafts"
        self.drafts.mkdir()
        self.cfg = SimpleNamespace(channel=CHANNEL, people={PERSON}, bot=BOT,
                                   workspace=None, drafts=self.drafts,
                                   templates=sr.load_templates(self.templates, self.drafts))
        self.state = {"version": 1, "seen": {}, "cursor": None, "threads": []}

    def files(self):
        return sorted(path.name for path in self.drafts.glob("*.json")
                      if path.name != ".slack-requests.json")

    def origin(self, name):
        return json.loads((self.drafts / "from" / name).read_text())

    def test_allowed_person_and_template_give_one_draft(self):
        report = sr.process([row(mention("the login link is old"))], self.cfg,
                            self.state, self.drafts)
        # `spool queue add --id` takes this name as it is, and that has no capital letters.
        name = "c0000000000-1700000000-000001.json"
        self.assertEqual(report["drafts"], [name])
        item = self.origin(name)
        self.assertEqual(item["kind"], "slack_request")
        self.assertEqual(item["template"], "fix-bug")
        self.assertEqual(item["channel"], CHANNEL)
        self.assertEqual(item["thread"], TS1)
        self.assertEqual(item["ts"], TS1)
        self.assertEqual(item["sender"], PERSON)
        self.assertEqual(item["request"], "the login link is old")
        mission = dict(TEMPLATE, goal='Fix it.\n\n"the login link is old"', root="../templates")
        self.assertEqual(json.loads((self.drafts / name).read_text()), mission)

    def test_a_draft_that_waits_follows_its_template_and_any_other_stays(self):
        rows = [row(mention("the export"), ts=ts) for ts in (TS1, TS2)]
        names = sr.process(rows, self.cfg, self.state, self.drafts)["drafts"]
        self.assertEqual(sr.renew(self.cfg, names), 0)
        mine = json.loads((self.drafts / names[1]).read_text())
        (self.drafts / names[1]).write_text(json.dumps(dict(mine, budget=7)))
        at = (self.drafts / "from" / names[0]).stat().st_mtime_ns
        for budget in (3, 4):
            self.cfg.templates["fix-bug"] = dict(TEMPLATE, goal="Repair it.", budget=budget)
            self.assertEqual(sr.renew(self.cfg, names), 1)
            new = json.loads((self.drafts / names[0]).read_text())
            self.assertEqual((new["goal"], new["budget"]), ('Repair it.\n\n"the export"', budget))
        self.assertEqual((self.drafts / "from" / names[0]).stat().st_mtime_ns, at)
        self.assertEqual(json.loads((self.drafts / names[1]).read_text())["budget"], 7)

    def test_a_draft_names_the_project_of_its_template(self):
        for root in (".", "../app", str(self.drafts.parent / "far")):
            with self.subTest(root):
                (self.templates / "fix-bug.json").write_text(json.dumps(dict(TEMPLATE, root=root)))
                found = sr.load_templates(self.templates, self.drafts)["fix-bug"]["root"]
                self.assertEqual((self.drafts / found).resolve(), (self.templates / root).resolve())

    @unittest.skipUnless(os.name == "posix", "links")
    def test_a_draft_names_the_project_of_its_template_when_its_folder_is_behind_a_link(self):
        # Every temporary folder of a Mac is.
        link = self.drafts.parent / "far" / "link"
        link.parent.mkdir()
        link.symlink_to(self.drafts)
        found = sr.load_templates(self.templates, link)["fix-bug"]["root"]
        self.assertEqual((link / found).resolve(), self.templates.resolve())

    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN for the real queue")
    def test_the_queue_takes_every_draft(self):
        pool = Path(self.home.name) / "pool.json"
        pool.write_text(json.dumps({
            "version": 1, "default": "solo",
            "groups": {"offline": {"billing": "local", "slots": 1, "limit": 10}},
            "resources": {"worker": {"group": "offline", "command": ["never-run"], "units": 1, "context_bytes": 8192}},
            "actions": {"solo": {"writer": "worker"}}}))
        (self.templates / "a.py").write_text("print()\n")
        sr.process([row(mention("the login link is old"))], self.cfg, self.state, self.drafts)
        spool = Path(os.environ["SPOOL_BIN"]).resolve(strict=True)
        done = subprocess.run([spool, "queue", "add", self.drafts / self.files()[0], "--id", "asked", "--pool", pool],
                              capture_output=True, encoding="utf-8", timeout=30, env={**os.environ, "HOME": self.home.name})
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertTrue(json.loads(done.stdout)["accepted"])

    def test_same_message_read_twice_gives_no_second_draft(self):
        rows = [row(mention("again"))]
        first = sr.process(rows, self.cfg, self.state, self.drafts)
        # A new run reads a saved state.
        state = json.loads(json.dumps(self.state))
        second = sr.process(rows, self.cfg, state, self.drafts)
        self.assertEqual(len(first["drafts"]), 1)
        self.assertEqual(second["drafts"], [])
        self.assertEqual(second["known"], 1)
        self.assertEqual(len(self.files()), 1)
        # A run that ended between the two files wrote only where the draft comes from.
        (self.drafts / first["drafts"][0]).unlink()
        third = sr.process(rows, self.cfg, {"version": 1, "seen": {}}, self.drafts)
        self.assertEqual(third["drafts"], first["drafts"])

    def test_bot_edit_stranger_other_channel_and_other_type_give_nothing(self):
        rows = [row(mention("x"), user=None, bot_id="B001", subtype="bot_message"),
                row(mention("x"), user=None, bot_id="B001"),
                row(mention("x"), subtype="bot_message"),
                row(mention("x"), edited={"user": PERSON, "ts": TS1}),
                row(mention("x"), subtype="message_changed"),
                row(mention("x"), user=STRANGER),
                row(mention("x"), channel=OTHER_CHANNEL),
                row(mention("x"), type="hello"),
                "not a message"]
        report = sr.process(rows, self.cfg, self.state, self.drafts)
        self.assertEqual(report["drafts"], [])
        self.assertEqual(report["ignored"], len(rows))
        self.assertEqual(self.files(), [])

    def test_unknown_template_is_reported_once(self):
        rows = [row(mention("please", template="nope"))]
        report = sr.process(rows, self.cfg, self.state, self.drafts)
        self.assertEqual(report["drafts"], [])
        self.assertEqual(report["unknown_templates"],
                         [{"template": "nope", "ts": TS1, "sender": PERSON}])
        again = sr.process(rows, self.cfg, self.state, self.drafts)
        self.assertEqual(again["unknown_templates"], [])
        self.assertEqual(again["known"], 1)

    def test_request_in_a_reply_belongs_to_the_same_thread(self):
        report = sr.process([row(mention("later"), ts=TS2, thread_ts=ROOT)],
                            self.cfg, self.state, self.drafts)
        self.assertEqual(len(report["drafts"]), 1)
        item = self.origin(report["drafts"][0])
        self.assertEqual(item["thread"], ROOT)
        self.assertEqual(item["ts"], TS2)

    def test_mention_must_lead_and_request_must_be_short(self):
        cases = ["hi " + mention("x"), mention("x", bot=STRANGER),
                 f"<@{BOT}>", f"<@{BOT}> fix-bug", f"<@{BOT}> fix-bug ",
                 mention("x" * (sr.REQUEST_LIMIT + 1))]
        rows = [row(text, ts=f"1700000000.{n:06d}") for n, text in enumerate(cases, 10)]
        report = sr.process(rows, self.cfg, self.state, self.drafts)
        self.assertEqual(report["drafts"], [])
        self.assertEqual(report["ignored"], 3)
        # These meant Spool, so they are not dropped without a word, and are named once.
        self.assertEqual([each["why"] for each in report["refused"]], ["no_request", "no_request", "too_long"])
        self.assertEqual(sr.process(rows, self.cfg, self.state, self.drafts)["refused"], [])
        # A mention followed by a template-shaped word that is no template is named.
        report = sr.process([row(f"<@{BOT}> not-a-template x")], self.cfg,
                            self.state, self.drafts)
        self.assertEqual([u["template"] for u in report["unknown_templates"]],
                         ["not-a-template"])

    def test_what_people_ordinarily_write_becomes_a_request(self):
        file = {"id": "F1", "name": "PRIVATE.png"}
        cases = [(mention("word " * 1000), {}, ("word " * 1000).strip()),
                 (mention("last\u00a0row \U0001f469\u200d\U0001f4bb"), {}, "last row \U0001f469\U0001f4bb"),
                 (mention("bad\x01bell"), {}, "badbell"),
                 (mention("the export", template="Fix-bug"), {}, "the export"),
                 (mention("the export", template="fix-bug:"), {}, "the export"),
                 (mention("in a thread"), {"thread_ts": ROOT, "subtype": "thread_broadcast"}, "in a thread"),
                 (mention("as here"), {"subtype": "file_share", "files": [file]}, "as here\n\n" + sr.FILE)]
        for n, (text, more, request) in enumerate(cases, 10):
            report = sr.process([row(text, ts=f"1700000000.{n:06d}", **more)],
                                self.cfg, self.state, self.drafts)
            self.assertEqual(len(report["drafts"]), 1, text[:40])
            item = self.origin(report["drafts"][0])
            self.assertEqual((item["template"], item["request"]), ("fix-bug", request))
            self.assertNotIn("PRIVATE", (self.drafts / report["drafts"][0]).read_text())

    def test_a_goal_that_gets_too_long_does_not_end_the_look(self):
        self.cfg.templates["fix-bug"]["goal"] = "g" * 60_000
        rows = [row(mention("x" * 10_000)), row(mention("short"), ts=TS2)]
        report = sr.process(rows, self.cfg, self.state, self.drafts)
        self.assertEqual((len(report["drafts"]), report["refused"][0]["why"]), (1, "too_long"))

    def test_a_draft_that_a_full_disk_left_empty_is_written_again(self):
        rows = [row(mention("the export"))]
        full = OSError(28, "No space left on device")
        real = sr.write_once

        def write(path, raw):
            real(path, b"")
            raise full

        with patch.object(sr, "write_once", side_effect=write), self.assertRaises(OSError):
            sr.process(rows, self.cfg, dict(self.state, seen={}), self.drafts)
        self.assertEqual(list((self.drafts / "from").iterdir()), [], "nothing that is half there")
        # One of an older version is.
        (self.drafts / "from" / sr.draft_name(CHANNEL, TS1)).touch()
        report = sr.process(rows, self.cfg, dict(self.state, seen={}), self.drafts)
        self.assertEqual(self.origin(report["drafts"][0])["request"], "the export")

    def test_the_position_is_replaced_as_a_whole_and_an_empty_one_begins_anew(self):
        path = self.drafts / ".slack-requests.json"
        sr.save_state(path, dict(self.state, cursor=TS1))
        with patch.object(sr.os, "fsync", side_effect=OSError(28, "full")), self.assertRaises(OSError):
            sr.save_state(path, dict(self.state, cursor=TS2))
        self.assertEqual(sr.load_state(path)["cursor"], TS1)
        self.assertEqual([each.name for each in self.drafts.iterdir()], [path.name])
        path.write_bytes(b"")
        self.assertEqual(sr.load_state(path), self.state)

    def test_entities_in_the_request_are_restored(self):
        report = sr.process([row(mention("a &lt;b&gt; &amp; &amp;lt;"))], self.cfg,
                            self.state, self.drafts)
        item = self.origin(report["drafts"][0])
        self.assertEqual(item["request"], "a <b> & &lt;")

    def test_colon_and_thread_parent_also_count(self):
        report = sr.process([row(f"<@{BOT}>: fix-bug now")], self.cfg,
                            self.state, self.drafts)
        self.assertEqual(len(report["drafts"]), 1)

    def test_only_read_methods_ever_leave_this_adapter(self):
        with self.assertRaises(sr.Hold):
            sr.api(TOKEN, "chat.postMessage", {})
        with self.assertRaises(sr.Hold):
            sr.api(TOKEN, "conversations.join", {})

    def test_fetch_reads_history_and_replies_and_posts_nothing(self):
        calls = []

        def fake(token, method, params):
            calls.append((method, dict(params)))
            self.assertEqual(token, TOKEN)
            if method == "auth.test":
                return {"ok": True, "team_id": WORKSPACE, "user_id": BOT}
            if method == "conversations.info":
                return {"ok": True, "channel": {"id": CHANNEL, "is_member": True,
                                                "is_archived": False, "is_ext_shared": False}}
            if method == "conversations.history":
                self.assertEqual(params["channel"], CHANNEL)
                return {"ok": True, "messages": [
                    row(mention("top"), ts=TS2),
                    row("parent", ts=ROOT, thread_ts=ROOT,
                        reply_count=1, latest_reply=TS1)]}
            if method == "conversations.replies":
                self.assertEqual((params["channel"], params["ts"]), (CHANNEL, ROOT))
                return {"ok": True, "messages": [
                    row("parent", ts=ROOT, thread_ts=ROOT),
                    row(mention("inner", template="docs-run"),
                        ts=TS1, thread_ts=ROOT)]}
            raise AssertionError(method)

        state = dict(self.state)
        with patch.object(sr, "api", side_effect=fake):
            user, rows, threads, latest = sr.fetch(TOKEN, WORKSPACE, CHANNEL, state)
        self.assertEqual((user, latest), (BOT, TS2))
        self.assertEqual({call[0] for call in calls},
                         {"auth.test", "conversations.info",
                          "conversations.history", "conversations.replies"})
        self.assertEqual(threads, {ROOT})
        self.assertTrue(all(r["channel"] == CHANNEL for r in rows))
        report = sr.process(rows, self.cfg, state, self.drafts)
        self.assertEqual(len(report["drafts"]), 2)
        self.assertEqual({self.origin(name)["thread"] for name in report["drafts"]}, {ROOT, TS2})

    def test_main_over_stdin_and_fetch(self):
        argv = ["--channel", CHANNEL, "--person", PERSON,
                "--templates", str(self.templates), "--drafts", str(self.drafts)]
        payload = json.dumps({"messages": [row(mention("one"))]}).encode()
        stdin = SimpleNamespace(buffer=io.BytesIO(payload))
        with patch.object(sys, "stdin", stdin), patch("sys.stdout", io.StringIO()) as out:
            self.assertEqual(sr.main([*argv, "--bot", BOT]), 0)
        result = json.loads(out.getvalue())
        self.assertEqual(result["state"], "recorded")
        self.assertEqual(len(result["drafts"]), 1)

        stdin = SimpleNamespace(buffer=io.BytesIO(payload))
        with patch.object(sys, "stdin", stdin), patch("sys.stdout", io.StringIO()) as out:
            self.assertEqual(sr.main([*argv, "--bot", BOT]), 0)
        self.assertEqual(json.loads(out.getvalue())["known"], 1)

        def fake(token, method, params):
            if method == "auth.test":
                return {"ok": True, "team_id": WORKSPACE, "user_id": BOT}
            if method == "conversations.info":
                return {"ok": True, "channel": {"id": CHANNEL, "is_member": True,
                                                "is_archived": False, "is_ext_shared": False}}
            if method == "conversations.history":
                return {"ok": True, "messages": [row(mention("two"), ts=TS2)]}
            raise AssertionError(method)

        with patch.dict(os.environ, {"SPOOL_SLACK_TOKEN": TOKEN}), \
                patch.object(sr, "api", side_effect=fake), \
                patch("sys.stdout", io.StringIO()) as out:
            self.assertEqual(sr.main([*argv, "--fetch", "--workspace", WORKSPACE]), 0)
        result = json.loads(out.getvalue())
        self.assertEqual(result["state"], "recorded")
        self.assertEqual(result["cursor"], TS2)
        self.assertEqual(len(result["drafts"]), 1)
        state = json.loads((self.drafts / ".slack-requests.json").read_text())
        self.assertEqual(state["cursor"], TS2)
        # Everything the adapter wrote stayed inside the drafts folder.
        base = Path(self.home.name)
        self.assertEqual(sorted(p.name for p in base.iterdir()), ["drafts", "templates"])

    def looks(self, history, replies=lambda params: [], calls=None):
        """Look once at a channel that answers with pages of `history`, newest first."""
        def fake(token, method, params):
            if calls is not None:
                calls.append((method, params.get("ts")))
            if method == "auth.test":
                return {"ok": True, "team_id": WORKSPACE, "user_id": BOT}
            if method == "conversations.info":
                return {"ok": True, "channel": {"id": CHANNEL, "is_member": True,
                                                "is_archived": False, "is_ext_shared": False}}
            if method == "conversations.replies":
                return {"ok": True, "messages": replies(params)}
            after = sr.stamp(params.get("oldest", "0.0"))
            rows = [r for r in history if sr.stamp(r["ts"]) > after]
            rows.sort(key=lambda r: sr.stamp(r["ts"]), reverse=True)
            at = int(params.get("cursor", 0))
            more = at + 100 < len(rows)
            return {"ok": True, "messages": [dict(r) for r in rows[at:at + 100]], "has_more": more,
                    "response_metadata": {"next_cursor": str(at + 100) if more else ""}}

        with patch.dict(os.environ, {"SPOOL_SLACK_TOKEN": TOKEN}), \
                patch.object(sr, "api", side_effect=fake), \
                patch("sys.stdout", io.StringIO()) as out:
            code = sr.main(["--channel", CHANNEL, "--person", PERSON, "--fetch",
                            "--templates", str(self.templates), "--drafts", str(self.drafts),
                            "--workspace", WORKSPACE])
        return code, json.loads(out.getvalue())

    def test_a_message_that_comes_while_the_threads_are_read_is_not_lost(self):
        history = [row("parent", ts=ROOT, thread_ts=ROOT, reply_count=1)]
        between, later = "1700000500.000001", "1700000500.000002"

        def replies(params):
            if len(history) == 1:
                history.append(row(mention("between"), ts=between))
            return [row("a reply", ts=later, thread_ts=ROOT)]

        self.assertEqual(self.looks(history, replies)[1]["drafts"], [])
        code, report = self.looks(history, replies)
        self.assertEqual((code, len(report["drafts"])), (0, 1))
        self.assertEqual(self.origin(report["drafts"][0])["ts"], between)

    def test_a_request_below_a_message_that_had_no_answer_yet_is_read(self):
        first, second = "1700000000.000000", "1700000100.000000"
        history = [row("the export is broken", ts=first), row("and lunch", ts=second)]
        self.assertEqual(self.looks(history)[1]["drafts"], [])
        asked = "1700000200.000000"
        history[0].update(thread_ts=first, reply_count=1, latest_reply=asked)
        calls = []
        replies = lambda params: [row(mention("this"), ts=asked, thread_ts=first)]
        self.assertEqual(len(self.looks(history, replies, calls)[1]["drafts"]), 1)
        self.assertEqual([ts for method, ts in calls if method == "conversations.replies"], [first])
        # The channel goes on, and nobody asks that thread again as long as it is quiet.
        history.append(row("more", ts="1700000300.000000"))
        self.assertEqual(self.looks(history, replies)[1]["drafts"], [])
        calls = []
        self.looks(history, replies, calls)
        self.assertNotIn("conversations.replies", [method for method, _ in calls])

    def test_a_pause_that_slack_asks_for_does_not_throw_the_look_away(self):
        history = [row("topic", ts=f"17000000{n:02d}.000000", reply_count=1) for n in range(10, 20)]
        history.append(row(mention("top"), ts="1700000100.000000"))
        below = "1700000200.000000"
        answered, clock = [], [0.0]

        def replies(params):
            if len(answered) in (3, 7):
                answered.append(None)
                raise sr.Hold("rate_limited", retry_after_seconds=30)
            answered.append(params["ts"])
            return [row(mention("below"), ts=below, thread_ts=params["ts"])] if params["ts"].startswith("1700000010") else []

        with patch.object(sr.time, "monotonic", side_effect=lambda: clock[0]), \
                patch.object(sr.time, "sleep", side_effect=lambda s: clock.append(clock.pop() + s)):
            code, report = self.looks(history, replies)
            self.assertEqual((code, len(report["drafts"]), clock), (0, 2, [60.0]))

            # It goes on for too long. What was read by then is kept, and the rest is read later.
            history.append(row(mention("again"), ts="1700000300.000000"))
            late, deaf = "1700000400.000000", [True]

            def replies(params):
                if deaf[0]:
                    raise sr.Hold("rate_limited", retry_after_seconds=100)
                return [row(mention("late"), ts=late, thread_ts=params["ts"])] if params["ts"].startswith("1700000010") else []

            code, report = self.looks(history, replies)
            self.assertEqual((code, report["state"]), (2, "rate_limited"))
            self.assertEqual(len(self.files()), 3)
            deaf[0] = False
            code, report = self.looks(history, replies)
            self.assertEqual((code, len(report["drafts"]), len(self.files())), (0, 1, 4))

    def test_a_page_of_long_posts_is_read(self):
        class Answer:
            status, will_close = 200, False
            read = staticmethod(lambda most: json.dumps({"ok": True, "text": "x" * 3_000_000}).encode()[:most])

        with patch.object(sr, "_connection") as connection:
            connection.return_value.getresponse.return_value = Answer()
            self.assertEqual(len(sr.api(TOKEN, "auth.test", {})["text"]), 3_000_000)

    def test_a_channel_with_many_messages_begins_and_goes_on(self):
        def many(first, count):
            return [row("words", ts=f"{first + n}.000000") for n in range(count)]

        history = many(1700000000, 5000)
        history.append(row(mention("first"), ts="1700009000.000000"))
        code, report = self.looks(history)
        self.assertEqual((code, len(report["drafts"])), (0, 1))
        # The same after a long pause.
        history += many(1700010000, 5000)
        history.append(row(mention("second"), ts="1700019000.000000"))
        code, report = self.looks(history)
        self.assertEqual((code, len(report["drafts"])), (0, 1))
        self.assertEqual(self.looks(history)[1]["drafts"], [])

    def test_fetch_without_a_token_and_a_wrong_workspace(self):
        argv = ["--channel", CHANNEL, "--person", PERSON,
                "--templates", str(self.templates), "--drafts", str(self.drafts),
                "--fetch", "--workspace", WORKSPACE]
        with patch.dict(os.environ, {}, clear=True), \
                patch("sys.stdout", io.StringIO()) as out:
            self.assertEqual(sr.main(argv), 2)
        self.assertEqual(json.loads(out.getvalue())["state"], "missing_oauth")

        def fake(token, method, params):
            return {"ok": True, "team_id": "T9999999999", "user_id": BOT}

        with patch.dict(os.environ, {"SPOOL_SLACK_TOKEN": TOKEN}), \
                patch.object(sr, "api", side_effect=fake), \
                self.assertRaises(sr.Hold) as held:
            sr.fetch(TOKEN, WORKSPACE, CHANNEL, dict(self.state))
        self.assertEqual(str(held.exception), "different_workspace")

    def test_malformed_rows_and_templates_are_refused(self):
        cfg = SimpleNamespace(**dict(vars(self.cfg), workspace=WORKSPACE))
        bad = [row(mention("x"), ts="not-a-ts"), row(mention("x"), ts=TS1, thread_ts=5),
               row(ts=TS2), row(mention("x"), ts="1700000000.000009", team="T9999999999")]
        report = sr.process(bad, cfg, self.state, self.drafts)
        self.assertEqual(report["drafts"], [])
        self.assertEqual(report["ignored"], len(bad))
        # Templates need version 1 and a goal, and need a name that is a word.
        (self.templates / "fix-bug.json").write_text('{"version": 2, "goal": "x"}')
        with self.assertRaises(sr.Hold):
            sr.load_templates(self.templates, self.drafts)
        (self.templates / "fix-bug.json").write_text(json.dumps(TEMPLATE))
        (self.templates / "not a name.json").write_text(json.dumps(TEMPLATE))
        with self.assertRaises(sr.Hold):
            sr.load_templates(self.templates, self.drafts)

    def test_executable_reads_standard_input(self):
        program = str(Path(__file__).resolve().with_name("slack_requests.py"))
        payload = json.dumps([row(mention("three")), row(mention("bot"), bot_id="B1")])
        env = {"PATH": os.environ.get("PATH", ""), "SystemRoot": os.environ.get("SystemRoot", "")}
        env = {k: v for k, v in env.items() if v}
        done = subprocess.run(
            [sys.executable, "-B", program, "--channel", CHANNEL, "--person", PERSON,
             "--templates", str(self.templates), "--drafts", str(self.drafts), "--bot", BOT],
            input=payload.encode(), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            env=env, timeout=30, check=False)
        self.assertEqual(done.returncode, 0)
        self.assertEqual(len(json.loads(done.stdout)["drafts"]), 1)


if __name__ == "__main__":
    unittest.main()
