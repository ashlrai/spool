"""Exercise the worktree cleanup plan with made-up records. Nothing is deleted."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("worktree_cleanup_plan.py")


def item(identifier, size=100, kind="worktree", **flags):
    row = {"id": identifier, "size": size, "kind": kind, "managed": True,
           "in_use": False, "merged": True, "uncommitted": False,
           "unpushed": False, "personal": False, "last_used": 1000}
    row.update(flags)
    return row


def run(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
            input=text if isinstance(text, (bytes, bytearray)) else text.encode(),
            capture_output=True,
            cwd=folder,
        )


class WorktreeCleanupPlan(unittest.TestCase):
    def plan(self, worktrees, free=0, target=500):
        result = run(json.dumps(
            {"free_bytes": free, "target_free_bytes": target, "worktrees": worktrees}))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def assert_invalid(self, text, message=None):
        result = run(text)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)
        if message is not None:
            self.assertIn(message.encode(), result.stderr)

    def test_a_merged_managed_worktree_is_selected(self):
        out = self.plan([item("a", size=600)])
        self.assertEqual(out["remove"], [{"id": "a", "size": 600}])
        self.assertEqual(out["preserved"], [])
        self.assertTrue(out["target_met"])

    def test_active_dirty_and_unpushed_worktrees_are_preserved(self):
        out = self.plan([
            item("busy", in_use=True),
            item("dirty", uncommitted=True),
            item("ahead", unpushed=True),
            item("done"),
        ], target=100)
        self.assertEqual(out["remove"], [{"id": "done", "size": 100}])
        self.assertEqual(out["preserved"], [
            {"id": "busy", "reason": "in use"},
            {"id": "dirty", "reason": "uncommitted changes"},
            {"id": "ahead", "reason": "unpushed commits"},
        ])

    def test_a_worktree_whose_change_did_not_merge_is_preserved(self):
        out = self.plan([item("open", merged=False), item("done")], target=100)
        self.assertEqual(out["remove"], [{"id": "done", "size": 100}])
        self.assertEqual(out["preserved"], [{"id": "open", "reason": "not merged"}])

    def test_caches_and_build_outputs_go_before_worktrees(self):
        out = self.plan([
            item("old-work", size=200, last_used=10),
            item("cache", size=200, kind="cache", last_used=9000),
            item("build", size=200, kind="build", last_used=8000),
        ], target=400)
        # A rebuildable record goes first however old the worktree is.
        self.assertEqual([row["id"] for row in out["remove"]], ["build", "cache"])

    def test_a_cache_or_build_output_needs_no_merged_change(self):
        out = self.plan([item("cache", kind="cache", merged=False, size=600)])
        self.assertEqual(out["remove"], [{"id": "cache", "size": 600}])

    def test_least_recently_used_first_then_id(self):
        out = self.plan([
            item("b", last_used=50),
            item("a", last_used=50),
            item("c", last_used=10),
        ], target=200)
        self.assertEqual([row["id"] for row in out["remove"]], ["c", "a"])

    def test_a_record_never_used_counts_as_oldest(self):
        out = self.plan([item("recent", last_used=10), item("never", last_used=None)], target=100)
        self.assertEqual([row["id"] for row in out["remove"]], ["never"])

    def test_nothing_is_removed_while_enough_is_free(self):
        out = self.plan([item("a"), item("b", kind="cache")], free=800)
        self.assertEqual(out["remove"], [])
        self.assertTrue(out["target_met"])

    def test_selection_stops_once_the_target_is_met(self):
        out = self.plan(
            [item("a", size=300), item("b", size=300), item("c", size=300)],
            free=100)
        self.assertEqual([row["id"] for row in out["remove"]], ["a", "b"])
        self.assertTrue(out["target_met"])

    def test_an_unreachable_target_selects_every_candidate_and_reports_false(self):
        out = self.plan([item("a"), item("b")], target=1000)
        self.assertEqual([row["id"] for row in out["remove"]], ["a", "b"])
        self.assertFalse(out["target_met"])

    def test_unmanaged_and_personal_items_are_never_selected(self):
        out = self.plan([
            item("foreign", managed=False),
            item("mine", personal=True),
            item("done", size=500),
        ], target=400)
        self.assertEqual(out["remove"], [{"id": "done", "size": 500}])
        self.assertEqual(out["preserved"], [])

    def test_bad_input_fails_with_nothing_on_stdout(self):
        self.assert_invalid("not json")
        self.assert_invalid("{}")
        self.assert_invalid(json.dumps(
            {"free_bytes": 0, "target_free_bytes": 10, "worktrees": "x"}))
        self.assert_invalid(json.dumps(
            {"free_bytes": True, "target_free_bytes": 10, "worktrees": []}))
        self.assert_invalid(json.dumps(
            {"free_bytes": 0, "target_free_bytes": 10, "worktrees": [{"id": "a"}]}),
            "needs exactly")
        self.assert_invalid(json.dumps(
            {"free_bytes": 0, "target_free_bytes": 10,
             "worktrees": [item("a"), item("a")]}))


if __name__ == "__main__":
    unittest.main()
