"""Offline fixtures only. No network, no real account, nothing outside a temp folder."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import shlex
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import pr_check_repairs as p

HEAD = "a" * 40
OLD = "b" * 40
THIRD = "c" * 40
FOURTH = "d" * 40

# What only looks is not written down. Without a file of its own a job is unknown.
SPOOL_SCRIPT = """import json, sys
if sys.argv[1:3] == ["queue", "status"]:
    try:
        state = open(f"{LOG}-{sys.argv[3]}").read()
    except OSError:
        sys.exit(2)
    print(json.dumps({"version": 1, "id": sys.argv[3], "status": state}))
    sys.exit(0)
entry = {"argv": sys.argv[1:], "stdin": sys.stdin.read()}
with open(LOG, "a") as f:
    f.write(json.dumps(entry) + "\\n")
rc = 0
try:
    rc = int(open(RC_FILE).read().strip() or "0")
except OSError:
    pass
print(json.dumps({"version": 1, "id": "ok", "duplicate": False}))
sys.exit(rc)
"""

# As the real one, it finds its sign-in below the owner's home and gives 30 checks unless asked for more.
GH_SCRIPT = """import json, os
if not os.environ.get("HOME"):
    sys.exit("To get started with GitHub CLI, please run:  gh auth login")
with open(LOG, "a") as f:
    f.write(json.dumps(sys.argv[1:]) + "\\n")
try:
    counts = json.loads(open(COUNTS).read())
except OSError:
    counts = {}
endpoint, _, query = sys.argv[-1].partition("?")
i = counts.get(endpoint, 0)
counts[endpoint] = i + 1
with open(COUNTS, "w") as f:
    f.write(json.dumps(counts))
responses = json.loads(open(RESPONSES).read())
resp = responses[endpoint]
if isinstance(resp, list):
    resp = resp[min(i, len(resp) - 1)]
if "check_runs" in resp:
    asked = dict(pair.split("=") for pair in query.split("&") if pair)
    size, page = int(asked.get("per_page", 30)), int(asked.get("page", 1))
    resp["check_runs"] = resp["check_runs"][size * (page - 1):size * page]
