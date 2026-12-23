import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import tests.ci_plan as ci_plan


class CiPlanTests(unittest.TestCase):
    def test_needed_linux_shards_prunes_already_passed_shards(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake_bin = Path(tmp) / "spool"
            fake_bin.write_text("#!/bin/sh\n", encoding="utf-8")

            def fake_run(cmd, **_kwargs):
                part = cmd[cmd.index("--part") + 1]
                groups = " ".join(cmd[cmd.index("--part") + 2:])
                # Only Linux 2 (engine 1/3) and Interface 5 (ui 5/5) have unpassed checks.
                if (part == "1/3" and "--except" in groups) or (part == "5/5" and "--only ui" in groups):
                    out = json.dumps({"checks": 5, "known": 4, "run": ["docs"], "status": "listed"})
                else:
                    out = json.dumps({"checks": 5, "known": 5, "run": [], "status": "listed"})
                return subprocess.CompletedProcess(cmd, 0, stdout=out, stderr="")

            with patch.object(subprocess, "run", side_effect=fake_run):
                picked = ci_plan.needed_linux_shards(fake_bin, Path(tmp))

            self.assertEqual([s["name"] for s in picked], ["Linux 2", "Interface 5"])

    def test_needed_linux_shards_falls_back_to_all_when_binary_missing(self):
        with tempfile.TemporaryDirectory() as tmp:
            picked = ci_plan.needed_linux_shards(Path(tmp) / "missing-spool", Path(tmp))
            self.assertEqual(len(picked), len(ci_plan.LINUX_SHARDS))

    def test_needed_windows_parts_skips_cache_hits(self):
        self.assertEqual(ci_plan.needed_windows_parts({1: True, 2: True, 3: True, 4: True}), [])
        self.assertEqual(ci_plan.needed_windows_parts({1: True, 2: False, 3: True, 4: False}), [2, 4])
        self.assertEqual(ci_plan.needed_windows_parts({}), [1, 2, 3, 4])

    def test_each_event_starts_only_what_it_is_for(self):
        def plan(event, same_tree=False):
            with tempfile.TemporaryDirectory() as tmp:
                out = Path(tmp) / "out"
                env = {"GITHUB_EVENT_NAME": event, "GITHUB_REF": "refs/heads/main", "GITHUB_OUTPUT": str(out), "SPOOL_MEMORY": tmp}
                everything = list(ci_plan.LINUX_SHARDS)
                with patch.dict(ci_plan.os.environ, env), \
                        patch.object(ci_plan, "git_tree", return_value="treesha"), \
                        patch.object(ci_plan, "needed_linux_shards", return_value=everything), \
                        patch.object(ci_plan, "same_tree_verified", return_value=same_tree):
                    ci_plan.main()
                told = dict(line.split("=", 1) for line in out.read_text(encoding="utf-8").splitlines())
            return [s["name"] for s in json.loads(told["check_matrix"])], json.loads(told["windows_matrix"])

        names = [s["name"] for s in ci_plan.LINUX_SHARDS]
        self.assertEqual(plan("pull_request"), (names, []))
        # Requests that are green alone can break the build together.
        self.assertEqual(plan("merge_group"), (["Linux 1"], []))
        self.assertEqual(plan("push"), (names, [1, 2, 3, 4]))
        # No request ran on Windows, so the same files are no reason to skip it.
        self.assertEqual(plan("push", same_tree=True), ([], [1, 2, 3, 4]))

    def test_same_tree_verified_accepts_green_same_repo_pr_with_exact_tree(self):
        def fake_fetch(path, _token):
            if path.endswith("/commits/mainsha/pulls"):
                return [{"head": {"sha": "prsha", "repo": {"full_name": "ashlrai/spool"}}, "base": {"ref": "main"}}]
            if path.endswith("/git/commits/prsha"):
                return {"tree": {"sha": "treesha"}}
            if "actions/runs?head_sha=prsha" in path:
                return {"workflow_runs": [{"id": 99, "name": "Verify", "status": "completed", "conclusion": "success"}]}
            if path.endswith("/actions/runs/99/jobs?filter=latest&per_page=100"):
                return {"jobs": [{"name": "Verified", "status": "completed", "conclusion": "success"}]}
            raise AssertionError(path)

        self.assertTrue(ci_plan.same_tree_verified("ashlrai/spool", "mainsha", "treesha", "tok", fetch=fake_fetch))

    def test_same_tree_verified_rejects_fork_or_tree_mismatch_or_failed_verified(self):
        def fork_fetch(path, _token):
            if path.endswith("/commits/mainsha/pulls"):
                return [{"head": {"sha": "prsha", "repo": {"full_name": "outside/spool"}}, "base": {"ref": "main"}}]
            raise AssertionError(path)

        self.assertFalse(ci_plan.same_tree_verified("ashlrai/spool", "mainsha", "treesha", "tok", fetch=fork_fetch))

        def red_fetch(path, _token):
            if path.endswith("/commits/mainsha/pulls"):
                return [{"head": {"sha": "prsha", "repo": {"full_name": "ashlrai/spool"}}, "base": {"ref": "main"}}]
            if path.endswith("/git/commits/prsha"):
                return {"tree": {"sha": "treesha"}}
            if "actions/runs?head_sha=prsha" in path:
                return {"workflow_runs": [{"id": 99, "name": "Verify", "status": "completed", "conclusion": "success"}]}
            if path.endswith("/actions/runs/99/jobs?filter=latest&per_page=100"):
                return {"jobs": [{"name": "Verified", "status": "completed", "conclusion": "failure"}]}
            raise AssertionError(path)

        self.assertFalse(ci_plan.same_tree_verified("ashlrai/spool", "mainsha", "treesha", "tok", fetch=red_fetch))


if __name__ == "__main__":
    unittest.main()
