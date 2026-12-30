"""Check the cycle report through its JSON command line."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("job_dependency_cycles.py")


def job(identifier, *dependencies, status="waiting"):
    return {"id": identifier, "status": status, "dependencies": list(dependencies)}


def run_command(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", str(SCRIPT)],
                              input=text, text=True, capture_output=True, cwd=folder)


class JobDependencyCycles(unittest.TestCase):
    def report(self, jobs):
        result = run_command(json.dumps({"jobs": jobs}))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_two_job_cycle_and_self_dependency_block_downstream_jobs(self):
        jobs = [
            job("ship", "test", "build"),
            job("lint", "lint"),
            job("test", "lint", "parse"),
            job("parse", "build", status="running"),
            job("build", "parse"),
        ]
        cycles = [["build", "parse"], ["lint"]]
        expected = {
            "cycles": cycles,
            "affected": [{"id": "ship", "cycles": cycles},
                         {"id": "test", "cycles": cycles}],
            "missing": [],
            "ready": [],
        }
        self.assertEqual(self.report(jobs), expected)
        self.assertEqual(self.report(jobs[::-1]), expected)

    def test_overlapping_loops_form_one_component_and_pass_on_other_cycles(self):
        result = self.report([
            job(10, 2, 3), job(2, 10), job(3, 10, 4),
            job(4, 4), job(5, 2), job(6, 4),
        ])
        self.assertEqual(result["cycles"], [[2, 3, 10], [4]])
        self.assertEqual(result["affected"], [
            {"id": 5, "cycles": [[2, 3, 10], [4]]},
            {"id": 6, "cycles": [[4]]},
        ])

    def test_merged_job_breaks_cycle_and_only_satisfied_jobs_are_ready(self):
        result = self.report([
            job("ship", "build"),
            job("build", "setup"),
            job("setup", "build", "old", status="merged"),
            job("docs", "unknown", 9),
            job("index", 9),
            job(1),
        ])
        self.assertEqual(result, {
            "cycles": [], "affected": [], "missing": [9, "unknown"], "ready": [1, "build"],
        })

    def test_ten_thousand_jobs_can_wait_on_one_loop(self):
        jobs = [job(i, i + 1) for i in range(9999)] + [job(9999, 9999)]
        result = self.report(jobs)
        self.assertEqual(result["cycles"], [[9999]])
        self.assertEqual(result["affected"], [
            {"id": i, "cycles": [[9999]]} for i in range(9999)
        ])
        self.assertEqual(result["ready"], [])

    def test_closing_a_long_chain_makes_one_component(self):
        # Start at the prerequisite so one walk must visit the entire chain.
        chain = [job(i, i - 1) for i in range(1, 10000)]
        self.assertEqual(self.report([job(0)] + chain), {
            "cycles": [], "affected": [], "missing": [], "ready": [0],
        })
        self.assertEqual(self.report([job(0, 9999)] + chain), {
            "cycles": [list(range(10000))], "affected": [], "missing": [], "ready": [],
        })

    def test_malformed_input_exits_two_without_a_report(self):
        invalid = [
            "{", "[]", "{}", '{"jobs": {}, "jobs": []}', '{"jobs": [], "other": NaN}',
            json.dumps({"jobs": {}}),
        ]
        for bad in (None, job("a"), job(True), job(" "), job("b", status=None),
                    job("b", None), {"id": "b", "status": "merged"},
                    {**job("b"), "dependencies": "a"}):
            invalid.append(json.dumps({"jobs": [job("a"), bad]}))
        for text in invalid:
            with self.subTest(text=text):
                result = run_command(text)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, "")
                self.assertIn("Invalid input", result.stderr)
                self.assertNotIn("Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
