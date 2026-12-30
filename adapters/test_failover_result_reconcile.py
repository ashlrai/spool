import json
from pathlib import Path
import subprocess
import sys
import unittest

PROGRAM = Path(__file__).resolve().parent / "failover_result_reconcile.py"


def attempt(name, epoch=1, status="verified", job="j"):
    return {"id": name, "job_id": job, "epoch": epoch, "status": status}


def result(name, attempt_id="a", epoch=1, job="j"):
    return {"result_id": name, "job_id": job, "attempt_id": attempt_id, "epoch": epoch}


def run(text):
    return subprocess.run([sys.executable, "-I", "-S", "-B", str(PROGRAM)], input=text,
                          capture_output=True, encoding="utf-8", timeout=30)


def reconcile(results, attempts=None, pulls=(), accepted=None):
    done = run(json.dumps({
        "epoch": 2, "jobs": [{"id": "j", "accepted_result_id": accepted}],
        "attempts": attempts or [attempt("a")], "pull_requests": list(pulls), "results": results}))
    assert done.returncode == 0, done.stderr
    return json.loads(done.stdout)


def reasons(report):
    return [(row["result_id"], row["reason"]) for row in report["discarded"]]


class FailoverResultReconcile(unittest.TestCase):
    def test_an_existing_pull_request_prevents_a_second_one(self):
        pulls = [{"id": "3", "job_id": "j", "state": "closed"},
                 {"id": "7", "job_id": "j", "state": "open"}]
        self.assertEqual(reconcile([result("r")], pulls=pulls)["actions"], [
            {"action": "record_pull_request", "job_id": "j", "result_id": "r",
             "pull_request_id": "7"}])
        self.assertEqual(reconcile([result("r")], pulls=pulls[:1])["actions"][0]["action"],
                         "open_pull_request")

    def test_two_late_results_give_one_acceptance_from_the_newest_epoch(self):
        report = reconcile([result("r1"), result("r2", "b", 2)],
                           [attempt("a"), attempt("b", 2)])
        self.assertEqual([row["result_id"] for row in report["actions"]], ["r2"])
        self.assertEqual(reasons(report), [("r1", "another result chosen")])

    def test_unverified_and_future_results_are_not_accepted(self):
        report = reconcile([result("r1"), result("r2", "b", 3)],
                           [attempt("a", status="failed"), attempt("b", 3)])
        self.assertEqual(report["actions"], [])
        self.assertEqual(reasons(report), [("r1", "not verified"), ("r2", "future epoch")])

    def test_repeated_and_mismatched_results_bring_no_new_action(self):
        report = reconcile(
            [result("old"), result("x", "none"), result("y", epoch=2), result("z", job="k"),
             result("w", "other"), result("late")],
            [attempt("a"), attempt("other", job="k")], accepted="old")
        self.assertEqual(report["actions"], [])
        self.assertEqual(reasons(report), [
            ("old", "duplicate"), ("x", "unknown attempt"), ("y", "wrong epoch"),
            ("z", "unknown job"), ("w", "attempt of another job"),
            ("late", "job already has a result")])
        twice = reconcile([result("r"), result("r")])
        self.assertEqual(len(twice["actions"]), 1)
        self.assertEqual(reasons(twice), [("r", "duplicate")])
        clash = reconcile([result("r"), result("r", epoch=2)])
        self.assertEqual(clash["actions"], [])
        self.assertEqual(reasons(clash), [("r", "conflicting result id")] * 2)

    def test_malformed_input_exits_2_with_nothing_on_stdout(self):
        good = {"epoch": 1, "jobs": [], "attempts": [], "pull_requests": [], "results": []}
        bad = ["", "[]", "{}", "[" * 100000]
        bad += [json.dumps({**good, **change}) for change in (
            {"epoch": -1}, {"epoch": True}, {"jobs": {}}, {"results": [1]},
            {"jobs": [{"id": "j", "accepted_result_id": None}] * 2},
            {"attempts": [attempt(" ")]},
            {"results": [result("\ud800")]},
            {"pull_requests": [{"id": "1", "job_id": "j", "state": "draft"}]})]
        for text in bad:
            with self.subTest(text=text[:80]):
                done = run(text)
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertTrue(done.stderr.startswith("failover result reconcile:"), done.stderr)


if __name__ == "__main__":
    unittest.main()
