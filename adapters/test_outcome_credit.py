"""Check the outcome report with made-up pull requests."""

from decimal import Decimal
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
        report = json.loads(result.stdout, parse_float=Decimal)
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

    def test_only_events_through_now_and_inside_the_custom_window_apply(self):
        rows = [pr(1, reverted_at=1060, billed=True), pr(2, merged_at=1061)]
        before = self.report(rows, now=1059, revert_window_seconds=60)
        self.assertEqual([r["counted"] for r in before["outcomes"]], [True, False])
        self.assertEqual(before["credit_owed"], 0)
        at = self.report(rows, now=1060, revert_window_seconds=60)
        self.assertEqual(at["verified_outcome"], 0)
        self.assertEqual(at["credit_owed"], 5)
        shorter = self.report(rows, now=1060, revert_window_seconds=59)
        self.assertEqual(shorter["verified_outcome"], 1)
        self.assertEqual(shorter["credit_owed"], 0)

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

    def test_decimal_credits_and_exact_cap_with_tied_merge_times(self):
        rows = [pr(i) for i in (4, 3, 2, 1)]
        rows += [pr(i, billed=True, reverted_at=1000) for i in (5, 6, 7)]
        report = self.report(rows, price=0.1, monthly_cap=0.3, revert_window_seconds=0)
        self.assertEqual(report["verified_outcome"], 4)
        self.assertEqual(report["credit_owed"], Decimal("0.3"))
        self.assertEqual([r["id"] for r in report["outcomes"] if r["over_cap"]], [1])

    def test_empty_history_and_zero_cap(self):
        empty = self.report([])
        self.assertEqual(empty["outcomes"], [])
        self.assertEqual(empty["verified_outcome"], 0)
        self.assertEqual(empty["credit_owed"], 0)
        report = self.report([pr(1)], monthly_cap=0)
        self.assertTrue(report["outcomes"][0]["over_cap"])
        self.assertEqual(report["verified_outcome"], 1)

    def assert_invalid(self, raw):
        result = command(raw)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr.startswith(b"Invalid outcome input:"), result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def test_invalid_json_or_settings_produce_only_an_error(self):
        data = dict(now=1000, price=1, monthly_cap=10, pull_requests=[])
        repeated = b'{"now":0,"now":1,"price":1,"monthly_cap":10,"pull_requests":[]}'
        for raw in (b"{", b"\xff", b"[]", b"{}", repeated):
            with self.subTest(raw=raw):
                self.assert_invalid(raw)
        for change in (dict(now=True), dict(price=-1), dict(price=float("nan")),
                       dict(monthly_cap="10"), dict(monthly_cap=float("inf")),
                       dict(revert_window_seconds=-1), dict(pull_requests={})):
            with self.subTest(change=change):
                self.assert_invalid(json.dumps(dict(data, **change)).encode())

    def test_invalid_later_record_or_conflicting_id_leaves_no_partial_report(self):
        for bad in (None, {"id": 2, "said": "merged"}, pr(True), pr(" "),
                    pr(2, checks_passed=1), pr(2, billed="true"), pr(2, merged_at=-1),
                    pr(2, reverted_at=999), pr(2, merged_at=None, reverted_at=1001),
                    pr(1, checks_passed=False)):
            with self.subTest(bad=bad):
                data = dict(now=2000, price=1, monthly_cap=10, pull_requests=[pr(1), bad])
                self.assert_invalid(json.dumps(data).encode())


if __name__ == "__main__":
    unittest.main()
