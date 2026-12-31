"""The customers and their usage are made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("billing_reconcile.py")


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def record(sequence=1, quantity=3, user="usr_a", meter="agent_run", period="2026-12"):
    return {"user_id": user, "meter": meter, "period": period, "sequence": sequence, "quantity": quantity}


class ReconcileTests(unittest.TestCase):
    def read(self, local, external, **tolerance):
        done = run({"tolerance": tolerance, "local": local, "external": external})
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)

    def test_the_same_on_both_sides_is_no_difference(self):
        rows = [record(1), record(2, 0.5, meter="hosted_factory_hour")]
        self.assertEqual(self.read(rows, rows[::-1]), {"retry": [], "review": [], "unknown": [], "matched": 2})
        self.assertEqual(self.read([], []), {"retry": [], "review": [], "unknown": [], "matched": 0})

    def test_what_is_missing_is_sent_again_under_its_own_key(self):
        found = self.read([record(2), record(1)], [record(1)])
        self.assertEqual(found["retry"], [{**record(2), "key": '["usr_a","agent_run","2026-12",2]'}])
        self.assertEqual((found["matched"], found["review"], found["unknown"]), (1, [], []))
        # Two users, meters or periods never share a key, whatever is in their names.
        rows = [record(1, user='a","b'), record(1, user="a", meter='b","c'), record(1), record(1, user="usr_b"), record(1, meter="x"), record(1, period="2027-01")]
        self.assertEqual(len({row["key"] for row in self.read(rows, [])["retry"]}), len(rows))

    def test_a_duplicate_and_a_wrong_quantity_are_for_a_person(self):
        found = self.read([record(1), record(2), record(3)], [record(1), record(1), record(2, 5), record(3), record(9), record(9)])
        name = {key: value for key, value in record().items() if key != "quantity"}
        self.assertEqual(found, {"retry": [], "unknown": [], "matched": 1, "review": [
            {**name, "sequence": 1, "reason": "duplicate", "local": 3, "external": [3, 3]},
            {**name, "sequence": 2, "reason": "quantity", "local": 3, "external": [5]},
            {**name, "sequence": 9, "reason": "duplicate", "local": None, "external": [3, 3]}]})

    def test_a_small_difference_may_be_allowed_for_a_meter(self):
        local, external = [record(1, 0.3), record(1, 0.3, meter="other")], [record(1, 0.1), record(1, 0.1, meter="other")]
        found = self.read(local, external, agent_run=0.2)
        # 0.3 is not more than 0.2 away from 0.1, although a computer that counts in halves says so.
        self.assertEqual(([row["meter"] for row in found["review"]], found["matched"]), (["other"], 1))
        self.assertEqual(self.read(local[:1], external[:1], agent_run=0.19)["matched"], 0)

    def test_what_only_stripe_has_is_named(self):
        self.assertEqual(self.read([], [record(4, 2)]), {"retry": [], "review": [], "unknown": [record(4, 2)], "matched": 0})

    def test_users_are_never_mixed(self):
        found = self.read([record(user="usr_a")], [record(user="usr_b")])
        self.assertEqual(([row["user_id"] for row in found["retry"]], [row["user_id"] for row in found["unknown"]], found["matched"]), (["usr_a"], ["usr_b"], 0))

    def test_the_order_of_the_input_changes_nothing(self):
        rows = [record(2), record(1), record(1, user="usr_0"), record(1, meter="a")]
        self.assertEqual(self.read(rows, []), self.read(rows[::-1], []))
        self.assertEqual([(row["user_id"], row["meter"], row["sequence"]) for row in self.read(rows, [])["retry"]],
                         [("usr_0", "agent_run", 1), ("usr_a", "a", 1), ("usr_a", "agent_run", 1), ("usr_a", "agent_run", 2)])

    def test_bad_input_gives_no_answer(self):
        good = {"tolerance": {}, "local": [record()], "external": []}
        for bad in ("", "[]", "{}", json.dumps(good)[:-1], {**good, "local": [record(), record()]}, {**good, "local": [record(quantity=-1)]}, {**good, "local": [record(quantity=True)]},
                    {**good, "local": [record(sequence=1.5)]}, {**good, "local": [record(user="")]}, {**good, "external": [{"user_id": "usr_a"}]}, {**good, "tolerance": {"agent_run": "1"}},
                    json.dumps(good).replace('"quantity": 3', '"quantity": NaN'), json.dumps(good).replace('"quantity": 3', '"quantity": 3, "quantity": 4')):
            with self.subTest(bad=bad):
                done = run(bad)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("The input cannot be read", done.stderr)


if __name__ == "__main__":
    unittest.main()
