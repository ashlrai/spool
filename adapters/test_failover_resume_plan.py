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

    def test_replays_and_reordering_keep_the_last_checkpoint_and_highest_attempt(self):
        saved = dict(job="work", epoch=4, attempt=3, kind="checkpoint", confirmed=True)
        data = request(
            jobs=[dict(id="work", attempt=1, checkpoint=True), dict(id="review", attempt=2)],
            receipts=[saved, dict(saved, epoch=5, attempt=4, kind="failed"),
                      dict(saved, attempt=2), dict(saved, epoch=5, attempt=5, confirmed=False)],
            pull_requests=[dict(job="review", number=9, state="open"),
                           dict(job="review", number=6, state="open")],
        )
        output = self.output(data)
        self.assertEqual(json.loads(output)["jobs"], [
            {"id": "review", "action": "continue_pr", "pr": 6},
            {"id": "work", "action": "resume", "next_attempt": 5,
             "checkpoint_epoch": 4, "checkpoint_attempt": 3},
        ])
        for field in ("jobs", "receipts", "pull_requests"):
            data[field].reverse()
        data["receipts"].append(saved)
        self.assertEqual(self.output(data), output)

    def test_unconfirmed_completion_and_unverified_merge_do_not_finish_a_job(self):
        data = request(
            jobs=[dict(id="work", attempt=1, checkpoint=False)],
            receipts=[dict(job="work", epoch=4, attempt=1, kind="completed", confirmed=False)],
            pull_requests=[dict(job="work", number=8, state="merged", verified=False),
                           dict(job="work", number=9, state="closed", verified=True)],
        )
        self.assertEqual(json.loads(self.output(data))["jobs"], [
            {"id": "work", "action": "restart", "next_attempt": 2},
        ])

    def test_epoch_zero_and_empty_snapshot(self):
        data = request(epoch=0, checkpoint_epoch=0)
        self.assertEqual(json.loads(self.output(data)), {"epoch": 0, "jobs": []})

    def test_receipt_can_supply_the_first_checkpoint_in_the_current_epoch(self):
        key = "build-\U0001f680"
        data = request(jobs=[dict(id=key, attempt=1)],
                       receipts=[dict(job=key, epoch=5, attempt=2, kind="checkpoint", confirmed=True)])
        self.assertEqual(json.loads(self.output(data))["jobs"], [
            {"id": key, "action": "resume", "checkpoint_epoch": 5,
             "checkpoint_attempt": 2, "next_attempt": 3},
        ])

    def test_future_checkpoint_or_receipt_refuses_the_entire_plan(self):
        self.assert_rejected(request(checkpoint_epoch=6), b"checkpoint_epoch")
        receipt = dict(job="work", epoch=4, attempt=1, kind="completed", confirmed=True)
        for confirmed in (True, False):
            with self.subTest(confirmed=confirmed):
                data = request(jobs=[dict(id="work", attempt=1)],
                               receipts=[receipt, dict(receipt, epoch=6, confirmed=confirmed)])
                self.assert_rejected(data, b"receipts[1].epoch")

    def test_malformed_input_writes_only_an_error(self):
        for data in (b"{", b"\xff", [], {}, json.dumps(request()).encode() + b"{}"):
            with self.subTest(data=data):
                self.assert_rejected(data, b"Invalid failover input")
        repeated = b'{"epoch": 6, ' + json.dumps(request()).encode()[1:]
        self.assert_rejected(repeated, b"duplicate JSON key")

    def test_bad_records_cannot_produce_a_partial_plan(self):
        job = dict(id="work", attempt=1)
        receipt = dict(job="work", epoch=4, attempt=1, kind="completed", confirmed=True)
        pr = dict(job="work", number=7, state="merged", verified=True)
        for field, value, reason in [
            ("epoch", True, b"epoch"),
            ("checkpoint_epoch", -1, b"checkpoint_epoch"),
            ("jobs", {}, b"jobs"),
            ("jobs", [job, job], b"duplicate job id"),
            ("jobs", [job, dict(id=" ", attempt=2)], b"jobs[1].id"),
            ("jobs", [dict(job, id="\ud800")], b"Invalid failover input"),
            ("jobs", [dict(job, attempt=0)], b"attempt"),
            ("jobs", [dict(job, checkpoint=1)], b"checkpoint"),
            ("receipts", [dict(receipt, epoch=4.0)], b"epoch"),
            ("receipts", [dict(receipt, job="other")], b"job"),
            ("receipts", [dict(receipt, confirmed="true")], b"confirmed"),
            ("receipts", [dict(receipt, kind="other")], b"kind"),
            ("pull_requests", [pr, dict(pr, number=True)], b"pull_requests[1].number"),
            ("pull_requests", [dict(pr, verified=1)], b"verified"),
            ("pull_requests", [dict(pr, state="other")], b"state"),
        ]:
            with self.subTest(field=field, value=value):
                data = request(jobs=[job])
                data[field] = value
                self.assert_rejected(data, reason)


if __name__ == "__main__":
    unittest.main()
