"""Cloud log redaction on made-up events. No network."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

SCRIPT = Path(__file__).resolve().with_name("cloud_log_redact.py")


class CloudLogRedactTests(unittest.TestCase):
    def lines(self, text):
        result = subprocess.run(
            [sys.executable, "-B", SCRIPT],
            input=text.encode(),
            capture_output=True,
            timeout=10,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return [json.loads(row) for row in result.stdout.decode().splitlines()]

    def test_ids_stay(self):
        rows = self.lines(json.dumps({
            "request_id": "r1",
            "user_id": "u1",
            "factory_id": "f1",
            "route": "/status",
            "status": 200,
            "duration_ms": 4,
            "time": 10,
        }) + "\n")
        self.assertEqual(rows[0]["request_id"], "r1")
        self.assertEqual(rows[0]["user_id"], "u1")
        self.assertEqual(rows[0]["factory_id"], "f1")

    def test_secret_fields_at_any_depth_are_removed(self):
        rows = self.lines(json.dumps({
            "request_id": "r1",
            "authorization": "Bearer abc",
            "nested": {"token": "hidden", "cookie": "sid"},
        }) + "\n")
        text = json.dumps(rows)
        self.assertNotIn("authorization", text)
        self.assertNotIn("hidden", text)
        self.assertNotIn("Bearer abc", text)

    def test_a_bearer_token_inside_a_message_is_replaced(self):
        rows = self.lines(json.dumps({
            "request_id": "r1",
            "route": "saw Bearer abc.def",
        }) + "\n")
        self.assertEqual(rows[0]["route"], "saw [removed]")

    def test_a_bad_line_does_not_echo_its_text(self):
        rows = self.lines("token=super-secret\n")
        self.assertEqual(rows, [{"error": "not JSON"}])
        self.assertNotIn("super-secret", json.dumps(rows))


if __name__ == "__main__":
    unittest.main()
