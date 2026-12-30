"""Check the hosted rollout planner through its JSON interface."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("cloud_rollout_plan.py")


def factory(name="f1", **changes):
    row = dict(user="u1", factory=name, version="1.0", state="running",
               lease_epoch=7, checkpoint_epoch=None, running_jobs=3,
               standby_ready=False, last_action_at=None)
    return dict(row, **changes)


def request(*factories, **changes):
    data = dict(now=1000, target_version="2.0", factories=list(factories),
                max_updating=2, recent_failures=0, failure_limit=3)
    return dict(data, **changes)


def run(data):
    raw = data if isinstance(data, bytes) else json.dumps(data).encode()
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", PROGRAM],
                              cwd=folder, input=raw, capture_output=True, timeout=10)


class CloudRolloutPlanTests(unittest.TestCase):
    def actions(self, *factories, **changes):
        result = run(request(*factories, **changes))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)["actions"]

    def test_running_jobs_keep_their_coordinator_until_handoff(self):
        row = factory()
        expected = dict(user="u1", factory="f1", target_version="2.0", lease_epoch=7)
        self.assertEqual(self.actions(row), [dict(expected, action="checkpoint")])

        row.update(state="updating", checkpoint_epoch=7, last_action_at=990)
        self.assertEqual(self.actions(row), [dict(expected, action="start_standby")])

        row.update(state="starting", last_action_at=995)
        self.assertEqual(self.actions(row), [dict(expected, action="wait", reason="standby")])
        row.update(standby_ready=True)
        self.assertEqual(self.actions(row), [dict(expected, action="handoff")])

    def test_readiness_cannot_bypass_a_current_checkpoint(self):
        for epoch in (None, 6):
            with self.subTest(epoch=epoch):
                row = factory(state="starting", checkpoint_epoch=epoch, standby_ready=True)
                self.assertEqual(self.actions(row)[0]["action"], "checkpoint")
        # An earlier checkpoint for another purpose cannot start a fresh rollout.
        row = factory(checkpoint_epoch=7, standby_ready=True, running_jobs=0)
        self.assertEqual(self.actions(row)[0]["action"], "checkpoint")

    def test_reserve_slots_for_updates_anywhere_in_the_input(self):
        rows = [factory("a"), factory("b"), factory("c", state="updating"),
                factory("d", state="starting", checkpoint_epoch=7, standby_ready=True)]
        actions = self.actions(*rows, max_updating=3)
        self.assertEqual([(a["factory"], a["action"]) for a in actions], [
            ("a", "checkpoint"), ("b", "wait"), ("c", "checkpoint"), ("d", "handoff")])
        self.assertEqual(actions[1]["reason"], "limit")
        actions = self.actions(*rows, max_updating=0)
        self.assertEqual([a["action"] for a in actions], ["wait", "wait", "checkpoint", "handoff"])

    def test_failure_limit_pauses_only_new_updates(self):
        rows = [factory(), factory("f2", state="updating", checkpoint_epoch=7)]
        self.assertEqual(self.actions(*rows, recent_failures=2)[0]["action"], "checkpoint")
        for failures in (3, 4):
            with self.subTest(failures=failures):
                new, active = self.actions(*rows, recent_failures=failures)
                self.assertEqual((new["action"], new["reason"]), ("wait", "failures"))
                self.assertEqual(active["action"], "start_standby")

    def test_stopped_and_current_factories_take_no_slots(self):
        self.assertEqual(self.actions(), [])
        actions = self.actions(factory("off", state="stopped"),
                               factory("done", version="2.0", state="updating"),
                               factory(), max_updating=1)
        self.assertEqual([(a["factory"], a["action"]) for a in actions], [("f1", "checkpoint")])

    def test_one_action_and_one_slot_per_user_and_factory(self):
        active = factory(state="starting", checkpoint_epoch=7, standby_ready=True)
        actions = self.actions(active, active, factory(user="u2"), factory("f2"), max_updating=3)
        self.assertEqual([(a["user"], a["factory"], a["action"]) for a in actions], [
            ("u1", "f1", "handoff"), ("u2", "f1", "checkpoint"), ("u1", "f2", "checkpoint")])

    def test_malformed_input_has_no_partial_plan(self):
        duplicate = b'{"now":0,' + json.dumps(request()).encode()[1:]
        for data in (
            b"{", b"\xff", duplicate, [], request(factories={}),
            request(now=float("inf")), request(target_version=" "), request(max_updating=True),
            request(recent_failures=-1), request(failure_limit=1.5),
            request(factory(), factory(state="updating")),
            request(factory(), {"user": "u2"}),
            request(factory("a"), factory("b", state="stopped", running_jobs=-1)),
            request(factory(user="")), request(factory(factory=None)), request(factory(version=1)),
            request(factory(state="unknown")), request(factory(lease_epoch=False)),
            request(factory(checkpoint_epoch=8)), request(factory(standby_ready=1)),
            request(factory(last_action_at=1001)),
        ):
            with self.subTest(data=data):
                result = run(data)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"cloud rollout plan", result.stderr)
                self.assertNotIn(b"Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
