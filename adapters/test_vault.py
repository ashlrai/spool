"""The key reaches the one service it is for, and nothing else sees it."""
import base64
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import sys
import threading
import unittest
from unittest.mock import patch

import vault

SECRET, TICKET = "sk-real-0123456789", "spool-stand-in-abc"


class Service(BaseHTTPRequestHandler):
    """Says what it was sent. A careless service would quote the key too."""

    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self):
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
        if self.path == "/moved":
            self.send_response(302)
            host = self.headers["Host"]
            self.send_header("Location", f"http://{host}/next?k={SECRET}")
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


class VaultTests(unittest.TestCase):
    def setUp(self):
        self.service = ThreadingHTTPServer(("127.0.0.1", 0), Service)
        self.service.heard = threading.Event()
        self.host = f"127.0.0.1:{self.service.server_port}"
        other = {"name": "OTHER", "secret": "other-secret", "ticket": "spool-other", "hosts": ["api.other.dev"]}
        key = {"name": "KEY", "secret": SECRET, "ticket": TICKET, "hosts": [self.host]}
        self.door = vault.serve([key, other])
        for server in (self.service, self.door):
            threading.Thread(target=server.serve_forever, args=(0.01,), daemon=True).start()
            self.addCleanup(server.server_close)
            self.addCleanup(server.shutdown)

    def ask(self, path=None, method="GET", body=None, **headers):
        conn = http.client.HTTPConnection("127.0.0.1", self.door.server_port, timeout=10)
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

    def test_other_headers_and_name_and_password_pairs_work_too(self):
        self.ask(x_api_key=TICKET).read()
        self.assertEqual(self.service.seen["x-api-key"], SECRET)
        pair = lambda key: "Basic " + base64.b64encode(f"git:{key}".encode()).decode()
        self.ask(Authorization=pair(TICKET)).read()
        self.assertEqual(self.service.seen["authorization"], pair(SECRET))
        self.assertEqual(self.ask(Authorization="Basic %%%").status, 400)

    def test_uploads_of_unknown_length_and_empty_answers(self):
        reply = self.ask(method="POST", body=iter([b"ab", b"cd" * 40000]), Authorization=TICKET)
        self.assertEqual(json.loads(reply.read())["body"], "ab" + "cd" * 40000)
        reply = self.ask(method="HEAD", Authorization=TICKET)
        self.assertEqual((reply.status, reply.read()), (200, b""))

    def test_answers_arrive_as_they_are_written_without_the_key(self):
        reply = self.ask(f"/{self.host}/slow", Authorization=TICKET)
        self.assertEqual(reply.read1(), b"data: one\n\n")
        self.service.heard.set()
        self.assertEqual(reply.read(), b"data: [KEY] end sk-r")

    def test_a_moved_page_stays_behind_the_door(self):
        moved = self.ask(f"/{self.host}/moved", Authorization=TICKET).headers["Location"]
        self.assertEqual(moved, f"http://127.0.0.1:{self.door.server_port}/{self.host}/next?k=[KEY]")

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

    def test_only_this_computer_is_reached_without_tls(self):
        for host in ("api.example.com", "localhost.evil.example", "127.0.0.1.evil.example"):
            self.assertIsInstance(vault.connect(host), http.client.HTTPSConnection)
        self.assertNotIsInstance(vault.connect("localhost:8124"), http.client.HTTPSConnection)

    def test_a_service_that_is_down_says_so_without_details(self):
        with patch.object(vault, "connect", side_effect=OSError(SECRET)):
            reply = self.ask(Authorization=TICKET)
        self.assertEqual((reply.status, b"could not be reached" in reply.read()), (502, True))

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


if __name__ == "__main__":
    unittest.main()
