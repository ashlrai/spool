"""Offline only. Even optional Rust integration tests use fake provider executables."""

import copy
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import hosted


MODEL = "gpt-5-test"
ENV = "asenvcfg_scoped_private"
RESOURCE = "hosted-codex"
WINDOW = "codex-primary"
GROUP = RESOURCE
PACKET = {"version": 1, "challenge": "alias-3", "values": [1, 2, 3, 6]}
OUT = hosted.canonical(PACKET)
HINT = ('{"hints":["Use exactly four integers. Recalculate both sides of the change."],'
        '"stage":"baseline","version":1}')
CONTRACT = dict(version=1, role="writer", goal="public-goal", files={"case-alias-3.json": "[]\n"},
                writable=["case-alias-3.json"], briefs=[], feedback=HINT, timeout_ms=1000)
NOW = 1797889604
ENGINE = os.environ.get("SPOOL_BIN")
FAKE = r'''
import json, os, pathlib, sys
base = pathlib.Path(__file__).parent
name = pathlib.Path(__file__).name
args = sys.argv[1:]
def require(ok):
    if not ok:
        raise RuntimeError("PRIVATE_DIAGNOSTIC")
require(not ({"OPENAI_API_KEY", "CODEX_HOME", "GIT_DIR", "PUBLIC_REPO", "SSH_AUTH_SOCK"} & set(os.environ)))
if args == ["--version"]:
    print(dict(codex="codex-cli 0.179.0", claude="2.1.354 (Claude Code)", devin="devin 3000.17.27")[name])
elif args == ["--help"]:
    print(dict(codex="  exec Run", claude="--cloud --environment", devin="--cloud --print")[name])
elif args == ["exec", "--help"]:
    print("--cloud --env --model --json --ignore-user-config --output-last-message")
elif args == ["app-server"]:
    def rpc(name, seq=None, response=None):
        msg = json.loads(sys.stdin.readline())
        require(msg["method"] == name and msg.get("id") == seq)
        if seq:
            print(json.dumps({"id":seq, "result":response}), flush=True)
        return msg.get("params")
    rpc("initialize", 1, {})
    rpc("initialized")
    row = dict(id="gpt-5-test", model="gpt-5-test", hidden=False, isDefault=True,
               description="PRIVATE_MODEL")
    frame = json.loads(sys.stdin.readline())
    if frame["method"] == "account/read":
        require(frame["params"] == {"refreshToken":False} and frame["id"] == 2)
        email = "PRIVATE_EMAIL" if not (base / "switch").exists() else "PRIVATE_OTHER"
        profile = dict(type="chatgpt",email=email,planType="pro",workspaceName="PRIVATE_WORKSPACE")
        if (base / "absent").exists():
            profile = None
        if (base / "api").exists():
            profile = dict(type="apiKey")
        print(json.dumps({"id":2,"result":{"account":profile}}), flush=True)
        params = rpc("model/list", 3, dict(data=[row],nextCursor=None))
    else:
        require(frame["method"] == "model/list" and frame["id"] == 2)
        print(json.dumps({"id":2,"result":dict(data=[row],nextCursor=None)}), flush=True)
        params = frame["params"]
    require(params == dict(modelProvider="openai", includeHidden=False, limit=64))
    (base / "picker").touch()
elif name == "codex" and args and args[0] == "exec":
    with (base / "calls").open("a") as f:
        print("called", file=f)
    require(args == ["exec", "--cloud", "--ignore-user-config", "-c", 'forced_login_method="chatgpt"',
                     "--env", "asenvcfg_scoped_private", "--model", "gpt-5-test", "--json",
                     "--output-last-message", args[-2], "-"])
    require(list(os.listdir(".")) == [".git"] and "[remote" not in pathlib.Path(".git/config").read_text())
    raw = sys.stdin.read()
    require(raw.startswith("Solve this public numerical example") and "PRIVATE" not in raw)
    case = json.loads((base / "case.json").read_text())
    require('"challenge":"%s"' % case["challenge"] in raw and "[null,null,null,null]" in raw)
    print(json.dumps(dict(type="thread.started", thread_id="PRIVATE_THREAD")))
    print(json.dumps(dict(type="turn.started")))
    print("PRIVATE_STDERR",file=sys.stderr)
    if (base / "fail").exists():
        raise RuntimeError("PRIVATE_PROVIDER")
    answer = json.dumps(dict(version=1, challenge=case["challenge"], values=case["values"]))
    pathlib.Path(args[-2]).write_text(answer + "\n")
    print(json.dumps(dict(type="item.completed",item=dict(type="agent_message",text=answer, phase="final_answer"))))
    print(json.dumps(dict(type="turn.completed",usage=dict(input_tokens=100,output_tokens=30,cached_input_tokens=0))))
else:
    raise RuntimeError("PRIVATE_UNEXPECTED_COMMAND")
'''

METER = """
import json, time
now=int(time.time())
print(json.dumps(dict(version=1,observed_at=now,
                      windows={"codex-primary":dict(remaining_bps=10000,reset_at=now+3600)})))
"""

