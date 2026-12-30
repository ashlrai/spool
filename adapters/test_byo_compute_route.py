"""Route made-up cloud jobs through the JSON command in an empty directory."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

COMMAND = Path(__file__).resolve().with_name("byo_compute_route.py")


def job(name, **fields):
    return {"id": name, "required_os": "linux", "capabilities": ["test"],
            "estimated_units": 1, **fields}


def resource(name, kind="computer", **fields):
    return {"id": name, "owner_user_id": "u1", "kind": kind, "online": True,
            "last_heartbeat": 99, "os": "linux", "capabilities": ["build", "test"],
            "free_slots": 1, "remaining_units": 5, "resets_at": 200, **fields}


def request(resources, jobs, paid=False):
    return {"now": 100, "user_id": "u1", "allow_paid_compute": paid,
            "resources": resources, "jobs": jobs}


class ComputeRouteTests(unittest.TestCase):
    def invoke(self, raw):
        with tempfile.TemporaryDirectory() as folder:
            return subprocess.run([sys.executable, "-I", "-S", "-B", str(COMMAND)],
                                  input=raw, capture_output=True, cwd=folder, timeout=10)

    def route(self, resources, jobs, paid=False):
        result = self.invoke(json.dumps(request(resources, jobs, paid)).encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_computers_then_included_sessions_then_paid_compute(self):
        resources = [resource("host", "spool", resets_at=101),
                     resource("later", "subscription", resets_at=150),
                     resource("box"), resource("soon", "subscription", resets_at=120),
                     resource("model", "local_model", resets_at=180)]
        jobs = [job(name) for name in ("a", "b", "c", "d", "e")]
        self.assertEqual(self.route(resources, jobs, paid=True), {
            "assignments": [
                {"job": "a", "resource": "model", "billable": False},
                {"job": "b", "resource": "box", "billable": False},
                {"job": "c", "resource": "soon", "billable": False},
                {"job": "d", "resource": "later", "billable": False},
                {"job": "e", "resource": "host", "billable": True},
            ],
            "unassigned": [],
        })

    def test_hosted_worker_can_run_when_no_customer_computer_is_online(self):
        resources = [resource("off", online=False), resource("stale", last_heartbeat=39),
                     resource("host", "spool")]
        self.assertEqual(self.route(resources, [job("j")], paid=True), {
            "assignments": [{"job": "j", "resource": "host", "billable": True}],
            "unassigned": [],
        })

    def test_another_users_resources_are_never_candidates_even_with_permission(self):
        others = [resource(kind, kind, owner_user_id="u2")
                  for kind in ("computer", "subscription", "spool")]
        result = self.route(others, [job("j")], paid=True)
        self.assertEqual(result, self.route([], [job("j")], paid=True))
        self.assertEqual(result["assignments"], [])
        self.assertEqual(result["unassigned"][0]["job"], "j")
        self.assertTrue(result["unassigned"][0]["reason"])

    def test_os_and_all_capabilities_must_fit_without_paid_compute(self):
        resources = [resource("other-os", os="macos"), resource("partial", capabilities=["test"]),
                     resource("host", "spool")]
        self.assertEqual(self.route(resources, [job("j", capabilities=["build", "test"])]), {
            "assignments": [],
            "unassigned": [{"job": "j", "reason": "paid compute not allowed"}],
        })

    def test_malformed_input_reports_only_on_stderr(self):
        for raw in (b"{", b"[]", b"{}", b'{"now": 1, "now": 2}',
                    json.dumps(request([resource("r", online=1)], [job("j")])).encode(),
                    json.dumps(request([], [job("j")], paid="false")).encode()):
            with self.subTest(raw=raw):
                result = self.invoke(raw)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertTrue(result.stderr.startswith(b"Invalid input"), result.stderr)


if __name__ == "__main__":
    unittest.main()
