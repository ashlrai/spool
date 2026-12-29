"""Offline architecture and smoke-test wiring checks. No executable is launched."""

import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import plistlib
import runpy
import struct
import tempfile
import unittest
from unittest.mock import patch
import zipfile

spec = importlib.util.spec_from_file_location("desktop_bundle", Path(__file__).with_name("desktop_bundle.py"))
bundle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bundle)


HOSTS = [
    ("app", "aarch64-apple-darwin"), ("app", "x86_64-apple-darwin"),
    ("deb", "aarch64-unknown-linux-gnu"), ("deb", "x86_64-unknown-linux-gnu"),
    ("nsis", "aarch64-pc-windows-msvc"), ("nsis", "x86_64-pc-windows-msvc"),
]


def mach(cpu, filetype=2):
    return struct.pack("<8I", 0xFEEDFACF, cpu, 0, filetype, 1, 32, 0, 0) + bytes(32)


def universal(wide, arm_body, arm_offset=128):
    def entry(cpu, offset):
        if wide:
            return struct.pack(">IIQQII", cpu, 0, offset, 64, 6, 0)
        return struct.pack(">IIIII", cpu, 0, offset, 64, 6)

    head = struct.pack(">II", 0xCAFEBABF if wide else 0xCAFEBABE, 2)
    table = head + entry(0x0100000C, arm_offset) + entry(0x01000007, 192)
    return table.ljust(128, b"\0") + arm_body + mach(0x01000007)


def elf(cpu, filetype=3):
    return (b"\x7fELF\x02\x01\x01" + bytes(9) + struct.pack("<HHI", filetype, cpu, 1)
            + bytes(40))


def pe(cpu, width=0x20B, flags=2):
    dos = b"MZ" + bytes(58) + struct.pack("<I", 128)
    coff = struct.pack("<HHIIIHH", cpu, 1, 0, 0, 0, 240, flags)
    return dos + bytes(64) + b"PE\0\0" + coff + struct.pack("<H", width) + bytes(238)


def write(path, body):
    path.write_bytes(body)
    path.chmod(0o700)
    return path


def mac_archive(path, version):
    info = {"CFBundleExecutable": "spool-desktop", "CFBundleIdentifier": "ai.ashlr.spool",
            "CFBundlePackageType": "APPL", "CFBundleShortVersionString": version}
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("Spool.app/Contents/Info.plist", plistlib.dumps(info))
        for name in ("spool-desktop", "spool"):
            archive.writestr(f"Spool.app/Contents/MacOS/{name}", mach(0x0100000C))


class NativeTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.file = self.root / "spool.exe"
        self.version = json.loads((bundle.NATIVE / "tauri.conf.json").read_bytes())["version"]

    def test_platform_smoke_does_not_start_background_upkeep(self):
        verify = runpy.run_path(str(bundle.ROOT / "tests/platform_smoke.py"))["verify"]
        with patch.dict(os.environ, {"PATH": "tools"}, clear=True), \
                patch.object(bundle.subprocess, "run", side_effect=InterruptedError) as cli:
            with self.assertRaises(InterruptedError):
                verify(self.file, self.root)
            self.assertEqual(dict(os.environ), {"PATH": "tools"})
            self.assertEqual(cli.call_args.kwargs.get("env"), {"PATH": "tools", "SPOOL_FROM_APP": "1"})

    def test_six_native_hosts_only(self):
        self.assertEqual(set(bundle.TARGETS), {row[-1] for row in HOSTS})
        for kind, target in HOSTS:
            with self.subTest(target=target), patch.object(bundle.install, "host", return_value=target):
                self.assertEqual(bundle.native_target(kind), target)
                for other in bundle.TARGETS:
                    if target != other:
                        if (kind == "app" and target == "aarch64-apple-darwin"
                                and other == "x86_64-apple-darwin"):
                            self.assertEqual(bundle.native_target(kind, other), other)
                        else:
                            with self.assertRaises(ValueError):
                                bundle.native_target(kind, other)
                with self.assertRaises(ValueError):
                    bundle.native_target("app" if kind != "app" else "deb")
        with patch.object(bundle.install, "host", return_value=None):
            with self.assertRaises(ValueError):
                bundle.native_target("deb")

    def test_thin_images_must_match_cpu_format_and_width(self):
        bodies = [mach(0x0100000C), mach(0x01000007), elf(183), elf(62, 2), pe(0xAA64), pe(0x8664)]
        for body, (_, expected) in zip(bodies, HOSTS):
            with self.subTest(target=expected):
                bundle.check_executable(write(self.file, body), expected)
                for other in bundle.TARGETS:
                    if other != expected:
                        with self.assertRaises(ValueError):
                            bundle.check_executable(self.file, other)
        invalid = [
            b"MZ", bytes(64), mach(0x0100000C, 6), elf(183, 1),
            elf(62).replace(b"ELF\x02", b"ELF\x01"), elf(183).replace(b"\x02\x01", b"\x02\x02"),
            pe(0xAA64, 0x10B), pe(0x8664, flags=0x2002), pe(0xAA64)[:160],
            pe(0xA641), pe(0xA64E), pe(0x014C, 0x10B),
        ]
        for body in invalid:
            write(self.file, body)
            for target in bundle.TARGETS:
                with self.assertRaises(ValueError):
                    bundle.check_executable(self.file, target)

    def test_universal_executable_needs_an_in_bounds_matching_slice(self):
        arm, intel = HOSTS[0][-1], HOSTS[1][-1]
        for wide in (False, True):
            body = universal(wide, mach(0x0100000C))
            bundle.check_executable(write(self.file, body), arm)
            bundle.check_executable(self.file, intel)
            for invalid in [body[:-1], universal(wide, mach(0x01000007)),
                            universal(wide, mach(0x0100000C), 4096),
                            body[:4] + b"\xff" * 4 + body[8:]]:
                with self.assertRaises(ValueError):
                    bundle.check_executable(write(self.file, invalid), arm)

    def test_debian_control_architecture_required_before_extraction(self):
        package = self.root / "bundle/deb/spool.deb"
        package.parent.mkdir(parents=True)
        package.touch()
        launcher = self.root / "usr/share/applications/spool.desktop"
        launcher.parent.mkdir(parents=True)
        launcher.write_text("Exec=spool-desktop %U\n")
        binaries = self.root / "usr/bin"
        binaries.mkdir()
        for target, arch, machine in [("aarch64-unknown-linux-gnu", b"arm64", 183),
                                      ("x86_64-unknown-linux-gnu", b"amd64", 62)]:
            with patch.object(bundle.install, "host", return_value=target), \
                    patch.object(bundle, "run") as run, patch.object(bundle.install, "execute") as inspect:
                version = self.version.encode()
                run.side_effect = [version, b"all"]
                with self.assertRaisesRegex(ValueError, "Debian architecture"):
                    bundle.unpack("deb", self.root, self.root, target)
                self.assertEqual(run.call_count, 2)
                run.assert_called_with("dpkg-deb", "--field", package, "Architecture")
                app = write(binaries / "spool-desktop", elf(machine))
                engine = write(binaries / "spool", elf(machine))
                run.side_effect = [version, arch + b"\n", b""]
                inspect.side_effect = [(0, b"spool-desktop\n"), (0, version), (0, arch)]
                result = bundle.unpack("deb", self.root, self.root, target)
                self.assertEqual(result[:3], (package, app, engine))
                run.assert_called_with("dpkg-deb", "--extract", package, self.root)
                self.assertEqual(inspect.call_count, 3)

    def test_nsis_x86_shell_does_not_determine_installed_cpu(self):
        package = self.root / "bundle/nsis/Spool-setup.exe"
        package.parent.mkdir(parents=True)
        write(package, pe(0x014C, 0x10B))
        unpacked = self.root / "unpacked"
        unpacked.mkdir()
        for target, cpu, other in [("aarch64-pc-windows-msvc", 0xAA64, 0x8664),
                                   ("x86_64-pc-windows-msvc", 0x8664, 0xAA64)]:
            result = (0, f"NotSigned\r\n{self.version}.0\r\n".encode())
            with patch.object(bundle.install, "host", return_value=target), \
                    patch.dict(os.environ, {"SystemRoot": str(self.root)}), \
                    patch.object(bundle.shutil, "which", return_value="7z"), patch.object(bundle, "run") as run, \
                    patch.object(bundle.install, "execute", return_value=result) as inspect:
                app = write(unpacked / "spool-desktop.exe", pe(cpu))
                engine = write(unpacked / "spool.exe", pe(other))
                with self.assertRaisesRegex(ValueError, "architecture"):
                    bundle.unpack("nsis", self.root, unpacked, target)
                inspect.assert_not_called()
                write(engine, pe(cpu))
                files = bundle.unpack("nsis", self.root, unpacked, target)
                self.assertEqual(files[:3], (package, app, engine))
                run.assert_called_with("7z", "x", "-y", f"-o{unpacked}", package)
                self.assertEqual(inspect.call_count, 1)

    def test_macos_verifies_extracted_resource_seal_before_smoke(self):
        native = self.root / "bundle/macos/Spool.app"
        native.mkdir(parents=True)
        target = HOSTS[0][-1]
        output = self.root / "checked"
        with patch.object(bundle.install, "host", return_value=target), \
                patch.object(bundle, "run") as run, patch.object(bundle.subprocess, "run") as smoke:
            run.side_effect = [b"", b"", RuntimeError("unsealed resources")]
            with self.assertRaisesRegex(RuntimeError, "unsealed resources"):
                bundle.stage("app", self.root, output, target)
            archive = run.call_args_list[0].args[-1]
            unpacked = archive.parent / "unpacked"
            self.assertEqual(run.call_args_list[1].args, ("ditto", "-x", "-k", archive, unpacked))
            run.assert_called_with("/usr/bin/codesign", "--verify", "--deep", "--strict",
                                   unpacked / "Spool.app")
            smoke.assert_not_called()
            self.assertFalse(output.exists())

    def test_a_mac_build_says_how_it_is_signed_and_never_mixes_the_two_kinds(self):
        app, engine, cli = self.root / "Spool.app", self.root / "Spool.app/Contents/MacOS/spool", Path("cli")
        with patch.object(bundle.install, "mac_signature", return_value="local") as kind, \
                patch.object(bundle, "run") as run:
            self.assertIn("Signed locally", bundle.signature(app, engine, None))
            run.assert_not_called()
            kind.return_value = "developer_id"
            self.assertIn("notarized by Apple", bundle.signature(app, engine, cli))
            run.assert_called_once_with("/usr/bin/xcrun", "stapler", "validate", app)
            self.assertEqual([call.args for call in kind.call_args_list[-3:]],
                             [(app, "--deep"), (engine,), (Path.cwd() / "cli",)])
            run.side_effect = RuntimeError("no ticket")
            with self.assertRaisesRegex(RuntimeError, "no ticket"):
                bundle.signature(app, engine, cli)
            for odd in range(3):
                kind.side_effect = ["local" if place == odd else "developer_id" for place in range(3)]
                with self.assertRaisesRegex(ValueError, "signed differently"):
                    bundle.signature(app, engine, cli)

    def test_stage_checks_all_three_binaries_before_running_bundled_smoke(self):
        version = self.version
        desktop, engine, cli = [self.root / name for name in ("spool-desktop", "spool", "cli")]
        package = self.root / "Spool.app.zip"
        mac_archive(package, "wrong-version")
        output = self.root / "checked"
        with patch.object(bundle.install, "host", return_value=HOSTS[0][-1]), \
                patch.object(bundle, "macos", return_value=(package, self.root)), \
                patch.object(bundle, "run", return_value=f"spool {version}".encode()) as version_call, \
                patch.object(bundle.install, "mac_signature", return_value="local") as kind, \
                patch.object(bundle.subprocess, "run") as smoke, contextlib.redirect_stdout(io.StringIO()) as said:
            for path in (desktop, engine, cli):
                write(path, mach(0x0100000C))
            for path in (desktop, engine, cli):
                write(path, mach(0x01000007))
                with self.assertRaisesRegex(ValueError, "architecture"):
                    bundle.stage("app", self.root, output, HOSTS[0][-1], cli)
                self.assertFalse(output.exists())
                version_call.assert_not_called()
                smoke.assert_not_called()
                write(path, mach(0x0100000C))
            with self.assertRaisesRegex(ValueError, "updater rejected"):
                bundle.stage("app", self.root, output, HOSTS[0][-1], cli)
            smoke.assert_not_called()
            self.assertFalse(output.exists())
            mac_archive(package, version)
            kind.side_effect = ["local", "local", "developer_id"]
            with self.assertRaisesRegex(ValueError, "signed differently"):
                bundle.stage("app", self.root, output, HOSTS[0][-1], cli)
            version_call.assert_not_called()
            kind.side_effect = None
            bundle.stage("app", self.root, output, HOSTS[0][-1], cli)
            self.assertIn("Signed locally", said.getvalue())
            version_call.assert_called_once_with(engine, "--version")
            self.assertEqual(smoke.call_args.args[0][-2:], [bundle.ROOT / "tests/platform_smoke.py", engine])
            self.assertEqual((output / package.name).read_bytes(), package.read_bytes())
            # An older local source builder supplies neither optional flag.
            bundle.stage("app", self.root, self.root / "legacy")
            self.assertEqual(smoke.call_count, 2)


if __name__ == "__main__":
    unittest.main()
