"""Offline checks for the tenant fair queue dispatcher."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


PROGRAM = Path(__file__).resolve().with_name("tenant_fair_queue.py")


def job(name, cost=1):
    return dict(id=name, cost=cost)


def tenant(user, jobs, entitled=True):
    return dict(user=user, entitled=entitled, jobs=list(jobs))


def command(raw):
    with tempfile.TemporaryDirectory() as folder:
        return subprocess.run([sys.executable, "-I", "-S", "-B", str(PROGRAM)],
                              cwd=folder, input=raw, capture_output=True, timeout=10)


class TenantFairQueueTests(unittest.TestCase):
    def queue(self, data):
        result = command(json.dumps(data).encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return json.loads(result.stdout)

    def test_small_tenant_gets_work_before_the_large_queue_is_done(self):
        data = dict(slots=4, tenants=[
            tenant("small", [job("s1")]),
            tenant("big", [job(f"b{i}") for i in range(9)]),
        ])
        result = self.queue(data)
        self.assertEqual([d["job"] for d in result["dispatch"]],
                         ["s1", "b0", "b1", "b2"])
        self.assertEqual(result["dispatch"][0]["tenant"], "small")

    def test_every_slot_is_filled_and_each_tenant_keeps_its_job_order(self):
        data = dict(slots=6, tenants=[
            tenant("a", [job("a1"), job("a2")]),
            tenant("b", [job("b1"), job("b2"), job("b3"), job("b4")]),
        ])
        result = self.queue(data)
        self.assertEqual([d["job"] for d in result["dispatch"]],
                         ["a1", "b1", "b2", "a2", "b3", "b4"])

    def test_fewer_jobs_than_slots_uses_only_what_exists(self):
        data = dict(slots=10, tenants=[tenant("a", [job("a1"), job("a2")])])
        result = self.queue(data)
        self.assertEqual([d["job"] for d in result["dispatch"]], ["a1", "a2"])
        self.assertEqual(result["cursor"], "a")

    def test_unentitled_tenants_get_no_dispatch_and_are_listed(self):
        data = dict(slots=5, tenants=[
            tenant("guest", [job("f1"), job("f2")], entitled=False),
            tenant("paid", [job("p1")]),
            tenant("trial", [job("t1")], entitled=False),
        ])
        result = self.queue(data)
        self.assertEqual([d["job"] for d in result["dispatch"]], ["p1"])
        self.assertEqual(result["skipped"], ["guest", "trial"])

    def test_cursor_rotates_the_starting_tenant_between_rounds(self):
        tenants = [tenant(name, [job(f"{name}{i}") for i in range(3)])
                   for name in ("a", "b", "c")]
        first = self.queue(dict(slots=2, tenants=tenants))
        self.assertEqual([d["tenant"] for d in first["dispatch"]], ["a", "b"])
        self.assertEqual(first["cursor"], "c")
        # The caller removes dispatched jobs; the next round resumes at the cursor.
        remaining = [tenant(name, [job(f"{name}{i}") for i in range(1, 3)])
                     for name in ("a", "b", "c")]
        second = self.queue(dict(slots=2, cursor=first["cursor"], tenants=remaining))
        self.assertEqual([d["tenant"] for d in second["dispatch"]], ["c", "a"])
        self.assertEqual(second["cursor"], "b")

    def test_cost_estimates_are_echoed_with_each_dispatch(self):
        data = dict(slots=2, tenants=[
            tenant("a", [job("a1", 2.5), job("a2", 3)]),
            tenant("b", [job("b1", 0)]),
        ])
        result = self.queue(data)
        self.assertEqual(result["dispatch"], [
            {"tenant": "a", "job": "a1", "cost": 2.5},
            {"tenant": "b", "job": "b1", "cost": 0},
        ])
        self.assertEqual(self.queue(data), result)

    def assert_invalid(self, raw, message="tenant fair queue"):
        result = command(raw)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertIn(message, result.stderr.decode())
        self.assertNotIn(b"Traceback", result.stderr)

    def test_malformed_input_exits_2_with_no_stdout(self):
        for raw in (b"{", b"\xff", b"[]", b"5",
                    b'{"slots":1,"slots":2,"tenants":[]}',
                    b'{"slots":NaN,"tenants":[]}',
                    b'{"slots":1}',
                    b'{"slots":-1,"tenants":[]}',
                    b'{"slots":1.5,"tenants":[]}',
                    b'{"slots":true,"tenants":[]}',
                    b'{"slots":0,"tenants":{}}'):
            with self.subTest(raw=raw):
                self.assert_invalid(raw)

    def test_duplicate_job_ids_within_a_tenant_are_rejected(self):
        data = dict(slots=1, tenants=[tenant("a", [job("x"), job("x")])])
        self.assert_invalid(json.dumps(data).encode(), "duplicate")
        other = dict(slots=1, tenants=[tenant("a", [job("x")]),
                                       tenant("b", [job("x")])])
        self.assertEqual(len(self.queue(other)["dispatch"]), 1)

    def test_malformed_tenant_records(self):
        good = tenant("a", [job("j")])
        data = dict(slots=1, tenants=[good])
        for changes in (dict(tenants=[dict(good, entitled=1)]),
                        dict(tenants=[dict(good, user=" ")]),
                        dict(tenants=[dict(good, jobs={})]),
                        dict(tenants=[dict(good, jobs=[dict(id="j")])]),
                        dict(tenants=[dict(good, jobs=[dict(id="j", cost=-1)])]),
                        dict(tenants=[dict(good, jobs=[dict(id="j", cost="1")])]),
                        dict(tenants=[good, good]),
                        dict(cursor=1), dict(cursor="missing")):
            with self.subTest(changes=changes):
                self.assert_invalid(json.dumps(dict(data, **changes)).encode())


if __name__ == "__main__":
    unittest.main()
