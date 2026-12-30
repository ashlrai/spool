"""Start and stop a hosted factory from the entitlement."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("factory_start_gate.py")


def run(data):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder,
            input=data if isinstance(data, str) else json.dumps(data),
            capture_output=True,
            encoding="utf-8",
        )


class FactoryStartGateTests(unittest.TestCase):
    def ask(self, **fields):
        row = dict(
            status="active",
            plan="pro",
            hosted_factory=True,
            credit=0,
            unpaid=0,
            cap=10,
            past_due_at=None,
            stopped_at=None,
            now=1_000_000,
        )
        row.update(fields)
        result = run(row)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_active_pro_starts(self):
        out = self.ask()
        self.assertTrue(out["start"])
        self.assertEqual(out["action"], "start")

    def test_active_local_does_not_start(self):
        out = self.ask(plan="local", hosted_factory=False)
        self.assertFalse(out["start"])
        self.assertEqual(out["action"], "none")

    def test_pay_as_you_go_starts_with_credit_and_not_without(self):
        with_credit = self.ask(plan="payg", hosted_factory=True, credit=5)
        self.assertTrue(with_credit["start"])
        without = self.ask(plan="payg", hosted_factory=True, credit=0, unpaid=10, cap=10)
        self.assertFalse(without["start"])

    def test_past_due_inside_grace_keeps_running_and_after_grace_drains(self):
        inside = self.ask(status="past_due", past_due_at=1_000_000 - 10, now=1_000_000)
        self.assertTrue(inside["run"])
        self.assertEqual(inside["action"], "keep")
        after = self.ask(
            status="past_due",
            past_due_at=1_000_000 - 259200,
            now=1_000_000,
        )
        self.assertFalse(after["run"])
        self.assertEqual(after["action"], "drain")

    def test_the_volume_is_kept_until_the_keep_time_passes(self):
        kept = self.ask(status="canceled", stopped_at=1_000_000 - 10, now=1_000_000)
        self.assertFalse(kept["delete_volume"])
        gone = self.ask(status="canceled", stopped_at=1_000_000 - 604800, now=1_000_000)
        self.assertTrue(gone["delete_volume"])

    def test_bad_input_fails_with_nothing_on_stdout(self):
        result = run("not json")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertTrue(result.stderr.strip())


if __name__ == "__main__":
    unittest.main()
