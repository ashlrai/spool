"""What `checks.json` says about this project."""

import json
from pathlib import Path
import re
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


if __name__ == "__main__":
    unittest.main()
