"""Standby choice among made-up home computers. No network."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

SCRIPT = Path(__file__).resolve().with_name("standby_choice.py")


def machine(id, agents, memory, reachable=True, lease=False):
    return {
        "id": id,
        "reachable": reachable,
        "signed_in_agents": agents,
        "free_memory_mb": memory,
        "holds_lease": lease,
    }


class StandbyChoiceTests(unittest.TestCase):
    def choose(self, payload):
        result = subprocess.run(
            [sys.executable, "-B", SCRIPT],
            input=json.dumps(payload).encode(),
            capture_output=True,
            timeout=10,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_the_candidate_with_more_signed_in_agents_wins(self):
        out = self.choose({
            "now": 1,
            "standby": None,
            "candidates": [machine("air", 1, 9000), machine("pro", 3, 1000)],
        })
        self.assertEqual(out["standby"], "pro")

    def test_a_tie_goes_to_more_free_memory(self):
        out = self.choose({
            "now": 1,
            "standby": None,
            "candidates": [machine("air", 2, 1000), machine("pro", 2, 4000)],
        })
        self.assertEqual(out["standby"], "pro")

    def test_a_reachable_current_lease_holder_stays(self):
        out = self.choose({
            "now": 1,
            "standby": "air",
            "candidates": [
                machine("air", 1, 1000, lease=True),
                machine("pro", 4, 9000),
            ],
        })
        self.assertEqual(out["standby"], "air")

    def test_no_reachable_candidate_gives_none(self):
        out = self.choose({
            "now": 1,
            "standby": "air",
            "candidates": [machine("air", 2, 1000, reachable=False)],
        })
        self.assertIsNone(out["standby"])
        self.assertEqual(out["reason"], "hosted factory needed")

    def test_bad_input_exits_2_with_nothing_on_stdout(self):
        result = subprocess.run(
            [sys.executable, "-B", SCRIPT],
            input=b"[]",
            capture_output=True,
            timeout=10,
        )
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")


if __name__ == "__main__":
    unittest.main()
