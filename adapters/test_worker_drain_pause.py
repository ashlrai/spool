"""Exercise maintenance planning through the offline JSON interface."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("worker_drain_pause.py")


def worker(name, requested=True):
    return dict(id=name, maintenance_requested=requested)


def job(name, worker_id, status="running", started_at=10):
    return dict(id=name, worker_id=worker_id, status=status, started_at=started_at)


def run(data):
    raw = data if isinstance(data, bytes) else json.dumps(data).encode()
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", PROGRAM],
                              cwd=folder, input=raw, capture_output=True, timeout=10)


class WorkerDrainPauseTests(unittest.TestCase):
    def plan(self, workers, jobs, **options):
        result = run(dict(now=100, workers=workers, jobs=jobs, **options))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_only_requested_workers_pause_and_offer_their_queued_jobs(self):
        workers = [worker("b", False), worker("a")]
        jobs = [job("z", "a"), job("q2", "a", "queued", None), job("busy", "b"),
                job("q1", "a", "queued", None), job("keep", "b", "queued", None),
                job("unassigned", None, "queued", None), job("x", "a")]
        expected = {"workers": [
            dict(id="a", accepts_new_jobs=False, ready_for_maintenance=False,
                 running_jobs=["x", "z"], reassignable_jobs=["q1", "q2"], checkpoint_jobs=[]),
            dict(id="b", accepts_new_jobs=True, ready_for_maintenance=False,
                 running_jobs=["busy"], reassignable_jobs=[], checkpoint_jobs=[]),
        ]}
        self.assertEqual(self.plan(workers, jobs), expected)
        self.assertEqual(self.plan(workers[::-1], jobs[::-1]), expected)

    def test_last_completion_makes_worker_ready_even_with_a_queue(self):
        workers = [worker("a")]
        jobs = [job("last", "a"), job("next", "a", "queued", None)]
        self.assertFalse(self.plan(workers, jobs)["workers"][0]["ready_for_maintenance"])
        jobs[0]["status"] = "completed"
        self.assertEqual(self.plan(workers, jobs), {"workers": [
            dict(id="a", accepts_new_jobs=False, ready_for_maintenance=True,
                 running_jobs=[], reassignable_jobs=["next"], checkpoint_jobs=[])]})

    def test_idle_workers_are_ready_only_on_request(self):
        self.assertEqual(self.plan([], []), {"workers": []})
        rows = self.plan([worker("a"), worker("b", False)], [])["workers"]
        self.assertEqual([(r["accepts_new_jobs"], r["ready_for_maintenance"]) for r in rows],
                         [(False, True), (True, False)])

    def test_past_deadline_only_adds_checkpoint_requests_for_draining_jobs(self):
        workers = [worker("a"), worker("b", False), worker("c")]
        jobs = [job("z", "a"), job("x", "a"), job("other", "b"),
                job("next", "a", "queued", None), job("done", "c", "completed")]
        expected = {"workers": [
            dict(id="a", accepts_new_jobs=False, ready_for_maintenance=False,
                 running_jobs=["x", "z"], reassignable_jobs=["next"], checkpoint_jobs=[]),
            dict(id="b", accepts_new_jobs=True, ready_for_maintenance=False,
                 running_jobs=["other"], reassignable_jobs=[], checkpoint_jobs=[]),
            dict(id="c", accepts_new_jobs=False, ready_for_maintenance=True,
                 running_jobs=[], reassignable_jobs=[], checkpoint_jobs=[]),
        ]}
        for deadline in (None, 101, 100):
            self.assertEqual(self.plan(workers, jobs, drain_deadline=deadline), expected)
        expected["workers"][0]["checkpoint_jobs"] = ["x", "z"]
        for deadline in (99.5, 0):
            self.assertEqual(self.plan(workers, jobs, drain_deadline=deadline), expected)

    def test_repeated_observations_count_once(self):
        workers = [worker("a")]
        jobs = [job("x", "a"), job("q", "a", "queued", None)]
        self.assertEqual(self.plan(workers * 2, jobs * 2), self.plan(workers, jobs))

    def test_malformed_input_never_emits_a_partial_plan(self):
        row = job("x", "a")
        data = dict(now=100, workers=[worker("a")], jobs=[row])
        for invalid in (
            b"{", b"\xff", b'{"now":0,"now":1,"workers":[],"jobs":[]}', [], {},
            dict(data, now=True), dict(data, now=-1), dict(data, drain_deadline=float("nan")),
            dict(data, workers={}), dict(data, workers=[worker(" ")]),
            dict(data, workers=[worker("a", 1)]),
            dict(data, workers=[worker("a"), worker("a", False)]),
            dict(data, jobs={}), dict(data, jobs=[row, {}]),
            dict(data, jobs=[row, job("x", "a", "completed")]),
            dict(data, jobs=[job("x", "missing")]), dict(data, jobs=[job("x", None)]),
            dict(data, jobs=[job("x", "a", "unknown")]), dict(data, jobs=[job("x", "a", "queued")]),
            dict(data, jobs=[dict(row, started_at=None)]),
            dict(data, jobs=[dict(row, started_at=101)]),
        ):
            with self.subTest(data=invalid):
                result = run(invalid)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"worker drain pause", result.stderr)
                self.assertNotIn(b"Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
