"""Resource dashboard rows from made-up readings. No network."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

SCRIPT = Path(__file__).resolve().with_name("resource_dashboard.py")


class ResourceDashboardTests(unittest.TestCase):
    def run_script(self, payload):
        return subprocess.run(
            [sys.executable, "-B", SCRIPT],
            input=json.dumps(payload).encode(),
            capture_output=True,
            timeout=10,
        )

    def rows(self, payload):
        result = self.run_script(payload)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_fresh_silent_and_never_seen_resources_get_the_right_state(self):
        rows = self.rows({
            "now": 100,
            "resources": [
                {"id": "a", "name": "Air", "kind": "computer", "last_seen": 50},
                {"id": "b", "name": "Pro", "kind": "computer", "last_seen": 10},
                {"id": "c", "name": "Plan", "kind": "plan"},
            ],
        })
        by_id = {row["id"]: row["state"] for row in rows}
        self.assertEqual(by_id, {"a": "answered", "b": "silent", "c": "unknown"})

    def test_missing_remaining_stays_unknown(self):
        rows = self.rows({
            "now": 10,
            "resources": [{"id": "a", "name": "Air", "kind": "computer", "last_seen": 10}],
        })
        self.assertEqual(rows[0]["remaining"], "unknown")

    def test_no_secret_field_or_value_appears(self):
        rows = self.rows({
            "now": 10,
            "resources": [{
                "id": "a", "name": "Air", "kind": "computer", "last_seen": 10,
                "token": "secret-token", "api_key": "secret-key",
            }],
        })
        text = json.dumps(rows)
        self.assertNotIn("token", text)
        self.assertNotIn("secret-token", text)
        self.assertNotIn("secret-key", text)

    def test_order_is_kind_then_name_then_id(self):
        rows = self.rows({
            "now": 10,
            "resources": [
                {"id": "2", "name": "B", "kind": "plan"},
                {"id": "1", "name": "A", "kind": "computer"},
                {"id": "3", "name": "A", "kind": "plan"},
            ],
        })
        self.assertEqual([row["id"] for row in rows], ["1", "3", "2"])

    def test_bad_input_exits_2_with_nothing_on_stdout(self):
        result = subprocess.run(
            [sys.executable, "-B", SCRIPT],
            input=b"not json",
            capture_output=True,
            timeout=10,
        )
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr)


if __name__ == "__main__":
    unittest.main()
