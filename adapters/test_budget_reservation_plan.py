"""Exercise cloud budget decisions through the JSON command."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("budget_reservation_plan.py")


def run(data):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder,
            input=data if isinstance(data, str) else json.dumps(data),
            capture_output=True,
            encoding="utf-8",
        )


def batch(**changes):
    data = dict(now=100, user_id="u1", period="p1", cap_cents=100,
                settled_cents=20, reservations=[], requests=[])
    data.update(changes)
    return data


def request(job, cents, user="u1"):
    return dict(job_id=job, user_id=user, estimated_cents=cents)


def reservation(job, cents, **fields):
    return dict(job_id=job, user_id="u1", period="p1", amount_cents=cents, **fields)


class BudgetReservationTests(unittest.TestCase):
    def plan(self, **fields):
        result = run(batch(**fields))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def assert_invalid(self, data):
        result = run(data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertIn("invalid input", result.stderr)

    def test_parallel_jobs_share_one_balance_in_priority_order(self):
        active = reservation("running", 30, expires_at=101)
        plan = self.plan(reservations=[active], requests=[
            request("first", 35), request("large", 20), request("small", 15),
        ])
        self.assertEqual(plan, {
            "new_reservations": [reservation("first", 35), reservation("small", 15)],
            "existing_reservations": [active],
            "deferred": [{"job_id": "large", "reason": "spend_cap"}],
            "remaining_cents": 0,
        })

    def test_expiry_releases_the_amount_and_job_id_at_now(self):
        held = dict(job_id="retry", amount_cents=60, expires_at=101)
        self.assertEqual(self.plan(reservations=[held])["remaining_cents"], 20)
        plan = self.plan(now=101, reservations=[held], requests=[request("retry", 70)])
        self.assertEqual(plan["existing_reservations"], [])
        self.assertEqual(plan["new_reservations"], [reservation("retry", 70)])
        self.assertEqual(plan["remaining_cents"], 10)

    def test_other_users_and_periods_neither_spend_nor_block_a_job(self):
        other = reservation("job", 80, expires_at=200)
        plan = self.plan(reservations=[dict(other, user_id="u2"), dict(other, period="p2")],
                         requests=[request("job", 5)])
        self.assertEqual(plan["existing_reservations"], [])
        self.assertEqual(plan["new_reservations"], [reservation("job", 5)])
        self.assertEqual(plan["remaining_cents"], 75)

    def test_retries_keep_the_first_reservation_even_at_the_cap(self):
        active = reservation("running", 30, expires_at=200)
        plan = self.plan(reservations=[active, active], requests=[
            request("next", 50), request("running", 90), request("next", 50),
        ])
        self.assertEqual(plan["existing_reservations"], [active])
        self.assertEqual(plan["new_reservations"], [reservation("next", 50)])
        self.assertEqual(plan["deferred"], [])
        self.assertEqual(plan["remaining_cents"], 0)

    def test_replay_does_not_use_the_rest_of_the_balance(self):
        jobs = [request("job", 25), request("job", 25)]
        first = self.plan(requests=jobs)
        self.assertEqual(first["new_reservations"], [reservation("job", 25)])
        self.assertEqual(first["remaining_cents"], 55)
        saved = [dict(row, expires_at=200) for row in first["new_reservations"]]
        replay = self.plan(reservations=saved, requests=jobs)
        self.assertEqual(replay["new_reservations"], [])
        self.assertEqual(replay["existing_reservations"], saved)
        self.assertEqual(replay["deferred"], [])
        self.assertEqual(replay["remaining_cents"], 55)

    def test_only_a_higher_supplied_cap_admits_the_deferred_job(self):
        jobs = [request("job", 81)]
        low = self.plan(requests=jobs)
        self.assertEqual(low["new_reservations"], [])
        self.assertEqual(low["deferred"], [{"job_id": "job", "reason": "spend_cap"}])
        self.assertEqual(low["remaining_cents"], 80)
        high = self.plan(cap_cents=102, requests=jobs)
        self.assertEqual(high["new_reservations"], [reservation("job", 81)])
        self.assertEqual(high["remaining_cents"], 1)
        self.assertEqual(high["deferred"], [])

    def test_zero_cost_jobs_stop_when_the_cap_is_reached(self):
        plan = self.plan(requests=[
            request("own", 0), request("paid", 80), request("late", 0),
        ])
        self.assertEqual(plan["new_reservations"],
                         [reservation("own", 0), reservation("paid", 80)])
        self.assertEqual(plan["deferred"], [{"job_id": "late", "reason": "spend_cap"}])
        self.assertEqual(plan["remaining_cents"], 0)
        over = self.plan(settled_cents=101, requests=[request("own", 0)])
        self.assertEqual(over["remaining_cents"], 0)
        self.assertEqual(over["deferred"], [{"job_id": "own", "reason": "spend_cap"}])

    def test_a_foreign_request_invalidates_the_batch_even_on_retry(self):
        self.assert_invalid(batch(requests=[request("job", 1), request("job", 1, "u2")]))

    def test_malformed_input_never_prints_a_partial_plan(self):
        active = reservation("job", 10, expires_at=200)
        for data in [
            "{", "[]", {}, batch(requests={}), batch(reservations=[None]),
            '{"cap_cents": 0, ' + json.dumps(batch())[1:],
            batch(cap_cents=float("nan")),
            batch(now=-1), batch(period=" "), batch(cap_cents=True),
            batch(settled_cents=-1), batch(reservations=[dict(active, expires_at=None)]),
            batch(reservations=[dict(active, amount_cents="10")]),
            batch(reservations=[active, dict(active, amount_cents=20)]),
            batch(requests=[request("ok", 1), request("bad", 1.5)]),
            batch(requests=[request("bad", -1)]), batch(requests=[request("", 1)]),
        ]:
            with self.subTest(data=data):
                self.assert_invalid(data)


if __name__ == "__main__":
    unittest.main()
