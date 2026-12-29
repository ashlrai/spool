"""Inventory-only probes against fake local CLIs and documented response shapes."""

from concurrent.futures import TimeoutError as FutureTimeout
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import ntpath
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import integrations as scan


PRIVATE = "PRIVATE_METADATA"
DEFAULT_PATH = os.pathsep.join(
    entry for entry in os.defpath.split(os.pathsep) if os.path.isabs(entry)
)
ROOT = Path(__file__).resolve().parent
SOURCES = {
    "codex_apps",
    "codex_mcp",
    "codex_plugins",
    "claude_plugins",
    "python_sdks",
    "node_sdks",
}
APP = dict(id=PRIVATE, runtimeName="Google Drive", enabled=True, callable=False, path=PRIVATE)
SERVER = dict(
    name="slack",
    authStatus="oAuth",
    runtimeStatus="connected",
    httpUrl=PRIVATE,
    tools={PRIVATE: {"description": PRIVATE}},
    toolsError=None,
)
CODEX_PLUGIN = dict(
    name="figma",
    pluginId="figma@" + PRIVATE,
    installed=True,
    enabled=False,
    version=PRIVATE,
    marketplaceName=PRIVATE,
    marketplaceSource={"value": PRIVATE},
)


def wire(*messages):
    messages = [
        {"id": 1, "result": {"userAgent": PRIVATE}},
        {"method": "status", "params": {"message": PRIVATE}},
        *messages,
    ]
    body = b"".join(json.dumps(frame).encode() + b"\n" for frame in messages)
    return SimpleNamespace(stdin=io.BytesIO(), stdout=io.BytesIO(body))


def response(index, **result):
    return {"id": index, "result": result}


def page(index, *data, cursor=None):
    return response(index, data=list(data), nextCursor=cursor)


