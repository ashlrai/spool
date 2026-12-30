import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("outside_devin.py")


def store(home, rows, hidden=()):
    folder = Path(home) / ".local/share/devin/cli"
    folder.mkdir(parents=True)
    db = sqlite3.connect(folder / "sessions.db")
    db.execute(
        "CREATE TABLE sessions (id TEXT, working_directory TEXT, created_at INTEGER, last_activity_at INTEGER, title TEXT, hidden INTEGER)"
    )
    db.execute("CREATE TABLE message_nodes (session_id TEXT, chat_message TEXT)")
    for ident, cwd, since, seen, title in rows:
        db.execute(
            "INSERT INTO sessions VALUES (?,?,?,?,?,?)",
            (ident, cwd, since, seen, title, 1 if ident in hidden else 0),
        )
        db.execute(
            "INSERT INTO message_nodes VALUES (?,?)",
            (ident, "PRIVATE words of a person"),
        )
    db.commit()
    db.close()


class OutsideDevin(unittest.TestCase):
    def run_script(self, home):
        env = {k: v for k, v in os.environ.items() if k in ("PATH", "SYSTEMROOT", "SystemRoot")}
        out = subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT), str(home)],
            check=True,
            capture_output=True,
            text=True,
            env=env,
        )
        self.assertNotIn("PRIVATE", out.stdout)
        return json.loads(out.stdout)

    def test_a_persons_session_is_listed_without_a_word_of_the_chat(self):
        with tempfile.TemporaryDirectory() as home:
            store(
                home,
                [
                    ("fix-shop", str(Path(home) / "shop"), 100, 200, "Fix the shop"),
                    ("hidden-one", str(Path(home) / "shop"), 100, 200, "Hidden"),
                ],
                hidden=("hidden-one",),
            )
            rows = self.run_script(home)
            self.assertEqual(
                rows,
                [
                    {
                        "id": "fix-shop",
                        "cwd": str(Path(home) / "shop"),
                        "since": 100,
                        "seen": 200,
                        "title": "Fix the shop",
                    }
                ],
            )

    def test_a_missing_store_is_an_empty_list(self):
        with tempfile.TemporaryDirectory() as home:
            self.assertEqual(self.run_script(home), [])


if __name__ == "__main__":
    unittest.main()
