"""Seats in a team that is made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("team_seat_allocation.py")
NOW = 1_772_100_000


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)], input=text, capture_output=True, encoding="utf-8")


def team(seats, *members, owner="ann", preferred=(), factories=None, invitations=None):
    """The members in the order in which they joined, two at a time."""
    return {"now": NOW, "team_id": "t1", "seats": seats, "preferred": list(preferred),
            "members": [{"id": name, "role": "owner" if name == owner else "member", "joined": 100 + at // 2} for at, name in enumerate(members)],
            "factories": [{"id": key, "member_id": member} for key, member in (factories or {}).items()],
            "invitations": [{"id": key, "expires": NOW + left} for key, left in (invitations or {}).items()]}


class SeatTests(unittest.TestCase):
    def read(self, *args, **changes):
        done = run(team(*args, **changes))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)

    def test_the_owner_keeps_a_seat_and_then_who_joined_first(self):
        found = self.read(3, "dan", "cy", "bo", "ann")
        self.assertEqual((found["seated"], found["waiting"]), (["ann", "cy", "dan"], ["bo"]), "two that joined at once go by their ID")
        self.assertEqual(self.read(1, "dan", "cy", "bo", "ann")["seated"], ["ann"])

    def test_preferred_members_come_before_the_others(self):
        found = self.read(3, "bo", "cy", "dan", "eve", "ann", preferred=["eve", "gone", "dan", "eve", "ann"])
        self.assertEqual((found["seated"], found["waiting"]), (["ann", "eve", "dan"], ["bo", "cy"]))

    def test_whoever_waits_has_the_factory_drained_and_nothing_deleted(self):
        found = self.read(2, "ann", "bo", "cy", factories={"f1": "cy", "f2": "ann", "f3": "cy"})
        self.assertEqual(found["changes"], [{"action": "wait", "member_id": "cy"}, {"action": "drain", "factory_id": "f1", "member_id": "cy"}, {"action": "drain", "factory_id": "f3", "member_id": "cy"}])
        self.assertEqual(self.read(3, "ann", "bo", "cy", factories={"f1": "cy"})["changes"], [])

    def test_invitations_take_what_the_members_leave(self):
        found = self.read(4, "ann", "bo", invitations={"i1": 0, "i2": 50, "i3": -5, "i4": 60, "i5": 70})
        self.assertEqual((found["changes"], found["unused"]), ([{"action": "hold", "invitation_id": "i5"}], 0))
        self.assertEqual(self.read(4, "ann", "bo", invitations={"i1": 0, "i2": 50})["unused"], 1)
        full = self.read(1, "ann", "bo", invitations={"i2": 50})
        self.assertEqual(full["changes"], [{"action": "wait", "member_id": "bo"}, {"action": "hold", "invitation_id": "i2"}])

    def test_bad_input_gives_no_answer(self):
        good = team(2, "ann", "bo", factories={"f1": "bo"}, invitations={"i1": 5})
        for bad in ("", "[]", "{}", json.dumps(good)[:-1], {**good, "seats": -1}, {**good, "seats": True}, team(2, "bo"), team(2, "ann", "ann"), team(2, "ann", factories={"f1": "bo"}), team(2, "ann", preferred=[7]),
                    {**good, "members": [{**row, "role": "owner"} for row in good["members"]]}, {**good, "members": [{**row, "role": "boss"} for row in good["members"]]}, {**good, "invitations": good["invitations"] * 2},
                    {**good, "invitations": [{"id": "i1", "expires": 1.5}]}, json.dumps(good).replace('"seats": 2', '"seats": 2, "seats": 3')):
            with self.subTest(bad=str(bad)[:80]):
                done = run(bad)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("The input cannot be read", done.stderr)


if __name__ == "__main__":
    unittest.main()
