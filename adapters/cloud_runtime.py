#!/usr/bin/env python3
"""Keep one hosted factory brain on Cloudflare for each entitled factory.

Read one JSON job on standard input, write one JSON result on output:

    {"action": "reconcile", "host": "standby", "now": 1735689600,
     "budget_seconds": 30,
     "factory": {"id": "fac_1", "entitled": true, "last_beat": 1735689580}}

Actions: provision, status, start, stop, claim, renew, release and
reconcile. `factory` names the factory and, for provision, the
`application` object with `name`, `image` and `namespace_id`. `host` is
the hosted brain's own name; `last_beat` is the Unix second of the other
host's last heartbeat. `budget_seconds` bounds the whole action.

The Cloudflare API keeps the single `durable_object` Containers
application. The writer lease and each factory's container live behind
the lease worker, one Durable Object per factory: cloudflare/lease-do.mjs.
A claim starts the container first and grants the epoch after, so an
idle shutdown cannot race it. Seconds everywhere; docs/cloud.md is the
contract. CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID come from the
environment, SPOOL_CLOUD_URL and SPOOL_LEASE_URL say where the worker is.
"""

import http.client
import json
import os
from pathlib import Path
import re
import sys
import time
from urllib.parse import urlsplit

if not globals().get("READY"):
    import runpy
    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

OFFLINE = 25          # A beat this old lets the standby claim.
FAILOVER_BUDGET = 30  # Issue 563: last laptop beat to standby dispatch.
LEASE_TTL = OFFLINE   # A claim or renewal holds the lease this long.
POLL = 0.25
MAX_BODY = 256 * 1024
API = "https://api.cloudflare.com"
CLOUD = "https://spoolsf.com"
ID_PATTERN = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}")


class Refused(Exception):
    """The API refused: a held lease, a stopped writer, a denied token."""


class InvalidReply(Exception):
    """The request returned something outside the advertised shape."""


def require(ok):
    if not ok:
        raise InvalidReply()


def identifier(value, field):
    if not (isinstance(value, str) and ID_PATTERN.fullmatch(value)):
        raise ValueError(f"{field} must be 1-64 letters, digits, _ or -")
    return value


def hostname(value, field):
    if (not isinstance(value, str) or not value or not value.isprintable()
            or value != value.strip() or len(value) > 128):
        raise ValueError(f"{field} must be a nonempty host name")
    return value


def seconds(value, field):
    if type(value) not in (int, float) or not 0 <= value <= 2**53:
        raise ValueError(f"{field} must be a nonnegative time in seconds")
    return value


def counter(value, field):
    if type(value) is not int or value < 0:
        raise ValueError(f"{field} must be a nonnegative integer")
    return value


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("a JSON key appears more than once")
    return obj


def idle_stop_seconds(env=None):
    raw = (env or os.environ).get("SPOOL_IDLE_STOP_SECONDS")
    return counter(int(raw), "SPOOL_IDLE_STOP_SECONDS") if raw else 600


def request(url, method, body, token, deadline):
    """One JSON request. Loopback HTTP is allowed for a local stand-in."""
    parts = urlsplit(url)
    loopback = parts.hostname in ("localhost", "127.0.0.1", "::1")
    require(parts.hostname and parts.path.startswith("/")
            and not (parts.username or parts.password or parts.fragment)
            and (parts.scheme == "https" or (parts.scheme == "http" and loopback)))
    wait = deadline - time.monotonic()
    require(wait > 0)
    port = parts.port or (443 if parts.scheme == "https" else 80)
    if parts.scheme == "https":
        conn = http.client.HTTPSConnection(parts.hostname, port, context=trust(),
                                           timeout=min(30, wait))
    else:
        conn = http.client.HTTPConnection(parts.hostname, port, timeout=min(30, wait))
    raw = json.dumps(body, separators=(",", ":")).encode() if body is not None else None
    headers = {"Accept": "application/json"}
    if raw is not None:
        headers["Content-Type"] = "application/json"
    if token:
        headers["Authorization"] = "Bearer " + token
    try:
        target = parts.path + ("?" + parts.query if parts.query else "")
        conn.request(method, target, raw, headers)
        reply = conn.getresponse()
        data = read_upto(reply, MAX_BODY)
        require(len(data) <= MAX_BODY)
        status = reply.status
    finally:
        conn.close()
    if not data:
        return status, {}
    return status, decode_object(data, MAX_BODY, lambda: require(False))


