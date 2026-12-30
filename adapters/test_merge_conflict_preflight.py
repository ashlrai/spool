"""Exercise merge-conflict preflight with made-up changes and no checkout."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("merge_conflict_preflight.py")


def change(identifier, *paths, head=None):
    return {
        "id": identifier,
        "paths": list(paths),
        "head": head if head is not None else identifier + "-head",
    }


def result(a, b, conflict, head_a=None, head_b=None):
    return {
        "changes": [a, b],
        "heads": {
            a: head_a if head_a is not None else a + "-head",
            b: head_b if head_b is not None else b + "-head",
        },
        "conflict": conflict,
    }


def request(ready, results=()):
    return {"ready": list(ready), "results": list(results)}


def run_command(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
            input=text if isinstance(text, (bytes, bytearray)) else text.encode(),
            capture_output=True,
            cwd=folder,
        )


class MergeConflictPreflight(unittest.TestCase):
    def plan(self, payload):
        outcome = run_command(json.dumps(payload))
        self.assertEqual(outcome.returncode, 0, outcome.stderr)
        self.assertEqual(outcome.stderr, b"")
        return json.loads(outcome.stdout)

    def assert_invalid(self, text, message=None):
        outcome = run_command(text)
        self.assertEqual(outcome.returncode, 2, outcome.stderr)
        self.assertEqual(outcome.stdout, b"")
        self.assertTrue(outcome.stderr)
        self.assertNotIn(b"Traceback", outcome.stderr)
        if message is not None:
            self.assertIn(message.encode() if isinstance(message, str) else message, outcome.stderr)

    def test_earlier_conflicting_change_stays_and_later_is_deferred(self):
        planned = self.plan(request(
            [change("a", "src/a"), change("b", "src/a"), change("c", "src/c")],
            [result("a", "b", True)],
        ))
        self.assertEqual(planned, {
            "kept": ["a", "c"],
            "deferred": [{"id": "b", "blocked_by": ["a"]}],
            "checks": [],
        })

    def test_every_kept_cause_of_a_deferral_is_recorded(self):
        planned = self.plan(request(
            [change("a", "src/a"), change("b", "src/b"), change("c", "src/c")],
            [result("a", "c", True), result("b", "c", True)],
        ))
        self.assertEqual(planned["kept"], ["a", "b"])
        self.assertEqual(planned["deferred"], [{"id": "c", "blocked_by": ["a", "b"]}])
        self.assertEqual(planned["checks"], [])

    def test_stale_conflict_does_not_defer_a_change(self):
        planned = self.plan(request(
            [change("a", "src/a"), change("b", "src/a", head="b-new")],
            [result("a", "b", True, head_b="b-old")],
        ))
        self.assertEqual(planned["kept"], ["a", "b"])
        self.assertEqual(planned["deferred"], [])
        self.assertEqual(planned["checks"], [["a", "b"]])

    def test_overlapping_paths_without_a_result_request_a_merge_check(self):
        planned = self.plan(request([
            change("a", "src/a"),
            change("b", "src/a", "src/b"),
            change("c", "src/c"),
        ]))
        self.assertEqual(planned["kept"], ["a", "b", "c"])
        self.assertEqual(planned["deferred"], [])
        self.assertEqual(planned["checks"], [["a", "b"]])

    def test_clean_current_result_keeps_both_without_a_check(self):
        planned = self.plan(request(
            [change("a", "src/a"), change("b", "src/a")],
            [result("a", "b", False)],
        ))
        self.assertEqual(planned, {"kept": ["a", "b"], "deferred": [], "checks": []})

    def test_deferred_changes_do_not_defer_later_changes(self):
        planned = self.plan(request(
            [change("a", "src/a"), change("b", "src/x"), change("c", "src/x")],
            [result("a", "b", True), result("b", "c", True)],
        ))
        self.assertEqual(planned["kept"], ["a", "c"])
        self.assertEqual(planned["deferred"], [{"id": "b", "blocked_by": ["a"]}])
        self.assertEqual(planned["checks"], [])

    def test_disjoint_changes_need_no_check(self):
        planned = self.plan(request([
            change("a", "src/a"), change("b", "src/b"), change("c", "src/c"),
        ]))
        self.assertEqual(planned, {
            "kept": ["a", "b", "c"], "deferred": [], "checks": []})

    def test_empty_queue_keeps_nothing(self):
        planned = self.plan(request([]))
        self.assertEqual(planned, {"kept": [], "deferred": [], "checks": []})

    def test_malformed_input_exits_2_with_nothing_on_stdout(self):
        valid = request([change("a", "src/a")])
        self.assert_invalid("{", "Invalid input")
        self.assert_invalid("[]", "object")
        self.assert_invalid(b"\xff", "Invalid input")
        fields = '"ready": [], "results": []'
        self.assert_invalid('{"ready": [],' + fields + "}", "duplicate")
        self.assert_invalid('{"extra": NaN,' + fields + "}", "NaN")
        for field in valid:
            with self.subTest(missing=field):
                broken = valid.copy()
                del broken[field]
                self.assert_invalid(json.dumps(broken), field)
        for field, value in [("ready", {}), ("ready", "a"), ("results", {}), ("results", 1)]:
            with self.subTest(field=field, value=value):
                self.assert_invalid(json.dumps({**valid, field: value}), field)
        for bad, message in [
            (None, "ready[1]"),
            ({"paths": ["x"], "head": "h"}, "id"),
            (change(" ", "x"), "id"),
            (change("a", "x"), "duplicate"),
            ({"id": "b", "head": "h"}, "paths"),
            ({"id": "b", "paths": "x", "head": "h"}, "paths"),
            (change("b", ""), "paths"),
            ({"id": "b", "paths": ["x"]}, "head"),
            ({"id": "b", "paths": ["x"], "head": " "}, "head"),
        ]:
            with self.subTest(bad=bad):
                payload = request([change("a", "ok"), bad])
                self.assert_invalid(json.dumps(payload), message)
        for bad, message in [
            (None, "results[0]"),
            ("a-b", "object"),
            ({"changes": "a-b", "heads": {}, "conflict": True}, "changes"),
            ({"changes": ["a"], "heads": {"a": "h"}, "conflict": True}, "two"),
            ({"changes": ["a", "a"], "heads": {"a": "h"}, "conflict": True}, "different"),
            ({"changes": ["a", "b"], "conflict": True}, "heads"),
            ({"changes": ["a", "b"], "heads": {"a": "h"}, "conflict": True}, "heads"),
            ({"changes": ["a", "b"], "heads": {"a": " ", "b": "h"}, "conflict": True}, "heads"),
            ({"changes": ["a", "b"], "heads": {"a": "h", "b": "h"}}, "conflict"),
            ({"changes": ["a", "b"], "heads": {"a": "h", "b": "h"}, "conflict": "yes"}, "conflict"),
        ]:
            with self.subTest(bad=bad):
                self.assert_invalid(json.dumps(request([change("a", "x")], [bad])), message)
        disagree = request(
            [change("a", "x"), change("b", "y")],
            [result("a", "b", True), result("a", "b", False)],
        )
        self.assert_invalid(json.dumps(disagree), "disagree")


if __name__ == "__main__":
    unittest.main()
