"""Tests for tests/ci_plan.py: macOS shard hashing and same-tree main skip."""
from __future__ import annotations

import io
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ci_plan


class _Resp:
    def __init__(self, payload):
        self._raw = json.dumps(payload).encode("utf-8")

    def read(self):
        return self._raw

    def __enter__(self):
        return self

    def __exit__(self, *_):
        return False


class CiPlanTests(unittest.TestCase):
    def test_macos_shards_ignore_docs_and_website_edits(self):
        plan = {
            "groups": [
                {"id": "unit", "from": "engine", "needs": ["tests/rust.py"]},
                {
                    "id": "engine",
                    "each": "tests/{name}.rs",
                    "needs": ["Cargo.*", "src/**", "tests/*.rs", "tests/rust.py"],
                },
                {
                    "id": "installer",
                    "each": "release/test_{name}.py",
                    "needs": ["release/**", "site/install.*", "docs/releases.md"],
                },
                {
                    "id": "adapters",
                    "each": "adapters/test_{name}.py",
                    "needs": ["adapters/**"],
                },
            ]
        }
        files = [
            "Cargo.toml",
            "README.md",
            "docs/start.md",
            "docs/releases.md",
            "site/site.css",
            "site/install.sh",
            "desktop/src/App.tsx",
            "src/main.rs",
            "tests/rust.py",
            "tests/service.rs",
            "tests/improve.rs",
            "release/test_script.py",
            "adapters/test_access.py",
            "adapters/test_worker.py",
        ]
        shards = ci_plan.macos_shard_files(plan, files, parts=2)
        all_mac = set(shards[1]) | set(shards[2])
        self.assertNotIn("README.md", all_mac)
        self.assertNotIn("docs/start.md", all_mac)
        self.assertNotIn("site/site.css", all_mac)
        self.assertNotIn("desktop/src/App.tsx", all_mac)
        self.assertNotIn("tests/improve.rs", all_mac)
        self.assertIn("src/main.rs", all_mac)
        self.assertIn("site/install.sh", all_mac)
        self.assertIn("tests/service.rs", all_mac)
        self.assertIn("release/test_script.py", all_mac)
        self.assertIn("adapters/test_access.py", all_mac)

    def test_hash_changes_when_needed_file_changes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "a.rs").write_text("one", encoding="utf-8")
            h1 = ci_plan.hash_files(root, ["a.rs"], {})
            (root / "a.rs").write_text("two", encoding="utf-8")
            h2 = ci_plan.hash_files(root, ["a.rs"], {})
            self.assertNotEqual(h1, h2)

    def test_same_tree_verified_accepts_green_same_repo_pr_with_exact_tree(self):
        tree = "t" * 40
        responses = {
            "/commits/mainsha/pulls": [{
                "merged_at": "2026-12-23T04:00:00Z",
                "merge_commit_sha": "mergesha",
                "head": {"sha": "headsha", "repo": {"full_name": "ashlrai/spool"}},
            }],
            "/git/commits/mergesha": {"tree": {"sha": tree}},
            "/actions/workflows/ci.yml/runs?event=pull_request&head_sha=headsha&status=completed&per_page=10": {
                "workflow_runs": [{"id": 99, "conclusion": "success"}]
            },
            "/actions/runs/99/jobs?filter=latest&per_page=100": {
                "jobs": [
                    {"name": "Linux 1", "status": "completed", "conclusion": "success"},
                    {"name": "macOS 1", "status": "completed", "conclusion": "skipped"},
                    {"name": "Verified", "status": "completed", "conclusion": "success"},
                ]
            },
        }

        def opener(req, timeout=15):
            for suffix, payload in responses.items():
                if req.full_url.endswith(suffix):
                    return _Resp(payload)
            raise AssertionError(f"unexpected url: {req.full_url}")

        self.assertTrue(ci_plan.same_tree_verified("ashlrai/spool", "mainsha", tree, "tok", opener=opener))
        # Different tree must not match.
        self.assertFalse(ci_plan.same_tree_verified("ashlrai/spool", "mainsha", "x" * 40, "tok", opener=opener))

    def test_same_tree_verified_rejects_fork_pr_and_failed_verified(self):
        tree = "t" * 40

        def fork_opener(req, timeout=15):
            return _Resp([{
                "merged_at": "2026-12-23T04:00:00Z",
                "merge_commit_sha": "mergesha",
                "head": {"sha": "headsha", "repo": {"full_name": "stranger/spool"}},
            }])

        self.assertFalse(ci_plan.same_tree_verified("ashlrai/spool", "mainsha", tree, "tok", opener=fork_opener))

        def bad_job_opener(req, timeout=15):
            if req.full_url.endswith("/pulls"):
                return _Resp([{
                    "merged_at": "2026-12-23T04:00:00Z",
                    "merge_commit_sha": "mergesha",
                    "head": {"sha": "headsha", "repo": {"full_name": "ashlrai/spool"}},
                }])
            if req.full_url.endswith("/git/commits/mergesha"):
                return _Resp({"tree": {"sha": tree}})
            if "workflow_runs" in req.full_url or "workflows/ci.yml/runs" in req.full_url:
                return _Resp({"workflow_runs": [{"id": 99, "conclusion": "success"}]})
            return _Resp({"jobs": [{"name": "Verified", "status": "completed", "conclusion": "failure"}]})

        self.assertFalse(ci_plan.same_tree_verified("ashlrai/spool", "mainsha", tree, "tok", opener=bad_job_opener))


if __name__ == "__main__":
    unittest.main()