class Cloud:
    """The account's Containers API plus the worker that holds the lease."""

    def __init__(self, api, base, account, token, lease):
        self.api, self.base = api.rstrip("/"), base.rstrip("/")
        self.account, self.token, self.lease = account, token, lease

    def v4(self, method, path, body=None, deadline=None):
        status, reply = request(f"{self.api}/client/v4/accounts/{self.account}{path}",
                                method, body, self.token,
                                deadline if deadline is not None else time.monotonic() + 30)
        require(isinstance(reply.get("success"), bool))
        if status >= 400 or not reply["success"]:
            errors = [e.get("message") for e in reply.get("errors") or []
                      if isinstance(e, dict)]
            message = "; ".join(filter(None, errors)) or f"HTTP {status}"
            if status < 500:
                raise Refused(message)
            raise InvalidReply(message)
        return reply["result"]

    def worker(self, method, factory, tail, body=None, deadline=None):
        status, reply = request(f"{self.base}/factories/{factory}{tail}", method, body,
                                self.lease,
                                deadline if deadline is not None else time.monotonic() + 30)
        if status == 409:
            raise Refused(reply.get("error") if isinstance(reply.get("error"), str)
                          else "refused")
        if status < 500:
            require(200 <= status < 300)
            return reply
        raise InvalidReply(f"HTTP {status} for {method} {tail}")


def settings(env=os.environ):
    base = env.get("SPOOL_LEASE_URL")
    if not base:
        base = env.get("SPOOL_CLOUD_URL", CLOUD).rstrip("/") + "/api/cloud"
    return Cloud(api=env.get("SPOOL_CLOUD_API", API), base=base,
                 account=env.get("CLOUDFLARE_ACCOUNT_ID", ""),
                 token=env.get("CLOUDFLARE_API_TOKEN", ""),
                 lease=env.get("SPOOL_LEASE_TOKEN", ""))


def ensure_application(cloud, app, deadline):
    """The one Containers application every factory's object runs under."""
    if not isinstance(app, dict):
        raise ValueError("application must be an object")
    name = identifier(app.get("name"), "application.name")
    rows = cloud.v4("GET", "/containers/applications?per_page=100", deadline=deadline)
    require(isinstance(rows, list) and len(rows) <= 1000)
    for row in rows:
        if isinstance(row, dict) and row.get("name") == name:
            return {"name": name, "id": row.get("id"), "created": False}
    body = {"name": name, "scheduling_policy": "durable_object",
            "configuration": {"image": hostname(app.get("image"), "application.image")},
            "durable_objects": {"namespace_id":
                                identifier(app.get("namespace_id"), "application.namespace_id")}}
    created = cloud.v4("POST", "/containers/applications", body, deadline=deadline)
    return {"name": name, "id": created.get("id") if isinstance(created, dict) else None,
            "created": True}


def lease_of(reply):
    require(isinstance(reply.get("epoch"), int) and reply["epoch"] >= 0
            and (reply.get("holder") is None or isinstance(reply["holder"], str))
            and all(reply.get(key) is None or type(reply[key]) in (int, float)
                    for key in ("since", "until")))
    return {"holder": reply["holder"], "epoch": reply["epoch"],
            "since": reply.get("since"), "until": reply.get("until")}


def status(cloud, fid, deadline):
    reply = cloud.worker("GET", fid, "/status", deadline=deadline)
    container = reply.get("container")
    require(container in ("running", "starting", "stopped"))
    return {**lease_of(reply), "container": container}


def start(cloud, fid, deadline):
    """Wait for the container, never past the deadline of the budget."""
    state = cloud.worker("POST", fid, "/container/start", {}, deadline=deadline).get("state")
    while state == "starting":
        wait = deadline - time.monotonic()
        if wait <= 0:
            raise TimeoutError(f"factory {fid} did not start inside its budget")
        time.sleep(min(POLL, wait))
        state = status(cloud, fid, deadline)["container"]
    require(state == "running")


def stop(cloud, fid, host, deadline, force=False):
    hostname(host, "host")
    reply = cloud.worker("POST", fid, "/container/stop",
                         {"host": host, "force": force}, deadline=deadline)
    require(reply.get("state") in ("stopping", "stopped"))
    return reply["state"]


def claim(cloud, fid, host, deadline, ttl=LEASE_TTL):
    """The container starts first; only then is the epoch granted."""
    hostname(host, "host")
    start(cloud, fid, deadline)
    reply = cloud.worker("POST", fid, "/claim",
                         {"host": host, "ttl_seconds": ttl}, deadline=deadline)
    lease = lease_of(reply)
    require(lease["holder"] == host)
    return lease


def renew(cloud, fid, host, epoch, deadline, ttl=LEASE_TTL):
    hostname(host, "host")
    reply = cloud.worker("POST", fid, "/renew",
                         {"host": host, "epoch": epoch, "ttl_seconds": ttl}, deadline=deadline)
    return lease_of(reply)


def release(cloud, fid, host, epoch, deadline):
    hostname(host, "host")
    reply = cloud.worker("POST", fid, "/release",
                         {"host": host, "epoch": epoch}, deadline=deadline)
    require(reply.get("released") is True)
    return {"released": True, "epoch": counter(reply.get("epoch"), "epoch")}


