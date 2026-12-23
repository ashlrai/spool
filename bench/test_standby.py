import os
from pathlib import Path
import unittest
from unittest.mock import patch

from standby import scratch_environment


class StandbyTest(unittest.TestCase):
    def test_temp_and_home_stay_in_scratch(self):
        names = ("HOME", "TMPDIR", "TMP", "TEMP", "USERPROFILE")
        root = Path("scratch")
        with patch.dict(os.environ, dict.fromkeys(names, "outside")):
            env = scratch_environment(root)
        self.assertEqual({name: env.get(name) for name in names}, dict.fromkeys(names, str(root)))
