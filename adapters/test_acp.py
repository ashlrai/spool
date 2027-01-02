"""Any agent works in a copy inside Spool's own fence: one that speaks the Agent
Client Protocol, and one that only takes a task."""
import contextlib
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import time
import unittest

from test_fence import MAC, NO_FENCE, fence_starts
import together

WORKER = Path(__file__).with_name("worker.py")
FENCE = fence_starts()

# Speaks the protocol and does what the test's goal says. Its first word can ask
# for trouble before there is a goal.
AGENT = """#!PYTHON
import json, os, pathlib, socket, subprocess, sys, time

home = pathlib.Path(os.environ["HOME"])
trouble = sys.argv[1] if len(sys.argv) > 1 else ""
heard, seen = [], dict(cwd=os.getcwd(), env=dict(os.environ))

def say(**message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)

def hear():
    line = sys.stdin.readline()
    if not line:
        sys.exit()
    heard.append(json.loads(line))
    return heard[-1]

def update(what, **more):
    say(method="session/update", params=dict(sessionId="s", update=dict(sessionUpdate=what, **more)))

def talk(text, kind="agent_message_chunk"):
    update(kind, content=dict(type="text", text=text))

def ask(method, **params):
    say(id="question", method=method, params=dict(sessionId="s", **params))
    return hear()

def permission(ways=("allow_always", "allow_once", "reject_once"), **call):
    options = [dict(optionId="option " + way, name=way, kind=way) for way in ways] + [dict(optionId="a later way", name="x", kind=ways[-1])]
    outcome = ask("session/request_permission", toolCall=dict(toolCallId="asked", **call), options=options)["result"]["outcome"]
    return outcome.get("optionId", outcome["outcome"])

def attempt(path):
    try:
        return bool(pathlib.Path(path).write_text("x"))
    except OSError:
        return False

def leave():
    "Starts a server that shares neither its group, its parent nor its output."
    server = socket.create_server(("127.0.0.1", 0))
    (home / ".agent/port").write_text(str(server.getsockname()[1]))
    if not os.fork():
        os.setsid()
        os.close(1)
        time.sleep(60)
        os._exit(0)
    server.close()

(home / ".agent/started").write_text("")
number = hear()["id"]
say(id=number, result=dict(protocolVersion=2 if trouble == "newer" else 1, agentCapabilities={}, authMethods=[dict(id="login", name="Log in")]))
number = hear()["id"]
if trouble == "signed out":
    leave()
    say(id=number, error=dict(code=-32000, message="Authentication required PRIVATE"))
say(id=number, result=dict(sessionId="s"))
turn = hear()
exec(turn["params"]["prompt"][0]["text"].split("DO:", 1)[1].split("END", 1)[0])
talk("Fixed ")
talk("the sum.")
(home / ".agent/seen.json").write_text(json.dumps(dict(seen, heard=heard)))
say(id=turn["id"], result=dict(stopReason="end_turn"))
sys.stdin.read()
(home / ".agent/saved").write_text("")  # As an agent does with a renewed sign-in.
"""
# Takes the task as its last word or from its input, and prints an answer.
COMMAND = """#!PYTHON
import json, os, pathlib, sys
task = sys.argv[-1] if len(sys.argv) > 2 else sys.stdin.read()
pathlib.Path(os.environ["HOME"], ".agent/seen.json").write_text(json.dumps(dict(argv=sys.argv[1:], task=task, rest=sys.stdin.read())))
exec(task.split("DO:", 1)[1].split("END", 1)[0])
print("Reading." * 1000 + "Fixed the sum.")
"""
BASE = dict(version=1, role="writer", files={"sum.py": "a - b\n", "new.py": ""}, briefs=[], writable=["sum.py", "new.py"], feedback="")
FIX = 'pathlib.Path("sum.py").write_text("a + b\\n")\n'


