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
    def read(self, *workers, start=0, end=100):
        result = run_report(dict(start=start, end=end, workers=workers))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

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

    def test_gaps_before_between_and_after_intervals_are_uncovered(self):
        report = self.read(
            dict(id="a", intervals=[
                interval(10, 60, "busy"), interval(80, 90, "idle", "waiting_work"),
            ]),
            dict(id="b", intervals=[interval(0, 100, "busy")]),
        )
        a, b = report["workers"]
        self.assertIs(b["target_met"], True)
        for row, online in [(a, 60), (report["totals"], 160)]:
            self.assertEqual(row["unknown_seconds"], 40)
            self.assertEqual(row["idle_seconds"], 10)
            self.assertEqual(row["idle_by_reason"]["unknown"], 0)
            self.assertEqual(row["avoidable_idle_share"], 10 / online)
            self.assertIsNone(row["target_met"])

    def test_unknown_reason_is_idle_but_prevents_a_verdict(self):
        report = self.read(
            dict(id="a", intervals=[
                interval(0, 96, "busy"),
                interval(96, 97, "idle", "waiting_work"),
                interval(97, 100, "idle", "unknown"),
            ]),
            dict(id="b", intervals=[interval(0, 100, "busy")]),
        )
        for row, online in [(report["workers"][0], 100), (report["totals"], 200)]:
            self.assertEqual(row["unknown_seconds"], 0)
            self.assertEqual(row["idle_seconds"], 4)
            self.assertEqual(row["idle_by_reason"]["unknown"], 3)
            self.assertEqual(row["avoidable_idle_share"], 1 / online)
            self.assertIsNone(row["target_met"])

    def test_no_online_time_has_no_share_or_verdict(self):
        offline = dict(id="a", intervals=[interval(0, 100, "offline")])
        missing = dict(id="b", intervals=[])
        for workers, uncovered in [((), 0), ((offline,), 0), ((missing,), 100)]:
            report = self.read(*workers)
            for row in [*report["workers"], report["totals"]]:
                self.assertEqual(row["unknown_seconds"], uncovered)
                self.assertIsNone(row["avoidable_idle_share"])
                self.assertIsNone(row["target_met"])

        no_work = dict(id="c", intervals=[interval(0, 100, "idle", "no_work")])
        totals = self.read(offline, no_work)["totals"]
        self.assertEqual(totals["avoidable_idle_share"], 0)
        self.assertIs(totals["target_met"], True)
        self.assertIsNone(self.read(missing, no_work)["totals"]["target_met"])

    def test_fractional_seconds_at_the_strict_cutoff(self):
        worker = dict(id="a", intervals=[
            interval(0.1, 0.11, "idle", "waiting_work"), interval(0.11, 0.3, "busy"),
        ])
        report = self.read(worker, start=0.1, end=0.3)
        for row in [report["workers"][0], report["totals"]]:
            self.assertEqual(row["idle_seconds"], 0.01)
            self.assertEqual(row["busy_seconds"], 0.19)
            self.assertEqual(row["avoidable_idle_share"], 0.05)
            self.assertIs(row["target_met"], False)
