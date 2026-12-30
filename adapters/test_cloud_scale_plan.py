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


if __name__ == "__main__":
    unittest.main()
