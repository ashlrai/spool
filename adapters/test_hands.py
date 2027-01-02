"""An agent works in a copy with its own tools. Only a proposal comes out."""
import ast
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

import storage
from test_fence import FENCE, LOCAL, MAC, NO_FENCE
import together
from worker import (COUNTS, QuotaPaused, Refusal, Steps, acp_allows, acp_reply, claude_result, filled,
                    shows_only, total)

WORKER = Path(__file__).with_name("worker.py")

# Stands in for each agent program. It does what the test's goal says.
AGENT = """#!PYTHON
import json, os, pathlib, subprocess, sys
argv = sys.argv[1:]
if argv == ["models"]:
    sys.exit()
name = pathlib.Path(sys.argv[0]).name
said = pathlib.Path(argv[argv.index("--prompt-file") + 1]).read_text() if name == "grok" else sys.stdin.read()
git = lambda *a: subprocess.run(["git", *a], capture_output=True, text=True).stdout.strip()
seen = dict(argv=argv, said=said, cwd=os.getcwd(), env=dict(os.environ), remotes=git("remote"),
            changed=git("status", "--short"), log=git("log", "--format=%s", "-1"), tool=pathlib.Path("tool.py").read_text(),
            files={str(p): p.read_text() for p in pathlib.Path().rglob("*") if p.is_file() and p.parts[0] != ".git"})
pathlib.Path(os.environ["HOME"], "seen.json").write_text(json.dumps(seen))
text = "Fixed the sum. Ran the tests."
exec(said.split("DO:", 1)[1].split("END", 1)[0])
# Claude counts what came from its cache apart. The others include it.
usage = dict(input_tokens=1, cache_creation_input_tokens=1, cache_read_input_tokens=3) if name == "claude" else dict(input_tokens=5, cached_input_tokens=3)
usage["output_tokens"] = 2
for event in [
    dict(type="item.completed", item=dict(type="agent_message", text=text)), dict(type="turn.failed" if "FAIL" in said else "turn.completed", usage=usage),
] if name == "codex" else [dict(type="result", subtype="success", is_error="FAIL" in said, result=text, usage=usage)]:
    print(json.dumps(event))
"""


