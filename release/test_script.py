"""The installers in one line, each on its own system. A stand-in answers for the release page."""

import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import platform
import subprocess
import tempfile
from threading import Thread
import unittest

from spool_release import PLATFORMS

SITE = Path(__file__).resolve().parents[1] / "site"
WINDOWS = os.name == "nt"
HERE = ("aarch64" if platform.machine().lower() in ("arm64", "aarch64") else "x86_64") + {
    "Darwin": "-apple-darwin", "Linux": "-unknown-linux-gnu", "Windows": "-pc-windows-msvc"}[platform.system()]


def named(tag, target):
    return f"spool-{tag}-{target}" + (".exe" if "windows" in target else "")


class ScriptTests(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory(prefix="Spool script ")
        self.addCleanup(room.cleanup)
        self.root = Path(room.name).resolve()
        self.to = self.root / "to"
        self.program = self.to / ("spool.exe" if WINDOWS else "spool")
        self.tools = self.root / "tools"
        self.tools.mkdir()
        self.files = files = {}

        class Page(BaseHTTPRequestHandler):
            def do_GET(self):
                # GitHub sends every download on to another address.
                moved = self.path.startswith("/moved")
                data = files.get(self.path[6:], b"") if moved else b""
                self.send_response(302 if not moved else 200 if data else 404)
                if not moved:
                    self.send_header("Location", "/moved" + self.path)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *_):
                pass

        server = ThreadingHTTPServer(("127.0.0.1", 0), Page)
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.url = f"http://127.0.0.1:{server.server_port}"

    def release(self, tag, program=b'#!/bin/sh\necho "spool $1"\n'):
        if WINDOWS:
            program = (Path(os.environ["SystemRoot"]) / "System32/curl.exe").read_bytes()
        sums = ""
        self.files.clear()
        for target in PLATFORMS:
            name = named(tag, target)
            data = program + b"# " + name.encode() + b"\n"
            self.files[f"/download/{tag}/{name}"] = data
            sums += f"{hashlib.sha256(data).hexdigest()}  {name}\n{'0' * 64}  S{name[1:]}.zip\n"
        self.files["/latest/download/SHA256SUMS"] = sums.encode()

    def install(self, part=1.0, path=""):
        script = (SITE / ("install.ps1" if WINDOWS else "install.sh")).read_text(encoding="utf-8")
        script = script[:int(len(script) * part)]
        env = dict(os.environ, HOME=str(self.root), SPOOL_RELEASES=self.url, SPOOL_INSTALL_DIR=str(self.to),
                   PATH=os.pathsep.join([str(self.tools), path, os.environ["PATH"]]))
        if WINDOWS:
            (self.root / "script").write_text(script, encoding="utf-8")
            argv = ["powershell", "-NoProfile", "-Command", f"Get-Content -Raw '{self.root / 'script'}' | iex"]
            return subprocess.run(argv, env=env, capture_output=True, text=True, timeout=120, check=False)
        return subprocess.run(["sh"], input=script, env=env, capture_output=True, text=True, timeout=60, check=False)

    def installed(self, tag, target=HERE):
        self.assertEqual(self.program.read_bytes(), self.files[f"/download/{tag}/{named(tag, target)}"])

    def test_it_installs_and_updates_the_file_for_this_system(self):
        self.release("v9.8.7")
        done = self.install()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.installed("v9.8.7")
        self.assertIn("Downloading Spool 9.8.7", done.stdout)
        self.assertIn(str(self.program), done.stdout)
        self.release("v9.9.0")
        done = self.install(path=str(self.to))
        self.assertEqual(done.returncode, 0, done.stderr)
        self.installed("v9.9.0")
        self.assertNotIn("path", done.stdout)
        self.assertTrue(os.access(self.program, os.X_OK))
        self.assertEqual({p.name for p in self.to.iterdir()} - {"spool.old.exe"}, {self.program.name})

    def test_the_same_line_again_changes_nothing(self):
        self.release("v9.8.7")
        self.install()
        os.utime(self.program, (1, 1))
        done = self.install()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("Spool 9.8.7 is already here", done.stdout)
        # Whoever runs it again often did not find Spool the first time. The
        # computer of this test can have another one, which gets other words.
        self.assertIn("your path", done.stdout)
        self.assertEqual(self.program.stat().st_mtime, 1)
        self.installed("v9.8.7")
        self.assertEqual([p.name for p in self.to.iterdir()], [self.program.name])

    def test_a_wrong_or_missing_file_changes_nothing(self):
        self.release("v9.8.7")
        self.install()
        self.release("v9.9.0")
        file = f"/download/v9.9.0/{named('v9.9.0', HERE)}"
        good, self.files[file] = self.files[file], b"something else"
        done = self.install()
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("does not match its checksum", " ".join(done.stderr.split()))
        for missing in (file, "/latest/download/SHA256SUMS"):
            del self.files[missing]
            self.assertNotEqual(self.install().returncode, 0)
        self.release("v9.8.7")
        self.installed("v9.8.7")
        self.assertNotEqual(good, self.program.read_bytes())

    def test_half_of_the_script_does_nothing(self):
        self.release("v9.8.7")
        for part in (0.4, 0.7, 0.95):
            self.assertNotEqual(self.install(part).returncode, 0, part)
        self.assertFalse(self.to.exists())

    @unittest.skipIf(WINDOWS, "asks for the system in another way")
    def test_every_system_gets_its_own_file(self):
        self.release("v9.8.7")
        for system, silicon, target in (
                ("Darwin arm64", 1, "aarch64-apple-darwin"), ("Darwin x86_64", 0, "x86_64-apple-darwin"),
                ("Darwin x86_64", 1, "aarch64-apple-darwin"), ("Linux x86_64", 0, "x86_64-unknown-linux-gnu"),
                ("Linux aarch64", 0, "aarch64-unknown-linux-gnu"), ("FreeBSD amd64", 0, None)):
            name, cpu = system.split()
            for tool, says in (("uname", f'[ "$1" = -s ] && echo {name} || echo {cpu}'), ("sysctl", f"echo {silicon}")):
                (self.tools / tool).write_text(f"#!/bin/sh\n{says}\n")
                (self.tools / tool).chmod(0o755)
            done = self.install()
            if target:
                self.assertEqual(done.returncode, 0, done.stderr)
                self.installed("v9.8.7", target)
            else:
                self.assertIn("There is no download for FreeBSD on amd64", done.stderr)

    @unittest.skipIf(WINDOWS, "needs a program that does not start")
    def test_a_file_that_cannot_run_here_is_not_installed(self):
        self.release("v9.8.7", b"#!/bin/sh\nexit 1\n")
        done = self.install()
        self.assertIn("This system cannot run the download", done.stderr)
        self.assertFalse(self.program.exists())


if __name__ == "__main__":
    unittest.main()
