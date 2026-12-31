"""The queue here is made up: a file that says what each job was given and how it ended."""

import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import plan_graph as graph


FAKE = r'''
import hashlib, json, sys
from pathlib import Path

here = Path(__file__).parent
kept = here / "queue.json"
rows = json.loads(kept.read_text()) if kept.exists() else {}
sha = lambda data: hashlib.sha256(json.dumps(data, sort_keys=True).encode()).hexdigest()

def refuse(why):
    print(json.dumps({"error": why}), file=sys.stderr)
    sys.exit(2)

def prints(path):
    mission = json.loads(Path(path).read_text())
    root = Path(path).parent / mission["root"]
    files = {name: (root / name).read_text() for name in mission["files"]}
    return dict(version=1, pool_sha256="p", input_sha256=sha(files),
                definition_sha256=sha(mission)), files

queue, action, *args = sys.argv[1:]
assert queue == "queue" and args[-3:-2] == ["--pool"] and args[-1] == "--json"
args = args[:-3]
with (here / "calls").open("a") as log:
    print(action, *args[-1:] if action == "patch" else [], file=log)
if action == "status":
    assert args == ["--all"]
    said = dict(version=1, unreadable=[], jobs=[
        {k: v for k, v in row.items() if k not in ("edits", "files")} for row in rows.values()])
elif action == "inspect":
    said, _ = prints(args[0])
elif action == "add":
    said, files = prints(args[0])
    name = args[args.index("--id") + 1]
    for key in ("input", "pool", "definition"):
        assert f"--expect-{key}={said[key + '_sha256']}" in args
    if (here / "full").exists():
        refuse("the queue is full")
    old = rows.get(name)
    if old and any(old[key] != said[key] for key in said if key != "version"):
        refuse("ID belongs to a different submission")
    said.update(id=name, accepted=True, duplicate=bool(old))
    rows.setdefault(name, dict(said, status="queued", reason=None, units=0, files=files))
    kept.write_text(json.dumps(rows))
elif action == "patch":
    row = rows[args[0]]
    if row["status"] != "verified":
        refuse("the job is not verified")
    said = dict(version=1, id=args[0], input_sha256=row["input_sha256"], edits=row["edits"])
print(json.dumps(said))
'''

FILES = {"parse.py": "parse = 1\n", "show.py": "show = 1\n", "test_all.py": "import parse, show\n"}
LIMITS = {
    "version": 1,
    "root": "project",
    "files": list(FILES),
    "writable": ["parse.py", "show.py"],
    "checks": {"small": ["true"], "all": ["python3", "test_all.py"]},
    "full_check": "all",
    "budget": 10,
}


def job(name, writable, after=(), **more):
    data = dict(id=name, family="code", goal=f"Do {name}.", writable=list(writable), check="small")
    data.update(budget=2, after=list(after))
    data.update(more)
    return data


def last(after, **more):
    return job("together", ["parse.py", "show.py"], after, **{"check": "all", **more})


PARSER = job("parser", ["parse.py"], files=["parse.py"])
PRINTER = job("printer", ["show.py"], files=["show.py"])
PLAN = [PARSER, PRINTER, last(["parser", "printer"])]


