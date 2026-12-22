"""What an agent did during a call, told as short steps and never as content."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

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
    item("started", id="a", type="command_execution", command="bash -lc 'cat sum.py'", exit_code=None, status="in_progress"), 0.1,
    item("completed", id="a", type="command_execution", command="bash -lc 'cat sum.py'", exit_code=0, status="completed"), 0.1,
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
        for name in ("claude", "codex", "grok", "devin"):
            path = self.home / name
            path.write_text(PLAYER.replace("PYTHON", sys.executable))
            path.chmod(0o755)
        self.repo = self.home / "repo"
        self.repo.mkdir()
        for args in (["init", "-q"], ["-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "First", "--allow-empty"]):
            subprocess.run(["git", *args], cwd=self.repo, check=True)

    def call(self, provider, lines, *more, trace=True):
        (self.home / "lines").write_text(json.dumps(lines))
        request = dict(version=1, role="writer", goal="Fix it", files={"sum.py": "a - b\n"}, briefs=[], writable=["sum.py"], feedback="")
        env = dict(HOME=str(self.home), PATH=f"{self.home}:{os.environ['PATH']}", **({"LC_SPOOL_TRACE": "1"} if trace else {}))
        done = subprocess.run([sys.executable, "-I", WORKER, provider, "--allow-remote", *more], input=json.dumps(request),
                              env=env, capture_output=True, text=True, timeout=60)
        self.raw = done.stderr
        last = {step["n"]: step for step in map(json.loads, filter(lambda line: line[0] == "{", done.stderr.splitlines()))}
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
