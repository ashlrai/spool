"""Inventory-only probes against fake local CLIs and documented response shapes."""

from concurrent.futures import TimeoutError as FutureTimeout
from contextlib import redirect_stderr, redirect_stdout
import io
import json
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
            ("GoogleMaps", "google-maps"),
            ("MicrosoftSharePoint", "microsoft-sharepoint"),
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

    def test_inventory_timeout_covers_cli_lookups(self):
        from concurrent.futures import Future

        # Let the wait expire with every job still pending.
        with (
            patch("integrations.background", side_effect=lambda *args: Future()),
            patch("integrations.wait"),
            patch("integrations.executable", return_value=None) as lookup,
        ):
            sources = scan.inventory(False)["sources"]
        lookup.assert_not_called()
        self.assertEqual(sources, {key: scan.source("failed") for key in SOURCES})

    def test_failed_cli_lookup_preserves_other_inventory_sources(self):
        def lookup(name, path):
            if name == "codex":
                raise PermissionError(PRIVATE)
            return "/binary" if name == "claude" else None

        python = scan.sdks(["openai"])
        with (
            patch("integrations.executable", side_effect=lookup),
            patch("integrations.python_sdks", return_value=python),
        ):
            sources = scan.inventory(False)["sources"]
        self.safe(sources)
        for key in ("codex_apps", "codex_plugins", "codex_mcp"):
            self.assertEqual(sources[key], scan.source("failed"))
        self.assertEqual(sources["claude_plugins"], scan.source("offline"))
        self.assertEqual(sources["python_sdks"], python)
        self.assertEqual(sources["node_sdks"], scan.source("missing"))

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

    def test_python_sdk_scan_fails_when_a_site_path_is_a_file(self):
        real_scandir = os.scandir
        with tempfile.TemporaryDirectory() as temp:
            marker = Path(temp) / "site-packages"
            marker.write_text(PRIVATE)

            def scan_paths(path):
                if os.fspath(path) == os.fspath(marker):
                    raise NotADirectoryError()
                return real_scandir(path)

            for failing in (marker, marker.parent / "missing"):
                expected = scan.source("failed" if failing == marker else "ok")
                with (
                    patch("integrations.executable", return_value=None),
                    patch("integrations.sysconfig.get_path", return_value=os.fspath(failing)),
                    patch("integrations.site.getusersitepackages", return_value=os.fspath(failing)),
                    patch("integrations.site.getsitepackages", return_value=[]),
                    patch("integrations.os.scandir", side_effect=scan_paths if failing == marker else real_scandir),
                ):
                    for windows in (False, True):
                        with patch("integrations.WINDOWS", windows):
                            result = scan.inventory(False)
                        self.assertEqual(result["sources"]["python_sdks"], expected)

    def test_python_sdks_with_no_global_site_locations(self):
        with tempfile.TemporaryDirectory() as temp:
            (Path(temp) / "openai-1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=None),
                patch("integrations.site.getsitepackages", return_value=None),
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))

    def test_python_sdks_ignore_pythonuserbase_in_isolated_mode(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            custom = root / "custom"
            standard = root / "standard"
            (custom / "openai-1.dist-info").mkdir(parents=True)
            (standard / "anthropic-1.dist-info").mkdir(parents=True)
            missing = root / "missing"

            def user_site():
                if "PYTHONUSERBASE" in os.environ:
                    return str(custom)
                return str(standard)

            with (
                patch.dict(os.environ, {"PYTHONUSERBASE": str(custom)}),
                patch("integrations.site.getusersitepackages", side_effect=user_site),
                patch("integrations.sysconfig.get_path", return_value=str(missing)),
                patch("integrations.site.getsitepackages", return_value=[]),
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["anthropic"]))
                self.assertEqual(os.environ["PYTHONUSERBASE"], str(custom))

    def test_isolated_user_site_ignores_cached_site_values(self):
        with tempfile.TemporaryDirectory() as temp:
            custom = str(Path(temp) / "custom")
            with (
                patch.dict(os.environ, {"PYTHONUSERBASE": custom}),
                patch("integrations.site.USER_BASE", custom),
                patch("integrations.site.USER_SITE", custom),
            ):
                self.assertNotEqual(scan.isolated_user_site(), custom)
                self.assertEqual(scan.site.USER_BASE, custom)
                self.assertEqual(scan.site.USER_SITE, custom)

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
            # Windows needs the junction tag for the root and three SDK candidates.
            self.assertEqual(stat.call_count, 4 if scan.WINDOWS else 0)

    def test_python_sdk_scans_stop_at_the_inventory_deadline(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "openai-1.dist-info").mkdir()
            (root / "anthropic-1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.time.monotonic", side_effect=[0.0, 0.0, 1.0, 1.0]),
            ):
                with self.assertRaises(ValueError):
                    scan.python_sdks(0.5)

    def test_inventory_passes_its_deadline_to_python_sdk_scans(self):
        with (
            patch("integrations.python_sdks", return_value=scan.sdks(())) as python_scan,
            patch("integrations.executable", return_value=None),
        ):
            scan.inventory(False)
        python_scan.assert_called_once()
        self.assertIsInstance(python_scan.call_args[0][0], float)

    def test_windows_sdk_scans_skip_paths_relative_to_the_current_drive(self):
        from pathlib import PureWindowsPath

        site_dir = r"C:\Python\Lib\site-packages"
        binary = r"C:\nodejs\node.exe"
        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.Path", PureWindowsPath),
            patch("integrations.os.path.isabs", return_value=True),
            patch("integrations.sysconfig.get_path", return_value=site_dir),
            patch("integrations.site.getusersitepackages", return_value=r"\site-packages"),
            patch("integrations.site.getsitepackages", return_value=[]),
            patch("integrations.executable", return_value=binary),
            patch("integrations.os.path.realpath", return_value=binary),
            patch.dict(os.environ, APPDATA=r"\AppData"),
            patch("integrations.os.stat", side_effect=FileNotFoundError) as check,
        ):
            self.assertEqual(scan.python_sdks(), scan.sdks(()))
            check.assert_called_once_with(site_dir, follow_symlinks=False)
            check.reset_mock()
            self.assertEqual(scan.node_sdks(), scan.sdks(()))
            check.assert_called_once_with(PureWindowsPath(binary).parent, follow_symlinks=False)

    def test_python_sdks_skip_windows_junctions_at_sites_and_markers(self):
        tag = 0xA0000003
        junction = SimpleNamespace(st_mode=scan.stat.S_IFDIR, st_reparse_tag=tag)
        with tempfile.TemporaryDirectory() as temp:
            (Path(temp) / "openai-1.dist-info").mkdir()
            directory = os.stat(temp)
            with (
                patch("integrations.WINDOWS", True),
                patch("integrations.stat.IO_REPARSE_TAG_MOUNT_POINT", tag, create=True),
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.os.stat", return_value=junction) as check,
                patch("integrations.os.scandir", wraps=os.scandir) as scandir,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(()))
                scandir.assert_not_called()
                check.side_effect = [directory, junction]
                self.assertEqual(scan.python_sdks(), scan.sdks(()))
                scandir.assert_called_once_with(str(Path(temp)))
                check.side_effect = [directory, directory]
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))

    def test_python_sdks_scan_paths_with_internal_dots_and_repeated_separators_once(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp) / "site-packages"
            (root / "openai-1.dist-info").mkdir(parents=True)
            dotted = os.path.join(temp, ".", root.name)
            repeated = temp + os.sep * 2 + root.name
            with (
                patch("integrations.sysconfig.get_path", return_value=str(root)),
                patch("integrations.site.getusersitepackages", return_value=dotted),
                patch("integrations.site.getsitepackages", return_value=[repeated]),
                patch("integrations.os.scandir", wraps=os.scandir) as scandir,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))
            self.assertEqual(scandir.call_count, 1)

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

    def test_python_sdks_skip_version_searches_for_unrelated_packages(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for name in scan.PYTHON:
                package = name.replace("_", "-").upper()
                (root / f"{package}-1.dist-info").mkdir()
            for i in range(80):
                (root / f"pkg_{i}-1.dist-info").mkdir()
            for i in range(80):
                (root / f"openai-extra_{i}-1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.re.search", wraps=scan.re.search) as search,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(scan.PYTHON.values()))
            self.assertEqual(search.call_count, len(scan.PYTHON))

    def test_python_sdks_skip_prefix_checks_for_unrelated_packages(self):
        comparisons = []

        class Name(str):
            def lower(self):
                return Name(super().lower())

            def startswith(self, prefix):
                if str.startswith(self, "pkg_"):
                    comparisons.append(len(prefix) if isinstance(prefix, tuple) else 1)
                return super().startswith(prefix)

        class Entries(list):
            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

        def entry(name, marker=False):
            return SimpleNamespace(
                name=Name(name),
                path=name,
                is_dir=lambda follow_symlinks=False, marker=marker: marker,
            )

        files = [entry("openai-1.dist-info", marker=True)]
        files.extend(entry(f"pkg_{i}-1.dist-info") for i in range(3))
        with tempfile.TemporaryDirectory() as temp:
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.WINDOWS", False),
                patch("integrations.os.scandir", return_value=Entries(files)),
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))
        self.assertEqual(sum(comparisons), 0)

    def test_python_sdks_skip_error_handlers_for_unrelated_packages(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "openai-1.dist-info").mkdir()
            for i in range(32):
                (root / f"pkg_{i}-1.dist-info").mkdir()
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.suppress", wraps=scan.suppress) as guard,
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))
            self.assertEqual(guard.call_count, 1)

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

    def test_python_sdks_skip_full_name_lowercasing_for_other_site_entries(self):
        lowered = []

        class Name(str):
            def lower(self):
                lowered.append(self)
                return super().lower()

        class Entries(list):
            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

        def entry(name, marker=False):
            return SimpleNamespace(
                name=Name(name),
                path=name,
                is_dir=lambda follow_symlinks=False, marker=marker: marker,
            )

        files = [entry("openai-1.dist-info", marker=True)]
        files.extend(entry(f"package_{i}.py") for i in range(32))
        with tempfile.TemporaryDirectory() as temp:
            with (
                patch("integrations.sysconfig.get_path", return_value=temp),
                patch("integrations.site.getusersitepackages", return_value=temp),
                patch("integrations.site.getsitepackages", return_value=[]),
                patch("integrations.WINDOWS", False),
                patch("integrations.os.scandir", return_value=Entries(files)),
            ):
                self.assertEqual(scan.python_sdks(), scan.sdks(["openai"]))
        full = [name for name in lowered if len(name) > len(".dist-info")]
        self.assertEqual(full, ["openai-1.dist-info"])

    def test_codex_releases_large_replies_before_the_next_read(self):
        import tracemalloc

        large = "x" * 1_000_000
        child = wire(
            {"method": "status", "params": {"message": large}},
            response(2, apps=[dict(APP, path=large)]),
            response(3, marketplaces=[{"plugins": [dict(CODEX_PLUGIN, version=large)]}]),
            page(4, cursor="first"),
            page(5, dict(SERVER, tools={PRIVATE: {"description": large}}), cursor=PRIVATE),
            page(6, dict(SERVER, name="github")),
        )
        found = {}
        readline = child.stdout.readline

        def read(size):
            # Count live bytes between replies, excluding the input and decoding peaks.
            current, _ = tracemalloc.get_traced_memory()
            self.assertLess(current - baseline, len(large) // 10)
            return readline(size)

        with patch.object(child.stdout, "readline", read):
            tracemalloc.start()
            try:
                baseline, _ = tracemalloc.get_traced_memory()
                scan.server(child, found)
            finally:
                tracemalloc.stop()
        self.safe(found)
        self.assertEqual(
            {key: [item["id"] for item in src["items"]] for key, src in found.items()},
            {
                "codex_apps": ["google-drive"],
                "codex_plugins": ["figma"],
                "codex_mcp": ["github", "slack"],
            },
        )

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
        self.assertEqual(requests[2]["params"], {"forceRefresh": True})
        self.assertEqual(requests[3]["params"], {})
        self.assertEqual(requests[4]["params"], {"detail": "toolsAndAuthOnly", "limit": 160})
        self.assertEqual(requests[5]["params"], dict(requests[4]["params"], cursor=PRIVATE))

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

    def test_apps_resolve_each_distinct_name_once_per_row(self):
        rows = [
            dict(APP, id="Google Drive"),
            dict(APP, runtimeName=PRIVATE),
            dict(id="gdrive", enabled=True, callable=False),
        ] * 8
        with patch("integrations.label", wraps=scan.label) as resolve:
            result = scan.collect(rows, scan.app)
        self.assertEqual(resolve.call_count, len(rows))
        self.assertEqual(result["other"], 8)
        self.assertEqual(
            result["items"], [scan.item("google-drive", enabled=True, callable=False)]
        )

    def test_apps_read_each_flag_once_per_known_row(self):
        reads = []

        class Row(dict):
            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        rows = [Row(APP), Row(APP, enabled=False)] * 8
        result = scan.collect(rows, scan.app)
        for flag in ("enabled", "callable"):
            self.assertEqual(reads.count(flag), len(rows))
        self.assertEqual(result["items"], [scan.item("google-drive", callable=False)])

    def test_unknown_apps_with_invalid_fields_do_not_discard_the_catalog(self):
        rows = [
            APP,
            dict(runtimeName="Google Drive"),
            dict(APP, id=PRIVATE, runtimeName=PRIVATE, enabled="yes", callable=1),
            {},
            dict(id=None, runtimeName=PRIVATE),
            dict(id=1, runtimeName=PRIVATE),
        ]
        result = scan.collect(rows, scan.app)
        self.assertEqual(result["other"], 5)
        self.assertEqual(
            result["items"], [scan.item("google-drive", enabled=True, callable=False)]
        )

    def test_merge_looks_up_each_label_once_per_record(self):
        lookups = 0

        class Label(str):
            def __hash__(self):
                nonlocal lookups
                lookups += 1
                return super().__hash__()

        known = {}
        key = Label("canva")
        flags = [True, False] * 16
        for enabled in flags:
            scan.merge(known, scan.item(key, enabled=enabled))
        self.assertEqual(lookups, len(flags))
        self.assertEqual(known, {"canva": scan.item("canva")})

    def test_unknown_rows_do_not_allocate_placeholder_items(self):
        apps = [dict(APP, id=PRIVATE, runtimeName=PRIVATE) for _ in range(32)]
        servers = [dict(SERVER, name=PRIVATE) for _ in range(32)]
        plugins = [dict(id=PRIVATE + "@market", enabled=True) for _ in range(32)]
        plugins += [{}, dict(id=None), dict(id=1)]
        with patch("integrations.item", wraps=scan.item) as build:
            self.assertEqual(scan.collect(apps, scan.app), {"state": "ok", "items": [], "other": 32})
            self.assertEqual(
                scan.collect(servers, scan.mcp), {"state": "ok", "items": [], "other": 32}
            )
            self.assertEqual(
                scan.claude_plugins(json.dumps(plugins).encode()),
                {"state": "ok", "items": [], "other": 35},
            )
        self.assertEqual(build.call_count, 0)

    def test_canonical_labels_do_not_scan_every_row_with_a_regex(self):
        rows = [dict(SERVER, name="slack") for _ in range(32)]
        with patch("integrations.re.sub", wraps=scan.re.sub) as substitute:
            for row in rows:
                scan.mcp(row)
        self.assertEqual(substitute.call_count, 0)

    def test_non_canonical_labels_do_not_scan_every_row_with_a_regex(self):
        names = ["Google Drive", "phantom_secrets_mcp", "GitHub", PRIVATE] * 8
        with patch("integrations.re.sub", wraps=scan.re.sub) as substitute:
            resolved = [scan.label(name) for name in names]
        self.assertEqual(substitute.call_count, 0)
        self.assertEqual(resolved[:4], ["google-drive", "phantom-secrets", "github", None])

    def test_labels_normalize_case_and_separators_in_one_pass(self):
        passes = []

        class Name(str):
            def lower(self):
                passes.append(self)
                return Name(super().lower())

            def translate(self, table):
                passes.append(self)
                return Name(super().translate(table))

        for alias, expected in scan.ALIASES.items():
            passes.clear()
            name = Name(alias.upper().replace("-", "_"))
            self.assertEqual(scan.label(name), expected)
            self.assertEqual(len(passes), 1, name)

    def test_mcp_reads_each_field_once_per_known_row(self):
        reads = []

        class Row(dict):
            def get(self, key, default=None):
                reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        rows = [Row(SERVER) for _ in range(16)]
        for row in rows:
            scan.mcp(row)
        for field in ("name", "tools", "toolsError", "runtimeStatus", "authStatus"):
            self.assertEqual(reads.count(field), len(rows))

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
            page(4, dict(SERVER, name=PRIVATE, tools=[]), SERVER, cursor=PRIVATE),
            page(5, {}, dict(name=None), dict(name=1)),
        )
        found = {}
        scan.server(child, found)
        self.safe(found)
        self.assertEqual(
            found["codex_mcp"],
            {
                "state": "ok",
                "items": [scan.item("slack", reachable=True, tools=1)],
                "other": 4,
            },
        )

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

    def test_mcp_does_not_read_past_the_reply_budget_for_a_newline(self):
        child = wire(response(2, apps=[]), response(3, marketplaces=[]), page(4, SERVER))
        found = {}
        with patch("integrations.LIMIT", len(child.stdout.getvalue()) - 1):
            with self.assertRaises(ValueError):
                scan.server(child, found)
        self.assertEqual(child.stdout.read(), b"\n")
        self.assertEqual(list(found), ["codex_apps", "codex_plugins"])

    def test_mcp_stops_reading_when_a_notification_exhausts_the_reply_budget(self):
        child = wire(response(2, apps=[]), response(3, marketplaces=[]), {"method": "status"})
        frames = child.stdout.getvalue()
        child.stdout = io.BytesIO(frames + b"{")
        found = {}
        with patch("integrations.LIMIT", len(frames)), self.assertRaises(ValueError):
            scan.server(child, found)
        self.assertEqual(child.stdout.read(), b"{")
        self.assertEqual(list(found), ["codex_apps", "codex_plugins"])

    def test_mcp_listing_stops_at_the_reply_byte_limit(self):
        child = wire(
            response(2, apps=[]),
            response(3, marketplaces=[]),
            page(4, SERVER, cursor=PRIVATE),
        )
        found = {}
        with patch("integrations.LIMIT", len(child.stdout.getvalue())):
            with self.assertRaises(ValueError):
                scan.server(child, found)
        self.assertEqual(list(found), ["codex_apps", "codex_plugins"])
        self.assertNotIn(PRIVATE.encode(), child.stdin.getvalue())
        requests = list(map(json.loads, child.stdin.getvalue().splitlines()))
        self.assertEqual([r["method"] for r in requests].count("mcpServerStatus/list"), 1)

    def test_mcp_skips_rows_when_a_limit_blocks_the_next_page(self):
        for pages, spare_bytes in [(2, 1024), (3, 0)]:
            child = wire(
                response(2, apps=[APP]),
                response(3, marketplaces=[]),
                page(4, SERVER, cursor="first"),
                page(5, *([SERVER] * 160), cursor=PRIVATE),
            )
            found = {}
            with (
                patch("integrations.MAX_PAGES", pages),
                patch("integrations.LIMIT", len(child.stdout.getvalue()) + spare_bytes),
                patch("integrations.mcp", wraps=scan.mcp) as project,
            ):
                with self.assertRaises(ValueError):
                    scan.server(child, found)
            self.assertEqual(project.call_count, 1)
            self.assertEqual(list(found), ["codex_apps", "codex_plugins"])
            self.safe(found)

    def test_mcp_skips_rows_when_the_cursor_repeats(self):
        child = wire(
            response(2, apps=[APP]),
            response(3, marketplaces=[]),
            page(4, SERVER, cursor=PRIVATE),
            page(5, *([SERVER] * 160), cursor=PRIVATE),
        )
        found = {}
        with patch("integrations.mcp", wraps=scan.mcp) as project:
            with self.assertRaises(ValueError):
                scan.server(child, found)
        self.assertEqual(project.call_count, 1)
        self.assertEqual(list(found), ["codex_apps", "codex_plugins"])
        self.safe(found)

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

    def test_malformed_app_errors_do_not_stop_plugin_and_mcp_checks(self):
        for frame in [
            dict(id=2, error=PRIVATE),
            dict(id=2, error=dict(code=-32601), result=dict(apps=[APP])),
        ]:
            child = wire(frame, response(3, marketplaces=[]), page(4, SERVER))
            found = {}
            scan.server(child, found)
            self.safe(found)
            self.assertEqual(found["codex_apps"], scan.source("failed"))
            for key in ["codex_plugins", "codex_mcp"]:
                self.assertEqual(found[key]["state"], "ok")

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

    def test_plugins_read_the_enabled_flag_once_per_known_row(self):
        reads = []

        class Row(dict):
            def get(self, key, default=None):
                reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        rows = [Row(enabled=True), Row(enabled=False)] * 8
        for row in rows:
            scan.plugin("canva", row)
        self.assertEqual(reads.count("enabled"), len(rows))

    def test_codex_plugins_read_the_name_once_per_known_row(self):
        reads = []

        class Row(dict):
            def get(self, key, default=None):
                reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        rows = [Row(CODEX_PLUGIN), Row(CODEX_PLUGIN, enabled=True)] * 8
        result = scan.codex_plugins({"marketplaces": [{"plugins": rows}]})
        self.assertEqual(reads.count("name"), len(rows))
        self.assertEqual(result["items"], [scan.item("figma")])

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

    def test_the_own_parts_of_claude_code_are_no_plugins(self):
        fresh = [dict(id=name + "@builtin", enabled=True) for name in ("agents", "canva", "tasks")]
        mine = dict(id="canva@somewhere", enabled=False)
        for rows, items in ((fresh, []), ([*fresh, mine], [scan.item("canva", enabled=False)])):
            self.assertEqual(scan.claude_plugins(json.dumps(rows).encode()),
                             {"state": "ok", "items": items, "other": 0})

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
            (dict(id=3), "failed"),
            (dict(id=3, result=None), "failed"),
            (dict(id=3, result=[PRIVATE]), "failed"),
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
        half = scan.MAX_ROWS // 2
        single = {"marketplaces": [{"plugins": [unknown] * scan.MAX_ROWS}]}
        multiple = {
            "marketplaces": [
                {"plugins": [unknown] * half},
                {"plugins": [unknown] * half},
            ]
        }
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
            multiple_result = scan.codex_plugins(multiple)
            _, multiple_peak = tracemalloc.get_traced_memory()
            tracemalloc.reset_peak()
            with self.assertRaises(ValueError):
                scan.codex_plugins(overflow)
            _, overflow_peak = tracemalloc.get_traced_memory()
        finally:
            tracemalloc.stop()
        self.assertEqual(result, {"state": "ok", "items": [], "other": scan.MAX_ROWS})
        self.assertEqual(
            multiple_result, {"state": "ok", "items": [], "other": scan.MAX_ROWS}
        )
        self.assertLess(single_peak, scan.MAX_ROWS * 2)
        self.assertLess(multiple_peak, scan.MAX_ROWS * 2)
        self.assertLess(overflow_peak, scan.MAX_ROWS * 2)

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
            json.dumps([{"id": "agents@builtin"}] * (scan.MAX_ROWS + 1)).encode(),
        ]:
            with self.assertRaises(ValueError):
                scan.claude_plugins(raw)
        with self.assertRaises(ValueError):
            scan.codex_plugins(
                {"marketplaces": [{"plugins": [dict(CODEX_PLUGIN, installed=False)]}]}
            )
        with patch("integrations.LIMIT", 8), self.assertRaises(ValueError):
            scan.claude_plugins(b'[{"id":"github"}]')

    def test_claude_plugins_skip_lookups_beyond_the_longest_alias(self):
        longest = max(scan.ALIASES, key=len)
        rows = [dict(id=f"{longest}{i}@{PRIVATE}") for i in range(32)]
        rows.append(dict(id=longest + "@" + PRIVATE, enabled=True))
        with patch("integrations.ALIASES", wraps=scan.ALIASES) as aliases:
            result = scan.claude_plugins(json.dumps(rows).encode())
        self.assertEqual(aliases.get.call_count, 1)
        expected = scan.item(scan.ALIASES[longest], enabled=True)
        self.assertEqual(result, {"state": "ok", "items": [expected], "other": 32})

    def test_claude_plugins_do_not_copy_long_names_or_marketplaces(self):
        import tracemalloc

        large = "x" * 1_000_000
        rows = [dict(id="canva@" + large, enabled=True), dict(id=large + "@market")]
        # Count only allocations made after JSON decoding.
        with patch("integrations.decode", return_value=rows):
            tracemalloc.start()
            try:
                current, _ = tracemalloc.get_traced_memory()
                tracemalloc.reset_peak()
                result = scan.claude_plugins(b"[]")
                _, peak = tracemalloc.get_traced_memory()
            finally:
                tracemalloc.stop()
        self.assertLess(peak - current, len(large) // 10)
        self.assertEqual(
            result, {"state": "ok", "items": [scan.item("canva", enabled=True)], "other": 1}
        )

    def test_claude_plugins_do_not_stringify_non_string_ids(self):
        import tracemalloc

        large = "x" * 1_000_000
        rows = [
            dict(id="canva@market", enabled=True),
            dict(id="agents@builtin", enabled=True),
            dict(id={"data": large}),
        ]
        # Count only allocations made after JSON decoding.
        with patch("integrations.decode", return_value=rows):
            tracemalloc.start()
            try:
                current, _ = tracemalloc.get_traced_memory()
                tracemalloc.reset_peak()
                result = scan.claude_plugins(b"[]")
                _, peak = tracemalloc.get_traced_memory()
            finally:
                tracemalloc.stop()
        self.assertLess(peak - current, len(large) // 10)
        self.assertEqual(
            result, {"state": "ok", "items": [scan.item("canva", enabled=True)], "other": 1}
        )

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

    def test_codex_plugins_count_rows_without_a_string_name_as_other(self):
        codex = {
            "marketplaces": [
                {
                    "name": PRIVATE,
                    "plugins": [
                        CODEX_PLUGIN,
                        {"installed": True},
                        dict(CODEX_PLUGIN, name=None),
                        dict(CODEX_PLUGIN, name=1),
                    ],
                }
            ]
        }
        result = scan.codex_plugins(codex)
        self.safe({"codex": result})
        self.assertEqual(
            result,
            {"state": "ok", "items": [scan.item("figma", enabled=False)], "other": 3},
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
        with (
            patch("integrations.inventory") as inventory,
            redirect_stderr(err),
            redirect_stdout(out),
        ):
            self.assertEqual(scan.main([PRIVATE]), 2)
        inventory.assert_not_called()
        self.assertNotIn(PRIVATE, err.getvalue())
        self.assertEqual(
            err.getvalue(),
            "Unknown arguments. Run python3 -I -S integrations.py to check local SDKs only. "
            "Add --refresh to also ask local CLIs for metadata.\n",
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
    def test_claude_plugin_permission_error_skips_the_extra_help_check(self):
        replies = [b"  plugin\n", PermissionError(PRIVATE), b"  --all\n"]
        with patch("integrations.run_cli", side_effect=replies) as cli:
            result = scan.scan("claude", "/binary", ["claude_plugins"], 1)
        self.assertEqual(result["claude_plugins"], scan.source("failed"))
        self.assertEqual(cli.call_count, 2)
        self.assertNotIn(PRIVATE, json.dumps(result))

    def test_missing_stderr_keeps_stdout_for_json(self):
        out = io.StringIO()
        with (
            redirect_stdout(out),
            redirect_stderr(None),
            patch("integrations.inventory", return_value={}) as inventory,
        ):
            self.assertEqual(scan.main([PRIVATE]), 2)
            self.assertEqual(out.getvalue(), "")
            broken = io.StringIO()
            broken.close()
            with redirect_stderr(broken):
                self.assertEqual(scan.main([PRIVATE]), 2)
            self.assertEqual(scan.main(["--refresh"]), 0)
            with patch.object(out, "write", side_effect=OSError(PRIVATE)):
                self.assertEqual(scan.main([]), 1)
            inventory.side_effect = RuntimeError(PRIVATE)
            self.assertEqual(scan.main([]), 1)
        self.assertEqual(out.getvalue(), "{}\n")

    def test_missing_stdout_skips_the_inventory(self):
        closed = io.StringIO()
        closed.close()
        detached = io.TextIOWrapper(io.BytesIO(), encoding="utf-8")
        detached.detach().close()
        with (
            open(os.devnull, "r", encoding="utf-8") as read_only,
            patch("integrations.inventory", return_value={}) as inventory,
        ):
            for out in (None, closed, read_only, detached):
                with redirect_stdout(out), redirect_stderr(io.StringIO()) as err:
                    self.assertEqual(scan.main(["--refresh"]), 1)
                self.assertIn("Redirect stdout to a writable file and retry.", err.getvalue())
        inventory.assert_not_called()

    def test_inventory_output_errors_suggest_a_writable_destination(self):
        for method, effect in [
            ("write", OSError(PRIVATE)),
            ("flush", OSError(PRIVATE)),
            ("write", lambda text: 1),
        ]:
            out, err = io.StringIO(), io.StringIO()
            with (
                patch("integrations.inventory", return_value={}) as inventory,
                patch.object(out, method, side_effect=effect),
                redirect_stderr(err),
                redirect_stdout(out),
            ):
                self.assertEqual(scan.main(["--refresh"]), 1)
            inventory.assert_called_once_with(True)
            self.assertEqual(
                err.getvalue(),
                "Could not write the integration inventory. "
                "Redirect stdout to a writable file and retry.\n",
            )

    def test_unavailable_inventory_message_tells_caller_what_to_do_next(self):
        for args, expected in [
            (["--refresh"], "Retry without --refresh to check local SDKs only."),
            (
                [],
                "From the adapters directory, run python3 -I -S integrations.py "
                "to retry the local SDK check in isolated mode.",
            ),
        ]:
            out, err = io.StringIO(), io.StringIO()
            with (
                patch("integrations.inventory", side_effect=RuntimeError(PRIVATE)),
                redirect_stderr(err),
                redirect_stdout(out),
            ):
                self.assertEqual(scan.main(args), 1)
            self.assertNotIn(PRIVATE, err.getvalue())
            self.assertEqual(err.getvalue(), f"Integration inventory unavailable. {expected}\n")
            self.assertEqual(out.getvalue(), "")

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
    def test_working_claude_starts_twice_and_only_failures_ask_for_options(self):
        plugins = json.dumps([{"id": "canva@" + PRIVATE, "enabled": True}]).encode()
        for failure, options, state, starts in [
            (False, b"  --json   Print\n", "ok", 2),
            (True, b"  --all   List every scope\n", "unsupported", 3),
            (True, b"  --json   Print\n", "failed", 3),
            (True, b"  -j,--json   Print\n", "failed", 3),
            (True, b"  -j --json   Print\n", "failed", 3),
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
    def test_scan_releases_the_help_text_before_the_cli_answers(self):
        import tracemalloc

        large = b"#" * 1_000_000
        held = []

        def fake_run(command, cwd, env, deadline, found=None):
            args = command[1:]
            if args == ["--help"]:
                # A fresh reply each time, so only the scan can keep it alive.
                return b"  app-server   Run app server\n  plugin   Manage\n" + large
            held.append(tracemalloc.get_traced_memory()[0])
            return b"[]"

        for cli, keys in (("codex", ["codex_apps"]), ("claude", ["claude_plugins"])):
            with patch("integrations.run_cli", side_effect=fake_run) as calls:
                tracemalloc.start()
                try:
                    baseline, _ = tracemalloc.get_traced_memory()
                    scan.scan(cli, "/binary", keys, 1)
                finally:
                    tracemalloc.stop()
            self.assertEqual(calls.call_count, 2)
            self.assertEqual(len(held), 1)
            # The help reply must not sit beside the next command's reply.
            self.assertLess(held.pop() - baseline, len(large) // 10)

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
        self.assertEqual(result["claude_plugins"], scan.source("failed"))
        self.assertEqual(cli.call_count, 2)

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

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_refresh_with_home_skips_expanduser(self):
        with (
            patch("integrations.os.path.expanduser", side_effect=AssertionError) as expand,
            patch("integrations.run_cli", return_value=b"not a supported command") as cli,
        ):
            result = scan.scan("codex", "/binary", ["codex_plugins"], 1)
        self.assertEqual(result["codex_plugins"], scan.source("unsupported"))
        expand.assert_not_called()
        self.assertEqual(cli.call_count, 1)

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

    def test_windows_refresh_requires_a_fully_qualified_home(self):
        from pathlib import PureWindowsPath

        profile = r"C:\Users\me"
        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.Path", PureWindowsPath),
            patch("integrations.os.path.isabs", return_value=True),
            patch.dict(os.environ, HOME=r"\home", USERPROFILE=profile, SYSTEMROOT=r"C:\Windows"),
            patch("integrations.run_cli", return_value=b"") as cli,
        ):
            scan.scan("codex", "/binary", ["codex_apps"], 1, r"C:\tools")
            env = cli.call_args[0][2]
            self.assertEqual(env["HOME"], profile)
            self.assertEqual(env["USERPROFILE"], profile)
            os.environ["USERPROFILE"] = r"\profile"
            result = scan.scan("codex", "/binary", ["codex_apps"], 1, r"C:\tools")
        self.assertEqual(result["codex_apps"], scan.source("failed"))
        self.assertEqual(cli.call_count, 1)

    def test_windows_refresh_requires_a_fully_qualified_systemroot(self):
        from pathlib import PureWindowsPath

        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.Path", PureWindowsPath),
            patch.dict(os.environ, HOME=r"C:\Users\me"),
            patch("integrations.run_cli", return_value=b"") as cli,
        ):
            for root in ("", "Windows", "C:Windows", r"\Windows"):
                os.environ["SYSTEMROOT"] = root
                result = scan.scan("codex", "/binary", ["codex_apps"], 1, r"C:\tools")
                self.assertEqual(result["codex_apps"], scan.source("failed"), root)
            cli.assert_not_called()
            os.environ["SYSTEMROOT"] = r"D:\Windows"
            scan.scan("codex", "/binary", ["codex_apps"], 1, r"C:\tools")
        self.assertEqual(cli.call_args[0][2]["SYSTEMROOT"], r"D:\Windows")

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

    def test_windows_search_path_skips_entries_relative_to_the_current_drive(self):
        from pathlib import PureWindowsPath

        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.Path", PureWindowsPath),
            patch("integrations.os.pathsep", ";"),
            # Older Windows versions of Python consider all these paths absolute.
            patch("integrations.os.path.isabs", return_value=True),
            patch.dict(os.environ, {"PATH": r"\bin;C:\tools"}),
            patch("integrations.os.defpath", r"/bin;\\server\share\tools"),
        ):
            self.assertEqual(scan.search_path(), r"C:\tools")
            os.environ.pop("PATH")
            self.assertEqual(scan.search_path(), r"\\server\share\tools")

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

    def test_inventory_filters_an_empty_resolved_path_once(self):
        with (
            patch.dict(os.environ, {"PATH": "."}),
            patch("integrations.os.defpath", "."),
            patch("integrations.python_sdks", return_value=scan.sdks(())),
            patch("integrations.search_path", wraps=scan.search_path) as filter_path,
        ):
            result = scan.inventory(False)
        self.assertEqual(filter_path.call_count, 1)
        for name in SOURCES - {"python_sdks"}:
            self.assertEqual(result["sources"][name], scan.source("missing"))

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    @patch("integrations.tempfile.TemporaryDirectory")
    def test_cli_resolves_relative_scratch_paths_before_changing_directory(self, scratch):
        scratch.return_value.__enter__.return_value = os.path.join(".", "scratch")
        with patch("integrations.run_cli", return_value=b"") as cli:
            scan.scan("codex", "/binary", ["codex_plugins"], 1)
        _, cwd, env, _ = cli.call_args[0]
        self.assertEqual(cwd, os.path.abspath("scratch"))
        for key in ("TMPDIR", "TEMP", "TMP"):
            self.assertEqual(env[key], cwd)

    @patch.dict(os.environ, {"HOME": os.path.abspath(os.sep)})
    def test_cli_commands_do_not_share_scratch_files(self):
        def fake_run(command, cwd, env, deadline, found=None):
            (Path(cwd) / PRIVATE).touch(exist_ok=False)
            return b"  plugin\n" if command[1:] == ["--help"] else b"[]"

        with patch("integrations.run_cli", side_effect=fake_run) as cli:
            result = scan.scan("claude", "/binary", ["claude_plugins"], 1)
        self.assertEqual(result["claude_plugins"], scan.source("ok"))
        self.assertEqual(cli.call_count, 2)
        for call in cli.call_args_list:
            _, cwd, env, _ = call.args
            for key in ("TMPDIR", "TEMP", "TMP"):
                self.assertEqual(env[key], cwd)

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

    def test_cli_reads_small_chunks_and_keeps_replies_at_the_limit(self):
        full = b"x" * (128 * 1024)
        for reply, limit in [(b"  plugin\n", scan.LIMIT), (full, len(full))]:
            child = SimpleNamespace(stdout=io.BytesIO(reply), wait=lambda: 0)
            with (
                patch("integrations.WINDOWS", True),
                patch("integrations.LIMIT", limit),
                patch("integrations.time.monotonic", return_value=0),
                patch("integrations.subprocess.Popen", return_value=child),
                patch.object(child.stdout, "read", wraps=child.stdout.read) as read,
            ):
                raw = scan.run_cli(["claude", "--help"], ".", {}, 5)
            self.assertEqual(raw, reply)
            sizes = [call.args[0] for call in read.call_args_list]
            self.assertGreater(min(sizes), 0)
            self.assertLessEqual(max(sizes), 64 * 1024)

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
            with self.assertRaises(ValueError):
                scan.run_cli(command, cwd, {}, time.monotonic() - 1)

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

    def test_windows_only_allows_native_executables(self):
        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.shutil.which", return_value=os.path.abspath("codex.exe")) as find,
            patch("integrations.os.path.realpath", return_value=os.path.abspath("codex.cmd")),
        ):
            self.assertIsNone(scan.executable("codex"))
            find.assert_called_once_with("codex.exe", path=scan.search_path())

    def test_windows_executable_rejects_paths_relative_to_the_current_drive(self):
        from pathlib import PureWindowsPath

        with (
            patch("integrations.WINDOWS", True),
            patch("integrations.Path", PureWindowsPath),
            patch("integrations.os.path.isabs", return_value=True),
            patch("integrations.shutil.which", return_value=r"\tools\codex.exe"),
            patch("integrations.os.path.realpath", return_value=r"C:\tools\codex.exe") as resolve,
        ):
            self.assertIsNone(scan.executable("codex", r"\tools"))
        resolve.assert_not_called()

    def test_node_sdk_directory_check_rejects_windows_junctions(self):
        mount, other = 0xA0000003, 0x9000001A
        for tag in (mount, other):
            junction = SimpleNamespace(st_mode=scan.stat.S_IFDIR, st_reparse_tag=tag)
            with (
                patch("integrations.stat.IO_REPARSE_TAG_MOUNT_POINT", mount, create=True),
                patch("integrations.os.stat", return_value=junction) as check,
            ):
                self.assertFalse(scan.real_directory("node_modules"))
            check.assert_called_once_with("node_modules", follow_symlinks=False)

    def test_node_sdk_file_check_rejects_windows_reparse_points(self):
        for tag in (0xA0000003, 0x9000001A):
            reparse = SimpleNamespace(st_mode=scan.stat.S_IFREG, st_reparse_tag=tag)
            with patch("integrations.os.stat", return_value=reparse) as check:
                self.assertFalse(scan.real_file("package.json"))
            check.assert_called_once_with("package.json", follow_symlinks=False)

    def test_windows_node_sdks_resolve_the_executable_once(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            binary = str(root / "node.exe")
            target = root / "nodejs" / "node.exe"
            package = target.parent / "node_modules" / "openai"
            package.mkdir(parents=True)
            (package / "package.json").write_text(PRIVATE)
            with (
                patch("integrations.WINDOWS", True),
                patch.dict(os.environ, APPDATA=""),
                patch("integrations.shutil.which", return_value=binary),
                patch("integrations.os.path.realpath", return_value=str(target)) as resolve,
            ):
                self.assertEqual(scan.node_sdks(temp), scan.sdks(["openai"]))
            resolve.assert_called_once_with(binary)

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
            with (
                patch("integrations.executable", return_value=str(root / "nodejs" / "node.exe")),
                patch("integrations.WINDOWS", True),
                patch.dict(os.environ),
                patch("integrations.os.stat", wraps=os.stat) as check,
            ):
                for suffix in ("", os.sep, os.sep + "."):
                    os.environ["APPDATA"] = str(appdata) + suffix
                    self.assertEqual(scan.node_sdks(), scan.sdks(()))
            checked = {os.fspath(call.args[0]) for call in check.call_args_list}
            self.assertNotIn(os.fspath(appdata / "npm"), checked)
            self.assertNotIn(os.fspath(appdata / "npm" / "node_modules"), checked)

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

    def test_missing_runtime_is_reported_without_a_traceback(self):
        with tempfile.TemporaryDirectory() as temp:
            target = Path(temp) / "integrations.py"
            target.write_bytes((ROOT / "integrations.py").read_bytes())
            result = subprocess.run(
                [sys.executable, "-I", "-S", str(target)],
                capture_output=True,
                cwd=temp,
                timeout=12,
            )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(
            result.stderr.replace(b"\r\n", b"\n"),
            b"Shared runtime missing. Restore runtime.py beside integrations.py "
            b"and retry.\n",
        )

    def test_runtime_missing_another_file_keeps_the_original_error(self):
        with tempfile.TemporaryDirectory() as temp:
            folder = Path(temp)
            (folder / "integrations.py").write_bytes((ROOT / "integrations.py").read_bytes())
            (folder / "runtime.py").write_text(
                "raise FileNotFoundError(2, 'missing', 'other.py')\n",
                encoding="utf-8",
            )
            result = subprocess.run(
                [sys.executable, "-I", "-S", str(folder / "integrations.py")],
                capture_output=True,
                cwd=temp,
                timeout=12,
            )
        self.assertNotEqual(result.returncode, 0)
        err = result.stderr.replace(b"\r\n", b"\n")
        self.assertIn(b"other.py", err)
        self.assertNotIn(b"Shared runtime missing", err)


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
