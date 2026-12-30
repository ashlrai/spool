"""Turn verified Stripe events into an entitlement."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("entitlement_events.py")


def run(data):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder,
            input=data if isinstance(data, str) else json.dumps(data),
            capture_output=True,
            encoding="utf-8",
        )


class EntitlementEventsTests(unittest.TestCase):
    def apply(self, events, entitlement=None):
        payload = {"events": events}
        if entitlement is not None:
            payload["entitlement"] = entitlement
        result = run(payload)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_an_activation_gives_active_with_plan_and_interval(self):
        out = self.apply(
            [
                {
                    "id": "evt_1",
                    "type": "checkout.session.completed",
                    "created": 10,
                    "plan": "pro",
                    "interval": "month",
                    "status": "active",
                    "period_end": 99,
                }
            ]
        )
        self.assertEqual(out["status"], "active")
        self.assertEqual(out["plan"], "pro")
        self.assertEqual(out["interval"], "month")

    def test_a_replayed_event_changes_nothing(self):
        first = self.apply(
            [
                {
                    "id": "evt_1",
                    "type": "checkout.session.completed",
                    "created": 10,
                    "plan": "pro",
                    "interval": "month",
                    "status": "active",
                }
            ]
        )
        again = self.apply(
            [
                {
                    "id": "evt_1",
                    "type": "customer.subscription.deleted",
                    "created": 20,
                }
            ],
            first,
        )
        self.assertEqual(again["status"], "active")
        self.assertEqual(again["plan"], "pro")

    def test_an_out_of_order_older_event_does_not_undo_a_newer_one(self):
        newer = self.apply(
            [
                {
                    "id": "evt_new",
                    "type": "customer.subscription.updated",
                    "created": 20,
                    "plan": "pro",
                    "interval": "year",
                    "status": "past_due",
                }
            ]
        )
        out = self.apply(
            [
                {
                    "id": "evt_old",
                    "type": "checkout.session.completed",
                    "created": 10,
                    "plan": "team",
                    "interval": "month",
                    "status": "active",
                }
            ],
            newer,
        )
        self.assertEqual(out["status"], "past_due")
        self.assertEqual(out["plan"], "pro")
        self.assertEqual(out["interval"], "year")

    def test_deletion_gives_canceled(self):
        started = self.apply(
            [
                {
                    "id": "evt_1",
                    "type": "customer.subscription.updated",
                    "created": 10,
                    "plan": "pro",
                    "interval": "month",
                    "status": "active",
                }
            ]
        )
        out = self.apply(
            [{"id": "evt_2", "type": "customer.subscription.deleted", "created": 30}],
            started,
        )
        self.assertEqual(out["status"], "canceled")

    def test_bad_input_fails_with_nothing_on_stdout(self):
        result = run("not json")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertTrue(result.stderr.strip())


if __name__ == "__main__":
    unittest.main()
