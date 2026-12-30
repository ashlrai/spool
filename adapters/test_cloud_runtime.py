"""Offline checks for the hosted factory runtime on Cloudflare.

A fake answers both sides of the wire — the Cloudflare Containers API and
the lease worker — with the semantics cloudflare/lease-do.mjs promises:
one writer at a time, a claim that starts the container before the epoch,
and an idle stop that refuses the writer itself. No network is touched.
"""

import json
from pathlib import Path
import re
import sys
import time
import unittest
from unittest.mock import patch
from urllib.parse import urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cloud_runtime


LEASE_PATH = re.compile(r"/api/cloud/factories/([A-Za-z0-9_-]+)/(.+)")


class FakeCloudflare:
    """The Cloudflare API and the lease worker, as the contract specifies."""

    def __init__(self, now=1000):
        self.now = now
        self.calls = []
        self.apps = []
        self.leases = {}
        self.containers = {}
        self.start_replies = {}

    def lease(self, fid):
        return self.leases.setdefault(
            fid, {"holder": None, "epoch": 0, "since": 0, "until": 0})

    def __call__(self, url, method, body, token, deadline):
        parts = urlsplit(url)
        self.calls.append((method, parts.hostname, parts.path, body))
        self.assert_token(parts.hostname, token)
        if parts.hostname == "api.cloudflare.com":
            return self.application(method, parts.path, body)
        return self.worker(method, LEASE_PATH.fullmatch(parts.path), body)

    def assert_token(self, host, token):
        assert token, f"{host} was called without a bearer token"

    def application(self, method, path, body):
        require_app = path.startswith("/client/v4/accounts/acct/containers/applications")
        assert require_app, path
        if method == "GET":
            return 200, {"success": True, "errors": [], "result": list(self.apps)}
        if method == "POST":
            app = {"id": "app_%d" % len(self.apps), "name": body["name"]}
            self.apps.append(app)
            return 200, {"success": True, "errors": [], "result": app}
        raise AssertionError(f"unexpected API call {method} {path}")

    def advance(self, fid, default=None):
        replies = self.start_replies.get(fid)
        if replies:
            self.containers[fid] = replies.pop(0) if len(replies) > 1 else replies[0]
        elif default is not None:
            self.containers[fid] = default

    def worker(self, method, match, body):
        assert match, "worker path must be /api/cloud/factories/<id>/<route>"
        fid, route = match[1], match[2]
        lease = self.lease(fid)
        if method == "GET" and route == "status":
            if self.containers.get(fid) == "starting":
                self.advance(fid)
            return 200, {**lease, "container": self.containers.get(fid, "stopped")}
        assert method == "POST", route
        if route == "container/start":
            self.advance(fid, "running")
            return 200, {"state": self.containers[fid]}
        if route == "container/stop":
            if (lease["holder"] == body["host"] and lease["until"] > self.now
                    and body.get("force") is not True):
                return 409, {"error": "writer_running", "holder": body["host"],
                             "epoch": lease["epoch"]}
            self.containers[fid] = "stopped"
            return 200, {"state": "stopped"}
        if route == "claim":
            if (lease["holder"] is not None and lease["holder"] != body["host"]
                    and lease["until"] > self.now):
                return 409, {"error": "lease_held", "holder": lease["holder"],
                             "epoch": lease["epoch"]}
            if lease["holder"] != body["host"]:
                lease["epoch"] += 1
                lease["since"] = self.now
            lease["holder"] = body["host"]
            lease["until"] = self.now + body["ttl_seconds"]
            return 200, {**lease, "container": self.containers.get(fid, "stopped")}
        if route == "renew":
            if (lease["holder"] != body["host"] or lease["epoch"] != body["epoch"]
                    or lease["until"] <= self.now):
                return 409, {"error": "not_holder", "holder": lease["holder"],
                             "epoch": lease["epoch"]}
            lease["until"] = self.now + body["ttl_seconds"]
            return 200, {"holder": body["host"], "epoch": lease["epoch"],
                         "until": lease["until"]}
        if route == "release":
            if lease["holder"] != body["host"] or lease["epoch"] != body["epoch"]:
                return 409, {"error": "not_holder", "holder": lease["holder"],
                             "epoch": lease["epoch"]}
            lease["holder"], lease["until"] = None, 0
            return 200, {"released": True, "epoch": lease["epoch"]}
        raise AssertionError(f"unexpected worker call {method} {route}")

    def names(self):
        out = []
        for method, _, path, _ in self.calls:
            match = LEASE_PATH.fullmatch(path)
            out.append((method, f"{match[1]}/{match[2]}" if match else path))
        return out


