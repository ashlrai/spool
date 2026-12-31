"""Providers and jobs here are made up, and nothing starts."""

from collections import Counter
import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("session_slots.py")


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def provider(name, free=2, slots=2, **more):
    return {"id": name, "allowed": True, "slots": slots, "free_slots": free, "remaining": 10, "paid_overage": False, **more}


def job(name, *providers, priority=0):
    return {"id": name, "providers": list(providers), "priority": priority}


class SessionSlotsTests(unittest.TestCase):
    def plan(self, providers, jobs):
        """Who gets which job, and why the others wait."""
        done = run({"providers": providers, "jobs": jobs})
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        said = json.loads(done.stdout)
        self.assertEqual(set(said), {"assignments", "waiting"})
        return [(row["job"], row["provider"]) for row in said["assignments"]], {row["id"]: row["reason"] for row in said["waiting"]}

    def test_jobs_spread_by_the_share_of_slots_that_is_free(self):
        both = [job(str(n), "a", "b") for n in range(6)]
        # 4 of 4 and 2 of 2, then 3 of 4 and 2 of 2, and so on: nobody is full while the other has more room.
        self.assertEqual(self.plan([provider("a", 4, 4), provider("b")], both),
                         ([("0", "a"), ("1", "b"), ("2", "a"), ("3", "a"), ("4", "b"), ("5", "a")], {}))
        # One of two is half, and three of ten is less.
        self.assertEqual(self.plan([provider("a", 3, 10), provider("b", 1)], both[:1]), ([("0", "b")], {}))

    def test_equal_room_goes_to_whoever_has_more_left_and_then_to_the_first(self):
        one = [job("j", "b", "a")]
        self.assertEqual(self.plan([provider("a", remaining=1), provider("b", remaining=2.5)], one)[0], [("j", "b")])
        self.assertEqual(self.plan([provider("a", remaining=None), provider("b", remaining=0.1)], one)[0], [("j", "b")])
        self.assertEqual(self.plan([provider("a"), provider("b")], one)[0], [("j", "a")])

    def test_nobody_gets_more_jobs_than_free_slots(self):
        placed, waiting = self.plan([provider("a", 1, 5), provider("b", 2, 2)], [job(str(n), "a", "b") for n in range(5)])
        self.assertEqual(Counter(where for _, where in placed), {"a": 1, "b": 2})
        self.assertEqual(waiting, dict.fromkeys(["3", "4"], "a has no free slot, b has no free slot"))

    def test_a_provider_that_may_not_start_gets_none_and_says_why(self):
        for more, why in ((dict(paid_overage=True), "would be paid for beyond its plan"), (dict(allowed=False), "is not allowed"),
                          (dict(remaining=0), "has nothing left"), (dict(free=0), "has no free slot")):
            with self.subTest(why):
                no = provider("no", **more)
                self.assertEqual(self.plan([no, provider("yes")], [job("j", "no", "yes")]), ([("j", "yes")], {}))
                self.assertEqual(self.plan([no, provider("yes")], [job("j", "no")]), ([], {"j": f"no {why}"}))

    def test_a_job_that_fits_nowhere_says_so(self):
        self.assertEqual(self.plan([provider("a")], [job("j", "b", "b"), job("k"), job("l", "a")]),
                         ([("l", "a")], {"j": "b is not in the list", "k": "it names no provider"}))

    def test_a_higher_priority_goes_first_and_equal_ones_keep_their_order(self):
        jobs = [job("low", "a", priority=-1), job("first", "a", priority=5), job("second", "a", priority=5), job("usual", "a")]
        self.assertEqual(self.plan([provider("a", 3, 3)], jobs), ([("first", "a"), ("second", "a"), ("usual", "a")], {"low": "a has no free slot"}))

    def test_nothing_in_gives_nothing_out(self):
        self.assertEqual(self.plan([], []), ([], {}))

    def test_what_it_cannot_read_ends_with_2_and_no_output(self):
        good = {"providers": [provider("a")], "jobs": [job("j", "a")]}
        bad = ["", "[]", "{", json.dumps(good)[:-1] + ', "jobs": []}', json.dumps(good).replace("10", "NaN", 1), json.dumps(good).replace("10", "1e999", 1),
               {"providers": []}, {**good, "now": 1}, {**good, "providers": {}}, {**good, "jobs": None}, {**good, "jobs": ["j"]},
               {**good, "providers": [provider("a"), provider("a")]}, {**good, "jobs": [job("j"), job("j")]}, {**good, "jobs": [job(" ")]},
               {**good, "providers": [provider("a", 3, 2)]}, {**good, "providers": [provider("a", -1)]}, {**good, "providers": [provider("a", True)]},
               {**good, "providers": [provider("a", allowed=1)]}, {**good, "providers": [provider("a", paid_overage=None)]},
               {**good, "providers": [provider("a", remaining=-1)]}, {**good, "providers": [provider("a", remaining="much")]},
               {**good, "jobs": [job("j", "a", priority=1.5)]}, {**good, "jobs": [job("j", 7)]}, {**good, "jobs": [{**job("j"), "providers": "a"}]}]
        for data in bad:
            with self.subTest(data):
                done = run(data)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertTrue(done.stderr.startswith("The input cannot be read: "), done.stderr)
                self.assertEqual(done.stderr.count("\n"), 1)


if __name__ == "__main__":
    unittest.main()
