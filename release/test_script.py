"""The installers in one line, each on its own system. A stand-in answers for the release page."""

import gzip
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import os
from pathlib import Path
import platform
import re
import shlex
import subprocess
import sys
import tempfile
from threading import Thread
import time
import unittest
from unittest.mock import patch
import zipfile

import install as updater
from spool_release import PLATFORMS

SITE = Path(__file__).resolve().parents[1] / "site"
WINDOWS = os.name == "nt"
MAC = sys.platform == "darwin"
HERE = ("aarch64" if platform.machine().lower() in ("arm64", "aarch64") else "x86_64") + {
    "Darwin": "-apple-darwin", "Linux": "-unknown-linux-gnu", "Windows": "-pc-windows-msvc"}[platform.system()]


# Windows as the installer meets it. A file is the installed app, so that no test
# starts a setup program or touches the registry.
WINDOWS_TOOLS = """
function Get-Process { if (Test-Path "$env:HOME\\runs") { 'spool-desktop' } }
function Get-ItemProperty { @{ DisplayVersion = Get-Content "$env:HOME\\app" -ErrorAction SilentlyContinue } }
function Start-Process($Path, $With, [switch]$Wait, [switch]$PassThru) {
  if ($With -ne '/S' -or -not $Wait) { throw 'It would ask, or not be ready.' }
  Copy-Item $Path "$env:HOME\\app"
  @{ ExitCode = 0 }
}
"""


def named(tag, target):
    return f"spool-{tag}-{target}" + (".exe" if "windows" in target else "")


def package(tag, target):
    """The name of the app for a system, and a stand-in for it that knows its version."""
    kind, ending = PLATFORMS[target]
    data = tag[1:].encode()
    if kind == "app":
        file = io.BytesIO()
        with zipfile.ZipFile(file, "w") as archive:
            program = zipfile.ZipInfo("Spool.app/Contents/MacOS/spool")
            program.external_attr = 0o100755 << 16
            archive.writestr(program, f"#!/bin/sh\necho spool {tag[1:]}\n")
        data = file.getvalue()
    return f"Spool-{tag}-{target}{ending}", data


