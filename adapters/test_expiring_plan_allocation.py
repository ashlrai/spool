"""Exercise the proposal command with made-up plans and jobs."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

COMMAND = Path(__file__).resolve().with_name("expiring_plan_allocation.py")


def plan(name, **fields):
    return {"id": name, "remaining": 5, "resets_at": 200, "free_slots": 1,
            "allowed": True, "capabilities": ["test"], "billing": "subscription", **fields}


def job(name, **fields):
    return {"id": name, "cost": 1, "duration": 5, "requires": ["test"],
            "priority": 0, **fields}


class ExpiringPlanAllocation(unittest.TestCase):
    def invoke(self, raw):
        with tempfile.TemporaryDirectory() as folder:
            return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)],
                                  input=raw, capture_output=True, cwd=folder, timeout=10)

    def test_priority_then_input_order_spends_the_earliest_balance_that_fits(self):
        plans = [plan("later"), plan("soon", remaining=3, resets_at=110, free_slots=2)]
        jobs = [job("low"), job("z", priority=5, cost=2), job("a", priority=5, cost=2),
                job("medium", priority=1)]
        raw = json.dumps({"now": 100, "plans": plans, "jobs": jobs}).encode()
        result = self.invoke(raw)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertEqual(json.loads(result.stdout), {
            "assignments": [{"job": "z", "plan": "soon"},
                            {"job": "a", "plan": "later"},
                            {"job": "medium", "plan": "soon"}],
            "plans": [{"id": "later", "remaining": 3, "free_slots": 0},
                      {"id": "soon", "remaining": 0, "free_slots": 0}],
            "unassigned": [{"job": "low", "reason": "no free slots"}],
        })
        self.assertEqual(self.invoke(raw).stdout, result.stdout)


if __name__ == "__main__":
    unittest.main()
