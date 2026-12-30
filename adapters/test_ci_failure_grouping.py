"""Exercise the grouping command with synthetic runs and repair jobs."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("ci_failure_grouping.py")
SCOPE = {"user_id": "u1", "repository": "org/repo"}


def failure(ident, at=10, **changes):
    return {
        **SCOPE, "id": ident, "run_at": at, "check": "build", "exit_code": 1,
        "error_lines": ["missing file"], **changes,
    }


def payload(*failures, existing=(), ignore_prefixes=()):
    return json.dumps(dict(failures=failures, existing=existing,
                           ignore_prefixes=ignore_prefixes)).encode()


def run(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT)], cwd=folder,
            input=raw, capture_output=True, timeout=10,
        )


class FailureGroupingTests(unittest.TestCase):
    def plan(self, *failures, **options):
        result = run(payload(*failures, **options))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_timing_and_noise_vary_but_repairs_and_ids_follow_run_time(self):
        rows = [
            failure("a", 30, error_lines=["  trace: retry", " missing 12ms file "]),
            failure("b", 20, check="lint"),
            failure("c", 10, error_lines=["missing 3.5s file", ""]),
            failure("d", 10, error_lines=["missing file 120s", "trace: done"]),
        ]
        plan = self.plan(*rows, ignore_prefixes=["debug", "trace:"])
        self.assertEqual(plan, self.plan(*reversed(rows), ignore_prefixes=["trace:"]))
        first, second = plan["repairs"]
        digest = hashlib.sha256(b'["build",1,["missing file"]]').hexdigest()
        self.assertEqual(first, {**SCOPE, "fingerprint": digest, "failure_ids": ["c", "d", "a"]})
        self.assertEqual(second["failure_ids"], ["b"])
        self.assertEqual(plan["attachments"], [])

    def test_identical_failures_stay_in_their_user_and_repository(self):
        repairs = self.plan(
            failure("a", 1), failure("a", 2, user_id="u2"),
            failure("a", 3, repository="org/other"),
        )["repairs"]
        self.assertEqual([(r["user_id"], r["repository"], r["failure_ids"]) for r in repairs],
                         [("u1", "org/repo", ["a"]), ("u2", "org/repo", ["a"]),
                          ("u1", "org/other", ["a"])])
        self.assertEqual(len({r["fingerprint"] for r in repairs}), 1)

    def test_only_an_unfinished_job_in_the_same_scope_absorbs_runs(self):
        repair, = self.plan(failure("old"))["repairs"]
        job = {**SCOPE, "fingerprint": repair["fingerprint"], "id": "j1", "finished": False}
        rows = [failure("later", 20), failure("first", error_lines=["missing file 3.5s"])]
        others = [dict(job, user_id="u2"), dict(job, repository="org/other"),
                  dict(job, id="j2", finished=True)]
        self.assertEqual(self.plan(*rows, existing=others), self.plan(*rows))
        plan = self.plan(*rows, failure("different", exit_code=2), existing=[job, *others])
        self.assertEqual(plan["attachments"], [
            {**SCOPE, "job_id": "j1", "failure_ids": ["first", "later"]},
        ])
        self.assertEqual([r["failure_ids"] for r in plan["repairs"]], [["different"]])

    def test_multiple_matches_choose_one_job_independent_of_input_order(self):
        repair, = self.plan(failure("old"))["repairs"]
        jobs = [dict(repair, id=ident, finished=False) for ident in ("j2", "j1")]
        plan = self.plan(failure("new"), existing=jobs)
        self.assertEqual(plan, self.plan(failure("new"), existing=jobs[::-1]))
        self.assertEqual(plan, {"repairs": [], "attachments": [
            {**SCOPE, "job_id": "j1", "failure_ids": ["new"]},
        ]})

    def test_no_details_cannot_join_another_failure_or_its_repair(self):
        old, = self.plan(failure("old", error_lines=[]))["repairs"]
        plan = self.plan(
            failure("a", error_lines=[]), failure("b", error_lines=[" ", "12ms", " log: retry"]),
            failure("c", error_lines=["3.5s 120s"]), ignore_prefixes=["log:"],
            existing=[dict(old, id="j1", finished=False)],
        )
        self.assertEqual([r["failure_ids"] for r in plan["repairs"]], [["a"], ["b"], ["c"]])
        self.assertEqual(plan["attachments"], [])

    def test_check_exit_code_line_boundaries_and_embedded_digits_matter(self):
        repairs = self.plan(
            failure("a"), failure("b", check="lint"), failure("c", exit_code=2),
            failure("d", error_lines=["missing", "file"]),
            failure("e", error_lines=["missing file12ms"]),
            failure("f", error_lines=["missing file12msExtra"]),
            failure("g", error_lines=["missing file1.2s"]),
            failure("h", error_lines=["missing file1.3s"]),
        )["repairs"]
        self.assertEqual(len({r["fingerprint"] for r in repairs}), 8)

    def test_empty_batch(self):
        self.assertEqual(self.plan(), {"repairs": [], "attachments": []})

    def test_malformed_input_never_emits_a_partial_plan(self):
        good = failure("a")
        for raw in (
            b"{", b"[]", b"{}", b"\xff", b'{"failures":[],' + payload()[1:],
            payload(good, good), payload(good, None),
            payload(good, failure("b", run_at=-1)),
            payload(good, failure("b", run_at=float("nan"))),
            payload(good, failure("b", exit_code=True)),
            payload(good, failure("b", error_lines="missing file")),
            payload(good, failure("b", error_lines=[None])),
            payload(good, failure("b", user_id=" ")),
            payload(good, ignore_prefixes=[42]),
            payload(good, existing=[{**SCOPE, "id": "j", "fingerprint": "x", "finished": 0}]),
        ):
            with self.subTest(raw=raw):
                result = run(raw)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"Invalid", result.stderr)
                self.assertNotIn(b"Traceback", result.stderr)
