"""Exercise the factory's parallelism decision through standard input."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("parallelism_controller.py")


def snapshot(**changes):
    data = dict(current_concurrency=4, running_jobs=4, waiting_jobs=10,
                free_memory_percent=40, min_free_memory_percent=10,
                free_disk=50, min_free_disk=5, remaining_included_usage=20,
                spend_cap_reached=False, provider_refusal=False)
    data.update(changes)
    return json.dumps(data).encode()


def command(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", PROGRAM], cwd=folder,
                              input=raw, capture_output=True, timeout=10)


class ParallelismControllerTests(unittest.TestCase):
    def assert_decision(self, count, reason, **changes):
        result = command(snapshot(**changes))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        decision = json.loads(result.stdout)
        self.assertEqual(decision, {"next_concurrency": count, "reason": reason})
        self.assertIs(type(decision["next_concurrency"]), int)

    def test_waiting_work_doubles_concurrency_without_a_fixed_ceiling(self):
        self.assert_decision(8, "waiting_jobs")
        self.assert_decision(8192, "waiting_jobs", current_concurrency=4096,
                             running_jobs=4096, waiting_jobs=5000)

    def test_start_at_one_and_bound_growth_by_running_plus_waiting(self):
        self.assert_decision(1, "waiting_jobs", current_concurrency=0, running_jobs=0)
        self.assert_decision(5, "job_limit", waiting_jobs=1)

    def test_provider_refusal_halves_and_rounds_down_to_at_least_one(self):
        self.assert_decision(3, "provider_refusal", current_concurrency=7, provider_refusal=True)
        self.assert_decision(1, "provider_refusal", current_concurrency=1, running_jobs=1,
                             provider_refusal=True)

    def test_spend_cap_stops_even_when_other_limits_apply(self):
        self.assert_decision(0, "spend_cap", spend_cap_reached=True)
        self.assert_decision(0, "spend_cap", spend_cap_reached=True, provider_refusal=True,
                             free_memory_percent=0, free_disk=0)

    def test_only_readings_below_the_supplied_minima_halve_concurrency(self):
        self.assert_decision(8, "waiting_jobs", free_memory_percent=10, free_disk=5)
        self.assert_decision(2, "low_memory", min_free_memory_percent=40.5)
        self.assert_decision(2, "low_disk", free_disk=4.5, waiting_jobs=0)

    def test_no_waiting_work_or_no_included_usage_holds_concurrency(self):
        self.assert_decision(4, "no_waiting_jobs", running_jobs=0, waiting_jobs=0)
        self.assert_decision(4, "no_included_usage", remaining_included_usage=0)
        self.assert_decision(8, "waiting_jobs", remaining_included_usage=0.5)

    def test_malformed_input_reports_an_error_without_a_decision(self):
        for raw in (b"{", b"\xff", b"[]", b"{}", b'{"spend_cap_reached":true,' + snapshot()[1:],
                    snapshot(current_concurrency=True), snapshot(running_jobs=-1),
                    snapshot(waiting_jobs=1.5), snapshot(free_memory_percent=101),
                    snapshot(min_free_disk=-1), snapshot(remaining_included_usage=float("nan")),
                    snapshot(spend_cap_reached="false"), snapshot(provider_refusal=1),
                    snapshot(spend_cap_reached=True, free_disk=None)):
            with self.subTest(raw=raw):
                result = command(raw)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"invalid input", result.stderr)
                self.assertNotIn(b"Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
