"""Storage qualification. All writes, leases and reclaim fixtures are private."""

import json
import os
from pathlib import Path, PureWindowsPath
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import storage

POSIX = os.name == "posix"
if os.name == "nt":
    import runpy
    create_owned = runpy.run_path(str(Path(__file__).resolve().parents[1] /
                                      "tests/support/storage_fixture.py"))["create"]

AGO = int(time.time()) - 14 * 86400
STAMP = "a" * 64
SCOPE = f"{STAMP}-{'b' * 64}"
PROVIDERS = dict(version=1, observed_at=AGO, devin=None, grok=None, cloud=None)


def mkdir(path):
    if POSIX:
        path.mkdir(parents=True, exist_ok=True, mode=0o700)
    elif not path.exists():
        create_owned(path, directory=True)


def write(path, data, observed=AGO):
    mkdir(path.parent)
    if not POSIX and not path.exists():
        create_owned(path)
    path.write_bytes(data if isinstance(data, bytes) else json.dumps(data).encode())
    if POSIX:
        path.chmod(0o600)
    os.utime(path, (observed, observed))
    return path


class StorageTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.inventory = self.root / ".spool/inventory"
        self.cache = self.root / "build-cache/v1"
        for folder in (self.inventory, self.cache):
            mkdir(folder.parent)
            mkdir(folder)
            # Surface the exact failing handle/owner guard before report()
            # intentionally collapses unsafe roots to the public blocked state.
            with storage.directory(folder):
                pass
        self.build = self.cache / ("build-" + "a" * 32)
        self.deps = self.build / "desktop/release/deps"
        loader = patch.object(storage, "roots", return_value=(self.inventory, self.cache))
        loader.start()
        self.addCleanup(loader.stop)

    def preview(self):
        return storage.report()

    def apply(self, plan):
        return storage.report(expected=plan["plan_sha256"])

    def cache_row(self, kind="providers", body=None, scope=SCOPE):
        file = self.inventory / f"{kind}-{scope}.json"
        write(file.with_suffix(".lock"), b"")
        return write(file, PROVIDERS if body is None else body)

    def marker(self, **overrides):
        mkdir(self.build)
        info = self.build.stat()
        data = dict(version=1, kind="source-build-targets", id=self.build.name, created_at=AGO,
                    tag="v1.2.3", sha="a"*40, platform=storage.PLATFORM, dev=info.st_dev, ino=info.st_ino)
        return write(self.build / storage.LEASE, {**data, **overrides})

    def target(self, folder=None, crate="example", ext="rlib", body=b"!<arch>\nexample"):
        file = (folder or self.deps) / f"lib{crate}-{'d' * 16}.{ext}"
        return write(file, body)

    def test_preview_is_repeatable_and_discloses_no_paths_names_or_bodies(self):
        file = self.cache_row()
        before = set(self.root.rglob("*"))
        first = self.preview()
        second = self.preview()
        self.assertEqual(first["plan_sha256"], second["plan_sha256"])
        self.assertRegex(first["plan_sha256"], "^[a-f0-9]{64}$")
        self.assertEqual(first["state"], "preview")
        self.assertEqual(first["categories"]["inventory"], {"files": 1, "bytes": file.stat().st_size})
        self.assertEqual(first["reclaimed_files"], 0)
        self.assertEqual(before, set(self.root.rglob("*")))
        for sensitive in (str(self.root), STAMP, "devin", "providers"):
            self.assertNotIn(sensitive, json.dumps(first))

    def test_windows_open_compares_like_timestamps_and_keeps_changes_in_the_plan(self):
        fields = dict(st_dev=1, st_ino=2, st_nlink=1, st_mode=0o100600,
                      st_size=88, st_mtime_ns=7, st_ctime_ns=3, st_birthtime_ns=3)
        path = SimpleNamespace(**fields)
        opened = SimpleNamespace(**dict(fields, st_ctime_ns=9))
        with patch.object(storage, "WINDOWS", True):
            self.assertEqual(storage.opening_stamp(path), storage.opening_stamp(opened))
            self.assertNotEqual(storage.stamp(path), storage.stamp(opened))
            for key in fields.keys() - {"st_ctime_ns"}:
                changed = SimpleNamespace(**{**fields, key: fields[key] + 1})
                self.assertNotEqual(storage.opening_stamp(path), storage.opening_stamp(changed), key)
            del opened.st_birthtime_ns
            self.assertEqual(storage.opening_stamp(opened), storage.stamp(opened))
        with patch.object(storage, "WINDOWS", False):
            self.assertNotEqual(storage.opening_stamp(path), storage.opening_stamp(opened))

    def test_only_local_windows_drive_roots_including_rust_canonical_paths(self):
        for path in (r"C:\Users\Test\.spool", r"\\?\D:\Users\Test\.spool"):
            self.assertRegex(PureWindowsPath(path).drive, storage.LOCAL_DRIVE)
        for path in (r"\\server\share\dir", r"\\?\UNC\server\share\dir", r"\\.\PIPE\name", r"\relative"):
            self.assertIsNone(storage.LOCAL_DRIVE.fullmatch(PureWindowsPath(path).drive))

    @unittest.skipUnless(os.name == "nt", "Windows file ownership")
    def test_windows_fixture_ownership_is_checked_without_replacing_existing_files(self):
        path = self.cache_row()
        before = path.read_bytes()
        with self.assertRaises(FileExistsError):
            create_owned(path)
        self.assertEqual(path.read_bytes(), before)
        with storage.directory(self.inventory) as folder, folder.file(path.name) as (fd, _):
            self.assertEqual(os.read(fd, len(before)), before)
        plan = self.preview()
        self.assertEqual(plan["eligible_files"], 1)
        with patch.object(storage.security, "EqualSid", return_value=0):
            result = self.apply(plan)
            self.assertEqual(result["state"], "blocked")
            self.assertEqual(result["reclaimed_files"], 0)
        self.assertEqual(path.read_bytes(), before)

    def test_only_stale_locked_schema_matched_snapshots(self):
        eligible = [self.cache_row()]
        tool = dict(observed_at=AGO, current="1", available="2", manager="npm", state="available", detail="ok")
        eligible.append(self.cache_row("software", dict(version=1, observed_at=AGO, platform="linux",
                                                       tools=dict(codex=tool))))
        sources = {key: dict(state="ok", items=[], other=0)
                   for key in "codex_mcp codex_apps codex_plugins claude_plugins python_sdks node_sdks".split()}
        eligible.append(self.cache_row("integrations", dict(version=1, observed_at=AGO,
                                                           refresh=True, sources=sources)))
        sample = dict(version=1, observed_at=AGO, platform="macos", sample_ms=200, cpu_threads=4,
                      cpu_busy_bps=1500, load_1m=1, ram_total_bytes=4096, ram_available_bytes=None,
                      swap_total_bytes=None, swap_used_bytes=None, compressed_bytes=None, commit_limit_bytes=None,
                      commit_used_bytes=None, swap_in_bytes_per_sec=None, swap_out_bytes_per_sec=None,
                      pressure="normal", memory_pressure="normal")
        eligible.append(self.cache_row("compute", dict(machines=dict(local=dict(scan_failed=False,
                                                                               trend=[sample]))), STAMP))
        disk = dict(sample, disk_total_bytes=4096, disk_free_bytes=256, disk_pressure="critical")
        history = dict(machines=dict(local=dict(scan_failed=False, trend=[sample, disk])))
        eligible.append(self.cache_row("compute", history, "b"*64))
        bad_disk = []
        for index, extra in enumerate(({"disk_free_bytes": 5}, {"disk_pressure":"unknown"},
                dict(disk_total_bytes=1, disk_free_bytes=2, disk_pressure="normal"),
                dict(disk_total_bytes=None, disk_free_bytes=1, disk_pressure=None))):
            row = dict(machines=dict(local=dict(scan_failed=False, trend=[{**sample, **extra}])))
            bad_disk.append(self.cache_row("compute", row, str(index)*64))
        keep = [self.cache_row("models"), self.cache_row("ledger"), self.cache_row("providers", {}, "invalid"),
                write(self.inventory / "apps.zip", b"archive"), write(self.root / "ledger.json", PROVIDERS),
                *bad_disk]
        planned = self.preview()
        self.assertEqual(planned["eligible_files"], len(eligible))
        result = self.apply(planned)
        self.assertEqual(result["state"], "applied")
        self.assertEqual(result["reclaimed_bytes"], planned["eligible_bytes"])
        self.assertTrue(all(not p.exists() and p.with_suffix(".lock").exists() for p in eligible))
        self.assertTrue(all(p.is_file() for p in keep))
        self.assertEqual(self.apply(planned)["state"], "changed")

    def test_fresh_stale_missing_invalid_or_oversized_evidence_holds(self):
        file = self.cache_row()
        lock = file.with_suffix(".lock")
        for body in (b"{}", b'{"version": 1, "version": 1}', b"\xff", b"["*2500, b"x"*(storage.MIB + 1),
                     dict(PROVIDERS, observed_at=int(time.time())), dict(PROVIDERS, version=True),
                     dict(PROVIDERS, unrecognized="field"), dict(PROVIDERS, devin={"x":"y"})):
            write(file, body)
            self.assertEqual(self.preview()["eligible_files"], 0)
        write(file, PROVIDERS, int(time.time()))
        self.assertEqual(self.preview()["eligible_files"], 0)
        write(file, PROVIDERS)
        write(lock, b"not a lock")
        self.assertEqual(self.preview()["eligible_files"], 0)
        lock.unlink()
        self.assertEqual(self.preview()["eligible_files"], 0)
        self.assertFalse(lock.exists())

    def test_provider_section_with_invalid_version_is_not_accepted(self):
        devin = dict(version=1, observed_at=AGO, plan=None, families=None, other=None)
        file = self.cache_row(body=dict(PROVIDERS, devin=devin))
        self.assertEqual(self.preview()["eligible_files"], 1)
        for bad in (2, True, "1"):
            write(file, dict(PROVIDERS, devin=dict(devin, version=bad)))
            self.assertEqual(self.preview()["eligible_files"], 0)
        self.assertTrue(file.is_file())

    def test_active_inventory_writer_and_active_build_hold(self):
        file = self.cache_row()
        lease = self.marker()
        target = self.target()
        plan = self.preview()
        self.assertEqual(plan["eligible_files"], 2)
        with file.with_suffix(".lock").open("rb") as first, lease.open("rb") as second:
            if POSIX:
                import fcntl
                for handle in first, second:
                    fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.assertEqual(self.preview()["eligible_files"], 0)
            self.assertEqual(self.apply(plan)["state"], "changed")
        self.assertTrue(file.exists() and target.exists())
        self.assertEqual(self.preview()["eligible_files"], 2)

    def test_unleased_foreign_or_recent_build_is_never_counted(self):
        file = self.target()
        self.assertEqual(self.preview()["eligible_files"], 0)
        self.build.chmod(0o700)
        for changes in ({"ino": 0}, {"platform": "other"}, {"tag": "dev"}, {"id": "different"},
                        {"created_at": int(time.time())}, {"unknown": 1}, {"kind": "scratch"}):
            self.marker(**changes)
            self.assertEqual(self.preview()["eligible_files"], 0)
        lease = self.marker()
        os.utime(lease, None)
        self.assertEqual(self.preview()["eligible_files"], 0)
        self.marker()
        os.utime(file, None)
        self.assertEqual(self.preview()["eligible_files"], 0)
        self.assertTrue(file.is_file())

    def test_scoped_build_cleanup_counts_logical_bytes_and_keeps_products_and_sources(self):
        lease = self.marker()
        file = self.target()
        # Sparse fixture exercises large logical sizes without large disk writes.
        with file.open("r+b") as fixture:
            fixture.truncate(1024**3 if POSIX else 8192)
        os.utime(file, (AGO, AGO))
        meta = self.target(self.build / "engine/release/deps", ext="rmeta", body=b"rust\x00\x00\x00\nmetadata")
        keep = [self.target(self.root / "target/release/deps"), self.target(self.build / "checkout"),
                self.target(self.build / "desktop/debug/deps"), self.target(crate="wrong", body=b"metadata"),
                self.target(ext="zip"), write(self.deps / "README.md", b"notes"), lease,
                write(self.build / "desktop/release/bundle/Spool.app.zip", b"protected")]
        size = file.stat().st_size + meta.stat().st_size
        plan = self.preview()
        self.assertEqual(plan["categories"]["scratch"], {"files": 2, "bytes": size})
        result = self.apply(plan)
        self.assertEqual(result["state"], "applied")
        self.assertEqual((result["reclaimed_files"], result["reclaimed_bytes"]), (2, size))
        self.assertFalse(file.exists() or meta.exists())
        self.assertTrue(all(path.is_file() for path in keep))

    def test_short_artifact_header_read_is_not_accepted(self):
        self.marker()
        file = self.target(ext="so", body=b"\x7fELFabcd")
        read = storage.os.read
        def short_read(fd, length):
            if length == 8:
                return read(fd, 4)
            return read(fd, length)
        with patch.object(storage.os, "read", side_effect=short_read):
            self.assertEqual(self.preview()["eligible_files"], 0)
        self.assertEqual(self.preview()["eligible_files"], 1)
        self.assertTrue(file.is_file())

    def test_changed_data_even_same_length_or_replaced_lock_invalidates_entire_plan(self):
        file = self.cache_row()
        self.marker()
        artifact = self.target()
        plan = self.preview()
        write(file, dict(PROVIDERS, observed_at=AGO - 1))
        self.assertEqual(self.apply(plan)["state"], "changed")
        self.assertTrue(file.exists() and artifact.exists())
        plan = self.preview()
        lock = file.with_suffix(".lock")
        lock.rename(self.root / "old-lock")
        write(lock, b"")
        self.assertEqual(self.apply(plan)["state"], "changed")
        self.assertTrue(file.exists() and artifact.exists())

    def test_newly_eligible_file_between_passes_stops_cleanup(self):
        file = self.cache_row(scope=f"{'f' * 64}-{STAMP}")
        plan = self.preview()
        scan = storage.Scan.run
        def change_between_passes(current, paths):
            if current.expected is not None:
                self.cache_row(scope=f"{'0' * 64}-{STAMP}")
            scan(current, paths)
        with patch.object(storage.Scan, "run", change_between_passes):
            result = self.apply(plan)
        self.assertEqual(result["state"], "changed")
        self.assertEqual(result["reclaimed_files"], 0)
        self.assertTrue(file.exists())

    def test_hardlinks_and_weak_permissions_are_skipped(self):
        file = self.cache_row()
        other = self.root / "other"
        os.link(file, other)
        self.assertEqual(self.preview()["eligible_files"], 0)
        self.assertTrue(file.exists() and other.exists())
        if POSIX:
            other.unlink()
            file.chmod(0o644)
            self.assertEqual(self.preview()["eligible_files"], 0)
            file.chmod(0o600)
            self.inventory.chmod(0o755)
            self.assertEqual(self.preview()["state"], "blocked")

    def test_links_in_ancestor_lock_artifact_and_data_paths_are_never_followed(self):
        file = self.cache_row()
        other = self.root / "other"
        file.rename(other)
        try:
            file.symlink_to(other)
        except OSError:
            self.skipTest("symbolic links unavailable for this user")
        self.assertEqual(self.preview()["eligible_files"], 0)
        file.unlink()
        other.rename(file)
        lock = file.with_suffix(".lock")
        lock.rename(other)
        lock.symlink_to(other)
        self.assertEqual(self.preview()["eligible_files"], 0)
        self.marker()
        external = self.root / "outside"
        artifact = self.target(external / "release/deps")
        (self.build / "desktop").symlink_to(external, target_is_directory=True)
        self.assertEqual(self.preview()["eligible_files"], 0)
        moved = self.root / "moved"
        self.inventory.rename(moved)
        self.inventory.symlink_to(moved, target_is_directory=True)
        self.assertEqual(self.preview()["state"], "blocked")
        self.assertTrue(artifact.is_file() and other.is_file())

    def test_truncated_results_do_not_authorize_even_the_visible_files(self):
        file = self.cache_row()
        for limit in ["MAX_READ", "MAX_NAMES", "MAX_FILES", "MAX_BYTES", "MAX_INVENTORY"]:
            with self.subTest(limit=limit), patch.object(storage, limit, 0):
                plan = self.preview()
                self.assertTrue(plan["truncated"])
                self.assertEqual(self.apply(plan)["state"], "blocked")
                self.assertTrue(file.exists())
        with patch.object(storage.time, "monotonic", side_effect=[1.0, 12.0]):
            self.assertTrue(self.preview()["truncated"])

    @unittest.skipUnless(POSIX, "Windows uses handle disposition")
    def test_replacement_at_rename_is_preserved(self):
        file = self.cache_row()
        source = self.root / "authorized"
        marker = b"substituted item"
        plan = self.preview()
        rename = os.rename
        def race(name, stage, **kwargs):
            rename(file, source)
            write(file, marker)
            rename(name, stage, **kwargs)
        with patch.object(storage.os, "rename", side_effect=race):
            result = self.apply(plan)
        self.assertEqual(result["state"], "partial")
        self.assertEqual(result["reclaimed_files"], 0)
        self.assertTrue(source.exists())
        self.assertTrue(any(p.read_bytes() == marker for p in self.inventory.rglob("*") if p.is_file()))

    def test_reclaim_stops_and_reports_partial_after_an_error(self):
        file = self.cache_row()
        self.marker()
        target = self.target()
        remove = storage.remove
        def fail_after_one(folder, name, fd, info):
            if name == target.name:
                raise OSError()
            remove(folder, name, fd, info)
        with patch.object(storage, "remove", side_effect=fail_after_one):
            result = self.apply(self.preview())
        self.assertEqual(result["state"], "partial")
        self.assertEqual(result["reclaimed_files"], 1)
        self.assertTrue(target.exists())
        self.assertFalse(file.exists())

    def test_hostname_lookup_failure_blocks_report_without_crashing(self):
        file = self.cache_row()
        plan = self.preview()
        with patch("socket.gethostname", side_effect=OSError("no hostname")):
            blocked = self.preview()
            applied = self.apply(plan)
        self.assertEqual(blocked["state"], "blocked")
        self.assertEqual(applied["state"], "blocked")
        self.assertEqual(applied["reclaimed_files"], 0)
        self.assertTrue(file.is_file())

    def test_cli_rejects_arbitrary_paths_missing_or_invalid_plans_without_echo(self):
        script = Path(storage.__file__).resolve()
        env = dict(os.environ, HOME=str(self.root), USERPROFILE=str(self.root))
        for args in (["--root", "private-value"], ["--apply"], ["--apply", "--expect-plan", STAMP.upper()],
                     ["--expect-plan", STAMP], ["--ap"], ["--expect", "private-value"]):
            result = subprocess.run([sys.executable, "-I", "-S", script, *args], env=env, cwd=self.root,
                                    capture_output=True, check=False)
            self.assertEqual(result.returncode, 2)
            self.assertNotIn(b"private-value", result.stderr)
            self.assertFalse(result.stdout)
        self.cache_row()
        result = subprocess.run([sys.executable, "-I", "-S", "-", "--pool-inventory"],
                                input=script.read_bytes(), env=env, cwd=self.inventory.parent,
                                capture_output=True, check=True)
        self.assertEqual(json.loads(result.stdout)["eligible_files"], 1)


if __name__ == "__main__":
    unittest.main()
