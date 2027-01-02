"""A made-up Orca project in a temporary folder. No network and no real app."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

import orca_import as orca


ENGINE = os.environ.get("SPOOL_BIN")
SOUL = "# Who you are\n\nYou review changes. You say what is wrong first.\n"
MEMORY = "# Notes\n\nThe tests need Node 22.\n\nThe owner prefers small changes.\n"
KEY = "-----BEGIN PRIVATE KEY-----\nPRIVATE\n\nPRIVATE\n-----END PRIVATE KEY-----"


@unittest.skipUnless(shutil.which("git"), "needs git")
class Orca(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.repo, self.bot = self.root / "project", self.root / "bots" / "Code Reviewer"
        self.clean, self.busy = self.root / "trees" / "clean", self.root / "trees" / "busy"
        self.out = self.root / "notes.json"
        for folder in (self.repo, self.bot):
            folder.mkdir(parents=True)
        self.soul, self.memory = self.bot / "SOUL.md", self.bot / "MEMORY.md"
        self.soul.write_text(SOUL, encoding="utf-8")
        self.memory.write_text(MEMORY, encoding="utf-8")
        # Beside them, and never named. Each would show in the output if it were read.
        (self.bot / "keys.json").write_text('{"token": "PRIVATE"}', encoding="utf-8")
        (self.repo / "MEMORY.md").write_text("PRIVATE\n", encoding="utf-8")
        ran = self.root / "ran"
        (self.repo / "orca.yaml").write_text(f"setup: touch {ran.as_posix()}\n", encoding="utf-8")
        self.git(self.repo, "init", "-q", "-b", "main")
        self.git(self.repo, "add", ".")
        self.git(self.repo, "commit", "-q", "-m", "first")
        self.git(self.repo, "worktree", "add", "-q", "-b", "orca/clean", str(self.clean))
        self.git(self.repo, "worktree", "add", "-q", "-b", "orca/busy", str(self.busy))
        (self.busy / "new.txt").write_text("PRIVATE\n", encoding="utf-8")
        self.commit = self.git(self.repo, "rev-parse", "HEAD").strip()

    @staticmethod
    def git(folder, *words):
        argv = ["git", "-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false",
                "-C", str(folder), *words]
        return subprocess.run(argv, check=True, stdin=subprocess.DEVNULL, capture_output=True, encoding="utf-8").stdout

    def run_adapter(self, *extra, notes=None, repository=None, code=0):
        argv = ["orca_import.py", "--repository", str(repository or self.repo)]
        for note in (self.soul, self.memory) if notes is None else notes:
            argv += ["--note", str(note)]
        out = io.StringIO()
        with mock.patch.object(sys, "argv", [*argv, *map(str, extra)]), contextlib.redirect_stdout(out):
            self.assertEqual(orca.main(), code, out.getvalue())
        self.assertNotIn("PRIVATE", out.getvalue())
        return json.loads(out.getvalue())

    def refused(self, reason, *extra, **more):
        self.assertEqual(self.run_adapter(*extra, code=2, **more), dict(version=1, status="error", reason=reason))
        self.assertFalse(self.out.exists())

    def state(self):
        """Every file there is, with its bytes and its times."""
        rows = {}
        for path in sorted(self.root.rglob("*")):
            if path.is_file() and path != self.out:
                rows[path] = (path.stat().st_mtime_ns, hashlib.sha256(path.read_bytes()).hexdigest())
        return rows

    def test_a_preview_shows_worktrees_and_notes_and_then_the_file_is_written(self):
        before = self.state()
        told = self.run_adapter()
        self.assertEqual(told["status"], "preview")
        self.assertEqual(
            [(Path(row["path"]), row["branch"], row["commit"], row["uncommitted"]) for row in told["worktrees"]],
            [(self.repo, "main", self.commit, False), (self.busy, "orca/busy", self.commit, True),
             (self.clean, "orca/clean", self.commit, False)])
        ids = ["orca-code-reviewer-soul-01", "orca-code-reviewer-memory-01"]
        self.assertEqual([(row["id"], row["file"]) for row in told["notes"]],
                         [(ids[0], str(self.soul)), (ids[1], str(self.memory))])
        self.assertEqual(told["left_out"], [])
        self.assertIn("keys and sign-ins", told["stays"])
        self.assertFalse(self.out.exists())
        # Agents go on working there, and that changes nothing about the notes.
        (self.clean / "more.txt").write_text("PRIVATE\n", encoding="utf-8")
        before[self.clean / "more.txt"] = self.state()[self.clean / "more.txt"]
        written = self.run_adapter("--expect", told["preview_sha256"], "--out", self.out)
        self.assertEqual(written["status"], "written")
        self.assertEqual(json.loads(self.out.read_text(encoding="utf-8")), {
            "version": 1, "agents": [], "memories": [
                {"id": ids[0], "author": "operator", "source": "orca-soul", "text": SOUL.strip()},
                {"id": ids[1], "author": "operator", "source": "orca-memory", "text": MEMORY.strip()}]})
        if os.name != "nt":
            self.assertEqual(self.out.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.state(), before)
        self.assertFalse((self.root / "ran").exists())

    @unittest.skipIf(os.name == "nt", "the stand-ins are shell scripts")
    def test_a_look_starts_no_program_that_the_project_names(self):
        def program(name):
            path = self.root / name
            path.write_text(f'#!/bin/sh\necho {name} >> "{self.root}/ran"\ncat\n', encoding="utf-8")
            path.chmod(0o755)
            return str(path)

        def busy():
            return next(row for row in self.run_adapter()["worktrees"] if row["path"] == str(self.repo))["uncommitted"]

        inner = self.repo / "inner"
        self.git(self.root, "init", "-q", "-b", "main", str(inner))
        for folder, name in ((inner, "y"), (self.repo, "x")):
            (folder / ".gitattributes").write_text(f"* filter={name}\n", encoding="utf-8")
            (folder / "file").write_text("1\n" * 99, encoding="utf-8")
            self.git(folder, "add", ".")
            self.git(folder, "commit", "-q", "-m", "filtered")
            # As old as this, each file has to be read again.
            os.utime(folder / "file", (1, 1))
            self.git(folder, "config", f"filter.{name}.clean", program("clean"))
        self.git(self.repo, "config", "core.fsmonitor", program("monitor"))
        self.assertIs(busy(), False)
        (self.repo / "file").write_text("2\n", encoding="utf-8")
        self.assertIs(busy(), True)
        self.assertFalse((self.root / "ran").exists())

        # A file that looks moved, and its first place is not here.
        blob = self.git(self.repo, "rev-parse", "HEAD:file").strip()
        (self.repo / "moved").write_text("1\n" * 98, encoding="utf-8")
        self.git(self.repo, "add", "moved")
        self.git(self.repo, "rm", "-q", "-f", "--cached", "file")
        for name, value in (("core.repositoryFormatVersion", "1"), ("extensions.partialClone", "origin"),
                            ("remote.origin.promisor", "true"), ("remote.origin.url", str(self.root)),
                            ("remote.origin.uploadpack", program("fetch")), ("protocol.file.allow", "always")):
            self.git(self.repo, "config", name, value)
        (self.repo / ".git" / "objects" / blob[:2] / blob[2:]).unlink()
        (self.root / "ran").unlink(missing_ok=True)
        self.assertIsNone(busy())
        self.assertFalse((self.root / "ran").exists())

        # Nothing takes this name away.
        (self.repo / ".gitattributes").write_text("* filter=x=y\n", encoding="utf-8")
        self.git(self.repo, "config", "filter.x=y.clean", program("clean"))
        self.assertIsNone(busy())
        self.assertFalse((self.root / "ran").exists())

    def test_a_name_from_the_folder_it_is_typed_in_gives_the_same(self):
        whole = self.run_adapter()
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.root / "trees")
        near = [Path("..", file.relative_to(self.root)) for file in (self.soul, self.memory)]
        told = self.run_adapter(notes=near, repository=Path("../project"))
        self.assertEqual(told, whole)
        self.run_adapter("--expect", told["preview_sha256"], "--out", "../notes.json", notes=near,
                         repository=Path("../project"))
        self.assertEqual(len(json.loads(self.out.read_text(encoding="utf-8"))["memories"]), 2)

    def test_a_change_after_the_preview_and_a_file_that_is_there_are_refused(self):
        sha = self.run_adapter()["preview_sha256"]
        self.memory.write_text(MEMORY + "\nOne more.\n", encoding="utf-8")
        self.refused("changed_since_preview_review_again", "--expect", sha, "--out", self.out)
        # A change that takes nothing over is still another file than the one that was read.
        again = self.run_adapter()["preview_sha256"]
        with self.memory.open("a", encoding="utf-8") as file:
            file.write("\n\n")
        self.refused("changed_since_preview_review_again", "--expect", again, "--out", self.out)
        self.refused("use_expect_and_out_together", "--out", self.out)
        self.refused("use_expect_and_out_together", "--expect", again)
        sha = self.run_adapter()["preview_sha256"]
        self.out.write_text("mine", encoding="utf-8")
        told = self.run_adapter("--expect", sha, "--out", self.out, code=2)
        self.assertEqual(told["reason"], "output_exists_choose_new_path")
        self.assertEqual(self.out.read_text(encoding="utf-8"), "mine")

    def test_only_a_named_soul_or_memory_file_is_read_and_no_link(self):
        self.refused("name_a_soul_or_memory_file", notes=[self.bot / "keys.json"])
        self.refused("source_path", notes=[self.bot / "gone" / "MEMORY.md"])
        self.refused("source_path", notes=[self.bot / ".." / self.bot.name / "MEMORY.md"])
        away, inside = self.root / "away", self.bot / "inside"
        away.mkdir()
        (away / "MEMORY.md").write_text("PRIVATE\n", encoding="utf-8")
        try:
            inside.symlink_to(away, target_is_directory=True)
            (self.root / "linked").mkdir()
            (self.root / "linked" / "MEMORY.md").symlink_to(self.bot / "keys.json")
            (self.root / "repo").symlink_to(self.repo, target_is_directory=True)
        except OSError:
            self.skipTest("links need a right that is missing here")
        self.refused("source_path", notes=[inside / "MEMORY.md"])
        self.refused("source_path", notes=[self.root / "linked" / "MEMORY.md"])
        self.refused("repository_path", repository=self.root / "repo")

    def test_only_the_top_of_a_project_names_it(self):
        inner = self.repo / "inner"
        inner.mkdir()
        self.refused("name_the_top_of_a_worktree", repository=inner)
        self.refused("not_a_git_repository", repository=self.bot)
        # Any of its worktrees names the same project.
        trees = self.run_adapter(notes=[])["worktrees"]
        self.assertEqual(self.run_adapter(notes=[], repository=self.clean)["worktrees"], trees)
        # A folder that is gone says that nobody knows, and not that all is committed.
        shutil.rmtree(self.busy)
        self.git(self.clean, "switch", "-q", "--detach")
        rows = {Path(row["path"]).name: row for row in self.run_adapter(notes=[])["worktrees"]}
        self.assertIsNone(rows["busy"]["uncommitted"])
        self.assertEqual((rows["clean"]["branch"], rows["clean"]["commit"]), (None, self.commit))

    def test_what_looks_like_a_key_stays_behind_and_the_rest_comes_over(self):
        self.memory.write_text(
            f"First.\n\n{KEY}\n\nSecond.\npassword:\nPRIVATE\n\nThird.\n\nUse PRIVATE_ghp_{'a1b2c3d4e5' * 4}\n",
            encoding="utf-8")
        told = self.run_adapter(notes=[self.memory])
        self.assertEqual([row["line"] for row in told["left_out"]], [3, 9, 15])
        self.run_adapter("--expect", told["preview_sha256"], "--out", self.out, notes=[self.memory])
        [note] = json.loads(self.out.read_text(encoding="utf-8"))["memories"]
        self.assertEqual(note["text"], "First.\n\nThird.")
        self.out.unlink()
        # The end of a key can be missing. Then nothing after its start comes over.
        self.memory.write_text(f"First.\n\n{KEY.rpartition('-----END')[0]}\n\nPRIVATE\n", encoding="utf-8")
        told = self.run_adapter(notes=[self.memory])
        self.assertEqual([row["bytes"] for row in told["notes"]], [len("First.")])
        self.memory.write_text(KEY, encoding="utf-8")
        told = self.run_adapter(notes=[self.memory])
        self.assertEqual(told["notes"], [])
        self.refused("no_notes", "--expect", told["preview_sha256"], "--out", self.out, notes=[self.memory])

    def test_a_long_file_becomes_notes_of_at_most_4_kb_with_nothing_lost(self):
        texts = (" ".join(f"word{n}" for n in range(3000)), "ä€😀" * 2000,
                 "\n".join(f"- Line {n} says ä." for n in range(900)))
        for text in texts:
            self.memory.write_text(text, encoding="utf-8")
            told = self.run_adapter(notes=[self.memory])
            self.assertGreater(len(told["notes"]), 1)
            self.assertTrue(all(0 < row["bytes"] <= 4096 for row in told["notes"]))
            self.run_adapter("--expect", told["preview_sha256"], "--out", self.out, notes=[self.memory])
            notes = json.loads(self.out.read_text(encoding="utf-8"))["memories"]
            self.assertEqual("".join("".join(row["text"].split()) for row in notes), "".join(text.split()))
            # A word or a line is cut only where there is no gap to cut at.
            if " " in text:
                self.assertTrue(all(row["text"].split()[0] in text.split() for row in notes))
            self.out.unlink()
        for raw, reason in ((b"\xff\xfe", "not_utf8"), (b"a\x1b[2Jb", "control_characters"),
                            (b"a" * (orca.FILE + 1), "source_size")):
            self.memory.write_bytes(raw)
            self.refused(reason, notes=[self.memory])

    def test_two_files_that_would_share_a_name_are_refused(self):
        other = self.root / "more" / "code-reviewer"
        other.mkdir(parents=True)
        shutil.copy(self.memory, other / "MEMORY.md")
        self.refused("two_notes_have_one_name", notes=[self.memory, other / "MEMORY.md"])
        self.refused("two_notes_have_one_name", notes=[self.memory, self.memory])

    def test_it_runs_alone(self):
        env = {key: os.environ[key] for key in ("PATH", "SYSTEMROOT") if key in os.environ}
        done = subprocess.run([sys.executable, "-I", "-S", "-B", str(Path(orca.__file__).resolve()),
                               "--repository", str(self.repo), "--note", str(self.memory)],
                              env=env, cwd=self.root, capture_output=True, timeout=30)
        self.assertEqual((done.returncode, done.stderr), (0, b""))
        self.assertEqual(json.loads(done.stdout)["preview_sha256"],
                         self.run_adapter(notes=[self.memory])["preview_sha256"])

    @unittest.skipUnless(ENGINE, "set SPOOL_BIN to import the file into a real team")
    def test_spool_team_takes_the_file(self):
        self.memory.write_text("\n".join(f"- Line {n}." for n in range(900)), encoding="utf-8")
        sha = self.run_adapter()["preview_sha256"]
        ids = [row["id"] for row in self.run_adapter("--expect", sha, "--out", self.out)["notes"]]
        pool = self.root / "pool.json"
        pool.write_text(json.dumps({
            "version": 1, "default": "solo", "groups": {"offline": {"billing": "local", "slots": 1, "limit": 1}},
            "resources": {"worker": {"group": "offline", "command": ["never-run"], "units": 1, "context_bytes": 8192}},
            "actions": {"solo": {"writer": "worker"}}}), encoding="utf-8")

        def team(*words):
            done = subprocess.run([str(Path(ENGINE).resolve(strict=True)), "--pool", str(pool), "team", *words],
                                  cwd=self.root, env=dict(os.environ, HOME=str(self.root)), capture_output=True, timeout=30)
            self.assertEqual(done.returncode, 0, done.stderr)
            return json.loads(done.stdout)
        team("init")
        seen = team("import", str(self.out))
        self.assertEqual(sorted(row["id"] for row in seen["memories"]), sorted(ids))
        team("import", str(self.out), "--expect", seen["preview_sha256"])
        self.assertEqual(team("read", "--kind", "memory", "--id", ids[0])["text"], SOUL.strip())


if __name__ == "__main__":
    unittest.main()
