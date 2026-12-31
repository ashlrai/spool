#!/usr/bin/env python3
"""Keep one hosted brain for a factory, and one writer lease.

The Cloudflare calls go through the client this module is given, so a test
can stand in for Containers and the Durable Object. A claim starts the
container first, then asks for the epoch. A second writer is refused.
"""

import os

START_BUDGET = 30
IDLE_STOP = 30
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
