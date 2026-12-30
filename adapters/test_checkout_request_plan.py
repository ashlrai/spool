"""Exercise the checkout planner with a small, made-up price list."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("checkout_request_plan.py")


def payload(**fields):
    return {
        "pricing": {
            "plans": [
                {"id": "team", "checkout": True, "per_seat": True, "min_seats": 2,
                 "stripe_price_monthly_env": "TEAM_MONTHLY",
                 "stripe_price_annual_env": "TEAM_ANNUAL"},
                {"id": "pro", "checkout": True, "per_seat": False, "min_seats": 1,
                 "stripe_price_monthly_env": "PRO_MONTHLY",
                 "stripe_price_annual_env": "PRO_ANNUAL"},
            ],
            "credit_packs_usd": [20, 50],
        },
        "user_id": "u1",
        "client_request_id": "r1",
        "subscription": None,
        "purchase": {"kind": "plan", "plan": "team", "interval": "year", "seats": 2},
        **fields,
    }


def invoke(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            input=raw, cwd=folder, capture_output=True, timeout=10,
        )


class CheckoutRequestPlanTests(unittest.TestCase):
    def checkout(self, data):
        result = invoke(json.dumps(data).encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_annual_team_uses_the_configured_price_for_two_seats(self):
        out = self.checkout(payload())
        self.assertTrue(out["ok"])
        self.assertEqual(out["request"], {
            "mode": "subscription", "client_reference_id": "u1",
            "plan": "team", "interval": "year",
            "line_items": [{"price_env": "TEAM_ANNUAL", "quantity": 2}],
        })

    def test_one_team_seat_is_refused(self):
        data = payload()
        data["purchase"]["seats"] = 1
        self.assertEqual(self.checkout(data), {"ok": False, "error": "invalid_seats"})

    def test_active_subscription_requires_a_plan_change(self):
        data = payload(subscription={"status": "active", "plan": "pro"})
        self.assertEqual(self.checkout(data), {"ok": False, "error": "use_plan_change"})

    def test_credit_is_a_one_time_payment_that_leaves_the_plan_alone(self):
        data = payload(subscription={"status": "active", "plan": "pro"},
                       purchase={"kind": "credit", "amount_usd": 50})
        out = self.checkout(data)
        self.assertTrue(out["ok"])
        self.assertEqual(out["request"], {
            "mode": "payment", "client_reference_id": "u1", "amount_usd": 50,
        })

    def test_retries_share_a_key_only_for_the_same_user_and_request(self):
        key = self.checkout(payload())["idempotency_key"]
        self.assertTrue(key)
        self.assertEqual(self.checkout(payload())["idempotency_key"], key)
        self.assertNotEqual(self.checkout(payload(user_id="u2"))["idempotency_key"], key)
        self.assertNotEqual(self.checkout(payload(client_request_id="r2"))["idempotency_key"], key)

    def test_malformed_input_has_no_stdout(self):
        for raw in (b"{", b"[]", json.dumps(payload(user_id="")).encode()):
            with self.subTest(raw=raw):
                result = invoke(raw)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"invalid checkout", result.stderr)


if __name__ == "__main__":
    unittest.main()
