"""The table of agents, what those that were tried printed, and Muse Code from its
documentation. No network and no account."""
import copy
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import unittest

ROOT = Path(__file__).resolve().parent.parent
sys.path.append(str(ROOT / "adapters" / "agents"))
import record  # noqa: E402
from test_acp import Desk, FIX  # noqa: E402
import worker  # noqa: E402

TABLE = {row["id"]: row for row in json.loads(Path(__file__).with_name("agents.json").read_text(encoding="utf-8"))}
RECORDINGS = sorted((ROOT / "adapters" / "agents").glob("*.json"))

# Prints what the Muse Session Protocol 1.5 says that `muse exec --json` prints.
# https://github.com/meta-models/muse-code-sdk/tree/main/schema/msp
MUSE = """#!PYTHON
import json, os, pathlib, sys

def say(method, **params):
    print(json.dumps(dict(method=method, params=dict(dict(sessionId="s", sourceRange={}, viewCursor="c"), **params))), flush=True)

def item(when, kind, **more):
    say("item/" + when, item=dict(itemId=more.pop("id", "i"), kind=kind, turnId="t", revision=1, **more))

def tool(name, args, status="completed", id="call"):
    item("started", "toolCall", id=id, status="inProgress", tool=name, callId="c", args=args)
    item("completed", "toolCall", id=id, status=status, tool=name, callId="c", args=args, visibleOutput="PRIVATE")

def used(key, prompt, cached, output, thinking=0):
    raw = dict(inputTokens=prompt, cachedTokens=cached, outputTokens=output, reasoningTokens=thinking)
    say("session/tokenUsage", turnId="t", modelId="muse-spark-1.3", usage=raw, cumulative={}, promptTokens=prompt,
        totalTokens=prompt + output, viewCursor=key)

def end(terminal, **more):
    say("turn/completed", turnId="t", terminal=terminal, **more)
    print(json.dumps(dict(type="run.usage", models=[])), flush=True)
    sys.exit(terminal != "completed")

task = sys.argv[-1]
pathlib.Path(os.environ["HOME"], ".agent/seen.json").write_text(json.dumps(sys.argv[1:]))
say("turn/started", turnId="t", commandId="c")
item("completed", "userMessage", status="completed", text="PRIVATE")
exec(task.split("DO:", 1)[1].split("END", 1)[0])
item("completed", "agentMessage", status="completed", text="Fixed the sum.", messagePhase="finalAnswer")
used("c9", 6000, 5000, 100)
end("completed", usage=dict(inputTokens=9000, outputTokens=400, cachedTokens=7000, reasoningTokens=50))
"""


class TableTests(unittest.TestCase):
    def test_one_line_says_all_about_an_agent(self):
        for name, row in TABLE.items():
            with self.subTest(name):
                self.assertTrue(row["name"] and row["mark"])
                if "kind" not in row:
                    continue
                if row["kind"] == "persistent":
                    self.assertTrue(row["needs"] and row["docs"].startswith("https://") and "program" not in row)
                    self.assertIn(row.get("uses", "claude"), TABLE)
                    continue
                self.assertIn(row["kind"], worker.ANY)
                self.assertTrue(row["program"] and row["docs"].startswith("https://") and row["keep"])
                self.assertTrue(all(folder.startswith("~/") for folder in row["keep"]))
                # A command gets its task as one word, and the protocol carries it by itself.
                self.assertEqual(row["args"].count("{prompt}"), row["kind"] == "command")
                self.assertFalse(any(worker.KEYS.search(key) for key in row.get("env", [])))

        programs = [row["program"] for row in TABLE.values() if "program" in row]
        self.assertEqual(sorted(set(programs)), sorted(programs))

    def test_what_an_agent_printed_is_read_the_same_way_today(self):
        self.assertGreater(len(RECORDINGS), 3)
        for path in RECORDINGS:
            with self.subTest(path.name):
                text = path.read_text(encoding="utf-8")
                self.assertNotRegex(text, r"/Users/|/home/|/tmp/|sk-|Bearer |@\w+\.\w")
                kept, row = json.loads(text), TABLE[path.stem]
                self.assertEqual((kept["agent"], kept["version"]), (row["id"], row["tried"]))
                self.assertEqual(record.replay(row, kept), kept["expect"])
        # Cursor worked here before the first recording was kept.
        self.assertEqual({row["id"] for row in TABLE.values() if "tried" in row and "program" in row} - {path.stem for path in RECORDINGS}, {"cursor"})


