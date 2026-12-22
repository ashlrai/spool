"""Exercise corpus growth entirely offline, including changed and unsettled work."""
from pathlib import Path
import json
import tempfile
import unittest
from unittest.mock import Mock

import corpus


class Corpus(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)
        self.stage = self.directory / "original"
        self.module = self.directory / "contract.py"
        self.module.write_text("""
FAMILY = "parity"
TARGETS = {"even": "An even number", "odd": "An odd number"}
def evaluate(case):
    return {"odd" if case[0] % 2 else "even"}
""")
        self.contract = corpus.Contract(self.module)

    def test_only_small_flat_bounded_integers_cross_the_boundary(self):
        self.assertEqual(corpus.proposal(b"[0,2147483647]"), [0, 2147483647])
        self.assertEqual(corpus.proposal(b"[5]" + b" " * 253), [5])
        for raw in (b"[5]" + b" " * 254, b"[]", b"\xff", b"true", b"[false]", b"[-1]",
                    b"[1.0]", b"[1e3]", b"[2147483648]", b'["1"]', b"[null]", b"[[4]]",
                    b"[1] [2]", b"[NaN]", b'{"even": 4}', json.dumps([0]*17).encode()):
            self.assertIsNone(corpus.proposal(raw), raw)

    def test_seed_and_checker_drift_fail_before_work(self):
        for invalid in (None, [[True]], [[1], [1]], [[]], [1], [[-1]]):
            with self.assertRaises(ValueError):
                corpus.prepare(self.stage, self.contract, ["writer"], invalid)
        for results in (({"even"}, {"odd"}), ({"typo"},), (set(), set())):
            self.contract.evaluate = Mock(side_effect=results)
            with self.assertRaises(ValueError):
                corpus.prepare(self.stage, self.contract, ["writer"], [[2]])
        self.assertFalse(self.stage.exists())

    def test_input_and_pin_mutations_abort_collection(self):
        corpus.prepare(self.stage, self.contract, ["writer"], [[1]])
        with self.assertRaises(FileExistsError):
            corpus.prepare(self.stage, self.contract, ["writer"], [])
        for file in [self.stage / "mission-even.json", self.stage / "case-odd.json", self.module]:
            original = file.read_bytes()
            file.write_bytes(original + b" ")
            cmd = Mock()
            with self.assertRaises(ValueError):
                corpus.collect(self.stage, self.contract, cmd)
            cmd.assert_not_called()
            file.write_bytes(original)

    def test_retry_hints_are_operator_defined_and_scoped_by_target(self):
        source = self.module.read_text()
        self.module.write_text(source + 'RETRY = {"even": "Use a multiple of two"}\n')
        files, _ = corpus.layout(corpus.Contract(self.module), ["writer"], [])
        for name in ("even", "odd"):
            hints = json.loads(files[f"mission-{name}.json"])["verify_hints"]
            expected = "Use a multiple of two" if name == "even" else corpus.HINTS["target"]
            self.assertEqual(hints["target"], expected)
        self.module.write_text(source + 'RETRY = {"missing": "invalid target"}\n')
        with self.assertRaises(ValueError):
            corpus.Contract(self.module)

    def test_receipts_and_witnesses_are_both_required(self):
        corpus.prepare(self.stage, self.contract, ["writer"], [[1]])
        job = "find-" + "a"*64
        row = dict(state="duplicate", target=1, status="verified", job=job, campaign="suite")
        plan = dict(id="suite", status="plan", items=[row, dict(state="clean", target=2)])
        key = "case-even.json"
        for edits in ({key: "[1]"}, {key: "2"}, {key: "[2]", "extra": "[4]"}, {}):
            q = Mock(side_effect=[plan, dict(version=1, id=job, edits=edits)])
            with self.assertRaises(ValueError):
                corpus.collect(self.stage, self.contract, q)
        q = Mock(side_effect=[plan, dict(version=1, id=job, edits={key: "[2]"})])
        summary, cases = corpus.collect(self.stage, self.contract, q)
        self.assertEqual(summary["missing"], [])
        self.assertEqual(cases, [[1], [2]])
        self.assertEqual(q.call_args.args, ("patch", job, "--json"))

    def test_recovery_requires_all_attempts_settled(self):
        corpus.prepare(self.stage, self.contract, ["writer"], [[1]])
        dest = self.stage / "recovery"
        job = "find-" + "b"*64
        first = dict(state="duplicate", target=1, campaign="suite", job=job)
        plan = dict(id="suite", status="plan", jobs=1, granted_units=3,
                    items=[first, dict(state="clean", target=2)])
        entry = dict(id=job, status="failed", pending=False)

        def q(command, *args):
            return plan if command == "discover" else dict(unreadable=[], jobs=[entry])

        for state in ("uncertain", "running", "held", "queued", "cancelled", "abandoned", "blocked"):
            first["status"] = state
            with self.assertRaises(ValueError):
                corpus.recover(self.stage, self.contract, q, ["next"])
            self.assertFalse(dest.exists())
        first["status"] = "failed"
        entry["pending"] = True
        with self.assertRaises(ValueError):
            corpus.recover(self.stage, self.contract, q, ["next"])
        entry["pending"] = False
        report = corpus.recover(self.stage, self.contract, q, ["next"])
        with self.assertRaises(FileExistsError):
            corpus.recover(self.stage, self.contract, q, ["other"])
        self.assertEqual(report["budget"], 1)
        self.assertEqual(report["missing"], ["even"])
        self.assertEqual(json.loads((dest / "case-odd.json").read_bytes()), [1])
        profile = json.loads((dest / "profile.json").read_bytes())
        self.assertEqual((profile["budget"], profile["max_jobs"]), (1, 1))

    def test_checked_in_examples_cover_the_contracts(self):
        for suite in ("usage_cases", "team_cases", "edges", "returns"):
            contract = corpus.Contract(Path(__file__).with_name(suite + ".py"))
            examples = json.loads(contract.path.with_suffix(".json").read_bytes())
            self.assertEqual(contract.coverage(examples), set(contract.targets))


