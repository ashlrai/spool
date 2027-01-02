"""What a storm finds afterwards, and a short one with the real engine. No account."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

import session_storm
import storm

ONE, TWO = "0000000a", "0000000b"


def landed(name, **more):
    return {"job": f"job-{name}", "state": "landed", "title": f"Add g_{name} to m1. It was missing", **more}


class Faults(unittest.TestCase):
    def faults(self, kind="good", log=None, main=None, people=(), still=(), rest=None):
        wrote = [{"name": ONE, "kind": kind}, {"name": TWO, "kind": "good"}]
        log = [landed(ONE), landed(TWO)] if log is None else log
        return storm.faults(wrote, log, {ONE: 1, TWO: 1} if main is None else main, people, set(still), rest)

    def test_nothing_is_wrong_when_each_change_is_there_once(self):
        self.assertEqual(self.faults(), [])

    def test_a_lost_and_a_double_change_are_faults(self):
        self.assertEqual(self.faults(main={TWO: 1}), [f"g_{ONE} landed in job-{ONE} and is lost"])
        self.assertEqual(self.faults(main={ONE: 2, TWO: 1}), [f"g_{ONE} is there 2 times"])

    def test_a_wrong_change_must_not_get_in(self):
        self.assertEqual(self.faults("wrong"), [f"g_{ONE} is there, and is wrong"])
        out = landed(ONE, state="broke", why="whole failed on GitHub with it.")
        self.assertEqual(self.faults("bad", [out, landed(TWO)], {TWO: 1}), [])

    def test_a_good_change_must_not_be_blamed_or_left_out(self):
        out = landed(ONE, state="broke", why="whole failed on GitHub with it.")
        self.assertEqual(self.faults(log=[out, landed(TWO)], main={TWO: 1}),
                         [f"g_{ONE} is good and was blamed: whole failed on GitHub with it."])
        # Nor left out because somebody else added to the same file. Its issue can be closed.
        out.update(state="overtaken", why=None)
        self.assertEqual(self.faults(log=[out, landed(TWO)], main={TWO: 1}),
                         [f"g_{ONE} was left out because of what others added"])
        out["why"] = "Its issue was closed or lost its label."
        self.assertEqual(self.faults(log=[out, landed(TWO)], main={TWO: 1}), [])

    def test_an_issue_is_closed_only_with_its_change(self):
        did = [{"number": 7, "what": "open", "names": [ONE]}]
        self.assertEqual(self.faults(people=did), [])
        without = {"log": [landed(TWO)], "main": {TWO: 1}}
        self.assertEqual(self.faults(**without, people=did), [f"issue 7 is closed without g_{ONE}"])
        self.assertEqual(self.faults(**without, people=did, still={7}), [])
        self.assertEqual(self.faults(**without, people=[*did, {"number": 7, "what": "close", "names": [ONE]}]), [])

    def test_a_loop_that_finds_no_rest_is_a_fault(self):
        rest = "The loop is not at rest after 9 seconds: checking"
        # What it did not send yet can still come.
        self.assertEqual(self.faults(main={TWO: 1}, rest=rest), [rest])


class Sessions(unittest.TestCase):
    def test_a_second_session_and_an_answer_that_should_not_be_there_are_faults(self):
        started = [{"job": "job-1", "id": "one"}, {"job": "job-2", "id": "two"}]
        good = {"name": ONE, "kind": "good", "state": "MERGED"}
        found = lambda started=started, main=(ONE,), **pull: session_storm.faults(started, {"1001": {**good, **pull}}, main)
        self.assertEqual(found(), [])
        self.assertEqual(found(started * 2), ["job-1 started 2 sessions", "job-2 started 2 sessions"])
        self.assertEqual(found(kind="stray"), ["#1001 was merged, and is stray"])
        self.assertEqual(found(main=()), [f"g_{ONE} of #1001 was merged and is lost"])
        self.assertEqual(found(main=(), kind="stray", state="OPEN"), [])


class GitHub(unittest.TestCase):
    def test_a_merged_request_keeps_the_head_it_was_merged_with(self):
        # The loop can send what comes next before it hears of the merge.
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "bin").mkdir()
            stand_in = shutil.copy(storm.GITHUB, root / "bin/gh")
            (root / "ci").write_text("[]")
            (root / "queue").touch()

            def git(*args):
                who = ["-c", "user.name=Ann", "-c", "user.email=ann@localhost"]
                return subprocess.run(["git", *who, *args], cwd=root / "app", check=True, capture_output=True, text=True).stdout.strip()

            def gh(*args):
                run = subprocess.run([sys.executable, "-B", stand_in, "pr", *args], input="", check=True, capture_output=True, text=True)
                return json.loads(run.stdout) if args[0] == "view" else None

            def change(text):
                git("commit", "-q", "--allow-empty", "-m", text)
                git("push", "-q", str(root / "hub.git"), "HEAD:refs/heads/spool/improve")
                return git("rev-parse", "HEAD")

            (root / "app").mkdir()
            git("init", "-q", "-b", "main")
            git("commit", "-q", "--allow-empty", "-m", "Start")
            git("clone", "-q", "--bare", ".", str(root / "hub.git"))
            first = change("First")
            gh("create", "--head", "spool/improve", "--title", "First")
            self.assertEqual(gh("view", "7")["headRefOid"], first)
            second = change("Second")
            self.assertEqual(gh("view", "7")["headRefOid"], second)
            gh("merge", "7", "--match-head-commit", second, "--from-queue")
            change("Third")
            now = gh("view", "7")
            self.assertEqual((now["state"], now["headRefOid"]), ("MERGED", second))


@unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN for the real engine")
class Short(unittest.TestCase):
    def test_changes_land_while_it_blows_and_all_are_there_afterwards(self):
        # Both at once, since each waits most of the time. The search for a bad change can take
        # minutes, and has its own tests.
        begin = lambda module, seed: subprocess.Popen(
            [sys.executable, "-B", module.__file__, "--spool", os.environ["SPOOL_BIN"], "--seconds", "30", "--bad", "0", "--seed", str(seed)],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        for one in [begin(storm, 5), begin(session_storm, 4)]:
            out, said = one.communicate()
            report = json.loads(out)
            self.assertEqual((one.returncode, report["faults"]), (0, []), said)
            self.assertGreater(report["in_main"], 5, said)
            self.assertGreater(report["killed"], 0, said)
            self.assertGreater(report.get("sessions", 1), 0, said)


if __name__ == "__main__":
    unittest.main()