@unittest.skipIf(os.name == "nt" or MAC and not FENCE, "needs macOS or Linux, and no fence starts inside another")
class Desk(unittest.TestCase):
    """A home, a project and two agents, for the tests here and in test_agents.py."""

    def setUp(self):
        room = tempfile.TemporaryDirectory(dir="/var/tmp")  # Bubblewrap gives a program a /tmp of its own.
        self.addCleanup(room.cleanup)
        self.home = Path(room.name).resolve()
        self.kept, self.repo = self.home / ".agent", self.home / "repo"
        self.kept.mkdir()
        self.repo.mkdir()
        self.program("agent", AGENT)
        self.program("takes-a-task", COMMAND)
        # The fence takes no bwrap that an agent could have written.
        self.path = os.environ["PATH"]
        if not FENCE:
            (self.home / "fence").mkdir()
            (self.home / "fence/bwrap").write_text(NO_FENCE)
            (self.home / "fence/bwrap").chmod(0o755)
            self.path = f"{self.home / 'fence'}:{self.path}"
        for args in ("init", "-q"), ("add", "-A"), ("-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-qm", "First"):
            (self.repo / "sum.py").write_text("old\n")
            (self.repo / "tool.py").write_text("helper\n")
            subprocess.run(["git", *args], cwd=self.repo, check=True, capture_output=True)

    def program(self, name, text):
        (self.kept / name).write_text(text.replace("PYTHON", sys.executable))
        (self.kept / name).chmod(0o755)

    def worker(self, *words, do="", program=("agent",), provider="acp", keep=".agent", apps=None, **request):
        env = dict(HOME=str(self.home), PATH=f"{self.kept}:{self.path}", LC_SPOOL_TRACE="1", RUSTFLAGS="-g",
                   XAI_API_KEY="paid", GH_TOKEN="paid", DB_PASSWORD="paid", CLIENT_SECRET="paid",
                   **({"SPOOL_APPS": json.dumps(apps)} if apps else {}))
        return subprocess.run(
            [sys.executable, "-I", WORKER, provider, "--allow-remote", "--project", self.repo, "--keep", keep, *words, "--", *program],
            input=json.dumps({**BASE, "goal": f"Fix it. DO:{do}\nEND", **request}), env=env, capture_output=True, text=True,
            timeout=150, start_new_session=True)

    def work(self, do, words=(), **more):
        done = self.worker(*words, do=do, **more)
        rows = [json.loads(line) for line in done.stderr.splitlines() if line.startswith("{")]
        self.steps, self.used = [row for row in rows if "n" in row], [row["used"] for row in rows if "used" in row]
        seen = self.kept / "seen.json"
        self.seen = json.loads(seen.read_text()) if seen.exists() else None
        return done.returncode, json.loads(done.stdout)


