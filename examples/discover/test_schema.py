import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import schema


class SchemaTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(__file__).resolve().parents[2]
        self.profile = Path(temp.name) / "profile"
        schema.prepare(self.profile, self.root, ["first", "second"])

    def test_limits_disclosure_and_does_not_overwrite_a_baseline(self):
        cfg = json.loads((self.profile / "profile.json").read_bytes())
        self.assertEqual(cfg["max_jobs"], len(schema.SOURCES))
        self.assertEqual(len(set(cfg["missions"])), len(schema.SOURCES))
        for filename, name in zip(cfg["missions"], schema.SOURCES):
            mission = json.loads((self.profile / filename).read_text())
            self.assertEqual(mission["allow_resources"], ["first", "second"])
            self.assertEqual(mission["files"], [name])
            self.assertEqual(mission["writable"], [name])
            self.assertEqual(
                mission["verify_files"], ["schema.py", schema.baseline(name)]
            )
            self.assertEqual(mission["verify"][-2:], [name, str(self.root / name)])
        with self.assertRaises(FileExistsError):
            schema.prepare(self.profile, self.root, ["third"])
        with self.assertRaises(ValueError):
            schema.prepare(self.profile / "open", self.root, [])

    def test_only_pure_deletions_are_findings_and_only_complete_fixes_pass(self):
        for name in schema.SOURCES:
            expected = (self.root / name).read_bytes()
            self.assertEqual(schema.check(self.profile, name, expected, expected), 0)
            lines = expected.splitlines(keepends=True)
            for idx in schema.attributes(lines):
                lines[idx] = b""
                before = b"".join(lines)
                with contextlib.redirect_stdout(io.StringIO()) as out:
                    self.assertEqual(
                        schema.check(self.profile, name, before, before), 1
                    )
                self.assertEqual(json.loads(out.getvalue())["failed"], ["schema"])
                self.assertEqual(schema.check(self.profile, name, before, expected), 0)
                with contextlib.redirect_stdout(io.StringIO()) as out:
                    self.assertEqual(
                        schema.check(self.profile, name, before, expected + b"x"), 1
                    )
                self.assertEqual(json.loads(out.getvalue())["failed"], ["scope"])
                self.assertEqual(
                    schema.check(self.profile, name, before + b"x", expected), 2
                )
                self.assertEqual(
                    schema.check(self.profile, name, before[1:], expected), 2
                )
                self.assertEqual(schema.check(self.profile, name, expected, before), 2)
        with self.assertRaises(ValueError):
            schema.check(self.profile, "other.rs", b"x", b"x")
