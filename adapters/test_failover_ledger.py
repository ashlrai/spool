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
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-B", "-S", str(PROGRAM)],
                input=data, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def report(self, jobs, events, code=1):
        result = self.invoke(dict(epoch=2, jobs=jobs, events=events))
        self.assertEqual(result.returncode, code, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def assert_error(self, data, message):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertIn(message, result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def test_replays_after_takeover_leave_one_completion_and_one_pending_job(self):
        first = event("a", "work", "started", 1, "primary")
        done = event("b", "work", "completed")
        pending = event("c", "next", "started")
        replay = dict(reversed(first.items()))
        out = self.report(["work", "next"], [first, done, pending, replay, done], code=0)
        self.assertEqual(out, {
            "jobs": {"work": "completed", "next": "pending"},
            "missing": [], "duplicates": [], "repeated_starts": [],
            "invalid": [], "stale": [],
        })

    def test_no_events_means_lost_in_input_order(self):
        out = self.report(["z", "a"], [])
        self.assertEqual(out["jobs"], {"z": "lost", "a": "lost"})
        self.assertEqual(out["missing"], ["z", "a"])
        self.assertEqual(self.report([], [], code=0)["jobs"], {})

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

    def test_a_late_start_cannot_undo_a_completion(self):
        out = self.report(["work"], [
            event("done", "work", "completed"),
            event("start", "work", "started", 1, "primary"),
        ])
        self.assertEqual(out["jobs"], {"work": "completed"})
        self.assertEqual(out["stale"], ["start"])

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

    def test_future_and_stale_each_fail_on_their_own(self):
        future = event("future", "work", "started", 3)
        out = self.report(["work"], [future, future])
        self.assertEqual(out["invalid"], ["future"])
        self.assertEqual(out["stale"], [])
        late = event("late", "work", "completed", 1, "primary")
        out = self.report(["work"], [event("now", "work", "started"), late, late])
        self.assertEqual(out["invalid"], [])
        self.assertEqual(out["stale"], ["late"])
        self.assertEqual(out["jobs"], {"work": "completed"})

    def test_a_future_epoch_can_also_be_older_than_one_already_seen(self):
        out = self.report(["work"], [
            event("z", "work", "started", 4),
            event("a", "work", "completed", 3),
        ])
        self.assertEqual(out["invalid"], ["z", "a"])
        self.assertEqual(out["stale"], ["a"])

    def test_findings_follow_the_second_event_and_output_is_deterministic(self):
        data = dict(epoch=2, jobs=["a", "z"], events=[
            event("1", "a", "started"),
            event("2", "z", "started"),
            event("3", "z", "started"),
            event("4", "a", "started"),
            event("5", "z", "started"),
            event("6", "new", "completed"),
        ])
        first = self.invoke(data)
        self.assertEqual(first.returncode, 1, first.stderr)
        self.assertEqual(first.stdout, self.invoke(data).stdout)
        out = json.loads(first.stdout)
        self.assertEqual(out["jobs"], {"a": "pending", "z": "pending", "new": "completed"})
        self.assertEqual(out["repeated_starts"], ["z", "a"])
        self.assertEqual(out["duplicates"], [])

    def test_conflicting_replay_is_an_error_without_a_report(self):
        first = event("a", "work", "started")
        for change in (dict(host="primary"), dict(job="other"), dict(epoch=1), dict(kind="completed")):
            with self.subTest(change=change):
                events = [first, dict(first, **change)]
                self.assert_error(dict(epoch=2, jobs=["work", "other"], events=events),
                                  b"event id with different content")

    def test_malformed_json_or_ledger_never_prints_a_report(self):
        for data in (b"{", b"\xff", b'{"epoch":1,"epoch":2,"jobs":[],"events":[]}', [], {}):
            with self.subTest(data=data):
                self.assert_error(data, b"Invalid ledger")
        ledger = dict(epoch=2, jobs=["work"], events=[])
        for field, value in [
            ("epoch", True), ("epoch", -1), ("epoch", 2.0),
            ("jobs", "work"), ("jobs", [" "]), ("jobs", ["work", "work"]),
            ("events", {}), ("events", [None]), ("events", [{}]),
        ]:
            with self.subTest(field=field, value=value):
                self.assert_error({**ledger, field: value}, field.encode())

    def test_malformed_event_after_valid_records_never_prints_a_partial_report(self):
        first = event("a", "work", "started", 1)
        for field, value in [
            ("id", []), ("job", ""), ("host", None), ("kind", "failed"),
            ("epoch", True), ("epoch", -1), ("epoch", "1"),
        ]:
            with self.subTest(field=field, value=value):
                events = [first, {**first, field: value}]
                self.assert_error(dict(epoch=2, jobs=["work"], events=events),
                                  f"events[1].{field}".encode())


if __name__ == "__main__":
    unittest.main()
