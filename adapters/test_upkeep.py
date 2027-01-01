"""Offline fixtures only. No package manager, updater, account or user installation."""

import contextlib
from concurrent.futures import TimeoutError as FutureTimeout
import io
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

import upkeep as u


class UpkeepTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.home = self.root / "home"
        self.bin = self.home / ".local/bin"
        self.bin.mkdir(parents=True)
        self.brew = self.root / "brew"
        self.paths = patch.multiple(
            u,
            PLATFORM="macos",
            HOME=self.home,
            MAC_APPS=self.root / "Applications",
            BREW_ROOTS=(self.brew,),
        )
        self.paths.start()
        self.addCleanup(self.paths.stop)
        env = patch.dict(os.environ, {"PATH": str(self.bin), "HOME": str(self.home)}, clear=True)
        env.start()
        self.addCleanup(env.stop)
        self.claude = u.Install("claude", "2.1.345", "native", self.bin / "claude")
        self.grok = u.Install("grok", "1.0.112", "native", self.bin / "grok")

    def cli(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            u.main(list(args))
        text = out.getvalue()
        self.assertLess(len(text), 16384)
        self.assertNotIn("PRIVATE", text)
        data = json.loads(text)
        self.assertEqual(set(data), {"version", "platform", "observed_at", "tools"})
        self.assertEqual(data["version"], 1)
        for row in data["tools"].values():
            self.assertEqual(set(row) - {"since"}, {"manager", "current", "available", "state", "detail"})
        return data["tools"]

    def test_invalid_apply_requests_do_nothing_and_never_echo_input(self):
        for args in (
            ["--apply"],
            ["--apply", "--tool", "claude", "--tool", "grok"],
            ["--tool", "PRIVATE"],
            ["--tool", "grok", "--expect-current", "1.0.116", "--expect-available", "1.0.117"],
            ["--apply", "--tool", "grok", "--expect-current", "1.0.116"],
            ["--apply", "--tool", "grok", "--expect-current", "1.0.116", "--expect-available", "--PRIVATE"],
            ["--apply", "--tool", "codex", "--expect-current", "0.1.0", "--expect-available", "1;PRIVATE"],
            ["--app", "--tool", "claude"],
            ["--now", "--tool", "grok-bot"],
        ):
            err = io.StringIO()
            with (
                self.subTest(args=args),
                patch.object(u, "discover") as load,
                contextlib.redirect_stderr(err),
                self.assertRaises(SystemExit) as exc,
            ):
                u.main(args)
            self.assertEqual(exc.exception.code, 2)
            self.assertNotIn("PRIVATE", err.getvalue())
            load.assert_not_called()

    def test_refused_apply_requests_say_what_to_correct(self):
        pair = "--expect-current and --expect-available together with --apply"
        for args, advice in (
            (["--apply"], "exactly one --tool"),
            (["--apply", "--tool", "claude", "--tool", "grok"], "exactly one --tool"),
            (["--apply", "--tool", "grok", "--expect-current", "1.0.116"], pair),
            (
                ["--tool", "grok", "--expect-current", "1.0.116", "--expect-available", "1.0.117"],
                pair,
            ),
            (["--now", "--tool", "grok-bot"], "--now together with --apply"),
        ):
            err = io.StringIO()
            with (
                self.subTest(args=args),
                contextlib.redirect_stderr(err),
                self.assertRaises(SystemExit) as exc,
            ):
                u.parse(args)
            self.assertEqual(exc.exception.code, 2)
            self.assertIn("Nothing was updated.", err.getvalue())
            self.assertIn(advice, err.getvalue())

    def test_invalid_expected_versions_name_the_rejected_option(self):
        for args, problem in (
            (
                ["--apply", "--tool", "codex", "--expect-current", "", "--expect-available", "0.2.0"],
                "The --expect-current value is not a valid version for this tool.",
            ),
            (
                ["--apply", "--tool", "codex", "--expect-current", "0.1.0", "--expect-available="],
                "The --expect-available value is not a valid version for this tool.",
            ),
            (
                ["--apply", "--tool", "codex", "--expect-current", "v0.1.0", "--expect-available", "0.2.0"],
                "The --expect-current value is not a valid version for this tool.",
            ),
            (
                ["--apply", "--tool", "codex", "--expect-current", "0.1.0", "--expect-available", "1;PRIVATE"],
                "The --expect-available value is not a valid version for this tool.",
            ),
        ):
            err = io.StringIO()
            with (
                self.subTest(args=args),
                contextlib.redirect_stderr(err),
                self.assertRaises(SystemExit) as exc,
            ):
                u.parse(args)
            self.assertEqual(exc.exception.code, 2)
            self.assertNotIn("PRIVATE", err.getvalue())
            self.assertIn("Nothing was updated.", err.getvalue())
            self.assertIn(problem, err.getvalue())
            self.assertIn("Copy the version from --check.", err.getvalue())

    def test_now_does_not_delay_a_command_line_update(self):
        newer = u.Install("claude", "2.1.346", "native", self.claude.path)
        updated = u.report("updated", "verified", newer, "2.1.346")
        with (
            patch.object(u, "discover", return_value=self.claude),
            patch.object(u, "release", return_value="2.1.346"),
            patch.object(u, "process_images", return_value=["/usr/bin/python3"]),
            patch.object(u, "apply", return_value=updated) as update,
        ):
            row = self.cli("--apply", "--now", "--tool", "claude")["claude"]
        update.assert_called_once_with(self.claude, "2.1.346")
        self.assertEqual(row["state"], "updated")

    def test_invalid_cli_arguments_confirm_no_update_and_point_to_help(self):
        for args in (["--tool", "PRIVATE"], ["--app", "--tool", "claude"]):
            err = io.StringIO()
            with (
                self.subTest(args=args),
                contextlib.redirect_stderr(err),
                self.assertRaises(SystemExit) as exc,
            ):
                u.parse(args)
            self.assertEqual(exc.exception.code, 2)
            self.assertNotIn("PRIVATE", err.getvalue())
            self.assertIn("Nothing was updated.", err.getvalue())
            self.assertIn("--help for valid options and tool names", err.getvalue())

    def test_invalid_cli_arguments_name_the_rejected_part(self):
        for args, problem in (
            (["--tool", "PRIVATE"], "The --tool value is not one of the supported tool names."),
            (["--app"], "An option or positional value is not part of this command."),
            (["--check=true"], "The --check option takes no value."),
            (["--now=PRIVATE"], "The --now option takes no value."),
            (
                ["--apply=false", "--tool", "codex"],
                "The --apply option takes no value. Include it for true or omit it for false.",
            ),
            (
                ["--claude-channel", "beta"],
                "The --claude-channel value is neither latest nor stable.",
            ),
        ):
            err = io.StringIO()
            with (
                self.subTest(args=args),
                contextlib.redirect_stderr(err),
                self.assertRaises(SystemExit) as exc,
            ):
                u.parse(args)
            self.assertEqual(exc.exception.code, 2)
            self.assertNotIn("PRIVATE", err.getvalue())
            self.assertIn(problem, err.getvalue())
            self.assertIn("Run with --help for valid options and tool names.", err.getvalue())

    def test_missing_cli_values_name_the_option_and_next_step(self):
        for args, problem in (
            (["--tool"], "The --tool option is missing its value."),
            (["--expect-current"], "The --expect-current option is missing its value."),
            (["--expect-available"], "The --expect-available option is missing its value."),
            (["--claude-channel"], "The --claude-channel option is missing its value."),
        ):
            err = io.StringIO()
            with (
                self.subTest(args=args),
                contextlib.redirect_stderr(err),
                self.assertRaises(SystemExit) as exc,
            ):
                u.parse(args)
            self.assertEqual(exc.exception.code, 2)
            self.assertIn(problem, err.getvalue())
            self.assertIn("Add a value or remove the option.", err.getvalue())
            self.assertIn("Run with --help for valid options and tool names.", err.getvalue())

    def test_help_explains_apply_expectations_and_claude_channel(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), self.assertRaises(SystemExit) as exc:
            u.parse(["--help"])
        self.assertEqual(exc.exception.code, 0)
        text = " ".join(out.getvalue().split())
        self.assertIn("Require this installed version from --check before --apply", text)
        self.assertIn("Require this target version from --check before --apply", text)
        self.assertIn("(default: the one in its settings, or else latest)", text)
        self.assertNotIn("app launches, or restarts", text)
        self.assertIn("Use --check without --apply to preview updates.", text)
        self.assertIn(
            "For insufficient_space, free up space on the volume that holds the app or launcher. "
            "Retry when it has more than 2816 MiB free.",
            text,
        )
        self.assertIn(
            "If --apply reports update_unconfirmed, the new version may already be installed. "
            "Run --check without --apply and compare current with the requested version before retrying.",
            text,
        )
        self.assertIn("If --check reports restart_to_update, the Mac app has downloaded an update.", text)
        self.assertIn("When the app is idle, --apply can quit and reopen it without --now.", text)
        self.assertIn(
            "For used_elsewhere, a program from the app bundle is running separately. "
            "Wait for that program to finish before retrying.",
            text,
        )
        self.assertIn(
            "For busy_inside, the app or one of its subprocesses started recently. "
            "Retry when all have run for at least 15 minutes.",
            text,
        )
        self.assertIn(
            "If upkeep cannot read idle time (idle_unknown) or see the app (desktop_unseen) "
            "over SSH, retry from a terminal on the Mac's desktop.",
            text,
        )
        self.assertEqual(text.count("For used_elsewhere,"), 1)
        self.assertIn(
            "For app_stays_open, the app did not quit in time. Save your work and quit the app normally. "
            "Run --check without --apply before retrying.",
            text,
        )
        self.assertIn("Even with --now, upkeep will not quit the app that launched it.", text)
        self.assertIn("For asked_from_inside, retry from a terminal outside the app.", text)
        self.assertIn(
            "For person_at_work, retry after 5 minutes without keyboard or pointer input.", text
        )
        self.assertIn(
            "For app_in_front, switch to another app and leave the Mac idle for 5 minutes before retrying.",
            text,
        )

    def test_inventory_is_local_only_and_unexpected_errors_stay_private(self):
        def lookup(tool, _):
            if tool == "grok":
                raise OSError("PRIVATE_PATH")
            return self.claude if tool == "claude" else None

        with (
            patch.object(u, "discover", side_effect=lookup),
            patch.object(u, "public") as fetch,
            patch.object(u, "command") as invoke,
        ):
            rows = self.cli()
        self.assertEqual(tuple(rows), u.NAMES)
        self.assertEqual(rows["claude"]["state"], "installed")
        self.assertEqual(rows["grok"]["state"], "unknown")
        self.assertEqual(rows["codex"]["state"], "missing")
        fetch.assert_not_called()
        invoke.assert_not_called()

    def test_cli_expectations_are_checked_before_any_mutation(self):
        for before, after in [("2.1.344", "2.1.346"), ("2.1.345", "2.1.347")]:
            with (
                patch.object(u, "discover", return_value=self.claude),
                patch.object(u, "release", return_value="2.1.346"),
                patch.object(u, "apply") as update,
            ):
                r = self.cli(
                    "--tool", "claude", "--apply", "--expect-current", before, "--expect-available", after
                )
            self.assertEqual(r["claude"]["detail"], "plan_changed")
            update.assert_not_called()

    def test_latest_stable_pins_and_inherited_disable(self):
        with patch.object(u, "public", return_value=b"2.1.352") as release:
            target = u.release(self.claude, "stable", self.root)
        release.assert_called_once_with("downloads.claude.ai", "/claude-code-releases/stable")
        cmd, env = u.prepare(self.claude, target, self.root)
        self.assertEqual(cmd, [self.claude.path, "install", "2.1.352"])
        self.assertEqual(env, {"HOME": str(self.home)})
        with patch.dict(os.environ, {"DISABLE_UPDATES": "1"}), self.assertRaises(u.Refusal):
            u.prepare(self.claude, target, self.root)
        with patch.dict(os.environ, {"DISABLE_UPDATES": "1"}), self.assertRaises(u.Refusal):
            u.prepare(self.grok, "1.0.116", self.root)
        for target in ("2.1.345", "2.1.1", "3.0.1"):
            with self.assertRaises(u.Refusal):
                u.prepare(self.claude, target, self.root)

    def test_cask_checks_skip_claude_settings(self):
        settings = self.home / ".claude/settings.json"
        settings.parent.mkdir()
        settings.write_text('{"autoUpdatesChannel": "stable"}')

        def lookup(tool, _):
            return u.Install(tool, "2.1.345", "homebrew-cask", self.brew / "bin" / tool, self.brew)

        with (
            patch.object(u, "discover", side_effect=lookup),
            patch.object(u, "catalog", return_value={"version": "2.1.345"}),
            patch.object(u, "bounded", wraps=u.bounded) as read,
        ):
            rows = self.cli("--check", "--tool", "claude", "--tool", "agy", "--tool", "devin")
        self.assertEqual({row["state"] for row in rows.values()}, {"current"})
        read.assert_not_called()

    def test_claude_stays_in_the_channel_that_its_settings_name(self):
        settings, other = self.home / ".claude/settings.json", self.root / "elsewhere"
        settings.parent.mkdir()
        other.mkdir()

        def asked(*words):
            with (
                patch.object(u, "discover", return_value=self.claude),
                patch.object(u, "public", return_value=b"2.1.345") as release,
            ):
                self.cli("--check", "--tool", "claude", *words)
            return release.call_args.args[1].rsplit("/", 1)[1]

        self.assertEqual(asked(), "latest")
        settings.write_text('{"autoUpdatesChannel": "stable"}')
        self.assertEqual(asked(), "stable")
        self.assertEqual(asked("--claude-channel", "latest"), "latest", "whoever says it here means it")
        settings.rename(other / "settings.json")
        if os.name != "nt":
            settings.symlink_to(other / "settings.json")
            self.assertEqual(asked(), "stable", "a link to where somebody keeps it")
            settings.unlink()
        with patch.dict(os.environ, {"CLAUDE_CONFIG_DIR": str(other)}):
            self.assertEqual(asked(), "stable")
        settings.write_text("PRIVATE, and no JSON")
        self.assertEqual(asked(), "latest")

    def test_an_update_that_loads_itself_gets_as_long_as_one_that_spool_loads(self):
        newer = u.Install("claude", "2.1.354", "native", self.claude.path)
        with (
            patch.object(u, "process_images", return_value=["/usr/bin/python3"]),
            patch.object(u, "discover", side_effect=[self.claude, newer]),
            patch.object(u, "command") as launch,
        ):
            self.assertEqual(u.apply(self.claude, "2.1.354")["state"], "updated")
        # 230 MB with 6 Mbit/s.
        self.assertGreater(launch.call_args.kwargs["timeout"], 230 * 8 / 6)

    def test_disabling_updates_still_allows_read_only_checks(self):
        with (
            patch.dict(os.environ, {"DISABLE_UPDATES": "1"}),
            patch.object(u, "discover", return_value=self.claude),
            patch.object(u, "release", return_value="2.1.346"),
            patch.object(u, "process_images", return_value=["/usr/bin/python3"]),
        ):
            row = self.cli("--check", "--tool", "claude")["claude"]
        self.assertEqual(
            (row["state"], row["available"], row["detail"]),
            ("available", "2.1.346", "newer_release"),
        )

    @unittest.skipIf(os.name == "nt", "macOS app layouts")
    def test_disabling_updates_still_allows_read_only_native_package_checks(self):
        app = self.bundle(u.MAC_APPS / "Claude.app", "claude-desktop", "19.1.0")
        app.parent.chmod(0o755)
        app.chmod(0o755)
        with (
            patch.dict(os.environ, {"DISABLE_UPDATES": "1"}),
            patch.object(u, "release", return_value="19.2.0"),
            patch.object(u, "process_images", return_value=["/usr/bin/python3"]),
            patch.object(u, "command", return_value=b"Enrolled via DEP: No\nMDM enrollment: No"),
            patch.object(u, "verify"),
            patch.object(u, "apply") as update,
        ):
            checked = self.cli("--check", "--tool", "claude-desktop")["claude-desktop"]
            applied = self.cli("--apply", "--tool", "claude-desktop")["claude-desktop"]
        self.assertEqual(
            (checked["state"], checked["available"], checked["detail"]),
            ("available", "19.2.0", "newer_release"),
        )
        self.assertEqual((applied["state"], applied["detail"]), ("blocked", "updates_disabled"))
        update.assert_not_called()

    @unittest.skipIf(os.name == "nt", "macOS app layouts")
    def test_dangling_app_store_receipt_link_blocks_native_updates(self):
        app = self.bundle(u.MAC_APPS / "Claude.app", "claude-desktop", "19.1.0")
        app.parent.chmod(0o755)
        app.chmod(0o755)
        install = u.mac_app("claude-desktop")
        with patch.object(u, "command", return_value=b"Enrolled via DEP: No\nMDM enrollment: No"):
            u.mac_policy(install, self.root)
            (app / "Contents/_MASReceipt").symlink_to(self.root / "PRIVATE")
            with self.assertRaisesRegex(u.Refusal, "managed_installation"):
                u.mac_policy(install, self.root)

    @unittest.skipIf(os.name == "nt", "POSIX symlinks")
    def test_dangling_cask_folder_blocks_native_updates_without_checking_its_target(self):
        app = self.bundle(u.MAC_APPS / "Claude.app", "claude-desktop", "19.1.0")
        app.parent.chmod(0o755)
        app.chmod(0o755)
        install = u.mac_app("claude-desktop")
        folder = self.brew / "Caskroom" / install.package
        folder.parent.mkdir(parents=True)
        folder.symlink_to(self.root / "PRIVATE")
        with (
            patch.object(u, "command", return_value=b"Enrolled via DEP: No\nMDM enrollment: No"),
            patch.object(Path, "is_dir", autospec=True, side_effect=Path.is_dir) as directory,
            patch.object(Path, "exists", autospec=True, side_effect=Path.exists) as exists,
        ):
            with self.assertRaisesRegex(u.Refusal, "manager_version_mismatch"):
                u.mac_app(install.tool)
            with self.assertRaisesRegex(u.Refusal, "manager_version_mismatch"):
                u.mac_policy(install, self.root)
        directory.assert_not_called()
        exists.assert_not_called()

    def test_claude_release_version_is_read_to_end(self):
        with patch.object(u.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.read.side_effect = [b"2.1.34", b"6", b""]
            actual = u.release(self.claude, "stable", self.root)
            self.assertEqual(actual, "2.1.346")

    def test_non_ascii_claude_release_is_refused_as_invalid_version(self):
        with (
            patch.object(u, "discover", return_value=self.claude),
            patch.object(u, "public", return_value=b"\xff"),
        ):
            row = self.cli("--check", "--tool", "claude")["claude"]
        self.assertEqual((row["state"], row["detail"]), ("blocked", "invalid_version"))

    def test_grok_can_name_its_channel_behind_the_version(self):
        for line in (b"grok 1.0.116", b"grok 1.0.116 (d45bc0d81417)", b"grok 1.0.116 (d45bc0d81417) [stable]"):
            self.assertEqual(u.probe_version("grok", line), "1.0.116")
        with self.assertRaises(u.Refusal):
            u.probe_version("grok", b"grok 1.0.116 [stable] beside something else")

    def test_non_ascii_version_probe_is_refused_as_invalid_version(self):
        with (
            patch.object(u, "command", return_value=b"\xff"),
            self.assertRaisesRegex(u.Refusal, "invalid_version"),
        ):
            u.probed("claude", self.claude.path, self.root)

    def test_bounded_checks_each_metadata_file_once_before_opening(self):
        paths = [self.root / f"package-{i}.json" for i in range(30)]
        for path in paths:
            path.write_bytes(b"{}")
        with (
            patch.object(Path, "lstat", autospec=True, side_effect=Path.lstat) as check,
            patch.object(Path, "is_file", autospec=True, side_effect=Path.is_file) as regular,
        ):
            for path in paths:
                self.assertEqual(u.bounded(path), b"{}")
        self.assertEqual([call.args[0] for call in check.call_args_list], paths)
        regular.assert_not_called()
        with self.assertRaisesRegex(u.Refusal, "identity_mismatch"):
            u.bounded(self.root / "missing.json")

    def test_bounded_refuses_a_replacement_file_before_reading(self):
        path = self.root / "package.json"
        other = self.root / "other.json"
        path.write_bytes(b"{}")
        other.write_bytes(b"[]")
        with (
            other.open("rb") as file,
            patch.object(Path, "open", return_value=contextlib.nullcontext(file)),
        ):
            with self.assertRaisesRegex(u.Refusal, "identity_mismatch"):
                u.bounded(path)
            self.assertEqual(file.tell(), 0)

    def test_bounded_skips_oversized_local_metadata(self):
        path = self.root / "package.json"
        data = b"x" * u.LIMIT
        path.write_bytes(data)
        self.assertEqual(u.bounded(path), data)
        at_limit = path.stat()
        path.write_bytes(data + b"x")
        with (
            path.open("rb") as file,
            patch.object(Path, "open", return_value=contextlib.nullcontext(file)),
        ):
            with self.assertRaisesRegex(u.Refusal, "identity_mismatch"):
                u.bounded(path)
            self.assertEqual(file.tell(), 0)
            # The file can grow between the size check and the read.
            with patch.object(os, "fstat", return_value=at_limit), self.assertRaises(u.Refusal):
                u.bounded(path)
            self.assertEqual(file.tell(), u.LIMIT + 1)

    def test_metadata_skips_a_body_known_to_exceed_the_limit(self):
        class Response(io.BytesIO):
            @property
            def length(self):
                return self.getbuffer().nbytes - self.tell()

        data = b"x" * u.LIMIT
        self.assertEqual(u.read_metadata(Response(data)), data)
        response = Response(data + b"x")
        with self.assertRaisesRegex(u.Refusal, "release_unavailable"):
            u.read_metadata(response)
        self.assertEqual(response.tell(), 0)

    def test_public_refuses_body_closed_before_content_length(self):
        with patch.object(u.http.client, "HTTPSConnection") as http:
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.length = 7
            response.read.side_effect = [b"2.1.34", b""]
            with self.assertRaises(u.Refusal):
                u.public("downloads.claude.ai", "/claude-code-releases/stable")

    def test_refused_slow_or_dropped_connections_are_named(self):
        failures = (ConnectionRefusedError, TimeoutError, u.http.client.RemoteDisconnected)
        for failure in failures:
            with self.subTest(failure=failure.__name__):
                with patch.object(u.http.client, "HTTPSConnection") as http:
                    http.return_value.request.side_effect = failure("PRIVATE")
                    with self.assertRaisesRegex(u.Refusal, "release_unavailable"):
                        u.public("downloads.claude.ai", "/claude-code-releases/stable")
                    http.return_value.close.assert_called_once()
                with patch.object(u.http.client, "HTTPSConnection") as http:
                    response = http.return_value.getresponse.return_value
                    response.status = 200
                    response.getheader.return_value = "3"
                    response.read.side_effect = failure("PRIVATE")
                    source = ("downloads.claude.ai", "/fake.zip", "d" * 64)
                    with self.assertRaisesRegex(u.Refusal, "release_unavailable"):
                        u.fetch_package(source, self.root / failure.__name__, u.time.monotonic() + 10)
                    http.return_value.close.assert_called_once()
        with (
            patch.object(u, "discover", return_value=self.claude),
            patch.object(u.http.client, "HTTPSConnection") as http,
        ):
            http.return_value.getresponse.side_effect = u.http.client.RemoteDisconnected("PRIVATE")
            row = self.cli("--check", "--tool", "claude")["claude"]
        self.assertEqual((row["state"], row["detail"]), ("blocked", "release_unavailable"))

    def test_grok_validates_local_identity_channel_and_native_version(self):
        row = {
            "installer": "internal",
            "channel": "stable",
            "currentVersion": "1.0.112",
            "latestVersion": "1.0.116",
            "updateAvailable": True,
            "error": None,
        }
        with patch.object(u, "command", return_value=json.dumps(row).encode()) as probe:
            target = u.release(self.grok, "latest", self.root)
        self.assertEqual(probe.call_args.args[0][1:], ["--no-auto-update", "update", "--check", "--json"])
        cmd, _ = u.prepare(self.grok, target, self.root)
        self.assertEqual(cmd[1:], ["--no-auto-update", "update", "--version", "1.0.116"])
        for changes in (
            {"installer": "brew"},
            {"channel": "alpha"},
            {"error": "PRIVATE"},
            {"currentVersion": "1.0.99"},
            {"updateAvailable": 1},
            {"latestVersion": "2.0.1"},
            {"latestVersion": "../../../PRIVATE"},
        ):
            with (
                patch.object(u, "command", return_value=json.dumps(dict(row, **changes)).encode()),
                self.assertRaises(u.Refusal),
            ):
                u.prepare(self.grok, u.release(self.grok, "latest", self.root), self.root)

    @unittest.skipIf(os.name == "nt", "POSIX native symlinks")
    def test_grok_downloads_before_and_after_a_native_update(self):
        folder = self.home / ".grok/downloads"
        folder.mkdir(parents=True)
        alias = self.home / ".grok/bin/grok"
        alias.parent.mkdir()
        self.grok.path.symlink_to(alias)
        for name in ("grok-macos-aarch64", "grok-1.0.116-macos-aarch64"):
            binary = folder / name
            binary.touch()
            alias.symlink_to(Path("../downloads") / name)
            with patch.object(u, "signed"), patch.object(u, "probed", return_value="1.0.116"):
                self.assertEqual(u.discover("grok", self.root).current, "1.0.116")
            if name.startswith("grok-1"):
                with (
                    patch.object(u, "signed"),
                    patch.object(u, "probed", return_value="1.0.112"),
                    self.assertRaises(u.Refusal),
                ):
                    u.discover("grok", self.root)
            alias.unlink()

    @unittest.skipIf(os.name == "nt", "POSIX native symlinks")
    def test_grok_in_its_own_bin_folder_is_the_maker_layout(self):
        folder = self.home / ".grok/downloads"
        folder.mkdir(parents=True)
        binary = folder / "grok-macos-aarch64"
        binary.touch()
        binary.chmod(0o755)
        alias = self.home / ".grok/bin/grok"
        alias.parent.mkdir()
        alias.symlink_to(Path("../downloads/grok-macos-aarch64"))
        with (
            patch.dict(os.environ, {"PATH": str(alias.parent)}),
            patch.object(u, "signed"),
            patch.object(u, "probed", return_value="1.0.116"),
        ):
            found = u.discover("grok", self.root)
        self.assertEqual((found.current, found.manager, found.path), ("1.0.116", "native", alias))

    @unittest.skipIf(os.name == "nt", "POSIX native symlinks")
    def test_grok_unified_agent_host_layout_is_the_maker_layout(self):
        folder = self.home / ".grok/downloads"
        folder.mkdir(parents=True)
        binary = folder / "agent-host-1.0.116-macos-aarch64"
        binary.touch()
        binary.chmod(0o755)
        host = self.home / ".grok/bin/agent-host"
        host.parent.mkdir()
        host.symlink_to(Path("../downloads") / binary.name)
        alias = host.with_name("grok")
        alias.symlink_to("agent-host")
        self.grok.path.symlink_to(alias)
        with patch.object(u, "signed"), patch.object(u, "probed", return_value="1.0.116"):
            found = u.discover("grok", self.root)
        self.assertEqual((found.current, found.manager), ("1.0.116", "native"))
        with (
            patch.object(u, "process_images", return_value=[binary.name]),
            self.assertRaisesRegex(u.Refusal, "process_running"),
        ):
            u.ensure_stopped(found, self.root)
        with patch.object(u, "process_images", return_value=[str(self.root / binary.name)]):
            u.ensure_stopped(found, self.root)

    @unittest.skipIf(os.name == "nt", "POSIX native binaries")
    def test_lms_commit_only_version_says_how_to_update(self):
        folder = self.home / ".lmstudio/bin"
        folder.mkdir(parents=True)
        exe = folder / "lms"
        exe.write_text("#!/bin/sh\necho 'CLI commit: abcdef0'\n")
        exe.chmod(0o755)
        with patch.dict(os.environ, {"PATH": str(folder)}), patch.object(u, "signed"):
            row = self.cli("--check", "--tool", "lms")["lms"]
        self.assertEqual((row["state"], row["detail"]), ("manual", "update_lms_with_lm_studio"))
        self.assertIsNone(row["current"])

    def test_lmstudio_ahead_of_its_cask_receipt_uses_the_app_updater(self):
        self.bundle(u.MAC_APPS / "LM Studio.app", "lm-studio", "0.4.32+3")
        (self.brew / "Caskroom/lm-studio/0.4.31,2").mkdir(parents=True)
        with patch.object(u, "release", return_value="0.4.33+1"):
            row = self.cli("--check", "--tool", "lm-studio")["lm-studio"]
        self.assertEqual(
            (row["state"], row["detail"], row["manager"], row["current"]),
            ("manual", "use_vendor_updater", "app", "0.4.32+3"),
        )

    def test_lmstudio_converts_the_installed_version_once_for_old_receipts(self):
        self.bundle(u.MAC_APPS / "LM Studio.app", "lm-studio", "0.4.32+3")
        for index in range(30):
            (self.brew / f"Caskroom/lm-studio/0.4.{index},2").mkdir(parents=True)
        with patch.object(u, "number", wraps=u.number) as convert:
            found = u.mac_app("lm-studio")
        self.assertEqual(found.manager, "app")
        calls = [call.args[0] for call in convert.call_args_list]
        self.assertEqual(calls.count(found.current), 1)

    def test_lmstudio_keeps_the_cask_receipt_that_matches_the_app(self):
        self.bundle(u.MAC_APPS / "LM Studio.app", "lm-studio", "0.4.32+3")
        cask = self.brew / "Caskroom/lm-studio"
        (cask / "0.4.31,2").mkdir(parents=True)
        (cask / "0.4.32,3").mkdir()
        found = u.mac_app("lm-studio")
        self.assertEqual((found.manager, found.receipt, found.current), ("homebrew-cask", "0.4.32,3", "0.4.32+3"))
        stale = self.root / "old-brew"
        (stale / "Caskroom/lm-studio/0.4.30,1").mkdir(parents=True)
        with patch.object(u, "BREW_ROOTS", (stale, self.brew)):
            self.assertEqual(u.mac_app("lm-studio"), found)

    @unittest.skipIf(os.name == "nt", "POSIX path checks")
    def test_unknown_grok_lms_and_lmstudio_layouts_stay_blocked(self):
        stranger = self.root / "elsewhere"
        stranger.mkdir()
        grok = stranger / "grok"
        grok.touch()
        grok.chmod(0o755)
        lms = stranger / "lms"
        lms.touch()
        lms.chmod(0o755)
        self.bundle(u.MAC_APPS / "LM Studio.app", "lm-studio", "0.4.30+1")
        cask = self.brew / "Caskroom/lm-studio"
        (cask / "0.4.31,2").mkdir(parents=True)
        (cask / "0.4.32,3").mkdir()
        with patch.object(u, "command") as launch:
            with patch.dict(os.environ, {"PATH": str(stranger)}):
                grok_row = self.cli("--apply", "--tool", "grok")["grok"]
                lms_row = self.cli("--apply", "--tool", "lms")["lms"]
            studio = self.cli("--apply", "--tool", "lm-studio")["lm-studio"]
        self.assertEqual((grok_row["state"], grok_row["detail"]), ("blocked", "unrecognized_path"))
        self.assertEqual((lms_row["state"], lms_row["detail"]), ("blocked", "unrecognized_path"))
        self.assertEqual((studio["state"], studio["detail"]), ("blocked", "manager_version_mismatch"))
        launch.assert_not_called()

    def test_nonzero_install_requires_a_verified_postcondition_and_never_replays(self):
        newer = u.Install("grok", "1.0.116", "native", self.grok.path)
        with (
            patch.object(u, "process_images", return_value=["/bin/sh"]),
            patch.object(u, "discover", side_effect=[self.grok, newer]),
            patch.object(u, "release", return_value=newer.current) as check,
            patch.object(u, "command", side_effect=u.Refusal("command_failed")) as launch,
        ):
            result = u.apply(self.grok, newer.current)
        self.assertEqual(
            (result["state"], result["current"], result["detail"]),
            ("updated", "1.0.116", "verified_after_nonzero"),
        )
        check.assert_called_once()
        launch.assert_called_once()
        with (
            patch.object(u, "discover", return_value=newer),
            patch.object(u, "release", return_value=newer.current),
            patch.object(u, "apply") as update,
        ):
            row = self.cli(
                "--apply", "--tool", "grok", "--expect-current", "1.0.112", "--expect-available", "1.0.116"
            )["grok"]
        self.assertEqual(row["state"], "current")
        update.assert_not_called()

    def test_cask_update_requires_a_receipt_matching_the_new_app_version(self):
        path = u.MAC_APPS / "Claude Duet.app"
        app = u.Install("claude-duet", "1.261214", "homebrew-cask", path, self.brew, "1.261214,123")
        for receipt, error, state, detail in (
            (app.receipt, None, "failed", "update_unconfirmed"),
            (app.receipt, u.Refusal("command_failed"), "failed", "update_unconfirmed"),
            ("1.261220,456", u.Refusal("command_failed"), "updated", "verified_after_nonzero"),
        ):
            newer = u.Install(app.tool, "1.261220", app.manager, path, self.brew, receipt)
            with (
                self.subTest(receipt=receipt, error=error),
                patch.object(u, "process_images", return_value=["/bin/sh"]),
                patch.object(u, "discover", side_effect=[app, app, newer]),
                patch.object(u, "signed"),
                patch.object(u, "brew_command", return_value=(["brew"], {})),
                patch.object(u, "command", side_effect=error) as launch,
            ):
                result = u.apply(app, newer.current)
                self.assertEqual((result["state"], result["detail"]), (state, detail))
                launch.assert_called_once()

    def test_applied_version_is_observed_and_failure_never_retries(self):
        newer = u.Install("claude", "2.1.354", "native", self.claude.path)
        for final, error, state in (
            (newer, None, "updated"),
            (self.claude, None, "failed"),
            (None, None, "failed"),
            (newer, TimeoutError("PRIVATE"), "failed"),
        ):
            with (
                patch.object(u, "process_images", return_value=["/usr/bin/python3"]),
                patch.object(u, "discover", side_effect=[self.claude, final]),
                patch.object(u, "command", side_effect=error) as launch,
            ):
                receipt = u.apply(self.claude, "2.1.354")
            self.assertEqual(receipt["state"], state)
            self.assertNotIn("PRIVATE", json.dumps(receipt))
            self.assertEqual(launch.call_count, 1)
            self.assertTrue(launch.call_args.kwargs["mutate"])
        with (
            patch.object(u, "process_images", return_value=["/usr/bin/python3"]),
            patch.object(u, "discover", return_value=newer),
            patch.object(u, "command") as launch,
        ):
            self.assertEqual(u.apply(self.claude, "2.1.354")["detail"], "plan_changed")
        launch.assert_not_called()

    def test_missing_tools_check_the_local_bin_once_each(self):
        calls = []

        def missing(path):
            calls.append(path)
            return False

        with patch("shutil.which", return_value=None), patch.object(Path, "is_file", missing):
            for install in (self.claude, self.grok):
                self.assertIsNone(u.discover(install.tool, self.root))
                self.assertEqual(calls.count(install.path), 1)

    def test_unrecognized_cli_location_is_never_run(self):
        with (
            patch("shutil.which", return_value=str(self.root / "PRIVATE/bin/claude")),
            patch.object(u, "command") as launch,
        ):
            row = self.cli("--apply", "--tool", "claude")["claude"]
        self.assertEqual(row["state"], "blocked")
        launch.assert_not_called()

    def test_older_native_versions_block_update_even_inside_a_signed_bundle(self):
        versions = self.home / ".local/share/claude/versions"
        for running in (
            "claude",
            self.claude.path,
            versions / "2.1.126",
            versions / "bundles/2.1.126@abcdef123456.7834fe12/claude.app/Contents/MacOS/claude",
        ):
            with (
                patch.object(u, "process_images", return_value=[str(running)]),
                patch.object(u, "discover", return_value=self.claude),
                patch.object(u, "release", return_value="2.1.354"),
                patch.object(u, "apply") as apply,
            ):
                row = self.cli("--tool", "claude", "--apply")["claude"]
            self.assertEqual(row["state"], "running")
            self.assertEqual(row["available"], "2.1.354")
            apply.assert_not_called()

    def test_either_cursor_launcher_blocks_an_update(self):
        install = u.Install("cursor-cli", "2026.11.05-86047df", "native", self.bin / "cursor-agent")
        for running in ("cursor-agent", "agent", self.bin / "cursor-agent", self.bin / "agent"):
            with (
                self.subTest(running=running),
                patch.object(u, "process_images", return_value=[str(running)]),
                self.assertRaisesRegex(u.Refusal, "process_running"),
            ):
                u.ensure_stopped(install, self.root)
        with patch.object(u, "process_images", return_value=[str(self.root / "other/agent")]):
            u.ensure_stopped(install, self.root)

    def test_desktop_helpers_do_not_block_independent_cli_updates(self):
        helpers = [
            str(u.MAC_APPS / "ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex"),
            str(u.MAC_APPS / "Devin.app/Contents/Resources/app/extensions/windsurf/devin/bin/devin"),
        ]
        for tool, manager, running in (
            (
                "codex",
                "npm",
                "lib/node_modules/@openai/codex/node_modules/@openai/codex-darwin-arm64/vendor/codex",
            ),
            ("devin", "homebrew-cask", "Caskroom/devin-cli/3000.12.32/bin/devin"),
        ):
            install = u.Install(tool, "0.172.0", manager, self.brew / "bin" / tool, self.brew)
            with patch.object(u, "process_images", return_value=helpers):
                u.ensure_stopped(install, self.root)
            with (
                patch.object(u, "process_images", return_value=[*helpers, str(self.brew / running)]),
                self.assertRaises(u.Refusal),
            ):
                u.ensure_stopped(install, self.root)

    def test_unsupported_tools_are_manual_without_a_process_scan(self):
        def lookup(tool, _):
            return u.Install(tool, "1.0.0", "app", u.MAC_APPS / (u.APPS[tool][0] + ".app"))

        with (
            patch.object(u, "discover", side_effect=lookup),
            patch.object(u, "release", return_value="1.1.0"),
            patch.object(u, "process_images", return_value=["/bin/sh"]) as scan,
        ):
            rows = self.cli("--check", "--tool", "chrome", "--tool", "chatgpt", "--tool", "lm-studio")
        self.assertEqual(len(rows), 3)
        for row in rows.values():
            self.assertEqual((row["state"], row["detail"]), ("manual", "use_vendor_updater"))
            self.assertEqual(row["available"], "1.1.0")
        self.assertEqual(scan.call_count, 0)

    def test_checking_several_outdated_tools_scans_processes_once(self):
        def lookup(tool, _):
            return u.Install(tool, "1.0.0", "homebrew-cask", self.brew / "bin" / tool, self.brew)

        busy = [str(self.brew / "Caskroom/devin-cli/1.0.0/bin/devin")]
        for outcome, states in (
            ([busy] * 3, {"agy": "available", "devin": "running", "ollama": "available"}),
            (u.Refusal("command_failed"), dict.fromkeys(("agy", "devin", "ollama"), "blocked")),
        ):
            with (
                self.subTest(states=states),
                patch.object(u, "APPS", {}),
                patch.object(u, "discover", side_effect=lookup),
                patch.object(u, "release", return_value="1.1.0"),
                patch.object(u, "process_images", side_effect=outcome) as scan,
            ):
                rows = self.cli("--check", "--tool", "agy", "--tool", "devin", "--tool", "ollama")
            self.assertEqual({tool: row["state"] for tool, row in rows.items()}, states)
            self.assertEqual(scan.call_count, 1)

    def test_stopped_app_with_a_download_checks_the_process_list_once(self):
        self.bundle(u.MAC_APPS / "Grok Bot.app", "grok-bot", "1.14.0")
        images = [f"/usr/bin/worker-{i}" for i in range(50)]
        with (
            patch.object(u, "downloaded", return_value=("1.15.0", 1000)),
            patch.object(u, "release", return_value="1.15.0"),
            patch.object(u, "process_images", return_value=images),
            patch.object(u, "ensure_stopped", wraps=u.ensure_stopped) as check,
            patch.object(u, "mac_policy"),
            patch.object(u, "verify"),
        ):
            row = self.cli("--check", "--tool", "grok-bot")["grok-bot"]
        self.assertEqual((row["state"], row["detail"]), ("available", "newer_release"))
        check.assert_called_once()

    def test_shared_process_scan_converts_each_process_image_once(self):
        def lookup(tool, _):
            return u.Install(tool, "1.0.0", "homebrew-cask", self.brew / "bin" / tool, self.brew)

        images = [f"/usr/bin/worker-{i}" for i in range(50)]
        calls = []
        convert = u.path_key

        def counted(value, platform_name=None):
            if value in images:
                calls.append(value)
            return convert(value, platform_name)

        with (
            patch.object(u, "APPS", {}),
            patch.object(u, "discover", side_effect=lookup),
            patch.object(u, "release", return_value="1.1.0"),
            patch.object(u, "process_images", return_value=images),
            patch.object(u, "path_key", counted),
        ):
            rows = self.cli("--check", "--tool", "agy", "--tool", "devin", "--tool", "ollama")
        self.assertEqual({row["state"] for row in rows.values()}, {"available"})
        self.assertEqual(calls, images)

    def test_shared_scan_classifies_each_normalized_process_path_once(self):
        images = [f"/usr/bin/worker-{i}" for i in range(50)] + ["grok", "GROK"]
        keys = {u.path_key(image) for image in images}
        scan = u.shared_scan()
        with (
            patch.object(u, "process_images", return_value=images),
            patch.object(os.path, "isabs", wraps=os.path.isabs) as check,
        ):
            u.ensure_stopped(self.claude, self.root, scan)
            with self.assertRaisesRegex(u.Refusal, "process_running"):
                u.ensure_stopped(self.grok, self.root, scan)
        self.assertCountEqual([call.args[0] for call in check.call_args_list if call.args[0] in keys], keys)

    def test_shared_scan_splits_each_relative_process_path_once(self):
        titles = [os.path.join("bin", f"worker-{i}") for i in range(50)]
        titles.append(os.path.join("bin", "grok"))
        images = [str(self.root / "claude"), *titles, titles[-1].upper()]
        calls = []
        convert = u.path_key

        class Key(str):
            def rsplit(self, *args):
                calls.append(self)
                return super().rsplit(*args)

        scan = u.shared_scan()
        with (
            patch.object(u, "process_images", return_value=images),
            patch.object(u, "path_key", lambda value: Key(convert(value))),
        ):
            u.ensure_stopped(self.claude, self.root, scan)
            with self.assertRaisesRegex(u.Refusal, "process_running"):
                u.ensure_stopped(self.grok, self.root, scan)
        self.assertCountEqual(calls, titles)

    def test_process_keys_normalizes_duplicate_process_images_once(self):
        images = ["/usr/bin/python3"] * 50
        calls = []
        convert = u.path_key

        def counted(value, platform_name=None):
            calls.append(value)
            return convert(value, platform_name)

        with (
            patch.object(u, "process_images", return_value=images),
            patch.object(u, "path_key", counted),
        ):
            keys = u.process_keys(self.root)
        self.assertEqual(len(keys), 1)
        self.assertEqual(calls, ["/usr/bin/python3"])

    def test_a_process_row_without_a_pid_cannot_hide_an_app_helper(self):
        app = u.Install("grok-bot", "1.14.0", "app", u.MAC_APPS / "Grok Bot.app")
        raw = f"1 /sbin/launchd\n{app.path}/Contents/Frameworks/Helper".encode()
        with (
            patch.object(u, "command", return_value=raw),
            self.assertRaisesRegex(u.Refusal, "process_state_unavailable"),
        ):
            u.ensure_stopped(app, self.root)

    def test_a_process_row_without_a_name_blocks_the_update(self):
        with (
            patch.object(u, "discover", return_value=self.claude),
            patch.object(u, "command", return_value=b"1 /sbin/launchd\n22") as launch,
        ):
            receipt = u.apply(self.claude, "2.1.354")
        self.assertEqual((receipt["state"], receipt["detail"]), ("blocked", "process_state_unavailable"))
        launch.assert_called_once()

    def test_process_starting_during_preflight_blocks_the_update(self):
        with (
            patch.object(u, "process_images", side_effect=[["/usr/bin/python3"], ["claude"]]),
            patch.object(u, "discover", return_value=self.claude),
            patch.object(u, "command") as launch,
        ):
            receipt = u.apply(self.claude, "2.1.354")
        self.assertEqual(receipt["state"], "running")
        launch.assert_not_called()

    def test_preflight_command_timeout_reports_preflight_timeout(self):
        for timeout in (FutureTimeout(), subprocess.TimeoutExpired(["brew"], 25)):
            with (
                self.subTest(timeout=type(timeout).__name__),
                patch.object(u, "process_images", return_value=["/usr/bin/python3"]),
                patch.object(u, "discover", return_value=self.claude),
                patch.object(u, "prepare", side_effect=timeout),
            ):
                receipt = u.apply(self.claude, "2.1.354")
            self.assertEqual((receipt["state"], receipt["detail"]), ("blocked", "preflight_timeout"))

    def test_ensure_stopped_checks_process_images_without_building_paths(self):
        images = [f"/usr/bin/worker-{i}" for i in range(50)]
        with (
            patch.object(u, "process_images", return_value=images),
            patch.object(u, "Path", wraps=Path) as path,
        ):
            u.ensure_stopped(self.claude, self.root)
        self.assertEqual(path.call_count, 0)

    def test_ensure_stopped_matches_paths_with_repeated_separators(self):
        for image in (
            str(self.claude.path.parent) + os.sep * 2 + self.claude.path.name,
            str(self.home) + os.sep * 2 + os.path.join(".local", "share", "claude", "versions", "2.1.126"),
        ):
            with (
                self.subTest(image=image),
                patch.object(u, "process_images", return_value=[image]),
                self.assertRaisesRegex(u.Refusal, "process_running"),
            ):
                u.ensure_stopped(self.claude, self.root)

    @unittest.skipIf(os.name == "nt", "POSIX process image paths")
    @patch.object(u, "PLATFORM", "macos")
    def test_process_paths_match_as_macos_spells_names(self):
        install = u.Install("claude", "2.1.345", "native", self.bin / "cl\u00e9")
        variants = (self.bin / "CL\u00c9", self.bin / "cle\u0301")
        for image in variants:
            with (
                self.subTest(image=image),
                patch.object(u, "process_images", return_value=[str(image)]),
                self.assertRaisesRegex(u.Refusal, "process_running"),
            ):
                u.ensure_stopped(install, self.root)
            raw = f"10 1 00:20 {image}\n".encode()
            with (
                patch.object(u, "command", return_value=raw),
                self.assertRaisesRegex(u.Refusal, "busy_inside"),
            ):
                u.quiet(install, self.root, False)

    def test_macos_path_key_ignores_case_and_unicode_composition(self):
        install = self.bin / "cl\u00e9"
        for variant in (self.bin / "CL\u00c9", self.bin / "cle\u0301"):
            with self.subTest(variant=variant):
                self.assertEqual(u.macos_key(str(variant)), u.macos_key(str(install)))

    @unittest.skipIf(os.name == "nt", "POSIX path spellings")
    def test_path_key_can_use_macos_spelling_on_linux(self):
        install = self.bin / "cl\u00e9"
        for variant in (self.bin / "CL\u00c9", self.bin / "cle\u0301"):
            with self.subTest(variant=variant):
                self.assertEqual(u.path_key(str(variant), "macos"), u.path_key(str(install), "macos"))
                self.assertNotEqual(u.path_key(str(variant), "linux"), u.path_key(str(install), "linux"))

    @unittest.skipIf(os.name == "nt", "macOS app and native symlink layouts")
    def test_claude_single_binary_and_new_signed_bundle_layout(self):
        versions = self.home / ".local/share/claude/versions"
        versions.mkdir(parents=True)
        for v in ("2.1.346", "2.1.354"):
            source = versions / v
            if v == "2.1.354":
                binary = versions / "bundles/2.1.354@aabbccddeeff.aabbccdd/claude.app/Contents/MacOS/claude"
                binary.parent.mkdir(parents=True)
                binary.touch()
                source.symlink_to(binary)
            else:
                source.touch()
            self.claude.path.symlink_to(source)
            with patch.object(u, "signed") as sign, patch.object(u, "probed", return_value=v):
                actual = u.discover("claude", self.root)
            self.assertEqual(actual.current, v)
            sign.assert_called_once_with(source.resolve(), *u.SIGNED["claude"], self.root)
            self.claude.path.unlink()
        self.claude.path.symlink_to(self.root / "unrelated")
        (self.root / "unrelated").touch()
        with patch.object(u, "command") as launch, self.assertRaises(u.Refusal):
            u.discover("claude", self.root)
        launch.assert_not_called()

    def test_bundles_require_known_identifiers_and_matching_cask_receipt(self):
        app = u.MAC_APPS / "Claude Duet.app"
        folder = app / "Contents"
        folder.mkdir(parents=True)
        plist = folder / "Info.plist"
        raw = {"CFBundleIdentifier": "PRIVATE", "CFBundleShortVersionString": "1.261214"}
        plist.write_bytes(plistlib.dumps(raw))
        with self.assertRaises(u.Refusal):
            u.mac_app("claude-duet")
        raw["CFBundleIdentifier"] = u.APPS["claude-duet"][1]
        plist.write_bytes(plistlib.dumps(raw))
        self.assertEqual(u.mac_app("claude-duet").manager, "app")
        (self.brew / "Caskroom/claude-duet/1.261210,12345").mkdir(parents=True)
        receipt = u.mac_app("claude-duet")
        self.assertEqual(receipt.manager, "homebrew-cask")
        with self.assertRaises(u.Refusal):
            u.validate_pair(receipt, "1.261220")

    @unittest.skipIf(os.name == "nt", "POSIX symlinks")
    def test_mac_app_refuses_linked_cask_directories_before_listing_receipts(self):
        self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261214")
        cask = self.brew / "Caskroom/claude-duet"
        (cask / "1.261214,123").mkdir(parents=True)
        for folder in (cask, cask.parent, self.brew):
            outside = folder.rename(self.root / "outside")
            folder.symlink_to(outside)
            with (
                self.subTest(folder=folder),
                patch.object(Path, "iterdir", side_effect=AssertionError("outside directory was listed")),
                self.assertRaisesRegex(u.Refusal, "manager_version_mismatch"),
            ):
                u.mac_app("claude-duet")
            folder.unlink()
            outside.rename(folder)

    @unittest.skipIf(os.name == "nt", "POSIX symlinks")
    def test_mac_app_refuses_a_dangling_link_beside_a_matching_cask_receipt(self):
        self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261214")
        cask = self.brew / "Caskroom/claude-duet"
        (cask / "1.261214,123").mkdir(parents=True)
        link = cask / "1.261210,122"
        link.symlink_to(self.root / "PRIVATE")
        with (
            patch.object(Path, "is_dir", autospec=True, side_effect=Path.is_dir) as check,
            self.assertRaisesRegex(u.Refusal, "manager_version_mismatch"),
        ):
            u.mac_app("claude-duet")
        self.assertNotIn(link, [call.args[0] for call in check.call_args_list])

    def test_mac_app_skips_directory_checks_for_hidden_cask_entries(self):
        self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261214")
        cask = self.brew / "Caskroom/claude-duet"
        receipt = cask / "1.261214,123"
        receipt.mkdir(parents=True)
        for i in range(30):
            (cask / f".hidden-{i}").mkdir()
        calls = []
        is_dir = Path.is_dir

        def counted(path):
            if path.parent == cask:
                calls.append(path)
            return is_dir(path)

        with patch.object(Path, "is_dir", counted):
            found = u.mac_app("claude-duet")
        self.assertEqual(found.receipt, receipt.name)
        self.assertEqual(calls, [receipt])

    def test_mac_app_stops_after_two_conflicting_cask_receipts(self):
        self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261214")
        cask = self.brew / "Caskroom/claude-duet"
        for i in range(50):
            (cask / f"1.261214,{i}").mkdir(parents=True)
        with (
            patch.object(Path, "is_dir", autospec=True, side_effect=Path.is_dir) as check,
            self.assertRaisesRegex(u.Refusal, "manager_version_mismatch"),
        ):
            u.mac_app("claude-duet")
        self.assertEqual(sum(call.args[0].parent == cask for call in check.call_args_list), 2)

    def test_a_cask_managed_app_never_uses_a_downloaded_self_update(self):
        app = self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261214")
        (self.brew / "Caskroom/claude-duet/1.261214,123").mkdir(parents=True)
        sparkle = self.home / "Library/Caches/com.anthropic.aibo.macOS/org.sparkle-project.Sparkle/Installation"
        self.bundle(sparkle / "a/b/Aibo.app", "claude-duet", "1.261220")
        image = str(app / "Contents/MacOS/main")
        with (
            patch.object(u, "process_images", return_value=[image]),
            patch.object(u, "release", return_value="1.261220") as release,
            patch.object(
                u,
                "restart",
                return_value=u.report("updated", "verified", None, "1.261220"),
            ) as restart,
        ):
            row = self.cli(
                "--apply",
                "--tool",
                "claude-duet",
                "--expect-current",
                "1.261214",
                "--expect-available",
                "1.261220",
            )["claude-duet"]
        self.assertEqual((row["state"], row["detail"]), ("running", "process_running"))
        release.assert_called_once()
        restart.assert_not_called()

    def test_ambiguous_cask_receipt_blocks_a_downloaded_self_update(self):
        app = self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261214")
        cask = self.brew / "Caskroom/claude-duet"
        for receipt in ("1.261210,122", "1.261214,123"):
            (cask / receipt).mkdir(parents=True)
        sparkle = self.home / "Library/Caches/com.anthropic.aibo.macOS/org.sparkle-project.Sparkle/Installation"
        self.bundle(sparkle / "a/b/Aibo.app", "claude-duet", "1.261220")
        image = str(app / "Contents/MacOS/main")
        with (
            patch.object(u, "process_images", return_value=[image]),
            patch.object(
                u,
                "restart",
                return_value=u.report("updated", "verified", None, "1.261220"),
            ) as restart,
        ):
            row = self.cli("--apply", "--tool", "claude-duet")["claude-duet"]
        self.assertEqual((row["state"], row["detail"]), ("blocked", "manager_version_mismatch"))
        restart.assert_not_called()

    @unittest.skipIf(os.name == "nt", "POSIX symlinks")
    def test_inventory_refuses_a_linked_contents_folder_before_reading_metadata(self):
        outside = self.bundle(self.root / "other.app", "claude-duet", "1.261220")
        app = u.MAC_APPS / "Claude Duet.app"
        app.mkdir(parents=True)
        (app / "Contents").symlink_to(outside / "Contents")
        with patch.object(u, "bounded", wraps=u.bounded) as read:
            row = self.cli("--tool", "claude-duet")["claude-duet"]
        self.assertEqual((row["state"], row["detail"]), ("blocked", "invalid_metadata"))
        read.assert_not_called()

    @unittest.skipIf(os.name == "nt", "POSIX symlinks")
    def test_inventory_refuses_a_linked_plist_before_checking_its_target(self):
        app = self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261214")
        plist = app / "Contents/Info.plist"
        outside = plist.rename(self.root / "PRIVATE")
        plist.symlink_to(outside)
        with (
            patch.object(Path, "is_file", autospec=True, side_effect=Path.is_file) as check,
            self.assertRaisesRegex(u.Refusal, "invalid_metadata"),
        ):
            u.mac_app("claude-duet")
        check.assert_not_called()

    @unittest.skipIf(os.name == "nt", "POSIX symlinks")
    def test_dangling_ollama_app_link_blocks_cli_fallback(self):
        app = u.MAC_APPS / "Ollama.app"
        app.parent.mkdir()
        app.symlink_to(self.root / "PRIVATE")
        with (
            patch.object(Path, "exists", autospec=True, side_effect=Path.exists) as check,
            patch("shutil.which", return_value=None) as lookup,
            self.assertRaisesRegex(u.Refusal, "identity_mismatch"),
        ):
            u.discover("ollama", self.root)
        check.assert_not_called()
        lookup.assert_not_called()

    def test_missing_or_malformed_bundle_metadata_is_named(self):
        app = u.MAC_APPS / "Claude Duet.app"
        folder = app / "Contents"
        folder.mkdir(parents=True)
        plist = folder / "Info.plist"
        row = self.cli("--check", "--tool", "claude-duet")["claude-duet"]
        self.assertEqual((row["state"], row["detail"]), ("blocked", "invalid_metadata"))
        for raw in (b"<plist", plistlib.dumps(["PRIVATE"])):
            plist.write_bytes(raw)
            row = self.cli("--check", "--tool", "claude-duet")["claude-duet"]
            self.assertEqual((row["state"], row["detail"]), ("blocked", "invalid_metadata"))

    def bundle(self, app, tool, version, **extra):
        (app / "Contents").mkdir(parents=True)
        info = {"CFBundleIdentifier": u.APPS[tool][1], "CFBundleShortVersionString": version, **extra}
        (app / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
        return app

    def test_an_app_without_a_catalog_stays_unknown_when_it_names_no_feed(self):
        self.bundle(u.MAC_APPS / "Devin.app", "devin-desktop", "1.0.0")
        self.bundle(u.MAC_APPS / "Cursor.app", "cursor", "1.0.0")
        with patch.object(u, "read_feed", side_effect=AssertionError("the network was used")):
            rows = self.cli("--check", "--tool", "devin-desktop", "--tool", "cursor")
        for row in rows.values():
            self.assertEqual((row["state"], row["detail"], row["available"]), ("manual", "use_app_updater", None))

    def test_devin_reads_the_sparkle_feed_it_names(self):
        self.bundle(
            u.MAC_APPS / "Devin.app",
            "devin-desktop",
            "1.0.0",
            SUFeedURL="https://updates.example/devin.xml",
        )
        feed = (
            b'<?xml version="1.0"?><rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">'
            b'<channel><item><enclosure url="https://updates.example/devin.zip" '
            b'sparkle:shortVersionString="1.2.0"/></item></channel></rss>'
        )
        with patch.object(u, "read_feed", return_value=feed) as read:
            row = self.cli("--check", "--tool", "devin-desktop")["devin-desktop"]
        read.assert_called_once_with("updates.example", "/devin.xml")
        self.assertEqual((row["current"], row["available"], row["state"]), ("1.0.0", "1.2.0", "manual"))
        self.assertEqual(row["detail"], "use_vendor_updater")

    def test_rss_without_a_release_has_no_app_version(self):
        with self.assertRaisesRegex(u.Refusal, "invalid_metadata"):
            u.feed_version("devin-desktop", b'<rss version="2.0"><channel/></rss>')

    def test_unreadable_xml_feed_encodings_are_invalid_metadata(self):
        for encoding in ("PRIVATE", "utf-32"):
            raw = f'<?xml version="1.0" encoding="{encoding}"?><rss><item version="1.2.0"/></rss>'
            with self.subTest(encoding=encoding), self.assertRaisesRegex(u.Refusal, "invalid_metadata"):
                u.feed_version("devin-desktop", raw.encode())

    def test_feed_version_accepts_a_utf8_byte_order_mark(self):
        for raw in (
            b'<rss><item version="1.2.0"/></rss>',
            b'{"productVersion":"1.2.0"}',
            b"version: 1.2.0\n",
        ):
            with self.subTest(raw=raw):
                self.assertEqual(u.feed_version("cursor", b"\xef\xbb\xbf" + raw), "1.2.0")

    def test_feed_version_checks_each_distinct_label_once(self):
        item = b'<item shortVersionString="1.10.0" version="bad"><version> 1.10.0 </version></item>'
        raw = b'<rss><item version="1.9"/>' + item * 30 + b'<item version="1.10"/></rss>'
        with (
            patch.object(u, "version", wraps=u.version) as check,
            patch.object(u, "number", wraps=u.number) as convert,
        ):
            self.assertEqual(u.feed_version("devin-desktop", raw), "1.10.0")
        self.assertEqual(check.call_count, 4)
        self.assertEqual(convert.call_count, 3)

    def test_cursor_reads_the_update_feed_named_in_its_bundle(self):
        app = self.bundle(u.MAC_APPS / "Cursor.app", "cursor", "1.0.0")
        resources = app / "Contents/Resources"
        resources.mkdir()
        (resources / "app-update.yml").write_text("provider: generic\nurl: https://updates.example/cursor\n")
        with patch.object(u, "read_feed", return_value=b"version: 1.3.0\npath: Cursor.zip\n") as read:
            row = self.cli("--check", "--tool", "cursor")["cursor"]
        read.assert_called_once_with("updates.example", "/cursor/latest-mac.yml")
        self.assertEqual((row["available"], row["detail"]), ("1.3.0", "use_vendor_updater"))

    def test_cursor_keeps_the_query_after_the_update_path(self):
        app = self.bundle(u.MAC_APPS / "Cursor.app", "cursor", "1.0.0")
        install = u.mac_app("cursor")
        resources = app / "Contents/Resources"
        resources.mkdir()
        config = resources / "app-update.yml"
        query = "?channel=stable"
        for path, yml, product in (
            ("/updates", "/updates/latest-mac.yml", "/updates/api/update/darwin-arm64/stable/abc1234"),
            ("/feed.json", "/feed.json", "/feed.json"),
        ):
            url = f"https://updates.example{path}{query}"
            config.write_text(f"url: {url}\n")
            self.assertEqual(u.named_feed(install), ("updates.example", yml + query))
            config.unlink()
            meta = {"updateUrl": url, "quality": "stable", "commit": "abc1234"}
            (resources / "product.json").write_text(json.dumps(meta))
            with patch.object(u.platform, "machine", return_value="arm64"):
                self.assertEqual(u.named_feed(install), ("updates.example", product + query))

    def test_cursor_skips_malformed_feed_urls(self):
        app = self.bundle(
            u.MAC_APPS / "Cursor.app", "cursor", "1.0.0", SUFeedURL="https://[broken/feed"
        )
        resources = app / "Contents/Resources"
        resources.mkdir()
        (resources / "app-update.yml").write_text("url: https://updates.example:bad/cursor\n")
        (resources / "product.json").write_text('{"updateUrl":"https://updates.example/latest.json"}')
        self.assertEqual(u.named_feed(u.mac_app("cursor")), ("updates.example", "/latest.json"))
        (resources / "app").mkdir()
        product = resources / "app/product.json"
        product.write_text('{"updateUrl":"https://updates.example/app.json"}')
        self.assertEqual(u.named_feed(u.mac_app("cursor")), ("updates.example", "/app.json"))
        for url in (
            "https://bad host/feed",
            "https://updates.example/bad\tpath",
            "https://updates.example/caf\u00e9.json",
            "https://updates.example/feed.json?name=caf\u00e9",
        ):
            product.write_text(json.dumps({"updateUrl": url}))
            self.assertEqual(u.named_feed(u.mac_app("cursor")), ("updates.example", "/latest.json"), url)

    @unittest.skipIf(os.name == "nt", "POSIX symlinks")
    def test_cursor_skips_linked_feed_directories(self):
        app = self.bundle(u.MAC_APPS / "Cursor.app", "cursor", "1.0.0")
        install = u.mac_app("cursor")
        resources = app / "Contents/Resources"
        outside = self.root / "other"
        outside.mkdir()
        (outside / "app-update.yml").write_text("url: https://other.example/feed.yml\n")
        (outside / "product.json").write_text('{"updateUrl":"https://other.example/feed.json"}')
        resources.symlink_to(outside)
        with patch.object(u, "bounded", wraps=u.bounded) as read:
            self.assertIsNone(u.named_feed(install))
        read.assert_called_once_with(app / "Contents/Info.plist")
        resources.unlink()
        resources.mkdir()
        (resources / "app").symlink_to(outside)
        (resources / "product.json").write_text('{"updateUrl":"https://updates.example/latest.json"}')
        self.assertEqual(u.named_feed(install), ("updates.example", "/latest.json"))

    def test_cursor_reads_the_update_url_in_product_json(self):
        app = self.bundle(u.MAC_APPS / "Cursor.app", "cursor", "1.0.0")
        product = app / "Contents/Resources/app"
        product.mkdir(parents=True)
        (product / "product.json").write_text(
            json.dumps({"updateUrl": "https://updates.example/updates", "quality": "stable", "commit": "abc1234"})
        )
        body = json.dumps({"productVersion": "1.4.0", "version": "deadbeef"}).encode()
        with (
            patch.object(u, "read_feed", return_value=body) as read,
            patch.object(u.platform, "machine", return_value="arm64"),
        ):
            row = self.cli("--check", "--tool", "cursor")["cursor"]
        read.assert_called_once_with("updates.example", "/updates/api/update/darwin-arm64/stable/abc1234")
        self.assertEqual(row["available"], "1.4.0")

    def test_a_named_feed_that_is_a_web_page_is_not_read(self):
        self.bundle(
            u.MAC_APPS / "Devin.app",
            "devin-desktop",
            "1.0.0",
            SUFeedURL="https://updates.example/download",
        )
        page = b"<!DOCTYPE html><html><body>Version 1.9.0 is ready</body></html>"
        with patch.object(u, "read_feed", return_value=page):
            row = self.cli("--check", "--tool", "devin-desktop")["devin-desktop"]
        self.assertNotEqual(row["available"], "1.9.0")
        self.assertEqual((row["state"], row["detail"]), ("blocked", "invalid_metadata"))

    def test_xhtml_with_an_xml_declaration_is_not_an_update_feed(self):
        page = (
            b'<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml">'
            b'<body><svg xmlns="http://www.w3.org/2000/svg" version="1.1"/></body></html>'
        )
        with self.assertRaisesRegex(u.Refusal, "invalid_metadata"):
            u.feed_version("devin-desktop", page)

    def test_an_http_feed_url_is_not_used(self):
        self.bundle(
            u.MAC_APPS / "Cursor.app",
            "cursor",
            "1.0.0",
            SUFeedURL="http://updates.example/appcast.xml",
        )
        with patch.object(u, "read_feed", side_effect=AssertionError("the network was used")):
            row = self.cli("--check", "--tool", "cursor")["cursor"]
        self.assertEqual((row["state"], row["detail"], row["available"]), ("manual", "use_app_updater", None))

    def test_a_catalog_app_does_not_read_a_feed_for_its_newest_version(self):
        self.bundle(
            u.MAC_APPS / "Google Chrome.app",
            "chrome",
            "1.0.0",
            SUFeedURL="https://updates.example/chrome.xml",
        )
        with (
            patch.object(u, "release", return_value="1.1.0") as release,
            patch.object(u, "read_feed", side_effect=AssertionError("the network was used")),
        ):
            row = self.cli("--check", "--tool", "chrome")["chrome"]
        release.assert_called_once()
        self.assertEqual(row["available"], "1.1.0")

    def test_an_app_that_already_fetched_its_update_waits_for_a_restart(self):
        caches = self.home / "Library/Caches"
        bot = self.bundle(u.MAC_APPS / "Grok Bot.app", "grok-bot", "1.14.0")
        duet = self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261214")
        order = caches / "com.anysphere.sand.ShipIt/ShipItState.plist"
        new = self.bundle(order.parent / "update.x1/Grok Bot.app", "grok-bot", "1.15.0")
        said = {"targetBundleURL": bot.as_uri() + "/", "updateBundleURL": new.as_uri() + "/"}
        order.write_text(json.dumps(said))
        os.utime(order, (1000, 1000))
        sparkle = caches / "com.anthropic.aibo.macOS/org.sparkle-project.Sparkle/Installation"
        self.bundle(sparkle / "a/b/Aibo.app", "claude-duet", "1.261213")
        ready = self.bundle(sparkle / "c/d/Aibo.app", "claude-duet", "1.261220")
        # One that only just comes in.
        (sparkle / "e/f/Aibo.app/Contents").mkdir(parents=True)
        (sparkle / "e/f/Aibo.app/Contents/Info.plist").write_text("<plist")
        os.utime(ready.parent, (2000, 2000))
        images = [str(app / "Contents/MacOS/main") for app in (bot, duet)]
        look = ("--tool", "grok-bot", "--tool", "claude-duet")
        with patch.object(u, "process_images", side_effect=lambda cwd: images), \
                patch.object(u, "release", side_effect=AssertionError("the network was used")):
            for mode in ((), ("--check",)):
                rows = self.cli(*look, *mode)
                self.assertEqual(rows["grok-bot"], {
                    "manager": "app", "current": "1.14.0", "available": "1.15.0",
                    "state": "available", "detail": "restart_to_update", "since": 1000})
                self.assertEqual((rows["claude-duet"]["available"], rows["claude-duet"]["since"]), ("1.261220", 2000))
            marker = duet.parent / ".spool-recovery-claude-duet"
            marker.mkdir()
            with patch.object(u, "restart") as restart:
                for mode in ((), ("--check",), ("--apply", "--now")):
                    row = self.cli("--tool", "claude-duet", *mode)["claude-duet"]
                    self.assertEqual((row["state"], row["detail"]), ("blocked", "recovery_required"))
                restart.assert_not_called()
            marker.rmdir()
            # Once they have ended, their own updaters go to work.
            images = ["/usr/bin/true"]
            self.assertEqual({row["state"] for row in self.cli(*look).values()}, {"installed"})
            images = [str(bot / "Contents/MacOS/main")]
            self.bundle(caches / "other/Grok Bot.app", "grok-bot", "1.16.0")
            for other in ({**said, "targetBundleURL": "file:///elsewhere/Grok%20Bot.app/"},
                          {**said, "targetBundleURL": bot.as_uri().replace("file://", "https://other.example")},
                          {**said, "updateBundleURL": new.as_uri().replace("file://", "file://other.example")},
                          {**said, "updateBundleURL": (order.parent / "gone.app").as_uri()},
                          {**said, "updateBundleURL": order.parent.as_uri() + "/../other/Grok%20Bot.app/"},
                          {**said, "updateBundleURL": bot.as_uri()}, {}):
                order.write_text(json.dumps(other))
                self.assertEqual(self.cli("--tool", "grok-bot")["grok-bot"]["state"], "installed", other)

    @unittest.skipIf(os.name == "nt", "POSIX symlinks")
    def test_downloaded_skips_linked_cache_roots_before_reading(self):
        bot = self.bundle(u.MAC_APPS / "Grok Bot.app", "grok-bot", "1.14.0")
        install = u.mac_app("grok-bot")
        caches = self.home / "Library/Caches"
        order = caches / "com.anysphere.sand.ShipIt/ShipItState.plist"
        new = self.bundle(order.parent / "update.x1/Grok Bot.app", "grok-bot", "1.15.0")
        alias = caches / "other.app"
        alias.symlink_to(new)
        for path in (alias, order.parent / ".." / alias.name):
            order.write_text(json.dumps({"targetBundleURL": bot.as_uri(), "updateBundleURL": path.as_uri()}))
            with patch.object(Path, "resolve", autospec=True, side_effect=Path.resolve) as resolve:
                self.assertIsNone(u.downloaded(install), path)
            self.assertNotIn(path, [call.args[0] for call in resolve.call_args_list])
        order.write_text(json.dumps({"targetBundleURL": bot.as_uri(), "updateBundleURL": new.as_uri()}))
        sparkle = caches / "com.anysphere.sand/org.sparkle-project.Sparkle/Installation"
        self.bundle(sparkle / "a/b/Grok Bot.app", "grok-bot", "1.16.0")
        outside = sparkle.rename(self.root / "outside")
        sparkle.symlink_to(outside)
        self.assertEqual(u.downloaded(install)[0], "1.15.0")
        outside = order.parent.rename(self.root / "other")
        order.parent.symlink_to(outside)
        with patch.object(Path, "glob") as scan, patch.object(u, "bounded") as read:
            self.assertIsNone(u.downloaded(install))
        scan.assert_not_called()
        read.assert_not_called()

    def test_downloaded_resolves_a_shared_cache_root_once(self):
        self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261214")
        sparkle = self.home / "Library/Caches/com.anthropic.aibo.macOS/org.sparkle-project.Sparkle/Installation"
        for index in range(30):
            self.bundle(sparkle / f"{index}/x/Aibo.app", "claude-duet", f"1.{261215 + index}")
        install = u.mac_app("claude-duet")
        calls = []
        resolve = Path.resolve

        def counted(path, *args, **kwargs):
            if path == sparkle:
                calls.append(path)
            return resolve(path, *args, **kwargs)

        with patch.object(Path, "resolve", counted):
            self.assertEqual(u.downloaded(install)[0], "1.261244")
        self.assertEqual(calls, [sparkle])

    def test_downloaded_converts_the_installed_version_once(self):
        self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261214")
        sparkle = self.home / "Library/Caches/com.anthropic.aibo.macOS/org.sparkle-project.Sparkle/Installation"
        for index in range(30):
            self.bundle(sparkle / f"{index}/x/Aibo.app", "claude-duet", f"1.{261215 + index}")
        install = u.mac_app("claude-duet")
        calls = []
        convert = u.number

        def counted(value):
            if value == install.current:
                calls.append(value)
            return convert(value)

        with patch.object(u, "number", counted):
            self.assertEqual(u.downloaded(install)[0], "1.261244")
        self.assertEqual(calls, [install.current])

    def test_downloaded_stops_reading_timestamps_at_the_newest_readable_version(self):
        self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261200")
        sparkle = self.home / "Library/Caches/com.anthropic.aibo.macOS/org.sparkle-project.Sparkle/Installation"
        apps = []
        # Two copies of each version except the newest.
        for i in range(41):
            app = self.bundle(sparkle / f"{i}/x/Aibo.app", "claude-duet", f"1.{261201 + i // 2}")
            os.utime(app.parent, (1000 + i, 1000 + i))
            apps.append(app)
        marks = [app.parent for app in apps]
        install = u.mac_app("claude-duet")
        calls = []
        missing = None
        stat = Path.stat

        def counted(path, *args, **kwargs):
            if path in marks:
                calls.append(path)
                if path == missing:
                    raise FileNotFoundError
            return stat(path, *args, **kwargs)

        with patch.object(Path, "glob", return_value=apps), patch.object(Path, "stat", counted):
            with patch.object(u, "number", wraps=u.number) as convert:
                self.assertEqual(u.downloaded(install), ("1.261221", 1040))
            self.assertCountEqual(
                [call.args[0] for call in convert.call_args_list], [f"1.{261200 + i}" for i in range(22)]
            )
            self.assertEqual(calls, [marks[-1]])
            calls.clear()
            missing = marks[-1]
            self.assertEqual(u.downloaded(install), ("1.261220", 1039))
            self.assertCountEqual(calls, marks[-3:])

    def test_downloaded_ignores_an_unreadable_installed_version(self):
        install = u.Install("claude-duet", None, "app", u.MAC_APPS / "Claude Duet.app")
        self.assertIsNone(u.downloaded(install))
        sparkle = self.home / "Library/Caches/com.anthropic.aibo.macOS/org.sparkle-project.Sparkle/Installation"
        self.bundle(sparkle / "a/b/Aibo.app", "claude-duet", "1.261220")
        self.assertIsNone(u.downloaded(install))

    def test_shipit_state_property_list_is_read(self):
        bot = self.bundle(u.MAC_APPS / "Grok Bot.app", "grok-bot", "1.14.0")
        order = self.home / "Library/Caches/com.anysphere.sand.ShipIt/ShipItState.plist"
        new = self.bundle(order.parent / "update.x1/Grok Bot.app", "grok-bot", "1.15.0")
        said = {"targetBundleURL": bot.as_uri() + "/", "updateBundleURL": new.as_uri() + "/"}
        order.write_bytes(plistlib.dumps(said))
        os.utime(order, (1000, 1000))
        self.assertEqual(u.downloaded(u.mac_app("grok-bot")), ("1.15.0", 1000))

    def test_shipit_target_url_matches_as_macos_spells_names(self):
        bot = self.bundle(u.MAC_APPS / "Grok Bot.app", "grok-bot", "1.14.0")
        order = self.home / "Library/Caches/com.anysphere.sand.ShipIt/ShipItState.plist"
        new = self.bundle(order.parent / "update.x1/Grok Bot.app", "grok-bot", "1.15.0")
        target = bot.with_name("grok bot.app")
        said = {"targetBundleURL": target.as_uri() + "/", "updateBundleURL": new.as_uri() + "/"}
        order.write_bytes(plistlib.dumps(said))
        os.utime(order, (1000, 1000))
        with patch.object(u, "PLATFORM", "linux"):
            self.assertEqual(u.downloaded(u.mac_app("grok-bot")), ("1.15.0", 1000))

    @unittest.skipIf(os.name == "nt", "POSIX symlinks")
    def test_downloaded_rejects_staged_updates_linking_outside_cache(self):
        outside = self.bundle(self.root / "outside/Grok Bot.app", "grok-bot", "1.15.0")
        bot = self.bundle(u.MAC_APPS / "Grok Bot.app", "grok-bot", "1.14.0")
        order = self.home / "Library/Caches/com.anysphere.sand.ShipIt/ShipItState.plist"
        staged = order.parent / "update.x1/Grok Bot.app"
        staged.mkdir(parents=True)
        (staged / "Contents").symlink_to(outside / "Contents")
        said = {"targetBundleURL": bot.as_uri() + "/", "updateBundleURL": staged.as_uri() + "/"}
        order.write_text(json.dumps(said))
        self.assertIsNone(u.downloaded(u.mac_app("grok-bot")))

        duet_out = self.bundle(self.root / "outside/Aibo.app", "claude-duet", "1.261220")
        self.bundle(u.MAC_APPS / "Claude Duet.app", "claude-duet", "1.261214")
        sparkle = self.home / "Library/Caches/com.anthropic.aibo.macOS/org.sparkle-project.Sparkle/Installation/a/b"
        sparkle.mkdir(parents=True)
        (sparkle / "Aibo.app").symlink_to(duet_out)
        self.assertIsNone(u.downloaded(u.mac_app("claude-duet")))

    def test_an_app_restarts_for_its_update_only_while_nothing_works_in_it(self):
        bot = self.bundle(u.MAC_APPS / "Grok Bot.app", "grok-bot", "1.14.0")
        order = self.home / "Library/Caches/com.anysphere.sand.ShipIt/ShipItState.plist"
        new = self.bundle(order.parent / "update.x1/Grok Bot.app", "grok-bot", "1.15.0")
        order.write_text(json.dumps({"targetBundleURL": bot.as_uri(), "updateBundleURL": new.as_uri()}))
        main, helper = (str(bot / "Contents" / name) for name in ("MacOS/Grok Bot", "Frameworks/Helper"))
        rests = [(10, 1, "02-01:00:00", main), (11, 10, "15:00", helper), (12, 11, "01:02:03", "/usr/bin/node"),
                 (20, 1, "00:05", "/bin/zsh")]
        table, said, stays, calls, brings, maker = rests, "10", False, [], "1.15.0", True

        def version(number):
            info = {"CFBundleIdentifier": "com.anysphere.sand", "CFBundleShortVersionString": number}
            (bot / "Contents/Info.plist").write_bytes(plistlib.dumps(info))

        def command(argv, cwd, **rest):
            name = Path(argv[0]).name
            if name == "ps":
                return "\n".join(" ".join(map(str, row)) for row in table).encode()
            calls.append((name, *argv[5:]) if name == "osascript" else name)
            if name == "osascript":
                if said == "10" and not stays:
                    version(brings)
                return said.encode()
            if name == "codesign":
                u.require(maker, "command_failed")
            return b""

        def go(*more):
            calls.clear()
            pins = "--expect-current", "1.14.0", "--expect-available", "1.15.0"
            row = self.cli("--apply", "--tool", "grok-bot", *pins, *more)["grok-bot"]
            return row["state"], row["detail"]

        words = "osascript", "com.anysphere.sand"
        with patch.object(u, "process_images", return_value=[main]), \
                patch.object(u, "command", side_effect=command), patch.object(u, "PATIENCE", 0), \
                patch.object(u, "alive", side_effect=lambda pid: stays):
            for row, why in (((13, 12, "14:59", "/bin/sh"), "busy_inside"),
                             ((13, 1, "00:01", helper), "busy_inside"),
                             ((13, 12, "00-00:00:01", "/bin/sh"), "busy_inside"),
                             ((13, 12, "00:01"), "process_state_unavailable"),
                             (("PRIVATE", 12, "00:01", "/bin/sh"), "process_state_unavailable"),
                             ((13, -1, "00:01", "/bin/sh"), "process_state_unavailable"),
                             ((13, 12, "bad-00:00:01", "/bin/sh"), "process_state_unavailable"),
                             ((13, 12, "15:60", "/bin/sh"), "process_state_unavailable"),
                             ((13, 20, "05:00:00", str(bot / "Contents/Resources/codex")), "used_elsewhere"),
                             ((os.getpid(), 12, "05:00:00", "/usr/bin/python3"), "asked_from_inside")):
                table = [*rests, row]
                self.assertEqual(go(), ("available", why))
                self.assertEqual(calls, [], "nobody may end it")
            self.assertEqual(go("--now"), ("available", "asked_from_inside"))
            # A shell started the app. Only a separate helper runs directly under launchd.
            table = [(20, 1, "02:00:00", "/bin/zsh"), (10, 20, "01:00:00", main)]
            self.assertEqual(go("--now"), ("available", "process_state_unavailable"))
            self.assertEqual(calls, [])
            table.extend([(11, 1, "15:00", helper), (os.getpid(), 10, "00:01", "/usr/bin/python3")])
            self.assertEqual(go("--now"), ("available", "asked_from_inside"))
            self.assertEqual(calls, [])
            for table in ([], [rests[-1]]):
                for mode in ((), ("--now",)):
                    self.assertEqual(go(*mode), ("available", "process_state_unavailable"))
                    self.assertEqual(calls, [])
            table = rests
            for ready in (None, ("1.15.1", 1001)):
                with patch.object(u, "downloaded", side_effect=[("1.15.0", 1000), ready]):
                    self.assertEqual(go("--now"), ("blocked", "plan_changed"))
                    self.assertEqual(calls, [])
            with patch.object(u, "quiet", side_effect=lambda *_: version("1.14.1")):
                self.assertEqual(go(), ("blocked", "plan_changed"))
                self.assertEqual(calls, [])
            version("1.14.0")
            for said in (
                "person_at_work",
                "app_in_front",
                "open_app_before_retry",
                "close_extra_instances_before_retry",
            ):
                self.assertEqual(go(), ("available", said))
                self.assertEqual(calls, [words])
            said = "PRIVATE"
            self.assertEqual(go(), ("failed", "restart_failed"))
            self.assertEqual(calls, [words])
            said, stays = "10", True
            self.assertEqual(go(), ("failed", "app_stays_open"))
            self.assertEqual(calls, [words])
            # Its updater did nothing. The app comes back as it was.
            stays, brings = False, "1.14.0"
            self.assertEqual(go(), ("failed", "restart_brought_nothing"))
            self.assertEqual(calls, [words, "codesign", "open"])
            maker = False
            self.assertEqual(go(), ("failed", "signature_mismatch"))
            self.assertEqual(calls, [words, "codesign"], "an unchanged version is checked too")
            maker = True
            brings, maker = "1.15.0", False
            self.assertEqual(go(), ("failed", "signature_mismatch"))
            self.assertEqual(calls, [words, "codesign"], "nobody opens what somebody else signed")
            version("1.14.0")
            brings, maker = "1.15.1", True
            self.assertEqual(go(), ("failed", "update_unconfirmed"))
            self.assertEqual(calls, [words, "codesign"], "nobody opens an unconfirmed version")
            version("1.14.0")
            brings = "1.15.0"
            # A person decides about what works in it.
            maker, table = True, [*rests, (13, 12, "00:01", "/bin/sh")]
            self.assertEqual(go("--now"), ("updated", "verified"))
            self.assertEqual(calls, [(*words, "now"), "codesign", "open"])
            version("1.14.0")
            with patch.dict(os.environ, DISABLE_UPDATES="1"):
                self.assertEqual(go("--now"), ("available", "updates_disabled"))

            def ended(_):
                # Homebrew took over while the app was closed.
                (self.brew / "Caskroom/grok-bot" / brings).mkdir(parents=True)
                return False

            with patch.object(u, "alive", ended):
                self.assertEqual(go("--now"), ("failed", "update_unconfirmed"))
            self.assertEqual(calls, [(*words, "now"), "codesign"])

    @unittest.skipIf(os.name == "nt", "macOS app layouts")
    def test_restart_leaves_a_bundle_with_unreadable_version_closed(self):
        bot = self.bundle(u.MAC_APPS / "Grok Bot.app", "grok-bot", "1.14.0")
        install = u.mac_app("grok-bot")
        opened = []

        def command(argv, cwd, **rest):
            name = Path(argv[0]).name
            if name == "ps":
                return f"10 1 01:00:00 {bot}/Contents/MacOS/Grok Bot".encode()
            if name == "osascript":
                (bot / "Contents/Info.plist").write_bytes(b"<plist")
                return b"10"
            if name == "open":
                opened.append(name)
                return b""
            if name == "codesign":
                return b""
            raise AssertionError(argv)

        with (
            patch.object(u, "command", side_effect=command),
            patch.object(u, "alive", return_value=False),
            patch.object(u, "downloaded", return_value=("1.15.0", 1000)),
            patch.object(u, "PATIENCE", 0),
        ):
            result = u.restart(install, "1.15.0", False)
        self.assertEqual((result["state"], result["detail"]), ("failed", "invalid_metadata"))
        self.assertEqual(opened, [])

    @unittest.skipIf(os.name == "nt", "macOS app layouts")
    def test_restart_wait_reads_an_unchanged_bundle_only_at_the_end(self):
        bot = self.bundle(u.MAC_APPS / "Grok Bot.app", "grok-bot", "1.14.0")
        install = u.mac_app("grok-bot")
        clock = {"now": 0.0}

        def monotonic():
            return clock["now"]

        def sleep(seconds):
            clock["now"] += seconds

        def command(argv, cwd, **rest):
            name = Path(argv[0]).name
            if name == "ps":
                return f"10 1 01:00:00 {bot}/Contents/MacOS/Grok Bot".encode()
            if name == "osascript":
                self.assertEqual(len(reads), 1, "check the installed version before quitting")
                reads.clear()
                return b"10"
            if name in {"codesign", "open"}:
                return b""
            raise AssertionError(argv)

        read = u.bounded
        reads = []

        def counted(path):
            if path == bot / "Contents/Info.plist":
                reads.append(path)
            return read(path)

        with (
            patch.object(u, "command", side_effect=command),
            patch.object(u, "alive", return_value=False),
            patch.object(u, "downloaded", return_value=("1.15.0", 1000)),
            patch.object(u, "PATIENCE", 10),
            patch.object(u.time, "monotonic", monotonic),
            patch.object(u.time, "sleep", sleep),
            patch.object(u, "bounded", counted),
        ):
            result = u.restart(install, "1.15.0", False)
        self.assertEqual(
            (result["state"], result["detail"]), ("failed", "restart_brought_nothing")
        )
        self.assertEqual(len(reads), 2)

    def test_restart_script_names_the_way_to_retry(self):
        self.assertIn("if (Number(all.count) === 0) return 'open_app_before_retry'", u.QUIT)
        self.assertIn(
            "if (Number(all.count) !== 1) return 'close_extra_instances_before_retry'", u.QUIT
        )

    def test_restart_script_invokes_terminate(self):
        self.assertIn("app.terminate()", u.QUIT)
        self.assertLess(
            u.QUIT.index("app.terminate()"),
            u.QUIT.index("return String(app.processIdentifier)"),
        )
        for script in (u.QUIT, u.LOOK):
            self.assertNotIn("forceTerminate", script)
            self.assertNotIn("kill", script)
            self.assertNotIn("AXIsProcessTrusted", script)
            self.assertNotIn("CGRequestScreenCaptureAccess", script)

    @unittest.skipIf(os.name == "nt", "macOS app layouts")
    def test_over_ssh_an_idle_app_restarts_and_a_busy_or_unknown_one_stays(self):
        bot = self.bundle(u.MAC_APPS / "Grok Bot.app", "grok-bot", "1.14.0")
        order = self.home / "Library/Caches/com.anysphere.sand.ShipIt/ShipItState.plist"
        new = self.bundle(order.parent / "update.x1/Grok Bot.app", "grok-bot", "1.15.0")
        order.write_text(json.dumps({"targetBundleURL": bot.as_uri(), "updateBundleURL": new.as_uri()}))
        main = str(bot / "Contents/MacOS/Grok Bot")
        table = f"10 1 02-01:00:00 {main}"
        idle = {"ns": 400 * 1_000_000_000}
        look, quit_said, calls = "ready", "10", []

        def version(number):
            info = {"CFBundleIdentifier": "com.anysphere.sand", "CFBundleShortVersionString": number}
            (bot / "Contents/Info.plist").write_bytes(plistlib.dumps(info))

        def command(argv, cwd, **rest):
            name = Path(argv[0]).name
            calls.append(name if name != "osascript" else (name, argv[4], *argv[5:]))
            if name == "ioreg":
                if idle["ns"] is None:
                    u.require(False, "command_failed")
                return f'    "HIDIdleTime" = {idle["ns"]}\n    "Other" = 0\n'.encode()
            if name == "ps":
                return table.encode()
            if name == "osascript":
                if "return 'ready'" in argv[4]:
                    if look == "desktop_unseen":
                        u.require(False, "command_failed")
                    return look.encode()
                if quit_said == "10":
                    version("1.15.0")
                return quit_said.encode()
            if name in {"codesign", "open"}:
                return b""
            raise AssertionError(argv)

        def go():
            calls.clear()
            version("1.14.0")
            pins = "--expect-current", "1.14.0", "--expect-available", "1.15.0"
            row = self.cli("--apply", "--tool", "grok-bot", *pins)["grok-bot"]
            return row["state"], row["detail"]

        ssh = {"SSH_CONNECTION": "127.0.0.1 1 127.0.0.1 22"}
        with (
            patch.dict(os.environ, ssh),
            patch.object(u, "process_images", return_value=[main]),
            patch.object(u, "command", side_effect=command),
            patch.object(u, "PATIENCE", 0),
            patch.object(u, "alive", return_value=False),
        ):
            self.assertEqual(go(), ("updated", "verified"))
            self.assertEqual([call[0] if isinstance(call, tuple) else call for call in calls],
                             ["ioreg", "ps", "osascript", "osascript", "codesign", "open"])
            self.assertIn("app.terminate()", calls[3][1])
            self.assertEqual(calls[3][-1], "now")
            idle["ns"] = 10 * 1_000_000_000
            self.assertEqual(go(), ("available", "person_at_work"))
            self.assertEqual(calls, ["ioreg"])
            for value in (None, "400000000000PRIVATE", "\n400000000000"):
                idle["ns"] = value
                self.assertEqual(go(), ("available", "idle_unknown"), value)
                self.assertEqual(calls, ["ioreg"])
            idle["ns"] = 400 * 1_000_000_000
            look = "app_in_front"
            self.assertEqual(go(), ("available", "app_in_front"))
            self.assertFalse(any(isinstance(call, tuple) and "app.terminate()" in call[1] for call in calls))
            look = "desktop_unseen"
            self.assertEqual(go(), ("available", "desktop_unseen"))
            self.assertNotIn("open", calls)
            self.assertFalse(any(isinstance(call, tuple) and "app.terminate()" in call[1] for call in calls))
            look = "ready"
            table = "\n".join((table, f"13 10 00:01 {bot}/Contents/Frameworks/Helper"))
            self.assertEqual(go(), ("available", "busy_inside"))
            self.assertFalse(any(isinstance(call, tuple) and "app.terminate()" in call[1] for call in calls))

    def test_hid_idle_matches_the_whole_property_name(self):
        other = b'  |   "PreviousHIDIdleTime" = 400000000000\n'
        for line, expected in (
            (b"", None),
            (b'  |   "HIDIdleTime" = 10000000000', 10),
            (b"  |   HIDIdleTime = 10000000000", 10),
        ):
            with self.subTest(line=line), patch.object(u, "command", return_value=other + line):
                self.assertEqual(u.hid_idle(self.root), expected)

    def test_quiet_checks_process_table_without_building_paths(self):
        bot = u.Install("grok-bot", "1.14.0", "app", u.MAC_APPS / "Grok Bot.app")
        main = str(bot.path / "Contents/MacOS/Grok Bot")
        lines = [
            f"10 1 02-01:00:00 {main}",
            *(f"{100 + i} 1 01:00:00 /usr/bin/worker-{i}" for i in range(50)),
        ]
        raw = "\n".join(lines).encode()
        with (
            patch.object(u, "command", return_value=raw),
            patch.object(u, "Path", wraps=Path) as path,
            patch.object(u.re, "fullmatch", wraps=u.re.fullmatch) as match,
        ):
            u.quiet(bot, self.root, False)
        self.assertEqual(path.call_count, 0)
        self.assertEqual([call.args[1] for call in match.call_args_list], ["02-01:00:00", "01:00:00"])

    def test_quiet_normalizes_duplicate_process_images_once(self):
        bot = u.Install("grok-bot", "1.14.0", "app", u.MAC_APPS / "Grok Bot.app")
        main = str(bot.path / "Contents/MacOS/Grok Bot")
        lines = [
            f"10 1 02-01:00:00 {main}",
            *(f"{100 + i} 1 01:00:00 /usr/bin/python3" for i in range(50)),
        ]
        raw = "\n".join(lines).encode()
        calls = []
        convert = u.path_key

        def counted(value, platform_name=None):
            calls.append(value)
            return convert(value, platform_name)

        with (
            patch.object(u, "command", return_value=raw),
            patch.object(u, "path_key", counted),
        ):
            u.quiet(bot, self.root, False)
        self.assertEqual(calls, [str(bot.path), main, "/usr/bin/python3"])

    def test_quiet_refuses_a_process_table_with_reused_process_ids(self):
        bot = u.Install("grok-bot", "1.14.0", "app", u.MAC_APPS / "Grok Bot.app")
        main = str(bot.path / "Contents/MacOS/Grok Bot")
        lines = [
            f"10 1 02-01:00:00 {main}",
            "10 1 02-01:00:00 /usr/bin/python3",
        ]
        raw = "\n".join(lines).encode()
        with (
            patch.object(u, "command", return_value=raw),
            self.assertRaisesRegex(u.Refusal, "process_state_unavailable"),
        ):
            u.quiet(bot, self.root, False)

    @unittest.skipIf(os.name == "nt", "only a Mac asks this")
    def test_a_program_that_ended_is_not_alive(self):
        child = subprocess.Popen([sys.executable, "-c", "input()"], stdin=subprocess.PIPE)
        self.assertTrue(u.alive(child.pid))
        child.communicate(b"\n")
        self.assertFalse(u.alive(child.pid))

    def test_only_stopped_app_and_exact_cask_can_pass_preflight(self):
        app = u.Install(
            "claude-duet",
            "1.261214",
            "homebrew-cask",
            u.MAC_APPS / "Claude Duet.app",
            self.brew,
            "1.261214,123",
        )
        image = str(app.path / "Contents/MacOS/Aibo").encode()
        with patch.object(u, "command", return_value=b"22 " + image) as launch:
            self.assertEqual(u.apply(app, "1.261220")["state"], "running")
        self.assertEqual(launch.call_count, 1)
        cask = {
            "token": "claude-duet",
            "version": "1.261220,456",
            "tap": "homebrew/cask",
            "installed": app.receipt,
            "sha256": "a" * 64,
            "artifacts": [
                {"app": ["Aibo.app"], "target": str(app.path)},
                {"uninstall": [{"quit": "com.anthropic.aibo.macOS"}]},
            ],
        }
        u.validate_cask(app, cask, "1.261220")
        for extra in (
            {"uninstall": [{"quit": "other.app"}]},
            {"uninstall": [{"delete": "/PRIVATE"}]},
            {"pkg": "other.pkg"},
            {"installer": "manual"},
            {"postflight": None},
        ):
            with self.assertRaises(u.Refusal):
                u.validate_cask(app, dict(cask, artifacts=[*cask["artifacts"], extra]), "1.261220")
        for changed in (
            {"tap": "another/cask"},
            {"version": "1.261211"},
            {"sha256": "no_check"},
            {"sha256": None},
            {"depends_on": {"formula": ["unapproved"]}},
        ):
            with self.assertRaises(u.Refusal):
                u.validate_cask(app, dict(cask, **changed), "1.261220")

    @unittest.skipIf(os.name == "nt", "POSIX shell fixture")
    def test_ollama_probe_reads_the_client_version_from_stderr(self):
        exe = self.bin / "ollama"
        exe.write_text(
            "#!/bin/sh\n"
            "echo 'ollama version is 0.30.1'\n"
            "echo 'Warning: client version is 0.29.0' >&2\n"
        )
        exe.chmod(0o755)
        self.assertEqual(u.probed("ollama", exe, self.root), "0.29.0")

    def test_ollama_is_verified_by_its_client_version_when_the_server_is_stopped(self):
        install = u.Install(
            "ollama", "0.30.1", "homebrew-formula", self.brew / "bin/ollama", self.brew, "0.30.1"
        )
        stopped = b"Warning: could not connect to a running Ollama instance\n"
        for output, valid in (
            (b"ollama version is 0.30.1", True),
            (stopped + b"Warning: client version is 0.30.1", True),
            (b"ollama version is 0.29.0\nWarning: client version is 0.30.1", True),
            (b"ollama version is 0.30.1\nWarning: client version is 0.29.0", False),
            (stopped.strip(), False),
        ):
            with self.subTest(output=output), patch.object(u, "command", return_value=output):
                if valid:
                    u.verify(install, self.root)
                else:
                    with self.assertRaises(u.Refusal):
                        u.verify(install, self.root)

    def test_brew_dry_run_rejects_dependencies_removals_and_changed_versions(self):
        row = "==> Would upgrade 1 requested outdated package:\ndevin-cli 3000.12.32 -> 3000.17.27"
        expected = ("devin-cli", "3000.12.32", "3000.17.27")
        u.validate_brew_plan(row, *expected)
        for bad in (
            row + "\nWould uninstall another",
            row + "\nnode 23 -> 25",
            row.replace("3000.17.27", "3000.17.22"),
            row.replace("devin-cli", "claude"),
        ):
            with self.assertRaises(u.Refusal):
                u.validate_brew_plan(bad, *expected)

    def test_cask_manager_must_describe_the_exact_binary(self):
        path = self.brew / "bin/devin"
        path.parent.mkdir(parents=True)
        (self.brew / "bin/brew").touch()
        install = u.Install("devin", "3000.12.32", "homebrew-cask", path, self.brew, "3000.12.32")
        info = {
            "token": "devin-cli",
            "installed": install.current,
            "version": "3000.17.27",
            "tap": "homebrew/cask",
            "sha256": "a" * 64,
            "artifacts": [{"binary": ["bin/devin"], "target": str(path)}],
        }
        plan = b"==> Would upgrade 1 requested outdated package:\ndevin-cli 3000.12.32 -> 3000.17.27"
        for valid, overlay in [
            (True, {}),
            (False, {"installed": "3000.10.21"}),
            (False, {"pinned": True}),
            (False, {"artifacts": [dict(info["artifacts"][0], generate_completions_from_executable=True)]}),
            (False, {"artifacts": [{"binary": ["bin/devin"], "target": "other/devin"}]}),
            (False, {"artifacts": [{"command_wrapper": ["bin/devin"], "target": str(path)}]}),
        ]:
            listing = json.dumps({"casks": [dict(info, **overlay)], "formulae": []}).encode()
            with patch.object(u, "command", side_effect=[b"Homebrew 7.0.1", listing, plan]) as cli:
                if valid:
                    argv, env = u.prepare(install, "3000.17.27", self.root)
                    self.assertEqual(argv, [self.brew / "bin/brew", "upgrade", "--cask", "devin-cli"])
                    self.assertEqual(env["HOMEBREW_NO_INSTALL_CLEANUP"], "1")
                    self.assertEqual(env["HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK"], "1")
                    self.assertIn("--dry-run", cli.call_args.args[0])
                else:
                    with self.assertRaises(u.Refusal):
                        u.prepare(install, "3000.17.27", self.root)

    def test_npm_plan_checks_one_ancestor_for_a_deep_dependency(self):
        root = self.root / "lib/node_modules/@openai/codex"
        suffix = "/".join(f"node_modules/p{i}" for i in range(11))
        nested = {"name": "p10", "path": str(root / suffix), "version": "1.0.0"}
        old = {"name": "@openai/codex", "path": str(root), "version": "0.172.0"}
        change = {"from": old, "to": dict(old, version="0.179.0")}
        plan = {"change": [change], "changed": 1, "add": [nested], "added": 1, "remove": [], "removed": 0}
        args = (root, old["name"], old["version"], "0.179.0")
        parents = type(root.parents)
        with patch.object(parents, "__getitem__", autospec=True, side_effect=parents.__getitem__) as visit:
            u.validate_npm_plan(plan, *args)
        self.assertEqual(visit.call_count, 1)
        nested["path"] = str(root.with_name("other") / suffix)
        with (
            patch.object(Path, "resolve") as resolve,
            self.assertRaisesRegex(u.Refusal, "unexpected_package"),
        ):
            u.validate_npm_plan(plan, *args)
        resolve.assert_not_called()

    def test_npm_plan_resolves_each_changed_package_path_once(self):
        root = self.root / "lib/node_modules/@openai/codex"
        (root / "node_modules").mkdir(parents=True)
        changes = []
        for index in range(30):
            path = root / "node_modules" / f"package-{index}"
            old = {"name": f"package-{index}", "path": str(path), "version": "1.0.0"}
            changes.append({"from": old, "to": dict(old, version="1.0.1")})
        old = {"name": "@openai/codex", "path": str(root), "version": "0.172.0"}
        changes.append({"from": old, "to": dict(old, version="0.179.0")})
        plan = {
            "changed": len(changes),
            "change": changes,
            "added": 0,
            "add": [],
            "removed": 0,
            "remove": [],
        }
        calls = []
        resolve = Path.resolve

        def counted(path, *args, **kwargs):
            if path.is_relative_to(root):
                calls.append(path)
            return resolve(path, *args, **kwargs)

        with (
            patch.object(Path, "resolve", counted),
            patch.object(Path, "__truediv__", autospec=True, side_effect=Path.__truediv__) as join,
        ):
            u.validate_npm_plan(plan, root, old["name"], old["version"], "0.179.0")
        self.assertEqual(sum(call.args == (root, "node_modules") for call in join.call_args_list), 1)
        self.assertEqual(len(calls), len(changes))

    def test_npm_json_plan_rejects_removals_of_siblings_and_missing_detail(self):
        root = self.root / "lib/node_modules/@openai/codex"
        old = {"name": "@openai/codex", "path": str(root), "version": "0.172.0"}
        new = dict(old, version="0.179.0")
        nested = {"path": str(root / "node_modules/platform"), "name": "platform", "version": "1.2.3"}
        plan = {
            "changed": 1,
            "change": [{"from": old, "to": new}],
            "added": 1,
            "add": [nested],
            "removed": 0,
            "remove": [],
        }
        args = (root, old["name"], old["version"], new["version"])
        u.validate_npm_plan(plan, *args)
        resolve = Path.resolve

        def checked(path, *args, **kwargs):
            self.assertTrue(path.is_relative_to(root))
            return resolve(path, *args, **kwargs)

        for overlay in (
            {"add": [dict(nested, path=str(root.parent / "other"))]},
            {"removed": 1},
            {"changed": 0},
            {"change": []},
            {"remove": [dict(nested, path=str(root.parent / "other"))], "removed": 1},
            {"remove": [dict(nested, path=str(root / "node_modules"))], "removed": 1},
            {"add": [dict(nested, path=str(root / "node_modules/../../other"))]},
            {"change": [{"from": old, "to": dict(new, version="0.178.0")}]},
            {"change": [{"from": old, "to": dict(new, name="another")}]},
            {"remove": [old], "removed": 1},
        ):
            with patch.object(Path, "resolve", checked), self.assertRaises(u.Refusal):
                u.validate_npm_plan(dict(plan, **overlay), *args)

    @unittest.skipIf(os.name == "nt", "POSIX npm layout")
    def test_npm_is_bound_to_the_owning_node_prefix_and_uses_exact_versions(self):
        npm = self.brew / "lib/node_modules/npm"
        (npm / "bin").mkdir(parents=True)
        (npm / "bin/npm-cli.js").touch()
        (self.brew / "bin").mkdir()
        (self.brew / "bin/npm").symlink_to(npm / "bin/npm-cli.js")
        (self.brew / "bin/node").touch()
        root = self.brew / "lib/node_modules/@openai/codex"
        root.mkdir(parents=True)
        install = u.Install("codex", "0.172.0", "npm", self.brew / "bin/codex", self.brew)
        old = {"name": "@openai/codex", "path": str(root), "version": "0.172.0"}
        new = dict(old, version="0.179.0")
        plan = {
            "changed": 1,
            "change": [{"from": old, "to": new}],
            "added": 0,
            "add": [],
            "removed": 0,
            "remove": [],
        }
        for rev in ("11.19.1", "12.2.3", "10.1.0"):
            (npm / "package.json").write_text(
                json.dumps({"name": "npm", "version": rev, "bin": {"npm": "bin/npm-cli.js"}})
            )
            preview = b"change @openai/codex 0.172.0 => 0.179.0\n"
            with patch.object(u, "command", return_value=preview + json.dumps(plan).encode()) as cli:
                if rev != "10.1.0":
                    argv, _ = u.prepare(install, "0.179.0", self.root)
                    self.assertEqual(argv[:2], [self.brew / "bin/node", npm / "bin/npm-cli.js"])
                    self.assertIn("--ignore-scripts", argv)
                    self.assertIn("@openai/codex@0.179.0", argv)
                    self.assertEqual(cli.call_args.args[0], [*argv, "--dry-run"])
                else:
                    with self.assertRaisesRegex(u.Refusal, "npm_too_old"):
                        u.prepare(install, "0.179.0", self.root)
                    cli.assert_not_called()

    def npm_folder(self, prefix, package, tool, script, rev):
        """As npm leaves a program: its files below lib, and a link to it in bin."""
        base = prefix / "lib/node_modules" / package
        (base / script).parent.mkdir(parents=True)
        (base / script).touch(mode=0o755)
        (base / "package.json").write_text(json.dumps({"name": package, "version": rev, "bin": {tool: script}}))
        (prefix / "bin").mkdir(exist_ok=True)
        (prefix / "bin" / tool).symlink_to(base / script)
        return base

    @unittest.skipIf(os.name == "nt", "POSIX npm layout")
    def test_what_npm_put_in_a_folder_of_ones_own_is_updated_there(self):
        nvm, chosen = self.home / ".nvm/versions/node/v26.15.1", self.home / ".npm-global"
        for prefix in (nvm, chosen):
            self.npm_folder(prefix, "@openai/codex", "codex", "bin/codex.js", "0.172.0")
        npm = self.npm_folder(nvm, "npm", "npm", "bin/npm-cli.js", "11.21.3")
        (nvm / "bin/node").touch()
        # fnm puts a link to the folder in PATH, another one for each terminal.
        shell = self.root / "run/123"
        shell.parent.mkdir()
        shell.symlink_to(nvm)
        for first, prefix in ((nvm, nvm), (chosen, chosen), (shell, nvm)):
            path = os.pathsep.join(map(str, (first / "bin", nvm / "bin")))
            package = {"name": "@openai/codex", "path": str(prefix / "lib/node_modules/@openai/codex")}
            change = {"from": dict(package, version="0.172.0"), "to": dict(package, version="0.179.0")}
            plan = {"change": [change], "changed": 1, "add": [], "added": 0, "remove": [], "removed": 0}
            with (
                self.subTest(first.name),
                patch.dict(os.environ, {"PATH": path}),
                patch.object(u, "command", return_value=json.dumps(plan).encode()) as cli,
            ):
                install = u.discover("codex", self.root)
                self.assertEqual((install.manager, install.current), ("npm", "0.172.0"))
                self.assertEqual((install.prefix, install.path), (prefix, prefix / "bin/codex"))
                cli.assert_not_called()
                argv, _ = u.prepare(install, "0.179.0", self.root)
                # A prefix that somebody chose has no npm. So the one that they use fills it.
                self.assertEqual(argv[:2], [nvm / "bin/node", npm / "bin/npm-cli.js"])
                self.assertEqual(argv[argv.index("--prefix") + 1], prefix)
                cli.return_value = b"codex-cli 0.172.0"
                u.verify(install, self.root)
                asked = cli.call_args.args[0]
                script = prefix / "lib/node_modules/@openai/codex/bin/codex.js"
                own = [nvm / "bin/codex"]
                self.assertEqual(asked[:-1], own if prefix == nvm else [nvm / "bin/node", script])

    @unittest.skipIf(os.name == "nt", "POSIX npm layout")
    def test_only_npm_makes_a_program_at_home_one_that_spool_updates(self):
        apart = self.root / "apart"
        self.npm_folder(apart, "@openai/codex", "codex", "bin/codex.js", "0.172.0")
        project = self.home / "project"
        base = self.npm_folder(project, "@openai/codex", "codex", "bin/codex.js", "0.172.0")
        (project / "node_modules/.bin").mkdir(parents=True)
        (project / "node_modules/.bin/codex").symlink_to(base / "bin/codex.js")
        scripts, other = self.home / "bin", self.home / "other"
        scripts.mkdir()
        (scripts / "codex").write_text("#!/bin/sh\n")
        self.npm_folder(other, "codex", "codex", "bin/codex.js", "0.172.0")
        version = self.home / ".local/share/mise/installs/npm-openai-codex/0.172.0"
        self.npm_folder(version, "@openai/codex", "codex", "bin/codex.js", "0.172.0")
        for exe, why in (
            (apart / "bin", "unrecognized_path"),
            (project / "node_modules/.bin", "unrecognized_path"),
            (scripts, "unrecognized_path"),
            (other / "bin", "unrecognized_path"),
            (version / "bin", "managed_installation"),
        ):
            with (
                self.subTest(exe),
                patch("shutil.which", return_value=str(exe / "codex")),
                patch.object(u, "command") as execute,
                self.assertRaisesRegex(u.Refusal, why),
            ):
                u.discover("codex", self.root)
            execute.assert_not_called()

    @unittest.skipIf(os.name == "nt", "POSIX npm layout")
    @patch.object(u, "PLATFORM", "linux")
    def test_npm_loads_a_new_version_before_it_moves_the_old_one_aside(self):
        # npm itself, as far as an update needs it. What is loaded is kept in the folder of --cache.
        npm = f"""#!{sys.executable}
import json, os, pathlib, sys, time
if sys.argv[1].endswith("codex.js"):
    exec(pathlib.Path(sys.argv[1]).read_text())
    sys.exit()
words = sys.argv[2:]
after = lambda flag: pathlib.Path(words[words.index(flag) + 1])
prefix, target = after("--prefix"), next(word for word in words if word.startswith("@openai/codex@")).split("@")[-1]
root = prefix / "lib/node_modules/@openai/codex"
def put(version):
    (root / "bin").mkdir(parents=True)
    name = root / "bin/codex.js"
    # npm leaves the part for this system out if it does not come, and calls it done.
    part = (pathlib.Path(sys.argv[0]).parent / "no-part").exists()
    text = "raise SystemExit('Missing optional dependency')" if part else f"print('codex-cli {{version}}')"
    name.write_text("#!{sys.executable}\\n" + text + "\\n")
    name.chmod(0o755)
    (root / "package.json").write_text(json.dumps(
        dict(name="@openai/codex", version=version, bin=dict(codex="bin/codex.js"))))
if "--dry-run" in words:
    old = dict(name="@openai/codex", path=str(root), version="0.172.0")
    print(json.dumps(dict(change=[{{"from": old, "to": dict(old, version=target)}}], changed=1,
                          add=[], added=0, remove=[], removed=0)))
    sys.exit()
if target != "0.172.0" and root.exists():
    root.rename(root.with_name(".codex-aside"))
kept = (after("--cache") if "--cache" in words else pathlib.Path(os.environ["HOME"])) / target
if not kept.exists():
    time.sleep(float((pathlib.Path(sys.argv[0]).parent / "slow").read_text()))
    kept.parent.mkdir(exist_ok=True)
    kept.touch()
    with (pathlib.Path(sys.argv[0]).parent / "loaded").open("a") as file:
        file.write(target + "\\n")
put(target)
"""
        modules = self.brew / "lib/node_modules/npm"
        (modules / "bin").mkdir(parents=True)
        (self.brew / "bin").mkdir()
        (modules / "bin/npm-cli.js").touch()
        (modules / "package.json").write_text(
            json.dumps({"name": "npm", "version": "11.19.1", "bin": {"npm": "bin/npm-cli.js"}})
        )
        (self.brew / "bin/npm").symlink_to(modules / "bin/npm-cli.js")
        node = self.brew / "bin/node"
        node.write_text(npm)
        node.chmod(0o755)
        slow = self.brew / "bin/slow"
        slow.write_text("0")
        argv = [node, "npm", "--prefix", self.brew, "@openai/codex@0.172.0"]
        u.command(argv, self.root, mutate=True)
        launcher = self.brew / "bin/codex"
        launcher.symlink_to("../lib/node_modules/@openai/codex/bin/codex.js")
        with (
            patch("shutil.which", return_value=str(launcher)),
            patch.object(u, "process_images", return_value=["/usr/bin/python3"]),
            patch.object(u, "GRACE", 0.1),
        ):
            install = u.discover("codex", self.root)
            self.assertEqual((install.current, install.manager), ("0.172.0", "npm"))
            slow.write_text("30")
            with patch.object(u, "LOADING", 0.5):
                receipt = u.apply(install, "0.179.0")
            self.assertEqual((receipt["state"], receipt["detail"]), ("blocked", "preflight_timeout"))
            self.assertEqual(u.probed("codex", launcher, self.root), "0.172.0", "it still works")
            slow.write_text("0")
            (self.brew / "bin/no-part").touch()
            receipt = u.apply(install, "0.178.0")
            self.assertEqual(
                (receipt["state"], receipt["current"], receipt["detail"]),
                ("failed", "0.172.0", "new_version_does_not_start"),
            )
            self.assertEqual(u.probed("codex", launcher, self.root), "0.172.0", "it still works")
            # Another program put one there that does not start. A look says so, and the next
            # version takes its place.
            shutil.rmtree(self.brew / "lib/node_modules/@openai")
            u.command(argv, self.root, mutate=True)
            with patch.object(u, "release", return_value="0.172.0"):
                row = self.cli("--check", "--tool", "codex")["codex"]
            self.assertEqual((row["state"], row["detail"]), ("failed", "does_not_start"))
            (self.brew / "bin/no-part").unlink()
            # What the loading takes does not count for the rest.
            gone, now, load = [], time.monotonic, u.npm_load
            with (
                patch.object(u, "npm_load", lambda *args: gone.append(150) or load(*args)),
                patch.object(u.time, "monotonic", lambda: now() + sum(gone)),
            ):
                receipt = u.apply(install, "0.179.0")
            self.assertEqual((receipt["state"], receipt["current"]), ("updated", "0.179.0"))
            self.assertEqual(u.probed("codex", launcher, self.root), "0.179.0")
            loaded = (self.brew / "bin/loaded").read_text().split()
            self.assertEqual(loaded, ["0.172.0", "0.178.0", "0.179.0"], "nothing is loaded twice")
            with patch.object(u, "release", return_value="0.179.0"):
                row = self.cli("--check", "--tool", "codex")["codex"]
            self.assertEqual((row["state"], row["detail"]), ("current", "matches_release"))
            # A slow start proves nothing.
            with (
                patch.object(u, "release", return_value="0.179.0"),
                patch.object(u, "npm_answers", side_effect=subprocess.TimeoutExpired("codex", 8)),
            ):
                self.assertEqual(self.cli("--check", "--tool", "codex")["codex"]["state"], "current")

    @unittest.skipIf(os.name == "nt", "POSIX npm layout")
    def test_a_look_says_what_keeps_npm_from_an_update(self):
        prefix = self.home / ".npm-global"
        base = self.npm_folder(prefix, "@openai/codex", "codex", "bin/codex.js", "0.172.0")
        npm = self.npm_folder(prefix, "npm", "npm", "bin/npm-cli.js", "11.21.3")
        (prefix / "bin/node").touch()

        def look():
            with (
                patch.dict(os.environ, {"PATH": str(prefix / "bin")}),
                patch.object(u, "release", return_value="0.179.0"),
                patch.object(u, "process_images", return_value=["/usr/bin/python3"]),
            ):
                row = self.cli("--check", "--tool", "codex")["codex"]
            self.assertEqual((row["current"], row["available"]), ("0.172.0", "0.179.0"))
            return row["state"], row["detail"]

        self.assertEqual(look(), ("available", "newer_release"))
        # As `sudo npm install --global` leaves it.
        for theirs in (base, base.parent, prefix / "bin"):
            allowed = os.access
            with patch.object(u.os, "access", lambda path, mode: path != theirs and allowed(path, mode)):
                self.assertEqual(look(), ("manual", "not_writable"), theirs)
        meta = json.loads((npm / "package.json").read_text())
        del meta["version"]
        (npm / "package.json").write_text(json.dumps(meta))
        self.assertEqual(look(), ("blocked", "invalid_version"))
        (npm / "package.json").write_text(json.dumps(dict(meta, version="10.9.9")))
        self.assertEqual(look(), ("manual", "npm_too_old"))
        (prefix / "bin/npm").unlink()
        self.assertEqual(look(), ("manual", "npm_not_found"))

    @unittest.skipIf(os.name == "nt", "Windows has no such signal")
    def test_an_installer_that_takes_too_long_may_put_the_old_version_back(self):
        program = """import pathlib, signal, sys, time
def back(*_):
    pathlib.Path("back").touch()
    sys.exit(1)
signal.signal(signal.SIGTERM, back)
pathlib.Path("aside").touch()
time.sleep(60)"""
        argv = [sys.executable, "-I", "-S", "-c", program]
        with self.assertRaises(subprocess.TimeoutExpired):
            u.command(argv, self.root, timeout=1, mutate=True)
        self.assertTrue((self.root / "aside").exists() and (self.root / "back").exists())

    @unittest.skipUnless(sys.platform == "linux", "a real process, as Linux tells of it")
    @patch.object(u, "PLATFORM", "linux")
    def test_a_program_of_node_that_is_open_waits_for_its_update(self):
        root = self.brew / "lib/node_modules/@google/gemini-cli/bundle"
        root.mkdir(parents=True)
        (self.brew / "bin").mkdir()
        (root / "gemini.js").write_text("echo open; read line")
        launcher, node = self.brew / "bin/gemini", self.brew / "bin/node"
        launcher.symlink_to(root / "gemini.js")
        node.write_bytes(Path("/bin/sh").read_bytes())
        node.chmod(0o755)
        gemini = u.Install("gemini", "0.74.0", "npm", launcher, self.brew)
        link = self.bin / "gemini"
        link.symlink_to(launcher)
        other = self.root / "server.js"
        other.write_text("echo open; read line")
        for script, words, waits in (
            (launcher, [], True),
            (link, [], True),
            (root / "gemini.js", ["PRIVATE"], True),
            (other, [str(launcher), "PRIVATE"], False),
        ):
            with self.subTest(script=script):
                child = subprocess.Popen([node, script, *words], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
                try:
                    child.stdout.readline()  # Its words are not in the list of programs before it runs.
                    self.assertNotIn("PRIVATE", str(u.process_images(self.root)))
                    if waits:
                        with self.assertRaisesRegex(u.Refusal, "process_running"):
                            u.ensure_stopped(gemini, self.root)
                    else:
                        u.ensure_stopped(gemini, self.root)
                finally:
                    child.communicate()

    @unittest.skipIf(os.name == "nt", "POSIX process image paths")
    def test_linux_reads_a_short_prefix_when_the_node_script_comes_first(self):
        self.assertEqual(self.node_bytes_read(b"node\0/nowhere/bin/gemini\0"), 256)

    @unittest.skipIf(os.name == "nt", "POSIX process image paths")
    def test_linux_stops_reading_node_arguments_after_the_script(self):
        # The script path crosses a read boundary.
        prefix = b"node\0-r\0" + b"x" * 4080 + b"\0/nowhere/bin/gemini\0"
        self.assertEqual(self.node_bytes_read(prefix), 8192)

    @patch.object(u, "PLATFORM", "linux")
    def node_bytes_read(self, prefix):
        args = io.BytesIO(prefix.ljust(128 * 1024 - 1, b"x") + b"\0")
        with (
            patch.object(Path, "exists", return_value=True),
            patch.object(Path, "glob", return_value=[Path("/proc/100/exe")]),
            patch.object(os, "readlink", return_value="/usr/bin/node"),
            patch.object(Path, "open", return_value=contextlib.nullcontext(args)),
            patch.object(os.path, "realpath", return_value="/nowhere/gemini.js") as resolve,
        ):
            images = u.process_images(self.root)
        resolve.assert_called_once_with("/nowhere/bin/gemini")
        self.assertEqual(images, ["/usr/bin/node", "/nowhere/gemini.js"])
        return args.tell()

    def test_node_loader_options_do_not_hide_the_script(self):
        loader = str(self.root / "loader.mjs")
        script = str(self.bin / "gemini")
        for flag in ("--loader", "--experimental-loader"):
            self.assertEqual(u.node_script([flag, loader, script]), [script], flag)

    def test_node_conditions_do_not_hide_the_script(self):
        script = str(self.bin / "gemini")
        for flag in ("-C", "--conditions"):
            self.assertEqual(u.node_script([flag, "development", script]), [script], flag)

    def test_node_inline_code_and_arguments_are_not_script_paths(self):
        for flag in ("-e", "--eval", "-p", "--print", "-pe"):
            self.assertEqual(u.node_script([flag, "/PRIVATE/"]), [], flag)
        for flag in ("--eval=0", "--print=0", "-"):
            self.assertEqual(u.node_script([flag, str(self.bin / "gemini")]), [], flag)

    @unittest.skipIf(os.name == "nt", "POSIX process image paths")
    def test_each_scan_resolves_a_shared_node_script_once(self):
        rows = "".join(f"{pid} node\n" for pid in range(100, 130)).encode()
        args = "".join(f"{pid} node /nowhere/bin/gemini -p PRIVATE\n" for pid in range(100, 130)).encode()
        with (
            patch.multiple(u, PLATFORM="linux", PROC=self.root / "proc"),
            patch.object(u, "command", side_effect=[rows, args] * 2) as ps,
        ):
            self.check_shared_node_script()
        self.assertEqual(ps.call_count, 4)

    @unittest.skipIf(os.name == "nt", "POSIX process image paths")
    def test_proc_resolves_a_shared_node_script_once_per_scan(self):
        node = self.bin / "node"
        node.touch()
        for pid in ("100", "101"):
            folder = self.root / pid
            folder.mkdir()
            (folder / "exe").symlink_to(node)
            (folder / "cmdline").write_bytes(b"node\0/nowhere/bin/gemini\0-p\0PRIVATE\0")
        (self.root / "self").symlink_to("100")
        with patch.multiple(u, PLATFORM="linux", PROC=self.root), patch.object(u, "command") as ps:
            self.check_shared_node_script()
        ps.assert_not_called()

    def check_shared_node_script(self):
        for target in ("/old/gemini.js", "/new/gemini.js"):
            with patch.object(os.path, "realpath", return_value=target) as resolve:
                images = u.process_images(self.root)
            resolve.assert_called_once_with("/nowhere/bin/gemini")
            self.assertIn(target, images)

    @unittest.skipIf(os.name == "nt", "POSIX process image paths")
    def test_proc_distinguishes_unreadable_node_arguments_from_an_exit(self):
        node = self.bin / "node"
        node.touch()
        folder = self.root / "100"
        folder.mkdir()
        (folder / "exe").symlink_to(node)
        (self.root / "self").symlink_to("100")
        gemini = u.Install("gemini", "0.74.0", "npm", self.brew / "bin/gemini", self.brew)
        with patch.multiple(u, PLATFORM="linux", PROC=self.root):
            with (
                patch.object(Path, "open", side_effect=PermissionError("PRIVATE")),
                self.assertRaisesRegex(u.Refusal, "process_state_unavailable"),
            ):
                u.ensure_stopped(gemini, self.root)
            # The process can exit before its command line is read.
            u.ensure_stopped(gemini, self.root)

    def test_a_failed_node_scan_blocks_when_the_signal_check_is_denied(self):
        with (
            patch.object(u, "command", side_effect=[b"22 node", u.Refusal("command_failed")]),
            patch.object(os, "kill", side_effect=PermissionError("PRIVATE")) as probe,
            self.assertRaisesRegex(u.Refusal, "process_state_unavailable"),
        ):
            u.process_images(self.root)
        probe.assert_called_once_with(22, 0)

    def test_a_failed_node_scan_is_ignored_only_if_all_nodes_exited(self):
        gemini = u.Install("gemini", "0.74.0", "npm", self.brew / "bin/gemini", self.brew)
        rows = b"22 node\n33 /usr/bin/node"
        live = {33}
        with (
            patch.object(u, "command", side_effect=[rows, u.Refusal("command_failed")] * 2),
            patch.object(u, "alive", side_effect=lambda pid: pid in live),
        ):
            with self.assertRaisesRegex(u.Refusal, "process_state_unavailable"):
                u.ensure_stopped(gemini, self.root)
            live.clear()
            u.ensure_stopped(gemini, self.root)

    def test_partial_node_scan_checks_only_the_missing_process(self):
        rows = b"22 node\n33 /usr/bin/node"
        for args in (b"22 node -e 1", b"22 node -e 1\n33"):
            with (
                self.subTest(args=args),
                patch.object(u, "command", side_effect=[rows, args] * 2),
                patch.object(u, "alive", side_effect=[True, False]) as alive,
            ):
                with self.assertRaisesRegex(u.Refusal, "process_state_unavailable"):
                    u.process_images(self.root)
                self.assertEqual(u.process_images(self.root), ["node", "/usr/bin/node"])
                self.assertEqual([call.args[0] for call in alive.call_args_list], [33, 33])

    @unittest.skipIf(os.name == "nt", "POSIX process image paths")
    def test_ps_stops_splitting_node_arguments_at_the_script(self):
        args = b"22 node -r ./hook.js /nowhere/bin/gemini" + b" PRIVATE" * 100
        words = []
        finditer = u.re.finditer

        def counted(pattern, line):
            for match in finditer(pattern, line):
                words.append(match[0])
                yield match

        with (
            patch.object(u, "command", side_effect=[b"22 node", args]),
            patch.object(u.re, "finditer", counted),
            patch.object(os.path, "realpath", return_value="/nowhere/gemini.js") as resolve,
        ):
            images = u.process_images(self.root)
        self.assertEqual((len(args.split()), len(words)), (105, 5))
        resolve.assert_called_once_with("/nowhere/bin/gemini")
        self.assertEqual(images, ["node", "/nowhere/gemini.js"])

    def test_process_scan_checks_each_executable_for_node_once(self):
        rows = "".join(f"{pid} /usr/bin/python3\n" for pid in range(100, 130)).encode()
        rows += b"200 /usr/bin/node\n201 /usr/bin/node\n"
        with (
            patch.object(u, "command", side_effect=[rows, b"200 node -e 1\n201 node -e 2\n"]) as ps,
            patch.object(os.path, "basename", wraps=os.path.basename) as basename,
        ):
            u.process_images(self.root)
        self.assertEqual(basename.call_count, 2)
        self.assertEqual(ps.call_args.args[0][-2:], ["-p", "200,201"])

    def test_a_mac_is_asked_what_only_its_node_programs_run(self):
        said = {
            "pid=,comm=": b"   1 /sbin/launchd\n  22 /opt/homebrew/bin/node\n 333 node\n"
            b" 334 node\n 335 node\n 444 /Applications/A B.app/A B\n",
            "pid=,args=": b"  22 node --max-old-space-size=8043 /nowhere/bin/gemini -p PRIVATE\n"
            b"333 node -r ./PRIVATE.js /nowhere/app.js\n334 node -e PRIVATE /nowhere/x.js\n335 node PRIVATE\n",
        }
        asked = []

        def command(argv, cwd):
            asked.append(argv)
            return said[argv[3]]

        with patch.object(u, "command", side_effect=command):
            images = u.process_images(self.root)
            self.assertEqual(asked[1][-2:], ["-p", "22,333,334,335"])
            self.assertNotIn("PRIVATE", str(images))
            self.assertIn("/Applications/A B.app/A B", images)
            self.assertIn("/nowhere/bin/gemini", images)
            self.assertIn("/nowhere/app.js", images)
            self.assertNotIn("/nowhere/x.js", images)
            said["pid=,comm="] = b"   1 /sbin/launchd\n"
            self.assertEqual(u.process_images(self.root), ["/sbin/launchd"])
            self.assertEqual(len(asked), 3)

    @unittest.skipIf(os.name == "nt", "POSIX umask")
    def test_shared_npm_umask_changes_only_the_child(self):
        old = os.umask(0o077)
        try:
            args = [sys.executable, "-I", "-S", "-c", "import os;print(oct(os.umask(0)))"]
            self.assertEqual(u.command(args, self.root, package_files=True), b"0o22")
            self.assertEqual(u.command(args, self.root), b"0o77")
        finally:
            os.umask(old)

    def test_npm_check_and_apply_refuse_a_script_with_another_version(self):
        install = u.Install("codex", "0.179.0", "npm", self.bin / "codex", self.bin.parent)
        with (
            patch.object(u, "discover", return_value=install),
            patch.object(u, "release", return_value=install.current),
            patch.object(u, "npm_programs", return_value=(self.bin / "node", None)),
            patch.object(u, "command", return_value=b"codex-cli 0.172.0"),
        ):
            for mode in ("--check", "--apply"):
                row = self.cli(mode, "--tool", "codex")["codex"]
                self.assertEqual((row["state"], row["detail"]), ("blocked", "identity_mismatch"), mode)

    def test_npm_refuses_to_repair_a_script_that_answers_as_another_tool(self):
        install = u.Install("codex", "0.172.0", "npm", self.bin / "codex", self.bin.parent)
        with (
            patch.object(u, "discover", return_value=install),
            patch.object(u, "release", return_value=install.current),
            patch.object(u, "process_images", return_value=["/bin/sh"]),
            patch.object(u, "npm_programs", return_value=(self.bin / "node", None)),
            patch.object(u, "command", return_value=b"0.172.0"),
            patch.object(u, "prepare") as prepare,
        ):
            checked = self.cli("--check", "--tool", "codex")["codex"]
            applied = u.apply(install, "0.179.0")
        for row in (checked, applied):
            self.assertEqual((row["state"], row["detail"]), ("blocked", "identity_mismatch"))
        prepare.assert_not_called()

    def test_npm_script_verification_distinguishes_codex_from_gemini(self):
        for tool, current, good, bad in (
            ("codex", "0.172.0", b"codex-cli 0.172.0", b"0.172.0"),
            ("gemini", "0.74.0", b"0.74.0", b"codex-cli 0.74.0"),
        ):
            install = u.Install(tool, current, "npm", self.bin / tool, self.bin.parent)
            with (
                self.subTest(tool=tool),
                patch.object(u, "npm_programs", return_value=(self.root / "node", None)),
                patch.object(u, "command", side_effect=[good, bad]),
            ):
                u.verify(install, self.root)
                with self.assertRaisesRegex(u.Refusal, "identity_mismatch"):
                    u.verify(install, self.root)

    def test_windows_npm_shim_is_only_metadata_and_not_executed(self):
        prefix = self.home / "AppData/Roaming/npm"
        package = prefix / "node_modules/@openai/codex"
        (package / "bin").mkdir(parents=True)
        (package / "bin/codex.js").touch()
        (package / "package.json").write_text(
            json.dumps({"name": "@openai/codex", "bin": {"codex": "bin/codex.js"}, "version": "0.172.0"})
        )
        shim = prefix / "codex.cmd"
        shim.write_text(r'"%dp0%\node_modules\@openai\codex\bin\codex.js"')
        with (
            patch.object(u, "PLATFORM", "windows"),
            patch("shutil.which", return_value=str(shim)),
            patch.object(u, "command") as execute,
        ):
            self.assertEqual(u.discover("codex", self.root).manager, "npm")
            shim.write_text("unexpected")
            with self.assertRaises(u.Refusal):
                u.discover("codex", self.root)
        execute.assert_not_called()

    def test_system_desktop_versions_do_not_compare_against_macos_casks(self):
        app = u.Install("chrome", "159.0.8154.113", "system", Path("Google Chrome"))
        for host in ("windows", "linux"):
            with (
                patch.object(u, "PLATFORM", host),
                patch.object(u, "discover", return_value=app),
                patch.object(u, "public") as fetch,
                patch.object(u, "command") as launch,
            ):
                row = self.cli("--apply", "--tool", "chrome")["chrome"]
            self.assertEqual(row["state"], "manual")
            self.assertIsNone(row["available"])
            fetch.assert_not_called()
            launch.assert_not_called()

    @unittest.skipIf(os.name == "nt", "POSIX child environment")
    def test_commands_isolate_home_environment_stdin_and_stdout(self):
        with patch.dict(os.environ, {"OPENAI_API_KEY": "PRIVATE", "NODE_OPTIONS": "PRIVATE"}):
            data = u.command(
                [
                    sys.executable,
                    "-I",
                    "-S",
                    "-c",
                    "import os,sys;print(os.getenv('HOME'),os.getenv('OPENAI_API_KEY'),os.getenv('NODE_OPTIONS'),len(sys.stdin.read()))",
                ],
                self.root,
            )
        self.assertEqual(data, f"{self.root} None None 0".encode())
        with self.assertRaises(u.Refusal):
            u.command([sys.executable, "-I", "-S", "-c", "print('x' * 2000000)"], self.root)
        with self.assertRaises((FutureTimeout, subprocess.TimeoutExpired)):
            u.command(
                [sys.executable, "-I", "-S", "-c", "import time;time.sleep(15)"], self.root, timeout=0.1
            )

    def test_command_refuses_a_directory_that_would_add_a_path_entry(self):
        exe = self.root / f"bin{os.pathsep}other" / "node"
        with (
            patch.object(subprocess, "Popen", side_effect=AssertionError("unexpected launch")),
            self.assertRaisesRegex(u.Refusal, "unrecognized_path"),
        ):
            u.command([exe, "--version"], self.root)

    def test_incomplete_homebrew_release_metadata_is_named(self):
        formula = u.Install("gemini", "0.73.0", "homebrew-formula", self.bin / "gemini", self.brew, "0.73.0")
        cask = u.Install("devin", "3000.12.32", "homebrew-cask", self.brew / "bin/devin", self.brew, "3000.12.32")
        cases = (
            (formula, {"name": "gemini-cli", "tap": "homebrew/core"}),
            (formula, {"name": "gemini-cli", "tap": "homebrew/core", "versions": []}),
            (formula, {"name": "gemini-cli", "tap": "homebrew/core", "versions": {"stable": None}}),
            (cask, {"token": "devin-cli", "tap": "homebrew/cask"}),
        )
        for install, meta in cases:
            with (
                self.subTest(meta=meta),
                patch.object(u, "public", return_value=json.dumps(meta).encode()),
                self.assertRaisesRegex(u.Refusal, "invalid_metadata"),
            ):
                u.release(install, "latest", self.root)

    def test_malformed_metadata_fails_closed(self):
        for data in (b'{"a":1,"a":2}', b'{"error":"PRIVATE"}', b"[]", b"x" * (u.LIMIT + 1)):
            with self.assertRaises(u.Refusal):
                u.decode(data)
        tool = u.Install("codex", "0.172.0", "npm", self.bin / "codex")
        with (
            patch.object(u, "public", return_value=b'{"name":"@fake/codex","version":"0.177.0"}'),
            self.assertRaises(u.Refusal),
        ):
            u.release(tool, "latest", self.root)

    def test_disabled_or_deprecated_packages_are_manual_before_apply(self):
        gemini = u.Install("gemini", "0.73.0", "homebrew-formula", self.bin / "gemini", self.brew, "0.73.0")
        for flag in ("disabled", "deprecated"):
            meta = {
                "name": "gemini-cli",
                "tap": "homebrew/core",
                "versions": {"stable": "0.74.0"},
                flag: True,
            }
            with (
                self.subTest(flag=flag),
                patch.object(u, "discover", return_value=gemini),
                patch.object(u, "public", return_value=json.dumps(meta).encode()),
                patch.object(u, "apply") as apply,
            ):
                for mode in ("--check", "--apply"):
                    result = self.cli(mode, "--tool", "gemini")["gemini"]
                    self.assertEqual((result["state"], result["detail"]), ("manual", "unsupported_package"))
                apply.assert_not_called()

    def test_native_catalog_requires_exact_architecture_url_and_checksum(self):
        app = u.Install("grok-bot", "1.13.0", "app", u.MAC_APPS / "Grok Bot.app")
        meta = {
            "version": "1.14.0",
            "url": "https://downloads.cursor.com/sand/stable/darwin-arm64/1.14.0/Grok_Bot_1.14.0.dmg",
            "sha256": "e" * 64,
        }
        with patch.object(u.platform, "machine", return_value="arm64"):
            self.assertEqual(u.package_source(app, "1.14.0", meta)[0], "downloads.cursor.com")
            for edit in [
                {"version": "1.14.1"},
                {"url": meta["url"].replace("cursor.com", "cursor.com.example")},
                {"url": meta["url"].replace("stable", "beta")},
                {"url": meta["url"].replace("arm64", "x64")},
                {"sha256": "no_check"},
                {"variations": {"older": dict(meta, sha256="f" * 64)}},
                {"depends_on": {"formula": ["other"]}},
            ]:
                with self.subTest(edit=edit), self.assertRaises(u.Refusal):
                    u.package_source(app, "1.14.0", dict(meta, **edit))
        with patch.object(u.platform, "machine", return_value="x86_64"), self.assertRaises(u.Refusal):
            u.package_source(app, "1.14.0", meta)

    def test_macos_minimum_version_ignores_trailing_zeros(self):
        app = u.Install("grok-bot", "1.13.0", "app", u.MAC_APPS / "Grok Bot.app")
        meta = {
            "version": "1.14.0",
            "url": "https://downloads.cursor.com/sand/stable/darwin-arm64/1.14.0/Grok_Bot_1.14.0.dmg",
            "sha256": "e" * 64,
            "depends_on": {"macos": {">=": ["14.0.0"]}},
        }
        with patch.object(u.platform, "machine", return_value="arm64"):
            with patch.object(u.platform, "mac_ver", return_value=("14.0", ("", "", ""), "")):
                self.assertEqual(u.package_source(app, "1.14.0", meta)[0], "downloads.cursor.com")
            with (
                patch.object(u.platform, "mac_ver", return_value=("13.9", ("", "", ""), "")),
                self.assertRaisesRegex(u.Refusal, "unsupported_platform"),
            ):
                u.package_source(app, "1.14.0", meta)
            for minimum in (None, {}, {">=": "1"}, {">=": [14]}):
                with self.subTest(minimum=minimum), self.assertRaisesRegex(u.Refusal, "unsupported_platform"):
                    u.package_source(app, "1.14.0", dict(meta, depends_on={"macos": minimum}))

    def test_lmstudio_zero_build_orders_after_the_same_version(self):
        current = u.Install("lm-studio", "0.3.9", "app", u.MAC_APPS / "LM Studio.app")
        newer = u.Install("lm-studio", "0.3.9+0", "app", u.MAC_APPS / "LM Studio.app")
        u.validate_pair(current, "0.3.9+0")
        with self.assertRaisesRegex(u.Refusal, "installed_newer"):
            u.validate_pair(newer, "0.3.9")

    def test_lmstudio_build_on_zero_patch_orders_below_higher_patch(self):
        for current in ("0.3.0+1", "0.3.0+2"):
            installed = u.Install("lm-studio", current, "app", u.MAC_APPS / "LM Studio.app")
            u.validate_pair(installed, "0.3.1")
        newer = u.Install("lm-studio", "0.3.1", "app", u.MAC_APPS / "LM Studio.app")
        with self.assertRaisesRegex(u.Refusal, "installed_newer"):
            u.validate_pair(newer, "0.3.0+2")

    def test_fetch_rejects_wrong_digest_redirect_or_unbounded_length(self):
        source = ("downloads.claude.ai", "/fake.zip", "d" * 64)
        for i, (code, size) in enumerate([(200, 3), (302, 3), (200, u.MAX_ARCHIVE + 1), (200, 0)]):
            with patch.object(u.http.client, "HTTPSConnection") as http:
                response = http.return_value.getresponse.return_value
                response.status = code
                response.getheader.return_value = str(size)
                response.read.return_value = b"bad"
                with self.assertRaises(u.Refusal):
                    u.fetch_package(source, self.root / f"target-{i}", u.time.monotonic() + 10)
                if code != 200 or size != 3:
                    response.read.assert_not_called()
                http.return_value.close.assert_called_once()

    def test_fetch_rejects_non_ascii_publisher_checksum(self):
        source = ("downloads.cursor.com", "/lab/1.0/darwin/arm64/agent-cli-package.tar.gz", "d" * 64)
        with (
            patch.object(u, "public", return_value=b"\xff"),
            patch.object(u.http.client, "HTTPSConnection") as http,
            self.assertRaisesRegex(u.Refusal, "checksum_mismatch"),
        ):
            u.fetch_package(source, self.root / "cursor.tar.gz", u.time.monotonic() + 10)
        http.assert_not_called()

    def test_fetch_rejects_malformed_content_length(self):
        source = ("downloads.claude.ai", "/fake.zip", "d" * 64)
        for i, header in enumerate(["invalid", "", "-5", "10, 10", None]):
            with self.subTest(header=header), patch.object(u.http.client, "HTTPSConnection") as http:
                response = http.return_value.getresponse.return_value
                response.status = 200
                response.getheader.return_value = header
                with self.assertRaisesRegex(u.Refusal, "unsupported_package"):
                    u.fetch_package(source, self.root / f"malformed-{i}", u.time.monotonic() + 10)
                response.read.assert_not_called()
                http.return_value.close.assert_called_once()

    def test_fetch_package_tracks_written_bytes_without_polling_file_position(self):
        chunks = [b"chunk"] * 50
        payload = b"".join(chunks)
        digest = u.hashlib.sha256(payload).hexdigest()
        source = ("downloads.claude.ai", "/fake.zip", digest)
        target = self.root / "package.zip"
        calls = 0
        original = Path.open

        class CountedFile:
            def __init__(self, inner):
                self._inner = inner

            def __enter__(self):
                self._inner.__enter__()
                return self

            def __exit__(self, *args):
                return self._inner.__exit__(*args)

            def write(self, data):
                return self._inner.write(data)

            def tell(self):
                nonlocal calls
                calls += 1
                return self._inner.tell()

        def tracked_open(path, *args, **kwargs):
            return CountedFile(original(path, *args, **kwargs))

        with (
            patch.object(u.http.client, "HTTPSConnection") as http,
            patch.object(Path, "open", tracked_open),
        ):
            response = http.return_value.getresponse.return_value
            response.status = 200
            response.getheader.return_value = str(len(payload))
            response.read.side_effect = chunks
            u.fetch_package(source, target, u.time.monotonic() + 10)
        self.assertEqual(calls, 0)
        self.assertEqual(target.read_bytes(), payload)

    def test_rejects_archive_escape_or_writes_through_links(self):
        import zipfile

        archive = self.root / "payload"
        for member in ("dist-package/../out", "dist-package/x/../../out", "/tmp/out", "another/bin"):
            with self.subTest(member=member):
                with u.tarfile.open(archive, "w:gz") as tar:
                    tar.addfile(u.tarfile.TarInfo(member))
                with self.assertRaises(u.Refusal):
                    u.extract_cursor(archive, self.root / "stage")
        for target in ("../outside", "inside"):
            link = zipfile.ZipInfo("Claude.app/link")
            link.external_attr = 0o120777 << 16
            with zipfile.ZipFile(archive, "w") as z:
                z.writestr(link, target)
                z.writestr("Claude.app/link/payload", b"bad")
            with self.assertRaises(u.Refusal):
                u.validate_zip(archive, "Claude.app")

    @unittest.skipIf(os.name == "nt", "POSIX file modes")
    def test_extract_cursor_creates_missing_parent_directories(self):
        archive = self.root / "payload.tar.gz"
        staged = self.root / "stage"
        members = [
            ("dist-package/package.json", b'{"name":"@anysphere/agent-cli-runtime"}', 0o644),
            ("dist-package/node", b"fixture", 0o755),
            ("dist-package/index.js", b"fixture", 0o644),
            ("dist-package/cursor-agent", b"fixture", 0o755),
            ("dist-package/nested/helper.js", b"fixture", 0o644),
        ]
        with u.tarfile.open(archive, "w:gz") as tar:
            for name, data, mode in members:
                info = u.tarfile.TarInfo(name)
                info.size = len(data)
                info.mode = mode
                tar.addfile(info, io.BytesIO(data))
        calls = []
        original = Path.mkdir

        def counted(path, *args, **kwargs):
            calls.append(path)
            return original(path, *args, **kwargs)

        with patch.object(Path, "mkdir", counted):
            u.extract_cursor(archive, staged)
        self.assertEqual(len(calls), 2)
        self.assertEqual((staged / "nested/helper.js").read_bytes(), b"fixture")

    def test_archive_links_are_matched_as_macos_spells_names(self):
        import zipfile

        archive = self.root / "payload"
        for name, member, safe in (
            ("Link", "link/payload", False),
            ("Link", "LINK", False),
            ("\u00e9", "e\u0301/payload", False),
            ("Link", "other/payload", True),
        ):
            link = zipfile.ZipInfo("Claude.app/" + name)
            link.external_attr = 0o120777 << 16
            file = zipfile.ZipInfo("Claude.app/" + member)
            file.external_attr = 0o100644 << 16
            with zipfile.ZipFile(archive, "w") as z:
                z.writestr(link, "inside")
                z.writestr(file, b"data")
            with self.subTest(name=name, member=member):
                if safe:
                    u.validate_zip(archive, "Claude.app")
                else:
                    with self.assertRaisesRegex(u.Refusal, "unsupported_package"):
                        u.validate_zip(archive, "Claude.app")

    def test_archive_link_targets_must_be_valid_utf8(self):
        import zipfile

        archive = self.root / "payload"
        link = zipfile.ZipInfo("Claude.app/link")
        link.external_attr = 0o120777 << 16
        with zipfile.ZipFile(archive, "w") as z:
            z.writestr(link, b"\xff")
        with self.assertRaisesRegex(u.Refusal, "unsupported_package"):
            u.validate_zip(archive, "Claude.app")

    def test_archive_link_targets_must_be_nonempty_and_bounded(self):
        import zipfile

        archive = self.root / "payload"
        for target in ("", "a" * 4096):
            link = zipfile.ZipInfo("Claude.app/link")
            link.external_attr = 0o120777 << 16
            with zipfile.ZipFile(archive, "w") as z:
                z.writestr(link, target)
            with self.subTest(size=len(target)), self.assertRaisesRegex(u.Refusal, "unsupported_package"):
                u.validate_zip(archive, "Claude.app")

    def test_archive_links_cannot_climb_out_through_another_link(self):
        import zipfile

        archive = self.root / "payload"
        for target, safe in (("up/../../../x", False), ("../../Versions/Current/Claude", True)):
            with zipfile.ZipFile(archive, "w") as z:
                for name, dest in (("up", "../.."), ("out", target)):
                    link = zipfile.ZipInfo("Claude.app/a/b/c/" + name)
                    link.external_attr = 0o120777 << 16
                    z.writestr(link, dest)
            with self.subTest(target=target):
                if safe:
                    u.validate_zip(archive, "Claude.app")
                else:
                    with self.assertRaisesRegex(u.Refusal, "unsupported_package"):
                        u.validate_zip(archive, "Claude.app")

    def test_validate_zip_normalizes_simple_link_targets_once(self):
        import posixpath
        import zipfile

        archive = self.root / "payload"
        with zipfile.ZipFile(archive, "w") as z:
            for i in range(50):
                link = zipfile.ZipInfo(f"Claude.app/Contents/Frameworks/F{i}.framework/Resources")
                link.external_attr = 0o120777 << 16
                z.writestr(link, "Versions/Current/Resources")
        with patch.object(posixpath, "normpath", wraps=posixpath.normpath) as normalize:
            u.validate_zip(archive, "Claude.app")
        self.assertEqual(normalize.call_count, 50)

    def test_validate_zip_checks_link_ancestors_without_building_paths(self):
        import zipfile

        archive = self.root / "payload"
        with zipfile.ZipFile(archive, "w") as z:
            link = zipfile.ZipInfo("Claude.app/Contents/link")
            link.external_attr = 0o120777 << 16
            z.writestr(link, "inside")
            for i in range(50):
                file = zipfile.ZipInfo(f"Claude.app/Contents/Resources/file-{i}")
                file.external_attr = 0o100644 << 16
                z.writestr(file, b"data")
        with patch.object(u, "Path", wraps=Path) as path:
            u.validate_zip(archive, "Claude.app")
        self.assertEqual(path.call_count, 0)

    def test_validate_zip_skips_unicode_normalization_for_ascii_names(self):
        import unicodedata
        import zipfile

        archive = self.root / "payload"
        with zipfile.ZipFile(archive, "w") as z:
            for i in range(50):
                file = zipfile.ZipInfo(f"Claude.app/Contents/Resources/File-{i}")
                file.external_attr = 0o100644 << 16
                z.writestr(file, b"data")
        with patch.object(unicodedata, "normalize", wraps=unicodedata.normalize) as normalize:
            u.validate_zip(archive, "Claude.app")
        self.assertEqual(normalize.call_count, 0)

    def test_validate_zip_normalizes_a_shared_unicode_folder_once(self):
        import unicodedata
        import zipfile

        archive = self.root / "payload"
        with zipfile.ZipFile(archive, "w") as z:
            for i in range(50):
                file = zipfile.ZipInfo(f"Claude.app/Contents/Caf\u00e9/File-{i}")
                file.external_attr = 0o100644 << 16
                z.writestr(file, b"data")
        with patch.object(unicodedata, "normalize", wraps=unicodedata.normalize) as normalize:
            u.validate_zip(archive, "Claude.app")
        self.assertEqual(normalize.call_count, 1)
        with zipfile.ZipFile(archive, "a") as z:
            file = zipfile.ZipInfo("Claude.app/Contents/Cafe\u0301/file-0")
            file.external_attr = 0o100644 << 16
            z.writestr(file, b"data")
        with self.assertRaisesRegex(u.Refusal, "unsupported_package"):
            u.validate_zip(archive, "Claude.app")

    def test_validate_zip_checks_each_ancestor_directory_once(self):
        import zipfile

        archive = self.root / "payload"
        prefix = "Claude.app/Contents/" + "/".join(f"d{i}" for i in range(24))
        with zipfile.ZipFile(archive, "w") as z:
            link = zipfile.ZipInfo("Claude.app/Contents/link")
            link.external_attr = 0o120777 << 16
            z.writestr(link, "inside")
            for i in range(50):
                file = zipfile.ZipInfo(f"{prefix}/file-{i}")
                file.external_attr = 0o100644 << 16
                z.writestr(file, b"data")
        with patch.object(u, "require", wraps=u.require) as check:
            u.validate_zip(archive, "Claude.app")
        self.assertEqual(check.call_count, 130)

    @unittest.skipIf(os.name == "nt", "POSIX symlinks")
    def test_grok_dmg_detaches_without_following_a_linked_app(self):
        install = u.Install("grok-bot", "1.13.0", "app", u.MAC_APPS / "Grok Bot.app")
        mount = self.root / "volume"

        def command(argv, cwd, **kwargs):
            if argv[1] == "attach":
                (mount / "Grok Bot.app").symlink_to(self.home)
                return plistlib.dumps({"system-entities": [{"mount-point": str(mount)}]})
            self.assertEqual(argv, ["/usr/bin/hdiutil", "detach", mount])

        with (
            patch.object(u, "command", side_effect=command) as call,
            patch.object(Path, "is_mount", return_value=True),
            patch.object(Path, "is_dir", autospec=True, side_effect=Path.is_dir) as check,
            self.assertRaisesRegex(u.Refusal, "identity_mismatch"),
        ):
            u.stage_app(install, self.root / "image", self.root, self.root)
        check.assert_not_called()
        self.assertEqual(call.call_count, 2)

    def test_grok_dmg_reads_only_its_private_mount_and_always_detaches(self):
        stage = self.root / "stage"
        stage.mkdir()
        mount = stage / "volume"
        install = u.Install("grok-bot", "1.13.0", "app", u.MAC_APPS / "Grok Bot.app")

        def command(argv, *args, **kwargs):
            if argv[1] == "attach":
                self.assertTrue({"-readonly", "-nobrowse", "-noautoopen"} <= set(argv))
                (mount / "Grok Bot.app").mkdir()
                return plistlib.dumps({"system-entities": [{"mount-point": str(mount)}]})
            if argv[0] == "/usr/bin/ditto":
                raise u.Refusal("copy_failed")
            self.assertEqual(argv, ["/usr/bin/hdiutil", "detach", mount])

        with (
            patch.object(u, "command", side_effect=command) as call,
            patch.object(Path, "is_mount", return_value=True),
        ):
            with self.assertRaisesRegex(u.Refusal, "copy_failed"):
                u.stage_app(install, self.root / "image", stage, self.root)
            self.assertEqual(call.call_count, 3)

    @staticmethod
    def rename_fixture(src, dst, *, swap):
        if sys.platform == "darwin":
            return u.rename_macos(src, dst, swap=swap)
        if swap:
            tmp = src.with_name("exchange")
            dst.rename(tmp)
            src.rename(dst)
            tmp.rename(src)
        else:
            if os.path.lexists(dst):
                raise u.Refusal("rename_failed")
            src.rename(dst)

    @contextlib.contextmanager
    def package_fixture(self, fetch):
        with (
            patch.object(u, "catalog", return_value={}),
            patch.object(u, "package_source", return_value=("example.com", "/never", "c" * 64)),
            patch.object(u, "fetch_package", side_effect=fetch),
            patch.object(u, "process_images", return_value=["/bin/unrelated"]) as images,
            patch.object(u, "command", return_value=b"Enrolled via DEP: No\nMDM enrollment: No"),
            patch.object(
                u, "rename_macos", u.rename_macos if sys.platform == "darwin" else self.rename_fixture
            ),
        ):
            yield images

    def cursor_fixture(self):
        current = "2026.11.05-86047df"
        target = "2026.12.15-99da7c2"
        versions = self.home / ".local/share/cursor-agent/versions"
        folder = versions / current
        folder.mkdir(parents=True)
        for name in ("index.js", "node", "cursor-agent", "package.json"):
            file = folder / name
            file.write_text(
                '{"name":"@anysphere/agent-cli-runtime"}' if name == "package.json" else "fixture"
            )
            file.chmod(0o755)
        for name in ("agent", "cursor-agent"):
            (self.bin / name).symlink_to(folder / "cursor-agent")

        def fetch(source, archive, deadline):
            with u.tarfile.open(archive, "w:gz") as tar:
                tar.add(folder, arcname="dist-package")

        return u.discover("cursor-cli", self.root), target, fetch

    @unittest.skipIf(os.name == "nt", "macOS symlink layouts")
    def test_extract_cursor_stops_at_the_first_known_parent(self):
        install, _, fetch = self.cursor_fixture()
        shared = "/".join(f"d{i}" for i in range(24))
        folder = install.path.resolve().parent / shared
        for i in range(50):
            (folder / f"package-{i}").mkdir(parents=True)
        archive = self.root / "payload.tar.gz"
        staged = self.root / "stage"
        fetch(None, archive, None)
        above = set(staged.parents)
        parents = Path.parents.fget
        calls = []

        def counted(path):
            for parent in parents(path):
                if parent not in above:
                    calls.append(parent)
                yield parent

        with patch.object(Path, "parents", property(counted)):
            u.extract_cursor(archive, staged)
        self.assertEqual(len(calls), 24 + 50)
        self.assertTrue(all((staged / shared / f"package-{i}").is_dir() for i in range(50)))

    @unittest.skipIf(os.name == "nt", "macOS symlink layouts")
    def test_extract_cursor_keeps_at_most_one_tar_header(self):
        install, _, fetch = self.cursor_fixture()
        folder = install.path.resolve().parent
        for i in range(50):
            (folder / f"helper-{i}.js").write_bytes(b"fixture")
        archive = self.root / "payload.tar.gz"
        staged = self.root / "stage"
        fetch(None, archive, None)
        kept = []
        original = u.tarfile.TarFile.next

        def counted(bundle):
            item = original(bundle)
            kept.append(len(bundle.members))
            return item

        with patch.object(u.tarfile.TarFile, "next", counted):
            u.extract_cursor(archive, staged)
        self.assertEqual(max(kept), 1)
        for path in folder.iterdir():
            self.assertEqual((staged / path.name).read_bytes(), path.read_bytes())

    @unittest.skipIf(os.name == "nt", "macOS symlink layouts")
    def test_cursor_replaces_only_owned_matching_launchers_and_keeps_old_package(self):
        install, target, fetch = self.cursor_fixture()
        old = install.path.resolve()
        with self.package_fixture(fetch), patch.object(u, "probed", return_value=target):
            result = u.apply(install, target)
        self.assertEqual((result["state"], result["current"]), ("updated", target), result)
        self.assertTrue(old.exists())
        self.assertEqual(install.path.resolve().parent.name, target)
        self.assertEqual((self.bin / "agent").resolve(), install.path.resolve())
        self.assertFalse((self.bin / ".spool-recovery-cursor-cli").exists())

    @unittest.skipIf(os.name == "nt", "macOS symlink layouts")
    def test_cursor_verification_failure_restores_both_links_without_touching_other_files(self):
        install, target, fetch = self.cursor_fixture()
        old = install.path.resolve()
        with self.package_fixture(fetch), patch.object(u, "probed", return_value="wrong"):
            result = u.apply(install, target)
        self.assertEqual((result["state"], result["detail"]), ("failed", "restored_previous"), result)
        self.assertEqual(install.path.resolve(), old)
        self.assertEqual((self.bin / "agent").resolve(), old)
        self.assertFalse((old.parent.parent / target).exists())

    @unittest.skipIf(os.name == "nt", "macOS symlink layouts")
    def test_cursor_does_not_repoint_a_different_agent_or_managed_device(self):
        install, target, fetch = self.cursor_fixture()
        with patch.object(u, "command", return_value=b"Enrolled via DEP: No\nMDM enrollment: Yes"):
            with self.assertRaisesRegex(u.Refusal, "managed_installation"):
                u.mac_policy(install, self.root)
        alias = self.bin / "agent"
        with self.package_fixture(fetch), patch.object(u, "fetch_package") as download:
            for dest in (None, self.root / "PRIVATE", self.root):
                with self.subTest(dest=dest):
                    alias.unlink(missing_ok=True)
                    if dest is not None:
                        alias.symlink_to(dest)
                    result = u.apply(install, target)
                    self.assertEqual((result["state"], result["detail"]), ("blocked", "launcher_mismatch"))
                    if dest is None:
                        self.assertFalse(os.path.lexists(alias))
                    else:
                        self.assertEqual(alias.readlink(), dest)
            download.assert_not_called()
        self.assertEqual(install.path.resolve().parent.name, install.current)

    @unittest.skipIf(os.name == "nt", "macOS app layouts")
    def test_staged_app_rechecks_running_processes_before_exchange(self):
        app = u.MAC_APPS / "Claude.app"
        tool = "claude-desktop"
        target = "19.2.0"

        def bundle(folder, v):
            (folder / "Contents").mkdir(parents=True)
            meta = {"CFBundleIdentifier": u.APPS[tool][1], "CFBundleShortVersionString": v}
            (folder / "Contents/Info.plist").write_bytes(plistlib.dumps(meta))
            return folder

        bundle(app, "19.1.0")
        install = u.discover(tool, self.root)
        for running in (True, False):
            with (
                self.subTest(running=running),
                self.package_fixture(lambda *_: None) as images,
                patch.object(
                    u, "stage_app", side_effect=lambda i, a, s, c: bundle(s / "Claude.app", target)
                ),
                patch.object(u, "check_bundle") as validate,
            ):
                if running:
                    images.side_effect = [["/bin/other"], [str(app / "Contents/MacOS/Claude")]]
                result = u.apply(install, target)
                self.assertEqual(result["state"], "running" if running else "updated", result)
                self.assertEqual(validate.call_count, 1 if running else 2)
                self.assertEqual(
                    u.discover(tool, self.root).current, install.current if running else target
                )

    @unittest.skipIf(os.name == "nt", "macOS symlink layouts")
    def test_refused_first_rename_removes_the_stage(self):
        install, target, fetch = self.cursor_fixture()
        with (
            self.package_fixture(fetch),
            patch.object(u, "rename_macos", side_effect=u.Refusal("rename_failed")) as rename,
        ):
            result = u.apply(install, target)
        self.assertEqual((result["state"], result["detail"]), ("blocked", "rename_failed"), result)
        rename.assert_called_once()
        self.assertEqual(u.discover("cursor-cli", self.root), install)
        self.assertFalse((self.bin / ".spool-recovery-cursor-cli").exists())

    @unittest.skipIf(os.name == "nt", "macOS symlink layouts")
    def test_interrupt_after_a_swap_keeps_the_stage(self):
        install, target, fetch = self.cursor_fixture()
        old = install.path.resolve()
        with (
            self.package_fixture(fetch),
            patch.object(u, "probed", side_effect=KeyboardInterrupt),
            self.assertRaises(KeyboardInterrupt),
        ):
            u.apply(install, target)
        self.assertEqual(install.path.resolve().parent.name, target)
        marker = self.bin / ".spool-recovery-cursor-cli"
        self.assertEqual((marker / "cursor-agent").resolve(), old)
        self.assertEqual((marker / "agent").resolve(), old)

    @unittest.skipIf(os.name == "nt", "macOS symlink layouts")
    def test_uncertain_replacement_keeps_old_links_and_blocks_replay(self):
        install, target, fetch = self.cursor_fixture()
        old = install.path.resolve()
        with self.package_fixture(fetch) as images, patch.object(u, "probed", return_value="wrong"):
            images.side_effect = [["/bin/other"], ["/bin/other"], [str(install.path)]]
            result = u.apply(install, target)
        self.assertEqual(result["detail"], "recovery_required", result)
        marker = self.bin / ".spool-recovery-cursor-cli"
        self.assertEqual((marker / "cursor-agent").resolve(), old)
        self.assertEqual((marker / "agent").resolve(), old)
        with patch.object(u, "public") as public, patch.object(u, "apply") as update:
            result = self.cli("--apply", "--tool", "cursor-cli")["cursor-cli"]
            self.assertEqual((result["state"], result["detail"]), ("blocked", "recovery_required"))
            update.assert_not_called()
            public.assert_not_called()

    @unittest.skipIf(os.name == "nt", "macOS app and symlink ownership")
    def test_native_ownership_permissions_and_operator_controls(self):
        install, _, _ = self.cursor_fixture()
        with (
            patch.object(u.os, "getuid", return_value=os.getuid() + 1),
            self.assertRaisesRegex(u.Refusal, "permissions_mismatch"),
        ):
            u.cursor_links(install)
        with (
            patch.dict(os.environ, {"DISABLE_UPDATES": "1"}),
            self.assertRaisesRegex(u.Refusal, "updates_disabled"),
        ):
            u.mac_policy(install, self.root)
        install.path.resolve().chmod(0o775)
        with self.assertRaisesRegex(u.Refusal, "permissions_mismatch"):
            u.cursor_links(install)
        app = u.Install("claude-desktop", "19.1.0", "app", u.MAC_APPS / "Claude.app")
        for image in ("Claude Helper (Renderer)", "/Caches/com.anthropic.claudefordesktop.ShipIt/ShipIt"):
            with (
                patch.object(u, "process_images", return_value=[image]),
                self.assertRaisesRegex(u.Refusal, "process_running"),
            ):
                u.ensure_stopped(app, self.root)

    @unittest.skipIf(os.name == "nt", "macOS app layout")
    def test_bundle_gatekeeper_and_exact_version_are_required(self):
        app = u.MAC_APPS / "Claude.app"
        executable = app / "Contents/MacOS/Claude"
        executable.parent.mkdir(parents=True)
        executable.write_bytes(b"fixture")
        (app / "Contents/Info.plist").write_bytes(
            plistlib.dumps(
                {
                    "CFBundleExecutable": "Claude",
                    "CFBundleShortVersionString": "19.1.0",
                    "CFBundleIdentifier": u.APPS["claude-desktop"][1],
                }
            )
        )
        executable.chmod(0o644)
        with (
            patch.object(u, "command", return_value=b"arm64") as command,
            patch.object(u.platform, "machine", return_value="arm64"),
            self.assertRaisesRegex(u.Refusal, "permissions_mismatch"),
        ):
            u.check_bundle(app, "claude-desktop", "19.1.0", self.root)
        command.assert_not_called()
        executable.chmod(0o755)
        with patch.object(u, "command", side_effect=[b"", b"", u.Refusal("gatekeeper_failed")]) as command:
            with self.assertRaisesRegex(u.Refusal, "gatekeeper_failed"):
                u.check_bundle(app, "claude-desktop", "19.1.0", self.root)
            self.assertEqual(command.call_args.args[0][0], "/usr/sbin/spctl")
            self.assertIn("Q6L2SF6YDW", " ".join(map(str, command.call_args_list[0].args[0])))
        with patch.object(u, "command") as command, self.assertRaises(u.Refusal):
            u.check_bundle(app, "claude-desktop", "20.0.0", self.root)
        command.assert_not_called()
        with patch.object(u, "command", side_effect=[b"", b"", FutureTimeout()]) as command:
            with self.assertRaisesRegex(u.Refusal, "preflight_timeout"):
                u.check_bundle(app, "claude-desktop", "19.1.0", self.root)
            self.assertEqual(command.call_args.args[0][0], "/usr/sbin/spctl")
            self.assertEqual(command.call_args.kwargs["timeout"], 75)

    @unittest.skipIf(os.name == "nt", "macOS app layout")
    def test_bundle_minimum_system_version_accepts_major_only(self):
        app = u.MAC_APPS / "Claude.app"
        executable = app / "Contents/MacOS/Claude"
        executable.parent.mkdir(parents=True)
        executable.write_bytes(b"fixture")
        (app / "Contents/Info.plist").write_bytes(
            plistlib.dumps(
                {
                    "CFBundleExecutable": "Claude",
                    "CFBundleShortVersionString": "19.1.0",
                    "CFBundleIdentifier": u.APPS["claude-desktop"][1],
                    "LSMinimumSystemVersion": "14",
                }
            )
        )
        executable.chmod(0o755)
        with (
            patch.object(u, "command", return_value=b"arm64"),
            patch.object(u.platform, "machine", return_value="arm64"),
        ):
            with patch.object(u.platform, "mac_ver", return_value=("14.2", ("", "", ""), "")):
                u.check_bundle(app, "claude-desktop", "19.1.0", self.root)
            with (
                patch.object(u.platform, "mac_ver", return_value=("13.9", ("", "", ""), "")),
                self.assertRaisesRegex(u.Refusal, "unsupported_platform"),
            ):
                u.check_bundle(app, "claude-desktop", "19.1.0", self.root)
            plist = app / "Contents/Info.plist"
            info = plistlib.loads(plist.read_bytes())
            for minimum in ("", False):
                plist.write_bytes(plistlib.dumps(dict(info, LSMinimumSystemVersion=minimum)))
                with self.subTest(minimum=minimum), self.assertRaisesRegex(u.Refusal, "unsupported_platform"):
                    u.check_bundle(app, "claude-desktop", "19.1.0", self.root)

    @unittest.skipIf(os.name == "nt", "POSIX symlinks")
    def test_bundle_refuses_a_linked_macos_folder_before_checking_the_executable(self):
        app = self.bundle(u.MAC_APPS / "Claude.app", "claude-desktop", "19.1.0", CFBundleExecutable="Claude")
        executable = app / "Contents/MacOS/Claude"
        (self.bin / "Claude").touch()
        executable.parent.symlink_to(self.bin)
        with (
            patch.object(Path, "lstat", autospec=True, side_effect=Path.lstat) as check,
            self.assertRaisesRegex(u.Refusal, "unrecognized_path"),
        ):
            u.check_bundle(app, "claude-desktop", "19.1.0", self.root)
        self.assertNotIn(executable, [call.args[0] for call in check.call_args_list])

    @unittest.skipIf(os.name == "nt", "macOS app layout")
    def test_bundle_requires_string_executable_metadata(self):
        app = u.MAC_APPS / "Claude.app"
        (app / "Contents").mkdir(parents=True)
        base = {
            "CFBundleShortVersionString": "19.1.0",
            "CFBundleIdentifier": u.APPS["claude-desktop"][1],
        }
        for info in (base, {**base, "CFBundleExecutable": 123}):
            (app / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
            with (
                self.subTest(info=info),
                patch.object(u, "command") as command,
                self.assertRaisesRegex(u.Refusal, "invalid_metadata"),
            ):
                u.check_bundle(app, "claude-desktop", "19.1.0", self.root)
            command.assert_not_called()

    @unittest.skipIf(os.name == "nt", "POSIX directory permissions")
    def test_private_stage_inherits_only_installed_group_and_rechecks_identity(self):
        stage = self.root / "stage"
        stage.mkdir(mode=0o700)
        marker = u.fingerprint(stage)
        group = max(os.getgroups() + [os.getgid(), marker[3]]) + 1
        with patch.object(os, "fchown") as change:
            u.prepare_directory_group(stage, marker, marker[3])
            with self.assertRaisesRegex(u.Refusal, "permissions_mismatch"):
                u.prepare_directory_group(stage, marker, group)
            change.assert_not_called()
        with patch.object(os, "getgroups", return_value=[group]), patch.object(os, "fchown") as change:
            with self.assertRaisesRegex(u.Refusal, "permissions_mismatch"):
                u.prepare_directory_group(stage, marker, group)
            self.assertEqual(change.call_args.args[1:], (-1, group))
            change.reset_mock()
            expected = (*marker[:3], group, marker[4])
            with patch.object(u, "fingerprint", return_value=expected):
                u.prepare_directory_group(stage, marker, group)
            self.assertEqual(change.call_count, 1)
            change.reset_mock()
            stage.chmod(0o755)
            with self.assertRaisesRegex(u.Refusal, "plan_changed"):
                u.prepare_directory_group(stage, u.fingerprint(stage), group)
            stage.rename(stage.with_name("prior"))
            stage.mkdir(mode=0o700)
            with self.assertRaisesRegex(u.Refusal, "plan_changed"):
                u.prepare_directory_group(stage, marker, group)
            change.assert_not_called()


if __name__ == "__main__":
    unittest.main()
