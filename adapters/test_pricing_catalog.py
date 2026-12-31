"""Turn a made-up pricing config into the plan table."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("pricing_catalog.py")


def plan(plan_id, name, **fields):
    row = {
        "id": plan_id,
        "name": name,
        "monthly_usd": 0,
        "annual_usd": 0,
        "per_seat": False,
        "min_seats": 1,
        "hosted_factory": False,
        "contact": False,
        "stripe_price_monthly_env": "",
        "stripe_price_annual_env": "",
        "included": {
            "hosted_factory_hours": 0,
            "agent_runs": 0,
            "compute_minutes": 0,
            "linked_repos": 0,
        },
        "failover": False,
        "support": "community",
        "billing": {"plan": False, "usage": False, "outcome": False},
    }
    row.update(fields)
    return row


def config(**fields):
    data = {
        "byo_compute_billed": False,
        "billing": {"outcome": False},
        "plans": [
            plan("local", "Local"),
            plan(
                "payg",
                "Pay as you go",
                hosted_factory=True,
                failover=True,
                support="email",
                billing={"plan": False, "usage": True, "outcome": False},
                included={
                    "hosted_factory_hours": 0,
                    "agent_runs": 0,
                    "compute_minutes": 0,
                    "linked_repos": 3,
                },
            ),
            plan(
                "pro",
                "Pro",
                monthly_usd=29,
                annual_usd=290,
                hosted_factory=True,
                failover=True,
                support="email",
                stripe_price_monthly_env="STRIPE_PRICE_PRO_MONTHLY",
                stripe_price_annual_env="STRIPE_PRICE_PRO_ANNUAL",
                billing={"plan": True, "usage": True, "outcome": False},
                included={
                    "hosted_factory_hours": 730,
                    "agent_runs": 200,
                    "compute_minutes": 4000,
                    "linked_repos": 5,
                },
            ),
            plan(
                "team",
                "Team",
                monthly_usd=39,
                annual_usd=390,
                per_seat=True,
                min_seats=2,
                hosted_factory=True,
                failover=True,
                support="email",
                stripe_price_monthly_env="STRIPE_PRICE_TEAM_MONTHLY",
                stripe_price_annual_env="STRIPE_PRICE_TEAM_ANNUAL",
                billing={"plan": True, "usage": True, "outcome": False},
                included={
                    "hosted_factory_hours": 730,
                    "agent_runs": 400,
                    "compute_minutes": 8000,
                    "linked_repos": 20,
                },
            ),
            plan(
                "enterprise",
                "Enterprise",
                monthly_usd=None,
                annual_usd=None,
                per_seat=True,
                hosted_factory=True,
                contact=True,
                failover=True,
                support="named",
                billing={"plan": True, "usage": True, "outcome": False},
                included={
                    "hosted_factory_hours": None,
                    "agent_runs": None,
                    "compute_minutes": None,
                    "linked_repos": None,
                },
            ),
        ],
    }
    data.update(fields)
    return data


def run(data):
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "pricing.json"
        path.write_text(json.dumps(data), encoding="utf-8")
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND), "--config", str(path)],
            cwd=folder,
            capture_output=True,
            encoding="utf-8",
        )


class PricingCatalogTests(unittest.TestCase):
    def rows(self, data=None):
        result = run(config() if data is None else data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        self.assertNotIn("price_", result.stdout)
        return json.loads(result.stdout)

    def test_five_plans_give_the_table_the_page_will_show(self):
        rows = self.rows()
        self.assertEqual([row["id"] for row in rows], ["local", "payg", "pro", "team", "enterprise"])
        by_id = {row["id"]: row for row in rows}
        self.assertEqual(by_id["local"]["monthly"], "$0")
        self.assertFalse(by_id["local"]["hosted_factory"])
        self.assertEqual(by_id["payg"]["monthly"], "$0 plus meters")
        self.assertEqual(by_id["pro"]["monthly"], "$29 a month")
        self.assertEqual(by_id["pro"]["annual"], "$290 a year")
        self.assertEqual(by_id["team"]["monthly"], "$39 a seat a month")
        self.assertEqual(by_id["enterprise"]["monthly"], "contact")
        self.assertEqual(by_id["enterprise"]["annual"], "contact")
        self.assertIsNone(by_id["enterprise"].get("monthly_usd"))
        for row in rows:
            self.assertFalse(row["byo_compute_billed"])
            self.assertFalse(row["outcome_billing"])
            self.assertNotIn("price_", json.dumps(row))
        self.assertEqual(by_id["pro"]["stripe_monthly_env"], "STRIPE_PRICE_PRO_MONTHLY")
        self.assertEqual(by_id["pro"]["hosted_factory_hours"], 730)
        self.assertEqual(by_id["team"]["min_seats"], 2)
        self.assertTrue(by_id["team"]["per_seat"])

    def test_a_changed_price_changes_the_row(self):
        data = config()
        data["plans"][2]["monthly_usd"] = 31
        rows = self.rows(data)
        self.assertEqual(rows[2]["monthly"], "$31 a month")

    def test_bad_configs_fail_with_nothing_on_stdout(self):
        missing = config()
        del missing["plans"]
        duplicate = config()
        duplicate["plans"].append(plan("pro", "Pro again", monthly_usd=29, annual_usd=290))
        negative = config()
        negative["plans"][2]["monthly_usd"] = -1
        for data in (missing, duplicate, negative):
            result = run(data)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertEqual(result.stdout, "")
            self.assertTrue(result.stderr.strip())
            self.assertNotIn("price_", result.stderr)


if __name__ == "__main__":
    unittest.main()
