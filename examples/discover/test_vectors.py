import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import vectors


HERE = Path(__file__).resolve().parent
ADAPTERS = HERE.parents[1] / "adapters"
EXAMPLES = json.loads((HERE / "vectors.json").read_text())


class Vectors(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.profile = Path(tmp.name).resolve() / "suite"

    def test_all_regressions_still_pass_current_parsers(self):
        self.assertEqual(EXAMPLES.keys(), vectors.TASKS.keys())
        for name, row in EXAMPLES.items():
            with self.subTest(name=name):
                vectors.validate(name, json.dumps(row).encode(), ADAPTERS)

    def test_rejects_ambiguous_or_oversized_examples(self):
        for data in (
            b"[]",
            b"null",
            b"[true,12,1]",
            b"[1,12.0,1]",
            b"[1,12,NaN]",
            b"[1,12,1,0]",
            b"[1,12,1]" + b" " * 128,
            b"__import__('sys')",
            b"[" * 1000,
            b"[1,12,0]",
            b"[2,12,1]",
            b"\xff",
        ):
            with self.assertRaises(vectors.InvalidExample):
                vectors.validate("daily", data, ADAPTERS)
        for bad in (
            {"foreign": []},
            {"grok": "example"},
            {"glm": [False]},
            {"codex": [-1]},
        ):
            with self.assertRaises(ValueError):
                vectors.prepare(self.profile, ["cpu"], bad)
        with self.assertRaises(ValueError):
            vectors.prepare(self.profile, [])

    def test_pinned_check_discloses_only_data_and_returns_allowlisted_hints(self):
        seeds = dict(EXAMPLES, spring=[2031, 8, 30], grok=[23, 59, 999999])
        del seeds["glm"]
        vectors.prepare(self.profile, ["cpu"], seeds)
        with self.assertRaises(FileExistsError):
            vectors.prepare(self.profile, ["cpu"])
        profile = json.loads((self.profile / "profile.json").read_bytes())
        self.assertEqual(profile["budget"], 3 * len(EXAMPLES))
        self.assertEqual(profile["max_jobs"], len(EXAMPLES))
        for file in profile["missions"]:
            m = json.loads((self.profile / file).read_bytes())
            (target,) = m["files"]
            name = Path(target).stem
            self.assertEqual(m["writable"], [target])
            self.assertEqual(m["allow_resources"], ["cpu"])
            self.assertEqual(m["verify_files"], ["vectors.py", vectors.TASKS[name][0]])

            def invoke():
                return subprocess.run(
                    [sys.executable, *m["verify"][1:]],
                    cwd=self.profile,
                    capture_output=True,
                    timeout=5,
                )

            result = invoke()
            expected = {"glm": "example", "spring": "weekday", "grok": "east"}.get(name)
            if expected:
                self.assertEqual(result.returncode, 1)
                self.assertEqual(
                    json.loads(result.stdout), {"version": 1, "failed": [expected]}
                )
                self.assertIn(expected, m["verify_hints"])
                (self.profile / target).write_text(json.dumps(EXAMPLES[name]))
                result = invoke()
            self.assertEqual(
                (result.returncode, result.stdout, result.stderr), (0, b"", b"")
            )

        # A broken trusted adapter is an infrastructure failure. A worker
        # should never be asked to "repair" a passing vector to hide it.
        (self.profile / "dashboard.py").write_text('raise ValueError("broken")')
        result = subprocess.run(
            [
                sys.executable,
                "-I",
                "-S",
                self.profile / "vectors.py",
                "--check",
                "daily",
            ],
            cwd=self.profile,
            capture_output=True,
            timeout=5,
        )
        self.assertEqual((result.returncode, result.stdout), (2, b""))
