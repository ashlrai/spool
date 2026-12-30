"""The packs and spending in this forecast are made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

DAY = 86400
NOW = 100 * DAY
SCRIPT = Path(__file__).parent / "credit_expiry_forecast.py"


def run(body):
    payload = body if isinstance(body, str) else json.dumps(body)
    return subprocess.run(
        [sys.executable, "-B", str(SCRIPT)],
        input=payload,
        text=True,
        capture_output=True,
        check=False,
    )


def pack(pid, remaining, purchased_at=0, expires_at=None):
    row = {"id": pid, "purchased_at": purchased_at, "remaining": remaining}
    if expires_at is not None:
        row["expires_at"] = expires_at
    return row


class Forecast(unittest.TestCase):
    def read(self, packs, spending, window=7 * DAY, now=NOW):
        done = run({
            "now": now,
            "user_id": "usr_1",
            "window_seconds": window,
            "packs": packs,
            "spending": spending,
        })
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stderr, "")
        return json.loads(done.stdout)

    def test_sooner_expiring_credit_is_consumed_first(self):
        got = self.read(
            [pack("late", 30, expires_at=NOW + 20 * DAY),
             pack("soon", 15, expires_at=NOW + 2 * DAY)],
            [{"amount": 70, "at": NOW - DAY}],
        )
        self.assertEqual(got["order"], ["soon", "late"])
        self.assertEqual(got["exhausted_at"], NOW + 4.5 * DAY)
        self.assertEqual(got["projected_expired"], [])

    def test_credit_that_expires_before_use_is_reported_as_expired(self):
        got = self.read(
            [pack("a", 50, expires_at=NOW + 2 * DAY), pack("b", 5)],
            [{"amount": 70, "at": NOW - DAY}],
        )
        self.assertEqual(got["projected_expired"],
                         [{"id": "a", "amount": 30, "at": NOW + 2 * DAY}])
        self.assertEqual(got["exhausted_at"], NOW + 2.5 * DAY)

    def test_already_expired_credit_does_not_extend_the_forecast(self):
        got = self.read(
            [pack("dead", 999, expires_at=NOW - 1), pack("live", 10)],
            [{"amount": 35, "at": NOW - DAY}],
        )
        self.assertEqual(got["expired"], [{"id": "dead", "amount": 999, "at": NOW - 1}])
        self.assertEqual(got["order"], ["live"])
        self.assertEqual(got["exhausted_at"], NOW + 2 * DAY)

    def test_zero_spending_returns_no_exhaustion(self):
        got = self.read(
            [pack("a", 20, expires_at=NOW + 5 * DAY), pack("b", 10)],
            [],
        )
        self.assertIsNone(got["exhausted_at"])
        self.assertEqual(got["daily_spend"], 0)
        self.assertEqual(got["projected_expired"],
                         [{"id": "a", "amount": 20, "at": NOW + 5 * DAY}])

    def test_records_outside_the_window_do_not_count(self):
        got = self.read(
            [pack("a", 10)],
            [{"amount": 100, "at": NOW - 2 * DAY},
             {"amount": 5, "at": NOW - DAY // 2},
             {"amount": 50, "at": NOW + DAY}],
            window=DAY,
        )
        self.assertEqual(got["daily_spend"], 5)
        self.assertEqual(got["exhausted_at"], NOW + 2 * DAY)

    def test_the_result_is_labeled_a_projection(self):
        got = self.read([pack("a", 10)], [{"amount": 7, "at": NOW - DAY}])
        self.assertIs(got["projection"], True)

    def test_malformed_input_exits_2_and_writes_nothing(self):
        for body in (
            "not json",
            {"now": NOW},
            {"now": NOW, "user_id": "u", "window_seconds": DAY,
             "packs": [{"id": "a", "purchased_at": 0}], "spending": []},
            {"now": NOW, "user_id": "u", "window_seconds": DAY,
             "packs": [], "spending": [{"amount": -1, "at": 0}]},
        ):
            done = run(body)
            self.assertEqual(done.returncode, 2)
            self.assertEqual(done.stdout, "")
            self.assertTrue(done.stderr)


if __name__ == "__main__":
    unittest.main()
