"""What `checks.json` says about this project."""

import json
from pathlib import Path
import unittest

GROUPS = json.loads((Path(__file__).resolve().parent.parent / "checks.json").read_text(encoding="utf-8"))["groups"]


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


if __name__ == "__main__":
    unittest.main()
