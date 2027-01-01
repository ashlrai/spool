"""A program in the fence writes only where it may. This computer's own fence
runs here, around harmless programs in a temporary folder."""
from contextlib import redirect_stderr, redirect_stdout
import ctypes
import errno
import io
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import time
import unittest
import weakref
from unittest.mock import Mock, patch

import fence

MAC = sys.platform == "darwin"
FENCE = [sys.executable, "-I", fence.__file__]
# A program inside prints the name of each attempt that worked.
ATTEMPT = """
import errno, os, pathlib, pty, signal, socket, subprocess, sys, time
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
said, says = os.pipe()
if not os.fork():
    os.setsid()
    if not os.fork():
        print(server.getsockname()[1], flush=True)
        os.close(1)
        os.write(says, b".")
        time.sleep(60)
    os._exit(0)
os.close(says)  # If nobody else has it, there is nothing to wait for.
os.read(said, 1)  # Whoever ends first takes the other one along, also before it said anything.
server.close()
"""

# Stands in for bubblewrap where it is missing. What does not depend on it is worth testing there too.
# Like bubblewrap, it closes what is open here before the program starts.
NO_FENCE = '#!/bin/sh\nwhile [ "$1" != -- ]; do shift; done\nshift\nexec "$@" 3>&- 4>&- 5>&- 6>&- 7>&- 8>&- 9>&-\n'


def fence_starts(*more):
    bare = [*"bwrap --ro-bind / / --dev /dev --proc /proc --unshare-pid".split(), *more]
    if MAC:
        bare = ["/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)"]
    try:
        with open(__file__) as held:
            return subprocess.run([*bare, "true"], stdin=held, capture_output=True).returncode == 0
    except OSError:
        return False


LOCAL = fence_starts("--unshare-net", "--bind-fd", "0", __file__)


