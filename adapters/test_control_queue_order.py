"""Offline checks for one drain of the hosted control queue."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("control_queue_order.py")


def operation(name, sequence, kind="start", **fields):
    return dict(id=name, user_id="u1", factory_id="f1", kind=kind, sequence=sequence,
                state="pending", lease_expires_at=None) | fields


def command(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", PROGRAM], cwd=folder,
                              input=raw, capture_output=True, timeout=10)


def request(operations, now=100):
    return json.dumps(dict(now=now, operations=operations)).encode()


class ControlQueueTests(unittest.TestCase):
    def plan(self, operations, now=100):
        result = command(request(operations, now))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def assert_invalid(self, raw):
        result = command(raw)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr.startswith(b"control queue:"), result.stderr)

    def test_one_head_per_user_and_factory_independent_of_input_order(self):
        rows = [
            operation("later", 2),
            operation("flush", 5, "meter_flush", user_id="u2"),
            operation("provision", 1, "provision"),
            operation("stop", 3, "stop", factory_id="f2"),
        ]
        expected = dict(ready=["provision", "stop", "flush"], combined={})
        self.assertEqual(self.plan(rows), expected)
        self.assertEqual(self.plan(rows[::-1]), expected)

    def test_identical_starts_deduplicate_before_ties_are_ordered_by_id(self):
        first = operation("a", 1)
        rows = [operation("b", 1), first, dict(first)]
        expected = dict(ready=["a"], combined={"b": "a"})
        self.assertEqual(self.plan(rows), expected)
        self.assertEqual(self.plan(rows[::-1]), expected)

    def test_combine_pending_starts_and_drain_in_sequence(self):
        rows = [
            operation("z", 1),
            operation("a", 2),
            operation("b", 3),
            operation("stop", 4, "stop"),
            operation("next", 5),
            operation("again", 6),
            operation("save", 7, "checkpoint"),
            operation("last", 8),
        ]
        plan = self.plan(rows[::-1])
        self.assertEqual(plan, dict(ready=["z"], combined={"a": "z", "b": "z", "again": "next"}))
        for name in ("z", "stop", "next", "save", "last"):
            self.assertEqual(plan["ready"], [name])
            for row in rows:
                if row["id"] == name or plan["combined"].get(row["id"]) == name:
                    row["state"] = "completed"
            plan = self.plan(rows)
        self.assertEqual(plan, dict(ready=[], combined={}))
        self.assertEqual(self.plan([]), plan)

    def test_live_lease_blocks_only_its_factory_and_expiry_retries_the_same_id(self):
        running = operation("retry", 1, state="running", lease_expires_at=100)
        rows = [operation("later", 2), running, operation("free", 1, factory_id="f2")]
        self.assertEqual(self.plan(rows, 99), dict(ready=["free"], combined={}))
        for now in (100, 101):
            self.assertEqual(self.plan(rows, now), dict(ready=["retry", "free"], combined={}))
        self.assertEqual(self.plan(rows + [operation("earlier", 0)], 99)["ready"], ["free"])

    def test_fractional_time_does_not_round_up_to_expiry(self):
        running = operation("retry", 1, state="running", lease_expires_at=100)
        raw = request([running], now=99).replace(b"99", b"99.9999999999999999")
        result = command(raw)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), dict(ready=[], combined={}))

    def test_completed_operations_still_separate_starts(self):
        rows = [operation("before", 1), operation("done", 2, "stop", state="completed"),
                operation("after", 3)]
        self.assertEqual(self.plan(rows), dict(ready=["before"], combined={}))

    def test_conflicting_ids_are_rejected_across_states_and_users(self):
        row = operation("same", 1)
        for change in (dict(state="completed"), dict(user_id="u2"), dict(sequence=2)):
            with self.subTest(change=change):
                self.assert_invalid(request([row, row | change]))

    def test_malformed_input_never_emits_a_partial_plan(self):
        for raw in (b"{", b"\xff", b"[]", b'{"now":1,"now":2,"operations":[]}', b'{"now":1}',
                    request([], now=float("nan")), request([], now=-1),
                    request({}), request([], now=True), request([None]), request([{}])):
            with self.subTest(raw=raw):
                self.assert_invalid(raw)
        for change in (dict(id=" "), dict(factory_id=1), dict(user_id=None), dict(kind="run"),
                       dict(state=[]), dict(sequence=True), dict(sequence=-1),
                       dict(state="running"), dict(lease_expires_at="soon")):
            with self.subTest(change=change):
                self.assert_invalid(request([operation("valid", 1), operation("bad", 2) | change]))
