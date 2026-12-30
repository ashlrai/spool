"""Ask the command when made-up providers can be tried again."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

COMMAND = Path(__file__).resolve().with_name("provider_refusal_backoff.py")


def event(at, kind="rate_limit", **more):
    return {"at": at, "kind": kind, **more}


class ProviderRefusalBackoff(unittest.TestCase):
    def invoke(self, raw):
        with tempfile.TemporaryDirectory() as folder:
            return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)],
                                  input=raw, capture_output=True, cwd=folder, timeout=10)

    def plan(self, now, **providers):
        rows = [{"id": name, "events": events} for name, events in providers.items()]
        result = self.invoke(json.dumps({"now": now, "providers": rows}).encode())
        self.assertEqual((result.returncode, result.stderr), (0, b""))
        return json.loads(result.stdout)["providers"]

    def one(self, now, *events):
        row, = self.plan(now, a=list(events))
        self.assertEqual(row.pop("id"), "a")
        self.assertEqual(len(row), 1, row)
        return row

    def test_the_wait_doubles_with_each_refusal_in_a_row_up_to_15_minutes(self):
        waits = [30, 60, 120, 240, 480, 900, 900]
        for count, wait in enumerate(waits, 1):
            with self.subTest(count=count):
                events = [event(at) for at in range(count)]
                self.assertEqual(self.one(count, *events), {"retry_at": count - 1 + wait})
        many = [event(0)] * 5000
        self.assertEqual(self.one(1, *many), {"retry_at": 900})

    def test_a_wait_that_is_over_leaves_the_provider_ready(self):
        self.assertEqual(self.one(129, event(100)), {"retry_at": 130})
        self.assertEqual(self.one(130, event(100)), {"ready": True})
        self.assertEqual(self.one(130), {"ready": True})

    def test_a_time_that_the_provider_named_counts(self):
        self.assertEqual(self.one(100, event(100, retry_after=7)), {"retry_at": 107})
        self.assertEqual(self.one(100, event(100, retry_after=0)), {"ready": True})
        # Only the guess ends at 15 minutes. Before its own time it would refuse again.
        self.assertEqual(self.one(100, event(100, retry_after=3600)), {"retry_at": 3700})
        self.assertEqual(self.one(100, event(100, "other", retry_after=5)), {"retry_at": 105})
        # A later refusal that names none does not take it back.
        self.assertEqual(self.one(110, event(100, retry_after=600), event(110, "other")), {"retry_at": 700})
        # One that names another does.
        self.assertEqual(self.one(110, event(100, retry_after=600), event(110, retry_after=5)), {"retry_at": 115})

    def test_a_used_up_plan_waits_for_its_reset(self):
        self.assertEqual(self.one(100, event(100, "quota", resets_at=9000)), {"retry_at": 9000})
        self.assertEqual(self.one(9000, event(100, "quota", resets_at=9000)), {"ready": True})
        # When it is not known, or was known before the refusal, it is tried like any other.
        for reset in (None, 90):
            self.assertEqual(self.one(100, event(100, "quota", resets_at=reset)), {"retry_at": 130})

    def test_a_refused_sign_in_is_for_the_owner_until_a_call_works(self):
        refused = event(100, "auth")
        self.assertEqual(self.one(10**6, refused), {"needs_owner": True})
        # Another call was still on its way.
        self.assertEqual(self.one(10**6, refused, event(101)), {"needs_owner": True})
        self.assertEqual(self.one(102, refused, event(101, "success")), {"ready": True})

    def test_a_success_clears_the_wait(self):
        before = [event(100), event(101), event(102, "quota", resets_at=9000), event(103, "success")]
        self.assertEqual(self.one(104, *before), {"ready": True})
        self.assertEqual(self.one(104, *before, event(104)), {"retry_at": 134})

    def test_every_provider_gets_an_answer_of_its_own_in_the_same_order(self):
        self.assertEqual(self.plan(100, z=[event(100)], b=[], a=[event(1, "auth")]), [
            {"id": "z", "retry_at": 130},
            {"id": "b", "ready": True},
            {"id": "a", "needs_owner": True},
        ])

    def test_what_cannot_be_read_ends_with_2_and_prints_nothing(self):
        def rows(*events, name="a"):
            return {"now": 100, "providers": [{"id": name, "events": list(events)}]}

        wrong = [
            [], {}, {"now": 100}, {"now": True, "providers": []}, {"now": "100", "providers": []},
            {"now": 100, "providers": {}}, {"now": 100, "providers": ["a"]},
            {"now": 100, "providers": [{"id": "a"}]},
            {"now": 100, "providers": [{"id": "a", "events": []}] * 2},
            rows(name=" "), rows(name=7), rows("late"), rows(event(None)), rows(event(-1)),
            rows(event(1, "busy")), rows(event(1, None)), rows(event(1, ["auth"])),
            rows(event(1, retry_after=-1)), rows(event(1, retry_after="5")),
            rows(event(1, "quota", resets_at=True)),
            rows(event(2), event(1)), rows(event(101)),
        ]
        raws = [json.dumps(data).encode() for data in wrong]
        raws += [b"", b"{", b"\xff", b"[" * 100_000, b'{"now": NaN, "providers": []}', b'{"now": 1e999, "providers": []}']
        for raw in raws:
            with self.subTest(raw=raw[:120]):
                result = self.invoke(raw)
                self.assertEqual((result.returncode, result.stdout), (2, b""), result.stderr)
                self.assertRegex(result.stderr.decode(), r"\AInvalid input: .+\n\Z")


if __name__ == "__main__":
    unittest.main()
