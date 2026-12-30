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
                self.assertIn("fenc", plan["reason"])
                self.assertEqual(plan["jobs"], [])


if __name__ == "__main__":
    unittest.main()