class CloudRuntimeTests(unittest.TestCase):
    def setUp(self):
        self.fake = FakeCloudflare()
        self.cloud = cloud_runtime.Cloud(
            api="https://api.cloudflare.com", base="https://spoolsf.test/api/cloud",
            account="acct", token="api-token", lease="lease-token")
        patcher = patch.object(cloud_runtime, "request", self.fake)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.deadline = time.monotonic() + 30

    def factory(self, fid="fac_1", **fields):
        return {"id": fid, "entitled": True, **fields}

    def test_second_writer_is_refused(self):
        self.fake.lease("fac_1").update(holder="laptop", epoch=3, since=900, until=2000)
        with self.assertRaises(cloud_runtime.Refused):
            cloud_runtime.claim(self.cloud, "fac_1", "standby", self.deadline)
        self.assertEqual(self.fake.lease("fac_1")["holder"], "laptop")

    def test_a_claim_starts_the_container_before_it_asks_for_the_epoch(self):
        grant = cloud_runtime.claim(self.cloud, "fac_1", "standby", self.deadline)
        self.assertEqual(grant["epoch"], 1)
        names = self.fake.names()
        self.assertLess(names.index(("POST", "fac_1/container/start")),
                        names.index(("POST", "fac_1/claim")))

    def test_claim_waits_for_a_starting_container_within_the_budget(self):
        self.fake.start_replies["fac_1"] = ["starting", "running"]
        grant = cloud_runtime.claim(self.cloud, "fac_1", "standby", self.deadline)
        self.assertEqual(grant["holder"], "standby")
        self.assertIn(("GET", "fac_1/status"), self.fake.names())

    def test_a_container_that_will_not_start_spends_the_budget_and_fails(self):
        self.fake.start_replies["fac_1"] = ["starting"]
        with self.assertRaises(TimeoutError):
            cloud_runtime.claim(self.cloud, "fac_1", "standby", time.monotonic() + 0.4)
        self.assertNotIn(("POST", "fac_1/claim"), self.fake.names())

    def test_same_host_renews_its_epoch_and_a_later_host_gets_the_next(self):
        first = cloud_runtime.claim(self.cloud, "fac_1", "laptop", self.deadline)
        self.assertEqual(first["epoch"], 1)
        again = cloud_runtime.claim(self.cloud, "fac_1", "laptop", self.deadline)
        self.assertEqual(again["epoch"], 1)
        renewed = cloud_runtime.renew(self.cloud, "fac_1", "laptop", 1, self.deadline)
        self.assertEqual(renewed["epoch"], 1)
        self.fake.now += 60
        taken = cloud_runtime.claim(self.cloud, "fac_1", "standby", self.deadline)
        self.assertEqual(taken["epoch"], 2)

    def test_renew_and_release_need_the_holder_and_the_epoch(self):
        with self.assertRaises(cloud_runtime.Refused):
            cloud_runtime.renew(self.cloud, "fac_1", "standby", 1, self.deadline)
        grant = cloud_runtime.claim(self.cloud, "fac_1", "standby", self.deadline)
        with self.assertRaises(cloud_runtime.Refused):
            cloud_runtime.release(self.cloud, "fac_1", "standby", grant["epoch"] + 9,
                                  self.deadline)
        self.assertTrue(cloud_runtime.release(
            self.cloud, "fac_1", "standby", grant["epoch"], self.deadline)["released"])
        # Once released, a different host may take the next epoch.
        self.assertEqual(
            cloud_runtime.claim(self.cloud, "fac_1", "laptop", self.deadline)["epoch"], 2)

    def test_reconcile_claims_for_the_brain_when_no_host_writes(self):
        result = cloud_runtime.reconcile(self.cloud, self.factory(), "standby",
                                         now=1000, deadline=self.deadline)
        self.assertEqual(result["state"], "claimed")
        self.assertEqual(result["lease"], {"holder": "standby", "epoch": 1})
        names = self.fake.names()
        self.assertLess(names.index(("POST", "fac_1/container/start")),
                        names.index(("POST", "fac_1/claim")))

    def test_reconcile_fails_over_once_the_laptop_is_offline(self):
        self.fake.lease("fac_1").update(holder="laptop", epoch=7, since=900, until=995)
        result = cloud_runtime.reconcile(
            self.cloud, self.factory(last_beat=970), "standby", now=1000,
            deadline=self.deadline)
        self.assertEqual(result["state"], "claimed")
        self.assertEqual(result["lease"], {"holder": "standby", "epoch": 8})
        names = self.fake.names()
        self.assertLess(names.index(("POST", "fac_1/container/start")),
                        names.index(("POST", "fac_1/claim")))

    def test_reconcile_waits_while_the_holders_lease_has_time_left(self):
        self.fake.lease("fac_1").update(holder="laptop", epoch=7, since=900, until=2000)
        result = cloud_runtime.reconcile(
            self.cloud, self.factory(last_beat=900), "standby", now=1000,
            deadline=self.deadline)
        self.assertEqual(result["state"], "waiting")
        self.assertEqual(result["lease"]["holder"], "laptop")

    def test_reconcile_keeps_the_brain_running_while_it_writes(self):
        self.fake.lease("fac_1").update(holder="standby", epoch=2, since=900, until=2000)
        self.fake.containers["fac_1"] = "running"
        result = cloud_runtime.reconcile(
            self.cloud, self.factory(last_beat=999), "standby", now=1000,
            deadline=self.deadline)
        self.assertEqual(result["state"], "running")
        self.assertEqual(result["actions"], [])

    def test_reconcile_starts_a_stopped_brain_that_holds_the_lease(self):
        self.fake.lease("fac_1").update(holder="standby", epoch=2, since=900, until=2000)
        result = cloud_runtime.reconcile(
            self.cloud, self.factory(last_beat=999), "standby", now=1000,
            deadline=self.deadline)
        self.assertEqual(result["state"], "running")
        self.assertEqual(result["actions"], ["start"])

    def test_reconcile_idle_stops_while_a_healthy_laptop_writes(self):
        self.fake.lease("fac_1").update(holder="laptop", epoch=4, since=300, until=2000)
        self.fake.containers["fac_1"] = "running"
        factory = self.factory(last_beat=995)
        result = cloud_runtime.reconcile(self.cloud, factory, "standby",
                                         now=1000, deadline=self.deadline)
        self.assertEqual(result["state"], "idle_stopped")
        self.assertEqual(self.fake.containers["fac_1"], "stopped")
        # And a stopped container stays down while the laptop is healthy.
        result = cloud_runtime.reconcile(self.cloud, factory, "standby",
                                         now=1001, deadline=self.deadline)
        self.assertEqual(result["state"], "idle")
        self.assertNotIn(("POST", "fac_1/container/start"), self.fake.names())

    def test_reconcile_leaves_a_recent_holder_alone(self):
        self.fake.lease("fac_1").update(holder="laptop", epoch=4, since=990, until=2000)
        self.fake.containers["fac_1"] = "running"
        result = cloud_runtime.reconcile(
            self.cloud, self.factory(last_beat=995), "standby", now=1000,
            deadline=self.deadline)
        self.assertEqual(result["state"], "idle")
        self.assertEqual(result["actions"], [])
        self.assertEqual(self.fake.containers["fac_1"], "running")

    def test_reconcile_stops_the_container_when_the_plan_ends(self):
        # Even the writing brain stops once the factory is not entitled.
        self.fake.lease("fac_1").update(holder="standby", epoch=4, since=300, until=2000)
        self.fake.containers["fac_1"] = "running"
        result = cloud_runtime.reconcile(
            self.cloud, self.factory(entitled=False), "standby", now=1000,
            deadline=self.deadline)
        self.assertEqual(result["state"], "stopped")
        self.assertEqual(result["actions"], ["stop"])

    def test_an_idle_stop_refuses_to_stop_the_writing_brain(self):
        self.fake.lease("fac_1").update(holder="standby", epoch=2, since=900, until=2000)
        self.fake.containers["fac_1"] = "running"
        with self.assertRaises(cloud_runtime.Refused):
            cloud_runtime.stop(self.cloud, "fac_1", "standby", self.deadline)
        self.assertEqual(self.fake.containers["fac_1"], "running")

    def test_provision_creates_the_application_once(self):
        app = {"name": "spool-factory", "image": "registry/spool:1.0.0",
               "namespace_id": "ns_1"}
        for created in (True, False):
            result = cloud_runtime.provision(
                self.cloud, self.factory(application=app), self.deadline)
            self.assertEqual(result["application"]["created"], created)
            self.assertEqual(result["container"], "stopped")
        posts = [path for method, path in self.fake.names()
                 if method == "POST" and "applications" in path]
        self.assertEqual(len(posts), 1)

    def test_factory_ids_and_hosts_are_checked_before_any_call(self):
        for bad in ("", "has space", "../up", "a/b", "x" * 65):
            with self.assertRaises(ValueError):
                cloud_runtime.provision(self.cloud, {"id": bad}, self.deadline)
        with self.assertRaises(ValueError):
            cloud_runtime.claim(self.cloud, "fac_1", "", self.deadline)
        self.assertEqual(self.fake.calls, [])

    def test_malformed_replies_are_rejected(self):
        def broken(url, method, body, token, deadline):
            return 200, {"unexpected": True}
        with patch.object(cloud_runtime, "request", broken):
            with self.assertRaises(cloud_runtime.InvalidReply):
                cloud_runtime.status(self.cloud, "fac_1", self.deadline)
            with self.assertRaises(cloud_runtime.InvalidReply):
                cloud_runtime.ensure_application(
                    self.cloud, {"name": "x", "image": "i", "namespace_id": "n"},
                    self.deadline)


