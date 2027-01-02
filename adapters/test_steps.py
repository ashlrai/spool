"""What an agent did during a call, told as short steps and never as content."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import unittest
from types import SimpleNamespace
from unittest import mock

from test_worker import claude_completed
import worker

WORKER = Path(worker.__file__)

# Plays back lines as an agent program would print them. A number is a pause.
PLAYER = """#!PYTHON
import json, os, pathlib, sys, time
if sys.argv[1:2] == ["models"]:
    sys.exit()
home = pathlib.Path(os.environ["HOME"])
if "--prompt-file" not in sys.argv:
    sys.stdin.read()
(home / "seen").write_text(json.dumps([sys.argv, dict(os.environ)]))
for line in json.loads((home / "lines").read_text()):
    if isinstance(line, (int, float)):
        time.sleep(line)
    elif isinstance(line, str):
        print(line, flush=True)
    else:
        print(json.dumps(line), flush=True)
    if pathlib.Path("sum.py").exists():
        pathlib.Path("sum.py").write_text("a + b\\n")
"""
REPLY = json.dumps({"brief": "Fixed it.", "edits": {"sum.py": "a + b\n"}})


def claude(*blocks, role="assistant", **more):
    return {"type": role, "parent_tool_use_id": None, "message": {"content": list(blocks)}, **more}


def use(key, name, **given):
    return claude({"type": "tool_use", "id": key, "name": name, "input": given})


def back(key, failed=False):
    return claude({"type": "tool_result", "tool_use_id": key, "is_error": failed}, role="user")


def by(model, key, usage, **more):
    """An answer of Claude Code with what it used so far."""
    line = claude({"type": "text", "text": REPLY}, **more)
    line["message"].update(id=key, model=model, usage=usage)
    return line


def grok(part, key, tool, **body):
    return {"type": "tool_call", "subtype": part, "call_id": key, "tool_call": {tool: body}}


def item(part, **body):
    return {"type": "item." + part, "item": body}


# The last pause is longer, so that a busy computer does not read the lines around it at once.
CLAUDE = [
    {"type": "system", "subtype": "init"}, 0.2,
    {"type": "system", "subtype": "thinking_tokens"}, 0.2,
    claude({"type": "thinking", "thinking": "the hidden plan"}),
    use("a", "Read", file_path="sum.py"), 0.1, back("a"), 0.1,
    use("b", "Bash", command="LOGIN=hunter2 cargo test --key hunter2"), 0.2, back("b", True), 0.1,
    use("c", "Edit", file_path="sum.py", old_string="hunter2", new_string="b"), back("c"), 0.1,
    use("d", "Edit", file_path="sum.py", old_string="b", new_string="hunter2"), back("d"), 0.3,
    {**use("x", "Read", file_path="other.py"), "parent_tool_use_id": "c"},
    claude({"type": "text", "text": "Fixed it."}),
    {"type": "result", "subtype": "success", "is_error": False, "result": "Fixed it.", "usage": {"input_tokens": 5, "output_tokens": 2}},
]
GROK = [
    {"type": "system", "subtype": "init"}, 0.2,
    {"type": "thinking", "subtype": "delta", "text": "the hidden plan"}, 0.2, {"type": "thinking", "subtype": "completed"},
    grok("started", "a", "readToolCall", args={"path": "sum.py"}), 0.1,
    grok("completed", "a", "readToolCall", args={"path": "sum.py"}, result={"success": {}}), 0.1,
    grok("started", "b", "shellToolCall", args={"command": "cargo test --key hunter2"}), 0.2,
    grok("completed", "b", "shellToolCall", args={}, result={"failure": {"exitCode": 1}}), 0.1,
    grok("started", "c", "function", name="search_replace", arguments='{"file_path":"sum.py","old_string":"hunter2","new_string":"b"}'),
    grok("completed", "c", "function", name="search_replace", arguments="{}", result={"success": {}}), 0.1,
    grok("started", "d", "function", name="search_replace", arguments='{"file_path":"sum.py","old_string":"b","new_string":"hunter2"}'),
    grok("completed", "d", "function", name="search_replace", arguments="{}", result={"success": {}}), 0.3,
    claude({"type": "text", "text": "Fixed it."}),
    {"type": "result", "subtype": "success", "is_error": False, "result": "On it. Fixed it.", "usage": {"inputTokens": 5, "outputTokens": 2}},
]
CODEX = [
    {"type": "thread.started", "thread_id": "1"}, {"type": "turn.started"}, 0.2,
    item("completed", id="0", type="reasoning", text="the hidden plan"),
    # The newest models write a small program for their tools. What it starts says more than that.
    item("started", id="p", type="tool_call", tool="exec"),
    item("started", id="a", type="command_execution", command="bash -lc 'cat sum.py'", exit_code=None, status="in_progress"), 0.1,
    item("started", id="w", type="tool_call", tool="wait"), item("completed", id="w", type="tool_call", tool="wait"),
    item("completed", id="a", type="command_execution", command="bash -lc 'cat sum.py'", exit_code=0, status="completed"),
    item("completed", id="p", type="tool_call", tool="exec"), 0.1,
    item("started", id="b", type="command_execution", command="bash -lc 'cargo test --key hunter2'", exit_code=None), 0.2,
    item("completed", id="b", type="command_execution", command="bash -lc 'cargo test --key hunter2'", exit_code=101, status="failed"), 0.1,
    item("completed", id="c", type="file_change", changes=[{"path": "sum.py", "kind": "update"}], status="completed"), 0.1,
    item("completed", id="d", type="command_execution", command="git checkout -- sum.py", exit_code=0, status="completed"), 0.3,
    item("completed", id="e", type="agent_message", text="Fixed it."),
    {"type": "turn.completed", "usage": {"input_tokens": 5, "cached_input_tokens": 4, "output_tokens": 2}},
]


@unittest.skipIf(os.name == "nt", "steps are read while a POSIX file grows")
class StepTests(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.home = Path(room.name).resolve()
        for name in ("claude", "codex", "grok", "devin", "agy"):
            path = self.home / name
            path.write_text(PLAYER.replace("PYTHON", sys.executable))
            path.chmod(0o755)
        self.repo = self.home / "repo"
        self.repo.mkdir()
        for args in (["init", "-q"], ["-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "First", "--allow-empty"]):
            subprocess.run(["git", *args], cwd=self.repo, check=True)

    def call(self, provider, lines, *more, trace=True, words=False):
        (self.home / "lines").write_text(json.dumps(lines))
        request = dict(version=1, role="writer", goal="Fix it", files={"sum.py": "a - b\n"}, briefs=[], writable=["sum.py"], feedback="")
        env = dict(HOME=str(self.home), PATH=f"{self.home}:{os.environ['PATH']}", **({"LC_SPOOL_TRACE": "1"} if trace else {}),
                   **({"LC_SPOOL_TEXT": "1"} if words else {}),
                   **({"ZAI_CODING_PLAN_KEY": "KEY_STUB"} if provider == "glm" else {}))
        done = subprocess.run([sys.executable, "-I", WORKER, provider, "--allow-remote", *more], input=json.dumps(request),
                              env=env, capture_output=True, text=True, timeout=60)
        self.raw = done.stderr
        rows = [json.loads(line) for line in done.stderr.splitlines() if line[0] == "{"]
        self.used = [row["used"] for row in rows if "used" in row]
        self.said = [row for row in rows if "from" in row]
        self.words = {kind: "".join(row.get(kind, "") for row in rows).strip() for kind in ("thought", "text")}
        last = {step["n"]: step for step in rows if "n" in step}
        return done, sorted(last.values(), key=lambda step: (step["at"], step["n"]))

    def test_each_agent_with_tools_tells_the_same_story(self):
        for provider, lines in (("claude", CLAUDE), ("grok", GROK), ("codex", CODEX)):
            with self.subTest(provider):
                done, steps = self.call(provider, lines, "--project", str(self.repo))
                self.assertEqual(done.returncode, 0, done.stderr)
                reply = json.loads(done.stdout)
                self.assertEqual((reply["edits"], reply["brief"], reply["tokens"]), ({"sum.py": "a + b\n"}, "Fixed it.", 7))
                tools = [step for step in steps if "target" in step]
                self.assertEqual([(s["kind"], s.get("failed"), s.get("undone")) for s in tools],
                                 [("reading", None, None), ("testing", True, None), ("editing", None, None), ("editing", None, True)])
                self.assertEqual([s["target"] for s in tools][:3], ["sum.py", "cargo test", "sum.py"])
                self.assertGreaterEqual(tools[1]["end"] - tools[1]["at"], 100)
                model = [step["kind"] for step in steps if "target" not in step]
                self.assertIn("thinking", model)
                # A program that takes its time to end after the reply is one more wait.
                self.assertEqual([kind for kind in model if kind != "waiting"][-1], "replying")
                # The steps cover the call from its start, in order, with an end each.
                self.assertEqual(steps[0]["at"], 0)
                self.assertTrue(all(step["end"] >= step["at"] for step in steps))
                for private in ("hunter2", "hidden", "--key", str(self.home)):
                    self.assertNotIn(private, self.raw)
                self.assertNotIn("LC_SPOOL_TRACE", json.loads((self.home / "seen").read_text())[1])

    def test_the_first_wait_begins_with_the_call(self):
        # On a busy computer milliseconds go by before the first line is written.
        clock = iter([50.0] + [50.003] * 9)
        with mock.patch.dict(os.environ, LC_SPOOL_TRACE="1"), mock.patch.object(worker.Steps, "write") as said:
            with mock.patch.object(worker.time, "monotonic", lambda: next(clock)):
                worker.Steps()
        self.assertEqual([row.args[0]["at"] for row in said.call_args_list], [0])

    def test_the_model_is_told_as_soon_as_the_tool_names_it(self):
        def by(model, **more):
            line = claude({"type": "text", "text": REPLY}, **more)
            return {**line, "message": {**line["message"], "model": model}}

        (self.home / ".claude").mkdir()
        (self.home / ".claude/settings.json").write_text(json.dumps({"effortLevel": "xhigh", "apiKeyHelper": "hunter2"}))
        init = {**CLAUDE[0], "model": "claude-opus-5-6[1m]", "fast_mode_state": "on"}
        lines = [init, by("claude-opus-5-6"), by("<synthetic>"), by("claude-haiku-5-5", parent_tool_use_id="c"),
                 by("claude-sonnet-5-6"), {**CLAUDE[-1], "result": REPLY}]
        self.call("claude", lines, "--project", str(self.repo), "--model", "claude-opus-5-6")
        first, other = {"from": "tool", "model": init["model"], "fast": True}, {"from": "tool", "model": "claude-sonnet-5-6"}
        # User settings ignore a top-level effortLevel for Opus 5.6.
        # https://code.claude.com/docs/en/settings-reference
        self.assertEqual(self.said, [first, other])
        self.assertNotIn("hunter2", self.raw)
        (self.home / ".claude/settings.json").write_text(json.dumps({
            "modelSettings": {"claude-opus-5-6": {"effortLevel": "xhigh"}}, "apiKeyHelper": "hunter2"}))
        self.call("claude", lines, "--project", str(self.repo), "--model", "claude-opus-5-6")
        self.assertEqual(self.said, [{"from": "settings", "effort": "xhigh"}, first, other])
        # What is set for the project comes before what is set for everything.
        (self.repo / ".claude").mkdir()
        (self.repo / ".claude/settings.json").write_text(json.dumps({"effortLevel": "low"}))
        for words in (["add", "-A"], ["-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "Settings"]):
            subprocess.run(["git", *words], cwd=self.repo, check=True)
        self.call("claude", lines, "--project", str(self.repo), "--model", "claude-opus-5-6")
        self.assertEqual(self.said[0], {"from": "settings", "effort": "low"})

    def test_the_settings_of_a_tool_count_only_where_a_call_loads_them(self):
        (self.home / ".grok").mkdir()
        (self.home / ".grok/config.toml").write_text(
            '[ui]\ndefault = "hunter2"\n[models]\ndefault = "grok-4.7"\ndefault_reasoning_effort = "high"\n[mcp]\ndefault = "hunter2"\n')
        lines = [GROK[0], claude({"type": "text", "text": REPLY}), {**GROK[-1], "result": REPLY}]
        self.call("grok", lines)
        self.assertEqual(self.said, [{"from": "settings", "model": "grok-4.7", "effort": "high"}])
        self.call("grok", lines, "--model", "grok-4.6")
        self.assertEqual(self.said, [])
        # Spool starts Codex without the settings of its user.
        (self.home / ".codex").mkdir()
        (self.home / ".codex/config.toml").write_text('model = "gpt-6.3-astra"\nmodel_reasoning_effort = "xhigh"\n')
        self.call("codex", [*CODEX[:2], item("completed", id="e", type="agent_message", text=REPLY), CODEX[-1]])
        self.assertEqual(self.said, [])

    def test_each_tool_has_a_given_level_one_from_its_settings_and_none(self):
        claude_lines = [{**CLAUDE[0], "model": "claude-opus-5-6"}, claude({"type": "text", "text": REPLY}), CLAUDE[-1]]
        grok_lines = [GROK[0], claude({"type": "text", "text": REPLY}), {**GROK[-1], "result": REPLY}]
        codex_lines = [*CODEX[:2], item("completed", id="e", type="agent_message", text=REPLY), CODEX[-1]]
        # A level given with --effort reaches the tool. Settings of that call stay behind it.
        self.call("claude", claude_lines, "--model", "claude-opus-5-6", "--effort", "max")
        self.assertFalse(any(row.get("from") == "settings" and row.get("effort") == "max" for row in self.said))
        seen = json.loads((self.home / "seen").read_text())[0]
        self.assertEqual(seen[seen.index("--effort"):seen.index("--effort") + 2], ["--effort", "max"])
        self.call("grok", grok_lines, "--model", "grok-4.7", "--effort", "low")
        seen = json.loads((self.home / "seen").read_text())[0]
        self.assertIn("--reasoning-effort", seen)
        self.assertEqual(seen[seen.index("--reasoning-effort") + 1], "low")
        self.call("codex", codex_lines, "--model", "gpt-6.3-astra", "--effort", "xhigh")
        seen = json.loads((self.home / "seen").read_text())[0]
        self.assertTrue(any('model_reasoning_effort="xhigh"' in part for part in seen))
        self.call("glm", claude_lines, "--model", "glm-5.4", "--effort", "high")
        seen = json.loads((self.home / "seen").read_text())[0]
        self.assertEqual(seen[seen.index("--effort"):seen.index("--effort") + 2], ["--effort", "high"])
        # Settings that this call loads.
        (self.repo / ".claude").mkdir(exist_ok=True)
        (self.repo / ".claude/settings.json").write_text(json.dumps({"effortLevel": "low"}))
        for words in (["add", "-A"], ["-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "Settings"]):
            subprocess.run(["git", *words], cwd=self.repo, check=True)
        self.call("claude", claude_lines, "--project", str(self.repo), "--model", "claude-opus-5-6")
        self.assertEqual(self.said[0], {"from": "settings", "effort": "low"})
        (self.home / ".grok").mkdir(exist_ok=True)
        (self.home / ".grok/config.toml").write_text('[models]\ndefault = "grok-4.7"\ndefault_reasoning_effort = "high"\n')
        self.call("grok", grok_lines)
        self.assertEqual(self.said[0], {"from": "settings", "model": "grok-4.7", "effort": "high"})
        (self.home / ".grok/config.toml").write_text(
            '[models]\ndefault = "grok-4.7"\ndefault_reasoning_effort = "high"\n[model.grok-4.6]\nreasoning_effort = "low"\n')
        self.call("grok", grok_lines, "--model", "grok-4.6")
        self.assertEqual(self.said[0], {"from": "settings", "effort": "low"})
        # Codex ignores the settings of its user. GLM has its own empty folder.
        (self.home / ".codex").mkdir(exist_ok=True)
        (self.home / ".codex/config.toml").write_text('model_reasoning_effort = "xhigh"\n')
        self.call("codex", codex_lines, "--model", "gpt-6.3-astra")
        self.assertFalse(any(row.get("from") == "settings" for row in self.said))
        (self.home / ".claude").mkdir(exist_ok=True)
        (self.home / ".claude/settings.json").write_text(json.dumps({"effortLevel": "low"}))
        self.call("glm", claude_lines, "--model", "glm-5.4")
        self.assertFalse(any(row.get("from") == "settings" for row in self.said))
        # Antigravity and Devin keep no documented effort key. A made-up one is ignored.
        (self.home / ".gemini").mkdir()
        (self.home / ".gemini/antigravity-cli").mkdir()
        (self.home / ".gemini/antigravity-cli/settings.json").write_text(json.dumps({"effort": "low"}))
        self.assertEqual(worker.own_settings(SimpleNamespace(provider="agy", model="gemini-4-neon", program=[]), self.repo, {"HOME": str(self.home)}), {})
        (self.home / ".config").mkdir()
        (self.home / ".config/devin").mkdir()
        (self.home / ".config/devin/config.json").write_text(json.dumps({"agent": {"model": "swe-2-1", "effort": "low"}}))
        self.assertEqual(worker.own_settings(SimpleNamespace(provider="devin", model="swe-2-1", program=[]), self.repo, {"HOME": str(self.home)}), {})
        # None: no --effort and no settings that apply.
        self.call("claude", claude_lines, "--model", "claude-opus-5-6")
        self.assertFalse(any(row.get("effort") for row in self.said))
        (self.home / ".grok/config.toml").write_text('[models]\ndefault = "grok-4.7"\n')
        self.call("grok", grok_lines)
        self.assertFalse(any(row.get("effort") for row in self.said))
        self.call("codex", codex_lines, "--model", "gpt-6.3-astra")
        self.assertFalse(any(row.get("effort") for row in self.said))
        self.call("glm", claude_lines, "--model", "glm-5.4")
        self.assertFalse(any(row.get("effort") for row in self.said))

    def test_a_server_can_name_the_model_behind_an_alias(self):
        class Server(BaseHTTPRequestHandler):
            def do_POST(self):
                self.rfile.read(int(self.headers["Content-Length"]))
                body = json.dumps({"model": "qwen3.8-27b", "choices": [{"finish_reason": "stop", "message": {"content": REPLY}}]}).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_):
                pass

        server = HTTPServer(("127.0.0.1", 0), Server)
        self.addCleanup(server.server_close)
        threading.Thread(target=server.handle_request, daemon=True).start()
        self.call("local", [], "--model", "fast", "--port", str(server.server_port))
        self.assertEqual(self.said, [{"from": "tool", "model": "qwen3.8-27b"}])

    def test_a_call_without_tools_is_waiting_thinking_and_replying(self):
        text = {"type": "text", "text": REPLY}
        done, steps = self.call("grok", [GROK[0], 0.3, GROK[2], 0.3, GROK[4], 0.3, claude(text), {**GROK[-1], "result": REPLY}])
        self.assertEqual((json.loads(done.stdout)["tokens"], [s["kind"] for s in steps]), (7, ["waiting", "thinking", "replying"]))
        done, steps = self.call("codex", [*CODEX[:4], 0.3, item("completed", id="e", type="agent_message", text=REPLY), CODEX[-1]])
        self.assertEqual((json.loads(done.stdout)["tokens"], [s["kind"] for s in steps]), (7, ["thinking", "replying"]))

    def test_an_agent_that_only_prints_its_reply_is_one_wait(self):
        done, steps = self.call("codex", [0.2, REPLY])
        self.assertEqual(json.loads(done.stdout)["edits"], {"sum.py": "a + b\n"})
        self.assertEqual([(s["n"], s["kind"], s["at"]) for s in steps], [(1, "waiting", 0)])
        self.assertGreater(steps[0]["end"], 150)

    def test_a_stopped_stream_is_not_an_answer(self):
        text = claude({"type": "text", "text": REPLY})
        for provider, lines in (("grok", [GROK[0], text]), ("codex", [*CODEX[:2], {"type": "turn.failed", "error": {}}]),
                                ("grok", [GROK[0], text, {**GROK[-1], "is_error": True}])):
            done, steps = self.call(provider, lines)
            self.assertEqual((done.returncode, json.loads(done.stdout)["status"]), (68, "worker_stopped"))
            self.assertTrue(steps and all("end" in step for step in steps))

    def test_nothing_is_said_unless_the_engine_asks(self):
        done, _ = self.call("grok", [GROK[0], claude({"type": "text", "text": REPLY}), GROK[-1]], trace=False)
        self.assertEqual((done.returncode, done.stderr), (0, ""))

    def test_antigravity_says_when_it_starts_to_reply(self):
        steps = worker.Steps()
        steps.start -= 1
        update = lambda kind, state: {"event": "step_update", "step_update": {"step_type": kind, "state": state}}
        for event in (update("user_input", "DONE"), update("agent_response", "ACTIVE"), update("agent_response", "ACTIVE")):
            steps.feed(event)
        self.assertEqual([(k, v["kind"]) for k, v in steps.open.items()], [("model", "replying")])
        steps.feed({"event": "result", "result": {}})
        self.assertEqual(steps.open, {})

    def test_claude_code_tells_what_each_model_used(self):
        cache = dict(cache_read_input_tokens=300, cache_creation_input_tokens=100, cache_creation=dict(ephemeral_5m_input_tokens=40, ephemeral_1h_input_tokens=60))
        first = dict(input_tokens=4, output_tokens=1, output_tokens_details=dict(thinking_tokens=1), speed="fast", service_tier="standard", **cache)
        helper = by("claude-haiku-5-5", "m2", dict(input_tokens=50, output_tokens=20), parent_tool_use_id="c")
        helper["message"]["stop_reason"] = "end_turn"
        # Each part of an answer repeats its counts, and those of its output are not real yet.
        opus = lambda key, usage: by("claude-opus-5-6", key, usage)
        lines = [CLAUDE[0], opus("m1", first), opus("m1", first), helper, by("<synthetic>", "m3", dict(input_tokens=0, output_tokens=0)),
                 opus("m4", dict(input_tokens=1, output_tokens=1, speed="fast")), opus("m5", dict(input_tokens=0, output_tokens=1)), 0.3]
        models = {
            "claude-haiku-5-5": dict(inputTokens=50, outputTokens=20, cacheReadInputTokens=0, cacheCreationInputTokens=0, webSearchRequests=0, costUSD=0.1),
            "claude-opus-5-6[1m]": dict(inputTokens=4, outputTokens=90, thinkingTokens=70, cacheReadInputTokens=300, cacheCreationInputTokens=100, cacheCreationEphemeral1hInputTokens=60),
        }
        end = dict(CLAUDE[-1], result=REPLY, usage=dict(first, output_tokens=90), modelUsage=models)
        fast = dict(model="claude-opus-5-6", fast=True, input=5, cached=300, written=100, written_long=60)
        so_far = [fast, dict(model="claude-haiku-5-5", input=50, output=20), dict(model="claude-opus-5-6", input=0)]
        done, _ = self.call("claude", [*lines, end])
        self.assertEqual((json.loads(done.stdout)["tokens"], self.used[-2]), (564, so_far))
        self.assertEqual(self.used[-1], [dict(fast, model="claude-opus-5-6[1m]", input=4, output=90, thinking=70), dict(model="claude-haiku-5-5", input=50, cached=0, written=0, output=20)])
        # What a stopped call told until then is what it cost at least, and a failed one still counts.
        done, _ = self.call("claude", [*lines, 5], "--timeout", "1")
        self.assertEqual((done.returncode, self.used[-1]), (68, so_far))
        done, _ = self.call("claude", [*lines, dict(end, is_error=True, subtype="error_max_turns")])
        self.assertEqual((done.returncode, self.used[-1][0]["output"]), (68, 90))

    def test_codex_and_grok_tell_it_at_the_end(self):
        codex = dict(input_tokens=1000, cached_input_tokens=700, cache_write_input_tokens=200, output_tokens=50, reasoning_output_tokens=20)
        grok = dict(inputTokens=100, cacheReadTokens=700, cacheWriteTokens=200, outputTokens=50, reasoningTokens=20)
        text = [item("completed", id="e", type="agent_message", text=REPLY)]
        for provider, lines in (("codex", [*text, dict(CODEX[-1], usage=codex)]), ("grok", [claude({"type": "text", "text": REPLY}), dict(GROK[-1], result=REPLY, usage=grok)])):
            with self.subTest(provider):
                done, _ = self.call(provider, lines)
                self.assertEqual((json.loads(done.stdout)["tokens"], self.used), (1050, [[dict(input=100, cached=700, written=200, output=50, thinking=20)]]))

    def test_antigravity_tells_it_after_each_step(self):
        steps = worker.Steps()
        usage = lambda *n: dict(zip(("input_tokens", "output_tokens", "thinking_tokens", "cache_read_tokens"), n), total_tokens=n[0] + n[1])
        step = lambda n, *used: {"event": "step_update", "step_update": {"step_index": n, "state": "DONE", "step_type": "agent_response", **({"usage": usage(*used)} if used else {})}}
        odd = step(6)
        odd["step_update"]["usage"] = "much"
        for event in (step(0), step(3, 9000, 1, 0, 0), step(3, 10418, 589, 551, 8113), step(4, 116, 7, 0, None), step(5, -1, 7, 0, 0), odd):
            steps.feed(event)
        self.assertEqual(steps.used(), [dict(input=10534, output=596, thinking=551, cached=8113)])
        steps.feed({"event": "result", "result": {"status": "ERROR", "usage": {}}})
        self.assertEqual(len(steps.used()), 1)
        steps.feed({"event": "result", "result": {"usage": usage(10600, 600, 551, 8113)}})
        self.assertEqual(steps.used(), [dict(input=10600, output=600, thinking=551, cached=8113)])

    def test_a_line_about_many_models_stays_short(self):
        models = {f"model-{n}-with-a-rather-long-name": dict(inputTokens=10**6 + n, outputTokens=10**6) for n in range(30)}
        self.call("claude", [CLAUDE[0], dict(CLAUDE[-1], result=REPLY, modelUsage=models)])
        line = next(line for line in self.raw.splitlines() if "used" in line)
        self.assertTrue(700 < len(line) < 1024, len(line))
        self.assertEqual(self.used[0][0]["input"], 10**6 + 29)

    def test_windows_tells_it_once_the_call_has_ended(self):
        for asked, used in ("1", [dict(input=1, cached=4, output=2)]), ("0", []):
            with mock.patch.dict(os.environ, LC_SPOOL_TRACE=asked), mock.patch.object(worker.os, "write"):
                steps = worker.Steps()
            with mock.patch.object(worker, "WINDOWS", True), tempfile.TemporaryFile() as output:
                with self.assertRaises(ZeroDivisionError), steps.follow(output, "."):
                    output.write(b"no event\n" + json.dumps(CODEX[-1]).encode() + b"\n")
                    1 / 0
            self.assertEqual(steps.used(), used)

    def test_somebody_who_waits_for_the_answer_sees_it_grow(self):
        at, plan = len(REPLY) // 2, "A \U0001f9f5 of thought, " * 40
        parts, text = (REPLY[:at], REPLY[at:]), {"type": "text", "text": REPLY}
        piece = lambda part: {"type": "stream_event", "event": {"type": "content_block_delta", "delta": part}}
        init, whole, result = (dict(line, session_id="1") for line in claude_completed(REPLY))
        # The whole message comes after its parts, which only Grok sends as messages too.
        for provider, lines, flags in (
            ("claude", [
                init, piece({"type": "thinking_delta", "thinking": plan}), piece({"type": "signature_delta", "signature": "hunter2"}), 0.3,
                *(piece({"type": "text_delta", "text": part}) for part in parts), 0.3, whole, result,
            ], ("--include-partial-messages", '{"showThinkingSummaries": true}')),
            ("grok", [
                GROK[0], {**GROK[2], "text": plan}, 0.3, *({**claude({"type": "text", "text": part}), "timestamp_ms": 5} for part in parts),
                0.3, claude(text), {**GROK[-1], "result": REPLY},
            ], ("--include-partial-messages",)),
            ("codex", [*CODEX[:2], item("completed", id="0", type="reasoning", text=plan), 0.3, item("completed", id="e", type="agent_message", text=REPLY),
                       CODEX[-1]], ()),
        ):
            with self.subTest(provider):
                more = ("--quota-events",) if provider == "claude" else ()
                done, steps = self.call(provider, lines, *more, words=True)
                self.assertEqual((done.returncode, json.loads(done.stdout)["edits"]), (0, {"sum.py": "a + b\n"}))
                self.assertEqual(self.words, {"thought": plan.strip(), "text": REPLY})
                self.assertLess(max(len(line.encode()) for line in self.raw.splitlines()), 1024)
                self.assertEqual([step["kind"] for step in steps if step["kind"] != "waiting"], ["thinking", "replying"])
                argv, env = json.loads((self.home / "seen").read_text())
                self.assertFalse(set(flags) - set(argv), argv)
                self.assertNotIn("LC_SPOOL_TEXT", env)
                self.assertNotIn("hunter2", self.raw)
                # Nobody waits for the words of a job, so they stay where they are.
                self.call(provider, lines, *more)
                self.assertEqual(self.words, {"thought": "", "text": ""})
                self.assertFalse(set(flags) & set(json.loads((self.home / "seen").read_text())[0]))

    def test_the_words_of_antigravity_and_of_an_agent_with_acp_grow_too(self):
        steps = worker.Steps()
        steps.talks = True
        say = lambda state, text: {"event": "step_update", "step_update": {"step_type": "agent_response", "state": state, "text_delta": text}}
        chunk = lambda kind, text: {"jsonrpc": "2.0", "method": "session/update", "params": {"update": {
            "sessionUpdate": f"agent_{kind}_chunk", "content": {"type": "text", "text": text}}}}
        for event in (say("ACTIVE", "One "), say("DONE", "two."), chunk("thought", "Why"), chunk("message", "Three")):
            steps.feed(event)
        self.assertEqual([(kind, "".join(text)) for kind, text in steps.words], [
            ("text", "\n\nOne two."), ("thought", "\n\nWhy"), ("text", "\n\nThree")])

    def test_a_command_in_the_shell_of_the_fence_is_a_command(self):
        given = {"command": "npx playwright test --key hunter2", "seconds": 60}
        call = dict(id="a", type="mcp_tool_call", server="shell", tool="run", arguments=given)
        for agent, lines in (
            ("claude", [use("a", "mcp__shell__run", **given), back("a", True)]),
            ("codex", [item("started", status="in_progress", **call), item("completed", status="failed", **call)]),
        ):
            with self.subTest(agent):
                steps = worker.Steps()
                for line in lines:
                    steps.feed(line)
                ended = next(step for step in steps.changed if step["target"])
                self.assertEqual((ended["kind"], ended["target"], ended["failed"]), ("testing", "npx playwright test", True))

    def test_a_step_that_reads_no_known_file_tells_it_apart(self):
        with tempfile.TemporaryDirectory() as room:
            Path(room, "LICENSE").write_text("Free.\n")
            steps = worker.Steps()
            steps.room = os.path.realpath(room)
            calls = [("Bash", dict(command="cat LICENSE")), ("Bash", dict(command="cat a/b.txt")), ("Read", dict(file_path="LICENSE")),
                     ("Bash", dict(command='cat "$ONE"')), ("Bash", dict(command='cat "$TWO"')),
                     ("WebFetch", dict(url="https://example.com/1")), ("WebFetch", dict(url="https://example.com/2"))]
            for at, (name, given) in enumerate(calls):
                steps.feed(use(str(at), name, **given))
            read = [(step["target"], step.get("digest")) for step in steps.changed if step["kind"] == "reading" and step["end"] is None]
        self.assertEqual(read[:3], [("LICENSE", None), ("a/b.txt", None), ("LICENSE", None)])
        self.assertEqual([target for target, _ in read[3:]], ["cat", "cat", "WebFetch", "WebFetch"])
        self.assertEqual(len({digest for _, digest in read[3:]} - {None}), 4)

    def test_a_shell_line_becomes_a_kind_and_a_plain_name(self):
        cases = {
            "bash -lc 'cd /x && cargo test --locked foo 2>&1 | tail -20'": ("testing", "cargo test"),
            "./target/debug/spool check": ("testing", "spool check"),
            "npm run test:ui": ("testing", "npm run test:ui"),
            "python3 -m unittest discover": ("testing", "python3 unittest discover"),
            "python3 adapters/test_worker.py Foo": ("testing", "python3 test_worker.py"),
            "cat src/main.rs": ("reading", "src/main.rs"),
            "sed -n '1,20p' /room/src/a.rs | head": ("reading", "src/a.rs"),
            "cat /elsewhere/notes.txt": ("reading", "notes.txt"),
            "sed -i '' s/a/b/ x.rs": ("editing", "sed"),
            "cat > src/new.rs <<'EOF'\nfn test() {}\nEOF\n": ("editing", "src/new.rs"),
            "python3 - <<EOF\nimport pytest\nEOF": ("command", "python3"),
            "rg -n foo src | head": ("searching", "rg"),
            "# look\nls -la": ("searching", "ls"),
            "git diff --stat": ("command", "git diff"),
            "git stash": ("editing", "git stash", True),
            "git checkout -- a.rs": ("editing", "git checkout", True),
            "git checkout -b work": ("command", "git checkout"),
            "A=b gh api /user": ("command", "gh api"),
            "curl -H 'X: hunter2' https://example.com/hunter2": ("command", "curl"),
            "deploy hunter2": ("command", "deploy"),
            "$(cat x) y": ("command", "a program"),
            "echo 'open": ("command", "shell"),
            "echo hi > /dev/null": ("command", "shell"),
            "": ("command", "shell"),
        }
        for line, wanted in cases.items():
            with self.subTest(line):
                self.assertEqual(worker.command_step(line, "/room"), (*wanted, False)[:3])


if __name__ == "__main__":
    unittest.main()
