"""Restore a reconnected computer from made-up job reports. Nothing is started."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("byo_connection_restore.py")
NOW = 1000


def computer(user="u1", identifier="mac", revoked=False):
    return {"user_id": user, "id": identifier, "revoked": revoked}


def reported(identifier, attempt="a1", state="running", result_id=None):
    return {"id": identifier, "attempt_id": attempt, "state": state,
            "result_id": result_id}


def cloud(identifier, user="u1", attempt="a1", state="interrupted",
          assigned="mac"):
    return {"id": identifier, "user_id": user, "attempt_id": attempt,
            "state": state, "assigned_computer": assigned}


def payload(**changes):
    data = {
        "now": NOW,
        "computer": computer(),
        "reported_jobs": [],
        "cloud_jobs": [],
    }
    data.update(changes)
    return data


def run(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
            input=text if isinstance(text, (bytes, bytearray)) else text.encode(),
            capture_output=True,
            cwd=folder,
        )


class ByoConnectionRestore(unittest.TestCase):
    def restore(self, data):
        result = run(json.dumps(data))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def assert_invalid(self, text):
        result = run(text)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def actions(self, out):
        return {row["job_id"]: row for row in out["actions"]}

    def test_a_revoked_computer_cannot_restore_any_work(self):
        out = self.restore(payload(
            computer=computer(revoked=True),
            reported_jobs=[reported("j1", state="completed", result_id="r1")],
            cloud_jobs=[cloud("j1")]))
        self.assertTrue(out["rejected"])
        self.assertFalse(out["available"])
        self.assertEqual(out["owned_jobs"], [])
        self.assertEqual(out["actions"], [])

    def test_a_verified_result_returned_after_reconnection_is_preserved(self):
        out = self.restore(payload(
            reported_jobs=[reported("j1", state="completed", result_id="r1")],
            cloud_jobs=[cloud("j1", state="interrupted")]))
        self.assertFalse(out["rejected"])
        self.assertTrue(out["available"])
        self.assertEqual(self.actions(out)["j1"], {
            "job_id": "j1",
            "action": "reconcile",
            "attempt_id": "a1",
            "result_id": "r1",
        })
        self.assertNotIn("j1", out["owned_jobs"])

    def test_a_job_reassigned_to_another_worker_is_not_started_again(self):
        out = self.restore(payload(
            reported_jobs=[reported("j1", attempt="a1", state="running")],
            cloud_jobs=[cloud("j1", attempt="a2", state="running",
                              assigned="other")]))
        self.assertEqual(self.actions(out)["j1"]["action"], "keep")
        self.assertEqual(self.actions(out)["j1"]["attempt_id"], "a2")
        self.assertEqual(self.actions(out)["j1"]["discard_attempt_id"], "a1")
        self.assertNotIn("j1", out["owned_jobs"])
        self.assertTrue(out["available"])

    def test_an_unfinished_job_with_no_other_owner_returns_to_the_queue(self):
        out = self.restore(payload(
            reported_jobs=[reported("j1", state="running")],
            cloud_jobs=[cloud("j1", state="interrupted", assigned="mac")]))
        self.assertEqual(self.actions(out)["j1"], {
            "job_id": "j1",
            "action": "requeue",
            "attempt_id": "a1",
        })
        self.assertNotIn("j1", out["owned_jobs"])
        self.assertTrue(out["available"])

    def test_jobs_of_another_user_and_unknown_jobs_are_ignored(self):
        out = self.restore(payload(
            reported_jobs=[reported("foreign"), reported("missing"),
                           reported("mine", state="running")],
            cloud_jobs=[cloud("foreign", user="u2"),
                        cloud("mine", state="running", assigned="mac")]))
        ignored = {row["job_id"]: row["reason"] for row in out["ignored"]}
        self.assertEqual(ignored["foreign"], "other user")
        self.assertEqual(ignored["missing"], "unknown")
        self.assertEqual(out["owned_jobs"], ["mine"])
        self.assertNotIn("foreign", self.actions(out))
        self.assertNotIn("missing", self.actions(out))

    def test_actions_are_deterministic_by_job_id(self):
        out = self.restore(payload(
            reported_jobs=[reported("b", state="running"),
                           reported("a", state="completed", result_id="r-a")],
            cloud_jobs=[cloud("b"), cloud("a")]))
        self.assertEqual([row["job_id"] for row in out["actions"]], ["a", "b"])

    def test_malformed_input_exits_with_code_2_and_no_stdout(self):
        self.assert_invalid("not json")
        self.assert_invalid("{}")
        self.assert_invalid(json.dumps(payload(now="soon")))
        self.assert_invalid(json.dumps(payload(reported_jobs="x")))
        self.assert_invalid(json.dumps(payload(
            computer={"user_id": "u1", "id": "mac"})))
        self.assert_invalid(json.dumps(payload(
            cloud_jobs=[cloud("j1"), cloud("j1")])))
        self.assert_invalid(b"\xff")


if __name__ == "__main__":
    unittest.main()
