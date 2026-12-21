"""Exercise data-only harness repair through the real queue using local workers."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import corpus
import maintain


KIT = Path(__file__).resolve().parent
SPOOL = Path(os.environ.get("SPOOL_BIN", KIT.parents[1] / "target/debug/spool")).resolve()


class Maintenance(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.stage = self.root / "review"
        self.clean = self.root / "clean.py"
        self.clean.write_bytes(b"pass\n")
        self.src = self.root / "test.py"
        self.src.write_bytes(b'assert resume() == "verified"\n')

    def cli(self, *args, code=0, payload=None):
        result = subprocess.run(args, cwd=self.root, input=payload, capture_output=True, timeout=30)
        self.assertEqual(result.returncode, code, result.stderr)
        return result.stdout

    def tool(self, verb, *args, code=0):
        return self.cli(sys.executable, "-I", "-S", KIT / "maintain.py",
                        verb, self.stage, *args, code=code)

    def prepare(self):
        return json.loads(self.tool("prepare", "test.py", "clean.py",
                                    "--resource", "first", "--units", "1"))

    def test_notes_are_opt_in_and_bounded(self):
        self.assertIsNone(corpus.proposal(b'["hi"]'))
        self.assertEqual(corpus.proposal(b'["hi"]', "notes"), ["hi"])
        for bad in ([], [False], [7], ["a" * 101], ["hi\n"], ["\x7f"], [" a"], ["a "],
                    ["hi"] * 17, [""], [["ok"]], ["é"]):
            self.assertIsNone(corpus.proposal(json.dumps(bad).encode(), "notes"))
        self.assertIsNone(corpus.proposal(b'["ok"]' + b" " * 4091, "notes"))
        self.assertEqual(corpus.proposal(b'["ok"]' + b" " * 4090, "notes"), ["ok"])

    def test_clean_file_and_message_only_repair_cost_nothing(self):
        self.src.write_bytes(b'pass\n')
        self.assertEqual(self.prepare()["status"], "clean")
        self.assertFalse(self.stage.exists())
        self.src.write_bytes(b'assert good(), details()\n')
        self.assertEqual(self.prepare()["jobs"], 0)
        self.assertFalse((self.stage / "jobs").exists())
        result = self.tool("patch")
        self.assertIn(b"+    raise AssertionError(details())", result)
        self.assertEqual(result, self.tool("patch"))
        self.src.write_bytes(b'assert good(), new_details()\n')
        self.assertFalse(self.tool("patch", code=1))

    def test_decline_aliases_and_ambiguous_headers(self):
        (self.root / "alias.py").symlink_to(self.src)
        for name in ("alias.py", "../test.py", "/test.py", "two names.py", "a\nb.py",
                     ".git/test.py", "./test.py", "test.py/", "test.txt"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                maintain.read(self.root, name)
        with self.assertRaises(ValueError):
            maintain.inspect(self.root, ["test.py", "TEST.py"], {})
        self.src.write_bytes(b"# coding: latin-1\nassert word\n")
        self.assertFalse(self.tool("prepare", "test.py", "--resource", "first", code=1))
        self.assertFalse(self.stage.exists())

    @unittest.skipUnless(SPOOL.is_file(), "build spool to exercise real queue recovery")
    def test_only_verified_backup_can_supply_a_patch_and_drift_blocks_replay(self):
        self.assertEqual(self.prepare()["jobs"], 1)
        original = self.src.read_bytes()
        worker = self.root / "writer.py"
        worker.write_text("""
import json, sys
request = json.load(sys.stdin)
key, = request["writable"]
reply = ["file-2", sys.argv[1]]
print(json.dumps(dict(brief="one diagnostic", edits={key:json.dumps(reply)})))
""")

        def resource(message):
            return dict(group="cpu", units=1, context_bytes=8192,
                        command=[sys.executable, "-I", "-S", str(worker), message])

        pool = dict(version=1, default="first", groups=dict(cpu=dict(limit=4, slots=2, billing="local")),
                    resources=dict(first=resource("irrelevant"), next=resource("Resume was not verified")),
                    actions=dict(first=dict(writer="first"), next=dict(writer="next")))
        (self.root / "pool.json").write_text(json.dumps(pool))
        shared = ["--id", "repair", "--pool", "pool.json", "--spool", SPOOL]

        def tick(code):
            return json.loads(self.cli(sys.executable, "-I", "-S", KIT / "corpus.py",
                                       "drive", self.stage / "maintain.py", self.stage / "jobs",
                                       *shared, "--backup", "next", "--submit", "--budget", "2", code=code))

        def work():
            return json.loads(self.cli(SPOOL, "queue", "work", "--all-in"))

        self.assertEqual(tick(1)["status"], "waiting")
        self.assertEqual(work()["counts"], {"failed": 1})
        self.assertEqual(tick(1)["campaign"], "repair-recovery")
        self.assertFalse(self.tool("patch", *shared, code=1))
        self.assertEqual(work()["counts"], {"failed": 1, "verified": 1})
        self.assertEqual(tick(0)["status"], "complete")
        diff = self.tool("patch", *shared)
        self.assertIn(b"+    raise AssertionError('Resume was not verified')", diff)
        self.assertEqual(self.src.read_bytes(), original)
        self.assertEqual(diff, self.tool("patch", *shared))
        self.assertEqual(tick(0)["status"], "complete")
        self.assertEqual(work()["finished"], 0)
        self.assertEqual(work()["units"], 2)
        for file in (self.stage / "jobs/verified.json", self.stage / "harness.py", self.src):
            before = file.read_bytes()
            file.write_bytes(before + b" ")
            self.assertFalse(self.tool("patch", *shared, code=1))
            file.write_bytes(before)
        self.cli("git", "apply", "--no-index", "-", payload=diff)
        self.assertIn(b"if not (resume()", self.src.read_bytes())
        self.assertFalse(self.tool("patch", *shared, code=1))
        self.stage = self.root / "again"
        self.assertEqual(self.prepare()["status"], "clean")
