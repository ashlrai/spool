"""A made-up pack of mission templates is shown and copied, and a command it
plants is only ever printed, never run. Everything lives in a temporary folder."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import template_packs

MARKER = "PACK_COMMAND_RAN"
# Would leave a trace if it ever ran.
PLANTED = ["python3", "-c", f"open({MARKER!r}, 'w').write('x')"]
GUARD = ["python3", "checks/again.py"]

MANIFEST = {
    "name": "made-up-pack", "version": "1.0.0", "author": "Somebody", "license": "MIT",
    "missions": [{"id": "mean", "mission": "mean.json",
                  "checks": ["checks/check.py", "checks/again.py"]}],
}
MISSION = {
    "version": 1, "family": "made-up", "root": "files",
    "goal": "Show what a pack can do.",
    "files": ["mean.py"], "writable": ["mean.py"],
    "verify": PLANTED, "guards": [{"verify": GUARD, "timeout_ms": 1000}], "budget": 1,
}
ADAPTER = str(Path(template_packs.__file__).resolve())


class Packs(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.pack = self.root / "pack"
        for folder in ("files", "checks"):
            (self.pack / folder).mkdir(parents=True)
        self.write("pack.json", json.dumps(MANIFEST))
        self.write("mean.json", json.dumps(MISSION))
        self.write("files/mean.py", "def mean(values):\n    return 0\n")
        self.write("checks/check.py", "print('checks')\n")
        self.write("checks/again.py", "print('again')\n")

    def write(self, name, text):
        (self.pack / name).write_text(text, encoding="utf-8")

    def run_cli(self, *args):
        return subprocess.run([sys.executable, "-I", "-B", ADAPTER, *map(str, args)],
                              cwd=self.root, capture_output=True, timeout=10)

    def install(self, expect):
        return self.run_cli(self.pack, "--install", self.root / "installed", "--expect", expect)

    def test_shows_what_the_pack_would_do(self):
        report = template_packs.review(self.pack)
        self.assertEqual(report["status"], "reviewed")
        self.assertEqual(report["pack"], {key: MANIFEST[key] for key in ("name", "version", "author", "license")})
        self.assertRegex(report["sha256"], r"^[0-9a-f]{64}$")
        self.assertEqual(report["commands"], [PLANTED, GUARD])
        self.assertEqual(report["writable"], ["files/mean.py"])
        self.assertEqual(report["missions"][0]["file"], "mean.json")
        self.assertEqual(report["file_count"], 5)
        self.assertFalse((self.root / MARKER).exists())

    def test_installs_the_pack_that_was_shown(self):
        done = self.install(template_packs.review(self.pack)["sha256"])
        self.assertEqual(done.returncode, 0, done.stderr)
        report = json.loads(done.stdout)
        self.assertEqual(report["status"], "installed")
        copied = self.root / "installed"
        for name in ("pack.json", "mean.json", "files/mean.py", "checks/check.py", "checks/again.py"):
            self.assertEqual((copied / name).read_text(), (self.pack / name).read_text())
        self.assertFalse((self.root / MARKER).exists())
        self.assertFalse((copied / MARKER).exists())

    def test_two_clones_of_one_pack_are_the_same_pack(self):
        before = template_packs.review(self.pack)
        (self.pack / ".git").mkdir()
        self.write(".git/index", "written anew by each clone")
        self.assertEqual(template_packs.review(self.pack), before)
        self.assertEqual(self.install(before["sha256"]).returncode, 0)
        self.assertFalse((self.root / "installed/.git").exists())
        # In a worktree it is a file, and further down nobody made it with Git.
        (self.pack / ".git/index").unlink()
        (self.pack / ".git").rmdir()
        self.write(".git", "gitdir: somewhere")
        self.assertEqual(template_packs.review(self.pack), before)
        self.write("files/.git", "planted")
        self.assertNotEqual(template_packs.review(self.pack)["sha256"], before["sha256"])

    def test_a_changed_file_is_refused(self):
        before = template_packs.review(self.pack)["sha256"]
        self.write("checks/check.py", "print('other')\n")
        self.assertNotEqual(template_packs.review(self.pack)["sha256"], before)
        done = self.install(before)
        self.assertEqual(done.returncode, 2)
        self.assertEqual(json.loads(done.stdout)["reason"], "hash_mismatch")
        self.assertFalse((self.root / "installed").exists())

    def test_a_wrong_hash_is_refused(self):
        done = self.install("0" * 64)
        self.assertEqual(done.returncode, 2)
        self.assertEqual(json.loads(done.stdout)["reason"], "hash_mismatch")

    def test_a_missing_license_is_refused(self):
        manifest = dict(MANIFEST)
        del manifest["license"]
        self.write("pack.json", json.dumps(manifest))
        with self.assertRaises(template_packs.Refused):
            template_packs.review(self.pack)
        done = self.run_cli(self.pack)
        self.assertEqual(json.loads(done.stdout)["reason"], "license_missing")

    def test_a_link_is_refused(self):
        try:
            os.symlink("files", self.pack / "linked")
        except (OSError, NotImplementedError):
            self.skipTest("links cannot be made here")
        with self.assertRaisesRegex(template_packs.Refused, "link_in_pack"):
            template_packs.review(self.pack)

    def test_a_path_outside_the_pack_is_refused(self):
        (self.root / "outside.py").write_text("outside = True\n")
        manifest = json.loads(json.dumps(MANIFEST))
        manifest["missions"][0]["checks"] = ["../outside.py"]
        self.write("pack.json", json.dumps(manifest))
        with self.assertRaisesRegex(template_packs.Refused, "path_outside_pack"):
            template_packs.review(self.pack)

    def test_a_mission_root_outside_the_pack_is_refused(self):
        self.write("mean.json", json.dumps(dict(MISSION, root="..")))
        with self.assertRaisesRegex(template_packs.Refused, "path_outside_pack"):
            template_packs.review(self.pack)

    def test_an_existing_destination_is_refused(self):
        (self.root / "installed").mkdir()
        done = self.install(template_packs.review(self.pack)["sha256"])
        self.assertEqual(done.returncode, 2)
        self.assertEqual(json.loads(done.stdout)["reason"], "destination_exists")

    def test_install_needs_the_hash_that_was_shown(self):
        done = self.run_cli(self.pack, "--install", self.root / "installed")
        self.assertEqual(done.returncode, 2)
        self.assertEqual(json.loads(done.stdout)["reason"], "expect_required")
        done = self.run_cli(self.pack, "--expect", template_packs.review(self.pack)["sha256"])
        self.assertEqual(done.returncode, 2)
        self.assertEqual(json.loads(done.stdout)["reason"], "expect_needs_install")

    def test_the_planted_command_never_runs(self):
        done = self.run_cli(self.pack)
        self.assertEqual(done.returncode, 0, done.stderr)
        done = self.install(json.loads(done.stdout)["sha256"])
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertFalse((self.root / MARKER).exists())


if __name__ == "__main__":
    unittest.main()
