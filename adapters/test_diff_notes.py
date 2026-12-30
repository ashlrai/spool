"""Notes on a made-up diff. A stand-in for Spool writes down what it was asked."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import diff_notes

ENGINE = os.environ.get("SPOOL_BIN")
# The change of `stats.py` has a line that looks like the head of a file.
DIFF = """\
diff --git a/a new.py b/a new.py
new file mode 100644
index 0000000000000000000000000000000000000000..5e1c309dae7f45e0f39b1bf3ac3cd9db12e7d689
--- /dev/null
+++ b/a new.py\t
@@ -0,0 +1 @@
+Hello
\\ No newline at end of file
diff --git "a/na\\303\\257ve one.py" "b/na\\303\\257ve one.py"
index 8a1218a1024a212bb3db30becd860315f9f3ac52..cb8f1b8bc9ab4e2a1e8d5ba4f3a1f2f1ba7fd1a0 100644
--- "a/na\\303\\257ve one.py"\t
+++ "b/na\\303\\257ve one.py"\t
@@ -1 +1 @@
-one
+two
diff --git a/stats.py b/stats.py
index 846d185250c70c3b533a7342383eceddd6a99ed3..8cc3b19d461d645a09b9c60d17b6de4b85ba19fc 100644
--- a/stats.py
+++ b/stats.py
@@ -1,4 +1,5 @@
 def mean(values):
--- values
-    return sum(values) / len(values)
+    if not values:
+        return 0
+    return sum(values) / len(values)
 
@@ -20,3 +21,3 @@ def top(values):
     best = values[0]
-    return best
+    return max(values)
 # The end
"""
SHA256 = hashlib.sha256(DIFF.encode()).hexdigest()
STAND_IN = """\
import json, os, sys
from pathlib import Path
here = Path(__file__).parent
if sys.argv[2] == "patch":
    sys.stdout.buffer.write((here / "diff").read_bytes())
    sys.exit(3 if sys.argv[3] == "unfinished" else 0)
with open(here / "asked", "a") as asked:
    print(json.dumps([sys.argv[1:], json.load(sys.stdin)]), file=asked)
print('{"accepted":true}')
"""


def note(file, side, first, last=None, text="Look again."):
    return {"file": file, "side": side, "first": first, "last": last or first, "text": text}


class Notes(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name).resolve()
        (self.home / "diff").write_bytes(DIFF.encode())
        (self.home / "stand_in.py").write_text(STAND_IN, encoding="utf-8")
        self.spool = self.home / "spool"
        self.spool.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{self.home}/stand_in.py" "$@"\n', encoding="utf-8")
        self.spool.chmod(0o755)

    def send(self, notes, *more, sha256=SHA256, job="empty-mean"):
        said = {"version": 1, "diff_sha256": sha256, "notes": notes}
        (self.home / "notes.json").write_text(json.dumps(said), encoding="utf-8")
        command = [sys.executable, "-B", diff_notes.__file__, job, "notes.json", "--spool", self.spool, *more]
        run = subprocess.run(command, cwd=self.home, capture_output=True, check=False)
        return run.returncode, run.stdout.decode(), run.stderr.decode()

    def asked(self):
        asked = self.home / "asked"
        return [json.loads(line) for line in asked.read_text().splitlines()] if asked.exists() else []

    def refused(self, notes, *words, **more):
        code, out, error = self.send(notes, "--submit", "--id", "again", **more)
        self.assertEqual((code, out), (2, ""), error)
        for word in words:
            self.assertIn(word, error)
        self.assertEqual(self.asked(), [])

    def test_notes_on_old_and_new_lines_become_one_comment_in_the_order_of_the_diff(self):
        notes = [
            note("stats.py", "new", 22, text="Name it `top`."),
            note("stats.py", "new", 2, 3, "Return 0.0 instead.\n"),
            note("stats.py", "old", 2, text="Keep this remark."),
            note("naïve one.py", "old", 1, text="Why?"),
            note("a new.py", "new", 1, text="Say more."),
        ]
        comment = f"""\
Notes on lines of the earlier change. Its diff has the sha256 {SHA256}.

a new.py, new line 1, `Hello`:
Say more.

naïve one.py, old line 1, `one`:
Why?

stats.py, old line 2, `-- values`:
Keep this remark.

stats.py, new lines 2 to 3, `if not values:`:
Return 0.0 instead.

