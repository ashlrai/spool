"""Exercise the handback command with an empty working directory."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("standby_handback.py")


def request(**changes):
    return dict({"primary": "first", "standby": "second", "epoch": 7,
                 "standby_fenced_epoch": 7, "jobs": []}, **changes)


class StandbyHandback(unittest.TestCase):
    def run_command(self, raw):
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-B", str(COMMAND)],
                input=raw, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def output(self, data):
        result = self.run_command(json.dumps(data).encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return result.stdout

    def assert_rejected(self, raw, reason):
        result = self.run_command(raw)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertIn(reason, result.stderr.decode())
        self.assertNotIn(b"Traceback", result.stderr)

    def test_one_action_per_job_in_id_order(self):
        jobs = [
            {"id": "resume", "state": "running", "checkpoint": True},
            {"id": "lost", "state": "unknown", "checkpoint": True},
            {"id": "busy", "state": "running"},
            {"id": "next", "state": "queued"},
            {"id": "done", "state": "completed", "checkpoint": True},
            {"id": "active", "state": "running", "checkpoint": False},
        ]
        output = self.output(request(jobs=jobs))
        self.assertEqual(output, self.output(request(jobs=jobs[::-1])))
        self.assertEqual(json.loads(output), {
            "status": "ready", "epoch": 8,
            "jobs": [
                {"id": "active", "action": "finish_on_standby", "target": "second"},
                {"id": "busy", "action": "finish_on_standby", "target": "second"},
                {"id": "done", "action": "keep_completed"},
                {"id": "lost", "action": "hold_for_reconciliation"},
                {"id": "next", "action": "move_to_primary", "target": "first"},
                {"id": "resume", "action": "resume_from_checkpoint", "target": "first"},
            ],
        })

    def test_only_the_current_fence_allows_handback(self):
        jobs = [{"id": "next", "state": "queued"},
                {"id": "busy", "state": "running", "checkpoint": True}]
        for fence in (None, 6, 8):
            with self.subTest(fence=fence):
                plan = json.loads(self.output(request(standby_fenced_epoch=fence, jobs=jobs)))
                self.assertEqual(plan["status"], "wait")
                self.assertEqual(plan["epoch"], 7)
                self.assertIn("fenced for epoch 7", plan["reason"])
                self.assertEqual(plan["jobs"], [])

    def test_empty_queue_at_epoch_zero(self):
        output = self.output(request(epoch=0, standby_fenced_epoch=0))
        self.assertEqual(json.loads(output), {"status": "ready", "epoch": 1, "jobs": []})

    def test_ids_round_trip_as_unicode(self):
        job = {"id": "build-\U0001f680", "state": "queued"}
        output = self.output(request(jobs=[job]))
        self.assertEqual(json.loads(output)["jobs"][0]["id"], job["id"])
        job["id"] = "build-\ud800"
        self.assert_rejected(json.dumps(request(jobs=[job])).encode(), "jobs[0].id")

    def test_duplicate_ids_are_rejected_even_when_waiting(self):
        jobs = [{"id": "same", "state": "completed"}, {"id": "same", "state": "queued"}]
        for fence in (7, None):
            with self.subTest(fence=fence):
                data = request(jobs=jobs, standby_fenced_epoch=fence)
                self.assert_rejected(json.dumps(data).encode(), "duplicate job id")

    def test_invalid_snapshot_has_no_plan(self):
        missing = request()
        del missing["standby_fenced_epoch"]
        for data, reason in [
            ([], "object"),
            (missing, "standby_fenced_epoch"),
            (request(primary=" "), "primary"),
            (request(standby=None), "standby"),
            (request(standby="first"), "distinct"),
            (request(epoch=False, standby_fenced_epoch=0), "epoch"),
            (request(epoch=7.0), "epoch"),
            (request(epoch=1, standby_fenced_epoch=True), "standby_fenced_epoch"),
            (request(standby_fenced_epoch="7"), "standby_fenced_epoch"),
            (request(jobs={}), "jobs"),
        ]:
            with self.subTest(data=data):
                self.assert_rejected(json.dumps(data).encode(), reason)

    def test_invalid_job_after_a_valid_one_has_no_partial_output(self):
        for job, reason in [
            (None, "jobs[1]"),
            ({"id": "", "state": "queued"}, "id"),
            ({"state": "running"}, "id"),
            ({"id": "b"}, "state"),
            ({"id": "b", "state": "other"}, "state"),
            ({"id": "b", "state": "running", "checkpoint": 1}, "checkpoint"),
            ({"id": "b", "state": "running", "checkpoint": "false"}, "checkpoint"),
            ({"id": "b", "state": "completed", "checkpoint": None}, "checkpoint"),
        ]:
            with self.subTest(job=job):
                data = request(jobs=[{"id": "a", "state": "queued"}, job])
                self.assert_rejected(json.dumps(data).encode(), reason)

    def test_malformed_json_and_repeated_fields_are_rejected(self):
        for raw in (b"{", b"\xff", json.dumps(request()).encode() + b"{}"):
            with self.subTest(raw=raw):
                self.assert_rejected(raw, "Invalid handback input")
        repeated = b'{"standby_fenced_epoch": null, ' + json.dumps(request()).encode()[1:]
        self.assert_rejected(repeated, "duplicate JSON key")


if __name__ == "__main__":
    unittest.main()
