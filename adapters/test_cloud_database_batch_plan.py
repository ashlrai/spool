"""Plan cloud database batches from made-up write groups. Nothing is written."""

import json
from pathlib import Path
import subprocess
import sys
import unittest


SCRIPT = Path(__file__).resolve().with_name("cloud_database_batch_plan.py")


def group(identifier, user="u1", factory="f1", sequence=1, operations=1, size=10):
    return {
        "id": identifier,
        "user_id": user,
        "factory_id": factory,
        "sequence": sequence,
        "operations": [{"op": "put", "n": n} for n in range(operations)],
        "bytes": size,
    }


def plan(groups, max_operations=10, max_bytes=100):
    return {
        "groups": groups,
        "max_operations": max_operations,
        "max_bytes": max_bytes,
    }


def run(payload):
    return subprocess.run(
        [sys.executable, "-B", str(SCRIPT)],
        input=payload if isinstance(payload, str) else json.dumps(payload),
        capture_output=True,
        encoding="utf-8",
        timeout=10,
    )


class BatchPlan(unittest.TestCase):
    def result(self, payload):
        done = run(payload)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stderr, "")
        return json.loads(done.stdout)

    def test_small_groups_share_a_transaction_within_both_limits(self):
        out = self.result(plan([
            group("a", sequence=1, operations=2, size=20),
            group("b", factory="f2", sequence=1, operations=3, size=30),
        ]))
        self.assertEqual(out["transactions"], [
            {"groups": ["a", "b"], "operations": 5, "bytes": 50},
        ])
        self.assertEqual(out["rejected"], [])
        self.assertEqual(out["deferred"], [])

    def test_a_write_group_is_never_split(self):
        out = self.result(plan([
            group("a", sequence=1, operations=4, size=40),
            group("b", sequence=2, operations=4, size=40),
        ], max_operations=6, max_bytes=100))
        self.assertEqual([row["groups"] for row in out["transactions"]], [["a"], ["b"]])
        self.assertEqual(out["transactions"][0]["operations"], 4)
        self.assertEqual(out["transactions"][1]["operations"], 4)

    def test_reaching_either_limit_starts_a_new_transaction(self):
        by_ops = self.result(plan([
            group("a", sequence=1, operations=3, size=10),
            group("b", sequence=2, operations=3, size=10),
        ], max_operations=5, max_bytes=100))
        self.assertEqual([row["groups"] for row in by_ops["transactions"]], [["a"], ["b"]])
        by_bytes = self.result(plan([
            group("a", sequence=1, operations=1, size=60),
            group("b", sequence=2, operations=1, size=50),
        ], max_operations=10, max_bytes=100))
        self.assertEqual([row["groups"] for row in by_bytes["transactions"]], [["a"], ["b"]])

    def test_an_oversized_group_defers_later_writes_for_its_factory_only(self):
        out = self.result(plan([
            group("a", sequence=1, operations=2, size=10),
            group("big", sequence=2, operations=20, size=10),
            group("later", sequence=3, operations=1, size=10),
            group("other", factory="f2", sequence=1, operations=1, size=10),
        ], max_operations=10, max_bytes=100))
        self.assertEqual(out["rejected"], ["big"])
        self.assertEqual(out["deferred"], ["later"])
        self.assertEqual(out["transactions"], [
            {"groups": ["a", "other"], "operations": 3, "bytes": 20},
        ])

    def test_malformed_input_exits_2_and_prints_nothing(self):
        for payload in ("{", "[]", json.dumps({"groups": []})):
            done = run(payload)
            self.assertEqual(done.returncode, 2, payload)
            self.assertEqual(done.stdout, "")
            self.assertTrue(done.stderr)


if __name__ == "__main__":
    unittest.main()
