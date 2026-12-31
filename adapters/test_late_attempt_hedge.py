"""Exercise the hedge planner in an empty working directory."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("late_attempt_hedge.py")


def job(name, **fields):
    return {"id": name, "kind": "build", "started_at": 79, "last_progress_at": 99,
            "attempts": [{"id": name + "-1"}], **fields}


def route(name, kind="build", included=True):
    return {"id": name, "kind": kind, "included": included}


def snapshot(*jobs, **fields):
    return {"now": 100, "stuck_timeout": 30, "jobs": jobs,
            "durations": {"build": [90, 8, 10]}, "free_routes": [route("spare")], **fields}


class LateAttemptHedge(unittest.TestCase):
    def invoke(self, data):
        raw = data if isinstance(data, bytes) else json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-B", str(PROGRAM)],
                input=raw, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def plan(self, data):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_only_longer_than_twice_the_median_gets_a_second_attempt(self):
        data = snapshot(job("normal", started_at=95), job("equal", started_at=80),
                        job("slow"), free_routes=[route("first"), route("second")])
        self.assertEqual(self.plan(data), {
            "hedges": [{"job": "slow", "attempt": "slow-2", "route": "first"}],
            "skipped": [{"job": "normal", "reason": "within limits"},
                        {"job": "equal", "reason": "within limits"}],
        })

    def test_even_sample_uses_the_two_middle_durations_of_the_same_kind(self):
        data = snapshot(job("equal", started_at=72), job("late", started_at=71.9),
                        durations={"build": [40, 12, 2, 16], "test": [1, 1, 1]})
        self.assertEqual(self.plan(data)["hedges"],
                         [{"job": "late", "attempt": "late-2", "route": "spare"}])

    def test_fractional_seconds_keep_both_thresholds_exact(self):
        data = snapshot(job("equal", started_at=0.7, last_progress_at=1),
                        job("stuck", started_at=0.8, last_progress_at=0.8),
                        now=1, stuck_timeout=0.2, durations={"build": [0.1, 0.15, 0.2]})
        self.assertEqual(self.plan(data), {
            "hedges": [{"job": "stuck", "attempt": "stuck-2", "route": "spare"}],
            "skipped": [{"job": "equal", "reason": "within limits"}],
        })

    def test_with_fewer_than_three_samples_only_the_progress_timeout_applies(self):
        data = snapshot(job("moving", started_at=1, last_progress_at=71),
                        job("stuck", started_at=1, last_progress_at=70),
                        job("new", kind="test", started_at=60, last_progress_at=60),
                        durations={"build": [1, 2], "other": [1, 1, 1]},
                        free_routes=[route("tests", "test"), route("builds")])
        self.assertEqual(self.plan(data), {
            "hedges": [{"job": "stuck", "attempt": "stuck-2", "route": "builds"},
                       {"job": "new", "attempt": "new-2", "route": "tests"}],
            "skipped": [{"job": "moving", "reason": "within limits"}],
        })

    def test_ineligible_jobs_leave_the_route_for_the_next_job(self):
        data = snapshot(job("a", state="checking"), job("b", state="merging"),
                        job("c", state="finished"), job("d", repeatable=False),
                        job("e", attempts=[{"id": "one"}, {"id": "two"}]),
                        job("f", state="running", repeatable=True))
        self.assertEqual(self.plan(data), {
            "hedges": [{"job": "f", "attempt": "f-2", "route": "spare"}],
            "skipped": [{"job": "a", "reason": "checking"},
                        {"job": "b", "reason": "merging"},
                        {"job": "c", "reason": "finished"},
                        {"job": "d", "reason": "not repeatable"},
                        {"job": "e", "reason": "attempt limit"}],
        })

    def test_only_included_routes_of_the_right_kind_can_be_used_once(self):
        data = snapshot(job("a", started_at=10, last_progress_at=10), job("b"),
                        free_routes=[route("paid", included=False), route("wrong", "test"),
                                     route("free")])
        self.assertEqual(self.plan(data), {
            "hedges": [{"job": "a", "attempt": "a-2", "route": "free"}],
            "skipped": [{"job": "b", "reason": "no included route"}],
        })

    def test_a_repeated_plan_gives_the_same_fresh_attempt_id(self):
        data = snapshot(job("a", attempts=[{"id": "a-2"}]),
                        job("b", attempts=[{"id": "a-3"}]))
        plan = self.plan(data)
        self.assertEqual(plan["hedges"], [{"job": "a", "attempt": "a-4", "route": "spare"}])
        self.assertEqual(self.plan(data), plan)

    def test_malformed_input_never_returns_a_partial_plan(self):
        repeated_key = json.dumps(snapshot(job("a"))).replace('"now": 100', '"now": 0, "now": 100')
        for data in (
            b"{", b"\xff", [], {}, repeated_key.encode(), snapshot(job("a"), job("a")),
            snapshot(job("a"), job("b", last_progress_at=101)),
            snapshot(job("a", started_at=100)), snapshot(job("a", attempts=[])),
            snapshot(job("a", attempts=[{"id": "x"}, {"id": "x"}])),
            snapshot(job("a", kind=" ")), snapshot(job("a"), stuck_timeout=0),
            snapshot(job("a", repeatable=1)), snapshot(job("a", state="unknown")),
            snapshot(job("a"), stuck_timeout=-1), snapshot(job("a"), now=True),
            snapshot(job("a"), durations={"build": [1, -1]}),
            snapshot(job("a"), durations={"build": [float("nan")]}),
            snapshot(job("a"), free_routes=[route("r"), route("r")]),
            snapshot(job("a"), free_routes=[route("r", included="false")]),
        ):
            with self.subTest(data=data):
                result = self.invoke(data)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertTrue(result.stderr.startswith(b"Invalid input: "), result.stderr)
                self.assertNotIn(b"Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
