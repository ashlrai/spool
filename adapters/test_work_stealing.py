"""Exercise work stealing with no workers or jobs to run."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("work_stealing.py")


def job(identifier, *files, requires=()):
    return {"id": identifier, "files": list(files), "requires": list(requires)}


def worker(identifier, capabilities=(), running=(), queued=()):
    return {"id": identifier, "capabilities": list(capabilities),
            "running": list(running), "queued": list(queued)}


def run_command(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", str(SCRIPT)],
                              input=text, text=True, capture_output=True, cwd=folder)


class WorkStealing(unittest.TestCase):
    def plan(self, request):
        result = run_command(json.dumps(request))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_idle_compatible_worker_receives_a_queued_job(self):
        request = json.dumps({
            "workers": [
                worker("busy", ["cpu"], running=["active"], queued=["next", "last"]),
                worker("free", ["cpu"]),
            ],
            "jobs": [
                job("active", "src/run", requires=["cpu"]),
                job("next", "src/next", requires=["cpu"]),
                job("last", "src/last", requires=["cpu"]),
            ],
            "reserved_files": [],
        })
        result = run_command(request)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), {
            "moves": [{"job": "next", "from": "busy", "to": "free"}],
            "stayed": [{"job": "last", "worker": "busy"}],
        })
        self.assertEqual(run_command(request).stdout, result.stdout)

    def test_running_jobs_never_move(self):
        result = self.plan({
            "workers": [
                worker("busy", ["cpu"], running=["active"]),
                worker("free", ["cpu"]),
            ],
            "jobs": [job("active", "src/run")],
            "reserved_files": [],
        })
        self.assertEqual(result, {"moves": [], "stayed": []})

    def test_incompatible_workers_receive_nothing(self):
        result = self.plan({
            "workers": [
                worker("busy", ["gpu"], running=["active"], queued=["cuda"]),
                worker("free", ["cpu"]),
            ],
            "jobs": [
                job("active", "src/run"),
                job("cuda", "src/cuda", requires=["gpu"]),
            ],
            "reserved_files": [],
        })
        self.assertEqual(result, {
            "moves": [],
            "stayed": [{"job": "cuda", "worker": "busy"}],
        })

    def test_overlapping_files_prevent_a_second_assignment(self):
        result = self.plan({
            "workers": [
                worker("busy", ["cpu"], running=["active"], queued=["first", "second"]),
                worker("a", ["cpu"]),
                worker("b", ["cpu"]),
            ],
            "jobs": [
                job("active", "src/run"),
                job("first", "src/shared", "src/one"),
                job("second", "src/shared/sub"),
            ],
            "reserved_files": [],
        })
        self.assertEqual(result, {
            "moves": [{"job": "first", "from": "busy", "to": "a"}],
            "stayed": [{"job": "second", "worker": "busy"}],
        })

    def test_reserved_files_block_a_move(self):
        result = self.plan({
            "workers": [
                worker("busy", ["cpu"], running=["active"], queued=["held"]),
                worker("free", ["cpu"]),
            ],
            "jobs": [job("active", "src/run"), job("held", "docs/page")],
            "reserved_files": ["docs"],
        })
        self.assertEqual(result["moves"], [])
        self.assertEqual(result["stayed"], [{"job": "held", "worker": "busy"}])

    def test_the_longest_queue_gives_up_work_first(self):
        result = self.plan({
            "workers": [
                worker("a", ["cpu"], running=["ra"], queued=["a1", "a2"]),
                worker("b", ["cpu"], running=["rb"], queued=["b1", "b2"]),
                worker("c", ["cpu"], running=["rc"], queued=["c1"]),
                worker("i1", ["cpu"]),
                worker("i2", ["cpu"]),
            ],
            "jobs": [
                job("ra", "src/ra"), job("rb", "src/rb"), job("rc", "src/rc"),
                job("a1", "src/a1"), job("a2", "src/a2"),
                job("b1", "src/b1"), job("b2", "src/b2"), job("c1", "src/c1"),
            ],
            "reserved_files": [],
        })
        self.assertEqual(result, {
            "moves": [
                {"job": "a1", "from": "a", "to": "i1"},
                {"job": "b1", "from": "b", "to": "i2"},
            ],
            "stayed": [
                {"job": "a2", "worker": "a"},
                {"job": "b2", "worker": "b"},
                {"job": "c1", "worker": "c"},
            ],
        })

    def test_nothing_moves_without_an_idle_worker(self):
        result = self.plan({
            "workers": [
                worker("a", ["cpu"], running=["ra"], queued=["a1"]),
                worker("b", ["cpu"], running=["rb"]),
            ],
            "jobs": [job("ra", "src/ra"), job("rb", "src/rb"), job("a1", "src/a1")],
            "reserved_files": [],
        })
        self.assertEqual(result, {"moves": [], "stayed": [{"job": "a1", "worker": "a"}]})

    def assert_invalid(self, text, message):
        result = run_command(text)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertIn(message, result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_malformed_input_exits_2_with_no_stdout(self):
        self.assert_invalid("{", "Invalid input")
        self.assert_invalid("[]", "object")
        self.assert_invalid(json.dumps({"workers": []}), "jobs")
        self.assert_invalid(json.dumps({"workers": [], "jobs": []}), "reserved_files")

    def test_bad_fields_reject_the_whole_request(self):
        valid = {"workers": [], "jobs": [], "reserved_files": []}
        for field, value in [
            ("workers", {}), ("jobs", "j"), ("reserved_files", "src"),
            ("workers", [{"id": "w"}]),
            ("workers", [worker("w", running=["gone"])]),
            ("jobs", [job("a", "src/a"), job("a", "src/b")]),
            ("jobs", [{"id": "a", "files": [], "requires": [1]}]),
            ("jobs", [job("a", "../x")]),
            ("reserved_files", ["/abs"]),
        ]:
            with self.subTest(field=field, value=value):
                self.assert_invalid(json.dumps({**valid, field: value}), "Invalid input")

    def test_a_job_cannot_be_placed_twice(self):
        request = {
            "workers": [worker("w", running=["a"], queued=["a"])],
            "jobs": [job("a", "src/a")],
            "reserved_files": [],
        }
        self.assert_invalid(json.dumps(request), "already")

    def test_unknown_queued_job_is_rejected(self):
        request = {
            "workers": [worker("w", queued=["ghost"])],
            "jobs": [],
            "reserved_files": [],
        }
        self.assert_invalid(json.dumps(request), "unknown")


if __name__ == "__main__":
    unittest.main()
