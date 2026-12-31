"""Exercise the dependency unblock plan with no checkout or jobs to run."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("dependency_unblock_plan.py")


def job(identifier, state="waiting", dependencies=(), files=()):
    return {"id": identifier, "state": state,
            "dependencies": list(dependencies), "files": list(files)}


def run_command(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", str(SCRIPT)],
                              input=text, text=True, capture_output=True, cwd=folder)


class DependencyUnblockPlan(unittest.TestCase):
    def plan(self, request):
        result = run_command(json.dumps(request))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def assert_invalid(self, text, message):
        result = run_command(text)
        self.assertEqual(result.returncode, 2, result.stdout)
        self.assertEqual(result.stdout, "")
        self.assertIn(message, result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_job_is_ready_once_its_last_dependency_merges(self):
        result = self.plan({
            "held_files": [],
            "jobs": [
                job("setup", state="merged"),
                job("build", dependencies=["setup"], files=["src/a"]),
                job("ship", dependencies=["build"], files=["src/b"]),
            ],
        })
        self.assertEqual(result["ready"], [{"id": "build"}])
        self.assertEqual(result["waiting"],
                         [{"id": "ship", "reason": "dependency unfinished"}])
        self.assertEqual(result["blocked"], [])
        self.assertEqual(result["conflicting"], [])

    def test_running_dependency_keeps_its_dependent_waiting(self):
        result = self.plan({
            "held_files": [],
            "jobs": [
                job("setup", state="running"),
                job("build", dependencies=["setup"]),
                job("queued", dependencies=["build"]),
            ],
        })
        self.assertEqual(result["ready"], [])
        self.assertEqual(result["waiting"], [
            {"id": "build", "reason": "dependency unfinished"},
            {"id": "queued", "reason": "dependency unfinished"},
        ])

    def test_failed_dependency_blocks_every_descendant_with_its_cause(self):
        result = self.plan({
            "held_files": [],
            "jobs": [
                job("setup", state="failed"),
                job("build", dependencies=["setup"]),
                job("ship", dependencies=["build"]),
                job("docs"),
            ],
        })
        self.assertEqual(result["ready"], [{"id": "docs"}])
        self.assertEqual(result["blocked"], [
            {"id": "build", "failed": ["setup"]},
            {"id": "ship", "failed": ["setup"]},
        ])
        self.assertEqual(result["waiting"], [])

    def test_canceled_dependency_blocks_its_descendants_too(self):
        result = self.plan({
            "held_files": [],
            "jobs": [
                job("setup", state="canceled"),
                job("build", dependencies=["setup"]),
            ],
        })
        self.assertEqual(result["ready"], [])
        self.assertEqual(result["blocked"], [{"id": "build", "failed": ["setup"]}])

    def test_blocked_beats_unfinished_dependencies_and_conflicts(self):
        result = self.plan({
            "held_files": ["src"],
            "jobs": [
                job("setup", state="failed"),
                job("slow", state="running"),
                job("build", dependencies=["setup", "slow"], files=["src/a"]),
            ],
        })
        self.assertEqual(result["blocked"], [{"id": "build", "failed": ["setup"]}])
        self.assertEqual(result["conflicting"], [])
        self.assertEqual(result["waiting"], [])

    def test_file_held_by_open_work_conflicts(self):
        result = self.plan({
            "held_files": ["src"],
            "jobs": [job("build", files=["src/a"]), job("docs", files=["docs"])],
        })
        self.assertEqual(result["ready"], [{"id": "docs"}])
        self.assertEqual(result["conflicting"],
                         [{"id": "build", "files": ["src/a"]}])

    def test_earlier_ready_job_holds_its_files(self):
        result = self.plan({
            "held_files": [],
            "jobs": [
                job("a", files=["src"]),
                job("b", files=["src/x"]),
                job("c", files=["docs"]),
            ],
        })
        self.assertEqual(result["ready"], [{"id": "a"}, {"id": "c"}])
        self.assertEqual(result["conflicting"], [{"id": "b", "files": ["src/x"]}])

    def test_conflicting_job_holds_nothing_for_later_jobs(self):
        result = self.plan({
            "held_files": [],
            "jobs": [
                job("a", files=["src"]),
                job("b", files=["src/x", "docs"]),
                job("c", files=["docs/guide"]),
            ],
        })
        # b never starts, so its files stay free for c.
        self.assertEqual(result["ready"], [{"id": "a"}, {"id": "c"}])
        self.assertEqual(result["conflicting"],
                         [{"id": "b", "files": ["src/x"]}])

    def test_results_sort_by_job_id(self):
        result = self.plan({
            "held_files": [],
            "jobs": [job("z"), job(2), job("a"), job(1)],
        })
        self.assertEqual([entry["id"] for entry in result["ready"]],
                         [1, 2, "a", "z"])

    def test_unknown_dependency_is_rejected(self):
        request = {"held_files": [], "jobs": [job("a", dependencies=["ghost"])]}
        self.assert_invalid(json.dumps(request), "unknown dependency")

    def test_cycle_is_rejected(self):
        for edges in ([("a", "b"), ("b", "a")], [("a", "a")]):
            with self.subTest(edges=edges):
                jobs = [job(identifier, dependencies=[dep])
                        for identifier, dep in edges]
                self.assert_invalid(json.dumps({"held_files": [], "jobs": jobs}),
                                    "cycle")

    def test_malformed_input_exits_2_with_no_output(self):
        self.assert_invalid("{", "Invalid input")
        self.assert_invalid("[]", "object")
        self.assert_invalid('"text"', "object")

    def test_bad_jobs_reject_the_whole_request(self):
        valid = {"held_files": [], "jobs": [job("a")]}
        for bad, message in [
            (job("a"), "duplicate job id"),
            (job(" "), "id"),
            (job(True), "id"),
            (job("b", state="done"), "state"),
            (job("b", dependencies=[None]), "dependencies"),
            ({"id": "b"}, "state"),
            (None, "expected an object"),
        ]:
            with self.subTest(bad=bad):
                request = {"held_files": [], "jobs": [job("a"), bad]}
                self.assert_invalid(json.dumps(request), f"jobs[1]: {message}")
        for field, value in [("held_files", "src"), ("held_files", ["../a"]),
                             ("jobs", {})]:
            with self.subTest(field=field):
                self.assert_invalid(json.dumps({**valid, field: value}), field)

    def test_long_chain_stays_linear(self):
        count = 2000
        jobs = [job(0, state="merged")]
        jobs += [job(i, dependencies=[i - 1]) for i in range(1, count)]
        request = json.dumps({"held_files": [], "jobs": jobs})
        result = run_command(request)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["ready"], [{"id": 1}])


if __name__ == "__main__":
    unittest.main()
