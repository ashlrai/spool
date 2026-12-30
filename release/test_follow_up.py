"""What docs/releases.md puts into `ship.then` is something that the loop and the script take."""
import json
from pathlib import Path
import re
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]


class FollowUpTests(unittest.TestCase):
    def setUp(self):
        page = (ROOT / "docs/releases.md").read_text(encoding="utf-8")
        section = page.split("\n## Publish what is on main\n", 1)[1].split("\n## ", 1)[0]
        found = re.findall(r'```json\n("ship": .+?)\n```', section, re.S)
        self.assertEqual(len(found), 1)
        self.ship = json.loads("{" + found[0] + "}")["ship"]

    def test_the_loop_knows_each_setting(self):
        source = (ROOT / "src/queue/improve/ship.rs").read_text(encoding="utf-8")
        fields = source.split("pub struct Ship {", 1)[1].split("\n}", 1)[0]
        self.assertLessEqual(set(self.ship), set(re.findall(r"^    (?:pub\(super\) )?(\w+): ", fields, re.M)))

    def test_the_script_takes_the_command(self):
        python, *command = self.ship["then"]
        self.assertEqual((python, command[:2]), ("python3", ["-B", "release/publish.py"]))

        def started(*more):
            # It reads its settings first. Then it misses these notes and stops, before it asks GitHub.
            return subprocess.run([sys.executable, *command, *more, "--notes", "release/no-such-notes.md"],
                                  cwd=ROOT, capture_output=True, text=True, timeout=60)
        self.assertIn("cannot read notes file", started().stderr)
        self.assertIn("unrecognized arguments", started("--each", "24").stderr)


if __name__ == "__main__":
    unittest.main()
