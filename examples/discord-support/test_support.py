"""Only synthetic commands and signed fixtures. No Discord account or network."""
import io
import json
import shutil
import subprocess
import unittest
from contextlib import redirect_stderr, redirect_stdout
from unittest.mock import patch

from interaction import interaction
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


# Sign only synthetic bytes with a disposable key pair. No private material
# leaves the signing process. The clock and expected responses are fixed.
_SIGN = """
const {generateKeyPairSync, sign} = require('node:crypto')
const {privateKey, publicKey} = generateKeyPairSync('ed25519')
const x = publicKey.export({format: 'jwk'}).x
console.log(Buffer.from(x, 'base64url').toString('hex'))
console.log(sign(null, require('node:fs').readFileSync(0), privateKey).toString('hex'))
"""
NOW = 1800000000
PING = dict(id="4", version=1, application_id="1", type=1)


def signed(event, stamp=NOW):
    body = event if isinstance(event, bytes) else json.dumps(event, ensure_ascii=False).encode()
    result = subprocess.run([shutil.which("node"), "-e", _SIGN], input=str(stamp).encode() + body,
                            capture_output=True, check=True, env={}, timeout=3)
    key, signature = result.stdout.decode().splitlines()
    headers = [("Content-Type", "application/json; charset=UTF-8"),
               ("x-signature-timestamp", str(stamp)), ("X-Signature-Ed25519", signature)]
    return dict(method="POST", headers=headers, body=body, public_key=key, **ROOM)


def delivery(name="ask", question="What is a job?"):
    event = command(name, question)
    event.update(id="4", version=1, member={"user": {"id": "6"}}, token="discard-me",
                 guild={"id": "2"}, channel={"id": "3", "type": 0})
    event["data"]["id"] = "5"
    return event


class InteractionTests(unittest.TestCase):
    def setUp(self):
        clock = patch("interaction.time", return_value=NOW)
        clock.start()
        self.addCleanup(clock.stop)

    def test_disabled_even_for_pings(self):
        request = signed(PING)
        with patch("subprocess.run", side_effect=AssertionError):
            for key in (*ROOM, "public_key"):
                for bad in (None, "", 1, "0", "01", " ", "18446744073709551616"):
                    self.assertEqual(interaction(**dict(request, **{key: bad})), (503, None))
                self.assertEqual(interaction(**{k: v for k, v in request.items() if k != key}), (503, None))
            self.assertEqual(interaction("POST", request["headers"], request["body"]), (503, None))

    def test_exact_signature_before_parsing(self):
        request = signed(delivery(question="Café?"))
        media, stamp, sig = request["headers"]
        changed = ("0" if sig[1][0] != "0" else "1") + sig[1][1:]
        other_key = signed(PING)["public_key"]
        with patch("interaction.json.loads", side_effect=AssertionError):
            for headers in ([], [media, stamp], [media, sig], [media, stamp, (sig[0], "z" * 128)],
                            [media, stamp, sig, (sig[0].encode(), sig[1])], [media, stamp, sig, media],
                            [media, stamp, (sig[0], changed)], [media, (stamp[0], str(NOW + 1)), sig],
                            [media, stamp, sig, (sig[0].lower(), sig[1])], [media, stamp, stamp, sig]):
                self.assertEqual(interaction(**dict(request, headers=headers)), (401, None))
            self.assertEqual(interaction(**dict(request, public_key=other_key)), (401, None))
            self.assertEqual(interaction(**dict(request, body=request["body"] + b" ")), (401, None))
            for at in (NOW - 61, NOW + 61):
                self.assertEqual(interaction(**signed(PING, at)), (401, None))

    def test_envelope_and_unavailable_verifier(self):
        request = signed(PING)
        for changes, status in ((dict(method="GET"), 405), (dict(body="{}"), 400),
                                (dict(body=b"x" * 65537), 413), (dict(headers=None), 401),
                                (dict(headers=request["headers"][1:]), 415)):
            self.assertEqual(interaction(**dict(request, **changes)), (status, None))
        with patch("shutil.which", return_value=None):
            self.assertEqual(interaction(**request), (503, None))
        with patch("subprocess.run", side_effect=subprocess.TimeoutExpired("node", 1)):
            self.assertEqual(interaction(**request), (503, None))

    def test_only_verified_ping(self):
        with patch("interaction.reply", side_effect=AssertionError):
            self.assertEqual(interaction(**signed(PING)), (200, {"type": 1}))
            full = dict(PING, entitlements=[], authorizing_integration_owners={}, token="discard-me")
            padded = json.dumps(full).encode().ljust(65536)
            self.assertEqual(interaction(**signed(padded, NOW - 60)), (200, {"type": 1}))
            self.assertEqual(interaction(**signed(dict(PING, application_id="9"))), (403, None))
            self.assertEqual(interaction(**signed(dict(PING, data={}))), (400, None))
            self.assertEqual(interaction(**signed(dict(PING, guild_id="2"))), (400, None))
            request = signed(PING)
            self.assertEqual(interaction(**dict(request, body=b'{"type":1}')), (401, None))

    def test_signed_but_ambiguous_or_malformed(self):
        raw = json.dumps(delivery("docs", None)).encode()
        for event in (b"{", b"\xff", b"[]", b'{"id":NaN}', b"[" * 2000 + b"]" * 2000,
                      raw.replace(b'"docs"', b'"run","name":"docs"'),
                      dict(PING, type=True), dict(PING, version=1.0), dict(PING, id=None),
                      dict(delivery(), type=3), dict(delivery(), message={}), dict(delivery(), content="/run"),
                      dict(delivery(), data={})):
            self.assertEqual(interaction(**signed(event)), (400, None))

    def test_no_response_outside_one_guild_command_channel(self):
        for change in (dict(application_id="7"), dict(channel_id="7"), dict(guild_id="7"),
                       dict(context=1), dict(context=False), dict(authorizing_integration_owners={"1": "2"}),
                       dict(channel={"type": 11, "id": "3"}), dict(guild={"id": "7"}),
                       dict(channel={"id": "7", "type": 0})):
            self.assertEqual(interaction(**signed(dict(delivery(), **change))), (403, None))
        for key in ("guild_id", "channel_id", "context", "authorizing_integration_owners"):
            event = delivery()
            del event[key]
            self.assertEqual(interaction(**signed(event)), (403, None))
        for name in ("run", "unknown", "ask"):
            self.assertEqual(interaction(**signed(delivery(name, None))), (403, None))

    def test_one_inline_reply_with_only_reviewed_data(self):
        for name, question in (("start", None), ("docs", None), ("ask", "What is a job?"),
                               ("ask", "How do I report a bug?"), ("ask", "Latest release"),
                               ("ask", "Pause my queue"), ("ask", "Café? @everyone")):
            request = signed(delivery(name, question))
            expected = command(name, question)
            with patch("interaction.reply", wraps=reply) as handler, \
                    patch("socket.socket", side_effect=AssertionError), \
                    redirect_stdout(io.StringIO()) as out, redirect_stderr(io.StringIO()) as err:
                self.assertEqual(interaction(**request), (200, reply(expected, **ROOM)))
            handler.assert_called_once_with(expected, **ROOM)
            self.assertEqual(out.getvalue() + err.getvalue(), "")


if __name__ == "__main__":
    unittest.main()
