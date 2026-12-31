"""Exercise the plan-change quote command with a made-up pricing config."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("plan_change_quote.py")


def plan(plan_id, name, **fields):
    row = {
        "id": plan_id,
        "name": name,
        "monthly_usd": 0,
        "annual_usd": 0,
        "per_seat": False,
        "min_seats": 1,
        "hosted_factory": False,
        "checkout": True,
        "contact": False,
        "stripe_price_monthly_env": "",
        "stripe_price_annual_env": "",
        "included": {
            "hosted_factory_hours": 0,
            "agent_runs": 0,
            "compute_minutes": 0,
            "linked_repos": 0,
        },
        "failover": False,
        "support": "community",
        "billing": {"plan": False, "usage": False, "outcome": False},
    }
    row.update(fields)
    return row


def pricing(**fields):
    data = {
        "version": 1,
        "currency": "usd",
        "byo_compute_billed": False,
        "billing": {"outcome": False},
        "plans": [
            plan(
                "local",
                "Local",
                checkout=False,
            ),
            plan(
                "pro",
                "Pro",
                monthly_usd=29,
                annual_usd=290,
                hosted_factory=True,
                failover=True,
                support="email",
                stripe_price_monthly_env="STRIPE_PRICE_PRO_MONTHLY",
                stripe_price_annual_env="STRIPE_PRICE_PRO_ANNUAL",
                billing={"plan": True, "usage": True, "outcome": False},
                included={
                    "hosted_factory_hours": 730,
                    "agent_runs": 200,
                    "compute_minutes": 4000,
                    "linked_repos": 5,
                },
            ),
            plan(
                "team",
                "Team",
                monthly_usd=39,
                annual_usd=390,
                per_seat=True,
                min_seats=2,
                hosted_factory=True,
                failover=True,
                support="email",
                stripe_price_monthly_env="STRIPE_PRICE_TEAM_MONTHLY",
                stripe_price_annual_env="STRIPE_PRICE_TEAM_ANNUAL",
                billing={"plan": True, "usage": True, "outcome": False},
                included={
                    "hosted_factory_hours": 730,
                    "agent_runs": 400,
                    "compute_minutes": 8000,
                    "linked_repos": 20,
                },
            ),
            plan(
                "enterprise",
                "Enterprise",
                monthly_usd=None,
                annual_usd=None,
                per_seat=True,
                hosted_factory=True,
                checkout=False,
                contact=True,
                failover=True,
                support="named",
                billing={"plan": True, "usage": True, "outcome": False},
                included={
                    "hosted_factory_hours": None,
                    "agent_runs": None,
                    "compute_minutes": None,
                    "linked_repos": None,
                },
            ),
        ],
    }
    data.update(fields)
    return data


def payload(**fields):
    data = {
        "pricing": pricing(),
        "current": {"plan": "pro", "interval": "month", "seats": 1},
        "requested": {"plan": "team", "interval": "month", "seats": 2},
        "period_start": 1000,
        "period_end": 2000,
        "now": 1500,
    }
    data.update(fields)
    return data


def invoke(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            input=raw,
            capture_output=True,
            cwd=folder,
            timeout=10,
        )


def quote(data):
    result = invoke(json.dumps(data).encode())
    assert result.returncode == 0, result.stderr
    assert result.stderr == b""
    return json.loads(result.stdout)


class PlanChangeQuoteTests(unittest.TestCase):
    def test_mid_period_upgrade_charges_half_the_price_difference(self):
        out = quote(payload())
        self.assertEqual(out["ok"], True)
        self.assertEqual(out["effective"], "now")
        self.assertEqual(out["effective_at"], 1500)
        self.assertEqual(out["immediate"]["kind"], "charge")
        self.assertEqual(out["immediate"]["amount"], "24.50")
        self.assertEqual(out["immediate"]["credit"], "14.50")
        self.assertEqual(out["immediate"]["charge"], "39.00")
        self.assertEqual(out["next"]["amount"], "78.00")
        self.assertEqual(out["next"]["at"], 2000)

    def test_downgrade_produces_a_credit_quote(self):
        out = quote(payload(
            current={"plan": "team", "interval": "month", "seats": 2},
            requested={"plan": "pro", "interval": "month", "seats": 1},
        ))
        self.assertEqual(out["ok"], True)
        self.assertEqual(out["immediate"]["kind"], "credit")
        self.assertEqual(out["immediate"]["amount"], "-24.50")
        self.assertEqual(out["next"]["amount"], "29.00")

    def test_interval_change_waits_until_period_end(self):
        out = quote(payload(
            requested={"plan": "pro", "interval": "year", "seats": 1},
        ))
        self.assertEqual(out["ok"], True)
        self.assertEqual(out["effective"], "period_end")
        self.assertEqual(out["effective_at"], 2000)
        self.assertEqual(out["immediate"]["kind"], "none")
        self.assertEqual(out["immediate"]["amount"], "0.00")
        self.assertEqual(out["next"]["amount"], "290.00")
        self.assertEqual(out["next"]["at"], 2000)

    def test_too_few_team_seats_are_rejected(self):
        out = quote(payload(
            requested={"plan": "team", "interval": "month", "seats": 1},
        ))
        self.assertEqual(out["ok"], False)
        self.assertEqual(out["error"], "seats_below_minimum")
        self.assertNotIn("immediate", out)
        self.assertNotIn("next", out)

    def test_plan_without_checkout_is_rejected(self):
        out = quote(payload(
            requested={"plan": "enterprise", "interval": "month", "seats": 5},
        ))
        self.assertEqual(out["ok"], False)
        self.assertEqual(out["error"], "checkout_unsupported")
        self.assertNotIn("immediate", out)

    def test_malformed_input_exits_2_with_no_stdout(self):
        for raw in (b"not json {", json.dumps(payload(requested={"plan": "team"})).encode()):
            result = invoke(raw)
            self.assertEqual(result.returncode, 2, raw)
            self.assertEqual(result.stdout, b"", raw)
            self.assertNotEqual(result.stderr, b"", raw)


if __name__ == "__main__":
    unittest.main()
