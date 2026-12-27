"""What may be removed and what never. Everything lives in one temporary folder,
also the home, the temp folder and the caches that the script is told about."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import tracemalloc
import unittest
from unittest.mock import patch

import storage

POSIX = os.name == "posix"
SIGNED = storage.SIGNATURE + b"\n# made by a compiler\n"
BLOCK = b"x" * 20_000


class StorageTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(os.path.realpath(temp.name))
        self.home, self.temp, self.work = (self.root / name for name in ("home", "temp", "projects"))
        for folder in (self.home, self.temp, self.work):
            folder.mkdir()
        self.checks = self.root / "cache/spool/checks"
        self.peer_checks = self.home / "spool-home/checks"
        self.precious = self.file(self.root / "precious/thesis.txt")
        env = {k: v for k, v in os.environ.items() if k in ("PATH", "SystemRoot")}
        env.update(HOME=str(self.home), USERPROFILE=str(self.home), XDG_CACHE_HOME=str(self.root / "cache"),
                   OLLAMA_MODELS=str(self.root / "models"))
        self.given = dict(WORK=str(self.temp), TEMP=str(self.temp), CACHES=[str(self.work)], OLLAMA=[])
        self.opened, self.ask = storage.opened, storage.ask
        for change in (patch.dict(os.environ, env, clear=True), patch.object(storage, "GIVEN", self.given),
                       patch.object(storage, "TEMPS", [str(self.root)]),
                       patch.object(storage, "SERVICE", str(self.root / "service")),
                       patch.object(storage, "ask", lambda *_: []),
                       # A megabyte is a kilobyte here, so that no test writes much.
                       patch.object(storage, "MB", 1024),
                       # Most tests need no list of what this computer has open.
                       patch.object(storage, "opened", set),
                       # That lock ends with a program, and here all are one.
                       patch.object(storage, "alone", lambda: True)):
            change.start()
            self.addCleanup(change.stop)

    def tearDown(self):
        self.assertEqual(self.precious.read_bytes(), BLOCK)

    def file(self, path, data=BLOCK):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        return path

    def later(self, hours):
        # Nobody can set the time at which a file changed. The clock can move.
        return patch.object(storage.time, "time", return_value=time.time() + hours * 3600)

    def sweep(self, *args, hours=24, nice=0):
        out = io.StringIO()
        with self.later(hours), patch.object(sys, "argv", ["storage.py", *map(str, args)]), \
                contextlib.redirect_stdout(out), \
                patch.object(storage.os, "nice", side_effect=[nice, None], create=True) as self.nice:
            storage.main()
        report = json.loads(out.getvalue())
        report["kinds"] = {kind: row for kind, row in report["kinds"].items() if any(row.values())}
        return report

    def freed(self, *args, **how):
        """The kinds of which something went."""
        return {kind for kind, row in self.sweep(*args, **how)["kinds"].items() if row["freed"]}

    def target(self, name="app/target", tag=SIGNED):
        folder = self.work / name
        self.file(folder / "debug/deps/libapp.rlib")
        self.file(folder / "debug/.cargo-lock", b"")
        if tag is not None:
            self.file(folder / storage.TAG, tag)
        return folder

    def cache(self, objects, recorded=True, name=None):
        text = json.dumps(str(objects), ensure_ascii=False).encode()
        cache = self.checks / (name or hashlib.sha256(text).hexdigest()[:16])
        self.file(cache / "objects/ab/cdef")
        for n in range(2):
            self.file(cache / f"built/unit/{n}/target/debug/spool")
            self.file(cache / f"built/unit/{n}.lock", b"")
            self.file(cache / f"built/unit/{n}.json", b"{}")
            time.sleep(0.02)
        if recorded:
            self.file(cache / "repository", str(objects).encode())
        return cache

    def made(self, name="spool-abc123", note=storage.NOTE):
        folder = self.temp / name
        self.file(folder / "t/output")
        if note is not None:
            self.file(folder / "lock", note)
        return folder

    def seen(self, folder, kind="caches", **more):
        """What a sweep knows about a folder just before it takes it away."""
        told = storage.Storage(60)
        fits = {"caches": storage.tagged, "work": storage.noted}.get(kind)
        with self.later(24):
            row = told.look(storage.Row(kind, str(folder), fits, **more))
        self.assertTrue(row.idle)
        return told, row

    @unittest.skipIf(storage.WINDOWS, "nice")
    def test_a_scan_has_the_same_low_priority_wherever_it_starts(self):
        for before, more in ((0, 10), (5, 5), (10, 0), (15, 0)):
            self.sweep(nice=before)
            self.assertEqual(self.nice.call_args[0], (more,))
        self.assertIn("models", self.sweep(nice=PermissionError))

    # What goes, and when.

    def test_a_check_cache_goes_when_its_repository_is_gone(self):
        (self.root / "clones/other").mkdir(parents=True)
        objects = self.root / "clones/app/.git/objects"
        objects.mkdir(parents=True)
        cache = self.cache(objects)
        self.assertEqual(self.freed("--free", 0, hours=1), set())
        shutil.rmtree(self.root / "clones/app")
        self.assertEqual(self.freed(), set())
        self.assertEqual(self.freed("--free", 0, hours=0), set(), "it was used a moment ago")
        self.assertTrue(cache.exists())
        self.assertEqual(self.freed("--free", 0, hours=1), {"checks"})
        self.assertEqual(list(self.checks.iterdir()), [])

    def test_only_the_first_entry_decides_whether_a_folder_is_empty(self):
        objects = self.root / "clones/app/.git/objects"
        objects.mkdir(parents=True)
        cache = self.cache(objects)
        shutil.rmtree(self.root / "clones/app")
        for n in range(3):
            (self.root / f"clones/other{n}").mkdir()
        scanned = []

        def entries(path):
            def reading():
                for n in range(3):
                    scanned.append(1)
                    yield object()
            return contextlib.closing(reading())

        with patch.object(storage.os, "scandir", entries):
            self.assertTrue(storage.gone(str(cache), cache.name))
        self.assertEqual(scanned, [1])

    def test_empty_stops_after_the_first_entry(self):
        folder = self.root / "many"
        for n in range(20):
            self.file(folder / str(n), b"x")
        scanned = []
        scandir = os.scandir

        def entries(path):
            def reading():
                with scandir(path) as items:
                    for item in items:
                        scanned.append(1)
                        yield item
            return contextlib.closing(reading())

        with patch.object(storage.os, "scandir", entries):
            self.assertFalse(storage.empty(str(folder)))
            self.assertTrue(storage.empty(str(self.home)))
        self.assertEqual(scanned, [1])

    def test_a_check_cache_stays_unless_its_repository_is_known_to_be_gone(self):
        (self.root / "clones/other").mkdir(parents=True)
        (self.root / "disk").mkdir()
        lost = self.root / "clones/app/.git/objects"
        kept = [
            self.cache(self.root / "clones/old/objects", recorded=False),
            self.cache(self.root / "disk/app/.git/objects"),  # its disk is not connected
            self.cache(lost, name="0123456789abcdef"),  # a copy, or somebody renamed it
            self.cache(os.path.relpath(self.root / "clones/gone/objects")),
        ]
        self.assertFalse(any(storage.gone(str(path), path.name) for path in kept))
        self.assertEqual(self.freed("--free", 0, hours=1), set())
        self.assertTrue(all(path.exists() for path in kept))

    @unittest.skipUnless(POSIX, "where disks are mounted")
    def test_a_repository_on_an_unplugged_disk_keeps_its_cache(self):
        for user in ("/media/alice", "/run/media/alice"):
            with self.subTest(user=user):
                cache = self.cache(user + "/disk/app/.git/objects")
                # Another disk of the same user is still there.
                with patch.object(storage.os.path, "lexists", lambda path: user.startswith(path)), \
                        patch.object(storage.os, "scandir", lambda path: contextlib.nullcontext(iter([1]))):
                    self.assertFalse(storage.gone(str(cache), cache.name))

    def test_a_file_in_the_place_of_a_repository_proves_it_is_gone(self):
        objects = self.root / "clones/app/.git/objects"
        objects.mkdir(parents=True)
        cache = self.cache(objects)
        shutil.rmtree(self.root / "clones")
        self.file(self.root / "clones", b"not a folder")
        self.assertTrue(storage.gone(str(cache), cache.name))
        self.assertEqual(self.freed("--free", 0, hours=1), {"checks"})
        self.assertFalse(cache.exists())

    def test_what_else_lies_beside_the_check_caches_stays(self):
        names = ("notes.txt", "backup/built/unit/0/spool", "0123456789abcdeg/built/unit/0/spool")
        kept = [self.file(self.checks / name) for name in names]
        self.assertEqual(self.sweep("--free", "all")["kinds"], {})
        self.assertTrue(all(path.exists() for path in kept))

    def test_a_repository_that_comes_back_keeps_its_cache(self):
        objects = self.file(self.root / "clones/app/objects/pack").parent
        cache = self.cache(objects)
        (self.root / "clones/app").rename(self.root / "clones/away")
        told = storage.Storage(60)
        with self.later(24):
            row = told.look(next(told.checks()))
        self.assertTrue(row.dead and row.idle)
        (self.root / "clones/away").rename(self.root / "clones/app")
        self.assertEqual(told.remove(row), 0)
        self.assertTrue((cache / "objects/ab/cdef").exists())

    def test_builds_of_checks_go_oldest_first_until_there_is_enough(self):
        (self.root / "clones/app").mkdir(parents=True)
        built = self.cache(self.root / "clones/app") / "built/unit"
        report = self.sweep()["kinds"]["checks"]
        self.assertEqual(report["items"], 2)
        self.assertTrue(0 < report["removable"] < report["bytes"])
        self.assertEqual(self.freed("--free", 1, hours=0), {"checks"})
        self.assertEqual({p.name for p in built.iterdir()}, {"0.lock", "1", "1.lock", "1.json"})
        handle = storage.hold(str(built / "1.lock"))  # a check uses it
        self.assertEqual(self.freed("--free", "all"), set())
        os.close(handle)
        self.assertTrue((built / "1.json").exists())
        self.assertEqual(self.freed("--free", "all"), {"checks"})
        self.assertEqual({p.name for p in built.iterdir()}, {"0.lock", "1.lock"})
        self.assertTrue((built.parent.parent / "objects/ab/cdef").exists())

    def test_a_check_build_named_with_a_non_ascii_digit_is_reported(self):
        (self.root / "clones/app").mkdir(parents=True)
        built = self.cache(self.root / "clones/app") / "built/unit"
        self.file(built / "²/target/debug/spool")
        self.file(built / "².lock", b"")
        self.file(built / "².json", b"{}")
        report = self.sweep()["kinds"]["checks"]
        self.assertEqual(report["items"], 3)

    def test_a_peer_check_build_named_with_a_non_ascii_digit_is_not_reported(self):
        group = self.peer_checks / "0123456789abcdef/built/unit"
        self.file(group / "²/target/spool")
        self.file(group / "².lock", b"")
        self.file(group / "².json", b"{}")
        self.assertNotIn("checks", self.sweep(hours=15 * 24)["kinds"])

    def test_the_list_of_a_check_build_counts_as_its_last_use(self):
        (self.root / "clones/app").mkdir(parents=True)
        built = self.cache(self.root / "clones/app") / "built/unit"
        time.sleep(0.02)
        recent = time.time()
        os.utime(built / "0.json", (recent, recent))
        self.assertEqual(self.freed("--free", 1, hours=0), {"checks"})
        self.assertEqual({p.name for p in built.iterdir()}, {"0", "0.lock", "0.json", "1.lock"})

    def test_measuring_a_check_build_reads_its_list_once(self):
        (self.root / "clones/app").mkdir(parents=True)
        unit = self.cache(self.root / "clones/app") / "built/unit"
        calls = []
        lstat = os.lstat

        def counting(path):
            if str(path).endswith(".json"):
                calls.append(str(path))
            return lstat(path)

        told = storage.Storage(60)
        with patch.object(storage.os, "lstat", counting):
            for n in range(2):
                row = storage.Row("checks", str(unit / str(n)), build=True)
                self.assertIsNotNone(told.look(row))
        self.assertEqual(calls, [str(unit / f"{n}.json") for n in range(2)])

    def test_listing_and_measuring_extra_check_builds_rechecks_each_extra_list(self):
        (self.root / "clones/app").mkdir(parents=True)
        unit = self.cache(self.root / "clones/app") / "built/unit"
        for n in range(2, 5):
            self.file(unit / f"{n}/target/debug/spool")
            self.file(unit / f"{n}.lock", b"")
            self.file(unit / f"{n}.json", b"{}")
        calls = []
        lstat = os.lstat

        def counting(path):
            if str(path).endswith(".json"):
                calls.append(str(path))
            return lstat(path)

        told = storage.Storage(60)
        with patch.object(storage.os, "lstat", counting):
            for row in told.checks():
                if row.build:
                    self.assertIsNotNone(told.look(row))
        self.assertEqual(sorted(calls), [str(unit / f"{n}.json") for n in range(5) for _ in range(1 if n == 0 else 2)])

    def test_an_extra_build_used_since_listing_is_no_longer_dead(self):
        (self.root / "clones/app").mkdir(parents=True)
        unit = self.cache(self.root / "clones/app") / "built/unit"
        told = storage.Storage(60)
        with self.later(3):
            row = next(row for row in told.checks() if row.build and row.path == str(unit / "1"))
            self.assertTrue(row.dead)
            recent = time.time()
            os.utime(unit / "1.json", (recent, recent))
            self.assertIsNotNone(told.look(row))
            self.assertEqual(row.used, (unit / "1.json").stat().st_mtime)
            self.assertFalse(row.dead)
        self.assertTrue((unit / "1/target/debug/spool").exists())

    def test_a_build_taken_by_a_check_during_a_sweep_counts_once(self):
        (self.root / "clones/app").mkdir(parents=True)
        unit = self.cache(self.root / "clones/app") / "built/unit"
        look = storage.Storage.look

        def meanwhile(told, row):
            if row.path == str(unit / "1") and row.dead:
                now = storage.time.time()
                os.utime(unit / "1.json", (now, now))
            return look(told, row)

        with patch.object(storage.Storage, "look", meanwhile):
            for args, items in (((), 2), (("--free", 0), 1)):
                os.utime(unit / "1.json")  # It is listed as dead again.
                self.assertEqual(self.sweep(*args, hours=3)["kinds"]["checks"]["items"], items)

    def test_builds_from_a_busier_time_go_even_while_there_is_room(self):
        (self.root / "clones/app").mkdir(parents=True)
        built = self.cache(self.root / "clones/app") / "built/unit"
        self.assertEqual(self.freed("--free", 0, hours=1), set())
        handle = storage.hold(str(built / "1.lock"))  # a check uses it
        self.assertEqual(self.freed("--free", 0, hours=3), set())
        os.close(handle)
        self.assertEqual(self.freed("--free", 0, hours=3), {"checks"})
        self.assertEqual({p.name for p in built.iterdir()}, {"0", "0.lock", "0.json", "1.lock"})

    def test_peer_builds_go_only_when_older_than_two_weeks(self):
        group = self.peer_checks / "0123456789abcdef/built/unit"
        old, recent = [self.file(group / f"{n}/target/spool") for n in range(2)]
        for n in range(2):
            self.file(group / f"{n}.lock", b"")
            self.file(group / f"{n}.json", b"{}")
        # The list can be new even if the build's files did not change.
        recent_use = time.time() + 2 * 3600
        os.utime(group / "1.json", (recent_use, recent_use))
        kept = [self.file(self.peer_checks / path) for path in (
            "bin/0123456789abcdef/built/unit/0/file",
            "home/0123456789abcdef/built/unit/0/file",
            "not-a-check/built/unit/0/file",
            "0123456789abcdeg/built/unit/0/file",
            "0123456789abcdef/built/unit/notes/file",
            "0123456789abcdef/objects/ab/cdef",
        )]
        hours = 14 * 24
        self.assertEqual(self.freed("--free", "all", hours=hours - 1), set())
        report = self.sweep(hours=hours + 1)["kinds"]["checks"]
        self.assertEqual(report["items"], 2)
        self.assertTrue(0 < report["removable"] < report["bytes"])
        self.assertTrue(old.exists())
        self.assertEqual(self.freed("--free", 0, hours=hours + 1), {"checks"})
        self.assertFalse(old.exists())
        self.assertFalse((group / "0.json").exists())
        self.assertTrue((group / "0.lock").exists())
        self.assertTrue(recent.exists() and all(path.exists() for path in kept))

    def test_old_peer_builds_stay_when_the_lock_is_held_or_missing(self):
        group = self.peer_checks / "0123456789abcdef/built/unit"
        held, missing = [self.file(group / f"{n}/target/spool") for n in range(2)]
        handle = storage.hold(str(self.file(group / "0.lock", b"")))
        try:
            self.assertEqual(self.freed("--free", "all", hours=15 * 24), set())
            self.assertTrue(held.exists() and missing.exists())
        finally:
            os.close(handle)
        self.assertEqual(self.freed("--free", "all", hours=15 * 24), {"checks"})
        self.assertTrue(missing.exists())

    @unittest.skipUnless(POSIX, "links")
    def test_peer_builds_are_not_followed_through_links(self):
        build = self.peer_checks / "0123456789abcdef/built/unit/0"
        self.file(build / "target/spool")
        self.file(build.with_suffix(".lock"), b"")
        self.file(build.with_suffix(".json"), b"{}")
        (build / "outside").symlink_to(self.precious.parent, target_is_directory=True)
        elsewhere = self.root / "elsewhere"
        for path in (self.peer_checks.parent, self.peer_checks, *reversed(build.parents[:3]), build):
            with self.subTest(path=path):
                path.rename(elsewhere)
                path.symlink_to(elsewhere, target_is_directory=True)
                try:
                    self.assertNotIn("checks", self.sweep("--free", "all", hours=15 * 24)["kinds"])
                    self.assertTrue((build / "target/spool").exists())
                finally:
                    path.unlink()
                    elsewhere.rename(path)
        self.assertEqual(self.freed("--free", "all", hours=15 * 24), {"checks"})
        self.assertFalse(build.exists())

    def test_a_folder_for_one_program_goes_once_nobody_holds_its_lock(self):
        folder = self.made()
        handle = storage.hold(str(folder / "lock"))
        if POSIX:  # Windows does not even show what is locked.
            self.assertEqual(self.sweep()["kinds"]["work"]["removable"], 0)
        self.assertEqual(self.freed("--free", 0), set())
        os.close(handle)
        self.assertEqual(self.freed("--free", 0, hours=0), set(), "it was used a moment ago")
        # A Mac has two temp folders, and both are used.
        self.given["WORK"] = str(self.root / "short")
        self.made("../short/spool-abc123")
        self.assertEqual(self.sweep()["kinds"]["work"]["items"], 2)
        self.assertEqual(self.freed("--free", 0), {"work"})
        self.assertEqual([*self.temp.iterdir(), *(self.root / "short").iterdir()], [])

    def test_a_name_alone_makes_no_folder_spools_own(self):
        kept = [self.made("spool-agent", note=None), self.made("spool-notes", note=b"mine\n"), self.made("other")]
        if POSIX:
            linked = self.made("spool-linked", note=None)
            (linked / "lock").symlink_to(self.file(self.root / "note", storage.NOTE))
            (self.temp / "spool-link").symlink_to(self.made("elsewhere"), target_is_directory=True)
            kept += [linked, self.temp / "elsewhere/t/output"]
        self.assertNotIn("work", self.sweep()["kinds"])
        self.assertEqual(self.freed("--free", "all"), set())
        self.assertTrue(all(path.exists() for path in kept))

    def test_a_tagged_cache_goes_when_it_was_idle_and_space_is_short(self):
        folder = self.target()
        source = self.file(self.work / "app/src/main.rs")
        self.file(self.work / storage.TAG, SIGNED)  # A listed folder never goes itself.
        self.assertEqual(self.freed("--free", 0), set())
        self.assertEqual(self.freed("--free", "all", hours=2), set())
        report = self.sweep()["kinds"]["caches"]
        self.assertEqual(report["removable"], report["bytes"])
        self.assertTrue(folder.exists())
        self.assertEqual(self.freed("--free", 1), {"caches"})
        self.assertEqual(list((self.work / "app").iterdir()), [source.parent])

    def test_many_removals_do_not_shift_the_remaining_rows(self):
        folders = [self.target(f"{n}/target") for n in range(40)]
        shifted = []

        class Counting(list):
            def pop(self, index=-1):
                at = index if index >= 0 else len(self) + index
                shifted.append(len(self) - at - 1)
                return super().pop(index)

        def counting(*args, **kwargs):
            return Counting(sorted(*args, **kwargs))

        with patch.object(storage, "sorted", counting, create=True):
            self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertFalse(any(folder.exists() for folder in folders))
        self.assertEqual(len(shifted), 40)
        self.assertEqual(sum(shifted), 0)

    def test_a_batch_counts_each_rows_locks_once(self):
        folders = [self.target(f"{n}/target") for n in range(32)]
        reads = []
        look = storage.Storage.look

        class Counting(list):
            def __len__(self):
                reads.append(1)
                return super().__len__()

        def counting(told, row):
            row = look(told, row)
            if row is not None:
                row.locks = Counting(row.locks)
            return row

        with patch.object(storage.Storage, "look", counting):
            self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertFalse(any(folder.exists() for folder in folders))
        self.assertEqual(len(reads), 32)

    def test_many_removals_ask_once_what_is_open(self):
        folders = [self.target(f"{n}/target") for n in range(20)]
        with patch.object(storage, "opened", wraps=set) as asked:
            self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertFalse(any(folder.exists() for folder in folders))
        self.assertEqual(asked.call_count, 2)  # At the start, and once for all that goes.

    def test_only_a_correct_tag_marks_a_cache(self):
        kept = [self.target("none", tag=None), self.target("wrong", tag=b"Signature: 8a477f597d28d172\n")]
        environment, checkout, strange = self.target("venv"), self.target("checkout"), self.target("odd", tag=None)
        self.file(environment / "pyvenv.cfg")
        self.file(checkout / ".git", b"gitdir: elsewhere\n")
        (strange / storage.TAG).mkdir()
        self.assertFalse(storage.tagged(str(environment)))
        kept += [environment, self.target("venv/lib/cache"), checkout, strange]
        if POSIX:
            linked = self.target("linked", tag=None)
            (linked / storage.TAG).symlink_to(self.file(self.root / "tag", SIGNED))
            kept.append(linked)
        self.assertEqual(self.freed("--free", "all"), set())
        self.assertTrue(all((path / "debug/deps/libapp.rlib").exists() for path in kept))

    @unittest.skipUnless(POSIX, "hard links")
    def test_a_tag_linked_from_outside_does_not_mark_a_cache(self):
        folder = self.target(tag=None)
        outside = self.file(self.root / storage.TAG, SIGNED)
        os.link(outside, folder / storage.TAG)
        self.assertFalse(storage.tagged(str(folder)))
        self.assertEqual(self.freed("--free", "all"), set())
        self.assertTrue((folder / "debug/deps/libapp.rlib").exists())
        self.assertEqual(outside.read_bytes(), SIGNED)

    def test_a_cache_in_use_stays_and_an_idle_one_inside_it_goes(self):
        # Somebody builds here, and somebody else works in a checkout there.
        busy, shared = self.target("busy"), self.target("shared")
        inner = [self.target("busy/other"), self.target("shared/clone/target")]
        self.file(shared / "clone/.git/HEAD")
        handle = storage.hold(str(busy / "debug/.cargo-lock"))
        report = self.sweep()["kinds"]["caches"]
        self.assertEqual(report["items"], 2, "what lies inside is not counted twice")
        self.assertTrue(0 < report["removable"] < report["bytes"])
        self.assertEqual(self.freed("--free", "all"), {"caches"})
        os.close(handle)
        self.assertTrue(all((path / "debug/deps/libapp.rlib").exists() for path in (busy, shared)))
        self.assertFalse(any(path.exists() for path in inner))

    def test_a_checkout_inside_a_cache_is_not_walked(self):
        folder = self.target("checkout")
        for n in range(6):
            self.file(folder / f".git/objects/{n}/object")
        scanned = []
        scandir = os.scandir

        def counting(path):
            scanned.append(path)
            return scandir(path)

        with patch.object(storage.os, "scandir", counting):
            row = storage.Storage(60).look(storage.Row("caches", str(folder), storage.tagged))
        self.assertTrue(row.active)
        walked = str(folder / ".git")
        inside = [path for path in scanned if path == walked or path.startswith(walked + os.sep)]
        self.assertEqual(inside, [])

    def test_measuring_only_matches_names_that_can_be_locks(self):
        folder = self.work / "plain"
        for n in range(40):
            self.file(folder / str(n))
        names = ("lock", "7.lock", ".cargo-build-lock")
        for name in names:
            self.file(folder / name, b"")
        told = storage.Storage(60)
        with patch.object(storage, "LOCK", wraps=storage.LOCK) as locks:
            row = told.look(storage.Row("caches", str(folder)))
        self.assertIsNotNone(row)
        self.assertTrue(row.idle)
        self.assertEqual(sorted(row.locks), sorted(os.sep + name for name in names))
        self.assertEqual(locks.fullmatch.call_count, 3)

    def test_measuring_with_no_open_files_does_not_make_keys_for_each_file(self):
        folder = self.work / "plain"
        for n in range(40):
            self.file(folder / f"parts/{n}")
        self.file(folder / storage.TAG, SIGNED)
        calls = []
        key = storage.key

        def counting(info):
            calls.append(1)
            return key(info)

        told = storage.Storage(60)
        with patch.object(storage, "key", counting):
            row = told.look(storage.Row("caches", str(folder), storage.tagged))
        self.assertIsNotNone(row)
        self.assertEqual(len(calls), 1)

    def test_dates_of_a_copy_and_the_last_reading_count(self):
        # An archive unpacks with the dates of its files, and a build reads old ones.
        copied, reading = self.target("copied"), self.target("reading")
        for path in (*copied.rglob("*"), copied):
            os.utime(path, (1, 1))
        self.assertEqual(self.freed("--free", "all", hours=1), set())
        os.utime(reading / "debug/deps/libapp.rlib", (time.time() + 23 * 3600, time.time()))
        self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertFalse(copied.exists())
        self.assertTrue(reading.exists())

    def test_what_is_listed_or_linked_twice_counts_once(self):
        folder = self.target()
        (self.root / "clones/app").mkdir(parents=True)
        for path in (self.cache(self.root / "clones/app") / "built/unit/0/target", self.made() / "t/target"):
            self.file(path / "big")
            self.file(path / storage.TAG, SIGNED)
        once = self.sweep()["kinds"]
        self.assertEqual({kind: row["items"] for kind, row in once.items()}, {"work": 1, "checks": 2, "caches": 1})
        self.given["CACHES"] = [str(folder.parent), str(self.work), str(self.root / "cache"), str(self.temp)]
        if POSIX:
            os.link(folder / "debug/deps/libapp.rlib", folder / "debug/libapp.rlib")
        self.assertEqual(self.sweep()["kinds"], once)

    def test_a_cache_scan_does_not_look_for_virtual_environments_twice(self):
        folder = self.target()
        models = storage.argparse.Namespace(found={})
        lexists = os.path.lexists
        checked = []

        def counting(path):
            if str(path).endswith("pyvenv.cfg"):
                checked.append(str(path))
            return lexists(path)

        with self.later(24), patch.object(storage.os.path, "lexists", counting):
            rows = list(storage.Storage(60).caches(models))
        self.assertEqual([row.path for row in rows], [str(folder)])
        self.assertEqual(checked, [])

    def test_a_cache_root_listed_twice_is_not_scanned_twice(self):
        folder = self.target()
        self.given["CACHES"] = [str(self.work), str(self.work)]
        scanned = []
        scandir = os.scandir

        def counting(path):
            scanned.append(path)
            return scandir(path)

        models = storage.argparse.Namespace(found={})
        with self.later(24), patch.object(storage.os, "scandir", counting):
            rows = list(storage.Storage(60).caches(models))
        self.assertEqual([row.path for row in rows], [str(folder)])
        self.assertEqual(scanned.count(str(self.work)), 1)

    def test_a_cache_scan_reads_the_list_of_cache_roots_once(self):
        class Counting(list):
            def __iter__(self):
                for item in super().__iter__():
                    self.reads += 1
                    yield item

            def __contains__(self, value):
                return any(item == value for item in self)

        roots = Counting(str(self.root / f"missing/{n}") for n in range(20))
        roots.reads = 0
        self.given["CACHES"] = roots
        models = storage.argparse.Namespace(found={})
        told = storage.Storage(60)
        list(told.caches(models))
        self.assertEqual(len(told.refused), 20)
        self.assertLessEqual(roots.reads, 20)

    def test_a_cache_root_inside_another_is_not_scanned_again(self):
        folder = self.work / "outer"
        roots = []
        for n in range(12):
            folder = folder / str(n)
            folder.mkdir(parents=True)
            roots.append(str(folder))
        self.file(folder / "data")
        self.given["CACHES"] = roots
        scanned = []
        scandir = os.scandir

        def counting(path):
            scanned.append(path)
            return scandir(path)

        models = storage.argparse.Namespace(found={})
        with patch.object(storage.os, "scandir", counting):
            list(storage.Storage(60).caches(models))
        self.assertEqual(scanned.count(str(folder)), 1)

    def test_a_cache_root_inside_a_found_cache_is_not_scanned(self):
        outer = self.target("outer")
        inner = self.target("outer/parts/inner")
        self.given["CACHES"] = [str(self.work), str(inner.parent)]
        models = storage.argparse.Namespace(found={})
        with self.later(24):
            rows = list(storage.Storage(60).caches(models))
        self.assertEqual([row.path for row in rows], [str(outer)])

    def test_separate_cache_roots_do_not_compare_every_found_cache(self):
        roots = []
        for n in range(20):
            folder = self.target(f"{n}/target")
            roots.append(str(folder.parent))
        self.given["CACHES"] = roots
        calls = 0
        normpath = os.path.normpath

        class Counting(str):
            def startswith(self, prefix, *args):
                nonlocal calls
                if isinstance(prefix, str) and prefix.endswith("target" + os.sep):
                    calls += 1
                return super().startswith(prefix, *args)

        def counting(path):
            return Counting(normpath(path))

        models = storage.argparse.Namespace(found={})
        with self.later(24), patch.object(storage.os.path, "normpath", counting):
            rows = list(storage.Storage(60).caches(models))
        self.assertEqual(len(rows), 20)
        self.assertLessEqual(calls, 19)

    def test_a_cache_scan_uses_directory_entries_for_child_stats(self):
        children = [self.work / str(n) for n in range(20)]
        for child in children:
            child.mkdir()
        lstat = os.lstat
        checked = []

        def counting(path):
            if path in {str(child) for child in children}:
                checked.append(path)
            return lstat(path)

        models = storage.argparse.Namespace(found={})
        with patch.object(storage.os, "lstat", counting):
            self.assertEqual(list(storage.Storage(60).caches(models)), [])
        self.assertEqual(checked, [])

    def test_a_cache_root_that_vanishes_as_the_scan_starts_is_skipped(self):
        root = self.work / "gone"
        root.mkdir()
        self.given["CACHES"] = [str(root)]
        realpath = os.path.realpath

        def meanwhile(path):
            if path == str(root) and root.exists():
                root.rmdir()
            return realpath(path)

        models = storage.argparse.Namespace(found={})
        told = storage.Storage(60)
        with patch.object(storage.os.path, "realpath", meanwhile):
            self.assertEqual(list(told.caches(models)), [])

    def test_a_cache_entry_that_vanishes_when_inspected_hides_no_other(self):
        folder = self.target()
        scandir = os.scandir

        class Entry:
            name = "gone"
            path = str(self.work / name)

            def is_dir(self, **more):
                raise FileNotFoundError(self.path)

        def entries(path):
            if path != str(self.work):
                return scandir(path)

            def reading():
                yield Entry()
                with scandir(path) as items:
                    yield from items
            return contextlib.closing(reading())

        models = storage.argparse.Namespace(found={})
        with self.later(24), patch.object(storage.os, "scandir", entries):
            rows = list(storage.Storage(60).caches(models))
        self.assertEqual([row.path for row in rows], [str(folder)])

    def test_a_folder_that_vanishes_as_it_is_listed_hides_no_other(self):
        keep, gone = self.temp / "spool-keep", self.temp / "spool-gone"
        keep.mkdir()
        gone.mkdir()
        scandir = os.scandir

        def meanwhile(path):
            if path != str(self.temp):
                return scandir(path)
            with scandir(path) as items:
                items = list(items)
            gone.rmdir()

            def reading():
                yield from items
            return contextlib.closing(reading())

        with patch.object(storage.os, "scandir", meanwhile):
            self.assertEqual({item.name for item in storage.folders(str(self.temp))}, {"spool-keep"})

    def test_a_folder_entry_that_cannot_be_inspected_hides_no_other(self):
        keep = self.temp / "spool-keep"
        keep.mkdir()
        scandir = os.scandir

        class Entry:
            name = "spool-closed"
            path = str(self.temp / name)

            def is_dir(self, **more):
                return True

            def stat(self, **more):
                raise PermissionError(13, "Permission denied")

        def entries(path):
            if path != str(self.temp):
                return scandir(path)
            with scandir(path) as items:
                found = [item for item in items if item.name == "spool-keep"]

            def reading():
                yield from found
                yield Entry()
            return contextlib.closing(reading())

        with patch.object(storage.os, "scandir", entries):
            self.assertEqual({item.name for item in storage.folders(str(self.temp))}, {"spool-keep"})

    def test_another_disk_is_left_alone(self):
        folder = self.target()
        look, lstat = storage.Storage.look, os.lstat

        def away(told, row):
            row = look(told, row)
            row.key = row.key[0] + 1, 0
            return row

        def moved(path):
            info = lstat(path)
            info = {name: getattr(info, name) for name in dir(info) if name.startswith("st_")}
            return storage.argparse.Namespace(**{**info, "st_dev": info["st_dev"] + (Path(path) == folder)})
        with patch.object(storage.Storage, "look", away), patch.object(storage.Storage, "together") as remove:
            remove.side_effect = lambda rows: [1] * len(rows)
            self.assertEqual(self.freed("--free", 1), set(), "it would not help where space is short")
            self.assertEqual(self.freed("--free", "all"), {"caches"})
        if POSIX:  # A disk can be mounted inside a cache.
            with patch.object(storage.os, "lstat", moved):
                self.assertIsNone(storage.Storage(60).look(storage.Row("caches", str(folder))))

    def test_space_freed_on_another_disk_does_not_count_against_this_one(self):
        self.made()
        self.target()
        look = storage.Storage.look

        def away(told, row):
            row = look(told, row)
            if row.kind == "work":
                row.key = row.key[0] + 1, row.key[1]
            return row

        with patch.object(storage.Storage, "look", away), patch.object(storage.Storage, "together") as remove:
            remove.side_effect = lambda rows: [1] * len(rows)
            self.assertEqual(self.freed("--free", 1), {"work", "caches"})

    @unittest.skipUnless(POSIX, "hard links")
    def test_a_file_linked_from_outside_counts_as_no_free_space(self):
        plain, linked = self.target("plain"), self.target("linked")
        self.file(plain / "debug/deps/shared.rlib")
        os.link(self.precious, linked / "debug/deps/shared.rlib")
        told = storage.Storage(60)
        with self.later(24):
            plain_row = told.look(storage.Row("caches", str(plain), storage.tagged))
            linked_row = told.look(storage.Row("caches", str(linked), storage.tagged))
        self.assertLess(linked_row.bytes, plain_row.bytes)

    @unittest.skipUnless(POSIX, "links")
    def test_no_link_leads_anywhere(self):
        elsewhere = self.root / "elsewhere"
        self.file(elsewhere / "cache/big")
        self.file(elsewhere / "cache" / storage.TAG, SIGNED)
        (self.work / "link").symlink_to(elsewhere, target_is_directory=True)
        folder = self.target()
        (folder / "debug/source").symlink_to(self.precious.parent, target_is_directory=True)
        (folder / "debug/thesis").symlink_to(self.precious)
        os.link(self.precious, folder / "debug/hard")
        self.assertEqual(self.sweep()["kinds"]["caches"]["items"], 1)
        self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertFalse(folder.exists())
        self.assertTrue((elsewhere / "cache/big").exists())
        # What the operator listed has to be a real folder, and so has Spool's own.
        (self.home / "away").symlink_to(elsewhere, target_is_directory=True)
        self.given["CACHES"] = [str(self.work / "link"), str(self.root / "nothing"), "~/away", str(self.root)]
        (self.root / "clones/other").mkdir(parents=True)
        lost = self.cache(self.root / "clones/gone/objects")
        self.checks.rename(self.root / "moved")
        self.checks.symlink_to(self.root / "moved", target_is_directory=True)
        report = self.sweep("--free", "all")
        self.assertEqual(report["refused"], {
            str(self.work / "link"): f"is a link to {elsewhere}, list that folder instead", str(self.root / "nothing"): "is not there, create it or list an existing folder instead",
            "~/away": f"is a link to {elsewhere}, list that folder instead", str(self.root): "holds a whole home folder, list a smaller folder instead",
            str(self.checks): f"is a link to {self.root / 'moved'}, replace it with a real folder and clean again"})
        self.assertIn("replace it with a real folder and clean again", report["refused"][str(self.checks)])
        self.assertEqual(report["kinds"], {})
        self.assertTrue((elsewhere / "cache/big").exists() and (self.root / "moved" / lost.name).exists())

    @unittest.skipUnless(POSIX, "links")
    def test_a_linked_cache_root_is_resolved_once(self):
        root = self.work / "linked"
        root.symlink_to(self.precious.parent, target_is_directory=True)
        self.given["CACHES"] = [str(root)]
        models = storage.argparse.Namespace(found={})
        told = storage.Storage(60)
        with patch.object(storage.os.path, "realpath", wraps=os.path.realpath) as resolved:
            self.assertEqual(list(told.caches(models)), [])
        self.assertEqual(resolved.call_args_list.count(((str(root),), {})), 1)
        self.assertEqual(told.refused, {str(root): f"is a link to {self.precious.parent}, list that folder instead"})

    @unittest.skipUnless(POSIX, "links")
    def test_a_linked_cache_root_says_to_list_the_folder_it_leads_to(self):
        self.target("real/target")
        link = self.work / "link"
        link.symlink_to(self.work / "real", target_is_directory=True)
        self.given["CACHES"] = [str(link)]
        self.assertEqual(self.sweep()["refused"], {
            str(link): f"is a link to {self.work / 'real'}, list that folder instead"})
        self.given["CACHES"] = [str(self.work / "real")]
        self.assertEqual(self.sweep()["kinds"]["caches"]["items"], 1)

    def test_a_missing_cache_root_says_how_to_continue(self):
        missing = self.work / "missing"
        self.given["CACHES"] = [str(missing)]
        self.assertEqual(self.sweep()["refused"], {
            str(missing): "is not there, create it or list an existing folder instead"})
        missing.mkdir()
        self.assertEqual(self.sweep()["refused"], {})

    def test_a_cache_root_that_is_a_file_says_to_list_a_folder(self):
        file = self.file(self.work / "notes.txt")
        self.given["CACHES"] = [str(file)]
        self.assertEqual(self.sweep()["refused"], {str(file): "is a file, list a folder instead"})

    def test_a_relative_cache_root_says_to_list_its_full_path(self):
        missing = os.path.join(self.root.name, "missing")
        self.assertFalse(os.path.exists(missing))
        self.given["CACHES"] = [".", missing]
        report = self.sweep("--free", "all")
        why = "is not an absolute path, list its full path instead"
        self.assertEqual(report["refused"], {".": why, missing: why})

    def test_a_cache_scan_that_runs_out_of_time_says_how_to_continue(self):
        told = storage.Storage(0)
        models = storage.argparse.Namespace(found={})
        self.assertEqual(list(told.caches(models)), [])
        self.assertFalse(told.complete)
        self.assertEqual(told.refused, {
            str(self.work): "was not scanned in full before time ran out, clean again with more seconds"})

    def test_a_cache_root_that_cannot_be_read_is_reported(self):
        scandir = os.scandir

        def denied(path):
            if path == str(self.work):
                raise PermissionError(13, "Permission denied")
            return scandir(path)

        with patch.object(storage.os, "scandir", denied):
            report = self.sweep()
        self.assertFalse(report["complete"])
        self.assertEqual(list(report["refused"]), [str(self.work)])
        self.assertIn("cannot be read (Permission denied)", report["refused"][str(self.work)])
        self.assertIn("check that this cache folder is yours and can be read", report["refused"][str(self.work)])

    def test_an_unreadable_inner_folder_does_not_hide_other_caches(self):
        closed = self.work / "closed"
        closed.mkdir()
        folder = self.target()
        scandir = os.scandir

        def denied(path):
            if path == str(closed):
                raise PermissionError(13, "Permission denied")
            return scandir(path)

        with patch.object(storage.os, "scandir", denied):
            report = self.sweep()
        self.assertFalse(report["complete"])
        self.assertEqual(report["refused"], {
            str(closed): "cannot be read (Permission denied), "
                         "check that this cache folder is yours and can be read"})
        self.assertEqual(report["kinds"]["caches"]["items"], 1)
        self.assertTrue(folder.exists())

    def test_a_cache_root_named_home_says_to_list_a_smaller_folder(self):
        self.given["CACHES"] = ["~"]
        report = self.sweep("--free", "all")
        self.assertEqual(report["refused"], {"~": "holds a whole home folder, list a smaller folder instead"})

    @unittest.skipUnless(POSIX, "links")
    def test_builds_behind_a_link_are_not_those_of_a_check_cache(self):
        (self.root / "clones/app").mkdir(parents=True)
        built = self.cache(self.root / "clones/app") / "built"
        built.rename(self.root / "elsewhere")
        built.symlink_to(self.root / "elsewhere", target_is_directory=True)
        report = self.sweep()["kinds"]["checks"]
        self.assertEqual((report["items"], report["removable"]), (0, 0))
        self.assertEqual(self.freed("--free", "all"), set())
        self.assertTrue((self.root / "elsewhere/unit/0/target/debug/spool").exists())

    def test_windows_is_asked_again_while_something_reads_a_file_in_the_folder(self):
        said = [PermissionError(13, "in use"), PermissionError(13, "in use"), "moved"]
        with patch.object(storage.time, "sleep") as sleep, patch.object(storage.os, "rename", side_effect=said):
            with patch.object(storage, "WINDOWS", False), self.assertRaises(PermissionError):
                storage.patiently(storage.os.rename, "a", "b")
            with patch.object(storage, "WINDOWS", True):
                self.assertEqual(storage.patiently(storage.os.rename, "a", "b"), "moved")
        self.assertEqual(sleep.call_count, 1)

    @unittest.skipIf(POSIX, "junctions")
    def test_a_junction_leads_nowhere(self):
        from _winapi import CreateJunction

        folder = self.target()
        for place in (folder, folder / "debug/deps"):
            CreateJunction(str(self.precious.parent), str(place / "away"))
        # Files that nobody may write to are made writable first. Not those over there.
        for file in (self.precious, folder / "debug/deps/libapp.rlib"):
            file.chmod(0o400)
        self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertFalse(folder.exists() or os.access(self.precious, os.W_OK))
        self.precious.chmod(0o600)

    @unittest.skipUnless(POSIX, "links")
    def test_clear_never_empties_a_folder_behind_a_link(self):
        outside = self.file(self.root / "outside/kept").parent
        linked = self.root / "linked"
        linked.symlink_to(outside, target_is_directory=True)
        storage.clear(str(linked))
        self.assertTrue((outside / "kept").exists())
        self.assertFalse(linked.exists())

    @unittest.skipUnless(POSIX, "links")
    def test_clear_does_not_chmod_files_behind_a_link(self):
        folder = self.target()
        (folder / "debug/deps/link").symlink_to(self.precious)
        self.precious.chmod(0o400)
        self.addCleanup(self.precious.chmod, 0o600)
        rmtree, calls = shutil.rmtree, 0

        def once(path):
            nonlocal calls
            calls += 1
            if calls == 1:
                raise PermissionError(13, "denied")
            return rmtree(path)

        with patch.object(storage, "WINDOWS", True), patch.object(storage.shutil, "rmtree", once):
            storage.clear(str(folder))
        self.assertFalse(folder.exists())
        self.assertEqual(self.precious.stat().st_mode & 0o777, 0o400)

    @unittest.skipUnless(POSIX, "hard links")
    def test_clear_does_not_chmod_files_linked_from_outside(self):
        folder = self.target()
        os.link(self.precious, folder / "debug/deps/hard")
        self.precious.chmod(0o400)
        self.addCleanup(self.precious.chmod, 0o600)
        rmtree, calls = shutil.rmtree, 0

        def once(path):
            nonlocal calls
            calls += 1
            if calls == 1:
                raise PermissionError(13, "denied")
            return rmtree(path)

        with patch.object(storage, "WINDOWS", True), patch.object(storage.shutil, "rmtree", once):
            storage.clear(str(folder))
        self.assertFalse(folder.exists())
        self.assertEqual(self.precious.stat().st_mode & 0o777, 0o400)

    def test_leftovers_are_told_and_go_only_when_the_operator_allows_it(self):
        old, small = self.temp / "tmp.abc", self.temp / "small"
        for n in range(6):
            self.file(old / f".rustup/toolchains/stable/{n}")
        self.file(small / "note", b"x")
        image = self.file(self.temp / "image.iso", BLOCK * 6)
        report = self.sweep()["kinds"]["leftovers"]
        self.assertTrue(200_000 < report["removable"] < report["bytes"])
        for args, hours in ((("all",), 24), ((0, "--leftovers"), 24), (("all", "--leftovers"), 11)):
            self.assertEqual(self.freed("--free", *args, hours=hours), set())
        self.assertTrue(old.exists() and image.exists())
        self.target()
        self.assertNotIn("leftovers", self.sweep("--free", 1)["kinds"], "there was enough without them")
        short = self.sweep("--free", 1)["kinds"]
        self.assertEqual((short["leftovers"]["bytes"], short["leftovers"]["freed"]), (report["bytes"], 0))
        self.assertEqual(self.freed("--free", "all", "--leftovers"), {"leftovers"})
        self.assertEqual(list(self.temp.iterdir()), [small])

    def test_a_model_in_the_temp_folder_is_no_leftover(self):
        hub = self.temp / "hub"
        model = self.file(hub / "models--org--name/snapshots/1/model.safetensors", BLOCK * 6)
        image = self.file(self.temp / "image.iso", BLOCK * 6)
        with patch.dict(os.environ, {"HF_HUB_CACHE": str(hub)}):
            self.assertEqual(self.freed("--free", "all", "--leftovers"), {"leftovers"})
        self.assertTrue(model.exists())
        self.assertFalse(image.exists())

    def test_a_leftover_that_holds_a_model_is_not_measured(self):
        hub = self.temp / "hub"
        self.file(hub / "models--org--name/snapshots/1/model.safetensors", BLOCK * 6)
        image = self.file(self.temp / "image.iso", BLOCK * 6)
        measure = storage.Storage.measure
        measured = []

        def counting(told, row, path, busy, **more):
            if row.kind == "leftovers":
                measured.append(row.path)
            return measure(told, row, path, busy, **more)

        with patch.dict(os.environ, {"HF_HUB_CACHE": str(hub)}), \
                patch.object(storage.Storage, "measure", counting):
            self.sweep()
        self.assertEqual(measured, [str(image)])

    def test_a_temp_folder_inside_a_model_has_no_leftovers(self):
        model = self.root / "hub/models--org--name"
        weights = self.file(model / "blobs/weights", BLOCK * 6)
        self.given["TEMP"] = str(weights.parent)
        with patch.dict(os.environ, {"HF_HUB_CACHE": str(model.parent)}):
            self.assertEqual(self.freed("--free", "all", "--leftovers"), set())
        self.assertTrue(weights.exists())

    def test_leftovers_do_not_each_walk_the_parents_of_every_model(self):
        hub = self.temp / "hub"
        model = hub / "models--org--name"
        self.file(model / "snapshots/1/model.safetensors")
        for n in range(10):
            self.file(self.temp / f"note{n}", b"x")
        with patch.dict(os.environ, {"HF_HUB_CACHE": str(hub)}), \
                patch.object(storage.os.path, "dirname", wraps=os.path.dirname) as parent:
            report = self.sweep()
        self.assertEqual(report["kinds"]["leftovers"]["items"], 10)
        self.assertEqual(parent.call_args_list.count(((str(model),), {})), 1)

    def test_leftovers_inside_a_model_are_not_measured(self):
        model = self.root / "hub/models--org--name"
        weights = self.file(model / "blobs/weights", BLOCK * 6)
        for n in range(12):
            self.file(weights.parent / f"part{n}/data", b"x")
        self.given["TEMP"] = str(weights.parent)
        measure = storage.Storage.measure
        measured = []

        def counting(told, row, path, busy, **more):
            if row.kind == "leftovers":
                measured.append(row.path)
            return measure(told, row, path, busy, **more)

        with patch.dict(os.environ, {"HF_HUB_CACHE": str(model.parent)}):
            with patch.object(storage.Storage, "measure", counting):
                report = self.sweep("--free", "all", "--leftovers")
        self.assertEqual(measured, [])
        self.assertNotIn("leftovers", report["kinds"])
        self.assertTrue(weights.exists())

    def test_recently_read_leftovers_stay_until_they_are_idle(self):
        image = self.file(self.temp / "image.iso", BLOCK * 6)
        download = self.file(self.temp / "download/image.iso", BLOCK * 6)
        recent = time.time() + 23 * 3600
        for file in (image, download):
            os.utime(file, (recent, file.stat().st_mtime))
        self.assertEqual(self.freed("--free", "all", "--leftovers"), set())
        self.assertTrue(image.exists() and download.exists())
        self.assertEqual(self.freed("--free", "all", "--leftovers", hours=36), {"leftovers"})
        self.assertFalse(image.exists() or download.exists())

    def test_leftovers_that_belong_to_somebody_else_are_not_errors(self):
        foreign = self.file(self.temp / "large.iso", BLOCK * 6)
        with patch.object(storage, "USER", storage.USER + 1):
            report = self.sweep("--free", "all", "--leftovers")
        self.assertTrue(report["complete"])
        self.assertNotIn(str(foreign), report["refused"])
        self.assertTrue(foreign.exists())

    def test_a_leftover_that_cannot_be_read_hides_no_other(self):
        denied = self.file(self.temp / "denied.iso", BLOCK * 6)
        image = self.file(self.temp / "image.iso", BLOCK * 6)
        scandir = os.scandir

        class Entry:
            def __init__(self, item):
                self._item, self.name, self.path = item, item.name, item.path

            def is_dir(self, *args, **more):
                return self._item.is_dir(*args, **more)

            def is_symlink(self):
                return self._item.is_symlink()

            def stat(self, *args, **more):
                if self.path == str(denied):
                    raise PermissionError(13, "Permission denied")
                return self._item.stat(*args, **more)

        def entries(path):
            if path != str(self.temp):
                return scandir(path)

            def reading():
                with scandir(path) as items:
                    for item in items:
                        yield Entry(item)
            return contextlib.closing(reading())

        with patch.object(storage.os, "scandir", entries):
            report = self.sweep()
        self.assertFalse(report["complete"])
        self.assertEqual(report["kinds"]["leftovers"]["items"], 1)
        self.assertGreater(report["kinds"]["leftovers"]["removable"], 0)
        self.assertIn("cannot be read (Permission denied)", report["refused"][str(denied)])
        self.assertTrue(image.exists())

    def test_only_the_temp_folder_of_the_system_has_leftovers(self):
        kept = [self.file(folder / "film", BLOCK * 6) for folder in (self.home / "Movies", self.work)]
        for place in (self.home, self.root):
            self.given["TEMP"] = str(place)
            self.assertNotIn("leftovers", self.sweep("--free", "all", "--leftovers")["kinds"])
        if POSIX:  # TMPDIR can lead into a project.
            self.given["TEMP"] = str(self.work)
            with patch.object(storage, "TEMPS", [str(self.temp)]):
                self.assertNotIn("leftovers", self.sweep("--free", "all", "--leftovers")["kinds"])
        self.assertTrue(all(path.exists() for path in kept))

    def test_leftovers_refuses_the_root_folder(self):
        told = storage.Storage(60)
        root = os.path.splitdrive(told.home)[0] + os.sep
        told.home = "C:/home" if root.upper().startswith("D:") else "D:/home"
        with patch.object(storage, "WINDOWS", True), \
                patch.object(storage.os.path, "realpath", return_value=root), \
                patch.object(storage.os, "scandir", side_effect=AssertionError("must not scan root")):
            self.assertEqual(list(told.leftovers()), [])

    def test_a_temp_folder_that_is_not_there_does_not_hide_what_was_freed(self):
        folder, lost = self.target(), self.temp / "deleted"
        self.given["TEMP"] = str(lost)
        report = self.sweep("--free", "all")
        self.assertFalse(folder.exists())
        self.assertGreater(report["kinds"]["caches"]["freed"], 0)
        self.assertEqual(list(report["refused"]), [str(lost)])
        self.assertIn("check that this temp folder exists", report["refused"][str(lost)])

    def test_an_unreadable_temp_folder_marks_the_sweep_incomplete(self):
        lost = self.temp / "deleted"
        self.given["TEMP"] = str(lost)
        report = self.sweep()
        self.assertFalse(report["complete"])
        self.assertEqual(list(report["refused"]), [str(lost)])

    def test_a_folder_that_a_build_takes_away_does_not_hide_what_was_freed(self):
        busy, inner, work = self.target("busy"), self.target("busy/other"), self.made()
        (busy / "incremental").mkdir()
        self.addCleanup(os.close, storage.hold(str(busy / "debug/.cargo-lock")))
        look = storage.Storage.look

        def meanwhile(told, row):
            seen = look(told, row)
            if row.path == str(busy):
                (busy / "incremental").rmdir()
            return seen
        with patch.object(storage.Storage, "look", meanwhile):
            self.assertEqual(self.freed("--free", "all"), {"work", "caches"})
        self.assertFalse(work.exists() or inner.exists())
        self.assertTrue((busy / "debug/deps/libapp.rlib").exists())

    # What happens between the look and the removal.

    def test_what_took_the_place_of_a_folder_stays(self):
        folder = self.target()
        told, row = self.seen(folder)
        folder.rename(self.work / "app/renamed")
        self.file(self.target() / "thesis.txt")
        with patch.object(storage.os, "rename", side_effect=AssertionError("not even for a moment")):
            self.assertEqual(told.remove(row), 0)
        self.assertTrue((folder / "thesis.txt").exists())
        self.assertTrue((self.work / "app/renamed/debug/deps/libapp.rlib").exists())

    @unittest.skipUnless(POSIX, "links")
    def test_a_link_that_took_the_place_of_a_folder_is_not_followed(self):
        # The same folder, but now a link leads there.
        folder = self.target()
        told, row = self.seen(folder)
        (self.work / "app").rename(self.root / "moved")
        (self.work / "app").symlink_to(self.root / "moved", target_is_directory=True)
        self.assertEqual(told.remove(row), 0)
        self.assertTrue((self.root / "moved/target/debug/deps/libapp.rlib").exists())
        # A link to something else.
        folder = self.target("second/target")
        told, row = self.seen(folder)
        folder.rename(self.work / "second/was")
        folder.symlink_to(self.precious.parent, target_is_directory=True)
        self.assertEqual(told.remove(row), 0)
        self.assertTrue(folder.is_symlink())

    @unittest.skipUnless(POSIX, "links")
    def test_a_link_that_came_before_the_look_empties_no_other_folder(self):
        folder, other = self.made(), self.made("spool-other")
        self.addCleanup(os.close, storage.hold(str(other / "lock")))  # another job works there
        told = storage.Storage(60)
        row = next(row for row in told.work() if row.path == str(folder))
        shutil.rmtree(folder)
        folder.symlink_to(other, target_is_directory=True)
        with self.later(24):
            seen = told.look(row)
        if seen:
            told.remove(seen)
        self.assertTrue((other / "t/output").exists())
        self.assertIsNone(seen)

    @unittest.skipUnless(POSIX, "links")
    def test_a_lock_behind_a_link_is_not_opened(self):
        folder = self.target()
        told, row = self.seen(folder)
        outside = self.file(self.precious.parent / ".cargo-lock", b"")
        shutil.rmtree(folder / "debug")
        (folder / "debug").symlink_to(self.precious.parent, target_is_directory=True)
        with patch.object(storage.os, "open", wraps=os.open) as opened:
            self.assertEqual(told.remove(row), 0)
        self.assertEqual(opened.call_count, 0)
        self.assertTrue(outside.exists())

    @unittest.skipUnless(POSIX, "links")
    def test_a_lock_in_a_linked_base_is_not_opened(self):
        outside = self.file(self.precious.parent / "lock", b"")
        link = self.root / "linked"
        link.symlink_to(self.precious.parent, target_is_directory=True)
        with patch.object(storage.os, "open", wraps=os.open) as opened, self.assertRaises(OSError):
            storage.hold(str(link / "lock"), str(link))
        self.assertEqual(opened.call_count, 0)
        self.assertTrue(outside.exists())

    @unittest.skipUnless(POSIX, "links")
    def test_hold_opens_a_lock_under_a_linked_folder(self):
        folder = self.target()
        link = self.root / "linked"
        link.symlink_to(folder, target_is_directory=True)
        handle = storage.hold(str(link / "debug/.cargo-lock"))
        os.close(handle)

    @unittest.skipUnless(POSIX, "hard links")
    def test_a_cache_with_a_lock_linked_from_outside_stays(self):
        folder = self.target()
        lock = folder / "debug/.cargo-lock"
        lock.unlink()
        outside = self.file(self.precious.parent / "lock", b"")
        os.link(outside, lock)
        self.assertEqual(self.freed("--free", "all"), set())
        self.assertTrue(lock.exists())

    @unittest.skipUnless(POSIX, "named pipes")
    def test_a_pipe_is_not_opened_as_a_cleanup_lock(self):
        folder = self.target()
        lock = folder / "debug/.cargo-lock"
        lock.unlink()
        os.mkfifo(lock)
        with patch.object(storage.os, "open", side_effect=AssertionError("must not open a pipe")):
            with self.assertRaises(OSError):
                storage.hold(str(lock), str(folder))
        self.assertEqual(self.freed("--free", "all"), set())
        self.assertTrue((folder / "debug/deps/libapp.rlib").exists())

    def test_a_lock_replaced_while_opening_is_refused(self):
        lock = self.file(self.root / "lock", b"old")
        replacement = self.file(self.root / "replacement", b"new")
        opened = os.open

        def meanwhile(path, flags):
            if path == str(lock):
                lock.rename(self.root / "old-lock")
                replacement.rename(lock)
            return opened(path, flags)

        with patch.object(storage.os, "open", meanwhile):
            with self.assertRaises(OSError):
                handle = storage.hold(str(lock))
                os.close(handle)
        self.assertEqual(lock.read_bytes(), b"new")
        self.assertEqual((self.root / "old-lock").read_bytes(), b"old")

    def test_another_users_lock_is_not_opened(self):
        lock = self.file(self.root / "lock", b"x")
        with patch.object(storage, "USER", storage.USER + 1), \
                patch.object(storage.os, "open", wraps=os.open) as opened:
            with self.assertRaises(OSError):
                storage.hold(str(lock))
        opened.assert_not_called()
        self.assertEqual(lock.read_bytes(), b"x")

    def test_look_tries_no_locks_of_a_folder_that_was_used_recently(self):
        folder = self.target()
        for n in range(4):
            self.file(folder / f"debug/{n}/.cargo-lock", b"")
        told = storage.Storage(60)
        for hours, tried in ((0, 0), (24, 5)):
            with self.subTest(hours=hours), self.later(hours), \
                    patch.object(storage, "hold", wraps=storage.hold) as held:
                row = told.look(storage.Row("caches", str(folder), storage.tagged, 3 * storage.HOUR))
                self.assertEqual(row.idle, tried > 0)
                self.assertEqual(held.call_count, tried)

    def test_look_stops_checking_locks_once_one_is_held(self):
        folder = self.target()
        locks = [folder / "debug/.cargo-lock", *(self.file(folder / f"debug/{n}/.cargo-lock", b"") for n in range(4))]
        for lock in locks:
            self.addCleanup(os.close, storage.hold(str(lock)))
        told = storage.Storage(60)
        with patch.object(storage, "hold", wraps=storage.hold) as held:
            row = told.look(storage.Row("caches", str(folder), storage.tagged))
        self.assertTrue(row.active)
        self.assertEqual(held.call_count, 1)

    def test_a_folder_that_changed_since_the_look_is_put_back(self):
        def build_started(folder):
            self.addCleanup(os.close, storage.hold(str(folder / "debug/.cargo-lock")))

        def written(folder):
            self.file(folder / "debug/deps/new.rlib", b"new")

        def moved_in(folder):
            self.file(self.work / "report.txt").rename(folder / "report.txt")

        def cloned_into(folder):
            (folder / "clone/.git").mkdir(parents=True)

        def no_longer_tagged(folder):
            (folder / storage.TAG).write_bytes(b"")

        def copied_over(folder):
            self.file(folder / "debug/deps/libapp.rlib", b"new")
            os.utime(folder / "debug/deps/libapp.rlib", (1, 1))

        for change in (build_started, written, moved_in, cloned_into, no_longer_tagged, *[copied_over] * POSIX):
            with self.subTest(change.__name__):
                folder = self.target(change.__name__)
                told, row = self.seen(folder)
                time.sleep(0.02)
                change(folder)
                before = sorted(p.relative_to(folder) for p in folder.rglob("*"))
                self.assertEqual(told.remove(row), 0)
                self.assertEqual(sorted(p.relative_to(folder) for p in folder.rglob("*")), before)

    def test_a_build_that_stays_keeps_its_list(self):
        (self.root / "clones/app").mkdir(parents=True)
        build = self.cache(self.root / "clones/app") / "built/unit/0"
        listed = build.with_suffix(".json")
        told, row = self.seen(build, "checks", build=True)
        with patch.object(storage, "opened", return_value=None):
            self.assertEqual(told.remove(row), 0)
        self.assertTrue(build.exists() and listed.exists())
        told, row = self.seen(build, "checks", build=True)
        with patch.object(storage, "opened", return_value={row.key}):
            self.assertEqual(told.remove(row), 0)
        self.assertTrue(build.exists() and listed.exists())
        told, row = self.seen(build, "checks", build=True)
        with patch.object(storage.os, "rename", side_effect=OSError):
            self.assertEqual(told.remove(row), 0)
        self.assertTrue(build.exists() and listed.exists())
        told, row = self.seen(build, "checks", build=True)
        time.sleep(0.02)
        self.file(build / "target/debug/new", b"new")
        self.assertEqual(told.remove(row), 0)
        self.assertTrue(build.exists() and listed.exists())
        told, row = self.seen(build, "checks", build=True)
        self.assertGreater(told.remove(row), 0)
        self.assertFalse(build.exists() or listed.exists())

    def test_a_build_that_starts_in_the_middle_keeps_its_new_folder(self):
        for unsure in (False, True):
            folder = self.target()
            told, row = self.seen(folder)

            def meanwhile():
                self.file(folder / "debug/deps/new.rlib", b"new")
                return None if unsure else set()
            with patch.object(storage, "opened", meanwhile):
                self.assertEqual(told.remove(row) == 0, unsure)
            self.assertEqual([p.name for p in folder.rglob("*.rlib")], ["new.rlib"])
            # The name was taken, so the old folder waits for the next sweep.
            self.assertEqual(len(list(folder.parent.iterdir())), 2 if unsure else 1)
            self.assertEqual(self.freed("--free", "all", hours=0), {"caches"} if unsure else set())
            self.assertEqual(list(folder.parent.iterdir()), [folder])
            shutil.rmtree(folder)

    def test_a_build_whose_list_was_deleted_since_the_look_stays(self):
        (self.root / "clones/app").mkdir(parents=True)
        build = self.cache(self.root / "clones/app") / "built/unit/0"
        listed = build.with_suffix(".json")
        told, row = self.seen(build, "checks", build=True)
        listed.unlink()
        self.assertEqual(told.remove(row), 0)
        self.assertTrue((build / "target/debug/spool").exists())

    def test_a_build_whose_list_is_written_in_the_middle_stays(self):
        (self.root / "clones/app").mkdir(parents=True)
        build = self.cache(self.root / "clones/app") / "built/unit/0"
        listed = build.with_suffix(".json")
        told, row = self.seen(build, "checks", build=True)
        rename = os.rename

        def meanwhile(source, target):
            moved = rename(source, target)
            if source == build.name:
                self.file(listed, b"new list")
            return moved

        with patch.object(storage.os, "rename", meanwhile):
            self.assertEqual(told.remove(row), 0)
        self.assertEqual(listed.read_bytes(), b"new list")
        self.assertTrue((build / "target/debug/spool").exists())

    def test_windows_is_asked_again_while_putting_a_folder_back(self):
        folder = self.target()
        (folder / "debug/.cargo-lock").unlink()
        told, row = self.seen(folder)
        rename = os.rename
        calls = 0

        def meanwhile(source, target):
            nonlocal calls
            calls += 1
            if calls == 2:
                raise PermissionError(13, "in use")
            moved = rename(source, target)
            if calls == 1:
                new = folder.parent / target / "debug/deps/new.rlib"
                self.file(new, b"new")
                os.utime(new, (row.used + 1, row.used + 1))
            return moved

        with patch.object(storage, "WINDOWS", True), patch.object(storage.time, "sleep"):
            with patch.object(storage.os, "rename", meanwhile):
                self.assertEqual(told.remove(row), 0)
        self.assertEqual(calls, 3)
        self.assertTrue((folder / "debug/deps/libapp.rlib").exists())
        self.assertTrue((folder / "debug/deps/new.rlib").exists())

    @unittest.skipUnless(POSIX, "file change times")
    def test_a_rewritten_leftover_with_its_old_modification_time_stays(self):
        image = self.file(self.temp / "image.iso", BLOCK * 6)
        told, row = self.seen(image, "leftovers")
        before = image.stat()
        time.sleep(0.02)
        image.write_bytes(b"new data")
        os.utime(image, ns=(before.st_atime_ns, before.st_mtime_ns))
        self.assertEqual(told.remove(row), 0)
        self.assertEqual(image.read_bytes(), b"new data")

    def test_a_new_file_created_in_the_middle_is_not_overwritten(self):
        image = self.file(self.temp / "image.iso", BLOCK * 6)
        told, row = self.seen(image, "leftovers")

        def meanwhile():
            self.file(image, b"new data")
            return None
        with patch.object(storage, "opened", meanwhile):
            self.assertEqual(told.remove(row), 0)
        self.assertEqual(image.read_bytes(), b"new data")
        self.assertEqual(len(list(self.temp.iterdir())), 2)

    def test_what_a_program_has_open_stays(self):
        program = "import os, sys; os.chdir(sys.argv[1]); f = open(sys.argv[2]); print(flush=True); sys.stdin.read()"
        inside, reading = self.target("inside"), self.target("reading")
        work, old = self.made(), self.temp / "tmp.abc"
        self.file(old / "download", BLOCK * 6)
        rows = [self.seen(inside), self.seen(reading), self.seen(work, "work"), self.seen(old, "leftovers")]
        for where, file in ((inside / "debug", __file__), (self.root, reading / "debug/deps/libapp.rlib"),
                            (work, old / "download")):
            child = subprocess.Popen([sys.executable, "-I", "-S", "-c", program, str(where), str(file)],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE)
            for done in (child.wait, child.stdout.close, child.stdin.close):
                self.addCleanup(done)
            child.stdout.readline()
        # The last look sees it, and so does the first look of the next sweep.
        with patch.object(storage, "opened", self.opened):
            self.assertEqual([told.remove(row) for told, row in rows], [0] * 4)
            self.assertEqual(self.freed("--free", "all", "--leftovers"), set())
        self.assertTrue((inside / "debug/deps/libapp.rlib").exists() and (reading / storage.TAG).exists())
        self.assertTrue((work / "t/output").exists() and (old / "download").exists())

    def test_nothing_goes_when_nobody_can_tell_what_is_open(self):
        folder, work = self.target(), self.made()
        told, row = self.seen(folder)
        with patch.object(storage, "opened", return_value=None):
            self.assertEqual(self.freed("--free", "all", "--leftovers"), set())
            self.assertEqual(told.remove(row), 0)
            for mac, source in ((True, "/usr/sbin/lsof"), (False, "/proc")):
                with patch.object(storage, "MAC", mac):
                    refused = self.sweep("--free", "all")["refused"]
                self.assertEqual(list(refused), [source])
                self.assertIn("nothing can be removed, check that", refused[source])
        with patch.object(storage, "WINDOWS", False), patch.object(storage.os, "getpid", return_value=0), \
                patch.object(storage, "MAC", True), patch.object(storage, "open_on_mac", lambda: [("7", (1, 2))]):
            self.assertIsNone(self.opened(), "this program itself has to be on the list")
        self.assertTrue((folder / storage.TAG).exists() and (work / "t/output").exists())

    def test_a_folder_that_cannot_go_is_not_walked_again_during_removal(self):
        folder = self.target()
        for n in range(10):
            self.file(folder / f"debug/deps/crate_{n}/lib.rlib")
        told, row = self.seen(folder)
        scanned = []
        scandir = os.scandir

        def counting(path):
            scanned.append(path)
            return scandir(path)

        for busy in (None, {row.key}):
            with patch.object(storage, "opened", return_value=busy), patch.object(storage.os, "scandir", counting):
                self.assertEqual(told.remove(row), 0)
        self.assertEqual(len(scanned), 0)
        self.assertTrue((folder / "debug/deps/crate_0/lib.rlib").exists())

    def test_a_folder_that_changed_is_not_walked_again_during_removal(self):
        folder = self.target()
        for n in range(20):
            self.file(folder / f"debug/deps/crate_{n}/lib.rlib")
        told, row = self.seen(folder)
        self.file(folder / "report.txt", b"new")
        os.utime(folder, (row.used + 1, row.used + 1))
        scanned = []
        scandir = os.scandir

        def counting(path):
            scanned.append(path)
            return scandir(path)

        with patch.object(storage.os, "scandir", counting):
            self.assertEqual(told.remove(row), 0)
        self.assertEqual(len(scanned), 0)
        self.assertTrue((folder / "report.txt").exists())

    def test_a_working_folder_that_cannot_be_read_is_treated_as_unknown(self):
        error = OSError(5, "Input/output error")
        with patch.object(storage, "WINDOWS", False):
            with patch.object(storage.os, "stat", side_effect=error):
                self.assertIsNone(self.opened())

    def test_a_linux_scan_does_not_open_its_own_file_descriptor_folder(self):
        info = storage.argparse.Namespace(st_dev=1, st_ino=2)
        with patch.object(storage.os, "getpid", return_value=42), \
                patch.object(storage.os, "listdir", return_value=["42"]), \
                patch.object(storage.os, "scandir") as scanned, \
                patch.object(storage.os, "stat", return_value=info):
            self.assertEqual(list(storage.open_on_linux()), [("42", (1, 2))])
        self.assertEqual(scanned.call_count, 0)

    def test_a_linux_scan_keeps_the_working_directory_when_descriptors_are_unreadable(self):
        def info(path):
            return storage.argparse.Namespace(st_dev=1, st_ino=2 if path == "/proc/43/cwd" else 1)

        with patch.object(storage, "WINDOWS", False), patch.object(storage, "MAC", False), \
                patch.object(storage.os, "getpid", return_value=42), \
                patch.object(storage.os, "listdir", return_value=["43", "42"]), \
                patch.object(storage.os, "scandir", side_effect=PermissionError(13, "Permission denied")), \
                patch.object(storage.os, "stat", side_effect=info):
            self.assertEqual(self.opened(), {(1, 2)})

    def test_a_linux_scan_continues_after_descriptor_reading_fails(self):
        info = storage.argparse.Namespace(st_dev=1, st_ino=2)
        closed = []

        def entries(path):
            def reading():
                try:
                    yield storage.argparse.Namespace(path=f"{path}/0")
                    raise OSError(2, "process ended")
                finally:
                    closed.append(path)
            return contextlib.closing(reading())

        with patch.object(storage.os, "getpid", return_value=42), \
                patch.object(storage.os, "listdir", return_value=["43", "42"]), \
                patch.object(storage.os, "scandir", entries), \
                patch.object(storage.os, "stat", return_value=info):
            self.assertEqual(list(storage.open_on_linux()),
                             [("43", (1, 2))] * 3 + [("42", (1, 2))])
        self.assertEqual(closed, ["/proc/43/fd"])

    def test_a_linux_scan_keeps_one_pending_descriptor_name(self):
        pending, peak, checked = 0, 0, 0
        info = storage.argparse.Namespace(st_dev=1, st_ino=2)

        def entries(path):
            def reading():
                nonlocal pending, peak
                for n in range(40):
                    pending += 1
                    peak = max(peak, pending)
                    yield storage.argparse.Namespace(path=f"{path}/{n}")
            return contextlib.closing(reading())

        def reading(path):
            nonlocal pending, checked
            if path.startswith("/proc/43/fd/"):
                pending -= 1
                checked += 1
            return info

        with patch.object(storage.os, "getpid", return_value=42), \
                patch.object(storage.os, "listdir", return_value=["43"]), \
                patch.object(storage.os, "scandir", entries), \
                patch.object(storage.os, "stat", side_effect=reading):
            self.assertEqual(list(storage.open_on_linux()), [("43", (1, 2))] * 42)
        self.assertEqual(checked, 40)
        self.assertEqual(pending, 0)
        self.assertEqual(peak, 1)

    def test_a_linux_scan_only_stats_its_own_working_directory(self):
        def entries(path):
            count = 20 if path == "/proc/42/fd" else 1
            return contextlib.nullcontext(iter([
                storage.argparse.Namespace(path=f"{path}/{n}") for n in range(count)
            ]))

        def info(path):
            inode = {".": 1, "/proc/42/cwd": 1, "/proc/43/fd/0": 2}.get(path, 3)
            return storage.argparse.Namespace(st_dev=1, st_ino=inode)

        with patch.object(storage, "WINDOWS", False), patch.object(storage, "MAC", False), \
                patch.object(storage.os, "getpid", return_value=42), \
                patch.object(storage.os, "listdir", return_value=["42", "43"]), \
                patch.object(storage.os, "scandir", entries), patch.object(storage.os, "stat", side_effect=info) as read:
            self.assertEqual(self.opened(), {(1, 2), (1, 3)})
        own = [path for (path,), _ in read.call_args_list if path.startswith("/proc/42/")]
        self.assertEqual(own, ["/proc/42/cwd"])

    def test_a_file_that_many_programs_have_open_is_kept_once(self):
        def listed():
            yield str(os.getpid()), storage.key(os.stat("."))
            for pid in range(1000):
                for n in range(20):
                    yield f"other-{pid}", (1, n)

        with patch.object(storage, "WINDOWS", False), patch.object(storage, "MAC", False), \
                patch.object(storage, "open_on_linux", listed):
            tracemalloc.start()
            try:
                found = self.opened()
                peak = tracemalloc.get_traced_memory()[1]
            finally:
                tracemalloc.stop()
        self.assertEqual(found, {(1, n) for n in range(20)})
        self.assertLess(peak, 100_000)

    def test_a_failed_lsof_with_a_partial_list_is_treated_as_unknown(self):
        disk, inode = storage.key(os.stat("."))
        output = f"p{os.getpid()}\nD{disk:x}\ni{inode}\n".encode()
        run = storage.subprocess.CompletedProcess([], 1, stdout=output)
        with patch.object(storage, "WINDOWS", False), patch.object(storage, "MAC", True), \
                patch.object(storage.subprocess, "run", return_value=run):
            self.assertIsNone(self.opened())

    def test_malformed_lsof_output_is_treated_as_unknown(self):
        for output in (b"\n", b"p1\nDnothex\ni2\n"):
            run = storage.subprocess.CompletedProcess([], 0, stdout=output)
            with patch.object(storage, "WINDOWS", False), patch.object(storage, "MAC", True), \
                    patch.object(storage.subprocess, "run", return_value=run):
                self.assertIsNone(self.opened())

    def test_a_malformed_inode_after_a_valid_lsof_entry_is_unknown(self):
        disk, inode = storage.key(os.stat("."))
        for invalid in (b"i", b"inot-an-inode", b"i-1"):
            with self.subTest(invalid=invalid):
                output = f"p{os.getpid()}\nD{disk:x}\ni{inode}\np999999\nD{disk:x}\n".encode()
                run = storage.subprocess.CompletedProcess([], 0, stdout=output + invalid + b"\n")
                with patch.object(storage, "WINDOWS", False), patch.object(storage, "MAC", True), \
                        patch.object(storage.subprocess, "run", return_value=run):
                    self.assertIsNone(self.opened())

    def test_an_lsof_inode_without_a_disk_is_treated_as_unknown(self):
        disk, inode = storage.key(os.stat("."))
        output = f"p{os.getpid()}\nD{disk:x}\ni{inode}\np999999\ni123\n".encode()
        run = storage.subprocess.CompletedProcess([], 0, stdout=output)
        with patch.object(storage, "WINDOWS", False), patch.object(storage, "MAC", True), \
                patch.object(storage.subprocess, "run", return_value=run):
            self.assertIsNone(self.opened())

    @unittest.skipUnless(POSIX and os.getuid(), "owners and modes")
    def test_what_belongs_to_somebody_else_or_cannot_be_read_stays(self):
        folder = self.target()
        self.file(self.temp / "image.iso", BLOCK * 6)
        with patch.object(storage, "USER", os.getuid() + 1):
            self.assertEqual(self.sweep("--free", "all", "--leftovers")["kinds"], {})
        (folder / "debug/closed").mkdir(mode=0)
        self.assertEqual(self.freed("--free", "all"), set())
        (folder / "debug/closed").chmod(0o700)
        for name in ("debug/deps", "debug"):  # as Go leaves its modules
            (folder / name).chmod(0o500)
        self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertFalse(folder.exists())

    def test_a_folder_that_is_not_measured_in_time_says_to_clean_again(self):
        folder = self.made()
        told = storage.Storage(0)
        row = storage.Row("work", str(folder), storage.noted)
        self.assertIsNone(told.look(row))
        self.assertFalse(told.complete)
        self.assertEqual(told.refused, {str(folder): "was still being measured when time ran out, so it was left alone, "
                                       "clean again with more seconds"})

    def test_a_removal_that_fails_halfway_says_where_the_rest_lies(self):
        folder = self.target()
        with patch.object(storage.shutil, "rmtree", side_effect=OSError(5, "Input/output error")):
            report = self.sweep("--free", "all")
        aside, = (self.work / "app").iterdir()
        self.assertFalse(report["complete"])
        self.assertEqual(report["refused"], {
            str(folder): f"was not removed in full (Input/output error), what is left is in {aside}, "
                         "check that it can be removed and clean again"})

    def test_a_build_list_that_cannot_be_removed_reports_the_remaining_build(self):
        (self.root / "clones/app").mkdir(parents=True)
        build = self.cache(self.root / "clones/app") / "built/unit/0"
        told, row = self.seen(build, "checks", build=True)
        unlink = os.unlink

        def denied(path, *args, **more):
            if path == "0.json":
                raise PermissionError(13, "Permission denied")
            return unlink(path, *args, **more)

        with patch.object(storage.os, "unlink", denied):
            self.assertEqual(told.remove(row), 0)
        aside, = build.parent.glob(".spool-removing-*")
        self.assertFalse(told.complete)
        self.assertEqual(told.refused, {
            str(build): f"was not removed in full (Permission denied), what is left is in {aside}, "
                        "check that it can be removed and clean again"})
        self.assertTrue((aside / "target/debug/spool").exists())
        self.assertTrue(build.with_suffix(".json").exists())
        self.assertEqual(self.freed("--free", 0, hours=1), {"checks"})
        self.assertFalse(aside.exists())

    def test_a_folder_that_cannot_be_put_back_says_where_it_lies(self):
        folder = self.target()
        told, row = self.seen(folder)
        rename = os.rename

        def denied(source, target):
            if target == folder.name:
                raise PermissionError(13, "Permission denied")
            return rename(source, target)

        with patch.object(storage, "opened", return_value=None), patch.object(storage.os, "rename", denied):
            self.assertEqual(told.remove(row), 0)
        aside, = folder.parent.iterdir()
        self.assertFalse(told.complete)
        self.assertEqual(told.refused, {
            str(folder): f"could not be put back (Permission denied), look for it in {aside} "
                         "and move it back before you clean again"})
        self.assertTrue((aside / "debug/deps/libapp.rlib").exists())

    @unittest.skipIf(storage.WINDOWS, "it refuses what is in use")
    def test_a_folder_that_cannot_be_moved_aside_says_why(self):
        folder = self.target()
        with patch.object(storage.os, "rename", side_effect=PermissionError(13, "Permission denied")):
            report = self.sweep("--free", "all")
        self.assertFalse(report["complete"])
        self.assertEqual(report["kinds"]["caches"]["freed"], 0)
        self.assertEqual(report["refused"], {
            str(folder): "could not be moved aside (Permission denied), so it was left alone, "
                         f"check that you can write to {folder.parent} and clean again"})
        self.assertTrue((folder / "debug/deps/libapp.rlib").exists())

    def test_a_disk_error_marks_a_measurement_incomplete(self):
        folder = self.target()
        told = storage.Storage(60)
        row = storage.Row("caches", str(folder), storage.tagged)
        with patch.object(told, "measure", side_effect=OSError(5, "Input/output error")):
            self.assertIsNone(told.look(row))
        self.assertFalse(told.complete)
        self.assertIn("was not measured in full", told.refused[str(folder)])
        self.assertTrue((folder / "debug/deps/libapp.rlib").exists())

    def test_a_folder_that_was_not_measured_says_what_to_check(self):
        folder = self.target()
        told = storage.Storage(60)
        row = storage.Row("caches", str(folder), storage.tagged)
        with patch.object(storage, "USER", storage.USER + 1):
            self.assertIsNone(told.look(row))
        self.assertFalse(told.complete)
        self.assertEqual(told.refused, {str(folder): "was not measured in full, so it was left alone, check that "
                                       "it and everything inside belong to this user, can be read and lie on one disk, "
                                       "and clean again"})

    # Interruptions, two at once, and the limits.

    def test_an_interrupted_removal_is_finished_by_the_next_sweep(self):
        (self.root / "clones/app").mkdir(parents=True)
        build = self.cache(self.root / "clones/app") / "built/unit/0"
        self.file(self.temp / "tmp.abc/home/download", BLOCK * 6)
        for path, kind, more in ((self.target(), "caches", {}), (self.made(), "work", {}),
                                 (build, "checks", {"build": True}), (self.temp / "tmp.abc", "leftovers", {})):
            told, row = self.seen(path, kind, **more)
            with patch.object(storage.shutil, "rmtree", side_effect=KeyboardInterrupt), \
                    self.assertRaises(KeyboardInterrupt):
                told.remove(row)
            self.assertFalse(path.exists())
        self.assertEqual(self.freed("--free", 0, hours=1), {"work", "checks"})
        self.assertEqual(self.freed("--free", 1, "--leftovers", hours=0), {"caches"})
        self.assertEqual(self.freed("--free", "all", "--leftovers", hours=0), {"checks", "leftovers"})
        self.assertEqual(list(self.root.rglob(".spool-removing-*")), [])

    def test_an_interrupted_work_removal_is_not_counted_as_a_leftover(self):
        folder = self.made()
        told, row = self.seen(folder, "work")
        with patch.object(storage.shutil, "rmtree", side_effect=KeyboardInterrupt), \
                self.assertRaises(KeyboardInterrupt):
            told.remove(row)
        report = self.sweep()["kinds"]
        self.assertEqual(report["work"]["items"], 1)
        self.assertNotIn("leftovers", report)

    def test_an_interrupted_work_removal_is_finished_without_waiting(self):
        folder = self.made()
        told, row = self.seen(folder, "work")
        with patch.object(storage.shutil, "rmtree", side_effect=KeyboardInterrupt), \
                self.assertRaises(KeyboardInterrupt):
            told.remove(row)
        self.assertEqual(self.freed("--free", 0, hours=0), {"work"})
        self.assertEqual(list(self.temp.iterdir()), [])

    def test_an_interrupted_removal_dated_in_the_future_is_finished(self):
        aside = self.temp / (".spool-removing-" + "0" * 32)
        file = self.file(aside / "home/download")
        future = time.time() + 24 * 3600
        os.utime(file, (future, future))
        self.assertEqual(self.freed("--free", "all", "--leftovers", hours=0), {"leftovers"})
        self.assertFalse(aside.exists())

    def test_an_interrupted_cache_removal_is_finished_once_its_tag_is_gone(self):
        # The tag goes last, so what remains when the last step is refused is Spool's by name only.
        folder = self.target()
        told, row = self.seen(folder)
        rmdir = os.rmdir

        def refused(path, **more):
            if storage.ASIDE.fullmatch(os.path.basename(path)):
                raise PermissionError(13, "in use")
            return rmdir(path, **more)

        with patch.object(storage.os, "rmdir", refused):
            self.assertEqual(told.remove(row), 0)
        aside, = (self.work / "app").iterdir()
        self.assertTrue(storage.ASIDE.fullmatch(aside.name) and not list(aside.iterdir()))
        self.file(aside / "pyvenv.cfg")
        self.assertEqual(self.sweep("--free", "all")["kinds"]["caches"]["items"], 1)
        self.assertEqual(list((self.work / "app").iterdir()), [])

    def test_an_interrupted_work_removal_is_finished_once_its_note_is_gone(self):
        folder = self.made()
        told, row = self.seen(folder, "work")
        rmdir = os.rmdir

        def refused(path, **more):
            if storage.ASIDE.fullmatch(os.path.basename(path)):
                raise PermissionError(13, "in use")
            return rmdir(path, **more)

        with patch.object(storage.os, "rmdir", refused):
            self.assertEqual(told.remove(row), 0)
        aside, = self.temp.iterdir()
        self.assertTrue(storage.ASIDE.fullmatch(aside.name) and not list(aside.iterdir()))
        report = self.sweep(hours=0)
        self.assertEqual(report["kinds"]["work"]["items"], 1)
        self.assertNotIn("leftovers", report)
        self.assertEqual(self.sweep("--free", 0, hours=0)["kinds"]["work"]["items"], 1)
        self.assertEqual(list(self.temp.iterdir()), [])

    def pulled(self, store, name, *layers, tree="manifests/registry.ollama.ai"): 
        """What Ollama leaves of a model whose layers have these names and sizes."""
        layers = [dict(digest=digest, size=size) for digest, size in layers]
        self.file(store / tree / "library" / name.replace(":", "/"), json.dumps(dict(layers=layers)).encode())

    def test_a_relative_xdg_cache_home_is_ignored(self):
        self.file(self.home / ".cache/huggingface/hub/models--org--name/snapshots/1/model.safetensors")
        with patch.dict(os.environ, {"XDG_CACHE_HOME": "relative"}), \
                patch.object(storage.os, "getcwd", return_value=str(self.root)):
            self.assertIn("org/name", self.models())
            cache_home = "Library/Caches" if storage.MAC else ".cache"
            base = os.path.realpath(str(self.home / cache_home))
            self.assertEqual(storage.Storage(60).base, os.path.join(base, "spool", "checks"))

    def models(self):
        return {row["name"]: row for row in self.sweep("--free", 0, hours=0)["models"]}

    def test_every_local_model_is_listed_whatever_program_keeps_it(self):
        # The one of the pool, the one of the environment and the usual one.
        self.given["OLLAMA"] = [[11435, "~/kept"], [11436, ""]]
        self.pulled(self.home / "kept", "big:7b", ("a", 90_000), ("b", 10_000))
        # A newer Ollama lists it a second time.
        self.pulled(self.home / "kept", "big:7b", ("a", 90_000), ("b", 10_000), tree="manifests-v2/ollama.com")
        self.pulled(self.home / "kept", "big:same", ("a", 90_000), ("c", 20_000))
        self.pulled(self.root / "models", "new:1b", ("d", 30_000), tree="manifests-v2/ollama.com")
        self.pulled(self.home / ".ollama/models", "plain:latest", ("e", 40_000))
        self.pulled(self.home / ".ollama/models", "far:cloud", ("f", 300))
        self.file(self.home / ".lmstudio/models/maker/Chat-4bit/model.safetensors")
        self.file(self.root / "cache/huggingface/hub/models--org--name/snapshots/1/model.safetensors")

        def ask(port, what):
            told = {(11436, "tags"): [("told:latest", 50_000)], (11435, "ps"): [("big:7b", 70_000)]}
            return [dict(name=name, size=size) for name, size in told.get((port, what), [])]
        with patch.object(storage, "ask", ask):
            models = self.models()
        kept = os.path.join("~", "kept")
        self.assertEqual(
            {name: (row["keeper"], row["bytes"], row["folder"]) for name, row in models.items() if row["keeper"] == "Ollama"},
            {"big:7b": ("Ollama", 120_000, kept), "new:1b": ("Ollama", 30_000, str(self.root / "models")), "plain:latest": ("Ollama", 40_000, None),
             "told:latest": ("Ollama", 50_000, None)})
        self.assertEqual({name: row["memory_bytes"] for name, row in models.items() if row["memory_bytes"]}, {"big:7b": 70_000})
        self.assertLess(abs(models["big:7b"]["used_at"] - time.time()), 60)
        self.assertEqual(models["big:7b"]["ids"], [["Ollama", "big:7b"], ["Ollama", "big:same"]])
        self.assertEqual((models["Chat-4bit"]["keeper"], models["org/name"]["keeper"]), ("LM Studio", "Hugging Face"))
        self.assertGreaterEqual(models["org/name"]["bytes"], len(BLOCK))

    def test_many_ollama_aliases_do_not_search_the_list_of_names(self):
        store = self.home / ".ollama/models"
        for n in range(40):
            self.pulled(store, f"m{n:02d}:latest", ("weights", 40_000))
        comparisons = []
        add = storage.Models.add

        class Counting(list):
            def __contains__(self, value):
                for item in self:
                    comparisons.append(1)
                    if item == value:
                        return True
                return False

        def counting(models, *args, **more):
            row = add(models, *args, **more)
            row["ids"] = Counting(row["ids"])
            return row

        with patch.object(storage.Models, "add", counting):
            models = storage.Models(str(self.home))
        self.assertEqual(len(models.found), 1)
        row, = models.found.values()
        self.assertEqual(row["bytes"], 40_000)
        self.assertEqual(row["ids"], [("Ollama", f"m{n:02d}:latest") for n in range(40)])
        self.assertEqual(len(comparisons), 0)

    def test_repeated_ollama_names_count_new_layers_once(self):
        store = self.home / ".ollama/models"
        self.pulled(store, "plain:latest", ("a", 40_000), ("b", 10_000))
        self.pulled(store, "plain:latest", ("a", 40_000), ("c", 20_000), tree="manifests-v2/ollama.com")
        model = self.models()["plain:latest"]
        self.assertEqual(model["bytes"], 70_000)
        self.assertEqual(model["ids"], [["Ollama", "plain:latest"]])

    def test_ollama_models_that_share_layers_are_listed_once_they_are_large(self):
        store = self.home / ".ollama/models"
        self.pulled(store, "small:latest", ("weights", 9_000))
        self.pulled(store, "tuned:latest", ("weights", 9_000), ("adapter", 2_000))
        model = self.models()["small:latest"]
        self.assertEqual(model["bytes"], 11_000)
        self.assertEqual(model["ids"], [["Ollama", "small:latest"], ["Ollama", "tuned:latest"]])

    def test_an_ollama_scan_does_not_recheck_known_layers_for_every_model(self):
        models = storage.Models(str(self.home))
        store = self.home / ".ollama/models"
        for n in range(40):
            self.pulled(store, f"m{n}:latest", ("x", 1))
        hashes = {}

        class Counting(str):
            def __hash__(self):
                hashes[id(self)] = hashes.get(id(self), 0) + 1
                return super().__hash__()

        digests = [Counting(f"layer-{n}") for n in range(40)]

        def layers(path):
            number = int(os.path.basename(os.path.dirname(path))[1:])
            return {"layers": [dict(digest=digests[number], size=20_000)]}

        with patch.object(storage, "told", layers):
            models.ollama(str(self.home / ".ollama"))
        self.assertEqual(len(models.found), 40)
        self.assertLessEqual(hashes[id(digests[0])], 8)

    def test_a_malformed_ollama_store_is_reported_where_it_lies(self):
        self.given["OLLAMA"] = [[11435, "~/kept"]]
        self.file(self.home / "kept/manifests/registry.ollama.ai/library/broken/latest", b"")
        report = self.sweep("--free", 0)
        self.assertEqual(report["refused"], {
            "~/kept": "keeps its models in a way that Spool does not know"})

    def test_invalid_ollama_layer_sizes_hide_no_other_model(self):
        store = self.home / ".ollama/models"
        self.pulled(store, "good:latest", ("good", 40_000))
        for size in (-1, True):
            with self.subTest(size=size):
                self.pulled(store, "bad:latest", ("weights", 40_000), ("bad", size))
                report = self.sweep("--free", 0)
                self.assertEqual([row["name"] for row in report["models"]], ["good:latest"])
                self.assertEqual(report["models"][0]["bytes"], 40_000)
                self.assertEqual(report["refused"], {
                    "~/.ollama": "keeps its models in a way that Spool does not know"})

    def test_an_empty_ollama_store_only_asks_for_tags(self):
        self.given["OLLAMA"] = [[11435, str(self.root / "models")]]
        with patch.object(storage, "ask", return_value=[]) as asked:
            self.assertEqual(self.models(), {})
        asked.assert_called_once_with(11435, "tags")

    def test_an_ollama_store_beside_home_keeps_its_full_folder_path(self):
        beside = self.root / "home2/models"
        self.given["OLLAMA"] = [[11435, str(beside)]]
        self.pulled(beside, "plain:latest", ("a", 40_000))
        self.assertEqual(self.models()["plain:latest"]["folder"], str(beside))

    def test_an_ollama_store_that_is_home_is_shortened_to_a_tilde(self):
        self.given["OLLAMA"] = [[11435, str(self.home)]]
        self.pulled(self.home, "plain:latest", ("a", 40_000))
        self.assertEqual(self.models()["plain:latest"]["folder"], "~")

    def test_a_relative_ollama_store_does_not_reach_another_job(self):
        self.pulled(self.home / ".ollama/models", "plain:latest", ("a", 40_000))
        self.pulled(self.root / "job", "decoy:latest", ("b", 40_000))
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.root)
        for configured in (False, True):
            with self.subTest(configured=configured):
                self.given["OLLAMA"] = [[11435, "job"]] if configured else []
                with patch.dict(os.environ, {"OLLAMA_MODELS": "" if configured else "job"}):
                    models = storage.Models(str(self.home))
                self.assertEqual([row["name"] for row in models.found.values()], ["plain:latest"])

    def test_an_ollama_store_named_only_with_a_tilde_is_read(self):
        self.given["OLLAMA"] = [[11435, "~"]]
        self.pulled(self.home, "plain:latest", ("a", 40_000))
        self.assertEqual(self.models()["plain:latest"]["folder"], "~")

    def test_a_launchctl_answer_that_never_comes_hides_no_ollama_models(self):
        self.pulled(self.home / ".ollama/models", "plain:latest", ("e", 40_000))
        error = subprocess.TimeoutExpired(["/bin/launchctl"], 10)
        with patch.dict(os.environ, {"OLLAMA_MODELS": ""}), patch.object(storage, "MAC", True), \
                patch.object(storage.subprocess, "run", side_effect=error):
            report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["plain:latest"])
        self.assertEqual(report["refused"], {})

    @unittest.skipUnless(POSIX, "links")
    def test_a_model_that_omlx_links_to_counts_once_and_has_both_names(self):
        import sqlite3
        base, kept = self.home / ".omlx", self.home / ".lmstudio/models/maker/Chat-4bit"
        self.file(kept / "model.safetensors")
        self.file(base / "models/own/model.safetensors")
        self.file(base / "kvcache/1")
        (base / "models/fast").symlink_to(kept)
        with contextlib.closing(sqlite3.connect(base / "usage.sqlite3")) as db:
            db.execute("create table model_usage_hourly (timestamp_hour integer, model_id text)")
            db.executemany("insert into model_usage_hourly values (?, ?)", [(3600, "fast"), (7200, "fast"), (None, "own")])
            db.commit()
        models = self.models()
        self.assertEqual({name: (row["ids"], row["used_at"], row["prompts"]) for name, row in models.items()}, {
            "Chat-4bit": ([["LM Studio", "Chat-4bit"], ["oMLX", "fast"]], 7200, False),
            "own": ([["oMLX", "own"]], None, False), "Earlier prompts": ([], None, True)})

    def test_a_tagged_folder_that_holds_models_is_never_taken(self):
        # Hugging Face tags the folder that keeps every model it downloaded.
        hub = self.root / "cache/huggingface/hub"
        kept = self.file(hub / "models--org--name/snapshots/1/model.safetensors")
        self.file(hub / storage.TAG, SIGNED)
        cache = self.root / "cache/other"
        self.file(cache / "debug/lib")
        self.file(cache / storage.TAG, SIGNED)
        self.given["CACHES"] = [str(self.root / "cache")]
        self.assertIn("org/name", self.models())
        self.assertEqual(self.sweep()["kinds"]["caches"]["items"], 1, "what holds models is no cache")
        self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertFalse(cache.exists())
        self.assertTrue(kept.exists())

    def test_an_interrupted_cache_removal_that_holds_a_model_stays(self):
        aside = self.work / (".spool-removing-" + "0" * 32)
        hub = aside / "hub"
        kept = self.file(hub / "models--org--name/snapshots/1/model.safetensors")
        cache = self.target()
        with patch.dict(os.environ, {"HF_HUB_CACHE": str(hub)}):
            self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertTrue(kept.exists())
        self.assertFalse(cache.exists())

    def test_a_tagged_model_folder_is_never_taken(self):
        model = self.root / "cache/huggingface/hub/models--org--name"
        kept = self.file(model / "snapshots/1/model.safetensors")
        self.file(model / storage.TAG, SIGNED)
        self.given["CACHES"] = [str(self.root / "cache")]
        self.assertIn("org/name", self.models())
        self.assertNotIn("caches", self.sweep()["kinds"])
        self.assertEqual(self.freed("--free", "all"), set())
        self.assertTrue(kept.exists())

    def test_a_cache_scan_does_not_read_a_model_tree(self):
        model = self.root / "cache/huggingface/hub/models--org--name"
        for n in range(20):
            self.file(model / f"part/{n}/data", b"x")
        self.given["CACHES"] = [str(self.root / "cache")]
        scanned = []
        scandir = os.scandir

        def counting(path):
            scanned.append(path)
            return scandir(path)

        models = storage.argparse.Namespace(found={str(model): {}})
        with patch.object(storage.os, "scandir", counting):
            list(storage.Storage(60).caches(models))
        inside = [path for path in scanned if path == str(model) or path.startswith(str(model) + os.sep)]
        self.assertEqual(len(inside), 0)

    def test_finding_a_containing_folder_reads_each_parent_once(self):
        path = str(self.work / "a/b/c")
        with patch.object(storage.os.path, "dirname", wraps=os.path.dirname) as parent:
            self.assertTrue(storage.within(path, {str(self.work)}))
        self.assertEqual(parent.call_args_list, [
            ((str(self.work / "a/b/c"),), {}),
            ((str(self.work / "a/b"),), {}),
            ((str(self.work / "a"),), {})])

    def test_a_cache_root_inside_a_model_is_left_alone(self):
        folder = self.target("model/parts/cache")
        model = self.work / "model"
        models = storage.argparse.Namespace(found={str(model): {}})
        for root in (model, model / "parts"):
            with self.subTest(root=root):
                self.given["CACHES"] = [str(root)]
                with self.later(24):
                    rows = list(storage.Storage(60).caches(models))
                self.assertEqual(rows, [])
                self.assertTrue((folder / "debug/deps/libapp.rlib").exists())

    def test_a_cache_scan_reads_the_list_of_models_once(self):
        class Counting(dict):
            def __iter__(self):
                for item in super().__iter__():
                    self.reads += 1
                    yield item

        models = storage.argparse.Namespace(found=Counting())
        for n in range(12):
            models.found[str(self.root / f"models/{n}")] = {}
        for n in range(4):
            self.target(f"{n}/target")
        models.found.reads = 0
        list(storage.Storage(60).caches(models))
        self.assertLessEqual(models.found.reads, 12)

    def test_a_cache_scan_does_not_compare_every_cache_against_every_other(self):
        for n in range(12):
            self.target(f"{n}/target")
        calls = 0

        class Counting(str):
            def startswith(self, *args):
                nonlocal calls
                calls += 1
                return super().startswith(*args)

        class Entry:
            def __init__(self, item):
                self._item = item
                self.name = item.name
                self.path = Counting(item.path)

            def is_dir(self, *args, **more):
                return self._item.is_dir(*args, **more)

            def stat(self, *args, **more):
                return self._item.stat(*args, **more)

        scandir = os.scandir

        def counting(path):
            def entries():
                with scandir(path) as items:
                    for item in items:
                        yield Entry(item)
            return contextlib.closing(entries())

        models = storage.argparse.Namespace(found={})
        with self.later(24), patch.object(storage.os, "scandir", counting):
            rows = list(storage.Storage(60).caches(models))
        self.assertEqual(len(rows), 12)
        self.assertLessEqual(calls, 12)

    def test_a_cache_scan_does_not_rewalk_the_parents_of_every_cache(self):
        for n in range(8):
            folder = self.work / f"{n}/target"
            self.file(folder / "debug/lib")
            self.file(folder / storage.TAG, SIGNED)
        calls = 0
        dirname = os.path.dirname

        def counting(path):
            nonlocal calls
            if path.startswith(str(self.work) + os.sep):
                calls += 1
            return dirname(path)

        models = storage.argparse.Namespace(found={})
        told = storage.Storage(60)
        with self.later(24), patch.object(storage.os.path, "dirname", counting):
            rows = list(told.caches(models))
        self.assertEqual(len(rows), 8)
        self.assertEqual(calls, 0)

    def test_a_cache_scan_skips_inner_caches_when_open_files_are_unknown(self):
        outer = self.target("outer")
        for n in range(10):
            self.target(f"outer/{n}")
        models = storage.argparse.Namespace(found={})
        with patch.object(storage, "opened", return_value=None):
            told = storage.Storage(60)
            with patch.object(told, "look", wraps=told.look) as looked:
                rows = list(told.caches(models))
        self.assertEqual([row.path for row in rows], [str(outer)])
        self.assertEqual(looked.call_count, 1)

    def test_a_vanishing_omlx_folder_hides_no_other_models(self):
        base = self.home / ".omlx"
        gone, kept = base / "gone", base / "models"
        gone.mkdir(parents=True)
        self.file(kept / "own/model.safetensors")
        self.file(base / "settings.json", json.dumps({
            "model": {"model_dirs": [str(gone), str(kept)]}
        }).encode())
        listdir = os.listdir

        def meanwhile(path):
            if path == str(gone):
                gone.rmdir()
            return listdir(path)

        with patch.object(storage.os, "listdir", meanwhile):
            report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["own"])
        self.assertEqual(report["refused"], {})

    def test_an_unreadable_omlx_folder_hides_no_other_models(self):
        base = self.home / ".omlx"
        closed, kept = base / "closed", base / "models"
        closed.mkdir(parents=True)
        self.file(kept / "own/model.safetensors")
        self.file(base / "settings.json", json.dumps({
            "model": {"model_dirs": [str(closed), str(kept)]}
        }).encode())
        listdir = os.listdir

        def denied(path):
            if path == str(closed):
                raise PermissionError(13, "Permission denied")
            return listdir(path)

        with patch.object(storage.os, "listdir", denied):
            report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["own"])
        self.assertEqual(report["refused"], {
            str(closed): "cannot be read (Permission denied), check that this model folder is yours and can be read"})

    def test_omlx_lists_a_repeated_model_folder_once(self):
        base = self.home / ".omlx"
        root = base / "models"
        self.file(root / "own/model.safetensors")
        self.file(base / "settings.json", json.dumps({
            "model": {"model_dirs": [str(root)] * 12}
        }).encode())
        with patch.object(storage.os, "listdir", wraps=os.listdir) as listed:
            models = storage.Models(str(self.home))
        self.assertEqual(listed.call_count, 1)
        listed.assert_called_once_with(str(root))
        self.assertEqual(models.found[str(root / "own")]["ids"], [("oMLX", "own")])

    def test_a_malformed_omlx_model_folder_hides_no_valid_folder(self):
        base = self.home / ".omlx"
        kept = self.root / "kept"
        self.file(kept / "own/model.safetensors")
        self.file(base / "settings.json", json.dumps({
            "model": {"model_dirs": [None, str(kept)]}
        }).encode())
        report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["own"])
        self.assertEqual(report["refused"], {})

    def test_omlx_model_folders_given_as_text_are_not_walked_as_letters(self):
        base = self.home / ".omlx"
        self.file(base / "models/own/model.safetensors")
        self.file(base / "settings.json", json.dumps({
            "model": {"model_dirs": "/"}
        }).encode())
        listed = []
        listdir = os.listdir

        def recording(path):
            listed.append(path)
            return [] if path == "/" else listdir(path)

        with patch.object(storage.os, "listdir", recording):
            models = storage.Models(str(self.home))
        self.assertEqual(listed, [str(base / "models")])
        self.assertIn(str(base / "models/own"), models.found)

    def test_a_relative_omlx_model_folder_does_not_reach_the_working_directory(self):
        base = self.home / ".omlx"
        self.file(self.root / "job/another-job/model.safetensors")
        self.file(base / "settings.json", json.dumps({
            "model": {"model_dirs": ["job"]}
        }).encode())
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.root)
        self.assertNotIn("another-job", self.models())

    def test_a_relative_hugging_face_folder_does_not_reach_the_working_directory(self):
        self.file(self.root / "cache/huggingface/hub/models--org--name/snapshots/1/model.safetensors")
        self.file(self.root / "job/models--org--decoy/snapshots/1/model.safetensors")
        self.file(self.root / "job/hub/models--org--other/snapshots/1/model.safetensors")
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.root)
        for name in ("HF_HUB_CACHE", "HF_HOME"):
            with self.subTest(name=name), patch.dict(os.environ, {name: "job"}):
                self.assertEqual(list(self.models()), ["org/name"])

    def test_a_keeper_that_changed_hides_no_other(self):
        self.file(self.home / ".ollama/models/manifests/registry.ollama.ai/library/m/latest", b"no list")
        self.file(self.home / ".lmstudio/models/maker/Chat-4bit/model.safetensors")
        report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["Chat-4bit"])
        self.assertEqual(report["refused"], {"~/.ollama": "keeps its models in a way that Spool does not know"})

    def test_a_half_written_manifest_hides_no_other_model(self):
        self.file(self.home / ".ollama/models/manifests/registry.ollama.ai/library/broken/latest", b"")
        self.pulled(self.home / ".ollama/models", "plain:latest", ("e", 40_000))
        report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["plain:latest"])
        self.assertEqual(report["refused"], {"~/.ollama": "keeps its models in a way that Spool does not know"})

    @unittest.skipUnless(POSIX, "links")
    def test_a_settings_file_behind_a_link_is_not_read(self):
        self.file(self.root / "elsewhere/maker/Chat-4bit/model.safetensors")
        data = {"downloadsFolder": str(self.root / "elsewhere")}
        outside = self.file(self.root / "settings.json", json.dumps(data).encode())
        settings = self.home / ".lmstudio/settings.json"
        settings.parent.mkdir(parents=True)
        settings.symlink_to(outside)
        self.assertNotIn("Chat-4bit", self.models())
        settings.unlink()
        settings.parent.rmdir()
        self.file(self.root / "linked/settings.json", json.dumps(data).encode())
        settings.parent.symlink_to(self.root / "linked", target_is_directory=True)
        self.assertNotIn("Chat-4bit", self.models())

    @unittest.skipUnless(POSIX, "named pipes")
    def test_a_settings_file_replaced_by_a_pipe_does_not_block(self):
        settings = self.file(self.home / ".lmstudio/settings.json", b"{}")
        pipe = self.home / ".lmstudio/pipe"
        os.mkfifo(pipe)
        opened = os.open

        def meanwhile(path, flags):
            if path == str(settings):
                pipe.replace(settings)
                self.assertTrue(flags & os.O_NONBLOCK, "opening the pipe would block")
            return opened(path, flags)

        with patch.object(storage.os, "open", meanwhile):
            self.assertEqual(storage.told(str(settings)), {})

    def test_malformed_download_folders_hide_no_lm_studio_models(self):
        base = self.home / ".lmstudio"
        self.file(base / "models/maker/Chat-4bit/model.safetensors")
        for root in (["models"], {"path": "models"}, 1, True, str(base / "bad\0")):
            with self.subTest(root=root):
                self.file(base / "settings.json", json.dumps({"downloadsFolder": root}).encode())
                report = self.sweep("--free", 0)
                self.assertEqual([row["name"] for row in report["models"]], ["Chat-4bit"])
                self.assertEqual(report["refused"], {})

    def test_a_relative_lm_studio_download_folder_does_not_reach_the_working_directory(self):
        base = self.home / ".lmstudio"
        self.file(base / "models/maker/Chat-4bit/model.safetensors")
        self.file(self.root / "job/maker/Decoy/model.safetensors")
        self.file(base / "settings.json", json.dumps({"downloadsFolder": "job"}).encode())
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.root)
        models = self.models()
        self.assertIn("Chat-4bit", models)
        self.assertNotIn("Decoy", models)

    def test_deeply_nested_settings_hide_no_lm_studio_models(self):
        self.file(self.home / ".lmstudio/settings.json", b"[[]]")
        self.file(self.home / ".lmstudio/models/maker/Chat-4bit/model.safetensors")
        # How deep is too deep differs between versions of Python.
        with patch.object(storage.json, "load", side_effect=RecursionError):
            report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["Chat-4bit"])
        self.assertEqual(report["refused"], {})

    def test_malformed_settings_are_treated_as_empty(self):
        self.file(self.home / ".lmstudio/settings.json", b"not json")
        self.file(self.home / ".lmstudio/models/maker/Chat-4bit/model.safetensors")
        self.file(self.home / ".omlx/settings.json", b"[]")
        self.file(self.home / ".omlx/models/own/model.safetensors")
        report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["Chat-4bit", "own"])
        self.assertEqual(report["refused"], {})

    def test_malformed_cache_settings_hide_no_omlx_prompts(self):
        base = self.home / ".omlx"
        self.file(base / "models/own/model.safetensors")
        self.file(base / "kvcache/1")
        for cache in (None, [], "cache", *({"ssd_cache_dir": value} for value in (["cache"], {"path": "cache"}, 1, True))):
            with self.subTest(cache=cache):
                self.file(base / "settings.json", json.dumps({"cache": cache}).encode())
                report = self.sweep("--free", 0)
                self.assertEqual({row["name"] for row in report["models"]}, {"own", "Earlier prompts"})
                self.assertEqual(report["refused"], {})

    def test_a_relative_omlx_prompt_cache_does_not_reach_the_working_directory(self):
        base = self.home / ".omlx"
        self.file(self.root / "job/earlier-prompts", BLOCK)
        self.file(base / "kvcache/1", BLOCK * 2)
        self.file(base / "settings.json", json.dumps({
            "cache": {"ssd_cache_dir": "job"}
        }).encode())
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.root)
        models = storage.Models(str(self.home))
        self.assertIn(str(base / "kvcache"), models.found)
        self.assertNotIn("job", models.found)

    @unittest.skipUnless(POSIX, "links")
    def test_omlx_prompts_in_the_temp_folder_behind_a_link_are_no_leftover(self):
        prompts = self.file(self.temp / "prompts/1", BLOCK * 6)
        image = self.file(self.temp / "image.iso", BLOCK * 6)
        link = self.root / "linked"
        link.symlink_to(self.temp, target_is_directory=True)
        self.file(self.home / ".omlx/settings.json", json.dumps({
            "cache": {"ssd_cache_dir": str(link / "prompts")}
        }).encode())
        self.assertIn("Earlier prompts", self.models())
        self.assertEqual(self.freed("--free", "all", "--leftovers"), {"leftovers"})
        self.assertTrue(prompts.exists())
        self.assertFalse(image.exists())

    @unittest.skipUnless(POSIX, "links")
    def test_omlx_does_not_take_a_whole_home_folder_for_a_model(self):
        base = self.home / ".omlx"
        (base / "models").mkdir(parents=True)
        (base / "models/all").symlink_to(self.root, target_is_directory=True)
        for cache, refused in (({}, []), ({"ssd_cache_dir": str(self.root)}, [str(self.root)])):
            with self.subTest(cache=cache):
                folder = self.target()
                self.file(base / "settings.json", json.dumps({"cache": cache}).encode())
                report = self.sweep("--free", "all")
                self.assertEqual(report["models"], [])
                self.assertEqual(list(report["refused"]), refused)
                self.assertFalse(folder.exists())

    def test_missing_sqlite3_hides_no_omlx_models(self):
        self.file(self.home / ".omlx/models/own/model.safetensors")
        self.file(self.home / ".omlx/usage.sqlite3", b"")
        with patch.dict(sys.modules, {"sqlite3": None}):
            report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["own"])
        self.assertEqual(report["refused"], {})

    @unittest.skipUnless(POSIX, "absolute paths")
    def test_omlx_records_shared_parents_once(self):
        models = storage.Models(str(self.home))
        shared = "/" + "/".join(["kept"] * 40)
        for n in range(100):
            models.add(f"{shared}/{n}", str(n), "LM Studio", 10 * storage.MB)
        added = []

        class Counting(set):
            def add(self, value):
                added.append(value)
                super().add(value)

            def update(self, values):
                for value in values:
                    self.add(value)

        with patch.object(storage, "set", Counting, create=True):
            models.omlx(str(self.home / ".omlx"))
        self.assertEqual(len(models.found), 100)
        self.assertEqual(len(added), 141)
        self.assertEqual(len(set(added)), 141)

    def test_omlx_reads_the_list_of_known_models_once(self):
        class Counting(dict):
            def items(self):
                for item in super().items():
                    self.rows += 1
                    yield item

        models = storage.Models(str(self.home))
        known = Counting()
        models.found = known
        for n in range(12):
            models.add(str(self.root / f"kept/{n}"), str(n), "LM Studio", 10 * storage.MB)
        base = self.home / ".omlx"
        for n in range(12):
            self.file(base / f"models/{n}/model.safetensors")
        known.rows = 0
        models.omlx(str(base))
        self.assertLessEqual(known.rows, 12)

    def test_omlx_does_not_check_folders_above_known_models(self):
        models = storage.Models(str(self.home))
        base = self.home / ".omlx"
        parents = set()
        for n in range(12):
            folder = base / f"models/{n}"
            self.file(folder / "weights/model.safetensors")
            models.add(str(folder / "weights"), str(n), "LM Studio", 10 * storage.MB)
            parents.add(str(folder) + os.sep)
        with patch.object(storage.os.path, "isdir", wraps=os.path.isdir) as checked:
            models.omlx(str(base))
        self.assertEqual(len(models.found), 12)
        self.assertEqual(sum(path in parents for (path,), _ in checked.call_args_list), 0)

    def test_omlx_adds_models_without_shifting_known_paths(self):
        base = self.home / ".omlx"
        dirs = []
        for n in range(40, 0, -1):
            root = base / f"dir-{n:02d}"
            self.file(root / f"m{n:02d}/model.safetensors")
            dirs.append(str(root))
        self.file(base / "settings.json", json.dumps({"model": {"model_dirs": dirs}}).encode())
        shifted = []

        class Counting(list):
            def insert(self, index, value):
                shifted.append(len(self) - index)
                return super().insert(index, value)

        def counting(*args, **kwargs):
            return Counting(sorted(*args, **kwargs))

        with patch.object(storage, "sorted", counting, create=True):
            models = storage.Models(str(self.home))
        self.assertEqual(len(models.found), 40)
        self.assertEqual(sum(shifted), 0)

    def test_malformed_usage_dates_hide_no_omlx_models(self):
        import sqlite3
        base = self.home / ".omlx"
        for name in ("bad", "good", "negative"):
            self.file(base / f"models/{name}/model.safetensors")
        with contextlib.closing(sqlite3.connect(base / "usage.sqlite3")) as db:
            db.execute("create table model_usage_hourly (timestamp_hour integer, model_id text)")
            db.executemany("insert into model_usage_hourly values (?, ?)",
                           [("not a date", "bad"), (7200, "good"), (-1, "negative")])
            db.commit()
        report = self.sweep("--free", 0)
        self.assertEqual({row["name"]: row["used_at"] for row in report["models"]},
                         {"bad": None, "good": 7200, "negative": None})
        self.assertEqual(report["refused"], {})

    def test_a_usage_list_that_cannot_be_read_hides_no_omlx_models(self):
        self.file(self.home / ".omlx/models/own/model.safetensors")
        # Made and never filled, and interrupted while it was made.
        for usage in (b"", b"SQLite format 3\0" + bytes(64)):
            with self.subTest(usage=usage):
                self.file(self.home / ".omlx/usage.sqlite3", usage)
                report = self.sweep("--free", 0)
                self.assertEqual([row["name"] for row in report["models"]], ["own"])
                self.assertEqual(report["refused"], {})

    @unittest.skipUnless(POSIX, "links")
    def test_a_usage_list_behind_a_link_is_not_read(self):
        import sqlite3
        base = self.home / ".omlx"
        self.file(base / "models/own/model.safetensors")
        outside = self.root / "usage.sqlite3"
        with contextlib.closing(sqlite3.connect(outside)) as db:
            db.execute("create table model_usage_hourly (timestamp_hour integer, model_id text)")
            db.execute("insert into model_usage_hourly values (7200, 'own')")
            db.commit()
        (base / "usage.sqlite3").symlink_to(outside)
        self.assertIsNone(self.models()["own"]["used_at"])
        (base / "usage.sqlite3").unlink()
        linked = self.root / "linked"
        self.file(linked / "models/own/model.safetensors")
        shutil.copy2(outside, linked / "usage.sqlite3")
        shutil.rmtree(base)
        base.symlink_to(linked, target_is_directory=True)
        self.assertIsNone(self.models()["own"]["used_at"])

    def test_a_server_of_ollama_is_asked_and_one_that_is_gone_says_nothing(self):
        with socket.socket() as free:
            free.bind(("127.0.0.1", 0))
            self.assertEqual(self.ask(free.getsockname()[1], "tags"), [])
        with patch.object(storage.http.client, "HTTPConnection") as server:
            server.return_value.getresponse.return_value.read.return_value = b'{"models": [{"name": "m", "size": 1}]}'
            self.assertEqual(self.ask(11435, "ps"), [{"name": "m", "size": 1}])
            server.return_value.request.assert_called_once_with("GET", "/api/ps")

    def test_malformed_model_entries_from_a_server_are_skipped(self):
        payload = (b'{"models": [null, {"name": "bad"}, {"name": "bad-size", "size": "big"},'
                   b'{"name": "negative", "size": -1}, {"name": "boolean", "size": true},'
                   b'{"name": "good:latest", "size": 50000}]}')
        with patch.object(storage.http.client, "HTTPConnection") as server:
            server.return_value.getresponse.return_value.read.return_value = payload
            self.assertEqual(self.ask(11435, "ps"), [{"name": "good:latest", "size": 50000}])

    def test_an_answer_too_long_for_a_list_of_models_is_not_read_in_full(self):
        body = b'{"models": [{"name": "m", "size": 1}]' + b" " * 20 * storage.MB + b"}"
        with patch.object(storage.http.client, "HTTPConnection") as server:
            server.return_value.getresponse.return_value.read = io.BytesIO(body).read
            self.assertEqual(self.ask(11435, "ps"), [])

    def test_an_oversized_ollama_answer_is_not_parsed(self):
        with patch.object(storage.http.client, "HTTPConnection") as server, \
                patch.object(storage.json, "loads") as loads:
            server.return_value.getresponse.return_value.read.return_value = b" " * (16 * storage.MB + 1)
            self.assertEqual(self.ask(11435, "ps"), [])
        loads.assert_not_called()

    def test_a_list_of_models_followed_by_too_much_is_no_answer(self):
        body = b'{"models": [{"name": "m", "size": 1}]}' + b" " * 16 * storage.MB
        with patch.object(storage.http.client, "HTTPConnection") as server:
            server.return_value.getresponse.return_value.read = io.BytesIO(body).read
            self.assertEqual(self.ask(11435, "ps"), [])

    def test_a_deeply_nested_ollama_answer_says_nothing(self):
        # How deep is too deep differs between versions of Python.
        with patch.object(storage.http.client, "HTTPConnection") as server, \
                patch.object(storage.json, "loads", side_effect=RecursionError):
            server.return_value.getresponse.return_value.read.return_value = b"[[]]"
            self.assertEqual(self.ask(11435, "ps"), [])

    def test_a_server_of_ollama_with_null_models_says_nothing(self):
        with patch.object(storage.http.client, "HTTPConnection") as server:
            server.return_value.getresponse.return_value.read.return_value = b'{"models": null}'
            self.assertEqual(self.ask(11435, "ps"), [])

    def test_an_lsof_answer_is_not_kept_as_a_copy_of_every_line(self):
        rows = b"p1000\nD1\n" + b"".join(b"i%d\n" % n for n in range(20000))
        run = storage.subprocess.CompletedProcess([], 0, stdout=rows)
        with patch.object(storage, "WINDOWS", False), patch.object(storage, "MAC", True), \
                patch.object(storage.subprocess, "run", return_value=run):
            tracemalloc.start()
            try:
                count = sum(1 for _ in storage.open_on_mac())
                peak = tracemalloc.get_traced_memory()[1]
            finally:
                tracemalloc.stop()
        self.assertEqual(count, 20000)
        self.assertLess(peak, len(rows) // 10)

    @unittest.skipUnless(POSIX, "folder locks")
    def test_the_engine_sends_it_as_text_and_only_one_cleans_at_a_time(self):
        import fcntl
        body = "".join(f"{name} = {json.dumps(value)}\n" for name, value in self.given.items())
        body += Path(storage.__file__).read_text(encoding="utf-8").replace("quiet=600", "quiet=0")
        self.made()

        def run():
            argv = [sys.executable, "-I", "-S", "-", "--free", "all"]
            return json.loads(subprocess.run(argv, input=body.encode(), stdout=subprocess.PIPE, check=True).stdout)
        handle = os.open(self.home, os.O_RDONLY)
        fcntl.flock(handle, fcntl.LOCK_EX)
        report = run()
        os.close(handle)
        self.assertTrue(report["busy"])
        self.assertEqual((report["kinds"]["work"]["items"], report["kinds"]["work"]["freed"]), (1, 0))
        report = run()
        self.assertFalse(report["busy"])
        self.assertGreater(report["kinds"]["work"]["freed"], 0)
        self.assertEqual(list(self.temp.iterdir()), [])
        self.assertLess(abs(report["observed_at"] - time.time()), 60)

    def test_a_negative_amount_to_free_says_what_is_wrong(self):
        with patch.object(sys, "argv", ["storage.py", "--free", "-1"]):
            with contextlib.redirect_stderr(io.StringIO()) as error:
                with self.assertRaises(SystemExit):
                    storage.main()
        self.assertIn("--free must be zero or more", error.getvalue())

    def test_an_amount_to_free_that_is_no_number_says_what_to_give(self):
        for text in ("5GB", "1.5", "everything"):
            with self.subTest(text=text), patch.object(sys, "argv", ["storage.py", "--free", text]):
                with contextlib.redirect_stderr(io.StringIO()) as error:
                    with self.assertRaises(SystemExit):
                        storage.main()
                self.assertIn(f"'{text}' is not a number of bytes, give a whole number such as 1000000000, or all",
                              error.getvalue())

    def test_a_negative_time_limit_says_what_is_wrong(self):
        with patch.object(sys, "argv", ["storage.py", "--seconds", "-1"]):
            with contextlib.redirect_stderr(io.StringIO()) as error:
                with self.assertRaises(SystemExit):
                    storage.main()
        self.assertIn("--seconds must be zero or more", error.getvalue())

    def test_a_sweep_that_runs_out_of_time_says_so(self):
        folder = self.made()
        self.assertFalse(self.sweep("--seconds", 0)["complete"])
        self.given["CACHES"] = []
        self.assertFalse(self.sweep("--free", "all", "--seconds", 0)["complete"])
        self.assertTrue(folder.exists())
        self.assertFalse(self.sweep("--free", 0)["complete"], "it did not look at everything")
        self.assertTrue(self.sweep()["complete"])

    def test_a_sweep_that_runs_out_of_time_while_removing_says_so(self):
        first, second = self.target("first"), self.target("second")
        together = storage.Storage.together

        def slow(told, rows):
            done = together(told, rows)
            told.end = 0
            return done

        with patch.object(storage.Storage, "together", slow), patch.object(storage, "BATCH", 1):
            report = self.sweep("--free", "all")
        self.assertFalse(report["complete"])
        self.assertEqual(first.exists() + second.exists(), 1)
        left = first if first.exists() else second
        self.assertEqual(report["refused"], {
            str(left): "was not removed before time ran out, clean again with more seconds"})

    def test_a_sweep_that_runs_out_of_time_while_rechecking_a_removal_says_so(self):
        folder = self.target()
        measure = storage.Storage.measure

        def slow(told, row, path, busy, moved=False, since=None):
            if moved:
                told.end = 0
            return measure(told, row, path, busy, moved=moved, since=since)

        with patch.object(storage.Storage, "measure", slow):
            report = self.sweep("--free", "all")
        self.assertFalse(report["complete"])
        self.assertEqual(report["refused"], {
            str(folder): "was still being measured again when time ran out, so its removal was stopped, "
                         "clean again with more seconds"})
        self.assertTrue(folder.exists())


if __name__ == "__main__":
    unittest.main()
