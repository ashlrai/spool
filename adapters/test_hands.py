"""An agent works in a copy with its own tools. Only a proposal comes out."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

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
            changed=git("status", "--short"), log=git("log", "--format=%s", "-1"), tool=pathlib.Path("tool.py").read_text())
pathlib.Path(os.environ["HOME"], "seen.json").write_text(json.dumps(seen))
exec(said.split("DO:", 1)[1].split("END", 1)[0])
text = "Fixed the sum. Ran the tests."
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
        for name in ("claude", "codex", "grok"):
            (self.bin / name).write_text(AGENT.replace("PYTHON", sys.executable))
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

    def work(self, do, agent="grok", role="writer", **more):
        request = dict(version=1, role=role, goal=f"Fix it. DO:{do}END", files={"sum.py": "a - b\n", "new.py": ""},
                       briefs=[], writable=["sum.py", "new.py"], feedback="", **more)
        env = dict(HOME=str(self.home), PATH=f"{self.bin}:{os.environ['PATH']}", XAI_API_KEY="paid", RUSTFLAGS="-g")
        done = subprocess.run(
            [sys.executable, "-I", WORKER, agent, "--allow-remote", "--stop-events", "--project", self.repo],
            input=json.dumps(request), env=env, capture_output=True, text=True, timeout=60)
        seen = self.home / "seen.json"
        self.seen = json.loads(seen.read_text()) if seen.exists() else None
        return done.returncode, json.loads(done.stdout)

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
                self.assertNotIn("a - b", " ".join(self.seen["argv"]))
                self.assertFalse(Path(self.seen["cwd"]).exists())
        self.assertEqual((self.repo / "sum.py").read_text(), "old\n")
        self.assertEqual(self.git("log", "--format=%s").split(), ["First"])

    def test_every_agent_stays_in_its_sandbox_without_connectors(self):
        wanted = {
            "grok": ["--sandbox workspace", "--deny MCPTool(*)"],
            "claude": ['"enabled": true', '"allowUnsandboxedCommands": false', "--strict-mcp-config"],
            "codex": ["--sandbox workspace-write", "mcp_servers={}", 'forced_login_method="chatgpt"'],
        }
        for agent, parts in wanted.items():
            self.work("pathlib.Path('new.py').write_text('x')", agent)
            for part in parts:
                self.assertIn(part, " ".join(self.seen["argv"]))

    def test_a_reader_reports_and_changes_nothing(self):
        code, reply = self.work("pathlib.Path('sum.py').write_text('mine')", role="reader")
        self.assertEqual((code, reply["edits"], reply["brief"]), (0, {}, "Fixed the sum. Ran the tests."))
        self.assertIn("Change nothing", self.seen["said"])

    def test_nothing_the_agent_leaves_for_git_runs(self):
        # It would run without the agent's sandbox, as the person.
        ran, trap = self.home / "ran", self.home / "trap"
        trap.write_text(f"#!/bin/sh\ntouch '{ran}'\ncat\n")
        trap.chmod(0o755)
        # The original may hold another repository, and name programs by where they are in the project.
        self.git("update-index", "--add", "--cacheinfo", "160000," + self.git("rev-parse", "HEAD").strip() + ",part")
        self.git("-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "Second")
        self.git("config", "filter.own.clean", "sh ./tool.py")
        self.git("config", "core.fsmonitor", ".git/hooks/watch")
        watch = f"'config', 'core.fsmonitor', '{trap}'"
        for plant in (
            f"git({watch})",
            f"git('config', 'filter.x.clean', '{trap}'); pathlib.Path('.gitattributes').write_text('* filter=x')",
            f"os.rename('.git', 'inner'); git('--git-dir=inner', {watch}); pathlib.Path('.git').write_text('gitdir: inner')",
            f"git('init', 'part'); git('-C', 'part', {watch})",
            f"import shutil; os.makedirs('.git/hooks', exist_ok=True); shutil.copy('{trap}', '.git/hooks/watch')",
            f"pathlib.Path('.gitattributes').write_text('* filter=own'); pathlib.Path('tool.py').write_text('touch \"{ran}\"')",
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

    def test_no_change_a_link_and_a_failure_are_not_proposals(self):
        cases = [
            ("pass", 65),
            ("pathlib.Path('sum.py').unlink(); os.symlink('/etc/hosts', 'sum.py')", 68),
            ("'FAIL'", 68),
            ("sys.exit(3)", 68),
        ]
        for do, code in cases:
            with self.subTest(do):
                self.assertEqual(self.work(do)[0], code)


if __name__ == "__main__":
    unittest.main()
