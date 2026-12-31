"""The team and its invoice are made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("team_invoice_breakdown.py")


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def whom(member, factory="f1", repository="team/shop"):
    return {"member_id": member, "factory_id": factory, "repository": repository}


def used(member, weight, meter="agent_run", **other):
    return {**whom(member, **other), "weights": {meter: weight}}


def line(name, kind, cents, **other):
    return {"id": name, "kind": kind, "cents": cents, **other}


def invoice(*lines, usage=()):
    return {"team_id": "org", "period": "2026-12", "lines": list(lines), "usage": list(usage)}


class BreakdownTests(unittest.TestCase):
    def read(self, *lines, usage=()):
        done = run(invoice(*lines, usage=usage))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        found = json.loads(done.stdout)
        # Whatever is split, all of it together is the invoice.
        self.assertEqual(found["total_cents"], sum(line["cents"] for line in lines))
        parts = [found["shared"], found["unallocated"], *found["rows"]]
        self.assertEqual(sum(part["total_cents"] for part in parts), found["total_cents"])
        for part in parts:
            self.assertEqual(sum(cents for name, cents in part.items() if name.endswith("_cents")), 2 * part["total_cents"])
        return found

    def column(self, found, name):
        return {row["member_id"]: row[name] for row in found["rows"]}

    def runs(self, cents, *usage):
        return self.column(self.read(line("l", "usage", cents, meter="agent_run"), usage=usage), "usage_cents")

    def test_one_cent_and_an_uneven_amount_lose_nothing(self):
        three = used("a", 1), used("b", 1), used("c", 1)
        self.assertEqual(self.runs(1, *three), {"a": 1, "b": 0, "c": 0})
        self.assertEqual(self.runs(100, *three), {"a": 34, "b": 33, "c": 33})
        # The cent goes to the largest remainder, not to the first.
        self.assertEqual(self.runs(100, used("a", 1), used("b", 2)), {"a": 33, "b": 67})
        self.assertEqual(self.runs(3, used("a", 0.1), used("b", 0.2)), {"a": 1, "b": 2})

    def test_each_meter_goes_by_its_own_weights(self):
        usage = [{**whom("a"), "weights": {"agent_run": 3, "compute_minute": 0}}, {**whom("b"), "weights": {"agent_run": 1, "compute_minute": 9}}, used("a", 4)]
        found = self.read(line("l", "usage", 80, meter="agent_run"), line("m", "usage", 50, meter="compute_minute"), usage=usage)
        self.assertEqual(self.column(found, "usage_cents"), {"a": 70, "b": 60})

    def test_the_fee_stays_with_the_team(self):
        found = self.read(line("l", "plan", 7800), usage=[used("a", 1)])
        self.assertEqual(found["shared"], {"plan_cents": 7800, "credit_cents": 0, "total_cents": 7800})
        self.assertEqual(self.column(found, "total_cents"), {"a": 0})

    def test_an_outcome_goes_to_whom_it_names(self):
        found = self.read(line("l", "outcome", 200, **whom("a", repository="team/site")), line("m", "outcome", 300, **whom("a")), usage=[used("a", 1)])
        self.assertEqual([(row["repository"], row["outcome_cents"]) for row in found["rows"]], [("team/shop", 300), ("team/site", 200)])

    def test_a_credit_is_spread_over_all_and_keeps_its_sign(self):
        lines, usage = (line("l", "plan", 7500), line("m", "usage", 2500, meter="agent_run")), [used("a", 1), used("b", 1)]
        found = self.read(*lines, line("n", "credit", -1000), usage=usage)
        self.assertEqual((found["total_cents"], found["shared"]["credit_cents"], self.column(found, "credit_cents")), (9000, -750, {"a": -125, "b": -125}))
        # One that is taken back adds to what each owes.
        self.assertEqual(self.read(*lines, line("n", "credit", 1000), usage=usage)["shared"]["credit_cents"], 750)
        # The order of the lines and of the usage changes nothing.
        self.assertEqual(self.read(line("n", "credit", -1000), *lines, usage=usage[::-1]), found)

    def test_what_nobody_has_a_weight_for_stays_apart(self):
        found = self.read(line("l", "usage", 70, meter="compute_minute"), line("m", "credit", -20), usage=[used("a", 5), used("b", 0, "compute_minute")])
        self.assertEqual(found["unallocated"], {"usage_cents": 70, "credit_cents": -20, "total_cents": 50})
        self.assertEqual(self.read(), {"team_id": "org", "period": "2026-12", "total_cents": 0, "rows": [],
                                       "shared": {"plan_cents": 0, "credit_cents": 0, "total_cents": 0},
                                       "unallocated": {"usage_cents": 0, "credit_cents": 0, "total_cents": 0}})

    def test_bad_input_gives_no_answer(self):
        good = invoice(line("l", "usage", 5, meter="agent_run"), usage=[used("a", 1)])
        for bad in ("", "[]", "{}", json.dumps(good)[:-1], invoice(line("l", "plan", 5), line("l", "plan", 5)), invoice(line("l", "tax", 5)), invoice(line("l", "plan", -5)),
                    invoice(line("l", "plan", 5.5)), invoice(line("l", "plan", True)), invoice(line("l", "usage", 5)), invoice(line("l", "outcome", 5, member_id="a")),
                    invoice(usage=[used("a", -1)]), invoice(usage=[used("a", "1")]), invoice(usage=[used("", 1)]), json.dumps(good).replace('"cents": 5', '"cents": 5, "cents": 6'),
                    json.dumps(good).replace('"agent_run": 1', '"agent_run": Infinity')):
            with self.subTest(bad=str(bad)[:80]):
                done = run(bad)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("The input cannot be read", done.stderr)


if __name__ == "__main__":
    unittest.main()
