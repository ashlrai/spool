"""Exercise corpus waiting with real prepared files and a deterministic queue and clock."""
from argparse import Namespace
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import corpus


class IdleDrive(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.script = root / "contract.py"
        self.script.write_text("""
FAMILY = "parity"
TARGETS = {"even": "An even number", "odd": "An odd number"}
def evaluate(case):
    return {"odd" if case[0] % 2 else "even"}
""")
        self.contract = corpus.Contract(self.script)
        self.stage = root / "jobs"
        corpus.prepare(self.stage, self.contract, ["writer"], [], units=1)
        pool = root / "pool.json"
        pool.write_text("{}")
        self.args = Namespace(pool=pool, id="suite", backup=[], budget=2, wait_seconds=10, submit=True)
        self.now = self.exports = self.polls = 0
        self.plans, self.submissions = [], []
        self.state, self.pending, self.control = "queued", False, None
        self.peer = None
        self.tick = lambda: None
        self.even, self.odd = ("find-" + c * 64 for c in "ab")

    def sleep(self, seconds):
        self.assertTrue(0 < seconds <= 2)
        self.now += seconds
        self.tick()

    def run_driver(self):
        with patch.object(corpus, "time", monotonic=lambda: self.now, sleep=self.sleep):
            return corpus.drive(self.stage, self.contract, self.invoke, self.args)

    def invoke(self, command, *args, campaign):
        self.assertEqual(campaign, "suite")
        if command == "status":
            self.polls += 1
            jobs = [dict(id=self.even, status="verified", pending=False)]
            if self.state:
                jobs.append(dict(id=self.odd, status=self.state, pending=self.pending))
            if self.peer:
                jobs.append(dict(id="unrelated", status=self.peer, pending=False))
            return dict(unreadable=["broken"] if self.control == "unreadable" else [],
                        paused=self.control == "paused", stopping=self.control == "stopping", jobs=jobs)
        if command == "patch":
            self.exports += 1
            job, flag = args
            self.assertEqual(flag, "--json")
            name, value = ("even", "[2]") if job == self.even else ("odd", "[1]")
            return dict(id=job, version=1, edits={f"case-{name}.json": value})
        self.assertEqual(command, "discover")
        if args[-1] != "--plan":
            self.submissions.append(self.now)
            if self.peer == "running":
                return dict(status="idle", added=[])
            self.state = "queued"
            return dict(status="idle", added=[self.odd])
        self.plans.append(self.now)
        jobs = [dict(state="duplicate", target=1, job=self.even, status="verified", campaign=campaign)]
        if self.state:
            jobs.append(dict(state="duplicate", target=2, job=self.odd, status=self.state, campaign=campaign))
        else:
            jobs.append(dict(state="finding", target=2, job=self.odd))
        return dict(id=campaign, status="plan", items=jobs, jobs=2, granted_units=2)

    def test_idle_poll_skips_exports_and_bounds_rescan_interval(self):
        self.args.wait_seconds = 65
        self.tick = lambda: setattr(self, "peer", "running" if self.polls % 2 else "verified")
        result = self.run_driver()
        self.assertEqual((result["status"], self.now), ("waiting", 65))
        self.assertEqual(self.plans, [0, 30, 60])
        self.assertEqual(self.exports, 3)
        self.assertGreaterEqual(self.polls, 33)
        self.assertFalse(self.submissions)

    def test_completion_wakes_full_collection_and_settlement(self):
        self.tick = lambda: setattr(self, "state", "verified" if self.now >= 4 else "queued")
        result = self.run_driver()
        self.assertEqual(result["status"], "complete")
        self.assertEqual(self.plans, [0, 4, 4])
        self.assertEqual(json.loads((self.stage / "verified.json").read_bytes()), [[2], [1]])

    def test_a_call_that_broke_off_during_an_export_is_waited_for(self):
        invoke = self.invoke

        def change(command, *args, **kwargs):
            if command == "patch" and not self.now:
                self.state, self.pending = "uncertain", True
            return invoke(command, *args, **kwargs)

        def tick():
            if self.now >= 6:
                self.state, self.pending = "verified", False

        self.invoke, self.tick = change, tick
        result = self.run_driver()
        self.assertEqual((result["status"], self.now), ("complete", 6))
        self.assertFalse(self.submissions)

    def test_projected_uncertainty_does_not_keep_reexporting_a_finished_sibling(self):
        self.state = "running"
        invoke = self.invoke

        def project(command, *args, **kwargs):
            result = invoke(command, *args, **kwargs)
            if command == "status":
                result["jobs"][1].update(status="uncertain", pending=True)
            return result

        self.invoke = project
        self.assertEqual(self.run_driver()["status"], "waiting")
        self.assertEqual(self.plans, [0, 2])
        self.assertFalse(self.submissions)

    def test_backlog_release_wakes_submission_even_if_our_jobs_are_unchanged(self):
        self.state, self.peer = None, "running"
        self.tick = lambda: setattr(self, "peer", "blocked" if self.now >= 4 else "running")
        self.assertEqual(self.run_driver()["receipts"]["odd"], "queued")
        self.assertEqual(self.submissions, [0, 4])

    def test_unsettled_failure_cannot_fund_recovery(self):
        self.args.backup, self.args.budget = ["other"], 4
        self.args.pool.write_text(json.dumps(dict(resources=dict(other=dict(units=1)),
                                                 actions=dict(other=dict(writer="other")))))
        self.pending = True
        self.tick = lambda: setattr(self, "state", "failed")
        with self.assertRaisesRegex(ValueError, "unsettled job"):
            self.run_driver()
        self.assertFalse((self.stage / "recovery").exists())

    def test_pause_stop_and_unreadable_receipts_interrupt_idle_wait(self):
        for signal in ("paused", "stopping", "unreadable"):
            self.control = None
            self.tick = lambda: setattr(self, "control", signal)
            start = self.now
            if signal == "unreadable":
                with self.assertRaises(ValueError):
                    self.run_driver()
            else:
                self.assertEqual(self.run_driver()["status"], "paused")
            self.assertEqual(self.now, start + 2)
        self.assertEqual(len(self.plans), 3)
        self.assertFalse(self.submissions)

    def test_pin_change_stops_before_another_poll(self):
        self.tick = lambda: self.script.write_text("changed")
        with self.assertRaisesRegex(ValueError, "changed pin"):
            self.run_driver()
        self.assertEqual((self.polls, self.exports), (1, 1))


if __name__ == "__main__":
    unittest.main()
