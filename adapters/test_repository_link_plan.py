"""Which repositories a customer links. All names are made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("repository_link_plan.py")


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def names(*all):
    return [dict(zip(("owner", "name"), one.split("/"))) for one in all]


def installed(key, *all, user="u1", suspended=False):
    return {"id": key, "user_id": user, "suspended": suspended, "repositories": names(*all)}


def asked(*requested, linked=(), limit=10, installations=()):
    return {"user_id": "u1", "limit": limit, "requested": names(*requested), "linked": names(*linked), "installations": list(installations)}


class LinkTests(unittest.TestCase):
    def read(self, *args, **changes):
        done = run(asked(*args, **changes))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        plan = json.loads(done.stdout)
        name = "{owner}/{name}".format
        return [(name(**row), row["installation_id"]) for row in plan["add"]], [name(**row) for row in plan["keep"]], [(name(**row), row["reason"]) for row in plan["rejected"]]

    def test_what_an_own_installation_has_can_be_linked(self):
        found = self.read("acme/web", "me/tool", installations=[installed("i1", "acme/web", "acme/api"), installed("i2", "me/tool")])
        self.assertEqual(found, ([("acme/web", "i1"), ("me/tool", "i2")], [], []))

    def test_an_installation_of_somebody_else_opens_nothing_and_is_not_named(self):
        found = self.read("acme/web", "acme/none", installations=[installed("i1", "acme/web", user="u2")])
        self.assertEqual(found, ([], [], [("acme/web", "not_installed"), ("acme/none", "not_installed")]))
        gone = self.read("acme/web", installations=[installed("i1", "acme/web", user="u2", suspended=True)])
        self.assertEqual(gone[2], [("acme/web", "not_installed")])

    def test_a_suspended_installation_opens_nothing_unless_another_one_does(self):
        off = installed("i1", "acme/web", suspended=True)
        self.assertEqual(self.read("acme/web", installations=[off])[2], [("acme/web", "suspended")])
        self.assertEqual(self.read("acme/web", installations=[off, installed("i2", "acme/web")])[0], [("acme/web", "i2")])

    def test_capitals_make_no_second_repository(self):
        found = self.read("ACME/Web", "acme/WEB", "acme/DOCS", linked=["acme/docs", "Acme/Docs"], limit=2, installations=[installed("i1", "Acme/web", "Acme/docs")])
        self.assertEqual(found, ([("Acme/web", "i1")], ["acme/docs"], []))

    def test_the_plan_has_room_in_the_order_of_the_request(self):
        ours = [installed("i1", "a/1", "a/2", "a/3", "a/4")]
        self.assertEqual(self.read("a/3", "a/9", "a/1", "a/2", linked=["a/4"], limit=3, installations=ours),
                         ([("a/3", "i1"), ("a/1", "i1")], ["a/4"], [("a/9", "not_installed"), ("a/2", "limit")]))
        self.assertEqual(self.read("a/1", linked=["a/2", "a/3"], limit=1, installations=ours), ([], ["a/2", "a/3"], [("a/1", "limit")]), "what is linked stays")
        self.assertEqual(len(self.read("a/1", "a/2", "a/3", limit=None, installations=ours)[0]), 3)
        self.assertEqual(self.read("a/1", limit=0, installations=ours)[2], [("a/1", "limit")])

    def test_nothing_else_of_an_installation_gets_out(self):
        done = run(asked("a/1", installations=[{**installed("i1", "a/1"), "token": "made-up-secret"}]))
        self.assertEqual(done.returncode, 0)
        self.assertNotIn("made-up-secret", done.stdout + done.stderr)

    def test_bad_input_gives_no_answer(self):
        good = asked("a/1", installations=[installed("i1", "a/1")])
        for bad in ("", "[]", "{}", json.dumps(good)[:-1], {**good, "limit": -1}, {**good, "limit": 1.5}, {**good, "user_id": ""}, {**good, "requested": [{"owner": "a"}]},
                    {**good, "requested": [{"owner": "a", "name": "b/c"}]}, {**good, "linked": "a/1"}, {**good, "installations": good["installations"] * 2},
                    {**good, "installations": [{**good["installations"][0], "suspended": 0}]}, json.dumps(good).replace('"limit": 10', '"limit": 10, "limit": 11')):
            with self.subTest(bad=str(bad)[:80]):
                done = run(bad)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("The input cannot be read", done.stderr)


if __name__ == "__main__":
    unittest.main()
