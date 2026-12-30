"""Exercise the dispute hold plan with made-up charges and a fixed clock."""

from decimal import Decimal
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("outcome_dispute_plan.py")


def charge(key, user="u1", **changes):
    return {"id": key, "user_id": user, "pull_request_id": 7, "amount": 5,
            "status": "unbilled", "checks_passed": True, "merged_at": 1000,
            "reverted_at": None, **changes}


def dispute(key, charge_id="c1", user="u1"):
    return {"id": key, "user_id": user, "charge_id": charge_id}


def request(charges, disputes=(), resolutions=(), now=700_000):
    return {"now": now, "charges": charges, "disputes": disputes,
            "resolutions": resolutions}


def command(data):
    raw = data if isinstance(data, bytes) else json.dumps(data).encode()
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", PROGRAM], cwd=folder,
                              input=raw, capture_output=True, timeout=10)


class OutcomeDisputeTests(unittest.TestCase):
    def plan(self, data):
        result = command(data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout, parse_float=Decimal)

    def test_a_dispute_holds_only_its_own_charge(self):
        plan = self.plan(request([charge("c1"), charge("c2", pull_request_id=8)],
                                 [dispute("d1")]))
        self.assertEqual(plan["held"],
                         [{"charge_id": "c1", "amount": 5, "disputes": ["d1"]}])
        self.assertEqual(plan["released"], [])
        self.assertEqual(plan["credit"], [])
        self.assertEqual(plan["ignored"], [])
        for kind in ("held", "released", "credit"):
            self.assertNotIn("c2", [entry["charge_id"] for entry in plan[kind]])

    def test_another_users_dispute_cannot_change_a_charge(self):
        data = request([charge("c1")], [dispute("d1", user="u2")],
                       [{"dispute_id": "d1", "decision": "accept"}])
        plan = self.plan(data)
        self.assertEqual(plan["held"], [])
        self.assertEqual(plan["released"], [])
        self.assertEqual(plan["credit"], [])
        self.assertEqual(plan["ignored"], [
            {"dispute_id": "d1", "reason": "different_user"},
            {"dispute_id": "d1", "reason": "unknown_dispute"},
        ])

    def test_reverted_charge_earns_one_credit_despite_repeated_disputes(self):
        rows = [charge("c1", status="billed", reverted_at=1060)]
        rows.append(charge("c2", user="u2"))
        rows.append(charge("c3", status="credited", reverted_at=1060))
        disputes = [dispute("d1"), dispute("d2"), dispute("d1"),
                  dispute("d3", "c3"), dispute("d4", "missing", "u2")]
        resolutions = [{"dispute_id": "d2", "decision": "reject"},
                       {"dispute_id": "d3", "decision": "accept"}]
        plan = self.plan(request(rows, disputes, resolutions))
        self.assertEqual(plan["credit"],
                         [{"charge_id": "c1", "amount": 5, "reason": "reverted"}])
        self.assertEqual(plan["held"], [])
        self.assertEqual(plan["released"], [])
        self.assertEqual(plan["ignored"],
                         [{"dispute_id": "d4", "reason": "unknown_charge"}])
        self.assertEqual(plan, self.plan(request(rows, disputes, resolutions)))

    def test_rejected_dispute_releases_only_verified_merges(self):
        reject = [{"dispute_id": "d1", "decision": "reject"}]
        released = self.plan(request([charge("c1")], [dispute("d1")], reject))
        self.assertEqual(released["released"],
                         [{"charge_id": "c1", "amount": 5, "disputes": ["d1"]}])
        for bad in (dict(checks_passed=False), dict(merged_at=None),
                    dict(merged_at=700_001)):
            changes = dict(bad, said="merged", agent_report="verified")
            plan = self.plan(request([charge("c1", **changes)], [dispute("d1")], reject))
            self.assertEqual(plan["released"], [])
            self.assertEqual([e["charge_id"] for e in plan["held"]], ["c1"])
            self.assertEqual(plan["credit"], [])
        boundary = self.plan(request([charge("c1", merged_at=700_000)], [dispute("d1")], reject))
        self.assertEqual([e["charge_id"] for e in boundary["released"]], ["c1"])
        billed = self.plan(request([charge("c1", status="billed")], [dispute("d1")], reject))
        self.assertEqual((billed["held"], billed["released"], billed["credit"]),
                         ([], [], []))

    def test_accept_resolution_credits_once_and_only_unbilled_release(self):
        accept = [{"dispute_id": "d1", "decision": "accept"}]
        for status in ("unbilled", "held", "billed"):
            plan = self.plan(request([charge("c1", status=status)], [dispute("d1")], accept))
            self.assertEqual(plan["credit"],
                             [{"charge_id": "c1", "amount": 5, "reason": "accepted"}])
            self.assertEqual((plan["held"], plan["released"]), ([], []))
        credited = self.plan(request([charge("c1", status="credited")], [dispute("d1")], accept))
        self.assertEqual(credited["credit"], [])
        held = self.plan(request([charge("c1", status="held")], [dispute("d1")]))
        self.assertEqual([e["charge_id"] for e in held["held"]], ["c1"])

    def test_output_is_sorted_by_charge_and_dispute_id(self):
        rows = [charge("c9"), charge(3, pull_request_id=1), charge("c1")]
        disputes = [dispute("d9", "c9"), dispute("d8", 3), dispute("d7", "c1")]
        plan = self.plan(request(rows, disputes))
        self.assertEqual([e["charge_id"] for e in plan["held"]], [3, "c1", "c9"])
        self.assertEqual(plan, self.plan(request(rows, disputes[::-1])))

    def test_empty_input_plans_nothing(self):
        plan = self.plan(request([]))
        self.assertEqual(plan, {"held": [], "released": [], "credit": [], "ignored": []})

    def assert_invalid(self, data):
        result = command(data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr.startswith(b"Invalid outcome input:"), result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def test_malformed_input_exits_2_without_stdout(self):
        for raw in (b"{", b"[]", b"\xff", b"{}", b"null",
                    b'{"now":0,"now":1,"charges":[],"disputes":[],"resolutions":[]}'):
            with self.subTest(raw=raw):
                self.assert_invalid(raw)
        base = request([])
        for change in (dict(now=True), dict(now=-1), dict(charges={}),
                       dict(disputes="d1"), dict(resolutions=None)):
            with self.subTest(change=change):
                self.assert_invalid(dict(base, **change))

    def test_bad_charge_dispute_or_resolution_is_malformed(self):
        bad_charges = [None, charge(True), charge(" "), charge("c1", status="owed"),
                       charge("c1", amount=-1), charge("c1", amount="5"),
                       charge("c1", checks_passed=1), charge("c1", merged_at=-1),
                       charge("c1", reverted_at=999), charge("c1", merged_at=None, reverted_at=1001),
                       charge("c2", user_id=" "), charge("c2", pull_request_id=None)]
        for bad in bad_charges:
            with self.subTest(bad=bad):
                self.assert_invalid(request([charge("c1"), bad]))
        self.assert_invalid(request([charge("c1"), charge("c1", amount=6)]))
        bad_disputes = [None, dispute(0.5), dispute(" "), dispute("d1", charge_id=None),
                        dispute("d1", user=False)]
        for bad in bad_disputes:
            with self.subTest(bad=bad):
                self.assert_invalid(request([charge("c1")], [bad]))
        conflicting = [dispute("d1"), dispute("d1", "c2")]
        self.assert_invalid(request([charge("c1"), charge("c2")], conflicting))
        for bad in (None, {"dispute_id": "d1"}, {"dispute_id": "d1", "decision": "maybe"},
                    {"decision": "accept"}):
            with self.subTest(bad=bad):
                self.assert_invalid(request([charge("c1")], [dispute("d1")], [bad]))
        split = [{"dispute_id": "d1", "decision": "accept"},
                 {"dispute_id": "d1", "decision": "reject"}]
        self.assert_invalid(request([charge("c1")], [dispute("d1")], split))


if __name__ == "__main__":
    unittest.main()
