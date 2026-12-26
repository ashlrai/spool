"""Independent calendar and arithmetic controls for the usage edge miner."""

from datetime import datetime, timedelta
import json
from pathlib import Path
import runpy
import unittest
from unittest.mock import Mock, patch

import corpus


SCRIPT = Path(__file__).resolve().with_name("edges.py")
EDGES = runpy.run_path(str(SCRIPT))
evaluate = EDGES["evaluate"]


def clock(stamp):
    return list(stamp.timetuple()[:6])


class EdgeCases(unittest.TestCase):
    def test_contract_pins_each_source_and_starts_without_any_examples(self):
        contract = corpus.Contract(SCRIPT)
        files, covered = corpus.layout(contract, ["offline"], [])
        self.assertEqual(covered, set())
        self.assertEqual(contract.family, "usage-edges")
        self.assertEqual(len(contract.targets), 9)
        self.assertEqual(contract.targets.keys(), EDGES["ORIGINS"].keys())
        sources = {p.name: p for p in EDGES["PINS"]}
        self.assertEqual(set(sources), {"dashboard.py", "glm_usage.py", "usage.py"})
        for name, (module, line, expression) in EDGES["ORIGINS"].items():
            self.assertIn(expression, sources[module].read_text().splitlines()[line - 1])
            self.assertEqual(json.loads(files[f"case-{name}.json"]), [])
            job = json.loads(files[f"mission-{name}.json"])
            self.assertEqual(job["allow_resources"], ["offline"])
            self.assertEqual(job["files"], [f"case-{name}.json"])
            self.assertEqual(job["writable"], job["files"])
            self.assertEqual(set(job["verify_files"]), set(map(str, contract.pins)))

    def test_targets_follow_the_declared_periods_and_reject_unknown_rules(self):
        sources = {p.name: p.read_text() for p in EDGES["PINS"]}
        mine = EDGES["mine"]
        glm = sources["glm_usage.py"]
        narrow = glm.replace(', "weekly": 7 * 86400', "")
        subset, _ = mine({**sources, "glm_usage.py": narrow})
        self.assertEqual(set(EDGES["TARGETS"]) - set(subset), {"glm-weekly-last"})
        for module, old, new in (
            ("glm_usage.py", "5 * 3600", "duration()"),
            ("glm_usage.py", "milliseconds // 1000", "milliseconds // 60"),
            ("glm_usage.py", "now < seconds", "now <= seconds"),
            ("glm_usage.py", "milliseconds <= (now + DURATIONS[period]) * 1000",
             "milliseconds < (now + DURATIONS[period]) * 1000"),
            ("glm_usage.py", "now < seconds and milliseconds <= (now + DURATIONS[period]) * 1000",
             "now < seconds <= now + DURATIONS[period]"),
            ("dashboard.py", "now < end <= now + 7", "now <= end <= now + 7"),
            ("dashboard.py", "left * 10000", "left * 100"),
            ("usage.py", "reset <= 253402300799", "reset <= 253402300800"),
        ):
            with self.subTest(old=old), self.assertRaises(ValueError):
                mine({**sources, module: sources[module].replace(old, new)})

    def test_calendar_witnesses_cross_a_year_and_a_leap_day(self):
        horizon = datetime(2031, 12, 28) + timedelta(days=7)
        last = datetime(2032, 3, 1) - timedelta(seconds=1)
        self.assertEqual(evaluate(clock(horizon)[:3]), {"grok-horizon"})
        self.assertEqual(evaluate(clock(last)), {"grok-expiry"})
        self.assertEqual(evaluate(clock(datetime.max)), {"cli-ceiling"})
        for sign in (-1, 1):
            self.assertEqual(evaluate(clock(horizon + timedelta(days=sign))[:3]), set())
            self.assertEqual(evaluate(clock(last + timedelta(seconds=sign))), set())
        self.assertEqual(evaluate(clock(datetime.max - timedelta(seconds=1))), set())

    def test_only_extremal_milliseconds_prove_the_reset_edges(self):
        for period, window in (("5h", timedelta(hours=5)), ("weekly", timedelta(weeks=1))):
            seconds = int(window.total_seconds())
            minutes = seconds // 60
            for ms in (0, 1, 998, 999):
                expected = {f"glm-{period}-last"} if ms == 0 else set()
                self.assertEqual(evaluate([minutes, seconds, ms]), expected)
            self.assertEqual(evaluate([minutes, seconds - 1, 999]), set())
            self.assertEqual(evaluate([minutes, seconds + 1, 0]), set())
            self.assertEqual(evaluate([minutes, seconds, 1000]), set())
        for offset in (999, 1000, 1001):
            expected = {"glm-future"} if offset == 1000 else set()
            self.assertEqual(evaluate([5 * 60, *divmod(offset, 1000)]), expected)

    def test_integer_units_distinguish_exhaustion_from_rounding(self):
        million = 10**6
        for delta in (-1, 0, 1):
            ppm = million // 10000 + delta
            used = 100 * million - million // 100 + delta
            self.assertEqual(evaluate([ppm]), set() if delta else {"google-first"})
            self.assertEqual(evaluate(list(divmod(used, million))), set() if delta else {"percent-last"})
            for cents in (2, 11, 250, (2**31 - 1) // 10000):
                self.assertEqual(evaluate([cents * 10000, cents + delta]),
                                 set() if delta else {"credit-unit"})
        # Decreasing to an actual zero does not test positive sub-basis-point credit.
        self.assertEqual(evaluate([10000, 1]), set())

    def test_incorrect_adjacent_control_fails_even_with_a_correct_center(self):
        board = EDGES["BOARD"]
        normalize = board["normalize"]
        observed = datetime(2031, 12, 28)
        horizon = clock(observed + timedelta(weeks=1))[:3]

        def late(source, rows, zone, now, mappings):
            # Simulate a reader that accepts a reset one second too far away.
            return normalize(source, rows, zone, max(now, EDGES["NOW"]), mappings)

        with patch.dict(board, {"normalize": late}), self.assertRaises(AssertionError):
            evaluate(horizon)
        glm = EDGES["GLM"]
        readings = glm["readings"]
        def late_glm(rows, now):
            # Truncate the input before validating, recreating the old permissive ceiling.
            return readings([dict(row, nextResetTime=row["nextResetTime"] // 1000 * 1000)
                             for row in rows], now)
        with patch.dict(glm, {"readings": late_glm}):
            for minutes in (300, 10080):
                with self.assertRaises(AssertionError):
                    evaluate([minutes, minutes * 60, 0])
        broken = Mock(return_value={})
        with patch.dict(EDGES["GLM"], {"readings": broken}), self.assertRaises(AssertionError):
            evaluate(list(divmod(100 * 10**6 - 10000, 10**6)))
        broken.assert_called_once()
        with patch.dict(EDGES["USAGE"], {"normalize": broken}), self.assertRaises(AssertionError):
            evaluate(clock(datetime.max))

    def test_non_witnesses_never_call_an_adapter(self):
        with (patch.dict(EDGES["BOARD"], {}, clear=True),
              patch.dict(EDGES["GLM"], {}, clear=True),
              patch.dict(EDGES["USAGE"], {}, clear=True)):
            for value in (None, [], {}, "1", [True], [1.5], [-1], [2**31], [[]],
                          [2**31 - 1] * 3, [2**31 - 1] * 6, [1] * 17, [2031, 2, 29]):
                self.assertEqual(evaluate(value), set())
