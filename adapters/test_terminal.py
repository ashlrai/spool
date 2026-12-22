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
    events[-1]['usage']['output_tokens'] = True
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
        self.cli(
            "init", "kit", "--track", "claude-cli", "--all-in", "--terminal-events"
        )
        kit = json.loads((root / "kit/pool.json").read_text())
        first = kit["resources"]["claude"]["command"]
        self.assertIn("--terminal-events", first)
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
        first = self.cli(*args)["jobs"][0]
        self.assertEqual(self.cli(*args)["finished"], 0)
        self.assertEqual(self.cli("queue", "status")["jobs"][0], first)
        return first, (self.root / "calls").read_text().splitlines()

    def test_terminal_but_unusable_writer_passes_once_to_successor(self):
        row, calls = self.exercise("reject")
        self.assertEqual(calls, ["first", "second"])
        self.assertEqual(
            (row["status"], row["writer"], row["handoffs"], row["units"]),
            ("verified", "second", 1, 2),
        )
        self.assertFalse(row["pending"] or row["evidence_recorded"])
        self.assertIn(
            "proposal_rejected", [e["event"] for e in self.cli("trace", "q-task")]
        )
        usage = self.cli("usage")
        self.assertEqual(usage["spent"], dict(first=1, second=1))
        self.assertIsNone(usage["groups"]["first"]["paused_until"])

    def test_valid_writer_does_not_invoke_successor(self):
        row, calls = self.exercise("accepted")
        self.assertEqual(calls, ["first"])
        self.assertEqual(
            (row["status"], row["writer"], row["units"]), ("verified", "first", 1)
        )
        self.assertNotIn("stage", row)

    def held(self, mode, stage):
        row, calls = self.exercise(mode)
        self.assertEqual(calls, ["first"])
        self.assertEqual(
            (row["status"], row["units"], row["stage"]), ("uncertain", 1, stage)
        )
        self.assertTrue(row["pending"])
        self.assertFalse(row["evidence_recorded"])
        self.assertEqual(self.cli("status", "q-task", exit_code=1)["stage"], stage)
        unknown = [
            e["detail"] for e in self.cli("trace", "q-task") if e["event"] == "unknown"
        ]
        self.assertEqual([e["stage"] for e in unknown], [stage])
        self.assertIsInstance(unknown[0]["elapsed_ms"], int)
        self.assertEqual(self.cli("usage")["spent"], dict(first=1))

    def test_truncated(self):
        self.held("lost", "terminal")

    def test_inconsistent_assistant(self):
        self.held("mismatch", "text_mismatch")

    def test_invalid_usage(self):
        self.held("bad-usage", "usage")

    def test_forged_status(self):
        self.held("forged", "proposal_shape")

    def test_event_labels_survive_queue_and_trace_without_replay(self):
        from test_worker import claude_shape_cases

        for stage, stream in claude_shape_cases():
            with self.subTest(stage=stage):
                self.held(json.dumps(stream), stage)

    def test_progress_requires_completed_work_and_prevents_quota_handoff(self):
        from test_worker import claude_completed, claude_progress, claude_refusal

        frame = claude_progress()
        init, *rest = claude_refusal()
        self.held(json.dumps([init, frame, *rest]), "terminal")
        init, *rest = claude_completed('{"brief":"ready","edits":{"src":"fixed"}}')
        row, calls = self.exercise(json.dumps([init, frame, *rest]))
        self.assertEqual(calls, ["first"])
        self.assertEqual((row["status"], row["units"], row["handoffs"]), ("verified", 1, 0))
        self.assertNotIn(frame["uuid"], json.dumps(self.cli("trace", "q-task")))
