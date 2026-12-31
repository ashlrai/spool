"""Decide hosted dispatch against a hard spend cap."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("spend_cap_guard.py")


def run(data):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder,
            input=data if isinstance(data, str) else json.dumps(data),
            capture_output=True,
            encoding="utf-8",
        )


def ask(**fields):
    row = dict(cap=10, overage_owed=0, credit_left=0, next_unit_cost=1, own_compute=False)
    row.update(fields)
    result = run(row)
    return result


class SpendCapGuardTests(unittest.TestCase):
    def answer(self, **fields):
        result = ask(**fields)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_a_unit_that_fits_is_allowed(self):
        out = self.answer(overage_owed=8, next_unit_cost=2)
        self.assertTrue(out["allowed"])
        self.assertEqual(out["cap"], 10)

    def test_a_unit_that_would_pass_the_cap_is_refused(self):
        out = self.answer(overage_owed=9, next_unit_cost=2)
        self.assertFalse(out["allowed"])
        self.assertEqual(out["reason"], "spend_cap")
        self.assertEqual(out["cap"], 10)

    def test_credit_lets_a_unit_through_that_would_otherwise_pass(self):
        refused = self.answer(overage_owed=9, next_unit_cost=2, credit_left=0)
        self.assertFalse(refused["allowed"])
        allowed = self.answer(overage_owed=9, next_unit_cost=2, credit_left=2)
        self.assertTrue(allowed["allowed"])
        self.assertEqual(allowed["cap"], 10)

    def test_own_compute_work_is_always_allowed(self):
        out = self.answer(overage_owed=100, next_unit_cost=50, own_compute=True)
        self.assertTrue(out["allowed"])
        self.assertEqual(out["cap"], 10)
        self.assertNotIn("reason", out)

    def test_the_cap_in_the_answer_equals_the_cap_in_the_input(self):
        out = self.answer(cap=7, overage_owed=7, next_unit_cost=1)
        self.assertEqual(out["cap"], 7)
        self.assertFalse(out["allowed"])

    def test_bad_input_fails_with_nothing_on_stdout(self):
        result = run("not json")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertTrue(result.stderr.strip())


if __name__ == "__main__":
    unittest.main()
