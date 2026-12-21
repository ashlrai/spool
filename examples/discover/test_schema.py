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

    def test_requires_reviewed_fields_and_limits_disclosure(self):
        mission = json.loads((self.profile / "mission.json").read_text())
        self.assertEqual(mission["allow_resources"], ["first", "second"])
        self.assertEqual(mission["files"], ["src/spec.rs", "src/lab.rs"])
        self.assertEqual(
            set(mission["verify_files"]), {"schema.py", "spec.baseline", "lab.baseline"}
        )
        with self.assertRaises(FileExistsError):
            schema.prepare(self.profile, self.root, ["third"])

    def test_only_pure_deletions_are_findings_and_only_complete_fixes_pass(self):
        for name in schema.FIELDS:
            expected = (self.root / name).read_bytes()
            self.assertEqual(schema.check(self.profile, name, expected, expected), 0)
            before = expected
            for field, attribute in schema.declarations(name):
                before = before.replace(attribute + field, field)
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
                self.assertEqual(schema.check(self.profile, name, expected, before), 2)
                with self.assertRaises(ValueError):
                    schema.restore(name, expected + field)