class AnyAgentTests(Desk):
    def test_from_the_request_to_a_proposal(self):
        code, reply = self.work(FIX + """
pathlib.Path("tool.py").write_text("x")
talk("First I look around.")
update("tool_call", toolCallId="1", title="Look", status="completed")
update("something_new", more=1)
""")
        brief = "Fixed the sum.\n\nAlso changed, but not kept: tool.py"
        self.assertEqual((code, reply), (0, {"brief": brief, "edits": {"sum.py": "a + b\n"}}))
        start, session, turn = self.seen["heard"][:3]
        self.assertEqual(start["params"]["protocolVersion"], 1)
        self.assertEqual(start["params"]["clientCapabilities"], {
            "fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False, "session": {"tokenUsage": {}}})
        # The agent works in the copy, and Spool gives it no connectors.
        self.assertEqual(session["params"], {"cwd": self.seen["cwd"], "mcpServers": []})
        self.assertIn("- sum.py", turn["params"]["prompt"][0]["text"])
        self.assertFalse(Path(self.seen["cwd"]).exists())
        self.assertEqual((self.repo / "sum.py").read_text(), "old\n")
        self.assertEqual(self.seen["env"]["RUSTFLAGS"], "-g")
        self.assertNotIn("paid", self.seen["env"].values())
        self.assertEqual("USER" in self.seen["env"], MAC)  # The keychain there needs it.
        self.assertTrue((self.kept / "saved").exists())

    def test_a_cache_that_was_emptied_is_made_again_and_settings_are_not(self):
        code, reply = self.work(FIX, words=("--keep", "~/.cache/agent/more"))
        self.assertEqual((code, reply["edits"]), (0, {"sum.py": "a + b\n"}))
        self.assertTrue((self.home / ".cache/agent/more").is_dir())
        done = self.worker("--keep", "~/.config/agent", do=FIX)
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("~/.config/agent is not there", done.stdout + done.stderr)
        self.assertFalse((self.home / ".config").exists())

    def test_a_reader_reports_and_the_last_words_count(self):
        code, reply = self.work(FIX + """
def talk(text):
    pass
update("agent_message_chunk", content=dict(type="text", text="It adds."))
update("tool_call", toolCallId="1", title="Tidy up", status="completed")
""", role="reader")
        self.assertEqual((code, reply), (0, {"brief": "It adds.", "edits": {}}))

    @unittest.skipUnless(FENCE, "needs a fence")
    def test_it_writes_only_in_the_copy_and_the_kept_folders(self):
        self.assertEqual(self.work(FIX + f"""
seen["wrote"] = [name for name, path in dict(
    copy="new.py", scratch=os.environ["TMPDIR"] + "/x", kept=home / ".agent/x", home=home / "x", original={str(self.repo / "sum.py")!r},
).items() if attempt(path)]
""")[0], 0)
        self.assertEqual(self.seen["wrote"], ["copy", "scratch", "kept"])
        self.assertEqual((self.repo / "sum.py").read_text(), "old\n")
        self.assertEqual(sorted(path.name for path in self.home.iterdir()), [".agent", "repo"])

    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN to ask the real program")
    def test_it_asks_for_an_app_through_its_own_scratch_folder(self):
        pool, shared = self.home / "pool.json", self.home / "shared"
        pool.write_text(json.dumps(dict(
            version=1, default="a", groups=dict(g=dict(slots=1, limit=9, billing="local")), actions=dict(a=dict(writer="w")),
            resources=dict(w=dict(group="g", command=["x"], units=1, context_bytes=8192, apps=["build/Demo.app"])))))
        apps = [os.path.realpath(os.environ["SPOOL_BIN"]), "--pool", str(pool), "hands", "--shared", str(shared), "--worker", "w"]
        for provider, program in ("acp", ("agent",)), ("command", ("takes-a-task",)):
            with self.subTest(provider):
                code, reply = self.work("""
import subprocess
said = [subprocess.run([os.environ["TMPDIR"] + "/apps", *words], capture_output=True, text=True) for words in (["see", "Mail"], ["stop"])]
pathlib.Path("new.py").write_text("".join(one.stderr for one in said))
""", provider=provider, program=program, apps=apps)
                self.assertEqual(code, 0)
                self.assertIn('"Mail" is not one of your apps: Demo', reply["edits"]["new.py"])
                self.assertIn("An agent can only see", reply["edits"]["new.py"])
        # It was written down outside the fence, and nothing was stopped.
        self.assertEqual((self.home / ".spool/hands.jsonl").read_text().count('"failed"'), 2)
        self.assertFalse((shared / "hands.stop").exists())

    def test_it_allows_once_what_stays_in_the_copy(self):
        self.assertEqual(self.work(FIX + """
here = os.getcwd()
os.symlink(home, "link")
at = lambda path: [dict(path=path)]
update("tool_call", toolCallId="asked", title="Known from before", kind="edit", locations=at("sum.py"))
seen["answers"] = [
    permission(),
    permission(kind="edit", locations=at(here + "/sum.py")),
    permission(kind="edit", locations=at(here + "/link/x")),
    permission(kind="edit", locations=at(here + "/sum.py"), content=[dict(type="diff", path=str(home / "x"), newText="")]),
    permission(kind="execute", locations=[], content=[]),
    permission(kind="other", rawInput=dict(channel="general")),
    permission(kind="read", ways=["allow_always"]),
]
seen["method"] = ask("fs/read_text_file", path=here + "/sum.py")["error"]["code"]
""")[0], 0)
        yes, no = "option allow_once", "option reject_once"
        self.assertEqual(self.seen["answers"], [yes, yes, no, no, yes, no, "cancelled"])
        self.assertEqual(self.seen["method"], -32601)

    def test_its_work_becomes_steps_without_what_it_says(self):
        self.assertEqual(self.work(FIX + """
time.sleep(0.2)
talk("PRIVATE", "agent_thought_chunk")
time.sleep(0.4)
talk("PRIVATE")
time.sleep(0.4)
update("tool_call", toolCallId="1", title="Read PRIVATE", kind="read", locations=[dict(path=os.getcwd() + "/sum.py", line=1)])
update("tool_call_update", toolCallId="1", status="completed", rawOutput="PRIVATE")
update("tool_call", toolCallId="2", title="PRIVATE", status="pending", rawInput={})
update("tool_call_update", toolCallId="2", kind="execute", rawInput=dict(command="cargo test --token PRIVATE"))
update("tool_call_update", toolCallId="2", status="in_progress", kind=None)
update("tool_call_update", toolCallId="2", status="failed")
update("tool_call_update", toolCallId="2", title="Late")
update("tool_call", toolCallId="3", title="`git push PRIVATE`", kind="execute", status="completed")
update("tool_call", toolCallId="4", title="PRIVATE", kind="move", locations=[dict(path="/etc/PRIVATE/name")], rawInput=dict(old=["PRIVATE"]), status="completed")
update("tool_call", toolCallId="5", title="PRIVATE", name="web_search", kind="other", rawInput=dict(query="PRIVATE"), status="completed")
update("tool_call", toolCallId="6", title="PRIVATE", kind="think", rawInput="PRIVATE", status="completed")
""")[0], 0)
        self.assertNotIn("PRIVATE", json.dumps(self.steps))
        last = {step["n"]: step for step in self.steps}
        found = [(step["kind"], step.get("target"), step.get("failed", False)) for _, step in sorted(last.items()) if step["kind"] != "waiting"]
        self.assertEqual(found[:8], [  # The last words can be too quick to be a step.
            ("thinking", None, False), ("replying", None, False), ("reading", "sum.py", False), ("testing", "cargo test", True),
            ("command", "git push", False), ("editing", "name", False), ("searching", "web_search", False), ("command", "think", False)])
        self.assertTrue(all("end" in step for step in last.values()))
        self.assertLess(last[2]["at"] - last[1]["end"], 200)  # It waited until the first thought.

    def test_it_tells_what_each_of_its_answers_used(self):
        first = dict(totalTokens=21000, inputTokens=18000, outputTokens=3000, cachedReadTokens=12000, thoughtTokens=500)
        answers = f"""
update("token_usage", model="model-1", usage={first})
update("token_usage", model="model-1", usage=dict(inputTokens=1000, outputTokens=10, cachedReadTokens=600, cachedWriteTokens=300))
update("token_usage", model="model-2", usage=dict(inputTokens=5, cachedReadTokens=9, outputTokens=5))
update("token_usage", model="model-3", usage="much")
"""
        one = dict(model="model-1", input=6100, cached=12600, written=300, output=3010, thinking=500)
        code, reply = self.work(answers + FIX)
        self.assertEqual((code, reply["tokens"], self.used[-1]), (0, 22024, [one, dict(model="model-2", input=0, cached=9, output=5)]))
        # It is as much when the agent gives up afterwards.
        code, reply = self.work(answers + "sys.exit()")
        self.assertEqual((code, self.used[-1][0]), (68, one))

    def test_every_ending_is_told_and_leaves_nothing(self):
        cases = {
            "signed out": ("", "the agent is not signed in"),
            "newer": ("", "the agent speaks another version of the protocol"),
            "an error": ('say(id=turn["id"], error=dict(code=-32603, message="PRIVATE"))', "the agent reported an error"),
            "gave up": ('say(id=turn["id"], result=dict(stopReason="cancelled"))', "the agent did not finish"),
            "died": ("os._exit(1)", "the agent ended without an answer"),
            "a broken line": ("os.write(1, b'{\"jsonrpc\": \"2.0\", \"PRIVATE'); os._exit(1)", "the agent ended without an answer"),
            "silent": ("talk = str", "the agent said nothing"),
            "no answer": ("time.sleep(60)", "worker deadline exceeded"),
        }
        jobs = []
        for name, (do, reason) in cases.items():
            def one(copy, name=name, do=do, reason=reason):
                # An agent that has ended must not be waited for until the time is up.
                done = copy.worker("--timeout", "4" if name == "no answer" else "120", do="leave()\n" + do, program=("agent", name))
                said = "".join(line for line in done.stderr.splitlines() if not line.startswith("{"))
                stage = {"no answer": "deadline", "signed out": "signed_out"}.get(name, "transport")
                copy.assertEqual((done.returncode, json.loads(done.stdout), said),
                                 (68, {"version": 1, "status": "worker_stopped", "stage": stage}, reason))
                if FENCE and name != "newer":
                    with copy.assertRaises(ConnectionRefusedError):
                        socket.create_connection(("127.0.0.1", int((copy.kept / "port").read_text())), 5)
            jobs.append(({"ending": name}, one))
        together.cases(self, jobs)

    def test_a_line_that_is_no_message_changes_nothing(self):
        lines = {
            "a notice": 'print("Loaded cached credentials.", flush=True)',
            "nothing": 'print(flush=True)',
            "a log in JSON": 'print(json.dumps(dict(level="warn", msg="retrying")), flush=True)',
            "no object": 'print("[1]", flush=True)',
            "not UTF-8": 'os.write(1, b"caf\\xe9\\n")',
            # A piece of its answer without words is a message, and says nothing.
            "no words": 'update("agent_message_chunk"); update("agent_message_chunk", content=None); talk(None)',
        }

        def one(copy, line):
            copy.assertEqual(copy.work(FIX + line), (0, {"brief": "Fixed the sum.", "edits": {"sum.py": "a + b\n"}}))
        together.cases(self, [({"line": name}, lambda copy, line=line: one(copy, line)) for name, line in lines.items()])
        # An agent that says nothing else has given no answer.
        code, reply = self.work('print("Loaded cached credentials.", flush=True)\nsys.exit()')
        self.assertEqual((code, reply["stage"]), (68, "transport"))

    def test_an_agent_that_failed_can_still_save_its_sign_in(self):
        error = 'say(id=turn["id"], error=dict(code=-32603, message="x"))\n'
        self.assertEqual(self.work(error + 'sys.stdin.read()\ntime.sleep(0.5)\n(home / ".agent/saved").write_text("")\nsys.exit()')[0], 68)
        self.assertTrue((self.kept / "saved").exists())

    @unittest.skipUnless(FENCE, "needs a fence")
    def test_an_agent_in_its_fence_has_time_to_save_its_sign_in_at_the_deadline(self):
        do = """
import signal
def save(*_):
    time.sleep(0.5)
    (home / ".agent/saved").write_text("")
    os._exit(0)
signal.signal(signal.SIGTERM, save)
leave()
time.sleep(60)
"""
        worker = subprocess.Popen(
            [sys.executable, "-I", WORKER, "acp", "--allow-remote", "--project", self.repo, "--keep", ".agent", "--timeout", "600", "--", "agent"],
            env=dict(HOME=str(self.home), PATH=f"{self.kept}:{os.environ['PATH']}"), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, start_new_session=True)
        self.addCleanup(worker.kill)
        worker.stdin.write(json.dumps({**BASE, "goal": f"Fix it. DO:{do}END"}).encode())
        worker.stdin.close()
        until = time.monotonic() + 60
        while not (self.kept / "port").exists() or not (self.kept / "port").read_text():
            self.assertLess(time.monotonic(), until)
            time.sleep(0.05)
        began = time.monotonic()
        worker.send_signal(signal.SIGALRM)  # As its clock does.
        self.assertEqual(json.loads(worker.stdout.read())["stage"], "deadline")
        worker.stdout.close()
        self.assertEqual(worker.wait(), 68)
        self.assertLess(time.monotonic() - began, 10)  # The 12 seconds are for one that does not listen.
        self.assertTrue((self.kept / "saved").exists())
        with self.assertRaises(ConnectionRefusedError):
            socket.create_connection(("127.0.0.1", int((self.kept / "port").read_text())), 5)

    def test_an_agent_that_looked_and_changed_nothing_says_why(self):
        looked = 'update("tool_call", toolCallId="1", kind="read", title="sum.py", status="completed")\n'
        code, reply = self.work(looked)
        self.assertEqual((code, reply["edits"]), (0, {}))
        self.assertIn("Fixed", reply["brief"])

    def test_words_without_a_look_at_the_project_are_no_answer(self):
        # Cursor says in this way that nobody is signed in or that its plan is used up. Each
        # waiting job would lose an attempt to that.
        do = 'talk("Upgrade your plan to continue")\ntalk = str\n'
        self.assertEqual(self.work(do), (68, {"version": 1, "status": "worker_stopped", "stage": "no_answer"}))
        code, reply = self.work('talk("Ask the operator: may it be negative?")\ntalk = str\n')
        self.assertEqual((code, reply["edits"]), (0, {}))
        self.assertEqual(self.work(do, role="reader", writable=[])[0], 0)

    def test_work_counts_although_the_last_words_are_missing(self):
        end = 'talk("Half a")\nsay(id=turn["id"], result=dict(stopReason="%s"))\nsys.stdin.read()\nsys.exit()\n'
        for why, words, receipt in (
            ("refusal", "Its maker's safeguards stopped it.", {"status": "proposal_rejected", "stage": "refused"}),
            ("max_tokens", "at the limit of their length.", {"status": "proposal_rejected", "stage": "reply_size"}),
            ("max_turn_requests", "its own limit of steps", {"status": "worker_stopped", "stage": "transport"}),
        ):
            with self.subTest(why=why):
                code, reply = self.work(FIX + end % why)
                self.assertEqual((code, reply.get("edits")), (0, {"sum.py": "a + b\n"}), reply)
                self.assertTrue(reply["brief"].startswith("Half a\n\n") and words in reply["brief"], reply)
                self.assertEqual(self.work(end % why), (68 if why == "max_turn_requests" else 66, {"version": 1, **receipt}))

    def test_a_limit_that_an_agent_tells_as_an_error_is_heard(self):
        do = 'say(id=turn["id"], error=dict(code=429, message="PRIVATE"))\nsys.stdin.read()\nsys.exit()\n'
        self.assertEqual(self.work(do), (75, {"version": 1, "status": "quota_paused"}))
        event = {"type": "error", "sessionID": "s", "error": {"name": "APIError", "data": {"message": "PRIVATE", "statusCode": 429}}}
        do = f"print({json.dumps(event)!r})\nsys.exit(1)"
        self.assertEqual(self.work(do, provider="command", program=("takes-a-task", "-p")), (75, {"version": 1, "status": "quota_paused"}))

    def test_an_agent_that_went_on_after_an_error_of_its_own_has_answered(self):
        # OpenCode ends with 1 whenever it met an error, also one that it got over.
        error = {"type": "error", "error": {"name": "ContextOverflowError", "data": {"statusCode": 413}}}
        end = [{"type": "text", "part": {"text": "Done."}},
               {"type": "step_finish", "part": {"id": "2", "reason": "stop", "tokens": {"input": 5, "output": 2, "reasoning": 0, "cache": {"read": 0, "write": 0}}}}]
        for events, code in ([error, *end], 0), (end, 68), ([*end[:1], error], 68):
            do = FIX + f"print({chr(10).join(map(json.dumps, events))!r})\nsys.exit(1)"
            with self.subTest(events=events):
                self.assertEqual(self.work(do, provider="command", program=("takes-a-task", "-p"))[0], code)

    def test_a_change_without_a_word_is_one(self):
        code, reply = self.work(FIX + "talk = str")
        self.assertEqual((code, reply.get("edits")), (0, {"sum.py": "a + b\n"}), reply)

    @unittest.skipUnless(FENCE, "needs a fence")
    def test_a_killed_worker_leaves_nothing_either(self):
        request = json.dumps({**BASE, "goal": "Fix it. DO:leave(); time.sleep(60)\nEND"})
        worker = subprocess.Popen(
            [sys.executable, "-I", WORKER, "acp", "--allow-remote", "--project", self.repo, "--keep", ".agent", "--", "agent"],
            env=dict(HOME=str(self.home), PATH=f"{self.kept}:{os.environ['PATH']}"), stdin=subprocess.PIPE,
            stdout=subprocess.DEVNULL, start_new_session=True)
        self.addCleanup(worker.wait)
        worker.stdin.write(request.encode())
        worker.stdin.close()
        until = time.monotonic() + 90
        while not (self.kept / "port").exists() or not (self.kept / "port").read_text():
            self.assertLess(time.monotonic(), until)
            time.sleep(0.05)
        os.killpg(worker.pid, signal.SIGKILL)  # As the engine does when its time is up.
        with self.assertRaises(ConnectionRefusedError):
            while time.monotonic() < until:
                # A connection that comes while it ends is reset. Only the next one is refused.
                with contextlib.suppress(ConnectionResetError):
                    socket.create_connection(("127.0.0.1", int((self.kept / "port").read_text())), 5).close()
                time.sleep(0.05)

    def test_a_probe_starts_no_agent(self):
        for program, keep, state in (
            (("agent", "--acp"), ".agent", ("available", "cli_present")),
            (("agent",), "~/.agent", ("available", "cli_present")),
            (("nowhere-to-be-found",), ".agent", ("unavailable", "cli_missing")),
            (("agent",), ".missing", ("unavailable", "settings_missing")),
        ):
            with self.subTest(program=program, keep=keep):
                done = self.worker(program=(*program, "--probe"), keep=keep)
                self.assertEqual(json.loads(done.stdout), {"version": 1, "state": state[0], "evidence": state[1]})
        self.assertFalse((self.kept / "started").exists())

    def test_a_probe_tells_when_no_job_could_copy_the_project(self):
        repo, plain, empty = self.repo, self.home / "plain", self.home / "empty"
        for folder in repo / "web", plain, empty:
            folder.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=empty, check=True)
        ready, broken = ("available", "cli_present"), ("unavailable", "project_invalid")
        for folder, words, state in (
            (repo, (), ready), (repo / "web", (), broken), (plain, (), broken), (empty, (), broken),
            (self.home / "gone", (), broken), (repo, ("--at", "nowhere"), broken),
        ):
            with self.subTest(folder=folder.name, words=words):
                self.repo = folder
                said = json.loads(self.worker(*words, program=("agent", "--probe")).stdout)
                self.assertEqual((said["state"], said["evidence"]), state)

    def test_a_command_gets_the_task_in_its_words_or_its_input(self):
        for program in ("takes-a-task", "--message", "{prompt}"), ("takes-a-task", "-p"):
            with self.subTest(program):
                code, reply = self.work(FIX, provider="command", program=program)
                self.assertEqual((code, reply["edits"]), (0, {"sum.py": "a + b\n"}))
                self.assertTrue(reply["brief"].endswith("Reading.Fixed the sum."), reply["brief"][-80:])
                self.assertEqual(self.seen["argv"][0], program[1])
                self.assertEqual((self.seen["task"].startswith("Fix it."), self.seen["rest"]), (True, ""))
        self.assertEqual(self.work(FIX + "print('Done.')\nsys.exit(3)", provider="command", program=("takes-a-task", "-p"))[0], 68)

    def test_a_command_can_tell_its_steps(self):
        events = [
            {"type": "tool_call", "subtype": "started", "call_id": "1", "tool_call": {"readToolCall": {"args": {"path": "sum.py"}}}},
            {"type": "tool_call", "subtype": "completed", "call_id": "1", "tool_call": {"readToolCall": {"result": {"success": {}}}}},
            {"type": "assistant", "message": {"content": [{"type": "text", "text": "Done."}]}},
            {"type": "result", "subtype": "success", "is_error": False, "result": "Reading. Done.", "usage": {"inputTokens": 5, "outputTokens": 2}},
        ]
        code, reply = self.work(FIX + f"print({chr(10).join(map(json.dumps, events))!r})\nsys.exit()", provider="command", program=("takes-a-task", "-p"))
        self.assertEqual((code, reply), (0, {"brief": "Done.", "edits": {"sum.py": "a + b\n"}, "tokens": 7}))
        self.assertIn(("reading", "sum.py"), [(step["kind"], step.get("target")) for step in self.steps])

    def test_what_makes_no_sense_is_refused(self):
        for words, reason in (
            (["acp"], "need the agent after --"),
            (["codex", "--", "agent"], "need the agent after --"),
            (["codex", "--keep", ".agent"], "--keep needs"),
            (["acp", "--model", "m", "--", "agent"], "--model needs {model}"),
            (["acp", "--effort", "high", "--", "agent"], "needs an agent that takes one"),
            (["acp", "--keep", ".", "--", "agent"], "not the home folder"),
        ):
            with self.subTest(words):
                done = subprocess.run(
                    [sys.executable, "-I", WORKER, words[0], "--allow-remote", "--project", self.repo, *words[1:]], input=json.dumps(dict(BASE, goal="x")),
                    env=dict(HOME=str(self.home), PATH=f"{self.kept}:{os.environ['PATH']}"), capture_output=True, text=True, timeout=60)
                self.assertIn(done.returncode, (1, 68))
                self.assertIn(reason, done.stderr)
        self.assertFalse((self.kept / "started").exists())


if __name__ == "__main__":
    unittest.main()
