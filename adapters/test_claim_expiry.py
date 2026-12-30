"""Issues, pull requests and branches here are made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("claim_expiry.py")
NOW = 100_000


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def comment(ago, body="Taking this. Ada", by="ada"):
    return {"body": body, "at": NOW - ago, "by": by}


def issue(number, *comments, state="open"):
    return {"number": number, "state": state, "labels": ["agent ready"], "comments": list(comments)}


class ClaimExpiryTests(unittest.TestCase):
    def stale(self, *issues, pulls=(), branches=(), **more):
        done = run({"now": NOW, "issues": issues, "pull_requests": list(pulls), "branches": list(branches), **more})
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)["stale"]

    def numbers(self, *issues, **more):
        return [row["number"] for row in self.stale(*issues, **more)]

    def test_an_old_claim_that_led_to_nothing_is_listed_oldest_first(self):
        self.assertEqual(self.stale(issue(7, comment(4000)), issue(8, comment(9000, by="bo")), issue(9)), [
            {"number": 8, "claimed_at": NOW - 9000, "claimed_by": "bo"},
            {"number": 7, "claimed_at": NOW - 4000, "claimed_by": "ada"}])

    def test_a_branch_with_its_number_pushed_since_keeps_the_claim(self):
        old = issue(7, comment(4000))
        for name, ago, kept in (("ada/7-start", 3999, True), ("7", 4000, True), ("fix-7", 0, True),
                                ("ada/7-start", 4001, False), ("ada/17-start", 0, False), ("ada/70", 0, False), ("main", 0, False)):
            with self.subTest(name=name, ago=ago):
                found = self.numbers(old, branches=[{"name": name, "pushed_at": NOW - ago}])
                self.assertEqual(found, [] if kept else [7])

    def test_an_open_or_merged_pull_request_keeps_the_claim_and_a_closed_one_does_not(self):
        for state, found in (("open", []), ("merged", []), ("closed", [7])):
            with self.subTest(state):
                self.assertEqual(self.numbers(issue(7, comment(4000)), pulls=[{"state": state, "issues": [3, 7]}]), found)
        self.assertEqual(self.numbers(issue(7, comment(4000)), pulls=[{"state": "open", "issues": [3]}]), [7])

    def test_a_claim_is_young_for_an_hour_or_as_long_as_you_say(self):
        self.assertEqual(self.numbers(issue(7, comment(3600)), issue(8, comment(3601))), [8])
        self.assertEqual(self.numbers(issue(7, comment(3600)), issue(8, comment(3601)), max_age=60), [8, 7])
        self.assertEqual(self.numbers(issue(1, comment(1)), issue(2, comment(NOW)), max_age=0), [2, 1])

    def test_the_latest_claim_counts_and_other_comments_are_none(self):
        again = issue(7, comment(0), comment(9000))
        self.assertEqual(self.numbers(again), [])
        talk = issue(8, comment(9000, "I am not taking this."), comment(8000, "> Taking this."))
        self.assertEqual(self.numbers(talk), [])
        found = self.stale(issue(9, comment(9000, by="zoe"), comment(5000, by="bo"), comment(20, "How far are you?", "cy")))
        self.assertEqual(found, [{"number": 9, "claimed_at": NOW - 5000, "claimed_by": "bo"}])

    def test_a_closed_issue_is_never_stale(self):
        self.assertEqual(self.numbers(issue(7, comment(9000), state="closed")), [])

    def test_what_it_cannot_read_ends_with_2_and_no_output(self):
        good = {"now": NOW, "issues": [issue(7, comment(4000))], "pull_requests": [], "branches": []}
        bad = ["", "[]", "{", json.dumps(good)[:-1] + ', "now": 100000}', json.dumps(good).replace(str(NOW), "NaN", 1), {**good, "now": True},
               {**good, "now": "soon"}, json.dumps(good).replace(str(NOW), "1e999", 1), {**good, "max_age": -1}, {**good, "max_age": True}, {**good, "issues": {}}, {**good, "issues": [7]},
               {**good, "issues": [issue(7), issue(7)]}, {**good, "issues": [issue(0)]}, {**good, "issues": [issue(7, state="done")]},
               {**good, "issues": [issue(7, comment(-1))]}, {**good, "issues": [issue(7, {"body": "Taking this", "at": 1})]},
               {**good, "pull_requests": [{"state": "draft", "issues": []}]}, {**good, "pull_requests": [{"state": "open", "issues": ["7"]}]},
               {**good, "branches": [{"name": "x"}]}, {key: value for key, value in good.items() if key != "branches"}]
        for data in bad:
            with self.subTest(data):
                done = run(data)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertTrue(done.stderr.startswith("The input cannot be read: "), done.stderr)
                self.assertEqual(done.stderr.count("\n"), 1)


if __name__ == "__main__":
    unittest.main()