class Integrations(unittest.TestCase):
    def test_public_aliases_resolve_to_fixed_unique_peer_labels(self):
        names = set(scan.LABELS)
        self.assertEqual(len(names), len(scan.LABELS))
        self.assertLessEqual(len(names), scan.MAX_ITEMS)
        self.assertLessEqual(set(scan.ALIASES.values()), names)
        for key in names:
            self.assertRegex(key, r"^[a-z0-9_-]{1,128}$")
        for alias, expected in [
            ("Locus", "locus"),
            ("phantom_secrets_mcp", "phantom-secrets"),
            ("Ashlr Lexicon", "lexicon"),
            ("Frontend Design", "frontend-design"),
        ]:
            self.assertEqual(scan.label(alias), expected)

    def safe(self, result):
        self.assertNotIn(PRIVATE, json.dumps(result))
        for src in result.values():
            self.assertEqual(set(src), {"state", "items", "other"})
            self.assertLessEqual(len(src["items"]), 128)
            for entry in src["items"]:
                self.assertEqual(
                    set(entry), {"id", "enabled", "reachable", "callable", "tools", "auth"}
                )
                self.assertRegex(entry["id"], r"^[a-z0-9_-]{1,128}$")
                self.assertIn(entry["auth"], ("signed_in", "signed_out", "unknown"))
                for field in ["enabled", "reachable", "callable"]:
                    self.assertTrue(entry[field] is None or type(entry[field]) is bool)

    def test_offline_never_starts_a_process_even_with_executables(self):
        with (
            patch("integrations.executable", return_value="/bin/foo"),
            patch("integrations.subprocess.Popen", side_effect=AssertionError) as spawn,
        ):
            result = scan.inventory(False)
        self.assertFalse(result["refresh"])
        self.assertEqual(result["version"], 1)
        self.assertEqual(set(result["sources"]), SOURCES)
        self.safe(result["sources"])
        for name in SOURCES:
            if not name.endswith("_sdks"):
                self.assertEqual(result["sources"][name], scan.source("offline"))
        spawn.assert_not_called()

    def test_missing_tools_are_distinct_from_offline_or_empty(self):
        with patch("integrations.executable", return_value=None):
            result = scan.inventory(True)
        for name in SOURCES - {"python_sdks"}:
            self.assertEqual(result["sources"][name], scan.source("missing"))
        self.assertTrue(result["refresh"])

    def test_cli_lookup_failure_preserves_other_inventory_sources(self):
        def lookup(name, path=None):
            if name == "codex":
                raise OSError(PRIVATE)
            return None

        with (
            patch("integrations.executable", side_effect=lookup),
            patch("integrations.python_sdks", return_value=scan.sdks(["openai"])),
        ):
            result = scan.inventory(True)
        self.assertNotIn(PRIVATE, json.dumps(result))
        for key in ("codex_apps", "codex_plugins", "codex_mcp"):
            self.assertEqual(result["sources"][key], scan.source("failed"))
        self.assertEqual(result["sources"]["claude_plugins"], scan.source("missing"))
        self.assertEqual(result["sources"]["node_sdks"], scan.source("missing"))
        self.assertEqual(result["sources"]["python_sdks"], scan.sdks(["openai"]))

    def test_sdk_presence_never_imports_a_package_or_reads_project_metadata(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "openai-1.2.3.dist-info").mkdir()
            (root / "openai_agents-1.dist-info").mkdir()
            (root / "anthropic-0.8.dist-info").mkdir()
            (root / "custom-1.dist-info").mkdir()
            (root / "google_genai-0.dist-info").mkdir()
            (root / "openai.py").write_text("raise AssertionError()")
            (root / "secret.pth").write_text("import openai")
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("builtins.open", side_effect=AssertionError),
            ):
                self.assertEqual(
                    scan.python_sdks(),
                    scan.sdks(["openai", "openai-agents", "anthropic", "gemini"]),
                )
            binary = root / "bin" / "node"
            modules = root / "lib" / "node_modules"
            for package in (
                "@openai/codex-sdk",
                "@anthropic-ai/claude-agent-sdk",
                "@modelcontextprotocol/sdk",
                PRIVATE,
            ):
                directory = modules / package
                directory.mkdir(parents=True)
                (directory / "package.json").write_text(PRIVATE)
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", False),
                patch("builtins.open", side_effect=AssertionError),
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(["codex", "claude-agent", "mcp"]))

    @unittest.skipIf(os.name == "nt", "symlink creation needs extra privilege")
    def test_sdk_markers_never_follow_symlinks_outside_the_installation(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            scanned = root / "site-packages"
            outside = root / "outside"
            scanned.mkdir()
            outside.mkdir()
            (scanned / "openai-1.2.3.dist-info").symlink_to(
                outside, target_is_directory=True
            )
            with (
                patch("integrations.sysconfig.get_path", return_value=str(scanned)),
                patch("integrations.site.getusersitepackages", return_value=str(scanned)),
                patch("integrations.site.getsitepackages", return_value=[]),
            ):
                python_result = scan.python_sdks()

            binary = root / "bin" / "node"
            package = root / "lib" / "node_modules" / "openai"
            target = root / "outside-file"
            package.mkdir(parents=True)
            target.write_text(PRIVATE)
            (package / "package.json").symlink_to(target)
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", False),
            ):
                node_result = scan.node_sdks()

        self.assertEqual(python_result, scan.sdks(()))
        self.assertEqual(node_result, scan.sdks(()))

    @unittest.skipIf(os.name == "nt", "symlink creation needs extra privilege")
    def test_python_sdks_never_follow_symlinked_site_directories(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            outside = root / "outside"
            (outside / "openai-1.2.3.dist-info").mkdir(parents=True)
            linked = root / "site-packages"
            linked.symlink_to(outside, target_is_directory=True)
            for candidate in (
                str(linked),
                str(linked) + os.sep,
                os.path.join(str(linked), "."),
            ):
                with (
                    patch("integrations.sysconfig.get_path", return_value=candidate),
                    patch("integrations.site.getusersitepackages", return_value=candidate),
                    patch("integrations.site.getsitepackages", return_value=[candidate]),
                ):
                    self.assertEqual(scan.python_sdks(), scan.sdks(()))

    def test_unreadable_python_site_directories_are_failed_not_empty(self):
        real_scandir = os.scandir
        with tempfile.TemporaryDirectory() as temp:

            def refuse_site_entries(path):
                if os.fspath(path) == temp:
                    raise PermissionError(PRIVATE)
                return real_scandir(path)

            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.os.scandir", side_effect=refuse_site_entries),
            ):
                result = scan.inventory(False)
        self.assertNotIn(PRIVATE, json.dumps(result))
        self.assertEqual(result["sources"]["python_sdks"], scan.source("failed"))

    def test_python_sdks_reject_windows_junction_markers(self):
        with tempfile.TemporaryDirectory() as temp:
            marker = SimpleNamespace(
                name="openai-1.dist-info",
                path=os.path.join(temp, "openai-1.dist-info"),
                is_dir=lambda **kwargs: True,
            )
            junction = SimpleNamespace(
                st_mode=scan.stat.S_IFDIR,
                st_file_attributes=scan.stat.FILE_ATTRIBUTE_REPARSE_POINT,
            )
            with (
                patch("integrations.WINDOWS", True),
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.os.scandir") as entries,
                patch(
                    "integrations.os.stat",
                    side_effect=lambda path, **kwargs: junction if os.fspath(path) == marker.path
                    else SimpleNamespace(st_mode=scan.stat.S_IFDIR),
                ) as check,
            ):
                entries.return_value.__iter__.return_value = iter([marker])
                self.assertEqual(scan.python_sdks(), scan.sdks(()))
            self.assertEqual(check.call_count, 2)
            self.assertEqual(check.call_args.args, (marker.path,))
            self.assertEqual(check.call_args.kwargs, {"follow_symlinks": False})

    def test_python_sdks_check_windows_entry_types_once(self):
        with tempfile.TemporaryDirectory() as temp:
            checked = []

            def is_dir(**kwargs):
                checked.append(1)
                return True

            marker = SimpleNamespace(
                name="openai-1.dist-info",
                path=os.path.join(temp, "openai-1.dist-info"),
                is_dir=is_dir,
            )
            directory = SimpleNamespace(st_mode=scan.stat.S_IFDIR)
            with (
                patch("integrations.WINDOWS", True),
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.os.scandir") as entries,
                patch("integrations.os.stat", return_value=directory),
            ):
                entries.return_value.__iter__.return_value = iter([marker])
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))
            self.assertEqual(checked, [])

    def test_python_sdks_reject_windows_junction_roots(self):
        with tempfile.TemporaryDirectory() as temp:
            junction = SimpleNamespace(
                st_mode=scan.stat.S_IFDIR,
                st_file_attributes=scan.stat.FILE_ATTRIBUTE_REPARSE_POINT,
            )
            with (
                patch("integrations.WINDOWS", True),
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.os.stat", return_value=junction),
                patch("integrations.os.scandir") as entries,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(()))
                entries.assert_not_called()

    def test_python_sdks_reject_windows_site_roots_without_a_drive(self):
        def legacy_isabs(entry):
            return ntpath.splitdrive(entry)[1].replace("\\", "/").startswith("/")

        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.os", SimpleNamespace(path=ntpath)),
            patch.object(ntpath, "isabs", side_effect=legacy_isabs),
            patch("integrations.sysconfig.get_path", return_value="/site"),
            patch("integrations.site.getusersitepackages", return_value=None),
            patch("integrations.site.getsitepackages", return_value=[]),
            patch("integrations.real_directory", return_value=False) as check,
        ):
            self.assertEqual(scan.python_sdks(), scan.sdks(()))
        check.assert_not_called()

    def test_python_sdks_recover_when_site_enumeration_disappears(self):
        for error in (FileNotFoundError, NotADirectoryError):
            with (
                patch("integrations.sysconfig.get_path", return_value=os.path.abspath("site")),
                patch("integrations.site.getusersitepackages", return_value=None),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.WINDOWS", False),
                patch("integrations.os.path.islink", return_value=False),
                patch("integrations.os.scandir") as entries,
            ):
                entries.return_value.__enter__.return_value = entries.return_value
                entries.return_value.__iter__.side_effect = error(PRIVATE)
                self.assertEqual(scan.python_sdks(), scan.sdks(()))

    def test_python_sdks_with_no_global_site_locations(self):
        with tempfile.TemporaryDirectory() as temp:
            (Path(temp) / "openai-1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=None),
                patch("integrations.site.getsitepackages", return_value=None),
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))

    def test_isolated_python_sdks_ignore_an_inherited_user_base(self):
        with tempfile.TemporaryDirectory() as temp:
            home = os.path.join(temp, "home")
            settings = {
                "HOME": home,
                "APPDATA": home,
                "PYTHONUSERBASE": os.path.join(temp, "outside"),
            }
            with (
                patch.dict(os.environ, settings),
                patch("integrations.site.USER_BASE", None),
                patch("integrations.site.USER_SITE", None),
                patch("integrations.sysconfig.get_path", return_value=None),
                patch("integrations.site.getsitepackages", return_value=[]),
            ):
                planted = Path(scan.site.getusersitepackages())
                (planted / "openai-1.dist-info").mkdir(parents=True)
                # Both paths stay cached, as site initialization without -S leaves them.
                with patch("integrations.sys.flags", SimpleNamespace(ignore_environment=1)):
                    self.assertEqual(scan.python_sdks(), scan.sdks(()))

    def test_python_sdks_include_secondary_standard_locations(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            primary = root / "primary"
            secondary = root / "secondary"
            user = root / "user"
            for directory in (primary, secondary, user):
                directory.mkdir()
            (primary / "anthropic-1.dist-info").mkdir()
            (secondary / "openai-1.dist-info").mkdir()
            (user / "mcp-1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=str(primary)),
                patch("integrations.site.getusersitepackages", return_value=str(user)),
                patch(
                    "integrations.site.getsitepackages",
                    return_value=[str(primary), str(secondary)],
                ),
            ):
                self.assertEqual(
                    scan.python_sdks(), scan.sdks(["anthropic", "openai", "mcp"])
                )

    def test_python_sdks_scan_each_location_once(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "anthropic-0.8.dist-info").mkdir()
            (root / "mcp-1.0.dist-info").mkdir()
            (root / "openai-custom-1.dist-info").mkdir()
            (root / "ollama-1.dist-info").write_text(PRIVATE)
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.os.scandir", wraps=os.scandir) as scandir,
                patch("integrations.os.stat", wraps=os.stat) as stat,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["anthropic", "mcp"]))
            self.assertEqual(scandir.call_count, 1)
            self.assertEqual(stat.call_count, 0)

    def test_python_sdks_deduplicate_site_paths_with_trailing_separators(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "anthropic-0.8.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp + os.sep),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[temp, temp + os.sep]),
                patch("integrations.os.scandir", wraps=os.scandir) as scandir,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["anthropic"]))
            self.assertEqual(scandir.call_count, 1)

    @unittest.skipIf(os.name == "nt", "symlink creation needs extra privilege")
    def test_python_sdks_preserve_symlink_parent_components_in_site_paths(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            target = root / "real" / "nested"
            target.mkdir(parents=True)
            site_dir = root / "real" / ".local" / "site-packages"
            (site_dir / "anthropic-0.8.dist-info").mkdir(parents=True)
            link = root / "link"
            link.symlink_to(target, target_is_directory=True)
            candidate = os.path.join(str(link), "..", ".local", "site-packages")
            with (
                patch("integrations.sysconfig.get_path", return_value=candidate + os.sep),
                patch("integrations.site.getusersitepackages", return_value=candidate),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.os.scandir", wraps=os.scandir) as scandir,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["anthropic"]))
            self.assertEqual(scandir.call_count, 1)

    @unittest.skipIf(os.name == "nt", "symlink creation needs extra privilege")
    def test_python_sdks_scan_a_folder_behind_a_linked_parent_once(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            site_dir = root / "lib" / "site-packages"
            (site_dir / "anthropic-0.8.dist-info").mkdir(parents=True)
            (root / "lib64").symlink_to(root / "lib", target_is_directory=True)
            with (
                patch("integrations.sysconfig.get_path", return_value=str(site_dir)),
                patch("integrations.site.getusersitepackages", return_value=None),
                patch(
                    "integrations.site.getsitepackages",
                    return_value=[str(root / "lib64" / "site-packages")],
                ),
                patch("integrations.os.scandir", wraps=os.scandir) as scandir,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["anthropic"]))
            self.assertEqual(scandir.call_count, 1)

    def test_python_sdks_stop_checking_a_package_once_found(self):
        checked = []

        def is_dir(**kwargs):
            checked.append(1)
            return True

        rows = [
            SimpleNamespace(name=f"openai-{i}.dist-info", is_dir=is_dir) for i in range(32)
        ]
        with (
            patch("integrations.WINDOWS", False),
            patch("integrations.sysconfig.get_path", return_value=os.path.abspath("site")),
            patch("integrations.site.getusersitepackages", return_value=None),
            patch("integrations.site.getsitepackages", return_value=[]),
            patch("integrations.os.path.islink", return_value=False),
            patch("integrations.os.scandir") as entries,
        ):
            entries.return_value.__iter__.return_value = iter(rows)
            self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))
        self.assertEqual(len(checked), 1)

    def test_python_sdks_parse_repeated_installation_markers_once(self):
        with tempfile.TemporaryDirectory() as temp:
            roots = [Path(temp) / str(i) for i in range(32)]
            for root in roots:
                (root / "openai-1.dist-info").mkdir(parents=True)
            with (
                patch("integrations.sysconfig.get_path", return_value=str(roots[0])),
                patch("integrations.site.getusersitepackages", return_value=None),
                patch("integrations.site.getsitepackages", return_value=list(map(str, roots))),
                patch("integrations.re.sub", wraps=scan.re.sub) as substitute,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))
            self.assertEqual(substitute.call_count, 1)

    def test_python_sdks_stop_parsing_siblings_once_their_sdk_is_found(self):
        names = ["mcp-1", *(f"mcp_server_{i}-1" for i in range(32)), "openai-1"]
        rows = [
            SimpleNamespace(name=name + ".dist-info", is_dir=lambda **kwargs: True)
            for name in names
        ]
        with (
            patch("integrations.WINDOWS", False),
            patch("integrations.sysconfig.get_path", return_value=os.path.abspath("site")),
            patch("integrations.site.getusersitepackages", return_value=None),
            patch("integrations.site.getsitepackages", return_value=[]),
            patch("integrations.os.path.islink", return_value=False),
            patch("integrations.os.scandir") as entries,
            patch("integrations.re.sub", wraps=scan.re.sub) as substitute,
        ):
            entries.return_value.__iter__.return_value = iter(rows)
            self.assertEqual(scan.python_sdks(), scan.sdks(["mcp", "openai"]))
        self.assertEqual(substitute.call_count, 2)

    def test_python_sdks_never_parse_siblings_listed_before_their_sdk(self):
        names = [
            f"{first}_tool_{i}-1"
            for first in ("anthropic", "mcp", "ollama", "openai")
            for i in range(16)
        ]
        names += ["mcp-1", "openai-agents-1", "xai.sdk-1"]
        rows = [
            SimpleNamespace(name=name + ".dist-info", is_dir=lambda **kwargs: True)
            for name in names
        ]
        with (
            patch("integrations.WINDOWS", False),
            patch("integrations.sysconfig.get_path", return_value=os.path.abspath("site")),
            patch("integrations.site.getusersitepackages", return_value=None),
            patch("integrations.site.getsitepackages", return_value=[]),
            patch("integrations.os.path.islink", return_value=False),
            patch("integrations.os.scandir") as entries,
            patch("integrations.re.sub", wraps=scan.re.sub) as substitute,
        ):
            entries.return_value.__iter__.return_value = iter(rows)
            self.assertEqual(scan.python_sdks(), scan.sdks(["mcp", "openai-agents", "xai"]))
        self.assertEqual(substitute.call_count, 3)

    def test_python_sdks_match_mixed_case_dist_info_names(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "OpenAI-1.2.3.dist-info").mkdir()
            (root / "Google_GenAI-0.1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai", "gemini"]))

    def test_python_sdks_match_hyphenated_dist_info_names(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "openai-agents-0.1.0.dist-info").mkdir()
            (root / "google-genai-1.0.0.dist-info").mkdir()
            (root / "claude-agent-sdk-0.2.dist-info").mkdir()
            (root / "xai-sdk-0.3.dist-info").mkdir()
            (root / "openai-custom-1.0.0.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
            ):
                self.assertEqual(
                    scan.python_sdks(),
                    scan.sdks(["openai-agents", "gemini", "claude-agent", "xai"]),
                )

    def test_python_sdks_match_dotted_dist_info_names(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "google.genai-1.dist-info").mkdir()
            (root / "claude.agent.sdk-1.dist-info").mkdir()
            (root / "openai.custom-1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["gemini", "claude-agent"]))

    def test_python_sdks_match_repeated_distribution_separators(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "google__genai-1.dist-info").mkdir()
            (root / "claude.-agent__sdk-1.dist-info").mkdir()
            (root / "openai__custom-1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["gemini", "claude-agent"]))

    def test_python_sdks_match_versions_with_hyphens(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "openai-1.0-rc1.dist-info").mkdir()
            (root / "google-genai-1.0-rc1.dist-info").mkdir()
            (root / "openai-custom-1.0-rc1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai", "gemini"]))

    def test_python_sdks_do_not_call_normcase_for_every_site_entry(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "openai-1.2.3.dist-info").mkdir()
            for i in range(63):
                (root / f"pkg_{i}").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.os.path.normcase", wraps=os.path.normcase) as normcase,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))
            self.assertEqual(normcase.call_count, 0)

    def test_python_sdks_skip_full_normalization_for_unrelated_entries(self):
        normalized = []

        class Name(str):
            def lower(self):
                normalized.append(self)
                return super().lower()

        marker = SimpleNamespace(
            name=Name("OpenAI-1.dist-info"),
            is_dir=lambda **kwargs: True,
        )
        rows = [SimpleNamespace(name=Name("x" * 4096)) for _ in range(32)]
        rows.append(marker)
        with (
            patch("integrations.WINDOWS", False),
            patch("integrations.sysconfig.get_path", return_value=os.path.abspath("site")),
            patch("integrations.site.getusersitepackages", return_value=None),
            patch("integrations.site.getsitepackages", return_value=[]),
            patch("integrations.os.path.islink", return_value=False),
            patch("integrations.os.scandir") as entries,
        ):
            entries.return_value.__iter__.return_value = iter(rows)
            self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))
        self.assertEqual(normalized, [marker.name])

    def test_python_sdks_skip_regex_for_unrelated_distributions(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "openai-1.dist-info").mkdir()
            for i in range(63):
                (root / f"unrelated_{i}-1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.re.sub", wraps=scan.re.sub) as substitute,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))
            self.assertEqual(substitute.call_count, 1)

    def test_python_sdks_skip_regex_for_packages_sharing_a_first_word(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "google_genai-1.dist-info").mkdir()
            for i in range(64):
                (root / f"google_cloud_{i}-1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.re.sub", wraps=scan.re.sub) as substitute,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["gemini"]))
            self.assertEqual(substitute.call_count, 1)

    def test_python_sdks_search_shared_prefixes_once_per_entry(self):
        searches = []

        class Lower(str):
            def __contains__(self, needle):
                searches.append(needle)
                return super().__contains__(needle)

        class Name(str):
            def lower(self):
                return Lower(super().lower())

        rows = [
            SimpleNamespace(
                name=Name(f"google-claude-agent-cloud-{i}.dist-info"),
                is_dir=lambda **kwargs: True,
            )
            for i in range(32)
        ]
        with (
            patch("integrations.WINDOWS", False),
            patch("integrations.sysconfig.get_path", return_value=os.path.abspath("site")),
            patch("integrations.site.getusersitepackages", return_value=None),
            patch("integrations.site.getsitepackages", return_value=[]),
            patch("integrations.os.path.islink", return_value=False),
            patch("integrations.os.scandir") as entries,
        ):
            entries.return_value.__iter__.return_value = iter(rows)
            self.assertEqual(scan.python_sdks(), scan.sdks(()))
        self.assertEqual(searches, ["genai"] * 32)

    def test_python_sdks_copy_only_prefixes_for_unrelated_distributions(self):
        copied = []

        class Name(str):
            def __getitem__(self, key):
                value = super().__getitem__(key)
                return Name(value) if isinstance(key, slice) else value

            def lower(self):
                copied.append(len(self))
                return super().lower()

        marker = SimpleNamespace(
            name=Name("OpenAI-1.dist-info"),
            is_dir=lambda **kwargs: True,
        )
        rows = [
            SimpleNamespace(name=Name("z" * 4096 + "-1.dist-info"))
            for _ in range(32)
        ]
        rows.append(marker)
        with (
            patch("integrations.WINDOWS", False),
            patch("integrations.sysconfig.get_path", return_value=os.path.abspath("site")),
            patch("integrations.site.getusersitepackages", return_value=None),
            patch("integrations.site.getsitepackages", return_value=[]),
            patch("integrations.os.path.islink", return_value=False),
            patch("integrations.os.scandir") as entries,
        ):
            entries.return_value.__iter__.return_value = iter(rows)
            self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))
        self.assertEqual(sum(copied), 33 * 10 + 33 * 9 + len(marker.name))

    def test_codex_refresh_uses_only_installed_and_status_methods(self):
        child = wire(
            response(2, apps=[APP, dict(APP, runtimeName=PRIVATE)]),
            response(3, marketplaces=[{"name": PRIVATE, "plugins": [CODEX_PLUGIN]}]),
            page(4, SERVER, cursor=PRIVATE),
            page(
                5,
                dict(
                    SERVER,
                    name="github",
                    authStatus="notLoggedIn",
                    runtimeStatus="failed",
                    toolsError=PRIVATE,
                ),
                dict(SERVER, name=PRIVATE),
            ),
        )
        found = {}
        scan.server(child, found)
        self.safe(found)
        self.assertEqual(
            found["codex_apps"],
            {
                "state": "ok",
                "items": [scan.item("google-drive", enabled=True, callable=False)],
                "other": 1,
            },
        )
        self.assertEqual(
            found["codex_mcp"],
            {
                "state": "ok",
                "items": [
                    scan.item("github", reachable=False, auth="signed_out"),
                    scan.item("slack", reachable=True, tools=1),
                ],
                "other": 1,
            },
        )
        requests = list(map(json.loads, child.stdin.getvalue().splitlines()))
        self.assertEqual(
            [r["method"] for r in requests],
            [
                "initialize",
                "initialized",
                "app/installed",
                "plugin/installed",
                "mcpServerStatus/list",
                "mcpServerStatus/list",
            ],
        )
        self.assertEqual(set(requests[0]["params"]), {"clientInfo"})
        self.assertEqual(requests[2]["params"], {"forceRefresh": False})
        self.assertEqual(requests[3]["params"], {})
        self.assertEqual(requests[4]["params"], {"detail": "toolsAndAuthOnly", "limit": 160})
        self.assertEqual(requests[5]["params"], dict(requests[4]["params"], cursor=PRIVATE))

    def test_installed_apps_request_does_not_force_a_refresh(self):
        child = wire(
            response(2, apps=[]),
            response(3, marketplaces=[]),
            page(4),
        )
        found = {}
        scan.server(child, found)
        requests = list(map(json.loads, child.stdin.getvalue().splitlines()))
        self.assertEqual(requests[2]["params"], {"forceRefresh": False})

    def test_oversized_labels_skip_ascii_inspection(self):
        inspected = []

        class Name(str):
            def isascii(self):
                inspected.append(len(self))
                return super().isascii()

        for _ in range(32):
            self.assertIsNone(scan.label(Name("x" * 4096)))
        self.assertEqual(sum(inspected), 0)
        self.assertEqual(scan.label(Name("GitHub")), "github")
        self.assertIsNone(scan.label(Name("gıthub")))
        self.assertEqual(inspected, [6, 6])

    def test_unknown_and_ambiguous_labels_stay_anonymous(self):
        for name in (
            "Slack Personal",
            "canva.example",
            "figma@" + PRIVATE,
            "posthog-" + PRIVATE,
            "gıthub",
            "gh",
            "drive",
            "slack\n",
            "https://github.com",
            PRIVATE,
            None,
        ):
            self.assertIsNone(scan.label(name))
        for name, key in [
            ("Google_Drive", "google-drive"),
            ("GitHub", "github"),
            ("GMAIL", "gmail"),
            ("Google Calendar", "google-calendar"),
            ("PostHog", "posthog"),
            ("Vercel", "vercel"),
            ("codex_apps", "codex-apps"),
        ]:
            self.assertEqual(scan.label(name), key)
        with self.assertRaises(ValueError):
            scan.app(dict(APP, id="github", enabled=1))
        result = scan.collect(
            [APP, dict(APP, id="github"), dict(APP, runtimeName="gdrive", callable=True)], scan.app
        )
        self.assertEqual(result["other"], 1)
        self.assertEqual(result["items"], [scan.item("google-drive", enabled=True)])

    def test_identical_records_skip_field_merge_passes(self):
        passes = []

        class Record(dict):
            def items(self):
                passes.append(1)
                return super().items()

        known = {}
        expected = scan.item("github", enabled=True, callable=False)
        self.assertEqual(scan.merge(known, dict(expected)), 0)
        for _ in range(32):
            self.assertEqual(scan.merge(known, Record(expected)), 0)
        self.assertEqual(passes, [])
        self.assertEqual(known, {"github": expected})
        self.assertEqual(
            scan.merge(known, Record(scan.item("github", enabled=False, callable=False))), 0
        )
        self.assertEqual(passes, [1])
        self.assertEqual(known, {"github": scan.item("github", callable=False)})

    def test_rows_without_evidence_do_not_erase_confirmed_fields(self):
        known = {"slack": scan.item("slack", tools=1)}
        self.assertEqual(scan.merge(known, scan.item("slack")), 0)
        self.assertEqual(known, {"slack": scan.item("slack", tools=1)})

    def test_evidence_after_a_sparse_row_is_kept_until_a_real_conflict(self):
        known = {}
        self.assertEqual(scan.merge(known, scan.item("slack")), 0)
        self.assertEqual(scan.merge(known, scan.item("slack", tools=1)), 0)
        self.assertEqual(known, {"slack": scan.item("slack", tools=1)})
        for row in (
            scan.item("slack", tools=2),
            scan.item("slack"),
            scan.item("slack", tools=1),
        ):
            self.assertEqual(scan.merge(known, row), 0)
            self.assertEqual(known, {"slack": scan.item("slack")})

    def test_neutral_records_skip_field_merge_passes(self):
        passes = []

        class Record(dict):
            def items(self):
                passes.append(1)
                return super().items()

        known = {}
        self.assertEqual(scan.merge(known, scan.item("github", enabled=True)), 0)
        conflict = Record(scan.item("github", enabled=False))
        self.assertEqual(scan.merge(known, conflict), 0)
        self.assertEqual(passes, [1])
        for _ in range(32):
            row = Record(scan.item("github", enabled=True))
            self.assertEqual(scan.merge(known, row), 0)
        self.assertEqual(passes, [1])
        self.assertEqual(known, {"github": scan.item("github")})

    def test_conflicting_records_do_not_allocate_temporary_sets(self):
        known = {"github": scan.item(
            "github", enabled=True, reachable=True, callable=False, auth="signed_in", tools=2
        )}
        conflict = scan.item(
            "github", enabled=False, reachable=False, callable=True, auth="signed_out", tools=3
        )
        with patch("integrations.set", wraps=set, create=True) as allocate:
            for _ in range(32):
                self.assertEqual(scan.merge(known, conflict), 0)
        self.assertEqual(allocate.call_count, 0)
        self.assertEqual(known, {"github": scan.item("github")})

    def test_conflicting_records_are_copied_once(self):
        copies = []

        class Counted(scan.Conflict):
            def __init__(self, *args):
                copies.append(1)
                super().__init__(*args)

        first = scan.item("github", enabled=True, callable=False)
        known = {"github": first}
        with patch("integrations.Conflict", Counted):
            for _ in range(32):
                row = scan.item("github", enabled=False, callable=False)
                self.assertEqual(scan.merge(known, row), 0)
        self.assertEqual(len(copies), 1)
        self.assertEqual(known, {"github": scan.item("github", callable=False)})
        self.assertEqual(first, scan.item("github", enabled=True, callable=False))

    def test_conflicting_records_do_not_allocate_neutral_comparison_items(self):
        known = {"github": scan.item("github", enabled=True)}
        rows = [scan.item("github", enabled=False) for _ in range(32)]
        with patch("integrations.item", wraps=scan.item) as build:
            for row in rows:
                self.assertEqual(scan.merge(known, row), 0)
        self.assertEqual(build.call_count, 0)
        self.assertEqual(known, {"github": scan.item("github")})

    def test_collect_stops_at_the_first_excess_label(self):
        rows = [{"name": name} for name in ("github", "slack", "canva")]
        with (
            patch("integrations.MAX_ITEMS", 1),
            patch("integrations.plugin", wraps=scan.plugin) as project,
        ):
            with self.assertRaises(ValueError):
                scan.collect(rows, lambda row: project(row["name"], {"enabled": True}))
        self.assertEqual(project.call_count, 2)

    def test_apps_resolve_matching_labels_once_per_row(self):
        rows = [dict(APP, id="github", runtimeName="github") for _ in range(32)]
        with patch("integrations.label", wraps=scan.label) as resolve:
            result = scan.collect(rows, scan.app)
        self.assertEqual(result["items"], [scan.item("github", enabled=True, callable=False)])
        self.assertEqual(resolve.call_count, len(rows))

    def test_unknown_apps_with_invalid_fields_do_not_discard_the_catalog(self):
        rows = [
            APP,
            dict(APP, id=PRIVATE, runtimeName=PRIVATE, enabled="yes", callable=1),
        ]
        result = scan.collect(rows, scan.app)
        self.assertEqual(result["other"], 1)
        self.assertEqual(
            result["items"], [scan.item("google-drive", enabled=True, callable=False)]
        )

    def test_unknown_rows_do_not_allocate_placeholder_items(self):
        apps = [dict(APP, id=PRIVATE, runtimeName=PRIVATE) for _ in range(32)]
        servers = [dict(SERVER, name=PRIVATE) for _ in range(32)]
        plugins = [dict(id=PRIVATE + "@market", enabled=True) for _ in range(32)]
        with patch("integrations.item", wraps=scan.item) as build:
            self.assertEqual(scan.collect(apps, scan.app), {"state": "ok", "items": [], "other": 32})
            self.assertEqual(
                scan.collect(servers, scan.mcp), {"state": "ok", "items": [], "other": 32}
            )
            self.assertEqual(
                scan.claude_plugins(json.dumps(plugins).encode()),
                {"state": "ok", "items": [], "other": 32},
            )
        self.assertEqual(build.call_count, 0)

    def test_canonical_labels_do_not_scan_every_row_with_a_regex(self):
        rows = [dict(SERVER, name="slack") for _ in range(32)]
        with patch("integrations.re.sub", wraps=scan.re.sub) as substitute:
            for row in rows:
                scan.mcp(row)
        self.assertEqual(substitute.call_count, 0)

    def test_noncanonical_labels_are_normalized_in_one_pass(self):
        lowered, translated = [], []

        class Name(str):
            def lower(self):
                lowered.append(self)
                return super().lower()

            def translate(self, table):
                translated.append(self)
                return super().translate(table)

        names = [Name("GitHub"), Name("Google Drive")] * 16
        self.assertEqual(
            [scan.label(name) for name in names],
            ["github", "google-drive"] * 16,
        )
        self.assertEqual(lowered, [])
        self.assertEqual(translated, names)

    def test_non_canonical_labels_do_not_scan_every_row_with_a_regex(self):
        names = ["Google Drive", "phantom_secrets_mcp", "GitHub", PRIVATE] * 8
        with patch("integrations.re.sub", wraps=scan.re.sub) as substitute:
            resolved = [scan.label(name) for name in names]
        self.assertEqual(substitute.call_count, 0)
        self.assertEqual(resolved[:4], ["google-drive", "phantom-secrets", "github", None])

    def test_tool_counts_never_imply_authentication_reachability_or_callability(self):
        for auth in ("bearerToken", "unknown", "unsupported", "oAuth", PRIVATE):
            self.assertEqual(
                scan.mcp(dict(SERVER, authStatus=auth, runtimeStatus=None)),
                scan.item("slack", tools=1),
            )
        self.assertEqual(
            scan.mcp(dict(SERVER, runtimeStatus="disabled", toolsError=PRIVATE)),
            scan.item("slack", enabled=False),
        )
        self.assertEqual(
            scan.mcp(dict(SERVER, tools={})), scan.item("slack", tools=0, reachable=True)
        )

    def test_non_string_runtime_status_does_not_crash_mcp_parsing(self):
        for status in ({"state": "connected"}, ["connected"]):
            self.assertEqual(
                scan.mcp(dict(SERVER, runtimeStatus=status)),
                scan.item("slack", tools=1),
            )

    def test_unknown_mcp_rows_with_invalid_fields_do_not_discard_the_catalog(self):
        child = wire(
            response(2, apps=[]),
            response(3, marketplaces=[]),
            page(4, dict(SERVER, name=PRIVATE, tools=[]), SERVER),
        )
        found = {}
        scan.server(child, found)
        self.safe(found)
        self.assertEqual(
            found["codex_mcp"],
            {
                "state": "ok",
                "items": [scan.item("slack", reachable=True, tools=1)],
                "other": 1,
            },
        )

    def test_non_string_tool_errors_fail_mcp_rows(self):
        for error in (False, 1, {}, []):
            with self.assertRaises(ValueError):
                scan.mcp(dict(SERVER, toolsError=error))

    def test_failed_tool_lookup_does_not_discard_the_mcp_catalog(self):
        row = dict(SERVER, toolsError=PRIVATE)
        del row["tools"]
        child = wire(
            response(2, apps=[]),
            response(3, marketplaces=[]),
            page(4, row),
        )
        found = {}
        scan.server(child, found)
        self.safe(found)
        self.assertEqual(
            found["codex_mcp"],
            {"state": "ok", "items": [scan.item("slack", reachable=True)], "other": 0},
        )

    def test_mcp_repeated_cursor_bad_pages_and_failed_method_never_publish_partial_data(self):
        for frames in [
            [page(4, SERVER, cursor="same"), page(5, SERVER, cursor="same")],
            [page(4, SERVER, cursor=PRIVATE)],
            [page(4, SERVER, cursor="")],
            [response(4, data=[SERVER])],
            [page(4, *([SERVER] * 161))],
            [page(4, "slack")],
            [page(4, dict(SERVER, tools=[]))],
            [page(4, SERVER, cursor="z" * 4097)],
            [page(5, SERVER)],
            [dict(id=4, method="account/chatgptAuthTokens/refresh", params=PRIVATE)],
            [page(i + 4, SERVER, cursor=str(i)) for i in range(scan.MAX_PAGES)],
        ]:
            child, found = wire(response(2, apps=[APP]), response(3, marketplaces=[]), *frames), {}
            with self.assertRaises((ValueError, KeyError)):
                scan.server(child, found)
            self.assertEqual(list(found), ["codex_apps", "codex_plugins"])
            self.safe(found)

    def test_mcp_listing_rejects_cursors_that_are_not_visible_ascii(self):
        for cursor in ("bad cursor", "bad\ncursor", "cursor\x1b[2K", "cursor\u00e9"):
            child = wire(
                response(2, apps=[]),
                response(3, marketplaces=[]),
                page(4, SERVER, cursor=cursor),
                page(5, SERVER),
            )
            found = {}
            with self.assertRaises(ValueError):
                scan.server(child, found)
            self.assertEqual(list(found), ["codex_apps", "codex_plugins"])
            requests = list(map(json.loads, child.stdin.getvalue().splitlines()))
            self.assertEqual([r["method"] for r in requests].count("mcpServerStatus/list"), 1)

    def test_mcp_cursor_validation_does_not_iterate_every_character_in_python(self):
        steps = []

        class Cursor(str):
            def __iter__(self):
                for character in super().__iter__():
                    steps.append(1)
                    yield character

        real_decode = scan.decode

        def wrap_decode(raw):
            frame = real_decode(raw)
            result = frame.get("result")
            if isinstance(result, dict) and isinstance(result.get("nextCursor"), str):
                result["nextCursor"] = Cursor(result["nextCursor"])
            return frame

        cursor = "a" * 4096
        child = wire(
            response(2, apps=[]),
            response(3, marketplaces=[]),
            page(4, SERVER, cursor=cursor),
            page(5, SERVER),
        )
        found = {}
        with patch("integrations.decode", side_effect=wrap_decode):
            scan.server(child, found)
        self.assertEqual(steps, [])
        self.assertEqual(
            found["codex_mcp"],
            {"state": "ok", "items": [scan.item("slack", reachable=True, tools=1)], "other": 0},
        )

    def test_mcp_listing_stops_at_the_first_unusable_page(self):
        child = wire(
            response(2, apps=[APP]),
            response(3, marketplaces=[]),
            page(4, dict(SERVER, tools=[]), cursor="a"),
            page(5, SERVER, cursor="b"),
            page(6, SERVER),
        )
        found = {}
        with self.assertRaises(ValueError):
            scan.server(child, found)
        self.assertEqual(list(found), ["codex_apps", "codex_plugins"])
        requests = list(map(json.loads, child.stdin.getvalue().splitlines()))
        self.assertEqual([r["method"] for r in requests].count("mcpServerStatus/list"), 1)

    def test_mcp_listing_stops_once_distinct_labels_exceed_the_limit(self):
        child = wire(
            response(2, apps=[]),
            response(3, marketplaces=[]),
            page(4, SERVER, dict(SERVER, name="github"), cursor="next"),
            page(5, SERVER),
        )
        found = {}
        with patch("integrations.MAX_ITEMS", 1), self.assertRaises(ValueError):
            scan.server(child, found)
        self.assertEqual(list(found), ["codex_apps", "codex_plugins"])
        requests = list(map(json.loads, child.stdin.getvalue().splitlines()))
        self.assertEqual([r["method"] for r in requests].count("mcpServerStatus/list"), 1)

    def test_mcp_listing_stops_parsing_at_the_first_excess_label(self):
        child = wire(
            response(2, apps=[]),
            response(3, marketplaces=[]),
            page(4, SERVER, dict(SERVER, name="github"), dict(SERVER, name="canva")),
        )
        found = {}
        with (
            patch("integrations.MAX_ITEMS", 1),
            patch("integrations.mcp", wraps=scan.mcp) as project,
        ):
            with self.assertRaises(ValueError):
                scan.server(child, found)
        self.assertEqual(project.call_count, 2)
        self.assertNotIn("codex_mcp", found)

    def test_mcp_listing_stops_once_rows_exceed_the_limit(self):
        full = [SERVER] * 160
        pages = [page(i + 4, *full, cursor=str(i)) for i in range(8)]
        pages.append(page(12, *full))
        child = wire(response(2, apps=[APP]), response(3, marketplaces=[]), *pages)
        found = {}
        with self.assertRaises(ValueError):
            scan.server(child, found)
        self.assertEqual(list(found), ["codex_apps", "codex_plugins"])
        requests = list(map(json.loads, child.stdin.getvalue().splitlines()))
        self.assertEqual([r["method"] for r in requests].count("mcpServerStatus/list"), 7)

    def test_mcp_status_reads_a_large_catalog_in_one_call(self):
        rows = [dict(SERVER, name="n" + str(i)) for i in range(160)]
        child = wire(
            response(2, apps=[]),
            response(3, marketplaces=[]),
            page(4, *rows),
        )
        found = {}
        scan.server(child, found)
        self.safe(found)
        requests = list(map(json.loads, child.stdin.getvalue().splitlines()))
        listed = [r["method"] for r in requests].count("mcpServerStatus/list")
        self.assertEqual(listed, 1)
        self.assertEqual(len(rows) // listed, 160)
        self.assertEqual(requests[4]["params"], {"detail": "toolsAndAuthOnly", "limit": 160})
        self.assertEqual(found["codex_mcp"], {"state": "ok", "items": [], "other": 160})

    def test_mcp_rows_are_not_scanned_again_after_validation(self):
        child = wire(
            response(2, apps=[]),
            response(3, marketplaces=[]),
            page(4, SERVER),
        )
        found, passes = {}, []
        collect = scan.collect

        def count(rows, project):
            passes.append(len(rows))
            return collect(rows, project)

        with patch("integrations.collect", side_effect=count):
            scan.server(child, found)
        self.assertEqual(passes, [0, 0])
        self.assertEqual(
            found["codex_mcp"],
            {"state": "ok", "items": [scan.item("slack", reachable=True, tools=1)], "other": 0},
        )

    def test_rpc_notifications_cannot_hide_results_or_errors(self):
        for field in ("result", "error"):
            child = wire(
                {"method": "status", field: {}},
                response(2, apps=[]),
                response(3, marketplaces=[]),
                page(4),
            )
            found = {}
            with self.assertRaises(ValueError):
                scan.server(child, found)
            self.assertEqual(found, {})

    def test_many_rpc_notifications_do_not_lose_the_answer(self):
        child = wire(
            response(2, apps=[]),
            response(3, marketplaces=[]),
            *[{"method": "status", "params": {"message": PRIVATE}}] * 200,
            page(4, SERVER),
        )
        found = {}
        scan.server(child, found)
        self.safe(found)
        self.assertEqual(
            found["codex_mcp"],
            {"state": "ok", "items": [scan.item("slack", reachable=True, tools=1)], "other": 0},
        )

    def test_malformed_rpc_error_code_fails_the_probe(self):
        child = wire(dict(id=2, error=dict(code=-32601.0, message=PRIVATE)))
        found = {}
        with self.assertRaises(ValueError):
            scan.server(child, found)
        self.assertEqual(found, {})

    def test_apps_unsupported_preserves_a_working_mcp_probe(self):
        child = wire(
            dict(id=2, error=dict(code=-32601, message=PRIVATE)),
            response(3, marketplaces=[]),
            page(4, SERVER),
        )
        found = {}
        scan.server(child, found)
        self.safe(found)
        self.assertEqual(found["codex_apps"], scan.source("unsupported"))
        self.assertEqual(found["codex_mcp"]["state"], "ok")

    def test_malformed_method_result_preserves_independent_codex_probes(self):
        child = wire(
            dict(id=2, result=[]),
            response(3, marketplaces=[]),
            page(4, SERVER),
        )
        found = {}
        scan.server(child, found)
        self.safe(found)
        self.assertEqual(found["codex_apps"], scan.source("failed"))
        self.assertEqual(found["codex_plugins"]["state"], "ok")
        self.assertEqual(
            found["codex_mcp"],
            {
                "state": "ok",
                "items": [scan.item("slack", reachable=True, tools=1)],
                "other": 0,
            },
        )

    def test_missing_method_result_preserves_independent_codex_probes(self):
        child = wire(
            dict(id=2),
            response(3, marketplaces=[]),
            page(4, SERVER),
        )
        found = {}
        scan.server(child, found)
        self.safe(found)
        self.assertEqual(found["codex_apps"], scan.source("failed"))
        self.assertEqual(found["codex_plugins"]["state"], "ok")
        self.assertEqual(found["codex_mcp"]["state"], "ok")

    def test_plugin_json_drops_unknown_labels_available_entries_versions_and_paths(self):
        codex = dict(
            marketplaces=[
                {"name": PRIVATE, "plugins": [CODEX_PLUGIN, dict(CODEX_PLUGIN, name=PRIVATE)]}
            ],
            available=[dict(CODEX_PLUGIN, name="github")],
        )
        claude = [
            dict(id="canva@" + PRIVATE, enabled=True, installPath=PRIVATE),
            dict(id="canva@another", enabled=False, scope=PRIVATE),
            dict(id=PRIVATE),
        ]
        result = {
            "codex": scan.codex_plugins(codex),
            "claude": scan.claude_plugins(json.dumps(claude).encode()),
        }
        self.safe(result)
        self.assertEqual(result["codex"]["items"], [scan.item("figma", enabled=False)])
        self.assertEqual(result["claude"]["items"], [scan.item("canva")])
        self.assertEqual(result["codex"]["other"], 1)
        self.assertEqual(result["claude"]["other"], 1)

    def test_marketplace_failure_cannot_publish_partial_results(self):
        for frame, expected in [
            (
                response(
                    3, marketplaces=[{"plugins": [CODEX_PLUGIN]}], marketplaceLoadErrors=[PRIVATE]
                ),
                "failed",
            ),
            (dict(id=3, error=dict(code=-32601, message=PRIVATE)), "unsupported"),
            (dict(id=3, error=dict(code=-32000, message=PRIVATE)), "failed"),
        ]:
            child, found = wire(response(2, apps=[APP]), frame, page(4, SERVER)), {}
            scan.server(child, found)
            self.safe(found)
            self.assertEqual(found["codex_plugins"], scan.source(expected))
            for key in ["codex_apps", "codex_mcp"]:
                self.assertEqual(found[key]["state"], "ok")

    def test_mcp_method_errors_are_reported_without_losing_other_sources(self):
        for frame, expected in [
            (dict(id=4, error=dict(code=-32601, message=PRIVATE)), "unsupported"),
            (dict(id=4, error=dict(code=-32000, message=PRIVATE)), "failed"),
        ]:
            child = wire(response(2, apps=[APP]), response(3, marketplaces=[]), frame)
            found = {}
            scan.server(child, found)
            self.safe(found)
            self.assertEqual(found["codex_mcp"], scan.source(expected))
            for key in ["codex_apps", "codex_plugins"]:
                self.assertEqual(found[key]["state"], "ok")

    def test_null_marketplace_load_errors_are_treated_as_empty(self):
        result = scan.codex_plugins(
            dict(
                marketplaces=[{"name": PRIVATE, "plugins": [CODEX_PLUGIN]}],
                marketplaceLoadErrors=None,
            )
        )
        self.assertEqual(
            result,
            {"state": "ok", "items": [scan.item("figma", enabled=False)], "other": 0},
        )

    def test_oversized_codex_marketplace_is_rejected_without_copying_rows(self):
        import tracemalloc

        oversized = {"marketplaces": [{"plugins": [CODEX_PLUGIN] * (scan.MAX_ROWS * 100)}]}
        tracemalloc.start()
        try:
            tracemalloc.reset_peak()
            with self.assertRaises(ValueError):
                scan.codex_plugins(oversized)
            _, peak = tracemalloc.get_traced_memory()
        finally:
            tracemalloc.stop()
        self.assertLess(peak, scan.MAX_ROWS * 8)

    def test_codex_plugins_avoid_copying_single_or_overflowing_marketplaces(self):
        import tracemalloc

        unknown = {"name": PRIVATE, "installed": True}
        single = {"marketplaces": [{"plugins": [unknown] * scan.MAX_ROWS}]}
        overflow = {
            "marketplaces": [
                {"plugins": [CODEX_PLUGIN] * scan.MAX_ROWS},
                {"plugins": [CODEX_PLUGIN]},
            ]
        }
        tracemalloc.start()
        try:
            tracemalloc.reset_peak()
            result = scan.codex_plugins(single)
            _, single_peak = tracemalloc.get_traced_memory()
            tracemalloc.reset_peak()
            with self.assertRaises(ValueError):
                scan.codex_plugins(overflow)
            _, overflow_peak = tracemalloc.get_traced_memory()
        finally:
            tracemalloc.stop()
        self.assertEqual(result, {"state": "ok", "items": [], "other": scan.MAX_ROWS})
        self.assertLess(single_peak, scan.MAX_ROWS * 2)
        self.assertLess(overflow_peak, scan.MAX_ROWS * 2)

    def test_codex_plugins_avoid_copying_multiple_marketplaces(self):
        import tracemalloc

        unknown = {"name": PRIVATE, "installed": True}
        multi = {
            "marketplaces": [
                {"plugins": [unknown] * (scan.MAX_ROWS // 2)},
                {"plugins": [unknown] * (scan.MAX_ROWS // 2)},
            ]
        }
        tracemalloc.start()
        try:
            tracemalloc.reset_peak()
            result = scan.codex_plugins(multi)
            _, multi_peak = tracemalloc.get_traced_memory()
        finally:
            tracemalloc.stop()
        self.assertEqual(result, {"state": "ok", "items": [], "other": scan.MAX_ROWS})
        self.assertLess(multi_peak, scan.MAX_ROWS * 2)

    def test_uninstalled_codex_plugin_names_are_resolved_once(self):
        rows = [dict(name=PRIVATE, installed=False) for _ in range(32)]
        rows.append(CODEX_PLUGIN)
        with patch("integrations.label", wraps=scan.label) as resolve:
            result = scan.codex_plugins({"marketplaces": [{"plugins": rows}]})
        self.assertEqual(
            result,
            {"state": "ok", "items": [scan.item("figma", enabled=False)], "other": 32},
        )
        self.assertEqual(resolve.call_count, len(rows))
        with self.assertRaises(ValueError):
            scan.codex_plugins(
                {"marketplaces": [{"plugins": [dict(CODEX_PLUGIN, installed=False)]}]}
            )

    def test_unknown_uninstalled_codex_plugins_do_not_discard_the_catalog(self):
        rows = [CODEX_PLUGIN, dict(CODEX_PLUGIN, name=PRIVATE, installed=False)]
        self.assertEqual(
            scan.codex_plugins({"marketplaces": [{"plugins": rows}]}),
            {"state": "ok", "items": [scan.item("figma", enabled=False)], "other": 1},
        )

    def test_ambiguous_json_invalid_booleans_and_large_catalogs_fail(self):
        for raw in [
            b'[{"id":"github","id":"canva"}]',
            b'[{"id":"github","enabled":1}]',
            b'[{"id":"github","enabled":null}]',
            b'[{"id":"github","enabled":NaN}]',
            b'[{"id":"github"}]',
            b"{}",
            b"\xff",
            json.dumps([{"id": "github"}] * (scan.MAX_ROWS + 1)).encode(),
        ]:
            with self.assertRaises(ValueError):
                scan.claude_plugins(raw)
        with self.assertRaises(ValueError):
            scan.codex_plugins(
                {"marketplaces": [{"plugins": [dict(CODEX_PLUGIN, installed=False)]}]}
            )
        with patch("integrations.LIMIT", 8), self.assertRaises(ValueError):
            scan.claude_plugins(b'[{"id":"github"}]')

    def test_claude_plugins_copy_only_the_public_name(self):
        copied = []

        class Name(str):
            def partition(self, separator):
                parts = super().partition(separator)
                copied.append(sum(map(len, parts)))
                return parts

            def __getitem__(self, key):
                value = super().__getitem__(key)
                if isinstance(key, slice):
                    copied.append(len(value))
                return value

        rows = [dict(id=Name("canva@" + "x" * 4096), enabled=True) for _ in range(32)]
        with patch("integrations.decode", return_value=rows):
            result = scan.claude_plugins(b"[]")
        self.assertEqual(
            result,
            {"state": "ok", "items": [scan.item("canva", enabled=True)], "other": 0},
        )
        self.assertEqual(sum(copied), 32 * len("canva"))
        self.assertEqual(
            scan.claude_plugins(b'[{"id":"canva","enabled":true}]'), result
        )
        self.assertEqual(
            scan.claude_plugins(b'[{"id":"@canva","enabled":true}]'),
            {"state": "ok", "items": [], "other": 1},
        )

    def test_oversized_claude_plugin_names_are_rejected_without_copying(self):
        copied = []

        class Name(str):
            def __getitem__(self, key):
                value = super().__getitem__(key)
                if isinstance(key, slice):
                    copied.append(len(value))
                return value

        rows = [dict(id=Name("x" * 4096 + "@market"), enabled=True)]
        with patch("integrations.decode", return_value=rows):
            result = scan.claude_plugins(b"[]")
        self.assertEqual(result, {"state": "ok", "items": [], "other": 1})
        self.assertEqual(copied, [])

    def test_unknown_claude_plugins_ignore_non_boolean_enabled_values(self):
        claude = [
            dict(id="canva@" + PRIVATE, enabled=True),
            dict(id=PRIVATE, enabled="yes"),
            dict(id=PRIVATE + "@market", enabled=1),
        ]
        result = scan.claude_plugins(json.dumps(claude).encode())
        self.assertEqual(
            result,
            {"state": "ok", "items": [scan.item("canva", enabled=True)], "other": 2},
        )

    def test_unknown_codex_plugins_ignore_non_boolean_enabled_values(self):
        codex = {
            "marketplaces": [
                {
                    "name": PRIVATE,
                    "plugins": [
                        CODEX_PLUGIN,
                        dict(CODEX_PLUGIN, name=PRIVATE, enabled=None),
                        {"name": PRIVATE, "installed": True},
                    ],
                }
            ]
        }
        result = scan.codex_plugins(codex)
        self.safe({"codex": result})
        self.assertEqual(
            result,
            {"state": "ok", "items": [scan.item("figma", enabled=False)], "other": 2},
        )

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_unknown_cli_and_failures_do_not_echo_errors_or_arguments(self):
        with patch("integrations.run_cli", return_value=b"not a supported command") as cli:
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
            self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
            self.assertEqual(cli.call_count, 1)
        with patch("integrations.run_cli", side_effect=RuntimeError(PRIVATE)):
            result = scan.scan("codex", "/binary", ["codex_apps", "codex_mcp"], 1)
            for value in result.values():
                self.assertEqual(value, scan.source("failed"))
        out, err = io.StringIO(), io.StringIO()
        with redirect_stderr(err), redirect_stdout(out):
            self.assertEqual(scan.main([PRIVATE]), 2)
        self.assertNotIn(PRIVATE, err.getvalue())
        self.assertEqual(
            err.getvalue(),
            "Unknown arguments. Run integrations.py with no arguments or with --refresh.\n",
        )
        self.assertEqual(out.getvalue(), "")

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_cli_disappearing_mid_scan_is_missing_without_an_extra_probe(self):
        def fake_run(command, cwd, env, deadline, found=None):
            if command[1:] == ["--help"]:
                return b"Commands:\n  plugin   Manage plugins\n"
            raise FileNotFoundError(PRIVATE)

        with patch("integrations.run_cli", side_effect=fake_run) as cli:
            result = scan.scan("claude", "/binary", ["claude_plugins"], 1)
        self.assertEqual(result["claude_plugins"], scan.source("missing"))
        self.assertEqual(cli.call_count, 2)
        self.assertNotIn(PRIVATE, json.dumps(result))

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_cli_that_cannot_start_is_failed_not_missing(self):
        with patch("integrations.run_cli", side_effect=FileNotFoundError(PRIVATE)):
            result = scan.scan("claude", sys.executable, ["claude_plugins"], 1)
        self.assertEqual(result["claude_plugins"], scan.source("failed"))
        self.assertNotIn(PRIVATE, json.dumps(result))

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_successful_sources_do_not_allocate_unused_fallbacks(self):
        keys = ("codex_apps", "codex_plugins", "codex_mcp")
        for count in (3, 2):
            found_sources = {key: scan.sdks(()) for key in keys[:count]}

            def fake_run(command, cwd, env, deadline, found=None):
                if command[1:] == ["--help"]:
                    return b"  app-server   Run app server\n"
                self.assertEqual(command[1:], ["app-server"])
                found.update(found_sources)

            with (
                patch("integrations.run_cli", side_effect=fake_run),
                patch("integrations.source", wraps=scan.source) as fallback,
            ):
                result = scan.scan("codex", "/binary", keys, 1)
            self.assertEqual(fallback.call_count, len(keys) - count)
            self.assertEqual(
                result,
                {key: found_sources[key] if key in found_sources else scan.source("failed")
                 for key in keys},
            )

    def test_unwritable_inventory_is_reported_instead_of_succeeding(self):
        class Closed(io.StringIO):
            def flush(self):
                raise BrokenPipeError(PRIVATE)

        out, err = Closed(), io.StringIO()
        with (
            patch("integrations.inventory", return_value={}),
            redirect_stderr(err),
            redirect_stdout(out),
        ):
            self.assertEqual(scan.main([]), 1)
        self.assertTrue(out.closed)
        self.assertEqual(
            err.getvalue(),
            "Integration inventory was not written. Check the output pipe or disk, "
            "then run integrations.py again.\n",
        )

    def test_unwritten_refresh_report_keeps_refresh_in_the_retry_command(self):
        out, err = io.StringIO(), io.StringIO()
        out.close()
        with (
            patch("integrations.inventory", return_value={}),
            redirect_stderr(err),
            redirect_stdout(out),
        ):
            self.assertEqual(scan.main(["--refresh"]), 1)
        self.assertEqual(
            err.getvalue(),
            "Integration inventory was not written. Check the output pipe or disk, "
            "then run integrations.py --refresh again.\n",
        )

    def test_closed_output_is_reported_instead_of_succeeding(self):
        err = io.StringIO()
        with (
            patch("integrations.inventory", return_value={}),
            redirect_stderr(err),
            redirect_stdout(None),
        ):
            self.assertEqual(scan.main([]), 1)
        self.assertIn("Integration inventory was not written.", err.getvalue())

    def test_closed_output_object_is_reported_instead_of_crashing(self):
        out, err = io.StringIO(), io.StringIO()
        out.close()
        with (
            patch("integrations.inventory", return_value={}),
            redirect_stderr(err),
            redirect_stdout(out),
        ):
            self.assertEqual(scan.main([]), 1)
        self.assertTrue(out.closed)
        self.assertEqual(
            err.getvalue(),
            "Integration inventory was not written. Check the output pipe or disk, "
            "then run integrations.py again.\n",
        )

    def test_closed_error_stream_keeps_messages_off_the_report_output(self):
        out = io.StringIO()
        with (
            patch("integrations.inventory", side_effect=RuntimeError(PRIVATE)),
            redirect_stderr(None),
            redirect_stdout(out),
        ):
            self.assertEqual(scan.main([PRIVATE]), 2)
            self.assertEqual(scan.main([]), 1)
        self.assertEqual(out.getvalue(), "")

    def test_closed_error_object_keeps_the_exit_status(self):
        out, err = io.StringIO(), io.StringIO()
        err.close()
        with (
            patch("integrations.inventory", side_effect=RuntimeError(PRIVATE)),
            redirect_stderr(err),
            redirect_stdout(out),
        ):
            self.assertEqual(scan.main([PRIVATE]), 2)
            self.assertEqual(scan.main([]), 1)
        self.assertEqual(out.getvalue(), "")

    def test_unwritable_error_stream_keeps_the_exit_status(self):
        class Broken(io.StringIO):
            def write(self, text):
                raise BrokenPipeError(PRIVATE)

        for args, status in [([PRIVATE], 2), ([], 1)]:
            out, err = io.StringIO(), Broken()
            with (
                patch("integrations.inventory", side_effect=RuntimeError(PRIVATE)),
                redirect_stderr(err),
                redirect_stdout(out),
            ):
                self.assertEqual(scan.main(args), status)
            self.assertTrue(err.closed)
            self.assertEqual(out.getvalue(), "")

    def test_interrupted_inventory_says_to_run_again_without_a_traceback(self):
        for args in ([], ["--refresh"]):
            out, err = io.StringIO(), io.StringIO()
            with (
                patch("integrations.inventory", side_effect=KeyboardInterrupt),
                redirect_stderr(err),
                redirect_stdout(out),
            ):
                try:
                    status = scan.main(args)
                except KeyboardInterrupt:
                    self.fail("the interrupt escaped as a traceback")
            self.assertEqual(status, 130)
            self.assertEqual(
                err.getvalue(),
                "Integration inventory interrupted. Run the same command again to get a report.\n",
            )
            self.assertEqual(out.getvalue(), "")

    def test_interrupted_report_write_says_to_run_again_without_a_traceback(self):
        class Interrupted(io.StringIO):
            def flush(self):
                raise KeyboardInterrupt

            def close(self):
                # A real stream closes even when its last flush fails.
                io.StringIO.close(self)

        out, err = Interrupted(), io.StringIO()
        with (
            patch("integrations.inventory", return_value={}),
            redirect_stderr(err),
            redirect_stdout(out),
        ):
            try:
                status = scan.main([])
            except KeyboardInterrupt:
                self.fail("the interrupt escaped as a traceback")
        self.assertEqual(status, 130)
        self.assertTrue(out.closed)
        self.assertEqual(
            err.getvalue(),
            "Integration inventory interrupted. Run the same command again to get a report.\n",
        )

    def test_refresh_failure_advice_does_not_assume_python3(self):
        err = io.StringIO()
        with (
            patch("integrations.inventory", side_effect=RuntimeError(PRIVATE)),
            redirect_stderr(err),
        ):
            self.assertEqual(scan.main(["--refresh"]), 1)
        self.assertNotIn("python3", err.getvalue())
        self.assertIn("the same command without --refresh", err.getvalue())

    def test_unavailable_inventory_message_tells_caller_what_to_do_next(self):
        for args, expected in [
            (["--refresh"], "Run the same command without --refresh to check local SDKs only."),
            ([], "Check directory permissions and PATH, then run integrations.py again."),
        ]:
            out, err = io.StringIO(), io.StringIO()
            with (
                patch("integrations.inventory", side_effect=RuntimeError(PRIVATE)),
                redirect_stderr(err),
                redirect_stdout(out),
            ):
                self.assertEqual(scan.main(args), 1)
            self.assertNotIn(PRIVATE, err.getvalue())
            self.assertEqual(
                err.getvalue(), "Integration inventory unavailable (RuntimeError). " + expected + "\n"
            )
            self.assertEqual(out.getvalue(), "")

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_wrapped_help_descriptions_are_not_run_as_commands(self):
        for cli_name, key, word in [
            ("claude", "claude_plugins", b"plugin"),
            ("codex", "codex_plugins", b"app-server"),
        ]:
            text = b"Options:\n  --bare    Skip hooks and\n            " + word + b" sync\n"
            with patch("integrations.run_cli", return_value=text) as cli:
                result = scan.scan(cli_name, "/binary", [key], 1)
            self.assertEqual(result[key], scan.source("unsupported"))
            self.assertEqual(cli.call_count, 1)

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_deeply_indented_help_commands_are_found(self):
        for cli_name, key, word in [
            ("claude", "claude_plugins", "plugin"),
            ("codex", "codex_plugins", "app-server"),
        ]:
            text = b"Commands:\n      " + word.encode() + b"   Manage\n"
            with patch("integrations.run_cli", return_value=text) as cli:
                scan.scan(cli_name, "/binary", [key], 1)
            self.assertEqual(cli.call_count, 2)
            self.assertEqual(cli.call_args[0][0][1], word)

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_help_command_below_a_deeper_first_line_is_found(self):
        text = b"Commands:\n      Run one of these:\n  plugin   Manage\n"
        with patch("integrations.run_cli", return_value=text) as cli:
            scan.scan("claude", "/binary", ["claude_plugins"], 1)
        self.assertEqual(cli.call_count, 2)

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_help_command_names_without_descriptions_are_supported(self):
        plugins = json.dumps([{"id": "canva@" + PRIVATE, "enabled": True}]).encode()

        def fake_run(command, cwd, env, deadline, found=None):
            if command[1:] == ["--help"]:
                return b"Commands:\n  plugin\n"
            self.assertEqual(command[1:], ["plugin", "list", "--json"])
            return plugins

        with patch("integrations.run_cli", side_effect=fake_run):
            result = scan.scan("claude", "/binary", ["claude_plugins"], 1)
        self.assertEqual(
            result["claude_plugins"],
            {"state": "ok", "items": [scan.item("canva", enabled=True)], "other": 0},
        )

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_plural_plugin_command_uses_the_advertised_spelling(self):
        plugins = json.dumps([{"id": "canva@" + PRIVATE, "enabled": True}]).encode()

        def fake_run(command, cwd, env, deadline, found=None):
            if command[1:] == ["--help"]:
                return b"Commands:\n  plugins   Manage plugins\n"
            self.assertEqual(command[1:], ["plugins", "list", "--json"])
            return plugins

        with patch("integrations.run_cli", side_effect=fake_run):
            result = scan.scan("claude", "/binary", ["claude_plugins"], 1)
        self.assertEqual(
            result["claude_plugins"],
            {"state": "ok", "items": [scan.item("canva", enabled=True)], "other": 0},
        )

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_working_claude_starts_twice_and_only_failures_ask_for_options(self):
        plugins = json.dumps([{"id": "canva@" + PRIVATE, "enabled": True}]).encode()
        for failure, options, state, starts in [
            (False, b"  --json   Print\n", "ok", 2),
            (True, b"  --all   List every scope\n", "unsupported", 3),
            (True, b"  --json   Print\n", "failed", 3),
        ]:

            def fake_run(command, cwd, env, deadline, found=None):
                args = command[1:]
                if args == ["--help"]:
                    return b"Commands:\n  plugin   Manage plugins\n"
                self.assertEqual(args[:2], ["plugin", "list"])
                if args[2:] == ["--help"]:
                    return b"Options:\n" + options
                if failure:
                    raise ValueError(PRIVATE)
                return plugins

            with patch("integrations.run_cli", side_effect=fake_run) as cli:
                result = scan.scan("claude", "/binary", ["claude_plugins"], 1)
            self.assertEqual(result["claude_plugins"]["state"], state)
            self.assertEqual(cli.call_count, starts)
            self.assertNotIn(PRIVATE, json.dumps(result))

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_invalid_claude_plugin_json_does_not_recheck_help_options(self):
        def fake_run(command, cwd, env, deadline, found=None):
            if command[1:] == ["--help"]:
                return b"Commands:\n  plugin   Manage plugins\n"
            self.assertEqual(command[1:], ["plugin", "list", "--json"])
            return b"{}"

        with patch("integrations.run_cli", side_effect=fake_run) as cli:
            result = scan.scan("claude", "/binary", ["claude_plugins"], 1)
        self.assertEqual(result["claude_plugins"], scan.source("failed"))
        self.assertEqual(cli.call_count, 2)

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_claude_plugin_help_with_short_json_flag_is_supported(self):
        def fake_run(command, cwd, env, deadline, found=None):
            args = command[1:]
            if args == ["--help"]:
                return b"Commands:\n  plugin   Manage plugins\n"
            if args == ["plugin", "list", "--help"]:
                return b"Options:\n  -j, --json   Print\n"
            raise ValueError(PRIVATE)

        with patch("integrations.run_cli", side_effect=fake_run) as cli:
            result = scan.scan("claude", "/binary", ["claude_plugins"], 1)
        self.assertEqual(result["claude_plugins"], scan.source("failed"))
        self.assertEqual(cli.call_count, 3)
        self.assertNotIn(PRIVATE, json.dumps(result))

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_timed_out_claude_plugin_list_does_not_recheck_help_options(self):
        def fake_run(command, cwd, env, deadline, found=None):
            if command[1:] == ["--help"]:
                return b"Commands:\n  plugin   Manage plugins\n"
            raise FutureTimeout()

        with patch("integrations.run_cli", side_effect=fake_run) as cli:
            result = scan.scan("claude", "/binary", ["claude_plugins"], 1)
        self.assertEqual(result["claude_plugins"], scan.source("timed_out"))
        self.assertEqual(cli.call_count, 2)

    def test_inventory_jobs_that_miss_the_deadline_are_reported_as_timed_out(self):
        def overdue(timeout=None):
            raise FutureTimeout()

        pending = SimpleNamespace(result=overdue)
        with (
            patch("integrations.background", return_value=pending),
            patch("integrations.wait"),
            patch("integrations.search_path", return_value=os.path.abspath(os.sep)),
            patch("integrations.executable", return_value="/bin/foo"),
        ):
            result = scan.inventory(True)
        for name in SOURCES:
            self.assertEqual(result["sources"][name], scan.source("timed_out"))

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_denied_claude_plugin_list_does_not_recheck_help_options(self):
        def fake_run(command, cwd, env, deadline, found=None):
            if command[1:] == ["--help"]:
                return b"Commands:\n  plugin   Manage plugins\n"
            raise PermissionError(PRIVATE)

        with patch("integrations.run_cli", side_effect=fake_run) as cli:
            result = scan.scan("claude", "/binary", ["claude_plugins"], 1)
        self.assertEqual(result["claude_plugins"], scan.source("failed"))
        self.assertEqual(cli.call_count, 2)
        self.assertNotIn(PRIVATE, json.dumps(result))

    def test_refresh_with_absolute_home_skips_account_home_expansion(self):
        home = os.path.abspath(os.sep)
        with (
            patch.dict(os.environ, {"HOME": home}),
            patch("integrations.os.path.expanduser", side_effect=OSError(PRIVATE)) as expand,
            patch("integrations.run_cli", return_value=b"not a supported command") as cli,
        ):
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        expand.assert_not_called()
        self.assertEqual(cli.call_args[0][2]["HOME"], home)

    def test_refresh_without_home_uses_the_account_home(self):
        home = os.path.abspath(os.sep)
        with (
            patch.dict(os.environ),
            patch("integrations.os.path.expanduser", return_value=home),
            patch("integrations.run_cli", return_value=b"not a supported command") as cli,
        ):
            os.environ.pop("HOME", None)
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        self.assertEqual(cli.call_count, 1)
        if os.name != "nt":
            self.assertEqual(cli.call_args[0][2]["HOME"], home)

    @unittest.skipIf(os.name == "nt", "pwd is Unix only")
    def test_refresh_recovers_when_home_expansion_fails(self):
        home = os.path.abspath(os.sep)
        with (
            patch.dict(os.environ),
            patch("integrations.os.path.expanduser", side_effect=OSError(PRIVATE)),
            patch("pwd.getpwuid", return_value=SimpleNamespace(pw_dir=home)),
            patch("integrations.run_cli", return_value=b"not a supported command") as cli,
        ):
            os.environ.pop("HOME", None)
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        self.assertEqual(cli.call_count, 1)
        self.assertEqual(cli.call_args[0][2]["HOME"], home)
        self.assertNotIn(PRIVATE, json.dumps(result))

    @unittest.skipIf(os.name == "nt", "pwd is Unix only")
    def test_refresh_with_empty_home_uses_the_account_home(self):
        with (
            patch.dict(os.environ, {"HOME": ""}),
            patch("pwd.getpwuid", return_value=SimpleNamespace(pw_dir=os.path.abspath("account"))),
            patch("integrations.run_cli", return_value=b"not a supported command") as cli,
        ):
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        self.assertEqual(cli.call_count, 1)
        self.assertEqual(cli.call_args[0][2]["HOME"], os.path.abspath("account"))

    @unittest.skipIf(os.name == "nt", "pwd is Unix only")
    def test_refresh_with_relative_home_uses_the_account_home(self):
        home = os.path.abspath(os.sep)
        with (
            patch.dict(os.environ, {"HOME": "relative"}),
            patch("pwd.getpwuid", return_value=SimpleNamespace(pw_dir=home)),
            patch("integrations.run_cli", return_value=b"not a supported command") as cli,
        ):
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        self.assertEqual(cli.call_count, 1)
        self.assertEqual(cli.call_args[0][2]["HOME"], home)

    def test_refresh_without_path_uses_the_system_default(self):
        with (
            patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)}),
            patch("integrations.run_cli", return_value=b"not a supported command") as cli,
        ):
            os.environ.pop("PATH", None)
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        self.assertEqual(cli.call_count, 1)
        self.assertEqual(cli.call_args[0][2]["PATH"], DEFAULT_PATH)

    def test_cli_never_receives_relative_or_empty_path_entries(self):
        fixed = os.path.abspath(os.sep)
        path = os.pathsep.join([fixed, ".", "bin", ""])
        with (
            patch.dict(os.environ, {"HOME": fixed, "PATH": path}),
            patch("integrations.run_cli", return_value=b"not a supported command") as cli,
        ):
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        self.assertEqual(cli.call_args[0][2]["PATH"], fixed)

    def test_windows_refresh_rejects_empty_or_relative_systemroot(self):
        fixed = os.path.abspath(os.sep)
        for systemroot in ("", ".", "relative"):
            with (
                patch("integrations.WINDOWS", True),
                patch.dict(
                    os.environ,
                    {"HOME": fixed, "PATH": fixed, "SYSTEMROOT": systemroot},
                ),
                patch("integrations.run_cli", side_effect=AssertionError) as cli,
            ):
                result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
            self.assertEqual(result["codex_plugins"], scan.source("failed"))
            cli.assert_not_called()

    def test_windows_refresh_keeps_the_user_profile_when_home_differs(self):
        fixed = os.path.abspath(os.sep)
        home, profile = os.path.abspath("home"), os.path.abspath("profile")
        with (
            patch("integrations.WINDOWS", True),
            patch.dict(
                os.environ,
                {"HOME": home, "USERPROFILE": profile, "PATH": fixed, "SYSTEMROOT": fixed},
            ),
            patch("integrations.run_cli", return_value=b"not a supported command") as cli,
        ):
            scan.scan("codex", "/binary", ["codex_plugins"], 1)
        env = cli.call_args[0][2]
        self.assertEqual((env["HOME"], env["USERPROFILE"]), (home, profile))

    def test_valid_path_does_not_require_a_system_default(self):
        fixed = os.path.abspath(os.sep)
        path = os.pathsep.join(["", ".", fixed, "bin", fixed])
        with patch("integrations.os", SimpleNamespace(
            environ={"PATH": path}, pathsep=os.pathsep, path=os.path
        )):
            self.assertEqual(scan.search_path(), fixed)

    def test_duplicate_path_entries_are_not_resolved_repeatedly(self):
        fixed = os.path.abspath(os.sep)
        repeated = os.pathsep.join([fixed] * 10)
        with (
            patch.dict(os.environ, {"PATH": repeated}),
            patch("integrations.shutil.which", return_value=None) as find,
        ):
            for name in ("node", "codex", "claude"):
                scan.executable(name)
        checked = sum(
            len(call[1]["path"].split(os.pathsep)) for call in find.call_args_list
        )
        self.assertEqual(find.call_count, 3)
        self.assertEqual(checked, 3)

    def test_duplicate_default_path_entries_are_not_resolved_repeatedly(self):
        fixed = os.path.abspath(os.sep)
        with (
            patch.dict(os.environ, {"PATH": ""}),
            patch("integrations.os.defpath", os.pathsep.join([fixed] * 10)),
            patch("integrations.shutil.which", return_value=None) as find,
        ):
            for name in ("node", "codex", "claude"):
                scan.executable(name)
        checked = sum(
            len(call[1]["path"].split(os.pathsep)) for call in find.call_args_list
        )
        self.assertEqual(find.call_count, 3)
        self.assertEqual(checked, 3)

    def test_windows_search_path_rejects_entries_without_a_drive(self):
        def legacy_isabs(entry):
            rooted = ntpath.splitdrive(entry)[1].startswith("/")
            return entry.startswith("/") or rooted

        fake_os = SimpleNamespace(
            environ={"PATH": "/bin;C:/bin;C:tmp"},
            pathsep=";",
            defpath="D:/fallback",
            path=ntpath,
        )
        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.os", fake_os),
            patch.object(ntpath, "isabs", side_effect=legacy_isabs),
        ):
            self.assertEqual(scan.search_path(), "C:/bin")

    def test_windows_folders_without_a_drive_are_never_used(self):
        def legacy_isabs(entry):
            return ntpath.splitdrive(entry)[1].replace("\\", "/").startswith("/")

        good = {"HOME": "/home", "USERPROFILE": "C:/Users/me", "SYSTEMROOT": "C:/Windows"}
        for change, state in (
            ({}, "unsupported"),
            ({"USERPROFILE": "/Users/me"}, "failed"),
            ({"SYSTEMROOT": "/Windows"}, "failed"),
        ):
            fake_os = SimpleNamespace(environ=dict(good, **change), path=ntpath)
            with (
                patch("integrations.WINDOWS", True),
                patch("integrations.os", fake_os),
                patch.object(ntpath, "isabs", side_effect=legacy_isabs),
                patch("integrations.run_cli", return_value=b"not a supported command") as cli,
            ):
                result = scan.scan("codex", "/binary", ["codex_plugins"], 1, path="C:/bin")
            self.assertEqual(result["codex_plugins"], scan.source(state))
            if state == "failed":
                cli.assert_not_called()
            else:
                self.assertEqual(cli.call_args[0][2]["HOME"], "C:/Users/me")

        fake_os = SimpleNamespace(environ={"APPDATA": "/data"}, path=ntpath)
        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.os", fake_os),
            patch.object(ntpath, "isabs", side_effect=legacy_isabs),
            patch("integrations.executable", return_value="C:/node/node.exe"),
            patch("integrations.real_directory", return_value=False) as check,
        ):
            self.assertEqual(scan.node_sdks(), scan.sdks(()))
        self.assertNotIn(Path("/data"), [call[0][0] for call in check.call_args_list])

    def test_cli_falls_back_to_default_path_when_no_absolute_entries_remain(self):
        fixed = os.path.abspath(os.sep)
        for path in ("", os.pathsep.join([".", "bin", ""])):
            with (
                patch.dict(os.environ, {"HOME": fixed, "PATH": path}),
                patch("integrations.run_cli", return_value=b"not a supported command") as cli,
            ):
                result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
            self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
            self.assertEqual(cli.call_args[0][2]["PATH"], DEFAULT_PATH)

    def test_default_path_ignores_relative_and_empty_entries(self):
        fixed = os.path.abspath(os.sep)
        fallback = os.pathsep.join(["", ".", fixed])
        with (
            patch.dict(os.environ, {"HOME": fixed, "PATH": ""}),
            patch("integrations.os.defpath", fallback),
            patch("integrations.run_cli", return_value=b"not a supported command") as cli,
        ):
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        self.assertEqual(cli.call_args[0][2]["PATH"], fixed)

    def test_empty_default_path_cannot_search_the_current_directory(self):
        with (
            patch.dict(os.environ, {"PATH": ""}),
            patch("integrations.os.defpath", os.pathsep.join(["", ".", "bin"])),
            patch("integrations.shutil.which") as find,
        ):
            with self.assertRaises(ValueError):
                scan.executable("codex")
        find.assert_not_called()

    def test_unusable_search_path_preserves_python_inventory(self):
        with (
            patch.dict(os.environ, {"PATH": ""}),
            patch("integrations.os.defpath", os.pathsep.join(["", ".", "bin"])),
            patch("integrations.python_sdks", return_value=scan.sdks(["openai"])),
        ):
            result = scan.inventory(False)
        self.assertEqual(result["sources"]["python_sdks"], scan.sdks(["openai"]))
        self.assertEqual(result["sources"]["node_sdks"], scan.source("failed"))
        for key in ("codex_apps", "codex_plugins", "codex_mcp", "claude_plugins"):
            self.assertEqual(result["sources"][key], scan.source("failed"))

    def test_empty_search_path_is_not_treated_as_no_search_path(self):
        with (
            patch("integrations.search_path", return_value=""),
            patch("integrations.python_sdks", return_value=scan.sdks(())),
            patch("integrations.node_sdks", return_value=scan.sdks(["openai"])) as node,
            patch("integrations.executable", side_effect=ValueError) as lookup,
        ):
            result = scan.inventory(False)
        node.assert_called_once_with("")
        self.assertEqual(lookup.call_count, 2)
        self.assertEqual(result["sources"]["node_sdks"], scan.sdks(["openai"]))

    def test_empty_explicit_search_path_is_not_replaced_or_widened(self):
        captured = {}

        def fake_run(command, cwd, env, deadline, found=None):
            captured["path"] = env["PATH"]
            return b"not a supported command"

        with (
            patch("integrations.WINDOWS", False),
            patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)}),
            patch("integrations.search_path", side_effect=AssertionError) as resolve,
            patch("integrations.shutil.which") as find,
            patch("integrations.run_cli", side_effect=fake_run),
        ):
            self.assertIsNone(scan.executable("codex", ""))
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1, path="")
        find.assert_not_called()
        resolve.assert_not_called()
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        self.assertEqual(captured["path"], "")

    def test_unusable_search_path_is_not_rechecked_for_each_tool(self):
        with (
            patch.dict(os.environ, {"PATH": ""}),
            patch("integrations.os.defpath", os.pathsep.join(["", ".", "bin"])),
            patch("integrations.python_sdks", return_value=scan.sdks(())),
            patch("integrations.search_path", wraps=scan.search_path) as resolve,
            patch("integrations.executable", side_effect=AssertionError) as lookup,
        ):
            result = scan.inventory(False)
        self.assertEqual(resolve.call_count, 1)
        lookup.assert_not_called()
        for key in ("node_sdks", "codex_apps", "codex_plugins", "codex_mcp", "claude_plugins"):
            self.assertEqual(result["sources"][key], scan.source("failed"))

    def test_inventory_filters_the_path_once_for_all_tool_lookups(self):
        fixed = os.path.abspath(os.sep)
        entries = [fixed, ".", "bin", ""]
        is_absolute = os.path.isabs
        checked = []

        def count(entry):
            checked.append(entry)
            return is_absolute(entry)

        with (
            patch.dict(os.environ, {"PATH": os.pathsep.join(entries)}),
            patch("integrations.python_sdks", return_value=scan.sdks(())),
            patch("integrations.shutil.which", return_value=None),
            patch("integrations.os.path.isabs", side_effect=count),
        ):
            scan.inventory(False)
        self.assertEqual(len(checked), len(entries))

    def test_cli_scratch_files_stay_in_the_private_directory(self):
        captured = {}

        def fake_run(command, cwd, env, deadline, found=None):
            captured["cwd"] = cwd
            captured["env"] = env
            return b"not a supported command"

        with (
            patch.dict(
                os.environ,
                {
                    "HOME": os.path.abspath(os.sep),
                    "TMPDIR": PRIVATE,
                    "TEMP": PRIVATE,
                    "TMP": PRIVATE,
                },
            ),
            patch("integrations.run_cli", side_effect=fake_run),
        ):
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        for key in ("TMPDIR", "TEMP", "TMP"):
            self.assertEqual(captured["env"][key], captured["cwd"])
            self.assertNotIn(PRIVATE, captured["env"][key])

    def test_relative_temp_setting_keeps_cli_scratch_out_of_the_project(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            home, project = root / "home", root / "project"
            home.mkdir()
            project.mkdir()
            old_cwd = os.getcwd()
            os.chdir(project)
            try:
                with (
                    patch.dict(os.environ, {"HOME": str(home), "TMPDIR": "."}),
                    patch("integrations.tempfile.tempdir", None),
                    patch("integrations.run_cli", return_value=b"unsupported") as cli,
                ):
                    scan.scan("codex", "/binary", ["codex_plugins"], 1)
            finally:
                os.chdir(old_cwd)
        self.assertEqual(Path(cli.call_args[0][1]).parent, home)

    @unittest.skipIf(os.name == "nt", "symlink creation needs extra privilege")
    def test_linked_temp_in_the_project_keeps_cli_scratch_out_of_it(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            home, project = root / "home", root / "project"
            home.mkdir()
            project.mkdir()
            linked = root / "linked-temp"
            linked.symlink_to(project, target_is_directory=True)
            old_cwd = os.getcwd()
            os.chdir(project)
            try:
                with (
                    patch.dict(
                        os.environ,
                        {"HOME": str(home), "TMPDIR": "", "TEMP": "", "TMP": ""},
                    ),
                    patch("integrations.tempfile.tempdir", str(linked)),
                    patch("integrations.run_cli", return_value=b"unsupported") as cli,
                ):
                    scan.scan("codex", "/binary", ["codex_plugins"], 1)
            finally:
                os.chdir(old_cwd)
        self.assertEqual(cli.call_count, 1)
        self.assertEqual(Path(cli.call_args[0][1]).parent, home)

    def test_absolute_temp_below_the_project_keeps_cli_scratch_out_of_it(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            home, project = root / "home", root / "project"
            nested = project / "tmp"
            home.mkdir()
            nested.mkdir(parents=True)
            old_cwd = os.getcwd()
            os.chdir(project)
            try:
                settings = {"HOME": str(home), "TMPDIR": str(nested), "TEMP": "", "TMP": ""}
                with (
                    patch.dict(os.environ, settings),
                    patch("integrations.tempfile.tempdir", None),
                    patch("integrations.run_cli", return_value=b"unsupported") as cli,
                ):
                    scan.scan("codex", "/binary", ["codex_plugins"], 1)
            finally:
                os.chdir(old_cwd)
        self.assertEqual(cli.call_count, 1)
        self.assertEqual(Path(cli.call_args[0][1]).parent, home)

    def test_unwritable_home_prefers_a_temp_folder_outside_the_project(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            project, spare = root / "project", root / "spare"
            nested = project / "tmp"
            nested.mkdir(parents=True)
            spare.mkdir()
            old_cwd = os.getcwd()
            os.chdir(project)
            try:
                settings = {
                    "HOME": str(root / "missing"),
                    "TMPDIR": str(nested),
                    "TEMP": str(spare),
                    "TMP": "",
                }
                with (
                    patch.dict(os.environ, settings),
                    patch("integrations.tempfile.tempdir", None),
                    patch("integrations.run_cli", return_value=b"unsupported") as cli,
                ):
                    scan.scan("codex", "/binary", ["codex_plugins"], 1)
            finally:
                os.chdir(old_cwd)
        self.assertEqual(cli.call_count, 1)
        self.assertEqual(Path(cli.call_args[0][1]).parent, spare)

    def test_default_temp_in_the_project_keeps_cli_scratch_out_of_it(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            home, project = root / "home", root / "project"
            home.mkdir()
            project.mkdir()
            old_cwd = os.getcwd()
            os.chdir(project)
            try:
                settings = {"HOME": str(home), "TMPDIR": "", "TEMP": "", "TMP": ""}
                with (
                    patch.dict(os.environ, settings),
                    # Python settles on this when no usual temp directory is usable.
                    patch("integrations.tempfile.tempdir", os.getcwd()),
                    patch("integrations.run_cli", return_value=b"unsupported") as cli,
                ):
                    scan.scan("codex", "/binary", ["codex_plugins"], 1)
            finally:
                os.chdir(old_cwd)
        self.assertEqual(Path(cli.call_args[0][1]).parent, home)

    def test_unwritable_home_does_not_stop_a_scan_with_a_relative_temp_setting(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            spare = root / "spare"
            spare.mkdir()
            settings = {"HOME": str(root / "missing"), "TMPDIR": ".", "TEMP": str(spare)}
            with (
                patch.dict(os.environ, settings),
                patch("integrations.run_cli", return_value=b"unsupported") as cli,
            ):
                scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(cli.call_count, 1)
        self.assertEqual(Path(cli.call_args[0][1]).parent, spare)

    @unittest.skipIf(os.name == "nt", "test executables use Unix shebangs")
    def test_isolated_stdin_invocation_with_fake_clis(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            for name in ("codex", "claude"):
                file = root / name
                file.write_text(FAKE, encoding="utf-8")
                file.chmod(0o700)
            synthetic_env = {
                "PATH": str(root),
                "HOME": str(root),
                "OPENAI_API_KEY": PRIVATE,
                "CLAUDE_CODE_OAUTH_TOKEN": PRIVATE,
                "CLOAK": PRIVATE,
                "MCP_AUTH": PRIVATE,
                "CODEX_HOME": PRIVATE,
                "NODE_OPTIONS": PRIVATE,
                "PYTHONPATH": PRIVATE,
            }
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-", "--refresh"],
                input=(ROOT / "runtime.py").read_bytes()
                + b"\n"
                + (ROOT / "integrations.py").read_bytes(),
                capture_output=True,
                cwd=root,
                env=synthetic_env,
                check=True,
                timeout=12,
            )
            self.assertEqual(result.stderr, b"")
            self.assertNotIn(PRIVATE.encode(), result.stdout)
            value = json.loads(result.stdout)
            self.assertTrue(value["refresh"])
            self.assertEqual(value["version"], 1)
            self.assertEqual(set(value["sources"]), SOURCES)
            self.safe(value["sources"])
            for key, label in [
                ("codex_mcp", "github"),
                ("codex_plugins", "figma"),
                ("codex_apps", "gmail"),
                ("claude_plugins", "notion"),
            ]:
                row = value["sources"][key]
                self.assertEqual(row["state"], "ok", key)
                self.assertEqual([v["id"] for v in row["items"]], [label])
            self.assertEqual(value["sources"]["node_sdks"]["state"], "missing")

    def test_interrupted_inventory_stops_its_running_clis(self):
        import threading

        command = [sys.executable, "-I", "-S", "-c", "import time; time.sleep(30)"]
        real_wait, real_popen = scan.wait, subprocess.Popen
        started, children = threading.Event(), []

        def spawn(*args, **kwargs):
            children.append(real_popen(*args, **kwargs))
            started.set()
            scan.time.sleep(0.3)  # The interrupt lands before the launch is recorded.
            return children[-1]

        def linger(cli, binary, keys, deadline, path=None):
            try:
                scan.run_cli(command, str(ROOT), {}, deadline)
            finally:
                # A scan can go on to its next CLI.
                scan.run_cli(command, str(ROOT), {}, deadline)

        def interrupt(jobs, **kwargs):
            # run_cli waits on a list; inventory waits on its jobs.
            if isinstance(jobs, list):
                return real_wait(jobs, **kwargs)
            self.assertTrue(started.wait(5))
            raise KeyboardInterrupt

        with (
            patch(
                "integrations.executable",
                side_effect=lambda name, path=None: sys.executable if name == "codex" else None,
            ),
            patch("integrations.python_sdks", return_value=scan.sdks(())),
            patch("integrations.scan", side_effect=linger),
            patch("integrations.subprocess.Popen", side_effect=spawn),
            patch("integrations.wait", side_effect=interrupt),
        ):
            try:
                with self.assertRaises(KeyboardInterrupt):
                    scan.inventory(True)
                try:
                    children[0].wait(timeout=3)
                except subprocess.TimeoutExpired:
                    self.fail("the CLI kept running after the interrupt")
                scan.time.sleep(0.5)
                self.assertEqual(len(children), 1, "a CLI started after the interrupt")
                self.assertFalse(scan.launching.locked(), "a later scan could not launch")
            finally:
                for child in children:
                    child.kill()
                    child.wait()

    def test_interrupt_before_the_wait_stops_clis_and_allows_a_later_scan(self):
        import threading

        command = [sys.executable, "-I", "-S", "-c"]
        real_popen = subprocess.Popen
        started, children = threading.Event(), []

        def spawn(*args, **kwargs):
            children.append(real_popen(*args, **kwargs))
            started.set()
            return children[-1]

        def linger(cli, binary, keys, deadline, path=None):
            scan.run_cli([*command, "import time; time.sleep(30)"], str(ROOT), {}, deadline)

        def lookup(name, path=None):
            if name == "codex":
                return sys.executable
            self.assertTrue(started.wait(5))
            raise KeyboardInterrupt

        with (
            patch("integrations.executable", side_effect=lookup),
            patch("integrations.python_sdks", return_value=scan.sdks(())),
            patch("integrations.node_sdks", return_value=scan.sdks(())),
            patch("integrations.scan", side_effect=linger),
            patch("integrations.subprocess.Popen", side_effect=spawn),
        ):
            try:
                with self.assertRaises(KeyboardInterrupt):
                    scan.inventory(True)
                try:
                    children[0].wait(timeout=3)
                except subprocess.TimeoutExpired:
                    self.fail("the CLI kept running after the interrupt")
                later = scan.time.monotonic() + 5
                raw = scan.run_cli([*command, "print('ok')"], str(ROOT), {}, later)
                self.assertEqual(raw.strip(), b"ok")
            finally:
                for child in children:
                    child.kill()
                    child.wait()

    def test_failed_inventory_stops_its_running_clis(self):
        import threading

        command = [sys.executable, "-I", "-S", "-c", "import time; time.sleep(30)"]
        real_popen, real_background = subprocess.Popen, scan.background
        started, children = threading.Event(), []

        def spawn(*args, **kwargs):
            children.append(real_popen(*args, **kwargs))
            started.set()
            return children[-1]

        def linger(cli, binary, keys, deadline, path=None):
            scan.run_cli(command, str(ROOT), {}, deadline)

        def start(function, *args):
            if "claude" in args:
                self.assertTrue(started.wait(5))
                raise RuntimeError(PRIVATE)
            return real_background(function, *args)

        with (
            patch("integrations.executable", return_value=sys.executable),
            patch("integrations.python_sdks", return_value=scan.sdks(())),
            patch("integrations.node_sdks", return_value=scan.sdks(())),
            patch("integrations.scan", side_effect=linger),
            patch("integrations.background", side_effect=start),
            patch("integrations.subprocess.Popen", side_effect=spawn),
        ):
            try:
                with self.assertRaises(RuntimeError):
                    scan.inventory(True)
                try:
                    children[0].wait(timeout=3)
                except subprocess.TimeoutExpired:
                    self.fail("the CLI kept running after the failure")
            finally:
                for child in children:
                    child.kill()
                    child.wait()

    def test_failed_inventory_does_not_stop_another_inventory(self):
        killed = []

        def own():
            killed.append("own")

        def other():
            killed.append("other")

        def fail(refresh, deadline):
            scan.running[own] = deadline
            scan.running[other] = deadline + 1
            raise RuntimeError(PRIVATE)

        with (
            patch("integrations.running", {}),
            patch("integrations.stopped", []),
            patch("integrations.gather", side_effect=fail),
        ):
            with self.assertRaises(RuntimeError):
                scan.inventory(True)
        self.assertEqual(killed, ["own"])

    def test_failed_inventory_ignores_a_simultaneous_inventory(self):
        killed = []
        deadlines = []

        def own():
            killed.append("own")

        def other():
            killed.append("other")

        def fail(refresh, deadline):
            simultaneous = float(repr(deadline))
            deadlines.append(simultaneous)
            scan.running[own] = deadline
            scan.running[other] = simultaneous
            raise RuntimeError(PRIVATE)

        with (
            patch("integrations.running", {}),
            patch("integrations.stopped", []),
            patch("integrations.gather", side_effect=fail),
        ):
            with self.assertRaises(RuntimeError):
                scan.inventory(True)
            self.assertEqual(killed, ["own"])
            with (
                patch(
                    "integrations.subprocess.Popen", side_effect=FileNotFoundError(PRIVATE)
                ),
                self.assertRaises(FileNotFoundError),
            ):
                scan.run_cli([sys.executable], str(ROOT), {}, deadlines[0])

    def test_cli_is_stopped_when_a_thread_cannot_start(self):
        command = [sys.executable, "-I", "-S", "-c", "import time; time.sleep(30)"]
        real_popen, real_background = subprocess.Popen, scan.background
        for allowed in (0, 1):
            children, threads = [], []

            def spawn(*args, **kwargs):
                children.append(real_popen(*args, **kwargs))
                return children[-1]

            def start(function, *args):
                if len(threads) == allowed:
                    raise RuntimeError(PRIVATE)
                threads.append(1)
                return real_background(function, *args)

            try:
                with (
                    patch("integrations.subprocess.Popen", side_effect=spawn),
                    patch("integrations.background", side_effect=start),
                    self.assertRaises(RuntimeError),
                ):
                    scan.run_cli(command, str(ROOT), {}, scan.time.monotonic() + 5)
                self.assertEqual(len(children), 1)
                self.assertIsNotNone(children[0].poll(), "the CLI kept running")
                self.assertTrue(children[0].stdout.closed)
            finally:
                for child in children:
                    child.kill()
                    child.wait()

    @unittest.skipIf(os.name == "nt", "process groups are Unix only")
    def test_helpers_are_stopped_when_no_thread_can_start(self):
        held, ready = os.pipe()
        program = (
            "import os, subprocess, sys, time\n"
            "subprocess.Popen([sys.executable, '-I', '-S', '-c', 'import time; time.sleep(10)'],\n"
            f"    pass_fds=[{ready}])\n"
            f"os.write({ready}, b'x')\n"
            "time.sleep(10)\n"
        )
        real_popen = subprocess.Popen

        def spawn(*args, **kwargs):
            try:
                child = real_popen(*args, pass_fds=[ready], **kwargs)
            finally:
                os.close(ready)
            # The CLI writes only once its helper has started.
            self.assertEqual(os.read(held, 1), b"x")
            return child

        try:
            with (
                patch("integrations.subprocess.Popen", side_effect=spawn),
                patch("integrations.background", side_effect=RuntimeError(PRIVATE)),
                self.assertRaises(RuntimeError),
            ):
                command = [sys.executable, "-I", "-S", "-c", program]
                scan.run_cli(command, str(ROOT), {}, scan.time.monotonic() + 5)
            # The pipe reaches its end only once the helper is gone.
            self.assertEqual(scan.background(os.read, held, 1).result(timeout=3), b"")
        finally:
            os.close(held)

    def test_provider_wait_and_output_size_are_bounded(self):
        import time

        with tempfile.TemporaryDirectory() as cwd:
            command = [sys.executable, "-I", "-S", "-c"]
            with patch("integrations.LIMIT", 64):
                with self.assertRaises(ValueError):
                    scan.run_cli([*command, "print('z'*1000)"], cwd, {}, time.monotonic() + 3)
            with self.assertRaises(FutureTimeout):
                scan.run_cli(
                    [*command, "import time; time.sleep(30)"], cwd, {}, time.monotonic() + 0.2
                )
            with self.assertRaises(FutureTimeout):
                scan.run_cli(command, cwd, {}, time.monotonic() - 1)

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_exhausted_cli_budget_is_timed_out_without_starting_a_process(self):
        with patch("integrations.subprocess.Popen") as spawn:
            result = scan.scan(
                "claude", "/binary", ["claude_plugins"], scan.time.monotonic() - 1
            )
        self.assertEqual(result["claude_plugins"], scan.source("timed_out"))
        spawn.assert_not_called()

    def test_cli_budget_expiring_at_launch_starts_no_process(self):
        with (
            patch("integrations.time.monotonic", side_effect=[0, 2]),
            patch("integrations.subprocess.Popen", side_effect=AssertionError(PRIVATE)) as spawn,
        ):
            with self.assertRaises(FutureTimeout):
                scan.run_cli([sys.executable], str(ROOT), {}, 1)
        spawn.assert_not_called()

    def test_timed_out_cli_is_killed_without_grace_period(self):
        with tempfile.TemporaryDirectory() as cwd:
            command = [sys.executable, "-I", "-S", "-c", "import time; time.sleep(30)"]
            started = scan.time.monotonic()
            with self.assertRaises(FutureTimeout):
                scan.run_cli(command, cwd, {}, started + 0.05)
            self.assertLess(scan.time.monotonic() - started, 0.4)

    def test_failed_cli_read_is_killed_without_grace_period(self):
        program = "import time; print('z' * 1000, flush=True); time.sleep(30)"
        with tempfile.TemporaryDirectory() as cwd, patch("integrations.LIMIT", 64):
            command = [sys.executable, "-I", "-S", "-c", program]
            started = scan.time.monotonic()
            with self.assertRaises(ValueError):
                scan.run_cli(command, cwd, {}, started + 5)
            self.assertLess(scan.time.monotonic() - started, 0.4)

    @unittest.skipIf(os.name == "nt", "process groups are Unix only")
    def test_closed_output_does_not_wait_for_a_lingering_cli(self):
        program = (
            "import os, time; time.sleep(0.2); print('done', flush=True); "
            "os.close(1); time.sleep(8)"
        )
        with tempfile.TemporaryDirectory() as cwd:
            command = [sys.executable, "-I", "-S", "-c", program]
            started = scan.time.monotonic()
            with self.assertRaises(FutureTimeout):
                scan.run_cli(command, cwd, {}, started + 12)
            self.assertLess(scan.time.monotonic() - started, 4)

    @unittest.skipIf(os.name == "nt", "process groups and named pipes are Unix only")
    def test_helpers_left_by_a_finished_cli_are_stopped(self):
        program = (
            "import subprocess, sys\n"
            "subprocess.Popen([sys.executable, '-I', '-S', '-c', 'import time; time.sleep(10)'],\n"
            "    stdin=subprocess.DEVNULL, stdout=open('held', 'w'), stderr=subprocess.DEVNULL)\n"
            "print('done')\n"
        )
        with tempfile.TemporaryDirectory() as cwd:
            path = os.path.join(cwd, "held")
            os.mkfifo(path)
            held = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
            try:
                command = [sys.executable, "-I", "-S", "-c", program]
                raw = scan.run_cli(command, cwd, {}, scan.time.monotonic() + 5)
                self.assertEqual(raw, b"done\n")
                # The pipe reaches its end only once the helper is gone.
                os.set_blocking(held, True)
                self.assertEqual(scan.background(os.read, held, 1).result(timeout=3), b"")
            finally:
                os.close(held)

    @unittest.skipIf(os.name == "nt", "process groups are Unix only")
    def test_helper_holding_the_output_does_not_lose_the_answer(self):
        program = (
            "import subprocess, sys\n"
            "subprocess.Popen([sys.executable, '-I', '-S', '-c', 'import time; time.sleep(30)'])\n"
            "print('done')\n"
        )
        with tempfile.TemporaryDirectory() as cwd:
            command = [sys.executable, "-I", "-S", "-c", program]
            raw = scan.run_cli(command, cwd, {}, scan.time.monotonic() + 5)
        self.assertEqual(raw, b"done\n")

    @unittest.skipIf(os.name == "nt", "executable mode bits are Unix only")
    def test_executable_ignores_relative_path_entries(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            real = root / "real"
            local = root / "local"
            real.mkdir()
            local.mkdir()
            for directory in (real, local):
                binary = directory / "codex"
                binary.write_text("#!/bin/sh\n", encoding="utf-8")
                binary.chmod(0o700)
            old_cwd = os.getcwd()
            os.chdir(local)
            try:
                with patch.dict(
                    os.environ, {"PATH": os.pathsep.join([".", "", str(real)])}
                ):
                    self.assertEqual(scan.executable("codex"), str(real / "codex"))
            finally:
                os.chdir(old_cwd)

    def test_windows_explicit_path_checks_duplicate_folders_once(self):
        directory = os.path.abspath("approved-bin")
        repeated = os.pathsep.join([directory] * 32)
        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.shutil.which", return_value=None) as find,
        ):
            self.assertIsNone(scan.executable("codex", repeated))
        find.assert_called_once_with(
            os.path.join(directory, "codex.exe"), path=repeated
        )

    def test_windows_lookup_cannot_select_a_current_directory_executable(self):
        directory = os.path.abspath("approved-bin")
        approved = os.path.join(directory, "codex.exe")
        local = os.path.abspath("codex.exe")

        def lookup(name, path=None):
            return approved if name == approved else local

        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.shutil.which", side_effect=lookup) as find,
            patch("integrations.os.path.realpath", side_effect=lambda value: value),
        ):
            self.assertEqual(scan.executable("codex", directory), approved)
        find.assert_called_once_with(approved, path=directory)

    def test_windows_executable_rejects_path_entries_without_a_drive(self):
        def legacy_isabs(entry):
            return ntpath.splitdrive(entry)[1].replace("\\", "/").startswith("/")

        approved = ntpath.join("C:/bin", "codex.exe")
        fake_os = SimpleNamespace(pathsep=";", path=ntpath)
        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.os", fake_os),
            patch.object(ntpath, "isabs", side_effect=legacy_isabs),
            patch("integrations.shutil.which", side_effect=lambda name, path=None: name) as find,
            patch.object(ntpath, "realpath", side_effect=lambda value: value),
        ):
            self.assertEqual(scan.executable("codex", "/bin;C:/bin"), approved)
        find.assert_called_once_with(approved, path="/bin;C:/bin")

    def test_windows_only_allows_native_executables(self):
        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.shutil.which", return_value=os.path.abspath("codex.exe")) as find,
            patch("integrations.os.path.realpath", return_value=os.path.abspath("codex.cmd")),
        ):
            self.assertIsNone(scan.executable("codex"))
            path = scan.search_path()
            find.assert_called_once_with(
                os.path.join(path.split(os.pathsep)[0], "codex.exe"), path=path
            )

    def test_windows_node_sdks_check_default_npm_appdata_prefix(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "nodejs" / "node.exe"
            appdata = root / "AppData" / "Roaming"
            package = appdata / "npm" / "node_modules" / "@openai" / "codex-sdk"
            package.mkdir(parents=True)
            (package / "package.json").write_text(PRIVATE)
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", True),
                patch.dict(os.environ, {"APPDATA": str(appdata)}),
                patch("builtins.open", side_effect=AssertionError),
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(["codex"]))

    @unittest.skipIf(os.name == "nt", "symlink creation needs extra privilege")
    def test_windows_node_sdks_never_follow_symlinked_npm_prefix(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "nodejs" / "node.exe"
            appdata = root / "AppData" / "Roaming"
            appdata.mkdir(parents=True)
            outside = root / "outside-npm"
            package = outside / "node_modules" / "@openai" / "codex-sdk"
            package.mkdir(parents=True)
            (package / "package.json").write_text(PRIVATE)
            (appdata / "npm").symlink_to(outside, target_is_directory=True)
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", True),
                patch.dict(os.environ, {"APPDATA": str(appdata)}),
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(()))

    @unittest.skipIf(os.name == "nt", "symlink creation needs extra privilege")
    def test_windows_node_sdks_never_scan_through_symlinked_appdata(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            outside = root / "outside"
            package = outside / "npm" / "node_modules" / "openai"
            package.mkdir(parents=True)
            (package / "package.json").write_text(PRIVATE)
            appdata = root / "AppData"
            appdata.symlink_to(outside, target_is_directory=True)
            for candidate in (
                str(appdata),
                str(appdata) + os.sep,
                os.path.join(str(appdata), "."),
            ):
                with (
                    patch("integrations.executable", return_value=str(root / "nodejs" / "node.exe")),
                    patch("integrations.WINDOWS", True),
                    patch.dict(os.environ, {"APPDATA": candidate}),
                    patch("integrations.os.stat", wraps=os.stat) as check,
                ):
                    self.assertEqual(scan.node_sdks(), scan.sdks(()))
                checked = {os.fspath(call.args[0]) for call in check.call_args_list}
                self.assertNotIn(os.fspath(appdata / "npm"), checked)
                self.assertNotIn(os.fspath(appdata / "npm" / "node_modules"), checked)

    def test_node_sdks_stop_checking_a_package_once_found(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            binary = root / "nodejs" / "node.exe"
            appdata = root / "AppData"
            for package in (
                root / "nodejs" / "node_modules" / "openai",
                appdata / "npm" / "node_modules" / "openai",
                appdata / "npm" / "node_modules" / "ollama",
            ):
                package.mkdir(parents=True)
                (package / "package.json").write_text(PRIVATE)
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", True),
                patch.dict(os.environ, {"APPDATA": str(appdata)}),
                patch("integrations.real_file", wraps=scan.real_file) as check,
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(["openai", "ollama"]))
            self.assertEqual(check.call_count, 2)

    def test_unreadable_node_sdk_paths_are_failed_not_empty(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "bin" / "node"
            package = root / "lib" / "node_modules" / "openai"
            package.mkdir(parents=True)
            marker = package / "package.json"
            marker.write_text(PRIVATE)
            real_stat = os.stat

            for denied in (root / "lib", marker):
                def refuse(path, *args, **kwargs):
                    if os.fspath(path) == os.fspath(denied):
                        raise PermissionError(PRIVATE)
                    return real_stat(path, *args, **kwargs)

                with (
                    patch("integrations.executable", return_value=str(binary)),
                    patch("integrations.WINDOWS", False),
                    patch("integrations.os.stat", side_effect=refuse),
                ):
                    result = scan.inventory(False)
                self.assertEqual(result["sources"]["node_sdks"], scan.source("failed"))
                self.assertNotIn(PRIVATE, json.dumps(result))

    def test_node_sdks_reject_directory_junctions(self):
        junction = SimpleNamespace(
            st_mode=scan.stat.S_IFDIR,
            st_file_attributes=scan.stat.FILE_ATTRIBUTE_REPARSE_POINT,
        )
        with patch("integrations.os.stat", return_value=junction) as check:
            self.assertFalse(scan.real_directory("node_modules"))
        check.assert_called_once_with("node_modules", follow_symlinks=False)

    def test_node_sdks_reject_reparse_point_package_files(self):
        for attributes, expected in (
            (0, True),
            (scan.stat.FILE_ATTRIBUTE_REPARSE_POINT, False),
        ):
            marker = SimpleNamespace(
                st_mode=scan.stat.S_IFREG,
                st_file_attributes=attributes,
            )
            with patch("integrations.os.stat", return_value=marker) as check:
                self.assertEqual(scan.real_file("package.json"), expected)
            check.assert_called_once_with("package.json", follow_symlinks=False)

    @unittest.skipIf(os.name == "nt", "symlink creation needs extra privilege")
    def test_node_sdks_check_a_folder_behind_a_linked_parent_once(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            version = root / "version"
            (version / "bin").mkdir(parents=True)
            package = version / "lib" / "node_modules" / "openai"
            package.mkdir(parents=True)
            (package / "package.json").write_text(PRIVATE)
            (root / "current").symlink_to(version, target_is_directory=True)
            binary = root / "current" / "bin" / "node"
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", False),
                patch("integrations.real_file", wraps=scan.real_file) as check,
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(["openai"]))
            self.assertEqual(check.call_count, 1)

    def test_node_sdks_check_shared_scope_once(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "bin" / "node"
            scope = root / "lib" / "node_modules" / "@openai"
            for name in ("agents", "codex-sdk"):
                package = scope / name
                package.mkdir(parents=True)
                (package / "package.json").write_text(PRIVATE)
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", False),
                patch("integrations.real_directory", wraps=scan.real_directory) as check,
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(["openai-agents", "codex"]))
            self.assertEqual(sum(call.args[0] == scope for call in check.call_args_list), 1)

    def test_node_sdks_skip_missing_module_directories_and_duplicate_prefixes(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "bin" / "node"
            target = root / "libexec" / "node"
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.os.path.realpath", return_value=str(target)),
                patch("integrations.WINDOWS", False),
                patch("integrations.real_file", wraps=scan.real_file) as check,
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(()))
                self.assertEqual(check.call_count, 0)
                package = root / "lib" / "node_modules" / "openai"
                package.mkdir(parents=True)
                (package / "package.json").write_text(PRIVATE)
                self.assertEqual(scan.node_sdks(), scan.sdks(["openai"]))
                self.assertEqual(check.call_count, 1)

    @unittest.skipIf(os.name == "nt", "symlink creation needs extra privilege")
    def test_node_sdks_never_follow_symlinked_package_or_scope_directories(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "bin" / "node"
            modules = root / "lib" / "node_modules"
            modules.mkdir(parents=True)
            outside_pkg = root / "outside-pkg"
            outside_pkg.mkdir()
            (outside_pkg / "package.json").write_text(PRIVATE)
            (modules / "openai").symlink_to(outside_pkg, target_is_directory=True)
            outside_scope = root / "outside-scope"
            (outside_scope / "codex-sdk").mkdir(parents=True)
            (outside_scope / "codex-sdk" / "package.json").write_text(PRIVATE)
            (modules / "@openai").symlink_to(outside_scope, target_is_directory=True)
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", False),
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(()))

    @unittest.skipIf(os.name == "nt", "symlink creation needs extra privilege")
    def test_node_sdks_never_stat_through_symlinked_directories(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "bin" / "node"
            modules = root / "lib" / "node_modules"
            modules.mkdir(parents=True)
            package = root / "outside-package"
            package.mkdir()
            (package / "package.json").write_text(PRIVATE)
            scope = root / "outside-scope"
            scoped = scope / "codex-sdk"
            scoped.mkdir(parents=True)
            (scoped / "package.json").write_text(PRIVATE)
            (modules / "openai").symlink_to(package, target_is_directory=True)
            (modules / "@openai").symlink_to(scope, target_is_directory=True)
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", False),
                patch("integrations.os.stat", wraps=os.stat) as stat,
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(()))
            checked = {os.fspath(call[0][0]) for call in stat.call_args_list}
            self.assertNotIn(os.fspath(modules / "openai" / "package.json"), checked)
            self.assertNotIn(os.fspath(modules / "@openai" / "codex-sdk"), checked)
            self.assertNotIn(
                os.fspath(modules / "@openai" / "codex-sdk" / "package.json"), checked
            )

        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "bin" / "node"
            outside = root / "outside-lib"
            (outside / "node_modules").mkdir(parents=True)
            (root / "lib").symlink_to(outside, target_is_directory=True)
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", False),
                patch("integrations.os.stat", wraps=os.stat) as stat,
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(()))
            checked = {os.fspath(call[0][0]) for call in stat.call_args_list}
            self.assertNotIn(os.fspath(root / "lib" / "node_modules"), checked)

    @unittest.skipIf(os.name == "nt", "symlink creation needs extra privilege")
    def test_node_sdks_never_follow_symlinked_module_directories(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = root / "bin" / "node"
            outside = root / "outside"
            (outside / "openai").mkdir(parents=True)
            (outside / "openai" / "package.json").write_text(PRIVATE)
            (root / "lib").mkdir()
            (root / "lib" / "node_modules").symlink_to(outside, target_is_directory=True)
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", False),
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(()))
            (root / "lib" / "node_modules").unlink()
            (root / "lib").rmdir()
            outside_lib = root / "outside-lib"
            (outside_lib / "node_modules" / "openai").mkdir(parents=True)
            (outside_lib / "node_modules" / "openai" / "package.json").write_text(PRIVATE)
            (root / "lib").symlink_to(outside_lib, target_is_directory=True)
            with (
                patch("integrations.executable", return_value=str(binary)),
                patch("integrations.WINDOWS", False),
            ):
                self.assertEqual(scan.node_sdks(), scan.sdks(()))

    def test_unwritable_default_temp_falls_back_to_home(self):
        real_tempdir = scan.tempfile.TemporaryDirectory
        attempts = []
        with tempfile.TemporaryDirectory() as temp:
            home = os.path.join(temp, "home")
            os.mkdir(home)

            def scratch_in_place(*args, **kwargs):
                attempts.append(kwargs["dir"])
                if kwargs["dir"] is None:
                    raise PermissionError(PRIVATE)
                return real_tempdir(*args, **kwargs)

            with (
                patch.dict(
                    os.environ,
                    {"HOME": home, "TMPDIR": "", "TEMP": "", "TMP": ""},
                ),
                patch(
                    "integrations.tempfile.TemporaryDirectory",
                    side_effect=scratch_in_place,
                ),
                patch("integrations.run_cli", return_value=b"not a supported command"),
            ):
                result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        self.assertEqual(attempts, [None, home])
        self.assertNotIn(PRIVATE, json.dumps(result))

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_cleanup_failure_does_not_discard_a_completed_scan(self):
        real_tempdir = scan.tempfile.TemporaryDirectory

        class FailedCleanup:
            def __init__(self, *args, **kwargs):
                self.scratch = real_tempdir(*args, **kwargs)
                self.name = self.scratch.name

            def __enter__(self):
                return self.scratch.__enter__()

            def __exit__(self, *exc):
                self.cleanup()

            def cleanup(self):
                self.scratch.cleanup()
                raise PermissionError(PRIVATE)

        with (
            patch("integrations.tempfile.TemporaryDirectory", FailedCleanup),
            patch("integrations.run_cli", return_value=b"not a supported command"),
        ):
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        self.assertNotIn(PRIVATE, json.dumps(result))

    def test_malformed_runtime_is_reported_instead_of_a_traceback(self):
        with tempfile.TemporaryDirectory() as temp:
            copy = Path(temp) / "integrations.py"
            copy.write_bytes((ROOT / "integrations.py").read_bytes())
            (Path(temp) / "runtime.py").write_bytes(b"def broken(:\n")
            result = subprocess.run(
                [sys.executable, "-I", "-S", str(copy)],
                capture_output=True,
                cwd=temp,
                check=False,
                timeout=12,
            )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, b"")
        self.assertNotIn(b"Traceback", result.stderr)
        self.assertEqual(
            result.stderr.decode("utf-8").splitlines(),
            [
                "Integration inventory unavailable (SyntaxError). "
                "Restore runtime.py beside integrations.py, then run integrations.py again."
            ],
        )

    def test_missing_runtime_is_reported_instead_of_a_traceback(self):
        with tempfile.TemporaryDirectory() as temp:
            copy = Path(temp) / "integrations.py"
            copy.write_bytes((ROOT / "integrations.py").read_bytes())
            result = subprocess.run(
                [sys.executable, "-I", "-S", str(copy)],
                capture_output=True,
                cwd=temp,
                check=False,
                timeout=12,
            )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, b"")
        self.assertNotIn(b"Traceback", result.stderr)
        self.assertEqual(
            result.stderr.decode("utf-8").splitlines(),
            [
                "Integration inventory unavailable (FileNotFoundError). "
                "Restore runtime.py beside integrations.py, then run integrations.py again."
            ],
        )


FAKE = (
    "#!"
    + sys.executable
    + """
import os, sys, json
assert os.environ["HOME"] != os.getcwd()
assert not set(os.environ) & {"OPENAI_API_KEY","CLAUDE_CODE_OAUTH_TOKEN","CLOAK","MCP_AUTH",
                              "CODEX_HOME","NODE_OPTIONS","PYTHONPATH"}
print("PRIVATE_METADATA", file=sys.stderr)
codex = sys.argv[0].endswith("/codex")
args = sys.argv[1:]
if args == ["--help"]:
    if codex:
        print("  app-server   Run app server")
        print("  plugin   Manage")
    else:
        print("  plugin|plugins    Manage")
elif args == ["plugin","list","--help"] and not codex:
    print("  --json   Show installed")
elif args == ["plugin","list","--json"] and not codex:
    print(json.dumps([{"id":"notion@PRIVATE_METADATA","enabled":True}]))
elif args == ["app-server"] and codex:
    for method in ["initialize","initialized","app/installed","plugin/installed","mcpServerStatus/list"]:
        request = json.loads(input())
        assert request["method"] == method
        if method == "initialized":
            continue
        result = {
            "initialize":{"userAgent":"PRIVATE_METADATA"},
            "app/installed":{"apps":[{"id":"PRIVATE_METADATA","runtimeName":"Gmail",
                                      "enabled":True,"callable":True}]},
            "plugin/installed":{"marketplaces":[{"name":"PRIVATE_METADATA","plugins":[
                {"name":"figma","installed":True,"enabled":False}]}]},
            "mcpServerStatus/list":{"data":[{"name":"github","tools":{},"authStatus":"unsupported"}],
                                    "nextCursor":None},
        }[method]
        print(json.dumps({"id":request["id"], "result":result}), flush=True)
else:
    raise AssertionError()
"""
)


if __name__ == "__main__":
    unittest.main()
