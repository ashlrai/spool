"""Plan cloud data cleanup from made-up records. Nothing is deleted."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("cloud_data_retention_plan.py")
NOW = 1_000_000
KEEP = 604800


def volume(identifier):
    return {"id": identifier}


def factory(user="u1", factory_id="f1", status="canceled", stopped_at=NOW - KEEP,
            running=False, hold=False, volumes=None):
    return {
        "user_id": user,
        "factory_id": factory_id,
        "entitlement_status": status,
        "stopped_at": stopped_at,
        "running": running,
        "hold": hold,
        "volumes": [volume("v1")] if volumes is None else volumes,
    }


def checkpoint(identifier="c1", user="u1", factory_id="f1", volume_id="v1"):
    return {"id": identifier, "user_id": user, "factory_id": factory_id,
            "volume_id": volume_id}


def session(identifier="s1", user="u1", expires_at=NOW):
    return {"id": identifier, "user_id": user, "expires_at": expires_at}


def billing(identifier="b1", user="u1", retention_until=NOW + 10):
    return {"id": identifier, "user_id": user, "retention_until": retention_until}


def payload(**changes):
    data = {
        "now": NOW,
        "factories": [factory()],
        "checkpoints": [checkpoint()],
        "sessions": [session()],
        "billing": [billing()],
    }
    data.update(changes)
    return data


def run(text):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(SCRIPT)],
            input=text if isinstance(text, (bytes, bytearray)) else text.encode(),
            capture_output=True,
            cwd=folder,
        )


class CloudDataRetentionPlan(unittest.TestCase):
    def plan(self, data):
        result = run(json.dumps(data))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def assert_invalid(self, text):
        result = run(text)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def removed(self, out, user="u1"):
        for row in out["remove"]:
            if row["user_id"] == user:
                return row
        return {"user_id": user, "volumes": [], "checkpoints": [],
                "sessions": [], "billing": []}

    def reasons(self, out, kind):
        return {item["id"]: item["reason"] for item in out["retained"]
                if item["kind"] == kind}

    def test_a_canceled_factory_volume_is_selected_after_seven_days(self):
        out = self.plan(payload())
        gone = self.removed(out)
        self.assertEqual(gone["volumes"], [{"id": "v1", "factory_id": "f1"}])
        self.assertEqual(gone["checkpoints"],
                         [{"id": "c1", "factory_id": "f1", "volume_id": "v1"}])
        self.assertNotIn("v1", self.reasons(out, "volume"))

    def test_a_canceled_volume_stays_until_the_retention_time(self):
        out = self.plan(payload(factories=[factory(stopped_at=NOW - KEEP + 1)]))
        gone = self.removed(out)
        self.assertEqual(gone["volumes"], [])
        self.assertEqual(gone["checkpoints"], [])
        self.assertEqual(self.reasons(out, "volume")["v1"], "retention")
        self.assertEqual(self.reasons(out, "checkpoint")["c1"], "volume kept")

    def test_the_default_retention_is_seven_days(self):
        early = self.plan(payload(
            factories=[factory(stopped_at=NOW - 604799)],
            checkpoints=[], sessions=[], billing=[]))
        self.assertEqual(self.removed(early)["volumes"], [])
        due = self.plan(payload(
            factories=[factory(stopped_at=NOW - 604800)],
            checkpoints=[], sessions=[], billing=[]))
        self.assertEqual(self.removed(due)["volumes"],
                         [{"id": "v1", "factory_id": "f1"}])

    def test_a_custom_retention_time_is_honored(self):
        out = self.plan(payload(
            volume_retention_seconds=10,
            factories=[factory(stopped_at=NOW - 10)],
            checkpoints=[], sessions=[], billing=[]))
        self.assertEqual(self.removed(out)["volumes"],
                         [{"id": "v1", "factory_id": "f1"}])

    def test_a_reactivated_or_held_factory_keeps_its_data(self):
        active = self.plan(payload(
            factories=[factory(status="active", stopped_at=NOW - KEEP)],
            sessions=[], billing=[]))
        self.assertEqual(self.removed(active)["volumes"], [])
        self.assertEqual(self.removed(active)["checkpoints"], [])
        self.assertEqual(self.reasons(active, "volume")["v1"], "active")
        self.assertEqual(self.reasons(active, "checkpoint")["c1"], "volume kept")

        held = self.plan(payload(
            factories=[factory(hold=True)],
            sessions=[], billing=[]))
        self.assertEqual(self.removed(held)["volumes"], [])
        self.assertEqual(self.removed(held)["checkpoints"], [])
        self.assertEqual(self.reasons(held, "volume")["v1"], "hold")
        self.assertEqual(self.reasons(held, "checkpoint")["c1"], "hold")

    def test_past_due_and_running_factories_keep_volumes_and_checkpoints(self):
        past = self.plan(payload(
            factories=[factory(status="past_due")],
            sessions=[], billing=[]))
        self.assertEqual(self.removed(past)["volumes"], [])
        self.assertEqual(self.reasons(past, "volume")["v1"], "past due")

        busy = self.plan(payload(
            factories=[factory(running=True, stopped_at=None)],
            sessions=[], billing=[]))
        self.assertEqual(self.removed(busy)["volumes"], [])
        self.assertEqual(self.reasons(busy, "volume")["v1"], "running")

    def test_billing_records_remain_until_their_retention_time(self):
        kept = self.plan(payload(
            factories=[], checkpoints=[], sessions=[],
            billing=[billing(retention_until=NOW + 1)]))
        self.assertEqual(self.removed(kept)["billing"], [])
        self.assertEqual(self.reasons(kept, "billing")["b1"], "billing retention")

        due = self.plan(payload(
            factories=[], checkpoints=[], sessions=[],
            billing=[billing(retention_until=NOW)]))
        self.assertEqual(self.removed(due)["billing"], [{"id": "b1"}])
        self.assertNotIn("b1", self.reasons(due, "billing"))

    def test_only_expired_sessions_are_selected(self):
        out = self.plan(payload(
            factories=[], checkpoints=[], billing=[],
            sessions=[session("old", expires_at=NOW),
                      session("live", expires_at=NOW + 1)]))
        self.assertEqual(self.removed(out)["sessions"], [{"id": "old"}])
        self.assertEqual(self.reasons(out, "session")["live"], "not expired")
        self.assertNotIn("old", self.reasons(out, "session"))

    def test_removal_lists_are_grouped_by_user(self):
        out = self.plan(payload(
            factories=[
                factory(user="u2", factory_id="f2", volumes=[volume("v2")]),
                factory(user="u1", factory_id="f1", volumes=[volume("v1")]),
            ],
            checkpoints=[
                checkpoint("c2", user="u2", factory_id="f2", volume_id="v2"),
                checkpoint("c1", user="u1", factory_id="f1", volume_id="v1"),
            ],
            sessions=[session("s2", user="u2"), session("s1", user="u1")],
            billing=[billing("b2", user="u2", retention_until=NOW),
                     billing("b1", user="u1", retention_until=NOW)],
        ))
        self.assertEqual([row["user_id"] for row in out["remove"]], ["u1", "u2"])
        self.assertEqual(self.removed(out, "u1")["volumes"],
                         [{"id": "v1", "factory_id": "f1"}])
        self.assertEqual(self.removed(out, "u2")["sessions"], [{"id": "s2"}])
        self.assertEqual(self.removed(out, "u2")["billing"], [{"id": "b2"}])

    def test_a_checkpoint_is_removed_only_with_its_volume(self):
        out = self.plan(payload(
            factories=[
                factory(factory_id="gone", volumes=[volume("v1")]),
                factory(factory_id="stay", status="active",
                        volumes=[volume("keep")]),
            ],
            checkpoints=[checkpoint("c1", factory_id="gone", volume_id="v1"),
                         checkpoint("c-keep", factory_id="stay",
                                    volume_id="keep")],
            sessions=[], billing=[]))
        self.assertEqual(self.removed(out)["checkpoints"],
                         [{"id": "c1", "factory_id": "gone", "volume_id": "v1"}])
        self.assertEqual(self.reasons(out, "checkpoint")["c-keep"], "volume kept")

    def test_malformed_input_exits_with_code_2_and_no_stdout(self):
        self.assert_invalid("not json")
        self.assert_invalid("{}")
        self.assert_invalid(json.dumps(payload(now="soon")))
        self.assert_invalid(json.dumps(payload(factories="x")))
        self.assert_invalid(json.dumps(payload(
            factories=[factory(), factory()])))
        self.assert_invalid(json.dumps(payload(
            factories=[factory(status="unknown")])))
        self.assert_invalid(b"\xff")


if __name__ == "__main__":
    unittest.main()
