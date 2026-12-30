"""The customers and their credit are made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("credit_pack_refund_plan.py")


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def pack(name="p1", user="usr_a", paid=5000, left=5000, back=0):
    return {"pack_id": name, "user_id": user, "purchased_cents": paid, "remaining_cents": left, "refunded_cents": back}


def refund(event="evt_1", cents=2000, name="p1", user="usr_a"):
    return {"event_id": event, "pack_id": name, "user_id": user, "refund_cents": cents}


class RefundTests(unittest.TestCase):
    def read(self, packs, events, processed=()):
        done = run({"packs": packs, "events": events, "processed": list(processed)})
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)

    def test_a_part_that_is_paid_back_leaves_only_its_own_pack(self):
        packs = [pack("p2", left=100), pack("p1"), pack("p3", user="usr_b", left=7)]
        self.assertEqual(self.read(packs, [refund()]), {
            "packs": [packs[0], pack("p1", left=3000, back=2000), packs[2]], "processed": ["evt_1"], "refused": [], "shortfalls": [],
            "remaining_cents": {"usr_a": 3100, "usr_b": 7}})

    def test_a_refund_that_comes_again_changes_nothing(self):
        once = self.read([pack()], [refund()])
        self.assertEqual(self.read([pack()], [refund(), refund()]), once)
        again = self.read(once["packs"], [refund()], once["processed"])
        self.assertEqual((again["packs"], again["processed"], again["shortfalls"]), (once["packs"], [], []))

    def test_nobody_gets_back_what_somebody_else_paid(self):
        found = self.read([pack()], [refund("evt_1", user="usr_b"), refund("evt_2", name="p9")])
        self.assertEqual(found["packs"], [pack()])
        self.assertEqual([(row["event_id"], row["reason"]) for row in found["refused"]], [("evt_1", "other_user"), ("evt_2", "unknown_pack")])
        # Neither is looked at again.
        self.assertEqual((found["processed"], found["remaining_cents"]), (["evt_1", "evt_2"], {"usr_a": 5000}))

    def test_credit_that_is_spent_is_reported_and_never_goes_below_zero(self):
        found = self.read([pack(left=1200), pack("p2", left=900)], [refund()])
        self.assertEqual(found["packs"], [pack(left=0, back=2000), pack("p2", left=900)])
        self.assertEqual(found["shortfalls"], [{"event_id": "evt_1", "pack_id": "p1", "user_id": "usr_a", "cents": 800}])
        self.assertEqual(found["remaining_cents"], {"usr_a": 900})

    def test_all_refunds_together_are_never_more_than_was_paid(self):
        found = self.read([pack(back=1000, left=4000)], [refund("evt_1", 3000), refund("evt_2", 1001), refund("evt_3", 1000)])
        self.assertEqual(found["packs"], [pack(back=5000, left=0)])
        self.assertEqual([(row["event_id"], row["reason"]) for row in found["refused"]], [("evt_2", "more_than_paid")])
        self.assertEqual(found["shortfalls"], [])

    def test_a_pack_that_was_spent_before_its_refund_can_be_read_again(self):
        spent = self.read([pack(left=0)], [refund("evt_1", 4000)])["packs"]
        self.assertEqual(self.read(spent, [refund("evt_2", 1000)])["packs"], [pack(left=0, back=5000)])

    def test_bad_input_gives_no_answer(self):
        good = {"packs": [pack()], "events": [refund()], "processed": []}
        for bad in ("", "[]", "{}", json.dumps(good)[:-1], {**good, "packs": [pack(), pack()]}, {**good, "packs": [pack(left=-1)]}, {**good, "packs": [pack(left=4001, back=1000)]},
                    {**good, "events": [refund(cents=0)]}, {**good, "events": [refund(cents=1.5)]}, {**good, "events": [refund(cents=True)]}, {**good, "events": [refund(event="")]},
                    {**good, "processed": [1]}, json.dumps(good).replace("2000", "NaN"), json.dumps(good).replace('"refund_cents"', '"refund_cents": 1, "refund_cents"')):
            with self.subTest(bad=bad):
                done = run(bad)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("The input cannot be read", done.stderr)


if __name__ == "__main__":
    unittest.main()
