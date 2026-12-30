"""Whether a release is due. No network, no account, no checkout of its own."""

from datetime import datetime, timedelta, timezone
import io
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import due  # noqa: E402

HEAD = "b" * 40
TAG = "v1.2.3"
NOW = datetime(2026, 12, 30, 12, 0, tzinfo=timezone.utc)


def release(hours, tag=TAG, draft=False, prerelease=False):
    out = NOW - timedelta(hours=hours)
    return dict(tag_name=tag, draft=draft, prerelease=prerelease,
                published_at=out.strftime("%Y-%m-%dT%H:%M:%SZ"))


class DueTests(unittest.TestCase):
    def setUp(self):
        self.rows = [release(48)]
        self.checks = "success"
        self.changed = "src/main.rs"
        self.reads = []

    def api(self, route):
        self.reads.append(route)
        if route.startswith("/releases"):
            return self.rows
        if "ci.yml" in route:
            stopped = dict(conclusion="cancelled", html_url="u")
            return dict(workflow_runs=[stopped, dict(conclusion=self.checks, html_url="u")])
        raise AssertionError(route)

    def git(self, *argv, timeout=60):
        self.reads.append(" ".join(argv))
        if argv[1] == "fetch":
            raise AssertionError("tests inject git readings and do not fetch")
        if argv[1] == "rev-parse":
            return HEAD
        if argv[1] == "diff":
            self.assertEqual(argv[3], TAG)
            self.assertEqual(argv[4], HEAD)
            self.assertIn(":!site/release.json", argv)
            self.assertIn(":!Formula/spool.rb", argv)
            return self.changed
        raise AssertionError(argv)

    def run_due(self, every=24):
        said = io.StringIO()
        with patch.object(due, "say", said.write):
            found = due.look(every, self.api, self.git, NOW, fetch=False)
            code = due.tell(found)
        return code, said.getvalue(), found

    def test_green_and_ahead_is_due(self):
        code, said, found = self.run_due()
        self.assertEqual(code, 0)
        self.assertTrue(found["due"])
        self.assertIn("Main is green.", said)
        self.assertIn(f"Main is ahead of {TAG}.", said)
        self.assertIn(f"{TAG} is 48 hours old.", said)
        self.assertIn("A release is due.", said)
        self.assertFalse(any("fetch" in row or "publish" in row for row in self.reads))

    def test_red_is_not_due(self):
        self.checks = "failure"
        code, said, found = self.run_due()
        self.assertEqual(code, 1)
        self.assertFalse(found["due"])
        self.assertIn("Main is red.", said)
        self.assertIn("A release is not due.", said)

    def test_nothing_new_is_not_due(self):
        self.changed = ""
        code, said, found = self.run_due()
        self.assertEqual(code, 1)
        self.assertFalse(found["due"])
        self.assertIn(f"Main is not ahead of {TAG}.", said)
        self.assertIn("A release is not due.", said)

    def test_a_release_younger_than_the_chosen_age_is_not_due(self):
        self.rows = [release(3)]
        code, said, found = self.run_due(every=24)
        self.assertEqual(code, 1)
        self.assertFalse(found["due"])
        self.assertIn(f"{TAG} is 3 hours old.", said)
        self.assertIn("A release is not due.", said)

    def test_drafts_and_prereleases_are_not_the_last_release(self):
        self.rows = [release(1, "v1.2.4", draft=True), release(1, "v1.2.4", prerelease=True), release(48)]
        code, said, found = self.run_due()
        self.assertEqual(code, 0)
        self.assertEqual(found["tag"], TAG)
        self.assertIn(f"{TAG} is 48 hours old.", said)

    def test_main_says_the_same_and_ends_with_the_same_code(self):
        with patch.object(due, "look", return_value=due.look(24, self.api, self.git, NOW, fetch=False)):
            said = io.StringIO()
            with patch.object(due, "say", said.write):
                self.assertEqual(due.main(["--every", "24"], fetch=False), 0)
        self.assertIn("A release is due.", said.getvalue())
        self.checks = "failure"
        with patch.object(due, "look", return_value=due.look(24, self.api, self.git, NOW, fetch=False)):
            said = io.StringIO()
            with patch.object(due, "say", said.write):
                self.assertEqual(due.main([], fetch=False), 1)
        self.assertIn("A release is not due.", said.getvalue())


if __name__ == "__main__":
    unittest.main()
