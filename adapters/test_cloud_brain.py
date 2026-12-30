"""Hosted brain pulls a checkpoint and starts each job once. No network."""

import unittest
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from cloud_brain import Refused, jobs_of, pull, run_started


class Lease:
    def __init__(self):
        self.holder = "laptop"
        self.epoch = 1
        self.started = set()
        self.offline = False

    def status(self, factory, at):
        return {"holder": self.holder, "epoch": self.epoch}

    def claim(self, factory, at):
        if not self.offline:
            return {"ok": False, "error": "the holder is not offline"}
        self.holder = "standby"
        self.epoch += 1
        self.started.clear()
        return {"ok": True, "holder": self.holder, "epoch": self.epoch}

    def dispatch(self, factory, host, epoch, job, at):
        if self.holder != host or epoch != self.epoch:
            return {"ok": False, "error": "stale epoch cannot dispatch"}
        if job in self.started:
            return {"ok": False, "error": "the same job is not started twice for one epoch"}
        self.started.add(job)
        return {"ok": True}

    def checkpoint(self, factory, at):
        return {"ok": True}


class CloudBrainTests(unittest.TestCase):
    def test_queued_jobs_are_read_from_either_checkpoint_shape(self):
        self.assertEqual(jobs_of({"queue": [{"id": "fix", "status": "queued"}]}), ["fix"])
        self.assertEqual(jobs_of({"jobs": [{"id": "fix", "status": "ready"}, {"id": "done", "status": "merged"}]}), ["fix"])

    def test_the_standby_starts_each_queued_job_once(self):
        lease = Lease()
        lease.offline = True
        checkpoint = {"queue": [{"id": "fix", "status": "queued"}, {"id": "docs", "status": "waiting"}]}
        first = pull(lease, "factory", checkpoint, 100)
        self.assertEqual(first["started"], ["fix", "docs"])
        second = pull(lease, "factory", checkpoint, 105)
        self.assertEqual(second["started"], [])
        self.assertEqual(second["epoch"], first["epoch"])

    def test_each_started_job_is_run_once(self):
        ran = []
        self.assertEqual(run_started(["fix", "docs"], ran.append), ["fix", "docs"])
        self.assertEqual(ran, ["fix", "docs"])

    def test_a_laptop_that_is_still_beating_keeps_the_lease(self):
        lease = Lease()
        with self.assertRaises(Refused):
            pull(lease, "factory", {"queue": [{"id": "fix", "status": "queued"}]}, 100)
        self.assertEqual(lease.holder, "laptop")


if __name__ == "__main__":
    unittest.main()
