"""Offline tests of the push that wakes a phone. A server on this computer stands in for Apple's."""
from base64 import urlsafe_b64decode
import http.client
from http.server import BaseHTTPRequestHandler, HTTPServer
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from threading import Thread
import unittest
from unittest.mock import patch

import push

OPENSSL = shutil.which("openssl")
APPLE, GOOGLE = "https://web.push.apple.com", "https://fcm.googleapis.com"


def raw(text):
    return urlsafe_b64decode(text + "=" * (-len(text) % 4))


@unittest.skipUnless(OPENSSL, "needs openssl")
class Push(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name) / "push"

    def holds(self, file, signed):
        """Whether openssl itself accepts the signature of a token."""
        said, signature = signed.rsplit(".", 1)
        # Back into the form that openssl writes, where a number is never negative.
        numbers = b""
        for half in (raw(signature)[:32], raw(signature)[32:]):
            half = half.lstrip(b"\0")
            half = b"\0" + half if half[0] > 127 else half
            numbers += bytes([2, len(half)]) + half
        public, proof = self.folder / "public.pem", self.folder / "proof"
        proof.write_bytes(bytes([48, len(numbers)]) + numbers)
        subprocess.run([OPENSSL, "ec", "-in", file, "-pubout", "-out", public], check=True, stderr=subprocess.DEVNULL)
        done = subprocess.run([OPENSSL, "dgst", "-sha256", "-verify", public, "-signature", proof],
            input=said.encode(), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        return done.returncode == 0

    def test_a_token_says_who_sent_it_and_to_whom_and_openssl_accepts_it(self):
        file, public = push.key(OPENSSL, self.folder)
        self.assertEqual((len(raw(public)), raw(public)[0]), (65, 4))
        self.assertEqual(push.key(OPENSSL, self.folder), (file, public), "the key is made once")
        if os.name != "nt":
            self.assertEqual(file.stat().st_mode & 0o777, 0o600)
        # A number with zeros in front is rare, so look at a few.
        for now in range(1000, 1012):
            signed = push.token(OPENSSL, file, APPLE, now)
            head, claims, _ = signed.split(".")
            self.assertEqual(json.loads(raw(head)), {"typ": "JWT", "alg": "ES256"})
            self.assertEqual(json.loads(raw(claims)),
                {"aud": APPLE, "exp": now + 12 * 3600, "sub": "https://github.com/ashlrai/spool"})
            self.assertTrue(self.holds(file, signed))
        self.assertFalse(self.holds(file, signed.replace(claims, claims[::-1])))

    def test_a_short_number_of_a_signature_is_filled_up(self):
        self.assertEqual(push.plain(b"\x30\x07\x02\x01\x05\x02\x02\x00\x80"), b"\0" * 31 + b"\x05" + b"\0" * 31 + b"\x80")

    def test_a_token_is_used_again_for_hours_and_never_for_another_service(self):
        file, _ = push.key(OPENSSL, self.folder)
        ask = lambda now, *to: push.tokens(OPENSSL, self.folder, file, to, now)
        first = ask(1000, APPLE)
        both = ask(1000 + 5 * 3600, APPLE, GOOGLE)
        self.assertEqual(both[APPLE], first[APPLE])
        self.assertNotEqual(both[GOOGLE], first[APPLE])
        self.assertNotEqual(ask(1000 + 7 * 3600, APPLE)[APPLE], first[APPLE])
        # A clock that was set back, or a file that broke, costs a new one and nothing else.
        self.assertEqual(ask(10, APPLE)[APPLE][1], 10)
        (self.folder / "tokens.json").write_text("[")
        self.assertEqual(ask(20, APPLE)[APPLE][1], 20)

    def test_a_push_is_empty_and_says_which_phone_is_gone(self):
        came, answers = [], {"/new": 201, "/gone": 410, "/unknown": 404, "/busy": 429, "/moved": 307}

        class Service(BaseHTTPRequestHandler):
            def do_POST(self):
                body = self.rfile.read(int(self.headers["Content-Length"]))
                came.append((self.path, body, self.headers))
                self.send_response(answers[self.path.split("?")[0]])
                self.send_header("Location", "/new")
                self.send_header("Content-Length", "0")
                self.end_headers()

            def log_message(self, *_):
                pass

        server = HTTPServer(("127.0.0.1", 0), Service)
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        hosts = []

        def connect(host):
            hosts.append(host)
            if host == "down.push.apple.com":
                return http.client.HTTPConnection("127.0.0.1", 1, timeout=2)
            return http.client.HTTPConnection("127.0.0.1", server.server_port, timeout=10)

        to = {path[1:]: APPLE + path for path in answers}
        to.update(query=GOOGLE + "/new?a=1", down="https://down.push.apple.com/x")
        asked = {"openssl": OPENSSL, "folder": str(self.folder), "to": to}
        out = io.StringIO()
        with patch.object(push, "connect", connect), patch("sys.stdin", io.StringIO(json.dumps(asked))), patch("sys.stdout", out):
            push.main()
        said = json.loads(out.getvalue())
        self.assertEqual(said["to"], {"new": "sent", "gone": "gone", "unknown": "gone", "busy": "failed",
            "moved": "failed", "query": "sent", "down": "failed"})
        self.assertEqual(sorted(path for path, _, _ in came), sorted([*answers, "/new?a=1"]), "a redirect is not followed")
        self.assertEqual(set(hosts), {"web.push.apple.com", "fcm.googleapis.com", "down.push.apple.com"})
        for _, body, headers in came:
            self.assertEqual(body, b"")
            self.assertEqual((headers["Topic"], headers["Urgency"], headers["TTL"]), ("inbox", "high", "86400"))
            self.assertRegex(headers["Authorization"], rf"^vapid t=[\w-]+\.[\w-]+\.[\w-]+, k={said['key']}$")

    def test_only_the_key_is_made_when_nobody_is_to_be_woken(self):
        asked, out = {"openssl": OPENSSL, "folder": str(self.folder), "to": {}}, io.StringIO()
        with patch.object(push, "connect", side_effect=AssertionError), patch("sys.stdin", io.StringIO(json.dumps(asked))), patch("sys.stdout", out):
            push.main()
        self.assertEqual(json.loads(out.getvalue()), {"key": push.key(OPENSSL, self.folder)[1], "to": {}})


if __name__ == "__main__":
    unittest.main()