def provision(cloud, factory, deadline):
    """Ensure the application exists and the factory's object answers."""
    fid = identifier(factory.get("id"), "factory.id")
    result = {"factory": fid}
    if factory.get("application") is not None:
        result["application"] = ensure_application(cloud, factory["application"], deadline)
    # Asking for status wakes the Durable Object; the container starts at claim.
    lease = status(cloud, fid, deadline)
    return {**result, "container": lease["container"],
            "lease": {"holder": lease["holder"], "epoch": lease["epoch"]}}


def reconcile(cloud, factory, host, now, deadline):
    """One drain of the control queue for one factory."""
    fid = identifier(factory.get("id"), "factory.id")
    lease = status(cloud, fid, deadline)
    base = {"factory": fid,
            "lease": {"holder": lease["holder"], "epoch": lease["epoch"]},
            "container": lease["container"]}
    if not factory.get("entitled"):
        if lease["container"] != "stopped":
            # The plan ended: drain and stop even if the brain still writes.
            base["container"] = stop(cloud, fid, host, deadline, force=True)
            return {**base, "state": "stopped", "actions": ["stop"]}
        return {**base, "state": "stopped", "actions": []}

    holder = lease["holder"]
    if holder == host:
        actions = []
        if lease["container"] != "running":
            start(cloud, fid, deadline)
            actions.append("start")
            base["container"] = "running"
        return {**base, "state": "running", "actions": actions}

    if holder is not None:
        last_beat = factory.get("last_beat")
        quiet = OFFLINE + 1 if last_beat is None else now - seconds(last_beat, "last_beat")
        if quiet <= OFFLINE:
            # A healthy peer writes; the brain stands by, then idle-stops.
            since = lease.get("since")
            if (lease["container"] != "stopped" and type(since) in (int, float)
                    and now - since >= idle_stop_seconds()):
                try:
                    base["container"] = stop(cloud, fid, host, deadline)
                except Refused:
                    pass  # The brain claimed in between; leave it up.
                return {**base, "state": "idle_stopped", "actions": ["stop"]}
            return {**base, "state": "idle", "actions": []}
        # Offline: take over inside issue 563's 30 seconds from the last beat.
        left = FAILOVER_BUDGET - quiet
        limit = min(deadline, time.monotonic() + max(0.001, left))
    else:
        limit = deadline
    try:
        grant = claim(cloud, fid, host, limit)
    except Refused:
        # The holder's lease has not lapsed yet; the next drain tries again.
        return {**base, "state": "waiting", "actions": []}
    return {**base, "state": "claimed", "actions": ["claim"],
            "lease": {"holder": grant["holder"], "epoch": grant["epoch"]},
            "container": "running"}


def run(job):
    if not isinstance(job, dict):
        raise ValueError("expected a JSON object")
    action = job.get("action")
    cloud = settings()
    deadline = time.monotonic() + seconds(job.get("budget_seconds", FAILOVER_BUDGET),
                                          "budget_seconds")
    host = job.get("host")
    if action in ("start", "stop", "claim", "renew", "release", "reconcile"):
        host = hostname(host, "host")
    factory = job.get("factory")
    if not isinstance(factory, dict):
        raise ValueError("factory must be an object")
    fid = identifier(factory.get("id"), "factory.id")

    if action == "provision":
        return provision(cloud, factory, deadline)
    if action == "status":
        return {"factory": fid, **status(cloud, fid, deadline)}
    if action == "start":
        start(cloud, fid, deadline)
        return {"factory": fid, "container": "running"}
    if action == "stop":
        return {"factory": fid, "container": stop(cloud, fid, host, deadline)}
    if action == "claim":
        return {"factory": fid, "lease": claim(cloud, fid, host, deadline)}
    if action == "renew":
        return {"factory": fid,
                "lease": renew(cloud, fid, host, counter(job.get("epoch"), "epoch"), deadline)}
    if action == "release":
        return {"factory": fid,
                **release(cloud, fid, host, counter(job.get("epoch"), "epoch"), deadline)}
    if action == "reconcile":
        return reconcile(cloud, factory, host, seconds(job.get("now"), "now"), deadline)
    raise ValueError("action must be provision, status, start, stop, claim, "
                     "renew, release or reconcile")


def main():
    try:
        job = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                         object_pairs_hook=unique)
        result = run(job)
    except Refused as error:
        print(json.dumps({"ok": False, "refused": str(error)}, separators=(",", ":")))
        return 1
    except (ValueError, KeyError, InvalidReply, TimeoutError, RecursionError) as error:
        print(f"cloud runtime: {error}", file=sys.stderr)
        return 2
    print(json.dumps({"ok": True, **result}, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
