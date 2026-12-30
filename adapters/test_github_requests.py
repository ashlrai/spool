"""Drafts from GitHub mentions and opened pull requests. Made-up events only; no network,
no real account and nothing outside a temporary folder."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import github_requests

REPO = "o/r"
AT = "2026-12-30T01:00:{n:02d}Z"
MISSION = {"version": 1, "family": "requests", "root": ".",
           "files": ["a.txt"], "writable": ["a.txt"], "verify": ["true"], "budget": 1}
GOAL = {"mention": "Answer the request below.", "pull_request": "Review the pull request below."}


def comment(number, login, association, body, at, event_id, user_type="User", on_pr=False):
    issue = {"number": number}
    if on_pr:
        issue["pull_request"] = {"url": f"https://api.github.com/repos/{REPO}/pulls/{number}"}
    return {"id": str(event_id), "type": "IssueCommentEvent", "created_at": at,
            "payload": {"action": "created", "issue": issue,
                        "comment": {"body": body, "author_association": association,
                                    "html_url": f"https://github.com/{REPO}/issues/{number}#c{event_id}",
                                    "user": {"login": login, "type": user_type}}}}


def opened(number, login, at, event_id, action="opened", head_repo=None, fork=False):
    head_repo = REPO if head_repo is None else head_repo
    return {"id": str(event_id), "type": "PullRequestEvent", "created_at": at,
            "payload": {"action": action, "number": number,
                        "pull_request": {"number": number, "title": f"Change {number}",
                                         "html_url": f"https://github.com/{head_repo}/pull/{number}",
                                         "user": {"login": login, "type": "User"},
                                         "head": {"ref": "work",
                                                  "repo": {"full_name": head_repo, "fork": fork}}}}}


def stream(*pages):
    """What saved pages look like on standard input: one JSON list per page."""
    return "\n".join(json.dumps(page) for page in pages).encode()


class GitHubRequestsTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.drafts = self.root / "drafts"

    def configure(self, limit=4, kinds=("mention", "pull_request"), **more):
        templates = {}
        for kind in kinds:
            (self.root / f"{kind}.json").write_text(json.dumps(dict(MISSION, goal=GOAL[kind])))
            templates[kind] = f"{kind}.json"
        config = {"repository": REPO, "name": "spool", "limit": limit,
                  "templates": templates, "drafts": "drafts", **more}
        path = self.root / "requests.json"
        path.write_text(json.dumps(config))
        return github_requests.configure(str(path))

    def poll(self, raw, since=None):
        cfg = self.configure()
        return github_requests.process(cfg, raw, since)

    def names(self):
        return sorted(path.name for path in self.drafts.iterdir()) if self.drafts.exists() else []

    def read(self, name):
        return json.loads((self.drafts / name).read_text())

    def test_two_pages_produce_a_mention_and_a_pull_request_draft(self):
        raw = stream([comment(12, "maintainer", "MEMBER", "spool look at this", AT.format(n=1), 11)],
                     [opened(13, "teammate", AT.format(n=2), 12)])
        result = self.poll(raw, since="2026-12-30")
        self.assertEqual(result["drafts"], ["mention-12-11.json", "pull_request-13-12.json"])
        self.assertEqual(result["reported"], [])
        mention = self.read("mention-12-11.json")
        self.assertIn(GOAL["mention"], mention["goal"])
        self.assertIn("@maintainer", mention["goal"])
        self.assertIn("o/r#12", mention["goal"])
        self.assertIn("> spool look at this", mention["goal"])
        for key in MISSION:
            if key != "goal":
                self.assertEqual(mention[key], MISSION[key])
        request = self.read("pull_request-13-12.json")
        self.assertIn("opened pull request o/r#13", request["goal"])
        self.assertIn(f"https://github.com/{REPO}/pull/13", request["goal"])
        self.assertIn("not fetched or run", request["goal"])

    def test_a_repeated_run_produces_none(self):
        raw = stream([opened(13, "teammate", AT.format(n=1), 12)])
        self.assertEqual(self.poll(raw, since="2026-12-30")["drafts"], ["pull_request-13-12.json"])
        self.assertEqual(self.poll(raw), {"version": 1, "drafts": [], "reported": [],
                                         "waiting": 0, "primed": False})

    def test_strangers_bots_and_forks_produce_none(self):
        raw = stream([
            comment(12, "stranger", "NONE", "spool do this", AT.format(n=1), 11),
            comment(12, "visitor", "CONTRIBUTOR", "spool do this", AT.format(n=2), 12),
            comment(12, "dependabot[bot]", "COLLABORATOR", "spool do this", AT.format(n=3), 13,
                    user_type="User"),
            comment(12, "some-bot", "MEMBER", "spool do this", AT.format(n=4), 14, user_type="Bot"),
            comment(12, "maintainer", "MEMBER", "nothing about it", AT.format(n=5), 15),
            opened(13, "stranger", AT.format(n=6), 16, head_repo="stranger/r", fork=True),
            opened(14, "stranger", AT.format(n=7), 17, head_repo="stranger/r", fork=False),
        ])
        result = self.poll(raw, since="2026-12-30")
        self.assertEqual(result["drafts"], [])
        self.assertEqual(result["reported"], [{"kind": "pull_request", "why": "fork",
                                               "number": 13, "by": "stranger"},
                                              {"kind": "pull_request", "why": "fork",
                                               "number": 14, "by": "stranger"}])
        self.assertEqual(self.names(), [])
        # They were still consumed: the cursor passed them.
        self.assertEqual(self.poll(raw)["drafts"], [])

    def test_a_limit_of_one_writes_all_three_over_three_runs(self):
        raw = stream([
            comment(11, "maintainer", "MEMBER", "spool first", AT.format(n=1), 11),
            opened(12, "teammate", AT.format(n=2), 12),
            comment(13, "owner", "OWNER", "spool third", AT.format(n=3), 13, on_pr=True),
        ])
        cfg = self.configure(limit=1)
        first = github_requests.process(cfg, raw, "2026-12-30")
        self.assertEqual(first["drafts"], ["mention-11-11.json"])
        self.assertEqual(first["waiting"], 2)
        second = github_requests.process(self.configure(limit=1), raw)
        self.assertEqual(second["drafts"], ["pull_request-12-12.json"])
        self.assertEqual(second["waiting"], 1)
        third = github_requests.process(self.configure(limit=1), raw)
        self.assertEqual(third["drafts"], ["mention-13-13.json"])
        self.assertEqual(third["waiting"], 0)
        self.assertEqual(github_requests.process(self.configure(limit=1), raw)["drafts"], [])
        self.assertEqual(self.names(), ["mention-11-11.json", "mention-13-13.json",
                                        "pull_request-12-12.json"])

    def test_the_first_run_without_since_writes_nothing(self):
        raw = stream([comment(11, "maintainer", "MEMBER", "spool first", AT.format(n=1), 11),
                      opened(12, "teammate", AT.format(n=2), 12)])
        result = self.poll(raw)
        self.assertEqual(result["primed"], True)
        self.assertEqual(result["drafts"], [])
        self.assertEqual(self.names(), [])
        # A second run sees only what is newer than where the first started.
        self.assertEqual(self.poll(raw)["drafts"], [])
        later = stream([*json.loads(raw.splitlines()[0]),
                        comment(14, "maintainer", "MEMBER", "spool later", AT.format(n=9), 14)])
        self.assertEqual(self.poll(later)["drafts"], ["mention-14-14.json"])

    def test_a_mention_on_a_pull_request_comment_counts(self):
        raw = stream([comment(13, "teammate", "COLLABORATOR", "@spool please", AT.format(n=1), 11,
                              on_pr=True)])
        self.assertEqual(self.poll(raw, since="2026-12-30")["drafts"], ["mention-13-11.json"])

    def test_other_actions_and_unchosen_kinds_give_nothing(self):
        raw = stream([opened(13, "teammate", AT.format(n=1), 11, action="closed"),
                      opened(14, "teammate", AT.format(n=2), 12, action="reopened")])
        self.assertEqual(self.poll(raw, since="2026-12-30")["drafts"], [])
        cfg = self.configure(kinds=("mention",))
        result = github_requests.process(cfg, stream([opened(15, "teammate", AT.format(n=3), 13)]),
                                         "2026-12-30")
        self.assertEqual(result["drafts"], [])
        self.assertEqual(result["reported"], [])
        cfg = self.configure(kinds=("pull_request",))
        result = github_requests.process(
            cfg, stream([comment(16, "owner", "OWNER", "spool hi", AT.format(n=4), 14)]),
            "2026-12-30")
        self.assertEqual(result["drafts"], [])

    def test_the_same_event_read_twice_gives_the_same_draft(self):
        event = comment(11, "maintainer", "MEMBER", "spool first", AT.format(n=1), 11)
        raw = stream([event], [event])
        self.assertEqual(self.poll(raw, since="2026-12-30")["drafts"], ["mention-11-11.json"])
        self.assertEqual(self.names(), ["mention-11-11.json"])
        # With the cursor lost, --since finds the draft already there.
        (self.root / "requests.json.cursor").unlink()
        result = self.poll(raw, since="2026-12-30")
        self.assertEqual(result["drafts"], [])
        self.assertEqual(self.names(), ["mention-11-11.json"])

    def test_quoted_words_are_printable_and_bounded(self):
        body = "spool fix this\x1b[2K\u200b " + "and more " * 1000
        raw = stream([comment(11, "maintainer", "MEMBER", body, AT.format(n=1), 11)])
        self.assertEqual(self.poll(raw, since="2026-12-30")["drafts"], ["mention-11-11.json"])
        goal = self.read("mention-11-11.json")["goal"]
        self.assertTrue(goal.isprintable() or "\n" in goal)
        self.assertNotIn("\x1b", goal)
        self.assertNotIn("\u200b", goal)
        self.assertLessEqual(len(goal), github_requests.LONGEST)

    def test_fetch_asks_gh_for_the_events(self):
        calls = []
        pages = stream([opened(13, "teammate", AT.format(n=1), 12)])

        def gh(argv, **options):
            calls.append(argv)
            return subprocess.CompletedProcess(argv, 0, stdout=pages)

        self.configure()
        with patch.object(github_requests.subprocess, "run", gh), \
                patch("sys.stdout"):
            github_requests.main([str(self.root / "requests.json"), "--fetch", "--since",
                                  "2026-12-30"])
        self.assertEqual(calls[0][:3], ["gh", "api", f"repos/{REPO}/events"])
        self.assertIn("--paginate", calls[0])
        self.assertEqual(self.names(), ["pull_request-13-12.json"])

    def test_a_bad_page_and_a_bad_config_stop_the_run(self):
        config = self.configure()
        with self.assertRaises(github_requests.Failed):
            github_requests.process(config, b"this is not json")
        (self.root / "requests.json").write_text('{"repository": "o/r"}')
        with self.assertRaises(github_requests.Failed):
            github_requests.configure(str(self.root / "requests.json"))


if __name__ == "__main__":
    unittest.main()
