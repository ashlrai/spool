"""Order waiting checks by the time their recent passing runs took."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("test_duration_estimate.py")


def run(check, seconds, finished_at, result="passed"):
    return {"check": check, "seconds": seconds, "finished_at": finished_at, "result": result}


class DurationEstimate(unittest.TestCase):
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

    def estimates(self, waiting, runs, limit=3, default=5):
        result = self.invoke({
            "waiting": waiting, "runs": runs, "history_limit": limit, "default_seconds": default,
        })
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)["checks"]

    def test_latest_passing_runs_by_finish_time_set_the_median_and_changed_flag(self):
        checks = self.estimates([{"id": "a", "check": "build"}], [
            run("build", 24, 40), run("build", 8, 20), run("build", 1, 60, "failed"),
            run("build", 90, 10), run("build", 0, 50, "canceled"), run("build", 10, 30),
        ])
        self.assertEqual(checks, [
            {"id": "a", "check": "build", "seconds": 10, "runs_used": 3,
             "fallback": False, "changed": True},
        ])

    def test_changed_requires_more_than_twice_the_median(self):
        checks = self.estimates([{"id": "a", "check": "lint"}], [
            run("lint", 3, 1), run("lint", 4, 2), run("lint", 8, 3),
        ])
        self.assertFalse(checks[0]["changed"])

    def test_new_and_never_passing_checks_use_the_default(self):
        waiting = [{"id": "a", "check": "new"}, {"id": "b", "check": "build"}]
        checks = self.estimates(waiting, [
            run("build", 1, 10, "failed"), run("build", 2, 20, "canceled"),
        ], default=6.5)
        self.assertEqual(checks, [
            dict(check, seconds=6.5, runs_used=0, fallback=True, changed=False)
            for check in waiting
        ])

    def test_every_id_once_longest_first_with_stable_ties_and_a_limit_per_name(self):
        checks = self.estimates([
            {"id": "z", "check": "lint"}, {"id": "y", "check": "new"},
            {"id": "x", "check": "build"}, {"id": "a", "check": "lint"},
            {"id": "b", "check": "docs"},
        ], [
            run("lint", 90, 1), run("lint", 4, 2), run("lint", 6, 3),
            run("build", 8, 1), run("build", 11, 2), run("docs", 0, 1),
            run("unused", 100, 4),
        ], limit=2)
        self.assertEqual([(c["id"], c["seconds"], c["runs_used"]) for c in checks], [
            ("x", 9.5, 2), ("z", 5, 2), ("y", 5, 0), ("a", 5, 2), ("b", 0, 1),
        ])
        self.assertFalse(checks[-1]["fallback"])

    def test_equal_finish_times_keep_input_order(self):
        checks = self.estimates([{"id": "a", "check": "lint"}], [
            run("lint", 2, 10), run("lint", 9, 10),
        ], limit=1)
        self.assertEqual(checks[0]["seconds"], 2)

    def test_fractional_median_ties_the_default(self):
        checks = self.estimates([{"id": "a", "check": "new"}, {"id": "b", "check": "lint"}], [
            run("lint", 0.1, 1), run("lint", 0.2, 2),
        ], default=0.15)
        self.assertEqual([(c["id"], c["seconds"]) for c in checks], [("a", 0.15), ("b", 0.15)])

    def test_whole_seconds_keep_their_value_beyond_float_precision(self):
        seconds = 2**53 + 1
        checks = self.estimates([{"id": "a", "check": "lint"}], [run("lint", seconds, 1)])
        self.assertEqual(checks[0]["seconds"], seconds)

    def test_no_waiting_checks(self):
        self.assertEqual(self.estimates([], [run("lint", 1, 10)]), [])

    def test_malformed_input_has_no_report(self):
        valid = {"waiting": [{"id": "a", "check": "lint"}], "runs": [],
                 "history_limit": 2, "default_seconds": 5}
        for data in (
            b"{", b"\xff", [], {}, dict(valid, waiting=None), dict(valid, runs=[None]),
            b'{"waiting":[],"runs":[],"default_seconds":1,"history_limit":1,"history_limit":2}',
            dict(valid, waiting=valid["waiting"] * 2), dict(valid, waiting=[{"id": "a"}]),
            dict(valid, waiting=[{"id": " ", "check": "lint"}]),
            dict(valid, history_limit=0), dict(valid, history_limit=True),
            dict(valid, history_limit=1.5), dict(valid, default_seconds=-1),
            dict(valid, runs=[run("lint", True, 1)]), dict(valid, runs=[run("lint", 1, -1)]),
            dict(valid, runs=[run("lint", float("nan"), 1)]),
            dict(valid, runs=[run("lint", 1, 1, "unknown")]),
        ):
            with self.subTest(data=data):
                result = self.invoke(data)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"Invalid input", result.stderr)


if __name__ == "__main__":
    unittest.main()
