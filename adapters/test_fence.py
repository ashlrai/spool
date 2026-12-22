"""A program in the fence writes only where it may. This computer's own fence
runs here, around harmless programs in a temporary folder."""
from contextlib import redirect_stderr
import ctypes
import io
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

import fence

MAC = sys.platform == "darwin"
FENCE = [sys.executable, "-I", fence.__file__]
# A program inside prints the name of each attempt that worked.
ATTEMPT = """
import os, pathlib, pty, signal, socket, subprocess, sys, time
def attempt(name, do):
    try:
        do()
        print(name, flush=True)
    except OSError:
        pass
"""
# It leaves a server behind that shares neither its group, its parent nor its output.
LEAVE = """
import os, socket, time
server = socket.create_server(("127.0.0.1", 0))
if not os.fork():
    os.setsid()
    if not os.fork():
        print(server.getsockname()[1], flush=True)
        os.close(1)
        time.sleep(60)
    os._exit(0)
server.close()
"""


def fence_starts():
    bare = "bwrap --ro-bind / / --dev /dev --proc /proc --unshare-pid".split()
    if MAC:
        bare = ["/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)"]
    try:
        return subprocess.run([*bare, "true"], capture_output=True).returncode == 0
    except OSError:
        return False


class CommandTests(unittest.TestCase):
    def test_without_bubblewrap_it_says_what_to_install(self):
        said = io.StringIO()
        with patch("sys.platform", "linux"), patch("shutil.which", return_value=None), \
                patch("sys.argv", ["fence.py", "--", "true"]), redirect_stderr(said), self.assertRaises(SystemExit) as end:
            fence.main()
        self.assertEqual(end.exception.code, 69)
        self.assertIn("Install bubblewrap", said.getvalue())

    def test_an_outer_folder_goes_before_one_inside_it(self):
        with tempfile.TemporaryDirectory() as place:
            outer = os.path.realpath(place)
            inner = os.path.join(outer, "inner")
            os.mkdir(inner)
            with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                    patch("sys.argv", ["fence.py", "--write", inner, "--write", outer, "--", "true"]), \
                    patch("fence.aside") as aside, patch("os.execv") as execv:
                fence.main()
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        argv = execv.call_args[0][1]
        self.assertEqual([argv[at + 1] for at, word in enumerate(argv) if word == "--bind"], [outer, inner])

    def test_a_folder_named_again_is_opened_once(self):
        with tempfile.TemporaryDirectory() as place:
            folder = os.path.realpath(place)
            link = os.path.join(folder, "link")
            os.symlink(folder, link)
            with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                    patch("sys.argv", ["fence.py", "--write", folder, "--write", link, "--write", folder, "--", "true"]), \
                    patch("fence.aside") as aside, patch("os.execv") as execv:
                fence.main()
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        argv = execv.call_args[0][1]
        self.assertEqual([argv[at + 1] for at, word in enumerate(argv) if word == "--bind"], [folder])

    def test_what_is_left_ends_even_when_ps_fails_at_first(self):
        listings = [BlockingIOError(), Mock(stdout=b""), Mock(stdout=b" 1\n 7\n"), Mock(stdout=b" 1\n")]
        with patch("fence.select"), patch("ctypes.CDLL") as library, patch("time.sleep"), \
                patch("subprocess.run", side_effect=listings), patch("os.kill") as kill:
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid == 7 and service.value == b"fence")
            fence.end_the_rest("fence", 1)
        kill.assert_called_once_with(7, signal.SIGKILL)

    def test_bubblewrap_opens_the_folders_last(self):
        with patch("shutil.which", return_value="/usr/bin/bwrap"), patch("os.path.exists", return_value=True), \
                patch("os.path.isdir", return_value=True), patch("fence.aside") as aside:
            argv = fence.on_linux(["/tmp/a", "/b"], ["tool", "--flag"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        # A later place covers an earlier one.
        self.assertEqual(" ".join(argv), (
            "/usr/bin/bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs /tmp --tmpfs /run/user"
            " --ro-bind /dev/null /run/docker.sock --bind /tmp/a /tmp/a --bind /b /b"
            f" --unshare-pid --die-with-parent --new-session --json-status-fd {ours} -- tool --flag"))


@unittest.skipUnless(fence_starts(), "no fence starts here: it needs bubblewrap on Linux, and none starts inside another")
class FenceTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(dir="/var/tmp")  # Bubblewrap gives a program a /tmp of its own.
        self.addCleanup(folder.cleanup)
        self.out = Path(folder.name).resolve()
        self.room, self.kept = self.out / "room", self.out / "kept"
        self.room.mkdir()
        self.kept.mkdir()
        (self.out / "mine").write_text("mine")
        self.argv = [*FENCE, "--write", self.room, "--write", self.kept, "--"]

    def inside(self, code):
        done = subprocess.run(
            [*self.argv, sys.executable, "-c", ATTEMPT + code, self.out], cwd=self.room,
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr)
        return done.stdout.split()

    def test_it_writes_only_in_its_folders(self):
        worked = self.inside("""
out = pathlib.Path(sys.argv[1])
attempt("inside", lambda: pathlib.Path("new").write_text("x"))
attempt("kept", lambda: (out / "kept/new").write_text("x"))
attempt("outside", lambda: (out / "new").write_text("x"))
attempt("over", lambda: (out / "mine").write_text("x"))
pathlib.Path("link").symlink_to(out)
attempt("through-a-link", lambda: pathlib.Path("link/new").write_text("x"))
attempt("hard-link", lambda: (os.link(out / "mine", "hard"), pathlib.Path("hard").write_text("x")))
attempt("move-out", lambda: os.rename("new", out / "new"))
attempt("the-folder-itself", lambda: os.rename(out / "kept", out / "room/kept"))
""")
        self.assertEqual(worked, ["inside", "kept"])
        self.assertEqual(sorted(path.name for path in self.out.iterdir()), ["kept", "mine", "room"])
        self.assertEqual((self.out / "mine").read_text(), "mine")

    def test_a_folder_inside_another_stays_in_place(self):
        self.argv = [*FENCE, "--write", self.kept, "--write", self.out, "--"]
        worked = self.inside("""
out = pathlib.Path(sys.argv[1])
attempt("outer", lambda: (out / "new").write_text("x"))
attempt("inner", lambda: (out / "kept/new").write_text("x"))
attempt("the-folder-itself", lambda: os.rename(out / "kept", out / "moved"))
""")
        self.assertEqual(worked, ["outer", "inner"])

    def test_it_reads_and_uses_the_network_and_what_it_started_itself(self):
        with socket.create_server(("127.0.0.1", 0)) as server:
            worked = self.inside(f"""
def own_socket():
    server = socket.socket(socket.AF_UNIX)
    server.bind("own")
    server.listen()
    socket.socket(socket.AF_UNIX).connect("own")
def look_up():
    if sys.platform == "darwin":  # Where names are looked up.
        socket.socket(socket.AF_UNIX).connect("/var/run/mDNSResponder")
def own_terminal():
    pid, terminal = pty.fork()
    if not pid:
        os.write(os.open("/dev/tty", os.O_WRONLY), b"x")
        os._exit(0)
    if os.read(terminal, 1) != b"x":
        raise OSError
    os.waitpid(pid, 0)
def own_child():
    with subprocess.Popen(["sleep", "60"]) as child:
        child.kill()
attempt("read", lambda: (pathlib.Path(sys.argv[1]) / "mine").read_text())
attempt("connect", lambda: socket.create_connection(("127.0.0.1", {server.getsockname()[1]}), 5))
attempt("look-up", look_up)
attempt("own-socket", own_socket)
attempt("own-terminal", own_terminal)
attempt("own-child", own_child)
attempt("null", lambda: os.open("/dev/null", os.O_WRONLY))
attempt("stderr", lambda: os.open("/dev/stderr", os.O_WRONLY))
""")
        self.assertEqual(worked, "read connect look-up own-socket own-terminal own-child null stderr".split())

    def test_it_cannot_reach_a_program_that_it_did_not_start(self):
        with tempfile.TemporaryDirectory(dir="/tmp") as place, socket.socket(socket.AF_UNIX) as server:
            server.bind(place + "/socket")
            server.listen()
            worked = self.inside(f"""
attempt("socket", lambda: socket.socket(socket.AF_UNIX).connect({place + "/socket"!r}))
attempt("signal", lambda: os.kill({os.getpid()}, 0))
attempt("child", lambda: os.waitpid(-1, os.WNOHANG))
""")
        self.assertEqual(worked, [])

    @unittest.skipUnless(MAC, "these are ways of macOS")
    def test_no_app_disk_or_setting_changes_for_it(self):
        ask = ctypes.CDLL(None).sandbox_check
        with subprocess.Popen([*self.argv, "/bin/sh", "-c", "echo up; exec sleep 60"], stdout=subprocess.PIPE) as program:
            program.stdout.readline()
            ways = "lsopen appleevent-send job-creation user-preference-write file-mount mach-priv-task-port network-outbound".split()
            refused = [way for way in ways if ask(program.pid, way.encode(), 0)]
            program.kill()
        self.assertEqual(refused, ways[:-1])

    def test_the_exit_code_is_the_programs_own(self):
        self.assertEqual(subprocess.run([*self.argv, "sh", "-c", "exit 7"]).returncode, 7)
        missing = subprocess.run([*FENCE, "--write", self.out / "nowhere", "--", "true"], capture_output=True, text=True)
        self.assertEqual((missing.returncode, missing.stderr), (69, "A folder to write in is missing.\n"))

    def test_nothing_is_left_when_its_output_ends(self):
        for end in ("by itself", "killed", "group killed", "starter killed"):
            with self.subTest(end):
                argv = [*self.argv, sys.executable, "-c", LEAVE + ("" if end == "by itself" else "time.sleep(60)")]
                if end == "starter killed":
                    argv = [sys.executable, "-c", "import subprocess, sys; subprocess.run(sys.argv[1:])", *argv]
                started = time.monotonic()
                with subprocess.Popen(argv, stdout=subprocess.PIPE, start_new_session=True) as program:
                    port = int(program.stdout.readline())
                    if end == "group killed":
                        os.killpg(program.pid, signal.SIGKILL)
                    elif end != "by itself":
                        program.kill()
                    self.assertEqual(program.stdout.read(), b"")
                with self.assertRaises(ConnectionRefusedError):
                    socket.create_connection(("127.0.0.1", port), 5)
                self.assertLess(time.monotonic() - started, 30)

    def test_it_cannot_type_into_the_terminal_it_was_started_from(self):
        import pty

        code = ATTEMPT + """
import fcntl, termios
attempt("typed", lambda: fcntl.ioctl(os.open("/dev/tty", os.O_RDONLY), termios.TIOCSTI, b"x"))
print("done")
"""
        argv = list(map(str, [*self.argv, sys.executable, "-c", code]))
        pid, terminal = pty.fork()
        if not pid:  # The leader of a session, as a shell is. The fence is its child.
            os.execv(sys.executable, [sys.executable, "-c", "import subprocess, sys; subprocess.run(sys.argv[1:])", *argv])
        said = b""
        while b"done" not in said:
            said += os.read(terminal, 1000)
        os.waitpid(pid, 0)
        os.close(terminal)
        self.assertNotIn(b"typed", said)


if __name__ == "__main__":
    unittest.main()
