"""Exercise the embedded installer using only disposable home directories."""

from contextlib import redirect_stdout
import errno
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
        said = json.loads(stream.getvalue())
        why = said.pop("why", None), said.pop("at", None)
        self.assertEqual(said, dict(
            version=1, status=status, installed_sha256=current, backup_sha256=backup))
        # Only a refusal needs a reason, and never one of another kind.
        words = peer.WHY if status == "unsafe" else (None,)
        self.assertIn(why[0], words)
        return why

    def prior(self):
        self.folder.mkdir(mode=0o700)
        self.worker.write_bytes(OLD)
        self.worker.chmod(0o755)

    def foreign_stat(self, info):
        fields = list(info)
        fields[4] = os.geteuid() + 1
        return os.stat_result(fields, {
            "st_atime_ns": info.st_atime_ns,
            "st_mtime_ns": info.st_mtime_ns,
            "st_ctime_ns": info.st_ctime_ns,
        })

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

    def test_fence_only_upgrade_keeps_the_backup_if_the_worker_disappears(self):
        self.prior()
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        fence = self.fence(b"old fence", b"old fence")
        original = peer.move

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "fence.py":
                self.worker.unlink()

        with patch.object(peer, "move", race):
            self.call("changed", AFTER)
        self.assertEqual(fence.read_bytes(), b"old fence")
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.backup, fence})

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

    def test_missing_process_table_is_unsafe_not_changed(self):
        with patch.object(peer, "works", self.works):
            with patch.object(peer.sys, "platform", "linux"), \
                    patch.object(peer.os, "listdir", side_effect=FileNotFoundError):
                self.call("unsafe", "absent", PAYLOAD)
            with patch.object(peer.sys, "platform", "darwin"), \
                    patch.object(peer.subprocess, "run", side_effect=FileNotFoundError):
                self.call("unsafe", "absent", PAYLOAD)
        self.assertFalse(self.folder.exists())

    def test_a_late_process_list_is_busy_not_unsafe(self):
        late = subprocess.TimeoutExpired("/bin/ps", 20)
        with patch.object(peer, "works", self.works), patch.object(peer.sys, "platform", "darwin"), \
                patch.object(peer.subprocess, "run", side_effect=late):
            self.call("busy", "absent", PAYLOAD)
        self.assertFalse(self.folder.exists())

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

    def test_malformed_requests_never_create_directories(self):
        for expected, payload in (("absent", None), (BEFORE, None), (AFTER, None), (None, PAYLOAD), ("absent", OLD.hex()),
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
                self.assertEqual(self.call("unsafe"), ("other", "~"))
                self.assertEqual(self.call("unsafe", "absent", PAYLOAD), ("other", "~"))
        self.assertEqual(list(self.home.iterdir()), [])
        with patch.dict(os.environ, {"HOME": home + "/"}):
            self.call("missing")
            self.call("installed", "absent", PAYLOAD, current=AFTER)
            self.call("current", current=AFTER)
        self.assertEqual(self.worker.read_bytes(), NEW)

    def test_a_file_in_the_home_path_names_the_home_directory(self):
        file = self.home / "file"
        file.touch()
        for path in (file, file / "me"):
            with patch.dict(os.environ, {"HOME": str(path)}):
                self.assertEqual(self.call("unsafe"), ("other", "~"))
                self.assertEqual(self.call("unsafe", "absent", PAYLOAD), ("other", "~"))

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

    def test_deep_home_keeps_only_two_directories_open(self):
        home = self.home / ("d/" * 32)
        home.mkdir(mode=0o700, parents=True)
        original, close = peer.enter, os.close
        opened = set()
        peak = 0

        def enter(*args):
            nonlocal peak
            fd = original(*args)
            opened.add(fd)
            peak = max(peak, len(opened))
            return fd

        def release(fd):
            close(fd)
            opened.remove(fd)

        with patch.object(peer, "enter", enter), patch.object(os, "close", release):
            for path, status in ((home, "missing"), (home / "gone" / "me", "unsafe")):
                with patch.dict(os.environ, {"HOME": str(path)}):
                    self.call(status)
                self.assertFalse(opened)
        self.assertEqual(peak, 2)
        # Keeping every ancestor open used one descriptor per part, including /.
        self.assertGreaterEqual(len(home.parts), 10 * peak)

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

    def test_a_restrictive_umask_cannot_make_a_new_folder_unusable(self):
        restore = os.umask(0o777)
        try:
            self.call("installed", "absent", PAYLOAD, current=AFTER)
        finally:
            os.umask(restore)
        self.assertEqual(stat.S_IMODE(self.folder.stat().st_mode), 0o700)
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

    def test_denied_folder_creation_names_the_home_directory(self):
        with patch.object(os, "mkdir", side_effect=PermissionError):
            self.assertEqual(self.call("unsafe", "absent", PAYLOAD), ("no_access", "~"))
        self.assertFalse(self.folder.exists())

    def test_a_refusal_says_what_is_wrong_and_where(self):
        home, folder, worker = "~", "~/spool-home", "~/spool-home/worker.py"
        self.prior()
        for path, at in ((self.home, home), (self.folder, folder), (self.worker, worker)):
            mode = stat.S_IMODE(path.stat().st_mode)
            # As a umask of 002 leaves it.
            path.chmod(mode | 0o020)
            self.assertEqual(self.call("unsafe"), ("others_can_write", at))
            path.chmod(mode)
            real = path.with_name(path.name + "-real")
            path.rename(real)
            path.symlink_to(real)
            self.assertEqual(self.call("unsafe"), ("link", at))
            path.unlink()
            real.rename(path)
        self.worker.chmod(0o200)
        self.assertEqual(self.call("unsafe"), ("no_access", worker))
        self.worker.unlink()
        self.worker.mkdir(mode=0o700)
        self.assertEqual(self.call("unsafe"), ("other", worker))
        self.worker.rmdir()
        with patch.object(os, "access", return_value=False):
            self.assertEqual(self.call("unsafe"), ("no_access", folder))
            self.folder.rmdir()
            self.assertEqual(self.call("unsafe"), ("no_access", home))
        with patch.object(os, "geteuid", return_value=os.geteuid() + 1):
            self.assertEqual(self.call("unsafe"), ("not_yours", home))

    def test_a_home_behind_a_link_further_up_is_named_too(self):
        real = self.home / "disk"
        (real / "me").mkdir(parents=True, mode=0o700)
        (self.home / "home").symlink_to(real)
        with patch.dict(os.environ, {"HOME": str(self.home / "home/me")}):
            self.assertEqual(self.call("unsafe"), ("link", "~"))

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

    def test_conflicting_backup_leaves_the_fence_alone(self):
        self.prior()
        fence = self.fence(b"old fence", b"old fence")
        self.backup.write_bytes(b"existing")
        self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(fence.read_bytes(), b"old fence")
        self.assertEqual(self.backup.read_bytes(), b"existing")
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, fence})

    def test_losing_read_access_during_an_install_is_unsafe(self):
        self.prior()
        self.addCleanup(os.chmod, self.folder, 0o700)
        original = os.scandir

        def scan(path):
            self.folder.chmod(0o300)
            return original(path)

        with patch.object(os, "scandir", scan):
            self.assertEqual(self.call("unsafe", BEFORE, PAYLOAD), ("no_access", "~/spool-home"))
        self.folder.chmod(0o700)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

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

    def test_worker_upgrade_rolls_back_if_the_old_fence_returns(self):
        self.prior()
        fence = self.fence(b"old fence", b"old fence")
        original = peer.move

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "worker.py":
                fence.write_bytes(b"old fence")

        with patch.object(peer, "move", race):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(fence.read_bytes(), b"old fence")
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

    def test_a_rolled_back_upgrade_is_synced(self):
        self.prior()
        original, fsync = peer.move, os.fsync
        folder = self.folder.stat()
        synced = []

        def sync(fd):
            if os.path.samestat(os.fstat(fd), folder):
                synced.append(self.worker.read_bytes())
            fsync(fd)

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "worker.py":
                self.backup.write_bytes(b"concurrent")

        with patch.object(os, "fsync", sync), patch.object(peer, "move", race):
            self.call("changed", BEFORE, PAYLOAD)
        # Once for the backup, and once for putting the old worker back.
        self.assertEqual(synced, [OLD, OLD])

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

        with patch.object(peer, "read", readback):
            self.call("unsafe", BEFORE, PAYLOAD)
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

    def test_a_backup_replaced_by_a_directory_reports_changed(self):
        self.prior()
        self.backup.write_bytes(OLD)
        self.backup.chmod(0o600)
        original_read = peer.read
        original_open, original_close = os.open, os.close
        moved = False
        opened = []
        closed = []

        def race(fd, name):
            nonlocal moved
            value = original_read(fd, name)
            if name == self.backup.name and not moved:
                moved = True
                self.backup.unlink()
                self.backup.mkdir()
            return value

        def open_file(path, flags, *args, **kwargs):
            descriptor = original_open(path, flags, *args, **kwargs)
            if moved and path == self.backup.name:
                opened.append(descriptor)
            return descriptor

        def close(descriptor):
            original_close(descriptor)
            if descriptor in opened:
                closed.append(descriptor)

        with patch.object(peer, "read", race), patch.object(os, "open", open_file), \
                patch.object(os, "close", close):
            self.call("changed", BEFORE, PAYLOAD)
        self.assertEqual(len(opened), 1)
        self.assertEqual(closed, opened)
        self.assertEqual(self.worker.read_bytes(), OLD)

    def test_a_file_replaced_by_a_directory_before_read_reports_changed(self):
        self.prior()
        original_lookup = peer.lookup
        original_open, original_close = os.open, os.close
        replaced = False
        opened = []
        closed = []

        def race(fd, name):
            nonlocal replaced
            info = original_lookup(fd, name)
            if name == "worker.py" and not replaced:
                replaced = True
                self.worker.unlink()
                self.worker.mkdir()
            return info

        def open_file(path, flags, *args, **kwargs):
            descriptor = original_open(path, flags, *args, **kwargs)
            if replaced and path == "worker.py":
                opened.append(descriptor)
            return descriptor

        def close(descriptor):
            original_close(descriptor)
            if descriptor in opened:
                closed.append(descriptor)

        with patch.object(peer, "lookup", race), patch.object(os, "open", open_file), \
                patch.object(os, "close", close):
            self.call("changed")
        self.assertEqual(len(opened), 1)
        self.assertEqual(closed, opened)

    def test_a_file_replaced_by_a_symlink_before_read_reports_changed(self):
        self.prior()
        other = self.home / "other"
        other.write_bytes(OLD)
        original_lookup = peer.lookup
        replaced = False

        def race(fd, name):
            nonlocal replaced
            info = original_lookup(fd, name)
            if name == "worker.py" and not replaced:
                replaced = True
                self.worker.unlink()
                self.worker.symlink_to(other)
            return info

        with patch.object(peer, "lookup", race):
            self.call("changed")

    def test_an_interrupt_while_stamping_a_file_closes_its_descriptor(self):
        self.prior()
        original_open, original_close = os.open, os.close
        opened = []
        closed = []

        def open_file(path, flags, *args, **kwargs):
            descriptor = original_open(path, flags, *args, **kwargs)
            if path == "worker.py":
                opened.append(descriptor)
            return descriptor

        def close(descriptor):
            original_close(descriptor)
            if descriptor in opened:
                closed.append(descriptor)

        with patch.object(peer, "stamp", side_effect=KeyboardInterrupt), \
                patch.object(os, "open", open_file), patch.object(os, "close", close):
            with self.assertRaises(KeyboardInterrupt):
                self.call("changed")
        self.assertEqual(closed, opened)

    def test_an_interrupt_in_fdopen_closes_the_file_descriptor(self):
        self.prior()
        original_open, original_close = os.open, os.close
        opened = []
        closed = []

        def open_file(path, flags, *args, **kwargs):
            descriptor = original_open(path, flags, *args, **kwargs)
            if path == "worker.py":
                opened.append(descriptor)
            return descriptor

        def close(descriptor):
            original_close(descriptor)
            if descriptor in opened:
                closed.append(descriptor)

        with patch.object(os, "fdopen", side_effect=KeyboardInterrupt), \
                patch.object(os, "open", open_file), \
                patch.object(os, "close", close):
            with self.assertRaises(KeyboardInterrupt):
                self.call("changed")
        self.assertEqual(len(opened), 1)
        self.assertEqual(closed, opened)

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

    def test_a_denied_backup_reopen_names_the_folder(self):
        self.prior()
        self.backup.write_bytes(OLD)
        self.backup.chmod(0o600)
        original = os.open
        opened = []

        def deny(path, flags, *args, **kwargs):
            if path == self.backup.name:
                opened.append(path)
                if len(opened) == 2:
                    raise PermissionError(path)
            return original(path, flags, *args, **kwargs)

        with patch.object(os, "open", deny):
            self.assertEqual(self.call("unsafe", BEFORE, PAYLOAD), ("no_access", "~/spool-home"))
        self.assertEqual(len(opened), 2)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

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

    def test_a_read_only_backup_is_made_private_and_writable(self):
        self.prior()
        self.backup.write_bytes(OLD)
        self.backup.chmod(0o400)
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(stat.S_IMODE(self.backup.stat().st_mode), 0o600)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_denied_stage_creation_names_the_folder(self):
        self.prior()
        original = os.open

        def deny(path, flags, *args, **kwargs):
            if flags & os.O_CREAT:
                raise PermissionError(path)
            return original(path, flags, *args, **kwargs)

        with patch.object(os, "open", deny):
            self.assertEqual(self.call("unsafe", BEFORE, PAYLOAD), ("no_access", "~/spool-home"))
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_a_rename_without_write_access_names_the_folder(self):
        if os.geteuid() == 0:
            self.skipTest("root bypasses folder permissions")
        self.prior()
        original = peer.move

        def read_only(fd, src, dest, exchange):
            if dest.endswith(".bak"):
                self.folder.chmod(0o500)
                try:
                    original(fd, src, dest, exchange)
                finally:
                    self.folder.chmod(0o700)
            else:
                original(fd, src, dest, exchange)

        with patch.object(peer, "move", read_only):
            self.assertEqual(self.call("unsafe", BEFORE, PAYLOAD), ("no_access", "~/spool-home"))
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_a_read_only_disk_is_missing_write_access(self):
        import ctypes
        read_only = OSError(errno.EROFS, "read-only file system")
        with patch.object(os, "mkdir", side_effect=read_only):
            self.assertEqual(self.call("unsafe", "absent", PAYLOAD), ("no_access", "~"))
        self.assertFalse(self.folder.exists())
        self.prior()
        original = os.open

        def refuse(path, flags, *args, **kwargs):
            if flags & os.O_CREAT:
                raise OSError(errno.EROFS, "read-only file system")
            return original(path, flags, *args, **kwargs)

        def declined(*args):
            ctypes.set_errno(errno.EROFS)
            return -1

        with patch.object(os, "open", refuse):
            self.assertEqual(self.call("unsafe", BEFORE, PAYLOAD), ("no_access", "~/spool-home"))
        with patch.dict(peer.RENAME, {sys.platform: (None, declined, 1)}):
            self.assertEqual(self.call("unsafe", BEFORE, PAYLOAD), ("no_access", "~/spool-home"))
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_denied_file_read_names_the_file(self):
        self.prior()
        original = os.open

        def deny(path, flags, *args, **kwargs):
            if path == "worker.py":
                raise PermissionError(path)
            return original(path, flags, *args, **kwargs)

        with patch.object(os, "open", deny):
            self.assertEqual(self.call("unsafe"), ("no_access", "~/spool-home/worker.py"))

    def test_a_full_disk_has_a_word_of_its_own(self):
        self.prior()
        for code in (errno.ENOSPC, errno.EDQUOT):
            with patch.object(os, "fsync", side_effect=OSError(code, "private diagnostic")):
                self.assertEqual(self.call("unsafe", BEFORE, PAYLOAD), ("full", "~/spool-home"))
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_stage_write_failure_leaves_old_worker(self):
        self.prior()
        with patch.object(os, "fsync", side_effect=OSError("private diagnostic")):
            self.call("unsafe", BEFORE, PAYLOAD)
        self.assertEqual(self.worker.read_bytes(), OLD)
        self.assertEqual(list(self.folder.iterdir()), [self.worker])

    def test_a_written_stage_is_not_reread_before_it_is_moved(self):
        self.prior()
        original_read, original_move = peer.read, peer.move
        moved = set()
        reads = []

        def move(fd, source, target, exchange):
            moved.add(source)
            original_move(fd, source, target, exchange)

        def count(fd, name):
            if peer.TOKEN.fullmatch(name) and name not in moved:
                reads.append(name)
            return original_read(fd, name)

        with patch.object(peer, "move", move), patch.object(peer, "read", count):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(reads, [])

    def test_a_successful_first_install_does_not_look_for_its_moved_stage(self):
        original_lookup, original_move = peer.lookup, peer.move
        moved = False
        lookups = []

        def move(fd, source, target, exchange):
            nonlocal moved
            original_move(fd, source, target, exchange)
            moved = True

        def count(fd, name):
            if moved and peer.TOKEN.fullmatch(name):
                lookups.append(name)
            return original_lookup(fd, name)

        with patch.object(peer, "move", move), patch.object(peer, "lookup", count):
            self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual(lookups, [])

    def test_failed_stage_lookup_does_not_fail_a_completed_install(self):
        self.prior()
        original, fsync = peer.lookup, os.fsync
        folder = self.folder.stat()
        synced = False
        failures = []

        def sync(fd):
            nonlocal synced
            fsync(fd)
            if os.path.samestat(os.fstat(fd), folder):
                synced = self.worker.read_bytes() == NEW

        def lookup(fd, name):
            if synced and peer.TOKEN.fullmatch(name):
                failures.append(self.folder / name)
                raise OSError("private diagnostic")
            return original(fd, name)

        with patch.object(os, "fsync", sync), patch.object(peer, "lookup", lookup):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(len(failures), 1)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, *failures})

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

    def test_a_replaced_stale_backup_is_not_pruned(self):
        self.prior()
        stale = self.folder / f".worker-{'0' * 64}.bak"
        stale.write_bytes(b"stale")
        original = peer.move

        def race(fd, src, dest, exchange):
            original(fd, src, dest, exchange)
            if dest == "worker.py":
                stale.unlink()
                stale.write_bytes(b"outside")

        with patch.object(peer, "move", race):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(stale.read_bytes(), b"outside")

    def test_a_stale_backup_replaced_after_the_prune_stat_survives(self):
        self.prior()
        stale = self.folder / f".worker-{'0' * 64}.bak"
        stale.write_bytes(b"stale")
        original = os.stat
        replaced = False

        def race(path, *args, **kwargs):
            nonlocal replaced
            info = original(path, *args, **kwargs)
            if path == stale.name and not replaced:
                replaced = True
                stale.unlink()
                stale.write_bytes(b"outside")
            return info

        with patch.object(os, "stat", race):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertTrue(replaced)
        self.assertEqual(stale.read_bytes(), b"outside")
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, stale})

    def test_unremovable_old_backup_does_not_fail_a_completed_upgrade(self):
        self.prior()
        old_backup = self.folder / f".worker-{'0' * 64}.bak"
        old_backup.write_bytes(b"old")
        original = os.unlink

        def denied(path, *, dir_fd=None):
            if path == old_backup.name or path.startswith(".worker-prune-"):
                raise PermissionError(path)
            original(path, dir_fd=dir_fd)

        with patch.object(os, "unlink", denied):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertTrue(old_backup.exists())

    def test_a_prune_file_left_by_an_interrupted_upgrade_is_removed(self):
        self.prior()
        left = self.folder / f".worker-prune-{'0' * 32}"
        left.write_bytes(b"stale")
        self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

    def test_prune_scan_failure_does_not_fail_a_completed_upgrade(self):
        self.prior()
        with patch.object(os, "scandir", side_effect=OSError("private diagnostic")):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(self.worker.read_bytes(), NEW)
        self.assertEqual(self.backup.read_bytes(), OLD)
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup})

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

    def test_a_first_install_checks_for_agents_once(self):
        self.call("installed", "absent", PAYLOAD, current=AFTER)
        self.assertEqual(self.at_work.call_count, 1)
        self.assertEqual(self.worker.read_bytes(), NEW)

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

    def test_what_killed_installs_left_is_gone_before_anything_is_written(self):
        self.prior()
        for step in range(10):
            (self.folder / f".worker-stage-{step:032x}").write_bytes(b"half a worker")
        original = peer.move
        stages = []

        def count(fd, src, dest, exchange):
            if dest in (self.backup.name, "worker.py"):
                stages.append(sum(name.startswith(".worker-stage-") for name in os.listdir(self.folder)))
            original(fd, src, dest, exchange)

        with patch.object(peer, "move", count):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        # Only the file on its way into place, for the backup and then for the worker.
        self.assertEqual(stages, [1, 1])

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

            def read(self):
                self.reads += 1
                return worker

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
        self.assertEqual([name for name in lookups if name in stale], [])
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

    def test_malformed_fence_never_creates_directories(self):
        for bad in ((AFTER, (), OLD.hex()), (AFTER, (), "xyz"), (AFTER, (), ""),
                    (AFTER.upper(), (), PAYLOAD), (AFTER, (), PAYLOAD.upper())):
            with patch.object(peer, "FENCE", bad):
                self.call("unsafe", "absent", PAYLOAD)
        self.assertEqual(list(self.home.iterdir()), [])

    def test_malformed_fence_digest_is_unsafe_during_check(self):
        self.prior()
        for bad in ((AFTER.upper(), (), ""), ("not-a-digest", (), ""), (1, (), "")):
            with patch.object(peer, "FENCE", bad):
                self.call("unsafe", sha=BEFORE)

    def test_a_non_string_fence_payload_is_unsafe_during_check(self):
        self.prior()
        for bad in (None, 1, b""):
            with patch.object(peer, "FENCE", (AFTER, (), bad)):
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
        # Once to look for an earlier one and once to verify the new one.
        self.assertEqual(reads.count(self.backup.name), 2)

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

    def test_guards_do_not_reread_verified_files(self):
        self.prior()
        fence = self.fence(b"old fence", b"old fence")
        original = peer.read
        reads = []

        def count(fd, name):
            if name in (peer.WORKER, peer.BESIDE):
                reads.append(name)
            return original(fd, name)

        with patch.object(peer, "read", count):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
            self.assertEqual(reads, ["worker.py", "fence.py", "fence.py", "worker.py"])
            reads.clear()
            fence.write_bytes(b"old fence")
            self.call("upgraded", AFTER, PAYLOAD, current=AFTER, backup=AFTER)
        self.assertEqual(reads, ["worker.py", "fence.py", "fence.py"])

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

    def test_read_stamps_each_stat_result_once(self):
        self.prior()
        with patch.object(peer, "stamp", wraps=peer.stamp) as stamped:
            self.call("current", current=BEFORE, sha=BEFORE)
        # The path and the open file are each checked before and after the read.
        self.assertEqual(stamped.call_count, 4)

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

    def test_linux_process_scan_checks_effective_uid_once(self):
        class Cmdline:
            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

            def fileno(self):
                return 1

            def read(self):
                return b"other"

        own = os.stat_result((stat.S_IFREG | 0o444, 0, 0, 1, os.geteuid(), 0, 0, 0, 0, 0))
        with patch.object(peer.sys, "platform", "linux"), \
                patch.object(peer.os, "listdir", return_value=[str(n) for n in range(1, 21)]), \
                patch.object(os, "fstat", return_value=own), \
                patch("builtins.open", return_value=Cmdline()), \
                patch.object(os, "geteuid", wraps=os.geteuid) as geteuid:
            self.assertFalse(self.works())
        self.assertEqual(geteuid.call_count, 1)

    def test_pruning_keeps_stale_files_owned_by_another_account(self):
        self.prior()
        stage = self.folder / f".worker-stage-{'0' * 32}"
        old_backup = self.folder / f".worker-{'0' * 64}.bak"
        stage.write_bytes(b"foreign stage")
        old_backup.write_bytes(b"foreign backup")
        foreign = {stage.name, old_backup.name}
        foreign_ids = {(path.stat().st_dev, path.stat().st_ino)
                       for path in (stage, old_backup)}
        original = os.scandir
        original_stat = os.stat
        foreign_stat = self.foreign_stat

        def stat_file(path, *args, **kwargs):
            info = original_stat(path, *args, **kwargs)
            if (info.st_dev, info.st_ino) in foreign_ids:
                return foreign_stat(info)
            return info

        class Entry:
            def __init__(self, entry):
                self._entry = entry
                self.name = entry.name

            def stat(self, *, follow_symlinks=True):
                info = self._entry.stat(follow_symlinks=follow_symlinks)
                if self.name not in foreign:
                    return info
                return foreign_stat(info)

        class Scan:
            def __init__(self, entries):
                self._entries = entries

            def __enter__(self):
                return (Entry(entry) for entry in self._entries.__enter__())

            def __exit__(self, *args):
                return self._entries.__exit__(*args)

        with patch.object(os, "stat", stat_file), \
                patch.object(os, "scandir", side_effect=lambda path: Scan(original(path))):
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(stage.read_bytes(), b"foreign stage")
        self.assertEqual(old_backup.read_bytes(), b"foreign backup")
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, stage, old_backup})

    def test_a_stage_file_replaced_after_the_scan_survives(self):
        self.prior()
        stage = self.folder / f".worker-stage-{'1' * 32}"
        stage.write_bytes(b"stale")
        foreign_ids = set()
        original = os.scandir
        original_stat = os.stat
        foreign_stat = self.foreign_stat
        replaced = []

        def stat_file(path, *args, **kwargs):
            info = original_stat(path, *args, **kwargs)
            if (info.st_dev, info.st_ino) in foreign_ids:
                return foreign_stat(info)
            return info

        class Entry:
            def __init__(self, entry):
                self._entry = entry
                self.name = entry.name

            def stat(self, *, follow_symlinks=True):
                info = self._entry.stat(follow_symlinks=follow_symlinks)
                if self.name == stage.name and not replaced:
                    replaced.append(True)
                    stage.unlink()
                    stage.write_bytes(b"outside")
                    current = stage.stat()
                    foreign_ids.add((current.st_dev, current.st_ino))
                return info

        class Scan:
            def __init__(self, entries):
                self._entries = entries

            def __enter__(self):
                return (Entry(entry) for entry in self._entries.__enter__())

            def __exit__(self, *args):
                return self._entries.__exit__(*args)

        scanning = patch.object(os, "scandir", side_effect=lambda path: Scan(original(path)))
        with patch.object(os, "stat", stat_file), scanning:
            self.call("upgraded", BEFORE, PAYLOAD, current=AFTER, backup=BEFORE)
        self.assertEqual(replaced, [True])
        self.assertEqual(stage.read_bytes(), b"outside")
        self.assertEqual(set(self.folder.iterdir()), {self.worker, self.backup, stage})
