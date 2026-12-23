"""Exercise usage witnesses without provider processes, credentials or saved readings."""

from pathlib import Path
import runpy
import shutil
import tempfile
import unittest
from unittest.mock import patch


SOURCE = Path(__file__).resolve().with_name("usage_cases.py")
CASES = runpy.run_path(str(SOURCE))
evaluate = CASES["evaluate"]


class UsageCases(unittest.TestCase):
    def test_family_and_adapter_pin_follow_the_case_module(self):
        self.assertEqual(CASES["FAMILY"], "usage-consistency")
        self.assertEqual(
            set(CASES["TARGETS"]),
            {
                "codex-flags",
                "agy-collision",
                "codex-duration",
                "agy-envelope",
                "agy-disabled",
                "agy-offset",
            },
        )
        # Run from another tree to catch implicit imports from cwd or a live pool.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            module = root / "examples/discover/usage_cases.py"
            reader = root / "adapters/usage.py"
            module.parent.mkdir(parents=True)
            reader.parent.mkdir()
            shutil.copyfile(SOURCE, module)
            shutil.copyfile(SOURCE.parents[2] / "adapters/usage.py", reader)
            shutil.copyfile(SOURCE.parents[2] / "adapters/runtime.py", reader.with_name("runtime.py"))
            loaded = runpy.run_path(str(module))
            self.assertEqual(loaded["PINS"], [reader])
            self.assertEqual(loaded["evaluate"]([7 ^ 1]), {"codex-flags"})

    def test_every_access_bit_and_colliding_group_pair(self):
        for mask in range(64):
            expected = {"codex-flags"} if bin(mask ^ 7).count("1") == 1 else set()
            self.assertEqual(evaluate([mask]), expected)
        # Each pair of names shares exactly one uppercase letter.
        seen = 0
        for a in range(64):
            for b in range(64):
                actual = evaluate([a, b])
                if a != b and bin(a).count("1") == bin(b).count("1") == 2 and a & b:
                    self.assertEqual(actual, {"agy-collision"})
                    seen += 1
                else:
                    self.assertEqual(actual, set())
        self.assertEqual(seen, 120)

    def test_duration_and_envelope_boundaries(self):
        for minutes in (1, 17, 300):
            inside = minutes * 60 - 1
            self.assertEqual(evaluate([minutes, minutes * 2, inside]), {"codex-duration"})
            self.assertEqual(evaluate([minutes, minutes * 2, inside + 1]), set())
            self.assertEqual(evaluate([minutes, minutes, inside]), set())
            for week in (1, 4999):
                later = 2 * 24 * 60 + minutes
                self.assertEqual(evaluate([2 * week, week, minutes, later]), {"agy-envelope"})
                self.assertEqual(evaluate([2 * week, week, minutes, later + 1]), set())

    def test_exhaustion_is_distinct_from_truncating_a_tiny_balance(self):
        for short in (500001, 1000000):
            for weekly in (0, 1, 99, 100):
                want = {"agy-disabled"} if 0 < weekly < 100 else set()
                self.assertEqual(evaluate([short, weekly, 167, 59, 59]), want)
        self.assertEqual(evaluate([500000, 1, 120, 1, 1]), set())

    def test_reset_across_midnight_at_fractional_offsets(self):
        for hours in (1, 5, 12):
            for minutes in (15, 30, 45):
                local = divmod(1440 - hours * 60 - minutes, 60)
                for ms in (1, 999):
                    self.assertEqual(evaluate([*local, 0, ms, hours, minutes]), {"agy-offset"})
                    self.assertEqual(evaluate([*local, 1, ms, hours, minutes]), set())

    def test_invalid_data_never_reaches_a_reader(self):
        with patch.dict(CASES["READER"], {}, clear=True):
            for case in (
                None,
                {},
                "6",
                (6,),
                [],
                [False],
                [6.0],
                ["6"],
                [[6]],
                [6] * 17,
                [2**31],
                [-1],
                [7],
                [3, 3],
                [3, 5, 6],
                [1, 2, 3, 4],
                [1, 2, True, 1, 2, 3],
                [0] * 16,
                [2**31 - 1] * 6,
            ):
                self.assertEqual(evaluate(case), set())

    def test_a_broken_oracle_is_not_a_new_work_item(self):
        def reject(*_):
            raise ValueError()

        for name, response, case in (
            ("normalize", lambda *_: {}, [7 ^ 8]),
            ("normalize", reject, [7 ^ 8]),
            ("agy_inventory", lambda *_: None, [3, 5]),
            ("decode", reject, [7 ^ 8]),
        ):
            with patch.dict(CASES["READER"], {name: response}):
                with self.assertRaises(AssertionError):
                    evaluate(case)