class Drive(unittest.TestCase):
    def setUp(self):
        from argparse import Namespace

        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        base = Path(tmp.name)
        path = base / "contract.py"
        path.write_text("""
FAMILY = "flip"
TARGETS = {"odd": "An odd number"}
def evaluate(case):
    return {"odd"} if case[0] % 2 else set()
""")
        self.contract = corpus.Contract(path)
        self.stage = base / "stage"
        self.pool = base / "pool.json"
        self.pool.write_text(json.dumps(dict(
            resources=dict(other=dict(units=1)),
            actions=dict(solo=dict(writer="other")),
        )))
        corpus.prepare(self.stage, self.contract, ["first"], [], units=2)
        self.args = Namespace(pool=self.pool, id="a", backup=["other"], budget=3,
                              wait_seconds=0, submit=True)
        self.pending = False
        self.state = "failed"
        self.calls = []

    def invoke(self, command, *args, campaign):
        job = "find-" + ("a" if campaign == "a" else "b") * 64
        if command == "status":
            return dict(unreadable=[], paused=False, stopping=False,
                        jobs=[dict(id=job, status=self.state, pending=self.pending)])
        if command != "discover" or not args or args[-1] != "--plan":
            raise AssertionError("unexpected dispatch or export")
        self.calls.append(campaign)
        return dict(id=campaign, status="plan", jobs=1, granted_units=2 if campaign == "a" else 1,
                    items=[dict(state="duplicate", target=1, job=job, campaign=campaign,
                                status=self.state)])

    def drive(self):
        return corpus.drive(self.stage, self.contract, self.invoke, self.args)

    def test_held_and_unsettled_work_never_opens_a_child(self):
        for self.state in ["held", "cancelled", "abandoned", "already_passing"]:
            self.assertEqual(self.drive()["status"], "held")
        for self.state in ["running", "blocked", "queued", "paused", "uncertain"]:
            self.assertEqual(self.drive()["status"], "waiting")
        self.state = "failed"
        self.pending = True
        with self.assertRaises(ValueError):
            self.drive()
        self.assertEqual(set(self.calls), {"a"})
        self.assertFalse((self.stage / "recovery").exists())

    def test_second_failure_is_terminal_and_cannot_open_another_pass(self):
        for _ in range(2):
            result = self.drive()
            self.assertEqual(result["status"], "exhausted")
            self.assertEqual(result["prior"], {"odd": "failed"})
        self.assertEqual(set(self.calls), {"a", "a-recovery"})
        self.assertFalse((self.stage / "recovery/recovery").exists())
        self.assertFalse((self.stage / "verified.json").exists())

    def test_changed_child_or_pool_stops_resumption(self):
        self.drive()
        child = self.stage / "recovery/mission-odd.json"
        data = child.read_bytes()
        child.write_bytes(data + b" ")
        with self.assertRaises(ValueError):
            self.drive()
        child.write_bytes(data)
        self.pool.write_bytes(self.pool.read_bytes() + b" ")
        with self.assertRaises(ValueError):
            self.drive()

    def test_backup_must_be_a_distinct_enabled_single_unit_writer(self):
        for args in (dict(units=1, disabled=True), dict(units=2)):
            self.pool.write_text(json.dumps(dict(
                resources=dict(other=args), actions=dict(solo=dict(writer="other")))))
            with self.assertRaises(ValueError):
                self.drive()
        self.assertFalse(self.calls)
        self.assertFalse((self.stage / "drive.json").exists())
