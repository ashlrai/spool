"""Split running usage across billing periods through the adapter's stdin and stdout."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("meter_period_split.py")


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


def period(name, start, end, user="u1"):
    return {"user_id": user, "id": name, "start": start, "end": end}


def interval(name, start, end, user="u1", factory="f1", meter="compute_minute"):
    return {
        "id": name,
        "user_id": user,
        "factory_id": factory,
        "meter": meter,
        "start": start,
        "end": end,
    }


def where(segment):
    return segment["period"], segment["start"], segment["end"], segment["seconds"]


class MeterPeriodSplitTests(unittest.TestCase):
    def split(self, data):
        result = run(data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_an_interval_crossing_one_boundary_splits_with_the_same_seconds(self):
        out = self.split({
            "periods": [period("p2", 3600, 7200), period("p1", 0, 3600)],
            "intervals": [interval("i1", 3000, 4000)],
        })
        self.assertEqual([where(row) for row in out["segments"]],
                         [("p1", 3000, 3600, 600), ("p2", 3600, 4000, 400)])
        self.assertEqual(sum(row["seconds"] for row in out["segments"]), 1000)
        self.assertEqual(out["totals"], [
            {"user_id": "u1", "period": "p1", "meter": "compute_minute", "seconds": 600},
            {"user_id": "u1", "period": "p2", "meter": "compute_minute", "seconds": 400},
        ])
        self.assertEqual(out["unallocated"], [])

    def test_one_users_boundaries_do_not_split_another_users_interval(self):
        out = self.split({
            "periods": [period("p1", 0, 100), period("p2", 100, 200),
                        period("q1", 0, 200, user="u2")],
            "intervals": [interval("a", 0, 200), interval("b", 0, 200, user="u2")],
        })
        by_interval = {}
        for row in out["segments"]:
            by_interval.setdefault(row["interval_id"], []).append(where(row))
        self.assertEqual(by_interval["a"], [("p1", 0, 100, 100), ("p2", 100, 200, 100)])
        self.assertEqual(by_interval["b"], [("q1", 0, 200, 200)])

    def test_a_recorded_segment_is_not_emitted_again(self):
        data = {
            "periods": [period("p1", 0, 3600), period("p2", 3600, 7200)],
            "intervals": [interval("i1", 3000, 4000)],
        }
        first = self.split(data)
        self.assertEqual(len(first["segments"]), 2)
        done = [row["id"] for row in first["segments"]]
        again = self.split({**data, "recorded": done})
        self.assertEqual(again["segments"], [])
        self.assertEqual(again["totals"], [])
        part = self.split({**data, "recorded": done[:1]})
        self.assertEqual([where(row) for row in part["segments"]],
                         [("p2", 3600, 4000, 400)])

    def test_an_interval_ending_at_a_boundary_stays_in_the_earlier_period(self):
        out = self.split({
            "periods": [period("p1", 0, 3600), period("p2", 3600, 7200)],
            "intervals": [interval("i1", 3000, 3600), interval("i2", 3600, 3600)],
        })
        self.assertEqual([where(row) for row in out["segments"]],
                         [("p1", 3000, 3600, 600)])
        self.assertFalse(any(row["seconds"] == 0 for row in out["segments"]))
        self.assertEqual(out["unallocated"], [])

    def test_time_no_period_covers_is_unallocated_not_billed(self):
        out = self.split({
            "periods": [period("p1", 0, 100), period("p2", 200, 300)],
            "intervals": [interval("i1", 50, 350), interval("i2", 400, 500)],
        })
        self.assertEqual([where(row) for row in out["segments"]],
                         [("p1", 50, 100, 50), ("p2", 200, 300, 100)])
        self.assertEqual(
            [(row["interval_id"], row["start"], row["end"], row["seconds"])
             for row in out["unallocated"]],
            [("i1", 100, 200, 100), ("i1", 300, 350, 50), ("i2", 400, 500, 100)])

    def test_segment_ids_are_deterministic_and_name_their_parts(self):
        data = {
            "periods": [period("p1", 0, 100, user="u2")],
            "intervals": [interval("i9", 0, 50, user="u2")],
        }
        one, two = self.split(data), self.split(data)
        self.assertEqual(one["segments"][0]["id"], two["segments"][0]["id"])
        row = one["segments"][0]
        self.assertEqual(row["user_id"], "u2")
        self.assertEqual(row["factory_id"], "f1")
        self.assertNotEqual(
            row["id"],
            self.split({**data, "intervals": [interval("i8", 0, 50, user="u2")]})
            ["segments"][0]["id"])

    def test_overlapping_periods_of_one_user_are_rejected_but_not_of_two(self):
        bad = run({"periods": [period("a", 0, 100), period("b", 50, 150)],
                   "intervals": []})
        self.assertEqual(bad.returncode, 2)
        self.assertEqual(bad.stdout, b"")
        ok = self.split({"periods": [period("a", 0, 100),
                                     period("a", 50, 150, user="u2")],
                         "intervals": []})
        self.assertEqual(ok["segments"], [])

    def test_conflicting_intervals_with_the_same_id_are_rejected(self):
        bad = run({"periods": [period("p1", 0, 100)],
                   "intervals": [interval("i1", 0, 50), interval("i1", 0, 60)]})
        self.assertEqual(bad.returncode, 2)
        self.assertEqual(bad.stdout, b"")
        same = self.split({"periods": [period("p1", 0, 100)],
                           "intervals": [interval("i1", 0, 50), interval("i1", 0, 50)]})
        self.assertEqual(len(same["segments"]), 1)

    def test_malformed_input_exits_2_with_no_stdout(self):
        for raw in (b"not json",
                    b"[]",
                    b"{}",
                    json.dumps({"periods": "x", "intervals": []}).encode(),
                    json.dumps({"periods": [{"id": "p"}], "intervals": []}).encode(),
                    json.dumps({"periods": [], "intervals": [interval("i", 50, 40)]}).encode(),
                    json.dumps({"periods": [], "intervals": [],
                                "recorded": [7]}).encode()):
            result = run(raw)
            self.assertEqual(result.returncode, 2, raw)
            self.assertEqual(result.stdout, b"", raw)
            self.assertTrue(result.stderr, raw)


if __name__ == "__main__":
    unittest.main()