class WorkbenchTests(Desk):
    def test_where_each_app_keeps_its_workspaces(self):
        rows = json.loads(Path(__file__).with_name("workbenches.json").read_text(encoding="utf-8"))
        self.assertEqual(len({row["id"] for row in rows} - set(TABLE)), len(rows))
        for row in rows:
            self.assertTrue(row["name"] and row["mark"] and row["docs"].startswith("https://") and row["folder"].startswith("~/"), row)

    def test_an_agent_goes_on_from_a_workspace_of_another_app(self):
        there = self.home / "conductor/workspaces/repo/oslo"
        name = "-c", "user.name=a", "-c", "user.email=a@b", "-c", "commit.gpgsign=false"
        for where, *args in ((self.repo, "worktree", "add", "-qb", "oslo", there), (there, *name, "commit", "-qam", "Second")):
            if where == there:
                (there / "sum.py").write_text("theirs\n")
            subprocess.run(["git", *args], cwd=where, check=True, capture_output=True)
        (there / "tool.py").write_text("not committed\n")
        first, self.repo = self.repo, there
        code, reply = self.work('found = [pathlib.Path(n).read_text() for n in ("sum.py", "tool.py")]\n' + FIX + 'talk(repr(found))\n',
                                files={"sum.py": "theirs\n"}, writable=["sum.py"])
        self.assertEqual((code, reply["edits"]), (0, {"sum.py": "a + b\n"}))
        self.assertIn("['theirs\\n', 'helper\\n']", reply["brief"])
        self.assertEqual([(place / "sum.py").read_text() for place in (first, there)], ["old\n", "theirs\n"])


class CountTests(unittest.TestCase):
    """What an agent leaves out of its count of tokens never costs the answer."""

    def answer(self, events):
        return worker.stream_reply("command", io.BytesIO("".join(json.dumps(event) + "\n" for event in events).encode()))

    def test_every_count_can_be_missing(self):
        said = dict(type="text", text="Fixed the sum.")
        muse = lambda method, **params: dict(method=method, params=params)
        streams = {
            "opencode": (lambda part: [dict(type="text", part=said), dict(type="step_finish", part=dict(part, reason="stop"))],
                         dict(id="f", tokens=dict(input=100, output=20, reasoning=5, cache=dict(read=7, write=3))), 135),
            "pi": (lambda message: [dict(type="message_end", message=dict(message, role="assistant", content=[said], stopReason="stop"))],
                   dict(timestamp=1, model="m", usage=dict(input=100, output=20, reasoning=5, cacheRead=7, cacheWrite=3)), 130),
            "muse": (lambda params: [muse("item/completed", item=dict(kind="agentMessage", text=said["text"])),
                                     muse("session/tokenUsage", **params), muse("turn/completed", terminal="completed")],
                     dict(viewCursor="c", modelId="m", promptTokens=110, usage=dict(cachedTokens=7, outputTokens=20, reasoningTokens=5)), 130),
        }
        for name, (stream, told, tokens) in streams.items():
            self.assertEqual(self.answer(stream(told)), (said["text"], tokens), name)
            places = [()]  # Each count and each group of them, wherever it is.
            for place in places:
                group = told
                for key in place:
                    group = group[key]
                places += [(*place, key) for key in group] if isinstance(group, dict) else []
            for *place, last in places[1:]:
                for odd in "missing", None, "much":
                    with self.subTest(name, count=[*place, last], odd=odd):
                        less = copy.deepcopy(told)
                        group = less
                        for key in place:
                            group = group[key]
                        group[last] = odd
                        if odd == "missing":
                            del group[last]
                        self.assertEqual(self.answer(stream(less))[0], said["text"])


