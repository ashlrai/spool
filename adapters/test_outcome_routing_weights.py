"""Exercise per-customer routing weight updates through standard input and output."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("outcome_routing_weights.py")


def route(route_id, kind="build", weight=1):
    return {"id": route_id, "kind": kind, "weight": weight}


def outcome(key, **changes):
    return {"id": key, "user": "u1", "route": "fast", "kind": "build",
            "checks_passed": True, "merged": True, "reverted": False,
            "seconds": 300, **changes}


class OutcomeRoutingWeightsTests(unittest.TestCase):
    def command(self, raw):
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
                input=raw, capture_output=True, text=True, cwd=folder, timeout=10,
            )
            self.assertEqual(os.listdir(folder), [])
            return result

    def update(self, routes, outcomes, user="u1"):
        data = {"user": user, "routes": routes, "outcomes": outcomes}
        result = self.command(json.dumps(data))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        report = json.loads(result.stdout)
        self.assertEqual(result.stdout,
                         json.dumps(report, sort_keys=True, allow_nan=False) + "\n")
        return report

    def test_verified_outcomes_increase_a_routes_relative_weight(self):
        routes = [route("fast"), route("slow")]
        rows = [outcome(f"f{i}", seconds=300) for i in range(3)]
        rows += [outcome("s0", route="slow", seconds=3600)]
        report = self.update(routes, rows)
        weights = report["weights"]["build"]
        self.assertAlmostEqual(weights["fast"], 16 / 21)
        self.assertAlmostEqual(weights["slow"], 5 / 21)
        self.assertGreater(weights["fast"], weights["slow"])
        self.assertAlmostEqual(sum(weights.values()), 1)
        self.assertEqual(report["counts"]["build"],
                         {"fast": {"outcomes": 3, "successes": 3},
                          "slow": {"outcomes": 1, "successes": 1}})

    def test_failed_or_reverted_outcomes_do_not_count_as_successes(self):
        routes = [route("good"), route("bad")]
        rows = [
            outcome("g1", route="good", seconds=600),
            outcome("b1", route="bad", checks_passed=False, seconds=600),
            outcome("b2", route="bad", merged=False, seconds=600),
            outcome("b3", route="bad", reverted=True, seconds=600),
        ]
        report = self.update(routes, rows)
        weights = report["weights"]["build"]
        self.assertAlmostEqual(weights["good"], 0.72)
        self.assertAlmostEqual(weights["bad"], 0.28)
        self.assertEqual(report["counts"]["build"]["bad"],
                         {"outcomes": 3, "successes": 0})
        self.assertEqual(report["counts"]["build"]["good"],
                         {"outcomes": 1, "successes": 1})

    def test_each_job_kind_is_normalized_on_its_own(self):
        routes = [route("a", "build"), route("b", "build"),
                  route("x", "review"), route("y", "review")]
        rows = [outcome("a1", route="a", seconds=100),
                outcome("x1", route="x", kind="review", seconds=3000)]
        report = self.update(routes, rows)
        for kind in ("build", "review"):
            self.assertAlmostEqual(sum(report["weights"][kind].values()), 1)
        build, review = report["weights"]["build"], report["weights"]["review"]
        self.assertAlmostEqual(build["a"], 72 / 109)
        self.assertAlmostEqual(build["b"], 37 / 109)
        self.assertAlmostEqual(review["x"], 12 / 23)
        self.assertAlmostEqual(review["y"], 11 / 23)

    def test_pending_outcomes_are_ignored_but_still_deduplicated(self):
        routes = [route("fast"), route("slow")]
        rows = [
            outcome("open", merged=None, reverted=None, seconds=None),
            outcome("checking", checks_passed=None, merged=None, seconds=None),
            outcome("open", merged=None, reverted=None, seconds=None),
            outcome("done", route="slow"),
        ]
        report = self.update(routes, rows)
        self.assertEqual(report["counts"]["build"]["fast"],
                         {"outcomes": 0, "successes": 0})
        self.assertEqual(report["counts"]["build"]["slow"],
                         {"outcomes": 1, "successes": 1})

    def test_identical_repeats_count_once(self):
        routes = [route("fast")]
        report = self.update(routes, [outcome("o1"), outcome("o1")])
        self.assertEqual(report["counts"]["build"]["fast"],
                         {"outcomes": 1, "successes": 1})
        self.assertEqual(report["weights"]["build"], {"fast": 1.0})

    def refused(self, raw, message):
        result = self.command(raw)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertIn(message, result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_another_customers_outcomes_are_rejected(self):
        data = {"user": "u1", "routes": [route("fast")],
                "outcomes": [outcome("o1", user="u2")]}
        self.refused(json.dumps(data), "another user")
        data["outcomes"] = [outcome("o1")]
        del data["outcomes"][0]["user"]
        self.refused(json.dumps(data), "user")

    def test_conflicting_duplicate_ids_fail_the_whole_update(self):
        for change in (dict(seconds=301), dict(route="other"), dict(reverted=True)):
            with self.subTest(change=change):
                data = {"user": "u1", "routes": [route("fast"), route("other")],
                        "outcomes": [outcome(1), outcome(1, **change)]}
                self.refused(json.dumps(data), "same id")

    def test_malformed_input_exits_2_with_no_standard_output(self):
        base = {"user": "u1", "routes": [route("fast")], "outcomes": []}
        repeated = '{"user":"u1","user":"u2","routes":[],"outcomes":[]}'
        for raw, message in [
            ("{", "Invalid routing weight input"),
            ("[]", "object"),
            ("{}", "user"),
            (repeated, "duplicate"),
            (json.dumps({**base, "routes": {}}), "routes"),
            (json.dumps({**base, "outcomes": {}}), "outcomes"),
            (json.dumps({**base, "routes": [{"id": "fast", "kind": "build"}]}), "weight"),
            (json.dumps({**base, "routes": [{"id": "fast", "kind": "build",
                                             "weight": -1}]}), "weight"),
            (json.dumps({**base, "outcomes": [{"id": 1, "user": "u1",
                                               "route": "ghost", "kind": "build",
                                               "checks_passed": True, "merged": True,
                                               "reverted": False, "seconds": 1}]}),
             "route"),
            (json.dumps({**base, "outcomes": [outcome("o1", kind="review")]}), "kind"),
            (json.dumps({**base, "outcomes": [outcome("o1", reverted=True,
                                                      merged=False)]}), "reverted"),
            (json.dumps({**base, "outcomes": [outcome("o1", seconds=-1)]}), "seconds"),
            (json.dumps({**base, "outcomes": [outcome("o1", checks_passed=1)]}),
             "checks_passed"),
        ]:
            with self.subTest(raw=raw):
                self.refused(raw, message)

    def test_nonfinite_seconds_and_weight_are_rejected(self):
        base = {"user": "u1", "routes": [route("fast")], "outcomes": []}
        for number in ("NaN", "Infinity", "-Infinity", "1e999"):
            with self.subTest(number=number, field="weight"):
                raw = json.dumps({**base, "routes": [{"id": "f", "kind": "build",
                                                      "weight": "number"}]})
                self.refused(raw.replace('"number"', number), "finite")
            with self.subTest(number=number, field="seconds"):
                raw = json.dumps({**base, "outcomes": [outcome("o1", seconds="number")]})
                self.refused(raw.replace('"number"', number), "finite")


if __name__ == "__main__":
    unittest.main()
