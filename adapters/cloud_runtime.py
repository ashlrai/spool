#!/usr/bin/env python3
"""Keep one hosted brain for a factory, and one writer lease.

The Cloudflare calls go through the client this module is given, so a test
can stand in for Containers and the Durable Object. A claim starts the
container first, then asks for the epoch. A second writer is refused.
"""

import math
import os
import re

START_BUDGET = 30
IDLE_STOP = 30
READINESS_AGE = 15  # Same fresh heartbeat window as failover_readiness_report.
NEEDED = ("CLOUDFLARE_API_TOKEN", "CLOUDFLARE_ACCOUNT_ID", "SPOOL_LEASE_TOKEN")


def required(env=None):
    """Name every missing deploy secret. The values themselves are not returned."""
    env = os.environ if env is None else env
    missing = [name for name in NEEDED if not env.get(name)]
    if missing:
        raise RuntimeError("missing " + ", ".join(missing))


class Refused(Exception):
    """A second writer, or a claim that did not start the container first."""


class Runtime:
    def __init__(self, api, clock):
        self.api = api
        self.clock = clock
        self.idle_since = {}

    def ensure(self, factory):
        if factory not in self.api.containers:
            self.api.create(factory)
        return self.api.containers[factory]

    def start(self, factory):
        box = self.ensure(factory)
        if box["state"] != "running":
            began = self.clock()
            self.api.start(factory)
            if self.clock() - began > START_BUDGET:
                raise TimeoutError("the container did not start inside 30 seconds")
        self.idle_since.pop(factory, None)
        return self.api.containers[factory]

    def claim(self, factory, host):
        self.start(factory)
        held = self.api.lease(factory)
        if held and held["holder"] != host:
            raise Refused("another host holds the lease")
        epoch = (held["epoch"] if held else 0) + (0 if held and held["holder"] == host else 1)
        return self.api.claim(factory, host, epoch)

    def readiness(self, factory, *, expected_scope=None, expected_image=None):
        """Read-only evidence, never a lease, spending or scheduling decision.

        The caller must supply the opaque tenant scope and image digest from
        previously verified factory ownership and the pinned deployment, not
        from the receipt. The injected client must supply an authenticated
        container health observation (not start acknowledgement, cached
        config or caller claims). The current lease epoch comes from the
        existing lease reader. No production client is wired here yet.
        """
        def held(reason):
            return {"ready": False, "reason": reason}

        def digest(value):
            return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value) is not None

        def epoch(value):
            return type(value) is int and 1 <= value <= 2**53 - 1

        if not isinstance(factory, str) or not factory or not digest(expected_scope) or not digest(expected_image):
            return held("authority_unknown")
        try:
            lease = self.api.lease(factory)
            box = self.api.containers.get(factory)
            now = self.clock()
        except Exception:
            return held("observation_unavailable")
        if (not isinstance(lease, dict) or not epoch(lease.get("epoch")) or
                not isinstance(lease.get("holder"), str) or not lease["holder"]):
            return held("lease_unknown")
        if not isinstance(box, dict) or box.get("state") != "running":
            return held("service_not_running")
        receipt = box.get("readiness")
        fields = {"version", "factory", "tenant_scope", "lease_epoch", "image_sha256", "observed_at", "service_healthy"}
        if not isinstance(receipt, dict):
            return held("receipt_missing")
        if receipt.keys() != fields or type(receipt["version"]) is not int or receipt["version"] != 1:
            return held("receipt_invalid")
        if not epoch(receipt["lease_epoch"]) or not digest(receipt["tenant_scope"]) or not digest(receipt["image_sha256"]):
            return held("receipt_invalid")
        if (receipt["factory"] != factory or receipt["tenant_scope"] != expected_scope or
                receipt["lease_epoch"] != lease["epoch"] or receipt["image_sha256"] != expected_image):
            return held("receipt_mismatch")
        at = receipt["observed_at"]
        if (type(now) not in (int, float) or not 0 <= now <= 2**53 - 1 or not math.isfinite(now) or
                type(at) is not int or not 0 <= at <= now or now - at > READINESS_AGE):
            return held("receipt_not_fresh")
        if receipt["service_healthy"] is not True:
            return held("service_unconfirmed")
        return {"ready": True, "reason": "observed"}

    def idle(self, factory):
        self.idle_since.setdefault(factory, self.clock())

    def stop_idle(self, factory):
        since = self.idle_since.get(factory)
        if since is None or self.clock() - since < IDLE_STOP:
            return False
        if self.api.lease(factory):
            return False
        self.api.stop(factory)
        self.idle_since.pop(factory, None)
        return True
