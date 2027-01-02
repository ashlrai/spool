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
import unittest
from unittest.mock import patch

import storage

POSIX = os.name == "posix"
SIGNED = storage.SIGNATURE + b"\n# made by a compiler\n"
BLOCK = b"x" * 20_000


def taken(told, *rows):
    """As if each folder went and freed a byte."""
    for row in rows:
        row.freed = 1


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

    def test_a_check_cache_stays_while_the_disk_of_its_repository_is_not_connected(self):
        # A Linux desktop connects each disk as /media/PERSON/DISK, and takes that folder away again.
        person, other = self.root / "media/ada", self.root / "clones"
        (person / "backup").mkdir(parents=True)
        (other / "kept").mkdir(parents=True)
        away, deleted = self.cache(person / "work/app/.git/objects"), self.cache(other / "app/.git/objects")
        with patch.object(storage, "DISKS", [str(self.root / "media")]), \
                patch.object(storage, "PEOPLE", [str(self.root / "media")]):
            self.assertEqual(self.freed("--free", 0, hours=1), {"checks"})
            self.assertTrue(away.exists())
            self.assertFalse(deleted.exists())
            # That folder is the disk itself, so the repository was deleted from it.
            with patch.object(storage.os.path, "ismount", lambda path: path == str(person)):
                self.assertEqual(self.freed("--free", 0, hours=1), {"checks"})
        self.assertFalse(away.exists())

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

    def test_check_cache_names_are_matched_before_ownership(self):
        (self.root / "clones/other").mkdir(parents=True)
        objects = self.root / "clones/app/.git/objects"
        objects.mkdir(parents=True)
        cache = self.cache(objects)
        shutil.rmtree(self.root / "clones/app")
        for n in range(20):
            (self.checks / f"other-{n}").mkdir()
        with patch.object(storage, "owned", wraps=storage.owned) as checked:
            rows = list(storage.Storage(60).checks())
        self.assertEqual([row.path for row in rows], [str(cache)])
        self.assertEqual(checked.call_count, 1)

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

    def test_what_checks_stored_of_files_without_a_commit_goes_after_a_day(self):
        (self.root / "clones/app").mkdir(parents=True)
        cache = self.cache(self.root / "clones/app")
        removable = lambda hours: self.sweep(hours=hours)["kinds"]["checks"]["removable"]
        whole = lambda: [self.sweep()["kinds"]["checks"][key] for key in ("bytes", "items")]
        builds, before = removable(25), whole()
        lock = self.file(cache / "objects.lock", b"")
        self.assertEqual(whole(), before)
        self.assertEqual(removable(23), builds)
        self.assertGreaterEqual(removable(25), builds + len(BLOCK))
        handle = storage.hold(str(lock))  # a check is at work
        self.freed("--free", "all", hours=25)
        self.assertTrue((cache / "objects/ab/cdef").exists())
        os.close(handle)
        # What nobody needs any more goes also while there is room. So does what an interrupted cleaning left.
        left = self.file(cache / (".spool-removing-" + 32 * "0") / "ab/cdef")
        self.assertEqual(self.freed("--free", 0, hours=25), {"checks"})
        self.assertFalse(left.parent.parent.exists() or (cache / "objects").exists())
        self.assertTrue(lock.exists() and (cache / "repository").exists())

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

    def test_peer_build_cache_names_are_matched_before_ownership(self):
        build = self.peer_checks / "0123456789abcdef/built/unit/0"
        self.file(build / "target/spool")
        for n in range(20):
            (self.peer_checks / f"other-{n}").mkdir()
        with patch.object(storage, "owned", wraps=storage.owned) as checked:
            rows = list(storage.Storage(60).peer_builds())
        self.assertEqual([row.path for row in rows], [str(build)])
        self.assertEqual(checked.call_count, 3)

    def test_build_names_are_matched_before_ownership(self):
        cache = self.checks / "0123456789abcdef"
        unit = cache / "built/unit"
        build = unit / "0"
        self.file(build / "target/spool")
        for n in range(25):
            (unit / f"other-{n}").mkdir()
        with patch.object(storage, "owned", wraps=storage.owned) as checked:
            rows = list(storage.Storage(60).builds(str(cache)))
        self.assertEqual([row.path for row in rows], [str(build)])
        self.assertEqual(checked.call_count, 2)

    def test_the_list_of_a_check_build_counts_as_its_last_use(self):
        (self.root / "clones/app").mkdir(parents=True)
        built = self.cache(self.root / "clones/app") / "built/unit"
        time.sleep(0.02)
        recent = time.time()
        os.utime(built / "0.json", (recent, recent))
        self.assertEqual(self.freed("--free", 1, hours=0), {"checks"})
        self.assertEqual({p.name for p in built.iterdir()}, {"0", "0.lock", "0.json", "1.lock"})

    def test_the_list_of_each_build_is_read_once_before_it_is_measured(self):
        (self.root / "clones/app").mkdir(parents=True)
        cache = self.cache(self.root / "clones/app")
        built = cache / "built/unit"
        for n in range(2, 12):
            self.file(built / f"{n}/target/debug/spool")
            self.file(built / f"{n}.lock", b"")
            self.file(built / f"{n}.json", b"{}")
        told = storage.Storage(60)
        with patch.object(storage, "laid", wraps=storage.laid) as read:
            rows = list(told.builds(str(cache)))
            for row in rows:
                told.look(row)
        self.assertEqual(len(rows), 12)
        self.assertEqual(read.call_count, len(rows))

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

    def test_work_checks_ownership_only_for_names_spool_uses(self):
        folder = self.made()
        aside = self.temp / (".spool-removing-" + "a" * 32)
        aside.mkdir()
        (self.temp / "spool-empty").mkdir()
        for n in range(30):
            (self.temp / f"other-{n}").mkdir()
        with patch.object(storage, "owned", wraps=storage.owned) as checked:
            rows = list(storage.Storage(60).work())
        self.assertEqual({row.path for row in rows}, {str(folder), str(aside)})
        self.assertEqual(checked.call_count, 3)

    def test_a_folder_that_cannot_be_examined_hides_no_other_work(self):
        folder = self.made()
        bad = self.temp / "spool-denied"
        self.file(bad / "lock", storage.NOTE)
        scandir = os.scandir

        class Entry:
            def __init__(self, item):
                self.name, self.path = item.name, item.path

            def is_dir(self, follow_symlinks=False):
                return True

            def stat(self, follow_symlinks=False):
                raise PermissionError(13, "Permission denied")

        def entries(path):
            if path != str(self.temp):
                return scandir(path)
            def reading():
                with scandir(path) as items:
                    for item in items:
                        yield Entry(item) if item.name == "spool-denied" else item
            return contextlib.closing(reading())

        with patch.object(storage.os, "scandir", entries):
            rows = list(storage.Storage(60).work())
        self.assertEqual([row.path for row in rows], [str(folder)])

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

    def test_an_environment_in_a_tagged_folder_stays_with_what_is_around_it(self):
        # tox and nox tag the folder of all their environments. uv keeps its own deep in its cache.
        tox, uv = self.target(".tox"), self.target("uv")
        kept = self.file(tox / "py312/pyvenv.cfg")
        self.file(uv / "environments-v2/abc/pyvenv.cfg")
        self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertTrue(kept.exists() and (tox / storage.TAG).exists())
        self.assertFalse(uv.exists())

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
        with patch.object(storage.Storage, "look", away), patch.object(storage.Storage, "remove", taken):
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

        with patch.object(storage.Storage, "look", away), patch.object(storage.Storage, "remove", taken):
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
            str(self.work / "link"): f"is a link to {elsewhere}", str(self.root / "nothing"): "is not there",
            "~/away": f"is a link to {elsewhere}", str(self.root): "holds a whole home folder, list a smaller folder instead",
            str(self.checks): f"is a link to {self.root / 'moved'}"})
        self.assertEqual(report["kinds"], {})
        self.assertTrue((elsewhere / "cache/big").exists() and (self.root / "moved" / lost.name).exists())

    def test_a_relative_cache_root_says_to_list_its_full_path(self):
        missing = os.path.relpath(self.work / "missing")
        self.given["CACHES"] = [".", missing]
        report = self.sweep("--free", "all")
        why = "is not an absolute path, list its full path instead"
        self.assertEqual(report["refused"], {".": why, missing: why})

    def test_a_cache_root_that_cannot_be_read_is_reported(self):
        scandir = os.scandir

        def denied(path):
            if path == str(self.work):
                raise PermissionError(13, "Permission denied")
            return scandir(path)

        with patch.object(storage.os, "scandir", denied):
            report = self.sweep()
        self.assertTrue(report["complete"], "it was not a want of time")
        self.assertEqual(list(report["refused"]), [str(self.work)])
        self.assertIn("cannot be read (Permission denied)", report["refused"][str(self.work)])
        self.assertIn("check that this cache folder is yours and can be read", report["refused"][str(self.work)])

    def test_a_cache_root_named_home_says_to_list_a_smaller_folder(self):
        self.given["CACHES"] = ["~"]
        report = self.sweep("--free", "all")
        self.assertEqual(report["refused"], {"~": "holds a whole home folder, list a smaller folder instead"})

    def test_a_cache_root_that_is_a_file_says_to_list_a_folder(self):
        self.given["CACHES"] = [str(self.precious)]
        report = self.sweep("--free", "all")
        self.assertEqual(report["refused"], {str(self.precious): "is not a folder, list a folder instead"})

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
    def test_clear_does_not_chmod_files_behind_a_link(self):
        folder = self.target()
        (folder / "debug/deps/link").symlink_to(self.precious)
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

    @unittest.skipUnless(POSIX, "links")
    def test_a_link_swapped_in_during_removal_empties_no_other_folder(self):
        folder = self.target()
        victim = self.file(self.root / "victim/keep.txt")
        told, row = self.seen(folder)
        measure = storage.Storage.measure

        def swapped(told, row, path, busy, moved=False, since=None):
            result = measure(told, row, path, busy, moved=moved, since=since)
            if moved:
                shutil.rmtree(path)
                Path(path).symlink_to(victim.parent, target_is_directory=True)
            return result

        with patch.object(storage.Storage, "measure", swapped):
            self.assertGreater(told.remove(row), 0)
        self.assertEqual(victim.read_bytes(), BLOCK)

    def test_clear_does_not_follow_a_junction(self):
        folder = self.target()
        victim = folder / "debug/deps/libapp.rlib"
        lstat, unlinked = os.lstat, []

        def joined(path, *args, **more):
            info = lstat(path, *args, **more)
            if str(path) != str(folder):
                return info
            info = {name: getattr(info, name) for name in dir(info) if name.startswith("st_")}
            return storage.argparse.Namespace(**{**info, "st_file_attributes": 0x400})

        with patch.object(storage.os, "lstat", joined), patch.object(storage.os, "unlink", unlinked.append):
            storage.clear(str(folder))
        self.assertEqual(unlinked, [str(folder)])
        self.assertEqual(victim.read_bytes(), BLOCK)

    def test_a_folder_tells_when_it_changed_where_a_listing_on_windows_does_not(self):
        folder = self.target()
        row, deps = storage.Row("caches", str(folder)), folder / "debug/deps"
        time.sleep(0.05)
        self.file(deps / "gone").unlink()
        scandir = os.scandir

        class Listed:
            def __init__(self, item):
                self.item = item

            def __getattr__(self, name):
                return getattr(self.item, name)

            def stat(self, **how):
                info = self.item.stat(**how)
                old = dict(st_mtime=0, st_ctime=0) if self.item.is_dir(**how) else {}
                fields = {name: getattr(info, name) for name in dir(info) if name.startswith("st_")}
                return storage.argparse.Namespace(**{**fields, **old})

        listed = lambda path: contextlib.nullcontext([Listed(item) for item in scandir(path)])
        with patch.object(storage, "WINDOWS", True), patch.object(storage.os, "scandir", listed):
            storage.Storage(60).measure(row, row.path, set())
        info = os.lstat(deps)
        self.assertEqual(row.used, max(info.st_mtime, info.st_ctime))

    def test_the_last_reading_of_a_leftover_counts_as_use(self):
        image = self.file(self.temp / "image.iso", BLOCK * 6)
        data = self.file(self.temp / "tmp.abc/data", BLOCK * 6)
        recent = time.time() + 23 * 3600
        for path in (image, data):
            os.utime(path, (recent, 1))
        self.assertEqual(self.freed("--free", "all", "--leftovers"), set())
        self.assertTrue(image.exists() and data.exists())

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

    def test_a_checkout_in_the_temp_folder_stays(self):
        # Its commits may be nowhere else, and neither is what was changed since.
        fix, deeper = self.temp / "fix-login", self.temp / "agent/work"
        for n in range(6):
            self.file(fix / f"assets/{n}")
            self.file(deeper / f"assets/{n}")
        self.file(fix / ".git/objects/ab/cdef")
        self.file(deeper / ".git", b"gitdir: /somewhere/else")
        # What a killed cleaning of an older Spool had begun with is no work of anybody.
        half = self.temp / (".spool-removing-" + "0" * 32)
        self.file(half / ".git/objects/ab/cdef")
        self.assertEqual(self.freed("--free", "all", "--leftovers"), {"leftovers"})
        self.assertTrue(fix.exists() and deeper.exists())
        self.assertFalse(half.exists())

    @unittest.skipUnless(sys.platform == "linux", "other systems take no such names")
    def test_a_name_that_is_no_text_hides_nothing_else(self):
        for name in (b"Entw\xfcrfe", b"two\nlines"):
            folder = os.fsencode(self.temp) + b"/" + name
            os.mkdir(folder)
            with open(folder + b"/file", "wb") as file:
                file.write(BLOCK)
        with patch.object(storage.Storage, "measure", side_effect=PermissionError):
            report = self.sweep()
        names = sorted(os.path.basename(path) for path in report["refused"])
        self.assertEqual(names, ["Entw\ufffdrfe", "two\ufffdlines"])
        # A reader in another language takes no half of a letter.
        json.dumps(report, ensure_ascii=False).encode()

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

    def test_a_home_folder_that_is_not_there_is_reported(self):
        self.target()
        stat = os.stat

        def missing(path, *args, **more):
            if path == str(self.home):
                raise FileNotFoundError(2, "No such file or directory")
            return stat(path, *args, **more)

        with patch.object(storage.os, "stat", missing):
            report = self.sweep("--free", 1)
        self.assertIn(str(self.home), report["refused"])
        self.assertIn("cannot be measured", report["refused"][str(self.home)])
        self.assertIn("check that this home folder exists", report["refused"][str(self.home)])
        self.assertEqual(report["kinds"]["caches"]["freed"], 0)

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

    def test_hold_refuses_a_lock_that_is_not_our_regular_file(self):
        lock = self.file(self.work / "app/lock", b"")
        with patch.object(storage, "USER", storage.USER + 1), \
                patch.object(storage.os, "open", wraps=os.open) as opened, self.assertRaises(OSError):
            storage.hold(str(lock))
        self.assertEqual(opened.call_count, 0)
        if POSIX:
            link = self.work / "app/linked.lock"
            link.symlink_to(self.precious)
            with patch.object(storage.os, "open", wraps=os.open) as opened, self.assertRaises(OSError):
                storage.hold(str(link))
            self.assertEqual(opened.call_count, 0)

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

    @unittest.skipUnless(sys.platform == "linux", "only Linux closes a library once it is loaded")
    def test_a_library_that_a_program_has_loaded_stays(self):
        program = """import ctypes, shutil, sys
lines = open("/proc/self/maps").read().splitlines()
library = next(line.split(None, 5)[5] for line in lines if ".so" in line)
ctypes.CDLL(shutil.copy(library, sys.argv[1]))
print(flush=True)
sys.stdin.read()"""
        folder = self.target()
        child = subprocess.Popen([sys.executable, "-I", "-S", "-c", program, str(folder / "debug/libapp.so")],
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        for done in (child.wait, child.stdout.close, child.stdin.close):
            self.addCleanup(done)
        child.stdout.readline()
        with patch.object(storage, "opened", self.opened):
            self.assertEqual(self.freed("--free", "all"), set())
            child.stdin.close()
            child.wait()
            self.assertEqual(self.freed("--free", "all"), {"caches"})

    def test_folders_removed_together_share_one_list_of_what_is_open(self):
        folders = [self.target(f"{n}/target") for n in range(20)]
        # The second list is made after the move, and shows that one of them is open.
        lists = [set(), {storage.key(os.stat(folders[0]))}]
        with patch.object(storage, "opened", side_effect=lists) as listed:
            self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertEqual(listed.call_count, 2)
        self.assertEqual([folder.exists() for folder in folders], [True] + [False] * 19)

    def test_a_failed_recheck_of_open_files_says_to_clean_again(self):
        folder = self.target()
        with patch.object(storage, "opened", side_effect=[set(), None]):
            report = self.sweep("--free", "all")
        self.assertEqual(report["kinds"]["caches"]["freed"], 0)
        self.assertEqual((folder / "debug/deps/libapp.rlib").read_bytes(), BLOCK)
        why = report["refused"]["/usr/sbin/lsof" if storage.MAC else "/proc"]
        self.assertIn("could not recheck open files", why)
        self.assertIn("clean again", why)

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

    def test_a_failed_lsof_is_not_trusted_even_when_it_lists_this_program(self):
        disk, inode = storage.key(os.stat("."))
        output = f"p{os.getpid()}\nD{disk:x}\ni{inode}\n".encode()
        run = subprocess.CompletedProcess([], 0, stdout=output)
        with patch.object(storage, "WINDOWS", False), patch.object(storage, "MAC", True), \
                patch.object(storage.subprocess, "run", return_value=run):
            self.assertEqual(self.opened(), set())
            run.returncode = 1
            self.assertIsNone(self.opened())

    def test_malformed_lsof_output_is_treated_as_unknown(self):
        for output in (b"\n", b"p1\nDnothex\ni2\n"):
            run = storage.subprocess.CompletedProcess([], 0, stdout=output)
            with patch.object(storage, "WINDOWS", False), patch.object(storage, "MAC", True), \
                    patch.object(storage.subprocess, "run", return_value=run):
                self.assertIsNone(self.opened())

    def test_linux_open_file_paths_are_not_kept_all_at_once(self):
        paths = [f"/proc/1/fd/{n}" for n in range(20)]
        counted = []

        class Entries:
            def __init__(self):
                self.at = 0

            def __enter__(self):
                return self

            def __exit__(self, *more):
                pass

            def __iter__(self):
                return self

            def __next__(self):
                if self.at == len(paths):
                    raise StopIteration
                self.at += 1
                return storage.argparse.Namespace(path=paths[self.at - 1])

        entries = Entries()

        def stat(path):
            if path.startswith("/proc/1/fd/"):
                counted.append(entries.at)
            return storage.argparse.Namespace(st_dev=1, st_ino=2)

        maps = lambda path, mode: io.BytesIO(b"")
        with patch.object(storage.os, "listdir", return_value=["1"]), \
                patch.object(storage.os, "scandir", return_value=entries), \
                patch.object(storage.os, "stat", stat), \
                patch.object(storage, "open", maps, create=True):
            rows = list(storage.open_on_linux())
        self.assertEqual(len(rows), 22)
        self.assertEqual(counted, list(range(1, 21)))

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

    def test_a_folder_that_was_not_measured_says_what_to_check(self):
        folder = self.target()
        told = storage.Storage(60)
        row = storage.Row("caches", str(folder), storage.tagged)
        with patch.object(storage, "USER", storage.USER + 1):
            self.assertIsNone(told.look(row))
        self.assertTrue(told.complete, "it was not a want of time")
        self.assertEqual(told.refused, {str(folder): "was not measured in full, so it was left alone, check that "
                                       "it and everything inside belong to this user, can be read and lie on one disk, "
                                       "and clean again"})

    # Windows gives every file the same owner, and the listing of a folder has no inode there.
    @unittest.skipUnless(POSIX, "owners")
    def test_what_somebody_else_left_in_the_temp_folder_is_not_named(self):
        # Every Linux has such folders there, and nobody can do anything about them.
        self.file(self.temp / "image.iso", BLOCK * 6)
        theirs = self.temp / "systemd-private"
        theirs.mkdir()
        inode, ours = theirs.stat().st_ino, storage.ours
        with patch.object(storage, "ours", lambda info: info.st_ino != inode and ours(info)):
            report = self.sweep("--free", "all", "--leftovers")
        self.assertTrue(report["complete"])
        self.assertEqual(report["refused"], {})
        self.assertGreater(report["kinds"]["leftovers"]["freed"], 0)
        self.assertTrue(theirs.exists())

    def test_what_goes_from_the_temp_folder_during_a_look_hides_nothing_else(self):
        # Other programs make and remove their own there all the time.
        self.file(self.temp / "image.iso", BLOCK * 6)
        self.made()
        passing = self.temp / "mktemp"
        scandir = os.scandir

        def busy(path):
            if str(path) != str(self.temp):
                return scandir(path)
            passing.mkdir()
            with scandir(path) as items:
                listed = list(items)
            passing.rmdir()
            return contextlib.nullcontext(listed)

        with patch.object(storage.os, "scandir", busy):
            report = self.sweep()
        self.assertEqual(report["refused"], {})
        self.assertEqual({kind: row["items"] for kind, row in report["kinds"].items()}, {"work": 1, "leftovers": 1})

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

    def test_an_ollama_store_beside_home_keeps_its_full_folder_path(self):
        beside = self.root / "home2/models"
        self.given["OLLAMA"] = [[11435, str(beside)]]
        self.pulled(beside, "plain:latest", ("a", 40_000))
        self.assertEqual(self.models()["plain:latest"]["folder"], str(beside))

    def test_an_ollama_store_that_is_home_is_shortened_to_a_tilde(self):
        self.given["OLLAMA"] = [[11435, str(self.home)]]
        self.pulled(self.home, "plain:latest", ("a", 40_000))
        self.assertEqual(self.models()["plain:latest"]["folder"], "~")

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
            db.executemany("insert into model_usage_hourly values (?, ?)", [(3600, "fast"), (7200, "fast")])
            db.commit()
        models = self.models()
        self.assertEqual({name: (row["ids"], row["used_at"], row["prompts"]) for name, row in models.items()}, {
            "Chat-4bit": ([["LM Studio", "Chat-4bit"], ["oMLX", "fast"]], 7200, False),
            "own": ([["oMLX", "own"]], None, False), "Earlier prompts": ([], None, True)})

    @unittest.skipUnless(POSIX, "links")
    def test_an_omlx_link_to_an_unknown_folder_is_not_followed(self):
        base = self.home / ".omlx"
        (base / "models").mkdir(parents=True)
        kept = self.file(self.root / "elsewhere/model.safetensors")
        (base / "models/fast").symlink_to(self.root / "elsewhere", target_is_directory=True)
        self.assertEqual(self.models(), {})
        self.assertTrue(kept.exists())

    @unittest.skipUnless(POSIX, "links")
    def test_an_omlx_link_to_a_model_listed_later_is_known(self):
        import sqlite3
        base = self.home / ".omlx"
        self.file(base / "models/z/model.safetensors")
        (base / "models/a").symlink_to(base / "models/z", target_is_directory=True)
        with contextlib.closing(sqlite3.connect(base / "usage.sqlite3")) as db:
            db.execute("create table model_usage_hourly (timestamp_hour integer, model_id text)")
            db.executemany("insert into model_usage_hourly values (?, ?)", [(3600, "z"), (7200, "a")])
            db.commit()
        row = self.models()["z"]
        self.assertEqual(row["ids"], [["oMLX", "z"], ["oMLX", "a"]])
        self.assertEqual(row["used_at"], 7200)

    @unittest.skipUnless(POSIX, "links")
    def test_an_omlx_link_is_resolved_when_it_is_looked_up(self):
        import sqlite3
        base = self.home / ".omlx"
        models = base / "models"
        for name in ("b", "c"):
            self.file(models / name / "model.safetensors")
        link = models / "a"
        link.symlink_to(models / "b", target_is_directory=True)
        with contextlib.closing(sqlite3.connect(base / "usage.sqlite3")) as db:
            db.execute("create table model_usage_hourly (timestamp_hour integer, model_id text)")
            db.execute("insert into model_usage_hourly values (7200, 'a')")
            db.commit()
        realpath = os.path.realpath
        changed = False

        def resolving(path):
            nonlocal changed
            resolved = realpath(path)
            if path == str(link) and not changed:
                changed = True
                link.unlink()
                link.symlink_to(models / "c", target_is_directory=True)
            return resolved

        with patch.object(storage.os.path, "realpath", resolving):
            rows = self.models()
        self.assertEqual(rows["b"]["ids"], [["oMLX", "b"]])
        self.assertEqual(rows["c"]["ids"], [["oMLX", "c"], ["oMLX", "a"]])
        self.assertEqual(rows["c"]["used_at"], 7200)

    def test_an_omlx_model_folder_named_with_a_tilde_is_read(self):
        base = self.home / ".omlx"
        self.file(self.home / "kept/own/model.safetensors")
        settings = {"model": {"model_dirs": ["~/kept"]}}
        self.file(base / "settings.json", json.dumps(settings).encode())
        report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["own"])
        self.assertEqual(report["refused"], {})

    def test_omlx_plain_model_folders_are_not_checked_twice(self):
        base = self.home / ".omlx"
        for n in range(20):
            self.file(base / f"models/{n}/model.safetensors")
        isdir = os.path.isdir
        checked = []

        def checking(path):
            if str(path).endswith(os.sep):
                checked.append(path)
            return isdir(path)

        with patch.object(storage.os.path, "isdir", checking):
            report = self.sweep("--free", 0)
        self.assertEqual(len(report["models"]), 20)
        self.assertEqual(checked, [])

    def test_an_unreadable_omlx_model_folder_hides_no_other_models(self):
        base = self.home / ".omlx"
        denied = self.root / "denied"
        denied.mkdir()
        self.file(base / "models/own/model.safetensors")
        settings = {"model": {"model_dirs": [str(denied), str(base / "models")]}}
        self.file(base / "settings.json", json.dumps(settings).encode())
        listdir = os.listdir

        def listing(path):
            if path == str(denied):
                raise PermissionError(13, "Permission denied")
            return listdir(path)

        with patch.object(storage.os, "listdir", listing):
            report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["own"])
        self.assertEqual(list(report["refused"]), [str(denied)])
        self.assertIn("cannot be read (Permission denied)", report["refused"][str(denied)])

    def test_hugging_face_checks_ownership_only_for_model_folders(self):
        hub = self.root / "cache/huggingface/hub"
        self.file(hub / "models--org--name/snapshots/1/model.safetensors")
        for n in range(20):
            (hub / f"datasets--org--{n}").mkdir()
        with patch.object(storage, "owned", wraps=storage.owned) as checked:
            models = self.models()
        self.assertEqual(list(models), ["org/name"])
        self.assertEqual(checked.call_count, 1)

    def test_a_hugging_face_home_named_with_a_tilde_is_read(self):
        self.file(self.home / "hf/hub/models--org--name/snapshots/1/model.safetensors")
        with patch.dict(os.environ, {"HF_HOME": "~/hf"}):
            report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["org/name"])
        self.assertEqual(report["refused"], {})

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

    def test_a_model_of_hugging_face_stays_wherever_it_is_kept(self):
        # A program can name any folder for them, and Hugging Face tags that one too.
        hub, cache = self.target("app/models"), self.target("cache")
        kept = [self.file(folder / "models--org--name/snapshots/1/model.safetensors") for folder in (hub, cache / "deep")]
        build = self.target("cache/build")
        for path in kept:  # Even with a tag of its own.
            self.file(path.parents[2] / storage.TAG, SIGNED)
        self.assertEqual(self.models(), {})
        self.assertEqual(self.sweep()["kinds"]["caches"]["items"], 1, "what holds only models is no cache")
        self.assertEqual(self.freed("--free", "all"), {"caches"})
        self.assertFalse(build.exists(), "what lies beside a model still goes")
        self.assertTrue(all(path.exists() for path in kept))

    def test_a_tagged_model_folder_is_never_taken(self):
        model = self.root / "cache/huggingface/hub/models--org--name"
        kept = self.file(model / "snapshots/1/model.safetensors")
        self.file(model / storage.TAG, SIGNED)
        self.given["CACHES"] = [str(self.root / "cache")]
        self.assertIn("org/name", self.models())
        self.assertNotIn("caches", self.sweep()["kinds"])
        self.assertEqual(self.freed("--free", "all"), set())
        self.assertTrue(kept.exists())

    def test_a_cache_root_at_or_inside_a_model_leaves_its_files_alone(self):
        model = self.home / ".lmstudio/models/maker/Chat-4bit"
        kept = self.file(model / "parts/one/model.safetensors")
        self.file(kept.parent / storage.TAG, SIGNED)
        self.given["CACHES"] = [str(model), str(model / "parts")]
        report = self.sweep("--free", "all")
        self.assertEqual([row["name"] for row in report["models"]], ["Chat-4bit"])
        self.assertTrue(kept.exists())
        self.assertNotIn("caches", report["kinds"])
        why = "is a model or inside one, list a folder outside the model instead"
        self.assertEqual(report["refused"], {str(model): why, str(model / "parts"): why})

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

        for roots in ([], [str(self.work / "missing")]):
            self.given["CACHES"] = roots
            models.found.reads = 0
            told = storage.Storage(60)
            self.assertEqual(list(told.caches(models)), [])
            self.assertEqual(models.found.reads, 0)
            self.assertEqual(list(told.refused), roots)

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

    def test_a_model_is_not_weighed_through_a_junction(self):
        model = self.root / "model"
        own = self.file(model / "own")
        self.file(model / "away/other")
        lstat, away = os.lstat, str(model / "away")

        def joined(path, *args, **more):
            info = lstat(path, *args, **more)
            if str(path) != away:
                return info
            info = {name: getattr(info, name) for name in dir(info) if name.startswith("st_")}
            return storage.argparse.Namespace(**{**info, "st_file_attributes": 0x400})

        with patch.object(storage.os, "lstat", joined):
            size = storage.weigh(str(model))
        info = lstat(own)
        self.assertEqual(size, info.st_size if storage.WINDOWS else info.st_blocks * 512)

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

    def test_malformed_settings_are_treated_as_empty(self):
        self.file(self.home / ".lmstudio/settings.json", b"not json")
        self.file(self.home / ".lmstudio/models/maker/Chat-4bit/model.safetensors")
        self.file(self.home / ".omlx/settings.json", b"[]")
        self.file(self.home / ".omlx/models/own/model.safetensors")
        report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["Chat-4bit", "own"])
        self.assertEqual(report["refused"], {})

    def test_non_string_lm_studio_downloads_folder_hides_no_models(self):
        self.file(self.home / ".lmstudio/settings.json", b'{"downloadsFolder": 123}')
        self.file(self.home / ".lmstudio/models/maker/Chat-4bit/model.safetensors")
        report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["Chat-4bit"])
        self.assertEqual(report["refused"], {})

    def test_an_lm_studio_downloads_folder_named_with_a_tilde_is_read(self):
        self.file(self.home / "lmstudio/maker/Chat-4bit/model.safetensors")
        self.file(self.home / ".lmstudio/settings.json", b'{"downloadsFolder": "~/lmstudio"}')
        report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["Chat-4bit"])
        self.assertEqual(report["refused"], {})

    def test_null_omlx_settings_sections_hide_no_models(self):
        self.file(self.home / ".omlx/settings.json", b'{"model": null, "cache": null}')
        self.file(self.home / ".omlx/models/own/model.safetensors")
        self.file(self.home / ".omlx/kvcache/1")
        report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["own", "Earlier prompts"])
        self.assertEqual(report["refused"], {})

    def test_an_omlx_prompt_cache_under_tilde_is_listed_and_kept(self):
        prompt_dir = self.home / "cache/kvcache"
        kept = self.file(prompt_dir / "1")
        self.file(prompt_dir / storage.TAG, SIGNED)
        self.file(self.home / ".omlx/settings.json", b'{"cache": {"ssd_cache_dir": "~/cache/kvcache"}}')
        self.given["CACHES"] = [str(self.home / "cache")]
        report = self.sweep("--free", "all")
        self.assertEqual([row["name"] for row in report["models"]], ["Earlier prompts"])
        self.assertTrue(kept.exists())
        self.assertNotIn("caches", report["kinds"])

    def test_missing_sqlite3_hides_no_omlx_models(self):
        self.file(self.home / ".omlx/models/own/model.safetensors")
        self.file(self.home / ".omlx/usage.sqlite3", b"")
        with patch.dict(sys.modules, {"sqlite3": None}):
            report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["own"])
        self.assertEqual(report["refused"], {})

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

        other = self.root / "other"
        self.file(other / "kvcache/1")
        known.rows = 0
        models.omlx(str(other))
        self.assertEqual(known.rows, 0)
        self.assertTrue(known[str(other / "kvcache")]["prompts"])

    def test_a_usage_list_that_cannot_be_read_hides_no_omlx_models(self):
        self.file(self.home / ".omlx/models/own/model.safetensors")
        # Made and never filled, and interrupted while it was made.
        for usage in (b"", b"SQLite format 3\0" + bytes(64)):
            with self.subTest(usage=usage):
                self.file(self.home / ".omlx/usage.sqlite3", usage)
                report = self.sweep("--free", 0)
                self.assertEqual([row["name"] for row in report["models"]], ["own"])
                self.assertEqual(report["refused"], {})

    def test_a_null_usage_time_hides_no_omlx_models(self):
        import sqlite3
        base = self.home / ".omlx"
        self.file(base / "models/first/model.safetensors")
        self.file(base / "models/second/model.safetensors")
        with contextlib.closing(sqlite3.connect(base / "usage.sqlite3")) as db:
            db.execute("create table model_usage_hourly (timestamp_hour integer, model_id text)")
            db.execute("insert into model_usage_hourly values (null, 'first')")
            db.commit()
        report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["first", "second"])
        self.assertIsNone(next(row["used_at"] for row in report["models"] if row["name"] == "first"))
        self.assertEqual(report["refused"], {})

    def test_a_non_numeric_usage_time_hides_no_omlx_models(self):
        import sqlite3
        base = self.home / ".omlx"
        self.file(base / "models/first/model.safetensors")
        self.file(base / "models/second/model.safetensors")
        with contextlib.closing(sqlite3.connect(base / "usage.sqlite3")) as db:
            db.execute("create table model_usage_hourly (timestamp_hour integer, model_id text)")
            db.executemany("insert into model_usage_hourly values (?, ?)", [(3600, "first"), ("not-a-time", "first"), (7200, "first")])
            db.commit()
        report = self.sweep("--free", 0)
        self.assertEqual([row["name"] for row in report["models"]], ["first", "second"])
        self.assertEqual(next(row["used_at"] for row in report["models"] if row["name"] == "first"), 7200)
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
                   b'{"name": "negative", "size": -1}, {"name": "flag", "size": true},'
                   b'{"name": "good:latest", "size": 50000}]}')
        with patch.object(storage.http.client, "HTTPConnection") as server:
            server.return_value.getresponse.return_value.read.return_value = payload
            self.assertEqual(self.ask(11435, "ps"), [{"name": "good:latest", "size": 50000}])

    def test_a_server_of_ollama_with_null_models_says_nothing(self):
        with patch.object(storage.http.client, "HTTPConnection") as server:
            server.return_value.getresponse.return_value.read.return_value = b'{"models": null}'
            self.assertEqual(self.ask(11435, "ps"), [])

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
        clear, monotonic, cleared = storage.clear, time.monotonic, []

        def slow(top):
            clear(top)
            cleared.append(top)

        with patch.object(storage, "clear", slow), \
                patch.object(storage.time, "monotonic", lambda: monotonic() + 1000 * len(cleared)):
            report = self.sweep("--free", "all")
        self.assertFalse(report["complete"])
        self.assertEqual(first.exists() + second.exists(), 1)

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
        self.assertTrue(folder.exists())


if __name__ == "__main__":
    unittest.main()
