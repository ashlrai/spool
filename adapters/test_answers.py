"""Answers in Messages, from made-up databases. No test opens the real one."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest

import answers

HERE = Path(__file__).parent
AT = 1_800_000_000
TABLES = """
CREATE TABLE chat (ROWID INTEGER PRIMARY KEY, chat_identifier TEXT, style INTEGER);
CREATE TABLE message (ROWID INTEGER PRIMARY KEY, guid TEXT, text TEXT, attributedBody BLOB,
    date INTEGER, is_from_me INTEGER, item_type INTEGER, associated_message_type INTEGER);
CREATE TABLE chat_message_join (chat_id INTEGER, message_id INTEGER);
"""


def archived(text):
    """As macOS keeps the text of a message with its looks."""
    raw = text.encode()
    size = bytes([len(raw)]) if len(raw) < 0x80 else b"\x81" + len(raw).to_bytes(2, "little")
    return (b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01@\x84\x84\x84\x19NSMutableAttributedString\x00"
            b"\x84\x84\x12NSAttributedString\x00\x84\x84\x08NSObject\x00\x85\x92\x84\x84\x84\x0fNSMutableString"
            b"\x01\x84\x84\x08NSString\x01\x95\x84\x01+" + size + raw
            + b"\x86\x84\x02iI\x01\x0c\x92\x84\x84\x84\x0cNSDictionary\x00\x95\x84\x01i\x01\x92\x84\x96\x96+\x04fake")


class Answers(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name).resolve()
        self.path = self.home / "Library/Messages/chat.db"
        self.path.parent.mkdir(parents=True)

    def fill(self):
        db = sqlite3.connect(self.path)
        db.execute("PRAGMA journal_mode = WAL")
        db.executescript(TABLES)
        db.executemany("INSERT INTO chat VALUES (?, ?, ?)", [
            (1, "+15550100000", 45), (2, "+15550100001", 45), (3, "chat77", 43), (4, "Dot@Example.com", 45),
            (5, "+15550100000", 43)])
        self.count = 0
        self.db = db
        self.addCleanup(db.close)
        return db

    def say(self, chat, text=None, *, blob=None, at=AT, mine=0, kind=0, tap=0, nano=True):
        self.count += 1
        date = at - answers.EPOCH
        self.db.execute(
            "INSERT INTO message (ROWID, guid, text, attributedBody, date, is_from_me, item_type, associated_message_type) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            (self.count, f"id-{self.count}", text, blob, date * 10**9 if nano else date, mine, kind, tap),
        )
        self.db.execute("INSERT INTO chat_message_join VALUES (?, ?)", (chat, self.count))
        self.db.commit()

    def read(self, *talks):
        talks = [{"address": address, "since": since} for address, since in talks]
        out = subprocess.run([sys.executable, "-I", "-S", "-B", HERE / "answers.py"], check=True,
                             input=json.dumps({"talks": talks}).encode(), capture_output=True,
                             env=dict(os.environ, HOME=str(self.home)))
        self.assertEqual(out.stderr, b"")
        return json.loads(out.stdout)

    def texts(self, *talks):
        return [(line["talk"], line["text"]) for line in self.read(*talks)["lines"]]

    def test_only_what_the_agent_wrote_since_then_in_its_own_talk_is_read(self):
        self.fill()
        self.say(1, "Long before", at=AT - 60)
        self.say(1, "Take this", mine=1)
        self.say(1, "On it", at=AT + 5)
        self.say(1, "Loved “Take this”", tap=2000)
        self.say(1, None, kind=1)
        self.say(2, "A private word")
        self.say(3, "Private too")
        self.say(5, "Said in a group")
        self.say(4, "From a mail address", nano=False)
        got = self.read(("+15550100000", AT), ("dot@example.com", AT))
        self.assertEqual(got["state"], "open")
        self.assertEqual(got["lines"], [
            {"talk": 0, "guid": "id-3", "at": AT + 5, "text": "On it"},
            {"talk": 1, "guid": "id-9", "at": AT, "text": "From a mail address"}])
        self.assertNotIn("+1555", json.dumps(got))
        self.assertEqual(self.texts(("+15550100009", 0)), [])
        self.assertEqual(self.texts(("%", 0)), [])

    def test_a_tapback_is_no_answer_but_an_emoji_sent_as_a_message_is(self):
        self.fill()
        self.say(1, "Take this", mine=1)
        # Love to emoji are 2000 to 2006, and taking one back is 3000 more.
        for tap in (*range(2000, 2007), *range(3000, 3007)):
            self.say(1, "Reacted 👍 to “Take this”", tap=tap)
        self.assertEqual(self.texts(("+15550100000", AT)), [])
        self.say(1, "👍", at=AT + 1)
        self.say(1, "RESULT: the pull request is open", at=AT + 2)
        self.assertEqual([text for _, text in self.texts(("+15550100000", AT))],
                         ["👍", "RESULT: the pull request is open"])

    def test_the_text_of_newer_systems_is_read_too(self):
        self.fill()
        long = "Größer als hundert Zeichen 🎉. " * 12
        for text in ("Done.", long, "a" * 127, "b" * 128):
            self.say(1, blob=archived(text))
        self.say(1, "\ufffc", blob=archived("\ufffc"))
        for broken in (b"", b"NSString", archived("cut off")[:-90], b"\x00" * 40):
            self.say(1, blob=broken)
        got = [text for _, text in self.texts(("+15550100000", AT))]
        self.assertEqual(got, ["Done.", long.strip(), "a" * 127, "b" * 128])

    def test_the_oldest_comes_first_and_the_newest_hundred_count(self):
        self.fill()
        for n in range(130):
            self.say(1, f"{n}", at=AT + n)
        got = [text for _, text in self.texts(("+15550100000", AT))]
        self.assertEqual(got, [str(n) for n in range(30, 130)])

    def test_the_newest_hundred_count_whatever_unit_their_time_is_in(self):
        self.fill()
        for n in range(100):
            self.say(1, f"{n}", at=AT + n)
        self.say(1, "100", at=AT + 100, nano=False)
        got = [text for _, text in self.texts(("+15550100000", AT))]
        self.assertEqual(got, [str(n) for n in range(1, 101)])

    def test_parts_of_a_second_count_and_then_the_order_of_arrival(self):
        self.fill()
        self.say(1, "Half a second later")
        self.db.execute("UPDATE message SET date = date + 500000000 WHERE ROWID = 1")
        self.db.commit()
        self.say(1, "In seconds", nano=False)
        self.say(1, "A second before", at=AT - 1)
        self.say(1, "In nanoseconds")
        got = [text for _, text in self.texts(("+15550100000", AT - 1))]
        self.assertEqual(got, ["A second before", "In seconds", "In nanoseconds", "Half a second later"])

    def test_nothing_beside_the_database_changes(self):
        def files():
            return {f.name: f.read_bytes() for f in self.path.parent.iterdir()}
        self.fill()
        self.say(1, "Still in the log")
        self.assertGreater(Path(f"{self.path}-wal").stat().st_size, 0)
        # The index of the log also holds who reads it now.
        before = {name: data for name, data in files().items() if not name.endswith("-shm")}
        self.assertEqual(self.texts(("+15550100000", AT)), [(0, "Still in the log")])
        self.assertEqual({name: data for name, data in files().items() if not name.endswith("-shm")}, before)
        self.db.close()
        before = files()
        self.assertEqual(list(before), ["chat.db"])
        self.assertEqual(self.texts(("+15550100000", AT)), [(0, "Still in the log")])
        self.assertEqual(files(), before)
        db = answers.connect(self.path)
        self.addCleanup(db.close)
        with self.assertRaises(sqlite3.OperationalError):
            db.execute("DELETE FROM message")

    def test_a_talk_is_found_by_its_handle_or_any_service_guid(self):
        db = self.fill()
        db.executescript("""
