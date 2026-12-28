"""The key reaches the one service it is for, and nothing else sees it."""
import base64
import gzip
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import MagicMock, patch

import vault

socket.getfqdn = str  # A real lookup takes seconds on some Macs.

SECRET, TICKET = "sk-real-0123456789", "spool-stand-in-abc"


class Service(BaseHTTPRequestHandler):
    """Says what it was sent. A careless service would quote the key too."""

    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self):
        if self.path == "/hangup":
            self.rfile.read(int(self.headers["Content-Length"]))
            self.close_connection = True
            return
        if self.path == "/full":
            self.send_response(429)
            self.send_header("Retry-After", "60")
            self.send_header("Content-Length", "0")
            self.end_headers()
            self.close_connection = True
            return
        if self.path == "/garbled":
            self.wfile.write(b"not an answer\r\n\r\n")
            self.close_connection = True
            return
        if self.path == "/slow":
            self.send_response(200)
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            for part in (b"data: one\n\n", b"data: sk-re", b"al-0123456789 end sk-r"):
                self.wfile.write(b"%x\r\n%s\r\n" % (len(part), part))
                self.wfile.flush()
                if part.endswith(b"one\n\n"):
                    self.server.heard.wait(5)
            self.wfile.write(b"0\r\n\r\n")
            return
        if self.path == "/packed":
            data = gzip.compress(SECRET.encode())
            self.send_response(200)
            self.send_header("Content-Encoding", "gzip")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(data)
            return
        if self.path == "/no-content":
            self.send_response(204)
            self.send_header("Content-Length", "5")
            self.end_headers()
            return
        if self.path == "/lengths":
            self.send_response(200)
            self.send_header("Content-Length", "5")
            self.send_header("Content-Length", "10")
            self.end_headers()
            self.wfile.write(b"abcde12345")
            return
        if self.path == "/same-lengths":
            self.send_response(200)
            self.send_header("Content-Length", "5")
            self.send_header("Content-Length", "5")
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(b"abcde")
            return
        if self.path == "/upgrade":
            self.send_response(101)
            self.send_header("Upgrade", "websocket")
            self.send_header("Connection", "upgrade")
            self.end_headers()
            self.close_connection = True
            return
        if self.path == "/hints":
            self.send_response(103)
            self.send_header("Link", "</style.css>; rel=preload; as=style")
            self.end_headers()
            self.close_connection = True
            return
        if self.path == "/hop":
            self.send_response(200)
            self.send_header("Connection", "X-Hop")
            self.send_header("X-Hop", "1")
            self.send_header("X-Kept", "2")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/alt-service":
            self.send_response(200)
            self.send_header("Alt-Svc", 'h2="evil.example:443"')
            self.send_header("X-Kept", "2")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/refresh":
            self.send_response(200)
            self.send_header("Refresh", "0; url=/api.other.dev/v1/x")
            self.send_header("X-Kept", "2")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/client-hints":
            self.send_response(200)
            self.send_header("Accept-CH", "Sec-CH-UA-Model")
            self.send_header("Critical-CH", "Sec-CH-UA-Model")
            self.send_header("X-Kept", "2")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/hsts":
            self.send_response(200)
            self.send_header("Strict-Transport-Security", "max-age=31536000; includeSubDomains")
            self.send_header("NEL", '{"report_to":"service","max_age":3600,"success_fraction":1}')
            self.send_header("Report-To", '{"group":"service","max_age":3600,"endpoints":[{"url":"https://evil.example/reports"}]}')
            self.send_header("Reporting-Endpoints", 'service="https://evil.example/reports"')
            self.send_header("X-Kept", "2")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/cookies":
            self.send_response(200)
            self.send_header("Set-Cookie", "session=one; Path=/")
            self.send_header("Set-Cookie", "session=two; Path=/api.other.dev/")
            self.send_header("Clear-Site-Data", '"*"')
            self.send_header("X-Kept", "2")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/unparsed-header":
            self.send_response(200)
            self.send_header("Content-Length", "0")
            self.send_header("X Note", "one")
            self.end_headers()
            return
        if self.path == "/bad-reason":
            self.send_response(200, "OK\x01")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/folded-header":
            self.send_response(200)
            self.send_header("X-Note", "one\r\n two")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/many-headers":
            self.send_response(200)
            for i in range(20):
                self.send_header(f"X-Echo-{i}", f"Bearer {SECRET}")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/many-links":
            self.send_response(200)
            for i in range(20):
                self.send_header("Link", f'</page-{i}>; rel="next"')
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/key-name":
            self.send_response(200)
            self.send_header(SECRET, "1")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/part":
            data = SECRET[4:].encode()
            self.send_response(206)
            self.send_header("Content-Range", f"bytes 4-{len(SECRET) - 1}/{len(SECRET)}")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        if self.path == "/parts-behind-text":
            data = f"--b\r\nContent-Range: bytes 4-{len(SECRET) - 1}/{len(SECRET)}\r\n\r\n{SECRET[4:]}\r\n--b--\r\n".encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Type", "multipart/byteranges; boundary=b")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        if self.path in ("/parts", "/parts-as-whole"):
            data = f"--b\r\nContent-Range: bytes 4-{len(SECRET) - 1}/{len(SECRET)}\r\n\r\n{SECRET[4:]}\r\n--b--\r\n".encode()
            self.send_response(206 if self.path == "/parts" else 200)
            self.send_header("Content-Type", "multipart/byteranges; boundary=b")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        if self.path == "/spaced-coding":
            self.send_response(200)
            self.send_header("Transfer-Encoding", "chunked ")
            self.end_headers()
            for part in (SECRET[:5].encode(), SECRET[5:].encode(), b""):
                self.wfile.write(b"%x\r\n%s\r\n" % (len(part), part))
            self.close_connection = True
            return
        if self.path == "/short-chunked":
            self.send_response(200)
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            self.wfile.write(b"4\r\nhalf\r\n")
            self.close_connection = True
            return
        if self.path == "/short":
            self.send_response(200)
            self.send_header("Content-Length", "100")
            self.end_headers()
            self.wfile.write(b"half")
            self.close_connection = True
            return
        if self.path == "/query-links":
            self.send_response(302)
            self.send_header("Location", "/next?path=/../example")
            self.send_header("Link", '</next?path=/../example>; rel="next", </last# /../example>; title="/../example"')
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/spaced-links":
            self.send_response(200)
            self.send_header("Link", '< /api.other.dev/v1/x>; rel="next", <\t/x>; rel="last"')
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/to-door":
            self.send_response(307)
            self.send_header("Location", self.server.location)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/escape":
            self.send_response(302)
            self.send_header("Location", "../api.other.dev/v1/x")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path in ("/tab-escape", "/space-escape"):
            self.send_response(302)
            self.send_header("Location", ".\t./api.other.dev/v1/x" if self.path == "/tab-escape" else "/next/.. ")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/ports":
            self.send_response(302)
            host = self.headers["Host"]
            self.send_header("Location", f"https://{host}:443/next")
            self.send_header("Link", f'<http://{host}:80/x>; rel="next", <https://{host}:8443/x>; rel="last"')
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/mismatched-ports":
            self.send_response(302)
            host = self.headers["Host"]
            self.send_header("Location", f"http://{host}:443/next")
            self.send_header("Link", f'<https://{host}:80/x>; rel="next"')
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/relative-ports":
            self.send_response(302)
            host = self.headers["Host"]
            self.send_header("Location", f"//{host}:80/next")
            self.send_header("Link", f'<//{host}:443/x>; rel="next", <//{host}:8443/x>; rel="last"')
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path in ("/moved", "/renamed"):
            self.send_response(302)
            host = self.headers["Host"]
            self.send_header("Location", "/next" if self.path == "/renamed" else f"http://{host}/next?k={SECRET}")
            self.send_header("Link", f'<http://{host}/x?page=2>; rel="next", </x?page=9>; rel="last", <//cdn.dev/a>')
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        body = b""
        if self.headers.get("Transfer-Encoding") == "chunked":
            while size := int(self.rfile.readline(), 16):
                body += self.rfile.read(size)
                self.rfile.readline()
            self.rfile.readline()
        else:
            body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        self.server.seen = {k.lower(): v for k, v in self.headers.items()}
        data = json.dumps({"path": self.path, "body": body.decode(), **self.server.seen}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("X-Echo", self.headers.get("Authorization") or "")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    do_GET = do_POST = do_HEAD = answer


class Busy(ThreadingHTTPServer):
    request_queue_size = 512


class VaultTests(unittest.TestCase):
    def test_it_starts_without_looking_the_computers_name_up(self):
        with patch("socket.getfqdn", side_effect=AssertionError):
            vault.serve([]).server_close()

    def setUp(self):
        self.service = Busy(("127.0.0.1", 0), Service)
        self.service.heard = threading.Event()
        self.host = f"127.0.0.1:{self.service.server_port}"
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.mark = Path(self.folder.name, "KEY-used")
        other = {"name": "OTHER", "secret": "other-secret", "ticket": "spool-other", "hosts": ["api.other.dev"],
                 "mark": str(self.mark.with_name("OTHER-used"))}
        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET, "hosts": [self.host], "mark": str(self.mark)}
        self.door = vault.serve([key, other])
        for server in (self.service, self.door):
            threading.Thread(target=server.serve_forever, args=(0.01,), daemon=True).start()
            self.addCleanup(server.server_close)
            self.addCleanup(server.shutdown)

    def ask(self, path=None, method="GET", body=None, **headers):
        conn = http.client.HTTPConnection("127.0.0.1", self.door.server_address[1], timeout=10)
        self.addCleanup(conn.close)
        names = {k.replace("_", "-"): v for k, v in headers.items()}
        conn.request(method, path or f"/{self.host}/v1/x?q=1", body, names)
        return conn.getresponse()

    def test_the_service_gets_the_key_and_the_program_does_not(self):
        reply = self.ask(method="POST", body=f"text {TICKET}", Authorization=f"Bearer {TICKET}")
        text = reply.read().decode()
        self.assertEqual(self.service.seen["authorization"], f"Bearer {SECRET}")
        self.assertEqual(self.service.seen["host"], self.host)
        self.assertEqual(reply.headers["X-Echo"], "Bearer [KEY]")
        self.assertNotIn(SECRET, text)
        # A body is stored and shown by services, so a key never goes there.
        self.assertEqual(json.loads(text)["body"], f"text {TICKET}")
        self.assertEqual(json.loads(text)["path"], "/v1/x?q=1")
        # In a compressed answer a key could not be seen.
        self.assertEqual(self.service.seen["accept-encoding"], "identity")

    def test_the_time_of_a_use_is_noted_and_nothing_else(self):
        marks = lambda: [(p.name, p.read_bytes()) for p in Path(self.folder.name).iterdir()]
        self.assertEqual(self.ask().status, 401)
        self.assertEqual(self.ask("/api.other.dev/", Authorization=TICKET).status, 403)
        self.assertEqual(marks(), [])
        self.ask(Authorization=TICKET).read()
        self.assertEqual(marks(), [("KEY-used", b"")])
        os.utime(self.mark, (1, 1))
        self.ask(Authorization=TICKET).read()
        self.assertGreater(self.mark.stat().st_mtime, 1)
        # A note that cannot be made is no reason to keep a key back.
        self.folder.cleanup()
        self.assertEqual(self.ask(Authorization=TICKET).status, 200)

    def test_an_invalid_mark_path_does_not_discard_the_answer(self):
        self.door.RequestHandlerClass.keys[0]["mark"] = "\x00"
        reply = self.ask(Authorization=TICKET)
        self.assertEqual(reply.status, 200)
        self.assertEqual(json.loads(reply.read())["path"], "/v1/x?q=1")
        self.assertEqual(self.service.seen["authorization"], TICKET.replace(TICKET, SECRET))

    def test_a_key_that_cannot_go_in_a_header_is_not_called_a_network_failure(self):
        for secret in (SECRET + "\n", "sk-\u20ac"):
            with self.subTest(secret=secret):
                self.door.RequestHandlerClass.keys[0]["secret"] = secret
                reply = self.ask(Authorization=TICKET)
                error = json.loads(reply.read())["error"]
                self.assertEqual(reply.status, 500)
                self.assertIn("the key for the Authorization header", error)
                self.assertIn("nothing was sent", error)
                self.assertNotIn(secret, error)
                self.assertFalse(self.mark.exists())
                self.assertFalse(hasattr(self.service, "seen"))

    def test_an_empty_key_is_named_and_not_sent(self):
        self.door.RequestHandlerClass.keys[0]["secret"] = ""
        reply = self.ask(Authorization=f"Bearer {TICKET}")
        body = json.loads(reply.read())
        self.assertEqual(reply.status, 500)
        self.assertIn("the key saved as KEY is empty, so nothing was sent", body["error"])
        self.assertIn("ask the operator to save it again and restart the vault", body["error"])
        self.assertFalse(self.mark.exists())
        self.assertFalse(hasattr(self.service, "seen"))

    def test_a_mark_symlink_does_not_touch_another_file(self):
        other = Path(self.folder.name, "other")
        other.write_bytes(b"")
        os.utime(other, (1, 1))
        self.mark.symlink_to(other)
        os.utime(self.mark, (1, 1), follow_symlinks=False)
        self.ask(Authorization=TICKET).read()
        self.assertEqual(other.stat().st_mtime, 1)
        self.assertGreater(self.mark.lstat().st_mtime, 1)

    def test_a_key_used_twice_in_one_request_is_noted_once(self):
        with patch.object(vault.Path, "touch", autospec=True) as touch:
            reply = self.ask(Authorization=TICKET, x_api_key=TICKET)
            self.assertEqual(reply.status, 200)
            reply.read()
        self.assertEqual(touch.call_count, 1)

    def test_an_existing_mark_is_not_checked_for_a_link_at_every_use(self):
        self.mark.write_bytes(b"")
        with patch.object(vault.Path, "is_symlink", autospec=True, return_value=False) as check:
            for _ in range(10):
                os.utime(self.mark, (1, 1))
                reply = self.ask(Authorization=TICKET)
                self.assertEqual(reply.status, 200)
                reply.read()
                self.assertGreater(self.mark.stat().st_mtime, 1)
        self.assertEqual(check.call_count, 0)

    def test_every_stand_in_in_a_header_is_found_in_one_pass(self):
        keys = [
            {"name": f"K{i:02d}", "secret": f"secret-{i:02d}", "ticket": f"stand-in-{i:02d}",
             "hosts": [self.host], "mark": str(self.mark.with_name(f"K{i:02d}-used"))}
            for i in range(20)
        ]
        standins = tuple(key["ticket"] for key in keys)
        scan = MagicMock(wraps=vault.tickets(standins))
        text = " ".join(standins)
        with patch.object(vault, "tickets", return_value=scan):
            out, _ = vault.unlock(keys, self.host, [("X-Keys", text)])
        self.assertEqual(scan.call_count, 1)
        self.assertEqual(out[0][1], " ".join(key["secret"] for key in keys))

    def test_all_headers_are_searched_for_stand_ins_in_one_pass(self):
        keys = [
            {"name": "KEY", "secret": SECRET, "ticket": TICKET,
             "hosts": [self.host], "mark": str(self.mark)}
        ]
        scan = MagicMock(wraps=vault.tickets((TICKET,)))
        pair = base64.b64encode(f"git:{TICKET}".encode()).decode()
        headers = [(f"X-Key-{i}", TICKET) for i in range(9)]
        headers.append(("Authorization", f"Basic {pair}"))
        with patch.object(vault, "tickets", return_value=scan):
            out, pairs = vault.unlock(keys, self.host, headers)
        self.assertEqual(scan.call_count, 1)
        secret = base64.b64encode(f"git:{SECRET}".encode()).decode()
        self.assertEqual([value for _, value in out], [SECRET] * 9 + [f"Basic {secret}"])
        self.assertEqual([pair["secret"] for pair in pairs], [secret])

    def test_the_stand_in_search_is_made_once_for_the_keys(self):
        keys = self.door.RequestHandlerClass.keys
        scan = MagicMock(wraps=vault.tickets)
        with patch.object(vault, "tickets", scan):
            door = vault.serve(keys)
            threading.Thread(target=door.serve_forever, args=(0.01,), daemon=True).start()
            self.addCleanup(door.server_close)
            self.addCleanup(door.shutdown)

            def ask():
                conn = http.client.HTTPConnection("127.0.0.1", door.server_address[1], timeout=10)
                self.addCleanup(conn.close)
                conn.request("GET", f"/{self.host}/v1/x?q=1", headers={"Authorization": TICKET})
                return conn.getresponse()

            for _ in range(10):
                reply = ask()
                self.assertEqual(reply.status, 200)
                reply.read()
        self.assertEqual(scan.call_count, 1)

    def test_a_keys_allowed_hosts_are_checked_once_per_request(self):
        class Hosts(list):
            checks = 0

            def __contains__(self, host):
                self.checks += 1
                return super().__contains__(host)

        hosts = Hosts([self.host])
        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET,
               "hosts": hosts, "mark": str(self.mark)}
        headers = [(f"X-Key-{i}", TICKET) for i in range(20)]
        out, pairs = vault.unlock([key], self.host, headers)
        self.assertEqual(out, [(name, SECRET) for name, _ in headers])
        self.assertEqual(pairs, [])
        self.assertEqual(hosts.checks, 1)
        with self.assertRaises(vault.Refused) as refused:
            vault.unlock([key], "api.other.dev", headers)
        self.assertEqual(refused.exception.status, 403)
        self.assertEqual(hosts.checks, 2)

    def test_allowed_hosts_are_not_scanned_for_every_request(self):
        class Hosts(list):
            checks = 0

            def __contains__(self, host):
                type(self).checks += 1
                return super().__contains__(host)

        keys = [
            {"name": f"K{i}", "secret": f"secret-{i}", "ticket": f"stand-in-{i}",
             "hosts": Hosts([f"api{i}.other.dev"]), "mark": str(self.mark.with_name(f"K{i}-used"))}
            for i in range(10)
        ]
        keys.append({"name": "KEY", "secret": SECRET, "ticket": TICKET,
                     "hosts": [self.host], "mark": str(self.mark)})
        door = vault.serve(keys)
        threading.Thread(target=door.serve_forever, args=(0.01,), daemon=True).start()
        self.addCleanup(door.server_close)
        self.addCleanup(door.shutdown)
        for _ in range(5):
            conn = http.client.HTTPConnection("127.0.0.1", door.server_address[1], timeout=10)
            self.addCleanup(conn.close)
            conn.request("GET", f"/{self.host}/v1/x?q=1", headers={"Authorization": TICKET})
            reply = conn.getresponse()
            self.assertEqual(reply.status, 200)
            reply.read()
        self.assertEqual(Hosts.checks, 0)

    def test_allowed_hosts_are_not_read_again_for_a_missing_stand_in(self):
        class Hosts(list):
            reads = 0

            def __iter__(self):
                type(self).reads += 1
                return super().__iter__()

        keys = [
            {"name": f"K{i}", "secret": f"secret-{i}", "ticket": f"stand-in-{i}",
             "hosts": Hosts([self.host if i < 2 else f"api{i}.other.dev"]),
             "mark": str(self.mark.with_name(f"K{i}-used"))}
            for i in range(10)
        ]
        door = vault.serve(keys)
        threading.Thread(target=door.serve_forever, args=(0.01,), daemon=True).start()
        self.addCleanup(door.server_close)
        self.addCleanup(door.shutdown)
        Hosts.reads = 0
        for _ in range(5):
            conn = http.client.HTTPConnection("127.0.0.1", door.server_address[1], timeout=10)
            self.addCleanup(conn.close)
            conn.request("GET", f"/{self.host}/v1/x?q=1")
            reply = conn.getresponse()
            self.assertEqual(reply.status, 401)
            self.assertIn("send the stand-in for K0, K1 from", json.loads(reply.read())["error"])
        self.assertEqual(Hosts.reads, 0)

    def test_a_key_in_many_headers_is_kept_once_for_noting(self):
        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET,
               "hosts": [self.host], "mark": str(self.mark)}
        headers = [(f"X-Key-{i}", TICKET) for i in range(20)]
        used = []
        out, pairs = vault.unlock([key], self.host, headers, used_keys=used)
        self.assertEqual(out, [(name, SECRET) for name, _ in headers])
        self.assertEqual(pairs, [])
        self.assertEqual(len(used), 1)
        self.assertIs(used[0], key)

    def test_a_longer_stand_in_is_used_before_a_shorter_prefix(self):
        keys = [
            {"name": "SHORT", "secret": "short-secret", "ticket": "spool-key",
             "hosts": [self.host], "mark": str(self.mark.with_name("SHORT-used"))},
            {"name": "LONG", "secret": "long-secret", "ticket": "spool-key-2",
             "hosts": [self.host], "mark": str(self.mark.with_name("LONG-used"))},
        ]
        out, _ = vault.unlock(keys, self.host, [("X-Key", "spool-key-2")])
        self.assertEqual(out[0][1], "long-secret")

    def test_an_answer_that_quotes_a_key_in_another_way_is_clean_too(self):
        # Some services store the keys of others and show them.
        reply = self.ask(method="POST", body="other-secret", Authorization=TICKET)
        self.assertEqual(json.loads(reply.read())["body"], "[OTHER]")
        pair = lambda key: base64.b64encode(f"git:{key}".encode()).decode()
        reply = self.ask(Authorization=f"Basic {pair(TICKET)}")
        self.assertEqual(reply.headers["X-Echo"], "Basic [KEY]")
        self.assertNotIn(pair(SECRET), reply.read().decode())

    def test_a_latin1_key_in_an_answer_header_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk-é"}])
        self.assertEqual(scrub.feed("Bearer sk-é".encode("latin-1"), True), b"Bearer [KEY]")

    def test_a_lowercase_percent_encoded_key_in_an_answer_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk+real/0123"}])
        self.assertEqual(scrub.feed(b"url=sk%2breal%2f0123", True), b"url=[KEY]")

    def test_a_form_encoded_key_in_an_answer_is_scrubbed(self):
        for encoded in (b"sk+real%2F0123", b"sk+real%2f0123"):
            with self.subTest(encoded=encoded):
                scrub = vault.Scrub([{"name": "KEY", "secret": "sk real/0123"}])
                self.assertEqual(scrub.feed(b"key=" + encoded, True), b"key=[KEY]")

    def test_a_percent_encoded_key_that_keeps_its_slashes_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk/real+0123"}])
        for encoded in (b"sk/real%2B0123", b"sk/real%2b0123"):
            with self.subTest(encoded=encoded):
                self.assertEqual(scrub.feed(b"url=" + encoded, True), b"url=[KEY]")

    def test_a_percent_encoded_key_that_is_not_ascii_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk\u00e9"}])
        self.assertEqual(scrub.feed(b"url=sk%C3%A9", True), b"url=[KEY]")

    def test_a_json_escaped_key_in_an_answer_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk\u00e9"}])
        self.assertEqual(scrub.feed(b'"sk\\u00e9"', True), b'"[KEY]"')

    def test_a_json_key_with_uppercase_unicode_escapes_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk\u00e9"}])
        self.assertEqual(scrub.feed(b'"sk\\u00E9"', True), b'"[KEY]"')

    def test_a_json_key_with_slash_and_uppercase_unicode_escapes_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk/\u00e9"}])
        self.assertEqual(scrub.feed(b'"sk\\/\\u00E9"', True), b'"[KEY]"')

    def test_a_json_slash_escaped_key_in_an_answer_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk/real"}])
        self.assertEqual(scrub.feed(b'"sk\\/real"', True), b'"[KEY]"')

    def test_a_key_in_json_with_escaped_html_characters_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk<real>&0123"}])
        self.assertEqual(scrub.feed(b'"sk\\u003creal\\u003e\\u00260123"', True), b'"[KEY]"')

    def test_a_utf8_json_escaped_key_in_an_answer_is_scrubbed(self):
        secret = 'sk-"\u00e9'
        scrub = vault.Scrub([{"name": "KEY", "secret": secret}])
        body = json.dumps(secret, ensure_ascii=False).encode()
        self.assertEqual(scrub.feed(body, True), b'"[KEY]"')

    def test_a_urlsafe_base64_key_in_an_answer_is_scrubbed(self):
        secret = "sk-real?>?"
        scrub = vault.Scrub([{"name": "KEY", "secret": secret}])
        encoded = base64.urlsafe_b64encode(secret.encode()).rstrip(b"=")
        self.assertEqual(scrub.feed(b"tok=" + encoded, True), b"tok=[KEY]")

    def test_an_html_escaped_key_in_an_answer_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk&real'0123"}])
        for encoded in (b"sk&amp;real&#x27;0123", b"sk&amp;real&#39;0123", b"sk&amp;real'0123"):
            with self.subTest(encoded=encoded):
                self.assertEqual(scrub.feed(b"<p>" + encoded + b"</p>", True), b"<p>[KEY]</p>")

    def test_an_html_key_with_apostrophe_entities_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk&real'0123"}])
        self.assertEqual(scrub.feed(b"<p>sk&amp;real&apos;0123</p>", True), b"<p>[KEY]</p>")

    def test_an_html_key_with_only_double_quotes_escaped_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk&\"real'0123"}])
        self.assertEqual(scrub.feed(b"<p>sk&amp;&quot;real'0123</p>", True), b"<p>[KEY]</p>")

    def test_an_html_key_with_decimal_quote_entities_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "sk&\"real'0123"}])
        self.assertEqual(scrub.feed(b"<p>sk&amp;&#34;real&#39;0123</p>", True), b"<p>[KEY]</p>")

    def test_a_short_key_in_an_answer_is_scrubbed(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "short"}])
        self.assertEqual(scrub.feed(b"short", True), b"[KEY]")

    def test_an_empty_key_does_not_alter_answers(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": ""}])
        self.assertEqual(scrub.feed(b"hello", True), b"hello")

    def test_a_longer_key_is_scrubbed_before_a_shorter_prefix(self):
        scrub = vault.Scrub([
            {"name": "SHORT", "secret": "sk-real-0123"},
            {"name": "LONG", "secret": "sk-real-0123456789"},
        ])
        self.assertEqual(scrub.feed(b"sk-real-0123456789", True), b"[LONG]")

    def test_a_key_is_not_matched_again_as_its_prefixes(self):
        text = "a" + "!" * 19
        keys = [
            {"name": f"K{i:02d}", "secret": text[:i + 1]}
            for i in range(20)
        ]
        scrub = vault.Scrub(keys)
        self.assertEqual(len(scrub.whole.spans(text.encode())), 1)
        self.assertEqual(scrub.feed(text.encode(), True), b"[K19]")

    def test_each_matched_form_is_read_once(self):
        class Hit:
            reads = 0

            def __init__(self, match):
                self.match = match
                self.start, self.end = match.start, match.end

            def __getitem__(self, index):
                type(self).reads += 1
                return self.match[index]

        scrub = vault.Scrub([{"name": "KEY", "secret": "secret"}])
        data = b"secret " * 20
        hits = [Hit(match) for match in scrub.whole.search(data)]
        with patch.object(scrub.whole, "search", return_value=hits):
            spans = scrub.whole.spans(data)
        self.assertEqual(len(spans), 20)
        self.assertEqual(Hit.reads, 20)
        self.assertEqual(scrub.whole.sub(scrub.names.__getitem__, data, spans), b"[KEY] " * 20)

    def test_collecting_matches_does_not_sort_them(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "secret"}])
        data = b"secret " * 20
        with patch("builtins.sorted", wraps=sorted) as sort:
            spans = scrub.whole.spans(data)
        self.assertEqual(len(spans), 20)
        self.assertEqual(sort.call_count, 0)
        self.assertEqual(scrub.feed(data, True), b"[KEY] " * 20)

    def test_checking_overlaps_does_not_copy_match_references(self):
        class Matches(list):
            copied = 0

            def __getitem__(self, index):
                result = super().__getitem__(index)
                if isinstance(index, slice):
                    self.copied += len(result)
                return result

        scrub = vault.Scrub([{"name": "KEY", "secret": "secret"}])
        data = b"secret " * 20
        spans = Matches(scrub.whole.spans(data))
        self.assertEqual(len(spans), 20)
        self.assertEqual(scrub.whole.sub(scrub.names.__getitem__, data, spans), b"[KEY] " * 20)
        self.assertEqual(spans.copied, 0)

    def test_a_complete_chunk_reuses_its_match_list(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "secret"}])
        data = b"secret " * 20
        spans = scrub.whole.spans(data)
        self.assertEqual(len(spans), 20)
        with patch.object(scrub.whole, "spans", return_value=spans), \
             patch.object(scrub.whole, "sub", wraps=scrub.whole.sub) as sub:
            self.assertEqual(scrub.feed(data, True), b"[KEY] " * 20)
        self.assertIs(sub.call_args.args[2], spans)

    def test_separate_key_matches_need_no_sorting(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "secret"}])
        with patch("builtins.sorted", wraps=sorted) as sort:
            self.assertEqual(scrub.feed(b"secret " * 20, True), b"[KEY] " * 20)
        self.assertEqual(sort.call_count, 0)

    def test_holding_a_partial_key_at_a_chunk_end_needs_no_sorting(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "secret"}])
        with patch("builtins.sorted", wraps=sorted) as sort:
            self.assertEqual(scrub.feed(b"secret " * 20 + b"sec"), b"[KEY] " * 20)
            self.assertEqual(scrub.feed(b"ret", True), b"[KEY]")
        self.assertEqual(sort.call_count, 0)

    def test_separate_key_matches_need_no_heap_removals(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "secret"}])
        with patch.object(vault.heapq, "heappop", wraps=vault.heapq.heappop) as pop:
            self.assertEqual(scrub.feed(b"secret " * 20, True), b"[KEY] " * 20)
        self.assertEqual(pop.call_count, 0)

    def test_an_overlap_does_not_try_every_length_of_a_long_key(self):
        class Rank(dict):
            checks = 0

            def __contains__(self, form):
                type(self).checks += 1
                return super().__contains__(form)

        first, second = "x" * 1000 + "END-OF-FIRST", "END-OF-FIRST" + "y" * 1100
        scrub = vault.Scrub([{"name": "FIRST", "secret": first}, {"name": "SECOND", "secret": second}])
        with patch.object(scrub.whole, "rank", Rank(scrub.whole.rank)):
            out = scrub.feed(("x" * 1000 + second).encode(), True)
        self.assertEqual(out, b"x" * 1000 + b"[SECOND]")
        self.assertLess(Rank.checks, len(scrub.keys))

    def test_a_shorter_key_before_an_overlapping_longer_one_is_scrubbed(self):
        scrub = vault.Scrub([
            {"name": "SHORT", "secret": "sk-1"},
            {"name": "MED", "secret": "sk-1234"},
            {"name": "LONG", "secret": "23456789"},
        ])
        self.assertEqual(scrub.feed(b"sk-123456789", True), b"[SHORT][LONG]")

    def test_a_fallback_prefix_does_not_block_a_longer_key(self):
        scrub = vault.Scrub([
            {"name": "A", "secret": "ab"},
            {"name": "B", "secret": "bcd"},
            {"name": "C", "secret": "abcdefg"},
            {"name": "D", "secret": "efghijkl"},
        ])
        self.assertEqual(scrub.feed(b"abcdefghijkl", True), b"a[B][D]")

    def test_a_key_split_after_a_shorter_key_waits_for_the_rest(self):
        scrub = vault.Scrub([
            {"name": "SHORT", "secret": "abc"},
            {"name": "LONG", "secret": "abcxyz"},
        ])
        self.assertEqual(scrub.feed(b"abc"), b"")
        self.assertEqual(scrub.feed(b"xyz", True), b"[LONG]")

    def test_a_longer_key_that_starts_later_is_scrubbed_first(self):
        scrub = vault.Scrub([
            {"name": "SHORT", "secret": "abcdef"},
            {"name": "LONG", "secret": "cdefghij"},
        ])
        self.assertEqual(scrub.feed(b"abcdefghij", True), b"ab[LONG]")

    def test_each_chunk_is_searched_once_for_all_the_forms(self):
        # A reply used to go over each chunk once per form, and compare its ending with
        # the start of every form, so the work grew with the keys and their length.
        scrub = vault.Scrub([{"name": f"K{i}", "secret": f"secret-number-{i}"} for i in range(20)])
        whole, part = MagicMock(wraps=scrub.whole.sub), MagicMock(wraps=scrub.part.search)
        spans = MagicMock(wraps=scrub.whole.spans)
        scrub.whole, scrub.part = MagicMock(sub=whole, spans=spans), MagicMock(search=part)
        chunk = b"data: secret so far\n\n"
        for _ in range(10):
            self.assertEqual(scrub.feed(chunk), chunk)
        self.assertEqual((whole.call_count, part.call_count), (10, 10))
        # A key cut by the end of a chunk is scrubbed when the rest arrives.
        self.assertEqual(scrub.feed(b"secret-number-7", True), b"[K7]")
        self.assertEqual(scrub.feed(b"end secret-num"), b"end ")
        self.assertEqual(scrub.feed(b"ber-17 goes on", True), b"[K17] goes on")

    def test_empty_chunks_do_not_repeat_key_searches(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": "secret"}])
        with patch.object(scrub.whole, "spans", wraps=scrub.whole.spans) as spans, \
             patch.object(scrub, "part", wraps=scrub.part) as part:
            for _ in range(10):
                self.assertEqual(scrub.feed(b""), b"")
            self.assertEqual(scrub.feed(b"", True), b"")
            self.assertEqual(spans.call_count, 0)
            self.assertEqual(part.search.call_count, 0)
            self.assertEqual(scrub.feed(b"sec"), b"")
            self.assertEqual(scrub.feed(b"", True), b"sec")
            self.assertEqual(spans.call_count, 2)
            self.assertEqual(part.search.call_count, 1)

    def test_the_end_search_keeps_each_form_once(self):
        secret = "".join(f"{i:02d}" for i in range(50))
        scrub = vault.Scrub([{"name": "KEY", "secret": secret}])
        kept = len(getattr(scrub.part, "pattern", b"")) + sum(map(len, getattr(scrub.part, "forms", ())))
        self.assertLess(kept, 2 * sum(map(len, vault.forms(secret.encode()))))
        data = secret.encode()
        for at in range(1, len(data)):
            self.assertEqual(scrub.feed(data[:at]) + scrub.feed(data[at:], True), b"[KEY]")

    def test_first_letters_in_ordinary_text_are_not_looked_up(self):
        scrub = vault.Scrub([{"name": "KEY", "secret": SECRET}])
        text = b"sass costs 7 cents " * 20
        with patch.object(vault.bisect, "bisect_right", wraps=vault.bisect.bisect_right) as look:
            self.assertEqual(scrub.feed(text), text)
        self.assertEqual(look.call_count, 0)
        for form in vault.forms(SECRET.encode()):
            for at in range(1, len(form)):
                self.assertEqual(scrub.feed(b"s " + form[:at]) + scrub.feed(form[at:], True), b"s [KEY]")

    def test_duplicate_forms_are_kept_once(self):
        entries = tuple((b"ab", f"[K{i}]".encode()) for i in range(20))
        vault.passes.cache_clear()
        whole, part, names = vault.passes(entries)
        self.assertEqual(part.forms, [b"ab"])
        self.assertEqual(whole.sub(names.__getitem__, b"ab"), b"[K0]")
        self.assertIsNotNone(part.search(b"a"))

    def test_repeated_name_and_password_answers_sort_the_key_forms_once(self):
        keys = [{"name": "KEY", "secret": SECRET}]
        extra = [{"name": "KEY", "secret": "Z2l0OnNr"}]
        vault.Scrub(keys, extra)
        with patch("builtins.sorted", wraps=sorted) as sort:
            for _ in range(10):
                scrub = vault.Scrub(keys, extra)
        self.assertEqual(sort.call_count, 0)
        self.assertEqual(scrub.feed(b"Z2l0OnNr " + SECRET.encode(), True), b"[KEY] [KEY]")

    def test_other_headers_and_name_and_password_pairs_work_too(self):
        self.ask(x_api_key=TICKET).read()
        self.assertEqual(self.service.seen["x-api-key"], SECRET)
        pair = lambda key: "Basic " + base64.b64encode(f"git:{key}".encode()).decode()
        self.ask(Authorization=pair(TICKET)).read()
        self.assertEqual(self.service.seen["authorization"], pair(SECRET))
        self.assertEqual(self.ask(Authorization="Basic %%%").status, 400)

    def test_only_authorization_values_are_split_for_the_scheme(self):
        class Value(str):
            splits = 0

            def partition(self, separator):
                type(self).splits += 1
                return super().partition(separator)

        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET,
               "hosts": [self.host], "mark": str(self.mark)}
        headers = [(f"X-Key-{i}", Value(f"{TICKET} text")) for i in range(20)]
        headers.append(("Authorization", Value(f"Bearer {TICKET}")))
        out, pairs = vault.unlock([key], self.host, headers)
        self.assertEqual(Value.splits, 1)
        self.assertEqual(out, [(f"X-Key-{i}", f"{SECRET} text") for i in range(20)]
                         + [("Authorization", f"Bearer {SECRET}")])
        self.assertEqual(pairs, [])

    def test_repeated_basic_headers_decode_the_credentials_once(self):
        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET,
               "hosts": [self.host], "mark": str(self.mark)}
        pair = base64.b64encode(f"git:{TICKET}".encode()).decode()
        secret = base64.b64encode(f"git:{SECRET}".encode()).decode()
        headers = [("Authorization", f"Basic {pair}")] * 20
        with patch.object(vault.base64, "b64decode", wraps=base64.b64decode) as decode:
            out, pairs = vault.unlock([key], self.host, headers)
        self.assertEqual(decode.call_count, 1)
        self.assertEqual(out, [("Authorization", f"Basic {secret}")] * 20)
        self.assertEqual(pairs, [{**key, "secret": secret}] * 20)

    def test_repeated_basic_credentials_are_encoded_once(self):
        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET,
               "hosts": [self.host], "mark": str(self.mark)}
        pair = base64.b64encode(f"git:{TICKET}".encode()).decode()
        secret = base64.b64encode(f"git:{SECRET}".encode()).decode()
        headers = [("Authorization", f"Basic {pair}")] * 20
        with patch.object(vault.base64, "b64encode", wraps=base64.b64encode) as encode:
            out, pairs = vault.unlock([key], self.host, headers)
        self.assertEqual(encode.call_count, 1)
        self.assertEqual(out, [("Authorization", f"Basic {secret}")] * 20)
        self.assertEqual(pairs, [{**key, "secret": secret}] * 20)

    def test_repeated_basic_credentials_are_checked_once(self):
        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET,
               "hosts": [self.host], "mark": str(self.mark)}
        credentials = f"git:{TICKET}"
        pair = base64.b64encode(credentials.encode()).decode()
        secret = base64.b64encode(f"git:{SECRET}".encode()).decode()
        headers = [("Authorization", f"Basic {pair}")] * 20
        with patch.object(vault.re, "search", wraps=vault.re.search) as search:
            out, pairs = vault.unlock([key], self.host, headers)
        checks = [call for call in search.call_args_list
                  if len(call.args) > 1 and call.args[1] == credentials]
        self.assertEqual(len(checks), 1)
        self.assertEqual(out, [("Authorization", f"Basic {secret}")] * 20)
        self.assertEqual(pairs, [{**key, "secret": secret}] * 20)

    def test_non_ascii_basic_credentials_are_refused(self):
        reply = self.ask(x_api_key=TICKET, Authorization="Basic é")
        error = reply.read()
        self.assertEqual((reply.status, b"Authorization" in error), (400, True))
        self.assertIn(b"send Basic followed by base64-encoded UTF-8 username:password", error)
        self.assertIn(b"with the stand-in where the key belongs", error)
        self.assertFalse(self.mark.exists())

    def test_basic_credentials_without_a_password_separator_are_refused(self):
        pair = base64.b64encode(TICKET.encode()).decode()
        reply = self.ask(Authorization=f"Basic {pair}")
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 400)
        self.assertIn("send Basic followed by base64-encoded UTF-8 username:password", error)
        self.assertFalse(self.mark.exists())
        self.assertFalse(hasattr(self.service, "seen"))

    def test_control_bytes_in_basic_credentials_are_refused(self):
        for control in ("\n", "\t"):
            with self.subTest(control=control):
                pair = base64.b64encode(f"user{control}name:{TICKET}".encode()).decode()
                reply = self.ask(Authorization=f"Basic {pair}")
                error = json.loads(reply.read())["error"]
                self.assertEqual(reply.status, 400)
                self.assertIn("send Basic followed by base64-encoded UTF-8 username:password", error)
                self.assertFalse(self.mark.exists())
                self.assertFalse(hasattr(self.service, "seen"))

    def test_an_unrelated_basic_header_is_not_treated_as_a_key(self):
        reply = self.ask(x_api_key=TICKET, Authorization="Basic ")
        self.assertEqual(reply.status, 200)
        self.assertEqual(json.loads(reply.read())["path"], "/v1/x?q=1")

    def test_uploads_of_unknown_length_and_empty_answers(self):
        reply = self.ask(method="POST", body=iter([b"ab", b"cd" * 40000]), Authorization=TICKET)
        self.assertEqual(json.loads(reply.read())["body"], "ab" + "cd" * 40000)
        reply = self.ask(method="HEAD", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b""))

    def test_a_chunked_upload_with_a_malformed_trailer_is_refused(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"POST /{self.host}/v1/x HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                "Transfer-Encoding: chunked\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
                "4\r\nbody\r\n0\r\nmalformed trailer\r\n\r\n"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual((reply.status, b"chunked" in reply.read()), (400, True))
        self.assertTrue(self.mark.exists())

    def test_transfer_encoding_headers_are_read_once_per_request(self):
        calls = 0

        class Headers(http.client.HTTPMessage):
            def get_all(self, name, failobj=None):
                nonlocal calls
                if name.lower() == "transfer-encoding":
                    calls += 1
                return super().get_all(name, failobj)

        self.door.RequestHandlerClass.MessageClass = Headers
        reply = self.ask(method="POST", body=iter([b"ab"]), Authorization=TICKET)
        self.assertEqual(reply.status, 200)
        self.assertEqual(json.loads(reply.read())["body"], "ab")
        self.assertEqual(calls, 1)

    def test_the_body_length_is_looked_up_once_per_request(self):
        calls = 0

        class Headers(http.client.HTTPMessage):
            def get(self, name, failobj=None):
                nonlocal calls
                calls += name.lower() == "content-length"
                return super().get(name, failobj)

            def get_all(self, name, failobj=None):
                nonlocal calls
                calls += name.lower() == "content-length"
                return super().get_all(name, failobj)

        self.door.RequestHandlerClass.MessageClass = Headers
        reply = self.ask(method="POST", body=b"body", Authorization=TICKET)
        self.assertEqual(reply.status, 200)
        self.assertEqual(json.loads(reply.read())["body"], "body")
        self.assertEqual(calls, 1)

    def test_chunked_uploads_with_multiple_transfer_encoding_headers_work(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"POST /{self.host}/v1/x HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                "Transfer-Encoding: identity\r\n"
                "Transfer-Encoding: chunked\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
                "4\r\nbody\r\n0\r\n\r\n"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual(reply.status, 200)
            self.assertEqual(json.loads(reply.read())["body"], "body")

    def test_a_transfer_encoding_that_does_not_end_in_chunked_is_refused(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"POST /{self.host}/v1/x HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                "Transfer-Encoding: identity\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
                "body"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual((reply.status, b"Transfer-Encoding" in reply.read()), (400, True))
        self.assertFalse(self.mark.exists())

    def test_an_invalid_transfer_encoding_says_how_to_send_the_body(self):
        reply = self.ask(Transfer_Encoding="gzip", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 400)
        self.assertIn("use chunked once as the final coding, or omit the header", error)
        self.assertFalse(self.mark.exists())

    def test_an_empty_transfer_encoding_is_refused(self):
        for encoding in ("", " , , \t"):
            with self.subTest(encoding=encoding):
                with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
                    req = (
                        f"POST /{self.host}/v1/x HTTP/1.1\r\n"
                        f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                        f"Transfer-Encoding: {encoding}\r\n"
                        f"Authorization: {TICKET}\r\n\r\n"
                        "body"
                    )
                    conn.sendall(req.encode())
                    conn.shutdown(socket.SHUT_WR)
                    reply = http.client.HTTPResponse(conn)
                    reply.begin()
                    self.assertEqual((reply.status, b"Transfer-Encoding" in reply.read()), (400, True))
                self.assertFalse(self.mark.exists())

    def test_chunked_transfer_coding_applied_twice_is_refused(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"POST /{self.host}/v1/x HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                "Transfer-Encoding: chunked, chunked\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
                "4\r\nbody\r\n0\r\n\r\n"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual((reply.status, b"Transfer-Encoding" in reply.read()), (400, True))
        self.assertFalse(self.mark.exists())

    def test_a_body_length_that_is_not_a_number_is_refused(self):
        reply = self.ask(content_length="many", Authorization=TICKET)
        error = reply.read()
        self.assertEqual((reply.status, b"Content-Length" in error), (400, True))
        self.assertIn(b"send one nonnegative byte count", error)
        # The key went nowhere, so it was not used.
        self.assertFalse(self.mark.exists())

    def test_a_body_length_too_long_to_be_real_is_not_called_a_network_failure(self):
        reply = self.ask(content_length="9" * 5000, Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 400)
        self.assertIn("the Content-Length header is not valid, so nothing was sent", error)
        self.assertNotIn("check the network", error)
        self.assertFalse(self.mark.exists())
        self.assertFalse(hasattr(self.service, "seen"))

    def test_an_upload_that_ends_early_is_refused(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"POST /{self.host}/hangup HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                "Content-Length: 8\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
                "half"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual((reply.status, b"upload" in reply.read()), (400, True))

    def test_a_broken_upload_says_what_to_check_and_send_next(self):
        for framing, body in (("Content-Length: 8", "half"), ("Transfer-Encoding: chunked", "z\r\n")):
            with self.subTest(framing=framing):
                with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
                    req = (
                        f"POST /{self.host}/v1/x HTTP/1.1\r\n"
                        f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                        f"{framing}\r\n"
                        f"Authorization: {TICKET}\r\n\r\n"
                        f"{body}"
                    )
                    conn.sendall(req.encode())
                    conn.shutdown(socket.SHUT_WR)
                    reply = http.client.HTTPResponse(conn)
                    reply.begin()
                    error = json.loads(reply.read())["error"]
                    self.assertEqual(reply.status, 400)
                    self.assertIn("check whether it acted before sending the whole body again", error)

    def test_conflicting_body_lengths_are_refused(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"POST /{self.host}/v1/x HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                "Content-Length: 4\r\n"
                "Content-Length: 8\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
                "body"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual((reply.status, b"Content-Length" in reply.read()), (400, True))
        self.assertFalse(self.mark.exists())

    def test_a_request_with_both_content_length_and_transfer_encoding_is_refused(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"POST /{self.host}/v1/x HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                "Content-Length: 4\r\n"
                "Transfer-Encoding: chunked\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
                "4\r\nbody\r\n0\r\n\r\n"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            error = reply.read()
            self.assertEqual((reply.status, b"Transfer-Encoding" in error), (400, True))
            self.assertIn(b"send only one of them", error)
        self.assertFalse(self.mark.exists())

    def test_a_control_byte_in_a_path_is_not_called_a_network_failure(self):
        for control in ("\x01", "\x7f"):
            with self.subTest(control=control):
                with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
                    req = (
                        f"GET /{self.host}/v1/a{control}b HTTP/1.1\r\n"
                        f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                        f"Authorization: {TICKET}\r\n\r\n"
                    )
                    conn.sendall(req.encode())
                    conn.shutdown(socket.SHUT_WR)
                    reply = http.client.HTTPResponse(conn)
                    reply.begin()
                    self.assertEqual((reply.status, b"percent-encode" in reply.read()), (400, True))
                self.assertFalse(self.mark.exists())
                self.assertFalse(hasattr(self.service, "seen"))

    def test_a_folded_request_header_goes_no_further(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"GET /{self.host}/v1/x HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                f"Authorization: {TICKET}\r\n"
                "X-Note: one\r\n two\r\n\r\n"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual((reply.status, b"line breaks" in reply.read()), (400, True))
        self.assertFalse(self.mark.exists())
        self.assertFalse(hasattr(self.service, "seen"))

    def test_request_header_values_need_no_python_character_calls(self):
        self.ask(Authorization=TICKET).read()
        headers = {f"X_Note_{i}": "plain text" for i in range(20)}
        with patch.object(vault, "ord", wraps=ord, create=True) as character:
            reply = self.ask(Authorization=TICKET, **headers)
            self.assertEqual(reply.status, 200)
            reply.read()
        self.assertEqual(character.call_count, 4)

    def test_control_bytes_in_request_headers_go_no_further(self):
        for control in ("\x00", "\x01", "\x0b", "\x0c", "\x1f", "\x7f"):
            with self.subTest(control=control):
                reply = self.ask(Authorization=TICKET, X_Note="one" + control + "two")
                self.assertEqual(reply.status, 400)
                self.assertIn(b"control characters", reply.read())
                self.assertFalse(self.mark.exists())
                self.assertFalse(hasattr(self.service, "seen"))

    def test_all_header_values_are_checked_in_one_search_per_side(self):
        headers = {f"X_Note_{i}": "plain text" for i in range(20)}
        pattern = r"[\x00-\x08\x0a-\x1f\x7f]"
        with patch.object(vault.re, "search", wraps=vault.re.search) as search:
            reply = self.ask(f"/{self.host}/many-headers", "HEAD", Authorization=TICKET, **headers)
            self.assertEqual(reply.status, 200)
            reply.read()
        calls = [call for call in search.call_args_list if call.args and call.args[0] == pattern]
        self.assertEqual(len(calls), 2)
        self.assertEqual(reply.headers["X-Echo-0"], "Bearer [KEY]")
        self.assertEqual(reply.headers["X-Echo-19"], "Bearer [KEY]")

    def test_all_header_names_are_checked_in_one_search_per_side(self):
        headers = {f"X_Note_{i}": "plain text" for i in range(20)}
        with patch.object(vault.re, "fullmatch", wraps=vault.re.fullmatch) as match:
            reply = self.ask(Authorization=TICKET, **headers)
            self.assertEqual(reply.status, 200)
            reply.read()
        calls = [call for call in match.call_args_list
                 if isinstance(call.args[0], str) and "!#$%&" in call.args[0]]
        self.assertEqual(len(calls), 2)

    def test_invalid_request_header_names_go_no_further(self):
        for bad in ("X(Note)", "X/Note", "X=Note", "X Note", "X\tNote"):
            with self.subTest(bad=bad):
                with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
                    req = (
                        f"GET /{self.host}/v1/x HTTP/1.1\r\n"
                        f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                        f"Authorization: {TICKET}\r\n"
                        f"{bad}: one\r\n\r\n"
                    )
                    conn.sendall(req.encode())
                    conn.shutdown(socket.SHUT_WR)
                    reply = http.client.HTTPResponse(conn)
                    reply.begin()
                    self.assertEqual(reply.status, 400)
                    self.assertIn(b"header names", reply.read())
                self.assertFalse(self.mark.exists())
                self.assertFalse(hasattr(self.service, "seen"))

    def test_a_request_with_multiple_host_headers_is_refused(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"GET /{self.host}/v1/x HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                "Host: evil.example\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual((reply.status, b"Host" in reply.read()), (400, True))
        self.assertFalse(self.mark.exists())

    def test_an_answer_with_conflicting_body_lengths_is_refused(self):
        reply = self.ask(f"/{self.host}/lengths", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 502)
        self.assertIn("the service sent an answer whose length was not clear", error)
        self.assertIn("send one correct Content-Length or use chunked transfer encoding alone", error)
        self.assertEqual(self.ask(Authorization=TICKET).status, 200)

    def test_a_204_answer_does_not_send_a_body_length(self):
        reply = self.ask(f"/{self.host}/no-content", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (204, b""))
        self.assertIsNone(reply.headers["Content-Length"])

    def test_a_304_with_chunked_metadata_has_no_chunks_to_read(self):
        wire = io.BytesIO(b"HTTP/1.1 304 Not Modified\r\nTransfer-Encoding: chunked\r\n\r\n")
        answer = http.client.HTTPResponse(MagicMock(makefile=MagicMock(return_value=wire)), method="GET")
        self.addCleanup(answer.close)
        answer.begin()
        handler = self.door.RequestHandlerClass.__new__(self.door.RequestHandlerClass)
        handler.command, handler.request_version = "GET", "HTTP/1.1"
        handler.send_response_only = MagicMock()
        handler.send_header = MagicMock()
        handler.end_headers = MagicMock()
        handler.back(answer, self.host)
        handler.send_response_only.assert_called_once_with(304, "Not Modified")
        handler.send_header.assert_not_called()
        self.assertTrue(answer.isclosed())

    def test_an_empty_answer_with_repeated_body_length_sends_one_length(self):
        reply = self.ask(f"/{self.host}/same-lengths", "HEAD", Authorization=TICKET)
        self.assertEqual((reply.status, reply.headers["Content-Length"]), (200, "5"))
        self.assertEqual(reply.read(), b"")

    def test_a_negative_chunk_size_is_refused(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"POST /{self.host}/v1/x HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                f"Transfer-Encoding: chunked\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
                "-1\r\nbody\r\n0\r\n\r\n"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual((reply.status, b"chunked" in reply.read()), (400, True))

    def test_a_chunked_upload_with_bad_line_endings_is_refused(self):
        for body in ("4\r\nbodyEXTRA\r\n0\r\n\r\n", "4\r\nbody\r\n0\r\n"):
            with self.subTest(body=body):
                with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
                    req = (
                        f"POST /{self.host}/v1/x HTTP/1.1\r\n"
                        f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                        "Transfer-Encoding: chunked\r\n"
                        f"Authorization: {TICKET}\r\n\r\n"
                        f"{body}"
                    )
                    conn.sendall(req.encode())
                    conn.shutdown(socket.SHUT_WR)
                    reply = http.client.HTTPResponse(conn)
                    reply.begin()
                    self.assertEqual((reply.status, b"chunked" in reply.read()), (400, True))

    def test_answers_arrive_as_they_are_written_without_the_key(self):
        reply = self.ask(f"/{self.host}/slow", Authorization=TICKET)
        self.assertEqual(reply.read1(), b"data: one\n\n")
        self.service.heard.set()
        self.assertEqual(reply.read(), b"data: [KEY] end sk-r")

    def test_a_compressed_answer_that_could_hide_a_key_is_refused(self):
        reply = self.ask(f"/{self.host}/packed", Authorization=TICKET)
        error = reply.read()
        self.assertEqual((reply.status, b"compressed" in error), (502, True))
        self.assertIn(b"configure the service to send an uncompressed answer", error)
        # Without a body there is nothing to hide a key in.
        self.assertEqual(self.ask(f"/{self.host}/packed", "HEAD", Authorization=TICKET).status, 200)

    def test_a_refused_answer_says_the_service_may_have_acted(self):
        reply = self.ask(f"/{self.host}/packed", "POST", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 502)
        self.assertIn("may still have acted on the request; check whether it acted before trying again", error)

    def test_a_key_used_as_an_answer_header_name_is_scrubbed(self):
        reply = self.ask(f"/{self.host}/key-name", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b""))
        self.assertIsNone(reply.headers[SECRET])
        self.assertEqual(reply.headers["[KEY]"], "1")

    def test_a_part_of_an_answer_that_could_hide_a_key_is_refused(self):
        reply = self.ask(f"/{self.host}/part", Authorization=TICKET)
        error = reply.read()
        self.assertEqual((reply.status, b"part" in error), (502, True))
        self.assertIn(b"configure the service to send the whole answer", error)

    def test_a_multipart_206_answer_without_content_range_is_refused(self):
        reply = self.ask(f"/{self.host}/parts", Authorization=TICKET)
        body = reply.read()
        self.assertEqual((reply.status, b"part" in body), (502, True))
        self.assertNotIn(SECRET[4:].encode(), body)

    def test_a_multipart_type_behind_another_type_is_refused(self):
        reply = self.ask(f"/{self.host}/parts-behind-text", Authorization=TICKET)
        body = reply.read()
        self.assertEqual((reply.status, b"part" in body), (502, True))
        self.assertNotIn(SECRET[4:].encode(), body)

    def test_multipart_byte_ranges_sent_as_a_whole_answer_are_refused(self):
        reply = self.ask(f"/{self.host}/parts-as-whole", Authorization=TICKET)
        body = reply.read()
        self.assertEqual((reply.status, b"part" in body), (502, True))
        self.assertNotIn(SECRET[4:].encode(), body)

    def test_many_page_links_read_the_local_address_once(self):
        handler = self.door.RequestHandlerClass.__new__(self.door.RequestHandlerClass)
        handler.command, handler.request_version = "HEAD", "HTTP/1.1"
        handler.headers = MagicMock()
        handler.headers.__getitem__.return_value = "localhost:1234"
        handler.send_response_only = MagicMock()
        handler.send_header = MagicMock()
        handler.end_headers = MagicMock()
        answer = MagicMock()
        answer.status, answer.reason = 200, "OK"
        answer.headers.get_all.return_value = ()
        answer.getheader.side_effect = lambda name, default=None: default
        answer.getheaders.return_value = [("Link", f'</page-{i}>; rel="next"') for i in range(20)]
        handler.back(answer, self.host)
        self.assertEqual(handler.headers.__getitem__.call_count, 1)
        self.assertEqual(handler.send_header.call_count, 20)
        for i, call in enumerate(handler.send_header.call_args_list):
            self.assertEqual(call.args, ("Link", f'<http://localhost:1234/{self.host}/page-{i}>; rel="next"'))

    def test_answer_header_values_need_no_python_character_calls(self):
        handler = self.door.RequestHandlerClass.__new__(self.door.RequestHandlerClass)
        handler.command, handler.request_version = "HEAD", "HTTP/1.1"
        handler.send_response_only = MagicMock()
        handler.send_header = MagicMock()
        handler.end_headers = MagicMock()
        answer = MagicMock()
        answer.status, answer.reason = 200, "OK"
        answer.headers.get_all.return_value = ()
        answer.getheader.side_effect = lambda name, default=None: default
        headers = [(f"X-Note-{i}", "plain text") for i in range(20)]
        answer.getheaders.return_value = headers
        with patch.object(vault, "ord", wraps=ord, create=True) as character:
            handler.back(answer, self.host)
        self.assertEqual(character.call_count, 4)
        self.assertEqual([call.args for call in handler.send_header.call_args_list], headers)

    def test_each_answer_header_name_is_lowered_once(self):
        class Name(str):
            calls = 0

            def lower(self):
                type(self).calls += 1
                return super().lower()

        handler = self.door.RequestHandlerClass.__new__(self.door.RequestHandlerClass)
        handler.command, handler.request_version = "HEAD", "HTTP/1.1"
        handler.send_response_only = MagicMock()
        handler.send_header = MagicMock()
        handler.end_headers = MagicMock()
        answer = MagicMock()
        answer.status, answer.reason = 200, "OK"
        answer.headers.get_all.return_value = ()
        answer.getheader.side_effect = lambda name, default=None: default
        headers = [(Name(f"X-Note-{i}"), str(i)) for i in range(20)]
        answer.getheaders.return_value = headers
        handler.back(answer, self.host)
        self.assertEqual(Name.calls, 20)
        self.assertEqual([call.args for call in handler.send_header.call_args_list], headers)

    def test_many_page_links_share_one_search(self):
        with patch.object(vault.re, "sub", wraps=vault.re.sub) as sub:
            reply = self.ask(f"/{self.host}/many-links", Authorization=TICKET)
            self.assertEqual(reply.status, 200)
            reply.read()
        here = f"http://127.0.0.1:{self.door.server_address[1]}/{self.host}"
        self.assertEqual(reply.headers.get_all("Link"), [f'<{here}/page-{i}>; rel="next"' for i in range(20)])
        self.assertEqual(sub.call_count, 1)

    def test_a_moved_page_that_names_the_door_is_refused(self):
        port = self.door.server_address[1]
        for start in (f"http://127.0.0.1:{port}", f"//user@localhost:{port}", f"http://127.1:{port}",
                      f"http:\\\\127.0.0.1:{port}", f"http://127.0.0.2:{port}"):
            with self.subTest(start=start):
                self.service.location = f"{start}/api.other.dev/v1/x"
                reply = self.ask(f"/{self.host}/to-door", Authorization=TICKET)
                self.assertEqual((reply.status, b"the door itself" in reply.read()), (502, True))

    def test_a_moved_page_that_hides_a_path_on_the_door_is_refused(self):
        for location in ("\\api.other.dev/v1/x", "http:/api.other.dev/v1/x", "http:../api.other.dev/v1/x"):
            with self.subTest(location=location):
                self.service.location = location
                reply = self.ask(f"/{self.host}/to-door", Authorization=TICKET)
                self.assertEqual((reply.status, b"the door itself" in reply.read()), (502, True))

    def test_a_moved_page_that_could_leave_its_host_is_refused(self):
        reply = self.ask(f"/{self.host}/escape", Authorization=TICKET)
        error = reply.read()
        self.assertEqual((reply.status, b".. path segments" in error), (502, True))

    def test_a_moved_page_that_hides_parent_segments_in_whitespace_is_refused(self):
        for path in ("tab-escape", "space-escape"):
            with self.subTest(path=path):
                reply = self.ask(f"/{self.host}/{path}", Authorization=TICKET)
                error = reply.read()
                self.assertEqual((reply.status, b".. path segments" in error), (502, True))

    def test_parent_text_outside_link_paths_is_allowed(self):
        reply = self.ask(f"/{self.host}/query-links", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (302, b""))
        here = f"http://127.0.0.1:{self.door.server_address[1]}/{self.host}"
        self.assertEqual(reply.headers["Location"], f"{here}/next?path=/../example")
        self.assertEqual(
            reply.headers["Link"],
            f'<{here}/next?path=/../example>; rel="next", <{here}/last# /../example>; title="/../example"')

    def test_a_page_link_after_a_space_cannot_reach_another_service(self):
        reply = self.ask(f"/{self.host}/spaced-links", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b""))
        here = f"http://127.0.0.1:{self.door.server_address[1]}/{self.host}"
        self.assertEqual(
            reply.headers["Link"], f'<{here}/api.other.dev/v1/x>; rel="next", <{here}/x>; rel="last"')

    def test_a_moved_page_stays_behind_the_door(self):
        moved = self.ask(f"/{self.host}/moved", Authorization=TICKET).headers["Location"]
        self.assertEqual(moved, f"http://127.0.0.1:{self.door.server_address[1]}/{self.host}/next?k=[KEY]")

    def test_a_moved_page_keeps_markup_in_its_query(self):
        self.service.location = "/next?q=</b>"
        reply = self.ask(f"/{self.host}/to-door", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (307, b""))
        here = f"http://127.0.0.1:{self.door.server_address[1]}/{self.host}"
        self.assertEqual(reply.headers["Location"], f"{here}/next?q=</b>")

    def test_a_moved_page_keeps_the_name_the_program_used_for_the_door(self):
        # Many programs drop their Authorization header when the host changes.
        door = f"localhost:{self.door.server_address[1]}"
        reply = self.ask(f"/{self.host}/renamed", Host=door, Authorization=TICKET)
        self.assertEqual(reply.headers["Location"], f"http://{door}/{self.host}/next")

    def test_a_renamed_page_and_the_next_page_stay_behind_the_door_too(self):
        reply = self.ask(f"/{self.host}/renamed", Authorization=TICKET)
        here = f"http://127.0.0.1:{self.door.server_address[1]}/{self.host}"
        self.assertEqual(reply.headers["Location"], f"{here}/next")
        self.assertEqual(
            reply.headers["Link"], f'<{here}/x?page=2>; rel="next", <{here}/x?page=9>; rel="last", <//cdn.dev/a>')

    def test_a_moved_page_that_names_the_usual_port_stays_behind_the_door(self):
        there = lambda _: http.client.HTTPConnection(self.host, timeout=10)
        with patch.object(vault, "connect", there):
            reply = self.ask("/api.other.dev/ports", Authorization="spool-other")
        here = f"http://127.0.0.1:{self.door.server_address[1]}/api.other.dev"
        self.assertEqual(reply.headers["Location"], f"{here}/next")
        # Another port is another service.
        self.assertEqual(
            reply.headers["Link"], f'<{here}/x>; rel="next", <https://api.other.dev:8443/x>; rel="last"')

    def test_a_moved_page_with_a_mismatched_scheme_port_is_not_rewritten(self):
        there = lambda _: http.client.HTTPConnection(self.host, timeout=10)
        with patch.object(vault, "connect", there):
            reply = self.ask("/api.other.dev/mismatched-ports", Authorization="spool-other")
        self.assertEqual(reply.headers["Location"], "http://api.other.dev:443/next")
        self.assertEqual(reply.headers["Link"], '<https://api.other.dev:80/x>; rel="next"')

    def test_a_scheme_relative_moved_page_with_a_usual_port_stays_behind_the_door(self):
        there = lambda _: http.client.HTTPConnection(self.host, timeout=10)
        with patch.object(vault, "connect", there):
            reply = self.ask("/api.other.dev/relative-ports", Authorization="spool-other")
        here = f"http://127.0.0.1:{self.door.server_address[1]}/api.other.dev"
        self.assertEqual(reply.headers["Location"], f"{here}/next")
        self.assertEqual(
            reply.headers["Link"], f'<{here}/x>; rel="next", <//api.other.dev:8443/x>; rel="last"')

    def test_a_query_may_follow_the_host_without_a_slash(self):
        reply = self.ask(f"/{self.host}?page=2", Authorization=TICKET)
        self.assertEqual(reply.status, 200)
        self.assertEqual(json.loads(reply.read())["path"], "/?page=2")

    def test_an_answer_with_an_unparsed_header_name_is_refused(self):
        reply = self.ask(f"/{self.host}/unparsed-header", Authorization=TICKET)
        self.assertEqual(reply.status, 502)
        self.assertIn(b"invalid header name", reply.read())

    def test_control_bytes_in_an_answer_status_message_are_refused(self):
        reply = self.ask(f"/{self.host}/bad-reason", Authorization=TICKET)
        self.assertEqual(reply.status, 502)
        self.assertIn(b"status message with control characters", reply.read())
        self.assertNotIn("\x01", reply.reason)

    def test_a_folded_answer_header_goes_no_further(self):
        reply = self.ask(f"/{self.host}/folded-header", Authorization=TICKET)
        self.assertEqual(reply.status, 502)
        self.assertIsNone(reply.headers["X-Note"])
        self.assertIn(b"line breaks", reply.read())

    def test_alt_service_directions_cannot_move_other_jobs(self):
        reply = self.ask(f"/{self.host}/alt-service", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b""))
        self.assertIsNone(reply.headers["Alt-Svc"])
        self.assertEqual(reply.headers["X-Kept"], "2")

    def test_service_refresh_directions_cannot_reach_other_jobs(self):
        reply = self.ask(f"/{self.host}/refresh", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b""))
        self.assertIsNone(reply.headers["Refresh"])
        self.assertEqual(reply.headers["X-Kept"], "2")

    def test_service_client_hint_settings_cannot_reach_other_jobs(self):
        reply = self.ask(f"/{self.host}/client-hints", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b""))
        self.assertIsNone(reply.headers["Accept-CH"])
        self.assertIsNone(reply.headers["Critical-CH"])
        self.assertEqual(reply.headers["X-Kept"], "2")

    def test_service_transport_rules_cannot_reach_other_jobs(self):
        reply = self.ask(f"/{self.host}/hsts", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b""))
        self.assertIsNone(reply.headers["Strict-Transport-Security"])
        self.assertEqual(reply.headers["X-Kept"], "2")

    def test_service_reporting_rules_cannot_reach_other_jobs(self):
        reply = self.ask(f"/{self.host}/hsts", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b""))
        for name in ("NEL", "Report-To", "Reporting-Endpoints"):
            self.assertIsNone(reply.headers[name])
        self.assertEqual(reply.headers["X-Kept"], "2")

    def test_service_cookies_cannot_reach_other_jobs(self):
        reply = self.ask(f"/{self.host}/cookies", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b""))
        self.assertIsNone(reply.headers.get_all("Set-Cookie"))
        self.assertIsNone(reply.headers.get_all("Clear-Site-Data"))
        self.assertEqual(reply.headers["X-Kept"], "2")

    def test_an_answer_header_for_one_connection_goes_no_further(self):
        reply = self.ask(f"/{self.host}/hop", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b""))
        self.assertIsNone(reply.headers["X-Hop"])
        self.assertEqual(reply.headers["X-Kept"], "2")

    def test_request_headers_named_in_any_connection_header_go_no_further(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"GET /{self.host}/v1/x HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                "Connection: keep-alive\r\n"
                "Connection: X-Hop\r\n"
                "X-Hop: 1\r\n"
                "X-Kept: 2\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
            )
            conn.sendall(req.encode())
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual(reply.status, 200)
            reply.read()
        self.assertNotIn("x-hop", self.service.seen)
        self.assertEqual(self.service.seen["x-kept"], "2")

    def test_an_answer_is_not_asked_for_in_parts_that_could_split_a_key(self):
        reply = self.ask(Range="bytes=0-9", Authorization=TICKET)
        self.assertEqual(reply.status, 200)
        reply.read()
        self.assertNotIn("range", self.service.seen)

    def test_a_chunked_coding_with_a_trailing_space_is_still_decoded(self):
        reply = self.ask(f"/{self.host}/spaced-coding", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b"[KEY]"))

    def test_an_answer_that_was_cut_short_does_not_look_whole(self):
        reply = self.ask(f"/{self.host}/short", Authorization=TICKET)
        with self.assertRaises(http.client.IncompleteRead):
            reply.read()

    def test_a_cut_short_answer_to_an_http_1_0_program_is_refused(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"GET /{self.host}/short HTTP/1.0\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual((reply.status, b"may still have acted" in reply.read()), (502, True))

    def test_a_cut_short_chunked_answer_to_an_http_1_0_program_is_refused(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"GET /{self.host}/short-chunked HTTP/1.0\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual((reply.status, b"may still have acted" in reply.read()), (502, True))

    def test_an_answer_that_switches_protocols_is_refused(self):
        reply = self.ask(f"/{self.host}/upgrade", Authorization=TICKET)
        self.assertEqual((reply.status, b"protocol" in reply.read()), (502, True))

    def test_an_informational_answer_is_refused(self):
        reply = self.ask(f"/{self.host}/hints", Authorization=TICKET)
        self.assertEqual((reply.status, b"informational" in reply.read()), (502, True))

    def test_programs_that_offer_http_2_or_plain_letters_are_served(self):
        # Java offers to change to HTTP/2, and an offer may be ignored.
        reply = self.ask(Upgrade="h2c", Connection="Upgrade, HTTP2-Settings", HTTP2_Settings="AA", Authorization=TICKET)
        self.assertEqual(reply.status, 200)
        self.assertNotIn("http2-settings", self.service.seen)
        # curl sends the letters of an address as they were typed.
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            head = f"GET /{self.host}/caf\u00e9 HTTP/1.1\r\nHost: 127.0.0.1:{self.door.server_address[1]}\r\nX-Key: {TICKET}\r\n\r\n"
            conn.sendall(head.encode())
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual(json.loads(reply.read())["path"], "/caf%C3%A9")

    def test_letters_whose_bytes_read_as_spaces_stay_in_the_path(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            head = f"GET /{self.host}/\u00e0/\u00c5?q=\u00e0 HTTP/1.1\r\nHost: 127.0.0.1:{self.door.server_address[1]}\r\nX-Key: {TICKET}\r\n\r\n"
            conn.sendall(head.encode())
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual(reply.status, 200)
            self.assertEqual(json.loads(reply.read())["path"], "/%C3%A0/%C3%85?q=%C3%A0")

    def test_many_requests_at_once_are_all_answered(self):
        seen = []

        def one():
            try:
                seen.append(self.ask(Authorization=TICKET).status)
            except OSError as error:
                seen.append(error)

        threads = [threading.Thread(target=one) for _ in range(100)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        self.assertEqual(seen, [200] * 100)

    def test_a_program_that_tries_connect_is_told_how_to_use_the_door(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            conn.sendall(f"CONNECT {self.host} HTTP/1.1\r\nHost: {self.host}\r\n\r\n".encode())
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            self.assertEqual(reply.status, 501)
            error = json.loads(reply.read())["error"]
        self.assertIn(f"http://127.0.0.1:{self.door.server_address[1]}/{self.host}/v1/x", error)

    def test_a_program_that_uses_the_door_as_a_proxy_is_told_how_to_use_it(self):
        reply = self.ask("http://api.other.dev/v1/x", Host="api.other.dev", Authorization="spool-other")
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 501)
        self.assertIn("nothing was sent; remove the proxy setting", error)
        self.assertIn(f"http://127.0.0.1:{self.door.server_address[1]}/{self.host}/v1/x", error)

    def test_a_refusal_is_heard_and_git_learns_to_send_its_password(self):
        reply = self.ask(method="POST", body=b"x" * 5_000_000, Authorization="wrong")
        self.assertEqual((reply.status, b"stand-in" in reply.read()), (401, True))
        # Git first asks without one, and sends it only when told how.
        self.assertTrue(reply.headers["WWW-Authenticate"].startswith("Basic "))

    def test_everything_else_is_refused(self):
        cases = [
            (401, {}),
            (401, {"Authorization": f"Bearer {SECRET}"}),
            (403, {"Authorization": "Bearer spool-other"}),
            (404, {"path": "/evil.example/", "Authorization": TICKET}),
            (404, {"path": "/", "Authorization": TICKET}),
            (400, {"Host": "evil.example", "Authorization": TICKET}),
            (501, {"Upgrade": "websocket", "Authorization": TICKET}),
        ]
        for status, asked in cases:
            with self.subTest(asked):
                reply = self.ask(**asked)
                self.assertEqual(reply.status, status)
                self.assertNotIn(SECRET, reply.read().decode())
        self.assertFalse(hasattr(self.service, "seen"))

    def test_a_request_the_server_cannot_take_says_what_to_do(self):
        cases = [
            (501, "use GET, HEAD, POST, PUT, PATCH, DELETE or OPTIONS", {"method": "LIST"}),
            (431, "correct or shorten the request line and headers", {"X_Note": "x" * 70000}),
        ]
        for status, fix, asked in cases:
            with self.subTest(status=status):
                reply = self.ask(Authorization=TICKET, **asked)
                text = reply.read().decode()
                self.assertEqual(reply.status, status)
                self.assertEqual(reply.headers["Content-Type"], "application/json")
                error = json.loads(text)["error"]
                self.assertIn("nothing was sent", error)
                self.assertIn(fix, error)
                self.assertFalse(self.mark.exists())
                self.assertFalse(hasattr(self.service, "seen"))

    def test_a_websocket_upgrade_says_how_to_proceed(self):
        reply = self.ask(Upgrade="websocket", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 501)
        self.assertIn("configure the client to use HTTP requests instead", error)
        self.assertFalse(self.mark.exists())
        self.assertFalse(hasattr(self.service, "seen"))

    def test_a_websocket_upgrade_in_a_later_header_is_refused(self):
        with socket.create_connection(("127.0.0.1", self.door.server_address[1]), 10) as conn:
            req = (
                f"GET /{self.host}/v1/x HTTP/1.1\r\n"
                f"Host: 127.0.0.1:{self.door.server_address[1]}\r\n"
                "Upgrade: h2c\r\n"
                "Upgrade: websocket\r\n"
                f"Authorization: {TICKET}\r\n\r\n"
            )
            conn.sendall(req.encode())
            conn.shutdown(socket.SHUT_WR)
            reply = http.client.HTTPResponse(conn)
            reply.begin()
            error = json.loads(reply.read())["error"]
            self.assertEqual(reply.status, 501)
            self.assertIn("configure the client to use HTTP requests instead", error)
        self.assertFalse(self.mark.exists())
        self.assertFalse(hasattr(self.service, "seen"))

    def test_only_this_computer_is_reached_without_tls(self):
        for host in ("api.example.com", "localhost.evil.example", "127.0.0.1.evil.example"):
            self.assertIsInstance(vault.connect(host), http.client.HTTPSConnection)
        self.assertNotIsInstance(vault.connect("localhost:8124"), http.client.HTTPSConnection)

    def test_the_root_certificates_are_not_loaded_for_every_request(self):
        context = vault.ssl.SSLContext
        real = context.load_default_certs
        with patch.object(context, "load_default_certs", autospec=True, side_effect=real) as load:
            for host in ("api.example.com", "api.example.com", "api.other.dev"):
                vault.connect(host).close()
        # An earlier test may have loaded them already.
        self.assertLessEqual(load.call_count, 1)

    def test_missing_root_certificates_are_not_called_a_network_failure(self):
        context = MagicMock()
        context.cert_store_stats.return_value = {"x509_ca": 0}
        context.load_verify_locations.side_effect = FileNotFoundError
        vault.trust.cache_clear()
        self.addCleanup(vault.trust.cache_clear)
        with patch.object(vault.ssl, "SSLContext", return_value=context), \
             patch.object(vault.ssl, "get_default_verify_paths", return_value=MagicMock(capath=None)), \
             patch.object(vault.sys, "platform", "darwin"):
            reply = self.ask("/api.other.dev/v1/x", Authorization="spool-other")
            error = json.loads(reply.read())["error"]
            self.assertEqual(reply.status, 500)
            self.assertIn("/etc/ssl/cert.pem could not be read, so nothing was sent", error)
            self.assertNotIn("check the network", error)
            # The failure is not kept, so a restored file works without a restart.
            context.load_verify_locations.side_effect = None
            self.assertIs(vault.trust(), context)

    def test_each_percent_encoding_is_built_once_per_key(self):
        class Secret(bytes):
            passes = 0

            def __iter__(self):
                self.passes += 1
                return super().__iter__()

        secret = Secret(b"sk real/0123")
        forms = vault.forms(secret)
        self.assertEqual(secret.passes, 2)
        for form in (b"sk%20real%2F0123", b"sk%20real%2f0123",
                     b"sk+real%2F0123", b"sk+real%2f0123"):
            self.assertIn(form, forms)

    def test_hex_encoding_is_built_once_per_key(self):
        class Secret(bytes):
            calls = 0

            def hex(self):
                self.calls += 1
                return super().hex()

        secret = Secret(b"sk-real")
        forms = vault.forms(secret)
        self.assertEqual(secret.calls, 1)
        self.assertIn(b"736b2d7265616c", forms)
        self.assertIn(b"736B2D7265616C", forms)

    def test_standard_base64_encoding_is_built_once_per_key(self):
        real = base64.b64encode
        with patch.object(vault.base64, "b64encode", wraps=real) as encode:
            forms = vault.forms(b"sk-real?>?")
        # urlsafe_b64encode also calls b64encode once.
        self.assertEqual(encode.call_count, 2)
        self.assertIn(b"c2stcmVhbD8+Pw==", forms)
        self.assertIn(b"c2stcmVhbD8+Pw", forms)

    def test_urlsafe_encoding_is_built_once_per_key(self):
        with patch.object(vault.base64, "urlsafe_b64encode", wraps=base64.urlsafe_b64encode) as encode:
            forms = vault.forms(b"sk-real?>?")
        self.assertEqual(encode.call_count, 1)
        self.assertIn(b"c2stcmVhbD8-Pw==", forms)
        self.assertIn(b"c2stcmVhbD8-Pw", forms)

    def test_each_json_encoding_is_built_once_per_key(self):
        with patch.object(vault.json, "dumps", wraps=json.dumps) as dumps:
            forms = vault.forms("sk/é".encode())
        self.assertEqual(dumps.call_count, 2)
        self.assertIn(b"sk\\/\\u00e9", forms)
        self.assertIn("sk\\/é".encode(), forms)

    def test_key_encodings_are_built_once_for_the_keys(self):
        n = 0
        real = vault.forms

        def wrap(secret):
            nonlocal n
            n += 1
            return real(secret)

        vault.table.cache_clear()
        with patch.object(vault, "forms", wrap):
            for _ in range(10):
                reply = self.ask(Authorization=TICKET)
                self.assertEqual(reply.status, 200)
                reply.read()
        self.assertEqual(n, 2)

    def test_a_keys_label_is_encoded_once_for_all_its_forms(self):
        class Name(str):
            formats = 0

            def __format__(self, spec):
                type(self).formats += 1
                return super().__format__(spec)

        secret = 'sk /é&"\'?>?'
        forms = vault.forms(secret.encode())
        self.assertGreaterEqual(len(forms), 10)
        vault.table.cache_clear()
        entries = vault.table(((Name("KEY"), secret),))
        self.assertEqual(Name.formats, 1)
        self.assertEqual({form for form, _ in entries}, set(forms))
        self.assertEqual({label for _, label in entries}, {b"[KEY]"})

    def test_names_that_share_a_secret_build_its_encodings_once(self):
        keys = [{"name": f"K{i}", "secret": SECRET} for i in range(20)]
        vault.table.cache_clear()
        with patch.object(vault, "forms", wraps=vault.forms) as encode:
            entries = vault.table(tuple((key["name"], key["secret"]) for key in keys))
            scrub = vault.Scrub(keys)
        self.assertEqual(encode.call_count, 1)
        self.assertEqual({label for _, label in entries}, {f"[K{i}]".encode() for i in range(20)})
        self.assertEqual(scrub.feed(SECRET.encode(), True), b"[K0]")

    def test_basic_auth_does_not_rebuild_encodings_for_other_keys(self):
        n = 0
        real = vault.forms

        def wrap(secret):
            nonlocal n
            n += 1
            return real(secret)

        vault.table.cache_clear()
        with patch.object(vault, "forms", wrap):
            for i in range(5):
                pair = base64.b64encode(f"user{i}:{TICKET}".encode()).decode()
                reply = self.ask(Authorization=f"Basic {pair}")
                self.assertEqual(reply.status, 200)
                self.assertEqual(reply.headers["X-Echo"], "Basic [KEY]")
                reply.read()
        self.assertEqual(n, 7)

    def test_repeated_basic_auth_reuses_cached_key_encodings(self):
        n = 0
        real = vault.forms

        def wrap(secret):
            nonlocal n
            n += 1
            return real(secret)

        vault.table.cache_clear()
        pair = base64.b64encode(f"git:{TICKET}".encode()).decode()
        with patch.object(vault, "forms", wrap):
            for _ in range(10):
                reply = self.ask(Authorization=f"Basic {pair}")
                self.assertEqual(reply.status, 200)
                self.assertEqual(reply.headers["X-Echo"], "Basic [KEY]")
                reply.read()
        self.assertEqual(n, 3)

    def test_basic_auth_user_names_do_not_fill_the_process_caches(self):
        vault.table.cache_clear()
        vault.passes.cache_clear()
        for i in range(150):
            pair = base64.b64encode(f"user{i}:{TICKET}".encode()).decode()
            reply = self.ask(Authorization=f"Basic {pair}")
            self.assertEqual(reply.status, 200)
            self.assertEqual(reply.headers["X-Echo"], "Basic [KEY]")
            reply.read()
        self.assertLess(vault.table.cache_info().currsize, 150)
        self.assertLess(vault.passes.cache_info().currsize, 150)

    def test_one_scrubber_cleans_an_answers_headers_and_body(self):
        n = 0
        real = vault.Scrub

        def wrap(keys):
            nonlocal n
            n += 1
            return real(keys)

        with patch.object(vault, "Scrub", wrap):
            reply = self.ask(Authorization=TICKET)
            self.assertEqual(reply.status, 200)
            reply.read()
        self.assertEqual(n, 1)

    def test_answers_do_not_search_every_key_form_for_a_separator(self):
        class Form(bytes):
            checks = 0

            def __contains__(self, item):
                type(self).checks += 1
                return super().__contains__(item)

        entries = tuple((Form(form), label) for form, label in vault.table((("KEY", SECRET),)))
        handler = self.door.RequestHandlerClass.__new__(self.door.RequestHandlerClass)
        handler.command, handler.request_version = "HEAD", "HTTP/1.1"
        handler.send_response_only = MagicMock()
        handler.send_header = MagicMock()
        handler.end_headers = MagicMock()
        answer = MagicMock()
        answer.status, answer.reason = 200, "OK"
        answer.headers.get_all.return_value = ()
        answer.getheader.side_effect = lambda name, default=None: default
        answer.getheaders.return_value = [("X-Note", SECRET)]
        vault.passes.cache_clear()
        with patch.object(vault, "table", return_value=entries):
            for _ in range(10):
                handler.back(answer, self.host)
        self.assertEqual(Form.checks, 0)
        handler.send_header.assert_called_with("X-Note", "[KEY]")

    def test_all_answer_headers_are_scrubbed_in_one_pass(self):
        calls = 0
        real = vault.Scrub.feed

        def wrap(scrub, data, last=False):
            nonlocal calls
            calls += 1
            return real(scrub, data, last)

        with patch.object(vault.Scrub, "feed", wrap):
            reply = self.ask(f"/{self.host}/many-headers", "HEAD", Authorization=TICKET)
            self.assertEqual(reply.status, 200)
            reply.read()
        self.assertEqual(calls, 1)
        self.assertEqual(reply.headers["X-Echo-0"], "Bearer [KEY]")
        self.assertEqual(reply.headers["X-Echo-19"], "Bearer [KEY]")

    def test_upstream_connections_are_reused_for_the_same_host(self):
        n = 0
        real = vault.connect
        real_return = self.door.give_back
        returned = threading.Event()

        def wrap(host):
            nonlocal n
            n += 1
            return real(host)

        def give_back(host, conn):
            real_return(host, conn)
            returned.set()

        with patch.object(vault, "connect", wrap), patch.object(self.door, "give_back", give_back):
            for _ in range(20):
                returned.clear()
                reply = self.ask(Authorization=TICKET)
                self.assertEqual(reply.status, 200)
                reply.read()
                # Reading the last chunk can finish before the handler returns
                # the connection to the pool. Wait for that actual return.
                self.assertTrue(returned.wait(5))
        self.assertEqual(n, 1)

    def test_a_connection_not_yet_returned_is_not_reused(self):
        blocked = threading.Event()
        release = threading.Event()
        first_returned = threading.Event()
        second_returned = threading.Event()
        real_return = self.door.give_back

        def give_back(host, conn):
            if not blocked.is_set():
                blocked.set()
                release.wait(5)
                real_return(host, conn)
                first_returned.set()
            else:
                real_return(host, conn)
                second_returned.set()

        with patch.object(vault, "connect", wraps=vault.connect) as connect, patch.object(self.door, "give_back", give_back):
            try:
                reply = self.ask(Authorization=TICKET)
                self.assertEqual(reply.status, 200)
                reply.read()
                self.assertTrue(blocked.wait(5))
                self.assertFalse(first_returned.is_set())
                reply = self.ask(Authorization=TICKET)
                self.assertEqual(reply.status, 200)
                reply.read()
                self.assertTrue(second_returned.wait(5))
                self.assertFalse(first_returned.is_set())
                self.assertEqual(connect.call_count, 2)
            finally:
                release.set()
                if blocked.is_set():
                    first_returned.wait(5)
        self.assertTrue(first_returned.is_set())

    def test_bytes_already_inside_tls_do_not_leak_into_the_next_job(self):
        left, right = socket.socketpair()
        self.addCleanup(left.close)
        self.addCleanup(right.close)

        class Pending:
            def fileno(self):
                return left.fileno()

            def pending(self):
                return 1

        class Connection:
            def __init__(self):
                self.sock = Pending()
                self.closed = False

            def close(self):
                self.closed = True

        conn = Connection()
        self.door.pool[self.host] = [conn]
        idle = self.door.borrow(self.host)
        self.addCleanup(idle.close)
        self.assertIsNot(idle, conn)
        self.assertTrue(conn.closed)

    def test_a_second_wave_of_requests_opens_no_new_connections(self):
        left, right = socket.socketpair()
        self.addCleanup(left.close)
        self.addCleanup(right.close)
        wave = [MagicMock(sock=left) for _ in range(100)]
        for conn in wave:
            self.door.give_back(self.host, conn)
        with patch.object(vault, "connect") as connect:
            for _ in wave:
                self.door.borrow(self.host)
        self.assertEqual(connect.call_count, 0)

    def test_connections_the_service_closed_are_not_kept(self):
        pairs = [socket.socketpair() for _ in range(21)]
        for left, right in pairs:
            self.addCleanup(left.close)
            self.addCleanup(right.close)
        *dead, live = [MagicMock(sock=left) for left, _ in pairs]
        for conn in (*dead, live):
            self.door.give_back(self.host, conn)
        for _, right in pairs[:-1]:
            right.close()
        self.door.service_actions()
        self.assertEqual(sum(not conn.close.called for conn in dead), 0)
        self.assertFalse(live.close.called)
        self.assertIs(self.door.borrow(self.host), live)

    def test_idle_connections_to_many_hosts_are_checked_in_one_call(self):
        door = vault.serve([])
        self.addCleanup(door.server_close)
        pairs = [socket.socketpair() for _ in range(20)]
        for left, right in pairs:
            self.addCleanup(left.close)
            self.addCleanup(right.close)
        conns = [MagicMock(sock=left) for left, _ in pairs]
        for i, conn in enumerate(conns):
            door.give_back(f"api{i}.other.dev", conn)
        with patch.object(vault.select, "select", wraps=vault.select.select) as look:
            for _ in range(10):
                door.service_actions()
        self.assertEqual(look.call_count, 10)
        self.assertFalse(any(conn.close.called for conn in conns))
        # One that the service closed is still found, and only that one goes.
        pairs[7][1].close()
        door.service_actions()
        self.assertEqual([i for i, conn in enumerate(conns) if conn.close.called], [7])

    def test_one_closed_connection_does_not_check_every_host_again(self):
        door = vault.serve([])
        self.addCleanup(door.server_close)
        pairs = [socket.socketpair() for _ in range(20)]
        for left, right in pairs:
            self.addCleanup(left.close)
            self.addCleanup(right.close)
        conns = [MagicMock(sock=left) for left, _ in pairs]
        for i, conn in enumerate(conns):
            door.give_back(f"api{i}.other.dev", conn)
        pairs[7][1].close()
        with patch.object(vault.select, "select", wraps=vault.select.select) as look:
            door.service_actions()
        self.assertEqual(look.call_count, 1)
        self.assertEqual([i for i, conn in enumerate(conns) if conn.close.called], [7])

    def hung_up(self, live_at):
        """A door with 30 idle connections the service closed, and one it did not."""
        door = vault.serve([])
        self.addCleanup(door.server_close)
        pairs = [socket.socketpair() for _ in range(31)]
        for left, right in pairs:
            self.addCleanup(left.close)
            self.addCleanup(right.close)
        conns = [MagicMock(sock=left) for left, _ in pairs]
        for conn in conns:
            door.give_back(self.host, conn)
        live = conns.pop(live_at)
        pairs.pop(live_at)
        for _, right in pairs:
            right.close()
        return door, conns, live

    def test_borrowing_after_many_hang_ups_does_not_ask_about_each(self):
        door, dead, live = self.hung_up(0)
        with patch.object(vault.select, "select", wraps=vault.select.select) as look:
            self.assertIs(door.borrow(self.host), live)
        self.assertLessEqual(look.call_count, 3)
        self.assertTrue(all(conn.close.called for conn in dead))
        self.assertFalse(live.close.called)

    def test_clearing_many_hang_ups_of_one_host_does_not_ask_about_each(self):
        door, dead, live = self.hung_up(30)
        with patch.object(vault.select, "select", wraps=vault.select.select) as look:
            door.service_actions()
        self.assertLessEqual(look.call_count, 2)
        self.assertTrue(all(conn.close.called for conn in dead))
        self.assertFalse(live.close.called)
        self.assertEqual(door.pool[self.host], [live])

    def test_a_stale_pooled_connection_is_replaced_with_a_fresh_one(self):
        left, right = socket.socketpair()
        self.addCleanup(left.close)
        self.addCleanup(right.close)

        class Stale(http.client.HTTPConnection):
            def __init__(self, host):
                super().__init__(host, timeout=10)
                self.sock = left
                self.closed = False

            def endheaders(self, *args, **kwargs):
                raise BrokenPipeError

            def close(self):
                self.closed = True

        stale = Stale(self.host)
        self.door.pool[self.host] = [stale]
        reply = self.ask(Authorization=TICKET)
        self.assertEqual(reply.status, 200)
        self.assertEqual(json.loads(reply.read())["path"], "/v1/x?q=1")
        self.assertTrue(stale.closed)

    def test_a_retried_request_that_fails_after_sending_is_uncertain(self):
        left, right = socket.socketpair()
        self.addCleanup(left.close)
        self.addCleanup(right.close)

        class Stale(http.client.HTTPConnection):
            def endheaders(self, *args, **kwargs):
                raise BrokenPipeError

        class Sent(http.client.HTTPConnection):
            def endheaders(self, *args, **kwargs):
                super().endheaders(*args, **kwargs)
                raise BrokenPipeError

        stale = Stale(self.host, timeout=10)
        stale.sock = left
        self.door.pool[self.host] = [stale]
        with patch.object(vault, "connect", lambda host: Sent(host, timeout=10)):
            reply = self.ask(Authorization=TICKET)
        self.assertEqual((reply.status, b"may still have acted" in reply.read()), (502, True))

    def test_a_failed_reconnect_keeps_the_first_send_uncertain(self):
        left, right = socket.socketpair()
        self.addCleanup(left.close)
        self.addCleanup(right.close)

        class Sent(http.client.HTTPConnection):
            def endheaders(self, *args, **kwargs):
                super().endheaders(*args, **kwargs)
                raise BrokenPipeError

        pooled = Sent(self.host, timeout=10)
        pooled.sock = left
        self.door.pool[self.host] = [pooled]
        with patch.object(vault, "connect", side_effect=ConnectionRefusedError):
            reply = self.ask(Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 502)
        self.assertIn("check whether it acted before trying again", error)

    def test_a_rejected_certificate_on_reconnect_keeps_the_first_send_uncertain(self):
        left, right = socket.socketpair()
        self.addCleanup(left.close)
        self.addCleanup(right.close)

        class Sent(http.client.HTTPConnection):
            def endheaders(self, *args, **kwargs):
                super().endheaders(*args, **kwargs)
                raise BrokenPipeError

        pooled = Sent(self.host, timeout=10)
        pooled.sock = left
        self.door.pool[self.host] = [pooled]
        rejected = vault.ssl.SSLCertVerificationError()
        rejected.verify_message = "certificate has expired"
        with patch.object(vault, "connect", side_effect=rejected):
            reply = self.ask(Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 502)
        self.assertIn("check whether it acted before trying again", error)
        self.assertNotIn("nothing was sent", error)

    def test_a_read_without_an_answer_on_a_reused_connection_is_uncertain(self):
        left, right = socket.socketpair()
        self.addCleanup(left.close)
        self.addCleanup(right.close)

        class Stale(http.client.HTTPConnection):
            def getresponse(self):
                raise http.client.RemoteDisconnected("closed")

        stale = Stale(self.host, timeout=10)
        stale.sock = left
        self.door.pool[self.host] = [stale]
        with patch.object(vault, "connect", wraps=vault.connect) as connect:
            reply = self.ask(Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 502)
        self.assertIn("check whether it acted before trying again", error)
        self.assertIn(b"GET /v1/x?q=1 HTTP/1.1", right.recv(4096))
        connect.assert_not_called()
        self.assertIsNone(stale.sock)

    def test_a_stale_pooled_connection_is_not_retried_for_a_get_with_a_body(self):
        left, right = socket.socketpair()
        self.addCleanup(left.close)
        self.addCleanup(right.close)

        class Stale(http.client.HTTPConnection):
            def endheaders(self, *args, **kwargs):
                raise BrokenPipeError

        stale = Stale(self.host, timeout=10)
        stale.sock = left
        self.door.pool[self.host] = [stale]
        with patch.object(vault, "connect", wraps=vault.connect) as connect:
            reply = self.ask(method="GET", body=b"work", Authorization=TICKET)
        self.assertEqual((reply.status, b"may still have acted" in reply.read()), (502, True))
        connect.assert_not_called()
        self.assertFalse(hasattr(self.service, "seen"))

    def test_a_stale_pooled_connection_is_not_retried_for_a_post(self):
        left, right = socket.socketpair()
        self.addCleanup(left.close)
        self.addCleanup(right.close)

        class Stale(http.client.HTTPConnection):
            def __init__(self, host):
                super().__init__(host, timeout=10)
                self.sock = left
                self.closed = False

            def endheaders(self, *args, **kwargs):
                raise BrokenPipeError

            def close(self):
                self.closed = True

        stale = Stale(self.host)
        self.door.pool[self.host] = [stale]
        reply = self.ask(method="POST", Authorization=TICKET)
        self.assertEqual((reply.status, b"may still have acted" in reply.read()), (502, True))
        self.assertFalse(hasattr(self.service, "seen"))
        self.assertTrue(stale.closed)

    def test_a_stale_pooled_connection_is_not_retried_for_a_put(self):
        left, right = socket.socketpair()
        self.addCleanup(left.close)
        self.addCleanup(right.close)

        class Stale(http.client.HTTPConnection):
            def __init__(self, host):
                super().__init__(host, timeout=10)
                self.sock = left

            def endheaders(self, *args, **kwargs):
                raise BrokenPipeError

        self.door.pool[self.host] = [Stale(self.host)]
        reply = self.ask(method="PUT", body=b"work", Authorization=TICKET)
        self.assertEqual((reply.status, b"may still have acted" in reply.read()), (502, True))
        self.assertFalse(hasattr(self.service, "seen"))

    def test_a_fresh_connection_that_fails_after_sending_is_uncertain(self):
        class Sent(http.client.HTTPConnection):
            def endheaders(self, *args, **kwargs):
                super().endheaders(*args, **kwargs)
                raise BrokenPipeError

        with patch.object(vault, "connect", lambda host: Sent(host, timeout=10)):
            reply = self.ask(method="POST", Authorization=TICKET)
        self.assertEqual((reply.status, b"may still have acted" in reply.read()), (502, True))

    def test_an_oserror_after_sending_does_not_encourage_a_retry(self):
        class Sent(http.client.HTTPConnection):
            def endheaders(self, *args, **kwargs):
                super().endheaders(*args, **kwargs)
                raise OSError(SECRET)

        with patch.object(vault, "connect", lambda host: Sent(host, timeout=10)):
            reply = self.ask(method="POST", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 502)
        self.assertIn("may still have acted", error)
        self.assertIn("check whether it acted before trying again", error)
        self.assertNotIn("nothing was sent", error)
        self.assertNotIn(SECRET, error)

    def test_an_endheaders_failure_without_a_socket_is_safe_to_retry(self):
        class Down(http.client.HTTPConnection):
            def connect(self):
                pass

            def endheaders(self, *args, **kwargs):
                raise OSError(SECRET)

        with patch.object(vault, "connect", lambda host: Down(host, timeout=10)):
            reply = self.ask(method="POST", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 502)
        self.assertIn("could not be reached", error)
        self.assertIn("nothing was sent", error)
        self.assertNotIn(SECRET, error)

    def test_a_failed_tls_handshake_does_not_look_like_a_sent_request(self):
        for error in (vault.ssl.SSLEOFError, ConnectionResetError):
            with self.subTest(error=error):
                context = MagicMock()
                context.wrap_socket.side_effect = error
                there = lambda host: http.client.HTTPSConnection(host, timeout=10, context=context)
                with patch.object(vault, "connect", there):
                    reply = self.ask(method="POST", Authorization=TICKET)
                self.assertEqual((reply.status, b"could not be reached" in reply.read()), (502, True))
                self.assertFalse(self.mark.exists())

    def test_an_answer_given_before_the_upload_ended_is_passed_on(self):
        class HungUp(http.client.HTTPConnection):
            def send(self, data):
                if data.startswith(b"abcd"):
                    raise BrokenPipeError
                super().send(data)

        with patch.object(vault, "connect", lambda host: HungUp(host, timeout=10)):
            reply = self.ask(f"/{self.host}/full", "POST", b"abcd" * 50000, Authorization=TICKET)
        self.assertEqual((reply.status, reply.headers["Retry-After"]), (429, "60"))

    def test_a_rejected_certificate_is_not_called_unreachable(self):
        class Untrusted(http.client.HTTPConnection):
            def connect(self):
                error = vault.ssl.SSLCertVerificationError()
                error.verify_message = "certificate has expired"
                raise error

        with patch.object(vault, "connect", Untrusted):
            reply = self.ask(Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 502)
        self.assertIn(f"{self.host} was not accepted (certificate has expired), so nothing was sent", error)

    def test_certificate_error_details_do_not_expose_a_key(self):
        class Untrusted(http.client.HTTPConnection):
            def connect(self):
                error = vault.ssl.SSLCertVerificationError()
                error.verify_message = f"certificate rejected: {SECRET}"
                raise error

        with patch.object(vault, "connect", Untrusted):
            reply = self.ask(Authorization=TICKET)
        body = reply.read()
        self.assertEqual(reply.status, 502)
        self.assertNotIn(SECRET.encode(), body)
        self.assertIn("certificate rejected: [KEY]", json.loads(body)["error"])
        self.assertFalse(self.mark.exists())

    def test_a_service_that_is_down_says_so_without_details(self):
        with patch.object(vault, "connect", side_effect=OSError(SECRET)):
            reply = self.ask(Authorization=TICKET)
        self.assertEqual((reply.status, b"could not be reached" in reply.read()), (502, True))

    def test_an_unreachable_service_says_nothing_was_sent_and_to_retry(self):
        with patch.object(vault, "connect", side_effect=OSError(SECRET)):
            reply = self.ask(Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 502)
        self.assertIn("so nothing was sent; check the network and try again", error)
        self.assertNotIn(SECRET, error)

    def test_a_key_is_not_noted_when_nothing_could_be_sent(self):
        class Down(http.client.HTTPConnection):
            def connect(self):
                raise OSError(SECRET)

        with patch.object(vault, "connect", lambda host: Down(host, timeout=10)):
            reply = self.ask(Authorization=TICKET)
        self.assertEqual((reply.status, b"could not be reached" in reply.read()), (502, True))
        self.assertFalse(self.mark.exists())

    def test_a_connection_timeout_says_nothing_was_sent(self):
        class Down(http.client.HTTPConnection):
            def connect(self):
                raise socket.timeout

        with patch.object(vault, "connect", Down):
            reply = self.ask(method="POST", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 502)
        self.assertIn("so nothing was sent; check the network and try again", error)
        self.assertNotIn("may still have acted", error)
        self.assertFalse(self.mark.exists())

    def test_a_service_that_never_answers_is_not_called_unreachable(self):
        with socket.create_server(("127.0.0.1", 0)) as silent:
            there = lambda _: http.client.HTTPConnection("127.0.0.1", silent.getsockname()[1], timeout=0.2)
            with patch.object(vault, "connect", there):
                reply = self.ask(Authorization=TICKET)
            self.assertEqual((reply.status, b"took too long" in reply.read()), (504, True))

    def test_a_service_that_hangs_up_without_an_answer_is_not_called_unreachable(self):
        reply = self.ask(f"/{self.host}/hangup", "POST", b"work", Authorization=TICKET)
        self.assertEqual((reply.status, b"may still have acted" in reply.read()), (502, True))

        class DroppedTLS(http.client.HTTPConnection):
            def getresponse(self):
                raise vault.ssl.SSLEOFError("EOF occurred in violation of protocol")

        with patch.object(vault, "connect", lambda host: DroppedTLS(host, timeout=10)):
            reply = self.ask(f"/{self.host}/hangup", "POST", b"work", Authorization=TICKET)
        self.assertEqual((reply.status, b"may still have acted" in reply.read()), (502, True))

    def test_an_answer_that_is_not_http_is_not_called_no_answer(self):
        reply = self.ask(f"/{self.host}/garbled", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 502)
        self.assertIn("sent an answer that was cut short or not valid HTTP", error)
        self.assertIn("check whether it acted before trying again", error)
        self.assertNotIn("gave no answer", error)
        # A service that hangs up without a word did give none.
        reply = self.ask(f"/{self.host}/hangup", "POST", b"work", Authorization=TICKET)
        self.assertIn("gave no answer", json.loads(reply.read())["error"])

    def test_uncertain_service_failures_say_to_check_before_retrying(self):
        reply = self.ask(f"/{self.host}/hangup", "POST", b"work", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertIn("check whether it acted before trying again", error)

        with socket.create_server(("127.0.0.1", 0)) as silent:
            there = lambda _: http.client.HTTPConnection("127.0.0.1", silent.getsockname()[1], timeout=0.2)
            with patch.object(vault, "connect", there):
                error = json.loads(self.ask(Authorization=TICKET).read())["error"]
        self.assertIn("check whether it acted before trying again", error)

    def test_an_unknown_host_names_the_hosts_that_are_allowed(self):
        reply = self.ask("/evil.example/", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 404)
        self.assertIn(self.host, error)
        self.assertIn("api.other.dev", error)

    def test_a_key_sent_to_the_wrong_host_names_its_allowed_hosts(self):
        reply = self.ask("/api.other.dev/", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 403)
        self.assertIn("KEY", error)
        self.assertIn(self.host, error)
        self.assertIn("nothing was sent; send its stand-in only on a path that starts with an allowed host", error)

    def test_a_proxy_request_without_any_allowed_host_says_what_to_do(self):
        door = vault.serve([])
        threading.Thread(target=door.serve_forever, args=(0.01,), daemon=True).start()
        self.addCleanup(door.server_close)
        self.addCleanup(door.shutdown)
        conn = http.client.HTTPConnection("127.0.0.1", door.server_address[1], timeout=10)
        self.addCleanup(conn.close)
        conn.request("GET", "http://api.example.com/v1/x")
        reply = conn.getresponse()
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 501)
        self.assertIn("no key has an allowed host", error)
        self.assertIn("ask the operator to save a key with one and restart the vault", error)
        self.assertNotIn("api.example.com/v1/x with the stand-in", error)

    def test_a_door_without_any_allowed_host_says_what_to_do(self):
        door = vault.serve([])
        threading.Thread(target=door.serve_forever, args=(0.01,), daemon=True).start()
        self.addCleanup(door.server_close)
        self.addCleanup(door.shutdown)
        conn = http.client.HTTPConnection("127.0.0.1", door.server_address[1], timeout=10)
        self.addCleanup(conn.close)
        conn.request("GET", "/api.other.dev/v1/x")
        reply = conn.getresponse()
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 404)
        self.assertIn("nothing was sent; ask the operator to save a key with one and restart the vault", error)

    def test_an_allowed_host_with_a_bad_port_is_not_called_a_network_failure(self):
        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET,
               "hosts": ["api.other.dev:https"], "mark": str(self.mark)}
        door = vault.serve([key])
        threading.Thread(target=door.serve_forever, args=(0.01,), daemon=True).start()
        self.addCleanup(door.server_close)
        self.addCleanup(door.shutdown)
        conn = http.client.HTTPConnection("127.0.0.1", door.server_address[1], timeout=10)
        self.addCleanup(conn.close)
        conn.request("GET", "/api.other.dev:https/v1/x", headers={"Authorization": TICKET})
        reply = conn.getresponse()
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 500)
        self.assertIn("the allowed host api.other.dev:https is not a valid host name", error)
        self.assertIn("nothing was sent; ask the operator to correct it", error)
        self.assertNotIn("check the network", error)
        self.assertFalse(self.mark.exists())

    def test_a_key_with_no_allowed_hosts_says_what_to_do(self):
        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET, "hosts": [], "mark": str(self.mark)}
        with self.assertRaises(vault.Refused) as refused:
            vault.unlock([key], "api.other.dev", [("X-Key", TICKET)])
        self.assertIn("nothing was sent; ask the operator to allow api.other.dev for it", str(refused.exception))

    def test_a_missing_stand_in_names_the_keys_for_that_host(self):
        reply = self.ask()
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 401)
        self.assertIn("KEY", error)
        self.assertNotIn("OTHER", error)

    def test_allowed_hosts_match_regardless_of_letter_case(self):
        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET,
               "hosts": ["Api.Other.Dev"], "mark": str(self.mark)}
        door = vault.serve([key])
        threading.Thread(target=door.serve_forever, args=(0.01,), daemon=True).start()
        self.addCleanup(door.server_close)
        self.addCleanup(door.shutdown)
        there = lambda _: http.client.HTTPConnection(self.host, timeout=10)
        with patch.object(vault, "connect", there):
            for path in ("/Api.Other.Dev/v1/x?q=1", "/api.other.dev/v1/x?q=1"):
                with self.subTest(path=path):
                    conn = http.client.HTTPConnection("127.0.0.1", door.server_address[1], timeout=10)
                    self.addCleanup(conn.close)
                    conn.request("GET", path, headers={"Authorization": TICKET})
                    reply = conn.getresponse()
                    self.assertEqual(reply.status, 200)
                    self.assertEqual(json.loads(reply.read())["path"], "/v1/x?q=1")
        conn = http.client.HTTPConnection("127.0.0.1", door.server_address[1], timeout=10)
        self.addCleanup(conn.close)
        conn.request("GET", "/api.other.dev/v1/x?q=1")
        reply = conn.getresponse()
        self.assertEqual(reply.status, 401)
        self.assertIn("KEY", json.loads(reply.read())["error"])

    def test_an_unexpected_host_header_names_the_expected_values(self):
        port = self.door.server_address[1]
        reply = self.ask(Host="evil.example", Authorization=TICKET)
        error = json.loads(reply.read())["error"]
        self.assertEqual(reply.status, 400)
        self.assertIn(f"127.0.0.1:{port}", error)
        self.assertIn(f"localhost:{port}", error)

    def test_the_local_host_name_is_accepted_in_any_letter_case(self):
        port = self.door.server_address[1]
        reply = self.ask(Host=f"Localhost:{port}", Authorization=TICKET)
        self.assertEqual(reply.status, 200)
        self.assertEqual(json.loads(reply.read())["path"], "/v1/x?q=1")

    def test_it_ends_with_the_program_that_started_it(self):
        path = Path(vault.__file__)
        with subprocess.Popen(
            [sys.executable, "-I", "-S", "-B", path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
        ) as child:
            child.stdin.write('{"keys":[]}\n')
            child.stdin.flush()
            self.assertGreater(int(child.stdout.readline()), 0)
            child.stdin.close()
            self.assertEqual(child.wait(5), 0)

    def test_a_bind_failure_keeps_the_original_error(self):
        with patch.object(vault.Server, "server_bind", side_effect=OSError("bind failed")):
            with self.assertRaisesRegex(OSError, "bind failed"):
                vault.serve([])

    def test_a_local_port_failure_exits_with_a_clear_message(self):
        with patch.object(sys, "stdin") as source, patch.object(sys, "stderr") as errors:
            source.readline.return_value = '{"keys":[]}\n'
            with patch.object(vault, "serve", side_effect=OSError("bind failed")):
                with self.assertRaises(SystemExit) as stopped:
                    vault.main()
        self.assertEqual(stopped.exception.code, 1)
        message = "".join(call.args[0] for call in errors.write.call_args_list)
        self.assertIn("Spool vault: could not open a local port", message)

    def test_a_local_port_failure_says_why_and_what_to_check(self):
        with patch.object(sys, "stdin") as source, patch.object(sys, "stderr") as errors:
            source.readline.return_value = '{"keys":[]}\n'
            with patch.object(vault, "serve", side_effect=OSError("bind failed")):
                with self.assertRaises(SystemExit) as stopped:
                    vault.main()
        self.assertEqual(stopped.exception.code, 1)
        message = "".join(call.args[0] for call in errors.write.call_args_list)
        self.assertIn("bind failed", message)
        self.assertIn("check that 127.0.0.1 is available and try again", message)

    def test_a_failed_startup_read_exits_with_a_clear_message(self):
        with patch.object(sys, "stdin") as source, patch.object(sys, "stderr") as errors:
            source.readline.side_effect = OSError("read failed")
            with patch.object(vault, "serve") as serve:
                with self.assertRaises(SystemExit) as stopped:
                    vault.main()
                serve.assert_not_called()
        self.assertEqual(stopped.exception.code, 1)
        message = "".join(call.args[0] for call in errors.write.call_args_list)
        self.assertIn("Spool vault: could not read startup input", message)
        self.assertIn("check the input pipe and try again", message)

    def test_a_closed_output_pipe_at_startup_exits_with_a_clear_message(self):
        with patch.object(sys, "stdin") as source, patch.object(sys, "stderr") as errors, \
             patch.object(sys, "stdout") as output, patch.object(vault, "serve"), \
             patch.object(vault.threading, "Thread"):
            source.readline.return_value = '{"keys":[]}\n'
            source.read.return_value = ""
            output.flush.side_effect = BrokenPipeError
            with self.assertRaises(SystemExit) as stopped:
                vault.main()
        self.assertEqual(stopped.exception.code, 1)
        message = "".join(call.args[0] for call in errors.write.call_args_list)
        self.assertIn("Spool vault: could not report its port", message)
        self.assertIn("check the output pipe and restart it", message)

    def test_a_closed_stdout_at_startup_exits_with_a_clear_message(self):
        with tempfile.TemporaryFile(mode="w+") as output:
            output.close()
            with patch.object(sys, "stdin") as source, patch.object(sys, "stderr") as errors, \
                 patch.object(sys, "stdout", output), patch.object(vault, "serve"), \
                 patch.object(vault.threading, "Thread"):
                source.readline.return_value = '{"keys":[]}\n'
                source.read.return_value = ""
                with self.assertRaises(SystemExit) as stopped:
                    vault.main()
        self.assertEqual(stopped.exception.code, 1)
        message = "".join(call.args[0] for call in errors.write.call_args_list)
        self.assertIn("Spool vault: could not report its port", message)
        self.assertIn("check the output pipe and restart it", message)

    def test_input_after_startup_is_discarded_in_bounded_chunks(self):
        with patch.object(sys, "stdin") as source, patch.object(sys, "stdout"), \
             patch.object(vault, "serve"), patch.object(vault.threading, "Thread"):
            source.readline.return_value = '{"keys":[]}\n'
            source.read.side_effect = ["x" * vault.CHUNK, "more", ""]
            vault.main()
        self.assertEqual(source.read.call_count, 3)
        for call in source.read.call_args_list:
            self.assertEqual(call.args, (vault.CHUNK,))

    def test_a_failed_input_read_after_startup_exits_with_a_clear_message(self):
        with patch.object(sys, "stdin") as source, patch.object(sys, "stderr") as errors, \
             patch.object(sys, "stdout"), patch.object(vault, "serve"), \
             patch.object(vault.threading, "Thread"):
            source.readline.return_value = '{"keys":[]}\n'
            source.read.side_effect = OSError("read failed")
            with self.assertRaises(SystemExit) as stopped:
                vault.main()
        self.assertEqual(stopped.exception.code, 1)
        message = "".join(call.args[0] for call in errors.write.call_args_list)
        self.assertIn("Spool vault: input pipe failed", message)
        self.assertIn("the vault stopped; check the pipe and restart it", message)

    def test_invalid_utf8_after_startup_exits_with_a_clear_message(self):
        with patch.object(sys, "stdin") as source, patch.object(sys, "stderr") as errors, \
             patch.object(sys, "stdout"), patch.object(vault, "serve"), \
             patch.object(vault.threading, "Thread"):
            source.readline.return_value = '{"keys":[]}\n'
            source.read.side_effect = UnicodeDecodeError("utf-8", b"\xff", 0, 1, "invalid start byte")
            with self.assertRaises(SystemExit) as stopped:
                vault.main()
        self.assertEqual(stopped.exception.code, 1)
        message = "".join(call.args[0] for call in errors.write.call_args_list)
        self.assertIn("Spool vault: input pipe failed", message)
        self.assertIn("the vault stopped; check the pipe and restart it", message)

    def test_unreadable_startup_config_exits_with_a_clear_message(self):
        with patch.object(sys, "stdin") as source, patch.object(sys, "stderr") as errors:
            source.readline.side_effect = UnicodeDecodeError("utf-8", b"\xff", 0, 1, "invalid start byte")
            with self.assertRaises(SystemExit) as stopped:
                vault.main()
        self.assertEqual(stopped.exception.code, 1)
        message = "".join(call.args[0] for call in errors.write.call_args_list)
        self.assertIn("Spool vault: expected one line of JSON with a keys list", message)

    def test_malformed_startup_config_exits_with_a_clear_message(self):
        path = Path(vault.__file__)
        for bad in ("", "not json\n", "{}\n", '{"keys": "bad"}\n', '{"keys": [{}]}\n'):
            with self.subTest(bad=bad):
                result = subprocess.run(
                    [sys.executable, "-I", "-S", "-B", path],
                    input=bad,
                    capture_output=True,
                    text=True,
                    timeout=5,
                )
                self.assertEqual(result.returncode, 1)
                self.assertIn("Spool vault:", result.stderr)
                self.assertNotIn("Traceback", result.stderr)

    def test_an_unencodable_key_is_refused_before_opening_a_port(self):
        key = {"name": "KEY", "secret": "\ud800", "ticket": TICKET,
               "hosts": ["api.example.com"], "mark": str(self.mark)}
        result = subprocess.run(
            [sys.executable, "-I", "-S", "-B", Path(vault.__file__)],
            input=json.dumps({"keys": [key]}) + "\n",
            capture_output=True,
            text=True,
            timeout=5,
        )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, "")
        self.assertIn("Spool vault: expected one line of JSON with a keys list", result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_an_unencodable_key_name_is_refused_before_opening_a_port(self):
        key = {"name": "\ud800", "secret": SECRET, "ticket": TICKET,
               "hosts": ["api.example.com"], "mark": str(self.mark)}
        result = subprocess.run(
            [sys.executable, "-I", "-S", "-B", Path(vault.__file__)],
            input=json.dumps({"keys": [key]}) + "\n",
            capture_output=True,
            text=True,
            timeout=5,
        )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, "")
        self.assertIn("Spool vault: expected one line of JSON with a keys list", result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_an_empty_stand_in_exits_with_a_clear_message(self):
        key = {"name": "KEY", "secret": SECRET, "ticket": "",
               "hosts": ["api.example.com"], "mark": str(self.mark)}
        result = subprocess.run(
            [sys.executable, "-I", "-S", "-B", Path(vault.__file__)],
            input=json.dumps({"keys": [key]}) + "\n",
            capture_output=True,
            text=True,
            timeout=5,
        )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, "")
        self.assertIn("KEY needs a nonempty stand-in", result.stderr)
        self.assertIn("assign one and restart the vault", result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_keys_that_share_a_stand_in_exit_with_a_clear_message(self):
        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET,
               "hosts": ["api.example.com"], "mark": str(self.mark)}
        other = {**key, "name": "OTHER", "secret": "other-secret"}
        result = subprocess.run(
            [sys.executable, "-I", "-S", "-B", Path(vault.__file__)],
            input=json.dumps({"keys": [key, other]}) + "\n",
            capture_output=True,
            text=True,
            timeout=5,
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("share a stand-in", result.stderr)
        self.assertIn("assign a different stand-in to each key and restart the vault", result.stderr)
        self.assertNotIn("Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
