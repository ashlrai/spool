"""The public numbers of a project: a real history, and what GitHub would answer."""
from argparse import Namespace
from contextlib import redirect_stdout
import io
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from xml.etree import ElementTree

import public_numbers as numbers

HERE = Path(__file__).parent
REPO = "acme/app"
NOW = numbers.seconds("2026-01-05T12:00:00Z")
PASSED = "2026-01-02T10:00:00Z"


def run(name, conclusion="SUCCESS", at=PASSED, workflow=True, began=PASSED):
    return {"name": name, "conclusion": conclusion, "startedAt": began, "completedAt": at, "checkSuite": {"workflowRun": {"databaseId": 1} if workflow else None}}


def request(number, merge, merged, checks, body="", login="ann"):
    return {"number": number, "updatedAt": merged, "mergedAt": merged, "body": body, "author": login and {"login": login}, "mergeCommit": {"oid": merge},
            "commits": {"nodes": [{"commit": {"oid": f"head{number}", "statusCheckRollup": checks and {"contexts": {
                "pageInfo": {"hasNextPage": len(checks) > 100}, "nodes": checks[:100]}}}}]}}


def release(tag, published, prerelease=False):
    """A draft has no time yet, and its tag need not be there."""
    return {"tag_name": tag, "draft": published is None, "prerelease": prerelease, "published_at": published}


class Project:
    """A project of four requests and two changes that went straight to `main`."""

    def __init__(self, room):
        self.room, self.asked = Path(room), []
        self.home, self.clone = self.room / "home", self.room / "clone"
        self.git("init", "--quiet", "--initial-branch=main", str(self.home), cwd=self.room)
        self.change("2026-01-01T09:00:00Z", "Start")
        self.change("2026-01-01T10:00:00Z", "Go on", who="Bob <bob@example.com>")
        self.merges = [
            self.merge("2026-01-02T12:00:00Z", [
                ("2026-01-02T11:00:00Z", "Fix\n\nSpool-Job: fix-1\nWritten-By: opus-high\n"),
                ("2026-01-02T09:00:00Z", "Test\n\nCo-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>\nCo-Authored-By: Bob <bob@example.com>")]),
            self.merge("2026-01-03T12:00:00Z", [("2026-01-03T11:00:00Z", "Late", "Cursor Agent <cursoragent@cursor.com>")]),
            # Somebody squashed this one. GitHub's own address of a robot has a number in front.
            self.change("2026-01-03T13:00:00Z", "Squashed", who="Devin <1+devin-ai-integration[bot]@users.noreply.github.com>"),
            self.merge("2026-01-04T12:00:00Z", [("2026-01-04T11:30:00Z", "Lent")]),
        ]
        first, late, squashed, lent = self.merges
        required = run("Verified", at="2026-01-03T12:30:00Z")
        self.requests = [
            # Landed after the clone was made. The next count finds it.
            request(5, "f" * 40, "2026-01-05T11:59:00Z", [run("Verified")]),
            request(4, lent, "2026-01-04T12:00:00Z", [run("Verified")], login="kim",
                    body="<!-- spool-contribution -->\r\nCloses #1.\r\n\r\n<!-- spool-numbers -->\r\nAgent: codex  \r\nModel: x"),
            # What the project requires decides, also while another workflow goes on.
            request(3, squashed, "2026-01-03T13:00:00Z", [required, run("Slow", None, None)]),
            request(2, late, "2026-01-03T12:00:00Z", [required, run("Fast")]),
            # From before there was one that is required. A service that only comments does not count.
            request(1, first, "2026-01-02T12:00:00Z", [run("Linux"), run("Docs", "SKIPPED"), run("Comments", "FAILURE", workflow=False)],
                    body="See <!-- spool-contribution -->\nAgent: codex"),
        ]
        self.answers = {
            f"repos/{REPO}": [{"default_branch": "main", "stargazers_count": 2}],
            f"repos/{REPO}/rules/branches/main": [
                {"type": "merge_queue"}, {"type": "required_status_checks", "parameters": {"required_status_checks": [{"context": "Verified"}]}}],
            f"repos/{REPO}/branches/main": [{"protection": {"enabled": False}}],
            f"repos/{REPO}/stargazers?per_page=100": [{"starred_at": "2026-01-04T00:00:00Z"}, {"starred_at": "2026-01-02T00:00:00Z"}],
            f"repos/{REPO}/contributors?anon=1&per_page=100": [
                {"login": "ann", "type": "User"}, {"login": "claude", "type": "User"}, {"login": "some[bot]", "type": "Bot"},
                {"type": "Anonymous", "name": "Bob", "email": "bob@example.com"}, {"type": "Anonymous", "name": "Spool", "email": "spool@localhost"}],
            f"repos/{REPO}/releases?per_page=100": [release("v2", None), release("v1", "2026-01-02T15:00:00Z")],
            f"repos/{REPO}/issues?state=all&per_page=100": [],
            "search/repositories?q=topic:built-with-app&per_page=1": [{"total_count": 7}] * 7,
        }
        self.git("tag", "v1", first)
        self.git("clone", "--quiet", str(self.home), str(self.clone), cwd=self.room)
        self.git("config", "remote.origin.url", f"https://github.com/{REPO}.git", cwd=self.clone)
        self.git("config", f"url.{self.home}.insteadOf", f"https://github.com/{REPO}.git", cwd=self.clone)

    def git(self, *words, cwd=None, at="2026-01-01T09:00:00Z", who="Ann <ann@example.com>"):
        name, _, mail = who.rstrip(">").partition(" <")
        env = os.environ | {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1", "GIT_AUTHOR_NAME": name, "GIT_AUTHOR_EMAIL": mail,
                            "GIT_COMMITTER_NAME": name, "GIT_COMMITTER_EMAIL": mail, "GIT_AUTHOR_DATE": at, "GIT_COMMITTER_DATE": at}
        return subprocess.run(["git", *words], cwd=cwd or self.home, env=env, check=True, capture_output=True, text=True).stdout.strip()

    def change(self, at, message, who="Ann <ann@example.com>"):
        self.git("commit", "--quiet", "--allow-empty", "-m", message, at=at, who=who)
        return self.git("rev-parse", "HEAD")

    def merge(self, at, changes):
        self.git("switch", "--quiet", "--create", "other")
        for change in changes:
            self.change(*change)
        self.git("switch", "--quiet", "main")
        self.git("merge", "--quiet", "--no-ff", "--no-edit", "other", at=at)
        self.git("branch", "--quiet", "--delete", "other")
        return self.git("rev-parse", "HEAD")

    def call(self, *words, **more):
        if words[0] != "gh":
            return REAL(*words, **more)
        self.asked.append(words)
        if words[2] == "--paginate":
            return "".join(json.dumps(row) + "\n" for row in self.answers[words[3]])
        if words[2] != "graphql":
            return json.dumps(self.answers[words[2]][0])
        # Two on each page, the last changed first.
        at = int(next((word[6:] for word in words if word.startswith("after=")), 0))
        return json.dumps({"data": {"repository": {"pullRequests": {
            "pageInfo": {"hasNextPage": at + 2 < len(self.requests), "endCursor": str(at + 2)}, "nodes": self.requests[at:at + 2]}}}})

    def main(self, *words):
        out, before = io.StringIO(), os.getcwd()
        os.chdir(self.clone)
        try:
            with patch.object(numbers, "call", self.call), patch("sys.argv", ["numbers", *words]), patch("time.time", lambda: NOW), redirect_stdout(out):
                numbers.main()
        except SystemExit:
            pass
        finally:
            os.chdir(before)
        return json.loads(out.getvalue())


