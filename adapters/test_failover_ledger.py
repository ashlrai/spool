"""Exercise the read-only ledger command with two hosts and an empty directory."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("failover_ledger.py")


def event(identifier, job, kind, epoch=2, host="standby"):
    return dict(id=identifier, job=job, host=host, epoch=epoch, kind=kind)


class FailoverLedger(unittest.TestCase):
    def invoke(self, data):
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-B", "-S", str(PROGRAM)],
                input=data, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def report(self, jobs, events, code=1):
        data = json.dumps(dict(epoch=2, jobs=jobs, events=events)).encode()
        result = self.invoke(data)
        self.assertEqual(result.returncode, code, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_replays_after_takeover_leave_one_completion_and_one_pending_job(self):
        first = event("a", "work", "started", 1, "primary")
        done = event("b", "work", "completed")
        pending = event("c", "next", "started")
        out = self.report(["work", "next"], [first, done, pending, first, done], code=0)
        self.assertEqual(out, {
            "jobs": {"work": "completed", "next": "pending"},
            "missing": [], "duplicates": [], "repeated_starts": [],
            "invalid": [], "stale": [],
        })

    def test_no_events_means_lost_in_input_order(self):
        out = self.report(["z", "a"], [])
        self.assertEqual(out["jobs"], {"z": "lost", "a": "lost"})
        self.assertEqual(out["missing"], ["z", "a"])

    def test_repeated_starts_do_not_make_a_duplicate_completion(self):
        out = self.report(["work"], [
            event("a", "work", "started", 1, "primary"),
            event("b", "work", "started"),
            event("c", "work", "completed"),
        ])
        self.assertEqual(out["jobs"], {"work": "completed"})
        self.assertEqual(out["repeated_starts"], ["work"])
        self.assertEqual(out["duplicates"], [])

    def test_distinct_completions_even_on_the_same_host_count(self):
        out = self.report(["work"], [
            event("a", "work", "completed"),
            event("b", "work", "completed"),
            event("c", "work", "completed"),
        ])
        self.assertEqual(out["jobs"], {"work": "duplicate"})
        self.assertEqual(out["duplicates"], ["work"])
        self.assertEqual(out["repeated_starts"], [])

    def test_epoch_order_spans_jobs_and_hosts_and_keeps_late_completions(self):
        out = self.report(["one", "two", "three"], [
            event("new", "one", "completed"),
            event("z", "two", "started", 0, "primary"),
            event("a", "one", "completed", 1, "primary"),
            event("y", "three", "started", 3),
            event("b", "three", "completed", 4),
        ])
        self.assertEqual(out["stale"], ["z", "a"])
        self.assertEqual(out["invalid"], ["y", "b"])
        self.assertEqual(out["duplicates"], ["one"])
        self.assertEqual(out["missing"], [])

    def test_conflicting_replay_is_an_error_without_a_report(self):
        first = event("a", "work", "started")
        data = dict(epoch=2, jobs=["work"], events=[first, dict(first, host="primary")])
        result = self.invoke(json.dumps(data).encode())
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertIn(b"id", result.stderr)


if __name__ == "__main__":
    unittest.main()
