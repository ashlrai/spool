"""A shared factory view shows only what the link allows, while it lasts."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

HERE = Path(__file__).parent
SCRIPT = HERE / "shared_factory_view.py"


def sample(**more):
    body = {
        "now": 1000,
        "share_id": "shr_1",
        "op": "read",
        "shares": [
            {
                "id": "shr_1",
                "user_id": "u1",
                "factory_id": "f1",
                "expires_at": 2000,
                "revoked": False,
            }
        ],
        "factory": {
            "user_id": "u1",
            "factory_id": "f1",
            "name": "Ridge factory",
            "tasks": [
                {
                    "title": "Fix the queue",
                    "state": "running",
                    "body": "secret task body",
                    "log": "secret log",
                    "repo": "secret/repo",
                    "computer": "mason-mac",
                    "token": "sk_secret",
                }
            ],
            "verified_per_hour": 2.5,
            "throughput": 9,
            "billing": {"owed": 40},
            "grants": ["g1"],
        },
    }
    body.update(more)
    return body


def run(body):
    return subprocess.run(
        [sys.executable, "-B", str(SCRIPT)],
        input=json.dumps(body),
        text=True,
        capture_output=True,
        check=False,
    )


class SharedFactoryView(unittest.TestCase):
    def read(self, body):
        done = run(body)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stderr, "")
        return json.loads(done.stdout)

    def test_a_valid_share_returns_the_allowed_fields_only(self):
        got = self.read(sample())
        self.assertEqual(got["status"], "ok")
        self.assertTrue(got["read_only"])
        self.assertEqual(got["name"], "Ridge factory")
        self.assertEqual(got["tasks"], [{"title": "Fix the queue", "state": "running"}])
        self.assertEqual(got["verified_per_hour"], 2.5)
        self.assertEqual(got["throughput"], 9)
        self.assertNotIn("user_id", got)
        self.assertNotIn("factory_id", got)
        self.assertNotIn("billing", got)
        self.assertNotIn("grants", got)
        task = got["tasks"][0]
        for field in ("body", "log", "repo", "computer", "token"):
            self.assertNotIn(field, task)

    def test_metrics_are_omitted_when_the_snapshot_lacks_them(self):
        body = sample()
        del body["factory"]["verified_per_hour"]
        del body["factory"]["throughput"]
        got = self.read(body)
        self.assertEqual(got["status"], "ok")
        self.assertNotIn("verified_per_hour", got)
        self.assertNotIn("throughput", got)

    def test_expired_revoked_and_unknown_shares_look_the_same(self):
        expired = sample()
        expired["shares"][0]["expires_at"] = 1000
        revoked = sample()
        revoked["shares"][0]["revoked"] = True
        unknown = sample(share_id="shr_missing")
        answers = [self.read(expired), self.read(revoked), self.read(unknown)]
        for got in answers:
            self.assertEqual(got["status"], "unavailable")
            self.assertTrue(got["read_only"])
            self.assertNotIn("name", got)
            self.assertNotIn("tasks", got)
        self.assertEqual(answers[0], answers[1])
        self.assertEqual(answers[1], answers[2])

    def test_a_snapshot_from_another_user_or_factory_is_not_returned(self):
        other_user = sample()
        other_user["factory"]["user_id"] = "u2"
        self.assertEqual(self.read(other_user)["status"], "unavailable")
        other_factory = sample()
        other_factory["factory"]["factory_id"] = "f2"
        self.assertEqual(self.read(other_factory)["status"], "unavailable")

    def test_a_write_operation_is_refused(self):
        got = self.read(sample(op="write"))
        self.assertEqual(got["status"], "refused")
        self.assertTrue(got["read_only"])
        self.assertNotIn("name", got)
        self.assertNotIn("tasks", got)

    def test_malformed_input_exits_two_and_writes_nothing_to_stdout(self):
        done = run({"now": 1000})
        self.assertEqual(done.returncode, 2)
        self.assertEqual(done.stdout, "")
        self.assertTrue(done.stderr)
        bad = subprocess.run(
            [sys.executable, "-B", str(SCRIPT)],
            input="{",
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(bad.returncode, 2)
        self.assertEqual(bad.stdout, "")


if __name__ == "__main__":
    unittest.main()