class LinesTests(Desk):
    """A program or a part of it can print a plain line beside the events of the agent."""

    NOTICE = "npm notice New version of npm available"

    def told(self, *lines, do=FIX):
        text = "".join((line if isinstance(line, str) else json.dumps(line)) + "\n" for line in lines)
        self.program("takes", f"#!PYTHON\nimport pathlib, sys\n{do}\nsys.stdout.write({text!r})\n")
        return self.work("", provider="command", program=("takes", "{prompt}"))

    def events(self, reason, said="Fixed the sum."):
        tokens = dict(input=100, output=20, reasoning=5, cache=dict(read=7, write=0))
        return [dict(type="step_start", part=dict(id="1")), dict(type="text", part=dict(id="t", text=said)),
                dict(type="step_finish", part=dict(id="f", reason=reason, tokens=tokens))]

    def test_a_list_of_all_messages_is_read_to_its_last_words(self):
        """Mistral Vibe 3.2.8 printed this, but for what was said."""
        def message(role, text):
            return dict(id=role, turnId="turn-1", inputEntryId=None, createdAt=1797998639971, generationStatus="completed", type="message", role=role,
                        content=[dict(type="text", text=text)], source="harness", userDisplayContent=None, outcome=None)
        said = "I looked at both.\n\nAsk the operator: Which of the two names?\n- old\n- new"
        messages = [message("user", "Fix the sum."), message("assistant", "First I look around."), message("assistant", said)]
        for spaces in 2, None:
            # The question reaches the person only as a line of its own.
            code, reply = self.told(json.dumps(messages, indent=spaces))
            self.assertEqual((code, reply), (0, dict(brief=said, edits={"sum.py": "a + b\n"})))
        # An answer in words can begin with the same letter.
        code, reply = self.told("[x] Fixed the sum.")
        self.assertEqual((code, reply["brief"]), (0, "[x] Fixed the sum."))

    def test_a_plain_line_beside_the_events_changes_nothing(self):
        fixed = {"sum.py": "a + b\n"}
        for at in range(4):
            with self.subTest(at=at):
                good, cut = self.events("stop"), self.events("length")
                good.insert(at, self.NOTICE)
                code, reply = self.told(*good)
                self.assertEqual((code, reply and (reply["brief"], reply["edits"])), (0, ("Fixed the sum.", fixed)))
                # Its answer broke off at the limit of its model, whatever else stands there.
                cut.insert(at, self.NOTICE)
                self.assertEqual(self.told(*cut)[0], 68)

    def test_a_line_of_a_log_in_json_changes_nothing(self):
        for at in range(4):
            with self.subTest(at=at):
                good = self.events("stop")
                good.insert(at, dict(level="warn", msg="retrying"))
                code, reply = self.told(*good)
                self.assertEqual((code, reply.get("brief"), reply.get("tokens")), (0, "Fixed the sum.", 132))

    def test_an_answer_in_words_can_show_an_event(self):
        said = ["I fixed the sum.", "The log has lines such as this:", json.dumps(dict(type="turn.failed")), "They are fine."]
        code, reply = self.told(*said)
        self.assertEqual((code, reply["brief"]), (0, "\n".join(said)))

    def test_a_line_that_breaks_off_is_no_plain_line(self):
        good = self.events("stop")
        self.assertEqual(self.told(*good, '{"type":"text","part":{"id":"u","te')[0], 68)

    def test_a_long_answer_keeps_the_names_of_files_that_are_not_kept(self):
        do = FIX + "pathlib.Path('tool.py').write_text('changed')"
        for end in ("", "\n\n**Ask the operator:** which sum?"):
            with self.subTest(end):
                code, reply = self.told(*self.events("stop", "I fixed the sum. " + "This is why it was wrong. " * 400 + end), do=do)
                self.assertEqual((code, reply["edits"]), (0, {"sum.py": "a + b\n"}))
                self.assertEqual(reply["brief"][:28], "I fixed the sum. This is why")
                self.assertTrue(reply["brief"].endswith("\n\nAlso changed, but not kept: tool.py" + end), reply["brief"][-200:])
                self.assertLessEqual(len(reply["brief"].encode()), 4096)


