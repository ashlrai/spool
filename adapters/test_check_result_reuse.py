"""Reuse a passing check result when identical inputs were verified."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("check_result_reuse.py")


def request(identifier, check, files, lock="L", tool="1", config="C", **extra):
    row = {"id": identifier, "check": check, "files": files,
           "lock": lock, "tool": tool, "config": config}
    row.update(extra)
    return row


def result(check, files, outcome="passed", at=9000, lock="L", tool="1", config="C"):
    row = {"check": check, "files": files,
           "lock": lock, "tool": tool, "config": config}
    if outcome is not None:
        row["result"] = outcome
    if at is not None:
        row["at"] = at
    return row


class CheckResultReuse(unittest.TestCase):
    def invoke(self, data):
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            outcome = subprocess.run(
                [sys.executable, "-I", "-B", "-S", str(PROGRAM)],
                input=data, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return outcome

    def report(self, payload):
        outcome = self.invoke(payload)
        self.assertEqual(outcome.returncode, 0, outcome.stderr)
        self.assertEqual(outcome.stderr, b"")
        return json.loads(outcome.stdout)

    def test_an_unrelated_file_change_reuses_a_passing_result(self):
        out = self.report({
            "now": 10000, "max_age": 3600,
            "deps": {"lint": ["src/**"]},
            "requests": [request("a", "lint", {"src/x.py": "fx", "docs/y.md": "new"})],
            "results": [result("lint", {"src/x.py": "fx", "docs/y.md": "old"})],
        })
        self.assertEqual([entry["id"] for entry in out["reused"]], ["a"])
        self.assertEqual(out["run"], [])
        self.assertEqual(out["waiting"], [])

    def test_a_changed_dependency_lock_or_tool_version_reruns(self):
        out = self.report({
            "now": 10000, "max_age": 3600,
            "deps": {"lint": ["src/**"]},
            "requests": [
                request("dep", "lint", {"src/x.py": "changed"}),
                request("lock", "lint", {"src/x.py": "fx"}, lock="L2"),
                request("tool", "lint", {"src/x.py": "fx"}, tool="2"),
                request("config", "lint", {"src/x.py": "fx"}, config="C2"),
            ],
            "results": [result("lint", {"src/x.py": "fx"})],
        })
        self.assertEqual(out["reused"], [])
        self.assertEqual(
            [entry["id"] for entry in out["run"]],
            ["dep", "lock", "tool", "config"],
        )

    def test_failed_and_expired_results_are_never_reused(self):
        out = self.report({
            "now": 10000, "max_age": 100,
            "deps": {"lint": ["src/**"]},
            "requests": [
                request("failed", "lint", {"src/x.py": "fx"}),
                request("expired", "lint", {"src/x.py": "fy"}),
                request("unfinished", "lint", {"src/x.py": "fz"}),
            ],
            "results": [
                result("lint", {"src/x.py": "fx"}, outcome="failed"),
                result("lint", {"src/x.py": "fy"}),
                result("lint", {"src/x.py": "fz"}, outcome="running", at=None),
            ],
        })
        self.assertEqual(out["reused"], [])
        reasons = {entry["id"]: entry["reason"] for entry in out["run"]}
        self.assertEqual(reasons["failed"], "no passing cached result")
        self.assertEqual(reasons["expired"], "cached result expired")
        self.assertEqual(reasons["unfinished"], "no passing cached result")

    def test_identical_requests_share_one_run(self):
        out = self.report({
            "now": 10000, "max_age": 3600,
            "deps": {"lint": ["src/**"]},
            "requests": [
                request("a", "lint", {"src/x.py": "fx"}),
                request("b", "lint", {"src/x.py": "fx"}),
                request("c", "lint", {"src/x.py": "fx"}),
            ],
            "results": [],
        })
        self.assertEqual([entry["id"] for entry in out["run"]], ["a"])
        self.assertEqual(
            [(entry["id"], entry["waits"]) for entry in out["waiting"]],
            [("b", "a"), ("c", "a")],
        )

    def test_identical_requests_share_one_reused_result(self):
        out = self.report({
            "now": 10000, "max_age": 3600,
            "deps": {"lint": ["src/**"]},
            "requests": [
                request("a", "lint", {"src/x.py": "fx"}),
                request("b", "lint", {"src/x.py": "fx"}),
            ],
            "results": [result("lint", {"src/x.py": "fx"})],
        })
        self.assertEqual([entry["id"] for entry in out["reused"]], ["a", "b"])
        self.assertEqual(out["run"], [])
        self.assertEqual(out["waiting"], [])

    def test_not_reusable_and_unknown_dependencies_always_run(self):
        out = self.report({
            "now": 10000, "max_age": 3600,
            "deps": {"lint": ["src/**"]},
            "requests": [
                request("x", "lint", {"src/x.py": "fx"}, reusable=False),
                request("y", "lint", {"src/x.py": "fx"}, reusable=False),
                request("z", "mystery", {"src/x.py": "fx"}),
            ],
            "results": [
                result("lint", {"src/x.py": "fx"}),
                result("mystery", {"src/x.py": "fx"}),
            ],
        })
        self.assertEqual(out["reused"], [])
        self.assertEqual(out["waiting"], [])
        reasons = {entry["id"]: entry["reason"] for entry in out["run"]}
        self.assertEqual(reasons["x"], "marked not reusable")
        self.assertEqual(reasons["y"], "marked not reusable")
        self.assertEqual(reasons["z"], "dependency paths unknown")

    def test_malformed_input_exits_2_without_output(self):
        for payload in (b"not json", b"[1, 2]", {"requests": []}, {"now": "x"}):
            outcome = self.invoke(payload)
            self.assertEqual(outcome.returncode, 2, payload)
            self.assertEqual(outcome.stdout, b"", payload)
            self.assertNotEqual(outcome.stderr, b"", payload)


if __name__ == "__main__":
    unittest.main()
