"""Exercise failed-batch bisection with synthetic change IDs."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("failed_batch_bisect.py")


def run_command(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", str(SCRIPT)],
                              input=text, text=True, capture_output=True, cwd=folder)


class FailedBatchBisect(unittest.TestCase):
    def plan(self, request):
        result = run_command(json.dumps(request))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_failed_batch_of_four_proposes_two_halves(self):
        result = self.plan({"failed": ["a", "b", "c", "d"], "results": []})
        self.assertEqual(result, {"batches": [["a", "b"], ["c", "d"]], "causes": []})

    def test_known_passing_half_is_skipped(self):
        result = self.plan({
            "failed": ["a", "b", "c", "d"],
            "results": [{"members": ["a", "b"], "passed": True}],
        })
        self.assertEqual(result, {"batches": [["c", "d"]], "causes": []})

    def test_failed_single_change_is_named_as_the_cause(self):
        result = self.plan({"failed": ["c"], "results": []})
        self.assertEqual(result, {"batches": [], "causes": ["c"]})

    def test_odd_batch_splits_with_the_larger_half_first(self):
        result = self.plan({"failed": ["a", "b", "c"], "results": []})
        self.assertEqual(result, {"batches": [["a", "b"], ["c"]], "causes": []})

    def assert_invalid(self, text, message):
        result = run_command(text)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertIn(message, result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_malformed_input_exits_2_with_nothing_on_stdout(self):
        self.assert_invalid("{", "Invalid input")
        self.assert_invalid("[]", "object")
        self.assert_invalid('{"failed": ["a"], "failed": ["b"], "results": []}', "duplicate")
        self.assert_invalid('{"failed": ["a"], "results": [], "extra": NaN}', "NaN")
        self.assert_invalid(json.dumps({"failed": [], "results": []}), "failed")
        self.assert_invalid(json.dumps({"failed": ["a", "a"], "results": []}), "unique")
        self.assert_invalid(json.dumps({"failed": ["a"], "results": {}}), "results")
        self.assert_invalid(json.dumps({
            "failed": ["a", "b"],
            "results": [{"members": ["a"], "passed": 1}],
        }), "boolean")


if __name__ == "__main__":
    unittest.main()