class OpenClawObjectTests(unittest.TestCase):
    """Synthetic output only; no agent, fence, account or command execution."""

    def setUp(self):
        self.program = TABLE["openclaw"]["program"], *TABLE["openclaw"]["args"]
        self.good = dict(ok=True, status="ok", final="Done.", payloads=[])

    def test_unrelated_command_object_is_not_inspected(self):
        class NotRead(io.BytesIO):
            def read(self, *args):
                raise AssertionError("generic output was read by OpenClaw parser")
        for program in (("other", "agent", "exec", "--json"), ("openclaw", "{prompt}")):
            output = NotRead(json.dumps(self.good).encode())
            self.assertIsNone(worker.one_object(output, worker.Steps(), program=program))
            self.assertEqual(output.tell(), 0)

    def test_inspection_reads_only_one_bounded_buffer(self):
        class Bounded(io.BytesIO):
            def read(self, size=-1):
                if size != worker.LIMIT + 1:
                    raise AssertionError("unbounded object inspection")
                return super().read(size)
        good = Bounded(json.dumps(self.good).encode())
        self.assertEqual(worker.one_object(good, worker.Steps(), program=self.program)[0], "Done.")
        self.assertEqual(good.tell(), 0)
        large = Bounded(b" " * (worker.LIMIT + 2))
        with self.assertRaisesRegex(worker.Refusal, "CLI output too large"):
            worker.one_object(large, worker.Steps(), program=self.program)
        self.assertEqual(large.tell(), 0)

    def test_invalid_or_failed_object_is_not_an_answer(self):
        for raw in (b"{", b'{"ok":true,"ok":true,"final":"Done.","payloads":[]}',
                    b'{"ok":true,"final":"Done.","payloads":[],"usage":{"input":NaN}}',
                    b'{"ok":true,"final":"Done."}'):
            with self.subTest(raw=raw), self.assertRaises(worker.Refusal):
                worker.one_object(io.BytesIO(raw), worker.Steps(), program=self.program)
        with self.assertRaises(worker.Refusal):
            worker.one_object(io.BytesIO(json.dumps(self.good).encode()), worker.Steps(), 1, self.program)

    def test_recognized_quota_error_stays_a_quota_error(self):
        raw = json.dumps(dict(ok=False, status="error", final="", payloads=[],
                              error=dict(message="429 Slow down."))).encode()
        with self.assertRaises(worker.QuotaPaused):
            worker.one_object(io.BytesIO(raw), worker.Steps(), 1, self.program)


