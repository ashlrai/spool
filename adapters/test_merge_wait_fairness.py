"""Exercise merge-wait fairness with made-up changes and no checkout."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("merge_wait_fairness.py")


def change(identifier, ready_at, *files, repairs_main=False):
    return {"id": identifier, "files": list(files), "ready_at": ready_at,
            "repairs_main": repairs_main}


def request(ready, now=100, in_flight=()):
    return {"now": now, "in_flight": list(in_flight), "ready": list(ready)}


def run_command(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
            input=text if isinstance(text, (bytes, bytearray)) else text.encode(),
            capture_output=True,
            cwd=folder,
        )


class MergeWaitFairness(unittest.TestCase):
    def plan(self, payload):
        result = run_command(json.dumps(payload))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def assert_invalid(self, text, message=None):
        result = run_command(text)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)
        if message is not None:
            self.assertIn(message.encode() if isinstance(message, str) else message, result.stderr)

    def test_a_main_repair_is_ordered_first(self):
        result = self.plan(request([
            change("old", 10, "src/shared"),
            change("fix", 90, "src/shared", repairs_main=True),
            change("late", 95, "src/late", repairs_main=True),
        ]))
        self.assertEqual(result["groups"], [["fix", "late"], ["old"]])

    def test_disjoint_changes_share_a_group(self):
        result = self.plan(request([
            change("a", 30, "src/a"),
            change("b", 10, "src/b"),
            change("c", 20, "src/c"),
        ]))
        self.assertEqual(result["groups"], [["b", "c", "a"]])

    def test_overlapping_changes_keep_their_order(self):
        result = self.plan(request([
            change("a", 10, "x"),
            change("b", 20, "x", "y"),
            change("c", 30, "y"),
        ]))
        self.assertEqual(result["groups"], [["a"], ["b"], ["c"]])

    def test_later_change_never_overtakes_earlier_same_file(self):
        result = self.plan(request([
            change("a", 10, "shared"),
            change("b", 20, "other"),
            change("c", 30, "shared"),
        ]))
        self.assertEqual(result["groups"], [["a", "b"], ["c"]])

    def test_ready_ties_break_by_id(self):
        result = self.plan(request([
            change("z", 10, "p"),
            change("a", 10, "q"),
        ]))
        self.assertEqual(result["groups"], [["a", "z"]])

    def test_in_flight_overlap_starts_a_later_group(self):
        result = self.plan(request([
            change("blocked", 10, "src/a"),
            change("free", 20, "src/b"),
        ], in_flight=[{"files": ["src/a"]}]))
        self.assertEqual(result["groups"], [["free"], ["blocked"]])

    def test_waiting_seconds_report_now_minus_ready_at(self):
        result = self.plan(request([
            change("a", 40, "x"),
            change("b", 150, "y"),
        ], now=100))
        self.assertEqual(result["waiting"], {"a": 60, "b": 0})

    def test_empty_ready_queue_plans_no_groups(self):
        result = self.plan(request([], in_flight=[{"files": ["src/a"]}]))
        self.assertEqual(result, {"groups": [], "waiting": {}})

    def test_malformed_input_exits_2_with_nothing_on_stdout(self):
        valid = request([change("a", 10, "src/a")], in_flight=[{"files": ["src/x"]}])
        self.assert_invalid("{", "Invalid input")
        self.assert_invalid("[]", "object")
        self.assert_invalid(b"\xff", "Invalid input")
        fields = '"now": 1, "in_flight": [], "ready": []'
        self.assert_invalid('{"in_flight": [],' + fields + "}", "duplicate")
        self.assert_invalid('{"extra": NaN,' + fields + "}", "NaN")
        for field in valid:
            with self.subTest(missing=field):
                broken = valid.copy()
                del broken[field]
                self.assert_invalid(json.dumps(broken), field)
        for field, value in [
            ("now", -1), ("now", "soon"), ("now", True),
            ("in_flight", {}), ("ready", "a"),
        ]:
            with self.subTest(field=field, value=value):
                self.assert_invalid(json.dumps({**valid, field: value}), field)
        self.assert_invalid(json.dumps({**valid, "now": 1e999}), "Infinity")
        self.assert_invalid('{"now": 1e999, "in_flight": [], "ready": []}', "now")
        for bad, message in [
            (None, "ready[1]"),
            ({"files": ["x"], "ready_at": 1, "repairs_main": False}, "id"),
            (change(" ", 1, "x"), "id"),
            (change("a", 1, "x"), "duplicate"),
            ({"id": "b", "ready_at": 1, "repairs_main": False}, "files"),
            ({"id": "b", "files": "x", "ready_at": 1, "repairs_main": False}, "files"),
            (change("b", 1, ""), "files"),
            ({"id": "b", "files": ["x"], "repairs_main": False}, "ready_at"),
            ({"id": "b", "files": ["x"], "ready_at": "soon", "repairs_main": False}, "ready_at"),
            ({"id": "b", "files": ["x"], "ready_at": -1, "repairs_main": False}, "ready_at"),
            ({"id": "b", "files": ["x"], "ready_at": 1}, "repairs_main"),
            ({"id": "b", "files": ["x"], "ready_at": 1, "repairs_main": 1}, "repairs_main"),
        ]:
            with self.subTest(bad=bad):
                payload = request([change("a", 1, "ok"), bad])
                self.assert_invalid(json.dumps(payload), message)
        for bad in [None, {}, {"files": "x"}, {"files": [""]}]:
            with self.subTest(bad=bad):
                self.assert_invalid(json.dumps(request([], in_flight=[bad])), "in_flight")


if __name__ == "__main__":
    unittest.main()
