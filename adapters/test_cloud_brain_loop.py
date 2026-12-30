"""Hosted brain turn names a missing setting and starts nothing. No network."""

import unittest
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from cloud_brain_loop import main


class CloudBrainLoopTests(unittest.TestCase):
    def test_a_turn_names_each_missing_setting(self):
        with self.assertRaises(SystemExit) as caught:
            main({})
        self.assertEqual(
            str(caught.exception),
            "missing SPOOL_LEASE_URL, SPOOL_LEASE_TOKEN, SPOOL_FACTORY_ID, SPOOL_CHECKPOINT",
        )


if __name__ == "__main__":
    unittest.main()
