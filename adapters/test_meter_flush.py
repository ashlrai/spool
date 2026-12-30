"""Plan usage flushes without sending them twice."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("meter_flush.py")


def run(data):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder,
            input=data if isinstance(data, str) else json.dumps(data),
            capture_output=True,
            encoding="utf-8",
        )


def rec(sequence, units=1):
    return {
        "user_id": "u1",
        "meter": "agent_run",
        "period": "2026-12",
        "sequence": sequence,
        "units": units,
    }


class MeterFlushTests(unittest.TestCase):
    def plan(self, **fields):
        row = dict(now=100, last_flush=0, period_end=10_000, records=[rec(1)], flushed=[])
        row.update(fields)
        result = run(row)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_no_flush_before_300_seconds_unless_the_period_ended(self):
        out = self.plan(now=299, last_flush=0, period_end=10_000)
        self.assertFalse(out["due"])
        self.assertEqual(out["records"], [])

    def test_a_flush_lists_each_new_record_once(self):
        out = self.plan(now=300, records=[rec(1), rec(1), rec(2)])
        self.assertTrue(out["due"])
        self.assertEqual([row["sequence"] for row in out["records"]], [1, 2])

    def test_a_repeated_plan_after_a_recorded_flush_lists_nothing_already_flushed(self):
        first = self.plan(now=300, records=[rec(1), rec(2)])
        again = self.plan(now=600, last_flush=300, records=[rec(1), rec(2), rec(3)], flushed=first["records"])
        self.assertEqual([row["sequence"] for row in again["records"]], [3])

    def test_period_end_flushes_even_when_the_interval_has_not_passed(self):
        out = self.plan(now=50, last_flush=0, period_end=50, records=[rec(1)])
        self.assertTrue(out["due"])
        self.assertEqual(len(out["records"]), 1)

    def test_bad_input_fails_with_nothing_on_stdout(self):
        result = run("not json")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertTrue(result.stderr.strip())


if __name__ == "__main__":
    unittest.main()
