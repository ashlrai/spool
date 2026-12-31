"""Exercise the control retry planner through its JSON interface."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("control_retry_schedule.py")


def operation(name, **changes):
    return dict(id=name, user_id="u1", factory_id="f1", kind="provision",
                status="failed", failure_class="temporary", attempt_count=1,
                last_attempt_at=100, idempotency_key=name) | changes


def request(operations, **changes):
    data = dict(now=100, operations=operations, base_delay=10, max_delay=60, max_attempts=5)
    return json.dumps(data | changes).encode()


def command(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", PROGRAM], cwd=folder,
                              input=raw, capture_output=True, timeout=10)


class ControlRetryTests(unittest.TestCase):
    def plan(self, operations, **changes):
        result = command(request(operations, **changes))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_temporary_failure_becomes_ready_at_its_retry_time(self):
        rows = [operation("save", kind="checkpoint", attempt_count=3)]
        plan = self.plan(rows)
        [retry] = plan["future"]
        at = retry["retry_at"]
        self.assertLessEqual(140, at)
        self.assertLessEqual(at, 144)
        self.assertEqual(plan, dict(ready=[], future=[dict(id="save", retry_at=at)], failed=[]))
        self.assertEqual(self.plan(rows, now=at - 0.01), plan)
        self.assertEqual(self.plan(rows, now=at), dict(ready=["save"], future=[], failed=[]))

    def test_completed_and_running_block_stale_copies_in_either_order(self):
        rows = [
            operation("stale", idempotency_key="done"),
            operation("done", status="completed", failure_class=None),
            operation("busy", status="running", failure_class=None),
            operation("copy", idempotency_key="busy"),
        ]
        for order in (rows, rows[::-1]):
            self.assertEqual(self.plan(order, now=1000), dict(ready=[], future=[], failed=[]))

    def test_permanent_and_exhausted_failures_have_reasons_and_never_retry(self):
        rows = [operation("bad", failure_class="permanent"),
                operation("limit", attempt_count=5), operation("over", attempt_count=6),
                operation("copy", idempotency_key="bad", attempt_count=2),
                operation("stale", idempotency_key="limit")]
        self.assertEqual(self.plan(rows, now=1000), dict(ready=[], future=[], failed=[
            dict(id="bad", reason="permanent"), dict(id="limit", reason="max_attempts"),
            dict(id="over", reason="max_attempts")]))

    def test_new_pending_work_is_ready_once_and_cannot_bypass_backoff(self):
        pending = operation("new", status="pending", failure_class=None,
                            attempt_count=0, last_attempt_at=None)
        copy = pending | dict(id="copy")
        self.assertEqual(self.plan([]), dict(ready=[], future=[], failed=[]))
        self.assertEqual(self.plan([pending, copy]), dict(ready=["new"], future=[], failed=[]))
        retry = operation("retry", idempotency_key="new", status="pending")
        self.assertEqual(self.plan([pending, retry]), self.plan([retry]))

    def test_pending_duplicates_share_one_retry_only_within_a_user(self):
        rows = [
            operation("old", status="pending", last_attempt_at=0, idempotency_key="flush"),
            operation("flush", kind="meter_flush", factory_id="f2", attempt_count=2),
            operation("other", user_id="u2", idempotency_key="flush", last_attempt_at=0),
        ]
        plan = self.plan(rows + [rows[1]])
        self.assertEqual(plan["ready"], ["other"])
        self.assertEqual([row["id"] for row in plan["future"]], ["flush"])
        self.assertTrue(120 <= plan["future"][0]["retry_at"] <= 122)
        self.assertEqual(self.plan(rows[::-1]), plan)

    def test_jitter_depends_on_id_and_stays_within_both_limits(self):
        rows = [operation(str(i)) for i in range(32)]
        plan = self.plan(rows)
        self.assertEqual(self.plan(rows), plan)
        self.assertEqual(self.plan(rows[::-1])["future"], plan["future"][::-1])
        times = {row["retry_at"] for row in plan["future"]}
        self.assertGreater(len(times), 1)
        self.assertTrue(all(110 <= at <= 111 for at in times))
        capped = self.plan(rows, max_delay=10)
        self.assertEqual(capped["future"], [dict(id=row["id"], retry_at=110) for row in rows])
        fourth = self.plan([operation("four", attempt_count=4)])
        self.assertEqual(fourth["future"], [dict(id="four", retry_at=160)])
        huge = self.plan([operation("many", attempt_count=10**10)], max_attempts=10**11)
        self.assertEqual(huge["future"], [dict(id="many", retry_at=160)])

    def test_malformed_input_fails_without_a_partial_schedule(self):
        cases = [b"{", b"\xff", b"[]", b"{}", b'{"now":1,' + request([])[1:], request({}),
                 request([], now=float("nan")), request([], base_delay=-1),
                 request([], max_delay=0), request([], max_attempts=True), request([{}]),
                 request([operation("same"), operation("same", status="completed")])]
        for change in (dict(id=" "), dict(user_id=None), dict(factory_id=1), dict(kind="run"),
                       dict(status="unknown"), dict(failure_class="unknown"), dict(failure_class=None),
                       dict(attempt_count=0), dict(attempt_count=True), dict(last_attempt_at=None),
                       dict(status="pending", attempt_count=0), dict(idempotency_key="")):
            cases.append(request([operation("good"), operation("bad", **change)]))
        for raw in cases:
            with self.subTest(raw=raw):
                result = command(raw)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertTrue(result.stderr.startswith(b"control retry:"), result.stderr)


if __name__ == "__main__":
    unittest.main()
