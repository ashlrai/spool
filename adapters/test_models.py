"""Synthetic pickers and simulated official documentation. No account access."""

from concurrent.futures import TimeoutError as Stalled
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from threading import Event
import time
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
from urllib.parse import urlsplit

import models
import worker


NOW = 1798253500
PRIVATE = "PRIVATE_METADATA"

CODING = dict(
    id="gpt-6.2-sol",
    model="gpt-6.2-sol",
    hidden=False,
    isDefault=True,
    description=PRIVATE,
    upgrade={"model": "gpt-9.9"},
)
SECOND = dict(CODING, id="gpt-6.1-terra", model="gpt-6.1-terra", isDefault=False)
AGY = b"""gemini-4-neon-xhigh           Gemini Neon (XHigh)
gemini-4-carbon-low          Gemini Carbon (Low)
gemini-helium-low            PRIVATE_METADATA
gemini-pro-orchestrator-neon Orchestrator (Neon)
"""

# Examples of each table or list shape, including distracting prose.
PAGES = {
    "claude": (
        "| Claude API ID | \x60claude-opus-5-6\x60 | \x60claude-sonnet-5-6\x60 | \x60claude-fable-5-2\x60 |\n"
        "| Claude API alias | \x60claude-opus-9-9\x60 |",
        ["claude-opus-5-6", "claude-sonnet-5-6", "claude-fable-5-2"],
    ),
    "codex": (
        "## Featured models\n- [Model](/api/docs/models/gpt-6.3-astra.md): PRIVATE_METADATA\n"
        "## Older models\n- [Model](/api/docs/models/gpt-4.md)",
        ["gpt-6.3-astra"],
    ),
    "agy": (
        "*   *Model code* \x60gemini-4-neon\x60\n*   *Model code* \x60gemini-live-1\x60\n"
        "Try gemini-9-neon",
        ["gemini-4-neon"],
    ),
    "grok": (
        "### Text API Pricing\n| grok-4.7 (< 200k prompt tokens) | 500k |\n"
        "| grok-4.7 (≥ 200k prompt tokens) | 500k |\n### Other\n| grok-8 |",
        ["grok-4.7"],
    ),
    "glm": (
        "        model:\n          enum:\n            - glm-5.4\n"
        "            - glm-5.3-flashx\n          example: glm-9",
        ["glm-5.4", "glm-5.3-flashx"],
    ),
}


def connection(raw=b"", status=200):
    response = Mock(status=status, length=len(raw))
    response.getheader.return_value = "identity"
    response.read.return_value = raw
    client = Mock()
    client.getresponse.return_value = response
    return client


def app_server(*pages):
    frames = [
        {"id": 1, "result": {"userAgent": PRIVATE}},
        {"method": "notification", "params": PRIVATE},
    ]
    frames.extend({"id": i, "result": page} for i, page in enumerate(pages, 2))
    return SimpleNamespace(
        stdin=io.BytesIO(),
        stdout=io.BytesIO(b"".join(json.dumps(frame).encode() + b"\n" for frame in frames)),
    )