class OpenClawTests(Desk):
    """It prints one object when it is done, over many lines."""

    def told(self, do=FIX, code=0, indent=2, **said):
        end = dict(dict(ok=True, status="ok", final="Fixed the sum.", payloads=[dict(text="Fixed the sum.", mediaUrl=None)], model="gpt-9", provider="openai",
                        usage=dict(usageReport=dict(state="available"), input=6100, output=80, cacheTelemetry=dict(state="available"), cacheRead=4000, cacheWrite=0, total=10180)), **said)
        self.program("openclaw", f"#!PYTHON\nimport json, pathlib, sys\n{do}\nprint({json.dumps(end, indent=indent)!r})\nsys.exit({code})\n")
        row = TABLE["openclaw"]
        return self.worker(do="", provider=row["kind"], program=(row["program"], *row["args"]))

    def test_its_model_and_its_tokens_are_read(self):
        for indent in 2, None:
            done = self.told(indent=indent)
            self.assertEqual(json.loads(done.stdout), dict(brief="Fixed the sum.", edits={"sum.py": "a + b\n"}, tokens=10180))
            rows = [json.loads(line) for line in done.stderr.splitlines()]
            self.assertEqual([row["used"] for row in rows if "used" in row], [[dict(model="gpt-9", input=6100, cached=4000, written=0, output=80)]])
            self.assertIn("gpt-9", [row["model"] for row in rows if "model" in row])
        # It can leave them out.
        for left_out in dict(usage=None), dict(usage=dict(usageReport=dict(state="missing"))), dict(model=None, provider=None, usage={}):
            done = self.told(**left_out)
            self.assertEqual(json.loads(done.stdout), dict(brief="Fixed the sum.", edits={"sum.py": "a + b\n"}), left_out)

    def test_why_it_ended_without_an_answer(self):
        bill = "\u26a0\ufe0f openai (gpt-9) returned a billing error \u2014 check your account's balance and usage limits before trying again.\n\nError details: PRIVATE"
        slow = "\u26a0\ufe0f openai (gpt-9) is rate-limited. The provider says to retry in 60 minutes (Jan 2, 2027, 6:36 AM UTC).\n\nError details: PRIVATE; Retry-After: 3600 seconds"
        for message, code, stage in (
            (bill, 75, None), (slow, 75, None),
            ("The model provider rejected your API key. Check or replace the key OpenClaw uses.", 68, "signed_out"),
            ("This model was not found. Choose another model in the OpenClaw app.", 68, "no_model"),
            ("The run broke. PRIVATE", 68, "transport"),
        ):
            with self.subTest(message):
                before = int(time.time())
                done = self.told("", 1, ok=False, status="error", final="", payloads=[], model=None, provider=None, usage=None,
                                 error=dict(message=message, kind="exception"))
                said = json.loads(done.stdout)
                self.assertEqual((done.returncode, said.get("stage")), (code, stage), done.stderr)
                self.assertEqual(said.get("resets_at", before + 3600) - before - 3600 in range(60), True)
                self.assertEqual("resets_at" in said, message == slow)
                self.assertNotIn("PRIVATE", done.stdout + done.stderr)

    def test_a_run_that_failed_has_no_answer(self):
        done = self.told(code=1)
        self.assertEqual((done.returncode, json.loads(done.stdout)["stage"]), (68, "transport"), done.stderr)

    def test_an_answer_that_is_an_object_of_its_own_stays_an_answer(self):
        for said in '{\n  "final": 4\n}', '{"ok": true, "final": "Done."}', '{"ok": false, "final": "", "error": {"message": "429 Slow down."}}':
            with self.subTest(said):
                self.program("openclaw", f"#!PYTHON\nimport pathlib\n{FIX}\nprint({said!r})\n")
                code, reply = self.work("", provider="command", program=("openclaw", "{prompt}"))
                self.assertEqual((code, reply.get("brief")), (0, said))


