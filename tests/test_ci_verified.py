"""Tests for the Verified workflow failure-report formatter and Windows report helpers."""

import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock
import urllib.error

TESTS_DIR = Path(__file__).resolve().parent
if str(TESTS_DIR) not in sys.path:
    sys.path.insert(0, str(TESTS_DIR))

import ci_verified  # noqa: E402
import windows  # noqa: E402


class FakeResponse:
    def __init__(self, payload):
        self._data = json.dumps(payload).encode("utf-8")

    def read(self):
        return self._data

    def __enter__(self):
        return self

    def __exit__(self, *args):
        return False


class VerifiedCommentTests(unittest.TestCase):
    def test_formats_failed_first_lines_and_exact_rerun_commands(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "check-report-Linux 2.json").write_text(json.dumps({
                "version": 1,
                "status": "failed",
                "failed": [
                    {
                        "id": "engine/checks",
                        "first": "test checks::fast ... FAILED\nassertion left == right",
                        "end": "second try output",
                    },
                    {
                        "id": "ui: first",
                        "first": None,
                        "end": "error: build failed",
                    },
                ],
            }), encoding="utf-8")

            win = root / "check-report-Windows 1"
            win.mkdir()
            (win / "check-report.json").write_text(json.dumps({
                "version": 1,
                "status": "failed",
                "job": "Windows 1",
                "failed": [
                    {
                        "id": "adapters/windows",
                        "first": "FAIL: test_path_join",
                        "command": "python -B -m unittest discover -s adapters -p test_windows.py",
                    }
                ],
            }), encoding="utf-8")

            reports = ci_verified.load_reports(root)
            body = ci_verified.format_comment(
                reports,
                sha="abcdef1234567890",
                run_url="https://github.com/ashlrai/spool/actions/runs/99",
            )

        self.assertIn(ci_verified.MARKER, body)
        self.assertIn("abcdef12", body)
        self.assertIn("./target/debug/spool check --only engine/checks", body)
        self.assertIn("test checks::fast ... FAILED", body)
        self.assertNotIn("second try output", body)
        # Build step with spaces is shell-quoted and falls back to end when first is null.
        self.assertIn("./target/debug/spool check --only 'ui: first'", body)
        self.assertIn("error: build failed", body)
        # Windows check uses its exact command.
        self.assertIn("python -B -m unittest discover -s adapters -p test_windows.py", body)
        self.assertIn("FAIL: test_path_join", body)

    def test_lists_failed_jobs_that_produced_no_check_report(self):
        body = ci_verified.format_comment(
            [],
            sha="1234567890abcdef",
            run_url="https://github.com/ashlrai/spool/actions/runs/42",
            failed_jobs=[
                {"name": "Linux 3", "conclusion": "failure", "html_url": "https://github.com/ashlrai/spool/actions/runs/42/job/7"},
                {"name": "Verified", "conclusion": "failure", "html_url": "https://github.com/ashlrai/spool/actions/runs/42/job/8"},
            ],
        )
        self.assertIn("Failed jobs without a check report", body)
        self.assertIn("**Linux 3** (failure)", body)
        self.assertNotIn("Verified", body)

    def test_fallback_mentions_needs_results_when_no_reports_or_jobs(self):
        body = ci_verified.format_comment(
            [],
            sha="1234567890abcdef",
            run_url="https://github.com/ashlrai/spool/actions/runs/42",
            needs_results={"check": "cancelled", "windows": "success"},
        )
        self.assertIn("**check**: cancelled", body)
        self.assertNotIn("**windows**:", body)

    def test_upsert_updates_existing_marker_comment_instead_of_duplicating(self):
        calls = []

        def opener(req, timeout=20):
            calls.append((req.get_method(), req.full_url, req.data))
            if req.get_method() == "GET":
                return FakeResponse([{"id": 555, "body": f"{ci_verified.MARKER}\nold"}])
            return FakeResponse({"id": 555})

        ok = ci_verified.upsert_pr_comment("ashlrai/spool", "123", f"{ci_verified.MARKER}\nnew", "tok", opener=opener)
        self.assertTrue(ok)
        self.assertEqual([c[0] for c in calls], ["GET", "PATCH"])
        self.assertTrue(calls[1][1].endswith("/issues/comments/555"))

    def test_upsert_handles_fork_pr_forbidden_without_crashing(self):
        def opener(req, timeout=20):
            if req.get_method() == "GET":
                return FakeResponse([])
            raise urllib.error.HTTPError(req.full_url, 403, "Forbidden", {}, io.BytesIO(b""))

        ok = ci_verified.upsert_pr_comment("ashlrai/spool", "123", "body", "tok", opener=opener)
        self.assertFalse(ok)

    def test_the_queue_merges_only_a_commit_that_passed_by_itself(self):
        def run(*answers):
            left, asked, waits = list(answers), [], []

            def opener(req, timeout=20):
                asked.append(req.full_url)
                answer = left.pop(0)
                if isinstance(answer, Exception):
                    raise answer
                return FakeResponse({"check_runs": answer})

            return ci_verified.alone("ashlrai/spool", "abc", "tok", opener=opener, sleep=waits.append), asked, waits

        def ended(how, at=1):
            return {"id": at, "status": "completed", "conclusion": how}

        runs = {"id": 2, "status": "in_progress", "conclusion": None}
        end, asked, waits = run([ended("success")])
        self.assertEqual((end, waits), ("success", []))
        self.assertIn("/commits/abc/check-runs?check_name=Verified", asked[0])
        # GitHub knows nothing of it yet, then it runs, and once there is no answer.
        end, _, waits = run([], [runs], urllib.error.URLError("gone"), [ended("success", 2)])
        self.assertEqual((end, len(waits)), ("success", 3))
        # The newest one counts.
        self.assertEqual(run([ended("failure", 2), ended("success")])[0], "failure")
        self.assertEqual(run([runs, ended("success")], [ended("cancelled", 2)])[0], "cancelled")
        end, _, waits = run(*[[runs]] * 99)
        self.assertEqual((end, sum(waits)), ("", 600))

        text = (TESTS_DIR.parent / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        verified = text[text.index("\n  verified:"):]
        self.assertIn('ci_verified.py --alone "$(git rev-parse HEAD^2)"', verified)
        self.assertIn("checks: read", verified)

    def test_one_issue_is_open_while_main_is_red(self):
        def run(results, known):
            calls = []

            def opener(req, timeout=20):
                calls.append((req.get_method(), req.full_url.rpartition("/")[2], json.loads(req.data or b"{}")))
                return FakeResponse(known)

            body = f"{ci_verified.MARKER}\nengine/sandbox failed"
            ci_verified.tell_main("ashlrai/spool", body, set(results), "tok", opener=opener)
            return [(method, where, sent.get("state"), sent.get("labels")) for method, where, sent in calls[1:]]

        mine = {"number": 7, "body": ci_verified.MARKER, "labels": [{"name": "agent ready"}, {"name": "bug"}]}
        other = {"number": 6, "body": None}
        both = ["agent ready", "for the factory"]
        self.assertEqual(run(["success", "failure"], [other]), [("POST", "issues", None, both)])
        # An issue that is already open keeps the labels it had.
        self.assertEqual(run(["success", "failure"], [other, mine]), [("PATCH", "7", None, None)])
        self.assertEqual(run(["success"], [other, mine]), [("PATCH", "7", "closed", None)])
        self.assertEqual(run(["success"], [other]), [])
        # What the merge queue has already run is skipped on `main`.
        self.assertEqual(run(["success", "skipped"], [mine]), [("PATCH", "7", "closed", None)])
        # A run that somebody stopped says nothing about `main`.
        self.assertEqual(run(["success", "cancelled"], [mine]), [])

    def test_a_green_push_does_not_close_what_the_daily_run_found(self):
        # Every day one of the four Macs failed, and the next push closed the issue about it.
        issues = []

        def request(url, token, *, method="GET", payload=None, opener=None):
            if method == "POST":
                issues.append({"number": len(issues) + 1, "state": "open", **payload})
            elif method == "PATCH":
                issues[int(url.rpartition("/")[2]) - 1].update(payload)
            return [issue for issue in issues if issue["state"] == "open"]

        def run(event, results, number=1, attempt=1, workflow="ashlrai/spool/.github/workflows/ci.yml@refs/heads/main"):
            needs = {name: {"result": result} for name, result in results.items()}
            env = {"GITHUB_EVENT_NAME": event, "GITHUB_REPOSITORY": "ashlrai/spool", "GITHUB_RUN_ID": "1",
                   "GITHUB_SHA": "a" * 40, "GITHUB_TOKEN": "tok", "NEEDS": json.dumps(needs),
                   "GITHUB_WORKFLOW_REF": workflow, "GITHUB_RUN_NUMBER": str(number),
                   "GITHUB_RUN_ATTEMPT": str(attempt)}
            with mock.patch.dict(os.environ, env, clear=True), \
                    mock.patch.object(ci_verified, "_request", request), \
                    mock.patch.object(ci_verified, "fetch_failed_jobs", lambda *_: []):
                ci_verified.main([])
            return [(issue["title"], issue["state"]) for issue in issues]

        daily = "Repair the daily check of main on a Mac"
        failed = {"mac": "success", "mac_daily": "failure", "linux": "skipped"}
        passed = {"mac": "success", "mac_daily": "success", "linux": "skipped"}
        opened = [(daily, "open"), ("Repair main", "open")]
        self.assertEqual(run("schedule", failed, 4), [(daily, "open")])
        self.assertEqual(run("push", {"linux": "success"}), [(daily, "open")])
        self.assertEqual(run("push", {"linux": "failure"}), opened)
        before = issues[0].copy()
        # Earlier reruns never replace or close a newer daily failure.
        self.assertEqual(run("schedule", failed, 3, 99), opened)
        self.assertEqual(run("schedule", passed, 3, 99), opened)
        self.assertEqual(issues[0], before)
        for missing in ({"mac": "success"}, {"mac": "success", "mac_daily": "skipped"},
                        {"mac": "skipped", "mac_daily": "success"},
                        {"mac": "success", "mac_daily": "cancelled"}):
            self.assertEqual(run("schedule", missing, 5), opened)
        self.assertEqual(run("schedule", passed, 0), opened)
        self.assertEqual(run("schedule", passed, 5, workflow="other"), opened)
        # A later attempt of the same daily run can clear that run's failure.
        self.assertEqual(run("schedule", passed, 4, 2), [(daily, "closed"), ("Repair main", "open")])
        self.assertEqual(run("push", {"linux": "success"}), [(daily, "closed"), ("Repair main", "closed")])
        # A new day's failure, then a newer day's pass.
        self.assertEqual(run("schedule", failed, 6)[-1], (daily, "open"))
        self.assertEqual(run("schedule", passed, 7)[-1], (daily, "closed"))

    def test_daily_issue_with_unknown_order_is_left_for_review(self):
        calls = []

        def opener(req, timeout=20):
            calls.append(req.get_method())
            return FakeResponse([{"number": 5, "body": ci_verified.DAILY}])

        for results in ({"success"}, {"failure"}):
            calls.clear()
            ci_verified.tell_main("ashlrai/spool", ci_verified.MARKER, results, "tok", (3, 1), opener=opener)
            self.assertEqual(calls, ["GET"])

    def test_a_failure_in_the_merge_queue_is_told_on_the_request(self):
        self.assertEqual(ci_verified.queued("refs/heads/gh-readonly-queue/main/pr-123-0a1b2c"), "123")
        self.assertEqual(ci_verified.queued("refs/heads/main"), "")

    def test_windows_helpers_extract_failure_and_exact_command(self):
        excerpt = windows.failure_excerpt("compiling...\nrunning 2 tests\nFAIL: test_alpha\ndetails")
        self.assertTrue(excerpt.startswith("FAIL: test_alpha"))
        self.assertEqual(
            windows.display_command("adapters/windows", ([sys.executable, "-m", "unittest", "test_windows"], "adapters")),
            "python -B -m unittest discover -s adapters -p test_windows.py",
        )
        self.assertEqual(
            windows.display_command("community", ([sys.executable, "-B", "tests/rust.py", "run", "community"], ".")),
            "python -B tests/rust.py run community",
        )


if __name__ == "__main__":
    unittest.main()
