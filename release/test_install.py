"""Offline update tests. Never use an existing installation, network or account."""

from contextlib import ExitStack
import ctypes
import errno
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import install as updater


class PowerLoss(BaseException):
    """Bypass ordinary failure handling to simulate process termination."""


def sha(data):
    return hashlib.sha256(data).hexdigest()


def native_binary(target, body, *, nsis=False):
    """Just enough of each native format to test machine checks without executing bytes."""
    header = bytearray(96)
    if target in (updater.MAC, updater.MAC_INTEL):
        header[:4] = b"\xcf\xfa\xed\xfe"
        header[4:8] = bytes.fromhex("0c000001" if target == updater.MAC else "07000001")
        header[12] = 2
    elif target in (updater.LINUX, updater.LINUX_ARM):
        header[:7] = b"\x7fELF\x02\x01\x01"
        header[16] = 3
        header[18] = 62 if target == updater.LINUX else 183
    else:
        header[:2] = b"MZ"
        header[60] = 64
        header[64:68] = b"PE\0\0"
        header[68:70] = bytes.fromhex("4c01" if nsis else "6486" if target == updater.WIN else "64aa")
        header[84] = 2
        header[86] = 2
        header[88:90] = bytes.fromhex("0b01" if nsis else "0b02")
    return bytes(header) + body


def archive(tag, extra=None, *, target=updater.MAC, engine=None, desktop=None):
    output = io.BytesIO()
    with zipfile.ZipFile(output, "w") as app:
        info = {
            "CFBundleIdentifier": "ai.ashlr.spool", "CFBundleExecutable": "spool-desktop",
            "CFBundlePackageType": "APPL", "CFBundleShortVersionString": tag[1:],
        }
        app.writestr("Spool.app/Contents/Info.plist", plistlib.dumps(info))
        app.writestr("Spool.app/Contents/MacOS/spool",
                     native_binary(engine or target, f"spool {tag[1:]}\n".encode()))
        app.writestr("Spool.app/Contents/MacOS/spool-desktop",
                     native_binary(desktop or target, ("app " + tag).encode()))
        if extra:
            app.writestr(extra, "outside")
    return output.getvalue()


class UpdateTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        self.enterContext = stack.enter_context  # TestCase gained this in Python 3.11.
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.home = Path(root.name).resolve()
        self.files = {}
        self.calls = []
        self.kind, self.target = "cli", updater.LINUX
        self.busy = False
        self.signature = "Valid"
        self.installed = None
        self.bad_subject = False
        self.release("v1.0.0")
        self.run_command = updater.execute
        self.download = updater.fetch
        self.enterContext(patch.object(updater, "api", side_effect=self.api))
        self.enterContext(patch.object(updater, "fetch", side_effect=self.fetch))
        self.enterContext(patch.object(updater, "execute", side_effect=self.execute))
        self.enterContext(patch.object(updater, "processes", side_effect=self.processes))
        self.enterContext(patch.object(updater.shutil, "which", return_value=str(self.home / "gh.exe")))
        if sys.platform != "darwin":
            self.enterContext(patch.object(updater, "mac_replace", side_effect=self.fake_swap))
        if "SystemRoot" not in os.environ:
            self.enterContext(patch.dict(os.environ, {"SystemRoot":str(self.home)}))

    def release(self, tag, data=None, source=False):
        self.tag = tag
        self.commit = sha(tag.encode())[:40]
        self.asset, self.bundle = updater.names(self.kind, self.target, tag, source)
        if data is None:
            data = (archive(tag, target=self.target) if self.kind == "desktop" and self.target in updater.MAC_CPU
                    else native_binary(self.target, f"spool {tag[1:]}\n".encode(), nsis=self.kind == "desktop"))
        self.files[self.asset] = data
        self.files[self.bundle] = json.dumps({"tag": tag, "commit": self.commit,
                                              "name": self.asset, "sha": sha(data)}).encode()

    def app(self, current="0.9.0"):
        return updater.Installer(self.home, self.kind, self.target, current)

    def api(self, path):
        self.calls.append(("api", path))
        if path == "":
            return {"id": updater.REPO_ID, "full_name": updater.REPO,
                    "private":False, "default_branch":"main"}
        if path == "/releases/latest":
            if self.tag is None:
                return None
            assets = [{"name":name, "digest":"sha256:" + sha(self.files[name]), "state":"uploaded",
                       "size":len(self.files[name])} for name in (self.asset, self.bundle)]
            return {"draft":False, "prerelease":False, "published_at":"2026-01-01T00:00:00Z",
                    "tag_name":self.tag, "assets":assets}
        if path == "/git/ref/tags/" + self.tag:
            return {"ref":"refs/tags/" + self.tag, "object":{"type":"commit","sha":self.commit}}
        self.fail("Unexpected network lookup")

    def fetch(self, url, limit, file):
        prefix = f"https://github.com/ashlrai/spool/releases/download/{self.tag}/"
        self.assertIn(url, (prefix + self.asset, prefix + self.bundle))
        data = self.files[url.split("/")[-1]]
        self.assertEqual(limit, len(data))
        return file.write(data)

    def execute(self, args, reason, **opts):
        self.calls.append(tuple(args))
        if args[0] == str(self.home / "gh.exe"):
            if args[1] == "--version":
                return 0, b"gh version 2.88.1 (2026-03-12)"
            self.assertEqual(args[1:3], ["attestation","verify"])
            self.assertIn("--deny-self-hosted-runners", args)
            bundle = json.loads(args[args.index("--bundle")+1].read_bytes())
            for flag, expected in [("--repo",updater.REPO),("--source-ref","refs/heads/main"),
                                   ("--source-digest",bundle["commit"]),("--signer-workflow",updater.WORKFLOW),
                                   ("--predicate-type",updater.PREDICATE),("--format","json")]:
                self.assertEqual(args[args.index(flag)+1], expected)
            name = "wrong" if self.bad_subject else bundle["name"]
            subject = {"name":name,"digest":{"sha256":bundle["sha"]}}
            body = {"statement":{"predicateType":updater.PREDICATE,"subject":[subject]}}
            return 0, json.dumps([{"verificationResult":body}]).encode()
        if args[0] == "/usr/bin/ditto":
            self.assertTrue(args[-1].is_relative_to(self.home))
            if sys.platform == "darwin":
                return self.run_command(args, reason, **opts)
            if args[1] == "-c":
                with zipfile.ZipFile(args[-1], "w") as package:
                    for file in args[-2].rglob("*"):
                        if file.is_file():
                            entry = zipfile.ZipInfo.from_file(file, file.relative_to(args[-2].parent))
                            # On Windows every file says that others may write it.
                            entry.external_attr &= ~(0o022 << 16)
                            package.writestr(entry, file.read_bytes())
                return 0, b""
            with zipfile.ZipFile(args[-2]) as app:
                # The real ditto preserves the executable bits included in
                # a local app's fingerprint. Python's ZipFile drops them.
                for member in app.infolist():
                    target = Path(app.extract(member, args[-1]))
                    if member.create_system == 3 and not member.is_dir():
                        target.chmod((member.external_attr >> 16) & 0o777)
            return 0, b""
        if args[0] in ("/usr/bin/codesign", "/usr/sbin/spctl"):
            signature = self.signature
            if self.installed and args[-1] == self.app().destination:
                signature = self.installed
            code = 1 if signature == "Invalid" else 3 if signature != "Valid" else 0
            if args[0].endswith("codesign") and signature == "Blocked":
                code = 0
            if code not in opts.get("codes", (0,)):
                raise updater.Stop(reason)
            return code, b""
        if isinstance(args[0], Path) and args[0].name == "powershell.exe":
            version = self.tag[1:] + ".0\n" if opts["extra"]["SPOOL_VERIFY_APP"] == "1" else ""
            return 0, (self.signature + "\n" + version).encode()
        if args[1:] == ["--version"]:
            self.assertTrue(args[0].is_relative_to(self.home))
            return 0, args[0].read_bytes()[96:]
        self.fail("Unexpected subprocess")

    @staticmethod
    def fake_swap(source, destination, swap):
        if not swap:
            source.rename(destination)
            return
        temp = source.with_name("old")
        destination.rename(temp)
        source.rename(destination)
        temp.rename(source)

    def processes(self):
        yield Path("/sbin/launchd")
        if self.busy:
            yield self.home / "Applications/Spool.app/Contents/MacOS/spool-desktop"

    def install(self, tag):
        self.release(tag)
        self.assertEqual(self.app().run("stage", tag)["status"], "staged")
        result = self.app().run("install", tag)
        self.assertEqual(result["status"], "installed")
        self.assertTrue(result["managed"] and result["verified"])
        return result

    def test_no_release_and_unsupported_hosts_leave_no_files(self):
        self.tag = None
        self.assertEqual(self.app().run("check", None)["status"], "no_release")
        self.assertEqual(self.app().run("stage", None)["status"], "no_release")
        self.target = None
        self.calls.clear()
        self.assertEqual(self.app().run("stage", None)["status"], "unsupported")
        self.assertFalse(self.calls)
        self.assertEqual(list(self.home.iterdir()), [])

    def test_linux_cli_accepts_supported_cpu_but_desktop_requires_glibc(self):
        with patch.object(updater.platform, "system", return_value="Linux"):
            for machine, expected in (("x86_64", updater.LINUX), ("AMD64", updater.LINUX),
                                      ("aarch64", updater.LINUX_ARM), ("arm64", updater.LINUX_ARM),
                                      ("armv7l", None), ("i686", None), ("", None)):
                with self.subTest(machine=machine), patch.object(updater.platform, "machine", return_value=machine):
                    for libc in ("glibc", "musl", ""):
                        with patch.object(updater.platform, "libc_ver", return_value=(libc, "")):
                            self.assertEqual(updater.host(), expected)
                            self.assertEqual(updater.host("desktop"), expected if libc == "glibc" else None)

    def test_mac_reports_native_host_under_rosetta_and_fails_closed_on_unknowns(self):
        def query(name, result, size, _, __):
            self.assertEqual(name, b"sysctl.proc_translated")
            ctypes.cast(result, ctypes.POINTER(ctypes.c_int))[0] = flag
            return -1 if error else 0

        with patch.object(updater.platform, "system", return_value="Darwin"), \
             patch.object(updater.platform, "machine", return_value="x86_64") as machine, \
             patch.object(ctypes, "CDLL") as lib:
            lib.return_value.sysctlbyname.side_effect = query
            for flag, error, expected in [(1, 0, updater.MAC), (0, 0, updater.MAC_INTEL),
                                          (0, errno.ENOENT, updater.MAC_INTEL), (0, errno.EPERM, None),
                                          (2, 0, None)]:
                with self.subTest(flag=flag, errno=error), patch.object(ctypes, "get_errno", return_value=error):
                    self.assertEqual(updater.host(), expected)
            machine.return_value = "arm64"
            lib.reset_mock()
            self.assertEqual(updater.host(), updater.MAC)
            lib.assert_not_called()

    def test_windows_prefers_native_machine_over_emulated_or_missing_python_arch(self):
        def query(handle, process, native):
            ctypes.cast(process, ctypes.POINTER(ctypes.c_ushort))[0] = 0x8664
            ctypes.cast(native, ctypes.POINTER(ctypes.c_ushort))[0] = cpu
            return ok

        with patch.object(updater.platform, "system", return_value="Windows"), \
             patch.object(updater.platform, "machine", return_value="AMD64") as machine, \
             patch.object(ctypes, "WinDLL", create=True) as lib:
            lib.return_value.IsWow64Process2.side_effect = query
            for cpu, ok, expected in [(0xAA64, 1, updater.WIN_ARM), (0x8664, 1, updater.WIN),
                                      (0x014C, 1, None), (0xAA64, 0, None)]:
                with self.subTest(cpu=cpu, ok=ok):
                    self.assertEqual(updater.host(), expected)
            machine.return_value = ""
            cpu, ok = 0xAA64, 1
            self.assertEqual(updater.host(), updater.WIN_ARM)

    def test_each_cli_uses_the_exact_asset_and_stable_filename(self):
        targets = ((updater.MAC, "aarch64-apple-darwin", ".app.zip"),
                   (updater.MAC_INTEL, "x86_64-apple-darwin", ".app.zip"),
                   (updater.LINUX, "x86_64-unknown-linux-gnu", ".deb"),
                   (updater.LINUX_ARM, "aarch64-unknown-linux-gnu", ".deb"),
                   (updater.WIN, "x86_64-pc-windows-msvc", "-setup.exe"),
                   (updater.WIN_ARM, "aarch64-pc-windows-msvc", "-setup.exe"))
        root = self.home
        for target, triple, desktop in targets:
            with self.subTest(target=target):
                self.home = root / triple
                self.home.mkdir()
                self.target = target
                suffix = ".exe" if desktop == "-setup.exe" else ""
                self.assertEqual(updater.names("desktop", target, self.tag),
                                 (f"Spool-v1.0.0-{triple}{desktop}", "spool-v1.0.0.intoto.jsonl"))
                with patch.object(updater.shutil, "which", return_value=str(self.home / "gh.exe")):
                    result = self.install("v1.0.0")
                    self.assertEqual(result["asset"], f"spool-v1.0.0-{triple}{suffix}")
                    self.assertEqual(Path(result["path"]).name, "spool" + suffix)
                    self.assertEqual(result["target"], triple)
                    self.assertEqual(result["signature"], "developer_id" if target in updater.MAC_CPU else None)

    def test_wrong_machine_or_truncated_cli_never_runs(self):
        for pair in ((updater.MAC_INTEL, updater.MAC), (updater.LINUX_ARM, updater.LINUX),
                     (updater.WIN_ARM, updater.WIN)):
            for target, other in (pair, pair[::-1]):
                with self.subTest(target=target):
                    self.target = target
                    for data in (native_binary(other, b"spool 1.0.0\n"), b"spool 1.0.0\n"):
                        self.release("v1.0.0", data)
                        with self.assertRaisesRegex(updater.Stop, "invalid_executable"):
                            self.app().run("stage", None)
                    self.assertFalse(self.app().record.exists())
        self.assertFalse(any(c[1:] == ("--version",) and isinstance(c[0], Path) for c in self.calls))

    def test_cross_architecture_receipt_is_never_reused(self):
        first = self.install("v1.0.0")
        snapshot = self.app().record.read_bytes()
        self.target = updater.LINUX_ARM
        self.calls.clear()
        with self.assertRaisesRegex(updater.Stop, "other_computer"):
            self.app().run("stage", None)
        self.assertFalse(self.calls)
        self.assertEqual(self.app().record.read_bytes(), snapshot)
        self.assertEqual(updater.digest(Path(first["path"])), first["installed_sha256"])

    def test_only_a_well_formed_foreign_receipt_reports_other_computer(self):
        self.install("v1.0.0")
        app = self.app()
        record = json.loads(app.record.read_bytes())
        record["target"] = updater.LINUX_ARM
        app.record.write_text(json.dumps(record), encoding="utf-8")
        snapshot = app.record.read_bytes()
        self.calls.clear()
        with self.assertRaisesRegex(updater.Stop, "other_computer"):
            app.run("status", None)
        self.assertFalse(self.calls)
        self.assertEqual(app.record.read_bytes(), snapshot)
        record["installed"]["slot"] = "not-a-slot"
        app.record.write_text(json.dumps(record), encoding="utf-8")
        with self.assertRaisesRegex(updater.Stop, "invalid_state"):
            self.app().run("status", None)

    def test_malformed_state_records_report_invalid_state(self):
        self.install("v1.0.0")
        app = self.app()
        valid = json.loads(app.record.read_bytes())
        missing = json.loads(json.dumps(valid))
        del missing["installed"]["slot"]
        wrong_type = json.loads(json.dumps(valid))
        wrong_type["installed"]["asset"] = 123
        bad_pending = {**valid, "pending": {}}
        for broken in ([], {**valid, "installed": []}, missing, wrong_type, bad_pending):
            with self.subTest(broken=broken):
                app.record.write_text(json.dumps(broken), encoding="utf-8")
                with self.assertRaisesRegex(updater.Stop, "invalid_state"):
                    self.app().run("status", None)

    def test_standalone_and_embedded_status_match_with_no_writes(self):
        module = Path(updater.__file__).resolve()
        code = module.with_name("source_build.py").read_bytes() + b"\n" + module.read_bytes()
        env = {k: os.environ[k] for k in ("PATH", "SystemRoot", "WINDIR") if k in os.environ}
        env.update(HOME=str(self.home), USERPROFILE=str(self.home))
        def status(script, data=None):
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-O", script, "status", "--kind", "cli", "--current", "1.2.3"],
                input=data, capture_output=True, check=True, env=env, cwd=self.home, timeout=30,
            )
            return json.loads(result.stdout)
        direct = status(module)
        self.assertEqual(direct, status("-", code))
        self.assertEqual(direct["target"], updater.host())
        self.assertEqual(direct["status"], "ready" if direct["target"] else "unsupported")
        self.assertFalse((self.home / ".local").exists())

    def test_windows_flush_uses_write_access_without_replacing_the_file(self):
        asset = self.home / "staged"
        asset.write_bytes(b"previously validated")
        opened = []
        original = Path.open
        def observe(path, mode):
            opened.append(mode)
            return original(path, mode)
        with patch.object(Path, "open", observe), patch.object(updater.os, "name", "nt"):
            updater.sync_file(asset)
        self.assertEqual(opened, ["r+b"])
        self.assertEqual(asset.read_bytes(), b"previously validated")
        with patch.object(updater.os, "fsync", side_effect=OSError("flush failed")):
            with self.assertRaisesRegex(OSError, "flush failed"):
                updater.sync_file(asset)

    def test_digest_reads_large_files_in_multi_mebibyte_chunks(self):
        asset = self.home / "large-file"
        asset.write_bytes(b"x" * (4 * updater.MIB) + b"y")
        expected = sha(asset.read_bytes())
        sizes = []
        original = Path.open

        class Reader:
            def __init__(self, stream):
                self.stream = stream

            def __enter__(self):
                return self

            def __exit__(self, *args):
                self.stream.close()
                return False

            def read(self, size=-1):
                sizes.append(size)
                return self.stream.read(size)

        def observe(path, mode):
            stream = original(path, mode)
            if path == asset and mode == "rb":
                return Reader(stream)
            return stream

        with patch.object(Path, "open", observe):
            self.assertEqual(updater.digest(asset), expected)
        self.assertEqual(len(sizes), 3)

    def test_adopt_standalone_then_upgrade_and_restore_local_identity(self):
        running = self.home / "local-engine"
        running.write_bytes(native_binary(self.target, b"spool 0.9.0\n"))
        running.chmod(0o700)
        identity = dict(running=str(running), checksum=updater.digest(running))
        registered = self.app().run("adopt", None, **identity)
        self.assertEqual(registered["status"], "adopted")
        self.assertTrue(registered["adopted"] and registered["managed"])
        self.assertFalse(registered["verified"] or registered["source"] or registered["sha"])
        self.assertEqual(registered["local_sha256"], identity["checksum"])
        self.assertEqual(Path(registered["path"]).read_bytes(), running.read_bytes())
        self.assertFalse(any(c[0] == "api" for c in self.calls))
        with self.assertRaisesRegex(updater.Stop, "already_managed"):
            self.app().run("adopt", None, **identity)
        updated = self.install("v1.0.0")
        self.assertEqual(updated["previous"], "0.9.0")
        self.assertFalse(updated["adopted"])
        back = self.app().run("rollback", None)
        self.assertTrue(back["adopted"] and back["managed"])
        self.assertFalse(back["verified"])
        self.assertEqual(back["local_sha256"], identity["checksum"])

    def test_adopting_an_existing_cli_hashes_its_backup_once(self):
        app = self.app(self.tag[1:])
        path = app.destination
        path.parent.mkdir(parents=True)
        path.write_bytes(self.files[self.asset])
        path.chmod(0o700)
        identity = dict(running=str(path), checksum=updater.digest(path))
        with patch.object(updater.shutil, "copyfile", side_effect=lambda src, dst: dst.write_bytes(b"changed")):
            with self.assertRaisesRegex(updater.Stop, "digest_mismatch"):
                app.run("adopt", None, **identity)
        with patch.object(updater, "digest", wraps=updater.digest) as hashed:
            app.run("adopt", None, **identity)
        row = json.loads(app.record.read_bytes())["installed"]
        backup = app.paths(row)[0]
        self.assertEqual(sum(call.args[0] == backup for call in hashed.call_args_list), 1)
        self.assertEqual(row["asset"], identity["checksum"])
        self.assertEqual(backup.read_bytes(), self.files[self.asset])

    def test_adopt_refuses_a_cli_changed_after_its_first_check(self):
        app = self.app()
        identity = self.developer_build(app.current)
        path = app.destination
        path.parent.mkdir(parents=True)
        path.write_bytes(Path(identity["running"]).read_bytes())
        path.chmod(0o700)
        digest = updater.digest

        def changed(file):
            result = digest(file)
            if file == path and result == identity["checksum"]:
                path.write_bytes(b"operator data")
            return result

        with patch.object(updater, "digest", side_effect=changed):
            with self.assertRaisesRegex(updater.Stop, "destination_changed"):
                app.run("adopt", None, **identity)
        self.assertEqual(path.read_bytes(), b"operator data")
        self.assertFalse(app.record.exists())

    def test_adopt_drops_a_staged_release_that_is_not_newer(self):
        staged = self.app().run("stage", self.tag)
        adopted = self.app("1.0.0").run("adopt", None, **self.developer_build("1.0.0"))
        self.assertIsNone(adopted["staged"])
        self.assertFalse(Path(staged["path"]).parent.exists())
        status = self.app("1.0.0").run("status", None)
        self.assertEqual((status["tag"], status["path"]), ("v1.0.0", adopted["path"]))
        self.kind, self.target = "desktop", updater.MAC
        self.release("v1.0.0")
        staged = self.app().run("stage", self.tag)
        build = self.developer_build("1.1.0", in_place=True)
        adopted = self.app("1.1.0").run("adopt", None, **build)
        self.assertIsNone(adopted["staged"])
        self.assertFalse(Path(staged["path"]).parent.exists())
        status = self.app("1.1.0").run("status", None)
        self.assertEqual((status["tag"], status["path"]), ("v1.1.0", adopted["path"]))

    def test_adoption_requires_the_current_bytes_and_never_replaces_another_file(self):
        running = self.home / "local-engine"
        running.write_bytes(native_binary(self.target, b"spool 0.9.0\n"))
        running.chmod(0o700)
        target = self.app().destination
        with self.assertRaisesRegex(updater.Stop, "missing_executable_identity"):
            self.app().run("adopt", None)
        with self.assertRaises(TypeError):
            self.app().run("adopt", None, running=str(running), checksum=b"0" * 64)
        with self.assertRaisesRegex(updater.Stop, "identity_mismatch"):
            self.app().run("adopt", None, running=str(running), checksum="0" * 64)
        self.assertFalse(self.calls)
        target.parent.mkdir(exist_ok=True)
        target.write_bytes(b"operator data")
        with self.assertRaisesRegex(updater.Stop, "destination_changed"):
            self.app().run("adopt", None, running=str(running), checksum=updater.digest(running))
        self.assertEqual(target.read_bytes(), b"operator data")
        target.write_bytes(running.read_bytes())
        target.chmod(0o700)
        before = target.stat()
        registered = self.app().run("adopt", None, running=str(target), checksum=updater.digest(target))
        self.assertTrue(registered["adopted"])
        self.assertEqual(target.stat().st_ino, before.st_ino)

    def test_only_an_existing_integrity_checked_mac_app_and_its_own_engine_can_be_adopted(self):
        self.kind, self.target = "desktop", updater.MAC
        app = self.app().destination
        with zipfile.ZipFile(io.BytesIO(archive("v0.9.0"))) as package:
            package.extractall(app.parent)
        engine = app / "Contents/MacOS/spool"
        engine.chmod(0o700)
        identity = dict(running=str(engine), checksum=updater.digest(engine))
        with self.assertRaisesRegex(updater.Stop, "identity_mismatch"):
            self.app().run("adopt", None, **identity, desktop_checksum="0" * 64)
        identity["desktop_checksum"] = updater.digest(engine.with_name("spool-desktop"))
        self.signature = "Invalid"
        with self.assertRaisesRegex(updater.Stop, "invalid_os_signature"):
            self.app().run("adopt", None, **identity)
        self.signature = "Valid"
        before = updater.fingerprint(app)
        result = self.app().run("adopt", None, **identity)
        self.assertFalse(result["verified"])
        self.assertTrue(result["adopted"] and result["managed"])
        receipt = json.loads(self.app().record.read_bytes())["installed"]
        self.assertEqual(receipt["engine_sha256"], identity["checksum"])
        self.assertEqual(receipt["desktop_sha256"], identity["desktop_checksum"])
        self.assertEqual(updater.fingerprint(app), before)
        self.install("v1.0.0")
        self.assertEqual(self.app().run("rollback", None)["installed"], "0.9.0")
        self.assertEqual(updater.fingerprint(app), before)

    def developer_build(self, version, *, in_place=False):
        folder = self.home / "builds" / version
        folder.mkdir(parents=True, exist_ok=True)
        if self.kind == "desktop":
            source = self.app().destination if in_place else folder / "Spool.app"
            with zipfile.ZipFile(io.BytesIO(archive("v" + version, target=self.target))) as package:
                package.extractall(source.parent)
            binary = source / "Contents/MacOS/spool"
            sibling = binary.with_name("spool-desktop")
            sibling.chmod(0o700)
            extra = {"desktop_checksum": updater.digest(sibling)}
        else:
            binary = folder / self.app().destination.name
            binary.write_bytes(native_binary(self.target, f"spool {version}\n".encode()))
            extra = {}
        binary.chmod(0o700)
        return dict(running=str(binary), checksum=updater.digest(binary), **extra)

    def developer_pair(self, kind):
        self.kind, self.target = kind, updater.MAC if kind == "desktop" else updater.LINUX
        old = self.developer_build("0.9.0", in_place=True)
        self.app().run("adopt", None, **old)
        status = self.app().run("status", None)
        self.assertTrue(status["installed_adopted"] and status["managed"])
        self.assertFalse(status["verified"] or status["installed_sha"])
        expected = status["installed_sha256"]
        self.assertEqual(expected, updater.fingerprint(self.app().destination))
        return dict(expect_installed=expected, **self.developer_build("0.10.0"))

    def test_replace_local_keeps_each_prior_adopted_package_rollback_ready(self):
        for kind in ("cli", "desktop"):
            with self.subTest(kind=kind):
                identity = self.developer_pair(kind)
                app = self.app("0.10.0")
                old = json.loads(app.record.read_bytes())["installed"]
                backup = app.paths(old)[0]
                result = app.run("replace-local", None, **identity)
                self.assertEqual(result["status"], "adopted")
                self.assertTrue(result["adopted"] and result["installed_adopted"] and result["managed"])
                self.assertFalse(result["verified"] or result["source"] or result["sha"])
                self.assertEqual((result["installed"],result["previous"]), ("0.10.0","0.9.0"))
                self.assertIsNone(result["staged"])
                self.assertEqual(app.state["previous"], old)
                self.assertEqual(updater.digest(backup), old["asset"])
                self.assertEqual(result["installed_sha256"], updater.fingerprint(app.destination))
                self.assertNotEqual(result["installed_sha256"], identity["expect_installed"])
                self.assertEqual(updater.digest(Path(identity["running"])), identity["checksum"])
                if kind == "desktop":
                    self.assertEqual(app.state["installed"]["engine_sha256"], identity["checksum"])
                    self.assertEqual(app.state["installed"]["desktop_sha256"], identity["desktop_checksum"])
                    self.assertNotEqual(result["installed_sha256"], result["local_sha256"])
                else:
                    self.assertEqual(result["installed_sha256"], identity["checksum"])
                restored = self.app("0.10.0").run("rollback", None)
                self.assertEqual(restored["status"], "rolled_back")
                self.assertFalse(restored["verified"])
                self.assertEqual(restored["installed_sha256"], identity["expect_installed"])
                self.assertEqual(json.loads(app.record.read_bytes())["installed"], old)
                self.assertEqual(updater.fingerprint(app.destination), old["payload"])
        self.assertFalse(any(c[0] in ("api", "/usr/sbin/spctl", str(self.home / "gh.exe")) for c in self.calls))

    def test_replace_local_requires_an_adopted_installation_and_exact_pin(self):
        candidate = self.developer_build("0.10.0")
        app = self.app("0.10.0")
        for bad in [None, "", "a" * 63, "F" * 64, "/" * 64]:
            with self.assertRaisesRegex(updater.Stop, "invalid_arguments"):
                app.run("replace-local", None, expect_installed=bad, **candidate)
        with self.assertRaisesRegex(updater.Stop, "not_adopted"):
            app.run("replace-local", None, expect_installed="f" * 64, **candidate)
        self.assertFalse(app.base.exists())
        identity = self.developer_pair("cli")
        before = app.record.read_bytes()
        self.calls.clear()
        for version in ("0.9.0", "0.8.1"):
            with self.assertRaisesRegex(updater.Stop, "version_not_newer"):
                self.app(version).run("replace-local", None, **identity)
        with self.assertRaisesRegex(updater.Stop, "destination_changed"):
            app.run("replace-local", None, **dict(identity, expect_installed="0" * 64))
        for action in ("adopt", "check", "install", "stage", "status", "recover", "rollback"):
            with self.assertRaisesRegex(updater.Stop, "invalid_arguments"):
                app.run(action, None, expect_installed=identity["expect_installed"])
        with self.assertRaisesRegex(updater.Stop, "invalid_arguments"):
            app.run("replace-local", "v0.10.0", **identity)
        with self.assertRaisesRegex(updater.Stop, "invalid_arguments"):
            app.run("replace-local", None, source=True, **identity)
        with self.assertRaisesRegex(updater.Stop, "already_managed"):
            app.run("adopt", None, **candidate)
        self.assertEqual(app.record.read_bytes(), before)
        self.assertFalse(self.calls)

    def test_replace_local_rejects_a_public_release_and_an_attested_source_build(self):
        for kind in ("cli", "desktop"):
            if kind == "cli":
                self.install("v1.0.0")
            else:
                self.local_build("v1.0.0")
                self.app().run("install", "v1.0.0", source=True)
            app = self.app("2.0.0")
            status = app.run("status", None)
            self.assertFalse(status["installed_adopted"])
            self.assertTrue(status["managed"])
            previous = app.record.read_bytes()
            self.calls.clear()
            with self.assertRaisesRegex(updater.Stop, "not_adopted"):
                app.run("replace-local", None, expect_installed=status["installed_sha256"],
                        **self.developer_build("2.0.0"))
            self.assertEqual(app.record.read_bytes(), previous)
            self.assertFalse(self.calls)

    def test_replace_local_rejects_staged_releases_unsupported_hosts_and_untrusted_paths(self):
        for kind, target in (("cli", None), ("desktop", updater.WIN), ("desktop", updater.LINUX)):
            self.kind, self.target = kind, target
            with self.assertRaisesRegex(updater.Stop, "unsupported_platform"):
                self.app().run("replace-local", None, expect_installed="f"*64)
        self.assertFalse(self.calls)
        identity = self.developer_pair("cli")
        app = self.app("0.10.0")
        for path in ("relative/spool", str(app.destination)):
            with self.assertRaisesRegex(updater.Stop, "identity_mismatch"):
                app.run("replace-local", None, **dict(identity, running=path))
        with self.assertRaisesRegex(updater.Stop, "identity_mismatch"):
            app.run("replace-local", None, **dict(identity, checksum="f"*64))
        with self.assertRaisesRegex(updater.Stop, "version_mismatch"):
            self.app("1.0.0").run("replace-local", None, **identity)
        self.app().run("stage", self.tag)
        before = app.record.read_bytes()
        self.calls.clear()
        with self.assertRaisesRegex(updater.Stop, "update_staged"):
            app.run("replace-local", None, **identity)
        self.assertFalse(self.calls)
        self.assertEqual(app.record.read_bytes(), before)
        self.assertTrue(self.app().run("status", None)["installed_adopted"])

    def test_replace_local_is_not_blocked_by_an_older_staged_release(self):
        identity = self.developer_pair("cli")
        staged = self.app().run("stage", self.tag)
        newer = dict(expect_installed=identity["expect_installed"], **self.developer_build("1.1.0"))
        with self.assertRaisesRegex(updater.Stop, "version_not_newer"):
            self.app("1.1.0").run("install", self.tag)
        result = self.app("1.1.0").run("replace-local", None, **newer)
        self.assertEqual(result["status"], "adopted")
        self.assertEqual((result["installed"], result["previous"]), ("1.1.0", "0.9.0"))
        self.assertIsNone(result["staged"])
        status = self.app("1.1.0").run("status", None)
        self.assertEqual((status["tag"], status["path"]), ("v1.1.0", result["path"]))
        self.assertFalse(Path(staged["path"]).parent.exists())
        self.assertEqual(self.install("v1.2.0")["previous"], "1.1.0")
        self.assertFalse(Path(staged["path"]).exists())

    def test_replace_local_refuses_a_changed_destination_or_broken_rollback_cache(self):
        for kind in ("cli", "desktop"):
            with self.subTest(kind=kind):
                identity = self.developer_pair(kind)
                app = self.app("0.10.0")
                before = app.record.read_bytes()
                old = json.loads(before)["installed"]
                backup = app.paths(old)[0]
                saved = backup.read_bytes()
                backup.write_bytes(b"changed")
                with self.assertRaisesRegex(updater.Stop, "digest_mismatch"):
                    app.run("replace-local", None, **identity)
                self.assertEqual(updater.fingerprint(app.destination), old["payload"])
                backup.write_bytes(saved)
                changed = app.destination if kind == "cli" else app.destination / "Contents/MacOS/spool-desktop"
                changed.write_bytes(b"other installation")
                with self.assertRaisesRegex(updater.Stop, "destination_changed"):
                    app.run("replace-local", None, **identity)
                self.assertEqual(app.record.read_bytes(), before)
                self.assertEqual(changed.read_bytes(), b"other installation")
                self.assertIsNone(self.app().run("status", None)["installed_sha256"])

    def test_replace_local_desktop_requires_its_own_closed_signed_pair(self):
        identity = self.developer_pair("desktop")
        app = self.app("0.10.0")
        engine = Path(identity["running"])
        before = app.record.read_bytes()
        for pin in (None, "0"*64):
            with self.assertRaisesRegex(updater.Stop, "identity_mismatch"):
                app.run("replace-local", None, **dict(identity, desktop_checksum=pin))
        other = engine.parents[2].with_name("Other.app")
        engine.parents[2].rename(other)
        with self.assertRaisesRegex(updater.Stop, "identity_mismatch"):
            app.run("replace-local", None, **dict(identity, running=str(other / "Contents/MacOS/spool")))
        other.rename(engine.parents[2])
        self.signature = "Invalid"
        with self.assertRaisesRegex(updater.Stop, "invalid_os_signature"):
            app.run("replace-local", None, **identity)
        self.signature = "Valid"
        for checks in ([True], [False, True], [False, False, True]):
            with patch.object(updater, "in_use", side_effect=checks):
                with self.assertRaisesRegex(updater.Stop, "desktop_running"):
                    app.run("replace-local", None, **identity)
            self.assertEqual(app.record.read_bytes(), before)
            self.assertEqual(updater.fingerprint(app.destination), identity["expect_installed"])
        info = engine.parents[1] / "Info.plist"
        data = plistlib.loads(info.read_bytes())
        data["CFBundleIdentifier"] = "example.other"
        info.write_bytes(plistlib.dumps(data))
        with self.assertRaisesRegex(updater.Stop, "invalid_app"):
            app.run("replace-local", None, **identity)

    @unittest.skipIf(os.name == "nt", "POSIX ownership, mode and symlink checks")
    def test_replace_local_requires_safe_owned_binaries_and_rejects_links(self):
        identity = self.developer_pair("desktop")
        app = self.app("0.10.0")
        binary = Path(identity["running"])
        alias = self.home / "alias"
        alias.symlink_to(binary)
        with self.assertRaisesRegex(updater.Stop, "identity_mismatch"):
            app.run("replace-local", None, **dict(identity, running=str(alias)))
        for target in (binary, binary.with_name("spool-desktop"), binary.parent):
            original = target.stat().st_mode
            target.chmod(0o777)
            with self.assertRaisesRegex(updater.Stop, "unsafe_file"):
                app.run("replace-local", None, **identity)
            target.chmod(original)
        with patch.object(updater.os, "getuid", return_value=os.getuid()+1):
            with self.assertRaisesRegex(updater.Stop, "unsafe_file"):
                app.run("replace-local", None, **identity)
        sibling = binary.with_name("spool-desktop")
        sibling.rename(self.home / "moved")
        sibling.symlink_to(self.home / "moved")
        with self.assertRaisesRegex(updater.Stop, "unsafe_file"):
            app.run("replace-local", None, **identity)
        self.assertEqual(updater.fingerprint(app.destination), identity["expect_installed"])

    def test_replace_local_detects_changed_source_and_candidate_before_the_swap(self):
        for kind, change in (("cli", "candidate"), ("desktop", "source")):
            with self.subTest(kind=kind):
                identity = self.developer_pair(kind)
                app = self.app("0.10.0")
                before = app.record.read_bytes()
                save = app.save
                def change_after_journal(**updates):
                    save(**updates)
                    if updates.get("pending"):
                        if change == "candidate":
                            target = app.transaction(updates["pending"]["slot"]) / app.destination.name
                        else:
                            target = Path(identity["running"]).with_name("spool-desktop")
                        target.write_bytes(b"modified")
                reason = "identity_mismatch" if change == "source" else "destination_changed"
                with patch.object(app, "save", side_effect=change_after_journal):
                    with self.assertRaisesRegex(updater.Stop, reason):
                        app.run("replace-local", None, **identity)
                self.assertEqual(app.record.read_bytes(), before)
                self.assertEqual(updater.fingerprint(app.destination), identity["expect_installed"])

    def test_replace_local_restores_after_probe_failure_and_recovers_after_interruption(self):
        for kind in ("cli", "desktop"):
            with self.subTest(kind=kind):
                identity = self.developer_pair(kind)
                first = self.app("0.10.0").run("replace-local", None, **identity)
                new = dict(expect_installed=first["installed_sha256"], **self.developer_build("0.11.0"))
                app = self.app("0.11.0")
                before = app.record.read_bytes()
                old_cache = set(app.base.glob("cache-*"))
                real = updater.probe
                def fault(path, *args, **kwargs):
                    if path == app.destination:
                        raise failure
                    real(path, *args, **kwargs)
                for failure in [updater.Stop("bad_final_probe"), PowerLoss()]:
                    with patch.object(updater, "probe", side_effect=fault), self.assertRaises(type(failure)):
                        self.app("0.11.0").run("replace-local", None, **new)
                    if isinstance(failure, PowerLoss):
                        self.assertTrue(self.app().run("status", None)["pending"])
                        with self.assertRaisesRegex(updater.Stop, "recovery_required"):
                            app.run("replace-local", None, **new)
                        recovery = self.app().run("recover", None)
                        self.assertEqual(recovery["status"], "recovered")
                        self.assertFalse(recovery["verified"])
                    self.assertEqual(app.record.read_bytes(), before)
                    self.assertEqual(set(app.base.glob("cache-*")), old_cache)
                    self.assertEqual(updater.fingerprint(app.destination), first["installed_sha256"])
                self.assertEqual(self.app().run("rollback", None)["installed_sha256"],
                                 identity["expect_installed"])

    def test_replace_local_standalone_python_cannot_supply_a_path_for_the_running_cli(self):
        args = ["install.py", "replace-local", "--kind", "cli", "--current", "1.0.0",
                "--expect-installed", "0"*64, "--running-cli", str(self.home / "arbitrary"),
                "--running-sha256", "a"*64]
        with patch.object(sys, "argv", args), patch.object(Path, "home", return_value=self.home):
            self.assertEqual(updater.main()["reason"], "use_running_spool")
        self.assertFalse(self.calls)
        self.assertFalse(self.app().base.exists())

    def test_replace_local_will_not_run_an_unexpected_post_swap_executable(self):
        identity = self.developer_pair("cli")
        app = self.app("0.10.0")
        original = updater.os.replace

        def changed(source, destination):
            original(source, destination)
            if destination == app.destination:
                destination.write_bytes(b"unrecognized")

        self.calls.clear()
        with patch.object(updater.os, "replace", side_effect=changed):
            with self.assertRaisesRegex(updater.Stop, "recovery_conflict"):
                app.run("replace-local", None, **identity)
        self.assertFalse(any(call[0] == app.destination for call in self.calls))
        self.assertEqual(app.destination.read_bytes(), b"unrecognized")
        self.assertTrue(self.app().run("status", None)["pending"])

    def local_build(self, tag):
        self.kind, self.target = "desktop", updater.MAC
        self.release(tag, b"source bytes for " + tag.encode(), source=True)
        def build(home, source, row, destination):
            self.assertEqual(home, self.home)
            self.assertEqual(row["sha"], self.commit)
            self.assertEqual(source.name, f"Spool-{tag}-source.tar.gz")
            self.assertEqual(row["asset"], updater.digest(source))
            destination.write_bytes(archive(tag))
            return updater.digest(destination)
        with patch.object(updater.SourceBuild, "build", side_effect=build):
            result = self.app().run("build", tag)
        self.assertEqual(result["status"], "staged")
        self.assertTrue(result["source"] and result["verified"])
        self.assertFalse(result["adopted"])
        self.assertEqual(result["source_sha256"], sha(self.files[self.asset]))
        self.assertEqual(result["local_sha256"], updater.digest(Path(result["path"])))
        return result

    def test_install_reports_the_staged_source_mode_on_mismatch(self):
        staged = self.local_build("v1.0.0")
        args = ["install.py", "install", "--kind", self.kind, "--current", "0.9.0", "--tag", self.tag]
        updater.fetch.reset_mock()
        with patch.object(sys, "argv", args), patch.object(Path, "home", return_value=self.home), \
             patch.object(updater, "host", return_value=self.target):
            reply = updater.main()
            self.assertEqual((reply["status"], reply["reason"], reply["tag"], reply["source"]),
                             ("error", "source_mode_mismatch", self.tag, True))
            self.assertFalse(reply["verified"])
            self.assertFalse(self.app().destination.exists())
            args.append("--source")
            installed = updater.main()
        self.assertEqual(installed["status"], "installed")
        self.assertEqual(installed["local_sha256"], staged["local_sha256"])
        updater.fetch.assert_not_called()

    def test_local_source_is_explicit_and_rollback_binds_the_prior_product(self):
        first = self.local_build("v1.0.0")
        self.assertFalse(self.app().destination.exists())
        with self.assertRaisesRegex(updater.Stop, "source_mode_mismatch"):
            self.app().run("install", self.tag)
        done = self.app().run("install", self.tag, source=True)
        self.assertEqual(done["status"], "installed")
        paired = json.loads(self.app().record.read_bytes())["installed"]
        for field, name in [("engine_sha256", "spool"), ("desktop_sha256", "spool-desktop")]:
            self.assertEqual(paired[field], updater.digest(self.app().destination / "Contents/MacOS" / name))
        self.assertEqual(done["local_sha256"], first["local_sha256"])
        self.release("v1.1.0")
        self.app().run("stage", self.tag)
        with self.assertRaisesRegex(updater.Stop, "source_mode_mismatch"):
            self.app().run("install", self.tag, source=True)
        updated = self.app().run("install", self.tag)
        self.assertFalse(updated["source"])
        restored = self.app().run("rollback", None)
        for key in ["source", "source_sha256", "local_sha256"]:
            self.assertEqual(restored[key], first[key])

    def test_build_requires_supported_host_and_explicit_release_tag(self):
        with self.assertRaisesRegex(updater.Stop, "invalid_arguments"):
            self.app().run("build", "v1.0.0")
        self.kind = "desktop"
        for target in set(updater.DESKTOP) - {updater.MAC}:
            with self.subTest(target=target):
                self.target = target
                self.assertEqual(self.app().run("build", "v1.0.0")["status"], "unsupported")
                self.assertEqual(self.app().run("install", "v1.0.0", source=True)["status"], "unsupported")
        self.target = updater.MAC
        with self.assertRaisesRegex(updater.Stop, "tag_required"):
            self.app().run("build", None)
        self.assertFalse(self.calls)
        self.assertFalse(list(self.home.iterdir()))

    def test_source_build_rejects_a_changed_local_archive_or_attested_source(self):
        report = self.local_build("v1.0.0")
        local = Path(report["path"])
        for file in (local, local.parent / report["asset"]):
            before = file.read_bytes()
            file.write_bytes(before + b"changed")
            with self.assertRaisesRegex(updater.Stop, "digest_mismatch"):
                self.app().run("install", self.tag, source=True)
            file.write_bytes(before)
        self.signature = "Invalid"
        with self.assertRaisesRegex(updater.Stop, "invalid_os_signature"):
            self.app().run("install", self.tag, source=True)
        self.assertFalse(self.app().destination.exists())

    def test_bad_source_or_missing_cache_retains_the_last_staged_package(self):
        report = self.local_build("v1.0.0")
        self.release("v1.1.0", b"fixture", source=True)
        with patch.object(updater.SourceBuild, "build",
                          side_effect=updater.SourceError("offline_npm_cache_required")) as builder:
            self.bad_subject = True
            with self.assertRaisesRegex(updater.Stop, "subject_mismatch"):
                self.app().run("build", self.tag)
            builder.assert_not_called()
            self.bad_subject = False
            with self.assertRaisesRegex(updater.SourceError, "offline_npm_cache_required"):
                self.app().run("build", self.tag)
        state = self.app().run("status", None)
        self.assertEqual(state["path"], report["path"])
        self.assertTrue(Path(state["path"]).exists())
        self.assertFalse(self.app().destination.exists())

    def test_pin_stable_tag_and_refuse_downgrades(self):
        self.assertEqual(self.app().run("check", None)["status"], "available")
        self.assertEqual(self.app("2.0.0").run("check", None)["status"], "current")
        with self.assertRaisesRegex(updater.Stop, "tag_mismatch"):
            self.app().run("stage", "v0.9.1")
        with self.assertRaisesRegex(updater.Stop, "version_not_newer"):
            self.app("2.0.0").run("stage", None)
        for tag in ["main", "v1.0.0-rc", "v1.00.0", "v1.0.0/other"]:
            with self.assertRaisesRegex(updater.Stop, "invalid_version"):
                self.app().run("stage", tag)
        self.assertEqual(list(self.home.iterdir()), [])

    def test_canonical_repository_and_exact_asset_are_required(self):
        with patch.object(updater, "api", return_value={"id":0}):
            with self.assertRaisesRegex(updater.Stop, "unexpected_repository"):
                self.app().run("stage", None)
        self.bad_subject = True
        with self.assertRaisesRegex(updater.Stop, "subject_mismatch"):
            self.app().run("stage", None)
        self.assertFalse(any(c[1:] == ("--version",) and isinstance(c[0], Path) for c in self.calls))
        self.assertFalse(self.app().destination.exists())

    def test_staging_rechecks_the_release_digest_and_versions(self):
        self.release("v1.0.0", native_binary(self.target, b"spool 4.0.0"))
        with self.assertRaisesRegex(updater.Stop, "version_mismatch"):
            self.app().run("stage", None)
        self.release("v1.0.0")
        with patch.object(updater,"fetch",side_effect=lambda url, size, file: file.write(b"x"*size)):
            with self.assertRaisesRegex(updater.Stop, "digest_mismatch"):
                self.app().run("stage", None)
        self.assertIsNone(self.app().run("status",None)["staged"])

    def test_staging_the_same_release_again_reuses_its_download_and_build(self):
        first = self.app().run("stage", self.tag)
        self.assertEqual(updater.fetch.call_count, 2)
        self.calls.clear()
        self.assertEqual(self.app().run("stage", self.tag), first)
        self.assertEqual(updater.fetch.call_count, 2)
        self.assertTrue(any(c[1:3] == ("attestation", "verify") for c in self.calls))
        Path(first["path"]).write_bytes(b"changed")
        repaired = self.app().run("stage", self.tag)
        self.assertEqual(updater.fetch.call_count, 4)
        self.assertEqual(updater.digest(Path(repaired["path"])), sha(self.files[self.asset]))
        built = self.local_build("v1.0.0")
        self.assertEqual(updater.fetch.call_count, 6)
        with patch.object(updater.SourceBuild, "build") as builder:
            self.assertEqual(self.app().run("build", self.tag), built)
            builder.assert_not_called()
        self.assertEqual(updater.fetch.call_count, 6)

    def test_repeated_staging_writes_one_receipt_and_checks_every_proof(self):
        with patch.object(updater, "write", wraps=updater.write) as saved:
            first = self.app().run("stage", self.tag)
            for _ in range(19):
                self.assertEqual(self.app().run("stage", self.tag), first)
            self.assertEqual(saved.call_count, 1)
            self.assertEqual(sum(c[1:3] == ("attestation", "verify") for c in self.calls), 20)
            self.bad_subject = True
            with self.assertRaisesRegex(updater.Stop, "subject_mismatch"):
                self.app().run("stage", self.tag)
            self.assertEqual(saved.call_count, 1)
        self.assertEqual(self.app().run("status", None)["path"], first["path"])

    def test_restaging_skips_hashing_files_of_the_wrong_size(self):
        app = self.app()
        staged = app.run("stage", self.tag)
        for name, checks in ((self.asset, 3), (self.bundle, 1)):
            with self.subTest(name=name):
                old = Path(staged["path"]).with_name(name)
                data = self.files[name]
                old.write_bytes(data * 32)
                with patch.object(updater, "digest", wraps=updater.digest) as hashed:
                    staged = app.run("stage", self.tag)
                paths = (call.args[0] for call in hashed.call_args_list)
                self.assertEqual(sum(path.stat().st_size for path in paths if path.name == name),
                                 checks * len(data))
                self.assertEqual(Path(staged["path"]).with_name(name).read_bytes(), data)
                self.assertEqual(old.read_bytes(), data * 32)

    def test_cached_bytes_are_reverified_before_install(self):
        stage = self.app().run("stage", None)
        self.assertFalse(self.app().destination.exists())
        Path(stage["path"]).write_bytes(b"changed")
        with self.assertRaisesRegex(updater.Stop, "digest_mismatch"):
            self.app().run("install", self.tag)
        self.assertFalse(self.app().destination.exists())

    def test_install_rejects_a_cli_changed_during_backup(self):
        self.install("v1.0.0")
        app = self.app("1.0.0")
        before = app.destination.read_bytes()
        self.release("v1.1.0")
        app.run("stage", self.tag)
        link = updater.os.link

        def changed(source, backup):
            link(source, backup)
            if source == app.destination:
                # The version check ignores trailing whitespace.
                backup.with_name(source.name).write_bytes(self.files[self.asset] + b"\n")

        self.calls.clear()
        with patch.object(updater.os, "link", side_effect=changed):
            with self.assertRaisesRegex(updater.Stop, "digest_mismatch"):
                app.run("install", self.tag)
        self.assertFalse(any(c[1:] == ("--version",) and isinstance(c[0], Path) for c in self.calls))
        self.assertEqual(app.destination.read_bytes(), before)
        self.assertEqual(app.run("install", self.tag)["previous"], "1.0.0")
        self.assertEqual(app.destination.read_bytes(), self.files[self.asset])

    def test_install_checks_the_final_digest_before_running_the_cli(self):
        app = self.app()
        app.run("stage", self.tag)
        digest = updater.digest

        def changed(path):
            return "0" * 64 if path == app.destination else digest(path)

        with patch.object(updater, "digest", side_effect=changed):
            with self.assertRaisesRegex(updater.Stop, "recovery_conflict"):
                app.run("install", self.tag)
        self.assertNotIn((app.destination, "--version"), self.calls)
        self.assertTrue(self.app().run("status", None)["pending"])

    def test_the_new_sidecar_can_finish_an_older_managed_cli(self):
        self.install("v1.0.0")
        self.release("v1.1.0")
        check = self.app("1.1.0").run("check", None)
        self.assertEqual(check["status"], "available")
        stage = self.app("1.1.0").run("stage", self.tag)
        self.assertEqual(stage["staged_sha"], self.commit)
        result = self.app("1.1.0").run("install", self.tag)
        self.assertEqual(result["installed_sha"], self.commit)
        self.assertEqual(self.app("1.1.0").run("check", None)["status"], "current")

    def test_gh_is_required_and_gets_no_provider_environment(self):
        with patch.object(updater.shutil, "which", return_value=None):
            with self.assertRaisesRegex(updater.Stop, "gh_required"):
                self.app().run("stage", self.tag)
        with patch.dict(os.environ, {"GH_TOKEN":"fixture", "FAKE_KEY":"fixture"}):
            with patch.object(updater.subprocess, "run") as command:
                command.return_value.returncode = 0
                self.run_command(["gh","--version"], "gh_required")
                env = command.call_args.kwargs["env"]
                self.assertNotIn("GH_TOKEN", env)
                self.assertNotIn("FAKE_KEY", env)
                self.assertEqual(env["GH_CONFIG_DIR"], env["HOME"])

    def test_unmanaged_or_modified_destination_is_untouched(self):
        app = self.app()
        app.run("stage", self.tag)
        app.destination.parent.mkdir()
        app.destination.write_bytes(b"operator")
        with self.assertRaisesRegex(updater.Stop, "destination_changed"):
            self.app().run("install", self.tag)
        self.assertEqual(app.destination.read_bytes(), b"operator")
        app.destination.unlink()
        self.app().run("install", self.tag)
        app.destination.write_bytes(b"operator modified")
        self.release("v1.1.0")
        self.app().run("stage", self.tag)
        with self.assertRaisesRegex(updater.Stop, "destination_changed"):
            self.app().run("install", self.tag)
        self.assertEqual(app.destination.read_bytes(), b"operator modified")
        self.assertFalse(self.app().run("status", None)["managed"])

    def test_install_reports_a_full_disk_and_can_retry_without_staging_again(self):
        self.install("v1.0.0")
        app = self.app("1.0.0")
        before = app.destination.read_bytes()
        self.release("v1.1.0")
        app.run("stage", self.tag)
        args = ["install.py", "install", "--kind", "cli", "--current", app.current, "--tag", self.tag]
        with patch.object(sys, "argv", args), patch.object(Path, "home", return_value=self.home), \
             patch.object(updater, "host", return_value=self.target), \
             patch.object(updater.os, "fsync", side_effect=OSError(errno.ENOSPC, "no space")):
            reply = updater.main()
        self.assertEqual((reply["status"], reply["reason"]), ("error", "disk_full"))
        self.assertEqual(app.destination.read_bytes(), before)
        app.run("install", self.tag)
        self.assertEqual(app.destination.read_bytes(), self.files[self.asset])

    def test_steady_cli_path_and_explicit_rollback(self):
        first = self.install("v1.0.0")
        second = self.install("v1.1.0")
        self.assertEqual(first["path"], second["path"])
        self.assertEqual(second["previous"], "1.0.0")
        result = self.app().run("rollback", None)
        self.assertEqual(result["status"], "rolled_back")
        self.assertEqual(result["installed"], "1.0.0")
        self.assertIsNone(result["previous"])
        self.assertEqual(Path(result["path"]).read_bytes(), native_binary(self.target, b"spool 1.0.0\n"))
        self.assertEqual(self.app().run("recover", None)["status"], "ready")

    def interrupt(self, error):
        self.install("v1.0.0")
        self.release("v1.1.0")
        self.app().run("stage", self.tag)
        app = self.app()
        normal = updater.probe
        def fault(path, *args, **options):
            if path == app.destination:
                raise error
            normal(path, *args, **options)
        with patch.object(updater, "probe", side_effect=fault):
            with self.assertRaises(type(error)):
                app.run("install", self.tag)
        return app.destination

    def test_bad_health_check_restores_the_last_executable(self):
        path = self.interrupt(updater.Stop("changed"))
        self.assertEqual(path.read_bytes(), native_binary(self.target, b"spool 1.0.0\n"))
        state = self.app().run("status", None)
        self.assertTrue(state["managed"])
        self.assertFalse(state["pending"])

    def test_power_loss_recovers_without_a_call_or_reactivation(self):
        path = self.interrupt(PowerLoss())
        self.assertEqual(path.read_bytes(), native_binary(self.target, b"spool 1.1.0\n"))
        self.calls.clear()
        self.assertTrue(self.app().run("status", None)["pending"])
        with self.assertRaisesRegex(updater.Stop, "recovery_required"):
            self.app().run("install", self.tag)
        result = self.app().run("recover", None)
        self.assertEqual(result["status"], "recovered")
        self.assertEqual(path.read_bytes(), native_binary(self.target, b"spool 1.0.0\n"))
        self.assertFalse(self.calls)

    def test_who_comes_while_another_one_exchanges_hears_that_and_not_that_it_broke_off(self):
        self.interrupt(PowerLoss())
        with updater.exclusive(self.app().base / "lock"):
            for action, tag in (("rollback", None), ("install", self.tag), ("recover", None)):
                with self.assertRaisesRegex(updater.Stop, "update_busy"):
                    self.app().run(action, tag)

    def test_recovery_after_an_interrupted_journal_write_needs_no_transaction_folder(self):
        self.install("v1.0.0")
        self.release("v1.1.0")
        self.app().run("stage", self.tag)
        app = self.app()
        original = updater.os.replace

        def interrupted(source, destination):
            original(source, destination)
            if destination == app.record:
                raise KeyboardInterrupt

        with patch.object(updater.os, "replace", side_effect=interrupted):
            with self.assertRaises(KeyboardInterrupt):
                app.run("install", self.tag)
        self.assertTrue(self.app().run("status", None)["pending"])
        self.assertFalse(list(app.destination.parent.glob(".spool-update-*")))
        result = self.app().run("recover", None)
        self.assertEqual((result["status"], result["installed"]), ("recovered", "1.0.0"))
        self.assertTrue(result["managed"])
        self.assertFalse(result["pending"])
        self.assertEqual(app.destination.read_bytes(), native_binary(self.target, b"spool 1.0.0\n"))
        self.assertEqual(self.app().run("install", self.tag)["installed"], "1.1.0")

    def test_keeper_waits_for_workers_before_recovery(self):
        path = self.interrupt(PowerLoss())
        app = self.app()
        journal = app.record.read_bytes()
        pending = path.read_bytes()
        self.release("v1.0.0")  # The interrupted release was withdrawn.
        state = self.home / ".spool"
        (state / "queue").mkdir(parents=True)
        keeper = updater.Keeper(self.home, self.target, state=state)
        keeper.BRIEF = 0
        env = {"XDG_CONFIG_HOME": str(self.home / "config"), "DISABLE_UPDATES": "0"}
        with patch.dict(os.environ, env):
            with updater.exclusive(state / "queue/worker.lock"):
                report = keeper.run("due")
            self.assertEqual(app.record.read_bytes(), journal)
            self.assertEqual(path.read_bytes(), pending)
            row = report["places"][str(path)]
            self.assertEqual((row["state"], row["reason"]), ("waiting", "at_work"))
            with patch.object(updater.time, "time", return_value=report["next_at"]):
                keeper.run("due")
        self.assertFalse(app.run("status", None)["pending"])
        self.assertEqual(path.read_bytes(), self.files[self.asset])

    def test_keeper_preserves_recovery_when_the_backup_is_missing(self):
        path = self.interrupt(PowerLoss())
        app = self.app()
        before = app.record.read_bytes()
        backup = app.transaction(json.loads(before)["pending"]["slot"]) / "previous"
        saved = backup.rename(self.home / "previous")
        env = {"XDG_CONFIG_HOME": str(self.home / "config"), "DISABLE_UPDATES": "0"}
        with patch.dict(os.environ, env):
            report = updater.Keeper(self.home, self.target).run("due")
        row = report["places"][str(path)]
        self.assertEqual(row["state"], "waiting")
        self.assertEqual(row["reason"], "recovery_conflict")
        self.assertEqual(app.record.read_bytes(), before)
        self.assertEqual(path.read_bytes(), self.files[self.asset])
        saved.rename(backup)
        self.assertEqual(app.run("recover", None)["status"], "recovered")
        self.assertEqual(path.read_bytes(), native_binary(self.target, b"spool 1.0.0\n"))

    def test_recovery_refuses_a_foreign_replacement(self):
        path = self.interrupt(PowerLoss())
        path.write_bytes(b"unexpected")
        with self.assertRaisesRegex(updater.Stop, "recovery_conflict"):
            self.app().run("recover", None)
        self.assertEqual(path.read_bytes(), b"unexpected")
        self.assertTrue(self.app().run("status", None)["pending"])

    def test_unsupported_keeper_uses_the_shared_update_lock(self):
        keeper = updater.Keeper(self.home, None)
        updater.tree(self.home, keeper.base, create=True)
        updater.Keeper(self.home, self.target).hold(self.app().destination, "1.0.0", "1.1.0", None)
        before = keeper.record.read_bytes()
        with patch.dict(os.environ, {"DISABLE_UPDATES": "0"}):
            with updater.exclusive(keeper.base / "auto.lock"), self.assertRaisesRegex(updater.Stop, "update_busy"):
                keeper.run("due")
            self.assertEqual(keeper.record.read_bytes(), before)
            report = keeper.run("due")
        self.assertEqual(report["status"], "unsupported")
        saved = json.loads(keeper.record.read_bytes())
        self.assertEqual((saved["reason"], saved["held"]), ("unsupported_platform", "1.1.0"))

    def test_keeper_leaves_unrelated_fields_out_of_update_reports(self):
        keeper = updater.Keeper(self.home, self.target)
        updater.tree(self.home, keeper.base, create=True)
        saved = b'{"version":1,"held":"1.1.0","next_at":101,"private":"other job"}'
        keeper.record.write_bytes(saved)
        with patch.dict(os.environ, {"DISABLE_UPDATES": "0"}), patch.object(updater.time, "time", return_value=100):
            report = keeper.run("due")
        self.assertEqual(report, {"version": 1, "status": "not_due", "places": {}, "held": "1.1.0", "next_at": 101})
        self.assertEqual(keeper.record.read_bytes(), saved)

    def test_keeper_rejects_linked_update_records(self):
        keeper = updater.Keeper(self.home, self.target)
        updater.tree(self.home, keeper.base, create=True)
        other = self.home / "other.json"
        other.write_bytes(b'{"private":"other job"}')
        links = (os.link,) if os.name == "nt" else (os.link, os.symlink)
        for link in links:
            link(other, keeper.record)
            with self.subTest(link=link.__name__), patch.dict(os.environ, {"DISABLE_UPDATES": "0"}):
                with self.assertRaisesRegex(updater.Stop, "unsafe_file"):
                    keeper.run("due")
                self.assertTrue(keeper.record.samefile(other))
                self.assertNotIn("private", keeper.data)
            keeper.record.unlink()
        self.assertFalse(self.calls)

    def test_keeper_preserves_a_rollback_hold_when_it_cannot_read_auto_json(self):
        path = Path(self.install("v1.0.0")["path"])
        before = path.read_bytes()
        self.install("v1.1.0")
        self.app().run("rollback", None)
        keeper = updater.Keeper(self.home, self.target)
        saved = keeper.record.read_bytes()
        read = Path.read_bytes

        def unreadable(file):
            if file == keeper.record:
                raise PermissionError
            return read(file)

        env = {"XDG_CONFIG_HOME": str(self.home / "config"), "DISABLE_UPDATES": "0"}
        with patch.dict(os.environ, env):
            with patch.object(Path, "read_bytes", unreadable), self.assertRaises(PermissionError):
                keeper.run("due")
            self.assertEqual(keeper.record.read_bytes(), saved)
            self.calls.clear()
            for broken, reason in ((saved[:-1], "invalid_metadata"),
                                   (saved[:-1] + b',"held":null}', "invalid_metadata"),
                                   (b"[]", "invalid_state")):
                with self.subTest(broken=broken):
                    keeper.record.write_bytes(broken)
                    with self.assertRaisesRegex(updater.Stop, reason):
                        keeper.run("due")
                    self.assertEqual(keeper.record.read_bytes(), broken)
                    self.assertEqual(path.read_bytes(), before)
            self.assertFalse(self.calls)
            keeper.record.write_bytes(saved)
            report = keeper.run("due")
        self.assertEqual(report["places"][str(path)]["state"], "held")
        self.assertEqual(path.read_bytes(), before)

    def test_rollback_keeps_the_prior_hold_if_the_mac_app_reopens(self):
        self.kind, self.target = "desktop", updater.MAC
        self.install("v1.0.0")
        current = self.install("v1.1.0")
        app = self.app()
        keeper = updater.Keeper(self.home, self.target)
        keeper.hold(app.destination, "1.1.0", "1.2.0", None)
        with patch.object(updater, "in_use", side_effect=[False, True]):
            with self.assertRaisesRegex(updater.Stop, "desktop_running"):
                app.run("rollback", None)
        keeper.load()
        self.assertEqual(keeper.data["held"], "1.2.0")
        self.assertEqual(updater.fingerprint(app.destination), current["installed_sha256"])

    def test_macos_swap_waits_for_exit_and_restores_the_complete_bundle(self):
        self.kind, self.target = "desktop", updater.MAC
        first = self.install("v1.0.0")
        self.release("v1.1.0")
        self.app().run("stage", self.tag)
        self.busy = True
        waiting = self.app().run("install", self.tag)
        self.assertEqual((waiting["status"], waiting["reason"]), ("staged","desktop_running"))
        self.busy = False
        self.assertEqual(self.app().run("install", self.tag)["previous"], "1.0.0")
        self.assertEqual(self.app().run("rollback", None)["installed"], "1.0.0")
        home = Path(first["path"]) / "Contents/MacOS"
        self.assertEqual((home / "spool").read_bytes(), native_binary(self.target, b"spool 1.0.0\n"))
        self.assertEqual((home / "spool-desktop").read_bytes(), native_binary(self.target, b"app v1.0.0"))

    def test_macos_crash_recovery_restores_both_binaries(self):
        self.kind, self.target = "desktop", updater.MAC
        destination = self.interrupt(PowerLoss())
        self.busy = True
        with self.assertRaisesRegex(updater.Stop, "desktop_running"):
            self.app().run("recover", None)
        self.busy = False
        self.assertEqual(self.app().run("recover", None)["status"], "recovered")
        binaries = destination / "Contents/MacOS"
        self.assertEqual((binaries / "spool").read_bytes(), native_binary(self.target, b"spool 1.0.0\n"))
        self.assertEqual((binaries / "spool-desktop").read_bytes(), native_binary(self.target, b"app v1.0.0"))

    def test_mac_package_approval_and_metadata_are_mandatory(self):
        self.kind, self.target = "desktop", updater.MAC
        for data in [archive("v1.2.0"), archive("v1.0.0", "Spool.app/../other")]:
            self.release("v1.0.0", data)
            with self.assertRaisesRegex(updater.Stop,"invalid_app"):
                self.app().run("stage", self.tag)
        self.release("v1.0.0")
        self.app().run("stage", self.tag)
        for status, reason in [("Invalid","invalid_os_signature"),("Blocked","os_not_approved")]:
            self.signature = status
            with self.assertRaisesRegex(updater.Stop, reason):
                self.app().run("install", self.tag)
            self.assertFalse(self.app().destination.exists())

    def test_malformed_mac_info_plist_reports_invalid_app(self):
        self.kind, self.target = "desktop", updater.MAC
        for raw in (b"not a plist", plistlib.dumps(["not", "a", "dict"]),
                    plistlib.dumps({"CFBundleShortVersionString": "1.0.0"})):
            with self.subTest(raw=raw):
                output = io.BytesIO()
                with zipfile.ZipFile(output, "w") as app:
                    app.writestr("Spool.app/Contents/Info.plist", raw)
                    app.writestr("Spool.app/Contents/MacOS/spool",
                                 native_binary(self.target, b"spool 1.0.0\n"))
                    app.writestr("Spool.app/Contents/MacOS/spool-desktop",
                                 native_binary(self.target, b"app v1.0.0"))
                self.release("v1.0.0", output.getvalue())
                with self.assertRaisesRegex(updater.Stop, "invalid_app"):
                    self.app().run("stage", self.tag)
                self.assertFalse(self.app().record.exists())

    def test_mac_package_looks_up_each_required_file_once(self):
        path = self.home / "Spool.app.zip"
        with zipfile.ZipFile(path, "w") as package:
            for i in range(32):
                package.writestr(f"Spool.app/Contents/Resources/{i}", b"")
        with self.assertRaisesRegex(updater.Stop, "invalid_app"):
            updater.inspect_package(path, updater.MAC, self.tag[1:])
        with zipfile.ZipFile(path, "a") as package, zipfile.ZipFile(io.BytesIO(archive(self.tag))) as app:
            for entry in app.infolist():
                package.writestr(entry.filename, app.read(entry))
        with patch.object(zipfile.ZipFile, "namelist", autospec=True, side_effect=zipfile.ZipFile.namelist) as listed, \
             patch.object(zipfile.ZipFile, "getinfo", autospec=True, side_effect=zipfile.ZipFile.getinfo) as found:
            updater.inspect_package(path, updater.MAC, self.tag[1:])
        listed.assert_not_called()
        self.assertEqual(found.call_count, 3)

    def test_corrupt_mac_archive_reports_invalid_app(self):
        self.kind, self.target = "desktop", updater.MAC
        self.release("v1.0.0", b"not a zip archive")
        with self.assertRaisesRegex(updater.Stop, "invalid_app"):
            self.app().run("stage", self.tag)
        self.assertFalse(self.app().record.exists())

    def test_mac_package_cannot_install_files_that_other_users_could_change(self):
        self.kind, self.target = "desktop", updater.MAC
        def package(mode):
            entry = zipfile.ZipInfo("Spool.app/Contents/MacOS/helper")
            entry.external_attr = (0o100000 | mode) << 16
            self.release("v1.0.0", archive("v1.0.0", entry))
        for mode in (0o666, 0o775, 0o757, 0o4755, 0o2755):
            with self.subTest(mode=oct(mode)):
                package(mode)
                with self.assertRaisesRegex(updater.Stop, "invalid_app"):
                    self.app().run("stage", self.tag)
                self.assertFalse(self.app().record.exists())
        package(0o755)
        self.assertEqual(self.app().run("stage", self.tag)["status"], "staged")

    def test_a_mac_answer_says_whether_a_developer_id_signed_the_code(self):
        self.target = updater.MAC
        for kind in ("cli", "desktop"):
            with self.subTest(kind=kind):
                self.kind, self.signature = kind, "Local"
                build = self.developer_build("0.9.0", in_place=True)
                self.assertEqual(self.app().run("adopt", None, **build)["signature"], "local")
                self.signature = "Valid"
                self.calls.clear()
                installed = self.install("v1.0.0")
                self.assertEqual(installed["signature"], "developer_id")
                # The answer is about the app. Its engine is still checked and started too.
                engine = Path(installed["path"]) / ("Contents/MacOS/spool" if kind == "desktop" else "")
                self.assertIn((engine, "--version"), self.calls)

    def test_an_app_that_apple_did_not_approve_replaces_only_another_one(self):
        self.kind, self.target, self.signature = "desktop", updater.MAC, "Local"
        def refused(tag):
            self.release(tag)
            self.app().run("stage", self.tag)
            with self.assertRaisesRegex(updater.Stop, "os_not_approved"):
                self.app().run("install", self.tag)
        # Nobody opened one here yet.
        refused("v1.0.0")
        self.assertFalse(self.app().destination.exists())
        self.app().run("adopt", None, **self.developer_build("0.9.0", in_place=True))
        self.assertEqual(self.install("v1.0.0")["signature"], "local")
        self.assertEqual(self.app().run("rollback", None)["installed"], "0.9.0")
        self.signature = "Valid"
        self.assertEqual(self.install("v1.1.0")["signature"], "developer_id")
        self.signature, self.installed = "Local", "Valid"
        refused("v1.2.0")
        self.assertEqual(self.app().run("status", None)["installed"], "1.1.0")
        # GitHub has to vouch for it as before.
        self.installed = "Local"
        with patch.object(updater, "verify", side_effect=updater.Stop("attestation_failed")):
            with self.assertRaisesRegex(updater.Stop, "attestation_failed"):
                self.app().run("install", self.tag)
        self.assertEqual(self.app().run("install", self.tag)["installed"], "1.2.0")

    @unittest.skipUnless(sys.platform == "darwin", "Only a Mac has codesign.")
    def test_codesign_itself_tells_a_local_signature_from_a_missing_or_broken_one(self):
        program = self.home / "spool"
        program.write_bytes(b"made-up program")
        with patch.object(updater, "execute", self.run_command):
            with self.assertRaisesRegex(updater.Stop, "invalid_os_signature"):
                updater.mac_signature(program)
            subprocess.run(["/usr/bin/codesign", "--sign", "-", program], check=True, capture_output=True)
            self.assertEqual(updater.mac_signature(program), "local")
            program.write_bytes(b"changed program")
            with self.assertRaisesRegex(updater.Stop, "invalid_os_signature"):
                updater.mac_signature(program)

    def test_mixed_mac_architectures_cannot_stage(self):
        self.kind = "desktop"
        for target, other in ((updater.MAC_INTEL, updater.MAC), (updater.MAC, updater.MAC_INTEL)):
            self.target = target
            for member in ("engine", "desktop"):
                with self.subTest(target=target, member=member):
                    self.release(self.tag, archive(self.tag, target=target, **{member: other}))
                    with self.assertRaisesRegex(updater.Stop, "invalid_executable"):
                        self.app().run("stage", None)
                    self.assertFalse(self.app().record.exists())
        self.assertFalse(any(c[0] == "/usr/bin/ditto" for c in self.calls))

    def test_intel_mac_requires_os_approval_and_recovers_the_entire_application(self):
        self.kind, self.target = "desktop", updater.MAC_INTEL
        app = self.app()
        self.assertEqual(app.destination, self.home / "Applications/Spool.app")
        self.release("v1.0.0")
        self.app().run("stage", self.tag)
        for rejection, reason in (("Invalid", "invalid_os_signature"), ("Blocked", "os_not_approved")):
            self.signature = rejection
            with self.assertRaisesRegex(updater.Stop, reason):
                self.app().run("install", self.tag)
            self.assertFalse(app.destination.exists())
        self.signature = "Valid"
        destination = self.interrupt(PowerLoss())
        self.assertTrue(self.app().run("status", None)["pending"])
        self.assertEqual(self.app().run("recover", None)["status"], "recovered")
        original = updater.fingerprint(destination)
        self.assertEqual(self.app().run("install", self.tag)["previous"], "1.0.0")
        self.assertEqual(self.app().run("rollback", None)["installed"], "1.0.0")
        self.assertEqual(updater.fingerprint(destination), original)
        self.assertEqual(self.app().run("status", None)["installed_sha256"], original)

    def test_cold_windows_signature_check_remains_bounded(self):
        with patch.object(updater, "execute", side_effect=updater.Stop("signature_check_failed")) as call:
            with self.assertRaisesRegex(updater.Stop, "signature_check_failed"):
                updater.windows_signature(self.home / "draft.exe", True, "1.0.0")
        opts = call.call_args.kwargs
        self.assertEqual(opts["timeout"], 90)
        shell = call.call_args.args[0][0]
        self.assertEqual(Path(opts["extra"]["PSModulePath"]), shell.parent / "Modules")

    def test_arm_windows_verifies_cli_signature_without_needing_a_version_resource(self):
        self.target = updater.WIN_ARM
        self.release("v1.0.0")
        self.signature = "HashMismatch"
        with self.assertRaisesRegex(updater.Stop, "invalid_os_signature"):
            self.app().run("stage", None)
        self.assertFalse(any(c[1:] == ("--version",) and isinstance(c[0], Path) for c in self.calls))
        self.signature = "NotSigned"
        self.assertTrue(self.install("v1.0.0")["verified"])
        self.release("v1.1.0", native_binary(self.target, b"spool 1.0.0\n"))
        with self.assertRaisesRegex(updater.Stop, "version_mismatch"):
            self.app().run("stage", None)

    def test_arm_windows_nsis_requires_the_attested_target_and_only_stages_the_launcher(self):
        self.kind, self.target = "desktop", updater.WIN
        self.release("v1.0.0")
        self.target = updater.WIN_ARM
        with self.assertRaisesRegex(updater.Stop, "asset_missing"):
            self.app().run("stage", None)
        self.release("v1.0.0", native_binary(updater.WIN, b"wrong launcher"))
        with self.assertRaisesRegex(updater.Stop, "invalid_executable"):
            self.app().run("stage", None)
        self.release("v1.0.0")
        self.signature = "HashMismatch"
        with self.assertRaisesRegex(updater.Stop, "invalid_os_signature"):
            self.app().run("stage", None)
        self.signature = "Valid"
        report = self.app().run("stage", None)
        self.assertEqual(report["status"], "manual")
        self.assertEqual(report["asset"], "Spool-v1.0.0-aarch64-pc-windows-msvc-setup.exe")
        self.assertTrue(report["verified"])
        self.assertFalse(any(c[0] == Path(report["path"]) for c in self.calls))

    def test_nsis_is_manual_and_bad_os_signatures_are_rejected(self):
        self.kind, self.target = "desktop", updater.WIN
        self.release("v1.0.0")
        self.signature = "HashMismatch"
        with self.assertRaisesRegex(updater.Stop, "invalid_os_signature"):
            self.app().run("stage", None)
        self.signature = "NotSigned"
        self.assertEqual(self.app().run("stage", None)["status"], "manual")
        result = self.app().run("install", self.tag)
        self.assertTrue(result["verified"])
        self.assertIsNone(result["destination"])
        self.assertTrue(result["path"].endswith("-setup.exe"))

    def test_debian_package_metadata_is_checked_without_running_an_installer(self):
        self.kind, self.target = "desktop", updater.LINUX
        self.release("v1.0.0")
        fields = {"Package": "spool", "Version": "1.0.0", "Architecture": "amd64"}
        def inspect(argv, reason, **kwargs):
            if argv[0] == "/usr/bin/dpkg-deb":
                self.assertEqual(argv[1], "--field")
                return 0, fields[argv[-1]].encode()
            return self.execute(argv, reason, **kwargs)
        with patch.object(Path, "is_file", return_value=True), patch.object(updater, "execute", side_effect=inspect):
            for key in fields:
                with patch.dict(fields, {key:"different"}), self.assertRaisesRegex(updater.Stop, "invalid_deb"):
                    self.app().run("stage", None)
            result = self.app().run("stage", None)
            self.assertEqual(result["status"], "manual")
            self.assertTrue(result["path"].endswith(".deb"))

    def test_arm_linux_requires_dpkg_and_exact_arm64_metadata_for_desktop_only(self):
        self.kind, self.target = "desktop", updater.LINUX_ARM
        self.release("v1.0.0")
        with patch.object(Path, "is_file", return_value=False):
            self.assertEqual(self.app().run("stage", None)["status"], "unsupported")
            self.assertFalse(self.calls)
            standalone = updater.Installer(self.home, "cli", self.target, "0.9.0")
            self.assertEqual(standalone.run("status", None)["status"], "ready")

        def inspect(argv, reason, **kwargs):
            if argv[0] == "/usr/bin/dpkg-deb":
                self.assertEqual(argv[1], "--field")
                return 0, {"Package": b"spool-desktop\n", "Version": b"1.0.0\n", "Architecture": arch}[argv[-1]]
            return self.execute(argv, reason, **kwargs)

        with patch.object(Path, "is_file", return_value=True), patch.object(updater, "execute", side_effect=inspect):
            for arch in (b"amd64\n", b"aarch64", b"all", b"arm64\namd64", b"arm64\n\n", b"\xff"):
                with self.subTest(arch=arch), self.assertRaisesRegex(updater.Stop, "invalid_deb"):
                    self.app().run("stage", None)
            arch = b"arm64\n"
            report = self.app().run("stage", None)
            self.assertEqual(report["status"], "manual")
            self.assertEqual(report["asset"], "Spool-v1.0.0-aarch64-unknown-linux-gnu.deb")
            self.assertTrue(report["verified"])

    def test_recovery_of_a_first_install_with_no_previous_version(self):
        self.app().run("stage", None)
        app = self.app()
        normal = updater.probe
        def fault(path, *args, **options):
            if path == app.destination:
                raise PowerLoss()
            normal(path, *args, **options)
        with patch.object(updater,"probe",side_effect=fault), self.assertRaises(PowerLoss):
            app.run("install",self.tag)
        self.assertTrue(app.destination.exists())
        self.assertEqual(self.app().run("recover",None)["status"], "recovered")
        self.assertFalse(app.destination.exists())
        self.assertEqual(self.app().run("install",self.tag)["status"], "installed")

    def test_recovery_before_exchange_retains_the_known_good_version(self):
        self.kind, self.target = "desktop", updater.MAC
        self.install("v1.0.0")
        self.release("v1.1.0")
        self.app().run("stage", None)
        with patch.object(updater,"mac_replace",side_effect=PowerLoss), self.assertRaises(PowerLoss):
            self.app().run("install", self.tag)
        recovered = self.app().run("recover", None)
        self.assertEqual(recovered["installed"], "1.0.0")
        self.assertTrue(recovered["managed"])
        self.assertFalse(recovered["pending"])

    def test_recovery_of_an_interrupted_first_adoption_removes_its_cached_copy(self):
        identity = self.developer_build("0.9.0")
        app = self.app()
        normal = updater.probe
        def fault(path, *args, **options):
            if path == app.destination:
                raise PowerLoss()
            normal(path, *args, **options)
        with patch.object(updater, "probe", side_effect=fault), self.assertRaises(PowerLoss):
            app.run("adopt", None, **identity)
        self.assertEqual(len(list(app.base.glob("cache-*"))), 1)
        self.assertEqual(self.app().run("recover", None)["status"], "recovered")
        self.assertFalse(app.destination.exists())
        self.assertEqual(list(app.base.glob("cache-*")), [])
        self.assertEqual(self.app().run("adopt", None, **identity)["status"], "adopted")
        self.assertEqual(len(list(app.base.glob("cache-*"))), 1)

    def test_install_without_a_tag_reports_tag_required(self):
        app = self.app()
        with self.assertRaisesRegex(updater.Stop, "tag_required"):
            app.run("install", None)
        with self.assertRaisesRegex(updater.Stop, "not_staged"):
            app.run("install", self.tag)
        app.run("stage", self.tag)
        with updater.exclusive(app.base / "lock"), self.assertRaisesRegex(updater.Stop, "tag_required"):
            app.run("install", None)
        self.assertFalse(app.destination.exists())

    def test_install_reports_a_different_staged_tag(self):
        app = self.app()
        app.run("stage", self.tag)
        updater.fetch.reset_mock()
        args = ["install.py", "install", "--kind", "cli", "--current", app.current, "--tag", "v1.1.0"]
        with patch.object(sys, "argv", args), patch.object(Path, "home", return_value=self.home), \
             patch.object(updater, "host", return_value=self.target):
            reply = updater.main()
        self.assertEqual((reply["status"], reply["reason"], reply["staged"]),
                         ("error", "tag_mismatch", "1.0.0"))
        self.assertFalse(app.destination.exists())
        app.run("install", "v" + reply["staged"])
        self.assertEqual(app.destination.read_bytes(), self.files[self.asset])
        updater.fetch.assert_not_called()

    def test_duplicate_activation_is_serialized(self):
        app = self.app()
        app.run("stage", None)
        with updater.exclusive(app.base / "lock"), self.assertRaisesRegex(updater.Stop, "update_busy"):
            self.app().run("install", self.tag)
        self.assertFalse(app.destination.exists())

    @unittest.skipIf(os.name == "nt", "Windows symlinks require extra user privileges")
    def test_modified_cache_or_symlinked_parent_does_not_redirect_activation(self):
        staged = self.app().run("stage", None)
        app = self.app()
        foreign = self.home / "elsewhere"
        foreign.mkdir()
        app.destination.parent.symlink_to(foreign, target_is_directory=True)
        with self.assertRaisesRegex(updater.Stop, "unsafe_directory"):
            app.run("install", self.tag)
        self.assertFalse(list(foreign.iterdir()))
        app.destination.parent.unlink()
        record = json.loads(app.record.read_bytes())
        record["staged"]["slot"] = "../../../elsewhere"
        app.record.write_text(json.dumps(record), encoding="utf-8")
        with self.assertRaisesRegex(updater.Stop,"invalid_state"):
            self.app().run("install", self.tag)
        self.assertTrue(Path(staged["path"]).is_file())

    def test_unsupported_gh_and_failed_verification_are_distinct(self):
        with patch.object(updater, "execute", return_value=(0,b"gh version 2.87.0")):
            with self.assertRaisesRegex(updater.Stop, "gh_upgrade_required"):
                self.app().run("stage", None)
        # Only gh itself can say whether it refused the file or could not look, and it ends with 1 for both.
        for roots, reason in (((0,b'{"mediaType":"a root"}\n'), "attestation_failed"),
                              ((1,b"Failed to verify the TUF repository: no such host"), "proof_unreachable")):
            with patch.object(updater, "execute", side_effect=[
                    (0,b"gh version 2.90.1"), updater.Stop("attestation_failed"), roots]):
                with self.assertRaisesRegex(updater.Stop, reason):
                    self.app().run("stage", None)
            self.assertIsNone(self.app().run("status", None)["staged"])

    def test_a_program_that_hangs_can_have_a_reason_of_its_own_and_what_it_complains_about_is_read(self):
        slow, wrong = ([sys.executable, "-I", "-S", "-c", code] for code in (
            "import time; time.sleep(60)", "import sys; print('said', file=sys.stderr); sys.exit(1)"))
        with self.assertRaisesRegex(updater.Stop, "^nobody_answered$"):
            self.run_command(slow, "failed", timeout=0.2, late="nobody_answered")
        with self.assertRaisesRegex(updater.Stop, "^failed$"):
            self.run_command(slow, "failed", timeout=0.2)
        with self.assertRaisesRegex(updater.Stop, "^failed$"):
            self.run_command(wrong, "failed", late="nobody_answered")
        self.assertEqual(self.run_command(wrong, "failed", codes=(0, 1)), (1, b""))
        code, said = self.run_command(wrong, "failed", codes=(0, 1), stderr=subprocess.STDOUT)
        self.assertEqual((code, said.strip()), (1, b"said"))

    def test_a_download_ends_when_it_stands_still_and_not_when_it_is_slow(self):
        clock = 0

        class Line(io.RawIOBase):
            left = 17 * updater.MIB  # The Mac app.

            def readable(self):
                return True

            def readinto(self, buffer):
                nonlocal clock
                clock += 9  # Well under the socket timeout.
                size = min(len(buffer), self.left, self.each)
                buffer[:size] = b"x" * size
                self.left -= size
                return size

        class Reply(io.BufferedReader):
            status = 200

        def load(each):
            nonlocal clock
            clock = 0
            line = Line()
            line.each = each
            opener.return_value.open.return_value = Reply(line)
            with tempfile.TemporaryFile() as file:
                return self.download("https://github.com/example", 17 * updater.MIB, file)

        with patch.object(updater, "build_opener") as opener, \
             patch.object(updater.time, "monotonic", side_effect=lambda: clock):
            with self.assertRaisesRegex(updater.Stop, "network_error"):
                load(1)
            self.assertLess(clock, 120)
            # 128 KiB in 9 seconds, which is far below what the app once needed.
            self.assertEqual(load(updater.MIB), 17 * updater.MIB)
            self.assertGreater(clock, 1200)

    def test_release_downloads_share_one_tls_context(self):
        class Reply(io.BytesIO):
            status = 200
            headers = {}

        with patch.object(updater, "build_opener") as opener, \
             patch.object(updater, "HTTPSHandler", wraps=updater.HTTPSHandler) as https:
            for i in range(20):
                opener.return_value.open.return_value = Reply(str(i).encode())
                self.assertEqual(self.download(f"https://api.github.com/releases/{i}", updater.MIB), i)
        self.assertEqual(opener.return_value.open.call_count, 20)
        contexts = {call.kwargs["context"] for call in https.call_args_list}
        self.assertEqual(len(contexts), 1)
        context = contexts.pop()
        self.assertEqual(context.verify_mode, updater.ssl.CERT_REQUIRED)
        self.assertTrue(context.check_hostname)

    def test_a_dropped_download_connection_is_a_network_error(self):
        class Dropped:
            status = 200

            def __init__(self):
                self.sent = False

            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

            def read1(self, size):
                if not self.sent:
                    self.sent = True
                    return b"partial"
                raise http.client.IncompleteRead(b"partial", 128 * 1024)

        with patch.object(updater, "build_opener") as opener:
            opener.return_value.open.return_value = Dropped()
            with self.assertRaisesRegex(updater.Stop, "network_error"):
                self.download("https://github.com/example", updater.MIB)

    def test_a_file_that_cannot_be_written_is_no_network_error(self):
        class Reply(io.BytesIO):
            status = 200

        class Full(io.BytesIO):
            def write(self, data):
                raise OSError(self.number, "no")

        for number, reason in ((errno.ENOSPC, "disk_full"), (errno.EDQUOT, "disk_full"), (errno.EFBIG, "disk_full"),
                               (errno.ECONNRESET, "network_error")):
            Full.number = number
            with patch.object(updater, "build_opener") as opener:
                opener.return_value.open.return_value = Reply(b"a part")
                with self.assertRaisesRegex(updater.Stop, reason):
                    self.download("https://github.com/example", updater.MIB, Full())

    def test_a_null_release_reply_keeps_the_staged_update(self):
        self.install("v1.0.0")
        self.release("v1.1.0")
        staged = Path(self.app().run("stage", self.tag)["path"])
        url = f"https://api.github.com/repos/{updater.REPO}/releases/latest"

        class Reply(io.BytesIO):
            status = 200
            headers = {}

        def api(path):
            return self.download(url, 2 * updater.MIB) if path == "/releases/latest" else self.api(path)

        with patch.dict(os.environ, {"DISABLE_UPDATES": "0"}), \
             patch.object(updater, "api", side_effect=api), patch.object(updater, "build_opener") as opener:
            opener.return_value.open.side_effect = lambda *args, **kwargs: Reply(b"null")
            report = updater.Keeper(self.home, self.target).run("due")
            self.assertEqual(report["reason"], "invalid_metadata")
            self.assertEqual(self.app().run("status", None)["staged"], "1.1.0")
            self.assertEqual(staged.read_bytes(), self.files[self.asset])
            opener.return_value.open.side_effect = updater.HTTPError(url, 404, "Not Found", {}, None)
            updater.Keeper(self.home, self.target).run("check")
        self.assertFalse(staged.exists())

    def test_a_cut_off_api_answer_is_a_network_error(self):
        class Socket:
            def __init__(self, body):
                self.body = body

            def makefile(self, mode):
                return io.BytesIO(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n" + self.body)

        def download(body):
            reply = http.client.HTTPResponse(Socket(body))
            reply.begin()
            with patch.object(updater, "build_opener") as opener:
                opener.return_value.open.return_value = reply
                return self.download("https://api.github.com/example", updater.MIB)

        self.assertEqual(download(b'{"id": 1}'), {"id": 1})
        with self.assertRaisesRegex(updater.Stop, "network_error"):
            download(b'{"id": ')

    def test_non_https_and_unknown_redirects_are_rejected(self):
        for url in ("http://github.com/example", "https://other.invalid/a", "https://github.com@other.invalid/a"):
            with self.assertRaisesRegex(updater.Stop, "unexpected_redirect"):
                updater.Redirects().redirect_request(None, None, 302, "", {}, url)

    def test_exceptions_do_not_leak_private_environment_or_command_output(self):
        args = ["install.py", "check", "--kind", "cli", "--current", "1.0.0"]
        with patch.object(sys, "argv", args), patch.object(Path, "home", return_value=self.home):
            with patch.object(updater, "host", return_value=updater.LINUX):
                with patch.object(updater, "api", side_effect=ValueError("PRIVATE_RAW_DATA")):
                    reply = updater.main()
        self.assertEqual(reply["status"], "error")
        self.assertNotIn("PRIVATE_RAW_DATA", json.dumps(reply))

    def test_broken_off_skips_metadata_reads_for_cache_folders(self):
        caches = {self.home / f"cache-{i:032x}" for i in range(32)}
        for folder in caches:
            folder.mkdir()
        old = self.home / "tmp12345678"
        old.write_bytes(b"partial")
        os.utime(old, (1, 1))
        with patch.object(Path, "lstat", autospec=True, side_effect=Path.lstat) as checked:
            updater.broken_off(self.home)
        self.assertEqual(sum(call.args[0] in caches for call in checked.call_args_list), 0)
        self.assertEqual(set(self.home.iterdir()), caches)

    @unittest.skipIf(os.name == "nt", "Windows symlinks require extra user privileges")
    def test_tidy_skips_linked_parcel_folders_and_files(self):
        keeper = updater.Keeper(self.home, self.target)
        keeper.base.mkdir(parents=True)
        parcels = keeper.base / "parcels"
        other = self.home / "elsewhere"
        other.mkdir()
        saved = other / "asset"
        saved.write_bytes(b"saved")
        os.utime(saved, (1, 1))
        parcels.symlink_to(other, target_is_directory=True)
        keeper.tidy()
        self.assertTrue(saved.is_file())
        parcels.unlink()
        parcels.mkdir()
        link = parcels / "link"
        link.symlink_to(saved)
        old = parcels / "old"
        old.touch()
        os.utime(old, (1, 1))
        keeper.tidy()
        self.assertEqual(list(parcels.iterdir()), [link])
        self.assertEqual(saved.read_bytes(), b"saved")

    def test_sweep_only_removes_old_caches_and_transactions_in_their_own_folders(self):
        app = self.app()
        beside = app.destination.parent
        cache = "cache-" + "a" * 32
        transaction = ".spool-update-" + "b" * 32
        for parent in (app.base, beside):
            for name in (cache, transaction):
                folder = parent / name
                folder.mkdir(parents=True)
                (folder / "data").write_bytes(b"saved")
                os.utime(folder, (1, 1))
        updater.Keeper(self.home, self.target).sweep(app)
        self.assertFalse((app.base / cache).exists())
        self.assertFalse((beside / transaction).exists())
        self.assertEqual((beside / cache / "data").read_bytes(), b"saved")
        self.assertEqual((app.base / transaction / "data").read_bytes(), b"saved")

    def test_keeper_does_not_repeat_an_install_that_finished_before_the_lock(self):
        path = Path(self.install("v1.0.0")["path"])
        before = path.read_bytes()
        self.release("v1.1.0")
        self.app().run("stage", self.tag)
        updater.fetch.reset_mock()
        here = updater.here

        def finish_install(kind, path, target):
            found = here(kind, path, target)
            if found == "1.0.0":
                self.app().run("install", self.tag)
            return found

        env = {"XDG_CONFIG_HOME": str(self.home / "config"), "DISABLE_UPDATES": "0"}
        with patch.dict(os.environ, env), patch.object(updater, "here", side_effect=finish_install):
            updater.Keeper(self.home, self.target).run("due")
        self.assertEqual(path.read_bytes(), self.files[self.asset])
        updater.fetch.assert_not_called()
        self.app().run("rollback", None)
        self.assertEqual(path.read_bytes(), before)

    def test_keeper_replaces_a_staged_update_that_lost_its_proof(self):
        path = Path(self.install("v1.0.0")["path"])
        self.release("v1.1.0")
        env = {"XDG_CONFIG_HOME": str(self.home / "config"), "DISABLE_UPDATES": "0"}
        with patch.dict(os.environ, env), patch.object(updater, "worker_active", return_value=False):
            with patch.object(updater, "in_use", return_value=True):
                updater.Keeper(self.home, self.target).run("due")
            staged = Path(self.app().run("status", None)["path"])
            keeper = updater.Keeper(self.home, self.target)
            self.assertTrue(keeper.look("1.1.0")["places"][0]["staged"])
            staged.with_name(self.bundle).unlink()
            self.assertFalse(keeper.look("1.1.0")["places"][0]["staged"])
            keeper.run("pause")
        self.assertEqual(path.read_bytes(), self.files[self.asset])

    def test_a_damaged_staged_update_is_downloaded_again_on_retry(self):
        path = Path(self.install("v1.0.0")["path"])
        before = path.read_bytes()
        self.release("v1.1.0")
        env = {"XDG_CONFIG_HOME": str(self.home / "config"), "DISABLE_UPDATES": "0"}
        with patch.dict(os.environ, env):
            with patch.object(updater, "in_use", return_value=True):
                updater.Keeper(self.home, self.target).run("due")
            staged = Path(self.app().run("status", None)["path"])
            staged.write_bytes(b"x" * staged.stat().st_size)
            failed = updater.Keeper(self.home, self.target).run("pause")
            self.assertEqual(failed["places"][str(path)]["reason"], "digest_mismatch")
            self.assertEqual(path.read_bytes(), before)
            with patch.object(updater.time, "time", return_value=failed["next_at"]):
                updater.Keeper(self.home, self.target).run("due")
        self.assertEqual(path.read_bytes(), self.files[self.asset])

    def test_a_failed_update_retries_after_the_clock_moves_back(self):
        path = self.install("v1.0.0")["path"]
        self.release("v1.1.0")
        keeper = updater.Keeper(self.home, self.target)
        now = 100000
        old = {"version": "1.0.0", "to": "1.1.0", "since": now + 86400, "tries": 2, "state": "failed"}
        keeper.save(places={path: old}, next_at=old["since"] + keeper.EVERY)
        env = {"XDG_CONFIG_HOME": str(self.home / "config"), "DISABLE_UPDATES": "0"}
        with patch.dict(os.environ, env), patch.object(updater.time, "time", return_value=now):
            keeper.run("due")
        self.assertEqual(Path(path).read_bytes(), self.files[self.asset])

    def test_a_failed_update_is_retried_after_a_day_without_manual_intervention(self):
        self.release("v1.1.0")
        folder = self.home / ".local/bin"
        folder.mkdir(parents=True)
        path = folder / "spool"
        path.write_bytes(native_binary(self.target, b"spool 1.0.0\n"))
        path.chmod(0o700)
        keeper = updater.Keeper(self.home, self.target)
        keeper.load()
        keeper.ends = 0
        keeper.asked = False
        keeper.data["latest"] = "1.1.0"
        app = updater.Installer(self.home, "cli", self.target, "1.0.0", path)
        updater.tree(self.home, app.base, create=True)
        now = 100000 + 86400
        old = {"version": "1.0.0", "to": "1.1.0", "since": 100000, "tries": 2,
               "state": "failed", "reason": "interrupted"}
        row = {"kind": "cli", "version": "1.0.0"}
        keeper.plan(row, old, now)
        with ExitStack() as patches:
            patches.enter_context(patch.dict(os.environ, {"XDG_CONFIG_HOME": str(self.home / "config")}))
            patches.enter_context(patch.object(keeper, "exact", return_value=True))
            patches.enter_context(patch.object(app, "activate", return_value={"status": "installed"}))
            result = keeper.renew(app, path, row, old, now)
        self.assertEqual((result["state"], result["version"]), ("current", "1.1.0"))

    def test_rest_holds_both_factory_locks_until_the_update_finishes(self):
        state = self.home / ".spool"
        locks = (state / "software.lock", state / "queue/worker.lock")
        keeper = updater.Keeper(self.home, self.target, state=state)
        with patch.dict(os.environ, {"XDG_CONFIG_HOME": str(self.home / "config")}):
            self.assertFalse(keeper.works())
            self.assertFalse(state.exists())
            (state / "queue").mkdir(parents=True)
            for _ in range(2):  # The first pass creates the locks. The next finds them there.
                with keeper.rest(0):
                    for lock in locks:
                        with self.assertRaisesRegex(updater.Stop, "update_busy"), updater.exclusive(lock):
                            pass
                self.assertFalse(keeper.works())

    def test_places_resolves_each_cli_path_once(self):
        paths = [self.app().destination, self.home / ".local/bin/spool"]
        for path in paths:
            path.parent.mkdir(parents=True)
            path.touch()
        other = self.home / "spool"
        other.touch()
        for running, expected in ((paths[0], paths), (other, [*paths, other])):
            keeper = updater.Keeper(self.home, self.target, running)
            with patch.object(Path, "resolve", autospec=True, side_effect=Path.resolve) as resolved:
                places = keeper.places()
            self.assertEqual(resolved.call_count, len(expected))
            self.assertEqual(places, [(path, "cli") for path in expected])

    def test_look_respects_a_rollback_before_the_first_automatic_check(self):
        self.install("v1.0.0")
        self.install("v1.2.0")
        self.app().run("rollback", None)
        keeper = updater.Keeper(self.home, self.target)
        env = {"XDG_CONFIG_HOME": str(self.home / "config"), "DISABLE_UPDATES": "0"}
        with patch.dict(os.environ, env), patch.object(updater, "worker_active", return_value=False):
            for number in ("1.1.0", "1.2.0"):
                row = keeper.look(number)["places"][0]
                self.assertFalse(row["behind"])
                self.assertEqual((row["state"], row["to"]), ("held", number))
            self.assertTrue(keeper.look("1.3.0")["places"][0]["behind"])

    def test_look_checks_factory_locks_at_most_once_across_places(self):
        for folder in (self.home / ".local/share/spool/bin", self.home / ".local/bin"):
            folder.mkdir(parents=True)
            binary = folder / "spool"
            binary.write_bytes(native_binary(self.target, b"spool 1.0.0\n"))
            binary.chmod(0o700)
        keeper = updater.Keeper(self.home, self.target)
        with patch.object(updater, "worker_active", return_value=False), \
             patch.object(keeper, "works", return_value=False) as works:
            report = keeper.look("1.1.0")
        self.assertEqual(report["status"], "ready")
        self.assertEqual(len(report["places"]), 2)
        self.assertEqual(works.call_count, 1)

    def test_look_skips_hashing_places_without_a_recorded_own_digest(self):
        binaries = []
        for folder in (self.home / ".local/share/spool/bin", self.home / ".local/bin"):
            folder.mkdir(parents=True)
            binary = folder / "spool"
            binary.write_bytes(native_binary(self.target, b"spool 1.0.0\n"))
            binary.chmod(0o700)
            binaries.append(binary)
        keeper = updater.Keeper(self.home, self.target)
        with patch.object(updater, "worker_active", return_value=False), \
             patch.object(keeper, "works", return_value=False), \
             patch.object(updater, "digest", wraps=updater.digest) as hashed:
            report = keeper.look("1.1.0")
        self.assertEqual(len(report["places"]), 2)
        self.assertEqual(hashed.call_count, 0)
        updater.tree(self.home, keeper.base, create=True)
        keeper.save(places={str(binaries[0]): {"version": "1.0.0", "own": updater.digest(binaries[0])}})
        with patch.object(updater, "worker_active", return_value=False), \
             patch.object(keeper, "works", return_value=False), \
             patch.object(updater, "digest", wraps=updater.digest) as hashed:
            report = keeper.look("1.1.0")
        self.assertEqual(hashed.call_count, 1)
        self.assertEqual(sorted(place["state"] for place in report["places"]), ["current", "own"])

    def test_look_reports_staged_packaged_desktop_updates(self):
        self.kind, self.target = "desktop", updater.WIN
        folder = self.home / ".local/share/spool/bin"
        folder.mkdir(parents=True)
        for name in ("spool.exe", "spool-desktop.exe"):
            binary = folder / name
            binary.write_bytes(native_binary(self.target, b"spool 1.0.0\n"))
            binary.chmod(0o700)
        self.release("v1.1.0")
        staged = self.app("1.0.0").run("stage", self.tag)
        self.assertEqual(staged["status"], "manual")
        args = ["install.py", "status", "--kind", self.kind, "--current", "1.0.0",
                "--running-cli", str(folder / "spool.exe")]
        with patch.object(sys, "argv", args), patch.object(Path, "home", return_value=self.home), \
             patch.object(updater, "host", return_value=self.target):
            status = updater.main()
        self.assertEqual((status["staged"], status["path"]), ("1.1.0", staged["path"]))
        self.assertIsNone(status["destination"])
        keeper = updater.Keeper(self.home, self.target)
        with patch.object(updater, "worker_active", return_value=False), \
             patch.object(keeper, "works", return_value=False):
            report = keeper.look("1.1.0")
        self.assertEqual(len(report["places"]), 1)
        self.assertEqual(report["places"][0]["kind"], "desktop")
        self.assertTrue(report["places"][0]["staged"])

    def test_changes_formats_only_the_first_40_bullets(self):
        body = "".join(f"Heading\n- **Change {i}** details\n  * [Fix {i}](url)\n" for i in range(400))
        with patch.object(updater, "api", return_value={"body": body}), \
             patch.object(updater.re, "sub", wraps=updater.re.sub) as sub:
            notes = updater.changes("latest")
        self.assertEqual(notes, [line for i in range(20) for line in (f"Change {i}", f"Fix {i}")])
        self.assertLessEqual(sub.call_count, 80)

    def test_parcel_notes_keep_the_same_plain_text_limits_as_release_notes(self):
        keeper = updater.Keeper(self.home, self.target)
        updater.tree(self.home, keeper.base, create=True)
        row = {"tag": "v1.1.0", "sha": "a" * 40, "source": False,
               "asset": "b" * 64, "asset_size": 1, "bundle": "c" * 64, "bundle_size": 1}
        parcel = {"rows": {"cli latest": row},
                  "notes": ["\x1b[31m" + "x" * 300]}
        with patch.object(updater, "PARCEL", parcel):
            with self.assertRaisesRegex(updater.Stop, "invalid_metadata"):
                keeper.ask(100)
        self.assertFalse(keeper.record.exists())
        parcel["notes"] = ["A plain change"]
        with patch.object(updater, "PARCEL", parcel):
            keeper.ask(100)
        self.assertEqual(json.loads(keeper.record.read_bytes())["notes"], ["A plain change"])

    def test_malformed_parcel_rows_report_invalid_metadata(self):
        row = {"tag": "v1.1.0", "sha": "a" * 40, "source": False,
               "asset": "b" * 64, "asset_size": 1, "bundle": "c" * 64, "bundle_size": 1}
        cases = (
            {"notes": []},
            {"rows": None},
            {"rows": ["cli latest"]},
            {"rows": {"cli latest": "bad"}},
            {"rows": {"cli latest": {**row, "source": True}}},
            {"rows": {"cli latest": {**row, "sha": "not-a-commit"}}},
            {"rows": {"cli latest": {**row, "extra": "x"}}},
        )
        for parcel in cases:
            with self.subTest(parcel=parcel), patch.object(updater, "PARCEL", parcel):
                with self.assertRaisesRegex(updater.Stop, "invalid_metadata"):
                    updater.published("cli", self.target)
        with patch.object(updater, "PARCEL", {"rows": {"cli latest": None}}):
            self.assertIsNone(updater.published("cli", self.target))
        with patch.object(updater, "PARCEL", {"rows": {"cli latest": row}}):
            self.assertEqual(updater.published("cli", self.target), row)
        with patch.object(updater, "PARCEL", {"rows": {"cli v1.0.0": row}}):
            with self.assertRaisesRegex(updater.Stop, "tag_mismatch"):
                updater.published("cli", self.target, "v1.0.0")

    def test_download_reads_only_one_byte_past_the_limit(self):
        class Reply(io.BytesIO):
            status = 200

        with patch.object(updater, "build_opener") as opener, patch.object(Path, "open") as opened:
            for parcel, source in ((None, opener.return_value.open), ({"folder": self.home}, opened)):
                for prefix in (0, updater.MIB):
                    with self.subTest(parcel=bool(parcel), prefix=prefix), patch.object(updater, "PARCEL", parcel):
                        reply = Reply(b"x" * (prefix + updater.MIB))
                        source.return_value.__enter__.return_value = reply
                        out = io.BytesIO()
                        with self.assertRaisesRegex(updater.Stop, "download_limit"):
                            self.download("https://github.com/asset.bin", prefix + 8191, out)
                        self.assertEqual(reply.tell(), prefix + 8192)
                        self.assertEqual(out.getvalue(), b"x" * prefix)

    def test_parcel_download_never_writes_past_the_limit(self):
        data = b"x" * updater.MIB + b"y"
        (self.home / "asset.bin").write_bytes(data)
        url = "https://github.com/asset.bin"
        with patch.object(updater, "PARCEL", {"folder": self.home}):
            out = io.BytesIO()
            with self.assertRaisesRegex(updater.Stop, "download_limit"):
                self.download(url, updater.MIB, out)
            self.assertLessEqual(len(out.getvalue()), updater.MIB)
            out = io.BytesIO()
            self.assertEqual(self.download(url, len(data), out), len(data))
            self.assertEqual(out.getvalue(), data)

    def test_receive_rejects_an_oversized_parcel_header(self):
        folder = self.home / "parcel"
        folder.mkdir()
        raw = b'{"files": []}' + b" " * updater.MIB + b"\n"
        with patch.object(updater, "PARCEL", None), \
             patch.object(updater.sys, "stdin", io.TextIOWrapper(io.BytesIO(raw))):
            with self.assertRaisesRegex(updater.Stop, "invalid_metadata"):
                updater.receive(folder)
        self.assertEqual(list(folder.iterdir()), [])

    def test_receive_rejects_invalid_parcel_file_entries(self):
        folder = self.home / "parcel"
        folder.mkdir()
        cases = (
            b"[]\n",
            b'{"files": "not-a-list"}\n',
            b'{"files": [["..", 4]]}\n',
            b'{"files": [[".", 4]]}\n',
            b'{"files": [["asset", -1]]}\n',
            b'{"files": [["asset", 0]]}\n',
            b'{"files": [["asset", true]]}\n',
        )
        for raw in cases:
            with self.subTest(raw=raw), patch.object(updater, "PARCEL", None), \
                 patch.object(updater.sys, "stdin", io.TextIOWrapper(io.BytesIO(raw))):
                with self.assertRaisesRegex(updater.Stop, "invalid_metadata"):
                    updater.receive(folder)
        self.assertEqual(list(folder.iterdir()), [])
        good = b'{"files": [["asset.bin", 4]]}\nabcd'
        with patch.object(updater, "PARCEL", None), \
             patch.object(updater.sys, "stdin", io.TextIOWrapper(io.BytesIO(good))):
            updater.receive(folder)
            self.assertEqual(updater.PARCEL["folder"], folder)
        self.assertEqual((folder / "asset.bin").read_bytes(), b"abcd")

    def test_receive_rejects_more_files_than_a_parcel_can_need(self):
        folder = self.home / "parcel"
        folder.mkdir()
        files = [[f"parcel-{number}", 1] for number in range(33)]
        raw = (json.dumps({"files": files}).encode() + b"\n"
               + b"x" * len(files))
        with patch.object(updater, "PARCEL", None), \
             patch.object(updater.sys, "stdin", io.TextIOWrapper(io.BytesIO(raw))):
            with self.assertRaisesRegex(updater.Stop, "invalid_metadata"):
                updater.receive(folder)
        self.assertEqual(list(folder.iterdir()), [])

    def test_receive_rejects_duplicate_parcel_file_names(self):
        folder = self.home / "parcel"
        folder.mkdir()
        cases = (
            b'{"files": [["asset.bin", 4], ["asset.bin", 4]]}\nabcdabcd',
            b'{"files": [["asset.bin", 4], ["ASSET.BIN", 4]]}\nabcdabcd',
        )
        for raw in cases:
            with self.subTest(raw=raw), patch.object(updater, "PARCEL", None), \
                 patch.object(updater.sys, "stdin", io.TextIOWrapper(io.BytesIO(raw))):
                with self.assertRaisesRegex(updater.Stop, "invalid_metadata"):
                    updater.receive(folder)
        self.assertEqual(list(folder.iterdir()), [])

    def test_worker_active_searches_command_lines_without_rewriting_them(self):
        class Command(bytes):
            rewrites = 0

            def replace(self, *args):
                Command.rewrites += 1
                return super().replace(*args)

        commands = [Command(b"python3\0/home/spool-home/\0worker.py\0")] * 31
        commands.append(Command(b"python3\0/home/spool-home/worker.py\0"))
        entries = [self.home / f"cmdline-{i}" for i in range(len(commands))]
        with patch.object(updater.sys, "platform", "linux"), \
             patch.object(Path, "glob", return_value=iter(entries)), \
             patch.object(Path, "read_bytes", side_effect=commands) as read:
            self.assertTrue(updater.worker_active())
        self.assertEqual(read.call_count, 32)
        self.assertEqual(Command.rewrites, 0)

    def test_worker_active_stops_scanning_proc_once_a_worker_is_found(self):
        entries = []
        for index, content in enumerate((b"python3\0/home/spool-home/worker.py\0", b"sleep\060\0", b"sh\0")):
            entry = self.home / f"cmdline-{index}"
            entry.write_bytes(content)
            entries.append(entry)
        reads = []
        original = Path.read_bytes

        def observe(path):
            reads.append(path)
            return original(path)

        with patch.object(updater.sys, "platform", "linux"), \
             patch.object(Path, "glob", return_value=iter(entries)), \
             patch.object(Path, "read_bytes", observe):
            self.assertTrue(updater.worker_active())
        self.assertEqual(reads, [entries[0]])
        reads.clear()
        with patch.object(updater.sys, "platform", "linux"), \
             patch.object(Path, "glob", return_value=iter(entries[1:])), \
             patch.object(Path, "read_bytes", observe):
            self.assertFalse(updater.worker_active())
        self.assertEqual(reads, entries[1:])

    def test_malformed_release_metadata_reports_invalid_metadata(self):
        repo = {"id": updater.REPO_ID, "full_name": updater.REPO,
                "private": False, "default_branch": "main"}
        release = {"draft": False, "prerelease": False, "published_at": "2026-01-01T00:00:00Z",
                   "tag_name": "v1.0.0", "assets": []}
        ref = {"ref": "refs/tags/v1.0.0", "object": {"type": "commit", "sha": "a" * 40}}
        cases = (
            {"": []},
            {"": repo, "/releases/latest": {}},
            {"": repo, "/releases/latest": {**release, "assets": None}, "/git/ref/tags/v1.0.0": ref},
            {"": repo, "/releases/latest": release, "/git/ref/tags/v1.0.0": {}},
        )
        for responses in cases:
            with self.subTest(responses=responses), \
                 patch.object(updater, "api", side_effect=responses.__getitem__):
                with self.assertRaisesRegex(updater.Stop, "invalid_metadata"):
                    self.app().run("check", None)

    def test_malformed_attestation_output_reports_invalid_metadata(self):
        cases = (
            b"{}",
            b"[{}]",
            json.dumps([{"verificationResult": {"statement": {
                "predicateType": updater.PREDICATE, "subject": None,
            }}}]).encode(),
            json.dumps([{"verificationResult": {"statement": {
                "predicateType": updater.PREDICATE,
                "subject": [{"name": self.asset, "digest": None}],
            }}}]).encode(),
        )
        for body in cases:
            with self.subTest(body=body), \
                 patch.object(updater, "execute", side_effect=[(0, b"gh version 2.88.1"), (0, body)]):
                with self.assertRaisesRegex(updater.Stop, "invalid_metadata"):
                    self.app().run("stage", None)
        self.assertIsNone(self.app().run("status", None)["staged"])

    def test_pack_skips_reading_cached_files_of_the_wrong_size(self):
        def api(path):
            return self.api("/releases/latest" if path == "/releases/tags/" + self.tag else path)

        self.enterContext(patch.object(updater, "api", side_effect=api))
        request = self.home, self.target, ["cli"], self.tag[1:]
        first = updater.pack(*request)
        asset, bundle = map(Path, first["paths"])
        data = self.files[self.asset]
        asset.write_bytes(data * 32)
        bundle.write_bytes(b"x" * len(self.files[self.bundle]))
        sizes = []
        original = Path.open

        class Reader(io.BufferedReader):
            def read(self, size=-1):
                chunk = super().read(size)
                sizes.append(len(chunk))
                return chunk

        def observe(path, mode="r", *args, **kwargs):
            if path == asset and mode == "rb":
                return Reader(io.FileIO(path, mode))
            return original(path, mode, *args, **kwargs)

        with patch.object(Path, "open", observe):
            self.assertEqual(updater.pack(*request), first)
        self.assertEqual(sum(sizes), 2 * len(data))
        self.assertEqual(asset.read_bytes(), data)
        self.assertEqual(bundle.read_bytes(), self.files[self.bundle])
        updater.fetch.reset_mock()
        self.assertEqual(updater.pack(*request), first)
        updater.fetch.assert_not_called()

    def test_pack_verifies_each_needed_release_once(self):
        def api(path):
            if path == "/releases/tags/" + self.tag:
                return self.api("/releases/latest")
            return self.api(path)

        with patch.object(updater, "api", side_effect=api), \
             patch.object(updater, "verify", wraps=updater.verify) as verified:
            report = updater.pack(self.home, self.target, ["cli"] * 20, "1.0.0")
        self.assertEqual(report["status"], "packed")
        self.assertEqual(len(report["paths"]), 2)
        self.assertEqual(verified.call_count, 1)


if __name__ == "__main__":
    unittest.main()
