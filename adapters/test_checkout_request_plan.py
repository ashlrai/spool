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

    def test_monthly_single_seat_after_cancellation(self):
        data = payload(subscription={"status": "canceled"},
                       purchase={"kind": "plan", "plan": "pro", "interval": "month", "seats": 1})
        self.assertEqual(self.checkout(data)["request"]["line_items"],
                         [{"price_env": "PRO_MONTHLY", "quantity": 1}])
        for seats in (0, 2, True):
            with self.subTest(seats=seats):
                data["purchase"]["seats"] = seats
                self.assertEqual(self.checkout(data), {"ok": False, "error": "invalid_seats"})

    def test_team_seats_must_be_whole_and_within_configured_limits(self):
        data = payload()
        data["pricing"]["plans"][0].update(min_seats=3, max_seats=6)
        data["purchase"]["seats"] = 6
        self.assertEqual(self.checkout(data)["request"]["line_items"][0]["quantity"], 6)
        for seats in (2, 3.5, "4", 7):
            with self.subTest(seats=seats):
                data["purchase"]["seats"] = seats
                self.assertEqual(self.checkout(data), {"ok": False, "error": "invalid_seats"})

    def test_only_listed_enabled_plans_and_intervals_with_a_price(self):
        for plan, purchase, error in (
            ({}, {"plan": "missing"}, "checkout_unsupported"),
            ({"checkout": False}, {}, "checkout_unsupported"),
            ({"checkout": 1}, {}, "checkout_unsupported"),
            ({}, {"interval": "week"}, "invalid_interval"),
            ({"stripe_price_annual_env": ""}, {}, "plan_unpriced"),
        ):
            with self.subTest(plan=plan, purchase=purchase):
                data = payload()
                data["pricing"]["plans"][0].update(plan)
                data["purchase"].update(purchase)
                self.assertEqual(self.checkout(data), {"ok": False, "error": error})

    def test_usage_only_plan_uses_just_the_pay_as_you_go_meters(self):
        data = payload(purchase={"kind": "plan", "plan": "payg", "interval": "month", "seats": 1})
        data["pricing"]["plans"].append({
            "id": "payg", "checkout": True, "stripe_price_monthly_env": "",
            "billing": {"plan": False, "usage": True, "outcome": False},
        })
        data["pricing"].update(
            payg_usd={"hour": 0.10, "run": 0.15},
            meters={"hour": {"stripe_price_env": "HOURLY"},
                    "run": {"stripe_price_env": "PER_RUN"},
                    "outcome": {"stripe_price_env": "PER_OUTCOME"}},
        )
        self.assertEqual(self.checkout(data)["request"]["line_items"],
                         [{"price_env": "HOURLY"}, {"price_env": "PER_RUN"}])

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

    def test_credit_amount_must_come_from_this_catalog(self):
        for amount in (100, 20.5, "20", True):
            with self.subTest(amount=amount):
                data = payload(purchase={"kind": "credit", "amount_usd": amount})
                self.assertEqual(self.checkout(data), {"ok": False, "error": "invalid_credit_pack"})

    def test_neither_purchase_accepts_a_price_or_identity(self):
        for purchase in (payload()["purchase"], {"kind": "credit", "amount_usd": 20}):
            for field in ("price", "price_id", "price_env", "user_id"):
                with self.subTest(kind=purchase["kind"], field=field):
                    data = payload(purchase={**purchase, field: "override"})
                    self.assertEqual(self.checkout(data),
                                     {"ok": False, "error": "unexpected_purchase_field"})

    def test_retries_share_a_key_only_for_the_same_user_and_request(self):
        key = self.checkout(payload())["idempotency_key"]
        self.assertTrue(key)
        self.assertEqual(self.checkout(payload())["idempotency_key"], key)
        changed = payload(purchase={"kind": "credit", "amount_usd": 20})
        self.assertEqual(self.checkout(changed)["idempotency_key"], key)
        self.assertNotEqual(self.checkout(payload(user_id="u2"))["idempotency_key"], key)
        self.assertNotEqual(self.checkout(payload(client_request_id="r2"))["idempotency_key"], key)

    def assert_malformed(self, raw):
        result = invoke(raw)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertIn(b"invalid checkout", result.stderr)

    def test_malformed_input_has_no_stdout(self):
        for raw in (b"{", b"[]", b"{}"):
            self.assert_malformed(raw)
        self.assert_malformed(b'{"user_id":"u2",' + json.dumps(payload()).encode()[1:])
        for fields in (
            {"user_id": ""}, {"client_request_id": " "}, {"subscription": {}},
            {"subscription": {"status": "unknown"}}, {"purchase": {"kind": "plan"}},
            {"purchase": {"kind": "other"}}, {"pricing": {"plans": {}}},
            {"purchase": {"kind": "credit"}},
            {"purchase": {"kind": "credit", "amount_usd": float("nan")}},
            {"pricing": {"credit_packs_usd": [True, 20]},
             "purchase": {"kind": "credit", "amount_usd": 20}},
        ):
            with self.subTest(fields=fields):
                self.assert_malformed(json.dumps(payload(**fields)).encode())

    def test_ambiguous_plan_or_literal_price_is_malformed(self):
        data = payload()
        plans = data["pricing"]["plans"]
        plans[0]["stripe_price_annual_env"] = "price_literal"
        self.assert_malformed(json.dumps(data).encode())
        data = payload()
        data["pricing"]["plans"].append({"id": "team", "checkout": False})
        self.assert_malformed(json.dumps(data).encode())


if __name__ == "__main__":
    unittest.main()
