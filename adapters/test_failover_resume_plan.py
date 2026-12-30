"""Exercise the failover planner in an empty working directory."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("failover_resume_plan.py")


def request(**changes):
    return dict({"epoch": 5, "checkpoint_epoch": 3, "jobs": [],
                 "receipts": [], "pull_requests": []}, **changes)


class FailoverResumePlan(unittest.TestCase):
    def invoke(self, data):
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-B", str(PROGRAM)],
                input=data, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def output(self, data):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return result.stdout

    def assert_rejected(self, data, reason):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertIn(reason, result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def test_finished_jobs_stay_done_even_with_an_open_pr_or_checkpoint(self):
        data = request(
            jobs=[dict(id="saved", attempt=1, state="completed"),
                  dict(id="receipt", attempt=2, checkpoint=True),
                  dict(id="merged", attempt=1, checkpoint=True)],
            receipts=[dict(job="receipt", epoch=4, attempt=2, kind="completed", confirmed=True)],
            pull_requests=[dict(job="receipt", number=8, state="open"),
                           dict(job="merged", number=9, state="merged", verified=True)],
        )
        self.assertEqual(json.loads(self.output(data)), {"epoch": 5, "jobs": [
            {"id": "merged", "action": "done"},
            {"id": "receipt", "action": "done"},
            {"id": "saved", "action": "done"},
        ]})

    def test_open_pr_is_continued_without_starting_another_attempt(self):
        data = request(jobs=[dict(id="build", attempt=2, checkpoint=True)],
                       pull_requests=[dict(job="build", number=17, state="open")])
        self.assertEqual(json.loads(self.output(data))["jobs"], [
            {"id": "build", "action": "continue_pr", "pr": 17},
        ])

    def test_resume_and_restart_keep_job_ids_and_advance_attempts(self):
        data = request(jobs=[dict(id="work", attempt=2, checkpoint=True),
                             dict(id="fresh", attempt=1)])
        self.assertEqual(json.loads(self.output(data)), {"epoch": 5, "jobs": [
            {"id": "fresh", "action": "restart", "next_attempt": 2},
            {"id": "work", "action": "resume", "next_attempt": 3,
             "checkpoint_epoch": 3, "checkpoint_attempt": 2},
        ]})

    def test_future_checkpoint_or_receipt_refuses_the_entire_plan(self):
        self.assert_rejected(request(checkpoint_epoch=6), b"checkpoint_epoch")
        receipt = dict(job="work", epoch=4, attempt=1, kind="completed", confirmed=True)
        data = request(jobs=[dict(id="work", attempt=1)],
                       receipts=[receipt, dict(receipt, epoch=6, confirmed=False)])
        self.assert_rejected(data, b"receipts[1].epoch")

    def test_malformed_input_writes_only_an_error(self):
        for data in (b"{", b"\xff", [], {}):
            with self.subTest(data=data):
                self.assert_rejected(data, b"Invalid failover input")


if __name__ == "__main__":
    unittest.main()
