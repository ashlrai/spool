"""The issues here are made up. A row says how many minutes after its opening something happened."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("repair_main_clock.py")
NOW = 100_000


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def issue(number, ago, taken=None, closed=None, by=None):
    opened = NOW - ago * 60
    after = [None if at is None else opened + at * 60 for at in (taken, closed)]
    return {"number": number, "opened": opened, "taken": after[0], "closed": after[1], "closed_by": by}


class RepairMainClockTests(unittest.TestCase):
    def read(self, *issues):
        done = run({"now": NOW, "issues": issues})
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)

    def late(self, *issues):
        return [(row["taken_late"], row["fixed_late"]) for row in self.read(*issues)["issues"]]

    def test_a_quick_repair_is_not_late(self):
        self.assertEqual(self.read(issue(7, 600, taken=5, closed=20.2433, by="github-actions[bot]")), {
            "issues": [{"number": 7, "minutes_to_take": 5.0, "minutes_to_close": 20.24, "taken_late": False, "fixed_late": False,
                        "closed_by": "github-actions[bot]"}],
            "summary": {"count": 1, "median_minutes_to_close": 20.24, "taken_late": 0, "fixed_late": 0}})

    def test_late_begins_after_ten_and_thirty_minutes(self):
        self.assertEqual(self.late(issue(1, 600, 10, 30), issue(2, 600, 11, 20), issue(3, 600, 10.05, 30.05)),
                         [(False, False), (True, False), (True, True)])

    def test_an_open_one_is_measured_up_to_now(self):
        found = self.read(issue(1, 5), issue(2, 11), issue(3, 31, taken=2), issue(4, 31))
        self.assertEqual([(row["taken_late"], row["fixed_late"]) for row in found["issues"]],
                         [(False, False), (True, False), (False, True), (True, True)])
        self.assertEqual([(row["minutes_to_take"], row["minutes_to_close"]) for row in found["issues"]],
                         [(None, None), (None, None), (2.0, None), (None, None)])
        self.assertEqual(found["summary"], {"count": 4, "median_minutes_to_close": None, "taken_late": 2, "fixed_late": 2})

    def test_every_time_from_the_first_second_to_now_counts(self):
        done = run({"now": 60, "issues": [{"number": 1, "opened": 0, "taken": 60, "closed": 60, "closed_by": None}]})
        self.assertEqual(json.loads(done.stdout)["issues"][0]["minutes_to_close"], 1.0)

    def test_one_that_closes_before_anybody_takes_it_waited_only_until_then(self):
        self.assertEqual(self.late(issue(1, 600, closed=8), issue(2, 600, closed=12), issue(3, 600, taken=40, closed=8)),
                         [(False, False), (True, False), (False, False)])

    def test_the_summary_counts_what_was_late_and_takes_the_middle_of_the_closed_ones(self):
        summary = self.read(issue(1, 600, 1, 10), issue(2, 600, 12, 20), issue(3, 600, 1, 90), issue(4, 600, 1, 40), issue(5, 1))["summary"]
        self.assertEqual(summary, {"count": 5, "median_minutes_to_close": 30.0, "taken_late": 1, "fixed_late": 2})
        self.assertEqual(self.read()["summary"], {"count": 0, "median_minutes_to_close": None, "taken_late": 0, "fixed_late": 0})

    def test_what_it_cannot_read_ends_with_2_and_no_output(self):
        good = {"now": NOW, "issues": [issue(7, 60, 5, 20, "ada")]}
        one = good["issues"][0]
        bad = ["", "[]", "{", json.dumps(good)[:-1] + ', "now": 100000}', json.dumps(good).replace(str(NOW), "NaN", 1), json.dumps(good).replace(str(NOW), "1e999", 1),
               {"now": NOW}, {**good, "more": 1}, {**good, "now": True}, {"now": -1, "issues": []}, {**good, "issues": {}}, {**good, "issues": [7]},
               {**good, "issues": [one, one]}, *({**good, "issues": [{**one, **change}]} for change in (
                   {"number": 0}, {"number": "7"}, {"opened": None}, {"opened": NOW + 1}, {"taken": one["opened"] - 1}, {"taken": NOW + 1},
                   {"closed": one["opened"] - 1}, {"closed": "today"}, {"closed": None}, {"closed_by": ""}, {"closed_by": 7}))]
        for data in bad:
            with self.subTest(data):
                done = run(data)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertTrue(done.stderr.startswith("The input cannot be read: "), done.stderr)
                self.assertEqual(done.stderr.count("\n"), 1)


if __name__ == "__main__":
    unittest.main()
