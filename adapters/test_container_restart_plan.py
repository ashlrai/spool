"""Restart a crashed hosted brain while keeping one writer per factory."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("container_restart_plan.py")


def run(data):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(PROGRAM)],
            cwd=folder,
            input=data if isinstance(data, str) else json.dumps(data),
            capture_output=True,
            encoding="utf-8",
            timeout=10,
        )


def factory(user="u1", factory_id="f1", entitlement="active", container="crashed",
            exits=(), lease=None):
    return dict(user=user, factory=factory_id, entitlement=entitlement,
                container=container, exits=list(exits), lease=lease)


class ContainerRestartPlanTests(unittest.TestCase):
    def plan(self, factories, now=1000):
        result = run(dict(now=now, factories=factories))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_a_crashed_entitled_factory_gets_one_start_action(self):
        out = self.plan([factory(exits=[999])])
        self.assertEqual(out, {"actions": [
            {"user": "u1", "factory": "f1", "action": "start", "delay": 1}]})

    def test_repeated_exits_increase_the_delay(self):
        for count, delay in ((1, 1), (2, 2), (3, 4), (4, 8)):
            with self.subTest(count=count):
                exits = [1000 - 10 * (i + 1) for i in range(count)]
                [action] = self.plan([factory(exits=exits)])["actions"]
                self.assertEqual(action["action"], "start")
                self.assertEqual(action["delay"], delay)

    def test_exits_older_than_ten_minutes_do_not_count(self):
        [action] = self.plan([factory(exits=[399, 300, 200, 100, 999])])["actions"]
        self.assertEqual(action["action"], "start")
        self.assertEqual(action["delay"], 1)

    def test_five_exits_in_ten_minutes_call_for_repair_not_a_start(self):
        exits = [999, 998, 997, 996, 995]
        [action] = self.plan([factory(exits=exits)])["actions"]
        self.assertEqual(action["action"], "repair")
        self.assertNotIn("delay", action)

    def test_inactive_factories_and_running_containers_get_no_action(self):
        out = self.plan([
            factory(user="u1", factory_id="f1", container="running", exits=[999]),
            factory(user="u2", factory_id="f2", entitlement="past_due", exits=[999]),
            factory(user="u3", factory_id="f3", entitlement="canceled", exits=[999]),
            factory(user="u4", factory_id="f4", entitlement="none", exits=[999]),
        ])
        self.assertEqual(out, {"actions": []})

    def test_duplicate_records_for_one_user_and_factory_collapse(self):
        out = self.plan([factory(exits=[999]), factory(exits=[998])])
        self.assertEqual(out["actions"], [
            {"user": "u1", "factory": "f1", "action": "start", "delay": 2}])

    def test_two_users_with_the_same_factory_id_stay_separate(self):
        out = self.plan([factory(user="a", exits=[999]),
                         factory(user="b", exits=[999])])
        self.assertEqual(out["actions"], [
            {"user": "a", "factory": "f1", "action": "start", "delay": 1},
            {"user": "b", "factory": "f1", "action": "start", "delay": 1}])

    def test_the_plan_never_grants_or_moves_a_lease(self):
        lease = {"holder": "laptop", "expires": 2000}
        out = self.plan([factory(exits=[999], lease=lease)])
        for action in out["actions"]:
            self.assertNotIn("lease", action)
            self.assertNotIn("claim", action["action"])

    def test_malformed_input_exits_2_and_writes_no_stdout(self):
        for raw in ("not json", "", "[]", "42",
                    '{"now": "soon", "factories": []}',
                    '{"now": 0, "factories": [{"user": "u"}]}',
                    '{"now": 0, "factories": []',):
            with self.subTest(raw=raw):
                result = run(raw)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, "")
                self.assertTrue(result.stderr.strip())


if __name__ == "__main__":
    unittest.main()
