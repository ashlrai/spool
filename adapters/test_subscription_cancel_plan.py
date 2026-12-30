"""Plan a paid subscription's cancellation through the JSON command."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("subscription_cancel_plan.py")
STOP_STEPS = ["checkpoint", "drain", "stop"]


def cancel(request_id="req_1", at=1200):
    return {"id": request_id, "at": at, "kind": "cancel_at_period_end"}


def reactivate(request_id="req_2", at=1300):
    return {"id": request_id, "at": at, "kind": "reactivate"}


def subscription(paid_through=2000, state="active", requests=(),
                 user_id="usr_1", factory_id="fac_1"):
    return {"user_id": user_id, "factory_id": factory_id,
            "paid_through": paid_through, "state": state,
            "requests": list(requests)}


def request(subscriptions, now=1500):
    return {"now": now, "subscriptions": subscriptions}


def run(data):
    raw = data if isinstance(data, (str, bytes)) else json.dumps(data)
    if isinstance(raw, str):
        raw = raw.encode()
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder, input=raw, capture_output=True, timeout=10)


class SubscriptionCancelPlanTests(unittest.TestCase):
    def actions(self, subscriptions, now=1500):
        done = run(request(subscriptions, now=now))
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)["actions"]

    def test_a_cancel_waits_for_the_paid_period_to_end(self):
        sub = subscription(requests=[cancel()])
        self.assertEqual(self.actions([sub], now=1999.5), [
            {"user_id": "usr_1", "factory_id": "fac_1", "action": "keep",
             "cancel_at": 2000, "steps": []}])
        self.assertEqual(self.actions([sub], now=2000)[0]["action"], "stop")

    def test_expiry_plans_one_checkpoint_drain_stop(self):
        (row,) = self.actions([subscription(requests=[cancel()])], now=2500)
        self.assertEqual(row, {"user_id": "usr_1", "factory_id": "fac_1",
                               "action": "stop", "cancel_at": None,
                               "steps": STOP_STEPS})

    def test_reactivation_before_expiry_removes_the_scheduled_stop(self):
        sub = subscription(requests=[cancel("req_1", 1200), reactivate("req_2", 1300)])
        self.assertEqual(self.actions([sub])[0]["cancel_at"], None)
        # Past the period the latest intent is reactivate, so nothing stops.
        self.assertEqual(self.actions([sub], now=2500)[0]["action"], "await_payment")

    def test_reactivation_after_expiry_needs_a_new_payment(self):
        sub = subscription(state="stopped", requests=[reactivate("req_9", 2100)])
        self.assertEqual(self.actions([sub], now=2500)[0]["action"], "await_payment")

    def test_reactivation_inside_the_paid_period_may_start_a_stopped_factory(self):
        sub = subscription(state="stopped", requests=[reactivate()])
        self.assertEqual(self.actions([sub])[0]["action"], "start")

    def test_a_stopped_subscription_is_not_stopped_again(self):
        sub = subscription(state="stopped", requests=[cancel()])
        (row,) = self.actions([sub], now=2500)
        self.assertEqual((row["action"], row["steps"]), ("none", []))

    def test_the_latest_request_wins_and_id_breaks_ties(self):
        both = [reactivate("req_a", 1200), cancel("req_b", 1200)]
        self.assertEqual(self.actions([subscription(requests=both)])[0]["cancel_at"], 2000)
        both = [cancel("req_a", 1200), reactivate("req_b", 1200)]
        self.assertEqual(self.actions([subscription(requests=both)])[0]["cancel_at"], None)

    def test_every_subscription_gets_one_action_in_input_order(self):
        subs = [subscription(requests=[cancel()]),
                subscription(user_id="usr_2", factory_id="fac_2"),
                subscription(user_id="usr_3", factory_id="fac_3",
                             state="stopped", requests=[cancel()])]
        rows = self.actions(subs, now=2500)
        self.assertEqual([(row["user_id"], row["action"]) for row in rows],
                         [("usr_1", "stop"), ("usr_2", "await_payment"),
                          ("usr_3", "none")])
        self.assertNotIn("delete", json.dumps(rows))

    def test_no_requests_keeps_a_running_factory(self):
        self.assertEqual(self.actions([subscription()])[0],
                         {"user_id": "usr_1", "factory_id": "fac_1",
                          "action": "keep", "cancel_at": None, "steps": []})

    def test_malformed_input_gives_no_output(self):
        good = subscription(requests=[cancel()])
        full = request([good])
        bad = [
            "", "  ", "[]", "{}", "1500", "NaN", '{"now": 1500',
            json.dumps(full)[:-1],
            json.dumps(full).replace('"now": 1500', '"now": 9, "now": 1500'),
            json.dumps(full).replace('"now": 1500', '"now": NaN'),
            {"subscriptions": []},
            {"now": -1, "subscriptions": []},
            {"now": True, "subscriptions": []},
            {"now": 1500, "subscriptions": "x"},
            {"now": 1500, "subscriptions": [[]]},
            {"now": 1500, "subscriptions": [{**good, "state": "paused"}]},
            {"now": 1500, "subscriptions": [{**good, "paid_through": -5}]},
            {"now": 1500, "subscriptions": [{**good, "requests": "x"}]},
            {"now": 1500, "subscriptions": [{**good, "requests": [{"id": "r", "at": 1}]}]},
            {"now": 1500, "subscriptions": [{**good, "requests": [{"id": "r", "at": 1, "kind": "pause"}]}]},
            {"now": 1500, "subscriptions": [good, good]},
            {**full, "extra": 1},
        ]
        for one in bad:
            with self.subTest(bad=str(one)[:90]):
                done = run(one)
                self.assertEqual((done.returncode, done.stdout), (2, b""))
                self.assertTrue(done.stderr)


if __name__ == "__main__":
    unittest.main()