class RequestTests(unittest.TestCase):
    """The one seam the fake replaces, checked against a local stand-in."""

    def test_request_speaks_json_to_a_loopback_stand_in(self):
        from http.server import BaseHTTPRequestHandler, HTTPServer
        from threading import Thread

        seen = {}

        class StandIn(BaseHTTPRequestHandler):
            def do_POST(self):
                seen["path"] = self.path
                seen["auth"] = self.headers.get("Authorization")
                length = int(self.headers.get("Content-Length") or 0)
                seen["body"] = self.rfile.read(length)
                data = json.dumps({"success": True, "result": {"id": 1}}).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *args):
                pass

        server = HTTPServer(("127.0.0.1", 0), StandIn)
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            url = f"http://127.0.0.1:{server.server_port}/factories/fac_1/claim"
            status, reply = cloud_runtime.request(url, "POST", {"host": "standby"},
                                                  "tok", time.monotonic() + 5)
        finally:
            server.shutdown()
            server.server_close()
        self.assertEqual(status, 200)
        self.assertEqual(reply["result"], {"id": 1})
        self.assertEqual(seen["path"], "/factories/fac_1/claim")
        self.assertEqual(seen["auth"], "Bearer tok")
        self.assertEqual(json.loads(seen["body"]), {"host": "standby"})

    def test_plain_http_is_only_for_loopback(self):
        with self.assertRaises(cloud_runtime.InvalidReply):
            cloud_runtime.request("http://example.com/x", "GET", None, "",
                                  time.monotonic() + 5)
        for scheme in ("ftp", "file", "https://a:b@h"):
            with self.assertRaises(cloud_runtime.InvalidReply):
                cloud_runtime.request(f"{scheme}/x", "GET", None, "",
                                      time.monotonic() + 5)


