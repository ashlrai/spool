"""When a release is due. What GitHub says is made up here, and `main` is a repository in a temporary folder."""

from datetime import datetime, timedelta, timezone
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import due  # noqa: E402

NOW = datetime(2026, 12, 30, 12, tzinfo=timezone.utc)


def git(folder, *argv):
    return subprocess.run(["git", "-c", "user.name=a", "-c", "user.email=a@localhost", "-c", "commit.gpgsign=false", *argv],
                          cwd=folder, check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout.strip()


class DueTests(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.main, self.checkout = Path(room.name) / "main", Path(room.name) / "checkout"
        self.main.mkdir()
        git(self.main, "init", "-q", "-b", "main")
        self.change("src/main.rs", "one")
        git(self.main, "tag", "v1.2.3")
        git(self.main, "clone", "-q", str(self.main), str(self.checkout))
        self.rows, self.checks = [self.release("v1.2.3", 48)], ["success"]
        self.checked_head = None

    def change(self, name, text):
        """A commit that is on main and not yet in the checkout."""
        (self.main / name).parent.mkdir(exist_ok=True)
        (self.main / name).write_text(text, encoding="utf-8")
        git(self.main, "add", "-A")
        git(self.main, "commit", "-q", "-m", text)

    def release(self, tag, hours, **more):
        out = (NOW - timedelta(hours=hours)).strftime("%Y-%m-%dT%H:%M:%SZ")
        return dict(tag_name=tag, draft=False, prerelease=False, published_at=out) | more

    def head(self):
        return git(self.main, "rev-parse", "HEAD")

    def green_message(self):
        return f"main is green. Its last finished checks are those of {self.head()[:9]}."

    def api(self, route):
        if route.startswith("/releases?"):
            return self.rows
        self.assertTrue(route.startswith("/actions/workflows/ci.yml/runs?branch=main&event=push&status=completed"), route)
        return dict(workflow_runs=[dict(conclusion=c, html_url="https://example.com/checks", head_sha=self.checked_head or self.head())
                                   for c in self.checks])

    def look(self, *argv):
        """What it ends with and what it says."""
        said, before = [], git(self.main, "show-ref")
        with patch.multiple(due, api=self.api, ROOT=self.checkout, say=said.append):
            end = due.main(argv, NOW)
        # Whatever it finds, it publishes nothing and leaves the checkout on its commit.
        self.assertEqual(git(self.main, "show-ref"), before)
        self.assertEqual(git(self.checkout, "log", "-1", "--format=%s"), "one")
        return end, said[0].splitlines()

    def test_a_green_main_with_something_new_is_due(self):
        self.change("src/main.rs", "two")
        self.assertEqual(self.look(), (0, [
            self.green_message(),
            "main has changes that v1.2.3 does not have.",
            "v1.2.3 is 48 hours old.",
            "A release is due."]))

    def test_last_green_is_not_current_head_verification(self):
        self.checked_head = self.head()
        self.change("src/main.rs", "two")
        end, said = self.look("--every", "0")
        self.assertEqual(end, 0)  # Draft preparation is still allowed.
        self.assertIn(self.checked_head[:9], said[0])
        self.assertIn(self.head()[:9], said[0])
        self.assertIn("not yet verified", said[0])

    def test_a_red_main_waits(self):
        self.change("src/main.rs", "two")
        self.checks = ["failure", "success"]
        end, said = self.look()
        self.assertEqual((end, said[0], said[-1]), (1, "main is red: https://example.com/checks", "No release is due."))

    def test_checks_that_a_newer_push_stopped_say_nothing(self):
        self.change("src/main.rs", "two")
        for checks, end in ((["cancelled", "success"], 0), (["cancelled", "failure"], 1), (["cancelled"], 1), ([], 1)):
            self.checks = checks
            self.assertEqual(self.look()[0], end, checks)
        self.assertEqual(self.look()[1][0], "No finished checks of main were found.")

    def test_nothing_new_waits(self):
        said = [self.green_message(),
                "Nothing changed since v1.2.3.", "v1.2.3 is 48 hours old.", "No release is due."]
        self.assertEqual(self.look(), (1, said))
        # Every release changes these two afterwards.
        self.change(due.SITE, "The page of v1.2.3")
        self.change(due.FORMULA, "The formula of v1.2.3")
        said[0] = self.green_message()
        self.assertEqual(self.look(), (1, said))

    def test_a_release_younger_than_the_chosen_age_waits(self):
        self.change("src/main.rs", "two")
        self.rows = [self.release("v1.2.3", 23)]
        end, said = self.look()
        self.assertEqual((end, said[2:]), (1, ["v1.2.3 is 23 hours old, less than 24.", "No release is due."]))
        self.assertEqual(self.look("--every", "23")[0], 0)
        self.rows = [self.release("v1.2.3", 1)]
        self.assertEqual(self.look("--every", "1"), (0, [
            *said[:2], "v1.2.3 is 1 hour old.", "A release is due."]))

    def test_only_a_public_release_counts(self):
        self.change("src/main.rs", "two")
        self.rows = [self.release("v1.2.5", 1, draft=True, published_at=None), self.release("v1.2.4", 2, prerelease=True),
                     self.release("v1.2.3", 48)]
        self.assertEqual(self.look()[0], 0)

    def test_the_first_release_needs_only_a_green_main(self):
        self.rows = []
        self.assertEqual(self.look(), (0, [
            self.green_message(), "There is no release yet.", "A release is due."]))
        self.checks = ["failure"]
        self.assertEqual(self.look()[0], 1)

    def test_what_it_cannot_tell_is_no_answer(self):
        self.change("src/main.rs", "two")
        for argv, tag, why in (((), "v1.2.3 --output=x", "Expected a stable version"), (("--every", "-1"), "v1.2.3", "0 or more")):
            self.rows = [self.release(tag, 48)]
            with patch.object(due, "api", self.api), patch("sys.stderr", io.StringIO()) as error, \
                    patch.object(due, "say", self.fail):
                self.assertEqual(due.main(argv, NOW), 2)
            self.assertIn(why, error.getvalue())


if __name__ == "__main__":
    unittest.main()
