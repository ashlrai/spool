"""Meter execution records through the adapter's stdin and stdout."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("usage_interval_meter.py")
PERIODS = [
    {"id": "first", "start": 0, "end": 3600},
    {"id": "next", "start": 3600, "end": 7200},
]


def run(data):
    if not isinstance(data, (bytes, str)):
        data = json.dumps(data)
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
            cwd=folder,
            input=data.encode("utf-8") if isinstance(data, str) else data,
            capture_output=True,
        )


def event(event_id, kind, source, start, end, user="u1"):
    return {
        "event_id": event_id,
        "user_id": user,
        "kind": kind,
        "source": source,
        "start": start,
        "end": end,
    }


def total(period, hours="0", runs="0", minutes="0", user="u1"):
    return {
        "user_id": user,
        "period": period,
        "meters": {
            "hosted_factory_hour": hours,
            "agent_run": runs,
            "compute_minute": minutes,
        },
    }


class UsageIntervalMeterTests(unittest.TestCase):
    def totals(self, records, periods=PERIODS):
        result = run({"periods": periods, "records": records})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)["totals"]

    def test_split_worker_and_factory_time_at_the_boundary(self):
        records = [
            event("w", "worker", "spool", 3570, 3690),
            event("f", "factory", "hosted_coordinator", 2700, 5400),
        ]
        self.assertEqual(self.totals(records, PERIODS[::-1]), [
            total("first", hours="0.25", minutes="0.5"),
            total("next", hours="0.5", minutes="1.5"),
        ])

    def test_only_time_inside_a_period_counts(self):
        periods = [
            {"id": "a", "start": 60, "end": 120},
            {"id": "b", "start": 180, "end": 300},
            {"id": "c", "start": 300, "end": 330},
        ]
        records = [
            event("w", "worker", "spool", 0, 360),
            event("a", "attempt", "hosted", 120, 200),
        ]
        self.assertEqual(self.totals(records, periods), [
            total("a", minutes="1"), total("b", minutes="2"), total("c", minutes="0.5"),
        ])
        self.assertEqual(self.totals([], periods), [])

    def test_owned_compute_and_tokens_add_nothing(self):
        records = [
            event("w", "worker", "customer_owned", 0, 60),
            event("m", "worker", "local_model", 0, 60),
            event("s", "worker", "included_subscription", 0, 60),
            event("t", "model_tokens", "spool", 0, 60),
        ]
        self.assertEqual(self.totals(records), [total("first")])

    def test_hosted_dispatch_counts_once_at_start_even_on_owned_compute(self):
        records = [
            event("w", "worker", "customer_owned", 3590, 3650),
            event("a", "attempt", "hosted", 3590, 3650),
            event("b", "attempt", "hosted", 3600, 3600),
            event("c", "attempt", "local", 3600, 3700),
            event("d", "attempt", "hosted", 7200, 7210),
        ]
        self.assertEqual(self.totals(records), [
            total("first", runs="1"), total("next", runs="1"),
        ])

    def test_only_running_hosted_factory_time_counts(self):
        records = [
            event("a", "factory", "hosted_coordinator", 0, 900),
            event("b", "factory", "hosted_standby", 900, 1800),
            event("c", "factory", "idle_stopped", 1800, 3600),
            event("d", "factory", "local", 1800, 3600),
        ]
        self.assertEqual(self.totals(records), [total("first", hours="0.5")])

    def test_event_ids_are_unique_per_user(self):
        worker = event("w", "worker", "spool", 0, 60)
        attempt = event("a", "attempt", "hosted", 0, 60)
        other = event("w", "worker", "spool", 0, 120, user="u2")
        self.assertEqual(self.totals([other, worker, attempt, worker, attempt]), [
            total("first", runs="1", minutes="1"),
            total("first", minutes="2", user="u2"),
        ])

    def test_aggregate_seconds_before_converting_units(self):
        parts = [event(f"w{i}", "worker", "spool", i, i + 1) for i in range(60)]
        parts += [event(f"f{i}", "factory", "hosted_standby", i, i + 1) for i in range(36)]
        whole = [
            event("w", "worker", "spool", 0, 60),
            event("f", "factory", "hosted_standby", 0, 36),
        ]
        expected = [total("first", hours="0.01", minutes="1")]
        self.assertEqual(self.totals(parts), expected)
        self.assertEqual(self.totals(whole), expected)

    def test_parallel_workers_each_contribute_their_seconds(self):
        records = [event(key, "worker", "spool", 0, 10) for key in ("a", "b")]
        self.assertEqual(self.totals(records), [
            total("first", minutes="0.3333333333333333333333333333"),
        ])

    def assert_invalid(self, data, reason):
        result = run(data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertIn(reason, result.stderr.decode("utf-8"))
        self.assertNotIn(b"Traceback", result.stderr)

    def test_conflicting_duplicate_rejects_the_entire_batch(self):
        worker = event("w", "worker", "spool", 0, 60)
        changed = dict(worker, source="customer_owned")
        self.assert_invalid({"periods": PERIODS, "records": [worker, changed]}, "conflict")

    def test_repeated_source_cannot_turn_owned_time_into_paid_time(self):
        self.assert_invalid(
            '{"periods":[{"id":"p","start":0,"end":60}], "records":['
            '{"event_id":"e","user_id":"u1","kind":"worker","start":0,"end":60,'
            '"source":"customer_owned","source":"spool"}]}',
            "duplicate",
        )

    def test_malformed_input_exits_two_without_output(self):
        worker = event("w", "worker", "spool", 0, 60)
        for data, reason in (
            ("{", "JSON"),
            (b'{"periods":[],"records":[],"extra":"\xff"}', "JSON"),
            ('{"periods":[],"records":[],"extra":NaN}', "JSON"),
            ([], "object"),
            ({}, "periods"),
            ({"periods": PERIODS, "records": {}}, "records"),
            ({"periods": PERIODS, "records": [worker, {}]}, "event_id"),
            ({"periods": PERIODS, "records": [dict(worker, start=False)]}, "start"),
            ({"periods": PERIODS, "records": [dict(worker, end=-1)]}, "end"),
            ({"periods": PERIODS, "records": [dict(worker, start=75)]}, "end"),
            ({"periods": PERIODS, "records": [dict(worker, end=0)]}, "end"),
            ({"periods": PERIODS, "records": [dict(worker, user_id="")]}, "user_id"),
            ({"periods": PERIODS, "records": [dict(worker, source="unknown")]}, "source"),
            ({"periods": [PERIODS[0], dict(PERIODS[1], start=3599)], "records": []}, "overlap"),
            ({"periods": [PERIODS[0], dict(PERIODS[1], id="first")], "records": []}, "id"),
        ):
            with self.subTest(data=data):
                self.assert_invalid(data, reason)


if __name__ == "__main__":
    unittest.main()
