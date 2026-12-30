"""Offline checks for the device-login state machine."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("device_login_state.py")


def command(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", PROGRAM],
            cwd=folder,
            input=raw,
            capture_output=True,
            timeout=10,
        )


class DeviceLoginStateTests(unittest.TestCase):
    def run_steps(self, steps, now=1000, seed="made-up"):
        result = command(json.dumps({"now": now, "seed": seed, "steps": steps}).encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)["results"]

    def test_start_poll_confirm_poll_gives_pending_then_a_token(self):
        start = self.run_steps([{"do": "start"}])[0]
        results = self.run_steps([
            {"do": "start"},
            {"do": "poll", "now": 1000},
            {"do": "confirm", "user_code": start["user_code"], "now": 1001},
            {"do": "poll", "now": 1006},
        ])
        self.assertEqual(results[1]["status"], "authorization_pending")
        self.assertEqual(results[3]["status"], "ok")
        self.assertTrue(results[3]["device_token"].startswith("tok_"))

    def test_a_second_token_poll_gives_used(self):
        start = self.run_steps([{"do": "start"}])[0]
        results = self.run_steps([
            {"do": "start"},
            {"do": "confirm", "user_code": start["user_code"], "now": 1001},
            {"do": "poll", "now": 1006},
            {"do": "poll", "now": 1012},
        ])
        self.assertEqual(results[2]["status"], "ok")
        self.assertEqual(results[3], {"status": "used"})

    def test_a_fast_poll_gives_slow_down(self):
        results = self.run_steps([
            {"do": "start"},
            {"do": "poll", "now": 1000},
            {"do": "poll", "now": 1001},
        ])
        self.assertEqual(results[2]["status"], "slow_down")

    def test_polling_after_expiry_gives_expired(self):
        results = self.run_steps([
            {"do": "start"},
            {"do": "expire", "now": 1002},
            {"do": "poll", "now": 1002},
        ])
        self.assertEqual(results[2]["status"], "expired")

    def test_malformed_input_exits_2_with_nothing_on_stdout(self):
        result = command(b"not json")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr)


if __name__ == "__main__":
    unittest.main()