class ScriptTests(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory(prefix="Spool script ")
        self.addCleanup(room.cleanup)
        self.root = Path(room.name).resolve()
        self.to = self.root / "to"
        self.program = self.to / ("spool.exe" if WINDOWS else "spool")
        self.tools = self.root / "tools"
        self.tools.mkdir()
        # Whoever runs this test may have the app open, or in the folder for all.
        self.tool("pgrep", "[ -e ~/runs ]")
        self.everyone = self.root / "everyone"
        self.apps = self.root / "Applications"
        self.target = HERE
        self.files = files = {}
        self.requests = requests = []

        class Page(BaseHTTPRequestHandler):
            def do_GET(self):
                requests.append(self.path)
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
        Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True).start()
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
            assets = [(name, data), package(tag, target)]
            if target.endswith("-unknown-linux-gnu"):
                assets.append((name + ".gz", gzip.compress(data, compresslevel=1, mtime=0)))
            for asset_name, asset_data in assets:
                self.files[f"/download/{tag}/{asset_name}"] = asset_data
                sums += f"{hashlib.sha256(asset_data).hexdigest()}  {asset_name}\n"
        self.files["/latest/download/SHA256SUMS"] = sums.encode()

    def tool(self, name, says):
        """Stand in for a program of a Unix system."""
        (self.tools / name).write_text(f"#!/bin/sh\n{says}\n")
        (self.tools / name).chmod(0o755)

    def install(self, part=1.0, path="", app=None, stderr=subprocess.PIPE, tools="", cwd=None):
        script = (SITE / ("install.ps1" if WINDOWS else "install.sh")).read_text(encoding="utf-8")
        script = script[:int(len(script) * part)].replace("=/Applications", "=" + shlex.quote(str(self.everyone)))
        env = dict(os.environ, HOME=str(self.root), SPOOL_RELEASES=self.url, SPOOL_INSTALL_DIR=str(self.to),
                   PATH=os.pathsep.join([str(self.tools), path, os.environ["PATH"]]))
        if WINDOWS:
            (self.root / "script").write_text(WINDOWS_TOOLS + tools + script, encoding="utf-8")
            if app:
                env["SPOOL_APP"] = "1"
            argv = ["powershell", "-NoProfile", "-Command", f"Get-Content -Raw '{self.root / 'script'}' | iex"]
            return subprocess.run(argv, env=env, capture_output=True, text=True, timeout=120, check=False)
        argv = ["sh", "-s", "--", app] if app else ["sh"]
        return subprocess.run(argv, input=script, env=env, cwd=cwd, stdout=subprocess.PIPE, stderr=stderr, text=True,
                              timeout=60, check=False)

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

    @unittest.skipIf(WINDOWS, "uses the shells of Unix")
    def test_the_line_for_the_path_lasts_beyond_this_terminal(self):
        self.release("v9.8.7")
        # The computer of this test can have a Spool, which gets other words.
        plain = "/usr/bin:/bin:/usr/sbin:/sbin"
        for shell, system, there, profile in (
            ("zsh", "Darwin", (), ".zshrc"),
            ("bash", "Linux", (), ".bashrc"),
            ("bash", "Darwin", (), ".bash_profile"),
            ("bash", "Darwin", (".profile",), ".profile"),
            ("bash", "Darwin", (".profile", ".bash_profile"), ".bash_profile"),
            ("dash", "Linux", (), ".profile"),
        ):
            with self.subTest(shell=shell, system=system, there=there):
                for name in (".zshrc", ".bashrc", ".bash_profile", ".profile"):
                    (self.root / name).unlink(missing_ok=True)
                for name in there:
                    (self.root / name).write_text("before=1\n")
                machine = "arm64" if system == "Darwin" else "x86_64"
                self.tool("uname", f'[ "$1" = -m ] && echo {machine} || echo {system}')
                with patch.dict(os.environ, PATH=plain, SHELL=f"/bin/{shell}"):
                    done = self.install()
                self.assertEqual(done.returncode, 0, done.stderr)
                lasting = re.search("^Add it to your path for each new terminal: (.*)$", done.stdout, re.M)[1]
                now = re.search("^In this one: (.*)$", done.stdout, re.M)[1]
                env = {"HOME": str(self.root), "PATH": plain}
                subprocess.run(["sh", "-c", lasting], env=env, check=True)
                self.assertEqual((self.root / profile).read_text(), "before=1\n" * (profile in there) + now + "\n")
                for line in (now, f". ~/{profile}"):
                    said = subprocess.run(["sh", "-c", f"{line}; command -v spool"], env=env, capture_output=True,
                                          text=True, check=True)
                    self.assertEqual(said.stdout.strip(), str(self.program))
        with patch.dict(os.environ, PATH=plain, SHELL="/usr/bin/fish"):
            self.assertIn(f'Add it to your path: fish_add_path "{self.to}"\n', self.install().stdout)

    @unittest.skipIf(WINDOWS, "uses a Unix shell")
    def test_when_another_spool_comes_first_the_path_advice_selects_this_one(self):
        self.release("v9.8.7")
        self.tool("spool", "exit 1")
        with patch.dict(os.environ, SHELL="/bin/bash"):
            done = self.install()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn(f"Another one comes first in your path: {self.tools / 'spool'}", done.stdout)
        now = re.search("^In this one: (.*)$", done.stdout, re.M)
        self.assertIsNotNone(now, done.stdout)
        found = subprocess.check_output(["sh", "-c", f"{now[1]}; command -v spool"],
                                        env={"PATH": f"{self.tools}:/usr/bin:/bin"}, text=True)
        self.assertEqual(found.strip(), str(self.program))

    @unittest.skipUnless(WINDOWS, "the Windows installer needs python.exe")
    def test_windows_demo_advice_requires_python_on_path(self):
        self.release("v9.8.7")
        system = Path(os.environ["SystemRoot"]) / "System32"
        path = os.pathsep.join([str(system), str(system / "WindowsPowerShell/v1.0")])
        with patch.dict(os.environ, PATH=path):
            done = self.install()
            self.assertEqual(done.returncode, 0, done.stderr)
            self.installed("v9.8.7")
            self.assertIn("Python 3.9 or newer on PATH as python.exe", done.stdout)
            self.assertNotIn("spool up spool-demo", done.stdout)
            done = self.install(path=str(Path(sys.executable).parent))
            self.assertEqual(done.returncode, 0, done.stderr)
            self.assertIn("spool up spool-demo", done.stdout)

    @unittest.skipIf(WINDOWS, "uses the Unix installer")
    def test_a_second_demo_leaves_the_first_alone(self):
        self.release("v9.8.7", b'#!/bin/sh\nif [ "$1" = up ]; then mkdir "$2"; else echo "spool 9.8.7"; fi\n')
        work = self.root / "work here"
        work.mkdir()

        def demo(expected):
            done = self.install(cwd=work)
            self.assertEqual(done.returncode, 0, done.stderr)
            offer = re.search(r"\bspool up (spool-demo(?:-[0-9]+)?)$", done.stdout, re.M)
            self.assertIsNotNone(offer, done.stdout)
            self.assertEqual(offer[1], expected)
            self.assertFalse((work / expected).exists())
            subprocess.run([self.program, "up", offer[1]], cwd=work, check=True)
            self.assertTrue((work / expected).is_dir())

        demo("spool-demo")
        saved = work / "spool-demo" / "result"
        saved.write_text("keep")
        demo("spool-demo-2")
        (work / "spool-demo-3").write_text("file")
        (work / "spool-demo-4").symlink_to("missing")
        demo("spool-demo-5")
        self.assertEqual(saved.read_text(), "keep")
        self.assertEqual((work / "spool-demo-3").read_text(), "file")
        self.assertTrue((work / "spool-demo-4").is_symlink())

    @unittest.skipIf(WINDOWS, "uses a Unix shell stub")
    def test_older_python_leaves_the_standalone_cli_and_explains_the_demo_requirement(self):
        self.release("v9.8.7")
        self.tool("python3", "exit 1")
        done = self.install()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.installed("v9.8.7")
        self.assertIn("Install Python 3.9 or newer", done.stdout)
        self.assertNotIn("spool up spool-demo", done.stdout)

    @unittest.skipUnless(WINDOWS, "elsewhere one step replaces the program")
    def test_a_new_program_that_cannot_be_moved_there_leaves_the_one_before(self):
        self.release("v9.8.7")
        self.install()
        before = self.program.read_bytes()
        self.release("v9.9.0")
        # The first move puts the old one aside.
        done = self.install(tools="""
$global:moves = 0
function Move-Item {
  $global:moves += 1
  if ($global:moves -eq 2) { throw 'The disk is full' }
  Microsoft.PowerShell.Management\\Move-Item @args
}
""")
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("The disk is full", done.stderr)
        self.assertEqual(self.program.read_bytes(), before)
        self.assertEqual([p.name for p in self.to.iterdir()], [self.program.name])

    @unittest.skipUnless(WINDOWS, "elsewhere one step replaces the program")
    def test_an_older_program_that_still_runs_does_not_stop_the_next_update(self):
        for tag in ("v9.8.7", "v9.9.0"):
            self.release(tag)
            self.install()
        # As with a program that runs, nobody can remove a file that is open like this.
        with (self.to / "spool.old.exe").open("rb"):
            self.release("v9.10.0")
            done = self.install()
            self.assertEqual(done.returncode, 0, done.stderr)
        self.installed("v9.10.0")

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

    def test_a_release_from_before_the_one_here_changes_nothing(self):
        # GitHub names it as the newest for some minutes, and 10 is more than 9.
        self.to.mkdir()
        if WINDOWS:
            code = 'class Spool { static void Main() { System.Console.WriteLine("spool 9.10.0"); } }'
            subprocess.run(["powershell", "-NoProfile", "-Command", f"Add-Type -TypeDefinition '{code}' "
                            f"-OutputType ConsoleApplication -OutputAssembly '{self.program}'"], check=True, timeout=120)
        else:
            self.program.write_text("#!/bin/sh\necho spool 9.10.0\n")
            self.program.chmod(0o755)
        before = self.program.read_bytes()
        self.release("v9.9.0")
        done = self.install()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("Spool 9.10.0 is already here, newer than 9.9.0", done.stdout)
        self.assertNotIn("Downloading", done.stdout)
        self.assertEqual(self.program.read_bytes(), before)

    def test_a_wrong_or_missing_file_changes_nothing(self):
        self.release("v9.8.7")
        self.install()
        self.release("v9.9.0")
        file = f"/download/v9.9.0/{named('v9.9.0', HERE)}"
        if HERE.endswith("-unknown-linux-gnu"):
            file += ".gz"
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

    @unittest.skipIf(WINDOWS, "uses the Windows installer")
    def test_linux_download_prefers_gzip_and_falls_back_for_old_releases(self):
        if not HERE.endswith("-unknown-linux-gnu"):
            self.skipTest("only the Linux command-line asset is compressed")
        self.release("v9.8.7")
        done = self.install()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn(f"/download/v9.8.7/{named('v9.8.7', HERE)}.gz", self.requests)
        self.installed("v9.8.7")

        self.release("v9.9.0")
        compressed = f"/download/v9.9.0/{named('v9.9.0', HERE)}.gz"
        del self.files[compressed]
        checksum = self.files["/latest/download/SHA256SUMS"].decode()
        self.files["/latest/download/SHA256SUMS"] = "".join(
            line for line in checksum.splitlines(keepends=True) if not line.rstrip().endswith(".gz")
        ).encode()
        done = self.install()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.installed("v9.9.0")
        self.assertIn(f"/download/v9.9.0/{named('v9.9.0', HERE)}", self.requests)

    @unittest.skipIf(WINDOWS, "uses the Windows installer")
    def test_linux_rejects_a_compressed_asset_with_the_wrong_unpacked_digest(self):
        if not HERE.endswith("-unknown-linux-gnu"):
            self.skipTest("only the Linux command-line asset is compressed")
        self.release("v9.8.7")
        name = named("v9.8.7", HERE) + ".gz"
        path = f"/download/v9.8.7/{name}"
        bad = gzip.compress(b"not the release executable", compresslevel=1, mtime=0)
        self.files[path] = bad
        sums = self.files["/latest/download/SHA256SUMS"].decode().splitlines()
        self.files["/latest/download/SHA256SUMS"] = "\n".join(
            f"{hashlib.sha256(bad).hexdigest()}  {name}" if line.endswith("  " + name) else line
            for line in sums
        ).encode()
        done = self.install()
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("unpacked download does not match its checksum", " ".join(done.stderr.split()))
        self.assertFalse(self.program.exists())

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
            self.tool("uname", f'[ "$1" = -s ] && echo {name} || echo {cpu}')
            self.tool("sysctl", f"echo {silicon}")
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

    @unittest.skipIf(WINDOWS, "uses a Unix shell stub")
    def test_a_file_that_only_runs_where_it_will_be_is_installed(self):
        # Some servers run nothing from the folder for temporary files.
        self.release("v9.8.7", b'#!/bin/sh\ncase $0 in "$SPOOL_INSTALL_DIR"/*) echo "spool $1" ;; *) exit 126 ;; esac\n')
        done = self.install()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.installed("v9.8.7")
        self.assertEqual([p.name for p in self.to.iterdir()], ["spool"])

    @unittest.skipIf(WINDOWS, "uses a Unix shell stub")
    def test_half_a_file_does_not_stay(self):
        self.release("v9.8.7")
        self.tool("cp", 'head -c 9 "$1" > "$2"; exit 1')
        self.assertIn(f"Cannot write to {self.to}", self.install().stderr)
        self.assertEqual(list(self.to.iterdir()), [])
        # Two lines at once do not write to the same file.
        self.tool("cp", 'echo "$2" >> ~/calls; exec /bin/cp "$@"')
        for _ in range(2):
            self.assertEqual(self.install().returncode, 0)
            self.program.unlink()
        self.assertEqual(len(set((self.root / "calls").read_text().splitlines())), 2)

    @unittest.skipIf(WINDOWS, "uses a Unix shell stub")
    def test_a_line_that_somebody_stops_leaves_nothing(self):
        self.tool("mktemp", "mkdir ~/room && echo ~/room")
        for name in ("INT", "TERM", "HUP"):
            with self.subTest(signal=name):
                self.tool("curl", f"[ -d ~/room ] && touch ~/began; kill -{name} $PPID")
                self.assertNotEqual(self.install().returncode, 0)
                self.assertFalse((self.root / "room").exists())
                (self.root / "began").unlink()

    @unittest.skipIf(WINDOWS, "uses Unix shell stubs")
    def test_what_a_line_that_was_ended_by_force_left_is_put_in_order(self):
        self.target = "aarch64-apple-darwin"
        self.tool("uname", "[ $1 = -s ] && echo Darwin || echo arm64")
        self.tool("ditto", 'python3 -m zipfile -e "$3" "$4" && chmod +x "$4/Spool.app/Contents/MacOS/spool"')
        self.release("v9.8.7")
        self.assertEqual(self.install(app="--app").returncode, 0)
        # It ended after the old app went aside and before the new one came.
        aside, half = self.apps / ".spool-new-AbC123", self.to / ".spool-new-123"
        aside.mkdir()
        (self.apps / "Spool.app").rename(aside / "old")
        half.write_text("half")
        done = self.install(app="--app")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("The app 9.8.7 is already here", done.stdout)
        self.assertEqual(self.app(), "9.8.7")
        # Another line can be at work there, so only what is a day old goes.
        self.assertTrue(aside.exists() and half.exists())
        for path in (aside, half):
            os.utime(path, (time.time() - 2 * 86400,) * 2)
        self.assertEqual(self.install(app="--app").returncode, 0)
        self.assertEqual([p.name for p in self.apps.iterdir()], ["Spool.app"])
        self.assertEqual([p.name for p in self.to.iterdir()], ["spool"])

    @unittest.skipIf(WINDOWS, "a folder has another name there")
    def test_a_folder_where_the_program_goes_is_named(self):
        self.release("v9.8.7")
        self.program.mkdir(parents=True)
        done = self.install()
        self.assertNotEqual(done.returncode, 0)
        self.assertIn(f"{self.program} is a folder", done.stderr)
        self.assertEqual((list(self.program.iterdir()), self.requests), ([], []))

    @unittest.skipIf(WINDOWS, "uses a Unix checksum tool")
    def test_a_missing_checksum_tool_is_named_rather_than_blamed_on_the_download(self):
        self.release("v9.8.7")
        tools = self.root / "plain"
        tools.mkdir()
        needed = (
            "sh", "curl", "gzip", "mktemp", "mkdir", "rm", "mv", "cp", "chmod", "uname",
            "sed", "grep", "sort", "tail", "cat", "id", "python3", "[", "sysctl",
        )
        for name in needed:
            found = next((Path(folder) / name for folder in ("/usr/bin", "/bin", "/usr/sbin", "/sbin")
                          if (Path(folder) / name).exists()), None)
            if found:
                (tools / name).symlink_to(found)
        self.assertFalse((tools / "sha256sum").exists() or (tools / "shasum").exists())
        script = (SITE / "install.sh").read_text(encoding="utf-8")
        env = dict(os.environ, HOME=str(self.root), SPOOL_RELEASES=self.url, SPOOL_INSTALL_DIR=str(self.to),
                   PATH=str(tools), SHELL="/bin/sh")
        done = subprocess.run(["sh"], input=script, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              text=True, timeout=60, check=False)
        self.assertNotEqual(done.returncode, 0, done.stdout + done.stderr)
        text = " ".join((done.stdout + done.stderr).split())
        self.assertNotIn("does not match its checksum", text)
        self.assertRegex(text, r"sha256sum|shasum")
        self.assertFalse(self.program.exists())
        self.assertEqual(self.requests, [])

    @unittest.skipIf(WINDOWS, "the Windows installer has other words")
    def test_a_page_in_place_of_the_release_is_not_a_missing_file(self):
        self.release("v9.8.7")
        self.files["/latest/download/SHA256SUMS"] = b"<html>Sign in to this network</html>"
        done = self.install()
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("Something else answered", done.stderr)
        self.assertNotIn("Build it from source", done.stderr)

    @unittest.skipIf(WINDOWS, "stands in for the tools of a Mac")
    def test_a_mac_without_developer_tools_is_not_asked_to_install_them(self):
        self.release("v9.8.7")
        self.tool("uname", "[ $1 = -s ] && echo Darwin || echo arm64")
        # The python3 there is only a door to a window of Apple.
        with patch.dict(os.environ, PATH="/usr/bin:/bin:/usr/sbin:/sbin"):
            for tools, says in ((0, "See it work" if Path("/usr/bin/python3").exists() else ""), (1, "Install Python 3.9")):
                self.tool("xcode-select", f"exit {tools}")
                done = self.install()
                self.assertEqual(done.returncode, 0, done.stderr)
                self.assertIn(says, done.stdout)

    def app(self):
        """The version of the app that is there."""
        app = self.root / "app"
        if PLATFORMS[self.target][0] == "app":
            app = self.apps / "Spool.app/Contents/MacOS/spool"
            return app.exists() and subprocess.check_output([app, "--version"], text=True).split()[1]
        return app.exists() and app.read_text()

    def linux(self):
        """Debian or Ubuntu, with a file as the installed package."""
        self.target = "x86_64-unknown-linux-gnu"
        self.tool("uname", "[ $1 = -s ] && echo Linux || echo x86_64")
        self.tool("id", "echo 0")
        self.tool("dpkg-query", '[ -e ~/app ] && echo "$3" | sed "s/[$]{Package}/$4/; s/[$]{Version}/$(cat ~/app)/; '
                                's/[$]{db:Status-Status}/${STATE-installed}/"')
        self.tool("apt-get", 'echo "$@" >> ~/calls; [ "$1 $2" = "install -y" ] && cp "$3" ~/app')

    def updates_the_app(self):
        self.release("v9.8.7")
        done = self.install(app="--app")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("The app is here", done.stdout)
        self.assertEqual(self.app(), "9.8.7")
        self.installed("v9.8.7", self.target)
        done = self.install(app="--app")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("The app 9.8.7 is already here", done.stdout)
        self.assertNotIn("Downloading", done.stdout)
        self.release("v9.9.0")
        (self.root / "runs").touch()
        done = self.install(app="--app")
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("Quit Spool", done.stderr)
        self.assertEqual(self.app(), "9.8.7")
        self.installed("v9.9.0", self.target)
        (self.root / "runs").unlink()
        file = f"/download/v9.9.0/{package('v9.9.0', self.target)[0]}"
        good, self.files[file] = self.files[file], b"something else"
        done = self.install(app="--app")
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("does not match its checksum", " ".join(done.stderr.split()))
        self.assertEqual(self.app(), "9.8.7")
        self.files[file] = good
        done = self.install(app="--app")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(self.app(), "9.9.0")
        self.release("v9.8.7")
        self.assertIn("The app 9.9.0 is already here", self.install(app="--app").stdout)
        self.assertEqual(self.app(), "9.9.0")

    @unittest.skipUnless(MAC or WINDOWS, "the test for Debian and Ubuntu follows")
    def test_the_app_comes_when_asked_and_is_updated_by_the_same_line(self):
        self.updates_the_app()
        if MAC:
            self.assertEqual([p.name for p in self.apps.iterdir()], ["Spool.app"])

    @unittest.skipIf(WINDOWS, "stands in for the tools of Debian")
    def test_debian_and_ubuntu_get_a_package(self):
        self.linux()
        self.updates_the_app()
        # Removed, with its settings left behind.
        with patch.dict(os.environ, STATE="config-files"):
            self.assertIn("The app is here", self.install(app="--app").stdout)

    @unittest.skipIf(WINDOWS, "stands in for the tools of Debian")
    def test_the_app_of_somebody_else_does_not_count_as_open(self):
        self.linux()
        self.release("v9.8.7")
        self.tool("pgrep", 'case "$*" in "-u 0 -x spool-desktop") exit 1 ;; esac')
        done = self.install(app="--app")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(self.app(), "9.8.7")

    @unittest.skipIf(WINDOWS, "stands in for the tools of Debian")
    def test_the_system_asks_for_the_password_where_somebody_sees_it(self):
        self.linux()
        self.release("v9.8.7")
        self.tool("pkexec", 'echo pkexec >> ~/calls; exec "$@"')
        for user, free, terminal, asks in ((0, 1, 0, []), (1000, 1, 0, ["sudo"]), (1000, 0, 1, ["sudo"]),
                                           (1000, 0, 0, ["pkexec"])):
            with self.subTest(user=user, free=free, terminal=terminal):
                self.tool("id", f"echo {user}")
                self.tool("sudo", f'[ $1 = -n ] && exit {1 - free}; echo sudo >> ~/calls; exec "$@"')
                screen = os.openpty() if terminal else ()
                done = self.install(app="--app", stderr=screen[1] if screen else subprocess.PIPE)
                for end in screen:
                    os.close(end)
                self.assertEqual(done.returncode, 0, done.stderr)
                calls = (self.root / "calls").read_text().splitlines()
                self.assertEqual(calls[:-1], asks)
                self.assertRegex(calls[-1], "^install -y /.*/Spool-v9.8.7-x86_64-unknown-linux-gnu.deb$")
                (self.root / "calls").unlink()
                (self.root / "app").unlink()

    @unittest.skipIf(WINDOWS, "stands in for the tools of Debian")
    def test_what_cannot_have_the_app_is_left_as_it_is(self):
        self.release("v9.8.7")
        self.assertIn("The only option is --app", self.install(app="--desktop").stderr)
        self.linux()
        (self.tools / "apt-get").unlink()
        (self.tools / "sh").symlink_to("/bin/sh")
        with patch.dict(os.environ, PATH=str(self.tools)):
            self.assertIn("a package for Debian and Ubuntu", self.install(app="--app").stderr)
        self.assertFalse(self.to.exists())

    @unittest.skipUnless(MAC, "needs ditto")
    def test_a_mac_app_that_fails_leaves_the_one_before(self):
        self.release("v9.8.7")
        self.install(app="--app")
        self.release("v9.9.0")
        for tool, says in (("ditto", "exit 1"),
                           ("ditto", '/usr/bin/ditto "$@"; echo exit 1 > "$4/Spool.app/Contents/MacOS/spool"'),
                           ("mv", 'case $1 in */.spool-*/Spool.app) exit 1 ;; esac; exec /bin/mv "$@"')):
            with self.subTest(tool=tool, says=says):
                self.tool(tool, says)
                self.assertNotEqual(self.install(app="--app").returncode, 0)
                self.assertEqual(self.app(), "9.8.7")
                self.assertEqual([p.name for p in self.apps.iterdir()], ["Spool.app"])
                (self.tools / tool).unlink()

    @unittest.skipUnless(MAC, "needs ditto")
    def test_a_mac_app_that_spool_updates_itself_is_left_to_it(self):
        self.release("v9.8.7")
        keeper = updater.Installer(self.root, "desktop", HERE, "9.8.7")
        keeper.tree(keeper.base, create=True)
        keeper.save()
        self.assertEqual(self.install(app="--app").returncode, 0)
        keeper.save(installed={"tag": "v9.8.7"})
        self.assertEqual(self.install(app="--app").returncode, 0)
        self.release("v9.9.0")
        done = self.install(app="--app")
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("Spool keeps this app up to date itself", done.stderr)
        self.assertEqual(self.app(), "9.8.7")
        # A note that came along from a Mac with another chip keeps nothing up to date here.
        other = updater.Installer(self.root, "desktop", next(cpu for cpu in updater.MAC_CPU if cpu != HERE), "9.8.7")
        other.save(installed={"tag": "v9.8.7"})
        self.assertEqual(self.install(app="--app").returncode, 0)
        self.assertEqual(self.app(), "9.9.0")
        keeper.save(installed={"tag": "v9.9.0"})
        self.release("v9.10.0")
        self.assertNotEqual(self.install(app="--app").returncode, 0)
        # Whoever turned that off has only this line.
        (keeper.base.parent / "off").write_text("")
        self.assertEqual(self.install(app="--app").returncode, 0)
        self.assertEqual(self.app(), "9.10.0")

    @unittest.skipUnless(MAC, "needs ditto")
    def test_a_second_mac_app_is_named(self):
        self.release("v9.8.7")
        self.assertNotIn("Another one is at", self.install(app="--app").stdout)
        (self.everyone / "Spool.app").mkdir(parents=True)
        self.assertIn(f"Another one is at {self.everyone / 'Spool.app'}", self.install(app="--app").stdout)


if __name__ == "__main__":
    unittest.main()
