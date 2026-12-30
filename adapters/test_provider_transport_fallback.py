"""Ask the command which way made-up jobs reach their providers."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

COMMAND = Path(__file__).resolve().with_name("provider_transport_fallback.py")
NOW = 1000


def way(kind, slots=1, **more):
    return {"kind": kind, "available": True, "free_slots": slots, **more}


def failed(kind, at=990, cooldown=60, **more):
    return way(kind, failed_at=at, cooldown_seconds=cooldown, **more)


def connection(provider, *ways, user="ann", remaining=50):
    return {"user": user, "provider": provider, "remaining": remaining, "transports": list(ways)}


def job(name, provider="claude", user="ann", **more):
    return {"id": name, "user": user, "provider": provider, **more}


class ProviderTransportFallback(unittest.TestCase):
    def invoke(self, raw):
        with tempfile.TemporaryDirectory() as folder:
            return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)],
                                  input=raw, capture_output=True, cwd=folder, timeout=10)

    def plan(self, jobs, connections, attempts=(), now=NOW):
        data = {"now": now, "jobs": jobs, "connections": connections, "attempts": list(attempts)}
        done = self.invoke(json.dumps(data).encode())
        self.assertEqual((done.returncode, done.stderr), (0, b""))
        return json.loads(done.stdout)

    def ways(self, *args, **more):
        """Which job goes where, and why the others wait."""
        found = self.plan(*args, **more)
        rows = {row["job"]: (row["provider"], row["transport"]) for row in found["assignments"]}
        rows.update({row["job"]: row["reason"] for row in found["unassigned"]})
        rows.update({row["job"]: "running" for row in found["running"]})
        return rows

    def test_a_failed_api_key_leaves_the_same_provider_its_cli(self):
        claude = connection("claude", failed("api"), way("cli"))
        codex = connection("codex", way("cli"))
        found = self.plan([job("a", fallbacks=["codex"])], [codex, claude])
        self.assertEqual(found, {"assignments": [
            {"user": "ann", "job": "a", "connection": 1, "provider": "claude", "transport": "cli"}],
            "running": [], "unassigned": []})

    def test_the_ways_are_tried_in_the_order_of_the_connection(self):
        for order in (["desktop", "web"], ["web", "desktop"]):
            with self.subTest(order=order):
                ways = [failed("cli"), {**way("messages"), "available": False}, *map(way, order)]
                self.assertEqual(self.ways([job("a")], [connection("claude", *ways)]), {"a": ("claude", order[0])})

    def test_a_way_counts_again_after_its_cooldown(self):
        claude = connection("claude", failed("cli", at=940, cooldown=60), way("web"))
        self.assertEqual(self.ways([job("a")], [claude], now=999), {"a": ("claude", "web")})
        self.assertEqual(self.ways([job("a")], [claude], now=1000), {"a": ("claude", "cli")})

    def test_a_job_with_an_active_attempt_gets_no_second_one(self):
        claude = connection("claude", way("cli", 5))
        attempts = [{"user": "ann", "job": "a", "active": True}, {"user": "ann", "job": "b", "active": False},
                    {"user": "bob", "job": "c", "active": True}]
        found = self.ways([job("a"), job("b"), job("c")], [claude], attempts)
        self.assertEqual(found, {"a": "running", "b": ("claude", "cli"), "c": ("claude", "cli")})

    def test_another_provider_only_once_no_way_to_the_first_is_left(self):
        codex = connection("codex", way("cli", 5))
        allowed = [job("a", fallbacks=["grok", "codex"])]
        gone = connection("claude", failed("cli"), {**way("web"), "available": False})
        self.assertEqual(self.ways(allowed, [gone, codex]), {"a": ("codex", "cli")})
        self.assertEqual(self.ways([job("a")], [gone, codex]), {"a": "all_unavailable"}, "it was not allowed")
        # A way that is only busy comes free. The job keeps the provider it wants.
        busy = connection("claude", failed("cli"), way("web", 0))
        self.assertEqual(self.ways(allowed, [busy, codex]), {"a": "no_free_slot"})
        # All ways to a plan that is used up lead nowhere.
        used = connection("claude", way("cli"), way("web"), remaining=0)
        self.assertEqual(self.ways(allowed, [used, codex]), {"a": ("codex", "cli")})

    def test_places_are_given_once_and_go_on_with_the_next_way(self):
        claude = connection("claude", way("cli"), way("web", 2))
        found = self.ways([job(name) for name in "abcd"], [claude])
        self.assertEqual(found, {"a": ("claude", "cli"), "b": ("claude", "web"), "c": ("claude", "web"), "d": "no_free_slot"})

    def test_nobody_uses_the_plan_of_somebody_else(self):
        bob = connection("claude", way("cli", 5), user="bob")
        self.assertEqual(self.ways([job("a"), job("b", user="bob")], [bob]), {"a": "no_connection", "b": ("claude", "cli")})

    def test_who_waits_for_a_cooldown_hears_when_it_ends(self):
        gone = connection("claude", failed("cli", at=990, cooldown=60), failed("web", at=980, cooldown=40),
                          {**failed("desktop", at=999, cooldown=2), "available": False})
        used = connection("codex", failed("cli", at=999, cooldown=2), remaining=0)
        found = self.plan([job("a", fallbacks=["codex"]), job("b", "codex")], [gone, used])
        self.assertEqual(found["unassigned"], [
            {"user": "ann", "job": "a", "reason": "all_unavailable", "retry_at": 1020},
            {"user": "ann", "job": "b", "reason": "all_unavailable"}])

    def test_malformed_input_says_so_and_prints_nothing_else(self):
        good = {"now": NOW, "jobs": [job("a")], "connections": [connection("claude", way("cli"))], "attempts": []}
        self.assertEqual(self.invoke(json.dumps(good).encode()).returncode, 0)
        cases = [b"", b"\xff", b"[]", b'{"now": NaN}', b"[" * 100_000]
        for change in (
            {"now": -1}, {"now": True}, {"jobs": None}, {"jobs": [job("a"), job("a")]}, {"jobs": [job("")]},
            {"jobs": [job("a", fallbacks="codex")]}, {"jobs": [{"id": "a", "user": "ann"}]}, {"attempts": None},
            {"attempts": [{"user": "ann", "job": "a", "active": 1}]},
            {"connections": [connection("claude", way("cli"), way("cli"))]},
            {"connections": [connection("claude", way("cli", -1))]},
            {"connections": [connection("claude", way("cli", 1.5))]},
            {"connections": [connection("claude", {**way("cli"), "available": "yes"})]},
            {"connections": [connection("claude", failed("cli", at=NOW + 1))]},
            {"connections": [connection("claude", way("cli", failed_at=1))]},
            {"connections": [connection("claude", way("cli"), remaining="all")]},
        ):
            cases.append(json.dumps({**good, **change}).encode())
        for raw in cases:
            with self.subTest(raw=raw[:120]):
                done = self.invoke(raw)
                self.assertEqual((done.returncode, done.stdout), (2, b""))
                self.assertTrue(done.stderr.startswith(b"Invalid input: "), done.stderr)
                self.assertEqual(done.stderr.count(b"\n"), 1)


if __name__ == "__main__":
    unittest.main()
