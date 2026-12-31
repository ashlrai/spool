"""The plans have the shape of `site/pricing.json`. The subscriptions are made up."""

from datetime import datetime, timezone
import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("annual_usage_windows.py")
PRICING = {"plans": [
    {"id": "pro", "per_seat": False, "min_seats": 1, "included": {"hosted_factory_hours": 730, "agent_runs": 200, "compute_minutes": 4000}},
    {"id": "team", "per_seat": True, "min_seats": 2, "included": {"hosted_factory_hours": 730, "agent_runs": 400, "compute_minutes": 8000}},
    {"id": "enterprise", "per_seat": True, "min_seats": 1, "included": {"hosted_factory_hours": None, "agent_runs": None, "compute_minutes": None}}]}


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def at(text):
    return int(datetime.fromisoformat(text).replace(tzinfo=timezone.utc).timestamp())


def paid(now, *usage, start="2026-01-31T12:00:00", end="2027-01-31T12:00:00", plan="pro", seats=1, interval="year"):
    return {"now": at(now), "pricing": PRICING, "subscription": {"plan_id": plan, "interval": interval, "seats": seats, "start": at(start), "end": at(end)},
            "usage": [{"meter": meter, "at": at(time), "quantity": quantity} for meter, time, quantity in usage]}


class WindowTests(unittest.TestCase):
    def read(self, *args, **changes):
        done = run(paid(*args, **changes))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)

    def window(self, *args, **changes):
        found = self.read(*args, **changes)["window"]
        return [datetime.fromtimestamp(found[name], timezone.utc).strftime("%Y-%m-%d %H") for name in ("start", "end")]

    def test_a_year_gives_a_new_month_each_month(self):
        used = ("agent_run", "2026-02-10", 150), ("agent_run", "2026-03-10", 30)
        runs = [self.read(now, *used, start="2026-02-01", end="2027-02-01")["meters"]["agent_run"] for now in ("2026-02-20", "2026-03-20", "2026-04-20")]
        self.assertEqual(runs, [{"included": 200, "used": 150, "remaining": 50, "overage": 0}, {"included": 200, "used": 30, "remaining": 170, "overage": 0},
                                {"included": 200, "used": 0, "remaining": 200, "overage": 0}])
        # Paid by the month it is the same.
        self.assertEqual(self.read("2026-02-20", *used, start="2026-02-01", end="2026-03-01", interval="month")["meters"]["agent_run"], runs[0])

    def test_a_month_without_that_day_ends_on_its_last_one(self):
        self.assertEqual(self.window("2026-02-28T11:59:59"), ["2026-01-31 12", "2026-02-28 12"])
        self.assertEqual(self.window("2026-02-28T12:00:00"), ["2026-02-28 12", "2026-03-31 12"])
        self.assertEqual(self.window("2026-03-31T12:00:00"), ["2026-03-31 12", "2026-04-30 12"])
        self.assertEqual(self.window("2026-12-31T13:00:00"), ["2026-12-31 12", "2027-01-31 12"])
        # A leap year has one day more, and a subscription that starts on it goes on in years without.
        self.assertEqual(self.window("2028-02-29T12:00:00", start="2028-01-31T12:00:00", end="2029-01-31"), ["2028-02-29 12", "2028-03-31 12"])
        self.assertEqual(self.window("2029-02-28", start="2028-02-29", end="2030-02-28"), ["2029-02-28 00", "2029-03-29 00"])

    def test_the_last_month_ends_with_the_subscription(self):
        self.assertEqual(self.window("2026-03-05", start="2026-02-01", end="2026-03-10"), ["2026-03-01 00", "2026-03-10 00"])

    def test_a_team_gets_it_once_a_seat(self):
        runs = [self.read("2026-02-10", plan=plan, seats=seats)["meters"]["agent_run"]["included"] for plan, seats in (("team", 5), ("team", 1), ("pro", 5), ("enterprise", 5))]
        self.assertEqual(runs, [2000, 800, 200, None])

    def test_usage_counts_from_the_first_second_to_the_last(self):
        found = self.read("2026-03-05", ("agent_run", "2026-02-28T11:59:59", 1000), ("agent_run", "2026-02-28T12:00:00", 201), ("compute_minute", "2026-03-31T11:59:59", 0.5),
                          ("agent_run", "2026-03-31T12:00:00", 1000))
        self.assertEqual(found["meters"]["agent_run"], {"included": 200, "used": 201, "remaining": 0, "overage": 1})
        self.assertEqual(found["meters"]["compute_minute"], {"included": 4000, "used": 0.5, "remaining": 3999.5, "overage": 0})

    def test_outside_of_the_subscription_nothing_is_included(self):
        none = {"status": "inactive", "window": None, "meters": {}}
        self.assertEqual([self.read("2026-01-31T11:59:59"), self.read("2027-01-31T12:00:00")], [none, none])
        self.assertEqual(self.read("2026-01-31T12:00:00")["status"], "active")

    def test_bad_input_gives_no_answer(self):
        good = paid("2026-02-10", ("agent_run", "2026-02-10", 7))
        for bad in ("", "[]", "{}", json.dumps(good)[:-1], paid("2026-02-10", ("other", "2026-02-10", 1)), paid("2026-02-10", ("agent_run", "2026-02-10", -1)), paid("2026-02-10", plan="none"),
                    paid("2026-02-10", seats=0), paid("2026-02-10", interval="week"), paid("2026-02-10", end="2026-01-31T12:00:00"), {**good, "now": -1}, {**good, "now": 1.5}, {**good, "now": 10**12},
                    {**good, "usage": [7]}, json.dumps(good).replace('"quantity": 7', '"quantity": NaN'), json.dumps(good).replace('"seats": 1', '"seats": 1, "seats": 2')):
            with self.subTest(bad=str(bad)[:80]):
                done = run(bad)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("The input cannot be read", done.stderr)


if __name__ == "__main__":
    unittest.main()