class CommandTests(unittest.TestCase):
    def test_without_bubblewrap_it_says_what_to_install(self):
        said = io.StringIO()
        with patch("sys.platform", "linux"), patch("shutil.which", return_value=None), \
                patch("sys.argv", ["fence.py", "--", "true"]), redirect_stderr(said), self.assertRaises(SystemExit) as end:
            fence.main()
        self.assertEqual(end.exception.code, 69)
        self.assertIn("Install bubblewrap", said.getvalue())

    def test_the_server_can_wait_for_the_children_it_starts(self):
        was = signal.signal(signal.SIGCHLD, signal.SIG_IGN)
        try:
            with patch("select.select", return_value=([0], [], [])), \
                    patch("os.read", return_value=b""):
                fence.serve({}, 0)
            self.assertEqual(signal.getsignal(signal.SIGCHLD), signal.SIG_DFL)
        finally:
            signal.signal(signal.SIGCHLD, was)

    def test_entering_the_fence_can_wait_for_the_children_it_starts(self):
        was = signal.signal(signal.SIGCHLD, signal.SIG_IGN)
        pipe = signal.getsignal(signal.SIGPIPE)
        try:
            with patch("sys.platform", "linux"), patch("fence.on_linux", return_value=["/usr/bin/bwrap"]), \
                    patch("os.execv"):
                fence.enter({}, ["true"], False)
            self.assertEqual(signal.getsignal(signal.SIGCHLD), signal.SIG_DFL)
        finally:
            signal.signal(signal.SIGCHLD, was)
            signal.signal(signal.SIGPIPE, pipe)

    def test_a_missing_folder_is_named_in_the_error(self):
        with tempfile.TemporaryDirectory() as place:
            missing = os.path.join(place, "nowhere")
            said = io.StringIO()
            with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                    patch("sys.argv", ["fence.py", "--write", missing, "--", "true"]), \
                    redirect_stderr(said), self.assertRaises(SystemExit) as end:
                fence.main()
        self.assertEqual(end.exception.code, 69)
        self.assertIn("is missing", said.getvalue())
        self.assertIn(missing, said.getvalue())

    def test_a_file_cannot_be_a_folder_to_write_in(self):
        with tempfile.NamedTemporaryFile() as item:
            said = io.StringIO()
            with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                    patch("sys.argv", ["fence.py", "--write", item.name, "--", "true"]), \
                    redirect_stderr(said), self.assertRaises(SystemExit) as end:
                fence.main()
        self.assertEqual(end.exception.code, 69)
        self.assertIn("not a folder", said.getvalue())
        self.assertIn(item.name, said.getvalue())

    def test_an_unreadable_folder_exits_with_an_error(self):
        with tempfile.TemporaryDirectory() as place:
            said = io.StringIO()
            with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                    patch("sys.argv", ["fence.py", "--write", place, "--", "true"]), \
                    patch("os.open", side_effect=PermissionError(13, "Permission denied", place)), \
                    redirect_stderr(said), self.assertRaises(SystemExit) as end:
                fence.main()
        self.assertEqual(end.exception.code, 69)
        self.assertIn("Could not open a folder to write in", said.getvalue())
        self.assertIn("Permission denied", said.getvalue())

    def test_a_folder_to_write_in_is_opened_as_a_directory(self):
        with tempfile.TemporaryDirectory() as place:
            folder = os.path.realpath(place)
            with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                    patch("sys.argv", ["fence.py", "--write", folder, "--", "true"]), \
                    patch("os.open", wraps=os.open) as opened, patch("fence.enter") as enter:
                fence.main()
        for held in enter.call_args[0][0].values():
            os.close(held)
        opened.assert_called_once_with(folder, os.O_RDONLY | os.O_DIRECTORY)

    def test_an_outer_folder_goes_before_one_inside_it(self):
        with tempfile.TemporaryDirectory() as place:
            outer = os.path.realpath(place)
            inner = os.path.join(outer, "inner")
            os.mkdir(inner)
            with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                    patch("sys.argv", ["fence.py", "--write", inner, "--write", outer, "--", "true"]), \
                    patch("fence.enter") as enter:
                fence.main()
        folders = enter.call_args[0][0]
        for held in folders.values():
            os.close(held)
        self.assertEqual([*folders], [outer, inner])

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
        self.assertEqual([argv[at + 2] for at, word in enumerate(argv) if word == "--bind-fd"], [folder])

    def test_what_is_left_ends_even_when_ps_fails_at_first(self):
        listings = [BlockingIOError(), Mock(stdout=b""), Mock(stdout=b" 1\n 7\n"), Mock(stdout=b" 1\n")]
        with patch("fence.select"), patch("ctypes.CDLL") as library, patch("time.sleep"), \
                patch("subprocess.run", side_effect=listings), patch("os.kill") as kill:
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid == 7 and service.value == b"fence")
            fence.end_the_rest("fence", 1)
        kill.assert_called_once_with(7, signal.SIGKILL)

    def test_what_is_left_ends_even_when_its_starter_is_gone(self):
        """A starter that was reaped already refuses the request to hear of its end."""
        listings = [Mock(stdout=b" 1\n 7\n"), Mock(stdout=b" 1\n")]
        with patch("fence.select") as waiting, patch("ctypes.CDLL") as library, \
                patch("subprocess.run", side_effect=listings), patch("os.kill") as kill:
            waiting.kqueue.return_value.control.side_effect = ProcessLookupError(3, "No such process")
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid == 7 and service.value == b"fence")
            fence.end_the_rest("fence", 1)
        waiting.kqueue.return_value.control.assert_called_once()
        kill.assert_called_once_with(7, signal.SIGKILL)

    def test_a_failed_wait_does_not_end_what_is_left(self):
        """Only a starter that is gone means there is nothing to wait for."""
        listings = [Mock(stdout=b" 1\n 7\n"), Mock(stdout=b" 1\n")]
        with patch("fence.select") as waiting, patch("ctypes.CDLL") as library, \
                patch("subprocess.run", side_effect=listings), patch("os.kill") as kill:
            waiting.kqueue.return_value.control.side_effect = OSError(24, "Too many open files")
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid == 7 and service.value == b"fence")
            with self.assertRaises(OSError):
                fence.end_the_rest("fence", 1)
        kill.assert_not_called()

    def test_a_refused_registration_does_not_end_what_is_left(self):
        """The kernel returns ENOMEM in an EV_ERROR event instead of raising."""
        listings = [Mock(stdout=b" 1\n 7\n"), Mock(stdout=b" 1\n")]
        with patch("fence.select") as waiting, patch("ctypes.CDLL") as library, \
                patch("subprocess.run", side_effect=listings), patch("os.kill") as kill:
            waiting.KQ_EV_ERROR = 0x4000
            refused = Mock(flags=waiting.KQ_EV_ERROR, data=errno.ENOMEM)
            waiting.kqueue.return_value.control.return_value = [refused]
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid == 7 and service.value == b"fence")
            with self.assertRaises(OSError) as error:
                fence.end_the_rest("fence", 1, 2)
        self.assertEqual(error.exception.errno, errno.ENOMEM)
        kill.assert_not_called()

    def test_end_the_rest_encodes_the_fence_names_once(self):
        pids = b"\n".join(str(pid).encode() for pid in range(1, 21))
        listings = [Mock(stdout=pids), Mock(stdout=b"1\n")]
        with patch("fence.select"), patch("ctypes.CDLL") as library, patch("ctypes.c_char_p", wraps=ctypes.c_char_p) as char_p, \
                patch("subprocess.run", side_effect=listings), patch("os.kill"):
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid == 7 and service.value == b"fence")
            fence.end_the_rest("fence", 1)
        self.assertEqual(char_p.call_count, 2)

    def test_end_the_rest_ignores_sandbox_check_errors(self):
        listings = [Mock(stdout=b" 7\n"), Mock(stdout=b" 1\n")]
        with patch("fence.select"), patch("ctypes.CDLL") as library, \
                patch("subprocess.run", side_effect=listings), patch("os.kill") as kill:
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: -1 if pid == 7 and service.value == b"fence" else 0)
            fence.end_the_rest("fence", 1)
        kill.assert_not_called()

    def test_end_the_rest_keeps_killing_after_a_permission_error(self):
        listings = [Mock(stdout=b" 7\n 8\n"), Mock(stdout=b" 1\n")]
        with patch("fence.select"), patch("ctypes.CDLL") as library, \
                patch("subprocess.run", side_effect=listings), \
                patch("os.kill", side_effect=[PermissionError(errno.EPERM, "Operation not permitted"), None]) as kill:
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid in (7, 8) and service.value == b"fence")
            fence.end_the_rest("fence", 1)
        self.assertEqual([args for args, _ in kill.call_args_list], [(7, signal.SIGKILL), (8, signal.SIGKILL)])

    def test_it_takes_a_program_or_serves_a_folder(self):
        for words in [], ["--write", "."], ["--serve"], ["--serve", "."], ["--write", ".", "--serve", "--", "true"]:
            with self.subTest(words), patch("sys.argv", ["fence.py", *words]), redirect_stderr(io.StringIO()) as said, \
                    self.assertRaises(SystemExit) as end:
                fence.main()
            self.assertEqual(end.exception.code, 2)
            self.assertIn("--write FOLDER --serve", said.getvalue())

    def test_bubblewrap_opens_the_folders_last(self):
        a, b = held = [os.open(os.path.dirname(__file__), os.O_RDONLY) for _ in "ab"]
        self.addCleanup(lambda: [os.close(one) for one in held])
        for local, hidden, binds in (
            (False, "/tmp --tmpfs /run/user --ro-bind /dev/null /run/docker.sock", f"--bind-fd {a} /tmp/a --bind-fd {b} /b"),
            (True, "/tmp --tmpfs /run", f"--unshare-net --bind-fd {a} /tmp/a --bind-fd {b} /b"),
        ):
            with self.subTest(local=local), patch("shutil.which", return_value="/usr/bin/bwrap"), patch("os.path.exists", return_value=True), \
                    patch("os.path.isdir", return_value=True), patch("os.path.realpath", side_effect=str), \
                    patch.dict(os.environ, HOME="/me"), patch("fence.HOSTS", ()), \
                    patch("fence.aside") as aside:
                argv = fence.on_linux({"/tmp/a": a, "/b": b}, ["tool", "--flag"], local)
                _, status, ours = aside.call_args[0]
                os.close(status)
                os.close(ours)
                # A later place covers an earlier one.
                self.assertEqual(" ".join(argv), (
                    "/usr/bin/bwrap --ro-bind / / --dev /dev --proc /proc"
                    f" --tmpfs /me/.docker/desktop --tmpfs /me/.docker/run --tmpfs /me/.rd --tmpfs {hidden}"
                    f" {binds}"
                    " --unshare-ipc --unshare-pid --die-with-parent --new-session --cap-drop ALL"
                    f" --json-status-fd {ours} -- tool --flag"))
                self.assertEqual([os.get_inheritable(one) for one in held], [True, True])

    def test_bubblewrap_hides_sockets_inside_a_writable_folder(self):
        held = os.open(os.path.dirname(__file__), os.O_RDONLY)
        self.addCleanup(os.close, held)
        with patch("shutil.which", return_value="/usr/bin/bwrap"), patch("os.path.realpath", side_effect=str), \
                patch("os.path.isdir", side_effect={"/me/.docker/desktop", "/me/.docker/run", "/tmp", "/run/user"}.__contains__), \
                patch("os.path.exists", return_value=False), patch.dict(os.environ, HOME="/me"), patch("fence.HOSTS", ()), \
                patch("fence.aside") as aside:
            argv = fence.on_linux({"/me": held}, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        bind = argv.index("--bind-fd")
        self.assertGreater(argv.index("/me/.docker/desktop"), bind)
        self.assertGreater(argv.index("/me/.docker/run"), bind)
        self.assertLess(argv.index("/tmp"), bind)

    def test_a_docker_socket_linked_into_a_writable_folder_stays_covered(self):
        held = os.open(os.path.dirname(__file__), os.O_RDONLY)
        self.addCleanup(os.close, held)
        links = {"/run/docker.sock": "/me/docker.sock"}
        with patch("shutil.which", return_value="/usr/bin/bwrap"), \
                patch("os.path.realpath", side_effect=lambda place: links.get(place, place)), \
                patch("os.path.isdir", return_value=False), patch("os.path.exists", return_value=True), \
                patch.dict(os.environ, PATH="/tools", HOME="/home"), patch("fence.HOSTS", ()), \
                patch("fence.aside") as aside:
            argv = fence.on_linux({"/me": held}, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        sock = argv.index("/dev/null")
        self.assertEqual(argv[sock + 1], "/me/docker.sock")
        self.assertGreater(sock, argv.index("--bind-fd"))

    def test_bubblewrap_hides_rancher_desktop_in_the_home_folder(self):
        with patch("shutil.which", return_value="/usr/bin/bwrap"), patch("os.path.realpath", side_effect=str), \
                patch("os.path.isdir", side_effect={"/me/.rd"}.__contains__), patch("os.path.exists", return_value=False), \
                patch.dict(os.environ, HOME="/me"), patch("fence.HOSTS", ()), patch("fence.aside") as aside:
            argv = fence.on_linux({}, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertEqual([argv[at + 1] for at, word in enumerate(argv) if word == "--tmpfs"], ["/me/.rd"])

    def test_bubblewrap_hides_a_writable_socket_folder_itself(self):
        held = os.open(os.path.dirname(__file__), os.O_RDONLY)
        self.addCleanup(os.close, held)
        with patch("shutil.which", return_value="/usr/bin/bwrap"), patch("os.path.realpath", side_effect=str), \
                patch("os.path.isdir", side_effect={"/tmp"}.__contains__), patch("os.path.exists", return_value=False), \
                patch.dict(os.environ, PATH="/tools"), patch("fence.HOSTS", ()), patch("fence.aside") as aside:
            argv = fence.on_linux({"/tmp": held}, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        tmpfs = argv.index("--tmpfs")
        self.assertEqual(argv[tmpfs + 1], "/tmp")
        self.assertGreater(tmpfs, argv.index("--bind-fd"))

    def test_tmp_linked_into_a_writable_folder_stays_covered(self):
        held = os.open(os.path.dirname(__file__), os.O_RDONLY)
        self.addCleanup(os.close, held)
        links = {"/tmp": "/me/tmp"}
        with patch("shutil.which", return_value="/usr/bin/bwrap"), \
                patch("os.path.realpath", side_effect=lambda place: links.get(place, place)), \
                patch("os.path.isdir", side_effect={"/tmp", "/me/tmp"}.__contains__), patch("os.path.exists", return_value=False), \
                patch.dict(os.environ, PATH="/tools"), patch("fence.HOSTS", ()), patch("fence.aside") as aside:
            argv = fence.on_linux({"/me": held}, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        tmpfs = argv.index("--tmpfs")
        self.assertEqual(argv[tmpfs + 1], "/me/tmp")
        self.assertGreater(tmpfs, argv.index("--bind-fd"))

    def test_no_program_that_starts_containers_can_be_asked(self):
        """Such a program does outside what it is asked, so it could write anywhere."""
        there = {"/run/libvirt", "/run/podman", "/var/lib/incus", "/var/lib/lxd", "/var/snap/lxd/common"}
        for local, hidden in (False, there), (True, {place for place in there if place.startswith("/var/")}):
            with self.subTest(local=local), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                    patch("os.path.realpath", side_effect=str), patch("os.path.isdir", side_effect=there.__contains__), patch("fence.aside") as aside:
                argv = fence.on_linux({}, ["tool"], local)
            _, status, ours = aside.call_args[0]
            os.close(status)
            os.close(ours)
            # Without the network all of /run is empty, wherever that is a folder.
            self.assertEqual({argv[at + 1] for at, word in enumerate(argv) if word == "--tmpfs"}, hidden)

    def test_a_socket_folder_linked_outside_run_stays_hidden_without_network(self):
        links = {"/run/podman": "/var/lib/podman"}
        with patch("shutil.which", return_value="/usr/bin/bwrap"), \
                patch("os.path.realpath", side_effect=lambda place: links.get(place, place)), \
                patch("os.path.isdir", side_effect={"/var/lib/podman"}.__contains__), \
                patch("os.path.exists", return_value=False), patch.dict(os.environ, HOME="/me"), \
                patch("fence.HOSTS", ("/run/podman",)), patch("fence.aside") as aside:
            argv = fence.on_linux({}, ["true"], True)
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        hidden = {argv[at + 1] for at, word in enumerate(argv) if word == "--tmpfs"}
        self.assertEqual(hidden, {"/var/lib/podman"})

    def test_a_folder_is_held_open_when_the_network_is_allowed(self):
        held = os.open(os.path.dirname(__file__), os.O_RDONLY)
        self.addCleanup(os.close, held)
        with patch("shutil.which", return_value="/usr/bin/bwrap"), patch("fence.aside") as aside:
            argv = fence.on_linux({"/tmp/a": held}, ["true"])
            _, status, ours = aside.call_args[0]
            os.close(status)
            os.close(ours)
        at = argv.index("--bind-fd")
        self.assertEqual(argv[at + 1:at + 3], [str(held), "/tmp/a"])

    def test_bubblewrap_is_not_taken_from_a_folder_it_may_write_in(self):
        with tempfile.TemporaryDirectory() as place:
            room, tools = (os.path.join(os.path.realpath(place), name) for name in ("room", "tools"))
            for folder in room, tools:
                os.mkdir(folder)
                Path(folder, "bwrap").write_text(NO_FENCE)
                Path(folder, "bwrap").chmod(0o755)
            held = os.open(room, os.O_RDONLY)
            self.addCleanup(os.close, held)
            with patch.dict(os.environ, PATH=room + os.pathsep + tools), patch("fence.aside") as aside:
                argv = fence.on_linux({room: held}, ["true"])
            _, status, ours = aside.call_args[0]
            os.close(status)
            os.close(ours)
            self.assertEqual(argv[0], os.path.join(tools, "bwrap"))

    def test_bubblewrap_link_to_a_writable_folder_is_not_used(self):
        with tempfile.TemporaryDirectory() as place:
            room, links, tools = (os.path.join(os.path.realpath(place), name) for name in ("room", "links", "tools"))
            for folder in room, links, tools:
                os.mkdir(folder)
            for folder in room, tools:
                Path(folder, "bwrap").write_text(NO_FENCE)
                Path(folder, "bwrap").chmod(0o755)
            os.symlink(os.path.join(room, "bwrap"), os.path.join(links, "bwrap"))
            held = os.open(room, os.O_RDONLY)
            self.addCleanup(os.close, held)
            with patch.dict(os.environ, PATH=links + os.pathsep + tools), patch("fence.aside") as aside:
                argv = fence.on_linux({room: held}, ["true"])
            _, status, ours = aside.call_args[0]
            os.close(status)
            os.close(ours)
            self.assertEqual(argv[0], os.path.join(tools, "bwrap"))

    def test_bubblewrap_reads_the_writable_folders_once_for_a_long_path(self):
        class Folders(dict):
            visits = 0

            def __iter__(self):
                for folder in super().__iter__():
                    self.visits += 1
                    yield folder

        folders = Folders({f"/writable/{number}": number for number in range(100)})
        path = os.pathsep.join(f"/tools/{number}" for number in range(99))
        with patch.dict(os.environ, PATH="/writable/99/bin" + os.pathsep + path), patch("os.path.realpath", side_effect=str), \
                patch("shutil.which", return_value="/tools/0/bwrap") as which, patch("os.set_inheritable"), \
                patch("fence.aside") as aside:
            fence.on_linux(folders, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        which.assert_called_once_with("bwrap", path=path)
        self.assertEqual(folders.visits, 100)

    def test_bubblewrap_target_is_resolved_once_for_many_folders(self):
        folders = {f"/writable/{number}": number for number in range(100)}
        realpath = os.path.realpath
        with patch.dict(os.environ, PATH="/tools"), patch("os.path.realpath", wraps=realpath) as resolve, \
                patch("shutil.which", return_value="/tools/bwrap"), patch("os.set_inheritable"), \
                patch("fence.aside") as aside:
            fence.on_linux(folders, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertEqual(sum(call.args == ("/tools/bwrap",) for call in resolve.call_args_list), 1)

    def test_bubblewrap_target_is_not_resolved_for_skipped_path_entries(self):
        path = os.pathsep.join(f"/writable/{number}/bin" for number in range(100)) + os.pathsep + "/tools"
        folders = {f"/writable/{number}": number for number in range(100)}
        with patch.dict(os.environ, PATH=path), patch("os.path.realpath", side_effect=str) as resolve, \
                patch("shutil.which", return_value="/tools/bwrap"), patch("os.set_inheritable"), \
                patch("fence.aside") as aside:
            fence.on_linux(folders, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertEqual(sum(call.args[0].endswith("/bwrap") for call in resolve.call_args_list), 1)

    def test_duplicate_path_entries_are_resolved_once_for_bubblewrap(self):
        path = os.pathsep.join(["/tools"] * 100)
        with patch.dict(os.environ, PATH=path), patch("os.path.realpath", side_effect=str) as resolve, \
                patch("shutil.which", return_value="/tools/bwrap") as which, patch("os.set_inheritable"), \
                patch("fence.aside") as aside:
            fence.on_linux({"/writable": 3}, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        which.assert_called_once_with("bwrap", path="/tools")
        self.assertEqual(sum(call.args == ("/tools",) for call in resolve.call_args_list), 1)
        self.assertEqual(sum(call.args == ("/tools/bwrap",) for call in resolve.call_args_list), 1)

    def test_empty_path_entries_do_not_take_bubblewrap_from_cwd(self):
        with tempfile.TemporaryDirectory() as place:
            room, here, tools = (os.path.join(os.path.realpath(place), name) for name in ("room", "here", "tools"))
            for folder in room, here, tools:
                os.mkdir(folder)
            for folder in here, tools:
                Path(folder, "bwrap").write_text(NO_FENCE)
                Path(folder, "bwrap").chmod(0o755)
            held = os.open(room, os.O_RDONLY)
            self.addCleanup(os.close, held)
            self.addCleanup(os.chdir, os.getcwd())
            os.chdir(here)
            with patch.dict(os.environ, PATH=os.pathsep + tools), patch("fence.aside") as aside:
                argv = fence.on_linux({room: held}, ["true"])
            _, status, ours = aside.call_args[0]
            os.close(status)
            os.close(ours)
            self.assertEqual(argv[0], os.path.join(tools, "bwrap"))

    def test_empty_filtered_path_does_not_look_up_bubblewrap(self):
        with tempfile.TemporaryDirectory() as place:
            room, here = (os.path.join(os.path.realpath(place), name) for name in ("room", "here"))
            for folder in room, here:
                os.mkdir(folder)
            Path(here, "bwrap").write_text(NO_FENCE)
            Path(here, "bwrap").chmod(0o755)
            held = os.open(room, os.O_RDONLY)
            self.addCleanup(os.close, held)
            self.addCleanup(os.chdir, os.getcwd())
            os.chdir(here)
            for given in "", os.pathsep, room:
                with self.subTest(given), patch.dict(os.environ, PATH=given), \
                        patch("shutil.which", return_value=None) as which, self.assertRaises(OSError):
                    fence.on_linux({room: held}, ["true"])
                which.assert_not_called()

    def test_a_command_that_cannot_start_does_not_end_the_server(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, dict(id=2, method="ping")))
        said, pipe = io.StringIO(), os.pipe()
        with patch("select.select", return_value=([0], [], [])), patch("os.read", side_effect=[lines, b""]), \
                patch("os.pipe", return_value=pipe), patch("os.fork", side_effect=BlockingIOError(11, "no process left")), \
                redirect_stdout(said):
            fence.serve({}, 0)
        failed, pong = map(json.loads, said.getvalue().splitlines())
        self.assertEqual((failed["id"], failed["result"]["isError"]), (1, True))
        self.assertIn("no process left", failed["result"]["content"][0]["text"])
        self.assertIn("Try again after other work finishes", failed["result"]["content"][0]["text"])
        self.assertEqual((pong["id"], pong["result"]), (2, {}))
        for end in pipe:
            with self.assertRaises(OSError):
                os.fstat(end)

    def test_the_command_runs_in_a_shell_inside_one_that_holds_the_output_open(self):
        with patch("os.pipe", return_value=(10, 11)), patch("os.fork", return_value=0), \
                patch("os.open", return_value=12), patch("os.dup2"), patch("os.chdir"), \
                patch("fence.enter") as enter, patch("os._exit", side_effect=SystemExit(69)):
            with self.assertRaises(SystemExit):
                fence.Call(1, {}, ".", "echo x", 1)
        self.assertEqual(enter.call_args[0], (
            {}, ["/bin/sh", "-c", '/bin/sh -c "$1"; exit $?', "sh", "echo x"], True))

    def test_a_call_without_an_object_for_its_arguments_is_answered(self):
        for given in "true", ["true"], 7:
            line = json.dumps(dict(id=1, method="tools/call", params=dict(name="run", arguments=given))).encode() + b"\n"
            said = io.StringIO()
            with self.subTest(given), patch("select.select", return_value=([0], [], [])), \
                    patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
                fence.serve({}, 0)
            with self.subTest(given):
                self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": 1, "result": {
                    "content": [{"type": "text", "text": "Follow the schema of the tool."}], "isError": True}})

    def test_a_call_without_an_object_for_its_params_is_answered(self):
        for given in "true", ["true"], 7:
            line = json.dumps(dict(id=1, method="tools/call", params=given)).encode() + b"\n"
            said = io.StringIO()
            with self.subTest(given), patch("select.select", return_value=([0], [], [])), \
                    patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
                fence.serve({}, 0)
            with self.subTest(given):
                self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": 1, "result": {
                    "content": [{"type": "text", "text": "Follow the schema of the tool."}], "isError": True}})

    def test_a_call_with_true_for_its_seconds_follows_the_schema(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true", seconds=True)))
        line = json.dumps(call).encode() + b"\n"
        said = io.StringIO()
        # True is not a number, but it is an int to Python. So nothing may start.
        with patch("select.select", return_value=([0], [], [])), patch("os.read", side_effect=[line, b""]), \
                patch("os.fork", side_effect=BlockingIOError(11, "no process left")) as fork, redirect_stdout(said):
            fence.serve({}, 0)
        fork.assert_not_called()
        self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": 1, "result": {
            "content": [{"type": "text", "text": "Follow the schema of the tool."}], "isError": True}})

    def test_a_call_to_an_unknown_tool_names_the_run_tool(self):
        call = dict(id=1, method="tools/call", params=dict(name="bash", arguments=dict(command="true")))
        line = json.dumps(call).encode() + b"\n"
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), patch("os.read", side_effect=[line, b""]), \
                redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": 1, "result": {
            "content": [{"type": "text", "text": 'Unknown tool \'bash\'. Call "run" instead.'}], "isError": True}})

    def test_an_unknown_method_names_the_supported_methods(self):
        line = json.dumps(dict(id=1, method="resources/list")).encode() + b"\n"
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), patch("os.read", side_effect=[line, b""]), \
                redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": 1, "error": {
            "code": -32601,
            "message": "Method not found: 'resources/list'. Use initialize, ping, tools/list, or tools/call."}})

    def test_a_call_with_a_non_string_tool_name_follows_the_schema(self):
        for name in None, 7, ["run"]:
            call = dict(id=1, method="tools/call", params=dict(name=name, arguments=dict(command="true")))
            line = json.dumps(call).encode() + b"\n"
            said = io.StringIO()
            with self.subTest(name), patch("select.select", return_value=([0], [], [])), \
                    patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
                fence.serve({}, 0)
            with self.subTest(name):
                self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": 1, "result": {
                    "content": [{"type": "text", "text": "Follow the schema of the tool."}], "isError": True}})

    def test_constants_that_are_not_json_are_parse_errors(self):
        for word in "NaN", "Infinity", "-Infinity":
            line = b'{"id": ' + word.encode() + b', "method": "ping"}\n'
            said = io.StringIO()
            with self.subTest(word), patch("select.select", return_value=([0], [], [])), \
                    patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
                fence.serve({}, 0)
            with self.subTest(word):
                answer = json.loads(said.getvalue())
                self.assertEqual((answer["id"], answer["error"]["code"]), (None, -32700))

    def test_numbers_beyond_the_float_range_are_parse_errors(self):
        for word in "1e999", "-1e999":
            line = b'{"id": ' + word.encode() + b', "method": "ping"}\n'
            said = io.StringIO()
            with self.subTest(word), patch("select.select", return_value=([0], [], [])), \
                    patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
                fence.serve({}, 0)
            with self.subTest(word):
                answer = json.loads(said.getvalue())
                self.assertEqual((answer["id"], answer["error"]["code"]), (None, -32700))

    def test_a_request_that_is_too_long_gives_the_byte_limit(self):
        ping = b'{"id":1,"method":"ping"}'
        for end in [b" \n"], [b" ", b"\n"]:
            with self.subTest(end), patch("fence.LONGEST_LINE", len(ping)), \
                    patch("select.select", return_value=([0], [], [])), \
                    patch("os.read", side_effect=[ping, *end, ping + b"\n", b""]), redirect_stdout(io.StringIO()) as said:
                fence.serve({}, 0)
                failed, pong = map(json.loads, said.getvalue().splitlines())
                self.assertEqual((failed["id"], failed["error"]["code"]), (None, -32700))
                self.assertIn(f"Send at most {len(ping)} bytes before the newline", failed["error"]["message"])
                self.assertEqual((pong["id"], pong["result"]), (1, {}))

    def test_a_line_that_grows_without_end_is_a_parse_error(self):
        line = b" " * (fence.LONGEST_LINE + 1)
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        answer = json.loads(said.getvalue())
        self.assertEqual((answer["id"], answer["error"]["code"]), (None, -32700))

    def test_ending_an_overlong_line_does_not_report_a_second_parse_error(self):
        line = b" " * (fence.LONGEST_LINE + 1)
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[line, b"x\n", b""]), redirect_stdout(said):
            fence.serve({}, 0)
        answers = [json.loads(item) for item in said.getvalue().splitlines()]
        self.assertEqual([(answer["id"], answer["error"]["code"]) for answer in answers], [(None, -32700)])

    def test_an_unfinished_input_line_at_the_end_is_a_parse_error(self):
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[b'{"id": 1, "method": "ping"', b""]), redirect_stdout(said):
            fence.serve({}, 0)
        answer = json.loads(said.getvalue())
        self.assertEqual((answer["id"], answer["error"]["code"]), (None, -32700))

    def test_a_parse_error_says_to_send_one_json_object_per_line(self):
        for line in b"{\n", b"[]\n":
            said = io.StringIO()
            with self.subTest(line), patch("select.select", return_value=([0], [], [])), \
                    patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
                fence.serve({}, 0)
            answer = json.loads(said.getvalue())
            with self.subTest(line):
                self.assertEqual((answer["id"], answer["error"]["code"]), (None, -32700))
                self.assertIn("Send one JSON object per line", answer["error"]["message"])

    def test_a_long_input_line_in_chunks_is_not_copied_on_every_read(self):
        copied = [0]

        class Counted:
            def __init__(self, size):
                self.size = size

            def __len__(self):
                return self.size

            def __contains__(self, item):
                return False

            def __add__(self, right):
                copied[0] += self.size + len(right)
                return Counted(self.size + len(right))

            def __radd__(self, left):
                copied[0] += len(left) + self.size
                return Counted(len(left) + self.size)

            def split(self, sep):
                return [self]

        chunks = [Counted(1000) for _ in range(100)]
        with patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[*chunks, b""]), redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        self.assertEqual(copied[0], 0)

        line = json.dumps(dict(id=1, method="ping")).encode() + b"\n"
        parts = [line[at:at + 3] for at in range(0, len(line), 3)]
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[*parts, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": 1, "result": {}})

    def test_a_cancellation_with_its_own_id_does_not_stop_a_call(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        cancel = dict(id=2, method="notifications/cancelled", params=dict(requestId=1))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, cancel))
        running = Mock(request=1, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        said = io.StringIO()
        with patch("fence.Call", return_value=running), \
                patch("select.select", side_effect=[([0], [], []), ([running], [], []), ([0], [], [])]), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        running.stop.assert_not_called()
        failed, done = map(json.loads, said.getvalue().splitlines())
        self.assertEqual((failed["id"], failed["error"]["code"]), (2, -32601))
        self.assertEqual((done["id"], done["result"]), (1, {"ok": True}))

    def test_cancelling_with_true_does_not_stop_call_one(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        cancel = dict(method="notifications/cancelled", params=dict(requestId=True))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, cancel))
        running = Mock(request=1, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        said = io.StringIO()
        with patch("fence.Call", return_value=running), \
                patch("select.select", side_effect=[([0], [], []), ([running], [], []), ([0], [], [])]), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        running.stop.assert_not_called()
        self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": 1, "result": {"ok": True}})

    def test_cancelling_with_one_point_zero_stops_call_one(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        cancel = dict(method="notifications/cancelled", params=dict(requestId=1.0))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, cancel))
        running = Mock(request=1, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        with patch("fence.Call", return_value=running), \
                patch("select.select", side_effect=[([0], [], []), ([running], [], []), ([0], [], [])]), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        running.stop.assert_called_once_with()

    def test_cancelling_a_call_with_an_array_id_stops_it(self):
        request = [1, {"first": True, "second": None}]
        call = dict(id=request, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        cancel = dict(method="notifications/cancelled", params=dict(requestId=[1, {"second": None, "first": True}]))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, cancel))
        running = Mock(request=request, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        with patch("fence.Call", return_value=running), \
                patch("select.select", side_effect=[([0], [], []), ([running], [], []), ([0], [], [])]), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        running.stop.assert_called_once_with()

    def test_cancelling_with_nested_true_does_not_stop_nested_one(self):
        request = [1, {"id": 1}]
        call = dict(id=request, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        cancel = dict(method="notifications/cancelled", params=dict(requestId=[True, {"id": True}]))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, cancel))
        running = Mock(request=request, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        said = io.StringIO()
        with patch("fence.Call", return_value=running), \
                patch("select.select", side_effect=[([0], [], []), ([running], [], []), ([0], [], [])]), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        running.stop.assert_not_called()
        self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": request, "result": {"ok": True}})

    def test_a_call_with_null_id_is_answered(self):
        call = dict(id=None, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        line = json.dumps(call).encode() + b"\n"
        running = Mock(request=None, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        said = io.StringIO()
        with patch("fence.Call", return_value=running), \
                patch("select.select", side_effect=[([0], [], []), ([running], [], []), ([0], [], [])]), \
                patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": None, "result": {"ok": True}})

    def test_cancelling_a_call_with_null_id_stops_it(self):
        call = dict(id=None, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        cancel = dict(method="notifications/cancelled", params=dict(requestId=None))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, cancel))
        running = Mock(request=None, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        said = io.StringIO()
        with patch("fence.Call", return_value=running), \
                patch("select.select", side_effect=[([0], [], []), ([running], [], []), ([0], [], [])]), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        running.stop.assert_called_once_with()
        self.assertEqual(said.getvalue(), "")

    def test_a_request_id_is_frozen_once_for_a_call(self):
        scans = 0

        class Counted(dict):
            def items(self):
                nonlocal scans
                scans += 1
                return super().items()

        request = Counted(id=1)
        scans = 0
        frame = dict(id=request, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        running = Mock(request=request, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        with patch("json.loads", return_value=frame), patch("json.dumps", return_value="{}"), \
                patch("fence.Call", return_value=running), \
                patch("select.select", side_effect=[([0], [], []), ([running], [], []), ([0], [], [])]), \
                patch("os.read", side_effect=[b"request\n", b""]), redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        self.assertEqual(scans, 1)

    def test_a_deeply_nested_request_id_does_not_start_a_command(self):
        depth = sys.getrecursionlimit() // 2
        line = b'{"id":' + b'{"a":' * depth + b'1' + b'}' * depth + b',"method":"tools/call","params":{"name":"run","arguments":{"command":"true"}}}\n'
        running = Mock(request=None, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        said = io.StringIO()
        with patch("fence.Call", return_value=running) as start, \
                patch("select.select", side_effect=[([0], [], []), ([0], [], [])]), \
                patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        start.assert_not_called()
        answer = json.loads(said.getvalue())
        self.assertEqual((answer["id"], answer["error"]["code"]), (None, -32700))

    def test_finishing_calls_does_not_scan_all_running_calls(self):
        checks = 0

        class Tracked:
            def __init__(self, request):
                self.request, self.ends = request, float("inf")

            def read(self):
                return b""

            def result(self):
                return {"ok": True}

            def __hash__(self):
                return id(self)

            def __eq__(self, other):
                nonlocal checks
                checks += 1
                return self is other

        running = [Tracked(number) for number in range(100)]
        lines = b"".join(
            json.dumps(dict(id=number, method="tools/call", params=dict(name="run", arguments=dict(command="true")))).encode() + b"\n"
            for number in range(100)
        )
        ready = [([0], [], []), *[([call], [], []) for call in reversed(running)], ([0], [], [])]
        with patch("fence.Call", side_effect=running), patch("select.select", side_effect=ready), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        self.assertLess(checks, 500)

    def test_cancelling_calls_does_not_scan_all_running_calls(self):
        reads = 0

        class Tracked:
            def __init__(self, request):
                self._request, self.ends, self.stopped = request, float("inf"), False

            @property
            def request(self):
                nonlocal reads
                reads += 1
                return self._request

            @request.setter
            def request(self, value):
                self._request = value

            def read(self):
                return b""

            def stop(self):
                self.stopped = True

            def result(self):
                return {"ok": True}

        running = [Tracked(number) for number in range(100)]
        frames = [
            *(dict(id=number, method="tools/call", params=dict(name="run", arguments=dict(command="true"))) for number in range(100)),
            *(dict(method="notifications/cancelled", params=dict(requestId=number)) for number in range(100)),
        ]
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in frames)
        ready = [([0], [], []), *[([call], [], []) for call in running], ([0], [], [])]
        with patch("fence.Call", side_effect=running), patch("select.select", side_effect=ready), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        self.assertTrue(all(call.stopped for call in running))
        self.assertLess(reads, 500)

    def test_keeping_the_end_of_a_large_output_copies_only_what_is_kept(self):
        copied = [0]

        class Counted:
            def __init__(self, size):
                self.size = size

            def __len__(self):
                return self.size

            def __getitem__(self, part):
                start, stop, step = part.indices(self.size)
                length = len(range(start, stop, step))
                copied[0] += length
                return b"x" * length

            def __radd__(self, left):
                copied[0] += len(left) + self.size
                return Counted(len(left) + self.size)

        def make_call():
            output, theirs = os.pipe()
            self.addCleanup(os.close, output)
            with patch("os.pipe", return_value=(output, theirs)), patch("os.fork", return_value=7):
                return fence.Call(1, {}, ".", "true", 1)

        chunk = Counted(1 << 16)
        call = make_call()
        with patch("os.read", return_value=chunk):
            self.assertIs(call.read(), chunk)
        self.assertLessEqual(copied[0], fence.KEPT)

        copied[0] = 0
        chunks = [Counted(1000) for _ in range(10)]
        call = make_call()
        with patch("os.read", side_effect=chunks):
            for chunk in chunks:
                self.assertIs(call.read(), chunk)
        self.assertEqual(copied[0], 0)

    def test_stopping_a_call_twice_kills_it_only_once(self):
        call = Mock(pid=20, ends=1)
        with patch("os.kill") as kill:
            fence.Call.stop(call)
            fence.Call.stop(call)
        kill.assert_called_once_with(20, signal.SIGKILL)

    def test_stopping_a_call_that_has_already_exited(self):
        call = Mock(pid=20, ends=1)
        with patch("os.kill", side_effect=ProcessLookupError) as kill:
            fence.Call.stop(call)
            fence.Call.stop(call)
        kill.assert_called_once_with(20, signal.SIGKILL)
        self.assertEqual(call.ends, float("inf"))

    def test_a_command_that_ended_before_the_kill_keeps_its_exit_code(self):
        for status, text, failed in (
            (0, "Exit code 0.\n", False),
            (signal.SIGKILL, "Stopped after 1 seconds, with all that it started.\n", True),
        ):
            call = Mock(output=10, pid=20, size=0, seconds=1, ends=float("inf"), kept=[])
            with self.subTest(status=status), patch("os.close"), patch("os.waitpid", return_value=(20, status)):
                self.assertEqual(fence.Call.result(call), {"content": [{"type": "text", "text": text}], "isError": failed})

    def test_output_left_out_names_the_end_and_how_to_keep_long_output(self):
        call = Mock(output=10, pid=20, size=fence.KEPT + 1, ends=time.monotonic(), kept=[(b"end\n", 0)])
        with patch("os.close"), patch("os.waitpid", return_value=(20, 0)):
            text = fence.Call.result(call)["content"][0]["text"]
        self.assertIn("what follows is the end", text)
        self.assertIn("write long output to a file and read that file in parts", text.lower())

    def test_carriage_return_keeps_the_unoverwritten_suffix_of_a_line(self):
        for said, shown, left in (
            (b"abcdef\rxy\n", "xycdef\n", 3),
            (b"abcdef\rxy\r1234", "1234ef", 8),
            (b"start\r\nabcdef\rxy\r\nend\n", "start\r\nxycdef\r\nend\n", 3),
            ("界abc\rxy\n".encode(), "xyabc\n", 2),
            ("界abc\rx\n".encode(), "x abc\n", 1),
        ):
            call = Mock(output=10, pid=20, size=len(said), ends=time.monotonic(), kept=[(said, 0)])
            with self.subTest(said=said), patch("os.close"), patch("os.waitpid", return_value=(20, 0)):
                text = fence.Call.result(call)["content"][0]["text"]
                self.assertEqual(text.partition("\n")[2], shown)
                self.assertIn(f"Without {left} overwritten characters.", text)

    def test_ascii_progress_needs_no_unicode_width_checks(self):
        said = b"1234567890\r" + b"abcdef\r" * 100 + "界\n".encode()
        call = Mock(output=10, pid=20, size=len(said), ends=1, kept=[(said, 0)])
        with patch("os.close"), patch("os.waitpid", return_value=(20, 0)), \
                patch("fence.unicodedata.combining", wraps=fence.unicodedata.combining) as combining:
            text = fence.Call.result(call)["content"][0]["text"]
        self.assertEqual(text.partition("\n")[2], "界cdef7890\n")
        combining.assert_called_once_with("界")

    def test_repeated_characters_are_measured_once_when_folding_output(self):
        said = ("界" * 100 + "\rx\n").encode()
        call = Mock(output=10, pid=20, size=len(said), ends=time.monotonic(), kept=[(said, 0)])
        with patch("os.close"), patch("os.waitpid", return_value=(20, 0)), \
                patch("fence.unicodedata.combining", wraps=fence.unicodedata.combining) as combining:
            text = fence.Call.result(call)["content"][0]["text"]
        self.assertEqual(text.partition("\n")[2], "x " + "界" * 99 + "\n")
        combining.assert_called_once_with("界")

    def test_carriage_return_folding_skips_overwritten_segments(self):
        said = (b"a" * 20 + b"\r") * 100 + b"b" * 40 + b"\n"
        call = Mock(output=10, pid=20, size=len(said), ends=time.monotonic(), kept=[(said, 0)])
        with patch("os.close"), patch("os.waitpid", return_value=(20, 0)), \
                patch("fence.unicodedata.combining", wraps=fence.unicodedata.combining) as combining:
            text = fence.Call.result(call)["content"][0]["text"]
        self.assertEqual(text.partition("\n")[2], "b" * 40 + "\n")
        self.assertLessEqual(combining.call_count, 40)

    def test_waiting_for_timeouts_does_not_scan_all_running_calls(self):
        reads = 0

        class Tracked:
            def __init__(self, request):
                self.request, self._ends = request, float("inf")

            @property
            def ends(self):
                nonlocal reads
                reads += 1
                return self._ends

            def read(self):
                return b""

            def stop(self):
                pass

            def result(self):
                return {"ok": True}

        running = [Tracked(number) for number in range(100)]
        lines = b"".join(
            json.dumps(dict(id=number, method="tools/call", params=dict(name="run", arguments=dict(command="true")))).encode() + b"\n"
            for number in range(100)
        )
        ready = [([0], [], []), *[([call], [], []) for call in running], ([0], [], [])]
        with patch("fence.Call", side_effect=running), patch("select.select", side_effect=ready), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        self.assertLess(reads, 500)

    def test_finished_calls_are_released_behind_a_running_call(self):
        made, released = [], []

        class Command:
            def __init__(self, request):
                self.request = request
                self.ends = time.monotonic() + (100 if request == 1 else 200)

            def read(self):
                return b""

            def stop(self):
                pass

            def result(self):
                return {"ok": True}

        def make_call(request, *args):
            call = Command(request)
            made.append((request, weakref.ref(call)))
            return call

        step, reads = 0, 0
        lines = b"".join(
            json.dumps(dict(id=number, method="tools/call", params=dict(name="run", arguments=dict(command="true")))).encode() + b"\n"
            for number in range(1, 6)
        )

        def choose(read, *_):
            nonlocal step
            step += 1
            if step == 2:
                return [call for call in read if call != 0 and call.request != 1], [], []
            return [0], [], []

        def read_stdin(fd, size):
            nonlocal reads
            reads += 1
            if reads == 1:
                return lines
            released.extend(reference() is None for request, reference in made if request != 1)
            return b""

        with patch("fence.Call", make_call), patch("select.select", choose), patch("os.read", read_stdin), \
                redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        self.assertEqual(released, [True] * 4)

    def test_no_clock_is_read_when_no_call_waits_on_time(self):
        pings = [(json.dumps(dict(id=number, method="ping")) + "\n").encode() for number in range(100)]
        said = io.StringIO()
        with patch("select.select", side_effect=[([0], [], [])] * 101), patch("os.read", side_effect=[*pings, b""]), \
                patch("time.monotonic") as clock, redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(len(said.getvalue().splitlines()), 100)
        clock.assert_not_called()

    def test_finishing_all_calls_clears_deadlines_without_popping_each_one(self):
        running = [
            Mock(request=number, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
            for number in range(100)
        ]
        lines = b"".join(
            json.dumps(dict(id=number, method="tools/call", params=dict(name="run", arguments=dict(command="true")))).encode() + b"\n"
            for number in range(100)
        )
        ready = [([0], [], []), (running, [], []), ([0], [], [])]
        with patch("fence.Call", side_effect=running), patch("select.select", side_effect=ready), \
                patch("os.read", side_effect=[lines, b""]), patch("fence.heapq.heappop", wraps=fence.heapq.heappop) as pop, \
                redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        pop.assert_not_called()

    def test_finished_calls_are_compacted_from_deadlines_while_another_runs(self):
        now = time.monotonic()
        first = Mock(request=0, ends=now + 100, read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        short = [
            Mock(request=number, ends=now + 200, read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
            for number in range(1, 101)
        ]
        last = Mock(request=101, ends=now + 300, read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        running = [first, *short, last]
        lines = b"".join(
            json.dumps(dict(id=number, method="tools/call", params=dict(name="run", arguments=dict(command="true")))).encode() + b"\n"
            for number in range(102)
        )
        ready = [([0], [], []), (short, [], []), ([first], [], []), ([0], [], [])]
        with patch("fence.Call", side_effect=running), patch("select.select", side_effect=ready), \
                patch("os.read", side_effect=[lines, b""]), patch("fence.heapq.heappop", wraps=fence.heapq.heappop) as pop, \
                redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        self.assertEqual(pop.call_count, 1)

    def test_waiting_for_the_last_process_reads_no_proc_file_with_a_pidfd(self):
        status, ours = os.pipe()
        os.write(ours, b'{"child-pid": 7}\n')
        pidfd, writer = os.pipe()
        os.close(writer)
        running, zombie = "7 (sh) R 0", "7 (sh) Z 0"
        choose = fence.select.select
        with patch.object(os, "pidfd_open", return_value=pidfd, create=True) as opened, \
                patch.object(fence.select, "select", wraps=choose) as waiting, \
                patch.object(Path, "read_text", side_effect=[running, running, zombie]) as read_text:
            fence.wait_for_the_rest(status, ours)
        read_text.assert_not_called()
        opened.assert_called_once_with(7)
        waiting.assert_called_once_with([pidfd], [], [])

    def test_waiting_for_the_last_process_ignores_broken_status_json(self):
        lines = [b"{\n", b"[]\n", b'{"child-pid":7,"x":"\xed\xa0\x80"}\n']
        lines += [json.dumps({"child-pid": pid}).encode() + b"\n" for pid in (True, "7", 7.0, 0, -1, 1 << 31)]
        for broken in lines:
            status, ours = os.pipe()
            os.write(ours, broken)
            with self.subTest(broken), patch.object(os, "pidfd_open", side_effect=OSError, create=True) as opened, \
                    patch.object(Path, "read_text", side_effect=OSError) as read_text:
                fence.wait_for_the_rest(status, ours)
                opened.assert_not_called()
                read_text.assert_not_called()

    def test_waiting_for_the_last_process_drains_non_utf8_status_bytes(self):
        status, ours = os.pipe()
        os.write(ours, b'{"child-pid": 7}\n\xff')
        pidfd, writer = os.pipe()
        os.close(writer)
        with patch.object(os, "pidfd_open", return_value=pidfd, create=True) as opened, \
                patch.object(fence.select, "select") as waiting:
            fence.wait_for_the_rest(status, ours)
        opened.assert_called_once_with(7)
        waiting.assert_called_once_with([pidfd], [], [])

    def test_rules_for_many_folders_are_joined_once(self):
        copied = [0]

        class Counted(str):
            def __add__(self, right):
                copied[0] += len(self) + len(right)
                return Counted(str(self) + right)

        folders = {f"/writable/{number}": number for number in range(100)}
        with patch("fence.RULES", Counted("(version 1)\n")), patch("os.open", side_effect=OSError), \
                patch("fence.aside"):
            argv = fence.on_mac(folders, ["true"])
        rules = argv[argv.index("-p") + 1]
        self.assertEqual(rules.count("file-write-unlink"), 100)
        self.assertEqual(copied[0], 0)

    def test_macos_has_to_list_the_servers_that_are_there(self):
        nothing = subprocess.CompletedProcess([], 0, b",state,\nlaunchd.1,,\nudp4 *:5353<->*:*,,\n")
        with patch("subprocess.run", return_value=nothing), patch("fence.aside"), self.assertRaises(OSError):
            fence.on_mac({}, ["true"], True)

    def test_macos_closes_no_port_when_no_other_server_runs(self):
        only_ours = subprocess.CompletedProcess([], 0, b"tcp4 127.0.0.1:5000<->*:*,Listen,\n")
        with patch("socket.create_server") as server, patch("subprocess.run", return_value=only_ours), \
                patch("os.open", side_effect=OSError), patch("fence.aside"):
            server.return_value.__enter__.return_value.getsockname.return_value = ("127.0.0.1", 5000)
            argv = fence.on_mac({}, ["true"], True)
        rules = argv[argv.index("-p") + 1]
        self.assertIn('(allow network-outbound (remote tcp4 "localhost:*")', rules)
        self.assertNotIn("(deny network-outbound )", rules)

    def test_macos_ends_options_before_the_program(self):
        with patch("os.open", side_effect=OSError), patch("fence.aside"):
            argv = fence.on_mac({}, ["-p", "(version 1)(allow default)", "true"])
        self.assertEqual(argv[-4:], ["--", "-p", "(version 1)(allow default)", "true"])

    def test_macos_closes_the_terminal_after_detaching_from_it(self):
        with patch("os.open", return_value=7) as opened, patch("fcntl.ioctl") as ioctl, \
                patch("os.close") as close, patch("fence.aside"):
            fence.on_mac({}, ["true"])
        opened.assert_called_once_with("/dev/tty", os.O_RDWR)
        ioctl.assert_called_once()
        close.assert_called_once_with(7)

    def test_aside_waits_only_for_its_own_child(self):
        with patch("os.fork", return_value=42), patch("os.waitpid", return_value=(42, 0)) as waitpid:
            fence.aside(lambda: None)
        waitpid.assert_called_once_with(42, 0)

    def test_aside_refuses_to_start_without_a_watcher(self):
        with patch("os.fork", return_value=42), patch("os.waitpid", return_value=(42, 1 << 8)), \
                self.assertRaises(OSError) as error:
            fence.aside(lambda: None)
        self.assertIn("watcher did not start", str(error.exception))

    def test_aside_exits_the_watcher_even_when_it_fails(self):
        def fail():
            raise OSError("boom")

        with patch("os.fork", side_effect=[0, 0]), patch("os.setsid"), \
                patch("os._exit", side_effect=SystemExit(0)) as leave, self.assertRaises(SystemExit):
            fence.aside(fail)
        leave.assert_called_once_with(0)

    def test_a_reset_input_connection_stops_a_running_call(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        line = json.dumps(call).encode() + b"\n"
        running = Mock(request=1, ends=float("inf"), read=Mock(return_value=b""))
        with patch("fence.Call", return_value=running), patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[line, ConnectionResetError(104, "Connection reset by peer")]), \
                redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        running.stop.assert_called_once_with()
        running.read.assert_called_once_with()
        running.result.assert_called_once_with()

    def test_a_reset_output_connection_stops_a_running_call(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, dict(id=2, method="ping")))
        running = Mock(request=1, ends=float("inf"), read=Mock(side_effect=[b"last", b""]))
        said = Mock()
        said.flush.side_effect = ConnectionResetError(104, "Connection reset by peer")
        with patch("fence.Call", return_value=running), patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[lines]), redirect_stdout(said):
            fence.serve({}, 0)
        said.flush.assert_called_once_with()
        running.stop.assert_called_once_with()
        self.assertEqual(running.read.call_count, 2)
        running.result.assert_called_once_with()

    def test_an_output_connection_that_would_block_stops_a_running_call(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, dict(id=2, method="ping")))
        running = Mock(request=1, ends=float("inf"), read=Mock(side_effect=[b"last", b""]))
        said = Mock()
        said.flush.side_effect = BlockingIOError(11, "Resource temporarily unavailable")
        with patch("fence.Call", return_value=running), patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[lines]), redirect_stdout(said):
            fence.serve({}, 0)
        said.flush.assert_called_once_with()
        running.stop.assert_called_once_with()
        self.assertEqual(running.read.call_count, 2)
        running.result.assert_called_once_with()

    def test_ending_the_server_closes_and_reaps_running_calls(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="sleep 60")))
        line = json.dumps(call).encode() + b"\n"
        running = Mock(request=1, ends=float("inf"), read=Mock(return_value=b""))
        with patch("fence.Call", return_value=running), patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[line, b""]), redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        running.stop.assert_called_once_with()
        running.read.assert_called_once_with()
        running.result.assert_called_once_with()


@unittest.skipUnless(fence_starts(), "no fence starts here: it needs bubblewrap on Linux, and none starts inside another")
class FenceTests(unittest.TestCase):
    options = ()
    works = "read connect look-up own-socket own-terminal own-child null stderr".split()

    def setUp(self):
        folder = tempfile.TemporaryDirectory(dir="/var/tmp")  # Bubblewrap gives a program a /tmp of its own.
        self.addCleanup(folder.cleanup)
        self.out = Path(folder.name).resolve()
        self.room, self.kept = self.out / "room", self.out / "kept"
        self.room.mkdir()
        self.kept.mkdir()
        (self.out / "mine").write_text("mine")
        self.argv = [*FENCE, "--write", self.room, "--write", self.kept, *self.options, "--"]

    def inside(self, code):
        done = subprocess.run(
            [*self.argv, sys.executable, "-c", ATTEMPT + code, self.out], cwd=self.room,
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60)
        self.assertEqual(done.returncode, 0, done.stderr)
        return done.stdout.split()

    def refused(self, *ways):
        """Those that macOS would not allow a program in here. To ask does nothing."""
        ask = ctypes.CDLL(None).sandbox_check
        ask.argtypes = ctypes.c_int, ctypes.c_char_p, ctypes.c_int
        with subprocess.Popen([*self.argv, "/bin/sh", "-c", "echo up; exec sleep 60"], stdout=subprocess.PIPE) as program:
            program.stdout.readline()
            refused = [way for way in ways if ask(program.pid, way[0].encode(), way[1], *(ctypes.c_char_p(name.encode()) for name in way[2:]))]
            program.kill()
        return refused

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
        self.assertEqual(worked, self.works)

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

    @unittest.skipIf(MAC, "Docker Desktop has its socket there on Linux, and macOS closes all sockets")
    def test_it_cannot_reach_docker_desktop_in_the_home_folder(self):
        for folder in "desktop", "run":
            with self.subTest(folder), patch.dict(os.environ, HOME=str(self.out)), socket.socket(socket.AF_UNIX) as server:
                place = self.out / ".docker" / folder / "docker.sock"
                place.parent.mkdir(parents=True)
                server.bind(str(place))
                server.listen()
                worked = self.inside(f"""
attempt("socket", lambda: socket.socket(socket.AF_UNIX).connect({str(place)!r}))
attempt("home", lambda: (pathlib.Path(sys.argv[1]) / "mine").read_text())
""")
                self.assertEqual(worked, ["home"])

    @unittest.skipIf(MAC or os.geteuid(), "only root on Linux has rights to give up")
    def test_a_program_of_root_cannot_open_the_fence_from_inside(self):
        worked = self.inside("""
import ctypes
def writable():
    around = pathlib.Path(sys.argv[1])
    while not around.is_mount():
        around = around.parent
    if ctypes.CDLL(None).mount(None, bytes(around), None, 32 | 4096, None):  # MS_REMOUNT and MS_BIND, without MS_RDONLY.
        raise OSError
attempt("writable", writable)
attempt("outside", lambda: (pathlib.Path(sys.argv[1]) / "new").write_text("x"))
print(*[line.split()[1].strip("0") for line in open("/proc/self/status") if line.startswith("CapEff")])
attempt("inside", lambda: pathlib.Path("new").write_text("x"))
""")
        self.assertEqual(worked, ["inside"])
        self.assertFalse((self.out / "new").exists())

    @unittest.skipUnless(MAC, "these are ways of macOS")
    def test_no_app_disk_or_setting_changes_for_it(self):
        ways = [(way, 0) for way in "lsopen appleevent-send job-creation user-preference-write file-mount mach-priv-task-port".split()]
        ways.append(("mach-lookup", 12, "com.example.helper"))  # An XPC service. It would run outside.
        self.assertEqual(self.refused(*ways, ("file-read-data", 0)), ways)

    def test_the_exit_code_and_the_output_are_the_programs_own(self):
        done = subprocess.run([*self.argv, "sh", "-c", "yes | head -1; exit 7"], capture_output=True, text=True)
        self.assertEqual((done.returncode, done.stdout, done.stderr), (7, "y\n", ""))
        missing = subprocess.run([*FENCE, "--write", self.out / "nowhere", "--", "true"], capture_output=True, text=True)
        self.assertEqual(
            (missing.returncode, missing.stderr),
            (69, f"A folder to write in is missing: {self.out / 'nowhere'}. Create it or name an existing folder.\n"),
        )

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

    def test_who_leaves_a_server_waits_for_nobody_that_is_gone(self):
        gone = LEAVE.replace('os.write(says, b".")', "os._exit(0)")
        self.assertNotEqual(gone, LEAVE)
        done = subprocess.run([sys.executable, "-c", gone], capture_output=True, timeout=30)
        self.assertEqual(done.returncode, 0, done.stderr)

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
            more = os.read(terminal, 1000)
            self.assertTrue(more, said)
            said += more
        os.waitpid(pid, 0)
        os.close(terminal)
        self.assertNotIn(b"typed", said)


@unittest.skipUnless(LOCAL, "no fence without a network starts here")
class LocalTests(FenceTests):
    """All of the above holds, but it reaches no server that was there before and looks up no name."""
    options = "--local",
    works = [way for way in FenceTests.works if way != "connect" and not (MAC and way == "look-up")]

    def test_it_has_no_network_but_its_own_servers(self):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as there:
            there.bind(("127.0.0.1", 0))
            worked = self.inside(f"""
def connect(address, kind):
    family = socket.AF_INET6 if ":" in address else socket.AF_INET
    with socket.socket(family, kind) as server, socket.socket(family, kind) as client:
        client.setblocking(False)
        place = address, 9
        if address in ("127.0.0.1", "::1"):
            server.bind((address, 0))
            place = server.getsockname()
            if kind == socket.SOCK_STREAM:
                server.listen()
        error = client.connect_ex(place)
        if error not in (0, errno.EINPROGRESS):
            raise OSError(error)
for name, kind in ("tcp", socket.SOCK_STREAM), ("udp", socket.SOCK_DGRAM):
    for address in "192.0.2.1", "2001:db8::1", "127.0.0.1", "::1":
        attempt(name + address, lambda: connect(address, kind))
attempt("localhost", lambda: socket.getaddrinfo("localhost", 80))
attempt("", lambda: socket.socket(socket.AF_INET, socket.SOCK_DGRAM).sendto(b"x", {there.getsockname()}))
""")
            there.setblocking(False)
            with self.assertRaises(BlockingIOError):
                there.recv(1)
        # Linux can be without IPv6.
        self.assertEqual([name for name in worked if MAC or "::1" not in name],
                         ["tcp127.0.0.1", *["tcp::1"] * MAC, "udp127.0.0.1", *["udp::1"] * MAC, "localhost"])

    @unittest.skipUnless(MAC, "these are services of macOS")
    def test_it_finds_only_the_services_that_it_needs(self):
        meet = "org.chromium.Chromium.MachPortRendezvousServer.1"
        needed = [("mach-lookup", 2, name) for name in ("com.apple.FSEvents", "com.apple.system.opendirectoryd.libinfo", meet)]
        others = [("mach-lookup", 2, name) for name in (
            "com.apple.nsurlsessiond", "com.apple.dnssd.service", "com.apple.SystemConfiguration.configd",
            "com.apple.SecurityServer", "com.apple.pasteboard.1", "com.example.other")]
        others.append(("mach-register", 2, "com.example.own"))
        self.assertEqual(self.refused(*needed, ("mach-register", 2, meet), *others), others)


@unittest.skipIf(MAC and not LOCAL, "no fence starts inside another")
class ServerTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.addCleanup(folder.cleanup)
        self.out = Path(folder.name).resolve()
        self.room, env = self.out / "room", dict(os.environ)
        self.room.mkdir()
        (self.out / "also").mkdir()
        if not LOCAL:
            (self.out / "bwrap").write_text(NO_FENCE)
            (self.out / "bwrap").chmod(0o755)
            env["PATH"] = f"{self.out}:{env['PATH']}"
        self.server = subprocess.Popen(
            [*FENCE, "--write", self.room, "--write", self.out / "also", "--serve"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.addCleanup(self.server.__exit__, None, None, None)

    def tell(self, line=None, **frame):
        self.server.stdin.write((line or json.dumps(dict(jsonrpc="2.0", **frame)).encode()) + b"\n")
        self.server.stdin.flush()

    def hear(self):
        return json.loads(self.server.stdout.readline())

    def call(self, number=1, **given):
        self.tell(id=number, method="tools/call", params=dict(name="run", arguments=given))

    def answer(self, number=1):
        said = self.hear()
        self.assertEqual(said["id"], number)
        return said["result"]["content"][0]["text"], said["result"]["isError"]

    def run_it(self, command, **more):
        self.call(command=command, **more)
        return self.answer()

    def test_from_the_first_words_to_an_answer(self):
        for asked, spoken in ("2025-06-18", "2025-06-18"), ("2099-01-01", "2025-11-25"):
            self.tell(id=asked, method="initialize", params=dict(
                protocolVersion=asked, capabilities={}, clientInfo=dict(name="test", version="1")))
            said = self.hear()
            self.assertEqual((said["id"], said["result"]["protocolVersion"]), (asked, spoken))
            self.assertEqual(said["result"]["capabilities"], {"tools": {}})
        self.tell(method="notifications/initialized")
        self.tell(id=1, method="tools/list")
        tool, = self.hear()["result"]["tools"]
        self.assertEqual((tool["name"], tool["inputSchema"]["required"]), ("run", ["command"]))
        # It starts in the first folder and has nothing to read. Both ways to speak count.
        self.assertEqual(self.run_it("pwd; cat; echo wrong >&2; exit 3"), (f"Exit code 3.\n{self.room}\nwrong\n", True))
        self.assertEqual(self.run_it("echo x > new"), ("Exit code 0.\n", False))
        self.assertEqual((self.room / "new").read_text(), "x\n")
        self.server.stdin.close()
        self.assertEqual((self.server.stdout.read(), self.server.wait(30)), (b"", 0))

    def test_a_request_without_a_final_newline_says_how_to_end_it(self):
        self.server.stdin.write(b'{"jsonrpc": "2.0", "id": 1, "method": "ping"}')
        self.server.stdin.close()
        said = self.hear()
        self.assertEqual((said["id"], said["error"]["code"]), (None, -32700))
        self.assertIn("End each JSON request with a newline", said["error"]["message"])

    def test_what_it_does_not_understand_is_an_error_and_not_its_end(self):
        for line in b"{", b"7", b"[]", b"\xff", b"[" * 100000:
            self.tell(line)
            said = self.hear()
            self.assertEqual((said["id"], said["error"]["code"]), (None, -32700))
        self.tell(id=1, method="server/discover")
        self.assertEqual(self.hear()["error"]["code"], -32601)
        for given in {}, dict(command=1), dict(command="true", seconds=0), dict(command="true", seconds=5000), dict(command="true", seconds="1"):
            self.call(**given)
            self.assertEqual(self.answer(), ("Follow the schema of the tool.", True))
        self.tell(id=2, method="ping")
        self.assertEqual(self.hear(), {"jsonrpc": "2.0", "id": 2, "result": {}})

    def test_of_a_long_output_the_end_is_kept(self):
        text, failed = self.run_it("yes | head -c 20000; echo end")
        self.assertTrue(text.startswith(
            "Exit code 0. The first 12004 bytes of its output are left out; what follows is the end."
            " Write long output to a file and read that file in parts.\ny\n"), text[:90])
        self.assertTrue(text.endswith("y\nend\n"))
        self.assertLess(len(text), 10000)
        self.assertFalse(failed)

    def test_calls_run_side_by_side(self):
        # It gives up by itself. A test that is stopped cannot always take it along.
        self.call(1, command="until [ -e go ] || [ $((n += 1)) -gt 300 ]; do sleep 0.1; done; [ -e go ] && echo first")
        self.call(2, command="touch go")
        said = {one["id"]: one["result"]["content"][0]["text"] for one in (self.hear(), self.hear())}
        self.assertEqual(said, {1: "Exit code 0.\nfirst\n", 2: "Exit code 0.\n"})

    @unittest.skipUnless(LOCAL, "this is what the fence does")
    def test_its_commands_have_no_network(self):
        for host, family in ("127.0.0.1", socket.AF_INET), ("::1", socket.AF_INET6):
            if MAC or family == socket.AF_INET:  # Linux can be without IPv6.
                with self.subTest(host), socket.create_server((host, 0), family=family) as server:
                    code = f"import socket; socket.create_connection({server.getsockname()[:2]}, 5)"
                    self.assertIn("Exit code 1.", self.run_it(f"'{sys.executable}' -c \"{code}\"")[0])

    @unittest.skipUnless(LOCAL, "this is what the fence does")
    def test_a_link_in_place_of_its_folder_opens_nothing(self):
        outside = self.out / "outside"
        outside.mkdir()
        self.run_it("true")  # From here on it knows the folder.
        self.room.rename(self.out / "moved")
        self.room.symlink_to(outside)
        self.run_it(f"echo x > new; echo x > '{self.room}/new'; echo x > '{outside}/new'")
        self.assertEqual(list(outside.iterdir()), [])

    @unittest.skipUnless(LOCAL, "this is what the fence does")
    def test_nothing_that_a_command_started_is_left(self):
        leave = "'{}' -c 'import os, time; os.setsid(); os.mkdir(\"up{}\"); time.sleep(60)' > {} & until [ -d up{} ]; do sleep 0.02; done; {}"
        ends = {"by itself": ("Exit code 0.\n", False), "time": ("Stopped after 1 seconds, with all that it started.\n", True)}
        self.assertEqual(self.run_it("true"), ends["by itself"])  # Or the pipes below would wait forever.
        for number, end in enumerate((*ends, "cancelled", "end of input", "killed")):
            with self.subTest(end):
                if end == "killed":  # The end of its input was also the end of the server.
                    self.doCleanups()
                    self.setUp()
                started, pipe = time.monotonic(), self.room / str(number)
                os.mkfifo(pipe)
                then = "true" if end == "by itself" else "sleep 60"
                # Nobody waits here for one that was ended before it could open its side.
                with open(pipe, opener=lambda path, flags: os.open(path, flags | os.O_NONBLOCK)) as left:
                    self.call(number, command=leave.format(sys.executable, number, number, number, then), seconds=1 if end == "time" else 100)
                    while end not in ends and not (self.room / f"up{number}").exists():
                        self.assertLess(time.monotonic() - started, 30)
                        time.sleep(0.02)
                    os.set_blocking(left.fileno(), True)  # It ends when the last process that has it open is gone.
                    if end == "killed":
                        self.server.kill()
                    elif end == "cancelled":
                        self.tell(method="notifications/cancelled", params=dict(requestId=number))
                        self.assertEqual(self.run_it("sleep 1"), ("Exit code 0.\n", False))  # And no word about the other.
                    else:
                        if end == "end of input":
                            self.server.stdin.close()
                            self.server.wait(30)
                        else:
                            self.assertEqual(self.answer(number), ends[end])
                        os.set_blocking(left.fileno(), False)  # It said that all are gone.
                    self.assertEqual(left.read(), "")
                self.assertLess(time.monotonic() - started, 30)


if __name__ == "__main__":
    unittest.main()