print(json.dumps(resp))
"""


def check_run(name, conclusion, head=HEAD, status="completed", **extra):
    run = {
        "name": name,
        "head_sha": head,
        "status": status,
        "conclusion": conclusion,
        "details_url": f"https://example.invalid/{name}",
    }
    run.update(extra)
    return run


class RepairTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.dir = Path(directory.name).resolve()
        self.repo = self.dir / "repo"
        self.repo.mkdir()
        self.writable = self.repo / "app.py"
        self.writable.write_text("print('hello')\n")
        self.check = self.repo / "check.py"
        self.check.write_text("import app\n")

        self.mission = self.dir / "mission.json"
        self.mission.write_text(json.dumps({
            "version": 1,
            "family": "app",
            "root": "repo",
            "goal": "Say hello.",
            "files": ["app.py", "check.py"],
            "writable": ["app.py"],
            "verify": ["python3", "check.py"],
            "verify_files": [str(self.check)],
            "budget": 2,
        }))
        self.hints = self.dir / "hints.json"
        self.write_hints({"build": "Rebuild the wheel before packing.", "lint": None})
        self.checks = self.dir / "checks.json"
        self.state = self.dir / "repairs.json"
        self.spool_log = self.dir / "spool.log"
        self.gh_log = self.dir / "gh.log"
        self.spool_rc = self.dir / "spool-rc"
        self.spool = self.dir / "spool"
        self.gh = self.dir / "gh"
        self.gh_responses = self.dir / "gh-responses.json"
        self.gh_counts = self.dir / "gh-counts.json"
        self.spool.write_text(
            f"#!{sys.executable}\n"
            f"LOG = {str(self.spool_log)!r}\n"
            f"RC_FILE = {str(self.spool_rc)!r}\n"
            + SPOOL_SCRIPT
        )
        self.gh.write_text(
            f"#!{sys.executable}\n"
            f"import sys\n"
            f"LOG = {str(self.gh_log)!r}\n"
            f"COUNTS = {str(self.gh_counts)!r}\n"
            f"RESPONSES = {str(self.gh_responses)!r}\n"
            + GH_SCRIPT
        )
        for tool in (self.spool, self.gh):
            tool.chmod(tool.stat().st_mode | stat.S_IXUSR)

    def write_hints(self, checks):
        self.hints.write_text(json.dumps({"version": 1, "checks": checks}))

    def write_checks(self, *checks, number=12, head=HEAD, state="open"):
        data = {"version": 1, "number": number, "head_sha": head, "checks": list(checks)}
        if state is not None:
            data["state"] = state
        self.checks.write_text(json.dumps(data))
        return self.checks

    def write_state(self, number, *repairs):
        self.state.write_text(json.dumps({
            "version": 1,
            "pull_requests": {str(number): list(repairs)},
        }))

    def repairs(self, number=12):
        data = json.loads(self.state.read_text())
        return data["pull_requests"].get(str(number), [])

    def calls(self):
        if not self.spool_log.exists():
            return []
        return [json.loads(line) for line in self.spool_log.read_text().splitlines()]

    def gh_calls(self):
        if not self.gh_log.exists():
            return []
        return [json.loads(line) for line in self.gh_log.read_text().splitlines()]

    def invoke(self, *args):
        out = io.StringIO()
        try:
            # Whoever starts this has a home, and the check of Spool that runs this test takes it away.
            with patch.dict(os.environ, HOME=str(self.dir)), contextlib.redirect_stdout(out):
                code = p.main(list(args))
        except p.Refused as error:
            return 2, {"version": 1, "refused": error.fields}, self.calls()
        return code, json.loads(out.getvalue()), self.calls()

    def args(self, *extra, submit=False):
        args = [
            "--checks", str(self.checks),
            "--job", "made-pr",
            "--mission", str(self.mission),
            "--hints", str(self.hints),
            "--spool", str(self.spool),
            *extra,
        ]
        if submit:
            args += ["--state", str(self.state), "--submit"]
        return args

    def test_two_failed_required_checks_make_one_repair_job(self):
        self.write_checks(
            check_run("build", "failure"),
            check_run("lint", "failure"),
            check_run("codecov", "failure"),  # the owner did not name it
        )
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual(code, 0)
        self.assertEqual(out["verdict"], "failing")
        self.assertEqual(out["failing"], ["build", "lint"])
        self.assertEqual(out["submission"], "made")
        self.assertEqual(len(calls), 1)
        argv = calls[0]["argv"]
        self.assertEqual(argv[:3], ["queue", "revise", "made-pr"])
        self.assertIn("--id", argv)
        rid = argv[argv.index("--id") + 1]
        self.assertEqual(rid, "pr-check-repair-12-" + HEAD[:12])
        text = json.loads(calls[0]["stdin"])["text"]
        self.assertEqual(text, out["draft"]["text"])
        self.assertIn("build: Rebuild the wheel before packing.", text)
        self.assertIn("lint: A required check failed.", text)
        self.assertNotIn("codecov", text)
        self.assertEqual(len(text.encode()), len(out["draft"]["text"].encode()))
        self.assertLessEqual(len(text.encode()), 2000)
        self.assertFalse(any(ord(c) < 32 and c not in "\n\t" for c in text))
        self.assertEqual(
            self.repairs(), [{"id": rid, "head": HEAD, "checks": ["build", "lint"]}]
        )

    def test_reading_the_same_checks_again_makes_none(self):
        runs = [check_run("build", "failure"), check_run("lint", "success")]
        self.write_checks(*runs)
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["submission"]), (0, "made"))
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["submission"]), (0, "already"))
        self.assertEqual(len(calls), 1)
        self.assertEqual(len(self.repairs()), 1)

    def test_a_check_of_an_older_commit_makes_none(self):
        self.write_checks(
            check_run("build", "failure", head=OLD),
            check_run("lint", "success"),
        )
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["verdict"]), (0, "waiting"))
        self.assertNotIn("draft", out)
        self.assertEqual(calls, [])
        self.assertFalse(self.state.exists())
        # A pass on the head beats a failure of an older commit.
        self.write_checks(
            check_run("build", "failure", head=OLD),
            check_run("build", "success"),
            check_run("lint", "success"),
        )
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["verdict"]), (0, "clean"))
        self.assertEqual(calls, [])

    def test_an_optional_fork_preview_failure_makes_none(self):
        self.write_checks(
            check_run("build", "success"),
            check_run("lint", "success"),
            check_run(
                "Vercel",
                "failure",
                output={"title": "Deployment failed", "summary": "Refused for a fork"},
            ),
        )
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["verdict"]), (0, "clean"))
        self.assertNotIn("draft", out)
        self.assertEqual(calls, [])
        # Even when the owner named it, a refused fork preview starts nothing.
        self.write_hints({"build": "hint", "lint": None, "Vercel": "Deploy it."})
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertNotEqual(out["verdict"], "failing")
        self.assertNotIn("draft", out)
        self.assertEqual(calls, [])

    def test_a_third_repair_makes_none(self):
        self.write_state(
            12,
            {"id": f"pr-check-repair-12-{OLD[:12]}", "head": OLD},
            {"id": f"pr-check-repair-12-{THIRD[:12]}", "head": THIRD},
        )
        self.write_checks(check_run("build", "failure", head=FOURTH), head=FOURTH)
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["verdict"]), (0, "failing"))
        self.assertEqual(out["submission"], "still_failing")
        self.assertEqual(calls, [])
        self.assertEqual(len(self.repairs()), 2)

    def test_a_second_repair_is_made_for_a_new_head(self):
        self.write_state(
            12, {"id": f"pr-check-repair-12-{OLD[:12]}", "head": OLD}
        )
        self.write_checks(check_run("build", "failure", head=THIRD), head=THIRD)
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["submission"]), (0, "made"))
        self.assertEqual(len(calls), 1)
        self.assertEqual(len(self.repairs()), 2)

    def test_the_second_repair_goes_on_from_the_first(self):
        first = f"pr-check-repair-12-{OLD[:12]}"
        self.write_checks(check_run("build", "failure", head=THIRD), head=THIRD)
        # One that failed or is not there any more has no change to go on from.
        for state, job in (("verified", first), ("failed", "made-pr"), (None, "made-pr")):
            with self.subTest(state):
                self.write_state(12, {"id": first, "head": OLD})
                self.spool_log.unlink(missing_ok=True)
                Path(f"{self.spool_log}-{first}").unlink(missing_ok=True)
                if state:
                    Path(f"{self.spool_log}-{first}").write_text(state)
                _, draft, _ = self.invoke(*self.args("--state", str(self.state)))
                code, out, calls = self.invoke(*self.args(submit=True))
                self.assertEqual((code, out["submission"]), (0, "made"))
                self.assertEqual([call["argv"][:3] for call in calls], [["queue", "revise", job]])
                self.assertEqual(out["draft"]["job"], job)
                self.assertEqual(draft["draft"], out["draft"])

    def test_the_check_and_writable_files_stay_as_they_were(self):
        watched = [self.mission, self.hints, self.checks, self.writable, self.check]
        self.write_checks(check_run("build", "failure"))
        before = {f: hashlib.sha256(f.read_bytes()).hexdigest() for f in watched}
        listing = sorted(f.name for f in self.repo.iterdir())
        code, out, _ = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["submission"]), (0, "made"))
        after = {f: hashlib.sha256(f.read_bytes()).hexdigest() for f in watched}
        self.assertEqual(before, after)
        self.assertEqual(listing, sorted(f.name for f in self.repo.iterdir()))

    def test_a_secret_in_a_log_is_absent_from_the_job(self):
        secret = "ghp_planted_secret_9d81"
        self.write_checks(
            check_run(
                "build",
                "failure",
                output={"title": "FAIL", "summary": f"leaked {secret} here"},
            )
        )
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["submission"]), (0, "made"))
        self.assertEqual(len(calls), 1)
        self.assertNotIn(secret, json.dumps(out))
        self.assertNotIn(secret, calls[0]["stdin"])
        self.assertNotIn(secret, json.dumps(calls[0]["argv"]))

    def test_without_submit_it_only_prints_the_draft(self):
        self.write_checks(check_run("build", "failure"))
        code, out, calls = self.invoke(*self.args())
        self.assertEqual(code, 0)
        self.assertEqual(out["verdict"], "failing")
        self.assertIn("Rebuild the wheel", out["draft"]["text"])
        self.assertNotIn("submission", out)
        self.assertEqual(calls, [])
        self.assertFalse(self.state.exists())

    def test_the_command_below_the_draft_hands_it_in(self):
        self.write_checks(check_run("build", "failure"))
        words = [sys.executable, p.__file__, *self.args()]
        env = {**os.environ, "HOME": str(self.dir)}
        seen = subprocess.run(words, env=env, cwd=self.dir, capture_output=True, text=True, timeout=30)
        self.assertEqual(seen.returncode, 0, seen.stderr)
        self.assertFalse(self.state.exists())
        below = shlex.split(seen.stderr.splitlines()[-1])
        self.assertEqual(below, ["python3", *words[1:], "--state", "repairs.json", "--submit"])
        sent = subprocess.run([words[0], *below[1:]], env=env, cwd=self.dir, capture_output=True,
                              text=True, timeout=30)
        self.assertEqual(sent.returncode, 0, sent.stdout)
        self.assertEqual(len(self.repairs()), 1)
        # It is handed in now, so there is no command left to give.
        again = subprocess.run([*words, "--state", "repairs.json"], env=env, cwd=self.dir,
                               capture_output=True, text=True, timeout=30)
        self.assertEqual((again.returncode, again.stderr), (0, ""))

    def test_missing_pending_or_skipped_never_count_as_a_pass(self):
        self.write_hints({"build": "hint", "lint": None, "fmt": "hint", "e2e": "hint"})
        self.write_checks(
            check_run("build", None, status="in_progress"),
            check_run("lint", "skipped"),
            check_run("fmt", None, status="queued"),
            check_run("unrelated", "success"),
        )
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["verdict"]), (0, "waiting"))
        self.assertEqual(out["required"]["build"], "pending")
        self.assertEqual(out["required"]["lint"], "skipped")
        self.assertEqual(out["required"]["fmt"], "pending")
        self.assertEqual(out["required"]["e2e"], "missing")
        self.assertNotIn("draft", out)
        self.assertEqual(calls, [])

    def test_a_changed_commit_hands_nothing_in(self):
        self.write_checks(check_run("build", "failure"))
        with patch.object(p, "fresh_head", return_value=OLD):
            code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["submission"]), (0, "head_changed"))
        self.assertEqual(calls, [])
        self.assertFalse(self.state.exists())

    def test_a_failed_submission_makes_no_repair(self):
        self.spool_rc.write_text("1")
        self.write_checks(check_run("build", "failure"))
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual((code, out["submission"]), (1, "failed"))
        self.assertEqual(len(calls), 1)
        self.assertFalse(self.state.exists())

    def test_fetch_reads_the_check_runs_through_gh_api(self):
        self.gh_responses.write_text(json.dumps({
            f"repos/o/r/pulls/12": [{"state": "open", "head": {"sha": HEAD}}],
            f"repos/o/r/commits/{HEAD}/check-runs": {
                "total_count": 1,
                "check_runs": [check_run("build", "failure")],
            },
        }))
        code, out, calls = self.invoke(
            "--fetch", "--repo", "o/r", "--pr", "12",
            "--job", "made-pr",
            "--mission", str(self.mission),
            "--hints", str(self.hints),
            "--spool", str(self.spool),
            "--gh", str(self.gh),
            "--state", str(self.state),
            "--submit",
        )
        self.assertEqual((code, out["submission"]), (0, "made"))
        self.assertEqual(len(calls), 1)
        endpoints = [c[-1].partition("?")[0] for c in self.gh_calls()]
        self.assertEqual(
            endpoints,
            [
                "repos/o/r/pulls/12",
                f"repos/o/r/commits/{HEAD}/check-runs",
                "repos/o/r/pulls/12",
            ],
        )

    def test_fetch_finds_both_programs_like_a_terminal_and_reads_every_check(self):
        for many, asked in ((30, 1), (130, 2), (200, 3)):
            with self.subTest(many):
                self.gh_log.unlink(missing_ok=True)
                others = [check_run(f"other-{n}", "success") for n in range(many - 1)]
                self.gh_responses.write_text(json.dumps({
                    "repos/o/r/pulls/12": {"state": "open", "head": {"sha": HEAD}},
                    f"repos/o/r/commits/{HEAD}/check-runs": {"check_runs": [*others, check_run("build", "failure")]},
                }))
                self.state.unlink(missing_ok=True)
                with patch.dict(os.environ, HOME=str(self.dir), PATH=f"{self.dir}{os.pathsep}{os.environ['PATH']}"):
                    code, out, _ = self.invoke(
                        "--fetch", "--repo", "o/r", "--pr", "12", "--job", "made-pr", "--mission", str(self.mission),
                        "--hints", str(self.hints), "--state", str(self.state), "--submit")
                self.assertEqual((code, out["failing"], out["submission"]), (0, ["build"], "made"))
                self.assertEqual(sum("check-runs" in call[-1] for call in self.gh_calls()), asked)

    def test_fetch_hands_nothing_in_when_the_commit_changed(self):
        self.gh_responses.write_text(json.dumps({
            "repos/o/r/pulls/12": [
                {"state": "open", "head": {"sha": HEAD}},
                {"state": "open", "head": {"sha": THIRD}},
            ],
            f"repos/o/r/commits/{HEAD}/check-runs": {
                "check_runs": [check_run("build", "failure")],
            },
        }))
        code, out, calls = self.invoke(
            "--fetch", "--repo", "o/r", "--pr", "12",
            "--job", "made-pr",
            "--mission", str(self.mission),
            "--hints", str(self.hints),
            "--spool", str(self.spool),
            "--gh", str(self.gh),
            "--state", str(self.state),
            "--submit",
        )
        self.assertEqual((code, out["submission"]), (0, "head_changed"))
        self.assertEqual(calls, [])
        self.assertFalse(self.state.exists())

    def test_a_closed_pull_request_is_refused(self):
        self.write_checks(check_run("build", "failure"), state="closed")
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual(code, 2)
        self.assertEqual(out["refused"]["reason"], "not_open")
        self.assertEqual(calls, [])

    def test_invalid_options_are_refused(self):
        self.write_checks(check_run("build", "failure"))
        # --submit without --state cannot count the repairs of a request.
        code, out, _ = self.invoke(
            "--checks", str(self.checks), "--job", "made-pr",
            "--mission", str(self.mission), "--hints", str(self.hints), "--submit",
        )
        self.assertEqual((code, out["refused"]["reason"]), (2, "no_state"))
        self.assertIn("add --state FILE", out["refused"]["action"])
        code, out, _ = self.invoke(
            "--fetch", "--job", "made-pr",
            "--mission", str(self.mission), "--hints", str(self.hints),
        )
        self.assertEqual((code, out["refused"]["reason"]), (2, "invalid_options"))
        code, out, _ = self.invoke(
            "--checks", str(self.checks), "--job", "BAD JOB",
            "--mission", str(self.mission), "--hints", str(self.hints),
        )
        self.assertEqual((code, out["refused"]["reason"]), (2, "invalid_options"))

    def test_the_draft_id_is_stable(self):
        self.write_checks(check_run("build", "failure"))
        _, first, _ = self.invoke(*self.args())
        _, second, _ = self.invoke(*self.args())
        self.assertEqual(first["draft"]["id"], second["draft"]["id"])
        self.write_checks(check_run("build", "failure", head=THIRD), head=THIRD)
        _, third, _ = self.invoke(*self.args())
        self.assertNotEqual(first["draft"]["id"], third["draft"]["id"])

    def test_classify(self):
        runs = [check_run("build", "cancelled"), check_run("build", "failure")]
        self.assertEqual(p.classify(runs, "build", HEAD), "fail")
        self.assertEqual(p.classify(runs, "build", OLD), "missing")
        self.assertEqual(p.classify([check_run("build", "cancelled")], "build", HEAD), "fail")
        self.assertEqual(
            p.classify(
                [check_run("build", "cancelled"), check_run("build", "success")],
                "build",
                HEAD,
            ),
            "pending",
        )
        self.assertEqual(p.classify([check_run("build", "neutral")], "build", HEAD), "pass")

    def test_status_contexts_are_read_too(self):
        self.write_checks(
            {"context": "build", "state": "FAILURE"},
            {"context": "lint", "state": "SUCCESS"},
        )
        code, out, _ = self.invoke(*self.args())
        self.assertEqual(out["verdict"], "failing")
        self.assertEqual(out["failing"], ["build"])

    def test_a_missing_input_is_refused(self):
        self.write_checks(check_run("build", "failure"))
        self.checks.unlink()
        code, out, calls = self.invoke(*self.args(submit=True))
        self.assertEqual(code, 2)
        self.assertEqual(out["refused"]["reason"], "missing")
        self.assertEqual(calls, [])


if __name__ == "__main__":
    unittest.main()
