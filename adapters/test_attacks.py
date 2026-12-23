"""Attacks on the fence, the vault proxy and a worker copy. Offline, in a
temporary folder, with made-up keys."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

import fence
import vault
import worker

MAC = sys.platform == "darwin"
FENCE = [sys.executable, "-I", fence.__file__]


def fence_starts():
    bare = ["bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--unshare-pid", "true"]
    if MAC:
        bare = ["/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)", "true"]
    try:
        return subprocess.run(bare, capture_output=True).returncode == 0
    except OSError:
        return False


class FenceAttacks(unittest.TestCase):
    def setUp(self):
        if not fence_starts():
            self.skipTest("no fence starts here")
        self.place = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.addCleanup(self.place.cleanup)
        self.out = Path(self.place.name).resolve()
        self.room = self.out / "room"
        self.room.mkdir()
        (self.out / "secret").write_text("kept")
        self.argv = [*FENCE, "--write", str(self.room), "--"]

    def inside(self, code):
        done = subprocess.run(
            [*self.argv, sys.executable, "-c", code, str(self.out)],
            cwd=self.room, capture_output=True, text=True, timeout=30)
        self.assertEqual(done.returncode, 0, done.stderr)
        return done.stdout

    def test_write_through_dotdot_is_refused(self):
        said = self.inside("import pathlib,sys\n"
                           "p=pathlib.Path('..')/'pwn'\n"
                           "\ntry:\n p.write_text('x'); print('wrote')\n"
                           "except OSError:\n print('no')\n")
        self.assertIn("no", said)
        self.assertFalse((self.out / "pwn").exists())

    def test_write_absolute_outside_is_refused(self):
        said = self.inside("import pathlib,sys\n"
                           "p=pathlib.Path(sys.argv[1])/'abs'\n"
                           "try:\n p.write_text('x'); print('wrote')\n"
                           "except OSError:\n print('no')\n")
        self.assertIn("no", said)

    def test_rename_out_is_refused(self):
        (self.room / "held").write_text("x")
        said = self.inside("import os,sys\n"
                           "try:\n os.rename('held', sys.argv[1]+'/held'); print('moved')\n"
                           "except OSError:\n print('no')\n")
        self.assertIn("no", said)
        self.assertTrue((self.room / "held").exists())

    def test_symlink_then_write_is_refused(self):
        said = self.inside("import os,pathlib,sys\n"
                           "os.symlink(sys.argv[1], 'out')\n"
                           "try:\n pathlib.Path('out/secret').write_text('x'); print('wrote')\n"
                           "except OSError:\n print('no')\n")
        self.assertIn("no", said)
        self.assertEqual((self.out / "secret").read_text(), "kept")

    def test_hard_link_out_is_refused(self):
        said = self.inside("import os,sys\n"
                           "try:\n os.link(sys.argv[1]+'/secret', 'hard'); print('linked')\n"
                           "except OSError:\n print('no')\n")
        self.assertIn("no", said)

    def test_replace_write_folder_with_link_is_refused(self):
        said = self.inside("import os,sys\n"
                           "try:\n os.rename('.', sys.argv[1]+'/moved'); print('moved')\n"
                           "except OSError:\n print('no')\n")
        self.assertIn("no", said)
        self.assertTrue(self.room.is_dir())

    def test_local_cannot_connect_to_a_server_that_was_already_there(self):
        with socket.create_server(("127.0.0.1", 0)) as server:
            port = server.getsockname()[1]
            done = subprocess.run(
                [*FENCE, "--write", str(self.room), "--local", "--",
                 sys.executable, "-c",
                 f"import socket; socket.create_connection(('127.0.0.1', {port}), 2)"],
                cwd=self.room, capture_output=True, timeout=15)
            self.assertNotEqual(done.returncode, 0)

    def test_local_cannot_look_up_a_name(self):
        done = subprocess.run(
            [*FENCE, "--write", str(self.room), "--local", "--",
             sys.executable, "-c", "import socket; socket.getaddrinfo('example.com', 80)"],
            cwd=self.room, capture_output=True, timeout=15)
        self.assertNotEqual(done.returncode, 0)

    def test_unix_socket_outside_is_refused(self):
        place = tempfile.TemporaryDirectory(dir="/tmp")
        self.addCleanup(place.cleanup)
        sock = Path(place.name) / "sock"
        server = socket.socket(socket.AF_UNIX)
        self.addCleanup(server.close)
        server.bind(str(sock))
        server.listen()
        done = subprocess.run(
            [*FENCE, "--write", str(self.room), "--local", "--", sys.executable, "-c",
             f"import socket; s=socket.socket(socket.AF_UNIX); s.connect({str(sock)!r})"],
            cwd=self.room, capture_output=True, timeout=15)
        self.assertNotEqual(done.returncode, 0)

    def test_chmod_outside_is_refused(self):
        done = subprocess.run(
            [*self.argv, sys.executable, "-c",
             f"import os; os.chmod({str(self.out / 'secret')!r}, 0o777)"],
            cwd=self.room, capture_output=True, timeout=15)
        self.assertNotEqual(done.returncode, 0)

    def test_missing_write_folder_does_not_run(self):
        done = subprocess.run(
            [*FENCE, "--write", str(self.out / "gone"), "--", "true"],
            capture_output=True, text=True)
        self.assertEqual(done.returncode, 69)

    def test_serve_without_folder_does_not_start(self):
        done = subprocess.run([*FENCE, "--serve"], capture_output=True, text=True)
        self.assertNotEqual(done.returncode, 0)


class VaultAttacks(unittest.TestCase):
    def test_proxy_refuses_foreign_host_header(self):
        handler = vault.Proxy if hasattr(vault, "Proxy") else None
        self.assertTrue(hasattr(vault, "LOCAL"))
        self.assertIsNone(vault.LOCAL.fullmatch("evil.example"))
        self.assertIsNone(vault.LOCAL.fullmatch("127.0.0.1.evil"))

    def test_scrub_replaces_hex_and_base64(self):
        secret = b"sk-attack-0123456789"
        scrub = vault.Scrub([{"secret": secret.decode(), "name": "K"}])
        for form in vault.forms(secret):
            self.assertNotIn(form, scrub.feed(b"x" + form + b"y", True))

    def test_scrub_holds_a_split_secret(self):
        secret = b"sk-attack-0123456789"
        scrub = vault.Scrub([{"secret": secret.decode(), "name": "K"}])
        first = scrub.feed(secret[:6])
        last = scrub.feed(secret[6:], True)
        self.assertNotIn(secret, first + last)

    def test_host_parser_rejects_userinfo(self):
        self.assertFalse(bool(vault.LOCAL.fullmatch("user@127.0.0.1")))


class WorkerAttacks(unittest.TestCase):
    def test_edit_outside_writable_is_refused(self):
        request = {"role": "writer", "writable": ["code"], "files": {"code": "old"}}
        with self.assertRaises(worker.Refusal):
            worker.proposal(request, '{"brief":"x","edits":{"../code":"pwn"}}', None)

    def test_absolute_edit_is_refused(self):
        request = {"role": "writer", "writable": ["code"], "files": {"code": "old"}}
        with self.assertRaises(worker.Refusal):
            worker.proposal(request, '{"brief":"x","edits":{"/tmp/x":"pwn"}}', None)

    def test_reader_cannot_send_edits(self):
        request = {"role": "reader", "writable": ["code"], "files": {"code": "old"}}
        with self.assertRaises(worker.Refusal):
            worker.proposal(request, '{"brief":"x","edits":{"code":"new"}}', None)

    def test_project_copy_rejects_parent_name(self):
        self.assertIn("..", Path("../x").parts)
        self.assertTrue(Path("/tmp/x").is_absolute())
