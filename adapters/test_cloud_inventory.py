"""Offline probes for version-gated, non-interactive CLI capability discovery."""

from concurrent.futures import TimeoutError as FutureTimeout
import builtins
import errno
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch
import weakref

import cloud_inventory as cloud
import together

VERSION = {
    "codex": "codex-cli 0.179.0", "claude": "2.1.354 (Claude Code)",
    "devin": "devin 3000.17.27 (42de450d5a72)", "grok": "grok 1.0.116 (d45bc0d81417)",
}
ACTIVE = ("agents", "--json", "--setting-sources", "")
AGENT = {"kind": "interactive", "startedAt": 42, "cwd": "PRIVATE_path", "pid": 123, "status": "busy",
         "sessionId": "PRIVATE_id", "name": "PRIVATE_name"}
BACKGROUND = {"kind": "background", "startedAt": 43, "cwd": "PRIVATE_path",
              "id": "PRIVATE_id2", "state": "blocked"}


class InventoryTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        (self.root / ".claude").mkdir()
        self.calls = []
        if hasattr(cloud.system_directory, "cache_clear"):
            cloud.system_directory.cache_clear()
        cloud.present.cache_clear()
        for item in (patch.object(cloud, "SEARCH", (self.root,)),
                     patch.dict(os.environ, HOME=str(self.root), USERPROFILE=str(self.root))):
            item.start()
            self.addCleanup(item.stop)

    def inspect(self, tool, top, additional=None, version=None):
        self.calls = []
        commands = {("--version",): version or VERSION[tool], ("--help",): f"Usage: {tool} [OPTIONS]\n{top}"}
        commands.update(additional or {})

        def run(binary, argv, cwd, deadline, **kw):
            self.assertEqual(binary, self.root / tool)
            self.assertNotEqual(cwd, self.root)
            if tool == "grok":
                self.assertEqual(argv[0], "--no-auto-update")
                argv = argv[1:]
            self.calls.append(tuple(argv))
            self.assertIn(tuple(argv), commands, "unexpected command")
            self.assertTrue(argv[-1] in ("--help", "--version") or tuple(argv) == ACTIVE)
            if tuple(argv) == ACTIVE:
                self.assertEqual(kw["profile"], self.root / ".claude")
            else:
                self.assertNotIn("profile", kw)
            result = commands[tuple(argv)]
            if isinstance(result, Exception):
                raise result
            return result

        with patch.object(cloud, "executable", return_value=self.root / tool), \
                patch.object(cloud, "run", side_effect=run):
            row = cloud.probe(tool, time.monotonic() + 5)
        self.assertNotIn("PRIVATE", json.dumps(row))
        self.assertEqual(row["evidence"], sorted(set(row["evidence"])))
        return row

    def test_modern_codex_exec_and_agents_have_independent_cloud_flags(self):
        top = "Commands:\n  agents   Command center\n  exec   Run non-interactively\nOptions:\n      --cloud"
        row = self.inspect("codex", top, {
            ("exec", "--help"): "Usage: codex exec [OPTIONS]\n      --cloud\n      --env <ID>\n"
                               "      --json\n  -o, --output-last-message <FILE>",
            ("agents", "--help"): "Usage: codex agents [OPTIONS]\n      --cloud",
        })
        self.assertEqual(row, {"state":"ok", "cli_version":"0.179.0", "local":True, "cloud":True,
                               "active_local":None, "evidence":["codex_agents_cloud", "codex_env",
                               "codex_exec", "codex_exec_cloud", "codex_json", "codex_output_last_message"]})
        self.assertNotIn(("cloud", "--help"), self.calls)
        row = self.inspect("codex", top, {
            ("exec", "--help"): "Usage: codex exec [OPTIONS]\n      --json",
            ("agents", "--help"): "Usage: codex agents [OPTIONS]\n      --no-daemon",
        })
        self.assertTrue(row["local"])
        self.assertFalse(row["cloud"])

    def test_tab_separated_usage_still_proves_local_execution(self):
        row = self.inspect("codex", "Commands:\n  exec   Run non-interactively", {
            ("exec", "--help"): "Usage: codex\texec [OPTIONS]\n      --json",
        })
        self.assertTrue(row["local"])
        self.assertEqual(row["evidence"], ["codex_exec", "codex_json"])

    def test_flagless_codex_exec_help_still_proves_local_execution(self):
        row = self.inspect("codex", "Commands:\n  exec <prompt>   Run non-interactively", {
            ("exec", "--help"): "Usage: codex exec <prompt>\n",
        })
        self.assertTrue(row["local"])
        self.assertEqual(row["evidence"], ["codex_exec"])
        self.assertIn(("exec", "--help"), self.calls)

    def test_legacy_cloud_requires_exact_command_and_exec_subcommand(self):
        for subcmd, available in (("list", False), ("exec", True)):
            row = self.inspect("codex", "Commands:\n  cloud    Legacy cloud", {
                ("cloud", "--help"): f"Usage: codex cloud [OPTIONS]\nCommands:\n  {subcmd}  Task",
            })
            self.assertEqual(row["cloud"], available)
            self.assertFalse(row["local"])
        self.assertFalse(self.inspect("codex", "Options:\n      --remote <ADDR>")["cloud"])

    def test_claude_remote_control_does_not_assert_remote_compute(self):
        row = self.inspect("claude", "  -p, --print <input>\n  --remote-control [name]\n  --environment <id>")
        self.assertEqual(row["evidence"], ["claude_environment", "claude_print", "claude_remote_control"])
        self.assertFalse(row["cloud"])
        self.assertTrue(row["local"])
        self.assertIsNone(row["active_local"])

    def test_claude_json_exposes_only_a_count_of_recognized_active_local_sessions(self):
        top = "Options:\n  --cloud [description]\n  -p, --print\nCommands:\n  agents [options]  Agents"
        help_text = "Usage: claude agents [options]\n  --json   Print active sessions\n  --setting-sources <list>"
        for value, expected in [(json.dumps([AGENT, BACKGROUND]), 2), ("[]", 0),
                                ('{"sessions":[]}', None), (json.dumps([AGENT, AGENT]), None),
                                (json.dumps([{**AGENT, "kind":"cloud"}]), None),
                                (json.dumps([{**BACKGROUND, "state":"done"}]), None),
                                (json.dumps([{**AGENT, "cloud":True}]), None),
                                (json.dumps([{**AGENT, "pid":True}]), None),
                                ('[{"kind":1,"kind":2}]', None), ("[NaN]", None),
                                (json.dumps([AGENT] * (cloud.MAX_SESSIONS+1)), None), (FutureTimeout(), None)]:
            row = self.inspect("claude", top, {("agents","--help"):help_text, ACTIVE:value})
            self.assertEqual(row["active_local"], expected)
            self.assertTrue(row["cloud"])
            self.assertIn("claude_agents_json", row["evidence"])
            self.assertEqual(self.calls.count(ACTIVE), 1)

    def test_symlinked_claude_profile_is_counted_after_resolution(self):
        target = self.root / "target-claude"
        target.mkdir()
        (self.root / ".claude").rmdir()
        (self.root / ".claude").symlink_to(target, target_is_directory=True)
        with patch.object(cloud, "WINDOWS", False):
            row = self.inspect("claude", "Commands:\n  agents [options]  Agents", {
                ("agents", "--help"): "Usage: claude agents\n  --json\n"
                                     "  --setting-sources <list>",
                ACTIVE: "[]",
            })
        self.assertEqual(row["active_local"], 0)
        self.assertIn(ACTIVE, self.calls)

    def test_windows_claude_scan_does_not_follow_a_linked_profile(self):
        target = self.root / "target-claude"
        target.mkdir()
        profile = self.root / ".claude"
        profile.rmdir()
        profile.symlink_to(target, target_is_directory=True)
        followed = []
        real_stat = Path.stat

        def stat_call(path, **how):
            if path == profile and how.get("follow_symlinks", True):
                followed.append(path)
            return real_stat(path, **how)

        with patch.object(cloud, "WINDOWS", True), patch.object(Path, "stat", stat_call):
            row = self.inspect("claude", "Commands:\n  agents [options]  Agents", {
                ("agents", "--help"): "Usage: claude agents\n  --json\n"
                                     "  --setting-sources <list>",
                ACTIVE: "[]",
            })
        self.assertEqual(followed, [])
        self.assertIsNone(row["active_local"])
        self.assertNotIn(ACTIVE, self.calls)

    def test_missing_count_protocol_or_profile_never_falls_back_to_history(self):
        top = "Commands:\n  agents [options]"
        for flags in ("  --all", "  --json", "  --json-schema <spec>\n  --setting-sources <sources>"):
            row=self.inspect("claude", top, {("agents","--help"):f"Usage: claude agents\n{flags}"})
            self.assertIsNone(row["active_local"])
            self.assertNotIn(ACTIVE,self.calls)
        (self.root / ".claude").rmdir()
        row = self.inspect("claude", top, {
            ("agents","--help"):"Usage: claude agents\n  --json\n  --setting-sources <list>",
        })
        self.assertIn("claude_agents_json", row["evidence"])
        self.assertIsNone(row["active_local"])
        self.assertNotIn(ACTIVE,self.calls)

    def test_missing_home_database_entry_does_not_lose_inventory(self):
        top = "Options:\n  -p, --print\nCommands:\n  agents [options]  Agents"
        additional = {
            ("agents", "--help"): "Usage: claude agents\n  --json\n"
                                 "  --setting-sources <list>",
            ACTIVE: "[]",
        }
        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "home", side_effect=KeyError("PRIVATE_uid")), \
                patch.object(Path, "is_file", return_value=False):
            row = self.inspect("claude", top, additional)
            report = cloud.report()
        self.assertNotIn("PRIVATE", json.dumps((row, report)))
        self.assertEqual(row["state"], "ok")
        self.assertTrue(row["local"])
        self.assertIsNone(row["active_local"])
        self.assertIn("claude_agents_json", row["evidence"])
        self.assertNotIn(ACTIVE, self.calls)
        self.assertEqual(report["computer_use"],
                         {"freefall": False, "noca": False, "chatgpt_desktop": False})

    def test_claude_active_count_ignores_relative_home(self):
        real = Path.is_dir

        def is_dir(path):
            return path == Path("relative") / ".claude" or real(path)

        with patch.object(Path, "home", return_value=Path("relative")), \
                patch.object(Path, "is_symlink", return_value=False), \
                patch.object(Path, "is_dir", is_dir):
            row = self.inspect("claude", "Commands:\n  agents [options]", {
                ("agents", "--help"): "Usage: claude agents\n  --json\n  --setting-sources <list>",
                ACTIVE: "[]",
            })
        self.assertIsNone(row["active_local"])
        self.assertNotIn(ACTIVE, self.calls)

    def test_claude_active_count_ignores_network_home(self):
        home = Path("//evil/share")
        touched = []
        additional = {
            ("agents", "--help"): "Usage: claude agents\n  --json\n  --setting-sources <list>",
            ACTIVE: "[]",
        }

        def lstat(path):
            touched.append(path)
            raise OSError()

        for windows in (True, False):
            touched.clear()
            with patch.object(Path, "home", return_value=home), \
                    patch.object(Path, "lstat", lstat), \
                    patch.object(cloud, "WINDOWS", windows):
                row = self.inspect("claude", "Commands:\n  agents [options]",
                                   additional)
            self.assertIsNone(row["active_local"])
            self.assertNotIn(ACTIVE, self.calls)
            self.assertNotIn(home / ".claude", touched)

    def test_each_claude_scan_reads_the_profile_once(self):
        reads = []
        profile = self.root / ".claude"
        real_stat = Path.stat
        real_lstat = Path.lstat

        def stat_call(path, **how):
            # Newer Pythons make `lstat` out of this.
            if path == profile and how.get("follow_symlinks", True):
                reads.append("stat")
            return real_stat(path, **how)

        def lstat_call(path):
            if path == profile:
                reads.append("lstat")
            return real_lstat(path)

        additional = {
            ("agents", "--help"): "Usage: claude agents\n  --json\n"
                                 "  --setting-sources <list>",
            ACTIVE: "[]",
        }
        with patch.object(Path, "stat", stat_call), patch.object(Path, "lstat", lstat_call):
            for _ in range(4):
                row = self.inspect("claude", "Commands:\n  agents [options]",
                                   additional)
        self.assertEqual(row["active_local"], 0)
        self.assertEqual(reads, ["lstat"] * 4)

    def test_devin_checks_help_hierarchy_without_listing_any_blueprints(self):
        top = "Sessions:\n  cloud    Cloud VM\nOptions:\n      --cloud\n  -p, --print [prompt]"
        row = self.inspect("devin", top, {
            ("cloud","--help"):"Usage: devin cloud [OPTIONS]\nCommands:\n  drs   Manage environment setup",
            ("cloud","drs","--help"):"Usage: devin cloud drs [OPTIONS]\nCommands:\n"
                                    "  blueprint-list  List blueprints\n  sandbox-create  Start sandbox",
        })
        self.assertEqual(row["evidence"],["devin_blueprints","devin_cloud","devin_drs","devin_print"])
        self.assertIsNone(row["active_local"])
        self.assertTrue(row["local"] and row["cloud"])
        row = self.inspect("devin", top, {("cloud","--help"):OSError("PRIVATE_detail")})
        self.assertEqual(row["evidence"], ["devin_cloud","devin_print"])

    def test_help_control_characters_cannot_invent_commands(self):
        for separator in ("\v", "\f", "\r", "\x1b", "\x85", "\u2028", "\u2029"):
            with self.subTest(separator=repr(separator)):
                top = ("Options:\n  --single  Description" + separator
                       + "Commands:" + separator + "  cloud  Management")
                row = self.inspect("grok", top, {
                    ("cloud", "--help"): "Usage: grok cloud\nCommands:\n  send  Send",
                }, "grok 2.0.0")
                self.assertEqual(row, {**cloud.empty("unrecognized"), "cli_version": "2.0.0"})
                self.assertEqual(self.calls, [("--version",), ("--help",)])

    def test_tab_separated_command_descriptions_prove_cloud_support(self):
        row = self.inspect("grok", "Commands:\n  cloud\tManagement", {
            ("cloud", "--help"): "Usage: grok cloud\nCommands:\n  send\tSend",
        }, "grok 2.0.0")
        self.assertTrue(row["cloud"])
        self.assertEqual(row["evidence"], ["grok_cloud"])
        self.assertEqual(self.calls, [("--version",), ("--help",), ("cloud", "--help")])

    def test_grok_never_probes_unsupported_words_as_prompts(self):
        top = "Commands:\n  sessions  List sessions\nOptions:\n  -p, --single [prompt]\n"
        for version, text in [(VERSION["grok"], top + "Commands:\n  cloud  Cloud"),
                              ("grok 2.0.0", top + "          cloud send is available elsewhere"),
                              ("grok 2.0.0", "Commands:\n  cloud-beta  Other\nOptions:\n  -p, --single")]:
            row = self.inspect("grok", text, version=version)
            self.assertTrue(row["local"])
            self.assertFalse(row["cloud"])
            self.assertEqual(self.calls,[("--version",),("--help",)])
        top += "Commands:\n  cloud  Management"
        for subcommand, supported in (("list",False), ("send",True)):
            row=self.inspect("grok", top, {("cloud","--help"):
                f"Usage: grok cloud [OPTIONS]\nCommands:\n  {subcommand}  Cloud"}, "grok 2.0.0")
            self.assertEqual(row["cloud"],supported)
            self.assertNotIn(("cloud","send","--help"),self.calls)

    def test_identity_errors_and_missing_binaries_produce_no_invented_capabilities(self):
        row = self.inspect("devin","  --cloud",version="PRIVATE_vendor 1.0.0")
        self.assertEqual(row,cloud.empty("unrecognized"))
        self.assertEqual(self.calls,[("--version",)])
        row = self.inspect("claude","",additional={("--help",):"Usage: other\n  --cloud"})
        self.assertEqual(row,{**cloud.empty("unrecognized"),"cli_version":"2.1.354"})
        row = self.inspect("grok","",version=OSError("PRIVATE_details"))
        self.assertEqual(row,cloud.empty("failed"))
        with patch.object(cloud,"MAC",False), patch.object(cloud,"WINDOWS",False):
            report=cloud.report()
        self.assertEqual(set(report["providers"]),set(VERSION))
        self.assertTrue(all(row==cloud.empty("missing") for row in report["providers"].values()))

    def test_usage_cannot_skip_a_blank_line(self):
        row = self.inspect("claude", "", additional={
            ("--help",): "Usage:\n\nclaude [OPTIONS]\n  --print\n",
        })
        self.assertEqual(row, {**cloud.empty("unrecognized"), "cli_version": "2.1.354"})
        self.assertEqual(self.calls, [("--version",), ("--help",)])

    def test_prerelease_codex_keeps_its_capabilities(self):
        row = self.inspect("codex", "Commands:\n  exec   Run non-interactively", {
            ("exec", "--help"): "Usage: codex exec [OPTIONS]\n      --json",
        }, "codex-cli 0.180.0-alpha.3")
        self.assertEqual(row, {**cloud.empty("ok"), "cli_version": "0.180.0", "local": True,
                               "evidence": ["codex_exec", "codex_json"]})

    def test_unrecognized_help_keeps_the_validated_cli_version(self):
        row = self.inspect("codex", "", additional={("--help",): "Usage: other\n  --cloud"})
        self.assertEqual(row, {**cloud.empty("unrecognized"), "cli_version": "0.179.0"})

    def test_failed_help_keeps_the_validated_cli_version(self):
        row = self.inspect("codex", "", additional={("--help",): OSError("PRIVATE_details")})
        self.assertEqual(row, {**cloud.empty("failed"), "cli_version": "0.179.0"})
        self.assertEqual(self.calls, [("--version",), ("--help",)])

    def test_unstarted_probe_does_not_lose_the_report(self):
        def backgrounded(function, tool, deadline):
            if tool == "codex":
                raise RuntimeError("PRIVATE_threads")
            task = Mock()
            task.result.return_value = cloud.empty("missing")
            return task

        with patch.object(cloud, "MAC", False), patch.object(cloud, "WINDOWS", False), \
                patch.object(cloud, "background", backgrounded):
            report = cloud.report()
        self.assertNotIn("PRIVATE", json.dumps(report))
        self.assertEqual(set(report["providers"]), set(VERSION))
        self.assertEqual(report["providers"]["codex"], cloud.empty("failed"))
        self.assertEqual(report["providers"]["claude"], cloud.empty("missing"))

    def test_computer_use_is_checked_while_cli_probes_run(self):
        events = []

        def backgrounded(function, tool, deadline):
            task = Mock()

            def result(timeout):
                events.append(("provider", tool))
                return cloud.empty("missing")

            task.result.side_effect = result
            return task

        def computer_use():
            events.append(("computer_use",))
            return {"freefall": False, "noca": False, "chatgpt_desktop": False}

        with patch.object(cloud, "background", backgrounded), \
                patch.object(cloud, "computer_use", computer_use):
            cloud.report()
        self.assertLess(events.index(("computer_use",)),
                        events.index(("provider", "codex")))

    def test_path_folders_are_listed_once_before_probes_start(self):
        folder = self.root / "bin"
        folder.mkdir()
        reads, seen = [], []
        real_listdir = os.listdir

        def listdir(path):
            if Path(path) == folder:
                reads.append(1)
            return real_listdir(path)

        def backgrounded(function, tool, deadline):
            seen.append(len(reads))
            task = Mock()
            task.result.return_value = cloud.empty("missing")
            return task

        with patch.object(cloud, "SEARCH", (folder,)), patch.object(cloud, "MAC", False), \
                patch.object(cloud, "WINDOWS", False), patch.object(os, "listdir", listdir), \
                patch.object(cloud, "background", backgrounded):
            cloud.report()
        self.assertEqual(seen, [1] * len(VERSION))
        self.assertEqual(len(reads), 1)

    def test_repeated_mac_computer_use_checks_each_app_bundle_once(self):
        checked = []

        def is_file(file):
            if ".app" in str(file):
                checked.append(file)
            return False

        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "is_file", is_file):
            for _ in range(16):
                self.assertEqual(cloud.computer_use(),
                                 {"freefall": False, "noca": False, "chatgpt_desktop": False})
        self.assertEqual(len(checked), 4)
        self.assertEqual(len(set(checked)), 4)

    def test_repeated_mac_computer_use_resolves_home_once(self):
        reads = []

        def home():
            reads.append(1)
            return self.root

        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "home", home), \
                patch.object(Path, "is_file", return_value=False):
            for _ in range(16):
                self.assertEqual(cloud.computer_use(),
                                 {"freefall": False, "noca": False, "chatgpt_desktop": False})
        self.assertEqual(len(reads), 1)

    def test_computer_use_detection_never_starts_clients(self):
        for name in ("freefall","noca"):
            path = self.root / name
            path.write_bytes(b"never execute")
            path.chmod(0o700)
        with patch.object(cloud,"WINDOWS",False), patch.object(cloud,"MAC",True), \
                patch.object(subprocess,"Popen",side_effect=AssertionError("launched")), \
                patch.object(Path,"is_file",lambda file: file.parent == self.root
                    or file==self.root/"Applications/ChatGPT.app/Contents/Info.plist"):
            self.assertEqual(cloud.computer_use(),{"noca":True,"freefall":True,"chatgpt_desktop":True})

    def test_isolation_omits_provider_keys_and_custom_configuration(self):
        with patch.dict(os.environ,OPENAI_API_KEY="PRIVATE_key",CLAUDE_CONFIG_DIR="PRIVATE_dir",
                        ANTHROPIC_API_KEY="PRIVATE_auth",NODE_OPTIONS="PRIVATE_plugin"):
            env=cloud.environment(self.root)
        self.assertNotIn("PRIVATE",json.dumps(env))
        self.assertEqual(env["HOME"],str(self.root))
        self.assertEqual(env["CLAUDE_CONFIG_DIR"],str(self.root))
        self.assertEqual(env["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"],"1")
        with self.assertRaises(cloud.Invalid):
            cloud.run("never",["--help"],self.root,time.monotonic()+5,profile=self.root)

    def test_profile_probe_requires_a_platform_with_write_protection(self):
        for windows in (False, True):
            with self.subTest(windows=windows), \
                    patch.object(cloud, "MAC", False), \
                    patch.object(cloud, "WINDOWS", windows), \
                    patch.object(subprocess, "Popen") as popen:
                with self.assertRaises(cloud.Invalid):
                    cloud.run(self.root / "claude", list(ACTIVE), self.root,
                              time.monotonic() + 5, profile=self.root / ".claude")
                popen.assert_not_called()

    def test_macos_profile_probe_requires_a_sandbox(self):
        with patch.object(cloud, "MAC", True), \
                patch.object(cloud, "sandbox_exec", return_value=False), \
                patch.object(subprocess, "Popen") as popen:
            with self.assertRaises(cloud.Invalid):
                cloud.run(self.root / "claude", list(ACTIVE), self.root,
                          time.monotonic() + 5, profile=self.root / ".claude")
        popen.assert_not_called()

    def test_run_rejects_relative_and_network_profiles(self):
        for bad in (Path("relative") / ".claude", Path("//evil/share/.claude"), Path(r"\\evil\share\.claude")):
            with patch.object(subprocess, "Popen", side_effect=AssertionError("launched")):
                with self.assertRaises(cloud.Invalid):
                    cloud.run("never", list(ACTIVE), self.root, time.monotonic() + 5, profile=bad)

    def test_run_rejects_profile_resolving_to_network_path(self):
        for bad in (Path("//evil/share/.claude"), Path(r"\\evil\share\.claude")):
            with patch.object(Path, "resolve", return_value=bad), \
                    patch.object(subprocess, "Popen", side_effect=AssertionError("launched")):
                with self.assertRaises(cloud.Invalid):
                    cloud.run("never", list(ACTIVE), self.root, time.monotonic() + 5,
                              profile=self.root / ".claude")

    def test_child_start_does_not_copy_the_cached_environment(self):
        copies = []

        class Settings(dict):
            def copy(self):
                copies.append(1)
                return dict(self)

        child = Mock(returncode=0)
        child.wait.return_value = 0
        child.stdout = io.BytesIO(b"ok\n")
        with patch.object(cloud, "MAC", False), patch.object(cloud, "WINDOWS", False), \
                patch.object(cloud, "environment_for", return_value=Settings()), \
                patch.object(os, "killpg", create=True), \
                patch.object(cloud.signal, "SIGKILL", 9, create=True), \
                patch.object(subprocess, "Popen", return_value=child):
            self.assertEqual(cloud.run(self.root / "codex", ["--version"], self.root,
                                       time.monotonic() + 5), "ok\n")
        self.assertEqual(copies, [])

    def test_changed_child_environment_does_not_affect_later_starts(self):
        env = cloud.environment(self.root)
        env["OPENAI_API_KEY"] = "PRIVATE_key"
        env["CLAUDE_CONFIG_DIR"] = "PRIVATE_dir"
        clean = cloud.environment(self.root)
        self.assertNotIn("OPENAI_API_KEY", clean)
        self.assertEqual(clean["CLAUDE_CONFIG_DIR"], str(self.root))

    def test_environment_resolves_the_home_folder_once(self):
        reads = []
        home = self.root / "home"

        class Folder:
            def __str__(self):
                reads.append(1)
                return str(home)

        env = cloud.environment(Folder())
        self.assertEqual(len(reads), 1)
        self.assertEqual(env["HOME"], str(home))
        self.assertEqual(env["CLAUDE_CONFIG_DIR"], str(home))

    def test_repeated_child_environments_build_the_home_once(self):
        reads = []
        home = self.root / "home"

        class Folder:
            def __str__(self):
                reads.append(1)
                return str(home)

        folder = Folder()
        for _ in range(16):
            env = cloud.environment(folder)
        self.assertEqual(len(reads), 1)
        self.assertEqual(env["HOME"], str(home))
        self.assertEqual(env["CLAUDE_CONFIG_DIR"], str(home))

    def test_repeated_child_environments_render_the_search_path_once(self):
        renders = []

        class Entry:
            def __str__(self):
                renders.append(1)
                return "/spool-bin"

        with patch.object(cloud, "SEARCH", (Entry(),)):
            for _ in range(16):
                env = cloud.environment(self.root)
        self.assertEqual(len(renders), 1)
        self.assertEqual(env["PATH"], "/spool-bin")

    def test_child_environments_render_the_search_path_once_across_folders(self):
        renders = []

        class Entry:
            def __str__(self):
                renders.append(1)
                return "/spool-bin"

        with patch.object(cloud, "SEARCH", (Entry(),)):
            for index in range(16):
                env = cloud.environment(self.root / str(index))
        self.assertEqual(len(renders), 1)
        self.assertEqual(env["PATH"], "/spool-bin")

    def test_child_environment_updates_when_search_path_changes(self):
        first = self.root / "first"
        second = self.root / "second"
        with patch.object(cloud, "SEARCH", (first,)):
            self.assertEqual(cloud.environment(self.root)["PATH"], str(first))
        with patch.object(cloud, "SEARCH", (second,)):
            self.assertEqual(cloud.environment(self.root)["PATH"], str(second))

    def test_repeated_child_environments_validate_systemroot_once(self):
        validations = []
        fullmatch = cloud.re.fullmatch

        def match(pattern, text):
            validations.append((pattern, text))
            return fullmatch(pattern, text)

        with patch.dict(os.environ, SystemRoot=str(self.root)), \
                patch.object(cloud, "WINDOWS", True), \
                patch.object(cloud.re, "fullmatch", match):
            for _ in range(16):
                cloud.environment(self.root)
        self.assertEqual(len(validations), 1)

    def test_repeated_child_environments_query_the_system_directory_once(self):
        import ctypes
        from pathlib import PureWindowsPath

        calls = []
        windll = Mock()

        def system_directory(buffer, size):
            calls.append(1)
            buffer.value = r"D:\Windows\System32"

        windll.kernel32.GetSystemDirectoryW.side_effect = system_directory
        with patch.object(cloud, "Path", PureWindowsPath), \
                patch.object(ctypes, "windll", windll, create=True):
            for index in range(16):
                env = cloud.environment_for(self.root / str(index), (), True, r"C:\Windows")
        self.assertEqual(len(calls), 1)
        self.assertEqual(env["SystemRoot"], r"D:\Windows")

    def test_expired_environment_setup_does_not_start_a_cli(self):
        clock = [0.0]

        def environment_for(folder, entries, windows, root):
            clock[0] = 5.0
            return {}

        with patch.object(cloud.time, "monotonic", side_effect=lambda: clock[0]), \
                patch.object(cloud, "environment_for", environment_for), \
                patch.object(cloud, "MAC", False), \
                patch.object(subprocess, "Popen") as popen:
            with self.assertRaises(TimeoutError):
                cloud.run("never", ["--help"], self.root, 5.0)
        popen.assert_not_called()

    def test_bounded_subprocess_reader_and_invalid_arguments(self):
        together.outside(self, "Another one")
        for code, errors in [("print('x'*10000)",cloud.Invalid), ("import sys;sys.exit(4)",OSError),
                             ("import time;time.sleep(10)",(TimeoutError,FutureTimeout,subprocess.TimeoutExpired))]:
            with self.assertRaises(errors):
                cloud.run(sys.executable,["-I","-S","-c",code],self.root,time.monotonic()+1,limit=512)
        r = subprocess.run([sys.executable,"-I","-S",cloud.__file__,"PRIVATE_prompt"], cwd=self.root,
                           env=cloud.environment(self.root),capture_output=True, timeout=5, check=False)
        self.assertNotEqual(r.returncode,0)
        self.assertFalse(r.stdout)
        self.assertNotIn(b"PRIVATE",r.stderr)

    @unittest.skipIf(cloud.WINDOWS, "process groups are POSIX only")
    def test_helper_left_by_an_exited_cli_is_stopped(self):
        together.outside(self, "Another one")
        for status in (0, 4):
            late = f"import time;time.sleep(1);open('late{status}','w')"
            code = ("import subprocess,sys;"
                    f"subprocess.Popen([sys.executable,'-I','-S','-c',{late!r}],stdout=subprocess.DEVNULL);"
                    f"print('ok');sys.exit({status})")
            args = ["-I", "-S", "-c", code]
            if status:
                with self.assertRaises(OSError):
                    cloud.run(sys.executable, args, self.root, time.monotonic() + 5)
            else:
                self.assertEqual(cloud.run(sys.executable, args, self.root, time.monotonic() + 5), "ok\n")
        time.sleep(2.5)
        self.assertEqual(list(self.root.glob("late*")), [])

    def test_windows_linked_executable_is_not_followed(self):
        target = self.root / "target-codex"
        target.write_bytes(b"never execute")
        target.chmod(0o700)
        (self.root / "codex.exe").symlink_to(target)
        with patch.object(cloud, "WINDOWS", True):
            self.assertIsNone(cloud.executable("codex"))

    def test_executable_names_cannot_escape_unreadable_search_folders(self):
        folder = self.root / "bin"
        folder.mkdir()
        outside = self.root / "outside"
        outside.write_bytes(b"never execute")
        outside.chmod(0o700)
        with patch.object(cloud, "SEARCH", (folder,)), \
                patch.object(cloud, "WINDOWS", False), \
                patch.object(os, "listdir", side_effect=PermissionError(13, "Permission denied")):
            for name in ("../outside", str(outside)):
                with self.subTest(name=name):
                    self.assertIsNone(cloud.executable(name))

    def test_windows_cmd_shim_counts_as_installed_cli(self):
        shim = self.root / "codex.cmd"
        shim.write_bytes(b"never execute")
        shim.chmod(0o700)
        with patch.object(cloud, "WINDOWS", True):
            self.assertEqual(cloud.executable("codex"), shim)

    def test_windows_shim_path_cannot_start_another_command(self):
        folders = (self.root / "R&D", self.root / "later")
        for folder in folders:
            folder.mkdir()
            shim = folder / "codex.cmd"
            shim.write_bytes(b"never execute")
            shim.chmod(0o700)
        with patch.object(cloud, "SEARCH", folders), patch.object(cloud, "WINDOWS", True):
            self.assertEqual(cloud.executable("codex"), shim)

    def test_windows_shim_in_program_files_x86_is_found(self):
        folder = self.root / "Program Files (x86)"
        folder.mkdir()
        shim = folder / "codex.cmd"
        shim.write_bytes(b"never execute")
        shim.chmod(0o700)
        with patch.object(cloud, "SEARCH", (folder,)), patch.object(cloud, "WINDOWS", True):
            self.assertEqual(cloud.executable("codex"), shim)

    def test_windows_shim_path_rejects_command_metacharacters(self):
        for char in '&|<>^%!"':
            with self.subTest(char=char):
                folder = self.root / ("bad" + char + "path")
                with patch.object(cloud, "folder_entries", return_value={"codex.cmd"}), \
                        patch.object(Path, "is_file", return_value=True), \
                        patch.object(os, "access", return_value=True):
                    self.assertIsNone(cloud.executable_in("codex", (folder,), True))

    def test_windows_unquoted_shim_path_cannot_be_split_into_another_command(self):
        quoted = Path("/Doe, Jane;a=b")
        with patch.object(cloud, "folder_entries", return_value={"codex.cmd"}), \
                patch.object(Path, "is_file", return_value=True), \
                patch.object(os, "access", return_value=True):
            for char in ",;=":
                with self.subTest(char=char):
                    folder = Path("/bad" + char + "path")
                    self.assertIsNone(cloud.executable_in("codex", (folder,), True))
                    self.assertEqual(cloud.executable_in("codex", (folder, quoted), True),
                                     quoted / "codex.cmd")

    def test_windows_timeout_ends_the_whole_process_tree(self):
        real = subprocess.Popen
        for failure in (None, OSError(), subprocess.TimeoutExpired("taskkill", 2)):
            started = []

            def popen(*args, **kw):
                started.append(real(*args, **kw))
                return started[-1]

            with patch.object(cloud, "WINDOWS", True), patch.object(cloud, "MAC", False), \
                    patch.object(subprocess, "CREATE_NO_WINDOW", 0, create=True), \
                    patch.object(subprocess, "Popen", popen), \
                    patch.object(subprocess, "run", side_effect=[failure]) as kill:
                with self.assertRaises((TimeoutError, FutureTimeout)):
                    cloud.run(sys.executable, ["-I", "-S", "-c", "import time;time.sleep(10)"],
                              self.root, time.monotonic() + 0.2)
            child, = started
            self.assertNotEqual(child.wait(timeout=5), 0)
            kill.assert_called_once()
            argv = kill.call_args[0][0]
            self.assertEqual(Path(argv[0]).name, "taskkill.exe")
            self.assertEqual(argv[1:], ["/T", "/F", "/PID", str(child.pid)])

    def test_malformed_path_folder_does_not_hide_later_ones(self):
        path = self.root / "codex"
        path.write_bytes(b"never execute")
        path.chmod(0o700)
        malformed = self.root / "bad\0entry"
        with patch.object(cloud, "SEARCH", (malformed, self.root)), \
                patch.object(cloud, "WINDOWS", False):
            self.assertEqual(cloud.executable("codex"), path)

    def test_unreadable_path_folder_does_not_hide_later_ones(self):
        blocked = self.root / "blocked"
        path = self.root / "codex"
        path.write_bytes(b"never execute")
        path.chmod(0o700)
        real = Path.is_file

        def is_file(file):
            if file.parent == blocked:
                raise PermissionError(13, "Permission denied")
            return real(file)

        with patch.object(cloud, "SEARCH", (blocked, self.root)), \
                patch.object(cloud, "WINDOWS", False), patch.object(Path, "is_file", is_file):
            self.assertEqual(cloud.executable("codex"), path)
            self.assertIsNone(cloud.executable("noca"))

    def test_unreadable_app_folder_does_not_lose_the_report(self):
        plist = "Applications/ChatGPT.app/Contents/Info.plist"
        blocked = (Path("/") / plist, self.root / "Microsoft/WindowsApps/ChatGPT.exe")
        found = (self.root / plist, self.root / "Programs/ChatGPT/ChatGPT.exe")

        def is_file(file):
            if file in blocked:
                raise PermissionError(13, "Permission denied")
            return file in found

        for mac in (True, False):
            with patch.object(cloud, "MAC", mac), patch.object(cloud, "WINDOWS", not mac), \
                    patch.dict(os.environ, LOCALAPPDATA=str(self.root)), \
                    patch.object(Path, "is_file", is_file):
                self.assertEqual(cloud.report()["computer_use"],
                                 {"freefall": False, "noca": False, "chatgpt_desktop": True})

    def test_malformed_localappdata_skips_filesystem_checks(self):
        def is_file(file):
            self.assertNotIn("\0", str(file))
            return False

        with patch.object(cloud, "MAC", False), patch.object(cloud, "WINDOWS", True), \
                patch.object(os, "environ", {"LOCALAPPDATA": str(self.root / "bad\0entry")}), \
                patch.object(cloud, "executable", return_value=None), \
                patch.object(Path, "is_file", is_file):
            self.assertEqual(cloud.report()["computer_use"],
                             {"freefall": False, "noca": False, "chatgpt_desktop": False})

    def test_failed_folder_cleanup_does_not_lose_the_result(self):
        real = tempfile.TemporaryDirectory.cleanup

        def cleanup(folder):
            real(folder)
            raise PermissionError(13, "Permission denied")

        with patch.object(tempfile.TemporaryDirectory, "cleanup", cleanup):
            row = self.inspect("claude", "  -p, --print")
            other = self.inspect("claude", "", version="PRIVATE_vendor 1.0.0")
        self.assertEqual(row, {"state": "ok", "cli_version": "2.1.354", "local": True, "cloud": False,
                               "evidence": ["claude_print"], "active_local": None})
        self.assertEqual(other, cloud.empty("unrecognized"))

    def test_endless_folder_cleanup_does_not_lose_the_result(self):
        real = tempfile.TemporaryDirectory.cleanup

        def cleanup(folder):
            real(folder)
            raise RecursionError("PRIVATE_folder")

        with patch.object(tempfile.TemporaryDirectory, "cleanup", cleanup):
            row = self.inspect("claude", "  -p, --print")
        self.assertEqual(row, {**cloud.empty("ok"), "cli_version": "2.1.354", "local": True,
                               "evidence": ["claude_print"]})

    def test_slow_command_at_the_deadline_does_not_lose_the_result(self):
        def run(binary, argv, cwd, deadline, **kw):
            if argv == ["--version"]:
                return VERSION["codex"]
            if argv == ["--help"]:
                return "Usage: codex [OPTIONS]\nCommands:\n  exec   Run non-interactively"
            # Use all the time allowed, then a little more to stop the child.
            time.sleep(max(0, deadline - time.monotonic()) + 0.3)
            raise TimeoutError()

        with patch.object(cloud, "DEADLINE", 2.5), patch.object(cloud, "run", side_effect=run), \
                patch.object(cloud, "executable",
                             side_effect=lambda name: self.root / name if name == "codex" else None):
            row = cloud.report()["providers"]["codex"]
        self.assertEqual(row, {**cloud.empty("ok"), "cli_version": "0.179.0"})

    def test_slow_first_start_does_not_fail_the_cli(self):
        needs = iter(((9, b"codex-cli 0.179.0"), (1, b"Usage: codex [OPTIONS]")))
        child = Mock(returncode=0)
        child.wait.return_value = 0

        def background(read):
            seconds, body = next(needs)

            def result(timeout):
                if timeout < seconds:
                    raise FutureTimeout()
                return body

            return Mock(result=result)

        with patch.object(cloud, "background", background), \
                patch.object(os, "killpg", create=True), \
                patch.object(subprocess, "Popen", return_value=child), \
                patch.object(cloud, "executable", return_value=self.root / "codex"):
            row = cloud.probe("codex", time.monotonic() + 16)
        self.assertEqual(row, {**cloud.empty("ok"), "cli_version": "0.179.0"})

    def test_slow_first_help_does_not_fail_the_cli(self):
        needs = iter(((1, b"codex-cli 0.179.0"), (5, b"Usage: codex [OPTIONS]")))
        child = Mock(returncode=0)
        child.wait.return_value = 0

        def background(read):
            seconds, body = next(needs)

            def result(timeout):
                if timeout < seconds:
                    raise FutureTimeout()
                return body

            return Mock(result=result)

        patches = (patch.object(cloud, "background", background),
                   patch.object(os, "killpg", create=True),
                   patch.object(subprocess, "Popen", return_value=child),
                   patch.object(cloud, "executable", return_value=self.root / "codex"))
        for item in patches:
            item.start()
            self.addCleanup(item.stop)
        row = cloud.probe("codex", time.monotonic() + 16)
        self.assertEqual(row, {**cloud.empty("ok"), "cli_version": "0.179.0"})

    def test_closed_stdout_pipe_reports_the_interrupted_write(self):
        read_end, write_end = os.pipe()
        os.close(read_end)
        try:
            r = subprocess.run([sys.executable, "-I", "-S", cloud.__file__], cwd=self.root,
                               env=cloud.environment(self.root), stdout=write_end,
                               stderr=subprocess.PIPE, timeout=30, check=False)
        finally:
            os.close(write_end)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(b"open stdout", r.stderr)
        self.assertNotIn(b"PRIVATE", r.stderr)

    def test_invalid_stdout_write_on_windows_reports_the_interrupted_write(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EINVAL, "Invalid argument")
        stdout.fileno.return_value = 1
        with patch.object(cloud, "WINDOWS", True), patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "open stdout"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

    def test_windows_closed_pipe_recovery_does_not_require_edquot(self):
        class Errno:
            EACCES = errno.EACCES
            EPERM = errno.EPERM
            EROFS = errno.EROFS
            EFBIG = errno.EFBIG
            ENOSPC = errno.ENOSPC
            EBADF = errno.EBADF
            EINVAL = errno.EINVAL

        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EINVAL, "Invalid argument")
        stdout.fileno.return_value = 1
        with patch.object(cloud, "errno", Errno), patch.object(cloud, "WINDOWS", True), \
                patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "open stdout"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

    def test_closed_stdout_stream_reports_the_interrupted_write(self):
        stdout = Mock(closed=True)
        stdout.write.side_effect = ValueError("I/O operation on closed file")
        stdout.fileno.side_effect = ValueError("I/O operation on closed file")
        with patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "open stdout"):
                cloud.write_report({})

    def test_missing_stdout_stream_reports_the_interrupted_write(self):
        with patch.object(sys, "stdout", None):
            with self.assertRaisesRegex(SystemExit, "open stdout"):
                cloud.write_report({})

    def test_closed_stdout_descriptor_reports_the_interrupted_write(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EBADF, "Bad file descriptor")
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "open stdout"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

    def test_devnull_opened_as_stdout_is_not_closed_again(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EBADF, "Bad file descriptor")
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=1), patch.object(os, "dup2"), \
                patch.object(os, "close") as close:
            with self.assertRaisesRegex(SystemExit, "open stdout"):
                cloud.write_report({})
        close.assert_not_called()

    def test_failed_stdout_redirect_still_reports_the_interrupted_write(self):
        stdout = Mock()
        stdout.flush.side_effect = BrokenPipeError()
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), \
                patch.object(os, "dup2", side_effect=OSError(errno.EBADF, "Bad file descriptor")), \
                patch.object(os, "close") as close:
            with self.assertRaisesRegex(SystemExit, "open stdout"):
                cloud.write_report({})
        close.assert_called_once_with(3)

    def test_lost_stdout_connection_reports_the_interrupted_write(self):
        for code in (errno.ECONNRESET, errno.ECONNABORTED):
            with self.subTest(code=code):
                stdout = Mock()
                stdout.flush.side_effect = OSError(code, "PRIVATE_peer")
                stdout.fileno.return_value = 1
                with patch.object(sys, "stdout", stdout), \
                        patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                        patch.object(os, "close"):
                    with self.assertRaisesRegex(SystemExit, "output connection was lost.*connection is restored") as error:
                        cloud.write_report({})
                redirect.assert_called_once_with(3, 1)
                self.assertNotIn("PRIVATE", str(error.exception))

    def test_timed_out_stdout_connection_reports_the_interrupted_write(self):
        stdout = Mock()
        stdout.flush.side_effect = TimeoutError("PRIVATE_peer")
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "output connection timed out") as error:
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)
        self.assertNotIn("PRIVATE", str(error.exception))

    def test_nonblocking_stdout_reports_the_interrupted_write(self):
        stdout = Mock()
        stdout.flush.side_effect = BlockingIOError(errno.EAGAIN, "PRIVATE_peer")
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), patch.object(os, "open", return_value=3):
            with patch.object(os, "dup2") as redirect, patch.object(os, "close"):
                with self.assertRaisesRegex(SystemExit, "output connection was not ready") as error:
                    cloud.write_report({})
        redirect.assert_called_once_with(3, 1)
        self.assertNotIn("PRIVATE", str(error.exception))

    def test_unreachable_output_network_says_how_to_retry(self):
        for code in (errno.ENETDOWN, errno.ENETUNREACH, errno.EHOSTUNREACH, errno.EHOSTDOWN, errno.ENOTCONN):
            with self.subTest(code=code):
                stdout = Mock()
                stdout.flush.side_effect = OSError(code, "PRIVATE_peer")
                stdout.fileno.return_value = 1
                with patch.object(sys, "stdout", stdout), \
                        patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                        patch.object(os, "close"):
                    with self.assertRaisesRegex(SystemExit, "run it again when the connection is restored") as error:
                        cloud.write_report({})
                redirect.assert_called_once_with(3, 1)
                self.assertNotIn("PRIVATE", str(error.exception))

    def test_output_permission_denied_says_how_to_retry(self):
        for code in (errno.EACCES, errno.EPERM):
            with self.subTest(code=code):
                stdout = Mock()
                stdout.flush.side_effect = OSError(code, "PRIVATE_destination")
                with patch.object(sys, "stdout", stdout):
                    with self.assertRaisesRegex(SystemExit, "choose an output destination you can write to and run it again") as error:
                        cloud.write_report({})
                self.assertNotIn("PRIVATE", str(error.exception))

    def test_read_only_output_destination_says_how_to_retry(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EROFS, "PRIVATE_destination")
        with patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "choose an output destination you can write to and run it again") as error:
                cloud.write_report({})
        self.assertNotIn("PRIVATE", str(error.exception))

    def test_output_file_size_limit_says_how_to_retry(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EFBIG, "PRIVATE_destination")
        with patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "choose an output destination with a higher file size limit and run it again") as error:
                cloud.write_report({})
        self.assertNotIn("PRIVATE", str(error.exception))

    def test_full_output_device_says_how_to_retry(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.ENOSPC, "PRIVATE_device")
        with patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "free space on the output device and run it again") as error:
                cloud.write_report({})
        self.assertNotIn("PRIVATE", str(error.exception))

    def test_exhausted_disk_quota_says_how_to_retry(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EDQUOT, "PRIVATE_device")
        with patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "disk quota is exhausted; free space within your quota or ask for a higher quota, then run it again") as error:
                cloud.write_report({})
        self.assertNotIn("PRIVATE", str(error.exception))

    def test_stale_output_handle_says_how_to_retry(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.ESTALE, "PRIVATE_destination")
        with patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "reopen the output destination and run it again") as error:
                cloud.write_report({})
        self.assertNotIn("PRIVATE", str(error.exception))

    def test_failed_output_device_says_how_to_retry(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EIO, "PRIVATE_device")
        with patch.object(cloud, "WINDOWS", False), patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "choose another output destination and run it again") as error:
                cloud.write_report({})
        stdout.close.assert_called_once_with()
        self.assertNotIn("PRIVATE", str(error.exception))

    def test_disconnected_output_device_says_how_to_retry(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.ENXIO, "PRIVATE_device")
        with patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "choose another output destination and run it again") as error:
                cloud.write_report({})
        stdout.close.assert_called_once_with()
        self.assertNotIn("PRIVATE", str(error.exception))

    def test_refused_report_is_not_written_again_at_exit(self):
        class Full(io.RawIOBase):
            def writable(self):
                return True

            def write(self, data):
                raise OSError(errno.ENOSPC, "PRIVATE_device")

        stdout = io.TextIOWrapper(io.BufferedWriter(Full()))
        with patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "free space on the output device"):
                cloud.write_report({})
        self.assertTrue(stdout.closed)

    def test_report_is_not_written_again_when_stdout_cannot_be_redirected(self):
        class Broken(io.RawIOBase):
            def writable(self):
                return True

            def fileno(self):
                return 1

            def write(self, data):
                raise BrokenPipeError(errno.EPIPE, "PRIVATE_peer")

        stdout = io.TextIOWrapper(io.BufferedWriter(Broken()))
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", side_effect=OSError(errno.EMFILE, "Too many open files")):
            with self.assertRaisesRegex(SystemExit, "open stdout") as error:
                cloud.write_report({})
        self.assertTrue(stdout.closed)
        self.assertNotIn("PRIVATE", str(error.exception))

    def test_other_stdout_errors_are_not_reported_as_a_broken_pipe(self):
        for windows, code in [(False, errno.EINVAL), (True, errno.EIO)]:
            with self.subTest(windows=windows, code=code):
                stdout = Mock()
                stdout.flush.side_effect = OSError(code, "Write failed")
                with patch.object(cloud, "WINDOWS", windows), patch.object(sys, "stdout", stdout):
                    with self.assertRaises(OSError) as error:
                        cloud.write_report({})
                self.assertEqual(error.exception.errno, code)

    def test_argument_refusal_says_how_to_run_again(self):
        r = subprocess.run([sys.executable, "-I", "-S", cloud.__file__, "PRIVATE_prompt"], cwd=self.root,
                           env=cloud.environment(self.root), capture_output=True, timeout=30, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(b"run it again without any", r.stderr)
        self.assertNotIn(b"PRIVATE", r.stderr)

    def test_colon_separated_ansi_colors_preserve_capabilities(self):
        row = self.inspect("claude", "Options:\n  \x1b[38:2::255:0:0m--print\x1b[0m  Print response\n")
        self.assertEqual(row["state"], "ok")
        self.assertTrue(row["local"])
        self.assertEqual(row["evidence"], ["claude_print"])

    def test_crlf_help_output_is_parsed(self):
        flags, commands = cloud.help_fields(
            "Usage: claude agents\r\nCommands:\r\n  list  List agents\r\nOptions:\r\n  --json\r\n",
            "claude agents",
        )
        self.assertEqual(flags, {"json"})
        self.assertEqual(commands, {"list"})

    def test_repeated_help_checks_prepare_the_usage_pattern_once(self):
        usage = "codex inventory-check"
        with patch.object(cloud.re, "escape", wraps=cloud.re.escape) as escape:
            for index in range(16):
                text = (f"Usage: {usage} [OPTIONS]\nCommands:\n  task-{index}  Run\n"
                        f"Options:\n  --flag-{index}\n")
                flags, commands = cloud.help_fields(text, usage)
                self.assertEqual(flags, {f"flag-{index}"})
                self.assertEqual(commands, {f"task-{index}"})
        self.assertEqual(escape.call_count, 2)

    def test_repeated_identical_help_output_is_parsed_once(self):
        walked = []

        class Text(str):
            def splitlines(self):
                walked.append(1)
                return super().splitlines()

        text = Text("Usage: codex\nCommands:\n  inventorycache  Run\n"
                    "Options:\n  --json-cache\n")
        for _ in range(16):
            flags, commands = cloud.help_fields(text, "codex")
        self.assertEqual(flags, {"json-cache"})
        self.assertEqual(commands, {"inventorycache"})
        self.assertEqual(walked, [1])

    def test_repeated_help_checks_do_not_copy_cached_results(self):
        copies = []

        def copy(value):
            copies.append(1)
            return set(value)

        text = "Usage: codex [OPTIONS]\nCommands:\n  exec  Run\nOptions:\n  --json\n"
        cloud.help_fields(text, "codex")
        with patch.object(cloud, "set", copy, create=True):
            for _ in range(16):
                flags, commands = cloud.help_fields(text, "codex")
        self.assertEqual(flags, {"json"})
        self.assertEqual(commands, {"exec"})
        self.assertEqual(len(copies), 0)

    def test_help_parsing_keeps_only_the_latest_page(self):
        class Text(str):
            pass

        pages = []
        for index in range(16):
            text = Text(f"Usage: codex\nOptions:\n  --kept-page-{index}\n")
            pages.append(weakref.ref(text))
            cloud.help_fields(text, "codex")
        del text
        self.assertEqual(sum(page() is not None for page in pages), 1)

    def test_plain_help_output_skips_ansi_stripping(self):
        calls = []
        real_sub = cloud.re.sub

        def sub(pattern, repl, text, *args, **kw):
            calls.append(pattern)
            return real_sub(pattern, repl, text, *args, **kw)

        text = "Usage: codex [OPTIONS]\nCommands:\n  exec   Run\nOptions:\n  --json\n"
        with patch.object(cloud.re, "sub", sub):
            for _ in range(16):
                flags, commands = cloud.help_fields(text, "codex")
        self.assertEqual(flags, {"json"})
        self.assertEqual(commands, {"exec"})
        self.assertEqual(calls, [])

    def test_macos_sandbox_resolves_symlinked_profile_path(self):
        real_home = self.root / "real"
        (real_home / ".claude").mkdir(parents=True)
        link_home = self.root / "link"
        link_home.symlink_to(real_home, target_is_directory=True)
        seen = {}

        class FakeStream:
            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

            def read(self, n):
                return b"[]"

        class FakeChild:
            pid = 42
            returncode = 0
            stdout = FakeStream()

            def wait(self, timeout=None):
                return 0

        def popen(argv, **kw):
            seen["argv"] = argv
            seen["env"] = kw["env"]
            return FakeChild()

        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "is_file", lambda p: p.as_posix() == "/usr/bin/sandbox-exec"), \
                patch.object(os, "killpg", create=True), \
                patch.object(cloud.signal, "SIGKILL", 9, create=True), \
                patch.object(subprocess, "Popen", side_effect=popen):
            self.assertEqual(cloud.run(self.root / "claude", list(ACTIVE), self.root,
                                       time.monotonic() + 5, profile=link_home / ".claude"), "[]")
        resolved = str(real_home / ".claude")
        self.assertIn("PROFILE=" + resolved, seen["argv"])
        self.assertEqual(seen["env"]["CLAUDE_CONFIG_DIR"], resolved)
        self.assertEqual(cloud.environment(self.root)["CLAUDE_CONFIG_DIR"], str(self.root))

    def test_missing_home_directory_does_not_lose_mac_report(self):
        app = Path("/Applications/ChatGPT.app/Contents/Info.plist")
        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "home", side_effect=RuntimeError("no home")), \
                patch.object(Path, "is_file", lambda file: file == app):
            self.assertEqual(cloud.report()["computer_use"],
                             {"freefall": False, "noca": False, "chatgpt_desktop": True})

    def test_unreadable_home_directory_does_not_lose_mac_report(self):
        app = Path("/Applications/ChatGPT.app/Contents/Info.plist")
        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "home", side_effect=OSError("home unavailable")), \
                patch.object(Path, "is_file", lambda file: file == app):
            self.assertEqual(cloud.report()["computer_use"],
                             {"freefall": False, "noca": False, "chatgpt_desktop": True})

    def test_windows_usage_line_with_extension_is_parsed(self):
        with patch.object(cloud, "WINDOWS", True):
            flags, commands = cloud.help_fields(
                "Usage: codex.exe [OPTIONS]\nCommands:\n  exec  Run\n",
                "codex",
            )
            self.assertEqual(commands, {"exec"})
            self.assertEqual(flags, set())
            flags, _ = cloud.help_fields(
                "Usage: codex.exe exec [OPTIONS]\n  --cloud\n",
                "codex exec",
            )
            self.assertEqual(flags, {"cloud"})
            with self.assertRaises(cloud.Invalid):
                cloud.help_fields("Usage: other.exe [OPTIONS]\n", "codex")

    def test_windows_timeout_ignores_untrusted_systemroot(self):
        import ctypes
        from pathlib import PureWindowsPath

        def system_directory(buffer, size):
            buffer.value = r"D:\Windows\System32"

        windll = Mock()
        windll.kernel32.GetSystemDirectoryW.side_effect = system_directory
        real = subprocess.Popen
        for bad in ("", "relative", r"\\evil\share", r"C:\Windows\evil"):
            started = []

            def popen(*args, **kw):
                started.append(real(*args, **kw))
                return started[-1]

            with patch.dict(os.environ, SystemRoot=bad), \
                    patch.object(cloud, "Path", PureWindowsPath), \
                    patch.object(cloud, "environment", return_value={}), \
                    patch.object(ctypes, "windll", windll, create=True), \
                    patch.object(cloud, "WINDOWS", True), patch.object(cloud, "MAC", False), \
                    patch.object(subprocess, "CREATE_NO_WINDOW", 0, create=True), \
                    patch.object(subprocess, "Popen", popen), \
                    patch.object(subprocess, "run", return_value=None) as kill:
                with self.assertRaises((TimeoutError, FutureTimeout)):
                    cloud.run(sys.executable, ["-I", "-S", "-c", "import time;time.sleep(10)"],
                              self.root, time.monotonic() + 0.2)
            child, = started
            self.assertNotEqual(child.wait(timeout=5), 0)
            self.assertEqual(kill.call_args[0][0][0],
                             str(PureWindowsPath(r"D:\Windows\System32") / "taskkill.exe"))

    def test_windows_systemroot_rejects_parent_traversal(self):
        from pathlib import PureWindowsPath

        cloud.validated_system_root.cache_clear()
        self.addCleanup(cloud.validated_system_root.cache_clear)
        with patch.object(cloud, "Path", PureWindowsPath):
            self.assertIsNone(cloud.validated_system_root(r"C:\Windows\..\other"))
            self.assertEqual(cloud.validated_system_root(r"C:\Windows"),
                             PureWindowsPath(r"C:\Windows"))

    def test_windows_systemroot_rejects_nul_byte(self):
        from pathlib import PureWindowsPath

        cloud.validated_system_root.cache_clear()
        self.addCleanup(cloud.validated_system_root.cache_clear)
        with patch.object(cloud, "Path", PureWindowsPath):
            self.assertIsNone(cloud.validated_system_root("C:\\Windows\0bad"))

    def test_windows_environment_replaces_valid_looking_forged_systemroot(self):
        from pathlib import PureWindowsPath

        cloud.validated_system_root.cache_clear()
        cloud.environment_for.cache_clear()
        self.addCleanup(cloud.validated_system_root.cache_clear)
        self.addCleanup(cloud.environment_for.cache_clear)
        with patch.object(cloud, "Path", PureWindowsPath), \
                patch.object(cloud, "system_directory",
                             return_value=PureWindowsPath(r"D:\Windows\System32")):
            env = cloud.environment_for(self.root, (), True, r"C:\PRIVATE_system")
        self.assertEqual(env["SystemRoot"], r"D:\Windows")
        self.assertNotIn("PRIVATE", json.dumps(env))

    def test_windows_environment_ignores_untrusted_systemroot(self):
        for bad in ("", "relative", r"\\evil\share"):
            with patch.dict(os.environ, SystemRoot=bad), patch.object(cloud, "WINDOWS", True):
                self.assertNotIn("SystemRoot", cloud.environment(self.root))

    def test_unreadable_windows_exe_does_not_hide_cmd_shim_in_same_folder(self):
        (self.root / "codex.exe").write_bytes(b"never execute")
        shim = self.root / "codex.cmd"
        shim.write_bytes(b"never execute")
        shim.chmod(0o700)
        real = Path.is_file

        def is_file(file):
            if file == self.root / "codex.exe":
                raise PermissionError(13, "Permission denied")
            return real(file)

        with patch.object(cloud, "WINDOWS", True), patch.object(Path, "is_file", is_file):
            self.assertEqual(cloud.executable("codex"), shim)

    def test_mac_freefall_on_path_skips_app_bundle_checks(self):
        path = self.root / "freefall"
        path.write_bytes(b"never execute")
        path.chmod(0o700)
        checked = []
        real = Path.is_file

        def is_file(file):
            checked.append(file)
            return real(file)

        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "is_file", is_file):
            self.assertTrue(cloud.computer_use()["freefall"])
        self.assertFalse(any("Freefall.app" in str(file) for file in checked))

    def test_repeated_macos_runs_check_sandbox_exec_once(self):
        checks = []

        class FakeStream:
            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

            def read(self, n):
                return b"ok"

        class FakeChild:
            pid = 42
            returncode = 0
            stdout = FakeStream()

            def wait(self, timeout=None):
                return 0

        def is_file(path):
            checks.append(path)
            return path.as_posix() == "/usr/bin/sandbox-exec"

        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "is_file", is_file), \
                patch.object(os, "killpg", create=True), \
                patch.object(cloud.signal, "SIGKILL", 9, create=True), \
                patch.object(subprocess, "Popen", return_value=FakeChild()):
            for _ in range(4):
                self.assertEqual(cloud.run(self.root / "codex", ["--version"], self.root,
                                           time.monotonic() + 5), "ok")
        self.assertEqual(checks, [Path("/usr/bin/sandbox-exec")])

    def test_help_commands_are_normalized_to_lowercase(self):
        _, commands = cloud.help_fields(
            "Usage: codex [OPTIONS]\nCommands:\n  Exec  Run\n  CLOUD  Cloud\n",
            "codex",
        )
        self.assertEqual(commands, {"exec", "cloud"})

    def test_command_headings_skip_row_matching(self):
        calls = []
        real_match = cloud.re.match

        def match(pattern, text, *args, **kw):
            calls.append(text)
            return real_match(pattern, text, *args, **kw)

        text = "Usage: codex [OPTIONS]\n" + "Commands:\n" * 16 + "  exec  Run\n"
        with patch.object(cloud.re, "match", match):
            _, commands = cloud.help_fields(text, "codex")
        self.assertEqual(commands, {"exec"})
        self.assertEqual(calls, ["  exec  Run"])

    def test_repeated_command_rows_match_once(self):
        text = "Usage: codex\nCommands:\n" + "  exec  Run\n" * 16
        with patch.object(cloud.re, "match", wraps=cloud.re.match) as match:
            _, commands = cloud.help_fields(text, "codex")
        self.assertEqual(commands, {"exec"})
        self.assertEqual(match.call_count, 1)

    def test_alternating_command_rows_match_once_each(self):
        text = "Usage: codex\nCommands:\n" + "  exec  Run\n  cloud  Cloud\n" * 8
        with patch.object(cloud.re, "match", wraps=cloud.re.match) as match:
            _, commands = cloud.help_fields(text, "codex")
        self.assertEqual(commands, {"exec", "cloud"})
        self.assertEqual(match.call_count, 2)

    def test_deeply_indented_command_lines_skip_row_matching(self):
        calls = []
        real_match = cloud.re.match

        def match(pattern, text, *args, **kw):
            calls.append(text)
            return real_match(pattern, text, *args, **kw)

        text = ("Usage: codex [OPTIONS]\nCommands:\n    exec  Run\n"
                + "        wrapped description\n" * 16)
        with patch.object(cloud.re, "match", match):
            _, commands = cloud.help_fields(text, "codex")
        self.assertEqual(commands, {"exec"})
        self.assertEqual(calls, ["    exec  Run"])

    def test_command_rows_skip_blank_detection_stripping(self):
        strips = []

        class Line(str):
            def strip(self):
                strips.append(self)
                return super().strip()

        class Text(str):
            def splitlines(self):
                return list(map(Line, super().splitlines()))

        text = Text("Usage: codex\nCommands:\n" + "  exec  Run\n" * 16
                    + "   \n  cloud  Outside the table\n")
        _, commands = cloud.help_fields(text, "codex")
        self.assertEqual(commands, {"exec"})
        self.assertEqual(strips, ["Usage: codex", "Commands:"])

    def test_lines_outside_command_tables_skip_blank_checks(self):
        checks = []

        class Line(str):
            def isspace(self):
                checks.append(self)
                return super().isspace()

        class Text(str):
            def splitlines(self):
                return list(map(Line, super().splitlines()))

        text = Text("Usage: codex\nCommands:\n  exec  Run\n   \nOptions:\n"
                    + "  --json  Output\n" * 16)
        flags, commands = cloud.help_fields(text, "codex")
        self.assertEqual(flags, {"json"})
        self.assertEqual(commands, {"exec"})
        self.assertEqual(checks, ["  exec  Run", "   "])

    def test_help_without_a_command_table_is_not_walked(self):
        walked = []

        class Text(str):
            def splitlines(self):
                lines = super().splitlines()
                walked.extend(lines)
                return lines

        text = Text("Usage: codex exec [OPTIONS]\nOptions:\n" + "  --json  Output\n" * 16)
        flags, commands = cloud.help_fields(text, "codex exec")
        self.assertEqual(flags, {"json"})
        self.assertEqual(commands, set())
        self.assertEqual(len(walked), 0)

    def test_help_only_mentioning_commands_in_descriptions_is_not_walked(self):
        walked = []

        class Text(str):
            def splitlines(self):
                lines = super().splitlines()
                walked.extend(lines)
                return lines

        text = Text("Usage: codex exec [OPTIONS]\nOptions:\n"
                    + "  --allow <rule>  Shell commands: which to allow\n" * 1000)
        flags, commands = cloud.help_fields(text, "codex exec")
        self.assertEqual(flags, {"allow"})
        self.assertEqual(commands, set())
        self.assertEqual(len(walked), 0)
        _, commands = cloud.help_fields(
            Text("Usage: codex exec [OPTIONS]\nAvailable COMMANDS: \t\n  resume  Resume\n"), "codex exec")
        self.assertEqual(commands, {"resume"})
        self.assertEqual(len(walked), 3)

    def test_blank_line_ends_a_command_table(self):
        top = ("Commands:\n  sessions  List sessions\n\n"
               "  cloud  mentioned outside the table\nOptions:\n  -p, --single [prompt]\n")
        _, commands = cloud.help_fields("Usage: grok [OPTIONS]\n" + top, "grok")
        self.assertEqual(commands, {"sessions"})
        row = self.inspect("grok", top, version="grok 2.0.0")
        self.assertTrue(row["local"])
        self.assertFalse(row["cloud"])
        self.assertEqual(self.calls, [("--version",), ("--help",)])

    def test_blank_line_under_a_heading_keeps_its_command_table(self):
        for blank in ("\n", "   \n", "\n\n"):
            with self.subTest(blank=blank):
                top = f"Commands:\n{blank}  exec  Run\n\n  cloud  mentioned outside the table\n"
                _, commands = cloud.help_fields("Usage: codex [OPTIONS]\n" + top, "codex")
                self.assertEqual(commands, {"exec"})
                row = self.inspect("codex", top, {
                    ("exec", "--help"): "Usage: codex exec [OPTIONS]\n      --json",
                })
                self.assertTrue(row["local"])
                self.assertEqual(row["evidence"], ["codex_exec", "codex_json"])

    def test_piped_command_aliases_are_commands(self):
        row = self.inspect("claude", "Commands:\n  agents|ag [options]  Agents\n  remote-control|rc  Remote", {
            ("agents", "--help"): "Usage: claude agents|ag [options]\n  --json",
        })
        self.assertEqual(row["evidence"], ["claude_agents_json", "claude_remote_control"])

    def test_short_alias_cannot_advertise_a_flag_on_another_line(self):
        row = self.inspect("claude", "Options:\n  -p,\n--print\n")
        self.assertFalse(row["local"])
        self.assertEqual(row["evidence"], [])

    def test_multiple_short_aliases_preserve_the_long_flag(self):
        row = self.inspect("claude", "Options:\n  -p, -P, --print  Print response\n")
        self.assertTrue(row["local"])
        self.assertEqual(row["evidence"], ["claude_print"])

    def test_long_flags_with_trailing_short_aliases_are_parsed(self):
        flags, _ = cloud.help_fields(
            "Usage: claude [OPTIONS]\nOptions:\n  --print, -p  Print response\n  --cloud, -c  Cloud\n",
            "claude",
        )
        self.assertEqual(flags, {"print", "cloud"})

    def test_command_rows_with_positional_arguments_are_commands(self):
        text = "Usage: codex\nCommands:\n  exec <prompt>   Run\n  help [command]  Help"
        _, commands = cloud.help_fields(text, "codex")
        self.assertEqual(commands, {"exec", "help"})
        row = self.inspect("codex", "Commands:\n  exec <prompt>   Run non-interactively", {
            ("exec", "--help"): "Usage: codex exec [OPTIONS]\n      --json",
        })
        self.assertEqual(row["evidence"], ["codex_exec", "codex_json"])
        self.assertIn(("exec", "--help"), self.calls)

    def test_command_rows_with_trailing_space_are_commands(self):
        _, commands = cloud.help_fields("Usage: codex\nCommands:\n  exec \n", "codex")
        self.assertEqual(commands, {"exec"})
        row = self.inspect("codex", "Commands:\n  exec \n", {
            ("exec", "--help"): "Usage: codex exec [OPTIONS]\n      --json",
        })
        self.assertEqual(row["evidence"], ["codex_exec", "codex_json"])
        self.assertIn(("exec", "--help"), self.calls)

    def test_command_rows_with_aliases_still_expose_the_canonical_command(self):
        row = self.inspect("codex", "Commands:\n  e, exec <prompt>   Run non-interactively", {
            ("exec", "--help"): "Usage: codex exec [OPTIONS]\n      --json",
        })
        self.assertEqual(row["evidence"], ["codex_exec", "codex_json"])
        self.assertIn(("exec", "--help"), self.calls)

    def test_long_command_headings_split_only_the_last_word(self):
        words = []
        heading = "Available " * 32 + "Commands:"

        class Heading(str):
            def strip(self):
                return self

            def lower(self):
                return Heading(super().lower())

            def split(self, *args):
                result = super().split(*args)
                words.append(len(result))
                return result

            def rsplit(self, *args):
                result = super().rsplit(*args)
                words.append(len(result))
                return result

        class Text(str):
            def splitlines(self):
                return [Heading(line) if line == heading else line
                        for line in super().splitlines()]

        _, commands = cloud.help_fields(
            Text("Usage: codex\n" + heading + "\n  exec  Run\n"), "codex")
        self.assertEqual(commands, {"exec"})
        self.assertEqual(words, [2])

    def test_long_command_headings_lowercase_only_the_last_word(self):
        sizes = []
        heading = "Available " * 32 + "COMMANDS:"

        class Heading(str):
            def strip(self):
                return self

            def rsplit(self, *args):
                return list(map(Heading, super().rsplit(*args)))

            def lower(self):
                sizes.append(len(self))
                return super().lower()

        class Text(str):
            def splitlines(self):
                return [Heading(line) if line == heading else line
                        for line in super().splitlines()]

        text = Text("Usage: codex\n" + (heading + "\n  exec  Run\n") * 16)
        _, commands = cloud.help_fields(text, "codex")
        self.assertEqual(commands, {"exec"})
        self.assertEqual(sizes, [len("COMMANDS:")] * 16)

    def test_plain_text_lines_skip_command_heading_splitting(self):
        splits = []

        class Line(str):
            def strip(self):
                return self

            def rsplit(self, *args):
                splits.append(self)
                return super().rsplit(*args)

        class Text(str):
            def splitlines(self):
                return list(map(Line, super().splitlines()))

        text = Text("Usage: codex [OPTIONS]\n" + "Run tasks from the terminal.\n" * 16
                    + "Commands:\n  exec  Run\n")
        _, commands = cloud.help_fields(text, "codex")
        self.assertEqual(commands, {"exec"})
        self.assertEqual(splits, ["Commands:"])

    def test_qualified_commands_headings_are_command_tables(self):
        for heading in ("Available Commands:", "Additional Commands:", "Available\tCommands:"):
            _, commands = cloud.help_fields(f"Usage:\n  codex [command]\n\n{heading}\n  exec   Run\n", "codex")
            self.assertEqual(commands, {"exec"})
        row = self.inspect("codex", "Available Commands:\n  exec   Run non-interactively", {
            ("exec", "--help"): "Usage: codex exec [OPTIONS]\n      --json",
        })
        self.assertEqual(row["evidence"], ["codex_exec", "codex_json"])
        self.assertIn(("exec", "--help"), self.calls)

    def test_windows_computer_use_ignores_unc_localappdata(self):
        checked = []
        real = Path.is_file

        def is_file(file):
            checked.append(file)
            return real(file)

        for bad in (r"\\evil\share", "//evil/share"):
            with patch.dict(os.environ, LOCALAPPDATA=bad), \
                    patch.object(cloud, "MAC", False), patch.object(cloud, "WINDOWS", True), \
                    patch.object(Path, "is_file", is_file):
                self.assertFalse(cloud.computer_use()["chatgpt_desktop"])
        self.assertFalse(any("evil" in str(file) for file in checked))

    def test_repeated_executable_lookups_check_the_path_once(self):
        path = self.root / "codex"
        path.write_bytes(b"never execute")
        path.chmod(0o700)
        checked = []
        real = Path.is_file

        def is_file(file):
            if file == path:
                checked.append(file)
            return real(file)

        with patch.object(cloud, "SEARCH", (self.root,)), \
                patch.object(cloud, "WINDOWS", False), patch.object(Path, "is_file", is_file):
            for _ in range(16):
                self.assertEqual(cloud.executable("codex"), path)
        self.assertEqual(checked, [path])

    def test_capitalized_executable_is_found_on_case_insensitive_filesystems(self):
        path = self.root / "codex"

        def is_file(file):
            return file == path

        with patch.object(cloud, "SEARCH", (self.root,)), \
                patch.object(cloud, "WINDOWS", False), \
                patch.object(os, "listdir", return_value=["Codex"]), \
                patch.object(Path, "is_file", is_file), \
                patch.object(os, "access", return_value=True):
            self.assertEqual(cloud.executable("codex"), path)

    def test_missing_executable_lookups_read_each_path_folder_once(self):
        folder = self.root / "bin"
        folder.mkdir()
        reads = []
        stats = []
        real_listdir = os.listdir
        real_is_file = Path.is_file

        def listdir(path):
            if Path(path) == folder:
                reads.append(Path(path))
            return real_listdir(path)

        def is_file(file):
            if file.parent == folder:
                stats.append(file)
            return real_is_file(file)

        with patch.object(cloud, "SEARCH", (folder,)), patch.object(cloud, "WINDOWS", False):
            with patch.object(os, "listdir", listdir), patch.object(Path, "is_file", is_file):
                for index in range(16):
                    self.assertIsNone(cloud.executable(f"missing{index}"))
        self.assertEqual(reads, [folder])
        self.assertEqual(stats, [])

    def test_nonexistent_path_folder_skips_per_name_file_checks(self):
        missing = self.root / "missing"
        reads = []
        stats = []
        real_listdir = os.listdir
        real_is_file = Path.is_file

        def listdir(path):
            if Path(path) == missing:
                reads.append(Path(path))
            return real_listdir(path)

        def is_file(file):
            if file.parent == missing:
                stats.append(file)
            return real_is_file(file)

        with patch.object(cloud, "SEARCH", (missing,)), patch.object(cloud, "WINDOWS", False):
            with patch.object(os, "listdir", listdir), patch.object(Path, "is_file", is_file):
                for index in range(16):
                    self.assertIsNone(cloud.executable(f"missing{index}"))
        self.assertEqual(reads, [missing])
        self.assertEqual(stats, [])

    def test_windows_search_builds_filenames_once_across_path_folders(self):
        additions = []

        class Name(str):
            def __add__(self, suffix):
                additions.append(suffix)
                return super().__add__(suffix)

        entries = tuple(self.root / str(index) for index in range(16))
        with patch.object(os, "listdir", side_effect=PermissionError()), \
                patch.object(Path, "is_file", return_value=False) as checked:
            self.assertIsNone(cloud.executable_in(Name("codex"), entries, True))
        self.assertEqual(checked.call_count, 32)
        self.assertEqual(additions, [".exe", ".cmd"])

    def test_windows_search_folds_filenames_once_across_folders(self):
        folds = []

        class Name(str):
            def __add__(self, suffix):
                return Name(super().__add__(suffix))

            def casefold(self):
                folds.append(str(self))
                return super().casefold()

        entries = tuple(self.root / str(index) for index in range(16))
        expected = entries[-1] / "codex.cmd"
        cloud.executable_in.cache_clear()
        self.addCleanup(cloud.executable_in.cache_clear)
        with patch.object(cloud, "folder_entries", return_value={"codex.exe", "codex.cmd"}), \
                patch.object(Path, "is_file", lambda path: path == expected), \
                patch.object(os, "access", return_value=True):
            self.assertEqual(cloud.executable_in(Name("codex"), entries, True), expected)
        self.assertEqual(folds, ["codex.exe", "codex.cmd"])

    def test_executable_checks_duplicate_path_entries_once(self):
        blocked = self.root / "blocked"
        checked = []

        def listdir(path):
            raise PermissionError(13, "Permission denied")

        def is_file(file):
            checked.append(file)
            return False

        with patch.object(cloud, "SEARCH", (blocked,) * 16), patch.object(cloud, "WINDOWS", False):
            with patch.object(os, "listdir", listdir), patch.object(Path, "is_file", is_file):
                self.assertIsNone(cloud.executable("codex"))
        self.assertEqual(checked, [blocked / "codex"])

    def test_unreadable_sandbox_exec_does_not_fail_macos_run(self):
        seen = {}

        class FakeStream:
            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

            def read(self, n):
                return b"ok"

        class FakeChild:
            pid = 42
            returncode = 0
            stdout = FakeStream()

            def wait(self, timeout=None):
                return 0

        def popen(argv, **kw):
            seen["argv"] = argv
            return FakeChild()

        def is_file(path):
            raise PermissionError(13, "Permission denied")

        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "is_file", is_file), \
                patch.object(os, "killpg", create=True), \
                patch.object(cloud.signal, "SIGKILL", 9, create=True), \
                patch.object(subprocess, "Popen", side_effect=popen):
            self.assertEqual(cloud.run(self.root / "codex", ["--version"], self.root,
                                       time.monotonic() + 5), "ok")
        self.assertEqual(seen["argv"], [str(self.root / "codex"), "--version"])

    def test_mac_computer_use_ignores_relative_home(self):
        checked = []

        def is_file(file):
            checked.append(file)
            return False

        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "home", return_value=Path("relative")), \
                patch.object(Path, "is_file", is_file):
            self.assertFalse(cloud.computer_use()["chatgpt_desktop"])
        self.assertFalse(any("relative" in str(file) for file in checked))

    def test_mac_computer_use_ignores_network_home(self):
        checked = []

        def is_file(file):
            checked.append(file)
            return False

        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "home", return_value=Path("//evil/share")), \
                patch.object(Path, "is_file", is_file):
            self.assertFalse(cloud.computer_use()["chatgpt_desktop"])
        self.assertFalse(any("evil" in str(file) for file in checked))

    def test_optional_help_runtime_error_does_not_lose_probe_result(self):
        top = "Commands:\n  exec   Run non-interactively"
        row = self.inspect("codex", top, {("exec", "--help"): RuntimeError("PRIVATE_threads")})
        self.assertEqual(row, {**cloud.empty("ok"), "cli_version": "0.179.0"})

    def test_undecodable_optional_help_marks_the_probe_unrecognized(self):
        top = "Commands:\n  exec   Run non-interactively"
        row = self.inspect("codex", top, {("exec", "--help"): UnicodeError("PRIVATE_codec")})
        self.assertEqual(row, cloud.empty("unrecognized"))
        self.assertNotIn("PRIVATE", json.dumps(row))

    def test_windows_quoted_path_entry_is_searched(self):
        from pathlib import PureWindowsPath

        with patch("pathlib.Path", PureWindowsPath), patch.object(os, "pathsep", ";"), \
                patch.dict(os.environ, PATH=r'"C:\Tools";C:\bin'):
            loaded = runpy.run_path(cloud.__file__, {"READY": True, "WINDOWS": True})
        self.assertEqual(loaded["SEARCH"], (PureWindowsPath(r"C:\Tools"), PureWindowsPath(r"C:\bin")))

    def test_windows_partly_quoted_path_entry_is_searched(self):
        from pathlib import PureWindowsPath

        with patch("pathlib.Path", PureWindowsPath), patch.object(os, "pathsep", ";"), \
                patch.dict(os.environ, PATH=r'C:\"Program Files"\nodejs;"C:\Tools"\bin'):
            loaded = runpy.run_path(cloud.__file__, {"READY": True, "WINDOWS": True})
        self.assertEqual(loaded["SEARCH"], (PureWindowsPath(r"C:\Program Files\nodejs"),
                                            PureWindowsPath(r"C:\Tools\bin")))

    def test_windows_quoted_path_entry_keeps_its_semicolon(self):
        from pathlib import PureWindowsPath

        with patch("pathlib.Path", PureWindowsPath), patch.object(os, "pathsep", ";"), \
                patch.dict(os.environ, PATH=r'"C:\Tools;old\bin";C:\bin'):
            loaded = runpy.run_path(cloud.__file__, {"READY": True, "WINDOWS": True})
            rendered = loaded["search_path"](loaded["SEARCH"])
        self.assertEqual(loaded["SEARCH"], (PureWindowsPath(r"C:\Tools;old\bin"),
                                            PureWindowsPath(r"C:\bin")))
        self.assertEqual(rendered, r'"C:\Tools;old\bin";C:\bin')

    def test_search_path_ignores_double_slash_entries(self):
        with patch.dict(os.environ, PATH=os.pathsep.join(["//evil/share", str(self.root)])):
            loaded = runpy.run_path(cloud.__file__)
        self.assertEqual(loaded["SEARCH"], (self.root,))

    def test_local_path_rejects_parent_traversal_in_environment_paths(self):
        traversal = self.root / "bin" / ".." / "outside"
        with patch.dict(os.environ, PATH=str(traversal)):
            loaded = runpy.run_path(cloud.__file__)
        self.assertEqual(loaded["SEARCH"], ())
        with patch.object(subprocess, "Popen", side_effect=AssertionError("launched")):
            with self.assertRaises(cloud.Invalid):
                cloud.run("never", list(ACTIVE), self.root, time.monotonic() + 5,
                          profile=traversal / ".claude")

    def test_windows_cleanup_overrun_inside_reserve_still_reports(self):
        clock = [0.0]
        fake_time = Mock()
        fake_time.monotonic.side_effect = lambda: clock[0]
        fake_time.time.return_value = 42
        use = {"freefall": False, "noca": False, "chatgpt_desktop": False}

        def backgrounded(function, tool, deadline):
            finish = deadline + 2 + 0.3
            task = Mock()

            def result(timeout):
                remaining = finish - clock[0]
                if remaining > timeout:
                    clock[0] += timeout
                    raise FutureTimeout()
                clock[0] = finish
                return cloud.empty("ok")

            task.result.side_effect = result
            return task

        with patch.object(cloud, "time", fake_time), \
                patch.object(cloud, "MAC", False), \
                patch.object(cloud, "WINDOWS", True), \
                patch.object(cloud, "computer_use", return_value=use), \
                patch.object(cloud, "background", backgrounded):
            providers = cloud.report()["providers"]
        self.assertEqual(providers, {tool: cloud.empty("ok") for tool in VERSION})

    def test_unstarted_reader_closes_child_stdout_and_stops_child(self):
        started = []
        real = subprocess.Popen

        def popen(*args, **kw):
            started.append(real(*args, **kw))
            return started[-1]

        with patch.object(subprocess, "Popen", popen), \
                patch.object(cloud, "background", side_effect=RuntimeError("PRIVATE_threads")):
            with self.assertRaises(RuntimeError):
                cloud.run(sys.executable, ["-I", "-S", "-c", "import time;time.sleep(10)"],
                          self.root, time.monotonic() + 5)
        child, = started
        self.assertTrue(child.stdout.closed)
        self.assertNotEqual(child.wait(timeout=5), 0)


    def test_interrupted_reader_start_closes_stdout_and_stops_child(self):
        child = Mock(returncode=None)
        with patch.object(cloud, "MAC", False), patch.object(cloud, "WINDOWS", True), \
                patch.object(subprocess, "CREATE_NO_WINDOW", 0, create=True), \
                patch.object(subprocess, "Popen", return_value=child), \
                patch.object(subprocess, "run") as kill, \
                patch.object(cloud, "background", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                cloud.run(self.root / "codex", ["--help"], self.root,
                          time.monotonic() + 5)
        kill.assert_called_once()
        child.kill.assert_called_once_with()
        child.wait.assert_called_once_with(timeout=0.3)
        child.stdout.close.assert_called_once_with()

    def test_unreadable_ctypes_library_uses_the_default_system_directory(self):
        real_import = builtins.__import__

        def blocked(name, *args):
            if name == "ctypes":
                raise OSError("PRIVATE_blocked")
            return real_import(name, *args)

        with patch("builtins.__import__", side_effect=blocked):
            self.assertEqual(cloud.system_directory(), Path(r"C:\Windows\System32"))

    def test_windows_timeout_without_ctypes_still_stops_the_cli(self):
        child = Mock(returncode=None, pid=42)
        task = Mock()
        task.result.side_effect = FutureTimeout()
        with patch.dict(sys.modules, {"ctypes": None}), \
                patch.object(cloud, "MAC", False), patch.object(cloud, "WINDOWS", True), \
                patch.object(subprocess, "CREATE_NO_WINDOW", 0, create=True), \
                patch.object(subprocess, "Popen", return_value=child), \
                patch.object(subprocess, "run") as kill, \
                patch.object(cloud, "background", return_value=task):
            with self.assertRaises(FutureTimeout):
                cloud.run(self.root / "codex", ["--help"], self.root, time.monotonic() + 5)
        kill.assert_called_once()
        self.assertEqual(Path(kill.call_args[0][0][0]).name, "taskkill.exe")
        child.kill.assert_called_once_with()

    def test_timed_out_cli_group_is_signalled_once(self):
        child = Mock(returncode=None, pid=42)
        task = Mock()
        task.result.side_effect = FutureTimeout()
        with patch.object(cloud, "MAC", False), patch.object(cloud, "WINDOWS", False), \
                patch.object(os, "killpg", create=True) as kill, \
                patch.object(cloud.signal, "SIGKILL", 9, create=True), \
                patch.object(subprocess, "Popen", return_value=child), \
                patch.object(cloud, "background", return_value=task):
            with self.assertRaises(FutureTimeout):
                cloud.run(self.root / "codex", ["--help"], self.root, time.monotonic() + 5)
        kill.assert_called_once_with(42, 9)

    def test_failed_group_signal_still_stops_the_cli(self):
        child = Mock(returncode=None, pid=42)
        task = Mock()
        task.result.side_effect = FutureTimeout()
        with patch.object(cloud, "MAC", False), patch.object(cloud, "WINDOWS", False), \
                patch.object(os, "killpg", side_effect=OSError(), create=True), \
                patch.object(cloud.signal, "SIGKILL", 9, create=True), \
                patch.object(subprocess, "Popen", return_value=child), \
                patch.object(cloud, "background", return_value=task):
            with self.assertRaises(FutureTimeout):
                cloud.run(self.root / "codex", ["--help"], self.root, time.monotonic() + 5)
        child.kill.assert_called_once_with()
        child.wait.assert_called_once_with(timeout=0.3)

    def test_active_session_json_is_counted_without_encoding_it_again(self):
        body = json.dumps([AGENT]).encode("utf-8")
        seen = []
        decode = cloud.decode_object

        def decoding(data, *args, **kw):
            seen.append(data)
            return decode(data, *args, **kw)

        additional = {
            ("agents", "--help"): "Usage: claude agents\n  --json\n"
                                 "  --setting-sources <list>",
            ACTIVE: body,
        }
        with patch.object(cloud, "decode_object", decoding):
            row = self.inspect("claude", "Commands:\n  agents [options]  Agents",
                               additional)
        self.assertEqual(row["active_local"], 1)
        self.assertEqual(len(seen), 1)
        self.assertEqual(sum(data is not body for data in seen), 0)

    def test_missing_executable_lookups_scan_a_long_search_path_once(self):
        folders = []
        for index in range(65):
            folder = self.root / str(index)
            folder.mkdir()
            folders.append(folder)
        reads = []
        real_listdir = os.listdir

        def listdir(path):
            if Path(path) in folders:
                reads.append(Path(path))
            return real_listdir(path)

        with patch.object(cloud, "SEARCH", tuple(folders)), patch.object(cloud, "WINDOWS", False):
            with patch.object(os, "listdir", listdir):
                for index in range(16):
                    self.assertIsNone(cloud.executable(f"missing{index}"))
        self.assertEqual(len(reads), len(folders))
        self.assertEqual(set(reads), set(folders))

    def test_path_folder_listings_keep_only_tool_names(self):
        folder = self.root / "crowded"
        folder.mkdir()
        for index in range(200):
            (folder / f"other{index}").write_bytes(b"")
        path = folder / "codex"
        path.write_bytes(b"never execute")
        path.chmod(0o700)
        with patch.object(cloud, "SEARCH", (folder,)), patch.object(cloud, "WINDOWS", False):
            self.assertEqual(cloud.executable("codex"), path)
        self.assertEqual(cloud.folder_entries(folder, False), {"codex"})

    def test_nonwindows_path_folder_listings_do_not_split_file_names(self):
        splits = []

        class Name(str):
            def casefold(self):
                return self

            def partition(self, separator):
                splits.append(str(self))
                return super().partition(separator)

        entries = [Name(f"other{index}") for index in range(16)]
        entries.append(Name("codex"))
        cloud.folder_entries.cache_clear()
        self.addCleanup(cloud.folder_entries.cache_clear)
        with patch.object(os, "listdir", return_value=entries):
            self.assertEqual(cloud.folder_entries(self.root, False), {"codex"})
        self.assertEqual(splits, [])

    def test_windows_path_folder_listings_fold_each_name_once(self):
        folds = []

        class Name(str):
            def casefold(self):
                folds.append(str(self))
                return self

            def partition(self, separator):
                head, marker, tail = super().partition(separator)
                return Name(head), marker, tail

        entries = [Name("other"), Name("codex.exe")]
        cloud.folder_entries.cache_clear()
        self.addCleanup(cloud.folder_entries.cache_clear)
        with patch.object(os, "listdir", return_value=entries):
            self.assertEqual(cloud.folder_entries(self.root, True), {"codex.exe"})
        self.assertEqual(folds, ["other", "codex.exe"])

    def test_windows_path_folder_listings_drop_files_left_by_updates(self):
        folder = self.root / "updated"
        folder.mkdir()
        for index in range(100):
            (folder / f"claude.exe.old.{index}").write_bytes(b"")
        for name in ("claude.exe", "codex.cmd"):
            (folder / name).write_bytes(b"never execute")
            (folder / name).chmod(0o700)
        with patch.object(cloud, "SEARCH", (folder,)), patch.object(cloud, "WINDOWS", True):
            self.assertEqual(cloud.executable("claude"), folder / "claude.exe")
            self.assertEqual(cloud.executable("codex"), folder / "codex.cmd")
        self.assertEqual(len(cloud.folder_entries(folder, True)), 2)


if __name__ == "__main__":
    unittest.main()
