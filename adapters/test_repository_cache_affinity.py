"""Exercise repository cache affinity with no workers or jobs to run."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("repository_cache_affinity.py")


def job(identifier, repository="app", environment="linux", lock_hash="h1", seconds=100):
    return {"id": identifier, "repository": repository, "environment": environment,
            "lock_hash": lock_hash, "seconds": seconds}


def cached(repository="app", lock_hash="h1"):
    return {"repository": repository, "lock_hash": lock_hash}


def worker(identifier, environments=("linux",), slots=1, speed=1, cached_repositories=()):
    return {"id": identifier, "environments": list(environments), "slots": slots,
            "speed": speed, "cached": list(cached_repositories)}


def request(jobs, workers, checkout=50, build=200):
    return {"jobs": jobs, "workers": workers,
            "checkout_seconds": checkout, "build_seconds": build}


def run_command(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", str(SCRIPT)],
                              input=text, text=True, capture_output=True, cwd=folder)


class RepositoryCacheAffinity(unittest.TestCase):
    def plan(self, data):
        result = run_command(json.dumps(data))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_a_matching_cache_wins_over_an_equally_fast_cold_worker(self):
        data = request([job("j")],
                       [worker("cold"), worker("warm", cached_repositories=[cached()])])
        result = self.plan(data)
        self.assertEqual(result, {
            "assignments": [{"job": "j", "worker": "warm",
                             "seconds": 100.0, "saved_seconds": 250}],
            "unassigned": []})
        self.assertEqual(run_command(json.dumps(data)).stdout, json.dumps(result) + "\n")

    def test_a_much_faster_cold_worker_beats_a_slow_warm_worker(self):
        result = self.plan(request(
            [job("j", seconds=1000)],
            [worker("warm", speed=1, cached_repositories=[cached()]),
             worker("cold", speed=10)]))
        self.assertEqual(result, {
            "assignments": [{"job": "j", "worker": "cold",
                             "seconds": 350.0, "saved_seconds": 0}],
            "unassigned": []})

    def test_a_changed_lock_file_still_adds_build_time(self):
        result = self.plan(request(
            [job("j")],
            [worker("w", cached_repositories=[cached(lock_hash="old")])]))
        self.assertEqual(result, {
            "assignments": [{"job": "j", "worker": "w",
                             "seconds": 300.0, "saved_seconds": 50}],
            "unassigned": []})

    def test_slots_and_supported_environments_bound_assignments(self):
        result = self.plan(request(
            [job("j1"), job("j2"), job("j3"), job("j4", environment="windows")],
            [worker("a", slots=1), worker("b", slots=2)]))
        self.assertEqual(result["assignments"], [
            {"job": "j1", "worker": "a", "seconds": 350.0, "saved_seconds": 0},
            {"job": "j2", "worker": "b", "seconds": 350.0, "saved_seconds": 0},
            {"job": "j3", "worker": "b", "seconds": 100.0, "saved_seconds": 250}])
        self.assertEqual(result["unassigned"],
                         [{"job": "j4", "reason": "unsupported environment"}])

    def test_a_full_worker_reports_no_free_slots(self):
        result = self.plan(request([job("j1"), job("j2")], [worker("w", slots=1)]))
        self.assertEqual(len(result["assignments"]), 1)
        self.assertEqual(result["unassigned"],
                         [{"job": "j2", "reason": "no free slots"}])

    def test_an_assigned_repository_is_cached_for_later_jobs(self):
        result = self.plan(request(
            [job("j1"), job("j2"), job("j3", lock_hash="h2")],
            [worker("w", slots=3)]))
        self.assertEqual(result["assignments"], [
            {"job": "j1", "worker": "w", "seconds": 350.0, "saved_seconds": 0},
            {"job": "j2", "worker": "w", "seconds": 100.0, "saved_seconds": 250},
            {"job": "j3", "worker": "w", "seconds": 300.0, "saved_seconds": 50}])

    def test_the_lowest_worker_id_breaks_a_tie(self):
        result = self.plan(request(
            [job("j")],
            [worker(2, cached_repositories=[cached()]),
             worker(1, cached_repositories=[cached()])]))
        self.assertEqual(result["assignments"][0]["worker"], 1)

    def test_nothing_is_assigned_without_jobs_or_workers(self):
        result = self.plan(request([], []))
        self.assertEqual(result, {"assignments": [], "unassigned": []})

    def assert_invalid(self, text, message="Invalid input"):
        result = run_command(text)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertIn(message, result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_malformed_input_exits_2_with_no_stdout(self):
        self.assert_invalid("{")
        self.assert_invalid("[]", "object")
        self.assert_invalid(json.dumps({"jobs": []}), "workers")
        self.assert_invalid(json.dumps({"jobs": [], "workers": []}), "checkout_seconds")

    def test_bad_fields_reject_the_whole_request(self):
        valid = request([], [])
        for field, value in [
            ("jobs", {}),
            ("jobs", [{"id": "j"}]),
            ("jobs", [job("j", seconds=-1)]),
            ("jobs", [job("j"), job("j")]),
            ("jobs", [job("j", environment="  ")]),
            ("workers", [{"id": "w"}]),
            ("workers", [worker("w", slots=-1)]),
            ("workers", [worker("w", speed=0)]),
            ("workers", [worker("w", environments=[1])]),
            ("workers", [worker("w", cached_repositories=[{"repository": "app"}])]),
            ("workers", [worker("w"), worker("w")]),
            ("checkout_seconds", "soon"),
            ("build_seconds", -1),
        ]:
            with self.subTest(field=field, value=value):
                self.assert_invalid(json.dumps({**valid, field: value}))


if __name__ == "__main__":
    unittest.main()
