#!/usr/bin/env python3
"""One turn of the hosted brain. The container runs this while Macs are offline.

It reads a checkpoint, asks the lease, and starts each queued job once.
A laptop that is still beating keeps the lease, and this turn starts nothing.
"""

import json
import os
import sys
import urllib.error
import urllib.request

from cloud_brain import Refused, pull


class HttpLease:
    def __init__(self, url, token, factory):
        self.url = url.rstrip("/") + "/lease/" + factory
        self.token = token
        self.factory = factory

    def call(self, body):
        request = urllib.request.Request(
            self.url,
            data=json.dumps(body).encode(),
            headers={"authorization": "Bearer " + self.token, "content-type": "application/json"},
            method="POST",
        )
        try:
            with urllib.request.urlopen(request, timeout=10) as answer:
                payload = json.loads(answer.read().decode())
                payload["ok"] = True
                return payload
        except urllib.error.HTTPError as error:
            payload = json.loads(error.read().decode() or "{}")
            payload["ok"] = False
            return payload

    def status(self, factory, at):
        return self.call({"op": "status", "at": at})

    def claim(self, factory, at):
        return self.call({"op": "claim", "host": "standby", "at": at})

    def dispatch(self, factory, host, epoch, job, at):
        return self.call({"op": "dispatch", "host": host, "epoch": epoch, "job": job, "at": at})

    def checkpoint(self, factory, at):
        return self.call({"op": "checkpoint", "at": at})


def turn(lease, factory, checkpoint, at):
    return pull(lease, factory, checkpoint, at)


def main(env=None):
    env = os.environ if env is None else env
    missing = [name for name in ("SPOOL_LEASE_URL", "SPOOL_LEASE_TOKEN", "SPOOL_FACTORY_ID", "SPOOL_CHECKPOINT") if not env.get(name)]
    if missing:
        raise SystemExit("missing " + ", ".join(missing))
    checkpoint = json.loads(open(env["SPOOL_CHECKPOINT"], encoding="utf-8").read())
    lease = HttpLease(env["SPOOL_LEASE_URL"], env["SPOOL_LEASE_TOKEN"], env["SPOOL_FACTORY_ID"])
    try:
        result = turn(lease, env["SPOOL_FACTORY_ID"], checkpoint, int(__import__("time").time()))
    except Refused as error:
        print(json.dumps({"started": [], "error": str(error)}))
        return 0
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
