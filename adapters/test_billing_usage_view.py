"""The usage view spends included units first and never lets the browser bill."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

HERE = Path(__file__).parent
SCRIPT = HERE / "billing_usage_view.py"


def sample(**more):
    body = {
        "plan": "pro",
        "seats": 1,
        "period_start": 0,
        "period_end": 100,
        "now": 50,
        "plan_fee": 29,
        "meters": {
            "hosted_factory_hour": 100,
            "agent_run": 20,
            "compute_minute": 400,
        },
        "included": {
            "hosted_factory_hour": 730,
            "agent_run": 200,
            "compute_minute": 4000,
        },
        "overage_rates": {
            "hosted_factory_hour": 0.08,
            "agent_run": 0.12,
            "compute_minute": 0.01,
        },
        "credit": 0,
        "spend_cap": 100,
        "alert_percents": [50, 80, 100],
    }
    body.update(more)
    return body


def run(body):
    return subprocess.run(
        [sys.executable, "-B", str(SCRIPT)],
        input=json.dumps(body),
        text=True,
        capture_output=True,
        check=False,
    )


class UsageView(unittest.TestCase):
    def read(self, body):
        done = run(body)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stderr, "")
        return json.loads(done.stdout)

    def test_usage_under_the_included_amount_has_zero_overage(self):
        got = self.read(sample())
        self.assertEqual(got["overage"], 0)
        self.assertEqual(got["owed"], 0)
        for meter in got["meters"].values():
            self.assertEqual(meter["overage"], 0)
            self.assertEqual(meter["cost"], 0)

    def test_usage_over_the_included_amount_bills_only_the_extra(self):
        body = sample()
        body["meters"]["agent_run"] = 250
        got = self.read(body)
        self.assertEqual(got["meters"]["agent_run"]["overage"], 50)
        self.assertEqual(got["meters"]["agent_run"]["cost"], 6)
        self.assertEqual(got["overage"], 6)
        self.assertEqual(got["owed"], 6)

    def test_credit_reduces_what_is_owed_and_never_goes_below_zero(self):
        body = sample(credit=4)
        body["meters"]["agent_run"] = 250
        got = self.read(body)
        self.assertEqual(got["overage"], 6)
        self.assertEqual(got["owed"], 2)
        self.assertEqual(got["credit_left"], 0)
        body["credit"] = 20
        got = self.read(body)
        self.assertEqual(got["owed"], 0)
        self.assertEqual(got["credit_left"], 14)

    def test_the_projection_scales_with_elapsed_time(self):
        start = self.read(sample(now=0))
        self.assertEqual(start["projection"], 29)
        body = sample(now=50)
        body["meters"]["agent_run"] = 250
        mid = self.read(body)
        # Half the period has passed, and overage so far is 6.
        self.assertEqual(mid["projection"], 29 + 12)
        body["now"] = 100
        end = self.read(body)
        self.assertEqual(end["projection"], 29 + 6)

    def test_alerts_appear_when_fifty_eighty_and_one_hundred_are_reached(self):
        body = sample()
        body["meters"]["agent_run"] = 100
        half = self.read(body)
        self.assertIn({"kind": "included", "meter": "agent_run", "percent": 50}, half["alerts"])
        self.assertNotIn({"kind": "included", "meter": "agent_run", "percent": 80}, half["alerts"])
        body["meters"]["agent_run"] = 160
        eighty = self.read(body)
        self.assertIn({"kind": "included", "meter": "agent_run", "percent": 80}, eighty["alerts"])
        body["meters"]["agent_run"] = 200
        full = self.read(body)
        self.assertIn({"kind": "included", "meter": "agent_run", "percent": 100}, full["alerts"])
        body["meters"]["agent_run"] = 250
        body["spend_cap"] = 6
        capped = self.read(body)
        self.assertTrue(capped["cap_reached"])
        self.assertIn({"kind": "cap", "percent": 100}, capped["alerts"])

    def test_malformed_input_exits_two_and_writes_nothing_to_stdout(self):
        done = run({"plan": "pro"})
        self.assertEqual(done.returncode, 2)
        self.assertEqual(done.stdout, "")
        self.assertTrue(done.stderr)
        bad = subprocess.run(
            [sys.executable, "-B", str(SCRIPT)],
            input="{",
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(bad.returncode, 2)
        self.assertEqual(bad.stdout, "")


if __name__ == "__main__":
    unittest.main()
