"""Exercise the idle capacity command with synthetic worker histories."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("idle_capacity.py")


def interval(start, end, state, reason=None):
    row = dict(start=start, end=end, state=state)
    if reason is not None:
        row["reason"] = reason
    return row


def run_report(data):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder,
            input=data if isinstance(data, str) else json.dumps(data),
            capture_output=True,
            encoding="utf-8",
        )


class IdleCapacityTests(unittest.TestCase):
    def test_counts_once_and_weights_totals_by_online_time(self):
        busy = interval(10, 70, "busy")
        waiting = interval(70, 74, "idle", "waiting_work")
        a = dict(id="a", intervals=[
            waiting, busy, interval(74, 110, "idle", "no_work"), busy, waiting,
        ])
        b = dict(id="b", intervals=[
            interval(30, 110, "offline"),
            interval(10, 29, "busy"),
            interval(29, 30, "idle", "waiting_work"),
        ])
        result = run_report(dict(start=10, end=110, workers=[b, a]))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        report = json.loads(result.stdout)
        self.assertEqual(report["workers"], [
            dict(id="a", busy_seconds=60, offline_seconds=0, idle_seconds=40,
                 idle_by_reason=dict(waiting_work=4, no_work=36, unknown=0),
                 unknown_seconds=0, avoidable_idle_share=0.04, target_met=True),
            dict(id="b", busy_seconds=19, offline_seconds=80, idle_seconds=1,
                 idle_by_reason=dict(waiting_work=1, no_work=0, unknown=0),
                 unknown_seconds=0, avoidable_idle_share=0.05, target_met=False),
        ])
        self.assertEqual(report["totals"], dict(
            busy_seconds=79, offline_seconds=80, idle_seconds=41,
            idle_by_reason=dict(waiting_work=5, no_work=36, unknown=0),
            unknown_seconds=0, avoidable_idle_share=5 / 120, target_met=True,
        ))
        a["intervals"].reverse()
        again = run_report(dict(start=10, end=110, workers=[a, b]))
        self.assertEqual(again.stdout, result.stdout)
