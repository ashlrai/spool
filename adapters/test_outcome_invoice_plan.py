"""Exercise the outcome invoice planner with a local ledger and a fixed clock."""

from decimal import Decimal
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("outcome_invoice_plan.py")


def pr(number, job_id="j1", **changes):
    return {"repository": "org/repo", "number": number, "job_id": job_id,
            "merged_at": 1000, "checks_passed": True, "changed_files": 1,
            "reverted_at": None, "disputed": False, **changes}


def request(ledger, *, now=700_000, enabled=True, **pricing):
    return {
        "now": now,
        "pricing": {"outcome": {"price_usd": 5, "monthly_cap": 50, **pricing}},
        "plan": {"billing": {"outcome": enabled}},
        "jobs": [{"id": "j1", "user_id": "u1"}, {"id": "j2", "user_id": "u1"},
                 {"id": "j3", "user_id": "u2"}],
        "ledger": ledger,
    }


def command(data):
    raw = data if isinstance(data, bytes) else json.dumps(data).encode()
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", PROGRAM], cwd=folder,
                              input=raw, capture_output=True, timeout=10)


class OutcomeInvoiceTests(unittest.TestCase):
    def plan(self, rows, **options):
        result = command(request(rows, **options))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout, parse_float=Decimal)

    def test_split_prs_and_repeated_attempts_share_one_job_key(self):
        first = pr(7, attempt=1)
        later = pr(2, merged_at=1100, attempt=2, repository="Org/Repo")
        plan = self.plan([later, first, first])
        self.assertEqual(plan, self.plan([first, later]))
        self.assertEqual(plan["billable_usd"], 5)
        outcome, = plan["outcomes"]
        self.assertEqual((outcome["job_id"], outcome["number"]), ("j1", 7))
        self.assertTrue(outcome["idempotency_key"])
        retry, = self.plan([later], enabled=False, price_usd=2)["outcomes"]
        self.assertEqual(retry["idempotency_key"], outcome["idempotency_key"])

    def test_pending_through_the_last_second_of_the_revert_window(self):
        deadline = 1000 + 604_800
        for now in (deadline - 1, deadline):
            plan = self.plan([pr(1)], now=now)
            self.assertEqual(plan["outcomes"][0]["status"], "pending")
            self.assertEqual((plan["shadow_usd"], plan["billable_usd"]), (0, 0))
        self.assertEqual(self.plan([pr(1)], now=deadline + 1)["billable_usd"], 5)

    def test_only_checked_nonempty_merges_that_survive_the_window_qualify(self):
        rows = [pr(1, changed_files=0), pr(2, checks_passed=False),
                pr(3, merged_at=None), pr(4, merged_at=700_001),
                pr(5, reverted_at=1060)]
        plan = self.plan(rows, revert_window_seconds=60)
        self.assertEqual(plan["outcomes"], [])
        self.assertEqual((plan["shadow_usd"], plan["billable_usd"]), (0, 0))
        plan = self.plan(rows + [pr(6, reverted_at=1061)], revert_window_seconds=60)
        self.assertEqual(plan["billable_usd"], 5)
        self.assertEqual(plan["outcomes"][0]["number"], 6)

    def test_dispute_holds_the_whole_job_without_spending_the_cap(self):
        plan = self.plan([pr(1), pr(2, disputed=True), pr(3, "j2")], monthly_cap=5)
        held, other = plan["outcomes"]
        self.assertEqual((held["status"], held["billable_usd"]), ("pending", 0))
        self.assertEqual(other["billable_usd"], 5)
        self.assertEqual(plan["billable_usd"], 5)

    def test_cap_in_merge_order_per_user_and_utc_month(self):
        february = 31 * 86_400
        rows = [pr(9, merged_at=february - 1), pr(8, "j2", merged_at=february - 1),
                pr(7, "j3", merged_at=february - 1),
                pr(1, repository="org/other", merged_at=february)]
        plan = self.plan(rows, now=february + 700_000, monthly_cap=9)
        self.assertEqual(plan, self.plan(rows[::-1], now=february + 700_000, monthly_cap=9))
        self.assertEqual([(r["number"], r["billable_usd"]) for r in plan["outcomes"]],
                         [(7, 5), (8, 5), (9, 0), (1, 5)])
        self.assertEqual(plan["billable_usd"], 15)
        self.assertEqual(len({r["idempotency_key"] for r in plan["outcomes"]}), 4)

    def test_repositories_share_an_exact_decimal_cap_but_have_distinct_keys(self):
        rows = [pr(1, repository="org/" + name) for name in "dcba"]
        plan = self.plan(rows, price_usd=0.1, monthly_cap=0.3)
        self.assertEqual(plan["billable_usd"], Decimal("0.3"))
        self.assertEqual([(r["repository"], r["status"]) for r in plan["outcomes"]],
                         [("org/a", "billable"), ("org/b", "billable"),
                          ("org/c", "billable"), ("org/d", "capped")])
        self.assertEqual(len({r["idempotency_key"] for r in plan["outcomes"]}), 4)

    def test_disabled_billing_shows_only_capped_shadow_amounts(self):
        rows = [pr(1), pr(2, "j2")]
        plan = self.plan(rows, enabled=False, monthly_cap=5)
        self.assertEqual((plan["shadow_usd"], plan["billable_usd"]), (5, 0))
        self.assertEqual([(r["shadow_usd"], r["billable_usd"]) for r in plan["outcomes"]],
                         [(5, 0), (0, 0)])

    def test_malformed_input_cannot_produce_a_partial_invoice(self):
        conflict = request([pr(1)])
        conflict["jobs"].append({"id": "j1", "user_id": "u2"})
        for data in (b"{", b"[]", b"\xff", conflict, request([], enabled="false"),
                     request([], now=True), request([], price_usd=-1),
                     request([], monthly_cap=float("nan")), request([], revert_window_seconds=-1),
                     request([pr(1), pr(2, "missing")]), request([pr(1), pr(2, checks_passed=1)]),
                     request([pr(1), pr(2, disputed="false")]), request([pr(1), pr(1, "j2")]),
                     request([pr(1, changed_files=True)]), request([pr(1, reverted_at=999)])):
            with self.subTest(data=data):
                result = command(data)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertTrue(result.stderr.startswith(b"Invalid outcome input:"))


if __name__ == "__main__":
    unittest.main()
