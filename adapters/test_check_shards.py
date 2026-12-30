"""Shard the checks a change needs, and skip the ones it does not touch."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("check_shards.py")


def check(identifier, files, duration):
    return {"id": identifier, "files": files, "duration": duration}


class CheckShards(unittest.TestCase):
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

    def report(self, payload):
        result = self.invoke(payload)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_a_check_that_reads_none_of_the_changed_files_is_skipped(self):
        out = self.report({
            "checks": [
                check("lint", ["src/**"], 4),
                check("docs", ["docs/**"], 9),
            ],
            "changed": ["src/main.rs"],
            "shards": 1,
        })
        self.assertEqual(out["skipped"], ["docs"])
        self.assertEqual(out["shards"][0]["checks"], ["lint"])

    def test_shards_are_balanced_by_duration(self):
        out = self.report({
            "checks": [
                check("slow", ["a"], 8),
                check("mid", ["b"], 5),
                check("fast", ["c"], 3),
            ],
            "changed": ["a", "b", "c"],
            "shards": 2,
        })
        times = sorted(shard["seconds"] for shard in out["shards"])
        self.assertEqual(times, [8, 8])

    def test_every_check_that_runs_is_in_exactly_one_shard(self):
        out = self.report({
            "checks": [
                check("one", ["a"], 1),
                check("two", ["b"], 2),
                check("three", ["c"], 3),
            ],
            "changed": ["a", "b", "c"],
            "shards": 2,
        })
        placed = [name for shard in out["shards"] for name in shard["checks"]]
        self.assertEqual(sorted(placed), ["one", "three", "two"])
        self.assertEqual(len(placed), len(set(placed)))

    def test_more_shards_than_checks_leaves_empty_shards(self):
        out = self.report({
            "checks": [check("only", ["a"], 2)],
            "changed": ["a"],
            "shards": 3,
        })
        self.assertEqual(len(out["shards"]), 3)
        empty = [shard for shard in out["shards"] if shard["checks"] == []]
        self.assertEqual(len(empty), 2)
        self.assertTrue(all(shard["seconds"] == 0 for shard in empty))


if __name__ == "__main__":
    unittest.main()