class ModelTests(unittest.TestCase):
    def invoke(self, *args, valid=True):
        out, err = io.StringIO(), io.StringIO()
        with (
            redirect_stdout(out),
            redirect_stderr(err),
            patch("models.time.time", return_value=NOW),
        ):
            code = models.main(list(args))
        self.assertNotIn(PRIVATE, out.getvalue() + err.getvalue())
        if valid:
            self.assertEqual(code, 0, err.getvalue())
            self.assertEqual(err.getvalue(), "")
            value = json.loads(out.getvalue())
            self.assertEqual((value["version"], value["observed_at"]), (1, NOW))
            return value
        self.assertEqual(code, 1)
        self.assertTrue(err.getvalue())
        self.assertEqual(out.getvalue(), "")

    def test_only_documented_codex_lookup_and_complete_pagination(self):
        hidden = dict(SECOND, model="gpt-8", id="gpt-8", hidden=True)
        alias = dict(SECOND, model="gpt-5-latest", id="gpt-5-latest")
        stream = app_server(
            dict(data=[CODING, hidden, alias], nextCursor=PRIVATE),
            dict(data=[SECOND], nextCursor=None),
        )
        self.assertEqual(
            models.codex(stream),
            [{"id": CODING["id"], "channels": ["default"]}, {"id": SECOND["id"], "channels": []}],
        )
        sent = list(map(json.loads, stream.stdin.getvalue().splitlines()))
        self.assertEqual(
            [r["method"] for r in sent], ["initialize", "initialized", "model/list", "model/list"]
        )
        self.assertEqual(
            sent[2]["params"], dict(modelProvider="openai", includeHidden=False, limit=64)
        )
        self.assertEqual(sent[3]["params"]["cursor"], PRIVATE)

    def test_no_partial_codex_inventory_or_channel_conflicts(self):
        page = dict(data=[CODING], nextCursor="again")
        for stream in [
            app_server(page),
            app_server(page, page),
            app_server(dict(data=[CODING, CODING], nextCursor=None)),
            app_server(dict(data=[CODING, dict(SECOND, isDefault=True)], nextCursor=None)),
            app_server(dict(data=[dict(CODING, id="gpt-6")], nextCursor=None)),
            app_server(dict(data=[dict(CODING, hidden=0)], nextCursor=None)),
            app_server(dict(data=[dict(CODING, hidden=True)], nextCursor=None)),
            app_server(dict(data=[CODING] * 257, nextCursor=None)),
            app_server(dict(data=[CODING], nextCursor=42)),
        ]:
            with self.assertRaises(ValueError):
                models.codex(stream)
        for raw in [
            b'{"id":1,"id":2}',
            b'{"id":1,"error":{"code":429}}',
            b"{}",
            b'{"id":22,"result":{}}',
        ]:
            stream = app_server()
            stream.stdout = io.BytesIO(raw + b"\n")
            with self.assertRaises(ValueError):
                models.codex(stream)

    def test_agy_only_admissible_slugs(self):
        result = models.agy(AGY)
        self.assertEqual(
            [r["id"] for r in result],
            ["gemini-4-neon-xhigh", "gemini-4-carbon-low", "gemini-helium-low"],
        )
        self.assertNotIn(PRIVATE, json.dumps(result))
        self.assertEqual([r["channels"] for r in result], [["neon-xhigh"], ["carbon-low"], []])
        for bad in [
            b"",
            AGY + AGY,
            AGY + b"\x1b[0m",
            b"gemini-orchestrator-1 Friendly",
            b"PRIVATE_METADATA",
            b"x" * (models.LIMIT + 1),
        ]:
            with self.assertRaises(ValueError):
                models.agy(bad)

    def test_agy_channels_follow_numeric_generation_without_changing_effort(self):
        lines = [
            b"gemini-9-neon-low   Gemini Neon (Low)",
            b"gemini-10-neon-low   Gemini Neon (Low)",
            b"gemini-10-neon-high  Gemini Neon (High)",
            b"gemini-11-neon-low-preview Gemini Neon (Low)",
            b"gemini-12-neon-low   Gemini Neon (Low) Preview",
            b"gemini-13-neon-low   Gemini Neon (Medium)",
            b"gemini-14-future-low Gemini Future (Low)",
            b"gemini-4-hydrogen-xhigh Gemini Hydrogen (XHigh)",
            b"gemini-4-carbon-xhigh Gemini Carbon (XHigh)",
            b"gemini-4-carbon-high Gemini Carbon (High)",
            b"gemini-helium-low    Gemini Helium (Low)",
        ]
        expected = {
            "gemini-10-neon-low": ["neon-low"],
            "gemini-10-neon-high": ["neon-high"],
            "gemini-4-hydrogen-xhigh": ["hydrogen-xhigh"],
            "gemini-4-carbon-high": ["carbon-high"],
        }
        for rows in (lines, reversed(lines)):
            result = models.agy(b"\n".join(rows))
            self.assertEqual(len(result), len(lines))
            self.assertEqual({r["id"]: r["channels"] for r in result if r["channels"]}, expected)

    def test_worker_forwards_exact_model_with_replacements_without_running_cli(self):
        # Stop at the worker's final argv boundary, before any native process.
        class Captured(Exception):
            pass

        for provider, model in (
            ("codex", "gpt-6.2-sol"),
            ("claude", "claude-opus-5-6"),
            ("agy", "gemini-4-neon-low"),
            ("glm", "glm-5.4"),
            ("grok", "grok-4.7"),
            ("devin", "fixture-1"),
        ):
            with self.subTest(provider=provider), tempfile.TemporaryDirectory() as tmp:
                argv = ["worker.py", provider, "--allow-remote", "--replace", "--model", model]
                if provider == "devin":
                    workspace = Path(tmp) / "empty"
                    workspace.mkdir()
                    argv.extend(["--devin-workspace", str(workspace)])
                env = dict(HOME=tmp, PATH=tmp, SYSTEMROOT=tmp, ZAI_CODING_PLAN_KEY="synthetic")
                with (
                    patch.object(sys, "argv", argv),
                    patch.dict(os.environ, env, clear=True),
                    patch("worker.devin_options", return_value=[]),  # Asks its program first.
                    patch("worker.cli_argv", side_effect=Captured) as capture,
                    patch("worker.subprocess.run") as launch,
                    patch("worker.subprocess.Popen") as spawn,
                ):
                    args = worker.options()
                    self.assertTrue(args.replace)
                    with self.assertRaises(Captured):
                        worker.cli_request(args, "fixture", "writer", Path(tmp))
                    launch.assert_not_called()
                    spawn.assert_not_called()
                command = capture.call_args.args[0]
                self.assertEqual(command.count("--model"), 1)
                self.assertEqual(command[command.index("--model") + 1], model)
                self.assertNotIn("--replace", command)

    @unittest.skipIf(os.name == "nt", "synthetic POSIX executables")
    def test_subprocess_fixed_args_and_environment(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            script = Path(models.__file__).resolve()
            env = dict(
                HOME=tmp,
                PATH=tmp,
                OPENAI_API_KEY=PRIVATE,
                ANTHROPIC_API_KEY=PRIVATE,
                CLOAK_TOKEN=PRIVATE,
                ENDPOINT=PRIVATE,
            )
            for key in ["agy", "codex"]:
                tool = home / key
                tool.write_text(
                    "#!"
                    + sys.executable
                    + "\n"
                    + """
import json, os, sys
assert os.getcwd()!=os.environ["HOME"]
assert not any("PRIVATE_METADATA" in value for value in os.environ.values())
if sys.argv[1:]==["--help"]:
    print("  models  List available models", file=sys.stderr)
    print("  app-server    Start app server")
elif sys.argv[1:]==["models"]:
    assert not sys.stdin.read()
    print("gemini-4-neon-low      Gemini Neon (Low)")
else:
    assert sys.argv[1:]==["app-server"]
    assert json.loads(input())["method"]=="initialize"
    print('{"id":1,"result":{}}',flush=True)
    assert json.loads(input())["method"]=="initialized"
    assert json.loads(input())["method"]=="model/list"
    print('{"id":2,"result":{"data":[{"id":"gpt-6.2-sol","model":"gpt-6.2-sol","hidden":false,"isDefault":true}],"nextCursor":null}}',flush=True)
    assert not sys.stdin.read()
"""
                )
                tool.chmod(0o700)
                args = [sys.executable, "-I", "-S", "-O", str(script), key]
                res = subprocess.run(args, env=env, cwd=tmp, capture_output=True, timeout=5)
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertEqual(len(json.loads(res.stdout)["models"]), 1)
                self.assertNotIn(PRIVATE.encode(), res.stdout)
                tool.write_text(
                    "#!" + sys.executable + "\nimport sys\nprint('PRIVATE_METADATA')\nsys.exit(1)\n"
                )
                res = subprocess.run(args, env=env, cwd=tmp, capture_output=True, timeout=5)
                self.assertEqual((res.returncode, res.stdout), (1, b""))
                self.assertNotIn(PRIVATE.encode(), res.stderr)

    def test_relative_path_entries_are_stripped_before_cli_lookup_and_launch(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary = str(Path(tmp, "codex.exe" if models.WINDOWS else "codex"))
            env = dict(
                HOME=tmp,
                PATH=os.pathsep.join(["", ".", "relative", tmp]),
                SYSTEMROOT=tmp,
            )
            with (
                patch.dict(os.environ, env, clear=True),
                patch("models.shutil.which", return_value=binary) as which,
                patch("models.run_cli", side_effect=[b"  app-server  Start\n", []]) as launch,
            ):
                self.assertEqual(models.cli("codex"), [])
            which.assert_called_once_with(binary)
            for call in launch.call_args_list:
                self.assertEqual(call.args[2]["PATH"], tmp)

    def test_windows_current_directory_does_not_hide_an_installed_cli(self):
        def which(cmd, path=None):
            # Windows tries the current directory first unless cmd names a folder.
            if not os.path.dirname(cmd):
                return os.path.join(os.curdir, cmd)
            return cmd if os.path.isfile(cmd) else None

        with tempfile.TemporaryDirectory() as tmp:
            empty, installed = Path(tmp, "empty"), Path(tmp, "installed")
            empty.mkdir()
            installed.mkdir()
            binary = installed / "codex.exe"
            binary.touch()
            path = os.pathsep.join([str(empty), str(installed)])
            with (
                patch.dict(os.environ, dict(HOME=tmp, PATH=path, SYSTEMROOT=tmp), clear=True),
                patch("models.WINDOWS", True),
                patch("models.shutil.which", side_effect=which),
                patch("models.run_cli", side_effect=[b"  app-server  Start\n", []]) as launch,
            ):
                self.assertEqual(models.cli("codex"), [])
            for call in launch.call_args_list:
                self.assertEqual(call.args[0][0], os.path.realpath(binary))

    def test_unsupported_commands_are_never_sent_as_prompts(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary = str(Path(tmp, "fake.exe"))
            env = dict(HOME=tmp, PATH=tmp, SYSTEMROOT=tmp, CLOAK_TOKEN=PRIVATE)
            for source in ["agy", "codex"]:
                with (
                    patch.dict(os.environ, env, clear=True),
                    patch("models.shutil.which", return_value=binary),
                    patch("models.run_cli", return_value=b"  --model   List of models\n") as launch,
                ):
                    self.invoke(source, valid=False)
                    launch.assert_called_once()
                    self.assertEqual(launch.call_args.args[0][1:], ["--help"])
                    self.assertNotIn("CLOAK_TOKEN", launch.call_args.args[2])

    @unittest.skipIf(os.name == "nt", "synthetic POSIX executable")
    def test_stalled_cli_is_stopped_without_printing_buffered_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "agy"
            path.write_text(
                "#!"
                + sys.executable
                + "\nimport time\nprint('gemini-4-neon-low Gemini Neon (Low)',flush=True)\ntime.sleep(5)\n"
            )
            path.chmod(0o700)
            start = time.monotonic()
            with (
                patch.dict(os.environ, dict(PATH=tmp, HOME=tmp), clear=True),
                patch("models.TIMEOUT", 0.15),
            ):
                self.invoke("agy", valid=False)
            self.assertLess(time.monotonic() - start, 3)

    @unittest.skipIf(os.name == "nt", "POSIX process groups")
    def test_helper_left_by_an_exited_cli_is_stopped(self):
        jobs = []
        start = models.task

        def track(fn):
            jobs.append(start(fn))
            return jobs[-1]

        code = "import os, time\nif os.fork() == 0:\n    time.sleep(10)\n"
        command = [sys.executable, "-I", "-S", "-c", code]
        with patch("models.task", side_effect=track):
            with self.assertRaises(Stalled):
                models.run_cli(command, None, dict(os.environ), time.monotonic() + 2)
        # The reader sees the end of the pipe only when the helper is gone.
        self.assertEqual(jobs[0].result(timeout=2), b"")

    def test_local_loopback_only_and_hidden_paths(self):
        for args, port, path, body, model in [
            (
                ("ollama",),
                11434,
                "/api/tags",
                {
                    "models": [
                        {"name": "org/local:7b"},
                        {"name": "huge-cloud"},
                        {"name": "Huge-Cloud:Latest"},
                        {"name": "remote:cloud"},
                        {"name": "remote", "remote_model": "test"},
                    ]
                },
                "org/local:7b",
            ),
            (
                ("local", "--port", "9001"),
                9001,
                "/v1/models",
                {
                    "data": [
                        {"id": "demo-2", "owned_by": PRIVATE},
                        {"id": "huge:120b-cloud"},
                        {"id": "Huge-Cloud:Latest"},
                        {"id": "remote:cloud"},
                        {"id": "/Users/" + PRIVATE},
                        {"id": "~/" + PRIVATE},
                        {"id": "~user/" + PRIVATE},
                        {"id": "\\\\server\\" + PRIVATE},
                        {"id": "C:\\" + PRIVATE},
                    ]
                },
                "demo-2",
            ),
        ]:
            client = connection(json.dumps(body).encode())
            with patch("models.http.client.HTTPConnection", return_value=client) as connect:
                self.assertEqual(self.invoke(*args)["models"], [{"id": model, "channels": []}])
                connect.assert_called_once_with("127.0.0.1", port, timeout=3)
                client.request.assert_called_once_with(
                    "GET", path, headers={"Accept-Encoding": "identity"}
                )
                client.close.assert_called_once()
        for raw in [
            b'{"data":[]}',
            b'{"data":[{"id":"test"}],"has_more":true}',
            b'{"data":[{"id":"bad command"}]}',
            b'{"data":[{"id":"a","id":"b"}]}',
        ]:
            with patch("models.http.client.HTTPConnection", return_value=connection(raw)):
                self.invoke("local", "--port", "8000", valid=False)

    def test_refused_local_connection_names_the_port_and_next_step(self):
        for args, port in ((("ollama",), 11434), (("local", "--port", "9001"), 9001)):
            client = connection()
            client.request.side_effect = ConnectionRefusedError(PRIVATE)
            out, err = io.StringIO(), io.StringIO()
            with (
                redirect_stdout(out),
                redirect_stderr(err),
                patch("models.http.client.HTTPConnection", return_value=client),
            ):
                code = models.main(list(args))
            self.assertEqual((code, out.getvalue()), (1, ""))
            self.assertIn(f"127.0.0.1:{port}", err.getvalue())
            self.assertIn(f"Start the {args[0]} server", err.getvalue())
            self.assertNotIn(PRIVATE, err.getvalue())
            client.close.assert_called_once()

    def test_missing_cli_names_the_tool_and_path(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = dict(HOME=tmp, PATH=tmp, SYSTEMROOT=tmp, CLOAK_TOKEN=PRIVATE)
            for source in ("codex", "agy"):
                out, err = io.StringIO(), io.StringIO()
                with (
                    redirect_stdout(out),
                    redirect_stderr(err),
                    patch.dict(os.environ, env, clear=True),
                    patch("models.shutil.which", return_value=None),
                ):
                    code = models.main([source])
                self.assertEqual((code, out.getvalue()), (1, ""))
                self.assertIn(source, err.getvalue())
                self.assertIn("PATH", err.getvalue())
                self.assertNotIn("No reliable model inventory", err.getvalue())
                self.assertNotIn(PRIVATE, err.getvalue())

    def test_unset_path_reports_missing_cli(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = dict(HOME=tmp, SYSTEMROOT=tmp)
            for source in ("codex", "agy"):
                out, err = io.StringIO(), io.StringIO()
                with (
                    redirect_stdout(out),
                    redirect_stderr(err),
                    patch.dict(os.environ, env, clear=True),
                ):
                    code = models.main([source])
                self.assertEqual((code, out.getvalue()), (1, ""))
                self.assertIn(source, err.getvalue())
                self.assertIn("PATH", err.getvalue())
                self.assertNotIn("No reliable model inventory", err.getvalue())

    def test_outdated_cli_names_the_missing_command_and_next_step(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary = str(Path(tmp, "fake.exe"))
            env = dict(HOME=tmp, PATH=tmp, SYSTEMROOT=tmp)
            for source, command in (("codex", "app-server"), ("agy", "models")):
                out, err = io.StringIO(), io.StringIO()
                with (
                    redirect_stdout(out),
                    redirect_stderr(err),
                    patch.dict(os.environ, env, clear=True),
                    patch("models.shutil.which", return_value=binary),
                    patch("models.run_cli", return_value=PRIVATE.encode()) as launch,
                ):
                    code = models.main([source])
                launch.assert_called_once()
                self.assertEqual((code, out.getvalue()), (1, ""))
                self.assertIn(f"the {command} command", err.getvalue())
                self.assertIn(f"Update {source}", err.getvalue())
                self.assertNotIn(PRIVATE, err.getvalue())

    def test_timed_out_provider_names_the_provider_and_next_step(self):
        for args, target in (
            (["codex"], "models.cli"),
            (["agy"], "models.cli"),
            (["ollama"], "models.local"),
            (["local", "--port", "9001"], "models.local"),
        ):
            out, err = io.StringIO(), io.StringIO()
            with (
                redirect_stdout(out),
                redirect_stderr(err),
                patch(target, side_effect=Stalled(PRIVATE)),
            ):
                code = models.main(args)
            self.assertEqual((code, out.getvalue()), (1, ""))
            self.assertIn(f"{args[0]} timed out", err.getvalue())
            self.assertIn("retry", err.getvalue())
            self.assertNotIn("No reliable model inventory", err.getvalue())
            self.assertNotIn(PRIVATE, err.getvalue())

    def test_public_catalogs_use_fixed_get_paths_and_never_return_text(self):
        endpoints = {}

        def connect(host, timeout, context):
            key = next(k for k, url in models.SOURCES.items() if urlsplit(url).hostname == host)
            self.assertEqual(timeout, 6)
            self.assertTrue(context.check_hostname)
            self.assertIsNone(getattr(context, "keylog_filename", None))
            client = connection(PAGES[key][0].encode())
            endpoints[key] = client
            return client

        with patch("models.http.client.HTTPSConnection", side_effect=connect) as send:
            results = self.invoke("releases")["providers"]
        self.assertEqual(send.call_count, len(PAGES))
        self.assertEqual(set(results), set(PAGES))
        for key, value in results.items():
            url = models.SOURCES[key]
            self.assertEqual(value, dict(url=url, ids=PAGES[key][1], ok=True))
            endpoints[key].request.assert_called_once_with(
                "GET", urlsplit(url).path, headers={"Accept-Encoding": "identity"}
            )
            endpoints[key].close.assert_called_once()

    def test_no_retry_or_body_read_on_rate_limit_or_redirect(self):
        for status in (206, 301, 302, 401, 403, 429, 500):
            client = connection(PRIVATE.encode(), status)
            with patch("models.http.client.HTTPSConnection", return_value=client):
                with self.assertRaises(ValueError):
                    models.catalog("codex")
            client.getresponse.return_value.read.assert_not_called()
            client.request.assert_called_once()
            client.close.assert_called_once()
        for length, data in (
            (5, b"hello world"),
            (models.LIMIT + 1, b""),
            (None, b"x" * (models.LIMIT + 1)),
        ):
            client = connection(data)
            client.getresponse.return_value.length = length
            with self.assertRaises(ValueError):
                models.get(client, "/")

    def test_single_catalog_failure_and_stalls_are_isolated(self):
        stop = Event()
        self.addCleanup(stop.set)

        def fake(source):
            if source == "agy":
                stop.wait(5)
            if source == "grok":
                raise OSError(PRIVATE)
            return PAGES[source][1]

        with patch("models.catalog", side_effect=fake), patch("models.TIMEOUT", 0.1):
            records = self.invoke("releases")["providers"]
        for key in PAGES:
            failed = key in ("agy", "grok")
            self.assertEqual(records[key]["ok"], not failed)
            self.assertEqual(records[key]["ids"], [] if failed else PAGES[key][1])
            with self.assertRaises(ValueError):
                models.candidates(key, "Try this: " + PAGES[key][1][0])

    def test_closed_standard_output_is_reported_as_a_write_failure(self):
        out = io.StringIO()
        out.close()
        err = io.StringIO()
        with (
            redirect_stdout(out),
            redirect_stderr(err),
            patch("models.cli", return_value=[{"id": "gpt-6.2-sol", "channels": []}]),
        ):
            code = models.main(["codex"])
        self.assertEqual(code, 1)
        self.assertIn("standard output", err.getvalue())
        self.assertNotIn("No reliable model inventory", err.getvalue())

    def test_invalid_args_and_sizes_never_invoke_sources(self):
        with patch("models.task") as task, patch("models.cli") as cli:
            for args in [
                [],
                ["releases", PRIVATE],
                ["local", "--port", "0"],
                ["ollama", "--port", "65536"],
                ["codex", PRIVATE],
                ["grok"],
                ["devin"],
                ["local", "--host", PRIVATE],
                ["agy", "--url", PRIVATE],
            ]:
                self.invoke(*args, valid=False)
            task.assert_not_called()
            cli.assert_not_called()
        for name in [
            "x" * 129,
            "--evil",
            "..",
            "foo/../bar",
            "https://example.org",
            "app\n",
            "Unicode雪",
        ]:
            with self.assertRaises(ValueError):
                models.inventory([(name, [])])

    def test_codex_featured_section_ends_at_any_heading_of_its_level_or_above(self):
        page, expected = PAGES["codex"]
        for heading in ("# Older models", "## Older models"):
            with self.subTest(heading=heading):
                body = page.replace("## Older models", heading)
                self.assertEqual(models.candidates("codex", body), expected)

    def test_grok_pricing_section_ends_at_any_heading_of_its_level_or_above(self):
        page, expected = PAGES["grok"]
        for heading in ("# Other", "## Other", "### Other"):
            with self.subTest(heading=heading):
                body = page.replace("### Other", heading)
                self.assertEqual(models.candidates("grok", body), expected)

    def test_unrelated_enums_and_oversize_catalogs_do_not_supply_candidates(self):
        body = PAGES["glm"][0] + "\n          enum:\n            - glm-99"
        self.assertEqual(models.candidates("glm", body), PAGES["glm"][1])
        with self.assertRaises(ValueError):
            models.candidates("glm", "        unknown:\n          enum:\n            - glm-99")
        with (
            patch("models.catalog", return_value=["gpt-1", "gpt-2"]),
            patch("models.MAX_MODELS", 3),
        ):
            records = self.invoke("releases")["providers"]
        self.assertEqual(sum(len(r["ids"]) for r in records.values()), 2)


if __name__ == "__main__":
    unittest.main()
