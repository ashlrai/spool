#!/usr/bin/env python3
"""The hosted brain. It runs while Macs are offline.

It loads the last checkpoint, takes the lease when the laptop is quiet,
starts each queued job once, and runs that job. A laptop that is still
beating keeps the lease, and this turn starts nothing.
"""

import json
import os
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

from cloud_brain import Refused, pull, run_started


class HttpLease:
    def __init__(self, url, token, factory):
        self.url = url.rstrip("/") + "/lease/" + factory
        self.token = token
        self.factory = factory

    def call(self, body):
        request = urllib.request.Request(
            self.url,
            data=json.dumps(body).encode(),
            headers={
                "authorization": "Bearer " + self.token,
                "content-type": "application/json",
                "user-agent": "spool-cloud-brain",
            },
            method="POST",
        )
        try:
            with urllib.request.urlopen(request, timeout=10) as answer:
                payload = json.loads(answer.read().decode())
                payload["ok"] = True
                return payload
        except urllib.error.HTTPError as error:
            raw = error.read().decode()
            try:
                payload = json.loads(raw or "{}")
            except json.JSONDecodeError:
                payload = {"error": "the lease did not answer with JSON"}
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

    def load_checkpoint(self):
        answer = self.call({"op": "load_checkpoint"})
        return answer.get("checkpoint")

    def save_checkpoint(self, checkpoint):
        return self.call({"op": "save_checkpoint", "checkpoint": checkpoint})


def turn(lease, factory, checkpoint, at):
    return pull(lease, factory, checkpoint, at)


def runner(env):
    receipts = Path(env.get("SPOOL_RECEIPTS") or ".")
    receipts.mkdir(parents=True, exist_ok=True)
    command = env.get("SPOOL_RUN")

    def run(job):
        if command:
            subprocess.run([command, job], check=True, timeout=120)
        (receipts / (job + ".json")).write_text(json.dumps({"job": job, "ran": True}))

    return run


def load(env, lease):
    path = env.get("SPOOL_CHECKPOINT")
    if path:
        return json.loads(open(path, encoding="utf-8").read())
    checkpoint = lease.load_checkpoint()
    if not checkpoint:
        raise SystemExit("missing SPOOL_CHECKPOINT")
    return checkpoint


def once(env):
    missing = [name for name in ("SPOOL_LEASE_URL", "SPOOL_LEASE_TOKEN", "SPOOL_FACTORY_ID") if not env.get(name)]
    if missing:
        raise SystemExit("missing " + ", ".join(missing))
    lease = HttpLease(env["SPOOL_LEASE_URL"], env["SPOOL_LEASE_TOKEN"], env["SPOOL_FACTORY_ID"])
    checkpoint = load(env, lease)
    try:
        result = turn(lease, env["SPOOL_FACTORY_ID"], checkpoint, int(time.time()))
    except Refused as error:
        return {"started": [], "ran": [], "error": str(error)}
    result["ran"] = run_started(result["started"], runner(env))
    return result


def main(env=None):
    env = os.environ if env is None else env
    result = once(env)
    print(json.dumps(result))
    if env.get("SPOOL_BRAIN_LOOP") == "1":
        while True:
            time.sleep(5)
            print(json.dumps(once(env)), flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
