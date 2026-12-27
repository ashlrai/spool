"""A release states one version everywhere, and never the same one twice."""

from datetime import datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import changelog  # noqa: E402
import publish  # noqa: E402

OLD, NEW = "a" * 40, "b" * 40


def git(repo, *argv, who="a"):
    return subprocess.run(["git", "-c", f"user.name={who}", "-c", "user.email=a@localhost", *argv], cwd=repo,
                          check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout


class PublishTests(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.root = Path(room.name)
        for name in (*publish.VERSIONED, publish.WORKERS):
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(publish.ROOT / name, self.root / name)
        # One that is on the list, unless a test says something else.
        (self.root / "adapters").mkdir()
        for name in publish.SENT:
            self.work("print(1)", name)
        (self.root / publish.SITE).parent.mkdir()
        (self.root / publish.SITE).write_text("{}", encoding="utf-8")
        (self.root / publish.FORMULA).parent.mkdir()
        self.now = publish.version(self.root)
        # The real one can have an entry for the next version already.
        (self.root / publish.CHANGELOG).write_text(
            f"# Changelog\n\n## v{self.now} (2026-01-02)\n\nNew.\n\n## v0.0.1 (2026-01-01)\n\nOld.\n", encoding="utf-8")
        self.did, self.tags, self.head = [], {}, NEW
        self.local_tags = {}
        self.rows, self.merges, self.out, self.building = [], [], [], None
        self.runs = []
        self.stop = self.refused = None
        self.missed = False
        self.release_checks = None
        self.unread = ""
        self.pulls, self.landed = [], [NEW]
        self.pull_reads = 0
        self.run_reads = 0
        self.since = "src/main.rs"
        # The website and Homebrew know the last release, unless a test says something else.
        with patch.multiple(publish, ROOT=self.root, commit=lambda title, files, change: change(),
                            checksums=self.sums):
            publish.website(self.draft(f"v{self.now}", False))
            publish.formula(self.draft(f"v{self.now}", False))
            publish.state(f"v{self.now}", "")

    def sums(self, tag):
        found = {}
        for target in publish.PLATFORMS:
            for name in publish.names(tag, target):
                found[name] = hashlib.sha256(name.encode()).hexdigest()
        found["SHA256SUMS"] = hashlib.sha256(tag.encode()).hexdigest()
        return found

    def brew(self):
        return (self.root / publish.FORMULA).read_text(encoding="utf-8")

    def work(self, text, name="PREVIOUS"):
        (self.root / publish.SENT[name]).write_text(f"{text}  # {name}", encoding="utf-8")

    def workers(self, name="PREVIOUS"):
        """The newest on the list of those that Spool replaces on other computers."""
        lines = (self.root / publish.WORKERS).read_text(encoding="utf-8").splitlines()
        return lines[lines.index(f"const {name}: &[&str] = &[") + 1:][:3]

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

    def test_a_missing_or_malformed_root_version_is_named(self):
        for text in ('[package]\n', 'version = "0.1"\n', 'version = "0..1"\n'):
            with self.subTest(text=text):
                (self.root / "Cargo.toml").write_text(text, encoding="utf-8")
                original = {name: (self.root / name).read_bytes() for name in publish.VERSIONED}
                for read in (lambda: publish.version(self.root), lambda: publish.bump(self.root, "9.8.7")):
                    with self.assertRaisesRegex(publish.ReleaseError,
                                                r"Cargo.toml must state a version in the form X.Y.Z\. "
                                                r"Set the package version to three numbers, such as 1\.2\.3, "
                                                r"then run this again\."):
                        read()
                self.assertEqual({name: (self.root / name).read_bytes() for name in original}, original)

    def test_bumping_reads_the_root_version_file_once(self):
        path = self.root / "Cargo.toml"
        reads = []
        real = Path.read_text

        def read(target, *args, **kwargs):
            if target == path:
                reads.append(target)
            return real(target, *args, **kwargs)

        with patch.object(Path, "read_text", read), patch.object(publish, "check_versions"):
            publish.bump(self.root, "9.8.7")
        self.assertEqual(len(reads), 1)
        self.assertEqual(publish.version(self.root), "9.8.7")

    def test_bumping_a_version_on_the_first_line(self):
        path = self.root / "Cargo.toml"
        text = f'version = "{self.now}"\n'
        path.write_text(text, encoding="utf-8")
        with patch.object(publish, "check_versions"):
            publish.bump(self.root, "9.8.7")
        self.assertEqual(path.read_text(encoding="utf-8"), 'version = "9.8.7"\n')
        self.assertEqual(publish.version(self.root), "9.8.7")

    def test_bumping_to_the_current_version_does_not_rewrite_files(self):
        writes = []
        real = Path.write_text

        def write(path, text, *args, **kwargs):
            writes.append(path)
            return real(path, text, *args, **kwargs)

        with patch.object(Path, "write_text", write):
            for _ in range(3):
                publish.bump(self.root, self.now)
        self.assertEqual(writes, [])
        self.assertEqual(publish.version(self.root), self.now)

    def test_bumping_a_version_does_not_change_a_longer_version_in_docs(self):
        publish.bump(self.root, "0.1.2")
        page = self.root / "docs/releases.md"
        page.write_text(page.read_text(encoding="utf-8") + "\nSee v0.1.24.\n", encoding="utf-8")
        with patch.object(publish, "check_versions"):
            publish.bump(self.root, "0.1.3")
        text = page.read_text(encoding="utf-8")
        self.assertIn("See v0.1.24.\n", text)
        self.assertIn("tag=v0.1.3\n", text)

    def test_bumping_a_version_at_the_end_of_a_sentence(self):
        publish.bump(self.root, "0.1.2")
        page = self.root / "docs/releases.md"
        page.write_text(page.read_text(encoding="utf-8") + "\nSee v0.1.2. Next: v0.1.2.3.\n", encoding="utf-8")
        with patch.object(publish, "check_versions"):
            publish.bump(self.root, "0.1.3")
        self.assertIn("See v0.1.3. Next: v0.1.2.3.\n", page.read_text(encoding="utf-8"))

    def draft(self, tag, draft=True):
        packages = [name for target in publish.PLATFORMS for name in publish.asset_names(tag, target)]
        return dict(tag_name=tag, draft=draft, prerelease=False, body="Built.", published_at="2026-12-22T10:55:21Z",
                    assets=[dict(name=name, size=len(name), browser_download_url=f"https://example.com/{tag}/{name}")
                            for name in (*packages, "SHA256SUMS", "source", "proof")])

    def site(self):
        return json.loads((self.root / publish.SITE).read_text(encoding="utf-8"))

    def changelog(self, tag):
        return changelog.find((self.root / publish.CHANGELOG).read_text(encoding="utf-8"), tag)

    def run_all(self, checks="success", every=0, given=None, at_once=False):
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
            if argv[1] == "fetch" and "--tags" in argv:
                for tag in self.local_tags.keys() & self.tags.keys():
                    if self.local_tags[tag] != self.tags[tag]:
                        raise publish.ReleaseError(f"fetch rejected {tag} (would clobber existing tag)")
            if argv[1] == "commit" and self.stop:
                raise self.stop
            if argv[1] == "push" and self.refused:
                raise self.refused
            if argv[1] == "push" and argv[-1].startswith("refs/tags/"):
                tag = argv[-1].rsplit("/", 1)[1]
                self.tags[tag] = self.local_tags[tag]
            if argv[1] == "reset":
                self.head = argv[-1]
            if argv[1] == "commit":
                self.head = "c" * 40
            if argv[1] == "log" and "--format=%cI" in argv:
                return "2026-12-01T00:00:00+00:00"
            if argv[1:3] == ("log", "--format=%H"):
                self.assertNotIn("None", argv[3])
                return "\n".join(self.landed)
            if argv[1] == "log":
                return self.unread
            if argv[1] == "diff":
                return "" if self.tags.get(argv[3]) == self.head else self.since
            if argv[1] == "ls-remote":
                ref = argv[3]
                if ref.endswith("*"):
                    prefix = ref.rsplit("/", 1)[1][:-1]
                    return "\n".join(f"{sha}\trefs/tags/{tag}" for tag, sha in self.tags.items() if tag.startswith(prefix))
                tag = ref.rsplit("/", 1)[1]
                return f"{self.tags[tag]}\trefs/tags/{tag}" if tag in self.tags else ""
            if argv[:3] == ("gh", "workflow", "run"):
                tag, sha = (arg.split("=")[1] for arg in argv[-3::2])
                self.assertEqual(sha, self.head)
                if not self.missed:
                    conclusion = self.release_checks or checks
                    self.runs.insert(0, dict(id=len(self.runs) + 10, display_title=f"Build {tag}", head_sha=sha,
                                             status="completed", conclusion=conclusion, html_url="u"))
                    if conclusion == "success":
                        self.rows.insert(0, dict(self.draft(tag), target_commitish=sha))
            return ""

        def api(route):
            if route.startswith("/releases"):
                return self.rows
            if route.startswith("/pulls"):
                self.pull_reads += 1
                if isinstance(self.pulls, Exception):
                    raise self.pulls
                page = int(route.rsplit("=", 1)[1])
                return self.pulls[(page - 1) * 100:page * 100]
            if "status=completed" in route:
                stopped = dict(conclusion="cancelled", html_url="u")
                return dict(workflow_runs=[stopped, dict(conclusion=checks, html_url="u")])
            rows = list(self.runs)
            if self.building:
                rows.append(dict(id=1, html_url="u", head_sha=OLD, display_title="Draft release", **self.building))
            one = re.fullmatch(r"/actions/runs/(\d+)", route)
            if one:
                self.run_reads += 1
                return next(row for row in rows if row["id"] == int(one[1]))
            sha = re.search(r"head_sha=([a-f0-9]+)", route)
            found = [row for row in rows if not sha or row["head_sha"] == sha[1]]
            self.run_reads += len(found)
            return dict(workflow_runs=found)

        def edit(argv, input, **_):
            self.page = input.decode()
            self.out.append(argv[3])
            row = next(r for r in self.rows if r["tag_name"] == argv[3])
            row["body"] = self.page
            self.tags.setdefault(argv[3], argv[argv.index("--target") + 1])
            row.update(draft=False, published_at=datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"))

        with patch.multiple(publish, ROOT=self.root, run=run, api=api, say=lambda _: None,
                            checksums=self.sums), \
                patch.object(publish.subprocess, "run", side_effect=edit) as edited:
            publish.publish(given, every, at_once)
        return edited.call_args[0][0] if edited.called else None

    def test_a_new_version_is_built_and_checked_before_it_is_tagged_and_published(self):
        done = self.run_all()
        self.assertEqual(done[3], f"v{self.now}")
        self.assertIn("--draft=false", done)
        self.assertEqual(self.tags, {done[3]: NEW})
        self.assertFalse([d for d in self.did if d.startswith(("git tag -m", "git push --quiet origin refs/tags/"))])

    def test_the_newest_build_lookup_reads_ten_rows_instead_of_a_hundred(self):
        tag = f"v{self.now}"
        build = dict(display_title=f"Build {tag}", head_sha=NEW)
        noise = [dict(display_title=f"Build v9.9.{number}", head_sha=NEW) for number in range(99)]
        rows = [build, *noise]
        read = []

        def api(route):
            size = int(route.split("per_page=", 1)[1].split("&", 1)[0])
            page = int(route.rsplit("&page=", 1)[1]) if "&page=" in route else 1
            batch = rows[(page - 1) * size:page * size]
            read.extend(batch)
            return dict(total_count=len(rows), workflow_runs=batch)

        with patch.object(publish, "api", api):
            self.assertIs(publish.newest_build(tag, NEW), build)
        self.assertEqual(len(read), 10)

        deep = dict(display_title=f"Build {tag}", head_sha=NEW)
        rows = noise[:15] + [deep] + noise[15:19]
        read.clear()
        with patch.object(publish, "api", api):
            self.assertIs(publish.newest_build(tag, NEW), deep)
        self.assertEqual(len(read), 20)

    def test_the_list_of_releases_is_read_only_down_to_the_last_public_one(self):
        rows = [self.draft(f"v0.1.{number}", False) for number in range(200, 0, -1)]
        read = []

        def api(route):
            size = int(re.search(r"per_page=(\d+)", route)[1])
            found = re.search(r"[?&]page=(\d+)", route)
            page = int(found[1]) if found else 1
            batch = rows[(page - 1) * size:page * size]
            read.extend(batch)
            return batch

        with patch.object(publish, "api", api):
            self.assertIs(publish.drafted("v0.1.200"), rows[0])
            self.assertEqual(len(read), 10)
            # Withdrawn ones on top do not hide the last public one.
            for row in rows[:12]:
                row["prerelease"] = True
            read.clear()
            self.assertIs(publish.drafted("v0.1.188"), rows[12])
            self.assertEqual(len(read), 20)

    def test_a_build_begins_before_the_checks_have_ended(self):
        with patch.object(publish, "wait", side_effect=publish.ReleaseError("the packages and the checks ended")) as wait:
            with self.assertRaisesRegex(publish.ReleaseError, "ended"):
                self.run_all()
        self.assertEqual(wait.call_count, 1)
        self.assertTrue(any("gh workflow run" in d for d in self.did))

    def test_failed_checks_leave_the_version_free_until_its_checked_commit_is_published(self):
        tag = f"v{self.now}"
        self.release_checks = "failure"
        with self.assertRaises(publish.ReleaseError) as stopped:
            self.run_all()
        self.assertEqual(str(stopped.exception),
                         "the packages and the checks ended with failure: u. "
                         "Open the link, repair the cause, then run this again.")
        self.assertEqual(len(self.tags), 0, self.tags)
        self.assertEqual(self.out, [])
        self.assertEqual(self.rows, [])
        self.assertEqual(self.runs[0]["head_sha"], NEW)
        self.release_checks, self.head = "success", OLD
        self.run_all()
        self.assertEqual([r["display_title"] for r in self.runs], [f"Build {tag}"] * 2)
        self.assertEqual(self.out, [tag])
        self.assertEqual(self.tags, {tag: OLD})

    def test_a_build_that_github_began_from_a_newer_commit_is_not_waited_for(self):
        self.missed = True
        with patch.object(publish.time, "sleep"), self.assertRaisesRegex(publish.ReleaseError, "Run this again"):
            self.run_all()
        self.assertEqual(self.out, [])

    def test_a_long_build_is_watched_one_run_at_a_time(self):
        tag = f"v{self.now}"
        build = dict(id=1, html_url="u", head_sha=NEW, display_title=f"Build {tag}",
                     status="in_progress", conclusion=None)
        noise = [dict(id=number + 10, html_url="u", head_sha=NEW, display_title=f"Build v9.9.{number}",
                      status="completed", conclusion="success") for number in range(99)]
        self.runs = [build, *noise]
        waits = 0

        def finish(_):
            nonlocal waits
            waits += 1
            if waits == 30:
                build.update(status="completed", conclusion="success")
                self.rows.insert(0, dict(self.draft(tag), target_commitish=NEW))

        with patch.object(publish.time, "sleep", side_effect=finish):
            self.assertEqual(self.run_all()[3], tag)
        self.assertEqual(waits, 30)
        self.assertLess(self.run_reads, 350)

    def test_a_running_build_is_not_looked_up_again_before_it_is_watched(self):
        tag = f"v{self.now}"
        build = dict(id=1, html_url="u", head_sha=NEW, display_title=f"Build {tag}",
                     status="in_progress", conclusion=None)
        self.runs = [build]

        def finish(_):
            build.update(status="completed", conclusion="success")
            self.rows.insert(0, dict(self.draft(tag), target_commitish=NEW))

        with patch.object(publish, "newest_build", wraps=publish.newest_build) as look, \
                patch.object(publish.time, "sleep", side_effect=finish):
            self.assertEqual(self.run_all()[3], tag)
        # Once to see what was begun, and once for the commit that is released.
        self.assertEqual(look.call_count, 2)

    def test_one_lost_answer_after_a_build_starts_does_not_stop_the_release(self):
        look, lost = publish.newest_build, []

        def once(*args, **kwargs):
            if self.runs and not lost:
                lost.append(True)
                raise publish.ReleaseError("gh api failed")
            return look(*args, **kwargs)

        with patch.object(publish, "newest_build", once), patch.object(publish.time, "sleep"):
            self.assertEqual(self.run_all()[3], f"v{self.now}")
        self.assertEqual(lost, [True])
        self.assertEqual(len([d for d in self.did if "gh workflow run" in d]), 1)

    def test_a_merge_before_dispatch_is_taken_along(self):
        self.merges = [NEW, OLD]
        self.assertEqual(self.run_all()[3], f"v{self.now}")
        self.assertEqual(self.runs[0]["head_sha"], OLD)

    def test_what_no_judge_has_read_yet_is_not_released(self):
        self.unread = "abc1234"
        with patch.dict(publish.os.environ, SPOOL_COMMIT=OLD):
            self.assertIsNone(self.run_all())
            self.assertFalse(any("git tag -m" in d for d in self.did))
            # What was begun goes out, whatever came in since.
            self.tags = {f"v{self.now}": NEW}
            self.assertEqual(self.run_all()[3], f"v{self.now}")
        self.did, self.rows, self.tags = [], [], {}
        # Whoever starts it by hand decides that alone.
        self.assertEqual(self.run_all()[3], f"v{self.now}")

    def test_a_malformed_loop_commit_cannot_reach_git_as_an_option(self):
        with patch.dict(publish.os.environ, SPOOL_COMMIT="--output=/tmp/outside"):
            with self.assertRaises(publish.ReleaseError) as stopped:
                self.run_all()
        self.assertEqual(str(stopped.exception),
                         "SPOOL_COMMIT is not a commit hash: '--output=/tmp/outside'. "
                         "Set it to the commit the judge read, or unset it for a manual release, then run this again.")
        self.assertFalse([d for d in self.did if "--format=%h" in d])

    def pull(self, number, hours, sha=NEW, home="stranger/spool", **more):
        when = (datetime.now(timezone.utc) - timedelta(hours=hours)).strftime("%Y-%m-%dT%H:%M:%SZ")
        return dict(dict(number=number, title="Mine <!-- @all -->", merged_at=when, updated_at=when, merge_commit_sha=sha,
                         user=dict(login="stranger"), head=dict(repo=home and dict(full_name=home))), **more)

    def test_a_change_from_outside_is_on_main_for_six_hours_before_it_goes_out(self):
        last, tag = f"v{self.now}", f"v{publish.successor(self.now)}"
        public = [self.draft(last, False)]
        for pulls, goes in (
            ([self.pull(7, 5.9)], False),
            ([self.pull(7, 6.1)], True),
            # The newest of them counts, whatever GitHub lists first.
            ([self.pull(7, 9), self.pull(8, 1)], False),
            # The fork can be gone by then.
            ([self.pull(7, 1, home=None)], False),
            # What our own people sent, what was only closed and what an earlier version has wait for nothing.
            ([self.pull(7, 1, home=publish.REPO)], True),
            ([self.pull(7, 1, merged_at=None)], True),
            ([self.pull(7, 1, sha=OLD)], True),
            # It is found behind many others.
            ([*(self.pull(n, 1, home=publish.REPO) for n in range(150)), self.pull(200, 2)], False),
        ):
            with self.subTest(pulls=pulls[-1], goes=goes):
                self.rows, self.tags, self.head, self.did, self.out = list(public), {last: OLD}, NEW, [], []
                self.runs, self.pulls = [], pulls
                publish.bump(self.root, self.now)
                done = self.run_all(every=0)
                self.assertEqual(done and done[3], tag if goes else None)
                begun = [d for d in self.did if f"-m Spool {tag}\n" in d or "workflow run" in d]
                self.assertEqual(bool(begun), goes, self.did)
                if not goes:
                    # A person who has read it need not wait.
                    self.assertEqual(self.run_all(at_once=True)[3], tag)

    def test_an_empty_commit_range_reads_no_pull_request_pages(self):
        row = dict(merged_at=None, head=dict(repo=None), updated_at="2026-12-02T00:00:00+00:00")
        pages = [[row] * 100 for _ in range(9)] + [[]]
        with patch.object(publish, "run", side_effect=["", "2026-12-01T00:00:00+00:00"]) as run, \
                patch.object(publish, "api", side_effect=pages) as read:
            self.assertEqual(publish.outside("v0.1.0", NEW), [])
        self.assertEqual(read.call_count, 0)
        run.assert_called_once_with("git", "log", "--format=%H", f"v0.1.0..{NEW}")

    def test_a_malformed_revision_in_outside_cannot_reach_git_as_an_option(self):
        for before, head in (("--output=/tmp/outside", NEW), ("v0.1.0", "--output=/tmp/outside")):
            with self.subTest(before=before, head=head):
                with patch.object(publish, "run", side_effect=AssertionError("ran git")):
                    with self.assertRaisesRegex(publish.ReleaseError, "Unexpected revision"):
                        publish.outside(before, head)

    def test_without_an_answer_about_strangers_nothing_goes_out(self):
        last = f"v{self.now}"
        self.rows, self.tags = [self.draft(last, False)], {last: OLD}
        self.pulls = publish.ReleaseError("GitHub does not answer")
        with self.assertRaisesRegex(publish.ReleaseError, "does not answer"):
            self.run_all()
        self.assertFalse([d for d in self.did if "commit" in d or "workflow" in d])

    def test_who_came_from_outside_is_looked_up_once_for_a_release(self):
        last = f"v{self.now}"
        self.rows, self.tags = [self.draft(last, False)], {last: OLD}
        self.pulls = [self.pull(9, 7)]
        self.run_all()
        self.assertEqual(self.out, [f"v{publish.successor(self.now)}"])
        self.assertEqual(self.pull_reads, 1)

    def test_what_lands_from_outside_while_an_agent_writes_waits_too(self):
        last, late = f"v{self.now}", "d" * 40
        self.rows, self.tags, self.pulls = [self.draft(last, False)], {last: OLD}, [self.pull(7, 0, sha=late)]
        self.merges = [NEW, late]

        def write(*_):
            self.landed.append(late)
            return "New."
        with patch.object(publish, "entry", write):
            self.assertIsNone(self.run_all())
        self.assertFalse([d for d in self.did if "commit" in d or "workflow" in d])

    def test_what_lands_from_the_loop_while_an_agent_writes_waits_too(self):
        last, late = f"v{self.now}", "d" * 40
        self.rows, self.tags = [self.draft(last, False)], {last: OLD}
        self.merges = [NEW, late]

        def write(*_):
            self.unread = "abc1234"
            return "New."
        with patch.dict(publish.os.environ, SPOOL_COMMIT=OLD), patch.object(publish, "entry", write):
            self.assertIsNone(self.run_all())
        self.assertFalse([d for d in self.did if "commit" in d or "workflow" in d])

    def test_a_version_raised_while_an_agent_writes_is_not_taken_back(self):
        last = f"v{self.now}"
        self.rows, self.tags = [self.draft(last, False)], {last: OLD}
        self.merges = [NEW, "d" * 40]

        def write(*_):
            publish.bump(self.root, "9.8.0")
            return "New."
        with patch.object(publish, "entry", write):
            self.run_all()
        self.assertEqual(self.out, ["v9.8.0"])
        self.assertEqual(publish.version(self.root), "9.8.0")

    def test_the_page_names_who_sent_something_and_not_their_words(self):
        last = f"v{self.now}"
        self.rows, self.tags = [self.draft(last, False)], {last: OLD}
        self.pulls = [self.pull(9, 7), self.pull(8, 8, user=None)]
        self.run_all()
        link = f"https://github.com/{publish.REPO}/pull"
        self.assertIn(f"## Sent from outside\n\n- [#9]({link}/9) by [stranger](https://github.com/stranger)\n- [#8]({link}/8)\n", self.page)
        self.assertNotIn("@all", self.page)
        self.assertNotIn("Mine", self.page)

    def test_a_release_lists_its_worker_and_its_fence_once(self):
        """Later versions replace them on other computers, and no change in between has to say so."""
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        after, now = f"v{publish.successor(self.now)}", {}
        for name in publish.SENT:
            two = hashlib.sha256(f"print(2)  # {name}".encode()).hexdigest()
            now[name] = [f'    "{two}", // {after}', *self.workers(name)[:2]]
            self.work("print(2)", name)
        writes = 0
        real = Path.write_text

        def write(path, text, *args, **kwargs):
            nonlocal writes
            if path == self.root / publish.WORKERS:
                writes += 1
            return real(path, text, *args, **kwargs)

        with patch.object(Path, "write_text", write):
            self.assertEqual(self.run_all()[3], after)
        self.assertEqual(writes, 1)
        self.assertEqual({name: self.workers(name) for name in now}, now)
        self.assertTrue(any(d.startswith("git commit") and publish.WORKERS in d for d in self.did))
        with patch.object(publish, "ROOT", self.root):
            publish.state(after, "")
        self.assertEqual({name: self.workers(name) for name in now}, now)

    def test_a_release_reads_its_worker_list_once(self):
        self.work("print(2)")
        reads = 0
        real = Path.read_text

        def read(path, *args, **kwargs):
            nonlocal reads
            if path == self.root / publish.WORKERS:
                reads += 1
            return real(path, *args, **kwargs)

        with patch.multiple(publish, ROOT=self.root, check_versions=lambda *args: None):
            with patch.object(Path, "read_text", read):
                publish.state(f"v{self.now}", "")
        self.assertEqual(reads, 1)

    def test_a_missing_worker_list_says_what_to_restore(self):
        (self.root / publish.WORKERS).unlink()
        with patch.object(publish, "ROOT", self.root):
            with self.assertRaises(publish.ReleaseError) as stopped:
                publish.unlisted()
        self.assertIn(f"Cannot read {publish.WORKERS}:", str(stopped.exception))
        self.assertIn("Restore it, then run this again.", str(stopped.exception))
        self.assertIsInstance(stopped.exception.__cause__, FileNotFoundError)

    def test_a_worker_list_that_is_not_utf8_says_what_to_restore(self):
        (self.root / publish.WORKERS).write_bytes(b"\xff")
        with patch.object(publish, "ROOT", self.root):
            with self.assertRaises(publish.ReleaseError) as stopped:
                publish.unlisted()
        self.assertIn(f"Cannot read {publish.WORKERS}:", str(stopped.exception))
        self.assertIn("Restore it, then run this again.", str(stopped.exception))
        self.assertIsInstance(stopped.exception.__cause__, UnicodeDecodeError)

    def test_a_missing_worker_list_stops_state_with_restore_advice(self):
        (self.root / publish.WORKERS).unlink()
        with patch.multiple(publish, ROOT=self.root, check_versions=lambda *args: None):
            with self.assertRaises(publish.ReleaseError) as stopped:
                publish.state(f"v{self.now}", "")
        self.assertIn(f"Cannot read {publish.WORKERS}:", str(stopped.exception))
        self.assertIn("Restore it, then run this again.", str(stopped.exception))
        self.assertIsInstance(stopped.exception.__cause__, FileNotFoundError)

    def test_a_missing_worker_file_says_what_to_restore(self):
        (self.root / publish.SENT["PREVIOUS"]).unlink()
        with patch.object(publish, "ROOT", self.root):
            with self.assertRaisesRegex(publish.ReleaseError, r"Cannot read adapters/worker\.py"):
                publish.unlisted()

    def test_a_worker_that_came_in_before_the_tag_is_listed_too(self):
        said = self.changelog(f"v{self.now}")
        self.work("print(2)")
        self.assertEqual(self.run_all()[3], f"v{self.now}")
        self.assertIn(hashlib.sha256(b"print(2)  # PREVIOUS").hexdigest(), self.workers()[0])
        self.assertEqual(self.changelog(f"v{self.now}"), said)

    def test_a_hash_in_another_list_does_not_hide_a_worker(self):
        (self.root / publish.SENT["PREVIOUS"]).write_text("worker", encoding="utf-8")
        (self.root / publish.SENT["PREVIOUS_FENCES"]).write_text("fence", encoding="utf-8")
        worker = hashlib.sha256(b"worker").hexdigest()
        fence = hashlib.sha256(b"fence").hexdigest()
        (self.root / publish.WORKERS).write_text(
            'const PREVIOUS: &[&str] = &[\n];\n'
            'const PREVIOUS_FENCES: &[&str] = &[\n'
            f'    "{fence}", // v0.0.1\n'
            f'    "{worker}", // v0.0.1\n];\n', encoding="utf-8")
        with patch.object(publish, "ROOT", self.root):
            self.assertEqual(publish.unlisted(), {"PREVIOUS": worker})

    def test_a_last_worker_hash_needs_no_trailing_comma(self):
        path = self.root / publish.WORKERS
        for comment in ("", " // Released"):
            with self.subTest(comment=comment):
                text = "\n".join(
                    f'const {name}: &[&str] = &[\n'
                    f'    "{hashlib.sha256((self.root / file).read_bytes()).hexdigest()}"{comment}\n];'
                    for name, file in publish.SENT.items())
                path.write_text(text, encoding="utf-8")
                with patch.object(publish, "ROOT", self.root):
                    self.assertEqual(publish.unlisted(), {})
                    publish.state(f"v{self.now}", "")
                self.assertEqual(path.read_text(encoding="utf-8"), text)

    def test_a_hash_in_a_comment_does_not_hide_a_worker(self):
        worker = hashlib.sha256((self.root / publish.SENT["PREVIOUS"]).read_bytes()).hexdigest()
        path = self.root / publish.WORKERS
        path.write_text(
            'const PREVIOUS: &[&str] = &[\n'
            f'    // Not released: {worker}\n];\n'
            'const PREVIOUS_FENCES: &[&str] = &[\n];\n', encoding="utf-8")
        with patch.object(publish, "ROOT", self.root):
            self.assertEqual(publish.unlisted()["PREVIOUS"], worker)
            publish.state(f"v{self.now}", "")
            self.assertEqual(publish.unlisted(), {})
        self.assertEqual(self.workers()[0], f'    "{worker}", // v{self.now}')

    def test_a_version_that_is_taken_moves_on(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        done = self.run_all()
        self.assertEqual(done[3], f"v{publish.successor(self.now)}")
        self.assertTrue(any(d.startswith("git push --quiet origin HEAD:main") for d in self.did))

    def test_skipping_many_taken_tags_queries_the_remote_once(self):
        tag = f"v{self.now}"
        self.rows, self.tags = [self.draft(tag, False)], {tag: OLD}
        free = self.now
        for _ in range(20):
            free = publish.successor(free)
            self.tags[f"v{free}"] = OLD
        free = publish.successor(free)
        self.assertEqual(self.run_all()[3], f"v{free}")
        lookups = [d for d in self.did if d.startswith("git ls-remote")]
        self.assertLessEqual(len(lookups), 3, lookups)

    def test_a_draft_without_a_tag_is_not_used_for_the_next_version(self):
        tag = f"v{self.now}"
        taken = f"v{publish.successor(self.now)}"
        free = f"v{publish.successor(publish.successor(self.now))}"
        self.rows = [self.draft(taken), self.draft(tag, False)]
        self.tags = {tag: OLD}
        self.run_all()
        self.assertEqual(self.out, [free])

    def test_an_untagged_draft_without_a_successful_build_is_not_published(self):
        self.rows = [self.draft(f"v{self.now}")]
        self.run_all()
        self.assertEqual(self.out, [f"v{publish.successor(self.now)}"])

    def test_an_untagged_draft_waits_for_its_build_and_resumes_after_main_moves(self):
        tag = f"v{self.now}"
        self.rows = [dict(self.draft(tag), target_commitish=OLD)]
        build = dict(id=1, html_url="u", head_sha=OLD, display_title=f"Build {tag}",
                     status="in_progress", conclusion=None)
        self.runs = [build]

        def finish(_):
            self.assertEqual(self.tags, {})
            self.assertEqual(self.out, [])
            build.update(status="completed", conclusion="success")

        with patch.object(publish.time, "sleep", side_effect=finish) as wait:
            self.run_all()
        self.assertEqual(wait.call_count, 1)
        self.assertEqual(self.tags[tag], OLD)
        self.assertEqual(self.out[0], tag)

    def test_nothing_new_does_nothing_and_failed_checks_stop_it(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": NEW}
        self.assertIsNone(self.run_all())
        self.assertFalse([d for d in self.did if "push" in d or "workflow" in d])
        self.rows, self.tags = [], {}
        for conclusion in ("failure", "timed_out"):
            with self.assertRaisesRegex(publish.ReleaseError, "main is red: u"):
                self.run_all(conclusion)
        self.assertIsNone(self.run_all("failure", every=24))
        self.assertFalse([d for d in self.did if "git tag" in d])

    def test_red_main_says_how_to_carry_on(self):
        with self.assertRaises(publish.ReleaseError) as stopped:
            self.run_all("failure")
        self.assertEqual(str(stopped.exception),
                         "main is red: u. Open the link, repair the cause, then run this again.")
        self.assertFalse([d for d in self.did if "gh workflow run" in d])

    def test_red_main_reads_five_runs_when_the_first_page_has_an_answer(self):
        read = []

        def api(route):
            per_page = int(re.search(r"per_page=(\d+)", route)[1])
            found = re.search(r"[?&]page=(\d+)", route)
            page = int(found[1]) if found else 1
            rows = [dict(conclusion="success", html_url="u")] * 50
            batch = rows[(page - 1) * per_page:page * per_page]
            read.extend(batch)
            return dict(workflow_runs=batch)

        with patch.object(publish, "api", api):
            self.assertIsNone(publish.red())
        self.assertEqual(len(read), 5)

    def test_many_cancelled_runs_do_not_hide_failed_checks(self):
        for count in (5, 50, 1000):
            with self.subTest(cancelled=count):
                rows = [dict(conclusion="cancelled", html_url="u")] * count
                rows.append(dict(conclusion="failure", html_url="failed"))

                def api(route):
                    size = int(re.search(r"per_page=(\d+)", route)[1])
                    page = int(re.search(r"[?&]page=(\d+)", route)[1])
                    return dict(workflow_runs=rows[(page - 1) * size:page * size])

                with patch.object(publish, "api", side_effect=api) as read:
                    self.assertEqual(publish.red(), "failed")
                self.assertEqual(read.call_count, 2 if count < 100 else 12)
                if count == 1000:
                    self.assertLess(read.call_count * 10, count // 5 + 1)

    def test_checks_that_need_action_or_could_not_start_make_main_red(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        for conclusion in ("action_required", "startup_failure"):
            with self.subTest(conclusion=conclusion):
                self.did, self.release_checks = [], "success"
                with self.assertRaisesRegex(publish.ReleaseError, "main is red: u"):
                    self.run_all(conclusion)
                self.assertFalse([d for d in self.did if "gh workflow run" in d])

    def test_the_list_of_releases_is_read_once_when_nothing_is_new(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": NEW}
        with patch.object(publish, "releases", wraps=publish.releases) as read:
            self.assertIsNone(self.run_all())
        self.assertEqual(read.call_count, 1)

    def test_the_formula_checksums_are_not_downloaded_when_already_current(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": NEW}
        with patch.object(self, "sums", wraps=self.sums) as read:
            self.assertIsNone(self.run_all())
        self.assertEqual(read.call_count, 0)

    def test_a_young_release_is_not_followed_by_another_at_once(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        for hours, published in ((23, False), (25, True)):
            out = datetime.now(timezone.utc) - timedelta(hours=hours)
            self.rows[0]["published_at"] = out.strftime("%Y-%m-%dT%H:%M:%SZ")
            self.assertEqual(self.run_all(every=24) is not None, published)

    def test_a_release_timestamp_with_an_offset_is_not_accepted(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        self.rows[0]["published_at"] = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S+00:00")
        with self.assertRaises(ValueError):
            self.run_all(every=24)

    def test_a_release_by_another_run_meanwhile_is_not_followed_at_once(self):
        tag, after = f"v{self.now}", f"v{publish.successor(self.now)}"
        self.rows, self.tags = [self.draft(tag, False)], {tag: OLD}
        now = datetime.now(timezone.utc)
        self.rows[0]["published_at"] = (now - timedelta(hours=25)).strftime("%Y-%m-%dT%H:%M:%SZ")
        self.merges = [NEW, NEW, "d" * 40]
        commit = publish.commit

        def meanwhile(*args):
            self.tags[after] = "c" * 40
            self.rows.insert(0, self.draft(after, False))
            self.rows[0]["published_at"] = now.strftime("%Y-%m-%dT%H:%M:%SZ")
            return commit(*args)

        with patch.object(publish, "commit", meanwhile):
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

    def test_a_changelog_error_stops_a_resumed_build_before_waiting(self):
        tag = f"v{self.now}"
        self.runs = [dict(id=1, html_url="u", head_sha=NEW, display_title=f"Build {tag}",
                          status="in_progress", conclusion=None)]
        with patch.object(publish, "entry_for", side_effect=OSError("cannot read changelog")) as read, \
                patch.object(publish, "wait", side_effect=AssertionError("waited before reading changelog")) as wait:
            with self.assertRaisesRegex(OSError, "cannot read changelog"):
                self.run_all()
        read.assert_called_once_with(self.root / publish.CHANGELOG, tag)
        wait.assert_not_called()
        self.assertEqual(self.out, [])
        self.assertFalse([d for d in self.did if "gh workflow run" in d])

    def test_a_finished_draft_is_only_published(self):
        self.rows, self.tags = [self.draft(f"v{self.now}")], {f"v{self.now}": NEW}
        self.assertEqual(self.run_all()[3], f"v{self.now}")
        self.assertFalse([d for d in self.did if "workflow" in d or "git tag" in d])

    def test_a_tagged_draft_on_an_older_commit_is_published_without_a_build_record(self):
        tag, after = f"v{self.now}", f"v{publish.successor(self.now)}"
        self.rows, self.tags = [self.draft(tag)], {tag: OLD}
        self.run_all()
        self.assertEqual(self.out, [tag, after])
        self.assertEqual(self.tags[tag], OLD)

    def test_a_stop_before_the_commit_puts_every_version_back(self):
        original = {name: (self.root / name).read_bytes() for name in (*publish.VERSIONED, publish.CHANGELOG)}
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

    def test_a_missing_release_file_is_created_and_partial_writes_are_removed(self):
        path = self.root / publish.FORMULA
        path.unlink()
        with patch.object(publish, "ROOT", self.root), patch.object(publish, "run", return_value=NEW):
            self.assertEqual(publish.put("Formula", publish.FORMULA, "New.\n"), NEW)
        self.assertEqual(path.read_text(encoding="utf-8"), "New.\n")
        path.unlink()

        def interrupted():
            path.write_text("Partial", encoding="utf-8")
            raise OSError("disk full")

        with patch.object(publish, "ROOT", self.root), patch.object(publish, "run", return_value=NEW):
            with self.assertRaisesRegex(OSError, "disk full"):
                publish.commit("Formula", [publish.FORMULA], interrupted)
        self.assertFalse(path.exists())

    def test_a_new_release_file_is_staged_for_git_and_removed_after_a_failure(self):
        repo = self.root / "repo"
        repo.mkdir()
        git(repo, "init", "--quiet", "-b", "main")
        (repo / "tracked").write_text("tracked\n", encoding="utf-8")
        git(repo, "add", "tracked")
        git(repo, "commit", "--quiet", "-m", "Before")

        def run(*argv, **_):
            if argv[1] == "push":
                return ""
            return git(repo, *argv[1:]).strip()

        with patch.multiple(publish, ROOT=repo, run=run):
            publish.put("New", "new.txt", "new\n")
        self.assertEqual(git(repo, "show", "HEAD:new.txt"), "new\n")
        self.assertEqual(git(repo, "status", "--porcelain"), "")

        def write():
            (repo / "interrupted.txt").write_text("partial\n", encoding="utf-8")

        def failed(*argv, **_):
            if argv[1] == "commit":
                raise OSError("commit failed")
            return run(*argv)

        with patch.multiple(publish, ROOT=repo, run=failed):
            with self.assertRaisesRegex(OSError, "commit failed"):
                publish.commit("Interrupted", ["interrupted.txt"], write)
        self.assertFalse((repo / "interrupted.txt").exists())
        self.assertEqual(git(repo, "status", "--porcelain"), "")

        git(repo, "rm", "--quiet", "new.txt")
        before = git(repo, "write-tree")
        with patch.multiple(publish, ROOT=repo, run=failed):
            with self.assertRaisesRegex(OSError, "commit failed"):
                publish.put("Recreated", "new.txt", "replacement\n")
        self.assertFalse((repo / "new.txt").exists())
        self.assertEqual(git(repo, "write-tree"), before)
        self.assertEqual(git(repo, "status", "--porcelain"), "D  new.txt\n")

    def test_a_refused_push_leaves_no_commit_behind(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        self.refused = publish.ReleaseError("git push failed")
        with self.assertRaisesRegex(publish.ReleaseError, "git push failed"):
            self.run_all()
        self.assertTrue([d for d in self.did if "git commit" in d])
        self.assertEqual(self.head, NEW)
        self.assertFalse([d for d in self.did if "git tag" in d or "gh workflow run" in d])

    def test_a_release_that_github_does_not_list_after_publication_is_named(self):
        listed = publish.releases

        def releases():
            return [] if self.out else listed()

        with patch.object(publish, "releases", releases):
            with self.assertRaisesRegex(publish.ReleaseError, f"does not list v{self.now} after publication"):
                self.run_all()
        self.assertEqual(self.out, [f"v{self.now}"])

    def test_the_website_leads_to_a_release_as_soon_as_it_is_public(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        new = publish.successor(self.now)
        self.assertEqual(self.run_all()[3], f"v{new}")
        site = self.site()
        self.assertEqual((site["version"], site["date"], site["notarized"]),
                         (new, self.rows[0]["published_at"][:10], False))
        self.assertEqual({target: app["url"] for target, app in site["apps"].items()},
                         {target: f"https://github.com/{publish.REPO}/releases/download/v{new}/{publish.app_name(f'v{new}', target)}"
                          for target in publish.PLATFORMS})
        # Last of all, on the newest main, and under a name that the list of changes leaves out.
        self.assertEqual([d for d in self.did if d.startswith(("git fetch --quiet --tags", "git commit", "git push"))][-5:],
                         ["git fetch --quiet --tags --force origin main",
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
        (repo / publish.SITE).parent.mkdir(parents=True)
        git(repo, "init", "--quiet")
        for name, found in (("README.md", None), (publish.SITE, ""), ("site/index.html", "site/index.html\n")):
            (repo / name).write_text("new")
            git(repo, "add", ".")
            git(repo, "commit", "--quiet", "-m", name)
            if found is None:
                git(repo, "tag", f"v{self.now}")
            else:
                self.assertEqual(git(repo, *looked[1:]), found)

    def test_a_mac_gets_the_disk_image_where_both_have_one(self):
        macs = ("aarch64-apple-darwin", "x86_64-apple-darwin")
        for with_image in ((), macs[:1], macs):
            release = self.draft("v9.8.7", False)
            release["assets"] = [asset for asset in release["assets"] if not asset["name"].endswith(".dmg")]
            release["assets"] += [dict(name=name, size=7, browser_download_url=f"https://example.com/v9.8.7/{name}")
                                  for name in (f"Spool-v9.8.7-{target}.dmg" for target in with_image)]
            with patch.multiple(publish, ROOT=self.root, commit=lambda title, files, change: change()):
                publish.website(release)
            endings = {target: ending for target, (_, ending) in publish.PLATFORMS.items()}
            endings |= dict.fromkeys(with_image, ".dmg")
            self.assertEqual({target: app["url"] for target, app in self.site()["apps"].items()},
                             {target: f"https://github.com/{publish.REPO}/releases/download/v9.8.7/Spool-v9.8.7-{target}{ending}"
                              for target, ending in endings.items()})
            for mac in macs:
                self.assertEqual(self.site()["apps"][mac]["size"] == 7, mac in with_image)

    def test_the_website_does_not_use_an_asset_download_url(self):
        release = self.draft("v9.8.7", False)
        for asset in release["assets"]:
            asset["browser_download_url"] = "https://outside.example/file"
        with patch.multiple(publish, ROOT=self.root, commit=lambda title, files, change: change()):
            publish.website(release)
        for target, app in self.site()["apps"].items():
            name = publish.app_name("v9.8.7", target)
            self.assertEqual(app["url"], f"https://github.com/{publish.REPO}/releases/download/v9.8.7/{name}")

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

    def test_the_words_of_the_notes_do_not_mark_the_app_as_notarized(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        text = ("Apple notarized its Mac apps in the notes.\n\n### New\n\n"
                "- **More.** [See](docs/queue.md) [aaaaaaaa]\n")
        with patch.object(publish, "written", return_value=text):
            self.run_all()
        self.assertIn("Apple notarized its Mac apps", self.page)
        self.assertFalse(self.site()["notarized"])

    def test_a_local_tag_left_by_an_old_publisher_does_not_block_publication(self):
        self.local_tags[f"v{self.now}"] = NEW
        self.assertEqual(self.run_all()[3], f"v{self.now}")
        self.assertEqual(self.local_tags, {})
        self.assertEqual(self.tags, {f"v{self.now}": NEW})

    def test_a_local_tag_left_by_an_old_publisher_does_not_pin_main(self):
        self.local_tags[f"v{self.now}"] = NEW
        self.head = OLD
        self.assertEqual(self.run_all()[3], f"v{self.now}")
        self.assertEqual(self.local_tags, {})
        self.assertEqual(self.tags, {f"v{self.now}": OLD})

    def test_a_tag_that_another_run_pushed_meanwhile_is_not_replaced(self):
        tag = f"v{self.now}"
        self.local_tags, red = {tag: OLD}, publish.red
        with patch.object(publish, "red", lambda: self.tags.update({tag: OLD}) or red()):
            with self.assertRaisesRegex(publish.ReleaseError, "Another run put"):
                self.run_all()
        self.assertFalse([d for d in self.did if "git tag -m" in d or "git push" in d])

    def test_resuming_an_untagged_draft_clears_the_stale_local_tag_before_publication(self):
        new = publish.successor(self.now)
        tag = f"v{new}"
        publish.bump(self.root, new)
        self.local_tags[tag] = OLD
        self.rows = [dict(self.draft(tag), target_commitish=NEW)]
        self.runs = [dict(id=1, html_url="u", head_sha=NEW, display_title=f"Build {tag}",
                          status="completed", conclusion="success")]
        self.assertEqual(self.run_all()[3], tag)
        self.assertEqual(self.tags, {tag: NEW})
        self.assertEqual(self.site()["version"], new)
        self.assertEqual(self.brew(), publish.formula_text(tag, self.sums(tag)))
        self.since = ""
        self.assertIsNone(self.run_all())

    def test_a_stale_local_tag_gives_way_to_the_one_on_github(self):
        origin, repo = self.root / "origin", self.root / "repo"
        origin.mkdir()
        git(origin, "init", "--quiet", "-b", "main")
        git(origin, "commit", "--quiet", "--allow-empty", "-m", "Before")
        git(self.root, "clone", "--quiet", str(origin), str(repo))
        git(repo, "tag", "v0.1.0")
        git(origin, "commit", "--quiet", "--allow-empty", "-m", "After")
        git(origin, "tag", "v0.1.0")
        head = git(origin, "rev-parse", "HEAD").strip()

        with patch.object(publish, "run", lambda *argv, **_: git(repo, *argv[1:]).strip()):
            self.assertEqual(publish.newest_main(), head)
        self.assertEqual(git(repo, "rev-parse", "v0.1.0").strip(), head)

    def test_a_checkout_that_cannot_fast_forward_says_what_to_do(self):
        failures = (
            publish.ReleaseError("fatal: Not possible to fast-forward, aborting."),
            subprocess.CalledProcessError(1, ["git", "merge"]),
        )
        for failure in failures:
            with self.subTest(failure=type(failure).__name__):
                with patch.object(publish, "run", side_effect=["", failure]):
                    with self.assertRaises(publish.ReleaseError) as stopped:
                        publish.newest_main()
                self.assertEqual(str(stopped.exception),
                                 f"Git could not fast-forward this checkout to the newest main. {failure}\n"
                                 "Rebase your own commits onto it and push them, "
                                 "or move them aside, then run this again.")

    def test_a_checkout_ahead_of_main_says_how_to_carry_on(self):
        with patch.object(publish, "run", side_effect=["", "", OLD, NEW]):
            with self.assertRaises(publish.ReleaseError) as stopped:
                publish.newest_main()
        self.assertEqual(str(stopped.exception),
                         "This checkout has commits that are not on origin/main. "
                         "Push them to main or move them aside, then run this again.")

    def test_a_dirty_checkout_names_what_blocks_the_release(self):
        with patch.object(publish, "run", return_value=" M release/publish.py") as status:
            with self.assertRaises(publish.ReleaseError) as stopped:
                publish.publish(None)
        self.assertEqual(str(stopped.exception),
                         "The checkout has uncommitted changes:\n M release/publish.py\nCommit or undo them first.")
        self.assertEqual(status.call_count, 1)

    def test_what_is_new_is_in_the_source_before_the_tag_and_then_on_the_page(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        new = f"v{publish.successor(self.now)}"
        text = "It is better.\n\n### New\n\n- **More.** [See](docs/queue.md) [aaaaaaaa]\n"
        with patch.object(publish, "written", return_value=text):
            self.run_all()
        link = f"https://github.com/ashlrai/spool/blob/{new}/docs/queue.md"
        self.assertEqual(self.changelog(new), f"It is better.\n\n### New\n\n- **More.** [See]({link})")
        # The commit keeps what each point rests on, and up to where the entry goes.
        made = next(d for d in self.did if d.startswith("git commit"))
        self.assertIn(f"-m Spool {new}\n\n{text}\nChanges-Until: {NEW} -- Cargo.toml ", made)
        self.assertTrue(made.endswith(f" {publish.CHANGELOG}"))
        self.assertLess(self.did.index(made), next(i for i, d in enumerate(self.did) if d.startswith("gh workflow run")))
        self.assertIn(f" into one team. It is better.\n\n## Get it\n", self.page)
        self.assertIn(f"\n\n## New\n\n- **More.** [See]({link})\n\n", self.page)
        self.assertTrue(self.page.endswith("\n\n---\n\nBuilt."))
        for target in publish.PLATFORMS:
            for name in (publish.app_name(new, target), publish.names(new, target)[0]):
                self.assertIn(f"](https://github.com/ashlrai/spool/releases/download/{new}/{name})", self.page)

    def test_words_in_the_notes_cannot_switch_off_the_checks(self):
        self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
        marks = ("skip ci", "CI Skip", "no ci", "skip actions", "actions skip")
        self.run_all(given=" ".join(f"[{mark}]" for mark in marks))
        made = next(d for d in self.did if d.startswith("git commit"))
        for mark in marks:
            self.assertNotIn(f"[{mark}]", made)
            self.assertIn(f"({mark})", made)

    def test_an_entry_by_hand_and_own_words_need_no_agent(self):
        tag, path = f"v{publish.successor(self.now)}", self.root / publish.CHANGELOG
        original = path.read_text(encoding="utf-8")
        with patch.object(publish, "written", side_effect=AssertionError("asked an agent")):
            for before, given, after in ((changelog.add(original, tag, "2030-01-01", "By hand."), "Not this.", "By hand."),
                                         (original, "See [this](docs/queue.md).",
                                          f"See [this](https://github.com/ashlrai/spool/blob/{tag}/docs/queue.md).")):
                path.write_text(before, encoding="utf-8")
                self.head, self.did, self.local_tags = NEW, [], {}
                self.rows, self.tags = [self.draft(f"v{self.now}", False)], {f"v{self.now}": OLD}
                for name in publish.VERSIONED:
                    shutil.copy(publish.ROOT / name, self.root / name)
                self.run_all(given=given)
                self.assertEqual(self.changelog(tag), after)
                self.assertEqual(path.read_text(encoding="utf-8").count(f"## {tag} ("), 1)
                self.assertEqual(publish.version(self.root), tag[1:])

    def test_a_version_that_somebody_raised_gets_its_entry_too(self):
        path = self.root / publish.CHANGELOG
        head, _, older = path.read_text(encoding="utf-8").split("\n## v", 2)
        path.write_text(f"{head}\n## v{older}", encoding="utf-8")
        self.rows = [self.draft("v0.0.1", False)]
        self.run_all()
        self.assertTrue(self.changelog(f"v{self.now}").startswith("What changed since v0.0.1, in the words of those who"))
        self.assertEqual(publish.version(self.root), self.now)
        self.assertEqual(self.out, [f"v{self.now}"])
        # Now it is there, and nothing has to be committed.
        self.rows, self.tags, self.local_tags, self.did = [self.draft("v0.0.1", False)], {}, {}, []
        self.run_all()
        self.assertFalse([d for d in self.did if f"-m Spool v{self.now}\n" in d])

    def test_an_entry_combines_changes_once_even_without_agent_notes(self):
        copied = []

        class Changes(list):
            def __add__(self, other):
                copied.append(len(self) + len(other))
                return super().__add__(other)

        sent = Changes([dict(title="Sent")] * 100)
        own = [dict(title="Own")] * 100
        for answer in (None, "Agent notes."):
            with self.subTest(answer=answer):
                copied.clear()
                with patch.object(publish, "run", return_value=NEW + "\0" + OLD), \
                        patch.object(publish, "merged", return_value=(sent, own)), \
                        patch.object(publish, "written", return_value=answer) as written, \
                        patch.object(changelog, "titles", return_value="Commit titles.") as titles:
                    self.assertEqual(publish.entry("v0.1.1", "v0.1.0"), answer or "Commit titles.")
                self.assertEqual(copied, [200])
                self.assertEqual(written.call_args[0][1], [*sent, *own])
                if answer is None:
                    self.assertIs(titles.call_args[0][0], written.call_args[0][1])
                else:
                    titles.assert_not_called()

    def test_an_entry_without_a_cutoff_ends_at_the_commit_that_added_it(self):
        repo = self.root / "repo"
        repo.mkdir()
        git(repo, "init", "--quiet", "-b", "main")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Before")
        git(repo, "tag", "v0.1.0")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Documented")
        (repo / publish.CHANGELOG).write_text("# Changelog\n\n## v0.1.0 (2026-01-01)\n\nBy hand.\n", encoding="utf-8")
        git(repo, "add", ".")
        git(repo, "commit", "--quiet", "-m", "Notes by hand")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Late")

        def run(*argv, **_):
            return "[]" if argv[0] == "gh" else git(repo, *argv[1:]).strip()

        with patch.object(publish, "run", run), patch.object(publish, "written", return_value=None) as asked:
            publish.entry("v0.1.1", "v0.1.0")
        self.assertEqual([change["title"] for change in asked.call_args[0][1]], ["Late"])

    def test_a_pull_request_is_one_change_and_each_of_the_loop_too(self):
        repo, pulls = self.root / "repo", []
        repo.mkdir()
        git(repo, "init", "--quiet", "-b", "main")

        def commit(message, who="a"):
            git(repo, "commit", "--quiet", "--allow-empty", "-m", message, who=who)
            return git(repo, "rev-parse", "HEAD").strip()

        def merge(title, body, *commits, stranger=False):
            git(repo, "checkout", "--quiet", "-b", "branch")
            made = [commit(*one) for one in commits]
            git(repo, "checkout", "--quiet", "main")
            git(repo, "merge", "--quiet", "--no-ff", "-m", "Merge pull request", "-m", title, "branch")
            git(repo, "branch", "--quiet", "-D", "branch")
            sha = git(repo, "rev-parse", "HEAD").strip()
            pulls.append(dict(mergeCommit=dict(oid=sha), title=title, body=body, isCrossRepository=stranger))
            return sha[:8], [one[:8] for one in made]

        def run(*argv, **_):
            return json.dumps(pulls) if argv[0] == "gh" else git(repo, *argv[1:]).strip()

        commit("Before")
        git(repo, "tag", "v0.1.0")
        old, _ = merge("Old", "It is old.", ("WIP old",))
        one, _ = merge("Show it", "People see it.\n\n\U0001f916 Made with a tool", ("WIP a",), ("WIP b",))
        loop, (first, second, repair) = merge(
            "Fix it and 1 more", "Both.\n\n<!-- added by a tool -->", ("Fix it\n\nIt broke.\n\nReviewed by b: good", "Spool"),
            ("Fix that\n\nSpool-Job: 1", "Spool"), ("Repair a test",))
        _, (theirs,) = merge("Look here", "Changed after the merge.", ("Add a line\n\nAs it was.",), stranger=True)
        marked = commit("Agent assisted repair\n\nSpool-Job: 2", "Contributor")[:8]
        direct = commit("Go straight to main")[:8]
        commit("Spool v0.1.1 on the website")
        with patch.object(publish, "run", run):
            sent, own = publish.merged("v0.1.0")
            self.assertEqual([tuple(change.values()) for change in sent], [
                (direct, "Go straight to main", ""), (marked, "Agent assisted repair", ""),
                (theirs, "Add a line", "As it was."),
                (loop, "Fix it and 1 more", "Both."), (one, "Show it", "People see it."), (old, "Old", "It is old.")])
            self.assertEqual([tuple(change.values()) for change in own],
                             [(second, "Fix that", ""), (first, "Fix it", "It broke.")])
            # What was released after its entry was written stands in the next one.
            (repo / publish.CHANGELOG).write_text("## v0.1.0 (2026-01-01)\n")
            git(repo, "add", ".")
            git(repo, "commit", "--quiet", "-m", f"Spool v0.1.0\n\nIt works.\n\nChanges-Until: {old}")
            with patch.object(publish, "written", return_value=None) as asked:
                text = publish.entry("v0.1.1", "v0.1.0")
            self.assertEqual([change["title"] for change in asked.call_args[0][1]],
                             [change["title"] for change in sent[:-1] + own])
            self.assertIn("### Changed\n\n- `Go straight to main`\n", text)
            for title in ("Fix it", "Fix that", "Agent assisted repair"):
                self.assertIn(f"- `{title}`", text)
            self.assertNotIn("by itself", text)
            self.assertTrue(text.endswith("/compare/v0.1.0...v0.1.1)"))
            with patch.object(publish, "written", return_value="Clear release notes."):
                self.assertEqual(publish.entry("v0.1.1", "v0.1.0"), "Clear release notes.")

    def test_a_co_author_as_github_writes_it_does_not_reach_the_release_notes(self):
        fields = "\0".join((NEW, OLD, "Spool", "Repair it", "It works.\n\nCo-authored-by: A <a@localhost>",
                            "2026-12-01T00:00:00+00:00", ""))
        with patch.object(publish, "run", return_value=fields):
            _, own = publish.merged("v0.1.0")
        self.assertEqual(own, [dict(commit=NEW[:8], title="Repair it", text="It works.")])

    def test_review_trailers_are_discarded_in_one_split(self):
        body = "It works.\n\n" + "Reviewed by a: good\n" * 1000
        fields = "\0".join((NEW, OLD, "Spool", "Repair it", body,
                            "2026-12-01T00:00:00+00:00", ""))
        sizes = []
        real = re.split

        def split(*args, **kwargs):
            parts = real(*args, **kwargs)
            sizes.append(len(parts))
            return parts

        with patch.object(publish, "run", return_value=fields), patch.object(publish.re, "split", split):
            sent, own = publish.merged("v0.1.0")
        self.assertEqual(sent, [])
        self.assertEqual(own, [dict(commit=NEW[:8], title="Repair it", text="It works.")])
        self.assertEqual(sizes, [2])

    def test_terminal_controls_in_commit_words_do_not_reach_the_release_notes(self):
        repo = self.root / "repo"
        repo.mkdir()
        git(repo, "init", "--quiet", "-b", "main")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Before")
        git(repo, "tag", "v0.1.0")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Show it\x1b[2K", "-m", "Now\x1b[31m red")
        sha = git(repo, "rev-parse", "HEAD").strip()

        def run(*argv, **_):
            return "[]" if argv[0] == "gh" else git(repo, *argv[1:]).strip()

        with patch.object(publish, "run", run):
            sent, own = publish.merged("v0.1.0")
        self.assertEqual(sent, [dict(commit=sha[:8], title="Show it[2K", text="Now[31m red")])
        self.assertEqual(own, [])

    def test_a_linked_private_file_cannot_be_published_as_release_notes(self):
        with tempfile.TemporaryDirectory() as room:
            for folder in (self.root, Path(room)):
                with self.subTest(folder=folder):
                    secret = folder / "private.md"
                    secret.write_text("## v0.1.0 (2026-01-01)\n\nPrivate account key.\n", encoding="utf-8")
                    path = self.root / publish.CHANGELOG
                    path.unlink()
                    path.symlink_to(secret)
                    with patch.object(publish, "ROOT", self.root), \
                            patch.object(Path, "open", side_effect=AssertionError("read a private file")):
                        with self.assertRaisesRegex(publish.ReleaseError,
                                                    "The changelog is not the file in this checkout"):
                            publish.notes("v0.1.0", None, self.draft("v0.1.0"))

    def test_a_private_file_cannot_be_sent_as_the_changelog(self):
        with tempfile.TemporaryDirectory() as room:
            secret = Path(room) / "private.md"
            secret.write_text("## v0.1.0 (2026-01-01)\n\nPrivate account key.\n", encoding="utf-8")
            path = self.root / publish.CHANGELOG
            path.unlink()
            path.symlink_to(secret)
            answer = json.dumps({"factories": [dict(pool=str(self.root / "pool.json"), state="working")]})
            with patch.multiple(publish, ROOT=self.root), \
                    patch.object(publish, "run", return_value=answer) as run, \
                    patch.object(publish, "entries", wraps=publish.entries) as read, \
                    patch.object(publish.time, "sleep"):
                self.assertIsNone(publish.written("v0.1.0", []))
            read.assert_not_called()
            run.assert_called_once_with("spool", "factories", "--json")

    def test_a_checkout_file_cannot_be_sent_as_the_changelog(self):
        secret = self.root / "private.md"
        secret.write_text("## v0.1.0 (2026-01-01)\n\nPrivate account key.\n", encoding="utf-8")
        path = self.root / publish.CHANGELOG
        path.unlink()
        path.symlink_to(secret)
        answer = json.dumps({"factories": [dict(pool=str(self.root / "pool.json"), state="working")]})
        with patch.multiple(publish, ROOT=self.root), \
                patch.object(publish, "run", return_value=answer), \
                patch.object(publish, "entries", wraps=publish.entries) as read, \
                patch.object(publish.time, "sleep"):
            self.assertIsNone(publish.written("v0.1.0", []))
        read.assert_not_called()

    def test_malformed_job_text_leaves_release_notes_to_the_fallback(self):
        for text in (42, " \n\t"):
            with self.subTest(text=text):
                def run(*argv, **_):
                    if argv[1] == "factories":
                        return json.dumps({"factories": [dict(pool=str(self.root / "pool.json"), state="working")]})
                    if "status" in argv:
                        return '{"status": "verified"}'
                    if "patch" in argv:
                        return json.dumps({"edits": {"entry.md": text}})
                    return "{}"

                with patch.multiple(publish, ROOT=self.root, run=run), patch.object(publish.time, "sleep"):
                    self.assertIsNone(publish.written("v0.1.0", []))

    def test_a_factory_command_timeout_does_not_stop_the_release_notes(self):
        with patch.object(publish, "run", side_effect=subprocess.TimeoutExpired("spool", 60)):
            self.assertIsNone(publish.written("v0.1.0", []))

    def test_a_lost_factory_answer_does_not_end_the_release_notes_wait(self):
        answers = [
            json.dumps({"factories": [dict(pool=str(self.root / "pool.json"), state="working")]}),
            "{}",
            subprocess.TimeoutExpired("spool", 60),
            '{"status": "verified"}',
            '{"edits": {"entry.md": "Better."}}',
        ]
        with patch.multiple(publish, ROOT=self.root), \
                patch.object(publish, "run", side_effect=answers), patch.object(publish.time, "sleep"):
            self.assertEqual(publish.written("v0.1.0", []), "Better.")

    def test_a_lost_answer_does_not_throw_away_a_finished_release_note(self):
        answers = [
            json.dumps({"factories": [dict(pool=str(self.root / "pool.json"), state="working")]}),
            "{}",
            '{"status": "verified"}',
            subprocess.TimeoutExpired("spool", 60),
            '{"status": "verified"}',
            '{"edits": {"entry.md": "Better."}}',
        ]
        with patch.multiple(publish, ROOT=self.root), \
                patch.object(publish, "run", side_effect=answers), patch.object(publish.time, "sleep"):
            self.assertEqual(publish.written("v0.1.0", []), "Better.")

    def test_repeated_lost_answers_cancel_the_release_note_job(self):
        jobs, cancelled = [], []

        def run(*argv, **_):
            if argv[1] == "factories":
                return json.dumps({"factories": [dict(pool=str(self.root / "pool.json"), state="working")]})
            if argv[3:5] == ("queue", "add"):
                jobs.append(argv[argv.index("--id") + 1])
            if argv[3:5] == ("queue", "status"):
                raise subprocess.TimeoutExpired("spool", 60)
            if argv[3:5] == ("queue", "cancel"):
                cancelled.append(argv[5])
            return "{}"

        with patch.multiple(publish, ROOT=self.root, run=run), patch.object(publish.time, "sleep"):
            self.assertIsNone(publish.written("v0.1.0", []))
        self.assertEqual(len(jobs), 1)
        self.assertEqual(cancelled, jobs)

    def test_malformed_factory_output_does_not_stop_the_release_notes(self):
        answer = json.dumps({"factories": None})
        with patch.object(publish, "run", return_value=answer):
            self.assertIsNone(publish.written("v0.1.0", []))

    def test_the_docs_are_not_read_whole_for_their_titles(self):
        root = self.root / "notes"
        (root / "docs").mkdir(parents=True)
        history = "# Changelog\n\n" + "".join(
            f"## v0.1.{number} (2026-01-01)\n\nOld {'x' * 99}.\n\n" for number in range(30))
        (root / publish.CHANGELOG).write_text(history, encoding="utf-8")
        whole = 0
        for number in range(4):
            text = f"# Page {number}\n" + ("x" * 99 + "\n") * 30
            whole += len(text)
            (root / "docs" / f"page{number}.md").write_text(text, encoding="utf-8")
        consumed, captured = {"docs": 0, "changelog": 0}, {}
        real_open = Path.open

        def opening(path, *args, **kwargs):
            file = real_open(path, *args, **kwargs)
            if path.parent != root / "docs" and path != root / publish.CHANGELOG:
                return file
            key = "changelog" if path == root / publish.CHANGELOG else "docs"

            class Counted:
                def __enter__(self):
                    return self

                def __exit__(self, *args):
                    return file.__exit__(*args)

                def read(self, *args, **kwargs):
                    text = file.read(*args, **kwargs)
                    consumed[key] += len(text)
                    return text

                def readline(self, *args, **kwargs):
                    text = file.readline(*args, **kwargs)
                    consumed[key] += len(text)
                    return text

            return Counted()

        def run(*argv, **_):
            if argv[1] == "factories":
                return json.dumps({"factories": [dict(pool=str(root / "pool.json"), state="working")]})
            if "add" in argv:
                room = Path(argv[5]).parent
                captured.update({path.name: path.read_text(encoding="utf-8") for path in room.iterdir()})
            if "patch" in argv:
                return '{"edits": {"entry.md": "Better."}}'
            if "status" in argv:
                return json.dumps({"status": "verified"})
            return "{}"

        with patch.multiple(publish, ROOT=root, run=run), \
                patch.object(Path, "open", opening), patch.object(publish.time, "sleep"):
            self.assertEqual(publish.written("v0.1.0", []), "Better.")
        self.assertEqual(json.loads(captured["pages.json"]),
                         {f"page{number}": f"Page {number}" for number in range(4)})
        self.assertLess(consumed["docs"] * 10, whole)
        self.assertLess(consumed["changelog"] * 5, len(history))

    def test_a_release_waits_a_few_minutes_for_an_agent_and_no_longer(self):
        asked, states = [], []

        def run(*argv, **_):
            asked.append(argv)
            if argv[1] == "factories":
                return json.dumps({"factories": self.factories})
            if "add" in argv:
                room = Path(argv[5]).parent
                self.files = {path.name: path.read_text(encoding="utf-8") for path in room.iterdir()}
            if "patch" in argv:
                return '{"edits": {"entry.md": "Better."}}'
            return json.dumps({"status": states.pop(0) if len(states) > 1 else states[0]} if states else {})

        def written(*then, factories=(("/one", "resting"), ("/two", "working")),
                    changes=({"commit": "1" * 8, "title": "One", "text": ""},)):
            self.factories = [dict(pool=f"{folder}/pool.json", state=state) for folder, state in factories]
            asked.clear()
            states[:] = then
            now = iter(range(0, 10_000, 30))
            with patch.object(publish, "run", run), patch.object(publish, "say"), \
                    patch.object(publish.time, "sleep"), patch.object(publish.time, "monotonic", lambda: next(now)):
                return publish.written("v0.1.0", list(changes))

        self.assertEqual(written({}, "queued", "running", "paused", "verified"), "Better.")
        # The factory at work gets it, ahead of all others.
        self.assertEqual({argv[2] for argv in asked[1:]}, {"/two/pool.json"})
        self.assertIn(("--priority", "255"), [argv[-2:] for argv in asked])
        mission = json.loads(self.files.pop("mission.json"))
        self.assertEqual(set(mission["files"]), set(self.files))
        self.assertEqual((mission["writable"], self.files["entry.md"]), (["entry.md"], ""))
        self.assertIn('"title": "One"', self.files["changes.json"])
        self.assertEqual(self.files["before.md"].count("\n## v"), 2)
        self.assertIn("queue", json.loads(self.files["pages.json"]))
        # Many changes say less each, so that one request holds them.
        self.assertEqual(written({}, "verified", changes=[{"commit": "1" * 8, "title": "One", "text": "a" * 1500}] * 3000), "Better.")
        self.assertTrue(80_000 < len(self.files["changes.json"]) < 120_000, len(self.files["changes.json"]))
        long_titles = [{"commit": "1" * 8, "title": "T" * 200, "text": ""}] * 800
        self.assertEqual(written({}, "verified", changes=long_titles), "Better.")
        self.assertLessEqual(len(self.files["changes.json"].encode("utf-8")), 110_000)
        for states_ in ({}, "failed"), ({}, "running", "held"), ({}, "blocked"):
            self.assertIsNone(written(*states_))
            self.assertFalse([argv for argv in asked if "cancel" in argv])
        self.assertIsNone(written({}, "queued"))
        self.assertIn("cancel", asked[-1])
        self.assertLess(len(asked), 2 * publish.PATIENCE + 5)
        self.assertIsNone(written(factories=[("/one", "resting")]))
        self.assertEqual(len(asked), 1)
        # If several work, it is the one that this checkout belongs to.
        around = str(publish.ROOT.parent)
        self.assertEqual(written({}, "verified", factories=[(name, "working") for name in ("/one", around, "/two")]), "Better.")
        self.assertEqual({argv[2] for argv in asked[1:]}, {f"{around}/pool.json"})
        here = str(publish.ROOT)
        self.assertEqual(written({}, "verified", factories=[(name, "working") for name in ("/one", here, "/two")]), "Better.")
        self.assertEqual({argv[2] for argv in asked[1:]}, {f"{here}/pool.json"})
        for folders in ((around, here), (here, around)):
            self.assertEqual(written({}, "verified", factories=[(name, "working") for name in folders]), "Better.")
            self.assertEqual({argv[2] for argv in asked[1:]}, {f"{here}/pool.json"})

    def test_release_notes_started_in_the_same_second_have_distinct_job_ids(self):
        jobs = []

        def run(*argv, **_):
            if argv[1] == "factories":
                return json.dumps({"factories": [dict(pool=str(self.root / "pool.json"), state="working")]})
            if argv[3:5] == ("queue", "add"):
                jobs.append(argv[argv.index("--id") + 1])
                return "{}"
            if argv[3:5] == ("queue", "status"):
                return '{"status": "verified"}'
            return '{"edits": {"entry.md": "Better."}}'

        with patch.multiple(publish, ROOT=self.root, run=run), \
                patch.object(publish.time, "sleep"), patch.object(publish.time, "time", return_value=123):
            for _ in range(2):
                self.assertEqual(publish.written("v0.1.0", []), "Better.")
        self.assertEqual(len(set(jobs)), 2)

    def test_empty_change_text_is_not_copied_to_fit_long_titles(self):
        slices, captured = [], {}

        class Text(str):
            def __getitem__(self, key):
                slices.append(key)
                return super().__getitem__(key)

        changes = [dict(commit="1" * 8, title="T" * 200, text=Text("")) for _ in range(800)]

        def run(*argv, **_):
            if argv[1] == "factories":
                return json.dumps({"factories": [dict(pool=str(self.root / "pool.json"), state="working")]})
            if "add" in argv:
                captured["changes"] = (Path(argv[5]).parent / "changes.json").read_text(encoding="utf-8")
            if "status" in argv:
                return '{"status": "verified"}'
            if "patch" in argv:
                return '{"edits": {"entry.md": "Better."}}'
            return "{}"

        with patch.multiple(publish, ROOT=self.root, run=run), patch.object(publish.time, "sleep"):
            self.assertEqual(publish.written("v0.1.0", changes), "Better.")
        self.assertEqual(len(slices), 0)
        self.assertLessEqual(len(captured["changes"].encode("utf-8")), 110_000)
        self.assertEqual(json.loads(captured["changes"]), changes[:400])

    def test_a_lost_answer_does_not_end_the_wait_but_many_in_a_row_do(self):
        row = dict(status="completed", conclusion="success", html_url="u")
        lost = publish.ReleaseError("gh api failed")
        with patch.object(publish, "say"), patch.object(publish.time, "sleep"), \
                patch.object(publish, "newest_build", side_effect=[lost, None, row]) as look:
            self.assertEqual(publish.wait("the checks", look, 90), row)
            look.reset_mock()
            look.side_effect = lost
            with self.assertRaises(publish.ReleaseError) as stopped:
                publish.wait("the checks", look, 90)
            self.assertEqual(str(stopped.exception),
                             "Could not check GitHub for the checks after 15 tries. gh api failed\n"
                             "Check that gh can reach GitHub and is signed in, then run this again.")
            self.assertEqual(look.call_count, 15)

    def test_a_wait_that_is_too_long_says_how_to_carry_on(self):
        now = iter((0, 0, 90 * 60 + 1))
        with patch.object(publish, "say"), patch.object(publish.time, "sleep"), \
                patch.object(publish.time, "monotonic", lambda: next(now)):
            with self.assertRaises(publish.ReleaseError) as stopped:
                publish.wait("the checks", lambda: None, 90)
        self.assertEqual(str(stopped.exception),
                         "the checks took more than 90 minutes. "
                         "Check that GitHub started the workflow, then run this again.")

    def test_a_wait_that_is_too_long_names_the_stuck_run(self):
        row = dict(status="in_progress", conclusion=None, html_url="u")
        now = iter((0, 0, 90 * 60 + 1))
        with patch.object(publish, "say"), patch.object(publish.time, "sleep"):
            with patch.object(publish.time, "monotonic", lambda: next(now)):
                with self.assertRaises(publish.ReleaseError) as stopped:
                    publish.wait("the checks", lambda: row, 90)
        self.assertEqual(str(stopped.exception),
                         "the checks took more than 90 minutes: u. "
                         "Open the link, repair the cause, then run this again.")

    def test_a_write_that_stops_puts_every_version_back(self):
        original = {name: (self.root / name).read_text(encoding="utf-8") for name in publish.VERSIONED}
        real = Path.write_text
        calls = {"n": 0}

        def write(self, text, *args, **kwargs):
            calls["n"] += 1
            if calls["n"] == 2:
                real(self, "", *args, **kwargs)
                raise error
            return real(self, text, *args, **kwargs)

        for error in (OSError("disk full"), KeyboardInterrupt()):
            with self.subTest(error=type(error).__name__):
                calls["n"] = 0
                with patch.object(Path, "write_text", write):
                    with self.assertRaises(type(error)):
                        publish.bump(self.root, "9.8.7")
                for name, text in original.items():
                    self.assertEqual((self.root / name).read_text(encoding="utf-8"), text, name)

    def test_an_unreadable_version_file_puts_earlier_versions_back(self):
        original = {name: (self.root / name).read_bytes() for name in publish.VERSIONED}
        bad = self.root / publish.VERSIONED[1]
        bad.write_bytes(b"\xff")
        with self.assertRaises(UnicodeError):
            publish.bump(self.root, "9.8.7")
        for name, data in original.items():
            self.assertEqual((self.root / name).read_bytes(), b"\xff" if name == publish.VERSIONED[1] else data)

    def test_a_missing_notes_file_is_named_when_a_release_stops(self):
        missing = self.root / "notes-that-are-not-there.md"
        done = subprocess.run([sys.executable, "-B", str(publish.ROOT / "release/publish.py"),
                               "--notes", str(missing)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf-8")
        self.assertNotEqual(done.returncode, 0)
        self.assertIn(str(missing), done.stderr)
        self.assertIn("FileNotFoundError", done.stderr)
        self.assertIn("Create or fix the file, or run without --notes", done.stderr)
        self.assertNotIn("Run it again to carry on", done.stderr)
        empty = self.root / "empty-notes.md"
        empty.write_text("\n", encoding="utf-8")
        done = subprocess.run([sys.executable, "-B", str(publish.ROOT / "release/publish.py"),
                               "--notes", str(empty)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf-8")
        self.assertNotEqual(done.returncode, 0)
        self.assertIn(f"notes file {empty} is empty", done.stderr)
        self.assertIn("run without --notes", done.stderr)

    def test_cli_does_not_shadow_the_notes_formatter(self):
        given = self.root / "notes.md"
        given.write_text("What is new.\n", encoding="utf-8")
        for argv in (["publish.py"], ["publish.py", "--notes", str(given)]):
            with patch.object(sys, "argv", argv), \
                    patch.object(sys.modules["spool_release"], "run", side_effect=publish.ReleaseError("stop")), \
                    patch.object(sys, "exit"):
                ns = runpy.run_path(str(publish.ROOT / "release/publish.py"), run_name="__main__")
            self.assertTrue(callable(ns["notes"]))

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

    def test_updating_the_formula_reads_its_old_text_once(self):
        path = self.root / publish.FORMULA
        reads = []
        real = Path.read_text

        def read(target, *args, **kwargs):
            if target == path:
                reads.append(target)
            return real(target, *args, **kwargs)

        with patch.multiple(publish, ROOT=self.root, checksums=self.sums,
                            commit=lambda title, files, change: change()), \
                patch.object(Path, "read_text", read):
            publish.formula(self.draft("v9.8.7", False))
        self.assertEqual(reads, [path])
        self.assertEqual(self.brew(), publish.formula_text("v9.8.7", self.sums("v9.8.7")))

    def test_raising_the_version_leaves_the_formula_until_the_packages_exist(self):
        kept = self.brew()
        publish.bump(self.root, "9.8.7")
        self.assertEqual(self.brew(), kept)

    def test_a_draft_with_duplicate_file_names_is_not_published(self):
        tag = f"v{self.now}"
        draft = self.draft(tag)
        draft["assets"][-1] = dict(draft["assets"][0])
        self.rows, self.tags = [draft], {tag: NEW}
        with self.assertRaisesRegex(publish.ReleaseError, "duplicate file names. Delete the draft and run this again"):
            self.run_all()
        self.assertEqual(self.out, [])

    def test_a_draft_with_an_unrelated_file_in_place_of_a_package_is_not_published(self):
        tag = f"v{self.now}"
        draft = self.draft(tag)
        draft["assets"][0] = dict(name="unrelated", size=1)
        self.rows, self.tags = [draft], {tag: NEW}
        with self.assertRaisesRegex(publish.ReleaseError, "missing a package. Delete the draft and run this again"):
            self.run_all()
        self.assertEqual(self.out, [])

    def test_a_draft_without_checksums_is_not_published(self):
        tag = f"v{self.now}"
        draft = self.draft(tag)
        draft["assets"][-3] = dict(name="unrelated", size=1)
        self.rows, self.tags = [draft], {tag: NEW}
        with self.assertRaisesRegex(publish.ReleaseError, "missing SHA256SUMS. Delete the draft and run this again"):
            self.run_all()
        self.assertEqual(self.out, [])

    def test_an_incomplete_draft_says_to_delete_it_and_run_again(self):
        tag = f"v{self.now}"
        draft = self.draft(tag)
        draft["assets"].pop()
        self.rows, self.tags = [draft], {tag: NEW}
        with self.assertRaisesRegex(publish.ReleaseError, "Delete the draft and run this again"):
            self.run_all()
        self.assertEqual(self.out, [])

    def test_a_missing_draft_after_the_build_says_to_run_again(self):
        tag = f"v{self.now}"
        with patch.object(publish, "drafted", return_value=None):
            with self.assertRaisesRegex(publish.ReleaseError,
                                        f"GitHub does not list a draft of {tag} after the build. Run this again."):
                self.run_all()
        self.assertEqual(self.out, [])

    def test_a_draft_targeting_the_wrong_commit_says_to_delete_it_and_run_again(self):
        tag = f"v{self.now}"
        self.runs = [dict(id=1, html_url="u", head_sha=NEW, display_title=f"Build {tag}",
                          status="completed", conclusion="success")]
        with patch.object(publish, "drafted", return_value=dict(self.draft(tag), target_commitish=OLD)):
            with self.assertRaisesRegex(publish.ReleaseError,
                                        f"targets {OLD} instead of {NEW}. Delete the draft and run this again"):
                self.run_all()
        self.assertEqual(self.out, [])

    def test_bad_checksums_of_a_public_release_say_how_to_go_on(self):
        advice = "Run `gh release edit v1.2.3 --prerelease`, then run this again."
        line = "a" * 64 + "  spool\n"
        for text in ("unreadable\n", line + line):
            with self.subTest(text=text), patch.object(publish, "run", return_value=text):
                with self.assertRaises(publish.ReleaseError) as stopped:
                    publish.checksums("v1.2.3")
                self.assertIn(advice, str(stopped.exception))
        with self.assertRaises(publish.ReleaseError) as stopped:
            publish.formula_text("v1.2.3", {})
        self.assertIn(advice, str(stopped.exception))

    def test_a_checksum_listed_twice_is_rejected(self):
        first, second = "a" * 64, "b" * 64
        text = f"{first}  spool\n{second}  spool\n"
        with patch.object(publish, "run", return_value=text):
            with self.assertRaisesRegex(publish.ReleaseError, "lists spool twice"):
                publish.checksums("v1.2.3")

    def test_a_malformed_public_release_tag_cannot_reach_git_as_an_option(self):
        bad = "--output=/tmp/outside"
        self.rows, self.tags = [dict(self.draft(f"v{self.now}", False), tag_name=bad)], {bad: NEW}
        with self.assertRaisesRegex(publish.ReleaseError, "Unexpected release tag"):
            self.run_all()
        self.assertFalse([d for d in self.did if d.startswith("git diff")])

    def test_a_public_release_with_another_tag_says_how_to_carry_on(self):
        self.rows = [dict(self.draft(f"v{self.now}", False), tag_name="nightly")]
        with self.assertRaises(publish.ReleaseError) as stopped:
            self.run_all()
        self.assertEqual(str(stopped.exception),
                         "Unexpected release tag: nightly. "
                         "Mark that release as a pre-release on GitHub, then run this again.")
        self.rows[0]["prerelease"] = True
        self.assertEqual(self.run_all()[3], f"v{self.now}")

    def test_a_malformed_cutoff_trailer_cannot_reach_git_as_an_option(self):
        repo, git_calls = self.root / "repo", []
        repo.mkdir()
        git(repo, "init", "--quiet", "-b", "main")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Before")
        git(repo, "tag", "v0.1.0")
        (repo / publish.CHANGELOG).write_text("# Changelog\n\n## v0.1.0 (2026-01-01)\n\nBy hand.\n", encoding="utf-8")
        git(repo, "add", ".")
        git(repo, "commit", "--quiet", "-m", "Notes\n\nChanges-Until: --output=/tmp/outside")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "After")

        def run(*argv, **_):
            if argv[0] == "gh":
                return "[]"
            git_calls.append(argv)
            return git(repo, *argv[1:]).strip()

        with patch.object(publish, "run", run), patch.object(publish, "written", return_value=None) as asked:
            publish.entry("v0.1.1", "v0.1.0")
        self.assertEqual([change["title"] for change in asked.call_args[0][1]], ["After"])
        self.assertFalse(any("--output=/tmp/outside" in arg for argv in git_calls for arg in argv))
        with patch.object(publish, "run", side_effect=AssertionError("ran git")):
            with self.assertRaisesRegex(publish.ReleaseError, "Unexpected revision"):
                publish.merged("--output=/tmp/outside")

    def test_a_malformed_tag_cannot_reach_gh_or_the_homebrew_formula(self):
        for bad in ("--help", 'v1.0.0"#{system("id")}"', "v1.0.0\n  system 'id'"):
            with self.assertRaisesRegex(publish.ReleaseError, "Unexpected release tag"):
                publish.formula_text(bad, {})
            with patch.object(publish, "run", side_effect=AssertionError("ran gh")):
                with self.assertRaisesRegex(publish.ReleaseError, "Unexpected release tag"):
                    publish.checksums(bad)

    def test_a_malformed_checksum_cannot_reach_the_homebrew_formula(self):
        tag = "v1.0.0"
        name = publish.names(tag, publish.BREW[0][2])[0]
        for bad in ('a"#{system("id")}"', "a\n  system 'id'", "not-a-sha256", 123):
            sums = self.sums(tag)
            sums[name] = bad
            with self.subTest(bad=bad):
                with self.assertRaisesRegex(publish.ReleaseError, f"invalid checksum for {re.escape(name)}"):
                    publish.formula_text(tag, sums)

    def test_malformed_pull_request_output_does_not_stop_the_release_notes(self):
        repo = self.root / "repo"
        repo.mkdir()
        git(repo, "init", "--quiet", "-b", "main")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Before")
        git(repo, "tag", "v0.1.0")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Change")

        def run(*argv, **_):
            return "[{}]" if argv[0] == "gh" else git(repo, *argv[1:]).strip()

        with patch.object(publish, "run", run):
            sent, own = publish.merged("v0.1.0")
        self.assertEqual([change["title"] for change in sent], ["Change"])
        self.assertEqual(own, [])

    def test_a_pull_request_lookup_timeout_leaves_commit_titles_for_release_notes(self):
        fields = "\0".join((NEW, OLD, "a", "Change", "", "2026-12-01T00:00:00+00:00", ""))
        with patch.object(publish, "run", side_effect=[fields, subprocess.TimeoutExpired("gh", 60)]):
            sent, own = publish.merged("v0.1.0")
        self.assertEqual(sent, [dict(commit=NEW[:8], title="Change", text="")])
        self.assertEqual(own, [])

    def test_a_pull_request_without_a_body_is_used_for_release_notes(self):
        repo = self.root / "repo"
        repo.mkdir()
        git(repo, "init", "--quiet", "-b", "main")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Before")
        git(repo, "tag", "v0.1.0")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Change")
        sha = git(repo, "rev-parse", "HEAD").strip()
        pulls = [dict(mergeCommit=dict(oid=sha), title="Change", body=None, isCrossRepository=False)]

        def run(*argv, **_):
            return json.dumps(pulls) if argv[0] == "gh" else git(repo, *argv[1:]).strip()

        with patch.object(publish, "run", run):
            sent, own = publish.merged("v0.1.0")
        self.assertEqual(sent, [dict(commit=sha[:8], title="Change", text="")])
        self.assertEqual(own, [])

    def test_release_notes_read_only_the_pull_requests_since_the_last_release(self):
        repo, read = self.root / "repo", []
        repo.mkdir()
        git(repo, "init", "--quiet", "-b", "main")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Before")
        git(repo, "tag", "v0.1.0")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Change")
        sha = git(repo, "rev-parse", "HEAD").strip()
        today = datetime.now(timezone.utc).date().isoformat()
        new = dict(mergeCommit=dict(oid=sha), title="New", body="", isCrossRepository=False, day=today)
        pulls = [new, *[dict(new, mergeCommit=dict(oid=OLD), title="Old", day="2020-01-01")] * 500]

        def run(*argv, **_):
            if argv[0] != "gh":
                return git(repo, *argv[1:]).strip()
            since = next((arg.split(">=")[1] for arg in argv if arg.startswith("merged:>=")), "")
            rows = [row for row in pulls if row["day"] >= since][:int(argv[argv.index("--limit") + 1])]
            read.extend(rows)
            return json.dumps(rows)

        with patch.object(publish, "run", run):
            sent, _ = publish.merged("v0.1.0")
        self.assertEqual([change["title"] for change in sent], ["New"])
        self.assertEqual(len(read), 1)

    def test_shared_commit_dates_are_parsed_once(self):
        fields = "\0".join(
            "\0".join((f"{number:040x}", f"{number - 1:040x}", "a",
                        f"Change {number}", "", "2026-12-01T00:00:00+00:00"))
            for number in range(100, 0, -1)) + "\0"
        with patch.object(publish, "run", side_effect=[fields, "[]"]) as read, \
                patch.object(publish, "datetime", wraps=datetime) as dates:
            sent, own = publish.merged("v0.1.0")
        self.assertEqual(dates.fromisoformat.call_count, 1)
        self.assertEqual(own, [])
        self.assertEqual([row["title"] for row in sent],
                         [f"Change {number}" for number in range(100, 0, -1)])
        self.assertIn("merged:>=2026-12-01", read.call_args[0])

    def test_loop_changes_do_not_read_pull_requests(self):
        fields = "\0".join(
            "\0".join((f"{number:040x}", f"{number - 1:040x}", "Spool",
                        f"Repair {number}", "", "2026-12-01T00:00:00+00:00"))
            for number in range(20, 0, -1)) + "\0"
        with patch.object(publish, "run", return_value=fields) as read, \
                patch.object(publish, "datetime", wraps=datetime) as dates:
            sent, own = publish.merged("v0.1.0")
        dates.fromisoformat.assert_not_called()
        self.assertEqual(sent, [])
        self.assertEqual([row["title"] for row in own],
                         [f"Repair {number}" for number in range(20, 0, -1)])
        self.assertEqual(read.call_count, 1)
        self.assertEqual(read.call_args[0][0], "git")

    def test_a_change_that_only_begins_like_a_version_commit_is_listed(self):
        fields = "\0".join((NEW, OLD, "a", "Spool validates worker files", "",
                            "2026-12-01T00:00:00+00:00", ""))
        pulls = [dict(mergeCommit=dict(oid=NEW), title="Spool validates worker files",
                      body="Validation is covered.", isCrossRepository=False)]
        with patch.object(publish, "run", side_effect=[fields, json.dumps(pulls)]):
            sent, own = publish.merged("v0.1.0")
        self.assertEqual(sent, [dict(commit=NEW[:8], title="Spool validates worker files",
                                     text="Validation is covered.")])
        self.assertEqual(own, [])

    def test_a_merge_commit_by_a_person_reads_pull_requests(self):
        merge = f"{20:040x}"
        records = (
            (merge, f"{19:040x} {18:040x}", "a", "Merge pull request", "",
             "2026-12-01T00:00:00+00:00"),
            (f"{18:040x}", f"{19:040x}", "Spool", "Repair the factory", "",
             "2026-12-01T00:00:00+00:00"),
        )
        fields = "\0".join("\0".join(row) for row in records) + "\0"
        pulls = [dict(mergeCommit=dict(oid=merge), title="Repair the factory",
                      body="The cause is gone.", isCrossRepository=False)]
        with patch.object(publish, "run", side_effect=[fields, json.dumps(pulls)]) as read:
            sent, own = publish.merged("v0.1.0")
        self.assertEqual(sent, [dict(commit=merge[:8], title="Repair the factory",
                                     text="The cause is gone.")])
        self.assertEqual([row["title"] for row in own], ["Repair the factory"])
        self.assertEqual(read.call_count, 2)
        self.assertEqual(read.call_args[0][0], "gh")

    def test_merged_reads_the_git_history_in_one_call(self):
        repo, pulls, git_calls = self.root / "repo", [], []
        repo.mkdir()
        git(repo, "init", "--quiet", "-b", "main")
        git(repo, "commit", "--quiet", "--allow-empty", "-m", "Before")
        git(repo, "tag", "v0.1.0")
        for i in range(18):
            git(repo, "commit", "--quiet", "--allow-empty", "-m", f"Change {i}")
        for title in ("First PR", "Second PR"):
            git(repo, "checkout", "--quiet", "-b", "branch")
            git(repo, "commit", "--quiet", "--allow-empty", "-m", f"WIP {title}")
            git(repo, "commit", "--quiet", "--allow-empty", "-m", f"Loop {title}", who="Spool")
            git(repo, "checkout", "--quiet", "main")
            git(repo, "merge", "--quiet", "--no-ff", "-m", f"Merge {title}", "branch")
            git(repo, "branch", "--quiet", "-D", "branch")
            sha = git(repo, "rev-parse", "HEAD").strip()
            pulls.append(dict(mergeCommit=dict(oid=sha), title=title, body=f"Body of {title}.", isCrossRepository=False))

        def run(*argv, **_):
            if argv[0] == "gh":
                return json.dumps(pulls)
            git_calls.append(argv)
            return git(repo, *argv[1:]).strip()

        with patch.object(publish, "run", run):
            sent, own = publish.merged("v0.1.0")
        self.assertEqual(len(git_calls), 1)
        self.assertEqual([c["title"] for c in sent], ["Second PR", "First PR", *(f"Change {i}" for i in range(17, -1, -1))])
        self.assertEqual([c["title"] for c in own], ["Loop Second PR", "Loop First PR"])

    def test_release_notes_do_not_read_the_whole_changelog(self):
        history = "# Changelog\n\n" + "".join(
            f"## v0.1.{number} (2026-01-01)\n\nEntry {number} {'x' * 90}.\n\n" for number in range(50, 0, -1))
        path = self.root / publish.CHANGELOG
        path.write_text(history, encoding="utf-8")
        consumed = 0
        real_open = Path.open

        def opening(target, *args, **kwargs):
            file = real_open(target, *args, **kwargs)
            if target != path:
                return file

            class Counted:
                def __enter__(self):
                    return self

                def __exit__(self, *args):
                    return file.__exit__(*args)

                def read(self, *args, **kwargs):
                    nonlocal consumed
                    text = file.read(*args, **kwargs)
                    consumed += len(text)
                    return text

                def readline(self, *args, **kwargs):
                    nonlocal consumed
                    text = file.readline(*args, **kwargs)
                    consumed += len(text)
                    return text

            return Counted()

        with patch.object(publish, "ROOT", self.root), patch.object(Path, "open", opening):
            page = publish.notes("v0.1.50", "v0.1.49", self.draft("v0.1.50"))
        self.assertIn("Entry 50", page)
        self.assertLess(consumed * 10, len(history))

    def test_a_missing_changelog_entry_does_not_read_the_whole_changelog(self):
        history = "# Changelog\n\n" + "".join(
            f"## v0.1.{number} (2026-01-01)\n\nEntry {number} {'x' * 90}.\n\n" for number in range(50, 0, -1))
        path = self.root / publish.CHANGELOG
        path.write_text(history, encoding="utf-8")
        consumed = 0
        real_open = Path.open

        def opening(target, *args, **kwargs):
            file = real_open(target, *args, **kwargs)
            if target != path:
                return file

            class Counted:
                def __enter__(self):
                    return self

                def __exit__(self, *args):
                    return file.__exit__(*args)

                def read(self, *args, **kwargs):
                    nonlocal consumed
                    text = file.read(*args, **kwargs)
                    consumed += len(text)
                    return text

                def readline(self, *args, **kwargs):
                    nonlocal consumed
                    text = file.readline(*args, **kwargs)
                    consumed += len(text)
                    return text

            return Counted()

        with patch.object(Path, "open", opening):
            self.assertIsNone(publish.entry_for(path, "v0.1.51"))
        self.assertLess(consumed * 10, len(history))
        self.assertEqual(publish.entry_for(path, "v0.1.49"), f"Entry 49 {'x' * 90}.")

    def test_publishing_promotes_headings_without_changing_inline_hashes(self):
        text = "A repair.\n\n### Repaired\n\n- Keep `### text` in a command."
        with patch.object(publish, "entry_for", return_value=text):
            page = publish.notes("v9.8.7", "v9.8.6", self.draft("v9.8.7"))
        self.assertIn("\n## Repaired\n", page)
        self.assertIn("- Keep `### text` in a command.", page)

    def test_a_first_release_without_an_entry_has_no_missing_comparison_base(self):
        with patch.object(publish, "ROOT", self.root):
            page = publish.notes("v9.8.7", None, self.draft("v9.8.7"))
        self.assertIn("into one team. The first release.", page)
        self.assertNotIn("/compare/None", page)

    def test_a_docs_title_stops_at_a_unicode_line_separator(self):
        path = self.root / "page.md"
        path.write_text("# Page\u2028Following text\n", encoding="utf-8")
        self.assertEqual(publish.heading(path), "Page")

    def test_a_docs_title_builds_only_two_line_fragments(self):
        fragments = []
        real = re.split

        class Text(str):
            def splitlines(self, *args, **kwargs):
                parts = super().splitlines(*args, **kwargs)
                fragments.append(len(parts))
                return parts

        def split(*args, **kwargs):
            parts = real(*args, **kwargs)
            fragments.append(len(parts))
            return parts

        with patch.object(Path, "open") as opened, patch.object(publish.re, "split", split):
            opened.return_value.__enter__.return_value.readline.return_value = Text(
                "# Page" + "\u2028Following paragraph" * 1000 + "\n")
            self.assertEqual(publish.heading(self.root / "page.md"), "Page")
        self.assertEqual(fragments, [2])

    def test_an_empty_docs_file_does_not_stop_the_release_notes(self):
        root = self.root / "empty-doc"
        (root / "docs").mkdir(parents=True)
        (root / publish.CHANGELOG).write_text("# Changelog\n\n## v0.1.0 (2026-01-01)\n\nOld.\n", encoding="utf-8")
        (root / "docs" / "empty.md").write_text("", encoding="utf-8")
        (root / "docs" / "page.md").write_text("# Page\n", encoding="utf-8")
        secret = self.root / "private.md"
        secret.write_text("# Private account key\n", encoding="utf-8")
        (root / "docs" / "outside.md").symlink_to(secret)
        private = root / "private.md"
        private.write_text("# Private account key\n", encoding="utf-8")
        (root / "docs" / "inside.md").symlink_to(private)
        captured = {}

        def run(*argv, **_):
            if argv[1] == "factories":
                return json.dumps({"factories": [dict(pool=str(root / "pool.json"), state="working")]})
            if "add" in argv:
                captured.update(json.loads((Path(argv[5]).parent / "pages.json").read_text(encoding="utf-8")))
            if "patch" in argv:
                return '{"edits": {"entry.md": "Better."}}'
            if "status" in argv:
                return json.dumps({"status": "verified"})
            return "{}"

        with patch.multiple(publish, ROOT=root, run=run), patch.object(publish.time, "sleep"):
            self.assertEqual(publish.written("v0.1.0", []), "Better.")
        self.assertEqual(captured, {"empty": "", "page": "Page"})

    def test_release_notes_resolve_the_root_once_across_all_docs(self):
        root = self.root / "many-docs"
        (root / "docs").mkdir(parents=True)
        (root / publish.CHANGELOG).write_text("# Changelog\n\n## v0.1.0 (2026-01-01)\n\nOld.\n", encoding="utf-8")
        for number in range(10):
            (root / "docs" / f"page{number}.md").write_text(f"# Page {number}\n", encoding="utf-8")
        resolves = 0
        real = Path.resolve

        def resolve(target, *args, **kwargs):
            nonlocal resolves
            if target == root:
                resolves += 1
            return real(target, *args, **kwargs)

        def run(*argv, **_):
            if argv[1] == "factories":
                return json.dumps({"factories": [dict(pool=str(root / "pool.json"), state="working")]})
            if "status" in argv:
                return '{"status": "verified"}'
            if "patch" in argv:
                return '{"edits": {"entry.md": "Better."}}'
            return "{}"

        with patch.multiple(publish, ROOT=root, run=run), \
                patch.object(Path, "resolve", resolve), patch.object(publish.time, "sleep"):
            self.assertEqual(publish.written("v0.1.0", []), "Better.")
        self.assertEqual(resolves, 1)


if __name__ == "__main__":
    unittest.main()
