"""Exercise the first-prompt context budget through the JSON command."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("prompt_context_budget.py")


def run(data):
    if not isinstance(data, (str, bytes)):
        data = json.dumps(data)
    if isinstance(data, str):
        data = data.encode("utf-8")
    with tempfile.TemporaryDirectory() as folder:
        done = subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder, input=data, capture_output=True,
        )
    return subprocess.CompletedProcess(
        done.args, done.returncode,
        done.stdout.decode("utf-8", "replace"),
        done.stderr.decode("utf-8", "replace"))


def batch(**changes):
    data = dict(max_bytes=100, files=[], candidates=[])
    data.update(changes)
    return data


def candidate(path, text, required=False, relevance=0):
    return dict(path=path, text=text, required=required, relevance=relevance)


class PromptContextBudgetTests(unittest.TestCase):
    def plan(self, **fields):
        result = run(batch(**fields))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def assert_invalid(self, data):
        result = run(data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertNotEqual(result.stderr, "")

    def test_required_files_come_before_higher_scoring_optional_ones(self):
        plan = self.plan(candidates=[
            candidate("notes.md", "later", relevance=99),
            candidate("AGENTS.md", "rules", required=True, relevance=0),
        ])
        self.assertEqual([row["path"] for row in plan["included"]],
                         ["AGENTS.md", "notes.md"])

    def test_a_large_file_does_not_block_a_smaller_later_one(self):
        plan = self.plan(max_bytes=10, candidates=[
            candidate("big.txt", "x" * 20, relevance=10),
            candidate("small.txt", "y" * 5, relevance=1),
        ])
        self.assertEqual([row["path"] for row in plan["included"]], ["small.txt"])
        self.assertEqual(plan["omitted"],
                         [{"path": "big.txt", "reason": "over_budget"}])
        self.assertEqual(plan["total_bytes"], 5)

    def test_text_is_counted_in_utf8_bytes(self):
        row = candidate("café.txt", "é" * 3)  # 6 UTF-8 bytes
        fits = self.plan(max_bytes=6, candidates=[row])
        self.assertEqual(fits["included"],
                         [{"path": "café.txt", "text": "é" * 3, "bytes": 6}])
        self.assertEqual(fits["total_bytes"], 6)
        tight = self.plan(max_bytes=5, candidates=[row])
        self.assertEqual(tight["included"], [])
        self.assertEqual(tight["omitted"],
                         [{"path": "café.txt", "reason": "over_budget"}])
        self.assertEqual(tight["total_bytes"], 0)

    def test_required_content_over_the_budget_is_an_error(self):
        for rows in [
            [candidate("must.md", "needed!", required=True)],
            [candidate("a.md", "one", required=True),
             candidate("b.md", "two", required=True)],
        ]:
            with self.subTest(rows=rows):
                self.assert_invalid(batch(max_bytes=4, candidates=rows))

    def test_job_named_files_follow_required_and_precede_the_rest(self):
        plan = self.plan(files=["named.md"], candidates=[
            candidate("top.md", "a", relevance=99),
            candidate("named.md", "b", relevance=1),
            candidate("AGENTS.md", "c", required=True, relevance=0),
        ])
        self.assertEqual([row["path"] for row in plan["included"]],
                         ["AGENTS.md", "named.md", "top.md"])

    def test_equal_relevance_breaks_ties_by_path(self):
        plan = self.plan(candidates=[
            candidate("z.md", "1", relevance=3),
            candidate("a.md", "2", relevance=3),
        ])
        self.assertEqual([row["path"] for row in plan["included"]],
                         ["a.md", "z.md"])

    def test_identical_paths_merge_and_appear_once(self):
        plan = self.plan(candidates=[
            candidate("same.md", "text", relevance=1),
            candidate("same.md", "text", required=True, relevance=9),
            candidate("other.md", "z", relevance=5),
        ])
        self.assertEqual([row["path"] for row in plan["included"]],
                         ["same.md", "other.md"])
        self.assertEqual(plan["total_bytes"], 5)

    def test_a_named_file_without_a_candidate_is_omitted(self):
        plan = self.plan(files=["ghost.md", "real.md"],
                         candidates=[candidate("real.md", "ok")])
        self.assertEqual([row["path"] for row in plan["included"]], ["real.md"])
        self.assertEqual(plan["omitted"],
                         [{"path": "ghost.md", "reason": "no_candidate"}])

    def test_malformed_input_never_prints_a_partial_plan(self):
        for data in [
            "{", "[]", b"\xff\xfe", 42,
            '{"max_bytes": 1, ' + json.dumps(batch())[1:],
            batch(max_bytes=-1), batch(max_bytes=1.5), batch(max_bytes="10"),
            batch(max_bytes=True), batch(files="x.txt"), batch(files=[""]),
            batch(candidates={}), batch(candidates=[{"text": "x"}]),
            batch(candidates=[{"path": "x"}]),
            batch(candidates=[candidate("p", "t", required="yes")]),
            batch(candidates=[candidate("p", "t", relevance="high")]),
            batch(candidates=[candidate("p", "a"), candidate("p", "b")]),
        ]:
            with self.subTest(data=data):
                self.assert_invalid(data)


if __name__ == "__main__":
    unittest.main()
