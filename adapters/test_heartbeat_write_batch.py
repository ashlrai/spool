"""Ask the command which made-up heartbeats go to the database now."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

COMMAND = Path(__file__).resolve().with_name("heartbeat_write_batch.py")
NOW = 1000


def key(host="mac", factory="f1", user="ann"):
    return {"user": user, "factory": factory, "host": host}


def beat(at, epoch=3, **who):
    return {**key(**who), "epoch": epoch, "received_at": at}


def waits(at, since=None, **who):
    return {**beat(at, **who), "waiting_since": at if since is None else since}


def stored(at, **who):
    return {**key(**who), "received_at": at}


def lease(epoch=3, factory="f1", user="ann"):
    return {"user": user, "factory": factory, "epoch": epoch}


class HeartbeatWriteBatch(unittest.TestCase):
    def invoke(self, raw):
        with tempfile.TemporaryDirectory() as folder:
            return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)],
                                  input=raw, capture_output=True, cwd=folder, timeout=10)

    def plan(self, pending, before=(), leases=None, delay=10, rows=100):
        data = {"now": NOW, "max_delay_seconds": delay, "max_rows": rows, "pending": pending,
                "stored": list(before), "leases": [lease()] if leases is None else leases}
        done = self.invoke(json.dumps(data).encode())
        self.assertEqual((done.returncode, done.stderr), (0, b""))
        found = json.loads(done.stdout)
        # Each heartbeat ends up in one place, and only once.
        rows = [*sum(found["transactions"], []), *found["deferred"]]
        counts = [row[why] for row in found["factories"] for why in ("rejected", "discarded", "replaced")]
        self.assertEqual(len(rows) + sum(counts), len(pending), found)
        return found

    def count(self, found):
        row, = found["factories"]
        return row["rejected"], row["discarded"], row["replaced"]

    def test_repeated_heartbeats_of_a_host_become_one_write_of_the_latest(self):
        # In any order. The first one has waited for long enough.
        found = self.plan([beat(995), beat(990), beat(1000), beat(998)], [stored(985)])
        self.assertEqual(found["transactions"], [[beat(1000)]])
        self.assertEqual(found["deferred"], [])
        self.assertEqual(self.count(found), (0, 0, 3))
        # The same time twice is still one row.
        self.assertEqual(self.plan([beat(990), beat(990)], [stored(985)])["transactions"], [[beat(990)]])

    def test_a_heartbeat_waits_until_the_oldest_one_is_overdue(self):
        found = self.plan([beat(991), beat(996)], [stored(986)])
        self.assertEqual((found["transactions"], found["deferred"]), ([], [waits(996, 991)]))
        # Whoever keeps only that row still knows when the host began to wait.
        found = self.plan([*found["deferred"], beat(1000)], [stored(986)], delay=9)
        self.assertEqual((found["transactions"], found["deferred"]), ([[beat(1000)]], []))
        found = self.plan([beat(990), beat(996)], [stored(986)])
        self.assertEqual((found["transactions"], found["deferred"]), ([[beat(996)]], []))
        # Those that do not count cannot make one overdue.
        found = self.plan([beat(980), beat(989, epoch=2), beat(996)], [stored(986)])
        self.assertEqual((found["transactions"], found["deferred"]), ([], [waits(996)]))
        self.assertEqual(self.count(found), (1, 1, 0))

    def test_the_first_heartbeat_of_a_host_is_written_at_once(self):
        found = self.plan([beat(1000), beat(1000, host="cloud")], [stored(995)])
        self.assertEqual(found["transactions"], [[beat(1000, host="cloud")]])
        self.assertEqual(found["deferred"], [waits(1000)])

    def test_only_the_epoch_of_the_lease_counts(self):
        pending = [beat(1000, epoch=2), beat(999, epoch=4), beat(998), beat(1000, factory="f2")]
        found = self.plan(pending)
        self.assertEqual(found["transactions"], [[beat(998)]])
        self.assertEqual(found["factories"], [
            {"user": "ann", "factory": "f1", "rejected": 2, "discarded": 0, "replaced": 0},
            # Nobody holds a lease there.
            {"user": "ann", "factory": "f2", "rejected": 1, "discarded": 0, "replaced": 0}])
        self.assertNotIn("lease", json.dumps(found))

    def test_what_is_not_newer_than_the_stored_one_is_dropped(self):
        found = self.plan([beat(980), beat(985)], [stored(985)])
        self.assertEqual((found["transactions"], found["deferred"], self.count(found)), ([], [], (0, 2, 0)))

    def test_one_factory_id_of_two_users_stays_two(self):
        leases = [lease(3), lease(8, user="bob")]
        pending = [beat(999), beat(1000, epoch=8, user="bob"), beat(1000, user="bob")]
        found = self.plan(pending, leases=leases)
        self.assertEqual(found["transactions"], [[beat(999), beat(1000, epoch=8, user="bob")]])
        self.assertEqual([(row["user"], row["rejected"]) for row in found["factories"]], [("ann", 0), ("bob", 1)])

    def test_a_full_transaction_goes_and_the_oldest_go_first(self):
        hosts = "abcde"
        before = [stored(900, host=host) for host in hosts]
        late = [beat(995 + at, host=host) for at, host in enumerate(hosts)]
        found = self.plan(late[::-1], before, rows=2)
        self.assertEqual(found["transactions"], [late[:2], late[2:4]])
        self.assertEqual(found["deferred"], [waits(999, host="e")])
        # What is overdue goes also when it does not fill one, and takes nothing along.
        found = self.plan([beat(980, host="e"), *late[:3]], before, rows=3)
        self.assertEqual(found["transactions"], [[beat(980, host="e"), *late[:2]]])
        self.assertEqual(found["deferred"], [waits(997, host="c")])
        found = self.plan([beat(980, host="e"), late[0]], before, rows=3)
        self.assertEqual((found["transactions"], found["deferred"]), ([[beat(980, host="e")]], [waits(995, host="a")]))

    def test_malformed_input_says_so_and_prints_nothing_else(self):
        good = {"now": NOW, "max_delay_seconds": 10, "max_rows": 5, "pending": [beat(999)],
                "stored": [stored(990)], "leases": [lease()]}
        self.assertEqual(self.invoke(json.dumps(good).encode()).returncode, 0)
        cases = [b"", b"\xff", b"[]", b'{"now": Infinity}', b"[" * 100_000]
        for change in (
            {"now": None}, {"now": True}, {"max_delay_seconds": -1}, {"max_rows": 0}, {"max_rows": 1.5},
            {"pending": None}, {"pending": [beat(NOW + 1)]}, {"pending": [beat(1, epoch=-1)]},
            {"pending": [beat(1, epoch=True)]}, {"pending": [beat(1, host="")]}, {"pending": [stored(1)]},
            {"pending": [waits(998, 999)]}, {"pending": [waits(998, "now")]},
            {"stored": [stored(1), stored(2)]}, {"stored": {}}, {"leases": [lease(1), lease(2)]},
            {"leases": [{"user": "ann", "factory": "f1"}]},
        ):
            cases.append(json.dumps({**good, **change}).encode())
        for raw in cases:
            with self.subTest(raw=raw[:120]):
                done = self.invoke(raw)
                self.assertEqual((done.returncode, done.stdout), (2, b""))
                self.assertTrue(done.stderr.startswith(b"Invalid input: "), done.stderr)
                self.assertEqual(done.stderr.count(b"\n"), 1)


if __name__ == "__main__":
    unittest.main()
