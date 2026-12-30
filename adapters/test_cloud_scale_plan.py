"""Offline checks for the cloud session planner."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("cloud_scale_plan.py")


def session(name, state, since=None):
    return dict(id=name, state=state, idle_since=since)


def provider(name, remaining, limit, *sessions, allowed=True):
    return dict(id=name, allowed=allowed, remaining=remaining, max_sessions=limit,
                sessions=list(sessions))


def job(name, *providers):
    return dict(id=name, providers=list(providers))


def command(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", PROGRAM], cwd=folder,
                              input=raw, capture_output=True, timeout=10)


class CloudScalePlanTests(unittest.TestCase):
    def plan(self, providers, queued, now=1000):
        result = command(json.dumps(dict(now=now, providers=providers, queued=queued)).encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_reuse_across_providers_before_starting_and_stop_only_unused_idle(self):
        providers = [
            provider("a", 1, 2),
            provider("b", 4, 3, session("running", "busy"), session("pending", "starting"),
                     session("ready", "idle", 0)),
            provider("c", 1, 1, session("unused", "idle", 700)),
        ]
        queued = [job(name, "a", "b") for name in ("z", "y", "x", "w")]
        raw = json.dumps(dict(now=1000, providers=providers, queued=queued)).encode()
        result = command(raw)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertEqual(json.loads(result.stdout), {
            "assignments": [
                {"job": "z", "provider": "b", "session": "ready"},
                {"job": "y", "provider": "b", "session": "pending"},
                {"job": "x", "provider": "a", "session": None},
            ],
            "starts": [{"job": "x", "provider": "a"}],
            "stops": [{"provider": "c", "session": "unused"}],
            "unassigned": ["w"],
        })
        self.assertEqual(command(raw).stdout, result.stdout)

    def test_recompute_shares_after_reuse_and_starts_breaking_ties_by_id(self):
        providers = [provider("b", 4, 5, session("second", "idle")),
                     provider("a", 2, 5, session("first", "idle"))]
        queued = [job(str(i), "b", "a") for i in range(7)]
        result = self.plan(providers, queued)
        # After three assignments both providers have half their capacity left.
        self.assertEqual([a["provider"] for a in result["assignments"]], list("abbabb"))
        self.assertEqual([a["session"] for a in result["assignments"]],
                         ["first", "second", None, None, None, None])
        self.assertEqual([s["job"] for s in result["starts"]], ["2", "3", "4", "5"])
        self.assertEqual(result["unassigned"], ["6"])
        self.assertEqual(self.plan(providers[::-1], queued), result)

    def test_fractional_capacity_affects_priority_but_cannot_pay_for_a_partial_job(self):
        providers = [provider("a", 2, 5), provider("b", 2.5, 5)]
        queued = [job(str(i), "a", "b") for i in range(5)]
        result = self.plan(providers, queued)
        self.assertEqual([s["provider"] for s in result["starts"]], list("abba"))
        self.assertEqual(result["unassigned"], ["4"])

    def test_rounding_cannot_create_a_unit_or_shorten_the_idle_period(self):
        raw = b"""{"now":300, "providers":[
            {"id":"a", "remaining":0.99999999999999999999, "max_sessions":1, "allowed":true,
             "sessions":[{"id":"s", "state":"idle", "idle_since":1e-500}]}],
            "queued":[{"id":"j", "providers":["a"]}]}"""
        result = command(raw)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), {
            "assignments": [], "starts": [], "stops": [], "unassigned": ["j"],
        })

    def test_busy_and_existing_sessions_count_towards_the_limit(self):
        providers = [provider("a", 10, 4, session("busy", "busy"), session("idle", "idle"),
                              session("new", "starting")), provider("b", 10, 0)]
        queued = [job(str(i), "b", "a") for i in range(4)]
        result = self.plan(providers, queued)
        self.assertEqual([a["session"] for a in result["assignments"]], ["idle", "new", None])
        self.assertEqual(result["starts"], [{"job": "2", "provider": "a"}])
        self.assertEqual(result["unassigned"], ["3"])

    def test_no_reuse_or_start_without_permission_eligibility_and_a_whole_unit(self):
        providers = [
            provider("a", 5, 2, session("off", "idle", 0), allowed=False),
            provider("b", None, 2, session("unknown", "starting")),
            provider("c", 0, 2, session("empty", "idle")),
            provider("d", 0.5, 2),
            provider("e", 1, 3, session("one", "idle"), session("two", "starting")),
        ]
        queued = [job("none"), job("blocked", "a", "b", "c", "d", "missing"),
                  job("first", "e"), job("last", "e")]
        self.assertEqual(self.plan(providers, queued), {
            "assignments": [{"job": "first", "provider": "e", "session": "one"}],
            "starts": [],
            "stops": [{"provider": "a", "session": "off"}],
            "unassigned": ["none", "blocked", "last"],
        })

    def test_only_known_idle_times_at_least_five_minutes_old_qualify(self):
        providers = [provider("a", 5, 7, session("old", "idle", 0), session("due", "idle", 700),
                              session("recent", "idle", 700.1), session("unknown", "idle"),
                              session("future", "idle", 1100), session("busy", "busy", 0),
                              session("pending", "starting", 0))]
        self.assertEqual(self.plan(providers, []), {
            "assignments": [], "starts": [], "unassigned": [],
            "stops": [{"provider": "a", "session": "due"}, {"provider": "a", "session": "old"}],
        })

    def test_empty_inventory_leaves_jobs_waiting(self):
        self.assertEqual(self.plan([], [job("one", "a")], now=0), {
            "assignments": [], "starts": [], "stops": [], "unassigned": ["one"],
        })

    def assert_invalid(self, raw, message):
        result = command(raw)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertIn(message, result.stderr.decode())
        self.assertNotIn(b"Traceback", result.stderr)

    def test_invalid_json_and_nonfinite_numbers(self):
        for raw in (b"{", b"\xff", b'{"now":0,"now":1,"providers":[],"queued":[]}',
                    b'{"now":NaN,"providers":[],"queued":[]}',
                    b'{"now":Infinity,"providers":[],"queued":[]}',
                    b'{"now":1e500,"providers":[],"queued":[]}'):
            with self.subTest(raw=raw):
                self.assert_invalid(raw, "invalid input")

    def test_malformed_records_give_a_field_error_without_a_partial_plan(self):
        p = provider("a", 3, 3)
        s = session("s", "idle")
        first = job("first", "a")
        data = dict(now=1000, providers=[p], queued=[first])
        for field, changes in (
            ("now", dict(now=True)),
            ("providers", dict(providers={})),
            ("providers", dict(providers=[p, p])),
            ("queued", dict(queued=None)),
            ("queued", dict(queued=[first, first])),
            ("queued", dict(queued=[first, job(" ", "a")])),
            ("providers", dict(queued=[first, job("last", None)])),
            ("providers", dict(queued=[first, dict(id="last", providers="a")])),
        ):
            with self.subTest(changes=changes):
                self.assert_invalid(json.dumps(dict(data, **changes)).encode(), field)
        for field, changes in (
            ("allowed", dict(allowed=1)),
            ("max_sessions", dict(max_sessions=True)),
            ("max_sessions", dict(max_sessions=-1)),
            ("remaining", dict(remaining=-1)),
            ("remaining", dict(remaining="1")),
            ("sessions", dict(sessions=[s, s])),
            ("state", dict(sessions=[dict(s, state="other")])),
            ("idle_since", dict(sessions=[dict(s, idle_since=False)])),
            ("idle_since", dict(sessions=[dict(id="s", state="busy")])),
        ):
            with self.subTest(changes=changes):
                bad = dict(data, providers=[dict(p, **changes)])
                self.assert_invalid(json.dumps(bad).encode(), field)


if __name__ == "__main__":
    unittest.main()
