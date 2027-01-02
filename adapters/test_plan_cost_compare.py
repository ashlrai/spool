"""The relevant plan fields match `site/pricing.json`; the customers are made up.

Keep these here so the isolated adapter check needs no site files.
"""

import copy
import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("plan_cost_compare.py")


def plan(name, price, included, repos, seats=1, each=False, buy=True, fee=True):
    return {"id": name, "monthly_usd": price, "per_seat": each, "min_seats": seats, "checkout": buy, "hosted_factory": name != "local", "contact": name == "enterprise", "billing": {"plan": fee, "usage": True, "outcome": False},
            "included": {"hosted_factory_hours": included[0], "agent_runs": included[1], "compute_minutes": included[2], "linked_repos": repos, "seats": seats}}


PRICING = {
    "overage_usd": {"hosted_factory_hour": 0.08, "agent_run": 0.12, "compute_minute": 0.01},
    "payg_usd": {"hosted_factory_hour": 0.1, "agent_run": 0.15, "compute_minute": 0.012},
    "outcome": {"price_usd": 2, "monthly_cap": 50},
    "plans": [plan("local", 0, (0, 0, 0), 0, buy=False, fee=False), plan("payg", 0, (0, 0, 0), 3, buy=False, fee=False), plan("pro", 29, (730, 200, 4000), 5),
              plan("team", 39, (730, 400, 8000), 20, seats=2, each=True), plan("enterprise", None, (None, None, None), None, seats=1, each=True, buy=False)],
}
RATES = PRICING["overage_usd"]
SINGLE = PRICING["payg_usd"]
PLANS = {plan["id"]: plan for plan in PRICING["plans"]}


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def month(hours=0, runs=0, minutes=0, own=(0, 0, 0), seats=1, repos=1, outcomes=0, pricing=PRICING):
    return {"pricing": pricing, "seats": seats, "linked_repos": repos, "verified_outcomes": outcomes, "usage": {
        name: {"spool": spool, "own": other} for name, spool, other in zip(("hosted_factory_hour", "agent_run", "compute_minute"), (hours, runs, minutes), own)}}


