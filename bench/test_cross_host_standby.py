from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import patch

from cross_host_standby import Journal, WORKER


class CrossHostFenceTest(unittest.TestCase):
    def test_worker_marker_uses_the_shared_wall_clock(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            with patch.object(time, "time_ns", return_value=123), \
                    patch.object(time, "monotonic_ns", return_value=456), \
                    patch("json.load", return_value={"goal": "standby"}), patch("builtins.print"):
                exec(WORKER, {"__file__": str(root / "worker.py")})
            self.assertEqual((root / "standby.started").read_text(encoding="ascii"), "123")

    def test_takeover_fences_both_stale_owners_and_stale_writes(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            remote = (root / "remote.git").resolve()
            primary_root, standby_root = root / "primary", root / "standby"
            primary_root.mkdir()
            standby_root.mkdir()
            primary = Journal(primary_root, remote, "primary")
            standby = Journal(standby_root, remote, "standby")
            primary.git("init", "--quiet", "--bare", remote)
            epoch = primary.initialize(0, 10)
            self.assertTrue(primary.start("complete", epoch, 1))
            primary.finish("complete", epoch, 2)
            self.assertTrue(primary.start("missing", epoch, 3))
            self.assertIsNone(standby.take(9, 10))
            old_head, old_state = primary.snapshot()
            reserve = standby.take(10, 10)
            self.assertEqual(reserve, epoch + 1)
            with self.assertRaisesRegex(ValueError, "stale standby fence"):
                primary.finish("missing", epoch, 11)
            old_state["receipts"]["missing"]["status"] = "verified"
            with self.assertRaisesRegex(ValueError, "journal git push"):
                primary.publish(old_head, old_state)
            self.assertFalse(standby.start("complete", reserve, 11))
            self.assertFalse(standby.start("missing", reserve, 11))
            self.assertTrue(standby.start("new", reserve, 12))
            with self.assertRaisesRegex(ValueError, "settled receipts"):
                standby.hand_back(reserve, 13, "primary", 10)
            standby.finish("new", reserve, 14)
            returned = standby.hand_back(reserve, 15, "primary", 10)
            self.assertEqual(returned, reserve + 1)
            with self.assertRaisesRegex(ValueError, "stale standby fence"):
                standby.start("next", reserve, 16)
            self.assertTrue(primary.start("next", returned, 16))
            primary.finish("next", returned, 17)
            self.assertEqual(primary.snapshot()[1]["receipts"], {
                "complete": {"epoch": 1, "status": "verified"},
                "missing": {"epoch": 1, "status": "uncertain"},
                "new": {"epoch": 2, "status": "verified"},
                "next": {"epoch": 3, "status": "verified"},
            })
