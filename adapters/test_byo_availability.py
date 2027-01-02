"""Follow weekly hours for computers lent to the hosted factory."""

from datetime import datetime, timezone
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from zoneinfo import ZoneInfo


COMMAND = Path(__file__).resolve().with_name("byo_availability.py")
NY = ZoneInfo("America/New_York")


def unix(year, month, day, hour, minute, tz=NY):
    return datetime(year, month, day, hour, minute, tzinfo=tz).timestamp()


def run(data):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run(
            [sys.executable, "-I", "-S", "-B", str(COMMAND)],
            cwd=folder,
            input=data if isinstance(data, str) else json.dumps(data),
            capture_output=True,
            encoding="utf-8",
        )


class ByoAvailabilityTests(unittest.TestCase):
    def ask(self, now, computers, drain_seconds=900):
        result = run({"now": now, "drain_seconds": drain_seconds, "computers": computers})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        return json.loads(result.stdout)["computers"]

    def test_an_overnight_window_remains_available_after_midnight(self):
        # Friday 22:00 to Saturday 06:00. 2026-01-09 is a Friday.
        computer = {
            "id": "mac",
            "tz": "America/New_York",
            "paused": False,
            "jobs": [],
            "windows": [{"weekday": 4, "start": "22:00", "end": "06:00"}],
        }
        before = self.ask(unix(2026, 1, 9, 21, 0), [computer])[0]
        self.assertEqual(before["state"], "unavailable")
        after_midnight = self.ask(unix(2026, 1, 10, 1, 0), [computer])[0]
        self.assertEqual(after_midnight["state"], "available")

    def test_a_window_in_the_hour_that_the_clocks_leave_out_is_no_window(self):
        # In New York it is 3:00 right after 1:59 on March 14, 2027, a Sunday.
        def computer(end):
            window = {"weekday": 6, "start": "02:30", "end": end}
            return {"id": "mac", "tz": "America/New_York", "paused": False, "jobs": [],
                    "windows": [window]}

        noon = unix(2027, 3, 14, 12, 0)
        for end, hour, state in [
            ("03:00", 12, "unavailable"), ("13:00", 12, "available"), ("13:00", 14, "unavailable"),
        ]:
            with self.subTest(end=end, hour=hour):
                now = noon + (hour - 12) * 3600
                self.assertEqual(self.ask(now, [computer(end)])[0]["state"], state)

    def test_a_paused_computer_is_unavailable(self):
        computer = {
            "id": "mac",
            "tz": "America/New_York",
            "paused": True,
            "jobs": [],
            "windows": [{"weekday": 4, "start": "09:00", "end": "17:00"}],
        }
        row = self.ask(unix(2026, 1, 9, 10, 0), [computer])[0]
        self.assertEqual(row["state"], "unavailable")
        self.assertIsNone(row["next_transition"])

    def test_a_running_computer_enters_drain_near_the_end_of_its_window(self):
        computer = {
            "id": "mac",
            "tz": "America/New_York",
            "paused": False,
            "jobs": ["j1"],
            "windows": [{"weekday": 4, "start": "09:00", "end": "17:00"}],
        }
        row = self.ask(unix(2026, 1, 9, 16, 50), [computer], drain_seconds=900)[0]
        self.assertEqual(row["state"], "drain")
        early = self.ask(unix(2026, 1, 9, 16, 0), [computer], drain_seconds=900)[0]
        self.assertEqual(early["state"], "available")

    def test_a_daylight_saving_day_produces_the_correct_utc_transition(self):
        # 2026-03-08 clocks jump from 02:00 to 03:00 in America/New_York.
        computer = {
            "id": "mac",
            "tz": "America/New_York",
            "paused": False,
            "jobs": [],
            "windows": [{"weekday": 6, "start": "01:00", "end": "04:00"}],
        }
        before = unix(2026, 3, 8, 0, 30)
        start = datetime(2026, 3, 8, 1, 0, tzinfo=NY).timestamp()
        row = self.ask(before, [computer])[0]
        self.assertEqual(row["state"], "unavailable")
        self.assertEqual(row["next_transition"], start)
        self.assertEqual(
            datetime.fromtimestamp(row["next_transition"], timezone.utc).isoformat(),
            "2026-03-08T06:00:00+00:00",
        )
        during = self.ask(datetime(2026, 3, 8, 7, 30, tzinfo=timezone.utc).timestamp(), [computer])[0]
        self.assertEqual(during["state"], "available")
        end = datetime(2026, 3, 8, 4, 0, tzinfo=NY).timestamp()
        self.assertEqual(during["next_transition"], end)
        self.assertEqual(
            datetime.fromtimestamp(end, timezone.utc).isoformat(),
            "2026-03-08T08:00:00+00:00",
        )

    def test_malformed_input_exits_2_with_no_stdout(self):
        result = run("not json")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")
        self.assertTrue(result.stderr.strip())


if __name__ == "__main__":
    unittest.main()
