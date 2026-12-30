"""Check the outcome report with made-up pull requests."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("outcome_credit.py")


def pr(key, **changes):
    return {"id": key, "merged_at": 1000, "checks_passed": True, "reverted_at": None,
            **changes}


def command(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", PROGRAM], cwd=folder,
                              input=raw, capture_output=True, timeout=10)


class OutcomeCreditTests(unittest.TestCase):
    def report(self, rows, **options):
        data = {"now": 700_000, "price": 5, "monthly_cap": 50,
                "pull_requests": rows, **options}
        result = command(json.dumps(data).encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        report = json.loads(result.stdout)
        self.assertIs(report["charged"], False)
        self.assertIs(report["billing"]["outcome"], False)
        return report

    def test_checked_merge_counts_once_without_charging(self):
        report = self.report([pr(7), pr(7)], now=1000)
        self.assertEqual(report["verified_outcome"], 1)
        self.assertEqual(report["credit_owed"], 0)
        self.assertEqual(report["outcomes"], [
            {"id": 7, "counted": True, "over_cap": False, "credit_owed": 0},
        ])

    def test_early_revert_uncounts_but_only_prior_billing_earns_credit(self):
        billed = pr(1, reverted_at=1060, billed=True)
        report = self.report([billed, billed, pr(2, reverted_at=1060)])
        self.assertEqual(report["verified_outcome"], 0)
        self.assertEqual(report["credit_owed"], 5)
        self.assertEqual(report["outcomes"], [
            {"id": 1, "counted": False, "over_cap": False, "credit_owed": 5},
            {"id": 2, "counted": False, "over_cap": False, "credit_owed": 0},
        ])

    def test_revert_deadline_is_inclusive(self):
        report = self.report([pr(1, reverted_at=1000 + 604_800, billed=True),
                              pr(2, reverted_at=1000 + 604_801, billed=True)])
        self.assertEqual(report["verified_outcome"], 1)
        self.assertEqual(report["credit_owed"], 5)
        self.assertEqual([r["counted"] for r in report["outcomes"]], [False, True])

    def test_failed_checks_and_unmerged_requests_never_count_or_earn_credit(self):
        report = self.report([pr(1, checks_passed=False, said="passed"),
                              pr(2, checks_passed=False, billed=True, reverted_at=1001),
                              pr(3, merged_at=None, said="merged")])
        self.assertEqual(report["verified_outcome"], 0)
        self.assertEqual(report["credit_owed"], 0)
        self.assertFalse(any(r["counted"] for r in report["outcomes"]))

    def test_cap_applies_in_merge_order_and_resets_at_the_next_utc_month(self):
        february = 31 * 86_400
        rows = [pr("late", merged_at=february - 1), pr("first"),
                pr("new", merged_at=february), pr("undone", merged_at=0, reverted_at=1)]
        report = self.report(rows, now=february, monthly_cap=9)
        self.assertEqual(report["verified_outcome"], 3)
        self.assertEqual({r["id"]: r["over_cap"] for r in report["outcomes"]},
                         {"late": True, "first": False, "new": False, "undone": False})


if __name__ == "__main__":
    unittest.main()
