"""Offline worker contract tests. Fake CLI PATH, mock HTTPS and real loopback HTTP."""

from contextlib import suppress
import errno
import io
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import signal
import socket
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import together
from types import SimpleNamespace
import unittest
from unittest.mock import ANY, Mock, patch

import worker

socket.getfqdn = str  # A real lookup takes seconds on some Macs.

REQUEST = {
    "version": 1,
    "role": "writer",
    "goal": "repair the ± sign, ignoring $(date)",
    "files": {"x.py": "x = -1\n"},
    "writable": ["x.py"],
    "briefs": ["sign"],
    "feedback": "",
    "controller_only": "DO_NOT_FORWARD",
}
ANSWER = {"brief": "positive ±", "edits": {"x.py": "x = 1\n"}}
REPLACEMENT = {
    "brief": ANSWER["brief"],
    "replacements": [{"file": "x.py", "before": "x = -1", "after": "x = 1"}],
}
CHAT = {
    "choices": [{"finish_reason": "stop", "message": {"content": json.dumps(ANSWER)}}],
    "usage": {"total_tokens": 11},
}
QUOTA_RECEIPT = b'{"version":1,"status":"quota_paused"}'
EDIT_RECEIPT = b'{"version":1,"status":"edit_rejected"}'
PROPOSAL_RECEIPT = b'{"version":1,"status":"proposal_rejected"}'
# Execute the actual worker entry point with both transports replaced. Assert
# that an error response was not retried, even on process exit, and read only where it
# can say why.
FAKE_HTTP = """
import json, os, runpy, sys
from unittest.mock import patch
sys.argv = sys.argv[1:]
status = int(os.environ["STATUS"])
with patch("http.client.HTTPSConnection") as remote, patch("http.client.HTTPConnection") as local:
    conn = (local if sys.argv[1] in ("local", "ollama", "litellm") else remote).return_value
    response = conn.getresponse.return_value
    if status == 0:
        conn.getresponse.side_effect = TimeoutError("PRIVATE_STDERR")
    response.status = status
    response.headers = json.loads(os.environ.get("HEADERS", "{}"))
    response.read.return_value = os.environ["BODY"].encode()
    try:
        runpy.run_path(sys.argv[0], run_name="__main__")
    finally:
        # Ollama is first asked what it has in memory.
        asked = 2 if sys.argv[1] == "ollama" else 1
        assert remote.call_count + local.call_count == asked
        if sys.argv[1] == "litellm":
            assert local.call_args.args == ("127.0.0.1", 4000)
        assert conn.request.call_count == asked
        if "--replace" in sys.argv:
            body = json.loads(conn.request.call_args.args[2])
            prompt = body.get("system") or body["messages"][0]["content"]
            assert '"replacements":' in prompt and '"edits":' not in prompt
        assert conn.getresponse.call_count == conn.close.call_count == asked
        if status not in (200, 400, 413) and asked == 1:
            response.read.assert_not_called()
"""
FAKE_CLI = """
import json, os, pathlib, sys
args = sys.argv[1:]
file = lambda name: pathlib.Path(args[args.index(name)+1])
prompt = file("--prompt-file").read_text() if "--prompt-file" in args else sys.stdin.read()
assert "repair the" in prompt and "DO_NOT_FORWARD" not in prompt
assert all("repair the" not in arg and "KEY_STUB" not in arg for arg in args)
assert not any(name.endswith("_API_KEY") or name == "ZAI_CODING_PLAN_KEY" for name in os.environ)
assert os.environ.get("GROK_SHARED_DAEMON") == ("0" if sys.argv[0].endswith("grok") else None)
if "--config" in args:
    policy = json.loads(file("--config").read_text())
    assert "exec" in policy["permissions"]["deny"] and not policy["subagents_enabled"]
if "ANTHROPIC_AUTH_TOKEN" in os.environ:
    assert os.environ["ANTHROPIC_AUTH_TOKEN"] == "KEY_STUB"
    assert os.environ["ANTHROPIC_BASE_URL"] == "https://api.z.ai/api/anthropic"
    mode = "glm"
else:
    mode = pathlib.Path(sys.argv[0]).name
pathlib.Path(os.environ["HOME"], "called").write_text(json.dumps([mode, args]))
print("PRIVATE_STDERR", file=sys.stderr)
assert "--replace" not in args
print(%r if '"replacements":' in prompt else %r)
""" % (json.dumps(REPLACEMENT), json.dumps(ANSWER))

# The start of an agent that has helpers. Each writes its number into a file.
HELPERS = """
import os, pathlib, signal, subprocess, sys, time
home = pathlib.Path(os.environ["HOME"])

def start(words, **how):
    subprocess.Popen(["/bin/sh", "-c", "PATH=/bin:/usr/bin; " + words], cwd=home, **how)

def wait_for(*names):
    while not all((home / name).exists() and (home / name).read_text() for name in names):
        time.sleep(0.02)

def out_of_time():
    (home / "over").touch()
    os.kill(os.getppid(), signal.SIGALRM)  # As the clock of the worker does.
    time.sleep(60)

"""
# Some login shells stay beside the program that they started.
STAYS = "import subprocess, sys; sys.exit(subprocess.call(sys.argv[1:]))"
# Runs the worker on a computer that is different in one thing.
ELSEWHERE = """
import runpy, signal, subprocess, sys
%s
del sys.argv[0]
runpy.run_path(sys.argv[0], run_name="__main__")
"""
WITHOUT_PS = ELSEWHERE % """
class Popen(subprocess.Popen):
    def __init__(self, argv, **more):
        if argv[0] == "/bin/ps":
            raise FileNotFoundError(argv[0])
        super().__init__(argv, **more)

subprocess.Popen = Popen
"""
LATE_ALARM = ELSEWHERE % """
signal.alarm = lambda seconds: signal.setitimer(signal.ITIMER_REAL, seconds and seconds + 0.5)
"""


def claude_builtins():
    names = ("agents-md", "telemetry", "privacy", "plugin-authoring", "flag-gate", "flag", "verbs")
    return [
        dict(name="cc-plugin-" + n, source=f"cc-plugin-{n}@builtin", path=f"/fixture/builtin/{n}")
        for n in names
    ]


def claude_refusal():
    usage = dict(
        input_tokens=0,
        output_tokens=0,
        cache_creation_input_tokens=0,
        server_tool_use={"web_search_requests": 0},
        iterations=[],
    )
    error = "PRIVATE_STDERR"
    return (
        dict(type="system", subtype="init", tools=[], plugins=[], mcp_servers=[]),
        dict(type="rate_limit_event", rate_limit_info={"status": "rejected"}),
        dict(
            type="assistant",
            parent_tool_use_id=None,
            error="rate_limit",
            message=dict(
                stop_reason="stop_sequence", usage=usage, content=[{"type": "text", "text": error}]
            ),
        ),
        dict(
            type="result",
            subtype="success",
            num_turns=1,
            result=error,
            is_error=True,
            api_error_status=429,
            terminal_reason="api_error",
            stop_reason=None,
            permission_denials=[],
            total_cost_usd=0,
            usage=usage,
            modelUsage={},
        ),
    )


def claude_completed(text):
    init, _, _, _ = claude_refusal()
    assistant = dict(
        type="assistant", parent_tool_use_id=None,
        message=dict(
            role="assistant", id="msg", stop_reason="end_turn",
            content=[dict(type="text", text=text)],
        ),
    )
    result = dict(
        type="result", subtype="success", is_error=False, result=text,
        num_turns=1, stop_reason="end_turn", permission_denials=[],
        usage=dict(input_tokens=12, output_tokens=9), terminal_reason="completed",
    )
    return init, assistant, result


def claude_progress(sequence=1, total=8, delta=8):
    return dict(
        type="system", subtype="thinking_tokens",
        uuid=f"00000000-0000-4000-8000-{sequence:012x}",
        estimated_tokens=total, estimated_tokens_delta=delta,
    )


def claude_shape_cases():
    """One synthetic stream per fixed event label, shared with the queue test."""
    init, reply, result = claude_completed("PRIVATE_STDERR")
    message = reply["message"]
    yield "event_shape", [init, {}, reply, result]
    yield "event_kind", [init, dict(type="user", message="PRIVATE_KIND"), reply, result]
    yield "event_system_other", [init, dict(init), reply, result]
    yield "event_retry", [init, reply, dict(type="system", subtype="api_retry"), result]
    yield "event_rate_status", [
        init, dict(type="rate_limit_event", rate_limit_info=dict(status="PRIVATE_STATUS")), reply, result
    ]
    yield "event_parent_missing", [init, dict(type="assistant", message=message), result]
    yield "event_parent", [init, dict(reply, parent_tool_use_id="PRIVATE_TOOL"), result]
    yield "event_error_flags", [init, dict(reply, aborted=True), result]
    yield "event_message_shape", [init, dict(reply, message=dict(message, content=[])), result]
    for stage, block in (
        ("event_block_kind", dict(type="tool_use")),
        ("event_block_payload", dict(type="text")),
        ("event_empty_text", dict(type="thinking", thinking="PRIVATE_THOUGHT")),
    ):
        yield stage, [init, dict(reply, message=dict(message, content=[block])), result]


