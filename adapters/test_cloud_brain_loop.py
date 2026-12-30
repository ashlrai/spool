"""Hosted brain turn names a missing setting and starts nothing. No network."""

import json
import tempfile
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
            "missing SPOOL_LEASE_URL, SPOOL_LEASE_TOKEN, SPOOL_FACTORY_ID",
        )

    def test_a_started_job_writes_a_receipt(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        checkpoint = root / "checkpoint.json"
        checkpoint.write_text(json.dumps({"queue": [{"id": "fix", "status": "queued"}]}))
        receipts = root / "receipts"

        class Lease:
            def status(self, factory, at):
                return {"holder": "standby", "epoch": 2}

            def claim(self, factory, at):
                return {"ok": True, "holder": "standby", "epoch": 2}

            def dispatch(self, factory, host, epoch, job, at):
                return {"ok": True}

            def checkpoint(self, factory, at):
                return {"ok": True}

        # once() builds its own HTTP lease. Drive the runner through a local turn instead.
        from cloud_brain import pull, run_started
        from cloud_brain_loop import runner

        lease = Lease()
        result = pull(lease, "factory", json.loads(checkpoint.read_text()), 100)
        env = {"SPOOL_RECEIPTS": str(receipts)}
        result["ran"] = run_started(result["started"], runner(env))
        self.assertEqual(result["ran"], ["fix"])
        self.assertTrue((receipts / "fix.json").is_file())
        self.assertNotIn("SPOOL_LEASE_TOKEN", (receipts / "fix.json").read_text())
        source = Path(__file__).resolve().parent.joinpath("cloud_brain_loop.py").read_text()
        self.assertIn("user-agent", source)


if __name__ == "__main__":
    unittest.main()
