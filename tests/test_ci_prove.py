"""A pull request has to bring a test that fails without it. Each project here is made up."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

TESTS_DIR = Path(__file__).resolve().parent
if str(TESTS_DIR) not in sys.path:
    sys.path.insert(0, str(TESTS_DIR))

import ci_prove  # noqa: E402

GROUPS = json.loads((TESTS_DIR.parent / "checks.json").read_text(encoding="utf-8"))["groups"]
PLAN = {"version": 1, "groups": [
    {"id": "area", "each": "area/test_{name}.py", "run": ["python3", "area/test_{name}.py"]},
    {"id": "unit", "run": ["true"]},
]}
CODE = "def double(n):\n    return n + n\n"
WRONG = "def double(n):\n    return n\n"
TEST = "from code_here import double\nassert double(2) == 4\n"
RUST = "fn a() {}\n"
INLINE = "\n#[cfg(test)]\nmod tests {\n    // %s\n}\n"


class ProveTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.repo = Path(folder.name) / "project"
        self.repo.mkdir()
        self.looked = []
        self.git("init", "--quiet")
        self.commit({"checks.json": json.dumps(PLAN), "area/code_here.py": WRONG, "area/test_old.py": "",
                     "src/one.rs": RUST + INLINE % "old"})

    def git(self, *args):
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false",
                        *args], cwd=self.repo, check=True)

    def commit(self, files):
        for path, text in files.items():
            path = self.repo / path
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(text.encode())
        self.git("add", "--all")
        self.git("commit", "--quiet", "--message", "one")

    def prove(self, files, unit=None):
        """What it says about a change of these files. `unit` says whether the unit tests of a folder fail."""
        self.commit(files)

        def failing(_spool, _memory, tree, checks):
            self.looked.append((tree == self.repo, checks))
            run = {check: [sys.executable, "-B", f"area/test_{check.split('/')[-1]}.py"] for check in checks}
            return {check for check in checks if (unit(tree) if check == "unit" else subprocess.run(
                run[check], cwd=tree, stderr=subprocess.DEVNULL).returncode)}

        with patch.object(ci_prove, "failing", failing):
            answer = ci_prove.prove(self.repo, "spool", "memory")
        # It leaves nothing behind.
        trees = subprocess.run(["git", "worktree", "list"], cwd=self.repo, stdout=subprocess.PIPE, check=True).stdout
        self.assertEqual(len(trees.splitlines()), 1)
        return answer

    def test_a_test_counts_only_when_it_fails_without_the_change_and_passes_with_it(self):
        self.assertEqual(self.prove({"area/code_here.py": CODE, "area/test_new.py": TEST}),
                         (True, "area/new fails without the change and passes with it."))
        self.assertEqual(self.looked, [(False, ["area/new"]), (True, ["area/new"])])

    def test_a_test_that_always_passes_is_refused(self):
        self.assertEqual(self.prove({"area/code_here.py": CODE, "area/test_new.py": "assert True\n"}),
                         (False, "area/new also passes without the change. Make a new test fail there."))

    def test_a_test_that_always_fails_is_refused(self):
        self.assertEqual(self.prove({"area/code_here.py": CODE, "area/test_new.py": "assert False\n"}),
                         (False, "area/new fails with the change too."))

    def test_one_that_fails_is_enough_beside_others_that_were_only_tidied(self):
        files = {"area/code_here.py": CODE, "area/test_new.py": TEST, "area/test_old.py": "assert 1\n"}
        self.assertEqual(self.prove(files), (True, "area/new fails without the change and passes with it."))

    def test_without_a_changed_test_or_without_other_changes_nothing_runs(self):
        self.assertEqual(self.prove({"area/code_here.py": CODE}), (True, "It changes no test."))
        self.assertEqual(self.prove({"area/test_new.py": TEST}), (True, "It changes nothing but tests."))
        self.assertEqual(self.looked, [])

    def test_a_test_that_no_check_runs_proves_nothing(self):
        self.assertEqual(self.prove({"area/code_here.py": CODE, "other/test_new.py": TEST}),
                         (False, "No check runs other/test_new.py."))

    def test_tests_at_the_end_of_a_rust_file_are_tried_on_the_old_code_above_them(self):
        seen = []

        def unit(tree):
            seen.append((tree / "src/one.rs").read_text(encoding="utf-8"))
            return tree != self.repo

        new = "fn b() {}\n" + INLINE % "new"
        self.assertEqual(self.prove({"src/one.rs": new}, unit),
                         (True, "unit fails without the change and passes with it."))
        self.assertEqual(seen, [RUST + INLINE % "new", new])
        self.assertEqual(self.prove({"src/one.rs": "fn b() {}\n" + INLINE % "newer"}),
                         (True, "It changes nothing but tests."))

    def test_the_real_list_of_checks_names_the_one_that_runs_a_test(self):
        for path, check in {
            "tests/queue.rs": "engine/queue",
            "tests/test_ci_prove.py": "bundle/ci_prove",
            "tests/words.py": "words",
            "tests/support/mod.rs": None,
            "adapters/test_news.py": "adapters/news",
            "adapters/browser/page.test.js": "browser",
            "release/test_keep.py": "installer/keep",
            "desktop/tests/home.spec.ts": "screens/home",
            "desktop/tests/engine.spec.ts": "ui/engine",
            "desktop/src/markdown.test.mjs": "markdown",
            "desktop/src/other.test.mjs": None,
            "site/api/cloud/grants.test.mjs": "cloud",
            "bench/test_first_change.py": "bench",
            "examples/cycle-repair/test_cycle.py": "cycle",
            "action/test_run.py": "action",
            "src/map/tests.rs": "unit",
        }.items():
            with self.subTest(path), tempfile.TemporaryDirectory() as folder:
                file = Path(folder) / path
                file.parent.mkdir(parents=True)
                file.write_text("import { test } from './native'\n" if "engine" in path else "", encoding="utf-8")
                self.assertEqual(ci_prove.check_of(path, GROUPS, Path(folder)), check)

    def test_a_test_that_names_a_helper_can_be_the_check_of_another_group(self):
        groups = [dict(id=name, each="t/{name}.spec.ts", naming=naming, run=["true"])
                  for name, naming in (("page", "!t/server.ts"), ("whole", "t/server.ts"))]
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "t").mkdir()
            for text, check in {
                "import { calm } from './tools'\n// The server\nserver()\n": "page/look",
                "import { calm } from './tools'\nimport { start } from './server'\n": "whole/look",
                "import { start } from './server.ts'\n": "whole/look",
                "import { start } from './server-tools'\n": "page/look",
                "open('t/server.ts')\n": "whole/look",
            }.items():
                with self.subTest(text):
                    (Path(folder) / "t/look.spec.ts").write_text(text, encoding="utf-8")
                    self.assertEqual(ci_prove.check_of("t/look.spec.ts", groups, Path(folder)), check)

    def test_some_check_runs_every_test_of_the_app_and_the_site(self):
        tests = [path.relative_to(TESTS_DIR.parent).as_posix() for path in TESTS_DIR.parent.rglob("*.test.*") if "node_modules" not in path.parts]
        self.assertGreater(len(tests), 15)
        self.assertEqual([path for path in sorted(tests) if ci_prove.check_of(path, GROUPS) is None], [])


if __name__ == "__main__":
    unittest.main()
