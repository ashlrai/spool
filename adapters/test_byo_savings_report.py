"""The plans have the shape of `site/pricing.json`. The customers and their computers are made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("byo_savings_report.py")
PRICING = {"overage_usd": {"compute_minute": 0.01}, "payg_usd": {"compute_minute": 0.012}, "plans": [
    {"id": "local", "billing": {"plan": False, "usage": False}}, {"id": "payg", "billing": {"plan": False, "usage": True}},
    {"id": "pro", "billing": {"plan": True, "usage": True}}]}


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def record(name, start, end, kind="computer", resource="mac", user="usr_a", billable=False):
    return {"id": name, "user_id": user, "resource_id": resource, "kind": kind, "start": start, "end": end, "billable": billable}


def month(*records, plan="pro"):
    return {"customer_id": "usr_a", "plan_id": plan, "period": {"start": 1000, "end": 10000}, "records": list(records), "pricing": PRICING}


class SavingsTests(unittest.TestCase):
    def read(self, *records, **changes):
        done = run(month(*records, **changes))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)

    def minutes(self, *records):
        return [(row["resource_id"], row["minutes"]) for row in self.read(*records)["own"]]

    def test_whatever_is_your_own_costs_nothing(self):
        found = self.read(record("r1", 1000, 1600), record("r2", 1000, 1060, "local_model", "gemma"), record("r3", 1000, 1120, "subscription", "claude", billable=True))
        self.assertEqual((found["own_charge_usd"], found["illustration"], found["own_minutes"], found["avoided_usd"]), (0, True, 13, 0.13))
        self.assertEqual(found["own"], [
            {"resource_id": "claude", "kind": "subscription", "minutes": 2, "avoided_usd": 0.02}, {"resource_id": "gemma", "kind": "local_model", "minutes": 1, "avoided_usd": 0.01},
            {"resource_id": "mac", "kind": "computer", "minutes": 10, "avoided_usd": 0.1}])

    def test_only_what_lies_in_the_period_counts(self):
        self.assertEqual(self.minutes(record("r1", 0, 1060), record("r2", 9940, 99999, resource="air")), [("air", 1), ("mac", 1)])
        self.assertEqual(self.minutes(record("r1", 0, 1000), record("r2", 10000, 20000)), [])
        self.assertEqual(self.minutes(record("r1", 0, 99999)), [("mac", 150)])

    def test_each_plan_has_its_own_price(self):
        hour = record("r1", 1000, 4600)
        found = {plan: self.read(hour, plan=plan) for plan in ("payg", "pro", "local")}
        self.assertEqual({plan: (row["rate_usd"], row["avoided_usd"]) for plan, row in found.items()}, {"payg": (0.012, 0.72), "pro": (0.01, 0.6), "local": (0.01, 0.6)})

    def test_a_record_counts_once_and_a_computer_is_rounded_once(self):
        row = record("r1", 1000, 1010)
        self.assertEqual(self.minutes(row, row), [("mac", 1)])
        self.assertEqual(self.minutes(*(record(f"r{at}", 1000, 1010) for at in range(6))), [("mac", 1)])
        self.assertEqual(self.minutes(*(record(f"r{at}", 1000, 1010) for at in range(7))), [("mac", 2)])

    def test_computers_of_spool_stand_apart(self):
        found = self.read(record("r1", 1000, 1090, "spool", "vm", billable=True), record("r2", 1000, 1300, "spool", "vm"))
        self.assertEqual((found["own"], found["avoided_usd"], found["spool"]), ([], 0, {"minutes": 7, "billable_minutes": 2}))

    def test_another_customer_is_left_out_and_not_named(self):
        done = run(month(record("r1", 1000, 1060), record("r1", 1000, 9000, user="usr_secret", resource="secret")))
        self.assertNotIn("secret", done.stdout)
        self.assertEqual((json.loads(done.stdout)["own_minutes"], json.loads(done.stdout)["left_out"]), (1, 1))

    def test_bad_input_gives_no_answer(self):
        good = month(record("r1", 1000, 1060))
        for bad in ("", "[]", "{}", json.dumps(good)[:-1], month(record("r1", 1000, 1060), record("r1", 1000, 1061)), month(record("r1", 1060, 1000)), month(record("r1", -1, 1000)),
                    month(record("r1", 1000, "x")), month(record("r1", 1000, 1060, "phone")), month(record("r1", 1000, 1060, billable=1)), month(record("", 1000, 1060)), month(plan="none"),
                    {**good, "period": {"start": 2, "end": 1}}, json.dumps(good).replace("1060", "NaN"), json.dumps(good).replace('"billable": false', '"billable": false, "billable": true')):
            with self.subTest(bad=str(bad)[:80]):
                done = run(bad)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("The input cannot be read", done.stderr)


if __name__ == "__main__":
    unittest.main()
