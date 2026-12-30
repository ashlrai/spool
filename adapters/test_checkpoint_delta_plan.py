"""Made-up checkpoints only. Nothing here is a real factory."""
import json
import subprocess
import sys
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("checkpoint_delta_plan.py")
GROUPS = ("queue_jobs", "receipts", "run_records", "plans")


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run(
        [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
        input=text, capture_output=True, text=True, timeout=30)


def records(**groups):
    out = {name: [] for name in GROUPS}
    out.update(groups)
    return out


def checkpoint(sequence, epoch, **groups):
    body = {"sequence": sequence, "epoch": epoch}
    body.update(records(**groups))
    return body


def plan(confirmed, current, lease_epoch):
    return {"operation": "plan", "confirmed": confirmed, "current": current, "lease_epoch": lease_epoch}


class CheckpointDeltaPlan(unittest.TestCase):
    def read(self, data):
        done = run(data)
        self.assertEqual((done.returncode, done.stderr), (0, ""), done.stderr)
        return json.loads(done.stdout)

    def test_only_changed_added_and_removed_records_appear(self):
        confirmed = checkpoint(
            3, 2,
            queue_jobs=[{"id": "keep", "status": "queued"}, {"id": "edit", "status": "queued"}, {"id": "gone", "status": "done"}],
            receipts=[{"id": "r1", "passed": True}],
        )
        current = checkpoint(
            3, 2,
            queue_jobs=[{"id": "keep", "status": "queued"}, {"id": "edit", "status": "running"}, {"id": "new", "status": "queued"}],
            receipts=[{"id": "r1", "passed": True}],
        )
        current.pop("sequence")
        out = self.read(plan(confirmed, current, 2))
        delta = out["delta"]
        self.assertEqual(delta["base_sequence"], 3)
        self.assertEqual(delta["sequence"], 4)
        self.assertEqual(delta["additions"]["queue_jobs"], [{"id": "new", "status": "queued"}])
        self.assertEqual(delta["replacements"]["queue_jobs"], [{"id": "edit", "status": "running"}])
        self.assertEqual(delta["deletions"]["queue_jobs"], ["gone"])
        self.assertEqual(delta["additions"]["receipts"], [])
        self.assertEqual(delta["replacements"]["receipts"], [])
        self.assertEqual(delta["deletions"]["receipts"], [])

    def test_applying_the_delta_reproduces_the_current_checkpoint(self):
        confirmed = checkpoint(
            3, 2,
            queue_jobs=[{"id": "keep", "status": "queued"}, {"id": "edit", "status": "queued"}, {"id": "gone"}],
            plans=[{"id": "p1", "open": True}],
        )
        current = checkpoint(
            4, 2,
            queue_jobs=[{"id": "keep", "status": "queued"}, {"id": "edit", "status": "running"}, {"id": "new"}],
            plans=[{"id": "p1", "open": False}],
        )
        planned = self.read(plan(confirmed, {k: current[k] for k in current if k != "sequence"}, 2))
        applied = self.read({
            "operation": "apply",
            "confirmed": confirmed,
            "delta": planned["delta"],
        })
        self.assertEqual(applied["checkpoint"]["sequence"], 4)
        self.assertEqual(applied["checkpoint"]["epoch"], 2)
        for name in GROUPS:
            self.assertEqual(
                sorted(applied["checkpoint"][name], key=lambda row: row["id"]),
                sorted(current[name], key=lambda row: row["id"]),
            )

    def test_an_unchanged_checkpoint_produces_no_delta(self):
        confirmed = checkpoint(7, 1, queue_jobs=[{"id": "a", "n": 1}], receipts=[{"id": "r"}])
        current = {k: confirmed[k] for k in confirmed if k != "sequence"}
        out = self.read(plan(confirmed, current, 1))
        self.assertIsNone(out["delta"])

    def test_a_wrong_base_sequence_or_disallowed_group_is_rejected(self):
        confirmed = checkpoint(3, 2, queue_jobs=[{"id": "a"}])
        current = {"epoch": 2, **records(queue_jobs=[{"id": "a"}, {"id": "b"}])}
        planned = self.read(plan(confirmed, current, 2))
        bad_base = run({
            "operation": "apply",
            "confirmed": confirmed,
            "delta": {**planned["delta"], "base_sequence": 9},
        })
        self.assertEqual((bad_base.returncode, bad_base.stdout), (2, ""))
        self.assertNotIn("queue_jobs", bad_base.stderr)
        planted = plan(confirmed, {**current, "vault": [{"id": "secret", "token": "planted-token"}]}, 2)
        refused = run(planted)
        self.assertEqual((refused.returncode, refused.stdout), (2, ""))
        self.assertNotIn("planted-token", refused.stderr)
        self.assertNotIn("vault", refused.stderr)

    def test_malformed_input_exits_2_and_prints_nothing(self):
        confirmed = checkpoint(1, 1, queue_jobs=[{"id": "a"}, {"id": "a"}])
        cases = [
            "",
            "planted",
            "[]",
            plan(checkpoint(1, 1), {"epoch": 1, **records()}, 2),
            plan(confirmed, {"epoch": 1, **records(queue_jobs=[{"id": "a"}])}, 1),
            {"operation": "plan", "confirmed": checkpoint(1, 1), "current": {"epoch": 1, **records(), "auth": []}, "lease_epoch": 1},
        ]
        for data in cases:
            done = run(data)
            self.assertEqual((done.returncode, done.stdout), (2, ""), str(data)[:60])
            self.assertTrue(done.stderr)
            self.assertNotIn("planted", done.stderr)


if __name__ == "__main__":
    unittest.main()
