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
        return json.loads(result.stdout)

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


if __name__ == "__main__":
    unittest.main()
