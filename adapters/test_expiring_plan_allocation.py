"""Exercise the proposal command with made-up plans and jobs."""

from decimal import Decimal
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

COMMAND = Path(__file__).resolve().with_name("expiring_plan_allocation.py")


def plan(name, **fields):
    return {"id": name, "remaining": 5, "resets_at": 200, "free_slots": 1,
            "allowed": True, "capabilities": ["test"], "billing": "subscription", **fields}


def job(name, **fields):
    return {"id": name, "cost": 1, "duration": 5, "requires": ["test"],
            "priority": 0, **fields}


class ExpiringPlanAllocation(unittest.TestCase):
    def invoke(self, raw):
        with tempfile.TemporaryDirectory() as folder:
            return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)],
                                  input=raw, capture_output=True, cwd=folder, timeout=10)

    def propose(self, plans, jobs):
        raw = json.dumps({"now": 100, "plans": plans, "jobs": jobs}).encode()
        result = self.invoke(raw)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout, parse_float=Decimal)

    def test_priority_then_input_order_spends_the_earliest_balance_that_fits(self):
        plans = [plan("later"), plan("soon", remaining=3, resets_at=110, free_slots=2)]
        jobs = [job("low"), job("z", priority=5, cost=2), job("a", priority=5, cost=2),
                job("medium", priority=1)]
        self.assertEqual(self.propose(plans, jobs), {
            "assignments": [{"job": "z", "plan": "soon"},
                            {"job": "a", "plan": "later"},
                            {"job": "medium", "plan": "soon"}],
            "plans": [{"id": "later", "remaining": 3, "free_slots": 0},
                      {"id": "soon", "remaining": 0, "free_slots": 0}],
            "unassigned": [{"job": "low", "reason": "no free slots"}],
        })

    def test_equal_resets_use_input_order_and_give_identical_output(self):
        plans = [plan("z"), plan("a")]
        jobs = [job("first"), job("second")]
        raw = json.dumps({"now": 100, "plans": plans, "jobs": jobs}).encode()
        first = self.invoke(raw)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(json.loads(first.stdout)["assignments"],
                         [{"job": "first", "plan": "z"}, {"job": "second", "plan": "a"}])
        self.assertEqual(self.invoke(raw).stdout, first.stdout)

    def test_only_allowed_subscriptions_with_current_readings_can_fund_jobs(self):
        plans = [plan("paid", billing="paid"), plan("off", allowed=False),
                 plan("unknown", remaining=None), plan("past", resets_at=99),
                 plan("now", resets_at=100)]
        self.assertEqual(self.propose(plans, [job("j")]), {
            "assignments": [],
            "plans": [{"id": "paid", "remaining": 5, "free_slots": 1},
                      {"id": "off", "remaining": 5, "free_slots": 1},
                      {"id": "unknown", "remaining": None, "free_slots": 1},
                      {"id": "past", "remaining": None, "free_slots": 1},
                      {"id": "now", "remaining": None, "free_slots": 1}],
            "unassigned": [{"job": "j", "reason": "no eligible subscription"}],
        })

    def test_all_capabilities_and_a_strict_deadline_must_fit_one_plan(self):
        both = ["build", "test"]
        plans = [plan("partial", resets_at=106),
                 plan("tight", resets_at=107, capabilities=both),
                 plan("later", capabilities=both + ["lint"])]
        jobs = [job("late", duration=101, priority=-1), job("exact", duration=7, requires=both),
                job("short", duration=6.9, requires=both), job("missing", requires=["test", "run"])]
        result = self.propose(plans, jobs)
        self.assertEqual(result["assignments"], [{"job": "exact", "plan": "later"},
                                                {"job": "short", "plan": "tight"}])
        self.assertEqual(result["unassigned"],
                         [{"job": "missing", "reason": "missing capabilities"},
                          {"job": "late", "reason": "cannot finish before reset"}])

    def test_fractional_costs_use_the_exact_balance_once(self):
        plans = [plan("p", remaining=0.3, free_slots=3)]
        jobs = [job("one", cost=0.1), job("two", cost=0.2), job("extra", cost=0.001)]
        self.assertEqual(self.propose(plans, jobs), {
            "assignments": [{"job": "one", "plan": "p"}, {"job": "two", "plan": "p"}],
            "plans": [{"id": "p", "remaining": 0, "free_slots": 1}],
            "unassigned": [{"job": "extra", "reason": "insufficient allowance"}],
        })

    def test_reporting_a_large_balance_keeps_the_fraction(self):
        result = self.propose([plan("p", remaining=9007199254740993)], [job("j", cost=0.5)])
        self.assertEqual(result["plans"][0]["remaining"], Decimal("9007199254740992.5"))

    def test_a_cost_in_exponent_notation_is_charged_in_full(self):
        data = {"now": 100, "plans": [plan("p", remaining=1)], "jobs": [job("j", cost=1e-300)]}
        raw = json.dumps(data).encode()
        compact = self.invoke(raw)
        self.assertEqual(compact.returncode, 0, compact.stderr)
        self.assertEqual(compact.stdout, self.invoke(json.dumps(data, indent=4).encode()).stdout)
        result = json.loads(compact.stdout, parse_float=Decimal)
        self.assertEqual(result["plans"][0]["remaining"], Decimal("0." + "9" * 300))
        self.assert_invalid(raw.replace(b"1e-300", b"1e-10001"), "precision")

    def test_no_jobs_or_plans(self):
        self.assertEqual(self.propose([], []), {"assignments": [], "plans": [], "unassigned": []})
        self.assertEqual(self.propose([], [job("j", requires=[])])["unassigned"],
                         [{"job": "j", "reason": "no eligible subscription"}])

    def assert_invalid(self, raw, field=""):
        result = self.invoke(raw)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr.startswith(b"Invalid input: "), result.stderr)
        self.assertIn(field.encode(), result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def test_malformed_json_and_bad_input_shapes(self):
        for raw in (b"", b"{", b"\xff", b"[]", b"{}", b'{"now":true,"plans":[],"jobs":[]}',
                    b'{"now":1,"plans":{},"jobs":[]}', b'{"now":1,"plans":[],"jobs":[null]}',
                    b'{"now":1,"now":2,"plans":[],"jobs":[]}',
                    b'{"now":1,"plans":[],"jobs":[],"extra":NaN}'):
            with self.subTest(raw=raw):
                self.assert_invalid(raw)

    def test_even_ineligible_plans_and_later_jobs_must_be_valid(self):
        missing = plan("p", billing="paid")
        del missing["remaining"]
        for field, bad in [
            ("remaining", missing), ("remaining", plan("p", remaining=-1)),
            ("id", plan("same")), ("id", plan("  ")), ("allowed", plan("p", allowed=1)),
            ("resets_at", plan("p", resets_at=None)), ("billing", plan("p", billing="other")),
            ("free_slots", plan("p", free_slots=-1)), ("free_slots", plan("p", free_slots=0.5)),
            ("capabilities", plan("p", capabilities=["test", 1])),
        ]:
            with self.subTest(plan=bad):
                data = {"now": 100, "plans": [plan("same"), bad], "jobs": [job("j")]}
                self.assert_invalid(json.dumps(data).encode(), field)

        for field, bad in [
            ("id", job("same")), ("cost", job("j", cost=True)), ("cost", job("j", cost=-1)),
            ("duration", job("j", duration=-1)), ("requires", job("j", requires="test")),
            ("priority", job("j", priority=1.5)), ("priority", job("j", priority=False)),
        ]:
            with self.subTest(job=bad):
                data = {"now": 100, "plans": [plan("p")], "jobs": [job("same"), bad]}
                self.assert_invalid(json.dumps(data).encode(), field)


if __name__ == "__main__":
    unittest.main()
