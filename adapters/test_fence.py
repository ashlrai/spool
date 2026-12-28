"""A program in the fence writes only where it may. This computer's own fence
runs here, around harmless programs in a temporary folder."""
from contextlib import redirect_stderr, redirect_stdout
import ctypes
import errno
import fcntl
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
    def test_starting_a_command_scans_the_path_once(self):
        places = [f"/tools/{number}" for number in range(100)]
        scans = []

        def which(command, path=None):
            scanned = os.environ["PATH"].split(os.pathsep) if path is None else [path]
            scans.extend(scanned)
            return os.path.join(places[-1], "bwrap") if places[-1] in scanned else None

        with patch("sys.platform", "linux"), patch.dict(os.environ, PATH=os.pathsep.join(places)), \
                patch("sys.argv", ["fence.py", "--", "true"]), patch("os.listdir", return_value=[]), \
                patch("shutil.which", side_effect=which), patch("fence.aside") as aside, \
                patch("os.execv"), patch("signal.signal"):
            fence.main()
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertEqual(len(scans), 100)

    def test_without_bubblewrap_it_says_what_to_install(self):
        said = io.StringIO()
        with patch("sys.platform", "linux"), patch("shutil.which", return_value=None), \
                patch("sys.argv", ["fence.py", "--", "true"]), redirect_stderr(said), self.assertRaises(SystemExit) as end:
            fence.main()
        self.assertEqual(end.exception.code, 69)
        self.assertIn("install bubblewrap", said.getvalue())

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

    def test_entering_the_fence_restores_the_file_size_signal(self):
        was = {number: signal.getsignal(number) for number in (signal.SIGCHLD, signal.SIGPIPE, signal.SIGXFSZ)}
        try:
            signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
            with patch("sys.platform", "linux"), patch("fence.on_linux", return_value=["/usr/bin/bwrap"]), \
                    patch("os.execv"):
                fence.enter({}, ["true"], False)
            self.assertEqual(signal.getsignal(signal.SIGXFSZ), signal.SIG_DFL)
        finally:
            for number, handler in was.items():
                signal.signal(number, handler)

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
        self.assertIn("Check its access permissions or name another folder, then retry.", said.getvalue())

    def test_a_failed_folder_open_closes_folders_already_held(self):
        with tempfile.TemporaryDirectory() as place:
            held = os.open(place, os.O_RDONLY | os.O_DIRECTORY)
            try:
                with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                        patch("sys.argv", ["fence.py", "--write", place, "--write", place + "/other", "--", "true"]), \
                        patch("os.path.exists", return_value=True), patch("os.path.isdir", return_value=True), \
                        patch("os.open", side_effect=[held, PermissionError(13, "Permission denied")]), \
                        patch("fence.enter") as enter, redirect_stderr(io.StringIO()), \
                        self.assertRaises(SystemExit) as end:
                    fence.main()
                enter.assert_not_called()
                self.assertEqual(end.exception.code, 69)
                with self.assertRaises(OSError):
                    os.fstat(held)
            finally:
                try:
                    os.close(held)
                except OSError:
                    pass

    def test_a_folder_that_has_become_a_file_cannot_start_the_fence(self):
        with tempfile.NamedTemporaryFile() as item:
            said = io.StringIO()
            with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                    patch("sys.argv", ["fence.py", "--write", item.name, "--", "true"]), \
                    patch("os.path.isdir", return_value=True), patch("fence.enter") as enter, \
                    redirect_stderr(said), self.assertRaises(SystemExit) as end:
                fence.main()
        enter.assert_not_called()
        self.assertEqual(end.exception.code, 69)
        self.assertIn("Could not open a folder to write in", said.getvalue())

    def test_a_folder_on_a_standard_descriptor_is_moved_out_of_the_way(self):
        with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                patch("sys.argv", ["fence.py", "--write", "/room", "--", "true"]), \
                patch("os.path.exists", return_value=True), patch("os.path.isdir", return_value=True), \
                patch("os.path.realpath", return_value="/room"), patch("os.listdir", return_value=[]), \
                patch("os.open", return_value=2), patch("fcntl.fcntl", return_value=9) as duplicate, \
                patch("os.close") as close, patch("os.set_inheritable") as inherit, patch("fence.enter") as enter:
            fence.main()
        duplicate.assert_called_once_with(2, fcntl.F_DUPFD, 3)
        inherit.assert_called_once_with(9, False)
        close.assert_called_once_with(2)
        enter.assert_called_once_with({"/room": 9}, ["true"], False)

    def test_a_fence_that_cannot_start_exits_with_an_error(self):
        said = io.StringIO()
        with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                patch("sys.argv", ["fence.py", "--", "true"]), \
                patch("fence.enter", side_effect=OSError("the watcher did not start")), \
                redirect_stderr(said), self.assertRaises(SystemExit) as end:
            fence.main()
        self.assertEqual(end.exception.code, 69)
        self.assertIn("Could not start the fence", said.getvalue())
        self.assertIn("the watcher did not start", said.getvalue())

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

    def test_a_repeated_folder_is_checked_and_resolved_once(self):
        with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                patch("sys.argv", ["fence.py", *["--write", "/room"] * 100, "--", "true"]), \
                patch("os.path.exists", return_value=True) as exists, \
                patch("os.path.isdir", return_value=True) as isdir, \
                patch("os.path.realpath", return_value="/room") as resolve, \
                patch("os.open", return_value=7) as opened, patch("fence.enter") as enter:
            fence.main()
        exists.assert_called_once_with("/room")
        isdir.assert_called_once_with("/room")
        resolve.assert_called_once_with("/room")
        opened.assert_called_once_with("/room", os.O_RDONLY | os.O_DIRECTORY)
        enter.assert_called_once_with({"/room": 7}, ["true"], False)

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

    def test_what_is_left_ends_when_ps_breaks_off_its_list(self):
        listings = [b" 1\n", b" 1\n 7\n", b" 1\n"]

        def ps(argv, check=False, **_):
            said = listings.pop(0)
            if len(listings) == 2 and check:
                raise subprocess.CalledProcessError(-signal.SIGKILL, argv, said)
            return Mock(stdout=said)

        with patch("fence.select"), patch("ctypes.CDLL") as library, patch("time.sleep"), \
                patch("subprocess.run", side_effect=ps), patch("os.kill") as kill:
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid == 7 and service.value == b"fence")
            fence.end_the_rest("fence", 1)
        kill.assert_called_once_with(7, signal.SIGKILL)

    def test_what_is_left_ends_when_one_kill_is_refused(self):
        listings = [Mock(stdout=b" 7\n 8\n"), Mock(stdout=b" 1\n")]
        refusal = PermissionError(errno.EPERM, "Operation not permitted")
        with patch("fence.select"), patch("ctypes.CDLL") as library, patch("time.sleep"), \
                patch("subprocess.run", side_effect=listings), patch("os.kill", side_effect=[refusal, None]) as kill:
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid in (7, 8) and service.value == b"fence")
            fence.end_the_rest("fence", 1)
        self.assertEqual([one.args for one in kill.call_args_list], [(7, signal.SIGKILL), (8, signal.SIGKILL)])

    def test_several_refused_kills_pause_only_once(self):
        listings = [Mock(stdout=b" 7\n 8\n 9\n"), Mock(stdout=b" 1\n")]
        refusal = PermissionError(errno.EPERM, "Operation not permitted")
        with patch("fence.select"), patch("ctypes.CDLL") as library, patch("time.sleep") as sleep, \
                patch("subprocess.run", side_effect=listings), patch("os.kill", side_effect=[refusal, refusal, None]) as kill:
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid in (7, 8, 9) and service.value == b"fence")
            fence.end_the_rest("fence", 1)
        self.assertEqual(kill.call_count, 3)
        sleep.assert_called_once_with(0.1)

    def test_a_process_that_stays_refused_is_not_listed_ten_times_a_second(self):
        slept = [0]

        def sleep(seconds):
            slept[0] += seconds

        def ps(*_, **__):
            return Mock(stdout=b" 7\n" if slept[0] < 10 else b" 1\n")

        refusal = PermissionError(errno.EPERM, "Operation not permitted")
        with patch("fence.select"), patch("ctypes.CDLL") as library, patch("time.sleep", side_effect=sleep), \
                patch("subprocess.run", side_effect=ps) as run, patch("os.kill", side_effect=refusal):
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid == 7 and service.value == b"fence")
            fence.end_the_rest("fence", 1)
        self.assertLess(run.call_count, 20)

    def test_a_killed_process_that_stays_is_not_listed_without_a_pause(self):
        slept = [0]

        def sleep(seconds):
            slept[0] += seconds

        def ps(*_, **__):  # Without a pause, this ends after 100 lists.
            return Mock(stdout=b" 7\n" if slept[0] < 10 and run.call_count < 100 else b" 1\n")

        with patch("fence.select"), patch("ctypes.CDLL") as library, patch("time.sleep", side_effect=sleep), \
                patch("subprocess.run", side_effect=ps) as run, patch("os.kill") as kill:
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid == 7 and service.value == b"fence")
            fence.end_the_rest("fence", 1)
        kill.assert_called_with(7, signal.SIGKILL)
        self.assertLess(run.call_count, 20)

    def test_what_is_left_ends_when_a_starter_is_already_gone(self):
        listings = [Mock(stdout=b" 7\n"), Mock(stdout=b" 1\n")]
        with patch("fence.select") as events, patch("ctypes.CDLL") as library, \
                patch("subprocess.run", side_effect=listings), patch("os.kill") as kill:
            events.kqueue.return_value.control.side_effect = ProcessLookupError(errno.ESRCH, "No such process")
            library.return_value.sandbox_check.side_effect = (
                lambda pid, operation, kind, service: pid == 7 and service.value == b"fence")
            fence.end_the_rest("fence", 1)
        kill.assert_called_once_with(7, signal.SIGKILL)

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

    def test_an_agent_that_no_longer_reads_ends_the_server_cleanly(self):
        with tempfile.TemporaryDirectory() as place:
            room = os.path.join(place, "room")
            os.mkdir(room)
            Path(place, "bwrap").write_text(NO_FENCE)
            Path(place, "bwrap").chmod(0o755)
            reader, writer = os.pipe()
            os.close(reader)
            try:
                done = subprocess.run(
                    [*FENCE, "--write", room, "--serve"], input=b'{"id": 1, "method": "ping"}\n', stdout=writer,
                    stderr=subprocess.PIPE, env=dict(os.environ, PATH=place), timeout=30)
            finally:
                os.close(writer)
        self.assertEqual((done.returncode, done.stderr), (0, b""))

    def test_a_slow_agent_gets_every_reply_through_a_pipe_that_does_not_block(self):
        with tempfile.TemporaryDirectory() as place, tempfile.TemporaryFile() as asked:
            room = os.path.join(place, "room")
            os.mkdir(room)
            Path(place, "bwrap").write_text(NO_FENCE)
            Path(place, "bwrap").chmod(0o755)
            asked.write(b'{"id": 1, "method": "ping"}\n' * 10000)
            asked.seek(0)
            reader, writer = os.pipe()
            os.set_blocking(writer, False)
            with open(reader, "rb") as replies, subprocess.Popen(
                    [*FENCE, "--write", room, "--serve"], stdin=asked, stdout=writer,
                    stderr=subprocess.PIPE, env=dict(os.environ, PATH=place)) as server:
                os.close(writer)
                said = os.read(reader, 1)
                time.sleep(0.2)  # Meanwhile, the pipe is full.
                said += replies.read()
                errors = server.stderr.read()
        self.assertEqual((server.returncode, errors), (0, b""))
        self.assertEqual(said, b'{"jsonrpc": "2.0", "id": 1, "result": {}}\n' * 10000)

    def test_it_takes_a_program_or_serves_a_folder(self):
        for words in [], ["--write", "."], ["--serve"], ["--write", ".", "--serve", "--", "true"]:
            said = io.StringIO()
            with self.subTest(words), patch("sys.argv", ["fence.py", *words]), redirect_stderr(said), \
                    self.assertRaises(SystemExit) as end:
                fence.main()
            self.assertEqual(end.exception.code, 2)
            self.assertIn("Use -- PROGRAM to run a program, or --write FOLDER --serve to start a server.", said.getvalue())
            self.assertIn("Do not combine --serve with a program.", said.getvalue())

    def test_system_journal_sockets_do_not_enter_the_fence(self):
        held = os.open(os.path.dirname(__file__), os.O_RDONLY)
        self.addCleanup(os.close, held)
        with patch("shutil.which", return_value="/usr/bin/bwrap"), patch("os.path.exists", return_value=True), \
                patch("fence.aside") as aside:
            argv = fence.on_linux({"/tmp/a": held}, ["true"])
            _, status, ours = aside.call_args[0]
            os.close(status)
            os.close(ours)
        blocked = [argv[at + 2] for at, word in enumerate(argv) if word == "--ro-bind" and argv[at + 1] == "/dev/null"]
        self.assertEqual(blocked, [
            "/run/dbus/system_bus_socket", "/run/docker.sock", "/run/systemd/journal/dev-log",
            "/run/systemd/journal/socket", "/run/systemd/journal/stdout"])

    def test_a_folder_to_write_in_does_not_show_a_hidden_place_inside_it(self):
        room = "/run/user/1000/room"
        with patch.dict(os.environ, TMPDIR=""), patch("os.path.isdir", return_value=True), \
                patch("os.path.exists", return_value=False), patch("os.set_inheritable"), patch("fence.aside") as aside:
            argv = fence.on_linux({"/tmp/work": 6, "/run": 7, room: 8}, ["true"], bwrap="/usr/bin/bwrap")
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        covered = max(at for at, word in enumerate(argv) if word == "/run/user" and argv[at - 1] == "--tmpfs")
        self.assertGreater(covered, argv.index("--bind-fd"))
        self.assertLess(covered, argv.index(room))
        self.assertEqual(argv.count("/tmp"), 1)

    def test_a_folder_to_write_in_does_not_show_a_blocked_socket(self):
        with patch("os.path.exists", return_value=True), patch("os.set_inheritable"), patch("fence.aside") as aside:
            argv = fence.on_linux({"/run": 7}, ["true"], bwrap="/usr/bin/bwrap")
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        for path in fence.BLOCKED_SOCKETS:
            self.assertGreater(argv.index(path), argv.index("--bind-fd"))

    def test_a_folder_to_write_in_does_not_show_a_blocked_socket_without_a_network(self):
        with patch("os.path.exists", return_value=True), patch("os.set_inheritable"), patch("fence.aside") as aside:
            argv = fence.on_linux({"/run": 7}, ["true"], True, bwrap="/usr/bin/bwrap")
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        for path in fence.BLOCKED_SOCKETS:
            self.assertIn(path, argv)
            self.assertGreater(argv.index(path), argv.index("--bind-fd"))

    def test_blocked_sockets_do_not_compare_with_every_folder(self):
        comparisons = 0
        relative = Path.is_relative_to

        def is_relative_to(path, other):
            nonlocal comparisons
            comparisons += 1
            return relative(path, other)

        folders = {f"/writable/{number}": number for number in range(100)}
        with patch.dict(os.environ, TMPDIR=""), patch("os.path.isdir", return_value=True), \
                patch("os.path.exists", return_value=True), patch("os.set_inheritable"), \
                patch.object(Path, "is_relative_to", is_relative_to), patch("fence.aside") as aside:
            fence.on_linux(folders, ["true"], bwrap="/usr/bin/bwrap")
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertLess(comparisons, 50)

    def test_a_hidden_temporary_folder_is_made_again(self):
        with patch.dict(os.environ, TMPDIR="/tmp/user/1000"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                patch("os.path.isdir", return_value=True), patch("fence.aside") as aside:
            argv = fence.on_linux({}, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertIn("--dir", argv)
        at = argv.index("--dir")
        self.assertEqual(argv[at + 1], "/tmp/user/1000")
        self.assertGreater(at, argv.index("/tmp"))

    def test_a_temporary_folder_is_made_by_the_path_the_program_gets(self):
        with patch.dict(os.environ, TMPDIR="/tmp/a/../b"), patch("fence.aside") as aside:
            argv = fence.on_linux({}, ["true"], bwrap="/usr/bin/bwrap")
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertEqual(argv[argv.index("--dir") + 1], "/tmp/a/../b")

    def test_a_temporary_folder_makes_nothing_outside_on_the_way(self):
        for given, made in ("/tmp/../etc/spool-missing/../../tmp/b", False), ("/tmp/../etc/../tmp/b", True):
            with self.subTest(given), patch.dict(os.environ, TMPDIR=given), patch("fence.aside") as aside:
                argv = fence.on_linux({}, ["true"], bwrap="/usr/bin/bwrap")
                _, status, ours = aside.call_args[0]
                os.close(status)
                os.close(ours)
                self.assertEqual("--dir" in argv, made)

    def test_a_temporary_folder_that_leaves_tmp_is_not_made(self):
        with patch.dict(os.environ, TMPDIR="/tmp/../outside"), patch("fence.aside") as aside:
            argv = fence.on_linux({}, ["true"], bwrap="/usr/bin/bwrap")
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertNotIn("--dir", argv)

    def test_a_temporary_folder_in_shared_memory_is_made_again(self):
        with patch.dict(os.environ, TMPDIR="/dev/shm/user"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                patch("fence.aside") as aside:
            argv = fence.on_linux({}, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertIn("--dir", argv)
        at = argv.index("--dir")
        self.assertEqual(argv[at + 1], "/dev/shm/user")
        self.assertGreater(at, argv.index("--dev"))

    def test_bubblewrap_opens_the_folders_last(self):
        a, b = held = [os.open(os.path.dirname(__file__), os.O_RDONLY) for _ in "ab"]
        self.addCleanup(lambda: [os.close(one) for one in held])
        for local, hidden, binds in (
            (False, "/run/user --ro-bind /dev/null /run/dbus/system_bus_socket"
                    " --ro-bind /dev/null /run/docker.sock"
                    " --ro-bind /dev/null /run/systemd/journal/dev-log"
                    " --ro-bind /dev/null /run/systemd/journal/socket"
                    " --ro-bind /dev/null /run/systemd/journal/stdout", f"--bind-fd {a} /tmp/a --bind-fd {b} /b"),
            (True, "/run", f"--unshare-net --bind-fd {a} /tmp/a --bind-fd {b} /b"),
        ):
            with self.subTest(local=local), patch.dict(os.environ, TMPDIR=""), patch("shutil.which", return_value="/usr/bin/bwrap"), patch("os.path.exists", return_value=True), \
                    patch("os.path.isdir", return_value=True), patch("fence.aside") as aside:
                argv = fence.on_linux({"/tmp/a": a, "/b": b}, ["tool", "--flag"], local)
                _, status, ours = aside.call_args[0]
                os.close(status)
                os.close(ours)
                # A later place covers an earlier one.
                self.assertEqual(" ".join(argv), (
                    f"/usr/bin/bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs /tmp --tmpfs {hidden}"
                    f" {binds}"
                    f" --unshare-ipc --unshare-pid --die-with-parent --new-session --json-status-fd {ours} -- tool --flag"))
                self.assertEqual([os.get_inheritable(one) for one in held], [True, True])

    def test_a_failed_linux_watcher_closes_its_status_pipe(self):
        pipe = os.pipe()
        with patch.dict(os.environ, PATH="/tools"), patch("shutil.which", return_value="/tools/bwrap"), \
                patch("os.pipe", return_value=pipe), patch("fence.aside", side_effect=OSError("the watcher did not start")), \
                self.assertRaises(OSError):
            fence.on_linux({}, ["true"])
        for end in pipe:
            with self.assertRaises(OSError):
                os.fstat(end)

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

    def test_a_writable_link_cannot_redirect_checked_bubblewrap(self):
        with tempfile.TemporaryDirectory() as place:
            room, links, tools = (Path(os.path.realpath(place), name) for name in ("room", "links", "tools"))
            for folder in room, links, tools:
                folder.mkdir()
            target = tools / "bwrap"
            target.write_text(NO_FENCE)
            target.chmod(0o755)
            redirect = room / "redirect"
            redirect.symlink_to(target)
            (links / "bwrap").symlink_to(redirect)
            held = os.open(room, os.O_RDONLY)
            self.addCleanup(os.close, held)
            with patch.dict(os.environ, PATH=str(links)), patch("fence.aside") as aside:
                argv = fence.on_linux({str(room): held}, ["true"])
            _, status, ours = aside.call_args[0]
            os.close(status)
            os.close(ours)
            redirect.unlink()
            redirect.symlink_to(room / "replacement")
            self.assertEqual(os.path.realpath(argv[0]), str(target))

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

    def test_repeated_path_entries_are_resolved_once(self):
        realpath = os.path.realpath
        with patch.dict(os.environ, PATH=os.pathsep.join(["/tools"] * 100)), \
                patch("os.path.realpath", wraps=realpath) as resolve, \
                patch("shutil.which", return_value="/tools/bwrap") as which, patch("fence.aside") as aside:
            fence.on_linux({}, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertEqual(sum(call.args == ("/tools",) for call in resolve.call_args_list), 1)
        self.assertEqual(sum(call.args == ("/tools/bwrap",) for call in resolve.call_args_list), 1)
        which.assert_called_once_with("bwrap", path="/tools")

    def test_a_path_folder_with_two_names_is_checked_once(self):
        with tempfile.TemporaryDirectory() as place:
            tools, alias = (os.path.join(os.path.realpath(place), name) for name in ("tools", "alias"))
            os.mkdir(tools)
            os.symlink(tools, alias)
            with patch.dict(os.environ, PATH=tools + os.pathsep + alias), \
                    patch("os.path.realpath", wraps=os.path.realpath) as resolve, \
                    patch("shutil.which", return_value="/tools/bwrap") as which, patch("fence.aside") as aside:
                fence.on_linux({}, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertEqual(sum(call.args == (os.path.join(tools, "bwrap"),) for call in resolve.call_args_list), 1)
        which.assert_called_once_with("bwrap", path=tools)

    def test_bubblewrap_search_converts_writable_paths_once(self):
        constructions = 0
        relative = Path.is_relative_to

        def make_path(value):
            nonlocal constructions
            constructions += 1
            return Path(value)

        def is_relative_to(path, other):
            nonlocal constructions
            constructions += not isinstance(other, Path)
            return relative(path, other)

        folders = {f"/writable/{number}": number for number in range(100)}
        places = [f"/tools/{number}" for number in range(100)]
        with patch.dict(os.environ, PATH=os.pathsep.join(places)), \
                patch("os.path.realpath", side_effect=lambda value: value), \
                patch("fence.Path", side_effect=make_path), \
                patch.object(Path, "is_relative_to", is_relative_to), \
                patch("shutil.which", return_value=None) as which, self.assertRaises(OSError):
            fence.on_linux(folders, ["true"])
        self.assertEqual(which.call_count, 100)
        self.assertEqual(constructions, 200)

    def test_bubblewrap_search_does_not_compare_every_path_with_every_folder(self):
        comparisons = 0
        relative = Path.is_relative_to

        def is_relative_to(path, other):
            nonlocal comparisons
            comparisons += 1
            return relative(path, other)

        folders = {f"/writable/{number}": number for number in range(100)}
        places = [f"/tools/{number}" for number in range(100)]
        with patch.dict(os.environ, PATH=os.pathsep.join(places)), \
                patch("os.path.realpath", side_effect=lambda value: value), \
                patch.object(Path, "is_relative_to", is_relative_to), \
                patch("shutil.which", return_value=None), self.assertRaises(OSError):
            fence.on_linux(folders, ["true"])
        self.assertLess(comparisons, 1000)

    def test_bubblewrap_search_stops_after_finding_it(self):
        places = [f"/tools/{number}" for number in range(100)]
        realpath = os.path.realpath
        with patch.dict(os.environ, PATH=os.pathsep.join(places)), \
                patch("os.path.realpath", wraps=realpath) as resolve, \
                patch("shutil.which", return_value="/tools/0/bwrap") as which, patch("fence.aside") as aside:
            fence.on_linux({}, ["true"])
        _, status, ours = aside.call_args[0]
        os.close(status)
        os.close(ours)
        self.assertEqual(resolve.call_count, 2)
        which.assert_called_once_with("bwrap", path="/tools/0")

    def test_a_server_resolves_bubblewrap_once_before_serving(self):
        with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                patch("sys.argv", ["fence.py", "--write", "/room", "--serve"]), \
                patch("os.path.exists", return_value=True), patch("os.path.isdir", return_value=True), \
                patch("os.path.realpath", return_value="/room"), patch("os.open", return_value=7), \
                patch("fence.find_bubblewrap", return_value="/tools/bwrap") as find, patch("fence.serve") as serve:
            fence.main()
        find.assert_called_once_with({"/room": 7})
        serve.assert_called_once_with({"/room": 7}, 7, "/tools/bwrap")

    def test_every_command_uses_the_bubblewrap_found_before_serving(self):
        lines = b"".join(
            json.dumps(dict(id=number, method="tools/call", params=dict(name="run", arguments=dict(command="true")))).encode() + b"\n"
            for number in range(100)
        )
        running = [
            Mock(request=number, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
            for number in range(100)
        ]
        with patch("fence.Call", side_effect=running) as start, patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(io.StringIO()):
            fence.serve({}, 0, "/tools/bwrap")
        self.assertEqual(len(start.call_args_list), 100)
        self.assertEqual({call.args[6] for call in start.call_args_list}, {"/tools/bwrap"})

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

    def test_relative_path_entries_do_not_take_bubblewrap_from_cwd(self):
        with tempfile.TemporaryDirectory() as place:
            here, tools = (os.path.join(os.path.realpath(place), name) for name in ("here", "tools"))
            for folder in here, tools:
                os.mkdir(folder)
                Path(folder, "bwrap").write_text(NO_FENCE)
                Path(folder, "bwrap").chmod(0o755)
            self.addCleanup(os.chdir, os.getcwd())
            os.chdir(here)
            for given in ".", "../here":
                with self.subTest(given), patch.dict(os.environ, PATH=given + os.pathsep + tools):
                    self.assertEqual(fence.find_bubblewrap({}), os.path.join(tools, "bwrap"))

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

    def test_bubblewrap_only_in_a_writable_folder_says_what_to_do(self):
        with tempfile.TemporaryDirectory() as place:
            room = os.path.realpath(place)
            Path(room, "bwrap").write_text(NO_FENCE)
            Path(room, "bwrap").chmod(0o755)
            with patch.dict(os.environ, PATH=room), self.assertRaises(OSError) as error:
                fence.on_linux({room: 0}, ["true"])
        self.assertIn("install bubblewrap", str(error.exception))
        self.assertIn("outside those folders to PATH", str(error.exception))

    def test_a_call_whose_output_select_cannot_watch_does_not_start(self):
        with patch("os.pipe", return_value=(1024, 1025)), patch("os.close") as close, \
                patch("os.fork") as fork, self.assertRaises(OSError) as error:
            fence.Call(1, {}, ".", "true", 1)
        fork.assert_not_called()
        self.assertEqual({closed.args[0] for closed in close.call_args_list}, {1024, 1025})
        self.assertIn("select cannot watch", str(error.exception))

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
        self.assertEqual((pong["id"], pong["result"]), (2, {}))
        for end in pipe:
            with self.assertRaises(OSError):
                os.fstat(end)

    def test_a_command_that_cannot_start_says_how_to_retry(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        line = json.dumps(call).encode() + b"\n"
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), patch("os.read", side_effect=[line, b""]):
            with patch("os.fork", side_effect=BlockingIOError(11, "no process left")), redirect_stdout(said):
                fence.serve({}, 0)
        answer = json.loads(said.getvalue())
        text = answer["result"]["content"][0]["text"]
        self.assertIn("Wait for running commands to finish or cancel them, then retry.", text)

    def test_a_command_inherits_no_secret_environment(self):
        with patch.dict(os.environ, {"PATH": "/bin", "AWS_SECRET_ACCESS_KEY": "secret"}, clear=True), \
                patch("os.pipe", return_value=(10, 11)), patch("os.fork", return_value=0), \
                patch("os.open", return_value=12), patch("os.dup2"), patch("os.chdir"), patch("os.close"), \
                patch("fence.enter") as enter, patch("os._exit", side_effect=SystemExit(69)):
            with self.assertRaises(SystemExit):
                fence.Call(1, {}, ".", "true", 1)
        environment = enter.call_args[1]["environment"]
        self.assertEqual(environment["PATH"], "/bin")
        self.assertNotIn("AWS_SECRET_ACCESS_KEY", environment)

    def test_a_command_that_cannot_enter_the_fence_says_that_it_did_not_start(self):
        said = io.StringIO()
        with patch("os.pipe", return_value=(10, 11)), patch("os.fork", return_value=0), \
                patch("os.open", return_value=12), patch("os.dup2"), patch("os.chdir"), patch("os.close"), \
                patch("fence.enter", side_effect=OSError(errno.E2BIG, "Argument list too long")), \
                patch("os._exit", side_effect=SystemExit(69)) as exit_process, redirect_stderr(said):
            with self.assertRaises(SystemExit):
                fence.Call(1, {}, ".", "true", 1)
        exit_process.assert_called_once_with(69)
        self.assertIn("The command did not start, so it changed nothing: ", said.getvalue())
        self.assertIn("Argument list too long", said.getvalue())

    def test_a_command_that_is_too_long_says_how_to_shorten_it(self):
        advice = "Write long text to files in parts and use those in a shorter command."
        for number, told in (errno.E2BIG, True), (errno.ENOENT, False):
            said = io.StringIO()
            with self.subTest(number), patch("os.pipe", return_value=(10, 11)), patch("os.fork", return_value=0), \
                    patch("os.open", return_value=12), patch("os.dup2"), patch("os.chdir"), patch("os.close"), \
                    patch("fence.enter", side_effect=OSError(number, os.strerror(number))), \
                    patch("os._exit", side_effect=SystemExit(69)), redirect_stderr(said):
                with self.assertRaises(SystemExit):
                    fence.Call(1, {}, ".", "true", 1)
            with self.subTest(number):
                self.assertIn(os.strerror(number), said.getvalue())
                self.assertEqual(advice in said.getvalue(), told)

    def test_a_file_descriptor_from_the_launcher_does_not_enter_the_fence(self):
        held = os.open(os.devnull, os.O_RDONLY)
        self.addCleanup(os.close, held)
        os.set_inheritable(held, True)
        with patch("sys.platform", "linux"), patch("shutil.which", return_value="/usr/bin/bwrap"), \
                patch("sys.argv", ["fence.py", "--", "true"]), patch("fence.enter"):
            fence.main()
        self.assertFalse(os.get_inheritable(held))

    def test_a_command_preserves_streams_that_reuse_standard_descriptors(self):
        with patch("os.pipe", return_value=(0, 1)), patch("os.fork", return_value=0), \
                patch("os.open", return_value=0), patch("os.dup2"), patch("os.chdir"), patch("os.close"), \
                patch("os.set_inheritable") as inherit, patch("fence.enter"), \
                patch("os._exit", side_effect=SystemExit(69)):
            with self.assertRaises(SystemExit):
                fence.Call(1, {}, ".", "true", 1)
        self.assertEqual([call.args for call in inherit.call_args_list], [(0, True), (1, True), (2, True)])

    def test_a_command_started_without_stderr_keeps_its_error_pipe(self):
        with patch("os.pipe", return_value=(2, 3)), patch("os.fork", return_value=0), \
                patch("os.open", return_value=2), patch("os.dup2"), patch("os.chdir"), patch("os.close") as close, \
                patch("fence.enter"), patch("os._exit", side_effect=SystemExit(69)):
            with self.assertRaises(SystemExit):
                fence.Call(1, {}, ".", "echo x", 1)
        self.assertEqual([closed.args[0] for closed in close.call_args_list], [2])

    def test_the_command_runs_in_a_shell_inside_one_that_holds_the_output_open(self):
        other = Mock(output=30)
        with patch("os.pipe", return_value=(10, 11)), patch("os.fork", return_value=0), \
                patch("os.open", return_value=12), patch("os.dup2"), patch("os.chdir"), patch("os.close") as close, \
                patch("fence.enter") as enter, patch("os._exit", side_effect=SystemExit(69)):
            with self.assertRaises(SystemExit):
                fence.Call(1, {}, ".", "echo x", 1, [other])
        self.assertEqual(enter.call_args[0], (
            {}, ["/bin/sh", "-c", '/bin/sh -c "$1"; exit $?', "sh", "echo x"], True))
        self.assertEqual({closed.args[0] for closed in close.call_args_list}, {30, 10, 12})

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

    def test_a_call_with_zero_seconds_is_told_the_valid_range(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true", seconds=0)))
        line = json.dumps(call).encode() + b"\n"
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])):
            with patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
                fence.serve({}, 0)
        result = json.loads(said.getvalue())["result"]
        self.assertEqual((result["content"][0]["text"], result["isError"]), (
            f"Seconds must be at least 1. Retry with a value from 1 to {fence.LONGEST}.", True))

    def test_a_call_above_the_seconds_limit_is_told_to_split(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true", seconds=fence.LONGEST + 1)))
        line = json.dumps(call).encode() + b"\n"
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])):
            with patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
                fence.serve({}, 0)
        result = json.loads(said.getvalue())["result"]
        self.assertEqual((result["content"][0]["text"], result["isError"]), (
            f"Seconds must be at most {fence.LONGEST}. Split commands that need longer.", True))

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

    def test_a_command_with_nul_starts_no_process(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="echo\0x")))
        line = json.dumps(call).encode() + b"\n"
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), patch("os.read", side_effect=[line, b""]), \
                patch("os.fork", side_effect=BlockingIOError(11, "no process left")) as fork, redirect_stdout(said):
            fence.serve({}, 0)
        fork.assert_not_called()
        self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": 1, "result": {
            "content": [{"type": "text", "text": "The command contains a NUL character. Remove it and retry."}], "isError": True}})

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

    def test_a_long_unknown_name_is_not_repeated_in_full(self):
        long = "x" * 100000
        frames = (dict(id=1, method="tools/call", params=dict(name=long, arguments=dict(command="true"))),
                  dict(id=2, method=long), dict(id=3, method=[long]))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in frames)
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), patch("os.read", side_effect=[lines, b""]), \
                redirect_stdout(said):
            fence.serve({}, 0)
        answers = said.getvalue().splitlines()
        self.assertEqual([json.loads(answer)["id"] for answer in answers], [1, 2, 3])
        for answer in answers:
            self.assertLess(len(answer), 400)
        tool, *methods = map(json.loads, answers)
        self.assertTrue(tool["result"]["isError"])
        self.assertIn("Unknown tool 'xxx", tool["result"]["content"][0]["text"])
        self.assertIn('Call "run" instead.', tool["result"]["content"][0]["text"])
        for method in methods:
            self.assertEqual(method["error"]["code"], -32601)
            self.assertIn("Use initialize, ping, tools/list, or tools/call.", method["error"]["message"])

    def test_only_the_shown_start_of_a_long_name_is_quoted(self):
        quoted = 0

        class Counted(str):
            def __getitem__(self, part):
                return Counted(super().__getitem__(part))

            def __repr__(self):
                nonlocal quoted
                quoted += len(self)
                return super().__repr__()

        long = Counted("x" * 100000)
        frames = dict(id=1, method="tools/call", params=dict(name=long)), dict(id=2, method=long)
        said = io.StringIO()
        with patch("json.loads", side_effect=frames), patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[b"tool\nmethod\n", b""]), redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(quoted, 200)
        answers = said.getvalue().splitlines()
        self.assertEqual(len(answers), 2)
        for answer in answers:
            self.assertIn("'" + "x" * 100 + "'...", answer)

    def test_a_name_of_100_characters_is_answered_in_full(self):
        name = "x" * 100
        frames = (dict(id=1, method="tools/call", params=dict(name=name, arguments=dict(command="true"))),
                  dict(id=2, method=name))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in frames)
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])):
            with patch("os.read", side_effect=[lines, b""]), redirect_stdout(said):
                fence.serve({}, 0)
        tool, method = map(json.loads, said.getvalue().splitlines())
        self.assertEqual(tool["result"]["content"][0]["text"],
                         f'Unknown tool {name!r}. Call "run" instead.')
        self.assertEqual(method["error"]["message"],
                         f"Method not found: {name!r}. Use initialize, ping, tools/list, or tools/call.")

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

    def test_a_chunk_with_newlines_is_scanned_once_for_line_ends(self):
        scans = 0

        class Counted(bytes):
            def __contains__(self, item):
                nonlocal scans
                scans += 1
                return super().__contains__(item)

            def split(self, sep):
                nonlocal scans
                scans += 1
                return super().split(sep)

        line = Counted(json.dumps(dict(id=1, method="ping")).encode() + b"\n")
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[line, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(scans, 1)
        self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": 1, "result": {}})

    def test_lines_in_a_chunk_are_not_copied_again(self):
        scans = [0]

        class Lines(list):
            def __iter__(self):
                for line in super().__iter__():
                    scans[0] += 1
                    yield line

        class Counted(bytes):
            def split(self, sep):
                return Lines(super().split(sep))

        lines = Counted(b"".join(
            json.dumps(dict(id=number, method="ping")).encode() + b"\n"
            for number in range(100)
        ))
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(scans[0], 0)
        self.assertEqual(len(said.getvalue().splitlines()), 100)

    def test_empty_lines_do_not_call_the_json_decoder(self):
        ping = json.dumps(dict(id=1, method="ping")).encode()
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[b"\n" * 100 + ping + b"\n", b""]), \
                patch("json.loads", wraps=json.loads) as decode, redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(decode.call_count, 1)
        answers = [json.loads(line) for line in said.getvalue().splitlines()]
        self.assertEqual(len(answers), 101)
        self.assertTrue(all(answer == {"jsonrpc": "2.0", "id": None, "error": {
            "code": -32700, "message": "Parse error"}} for answer in answers[:-1]))
        self.assertEqual(answers[-1], {"jsonrpc": "2.0", "id": 1, "result": {}})

    def test_empty_lines_encode_their_parse_error_once(self):
        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[b"\n" * 100, b""]), \
                patch("json.dumps", wraps=json.dumps) as encode, redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(len(said.getvalue().splitlines()), 100)
        encode.assert_not_called()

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

    def test_an_input_line_sent_a_byte_at_a_time_is_kept_in_few_pieces(self):
        held, most = 0, 0

        class Piece(bytes):
            def __del__(self):
                nonlocal held
                held -= 1

        request = "x" * 10000
        line = json.dumps(dict(id=request, method="ping")).encode() + b"\n"
        places = iter(range(len(line)))

        def read_stdin(fd, size):
            nonlocal held, most
            at = next(places, None)
            if at is None:
                return b""
            piece = Piece(line[at:at + 1])
            held += 1
            most = max(most, held)
            return piece

        said = io.StringIO()
        with patch("select.select", return_value=([0], [], [])), patch("os.read", read_stdin), redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": request, "result": {}})
        self.assertLess(most, 80)

    def test_a_repeated_running_request_starts_only_one_command(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        lines = (json.dumps(call).encode() + b"\n") * 2
        running = Mock(request=1, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        said = io.StringIO()
        with patch("fence.Call", return_value=running) as start, \
                patch("select.select", side_effect=[([0], [], []), ([running], [], []), ([0], [], [])]), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        start.assert_called_once()
        refused, finished = map(json.loads, said.getvalue().splitlines())
        self.assertTrue(refused["result"]["isError"])
        self.assertIn("this request ID is still running", refused["result"]["content"][0]["text"])
        self.assertEqual(finished, {"jsonrpc": "2.0", "id": 1, "result": {"ok": True}})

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
        refused, finished = map(json.loads, said.getvalue().splitlines())
        self.assertEqual((refused["id"], refused["error"]["code"]), (2, -32601))
        self.assertEqual(finished, {"jsonrpc": "2.0", "id": 1, "result": {"ok": True}})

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

    def test_an_id_that_cannot_be_frozen_starts_no_command(self):
        class Nested(dict):
            def items(self):
                raise RecursionError("request ID is too deep")

        frame = dict(id=Nested(), method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        running = Mock(request=frame["id"], ends=float("inf"), read=Mock(return_value=b""))
        said = io.StringIO()
        with patch("json.loads", side_effect=[frame, dict(id=2, method="ping")]), \
                patch("fence.Call", return_value=running) as start, \
                patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[b"call\nping\n", b""]), redirect_stdout(said):
            fence.serve({}, 0)
        start.assert_not_called()
        failed, pong = map(json.loads, said.getvalue().splitlines())
        self.assertEqual((failed["id"], failed["error"]["code"]), (None, -32700))
        self.assertEqual(pong, {"jsonrpc": "2.0", "id": 2, "result": {}})

    def test_invalid_calls_do_not_scan_their_request_ids(self):
        scans = 0

        class Counted(dict):
            def items(self):
                nonlocal scans
                scans += 1
                return super().items()

        frame = dict(id=Counted(id=1), method="tools/call", params=dict(name="run", arguments=dict(command=7)))
        said = io.StringIO()
        with patch("json.loads", return_value=frame), patch("json.dumps", return_value="{}"), \
                patch("fence.Call") as start, patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[b"request\n" * 100, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(scans, 0)
        start.assert_not_called()
        self.assertEqual(len(said.getvalue().splitlines()), 100)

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
        self.assertEqual(sum(len(part) for part, _ in call.kept), fence.KEPT)

        copied[0] = 0
        chunks = [Counted(1000) for _ in range(10)]
        call = make_call()
        with patch("os.read", side_effect=chunks):
            for chunk in chunks:
                self.assertIs(call.read(), chunk)
        self.assertEqual(copied[0], 0)

    def test_output_written_a_byte_at_a_time_is_kept_in_few_pieces(self):
        output, theirs = os.pipe()
        with patch("os.pipe", return_value=(output, theirs)), patch("os.fork", return_value=7):
            call = fence.Call(1, {}, ".", "true", 1)
        written = [b"%d" % (number % 10) for number in range(20000)]
        with patch("os.read", side_effect=written):
            for _ in written:
                call.read()
        self.assertLess(len(call.kept), 80)
        with patch("os.waitpid", return_value=(7, 0)):
            text = call.result()["content"][0]["text"]
        self.assertTrue(text.endswith("\n" + b"".join(written[-fence.KEPT:]).decode()))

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

    def test_a_timeout_says_how_to_allow_more_time(self):
        call = Mock(output=10, pid=20, size=0, seconds=120, ends=float("inf"), kept=[])
        with patch("os.close"), patch("os.waitpid", return_value=(20, 9)):
            result = fence.Call.result(call)
        self.assertTrue(result["isError"])
        self.assertEqual(result["content"][0]["text"], (
            "Stopped after 120 seconds, with all that it started."
            " Changes already made are kept. Check them before retrying."
            f" For longer commands, set seconds up to {fence.LONGEST}. Split commands that need longer.\n"))

    def test_a_timeout_at_the_limit_says_to_split_the_command(self):
        call = Mock(output=10, pid=20, size=0, seconds=fence.LONGEST, ends=float("inf"), kept=[])
        with patch("os.close"), patch("os.waitpid", return_value=(20, 9)):
            result = fence.Call.result(call)
        self.assertTrue(result["isError"])
        self.assertIn("It already had the most time allowed.", result["content"][0]["text"])
        self.assertNotIn("set seconds up to", result["content"][0]["text"])
        self.assertIn("Split commands that need longer.", result["content"][0]["text"])

    def test_a_command_that_ended_before_it_was_stopped_keeps_its_exit_code(self):
        call = Mock(output=10, pid=20, size=0, seconds=120, ends=float("inf"), kept=[])
        with patch("os.close"), patch("os.waitpid", return_value=(20, 0)):
            result = fence.Call.result(call)
        self.assertEqual((result["content"][0]["text"], result["isError"]), ("Exit code 0.\n", False))

    def test_output_left_out_names_the_end_and_how_to_keep_long_output(self):
        call = Mock(output=10, pid=20, size=fence.KEPT + 1, ends=time.monotonic(), kept=[(b"end\n", 0)])
        with patch("os.close"), patch("os.waitpid", return_value=(20, 0)):
            text = fence.Call.result(call)["content"][0]["text"]
        self.assertIn("what follows is the end", text)
        self.assertIn("write long output to a file and read that file in parts", text.lower())

    def test_output_left_out_does_not_split_a_character(self):
        said = ("\u00e9" * (fence.KEPT // 2) + "x").encode()
        call = Mock(output=10, pid=20, size=len(said), ends=time.monotonic(), kept=[(said[-fence.KEPT:], 0)])
        with patch("os.close"), patch("os.waitpid", return_value=(20, 0)):
            text = fence.Call.result(call)["content"][0]["text"]
        self.assertIn("The first 2 bytes of its output are left out", text)
        self.assertEqual(text.partition("\n")[2], "\u00e9" * (fence.KEPT // 2 - 1) + "x")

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

    def test_replies_to_calls_finished_together_flush_once(self):
        lines = b"".join(
            json.dumps(dict(id=number, method="tools/call", params=dict(name="run", arguments=dict(command="true")))).encode() + b"\n"
            for number in range(100)
        )
        running = [
            Mock(request=number, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
            for number in range(100)
        ]
        flushes = 0

        class Counted(io.StringIO):
            def flush(self):
                nonlocal flushes
                flushes += 1
                super().flush()

        said = Counted()
        ready = [([0], [], []), (running, [], []), ([0], [], [])]
        with patch("fence.Call", side_effect=running), patch("select.select", side_effect=ready), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        self.assertEqual(len(said.getvalue().splitlines()), 100)
        self.assertEqual(flushes, 1)

    def test_waiting_with_the_same_calls_does_not_rebuild_the_watch_list(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        chunks = [json.dumps(call).encode() + b"\n", *[b'{"id": 2, "method": "ping"}\n'] * 99, b""]
        running = Mock(request=1, ends=float("inf"), read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        watched = []

        def choose(read, *_):
            watched.append(read)
            return [0], [], []

        with patch("fence.Call", return_value=running), patch("select.select", side_effect=choose), \
                patch("os.read", side_effect=chunks), redirect_stdout(io.StringIO()):
            fence.serve({}, 0)
        self.assertEqual(watched[-1], [0, running])
        self.assertEqual(len({id(one) for one in watched}), 2)

    def test_a_deadline_passed_while_flushing_is_checked_before_waiting(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, dict(id=2, method="ping")))
        running = Mock(request=1, ends=2, read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        said = io.StringIO()

        def choose(*_):
            if said.getvalue():
                running.stop.assert_called_once_with()
                return [running, 0], [], []
            return [0], [], []

        with patch("fence.Call", return_value=running), patch("select.select", side_effect=choose), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(said), \
                patch("time.monotonic", side_effect=lambda: 3 if said.getvalue() else 1):
            fence.serve({}, 0)

    def test_an_overdue_call_is_stopped_before_replies_are_flushed(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="true")))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, dict(id=2, method="ping")))
        running = Mock(request=1, ends=2, read=Mock(return_value=b""), result=Mock(return_value={"ok": True}))
        stopped = []

        class Slow(io.StringIO):
            def flush(self):
                stopped.append(running.stop.called)
                super().flush()

        said = Slow()
        with patch("fence.Call", return_value=running), patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(said), \
                patch("time.monotonic", return_value=3):
            fence.serve({}, 0)
        self.assertEqual(stopped, [True])
        self.assertEqual(json.loads(said.getvalue()), {"jsonrpc": "2.0", "id": 2, "result": {}})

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

    def test_the_last_process_is_held_before_its_number_can_be_reused(self):
        status = io.StringIO('{"child-pid": 7}\n{"exit-code": 0}\n')
        ended = []

        def pidfd_open(pid):
            ended.append(status.closed or not status.read())
            return 17

        with patch("builtins.open", return_value=status), patch("os.close"), \
                patch.object(os, "pidfd_open", side_effect=pidfd_open, create=True), \
                patch("select.select", return_value=([17], [], [])) as waiting:
            fence.wait_for_the_rest(10, 11)
        self.assertEqual(ended, [False])
        waiting.assert_called_once_with([17], [], [])

    def test_an_invalid_child_pid_opens_no_process_handle(self):
        for pid in True, False, 0, -1, "7", 7.5:
            status = io.StringIO(json.dumps({"child-pid": pid}) + "\n{}\n")
            with self.subTest(pid=pid), patch("builtins.open", return_value=status), patch("os.close"), \
                    patch.object(os, "pidfd_open", return_value=17, create=True) as opened, \
                    patch("select.select") as waiting, patch.object(Path, "read_text") as read, \
                    patch.object(status, "read", wraps=status.read) as drain:
                fence.wait_for_the_rest(10, 11)
            opened.assert_not_called()
            waiting.assert_not_called()
            read.assert_not_called()
            self.assertEqual(drain.call_count, 2)

    def test_a_last_process_that_is_already_gone_is_not_looked_up_in_proc(self):
        status = io.StringIO('{"child-pid": 7}\n{"exit-code": 0}\n')
        gone = ProcessLookupError(errno.ESRCH, "No such process")
        with patch("builtins.open", return_value=status), patch("os.close"), \
                patch.object(os, "pidfd_open", side_effect=gone, create=True) as opened, \
                patch.object(Path, "read_text", return_value="7 (stranger) Z 0") as read, \
                patch.object(status, "read", wraps=status.read) as drain:
            fence.wait_for_the_rest(10, 11)
        opened.assert_called_once_with(7)
        read.assert_not_called()
        self.assertEqual(drain.call_count, 2)

    def test_a_child_pid_too_large_for_pidfd_falls_back_to_proc(self):
        status = io.StringIO('{"child-pid": 999999999999999999999}\n')
        with patch("builtins.open", return_value=status), patch("os.close"), \
                patch.object(os, "pidfd_open", side_effect=OverflowError, create=True), \
                patch.object(Path, "read_text", return_value="7 (sh) Z 0") as read:
            fence.wait_for_the_rest(10, 11)
        read.assert_called_once_with()

    def test_a_pidfd_too_high_for_select_falls_back_to_proc(self):
        status = io.StringIO('{"child-pid": 7}\n')
        with patch("builtins.open", return_value=status), patch("os.close") as close, \
                patch.object(os, "pidfd_open", return_value=1024, create=True), \
                patch("select.select", side_effect=ValueError("filedescriptor out of range in select()")), \
                patch.object(Path, "read_text", side_effect=["7 (sh) R 0", "7 (sh) Z 0"]) as read, \
                patch("time.sleep") as sleep:
            fence.wait_for_the_rest(10, 11)
        self.assertEqual(read.call_count, 2)
        sleep.assert_called_once_with(0.001)
        self.assertEqual([call.args for call in close.call_args_list], [(11,), (1024,)])

    def test_a_slow_last_process_is_not_read_every_millisecond(self):
        slept = [0]

        def sleep(seconds):
            slept[0] += seconds

        status = io.StringIO('{"child-pid": 7}\n')
        with patch("builtins.open", return_value=status), patch("os.close"), \
                patch.object(os, "pidfd_open", side_effect=OSError(errno.ENOSYS, "no pidfd"), create=True), \
                patch.object(Path, "read_text", side_effect=lambda: "7 (sh) R 0" if slept[0] < 1 else "7 (sh) Z 0") as read, \
                patch("time.sleep", side_effect=sleep):
            fence.wait_for_the_rest(10, 11)
        self.assertLess(read.call_count, 100)

    def test_a_failed_pidfd_select_falls_back_to_proc(self):
        status = io.StringIO('{"child-pid": 7}\n')
        with patch("builtins.open", return_value=status), patch("os.close") as close, \
                patch.object(os, "pidfd_open", return_value=17, create=True), \
                patch("select.select", side_effect=OSError(errno.EINTR, "Interrupted system call")), \
                patch.object(Path, "read_text", side_effect=["7 (sh) R 0", "7 (sh) Z 0"]) as read, \
                patch("time.sleep") as sleep:
            fence.wait_for_the_rest(10, 11)
        self.assertEqual(read.call_count, 2)
        sleep.assert_called_once_with(0.001)
        self.assertEqual([call.args for call in close.call_args_list], [(11,), (17,)])

    def test_waiting_for_the_last_process_drains_status_in_bounded_reads(self):
        status = io.StringIO("{}\n" + "x" * (100 << 16))
        with patch("builtins.open", return_value=status), patch("os.close"), \
                patch.object(status, "read", wraps=status.read) as read:
            fence.wait_for_the_rest(10, 11)
        self.assertEqual(read.call_count, 101)
        self.assertTrue(all(call.args == (1 << 16,) for call in read.call_args_list))

    def test_waiting_for_the_last_process_ignores_broken_status_json(self):
        for broken in b"{\n", b"[]\n":
            status, ours = os.pipe()
            os.write(ours, broken)
            with self.subTest(broken), patch.object(Path, "read_text") as read_text:
                fence.wait_for_the_rest(status, ours)
            read_text.assert_not_called()

    def test_waiting_for_the_last_process_ignores_status_bytes_that_are_not_text(self):
        with tempfile.TemporaryFile() as source:
            source.write(b"{}\n" + b" " * 10000 + b"\xff")
            source.seek(0)
            status = os.dup(source.fileno())
            ours = os.open(os.devnull, os.O_WRONLY)
            with patch("builtins.open", wraps=open) as opened:
                fence.wait_for_the_rest(status, ours)
            opened.assert_called_once_with(status, "rb")

    def test_waiting_for_the_last_process_ignores_a_child_pid_that_is_not_an_integer(self):
        for broken in b'{"child-pid": "7"}\n', b'{"child-pid": 7.5}\n':
            status, ours = os.pipe()
            os.write(ours, broken)
            with self.subTest(broken), patch.object(Path, "read_text", return_value="7 (sh) Z 0") as read_text:
                fence.wait_for_the_rest(status, ours)
            read_text.assert_not_called()

    def test_mach_registration_is_closed_before_its_exception(self):
        with patch("os.open", side_effect=OSError(errno.ENXIO, "no terminal")), patch("fence.aside"):
            argv = fence.on_mac({}, ["true"])
        rules = argv[argv.index("-p") + 1]
        exception = '(allow mach-lookup mach-register (global-name-regex #"^org[.]chromium[.]Chromium[.]MachPortRendezvousServer[.][0-9]+$"))'
        self.assertLess(rules.index("(deny mach-register)"), rules.index(exception))

    def test_mach_services_are_closed_even_when_the_network_is_allowed(self):
        with patch("os.open", side_effect=OSError(errno.ENXIO, "no terminal")), patch("fence.aside"):
            argv = fence.on_mac({}, ["true"])
        rules = argv[argv.index("-p") + 1]
        self.assertIn("(deny mach-lookup)", rules)
        self.assertIn('(global-name (string-append (param "NAME") "-"))', rules)
        self.assertLess(
            rules.index("(deny mach-lookup)"),
            rules.index('(allow mach-lookup (global-name "com.apple.FSEvents")'),
        )

    def test_macos_checks_certificates_only_when_the_network_is_allowed(self):
        only_ours = subprocess.CompletedProcess([], 0, b"tcp4 127.0.0.1:5000<->*:*,Listen,\n")
        trust = '(allow mach-lookup (global-name "com.apple.trustd.agent"))'
        for local in False, True:
            with self.subTest(local=local), patch("socket.create_server") as server, \
                    patch("subprocess.run", return_value=only_ours), \
                    patch("os.open", side_effect=OSError(errno.ENXIO, "no terminal")), patch("fence.aside"):
                server.return_value.__enter__.return_value.getsockname.return_value = ("127.0.0.1", 5000)
                argv = fence.on_mac({}, ["true"], local)
                rules = argv[argv.index("-p") + 1]
                if local:
                    self.assertNotIn("com.apple.trustd", rules)
                else:
                    self.assertIn(trust, rules)
                    self.assertLess(rules.index("(deny mach-lookup)"), rules.index(trust))

    def test_macos_rules_are_not_copied_again_for_every_folder(self):
        copied = [0]

        class Counted(str):
            def __add__(self, other):
                copied[0] += len(self) + len(other)
                return Counted(super().__add__(other))

        folders = {f"/writable/{number}": number for number in range(100)}
        no_terminal = OSError(errno.ENXIO, "no terminal")
        with patch("fence.RULES", Counted(fence.RULES)):
            with patch("os.open", side_effect=no_terminal), patch("fence.aside"):
                fence.on_mac(folders, ["true"])
        self.assertLess(copied[0], 50 * len(fence.RULES))

    def test_macos_has_to_list_the_servers_that_are_there(self):
        nothing = subprocess.CompletedProcess([], 0, b",state,\nlaunchd.1,,\nudp4 *:5353<->*:*,,\n")
        with patch("subprocess.run", return_value=nothing), patch("fence.aside"), self.assertRaises(OSError) as error:
            fence.on_mac({}, ["true"], True)
        self.assertIn("nettop did not list", str(error.exception))
        self.assertIn("Check /usr/bin/nettop -L 1 -n -J state for errors, then retry", str(error.exception))

    def test_macos_reports_a_nettop_that_cannot_start(self):
        missing = FileNotFoundError(2, "No such file or directory", "/usr/bin/nettop")
        with patch("socket.create_server") as server, patch("subprocess.run", side_effect=missing), \
                patch("fence.aside") as aside, self.assertRaises(OSError) as error:
            server.return_value.__enter__.return_value.getsockname.return_value = ("127.0.0.1", 5000)
            fence.on_mac({}, ["true"], True)
        aside.assert_not_called()
        self.assertIn("nettop did not start", str(error.exception))
        self.assertIn("Check /usr/bin/nettop -L 1 -n -J state for errors, then retry", str(error.exception))

    def test_macos_reports_a_nettop_that_does_not_finish(self):
        with patch("socket.create_server") as server, \
                patch("subprocess.run", side_effect=subprocess.TimeoutExpired(["/usr/bin/nettop"], 10)) as run, \
                patch("fence.aside") as aside, self.assertRaises(OSError) as error:
            server.return_value.__enter__.return_value.getsockname.return_value = ("127.0.0.1", 5000)
            fence.on_mac({}, ["true"], True)
        self.assertEqual(run.call_args.kwargs["timeout"], 10)
        aside.assert_not_called()
        self.assertIn("nettop did not finish within 10 seconds", str(error.exception))
        self.assertIn("Check /usr/bin/nettop -L 1 -n -J state for errors, then retry", str(error.exception))

    def test_macos_reports_a_failed_nettop_as_a_fence_error(self):
        failed = subprocess.CalledProcessError(1, ["/usr/bin/nettop"])
        with patch("subprocess.run", side_effect=failed), patch("fence.aside"), self.assertRaises(OSError) as error:
            fence.on_mac({}, ["true"], True)
        self.assertIn("nettop exited with status 1", str(error.exception))
        self.assertIn("Check /usr/bin/nettop -L 1 -n -J state for errors, then retry", str(error.exception))

    def test_macos_closes_no_port_when_no_other_server_runs(self):
        only_ours = subprocess.CompletedProcess([], 0, b"tcp4 127.0.0.1:5000<->*:*,Listen,\n")
        with patch("socket.create_server") as server, patch("subprocess.run", return_value=only_ours), \
                patch("os.open", side_effect=OSError(errno.ENXIO, "no terminal")), patch("fence.aside"):
            server.return_value.__enter__.return_value.getsockname.return_value = ("127.0.0.1", 5000)
            argv = fence.on_mac({}, ["true"], True)
        rules = argv[argv.index("-p") + 1]
        self.assertIn('(allow network-outbound (remote tcp4 "localhost:*")', rules)
        self.assertIn('(deny network-outbound (remote tcp4 "localhost:5000")', rules)
        self.assertNotIn("(deny network-outbound )", rules)

    def test_macos_closes_the_terminal_even_when_detaching_fails(self):
        for error in None, OSError("cannot detach"):
            with self.subTest(error=error), patch("os.open", return_value=17), \
                    patch("fcntl.ioctl", side_effect=error), patch("os.close") as close, patch("fence.aside"):
                if error:
                    with self.assertRaises(OSError):
                        fence.on_mac({}, ["true"])
                else:
                    fence.on_mac({}, ["true"])
            close.assert_called_once_with(17)

    def test_macos_refuses_to_start_when_opening_the_terminal_fails(self):
        for error in PermissionError(errno.EACCES, "denied"), OSError(errno.EMFILE, "too many open files"):
            with self.subTest(error=error), patch("os.open", side_effect=error), patch("fence.aside") as aside, \
                    self.assertRaises(OSError):
                fence.on_mac({}, ["true"])
            aside.assert_not_called()

    def test_macos_ends_options_before_the_program(self):
        with patch("os.open", side_effect=OSError(errno.ENXIO, "no terminal")), patch("fence.aside"):
            argv = fence.on_mac({}, ["-p", "(version 1)(allow default)", "true"])
        self.assertEqual(argv[-4:], ["--", "-p", "(version 1)(allow default)", "true"])

    def test_aside_waits_only_for_its_own_child(self):
        with patch("os.fork", return_value=42), patch("os.waitpid", return_value=(42, 0)) as waitpid:
            fence.aside(lambda: None)
        waitpid.assert_called_once_with(42, 0)

    def test_aside_refuses_to_start_without_a_watcher(self):
        with patch("os.fork", return_value=42), patch("os.waitpid", return_value=(42, 1 << 8)), \
                self.assertRaises(OSError) as error:
            fence.aside(lambda: None)
        self.assertIn("watcher did not start", str(error.exception))
        self.assertIn("wait for other programs to finish or end some to free a process, then retry", str(error.exception))

    def test_aside_exits_the_watcher_even_when_watch_fails(self):
        with patch("os.fork", side_effect=[0, 0]), patch("os.setsid"), \
                patch("os._exit", side_effect=SystemExit(0)) as exit_process, \
                self.assertRaises(SystemExit):
            fence.aside(Mock(side_effect=OSError("boom")))
        exit_process.assert_called_once_with(0)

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

    def test_a_reset_reply_connection_stops_a_running_call(self):
        call = dict(id=1, method="tools/call", params=dict(name="run", arguments=dict(command="sleep 60")))
        lines = b"".join(json.dumps(frame).encode() + b"\n" for frame in (call, dict(id=2, method="ping")))
        running = Mock(request=1, ends=float("inf"), read=Mock(return_value=b""))
        said = Mock()
        said.write.side_effect = ConnectionResetError(104, "Connection reset by peer")
        with patch("fence.Call", return_value=running), patch("select.select", return_value=([0], [], [])), \
                patch("os.read", side_effect=[lines, b""]), redirect_stdout(said):
            fence.serve({}, 0)
        running.stop.assert_called_once_with()
        running.read.assert_called_once_with()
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

    @unittest.skipUnless(MAC, "these are ways of macOS")
    def test_no_app_disk_or_setting_changes_for_it(self):
        ways = [(way, 0) for way in "lsopen appleevent-send job-creation user-preference-write file-mount mach-priv-task-port".split()]
        ways.append(("mach-lookup", 2, "com.apple.pasteboard.1"))
        ways.append(("mach-lookup", 12, "com.example.helper"))  # An XPC service. It would run outside.
        ways.append(("mach-register", 2, "com.example.own"))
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
            "com.apple.SecurityServer", "com.apple.trustd.agent", "com.apple.pasteboard.1", "com.example.other")]
        others.append(("mach-register", 2, "com.example.own"))
        others.append(("mach-lookup", 2, "com.example.MachPortRendezvousServer.1"))
        others.append(("mach-register", 2, "com.example.MachPortRendezvousServer.1"))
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

    def test_what_it_does_not_understand_is_an_error_and_not_its_end(self):
        for line in b"{", b"7", b"[]", b"\xff", b"[" * 100000:
            self.tell(line)
            said = self.hear()
            self.assertEqual((said["id"], said["error"]["code"]), (None, -32700))
        self.tell(id=1, method="server/discover")
        self.assertEqual(self.hear()["error"]["code"], -32601)
        for given in {}, dict(command=1), dict(command="true", seconds="1"):
            self.call(**given)
            self.assertEqual(self.answer(), ("Follow the schema of the tool.", True))
        self.call(command="true", seconds=0)
        self.assertEqual(self.answer(), (
            f"Seconds must be at least 1. Retry with a value from 1 to {fence.LONGEST}.", True))
        self.call(command="true", seconds=fence.LONGEST + 1)
        self.assertEqual(self.answer(), (f"Seconds must be at most {fence.LONGEST}. Split commands that need longer.", True))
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
        ends = {"by itself": ("Exit code 0.\n", False), "time": (f"Stopped after 1 seconds, with all that it started. Changes already made are kept. Check them before retrying. For longer commands, set seconds up to {fence.LONGEST}. Split commands that need longer.\n", True)}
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
