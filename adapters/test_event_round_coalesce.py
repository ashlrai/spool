"""Factories, users and events here are made up."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

COMMAND = Path(__file__).resolve().with_name("event_round_coalesce.py")
NOW = 100_000


def run(data):
    text = data if isinstance(data, str) else json.dumps(data)
    return subprocess.run(
        [sys.executable, "-I", "-S", "-B", str(COMMAND)],
        input=text, capture_output=True, encoding="utf-8",
    )


def event(id, user="u-ada", factory="factory-1", kind="new_issue", subject="spool#7", ago=0):
    return {
        "id": id, "user": user, "factory": factory, "kind": kind,
        "subject": subject, "received_at": NOW - ago,
    }


def payload(*events, **over):
    data = {
        "now": NOW, "debounce_seconds": 20, "max_wait_seconds": 600,
        "running": [], "processed": {}, "events": list(events),
    }
    data.update(over)
    return data


class EventRoundCoalesceTests(unittest.TestCase):
    def plan(self, *events, **over):
        done = run(payload(*events, **over))
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        return json.loads(done.stdout)

    def test_a_burst_for_one_factory_becomes_one_round(self):
        found = self.plan(
            event("e1", ago=100),
            event("e2", ago=80, kind="failed_check", subject="build"),
            event("e3", ago=60, kind="failed_check", subject="build"),
            event("e4", ago=40, kind="computer_returned", subject="mac-1"),
            event("e5", ago=30),
        )
        self.assertEqual(len(found["rounds"]), 1)
        round_ = found["rounds"][0]
        self.assertEqual((round_["user"], round_["factory"]), ("u-ada", "factory-1"))
        # Only the latest event of each kind and subject stands; every id is covered.
        self.assertEqual(
            [row["id"] for row in round_["events"]], ["e3", "e4", "e5"])
        self.assertEqual(round_["event_ids"], ["e1", "e2", "e3", "e4", "e5"])
        # The newest event turned debounce_seconds old ten seconds ago.
        self.assertEqual(round_["at"], NOW - 30 + 20)
        self.assertEqual(found["deferred"], [])
        self.assertIsNone(found["wake_at"])

    def test_duplicate_event_ids_are_ignored(self):
        found = self.plan(event("e1", ago=100), event("e1", ago=50))
        self.assertEqual(len(found["rounds"]), 1)
        self.assertEqual(found["rounds"][0]["event_ids"], ["e1"])
        self.assertEqual(found["rounds"][0]["events"][0]["received_at"], NOW - 100)
        # An id a round already took is dropped for every user of that factory.
        found = self.plan(
            event("e1", ago=100), event("e1", user="u-bo", ago=90),
            processed={"factory-1": ["e1"]},
        )
        self.assertEqual(found, {"rounds": [], "deferred": [], "wake_at": None})

    def test_a_steady_stream_still_runs_after_the_maximum_wait(self):
        # The newest event is too fresh for debounce, but the oldest waited 700.
        found = self.plan(event("e1", ago=700), event("e2", ago=300), event("e3", ago=5))
        self.assertEqual(len(found["rounds"]), 1)
        self.assertEqual(found["rounds"][0]["at"], NOW - 700 + 600)
        self.assertEqual(found["rounds"][0]["event_ids"], ["e1", "e2", "e3"])

    def test_a_fresh_burst_waits_for_the_debounce(self):
        found = self.plan(event("e1", ago=10))
        self.assertEqual(found["rounds"], [])
        self.assertEqual(found["deferred"], [])
        self.assertEqual(found["wake_at"], NOW - 10 + 20)
        # The maximum wait bounds even a stream that never goes quiet.
        found = self.plan(event("e1", ago=595), event("e2", ago=1))
        self.assertEqual(found["wake_at"], NOW - 595 + 600)

    def test_a_job_finished_schedules_immediately(self):
        found = self.plan(
            event("e1", ago=1, kind="job_finished", subject="job-9"),
            event("e2", ago=0),
        )
        self.assertEqual(len(found["rounds"]), 1)
        self.assertEqual(found["rounds"][0]["at"], NOW - 1)

    def test_events_from_different_users_never_combine(self):
        found = self.plan(event("e1", ago=100), event("e2", user="u-bo", ago=90))
        self.assertEqual(len(found["rounds"]), 2)
        by_user = {row["user"]: row for row in found["rounds"]}
        self.assertEqual(set(by_user), {"u-ada", "u-bo"})
        self.assertEqual(by_user["u-ada"]["event_ids"], ["e1"])
        self.assertEqual(by_user["u-bo"]["event_ids"], ["e2"])

    def test_a_running_factory_defers_to_one_follow_up_round(self):
        found = self.plan(
            event("e1", ago=100), event("e2", user="u-bo", ago=90),
            event("e3", factory="factory-2", ago=80),
            running=["factory-1"],
        )
        self.assertEqual(len(found["rounds"]), 1)
        self.assertEqual(found["rounds"][0]["factory"], "factory-2")
        self.assertEqual(len(found["deferred"]), 2)
        by_user = {row["user"]: row for row in found["deferred"]}
        self.assertEqual(set(by_user), {"u-ada", "u-bo"})
        self.assertEqual(by_user["u-ada"]["event_ids"], ["e1"])
        self.assertIsNone(found["wake_at"])

    def test_rounds_are_ordered_by_time_then_factory(self):
        found = self.plan(
            event("e1", factory="f-b", ago=100),
            event("e2", factory="f-a", ago=50),
            event("e3", factory="f-c", ago=100),
        )
        # e1 and e3 are due at NOW - 80, e2 at NOW - 30; ties go by factory.
        self.assertEqual(
            [row["factory"] for row in found["rounds"]], ["f-b", "f-c", "f-a"])

    def test_no_events_mean_no_rounds_and_no_wake(self):
        self.assertEqual(
            self.plan(), {"rounds": [], "deferred": [], "wake_at": None})

    def test_malformed_input_exits_2_with_no_output(self):
        good = payload(event("e1", ago=100))
        bad = [
            "", "[]", "{", "soon", json.dumps(good)[:-3],
            json.dumps(good).replace(str(NOW), "NaN", 1),
            json.dumps(good).replace(str(NOW), "1e999", 1),
            json.dumps(good).replace('"now"', '"now"', 1).replace(
                '"now": ' + str(NOW), '"now": ' + str(NOW) + ', "now": 5'),
            {key: value for key, value in good.items() if key != "now"},
            {**good, "now": True}, {**good, "now": "soon"}, {**good, "now": -1},
            {**good, "debounce_seconds": -1}, {**good, "debounce_seconds": True},
            {**good, "max_wait_seconds": "600"},
            {**good, "events": {}}, {**good, "events": [7]},
            {**good, "events": [event("e1", ago=-1)]},
            {**good, "events": [{**event("e1"), "kind": "ping"}]},
            {**good, "events": [{key: value for key, value in event("e1").items() if key != "id"}]},
            {**good, "events": [{**event("e1"), "id": ""}]},
            {**good, "events": [{**event("e1"), "subject": None}]},
            {**good, "running": "factory-1"}, {**good, "running": [7]},
            {**good, "running": ["f-1", "f-1"]},
            {**good, "processed": ["e1"]}, {**good, "processed": {"f-1": [1]}},
        ]
        for data in bad:
            with self.subTest(data=str(data)[:80]):
                done = run(data)
                self.assertEqual(done.returncode, 2)
                self.assertEqual(done.stdout, "")
                self.assertNotEqual(done.stderr, "")


if __name__ == "__main__":
    unittest.main()
