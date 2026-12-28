"""Exercise the embedded installer using only disposable home directories."""

from contextlib import redirect_stderr, redirect_stdout
import hashlib
import io
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

import peer_setup as peer
import together

OLD = b"raise RuntimeError('never execute the prior worker')\n"
NEW = b"raise RuntimeError('never execute the new worker')\n"
BEFORE = hashlib.sha256(OLD).hexdigest()
AFTER = hashlib.sha256(NEW).hexdigest()
PAYLOAD = NEW.hex()


@unittest.skipUnless(sys.platform in ("linux", "darwin"), "POSIX SSH peers")
class PeerSetupTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name).resolve()
        self.folder = self.home / "spool-home"
        self.worker = self.folder / "worker.py"
        self.backup = self.folder / f".worker-{BEFORE}.bak"
        env = patch.dict(os.environ, {"HOME": str(self.home)}, clear=True)
        env.start()
        self.addCleanup(env.stop)
        # The computer that runs the tests can have agents of its own at work.
        self.works, working = peer.works, patch.object(peer, "works", return_value=False)
        self.at_work = working.start()
        self.addCleanup(working.stop)

    def call(self, status, expected=None, payload=None, *, current=None, backup=None, sha=AFTER):
        stream = io.StringIO()
        with redirect_stdout(stream):
            peer.main(sha, expected, payload)
        self.assertEqual(json.loads(stream.getvalue()), dict(
            version=1, status=status, installed_sha256=current, backup_sha256=backup))

    def prior(self):
        self.folder.mkdir(mode=0o700)
        self.worker.write_bytes(OLD)
        self.worker.chmod(0o755)

    def test_embedded_protocol_inert_source_and_real_payload(self):
        source = Path(peer.__file__).read_text(encoding="utf-8")
        data = Path(peer.__file__).with_name("worker.py").read_bytes()
        sha = hashlib.sha256(data).hexdigest()

        def run(line):
            child = subprocess.run([sys.executable, "-I", "-S", "-"], input=source + "\n" + line,
                                   capture_output=True, text=True, timeout=10, cwd=self.home, check=True)
            self.assertEqual(child.stderr, "")
            return child.stdout

        self.assertEqual(run(""), "")
        self.assertEqual(list(self.home.iterdir()), [])
        result = json.loads(run(f"works = lambda: False\nmain({sha!r}, 'absent', {data.hex()!r})"))
        self.assertEqual(result, dict(version=1, status="installed", installed_sha256=sha, backup_sha256=None))
        self.assertEqual(self.worker.read_bytes(), data)
        self.assertEqual(stat.S_IMODE(self.folder.stat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE(self.worker.stat().st_mode), 0o600)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_files_in_the_starting_folder_are_not_imported(self):
        for name in ("json.py", "ctypes.py"):
            (self.home / name).write_text("raise SystemExit('planted module ran')\n")
        source = Path(peer.__file__).read_text(encoding="utf-8")
        line = f"works = lambda: False\nmain({AFTER!r}, 'absent', {PAYLOAD!r})"
        child = subprocess.run([sys.executable, "-S", "-"], input=source + "\n" + line,
                               capture_output=True, text=True, timeout=10, cwd=self.home)
        self.assertEqual((child.returncode, child.stderr), (0, ""))
        self.assertEqual(json.loads(child.stdout)["status"], "installed")
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_an_empty_python_path_entry_does_not_import_from_the_starting_folder(self):
        for name in ("json.py", "ctypes.py"):
            (self.home / name).write_text("raise SystemExit('planted module ran')\n")
        source = Path(peer.__file__).read_text(encoding="utf-8")
        line = f"works = lambda: False\nmain({AFTER!r}, 'absent', {PAYLOAD!r})"
        alias = self.home / "alias"
        alias.symlink_to(self.home)
        for path in ("/nonexistent" + os.pathsep, ".", str(alias)):
            child = subprocess.run([sys.executable, "-S", "-"], input=source + "\n" + line,
                                   capture_output=True, text=True, timeout=10, cwd=self.home,
                                   env={"HOME": str(self.home), "PYTHONPATH": path})
            self.assertEqual((child.returncode, child.stderr), (0, ""))
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_a_python_path_folder_cannot_supply_modules(self):
        library = self.home / "library"
        library.mkdir()
        for name in ("json.py", "ctypes.py"):
            (library / name).write_text("raise SystemExit('planted module ran')\n")
        source = Path(peer.__file__).read_text(encoding="utf-8")
        line = f"works = lambda: False\nmain({AFTER!r}, 'absent', {PAYLOAD!r})"
        child = subprocess.run([sys.executable, "-S", "-"], input=source + "\n" + line,
                               capture_output=True, text=True, timeout=10, cwd=self.home,
                               env={"HOME": str(self.home), "PYTHONPATH": str(library) + os.sep})
        self.assertEqual((child.returncode, child.stderr), (0, ""))
        self.assertEqual(json.loads(child.stdout)["status"], "installed")
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_a_python_path_folder_cannot_supply_modules_without_a_starting_folder(self):
        library = self.home / "library"
        library.mkdir()
        for name in ("json.py", "ctypes.py"):
            (library / name).write_text("raise SystemExit('planted module ran')\n")
        source = Path(peer.__file__).read_text(encoding="utf-8")
        # PYTHONSAFEPATH does this, but only since Python 3.11.
        safe = "import sys\nsys.path.remove('')\n"
        line = f"works = lambda: False\nmain({AFTER!r}, 'absent', {PAYLOAD!r})"
        child = subprocess.run([sys.executable, "-S", "-"], input=safe + source + "\n" + line,
                               capture_output=True, text=True, timeout=10, cwd=self.home,
                               env={"HOME": str(self.home), "PYTHONPATH": str(library)})
        self.assertEqual((child.returncode, child.stderr), (0, ""))
        self.assertEqual(json.loads(child.stdout)["status"], "installed")
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_read_builds_the_initial_metadata_stamp_once(self):
        self.prior()
        fd = os.open(self.folder, os.O_DIRECTORY | os.O_RDONLY)
        try:
            with patch.object(peer, "stamp", wraps=peer.stamp) as stamp:
                saved, data = peer.read(fd, peer.WORKER)
            self.assertEqual(stamp.call_count, 4)
            self.assertEqual(data, OLD)
            self.assertEqual(saved, peer.stamp(self.worker.stat()))
        finally:
            os.close(fd)

    def test_a_worker_replaced_by_a_symlink_during_open_is_changed(self):
        self.prior()
        other = self.home / "unrelated"
        other.write_bytes(b"unrelated")
        original = os.open

        def race(path, flags, mode=0o777, *, dir_fd=None):
            if path == peer.WORKER and dir_fd is not None:
                self.worker.unlink()
                self.worker.symlink_to(other)
            return original(path, flags, mode, dir_fd=dir_fd)

        with patch.object(os, "open", race):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertTrue(self.worker.is_symlink())
        self.assertEqual(other.read_bytes(), b"unrelated")
        self.assertFalse(self.backup.exists())
        self.worker.unlink()
        self.worker.write_bytes(OLD)
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)

    def test_a_worker_replaced_by_a_folder_during_open_is_changed(self):
        self.prior()
        original = os.open

        def race(path, flags, mode=0o777, *, dir_fd=None):
            if path == peer.WORKER and dir_fd is not None:
                self.worker.unlink()
                self.worker.mkdir()
            return original(path, flags, mode, dir_fd=dir_fd)

        with patch.object(os, "open", race):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertTrue(self.worker.is_dir())
        self.assertFalse(self.backup.exists())

    def test_a_worker_made_unreadable_during_open_is_changed(self):
        import errno

        self.prior()
        original = os.open

        def race(path, flags, mode=0o777, *, dir_fd=None):
            if path == peer.WORKER and dir_fd is not None:
                self.worker.chmod(0)
                raise PermissionError(errno.EACCES, "private diagnostic")
            return original(path, flags, mode, dir_fd=dir_fd)

        with patch.object(os, "open", race):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(stat.S_IMODE(self.worker.stat().st_mode), 0)
        self.assertFalse(self.backup.exists())
        self.worker.chmod(0o755)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)

    def test_an_unchanged_worker_denied_during_open_says_how_to_recover(self):
        import errno

        self.prior()
        original = os.open
        for code in (errno.EACCES, errno.EPERM):
            def denied(path, flags, mode=0o777, *, dir_fd=None):
                if path == peer.WORKER and dir_fd is not None:
                    raise PermissionError(code, "private diagnostic")
                return original(path, flags, mode, dir_fd=dir_fd)

            stream = io.StringIO()
            with redirect_stderr(stream), patch.object(os, "open", denied):
                self.call("unsafe", BEFORE, PAYLOAD)
            self.assertEqual(stream.getvalue(),
                             "~/spool-home/worker.py cannot be opened for reading; check its permissions and "
                             "access rules, then retry\n")
            self.assertEqual(self.worker.read_bytes(), OLD)
            self.assertEqual(list(self.folder.iterdir()), [self.worker])
            self.at_work.assert_not_called()
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)

    def test_a_worker_replaced_by_a_socket_during_open_is_changed(self):
        import errno

        self.prior()
        original = os.open
        # Linux and macOS refuse to open a socket with different errors.
        for code in (errno.ENXIO, errno.EOPNOTSUPP):
            def race(path, flags, mode=0o777, *, dir_fd=None):
                if path == peer.WORKER and dir_fd is not None:
                    self.worker.unlink()
                    os.mkfifo(self.worker)
                    raise OSError(code, "private diagnostic")
                return original(path, flags, mode, dir_fd=dir_fd)

            with patch.object(os, "open", race):
                self.call("changed", BEFORE, PAYLOAD)
            self.assertFalse(self.backup.exists())
            self.worker.unlink()
            self.worker.write_bytes(OLD)
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_read_only_checks_and_exact_upgrade(self):
        self.call("missing")
        self.call("changed", BEFORE, PAYLOAD)
        self.assertFalse(self.folder.exists())
        self.prior()
        self.call("different", current=BEFORE)
        self.call("changed", "absent", PAYLOAD)
        self.call("changed", "f" * 64, PAYLOAD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.call("current", current=AFTER)
        self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})
        for path in (self.worker, self.backup):
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
            self.assertEqual(path.stat().st_nlink, 1)

    def test_a_different_worker_does_not_read_the_fence(self):
        self.prior()
        self.fence(b"old fence", b"old fence")
        original = peer.read
        reads = []

        def count(fd, name):
            reads.append(name)
            return original(fd, name)

        with patch.object(peer, "read", count):
            self.call("different", current=BEFORE)
        self.assertEqual(reads, ["worker.py", f".worker-{BEFORE}.bak"])

    def test_a_changed_worker_does_not_read_the_fence_during_an_install(self):
        self.prior()
        self.fence(b"old fence", b"old fence")
        original = peer.read
        reads = []

        def count(fd, name):
            reads.append(name)
            return original(fd, name)

        with patch.object(peer, "read", count):
            self.call("changed", "f" * 64, PAYLOAD)
        self.assertEqual(reads, ["worker.py"])
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual((self.folder / "fence.py").read_bytes(), b"old fence")

    def test_without_a_fence_checks_and_installs_do_not_read_it(self):
        self.prior()
        (self.folder / "fence.py").write_bytes(b"unused fence")
        original = peer.read
        reads = []

        def count(fd, name):
            reads.append(name)
            return original(fd, name)

        with patch.object(peer, "read", count):
            self.call("current", current=BEFORE, sha=BEFORE)
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertNotIn("fence.py", reads)

    def fence(self, data=b"", *older):
        new = b"new fence"
        pin = hashlib.sha256(new).hexdigest(), [hashlib.sha256(old).hexdigest() for old in (new, *older)], new.hex()
        setting = patch.object(peer, "FENCE", pin)
        setting.start()
        self.addCleanup(setting.stop)
        if data:
            (self.folder / "fence.py").write_bytes(data)
        return self.folder / "fence.py"

    def test_the_fence_comes_with_the_worker_and_before_it(self):
        fence = self.fence()
        self.call("missing")
        with patch.object(peer, "publish", side_effect=peer.publish) as published:
            self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual([call.args[1] for call in published.call_args_list], ["fence.py", "worker.py"])
        self.assertEqual((fence.read_bytes(), stat.S_IMODE(fence.stat().st_mode)), (b"new fence", 0o600))
        self.call("current", current=AFTER)
        # A worker of today beside no fence, or beside an older one, gets this one.
        for old in (b"", b"old fence"):
            fence.unlink()
            self.fence(old, b"old fence")
            self.call("fence", current=AFTER)
            self.call("upgraded", AFTER, PAYLOAD, current=AFTER, backup=AFTER)
            self.assertEqual((fence.read_bytes(), self.worker.read_bytes()), (b"new fence", NEW))
            self.call("changed", AFTER, PAYLOAD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, fence})

    def test_a_current_fence_is_not_decoded_during_a_worker_upgrade(self):
        self.prior()
        fence_data = b"unused fence " * 80
        pin = hashlib.sha256(fence_data).hexdigest(), [], fence_data.hex()
        (self.folder / "fence.py").write_bytes(fence_data)
        decoded = []
        original = peer.unhex

        def count(text, sha256):
            decoded.append(len(text or "") // 2)
            return original(text, sha256)

        with patch.object(peer, "FENCE", pin), patch.object(peer, "unhex", count):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        before = len(NEW) + len(fence_data)
        after = sum(decoded)
        self.assertEqual(after, len(NEW))
        self.assertGreaterEqual(before, 10 * after)

    def test_a_fence_that_a_person_changed_stays(self):
        self.prior()
        fence = self.fence(b"mine", b"old fence")
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.call("current", current=AFTER)
        self.assertEqual(fence.read_bytes(), b"mine")

    def test_fence_only_upgrade_removes_the_earlier_backup(self):
        self.prior()
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        fence = self.fence(b"old fence", b"old fence")
        self.call("fence", current=AFTER)
        self.call("upgraded", AFTER, PAYLOAD, current=AFTER, backup=AFTER)
        self.assertEqual((fence.read_bytes(), self.worker.read_bytes()), (b"new fence", NEW))
        self.assertEqual(set(self.folder.iterdir()), {self.worker, fence})

    def test_a_fence_only_upgrade_can_leave_the_worker_payload_out(self):
        self.prior()
        large = b"raise RuntimeError('never execute the larger worker')\n" + b"#" * 512
        sha = hashlib.sha256(large).hexdigest()
        self.call("upgraded", BEFORE, large.hex(), current=sha, backup=BEFORE, sha=sha)
        fence = self.fence(b"old fence", b"old fence")
        self.call("fence", current=sha, sha=sha)
        decoded = []
        original = peer.unhex

        def count(text, sha256):
            decoded.append(len(text or "") // 2)
            return original(text, sha256)

        with patch.object(peer, "unhex", count):
            self.call("upgraded", sha, large.hex(), current=sha, backup=sha, sha=sha)
        before = sum(decoded)
        fence.write_bytes(b"old fence")
        self.call("fence", current=sha, sha=sha)
        decoded.clear()
        with patch.object(peer, "unhex", count):
            self.call("upgraded", sha, None, current=sha, backup=sha, sha=sha)
        after = sum(decoded)
        self.assertEqual((before, after), (len(large) + len(b"new fence"), len(b"new fence")))
        self.assertGreaterEqual(before, 10 * after)
        self.assertEqual((fence.read_bytes(), self.worker.read_bytes()), (b"new fence", large))
        self.assertEqual(set(self.folder.iterdir()), {self.worker, fence})

    def test_nothing_changes_while_an_agent_works_there(self):
        self.prior()
        self.at_work.return_value = True
        self.call("different", current=BEFORE)
        self.call("busy", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])
        # The real answer comes from the list of processes.
        together.outside(self, "ps")
        name = f"spool-home/worker-{os.getpid()}.py"
        with patch.object(peer, "WORKER", name.rpartition("/")[2]), patch.dict(os.environ, {"PATH": os.defpath}):
            self.assertFalse(self.works())
            child = subprocess.Popen([sys.executable, "-c", "print(flush=True); input()", name],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE)
            try:
                child.stdout.readline()  # Linux can show no arguments at first.
                self.assertTrue(self.works())
            finally:
                child.communicate(b"\n")

    def test_linux_distinguishes_worker_arguments_from_similar_names(self):
        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=["123"]), \
                patch.object(peer.os, "fstat", return_value=info):
            for args, busy in ((b"python\0spool-home/worker.py.bak\0", False),
                               (b"python\0other-spool-home/worker.py\0", False),
                               (b"python\0spool-home/worker.py\0", True),
                               (b"python\0spool-home//worker.py\0", True),
                               (b"python\0spool-home/./worker.py\0", True),
                               (b"python\0/home/me/spool-home/worker.py\0", True)):
                with patch("builtins.open", return_value=Cmdline(args)):
                    self.assertEqual(self.works(), busy)

    def test_linux_process_scan_builds_one_suffix_for_many_arguments(self):
        suffixes = []

        class Name(bytes):
            def __radd__(self, prefix):
                suffixes.append(prefix)
                return prefix + bytes(self)

        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        args = [b"python"] + [b"other.py"] * 18 + [b"/home/me/spool-home/worker.py"]
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=["123"]), \
                patch.object(peer.os, "fstat", return_value=info), \
                patch.object(peer.os, "fsencode", return_value=Name(b"spool-home/worker.py")), \
                patch("builtins.open", return_value=Cmdline(b"\0".join(args))):
            self.assertTrue(self.works())
        self.assertEqual(suffixes, [b"/"])
        self.assertGreaterEqual(len(args), 10 * len(suffixes))

    def test_linux_process_scan_normalizes_only_possible_worker_arguments(self):
        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        worker = b"/home/me/spool-home//worker.py"
        args = b"python\0" + b"/tmp/./other.py\0" * 20 + worker
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=["123"]), \
                patch.object(peer.os, "fstat", return_value=info), \
                patch("builtins.open", return_value=Cmdline(args)), \
                patch.object(peer.os.path, "normpath", wraps=os.path.normpath) as normalize:
            self.assertTrue(self.works())
        normalize.assert_called_once_with(worker)

    def test_linux_process_scan_reuses_the_last_normalized_argument(self):
        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        args = [b"python\0other-spool-home/worker.py\0"] * 20
        args.append(b"python\0/home/me/spool-home//worker.py\0")
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=[str(pid) for pid in range(21)]), \
                patch.object(peer.os, "fstat", return_value=info), \
                patch("builtins.open", side_effect=[Cmdline(data) for data in args]), \
                patch.object(peer.os.path, "normpath", wraps=os.path.normpath) as normalize:
            self.assertTrue(self.works())
        self.assertEqual(normalize.call_count, 2)
        self.assertGreaterEqual(len(args), 10 * normalize.call_count)

    def test_linux_process_scan_builds_the_argument_pattern_once(self):
        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        args = [b"python\0other-spool-home/worker.py\0"] * 20
        args.append(b"python\0/home/me/spool-home/worker.py\0")
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=[str(pid) for pid in range(21)]), \
                patch.object(peer.os, "fstat", return_value=info), \
                patch("builtins.open", side_effect=[Cmdline(data) for data in args]), \
                patch.object(peer.re, "escape", wraps=peer.re.escape) as escape:
            self.assertTrue(self.works())
        self.assertEqual(escape.call_count, 1)
        self.assertGreaterEqual(len(args), 10 * escape.call_count)

    def test_process_scans_do_not_copy_arguments_without_the_worker_name(self):
        copied = []
        original = peer.re.finditer

        class Match:
            def __init__(self, match):
                self.match = match

            def group(self):
                value = self.match.group()
                copied.append(value)
                return value

        def scan(pattern, data):
            return (Match(match) for match in original(pattern, data))

        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        args = [b"python"] + [b"other.py"] * 19
        output = subprocess.CompletedProcess([], 0, b" ".join(args) + b"\n")
        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        with patch.object(peer.re, "finditer", side_effect=scan):
            with patch.object(peer.sys, "platform", "linux"), \
                    patch.object(peer.os, "listdir", return_value=["123"]), \
                    patch.object(peer.os, "fstat", return_value=info), \
                    patch("builtins.open", return_value=Cmdline(b"\0".join(args))):
                self.assertFalse(self.works())
            with patch.object(peer.sys, "platform", "darwin"), \
                    patch.object(peer.subprocess, "run", return_value=output):
                self.assertFalse(self.works())
        self.assertEqual(copied, [])
        self.assertGreaterEqual(len(args), 10 * max(1, len(copied)))

    def test_linux_process_scan_copies_only_arguments_before_a_match(self):
        copied = []
        original = peer.re.finditer

        class Arguments(bytes):
            def split(self, separator):
                parts = super().split(separator)
                copied.extend(parts)
                return parts

        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

            def read(self, size=-1):
                return Arguments(super().read(size))

        class Match:
            def __init__(self, match):
                self.match = match

            def group(self):
                value = self.match.group()
                copied.append(value)
                return value

        def scan(pattern, data):
            return (Match(match) for match in original(pattern, data))

        worker = b"spool-home/worker.py"
        args = [worker] + [b"other.py"] * 20
        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=["123"]), \
                patch.object(peer.os, "fstat", return_value=info), \
                patch("builtins.open", return_value=Cmdline(b"\0".join(args))), \
                patch.object(peer.re, "finditer", side_effect=scan):
            self.assertTrue(self.works())
        self.assertEqual(copied, [worker])
        self.assertGreaterEqual(len(args), 10 * len(copied))

    def test_ps_process_scan_copies_only_arguments_before_a_match(self):
        copied = []
        original = peer.re.finditer

        class Arguments(bytes):
            def split(self):
                parts = super().split()
                copied.extend(parts)
                return parts

        def scan(pattern, data):
            for match in original(pattern, data):
                copied.append(match.group())
                yield match

        worker = b"spool-home/worker.py"
        args = [worker] + [b"other.py"] * 20
        result = subprocess.CompletedProcess([], 0, Arguments(b" ".join(args) + b"\n"))
        with patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", return_value=result), \
                patch.object(peer.re, "finditer", side_effect=scan):
            self.assertTrue(self.works())
        self.assertEqual(copied, [worker])
        self.assertGreaterEqual(len(args), 10 * len(copied))

    def test_process_scans_copy_only_arguments_that_name_the_worker(self):
        copied = []
        original = peer.re.finditer

        def scan(pattern, data):
            for match in original(pattern, data):
                copied.append(match.group())
                yield match

        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        worker = b"/home/me/spool-home/worker.py"
        args = [b"python"] + [b"other.py"] * 20 + [worker]
        output = subprocess.CompletedProcess([], 0, b" ".join(args) + b"\n")
        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        with patch.object(peer.re, "finditer", side_effect=scan):
            with patch.object(peer.sys, "platform", "linux"), \
                    patch.object(peer.os, "listdir", return_value=["123"]), \
                    patch.object(peer.os, "fstat", return_value=info), \
                    patch("builtins.open", return_value=Cmdline(b"\0".join(args) + b"\0")):
                self.assertTrue(self.works())
            with patch.object(peer.sys, "platform", "darwin"), \
                    patch.object(peer.subprocess, "run", return_value=output):
                self.assertTrue(self.works())
        self.assertEqual(copied, [worker, worker])

    def test_linux_process_scan_bounds_process_arguments(self):
        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

            def read(self, size=-1):
                self_test.assertEqual(size, peer.LIMIT + 1)
                return super().read(size)

        self_test = self
        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=["123"]), \
                patch.object(peer.os, "fstat", return_value=info), \
                patch("builtins.open", return_value=Cmdline(b"x" * (peer.LIMIT + 2))):
            with self.assertRaises(ValueError):
                self.works()

    def test_linux_process_scan_skips_owner_rechecks_for_similar_worker_names(self):
        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        args = [b"python\0other-spool-home/worker.py\0"] * 20
        with patch.object(peer.sys, "platform", "linux"):
            with patch.object(peer.os, "listdir", return_value=[str(pid) for pid in range(20)]):
                with patch.object(peer.os, "fstat", return_value=info) as fstat:
                    with patch("builtins.open", side_effect=[Cmdline(data) for data in args]):
                        self.assertFalse(self.works())
        self.assertEqual(fstat.call_count, len(args))

    def test_linux_process_scan_checks_the_owner_again_after_reading(self):
        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        own = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        foreign = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid() + 1, 0, 0, 0, 0, 0))
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=["123"]), \
                patch.object(peer.os, "fstat", side_effect=[own, foreign]), \
                patch("builtins.open", return_value=Cmdline(b"spool-home/worker.py\0")):
            with self.assertRaises(ValueError):
                self.works()

    def test_missing_process_table_is_unsafe_not_changed(self):
        stream = io.StringIO()
        with redirect_stderr(stream), patch.object(peer, "works", self.works):
            with patch.object(peer.sys, "platform", "linux"):
                with patch.object(peer.os, "listdir", side_effect=FileNotFoundError):
                    self.call("unsafe", "absent", PAYLOAD)
            with patch.object(peer.sys, "platform", "darwin"):
                with patch.object(peer.subprocess, "run", side_effect=FileNotFoundError):
                    self.call("unsafe", "absent", PAYLOAD)
        self.assertEqual(stream.getvalue().splitlines(), [
            "cannot scan for running workers without /proc; mount /proc, then retry",
            "cannot scan for running workers without /bin/ps; restore /bin/ps, then retry",
        ])
        self.assertFalse(self.folder.exists())

    def test_a_failed_ps_explains_why_the_upgrade_stopped(self):
        self.prior()
        stream = io.StringIO()
        with redirect_stderr(stream), patch.object(peer, "works", self.works), \
                patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", side_effect=subprocess.CalledProcessError(
                    1, "/bin/ps", stderr=b"private diagnostic")):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(stream.getvalue(),
                         "/bin/ps failed while scanning for running workers; check that /bin/ps works for this "
                         "account, then retry\n")
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)

    def test_a_ps_timeout_explains_why_the_upgrade_stopped(self):
        self.prior()
        stream = io.StringIO()
        with redirect_stderr(stream), patch.object(peer, "works", self.works), \
                patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", side_effect=subprocess.TimeoutExpired("/bin/ps", 20)):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(stream.getvalue(),
                         "timed out scanning for running workers with /bin/ps; retry when the computer responds\n")
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)

    def test_a_linux_scan_timeout_explains_why_the_upgrade_stopped(self):
        import signal

        self.prior()
        # The alarm, the check during the scan and the one after it.
        for listing, clock in ((lambda path: signal.raise_signal(signal.SIGALRM), [0.0]),
                               (lambda path: ["123"], [0.0, 21.0]),
                               (lambda path: ["123"], [0.0, 0.0, 21.0])):
            stream = io.StringIO()
            with redirect_stderr(stream), patch.object(peer, "works", self.works), \
                    patch.object(peer.sys, "platform", "linux"), \
                    patch.object(peer.os, "listdir", side_effect=listing), \
                    patch("builtins.open", side_effect=FileNotFoundError), \
                    patch.object(peer.time, "monotonic", side_effect=clock):
                self.call("unsafe", BEFORE, PAYLOAD)
            self.assertEqual(stream.getvalue(),
                             "timed out scanning for running workers in /proc; retry when the computer responds\n")
            self.assertEqual(self.worker.read_bytes(), OLD)
            self.assertEqual(list(self.folder.iterdir()), [self.worker])
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_an_empty_process_table_is_unsafe_not_idle(self):
        self.prior()
        stream = io.StringIO()
        with redirect_stderr(stream), patch.object(peer, "works", self.works), \
                patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=[]):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(stream.getvalue().splitlines(), [
            "cannot scan for running workers without /proc; mount /proc, then retry",
        ])
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_an_unreadable_process_entry_is_unsafe_not_ignored(self):
        original = open

        def deny(path, *args, **kwargs):
            if path == "/proc/1/cmdline":
                raise PermissionError("private diagnostic")
            return original(path, *args, **kwargs)

        with patch.object(peer, "works", self.works):
            with patch.object(peer.sys, "platform", "linux"), \
                    patch.object(peer.os, "listdir", return_value=["1"]), \
                    patch("builtins.open", side_effect=deny):
                self.call("unsafe", "absent", PAYLOAD)
        self.assertFalse(self.folder.exists())

    def test_a_denied_process_scan_says_how_to_recover(self):
        self.prior()
        denied = PermissionError("private diagnostic")
        for platform, message in (
                ("linux", "access to a process in /proc was denied while scanning for running workers; "
                          "if /proc is mounted with hidepid=1, remount it with hidepid=0, then retry\n"),
                ("darwin", "access to /bin/ps was denied while scanning for running workers; "
                           "let this account run /bin/ps, then retry\n")):
            stream = io.StringIO()
            with self.subTest(platform=platform), redirect_stderr(stream), \
                    patch.object(peer, "works", self.works), \
                    patch.object(peer.sys, "platform", platform), \
                    patch.object(peer.os, "listdir", return_value=["1"]), \
                    patch.object(peer.subprocess, "run", side_effect=denied), \
                    patch("builtins.open", side_effect=denied):
                self.call("unsafe", BEFORE, PAYLOAD)
            self.assertEqual(stream.getvalue(), message)
            self.assertEqual(self.worker.read_bytes(), OLD)
            self.assertEqual(list(self.folder.iterdir()), [self.worker])
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_payload_hex_is_not_encoded_again_to_validate_it(self):
        encoded = []
        data = NEW * 100
        sha = hashlib.sha256(data).hexdigest()

        class Payload(bytes):
            def hex(self):
                encoded.append(len(self))
                return super().hex()

        class Bytes:
            @staticmethod
            def fromhex(text):
                return Payload(bytes.fromhex(text))

        with patch.object(peer, "bytes", Bytes, create=True):
            self.assertEqual(peer.unhex(data.hex(), sha), data)
        self.assertEqual(encoded, [])

    def test_malformed_requests_never_create_directories(self):
        for expected, payload in (("absent", None), (BEFORE, None), (None, PAYLOAD), ("absent", OLD.hex()),
                                  ("absent", "00 11"), ("absent", "xyz"), ("absent", ""),
                                  ("absent", "ff" * (peer.LIMIT + 1)), ("../", PAYLOAD),
                                  (1, PAYLOAD), (BEFORE, 1), (BEFORE.upper(), PAYLOAD)):
            self.call("unsafe", expected, payload)
        for sha in ("", "!", AFTER.upper(), AFTER + "\n", None):
            self.call("unsafe", sha=sha)
        self.assertEqual(list(self.home.iterdir()), [])

    def test_existing_home_is_not_statted_before_it_is_opened(self):
        original = peer.lookup
        lookups = 0

        def count(fd, name):
            nonlocal lookups
            if fd is None:
                lookups += 1
            return original(fd, name)

        with patch.object(peer, "lookup", count):
            self.call("missing")
        self.assertEqual(lookups, 0)

    def test_home_may_end_with_a_slash_but_must_be_a_plain_absolute_path(self):
        home = str(self.home)
        for value in ("", "/", "//", "relative/", "/" + home, home + "/../", home + "/missing"):
            with patch.dict(os.environ, {"HOME": value}):
                self.call("unsafe")
                self.call("unsafe", "absent", PAYLOAD)
        self.assertEqual(list(self.home.iterdir()), [])
        with patch.dict(os.environ, {"HOME": home + "/"}):
            self.call("missing")
            self.call("installed", "absent", PAYLOAD, current=AFTER)
            self.call("current", current=AFTER)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_a_wrong_home_says_how_to_fix_it(self):
        home = str(self.home)
        for value in ("", "relative", "/" + home, home + "/../other", home + "/missing", home + "/missing/place"):
            for request in ((), ("absent", PAYLOAD)):
                stream = io.StringIO()
                with self.subTest(home=value, request=request), \
                        patch.dict(os.environ, {"HOME": value}), redirect_stderr(stream):
                    self.call("unsafe", *request)
                    self.assertEqual(stream.getvalue(),
                                     "HOME must be the absolute path of an existing folder, with no empty, . or .. "
                                     "parts; fix it for this account, then retry\n")
        self.assertEqual(list(self.home.iterdir()), [])
        self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_a_symlink_in_home_cannot_name_another_folder(self):
        outside = self.home / "outside"
        place = outside / "place"
        outside.mkdir()
        place.mkdir()
        os.chmod(outside, 0o700)
        os.chmod(place, 0o700)
        via = self.home / "via"
        via.symlink_to(outside)
        with patch.dict(os.environ, {"HOME": str(via / "place")}):
            self.call("unsafe")
            self.call("unsafe", "absent", PAYLOAD)
        self.assertEqual(list(place.iterdir()), [])
        self.assertEqual(set(outside.iterdir()), {place})
        self.assertFalse((self.home / "spool-home").exists())

    def test_a_writable_ancestor_cannot_redirect_home(self):
        shared = self.home / "shared"
        place = shared / "place"
        decoy = shared / "decoy"
        place.mkdir(parents=True)
        decoy.mkdir()
        os.chmod(place, 0o700)
        os.chmod(decoy, 0o700)
        os.chmod(shared, 0o777)
        moved = shared / "moved"
        place.rename(moved)
        decoy.rename(place)
        with patch.dict(os.environ, {"HOME": str(place)}):
            self.call("unsafe", "absent", PAYLOAD)
        self.assertEqual(list(place.iterdir()), [])

    def test_an_unsafe_folder_above_home_is_named(self):
        shared = self.home / "shared"
        place = shared / "place"
        place.mkdir(parents=True)
        place.chmod(0o700)
        shared.chmod(0o777)
        stream = io.StringIO()
        with patch.dict(os.environ, {"HOME": str(place)}):
            with redirect_stderr(stream):
                self.call("unsafe")
            self.assertEqual(stream.getvalue(),
                             f"{shared} is above HOME and must be owned by you or root, "
                             "and not writable by group or others unless sticky; fix it, then retry\n")
            shared.chmod(0o700)
            self.call("missing")

    def test_one_check_names_every_unsafe_folder_on_the_way_to_home(self):
        shared = []
        path = self.home
        for step in range(10):
            path = path / f"shared{step}"
            path.mkdir()
            path.chmod(0o777)
            shared.append(path)
        place = path / "place"
        place.mkdir()
        place.chmod(0o770)
        above = [str(folder) for folder in shared]
        # A HOME that is missing must not hide the folders above it.
        for home, unsafe in ((path / "missing", above), (place, above + ["~"])):
            stream = io.StringIO()
            with patch.dict(os.environ, {"HOME": str(home)}), redirect_stderr(stream):
                self.call("unsafe")
            named = [line.partition(" is above ")[0].partition(" must be ")[0]
                     for line in stream.getvalue().splitlines()]
            self.assertEqual(named, unsafe)
        self.assertEqual(list(place.iterdir()), [])
        for folder in (*shared, place):
            folder.chmod(0o700)
        with patch.dict(os.environ, {"HOME": str(place)}):
            self.call("missing")

    def test_a_deep_home_keeps_only_two_directory_handles_open(self):
        place = self.home
        for step in range(40):
            place = place / f"step{step}"
            place.mkdir(mode=0o700)
        original_open, original_close = os.open, os.close
        opened = set()
        peak = 0

        def count(path, flags, mode=0o777, *, dir_fd=None):
            nonlocal peak
            fd = original_open(path, flags, mode, dir_fd=dir_fd)
            opened.add(fd)
            peak = max(peak, len(opened))
            return fd

        def close(fd):
            original_close(fd)
            opened.remove(fd)

        with patch.dict(os.environ, {"HOME": str(place)}):
            with patch.object(os, "open", side_effect=count), \
                    patch.object(os, "close", side_effect=close):
                self.call("missing")
            self.assertEqual(opened, set())
            self.assertEqual(peak, 2)
            self.assertGreaterEqual(len(place.parts), 10 * peak)
            self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual((place / "spool-home" / "worker.py").read_bytes(), NEW)

    def test_a_deep_home_checks_effective_uid_once_for_all_folders_above_it(self):
        place = self.home
        for step in range(20):
            place = place / f"step{step}"
            place.mkdir(mode=0o700)
        with patch.dict(os.environ, {"HOME": str(place)}), \
                patch.object(peer.os, "geteuid", wraps=os.geteuid) as geteuid:
            self.call("missing")
        # Once for every folder above HOME together, and once for HOME itself.
        self.assertEqual(geteuid.call_count, 2)

    def test_a_folder_name_cannot_forge_a_line_or_control_a_terminal(self):
        shared = self.home / "shared\nforged\x1b[2J"
        place = shared / "place"
        place.mkdir(parents=True)
        place.chmod(0o700)
        shared.chmod(0o777)
        stream = io.StringIO()
        with patch.dict(os.environ, {"HOME": str(place)}), redirect_stderr(stream):
            self.call("unsafe")
        self.assertEqual(stream.getvalue(),
                         f"{self.home}/shared\\nforged\\x1b[2J is above HOME and must be owned by you or root, "
                         "and not writable by group or others unless sticky; fix it, then retry\n")

    def test_home_under_a_traverse_only_ancestor_can_be_used(self):
        if os.geteuid() == 0:
            self.skipTest("root bypasses folder permissions")
        if not hasattr(os, "O_PATH"):
            self.skipTest("traverse-only folders need O_PATH")
        ancestor = self.home / "ancestor"
        place = ancestor / "place"
        ancestor.mkdir()
        place.mkdir()
        os.chmod(place, 0o700)
        os.chmod(ancestor, 0o111)
        self.addCleanup(os.chmod, ancestor, 0o700)
        with patch.dict(os.environ, {"HOME": str(place)}):
            self.call("missing")
            self.call("installed", "absent", PAYLOAD, current=AFTER)
            self.call("current", current=AFTER)
        self.assertEqual((place / "spool-home" / "worker.py").read_bytes(), NEW)

    def test_a_replaced_intermediate_component_cannot_redirect_home(self):
        if hasattr(os, "O_PATH"):
            o_path = os.O_PATH
            self.addCleanup(setattr, os, "O_PATH", o_path)
            del os.O_PATH
        ancestor = self.home / "ancestor"
        place = ancestor / "place"
        outside = self.home / "outside"
        decoy = outside / "place"
        place.mkdir(parents=True)
        decoy.mkdir(parents=True)
        moved = self.home / "moved"

        def swap():
            ancestor.rename(moved)
            ancestor.symlink_to(outside)

        real_open = os.open

        def race(path, flags, mode=0o777, *, dir_fd=None):
            if path == "ancestor" and dir_fd is not None:
                fd = real_open(path, flags, mode, dir_fd=dir_fd)
                swap()
                return fd
            if path == str(place) and dir_fd is None:
                swap()
            return real_open(path, flags, mode, dir_fd=dir_fd)

        with patch.dict(os.environ, {"HOME": str(place)}), patch.object(os, "open", race):
            self.call("changed", "absent", PAYLOAD)
        self.assertEqual(list(decoy.iterdir()), [])

    def test_directory_guards_and_lock(self):
        import fcntl
        self.folder.symlink_to(self.home)
        self.call("unsafe")
        self.call("unsafe", "absent", PAYLOAD)
        self.folder.unlink()
        self.folder.mkdir()
        self.call("missing")
        for path in (self.home, self.folder):
            path.chmod(0o777)
            self.call("unsafe", "absent", PAYLOAD)
            path.chmod(0o700)
        with patch.object(os, "geteuid", return_value=os.geteuid() + 1):
            self.call("unsafe")
        fd = os.open(self.folder, os.O_DIRECTORY | os.O_RDONLY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with patch.object(time, "sleep"):
                self.call("busy")
                self.call("busy", "absent", PAYLOAD)
        finally:
            os.close(fd)
        self.assertFalse(self.worker.exists())

    def test_first_install_can_use_a_folder_created_concurrently(self):
        original = os.mkdir

        def race(path, mode=0o777, *, dir_fd=None):
            if path == peer.FOLDER and dir_fd is not None:
                original(path, mode, dir_fd=dir_fd)
            original(path, mode, dir_fd=dir_fd)

        with patch.object(os, "mkdir", race):
            self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_a_restrictive_umask_cannot_make_a_new_folder_unusable(self):
        restore = os.umask(0o777)
        try:
            self.call("installed", "absent", PAYLOAD, current=AFTER)
        finally:
            os.umask(restore)
        self.assertEqual(stat.S_IMODE(self.folder.stat().st_mode), 0o700)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_sticky_folders_can_be_used(self):
        self.home.chmod(0o1700)
        self.prior()
        self.folder.chmod(0o1700)
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_folders_that_pass_on_their_group_can_be_used(self):
        together.outside(self, "A program that runs as its owner")
        # The bit can only be set for a group that this account is in.
        os.chown(self.home, -1, os.getegid())
        self.home.chmod(0o2700)
        self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.folder.chmod(0o2700)
        self.call("current", current=AFTER)
        self.folder.chmod(0o2770)
        self.call("unsafe")

    def test_lock_contention_reported_as_access_denied_is_retried(self):
        import errno
        import fcntl

        self.folder.mkdir(mode=0o700)
        original = fcntl.flock
        attempts = []

        def contend(fd, flags):
            attempts.append(flags)
            if len(attempts) == 1:
                raise PermissionError(errno.EACCES, "lock held")
            return original(fd, flags)

        with patch.object(fcntl, "flock", side_effect=contend), \
                patch.object(time, "sleep") as sleep:
            self.call("missing")
        sleep.assert_called_once_with(0.1)
        self.assertEqual(len(attempts), 2)
        self.assertFalse(self.worker.exists())

    def test_interrupted_lock_attempt_is_retried(self):
        import errno
        import fcntl

        self.folder.mkdir(mode=0o700)
        original = fcntl.flock
        attempts = []

        def interrupt(fd, flags):
            attempts.append(flags)
            if len(attempts) == 1:
                raise InterruptedError(errno.EINTR, "interrupted lock")
            return original(fd, flags)

        with patch.object(fcntl, "flock", side_effect=interrupt), \
                patch.object(time, "sleep") as sleep:
            self.call("installed", "absent", PAYLOAD, current=AFTER)
        sleep.assert_called_once_with(0.1)
        self.assertEqual(len(attempts), 2)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_brief_lock_overlap_is_waited_out(self):
        import fcntl
        self.folder.mkdir(mode=0o700)
        fd = os.open(self.folder, os.O_DIRECTORY | os.O_RDONLY)
        try:
            with patch.object(time, "sleep", side_effect=lambda _: fcntl.flock(fd, fcntl.LOCK_UN)) as sleep:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                self.call("missing")
                fcntl.flock(fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
                self.call("installed", "absent", PAYLOAD, current=AFTER)
            self.assertEqual(sleep.call_count, 2)
        finally:
            os.close(fd)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_check_never_offers_a_write_the_folder_would_refuse(self):
        if os.geteuid() == 0:
            self.skipTest("root bypasses folder permissions")
        self.home.chmod(0o500)
        self.call("unsafe")
        self.call("unsafe", "absent", PAYLOAD)
        self.home.chmod(0o700)
        self.folder.mkdir(mode=0o500)
        self.call("unsafe")
        self.call("unsafe", "absent", PAYLOAD)
        self.folder.rmdir()
        self.prior()
        self.folder.chmod(0o500)
        self.call("unsafe")
        self.call("unsafe", BEFORE, PAYLOAD)
        self.call("current", current=BEFORE, sha=BEFORE)
        self.folder.chmod(0o700)
        self.call("different", current=BEFORE)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_a_folder_that_refuses_writes_says_which_one_to_fix(self):
        def check(shown, expected):
            for request in ((), (expected, PAYLOAD)):
                stream = io.StringIO()
                with redirect_stderr(stream), patch.object(os, "access", return_value=False):
                    self.call("unsafe", *request)
                self.assertEqual(stream.getvalue(),
                                 f"{shown} must be writable by you and not on a read-only disk; fix it, then retry\n")

        check("~", "absent")
        self.assertFalse(self.folder.exists())
        self.prior()
        check("~/spool-home", BEFORE)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.call("different", current=BEFORE)

    def test_upgrade_checks_write_access_before_scanning_workers(self):
        self.prior()
        self.at_work.return_value = True
        with patch.object(os, "access", return_value=False):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.at_work.assert_not_called()
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_first_install_checks_write_access_before_scanning_workers(self):
        self.at_work.return_value = True
        with patch.object(os, "access", return_value=False):
            self.call("unsafe", "absent", PAYLOAD)
        self.at_work.assert_not_called()
        self.assertFalse(self.folder.exists())

    def test_special_files_links_permissions_and_sizes(self):
        together.outside(self, "A program that runs as its owner")
        self.prior()
        for mode in (0o620, 0o602, 0o4600, 0o200):
            self.worker.chmod(mode)
            self.call("unsafe")
        self.worker.chmod(0o600)
        for data in (b"", b"!" * (peer.LIMIT + 1)):
            self.worker.write_bytes(data)
            self.call("unsafe")
        self.worker.write_bytes(OLD)
        other = self.home / "unrelated"
        os.link(self.worker, other)
        self.call("unsafe", BEFORE, PAYLOAD)
        self.worker.unlink()
        self.worker.symlink_to(other)
        self.call("unsafe", BEFORE, PAYLOAD)
        self.worker.unlink()
        os.mkfifo(self.worker)
        self.call("unsafe")
        self.worker.unlink()
        self.worker.mkdir()
        self.call("unsafe")
        self.assertEqual(other.read_bytes(), OLD)
        self.assertFalse(self.backup.exists())

    def test_conflicting_backup_is_never_overwritten(self):
        self.prior()
        self.backup.write_bytes(b"existing")
        self.call("unsafe")
        self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(self.backup.read_bytes(), b"existing")
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_a_conflicting_backup_says_which_file_to_move(self):
        self.prior()
        self.backup.write_bytes(b"existing")
        stream = io.StringIO()
        with redirect_stderr(stream):
            self.call("unsafe")
        self.assertEqual(stream.getvalue(),
                         f"~/spool-home/.worker-{BEFORE}.bak differs from worker.py; move it elsewhere, then retry\n")
        self.backup.rename(self.home / "kept")
        self.call("different", current=BEFORE)

    def test_an_unsafe_file_says_which_one_to_fix(self):
        self.prior()
        # Others can write the first. Its owner cannot read the second.
        for mode in (0o664, 0o200):
            self.worker.chmod(mode)
            stream = io.StringIO()
            with redirect_stderr(stream):
                self.call("unsafe")
            self.assertEqual(stream.getvalue(),
                             "~/spool-home/worker.py must be a file of 1 byte to 1 MiB with one link and no special "
                             "mode bits, that you own and can read and only you can write; fix it or move it "
                             "elsewhere, then retry\n")
        self.worker.chmod(0o600)
        self.call("different", current=BEFORE)

    def test_an_unsafe_folder_says_which_one_to_fix(self):
        self.prior()
        for path, shown in ((self.home, "~"), (self.folder, "~/spool-home")):
            path.chmod(0o770)
            stream = io.StringIO()
            with redirect_stderr(stream):
                self.call("unsafe")
            self.assertEqual(stream.getvalue(),
                             f"{shown} must be a folder with no setuid bit, that you own and can read and enter "
                             "and only you can write; fix it, then retry\n")
            path.chmod(0o700)
        self.call("different", current=BEFORE)

    def test_a_folder_that_cannot_be_opened_says_which_one_to_fix(self):
        def check(shown):
            stream = io.StringIO()
            with redirect_stderr(stream):
                self.call("unsafe")
            self.assertEqual(stream.getvalue(),
                             f"{shown} must be a folder with no setuid bit, that you own and can read and enter "
                             "and only you can write; fix it, then retry\n")

        other = self.home / "other"
        other.mkdir()
        self.folder.symlink_to(other)
        check("~/spool-home")
        self.folder.unlink()
        self.folder.write_bytes(b"mine")
        check("~/spool-home")
        self.assertEqual(self.folder.read_bytes(), b"mine")
        self.folder.unlink()
        self.folder.mkdir()
        for path, shown in ((self.folder, "~/spool-home"), (self.home, "~")):
            path.chmod(0o300)
            try:
                check(shown)
            finally:
                path.chmod(0o700)
        self.call("missing")

    def test_a_folder_open_refused_with_eperm_says_which_one_to_fix(self):
        import errno

        self.prior()
        original = os.open

        def denied(path, flags, mode=0o777, *, dir_fd=None):
            if path == peer.FOLDER and dir_fd is not None:
                raise PermissionError(errno.EPERM, "private diagnostic")
            return original(path, flags, mode, dir_fd=dir_fd)

        stream = io.StringIO()
        with redirect_stderr(stream), patch.object(os, "open", denied):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(stream.getvalue(),
                         "~/spool-home must be a folder with no setuid bit, that you own and can read and enter "
                         "and only you can write; fix it, then retry\n")
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])
        self.at_work.assert_not_called()
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)

    def test_conflicting_backup_is_reported_before_scanning_workers(self):
        self.prior()
        self.backup.write_bytes(b"existing")
        self.at_work.return_value = True
        self.call("changed", BEFORE, PAYLOAD)
        self.at_work.assert_not_called()
        self.assertEqual(self.backup.read_bytes(), b"existing")
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_conflicting_backup_leaves_the_fence_alone(self):
        self.prior()
        fence = self.fence(b"old fence", b"old fence")
        self.backup.write_bytes(b"existing")
        self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(fence.read_bytes(), b"old fence")
        self.assertEqual(self.backup.read_bytes(), b"existing")
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, fence})

    def test_changed_directory_does_not_redirect_or_leave_an_install(self):
        self.folder.mkdir()
        displaced = self.home / "displaced"
        original = peer.move

        def race(fd, src, dest, exchange):
            if dest == "worker.py":
                self.folder.rename(displaced)
                self.folder.mkdir()
                self.worker.write_bytes(b"unrelated")
            original(fd, src, dest, exchange)

        with patch.object(peer, "move", race):
            self.call("changed", "absent", PAYLOAD)
        self.assertEqual(list(displaced.iterdir()), [])
        self.assertEqual(self.worker.read_bytes(), b"unrelated")

    def test_fence_changed_during_worker_publication_restores_original(self):
        self.prior()
        fence = self.fence(b"old fence", b"old fence")
        original = peer.move

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "worker.py":
                fence.write_bytes(b"concurrent fence")

        with patch.object(peer, "move", race):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(fence.read_bytes(), b"concurrent fence")
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, fence})

    def test_current_fence_changed_during_upgrade_restores_original(self):
        self.prior()
        fence = self.fence(b"new fence")
        original = peer.move

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "worker.py":
                fence.write_bytes(b"concurrent fence")

        with patch.object(peer, "move", race):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(fence.read_bytes(), b"concurrent fence")
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, fence})

    def test_backup_changed_during_upgrade_restores_original(self):
        self.prior()
        original = peer.move

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "worker.py":
                self.backup.write_bytes(b"concurrent")

        with patch.object(peer, "move", race):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), b"concurrent")
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_worker_changed_during_upgrade_is_moved_aside_in_rollback(self):
        self.prior()
        original = peer.move

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "worker.py":
                self.worker.write_bytes(b"concurrent edit")

        with patch.object(peer, "move", race):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), OLD)
        stages = [path for path in self.folder.iterdir() if path.name.startswith(".worker-stage-")]
        self.assertEqual(len(stages), 1)
        self.assertEqual(stages[0].read_bytes(), b"concurrent edit")
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, *stages})
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(stages[0].read_bytes(), b"concurrent edit")
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_worker_changed_without_a_stamp_change_is_kept_in_rollback(self):
        self.prior()
        edited = b"x" * len(NEW)
        original = peer.move

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "worker.py":
                before = self.worker.stat()
                self.worker.write_bytes(edited)
                os.utime(self.worker, ns=(before.st_atime_ns, before.st_mtime_ns))

        with patch.object(peer, "move", race):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), OLD)
        stages = [path for path in self.folder.iterdir() if path.name.startswith(".worker-stage-")]
        self.assertEqual(len(stages), 1)
        self.assertEqual(stages[0].read_bytes(), edited)

    def test_retries_that_meet_the_same_edit_keep_one_copy_of_it(self):
        self.prior()
        original = peer.move
        edit = b"concurrent edit"

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "worker.py":
                self.worker.write_bytes(edit)

        def kept():
            return sorted((path.read_bytes(), stat.S_IMODE(path.stat().st_mode))
                          for path in self.folder.glob(".worker-stage-*"))

        retries = 10
        with patch.object(peer, "move", race):
            for _ in range(retries):
                self.call("changed", BEFORE, PAYLOAD)
                self.assertEqual(self.worker.read_bytes(), OLD)
            self.assertEqual(kept(), [(b"concurrent edit", 0o600)])
            self.assertGreaterEqual(retries, 10 * len(kept()))
            # Other bytes of the same length are another edit.
            edit = b"different edit!"
            self.call("changed", BEFORE, PAYLOAD)
        both = [(b"concurrent edit", 0o600), (b"different edit!", 0o600)]
        self.assertEqual(kept(), both)
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(kept(), both)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)

    def test_racing_creation_and_last_instant_swap_preserve_other_writer(self):
        self.folder.mkdir()
        original = peer.move

        def race(fd, src, dest, exchange):
            if dest == "worker.py":
                self.worker.write_bytes(b"concurrent")
            original(fd, src, dest, exchange)

        with patch.object(peer, "move", race):
            self.call("changed", "absent", PAYLOAD)
            self.assertEqual(self.worker.read_bytes(), b"concurrent")
            self.worker.write_bytes(OLD)
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), b"concurrent")
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_readback_failure_rolls_back_and_retains_recovery_copy(self):
        self.prior()
        original = peer.read

        def readback(fd, name):
            value = original(fd, name)
            if name == "worker.py" and value[1] == NEW:
                raise OSError("private diagnostic")
            return value

        original_sync = os.fsync
        folder = self.folder.stat()
        synced = []

        def sync(fd):
            if os.path.samestat(os.fstat(fd), folder):
                synced.append(self.worker.read_bytes())
            original_sync(fd)

        with patch.object(peer, "read", readback), patch.object(os, "fsync", sync):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(synced, [OLD, OLD])  # Backup publication, then worker rollback.
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(stat.S_IMODE(self.worker.stat().st_mode), 0o755)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_interrupted_upgrade_resumes_with_its_own_backup(self):
        self.prior()
        original = peer.move

        def interrupt(fd, src, dest, exchange):
            if dest == "worker.py":
                raise OSError("private diagnostic")
            original(fd, src, dest, exchange)

        with patch.object(peer, "move", interrupt):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.call("different", current=BEFORE)
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_interrupt_after_swap_restores_old_worker_and_can_retry(self):
        self.prior()
        original = peer.read

        def interrupt(fd, name):
            value = original(fd, name)
            if name == "worker.py" and value[1] == NEW:
                raise KeyboardInterrupt()
            return value

        with patch.object(peer, "read", interrupt):
            with self.assertRaises(KeyboardInterrupt):
                self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_interrupt_as_rename_returns_is_undone_and_can_retry(self):
        original = peer.move

        def interrupt(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "worker.py":
                raise KeyboardInterrupt()

        with patch.object(peer, "move", interrupt):
            with self.assertRaises(KeyboardInterrupt):
                self.call("unsafe", "absent", PAYLOAD)
            self.assertEqual(list(self.folder.iterdir()), [])
            self.worker.write_bytes(OLD)
            self.worker.chmod(0o755)
            with self.assertRaises(KeyboardInterrupt):
                self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_first_install_syncs_home_before_publishing_and_on_retry(self):
        original = os.fsync
        home = self.home.stat()
        synced = []

        def sync(fd):
            if os.path.samestat(os.fstat(fd), home):
                synced.append(self.worker.exists())
                if len(synced) == 1:
                    raise OSError("private diagnostic")
            original(fd)

        with patch.object(os, "fsync", sync):
            self.call("unsafe", "absent", PAYLOAD)
            self.assertEqual(list(self.folder.iterdir()), [])
            self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual(synced, [False, False])
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_reused_backup_is_synced_before_replacing_worker(self):
        self.prior()
        self.backup.write_bytes(OLD)
        self.backup.chmod(0o600)
        original = os.fsync
        folder = self.folder.stat()
        synced = []

        def sync(fd):
            if os.path.samestat(os.fstat(fd), folder):
                synced.append(self.worker.read_bytes())
                if len(synced) == 1:
                    raise OSError("private diagnostic")
            original(fd)

        with patch.object(os, "fsync", sync):
            self.call("unsafe", BEFORE, PAYLOAD)
            self.assertEqual(self.worker.read_bytes(), OLD)
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(synced, [OLD, OLD, NEW])
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_reused_backup_file_is_synced_before_replacing_worker(self):
        self.prior()
        self.backup.write_bytes(OLD)
        self.backup.chmod(0o600)
        original = os.fsync
        backup = self.backup.stat()
        synced = []

        def sync(fd):
            if os.path.samestat(os.fstat(fd), backup):
                synced.append(self.worker.read_bytes())
            original(fd)

        with patch.object(os, "fsync", sync):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(synced, [OLD])

    def test_new_backup_changed_during_sync_is_not_trusted(self):
        self.prior()
        original = os.fsync
        folder = self.folder.stat()
        changed = []

        def sync(fd):
            if os.path.samestat(os.fstat(fd), folder) and self.backup.exists() and not changed:
                backup = self.backup.stat()
                self.backup.write_bytes(b'x' * len(OLD))
                os.utime(self.backup, ns=(backup.st_atime_ns, backup.st_mtime_ns))
                changed.append(True)
            original(fd)

        with patch.object(os, "fsync", sync):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(changed, [True])
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), b'x' * len(OLD))

    def test_reused_backup_changed_during_sync_is_not_trusted(self):
        self.prior()
        self.backup.write_bytes(OLD)
        self.backup.chmod(0o600)
        original = os.fsync
        backup = self.backup.stat()

        def sync(fd):
            if os.path.samestat(os.fstat(fd), backup):
                self.backup.write_bytes(b'x' * len(OLD))
                os.utime(self.backup, ns=(backup.st_atime_ns, backup.st_mtime_ns))
            original(fd)

        with patch.object(os, "fsync", sync):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), b'x' * len(OLD))

    def test_reused_backup_is_made_private(self):
        self.prior()
        self.worker.chmod(0o600)
        self.backup.write_bytes(OLD)
        self.backup.chmod(0o644)
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(stat.S_IMODE(self.backup.stat().st_mode), 0o600)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_a_loose_backup_is_not_copied_to_change_its_mode(self):
        self.prior()
        self.backup.write_bytes(OLD)
        self.backup.chmod(0o644)
        original = peer.publish
        copied = []

        def count(folder, name, payload, previous, guard):
            if name == self.backup.name:
                copied.append(len(payload))
            return original(folder, name, payload, previous, guard)

        with patch.object(peer, "publish", count):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(copied, [])
        self.assertEqual(stat.S_IMODE(self.backup.stat().st_mode), 0o600)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_a_read_only_backup_is_made_private_and_writable(self):
        self.prior()
        self.backup.write_bytes(OLD)
        self.backup.chmod(0o400)
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(stat.S_IMODE(self.backup.stat().st_mode), 0o600)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_stage_name_collision_retries_without_overwriting(self):
        self.folder.mkdir(mode=0o700)
        stage = self.folder / f".worker-stage-{'0' * 32}"
        stage.write_bytes(b"earlier attempt")
        fd = os.open(self.folder, os.O_DIRECTORY | os.O_RDONLY)
        try:
            with patch.object(peer.secrets, "token_hex", side_effect=["0" * 32, "1" * 32]):
                peer.publish(fd, peer.WORKER, NEW, None, lambda: None)
        finally:
            os.close(fd)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(stage.read_bytes(), b"earlier attempt")
        self.assertEqual(set(self.folder.iterdir()), {self.worker, stage})

    def test_stage_cleanup_keeps_an_edit_with_unchanged_metadata(self):
        self.folder.mkdir(mode=0o700)
        edited = b"x" * len(NEW)
        stages = []

        def guard():
            stage = next(self.folder.iterdir())
            before = stage.stat()
            stage.write_bytes(edited)
            os.utime(stage, ns=(before.st_atime_ns, before.st_mtime_ns))
            self.assertEqual(peer.stamp(stage.stat()), peer.stamp(before))
            stages.append(stage)
            raise peer.Changed()

        fd = os.open(self.folder, os.O_DIRECTORY | os.O_RDONLY)
        try:
            with self.assertRaises(peer.Changed):
                peer.publish(fd, peer.WORKER, NEW, None, guard)
        finally:
            os.close(fd)
        self.assertFalse(self.worker.exists())
        kept = stages[0].with_name(stages[0].name + ".changed")
        self.assertEqual(list(self.folder.iterdir()), [kept])
        self.assertEqual(kept.read_bytes(), edited)

    def test_a_late_edit_of_the_old_worker_survives_pruning(self):
        self.prior()
        original = os.fsync
        folder = self.folder.stat()

        def sync(fd):
            if os.path.samestat(os.fstat(fd), folder) and self.worker.read_bytes() == NEW:
                next(self.folder.glob(".worker-stage-*")).write_bytes(b"late edit")
            original(fd)

        with patch.object(os, "fsync", sync):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        kept = [path.read_bytes() for path in self.folder.glob(".worker-stage-*.changed")]
        self.assertEqual(kept, [b"late edit"])

    def test_an_edit_during_the_cleanup_read_survives_the_next_upgrade(self):
        self.prior()
        original = os.open
        opened = []

        def race(path, flags, mode=0o777, *, dir_fd=None):
            if dir_fd is not None and path.startswith(".worker-stage-") and self.worker.read_bytes() == NEW:
                opened.append(path)
                # The first read verifies the swap. The second one is the cleanup.
                if len(opened) == 2:
                    (self.folder / path).write_bytes(b"late edit")
            return original(path, flags, mode, dir_fd=dir_fd)

        with patch.object(os, "open", race):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertGreaterEqual(len(opened), 2)
        self.call("upgraded", AFTER, OLD.hex(), current=BEFORE, backup=AFTER, sha=BEFORE)
        kept = [(path.read_bytes(), stat.S_IMODE(path.stat().st_mode))
                for path in self.folder.glob(".worker-stage-*")]
        self.assertEqual(kept, [(b"late edit", 0o600)])

    def test_a_late_edit_of_a_loose_worker_is_kept_private(self):
        self.prior()
        original = os.fsync
        folder = self.folder.stat()

        def sync(fd):
            if os.path.samestat(os.fstat(fd), folder) and self.worker.read_bytes() == NEW:
                stage = next(self.folder.glob(".worker-stage-*"))
                self.assertEqual(stat.S_IMODE(stage.stat().st_mode), 0o755)
                stage.write_bytes(b"late edit")
            original(fd)

        with patch.object(os, "fsync", sync):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        kept = [(path.read_bytes(), stat.S_IMODE(path.stat().st_mode))
                for path in self.folder.glob(".worker-stage-*.changed")]
        self.assertEqual(kept, [(b"late edit", 0o600)])

    def test_a_loose_edit_of_the_new_worker_is_kept_private_in_rollback(self):
        self.prior()
        original = peer.move

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "worker.py":
                self.worker.write_bytes(b"concurrent edit")
                self.worker.chmod(0o644)

        with patch.object(peer, "move", race):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        kept = [(path.read_bytes(), stat.S_IMODE(path.stat().st_mode))
                for path in self.folder.glob(".worker-stage-*.changed")]
        self.assertEqual(kept, [(b"concurrent edit", 0o600)])

    def test_an_incomplete_stage_file_is_removed(self):
        self.prior()
        original = os.fdopen

        class Partial(io.BufferedWriter):
            def write(self, data):
                super().write(data[:10])
                self.flush()
                raise OSError("private diagnostic")

        def partial(fd, mode):
            return Partial(io.FileIO(fd, "w")) if mode == "wb" else original(fd, mode)

        for name, failure in (("fchmod", OSError("private diagnostic")), ("fdopen", partial)):
            with self.subTest(name=name):
                with patch.object(os, name, side_effect=failure) as failed:
                    self.call("unsafe", BEFORE, PAYLOAD)
                failed.assert_called()
                self.assertEqual(self.worker.read_bytes(), OLD)
                self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_closing_a_failed_stage_file_writes_nothing_more(self):
        self.prior()
        original = os.fdopen
        failed = []

        class Interrupted(io.BufferedWriter):
            def flush(self):
                if not failed:
                    failed.append(True)
                    raise OSError("private diagnostic")
                super().flush()

        def interrupted(fd, mode):
            return Interrupted(io.FileIO(fd, "w")) if mode == "wb" else original(fd, mode)

        with patch.object(os, "fdopen", side_effect=interrupted):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(failed, [True])
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_stage_write_failure_leaves_old_worker(self):
        self.prior()
        with patch.object(os, "fsync", side_effect=OSError("private diagnostic")):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_a_full_disk_says_how_to_recover(self):
        import errno

        self.prior()
        for code in (errno.ENOSPC, errno.EDQUOT):
            stream = io.StringIO()
            with redirect_stderr(stream), patch.object(os, "fsync", side_effect=OSError(code, "private diagnostic")):
                self.call("unsafe", BEFORE, PAYLOAD)
            self.assertEqual(stream.getvalue(), "no disk space for the worker; free space or quota, then retry\n")
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_a_full_disk_during_rename_says_how_to_recover(self):
        import ctypes
        import errno

        self.prior()
        for code in (errno.ENOSPC, errno.EDQUOT):
            def rename(*args):
                ctypes.set_errno(code)
                return -1

            stream = io.StringIO()
            with redirect_stderr(stream), patch.dict(peer.RENAME, {sys.platform: (None, rename, 1)}, clear=True):
                self.call("unsafe", BEFORE, PAYLOAD)
            self.assertEqual(stream.getvalue(), "no disk space for the worker; free space or quota, then retry\n")
            self.assertEqual(self.worker.read_bytes(), OLD)
            self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_a_disk_without_safe_renames_says_how_to_recover(self):
        import ctypes
        import errno

        self.prior()
        for code in (errno.EINVAL, errno.ENOSYS, errno.ENOTSUP):
            def rename(*args):
                ctypes.set_errno(code)
                return -1

            stream = io.StringIO()
            with redirect_stderr(stream), patch.dict(peer.RENAME, {sys.platform: (None, rename, 1)}, clear=True):
                self.call("unsafe", BEFORE, PAYLOAD)
            self.assertEqual(stream.getvalue(),
                             "the disk or system under ~/spool-home cannot rename without overwriting; "
                             "use a local disk and a current system, then retry\n")
            self.assertEqual(self.worker.read_bytes(), OLD)
            self.assertEqual(list(self.folder.iterdir()), [self.worker])
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_unremovable_stage_file_does_not_fail_a_completed_upgrade(self):
        self.prior()
        original = os.unlink

        def denied(path, *, dir_fd=None):
            if path.startswith(".worker-stage-"):
                raise PermissionError(path)
            original(path, dir_fd=dir_fd)

        with patch.object(os, "unlink", denied):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)

    def test_stage_lookup_failure_does_not_fail_a_completed_install(self):
        original = peer.lookup

        def denied(fd, name):
            item = original(fd, name)
            if name.startswith(".worker-stage-") and item is None and self.worker.exists():
                raise PermissionError("private diagnostic")
            return item

        with patch.object(peer, "lookup", denied):
            self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_already_removed_stage_file_does_not_fail_cleanup(self):
        self.prior()
        original = os.unlink

        def vanished(path, *, dir_fd=None):
            original(path, dir_fd=dir_fd)
            raise FileNotFoundError(path)

        with patch.object(os, "unlink", vanished):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_repeated_upgrades_keep_only_the_latest_backup(self):
        self.prior()
        current = BEFORE
        for step in range(12):
            data = f"raise RuntimeError('worker {step}')\n".encode()
            sha = hashlib.sha256(data).hexdigest()
            self.call("upgraded", current, data.hex(), current=sha, backup=current, sha=sha)
            previous, current = current, sha
        backups = [path.name for path in self.folder.iterdir() if path.name.endswith(".bak")]
        self.assertEqual(backups, [f".worker-{previous}.bak"])

    def test_unremovable_old_backup_does_not_fail_a_completed_upgrade(self):
        self.prior()
        old_backup = self.folder / f".worker-{'0' * 64}.bak"
        old_backup.write_bytes(b"old")
        original = os.unlink

        def denied(path, *, dir_fd=None):
            if path == old_backup.name:
                raise PermissionError(path)
            original(path, dir_fd=dir_fd)

        with patch.object(os, "unlink", denied):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertTrue(old_backup.exists())

    def test_prune_scan_failure_does_not_fail_a_completed_upgrade(self):
        self.prior()
        with patch.object(os, "scandir", side_effect=OSError("private diagnostic")):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_an_older_backup_changed_after_the_scan_is_kept(self):
        self.prior()
        older = self.folder / f".worker-{'0' * 64}.bak"
        older.write_bytes(b"older")
        original = peer.move

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == peer.WORKER:
                before = older.stat()
                older.write_bytes(b"edited recovery copy")
                os.utime(older, ns=(before.st_atime_ns, before.st_mtime_ns))

        with patch.object(peer, "move", race):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(older.read_bytes(), b"edited recovery copy")
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)

    def test_a_failed_upgrade_keeps_an_older_backup(self):
        self.prior()
        older_backup = self.folder / f".worker-{'0' * 64}.bak"
        older_backup.write_bytes(b"older")
        original = peer.move

        def interrupt(fd, src, dest, exchange):
            if dest == "worker.py":
                raise OSError("private diagnostic")
            original(fd, src, dest, exchange)

        with patch.object(peer, "move", interrupt):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(older_backup.read_bytes(), b"older")
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, older_backup})

    def test_first_install_checks_workers_before_and_after_creating_the_folder(self):
        def idle():
            self.assertEqual(self.folder.exists(), self.at_work.call_count == 2)
            return False

        self.at_work.side_effect = idle
        self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual(self.at_work.call_count, 2)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_worker_starting_after_folder_creation_stops_first_install(self):
        self.at_work.side_effect = [False, True]
        self.call("busy", "absent", PAYLOAD)
        self.assertEqual(self.at_work.call_count, 2)
        self.assertEqual(list(self.folder.iterdir()), [])

    def test_busy_first_install_does_not_create_folder(self):
        self.at_work.return_value = True
        self.call("missing")
        self.call("busy", "absent", PAYLOAD)
        self.assertFalse(self.folder.exists())

    def test_a_stage_file_left_by_a_killed_install_is_removed(self):
        self.folder.mkdir(mode=0o700)
        stage = self.folder / f".worker-stage-{'0' * 32}"
        stage.write_bytes(b"half a worker")
        self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])
        self.worker.write_bytes(OLD)
        stage.write_bytes(b"half a worker")
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_repeatedly_killed_installs_keep_only_one_stage_file(self):
        import signal

        source = Path(peer.__file__).read_text(encoding="utf-8")
        line = ("works = lambda: False\n"
                "move = lambda *args: os.kill(os.getpid(), signal.SIGKILL)\n"
                f"main({AFTER!r}, 'absent', {PAYLOAD!r})")
        kills = 10
        for _ in range(kills):
            child = subprocess.run([sys.executable, "-I", "-S", "-"], input=source + "\n" + line,
                                   capture_output=True, text=True, timeout=10, cwd=self.home)
            self.assertEqual((child.returncode, child.stderr), (-signal.SIGKILL, ""))
        left = list(self.folder.iterdir())
        self.assertEqual([path.read_bytes() for path in left], [NEW])
        self.assertGreaterEqual(kills, 10 * len(left))
        self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_installing_without_a_worker_keeps_an_orphaned_backup(self):
        self.folder.mkdir(mode=0o700)
        self.backup.write_bytes(OLD)
        self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})
        self.assertEqual(self.backup.read_bytes(), OLD)

    def test_works_uses_fixed_ps_path_not_env_path(self):
        with patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, b"")) as run:
            self.assertFalse(self.works())
        self.assertEqual(run.call_args.args[0][0], "/bin/ps")

    def test_ps_cannot_inherit_environment_secrets(self):
        with patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, b"")) as run:
            self.assertFalse(self.works())
        self.assertEqual(run.call_args.kwargs["env"], {})

    def test_ps_only_scans_processes_of_this_account(self):
        empty = subprocess.CompletedProcess([], 0, b"")
        with patch.object(peer.sys, "platform", "darwin"):
            with patch.object(peer.subprocess, "run", return_value=empty) as run:
                self.assertFalse(self.works())
        self.assertEqual(run.call_args.args[0][1], "-xww")

    def test_linux_process_entries_of_other_accounts_are_not_read(self):
        worker = b"spool-home/worker.py"
        opened = {}

        class Cmdline:
            def __init__(self, path):
                self.path = path
                self.reads = 0

            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

            def fileno(self):
                return int(self.path.split("/")[2])

            def read(self, size=-1):
                self.reads += 1
                return worker[:size] if size >= 0 else worker

        def cmdline(path, *args, **kwargs):
            opened[path] = Cmdline(path)
            return opened[path]

        def owner(fd):
            uid = os.geteuid() + (2 if fd == 1 else 0)
            return os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, uid, 0, 0, 0, 0, 0))

        with patch.object(peer.sys, "platform", "linux"):
            with patch.object(peer.os, "listdir", return_value=["1", "2"]):
                with patch.object(os, "fstat", side_effect=owner):
                    with patch("builtins.open", side_effect=cmdline):
                        self.assertTrue(self.works())
        foreign = opened["/proc/1/cmdline"]
        own = opened["/proc/2/cmdline"]
        self.assertEqual((foreign.reads, own.reads), (0, 1))

    def test_ps_distinguishes_worker_paths_from_similar_names(self):
        with patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run") as run:
            for args, busy in ((b"python spool-home/worker.py.bak\n", False),
                               (b"python /home/me/other-spool-home/worker.py\n", False),
                               (b"python spool-home/worker.py\n", True),
                               (b"python spool-home//worker.py\n", True),
                               (b"python /home/me/spool-home/./worker.py --once\n", True),
                               (b"python /home/me/spool-home/worker.py --once\n", True)):
                with self.subTest(args=args):
                    run.return_value = subprocess.CompletedProcess([], 0, args)
                    self.assertEqual(self.works(), busy)

    def test_ps_builds_one_suffix_for_many_arguments(self):
        suffixes = []

        class Name(bytes):
            def __radd__(self, prefix):
                suffixes.append(prefix)
                return prefix + bytes(self)

        items = [b"python"] + [b"other-spool-home/worker.py"] * 18 + [b"/home/me/spool-home/worker.py"]
        args = b" ".join(items) + b"\n"
        with patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, args)), \
                patch.object(peer.os, "fsencode", return_value=Name(b"spool-home/worker.py")):
            self.assertTrue(self.works())
        self.assertEqual(suffixes, [b"/"])
        self.assertGreaterEqual(len(items), 10 * len(suffixes))

    def test_ps_normalizes_only_possible_worker_arguments(self):
        worker = b"/home/me/spool-home//worker.py"
        args = b"python " + b"/tmp/./other.py " * 20 + worker + b"\n"
        with patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, args)), \
                patch.object(peer.os.path, "normpath", wraps=os.path.normpath) as normalize:
            self.assertTrue(self.works())
        normalize.assert_called_once_with(worker)

    def test_ps_process_scan_reuses_the_last_normalized_argument(self):
        commands = [(b"python", b"other-spool-home/worker.py")] * 30
        commands.append((b"python", b"/home/me/spool-home//worker.py"))
        args = b"\n".join(b" ".join(command) for command in commands) + b"\n"
        with patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, args)), \
                patch.object(peer.os.path, "normpath", wraps=os.path.normpath) as normalize:
            self.assertTrue(self.works())
        self.assertEqual(normalize.call_count, 2)
        self.assertGreaterEqual(len(commands), 10 * normalize.call_count)

    def test_ps_process_scan_reuses_alternating_normalized_arguments(self):
        commands = [b"python other-spool-home/worker.py",
                    b"python /tmp/worker.py"] * 20
        commands.append(b"python /home/me/spool-home//worker.py")
        args = b"\n".join(commands) + b"\n"
        with patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, args)), \
                patch.object(peer.os.path, "normpath", wraps=os.path.normpath) as normalize:
            self.assertTrue(self.works())
        self.assertEqual(normalize.call_count, 3)
        self.assertGreaterEqual(len(commands), 10 * normalize.call_count)

    def test_ps_process_scan_compares_a_repeated_argument_once(self):
        checked = []
        original = os.path.normpath

        class Normalized(bytes):
            def endswith(self, suffix):
                checked.append(bytes(self))
                return super().endswith(suffix)

        commands = [b"python other-spool-home/worker.py"] * 20
        commands.append(b"python /home/me/spool-home/worker.py")
        output = subprocess.CompletedProcess([], 0, b"\n".join(commands) + b"\n")
        with patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", return_value=output), \
                patch.object(peer.os.path, "normpath", side_effect=lambda arg: Normalized(original(arg))):
            self.assertTrue(self.works())
        self.assertEqual(len(checked), 2)
        self.assertGreaterEqual(len(commands), 10 * len(checked))

    def test_ps_output_is_not_truncated_where_a_worker_can_be_hidden(self):
        line = b"python " + b"x" * 200 + b" spool-home/worker.py\n"

        def run(command, **kwargs):
            wide = "ww" in "".join(command[1:4])
            shown = line if wide else line[:80] + b"\n"
            return subprocess.CompletedProcess(command, 0, shown)

        with patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", side_effect=run):
            self.assertTrue(self.works())

    def test_pruning_many_stale_files_does_not_stat_each_one(self):
        self.prior()
        stale = set()
        for step in range(20):
            for name in (f".worker-stage-{step:032x}", f".worker-{step:064x}.bak"):
                (self.folder / name).write_bytes(b"stale")
                stale.add(name)
        keep = self.folder / f".worker-stage-{'f' * 32}"
        keep.mkdir()
        original = peer.lookup
        lookups = []

        def count(fd, name):
            lookups.append(name)
            return original(fd, name)

        with patch.object(peer, "lookup", count):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        # Only backups need a second check after publication; stages are removed during the scan.
        self.assertEqual(sorted(name for name in lookups if name in stale),
                         sorted(name for name in stale if name.endswith(".bak")))
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, keep})

    def test_first_install_with_fence_syncs_home_before_publishing_fence(self):
        fence = self.fence()
        original = os.fsync
        home = self.home.stat()
        synced = []

        def sync(fd):
            if os.path.samestat(os.fstat(fd), home):
                synced.append((fence.exists(), self.worker.exists()))
                if len(synced) == 1:
                    raise OSError("private diagnostic")
            original(fd)

        with patch.object(os, "fsync", sync):
            self.call("unsafe", "absent", PAYLOAD)
            self.assertEqual(list(self.folder.iterdir()), [])
            self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual(synced, [(False, False), (False, False)])
        self.assertEqual(fence.read_bytes(), b"new fence")
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, fence})

    def test_a_malformed_older_fence_list_is_unsafe_during_check(self):
        self.prior()
        fence_data = b"new fence"
        pin = hashlib.sha256(fence_data).hexdigest()
        old = hashlib.sha256(b"old fence").hexdigest()
        (self.folder / "fence.py").write_bytes(b"old fence")
        for older in (1, old, [old.upper()], ["not-a-digest"], [1]):
            with patch.object(peer, "FENCE", (pin, older, fence_data.hex())):
                self.call("unsafe", sha=BEFORE)

    def test_an_incomplete_fence_record_is_unsafe_during_check(self):
        self.prior()
        for bad in ((None, (), ""), ("", (), ""), (), False):
            with patch.object(peer, "FENCE", bad):
                self.call("unsafe", sha=BEFORE)

    def test_fence_validation_uses_unpacked_values(self):
        class Indexed(tuple):
            def __getitem__(self, index):
                return 1

        data = b"new fence"
        record = Indexed((hashlib.sha256(data).hexdigest(), [], data.hex()))
        with patch.object(peer, "FENCE", record):
            self.call("missing")

    def test_malformed_fence_never_creates_directories(self):
        for bad in ((AFTER, (), OLD.hex()), (AFTER, (), "xyz"), (AFTER, (), ""),
                    (AFTER.upper(), (), PAYLOAD), (AFTER, (), PAYLOAD.upper())):
            with patch.object(peer, "FENCE", bad):
                self.call("unsafe", "absent", PAYLOAD)
        self.assertEqual(list(self.home.iterdir()), [])

    def test_malformed_fence_is_rejected_before_scanning_workers(self):
        self.prior()
        self.at_work.return_value = True
        with patch.object(peer, "FENCE", (AFTER, (), "xyz")):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.at_work.assert_not_called()
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_malformed_fence_digest_is_unsafe_during_check(self):
        self.prior()
        for bad in ((AFTER.upper(), (), ""), ("not-a-digest", (), ""), (1, (), "")):
            with patch.object(peer, "FENCE", bad):
                self.call("unsafe", sha=BEFORE)

    def test_upgrade_scans_folder_once_to_prune_stale_files(self):
        self.prior()
        stage = self.folder / f".worker-stage-{'0' * 32}"
        old_backup = self.folder / f".worker-{'0' * 64}.bak"
        stage.write_bytes(b"stale")
        old_backup.write_bytes(b"old")
        original = os.scandir
        scans = 0

        def count(path):
            nonlocal scans
            scans += 1
            return original(path)

        with patch.object(os, "scandir", count):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(scans, 1)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_pruning_only_removes_stage_files_with_a_hex_token(self):
        self.prior()
        stale = self.folder / f".worker-stage-{'0' * 32}"
        stale.write_bytes(b"stale")
        keep = [
            self.folder / ".worker-stage-notes",
            self.folder / f".worker-stage-{'0' * 31}",
            self.folder / f".worker-stage-{'0' * 33}",
            self.folder / f".worker-stage-{'A' * 32}",
        ]
        for path in keep:
            path.write_bytes(b"keep")
        original = peer.DIGEST
        matched = []

        class Probe:
            def fullmatch(self, text):
                matched.append(text)
                return original.fullmatch(text)

        with patch.object(peer, "DIGEST", Probe()):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertNotIn(stale.name[14:] * 2, matched)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, *keep})
        for path in keep:
            self.assertEqual(path.read_bytes(), b"keep")

    def test_the_backup_is_not_reread_while_the_worker_is_published(self):
        self.prior()
        original = peer.read
        reads = []

        def count(fd, name):
            reads.append(name)
            return original(fd, name)

        with patch.object(peer, "read", count):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        # Look for an earlier one, verify publication, then verify after syncing.
        self.assertEqual(reads.count(self.backup.name), 3)

    def test_repeated_upgrades_do_not_lookup_a_verified_backup_again(self):
        self.prior()
        original = peer.lookup
        lookups = []

        def count(fd, name):
            if name.endswith(".bak"):
                lookups.append(name)
            return original(fd, name)

        current = BEFORE
        upgrades = 10
        with patch.object(peer, "lookup", count):
            for step in range(upgrades):
                data = f"raise RuntimeError('worker {step}')\n".encode()
                sha = hashlib.sha256(data).hexdigest()
                self.call("upgraded", current, data.hex(), current=sha, backup=current, sha=sha)
                current = sha
        # Later upgrades also verify the older backup before removing it.
        self.assertEqual(len(lookups), 9 * upgrades - 1)

    def test_the_fence_is_not_reread_while_the_backup_and_worker_are_published(self):
        self.prior()
        self.fence(b"old fence", b"old fence")
        original = peer.read
        reads = []

        def count(fd, name):
            reads.append(name)
            return original(fd, name)

        with patch.object(peer, "read", count):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        # Look for an old one, verify publication, then check what the guards will compare.
        self.assertEqual(reads.count("fence.py"), 3)

    def test_the_worker_is_not_reread_before_it_is_swapped(self):
        self.prior()
        original = peer.read
        reads = []

        def count(fd, name):
            reads.append(name)
            return original(fd, name)

        with patch.object(peer, "read", count):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        # Once to copy the old worker and once to verify the new one.
        self.assertEqual(reads.count("worker.py"), 2)

    def test_a_missing_rename_operation_says_how_to_recover(self):
        import ctypes

        self.prior()
        name = "renameatx_np" if sys.platform == "darwin" else "renameat2"
        stream = io.StringIO()
        with redirect_stderr(stream), patch.dict(peer.RENAME, clear=True), \
                patch.object(ctypes, "CDLL", return_value=object()):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(stream.getvalue(),
                         f"the system library lacks {name}, needed to rename without overwriting; "
                         "use a current system with this operation, then retry\n")
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)

    def test_a_missing_rename_operation_is_a_value_error(self):
        import ctypes
        with patch.dict(peer.RENAME, clear=True), \
                patch.object(ctypes, "CDLL", return_value=object()), \
                self.assertRaises(ValueError):
            peer.move(None, "stage", "worker.py", False)

    def test_repeated_upgrades_load_libc_once(self):
        import ctypes
        self.prior()
        current = BEFORE
        with patch.object(ctypes, "CDLL", wraps=ctypes.CDLL) as load:
            for step in range(10):
                data = f"raise RuntimeError('worker {step}')\n".encode()
                sha = hashlib.sha256(data).hexdigest()
                self.call("upgraded", current, data.hex(), current=sha, backup=current, sha=sha)
                current = sha
        self.assertLessEqual(load.call_count, 1)

    def test_guards_do_not_restat_open_directories(self):
        self.prior()
        self.fence(b"old fence", b"old fence")
        home_id = (self.home.stat().st_dev, self.home.stat().st_ino)
        folder_id = (self.folder.stat().st_dev, self.folder.stat().st_ino)
        original = os.fstat
        stats = []

        def count(fd):
            info = original(fd)
            if (info.st_dev, info.st_ino) in (home_id, folder_id):
                stats.append((info.st_dev, info.st_ino))
            return info

        with patch.object(os, "fstat", count):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(stats, [home_id, folder_id])

    def test_linux_process_scan_checks_the_clock_once_for_many_processes(self):
        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        pids = [str(pid) for pid in range(64)]
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=pids), \
                patch.object(peer.os, "fstat", return_value=info), \
                patch("builtins.open", side_effect=lambda *args, **kwargs: Cmdline(b"python\0other.py\0")), \
                patch.object(peer.time, "monotonic", wraps=time.monotonic) as clock:
            self.assertFalse(self.works())
        self.assertEqual(clock.call_count, 6)
        self.assertGreaterEqual(len(pids), 10 * clock.call_count)

    def test_linux_process_scan_checks_effective_uid_once(self):
        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        pids = [str(pid) for pid in range(1, 21)]
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=pids), \
                patch.object(peer.os, "fstat", return_value=info), \
                patch("builtins.open", side_effect=lambda *args, **kwargs: Cmdline(b"python\0other.py\0")), \
                patch.object(peer.os, "geteuid", wraps=os.geteuid) as geteuid:
            self.assertFalse(self.works())
        self.assertEqual(geteuid.call_count, 1)

    def test_linux_process_scan_checks_the_owner_again_only_for_a_possible_worker(self):
        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        args = [b"python\0other.py\0"] * 20
        args.append(b"python\0/home/me/spool-home/worker.py\0")
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=[str(pid) for pid in range(21)]), \
                patch.object(peer.os, "fstat", return_value=info) as fstat, \
                patch("builtins.open", side_effect=[Cmdline(data) for data in args]):
            self.assertTrue(self.works())
        # Once for every process, and once more for the one that names the worker.
        self.assertEqual(fstat.call_count, len(args) + 1)

    def test_linux_process_scan_interrupts_blocked_operations(self):
        import signal

        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

            def read(self, size=-1):
                time.sleep(1)
                return super().read(size)

        def listing(path):
            time.sleep(1)
            return ["123"]

        original = signal.setitimer
        handler = signal.getsignal(signal.SIGALRM)
        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))

        def timer(which, seconds):
            self.assertIn(seconds, (0, 20))
            return original(which, 0.02 if seconds else 0)

        for blocked_listing in (True, False):
            with self.subTest(listing=blocked_listing), \
                    patch.object(peer.sys, "platform", "linux"), \
                    patch.object(peer.os, "listdir", side_effect=listing if blocked_listing else lambda path: ["123"]), \
                    patch.object(peer.os, "fstat", return_value=info), \
                    patch("builtins.open", return_value=Cmdline(b"spool-home/worker.py\0")), \
                    patch.object(signal, "setitimer", side_effect=timer):
                started = time.monotonic()
                with self.assertRaises(ValueError):
                    self.works()
                self.assertLess(time.monotonic() - started, 0.8)
            self.assertEqual(signal.getsignal(signal.SIGALRM), handler)
            self.assertEqual(signal.getitimer(signal.ITIMER_REAL), (0, 0))

    def test_linux_process_scan_stops_after_twenty_seconds(self):
        class Cmdline(io.BytesIO):
            def fileno(self):
                return 123

        info = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        with patch.object(peer.sys, "platform", "linux"):
            with patch.object(peer.os, "listdir", return_value=["123"]):
                with patch.object(peer.os, "fstat", return_value=info):
                    with patch("builtins.open", return_value=Cmdline(b"python\0other.py\0")):
                        with patch.object(peer.time, "monotonic", side_effect=[0.0, 0.0, 21.0]):
                            with self.assertRaises(ValueError):
                                self.works()
