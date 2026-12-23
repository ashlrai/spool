import json
import os
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch

from standby import WORKER, scratch_environment


class StandbyTest(unittest.TestCase):
    def test_temp_and_home_stay_in_scratch(self):
        names = ("HOME", "TMPDIR", "TMP", "TEMP", "USERPROFILE")
        root = Path("scratch")
        with patch.dict(os.environ, dict.fromkeys(names, "outside")):
            env = scratch_environment(root)
        self.assertEqual({name: env.get(name) for name in names}, dict.fromkeys(names, str(root)))

    def test_worker_timestamps_before_reading_stdin(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            with patch.object(time, "monotonic_ns", return_value=123) as clock:
                def read_request(_pipe):
                    clock.assert_called_once_with()
                    return {"goal": "standby"}

                with patch.object(json, "load", side_effect=read_request), patch("builtins.print"):
                    exec(WORKER, {"__file__": str(root / "worker.py")})
            self.assertEqual((root / "standby.started").read_text(encoding="ascii"), "123")