def pool(cmd):
    return {
        "version": 1, "default": RESOURCE,
        "groups": {GROUP: {"billing": "subscription", "windows": [WINDOW], "slots": 1, "limit": 1}},
        "windows": {WINDOW: {"kind": "observed", "limit": 100, "max_age_seconds": 300}},
        "collectors": {"main": {"command": [sys.executable, "-I", "-S", "-c", METER], "windows": [WINDOW]}},
        "resources": {RESOURCE: {"command": cmd, "group": GROUP, "units": 1, "env": ["HOME"],
                                 "windows": [WINDOW], "probe": True, "target": hosted.TARGET, "context_bytes": 16000}},
        "actions": {RESOURCE: {"writer": RESOURCE}},
    }


class Fixture(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.pool = self.root / "pool.json"
        self.state = self.root / ".spool"
        self.state.mkdir(mode=0o700)
        self.key = "a" * 64
        self.args = SimpleNamespace(pool=str(self.pool), resource=RESOURCE, window=WINDOW, probe=False,
                                    challenge="alias-3", model=MODEL, environment=ENV, expect_plan=self.key,
                                    out=None)
        self.cmd = [sys.executable, "-I", "-S", str(Path(hosted.__file__).resolve()), "worker", "--live"]
        self.config = pool(self.cmd)
        self.pool.write_bytes(hosted.canonical(self.config))

    def test_strict_fixture_and_local_catalog(self):
        case = dict(id="alias-3", goal="public-goal")
        self.assertEqual(hosted.request(hosted.canonical(CONTRACT), case), "case-alias-3.json")
        for diff in (dict(goal="PRIVATE"), dict(files={"case-alias-3.json": "[0]\n"}), dict(role="reader"),
                     dict(writable=[]), dict(feedback="PRIVATE"), dict(briefs=["secret"]), dict(version=True),
                     dict(extra="private"), dict(timeout_ms="PRIVATE")):
            with self.subTest(diff=diff), self.assertRaises(hosted.Stop):
                hosted.request(hosted.canonical(dict(CONTRACT, **diff)), case)
        with patch.object(hosted, "command", return_value=hosted.canonical(dict(version=1, challenges=[
                dict(id="alias-3", goal="public-goal", prompt="private", status="open")
        ] * 15))), self.assertRaisesRegex(hosted.Stop, "public_catalog"):
            hosted.public_case("unused", "alias-3", self.root, 1)

    @unittest.skipUnless(ENGINE, "set SPOOL_BIN to a built Spool CLI to read its public list")
    def test_public_list_may_grow_but_never_change_its_wording(self):
        raw = subprocess.run([ENGINE, "community", "list", "--all"], check=True, stdout=subprocess.PIPE).stdout

        def select(challenge, change=lambda rows: None):
            catalog = json.loads(raw)
            change(catalog["challenges"])
            with patch.object(hosted, "command", return_value=hosted.canonical(catalog)):
                return hosted.public_case("unused", challenge, self.root, 1)

        last = json.loads(raw)["challenges"][-1]
        kind, size = last["id"].split("-")
        number = str(int(size) + 1)

        def grow(rows):
            more = {k: v.replace("exactly %s " % size, "exactly %s " % number).replace(last["id"], kind + "-" + number)
                    for k, v in last.items()}
            rows.append(dict(more, status="open"))

        self.assertIn("exactly " + number + " ", select(kind + "-" + number, grow)["goal"])
        with self.assertRaisesRegex(hosted.Stop, "challenge_not_open"):
            select(kind + "-" + number)
        for row in json.loads(raw)["challenges"]:
            size = row["id"].split("-")[1]
            other = "exactly %d " % (int(size) + 1)

            def edit(key, old, new):
                def change(rows):
                    text = next(r for r in rows if r["id"] == row["id"])
                    self.assertIn(old, text[key])
                    text[key] = text[key].replace(old, new, 1)
                return change

            for change in (edit("goal", "exactly " + size + " ", other), edit("prompt", " only ", " all "),
                           edit("prompt", "exactly " + size + " ", other), edit("goal", "Replace", "Print"),
                           edit("prompt", '"' + row["id"] + '"', '"other-1"'), edit("id", row["id"], "other-1"),
                           list.clear):
                with self.subTest(row=row["id"]), self.assertRaisesRegex(hosted.Stop, "public_catalog"):
                    select(row["id"], change)

    def test_malformed_pool_json_is_reported_as_invalid(self):
        argv = ["hosted.py", "plan", "--pool", str(self.pool), "--spool", str(self.root / "spool"),
                "--resource", RESOURCE, "--window", WINDOW, "--model", MODEL,
                "--environment", ENV, "--challenge", "alias-3"]
        for raw in (b"{", b"\xff"):
            self.pool.write_bytes(raw)
            out = io.StringIO()
            with self.subTest(raw=raw), patch.object(sys, "argv", argv), redirect_stdout(out):
                self.assertEqual(hosted.main(), 2)
            self.assertEqual(json.loads(out.getvalue())["reason"], "invalid")

    def test_no_unreviewed_metadata_in_errors(self):
        for argv in (["inventory", "--environment", "PRIVATE"], ["inventory", "--model", "gpt-9-latest"],
                     ["worker", "--unexpected", "PRIVATE"], ["status", "--pool", str(self.pool),
                                                             "--expect-plan", "PRIVATE"]):
            out, err = io.StringIO(), io.StringIO()
            with patch.object(sys, "argv", ["hosted.py", *argv]), redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(hosted.main(), 2)
                self.assertEqual(json.loads(out.getvalue())["status"], "error")
                self.assertNotIn("PRIVATE", out.getvalue())
                self.assertFalse(err.getvalue())

    def test_single_final_message_and_events(self):
        events = [{"type": "thread.started", "thread_id": "PRIVATE_THREAD"}, {"type": "turn.started"},
                  {"type": "item.completed", "item": {"type": "reasoning", "text": "PRIVATE_REASONING"}},
                  {"type": "item.completed", "item": {"type": "agent_message", "text": OUT.decode()}},
                  {"type": "turn.completed"}]

        def encode(frames):
            return b"\n".join(map(hosted.canonical, frames))

        self.assertEqual(hosted.completed(encode(events), OUT + b"\n", self.args), PACKET)
        for frames in (events[1:], events[:-1], events + events, events[::-1], events[:4] + events[3:],
                       [dict(events[0], model="gpt-9")] + events[1:],
                       [dict(events[0], environment_id="wrong")] + events[1:],
                       events[:3] + [dict(events[3], item=dict(events[3]["item"], phase="commentary"))] + events[4:],
                       events[:2] + [{"type": "item.started", "item": {"type": "command_execution"}}] + events[2:],
                       events[:2] + [{"type": "error"}] + events[2:]):
            with self.subTest(frames=frames), self.assertRaises(hosted.Stop):
                hosted.completed(encode(frames), OUT, self.args)
        with self.assertRaises(hosted.Stop):
            hosted.completed(encode(events), b"{}", self.args)

    def test_rpc_transport_requires_clean_exit(self):
        script = "import sys;sys.stdout.write(sys.stdin.readline());sys.stdout.flush();sys.exit(3)"

        def rpc(child):
            child.stdin.write(b"ping\n")
            child.stdin.flush()
            return child.stdout.readline()

        with self.assertRaisesRegex(hosted.Stop, "cli_failed"):
            hosted.command([sys.executable, "-I", "-S", "-c", script], self.root,
                           hosted.environment(self.root), hosted.time.monotonic() + 5, rpc=rpc)

    def test_slow_command_reports_deadline(self):
        script = "import time;time.sleep(30)"

        with self.assertRaisesRegex(hosted.Stop, "deadline"):
            hosted.command([sys.executable, "-I", "-S", "-c", script], self.root,
                           hosted.environment(self.root), hosted.time.monotonic() + 0.1)

    def test_untrusted_answer_is_strictly_numeric(self):
        for changes in (dict(values=[True, 2, 3, 6]), dict(version=True), dict(values=[1, 2, 3, 65]),
                        dict(values=[1, 2, 3, 0]), dict(values=[1, 2, 3]), dict(challenge="alias-2"),
                        dict(values=[1, 2, "3", 4]), dict(note="PRIVATE"), dict(values=[1.0, 2, 3, 4])):
            with self.assertRaises(hosted.Stop):
                hosted.numbers(hosted.canonical(dict(PACKET, **changes)), "alias-3")
        for id, most in (("checks-2", 150), ("pause-1", 149), ("turn-1", 250)):
            case = dict(version=1, challenge=id, values=[most, 1, 1, 1])
            self.assertEqual(hosted.numbers(hosted.canonical(case), id), case)
            case["values"][0] += 1
            self.assertRaises(hosted.Stop, hosted.numbers, hosted.canonical(case), id)
        with self.assertRaises(hosted.Stop):
            hosted.numbers(b'{"version":1,' + OUT[1:], "alias-3")

    def test_shared_meter_and_reservation_must_match(self):
        cmd, args = self.cmd, self.args
        run = "proof"
        folder = self.state / "runs" / run
        folder.mkdir(mode=0o700, parents=True)
        body = hosted.canonical(CONTRACT)
        windows, _, meter_key = hosted.meter(args, self.config)
        window = windows[WINDOW]
        pending = dict(groups=[GROUP], step=1, total_units=1, role="writer")
        observation = dict(observed_at=NOW, reset_at=NOW + 300, last_charge_at=NOW, local_units=1)
        usage = dict(observation=observation, used=1, window=window)
        ledger = dict(usage={WINDOW: usage}, spent={GROUP: 1}, pending={run: pending})
        event = dict(event="dispatch", run=run, at=NOW, detail=dict(
            role="writer", family="community-pace", step=1, workers=[RESOURCE], units=1,
            groups={RESOURCE: GROUP}, worker_units={RESOURCE: 1}, input_bytes=len(body),
            request_sha256=hosted.sha(body)))
        start = dict(event="plan", detail=dict(pool_sha256=self.key, all_in=True))
        record = dict(id=run, live=True, status="running", action=RESOURCE, units=1,
                      pool_sha256=self.key, events=[start, event])
        (folder / "record.json").write_bytes(hosted.canonical(record))
        (self.state / "capacity.json").write_bytes(hosted.canonical(ledger))
        with patch.object(sys, "argv", cmd[3:]), patch.object(hosted.time, "time", return_value=NOW):
            hosted.reservation(args, body, meter_key, self.key)
            with self.assertRaises(hosted.Stop):
                hosted.reservation(args, body, meter_key, "e" * 64)
            with self.assertRaises(hosted.Stop):
                hosted.reservation(args, body + b"\n", meter_key, self.key)
            for diff in (dict(pending={}), dict(unavailable=[WINDOW]), dict(spent={GROUP: 0}),
                         dict(spent={GROUP: True}),
                         dict(pending={run: pending, "another": pending}),
                         dict(pending={run: dict(pending, step=3)}),
                         dict(pending={run: dict(pending, total_units=True)}),
                         dict(usage={WINDOW: dict(usage, used=True)}),
                         *(dict(usage={WINDOW: dict(usage, observation=dict(observation, **item))})
                           for item in [dict(observed_at=NOW-301), dict(observed_at=NOW+1),
                                        dict(last_charge_at=NOW-121), dict(local_units=0),
                                        dict(local_units=True), dict(reset_at=NOW)])):
                (self.state / "capacity.json").write_bytes(hosted.canonical(dict(ledger, **diff)))
                with self.subTest(diff=diff), self.assertRaises(hosted.Stop):
                    hosted.reservation(args, body, meter_key, self.key)
            (self.state / "capacity.json").write_bytes(hosted.canonical(ledger))
            for bad in (dict(record, units=True),
                        dict(record, events=[start, dict(event, detail=dict(event["detail"], units=True))]),
                        dict(record, events=[start, dict(event, detail=dict(event["detail"], worker_units={RESOURCE: True}))])):
                (folder / "record.json").write_bytes(hosted.canonical(bad))
                with self.subTest(bad=bad), self.assertRaises(hosted.Stop):
                    hosted.reservation(args, body, meter_key, self.key)

    def test_scope_fails_closed(self):
        _, _, key = hosted.meter(self.args, self.config)
        for path, replacement in (
            (("resources", RESOURCE, "env"), ["HOME", "OPENAI_API_KEY"]), (("resources", RESOURCE, "units"), 2),
            (("resources", RESOURCE, "windows"), []), (("groups", GROUP, "billing"), "credit"),
            (("groups", GROUP, "limit"), 2), (("groups", GROUP, "slots"), 2), (("resources", RESOURCE, "probe"), False),
            (("resources", RESOURCE, "command"), self.cmd + ["--extra"]), (("resources", RESOURCE, "host"), "another"),
            (("resources", RESOURCE, "target"), {"kind": "hosted_session", "provider": "claude"}),
            (("actions", "reader"), {"writer": "elsewhere", "readers": [RESOURCE]}),
            (("resources", "second"), {"group": GROUP}),
            (("collectors", "main", "command"), ["changed"]),
            (("windows", WINDOW, "kind"), "monthly"), (("collectors",), {}),
        ):
            cfg = copy.deepcopy(self.config)
            section = cfg
            for k in path[:-1]:
                section = section[k]
            section[path[-1]] = replacement
            if path[-1] == "windows":
                cfg["groups"][GROUP]["windows"] = []
            self.pool.write_bytes(hosted.canonical(cfg))
            with self.subTest(path=path), patch.object(sys, "argv", self.cmd[3:]), self.assertRaises(hosted.Stop):
                hosted.route(self.args, key)

    def test_torn_receipts_never_release_or_return_text(self):
        root = hosted.location(self.args.pool)
        self.assertEqual(hosted.status(self.args)["status"], "not_started")
        root.mkdir(mode=0o700)
        intent = root / (self.key + ".intent.json")
        done = root / (self.key + ".verified.json")
        claim = dict(version=1, plan_sha256=self.key, challenge="alias-3", at=NOW)
        hosted.once(intent, claim)
        with self.assertRaises(FileExistsError):
            hosted.once(intent, claim)
        self.assertEqual(hosted.status(self.args)["status"], "held")
        digest = hosted.sha(json.dumps(PACKET, separators=(",", ":")).encode())
        hosted.once(done, dict(**claim, packet=PACKET, case_sha256=digest))
        self.args.out = str(self.root / "out.json")
        self.assertEqual(hosted.status(self.args)["status"], "verified")
        self.assertEqual(json.loads(Path(self.args.out).read_bytes()), PACKET)
        with self.assertRaises(FileExistsError):
            hosted.status(self.args)
        self.args.out = str(self.state / "capacity.json")
        with self.assertRaises(hosted.Stop):
            hosted.status(self.args)
        for raw in (b"", b"PRIVATE_ERROR", hosted.canonical(dict(**claim, packet=PACKET, case_sha256=self.key))):
            done.write_bytes(raw)
            status = hosted.status(self.args)
            self.assertEqual(status["status"], "held")
            self.assertNotIn("PRIVATE", str(status))
            self.assertFalse(Path(self.args.out).exists())

    def test_export_never_enters_the_state_of_any_project(self):
        other = self.root / "other" / ".spool"
        (other / "hosted").mkdir(mode=0o700, parents=True)
        for path in (other / "capacity.json", other / "hosted" / (self.key + ".intent.json"),
                     other.parent / ".SPOOL" / "capacity.json", self.root / ".SPOOL" / "capacity.json"):
            self.args.out = str(path)
            with self.subTest(path=path), self.assertRaisesRegex(hosted.Stop, "unsafe_output"):
                hosted.export(self.args, PACKET)
            self.assertFalse(path.exists())
        # A file beside the selected pool is not part of its state.
        self.args.pool = str(other / "pool.json")
        self.args.out = str(other / "packet.json")
        hosted.export(self.args, PACKET)
        self.assertEqual(json.loads(Path(self.args.out).read_bytes()), PACKET)

    def test_repeated_review_says_it_is_already_reviewed(self):
        args = SimpleNamespace(**dict(vars(self.args), operation="review", authorized_target=True,
                                      isolated_environment=True, subscription_approved=True))
        root = hosted.location(args.pool)
        root.mkdir(mode=0o700)
        receipt = root / (self.key + ".review.json")
        hosted.once(receipt, dict(version=1))
        saved = receipt.read_bytes()
        with patch.object(hosted, "picker") as picker:
            with self.assertRaisesRegex(hosted.Stop, "already_reviewed"):
                hosted.authorize(args, self.key, None, self.root, 1)
            args.subscription_approved = False
            with self.assertRaisesRegex(hosted.Stop, "review_required"):
                hosted.authorize(args, self.key, None, self.root, 1)
            picker.assert_not_called()
        self.assertEqual(receipt.read_bytes(), saved)

    def test_attempted_plan_is_not_rebuilt_by_later_probes(self):
        args = SimpleNamespace(**dict(vars(self.args), probe=True, live=True, isolated_environment=True))
        _, _, meter_key = hosted.meter(args, self.config)
        planned = (dict(meter_sha256=meter_key), self.key, None, None, None)
        root = hosted.location(args.pool)
        root.mkdir(mode=0o700)
        with patch.object(sys, "argv", self.cmd[3:] + ["--probe"]), patch.object(hosted, "authorize"), \
                patch.object(hosted, "plan", return_value=planned) as build:
            self.assertEqual(hosted.worker(args, self.root)["state"], "available")
            self.assertEqual(build.call_count, 1)
            for suffix in (".intent.json", ".verified.json"):
                receipt = root / (self.key + suffix)
                hosted.once(receipt, {})
                for _ in range(3):
                    with self.assertRaisesRegex(hosted.Stop, "already_attempted"):
                        hosted.worker(args, self.root)
                receipt.unlink()
            self.assertEqual(build.call_count, 1)

    def test_unreviewed_plan_is_not_rebuilt_by_probes(self):
        args = SimpleNamespace(**dict(vars(self.args), operation="worker", probe=True, live=True,
                                      isolated_environment=True, spool=str(self.root / "spool"),
                                      expires_at=int(hosted.time.time()) + 3600))
        case = dict(id="alias-3", prompt="public")
        with patch.object(hosted, "executable", return_value=self.pool), \
                patch.object(hosted, "codex_binary", return_value=self.pool), \
                patch.object(hosted, "describe", return_value=dict(supported=True)) as describe, \
                patch.object(hosted, "public_case", return_value=case) as catalog, \
                patch.object(hosted, "fingerprint", return_value=self.key) as fingerprint:
            for _ in range(3):
                with self.assertRaisesRegex(hosted.Stop, "review_required"):
                    hosted.worker(args, self.root)
            self.assertEqual([m.call_count for m in (describe, catalog, fingerprint)], [0, 0, 0])
            root = hosted.location(args.pool)
            root.mkdir(mode=0o700)
            hosted.once(root / (self.key + ".review.json"), {})
            # A receipt lets the plan be rebuilt. This one has another key.
            with self.assertRaisesRegex(hosted.Stop, "review_required"):
                hosted.worker(args, self.root)
            self.assertEqual(describe.call_count, 1)

    def test_reviewed_plan_is_not_rebuilt_by_repeated_review(self):
        args = SimpleNamespace(**dict(vars(self.args), operation="review", spool=str(self.root / "spool"),
                                      expires_at=int(hosted.time.time()) + 3600))
        root = hosted.location(args.pool)
        root.mkdir(mode=0o700)
        hosted.once(root / (self.key + ".review.json"), {})
        with patch.object(hosted, "executable", return_value=self.pool), \
                patch.object(hosted, "codex_binary", return_value=self.pool), \
                patch.object(hosted, "describe", return_value=dict(supported=True)) as describe, \
                patch.object(hosted, "public_case", return_value=dict(id="alias-3", prompt="public")) as catalog, \
                patch.object(hosted, "fingerprint", return_value=self.key) as fingerprint:
            with self.assertRaisesRegex(hosted.Stop, "already_reviewed"):
                hosted.plan(args, self.root, hosted.time.monotonic() + 5)
            self.assertEqual([m.call_count for m in (describe, catalog, fingerprint)], [0, 0, 0])

    def test_expired_plan_probe_reports_unavailable(self):
        argv = ["hosted.py", "worker", "--pool", str(self.pool), "--spool", str(self.root / "spool"),
                "--resource", RESOURCE, "--window", WINDOW, "--challenge", "alias-3",
                "--model", MODEL, "--environment", ENV, "--expect-plan", self.key,
                "--expires-at", "1", "--isolated-environment", "--live", "--probe"]
        out = io.StringIO()
        with patch.object(sys, "argv", argv), redirect_stdout(out):
            self.assertEqual(hosted.main(), 0)
        self.assertEqual(json.loads(out.getvalue()),
                         dict(version=1, state="unavailable", evidence="worker_unavailable"))

    def test_failed_cleanup_keeps_a_finished_answer(self):
        class Busy(tempfile.TemporaryDirectory):
            def __exit__(self, *exc):
                super().__exit__(*exc)
                raise OSError("PRIVATE")

        argv = ["hosted.py", "worker", "--pool", str(self.pool), "--spool", str(self.root / "spool"),
                "--resource", RESOURCE, "--window", WINDOW, "--challenge", "alias-3",
                "--model", MODEL, "--environment", ENV, "--expect-plan", self.key,
                "--expires-at", "1", "--isolated-environment", "--live"]
        answer = dict(brief="public", edits={"case-alias-3.json": "[1,2,3,6]\n"})
        uncertain = dict(version=1, status="uncertain", stage="transport")
        for effect, code, expected in (([answer], 0, answer), (hosted.Stop("deadline"), 70, uncertain)):
            out = io.StringIO()
            with self.subTest(code=code), patch.object(sys, "argv", argv), redirect_stdout(out), \
                    patch.object(hosted.tempfile, "TemporaryDirectory", Busy), \
                    patch.object(hosted, "worker", side_effect=effect):
                self.assertEqual(hosted.main(), code)
                self.assertEqual(json.loads(out.getvalue()), expected)

    def test_missing_git_is_found_before_the_plan_is_spent(self):
        _, _, meter_key = hosted.meter(self.args, self.config)
        preview = dict(meter_sha256=meter_key, prompt="public", codex_sha256=self.key, spool_sha256=self.key,
                       expires_at=int(hosted.time.time()) + 3600)
        planned = (preview, self.key, dict(id="alias-3"), None, None)
        root = hosted.location(self.args.pool)
        root.mkdir(mode=0o700)
        usage = hosted.canonical(dict(pool_sha256=self.key))
        for probe in (True, False):
            args = SimpleNamespace(**dict(vars(self.args), probe=probe, live=True, isolated_environment=True))
            cwd = self.root / ("probe" if probe else "live")
            cwd.mkdir()
            with self.subTest(probe=probe), \
                    patch.object(sys, "argv", self.cmd[3:] + ["--probe"] * probe), \
                    patch.object(sys, "stdin", SimpleNamespace(buffer=io.BytesIO(b"{}"))), \
                    patch.object(hosted, "plan", return_value=planned), patch.object(hosted, "authorize"), \
                    patch.object(hosted, "request", return_value="case-alias-3.json"), \
                    patch.object(hosted, "reservation"), patch.object(hosted, "command", return_value=usage), \
                    patch.object(hosted, "fingerprint", return_value=self.key), \
                    patch.object(hosted, "executable", side_effect=hosted.Stop("cli_unavailable")):
                with self.assertRaisesRegex(hosted.Stop, "cli_unavailable"):
                    hosted.worker(args, cwd)
                self.assertFalse((root / (self.key + ".intent.json")).exists())

    def test_slow_preparation_does_not_spend_the_plan(self, data=b"{}", late=126):
        _, _, meter_key = hosted.meter(self.args, self.config)
        preview = dict(meter_sha256=meter_key, prompt="public", codex_sha256=self.key, spool_sha256=self.key,
                       expires_at=int(hosted.time.time()) + 3600)
        planned = (preview, self.key, dict(id="alias-3"), None, None)
        root = hosted.location(self.args.pool)
        root.mkdir(mode=0o700)
        usage = hosted.canonical(dict(pool_sha256=self.key))
        args = SimpleNamespace(**dict(vars(self.args), live=True, isolated_environment=True))
        # The worker starts at 0. By default its turn would have to end by 125.
        with patch.object(sys, "argv", self.cmd[3:]), \
                patch.object(sys, "stdin", SimpleNamespace(buffer=io.BytesIO(data))), \
                patch.object(hosted, "plan", return_value=planned), patch.object(hosted, "authorize"), \
                patch.object(hosted, "request", return_value="case-alias-3.json"), \
                patch.object(hosted, "reservation"), patch.object(hosted, "command", return_value=usage), \
                patch.object(hosted, "repository", return_value=self.root), \
                patch.object(hosted, "fingerprint", return_value=self.key), \
                patch.object(hosted, "answer", side_effect=hosted.Stop("answer_called")) as answer, \
                patch.object(hosted.time, "monotonic", side_effect=[0, late]):
            with self.assertRaisesRegex(hosted.Stop, "deadline"):
                hosted.worker(args, self.root)
            answer.assert_not_called()
        self.assertFalse((root / (self.key + ".intent.json")).exists())

    def test_short_call_does_not_spend_the_plan(self):
        # The caller allows 60 seconds, so the turn would have to end by 55.
        self.test_slow_preparation_does_not_spend_the_plan(b'{"timeout_ms":60000}', 56)

    def test_dedicated_pool_copies_all_shared_windows_and_no_unrelated_routes(self):
        cfg = pool(["PRIVATE"])
        cfg["windows"]["weekly"] = dict(cfg["windows"][WINDOW], limit=800)
        cfg["collectors"]["main"]["windows"].append("weekly")
        cfg["windows"]["unrelated"] = dict(cfg["windows"][WINDOW])
        cfg["collectors"]["other"] = dict(command=["PRIVATE_METER"], windows=["unrelated"])
        self.pool.write_bytes(hosted.canonical(cfg))
        args = SimpleNamespace(**vars(self.args))
        args.resource = "fresh"
        args.operation = "plan"
        args.spool = str(self.root / "spool")
        args.out = str(self.root / "secondary.json")
        scoped = hosted.dedicated_pool(args, self.key, NOW)
        self.assertEqual(set(scoped["resources"]), {"fresh"})
        self.assertEqual(set(scoped["collectors"]), {"main"})
        self.assertEqual(scoped["groups"]["fresh"]["windows"], [WINDOW, "weekly"])
        self.assertNotIn("PRIVATE", str(scoped))
        self.assertEqual(hosted.meter(args, cfg), hosted.meter(args, scoped))
        args.out = str(self.root / "different" / "pool.json")
        with self.assertRaisesRegex(hosted.Stop, "unsafe_output"):
            hosted.destination(args)

    def test_inventory_resolves_codex_binary_once(self):
        args = SimpleNamespace(model=MODEL, environment=None)
        with patch.object(hosted, "codex_binary", return_value=self.pool) as codex, \
                patch.object(hosted, "executable", side_effect=hosted.Stop("cli_unavailable")), \
                patch.object(hosted, "describe", return_value=dict(supported=True)), \
                patch.object(hosted, "picker", return_value=(True, None)) as picker:
            report = hosted.inventory(args)
        self.assertTrue(report["providers"]["codex"]["model_listed"])
        self.assertEqual(codex.call_count, 1)
        self.assertEqual(picker.call_args.args[0], self.pool)


@unittest.skipIf(os.name == "nt", "POSIX shebang fixtures")
class Process(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.home = self.root / "home"
        self.home.mkdir()
        self.pool = self.root / "pool.json"
        self.script = str(Path(hosted.__file__).resolve())
        self.launch = [sys.executable, "-I", "-S", self.script]
        for name in ("codex", "claude", "devin"):
            path = self.bin / name
            path.write_text(f"#!{sys.executable} -I\n" + FAKE)
            path.chmod(0o700)
        if shutil.which("git"):
            (self.bin / "git").symlink_to(shutil.which("git"))
        # No inherited PATH entries or provider credentials. Only synthetic
        # stand-ins can be reached, even if a fixture is missing.
        self.env = dict(HOME=str(self.home), PATH=str(self.bin), OPENAI_API_KEY="PRIVATE",
                        CODEX_HOME="PRIVATE", GIT_DIR="PRIVATE", SSH_AUTH_SOCK="PRIVATE")

    def invoke(self, argv, ok=True):
        ret = subprocess.run(argv, cwd=self.root, env=self.env, input=b"", capture_output=True, timeout=16)
        self.assertNotIn(b"PRIVATE", ret.stdout + ret.stderr)
        self.assertNotIn(ENV.encode(), ret.stdout + ret.stderr)
        if ok:
            self.assertEqual(ret.returncode, 0, ret.stdout[:500] + ret.stderr[:500])
        return ret

    def test_inventory_never_infers_entitlement(self):
        command = self.launch + ["inventory", "--json", "--environment", ENV]
        reply = json.loads(self.invoke(command).stdout)
        self.assertEqual(reply["billing"], "unknown")
        providers = reply["providers"]
        self.assertIsNone(providers["codex"]["saved_environment_count"])
        self.assertFalse(providers["codex"]["environment_verified"])
        self.assertTrue(providers["codex"]["supported"])
        for name in ("claude", "devin"):
            self.assertTrue(providers[name]["cloud"])
            self.assertFalse(providers[name]["supported"])
        self.assertFalse((self.bin / "picker").exists())
        for model in (MODEL, "gpt-9"):
            result = json.loads(self.invoke(command + ["--model", model]).stdout)
            self.assertIs(result["providers"]["codex"]["model_listed"], model == MODEL)
        self.assertFalse((self.bin / "calls").exists())

    @unittest.skipUnless(ENGINE, "set SPOOL_BIN to a built Spool CLI for full offline replay")
    def test_integrated_ledger_and_provider(self):
        self.exercise(False)

    @unittest.skipUnless(ENGINE, "set SPOOL_BIN to a built Spool CLI for interrupted dispatch")
    def test_interrupted_keeps_receipt(self):
        self.exercise(True)

    def exercise(self, interrupt):
        engine = str(Path(ENGINE).resolve(strict=True))
        rows = json.loads(self.invoke([engine, "community", "list"]).stdout)["challenges"]
        challenge = next(row["id"] for row in rows if row["status"] == "open")
        case = json.loads(self.invoke([engine, "community", "demo", challenge]).stdout)
        packet = dict(version=1, challenge=challenge, values=case["values"])
        (self.bin / "case.json").write_text(json.dumps(packet))
        task = self.root / "mission"
        draft = self.root / "private-hosted.json"
        setup = [engine, "--pool", draft]
        args = ["--pool", str(self.pool), "--spool", engine, "--resource", RESOURCE, "--window", WINDOW,
                "--challenge", challenge, "--model", MODEL, "--environment", ENV]
        cfg = pool(["pending"])
        for k in ("resources", "groups", "actions"):
            cfg[k] = {}
        self.pool.write_bytes(hosted.canonical(cfg))
        original = self.pool.read_bytes()
        plan = json.loads(self.invoke(self.launch + ["plan", *args, "--out", draft]).stdout)
        self.assertFalse((self.bin / "picker").exists())
        self.assertEqual(plan["ledger_units"], 1)
        proof = ["--expect-plan", plan["plan_sha256"]]
        self.assertEqual(self.pool.read_bytes(), original)
        args[1] = str(draft)
        cfg = json.loads(draft.read_bytes())
        self.assertEqual(cfg["resources"][RESOURCE]["target"], hosted.TARGET)
        worker = cfg["resources"][RESOURCE]["command"]
        cfg["resources"][RESOURCE]["windows"] = [WINDOW]  # Shared at both scopes, charged once.
        draft.write_bytes(hosted.canonical(cfg))
        status = self.launch + ["status", "--pool", str(draft), *proof]
        self.assertEqual(json.loads(self.invoke(status).stdout)["status"], "not_started")
        self.assertEqual(json.loads(self.invoke(worker + ["--probe"]).stdout)["state"], "unknown")
        review = self.launch + ["review", *args, *proof, "--expires-at", str(plan["expires_at"]),
                                "--isolated-environment", "--authorized-target", "--subscription-approved"]
        self.assertEqual(json.loads(self.invoke(review).stdout)["status"], "reviewed")
        if not interrupt:
            for marker in ("switch", "absent", "api"):
                (self.bin / marker).touch()
                result = json.loads(self.invoke(worker + ["--probe"]).stdout)
                self.assertEqual(result, dict(version=1, state="unknown", evidence="inventory_unknown"))
                (self.bin / marker).unlink()
        self.assertEqual(json.loads(self.invoke(worker + ["--probe"]).stdout),
                         dict(version=1, state="available", evidence="worker_ready", billing_class="subscription",
                              target=hosted.TARGET))
        self.assertNotEqual(self.invoke(worker, ok=False).returncode, 0)
        self.assertFalse((self.bin / "calls").exists())
        if interrupt:
            (self.bin / "fail").touch()
        self.invoke(setup + ["community", "prepare", challenge, task, "--budget", "1"])
        mission = json.loads((task / "mission.json").read_bytes())
        mission["allow_resources"] = [RESOURCE]
        (task / "mission.json").write_bytes(hosted.canonical(mission))
        run = setup + ["run", task / "mission.json", "--live", "--all-in", "--refresh", "--id", "proof"]
        ret = self.invoke(run, ok=not interrupt)
        ledger = json.loads((self.root / ".spool/capacity.json").read_bytes())
        receipt = json.loads(self.invoke(status).stdout)
        self.assertEqual(receipt["status"], "held" if interrupt else "verified", ret.stdout[:500] + ret.stderr[:500])
        self.assertEqual(ledger["spent"][GROUP], 1)
        self.assertEqual(ledger["usage"][WINDOW]["used"], 1)
        self.assertEqual("proof" in ledger["pending"], interrupt)
        self.assertEqual(json.loads(self.invoke(worker + ["--probe"]).stdout)["state"], "unavailable")
        self.assertEqual((self.bin / "calls").read_text(), "called\n")
        for path in (self.root / ".spool/hosted").iterdir():
            self.assertNotIn(b"PRIVATE", path.read_bytes())
            self.assertNotIn(ENV.encode(), path.read_bytes())
            self.assertNotIn(plan["prompt"].encode(), path.read_bytes())
        if not interrupt:
            result = json.loads(ret.stdout)
            self.assertEqual(result["status"], "verified")
            self.invoke(status + ["--out", self.root / "packet.json"])
            self.assertEqual(json.loads((self.root / "packet.json").read_bytes()), packet)


if __name__ == "__main__":
    unittest.main()
