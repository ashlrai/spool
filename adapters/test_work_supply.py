"""Issues and pull requests here are made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("work_supply.py")
NOW = 1_000_000
DAY = 86400


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def comment(body, ago=60):
    return {"body": body, "at": NOW - ago}


def issue(number, *comments, body=None, state="open", labels=("agent ready", "for the factory")):
    return {"number": number, "state": state, "labels": list(labels), "body": body, "comments": list(comments)}


class WorkSupplyTests(unittest.TestCase):
    def read(self, *issues, pulls=()):
        done = run({"now": NOW, "issues": issues, "pull_requests": list(pulls)})
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)

    def group(self, first, *others, pulls=()):
        """Where the first of these issues counts. The others have no label."""
        found = self.read(first, *others, pulls=pulls)
        return [name for name in ("blocked", "claimed", "free", "has_pr") if found[name]]

    def test_every_open_issue_for_agents_counts_once(self):
        found = self.read(
            issue(9), issue(3, body="Do it."),
            issue(4, comment("Taking this. Ada")),
            issue(5, comment("Taking this. Ada"), body="Blocked on #9."),
            issue(6, comment("Taking this. Ada"), body="Blocked on #9."), issue(8, state="closed"), issue(10, labels=["bug"]),
            pulls=[{"state": "open", "issues": [6]}])
        self.assertEqual(found, {"free": 2, "free_issues": [3, 9], "claimed": 1, "blocked": 1, "has_pr": 1})
        self.assertEqual(self.read(), {"free": 0, "free_issues": [], "claimed": 0, "blocked": 0, "has_pr": 0})

    def test_a_claim_lasts_a_day(self):
        for body, ago, where in (("Taking this.", 0, "claimed"), ("Taking this.", DAY, "claimed"), ("Taking this.", NOW, "free"), ("Taking this.", DAY + 1, "free"), ("Is anybody taking this?", 60, "free")):
            with self.subTest(body=body, ago=ago):
                self.assertEqual(self.group(issue(7, comment(body, ago))), [where])

    def test_an_issue_waits_for_an_open_one_that_its_text_or_a_comment_names(self):
        other, done = issue(12, labels=[]), issue(13, labels=[], state="closed")
        for text in ("Blocked on #12", "This is blocked by #12.", "Blocked by #13 and #12", "Blocked on #13, #14, or #12:",
                     "blocked on: issue 12", "Blocked on https://github.com/example/repo/issues/12 for now"):
            with self.subTest(text):
                self.assertEqual(self.group(issue(7, body=text), other, done), ["blocked"])
                self.assertEqual(self.group(issue(7, comment(text)), other, done), ["blocked"])
        for text in ("Blocked on #13", "Blocked on #14", "Blocked on #120", "Blocked on #7", "See #12", "Not blocked by #12", "It is no longer blocked on #12",
                     "Blocked on 12 things", "Blocked on the weather"):
            with self.subTest(text):
                self.assertEqual(self.group(issue(7, body=text), other, done), ["free"])

    def test_only_an_open_pull_request_takes_an_issue(self):
        for state, where in (("open", "has_pr"), ("closed", "free"), ("merged", "free")):
            with self.subTest(state):
                self.assertEqual(self.group(issue(7), pulls=[{"state": state, "issues": [1, 7]}]), [where])

    def test_what_it_cannot_read_ends_with_2_and_no_output(self):
        good = {"now": NOW, "issues": [issue(7, comment("Taking this."))], "pull_requests": []}
        bad = ["", "[]", "{", json.dumps(good)[:-1] + ', "now": 1000000}', json.dumps(good).replace(str(NOW), "NaN", 1), json.dumps(good).replace(str(NOW), "1e999", 1),
               {**good, "now": None}, {**good, "now": -1, "issues": []}, {**good, "now": True, "issues": []}, {**good, "issues": {}}, {**good, "issues": [7]}, {**good, "issues": [issue(7), issue(7)]},
               {**good, "issues": [issue(-7)]}, {**good, "issues": [issue(7, state="done")]}, {**good, "issues": [issue(7, labels=[{"name": "x"}])]},
               {**good, "issues": [issue(7, body=7)]}, {**good, "issues": [issue(7, comment("Later", -1))]}, {**good, "issues": [issue(7, "Taking this")]},
               {**good, "pull_requests": [{"state": "draft", "issues": []}]}, {**good, "pull_requests": [{"state": "open", "issues": [True]}]},
               {key: value for key, value in good.items() if key != "pull_requests"}]
        for data in bad:
            with self.subTest(data):
                done = run(data)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertTrue(done.stderr.startswith("The input cannot be read: "), done.stderr)
                self.assertEqual(done.stderr.count("\n"), 1)


if __name__ == "__main__":
    unittest.main()