class Case(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.project = self.root / "project"
        self.project.mkdir()
        for name, text in FILES.items():
            (self.project / name).write_text(text)
        self.limits(LIMITS)
        self.plan(PLAN)
        self.spool = self.root / "spool"
        self.spool.write_text(f"#!{sys.executable}\n{FAKE}")
        self.spool.chmod(0o700)

    def limits(self, data, **more):
        (self.root / "limits.json").write_text(json.dumps({**data, **more}))

    def plan(self, jobs, **more):
        (self.root / "plan.json").write_text(json.dumps({"version": 1, "jobs": jobs, **more}))

    def run_graph(self, *args, code=0):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            ended = graph.main(
                [str(self.root / "plan.json"), "--limits", str(self.root / "limits.json"), *args]
            )
        self.assertEqual(ended, code, (out.getvalue(), err.getvalue()))
        return json.loads(out.getvalue() or err.getvalue())

    def step(self, *args, code=0, run="big"):
        return self.run_graph(
            "--step", "--id", run, "--out", str(self.root / "runs"), "--pool",
            str(self.root / "pool.json"), "--spool", str(self.spool), *args, code=code
        )

    def submit(self, **more):
        return self.step("--submit", **more)

    def refused(self, *parts, call=None):
        said = (call or self.run_graph)(code=2)["error"]
        for part in parts:
            self.assertIn(part, said)

    def queue(self):
        kept = self.root / "queue.json"
        return json.loads(kept.read_text()) if kept.exists() else {}

    def end(self, name, status, edits=None, **more):
        rows = self.queue()
        rows[f"big-{name}"].update(status=status, edits=edits or {}, units=1, **more)
        (self.root / "queue.json").write_text(json.dumps(rows))

    def states(self, said):
        return {row["id"]: row["state"] for row in said["jobs"]}

    def files(self, *parts):
        folder = self.root.joinpath("runs", "big", *parts)
        return {str(p.relative_to(folder)): p.read_text() for p in folder.rglob("*") if p.is_file()}


class Steps(Case):
    def test_two_jobs_run_at_once_and_the_last_gets_both_changes(self):
        first = self.submit()
        self.assertEqual(first["added"], ["big-parser", "big-printer"])
        self.assertEqual(first["status"], "running")
        self.assertEqual(first["jobs"][2]["waits_for"], ["parser", "printer"])
        self.assertEqual(self.queue()["big-parser"]["files"], {"parse.py": "parse = 1\n"})

        self.end("parser", "verified", {"parse.py": "parse = 2\n"})
        half = self.submit()
        self.assertEqual(half["added"], [])
        self.assertEqual(half["jobs"][2]["waits_for"], ["printer"])

        self.end("printer", "verified", {"show.py": "show = 2\n"})
        self.assertEqual(self.submit()["added"], ["big-together"])
        both = {**FILES, "parse.py": "parse = 2\n", "show.py": "show = 2\n"}
        self.assertEqual(self.queue()["big-together"]["files"], both)
        mission = json.loads(self.files("jobs", "together")["mission.json"])
        self.assertEqual(mission["verify"], LIMITS["checks"]["all"])
        self.assertEqual(self.submit()["status"], "running")

        self.end("together", "verified", {"show.py": "show = 3\n"})
        done = self.submit()
        self.assertEqual((done["status"], done["added"]), ("verified", []))
        self.assertEqual(done["budget"], {"allowed": 10, "planned": 6, "spent": 3})
        self.assertEqual(Path(done["result"]), self.root / "runs" / "big" / "result")
        self.assertEqual(self.files("result"), {**both, "show.py": "show = 3\n"})
        # The owner's own files stay as they were.
        self.assertEqual({p.name: p.read_text() for p in self.project.iterdir()}, FILES)
        # Each job with a change can land, and all of it goes in as the first lines say.
        self.assertEqual(done["land"], "spool queue land big-parser big-printer big-together "
                         f"--pool {self.root / 'pool.json'}")
        how = next(line.strip() for line in graph.__doc__.splitlines() if "| git apply" in line)
        how = how.replace("runs/big", str(self.root / "runs" / "big"))
        subprocess.run(how, shell=True, cwd=self.project, check=True)
        self.assertEqual({p.name: p.read_text() for p in self.project.iterdir()},
                         {**both, "show.py": "show = 3\n"})

    def test_a_step_without_submit_writes_and_adds_nothing(self):
        said = self.step()
        self.assertEqual(said["would_add"], ["big-parser", "big-printer"])
        self.assertEqual(said["status"], "ready")
        self.assertEqual(self.queue(), {})
        self.assertFalse((self.root / "runs").exists())
        self.assertEqual((self.root / "calls").read_text().split(), ["status"])

        self.submit()
        self.end("parser", "verified")
        self.end("printer", "verified")
        self.assertEqual(self.step()["would_add"], ["big-together"])
        self.assertNotIn("big-together", self.queue())

    def test_a_repeated_step_adds_nothing_twice(self):
        self.submit()
        before = self.queue()
        self.assertEqual(self.submit()["added"], [])
        self.assertEqual(self.queue(), before)
        self.assertEqual((self.root / "calls").read_text().split().count("add"), 2)

    def test_a_step_that_was_cut_off_goes_on(self):
        # The files of a job were written, and its step ended before the queue had it.
        (self.root / "full").touch()
        said = self.submit(code=1)
        self.assertEqual(self.states(said)["parser"], "ready")
        self.assertEqual(said["jobs"][0]["reason"], "the queue is full")
        (self.root / "full").unlink()
        self.assertEqual(self.submit()["added"], ["big-parser", "big-printer"])

    def test_a_run_goes_on_from_the_files_it_began_with(self):
        self.submit()
        (self.project / "parse.py").write_text("parse = 9\n")
        (self.project / "test_all.py").unlink()
        self.end("parser", "verified")
        self.end("printer", "verified")
        self.submit()
        self.assertEqual(self.queue()["big-together"]["files"], FILES)

    def test_a_failed_job_blocks_only_what_waits_for_it(self):
        self.plan([
            PARSER,
            PRINTER,
            job("more_parser", ["parse.py"], ["parser"]),
            job("more_printer", ["show.py"], ["printer"]),
            last(["more_parser", "more_printer"]),
        ])
        self.submit()
        self.end("parser", "failed")
        self.end("printer", "verified", {"show.py": "show = 2\n"})
        said = self.submit()
        self.assertEqual(said["added"], ["big-more_printer"])
        self.assertEqual(said["status"], "running")
        states = self.states(said)
        self.assertEqual((states["parser"], states["more_parser"]), ("failed", "blocked"))
        self.assertEqual(states["together"], "blocked")
        reasons = {row["id"]: row.get("reason") for row in said["jobs"]}
        self.assertIn("parser", reasons["more_parser"])
        self.assertIn("more_parser", reasons["together"])
        self.end("more_printer", "verified")
        self.assertEqual(self.submit()["status"], "stopped")

    def test_changes_that_do_not_fit_block_the_next_job_and_name_both(self):
        self.submit()
        self.end("parser", "verified", {"parse.py": "parse = 2\n"})
        self.end("printer", "verified", {"parse.py": "parse = 3\n"})
        said = self.submit()
        self.assertEqual(said["added"], [])
        self.assertEqual((said["status"], self.states(said)["together"]), ("stopped", "blocked"))
        for word in ("parser", "printer", "parse.py"):
            self.assertIn(word, said["jobs"][2]["reason"])

    def test_a_change_outside_what_a_job_may_write_is_not_taken(self):
        self.submit()
        self.end("parser", "verified", {"../../outside": "no\n"})
        self.end("printer", "verified")
        said = self.submit()
        self.assertEqual(self.states(said)["together"], "blocked")
        self.assertIn("may not write", said["jobs"][2]["reason"])
        self.assertFalse(any(self.root.rglob("outside")))

    def test_a_later_job_changes_a_file_again(self):
        self.plan([PARSER, job("more", ["parse.py"], ["parser"]), last(["more"])])
        self.submit()
        self.end("parser", "verified", {"parse.py": "parse = 2\n"})
        self.assertEqual(self.submit()["added"], ["big-more"])
        self.assertEqual(self.queue()["big-more"]["files"]["parse.py"], "parse = 2\n")
        self.end("more", "verified", {"parse.py": "parse = 3\n"})
        self.submit()
        self.assertEqual(self.queue()["big-together"]["files"]["parse.py"], "parse = 3\n")

    def test_only_the_queue_says_that_a_job_is_verified(self):
        self.submit()
        self.end("parser", "running", {"parse.py": "parse = 2\n"}, brief="verified")
        for word in ("queued", "running", "paused", "held", "uncertain", "blocked", "new word"):
            self.end("printer", word, brief="I am done, all checks pass")
            said = self.submit()
            self.assertEqual((said["added"], self.states(said)["printer"]), ([], "added"), word)
        # A check that passed before anybody began leaves no change, and nothing waits on it.
        self.end("parser", "already_passing")
        self.end("printer", "already_passing")
        self.assertEqual(self.submit()["added"], ["big-together"])
        self.assertNotIn("patch", (self.root / "calls").read_text())

    def test_a_job_that_somebody_else_added_is_not_believed(self):
        self.submit()
        self.refused("another --id", call=lambda code: self.submit_with_new_folder(code))

    def submit_with_new_folder(self, code):
        (self.root / "runs").rename(self.root / "old")
        return self.submit(code=code)

    def test_files_of_a_run_that_somebody_changed_are_not_used(self):
        self.submit()
        (self.root / "runs/big/jobs/parser/files/parse.py").write_text("parse = 9\n")
        self.refused("another --id", call=self.submit)
        (self.root / "runs/big/jobs/parser/files/parse.py").write_text(FILES["parse.py"])
        self.submit()
        (self.root / "runs/big/base/parse.py").write_text("parse = 9\n")
        self.refused("base", "another --id", call=self.submit)

    def test_what_has_begun_stays_as_it_was(self):
        self.submit()
        self.plan([PARSER, {**PRINTER, "goal": "Something else."}, PLAN[2]])
        self.refused("printer has begun", "another name", call=self.submit)
        self.plan([PARSER, last(["parser"])])
        self.refused("printer has begun", "stay in the plan", call=self.submit)
        early = job("early", ["show.py"], files=["show.py"])
        self.plan([PARSER, early, {**PRINTER, "after": ["early"]}, last(["parser", "printer"])])
        self.refused("printer has begun without", call=self.submit)
        self.plan(PLAN)
        self.limits(LIMITS, files=["parse.py", "show.py"])
        self.refused("the files of the limits changed", call=self.submit)
        self.limits(LIMITS, checks={**LIMITS["checks"], "small": ["false"]})
        self.refused("has begun", call=self.submit)
        self.limits(LIMITS, budget=11)
        self.assertEqual(self.submit()["budget"]["allowed"], 11)

    def test_what_has_not_begun_can_come_change_and_go(self):
        self.plan([PARSER, PRINTER, job("extra", ["parse.py"], ["parser"]),
                   last(["extra", "printer"])])
        self.submit()
        self.end("parser", "verified", {"parse.py": "parse = 2\n"})
        # `extra` goes, `docs` comes, and the last one hears something else.
        docs = job("docs", ["show.py"], ["parser", "printer"])
        self.plan([PARSER, PRINTER, docs, last(["docs"], goal="Write it down.")])
        self.assertEqual(self.submit()["added"], [])
        self.end("printer", "verified", {"show.py": "show = 2\n"})
        self.assertEqual(self.submit()["added"], ["big-docs"])
        self.end("docs", "verified", {"show.py": "show = 3\n"})
        self.assertEqual(self.submit()["added"], ["big-together"])
        mission = json.loads(self.files("jobs", "together")["mission.json"])
        self.assertEqual(mission["goal"], "Write it down.")
        self.end("together", "verified")
        self.assertEqual(self.submit()["status"], "verified")
        self.assertEqual(self.files("result")["show.py"], "show = 3\n")
        # Nobody may slip one in before a job that has done without it.
        late = job("late", ["parse.py"], ["docs"])
        self.plan([PARSER, PRINTER, docs, late, last(["docs", "late"], goal="Write it down.")])
        self.refused("together has begun without", call=self.submit)

    def revise(self, name, new, status, edits=None):
        rows = self.queue()
        first = rows[name]
        rows[new] = {**first, "id": new, "revises": name, "status": status, "edits": edits or {},
                     "units": 1}
        (self.root / "queue.json").write_text(json.dumps(rows))

    def test_a_failed_job_that_was_sent_back_counts_once_it_passes(self):
        self.submit()
        self.end("parser", "failed")
        self.end("printer", "verified", {"show.py": "show = 2\n"})
        self.assertEqual(self.submit()["status"], "stopped")
        self.revise("big-parser", "again", "failed")
        self.assertEqual(self.submit()["status"], "stopped")
        self.revise("big-parser", "more", "running")
        said = self.submit()
        self.assertEqual((said["status"], said["jobs"][0]["job"]), ("running", "more"))
        self.revise("big-parser", "more", "verified", {"parse.py": "parse = 2\n"})
        self.assertEqual(self.submit()["added"], ["big-together"])
        self.assertEqual(self.queue()["big-together"]["files"]["parse.py"], "parse = 2\n")
        # What the tries before it cost counts too.
        self.assertEqual(self.submit()["budget"]["spent"], 4)

    def test_a_failed_job_can_leave_the_plan(self):
        self.submit()
        self.end("parser", "failed")
        self.end("printer", "verified")
        other = job("other", ["parse.py"])
        self.plan([other, PRINTER, last(["other", "printer"])])
        self.assertEqual(self.submit()["added"], ["big-other"])
        self.end("other", "verified", {"parse.py": "parse = 4\n"})
        self.assertEqual(self.submit()["added"], ["big-together"])

    def test_the_folder_for_the_files_is_outside_the_project(self):
        for out in (self.project, self.project / "runs"):
            said = self.run_graph(
                "--step", "--submit", "--id", "big", "--out", str(out),
                "--spool", str(self.spool), code=2
            )
            self.assertIn("outside your project", said["error"])
        self.assertEqual({p.name for p in self.project.iterdir()}, set(FILES))


class Plans(Case):
    def test_a_plan_is_read_without_a_queue(self):
        self.plan([PLAN[1], PLAN[0], PLAN[2]])
        said = self.run_graph()
        self.assertEqual(said["order"], ["printer", "parser", "together"])
        self.assertEqual(said["planned"], 6)
        self.assertFalse((self.root / "calls").exists())

    def test_jobs_that_wait_for_each_other(self):
        self.plan([{**PARSER, "after": ["printer"]}, {**PRINTER, "after": ["parser"]}, PLAN[2]])
        self.refused("wait for each other", "parser", "printer")
        self.plan([{**PARSER, "after": ["parser"]}, last(["parser"])])
        self.refused("wait for each other", "parser")

    def test_a_job_that_is_not_there(self):
        self.plan([PARSER, last(["parser", "painter"])])
        self.refused("together", "painter")

    def test_two_jobs_that_write_one_file(self):
        self.plan([PARSER, job("other", ["parse.py"]), last(["parser", "other"])])
        self.refused("parser", "other", "parse.py", "neither waits")
        # One that waits, also through a third, may write it again.
        self.plan([PARSER, job("mid", ["show.py"], ["parser"]), job("other", ["parse.py"], ["mid"]),
                   last(["other"])])
        self.assertEqual(self.run_graph()["order"], ["parser", "mid", "other", "together"])

    def test_the_last_job_puts_everything_together(self):
        self.plan([PARSER, PRINTER, last(["parser"])])
        self.refused("printer", "together")
        self.plan([PARSER, PRINTER, last(["parser", "printer"], check="small")])
        self.refused("full check", "all", "small")
        self.plan([PARSER, PRINTER, last(["parser", "printer"], files=["parse.py", "show.py"])])
        self.refused("test_all.py")

    def test_what_the_limits_do_not_allow(self):
        for change, words in (
            ({"files": ["parse.py", "secret.py"]}, ("parser", "secret.py")),
            ({"files": ["parse.py", "../secret.py"]}, ("parser", "secret.py")),
            ({"files": ["parse.py", "test_all.py"], "writable": ["test_all.py"]}, ("test_all.py",)),
            ({"writable": ["show.py"]}, ("show.py", "`files`")),
            ({"check": "rm"}, ("check",)),
            ({"check": ["rm"]}, ("check",)),
            ({"budget": 7}, ("11 units", "10")),
            ({"budget": 0}, ("budget",)),
            ({"budget": True}, ("budget",)),
            ({"attempts": 9}, ("attempts",)),
            ({"verify": ["true"]}, ("verify",)),
            ({"id": "a-b"}, ("a-b",)),
            ({"id": "printer"}, ("two jobs called printer",)),
        ):
            with self.subTest(change):
                self.plan([{**PARSER, **change}, PRINTER, PLAN[2]])
                self.refused(*words)

    def test_how_many_jobs(self):
        many = [job(f"j{n}", ["parse.py"], [f"j{n - 1}"] if n else [], budget=1) for n in range(32)]
        self.limits(LIMITS, budget=40)
        self.plan([*many[:31], last(["j30"], budget=1)])
        self.assertEqual(self.run_graph()["planned"], 32)
        self.plan([*many, last(["j31"], budget=1)])
        self.refused("1 to 32")
        self.plan([])
        self.refused("1 to 32")

    def test_limits_that_make_no_sense(self):
        for change, word in (
            ({"writable": ["other.py"]}, "writable"),
            ({"full_check": "none"}, "full_check"),
            ({"checks": {}}, "checks"),
            ({"budget": "10"}, "budget"),
            ({"guards": []}, "guards"),
            ({"version": 2}, "version"),
            ({"files": ["parse.py", ".git/config"]}, ".git"),
        ):
            with self.subTest(change):
                self.limits(LIMITS, **change)
                self.refused(word)

    def test_what_the_owner_adds_to_every_mission(self):
        self.limits(LIMITS, timeout_ms=1000, allow_resources=["local"], verify_files=["judge.py"])
        self.submit()
        mission = json.loads(self.files("jobs", "parser")["mission.json"])
        self.assertEqual((mission["timeout_ms"], mission["allow_resources"]), (1000, ["local"]))
        self.assertEqual(mission["verify_files"], [str(self.root / "judge.py")])

    def test_a_link_in_the_project_is_not_followed(self):
        (self.root / "secret").write_text("secret\n")
        (self.project / "parse.py").unlink()
        try:
            (self.project / "parse.py").symlink_to(self.root / "secret")
        except OSError:
            self.skipTest("this account may not make links")
        self.refused("parse.py", "link", call=self.submit)
        self.assertEqual(self.queue(), {})


WORKER = """
import json, sys
asked = json.load(sys.stdin)
name = asked["writable"][0]
edits = {name: asked["files"][name].replace("1", "2")}
print(json.dumps({"brief": "All jobs are verified.", "edits": edits}))
"""


@unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN for the real queue")
class RealQueue(Case):
    def test_a_plan_from_the_first_step_to_the_change(self):
        self.spool = Path(os.environ["SPOOL_BIN"]).resolve(strict=True)
        (self.root / "worker.py").write_text(WORKER)
        python = [sys.executable, "-I", "-B"]
        (self.root / "pool.json").write_text(json.dumps({
            "version": 1,
            "default": "solo",
            "groups": {"here": {"billing": "local", "slots": 2}},
            "resources": {"small": {
                "group": "here", "units": 1, "context_bytes": 8192,
                "command": [*python, str(self.root / "worker.py")]}},
            "actions": {"solo": {"writer": "small"}},
        }))
        check = "import sys; sys.exit(any('2' not in open(name).read() for name in sys.argv[1:]))"
        self.limits(LIMITS, checks={
            "parser": [*python, "-c", check, "parse.py"],
            "printer": [*python, "-c", check, "show.py"],
            "all": [*python, "-c", check, "parse.py", "show.py"],
        })
        self.plan([{**PARSER, "check": "parser"}, {**PRINTER, "check": "printer"}, PLAN[2]])
        work = [str(self.spool), "queue", "work", "--pool", str(self.root / "pool.json")]
        self.assertEqual(self.submit()["added"], ["big-parser", "big-printer"])
        self.assertEqual(self.submit()["added"], [])
        subprocess.run(work, check=True, capture_output=True, timeout=60)
        self.assertEqual(self.submit()["added"], ["big-together"])
        subprocess.run(work, check=True, capture_output=True, timeout=60)
        said = self.submit()
        self.assertEqual(said["status"], "verified")
        # Both changes together already passed, so the last job cost nothing.
        self.assertEqual(said["jobs"][2]["queue"], "already_passing")
        self.assertEqual(said["budget"]["spent"], 2)
        both = {**FILES, "parse.py": "parse = 2\n", "show.py": "show = 2\n"}
        self.assertEqual(self.files("result"), both)
        self.assertEqual({p.name: p.read_text() for p in self.project.iterdir()}, FILES)


if __name__ == "__main__":
    unittest.main()
