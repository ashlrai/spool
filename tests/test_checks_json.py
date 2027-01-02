"""What `checks.json` says about this project."""

import json
import os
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

    def test_a_release_candidate_gets_the_push_sha_group(self):
        text = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        group = next(line.strip() for line in text.splitlines() if line.startswith("  group: verify-"))
        # Recognize the actual expression's structure, then exercise its captured
        # operands on synthetic events. No runner or release is started here.
        shape = re.fullmatch(
            r"group: verify-\$\{\{ github\.event_name == '(?P<schedule>[^']+)' && '(?P<daily>[^']+)' \|\| "
            r"\(github\.event_name == '(?P<push>[^']+)' && github\.ref == '(?P<main>[^']+)' && "
            r"\(startsWith\(github\.event\.head_commit\.message, '(?P<legacy>[^']+)'\) \|\| "
            r"contains\(github\.event\.head_commit\.message, '(?P<marker>[^']+)'\) \|\| "
            r"\(github\.event\.commits && contains\(join\(github\.event\.commits\.\*\.message, '(?P<sep>[^']+)'\), "
            r"'(?P=marker)'\)\)\)\) && github\.sha \|\| github\.ref \}\}", group)
        self.assertIsNotNone(shape, group)
        words = shape.groupdict()
        sha = "a" * 40
        main = "refs/heads/main"
        marker = "[spool-release-candidate]"

        def chosen(event, ref, message="", commits=None):
            if event == words["schedule"]:
                return words["daily"]
            match = message.lower()
            batch = words["sep"].join(commits or ()).lower()
            if event == words["push"] and ref == words["main"] and (
                match.startswith(words["legacy"].lower()) or words["marker"].lower() in match
                or words["marker"].lower() in batch
            ):
                return sha
            return ref

        for event, ref, head, commits, expected in [
            ("push", main, "ordinary", ["ordinary"], main),
            ("push", main, "Spool v0.1.63", [], sha),
            ("push", main, marker, [], sha),
            ("push", main, "newer", [marker, "newer"], sha),
            ("push", main, "newer", None, main),
            ("push", main, "newer", ["newer"], main),
            ("schedule", main, marker, [marker], "mac-daily"),
            ("pull_request", "refs/pull/1/merge", marker, [marker], "refs/pull/1/merge"),
            ("merge_group", "refs/heads/queue", marker, [marker], "refs/heads/queue"),
            ("push", "refs/heads/other", marker, [marker], "refs/heads/other"),
        ]:
            with self.subTest(event=event, ref=ref, head=head, commits=commits):
                self.assertEqual(chosen(event, ref, head, commits), expected)
        self.assertIn("  cancel-in-progress: ${{ github.event_name == 'pull_request' }}", text)
        self.assertIn("on:\n  push:\n    branches: [main]\n  pull_request:", text)
        self.assertIn("  merge_group:\n  schedule:", text)
        self.assertIn("    needs: [linux, interface, mac, mac_daily, windows, prove]", text)

    def test_the_checker_of_main_is_ready_for_whoever_begins_next(self):
        # Of 206 jobs on January 2, 129 built it again, a minute each. `main` had it only once all its checks
        # were through, and that run waits for the one before it.
        folder = ROOT / ".github/workflows"
        every, alone = ((folder / name).read_text(encoding="utf-8") for name in ("ci.yml", "checker.yml"))
        keys = [re.findall(r"key: checker-\$\{\{ runner.os \}\}-\$\{\{ hashFiles\((.*)\) \}\}", text) for text in (every, alone)]
        self.assertEqual([len(key) for key in keys], [1, 1])
        self.assertEqual(keys[0], keys[1])
        paths = re.search(r"paths: \[(.*)\]", alone)[1].split(", ")
        self.assertEqual(paths, [part.strip("' ") for part in keys[0][0].split(",")])
        # The build that it goes on from is found only under the same paths and the same name.
        built = [re.search(r" path: \|\n((?: +\S.*\n)+?) +key: built-", text)[1].split() for text in (every, alone)]
        self.assertEqual(*built)
        self.assertLess(every.index("steps.checker.outputs.cache-primary-key"), every.index("target/debug/spool check --jobs"))

    def test_main_hands_on_no_build_of_an_older_version(self):
        # Spool had five versions in three days. The builds of all of them were 7 GB, which every runner loaded.
        text = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        step = text[text.index("- id: older"):text.index("- id: checker")]
        script = re.search(r"run: \|\n((?: {10}.*\n)+)", step)[1]
        with tempfile.TemporaryDirectory() as place:
            at, built = Path(place), Path(place) / "checks/built"
            (at / "cargo").write_text('#!/bin/sh\necho "$*" >> calls\ntest "$6" != "$PWD/checks/built/ui/0/target"\n')
            (at / "cargo").chmod(0o755)

            def run(version):
                (at / "Cargo.toml").write_text(f'[package]\nversion = "{version}"\n\n[dependencies]\nversion = "9"\n')
                (at / "calls").write_text("")
                env = {**os.environ, "RUNNER_TEMP": place, "PATH": f"{place}:{os.environ['PATH']}"}
                subprocess.run(["bash", "-e", "-c", script], cwd=at, env=env, check=True)
                return sorted(line.split("checks/built/")[1] for line in (at / "calls").read_text().splitlines())

            self.assertEqual(run("1.0.0"), [], "nothing is built yet")
            for name in ("engine", "ui"):
                (built / name / "0/target/debug").mkdir(parents=True)
                (built / name / "0/target/CACHEDIR.TAG").touch()
            self.assertEqual(run("1.0.0"), [], "the builds of this version stay")
            self.assertEqual(run("1.0.1"), ["engine/0/target", "ui/0/target"])
            self.assertEqual([(built / name / "0/target").exists() for name in ("engine", "ui")], [True, False],
                             "what Cargo cannot clean goes whole")
            self.assertEqual(run("1.0.1"), [])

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

    def test_the_shares_of_the_website_are_all_of_its_tests_on_runners_of_their_own(self):
        # In one check they kept a runner busy for three minutes while the others were done.
        runs = {group["id"]: re.search(r"SPOOL_PART=(\d)/(\d) node --test site/page.test.mjs$", group["run"][-1])
                for group in GROUPS if group["id"].startswith("page")}
        self.assertEqual([share and share.groups() for share in runs.values()],
                         [(str(k), str(len(runs))) for k in range(1, len(runs) + 1)])
        text = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        interface = text[text.index("groups: &interface"):].splitlines()[0]
        self.assertEqual(re.findall(r"--only (page\S*)", interface), list(runs))
        runners = len(re.findall(r"part: \d/\d, groups: [&*]interface", text))
        slow = re.findall(r"--long ([\w/-]+)", interface)
        ways = [*range(runners), *reversed(range(runners))]
        self.assertEqual(len({ways[slow.index(name) % len(ways)] for name in runs}), len(runs))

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
        # Only the first runner saves what it built. Whoever makes these without that builds all of Spool from
        # nothing, a minute longer.
        self.assertEqual({name: goes.get(name) for name in ("lint", "unit")}, {"lint": 0, "unit": 0})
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
