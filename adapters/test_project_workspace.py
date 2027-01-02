"""The working copy a project describes: one worktree of a temporary
repository, its ignored files copied, its setup run without a shell.
No network, no account, nothing outside a temporary folder."""

import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import project_workspace

FLAGS = "-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false"


def git(cwd, *args):
    done = subprocess.run(["git", *FLAGS, *args], cwd=cwd, check=True, capture_output=True)
    return done.stdout.decode().strip()


class Workspace(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.room = Path(temporary.name).resolve()
        self.repo = self.room / "repo"
        self.repo.mkdir()
        git(self.repo, "init", "-q")
        self.configure(dict(setup=[sys.executable, "-c",
                                   "from pathlib import Path; Path('setup.done').write_text('ok')"],
                            copy=["fixtures"]))
        (self.repo / ".gitignore").write_text("fixtures/\nignored.txt\nlink-out\nbig.bin\n")
        (self.repo / "sum.py").write_text("a + b\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-qm", "First")
        (self.repo / "fixtures").mkdir()
        (self.repo / "fixtures/seed.json").write_text('{"made": true}\n')
        (self.repo / "ignored.txt").write_text("not tracked\n")
        self.head = git(self.repo, "rev-parse", "HEAD")
        self.dir = self.room / "work"

    def configure(self, config):
        (self.repo / project_workspace.CONFIG).write_text(json.dumps(config))

    def recommit(self, config):
        """The same repository, its configuration at its newest commit."""
        self.configure(config)
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-qm", "Config")
        return git(self.repo, "rev-parse", "HEAD")

    def argv(self, *extra, name="one", head=None, dir=None):
        return [str(self.repo), head or self.head, "--name", name, "--dir", str(dir or self.dir), *extra]

    def worktrees(self):
        return git(self.repo, "worktree", "list", "--porcelain").count("worktree ")

    def test_a_preview_prints_the_setup_and_the_copies_and_creates_nothing(self):
        said = project_workspace.run(self.argv())
        self.assertEqual(said["status"], "preview")
        self.assertEqual((said["commit"], said["branch"], said["dir"]),
                         (self.head, "spool/one", str(self.dir)))
        self.assertEqual(said["setup"][0], sys.executable)
        self.assertEqual(said["copies"], [{"path": "fixtures", "bytes": len('{"made": true}\n')}])
        self.assertRegex(said["preview_sha256"], r"\A[a-f0-9]{64}\Z")
        self.assertFalse(os.path.lexists(self.dir))
        self.assertEqual(git(self.repo, "branch", "--list", "spool/*"), "")
        self.assertEqual(self.worktrees(), 1)
        self.assertEqual(git(self.repo, "status", "--porcelain"), "")

    def test_submit_makes_one_worktree_with_the_copy_and_a_successful_setup(self):
        seen = project_workspace.run(self.argv())
        said = project_workspace.run(self.argv("--submit", "--expect", seen["preview_sha256"]))
        self.assertEqual(said["status"], "ready")
        self.assertEqual(said["setup_code"], 0)
        self.assertEqual(git(self.dir, "rev-parse", "--abbrev-ref", "HEAD"), "spool/one")
        self.assertEqual(git(self.dir, "rev-parse", "HEAD"), self.head)
        self.assertEqual((self.dir / "fixtures/seed.json").read_text(), '{"made": true}\n')
        self.assertEqual((self.dir / "setup.done").read_text(), "ok")
        self.assertEqual((self.dir / "sum.py").read_text(), "a + b\n")
        # The original checkout is untouched, and there is exactly one more worktree.
        self.assertEqual(git(self.repo, "rev-parse", "HEAD"), self.head)
        self.assertEqual(git(self.repo, "status", "--porcelain"), "")
        self.assertEqual(self.worktrees(), 2)

    def test_a_wrong_hash_is_refused_and_creates_nothing(self):
        project_workspace.run(self.argv())
        with self.assertRaisesRegex(project_workspace.Refused, "changed_since_preview"):
            project_workspace.run(self.argv("--submit", "--expect", "0" * 64))
        self.assertFalse(os.path.lexists(self.dir))
        self.assertEqual(self.worktrees(), 1)

    def test_submit_and_expect_only_go_together(self):
        for extra in (["--submit"], ["--expect", "0" * 64]):
            with self.subTest(extra), self.assertRaisesRegex(project_workspace.Refused, "together"):
                project_workspace.run(self.argv(*extra))
        self.assertEqual(self.worktrees(), 1)

    def test_an_existing_branch_is_refused(self):
        git(self.repo, "branch", "spool/taken")
        for extra in ([], ["--submit", "--expect", "0" * 64]):
            with self.subTest(extra), self.assertRaisesRegex(project_workspace.Refused, "branch_exists"):
                project_workspace.run(self.argv(*extra, name="taken"))
        self.assertFalse(os.path.lexists(self.dir))

    def test_an_existing_folder_is_refused_and_stays(self):
        self.dir.mkdir()
        (self.dir / "theirs").write_text("not ours\n")
        with self.assertRaisesRegex(project_workspace.Refused, "folder_exists"):
            project_workspace.run(self.argv())
        self.assertEqual((self.dir / "theirs").read_text(), "not ours\n")
        self.assertEqual(git(self.repo, "branch", "--list", "spool/*"), "")

    def test_a_folder_inside_the_checkout_is_refused(self):
        inside = self.repo / "worktrees/one"
        with self.assertRaisesRegex(project_workspace.Refused, "folder_inside_checkout"):
            project_workspace.run(self.argv(name="two", dir=inside))
        self.assertFalse(inside.exists())

    def test_a_tracked_file_in_the_copy_list_is_refused(self):
        head = self.recommit(dict(setup=[sys.executable, "-c", "pass"], copy=["sum.py"]))
        with self.assertRaisesRegex(project_workspace.Refused, "copy_is_tracked"):
            project_workspace.run(self.argv(head=head))
        head = self.recommit(dict(setup=[sys.executable, "-c", "pass"], copy=["ignored.txt", "nope"]))
        with self.assertRaisesRegex(project_workspace.Refused, "copy_is_missing"):
            project_workspace.run(self.argv(head=head))
        head = self.recommit(dict(setup=[sys.executable, "-c", "pass"], copy=["sum.py", "nope"]))
        with self.assertRaisesRegex(project_workspace.Refused, "copy_is_tracked"):
            project_workspace.run(self.argv(head=head))

    def test_a_file_that_is_not_ignored_is_refused(self):
        head = self.recommit(dict(setup=[sys.executable, "-c", "pass"], copy=["plain.txt"]))
        (self.repo / "plain.txt").write_text("untracked but not ignored\n")
        with self.assertRaisesRegex(project_workspace.Refused, "copy_not_ignored"):
            project_workspace.run(self.argv(head=head))

    def test_a_link_leaving_the_repository_is_refused(self):
        outside = self.room / "outside.txt"
        outside.write_text("secret\n")
        (self.repo / "link-out").symlink_to(outside)
        head = self.recommit(dict(setup=[sys.executable, "-c", "pass"], copy=["link-out"]))
        with self.assertRaisesRegex(project_workspace.Refused, "link_leaves_repository"):
            project_workspace.run(self.argv(head=head))
        self.assertFalse(os.path.lexists(self.dir))

    def test_an_absolute_path_and_dot_dot_are_refused(self):
        for path in ("/tmp/x", "../x", "a/../../x", "."):
            head = self.recommit(dict(setup=[sys.executable, "-c", "pass"], copy=[path]))
            with self.subTest(path), self.assertRaisesRegex(project_workspace.Refused, "copy"):
                project_workspace.run(self.argv(head=head))

    def test_too_many_bytes_are_refused(self):
        with open(self.repo / "big.bin", "wb") as made:
            made.truncate(project_workspace.COPY_LIMIT + 1)
        head = self.recommit(dict(setup=[sys.executable, "-c", "pass"], copy=["big.bin"]))
        with self.assertRaisesRegex(project_workspace.Refused, "too_many_bytes"):
            project_workspace.run(self.argv(head=head))
        self.assertFalse(os.path.lexists(self.dir))

    def test_the_configuration_comes_from_the_named_commit(self):
        # What a worker changed but never committed does not reach the plan.
        self.configure(dict(setup=["nope"], copy=["sum.py"]))
        said = project_workspace.run(self.argv())
        self.assertEqual(said["setup"][0], sys.executable)
        self.assertEqual(said["copies"], [{"path": "fixtures", "bytes": len('{"made": true}\n')}])
        # And a different commit carries a different configuration.
        other = self.recommit(dict(setup=[sys.executable, "-c", "pass"], copy=["ignored.txt"]))
        said = project_workspace.run(self.argv(head=other, name="two"))
        self.assertEqual(said["copies"], [{"path": "ignored.txt", "bytes": len("not tracked\n")}])
        said = project_workspace.run(self.argv(head=self.head, name="three"))
        self.assertEqual(said["copies"], [{"path": "fixtures", "bytes": len('{"made": true}\n')}])

    def test_a_failed_setup_is_reported_and_the_worktree_is_kept(self):
        head = self.recommit(dict(setup=[sys.executable, "-c", "import sys; sys.exit(3)"],
                                  copy=["fixtures"]))
        argv = self.argv(head=head, name="two")
        seen = project_workspace.run(argv)
        said = project_workspace.run([*argv, "--submit", "--expect", seen["preview_sha256"]])
        self.assertEqual((said["status"], said["reason"], said["setup_code"]),
                         ("failed", "setup_failed", 3))
        self.assertTrue((self.dir / "fixtures/seed.json").exists())
        self.assertFalse((self.dir / "setup.done").exists())
        self.assertIn(str(self.dir), git(self.repo, "worktree", "list", "--porcelain"))

    def submitted(self, argv):
        seen = project_workspace.run(argv)
        return project_workspace.run([*argv, "--submit", "--expect", seen["preview_sha256"]])

    def test_a_hook_that_fails_is_reported_and_the_worktree_is_kept(self):
        # Git LFS leaves such a hook, and an app that starts Spool often has a shorter PATH.
        hook = self.repo / ".git/hooks/post-checkout"
        hook.parent.mkdir(exist_ok=True)
        for script, says in (("echo first >&2\necho no such program >&2\nexit 2\n", "first\nno such program"),
                             ("exit 3\n", "Git ended with 3")):
            hook.write_text("#!/bin/sh\n" + script)
            hook.chmod(0o755)
            name = f"n{len(script)}"
            with self.subTest(says):
                said = self.submitted(self.argv(name=name, dir=self.room / name))
                self.assertEqual((said["status"], said["reason"], said["output"].strip()),
                                 ("failed", "worktree_failed", says))
                self.assertEqual((said["branch"], said["dir"]), ("spool/" + name, str(self.room / name)))
                self.assertIn(said["dir"], git(self.repo, "worktree", "list", "--porcelain"))

    def test_a_branch_that_git_left_behind_is_reported(self):
        # Git makes the branch first, and takes only the worktree away when a file cannot be written.
        (self.repo / ".gitattributes").write_text("sum.py filter=big\n")
        head = self.recommit(dict(copy=[]))
        git(self.repo, "config", "filter.big.smudge", "no-such-program-here")
        git(self.repo, "config", "filter.big.required", "true")
        said = self.submitted(self.argv(head=head))
        self.assertEqual((said["status"], said["reason"]), ("failed", "worktree_failed"))
        self.assertIn("no-such-program-here", said["output"])
        self.assertFalse(os.path.lexists(self.dir))
        self.assertEqual(git(self.repo, "branch", "--list", "spool/*"), "spool/one")

    def test_a_worktree_that_leaves_nothing_is_refused(self):
        # With this one there, Git cannot make the branch.
        git(self.repo, "branch", "spool/one/more")
        with self.assertRaisesRegex(project_workspace.Refused, "worktree_refused"):
            self.submitted(self.argv())
        self.assertFalse(os.path.lexists(self.dir))

    @unittest.skipUnless(hasattr(os, "mkfifo"), "needs a pipe with a name")
    def test_a_copy_that_fails_is_reported_and_the_worktree_is_kept(self):
        # A server that runs in the folder leaves such a thing there, or a socket.
        os.mkfifo(self.repo / "fixtures/pipe")
        said = self.submitted(self.argv())
        self.assertEqual((said["status"], said["reason"]), ("failed", "copy_failed"))
        self.assertRegex(said["output"], r"\A`.*fixtures/pipe` is a named pipe\Z")
        self.assertNotIn("setup_code", said)
        self.assertTrue((self.dir / "fixtures/seed.json").exists())
        # So does what a hook put there first.
        hook = self.repo / ".git/hooks/post-checkout"
        hook.parent.mkdir(exist_ok=True)
        hook.write_text("#!/bin/sh\necho theirs > ignored.txt\n")
        hook.chmod(0o755)
        head = self.recommit(dict(copy=["ignored.txt"]))
        said = self.submitted(self.argv(head=head, name="two", dir=self.room / "two"))
        self.assertEqual((said["status"], said["output"]), ("failed", "ignored.txt is there already"))
        self.assertEqual((self.room / "two/ignored.txt").read_text(), "theirs\n")

    def test_copies_inside_one_another_are_refused_in_the_preview(self):
        (self.repo / "fixtures/deep").mkdir()
        (self.repo / "fixtures/deep/more.json").write_text("{}\n")
        for copies in (["fixtures", "fixtures/deep"], ["fixtures/deep/more.json", "ignored.txt", "fixtures/"],
                       ["fixtures", "./fixtures"]):
            head = self.recommit(dict(copy=copies))
            with self.subTest(copies), self.assertRaisesRegex(project_workspace.Refused, "copies_overlap"):
                project_workspace.run(self.argv(head=head))
        # A name that only begins the same is another one.
        (self.repo / "fixtures/deep.json").write_text("{}\n")
        head = self.recommit(dict(copy=["fixtures/deep", "fixtures/deep.json"]))
        self.assertEqual(self.submitted(self.argv(head=head))["status"], "ready")

    def test_a_setup_may_leave_a_server_running(self):
        serve = ("import pathlib, subprocess, sys; print('x' * 9000); print('served', flush=True); "
                 "s = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']); "
                 "pathlib.Path('server').write_text(str(s.pid))")
        head = self.recommit(dict(setup=[sys.executable, "-c", serve], copy=[]))
        argv = self.argv(head=head, name="two")
        seen = project_workspace.run(argv)
        with patch.object(project_workspace, "SETUP_TIMEOUT", 20):
            said = project_workspace.run([*argv, "--submit", "--expect", seen["preview_sha256"]])
        os.kill(int((self.dir / "server").read_text()), signal.SIGTERM)
        self.assertEqual((said["status"], said["setup_code"]), ("ready", 0))
        # Only the end of what it said, as before.
        self.assertEqual(len(said["setup_output"]), project_workspace.OUTPUT_TAIL)
        self.assertEqual(said["setup_output"].split()[-1], "served")

    def test_a_setup_that_ends_without_a_code_still_says_why(self):
        wait = "import time; print('waits for a lock', flush=True); time.sleep(60)"
        for name, setup, says in (("two", [sys.executable, "-c", wait], "waits for a lock"),
                                  ("three", ["no-such-program"], "No such file or directory: 'no-such-program'")):
            argv = self.argv(head=self.recommit(dict(setup=setup)), name=name, dir=f"{self.dir}-{name}")
            with patch.object(project_workspace, "SETUP_TIMEOUT", 3):
                said = self.submitted(argv)
            self.assertEqual((said["reason"], said["setup_code"]), ("setup_failed", None))
            self.assertEqual(said["setup_output"].strip(), says)

    def test_setup_is_never_run_through_a_shell(self):
        head = self.recommit(dict(setup=["echo", "hi", ";", "touch", "shell-ran"], copy=[]))
        argv = self.argv(head=head, name="two")
        seen = project_workspace.run(argv)
        said = project_workspace.run([*argv, "--submit", "--expect", seen["preview_sha256"]])
        self.assertEqual((said["status"], said["setup_code"]), ("ready", 0))
        self.assertFalse((self.dir / "shell-ran").exists())

    def test_a_commit_without_the_configuration_is_refused(self):
        git(self.repo, "rm", "-q", project_workspace.CONFIG)
        git(self.repo, "commit", "-qm", "No config")
        head = git(self.repo, "rev-parse", "HEAD")
        with self.assertRaisesRegex(project_workspace.Refused, "no_workspace_configuration"):
            project_workspace.run(self.argv(head=head))
        with self.assertRaisesRegex(project_workspace.Refused, "unknown_commit"):
            project_workspace.run(self.argv(head="does-not-exist"))

    def test_a_repository_with_long_names_of_commits_gets_one_too(self):
        self.repo = self.room / "long"
        self.repo.mkdir()
        git(self.repo, "init", "-q", "--object-format=sha256")
        head = self.recommit(dict(setup=[], copy=[]))
        self.assertEqual(len(head), 64)
        self.assertEqual(project_workspace.run(self.argv(head=head))["commit"], head)


if __name__ == "__main__":
    unittest.main()