class CliTests(unittest.TestCase):
    """The stdin/stdout job runner itself, against the same stand-in."""

    def serve(self, routes):
        from http.server import BaseHTTPRequestHandler, HTTPServer
        from threading import Thread

        class StandIn(BaseHTTPRequestHandler):
            def do_GET(self):
                self.reply(routes[("GET", urlsplit(self.path).path)])

            def do_POST(self):
                length = int(self.headers.get("Content-Length") or 0)
                self.rfile.read(length)
                self.reply(routes[("POST", urlsplit(self.path).path)])

            def reply(self, reply):
                status, data = reply
                raw = json.dumps(data).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def log_message(self, *args):
                pass

        server = HTTPServer(("127.0.0.1", 0), StandIn)
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return f"http://127.0.0.1:{server.server_port}"

    def job(self, raw, env):
        import subprocess
        import tempfile
        program = Path(__file__).resolve().with_name("cloud_runtime.py")
        with tempfile.TemporaryDirectory() as folder:
            return subprocess.run([sys.executable, "-I", "-S", "-B", program],
                                  cwd=folder, input=raw, capture_output=True,
                                  env={"PATH": "/usr/bin:/bin", **env}, timeout=10)

    def test_status_and_reconcile_over_the_wire(self):
        base = self.serve({
            ("GET", "/api/cloud/factories/fac_1/status"):
                (200, {"holder": None, "epoch": 0, "since": 0, "until": 0,
                       "container": "stopped"}),
            ("POST", "/api/cloud/factories/fac_1/container/start"):
                (200, {"state": "running"}),
            ("POST", "/api/cloud/factories/fac_1/claim"):
                (200, {"holder": "standby", "epoch": 1, "since": 1, "until": 30,
                       "container": "running"}),
        })
        env = {"SPOOL_LEASE_URL": base + "/api/cloud",
               "CLOUDFLARE_ACCOUNT_ID": "acct", "CLOUDFLARE_API_TOKEN": "t",
               "SPOOL_LEASE_TOKEN": "t"}
        out = self.job(b'{"action":"status","factory":{"id":"fac_1"}}', env)
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(json.loads(out.stdout)["container"], "stopped")

        out = self.job(b'{"action":"reconcile","host":"standby","now":5,'
                       b'"factory":{"id":"fac_1","entitled":true}}', env)
        self.assertEqual(out.returncode, 0, out.stderr)
        result = json.loads(out.stdout)
        self.assertEqual(result["state"], "claimed")
        self.assertEqual(result["lease"], {"holder": "standby", "epoch": 1})

    def test_invalid_input_exits_without_a_call(self):
        out = self.job(b'{"action":"fly"}', {})
        self.assertEqual(out.returncode, 2)
        self.assertIn(b"cloud runtime:", out.stderr)
        self.assertEqual(out.stdout, b"")


if __name__ == "__main__":
    unittest.main()
