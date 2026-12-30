"""Exercise the failover readiness report in an empty working directory."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("failover_readiness_report.py")


def factory(**changes):
    return dict({"user": "u1", "factory": "f1", "entitlement": "active",
                 "hosted": True, "primary_heartbeat_at": 990,
                 "standby": "running", "standby_heartbeat_at": 995,
                 "checkpoint_at": 985, "lease_epoch": 7, "standby_epoch": 7},
                **changes)


def request(*factories, **changes):
    return dict({"now": 1000, "max_checkpoint_age": 300,
                 "factories": list(factories)}, **changes)


class FailoverReadinessReport(unittest.TestCase):
    def invoke(self, data):
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-B", str(PROGRAM)],
                input=data, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def output(self, data):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return result.stdout

    def report(self, data):
        return json.loads(self.output(data))

    def assert_rejected(self, data, reason=b""):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertNotIn(b"Traceback", result.stderr)
        if reason:
            self.assertIn(reason, result.stderr)

    def test_healthy_standby_and_fresh_checkpoint_are_ready(self):
        result = self.report(request(factory()))
        entry = result["factories"][0]
        self.assertEqual(entry["status"], "ready")
        self.assertEqual(entry["reasons"], [])
        self.assertEqual(result["totals"]["ready"], 1)
        self.assertEqual(result["totals"]["urgent"], 0)

    def test_stopped_standby_makes_an_offline_primary_urgent(self):
        result = self.report(request(factory(standby="stopped",
                                           standby_heartbeat_at=None,
                                           primary_heartbeat_at=900)))
        entry = result["factories"][0]
        self.assertEqual(entry["status"], "urgent")
        self.assertTrue(any("standby is stopped" in r for r in entry["reasons"]))
        self.assertTrue(any("heartbeat" in r for r in entry["reasons"]))
        self.assertEqual(result["totals"]["urgent"], 1)

    def test_stopped_standby_with_a_live_primary_is_not_ready_not_urgent(self):
        result = self.report(request(factory(standby="stopped",
                                           standby_heartbeat_at=None)))
        entry = result["factories"][0]
        self.assertEqual(entry["status"], "not_ready")
        self.assertTrue(any("standby is stopped" in r for r in entry["reasons"]))

    def test_a_missing_primary_beat_is_urgent_when_the_standby_is_not_ready(self):
        result = self.report(request(factory(primary_heartbeat_at=None,
                                             standby_heartbeat_at=900)))
        self.assertEqual(result["factories"][0]["status"], "urgent")

    def test_mismatched_epochs_are_reported(self):
        result = self.report(request(factory(lease_epoch=7, standby_epoch=5)))
        entry = result["factories"][0]
        self.assertEqual(entry["status"], "not_ready")
        self.assertTrue(any("epoch" in r for r in entry["reasons"]))

    def test_stale_or_missing_checkpoints_are_reported(self):
        old = factory(checkpoint_at=600)
        none = factory(factory="f2", checkpoint_at=None)
        result = self.report(request(old, none))
        statuses = {e["factory"]: e["status"] for e in result["factories"]}
        self.assertEqual(statuses["f1"], "not_ready")
        self.assertEqual(statuses["f2"], "not_ready")
        for entry in result["factories"]:
            self.assertTrue(any("checkpoint" in r for r in entry["reasons"]))

    def test_local_factories_are_not_applicable(self):
        local = factory(factory="local", hosted=False)
        dead = factory(factory="dead", entitlement="canceled")
        result = self.report(request(local, dead))
        statuses = {e["factory"]: e["status"] for e in result["factories"]}
        self.assertEqual(statuses["local"], "not_applicable")
        self.assertEqual(statuses["dead"], "not_applicable")
        self.assertEqual(result["totals"]["not_applicable"], 2)

    def test_results_sort_urgent_first_then_not_ready_then_ready(self):
        ready = factory(factory="aa", user="u9")
        urgent = factory(factory="zz", user="u1", standby="stopped",
                         standby_heartbeat_at=None, primary_heartbeat_at=None)
        late = factory(factory="mm", user="u5", standby_heartbeat_at=900)
        local = factory(factory="bb", user="u0", hosted=False)
        result = self.report(request(ready, urgent, late, local))
        got = [(e["status"], e["user"], e["factory"]) for e in result["factories"]]
        self.assertEqual([g[0] for g in got],
                         ["urgent", "not_ready", "ready", "not_applicable"])
        self.assertEqual(result["totals"],
                         {"urgent": 1, "not_ready": 1, "ready": 1,
                          "not_applicable": 1, "total": 4})

    def test_urgent_sorts_before_not_ready_which_sorts_before_ready_by_ids(self):
        one = factory(user="u2", factory="z", standby="stopped",
                      standby_heartbeat_at=None, primary_heartbeat_at=800)
        two = factory(user="u1", factory="y", standby_heartbeat_at=900)
        three = factory(user="u1", factory="x")
        result = self.report(request(one, two, three))
        got = [(e["status"], e["user"], e["factory"]) for e in result["factories"]]
        self.assertEqual(got, [("urgent", "u2", "z"),
                               ("not_ready", "u1", "y"),
                               ("ready", "u1", "x")])

    def test_age_boundaries_are_inclusive_for_ready_and_exclusive_for_urgent(self):
        fresh_beat = factory(standby_heartbeat_at=985)  # exactly 15 seconds old
        result = self.report(request(fresh_beat))
        self.assertEqual(result["factories"][0]["status"], "ready")
        edge = factory(standby="stopped", standby_heartbeat_at=None,
                       primary_heartbeat_at=975)  # exactly 25 seconds old
        result = self.report(request(edge))
        self.assertEqual(result["factories"][0]["status"], "not_ready")
        over = factory(standby="stopped", standby_heartbeat_at=None,
                       primary_heartbeat_at=974)
        result = self.report(request(over))
        self.assertEqual(result["factories"][0]["status"], "urgent")
        edge_cp = factory(checkpoint_at=700)  # exactly max_checkpoint_age old
        result = self.report(request(edge_cp))
        self.assertEqual(result["factories"][0]["status"], "ready")

    def test_empty_factory_list_reports_zero_totals(self):
        result = self.report(request())
        self.assertEqual(result["factories"], [])
        self.assertEqual(result["totals"],
                         {"urgent": 0, "not_ready": 0, "ready": 0,
                          "not_applicable": 0, "total": 0})

    def test_malformed_input_exits_2_and_writes_nothing(self):
        for data in (b"{", b"\xff", b"[]", b"null", b'"x"',
                     json.dumps({"now": 1000}).encode(),
                     json.dumps(request()).encode() + b"{}"):
            with self.subTest(data=data):
                self.assert_rejected(data)
        repeated = b'{"now": 999, ' + json.dumps(request()).encode()[1:]
        self.assert_rejected(repeated, b"twice")

    def test_bad_records_reject_the_whole_report(self):
        good = factory()
        for field, value in [
            ("user", " "), ("user", 1), ("factory", ""),
            ("entitlement", "paused"), ("hosted", "yes"),
            ("primary_heartbeat_at", "soon"), ("standby", "paused"),
            ("standby_heartbeat_at", True), ("checkpoint_at", -1),
            ("lease_epoch", 1.5), ("lease_epoch", -1), ("standby_epoch", True),
        ]:
            with self.subTest(field=field, value=value):
                self.assert_rejected(request(factory(**{field: value}), good))
        extra = dict(good, surprise=1)
        self.assert_rejected(request(extra))
        self.assert_rejected(request(now=-1))
        self.assert_rejected(request(now=None))
        self.assert_rejected(request(max_checkpoint_age=-1))
        self.assert_rejected(request(factories={}))
        self.assert_rejected(request(factories=[1]))


if __name__ == "__main__":
    unittest.main()
