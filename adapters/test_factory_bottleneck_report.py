"""Name the factory stage that keeps ready jobs waiting longest."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("factory_bottleneck_report.py")


def event(stage, at):
    return {"stage": stage, "at": at}


def job(identifier, repository="spool", events=(), current_stage=None):
    row = {
        "id": identifier,
        "repository": repository,
        "events": [event(stage, at) for stage, at in events],
    }
    if current_stage is not None:
        row["current_stage"] = current_stage
    return row


class FactoryBottleneckReport(unittest.TestCase):
    def invoke(self, data):
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(
                [sys.executable, "-I", "-B", "-S", str(PROGRAM)],
                input=data, cwd=folder, capture_output=True, timeout=10,
            )
            self.assertEqual(list(Path(folder).iterdir()), [])
            return result

    def report(self, data):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def assert_error(self, data):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def test_the_stage_with_the_largest_total_wait_is_the_bottleneck(self):
        out = self.report({"now": 1000, "jobs": [
            job("a", "spool", [("ready", 0), ("started", 80), ("installed", 220)]),
            job("b", "site", [("ready", 0), ("started", 70), ("installed", 70)]),
        ]})
        self.assertEqual(out["bottleneck"], "ready")
        self.assertEqual(out["stages"]["ready"]["seconds"], 150)
        self.assertEqual(out["stages"]["ready"]["count"], 2)
        self.assertEqual(out["stages"]["started"]["seconds"], 140)
        self.assertEqual(out["stages"]["started"]["count"], 2)

    def test_waits_are_grouped_by_stage_and_repository(self):
        out = self.report({"now": 1000, "jobs": [
            job("a", "spool", [("ready", 0), ("started", 80), ("installed", 220)]),
            job("b", "site", [("ready", 0), ("started", 70), ("installed", 70)]),
        ]})
        spool = out["repositories"]["spool"]
        self.assertEqual(spool["seconds"], 220)
        self.assertEqual(spool["count"], 2)
        self.assertEqual(spool["median"], 110)
        self.assertEqual(out["repositories"]["site"]["seconds"], 70)

    def test_an_unfinished_job_contributes_wait_up_to_now(self):
        out = self.report({"now": 1000, "jobs": [
            job("waiting", "spool",
                [("ready", 0), ("started", 40), ("pr_opened", 60)],
                current_stage="pr_opened"),
        ]})
        self.assertEqual(out["stages"]["ready"]["seconds"], 40)
        self.assertEqual(out["stages"]["started"]["seconds"], 20)
        self.assertEqual(out["stages"]["pr_opened"]["seconds"], 940)
        self.assertEqual(out["stages"]["pr_opened"]["count"], 1)
        self.assertEqual(out["bottleneck"], "pr_opened")

    def test_each_group_reports_seconds_count_median_and_p95(self):
        out = self.report({"now": 1000, "jobs": [
            job("a", "spool", [("ready", 0), ("installed", 10)]),
            job("b", "spool", [("ready", 0), ("installed", 20)]),
            job("c", "spool", [("ready", 0), ("installed", 30)]),
            job("d", "spool", [("ready", 0), ("installed", 40)]),
            job("e", "spool", [("ready", 0), ("installed", 100)]),
        ]})
        ready = out["stages"]["ready"]
        self.assertEqual(ready["seconds"], 200)
        self.assertEqual(ready["count"], 5)
        self.assertEqual(ready["median"], 30)
        self.assertEqual(ready["p95"], 100)

    def test_a_bottleneck_tie_breaks_by_stage_name(self):
        out = self.report({"now": 1000, "jobs": [
            job("a", "spool", [("ready", 0), ("started", 50), ("installed", 100)]),
        ]})
        self.assertEqual(out["bottleneck"], "ready")

    def test_duplicate_events_count_once(self):
        out = self.report({"now": 1000, "jobs": [
            job("dup", "spool",
                [("ready", 0), ("ready", 0), ("started", 30),
                 ("started", 30), ("installed", 50)]),
        ]})
        self.assertEqual(out["stages"]["ready"]["seconds"], 30)
        self.assertEqual(out["stages"]["ready"]["count"], 1)
        self.assertEqual(out["stages"]["started"]["seconds"], 20)
        self.assertEqual(out["inconsistent"], [])

    def test_an_out_of_order_job_is_inconsistent_and_excluded(self):
        out = self.report({"now": 1000, "jobs": [
            job("good", "spool", [("ready", 0), ("started", 10), ("installed", 20)]),
            job("bad", "spool", [("ready", 0), ("started", 90), ("pr_opened", 30)]),
        ]})
        self.assertEqual(out["inconsistent"], ["bad"])
        self.assertEqual(out["stages"]["ready"]["seconds"], 10)
        self.assertEqual(out["stages"]["started"]["seconds"], 10)
        self.assertNotIn("pr_opened", out["stages"])

    def test_a_job_waiting_since_after_now_is_inconsistent(self):
        out = self.report({"now": 10, "jobs": [
            job("future", "spool", [("ready", 50)], current_stage="ready"),
        ]})
        self.assertEqual(out["inconsistent"], ["future"])
        self.assertEqual(out["stages"], {})
        self.assertIsNone(out["bottleneck"])

    def test_malformed_input_exits_with_code_2_and_no_stdout(self):
        self.assert_error(b"not json")
        self.assert_error({"now": 1, "jobs": "nope"})
        self.assert_error({"jobs": []})
        self.assert_error({"now": 1, "jobs": [{"id": "x", "repository": "s"}]})
        self.assert_error({"now": 1, "jobs": [
            {"id": "x", "repository": "s", "events": [{"stage": "nope", "at": 1}]}]})


if __name__ == "__main__":
    unittest.main()
