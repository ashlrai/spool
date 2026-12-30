"""Plan the drain of lent computers through the JSON command."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("byo_drain_plan.py")


def job(name, user_id="u1", remaining=30, checkpoint=None):
    return {
        "id": name,
        "user_id": user_id,
        "estimated_remaining_seconds": remaining,
        "last_confirmed_checkpoint": checkpoint,
    }


def computer(name="mac", user_id="u1", offered_until=2000, paused=False,
             disconnected=False, jobs=None):
    return {
        "user_id": user_id,
        "id": name,
        "offered_until": offered_until,
        "paused": paused,
        "disconnected": disconnected,
        "jobs": [] if jobs is None else list(jobs),
    }


def request(computers, now=1000, grace=100):
    return {
        "now": now,
        "checkpoint_grace_seconds": grace,
        "computers": computers,
    }


def run(data):
    raw = data if isinstance(data, (str, bytes)) else json.dumps(data)
    if isinstance(raw, str):
        raw = raw.encode()
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder,
            input=raw,
            capture_output=True,
            timeout=10,
        )


class ByoDrainPlanTests(unittest.TestCase):
    def plan(self, computers, now=1000, grace=100):
        result = run(request(computers, now=now, grace=grace))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def by_id(self, rows):
        return {row["id"]: row for row in rows}

    def test_a_computer_near_the_end_of_its_offered_time_receives_no_new_jobs(self):
        far = self.plan([computer(offered_until=2000)], now=1800, grace=100)
        self.assertTrue(self.by_id(far["computers"])["mac"]["accept_jobs"])
        near = self.plan([computer(offered_until=2000)], now=1900, grace=100)
        row = self.by_id(near["computers"])["mac"]
        self.assertFalse(row["accept_jobs"])
        self.assertFalse(row["release"])

    def test_a_short_job_may_finish_before_the_end(self):
        out = self.plan(
            [computer(offered_until=2000, jobs=[job("short", remaining=40)])],
            now=1900,
            grace=100,
        )
        self.assertEqual(self.by_id(out["jobs"])["short"]["action"], "finish")
        self.assertFalse(self.by_id(out["computers"])["mac"]["release"])

    def test_only_confirmed_checkpoints_allow_reassignment(self):
        waiting = self.plan(
            [computer(offered_until=2000, jobs=[job("long", remaining=400)])],
            now=1950,
            grace=100,
        )
        self.assertEqual(self.by_id(waiting["jobs"])["long"]["action"], "checkpoint")
        stale = self.plan(
            [computer(offered_until=2000,
                      jobs=[job("long", remaining=400, checkpoint=1800)])],
            now=1950,
            grace=100,
        )
        self.assertEqual(self.by_id(stale["jobs"])["long"]["action"], "checkpoint")
        ready = self.plan(
            [computer(offered_until=2000,
                      jobs=[job("long", remaining=400, checkpoint=1910)])],
            now=1950,
            grace=100,
        )
        moved = self.by_id(ready["jobs"])["long"]
        self.assertEqual(moved["action"], "reassign")
        self.assertEqual(moved["id"], "long")
        self.assertEqual(moved["user_id"], "u1")
        self.assertEqual(
            moved["options"],
            [{"compute": "user_pool"}, {"compute": "spool"}],
        )

    def test_an_owner_disconnect_drains_immediately(self):
        out = self.plan(
            [computer(offered_until=5000, disconnected=True,
                      jobs=[job("short", remaining=10)])],
            now=1000,
            grace=100,
        )
        row = self.by_id(out["computers"])["mac"]
        self.assertFalse(row["accept_jobs"])
        self.assertEqual(self.by_id(out["jobs"])["short"]["action"], "checkpoint")

    def test_a_paused_computer_stops_new_jobs_and_may_finish_a_short_one(self):
        out = self.plan(
            [computer(offered_until=5000, paused=True,
                      jobs=[job("short", remaining=10)])],
            now=1000,
            grace=100,
        )
        self.assertFalse(self.by_id(out["computers"])["mac"]["accept_jobs"])
        self.assertEqual(self.by_id(out["jobs"])["short"]["action"], "finish")

    def test_release_waits_until_no_running_jobs_remain(self):
        busy = self.plan(
            [computer(offered_until=1000, jobs=[job("short", remaining=1)])],
            now=1000,
            grace=100,
        )
        self.assertFalse(self.by_id(busy["computers"])["mac"]["release"])
        idle = self.plan([computer(offered_until=1000, disconnected=True)], now=1000)
        self.assertTrue(self.by_id(idle["computers"])["mac"]["release"])

    def test_malformed_input_exits_2_with_no_stdout(self):
        good = request([computer()])
        bad = ["", "[]", "{", json.dumps({**good, "now": "soon"})]
        bad.append(json.dumps({**good, "computers": [computer(jobs=[job("a"), job("a")])]}))
        for text in bad:
            with self.subTest(text=text[:40]):
                result = run(text)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertTrue(result.stderr.strip())


if __name__ == "__main__":
    unittest.main()
