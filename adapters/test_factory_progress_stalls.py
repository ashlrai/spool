"""Exercise the factory stall detector in an empty working directory."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("factory_progress_stalls.py")


def job(name, **fields):
    return {"id": name, "status": "running", "started_at": 800,
            "last_progress_at": 800, "last_heartbeat_at": 999,
            "checkpoint_at": None, "stage": "build", **fields}


def snapshot(*jobs, **fields):
    return {"now": 1000, "stage_stall_seconds": {"build": 120},
            "default_stall_seconds": 300, "jobs": list(jobs), **fields}


class FactoryProgressStalls(unittest.TestCase):
    def invoke(self, data):
        raw = data if isinstance(data, bytes) else json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-B", str(PROGRAM)],
                input=raw, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def report(self, data):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_a_fresh_heartbeat_does_not_hide_an_otherwise_stalled_job(self):
        out = self.report(snapshot(job("quiet")))
        self.assertEqual(out["stalled"], [{
            "job": "quiet", "stage": "build", "idle_seconds": 200,
            "threshold_seconds": 120, "heartbeat_recent": True}])
        self.assertIsNone(out["next_stall_at"])

    def test_a_stale_or_missing_heartbeat_is_not_recent(self):
        out = self.report(snapshot(
            job("old", last_heartbeat_at=900),
            job("none", started_at=600, last_progress_at=700,
                last_heartbeat_at=None)))
        self.assertEqual([row["job"] for row in out["stalled"]], ["none", "old"])
        self.assertEqual([row["heartbeat_recent"] for row in out["stalled"]],
                         [False, False])

    def test_a_recent_checkpoint_resets_the_stall_timer(self):
        out = self.report(snapshot(
            job("saved", started_at=700, last_progress_at=750, checkpoint_at=950)))
        self.assertEqual(out["stalled"], [])
        self.assertEqual(out["next_stall_at"], 1070)

    def test_the_stage_threshold_overrides_the_default(self):
        out = self.report(snapshot(
            job("slow", last_progress_at=850),
            job("other", stage="lint", last_progress_at=850)))
        self.assertEqual([row["job"] for row in out["stalled"]], ["slow"])
        self.assertEqual(out["stalled"][0]["threshold_seconds"], 120)
        self.assertEqual(out["next_stall_at"], 1150)

    def test_stalled_jobs_sort_by_longest_silence_then_id(self):
        out = self.report(snapshot(
            job("b", last_progress_at=800),
            job("a", last_progress_at=800),
            job("newer", last_progress_at=840)))
        self.assertEqual([row["job"] for row in out["stalled"]],
                         ["a", "b", "newer"])

    def test_finished_jobs_are_ignored_and_healthy_jobs_report_a_deadline(self):
        out = self.report(snapshot(
            job("done", status="finished", started_at=500,
                last_progress_at=600),
            job("healthy", last_progress_at=990)))
        self.assertEqual(out["stalled"], [])
        self.assertEqual(out["next_stall_at"], 1110)

    def test_no_running_jobs_schedules_no_wake_up(self):
        out = self.report(snapshot(job("done", status="finished")))
        self.assertEqual(out, {"stalled": [], "next_stall_at": None})

    def test_malformed_input_never_writes_standard_output(self):
        repeated_key = json.dumps(snapshot(job("a"))).replace(
            '"now": 1000', '"now": 0, "now": 1000')
        for data in (
            b"{", b"\xff", b"NaN", b"[]", b"{}", repeated_key.encode(),
            snapshot(job("a"), job("a")),
            snapshot(job("a", id=" ")),
            snapshot(job("a", status=1)),
            snapshot(job("a", stage="")),
            snapshot(job("a", started_at=1001)),
            snapshot(job("a", last_progress_at=799)),
            snapshot(job("a", last_heartbeat_at=1000.5)),
            snapshot(job("a", checkpoint_at=1001)),
            snapshot(job("a", extra=1)),
            snapshot(job("a"), jobs=None),
            snapshot(job("a"), now=True),
            snapshot(job("a"), now=-1),
            snapshot(job("a"), stage_stall_seconds=[]),
            snapshot(job("a"), stage_stall_seconds={"build": 0}),
            snapshot(job("a"), stage_stall_seconds={"build": "120"}),
            snapshot(job("a"), default_stall_seconds=0),
            snapshot(job("a"), default_stall_seconds=-3),
        ):
            with self.subTest(data=data):
                result = self.invoke(data)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertTrue(result.stderr)
                self.assertNotIn(b"Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
