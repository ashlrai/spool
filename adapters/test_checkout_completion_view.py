"""What a customer sees after a checkout. All of it is made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("checkout_completion_view.py")
NOW = 1_772_100_000


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def came_back(age=60, paid=True, has="pro", who="u1", **checkout):
    """A customer who paid for the plan "pro", unless something else is said."""
    row = {"id": "c1", "user_id": "u1", "plan": "pro", "credit_pack_usd": None, "created": NOW - age, "browser": "success", "provider": "complete", **checkout}
    payment = {"checkout_id": "c1", "user_id": "u1", "kind": "plan" if row["plan"] else "credit", "status": "confirmed"}
    if not row["plan"]:
        payment["amount_usd"] = row["credit_pack_usd"]
    return {"now": NOW, "user_id": who, "checkout": row, "payments": [payment] if paid else [],
            "entitlement": has and {"user_id": "u1", "plan": has, "status": "active"}}


class CheckoutTests(unittest.TestCase):
    def read(self, data):
        done = run(data)
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)

    def status(self, *args, **changes):
        return self.read(came_back(*args, **changes))["status"]

    def test_only_a_confirmed_payment_counts_and_not_what_the_browser_says(self):
        self.assertEqual(self.read(came_back()), {"status": "confirmed", "checkout_id": "c1", "plan": "pro", "credit_pack_usd": None, "check_again": False})
        self.assertEqual(self.status(paid=False), "waiting")
        for has in (None, "team"):
            self.assertEqual(self.status(has=has), "waiting", "the plan is not there yet")
        self.assertEqual(self.status(browser=None), "confirmed", "a tab that was closed changes nothing")
        for change in ({"status": "pending"}, {"user_id": "u2"}, {"checkout_id": "c2"}):
            data = came_back()
            data["payments"][0].update(change)
            self.assertEqual(self.read(data)["status"], "waiting", change)
        for change in ({"status": "past_due"}, {"user_id": "u2"}):
            data = came_back()
            data["entitlement"].update(change)
            self.assertEqual(self.read(data)["status"], "waiting", change)

    def test_credit_needs_no_plan(self):
        for has in (None, "team"):
            self.assertEqual(self.status(plan=None, credit_pack_usd=50, has=has), "confirmed")
        other = came_back(plan=None, credit_pack_usd=50)
        other["payments"][0]["amount_usd"] = 20
        self.assertEqual(self.read(other)["status"], "waiting", "that is another pack")
        other["payments"][0] = {"checkout_id": "c1", "user_id": "u1", "kind": "plan", "status": "confirmed"}
        self.assertEqual(self.read(other)["status"], "waiting")

    def test_a_checkout_ends_without_a_payment(self):
        self.assertEqual(self.status(paid=False, provider="failed"), "failed")
        self.assertEqual(self.status(paid=False, provider="open", browser="canceled"), "canceled")
        self.assertEqual([self.status(paid=False, provider=end) for end in ("canceled", "expired")], ["canceled"] * 2)
        # Somebody went back in the browser right after paying.
        self.assertEqual(self.status(paid=False, browser="canceled"), "waiting")
        self.assertEqual(self.status(browser="canceled"), "confirmed")

    def test_after_a_quarter_of_an_hour_it_asks_for_another_look(self):
        seen = [self.read(came_back(age, paid=False)) for age in (0, 899, 900)]
        self.assertEqual([(row["status"], row["check_again"]) for row in seen], [("waiting", False), ("waiting", False), ("delayed", True)])
        self.assertEqual(self.status(5000), "confirmed")

    def test_the_checkout_of_somebody_else_is_not_there(self):
        self.assertEqual(self.read(came_back(who="u2")), {"status": "not_found"})
        self.assertEqual(self.read({**came_back(), "checkout": None}), {"status": "not_found"})

    def test_bad_input_gives_no_answer(self):
        good = came_back()
        for bad in ("", "[]", "{}", json.dumps(good)[:-1], came_back(-1), came_back(plan=None), came_back(credit_pack_usd=20), came_back(browser="paid"), came_back(provider="paid"),
                    came_back(id=" "), came_back(plan=7), {**good, "now": 1.5}, {**good, "now": True}, {**good, "payments": {}}, {**good, "payments": [{}]},
                    {**good, "entitlement": {"user_id": "u1", "plan": "pro", "status": "paid"}}, json.dumps(good).replace('"provider": "complete"', '"provider": "open", "provider": "complete"')):
            with self.subTest(bad=str(bad)[:80]):
                done = run(bad)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("The input cannot be read", done.stderr)


if __name__ == "__main__":
    unittest.main()
