"""Measure lead time from pull request to installed release."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("change_lead_time.py")


def change(identifier, opened=None, merged=None, released=None, installed=None):
    row = {"id": identifier}
    if opened is not None:
        row["pr_opened"] = opened
    if merged is not None:
        row["merged"] = merged
    if released is not None:
        row["released"] = released
    if installed is not None:
        row["installed"] = installed
    return row


class ChangeLeadTime(unittest.TestCase):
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

    def report(self, changes):
        result = self.invoke({"changes": changes})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def assert_error(self, data):
        result = self.invoke(data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertTrue(result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def test_a_complete_change_reports_all_four_durations(self):
        out = self.report([change("one", 10, 40, 70, 100)])
        row = out["changes"][0]
        self.assertEqual(row["id"], "one")
        self.assertTrue(row["complete"])
        self.assertEqual(row["pr_opened_to_merged"], 30)
        self.assertEqual(row["merged_to_released"], 30)
        self.assertEqual(row["released_to_installed"], 30)
        self.assertEqual(row["total"], 90)

    def test_an_incomplete_change_names_its_first_missing_stage(self):
        out = self.report([
            change("done", 0, 10, 20, 30),
            change("waiting", 0, 10, 20),
        ])
        waiting = next(row for row in out["changes"] if row["id"] == "waiting")
        self.assertFalse(waiting["complete"])
        self.assertEqual(waiting["missing"], "installed")
        self.assertEqual(out["completed"], 1)
        self.assertEqual(out["stages"]["total"]["median"], 30)

    def test_known_samples_produce_the_expected_median_and_p95(self):
        samples = [
            change("a", 0, 10, 20, 30),
            change("b", 0, 20, 30, 40),
            change("c", 0, 30, 40, 50),
            change("d", 0, 40, 50, 60),
            change("e", 0, 100, 110, 120),
        ]
        out = self.report(samples)
        stage = out["stages"]["pr_opened_to_merged"]
        self.assertEqual(stage["median"], 30)
        self.assertEqual(stage["p95"], 100)
        self.assertEqual(out["slowest"], "pr_opened_to_merged")

    def test_backward_timestamps_are_rejected(self):
        self.assert_error({"changes": [change("back", 50, 40, 60, 70)]})

    def test_malformed_input_exits_with_code_2_and_no_stdout(self):
        self.assert_error(b"not json")
        self.assert_error({"changes": "nope"})


if __name__ == "__main__":
    unittest.main()
