"""Offline probes for version-gated, non-interactive CLI capability discovery."""

from concurrent.futures import TimeoutError as FutureTimeout
import errno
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

import cloud_inventory as cloud
import together

VERSION = {
    "codex": "codex-cli 0.179.0", "claude": "2.1.354 (Claude Code)",
    "devin": "devin 3000.17.27 (42de450d5a72)", "grok": "grok 1.0.116 (d45bc0d81417) [stable]",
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
        cloud.present.cache_clear()
        for item in (patch.object(cloud, "SEARCH", (self.root,)),
                     patch.dict(os.environ, HOME=str(self.root), USERPROFILE=str(self.root))):
            item.start()
            self.addCleanup(item.stop)

    def make_directory_symlink(self, link, target):
        try:
            link.symlink_to(target, target_is_directory=True)
            return
        except (OSError, NotImplementedError) as error:
            denied = (isinstance(error, (PermissionError, NotImplementedError))
                      or getattr(error, "winerror", None) == 1314
                      or error.errno in (errno.ENOSYS, errno.ENOTSUP, errno.EOPNOTSUPP))
            if not denied:
                raise
            symlink_error = error
        # Junctions do not need the Windows symlink privilege, and inventory
        # already treats a directory reparse point as a profile folder.
        if os.name == "nt":
            try:
                import _winapi
                _winapi.CreateJunction(str(target), str(link))
                return
            except (AttributeError, OSError):
                pass
        self.skipTest(f"cannot create directory symlinks ({symlink_error})")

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

    def test_flagless_codex_exec_help_still_proves_local_execution(self):
        with patch.object(cloud.re, "findall", wraps=cloud.re.findall) as findall:
            row = self.inspect("codex", "Commands:\n  exec <prompt>   Run non-interactively", {
                ("exec", "--help"): "Usage: codex exec <prompt>\n",
            })
        findall.assert_not_called()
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

    def test_claude_remote_control_skips_merging_flags_and_commands(self):
        copied = 0

        class Names(set):
            def __or__(self, other):
                nonlocal copied
                names = super().__or__(other)
                copied += len(names)
                return names

        top = "Options:\n" + "".join(f"  --flag-{i}\n" for i in range(31))
        with patch.object(cloud, "set", Names, create=True):
            row = self.inspect("claude", top + "Commands:\n  remote-control  Connect")
        self.assertEqual(row["evidence"], ["claude_remote_control"])
        self.assertEqual(copied, 0)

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

    def test_claude_looks_up_each_session_key_once(self):
        lookups = []

        class Seen(set):
            def __contains__(self, key):
                lookups.append(key)
                return super().__contains__(key)

            def add(self, key):
                lookups.append(key)
                super().add(key)

        pids = list(range(1, 17))
        rows = [{**AGENT, "pid": pid} for pid in pids]
        with patch.object(cloud, "set", Seen, create=True):
            self.assertEqual(cloud.active_count(json.dumps(rows)), len(rows))
        self.assertEqual(lookups, pids)
        with self.assertRaises(cloud.Invalid):
            cloud.active_count(json.dumps(rows + [rows[0]]))

    def test_claude_reads_each_session_field_once(self):
        reads = []

        class Row(dict):
            def get(self, key, default=None):
                reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        rows = [Row({**BACKGROUND, "id": f"PRIVATE_id{index}"}) for index in range(16)]
        with patch.object(cloud, "decode_object", return_value=rows):
            self.assertEqual(cloud.active_count(b"[]"), len(rows))
        for key in ("startedAt", "cwd", "kind", "id", "state"):
            self.assertEqual(reads.count(key), len(rows))
        self.assertEqual(len(reads), 5 * len(rows))

    def test_claude_ignores_flags_before_agents_usage(self):
        help_text = ("Unsupported options:\n  --setting-sources\n"
                     "Usage: claude agents [options]\n  --json")
        row = self.inspect("claude", "Commands:\n  agents [options]",
                           {("agents", "--help"): help_text, ACTIVE: "[]"})
        self.assertIn("claude_agents_json", row["evidence"])
        self.assertNotIn(ACTIVE, self.calls)
        self.assertIsNone(row["active_local"])

    def test_claude_ignores_unsupported_agent_flags(self):
        for heading in ("Unsupported options:", "  Removed Flags:", "Example:", "  Usage examples:",
                        "Examples:\n  Load user settings only:"):
            help_text = (f"Usage: claude agents [options]\n{heading}\n    --setting-sources <list>\n"
                         "Options:\n  --json")
            row = self.inspect("claude", "Commands:\n  agents [options]",
                               {("agents", "--help"): help_text, ACTIVE: "[]"})
            self.assertIn("claude_agents_json", row["evidence"])
            self.assertNotIn(ACTIVE, self.calls)
            self.assertIsNone(row["active_local"])

    def test_claude_ignores_flags_from_the_next_usage_block(self):
        help_text = ("Usage: claude agents [options]\n  --json\n\n"
                     "Usage: claude [options]\n  --setting-sources <list>")
        row = self.inspect("claude", "Commands:\n  agents [options]",
                           {("agents", "--help"): help_text, ACTIVE: "[]"})
        self.assertIn("claude_agents_json", row["evidence"])
        self.assertNotIn(ACTIVE, self.calls)
        self.assertIsNone(row["active_local"])

    def test_missing_count_protocol_or_profile_never_falls_back_to_history(self):
        top = "Commands:\n  agents [options]"
        for flags in ("  --all", "  --json", "  --json-schema <spec>\n  --setting-sources <sources>",
                      "  --json\n  -s,\n          --setting-sources is unavailable"):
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

    def test_directory_symlink_setup_skips_only_when_unavailable(self):
        denied = OSError("symlink privilege not held")
        denied.winerror = 1314
        link, target = self.root / "link", self.root / ".claude"
        for system in ("posix", "nt"):
            for error, expected in ((denied, unittest.SkipTest), (NotImplementedError(), unittest.SkipTest),
                                    (FileExistsError(), FileExistsError)):
                api = Mock()
                api.CreateJunction.side_effect = PermissionError()
                with self.subTest(system=system, error=error), patch.object(os, "name", system), \
                        patch.dict(sys.modules, {"_winapi": api}), patch.object(Path, "symlink_to", side_effect=error):
                    with self.assertRaises(expected):
                        self.make_directory_symlink(link, target)
                    if system == "nt" and expected is unittest.SkipTest:
                        api.CreateJunction.assert_called_once_with(str(target), str(link))
                    else:
                        api.CreateJunction.assert_not_called()

    def test_directory_symlink_setup_accepts_a_windows_junction(self):
        link, target = self.root / "link", self.root / ".claude"
        api = Mock()
        with patch.object(os, "name", "nt"), patch.dict(sys.modules, {"_winapi": api}), \
                patch.object(Path, "symlink_to", side_effect=PermissionError), patch.object(self, "skipTest", self.fail):
            self.make_directory_symlink(link, target)
        api.CreateJunction.assert_called_once_with(str(target), str(link))

    def test_profile_check_accepts_symlinks_without_following_them(self):
        profile = Mock(spec=Path)
        profile.lstat.return_value.st_mode = cloud.stat.S_IFLNK | 0o700
        self.assertTrue(cloud.is_directory_or_symlink(profile))
        profile.lstat.return_value.st_mode = cloud.stat.S_IFREG | 0o700
        self.assertFalse(cloud.is_directory_or_symlink(profile))
        profile.stat.assert_not_called()

    def test_claude_counts_sessions_through_a_symlinked_profile(self):
        target = self.root / "claude-profile"
        target.mkdir()
        (self.root / ".claude").rmdir()
        self.make_directory_symlink(self.root / ".claude", target)
        row = self.inspect("claude", "Commands:\n  agents [options]", {
            ("agents", "--help"): "Usage: claude agents\n  --json\n  --setting-sources <list>",
            ACTIVE: json.dumps([AGENT]),
        })
        self.assertEqual(row["active_local"], 1)
        self.assertIn(ACTIVE, self.calls)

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

    def test_grok_never_probes_unsupported_words_as_prompts(self):
        top = "Commands:\n  sessions  List sessions\nOptions:\n  -p, --single [prompt]\n"
        for version, text in [(VERSION["grok"], top + "Commands:\n  cloud  Cloud"),
                              ("grok 2.0.0", top + "          cloud send is available elsewhere"),
                              ("grok 2.0.0", top + "  Usage: grok sessions [COMMAND]\nCommands:\n"
                                             "  cloud  List cloud sessions"),
                              ("grok 2.0.0", top + "Unsupported Commands:\n  cloud  Not available"),
                              ("grok 2.0.0", "Commands:\n  sessions  List sessions\n  Unsupported Commands:\n"
                                             "    cloud  Not available\nOptions:\n  -p, --single"),
                              ("grok 2.0.0", top + "Removed Subcommands:\n  cloud  No longer supported"),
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
        self.assertEqual(row,cloud.empty("unrecognized"))
        row = self.inspect("grok","",version=OSError("PRIVATE_details"))
        self.assertEqual(row,cloud.empty("failed"))
        with patch.object(cloud,"MAC",False), patch.object(cloud,"WINDOWS",False):
            report=cloud.report()
        self.assertEqual(set(report["providers"]),set(VERSION))
        self.assertTrue(all(row==cloud.empty("missing") for row in report["providers"].values()))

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

    def test_run_skips_a_probe_if_a_symlink_replaces_its_home(self):
        folder = self.root / "probe"
        folder.mkdir()
        cloud.environment(folder)
        folder.rmdir()
        self.make_directory_symlink(folder, self.root / ".claude")
        with patch.object(subprocess, "Popen", side_effect=AssertionError("launched")):
            with self.assertRaises(cloud.Invalid):
                cloud.run("never", ["--help"], folder, time.monotonic() + 5)

    def test_run_rejects_relative_and_network_homes(self):
        for bad in (Path("."), Path("//evil/share"), Path(r"\\evil\share")):
            with patch.object(os, "lstat", side_effect=AssertionError("touched")), \
                    patch.object(subprocess, "Popen", side_effect=AssertionError("launched")):
                with self.assertRaises(cloud.Invalid):
                    cloud.run("never", ["--help"], bad, time.monotonic() + 5)

    def test_run_skips_claude_if_the_profile_disappears(self):
        profile = self.root / ".claude"
        profile.rmdir()
        with patch.object(subprocess, "Popen", side_effect=AssertionError("launched")):
            with self.assertRaises(FileNotFoundError):
                cloud.run("never", list(ACTIVE), self.root, time.monotonic() + 5, profile=profile)

    def test_run_skips_claude_if_a_file_replaces_the_profile(self):
        profile = self.root / ".claude"
        profile.rmdir()
        profile.touch()
        with patch.object(cloud, "MAC", False), \
                patch.object(subprocess, "Popen", side_effect=AssertionError("launched")):
            with self.assertRaises(cloud.Invalid):
                cloud.run("never", list(ACTIVE), self.root, time.monotonic() + 5, profile=profile)

    def test_run_rejects_profiles_that_resolve_to_network_paths(self):
        with patch.object(Path, "resolve", return_value=Path("//evil/share/.claude")), \
                patch.object(subprocess, "Popen", side_effect=AssertionError("launched")):
            with self.assertRaises(cloud.Invalid):
                cloud.run("never", list(ACTIVE), self.root, time.monotonic() + 5,
                          profile=self.root / ".claude")

    def test_run_rejects_relative_and_network_profiles(self):
        for bad in (Path("relative") / ".claude", Path("//evil/share/.claude"), Path(r"\\evil\share\.claude")):
            with patch.object(subprocess, "Popen", side_effect=AssertionError("launched")):
                with self.assertRaises(cloud.Invalid):
                    cloud.run("never", list(ACTIVE), self.root, time.monotonic() + 5, profile=bad)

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

    def test_windows_path_cache_keeps_only_exe_and_cmd_names(self):
        names = ["Codex.EXE", "Claude.CmD"] + [f"lib{i}.dll" for i in range(30)]
        with patch.object(os, "listdir", return_value=names) as listdir:
            self.assertIsNone(cloud.executable_in("grok", (self.root,), True))
            entries = cloud.folder_entries(self.root, True)
            listdir.assert_called_once_with(self.root)
            self.assertEqual(len(entries), 2)
            self.assertEqual(entries, {"codex.exe", "claude.cmd"})
            self.assertEqual(cloud.folder_entries(self.root, False), set(names))

    def test_windows_path_folds_only_the_suffix_of_unrelated_files(self):
        names = ["Codex.EXE", "Claude.CmD"] + [f"{i:064x}.dll" for i in range(30)]
        folded = 0

        def casefold(name):
            nonlocal folded
            folded += len(name)
            return name.casefold()

        with patch.object(os, "listdir", return_value=names), \
                patch.object(cloud, "str", Mock(casefold=casefold), create=True):
            self.assertEqual(cloud.folder_entries(self.root, True), {"codex.exe", "claude.cmd"})
        self.assertEqual(folded, 4 * len(names) + sum(map(len, names[:2])))

    def test_windows_path_skips_name_checks_in_folders_with_only_dlls(self):
        checked = []

        class Names(frozenset):
            def __contains__(self, name):
                checked.append(name)
                return super().__contains__(name)

        listings = [["lib.dll"]] * 15 + [["other.exe"]]
        entries = tuple(self.root / str(i) for i in range(len(listings)))
        with patch.object(os, "listdir", side_effect=listings), \
                patch.object(cloud, "frozenset", Names, create=True):
            self.assertIsNone(cloud.executable_in("codex", entries, True))
        self.assertEqual(checked, ["codex.exe", "codex.cmd"])

    def test_windows_path_search_builds_each_filename_once(self):
        suffixes = []

        class Name(str):
            def __add__(self, suffix):
                suffixes.append(suffix)
                return super().__add__(suffix)

        shim = self.root / "Codex.cmd"
        shim.write_bytes(b"never execute")
        shim.chmod(0o700)
        entries = tuple(self.root / str(i) for i in range(15)) + (self.root,)
        self.assertEqual(cloud.executable_in(Name("Codex"), entries, True), shim)
        self.assertEqual(suffixes, [".exe", ".cmd"])

    def test_windows_cmd_shim_counts_as_installed_cli(self):
        shim = self.root / "codex.cmd"
        shim.write_bytes(b"never execute")
        shim.chmod(0o700)
        with patch.object(cloud, "WINDOWS", True):
            self.assertEqual(cloud.executable("codex"), shim)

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

    def test_recursive_cleanup_failure_does_not_lose_the_result(self):
        real = tempfile.TemporaryDirectory.cleanup

        def cleanup(folder):
            real(folder)
            raise RecursionError("maximum recursion depth exceeded")

        with patch.object(tempfile.TemporaryDirectory, "cleanup", cleanup):
            row = self.inspect("claude", "  -p, --print")
        self.assertEqual(row, {"state": "ok", "cli_version": "2.1.354", "local": True, "cloud": False,
                               "evidence": ["claude_print"], "active_local": None})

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

    def test_slow_sandbox_check_does_not_launch_an_expired_probe(self):
        clock = Mock()

        def sandbox_exec(is_file):
            clock.monotonic.return_value = 1
            return True

        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(cloud, "time", clock), patch.object(cloud, "sandbox_exec", sandbox_exec), \
                patch.object(subprocess, "Popen", side_effect=AssertionError("launched")):
            for deadline, wait in ((1, 4), (4, 1)):
                clock.monotonic.return_value = 0
                with self.assertRaises(TimeoutError):
                    cloud.run("never", ["--help"], self.root, deadline, wait=wait)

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

    def test_unavailable_stdout_skips_cli_probes(self):
        background = Mock()
        runtime = {"READY": True, "WINDOWS": cloud.WINDOWS, "background": background}
        read_only = open(os.devnull, "r")
        self.addCleanup(read_only.close)
        detached = open(os.devnull, "w")
        detached.detach().close()
        for stdout, message in ((None, "open stdout"), (Mock(closed=True), "open stdout"),
                                (detached, "open stdout"),
                                (read_only, "stdout is read-only.*Redirect stdout.*run it again")):
            with patch.object(sys, "argv", [cloud.__file__]), patch.object(sys, "stdout", stdout):
                with self.assertRaisesRegex(SystemExit, message):
                    runpy.run_path(cloud.__file__, init_globals=runtime, run_name="__main__")
        background.assert_not_called()

    def test_missing_stdout_reports_the_interrupted_write(self):
        with patch.object(sys, "stdout", None):
            with self.assertRaisesRegex(SystemExit, "open stdout"):
                cloud.write_report({})

    def test_closed_stdout_stream_reports_the_interrupted_write(self):
        stdout = open(os.devnull, "w")
        stdout.close()
        with patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "open stdout"):
                cloud.write_report({})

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
                patch.object(os, "fstat", return_value=Mock(st_mode=cloud.stat.S_IFIFO)), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "open stdout"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

    def test_windows_regular_file_invalid_output_error_is_preserved(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EINVAL, "Invalid argument")
        stdout.fileno.return_value = 1
        with patch.object(cloud, "WINDOWS", True), patch.object(sys, "stdout", stdout), \
                patch.object(os, "fstat", return_value=Mock(st_mode=cloud.stat.S_IFREG)):
            with self.assertRaises(OSError) as error:
                cloud.write_report({})
        self.assertEqual(error.exception.errno, errno.EINVAL)

    def test_closed_stdout_descriptor_reports_the_interrupted_write(self):
        stdout = Mock()
        stdout.fileno.return_value = 1
        for error in (OSError(errno.EBADF, "Bad file descriptor"),
                      ConnectionResetError(), ConnectionAbortedError()):
            stdout.flush.side_effect = error
            with self.subTest(error=error), patch.object(sys, "stdout", stdout), \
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

    def test_failed_stdout_redirect_still_reports_write_error(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.ENOSPC, "No space left on device")
        stdout.fileno.side_effect = OSError(errno.EBADF, "Bad file descriptor")
        with patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "disk is full.*Free space.*run it again"):
                cloud.write_report({})
        stdout.fileno.side_effect = None
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), \
                patch.object(os, "dup2", side_effect=OSError(errno.EBADF, "Bad file descriptor")), \
                patch.object(os, "close") as close:
            with self.assertRaisesRegex(SystemExit, "disk is full.*Free space.*run it again"):
                cloud.write_report({})
        close.assert_called_once_with(3)

    def test_blocked_stdout_says_how_to_retry_the_report(self):
        stdout = Mock()
        stdout.flush.side_effect = BlockingIOError(errno.EAGAIN, "Resource temporarily unavailable")
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "stdout would block.*redirect stdout.*run it again"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

    def test_full_disk_says_how_to_retry_the_report(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.ENOSPC, "No space left on device")
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "disk is full.*Free space.*run it again"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

    @unittest.skipUnless(hasattr(errno, "EDQUOT"), "EDQUOT is unavailable")
    def test_disk_quota_says_how_to_retry_the_report(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EDQUOT, "Disk quota exceeded")
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "disk quota.*Free space.*redirect stdout.*run it again"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

    def test_file_size_limit_says_how_to_retry_the_report(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EFBIG, "File too large")
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "file size limit.*Raise the limit.*redirect stdout.*run it again"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

    def test_read_only_filesystem_says_how_to_retry_the_report(self):
        stdout = Mock()
        stdout.flush.side_effect = OSError(errno.EROFS, "Read-only file system")
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "read-only.*Redirect stdout.*run it again"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

    def test_permission_denied_stdout_says_how_to_retry_the_report(self):
        stdout = Mock()
        stdout.flush.side_effect = PermissionError(errno.EACCES, "Permission denied")
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "denied.*Redirect stdout.*run it again"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

    def test_regular_file_output_error_is_not_reported_as_lost_connection(self):
        class Output:
            def write(self, text):
                return len(text)

            def flush(self):
                raise OSError(errno.EIO, "Input/output error")

        with patch.object(cloud, "WINDOWS", False), patch.object(sys, "stdout", Output()):
            with self.assertRaises(OSError) as error:
                cloud.write_report({})
        self.assertEqual(error.exception.errno, errno.EIO)

    def test_lost_output_connection_reports_the_interrupted_write(self):
        stdout = Mock()
        stdout.isatty.return_value = True

        def hangup():
            stdout.isatty.return_value = False
            raise OSError(errno.EIO, "Input/output error")

        stdout.flush.side_effect = hangup
        stdout.fileno.return_value = 1
        with patch.object(cloud, "WINDOWS", False), patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "writing to the terminal failed.*run it again"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

    def test_terminal_output_error_does_not_assert_a_lost_connection(self):
        stdout = Mock()
        stdout.isatty.return_value = True
        stdout.flush.side_effect = OSError(errno.EIO, "Input/output error")
        stdout.fileno.return_value = 1
        with patch.object(cloud, "WINDOWS", False), patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaises(SystemExit) as raised:
                cloud.write_report({})
        message = str(raised.exception)
        self.assertIn("writing to the terminal failed", message)
        self.assertNotIn("lost", message)
        redirect.assert_called_once_with(3, 1)

    def test_binary_stdout_reports_the_interrupted_write(self):
        stdout = Mock()
        stdout.write.side_effect = TypeError("write() argument must be str, not bytes")
        stdout.fileno.return_value = 1
        with patch.object(sys, "stdout", stdout), \
                patch.object(os, "open", return_value=3), patch.object(os, "dup2") as redirect, \
                patch.object(os, "close"):
            with self.assertRaisesRegex(SystemExit, "does not accept text.*terminal or a file.*run it again"):
                cloud.write_report({})
        redirect.assert_called_once_with(3, 1)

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

    def test_crlf_help_output_is_parsed(self):
        flags, commands = cloud.help_fields(
            "Usage: claude agents\r\nCommands:\r\n  list  List agents\r\nOptions:\r\n  --json\r\n",
            "claude agents",
        )
        self.assertEqual(flags, {"json"})
        self.assertEqual(commands, {"list"})

    def test_crlf_normalization_skips_help_after_the_matching_usage(self):
        copied = []

        class Help(str):
            def replace(self, old, new):
                copied.append(len(self))
                return super().replace(old, new)

            def __getitem__(self, key):
                part = super().__getitem__(key)
                return Help(part) if isinstance(key, slice) else part

        head = "Usage: codex [OPTIONS]\r\nCommands:\r\n  exec   Run\r\n"
        tail = "\r\nUsage: codex exec [OPTIONS]\r\n" + "  --cloud\r\n" * 2000
        flags, commands = cloud.help_fields(Help(head + tail), "codex")
        self.assertEqual(flags, set())
        self.assertEqual(commands, {"exec"})
        self.assertEqual(copied, [len(head)])

    def test_help_parsing_does_not_copy_text_after_the_matching_usage(self):
        copies = []
        real_split = cloud.re.split

        def split(pattern, text, *args, **kw):
            parts = real_split(pattern, text, *args, **kw)
            copies.extend(map(len, parts))
            return parts

        text = ("Usage: codex [OPTIONS]\nCommands:\n  exec   Run\n"
                "\nUsage: codex exec [OPTIONS]\n" + "  --cloud\n" * 2000)
        with patch.object(cloud.re, "split", split):
            flags, commands = cloud.help_fields(text, "codex")
        self.assertEqual(flags, set())
        self.assertEqual(commands, {"exec"})
        self.assertEqual(sum(copies), 0)

    def test_help_parsing_skips_splitting_lines_before_command_tables(self):
        split_lines = []

        class Help(str):
            def __getitem__(self, key):
                part = super().__getitem__(key)
                return Help(part) if isinstance(key, slice) else part

            def replace(self, old, new):
                return Help(super().replace(old, new))

            def splitlines(self, keepends=False):
                lines = super().splitlines(keepends)
                split_lines.append(len(lines))
                return lines

        options = "Options:\n" + "  --flag   Describe flag\n" * 64
        flags, commands = cloud.help_fields(Help("Usage: codex exec [OPTIONS]\n" + options), "codex exec")
        self.assertEqual(flags, {"flag"})
        self.assertEqual(commands, set())
        self.assertEqual(split_lines, [])
        flags, commands = cloud.help_fields(
            Help("Usage: codex [OPTIONS]\n" + options + "\nCommands:\n  exec   Run\n"),
            "codex",
        )
        self.assertEqual(flags, {"flag"})
        self.assertEqual(commands, {"exec"})
        self.assertEqual(split_lines, [2])

    def test_help_indent_counts_leading_spaces_without_copying_blocks(self):
        copied = []

        class Block(str):
            def lstrip(self, chars=None):
                copied.append(len(self))
                return super().lstrip(chars)

        real_split = cloud.re.split

        def split(pattern, text, *args, **kw):
            return [Block(part) for part in real_split(pattern, text, *args, **kw)]

        text = ("Usage: claude [OPTIONS]\nOptions:\n" + "  --flag\n" * 1000
                + "\nExamples:\n    --example\n")
        with patch.object(cloud.re, "split", split):
            flags, commands = cloud.help_fields(text, "claude")
        self.assertEqual(flags, {"flag"})
        self.assertEqual(commands, set())
        self.assertEqual(copied, [])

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

    def test_macos_sandbox_confines_writes_to_the_disposable_home(self):
        launched = []

        def popen(argv, **kw):
            launched.append(argv)
            raise OSError("stop")

        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "is_file", lambda p: p.as_posix() == "/usr/bin/sandbox-exec"), \
                patch.object(subprocess, "Popen", side_effect=popen):
            with self.assertRaises(OSError):
                cloud.run(self.root / "codex", ["--version"], self.root,
                          time.monotonic() + 5)
        argv, = launched
        rule = argv[argv.index("-p") + 1]
        self.assertIn("WORK=" + str(self.root), argv)
        self.assertIn("(deny file-write*)", rule)
        self.assertIn('(allow file-write* (subpath (param "WORK")) (literal "/dev/null"))', rule)
        self.assertLess(rule.index("(deny file-write*)"), rule.index("(allow file-write*"))

    def test_macos_sandbox_resolves_symlinked_working_folder_path(self):
        real_parent = self.root / "real"
        real_work = real_parent / "work"
        real_work.mkdir(parents=True)
        link_parent = self.root / "link"
        self.make_directory_symlink(link_parent, real_parent)
        launched = []

        def popen(argv, **kw):
            launched.append(argv)
            raise OSError("stop")

        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(Path, "is_file", lambda p: p.as_posix() == "/usr/bin/sandbox-exec"), \
                patch.object(subprocess, "Popen", side_effect=popen):
            with self.assertRaises(OSError):
                cloud.run(self.root / "codex", ["--version"], link_parent / "work",
                          time.monotonic() + 5)
        argv, = launched
        self.assertIn("WORK=" + str(real_work), argv)

    def test_macos_sandbox_resolves_symlinked_profile_path(self):
        real_home = self.root / "real"
        (real_home / ".claude").mkdir(parents=True)
        link_home = self.root / "link"
        self.make_directory_symlink(link_home, real_home)
        seen = {}
        decodes = []

        class Output(bytes):
            def decode(self, encoding):
                decodes.append(len(self))
                return super().decode(encoding)

        class FakeStream:
            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

            def read(self, n):
                return Output(b"[]")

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
            body = cloud.run(self.root / "claude", list(ACTIVE), self.root,
                             time.monotonic() + 5, profile=link_home / ".claude")
            self.assertEqual(decodes, [])
            self.assertEqual(cloud.active_count(bytes(body)), 0)
        resolved = str(real_home / ".claude")
        self.assertIn("PROFILE=" + resolved, seen["argv"])
        self.assertEqual(seen["env"]["CLAUDE_CONFIG_DIR"], resolved)
        self.assertEqual(cloud.environment(self.root)["CLAUDE_CONFIG_DIR"], str(self.root))

    def test_missing_home_directory_does_not_lose_mac_report(self):
        app = Path("/Applications/ChatGPT.app/Contents/Info.plist")
        for error in (RuntimeError("no home"), PermissionError("PRIVATE_home")):
            with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                    patch.object(Path, "home", side_effect=error), \
                    patch.object(Path, "is_file", lambda file: file == app):
                self.assertEqual(cloud.report()["computer_use"],
                                 {"freefall": False, "noca": False, "chatgpt_desktop": True})

    def test_indented_commands_heading_starts_a_command_table(self):
        _, commands = cloud.help_fields(
            "  Usage: codex [OPTIONS]\n  Commands:\n    exec   Run\n",
            "codex",
        )
        self.assertEqual(commands, {"exec"})
        row = self.inspect("codex", "  Commands:\n    exec   Run non-interactively", {
            ("exec", "--help"): "Usage: codex exec [OPTIONS]\n      --json",
        })
        self.assertEqual(row["evidence"], ["codex_exec", "codex_json"])
        self.assertIn(("exec", "--help"), self.calls)

    def test_indented_usage_line_is_parsed(self):
        flags, commands = cloud.help_fields(
            "  Usage: codex exec [OPTIONS]\n  Options:\n    --cloud\n",
            "codex exec",
        )
        self.assertEqual(flags, {"cloud"})
        self.assertEqual(commands, set())

    def test_nested_usage_accepts_spaces_and_tabs_between_commands(self):
        _, commands = cloud.help_fields(
            "Usage: devin  cloud\tdrs [OPTIONS]\nCommands:\n  blueprint-list  List blueprints",
            "devin cloud drs",
        )
        self.assertEqual(commands, {"blueprint-list"})
        with self.assertRaises(cloud.Invalid):
            cloud.help_fields("Usage: devin cloud\ndrs [OPTIONS]", "devin cloud drs")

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
        real = subprocess.Popen
        for bad in ("", "relative", r"\\evil\share"):
            started = []

            def popen(*args, **kw):
                started.append(real(*args, **kw))
                return started[-1]

            with patch.dict(os.environ, SystemRoot=bad), \
                    patch.object(cloud, "WINDOWS", True), patch.object(cloud, "MAC", False), \
                    patch.object(subprocess, "CREATE_NO_WINDOW", 0, create=True), \
                    patch.object(subprocess, "Popen", popen), \
                    patch.object(subprocess, "run", return_value=None) as kill:
                with self.assertRaises((TimeoutError, FutureTimeout)):
                    cloud.run(sys.executable, ["-I", "-S", "-c", "import time;time.sleep(10)"],
                              self.root, time.monotonic() + 0.2)
            child, = started
            self.assertNotEqual(child.wait(timeout=5), 0)
            self.assertEqual(kill.call_args[0][0][0], str(Path(r"C:\Windows") / "System32/taskkill.exe"))
            self.assertIn("env", kill.call_args[1])
            self.assertNotIn("SystemRoot", kill.call_args[1]["env"])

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

    def test_blank_line_ends_a_command_table(self):
        top = ("Commands:\n  sessions  List sessions\n\n"
               "  cloud  mentioned outside the table\nOptions:\n  -p, --single [prompt]\n")
        _, commands = cloud.help_fields("Usage: grok [OPTIONS]\n" + top, "grok")
        self.assertEqual(commands, {"sessions"})
        row = self.inspect("grok", top, version="grok 2.0.0")
        self.assertTrue(row["local"])
        self.assertFalse(row["cloud"])
        self.assertEqual(self.calls, [("--version",), ("--help",)])

    def test_long_flags_with_trailing_short_aliases_are_parsed(self):
        flags, _ = cloud.help_fields(
            "Usage: claude [OPTIONS]\nOptions:\n  --print, -p  Print response\n  --cloud, -c  Cloud\n",
            "claude",
        )
        self.assertEqual(flags, {"print", "cloud"})

    def test_tab_separates_a_command_from_its_description(self):
        top = "Commands:\n  exec\tRun non-interactively\n  cloud is unavailable"
        row = self.inspect("codex", top, {
            ("exec", "--help"): "Usage: codex exec [OPTIONS]",
        })
        self.assertTrue(row["local"])
        self.assertNotIn(("cloud", "--help"), self.calls)

    def test_command_rows_with_positional_arguments_are_commands(self):
        text = "Usage: codex\nCommands:\n  exec <prompt>   Run\n  help [command]  Help"
        _, commands = cloud.help_fields(text, "codex")
        self.assertEqual(commands, {"exec", "help"})
        row = self.inspect("codex", "Commands:\n  exec <prompt>   Run non-interactively", {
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

    def test_command_matching_skips_table_headings(self):
        text = ("Usage: codex [OPTIONS]\nCommands:\n  exec   Run\n"
                "Additional Commands:\n  cloud   Cloud\n")
        with patch.object(cloud.re, "match", wraps=cloud.re.match) as match:
            _, commands = cloud.help_fields(text, "codex")
        self.assertEqual(commands, {"exec", "cloud"})
        self.assertEqual(match.call_count, 2)

    def test_command_matching_skips_wrapped_descriptions(self):
        text = ("Usage: codex [OPTIONS]\nCommands:\n    exec   Run\n"
                + "     cloud   Details\n\t    agents   Details\n" * 15
                + "\thelp   Show help\n     \n  login   Outside the table\n")
        with patch.object(cloud.re, "match", wraps=cloud.re.match) as match:
            _, commands = cloud.help_fields(text, "codex")
        self.assertEqual(commands, {"exec", "help"})
        self.assertEqual(match.call_count, 2)

    def test_qualified_commands_headings_are_command_tables(self):
        for heading in ("Available Commands:", "Additional Commands:"):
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

    def test_large_path_reads_each_folder_once_for_repeated_misses(self):
        entries = tuple(self.root / str(index) for index in range(128))
        reads = []

        def listdir(path):
            reads.append(Path(path))
            return []

        with patch.object(cloud, "SEARCH", entries), patch.object(cloud, "WINDOWS", False):
            with patch.object(os, "listdir", listdir):
                for index in range(16):
                    self.assertIsNone(cloud.executable(f"missing{index}"))
        self.assertEqual(reads, list(entries))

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

    def test_macos_rejects_claude_profile_without_sandbox_exec(self):
        with patch.object(cloud, "MAC", True), patch.object(cloud, "WINDOWS", False), \
                patch.object(cloud, "sandbox_exec", return_value=False), \
                patch.object(subprocess, "Popen", side_effect=AssertionError("launched")):
            with self.assertRaises(cloud.Invalid):
                cloud.run(self.root / "claude", list(ACTIVE), self.root, time.monotonic() + 5,
                          profile=self.root / ".claude")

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

    def test_search_path_keeps_each_repeated_entry_once(self):
        entries = (self.root / "bin", self.root)
        with patch.dict(os.environ, PATH=os.pathsep.join(map(str, entries * 16))):
            loaded = runpy.run_path(cloud.__file__)
        self.assertEqual(len(loaded["SEARCH"]), 2)
        self.assertEqual(loaded["SEARCH"], entries)

    def test_search_path_ignores_double_slash_entries(self):
        with patch.dict(os.environ, PATH=os.pathsep.join(["//evil/share", str(self.root)])):
            loaded = runpy.run_path(cloud.__file__)
        self.assertEqual(loaded["SEARCH"], (self.root,))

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

    def test_timed_out_posix_run_signals_process_group_once(self):
        class FakeChild:
            pid = 42
            returncode = None
            stdout = Mock()

            def wait(self, timeout=None):
                return 0

        task = Mock()
        task.result.side_effect = FutureTimeout()
        with patch.object(cloud, "MAC", False), patch.object(cloud, "WINDOWS", False), \
                patch.object(cloud, "background", return_value=task), \
                patch.object(subprocess, "Popen", return_value=FakeChild()), \
                patch.object(os, "killpg", create=True) as killpg, \
                patch.object(cloud.signal, "SIGKILL", 9, create=True):
            for _ in range(4):
                with self.assertRaises(FutureTimeout):
                    cloud.run(self.root / "codex", ["--version"], self.root,
                              time.monotonic() + 5)
        self.assertEqual(killpg.call_count, 4)

    def test_executable_rejects_symlinks_that_resolve_to_network_paths(self):
        path = self.root / "codex"
        path.write_bytes(b"never execute")
        path.chmod(0o700)
        for target in (Path("//evil/share/codex"), Path(r"\\evil\share\codex")):
            with patch.object(cloud, "SEARCH", (self.root,)), \
                    patch.object(cloud, "WINDOWS", False), \
                    patch.object(Path, "resolve", return_value=target):
                cloud.executable_in.cache_clear()
                self.assertIsNone(cloud.executable("codex"))


    def test_stdout_closing_before_flush_reports_the_interrupted_write(self):
        stdout = Mock()
        stdout.flush.side_effect = ValueError("I/O operation on closed file")
        stdout.fileno.side_effect = ValueError("I/O operation on closed file")
        with patch.object(sys, "stdout", stdout):
            with self.assertRaisesRegex(SystemExit, "open stdout"):
                cloud.write_report({})


if __name__ == "__main__":
    unittest.main()
