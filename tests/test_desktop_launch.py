"""Synthetic packaging checks. No window, application or existing profile is opened."""

import ctypes
import errno
import importlib.util
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location("desktop_launch", Path(__file__).with_name("desktop_launch.py"))
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)


class DesktopTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parent)
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.host = {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted",
                     "RUNNER_OS": "Linux", "RUNNER_TEMP": temp.name, "SystemRoot": temp.name,
                     "APPDATA": temp.name, "LOCALAPPDATA": temp.name}

    def test_must_be_explicit_and_hosted(self):
        with self.assertRaisesRegex(RuntimeError, "--hosted-runner"):
            smoke.smoke("deb", self.root)
        for mismatch in ({"GITHUB_ACTIONS": ""}, {"RUNNER_ENVIRONMENT": "self-hosted"},
                         {"RUNNER_OS": "macOS"}, {"RUNNER_TEMP": "relative"}):
            with self.subTest(mismatch=mismatch), self.assertRaises(RuntimeError):
                smoke.hosted("deb", self.host | mismatch)
        self.assertEqual(smoke.hosted("deb", self.host), self.root)

    def test_existing_app_or_unreadable_process_list_blocks(self):
        with patch.object(subprocess, "run") as run, patch.dict(os.environ, self.host):
            for status in (0, 2):
                run.return_value.returncode = status
                with self.assertRaises(RuntimeError):
                    smoke.require_clean("deb")
            run.return_value.stdout = b'"SPOOL-Desktop.exe","483"'
            with self.assertRaisesRegex(RuntimeError, "another"):
                smoke.require_clean("nsis")

    def test_existing_native_profile_blocks(self):
        with (patch.object(subprocess, "run", return_value=Mock(returncode=1, stdout=b"")),
              patch.dict(os.environ, self.host), patch.object(Path, "home", return_value=self.root)):
            for kind, base in [("app", self.root / "Library/Application Support"), ("nsis", self.root)]:
                with self.subTest(kind=kind):
                    smoke.require_clean(kind)
                    profile = base / "ai.ashlr.spool"
                    profile.mkdir(parents=True)
                    with self.assertRaisesRegex(RuntimeError, "profile"):
                        smoke.require_clean(kind)
                    self.assertTrue(profile.exists())

    def test_environment_is_private(self):
        inherited = {"GITHUB_TOKEN": "secret", "DISPLAY": ":0", "DBUS_SESSION_BUS_ADDRESS": "other",
                     "XAUTHORITY": "other", "PATH": "other", "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": "unsafe"}
        with patch.dict(os.environ, self.host | inherited):
            for kind in smoke.OS:
                folder = self.root / kind
                folder.mkdir()
                env = smoke.profile(kind, folder)
                self.assertFalse(set(inherited.values()) & set(env.values()))
                self.assertTrue(Path(env["HOME"]).is_relative_to(folder))
                self.assertTrue(Path(env["TMPDIR"]).is_dir())
                if kind == "deb":
                    self.assertTrue(Path(env["XDG_DATA_HOME"]).is_relative_to(folder))
                if kind == "nsis":
                    self.assertTrue(Path(env["WEBVIEW2_USER_DATA_FOLDER"]).is_relative_to(folder))

    def test_waits_for_what_the_window_started_without_hiding_cleanup_errors(self):
        held = OSError()
        held.winerror = 32
        with (patch.object(tempfile, "TemporaryDirectory") as create, patch.object(smoke.time, "sleep")):
            area = create.return_value
            area.name = str(self.root)
            for busy in held, OSError(errno.ENOTEMPTY, "Directory not empty"):
                area.cleanup.reset_mock()
                area.cleanup.side_effect = [busy, None]
                with smoke.scratch(self.root) as path:
                    self.assertEqual(path, self.root)
                self.assertEqual(area.cleanup.call_count, 2)
                area.cleanup.side_effect = busy
                with self.assertRaises(OSError), smoke.scratch(self.root):
                    pass
            area.cleanup.side_effect = [PermissionError(errno.EACCES, "Permission denied"), None]
            with self.assertRaises(PermissionError), smoke.scratch(self.root):
                pass

    def test_checks_only_extracted_package(self):
        with (patch.object(smoke.bundle, "native_target", return_value="cpu"),
              patch.object(smoke, "require_clean"), patch.object(smoke, "launch") as launch,
              patch.object(smoke.bundle, "unpack") as unpack, patch("builtins.print"),
              patch.object(subprocess, "Popen") as popen):
            popen.return_value.wait.return_value = 0
            for kind, platform in smoke.OS.items():
                with self.subTest(kind=kind), patch.dict(os.environ, self.host | {"RUNNER_OS": platform}):
                    binaries = (self.root / "desktop", self.root / "engine")
                    unpack.return_value = (None, *binaries, {})
                    smoke.smoke(kind, self.root, hosted_runner=True)
                    self.assertEqual(unpack.call_args.args[:2], (kind, self.root))
                    self.assertEqual(unpack.call_args.args[3], "cpu")
                    self.assertFalse(unpack.call_args.args[2].exists())
                    if kind == "deb":
                        command = popen.call_args.args[0]
                        self.assertIn("/usr/bin/xvfb-run", command)
                        self.assertIn("/usr/bin/dbus-run-session", command)
                        self.assertEqual(command[command.index("-f") + 1],
                                         popen.call_args.kwargs["cwd"] / "tmp/Xauthority")
                        self.assertEqual(command[-2:], list(binaries))
                        self.assertTrue(popen.call_args.kwargs["start_new_session"])
                    else:
                        self.assertEqual(launch.call_args.args[2:4], binaries)

    def test_intel_package_opens_from_the_cross_target_folder(self):
        native = Path("/tmp/native-release")
        with patch.object(smoke.bundle, "NATIVE", Path("/checkout/desktop/src-tauri")), \
                patch.object(smoke.bundle.install, "host", return_value="aarch64-apple-darwin"):
            self.assertEqual(smoke.packaged("app", "aarch64-apple-darwin", None),
                             Path("/checkout/desktop/src-tauri/target/release"))
            self.assertEqual(smoke.packaged("app", "x86_64-apple-darwin", None),
                             Path("/checkout/desktop/src-tauri/target/x86_64-apple-darwin/release"))
            self.assertEqual(smoke.packaged("app", "x86_64-apple-darwin", native), native)

    def test_x11_requires_private_display_and_session_bus(self):
        auth = self.root / "tmp/Xauthority"
        display = {"DISPLAY": ":123", "XAUTHORITY": str(auth),
                   "DBUS_SESSION_BUS_ADDRESS": "unix:abstract=/tmp/dbus-123"}
        with patch.object(smoke, "launch") as launch, patch.object(Path, "cwd", return_value=self.root):
            for key in display:
                with patch.dict(os.environ, display | {key: ""}), self.assertRaises(RuntimeError):
                    smoke.linux_probe("a", "b")
            launch.assert_not_called()
            with patch.dict(os.environ, display):
                smoke.linux_probe("a", "b")
            launch.assert_called_once()

    def test_x11_requires_exact_pid_visible_main_window(self):
        tree = '  0x12 "Spool": ("spool-desktop" "Spool")  1440x920+0+0'
        owner = "_NET_WM_PID(CARDINAL) = 234\n"
        details = "  Width: 1440\n  Height: 920\n  Map State: IsViewable\n"
        for result in ([tree.replace("Spool", "Spool dev")],
                       [tree, owner + "0"], [tree, owner.replace("234", "1234")],
                       [tree, owner, details.replace("IsViewable", "IsUnmapped")],
                       [tree, owner, details.replace("1440", "300")]):
            self.assertIsNone(smoke.x11_window(234, Mock(side_effect=result)))
        self.assertEqual(smoke.x11_window(234, Mock(side_effect=[tree, owner, details])), "0x12")

    def test_windows_checks_owner_before_title(self):
        user = Mock()
        user.EnumWindows.side_effect = lambda visit, _: all(visit(handle, 0) for handle in [1, 2, 3])
        user.GetWindowThreadProcessId.side_effect = lambda h, out: setattr(out._obj, "value", 4 if h == 1 else 5)
        user.IsWindowVisible.side_effect = lambda h: h != 2
        user.IsIconic.return_value = False

        def title(handle, text, size):
            self.assertEqual(handle, 3)
            text.value = "Spool"
            return len(text.value)

        def rect(handle, out):
            out._obj.right = 1440
            out._obj.bottom = 900
            return True

        user.GetWindowTextW.side_effect = title
        user.GetWindowRect.side_effect = rect
        with (patch.object(ctypes, "WinDLL", return_value=user, create=True),
              patch.object(ctypes, "WINFUNCTYPE", return_value=lambda func: func, create=True)):
            self.assertEqual(smoke.windows_window(5), 3)
            user.GetWindowTextW.assert_called_once()
            user.IsIconic.return_value = True
            self.assertIsNone(smoke.windows_window(5))

    def test_engine_requires_an_open_event(self):
        monitor = object.__new__(smoke.EngineOpen)
        monitor.fd = 23
        monitor.seen = False
        with patch.object(os, "read", side_effect=[BlockingIOError(), struct.pack("iIII", 1, 0x8000, 0, 0),
                                                 struct.pack("iIII", 1, 0x20, 0, 0)]):
            self.assertFalse(monitor.opened())
            self.assertFalse(monitor.opened())
            self.assertTrue(monitor.opened())
            self.assertTrue(monitor.opened())

    def test_window_must_be_stable_after_engine_open(self):
        now = 0

        def advance(delay):
            nonlocal now
            now += delay

        proc = Mock(pid=5)
        proc.poll.return_value = None
        observer = Mock()
        observer.opened.side_effect = lambda: now >= 1
        with (patch.object(smoke.time, "monotonic", side_effect=lambda: now),
              patch.object(smoke.time, "sleep", side_effect=advance)):
            smoke.wait_ready(proc, lambda _: 1 if now < 2 else 2, observer)
            self.assertGreaterEqual(now, 4)
            observer.opened.side_effect = lambda: False
            with self.assertRaisesRegex(RuntimeError, "engine"):
                smoke.wait_ready(proc, lambda _: 1, observer)
            with self.assertRaisesRegex(RuntimeError, "window"):
                smoke.wait_ready(proc, lambda _: None)
            proc.poll.return_value = 1
            with self.assertRaisesRegex(RuntimeError, "exited"):
                smoke.wait_ready(proc, lambda _: 1)

    def test_failure_reaps_only_child_and_closes_observer(self):
        with (patch.object(smoke, "require_clean"), patch.object(smoke, "window_probe"),
              patch.object(smoke, "EngineOpen") as observer, patch.object(subprocess, "Popen") as start,
              patch.object(smoke, "wait_ready", side_effect=RuntimeError("failed"))):
            process = start.return_value
            process.poll.return_value = None
            process.wait.side_effect = [subprocess.TimeoutExpired("child", 5), 0]
            with self.assertRaisesRegex(RuntimeError, "failed"):
                smoke.launch("deb", self.root, "desktop", "engine", {})
            process.terminate.assert_called_once()
            process.kill.assert_called_once()
            self.assertEqual(process.wait.call_count, 2)
            observer.return_value.close.assert_called_once()

    def test_startup_failure_reports_the_desktop_error(self):
        def crash(command, **options):
            options["stderr"].write(b"x" * 9000 + b"\nthread 'main' panicked: could not start Spool\n")
            return Mock(poll=Mock(return_value=101), returncode=101, pid=5)

        with (patch.object(smoke, "require_clean"), patch.object(smoke, "window_probe"),
              patch.object(subprocess, "Popen", side_effect=crash)):
            with self.assertRaises(RuntimeError) as caught:
                smoke.launch("nsis", self.root, "desktop", "engine", {})
        message = str(caught.exception)
        self.assertIn("exited during startup (101)", message)
        self.assertIn("could not start Spool", message)
        self.assertLess(len(message), 5000)

    def test_silent_startup_failure_says_so(self):
        with (patch.object(smoke, "require_clean"), patch.object(smoke, "window_probe"),
              patch.object(subprocess, "Popen", return_value=Mock(poll=Mock(return_value=1), returncode=1, pid=5))):
            with self.assertRaisesRegex(RuntimeError, "no error output"):
                smoke.launch("nsis", self.root, "desktop", "engine", {})


if __name__ == "__main__":
    unittest.main()