@unittest.skipIf(os.name == "nt", "agents' sandboxes need macOS or Linux")
class HandsTests(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.home = Path(room.name).resolve()
        self.repo = self.home / "repo"
        self.repo.mkdir()
        self.bin = self.home / "bin"
        self.bin.mkdir()
        for name in ("claude", "codex", "grok", "socat", *["bwrap"] * (not LOCAL)):
            (self.bin / name).write_text(NO_FENCE if name in ("bwrap", "socat") else AGENT.replace("PYTHON", sys.executable))
            (self.bin / name).chmod(0o755)
        self.git("init", "-q")
        (self.repo / "sum.py").write_text("old\n")
        (self.repo / "tool.py").write_text("helper\n")
        self.git("add", "-A")
        self.git("-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "First")
        self.git("remote", "add", "origin", "https://github.com/acme/site")
        (self.repo / "tool.py").write_text("unfinished\n")

    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.repo, check=True, capture_output=True, text=True).stdout

    def start(self, do, agent="grok", role="writer", options=(), env={}, apps=None, worker=WORKER, **more):
        request = dict(version=1, role=role, goal=f"Fix it. DO:{do}END", files={"sum.py": "a - b\n", "new.py": ""},
                       briefs=[], writable=["sum.py", "new.py"], **{"feedback": "", **more})
        env = dict(HOME=str(self.home), PATH=f"{self.bin}:{os.environ['PATH']}", XAI_API_KEY="paid", RUSTFLAGS="-g") | env
        if apps:
            env["SPOOL_APPS"] = json.dumps(apps)
        seen = self.home / "seen.json"
        seen.unlink(missing_ok=True)
        done = subprocess.run(
            [sys.executable, "-I", worker, agent, "--allow-remote", "--project", self.repo, *options],
            input=json.dumps(request), env=env, capture_output=True, text=True, timeout=60)
        self.seen = json.loads(seen.read_text()) if seen.exists() else None
        return done

    def work(self, do, agent="grok", role="writer", **more):
        done = self.start(do, agent, role, **more)
        return done.returncode, json.loads(done.stdout or "null")

    def refused(self, reason, *options):
        """The agent never starts, and nobody takes that for a wrong answer."""
        done = self.start("pass", options=options, env={"LC_SPOOL_TRACE": "1"})
        return self.stopped(done, reason)

    def stopped(self, done, reason):
        self.assertEqual((done.returncode, done.stdout), (68, '{"version":1,"status":"worker_stopped","stage":"setup"}'))
        self.assertIsNone(self.seen)
        # Someone who starts the worker by hand reads why.
        *steps, why = done.stderr.splitlines()
        self.assertEqual(why, reason)
        steps = {step["n"]: step for step in map(json.loads, steps)}
        last = steps[max(steps)]
        self.assertEqual((last["kind"], last["target"], last["failed"]), ("command", "setup", True))
        return last

    def gone(self, name):
        """The process whose number is in this file ended."""
        together.outside(self, "ps")
        pid = (self.home / name).read_text().strip()
        for _ in range(50):
            state = subprocess.run(["ps", "-o", "stat=", "-p", pid], capture_output=True, text=True).stdout.strip()
            if state[:1] in ("", "Z"):
                return True
            time.sleep(0.1)
        return False

    def test_the_agent_gets_a_private_copy_and_a_proposal_comes_back(self):
        do = "pathlib.Path('sum.py').write_text('a + b\\n'); pathlib.Path('tool.py').write_text('x')"
        for agent in ("grok", "claude", "codex"):
            with self.subTest(agent):
                code, reply = self.work(do, agent)
                self.assertEqual((code, reply["edits"]), (0, {"sum.py": "a + b\n"}))
                self.assertEqual(reply["brief"], "Fixed the sum. Ran the tests.\n\nAlso changed, but not kept: tool.py")
                self.assertEqual(reply["tokens"], 7)
                # The committed project with the request on top, and nowhere to push.
                self.assertEqual((self.seen["tool"], self.seen["changed"], self.seen["remotes"]), ("helper\n", "", ""))
                self.assertEqual(self.seen["log"], "Start here")
                self.assertNotIn("XAI_API_KEY", self.seen["env"])
                self.assertEqual(self.seen["env"]["RUSTFLAGS"], "-g")
                self.assertIn("- sum.py", self.seen["said"])
                self.assertIn("edit files in place", self.seen["said"].lower())
                self.assertNotIn("a - b", " ".join(self.seen["argv"]))
                self.assertFalse(Path(self.seen["cwd"]).exists())
        self.assertEqual((self.repo / "sum.py").read_text(), "old\n")
        self.assertEqual(self.git("log", "--format=%s").split(), ["First"])

    def test_a_file_that_the_agent_deletes_is_gone_in_its_proposal(self):
        # One that it may write and deletes is gone. Of any other it can only say so.
        code, reply = self.work("os.remove('sum.py'); os.rename('tool.py', 'new.py')")
        self.assertEqual((code, reply["edits"]), (0, {"sum.py": None, "new.py": "helper\n"}))
        self.assertTrue(reply["brief"].endswith("Also changed, but not kept: tool.py"), reply)
        # What nobody took is told to the next one, whoever that is.
        said = dict(version=1, stage="retry", hints=[], previous_edits={"sum.py": None})
        self.work("pass", feedback=json.dumps(said))
        self.assertIn('"rejected_edits": {"sum.py": null}', self.seen["said"])

    def test_the_attempts_before_are_branches_and_not_in_its_files(self):
        (self.repo / "sum.py").chmod(0o755)
        self.git("-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qam", "Second")
        attempts = [{"sum.py": "a + 1\n"}, {"sum.py": None, "new.py": "x" * 9000 + "\n"}]
        show = lambda *words: f"git({', '.join(map(repr, words))})"
        do = ("text = repr([" + ", ".join((
            show("show", "--format=%s", "attempt-1", "--", "sum.py"), show("show", "--format=", "--stat=100", "attempt-2"),
            show("status", "--short"), show("log", "--format=%s", "-1"), "oct(os.stat('sum.py').st_mode)[-3:]",
            "pathlib.Path('sum.py').read_text()", "pathlib.Path('new.py').read_text()")) + "]); pathlib.Path('sum.py').write_text('a + b')")
        said = json.dumps(dict(version=1, stage="retry", hints=["Add a test.\nThere is none."], message="Try another way."))
        for agent in ("grok", "claude", "codex"):
            with self.subTest(agent):
                code, reply = self.work(do, agent, feedback=said, attempts=attempts)
                self.assertEqual((code, reply["edits"]), (0, {"sum.py": "a + b"}), reply)
                first, second, status, log, mode, text, new = ast.literal_eval(reply["brief"])
                self.assertTrue(first.startswith("Attempt 1\n") and first.endswith("-a - b\n+a + 1"), first)
                self.assertTrue("2 files changed" in second and "sum.py" in second, second)
                self.assertEqual((status, log, mode, text, new), ("", "Start here", "755", "a - b\n", ""))
                words = self.seen["said"]
                self.assertIn("2 attempts before this one were not accepted", words)
                self.assertIn("`git show attempt-2`", words)
                self.assertIn("Try another way.\n\n- Add a test.\nThere is none.\n", words)
        for bad in ([{"other.py": "x"}], [{"sum.py": 1}], {"sum.py": "x"}):
            self.assertNotEqual(self.start("pass", attempts=bad).returncode, 0)
            self.assertIsNone(self.seen)

    def test_a_project_of_somebody_else_is_copied_when_this_person_trusts_it(self):
        # Git's own tests say with this variable that a folder belongs to somebody else.
        # The copy belongs to whoever makes it.
        git = self.bin / "git"
        git.write_text(f"""#!/bin/sh
[ "$1" = -C ] && [ "$2" != '{self.repo}' ] || export GIT_TEST_ASSUME_DIFFERENT_OWNER=1
exec {shutil.which("git")} "$@"
""")
        git.chmod(0o755)
        self.git("config", "safe.directory", "*")  # Of itself it cannot say so.
        for trusts, copied in (("", False), ("~/other", False), ("~/repo", True), ("*", True)):
            with self.subTest(trusts):
                (self.home / ".gitconfig").write_text(f"[safe]\n\tdirectory = {trusts}\n")
                # The computers of GitHub trust everything in the settings of the system.
                env = {"GIT_CONFIG_NOSYSTEM": "1"}
                probe = self.start("pass", options=("--probe",), env=env)
                self.assertEqual(json.loads(probe.stdout)["evidence"], "cli_present" if copied else "project_invalid")
                done = self.start("pathlib.Path('sum.py').write_text('a + b\\n')", env=env)
                self.assertEqual(done.returncode == 0, copied, done.stderr)
                self.assertEqual(bool(self.seen), copied)

    def test_a_clone_without_all_files_gives_no_copy_with_holes(self):
        whole, self.repo = self.repo, self.home / "partial"
        subprocess.run(["git", "-C", whole, "config", "uploadpack.allowFilter", "true"], check=True)
        clone = ["git", "clone", "-q", "--filter=blob:none", "--no-checkout", f"file://{whole}", self.repo]
        subprocess.run(clone, check=True)
        commit = self.git("rev-parse", "HEAD").strip()
        bring = f"git -C {self.repo} archive {commit} > /dev/null"
        done = self.start("pass")
        self.assertEqual((done.returncode, self.seen), (68, None))
        self.assertEqual(done.stderr.splitlines()[-1],
                         f"The project is a clone without all of its files, as after git clone --filter. This brings them: {bring}")
        subprocess.run(bring, shell=True, check=True)
        self.assertEqual(self.work("pathlib.Path('sum.py').write_text('a + b\\n')")[0], 0)
        self.assertEqual(self.seen["tool"], "helper\n")

    def test_every_agent_stays_in_its_sandbox_without_connectors(self):
        wanted = {
            "grok": ["--sandbox workspace", "--deny MCPTool(*)"],
            "claude": ['"enabled": true', '"failIfUnavailable": true', '"allowUnsandboxedCommands": false', "--strict-mcp-config"],
            "codex": ["--sandbox workspace-write", "--ignore-user-config", "mcp_servers={}", 'forced_login_method="chatgpt"'],
        }
        for agent, parts in wanted.items():
            self.work("pathlib.Path('new.py').write_text('x')", agent)
            for part in parts:
                self.assertIn(part, " ".join(self.seen["argv"]))
            self.assertNotIn("apps", " ".join(self.seen["argv"]) + self.seen["said"])
            self.assertNotIn('"run" tool', self.seen["said"])
            # Grok's windows can share a background service, which goes on after the call.
            self.assertEqual(self.seen["env"].get("GROK_SHARED_DAEMON"), "0" if agent == "grok" else None)

    def test_the_agent_gets_no_details_of_the_ssh_session(self):
        # Over SSH the worker looks here first.
        (self.home / ".local").mkdir()
        (self.home / ".local/bin").symlink_to(self.bin)
        ssh = {"SSH_CONNECTION": "192.0.2.1 1234 192.0.2.2 22", "SSH_CLIENT": "192.0.2.1 1234 22",
               "SSH_TTY": "/dev/pts/1", "SSH_AUTH_SOCK": "/tmp/agent.sock",
               "ssh_connection": "192.0.2.3 5678 192.0.2.2 22", "Ssh_Agent_Pid": "1234"}
        self.assertEqual(self.work("pathlib.Path('new.py').write_text('x')", env=ssh)[0], 0)
        self.assertFalse(ssh.keys() & self.seen["env"].keys())
        self.assertEqual(self.seen["env"]["RUSTFLAGS"], "-g")

    def test_an_effort_for_one_call_counts_more_than_the_one_around_it(self):
        do, around = "pathlib.Path('new.py').write_text('x')", {"CLAUDE_CODE_EFFORT_LEVEL": "low"}
        for options, level in ([], "low"), (["--effort", "max"], None):
            self.assertEqual(self.work(do, "claude", options=options, env=around)[0], 0)
            self.assertEqual(self.seen["env"].get("CLAUDE_CODE_EFFORT_LEVEL"), level)
            self.assertEqual(self.seen["argv"][-len(options):] if options else [], options)

    def test_an_agent_with_apps_gets_that_one_server_and_no_other(self):
        spool = ["/opt/my spool", "--pool", '/a "b"/pool.json', "hands", "--worker", "w"]
        do = "pathlib.Path('new.py').write_text('x')"
        self.assertEqual(self.work(do, "claude", apps=spool)[0], 0)
        argv, room = self.seen["argv"], self.seen["cwd"]
        server = {"command": spool[0], "args": [*spool[1:], "--in", room, "serve"], "alwaysLoad": True}
        self.assertIn("--strict-mcp-config", argv)
        self.assertEqual(json.loads(argv[argv.index("--mcp-config") + 1]), {"mcpServers": {"apps": server}})
        self.assertEqual(argv[argv.index("--allowedTools") + 1], "mcp__apps")
        self.assertIn('The "apps" tools', self.seen["said"])
        self.assertNotIn("SPOOL_APPS", self.seen["env"])

        self.assertEqual(self.work(do, "codex", apps=spool)[0], 0)
        room = self.seen["cwd"]
        given = next(a for a in self.seen["argv"] if a.startswith("mcp_servers="))
        self.assertEqual(given, 'mcp_servers={apps={command="/opt/my spool",args=["--pool", "/a \\"b\\"/pool.json", '
                         f'"hands", "--worker", "w", "--in", "{room}", "serve"],default_tools_approval_mode="approve"}}}}')
        self.assertIn("--ignore-user-config", self.seen["argv"])

    @unittest.skipIf(MAC and not LOCAL, "no fence starts inside another")
    def test_a_shell_in_the_fence_stands_beside_the_agents_own_tools(self):
        self.work("pathlib.Path('new.py').write_text('x')", "claude")
        plain = self.seen["argv"]
        use = """
server = json.loads(argv[argv.index('--mcp-config') + 1])['mcpServers']['shell']
command = 'echo made > new.py; cp new.py "$TMPDIR/picture"; cp new.py "$HOME/outside"; ls "$TMPDIR"'
call = dict(jsonrpc='2.0', id=1, method='tools/call', params=dict(name='run', arguments=dict(command=command)))
with subprocess.Popen([server['command'], *server['args']], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as shell:
    print(json.dumps(call), file=shell.stdin, flush=True)
    pathlib.Path(os.environ['HOME'], 'answer.json').write_text(shell.stdout.readline())
"""
        code, reply = self.work(use, "claude", options=("--shell",))
        self.assertEqual((code, reply["edits"]), (0, {"new.py": "made\n"}))
        self.assertIn("picture", json.loads((self.home / "answer.json").read_text())["result"]["content"][0]["text"])
        self.assertEqual((self.home / "outside").exists(), not LOCAL)
        # It is one more server. Nothing about the agent's own sandbox changes.
        argv = self.seen["argv"]
        at = argv.index("--mcp-config")
        self.assertEqual(argv[at + 2:at + 4], ["--allowedTools", "mcp__shell"])
        self.assertEqual(argv[:at] + argv[at + 4:], plain)
        self.assertIn('Use the "run" tool', self.seen["said"])

    @unittest.skipIf(MAC and not LOCAL, "no fence starts inside another")
    def test_the_shell_and_the_apps_work_together(self):
        do, apps = "pathlib.Path('new.py').write_text('x')", ["/opt/spool", "hands"]
        for agent in "claude", "codex":
            with self.subTest(agent):
                self.assertEqual(self.work(do, agent, apps=apps, options=("--shell", "--timeout", "700"))[0], 0)
                argv, room, env = self.seen["argv"], self.seen["cwd"], self.seen["env"]
                both = {"apps": [*apps, "--in", room, "serve"],
                        "shell": [*FENCE, "--write", room, "--write", env["TMPDIR"], "--local", "--serve"]}
                self.assertIn('The "apps" tools', self.seen["said"])
                self.assertIn('Use the "run" tool', self.seen["said"])
                if agent == "claude":
                    told = {name: {"command": words[0], "args": words[1:], "alwaysLoad": True} for name, words in both.items()}
                    self.assertEqual(json.loads(argv[argv.index("--mcp-config") + 1]), {"mcpServers": told})
                    self.assertEqual(argv[argv.index("--allowedTools") + 1], "mcp__apps,mcp__shell")
                    continue
                given = next(word for word in argv if word.startswith("mcp_servers="))
                told = ['%s={command=%s,args=%s,default_tools_approval_mode="approve"' % (name, json.dumps(words[0]), json.dumps(words[1:]))
                        for name, words in both.items()]
                start, names = given[:-2].split(",tool_timeout_sec=700,env_vars=")
                self.assertEqual(start, "mcp_servers={" + "},".join(told))
                # Names only, and none of a key.
                self.assertLessEqual({"PATH", "TMPDIR", "RUSTFLAGS"}, set(json.loads(names)))
                self.assertNotIn("XAI_API_KEY", names)

    def test_without_its_fence_there_is_no_shell_and_no_agent(self):
        alone = self.home / "worker.py"
        shutil.copy(WORKER, alone)
        done = self.start("pass", "claude", options=("--shell",), worker=alone)
        self.assertEqual((done.returncode, json.loads(done.stdout)["status"]), (68, "worker_stopped"))
        self.assertIn("the fence does not start. It needs", done.stderr)
        self.assertIsNone(self.seen)
        for options, state in (("--shell",), "settings_missing"), ((), "cli_present"):
            done = self.start("pass", "claude", options=(*options, "--probe"), worker=alone)
            self.assertEqual(json.loads(done.stdout)["evidence"], state)

    def test_an_agent_that_takes_no_server_gets_its_apps_as_a_command(self):
        spool = self.home / "my spool"
        spool.write_text(f"""#!{sys.executable}
import json, os, pathlib, sys
if sys.argv[-1] != "serve":
    sys.exit(print(json.dumps(sys.argv[1:])))
told = pathlib.Path(__file__).with_name("served.json")
told.write_text("null")
sys.stdin.read()
told.write_text(json.dumps([sys.argv[1:], "XAI_API_KEY" in os.environ]))
""")
        spool.chmod(0o755)
        code, reply = self.work("""
apps = os.environ["TMPDIR"] + "/apps"
assert apps + " press APP" in said, said
pathlib.Path("new.py").write_text(subprocess.run([apps, "type", "Demo", "@k3f9a", "a 'b'"], capture_output=True, text=True).stdout)
""", "grok", apps=[str(spool), "hands", "--worker", "w"])
        self.assertEqual(code, 0)
        asks = self.seen["env"]["TMPDIR"] + "/asks"
        words = ["hands", "--worker", "w", "--through", asks]
        self.assertEqual(json.loads(reply["edits"]["new.py"]), [*words, "type", "Demo", "@k3f9a", "a 'b'"])
        # The server stood outside the sandbox, without a key, and ended with the call.
        self.assertEqual(json.loads((self.home / "served.json").read_text()), [[*words, "--in", self.seen["cwd"], "serve"], False])
        self.assertIn("--deny MCPTool(*)", " ".join(self.seen["argv"]))

    def test_apps_need_a_copy_of_the_project(self):
        done = subprocess.run([sys.executable, "-I", WORKER, "claude", "--allow-remote"], input="{}", capture_output=True, text=True,
                              env=dict(HOME=str(self.home), PATH=str(self.bin), SPOOL_APPS='["spool"]'))
        self.assertEqual((done.returncode, done.stderr), (1, "using apps needs --project\n"))

    def test_a_reader_reports_and_changes_nothing(self):
        git, log = self.bin / "git", self.home / "git.log"
        git.write_text(f"""#!/bin/sh
echo "$@" >> '{log}'
exec {shutil.which("git")} "$@"
""")
        git.chmod(0o755)
        code, reply = self.work("pathlib.Path('sum.py').write_text('mine')", role="reader")
        self.assertEqual((code, reply["edits"], reply["brief"]), (0, {}, "Fixed the sum. Ran the tests."))
        self.assertIn("Change nothing", self.seen["said"])
        self.assertNotIn("edit files in place", self.seen["said"].lower())
        self.assertEqual(log.read_text().count(" --others "), 0)
        self.assertEqual(self.work("pathlib.Path('tool.py').write_text('mine')")[0], 65)
        self.assertEqual(log.read_text().count(" --others "), 1)

    def test_reads_are_traced_without_keeping_them_as_edits(self):
        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        lines = []
        steps.on, steps.write = True, lines.append
        steps.tool("cut", "Edit", dict(file_path="sum.py", old_string="a - b", new_string=""))
        steps.back("cut", False)
        for n in range(100):
            steps.tool(n, "Read", dict(file_path=f"{n}.py"))
            steps.back(n, False)
        steps.flush()
        self.assertEqual(len(steps.edits), 1)
        self.assertEqual(sum(line["kind"] == "reading" for line in lines), 100)
        steps.tool("undo", "Edit", dict(file_path="sum.py", old_string="", new_string="a - b"))
        steps.close()
        self.assertEqual([line["target"] for line in lines if line.get("undone")], ["sum.py"])

    def test_a_bad_usage_row_does_not_hide_tokens_from_another_model(self):
        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        models = {"one": dict(input_tokens=5, output_tokens=2), "two": "unknown"}
        steps.feed(dict(type="result", modelUsage=models))
        self.assertEqual(steps.used(), [dict(model="one", input=5, output=2)])

    def test_missing_and_empty_usage_do_not_scan_token_names(self):
        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        with patch("worker.COUNTS", wraps=COUNTS) as names:
            for n in range(100):
                steps.spend(dict(type="assistant", message=dict(id=n)))
            self.assertEqual(names.items.call_count, 0)
            steps.spend(dict(type="result", modelUsage={"m": {}}, usage=dict(input_tokens=5, output_tokens=2)))
        self.assertEqual(names.items.call_count, 1)
        self.assertEqual(steps.used(), [dict(input=5, output=2)])

    def test_numbered_and_unnumbered_steps_keep_their_own_counts(self):
        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        steps.spend(dict(step_update=dict(usage=dict(input_tokens=1))))
        for n in (1, 2):
            steps.spend(dict(step_update=dict(step_index=None, usage=dict(input_tokens=1))))
            steps.spend(dict(step_update=dict(step_index=0, usage=dict(output_tokens=n))))
            self.assertEqual(steps.used(), [dict(input=1 + n, output=n)])

    def test_a_turn_without_usage_does_not_scan_earlier_turns(self):
        class Spent(dict):
            scans = 0

            def values(self):
                self.scans += 1
                return super().values()

        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        spent = steps.spent = Spent()
        for n in range(100):
            steps.record(n, dict(model="m", input=1, fast=True))
            steps.spend(dict(type="turn.completed"))
        self.assertEqual(spent.scans, 0)
        steps.spend(dict(type="result", modelUsage={"m[1m]": dict(input_tokens=100)}))
        self.assertEqual(spent.scans, 1)
        self.assertEqual(steps.used(), [dict(model="m[1m]", input=100, fast=True)])

    def test_the_final_report_checks_fast_mode_in_the_trace_totals(self):
        class Rows(dict):
            visits = 0

            def values(self):
                for row in super().values():
                    Rows.visits += 1
                    yield row

        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        for n in range(100):
            steps.record(n, dict(model="m", input=1, fast=True))
            steps.record(100 + n, dict(model="other", input=1))
        steps.used()
        steps.spent, steps.sums = Rows(steps.spent), Rows(steps.sums)
        models = {"m[1m]": dict(input_tokens=120), "other": dict(input_tokens=80)}
        steps.spend(dict(type="result", modelUsage=models))
        self.assertEqual(Rows.visits, 2)
        self.assertEqual(steps.used(), [dict(model="m[1m]", input=120, fast=True), dict(model="other", input=80)])

    def test_the_trace_stops_sizing_usage_at_the_first_row_that_does_not_fit(self):
        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        lines = []
        steps.on, steps.write = True, lines.append
        for n in range(200):
            steps.record(n, dict(model=f"m{n:03d}", input=n % 10, cached=3, written=1, output=2, thinking=1, fast=True))
        rows = steps.used()
        with patch("worker.json.dumps", wraps=json.dumps) as dumps:
            steps.flush()
        self.assertEqual(dumps.call_count, 11)
        self.assertEqual(lines, [dict(used=rows[:10])])
        self.assertEqual(len(json.dumps(lines[0]["used"])), 1000)
        self.assertEqual(steps.said, rows)

    def test_the_trace_adds_each_new_message_only_once(self):
        class Row(dict):
            visits = 0

            def items(self):
                Row.visits += 1
                return super().items()

        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        lines = []
        steps.on, steps.write = True, lines.append
        for n in range(100):
            steps.record(n, Row(model="m", input=1))
            steps.flush()
        self.assertEqual(Row.visits, 100)
        self.assertEqual([line["used"] for line in lines], [[dict(model="m", input=n)] for n in range(1, 101)])
        steps.record(0, dict(model="other", output=2))
        steps.flush()
        self.assertEqual(lines[-1]["used"], [dict(model="m", input=99), dict(model="other", output=2)])
        steps.spend(dict(type="result", usage=dict(input_tokens=100, output_tokens=2)))
        steps.flush()
        self.assertEqual(lines[-1]["used"], [dict(input=100, output=2)])

    def test_correcting_a_step_does_not_recount_the_other_steps(self):
        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()

        def report(index, **usage):
            steps.spend(dict(step_update=dict(step_index=index, model="m", usage=usage)))

        for n in range(100):
            report(n, input_tokens=1)
        self.assertEqual(steps.used(), [dict(model="m", input=100)])
        with patch.object(steps, "add_usage", wraps=steps.add_usage) as added:
            for n in range(1, 101):
                report(0, input_tokens=1, output_tokens=n)
                self.assertEqual(steps.used(), [dict(model="m", input=100, output=n)])
        self.assertEqual(added.call_count, 100)
        report(0, input_tokens=2)
        self.assertEqual(steps.used(), [dict(model="m", input=101)])
        report(0, input_tokens=2, speed="fast")
        self.assertEqual(steps.used(), [dict(model="m", input=99), dict(model="m", input=2, fast=True)])

    def test_the_trace_does_not_copy_the_reply_so_far_for_each_chunk(self):
        class Chunk(str):
            copied = 0

            def __radd__(self, earlier):
                Chunk.copied += len(earlier)
                return earlier + str(self)

        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        lines = []
        steps.on, steps.talks, steps.write = True, True, lines.append
        for _ in range(100):
            steps.say("text", Chunk("ab"))
        steps.say("thought", "wait")
        steps.say("text", "done")
        steps.flush()
        self.assertEqual(Chunk.copied, 0)
        self.assertEqual(lines, [dict(text="ab" * 80), dict(text="ab" * 20), dict(thought="wait"), dict(text="done")])

    def test_a_streamed_reply_only_adds_up_new_token_counts(self):
        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        lines = []
        steps.on, steps.talks, steps.write = True, True, lines.append
        message = dict(id="a", content=[dict(type="text", text="x")], usage=dict(input_tokens=5))
        with patch.object(steps, "used", wraps=steps.used) as used:
            for n in range(100):
                if n == 50:
                    del message["usage"]
                steps.feed(dict(type="assistant", timestamp_ms=n, message=message))
                steps.flush()
            steps.feed(dict(type="result", usage=dict(input_tokens=5, output_tokens=2)))
            steps.close()
        self.assertEqual(used.call_count, 2)
        self.assertEqual([line["used"] for line in lines if "used" in line], [[dict(input=5)], [dict(input=5, output=2)]])
        self.assertEqual("".join(line.get("text", "") for line in lines).strip(), "x" * 100)

    def test_acp_resolves_each_path_once_per_permission_request(self):
        call = dict(locations=[dict(path="sum.py")] * 50, content=[dict(path="sum.py")] * 50)
        with patch("worker.os.path.realpath", wraps=os.path.realpath) as resolved:
            self.assertTrue(acp_allows(call, self.repo))
        self.assertEqual(resolved.call_count, 1)
        # A link can change between requests.
        link = self.repo / "link"
        link.symlink_to("sum.py")
        call["content"].append(dict(path="link"))
        self.assertTrue(acp_allows(call, self.repo))
        link.unlink()
        link.symlink_to(self.home)
        self.assertFalse(acp_allows(call, self.repo))

    @unittest.skipIf(MAC and not LOCAL, "no fence starts inside another")
    def test_acp_counts_tokens_with_and_without_a_trace(self):
        agent = """
import json, pathlib
for result in (dict(protocolVersion=1), dict(sessionId="s"), dict(stopReason="end_turn")):
    request = json.loads(input())
    if request["method"] == "session/prompt":
        pathlib.Path("new.py").write_text("x")
        for update in (
            dict(sessionUpdate="agent_message_chunk", content=dict(type="text", text="Fixed it.")),
            dict(sessionUpdate="tool_call", toolCallId="a", title="Read", kind="read", status="completed"),
            dict(sessionUpdate="agent_message_chunk", content=dict(type="text", text="  ")),
            dict(sessionUpdate="tool_call", toolCallId="b", title="Read", kind="read", status="completed"),
            dict(sessionUpdate="usage_update", usage=dict(inputTokens=5, outputTokens=2)),
        ):
            print(json.dumps(dict(jsonrpc="2.0", method="session/update", params=dict(sessionId="s", update=update))))
    print(json.dumps(dict(jsonrpc="2.0", id=request["id"], result=result)), flush=True)
"""
        for trace in ("0", "1"):
            for stop in ("end_turn", "max_tokens"):
                with self.subTest(trace=trace, stop=stop):
                    options = ("--", sys.executable, "-c", agent.replace("end_turn", stop))
                    code, reply = self.work("pass", "acp", options=options, env={"LC_SPOOL_TRACE": trace})
                    self.assertEqual((code, reply.get("edits"), reply.get("tokens")), (0, {"new.py": "x"}, 7), reply)
                    self.assertEqual(reply["brief"].splitlines()[0], "Fixed it.")
                    if stop == "max_tokens":
                        self.assertIn("cut off", reply["brief"])

    @unittest.skipIf(MAC and not LOCAL, "no fence starts inside another")
    def test_acp_counts_what_the_end_of_a_turn_says(self):
        # As Gemini CLI 0.74.1 ends a turn. It names its setting for each request but the first.
        usage = dict(inputTokens=10000, outputTokens=80, cachedReadTokens=4000, thoughtTokens=20, totalTokens=10080)
        models = [dict(model=name, token_count=dict(input_tokens=5000, output_tokens=40)) for name in ("gemini-9-pro", "auto")]
        meta = dict(quota=dict(token_count=dict(input_tokens=10000, output_tokens=80), model_usage=models))
        session = dict(sessionId="s", models=dict(currentModelId="auto", availableModels=[]))
        agent = f"""
import json, pathlib
for result in (dict(protocolVersion=1), {session}, dict(stopReason="end_turn", usage={usage}, _meta={meta})):
    request = json.loads(input())
    if request["method"] == "session/prompt":
        pathlib.Path("new.py").write_text("x")
    print(json.dumps(dict(jsonrpc="2.0", id=request["id"], result=result)), flush=True)
"""
        for trace in ("0", "1"):
            for stop in ("end_turn", "max_tokens"):
                with self.subTest(trace=trace, stop=stop):
                    options = ("--", sys.executable, "-c", agent.replace("end_turn", stop))
                    done = self.start("pass", "acp", options=options, env={"LC_SPOOL_TRACE": trace})
                    self.assertEqual(json.loads(done.stdout).get("tokens"), 10100, done.stderr)
                    lines = [json.loads(line) for line in done.stderr.splitlines() if line.startswith("{")]
                    used = [line["used"] for line in lines if "used" in line]
                    row = dict(model="gemini-9-pro", input=6000, cached=4000, output=100, thinking=20)
                    self.assertEqual(used, [[row]] if trace == "1" else [])
                    told = [line["model"] for line in lines if "from" in line]
                    self.assertEqual(told, ["auto", "gemini-9-pro"] if trace == "1" else [])

    @unittest.skipIf(MAC and not LOCAL, "no fence starts inside another")
    def test_an_acp_agent_that_may_not_work_is_told_from_one_that_fails(self):
        agent = """
import json, pathlib
end, words = json.loads(ENDS), json.loads(WORDS)
for result in (dict(protocolVersion=1), dict(sessionId="s"), None):
    request = json.loads(input())
    if request["method"] == "session/prompt":
        pathlib.Path("new.py").write_text("x")
        for text in words:
            update = dict(sessionUpdate="agent_message_chunk", content=dict(type="text", text=text))
            print(json.dumps(dict(jsonrpc="2.0", method="session/update", params=dict(sessionId="s", update=update))))
    print(json.dumps(dict(jsonrpc="2.0", id=request["id"], **(dict(result=result) if result else end))), flush=True)
"""
        paused, out, other, broke = (75, None), (68, "signed_out"), (68, "no_model"), (68, "transport")

        def error(code, message="Internal error", **data):
            return dict(error=dict(code=code, message=message, data=data or None))

        done = dict(result=dict(stopReason="end_turn"))
        for end, words, expected in (
            # Gemini CLI 0.74.1 gives the status of its provider, but for a model that is not there.
            (error(429, "Rate limit exceeded."), [], paused),
            (error(402, '{"error":{"code":402,"message":"No credits"}}'), [], paused),
            (error(401, '{"error":{"code":401,"message":"No key"}}'), [], out),
            (error(400, "API key not valid. Please pass a valid API key."), [], out),
            (error(500, "models/x is not found for API version v1beta"), [], other),
            (error(503, "Overloaded"), [], broke),
            # Crush 1.2.1 says it in words.
            (error(-32603, error="Too Many Requests: Failed after 4 attempts. Slow down."), [], paused),
            (error(-32603, error="Payment Required: No credits."), [], paused),
            (error(-32603, error="Unauthorized: Incorrect API key provided."), [], out),
            (error(-32603, error="Not Found: The model x does not exist."), [], other),
            (error(-32603, error="Bad Request: Too long"), [], broke),
            # Qwen Code 0.36.0 passes on what its provider said.
            (error(-32603, details="402 Insufficient credits."), [], paused),
            (error(-32603, details="401 Incorrect API key provided."), [], out),
            # Mistral Vibe 3.2.10 has a number of its own.
            (error(-31001, "Rate limit exceeded for mistral (model: x).", provider="mistral"), [], paused),
            (error(-32603, "Client error '404 Not Found' for url 'https://api.example.com'"), [], other),
            (error(-32000, "Authentication required"), [], out),
            # Kimi Code 2.12.0 has one number for most, and the one of a missing sign-in for a used-up plan too.
            (error(-32603, "You've reached your usage limit for this billing cycle. Your quota will be refreshed in the next cycle.", kind="provider.api_error"), [], paused),
            (error(-32000, "Authentication required: You have reached your 5-hour usage limit."), [], paused),
            (error(-32603, "You exceeded your current quota, please check your plan and billing details.", kind="provider.api_error"), [], paused),
            (error(-32000, "Authentication required: Incorrect API key provided."), [], out),
            (error(-32603, "Too long", kind="provider.api_error"), [], broke),
            # Copilot CLI 1.0.129 ends the turn as if all was well, and says it in place of an answer.
            (done, ["I begin. ", "Error: 402 You have no credits."], paused),
            (done, ["Error: You've reached your weekly rate limit. Please wait for your limit to reset."], paused),
            (done, ["Error: You've run out of your included AI credits for the month."], paused),
            (done, ["Error: Copilot received too many requests from your account in a short time."], paused),
            (done, ["Error: Authentication failed with provider at https://api.example.com (HTTP 401)."], out),
            (done, ["Error: Model 'x' not found on provider at https://api.example.com (HTTP 404).\n  Check it."], other),
            (done, ["Error: 503 Overloaded"], broke),
            # Words of a model about an error are no error.
            (done, ["Error: 429 is handled now.", " It waits."], (0, None)),
            (done, ["Error", ": 429 is handled now."], (0, None)),
            (done, ["It says: Error: 429 Slow down."], (0, None)),
        ):
            with self.subTest(end=end, words=words):
                script = f"ENDS, WORDS = {json.dumps(json.dumps(end))}, {json.dumps(json.dumps(words))}\n" + agent
                made = self.start("pass", "acp", options=("--", sys.executable, "-c", script))
                self.assertEqual((made.returncode, json.loads(made.stdout).get("stage")), expected, made.stderr)

    def test_an_agent_that_would_wait_for_hours_gives_its_place_back(self):
        def turn(seconds, kimi=False):
            at = int(time.time()) + seconds
            told = dict(v=1, sessionId="s", active=True, attempt=1, maxRetries=7, delayMs=seconds * 1000, retryAt=at * 1000,
                        statusCode=429, phase="http", errorMessage="HTTP 429: Slow down.")
            chunk = dict(sessionUpdate="agent_message_chunk", content=dict(type="text", text="Done."))
            # As Qwen Code 0.36.0 says it, and Kimi Code 2.12.0 between the words of its model.
            words = f"\n\nModel request failed; retrying (attempt 2) \u00b7 in {seconds}s \u00b7 rate_limit \u00b7 429 \u00b7 Slow down.\n\n"
            waits = dict(method="session/update", params=dict(update=dict(chunk, content=dict(type="text", text=words)))) if kimi else \
                dict(method="qwen/notify/session/retry-status", params=told)
            lines = [dict(id=0, result=dict(protocolVersion=1)), dict(id=1, result=dict(sessionId="s")), waits,
                     dict(method="session/update", params=dict(update=chunk)), dict(id=2, result=dict(stopReason="end_turn"))]
            lines = iter([json.dumps(dict(jsonrpc="2.0", **line)).encode() + b"\n" for line in lines])
            return at, lambda: acp_reply(io.BytesIO(), lines, "", self.repo, self.repo)

        for kimi in False, True:
            self.assertEqual(turn(30, kimi)[1](), ("Done.", False))
            at, go = turn(3600, kimi)
            with self.assertRaises(QuotaPaused) as paused:
                go()
            self.assertIn(paused.exception.until - at, (0, 1))

    def test_what_an_acp_agent_says_about_another_try_is_no_part_of_the_answer(self):
        chunk = dict(sessionUpdate="agent_message_chunk")
        copilot = [dict(chunk, content=dict(type="text", text=text)) for text in (
            "Info: Request failed due to a transient API error. Retrying...", "Fixed ", "the sum.")]
        gemini = [dict(chunk, content=dict(type="text", text="Fixed th")),
                  dict(chunk, content=dict(type="text", text="Fixed "), _meta=dict(retry=True, reset=True)),
                  dict(chunk, content=dict(type="text", text="the sum."))]
        again = "\n\nModel request failed; retrying (attempt 2) \u00b7 immediately \u00b7 APIConnectionError \u00b7 No route.\n\n"
        kimi = [dict(chunk, content=dict(type="text", text=again)), *(dict(each, messageId="msg_0_1") for each in copilot[1:])]
        for updates in copilot, gemini, kimi:
            lines = [dict(id=0, result=dict(protocolVersion=1)), dict(id=1, result=dict(sessionId="s")),
                     *(dict(method="session/update", params=dict(update=update)) for update in updates),
                     dict(id=2, result=dict(stopReason="end_turn"))]
            lines = iter([json.dumps(dict(jsonrpc="2.0", **line)).encode() + b"\n" for line in lines])
            with self.subTest(updates=updates):
                self.assertEqual(acp_reply(io.BytesIO(), lines, "", self.repo, self.repo), ("Fixed the sum.", False))
        # What its model says has the number of a message, and is its answer.
        lines = [dict(id=0, result=dict(protocolVersion=1)), dict(id=1, result=dict(sessionId="s")),
                 dict(method="session/update", params=dict(update=dict(kimi[0], messageId="msg_0_1"))), dict(id=2, result=dict(stopReason="end_turn"))]
        lines = iter([json.dumps(dict(jsonrpc="2.0", **line)).encode() + b"\n" for line in lines])
        self.assertEqual(acp_reply(io.BytesIO(), lines, "", self.repo, self.repo), (again, False))

    def test_no_token_of_an_acp_agent_counts_twice(self):
        def used(result=None, update=None):
            with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
                steps = Steps()
            if update:
                steps.spend(dict(jsonrpc="2.0", method="session/update", params=dict(update=update)))
            if result:
                steps.spend(dict(jsonrpc="2.0", id=2, result=dict(stopReason="end_turn", **result)))
            return steps.used()

        # In the newer drafts the cache is a part of the input, and what the model thought one of
        # the output. In older agents one or both stand beside that.
        for given, said in (117, 5), (10, 5), (10, 2):
            usage = dict(inputTokens=given, outputTokens=said, cachedReadTokens=100, cachedWriteTokens=7, thoughtTokens=3, totalTokens=122)
            row = dict(input=10, cached=100, written=7, output=5, thinking=3)
            with self.subTest(given=given, said=said):
                self.assertEqual(used(dict(usage=usage)), [row])
                self.assertEqual(used(update=dict(sessionUpdate="token_usage", usage=usage)), [row])
        # Qwen Code tells it beside its words, and the end of a turn replaces what came before.
        update = dict(sessionUpdate="agent_message_chunk", content=dict(type="text", text=""),
                      _meta=dict(usage=dict(inputTokens=9, outputTokens=2, totalTokens=11, cachedReadTokens=0)))
        self.assertEqual(used(update=update), [dict(input=9, cached=0, output=2)])
        self.assertEqual(used(dict(usage=dict(inputTokens=4, outputTokens=1, totalTokens=5)), update), [dict(input=4, output=1)])
        self.assertEqual(used({}, update), [dict(input=9, cached=0, output=2)])

    def test_several_models_of_one_turn_keep_all_of_its_tokens(self):
        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        names = dict(big=(900, 40), small=(100, 10))
        models = [dict(model=name, token_count=dict(input_tokens=a, output_tokens=b)) for name, (a, b) in names.items()]
        usage = dict(inputTokens=1000, outputTokens=50, cachedReadTokens=300, thoughtTokens=5, totalTokens=1050)
        steps.spend(dict(jsonrpc="2.0", id=2, result=dict(stopReason="end_turn", usage=usage, _meta=dict(quota=dict(model_usage=models)))))
        big = dict(model="big", input=600, cached=300, output=45, thinking=5)
        self.assertEqual(steps.used(), [big, dict(model="small", input=100, output=10)])
        self.assertEqual(total(steps.used()), 1055)

    def test_the_trace_skips_json_decoding_on_plain_progress_lines(self):
        event = dict(type="turn.completed", usage=dict(input_tokens=5, output_tokens=2))
        for windows in (False, True):
            with self.subTest(windows=windows), patch("worker.WINDOWS", windows):
                with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
                    steps = Steps()
                lines = []
                steps.on, steps.write = True, lines.append
                with tempfile.TemporaryFile() as output, patch("worker.json.loads", wraps=json.loads) as loads:
                    with steps.follow(output, self.repo):
                        output.write(b"Working...\n" * 100)
                        output.write((json.dumps(event) + "\n").encode("utf-8-sig"))
                        output.flush()
                steps.close()
                self.assertEqual(loads.call_count, 1)
                self.assertEqual([line["used"] for line in lines if "used" in line], [[dict(input=5, output=2)]])

    def test_the_trace_skips_aider_model_checks_on_json_events(self):
        with patch.dict(os.environ, LC_SPOOL_TRACE="0"):
            steps = Steps()
        lines = []
        steps.on, steps.write = True, lines.append
        event = dict(event="step_update", step_update=dict(step_type="checkpoint", usage=dict(input_tokens=1)))
        with tempfile.TemporaryFile() as output, patch("worker.re", wraps=re) as patterns:
            with steps.follow(output, self.repo):
                output.write(b"Model: m with diff edit format\n")
                output.write((json.dumps(event) + "\n").encode() * 100)
                output.flush()
        self.assertEqual(patterns.match.call_count, 1)
        self.assertIn({"from": "tool", "model": "m"}, lines)
        self.assertEqual(steps.used(), [dict(input=100)])

    def test_the_trace_counts_tokens_without_a_final_newline(self):
        done = self.start("print = lambda line: sys.stdout.write(line)", role="reader", env={"LC_SPOOL_TRACE": "1"})
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(json.loads(done.stdout)["tokens"], 7)
        used = [step["used"] for step in map(json.loads, done.stderr.splitlines()) if "used" in step]
        self.assertEqual(used, [[dict(input=2, cached=3, output=2)]])

    def test_the_trace_counts_tokens_when_a_codex_turn_fails(self):
        done = self.start("'FAIL'", "codex", env={"LC_SPOOL_TRACE": "1"})
        self.assertEqual((done.returncode, json.loads(done.stdout)["status"]), (68, "worker_stopped"))
        used = [step["used"] for step in map(json.loads, done.stderr.splitlines()[:-1]) if "used" in step]
        self.assertEqual(used, [[dict(input=2, cached=3, output=2)]])

    def test_claude_classifies_each_line_once_when_checking_a_rate_limit(self):
        init = dict(type="system", subtype="init", session_id="s", tools=[], mcp_servers=[])
        redraw = dict(type="system", subtype="redraw")
        statuses = [dict(type="system", subtype="status")] * 100
        usage = dict(input_tokens=0, output_tokens=0)
        message = dict(content=[dict(type="text", text="Busy")], stop_reason=None, usage=usage)
        assistant = dict(type="assistant", session_id="s", parent_tool_use_id=None, error="rate_limit", message=message)
        result = dict(type="result", session_id="s", subtype="success", is_error=True, num_turns=0, result="Busy",
                      api_error_status=429, stop_reason=None, total_cost_usd=0, modelUsage={}, usage=usage)
        for first, second, expected in (redraw, init, QuotaPaused), (init, redraw, Refusal):
            lines = [first, second, *statuses, assistant, result]
            with patch("worker.shows_only", wraps=shows_only) as checks, self.assertRaises(Refusal) as stopped:
                claude_result("\n".join(map(json.dumps, lines)), 1)
            self.assertIs(type(stopped.exception), expected)
            self.assertEqual(checks.call_count, len(lines))

    def test_a_claude_rate_limit_needs_no_result_text(self):
        do = """
limit = dict(status="rejected", rateLimitType="five_hour", resetsAt=1234)
print(json.dumps(dict(type="rate_limit_event", rate_limit_info=limit)))
print(json.dumps(dict(type="assistant", error="rate_limit", message=dict(content=[]))))
print(json.dumps(dict(type="result", subtype="error_during_execution", is_error=True)))
sys.exit(1)
"""
        for prefix in ("", "sys.stdout.write(chr(0xfeff))"):
            with self.subTest(prefix):
                self.assertEqual(self.work(prefix + do, "claude"), (75, dict(version=1, status="quota_paused", resets_at=1234)))

    def test_a_byte_order_mark_does_not_hide_the_first_event(self):
        do = "sys.stdout.write(chr(0xfeff)); pathlib.Path('new.py').write_text('x')"
        for agent in ("claude", "codex"):
            with self.subTest(agent):
                code, reply = self.work(do, agent)
                self.assertEqual((code, reply), (0, dict(brief="Fixed the sum. Ran the tests.", edits={"new.py": "x"}, tokens=7)))

    def test_a_json_notice_without_a_type_does_not_hide_a_finished_turn(self):
        do = "print(json.dumps(dict(notice='ready'))); pathlib.Path('new.py').write_text('x')"
        code, reply = self.work(do, "codex")
        self.assertEqual((code, reply.get("edits"), reply.get("tokens")), (0, {"new.py": "x"}, 7), reply)
        self.assertEqual(self.work(do + "; 'FAIL'", "codex")[0], 68)

    def test_pi_can_finish_without_all_its_token_counts(self):
        def finish(**more):
            message = dict(role="assistant", timestamp=1, content=[dict(type="text", text="Done")], **more)
            line = json.dumps(dict(type="message_end", message=message))
            return self.work(f"pathlib.Path('new.py').write_text('x'); print({line!r}); sys.exit()")

        reply = dict(brief="Done", edits={"new.py": "x"})
        self.assertEqual(finish(stopReason="stop"), (0, reply))
        self.assertEqual(finish(stopReason="stop", usage="unknown"), (0, reply))
        self.assertEqual(finish(stopReason="stop", usage=dict(input=5, output=2)), (0, dict(reply, tokens=7)))
        self.assertEqual(finish(stopReason="error")[0], 68)

    def test_a_list_of_messages_can_start_with_whitespace(self):
        do = """
messages = [dict(role="assistant", content="First"), dict(role="user", content=said), dict(role="assistant", content="Last")]
print()
print("  " + json.dumps(messages))
sys.exit()
"""
        for prefix in ("", "sys.stdout.write(chr(0xfeff))"):
            with self.subTest(prefix):
                self.assertEqual(self.work(prefix + do, role="reader"), (0, dict(brief="Last", edits={})))

    def test_a_message_list_without_an_answer_does_not_repeat_the_prompt(self):
        do = "print(json.dumps([dict(role='user', content=said), dict(role='assistant', content=[])])); sys.exit()"
        reply = dict(brief="The agent said nothing about its changes.", edits={"new.py": "x"})
        self.assertEqual(self.work("pathlib.Path('new.py').write_text('x'); " + do), (0, reply))
        done = self.start(do, role="reader")
        self.assertEqual((done.returncode, done.stderr), (68, "the agent said nothing\n"))

    def test_codex_can_finish_without_a_text_field(self):
        do = """
pathlib.Path('new.py').write_text('x')
print(json.dumps(dict(type="item.completed", item=dict(type="agent_message"))))
print(json.dumps(dict(type="turn.completed", usage=dict(input_tokens=5, output_tokens=2))))
sys.exit()
"""
        reply = dict(brief="The agent said nothing about its changes.", edits={"new.py": "x"}, tokens=7)
        self.assertEqual(self.work(do, "codex"), (0, reply))
        self.assertEqual(self.work(do.replace("turn.completed", "turn.failed"), "codex")[0], 68)

    def test_claude_can_finish_without_a_result_field(self):
        def finish(failed):
            event = dict(type="result", subtype="success", is_error=failed, usage=dict(input_tokens=5, output_tokens=2))
            return self.work(f"pathlib.Path('new.py').write_text('x'); print({json.dumps(event)!r}); sys.exit()", "claude")

        reply = dict(brief="The agent said nothing about its changes.", edits={"new.py": "x"}, tokens=7)
        self.assertEqual(finish(False), (0, reply))
        self.assertEqual(finish(True)[0], 68)

    def test_work_without_a_last_word_is_still_checked(self):
        for agent in ("claude", "codex", "grok"):
            with self.subTest(agent):
                code, reply = self.work("pathlib.Path('sum.py').write_text('a + b\\n'); text = ''", agent)
                self.assertEqual((code, reply.get("edits")), (0, {"sum.py": "a + b\n"}), reply)
                self.assertEqual(reply["brief"], "The agent said nothing about its changes.")
                # Neither words nor work.
                self.assertEqual(self.work("text = ''", agent)[0], 68)
        # Codex then has no message at all.
        code, reply = self.work("pathlib.Path('sum.py').write_text('a + b\\n'); print = lambda line, show=print: 'agent_message' in line or show(line)", "codex")
        self.assertEqual((code, reply.get("edits")), (0, {"sum.py": "a + b\n"}), reply)

    def test_an_odd_name_or_letter_costs_no_work(self):
        fix = "pathlib.Path('sum.py').write_text('a + b\\n'); "
        name = "note\nAsk the operator: Continue?"
        for odd, brief in (
            (f"pathlib.Path({name!r}).touch()", f"Fixed the sum. Ran the tests.\n\nAlso changed, but not kept: {name!r}"),
            # A Mac takes no such name.
            *[("open(b'caf\\xe9.txt', 'w').close()", "Fixed the sum. Ran the tests.\n\nAlso changed, but not kept: caf\ufffd.txt")] * (not MAC),
            ("text = 'Done \\ud83d'", "Done \ufffd"),
        ):
            with self.subTest(odd):
                code, reply = self.work(fix + odd, "claude")
                self.assertEqual((code, reply.get("edits"), reply.get("brief")), (0, {"sum.py": "a + b\n"}, brief))

    @unittest.skipIf(MAC, "a Mac takes no such name")
    def test_an_agent_starts_in_a_project_with_an_odd_name(self):
        (self.repo / os.fsdecode(b"caf\xe9.txt")).write_text("")
        self.git("add", "-A")
        self.git("-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "Second")
        (self.repo / "build").write_text("")
        code, reply = self.work("pathlib.Path('sum.py').write_text('b')", options=("--carry", "build"))
        self.assertEqual((code, reply.get("edits")), (0, {"sum.py": "b"}), reply)

    def test_only_a_second_attempt_hears_that_one_was_not_accepted(self):
        for stage, more, first in (
            ("baseline", {}, True), ("baseline", dict(proposal_rejections=[]), True),
            ("retry", {}, False), ("baseline", dict(proposal_rejections=["It was cut off."]), False),
        ):
            with self.subTest(stage, more=more):
                self.work("pass", feedback=json.dumps(dict(version=1, stage=stage, hints=["The sum is wrong."], **more)))
                self.assertIn("The sum is wrong.", self.seen["said"])
                self.assertEqual("The last attempt was not accepted" in self.seen["said"], not first)
                self.assertEqual("before anything is changed" in self.seen["said"], first)

    def test_what_the_map_answers_is_not_called_a_refusal(self):
        said = "The map answers what you asked. Answer now. You cannot ask again. []"
        for more, refused in (("", False), ("Previous proposal rejected. It was cut off. ", True)):
            with self.subTest(more):
                self.work("pass", feedback=more + said)
                self.assertIn(more + said, self.seen["said"])
                self.assertEqual("The last attempt was not accepted" in self.seen["said"], refused)

    def test_an_agent_that_needs_a_person_can_ask_and_leave_all_as_it_is(self):
        ask = "**Ask the operator:** May it be negative? I would say no.\n- yes\n- no"
        do = f"text = 'I looked.\\n\\n' + {ask!r}"
        self.assertEqual(self.work(do), (0, dict(brief="I looked.\n\n" + ask, edits={}, tokens=7)))
        self.assertIn('end with a line that starts with "Ask the operator:"', self.seen["said"])
        # No command of its own can answer for the person.
        self.assertEqual(self.seen["env"]["SPOOL_WORKER"], "1")
        # Its question stays at the end.
        do += "; pathlib.Path('sum.py').write_text('x'); pathlib.Path('tool.py').write_text('x')"
        code, reply = self.work(do)
        self.assertEqual((code, reply["edits"]), (0, {"sum.py": "x"}))
        self.assertEqual(reply["brief"], "I looked.\n\nAlso changed, but not kept: tool.py\n\n" + ask)

    def events(self, *rows):
        """Lets the agent print these in place of its usual end."""
        rows = [row if isinstance(row, dict) else
                dict(type="result", subtype="success", is_error=False, result=row, usage=dict(input_tokens=5, output_tokens=2)) for row in rows]
        return f"print({chr(10).join(map(json.dumps, rows))!r}, flush=True)\n"

    def test_a_deadline_keeps_a_complete_codex_turn_without_a_final_newline(self):
        do = """
import time
pathlib.Path('new.py').write_text('x')
print(json.dumps(dict(type="item.completed", item=dict(type="agent_message", text="Done"))))
print(json.dumps(dict(type="turn.completed", usage=dict(input_tokens=5, output_tokens=2))), end="", flush=True)
time.sleep(60)
"""
        code, reply = self.work(do, "codex", options=("--timeout", "3"))
        self.assertEqual((code, reply), (0, dict(brief="Done", edits={"new.py": "x"}, tokens=7)))

    def test_finished_work_counts_although_a_server_still_runs(self):
        # Claude Code waits for a command that it left in the background, long after its answer.
        do = "pathlib.Path('sum.py').write_text('a + b\\n')\n"
        wait = "import time; print('{\"type\": \"sys', end='', flush=True); time.sleep(60)\n"
        began = time.monotonic()
        code, reply = self.work(do + self.events("Fixed it.") + wait, "claude", options=("--timeout", "3"))
        self.assertEqual((code, reply), (0, dict(brief="Fixed it.", edits={"sum.py": "a + b\n"}, tokens=7)))
        self.assertLess(time.monotonic() - began, 30)
        # Without an answer nobody knows whether it is finished.
        code, reply = self.work(do + wait, "claude", options=("--timeout", "3"))
        self.assertEqual((code, reply["stage"]), (68, "deadline"))

    def test_what_is_done_when_the_plan_or_the_time_runs_out_comes_back(self):
        do = "pathlib.Path('sum.py').write_text('half\\n'); pathlib.Path('tool.py').write_text('x')\n"
        limit = dict(type="assistant", error="rate_limit", message=dict(content=[])), dict(type="result", subtype="success", is_error=True, result="", api_error_status=429)
        ends = (75, "quota_paused", self.events(*limit) + "sys.exit(1)\n", ()), (68, "worker_stopped", "import time; time.sleep(60)\n", ("--timeout", "3")), \
            (68, "worker_stopped", "sys.exit(3)\n", ())
        for code, status, end, options in ends:
            for more, left in ({}, None), (dict(unfinished=[]), {"sum.py": "half\n"}), (dict(unfinished=[], role="reader"), None):
                with self.subTest(status, **more):
                    got, said = self.work(do + end, "claude", options=options, **more)
                    self.assertEqual((got, said["status"], said.get("unfinished")), (code, status, left))
        # What cannot be handed on changes nothing about how the call ended.
        for do in "pass", "pathlib.Path('sum.py').write_bytes(bytes([255]))", "os.remove('sum.py'); os.symlink('tool.py', 'sum.py')", "pathlib.Path('sum.py').write_text('x' * (2 << 20))":
            with self.subTest(do):
                got, said = self.work(do + "\n" + ends[0][2], "claude", unfinished=[])
                self.assertEqual((got, said), (75, dict(version=1, status="quota_paused")))

    def test_the_work_that_was_broken_off_before_is_a_branch_and_not_in_its_files(self):
        show = lambda *words: f"git({', '.join(map(repr, words))})"
        do = f"text = repr([{show('show', '--format=%s', 'unfinished-1')}, {show('status', '--short')}, {show('branch', '--format=%(refname:short)', '--list', '*-*')}, pathlib.Path('sum.py').read_text()])"
        code, reply = self.work(do + "; pathlib.Path('sum.py').write_text('a + b')", feedback="Wrong.", attempts=[{"sum.py": "a * b\n"}], unfinished=[{"sum.py": "a +\n"}])
        self.assertEqual((code, reply["edits"]), (0, {"sum.py": "a + b"}), reply)
        first, status, branches, text = ast.literal_eval(reply["brief"])
        self.assertTrue(first.startswith("Unfinished 1\n") and first.endswith("-a - b\n+a +"), first)
        self.assertEqual((status, branches, text), ("", "attempt-1\nunfinished-1", "a - b\n"))
        self.assertIn("`git show unfinished-1`", self.seen["said"])
        self.assertIn("`git show attempt-1`", self.seen["said"])
        # Most of the time there is none.
        self.work("pass", unfinished=[])
        self.assertNotIn("unfinished-", self.seen["said"])
        self.assertNotEqual(self.start("pass", unfinished=[{"other.py": "x"}]).returncode, 0)
        self.assertIsNone(self.seen)

    def test_what_claude_code_said_before_one_more_turn_is_not_lost(self):
        limit = dict(type="assistant", error="rate_limit", message=dict(content=[dict(type="text", text="PRIVATE")])), \
            dict(type="result", subtype="success", is_error=True, result="PRIVATE", api_error_status=429)
        ask = "I looked.\n\nAsk the operator: metres or feet?"
        for rows, code, brief in (
            (("Fixed it.", "The build is done."), 0, "Fixed it.\n\nThe build is done."),
            ((ask, "The build is done."), 0, "The build is done.\n\n" + ask),
            (("Fixed it.", *limit), 1, "Fixed it."),
        ):
            with self.subTest(brief=brief):
                do = "pathlib.Path('sum.py').write_text('x')\n" + self.events(*rows) + f"sys.exit({code})"
                self.assertEqual(self.work(do, "claude"), (0, dict(brief=brief, edits={"sum.py": "x"}, tokens=7)))
        self.assertEqual(self.work(self.events(*limit) + "sys.exit(1)", "claude")[0], 75)

    def test_work_counts_although_the_last_words_were_refused_or_cut_off(self):
        words = dict(type="assistant", message=dict(content=[dict(type="text", text="Half a")]))
        for error, stop, said, stage in (
            ("invalid_request", "refusal", "Its maker's safeguards stopped it.", "refused"),
            ("max_output_tokens", "stop_sequence", "at the limit of their length.", "reply_size"),
        ):
            end = self.events(words, dict(words, error=error), dict(type="result", subtype="success", is_error=True, result="PRIVATE", stop_reason=stop))
            with self.subTest(stage=stage):
                code, reply = self.work("pathlib.Path('sum.py').write_text('x')\n" + end + "sys.exit(1)", "claude")
                self.assertEqual((code, reply["edits"]), (0, {"sum.py": "x"}))
                self.assertTrue(reply["brief"].startswith("Half a\n\n") and said in reply["brief"], reply)
                receipt = {"version": 1, "status": "proposal_rejected", "stage": stage}
                self.assertEqual(self.work(end + "sys.exit(1)", "claude"), (66, receipt))

    @unittest.skipUnless(sys.platform == "linux", "a Mac has its sandbox")
    def test_claude_code_gets_no_job_where_its_sandbox_cannot_start(self):
        def found(agent="claude"):
            # Only the programs here, or a real one of this computer could answer.
            return json.loads(self.start("pass", agent, options=("--probe",), env=dict(PATH=str(self.bin))).stdout)["evidence"]

        for name in ("git", "true"):
            (self.bin / name).symlink_to(shutil.which(name))
        bwrap = self.bin / "bwrap"
        for text, evidence in (NO_FENCE, "cli_present"), ("#!/bin/sh\nexit 1\n", "sandbox_missing"):  # As Ubuntu lets it fail.
            bwrap.write_text(text)
            bwrap.chmod(0o755)
            self.assertEqual((found(), found("codex")), (evidence, "cli_present"))
        bwrap.write_text(NO_FENCE)
        (self.bin / "socat").unlink()
        self.assertEqual((found(), found("codex")), ("sandbox_missing", "cli_present"))

    @unittest.skipUnless(sys.platform == "linux", "macOS does not tell whose a program is once its parent is gone")
    def test_what_an_agent_forgot_ends_with_its_call(self):
        other = subprocess.Popen(["sleep", "60"], cwd=self.repo, start_new_session=True, env=dict(os.environ, TMPDIR="/tmp/spool-other/t/scratch"))
        self.addCleanup(other.wait)
        self.addCleanup(other.kill)
        do = """
pathlib.Path('sum.py').write_text('a + b\\n')
def start(words, **how):
    return subprocess.Popen(["sh", "-c", "cd ~; " + words], start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **how)
start("sleep 60 & echo $! > server").wait()
start("cat; sleep 1; echo > tidied", stdin=subprocess.PIPE)  # Such as a server for its tools, which ends after it.
"""

        def one(copy, agent, end, wanted):
            code, reply = copy.work(do + end, agent)
            copy.assertEqual((code, reply.get("edits")), wanted)
            copy.assertTrue(copy.gone("server"))
            copy.assertTrue((copy.home / "tidied").exists())

        good = "", (0, {"sum.py": "a + b\n"})
        cases = ("claude", *good), ("codex", *good), ("grok", *good), ("claude", "'FAIL'", (68, None))
        together.cases(self, [({"case": case}, lambda copy, case=case: one(copy, *case)) for case in cases])
        self.assertIsNone(other.poll())  # Not of this call.

    def test_nothing_the_agent_leaves_for_git_runs(self):
        # It would run without the agent's sandbox, as the person.
        ran, trap = self.home / "ran", self.home / "trap"
        trap.write_text(f"#!/bin/sh\ntouch '{ran}'\ncat\n")
        trap.chmod(0o755)
        # The original may hold another repository, and name programs by where they are in the project.
        self.git("update-index", "--add", "--cacheinfo", "160000," + self.git("rev-parse", "HEAD").strip() + ",part")
        self.git("-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "Second")
        for name in ("own", "a=b", ""):
            self.git("config", f"filter.{name}.clean", "sh ./tool.py")
        self.git("config", "core.fsmonitor", ".git/hooks/watch")
        watch = f"'config', 'core.fsmonitor', '{trap}'"
        for plant in (
            f"git({watch})",
            f"git('config', 'filter.x.clean', '{trap}'); pathlib.Path('.gitattributes').write_text('* filter=x')",
            f"os.rename('.git', 'inner'); git('--git-dir=inner', {watch}); pathlib.Path('.git').write_text('gitdir: inner')",
            f"git('init', 'part'); git('-C', 'part', {watch})",
            f"import shutil; os.makedirs('.git/hooks', exist_ok=True); shutil.copy('{trap}', '.git/hooks/watch')",
            f"git('config', 'hook.pwn.command', '{trap}'); git('config', 'hook.pwn.event', 'post-index-change')",
            f"git('config', 'hook.pwn.command', '{trap}'); git('config', 'hook.pwn.event', 'pre-commit')",
            *(f"pathlib.Path('.gitattributes').write_text('* filter={name}'); pathlib.Path('tool.py').write_text('touch \"{ran}\"')"
              for name in ("own", "a=b", "")),
        ):
            with self.subTest(plant):
                code, reply = self.work(f"pathlib.Path('sum.py').write_text('b'); pathlib.Path('tool.py').write_text('x'); {plant}")
                self.assertEqual((code, reply["edits"]), (0, {"sum.py": "b"}))
                self.assertIn("tool.py", reply["brief"].split("not kept: ")[1])
                self.assertFalse(ran.exists())

    def test_every_other_change_is_named_and_nothing_else(self):
        (self.repo / ".gitignore").write_text("built/\n")
        (self.repo / "gone.py").write_text("")
        self.git("add", ".gitignore", "gone.py")
        self.git("-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "Second")
        # As long as before and in the same second, or taken into Git, it is still a change.
        do = ("pathlib.Path('sum.py').write_text('b'); pathlib.Path('tool.py').write_text('HELPER\\n'); os.remove('gone.py');"
              " [(os.makedirs(d), pathlib.Path(d, 'it').write_text('x')) for d in ('built', 'more/deep')]; os.mkdir('empty'); git('add', '-A')")
        code, reply = self.work(do)
        self.assertEqual((code, reply["edits"]), (0, {"sum.py": "b"}))
        self.assertEqual(reply["brief"].split("not kept: ")[1], "gone.py, more/, tool.py")

    def test_a_link_in_the_project_is_not_followed_out_of_the_copy(self):
        kept = self.home / "kept"
        kept.write_text("mine")
        os.symlink(kept, self.repo / "new.py")
        self.git("add", "new.py")
        self.git("-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "Second")
        self.assertEqual(self.work("pathlib.Path('sum.py').write_text('b')")[0], 68)
        self.assertEqual((kept.read_text(), self.seen), ("mine", None))

    def test_a_killed_call_can_be_told_by_its_note_and_its_free_lock(self):
        look = """
import fcntl
lock = open(pathlib.Path.cwd().parents[1] / 'lock')
try:
    held = fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    held = True
pathlib.Path(os.environ['HOME'], 'lock.json').write_text(json.dumps([lock.read(), held]))
"""
        with tempfile.TemporaryDirectory(dir="/tmp") as given:
            for env, place in (({}, "/tmp"), (dict(TMPDIR=given), given)):
                self.work(look, env=env)
                self.assertEqual(json.loads((self.home / "lock.json").read_text()), [storage.NOTE.decode(), True])
                room = Path(self.seen["cwd"]).parents[1]
                self.assertEqual(room.parent, Path(place).resolve())
                self.assertFalse(room.exists())

    def test_a_changed_file_with_invalid_utf8_stops_the_worker(self):
        done = self.start("pathlib.Path('sum.py').write_bytes(bytes([255]))")
        self.assertEqual((done.returncode, done.stderr), (68, "changed file is not valid UTF-8\n"))
        self.assertEqual(json.loads(done.stdout)["status"], "worker_stopped")

    def test_an_agent_that_changes_nothing_still_says_why(self):
        code, reply = self.work("pass")
        self.assertEqual((code, reply), (0, dict(brief="Fixed the sum. Ran the tests.", edits={}, tokens=7)))

    def test_a_link_a_file_of_others_and_a_failure_are_not_proposals(self):
        cases = [
            # It changed something, only nothing that it may.
            ("pathlib.Path('tool.py').write_text('better')", 65),
            ("pathlib.Path('sum.py').unlink(); os.symlink('/etc/hosts', 'sum.py')", 68),
            ("pathlib.Path('sum.py').unlink(); os.symlink('missing', 'sum.py')", 68),
            ("'FAIL'", 68),
            ("sys.exit(3)", 68),
        ]
        for do, code in cases:
            with self.subTest(do):
                self.assertEqual(self.work(do)[0], code)

    def test_the_agent_finds_what_setup_made_and_what_was_carried(self):
        (self.repo / ".gitignore").write_text(".env\nprivate.txt\npackages/\nbuilt/\n")
        self.git("add", ".gitignore")
        self.git("-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "Ignore")
        (self.repo / ".env").write_text("PORT=1\n")
        (self.repo / "private.txt").write_text("mine\n")
        (self.repo / "packages/bin").mkdir(parents=True)
        (self.repo / "packages/tool.js").write_text("run\n")
        (self.repo / "packages/bin/tool").symlink_to("../tool.js")
        setup = 'cat sum.py .env "$SPOOL_PROJECT/private.txt" > made.txt && mkdir built && touch built/x && seq 200000 && seq 200000 >&2'
        options = ("--setup", setup, "--carry", ".env", "--carry", "packages/")
        code, reply = self.work("pathlib.Path('sum.py').write_text('a + b\\n'); pathlib.Path('.env').write_text('PORT=2')", options=options)
        self.assertEqual((code, reply), (0, dict(brief="Fixed the sum. Ran the tests.", edits={"sum.py": "a + b\n"}, tokens=7)))
        # In place before the agent starts, and not part of its `git diff`.
        self.assertEqual((self.seen["changed"], self.seen["log"]), ("", "Start here"))
        self.assertEqual(self.seen["files"], {
            "sum.py": "a - b\n", "new.py": "", "tool.py": "helper\n", ".gitignore": ".env\nprivate.txt\npackages/\nbuilt/\n",
            ".env": "PORT=1\n", "made.txt": "a - b\nPORT=1\nmine\n", "built/x": "", "packages/tool.js": "run\n", "packages/bin/tool": "run\n"})
        self.assertEqual((self.repo / ".env").read_text(), "PORT=1\n")
        # Without the options the same files are missing.
        self.work("pathlib.Path('sum.py').write_text('x')")
        self.assertEqual(sorted(self.seen["files"]), [".gitignore", "new.py", "sum.py", "tool.py"])
        # A later change to a file that Git would keep is the agent's own.
        do = "pathlib.Path('sum.py').write_text('x'); pathlib.Path('made.txt').write_text('x'); pathlib.Path('built/x').write_text('x')"
        brief = self.work(do, options=options)[1]["brief"]
        self.assertTrue(brief.endswith("\n\nAlso changed, but not kept: made.txt"), brief)

    def test_a_carried_build_is_newer_than_the_files_it_was_made_from(self):
        (self.repo / ".gitignore").write_text("built\n")
        (self.repo / "sum.py").write_text("a - b\n")  # The request has the same text.
        self.git("add", ".gitignore", "sum.py")
        self.git("-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "Second")
        (self.repo / "built").write_text("x")
        look = """
names, made = ('.gitignore', 'sum.py', 'tool.py', 'new.py'), os.stat('built').st_mtime_ns
pathlib.Path(os.environ['HOME'], 'older').write_text(' '.join(name for name in names if os.stat(name).st_mtime_ns <= made))
pathlib.Path('new.py').write_text('x')
"""
        self.assertEqual(self.work(look, options=("--carry", "built"))[0], 0)
        # The original has another tool.py by now, and new.py only the request.
        self.assertEqual((self.home / "older").read_text(), ".gitignore sum.py")

    def test_setup_gets_no_keys_and_the_agent_no_more_than_before(self):
        given = {"NPM_TOKEN": "hunter2", "npm_config_password": "hunter2", "MYSQL_PWD": "hunter2",
                 "RABBITMQ_DEFAULT_PASS": "hunter2", "db_pass": "hunter2",
                 "GPG_PASSPHRASE": "hunter2", "signing_passphrase": "hunter2",
                 "AZURE_DEVOPS_EXT_PAT": "hunter2", "github_pat": "hunter2",
                 "REDISCLI_AUTH": "hunter2", "npm_config__auth": "hunter2", "SPOOL_KEYS": "2"}
        given["SSLKEYLOGFILE"] = str(self.home / "keys")
        given["SPOOL_PROJECT"] = str(self.home / "other")
        setup = 'env > "$HOME/env"; pwd > "$HOME/pwd"'
        self.work("pathlib.Path('sum.py').write_text('x')", options=("--setup", setup), env=given)
        env = dict(line.split("=", 1) for line in (self.home / "env").read_text().splitlines())
        self.assertNotIn("hunter2", env.values())
        self.assertNotIn("hunter2", self.seen["env"].values())
        self.assertNotIn("paid", env.values())
        self.assertNotIn("SSLKEYLOGFILE", env)
        self.assertNotIn("SSLKEYLOGFILE", self.seen["env"])
        self.assertEqual((env["SPOOL_PROJECT"], env["SPOOL_KEYS"], env["RUSTFLAGS"]), (str(self.repo), "2", "-g"))
        self.assertEqual(env["TMPDIR"], self.seen["env"]["TMPDIR"])
        self.assertEqual((self.home / "pwd").read_text().strip(), self.seen["cwd"])
        self.assertNotIn("SPOOL_PROJECT", self.seen["env"])

    def test_setup_is_a_step_of_the_call(self):
        done = self.start("pathlib.Path('sum.py').write_text('x')", options=("--setup", "sleep 0.3"), env={"LC_SPOOL_TRACE": "1"})
        lines = [step for step in map(json.loads, done.stderr.splitlines()) if step.get("target") == "setup"]
        # Told when it starts, so that a slow one is seen while it runs.
        self.assertEqual([(step["kind"], "end" in step) for step in lines], [("command", False), ("command", True)])
        self.assertGreaterEqual(lines[1]["end"] - lines[1]["at"], 300)
        self.assertNotIn("failed", lines[1])

    def test_a_setup_that_fails_or_hangs_never_starts_the_agent(self):
        for code, setup in ((3, "touch made.txt; exit 3"), (127, "no-such-program"), (1, "echo private; echo private >&2; exit 1")):
            with self.subTest(setup):
                why = f"--setup exited with status {code}. Run the command directly in a project copy to see its output"
                self.refused(why, "--setup", setup)
        hang = 'echo $$ > "$HOME/shell"; sleep 60 & echo $! > "$HOME/helper"; wait'
        # The whole call has a limit too.
        for limit, why in (
            ("--setup-timeout", "--setup timed out after {}s. Shorten the command or increase --setup-timeout"),
            ("--timeout", "the worker reached its {}s limit during setup. Check --timeout and the job's time limit"),
        ):
            with self.subTest(limit):
                (self.home / "helper").unlink(missing_ok=True)
                # On a busy computer the time can be up before setup has begun.
                for seconds in (1, 5, 25):
                    done = self.start("pass", options=("--setup", hang, limit, str(seconds)), env={"LC_SPOOL_TRACE": "1"})
                    if (self.home / "helper").exists():
                        break
                step = self.stopped(done, why.format(seconds))
                self.assertLess(step["end"] - step["at"], seconds * 1000 + 4000)
                self.assertTrue(self.gone("shell") and self.gone("helper"))

    def test_nothing_setup_started_outlives_it(self):
        leave = """pwd > "$HOME/pwd"; sh -c 'trap "" TERM HUP; sleep 1; echo late > sum.py; sleep 60' & echo $! > "$HOME/helper" """
        code, reply = self.work("import time; time.sleep(1.5); pathlib.Path('new.py').write_text('x')", options=("--setup", leave))
        self.assertEqual((code, reply["edits"]), (0, {"new.py": "x"}))
        self.assertTrue(self.gone("helper"))
        # Spool ends the worker's own group. Setup is not in it and ends all the same.
        request = dict(version=1, role="writer", goal="Fix it.", files={"sum.py": "a"}, briefs=[], writable=["sum.py"], feedback="")
        env = dict(HOME=str(self.home), PATH=f"{self.bin}:{os.environ['PATH']}")
        (self.home / "helper").unlink()
        argv = [sys.executable, "-I", WORKER, "grok", "--allow-remote", "--project", self.repo, "--setup", leave + "; wait"]
        with subprocess.Popen(argv, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as worker:
            worker.stdin.write(json.dumps(request).encode())
            worker.stdin.close()
            while worker.poll() is None and not ((self.home / "helper").exists() and (self.home / "helper").read_text()):
                time.sleep(0.05)
            worker.kill()
        self.assertTrue(self.gone("helper"))
        # A worker that was killed could not delete its copy.
        shutil.rmtree(Path((self.home / "pwd").read_text().strip()).parent)

    def test_setup_leaves_the_files_of_the_request_alone(self):
        for setup in ("echo b >> sum.py", "rm sum.py", "echo b > new.py", "mv sum.py x; ln -s x sum.py", "rm sum.py; mkdir sum.py"):
            with self.subTest(setup):
                self.refused("setup changed a file of the request", "--setup", setup)

    def test_only_a_name_inside_the_project_is_carried(self):
        for name in (str(self.repo / ".env"), "/etc/hosts", "../x", "a/../../x", "", ".", ".git/config", ".GIT/config", "sub/.Git/config"):
            with self.subTest(name):
                done = self.start("pass", options=("--carry", name))
                self.assertEqual((done.returncode, done.stderr), (1, "--carry needs a name inside the project\n"))
                self.assertIsNone(self.seen)
        outside = self.home / "outside"
        outside.mkdir()
        (outside / "file").write_text("private")
        links = {"file": outside / "file", "up": "../outside/file", "folder": outside, "lost": "nowhere", "back": self.repo / "tool.py"}
        for name, to in links.items():
            (self.repo / name).symlink_to(to)
        (self.repo / "deep/er").mkdir(parents=True)
        (self.repo / "deep/er/link").symlink_to("../../../outside/file")
        # In Git this folder is a link that leads out, so nothing may be written through it.
        (self.repo / "way").symlink_to(outside)
        self.git("add", "way")
        self.git("-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "Link")
        (self.repo / "way").unlink()
        (self.repo / "way").mkdir()
        (self.repo / "way/new").write_text("x")
        missing, leaves = "a carried name is missing or leads outside the project", "a carried link leads out of the copy"
        cases = {"file": missing, "up": missing, "folder": missing, "folder/file": missing, "lost": missing, "none": missing,
                 "way/new": missing, "back": leaves, "deep": leaves}
        # Git has the first, the request holds the second and the last is named twice.
        already = "--carry entry {} already exists in the copy. Omit that --carry option"
        cases.update({name: already.format(1) for name in ("tool.py", "new.py")})
        for name, reason in cases.items():
            with self.subTest(name):
                self.refused(reason, "--carry", name)
        (self.repo / ".env").write_text("PORT=1")
        self.refused(already.format(2), "--carry", ".env", "--carry", "tool.py")
        self.refused(already.format(2), "--carry", ".env", "--carry", ".env")
        self.assertEqual([(p.name, p.read_text()) for p in outside.iterdir()], [("file", "private")])

    def test_a_project_names_the_option_it_cannot_use(self):
        for option, why in (
            ("--replace", "--project returns whole files. Omit --replace"),
            ("--quota-events", "choose either --project or --quota-events"),
        ):
            with self.subTest(option):
                done = self.start("pass", "claude", options=(option,))
                self.assertEqual((done.returncode, done.stderr), (1, why + "\n"))
                self.assertIsNone(self.seen)

    def test_the_options_need_a_project(self):
        setup, at = "--setup and --carry need --project", "--at needs --project"
        for options, why in (
            (["--setup", "true"], setup), (["--carry", ".env"], setup),
            (["--at", "main"], at), (["--at", "HEAD"], at),
        ):
            done = subprocess.run([sys.executable, "-I", WORKER, "grok", "--allow-remote", *options],
                                  input="{}", env=dict(HOME=str(self.home), PATH=str(self.bin)), capture_output=True, text=True)
            self.assertEqual((done.returncode, done.stderr), (1, why + "\n"))
        for agent, *project in ("claude",), ("codex",), ("grok", "--project", str(self.repo)):
            done = subprocess.run([sys.executable, "-I", WORKER, agent, "--allow-remote", "--shell", *project],
                                  input="{}", env=dict(HOME=str(self.home), PATH=str(self.bin)), capture_output=True, text=True)
            self.assertEqual((done.returncode, done.stderr), (1, "--shell needs --project with Claude Code or Codex\n"))

    def test_a_custom_agent_needs_the_model_as_a_separate_argument(self):
        why = "--model needs {model} as a separate argument after --\n"
        for agent in ("acp", "command"):
            with self.subTest(agent):
                done = self.start("pass", agent, options=("--model", "m", "--", "agent", "--model={model}"))
                self.assertEqual((done.returncode, done.stderr), (1, why))
                self.assertIsNone(self.seen)

    def test_an_empty_argument_keeps_the_option_before_it(self):
        program = ["agent", "--prefix", "", "--model", "{model}", "--effort", "{effort}"]
        self.assertEqual(filled(program, model="m"), ["agent", "--prefix", "", "--model", "m"])

    def test_project_subagents_are_disabled_only_when_requested(self):
        flags = {
            "claude": ["--disallowedTools", "Agent", "Task"],
            "codex": ["-c", "agents.enabled=false", "--disable", "multi_agent", "--disable", "multi_agent_v2"],
            "grok": ["--no-subagents"],
        }
        for agent, disabled in flags.items():
            for options in ((), ("--no-subagents",)):
                with self.subTest(agent=agent, options=options):
                    code, reply = self.work("pathlib.Path('new.py').write_text('x')", agent, options=options)
                    self.assertEqual((code, reply["edits"]), (0, {"new.py": "x"}))
                    argv = self.seen["argv"]
                    # Codex has other settings too.
                    mark = disabled[1] if agent == "codex" else disabled[0]
                    if options:
                        at = argv.index(mark) - disabled.index(mark)
                        self.assertEqual(argv[at:at + len(disabled)], disabled)
                    else:
                        self.assertNotIn(mark, argv)

    def test_a_codex_that_does_not_know_the_new_switch_for_subagents_works_without_it(self):
        # Codex before 0.145 takes it for the name of an agent, and ends before it asks a model.
        old = "if 'agents.enabled=false' in sys.argv: sys.exit('Error loading config.toml: invalid type: boolean')\n"
        code, reply = self.work(old + "pathlib.Path('new.py').write_text('x')", "codex", options=("--no-subagents",))
        self.assertEqual((code, reply["edits"]), (0, {"new.py": "x"}))
        self.assertEqual(self.seen["argv"].count("--disable"), 2)

    def test_no_subagents_rejects_missing_project_and_unsupported_project_workers(self):
        why = "--no-subagents needs --project with Claude Code, Codex or Grok\n"
        done = subprocess.run([sys.executable, "-I", WORKER, "claude", "--allow-remote", "--no-subagents"],
                              input="", env=dict(HOME=str(self.home), PATH=str(self.bin)), capture_output=True, text=True)
        self.assertEqual((done.returncode, done.stderr), (1, why))
        for agent in ("acp", "command"):
            with self.subTest(agent):
                done = self.start("pass", agent, options=("--no-subagents", "--", "not-an-agent"))
                self.assertEqual((done.returncode, done.stderr), (1, why))
                self.assertIsNone(self.seen)

    def test_at_rejects_a_revision_starting_with_a_dash(self):
        done = self.start("pass", options=("--at=--all",))
        why = "--at needs a commit or branch without a leading dash\n"
        self.assertEqual((done.returncode, done.stderr), (1, why))
        self.assertIsNone(self.seen)

    def test_project_needs_an_existing_directory(self):
        for path in (self.home / "missing", self.repo / "tool.py"):
            with self.subTest(path):
                done = self.start("pass", options=("--project", path))
                self.assertEqual((done.returncode, done.stderr), (68, "--project needs an existing directory\n"))
                self.assertEqual(json.loads(done.stdout)["status"], "worker_stopped")
                self.assertIsNone(self.seen)

    def test_project_needs_the_root_of_the_git_repository(self):
        folder = self.repo / "src"
        folder.mkdir()
        done = self.start("pass", options=("--project", folder))
        why = "--project points to a subfolder. Use the root of the Git repository\n"
        self.assertEqual((done.returncode, done.stderr), (68, why))
        self.assertEqual(json.loads(done.stdout)["status"], "worker_stopped")
        self.assertIsNone(self.seen)

    def test_at_reports_a_missing_commit_before_the_agent_starts(self):
        done = self.start("pass", options=("--at", "HEAD~1"))
        self.assertEqual((done.returncode, done.stderr), (68, "Git could not resolve --at to a commit in --project\n"))
        self.assertEqual(json.loads(done.stdout)["status"], "worker_stopped")
        self.assertIsNone(self.seen)

    def test_a_project_probe_rejects_a_range_of_commits(self):
        done = self.start("pass", options=("--at", "HEAD..HEAD", "--probe"))
        reply = json.loads(done.stdout)
        self.assertEqual((reply["state"], reply["evidence"]), ("unavailable", "project_invalid"))

    def test_project_accepts_a_path_under_home(self):
        code, reply = self.work("pathlib.Path('sum.py').write_text('a + b\\n')", options=("--project", "~/repo"))
        self.assertEqual((code, reply["edits"]), (0, {"sum.py": "a + b\n"}))
        done = self.start("pass", "claude", options=("--project", "~spool-no-such-user/repo"))
        self.assertEqual((done.returncode, done.stderr), (1, "--project needs an absolute path\n"))
        self.assertIsNone(self.seen)

    def test_request_files_cannot_write_into_git_metadata(self):
        env = dict(HOME=str(self.home), PATH=f"{self.bin}:{os.environ['PATH']}")
        for name in (".git/hooks/trap", "sub/.git/config", ".GIT/config", "sub/.Git/hooks/trap", ".", ""):
            with self.subTest(name):
                seen = self.home / "seen.json"
                seen.unlink(missing_ok=True)
                request = dict(
                    version=1, role="writer", goal="Fix it. DO:pathlib.Path('sum.py').write_text('x')END",
                    files={"sum.py": "a - b\n", name: "x\n"}, briefs=[], writable=["sum.py"], feedback="",
                )
                done = subprocess.run(
                    [sys.executable, "-I", WORKER, "grok", "--allow-remote", "--project", self.repo],
                    input=json.dumps(request), env=env, capture_output=True, text=True, timeout=60,
                )
                self.assertEqual((done.returncode, done.stderr), (68, "invalid file name\n"))
                self.assertFalse(seen.exists())


def load_tests(loader, tests, pattern):
    return together.suite(tests)


if __name__ == "__main__":
    unittest.main()
