"""Exercise the hybrid invoice preview with fixed prices and usage."""

from decimal import Decimal
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("hybrid_invoice_preview.py")


def pricing():
    return {
        "outcome": {"price_usd": 2, "monthly_cap": 50},
        "overage_usd": {"hosted_factory_hour": 0.08, "agent_run": 0.12,
                        "compute_minute": 0.01},
        "payg_usd": {"hosted_factory_hour": 0.1, "agent_run": 0.15,
                     "compute_minute": 0.012},
        "plans": [
            {"id": "payg", "name": "Pay as you go", "monthly_usd": 0,
             "annual_usd": 0, "per_seat": False,
             "included": {"hosted_factory_hours": 0, "agent_runs": 0,
                          "compute_minutes": 0},
             "billing": {"plan": False, "usage": True, "outcome": False}},
            {"id": "pro", "name": "Pro", "monthly_usd": 29, "annual_usd": 290,
             "per_seat": False,
             "included": {"hosted_factory_hours": 730, "agent_runs": 200,
                          "compute_minutes": 4000},
             "billing": {"plan": True, "usage": True, "outcome": False}},
            {"id": "hybrid", "name": "Hybrid", "monthly_usd": 29,
             "annual_usd": 290, "per_seat": False,
             "included": {"hosted_factory_hours": 730, "agent_runs": 200,
                          "compute_minutes": 4000},
             "billing": {"plan": True, "usage": True, "outcome": True}},
            {"id": "team", "name": "Team", "monthly_usd": 39, "annual_usd": 390,
             "per_seat": True,
             "included": {"hosted_factory_hours": 730, "agent_runs": 400,
                          "compute_minutes": 8000},
             "billing": {"plan": True, "usage": True, "outcome": True}},
            {"id": "enterprise", "name": "Enterprise", "monthly_usd": None,
             "annual_usd": None, "per_seat": True, "contact": True,
             "included": {},
             "billing": {"plan": True, "usage": True, "outcome": True}},
        ],
    }


def request(**changes):
    data = {"pricing": pricing(), "user_id": "u1", "plan_id": "hybrid",
            "seats": 1, "interval": "monthly", "subscription_due": True,
            "usage": {}, "verified_outcomes": 0, "prepaid_credit_usd": 0,
            "credit_adjustments": []}
    data.update(changes)
    return data


def command(data):
    raw = data if isinstance(data, bytes) else json.dumps(data).encode()
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", PROGRAM],
                              cwd=folder, input=raw, capture_output=True,
                              timeout=10)


