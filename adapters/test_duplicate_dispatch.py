import json
import subprocess
import sys
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("duplicate_dispatch.py")


def run(payload):
    return subprocess.run(
        [sys.executable, "-B", str(SCRIPT)],
        input=json.dumps(payload),
        capture_output=True,
        text=True,
    )


def row(job="fix-shop", epoch=2, attempt=1, ended=False, host="standby"):
    return {"job": job, "host": host, "epoch": epoch, "attempt": attempt, "ended": ended}


class DuplicateDispatch(unittest.TestCase):
    def accepted(self, payload):
        out = run(payload)
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(out.stderr, "")
        return json.loads(out.stdout)

    def test_a_first_start_is_accepted(self):
        got = self.accepted({"epoch": 2, "dispatches": [row()]})
        self.assertEqual(got["accepted"], [row()])
        self.assertEqual(got["refused"], [])

    def test_a_second_start_of_the_same_job_in_the_same_epoch_is_refused(self):
        got = self.accepted({"epoch": 2, "dispatches": [row(), row(host="laptop")]})
        self.assertEqual(got["accepted"], [row()])
        self.assertEqual(got["refused"], [{"record": row(host="laptop"), "reason": "duplicate"}])

    def test_a_stale_epoch_is_refused(self):
        got = self.accepted({"epoch": 2, "dispatches": [row(epoch=1)]})
        self.assertEqual(got["accepted"], [])
        self.assertEqual(got["refused"], [{"record": row(epoch=1), "reason": "stale"}])

    def test_a_new_attempt_after_the_first_ended_is_accepted(self):
        first, second = row(ended=True), row(attempt=2)
        got = self.accepted({"epoch": 2, "dispatches": [first, second]})
        self.assertEqual(got["accepted"], [first, second])
        self.assertEqual(got["refused"], [])

    def test_malformed_input_writes_no_stdout(self):
        out = subprocess.run(
            [sys.executable, "-B", str(SCRIPT)],
            input="not json",
            capture_output=True,
            text=True,
        )
        self.assertEqual(out.returncode, 2)
        self.assertEqual(out.stdout, "")
        self.assertTrue(out.stderr)


if __name__ == "__main__":
    unittest.main()
