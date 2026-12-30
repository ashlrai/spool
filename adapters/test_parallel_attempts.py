"""Keep the best verified attempt of each job, and drop the rest."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("parallel_attempts.py")


def attempt(identifier, lines, seconds, checks=True, reverted=False, worker="ann"):
    return {
        "id": identifier,
        "worker": worker,
        "checks_passed": checks,
        "reverted": reverted,
        "seconds": seconds,
        "lines_changed": lines,
    }


class ParallelAttempts(unittest.TestCase):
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

    def report(self, jobs):
        result = self.invoke({"jobs": jobs})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_a_verified_smaller_change_is_kept_over_a_larger_one(self):
        out = self.report([{
            "id": "fix",
            "attempts": [attempt("big", 40, 10), attempt("small", 12, 30)],
        }])
        job = out["jobs"][0]
        self.assertEqual(job["kept"], "small")
        self.assertEqual(job["dropped"], ["big"])

    def test_an_attempt_whose_checks_failed_is_never_kept(self):
        out = self.report([{
            "id": "fix",
            "attempts": [attempt("failed", 1, 1, checks=False), attempt("ok", 20, 20)],
        }])
        job = out["jobs"][0]
        self.assertEqual(job["kept"], "ok")
        self.assertEqual(job["dropped"], ["failed"])

    def test_a_reverted_attempt_is_never_kept(self):
        out = self.report([{
            "id": "fix",
            "attempts": [attempt("gone", 1, 1, reverted=True), attempt("ok", 20, 20)],
        }])
        job = out["jobs"][0]
        self.assertEqual(job["kept"], "ok")
        self.assertEqual(job["dropped"], ["gone"])

    def test_a_job_with_no_verified_attempt_keeps_none(self):
        out = self.report([{
            "id": "fix",
            "attempts": [attempt("failed", 1, 1, checks=False)],
        }])
        job = out["jobs"][0]
        self.assertIsNone(job["kept"])
        self.assertTrue(job["why"])
        self.assertEqual(job["dropped"], ["failed"])


if __name__ == "__main__":
    unittest.main()
