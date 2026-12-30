import json
from pathlib import Path
import subprocess
import sys
import unittest

PROGRAM = Path(__file__).resolve().parent / "warm_capacity_plan.py"


def machine(name, state="running", jobs=0, idle_since=None):
    return {"id": name, "state": state, "jobs": jobs, "idle_since": idle_since}


def run(text):
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(PROGRAM)], input=text,
                          capture_output=True, encoding="utf-8", timeout=30)


def plan(machines=(), waiting=0, spend_allowance=10, **more):
    data = dict(now=1000, waiting=waiting, spend_allowance=spend_allowance,
                idle_timeout=600, machines=list(machines), **more)
    done = run(json.dumps(data))
    assert done.returncode == 0, done.stderr
    return json.loads(done.stdout)


class WarmCapacityPlan(unittest.TestCase):
    def test_waiting_jobs_create_the_missing_machines(self):
        out = plan([machine("a", jobs=1)], waiting=2)
        self.assertEqual(out["create"], [{"reason": "waiting job"}] * 2)

    def test_a_starting_machine_prevents_a_second_one(self):
        out = plan([machine("a", "starting")], waiting=1)
        self.assertEqual(out["create"], [])
        self.assertEqual(out["keep"], [{"id": "a", "reason": "waiting job"}])

    def test_no_warm_machine_unless_asked(self):
        self.assertEqual(plan()["create"], [])
        self.assertEqual(plan(warm_target=1)["create"], [{"reason": "warm target"}])

    def test_the_longest_idle_go_and_the_warm_target_stays(self):
        out = plan([machine("new", idle_since=300), machine("old", idle_since=100),
                    machine("fresh", idle_since=900)], warm_target=2)
        self.assertEqual([m["id"] for m in out["retire"]], ["old"])

    def test_the_timeout_must_be_passed(self):
        out = plan([machine("a", idle_since=400), machine("b"), machine("c", idle_since=399)])
        self.assertEqual([m["id"] for m in out["retire"]], ["c"])

    def test_a_busy_machine_stays_and_the_allowance_limits_creation(self):
        out = plan([machine("a", jobs=1, idle_since=1)], waiting=3, warm_target=1,
                   spend_allowance=2)
        self.assertEqual(out["retire"], [])
        self.assertEqual(out["keep"], [{"id": "a", "reason": "busy"}])
        self.assertEqual(len(out["create"]), 2)
        self.assertEqual(out["unfunded"], 2)
        self.assertEqual(plan(waiting=1, spend_allowance=None)["create"], [])

    def test_malformed_input_exits_2_with_nothing_on_stdout(self):
        good = {"now": 1, "waiting": 0, "spend_allowance": 1, "idle_timeout": 1, "machines": []}
        bad = ["", "[]", "{}", "[" * 100000]
        bad += [json.dumps({**good, **change}) for change in (
            {"waiting": -1}, {"waiting": True}, {"waiting": 10 ** 9}, {"now": float("nan")},
            {"machines": [machine("a", "stopped")]},
            {"machines": [machine("a"), machine("a")]},
            {"machines": [machine("a", "starting", jobs=1)]},
            {"now": 1.5, "machines": [machine("a", idle_since=10 ** 400)]})]
        for text in bad:
            with self.subTest(text=text[:80]):
                done = run(text)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertTrue(done.stderr.startswith("warm capacity plan:"), done.stderr)
                self.assertNotIn("Traceback", done.stderr)


if __name__ == "__main__":
    unittest.main()
