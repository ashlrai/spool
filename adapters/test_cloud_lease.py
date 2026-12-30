"""Lease rules for the hosted Durable Object. No network."""

import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


class CloudLeaseTests(unittest.TestCase):
    def test_the_lease_rules_hold(self):
        done = subprocess.run(
            ["node", "--test", "cloudflare/lease.test.mjs"],
            cwd=ROOT, capture_output=True, text=True, timeout=30)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)

    def test_wrangler_names_the_lease_binding(self):
        text = (ROOT / "cloudflare" / "wrangler.toml").read_text()
        self.assertIn('class_name = "Lease"', text)
        self.assertIn('name = "LEASE"', text)
        self.assertIn("SPOOL_LEASE_TOKEN", (ROOT / "cloudflare" / "worker.mjs").read_text())
        self.assertIn("crons", text)
        self.assertIn("scheduled", (ROOT / "cloudflare" / "worker.mjs").read_text())
        self.assertNotIn("CLOUDFLARE_API_TOKEN", text)


if __name__ == "__main__":
    unittest.main()
