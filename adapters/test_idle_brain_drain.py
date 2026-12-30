"""Idle hosted-brain shutdown plans. No network and no container changes."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("idle_brain_drain.py")


def run(data):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder,
            input=data if isinstance(data, str) else json.dumps(data),
            capture_output=True,
            encoding="utf-8",
        )


def factory(**fields):
    row = {
        "id": "one",
        "container": "running",
        "lease_holder": "laptop",
        "lease_expires_at": 200,
        "laptop_heartbeat_at": 95,
        "checkpoint_confirmed_at": 90,
        "idle_since": 40,
        "running_jobs": [],
        "pending": [],
    }
    row.update(fields)
    return row


class IdleBrainDrainTests(unittest.TestCase):
    def plan(self, **fields):
        payload = {"now": 100, "idle_seconds": 30, "factories": [factory(**fields)]}
        result = run(payload)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_a_confirmed_idle_factory_whose_laptop_holds_the_lease_is_drained(self):
        out = self.plan()
        self.assertEqual(out["factories"][0]["action"], "drain")

    def test_a_pending_lease_claim_prevents_draining(self):
        out = self.plan(pending=["claim"])
        self.assertEqual(out["factories"][0]["action"], "keep")

    def test_running_jobs_prevent_draining(self):
        out = self.plan(running_jobs=["build"])
        self.assertEqual(out["factories"][0]["action"], "keep")

    def test_a_stale_laptop_heartbeat_keeps_the_hosted_brain_running(self):
        out = self.plan(laptop_heartbeat_at=80)
        self.assertEqual(out["factories"][0]["action"], "keep")

    def test_a_missing_laptop_starts_a_stopped_hosted_brain(self):
        out = self.plan(container="stopped", laptop_heartbeat_at=None, lease_holder=None)
        self.assertEqual(out["factories"][0]["action"], "start")

    def test_malformed_input_exits_2_and_writes_nothing_to_stdout(self):
        result = run("not json")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertTrue(result.stderr)


if __name__ == "__main__":
    unittest.main()
