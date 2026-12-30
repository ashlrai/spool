"""Exercise the batch planner with no checkout or jobs to run."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("disjoint_job_batches.py")


def job(identifier, *files, depends_on=()):
    return {"id": identifier, "files": list(files), "depends_on": list(depends_on)}


def run_command(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", str(SCRIPT)],
                              input=text, text=True, capture_output=True, cwd=folder)


class DisjointJobBatches(unittest.TestCase):
    def plan(self, request):
        result = run_command(json.dumps(request))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_later_jobs_fill_the_batch_in_order(self):
        request = json.dumps({
            "capacity": 3,
            "busy_files": ["./docs/guide"],
            "completed": ["setup"],
            "jobs": [
                job("build", "src/a", "lib/core", depends_on=["setup"]),
                job("wait", "tests", depends_on=["setup", "build"]),
                job("docs", "examples", "docs"),
                job("overlap", "tests", "lib/core/file"),
                job("same", "./src/a"),
                job("test", "tests", "src/ab"),
                job("example", "examples"),
                job("later", "other"),
            ],
        })
        result = run_command(request)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), {
            "selected": ["build", "test", "example"],
            "skipped": [
                {"id": "wait", "reason": "dependency not completed"},
                {"id": "docs", "reason": "busy file"},
                {"id": "overlap", "reason": "conflict with selected job"},
                {"id": "same", "reason": "conflict with selected job"},
                {"id": "later", "reason": "capacity reached"},
            ],
        })
        self.assertEqual(run_command(request).stdout, result.stdout)

    def test_paths_conflict_in_both_directions_at_component_boundaries(self):
        result = self.plan({
            "capacity": 8,
            "busy_files": ["./src//a/", "docs/./index"],
            "completed": [],
            "jobs": [
                job("same", "src/a"),
                job("child", r"src\a\file"),
                job("parent", "docs"),
                job("prefix", "src/ab", "lib/one", "./lib/one/test"),
                job("ancestor", "lib"),
                job("descendant", "lib//one/./file"),
                job("sibling", "lib/two", "src/a..b"),
            ],
        })
        self.assertEqual(result, {
            "selected": ["prefix", "sibling"],
            "skipped": [
                {"id": "same", "reason": "busy file"},
                {"id": "child", "reason": "busy file"},
                {"id": "parent", "reason": "busy file"},
                {"id": "ancestor", "reason": "conflict with selected job"},
                {"id": "descendant", "reason": "conflict with selected job"},
            ],
        })

    def test_large_batch_preserves_integer_ids_and_input_order(self):
        order = list(reversed(range(1000)))
        result = self.plan({
            "capacity": len(order),
            "busy_files": [],
            "completed": [1000],
            "jobs": [job(i, f"src/{i}", depends_on=[1000]) for i in order],
        })
        self.assertEqual(result, {"selected": order, "skipped": []})

    def test_empty_queue(self):
        result = self.plan({"capacity": 1, "busy_files": [], "completed": [], "jobs": []})
        self.assertEqual(result, {"selected": [], "skipped": []})

    def assert_invalid(self, text, message):
        result = run_command(text)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertIn(message, result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_bad_paths_in_busy_files_and_waiting_jobs(self):
        for path in ("/src/a", r"C:\src\a", "./C:/src/a", r"\\host\share\a", "../a", "src/../a",
                     r"src\..\a", "", "a\0b", None):
            with self.subTest(path=path):
                request = {"capacity": 1, "busy_files": [path], "completed": [], "jobs": []}
                self.assert_invalid(json.dumps(request), "busy_files[0]")
                request["busy_files"] = []
                request["jobs"] = [job("wait", "ok", path, depends_on=["missing"])]
                self.assert_invalid(json.dumps(request), "jobs[0]: files[1]")

    def test_invalid_jobs_after_capacity_still_reject_the_whole_request(self):
        for invalid, message in [
            (job("a", "other"), "duplicate job id"),
            (job("b"), "at least one file"),
            (job(" ", "other"), "id"),
            (job(True, "other"), "id"),
            ({"id": "b", "files": ["other"]}, "depends_on"),
            ({"id": "b", "files": "other", "depends_on": []}, "files"),
            (job("b", "other", depends_on=[None]), "depends_on"),
            (None, "expected an object"),
        ]:
            with self.subTest(invalid=invalid):
                request = {"capacity": 1, "busy_files": [], "completed": [],
                           "jobs": [job("a", "one"), invalid]}
                self.assert_invalid(json.dumps(request), f"jobs[1]: {message}")

    def test_bad_request_fields(self):
        valid = {"capacity": 1, "busy_files": [], "completed": [], "jobs": []}
        for field, value in [
            ("capacity", 0), ("capacity", -1), ("capacity", 1.0), ("capacity", True),
            ("busy_files", "src"), ("completed", {}), ("completed", [False]), ("jobs", {}),
        ]:
            with self.subTest(field=field, value=value):
                self.assert_invalid(json.dumps({**valid, field: value}), field)
        for field in valid:
            with self.subTest(missing=field):
                request = valid.copy()
                del request[field]
                self.assert_invalid(json.dumps(request), field)

    def test_malformed_json(self):
        self.assert_invalid("{", "Invalid input")
        self.assert_invalid("[]", "object")
        fields = '"capacity": 1, "busy_files": [], "jobs": [], "completed": []'
        self.assert_invalid('{"busy_files": ["src"],' + fields + '}', "duplicate")
        self.assert_invalid('{"extra": NaN,' + fields + '}', "NaN")


if __name__ == "__main__":
    unittest.main()
