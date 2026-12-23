"""A release states one version everywhere, and never the same one twice."""

from datetime import datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import publish  # noqa: E402

OLD, NEW = "a" * 40, "b" * 40


class PublishTests(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.root = Path(room.name)
        for name in publish.VERSIONED:
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(publish.ROOT / name, self.root / name)
        (self.root / publish.SITE).parent.mkdir()
        (self.root / publish.SITE).write_text("{}", encoding="utf-8")
        (self.root / publish.FORMULA).parent.mkdir()
        self.now = publish.version(self.root)
        self.did, self.tags, self.head = [], {}, NEW
        self.local_tags = {}
        self.rows, self.merges, self.out, self.building = [], [], [], None
        self.stop = self.refused = None
        self.since = "src/main.rs"
        # The website and Homebrew know the last release, unless a test says something else.
        with patch.multiple(publish, ROOT=self.root, commit=lambda title, files, change: change(),
                            checksums=self.sums):
            publish.website(self.draft(f"v{self.now}", False))
            publish.formula(self.draft(f"v{self.now}", False))

    def sums(self, tag):
        found = {}
        for target in publish.PLATFORMS:
            for name in publish.names(tag, target):
                found[name] = hashlib.sha256(name.encode()).hexdigest()
        found["SHA256SUMS"] = hashlib.sha256(tag.encode()).hexdigest()
        return found

    def brew(self):
        return (self.root / publish.FORMULA).read_text(encoding="utf-8")

    def test_one_version_is_written_everywhere(self):
        kept = {n: (self.root / n).read_text().splitlines() for n in publish.VERSIONED}
        publish.bump(self.root, "9.8.7")
        self.assertEqual(publish.version(self.root), "9.8.7")
        for name, lines in kept.items():
            after = (self.root / name).read_text().splitlines()
            changed = [new for old, new in zip(lines, after, strict=True) if old != new]
            self.assertTrue(1 <= len(changed) <= 3 and all("9.8.7" in line for line in changed), (name, changed))
        # The page shows the same version in every shell.
        page = (self.root / "docs/releases.md").read_text(encoding="utf-8")
        self.assertEqual(set(re.findall(r"\bv\d+\.\d+\.\d+", page)), {"v9.8.7"})

    def draft(self, tag, draft=True):
        packages = [name for target in publish.PLATFORMS for name in publish.names(tag, target)]
        return dict(tag_name=tag, draft=draft, prerelease=False, body="Built.", published_at="2026-12-22T10:55:21Z",
                    assets=[dict(name=name, size=len(name), browser_download_url=f"https://example.com/{tag}/{name}")
                            for name in (*packages, "SHA256SUMS", "source", "proof")])

    def site(self):
        return json.loads((self.root / publish.SITE).read_text(encoding="utf-8"))

    def run_all(self, checks="success", every=0):
        def run(*argv, timeout=60):
            self.did.append(" ".join(argv))
            if argv[1] == "rev-parse" and argv[-1].endswith("^{commit}"):
                name = argv[-1][:-len("^{commit}")]
                if name not in self.local_tags:
                    raise publish.ReleaseError("no such tag")
                return self.local_tags[name]
            if argv[1] == "rev-parse":
                return self.head
            if argv[1] == "tag" and argv[2] == "--list":
                return argv[3] if argv[3] in self.local_tags else ""
            if argv[1] == "tag" and argv[2] == "-d":
                del self.local_tags[argv[3]]
                return ""
            if argv[1] == "tag":
                if argv[-2] in self.local_tags:
                    raise publish.ReleaseError("tag already exists")
                self.local_tags[argv[-2]] = argv[-1]
            if argv[1] == "fetch" and self.merges:
                self.head = self.merges.pop(0)
            if argv[1] == "commit" and self.stop:
                raise self.stop
            if argv[1] == "push" and self.refused:
                raise self.refused
            if argv[1] == "reset":
                self.head = argv[-1]
            if argv[1] == "commit":
                self.head = "c" * 40
            if argv[1] == "diff":
                return "" if self.tags.get(argv[3]) == self.head else self.since
            if argv[1] == "ls-remote":
                tag = argv[3].rsplit("/", 1)[1]
                return f"{self.tags[tag]}\trefs/tags/{tag}" if tag in self.tags else ""
            if argv[:3] == ("gh", "workflow", "run"):
                self.rows.insert(0, self.draft(argv[-1].split("=")[1]))
            return ""

        def api(route):
            if route.startswith("/releases"):
                return self.rows
            begun = any("workflow run" in d for d in self.did)
            if self.building and OLD in route:
                return dict(workflow_runs=[dict(id=1 + begun, html_url="u", **self.building)])
            made = "ci.yml" in route or begun
            return dict(workflow_runs=[dict(id=1 + made, status="completed", conclusion=checks, html_url="u")] if made else [])

        def edit(argv, **_):
            self.out.append(argv[3])
            row = next(r for r in self.rows if r["tag_name"] == argv[3])
            row.update(draft=False, published_at=datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"))

        with patch.multiple(publish, ROOT=self.root, run=run, api=api, say=lambda _: None,
                            checksums=self.sums), \
                patch.object(publish.subprocess, "run", side_effect=edit) as edited:
            publish.publish(None, every)
        return edited.call_args[0][0] if edited.called else None

    def test_a_new_version_is_checked_tagged_built_and_published(self):
        done = self.run_all()
        self.assertEqual(done[3], f"v{self.now}")
        self.assertIn("--draft=false", done)
        order = [next(i for i, d in enumerate(self.did) if part in d)
                 for part in ("git tag", "git push", "gh workflow run")]
        self.assertEqual(order, sorted(order))

    def test_a_merge_while_the_checks_run_is_taken_along(self):
        self.merges = [NEW, OLD]
        self.assertEqual(self.run_all()[3], f"v{self.now}")
        self.assertEqual([d for d in self.did if "git tag -m" in d], [f"git tag -m Spool v{self.now} v{self.now} {OLD}"])

    def test_a_version_that_is_taken_moves_on(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        done = self.run_all()
        self.assertEqual(done[3], f"v{publish.successor(self.now)}")
        self.assertTrue(any(d.startswith("git push --quiet origin HEAD:main") for d in self.did))

    def test_a_draft_without_a_tag_is_not_used_for_the_next_version(self):
        tag = f"v{self.now}"
        taken = f"v{publish.successor(self.now)}"
        free = f"v{publish.successor(publish.successor(self.now))}"
        self.rows = [self.draft(taken), self.draft(tag, False)]
        self.tags = {tag: OLD}
        self.run_all()
        self.assertEqual(self.out, [free])

    def test_a_draft_without_a_tag_is_not_published(self):
        self.rows = [self.draft(f"v{self.now}")]
        self.run_all()
        self.assertEqual(self.out, [f"v{publish.successor(self.now)}"])

    def test_nothing_new_does_nothing_and_failed_checks_stop_it(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": NEW}
        self.assertIsNone(self.run_all())
        self.assertFalse([d for d in self.did if "push" in d or "workflow" in d])
        self.rows, self.tags = [], {}
        with self.assertRaisesRegex(publish.ReleaseError, "the checks on main ended with failure"):
            self.run_all("failure")
        self.assertFalse([d for d in self.did if "git tag" in d])

    def test_the_list_of_releases_is_read_once_when_nothing_is_new(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": NEW}
        with patch.object(publish, "releases", wraps=publish.releases) as read:
            self.assertIsNone(self.run_all())
        self.assertEqual(read.call_count, 1)

    def test_a_young_release_is_not_followed_by_another_at_once(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        for hours, published in ((23, False), (25, True)):
            out = datetime.now(timezone.utc) - timedelta(hours=hours)
            self.rows[0]["published_at"] = out.strftime("%Y-%m-%dT%H:%M:%SZ")
            self.assertEqual(self.run_all(every=24) is not None, published)

    def test_a_release_by_another_run_during_the_checks_is_not_followed_at_once(self):
        tag, after = f"v{self.now}", f"v{publish.successor(self.now)}"
        self.rows, self.tags = [self.draft(tag, False)], {tag: OLD}
        now = datetime.now(timezone.utc)
        self.rows[0]["published_at"] = (now - timedelta(hours=25)).strftime("%Y-%m-%dT%H:%M:%SZ")
        self.merges = [NEW, "d" * 40]

        def wait(*_):
            self.tags[after] = "c" * 40
            self.rows.insert(0, self.draft(after, False))
            self.rows[0]["published_at"] = now.strftime("%Y-%m-%dT%H:%M:%SZ")

        with patch.object(publish, "wait", wait):
            self.run_all(every=24)
        self.assertEqual(self.out, [])
        self.assertFalse([d for d in self.did if "git tag" in d or "gh workflow run" in d])

    def test_a_release_that_is_being_built_is_finished_before_the_next(self):
        tag, after = f"v{self.now}", f"v{publish.successor(self.now)}"
        self.tags, self.building = {tag: OLD}, dict(status="in_progress", conclusion=None)
        self.assertIsNone(self.run_all(every=24))
        self.assertFalse([d for d in self.did if "push" in d or "workflow" in d])
        # Whoever began it is gone. It goes out, and only then what came since.
        self.building = dict(status="completed", conclusion="success")
        self.rows = [self.draft(tag)]
        self.run_all(every=24)
        self.assertEqual(self.out, [tag])
        self.rows[0].update(draft=True)
        self.run_all()
        self.assertEqual(self.out, [tag, tag, after])

    def test_a_release_that_could_not_be_built_is_skipped(self):
        self.tags = {f"v{self.now}": OLD}
        self.building = dict(status="completed", conclusion="failure")
        self.run_all(every=24)
        self.assertEqual(self.out, [f"v{publish.successor(self.now)}"])

    def test_a_draft_that_somebody_deleted_is_built_again(self):
        self.head, self.tags = OLD, {f"v{self.now}": OLD}
        self.building = dict(status="completed", conclusion="success")
        self.run_all()
        self.assertEqual(self.out, [f"v{self.now}"])
        self.assertEqual(len([d for d in self.did if "gh workflow run" in d]), 1)

    def test_a_finished_draft_is_only_published(self):
        self.rows, self.tags = [self.draft(f"v{self.now}")], {f"v{self.now}": NEW}
        self.assertEqual(self.run_all()[3], f"v{self.now}")
        self.assertFalse([d for d in self.did if "workflow" in d or "git tag" in d])

    def test_a_stop_before_the_commit_puts_every_version_back(self):
        original = {name: (self.root / name).read_bytes() for name in publish.VERSIONED}
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        for self.stop in (publish.ReleaseError("git commit failed"), KeyboardInterrupt()):
            with self.assertRaises(type(self.stop)):
                self.run_all()
            self.assertEqual({name: (self.root / name).read_bytes() for name in original}, original)
        self.stop = None
        with patch.object(publish, "check_versions", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                self.run_all()
        self.assertEqual({name: (self.root / name).read_bytes() for name in original}, original)
        self.assertFalse([d for d in self.did if "git add" in d or "git push" in d])

    def test_a_refused_push_leaves_no_commit_behind(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        self.refused = publish.ReleaseError("git push failed")
        with self.assertRaisesRegex(publish.ReleaseError, "git push failed"):
            self.run_all()
        self.assertTrue([d for d in self.did if "git commit" in d])
        self.assertEqual(self.head, NEW)
        self.assertFalse([d for d in self.did if "git tag" in d or "gh workflow run" in d])

    def test_the_website_leads_to_a_release_as_soon_as_it_is_public(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        new = publish.successor(self.now)
        self.assertEqual(self.run_all()[3], f"v{new}")
        site = self.site()
        self.assertEqual((site["version"], site["date"], site["notarized"]),
                         (new, self.rows[0]["published_at"][:10], False))
        self.assertEqual({target: app["url"] for target, app in site["apps"].items()},
                         {target: f"https://example.com/v{new}/{publish.names(f'v{new}', target)[1]}"
                          for target in publish.PLATFORMS})
        # Last of all, on the newest main, and under a name that the list of changes leaves out.
        self.assertEqual([d for d in self.did if d.startswith(("git fetch --quiet --tags", "git commit", "git push"))][-5:],
                         ["git fetch --quiet --tags origin main",
                          f"git commit --quiet -m Spool v{new} on the website -- {publish.SITE}",
                          "git push --quiet origin HEAD:main",
                          f"git commit --quiet -m Spool v{new} in Homebrew -- {publish.FORMULA}",
                          "git push --quiet origin HEAD:main"])
        text = self.brew()
        self.assertIn(f"v{new}", text)
        for target in (t for _, _, t in publish.BREW):
            name = publish.names(f"v{new}", target)[0]
            self.assertIn(self.sums(f"v{new}")[name], text)
            self.assertIn(name, text)

    def test_a_website_that_was_cut_off_is_finished_by_the_next_run(self):
        new = publish.successor(self.now)
        self.rows, self.tags = [self.draft(f"v{new}", False)], {f"v{new}": NEW}
        self.refused = publish.ReleaseError("git push failed")
        with self.assertRaisesRegex(publish.ReleaseError, "git push failed"):
            self.run_all(every=24)
        self.assertEqual(self.head, NEW)
        # Git takes the commit back. Here nobody did.
        (self.root / publish.SITE).write_text("{}", encoding="utf-8")
        self.refused, self.since = None, ""
        for commits in (1, 0):
            self.did.clear()
            self.assertIsNone(self.run_all(every=24))
            self.assertEqual(self.site()["version"], new)
            self.assertEqual(self.brew(), publish.formula_text(f"v{new}", self.sums(f"v{new}")))
            self.assertEqual(len([d for d in self.did if "git commit" in d]), commits * 2)

    def test_the_new_website_alone_is_not_released(self):
        self.rows, self.tags, self.since = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}, ""
        self.assertIsNone(self.run_all())
        looked = next(d for d in self.did if d.startswith("git diff")).replace(NEW, "HEAD").split()
        self.assertIn(f":!{publish.FORMULA}", looked)
        repo = self.root / "repo"

        def git(*argv):
            return subprocess.run(["git", "-c", "user.name=a", "-c", "user.email=a@localhost", *argv], cwd=repo,
                                  check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout

        (repo / publish.SITE).parent.mkdir(parents=True)
        git("init", "--quiet")
        for name, found in (("README.md", None), (publish.SITE, ""), ("site/index.html", "site/index.html\n")):
            (repo / name).write_text("new")
            git("add", ".")
            git("commit", "--quiet", "-m", name)
            if found is None:
                git("tag", f"v{self.now}")
            else:
                self.assertEqual(git(*looked[1:]), found)

    def test_a_release_without_every_package_leaves_the_website_as_it_is(self):
        before = self.site()
        self.rows, self.tags = [self.draft("v9.8.7", False)], {"v9.8.7": NEW}
        self.rows[0]["assets"].pop(1)
        with patch.multiple(publish, ROOT=self.root, commit=lambda title, files, change: change(),
                            checksums=self.sums):
            publish.formula(self.draft("v9.8.7", False))
        self.assertIsNone(self.run_all())
        self.assertEqual(self.site(), before)

    def test_the_website_says_when_apple_has_notarized_the_app(self):
        words = "Apple notarized its Mac apps"
        self.assertIn(words, (publish.ROOT / "release/spool_release.py").read_text(encoding="utf-8"))
        self.rows, self.tags, self.since = [self.draft(f"v{self.now}", False)], {f"v{self.now}": NEW}, ""
        self.rows[0]["body"] = f"Notes.\n\n---\n\n{words}."
        self.run_all()
        self.assertTrue(self.site()["notarized"])

    def test_a_tag_left_by_a_stopped_push_is_used_on_the_next_run(self):
        self.refused = publish.ReleaseError("git push failed")
        with self.assertRaisesRegex(publish.ReleaseError, "git push failed"):
            self.run_all()
        self.refused = None
        self.assertEqual(self.run_all()[3], f"v{self.now}")
        self.assertEqual(len([d for d in self.did if d.startswith("git tag -m")]), 1)

    def test_a_tag_left_by_a_stopped_push_is_replaced_when_main_moved_on(self):
        self.refused = publish.ReleaseError("git push failed")
        with self.assertRaisesRegex(publish.ReleaseError, "git push failed"):
            self.run_all()
        self.assertEqual(self.local_tags, {f"v{self.now}": NEW})
        self.refused, self.head = None, OLD
        self.assertEqual(self.run_all()[3], f"v{self.now}")
        self.assertEqual(self.local_tags, {f"v{self.now}": OLD})

    def test_a_tag_that_another_run_pushed_during_the_checks_is_not_replaced(self):
        tag = f"v{self.now}"
        self.local_tags = {tag: OLD}
        with patch.object(publish, "wait", lambda *_: self.tags.update({tag: OLD})):
            with self.assertRaisesRegex(publish.ReleaseError, "Another run put"):
                self.run_all()
        self.assertFalse([d for d in self.did if "git tag -m" in d or "git push" in d])

    def test_a_commit_title_is_only_text_on_the_release_page(self):
        log = "Thank `@someone` ![x](https://example.com/x.png)\nSpool v1.0.0\nFix a typo"
        with patch.object(publish, "run", return_value=log):
            self.assertEqual(publish.notes("v1.0.1", "v1.0.0", None).splitlines()[2:],
                             ["- `Thank '@someone' ![x](https://example.com/x.png)`", "- `Fix a typo`"])
        # One that is cut off at the limit is still closed.
        with patch.object(publish, "run", return_value="a" * 19990 + "\n@someone did this"):
            self.assertEqual(publish.notes("v1.0.1", "v1.0.0", None).splitlines()[-1], "- `@someone `")

    def test_a_lost_answer_does_not_end_the_wait_but_many_in_a_row_do(self):
        row = dict(status="completed", conclusion="success", html_url="u")
        lost = publish.ReleaseError("gh api failed")
        with patch.object(publish, "say"), patch.object(publish.time, "sleep"), \
                patch.object(publish, "newest", side_effect=[lost, None, row]) as look:
            self.assertEqual(publish.wait("the checks", look, 90), row)
            look.reset_mock()
            look.side_effect = lost
            with self.assertRaisesRegex(publish.ReleaseError, "gh api failed"):
                publish.wait("the checks", look, 90)
            self.assertEqual(look.call_count, 15)

    def test_a_write_that_stops_puts_every_version_back(self):
        original = {name: (self.root / name).read_text(encoding="utf-8") for name in publish.VERSIONED}
        real = Path.write_text
        calls = {"n": 0}

        def write(self, text, *args, **kwargs):
            calls["n"] += 1
            if calls["n"] == 2:
                real(self, "", *args, **kwargs)
                raise OSError("disk full")
            return real(self, text, *args, **kwargs)

        with patch.object(Path, "write_text", write):
            with self.assertRaises(OSError):
                publish.bump(self.root, "9.8.7")
        for name, text in original.items():
            self.assertEqual((self.root / name).read_text(encoding="utf-8"), text, name)

    def test_homebrew_gets_the_version_and_four_checksums_after_the_release(self):
        before = self.brew()
        self.assertIn(f"v{self.now}", before)
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        done = self.run_all()
        tag = done[3]
        self.assertNotEqual(self.brew(), before)
        self.assertEqual(self.brew(), publish.formula_text(tag, self.sums(tag)))
        # The checksums are read only after the packages exist.
        published = next(i for i, d in enumerate(self.did) if "git commit" in d and "Homebrew" in d)
        drafted = next(i for i, d in enumerate(self.did) if "gh workflow run" in d)
        self.assertLess(drafted, published)

    def test_a_formula_that_was_cut_off_is_finished_by_the_next_run(self):
        new = publish.successor(self.now)
        self.rows, self.tags = [self.draft(f"v{new}", False)], {f"v{new}": NEW}
        with patch.multiple(publish, ROOT=self.root, commit=lambda title, files, change: change(),
                            checksums=self.sums):
            publish.website(self.rows[0])
        self.refused = publish.ReleaseError("git push failed")
        with self.assertRaisesRegex(publish.ReleaseError, "git push failed"):
            self.run_all(every=24)
        self.assertEqual(self.head, NEW)
        (self.root / publish.FORMULA).write_text("class Spool < Formula\nend\n", encoding="utf-8")
        self.refused, self.since = None, ""
        for commits in (1, 0):
            self.did.clear()
            self.assertIsNone(self.run_all(every=24))
            self.assertEqual(self.brew(), publish.formula_text(f"v{new}", self.sums(f"v{new}")))
            self.assertEqual(len([d for d in self.did if "git commit" in d and "Homebrew" in d]), commits)

    def test_raising_the_version_leaves_the_formula_until_the_packages_exist(self):
        kept = self.brew()
        publish.bump(self.root, "9.8.7")
        self.assertEqual(self.brew(), kept)


if __name__ == "__main__":
    unittest.main()
