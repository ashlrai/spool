"""The plans have the shape of `site/pricing.json`. The customer is made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("billing_period_rollover.py")
PRICING = {"plans": [
    {"id": "pro", "per_seat": False, "min_seats": 1, "included": {"hosted_factory_hours": 730, "agent_runs": 200, "compute_minutes": 4000}},
    {"id": "team", "per_seat": True, "min_seats": 2, "included": {"hosted_factory_hours": 730, "agent_runs": 400, "compute_minutes": 8000}},
    {"id": "enterprise", "per_seat": True, "min_seats": 1, "included": {"hosted_factory_hours": None, "agent_runs": None, "compute_minutes": None}}]}
NOTHING = {"flushes": [], "unacknowledged": [], "next_period": None}


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def meter(total, flushed=0, last=1):
    return {"total": total, "flushed": flushed, "final_sequence": last}


def ending(now=2000, plan="pro", seats=1, arrived=(), closed=(), credit=0, **meters):
    return {"now": now, "customer_id": "usr_a", "plan_id": plan, "seats": seats, "credit_cents": credit, "pricing": PRICING, "meters": meters,
            "period": {"id": "2026-12", "start": 1000, "end": 2000}, "next_period": {"id": "2027-01", "start": 2000, "end": 3000},
            "acknowledged": list(arrived), "closed_periods": list(closed)}


class RolloverTests(unittest.TestCase):
    def read(self, **changes):
        done = run(ending(**changes))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)

    def test_nothing_happens_before_the_end(self):
        self.assertEqual(self.read(now=1999.9, agent_run=meter(9)), {"status": "running", **NOTHING})

    def test_only_what_was_not_sent_yet_goes_out(self):
        found = self.read(agent_run=meter(205, 200, 9), compute_minute=meter(0.3, 0.1, 4), hosted_factory_hour=meter(7, 7, 2))
        row = {"customer_id": "usr_a", "period": "2026-12"}
        self.assertEqual(found, {"status": "waiting", "next_period": None, "unacknowledged": ["agent_run", "compute_minute"], "flushes": [
            {**row, "meter": "agent_run", "sequence": 9, "quantity": 5}, {**row, "meter": "compute_minute", "sequence": 4, "quantity": 0.2}]})

    def test_the_next_period_waits_until_all_has_arrived(self):
        meters = {"agent_run": meter(5), "compute_minute": meter(3)}
        self.assertEqual(self.read(arrived=["agent_run"], **meters)["unacknowledged"], ["compute_minute"])
        self.assertIsNone(self.read(arrived=["agent_run"], **meters)["next_period"])
        found = self.read(arrived=["agent_run", "compute_minute"], credit=700, **meters)
        self.assertEqual(found, {"status": "renewed", "flushes": [], "unacknowledged": [], "next_period": {
            "id": "2027-01", "start": 2000, "end": 3000, "credit_cents": 700, "included": {"hosted_factory_hour": 730, "agent_run": 200, "compute_minute": 4000}}})
        # Without any usage there is nothing to wait for.
        self.assertEqual(self.read()["status"], "renewed")

    def test_a_closed_period_stays_closed(self):
        self.assertEqual(self.read(closed=["2026-11", "2026-12"], agent_run=meter(5)), {"status": "closed", **NOTHING})

    def test_a_team_gets_its_part_once_a_seat_and_nothing_that_was_left(self):
        def included(**changes):
            return self.read(agent_run=meter(1, 1), **changes)["next_period"]["included"]["agent_run"]
        self.assertEqual([included(plan="team", seats=5), included(plan="team"), included(seats=5), included(plan="enterprise", seats=5)], [2000, 800, 200, None])

    def test_bad_input_gives_no_answer(self):
        good = ending(agent_run=meter(5))
        for bad in ("", "[]", "{}", json.dumps(good)[:-1], ending(agent_run=meter(1, 2)), ending(agent_run=meter(-1)), ending(other=meter(1)), ending(arrived=["agent_run"]), ending(plan="none"),
                    ending(seats=0), ending(seats=1.5), ending(credit=-1), ending(credit=0.5), {**good, "next_period": {"id": "x", "start": 2001, "end": 3000}},
                    {**good, "next_period": {"id": "2026-12", "start": 2000, "end": 3000}}, {**good, "period": {"id": "p", "start": 2000, "end": 2000}},
                    {**good, "closed_periods": [1]}, json.dumps(good).replace("2000", "NaN", 1), json.dumps(good).replace('"total": 5', '"total": 5, "total": 6')):
            with self.subTest(bad=str(bad)[:80]):
                done = run(bad)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("The input cannot be read", done.stderr)


if __name__ == "__main__":
    unittest.main()