ALTER TABLE chat ADD COLUMN guid TEXT;
CREATE TABLE handle (ROWID INTEGER PRIMARY KEY, id TEXT);
CREATE TABLE chat_handle_join (chat_id INTEGER, handle_id INTEGER);
""")
        db.execute("UPDATE chat SET chat_identifier = '', guid = 'any;-;+15550100000' WHERE ROWID = 1")
        db.execute("INSERT INTO handle VALUES (1, '+15550100000')")
        db.execute("INSERT INTO chat_handle_join VALUES (1, 1)")
        db.commit()
        self.say(1, None, blob=archived("Noted, the issue stays untouched."))
        self.say(2, "A private word")
        got = self.texts(("+15550100000", AT))
        self.assertEqual(got, [(0, "Noted, the issue stays untouched.")])
        self.assertNotIn("+1555", json.dumps(self.read(("+15550100000", AT))))

    def test_a_rich_link_preview_counts_as_the_reply(self):
        db = self.fill()
        db.execute("ALTER TABLE message ADD COLUMN payload_data BLOB")
        db.commit()
        link = "https://github.com/acme/app/pull/12"
        self.say(1, None, blob=None)
        self.db.execute(
            "UPDATE message SET payload_data = ? WHERE ROWID = ?",
            (b"pluginPayloadAttachment" + link.encode() + b"\x00preview", self.count),
        )
        self.db.commit()
        self.assertEqual(self.texts(("+15550100000", AT)), [(0, link)])

    def test_one_that_is_not_there_or_not_allowed_or_damaged_says_so(self):
        self.assertEqual(self.read(("+15550100000", 0)), {"state": "missing", "lines": []})
        self.path.write_text("no database, /private/path")
        got = self.read(("+15550100000", 0))
        self.assertEqual((got["state"], got["lines"]), ("failed", []))
        self.assertNotIn("private", json.dumps(got))
        real = answers.open if hasattr(answers, "open") else open

        def refuse(*_):
            raise PermissionError(1, "Operation not permitted")
        answers.open = refuse
        self.addCleanup(setattr, answers, "open", real)
        self.assertEqual(answers.read(self.path, []), {"state": "closed", "lines": []})


if __name__ == "__main__":
    unittest.main()
