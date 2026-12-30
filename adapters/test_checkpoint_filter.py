"""Made-up checkpoints only. Nothing here is a real key."""
import json
import subprocess
import sys
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("checkpoint_filter.py")


def run(text):
    return subprocess.run(
        [sys.executable, "-I", "-S", str(SCRIPT)],
        input=text, capture_output=True, text=True, timeout=30)


def filtered(checkpoint):
    done = run(json.dumps(checkpoint))
    assert done.returncode == 0 and not done.stderr, done.stderr
    return done.stdout, json.loads(done.stdout)


class CheckpointFilter(unittest.TestCase):
    def test_allowed_parts_stay_unchanged(self):
        checkpoint = {
            "queue": [{"id": "fix", "status": "queued", "priority": 2}],
            "receipts": {"fix": {"passed": True, "ms": 12.5}},
            "runs": [{"events": [], "tokens": {"input_tokens": 10, "output": 3}, "max_tokens": None}],
            "plans": [],
        }
        self.assertEqual(filtered(checkpoint)[1], {"checkpoint": checkpoint, "dropped": []})

    def test_other_parts_are_dropped_and_named(self):
        parts = ["vault", "auth", "pairing", "config", "push", "chat", "something_new"]
        checkpoint = {name: {"held": f"planted-{name}-value"} for name in parts}
        checkpoint["queue"] = []
        out, result = filtered(checkpoint)
        self.assertEqual(result, {"checkpoint": {"queue": []}, "dropped": parts})
        self.assertNotIn("planted", out)

    def test_secret_fields_are_dropped_at_any_depth_and_their_paths_named(self):
        names = ["token", "api_key", "apiKey", "APIKey", "key", "client-secret", "Cookie",
                 "set_cookie", "password", "authtoken", "Authorization", "private_keys"]
        checkpoint = {"runs": [{"id": "r", "env": {name: "planted-value" for name in names}}],
                      "plans": {"refresh_tokens": ["planted-list"], "tokens": "planted-text",
                                "max_tokens": {"secret": 1234567}, "monkey": "stays"}}
        out, result = filtered(checkpoint)
        self.assertEqual(result["checkpoint"], {
            "runs": [{"id": "r", "env": {}}], "plans": {"monkey": "stays"}})
        self.assertEqual(result["dropped"], [f"runs[0].env.{name}" for name in names] + [
            "plans.refresh_tokens", "plans.tokens", "plans.max_tokens"])
        self.assertNotIn("planted", out)
        self.assertNotIn("1234567", out)

    def test_malformed_input_prints_nothing_and_quotes_nothing(self):
        for text in ["", "planted", '["planted"]', '{"queue": NaN}', '{"queue": 1, "queue": "planted"}',
                     '{"queue": "planted"', '{"queue": ' + "[" * 100_000 + "]" * 100_000 + "}"]:
            done = run(text)
            self.assertEqual((done.returncode, done.stdout), (2, ""), text[:40])
            self.assertIn("checkpoint_filter:", done.stderr)
            self.assertNotIn("planted", done.stderr)


if __name__ == "__main__":
    unittest.main()
