"""Prepaid packs pay metered charges before the card, oldest pack first."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

SCRIPT = Path(__file__).parent / "credit_drawdown.py"


def run(body):
    payload = body if isinstance(body, str) else json.dumps(body)
    return subprocess.run(
        [sys.executable, "-B", str(SCRIPT)],
        input=payload,
        text=True,
        capture_output=True,
        check=False,
    )


class Drawdown(unittest.TestCase):
    def read(self, body):
        done = run(body)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stderr, "")
        return json.loads(done.stdout)

    def test_a_charge_smaller_than_the_credit_leaves_the_card_at_zero(self):
        got = self.read({
            "packs": [{"id": "a", "bought_at": 1, "amount": 20, "left": 20}],
            "charges": [{"id": "c1", "at": 2, "amount": 7}],
        })
        self.assertEqual(got["charges"], [{"id": "c1", "from_credit": 7, "card": 0}])
        self.assertEqual(got["packs"][0]["left"], 13)

    def test_a_charge_larger_than_all_credit_splits_between_credit_and_card(self):
        got = self.read({
            "packs": [{"id": "a", "bought_at": 1, "amount": 20, "left": 5}],
            "charges": [{"id": "c1", "at": 2, "amount": 12}],
        })
        self.assertEqual(got["charges"], [{"id": "c1", "from_credit": 5, "card": 7}])
        self.assertEqual(got["packs"][0]["left"], 0)

    def test_the_oldest_pack_is_used_first(self):
        got = self.read({
            "packs": [
                {"id": "new", "bought_at": 5, "amount": 50, "left": 50},
                {"id": "old", "bought_at": 1, "amount": 20, "left": 20},
            ],
            "charges": [{"id": "c1", "at": 6, "amount": 25}],
        })
        left = {pack["id"]: pack["left"] for pack in got["packs"]}
        self.assertEqual(left, {"old": 0, "new": 45})
        self.assertEqual(got["charges"][0]["from_credit"], 25)
        self.assertEqual(got["packs"][0]["id"], "old")

    def test_a_repeated_charge_id_does_not_draw_twice(self):
        got = self.read({
            "packs": [{"id": "a", "bought_at": 1, "amount": 20, "left": 20}],
            "charges": [
                {"id": "c1", "at": 2, "amount": 6},
                {"id": "c1", "at": 3, "amount": 6},
            ],
        })
        self.assertEqual(len(got["charges"]), 1)
        self.assertEqual(got["packs"][0]["left"], 14)

    def test_a_pack_that_is_not_twenty_fifty_or_one_hundred_is_refused(self):
        done = run({
            "packs": [{"id": "a", "bought_at": 1, "amount": 30, "left": 30}],
            "charges": [],
        })
        self.assertEqual(done.returncode, 2)
        self.assertEqual(done.stdout, "")
        self.assertTrue(done.stderr)


if __name__ == "__main__":
    unittest.main()
