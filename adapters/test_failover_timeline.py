"""Measure failover, handback, lost jobs and duplicate dispatches."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("failover_timeline.py")


def event(kind, at, **fields):
    return {"kind": kind, "at": at, **fields}


class FailoverTimeline(unittest.TestCase):
    def invoke(self, data):
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-B", "-S", str(PROGRAM)],
                input=data, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def report(self, events):
        result = self.invoke({"events": events})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_a_failover_in_27_seconds_is_within_budget(self):
        out = self.report([
            event("beat", 0, host="laptop"),
            event("claim", 10, host="standby"),
            event("dispatch", 27, host="standby", job="build"),
            event("job_done", 40, job="build"),
        ])
        self.assertEqual(out["failover_seconds"], 27)
        self.assertTrue(out["failover_within"])

    def test_a_failover_in_35_seconds_is_not(self):
        out = self.report([
            event("beat", 0, host="laptop"),
            event("claim", 10, host="standby"),
            event("dispatch", 35, host="standby", job="build"),
            event("job_done", 50, job="build"),
        ])
        self.assertEqual(out["failover_seconds"], 35)
        self.assertFalse(out["failover_within"])

    def test_a_job_dispatched_twice_is_counted(self):
        out = self.report([
            event("beat", 0, host="laptop"),
            event("dispatch", 1, host="laptop", job="build"),
            event("claim", 10, host="standby"),
            event("dispatch", 20, host="standby", job="build"),
            event("job_done", 30, job="build"),
        ])
        self.assertEqual(out["duplicate_jobs"], ["build"])

    def test_a_handback_is_measured_from_return_to_standby_idle(self):
        out = self.report([
            event("beat", 0, host="laptop"),
            event("claim", 10, host="standby"),
            event("dispatch", 20, host="standby", job="build"),
            event("job_done", 30, job="build"),
            event("return", 40, host="laptop"),
            event("standby_idle", 52),
        ])
        self.assertEqual(out["handback_seconds"], 12)
        self.assertTrue(out["handback_within"])


if __name__ == "__main__":
    unittest.main()
