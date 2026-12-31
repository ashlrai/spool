"""Made-up mail. No network, no real mailbox and nothing outside a temporary folder."""

import contextlib
from email.message import EmailMessage
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

import mail_requests as mails


ENGINE = os.environ.get("SPOOL_BIN")
ME, SERVER = "me@example.com", "mx.example.com"
GOOD = f"{SERVER}; dkim=pass header.i=@example.com header.s=one; spf=pass; dmarc=pass (p=NONE) header.from=example.com"
WANT = "Say in the guide that the cup is hot.\nKeep the rest."


def letter(*, sender=ME, subject="docs", results=(GOOD,), key="<one@example.com>", text=WANT, html=None):
    m = EmailMessage()
    for result in results:
        m["Authentication-Results"] = result
    m["From"], m["To"], m["Subject"] = sender, "box@example.com", subject
    if key:
        m["Message-ID"] = key
    if text is not None:
        m.set_content(text)
        if html:
            m.add_alternative(html, subtype="html")
    else:
        m.set_content(html, subtype="html")
    return m


class Requests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.drafts = self.root / "drafts"
        self.missions = self.root / "missions"
        for folder in (self.drafts, self.missions):
            folder.mkdir()
        self.mission = {
            "version": 1, "family": "docs", "root": "../site", "goal": "Change the guide as asked.",
            "files": ["guide.md"], "writable": ["guide.md"], "verify": ["python3", "-c", "pass"], "budget": 1}
        self.write("missions/docs.json", self.mission)
        self.setup = {
            "version": 1, "senders": [ME], "server": SERVER, "templates": {"docs": "missions/docs.json"},
            "imap": {"host": "imap.example.com", "user": ME, "folder": "To Spool", "password_env": "MAIL_SECRET"}}
        # Whatever happens, nothing here reaches a network.
        no = mock.patch("socket.socket", side_effect=AssertionError("network"))
        no.start()
        self.addCleanup(no.stop)

    def write(self, name, value):
        (self.root / name).write_text(json.dumps(value), encoding="utf-8")

    def run_adapter(self, *letters, fetch=False, setup=None, code=0):
        self.write("mail.json", setup or self.setup)
        names = []
        for n, one in enumerate(letters):
            names.append(self.root / f"{n}.eml")
            names[-1].write_bytes(one if isinstance(one, bytes) else one.as_bytes())
        out, err = io.StringIO(), io.StringIO()
        argv = ["mail_requests.py", str(self.root / "mail.json"), "--drafts", str(self.drafts), *map(str, names)]
        with mock.patch.object(sys, "argv", argv + ["--fetch"] * fetch), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            self.assertEqual(mails.main(), code, err.getvalue())
        return json.loads(out.getvalue()) if out.getvalue() else err.getvalue()

    def files(self):
        """Every file there is, but for the mail and the settings that a test writes."""
        every = (path for path in self.root.rglob("*") if path.is_file() and path.suffix != ".eml")
        return sorted(path.relative_to(self.root).as_posix() for path in every
                      if path.name not in ("mail.json", "docs.json"))

    def left(self, one, why, **more):
        told = self.run_adapter(one, **more)
        self.assertEqual((told["drafts"], [row["why"] for row in told["left"]]), ([], [why]))
        self.assertEqual(self.files(), [])

    def test_one_draft_for_a_sender_of_the_list_and_none_for_the_same_mail_again(self):
        first = letter()
        told = self.run_adapter(first, first)
        [draft] = told["drafts"]
        self.assertEqual((draft["mail"], draft["template"]), ("0.eml", "docs"))
        self.assertEqual(told["left"], [dict(mail="1.eml", why="Its draft is there already.", id=draft["id"])])
        self.assertEqual(self.files(), [f"drafts/{draft['id']}.json"])
        path = Path(draft["file"])
        written = path.read_bytes()
        mission = json.loads(written)
        goal = mission.pop("goal")
        self.assertTrue(goal.startswith("Change the guide as asked.\n\nThis came by mail from me@example.com."), goal)
        # One quoted string, so nothing in it can pass for words around it.
        self.assertTrue(goal.endswith("work is checked: " + json.dumps(WANT)), goal)
        want = {key: value for key, value in self.mission.items() if key != "goal"}
        self.assertEqual(mission, dict(want, root=str(self.root / "site")))
        if os.name != "nt":
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        # The next run gives the same ID, whatever else the mail says by then.
        again = self.run_adapter(letter(text="Something else."))
        self.assertEqual((again["drafts"], again["left"][0]["id"]), ([], draft["id"]))
        self.assertEqual(path.read_bytes(), written)
        other = self.run_adapter(letter(key="<two@example.com>"))["drafts"][0]["id"]
        self.assertNotEqual(other, draft["id"])

    def test_only_a_whole_address_of_the_list_is_a_sender(self):
        for sender in ("me@examp1e.com", "me@example.com.evil.test", "not-me@example.com", "me@mail.example.com",
                       "me+docs@example.com", '"me@example.com" <me@evil.test>', "me@example.com, you@evil.test",
                       "me@evil.test <me@example.com>"):
            # The server has found that each of them is who it says.
            domain = sender.rpartition("@")[2].strip(">")
            proven = f"{SERVER}; dmarc=pass header.from={domain}"
            with self.subTest(sender=sender):
                raw = letter(results=[proven]).as_bytes().replace(b"From: " + ME.encode(), b"From: " + sender.encode())
                self.left(raw, "Its sender is not in your list.")
        twice = letter().as_bytes().replace(b"Subject:", b"From: me@evil.test\nSubject:")
        self.left(twice, "Its sender is not in your list.")
        for n, sender in enumerate(("Me@Example.com", "Doe, Jo <me@example.com>", '"me@example.com" <me@example.com>')):
            raw = letter(key=f"<{n}@example.com>").as_bytes()
            raw = raw.replace(b"From: " + ME.encode(), b"From: " + sender.encode())
            self.assertEqual(len(self.run_adapter(raw)["drafts"]), 1, sender)

    def test_only_the_word_of_your_own_mail_server_counts(self):
        evil = "dkim=pass header.d=evil.test"
        for results in (
            [], [SERVER], [f"{SERVER}; none"],
            [f"{SERVER}; dmarc=fail header.from=example.com"],
            [f"{SERVER}; dkim=pass header.d=example.com; dmarc=fail header.from=example.com"],
            [f"{SERVER}; dmarc=pass"],
            [f"{SERVER}; dmarc=pass header.from=evil.test"],
            [f"{SERVER}; spf=pass smtp.mailfrom=example.com"],
            [f"{SERVER}; {evil}"],
            [f"{SERVER}; dkim=pass header.d=evil.test header.i=@example.com"],
            [f"{SERVER}; dkim=fail header.d=example.com"],
            # Another server, and one that poses as yours.
            [GOOD.replace(SERVER, "mx.evil.test")], [GOOD.replace(SERVER, f"{SERVER}.evil.test")],
            [GOOD.replace(SERVER, "=?utf-8?q?mx=2Eexample=2Ecom?=")],
            [f"{SERVER}; {evil}", GOOD], [GOOD, GOOD],
            # What the sender called itself is no verdict.
            [f'{SERVER}; {evil}; spf=none smtp.mailfrom="a; dmarc=pass header.from=example.com"@evil.test'],
            [f'{SERVER}; {evil} (of "x) ; dmarc=pass header.from=example.com ("@evil.test)'],
            [f"{SERVER}; {evil} (dmarc=pass header.from=example.com)"],
            [f"{SERVER}; {evil} (a ; dmarc=pass header.from=example.com"],
            [f"{SERVER}; dmarc=none; dmarc=pass header.from=example.com"],
        ):
            with self.subTest(results=results):
                lines = "".join(f"Authentication-Results: {one}\n" for one in results)
                self.left(lines.encode() + letter(results=()).as_bytes(),
                          "Your mail server does not say that it comes from this sender.")
        for n, result in enumerate((
            GOOD, GOOD.upper().replace("=PASS", "=pass"),
            f"{SERVER} 1; dkim=pass (2048-bit key; unprotected) header.d=example.com header.b=\"a/b=\"",
            f"{SERVER}; {evil}; dkim=pass header.i=@example.com; dmarc=none",
            f"{SERVER};\n\tdmarc = pass (a (b) c)\n\theader.from = example.com",
        )):
            raw = f"Authentication-Results: {result}\n".encode() + letter(results=(), key=f"<{n}@a.b>").as_bytes()
            self.assertEqual(len(self.run_adapter(raw)["drafts"]), 1, result)
        # A foreign one beside yours changes nothing.
        both = letter(results=[GOOD, "mx.evil.test; dmarc=fail"], key="<both@a.b>")
        self.assertEqual(len(self.run_adapter(both)["drafts"]), 1)

    def test_a_mail_with_more_than_a_plain_text_gives_no_draft(self):
        attached = letter()
        attached.add_attachment(b"PRIVATE", maintype="application", subtype="pdf", filename="../../outside.pdf")
        self.left(attached, "It has an attachment.")
        named = letter()
        named.add_attachment("PRIVATE", filename="note.txt")
        self.left(named, "It has an attachment.")
        self.left(letter(text=None, html="<p>Hello</p>"), "It has only HTML, no plain text.")
        inner = letter()
        inner.add_attachment(letter(subject="other"))
        self.left(inner, "It was forwarded.")
        for one in (letter(subject="Fwd: docs"), letter(subject="FW: docs"),
                    letter(text="See below.\n\n---------- Forwarded message ---------\nFrom: you"),
                    letter(text="Begin forwarded message:\n\n> From: you")):
            self.left(one, "It was forwarded.")
        resent = letter()
        resent["Resent-From"] = "you@example.com"
        self.left(resent, "It was forwarded.")
        self.left(letter(text=" \n"), "It has no text.")
        self.left(letter(text="ä" * 4097), "Its text is longer than 8 KB.")
        self.left(letter(subject="docs now"), "Its subject names no template.")
        self.left(letter(key=None), "It has no Message-ID.")
        self.left(letter().as_bytes() + b"x" * mails.MAIL, "It is larger than 1 MB.")
        odd = letter().as_bytes().replace(b'charset="utf-8"', b'charset="nobody-knows"')
        self.left(odd, "It is damaged.")
        self.assertFalse((self.root.parent / "outside.pdf").exists())
        # HTML beside the plain text says the same, and only the text is taken.
        told = self.run_adapter(letter(html="<p>PRIVATE</p>"))
        self.assertNotIn("PRIVATE", Path(told["drafts"][0]["file"]).read_text(encoding="utf-8"))

    def test_settings_that_say_too_little_or_too_much_are_refused(self):
        def but(**more):
            return dict(self.setup, **more)
        for setup, says in (
            (but(password="PRIVATE"), "password"), (but(version=2), "version"), (but(senders=[]), "senders"),
            (but(senders=["@example.com"]), "whole addresses"), (but(senders=["*@example.com"]), None),
            (but(server="mx example"), "server"), (but(templates={}), "templates"),
            (but(templates={"Docs": "missions/docs.json"}), "small letters"),
            (but(templates={"docs": "missions/none.json"}), "cannot be read"),
            (but(imap=dict(self.setup["imap"], password="PRIVATE")), "password"),
            (but(imap=dict(self.setup["imap"], folder='a" b')), "folder"),
            (but(imap=dict(self.setup["imap"], password_env="A B")), "password_env"),
        ):
            with self.subTest(setup=setup):
                if says is None:
                    # A star is a letter like any other in an address, and not all of a domain.
                    self.left(letter(), "Its sender is not in your list.", setup=setup)
                    continue
                said = self.run_adapter(letter(), setup=setup, code=2)
                self.assertIn(says, said)
                self.assertNotIn("PRIVATE", said)
        self.assertEqual(self.files(), [])

    def mailbox(self, letters, *, login=None, broken=False):
        """A stand-in for a mail server. It knows only what reads, and writes down what it was asked."""
        asked = []

        class Box:
            def __init__(self, host, port, ssl_context, timeout):
                asked.append(("connect", host, port))

            def login(self, user, secret):
                asked.append(("login", user, secret == "PRIVATE"))
                if login:
                    raise login

            def select(self, folder, readonly=False):
                asked.append(("select", folder, readonly))
                return "OK", [b"2"]

            def uid(self, command, *args):
                asked.append((command, *args))
                if command == "SEARCH":
                    return "OK", [" ".join(map(str, letters)).encode()]
                if broken and args[0] != "3":
                    raise OSError("PRIVATE")
                return "OK", [(b"1 (UID)", letters[int(args[0])].as_bytes()), b")"]

            def logout(self):
                asked.append(("logout",))

        return asked, mock.patch.object(mails.imaplib, "IMAP4_SSL", Box)

    def test_unread_mail_is_read_and_nothing_is_changed_there(self):
        asked, box = self.mailbox({3: letter(), 7: letter(sender="me@examp1e.com", key="<b@a.b>"), 9: letter()})
        with box, mock.patch.dict(os.environ, MAIL_SECRET="PRIVATE"):
            told = self.run_adapter(fetch=True)
        [draft] = told["drafts"]
        self.assertEqual(draft["mail"], "unread 3")
        self.assertEqual([row["mail"] for row in told["left"]], ["unread 7", "unread 9"])
        self.assertEqual(self.files(), [f"drafts/{draft['id']}.json"])
        peek = f"(BODY.PEEK[]<0.{mails.MAIL + 1}>)"
        self.assertEqual(asked, [
            ("connect", "imap.example.com", 993), ("login", ME, True), ("select", '"To Spool"', True),
            ("SEARCH", None, "UNSEEN", "FROM", f'"{ME}"'),
            *(("FETCH", uid, peek) for uid in ("3", "7", "9")), ("logout",)])
        self.assertFalse(hasattr(mails, "smtplib"))

    def test_a_mailbox_that_fails_says_so_and_keeps_what_was_written(self):
        secret = mock.patch.dict(os.environ, MAIL_SECRET="PRIVATE")
        with mock.patch.dict(os.environ):
            os.environ.pop("MAIL_SECRET", None)
            self.assertEqual(self.run_adapter(fetch=True, code=2)["stopped"], "the variable MAIL_SECRET is empty")
        _, box = self.mailbox({}, login=mails.imaplib.IMAP4.error("PRIVATE"))
        with box, secret:
            told = self.run_adapter(fetch=True, code=2)
        self.assertEqual(told["stopped"], "the mail server refused the sign-in")
        asked, box = self.mailbox({3: letter(), 7: letter(key="<b@a.b>")}, broken=True)
        with box, secret:
            told = self.run_adapter(fetch=True, code=2)
        self.assertEqual((len(told["drafts"]), told["stopped"]), (1, "the mail server did not answer"))
        self.assertEqual(asked[-1], ("logout",))
        self.assertEqual(self.files(), [f"drafts/{told['drafts'][0]['id']}.json"])
        setup = {key: value for key, value in self.setup.items() if key != "imap"}
        self.assertIn("needs `imap`", self.run_adapter(fetch=True, setup=setup, code=2)["stopped"])

    def test_it_runs_alone_and_without_the_network(self):
        self.write("mail.json", self.setup)
        (self.root / "one.eml").write_bytes(letter().as_bytes())
        env = {"SYSTEMROOT": os.environ["SYSTEMROOT"]} if os.name == "nt" else {}
        done = subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(Path(mails.__file__).resolve()), "mail.json",
             "--drafts", "drafts", "one.eml"], cwd=self.root, env=env, capture_output=True, timeout=20)
        self.assertEqual((done.returncode, done.stderr), (0, b""))
        self.assertEqual(len(json.loads(done.stdout)["drafts"]), 1)

    @unittest.skipUnless(ENGINE, "set SPOOL_BIN to add a draft to a real queue")
    def test_the_queue_takes_a_draft_and_has_no_job_before(self):
        (self.root / "site").mkdir()
        (self.root / "site/guide.md").write_text("Hello\n", encoding="utf-8")
        self.write("pool.json", {
            "version": 1, "default": "one", "groups": {"plan": {"billing": "local", "slots": 1, "limit": 1}},
            "resources": {"one": {"command": ["true"], "group": "plan", "units": 1, "context_bytes": 8192}},
            "actions": {"one": {"writer": "one"}}})
        [draft] = self.run_adapter(letter())["drafts"]

        def spool(*args):
            done = subprocess.run([str(Path(ENGINE).resolve(strict=True)), *args], cwd=self.root,
                                  env=dict(os.environ, HOME=str(self.root)), capture_output=True, timeout=60)
            self.assertEqual(done.returncode, 0, done.stderr)
            return done.stdout
        self.assertNotIn(draft["id"].encode(), spool("queue", "status", "--json", "--all"))
        spool("queue", "add", draft["file"], "--id", draft["id"])
        self.assertIn(draft["id"].encode(), spool("queue", "status", "--json", "--all"))


if __name__ == "__main__":
    unittest.main()
