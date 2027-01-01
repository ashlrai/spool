"""What `checks.json` says about this project."""

import json
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
GROUPS = json.loads((ROOT / "checks.json").read_text(encoding="utf-8"))["groups"]


def finds(group, path):
    """Whether these checks find a file with this name. The last pattern that fits decides."""
    found = False
    for pattern in group["needs"]:
        parts = re.split(r"(\*\*/|\*\*|\*)", pattern.lstrip("!"))
        ways = {"**/": "(?:.*/)?", "**": ".*", "*": "[^/]*"}
        if re.fullmatch("".join(ways.get(part) or re.escape(part) for part in parts), path):
            found = not pattern.startswith("!")
    return found


class ChecksJsonTests(unittest.TestCase):
    def test_each_interface_check_uses_the_playwright_that_the_build_installed(self):
        # No npx on PATH. Report the arguments and fail as a test would.
        commands = {group["id"]: group["run"] for group in GROUPS}
        with tempfile.TemporaryDirectory() as folder:
            desktop = Path(folder).resolve() / "desktop"
            runner = desktop / "node_modules/.bin/playwright"
            runner.parent.mkdir(parents=True)
            runner.write_text('#!/bin/sh\nprintf "%s\\n" "$NODE_COMPILE_CACHE" "$@"\nexit 17\n', encoding="utf-8")
            runner.chmod(0o700)
            for name in ("ui", "screens"):
                with self.subTest(name):
                    shell, flag, command = commands[name]
                    result = subprocess.run([shell, flag, "PATH=$PWD\n" + command.replace("{name}", "sample")],
                                            cwd=folder, text=True, capture_output=True)
                    self.assertEqual(result.returncode, 17, result.stderr)
                    self.assertEqual(result.stdout.splitlines(), [
                        f"{desktop}/../target/node", "test", "tests/sample.spec.ts",
                        "--workers", "3", "--output", "test-results/sample",
                    ])

    def test_groups_that_make_the_same_build_make_it_once(self):
        # Spool shares a build only between groups that also need the same files. One file more in one
        # of them costs a second build, and nothing says so.
        builds = {}
        for group in GROUPS:
            if group.get("first"):
                same = json.dumps([group["first"], group.get("first_needs"), group.get("keep")])
                builds.setdefault(same, {})[group["id"]] = group["needs"]
        shared = {" ".join(groups): list(groups.values()) for groups in builds.values() if len(groups) > 1}
        self.assertIn("ui bridge app", shared)
        for groups, needs in shared.items():
            with self.subTest(groups):
                self.assertTrue(all(one == needs[0] for one in needs))

    def test_a_workflow_that_runs_the_last_release_starts_only_for_its_own_files(self):
        # Nothing it runs is built from the change, and each one takes runners from the checks that are.
        action = next(group["needs"] for group in GROUPS if group["id"] == "action")
        for name, files in {"example": action, "homebrew": ["Formula/**", ".github/workflows/homebrew.yml"]}.items():
            with self.subTest(name):
                text = (ROOT / f".github/workflows/{name}.yml").read_text(encoding="utf-8")
                push, pull_request = text.split("\npermissions:")[0].split("  pull_request:\n")
                self.assertIn(f"paths: &paths [{', '.join(files)}]\n", push)
                self.assertEqual(pull_request, "    paths: *paths")

    def test_a_fork_leaves_nothing_that_its_next_run_would_believe(self):
        # As the Action does it, and here it stands in the workflow.
        text = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        saves = text[:text.index("\n  interface:")].split("actions/cache/save@")[:-1]
        self.assertGreater(len(saves), 1)
        for before in saves:
            save = before.splitlines()[-2]
            self.assertTrue("github.event_name == 'push'" in save or "head.repo.full_name == github.repository)" in save, save)

    def test_a_script_of_its_own_runs_no_test_of_the_engine_or_the_app(self):
        # Most new scripts in `adapters/` are used by nothing here. With `adapters/**`, each of them ran every
        # test again. A script that the engine contains has to be named, or the build does not find it.
        groups = {group["id"]: group for group in GROUPS}
        for name in ("lint", "engine", "ui", "bridge", "app"):
            with self.subTest(name):
                self.assertTrue(finds(groups[name], "adapters/worker.py"))
                self.assertTrue(finds(groups[name], "src/main.rs"))
                self.assertFalse(finds(groups[name], "adapters/a_script_of_its_own.py"))
                self.assertFalse(finds(groups[name], "adapters/test_a_script_of_its_own.py"))
        # One of these looks at every script, for models without a price.
        self.assertTrue(finds(groups["unit"], "adapters/a_script_of_its_own.py"))

    def test_a_page_with_made_up_answers_does_not_wait_for_the_engine(self):
        # `naming` finds the tests that start the engine. The others need what the page is built from and nothing
        # of the engine, so what they read outside `desktop/` has to be named.
        screens = next(group for group in GROUPS if group["id"] == "screens")
        for path in ("src/main.rs", "Cargo.lock", "adapters/worker.py", "docs/checks.md", "desktop/src-tauri/src/main.rs"):
            with self.subTest(path):
                self.assertFalse(finds(screens, path))
        page = [path for path in (ROOT / "desktop/src").rglob("*.ts*") if path.is_file()]
        read = {(path.parent / name).resolve() for path in page
                for name in re.findall(r"""from ['"](\.\./[^'"]+)""", path.read_text(encoding="utf-8"))}
        outside = {path.relative_to(ROOT).as_posix() for path in read if not path.is_relative_to(ROOT / "desktop")}
        self.assertIn("adapters/agents.json", outside)
        self.assertEqual([path for path in sorted(outside) if not finds(screens, path)], [])

    def test_the_slowest_checks_go_to_different_runners(self):
        # `--part` deals out what `--long` names there and back again, and all others by their name. One file
        # of tests of the improvement loop once kept a runner busy until its limit while the others were done.
        text = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        linux = text[text.index("groups: &linux"):].splitlines()[0]
        slow = re.findall(r"--long ([\w/-]+)", linux)
        runners = len(re.findall(r"part: \d/\d, groups: [&*]linux", text))
        here = {group["id"] for group in GROUPS} | {f"engine/{path.stem}" for path in (ROOT / "tests").glob("*.rs")}
        self.assertEqual([name for name in slow if name not in here], [])
        ways = [*range(runners), *reversed(range(runners))]
        goes = {name: ways[at % len(ways)] for at, name in enumerate(slow)}
        # The tests of `improve_ship` are in `tests/support`.
        files = [*(ROOT / "tests").glob("improve*.rs"), ROOT / "tests/support/improve_ship.rs"]
        tests = {f"engine/{path.stem}": path.read_text(encoding="utf-8").count("#[test]") for path in files}
        loop = [name for name in tests if tests[name] > 20]
        self.assertEqual(len({goes.get(name) for name in loop}), min(len(loop), runners))
        # With 230 of them, one file took five minutes in every fourth run.
        self.assertLess(max(tests.values()), 120)

    def test_the_daily_mac_run_deals_the_checks_over_four_runners(self):
        # Two Macs ran every engine check of the daily run, and several of those
        # checks hit the limit of 300 seconds while the others waited.
        text = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        self.assertIn("github.event_name == 'schedule' && matrix.daily", text)
        for part in ("1/4", "2/4", "3/4", "4/4"):
            self.assertIn(f"daily: {part}", text)
        self.assertIn("needs: [linux, interface, mac, mac_daily, windows, prove]", text)
        # The extra Macs run only on that schedule. A release still waits for the two
        # that check `main`, and those two keep `part`.
        daily = text.split("\n  mac_daily:\n", 1)[1].split("\n  windows:\n", 1)[0]
        self.assertIn("if: github.event_name == 'schedule'", daily)
        self.assertNotIn("part:", daily)
        self.assertIn("name: macOS 3,", daily)
        self.assertIn("name: macOS 4,", daily)


if __name__ == "__main__":
    unittest.main()