stats.py, new line 22, `return max(values)`:
Name it `top`."""
        self.assertEqual(self.send(notes), (0, comment + "\n", ""))
        self.assertEqual(self.asked(), [])
        code, out, error = self.send(notes, "--submit", "--id", "again", "--pool", "other.json")
        self.assertEqual((code, json.loads(out), error), (0, {"accepted": True}, ""))
        command = ["queue", "revise", "empty-mean", "--id", "again", "--pool", "other.json"]
        self.assertEqual(self.asked(), [[command, {"text": comment}]])

    def test_a_note_that_is_not_on_lines_of_one_hunk_starts_nothing(self):
        good = note("stats.py", "new", 2, text="This one is right.")
        for bad, says in [
            (note("stats.py", "new", 12), "stats.py, new line 12: Look again."),
            (note("stats.py", "new", 5, 21), "stats.py, new lines 5 to 21: Look again."),
            # This hunk has a line 5 only after the change.
            (note("stats.py", "old", 5), "stats.py, old line 5: Look again."),
            (note("a new.py", "old", 1), "a new.py, old line 1: Look again."),
            (note("other.py", "new", 1), "other.py, new line 1: Look again."),
        ]:
            with self.subTest(says):
                self.refused([good, bad], "lines of one hunk", says)
                self.assertNotIn("This one is right", self.send([good, bad])[2])

    def test_notes_about_another_diff_are_listed_and_start_nothing(self):
        notes = [note("stats.py", "new", 2, text="Return 0.0."), note("stats.py", "old", 1, 2, "Keep it.")]
        listed = ["- stats.py, new line 2: Return 0.0.", "- stats.py, old lines 1 to 2: Keep it.", SHA256]
        self.refused(notes, *listed, sha256="0" * 64)
        # Whoever writes the first notes learns the hash here.
        self.refused(notes, SHA256, sha256=None)
        self.assertEqual(self.send(notes)[0], 0)
        (self.home / "diff").write_bytes(DIFF.replace("return 0\n", "return 1\n").encode())
        self.refused(notes, *listed[:2])

    def test_notes_that_are_too_long_are_refused_with_the_number_of_bytes(self):
        def notes(size):
            return [note("stats.py", "new", 2, text="é" * size)]
        rest = len(self.send(notes(1))[1].encode()) - 1 - 2
        fits = (diff_notes.MOST - rest) // 2
        code, out, _ = self.send(notes(fits))
        self.assertEqual((code, len(out.encode()) - 1), (0, rest + 2 * fits))
        size = rest + 2 * (fits + 20)
        self.refused(notes(fits + 20), f"has {size} bytes, {size - diff_notes.MOST} more")

    def test_a_job_without_a_change_and_damaged_notes_start_nothing(self):
        good = note("stats.py", "new", 2)
        code, _, _ = self.send([good], "--submit", "--id", "again", job="unfinished")
        self.assertEqual(code, 3)
        for bad in [{**good, "side": "both"}, {**good, "first": 3}, {**good, "first": True}, {**good, "text": " "},
                    {**good, "more": 1}, {"file": "stats.py"}, "stats.py"]:
            with self.subTest(bad):
                self.refused([good, bad], "Note 2 needs")
        self.refused([], "a list of `notes`")
        self.assertEqual(self.send([good], "--submit")[0], 2)
        self.assertEqual(self.send([good], "--id", "again")[0], 2)
        self.assertEqual(self.asked(), [])

    @unittest.skipUnless(ENGINE, "set SPOOL_BIN to ask the real program")
    def test_the_real_program_makes_a_revision_from_it(self):
        spool = [str(Path(ENGINE).resolve())]
        env = {**os.environ, "HOME": str(self.home), "SPOOL_BIN": spool[0]}

        def run(*args, cwd=self.home / "factory", start=spool):
            done = subprocess.run([*start, *args], cwd=cwd, env=env, capture_output=True, check=False)
            self.assertEqual(done.returncode, 0, done.stderr)
            return done.stdout

        run("up", "factory", cwd=self.home)
        pool = self.home / "factory/pool.json"
        # Of its two ways, this one makes the change that passes.
        pool.write_text(json.dumps({**json.loads(pool.read_text()), "default": "pair"}))
        run("queue", "add", "next/mission.json", "--id", "first")
        run("queue", "work")
        diff = run("queue", "patch", "first")
        notes = {"version": 1, "diff_sha256": hashlib.sha256(diff).hexdigest(),
                 "notes": [note("solution.py", "new", 2, text="Say why.")]}
        (self.home / "factory/notes.json").write_text(json.dumps(notes))
        start = [sys.executable, "-B", diff_notes.__file__]
        comment = run("first", "notes.json", start=start).decode().strip()
        said = json.loads(run("first", "notes.json", "--submit", "--id", "second", start=start))
        self.assertEqual((said["id"], said["revises"], said["status"]), ("second", "first", "queued"))
        kept = json.loads((self.home / "factory/.spool/queue/jobs/second/revision.json").read_text())
        self.assertIn(comment, kept.values())
        self.assertEqual(run("queue", "patch", "first"), diff)


if __name__ == "__main__":
    unittest.main()
