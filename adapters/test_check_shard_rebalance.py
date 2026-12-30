"""Move only waiting checks, and only to shards that can run them."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("check_shard_rebalance.py")


def shard(name, platform="linux", healthy=True, available_at=0):
    return {"id": name, "platform": platform, "healthy": healthy, "available_at": available_at}


def check(name, shard, seconds, state="waiting", platforms=("linux",)):
    return {"id": name, "shard": shard, "seconds": seconds,
            "state": state, "platforms": list(platforms)}


class Rebalance(unittest.TestCase):
    def invoke(self, data):
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-B", "-S", str(PROGRAM)],
                input=data, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def report(self, shards, checks):
        result = self.invoke({"now": 100, "shards": shards, "checks": checks})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_longest_first_then_id_recomputes_the_earliest_finish(self):
        out = self.report(
            [shard("slow"), shard("soon", available_at=102), shard("free")],
            [check("short", "slow", 4), check("b", "slow", 5),
             check("a", "slow", 5), check("busy", "slow", 4, "running")],
        )
        self.assertEqual(out["moves"], [
            {"check": "a", "from": "slow", "to": "free"},
            {"check": "b", "from": "slow", "to": "soon"},
        ])
        self.assertEqual(out["unchanged"], [
            {"check": "short", "shard": "slow"}, {"check": "busy", "shard": "slow"},
        ])
        self.assertEqual((out["finish_before"], out["finish_after"]), (118, 108))

    def test_only_waiting_work_leaves_an_unhealthy_shard_even_if_it_takes_longer(self):
        out = self.report(
            [shard("offline", healthy=False), shard("free", "mac"),
             shard("later", available_at=112)],
            [check("active", "offline", 7, "running"), check("past", "offline", 900, "done"),
             check("next", "offline", 5), check("other", "offline", 2, platforms=["windows"])],
        )
        self.assertEqual(out, {
            "moves": [{"check": "next", "from": "offline", "to": "later"}],
            "unchanged": [{"check": "active", "shard": "offline"},
                          {"check": "past", "shard": "offline"}],
            "finish_before": 114, "finish_after": 117, "unassigned": ["other"],
        })

    def test_balanced_shards_keep_their_checks(self):
        out = self.report([shard("a"), shard("b")], [check("one", "a", 5), check("two", "b", 5)])
        self.assertEqual(out["moves"], [])
        self.assertEqual((out["finish_before"], out["finish_after"]), (105, 105))

    def test_a_faster_local_finish_is_not_enough(self):
        out = self.report(
            [shard("a"), shard("b"), shard("free")],
            [check("fixed", "a", 12, "running"), check("busy", "b", 4, "running"),
             check("small", "b", 5)],
        )
        self.assertEqual(out["moves"], [])
        self.assertEqual((out["finish_before"], out["finish_after"]), (112, 112))

    def test_malformed_input_has_no_report(self):
        for data in (b"{", {"now": 100, "shards": [shard("a")], "checks": [check("x", "a", -1)]}):
            with self.subTest(data=data):
                result = self.invoke(data)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"Invalid input", result.stderr)


if __name__ == "__main__":
    unittest.main()