REAL = numbers.call


class Numbers(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.project = Project(room.name)

    def test_it_counts_what_the_history_and_github_show(self):
        found = self.project.main("--topic", "built-with-app")
        history = found.pop("history")
        star_history = found.pop("star_history")
        self.assertEqual(star_history, {"kind":"observed_github_counts", "observed_at":numbers.stamp(NOW),
                                       "count":2,"rows":[[numbers.stamp(NOW),2]]})
        self.assertFalse(any("stargazers?" in word for words in self.project.asked for word in words))
        activity = found.pop("pace")
        self.assertEqual(activity, {"bucket_seconds": 900, "rows": [
            [numbers.seconds(at), changes, verified] for at, changes, verified in (
                ("2026-01-01T09:00:00Z", 1, 0), ("2026-01-01T10:00:00Z", 1, 0),
                ("2026-01-02T12:00:00Z", 2, 2), ("2026-01-03T12:00:00Z", 1, 0),
                ("2026-01-03T13:00:00Z", 1, 1), ("2026-01-04T12:00:00Z", 1, 1))]})
        red = found.pop("red_main")
        self.assertEqual(red, {"kind": "repair_main_issues", "issues": [],
                               "days": [["2026-01-01", 0], ["2026-01-02", 0], ["2026-01-03", 0],
                                        ["2026-01-04", 0], ["2026-01-05", 0]]})
        self.assertEqual(found, {
            "version": 1, "repository": REPO, "branch": "main", "commit": self.project.merges[-1], "read_at": "2026-01-05T12:00:00Z",
            "started_at": "2026-01-01T09:00:00Z", "days": 4,
            # The merges themselves are no changes. Two came without a request, and one request was merged too early.
            "changes": 7, "verified": 4, "verified_since": "2026-01-02T12:00:00Z", "written_by_loop": 1,
            "last_7_days": {"changes": 7, "verified": 4}, "merges": 3, "verified_merges": 3, "required_checks": ["Verified"],
            # Four changes were in the release of January 2, after 30, 29, 3 and 3 hours. Three wait for the next one.
            "minutes_to_release": 960, "changes_not_released": 3,
            "minutes_to_land": 60, "releases": 1, "stars": 2,
            "agents": [{"id": "claude", "name": "Claude Code", "mark": "claude-code", "changes": 2},
                       {"id": "cursor", "name": "Cursor", "mark": "cursor", "changes": 1},
                       {"id": "devin", "name": "Devin", "mark": "devin", "changes": 1}],
            "people": ["ann"], "people_without_account": 1, "lent": [{"login": "kim", "requests": 1, "changes": 1, "agents": ["Codex"]}],
            "topic": "built-with-app", "projects_with_topic": 7})
        self.assertEqual(history["step"], "hour")
        rows = {row[0]: row[1:] for row in history["rows"]}
        self.assertEqual([rows[at] for at in ("2026-01-01T09:00:00Z", "2026-01-02T12:00:00Z", "2026-01-03T12:00:00Z", "2026-01-05T12:00:00Z")],
                         [[1, 0, None], [4, 2, None], [5, 2, None], [7, 4, None]])

    def test_what_was_written_down_still_counts_when_github_has_deleted_the_checks(self):
        first = self.project.main("--publish")
        self.assertEqual(first["published"], f"https://github.com/{REPO}/tree/numbers")
        self.project.git("fetch", "--quiet", "origin", "+refs/heads/*:refs/remotes/origin/*", cwd=self.project.clone)
        show = lambda name: self.project.git("show", f"numbers:{name}")
        self.assertEqual(self.project.git("ls-tree", "--name-only", "numbers").split(), ["numbers-dark.svg", "numbers.json", "numbers.svg", "stars-dark.svg", "stars.svg", "verified.tsv"])
        self.assertEqual(json.loads(show("numbers.json")), {key: value for key, value in first.items() if key != "published"})
        first_merge, _, squashed, lent = self.project.merges
        self.assertEqual([row.split("\t") for row in self.project.git("show", "numbers:verified.tsv").split("\n")], [
            ["merge", "pull request", "merged", "checked commit", "passed", "lent by", "agent"],
            [first_merge, "1", "2026-01-02T12:00:00Z", "head1", "Linux", "", ""],
            [squashed, "3", "2026-01-03T13:00:00Z", "head3", "Verified", "", ""],
            [lent, "4", "2026-01-04T12:00:00Z", "head4", "Verified", "kim", "codex"]])
        self.assertNotIn("@", "".join(map(show, ("numbers.json", "verified.tsv", "numbers.svg"))))
        for name in ("numbers.svg", "numbers-dark.svg"):
            svg = ElementTree.fromstring(show(name))
            self.assertIn("last 24 hours of landings", svg.get("aria-label"))
            self.assertIn("Landing pace, last 24 hours", [part.text for part in svg.iter()])
        for name in ("stars.svg", "stars-dark.svg"):
            svg = ElementTree.fromstring(show(name))
            self.assertIn("2 GitHub stars", svg.get("aria-label"))
            self.assertIn("gaps are not measured", "".join(svg.itertext()))
        for one in self.project.requests:
            one["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = None
        self.project.asked.clear()
        again = self.project.main("--publish")
        self.assertEqual(again, first)
        # All of them were there before the last look, so one page was enough.
        self.assertEqual(sum("graphql" in words for words in self.project.asked), 1)
        self.assertEqual(self.project.git("rev-list", "--count", "numbers"), "2")
        self.assertEqual(self.project.git("status", "--short", cwd=self.project.clone), "")

    def test_the_last_proof_counts_too_if_nobody_lent_an_agent_for_it(self):
        self.project.requests[:] = [one for one in self.project.requests if one["number"] != 4]
        first = self.project.main("--publish")
        self.assertEqual(self.project.git("show", "numbers:verified.tsv").split()[-1], "Verified")
        self.project.git("fetch", "--quiet", "origin", "+refs/heads/*:refs/remotes/origin/*", cwd=self.project.clone)
        for one in self.project.requests:
            one["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = None
        self.assertEqual(self.project.main("--publish"), first)

    def test_spools_numbers_branch_disables_git_deployments_without_changing_receipts(self):
        # Use the existing local-only Git origin and synthetic GitHub answers.
        # A first-party run creates the same six artifacts plus one config.
        with tempfile.TemporaryDirectory() as room, patch(__name__ + ".REPO", numbers.SPOOL_REPO):
            project = Project(room)
            with patch.object(numbers, "publish", wraps=numbers.publish) as publish:
                found = project.main("--publish")
            self.assertEqual(found["published"], f"https://github.com/{numbers.SPOOL_REPO}/tree/numbers")
            files = publish.call_args.args[0]
            self.assertEqual(publish.call_args.args[2], numbers.SPOOL_REPO)
            self.assertEqual(set(files), {"numbers.json", "verified.tsv", "numbers.svg", "numbers-dark.svg", "stars.svg", "stars-dark.svg"})
            self.assertEqual(project.git("ls-tree", "-r", "--name-only", "numbers").splitlines(), sorted([*files, "site/vercel.json"]))
            self.assertEqual(project.git("show", "numbers:site/vercel.json"), '{"git":{"deploymentEnabled":false}}')
            for name, text in files.items():
                data = text.encode()
                digest = hashlib.sha1(b"blob " + str(len(data)).encode() + b"\0" + data).hexdigest()
                self.assertEqual(project.git("rev-parse", f"numbers:{name}"), digest)
            self.assertEqual(project.git("rev-list", "--count", "numbers"), "1")
            first_tree = project.git("rev-parse", "numbers^{tree}")
            project.git("fetch", "--quiet", "origin", "+refs/heads/*:refs/remotes/origin/*", cwd=project.clone)
            self.assertEqual(project.main("--publish"), found)
            self.assertEqual(project.git("rev-parse", "numbers^{tree}"), first_tree)
            self.assertEqual(project.git("rev-list", "--count", "numbers"), "2")
            self.assertEqual(project.git("status", "--short", cwd=project.clone), "")

    def test_spool_downloads_keep_each_observation_in_its_own_commit(self):
        with tempfile.TemporaryDirectory() as room, patch(__name__ + ".REPO", numbers.SPOOL_REPO):
            project = Project(room)
            asset = {"id": 40, "name": "Spool-v1.2.3-x86_64-apple-darwin.app.zip", "state": "uploaded",
                     "download_count": 21, "uploader": {"login": "private"}}
            other = dict(asset, id=41, name="spool-v1.2.3-aarch64-unknown-linux-gnu.gz", download_count=7)
            release = {"id": 10, "draft": False, "prerelease": False, "published_at": PASSED,
                       "tag_name": "v1.2.3", "assets": [asset, other]}
            path = f"repos/{numbers.SPOOL_REPO}/releases?per_page=100"
            project.answers[path] = [release]

            def observe():
                found = project.main("--publish")
                self.assertEqual(sum(path in words for words in project.asked), 1)
                project.asked.clear()
                project.git("fetch", "--quiet", "origin", "+refs/heads/*:refs/remotes/origin/*", cwd=project.clone)
                return found["downloads"]

            first = observe()
            self.assertEqual(first["total"], 28)
            self.assertEqual(first["platforms"]["macOS"]["app"], 21)
            self.assertEqual(first["platforms"]["Linux"]["cli"], 7)
            self.assertNotIn("assets", first)
            asset["download_count"] = 2  # Counter reset.
            self.assertEqual(observe()["total"], 9)
            release["assets"] = [dict(asset, id=42, download_count=1)]  # One replacement and one deletion.
            self.assertEqual(observe()["total"], 1)
            saved = [json.loads(project.git("show", f"numbers~{i}:downloads.json")) for i in (2, 1, 0)]
            self.assertEqual([[a["id"] for a in row["assets"]] for row in saved], [[40, 41], [40, 41], [42]])
            self.assertEqual([row["total"] for row in saved], [28, 9, 1])
            self.assertNotIn("uploader", json.dumps(saved))

    def test_invalid_current_star_count_does_not_replace_a_published_receipt(self):
        self.project.main("--publish")
        before = self.project.git("rev-parse", "numbers")
        self.project.answers[f"repos/{REPO}"][0]["stargazers_count"] = None
        self.assertIn("valid star count", self.project.main("--publish")["error"])
        self.assertEqual(self.project.git("rev-parse", "numbers"), before)

    def test_it_says_what_is_missing(self):
        clone = self.project.clone
        self.project.git("config", "remote.origin.url", "https://example.com/acme/app", cwd=clone)
        self.assertIn("no clone of a project on GitHub", self.project.main()["error"])
        self.project.git("config", "remote.origin.url", f"git@github.com:{REPO}", cwd=clone)
        self.assertEqual(self.project.main()["repository"], REPO)
        # A check that somebody names decides in place of those that the project requires.
        self.assertEqual(self.project.main("--check", "Slow")["verified"], 3)
        (clone / ".git/shallow").write_text(self.project.merges[-1] + "\n")
        self.assertIn("git fetch --unshallow", self.project.main()["error"])
        with self.assertRaisesRegex(numbers.Stop, "no-such-program is not installed"):
            numbers.call("no-such-program")
        with self.assertRaisesRegex(numbers.Stop, "^git rev-parse nothing failed: "):
            numbers.call("git", "rev-parse", "nothing")


    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN for the command")
    def test_the_command_counts_the_same_in_a_folder_of_its_own(self):
        room, tools = self.project.room, self.project.room / "tools"
        tools.mkdir()
        pages = {"nodes": self.project.requests, "pageInfo": {"hasNextPage": False}}
        answers = {path: "".join(json.dumps(row) + "\n" for row in rows) for path, rows in self.project.answers.items()}
        answers["-f"] = json.dumps({"data": {"repository": {"pullRequests": pages}}})
        (tools / "answers.json").write_text(json.dumps(answers))
        (tools / "gh").write_text(f"""#!{sys.executable}
import json, pathlib, sys
answers = json.loads(pathlib.Path(__file__).with_name("answers.json").read_text())
print(answers[sys.argv[3]], end="")
""")
        (tools / "gh").chmod(0o755)
        env = os.environ | {"HOME": str(room), "PATH": f"{tools}{os.pathsep}{os.environ['PATH']}", "XDG_CONFIG_HOME": str(room)}
        spool = str(Path(os.environ["SPOOL_BIN"]).resolve())
        done = subprocess.run([spool, "numbers"], cwd=self.project.clone, env=env, capture_output=True, text=True, check=False)
        self.assertEqual(done.returncode, 0, done.stderr)
        found = json.loads(done.stdout)
        self.assertEqual((found["changes"], found["verified"], found["agents"][0]["name"]), (7, 4, "Claude Code"))
        done = subprocess.run([spool, "numbers"], cwd=room, env=env, capture_output=True, text=True, check=False)
        self.assertEqual(done.returncode, 2)
        self.assertIn("no clone of a project on GitHub", done.stderr)


class BoundManualCount(unittest.TestCase):
    def setUp(self):
        self.a, self.b, self.old = "a" * 40, "b" * 40, "c" * 40
        self.run_id = "123"
        self.prior = {"version": 1, "repository": numbers.SPOOL_REPO, "branch": "main",
                      "commit": self.old, "read_at": numbers.stamp(NOW - numbers.HOUR),
                      "started_at": numbers.stamp(NOW - 2 * numbers.DAY), "changes": 5, "verified": 4}
        self.run = {"id": 123, "workflow_id": numbers.VERIFY_WORKFLOW, "name": "Verify",
                    "path": ".github/workflows/ci.yml", "event": "push", "status": "completed",
                    "conclusion": "success", "head_branch": "main", "head_sha": self.a,
                    "repository": {"full_name": numbers.SPOOL_REPO},
                    "head_repository": {"full_name": numbers.SPOOL_REPO}}
        self.head = self.a
        self.remote = self.a
        self.ancestor = True

    def git(self, *args):
        if args == ("rev-parse", "--verify", "HEAD"):
            return self.head
        if args == ("rev-parse", "--verify", "refs/remotes/origin/main"):
            return self.remote
        if args == ("merge-base", "--is-ancestor", self.old, self.a):
            if not self.ancestor:
                raise numbers.Stop("not an ancestor")
            return ""
        if args == ("config", "--default", "", "--get", "remote.origin.url"):
            return f"https://github.com/{numbers.SPOOL_REPO}.git"
        raise AssertionError(args)

    def receipt(self, expected=None, run_id=None):
        with patch.object(numbers, "git", self.git), patch.object(numbers, "published", return_value=json.dumps(self.prior)), patch.object(numbers, "verify_receipt", return_value=self.run) as verify:
            try:
                return numbers.bound_receipt(numbers.SPOOL_REPO, self.a if expected is None else expected,
                                             self.run_id if run_id is None else run_id, NOW)
            finally:
                self.verified = verify.call_count

    def test_verify_receipt_reads_fixed_public_url_without_credentials_or_redirects(self):
        from urllib.error import URLError
        from unittest.mock import MagicMock
        response = MagicMock()
        response.__enter__.return_value = response
        response.read.return_value = json.dumps(self.run).encode()
        opener = MagicMock()
        opener.open.return_value = response
        with patch("urllib.request.build_opener", return_value=opener) as build:
            self.assertEqual(numbers.verify_receipt(self.run_id), self.run)
            handler = build.call_args.args[0]()
            self.assertIsNone(handler.redirect_request(None, None, 302, "", {}, "https://example.com"))
            request = opener.open.call_args.args[0]
            self.assertEqual(request.full_url, f"https://api.github.com/repos/{numbers.SPOOL_REPO}/actions/runs/{self.run_id}")
            self.assertFalse(request.has_header("Authorization"))
            self.assertEqual(opener.open.call_args.kwargs["timeout"], 10)
            response.read.assert_called_once_with(128 * 1024 + 1)
            for body in (b"!" * (128 * 1024 + 1), b"not json"):
                response.read.return_value = body
                with self.assertRaisesRegex(numbers.Stop, "cannot read"):
                    numbers.verify_receipt(self.run_id)
            opener.open.side_effect = URLError("unavailable")
            with self.assertRaisesRegex(numbers.Stop, "cannot read"):
                numbers.verify_receipt(self.run_id)

    def test_main_advance_between_cloned_head_and_fetched_ref_is_refused_before_count(self):
        self.assertEqual(self.receipt(), self.prior)
        self.remote = self.b
        with self.assertRaisesRegex(numbers.Stop, "fetched main moved"):
            self.receipt()
        self.assertEqual(self.verified, 0)

    def test_wrong_event_receipt_and_unknown_inputs_fail_closed(self):
        for key, value in (("head_sha", self.b), ("event", "pull_request"), ("conclusion", "failure"),
                           ("status", "in_progress"), ("head_branch", "other"), ("workflow_id", 1),
                           ("path", "other"), ("name", "Other"), ("id", 99),
                           ("repository", {"full_name": "fork/spool"}), ("head_repository", None)):
            with self.subTest(key=key):
                old = self.run[key]
                self.run[key] = value
                with self.assertRaisesRegex(numbers.Stop, "Verify did not prove"):
                    self.receipt()
                self.run[key] = old
        for expected, run_id in (("", self.run_id), (self.a, ""), ("main", self.run_id), (self.a, "1/2")):
            with self.subTest(expected=expected, run_id=run_id):
                with self.assertRaisesRegex(numbers.Stop, "requires"):
                    self.receipt(expected, run_id)

    def test_previous_receipt_fresh_malformed_or_not_an_ancestor_is_refused(self):
        saved = self.prior.copy()
        for change in ({"read_at": numbers.stamp(NOW - 60)}, {"read_at": numbers.stamp(NOW + 1)},
                       {"commit": "main"}, {"verified": True}, {"verified": 6}, {"started_at": None}):
            with self.subTest(change=change):
                self.prior = saved | change
                with self.assertRaisesRegex(numbers.Stop, "prior public count"):
                    self.receipt()
        self.prior = saved
        self.ancestor = False
        with self.assertRaisesRegex(numbers.Stop, "ancestor"):
            self.receipt()

    def test_bound_result_cannot_publish_wrong_commit_or_decreased_counts(self):
        result = self.prior | {"commit": self.a, "read_at": numbers.stamp(NOW), "changes": 6, "verified": 5}
        numbers.bound_result(result, self.prior, self.a)
        for change in ({"commit": self.b}, {"changes": 4}, {"verified": 3}, {"verified": 7},
                       {"read_at": self.prior["read_at"]}, {"started_at": "different"}, {"branch": "other"}):
            with self.subTest(change=change):
                with self.assertRaisesRegex(numbers.Stop, "not a monotonic receipt"):
                    numbers.bound_result(result | change, self.prior, self.a)

    def test_count_reads_the_bound_commit_not_a_ref_that_can_move(self):
        # A later fetch or local ref movement cannot change the source being counted.
        with patch.object(numbers, "git", return_value="false"), patch.object(numbers, "github", return_value=[{"default_branch": "main", "stargazers_count": 0}]), patch.object(numbers, "steps", side_effect=numbers.Stop("stop after source selection")) as steps:
            with self.assertRaisesRegex(numbers.Stop, "source selection"):
                numbers.count(numbers.SPOOL_REPO, Namespace(expected_sha=self.a), None, NOW)
            steps.assert_called_once_with(self.a, None)

    def test_manual_main_entry_point_does_not_publish_moved_or_wrong_count(self):
        result = self.prior | {"commit": self.b, "read_at": numbers.stamp(NOW), "changes": 6, "verified": 5}
        for remote, expected_count_calls in ((self.b, 0), (self.a, 1)):
            self.remote = remote
            out = io.StringIO()
            with patch.object(numbers, "git", self.git), patch.object(numbers, "published", return_value=json.dumps(self.prior)), patch.object(numbers, "verify_receipt", return_value=self.run), patch.object(numbers, "count", return_value=(result, "")) as count, patch.object(numbers, "publish") as publish, patch("sys.argv", ["numbers", "--publish", "--agents", "[]", "--expected-sha", self.a, "--verify-run", self.run_id]), patch("time.time", return_value=NOW), redirect_stdout(out):
                with self.assertRaises(SystemExit):
                    numbers.main()
            self.assertEqual(count.call_count, expected_count_calls)
            publish.assert_not_called()
            self.assertIn("error", json.loads(out.getvalue()))


    def test_manual_main_entry_point_publishes_only_bound_receipt(self):
        result = self.prior | {"commit": self.a, "read_at": numbers.stamp(NOW), "changes": 6, "verified": 5}
        out = io.StringIO()
        with patch.object(numbers, "git", self.git), patch.object(numbers, "published", return_value=json.dumps(self.prior)), patch.object(numbers, "verify_receipt", return_value=self.run), patch.object(numbers, "count", return_value=(result.copy(), "proof")) as count, patch.object(numbers, "picture", return_value="<svg/>"), patch.object(numbers, "publish") as publish, patch("sys.argv", ["numbers", "--publish", "--agents", "[]", "--expected-sha", self.a, "--verify-run", self.run_id]), patch("time.time", return_value=NOW), redirect_stdout(out):
            numbers.main()
        self.assertEqual(count.call_args.args[1].expected_sha, self.a)
        self.assertEqual(json.loads(publish.call_args.args[0]["numbers.json"]), result)
        self.assertEqual(json.loads(out.getvalue())["commit"], self.a)


class Parts(unittest.TestCase):
    def test_only_uploaded_spool_packages_for_the_release_tag_count(self):
        def file(index, name):
            return {"id": index, "name": name, "state": "uploaded", "download_count": 3}

        release = {"id": 20, "draft": False, "prerelease": False, "published_at": PASSED, "tag_name": "v1.2.3"}
        names = ["Spool-v1.2.3-aarch64-apple-darwin.dmg", "Spool-v1.2.3-x86_64-unknown-linux-gnu.deb",
                 "Spool-v1.2.3-x86_64-pc-windows-msvc-setup.exe", "spool-v1.2.3-x86_64-apple-darwin",
                 "spool-v1.2.3-aarch64-unknown-linux-gnu", "spool-v1.2.3-aarch64-pc-windows-msvc.exe",
                 "SHA256SUMS", "Spool-v1.2.3-source.tar.gz", "spool-v1.2.3.intoto.jsonl",
                 "spool-v1.2.4-x86_64-apple-darwin", "unrelated.exe", "spool-v1.2.3-x86_64-apple-darwin.sha256"]
        assets = [file(i, name) for i, name in enumerate(names, 1)]
        result = numbers.release_downloads([dict(release, assets=assets), {"draft": True}, {"prerelease": True}], PASSED)
        self.assertEqual(result["total"], 18)
        self.assertEqual([a["id"] for a in result["assets"]], list(range(1, 7)))
        self.assertEqual(result["platforms"]["Windows"], {"cli": 3, "app": 3})
        self.assertEqual(numbers.release_downloads([dict(release, assets=[dict(assets[0], download_count=0)])], PASSED)["total"], 0)
        for bad in [[], None, [assets[0], assets[0]], [dict(assets[0], id=True)], [dict(assets[0], state="new")],
                    *[[dict(assets[0], download_count=n)] for n in (None, True, -1, 1.5, "3", 2**53)]]:
            self.assertIsNone(numbers.release_downloads([dict(release, assets=bad)], PASSED))
        self.assertIsNone(numbers.release_downloads([dict(release, assets=assets)] * 2, PASSED))

    def test_star_history_preserves_observed_declines_and_gaps(self):
        at = "2026-01-05T12:00:00Z"
        legacy = {"version":1,"repository":REPO,"branch":"main","read_at":"2026-01-01T09:00:00Z","stars":10}
        prior = legacy | {"read_at":"2026-01-03T10:00:00Z","stars":7}
        with patch.object(numbers, "published", return_value=json.dumps(prior)), patch.object(numbers, "git", side_effect=["a\nb", json.dumps(legacy), json.dumps(prior)]):
            history = numbers.star_receipt(REPO, "main", 8, at)
        self.assertEqual(history["rows"], [[legacy["read_at"],10],[prior["read_at"],7],[at,8]])
        self.assertEqual(history["count"],8)
        self.assertEqual(history["observed_at"],at)
        now = "2026-01-05T14:00:00Z"
        last = prior | {"read_at":at,"stars":8,"star_history":history}
        with patch.object(numbers, "published", return_value=json.dumps(last)), patch.object(numbers, "git") as git:
            updated = numbers.star_receipt(REPO, "main", 6, now)
        git.assert_not_called()
        self.assertEqual(updated["rows"], [[legacy["read_at"],10],[prior["read_at"],7],[now,6]])
        for dark in (False, True):
            svg = ElementTree.fromstring(numbers.star_picture(updated,dark))
            self.assertIn("6 GitHub stars",svg.get("aria-label"))
            self.assertEqual(len(svg.findall("{http://www.w3.org/2000/svg}circle")),3)

    def test_star_chart_draws_sampled_segments_and_round_number_axes(self):
        rows = [["2026-01-01T10:00:00Z", 10], ["2026-01-02T11:00:00Z", 8],
                ["2026-01-05T12:00:00Z", 7], ["2026-01-06T12:00:00Z", 9]]
        history = {"rows":rows, "count":9, "observed_at":rows[-1][0]}
        ns = {"s":"http://www.w3.org/2000/svg"}
        for dark, bg, dye in [(False, "#ffffff", "#dc2626"), (True, "#0d1117", "#ff7b72")]:
            svg = ElementTree.fromstring(numbers.star_picture(history, dark))
            self.assertEqual(svg.find("s:rect", ns).get("fill"), bg)
            self.assertIn("9 GitHub stars", svg.get("aria-label"))
            self.assertIn(rows[-1][0].replace("T", " ").replace("Z", " UTC"), svg.get("aria-label"))
            texts = [node.text for node in svg.findall("s:text", ns)]
            self.assertTrue({"0", "2", "4", "6", "8", "10", "Date (UTC)"}.issubset(texts))
            series = svg.find("s:path[@data-series='stars']", ns)
            self.assertEqual(series.get("stroke"), dye)
            points = svg.findall("s:circle", ns)
            self.assertEqual(len(points), len(rows))
            positions = [(float(p.get("cx")), float(p.get("cy"))) for p in points]
            self.assertEqual(series.get("d"), "".join(
                f"{move}{x:.1f} {y:.1f}" for move, (x,y) in zip("MLML", positions)))
            self.assertGreater(positions[1][1], positions[0][1])  # observed decline
            self.assertLess(positions[3][1], positions[2][1])     # observed rise
            self.assertGreater(positions[2][0]-positions[1][0], 2*(positions[1][0]-positions[0][0]))
            self.assertIn("gaps are not measured", svg.get("aria-label"))

    def test_star_chart_handles_a_single_zero_and_large_count(self):
        at = "2026-01-05T14:00:00Z"
        ns = {"s":"http://www.w3.org/2000/svg"}
        for value in (0, 2**53 - 1):
            svg = ElementTree.fromstring(numbers.star_picture({"rows":[[at,value]], "count":value, "observed_at":at}))
            dots = svg.findall("s:circle", ns)
            self.assertEqual(len(dots), 1)
            self.assertEqual(dots[0].get("cx"), "263.0")
            self.assertTrue(svg.find("s:path[@data-series='stars']", ns).get("d").startswith("M"))
            self.assertNotIn("L", svg.find("s:path[@data-series='stars']", ns).get("d"))
            self.assertEqual(sum(node.text == at[:10] for node in svg.findall("s:text", ns)), 1)
            self.assertIn(f"{value:,} GitHub stars", svg.get("aria-label"))

    def test_star_history_rejects_wrong_repo_missing_and_malformed_counts(self):
        at = "2026-01-05T12:00:00Z"
        invalid = {"version":1,"repository":"elsewhere/repo","branch":"main","read_at":at,"stars":99}
        with patch.object(numbers,"published",return_value=json.dumps(invalid)), patch.object(numbers,"git",side_effect=numbers.Stop("missing history")):
            self.assertEqual(numbers.star_receipt(REPO,"main",0,at)["rows"],[[at,0]])
            for value in (True,-1,None,"2"):
                with self.assertRaises(numbers.Stop):
                    numbers.star_receipt(REPO,"main",value,at)
        bad = invalid | {"repository":REPO,"stars":3,"star_history":{"kind":"observed_github_counts","observed_at":at,"count":3,"rows":[[at,4]]}}
        with patch.object(numbers,"published",return_value=json.dumps(bad)), patch.object(numbers,"git",side_effect=numbers.Stop("missing history")):
            self.assertEqual(numbers.star_receipt(REPO,"main",2,at)["rows"],[[at,2]])

    def test_a_request_is_proven_by_what_had_passed_before_the_merge(self):
        merged = "2026-01-02T12:00:00Z"
        old = {"context": "ci/other", "state": "SUCCESS", "createdAt": PASSED}
        for checks, required, names in (
                ([run("A"), run("B", "NEUTRAL")], (), ["A"]), ([run("A"), run("B", "FAILURE")], (), []), ([run("A"), run("B", None, None)], (), []),
                ([run("A", "SKIPPED")], (), []), ([run("A", at="2026-01-02T12:00:01Z")], (), []), ([], (), []), (None, (), []),
                ([old], (), []), ([old], ("ci/other",), ["ci/other"]), ([run("A", workflow=False)], (), []),
                ([run("A"), run("B", "FAILURE")], ("A",), ["A"]), ([run("A"), run("B")], ("B", "C"), ["B"]),
                # The merge began this one, such as to clear a cache. Required, it had not passed yet.
                ([run("A"), run("B", at="2026-01-02T12:01:00Z", began="2026-01-02T12:00:09Z")], (), ["A"]),
                ([run("A"), run("B", at="2026-01-02T12:01:00Z", began="2026-01-02T12:00:09Z")], ("B",), []),
                # GitHub shows a hundred of them. One that nobody read can have failed.
                ([run("A")] * 99 + [run("B")], ("B",), ["B"]), ([run("A")] * 99 + [run("B"), run("B", "FAILURE")], ("B",), []),
                ([run("A")] * 100 + [run("B", "FAILURE")], ("B",), [])):
            self.assertEqual(numbers.passed(request(1, "m", merged, checks), set(required)), names, (checks, required))

    def test_a_worker_has_the_name_of_its_agent(self):
        agents = numbers.Agents(json.loads((HERE / "agents.json").read_text(encoding="utf-8")))
        for name, agent in (("claude", "claude"), ("opus-high", "claude"), ("agy", "agy"), ("devin-muse", "devin"), ("grok-bot", "grok-bot"),
                            ("grokker", "grokker"), ("qwen-code-2", "qwen-code")):
            self.assertEqual(agents.worker(name), agent)
        self.assertEqual(agents.told("grokker", 3), {"id": "grokker", "name": "grokker", "mark": None, "changes": 3})
        # Anybody can write such a line, and its words go on a page.
        for name, agent in (("Claude <ann@example.com>", "Claude"), ("Claude <noreply@anthropic.com>", "claude"),
                            ("ann@example.com", None), ("<ann@example.com>", None), ("[here](https://example.com)", None)):
            self.assertEqual(agents.worker(name), agent)
        # Codex puts its own address into the commits it makes, and its account has its name.
        for who in ("Codex <codex@openai.com>", "Codex <noreply@openai.com>", "codex", "Codex <7+codex@users.noreply.github.com>"):
            self.assertEqual(agents.signed(who), "codex", who)
        # A person can have the name of an agent.
        self.assertIsNone(agents.signed("Claude <claude@example.com>"))
        self.assertIsNone(agents.signed("Codex <codex@example.com>"))
        self.assertIsNone(agents.signed("claude-dupont"))

    def test_a_name_that_cannot_go_on_the_page_is_left_out(self):
        agents = numbers.Agents(json.loads((HERE / "agents.json").read_text(encoding="utf-8")))
        rows = {"one": "one\t1\t\t\t\tkim\tcodex", "two": "two\t2\t\t\t\tkim\t-private"}
        line = [{"commit": "one", "changes": [1]}, {"commit": "two", "changes": [1, 2]}]
        found = numbers.lenders(rows, line, agents)
        self.assertEqual(found, [{"login": "kim", "requests": 2, "changes": 3, "agents": ["Codex"]}])

    def test_the_curve_has_a_readable_number_of_steps(self):
        start = numbers.seconds("2026-01-01T09:30:00Z")
        for days, step, first, count in ((1, "hour", "2026-01-01T09:00:00Z", 26), (100, "day", "2026-01-01T00:00:00Z", 102),
                                         (3650, "week", "2025-12-29T00:00:00Z", 523)):
            found = numbers.curve(start, start + days * numbers.DAY, [start], None)
            self.assertEqual((found["step"], len(found["rows"])), (step, count))
            self.assertEqual((found["rows"][0], found["rows"][-1][1:]), ([first, 0, None], [1, None]))

    def test_pace_has_exact_quarter_hours_and_no_invented_changes(self):
        at = numbers.seconds("2026-01-01T09:00:00Z")
        landed = [at, at + 899, at + 900, at + 1800, at + 1800, at + 7200]
        checked = [at + 899, at + 1800, at + 7200]
        found = numbers.pace(landed, checked, at + 7200)
        self.assertEqual(found, {"bucket_seconds": 900, "rows": [
            [at, 2, 1], [at + 900, 1, 0], [at + 1800, 2, 1], [at + 7200, 1, 1]]})
        self.assertEqual(sum(row[1] for row in found["rows"]), len(landed))
        self.assertEqual(sum(row[2] for row in found["rows"]), len(checked))
        self.assertEqual(numbers.pace([], [], at), {"bucket_seconds": 900, "rows": []})
        report = {"read_at": numbers.stamp(at + 7200), "pace": found}
        bins = numbers.recent_pace(report)
        self.assertEqual(len(bins), 48)
        self.assertEqual(bins[-1], [1, 1])  # The current, partial bucket includes its boundary.
        self.assertEqual(bins[-4], [2, 1])
        self.assertEqual(bins[-5], [3, 1])
        self.assertEqual(bins[-3:-1], [[0, 0], [0, 0]])

    def test_a_day_of_more_than_a_month_ago_is_one_row_so_that_the_website_can_read_it_for_years(self):
        now, day = numbers.seconds("2026-03-01T12:00:00Z"), numbers.DAY
        month = numbers.seconds("2026-01-30T00:00:00Z")
        landed = [month - day + 900, month - 900, month - 1, month, month + 900, now]
        found = numbers.pace(landed, [month - 1, month + 900], now)["rows"]
        # The row stands at the first quarter-hour of that day in which something landed.
        self.assertEqual(found, [[month - day + 900, 3, 1], [month, 1, 0], [month + 900, 1, 1], [now, 1, 0]])
        years = range(now - 3650 * day, now, 900)
        found = numbers.pace(years, years, now)["rows"]
        self.assertLess(len(found), 7000)
        self.assertEqual(sum(row[1] for row in found), len(years))
        # The website shows quarter-hours, half-hours and hours for 30 days at most.
        self.assertEqual([at for at, _, _ in found if at >= now - 30 * day], list(range(now - 30 * day, now, 900)))

    def test_the_picture_says_the_number_in_both_themes(self):
        def shown(**more):
            all = {"started_at": "2026-01-01T09:00:00Z", "read_at": "2026-01-03T00:00:00Z", "changes": 1500, "verified": 1234, "verified_since": "2026-01-02T00:00:00Z",
                   "history": {"rows": [["2026-01-01T00:00:00Z", 0, 0, 0], ["2026-01-02T00:00:00Z", 900, 0, 0], ["2026-01-03T00:00:00Z", 1500, 1234, 1]]}} | more
            both = [ElementTree.fromstring(numbers.picture(all, dark)) for dark in (False, True)]
            colors = [{part.get(name) for part in one.iter() for name in ("fill", "stroke")} - {None, "none"} for one in both]
            self.assertFalse(colors[0] & colors[1])
            words = [[part.text for part in one.iter() if part.text] for one in both]
            self.assertEqual(*words)
            self.assertEqual(both[0].get("aria-label"), " ".join(words[0][:3]))
            return words[0]

        self.assertEqual(shown(), ["1,234", "verified changes", "of 1,500 since January 1, 2026", "January 1, 2026", "January 3, 2026"])
        self.assertEqual(shown(verified=0, verified_since=None)[:3], ["1,500", "changes", "since January 1, 2026"])
        # Nobody knows any more what came before the first check that is known.
        self.assertEqual(shown(started_at="2024-01-01T09:00:00Z")[1:4], ["verified changes", "since January 2, 2026", "January 2, 2026"])


def repair(number, opened, closed=None, title="Repair main", **more):
    return {"number": number, "title": title, "created_at": opened, "closed_at": closed,
            "state": "closed" if closed else "open", "user": {"login": "github-actions[bot]"},
            "author_association": "NONE", **more}


class RedMain(unittest.TestCase):
    start = numbers.seconds("2026-01-01T09:00:00Z")

    def days(self, issues, now=NOW):
        found = numbers.red_main(issues, self.start, now)
        self.assertEqual(found["kind"], "repair_main_issues")
        return found, {row[0]: row[1] for row in found["days"]}

    def test_a_day_without_red_one_repair_and_two_repairs(self):
        issues = [
            repair(2, "2026-01-02T10:00:00Z", "2026-01-02T11:00:00Z"),
            repair(3, "2026-01-03T01:00:00Z", "2026-01-03T02:00:00Z"),
            repair(4, "2026-01-03T03:00:00Z", "2026-01-03T03:30:00Z"),
            repair(9, "2026-01-02T00:00:00Z", "2026-01-04T00:00:00Z", title="Not a repair"),
            repair(8, "2026-01-04T00:00:00Z", "2026-01-04T01:00:00Z", pull_request={"url": "https://example.com"}),
        ]
        found, days = self.days(issues)
        self.assertEqual(days["2026-01-01"], 0)
        self.assertEqual(days["2026-01-02"], 3600)
        self.assertEqual(days["2026-01-03"], 5400)
        self.assertEqual(days["2026-01-04"], 0)
        self.assertEqual(days["2026-01-05"], 0)
        self.assertEqual([one["number"] for one in found["issues"]], [2, 3, 4])
        self.assertEqual(found["issues"][0], {"number": 2, "created_at": "2026-01-02T10:00:00Z",
                                              "closed_at": "2026-01-02T11:00:00Z"})

    def test_only_the_project_itself_says_that_main_is_red(self):
        issues = [
            repair(2, "2026-01-02T10:00:00Z", "2026-01-02T11:00:00Z", user={"login": "ann"}, author_association="OWNER"),
            repair(3, "2026-01-03T01:00:00Z", "2026-01-04T02:00:00Z", user={"login": "stranger"}),
            repair(4, "2026-01-03T01:00:00Z", "2026-01-04T02:00:00Z", user=None),
        ]
        found, days = self.days(issues)
        self.assertEqual([one["number"] for one in found["issues"]], [2])
        self.assertEqual(days["2026-01-03"], 0)

    def test_an_open_repair_counts_until_the_count_and_a_span_splits_at_midnight(self):
        issues = [repair(5, "2026-01-04T23:00:00Z")]
        found, days = self.days(issues)
        self.assertEqual(days["2026-01-04"], 3600)
        self.assertEqual(days["2026-01-05"], 12 * 3600)
        self.assertIsNone(found["issues"][0]["closed_at"])
        spanned, split = self.days([repair(6, "2026-01-02T23:00:00Z", "2026-01-03T01:00:00Z")])
        self.assertEqual(split["2026-01-02"], 3600)
        self.assertEqual(split["2026-01-03"], 3600)
        self.assertEqual(spanned["issues"][0]["closed_at"], "2026-01-03T01:00:00Z")

    def test_public_numbers_publish_daily_red_main_from_repair_issues(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        project = Project(room.name)
        project.answers[f"repos/{REPO}/issues?state=all&per_page=100"] = [
            repair(2, "2026-01-02T10:00:00Z", "2026-01-02T11:00:00Z"),
            repair(3, "2026-01-03T01:00:00Z", "2026-01-03T02:00:00Z"),
            repair(4, "2026-01-03T03:00:00Z", "2026-01-03T03:30:00Z"),
        ]
        found = project.main()
        days = {row[0]: row[1] for row in found["red_main"]["days"]}
        self.assertEqual((days["2026-01-01"], days["2026-01-02"], days["2026-01-03"]), (0, 3600, 5400))
        self.assertEqual([one["number"] for one in found["red_main"]["issues"]], [2, 3, 4])
        self.assertTrue(any(words[3] == f"repos/{REPO}/issues?state=all&per_page=100" for words in project.asked))

    def test_older_counts_without_red_main_still_load(self):
        prior = {"version": 1, "repository": numbers.SPOOL_REPO, "branch": "main",
                 "commit": "c" * 40, "read_at": numbers.stamp(NOW - numbers.HOUR),
                 "started_at": numbers.stamp(NOW - 2 * numbers.DAY), "changes": 5, "verified": 4}
        self.assertNotIn("red_main", prior)
        run = {"id": 123, "workflow_id": numbers.VERIFY_WORKFLOW, "name": "Verify",
               "path": ".github/workflows/ci.yml", "event": "push", "status": "completed",
               "conclusion": "success", "head_branch": "main", "head_sha": "a" * 40,
               "repository": {"full_name": numbers.SPOOL_REPO},
               "head_repository": {"full_name": numbers.SPOOL_REPO}}

        def git(*args):
            if args == ("rev-parse", "--verify", "HEAD"):
                return "a" * 40
            if args == ("rev-parse", "--verify", "refs/remotes/origin/main"):
                return "a" * 40
            if args == ("merge-base", "--is-ancestor", prior["commit"], "a" * 40):
                return ""
            raise AssertionError(args)

        with patch.object(numbers, "git", git), patch.object(numbers, "published", return_value=json.dumps(prior)), patch.object(numbers, "verify_receipt", return_value=run):
            self.assertEqual(numbers.bound_receipt(numbers.SPOOL_REPO, "a" * 40, "123", NOW), prior)
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        project = Project(room.name)
        old = {"version": 1, "repository": REPO, "branch": "main", "read_at": "2026-01-04T12:00:00Z", "stars": 2}

        def published(name):
            return json.dumps(old) if name == numbers.NUMBERS else ""

        with patch.object(numbers, "published", published):
            found = project.main()
        self.assertEqual(found["stars"], 2)
        self.assertIn("red_main", found)
        self.assertEqual({row[0]: row[1] for row in found["red_main"]["days"]}["2026-01-01"], 0)


class ReleaseWait(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.project = Project(room.name)

    def wait(self, *releases):
        self.project.answers[f"repos/{REPO}/releases?per_page=100"] = [release(*one) for one in releases]
        found = self.project.main()
        return found["minutes_to_release"], found["changes_not_released"]

    def tag(self, name, commit):
        self.project.git("tag", name, commit, cwd=self.project.clone)

    def test_a_change_waits_until_the_first_release_that_has_it(self):
        first, late, squashed, lent = self.project.merges
        # The four changes up to January 2 at 12:00 were released that day, after 30, 29, 3 and 3 hours.
        self.assertEqual(self.wait(("v1", "2026-01-02T15:00:00Z")), (16 * 60, 3))
        # The two of January 3 came out a day and an hour later, after 25 and 24 hours. One is not released yet.
        self.tag("v2", squashed)
        both = [("v2", "2026-01-04T13:00:00Z"), ("v1", "2026-01-02T15:00:00Z")]
        self.assertEqual(self.wait(*both), ((25 + 24) * 60 // 2, 1))
        # A repair of the old release has nothing new, and what was released stays released at its first time.
        self.tag("v1.1", late)
        self.assertEqual(self.wait(("v1.1", "2026-01-05T09:00:00Z"), *both), ((25 + 24) * 60 // 2, 1))
        # Once the last one is released too, after 21 hours, nothing waits.
        self.tag("v3", lent)
        self.assertEqual(self.wait(("v3", "2026-01-05T09:00:00Z"), *both), (24 * 60, 0))

    def test_only_a_published_release_ends_the_wait(self):
        self.assertEqual(self.wait(), (None, 7))
        self.assertEqual(self.wait(("v1", None), ("v1", "2026-01-02T15:00:00Z", True)), (None, 7))

    def test_a_release_from_a_branch_that_lands_later_was_no_wait(self):
        self.tag("v3", self.project.merges[-1])
        self.assertEqual(self.wait(("v3", "2026-01-01T08:00:00Z")), (0, 0))

    def test_without_the_tag_of_a_release_nobody_can_tell(self):
        self.assertEqual(self.wait(("v9", "2026-01-05T09:00:00Z"), ("v1", "2026-01-02T15:00:00Z")), (None, None))


if __name__ == "__main__":
    unittest.main()
