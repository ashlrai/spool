"""Made-up outbox rows only. Nothing here talks to a factory."""
import json
import subprocess
import sys
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("cloud_control_outbox.py")


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run(
        [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
        input=text, capture_output=True, text=True, timeout=30)


def event(name, factory, sequence, user="u1", status="pending"):
    return {"id": name, "user_id": user, "factory_id": factory, "sequence": sequence, "status": status}


def ack(factory, sequence, user="u1"):
    return {"user_id": user, "factory_id": factory, "sequence": sequence}


def lease(event_id, owner, expires_at):
    return {"event_id": event_id, "owner": owner, "expires_at": expires_at}


def inbox(events, acked=None, leases=None, now=100):
    return {"now": now, "events": events, "acked": acked or [], "leases": leases or []}


class CloudControlOutbox(unittest.TestCase):
    def read(self, data):
        done = run(data)
        self.assertEqual((done.returncode, done.stderr), (0, ""), done.stderr)
        return json.loads(done.stdout)

    def test_different_factories_can_deliver_in_parallel(self):
        out = self.read(inbox(
            [event("a1", "fa", 1), event("b1", "fb", 1), event("a2", "fa", 2)],
            [ack("fa", 0), ack("fb", 0)],
        ))
        ids = sorted(row["id"] for row in out["selected"])
        self.assertEqual(ids, ["a1", "b1"])
        self.assertEqual(len(out["groups"]), 1)
        self.assertEqual(sorted(row["id"] for row in out["groups"][0]), ["a1", "b1"])
        self.assertEqual(out["gaps"], [])

    def test_a_gap_blocks_later_events_of_the_same_factory(self):
        out = self.read(inbox(
            [event("a1", "fa", 1), event("a3", "fa", 3), event("b1", "fb", 1)],
            [ack("fa", 0), ack("fb", 0)],
        ))
        self.assertEqual([row["id"] for row in out["selected"]], ["a1", "b1"])
        blocked = self.read(inbox(
            [event("a3", "fa", 3), event("b1", "fb", 1)],
            [ack("fa", 1), ack("fb", 0)],
        ))
        self.assertEqual([row["id"] for row in blocked["selected"]], ["b1"])
        self.assertEqual(blocked["gaps"], [{"user_id": "u1", "factory_id": "fa", "expected": 2}])

    def test_an_expired_delivery_lease_retries_the_same_event_id(self):
        out = self.read(inbox(
            [event("a1", "fa", 1)],
            [ack("fa", 0)],
            [lease("a1", "worker-a", 90)],
            now=100,
        ))
        self.assertEqual(out["selected"], [event("a1", "fa", 1)])

    def test_an_active_delivery_lease_prevents_another_delivery(self):
        out = self.read(inbox(
            [event("a1", "fa", 1), event("a2", "fa", 2), event("b1", "fb", 1)],
            [ack("fa", 0), ack("fb", 0)],
            [lease("a1", "worker-a", 150)],
            now=100,
        ))
        self.assertEqual([row["id"] for row in out["selected"]], ["b1"])

    def test_malformed_input_exits_2_and_prints_nothing(self):
        cases = [
            "",
            "planted",
            "[]",
            inbox([event("a1", "fa", 1), {**event("a1", "fa", 1), "status": "held"}]),
            inbox([event("a1", "fa", 1), event("a2", "fa", 1)]),
            {"now": 100, "events": "nope", "acked": [], "leases": []},
        ]
        for data in cases:
            done = run(data)
            self.assertEqual((done.returncode, done.stdout), (2, ""), str(data)[:60])
            self.assertTrue(done.stderr)
            self.assertNotIn("planted", done.stderr)


if __name__ == "__main__":
    unittest.main()
