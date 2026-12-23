"""Offline checks for a benchmark plan and its assembled proof."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import ways


WRITER = """import json, sys
request = json.load(sys.stdin)
name, = request["writable"]
assert "Your part of the plan:" in request["goal"] and name in request["goal"]
assert "test.py" in request["files"]
print(json.dumps(dict(brief="Wrote my part.", edits={name: sys.argv[1]}, tokens=2)))
"""


class WaysTests(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        root = Path(room.name).resolve()
        env = dict(os.environ, HOME=str(root), GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
        env.pop("XDG_CONFIG_HOME", None)
        config = patch.dict(os.environ, env, clear=True)
        config.start()
        self.addCleanup(config.stop)
        project = root / "project"
        project.mkdir()
        factory = root / "factory"
        factory.mkdir()
        out = root / "out"
        spool = os.environ.get("SPOOL_BIN", "spool")
        self.args = SimpleNamespace(spool=spool, project=project, factory=factory, out=out)
        self.git("init", "-q", "-b", "main")
        for file in ("a.txt", "b.txt", "test.py"):
            (project / file).write_text("0", encoding="utf-8")
        self.commit("before")
        before = self.git("rev-parse", "HEAD")
        test = 'from pathlib import Path\nassert Path("a.txt").read_text() == Path("b.txt").read_text() == "1"\n'
        (project / "test.py").write_text(test, encoding="utf-8")
        self.commit("tests")
        commit = self.git("rev-parse", "HEAD")
        self.task = dict(commit=commit, goal="Make both values one.", files=["a.txt", "b.txt"], tests=["test.py"],
                         run=[sys.executable, "-I", "test.py"], parts=[
                             dict(goal="Update a.txt.", files=["a.txt"]),
                             dict(goal="Update b.txt.", files=["b.txt"]),
                         ])
        self.way = "left&right"
        self.home = ways.homes(self.args, self.task, self.way)[0]
        self.home.parents[1].mkdir(parents=True)
        self.git("init", "-q", "--bare", self.home.parents[1] / "history")
        subprocess.run(["git", "-C", self.home.parents[1] / "history", "fetch", "-q", project, before], check=True)
        self.pool = dict(groups={"local": dict(slots=2, billing="local")}, resources={
            worker: dict(group="local", units=2, context_bytes=65536, command=[sys.executable, "-I", "-c", WRITER, "1"])
            for worker in ("left", "right")
        })
        ways.save(factory / "pool.json", self.pool)

    def git(self, *words):
        return ways.git(self.args.project, *words).decode().strip()

    def commit(self, name):
        self.git("add", "a.txt", "b.txt", "test.py")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", name)

    def test_each_writer_gets_only_its_files_and_the_whole_proof_stays_the_same(self):
        ways.prepare(self.args, self.task, "left+tools&right", self.home)
        pool = ways.load(self.home / "pool.json")
        jobs = ways.load(self.home / "batch.json")["jobs"]
        self.assertEqual(pool["groups"]["local"]["slots"], 2)
        self.assertEqual(pool["resources"]["writer-1"]["command"][-4], "--project")
        self.assertNotIn("--project", pool["resources"]["writer-2"]["command"])
        self.assertEqual([ways.load(self.home / job["mission"])["writable"] for job in jobs], [["a.txt"], ["b.txt"]])
        self.assertEqual([job["action"] for job in jobs], ["writer-1", "writer-2"])
        self.assertTrue(ways.attempted(self.home))
        self.assertIsNone(ways.outcome(self.home))
        solo = ways.homes(self.args, self.task, "left:right")[0]
        ways.prepare(self.args, self.task, "left:right", solo)
        self.assertFalse(ways.attempted(solo))
        self.assertEqual(ways.load(solo / "pool.json")["actions"], dict(way=dict(readers=["left"], writer="right")))
        final = ways.load(self.home / "mission.json")
        self.assertEqual(final["writable"], self.task["files"])
        self.assertEqual(final["verify"][1], ways.load(solo / "mission.json")["verify"][1])
        self.assertEqual(final["verify"][-6:], ["--test-file", "test.py", "--", sys.executable, "-I", "test.py"])

    def test_missing_conflicting_or_incomplete_plans_are_refused(self):
        for plan in (None, [], [self.task["parts"][0]] * 2,
                     [self.task["parts"][0], dict(goal="Edit tests.", files=["test.py"])]):
            with self.subTest(plan=plan), self.assertRaises(ValueError):
                ways.parts(dict(self.task, parts=plan), self.way)
        with self.assertRaises(ValueError):
            ways.parts(self.task, "reader:left&right")

    def test_assembled_candidate_is_proved_once_and_uses_only_writer_totals(self):
        ways.prepare(self.args, self.task, self.way, self.home)

        def run(args, home, command, *words):
            self.assertEqual(home, self.home)
            if command == "batch":
                jobs = ways.load(home / words[0])["jobs"]
                for job in jobs:
                    record = ways.record(home, f"parts-{job['id']}")
                    candidate = record.parent / "candidate"
                    candidate.mkdir(parents=True)
                    name, = ways.load(home / job["mission"])["writable"]
                    (candidate / name).write_bytes(b"1\r\n")
                    ways.save(record, dict(events=[dict(event="reply", detail=dict(tokens=2)),
                                                   dict(event="joined", detail=dict(elapsed_ms=500))]))
                return SimpleNamespace(stdout=json.dumps(dict(jobs=[
                    dict(id=job["id"], status="verified") for job in jobs
                ])))
            self.assertEqual((command, *words), ("run", "mission.json", "--id", "way", "--action", "way"))
            self.assertEqual(ways.load(home / "edits.json"), {"a.txt": "1\r\n", "b.txt": "1\r\n"})
            record = ways.record(home)
            record.parent.mkdir(parents=True)
            ways.save(record, dict(events=[dict(event="check", detail=dict(passed=True)),
                                           dict(event="joined", detail=dict(elapsed_ms=9000))]))
            return SimpleNamespace(stdout="")

        with patch.object(ways, "run", side_effect=run) as fake:
            ways.multiwriter(self.args, self.home)
        self.assertEqual(fake.call_count, 2)
        self.assertEqual(ways.outcome(self.home), dict(passed=True, seconds=1.0, tokens=4))

    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN for the real offline Spool run")
    def test_assembly_uses_only_the_local_assembler_when_a_subscription_writer_fits(self):
        self.pool["groups"]["local"]["billing"] = "subscription"
        self.pool["resources"]["left"]["units"] = 1
        ways.save(self.args.factory / "pool.json", self.pool)
        ways.prepare(self.args, self.task, self.way, self.home)
        done = ways.multiwriter(self.args, self.home)
        self.assertEqual(ways.load(ways.record(self.home))["action"], "way", (done.stdout, done.stderr))
        self.assertTrue(ways.outcome(self.home)["passed"])

    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN for the real offline Spool run")
    def test_batch_proves_only_the_assembled_change_and_counts_both_writers(self):
        for n, right in enumerate(("1", "2", "0")):
            with self.subTest(right=right):
                home = ways.homes(self.args, self.task, self.way)[n]
                self.pool["resources"]["right"]["command"][-1] = right
                ways.save(self.args.factory / "pool.json", self.pool)
                ways.prepare(self.args, self.task, self.way, home)
                done = ways.multiwriter(self.args, home)
                result = ways.outcome(home)
                self.assertIsNotNone(result, (done.stdout, done.stderr))
                self.assertEqual((result["passed"], result["tokens"]), (right == "1", 4))
                if right == "0":
                    self.assertFalse(ways.record(home).exists())
                else:
                    self.assertEqual(ways.load(home / "edits.json"), {"a.txt": "1", "b.txt": right})
                self.assertEqual((home / "source" / "a.txt").read_text(encoding="utf-8"), "0")


if __name__ == "__main__":
    unittest.main()
