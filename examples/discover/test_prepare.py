"""Run the generated commands against isolated source snapshots."""

import json
from pathlib import Path
import subprocess
import tempfile
import unittest

from prepare import prepare


class DiscoverExample(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / "example with spaces"
        prepare(self.root)
        self.trial = Path(temp.name) / "trial"
        (self.trial / "src").mkdir(parents=True)
        self.mission = json.loads((self.root / "mission.json").read_text())
        pool = json.loads((self.root / "pool.json").read_text())
        self.writer = pool["resources"]["rule"]["command"]

    def check(self, name, text, code, hint=None):
        (self.trial / name).write_text(text, encoding="utf-8")
        paths = {"{file}": name, "{original}": str(self.root / name)}
        args = [paths.get(arg, arg) for arg in self.mission["verify"]]
        out = subprocess.run(args, cwd=self.trial, capture_output=True, timeout=5)
        self.assertEqual(out.returncode, code, out.stderr)
        if hint:
            self.assertIn(hint, self.mission["verify_hints"])
            self.assertEqual(json.loads(out.stdout), {"version": 1, "failed": [hint]})
        else:
            self.assertEqual(out.stdout, b"")

    def test_two_independent_repairs_and_one_clean_file(self):
        info = subprocess.check_output(
            [*self.writer, "--probe"], cwd=self.trial, timeout=5
        )
        self.assertEqual(json.loads(info)["state"], "available")
        for name in ["src/quota.py", "src/handoff.py"]:
            source = (self.root / name).read_text()
            self.check(name, source, 1, "tuple-assert")
            request = {"files": {name: source}, "writable": [name], "role": "writer"}
            raw = subprocess.check_output(
                self.writer,
                input=json.dumps(request).encode(),
                cwd=self.trial,
                timeout=5,
            )
            edits = json.loads(raw)["edits"]
            self.assertEqual(list(edits), [name])
            self.check(name, edits[name], 0)
            self.assertEqual((self.root / name).read_text(), source)
        clean = "src/clean.py"
        self.check(clean, (self.root / clean).read_text(), 0)

    def test_rejects_evasion_without_executing_source(self):
        name = "src/quota.py"
        fixed = 'def check_budget(spent, limit):\n    assert spent <= limit, "dispatch exceeded its budget"\n'
        self.check(name, fixed, 0)
        for bad in [
            "",
            "def check_budget(spent, limit):\n    pass\n",
            fixed.replace("spent <= limit", "True"),
            fixed.rstrip() + "  # noqa\n",
            fixed + 'open("executed", "w").close()\n',
        ]:
            self.check(name, bad, 1, "scope")
        self.assertFalse((self.trial / "executed").exists())
        self.check(name, "assert (\n", 1, "syntax")
        self.check("src/missing.py", "", 2)

    def test_preparation_refuses_to_replace_an_existing_kit(self):
        with self.assertRaises(FileExistsError):
            prepare(self.root)


if __name__ == "__main__":
    unittest.main()
