"""A made-up diff and a stand-in for spool. Nothing leaves a temporary folder."""
from contextlib import redirect_stderr, redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import diff_notes

DIFF = """\
diff --git a/src/a.py b/src/a.py
index 1111111..2222222 100644
--- a/src/a.py
+++ b/src/a.py
@@ -1,4 +1,4 @@
 one
-two
+TWO
 three
 four
@@ -10,3 +10,4 @@
 ten
-eleven
+ELEVEN
 twelve
+thirteen
diff --git a/src/b.py b/src/b.py
index 3333333..4444444 100644
--- a/src/b.py
+++ b/src/b.py
@@ -5,2 +5,2 @@
 five
-six
+SIX
"""
SHA = hashlib.sha256(DIFF.encode()).hexdigest()
HEADER = f"Notes on the change of job-1, diff sha256:{SHA}\n\n"

# A stand-in for Spool records every call and answers `queue patch`.
FAKE = """\
#!{python}
import json, os, sys
with open(os.environ["DIFF_NOTES_RECORD"], "a") as f:
    f.write(json.dumps({{"argv": sys.argv[1:], "stdin": sys.stdin.read()}}) + "\\n")
if sys.argv[1:3] == ["queue", "patch"]:
    sys.stdout.write(open(os.environ["DIFF_NOTES_PATCH"]).read())
else:
    sys.exit(int(os.environ.get("DIFF_NOTES_RC", "0")))
"""


def note(file="src/a.py", side="old", first=2, last=2, text="note"):
    return {"file": file, "side": side, "first": first, "last": last, "text": text}


class DiffNotesTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = Path(self.tmp.name)
        self.record = root / "calls.jsonl"
        self.patch_file = root / "patch.diff"
        self.patch_file.write_text(DIFF)
        self.spool = root / "spool"
        self.spool.write_text(FAKE.format(python=sys.executable))
        self.spool.chmod(0o700)
        self.env = {"DIFF_NOTES_RECORD": str(self.record),
                    "DIFF_NOTES_PATCH": str(self.patch_file)}
        self.notes = root / "notes.json"

    def calls(self):
        if not self.record.exists():
            return []
        return [json.loads(line)
                for line in self.record.read_text().splitlines()]

    def revise_calls(self):
        return [c for c in self.calls() if c["argv"][:2] == ["queue", "revise"]]

    def write_notes(self, notes, sha=SHA):
        self.notes.write_text(json.dumps(
            {"version": 1, "sha256": sha, "notes": notes}))

    def invoke(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with patch.dict(os.environ, self.env), \
                redirect_stdout(out), redirect_stderr(err):
            code = diff_notes.main(
                ["job-1", str(self.notes), "--spool", str(self.spool), *argv])
        return code, out.getvalue(), err.getvalue()

    def test_notes_on_an_old_and_a_new_line_make_one_comment_in_diff_order(self):
        # Written out of order on purpose: the comment orders as the diff is.
        self.write_notes([
            note(side="new", first=13, last=13, text="added line note"),
            note(side="new", first=2, last=2, text="new line note"),
            note(side="old", first=2, last=2, text="old line note"),
            note(file="src/b.py", side="new", first=6, last=6, text="b note"),
        ])
        code, out, err = self.invoke()
        self.assertEqual(code, 0, err)
        expected = (HEADER
                    + "src/a.py old 2: old line note\n"
                    + "src/a.py new 2: new line note\n"
                    + "src/a.py new 13: added line note\n"
                    + "src/b.py new 6: b note\n")
        self.assertEqual(out, expected)
        # Without --submit nothing was sent: only the diff was read.
        self.assertEqual([c["argv"][:2] for c in self.calls()], [["queue", "patch"]])

    def test_the_command_below_the_comment_hands_it_in(self):
        # The page shows the command without what hands it in, and only the program knows the rest.
        self.write_notes([note()])
        words = [sys.executable, diff_notes.__file__, "job-1", str(self.notes), "--spool", str(self.spool)]
        env = {**os.environ, **self.env}
        seen = subprocess.run(words, env=env, capture_output=True, text=True, timeout=30)
        self.assertEqual(seen.returncode, 0, seen.stderr)
        self.assertEqual(self.revise_calls(), [])
        below = shlex.split(seen.stderr.splitlines()[-1])
        self.assertEqual(below, ["python3", *words[1:], "--submit", "--id", "job-1-r2"])
        sent = subprocess.run([words[0], *below[1:]], env=env, capture_output=True, text=True, timeout=30)
        self.assertEqual(sent.returncode, 0, sent.stderr)
        self.assertEqual([json.loads(c["stdin"])["text"] + "\n" for c in self.revise_calls()], [seen.stdout])
        self.assertNotIn("handed in", sent.stderr)

    def test_submit_gives_the_same_comment_to_revise_once(self):
        self.write_notes([
            note(side="old", first=2, last=2, text="old line note"),
            note(side="new", first=13, last=13, text="added line note"),
        ])
        code, out, err = self.invoke("--submit", "--id", "job-2")
        self.assertEqual(code, 0, err)
        revise = self.revise_calls()
        self.assertEqual(len(revise), 1)
        self.assertEqual(revise[0]["argv"],
                         ["queue", "revise", "job-1", "--id", "job-2"])
        text = (HEADER
                + "src/a.py old 2: old line note\n"
                + "src/a.py new 13: added line note")
        self.assertEqual(json.loads(revise[0]["stdin"]), {"text": text})
        self.assertEqual([c["argv"][:2] for c in self.calls()],
                         [["queue", "patch"], ["queue", "revise"]])

    def test_a_line_outside_every_hunk_is_refused(self):
        self.write_notes([note(side="old", first=7, last=8, text="lost")])
        code, _, err = self.invoke("--submit", "--id", "job-2")
        self.assertEqual(code, 2)
        self.assertIn("one hunk", err)
        self.assertIn("src/a.py old 7-8: lost", err)
        self.assertEqual(self.revise_calls(), [])

    def test_a_range_across_two_hunks_is_refused(self):
        self.write_notes([note(side="old", first=4, last=10, text="wide")])
        code, _, err = self.invoke("--submit", "--id", "job-2")
        self.assertEqual(code, 2)
        self.assertIn("one hunk", err)
        self.assertEqual(self.revise_calls(), [])

    def test_a_note_on_another_file_is_refused(self):
        self.write_notes([note(file="src/other.py", text="lost")])
        code, _, err = self.invoke("--submit", "--id", "job-2")
        self.assertEqual(code, 2)
        self.assertIn("src/other.py", err)
        self.assertEqual(self.revise_calls(), [])

    def test_a_changed_diff_is_refused_and_lists_the_notes(self):
        self.write_notes([
            note(side="old", first=2, last=2, text="keep this"),
            note(side="new", first=13, last=13, text="and this"),
        ], sha="0" * 64)
        code, _, err = self.invoke("--submit", "--id", "job-2")
        self.assertEqual(code, 2)
        self.assertIn("diff changed", err)
        self.assertIn("src/a.py old 2: keep this", err)
        self.assertIn("src/a.py new 13: and this", err)
        self.assertEqual(self.revise_calls(), [])

    def test_notes_that_do_not_fit_are_refused_with_the_overage(self):
        text = "x" * 3000
        self.write_notes([note(text=text)])
        code, _, err = self.invoke("--submit", "--id", "job-2")
        self.assertEqual(code, 2)
        size = len((HEADER + f"src/a.py old 2: {text}").encode())
        self.assertIn(f"the comment can have 2000 bytes; these notes need "
                      f"{size} ({size - 2000} too many)", err)
        self.assertEqual(self.revise_calls(), [])

    def test_a_multi_line_note_on_the_new_side(self):
        self.write_notes([note(side="new", first=10, last=11, text="wide note")])
        code, out, err = self.invoke()
        self.assertEqual(code, 0, err)
        self.assertEqual(out, HEADER + "src/a.py new 10-11: wide note\n")

    def test_a_note_finds_every_name_that_git_writes_in_its_own_way(self):
        root = Path(self.tmp.name)
        names = ["my notes.py", "naïve.py", "naïve notes.py", 'a "b"\t\\101.py']
        for folder, text in ("a", "one\n"), ("b", "two\n"):
            (root / folder).mkdir()
            for name in names:
                (root / folder / name).write_text(text)
        # As `spool queue patch` makes the diff.
        git = subprocess.run(
            ["git", "--git-dir=/dev/null", "diff", "--no-index", "--no-prefix",
             "--no-color", "--full-index", "--", "a", "b"],
            cwd=root, capture_output=True, check=False)
        self.assertEqual(git.returncode, 1, git.stderr)
        self.patch_file.write_bytes(git.stdout)
        sha = hashlib.sha256(git.stdout).hexdigest()
        for name in names:
            with self.subTest(name):
                self.write_notes([note(file=name, side="new", first=1, last=1)], sha)
                code, out, err = self.invoke()
                self.assertEqual(code, 0, err)
                self.assertTrue(out.endswith(f"\n{name} new 1: note\n"), out)

    def test_revise_refusal_is_reported(self):
        self.env["DIFF_NOTES_RC"] = "1"
        self.write_notes([note()])
        code, _, err = self.invoke("--submit", "--id", "job-2")
        self.assertEqual(code, 2)
        self.assertIn("revise", err)
        self.assertEqual(len(self.revise_calls()), 1)

    def test_id_needs_submit_and_submit_needs_id(self):
        self.write_notes([note()])
        for argv in (["--id", "job-2"], ["--submit"]):
            with self.assertRaises(SystemExit) as caught:
                self.invoke(*argv)
            self.assertEqual(caught.exception.code, 2)
        self.assertEqual(self.calls(), [])

    def test_a_notes_file_without_the_diff_digest_is_refused(self):
        self.notes.write_text(json.dumps({"version": 1, "notes": [note()]}))
        code, _, err = self.invoke("--submit", "--id", "job-2")
        self.assertEqual(code, 2)
        self.assertIn("sha256", err)
        self.assertEqual(self.calls(), [])

    def test_a_malformed_notes_file_is_refused(self):
        self.notes.write_text("not json")
        code, _, err = self.invoke()
        self.assertEqual(code, 2)
        self.assertEqual(self.calls(), [])


if __name__ == "__main__":
    unittest.main()
