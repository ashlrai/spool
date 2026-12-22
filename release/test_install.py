"""Offline update tests. Never use an existing installation, network or account."""

from contextlib import ExitStack
import hashlib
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


def archive(tag, extra=None):
    output = io.BytesIO()
    with zipfile.ZipFile(output, "w") as app:
        info = {
            "CFBundleIdentifier": "ai.ashlr.spool", "CFBundleExecutable": "spool-desktop",
            "CFBundlePackageType": "APPL", "CFBundleShortVersionString": tag[1:],
        }
        app.writestr("Spool.app/Contents/Info.plist", plistlib.dumps(info))
        app.writestr("Spool.app/Contents/MacOS/spool", f"spool {tag[1:]}\n")
        app.writestr("Spool.app/Contents/MacOS/spool-desktop", "app " + tag)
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
        self.bad_subject = False
        self.release("v1.0.0")
        self.run_command = updater.execute
        self.enterContext(patch.object(updater, "api", side_effect=self.api))
        self.enterContext(patch.object(updater, "fetch", side_effect=self.fetch))
        self.enterContext(patch.object(updater, "execute", side_effect=self.execute))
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
            data = (archive(tag) if self.kind == "desktop" and self.target == updater.MAC
                    else f"spool {tag[1:]}\n".encode())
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
        if args[0] == "/usr/bin/pgrep":
            self.assertEqual(args[1:], ["-x","spool-desktop"])
            return (0 if self.busy else 1), b""
        if args[0] == "/usr/bin/ditto":
            self.assertTrue(args[-1].is_relative_to(self.home))
            if sys.platform == "darwin":
                return self.run_command(args, reason, **opts)
            if args[1] == "-c":
                with zipfile.ZipFile(args[-1], "w") as package:
                    for file in args[-2].rglob("*"):
                        if file.is_file():
                            package.write(file, file.relative_to(args[-2].parent))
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
            if self.signature == "Invalid" or (args[0].endswith("spctl") and self.signature == "Blocked"):
                raise updater.Stop(reason)
            return 0, b""
        if isinstance(args[0], Path) and args[0].name == "powershell.exe":
            return 0, (self.signature + "\n" + self.tag[1:] + ".0\n").encode()
        if args[1:] == ["--version"]:
            self.assertTrue(args[0].is_relative_to(self.home))
            return 0, args[0].read_bytes()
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
        self.assertIn(direct["status"], {"ready", "unsupported"})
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

    def test_adopt_standalone_then_upgrade_and_restore_local_identity(self):
        running = self.home / "local-engine"
        running.write_bytes(b"spool 0.9.0\n")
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

    def test_adoption_requires_the_current_bytes_and_never_replaces_another_file(self):
        running = self.home / "local-engine"
        running.write_bytes(b"spool 0.9.0\n")
        running.chmod(0o700)
        target = self.app().destination
        with self.assertRaisesRegex(updater.Stop, "missing_executable_identity"):
            self.app().run("adopt", None)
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
            with zipfile.ZipFile(io.BytesIO(archive("v" + version))) as package:
                package.extractall(source.parent)
            binary = source / "Contents/MacOS/spool"
            sibling = binary.with_name("spool-desktop")
            sibling.chmod(0o700)
            extra = {"desktop_checksum": updater.digest(sibling)}
        else:
            binary = folder / self.app().destination.name
            binary.write_text("spool " + version + "\n", encoding="ascii")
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
            with patch.object(updater, "desktop_running", side_effect=checks):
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
        self.assertEqual(self.app().run("build", "v1.0.0")["status"], "unsupported")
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
        self.release("v1.0.0", b"spool 4.0.0")
        with self.assertRaisesRegex(updater.Stop, "version_mismatch"):
            self.app().run("stage", None)
        self.release("v1.0.0")
        with patch.object(updater,"fetch",side_effect=lambda url, size, file: file.write(b"x"*size)):
            with self.assertRaisesRegex(updater.Stop, "digest_mismatch"):
                self.app().run("stage", None)
        self.assertIsNone(self.app().run("status",None)["staged"])

    def test_cached_bytes_are_reverified_before_install(self):
        stage = self.app().run("stage", None)
        self.assertFalse(self.app().destination.exists())
        Path(stage["path"]).write_bytes(b"changed")
        with self.assertRaisesRegex(updater.Stop, "digest_mismatch"):
            self.app().run("install", self.tag)
        self.assertFalse(self.app().destination.exists())

    def test_the_new_sidecar_can_finish_an_older_managed_cli(self):
        self.install("v1.0.0")
        self.release("v1.1.0")
        check = self.app("1.1.0").run("check", None)
        self.assertEqual(check["status"], "available")
        stage = self.app("1.1.0").run("stage", self.tag, expected_sha=self.commit)
        self.assertEqual(stage["staged_sha"], self.commit)
        proof = self.app("1.1.0").run("preflight", self.tag, expected_sha=self.commit)
        self.assertTrue(proof["verified"])
        self.assertEqual(proof["installed"], "1.0.0")
        result = self.app("1.1.0").run("install", self.tag, expected_sha=self.commit)
        self.assertEqual(result["installed_sha"], self.commit)
        self.assertEqual(self.app("1.1.0").run("check", None)["status"], "current")

    def test_paired_activation_rechecks_the_staged_revision_and_bytes(self):
        self.install("v1.0.0")
        self.release("v1.1.0")
        with self.assertRaisesRegex(updater.Stop, "revision_changed"):
            self.app().run("stage", self.tag, expected_sha="f"*40)
        stage = self.app().run("stage", self.tag, expected_sha=self.commit)
        for action in ("preflight", "install"):
            with self.assertRaisesRegex(updater.Stop, "revision_changed"):
                self.app().run(action, self.tag, expected_sha="f"*40)
        Path(stage["path"]).write_bytes(b"different")
        with self.assertRaisesRegex(updater.Stop, "digest_mismatch"):
            self.app().run("preflight", self.tag, expected_sha=self.commit)
        self.assertEqual(self.app().run("status", None)["installed"], "1.0.0")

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

    def test_steady_cli_path_and_explicit_rollback(self):
        first = self.install("v1.0.0")
        second = self.install("v1.1.0")
        self.assertEqual(first["path"], second["path"])
        self.assertEqual(second["previous"], "1.0.0")
        result = self.app().run("rollback", None)
        self.assertEqual(result["status"], "rolled_back")
        self.assertEqual(result["installed"], "1.0.0")
        self.assertIsNone(result["previous"])
        self.assertEqual(Path(result["path"]).read_bytes(), b"spool 1.0.0\n")
        self.assertEqual(self.app().run("recover", None)["status"], "ready")

    def interrupt(self, error):
        self.install("v1.0.0")
        self.release("v1.1.0")
        self.app().run("stage", self.tag)
        app = self.app()
        normal = updater.probe
        def fault(path, *args):
            if path == app.destination:
                raise error
            normal(path, *args)
        with patch.object(updater, "probe", side_effect=fault):
            with self.assertRaises(type(error)):
                app.run("install", self.tag)
        return app.destination

    def test_bad_health_check_restores_the_last_executable(self):
        path = self.interrupt(updater.Stop("changed"))
        self.assertEqual(path.read_bytes(), b"spool 1.0.0\n")
        state = self.app().run("status", None)
        self.assertTrue(state["managed"])
        self.assertFalse(state["pending"])

    def test_power_loss_recovers_without_a_call_or_reactivation(self):
        path = self.interrupt(PowerLoss())
        self.assertEqual(path.read_bytes(), b"spool 1.1.0\n")
        self.calls.clear()
        self.assertTrue(self.app().run("status", None)["pending"])
        with self.assertRaisesRegex(updater.Stop, "recovery_required"):
            self.app().run("install", self.tag)
        result = self.app().run("recover", None)
        self.assertEqual(result["status"], "recovered")
        self.assertEqual(path.read_bytes(), b"spool 1.0.0\n")
        self.assertFalse(self.calls)

    def test_recovery_refuses_a_foreign_replacement(self):
        path = self.interrupt(PowerLoss())
        path.write_bytes(b"unexpected")
        with self.assertRaisesRegex(updater.Stop, "recovery_conflict"):
            self.app().run("recover", None)
        self.assertEqual(path.read_bytes(), b"unexpected")
        self.assertTrue(self.app().run("status", None)["pending"])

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
        self.assertEqual((home / "spool").read_bytes(), b"spool 1.0.0\n")
        self.assertEqual((home / "spool-desktop").read_bytes(), b"app v1.0.0")

    def test_macos_crash_recovery_restores_both_binaries(self):
        self.kind, self.target = "desktop", updater.MAC
        destination = self.interrupt(PowerLoss())
        self.busy = True
        with self.assertRaisesRegex(updater.Stop, "desktop_running"):
            self.app().run("recover", None)
        self.busy = False
        self.assertEqual(self.app().run("recover", None)["status"], "recovered")
        self.assertEqual((destination / "Contents/MacOS/spool").read_bytes(), b"spool 1.0.0\n")
        self.assertEqual((destination / "Contents/MacOS/spool-desktop").read_bytes(), b"app v1.0.0")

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

    def test_recovery_of_a_first_install_with_no_previous_version(self):
        self.app().run("stage", None)
        app = self.app()
        normal = updater.probe
        def fault(path, *args):
            if path == app.destination:
                raise PowerLoss()
            normal(path, *args)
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
        with patch.object(updater, "execute", side_effect=[(0,b"gh version 2.90.1"),updater.Stop("attestation_failed")]):
            with self.assertRaisesRegex(updater.Stop, "attestation_failed"):
                self.app().run("stage", None)
        self.assertIsNone(self.app().run("status", None)["staged"])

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


if __name__ == "__main__":
    unittest.main()
