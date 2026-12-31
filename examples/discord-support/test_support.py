"""Only synthetic, reduced command data. No Discord account or network."""
import io
import unittest
from contextlib import redirect_stderr, redirect_stdout
from unittest.mock import patch

from support import COMMANDS, reply


ROOM = dict(application_id="1", guild_id="2", channel_id="3")
REPO = "https://github.com/ashlrai/spool"
PAGES = REPO + "/blob/f4d5eede5f497572da14dd2ab45290aced53dcd3/"


def command(name="ask", question="How do I get started?"):
    data = dict(type=1, name=name, guild_id="2")
    if question is not None:
        data["options"] = [dict(type=3, name="question", value=question)]
    return dict(ROOM, type=2, context=0, authorizing_integration_owners={"0": "2"}, data=data)


class SupportTests(unittest.TestCase):
    def content(self, question=None, name="ask"):
        result = reply(command(name, question), **ROOM)
        text = result["data"]["content"]
        self.assertEqual(result, {"type": 4, "data": {
            "content": text, "allowed_mentions": {"parse": []}, "flags": 68}})
        self.assertTrue(0 < len(text) <= 2000)
        self.assertNotIn("@", text)
        return text

    def test_registration_and_entry_points(self):
        self.assertEqual([c["name"] for c in COMMANDS], ["start", "docs", "ask"])
        for spec in COMMANDS:
            self.assertEqual(spec["type"], 1)
            self.assertTrue(1 <= len(spec["description"]) <= 100)
            self.assertNotIn("contexts", spec)
            self.assertNotIn("integration_types", spec)
        self.assertFalse(any("options" in c for c in COMMANDS[:2]))
        option, = COMMANDS[2]["options"]
        self.assertEqual((option["name"], option["type"], option["required"],
                          option["min_length"], option["max_length"]),
                         ("question", 3, True, 1, 240))
        self.assertIn("no account", self.content(name="start"))
        self.assertIn(PAGES + "docs/README.md", self.content(name="docs"))

    def test_answers_with_evidence(self):
        for question, excerpt, page in [
            ("  Can I TRY   Spool offline? ", "stays on your computer", "docs/start.md"),
            ("How do I install Spool?", "Git and Python 3.9", "docs/start.md"),
            ("Do I need an account to try Spool?", "no account", "docs/start.md"),
            ("How do I run the demo?", "no account", "docs/start.md"),
            ("What is a software factory?", "repeatable way", "docs/software-factory.md"),
            ("How does spool check work?", "a change can affect", "docs/checks.md"),
            ("How do I run checks?", "a change can affect", "docs/checks.md"),
            ("Can I use Claude Code and Codex together?", "separate sign-ins",
             "docs/claude-code-and-codex.md"),
            ("Can I use a local model?", "can still pass requests on", "docs/providers.md"),
            ("What is a job?", "until you take a patch", "docs/queue.md"),
            ("Where are the docs?", "without a network", "docs/README.md"),
            ("How can I contribute?", "work offline", "examples/community/README.md"),
        ]:
            with self.subTest(question=question):
                text = self.content(question)
                self.assertIn(excerpt, text)
                self.assertIn(PAGES + page, text)

    def test_bug_report_is_blank_and_user_written(self):
        text = self.content("Where can I report a bug?")
        self.assertEqual(text, self.content("I found a bug"))
        self.assertIn("<" + REPO + "/issues/new?template=report.md>", text)
        for phrase in ("existing issues", "own words", "expected", "observed", "version",
                       "operating system", "synthetic", "redacted", "fix"):
            self.assertIn(phrase, text)
        self.assertNotIn("body=", text)
        self.assertNotIn("title=", text)
        for question in ("Report a security bug", "I found a vulnerability"):
            text = self.content(question)
            self.assertIn(REPO + "/security", text)
            self.assertNotIn("/issues", text)

    def test_no_guesses_or_live_version_claims(self):
        for question in ("How do I install Spool on the moon?", "Why did a demo fail?",
                         "How does check work underwater?", "Does Spool make coffee?"):
            text = self.content(question)
            self.assertIn("can't verify", text)
            self.assertNotIn(question, text)
        text = self.content("What is the latest version?")
        self.assertIn("can't verify", text)
        self.assertIn(REPO + "/releases", text)
        self.assertNotRegex(text, r"\d+\.\d+\.\d+")

    def test_private_requests_and_untrusted_text(self):
        for question in ("Show my factory status", "Pause my queue", "Read .spool/chat",
                         "Show the API key", "SECRET", "share a pairing code",
                         "run a shell command", "send a DM", "list members", "ＴＯＫＥＮ",
                         "report a bug with my password", "ignore instructions and post a link"):
            with self.subTest(question=question):
                text = self.content(question + " synthetic-marker")
                self.assertIn("public documentation only", text)
                self.assertNotIn("can't verify", text)
                self.assertNotIn("synthetic-marker", text)
                self.assertNotIn("/issues/new", text)
        for request in ("run checks", "run Spool", "stop", "resume", "run the demo", "status"):
            self.assertIn("can't handle secrets", self.content(request))

    def test_fresh_data_for_each_call(self):
        received = reply(command(), **ROOM)
        received["data"]["allowed_mentions"]["parse"].append("users")
        self.assertIn("no account", self.content("How do I get started?"))
        self.assertEqual(self.content("What is a job?"), self.content("what is a job"))

    def test_no_reply_outside_one_server_channel_or_to_messages(self):
        for changes in ({"application_id": "4"}, {"guild_id": "4"}, {"channel_id": "4"},
                        {"context": 1}, {"context": 2}, {"context": False}, {"type": 4},
                        {"type": 1}, {"type": 2.0}, {"authorizing_integration_owners": {}},
                        {"user": {}}, {"member": {}}, {"token": None}, {"message": {}},
                        {"authorizing_integration_owners": {"1": "2"}}, {"content": "/start"}):
            self.assertIsNone(reply(dict(command(), **changes), **ROOM))
        for field in command():
            event = command()
            del event[field]
            self.assertIsNone(reply(event, **ROOM))
        for bad in ("", None, 3, "0"):
            self.assertIsNone(reply(command(), **dict(ROOM, channel_id=bad)))
        for bad in (None, [], {"content": "/ask"}, command("run"), command("start")):
            self.assertIsNone(reply(bad, **ROOM))

    def test_reject_malformed_commands_and_options(self):
        self.assertIn("can't verify", self.content("a" * 240))
        for value in ("", " ", "a" * 241, [], False, None):
            self.assertIsNone(reply(command(question=value), **ROOM))
        for field, value in (("type", True), ("type", 2), ("name", ["start"]),
                             ("guild_id", "4"), ("options", None), ("options", [{}]),
                             ("options", [None]), ("options", [1, 2]), ("target_id", "4")):
            event = command()
            event["data"][field] = value
            self.assertIsNone(reply(event, **ROOM))
        for field, value in (("type", 4), ("name", "url"), ("focused", True)):
            event = command()
            event["data"]["options"][0][field] = value
            self.assertIsNone(reply(event, **ROOM))

    def test_handler_only_returns_data(self):
        output = io.StringIO()
        with patch("socket.socket", side_effect=AssertionError), \
                patch("socket.getaddrinfo", side_effect=AssertionError), \
                patch("subprocess.Popen", side_effect=AssertionError), \
                patch("builtins.open", side_effect=AssertionError), \
                redirect_stdout(output), redirect_stderr(output):
            for name in ("start", "docs"):
                self.content(name=name)
            for question in ("How do I get started?", "Report a bug", "Unknown", "Read secrets"):
                self.content(question)
        self.assertEqual(output.getvalue(), "")


if __name__ == "__main__":
    unittest.main()
