"""What `tests/rust.py build` asks Cargo for, with a stand-in for Cargo."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parent / "rust.py"
CARGO = """#!/bin/sh
echo "$*" >> calls
case "$1" in test) echo '{"reason":"compiler-artifact","target":{"name":"spool"},"profile":{"test":true},"executable":"/x"}';; esac
"""


@unittest.skipIf(os.name == "nt", "the stand-in is a shell script")
class BuildTests(unittest.TestCase):
    def built(self, *checks, cores=None, only=()):
        with tempfile.TemporaryDirectory() as folder:
            here = Path(folder)
            (here / "cargo").write_text(CARGO, encoding="utf-8")
            (here / "cargo").chmod(0o700)
            env = {"PATH": f"{here}:{os.environ['PATH']}", "SPOOL_CHECK_IDS": ",".join(checks)}
            if cores is not None:
                env["SPOOL_CORES"] = cores
            subprocess.run([sys.executable, "-B", str(SCRIPT), "build", *only], cwd=here, env=env, check=True)
            tests = json.loads((here / "target/tests.json").read_text(encoding="utf-8"))
            return (here / "calls").read_text(encoding="utf-8").splitlines(), sorted(tests)

    def test_the_program_is_there_for_whoever_starts_it(self):
        program = "build --bin spool --locked"
        unit = "test --no-run --bin spool --locked --message-format json-render-diagnostics"
        # A request that adds one script runs these two on one computer, and no test of the engine.
        self.assertEqual(self.built("unit", "docs"), ([program, unit], ["spool"]))
        self.assertEqual(self.built("docs"), ([program], []))
        # Cargo builds it for a test in `tests/` anyway, and the unit tests do not start it.
        self.assertEqual(self.built("unit"), ([unit], ["spool"]))
        calls, _ = self.built("docs", "engine/left")
        self.assertEqual(calls, ["test --no-run --test left --locked --message-format json-render-diagnostics"])

    def test_cargo_respects_the_cores_given_to_the_build(self):
        program = "build --bin spool --locked"
        unit = "test --no-run --bin spool --locked --message-format json-render-diagnostics"
        engine = "test --no-run --test left --locked --message-format json-render-diagnostics"
        all_tests = "build --bins --tests --locked --message-format json-render-diagnostics"
        for checks, only, expected in [
            (("unit", "docs"), (), [program, unit]),
            (("docs",), (), [program]),
            (("unit",), (), [unit]),
            (("docs", "engine/left"), (), [engine]),
            ((), (), [all_tests]),
            ((), ("--test", "left"), [engine]),
        ]:
            with self.subTest(checks=checks, only=only):
                for cores, normalized in (("2", "2"), ("1", "1"), (" 2 ", "2")):
                    calls, _ = self.built(*checks, cores=cores, only=only)
                    self.assertEqual(calls, [call + " --jobs " + normalized for call in expected])
                for cores in (None, "", "0", "-2", "unknown", "1_0", "２"):
                    calls, _ = self.built(*checks, cores=cores, only=only)
                    self.assertEqual(calls, expected)


if __name__ == "__main__":
    unittest.main()
