"""Flag sudden jumps in metered usage before the invoice is final."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("meter_anomaly_report.py")


def run(data):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
            cwd=folder,
            input=data if isinstance(data, str) else json.dumps(data),
            capture_output=True,
            encoding="utf-8",
        )


def bucket(start, quantity, user="u1", factory="f1", meter="compute_minute"):
    return {
        "user_id": user,
        "factory_id": factory,
        "meter": meter,
        "start": start,
        "quantity": quantity,
    }


def config(buckets, window=3, multiplier=3, minimums=None, **extra):
    return {
        "window": window,
        "multiplier": multiplier,
        "min_increase": {"compute_minute": 10, **(minimums or {})},
        "buckets": buckets,
        **extra,
    }


class MeterAnomalyReportTests(unittest.TestCase):
    def report(self, data):
        result = run(data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_a_large_jump_above_the_baseline_is_flagged(self):
        out = self.report(config([bucket(s, 10) for s in (0, 60, 120)] + [bucket(180, 100)]))
        self.assertEqual(len(out["anomalies"]), 1)
        flagged = out["anomalies"][0]
        self.assertEqual((flagged["user_id"], flagged["factory_id"], flagged["meter"]), ("u1", "f1", "compute_minute"))
        self.assertEqual(flagged["start"], 180)
        self.assertEqual(flagged["quantity"], 100)
        self.assertEqual(flagged["baseline"], 10)
        self.assertEqual(flagged["increase"], 90)
        self.assertTrue(flagged["reason"])

    def test_a_small_increase_below_the_minimum_is_not_flagged(self):
        # 25 lies above twice the baseline, but rises only 15 against a minimum of 20.
        data = config([bucket(s, 10) for s in (0, 60, 120)] + [bucket(180, 25)],
                      multiplier=2, minimums={"compute_minute": 20})
        self.assertEqual(self.report(data)["anomalies"], [])

    def test_a_rise_under_the_multiplier_is_not_flagged(self):
        # 19 rises well past the minimum, but not past twice the baseline.
        data = config([bucket(s, 10) for s in (0, 60, 120)] + [bucket(180, 19)], multiplier=2)
        self.assertEqual(self.report(data)["anomalies"], [])

    def test_incomplete_history_produces_no_anomaly(self):
        data = config([bucket(0, 1), bucket(60, 1), bucket(120, 10000)], window=4, multiplier=2)
        self.assertEqual(self.report(data)["anomalies"], [])

    def test_one_customers_history_does_not_affect_anothers_baseline(self):
        data = config(
            [bucket(s, 1000, user="u1") for s in (0, 60, 120)]
            + [bucket(180, 1000, user="u1")]
            + [bucket(s, 10, user="u2") for s in (0, 60, 120)]
            + [bucket(180, 50, user="u2")]
        )
        anomalies = {row["user_id"]: row for row in self.report(data)["anomalies"]}
        self.assertEqual(set(anomalies), {"u2"})
        self.assertEqual(anomalies["u2"]["baseline"], 10)

    def test_each_meter_of_a_factory_uses_its_own_window(self):
        data = config(
            [bucket(s, 10, meter="agent_run") for s in (0, 60, 120)]
            + [bucket(180, 50, meter="agent_run")]
            + [bucket(s, 10) for s in (0, 60)]
        )
        anomalies = {row["meter"] for row in self.report(data)["anomalies"]}
        self.assertEqual(anomalies, {"agent_run"})

    def test_a_flagged_spike_joins_the_baseline_for_what_follows(self):
        data = config([bucket(0, 10), bucket(60, 10), bucket(120, 100), bucket(180, 300)],
                      window=2, multiplier=3, minimums={"compute_minute": 1})
        self.assertEqual([row["start"] for row in self.report(data)["anomalies"]], [120, 180])

    def test_fractional_quantities_keep_their_written_value(self):
        data = config([bucket(s, 0.5) for s in (0, 60, 120)] + [bucket(180, 4)],
                      multiplier=3, minimums={"compute_minute": 1})
        flagged = self.report(data)["anomalies"][0]
        self.assertEqual(flagged["baseline"], 0.5)
        self.assertEqual(flagged["increase"], 3.5)

    def test_buckets_out_of_order_are_read_in_time_order(self):
        data = config([bucket(120, 10), bucket(180, 100), bucket(0, 10), bucket(60, 10)])
        self.assertEqual([row["start"] for row in self.report(data)["anomalies"]], [180])

    def test_a_repeated_bucket_time_is_rejected(self):
        data = config([bucket(0, 10), bucket(0, 20), bucket(60, 10), bucket(120, 10), bucket(180, 100)])
        result = run(data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertTrue(result.stderr.strip())

    def test_the_same_time_in_another_meter_is_fine(self):
        data = config([bucket(s, 10) for s in (0, 60, 120)]
                      + [bucket(s, 10, meter="agent_run") for s in (0, 60, 120)])
        result = run(data)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_malformed_input_exits_2_with_no_stdout(self):
        bad = ["not json", "", "{", "[]", "null",
               json.dumps({"buckets": []}),
               json.dumps(config("not a list")),
               json.dumps(config([bucket(0, "lots")]))]
        for text in bad:
            result = run(text)
            self.assertEqual(result.returncode, 2, text)
            self.assertEqual(result.stdout, "")
            self.assertTrue(result.stderr.strip())


if __name__ == "__main__":
    unittest.main()
