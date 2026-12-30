"""Exercise merge-batch planning with made-up changes and no checkout."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("merge_batches.py")


def change(identifier, *files, base="main"):
    return {"id": identifier, "files": list(files), "base": base}


def request(ready, size=2, landing=()):
    return {"batch_size": size, "landing": list(landing), "ready": list(ready)}


def run_command(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
            input=text if isinstance(text, (bytes, bytearray)) else text.encode(),
            capture_output=True,
            cwd=folder,
        )


class MergeBatches(unittest.TestCase):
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

    def test_disjoint_changes_share_a_batch_up_to_the_size(self):
        result = self.plan(request([
            change("a", "src/a"),
            change("b", "src/b"),
            change("c", "src/c"),
            change("d", "src/d"),
        ], size=3))
        self.assertEqual(result, {
            "batches": [
                {"changes": ["a", "b", "c"], "speculative": ["a", "b", "c"]},
                {"changes": ["d"], "speculative": ["a", "b", "c", "d"]},
            ],
        })

    def test_changes_sharing_a_file_are_split(self):
        result = self.plan(request([
            change("a", "src/shared", "src/a"),
            change("b", "src/b"),
            change("c", "src/shared"),
            change("d", "src/d"),
        ], size=4))
        self.assertEqual([batch["changes"] for batch in result["batches"]], [
            ["a", "b"],
            ["c", "d"],
        ])

    def test_speculative_view_includes_what_lands_before(self):
        landing = [change("landed", "docs/old"), change("queued", "docs/next")]
        result = self.plan(request([
            change("a", "src/a"),
            change("b", "src/a"),
            change("c", "src/c"),
        ], size=2, landing=landing))
        self.assertEqual(result["batches"], [
            {"changes": ["a"], "speculative": ["landed", "queued", "a"]},
            {"changes": ["b", "c"], "speculative": ["landed", "queued", "a", "b", "c"]},
        ])

    def test_order_is_kept(self):
        ready = [
            change("z", "one"),
            change("m", "two"),
            change("a", "one"),
            change("b", "three"),
        ]
        raw = json.dumps(request(ready, size=3, landing=[change("first", "zero")]))
        planned = self.plan(json.loads(raw))
        self.assertEqual([batch["changes"] for batch in planned["batches"]], [
            ["z", "m"],
            ["a", "b"],
        ])
        self.assertEqual(planned["batches"][0]["speculative"], ["first", "z", "m"])
        self.assertEqual(planned["batches"][1]["speculative"], ["first", "z", "m", "a", "b"])
        self.assertEqual(run_command(raw).stdout, run_command(raw).stdout)

    def test_empty_ready_queue_plans_no_batches(self):
        result = self.plan(request([], size=1, landing=[change("only", "x")]))
        self.assertEqual(result, {"batches": []})

    def test_malformed_input_exits_2_with_nothing_on_stdout(self):
        valid = request([change("a", "src/a")], size=1, landing=[change("land", "docs")])
        self.assert_invalid("{", "Invalid input")
        self.assert_invalid("[]", "object")
        self.assert_invalid(b"\xff", "Invalid input")
        fields = '"batch_size": 1, "landing": [], "ready": []'
        self.assert_invalid('{"landing": [],' + fields + "}", "duplicate")
        self.assert_invalid('{"extra": NaN,' + fields + "}", "NaN")
        for field in valid:
            with self.subTest(missing=field):
                broken = valid.copy()
                del broken[field]
                self.assert_invalid(json.dumps(broken), field)
        for field, value in [
            ("batch_size", 0), ("batch_size", -1), ("batch_size", 1.0), ("batch_size", True),
            ("landing", {}), ("ready", "a"),
        ]:
            with self.subTest(field=field, value=value):
                self.assert_invalid(json.dumps({**valid, field: value}), field)
        for bad, message in [
            (None, "ready[1]"),
            ({"files": ["x"], "base": "main"}, "id"),
            (change(" ", "x"), "id"),
            (change("a", "x"), "duplicate"),
            ({"id": "b", "base": "main"}, "files"),
            ({"id": "b", "files": "x", "base": "main"}, "files"),
            (change("b", ""), "files"),
            ({"id": "b", "files": ["x"]}, "base"),
            (change("b", "x", base=" "), "base"),
            (change("land", "x"), "duplicate"),
        ]:
            with self.subTest(bad=bad):
                payload = request([change("a", "ok"), bad], size=2, landing=[change("land", "docs")])
                self.assert_invalid(json.dumps(payload), message)


if __name__ == "__main__":
    unittest.main()
