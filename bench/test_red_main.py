"""Saved GitHub issue answers for how long main stays red. No network or real accounts."""

import io
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import red_main as clock

UNTIL = "2026-01-05T12:00:00Z"
SINCE = "2026-01-01T00:00:00Z"


def repair(number, opened, closed=None, title="Repair main", **more):
    return {"number": number, "title": title, "created_at": opened, "closed_at": closed,
            "state": "closed" if closed else "open", "user": {"login": "github-actions[bot]"},
            "author_association": "NONE", **more}


# Closed repair, still-open repair, and two runs of red in a row.
CLOSED = repair(2, "2026-01-02T10:00:00Z", "2026-01-02T11:00:00Z")
OPEN = repair(5, "2026-01-04T23:00:00Z")
FIRST = repair(3, "2026-01-03T01:00:00Z", "2026-01-03T02:00:00Z")
SECOND = repair(4, "2026-01-03T03:00:00Z", "2026-01-03T03:30:00Z")
NOISE = [
    repair(9, "2026-01-02T00:00:00Z", "2026-01-04T00:00:00Z", title="Not a repair"),
    repair(8, "2026-01-04T00:00:00Z", "2026-01-04T01:00:00Z", pull_request={"url": "https://example.com"}),
]


def listed(issues, since=SINCE, until=UNTIL):
    return clock.report(issues, clock.seconds(since) if since else None, clock.seconds(until))


class RedMainTests(unittest.TestCase):
    def test_a_closed_repair_lists_when_it_opened_closed_and_how_long_main_was_red(self):
        found = listed([CLOSED, *NOISE])
        self.assertEqual(found["issues"], [{
            "number": 2, "created_at": "2026-01-02T10:00:00Z",
            "closed_at": "2026-01-02T11:00:00Z", "red_seconds": 3600,
        }])
        self.assertEqual(found["median_seconds"], 3600)
        self.assertEqual(found["until"], UNTIL)

    def test_an_open_repair_counts_until_the_chosen_end(self):
        found = listed([OPEN])
        self.assertEqual(found["issues"], [{
            "number": 5, "created_at": "2026-01-04T23:00:00Z",
            "closed_at": None, "red_seconds": 13 * 3600,
        }])
        self.assertEqual(found["median_seconds"], 13 * 3600)

    def test_two_runs_of_red_in_a_row_keep_each_length_and_the_median(self):
        found = listed([FIRST, SECOND, CLOSED])
        self.assertEqual([one["number"] for one in found["issues"]], [2, 3, 4])
        self.assertEqual([one["red_seconds"] for one in found["issues"]], [3600, 3600, 1800])
        self.assertEqual(found["median_seconds"], 3600)

    def test_the_median_uses_only_repairs_in_the_chosen_time(self):
        found = listed([CLOSED, FIRST, SECOND], since="2026-01-03T00:00:00Z")
        self.assertEqual([one["number"] for one in found["issues"]], [3, 4])
        self.assertEqual(found["median_seconds"], 2700)
        empty = listed([CLOSED], since="2026-01-03T00:00:00Z")
        self.assertEqual(empty["issues"], [])
        self.assertIsNone(empty["median_seconds"])

    def test_only_the_project_itself_says_that_main_is_red(self):
        stranger = repair(7, "2026-01-02T10:00:00Z", "2026-01-02T11:00:00Z",
                          user={"login": "ann"}, author_association="NONE")
        found = listed([stranger, CLOSED])
        self.assertEqual([one["number"] for one in found["issues"]], [2])

    def test_a_repair_that_closes_after_the_end_counts_only_until_then(self):
        found = listed([repair(6, "2026-01-05T10:00:00Z", "2026-01-05T14:00:00Z")])
        self.assertEqual(found["issues"][0]["red_seconds"], 2 * 3600)
        self.assertEqual(found["issues"][0]["closed_at"], "2026-01-05T14:00:00Z")

    def test_cli_reads_saved_answers_and_needs_no_network(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        path = Path(room.name) / "issues.json"
        path.write_text(json.dumps([CLOSED, OPEN, FIRST, SECOND, *NOISE]), encoding="utf-8")
        args = ["--from", str(path), "--since", SINCE, "--until", UNTIL]
        with patch.object(clock, "fetch", side_effect=AssertionError("network")):
            with patch.object(sys, "stdout", new_callable=io.StringIO) as output:
                self.assertEqual(0, clock.main(args))
                found = json.loads(output.getvalue())
        self.assertEqual([one["number"] for one in found["issues"]], [2, 3, 4, 5])
        self.assertEqual(found["median_seconds"], 3600)
        with patch.object(sys, "stderr", new_callable=io.StringIO):
            self.assertEqual(1, clock.main(["--from", str(path), "--since", UNTIL, "--until", SINCE]))


if __name__ == "__main__":
    unittest.main()
