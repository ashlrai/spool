"""Exercise the failover planner through its JSON interface."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("failover_burst_plan.py")


def factory(name, **changes):
    row = dict(user_id="u1", factory_id=name, primary_heartbeat_at=75,
               standby_ready=True, estimated_restore_seconds=5, lease_expires_at=100)
    return dict(row, **changes)


def request(*rows, capacity=1, now=100):
    return dict(now=now, factories=rows, restore_capacity=capacity)


class FailoverBurstPlanTests(unittest.TestCase):
    def invoke(self, data):
        raw = data if isinstance(data, bytes) else json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-B", "-S", PROGRAM],
                input=raw, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def plan(self, *rows, capacity=1):
        result = self.invoke(request(*rows, capacity=capacity))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_fresh_heartbeat_or_live_lease_blocks_failover_and_startup(self):
        out = self.plan(
            factory("blip", primary_heartbeat_at=85),
            factory("recent", primary_heartbeat_at=75.01, standby_ready=False),
            factory("leased", primary_heartbeat_at=60, lease_expires_at=100.01),
        )
        self.assertEqual(out, dict(
            scheduled=[], deferred=[], not_ready=[],
            still_healthy=[dict(user_id="u1", factory_id=name)
                           for name in ("blip", "recent", "leased")],
        ))

    def test_offline_at_25_seconds_and_expiry_at_now_allow_restore(self):
        out = self.plan(factory("cold", primary_heartbeat_at=60, standby_ready=False),
                        factory("ready"))
        self.assertEqual(out, dict(
            scheduled=[dict(user_id="u1", factory_id="ready", at_risk=False)],
            not_ready=[dict(user_id="u1", factory_id="cold", needs_startup=True)],
            deferred=[], still_healthy=[],
        ))

    def test_capacity_goes_by_deadline_then_user_then_factory(self):
        out = self.plan(
            factory("a", user_id="u2"), factory("b"), factory("a"),
            factory("z", user_id="u3", primary_heartbeat_at=74.5),
            capacity=2,
        )
        self.assertEqual(out["scheduled"], [
            dict(user_id="u3", factory_id="z", at_risk=True),
            dict(user_id="u1", factory_id="a", at_risk=False),
        ])
        self.assertEqual(out["deferred"], [
            dict(user_id="u1", factory_id="b"), dict(user_id="u2", factory_id="a"),
        ])

    def test_only_restores_finishing_after_the_deadline_are_at_risk(self):
        out = self.plan(factory("a", estimated_restore_seconds=4),
                        factory("b", estimated_restore_seconds=5),
                        factory("c", estimated_restore_seconds=5.01), capacity=3)
        self.assertEqual([row["at_risk"] for row in out["scheduled"]], [False, False, True])

    def test_fractional_seconds_are_not_rounded_across_either_cutoff(self):
        # Send the decimals directly so a Python float cannot round the test input.
        result = self.invoke(b"""{"now": 2000000000, "restore_capacity": 2, "factories": [
            {"user_id": "u1", "factory_id": "fresh", "primary_heartbeat_at": 1999999975.000000001,
             "standby_ready": true, "estimated_restore_seconds": 4, "lease_expires_at": 0},
            {"user_id": "u1", "factory_id": "late", "primary_heartbeat_at": 1999999975,
             "standby_ready": true, "estimated_restore_seconds": 5.0000000000000000001,
             "lease_expires_at": 0}]}""")
        self.assertEqual(result.returncode, 0, result.stderr)
        out = json.loads(result.stdout)
        self.assertEqual(out["still_healthy"], [dict(user_id="u1", factory_id="fresh")])
        self.assertEqual(out["scheduled"], [dict(user_id="u1", factory_id="late", at_risk=True)])

    def test_zero_capacity_defers_each_factory_once(self):
        out = self.plan(factory("a"), factory("a"), capacity=0)
        self.assertEqual(out["scheduled"], [])
        self.assertEqual(out["deferred"], [dict(user_id="u1", factory_id="a")])

    def test_malformed_input_never_emits_a_partial_plan(self):
        for data in (
            b"{", b"\xff", b'{"now":0,"now":1,"factories":[],"restore_capacity":1}',
            [], {}, request(now=float("nan")), request(capacity=True),
            request(capacity=-1), request(capacity=1.5), request(None),
            request(factory("a"), {"user_id": "u1"}), request(factory(" ")),
            request(factory("a", user_id=None)), request(factory("a", standby_ready=1)),
            request(factory("a", estimated_restore_seconds=-1)),
            request(factory("a", primary_heartbeat_at=False)),
            request(factory("a", lease_expires_at=float("inf"))),
            request(factory("a"), factory("a", primary_heartbeat_at=99)),
        ):
            with self.subTest(data=data):
                result = self.invoke(data)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"failover burst plan", result.stderr)
                self.assertNotIn(b"Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
