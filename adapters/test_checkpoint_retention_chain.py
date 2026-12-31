"""Exercise the checkpoint retention planner in an empty working directory."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("checkpoint_retention_chain.py")


def request(**changes):
    return dict({"now": 1000, "keep": 1, "factories": [], "checkpoints": []},
                **changes)


def point(ident, user="u1", factory="f1", parent=None, created=0,
          confirmed=True, size=1):
    return dict(id=ident, user=user, factory=factory, parent=parent,
                created=created, confirmed=confirmed, size=size)


def factories(*owners):
    return [dict(user=user, factory=factory) for user, factory in owners]


class CheckpointRetentionChain(unittest.TestCase):
    def invoke(self, data):
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-B", str(PROGRAM)],
                input=data, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def output(self, data):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def entry(self, data, user="u1", factory="f1"):
        for entry in self.output(data)["factories"]:
            if entry["user"] == user and entry["factory"] == factory:
                return entry
        self.fail(f"no entry for {user}/{factory}")

    def assert_rejected(self, data, reason):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertIn(reason, result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def test_kept_delta_retains_its_full_parent_chain(self):
        data = request(
            factories=factories(("u1", "f1")),
            checkpoints=[point("c0", created=1, size=10),
                         point("c1", created=2, size=20),
                         point("c2", parent="c1", created=3, size=30),
                         point("c3", parent="c2", created=4, size=40)],
        )
        self.assertEqual(self.entry(data), {
            "user": "u1", "factory": "f1",
            "kept": ["c1", "c2", "c3"], "delete": ["c0"], "saved_bytes": 10,
        })

    def test_older_independent_checkpoints_are_proposed_for_deletion(self):
        data = request(
            keep=2, factories=factories(("u1", "f1")),
            checkpoints=[point("c1", created=1, size=10),
                         point("c2", created=2, size=20),
                         point("c3", created=3, size=30),
                         point("c4", created=4, size=40)],
        )
        self.assertEqual(self.entry(data), {
            "user": "u1", "factory": "f1",
            "kept": ["c3", "c4"], "delete": ["c1", "c2"], "saved_bytes": 30,
        })

    def test_time_ties_between_confirmed_checkpoints_break_by_id(self):
        data = request(
            keep=1, factories=factories(("u1", "f1")),
            checkpoints=[point("c9", created=5), point("c8", created=5)],
        )
        self.assertEqual(self.entry(data)["kept"], ["c9"])
        self.assertEqual(self.entry(data)["delete"], ["c8"])

    def test_broken_chain_prevents_deletion_for_that_factory_only(self):
        data = request(
            factories=factories(("u1", "bad"), ("u1", "good")),
            checkpoints=[point("b0", factory="bad", created=1, size=10),
                         point("b1", factory="bad", parent="gone",
                               created=2, size=20),
                         point("g0", factory="good", created=1, size=10),
                         point("g1", factory="good", created=2, size=20)],
        )
        broken = self.entry(data, factory="bad")
        self.assertEqual(broken["delete"], [])
        self.assertEqual(broken["saved_bytes"], 0)
        self.assertIn('missing parent "gone"', broken["problem"])
        self.assertEqual(broken["kept"], ["b0", "b1"])
        self.assertEqual(self.entry(data, factory="good")["delete"], ["g0"])

    def test_cycle_and_cross_factory_parents_report_the_factory(self):
        data = request(
            factories=factories(("u1", "cyclic"), ("u2", "across"),
                                ("u2", "foreign")),
            checkpoints=[point("s1", factory="cyclic", parent="s2",
                               created=1),
                         point("s2", factory="cyclic", parent="s1",
                               created=2),
                         point("x1", user="u2", factory="across",
                               parent="held", created=1),
                         point("held", user="u2", factory="foreign",
                               created=1)],
        )
        cyclic = self.entry(data, user="u1", factory="cyclic")
        self.assertEqual(cyclic["delete"], [])
        self.assertIn("cycle", cyclic["problem"])
        across = self.entry(data, user="u2", factory="across")
        self.assertEqual(across["delete"], [])
        self.assertIn("another factory", across["problem"])
        foreign = self.entry(data, user="u2", factory="foreign")
        self.assertEqual(foreign, {"user": "u2", "factory": "foreign",
                                   "kept": ["held"], "delete": [],
                                   "saved_bytes": 0})

    def test_identical_factory_ids_under_different_users_stay_separate(self):
        data = request(
            factories=factories(("u1", "f"), ("u2", "f")),
            checkpoints=[point("a1", user="u1", factory="f", created=1),
                         point("a2", user="u1", factory="f", created=2),
                         point("b1", user="u2", factory="f", created=3)],
        )
        self.assertEqual(self.entry(data, user="u1", factory="f"), {
            "user": "u1", "factory": "f",
            "kept": ["a2"], "delete": ["a1"], "saved_bytes": 1,
        })
        self.assertEqual(self.entry(data, user="u2", factory="f"), {
            "user": "u2", "factory": "f",
            "kept": ["b1"], "delete": [], "saved_bytes": 0,
        })

    def test_unconfirmed_checkpoints_newer_than_latest_confirmed_stay(self):
        data = request(
            keep=1, factories=factories(("u1", "f1")),
            checkpoints=[point("old", created=1, size=5),
                         point("tip", created=4, size=5),
                         point("stale", created=2, confirmed=False, size=5),
                         point("dangling", created=0, size=5),
                         point("fresh", parent="dangling", created=5,
                               confirmed=False, size=5)],
        )
        self.assertEqual(self.entry(data), {
            "user": "u1", "factory": "f1",
            "kept": ["dangling", "fresh", "tip"],
            "delete": ["old", "stale"], "saved_bytes": 10,
        })

    def test_unconfirmed_is_all_there_is_then_nothing_is_deleted(self):
        data = request(
            factories=factories(("u1", "f1")),
            checkpoints=[point("n1", created=1, confirmed=False, size=3),
                         point("n2", created=2, confirmed=False, size=4)],
        )
        self.assertEqual(self.entry(data), {
            "user": "u1", "factory": "f1",
            "kept": ["n1", "n2"], "delete": [], "saved_bytes": 0,
        })

    def test_keep_zero_keeps_only_unconfirmed_newer_than_latest_confirmed(self):
        data = request(
            keep=0, factories=factories(("u1", "f1")),
            checkpoints=[point("c1", created=1, size=7),
                         point("c2", created=2, size=7),
                         point("n1", created=3, confirmed=False, size=7)],
        )
        self.assertEqual(self.entry(data), {
            "user": "u1", "factory": "f1",
            "kept": ["n1"], "delete": ["c1", "c2"], "saved_bytes": 14,
        })

    def test_factories_without_checkpoints_and_empty_input(self):
        self.assertEqual(self.output(request()), {"factories": []})
        data = request(factories=factories(("u1", "f1")))
        self.assertEqual(self.entry(data), {
            "user": "u1", "factory": "f1",
            "kept": [], "delete": [], "saved_bytes": 0,
        })

    def test_malformed_input_writes_only_an_error(self):
        for data in (b"{", b"\xff", b"[]", b"{}", b"null",
                     json.dumps(request()).encode() + b"{}"):
            with self.subTest(data=data):
                self.assert_rejected(data, b"checkpoint retention chain")
        repeated = b'{"now": 5, "now": 6, ' + json.dumps(request()).encode()[1:]
        self.assert_rejected(repeated, b"twice")

    def test_bad_records_cannot_produce_a_partial_plan(self):
        good = point("c1", created=1)
        for field, value, reason in [
            ("now", "soon", b"now"),
            ("now", -1, b"now"),
            ("keep", True, b"keep"),
            ("keep", -1, b"keep"),
            ("keep", 1.5, b"keep"),
            ("factories", {}, b"factories"),
            ("factories", [dict(user="u1", factory="f1")] * 2, b"repeats"),
            ("factories", [dict(user="u1")], b"factories[0]"),
            ("factories", [dict(user=" ", factory="f1")], b"user"),
            ("checkpoints", {}, b"checkpoints"),
            ("checkpoints", [good, good], b"repeats"),
            ("checkpoints", [dict(good, id=" ")], b"checkpoints[0].id"),
            ("checkpoints", [dict(good, id="\ud800")],
             b"checkpoint retention chain"),
            ("checkpoints", [dict(good, factory="other")], b"not listed"),
            ("checkpoints", [dict(good, parent=" ")], b"parent"),
            ("checkpoints", [dict(good, parent=7)], b"parent"),
            ("checkpoints", [dict(good, created=1001)], b"future"),
            ("checkpoints", [dict(good, created=float("nan"))], b"created"),
            ("checkpoints", [dict(good, confirmed="yes")], b"confirmed"),
            ("checkpoints", [dict(good, size=-1)], b"size"),
            ("checkpoints", [dict(good, extra=1)], b"checkpoints[0]"),
        ]:
            with self.subTest(field=field, value=value):
                data = request(factories=factories(("u1", "f1")),
                               checkpoints=[good])
                data[field] = value
                self.assert_rejected(data, reason)


if __name__ == "__main__":
    unittest.main()
