"""Plan GitHub polls against the quota. Made-up input only; no network,
no real account and nothing outside a temporary folder."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


COMMAND = Path(__file__).resolve().with_name("github_poll_budget.py")


def run(data):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder,
            input=data if isinstance(data, str) else json.dumps(data),
            capture_output=True,
            encoding="utf-8",
        )


def target(tid, api="rest", priority=1, last=0, interval=60, etag=None):
    row = {"id": tid, "api": api, "priority": priority,
           "last_poll": last, "interval": interval}
    if etag is not None:
        row["etag"] = etag
    return row


class GithubPollBudgetTests(unittest.TestCase):
    def plan(self, **fields):
        row = {
            "now": 1000,
            "rest": {"remaining": 100, "reset_at": 3600, "reset_allowance": 5000},
            "graphql": {"remaining": 100, "reset_at": 3600, "reset_allowance": 500},
            "reserved": 10,
            "targets": [],
        }
        row.update(fields)
        result = run(row)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_a_target_that_both_apis_can_answer_uses_graphql(self):
        out = self.plan(targets=[target("a", api="both")])
        self.assertEqual(out["polls"], [{"id": "a", "api": "graphql"}])

    def test_both_falls_back_to_rest_when_graphql_is_spent(self):
        out = self.plan(
            graphql={"remaining": 5, "reset_at": 3600, "reset_allowance": 500},
            targets=[target("a", api="both")],
        )
        self.assertEqual(out["polls"], [{"id": "a", "api": "rest"}])

    def test_calls_never_consume_the_reserved_quota(self):
        out = self.plan(
            rest={"remaining": 12, "reset_at": 3600, "reset_allowance": 5000},
            targets=[target("a"), target("b"), target("c")],
        )
        self.assertEqual([poll["id"] for poll in out["polls"]], ["a", "b"])
        self.assertEqual(out["deferred"], [{"id": "c", "reason": "quota"}])

    def test_targets_not_yet_due_are_skipped(self):
        out = self.plan(now=100, targets=[target("a", last=60, interval=60)])
        self.assertEqual(out["polls"], [])
        self.assertEqual(out["deferred"], [])
        self.assertEqual(out["next_poll_at"], 120)

    def test_an_etag_becomes_if_none_match(self):
        out = self.plan(targets=[target("a", etag='W/"x9"')])
        self.assertEqual(out["polls"][0]["headers"], {"If-None-Match": 'W/"x9"'})

    def test_a_graphql_poll_sends_no_etag(self):
        out = self.plan(targets=[target("a", api="graphql", etag="x")])
        self.assertNotIn("headers", out["polls"][0])

    def test_due_targets_order_by_priority_then_overdue_then_id(self):
        out = self.plan(targets=[
            target("c", priority=2, interval=100),
            target("b", priority=9, interval=60),
            target("a", priority=9, interval=60),
            target("z", priority=9, interval=300),
        ])
        self.assertEqual([poll["id"] for poll in out["polls"]],
                         ["a", "b", "z", "c"])

    def test_after_reset_a_pool_spends_the_supplied_allowance(self):
        out = self.plan(
            now=4000,
            rest={"remaining": 0, "reset_at": 3600, "reset_allowance": 5000},
            targets=[target("a"), target("b")],
        )
        self.assertEqual([poll["id"] for poll in out["polls"]], ["a", "b"])

    def test_the_allowance_still_respects_reserved(self):
        out = self.plan(
            now=4000,
            rest={"remaining": 0, "reset_at": 3600, "reset_allowance": 5},
            targets=[target("a")],
        )
        self.assertEqual(out["polls"], [])
        self.assertEqual(out["deferred"], [{"id": "a", "reason": "quota"}])
        self.assertIsNone(out["next_poll_at"])

    def test_next_poll_waits_for_reset_when_quota_is_spent(self):
        out = self.plan(
            rest={"remaining": 5, "reset_at": 3600, "reset_allowance": 5000},
            targets=[target("a")],
        )
        self.assertEqual(out["deferred"], [{"id": "a", "reason": "quota"}])
        self.assertEqual(out["next_poll_at"], 3600)

    def test_next_poll_is_the_earliest_useful_time(self):
        out = self.plan(targets=[
            target("planned", interval=60),
            target("waiting", last=990, interval=120),
        ])
        self.assertEqual([poll["id"] for poll in out["polls"]], ["planned"])
        self.assertEqual(out["next_poll_at"], 1060)

    def test_nothing_to_wait_for_has_no_next_poll(self):
        self.assertIsNone(self.plan()["next_poll_at"])

    def test_a_repeated_target_id_is_polled_once(self):
        out = self.plan(targets=[target("a"), target("a")])
        self.assertEqual(len(out["polls"]), 1)

    def test_malformed_input_fails_with_nothing_on_stdout(self):
        for bad in ("not json", "[]", "{}"):
            result = run(bad)
            self.assertEqual(result.returncode, 2)
            self.assertEqual(result.stdout, "")
            self.assertTrue(result.stderr.strip())

    def test_a_malformed_target_fails_with_nothing_on_stdout(self):
        bad = {"now": 1000, "reserved": 0, "targets": [target("a", api="ftp")],
               "rest": {"remaining": 1, "reset_at": 3600},
               "graphql": {"remaining": 1, "reset_at": 3600}}
        result = run(bad)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertTrue(result.stderr.strip())


if __name__ == "__main__":
    unittest.main()
