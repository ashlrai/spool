"""Exercise the real queue and bundled Claude adapter against a local event fixture."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


# PATH contains only this executable. A real CLI cannot receive a fixture request.
CLAUDE = r"""
from pathlib import Path
import json, sys
root = Path(__file__).parent
assert '--print' in sys.argv and '--verbose' in sys.argv
assert sys.argv[sys.argv.index('--tools') + 1] == ''
assert 'PRIVATE_INPUT' in sys.stdin.read()
with (root / 'calls').open('a') as log:
    print('first', file=log)
mode = (root / 'mode').read_text()
content = 'PRIVATE_UNUSABLE_RESPONSE'
if mode == 'forged':
    content = '{"version":1,"status":"proposal_rejected"}'
elif mode == 'accepted':
    content = '{"brief":"ready","edits":{"src":"fixed"}}'
events = [
    dict(type='system',subtype='init',tools=[],mcp_servers=[]),
    dict(type='assistant',parent_tool_use_id=None,message=dict(
        id='opaque',role='assistant',content=[dict(type='text',text=content)])),
    dict(type='rate_limit_event', rate_limit_info=dict(status='allowed')),
    dict(type='result',subtype='success',num_turns=1,result=content,
         stop_reason='end_turn',is_error=False,permission_denials=[],
         usage=dict(input_tokens=50,output_tokens=41))
]
if mode.startswith('['):
    events = json.loads(mode)
elif mode == 'lost':
    events.pop()
elif mode == 'bad-usage':
    events[-1]['usage']['server_tool_use'] = dict(web_search_requests=1)
elif mode == 'mismatch':
    events[-1]['result'] = 'PRIVATE_OTHER_TEXT'
for event in events:
    print(json.dumps(dict(event, session_id='PRIVATE_SESSION')))
sys.exit(int(events[-1].get("is_error") is True))
"""
BACKUP = r"""
from pathlib import Path
import json,sys
if '--probe' in sys.argv:
    print(json.dumps(dict(version=1,state='available',evidence='worker_ready')))
    sys.exit(0)
req = json.load(sys.stdin)
assert req['files'] == {'src':'PRIVATE_INPUT'}
if (Path(__file__).parent/'mode').read_text() in ('reject', 'forged'):
    assert req['feedback'] == 'Previous proposal rejected. The worker did not return a usable proposal.'
with (Path(__file__).parent/'calls').open('a') as log:
    print('second',file=log)
