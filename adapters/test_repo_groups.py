"""One change across several repositories, planned and judged on temporary ones.

Each repository is a temporary Git repository that only this test and git touch.
"""

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

import repo_groups

GIT = shutil.which("git")


def git(folder, *args):
    return subprocess.run([GIT, "-C", str(folder), *args], check=True,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True).stdout.strip()


@unittest.skipUnless(GIT, "needs git")
class RepoGroups(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.here = Path(temporary.name).resolve()

    def repository(self, name):
        folder = self.here / name
        git(self.here, "init", "-q", "-b", "main", name)
        git(folder, "config", "user.name", "a test")
        git(folder, "config", "user.email", "test@example.com")
        (folder / "code.py").write_text("x = 1\n")
        git(folder, "add", "-A")
        git(folder, "commit", "-qm", "one")
        return folder, git(folder, "rev-parse", "HEAD")

    def mission(self, **fields):
        return dict({"goal": "add one", "files": ["code.py"], "writable": ["code.py"],
                     "verify": ["python3", "-c", "import code; assert code.x == 1"]}, **fields)

    def repo(self, name, base, after=(), missions=None):
        return {"name": name, "path": name, "base": base, "after": list(after),
                "missions": [self.mission()] if missions is None else missions}

    def change(self, repos):
        file = self.here / "change.json"
        file.write_text(json.dumps({"version": 1, "repositories": repos}))
        return file

    def test_three_repositories_give_a_stable_plan_and_the_right_landing_order(self):
        lib, base_lib = self.repository("lib")
        app, base_app = self.repository("app")
        web, base_web = self.repository("web")
        file = self.change([
            self.repo("web", base_web, after=["app"]),
            self.repo("lib", base_lib, missions=[self.mission(), self.mission(goal="add two")]),
            self.repo("app", base_app, after=["lib"]),
        ])
        first = repo_groups.plan(file)
        self.assertEqual(first, repo_groups.plan(file))
        self.assertEqual(first["state"], "planned")
        self.assertEqual(first["problems"], [])
        self.assertEqual(first["land"], ["lib", "app", "web"])
        by_name = {repo["name"]: repo for repo in first["repositories"]}
        self.assertEqual({name: repo["base"] for name, repo in by_name.items()},
                         {"lib": base_lib, "app": base_app, "web": base_web})
        self.assertEqual([[mission["id"] for mission in by_name[name]["missions"]]
                          for name in ("app", "lib", "web")],
                         [["app/1"], ["lib/1", "lib/2"], ["web/1"]])
        results = {mission["id"]: {"state": "verified", "base": by_name[name]["base"]}
                   for name in by_name for mission in by_name[name]["missions"]}
        out = repo_groups.verdict(file, results)
        self.assertEqual(out["state"], "verified")
        self.assertEqual(out["problems"], [])
        self.assertEqual(out["land"], ["lib", "app", "web"])
        # Nothing was written to the repositories.
        for folder in (lib, app, web):
            self.assertEqual(git(folder, "status", "--porcelain"), "")

    def test_a_mission_without_a_check_is_named(self):
        _, base = self.repository("lib")
        file = self.change([self.repo("lib", base, missions=[
            self.mission(verify=[]), dict(self.mission(), verify="not a list")])])
        out = repo_groups.verdict(file, {"lib/1": {"state": "verified", "base": base},
                                         "lib/2": {"state": "verified", "base": base}})
        self.assertEqual(out["state"], "invalid")
        self.assertIn("lib/1 has no check", out["problems"])
        self.assertIn("lib/2 has no check", out["problems"])

    def test_a_base_commit_that_is_not_there_is_named(self):
        self.repository("lib")
        file = self.change([self.repo("lib", "0" * 40)])
        out = repo_groups.verdict(file, {})
        self.assertEqual(out["state"], "invalid")
        self.assertIn(f"lib has no commit {'0' * 40}", out["problems"])

    def test_a_result_on_another_base_commit_is_named(self):
        folder, base = self.repository("lib")
        file = self.change([self.repo("lib", base)])
        # The repository moved on before the result came in.
        (folder / "code.py").write_text("x = 2\n")
        git(folder, "commit", "-qam", "two")
        moved = git(folder, "rev-parse", "HEAD")
        out = repo_groups.verdict(file, {"lib/1": {"state": "verified", "base": moved}})
        self.assertEqual(out["state"], "unverified")
        self.assertIn("lib/1 was verified on another base", out["problems"])

    def test_a_repository_without_missions_is_never_verified(self):
        # One letter is enough, and an empty list says as little.
        _, base = self.repository("lib")
        repo = self.repo("lib", base)
        repo["mission"] = repo.pop("missions")
        file = self.change([repo])
        for out in (repo_groups.plan(file), repo_groups.verdict(file, {})):
            self.assertEqual(out["state"], "invalid")
            self.assertEqual(out["problems"],
                             ["lib has the unknown field mission", "lib names no missions"])
        file = self.change([self.repo("lib", base, missions=[])])
        self.assertEqual(repo_groups.verdict(file, {})["problems"], ["lib names no missions"])

    def test_an_unknown_field_is_named(self):
        _, base = self.repository("lib")
        repo = dict(self.repo("lib", base, missions=[self.mission(verify_file=["code.py"], id="app/1")]),
                    needs=["app"])
        file = self.here / "change.json"
        file.write_text(json.dumps({"version": 1, "repositories": [repo], "order": []}))
        out = repo_groups.plan(file)
        self.assertEqual(out["state"], "invalid")
        self.assertEqual(out["problems"], [
            "the change has the unknown field order", "lib has the unknown field needs",
            "lib/1 has the unknown field verify_file", "lib/1 has the unknown field id"])

    def test_a_result_may_name_the_base_commit_in_short(self):
        folder, base = self.repository("lib")
        file = self.change([self.repo("lib", base[:8])])
        for said in (base, base[:8], base[:12].upper()):
            with self.subTest(said):
                out = repo_groups.verdict(file, {"lib/1": {"state": "verified", "base": said}})
                self.assertEqual((out["state"], out["problems"]), ("verified", []))
        # A branch is here now, and nobody knows where it was when the check passed.
        for said in ("main", "HEAD", "", "--all", None, 7, "0" * 8):
            with self.subTest(said):
                out = repo_groups.verdict(file, {"lib/1": {"state": "verified", "base": said}})
                self.assertEqual(out["problems"], ["lib/1 was verified on another base"])
        (folder / "code.py").write_text("x = 2\n")
        git(folder, "commit", "-qam", "two")
        moved = git(folder, "rev-parse", "--short", "HEAD")
        out = repo_groups.verdict(file, {"lib/1": {"state": "verified", "base": moved}})
        self.assertEqual(out["problems"], ["lib/1 was verified on another base"])

    def test_an_absolute_path_counts_by_where_it_ends(self):
        folder, base = self.repository("lib")
        other, _ = self.repository("other")
        (self.here / "way-in").symlink_to(folder)
        (folder / "way-out").symlink_to(other)
        file = self.change([self.repo("lib", base, missions=[
            self.mission(root=str(folder), verify_files=[str(folder / "code.py")]),
            self.mission(verify_files=[str(self.here / "way-in/code.py")])])])
        self.assertEqual(repo_groups.plan(file)["problems"], [])
        outside = [str(other / "code.py"), str(folder / "way-out/code.py"), str(folder / "../lib/code.py")]
        file = self.change([self.repo("lib", base, missions=[self.mission(verify_files=outside)])])
        self.assertEqual(repo_groups.plan(file)["problems"],
                         [f"lib/1 leaves its repository: {path}" for path in outside])
        # What an agent gets is named from the root of the mission, and the queue takes nothing else.
        file = self.change([self.repo("lib", base, missions=[self.mission(files=[str(folder / "code.py")])])])
        self.assertEqual(repo_groups.plan(file)["state"], "invalid")

    def test_a_path_outside_its_repository_is_named(self):
        _, base = self.repository("lib")
        file = self.change([self.repo("lib", base, missions=[
            self.mission(files=["../lib/code.py"], writable=["../lib/code.py"]),
            self.mission(files=["/etc/passwd"], writable=[])])])
        out = repo_groups.plan(file)
        self.assertEqual(out["state"], "invalid")
        self.assertIn("lib/1 leaves its repository: ../lib/code.py", out["problems"])
        self.assertIn("lib/2 leaves its repository: /etc/passwd", out["problems"])

    def test_a_cycle_in_the_landing_order_is_named(self):
        _, base_a = self.repository("a")
        _, base_b = self.repository("b")
        file = self.change([self.repo("a", base_a, after=["b"]),
                            self.repo("b", base_b, after=["a"])])
        out = repo_groups.verdict(file, {})
        self.assertEqual(out["state"], "invalid")
        self.assertIn("the landing order has a cycle: a, b", out["problems"])

    def test_a_repository_that_is_named_unknown_is_named(self):
        _, base = self.repository("a")
        file = self.change([self.repo("a", base, after=["ghost"])])
        out = repo_groups.plan(file)
        self.assertEqual(out["state"], "invalid")
        self.assertIn("a lands after ghost, which is no repository of the change", out["problems"])

    def test_a_failed_or_missing_result_is_named(self):
        _, base_lib = self.repository("lib")
        _, base_app = self.repository("app")
        file = self.change([self.repo("lib", base_lib), self.repo("app", base_app, after=["lib"])])
        out = repo_groups.verdict(file, {"lib/1": {"state": "verified", "base": base_lib},
                                         "app/1": {"state": "failed", "base": base_app}})
        self.assertEqual(out["state"], "unverified")
        self.assertIn("app/1 is failed", out["problems"])
        out = repo_groups.verdict(file, {"lib/1": {"state": "verified", "base": base_lib}})
        self.assertEqual(out["state"], "unverified")
        self.assertIn("app/1 has no result", out["problems"])

    def test_more_than_eight_repositories_is_named(self):
        repos = []
        for place in range(9):
            _, base = self.repository(f"r{place}")
            repos.append(self.repo(f"r{place}", base))
        out = repo_groups.plan(self.change(repos))
        self.assertEqual(out["state"], "invalid")
        self.assertIn("a change is version 1 and names one to 8 repositories", out["problems"])

    def test_the_command_line_prints_the_same_answer(self):
        _, base = self.repository("lib")
        file = self.change([self.repo("lib", base)])
        program = str(Path(repo_groups.__file__).resolve())
        done = subprocess.run([sys.executable, "-B", program, str(file)],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        out = json.loads(done.stdout)
        self.assertEqual(out["state"], "planned")
        self.assertEqual(out["land"], ["lib"])
        results = self.here / "results.json"
        results.write_text(json.dumps({"lib/1": {"state": "verified", "base": base}}))
        done = subprocess.run([sys.executable, "-B", program, str(file), str(results)],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(json.loads(done.stdout)["state"], "verified")
        # Results that nobody can read say nothing about a mission.
        for text in (None, '{"lib/1": ', '["lib/1"]'):
            with self.subTest(text):
                results.unlink() if text is None else results.write_text(text)
                done = subprocess.run([sys.executable, "-B", program, str(file), str(results)],
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                self.assertEqual(done.returncode, 1, done.stderr)
                out = json.loads(done.stdout)
                self.assertEqual(out["state"], "unverified")
                self.assertEqual(out["problems"],
                    ["the results cannot be read: the file is not there or holds no JSON object"])


if __name__ == "__main__":
    unittest.main()