class MuseTests(Desk):
    def muse(self, do, *words):
        self.program("muse", MUSE)
        row = TABLE["muse"]
        return self.work(do, words=words, provider=row["kind"], program=(row["program"], *row["args"]))

    def test_a_job_from_its_events(self):
        code, reply = self.muse(FIX + """
item("started", "reasoning", id="r", status="inProgress", text="")
item("completed", "reasoning", id="r", status="completed", text="PRIVATE")
tool("read_file", json.dumps(dict(path="sum.py")))
tool("shell", json.dumps(dict(command="cargo test --token PRIVATE")), "failed")
tool("edit_file", "{broken", id="other")
tool("edit_file", None, id="none")
used("c1", 3000, 2000, 300, 50)
item("completed", "agentMessage", status="completed", text="I look once more.", messagePhase="commentary")
say("something/new", more=1)
""")
        self.assertEqual((code, reply), (0, {"brief": "Fixed the sum.", "edits": {"sum.py": "a + b\n"}, "tokens": 9400}))
        self.assertEqual(self.seen[:-1], ["exec", "--json", "--yolo", "--disable-request-user-input", "--no-session-log", "--contributor-mode", "off"])
        self.assertNotIn("PRIVATE", json.dumps(self.steps))
        self.assertEqual(self.used[-1], [{"model": "muse-spark-1.3", "input": 2000, "cached": 7000, "output": 400, "thinking": 50}])
        found = {(step["kind"], step.get("target"), step.get("failed", False)) for step in self.steps}
        self.assertLessEqual({("reading", "sum.py", False), ("testing", "cargo test", True), ("editing", "edit_file", False)}, found)

    def test_the_pool_chooses_its_model_and_effort(self):
        self.muse(FIX, "--model", "muse-wonder-1.0", "--effort", "xhigh")
        self.assertEqual(self.seen[-5:-1], ["--model", "muse-wonder-1.0", "--reasoning-effort", "xhigh"])
        self.muse(FIX, "--effort", "low")
        self.assertEqual(self.seen[-4:-1], ["off", "--reasoning-effort", "low"])

    def test_why_it_did_not_finish(self):
        for error, why, status, until in (
            (dict(kind="authRequired", message="PRIVATE"), "not signed in", "worker_stopped", None),
            (dict(kind="modelError", message="PRIVATE", quota=dict(limitKind="tierLimit", resetsAtMs=1790000000500)), "rate limit", "quota_paused", 1790000000),
            (dict(kind="modelError", message="PRIVATE", quota=dict(limitKind="tierLimit")), "rate limit", "quota_paused", None),
            (dict(kind="stepLimit", message="PRIVATE"), "did not finish", "worker_stopped", None),
        ):
            with self.subTest(error):
                self.program("muse", MUSE)
                done = self.worker(do=f'end("failed", error=dict({error!r}, retryable=False))', provider="command", program=("muse", "exec", "{prompt}"))
                receipt = json.loads(done.stdout)
                self.assertEqual((receipt["status"], receipt.get("resets_at")), (status, until))
                self.assertIn(why, done.stderr)
                self.assertNotIn("PRIVATE", done.stdout + done.stderr)

    def test_a_first_run_is_kept_to_hand_in(self):
        self.program("muse", """#!/bin/sh
[ "$1" = --version ] && echo "Muse Code 1.5.2 (abc)" && exit
echo OK > answer.txt
echo '{"method":"item/completed","params":{"item":{"kind":"agentMessage","text":"Done in '$HOME'/x, /Users/ann/bin, /home/ben/lib and '$PWD' for me@example.com."}}}'
echo '{"method":"session/tokenUsage","params":{"modelId":"muse-spark-1.3","viewCursor":"1","promptTokens":7,"usage":{"cachedTokens":0,"outputTokens":2,"reasoningTokens":0}}}'
echo '{"method":"turn/completed","params":{"terminal":"completed"}}'
""")
        for name in ("adapters/agents/record.py", "adapters/worker.py", "adapters/fence.py", "adapters/agents.json"):
            (self.home / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / name, self.home / name)
        (self.home / ".config" / "muse").mkdir(parents=True)
        # With a temporary folder of its own, as on a Mac, the worker still works below /tmp.
        env = dict(HOME=str(self.home), PATH=f"{self.kept}:{self.path}", TMPDIR="/var/tmp")
        done = subprocess.run([sys.executable, self.home / "adapters/agents/record.py", "muse"], env=env, capture_output=True, text=True)
        self.assertIn("Muse Code 1.5.2 did it", done.stdout, done.stderr)
        kept = json.loads((self.home / "adapters/agents/muse.json").read_text())
        self.assertEqual(kept["expect"], {"model": "muse-spark-1.3", "said": "Done in ~/x, ~/bin, ~/lib and ~/t/project for someone.", "tokens": 9})
        table = (self.home / "adapters/agents.json").read_text()
        self.assertEqual({row["id"]: row for row in json.loads(table)}["muse"], {**TABLE["muse"], "tried": "1.5.2"})
        self.assertEqual(len(table.splitlines()), len((ROOT / "adapters/agents.json").read_text().splitlines()))


if __name__ == "__main__":
    unittest.main()
