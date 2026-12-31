"""Exercise the critical-path dispatcher with no checkout or jobs to run."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("critical_path_dispatch.py")


def job(identifier, estimate, state="waiting", depends_on=(), files=()):
    return {"id": identifier, "estimate": estimate, "state": state,
            "depends_on": list(depends_on), "files": list(files)}


def run_command(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", str(SCRIPT)],
                              input=text, text=True, capture_output=True, cwd=folder)


class CriticalPathDispatch(unittest.TestCase):
    def dispatch(self, request):
        result = run_command(json.dumps(request))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_ready_job_leading_into_a_long_chain_comes_first(self):
        result = self.dispatch({
            "busy_files": [],
            "jobs": [
                job("setup", 10, state="done"),
                job("short", 50, files=["docs"]),
                job("a", 5, depends_on=["setup"], files=["src/a"]),
                job("b", 100, depends_on=["a"], files=["src/b"]),
                job("c", 100, depends_on=["b"], files=["src/c"]),
            ],
        })
        self.assertEqual(result, {
            "ready": [{"id": "a", "priority": 205}, {"id": "short", "priority": 50}],
            "blocked": [],
            "waiting": [{"id": "b", "reason": "dependency unfinished"},
                        {"id": "c", "reason": "dependency unfinished"}],
        })

    def test_job_with_an_unfinished_dependency_is_not_ready(self):
        result = self.dispatch({
            "busy_files": [],
            "jobs": [
                job("setup", 10, state="running"),
                job("build", 30, depends_on=["setup"]),
                job("queued", 20, depends_on=["build"]),
            ],
        })
        self.assertEqual(result["ready"], [])
        self.assertEqual(result["waiting"], [
            {"id": "build", "reason": "dependency unfinished"},
            {"id": "queued", "reason": "dependency unfinished"},
        ])

    def test_job_blocked_by_a_failed_dependency_is_reported_separately(self):
        result = self.dispatch({
            "busy_files": [],
            "jobs": [
                job("setup", 10, state="failed"),
                job("build", 30, depends_on=["setup"]),
                job("ship", 20, depends_on=["build"]),
                job("docs", 15),
            ],
        })
        self.assertEqual(result["ready"], [{"id": "docs", "priority": 15}])
        self.assertEqual(result["blocked"], [
            {"id": "build", "failed": ["setup"]},
            {"id": "ship", "failed": ["setup"]},
        ])
        self.assertEqual(result["waiting"], [])

    def test_file_held_by_other_work_is_not_ready(self):
        result = self.dispatch({
            "busy_files": ["src"],
            "jobs": [job("build", 30, files=["src/a"]), job("docs", 15, files=["docs"])],
        })
        self.assertEqual(result["ready"], [{"id": "docs", "priority": 15}])
        self.assertEqual(result["waiting"],
                         [{"id": "build", "reason": "busy file"}])

    def test_ties_break_by_job_id(self):
        result = self.dispatch({
            "busy_files": [],
            "jobs": [job("z", 10), job(2, 10), job("a", 10), job(1, 10)],
        })
        self.assertEqual([entry["id"] for entry in result["ready"]],
                         [1, 2, "a", "z"])

    def test_cycle_is_rejected(self):
        for edges in ([("a", "b"), ("b", "a")], [("a", "a")]):
            with self.subTest(edges=edges):
                jobs = [job(identifier, 10, depends_on=[dep])
                        for identifier, dep in edges]
                self.assert_invalid(json.dumps({"busy_files": [], "jobs": jobs}),
                                    "cycle")

    def test_unknown_dependency_is_rejected(self):
        request = {"busy_files": [], "jobs": [job("a", 10, depends_on=["ghost"])]}
        self.assert_invalid(json.dumps(request), "unknown dependency")

    def assert_invalid(self, text, message):
        result = run_command(text)
        self.assertEqual(result.returncode, 2, result.stdout)
        self.assertEqual(result.stdout, "")
        self.assertIn(message, result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_malformed_input_exits_2_with_no_output(self):
        self.assert_invalid("{", "Invalid input")
        self.assert_invalid("[]", "object")
        self.assert_invalid('"text"', "object")

    def test_bad_jobs_reject_the_whole_request(self):
        valid = {"busy_files": [], "jobs": [job("a", 10)]}
        for bad, message in [
            (job("a", 10), "duplicate job id"),
            (job(" ", 10), "id"),
            (job(True, 10), "id"),
            (job("b", -1), "estimate"),
            (job("b", "soon"), "estimate"),
            (job("b", 10, state="paused"), "state"),
            (job("b", 10, depends_on=[None]), "depends_on"),
            ({"id": "b"}, "estimate"),
            (None, "expected an object"),
        ]:
            with self.subTest(bad=bad):
                request = {"busy_files": [], "jobs": [job("a", 10), bad]}
                self.assert_invalid(json.dumps(request), f"jobs[1]: {message}")
        for field, value in [("busy_files", "src"), ("busy_files", ["../a"]),
                             ("jobs", {})]:
            with self.subTest(field=field):
                self.assert_invalid(json.dumps({**valid, field: value}), field)

    def test_long_chain_stays_linear(self):
        count = 2000
        jobs = [job(0, 1)]
        jobs += [job(i, 1, depends_on=[i - 1]) for i in range(1, count)]
        request = json.dumps({"busy_files": [], "jobs": jobs})
        result = run_command(request)
        self.assertEqual(result.returncode, 0, result.stderr)
        ready = json.loads(result.stdout)["ready"]
        self.assertEqual(ready, [{"id": 0, "priority": count}])


if __name__ == "__main__":
    unittest.main()
