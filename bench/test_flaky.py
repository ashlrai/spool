"""Saved GitHub check runs for checks that fail and pass on one commit. No network or real accounts."""

import io
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import flaky


def run(number, name, commit, end, at, suite=1, **more):
    return {"id": number, "name": name, "head_sha": commit, "conclusion": end, "status": "completed",
            "started_at": f"2026-01-01T{at}:00Z", "check_suite": {"id": suite}, **more}


# On commit a, `queue` fails and passes when only it runs again. GitHub lists `style` a second
# time with its old times, because it was not run again.
FLAKY = [run(11, "queue", "a", "failure", "10:00"), run(12, "style", "a", "success", "10:01"),
         run(21, "queue", "a", "success", "10:30"), run(22, "style", "a", "success", "10:01")]
# On commit b, `docs` is really broken and stays red. `queue` passes at once.
BROKEN = [run(31, "docs", "b", "failure", "11:00", 2), run(32, "queue", "b", "success", "11:00", 2),
          run(41, "docs", "b", "failure", "11:30", 2), run(42, "queue", "b", "success", "11:00", 2)]


class FlakyTests(unittest.TestCase):
    def names(self, runs):
        return [one["name"] for one in flaky.report(runs)["flaky"]]

    def test_a_check_that_fails_and_passes_on_one_commit_is_listed_with_how_often(self):
        self.assertEqual(flaky.report(FLAKY + BROKEN), {
            "commits": 2, "flaky": [{"name": "queue", "flaky_on": 1, "ran_on": 2, "commits": ["a"]}]})

    def test_a_failure_that_stayed_red_is_not_listed(self):
        self.assertEqual(self.names(BROKEN), [])

    def test_a_check_that_never_failed_is_not_listed(self):
        self.assertEqual(self.names([one for one in FLAKY if one["name"] == "style"]), [])

    def test_a_check_that_passes_on_the_next_commit_was_repaired(self):
        self.assertEqual(self.names([run(1, "docs", "a", "failure", "10:00"),
                                     run(2, "docs", "b", "success", "11:00", 2)]), [])

    def test_another_workflow_with_the_same_name_is_no_second_try(self):
        self.assertEqual(self.names([run(1, "Linux", "a", "failure", "10:00", 1),
                                     run(2, "Linux", "a", "success", "10:05", 2)]), [])

    def test_a_pass_before_the_failure_is_no_second_try(self):
        runs = [run(1, "queue", "a", "success", "10:00"), run(2, "queue", "a", "failure", "10:30")]
        self.assertEqual(self.names(runs[::-1]), [])
        self.assertEqual(self.names([run(3, "queue", "a", "success", "11:00"), *runs]), ["queue"])

    def test_a_run_that_was_stopped_or_skipped_or_goes_on_says_nothing(self):
        for end in ("cancelled", "skipped", "neutral", None):
            self.assertEqual(self.names([run(1, "queue", "a", end, "10:00"),
                                         run(2, "queue", "a", "success", "10:30")]), [])
            found = flaky.report([run(1, "queue", "a", "failure", "10:00"),
                                  run(2, "queue", "a", end, "10:30")])
            self.assertEqual(found, {"commits": 1, "flaky": []})
        self.assertEqual(self.names([run(1, "queue", "a", "timed_out", "10:00"),
                                     run(2, "queue", "a", "success", "10:30")]), ["queue"])

    def test_the_check_that_is_flaky_most_often_comes_first(self):
        runs = [run(10 * at + again, name, f"c{at}", ("failure", "success")[again], f"1{again}:00", at)
                for name, often in [("docs", 1), ("queue", 3)] for at in range(often) for again in (0, 1)]
        self.assertEqual([(one["name"], one["flaky_on"], one["commits"]) for one in flaky.report(runs)["flaky"]],
                         [("queue", 3, ["c0", "c1", "c2"]), ("docs", 1, ["c0"])])

    def command(self, *texts):
        with tempfile.TemporaryDirectory() as room:
            paths = [Path(room) / f"{at}.json" for at in range(len(texts))]
            for path, text in zip(paths, texts):
                path.write_text(text, encoding="utf-8")
            before = sorted(Path(room).iterdir())
            with patch.object(sys, "stdout", io.StringIO()) as out, patch.object(sys, "stderr", io.StringIO()) as err:
                code = flaky.main([str(path) for path in paths])
            self.assertEqual(sorted(Path(room).iterdir()), before)
        return code, out.getvalue(), err.getvalue()

    def test_the_command_reads_pages_as_github_gives_them_one_after_the_other(self):
        first, second = (json.dumps({"total_count": 4, "check_runs": half}) for half in (FLAKY[:2], FLAKY[2:]))
        third = json.dumps({"total_count": 4, "check_runs": BROKEN})
        for texts in ([first + second + "\n" + third + "\n"], [first, second, third]):
            code, out, err = self.command(*texts)
            self.assertEqual((code, err), (0, ""))
            self.assertEqual(json.loads(out), flaky.report(FLAKY + BROKEN))

    def test_an_answer_without_check_runs_gives_no_report(self):
        whole = json.dumps({"check_runs": FLAKY})
        for text in ("", "[]", whole[:-9], '{"message": "Not Found"}', '{"check_runs": [{"id": 1}]}'):
            code, out, err = self.command(whole, text)
            self.assertEqual((code, out), (1, ""), text)
            self.assertTrue(err.startswith("No report: "), err)


if __name__ == "__main__":
    unittest.main()
