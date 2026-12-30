"""Usage and cap alerts fire once per period, lowest threshold first."""

import json
from pathlib import Path
import subprocess
import sys
import unittest

SCRIPT = Path(__file__).parent / "usage_alerts.py"


def run(body):
    payload = body if isinstance(body, str) else json.dumps(body)
    return subprocess.run(
        [sys.executable, "-B", str(SCRIPT)],
        input=payload,
        text=True,
        capture_output=True,
        check=False,
    )


def sample(**more):
    body = {
        "period": "2026-12",
        "meters": [{"name": "agent_run", "used": 40, "included": 100}],
        "cap": 100,
        "spent": 0,
        "alert_percents": [50, 80, 100],
        "raised": [],
    }
    body.update(more)
    return body


class Alerts(unittest.TestCase):
    def read(self, body):
        done = run(body)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stderr, "")
        return json.loads(done.stdout)

    def test_crossing_fifty_percent_raises_one_alert(self):
        got = self.read(sample(meters=[{"name": "agent_run", "used": 50, "included": 100}]))
        self.assertEqual(got["alerts"], [{
            "kind": "included", "name": "agent_run", "percent": 50, "period": "2026-12",
        }])

    def test_jumping_from_forty_to_eighty_five_raises_fifty_and_eighty(self):
        got = self.read(sample(meters=[{"name": "agent_run", "used": 85, "included": 100}]))
        self.assertEqual([a["percent"] for a in got["alerts"]], [50, 80])

    def test_an_alert_already_raised_in_the_period_is_not_raised_again(self):
        got = self.read(sample(
            meters=[{"name": "agent_run", "used": 50, "included": 100}],
            raised=[{"kind": "included", "name": "agent_run", "percent": 50, "period": "2026-12"}],
        ))
        self.assertEqual(got["alerts"], [])

    def test_the_same_share_in_a_new_period_raises_again(self):
        got = self.read(sample(
            period="2027-01",
            meters=[{"name": "agent_run", "used": 50, "included": 100}],
            raised=[{"kind": "included", "name": "agent_run", "percent": 50, "period": "2026-12"}],
        ))
        self.assertEqual(got["alerts"], [{
            "kind": "included", "name": "agent_run", "percent": 50, "period": "2027-01",
        }])

    def test_a_meter_with_nothing_included_has_no_included_alert(self):
        got = self.read(sample(meters=[{"name": "agent_run", "used": 9, "included": 0}]))
        self.assertEqual(got["alerts"], [])

    def test_malformed_input_exits_two_and_writes_nothing_to_stdout(self):
        done = run("{")
        self.assertEqual(done.returncode, 2)
        self.assertEqual(done.stdout, "")
        self.assertTrue(done.stderr)


if __name__ == "__main__":
    unittest.main()