class PlanCostTests(unittest.TestCase):
    def read(self, **changes):
        done = run(month(**changes))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        found = json.loads(done.stdout)
        self.assertIs(found["estimate"], True)
        return found

    def totals(self, **changes):
        return {row["plan"]: row["total_usd"] for row in self.read(**changes)["estimates"]}

    def test_who_uses_little_pays_least_without_a_plan(self):
        found = self.read(hours=20, runs=10, minutes=100)
        self.assertEqual([row["plan"] for row in found["estimates"]], ["payg", "pro", "team"])
        total = round(20 * SINGLE["hosted_factory_hour"] + 10 * SINGLE["agent_run"] + 100 * SINGLE["compute_minute"], 2)
        self.assertEqual(found["estimates"][0], {"plan": "payg", "seats": 1, "plan_usd": 0, "usage_usd": total, "outcome_usd": 0, "total_usd": total})
        self.assertEqual(found["skipped"], [])

    def test_public_catalog_shape_compares_payg_without_subscription_checkout(self):
        pricing = copy.deepcopy(PRICING)
        payg = next(row for row in pricing["plans"] if row["id"] == "payg")
        self.assertIs(payg["checkout"], False)
        found = self.read(hours=20, runs=10, minutes=100, pricing=pricing)
        self.assertEqual([row["plan"] for row in found["estimates"]], ["payg", "pro", "team"])
        self.assertEqual(found["estimates"][0], {"plan": "payg", "seats": 1, "plan_usd": 0,
                         "usage_usd": 4.7, "outcome_usd": 0, "total_usd": 4.7})
        self.assertEqual(self.read(hours=730, runs=200, minutes=4000, pricing=pricing)["estimates"][0]["plan"], "pro")
        self.assertEqual(self.read(repos=4, pricing=pricing)["skipped"],
                         [{"plan": "payg", "reason": "linked_repos"}])

    def test_noncheckout_plans_are_not_mistaken_for_metered_payg(self):
        catalog = PRICING
        for changes in ({"hosted_factory": False}, {"contact": True}, {"monthly_usd": 29},
                        {"billing": {"plan": True, "usage": True, "outcome": False}},
                        {"billing": {"plan": False, "usage": False, "outcome": False}}):
            with self.subTest(changes=changes):
                pricing = copy.deepcopy(catalog)
                next(row for row in pricing["plans"] if row["id"] == "payg").update(changes)
                self.assertEqual(set(self.totals(pricing=pricing)), {"pro", "team"})

    def test_who_runs_all_month_pays_least_with_pro(self):
        found = self.totals(hours=730, runs=200, minutes=4000)
        self.assertEqual(list(found)[0], "pro")
        self.assertEqual(found["pro"], PLANS["pro"]["monthly_usd"])

    def test_only_what_goes_beyond_a_plan_costs_more(self):
        extra = 10 * RATES["hosted_factory_hour"] + 5 * RATES["agent_run"] + 50 * RATES["compute_minute"]
        self.assertAlmostEqual(self.totals(hours=740, runs=205, minutes=4050)["pro"], PLANS["pro"]["monthly_usd"] + extra, 2)

    def test_minutes_of_your_own_computers_cost_nothing_but_their_runs_do(self):
        self.assertEqual(self.totals(own=(0, 0, 10**6)), self.totals())
        self.assertAlmostEqual(self.totals(own=(10, 4, 0))["payg"], 10 * SINGLE["hosted_factory_hour"] + 4 * SINGLE["agent_run"], 2)

    def test_a_team_pays_and_gets_everything_once_a_seat(self):
        price = PLANS["team"]["monthly_usd"]
        self.assertEqual(self.read(seats=1)["estimates"][-1]["seats"], PLANS["team"]["min_seats"])
        found = self.read(seats=5, hours=5 * 730, runs=5 * 400 + 10)
        self.assertEqual([(row["plan"], row["seats"], row["plan_usd"]) for row in found["estimates"]], [("team", 5, 5 * price)])
        self.assertAlmostEqual(found["estimates"][0]["usage_usd"], 10 * RATES["agent_run"], 2)
        self.assertEqual(found["skipped"], [{"plan": "payg", "reason": "seats"}, {"plan": "pro", "reason": "seats"}])

    def test_a_plan_with_too_few_repositories_is_left_out(self):
        found = self.read(repos=4)
        self.assertEqual(found["skipped"], [{"plan": "payg", "reason": "linked_repos"}])
        self.assertEqual(set(self.totals(repos=1000)), set())

    def test_outcomes_cost_only_where_they_are_switched_on_and_up_to_the_cap(self):
        self.assertEqual(self.totals(outcomes=1000), self.totals())
        pricing = copy.deepcopy(PRICING)
        next(plan for plan in pricing["plans"] if plan["id"] == "pro")["billing"]["outcome"] = True
        base = self.totals()
        for outcomes, fee in ((0, 0), (3, 6), (25, 50), (26, 50)):
            with self.subTest(outcomes=outcomes):
                self.assertEqual(self.totals(outcomes=outcomes, pricing=pricing), {**base, "pro": base["pro"] + fee})

    def test_equal_totals_go_by_the_name_of_the_plan(self):
        pricing = copy.deepcopy(PRICING)
        for plan in pricing["plans"]:
            plan["monthly_usd"] = 0
        self.assertEqual(list(self.totals(pricing=pricing)), ["payg", "pro", "team"])

    def test_bad_input_gives_no_answer(self):
        good = month()
        for bad in ("", "[]", "{}", json.dumps(good)[:-1], month(seats=0), month(seats=1.5), month(seats=True), month(hours=-1), month(hours="9"), month(repos=None),
                    month(minutes=1e300), json.dumps(good).replace('"seats": 1,', '"seats": 1, "seats": 2,', 1), json.dumps(month(hours=777)).replace("777", "NaN"),
                    {**good, "usage": {}}, {**good, "pricing": {**PRICING, "plans": [PLANS["pro"], PLANS["pro"]]}}, {**good, "pricing": {**PRICING, "payg_usd": {}}}):
            with self.subTest(bad=str(bad)[:60]):
                done = run(bad)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("The input cannot be read", done.stderr)


if __name__ == "__main__":
    unittest.main()