class HybridInvoiceTests(unittest.TestCase):
    def preview(self, data):
        result = command(data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout, parse_float=Decimal)

    def test_hybrid_plan_bills_subscription_overage_and_outcomes(self):
        bill = self.preview(request(
            usage={"hosted_factory_hour": 700, "agent_run": 210},
            verified_outcomes=3))
        self.assertTrue(bill["preview"])
        self.assertFalse(bill["charged"])
        self.assertEqual([row["kind"] for row in bill["lines"]],
                         ["subscription", "usage", "outcome"])
        usage, outcome = bill["lines"][1:]
        self.assertEqual((usage["meter"], usage["quantity"],
                          usage["amount_usd"]),
                         ("agent_run", 10, Decimal("1.20")))
        self.assertEqual((outcome["quantity"], outcome["amount_usd"]),
                         (3, Decimal("6.00")))
        self.assertEqual((bill["subtotal_usd"], bill["amount_due_usd"]),
                         (Decimal("36.20"), Decimal("36.20")))

    def test_disabled_outcome_billing_adds_no_outcome_fee(self):
        bill = self.preview(request(plan_id="pro", verified_outcomes=9))
        self.assertEqual([row["kind"] for row in bill["lines"]],
                         ["subscription"])
        self.assertEqual(bill["amount_due_usd"], Decimal("29.00"))

    def test_credits_never_make_amount_due_negative(self):
        bill = self.preview(request(
            verified_outcomes=3, prepaid_credit_usd=100,
            credit_adjustments=[{"label": "revert refund", "amount_usd": 50}]))
        self.assertEqual(bill["subtotal_usd"], Decimal("35.00"))
        self.assertEqual(bill["credits_applied_usd"], Decimal("35.00"))
        self.assertEqual(bill["amount_due_usd"], Decimal("0.00"))
        self.assertEqual(bill["unused_credit_usd"], Decimal("115.00"))
        self.assertEqual(bill["credits"],
                         [{"kind": "adjustment", "label": "revert refund",
                           "amount_usd": Decimal("35.00")}])

    def test_supplied_price_change_changes_preview(self):
        first = self.preview(request(usage={"agent_run": 210}))
        config = pricing()
        config["overage_usd"]["agent_run"] = 0.5
        second = self.preview(request(pricing=config,
                                      usage={"agent_run": 210}))
        self.assertNotEqual(first["amount_due_usd"], second["amount_due_usd"])
        self.assertEqual(second["amount_due_usd"], Decimal("34.00"))

    def test_annual_subscription_waits_for_the_due_flag(self):
        off = self.preview(request(interval="annual", subscription_due=False))
        self.assertEqual(off["lines"], [])
        self.assertEqual(off["subtotal_usd"], Decimal("0.00"))
        on = self.preview(request(interval="annual", subscription_due=True))
        self.assertEqual(on["subtotal_usd"], Decimal("290.00"))

    def test_per_seat_plan_scales_price_and_included_usage(self):
        bill = self.preview(request(
            plan_id="team", seats=3,
            usage={"hosted_factory_hour": 2200, "agent_run": 1300}))
        sub, = [row for row in bill["lines"] if row["kind"] == "subscription"]
        self.assertEqual((sub["quantity"], sub["amount_usd"]),
                         (3, Decimal("117.00")))
        usage = {row["meter"]: row["amount_usd"]
                 for row in bill["lines"] if row["kind"] == "usage"}
        self.assertEqual(usage, {"hosted_factory_hour": Decimal("0.80"),
                                 "agent_run": Decimal("12.00")})
        self.assertEqual(bill["subtotal_usd"], Decimal("129.80"))

    def test_payg_bills_every_metered_unit_and_skips_owned_compute(self):
        bill = self.preview(request(
            plan_id="payg",
            usage={"agent_run": 4, "compute_minute": 100,
                   "customer_owned_compute_minute": 9999}))
        usage = {row["meter"]: row["amount_usd"]
                 for row in bill["lines"] if row["kind"] == "usage"}
        self.assertEqual(usage, {"agent_run": Decimal("0.60"),
                                 "compute_minute": Decimal("1.20")})
        self.assertEqual(bill["subtotal_usd"], Decimal("1.80"))

    def test_outcome_cap_admits_only_whole_fees(self):
        config = pricing()
        config["outcome"]["monthly_cap"] = 5
        bill = self.preview(request(pricing=config, verified_outcomes=9))
        outcome, = [row for row in bill["lines"] if row["kind"] == "outcome"]
        self.assertEqual((outcome["quantity"], outcome["amount_usd"]),
                         (2, Decimal("4.00")))

    def test_lines_round_to_cents_with_half_even(self):
        config = pricing()
        config["payg_usd"] = {"compute_minute": 0.045}
        bill = self.preview(request(plan_id="payg", pricing=config,
                                    usage={"compute_minute": 5}))
        row, = bill["lines"]
        self.assertEqual(row["amount_usd"], Decimal("0.22"))

    def test_malformed_input_cannot_produce_a_partial_invoice(self):
        missing_seats = request()
        del missing_seats["seats"]
        bad = [b"{", b"[]", b"\xff", b"", b'{"a":1,"a":2}',
               missing_seats,
               request(plan_id="nope"), request(plan_id="enterprise"),
               request(seats=0), request(seats=True), request(user_id="  "),
               request(interval="weekly"), request(subscription_due="yes"),
               request(verified_outcomes=-1), request(verified_outcomes=1.5),
               request(prepaid_credit_usd=-1),
               request(usage={"agent_run": -1}), request(usage=["agent_run"]),
               request(credit_adjustments=[{"amount_usd": -3}]),
               request(credit_adjustments={"amount_usd": 3})]
        for data in bad:
            with self.subTest(data=data):
                result = command(data)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertTrue(result.stderr.startswith(
                    b"Invalid preview input:"))


if __name__ == "__main__":
    unittest.main()