class AdapterTests(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.home = Path(root.name)
        # Isolate every child from local CLI installs, accounts and API keys.
        self.env = {"HOME": root.name, "PATH": root.name}

    def invoke(self, *args, request=REQUEST):
        return subprocess.run(
            [sys.executable, worker.__file__, *args],
            env=self.env,
            input=request if isinstance(request, bytes) else json.dumps(request).encode(),
            capture_output=True,
            timeout=5,
        )

    def expect_ok(self, result, **usage):
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertEqual(json.loads(result.stdout), dict(ANSWER, **usage))

    def expect_end(self, result, code, receipt):
        """The call is over, and it says nothing that could be private."""
        self.assertEqual((result.returncode, result.stdout), (code, receipt), result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)
        for secret in (b"KEY_STUB", b"PRIVATE", b"DO_NOT_FORWARD", b"repair the"):
            self.assertNotIn(secret, result.stderr)

    def expect_failure(self, result):
        """Wrong arguments, no answer, or an answer that is no proposal."""
        said = json.loads(result.stdout or "{}")
        end = (result.returncode, said.get("status"))
        self.assertIn(end, ((1, None), (66, "proposal_rejected"), (68, "worker_stopped")))
        self.expect_end(result, end[0], result.stdout)

    def expect_edit_rejection(self, result):
        self.expect_end(result, 65, EDIT_RECEIPT)

    def expect_no_proposal(self, result):
        self.expect_end(result, 66, PROPOSAL_RECEIPT)

    def expect_stopped(self, result, stage=None):
        end = b',"stage":"%s"}' % stage.encode() if stage else b"}"
        self.expect_end(result, 68, b'{"version":1,"status":"worker_stopped"' + end)

    def expect_pause(self, result, until=None):
        end = b',"resets_at":%d}' % until if until else b"}"
        self.expect_end(result, 75, QUOTA_RECEIPT[:-1] + end)

    def fake_cli(self, name, code):
        path = self.home / name
        path.write_text("#!" + sys.executable + " -IS\n" + code)
        path.chmod(0o700)

    def test_cli_isolation_and_flags(self):
        workspace = self.home / "trusted"
        workspace.mkdir()
        self.env.update(
            ZAI_CODING_PLAN_KEY="KEY_STUB",
            OPENAI_API_KEY="KEY_STUB",
            ANTHROPIC_API_KEY="KEY_STUB",
            XAI_API_KEY="KEY_STUB",
        )
        for name, flags in [
            (
                "codex",
                [
                    "--ignore-user-config",
                    "read-only",
                    "shell_tool",
                    'forced_login_method="chatgpt"',
                ],
            ),
            ("claude", ["--tools", "", "--restricted", "--strict-mcp-config"]),
            ("glm", ["--tools", "", "--restricted", "--strict-mcp-config"]),
            ("grok", ["--tools=", "--deny", "MCPTool", "--no-memory", "--no-subagents", "--verbatim"]),
            ("devin", ["--print", "--config"]),
        ]:
            with self.subTest(provider=name):
                self.fake_cli("claude" if name == "glm" else name, FAKE_CLI)
                more = ["--devin-workspace", str(workspace)] if name == "devin" else []
                self.expect_ok(self.invoke(name, "--allow-remote", "--model", "test", *more))
                mode, argv = json.loads((self.home / "called").read_text())
                self.assertEqual(name, mode)
                self.assertTrue(set(flags) <= set(argv))
                self.assertNotIn("--cloud", argv)
                self.assertNotIn("--respect-workspace-trust", argv)
                self.expect_ok(
                    self.invoke(name, "--allow-remote", "--model", "test", "--replace", *more)
                )

    @unittest.skipIf(worker.WINDOWS, "fake CLIs are scripts")
    def test_an_agent_hears_of_the_proxy_and_the_certificates_of_this_computer(self):
        network = {"HTTPS_PROXY": "http://proxy.example:3128", "no_proxy": "localhost",
                   "NODE_EXTRA_CA_CERTS": "/etc/company.pem", "PIP_CERT": "/etc/company.pem"}
        self.env.update(network, HTTP_PROXY="http://proxy.example:3128", SSL_CERT_FILE="")
        for name in ("codex", "claude"):
            with self.subTest(name):
                self.fake_cli(name, """
import json, os, pathlib
seen = {name: value for name, value in os.environ.items() if "PROXY" in name.upper() or "CERT" in name}
pathlib.Path(os.environ["HOME"], "network").write_text(json.dumps(seen))
""" + FAKE_CLI)
                self.expect_ok(self.invoke(name, "--allow-remote", "--model", "test"))
                self.assertEqual(json.loads((self.home / "network").read_text()), network)

    @unittest.skipIf(worker.WINDOWS, "fake CLIs are scripts")
    def test_a_second_account_in_a_folder_that_the_pool_names_is_used(self):
        folders = dict(codex="CODEX_HOME", claude="CLAUDE_CONFIG_DIR", grok="GROK_HOME")
        self.env.update({name: f"/accounts/{tool}" for tool, name in folders.items()}, ZAI_CODING_PLAN_KEY="KEY_STUB")
        for name in (*folders, "glm"):
            with self.subTest(name):
                self.fake_cli("claude" if name == "glm" else name, f"""
import json, os, pathlib
seen = {{name: os.environ.get(name) for name in {[*folders.values()]!r}}}
pathlib.Path(os.environ["HOME"], "folders").write_text(json.dumps(seen))
""" + FAKE_CLI)
                self.expect_ok(self.invoke(name, "--allow-remote", "--model", "test"))
                seen = json.loads((self.home / "folders").read_text())
                if name == "glm":  # It has a plan of its own, and settings that nobody else uses.
                    self.assertNotEqual(seen.pop("CLAUDE_CONFIG_DIR"), "/accounts/claude")
                self.assertEqual({k: v for k, v in seen.items() if v}, {folders[name]: f"/accounts/{name}"} if name in folders else {})
        self.fake_cli("grok", 'import os\nprint("You are logged in." if os.environ.get("GROK_HOME") == "/accounts/grok" else "You are not authenticated.")')
        self.observe("subscription", "available", "cli_present", "grok", "--allow-remote")

    def test_a_call_can_ask_for_an_effort_and_codex_for_its_fast_mode(self):
        for name, extra, passed in [
            ("claude", ["--effort", "max"], ["--effort", "max"]),
            ("glm", ["--effort", "high"], ["--effort", "high"]),
            ("grok", ["--effort", "high"], ["--reasoning-effort", "high"]),
            ("codex", ["--effort", "xhigh", "--fast"], ["-c", 'model_reasoning_effort="xhigh"', "-c", 'service_tier="fast"']),
        ]:
            with self.subTest(provider=name):
                self.fake_cli("claude" if name == "glm" else name, FAKE_CLI)
                if name == "glm":
                    self.env["ZAI_CODING_PLAN_KEY"] = "KEY_STUB"
                self.expect_ok(self.invoke(name, "--allow-remote", "--model", "test", *extra))
                argv = json.loads((self.home / "called").read_text())[1]
                at = argv.index("--model")
                self.assertEqual(argv[at:at + 2 + len(passed)], ["--model", "test", *passed])
                (self.home / "called").unlink()
        self.assertEqual(
            worker.agy_command("gemini-4-neon", "high")[worker.agy_command("gemini-4-neon", "high").index("--effort"):][:2],
            ["--effort", "high"],
        )
        # What a tool does not know, or could read as more than one word, never reaches it.
        for name, *extra in [
            ("agy", "--model", "gemini-4-test", "--effort", 'high" x="'),
            ("claude", "--fast"),
            ("codex", "--effort", 'high" x="'),
            ("codex", "--effort", ""),
        ]:
            self.expect_failure(self.invoke(name, "--allow-remote", *extra))
        self.assertFalse((self.home / "called").exists())

    @unittest.skipIf(worker.WINDOWS, "fake CLIs are scripts")
    def test_a_devin_model_that_ended_without_a_word_is_asked_once_more_in_its_session(self):
        (self.home / "trusted").mkdir()
        silent = 'sys.exit("PRIVATE Error: Agent error: The model ended its turn without a response. Send a message to continue.")'
        answer = f"print({json.dumps(ANSWER)!r})"
        for first, second, listed, turns, stage in (
            (silent, answer, ["calm-river"], 2, None),
            (silent, silent, ["calm-river"], 2, "no_answer"),
            (silent, answer, [], 1, "no_answer"),
            (silent, answer, ["calm-river", "PRIVATE"], 1, "no_answer"),
            (silent, answer, [None], 1, "no_answer"),
            (silent, answer, [" "], 1, "no_answer"),
            (silent.replace("without a response", ""), answer, ["calm-river"], 1, "transport"),
        ):
            with self.subTest(second=second, listed=listed, stage=stage):
                self.fake_cli("devin", f"""
import json, os, pathlib, sys
home, args = pathlib.Path(os.environ["HOME"]), sys.argv[1:]
near = ["--process-model", "in-process"]
if args == ["--help"]:
    print("--process-model")
elif args[0] == "list":
    assert args == ["list", "--format", "json", *near] and pathlib.Path.cwd().name == "trusted"
    title = (home / "turns").read_text().split("\\n")[0][:80]
    mine = [dict(id=key, title=title) for key in {listed!r}]
    print(json.dumps([dict(id="no-title"), dict(id="loud-otter", title=None),
                      dict(id="old-tree", title="Request 1"), *mine, None]))
else:
    value = lambda name: args[args.index(name) + 1]
    said = pathlib.Path(value("--prompt-file")).read_text()
    with open(home / "turns", "a") as turns:
        turns.write(said + "\\0")
    assert "exec" in json.loads(pathlib.Path(value("--config")).read_text())["permissions"]["deny"]
    assert value("--model") == "test" and value("--process-model") == "in-process"
    if "--resume" in args:
        assert value("--resume") == "calm-river" and "repair the" not in said
        {second}
    else:
        assert "repair the" in said
        {first}
""")
                (self.home / "turns").unlink(missing_ok=True)
                end = self.invoke("devin", "--allow-remote", "--model", "test", "--devin-workspace", str(self.home / "trusted"))
                self.expect_stopped(end, stage) if stage else self.expect_ok(end)
                self.assertEqual((self.home / "turns").read_text().count("\0"), turns)
                if stage == "no_answer" and turns == 1:
                    self.assertIn(b"could not identify a single session to resume", end.stderr)
                    self.assertIn(b"'devin list --format json' in the same workspace", end.stderr)

    def test_a_second_message_to_devin_gets_only_the_time_that_is_left(self):
        seen = []

        def run_cli(args, argv, prompt, cwd, env, tmp, errors):
            seen.append(args.timeout)
            if len(seen) == 1:
                errors.write(worker.SILENT)
                raise subprocess.CalledProcessError(1, argv)
            return "said", 0, None

        def listed(*_, timeout, **__):
            self.assertEqual(timeout, 60)
            title = (self.home / "input.txt").read_text()
            return SimpleNamespace(stdout=json.dumps([dict(id="calm-river", title=title)]))

        def answer(*times):
            seen.clear()
            args = SimpleNamespace(timeout=100, devin_included=False, reading=worker.Reading())
            path = self.home / "input.txt"
            path.write_text("task")
            with patch.object(worker, "run_cli", run_cli), patch.object(worker, "cli_argv", list), \
                    patch("subprocess.run", listed), patch("time.monotonic", side_effect=times):
                return worker.devin_answer(args, ["devin"], path, self.home, {}, self.home)

        self.assertEqual(answer(10, 50, 70), ("said", None))
        self.assertEqual(seen, [100, 40])
        for times in ((10, 110), (10, 50, 111)):
            with self.subTest(times=times), self.assertRaises(TimeoutError):
                answer(*times)
            self.assertEqual(seen, [100])

    def test_only_macos_claude_uses_the_effective_os_username(self):
        self.env.update(
            USER="untrusted",
            LOGNAME="untrusted",
            ANTHROPIC_API_KEY="KEY_STUB",
            ANTHROPIC_AUTH_TOKEN="KEY_STUB",
            CLAUDE_CODE_OAUTH_TOKEN="KEY_STUB",
            ANTHROPIC_BASE_URL="https://example.invalid",
            ZAI_CODING_PLAN_KEY="glm-stub",
        )
        args = SimpleNamespace(provider="claude", model=None, effort=None, fast=False, timeout=2, quota_events=False, replace=False, console=None, release=None, project=None, steps=worker.Steps(), reading=worker.Reading())
        with (
            patch.dict(os.environ, self.env, clear=True),
            patch.object(sys, "platform", "darwin"),
            patch.object(os, "geteuid", return_value=1234),
            patch("pwd.getpwuid") as lookup,
            patch("subprocess.run") as run,
        ):
            run.return_value.returncode = 0
            lookup.return_value.pw_name = "fixture-user"
            worker.cli_request(args, "task", "writer", self.home)
            lookup.assert_called_once_with(1234)
            self.assertEqual(
                run.call_args.kwargs["env"],
                {
                    "HOME": str(self.home),
                    "PATH": str(self.home),
                    "LC_ALL": "en_US.UTF-8",
                    "USER": "fixture-user",
                },
            )
            lookup.reset_mock()
            with patch.object(sys, "platform", "linux"):
                worker.cli_request(args, "task", "writer", self.home)
                self.assertNotIn("USER", run.call_args.kwargs["env"])
            args.provider = "glm"
            worker.cli_request(args, "task", "writer", self.home)
            self.assertNotIn("USER", run.call_args.kwargs["env"])
            lookup.assert_not_called()

    def test_invalid_macos_username_is_private_and_stops_before_dispatch(self):
        args = SimpleNamespace(provider="claude", model=None, effort=None, fast=False, timeout=2, quota_events=True, replace=False, console=None, release=None, steps=worker.Steps())
        with (
            patch.dict(os.environ, self.env, clear=True),
            patch.object(sys, "platform", "darwin"),
            patch("pwd.getpwuid") as lookup,
            patch("subprocess.run") as run,
        ):
            lookup.side_effect = [
                KeyError("PRIVATE_STDERR"),
                OSError("PRIVATE_STDERR"),
                SimpleNamespace(pw_name=""),
                SimpleNamespace(pw_name="PRIVATE_STDERR\n"),
            ]
            for _ in range(4):
                with self.assertRaisesRegex(worker.Refusal, "^macOS account name unavailable$"):
                    worker.cli_request(args, "task", "writer", self.home)
            run.assert_not_called()

    def test_agy_requires_a_gemini_pin_and_strict_handshake(self):
        self.fake_cli("agy", """
import json, os, sys
from pathlib import Path
opts = sys.argv[1:]
assert "--no-server" in opts and "--disable-slash-commands" in opts
cfg = json.loads(opts[opts.index("--settings") + 1])
assert not cfg["useG1Credits"] and cfg["toolPermission"] == "strict"
assert "command(*)" in cfg["permissions"]["deny"]
assert "GEMINI_API_KEY" not in os.environ
Path.home().joinpath("init").touch()
print(json.dumps(dict(event="init",conversation_id="c",init=dict(
    cwd=os.getcwd(), model="gemini-4-test", permission_mode="auto"))), flush=True)
if sys.stdin.readline():
    Path.home().joinpath("leaked").touch()
""")
        self.env["GEMINI_API_KEY"] = "KEY_STUB"
        for flag in [[], ["--model", "other"], ["--model", "gemini-pro-orchestrator"]]:
            self.expect_failure(self.invoke("agy", "--allow-remote", *flag))
        self.assertFalse((self.home / "init").exists())
        self.observe("subscription", "available", "cli_present",
                     "agy", "--allow-remote", "--model", "gemini-4-test")
        self.assertFalse((self.home / "init").exists())
        self.expect_failure(self.invoke("agy", "--allow-remote", "--model", "gemini-4-test"))
        self.assertTrue((self.home / "init").exists())
        self.assertFalse((self.home / "leaked").exists())

    def test_agy_takes_the_newest_model_of_a_family(self):
        self.fake_cli("agy", """
import json, os, sys
from pathlib import Path
if sys.argv[1:] == ["models"]:
    print("Models\\n  gemini-neon-high\\tOld\\n  gemini-4-neon-high\\tNeon (High)\\n  gemini-4-neon-low\\tNeon (Low)\\n"
          "  gemini-5-neon-orchestrator\\tNot this\\n  gemini-10-helium-low\\tHelium (Low)\\nclaude-neon-99\\tOther")
    sys.exit()
Path.home().joinpath("asked").write_text(sys.argv[sys.argv.index("--model") + 1])
""")
        self.env["LC_SPOOL_TRACE"] = "1"
        for name, newest in [
            ("gemini-neon", "gemini-4-neon-high"),
            ("gemini-neon-low", "gemini-4-neon-low"),
            ("gemini-low", "gemini-10-helium-low"),
            ("gemini-neon-high", "gemini-neon-high"),
            ("gemini-9-any", "gemini-9-any"),
        ]:
            said = self.invoke("agy", "--allow-remote", "--model", name).stderr
            self.assertEqual((self.home / "asked").read_text(), newest)
            self.assertIn(json.dumps({"from": "tool", "model": newest}, separators=(",", ":")).encode(), said)
        (self.home / "asked").unlink()
        self.expect_failure(self.invoke("agy", "--allow-remote", "--model", "gemini-pro"))
        self.assertFalse((self.home / "asked").exists())

    def test_agy_accepts_only_one_clean_turn_for_the_acknowledged_session(self):
        import io
        def step(kind, **extra):
            return dict(event="step_update", step_update=dict(
                state="DONE", step_type=kind, conversation_id="c", **extra))
        def parse(events, steps=None):
            stream = io.BytesIO(b"".join((json.dumps(e) + "\n").encode() for e in events))
            return worker.agy_result(stream, "c", steps=steps)
        user, done = step("user_input"), step("agent_response")
        data = dict(status="SUCCESS", conversation_id="c", num_turns=1,
                    response=json.dumps(ANSWER), usage=dict(total_tokens=123))
        final = dict(event="result", result=data)
        self.assertEqual(parse([user, done, final]), (data["response"], 123))
        events = [user, *[step("thinking")] * 100, done, final]
        for on, calls in ((False, 0), (True, len(events))):
            with self.subTest(on=on):
                steps = Mock(on=on)
                self.assertEqual(parse(events, steps), (data["response"], 123))
                self.assertEqual(steps.feed.call_count, calls)
                self.assertEqual(steps.flush.call_count, calls)
        # Its total leaves out what came from the cache.
        usage = dict(input_tokens=100, output_tokens=23, cache_read_tokens=877, total_tokens=123)
        self.assertEqual(parse([user, done, dict(event="result", result=dict(data, usage=usage))])[1], 1000)
        display, thought = dict(event="PRIVATE_KIND"), step("PRIVATE_KIND")
        self.assertEqual(parse([display, user, display, done, display, final]), (data["response"], 123))
        self.assertEqual(parse([user, thought, done, final]), (data["response"], 123))
        for bad in (
            [user, done], [user, final], [done, final], [user, user, done, final],
            [user, done, final, final], [user, done, final, done],
            [user, step("tool"), done, final], [user, step("thinking", tool_name="x"), done, final], [user, step("agent_response", tool_info={}), final],
            [user, step("agent_response", subagent_info={}), final],
            [user, dict(event="error"), done, final],
            [user, done, final, display, done], [user, done, final, dict(display, error="PRIVATE")],
        ):
            with self.assertRaises(worker.Refusal):
                parse(bad)
        for replacement in (dict(status="ERROR"), dict(error="429"), dict(num_turns=True),
                            dict(num_turns=2), dict(conversation_id="other")):
            with self.assertRaises(worker.Refusal):
                parse([user, done, dict(event="result", result={**data, **replacement})])

    def test_agy_replacements_after_strict_handshake(self):
        self.fake_cli("agy", """
import json, os, sys
print(json.dumps(dict(event="redraw")), flush=True)
print(json.dumps(dict(event="init",conversation_id="c",init=dict(
    cwd=os.getcwd(), model="gemini-4-test", permission_mode="strict"))), flush=True)
prompt = json.loads(sys.stdin.readline())["message"]["content"]
assert '"replacements":' in prompt and '"edits":' not in prompt
for kind in ["user_input", "agent_response"]:
    print(json.dumps(dict(event="step_update", step_update=dict(
        state="DONE", step_type=kind, conversation_id="c"))))
print(json.dumps(dict(event="result", result=dict(
    conversation_id="c", status="SUCCESS", num_turns=1,
    response=%r, usage=dict(total_tokens=11)))))
print(json.dumps(dict(event="redraw")))
""" % json.dumps(REPLACEMENT))
        self.expect_ok(
            self.invoke("agy", "--allow-remote", "--model", "gemini-4-test", "--replace"),
            tokens=11,
        )

    def test_remote_opt_in(self):
        self.fake_cli("codex", FAKE_CLI)
        for name in (*worker.CLI, *worker.API):
            result = self.invoke(name, "--model", "test")
            self.expect_failure(result)
            self.assertIn(b"--allow-remote", result.stderr)
        self.assertFalse((self.home / "called").exists())
        self.expect_failure(self.invoke("codex", "--key", "KEY_STUB"))
        self.expect_failure(self.invoke("ollama", "--model", "foo:cloud"))
        self.expect_failure(self.invoke("local", "--model", "x", "--port", "0"))

    def test_reject_invalid_inputs_before_dispatch(self):
        self.fake_cli("claude", FAKE_CLI)
        for change in (
            {"role": "admin"},
            {"version": True},
            {"files": {"src": 42}},
            {"writable": ["outside.py"]},
            {"writable": "x.py"},
            {"briefs": [{}]},
            {"feedback": ["x"]},
        ):
            self.expect_stopped(self.invoke("claude", "--allow-remote", request=dict(REQUEST, **change)))
        for timeout in (0, -1, True, False, 1.5, "soon", None):
            with self.subTest(timeout=timeout):
                request = dict(REQUEST, timeout_ms=timeout)
                result = self.invoke("claude", "--allow-remote", request=request)
                self.expect_stopped(result)
                self.assertIn(b"timeout_ms must be a positive integer", result.stderr)
        # Never with 1. From another computer that says nothing, and the job would wait.
        for request in (b"", b"{", b"\xff", b"[]", b"{}", b'{"version":1,"version":1}', b" " * worker.LIMIT + b"{}"):
            result = self.invoke("claude", "--allow-remote", request=request)
            self.expect_stopped(result)
            self.assertTrue(result.stderr.strip())
        self.assertIn(b"request too large", result.stderr)
        self.assertFalse((self.home / "called").exists())

    def test_refuse_tool_injection_and_generated_usage(self):
        for proposal in (
            {"edits": {}, "brief": "no edits"},
            {"edits": {"out.py": "x"}, "brief": "bad path"},
            dict(ANSWER, tokens=1),
            dict(ANSWER, tool_calls=["execute"]),
        ):
            with self.assertRaises(worker.Refusal):
                worker.proposal(REQUEST, json.dumps(proposal), None)
        with self.assertRaises(worker.Refusal):
            worker.proposal(dict(REQUEST, role="reader"), json.dumps(ANSWER), None)
        with self.assertRaises(worker.Refusal):
            worker.decode('{"x":1,"x":2}')
        result = worker.proposal(
            dict(REQUEST, role="reader"), json.dumps({"brief": "☃" * 2000, "edits": {}}), None
        )
        self.assertEqual(len(result["brief"].encode()), 4095)
        self.assertNotIn("tokens", result)

    def test_a_question_to_the_operator_needs_no_change_and_is_never_cut_off(self):
        ask = "Ask the operator: Which name? I would take quiet."
        for role in ("reader", "writer"):
            self.assertIn('"Ask the operator:"', worker.instructions(role))
        for replace in (False, True):
            reply = dict(brief="☃" * 2000 + "\n" + ask, **({"replacements": []} if replace else {"edits": {}}))
            result = worker.proposal(REQUEST, json.dumps(reply), None, replace=replace)
            self.assertEqual(result["edits"], {})
            self.assertTrue(result["brief"].endswith("☃\n\n" + ask), result["brief"][-60:])
            self.assertLessEqual(len(result["brief"].encode()), 4096)
        for changes in (None, False, 0, "", {}):
            reply = dict(brief=ask, replacements=changes)
            with self.subTest(changes=changes), self.assertRaises(worker.Refusal):
                worker.proposal(REQUEST, json.dumps(reply), None, replace=True)

    def test_an_agent_that_needs_nothing_asks_nothing(self):
        def asks(text):
            reply = dict(brief="Done.\n\n**Ask the operator:** " + text, edits={})
            return worker.proposal(REQUEST, json.dumps(reply), None)["brief"]

        # The same lines are in `src/inbox.rs`.
        for text in (
            "None", "none.", "N/A", "n/a.", "Nothing", "no", "No.", "-", "...", "None at this time.", "None at the moment",
            "None needed.", "No questions", "No questions at this time.", "No further input needed from the operator.",
            "No need to ask.", "Not applicable.", "**None.**", '"None."', "(none)", "`N/A`", "None, thanks!",
            "**None.** The change is complete.", "None. I would merge it as it is.", "N/A - the fix is complete",
            "Nothing — all tests pass.", "No questions: the names are clear.",
        ):
            with self.subTest(text), self.assertRaises(worker.Refusal):  # It changed nothing and asks nothing.
                asks(text)
            brief = "Done.\n\n**Ask the operator:** " + text
            self.assertEqual(worker.proposal(REQUEST, json.dumps(dict(ANSWER, brief=brief)), None)["brief"], brief)
        for text in (
            "None of the names fit. I would take quiet.", "None. Or should I drop the old name?",
            "Nothing says which name to use. I would take quiet.", "No test covers this. I would add one.",
            "No. 5 is broken. I would leave it out.", "No input for this task. I would skip it.",
            "No key is set, so I need one.", "No? I would keep it.", "No further action needed, but I need a key.",
            "Not sure which name. I would take quiet.", "N of the names is free. I would take it.",
        ):
            with self.subTest(text):
                self.assertTrue(asks(text).endswith(text))
        self.assertTrue(asks("None of them?\n- yes\n- no"))
        self.assertTrue(asks("Nothing\n- one\n- two"))
        with self.assertRaises(worker.Refusal):
            asks("None.\n\nWhich file did you mean by it?")

    def test_replacements_are_simultaneous_literal_splices_of_original_files(self):
        files = {"x.py": "🧰 αβ+\r\nEND", "a b.py": 'cost = "$1.00"\n', "guide": "read-only"}
        request = dict(REQUEST, files=files.copy(), writable=["x.py", "a b.py"])
        operations = [
            dict(file="x.py", before="\r\nEND", after="\r\nβ"),
            dict(file="a b.py", before='"$1.00"', after=r'r"\1"'),
            dict(file="x.py", before="α", after="β"),
            dict(file="x.py", before="β", after="gamma"),
        ]
        expected = {"x.py": "🧰 βgamma+\r\nβ", "a b.py": 'cost = r"\\1"\n'}
        for order in (operations, operations[::-1]):
            content = json.dumps(dict(brief="ok", replacements=order))
            result = worker.proposal(request, content, 17, replace=True)
            self.assertEqual(result, dict(brief="ok", edits=expected, tokens=17))
            self.assertEqual(request["files"], files)

    def test_replacements_require_exact_shape_scope_and_unique_disjoint_matches(self):
        files = {"x.py": "ababa XYZ", "guide": "ababa"}
        request = dict(REQUEST, files=files.copy())
        first = dict(file="x.py", before="ababa", after="PRIVATE_STDERR")
        for ops in (
            [], {}, "bad", [None], [1], [dict(first, lines=2)], [dict(first, after=None)],
            [dict(first, file="guide")], [dict(first, file="./x.py")],
            [dict(first, file="../outside")], [dict(first, before="")],
            [dict(first, before="aba")], [dict(first, after="")], [dict(first, after="ababa")],
            [dict(file="x.py", before="ababa")], [dict(first, before="missing")],
            [first, first], [first, dict(first, after="different")],
            [first, dict(first, before="baba")], [first, dict(first, before="PRIVATE_STDERR", after="B")],
            [dict(first, before="X", after="XY"), dict(first, before="YZ", after="Z")],
        ):
            with self.subTest(ops=ops), self.assertRaises(worker.Refusal):
                worker.proposal(request, json.dumps(dict(brief="ok", replacements=ops)), None, replace=True)
        self.assertEqual(request["files"], files)
        for invalid in (
            json.dumps(ANSWER), json.dumps(dict(REPLACEMENT, edits={})),
            json.dumps(dict(REPLACEMENT, tokens=22)), json.dumps(dict(REPLACEMENT, brief=" ")),
            json.dumps(REPLACEMENT).replace('"after":', '"after":"bad","after":'),
        ):
            with self.assertRaises(worker.Refusal):
                worker.proposal(REQUEST, invalid, None, replace=True)
        with self.assertRaises(worker.Refusal):
            worker.proposal(REQUEST, json.dumps(REPLACEMENT), None)
        with self.assertRaises(worker.Refusal):
            worker.proposal(dict(REQUEST, role="reader"), json.dumps(REPLACEMENT), None, replace=True)

    def test_replacements_count_limit_and_no_partial_or_oversized_wire_reply(self):
        ops = [
            dict(file="x.py", before=f"<{i}>", after="!")
            for i in range(worker.MAX_REPLACEMENTS + 1)
        ]
        request = dict(REQUEST, files={"x.py": "".join(op["before"] for op in ops)})
        full = json.dumps(dict(brief="ok", replacements=ops[:-1]))
        reply = worker.proposal(request, full, None, replace=True)
        self.assertEqual(reply["edits"]["x.py"], "!" * worker.MAX_REPLACEMENTS + ops[-1]["before"])
        with self.assertRaises(worker.Refusal):
            worker.proposal(request, json.dumps(dict(brief="ok", replacements=ops)), None, replace=True)
        with self.assertRaises(worker.Refusal):
            worker.proposal(request, full + " " * worker.LIMIT, None, replace=True)

        # A small model response can still expand beyond the controller's byte limit.
        large = dict(REQUEST, files={"x.py": "x = -1" + "a" * (worker.LIMIT - 512)})
        self.assertLess(len(json.dumps(large).encode()), worker.LIMIT)
        first = REPLACEMENT["replacements"][0]
        for operations, check in (
            ([first, dict(first, before="PRIVATE_STDERR")], self.expect_edit_rejection),
            ([dict(first, after="🧰" * 256)], self.expect_failure),
        ):
            raw = json.dumps(dict(brief="PRIVATE_STDERR", replacements=operations))
            self.fake_cli("codex", f"import sys\nsys.stdin.read()\nprint({raw!r})")
            result = self.invoke("codex", "--allow-remote", "--replace", request=large)
            check(result)
        self.assertIn(b"reply too large", result.stderr)

    def test_a_bad_match_says_which_replacement_to_fix_and_how(self):
        request = dict(REQUEST, files={"x.py": "ababa x = -1"})
        first = REPLACEMENT["replacements"][0]
        for ops, hint in (
            ([first, dict(first, before=first["after"], after="x = 2")],
             "replacement 2 has no match. Copy 'before' exactly from the original file"),
            ([dict(first, before="aba")],
             "replacement 1 matches more than once. Add the same context to 'before' and 'after'"),
        ):
            with self.subTest(ops=ops):
                with self.assertRaises(worker.EditRejected) as caught:
                    worker.expand_replacements(request, ops)
                self.assertEqual(str(caught.exception), hint)

    def test_complete_writer_replacements_can_report_literal_rejection(self):
        first = REPLACEMENT["replacements"][0]
        for ops in (
            [dict(first, before="missing")],
            [dict(first, file="guide")],
            [dict(first, before="aba")],  # two overlapping matches
            [first, first],
            [first, dict(first, before="-1")],
            [dict(first, after=first["before"])],
        ):
            raw = json.dumps(dict(brief="PRIVATE_STDERR", replacements=ops))
            self.fake_cli("codex", f"import sys\nsys.stdin.read()\nprint({raw!r})")
            request = dict(REQUEST, files={"x.py": "ababa x = -1", "guide": "x = -1"})
            with self.subTest(ops=ops):
                self.expect_edit_rejection(
                    self.invoke("codex", "--allow-remote", "--replace", request=request)
                )

    def test_no_edit_receipt_for_ambiguous_or_malformed_cli_output(self):
        miss = dict(file="x.py", before="missing", after="PRIVATE_STDERR")
        failed = dict(brief="fix", replacements=[miss])
        text = json.dumps(failed)
        jobs = []
        for raw in (
            EDIT_RECEIPT.decode(), text[:-1], text + text, json.dumps(ANSWER),
            json.dumps(dict(failed, tokens=10)), json.dumps(dict(failed, brief=" ")),
            text.replace('"before":', '"before":"bad","before":'),
            *(json.dumps(dict(failed, replacements=ops)) for ops in (
                {}, [], [miss] * (worker.MAX_REPLACEMENTS + 1), [miss, None],
                [miss, dict(miss, after="")], [miss, dict(miss, before=False)],
                [miss, dict(miss, after="\ud800")], [miss, dict(miss, extra=1)],
            )),
        ):
            jobs.append((
                {"raw": raw},
                lambda copy, raw=raw: (
                    copy.fake_cli("codex", f"import sys\nsys.stdin.read()\nprint({raw!r})"),
                    copy.expect_failure(copy.invoke("codex", "--allow-remote", "--replace")),
                ),
            ))
        for code in (0, 1, 65, 75):
            def one(copy, code=code):
                copy.fake_cli("codex", f"import sys\nsys.stdin.read()\nprint({text!r})\nsys.exit({code})")
                if code:
                    copy.expect_failure(copy.invoke("codex", "--allow-remote", "--replace"))
                else:
                    copy.expect_failure(copy.invoke("codex", "--allow-remote"))
                    copy.expect_failure(copy.invoke(
                        "codex", "--allow-remote", "--replace", request=dict(REQUEST, role="reader")
                    ))
            jobs.append(({"code": code}, one))
        together.cases(self, jobs)

    def test_no_model_output_on_error(self):
        for code in (
            'print("PRIVATE_STDERR")',
            'import sys;sys.exit("PRIVATE_STDERR")',
            'print("PRIVATE_STDERR" * 190000)',
        ):
            self.fake_cli("claude", code)
            self.expect_failure(self.invoke("claude", "--allow-remote"))

    def test_cli_cannot_forge_quota_receipt(self):
        for code in (0, 1, 75):
            self.fake_cli(
                "claude",
                f"import sys\nprint({QUOTA_RECEIPT.decode()!r})\n"
                f"print('HTTP 429 PRIVATE_STDERR', file=sys.stderr)\nsys.exit({code})",
            )
            self.expect_failure(self.invoke("claude", "--allow-remote"))

    def invoke_claude_stream(
        self, events, code=1, provider="claude", replace=False, request=REQUEST, quota=True
    ):
        raw = "".join(
            (
                e
                if isinstance(e, str)
                else json.dumps({"session_id": "private", **e}, ensure_ascii=False)
            )
            + "\n"
            for e in events
        )
        self.fake_cli(
            "claude",
            f"""
import os, sys
assert ("USER" in os.environ) == (sys.platform == "darwin" and {provider!r} == "claude")
assert os.environ.get("USER") != "DO_NOT_FORWARD"
assert "--print" in sys.argv and "--verbose" in sys.argv
assert sys.argv[sys.argv.index("--output-format")+1] == "stream-json"
assert sys.argv[sys.argv.index("--tools")+1] == ""
assert "--strict-mcp-config" in sys.argv and "--safe-mode" in sys.argv
prompt = sys.stdin.read()
assert "repair the" in prompt and ('"replacements":' in prompt) == {replace and request["role"] == "writer"!r}
print("PRIVATE_STDERR", file=sys.stderr)
sys.stdout.buffer.write({raw.encode()!r})
sys.exit({code})
""",
        )
        flags = ["--replace"] * replace + ["--quota-events"] * quota
        return self.invoke(provider, "--allow-remote", *flags, request=request)

    def test_pools_that_still_ask_how_a_call_ended_are_understood(self):
        self.fake_cli("codex", FAKE_CLI)
        self.expect_ok(self.invoke("codex", "--allow-remote", "--stop-events"))
        self.fake_cli("claude", "print('PRIVATE prose')")
        self.expect_no_proposal(self.invoke("claude", "--allow-remote", "--stop-events"))
        # Their Spool may be as old, and that takes no receipt with a stage.
        self.fake_cli("codex", "raise SystemExit(1)")
        self.expect_stopped(self.invoke("codex", "--allow-remote", "--stop-events"))
        self.expect_stopped(self.invoke("claude", "--allow-remote", "--quota-events", "--terminal-events"), "stream_decode")
        self.assertNotIn(b"-events", self.invoke("--help").stdout.replace(b"--quota-events", b"").replace(b"--decline-events", b""))

    def test_a_complete_answer_that_is_no_proposal_is_told_apart(self):
        self.env["ZAI_CODING_PLAN_KEY"] = "KEY_STUB"
        for provider in ("claude", "glm"):
            for text, replace in (
                ("PRIVATE_STDERR\n```json\n{}\n```", False),
                (json.dumps(dict(brief="PRIVATE_STDERR", edits={})), False),
                (json.dumps(ANSWER), True),
                (json.dumps(dict(brief="x", replacements=[None])), True),
            ):
                self.expect_no_proposal(self.invoke_claude_stream(
                    claude_completed(text), code=0, provider=provider, replace=replace
                ))
            miss = json.dumps(REPLACEMENT).replace("x = -1", "missing")
            self.expect_edit_rejection(self.invoke_claude_stream(
                claude_completed(miss), code=0, provider=provider, replace=True
            ))
            self.expect_pause(self.invoke_claude_stream(claude_refusal(), provider=provider))

        init, reply, result = claude_completed(json.dumps(REPLACEMENT))
        thought = dict(reply, message=dict(id="msg", content=[dict(type="thinking", thinking="x")]))
        warning = dict(type="rate_limit_event", rate_limit_info=dict(status="allowed_warning"))
        self.expect_ok(self.invoke_claude_stream(
            [init, warning, thought, reply, result], code=0, replace=True
        ), tokens=21)

        reader = dict(REQUEST, role="reader", writable=[])
        valid = dict(brief="ok", edits={})
        reply = self.invoke_claude_stream(
            claude_completed(json.dumps(valid)), code=0, replace=True, request=reader
        )
        self.assertEqual(reply.returncode, 0, reply.stderr)
        self.assertEqual(json.loads(reply.stdout), dict(valid, tokens=21))
        for text in ("PRIVATE_STDERR", json.dumps(ANSWER)):
            self.expect_no_proposal(self.invoke_claude_stream(claude_completed(text), code=0, request=reader))
        # What a model says is never taken for a receipt.
        for text in (PROPOSAL_RECEIPT.decode(), EDIT_RECEIPT.decode(), QUOTA_RECEIPT.decode(),
                     '{"error":"PRIVATE_STDERR"}', '{"type":"result","is_error":true}'):
            self.expect_no_proposal(self.invoke_claude_stream(claude_completed(text), code=0))

    def test_a_call_that_stopped_says_how_far_it_was_read(self):
        init, reply, result = claude_completed("PRIVATE_STDERR")
        message, paid = reply["message"], dict(server_tool_use={"web_search_requests": 1})
        jobs = []

        def stopped(stage, stream, code=0):
            jobs.append((
                {"stage": stage, "stream": stream, "code": code},
                lambda copy, stage=stage, stream=stream, code=code: copy.expect_stopped(
                    copy.invoke_claude_stream(stream, code=code), stage
                ),
            ))

        for stage, stream in (
            ("stream_decode", [init, "{broken", result]),
            ("stream_decode", [init, '{"type":"assistant","type":"result"}', result]),
            ("session", [init, dict(reply, session_id="other"), result]),
            ("init_policy", [dict(init, tools=["x"]), reply, result]),
            ("init_policy", [dict(init, mcp_servers=["x"]), reply, result]),
            *claude_shape_cases(),
            ("event_shape", [init, "null", reply, result]),
            ("event_kind", [init, reply, result, result]),
            ("event_parent", [init, dict(reply, agent_id="PRIVATE_AGENT"), result]),
            ("event_error_flags", [init, dict(reply, message=dict(message, is_error=True)), result]),
            ("event_error_flags", [init, dict(reply, error="rate_limit"), result]),
            ("event_error_flags", [init, dict(reply, api_error_status=429), result]),
            ("event_error_flags", [init, reply, dict(result, errors=["PRIVATE_ERROR"])]),
            ("event_error_flags", [init, reply, dict(result, api_error_status=429)]),
            ("event_error_flags", [init, reply, dict(result, aborted=True)]),
            ("event_empty_text", [init, reply, dict(result, result=" ")]),
            ("terminal", [init, reply]),
            ("text_mismatch", [init, reply, dict(result, result="different")]),
            ("usage", [init, dict(reply, message=dict(message, usage=paid)), result]),
            ("usage", [init, reply, dict(result, usage=paid)]),
            ("usage", [init, reply, dict(result, modelUsage={"model": {"webSearchRequests": 1}})]),
        ):
            stopped(stage, stream)
        for change in (
            dict(is_error=True), dict(is_error=0), dict(subtype="error_max_turns"),
            dict(num_turns=2), dict(terminal_reason="aborted_streaming"),
            dict(permission_denials=["x"]), dict(stop_reason="tool_use"), dict(queued_turn_count=1),
            dict(earlier_results=["x"]), dict(deferred_tool_use={"id": "x"}), dict(local_command=True),
        ):
            stopped("terminal", [init, reply, dict(result, **change)])
        for code, stage in ((1, "terminal"), (66, "transport"), (75, "transport")):
            stopped(stage, [init, reply, result], code)
        together.cases(self, jobs)

    def test_a_reply_totals_tokens_once_across_models(self):
        init, reply, result = claude_completed("done")
        result["modelUsage"] = {f"model-{n}": dict(inputTokens=3, outputTokens=4) for n in range(100)}
        for failed in (False, True):
            end = dict(result, is_error=failed, stop_reason="max_tokens" if failed else "end_turn")
            stream = io.BytesIO("\n".join(map(json.dumps, (init, reply, end))).encode())
            with self.subTest(failed=failed), patch.object(worker, "total", wraps=worker.total) as total:
                if failed:
                    with self.assertRaises(worker.Unfinished) as caught:
                        worker.stream_reply("claude", stream, code=1)
                    self.assertEqual((caught.exception.stage, caught.exception.tokens), ("reply_size", 700))
                else:
                    self.assertEqual(worker.stream_reply("claude", stream), ("done", 700))
                total.assert_called_once()

    def test_odd_details_beside_a_complete_answer_do_not_count(self):
        init, reply, result = claude_completed("done")
        message, frame = reply["message"], claude_progress()
        empty = dict.fromkeys(("server_tool_use", "cache_creation_input_tokens", "cache_read_input_tokens"))
        thought = dict(reply, message=dict(id="other", content=[
            dict(type="thinking"), dict(type="thinking", thinking=None), dict(type="redacted_thinking"),
        ]))

        def answered(*stream, tokens=21):
            raw = "".join(json.dumps(dict(event, session_id="private")) + "\n" for event in stream)
            with self.subTest(stream=stream):
                self.assertEqual(worker.claude_result(raw, 0), ("done", tokens))

        for usage, tokens in (
            (None, None), ({}, None), (dict(input_tokens=0, output_tokens=0), None),
            (dict(input_tokens=1, output_tokens=True), None), (dict(input_tokens=-1, output_tokens=1), None),
            (dict(output_tokens=9), 9), (dict(input_tokens=12, output_tokens=0), 12),
            (dict(empty, input_tokens=12, output_tokens=9), 21),
        ):
            answered(init, reply, dict(result, usage=usage), tokens=tokens)
        for change in (
            dict(errors=None), dict(errors=[]), dict(aborted=None), dict(terminal_reason=None), dict(permission_denials=None),
            dict(queued_turn_count=None), dict(earlier_results=None), dict(local_command=False), dict(structured_output={}),
            dict(total_cost_usd=None), dict(total_cost_usd=-1), dict(modelUsage=None), dict(modelUsage={"model": None}),
            dict(modelUsage={"model": dict(inputTokens=None, webSearchRequests=None)}),
        ):
            answered(init, reply, dict(result, **change))
        needed = ("type", "subtype", "is_error", "result", "num_turns", "stop_reason")
        answered(init, reply, {name: result[name] for name in needed}, tokens=None)
        for change in (
            dict(usage=None), dict(usage=dict(empty, output_tokens=None)), dict(usage=dict(server_tool_use={"web_search_requests": 0})),
            dict(id=""), dict(id=None), dict(role=None), dict(type=None),
            dict(stop_reason="tool_use"), dict(stop_reason="stop_sequence"), dict(stop_reason="stop"),
        ):
            answered(init, dict(reply, message=dict(message, **change)), result)
        answered(dict(init, plugins=None, errors=None), dict(reply, aborted=None), result)
        answered(init, thought, reply, result)
        for odd in (dict(uuid="PRIVATE_ID"), dict(user_message_uuid=None), dict(estimated_tokens="many"), dict(more=1)):
            answered(init, frame, dict(frame, **odd), reply, frame, result)

    def test_thinking_progress_is_ignored_only_with_a_complete_reply(self):
        init, reply, result = claude_completed(json.dumps(REPLACEMENT))
        turn = "271bac27-022f-4894-a5da-632601228a19"
        first = dict(claude_progress(), user_message_uuid=turn)
        second = dict(claude_progress(2, 12, 4), user_message_uuid=turn)
        third = dict(claude_progress(3, 1, 1), user_message_uuid=turn)
        thought = dict(reply, message=dict(
            id="msg", content=[dict(type="thinking", thinking="PRIVATE_THOUGHT")]
        ))
        redacted = dict(reply, message=dict(
            id="msg", content=[dict(type="redacted_thinking", data="PRIVATE_DATA")]
        ))
        for frames in ([claude_progress()], [first, second, thought, third, redacted]):
            self.expect_ok(self.invoke_claude_stream(
                [init, *frames, reply, result], code=0, replace=True
            ), tokens=21)
        for stage, stream in (
            ("terminal", [init, first, result]),
            ("terminal", [init, first, reply]),
            ("text_mismatch", [init, first, reply, dict(result, result="PRIVATE_TEXT")]),
        ):
            self.expect_stopped(self.invoke_claude_stream(stream, code=0), stage)
        bad_init, bad_reply, bad_result = claude_completed("PRIVATE_TEXT")
        self.expect_no_proposal(self.invoke_claude_stream([bad_init, first, bad_reply, bad_result], code=0))

    def test_thinking_progress_precludes_quota_pause_even_with_zero_usage(self):
        init, *rest = claude_refusal()
        for progress in (claude_progress(), claude_progress(1, 0, 0)):
            self.expect_stopped(self.invoke_claude_stream([init, progress, *rest]), "terminal")

    def test_lines_for_a_display_cost_no_answer_and_no_pause(self):
        # Claude Code 2.1.355 writes the first two of these, the first one before "init".
        redraw = dict(type="system", subtype="ui_invalidate", event="ui.render")
        status = dict(type="system", subtype="status", status="requesting")
        unknown = dict(type="system", subtype="PRIVATE_SUBTYPE"), dict(type="PRIVATE_KIND")
        init, reply, result = claude_completed(json.dumps(REPLACEMENT))
        for stream in (
            [redraw, init, reply, result], [redraw, redraw, init, status, reply, redraw, result, redraw],
            [*unknown, init, *unknown, reply, *unknown, result, *unknown], [init, *[claude_progress()] * 400, reply, result],
        ):
            self.expect_ok(self.invoke_claude_stream(stream, code=0, replace=True), tokens=21)
        self.expect_stopped(self.invoke_claude_stream([redraw, dict(init, tools=["x"]), reply, result], code=0), "init_policy")
        self.expect_stopped(self.invoke_claude_stream([redraw, reply, result], code=0), "init_policy")
        self.expect_stopped(self.invoke_claude_stream([redraw, status], code=0), "stream_decode")
        # A refusal at the limit is a pause only while nothing says that more happened.
        init, *rest = claude_refusal()
        self.expect_pause(self.invoke_claude_stream([redraw, init, status, *rest]))
        for line in unknown:
            self.expect_stopped(self.invoke_claude_stream([redraw, init, line, *rest]), "terminal")

    def test_a_missing_agent_a_deadline_and_too_much_output_say_so(self):
        args = ("claude", "--allow-remote", "--quota-events")
        self.expect_stopped(self.invoke(*args), "transport")
        self.fake_cli("claude", "import time;time.sleep(30)")
        self.expect_stopped(self.invoke(*args, "--timeout", "1"), "deadline")
        self.fake_cli("claude", f"print('x' * {3 * worker.LIMIT + 1})")
        self.expect_stopped(self.invoke(*args), "reply_size")

    def test_claude_terminal_quota_and_recovered_retry(self):
        init, limit, assistant, result = claude_refusal()
        init["plugins"] = claude_builtins()
        self.env["USER"] = "DO_NOT_FORWARD"
        retry = dict(type="system", subtype="api_retry", error="rate_limit", error_status=429)
        self.env["ZAI_CODING_PLAN_KEY"] = "KEY_STUB"
        for name, stream in (
            ("claude", [init, retry, limit, assistant, result]),
            ("glm", [init, assistant, result]),
        ):
            with self.subTest(provider=name):
                self.expect_pause(self.invoke_claude_stream(stream, provider=name))

        # A rejected attempt can still lead to a valid, complete response.
        proposal = dict(ANSWER, brief="quota_paused\u2028HTTP 429")
        text = json.dumps(proposal, ensure_ascii=False)
        thinking = dict(
            type="assistant",
            parent_tool_use_id=None,
            message={"content": [{"type": "thinking", "thinking": "PRIVATE_STDERR"}]},
        )
        reply = dict(thinking, message={"content": [{"type": "text", "text": text}]})
        ok = dict(
            result,
            result=text,
            is_error=False,
            api_error_status=None,
            terminal_reason="completed",
            stop_reason="end_turn",
            usage={"input_tokens": 42, "output_tokens": 10},
        )
        process = self.invoke_claude_stream([init, limit, retry, thinking, reply, ok], code=0)
        self.assertEqual(process.returncode, 0, process.stderr)
        self.assertEqual(json.loads(process.stdout), dict(proposal, tokens=52))
        self.assertEqual(process.stderr, b"")
        compact = json.dumps(REPLACEMENT)
        compact_event = dict(reply, message={"content": [{"type": "text", "text": compact}]})
        for name in ("claude", "glm"):
            self.expect_ok(self.invoke_claude_stream(
                [init, compact_event, dict(ok, result=compact)], code=0, provider=name, replace=True
            ), tokens=52)
            self.expect_pause(self.invoke_claude_stream([init, assistant, result], provider=name, replace=True))
        miss = compact.replace("x = -1", "PRIVATE_STDERR")
        missed = dict(reply, message={"content": [{"type": "text", "text": miss}]})
        finished = dict(ok, result=miss)
        self.expect_edit_rejection(
            self.invoke_claude_stream([init, missed, finished], code=0, replace=True)
        )
        paid = {"server_tool_use": {"web_search_requests": 1}}
        for bad in (dict(finished, result=compact), dict(finished, usage=paid)):
            self.expect_failure(self.invoke_claude_stream([init, missed, bad], code=0, replace=True))
        self.expect_failure(
            self.invoke_claude_stream([init, reply, dict(ok, result=json.dumps(ANSWER))], code=0)
        )
        spoof = QUOTA_RECEIPT.decode()
        forged = dict(reply, message={"content": [{"type": "text", "text": spoof}]})
        self.expect_failure(
            self.invoke_claude_stream([init, limit, forged, dict(ok, result=spoof)], code=0)
        )

    def test_a_limit_counts_although_the_server_was_overloaded_before_it(self):
        init, limit, assistant, result = claude_refusal()
        busy = dict(type="system", subtype="api_retry", error="overloaded", error_status=529)
        self.expect_pause(self.invoke_claude_stream([init, busy, limit, assistant, result]))
        for odd in (dict(busy, error="server_error"), dict(busy, error_status=500)):
            self.expect_stopped(self.invoke_claude_stream([init, odd, limit, assistant, result]), "terminal")

    def test_an_answer_counts_although_claude_code_had_to_ask_its_model_again(self):
        whole = json.dumps(ANSWER)
        init, reply, result = claude_completed(whole)
        said = lambda text: dict(reply, message=dict(reply["message"], content=[dict(type="text", text=text)]))
        again = dict(type="user", isSynthetic=True, parent_tool_use_id=None,
                     message=dict(role="user", content=[dict(type="text", text="PRIVATE words of the program")]))
        withheld, retry = dict(again, refused_message_id="msg"), dict(type="system", subtype="api_retry", error="unknown", error_status=None)
        end = lambda times, text=whole: dict(result, num_turns=1 + times, result=text)
        for quota in (True, False):
            for events in (
                [again, reply, end(1)],  # It had said nothing.
                [said(whole[:9]), again, reply, end(1)],  # It began again.
                [said(whole[:9]), again, said(whole[9:]), end(1, whole[9:])],  # Its result is only the rest.
                [said(whole[:9]), again, said(whole[9:20]), again, said(whole[20:]), end(2, whole[20:])],
                [said("PRIVATE_STDERR"), withheld, said(whole[:9]), again, said(whole[9:]), end(2, whole[9:])],
                [said(whole[:9]), again, retry, said(whole[9:]), end(1, whole[9:])],
            ):
                with self.subTest(quota=quota, events=events):
                    self.expect_ok(self.invoke_claude_stream([init, *events], code=0, quota=quota), tokens=21)
        # A line that a person or a tool could have written is still none of these.
        for stage, events in (
            ("terminal", [again, reply, end(0)]), ("terminal", [reply, end(1)]),
            ("event_kind", [dict(again, isSynthetic=None), reply, end(0)]),
            ("event_block_kind", [dict(again, message=dict(content=[dict(type="tool_result")])), reply, end(1)]),
            ("event_parent", [dict(again, parent_tool_use_id="x"), reply, end(1)]),
            ("event_retry", [reply, retry, end(0)]),
        ):
            with self.subTest(events=events):
                self.expect_stopped(self.invoke_claude_stream([init, *events], code=0), stage)

    def test_a_refusal_and_an_answer_that_is_too_long_are_used_attempts_in_claude_code(self):
        init, reply, result = claude_completed("PRIVATE_STDERR")
        told = lambda error, **more: dict(reply, error=error, message=dict(reply["message"], **more))
        bad = dict(result, is_error=True, terminal_reason="api_error", api_error_status=None)
        for quota in (True, False):
            for stage, events in (
                ("refused", [reply, told("invalid_request", stop_reason="refusal"), dict(bad, stop_reason="refusal")]),
                ("reply_size", [reply, told("max_output_tokens"), dict(bad, stop_reason="stop_sequence")]),
            ):
                with self.subTest(stage=stage, quota=quota):
                    self.expect_end(self.invoke_claude_stream([init, *events], quota=quota), 66,
                                    b'{"version":1,"status":"proposal_rejected","stage":"%s"}' % stage.encode())

    def test_a_block_of_code_around_an_answer_does_not_count(self):
        whole = json.dumps(ANSWER)
        block = f"```json\n{whole}\n```"
        crlf = f"```json\r\n{whole}\r\n```\r\n"
        for text in (block, crlf, f"Here is the change.\n\n```\n{whole}\n```\n\nIt is short.",
                     "```json\n" + json.dumps(ANSWER, indent=2) + "\n```\n"):
            self.expect_ok(self.invoke_claude_stream(claude_completed(text), code=0), tokens=21)
        # Nobody can tell which of two is meant.
        for text in (f"{block}\n{block}", f"{block}\n{crlf}", f"```json\n{whole}"):
            self.expect_no_proposal(self.invoke_claude_stream(claude_completed(text), code=0))

    def ends(self, name, *events):
        """Its tool prints these events and fails."""
        lines = "\n".join(map(json.dumps, events))
        self.fake_cli(name, f"import sys\nif sys.argv[1:] != ['models']: print({lines!r}); sys.exit(1)")
        return self.invoke(name, "--allow-remote")

    def test_a_codex_that_nobody_is_signed_in_to_or_without_its_model_says_so(self):
        began = [dict(type="thread.started"), dict(type="turn.started")]
        refresh = "Your access token could not be refreshed"
        # As Codex 0.180 prints them.
        for stage, said in (
            ("signed_out", refresh + " because your refresh token was revoked. Please log out and sign in again."),
            ("signed_out", refresh + " because you have since logged out or signed in to another account. Please sign in again."),
            ("signed_out", refresh + ". Please log out and sign in again."),
            ("signed_out", "unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: PRIVATE_URL"),
            ("no_model", json.dumps(dict(detail="The 'gpt-7' model is not supported when using Codex with a ChatGPT account."))),
            ("no_model", "The model `gpt-7` does not exist or you do not have access to it."),
            ("no_model", "The requested model 'gpt-7' does not exist."),
        ):
            with self.subTest(said=said):
                self.expect_stopped(self.ends("codex", *began, dict(type="error", message=said), dict(type="turn.failed", error=dict(message=said))), stage)
            # A model can write the same.
            spoken = dict(type="item.completed", item=dict(type="agent_message", text=said))
            with self.subTest(spoken=said):
                self.expect_stopped(self.ends("codex", *began, spoken, dict(type="turn.failed", error=dict(message="PRIVATE " + said))), "terminal")

    def test_a_tool_that_says_in_its_own_error_that_its_plan_is_used_up_is_heard(self):
        ends = self.ends
        began, full = dict(type="thread.started"), "You've hit your usage limit. Upgrade to get more, or try again at "
        later = time.localtime(time.time() + 3 * 86400)
        day = {1: "st", 2: "nd", 3: "rd", 21: "st", 22: "nd", 23: "rd", 31: "st"}.get(later.tm_mday, "th")
        clock = time.strftime("%b ", later) + f"{later.tm_mday}{day}, " + time.strftime("%Y %I:%M %p", later).replace(" 0", " ")
        until = int(time.mktime(later)) // 60 * 60 + 60
        for said, told in ((full + clock + ".", until), (full + "some time.", None), ("Quota exceeded. Check your plan.", None)):
            with self.subTest(said=said):
                self.expect_pause(ends("codex", began, dict(type="error", message=said), dict(type="turn.failed", error=dict(message=said))), told)
        self.expect_pause(ends("grok", dict(type="error", message="You've used all of this week's usage.")))
        # What the model wrote, and every other error, stays what it was.
        spoken = dict(type="item.completed", item=dict(type="agent_message", text=full))
        for events in ([began, spoken], [began, dict(type="error", message="PRIVATE " + full)], [began, dict(type="turn.failed", error=full)]):
            with self.subTest(events=events):
                self.expect_stopped(ends("codex", *events), "terminal")

    def test_why_claude_code_failed_is_told_where_only_a_person_or_time_helps(self):
        init, limit, assistant, result = claude_refusal()
        self.env["ZAI_CODING_PLAN_KEY"] = "KEY_STUB"
        gone, end = dict(result, api_error_status=None), 1_800_000_000
        until = lambda at, kind="five_hour": dict(
            limit, rate_limit_info=dict(status="rejected", rateLimitType=kind, resetsAt=at))
        # The last word counts. What a model wrote does not.
        words = dict(assistant["message"], content=[dict(type="text", text="authentication_failed")])
        said = dict(assistant, error=None, message=words)
        for provider, events, stage in (
            ("claude", [dict(assistant, error="authentication_failed")], "signed_out"),
            ("glm", [dict(assistant, error="oauth_org_not_allowed")], "signed_out"),
            ("claude", [dict(assistant, error="authentication_failed"), said], "terminal"),
            ("claude", [dict(assistant, error="server_error")], "terminal"),
            ("claude", [dict(assistant, error="model_not_found")], "no_model"),
        ):
            with self.subTest(events=events):
                self.expect_stopped(self.invoke_claude_stream([init, *events, gone], provider=provider), stage)
        # A limit of one model says nothing about the others of the account.
        for last, told in ((until(end), end), (until(end, "seven_day_opus"), 1), (until("PRIVATE"), None), (until(None), None)):
            with self.subTest(last=last):
                self.expect_pause(self.invoke_claude_stream([init, until(1), last, assistant, result]), told)
        # When only this model has reached its week, Spool goes on with the others.
        for at, own in ((end, b',"resets_at":%d,"of":"model"}' % end), (None, b',"of":"model"}')):
            call = self.invoke_claude_stream([init, until(at, "seven_day_opus"), assistant, result])
            self.expect_end(call, 75, QUOTA_RECEIPT[:-1] + own)
        # It can try an older model first. That one had not begun either.
        for trigger, expect in (("model_not_found", self.expect_pause), ("last_resort", self.expect_pause),
                                ("PRIVATE", lambda call: self.expect_stopped(call, "terminal"))):
            other = dict(type="system", subtype="model_fallback", trigger=trigger, original_model="new", fallback_model="old")
            with self.subTest(trigger=trigger):
                expect(self.invoke_claude_stream([init, other, limit, assistant, result]))
        # Work on a whole project ends the same way, without the strict reading above.
        for error, ended in (
            ("rate_limit", lambda call: self.expect_pause(call, end)),
            ("authentication_failed", lambda call: self.expect_stopped(call, "signed_out")),
            ("model_not_found", lambda call: self.expect_stopped(call, "no_model")),
            ("overloaded", lambda call: self.expect_stopped(call, "transport")),
        ):
            lines = "\n".join(map(json.dumps, [init, until(end), dict(assistant, error=error), result]))
            self.fake_cli("claude", f"import sys\nprint({lines!r})\nsys.exit(1)")
            with self.subTest(error=error):
                ended(self.invoke("claude", "--allow-remote"))

    def test_claude_concrete_model_pin_matches_all_stream_evidence(self):
        model = "claude-opus-5-6"
        for part in ("match", "init", "assistant", "usage"):
            init, message, result = claude_completed("done")
            init["model"] = model if part != "init" else "other"
            message["message"]["model"] = model if part != "assistant" else "other"
            result["modelUsage"] = {(model if part != "usage" else "other"): {}}
            raw = "".join(
                json.dumps({"session_id": "private", **event}) + "\n"
                for event in (init, message, result)
            )
            with self.subTest(part=part):
                if part == "match":
                    self.assertEqual(
                        worker.claude_result(raw, 0, expected_model=model), ("done", 21)
                    )
                else:
                    with self.assertRaises(worker.Refusal):
                        worker.claude_result(raw, 0, expected_model=model)
            self.assertEqual(worker.claude_result(raw, 0, expected_model="opus"), ("done", 21))
        # Claude Code names the larger context at the start and in the usage, but not in a message.
        init, message, result = claude_completed("done")
        init["model"], message["message"]["model"] = model + "[1m]", model
        result["modelUsage"] = {model + "[1m]": {}}
        raw = "".join(json.dumps(dict(event, session_id="private")) + "\n" for event in (init, message, result))
        self.assertEqual(worker.claude_result(raw, 0, expected_model=model + "[1m]"), ("done", 21))
        with self.assertRaises(worker.Refusal):
            worker.claude_result(raw, 0, expected_model="claude-opus-5-5[1m]")

    def test_claude_stream_allows_only_known_builtin_metadata_without_tools(self):
        init, limit, assistant, result = claude_refusal()
        builtin = claude_builtins()[0]
        for plugins in (None, [], [builtin]):
            process = self.invoke_claude_stream([dict(init, plugins=plugins), limit, assistant, result])
            self.assertEqual(process.returncode, 75, process.stderr)
            self.assertEqual(process.stdout, QUOTA_RECEIPT)
        jobs = []
        for plugins in (
            builtin,
            [builtin, builtin],
            [dict(builtin, name="custom", source="custom@builtin")],
            [dict(builtin, source=builtin["name"] + "@local")],
            [dict(builtin, source="cc-plugin-privacy@builtin")],
            [dict(builtin, path=None)],
            [dict(builtin, path="PRIVATE_STDERR\n")],
            [dict(builtin, hooks=[])],
            [dict(name=builtin["name"], source=builtin["source"])],
        ):
            jobs.append((
                {"plugins": plugins},
                lambda copy, plugins=plugins: copy.expect_failure(
                    copy.invoke_claude_stream([dict(init, plugins=plugins), limit, assistant, result])
                ),
            ))
        for key in ("tools", "mcp_servers"):
            changed = dict(init, plugins=claude_builtins())
            changed[key] = ["custom"]
            jobs.append((
                {"key": key},
                lambda copy, changed=changed: copy.expect_failure(
                    copy.invoke_claude_stream([changed, limit, assistant, result])
                ),
            ))
        together.cases(self, jobs)

    def test_claude_ambiguous_or_malformed_streams_stay_failures(self):
        init, limit, assistant, result = claude_refusal()
        message = assistant["message"]
        jobs = []
        for change in (
            {"is_error": 1},
            {"is_error": False},
            {"api_error_status": None},
            {"api_error_status": 529},
            {"api_error_status": "429"},
            {"result": json.dumps(ANSWER)},
            {"queued_turn_count": 1},
            {"total_cost_usd": float("nan")},
            {"subtype": "error_max_turns"},
            {"num_turns": 2},
            {"num_turns": True},
            {"terminal_reason": "aborted_streaming"},
            {"session_id": "other"},
            {"permission_denials": ["tool"]},
            {"earlier_results": [ANSWER]},
            {"modelUsage": {"model": {}}},
            {"total_cost_usd": 0.01},
            {"usage": dict(result["usage"], cache_read_input_tokens=1)},
            {"usage": dict(result["usage"], input_tokens=False)},
            {"usage": dict(result["usage"], server_tool_use={"web_search_requests": 1})},
        ):
            jobs.append((
                {"change": change},
                lambda copy, change=change: copy.expect_failure(
                    copy.invoke_claude_stream([init, limit, assistant, dict(result, **change)])
                ),
            ))
        for events in (
            [limit],
            [dict(limit, rate_limit_info={"status": "allowed_warning"}), assistant],
            [limit, dict(assistant, error="authentication_failed")],
            [limit, dict(assistant, parent_tool_use_id="tool")],
            [limit, dict(assistant, aborted=True)],
            [limit, dict(assistant, message=dict(message, content=[{"type": "tool_use"}]))],
            [
                limit,
                dict(
                    assistant, message=dict(message, usage=dict(message["usage"], output_tokens=1))
                ),
            ],
            [
                dict(type="system", subtype="api_retry", error="unknown", error_status=None),
                assistant,
            ],
            [dict(assistant, error=None), limit, assistant],
            [limit, assistant, result],
            [limit, assistant, "PRIVATE_STDERR"],
            [limit, assistant, '{"type":"result","type":"object"}'],
        ):
            jobs.append((
                {"events": events},
                lambda copy, events=events: copy.expect_failure(
                    copy.invoke_claude_stream([init, *events, result])
                ),
            ))
        jobs.append((
            {"events": "no result"},
            lambda copy: copy.expect_failure(copy.invoke_claude_stream([init, limit, assistant])),
        ))
        for code in (0, 75):
            jobs.append((
                {"code": code},
                lambda copy, code=code: copy.expect_failure(
                    copy.invoke_claude_stream([init, limit, assistant, result], code)
                ),
            ))
        together.cases(self, jobs)

    def test_quota_events_explicit_opt_in_only(self):
        for provider in ("codex", "devin", "grok", "local", "ollama", *worker.API):
            process = self.invoke(
                provider, "--model", "x", "--allow-remote", "--quota-events", "--probe"
            )
            self.expect_failure(process)
            self.assertIn(b"invalid quota mode", process.stderr)
        self.fake_cli("claude", FAKE_CLI)
        self.expect_ok(self.invoke("claude", "--allow-remote"))
        self.expect_failure(self.invoke("claude", "--allow-remote", "--quota-events"))
        # A refusal and what an answer used are told without it too.
        self.expect_pause(self.invoke_claude_stream(claude_refusal(), quota=False))
        done = self.invoke_claude_stream(claude_completed(json.dumps(ANSWER)), code=0, quota=False)
        self.expect_ok(done, tokens=21)

    def test_worker_deadline(self):
        self.fake_cli("claude", "import time;time.sleep(30)")
        result = self.invoke("claude", "--allow-remote", "--timeout", "1")
        self.expect_failure(result)
        self.assertIn(b"deadline", result.stderr)

    def serve(self, payload, status=200, held=None):
        """Without `held`, a question about what is in memory counts as a request too."""
        requests = []

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                if self.path == "/api/ps" and held is not None:
                    self.send_response(200)
                    self.end_headers()
                    return self.wfile.write(json.dumps({"models": held}).encode())
                self.respond(None)

            def do_POST(self):
                self.respond(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))

            def respond(self, body):
                requests.append((self.path, self.headers, body))
                self.send_response(status)
                self.send_header("Location", "/redirect")  # Never follow.
                self.end_headers()
                output = payload(body) if callable(payload) else payload
                if output is not None:
                    self.wfile.write(json.dumps(output).encode())

            def log_message(self, *args):
                pass

        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, args=(0.01,), daemon=True)
        thread.start()
        self.addCleanup(server.server_close)
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)
        return str(server.server_port), requests

    def observe(self, billing, state, evidence, *args):
        result = subprocess.run(
            [sys.executable, "-I", worker.__file__, *args, "--probe"],
            env=self.env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=5,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertEqual(
            json.loads(result.stdout),
            dict(version=1, state=state, evidence=evidence, billing_class=billing),
        )

    @unittest.skipIf(worker.WINDOWS, "OpenSSH workers use POSIX hosts")
    def test_ssh_cli_probe_and_dispatch_use_inventory_search_order(self):
        (self.home / ".local/bin").mkdir(parents=True)
        self.fake_cli(".local/bin/codex", FAKE_CLI + """
assert "SSH_CONNECTION" not in os.environ
assert os.environ["PATH"].split(":") == [
    os.environ["HOME"] + "/.local/bin", "/opt/homebrew/bin", "/usr/local/bin",
    os.environ["HOME"] + "/.lmstudio/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin",
    os.environ["HOME"],
]
""")
        args = ("codex", "--allow-remote")
        self.observe("subscription", "unavailable", "cli_missing", *args)
        self.env["SSH_CONNECTION"] = "synthetic"
        self.observe("subscription", "available", "cli_present", *args)
        self.assertFalse((self.home / "called").exists())
        # A second installation on the shell PATH must not override the one
        # checked by inventory. A local worker still honors its original PATH.
        self.fake_cli("codex", FAKE_CLI + 'assert os.environ["PATH"] == os.environ["HOME"]\n')
        self.expect_ok(self.invoke(*args))
        del self.env["SSH_CONNECTION"]
        self.expect_ok(self.invoke(*args))

    def test_probe_cli_never_launches_or_reads_account(self):
        self.observe("subscription", "unavailable", "cli_missing", "codex", "--allow-remote")
        for name in ("codex", "claude", "grok", "devin"):
            self.fake_cli(name, 'from pathlib import Path;(Path.home() / "called").touch()')
        for name in ("codex", "claude"):
            self.observe("subscription", "available", "cli_present", name, "--allow-remote")
        self.observe("subscription", "unavailable", "settings_missing", "glm", "--allow-remote")
        self.env["ZAI_CODING_PLAN_KEY"] = "KEY_STUB"
        self.observe("subscription", "available", "cli_present", "glm", "--allow-remote")
        workspace = self.home / "empty"
        args = ("devin", "--allow-remote", "--devin-workspace", str(workspace))
        self.observe("subscription", "unavailable", "workspace_invalid", *args)
        workspace.mkdir()
        self.observe("subscription", "available", "cli_present", *args)
        (workspace / "used").touch()
        self.observe("subscription", "unavailable", "workspace_invalid", *args)
        self.observe("subscription", "unavailable", "placeholder", *args[:-1], "/REPLACE/temp")
        del self.env["HOME"]
        self.observe("subscription", "unavailable", "settings_missing", "codex", "--allow-remote")
        self.expect_failure(self.invoke("codex", "--probe"))
        self.assertFalse((self.home / "called").exists())

    @unittest.skipIf(worker.WINDOWS, "fake CLIs are scripts")
    def test_a_call_that_ended_says_so_and_leaves_nothing_running(self):
        cases = (
            ('raise SystemExit("PRIVATE_STDERR")', lambda copy, end: copy.expect_stopped(end, "terminal")),
            ('print("PRIVATE prose, not a proposal")', lambda copy, end: copy.expect_no_proposal(end)),
            ('print("{}")', lambda copy, end: copy.expect_no_proposal(end)),
            ('print(\'{"brief":"a","brief":"b","edits":{}}\')', lambda copy, end: copy.expect_no_proposal(end)),
        )
        jobs = []
        for script, expect in cases:
            def one(copy, script=script, expect=expect):
                copy.fake_cli("codex", script)
                expect(copy, copy.invoke("codex", "--allow-remote"))
            jobs.append(({"script": script}, one))
        together.cases(self, jobs)
        # A CLI closed at its deadline can leave a helper of its own behind.
        self.fake_cli("codex", """
import os, pathlib, subprocess, sys, time
child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"])
pathlib.Path(os.environ["HOME"], "helper").write_text(str(child.pid))
time.sleep(30)
""")
        # Its own limit counts, or the one of the job.
        for option, request in ((("--timeout", "1"), REQUEST), ((), dict(REQUEST, timeout_ms=2000))):
            result = subprocess.run(
                [sys.executable, worker.__file__, "codex", "--allow-remote", *option],
                env=self.env, input=json.dumps(request).encode(), capture_output=True, timeout=10,
                start_new_session=True,
            )
            self.expect_stopped(result, "deadline")
            self.gone("helper")

    @unittest.skipIf(worker.WINDOWS, "fake CLIs are scripts")
    def test_an_answer_counts_although_something_still_writes_where_the_agent_worked(self):
        events = [dict(type="thread.started"),
                  dict(type="item.completed", item=dict(type="agent_message", text=json.dumps(ANSWER))),
                  dict(type="turn.completed")]
        # Such as a development server that it forgot.
        (self.home / "server.py").write_text("""
import itertools, os, pathlib, sys, time
home, until = pathlib.Path(sys.argv[1]), time.monotonic() + 20
for n in itertools.count():
    if (home / "enough").exists() or time.monotonic() > until:
        break
    try:
        os.makedirs("cache", exist_ok=True)
        open("cache/%d" % n, "w").close()
        (home / "writes").write_text(os.getcwd())
    except OSError:
        pass
(home / "stopped").touch()
""")
        self.fake_cli("codex", f"""
import json, os, pathlib, subprocess, sys, time
home = pathlib.Path(os.environ["HOME"])
subprocess.Popen([sys.executable, str(home / "server.py"), str(home)], start_new_session=True,
                 stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
while not (home / "writes").exists():
    time.sleep(0.01)
for event in {events!r}:
    print(json.dumps(event))
""")
        try:
            self.expect_ok(self.invoke("codex", "--allow-remote"))
        finally:
            (self.home / "enough").touch()
            until = time.monotonic() + 20
            while not (self.home / "stopped").exists() and time.monotonic() < until:
                time.sleep(0.01)
        # What is left of the folder says that it may go, as after a call that was killed.
        place = Path((self.home / "writes").read_text()).parent
        if place.exists():
            self.assertEqual((place / "lock").read_text(), worker.NOTE)
            shutil.rmtree(place)

    @unittest.skipIf(worker.WINDOWS, "fake CLIs are scripts")
    def test_codex_has_no_subagents_and_an_old_one_works_all_the_same(self):
        self.fake_cli("codex", FAKE_CLI + "assert 'agents.enabled=false' in sys.argv and 'multi_agent_v2' in sys.argv\n")
        self.expect_ok(self.invoke("codex", "--allow-remote"))
        # One before 0.145 takes that for the name of an agent, and ends before it asks a model.
        self.fake_cli("codex", "import sys\nif 'agents.enabled=false' in sys.argv: sys.exit('Error loading config.toml')\n" + FAKE_CLI)
        self.expect_ok(self.invoke("codex", "--allow-remote"))
        # One that ends for another reason gets no second try, because that could start subagents.
        runs = self.home / "runs"
        self.fake_cli("codex", f"import sys\nwith open({str(runs)!r}, 'a') as out: out.write('run')\n"
                      "if 'agents.enabled=false' in sys.argv: sys.exit('error: no answer from the server')\n" + FAKE_CLI)
        self.assertNotEqual(self.invoke("codex", "--allow-remote").returncode, 0)
        self.assertEqual(runs.read_text(), "run")

    def test_codex_stops_name_the_fixed_stream_or_terminal_stage(self):
        def stream(*events, code=0):
            raw = "".join((event if isinstance(event, str) else json.dumps(event)) + "\n"
                          for event in events)
            self.fake_cli("codex", "import sys\n" + f"sys.stdout.write({raw!r})\n"
                          + f"sys.exit({code})")
            return self.invoke("codex", "--allow-remote")

        began = dict(type="thread.started")
        answer = dict(type="item.completed", item=dict(type="agent_message", text=json.dumps(ANSWER)))
        done = dict(type="turn.completed")
        failed = dict(type="turn.failed", error=dict(message="PRIVATE_MODEL_ERROR"))
        for stage, events, code in (
            ("stream_decode", [began, '{"type":"PRIVATE","type":"duplicate"}'], 1),
            ("event_shape", [began, dict(type="item.completed", item=None)], 1),
            ("terminal", [began, failed], 1),
            ("terminal", [began, answer], 0),
            ("terminal", [began, answer, done], 1),
            ("terminal", [], 1),
        ):
            with self.subTest(stage=stage, code=code, events=events):
                self.expect_stopped(stream(*events, code=code), stage)
        self.expect_ok(stream(began, answer, done))
        self.expect_ok(stream("Update available", began, "", answer, "A notice", done))
        self.expect_stopped(stream(began, dict(type="turn.failed", error=dict(kind="authRequired")), code=1),
                            "signed_out")
        self.expect_pause(stream(began, dict(type="turn.failed", error=dict(quota=dict(resetsAtMs=1234000))), code=1),
                          1234)
        # An unavailable CLI still has not got as far as a terminal receipt.
        (self.home / "codex").unlink()
        self.expect_stopped(self.invoke("codex", "--allow-remote"), "transport")

    def gone(self, name):
        """The process whose number is in this file has ended."""
        together.outside(self, "ps")
        pid = (self.home / name).read_text().strip()
        state = subprocess.run(["ps", "-o", "stat=", "-p", pid], capture_output=True, text=True)
        self.assertIn(state.stdout.strip()[:1], ("", "Z"), name)

    def out_of_time(self, timeout, *start):
        """A call that its agent brings to its deadline, and the seconds from there to its end."""
        result = subprocess.run(
            [sys.executable, *start, worker.__file__, "codex", "--allow-remote", "--timeout", str(timeout)],
            env=self.env, input=json.dumps(REQUEST).encode(), capture_output=True, timeout=30, start_new_session=True)
        self.expect_stopped(result, "deadline")
        return time.time() - (self.home / "over").stat().st_mtime

    @unittest.skipIf(worker.WINDOWS, "a job object ends all of a call there")
    def test_nothing_that_an_agent_started_outlives_its_call(self):
        self.fake_cli("codex", HELPERS + """
def save(*_):
    signal.signal(signal.SIGTERM, signal.SIG_DFL)  # Whoever is asked twice has to hurry.
    time.sleep(0.5)
    os.kill(int((home / "daemon").read_text()), signal.SIGKILL)
    (home / "saved").touch()
    sys.exit()

signal.signal(signal.SIGTERM, save)
start("sleep 60 & echo $! > helper; wait")
start("sleep 60 & echo $! > apart; wait", start_new_session=True)
start("trap '' TERM; sleep 60 & echo $! > deaf; wait", start_new_session=True)
# The parents of these are gone. One shares the group of the call and one that of
# a process that runs. The last can only be found by the agent itself.
start("(sleep 60 & echo $! > orphan)")
start("(sleep 60 & echo $! > lost); sleep 60", start_new_session=True)
start("(sleep 60 & echo $! > daemon)", start_new_session=True)
wait_for("helper", "apart", "deaf", "orphan", "lost", "daemon")
out_of_time()
""")
        self.out_of_time(60)
        for name in ("helper", "apart", "deaf", "orphan", "lost", "daemon"):
            self.gone(name)
        self.assertTrue((self.home / "saved").exists())  # It had the time for that.

    @unittest.skipIf(worker.WINDOWS, "a job object ends all of a call there")
    def test_a_call_in_the_group_of_others_ends_only_what_it_started(self):
        self.fake_cli("codex", HELPERS + """
start("sleep 60 & echo $! > helper; wait")
start("sleep 60 & echo $! > apart; wait", start_new_session=True)
# Its parent ends when it is asked to, and then nothing connects it with the call.
start("(trap '' TERM; exec sleep 60) & echo $! > deaf; wait")
wait_for("helper", "apart", "deaf")
out_of_time()
""")
        seconds = self.out_of_time(20, "-c", STAYS, sys.executable)
        for name in ("helper", "apart", "deaf"):
            self.gone(name)
        self.assertLess(seconds, 3)  # A short job has less time for those that do not listen.

    @unittest.skipIf(worker.WINDOWS, "a job object ends all of a call there")
    def test_a_call_is_over_as_soon_as_all_of_it_has_ended(self):
        self.fake_cli("codex", HELPERS + 'start("sleep 60 & echo $! > helper; wait")\nwait_for("helper")\nout_of_time()')
        self.assertLess(self.out_of_time(90), 3)  # So long it would wait for one that does not listen.

    @unittest.skipIf(worker.WINDOWS, "a job object ends all of a call there")
    def test_a_late_alarm_still_finds_all_that_an_agent_started(self):
        self.fake_cli("codex", HELPERS + """
start("sleep 60 & echo $! > apart; wait", start_new_session=True)
wait_for("apart")
(home / "over").touch()
time.sleep(60)
""")
        # Alarms ring late by some milliseconds. If the agent were killed before, nobody would know its helper.
        self.out_of_time(3, "-c", LATE_ALARM)
        self.gone("apart")

    @unittest.skipIf(worker.WINDOWS, "a job object ends all of a call there")
    def test_what_cannot_be_ended_holds_a_call_for_seconds_only(self):
        clock = [0]

        def sleep(seconds):
            clock[0] += seconds

        with (
            patch("signal.signal"),
            patch("os.kill") as kill,
            patch.object(worker, "processes", return_value=[(7, os.getpid(), 7)]),
            patch.object(worker.time, "monotonic", lambda: clock[0]),
            patch.object(worker.time, "sleep", sleep),
        ):
            worker.end_children(SimpleNamespace(timeout=3600))
        self.assertEqual([call.args for call in kill.call_args_list], [(7, signal.SIGTERM), (7, signal.SIGKILL)])
        self.assertTrue(10 < clock[0] < 14, clock)  # Grok's guide asks for more than 10.

    @unittest.skipIf(worker.WINDOWS, "a job object ends all of a call there")
    def test_a_computer_without_ps_ends_at_least_the_group_of_a_call(self):
        self.fake_cli("codex", HELPERS + 'start("sleep 60 & echo $! > helper; wait")\nwait_for("helper")\nout_of_time()')
        self.out_of_time(90, "-c", WITHOUT_PS)
        self.gone("helper")

    @unittest.skipIf(worker.WINDOWS, "a job object ends all of a call there")
    def test_an_agent_that_is_cut_off_leaves_nothing_behind(self):
        self.fake_cli("agy", HELPERS + """
start("sleep 60 & echo $! > apart; wait", start_new_session=True)
wait_for("apart")
print("{}", flush=True)
time.sleep(60)
""")
        self.expect_stopped(self.invoke("agy", "--allow-remote", "--model", "gemini-3-pro"), "transport")
        self.gone("apart")

    @unittest.skipIf(worker.WINDOWS, "a job object ends all of a call there")
    def test_what_an_agent_left_is_found_behind_a_login_shell_that_stays(self):
        (self.home / ".local/bin").mkdir(parents=True)
        self.fake_cli(".local/bin/codex", HELPERS + 'start("(sleep 60 & echo $! > orphan)")\nwait_for("orphan")\nsys.exit(1)')
        self.env["SSH_CONNECTION"] = "synthetic"
        result = subprocess.run(
            [sys.executable, "-c", STAYS, sys.executable, worker.__file__, "codex", "--allow-remote"], env=self.env,
            input=json.dumps(REQUEST).encode(), capture_output=True, timeout=30, start_new_session=True)
        self.expect_stopped(result, "terminal")
        self.gone("orphan")

    @unittest.skipIf(worker.WINDOWS, "a job object ends a worker with its Spool there")
    def test_a_call_ends_once_nobody_waits_for_it(self):
        def one(copy, ends):
            copy.fake_cli("codex", """
import os, pathlib, time
pathlib.Path(os.environ["HOME"], "new").write_text(str(os.getpid()))
pathlib.Path(os.environ["HOME"], "new").rename(pathlib.Path(os.environ["HOME"], "agent"))
time.sleep(30)
""")
            its, ours = ends()
            process = subprocess.Popen(
                [sys.executable, worker.__file__, "codex", "--allow-remote"], env=copy.env,
                stdin=its[0], stdout=its[1], stderr=subprocess.DEVNULL, start_new_session=True,
            )
            copy.addCleanup(process.kill)
            for end in {*its}:
                os.close(end)
            os.write(ours[0], json.dumps(REQUEST).encode())
            if ours[0] == ours[1]:
                # An SSH server closes only this half when the request is out.
                socket.socket(fileno=os.dup(ours[0])).shutdown(socket.SHUT_WR)
            else:
                os.close(ours[0])
            while not (copy.home / "agent").exists():
                time.sleep(0.05)
            time.sleep(1.5)
            copy.assertIsNone(process.poll())  # Somebody still waits.
            os.close(ours[1])
            copy.assertNotEqual(process.wait(10), 0)
            copy.gone("agent")

        def pipes():
            (request, ask), (hear, answer) = os.pipe(), os.pipe()
            return (request, answer), (ask, hear)

        def sockets():
            its, ours = (end.detach() for end in socket.socketpair())
            return (its, its), (ours, ours)

        together.cases(self, [({"ends": ends.__name__}, lambda copy, ends=ends: one(copy, ends)) for ends in (pipes, sockets)])

    @unittest.skipIf(worker.WINDOWS, "Antigravity needs macOS or Linux")
    def test_help_and_refusals_name_a_required_model(self):
        for reason, *args in (
            (b"choose a Gemini model", "agy"),
            (b"choose an included SWE variant", "devin", "--devin-included", "--devin-workspace", str(self.home)),
        ):
            result = self.invoke(*args, "--allow-remote", "--probe")
            self.expect_failure(result)
            self.assertIn(reason, result.stderr)
        self.env["COLUMNS"] = "1000"  # Keep each help text on one line.
        text = self.invoke("--help").stdout
        self.assertIn(b"required for HTTP providers, agy and --devin-included", text)

    def test_a_signed_out_grok_is_skipped_and_an_api_key_never_signs_it_in(self):
        self.env["XAI_API_KEY"] = "KEY_STUB"
        self.fake_cli("grok", """import os, sys
assert sys.argv[1:] == ["models"]
assert "XAI_API_KEY" not in os.environ
print("You are not authenticated.")
""")
        self.observe("subscription", "unavailable", "signed_out", "grok", "--allow-remote")
        self.fake_cli("grok", 'print("You are logged in.")')
        self.observe("subscription", "available", "cli_present", "grok", "--allow-remote")

    def test_the_free_check_of_grok_names_its_models_when_spool_asks(self):
        rows = ["* grok-4.7 (default)", "- grok-4.7-build-fast", "- PRIVATE grok-4"]
        text = "\n  ".join(["Default model: grok-4.7\n\nAvailable models:", *rows])
        self.fake_cli("grok", f"print({text!r})")
        # An older Spool would not know what to do with more than this.
        self.observe("subscription", "available", "cli_present", "grok", "--allow-remote")
        self.env["SPOOL_MODELS"] = "1"
        said = json.loads(self.invoke("grok", "--allow-remote", "--probe").stdout)
        first, fast = ({"model": name, "place": n} for n, name in enumerate(["grok-4.7", "grok-4.7-build-fast"]))
        self.assertEqual(said["models"], {"default": first, "grok-4.7": first, "grok-4.7-build-fast": fast})

    @patch.dict(os.environ, {}, clear=True)
    def test_api_probe_reports_presence_only(self):
        with (
            patch("http.client.HTTPSConnection") as https,
            patch("http.client.HTTPConnection") as http,
            patch("signal.signal"),
        ):
            for name in ("openai", "anthropic", "xai", "meta", "openrouter", "litellm"):
                for present, evidence in ((False, "settings_missing"), (True, "settings_present")):
                    if present:
                        os.environ[name.upper() + "_API_KEY"] = "KEY_STUB"
                    with (
                        patch.object(
                            sys,
                            "argv",
                            [
                                "worker",
                                name,
                                "--model",
                                "private-model",
                                "--allow-remote",
                                "--probe",
                            ],
                        ),
                        patch("builtins.print") as output,
                    ):
                        worker.main()
                        output.assert_called_once()
                        self.assertEqual(
                            json.loads(output.call_args.args[0]),
                            {
                                "version": 1,
                                "billing_class": "api",
                                "state": "available" if present else "unavailable",
                                "evidence": evidence,
                            },
                        )
            https.assert_not_called()
            http.assert_not_called()

    def test_probe_loopback_exact_names_only(self):
        self.env.update(HTTP_PROXY="http://127.0.0.1:1", OPENAI_API_KEY="KEY_STUB")
        for provider, inventory, model, state, evidence in [
            ("local", {"data": [{"id": "org/m"}]}, "org/m", "available", "model_listed"),
            ("local", {"data": [{"id": "org/m"}]}, "m", "unavailable", "model_missing"),
            ("local", {"data": [{"id": "org/m"}]}, "default_model", "unknown", "inventory_unknown"),
            (
                "local",
                {"data": [{"id": "default_model"}]},
                "default_model",
                "available",
                "model_listed",
            ),
            ("ollama", {"models": [{"name": "m:latest"}]}, "m", "available", "model_listed"),
            ("ollama", {"models": [{"model": "m"}]}, "m:latest", "available", "model_listed"),
            ("ollama", {"models": [{"name": "m:7b"}]}, "m", "unavailable", "model_missing"),
            ("ollama", {"models": []}, "m:7b", "unavailable", "model_missing"),
        ]:
            with self.subTest(model=model, inventory=inventory):
                port, requests = self.serve(inventory)
                self.observe("local", state, evidence, provider, "--model", model, "--port", port)
                ((path, headers, body),) = requests
                self.assertIsNone(body)
                self.assertEqual(path, "/v1/models" if provider == "local" else "/api/tags")
                self.assertNotIn("Authorization", headers)
                self.assertNotIn("KEY_STUB", str(headers))

    def test_probe_incomplete_or_redirected_inventory_is_unknown(self):
        for status, data in [
            (200, {"data": [{}]}),
            (200, {"data": [], "has_more": True}),
            (200, {"data": "bad"}),
            (200, {"error": "PRIVATE_STDERR", "data": []}),
            (302, {"data": [{"id": "m"}]}),
            (404, {}),
            (200, {"padding": "X" * worker.LIMIT, "data": [{"id": "m"}]}),
        ]:
            port, requests = self.serve(data, status)
            self.observe(
                "local", "unknown", "inventory_unknown", "local", "--port", port, "--model", "m"
            )
            self.assertEqual(len(requests), 1)

    def test_deadline_supplies_socket_errno(self):
        with self.assertRaises(TimeoutError) as caught:
            worker.deadline()
        self.assertEqual(caught.exception.errno, errno.ETIMEDOUT)

    def test_deadline_during_probe_cleanup_is_still_a_probe_result(self):
        # A late wall-clock alarm must not look like an uncertain inference.
        timer = patch.object(worker.signal, "setitimer", side_effect=[None, TimeoutError])
        ready = patch.object(worker, "prerequisites", return_value=("available", "model_listed"))
        with timer, ready, patch("builtins.print") as report:
            args = type("Args", (), {"provider": "local", "timeout": 2})
            worker.probe(args)
            result = json.loads(report.call_args.args[0])
            self.assertEqual(result["state"], "unavailable")
            self.assertEqual(result["evidence"], "server_unreachable")

    def test_probe_missing_server_deadline_and_placeholder(self):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))  # Reserved but not listening.
            # Nothing accepts the port. One second is the shortest probe deadline.
            self.observe(
                "local",
                "unavailable",
                "server_unreachable",
                "local",
                "--port",
                str(sock.getsockname()[1]),
                "--model",
                "m",
                "--timeout",
                "1",
            )

        def delay(_):
            threading.Event().wait(1.5)

        port, requests = self.serve(delay)
        args = ("ollama", "--port", port, "--model")
        self.observe("local", "unavailable", "placeholder", *args, "OLLAMA_MODEL")
        self.assertFalse(requests)
        self.observe(
            "local", "unavailable", "server_unreachable", *args, "m", "--timeout", "1"
        )
        self.assertEqual(len(requests), 1)

    def test_real_loopback_services(self):
        self.env.update(OPENAI_API_KEY="KEY_STUB", HTTP_PROXY="http://127.0.0.1:1")
        ollama = {
            "done": True,
            "message": {"content": json.dumps(ANSWER)},
            "prompt_eval_count": 9,
            "eval_count": 2,
        }
        for name, path, payload in [
            ("local", "/v1/chat/completions", CHAT),
            ("ollama", "/api/chat", ollama),
        ]:
            port, requests = self.serve(payload, held=[])
            self.expect_ok(self.invoke(name, "--model", "fixture", "--port", port), tokens=11)
            ((actual, headers, body),) = requests
            self.assertEqual(actual, path)
            self.assertNotIn("Authorization", headers)
            self.assertNotIn("DO_NOT_FORWARD", json.dumps(body))
            self.assertEqual(body["model"], "fixture")
            self.assertFalse(body["stream"])
            self.assertNotIn("think", body)
            if name == "ollama":
                self.assertEqual(body["format"], "json")

    def models(self, name="m:7b"):
        """An Ollama that is not running, with one model in a folder of its own."""
        family, tag = name.split(":")
        manifest = self.home / "models/manifests/registry.ollama.ai/library" / family / tag
        manifest.parent.mkdir(parents=True)
        manifest.write_text("{}")
        with socket.socket() as free:
            free.bind(("127.0.0.1", 0))
            port = free.getsockname()[1]
        return port, ("ollama", "--port", str(port), "--models", str(self.home / "models"), "--model")

    @unittest.skipIf(worker.WINDOWS, "a link needs special rights there")
    def test_a_running_call_keeps_the_folder_it_began_with(self):
        for kit in ("old", "new"):
            (self.home / kit).mkdir()
            for name in ("worker.py", "devin_inventory.py"):
                shutil.copy(Path(worker.__file__).with_name(name), self.home / kit)
        link = self.home / "kit"
        link.symlink_to("old")
        running = runpy.run_path(str(link / "worker.py"))
        link.unlink()
        link.symlink_to("new")
        self.assertEqual(running["devin_companion"](), (self.home / "old/devin_inventory.py").resolve())

    @unittest.skipIf(worker.WINDOWS, "a stand-in for Ollama needs a shebang")
    def test_ollama_is_started_when_nothing_answers_and_serves_the_next_call_too(self):
        self.fake_cli("ollama", f"""
import json, os, socket, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
socket.getfqdn = str  # A real lookup takes seconds on some Macs.
assert sys.argv[1:] == ["serve"] and "TMPDIR" not in os.environ
class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers["Content-Length"]))
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(dict(
            done=True, message=dict(content={json.dumps(ANSWER)!r}), prompt_eval_count=9, eval_count=2)).encode())
    def log_message(self, *_): pass
with open(os.environ["HOME"] + "/started", "a") as log:
    print(os.getppid(), os.environ["OLLAMA_MODELS"], file=log)
host, port = os.environ["OLLAMA_HOST"].split(":")
HTTPServer((host, int(port)), Handler).serve_forever()
""")
        port, args = self.models()
        self.env["TMPDIR"] = str(self.home)
        self.observe("local", "available", "model_listed", *args, "m:7b")
        self.observe("local", "unavailable", "model_missing", *args, "m:8b")
        self.assertFalse((self.home / "started").exists())
        for _ in range(2):
            self.expect_ok(self.invoke(*args, "m:7b"), tokens=11)
        ((keeper, models),) = map(str.split, (self.home / "started").read_text().splitlines())
        self.assertEqual(models, str(self.home / "models"))
        # What is asked to stop takes along the server that it started.
        os.kill(int(keeper), signal.SIGTERM)
        for _ in range(500):
            if not worker.answers(port):
                break
            time.sleep(0.01)
        self.assertFalse(worker.answers(port))

    @unittest.skipIf(worker.WINDOWS, "a job object ends all of a call there")
    def test_ollama_outlives_the_call_that_started_it_and_ran_out_of_time(self):
        self.fake_cli("ollama", f"""
import json, os, pathlib, socket, time
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
socket.getfqdn = str  # A real lookup takes seconds on some Macs.
home = pathlib.Path(os.environ["HOME"])
class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        if b"SLOW" in self.rfile.read(int(self.headers["Content-Length"])):
            (home / "asked").touch()
            time.sleep(60)
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(dict(done=True, message=dict(content={json.dumps(ANSWER)!r}))).encode())
    def log_message(self, *_): pass
with open(home / "started", "a") as log:
    print(os.getppid(), file=log)
host, port = os.environ["OLLAMA_HOST"].split(":")
ThreadingHTTPServer((host, int(port)), Handler).serve_forever()
""")
        port, args = self.models()
        self.env["TMPDIR"] = str(self.home)

        def keepers():
            return [int(pid) for pid in (self.home / "started").read_text().split()]

        def end():
            for pid in keepers():
                with suppress(OSError):
                    os.kill(pid, signal.SIGTERM)

        self.addCleanup(end)
        with subprocess.Popen([sys.executable, worker.__file__, *args, "m:7b", "--timeout", "60"], env=self.env, start_new_session=True,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as first:
            first.stdin.write(json.dumps(dict(REQUEST, goal="SLOW")).encode())
            first.stdin.close()
            until = time.monotonic() + 30
            while not (self.home / "asked").exists():
                self.assertLess(time.monotonic(), until)
                time.sleep(0.02)
            first.send_signal(signal.SIGALRM)  # As its clock does.
            self.assertIn(b'"stage":"deadline"', first.stdout.read())
        self.expect_ok(self.invoke(*args, "m:7b"))
        (keeper,) = keepers()
        if sys.platform == "linux":  # By this folder, a call around this one would take it for its own.
            self.assertNotIn(b"TMPDIR=", Path(f"/proc/{keeper}/environ").read_bytes())

    def test_ollama_that_somebody_else_started_is_used_and_never_ended(self):
        port, requests = self.serve({"done": True, "message": {"content": json.dumps(ANSWER)}}, held=[])
        _, args = self.models()
        args = [port if word == args[2] else word for word in args]
        self.expect_ok(self.invoke(*args, "m:7b"))
        self.assertEqual([path for path, *_ in requests], ["/api/chat"])
        self.assertTrue(worker.answers(int(port)))

    def test_a_server_ends_after_three_looks_without_a_model(self):
        port, args = self.models()
        with patch.object(sys, "argv", ["worker", *args, "m:7b", "--serve"]):
            args = worker.options()
        for looks, waits in (([True, False, False, True, False, False, False], 7), ([False] * 3, 3)):
            with patch.object(worker, "ollama_program", return_value="ollama"), \
                    patch.object(worker.signal, "signal"), patch.object(worker.time, "sleep") as sleep, \
                    patch.object(worker, "holds_model", side_effect=looks), \
                    patch.object(worker.subprocess, "Popen") as start:
                start.return_value.poll.return_value = None
                worker.serve(args)
                self.assertEqual(sleep.call_count, waits)
                start.return_value.terminate.assert_called_once()
        port, _ = self.serve({"models": [{"name": "m:7b", "size": 9}]})
        self.assertTrue(worker.holds_model(int(port)))
        port, _ = self.serve({"models": []})
        self.assertFalse(worker.holds_model(int(port)))

    def test_a_malformed_model_list_does_not_mean_ollama_is_idle(self):
        for models in (None, False, 0, "", {}):
            with self.subTest(models=models):
                port, _ = self.serve({"models": models})
                self.assertTrue(worker.holds_model(int(port)))

    def test_a_server_of_its_own_needs_ollama_and_another_port(self):
        with patch.object(worker, "answers", return_value=False), \
                patch.object(worker, "ollama_program", return_value=None):
            _, args = self.models()
            with patch.object(sys, "argv", ["worker", *args, "m:7b"]):
                self.assertEqual(worker.prerequisites(worker.options()), ("unavailable", "server_unreachable"))
        for wrong in (
            ("ollama", "--models", "/models"), ("ollama", "--models", "/models", "--port", "11434"),
            ("local", "--models", "/models", "--port", "8001"), ("ollama", "--port", "11435", "--serve"),
            ("ollama", "--models", "models", "--port", "11435"),
        ):
            with self.subTest(wrong=wrong), patch.object(sys, "argv", ["worker", *wrong, "--model", "m"]):
                with self.assertRaises(worker.Refusal):
                    worker.options()

    def test_ollama_generation_flags_are_provider_specific(self):
        for name in {"local", *worker.API, *worker.CLI} - {*worker.ANY}:
            argv = ["worker", name, "--allow-remote", "--model", "gemini-fixture"]
            if name == "devin":
                argv.extend(["--devin-workspace", str(self.home)])
            # Check the otherwise valid arguments without starting any provider.
            with patch.object(sys, "argv", argv):
                self.assertEqual(worker.options().provider, name)
            for flag in ("--no-think", "--response-schema"):
                with self.subTest(provider=name, flag=flag), patch.object(sys, "argv", [*argv, flag]):
                    with self.assertRaises(worker.Refusal):
                        worker.options()

    def test_ollama_no_think_and_schema_are_independent_and_role_scoped(self):
        files = {**REQUEST["files"], "dir/two ±.py": "keep", "guide": "PRIVATE_STDERR"}
        writable = ["dir/two ±.py", "x.py"]
        reader = dict(brief="review", edits={})
        for role, flags, proposal, expected in (
            ("writer", ["--no-think"], ANSWER, ANSWER),
            ("writer", ["--response-schema"], ANSWER, ANSWER),
            ("writer", ["--response-schema", "--replace", "--no-think"], REPLACEMENT, ANSWER),
            ("reader", ["--response-schema", "--replace"], reader, reader),
        ):
            with self.subTest(role=role, flags=flags):
                port, requests = self.serve(dict(done=True, message=dict(content=json.dumps(proposal))), held=[])
                request = dict(REQUEST, role=role, files=files, writable=writable)
                result = self.invoke(
                    "ollama", "--model", "fixture", "--port", port, "--max-tokens", "123",
                    *flags, request=request,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout), expected)
                ((path, _, body),) = requests
                self.assertEqual(path, "/api/chat")
                self.assertEqual(body["options"]["num_predict"], 123)
                if "--no-think" in flags:
                    self.assertIs(body["think"], False)
                else:
                    self.assertNotIn("think", body)
                schema = body["format"]
                if "--response-schema" not in flags:
                    self.assertEqual(schema, "json")
                    continue
                field = "replacements" if "--replace" in flags and role == "writer" else "edits"
                self.assertEqual(schema["type"], "object")
                self.assertEqual(schema["required"], ["brief", field])
                self.assertIs(schema["additionalProperties"], False)
                self.assertEqual(set(schema["properties"]), {"brief", field})
                self.assertEqual(schema["properties"]["brief"]["type"], "string")
                self.assertNotIn("PRIVATE_STDERR", json.dumps(schema))
                edits = schema["properties"][field]
                if field == "edits":
                    self.assertEqual(edits["type"], "object")
                    self.assertIs(edits["additionalProperties"], False)
                    props = edits.get("properties", {})
                    self.assertEqual(set(props), set(writable) if role == "writer" else set())
                    self.assertFalse(edits.get("required"))
                    if role == "writer":
                        self.assertEqual(edits["minProperties"], 1)
                    for prop in props.values():
                        self.assertEqual(prop["type"], "string")
                else:
                    self.assertEqual(edits["type"], "array")
                    self.assertEqual((edits["minItems"], edits["maxItems"]), (1, worker.MAX_REPLACEMENTS))
                    item = edits["items"]
                    self.assertEqual(item["type"], "object")
                    self.assertIs(item["additionalProperties"], False)
                    self.assertCountEqual(item["required"], ["file", "before", "after"])
                    self.assertCountEqual(item["properties"]["file"]["enum"], writable)
                    for key in ("before", "after"):
                        self.assertEqual(item["properties"][key]["type"], "string")

    def test_ollama_schema_still_requires_local_validation(self):
        for done, content in (
            (False, json.dumps(ANSWER)),
            (True, "false"),
            (True, '{"brief":"PRIVATE_STDERR"'),
            (True, json.dumps(dict(brief="ignored", edits={"guide": "forbidden"}))),
        ):
            with self.subTest(done=done, content=content):
                port, requests = self.serve(dict(done=done, message=dict(content=content)), held=[])
                result = self.invoke(
                    "ollama", "--model", "fixture", "--port", port, "--response-schema",
                    request=dict(REQUEST, files={**REQUEST["files"], "guide": "read-only"}),
                )
                self.expect_failure(result)
                self.assertEqual(len(requests), 1)
        # A schema can constrain field names, but cannot prove an exact literal match.
        missing = json.dumps(REPLACEMENT).replace("x = -1", "PRIVATE_STDERR")
        port, _ = self.serve(dict(done=True, message=dict(content=missing)))
        self.expect_edit_rejection(
            self.invoke("ollama", "--model", "fixture", "--port", port, "--response-schema", "--replace")
        )

    def test_structured_feedback_separates_rejected_edits_from_source(self):
        feedback = dict(
            version=1,
            stage="retry",
            hints=["Handle zero."],
            proposal_rejections=["The proposal did not include any edits."],
            previous_edits={"x.py": "rejected"},
            extra="DO_NOT_FORWARD",
        )
        for role in ("reader", "writer"):
            req = dict(REQUEST, role=role, feedback=json.dumps(feedback))
            task = json.loads(worker.task_text(req))
            for prefix in (" \t\r\n", "\ufeff", "\ufeff \t\r\n", " \t\ufeff\n"):
                padded = dict(req, feedback=prefix + req["feedback"])
                self.assertEqual(json.loads(worker.task_text(padded)), task)
            self.assertEqual(task["files"], REQUEST["files"])
            self.assertNotIn("DO_NOT_FORWARD", json.dumps(task))
            self.assertEqual(task["feedback"]["verifier_hints"], ["Handle zero."])
            self.assertEqual(task["feedback"]["proposal_rejections"], feedback["proposal_rejections"])
            self.assertEqual("rejected_edits" in task["feedback"], role == "writer")
        # Long edits come as a diff. Without a hint, a message says what happened.
        told = dict(version=1, stage="retry", hints=[], previous_diff="-old\n+bad\n", message="It was unchanged.")
        shown = json.loads(worker.task_text(dict(REQUEST, feedback=json.dumps(told))))["feedback"]
        self.assertEqual((shown["rejected_diff"], shown["message"]), ("-old\n+bad\n", "It was unchanged."))
        # What failed before that, in each of its forms, and what the files were like at first.
        earlier = [{"x.py": None}, "-old\n+worse\n", {"earlier_failed_files": ["x.py"]}]
        long = dict(version=1, stage="retry", hints=[], previous_edits_omitted=["x.py"], earlier_edits=earlier,
                    hints_for_original_files=["Handle zero."])
        for role in ("reader", "writer"):
            shown = json.loads(worker.task_text(dict(REQUEST, role=role, feedback=json.dumps(long))))["feedback"]
            self.assertEqual(shown.pop("verifier_hints_for_original_files"), ["Handle zero."])
            edits = dict(rejected_files=["x.py"], earlier_rejected_edits=earlier) if role == "writer" else {}
            self.assertEqual(shown, dict(stage="retry", verifier_hints=[], **edits))
        for bad in (
            dict(previous_edits={"other": "bad"}), dict(previous_diff=["bad"]),
            dict(message=1), dict(proposal_rejections=["valid", 1]), dict(previous_edits_omitted="x.py"),
            dict(earlier_edits={"x.py": "bad"}), dict(earlier_edits=[{"other": "bad"}]), dict(earlier_edits=[1]),
            dict(earlier_edits=[{"earlier_failed_files": ["x.py", 1]}]), dict(hints_for_original_files=[1]),
        ):
            with self.assertRaises(worker.Refusal):
                worker.task_text(dict(REQUEST, feedback=json.dumps(dict(feedback, **bad))))
        old = dict(REQUEST, feedback="\ufeff Previous proposal failed.")
        self.assertEqual(json.loads(worker.task_text(old))["feedback"], old["feedback"])

    def test_task_validation_without_rendering(self):
        feedback = dict(version=1, stage="retry", hints=["try zero"],
                        previous_edits={"x.py": "rejected"}, previous_diff="-old\n+bad\n")
        cases = [
            REQUEST, dict(REQUEST, role="reader"),
            dict(REQUEST, feedback=json.dumps(feedback)),
            dict(REQUEST, feedback="legacy text"),
            dict(REQUEST, version=True), dict(REQUEST, role="other"),
            dict(REQUEST, goal=" "), dict(REQUEST, files={"x.py": 1}),
            dict(REQUEST, writable=[]), dict(REQUEST, writable=["not-listed"]),
            dict(REQUEST, briefs=[1]), dict(REQUEST, feedback=1),
            dict(REQUEST, feedback="{"),
            dict(REQUEST, feedback='{"version":1,"version":1}'),
            dict(REQUEST, feedback=json.dumps(dict(feedback, previous_edits={"other": "bad"}))),
            dict(REQUEST, feedback=json.dumps(dict(feedback, previous_diff=["bad"]))),
        ]
        for request in cases:
            with self.subTest(request=request):
                try:
                    task = json.loads(worker.task_text(request))
                except (worker.Refusal, ValueError) as expected:
                    with self.assertRaises(type(expected)) as caught:
                        worker.task_text(request, render=False)
                    self.assertEqual(str(caught.exception), str(expected))
                else:
                    render = Mock(wraps=json.dumps)
                    serializer = SimpleNamespace(**{**vars(json), "dumps": render})
                    with patch.object(worker, "json", serializer):
                        self.assertIsNone(worker.task_text(request, render=False))
                    self.assertFalse(any(c.args and c.args[0] == task for c in render.call_args_list))

    def test_dispatch_renders_only_when_used(self):
        request = dict(REQUEST, files={"x.py": "x" * 200000})
        raw = json.dumps(request).encode()
        expected = worker.task_text(request)
        task = json.loads(expected)

        def answer_with_other_json(*_):
            # Other code can serialize unrelated data between task and reply.
            for n in range(3):
                json.dumps({"log": n})
            return "fixture", None

        for provider, project, renders in (
            ("codex", True, 0), ("codex", False, 1), ("local", False, 1),
        ):
            with self.subTest(provider=provider, project=project):
                args = SimpleNamespace(provider=provider, project=project, timeout=10,
                                       reading=worker.Reading(), replace=False)
                render = Mock(wraps=json.dumps)
                # Only replace this module's serializer, never the shared json.dumps.
                serializer = SimpleNamespace(**{**vars(json), "dumps": render})
                with (
                    patch.object(worker.sys, "stdin", SimpleNamespace(buffer=io.BytesIO(raw))),
                    patch.object(worker.sys, "stdout", SimpleNamespace(buffer=io.BytesIO())) as output,
                    patch.object(worker, "alarm"),
                    patch.object(worker, "answer", side_effect=answer_with_other_json) as answer,
                    patch.object(worker, "proposal", return_value=ANSWER),
                    patch.object(worker, "json", serializer),
                ):
                    worker.dispatch(args)
                    answer.assert_called_once()
                    called_args, called_request, handed = answer.call_args.args
                    self.assertIs(called_args, args)
                    self.assertTrue(called_request == request, "request changed before answer")
                    self.assertTrue(handed == (expected if renders else None), "unexpected task")
                    task_calls = [c for c in render.call_args_list if c.args and c.args[0] == task]
                    self.assertEqual(len(task_calls), renders)
                    self.assertEqual(json.loads(output.buffer.getvalue()), ANSWER)

    def test_project_dispatch_still_refuses_bad_request(self):
        malformed = (
            json.dumps(dict(REQUEST, writable=["not-listed"])).encode(),
            json.dumps(dict(REQUEST, feedback='{"version":1,"version":1}')).encode(),
            b'{"version":1,"version":1}',
        )
        for raw in malformed:
            args = SimpleNamespace(provider="codex", project=True, timeout=10,
                                   reading=worker.Reading(), replace=False)
            with (
                self.subTest(raw=raw),
                patch.object(worker.sys, "stdin", SimpleNamespace(buffer=io.BytesIO(raw))),
                patch.object(worker, "alarm"),
                patch.object(worker, "answer") as answer,
                patch.object(worker, "proposal") as proposal,
            ):
                with self.assertRaises(worker.Refusal):
                    worker.dispatch(args)
                answer.assert_not_called()
                proposal.assert_not_called()

    def test_role_specific_prompts_and_scope(self):
        reply = {"brief": "off by one", "edits": {}}
        port, requests = self.serve(
            dict(
                CHAT, choices=[{"finish_reason": "stop", "message": {"content": json.dumps(reply)}}]
            )
        )
        result = self.invoke(
            "local", "--model", "fixture", "--port", port, request=dict(REQUEST, role="reader")
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), dict(reply, tokens=11))
        system, task = requests[0][2]["messages"]
        self.assertIn('"edits":{}', system["content"])
        self.assertNotIn("writer", system["content"])
        self.assertEqual(json.loads(task["content"])["writable"], [])
        self.assertNotIn('"edits":{}', worker.instructions("writer"))
        self.assertNotIn("reader", worker.instructions("writer"))
        with self.assertRaises(worker.Refusal):
            worker.task_text(dict(REQUEST, writable=[]))

    def test_redirect_or_truncated_reply_does_not_retry(self):
        for status in (302, 429, 200):
            port, requests = self.serve({"choices": [{"finish_reason": "length"}]}, status)
            self.expect_failure(self.invoke("local", "--model", "test", "--port", port))
            self.assertEqual(len(requests), 1)

    def invoke_mock_http(self, provider, status, body, *flags, **headers):
        env = dict(self.env, STATUS=str(status), BODY=json.dumps(body), HEADERS=json.dumps(headers))
        env[provider.upper() + "_API_KEY"] = "KEY_STUB"
        return subprocess.run(
            [
                sys.executable,
                "-I",
                "-B",
                "-S",
                "-c",
                FAKE_HTTP,
                worker.__file__,
                provider,
                "--model",
                "fixture",
                "--allow-remote",
                *flags,
            ],
            env=env,
            input=json.dumps(REQUEST).encode(),
            capture_output=True,
            timeout=5,
        )

    LIMITED = dict(type="error", error=dict(type="invalid_request_error", message="You have reached your specified "
                   "API usage limits. You will regain access on 2030-01-01 at 00:00 UTC."))

    def test_an_organization_that_reached_its_own_limit_says_until_when(self):
        until = b',"resets_at":1893456000}'
        self.expect_end(self.invoke_mock_http("anthropic", 400, self.LIMITED), 75, QUOTA_RECEIPT[:-1] + until)
        # Nothing says when somebody pays.
        low = dict(error=dict(message="Your credit balance is too low to access the Anthropic API."))
        self.expect_end(self.invoke_mock_http("anthropic", 400, low), 75, QUOTA_RECEIPT)
        for text in ("PRIVATE", self.LIMITED["error"]["message"].replace("2030-01-01", "2030-13-41")):
            self.expect_failure(self.invoke_mock_http("anthropic", 400, dict(error=dict(message=text))))
        # Nobody else says it.
        self.expect_failure(self.invoke_mock_http("openai", 400, self.LIMITED))

    @unittest.skipIf(worker.WINDOWS, "fake CLIs are scripts")
    def test_claude_code_works_for_the_organization_of_another_folder(self):
        args = ("claude", "--console", "~/organization", "--allow-remote", "--timeout", "9")
        model = ("--model", "claude-sonnet-5-6")
        self.env["ANTHROPIC_API_KEY"] = "KEY_STUB"
        self.fake_cli("claude", """
import json, os, pathlib, sys
env, home = os.environ, pathlib.Path(os.environ["HOME"])
assert env["CLAUDE_CONFIG_DIR"] == env["ANTHROPIC_CONFIG_DIR"] == str(home / "organization")
assert "ANTHROPIC_API_KEY" not in env
if sys.argv[1:] != ["auth", "status"]:
    sys.stdin.read()
    (home / "most").write_text(env["CLAUDE_CODE_MAX_OUTPUT_TOKENS"])
print((home / "says").read_text())
sys.exit(int((home / "code").read_text()))
""")

        def says(*lines, code=0, more=()):
            (self.home / "says").write_text("\n".join(map(json.dumps, lines)))
            (self.home / "code").write_text(str(code))
            return self.invoke(*args, *model, *more)

        for evidence, said in (
            ("cli_present", dict(loggedIn=True, authMethod="api_key", orgName="PRIVATE")),
            ("signed_out", dict(loggedIn=False, authMethod="none")),
            # That is the plan of a person.
            ("signed_out", dict(loggedIn=True, authMethod="claude.ai")),
            ("inventory_unknown", ["PRIVATE"]),
        ):
            about = json.loads(says(said, more=["--probe"]).stdout)
            self.assertEqual((about["evidence"], about["billing_class"]), (evidence, "api"), said)

        session = lambda *events: [dict(event, session_id="one") for event in events]
        init, assistant, result = claude_completed(json.dumps(ANSWER))
        init["model"] = assistant["message"]["model"] = model[1]
        result["modelUsage"] = {model[1]: dict(inputTokens=12, outputTokens=9)}
        done = session(init, assistant, result)
        self.expect_ok(says(*done), tokens=21)
        self.assertEqual((self.home / "most").read_text(), "32768")
        self.expect_ok(says(*done, more=["--max-tokens", "900"]), tokens=21)
        self.assertEqual((self.home / "most").read_text(), "900")

        # What Claude Code 2.1.355 makes of these refusals of the API.
        init, _, assistant, result = claude_refusal()
        for error, text, receipt in (
            ("unknown", "API Error: 400 " + self.LIMITED["error"]["message"],
             QUOTA_RECEIPT[:-1] + b',"resets_at":1893456000}'),
            ("billing_error", "Credit balance is too low", QUOTA_RECEIPT),
        ):
            assistant.update(error=error)
            assistant["message"]["content"][0]["text"] = text
            result.update(result=text, api_error_status=400, stop_reason="stop_sequence")
            self.expect_end(says(*session(init, assistant, result), code=1), 75, receipt)
        result.update(result="PRIVATE")
        assistant["message"]["content"][0]["text"] = "PRIVATE"
        self.expect_stopped(says(*session(init, assistant, result), code=1), "terminal")

        # Nothing says what these would cost at most.
        for wrong in (args, (*args, "--model", "sonnet"), (*args, *model, "--project", str(self.home)),
                      ("glm", *args[1:], *model), ("claude", "--console", "organization", *args[3:], *model)):
            self.assertNotEqual(self.invoke(*wrong).returncode, 0, wrong)

    def test_replacement_http_transports(self):
        text = json.dumps(REPLACEMENT)
        fixtures = {
            "anthropic": dict(
                content=[dict(type="text", text=text)], stop_reason="end_turn",
                usage=dict(input_tokens=9, output_tokens=2),
            ),
            "ollama": dict(
                done=True, message=dict(content=text), prompt_eval_count=9, eval_count=2,
            ),
        }
        chat = dict(CHAT, choices=[dict(finish_reason="stop", message=dict(content=text))])
        for provider in (*worker.LOCAL, *worker.API):
            with self.subTest(provider=provider):
                reply = self.invoke_mock_http(provider, 200, fixtures.get(provider, chat), "--replace")
                self.expect_ok(reply, tokens=11)

    def test_edit_receipt_requires_confirmed_http_result_and_valid_usage(self):
        miss = json.dumps(REPLACEMENT).replace("x = -1", "PRIVATE_STDERR")
        message = dict(content=miss)
        choice = dict(finish_reason="stop", message=message)
        response = dict(CHAT, choices=[choice])
        self.expect_edit_rejection(self.invoke_mock_http("local", 200, response, "--replace"))
        self.expect_edit_rejection(self.invoke_mock_http("openai", 200, response, "--replace"))
        for tokens in (False, -1, "11", 1.5, None, 2**64):
            body = dict(response, usage=dict(total_tokens=tokens))
            self.expect_failure(self.invoke_mock_http("local", 200, body, "--replace"))
        for status, body in (
            (0, response), (503, response), (200, dict(response, error="PRIVATE_STDERR")),
            (200, dict(response, choices=[choice, choice])),
            (200, dict(response, choices=[dict(choice, finish_reason="length")])),
            (200, dict(response, choices=[dict(choice, message=dict(message, tool_calls=["x"]))])),
            (200, dict(response, choices=[dict(choice, message=dict(message, error="x"))])),
            (200, dict(response, choices=[dict(choice, message=dict(content=EDIT_RECEIPT.decode()))])),
        ):
            self.expect_failure(self.invoke_mock_http("openai", status, body, "--replace"))
        self.expect_pause(self.invoke_mock_http("openai", 429, response, "--replace"))

    def test_a_request_that_the_model_cannot_hold_is_no_broken_call(self):
        full = PROPOSAL_RECEIPT[:-1] + b',"stage":"context"}'
        for provider, status, body in (
            # llama-server, vLLM, LM Studio, Ollama, OpenAI and Anthropic.
            ("local", 400, dict(error=dict(code=400, type="exceed_context_size_error", message="the request exceeds the "
                                           "available context size (4096 tokens), try increasing it"))),
            ("local", 400, dict(object="error", message="This model's maximum context length is 4096 tokens.")),
            ("local", 400, dict(error="Trying to keep the first 9000 tokens when context the overflows. However, the "
                                      "model is loaded with context length of only 4096 tokens")),
            ("ollama", 400, dict(error="prompt too long; exceeded max context length by 12 tokens")),
            ("openai", 400, dict(error=dict(message="This model's maximum context length is 128000 tokens."))),
            ("anthropic", 400, dict(error=dict(message="prompt is too long: 208310 tokens > 200000 maximum"))),
            ("local", 413, "PRIVATE"),
        ):
            with self.subTest(provider, body=body):
                self.expect_end(self.invoke_mock_http(provider, status, body), 66, full)
        # Another no can have a reason that passes, and a request that it repeats is no reason.
        for body in ({}, [], dict(error="PRIVATE"), dict(error=dict(message="invalid field: " + "x" * 500 + " context size"))):
            self.expect_stopped(self.invoke_mock_http("local", 400, body), "transport")

    def test_ollama_hears_how_much_a_request_needs(self):
        def asked(size, held, *more, model="fixture", tokens="4096", letter="x"):
            port, requests = self.serve(dict(done=True, message=dict(content=json.dumps(ANSWER))), held=held)
            request = dict(REQUEST, files={**REQUEST["files"], "notes": letter * size})
            args = ("--model", model, "--port", port, "--max-tokens", tokens, *more)
            done = self.invoke("ollama", *args, request=request)
            self.assertEqual(done.returncode, 0, done.stderr)
            ((_, _, body),) = requests
            self.assertEqual((body["truncate"], body["shift"]), (False, False))
            return body["options"]["num_ctx"]

        def holds(length, name="fixture:latest"):
            return [dict(name=name, model=name, context_length=length)]

        self.assertEqual(asked(0, []), 8192)
        self.assertEqual(asked(30_000, []), 16384)
        self.assertEqual(asked(0, [], tokens="9000"), 16384)
        # Many models count each digit.
        self.assertEqual(asked(30_000, [], letter="7"), 40960)
        # What the server that Spool starts has anyway.
        self.assertEqual(asked(0, [], "--models", str(self.home / "models")), 65536)
        # What is in memory with more stays there. With less, or as another model, it is no help.
        self.assertEqual(asked(0, holds(40_000)), 40_000)
        self.assertEqual(asked(0, holds(40_000, "team/fixture:8b"), model="team/fixture:8b"), 40_000)
        self.assertEqual(asked(30_000, holds(4096)), 16384)
        self.assertEqual(asked(0, holds(40_000, "fixture:8b")), 8192)
        for odd in ([{}], [7], holds("many")):
            self.assertEqual(asked(0, odd), 8192)

    def test_what_a_model_thought_first_is_no_part_of_its_answer(self):
        said = json.dumps(ANSWER)
        about = json.dumps(dict(ANSWER, edits={"x.py": "a = '</think>'\n"}))
        for text, answer in (
            ("<think>\nIs {this} it?\n</think>\n\n" + said, said),
            # As templates do that write the first mark themselves.
            ("It is {this}.</think>" + said, said),
            ("<think></think>\n```json\n" + said + "\n```", said),
            (about, about), ("```json\n" + about + "\n```", about),
        ):
            with self.subTest(text=text):
                self.assertEqual(json.loads(worker.bare(text)), json.loads(answer))

    def test_provider_429_pauses_once_without_output_leaks(self):
        for name in ("anthropic", "openai", "xai", "meta", "openrouter"):
            with self.subTest(provider=name):
                self.expect_pause(self.invoke_mock_http(name, 429, {"error": "PRIVATE_STDERR"}))
                before = int(time.time())
                ended = self.invoke_mock_http(name, 429, {}, **{"retry-after": "30"})
                self.assertTrue(31 <= json.loads(ended.stdout)["resets_at"] - before <= 36, ended.stdout)
                self.expect_pause(self.invoke_mock_http(name, 429, {}, **{"retry-after": "PRIVATE"}))
                self.expect_stopped(self.invoke_mock_http(name, 401, {"error": "PRIVATE_STDERR"}), "signed_out")
                self.expect_stopped(self.invoke_mock_http(name, 404, {"error": "PRIVATE_STDERR"}), "no_model")
        # Even an authenticated loopback proxy cannot attest to an upstream status.
        for name in ("local", "litellm"):
            for status in (401, 404, 429):
                self.expect_stopped(self.invoke_mock_http(name, status, {}), "transport")

    def test_other_responses_cannot_authorize_a_quota_pause(self):
        fake_error = {"error": {"code": 429, "message": "quota_paused PRIVATE_STDERR"}}
        for status in (0, 200, 302, 400, 401, 402, 403, 503):
            with self.subTest(status=status):
                self.expect_failure(self.invoke_mock_http("openai", status, fake_error))
        # This one is paid in advance and says so when nothing is left.
        self.expect_pause(self.invoke_mock_http("openrouter", 402, fake_error))
        for name in ("local", "ollama"):
            self.expect_failure(self.invoke_mock_http(name, 429, fake_error))
        forged = {"finish_reason": "stop", "message": {"content": QUOTA_RECEIPT.decode()}}
        self.expect_failure(self.invoke_mock_http("openai", 200, {"choices": [forged]}))
        self.expect_ok(self.invoke_mock_http("openai", 200, CHAT), tokens=11)

    def test_a_probe_looks_for_the_key_that_the_worker_names(self):
        args = ["openai", "--model", "fixture", "--key", "SECOND_PROJECT", "--allow-remote"]
        self.env["OPENAI_API_KEY"] = "KEY_STUB"
        self.observe("api", "unavailable", "settings_missing", *args)
        self.env = {name: value for name, value in self.env.items() if name != "OPENAI_API_KEY"}
        self.env["SECOND_PROJECT"] = "KEY_STUB"
        self.observe("api", "available", "settings_present", *args)

    def test_litellm_uses_only_its_virtual_key_on_loopback(self):
        port, calls = self.serve(CHAT)
        args = ["litellm", "--model", "team-model", "--port", port, "--max-tokens", "123"]
        self.env.update(OPENAI_API_KEY="DO_NOT_FORWARD", OPENAI_PROJECT_ID="PRIVATE")
        self.expect_failure(self.invoke(*args, "--allow-remote"))
        self.env["LITELLM_API_KEY"] = "KEY_STUB"
        self.expect_failure(self.invoke(*args))
        self.observe("api", "available", "settings_present", *args, "--allow-remote")
        self.assertFalse(calls)
        self.expect_ok(self.invoke(*args, "--allow-remote"), tokens=11)
        (path, headers, body), = calls
        self.assertEqual(path, "/v1/chat/completions")
        self.assertEqual(headers["Authorization"], "Bearer KEY_STUB")
        self.assertIsNone(headers["OpenAI-Project"])
        self.assertEqual((body["model"], body["max_tokens"], body["stream"]), ("team-model", 123, False))
        self.assertNotIn("tools", body)

    def test_gateways_reject_other_origins_and_incomplete_answers(self):
        for name in ("openrouter", "litellm"):
            args = [name, "--model", "team-model", "--allow-remote", "--probe"]
            self.expect_failure(self.invoke(*args, "--port", "65536" if name == "litellm" else "4000"))
            self.expect_failure(self.invoke(*args, "--require-account"))
            self.expect_failure(self.invoke(*args[1:], name))
            for body in (dict(CHAT, error={}), dict(CHAT, usage={"total_tokens": -1}),
                         dict(CHAT, choices=[dict(CHAT["choices"][0], error={"message": "PRIVATE"})])):
                self.expect_failure(self.invoke_mock_http(name, 200, body))
            self.expect_failure(self.invoke_mock_http(name, 302, CHAT, Location="https://example.org"))

    @patch.dict(
        os.environ,
        {
            "OPENAI_API_KEY": "k1",
            "OPENROUTER_API_KEY": "KEY_STUB",
            "ANTHROPIC_API_KEY": "k2",
            "XAI_API_KEY": "k3",
            "META_API_KEY": "k4",
            "OPENAI_ORGANIZATION_ID": "org",
            "OPENAI_PROJECT_ID": "proj",
            "ANTHROPIC_WORKSPACE_ID": "ws",
        },
        clear=True,
    )
    def test_mock_org_apis(self):
        anthropic = {
            "content": [{"type": "text", "text": json.dumps(ANSWER)}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 10, "output_tokens": 1},
        }
        for name, host, path, auth_headers, response in [
            (
                "anthropic",
                "api.anthropic.com",
                "/v1/messages",
                {
                    "x-api-key": "k2",
                    "anthropic-workspace-id": "ws",
                    "anthropic-version": "2023-06-01",
                },
                anthropic,
            ),
            (
                "openai",
                "api.openai.com",
                "/v1/chat/completions",
                {
                    "Authorization": "Bearer k1",
                    "OpenAI-Organization": "org",
                    "OpenAI-Project": "proj",
                },
                CHAT,
            ),
            ("xai", "api.grok.com", "/v1/chat/completions", {"Authorization": "Bearer k3"}, CHAT),
            ("meta", "api.meta.ai", "/v1/chat/completions", {"Authorization": "Bearer k4"}, CHAT),
            ("openrouter", "openrouter.ai", "/api/v1/chat/completions", {"Authorization": "Bearer KEY_STUB"}, CHAT),
        ]:
            with patch("http.client.HTTPSConnection") as factory:
                http = factory.return_value
                result = http.getresponse.return_value
                result.status = 200
                result.read.return_value = json.dumps({**response, "model": "exact"}).encode()
                args = worker.argparse.Namespace(
                    provider=name, model="test", timeout=3, max_tokens=123, replace=False, steps=Mock(spent={}),
                    key="OPENAI_API_KEY",
                )
                content, usage = worker.api_request(args, "data", "writer")
                args.steps.tell.assert_called_once_with(model="exact")
                self.assertEqual(json.loads(content), ANSWER)
                self.assertEqual(usage, 11)
                factory.assert_called_once_with(host, timeout=3, context=ANY)
                self.assertTrue(factory.call_args.kwargs["context"].check_hostname)
                method, url, raw, headers = http.request.call_args.args
                self.assertEqual((method, url), ("POST", path))
                self.assertEqual(headers, {"Content-Type": "application/json", **auth_headers})
                token_key = "max_completion_tokens" if name in ("openai", "xai", "meta") else "max_tokens"
                self.assertEqual(json.loads(raw)[token_key], 123)
                self.assertNotIn("tools", json.loads(raw))
                http.close.assert_called_once()

    @patch.dict(os.environ, {"OPENAI_API_KEY": "k1", "OPENAI_SHARED_KEY": "k2"}, clear=True)
    def test_a_second_project_of_openai_has_a_key_of_its_own(self):
        for words, sent in [([], "k1"), (["--key", "OPENAI_SHARED_KEY"], "k2")]:
            with patch("http.client.HTTPSConnection") as factory:
                result = factory.return_value.getresponse.return_value
                result.status = 200
                result.read.return_value = json.dumps(CHAT).encode()
                with patch.object(sys, "argv", ["worker.py", "openai", "--allow-remote", "--model", "test", *words]):
                    args = worker.options()
                args.steps = Mock(spent={})
                worker.api_request(args, "data", "writer")
                headers = factory.return_value.request.call_args.args[3]
                self.assertEqual(headers["Authorization"], "Bearer " + sent)

    @patch.dict(os.environ, {"OPENAI_API_KEY": "k"}, clear=True)
    def test_an_address_that_leads_nowhere_leaves_time_for_the_one_that_works(self):
        port, calls = self.serve(CHAT)
        waited, sent = [], []

        class Line(socket.socket):
            def connect(self, address):
                if address[0] != "127.0.0.1":
                    waited.append(self.gettimeout())
                    raise TimeoutError
                super().connect(address)

            def sendall(self, data):
                sent.extend([self.gettimeout()] if self.gettimeout() else [])  # The server has none.
                super().sendall(data)

        def line(host, timeout, context):
            return plain(host, int(port), timeout=timeout)

        # As behind a router that announces IPv6 and has none. Two are usual for one name.
        rows = [(socket.AF_INET, socket.SOCK_STREAM, 6, "", (name, int(port)))
                for name in ("127.0.0.2", "127.0.0.3", "127.0.0.1")]
        plain = http.client.HTTPConnection
        for timeout, most in ((9, 2.25), (600, 5)):
            with patch.object(sys, "argv", ["worker.py", "openai", "--allow-remote", "--model", "m", "--timeout", str(timeout)]):
                args = worker.options()
            args.steps = Mock(spent={})
            with patch("http.client.HTTPSConnection", line), patch("socket.socket", Line), \
                    patch("socket.getaddrinfo", return_value=rows):
                self.assertEqual(json.loads(worker.api_request(args, "data", "writer")[0]), ANSWER)
            self.assertEqual(waited[-2:], [most, most])
            # The answer itself may still take all the time.
            self.assertEqual(sent[-1], timeout)
        self.assertEqual(len(calls), 2)

    def test_only_a_request_that_nobody_got_says_that_there_was_no_connection(self):
        with socket.create_server(("127.0.0.1", 0)) as server:
            port = str(server.getsockname()[1])
            args = ("local", "--port", port, "--model", "m")

            def hang_up():
                line, _ = server.accept()
                line.recv(1)
                line.close()

            thread = threading.Thread(target=hang_up)
            thread.start()
            self.expect_stopped(self.invoke(*args), "transport")
            thread.join()
        self.expect_stopped(self.invoke(*args), "no_connection")

    def test_an_api_tells_what_its_answer_used_even_when_that_is_useless(self):
        self.env["LC_SPOOL_TRACE"] = "1"
        openai = dict(prompt_tokens=100, completion_tokens=7,
                      prompt_tokens_details=dict(cached_tokens=60, cache_write_tokens=30),
                      completion_tokens_details=dict(reasoning_tokens=5))
        xai = dict(prompt_tokens=32, completion_tokens=9, total_tokens=135,
                   prompt_tokens_details=dict(cached_tokens=6), completion_tokens_details=dict(reasoning_tokens=94))
        claude = dict(input_tokens=10, output_tokens=1, cache_creation_input_tokens=20, cache_read_input_tokens=30,
                      cache_creation=dict(ephemeral_5m_input_tokens=15, ephemeral_1h_input_tokens=5), service_tier="priority")
        cut = dict(finish_reason="length", message=dict(content="{"))
        for provider, body, used in (
            ("openai", dict(choices=[cut], usage=dict(openai, total_tokens=107), service_tier="priority"),
             dict(fast=True, input=10, cached=60, written=30, output=7, thinking=5)),
            ("openai", dict(choices=[cut], usage=openai, service_tier="fast"),
             dict(fast=True, input=10, cached=60, written=30, output=7, thinking=5)),
            ("openai", dict(choices=[cut], usage=openai, service_tier="default"),
             dict(input=10, cached=60, written=30, output=7, thinking=5)),
            # Its `completion_tokens` leave the thinking out.
            ("xai", dict(choices=[cut], usage=xai, service_tier="default"), dict(input=26, cached=6, output=103, thinking=94)),
            # This tier is a contract with Anthropic. It is not the fast mode.
            ("anthropic", dict(stop_reason="max_tokens", content=[], usage=claude),
             dict(input=10, cached=30, written=20, written_long=5, output=1)),
            ("ollama", dict(done=True, done_reason="length", prompt_eval_count=9, eval_count=2), dict(input=9, output=2)),
            ("ollama", dict(done=True, done_reason="length", eval_count=2, model=["odd"]), dict(output=2)),
            ("openai", dict(choices=[cut], usage=dict(total_tokens=107)), None),
        ):
            with self.subTest(provider, used=used):
                done = self.invoke_mock_http(provider, 200, dict(dict(model="exact-1"), **body))
                self.assertEqual(done.returncode, 66, done.stderr)
                rows = [json.loads(line) for line in done.stderr.splitlines() if line.startswith(b"{")]
                said = [row["used"] for row in rows if "used" in row]
                model = {} if "model" in body else dict(model="exact-1")
                self.assertEqual(said, [[dict(used, requests=1, **model)]] if used else [])
        # An odd count costs no answer.
        for usage in (None, dict(total_tokens=11, prompt_tokens="9"), dict(total_tokens=11, prompt_tokens=9.5)):
            done = self.invoke_mock_http("openai", 200, dict(CHAT, usage=usage))
            self.assertEqual((done.returncode, b"used" in done.stderr), (0, False), done.stderr)

    def test_an_answer_that_was_cut_or_refused_is_a_used_attempt(self):
        def chat(end, **message):
            return dict(choices=[dict(finish_reason=end, message=dict(message, content='{"brief":"PRIVATE'))])

        cut, refused = (PROPOSAL_RECEIPT[:-1] + b',"stage":"%s"}' % stage for stage in (b"reply_size", b"refused"))
        for provider, body, receipt in (
            ("openai", chat("length"), cut), ("openai", chat("content_filter"), refused),
            ("openai", dict(choices=[dict(finish_reason="length")]), cut),
            ("openrouter", dict(choices=[dict(finish_reason="content_filter", message=None)]), refused),
            ("openai", chat("stop", refusal="PRIVATE"), refused), ("openrouter", chat("length"), cut),
            ("anthropic", dict(stop_reason="max_tokens", content=[]), cut), ("anthropic", dict(stop_reason="refusal", content=[]), refused),
            ("ollama", dict(done=True, done_reason="length", message=dict(content="{")), cut),
        ):
            with self.subTest(provider, body=body):
                self.expect_end(self.invoke_mock_http(provider, 200, body), 66, receipt)
        # Long before its own limit, so the context that it shares with the request is full.
        full = PROPOSAL_RECEIPT[:-1] + b',"stage":"context"}'
        for provider, body in (
            ("local", dict(chat("length"), usage=dict(total_tokens=2048, completion_tokens=130))),
            ("ollama", dict(done=True, done_reason="length", eval_count=130, message=dict(content="{"))),
            ("anthropic", dict(stop_reason="model_context_window_exceeded", content=[])),
        ):
            with self.subTest(provider, body=body):
                self.expect_end(self.invoke_mock_http(provider, 200, body), 66, full)
        whole = dict(chat("length"), usage=dict(total_tokens=6000, completion_tokens=4096))
        self.expect_end(self.invoke_mock_http("local", 200, whole), 66, cut)
        # Nobody knows how these ended, or whether the count of a gateway is right.
        for provider, body in (
            ("openai", dict(choices=[dict(finish_reason="stop")])),
            ("openai", chat("tool_calls")), ("openai", chat(None)), ("anthropic", dict(stop_reason="pause_turn", content=[])),
            ("ollama", dict(done=False, done_reason="length", message=dict(content="{"))), ("ollama", dict(done=True, done_reason="load")),
            ("openrouter", dict(chat("length"), usage=dict(total_tokens=-1))), ("openrouter", dict(choices=[dict(chat("length")["choices"][0], error="x")])),
        ):
            with self.subTest(provider, body=body):
                self.expect_stopped(self.invoke_mock_http(provider, 200, body), "transport")
        self.env["ZAI_CODING_PLAN_KEY"] = "KEY_STUB"
        for provider, quota, text in (
            ("claude", True, '{"brief":"PRIVATE'),
            ("claude", False, json.dumps(ANSWER)),
            ("glm", False, json.dumps(ANSWER)),
        ):
            init, reply, result = claude_completed(text)
            for end, receipt in ("max_tokens", cut), ("refusal", refused):
                with self.subTest(provider, end=end, quota=quota):
                    self.expect_end(self.invoke_claude_stream(
                        [init, reply, dict(result, stop_reason=end)], code=0, provider=provider, quota=quota
                    ), 66, receipt)

    def test_half_a_letter_in_the_report_costs_no_work(self):
        def said(text, edits):
            return json.dumps(dict(CHAT, choices=[dict(finish_reason="stop", message=dict(content=json.dumps(dict(brief=text, edits=edits))))]))

        for text, shown in ("Done \ud83d", "Done \ufffd"), ("Done \ud83d\ude00", "Done \U0001f600"):
            result = self.invoke_mock_http("openai", 200, json.loads(said(text, ANSWER["edits"])))
            self.assertEqual((result.returncode, json.loads(result.stdout)), (0, dict(ANSWER, brief=shown, tokens=11)), result.stderr)
        # A file with one would not be the file that it meant.
        self.expect_no_proposal(self.invoke_mock_http("openai", 200, json.loads(said("Done", {"x.py": "\ud83d"}))))

    def test_anthropic_cache_tokens_count_toward_usage(self):
        usage = dict(
            input_tokens=10,
            output_tokens=1,
            cache_creation_input_tokens=20,
            cache_read_input_tokens=30,
        )
        data = dict(
            stop_reason="end_turn",
            content=[dict(type="text", text=json.dumps(ANSWER))],
            usage=usage,
        )
        content, tokens = worker.api_result("anthropic", data)
        self.assertEqual(json.loads(content), ANSWER)
        self.assertEqual(tokens, 61)
        for key in ("cache_creation_input_tokens", "cache_read_input_tokens"):
            for value in (-1, True, 2**64):
                with self.subTest(key=key, value=value), self.assertRaises(worker.Refusal):
                    worker.api_result("anthropic", dict(data, usage=dict(usage, **{key: value})))

    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN to a built spool executable")
    def test_rust_pipeline(self):
        self.rust_pipeline(replace=False)

    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN to a built spool executable")
    def test_rust_pipeline_replacements(self):
        self.rust_pipeline(replace=True)

    def rust_pipeline(self, replace):
        """Two HTTP readers must actually overlap before the writer can start."""
        spool = Path(os.environ["SPOOL_BIN"]).resolve(strict=True)
        readers = threading.Barrier(2, timeout=8)

        def respond(body):
            task = json.loads(body["messages"][1]["content"])
            if task["role"] == "reader":
                readers.wait()
                answer = {"brief": "reader brief " + body["model"], "edits": {}}
            elif task["briefs"] == ["reader brief left", "reader brief right"]:
                answer = REPLACEMENT if replace else ANSWER
            else:
                return {"error": "missing handoff"}
            return dict(
                CHAT,
                choices=[{"finish_reason": "stop", "message": {"content": json.dumps(answer)}}],
            )

        port, requests = self.serve(respond)
        command = [
            sys.executable,
            "-I",
            str(Path(worker.__file__).resolve()),
            "local",
            "--port",
            port,
        ]
        if replace:
            command.append("--replace")
        pool = {
            "version": 1,
            "groups": {"mac": {"slots": 2, "limit": 3, "billing": "local"}},
            "resources": {
                name: {
                    "group": "mac",
                    "command": [*command, "--model", name],
                    "units": 1,
                    "context_bytes": 8192,
                }
                for name in ("left", "right", "fix")
            },
            "actions": {"pair": {"readers": ["left", "right"], "writer": "fix"}},
            "default": "pair",
        }
        original = REQUEST["files"]["x.py"]
        expected = ANSWER["edits"]["x.py"]
        mission = {
            "version": 1,
            "family": "sign",
            "goal": REQUEST["goal"],
            "root": ".",
            "files": ["x.py"],
            "writable": ["x.py"],
            "budget": 3,
            "timeout_ms": 10_000,
            "verify": [
                sys.executable,
                "-I",
                "-c",
                f"raise SystemExit(open('x.py').read() != {expected!r})",
            ],
        }
        (self.home / "x.py").write_text(original)
        (self.home / "pool.json").write_text(json.dumps(pool))
        (self.home / "mission.json").write_text(json.dumps(mission))

        def run(*args):
            return subprocess.check_output(
                [spool, *args], cwd=self.home, env=self.env, timeout=30
            ).decode()

        summary = json.loads(run("run", "mission.json", "--id", "http"))
        self.assertEqual(summary["status"], "verified")
        self.assertEqual(summary["units"], 3)
        self.assertEqual(len(requests), 3)
        prompts = [body["messages"][0]["content"] for _, _, body in requests]
        self.assertEqual(prompts[:2], [worker.instructions("reader")] * 2)
        self.assertEqual(prompts[2], worker.instructions("writer", replace))
        self.assertEqual((self.home / "x.py").read_text(), original)
        self.assertEqual((Path(summary["candidate"]) / "x.py").read_text(), expected)
        trace = run("trace", "http")
        self.assertNotIn("reader brief", trace)
        self.assertNotIn("repair the", trace)
        self.assertEqual(
            [
                event["detail"]["tokens"]
                for event in map(json.loads, trace.splitlines())
                if event["event"] == "reply"
            ],
            [11, 11, 11],
        )

    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN to a built spool executable")
    def test_local_trial_checks_text_without_running_model_code(self):
        spool = Path(os.environ["SPOOL_BIN"]).resolve(strict=True)
        tasks = Path(__file__).resolve().parents[1] / "bench" / "tasks"
        reference = {}
        for path in tasks.glob("*.json"):
            task = json.loads(path.read_text())
            reference[task["source"]] = task["reference"]

        def respond(body):
            task = json.loads(body["messages"][1]["content"])
            source = task["files"]["solution.py"]
            fixed = reference.get(source, source.replace("min(", "max("))
            answer = {"brief": "fixture", "edits": {"solution.py": fixed}}
            message = {"content": json.dumps(answer)}
            return {"choices": [{"finish_reason": "stop", "message": message}]}

        port, requests = self.serve(respond)
        dest = self.home / "lab"
        output = subprocess.check_output(
            [spool, "up", dest, "--model", "fixture", "--port", port], timeout=120
        )
        report = json.loads(output)
        self.assertEqual(report["check"], "reference_text")
        self.assertEqual(report["next"]["action"], "model")
        self.assertEqual(report["challenger"]["verified"], 3)
        self.assertEqual(report["control"]["verified"], 1)
        self.assertEqual(len(requests), 6)  # train 3, compare 2, follow up 1
        for _, _, body in requests:
            task = json.loads(body["messages"][1]["content"])
            self.assertEqual(list(task["files"]), ["solution.py"])
            self.assertNotIn("expected", task)
        # A valid Python program that exits successfully must still fail.
        (self.home / "solution.py").write_text("raise SystemExit(0)")
        check = subprocess.run(
            [sys.executable, "-I", dest / "check.py", dest / "next/expected"],
            cwd=self.home,
            timeout=5,
        )
        self.assertEqual(check.returncode, 1)


def load_tests(loader, tests, pattern):
    # These replace process-wide state and cannot run beside other tests.
    return together.suite(
        tests,
        alone=(
            "test_what_cannot_be_ended_holds_a_call_for_seconds_only",
            "test_a_second_message_to_devin_gets_only_the_time_that_is_left",
            "test_a_reply_totals_tokens_once_across_models",
            "test_only_macos_claude_uses_the_effective_os_username",
            "test_invalid_macos_username_is_private_and_stops_before_dispatch",
            "test_api_probe_reports_presence_only",
            "test_deadline_during_probe_cleanup_is_still_a_probe_result",
            "test_ollama_generation_flags_are_provider_specific",
            # Another test could get the port that this one found free.
            "test_ollama_is_started_when_nothing_answers_and_serves_the_next_call_too",
            "test_ollama_outlives_the_call_that_started_it_and_ran_out_of_time",
            "test_a_server_ends_after_three_looks_without_a_model",
            "test_a_server_of_its_own_needs_ollama_and_another_port",
            "test_mock_org_apis",
        ),
    )
