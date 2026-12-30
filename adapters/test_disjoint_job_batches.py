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


if __name__ == "__main__":
    unittest.main()
