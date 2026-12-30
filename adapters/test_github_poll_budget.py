"""Plan GitHub polls against REST and GraphQL quota. No network."""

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


def quota(remaining, reset=10_000, reset_allowance=100):
    return {"remaining": remaining, "reset": reset, "reset_allowance": reset_allowance}


def target(ident, api="rest", priority=1, last_poll=0, interval=60, etag=None):
    row = {
        "id": ident,
        "api": api,
        "priority": priority,
        "last_poll": last_poll,
        "interval": interval,
    }
    if etag is not None:
        row["etag"] = etag
    return row


def payload(**fields):
    row = dict(
        now=100,
        rest=quota(20),
        graphql=quota(20),
        reserved=5,
        targets=[target("issues")],
    )
    row.update(fields)
    return row


class GithubPollBudgetTests(unittest.TestCase):
    def plan(self, **fields):
        result = run(payload(**fields))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)

    def test_a_dual_api_target_uses_graphql(self):
        out = self.plan(targets=[target("queue", api="both")])
        self.assertEqual(out["polls"], [{"id": "queue", "api": "graphql"}])
        self.assertEqual(out["deferred"], [])

    def test_calls_never_consume_the_reserved_quota(self):
        out = self.plan(
            rest=quota(6),
            graphql=quota(6),
            reserved=5,
            targets=[
                target("rest-a", api="rest", priority=2),
                target("rest-b", api="rest", priority=1),
                target("gql-a", api="graphql", priority=2),
                target("gql-b", api="graphql", priority=1),
            ],
        )
        self.assertEqual(
            [(row["id"], row["api"]) for row in out["polls"]],
            [("gql-a", "graphql"), ("rest-a", "rest")],
        )
        self.assertEqual(out["deferred"], ["gql-b", "rest-b"])

    def test_targets_not_yet_due_are_skipped(self):
        out = self.plan(
            now=100,
            targets=[
                target("due", last_poll=40, interval=60),
                target("later", last_poll=50, interval=60),
            ],
        )
        self.assertEqual([row["id"] for row in out["polls"]], ["due"])
        self.assertEqual(out["deferred"], [])
        self.assertEqual(out["next_poll_at"], 110)

    def test_an_existing_etag_becomes_if_none_match(self):
        out = self.plan(targets=[target("issues", api="rest", etag='"abc"')])
        self.assertEqual(
            out["polls"],
            [{"id": "issues", "api": "rest", "headers": {"If-None-Match": '"abc"'}}],
        )

    def test_due_targets_order_by_priority_then_overdue_then_id(self):
        out = self.plan(
            rest=quota(20),
            reserved=0,
            targets=[
                target("c", priority=1, last_poll=0, interval=10),
                target("a", priority=2, last_poll=50, interval=10),
                target("b", priority=2, last_poll=0, interval=10),
                target("d", priority=2, last_poll=0, interval=10),
            ],
        )
        self.assertEqual([row["id"] for row in out["polls"]], ["b", "d", "a", "c"])

    def test_after_reset_the_supplied_allowance_is_used(self):
        out = self.plan(
            now=200,
            rest=quota(0, reset=200, reset_allowance=6),
            reserved=5,
            targets=[target("one"), target("two")],
        )
        self.assertEqual([row["id"] for row in out["polls"]], ["one"])
        self.assertEqual(out["deferred"], ["two"])

    def test_malformed_input_exits_2_with_no_stdout(self):
        for raw in ("not json", "{}", '{"now": true}'):
            result = run(raw)
            self.assertEqual(result.returncode, 2, raw)
            self.assertEqual(result.stdout, "")
            self.assertTrue(result.stderr.strip())


if __name__ == "__main__":
    unittest.main()
