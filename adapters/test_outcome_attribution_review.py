"""Review shadow outcomes with made-up jobs, commits and a pricing catalog."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("outcome_attribution_review.py")

PRICING = {
    "plans": [
        {"id": "pro", "billing": {"plan": True, "usage": True, "outcome": False}},
        {"id": "payg", "billing": {"plan": False, "usage": True, "outcome": False}},
    ]
}


def outcome(job_id="j1", pull_request=7, **changes):
    return {
        "job_id": job_id,
        "repository": "org/repo",
        "pull_request": pull_request,
        "changed_files": ["src/lib.py"],
        "additions": 4,
        "deletions": 1,
        "whitespace_only": False,
        "generated_only": False,
        "commits": ["aaa111"],
        "merged": True,
        **changes,
    }


def ledger(job_id="j1", commits=None):
    return {"job_id": job_id, "commits": ["aaa111"] if commits is None else commits}


def request(outcomes, entries=None, plan="pro", pricing=None):
    return {
        "pricing": PRICING if pricing is None else pricing,
        "plan": plan,
        "outcomes": outcomes,
        "ledger": [ledger()] if entries is None else entries,
    }


def command(data):
    raw = data if isinstance(data, bytes) else json.dumps(data).encode()
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(PROGRAM)],
            cwd=folder, input=raw, capture_output=True, timeout=10,
        )


class OutcomeAttributionReviewTests(unittest.TestCase):
    def review(self, outcomes, entries=None, **options):
        result = command(request(outcomes, entries, **options))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        report = json.loads(result.stdout)
        self.assertIs(report["charged"], False)
        self.assertEqual(report["charges"], [])
        return report

    def test_merged_outcome_with_matching_ledger_commit_is_a_candidate(self):
        report = self.review([outcome()])
        self.assertEqual(len(report["candidates"]), 1)
        candidate = report["candidates"][0]
        self.assertEqual(candidate["job_id"], "j1")
        self.assertEqual(candidate["pull_request"], 7)
        self.assertEqual(candidate["commits"], ["aaa111"])
        self.assertEqual(report["flagged"], [])
        self.assertIs(report["billing"]["outcome"], False)

    def test_manually_authored_pull_request_is_unattributed(self):
        handmade = outcome(commits=["fff999"], success=True, said="merged")
        report = self.review([handmade], [ledger(commits=["aaa111"])])
        self.assertEqual(report["candidates"], [])
        self.assertEqual(len(report["flagged"]), 1)
        self.assertEqual(report["flagged"][0]["pull_request"], 7)
        self.assertIn("unattributed", report["flagged"][0]["reasons"])
        self.assertIs(report["charged"], False)

    def test_several_pull_requests_for_one_job_produce_one_candidate(self):
        first = outcome(pull_request=3, commits=["aaa111"])
        later = outcome(pull_request=9, commits=["bbb222"])
        report = self.review(
            [later, first],
            [ledger(commits=["aaa111", "bbb222"])],
        )
        self.assertEqual(len(report["candidates"]), 1)
        self.assertEqual(report["candidates"][0]["pull_request"], 3)
        self.assertEqual(len(report["flagged"]), 1)
        self.assertEqual(report["flagged"][0]["pull_request"], 9)
        self.assertIn("duplicate", report["flagged"][0]["reasons"])
        again = self.review(
            [first, later],
            [ledger(commits=["aaa111", "bbb222"])],
        )
        self.assertEqual(again, report)

    def test_empty_change_is_flagged_and_no_charge_is_created(self):
        empty = outcome(changed_files=[], additions=0, deletions=0)
        whitespace = outcome(pull_request=8, whitespace_only=True)
        generated = outcome(pull_request=9, generated_only=True)
        report = self.review(
            [empty, whitespace, generated],
            [ledger()],
        )
        self.assertEqual(report["candidates"], [])
        reasons = {row["pull_request"]: row["reasons"] for row in report["flagged"]}
        self.assertEqual(reasons[7], ["empty"])
        self.assertEqual(reasons[8], ["empty"])
        self.assertEqual(reasons[9], ["empty"])
        self.assertIs(report["charged"], False)
        self.assertEqual(report["charges"], [])
        self.assertIs(report["billing"]["outcome"], False)

    def test_malformed_input_exits_2_and_writes_no_stdout(self):
        good = request([outcome()])
        conflict = request([outcome(), outcome(job_id="j1", pull_request=7, additions=9)])
        unknown = request([outcome()], plan="missing")
        for data in (b"{", b"[]", b"\xff", b"{}", conflict, unknown,
                     request([outcome(whitespace_only="no")]),
                     request([outcome(changed_files=-1)]),
                     request([outcome(merged="yes")]),
                     {**good, "outcomes": "no"}):
            with self.subTest(data=data):
                result = command(data)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertTrue(result.stderr)
                self.assertNotIn(b"Traceback", result.stderr)

    def test_agent_success_claim_does_not_replace_a_ledger_commit(self):
        claimed = outcome(commits=["ccc333"], success=True)
        report = self.review([claimed], [ledger(commits=["aaa111"])])
        self.assertEqual(report["candidates"], [])
        self.assertIn("unattributed", report["flagged"][0]["reasons"])

    def test_plan_billing_outcome_is_reported_without_creating_charges(self):
        pricing = {
            "plans": [
                {"id": "pro", "billing": {"plan": True, "usage": True, "outcome": True}},
            ]
        }
        report = self.review([outcome()], pricing=pricing)
        self.assertIs(report["billing"]["outcome"], True)
        self.assertIs(report["charged"], False)
        self.assertEqual(report["charges"], [])
        self.assertEqual(len(report["candidates"]), 1)


if __name__ == "__main__":
    unittest.main()