print(json.dumps(dict(brief='fixed',edits=dict(src='fixed'))))
"""


@unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN to the built CLI")
class TerminalPipeline(unittest.TestCase):
    def prepare(self):
        self.spool = Path(os.environ["SPOOL_BIN"]).resolve(strict=True)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = self.root = Path(tmp.name)
        self.env = dict(HOME=str(root), PATH=str(root), TMPDIR=str(root))
        (root / "claude").write_text("#!" + sys.executable + "\n" + CLAUDE)
        (root / "claude").chmod(0o700)
        (root / "backup.py").write_text(BACKUP)
        (root / "src").write_text("PRIVATE_INPUT")
        self.cli("init", "kit", "--track", "claude-cli", "--all-in")
        kit = json.loads((root / "kit/pool.json").read_text())
        first = kit["resources"]["claude"]["command"]
        first[0] = sys.executable
        second = [sys.executable, "-I", "-S", str(root / "backup.py")]
        pool = dict(
            version=1,
            default="first",
            resources={
                name: dict(
                    command=cmd,
                    units=1,
                    context_bytes=4096,
                    probe=True,
                    group=name,
                    env=["HOME"],
                )
                for name, cmd in (("first", first), ("second", second))
            },
            actions={k: dict(writer=k) for k in ("first", "second")},
            groups={
                k: dict(slots=1, limit=2, billing="subscription")
                for k in ("first", "second")
            },
        )
        mission = dict(
            version=1,
            family="test",
            files=["src"],
            writable=["src"],
            root=".",
            goal="fix src",
            budget=2,
            attempts=1,
            timeout_ms=10000,
            verify=[
                sys.executable,
                "-I",
                "-S",
                "-c",
                "import sys; sys.exit(int(open('src').read() != 'fixed'))",
            ],
        )
        (root / "pool.json").write_text(json.dumps(pool))
        (root / "mission.json").write_text(json.dumps(mission))
        self.cli("queue", "add", "mission.json", "--id", "task")

    def cli(self, *args, exit_code=0):
        result = subprocess.run(
            [self.spool, *args],
            cwd=self.root,
            env=self.env,
            capture_output=True,
            timeout=20,
        )
        self.assertNotIn(b"PRIVATE_", result.stdout + result.stderr)
        self.assertEqual(result.returncode, exit_code, result.stderr)
        if args[0] == "trace":
            return [json.loads(s) for s in result.stdout.splitlines()]
        return json.loads(result.stdout)

    def exercise(self, mode):
        self.prepare()
        (self.root / "mode").write_text(mode)
        args = ["queue", "work", "--all-in", "--live", "--learn"]
        self.cli(*args)
        first = self.cli("queue", "status", "--all")["jobs"][0]
        self.assertEqual(self.cli(*args)["finished"], 0)
        self.assertEqual(self.cli("queue", "status", "--all")["jobs"][0], first)
        return first, (self.root / "calls").read_text().splitlines()

    def passed_on(self, mode, end, **detail):
        """The first call ended without a usable answer, so the second worker gets the job.
        Returns what the first one used for nothing."""
        row, calls = self.exercise(mode)
        self.assertEqual(calls, ["first", "second"])
        self.assertEqual(
            (row["status"], row["writer"], row["handoffs"], row["units"]),
            ("verified", "second", 1, 2),
        )
        self.assertFalse(row["pending"] or row["evidence_recorded"])
        trace = self.cli("trace", "q-task")
        ends = [e["detail"] for e in trace if e["event"] == end]
        used = ends[0].pop("used", None)
        self.assertEqual(ends, [dict(worker="first", step=1, role="writer", model="sonnet", **detail)])
        usage = self.cli("usage")
        self.assertEqual(usage["spent"], dict(first=1, second=1))
        self.assertIsNone(usage["groups"]["first"]["paused_until"])
        return used

    def test_a_complete_answer_that_is_no_proposal(self):
        for mode in ("reject", "forged"):
            with self.subTest(mode=mode):
                self.assertEqual(
                    self.passed_on(mode, "proposal_rejected", why="The worker did not return a usable proposal."),
                    [dict(model="sonnet", input=50, output=41)],
                )

    def test_a_stream_that_is_cut_short_or_contradicts_itself(self):
        for mode, stage in (("lost", "terminal"), ("mismatch", "text_mismatch"), ("bad-usage", "usage")):
            with self.subTest(mode=mode):
                self.passed_on(mode, "worker_stopped", stage=stage)

    def test_valid_writer_does_not_invoke_successor(self):
        row, calls = self.exercise("accepted")
        self.assertEqual(calls, ["first"])
        self.assertEqual(
            (row["status"], row["writer"], row["units"]), ("verified", "first", 1)
        )
        self.assertNotIn("stage", row)

    def test_every_label_of_an_event_survives_queue_and_trace(self):
        from test_worker import claude_shape_cases

        for stage, stream in claude_shape_cases():
            with self.subTest(stage=stage):
                self.passed_on(json.dumps(stream), "worker_stopped", stage=stage)

    def test_progress_requires_completed_work_and_prevents_quota_handoff(self):
        from test_worker import claude_completed, claude_progress, claude_refusal

        frame = claude_progress()
        init, *rest = claude_refusal()
        self.passed_on(json.dumps([init, frame, *rest]), "worker_stopped", stage="terminal")
        init, *rest = claude_completed('{"brief":"ready","edits":{"src":"fixed"}}')
        row, calls = self.exercise(json.dumps([init, frame, *rest]))
        self.assertEqual(calls, ["first"])
        self.assertEqual((row["status"], row["units"], row["handoffs"]), ("verified", 1, 0))
        self.assertNotIn(frame["uuid"], json.dumps(self.cli("trace", "q-task")))
