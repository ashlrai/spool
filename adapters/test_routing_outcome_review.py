"""Exercise the routing report through its standard input and output."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("routing_outcome_review.py")


def attempt(key, **changes):
    return {
        "id": key, "family": "build", "route": "local", "seconds": 300,
        "merged": True, "verified": True, "reverted": False, **changes,
    }


def group(family, route, count, successes, seconds):
    return [
        attempt(f"{family}-{route}-{i}", family=family, route=route,
                verified=i < successes, seconds=seconds)
        for i in range(count)
    ]


class RoutingOutcomeReviewTests(unittest.TestCase):
    def command(self, raw):
        with tempfile.TemporaryDirectory() as folder:
            return subprocess.run(
                [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
                input=raw, capture_output=True, text=True, cwd=folder, timeout=10,
            )

    def report(self, attempts):
        result = self.command(json.dumps({"attempts": attempts}))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        report = json.loads(result.stdout)
        self.assertEqual(result.stdout, json.dumps(report, sort_keys=True, allow_nan=False) + "\n")
        return report

    def test_only_verified_merges_that_stay_count_but_all_attempts_take_time(self):
        rows = [
            attempt("one"),
            attempt("two"),
            attempt("open", seconds=600, merged=False),
            attempt("unchecked", seconds=900, verified=False),
            attempt("undone", seconds=1500, reverted=True),
            attempt("one"),
        ]
        report = self.report(rows)
        self.assertEqual(report["recommendations"], {"build": "local"})
        route, = report["routes"]
        self.assertAlmostEqual(route["wilson_lower_bound"], 0.11761823)
        self.assertEqual(route["attempts"], 5)
        self.assertEqual(route["successes"], 2)
        self.assertEqual(route["reversions"], 1)
        self.assertEqual(route["verified_results_per_hour"], 2)

    def test_rank_each_family_by_rate_then_wilson_bound_then_name(self):
        rows = (
            group("test", "slow", 5, 5, 300)
            + group("test", "fast", 5, 2, 60)
            + group("build", "second", 10, 6, 300)
            + group("build", "first", 10, 6, 300)
            + group("build", "fast", 5, 3, 300)
            + group("build", "trial", 4, 4, 1)
        )
        report = self.report(rows)
        self.assertEqual(report, self.report(rows[::-1]))
        self.assertEqual(report["recommendations"], {"build": "first", "test": "fast"})
        routes = report["routes"]
        self.assertEqual([(r["family"], r["route"]) for r in routes], [
            ("build", "fast"), ("build", "first"), ("build", "second"),
            ("build", "trial"), ("test", "fast"), ("test", "slow"),
        ])
        self.assertAlmostEqual(routes[0]["wilson_lower_bound"], 0.23071993)
        self.assertAlmostEqual(routes[1]["wilson_lower_bound"], 0.31266955)

    def test_equal_decimal_totals_leave_the_tie_to_the_route_name(self):
        first = group("test", "first", 5, 5, 0)
        second = group("test", "second", 5, 5, 0)
        first[0]["seconds"], first[1]["seconds"] = 0.1, 0.2
        second[0]["seconds"] = 0.3
        report = self.report(first + second)
        self.assertEqual(report["recommendations"], {"test": "first"})
        self.assertEqual([r["verified_results_per_hour"] for r in report["routes"]],
                         [60000, 60000])

    def test_all_failure_routes_tie_at_zero_regardless_of_sample_size(self):
        rows = group("test", "first", 5, 0, 1) + group("test", "second", 11, 0, 1)
        report = self.report(rows)
        self.assertEqual(report["recommendations"], {"test": "first"})
        self.assertEqual([r["wilson_lower_bound"] for r in report["routes"]], [0, 0])

    def test_large_finite_times_still_give_a_rate(self):
        report = self.report(group("build", "local", 5, 5, 1e308))
        self.assertEqual(report["routes"][0]["verified_results_per_hour"], 3.6e-305)

    def test_zero_time_and_repeats_cannot_qualify_but_zero_successes_can(self):
        few = group("build", "short", 4, 4, 1)
        rows = (few + [few[0]] + group("build", "zero", 5, 5, 0)
                + group("test", "failed", 5, 0, 0.5))
        report = self.report(rows)
        self.assertEqual(report["recommendations"], {"build": None, "test": "failed"})
        short, zero, failed = report["routes"]
        self.assertEqual(short["attempts"], 4)
        self.assertIsNone(zero["verified_results_per_hour"])
        self.assertEqual(failed["verified_results_per_hour"], 0)
        self.assertEqual(failed["wilson_lower_bound"], 0)

    def test_empty_history(self):
        self.assertEqual(self.report([]), {"recommendations": {}, "routes": []})

    def refused(self, raw, message):
        result = self.command(raw)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertIn(message, result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_conflicting_ids_anywhere_in_the_input_fail_the_whole_report(self):
        for change in (dict(family="test"), dict(route="other"), dict(seconds=301),
                       dict(verified=False), dict(reverted=True)):
            with self.subTest(change=change):
                self.refused(json.dumps({"attempts": [attempt(1), attempt(1, **change)]}),
                             "same id")

    def test_reject_malformed_json_and_wrong_shapes(self):
        for raw, message in [
            ("{", "Invalid routing input"),
            ('{"attempts": [], "attempts": []}', "duplicate"),
            ("[]", "attempts"),
            ("{}", "attempts"),
            ('{"attempts": {}}', "attempts"),
            ('{"attempts": [null]}', "object"),
        ]:
            with self.subTest(raw=raw):
                self.refused(raw, message)

    def test_validate_every_field_even_on_a_repeat(self):
        for field in attempt("one"):
            with self.subTest(missing=field):
                incomplete = attempt("one")
                del incomplete[field]
                self.refused(json.dumps({"attempts": [incomplete]}), field)
        for field, value in [
            ("id", True), ("family", " "), ("route", []),
            ("merged", 1), ("verified", "true"), ("reverted", 0),
            ("seconds", True), ("seconds", "60"), ("seconds", -0.5),
        ]:
            with self.subTest(field=field, value=value):
                rows = [attempt(1), {**attempt(1), field: value}]
                self.refused(json.dumps({"attempts": rows}), field)

    def test_reject_nonfinite_seconds_including_overflow(self):
        for number in ("NaN", "Infinity", "-Infinity", "1e999"):
            with self.subTest(number=number):
                raw = json.dumps({"attempts": [attempt("one", seconds="number")]})
                self.refused(raw.replace('"number"', number), "finite")


if __name__ == "__main__":
    unittest.main()
