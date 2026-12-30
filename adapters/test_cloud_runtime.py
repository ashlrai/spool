"""Hosted brain runtime against a fake Cloudflare API. No network."""

import unittest
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from cloud_runtime import Refused, Runtime, required


class Fake:
    def __init__(self, clock):
        self.clock = clock
        self.containers = {}
        self.leases = {}
        self.order = []
        self.start_takes = 0

    def create(self, factory):
        self.order.append(("create", factory))
        self.containers[factory] = {"state": "stopped"}

    def start(self, factory):
        self.order.append(("start", factory))
        self.clock.now += self.start_takes
        self.containers[factory]["state"] = "running"

    def stop(self, factory):
        self.order.append(("stop", factory))
        self.containers[factory]["state"] = "stopped"

    def lease(self, factory):
        return self.leases.get(factory)

    def claim(self, factory, host, epoch):
        self.order.append(("claim", factory, host, epoch))
        held = self.leases.get(factory)
        if held and held["holder"] != host:
            raise Refused("another host holds the lease")
        self.leases[factory] = {"holder": host, "epoch": epoch}
        return self.leases[factory]


class Clock:
    def __init__(self):
        self.now = 0

    def __call__(self):
        return self.now


class CloudRuntimeTests(unittest.TestCase):
    def setUp(self):
        self.clock = Clock()
        self.api = Fake(self.clock)
        self.runtime = Runtime(self.api, self.clock)

    def test_a_claim_starts_the_container_before_the_lease(self):
        held = self.runtime.claim("factory", "standby")
        self.assertEqual(held["holder"], "standby")
        self.assertEqual([step[0] for step in self.api.order], ["create", "start", "claim"])

    def test_a_second_writer_is_refused(self):
        self.runtime.claim("factory", "standby")
        with self.assertRaises(Refused):
            self.runtime.claim("factory", "laptop")
        self.assertEqual(self.api.lease("factory")["holder"], "standby")

    def test_a_start_past_thirty_seconds_fails(self):
        self.api.start_takes = 31
        with self.assertRaises(TimeoutError):
            self.runtime.start("factory")

    def test_an_idle_container_stops_after_thirty_seconds_without_a_lease(self):
        self.runtime.start("factory")
        self.runtime.idle("factory")
        self.clock.now = 29
        self.assertFalse(self.runtime.stop_idle("factory"))
        self.clock.now = 30
        self.assertTrue(self.runtime.stop_idle("factory"))
        self.assertEqual(self.api.containers["factory"]["state"], "stopped")

    def test_a_deploy_names_each_missing_secret(self):
        with self.assertRaises(RuntimeError) as caught:
            required({})
        self.assertEqual(
            str(caught.exception),
            "missing CLOUDFLARE_API_TOKEN, CLOUDFLARE_ACCOUNT_ID, SPOOL_LEASE_TOKEN",
        )
        required({
            "CLOUDFLARE_API_TOKEN": "token",
            "CLOUDFLARE_ACCOUNT_ID": "account",
            "SPOOL_LEASE_TOKEN": "lease",
        })

    def test_a_held_lease_keeps_the_container_up(self):
        self.runtime.claim("factory", "standby")
        self.runtime.idle("factory")
        self.clock.now = 30
        self.assertFalse(self.runtime.stop_idle("factory"))
        self.assertEqual(self.api.containers["factory"]["state"], "running")


if __name__ == "__main__":
    unittest.main()
