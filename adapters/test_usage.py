"""Exercise the public filter as a pipe with synthetic provider data only."""

import contextlib
from datetime import datetime, timezone
import io
import json
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import threading
import time
import together
import unittest
from unittest.mock import Mock, patch

import usage

FILTER = Path(__file__).with_name("usage.py")
RESET = int(time.time()) + 7200
STAMP = datetime.fromtimestamp(RESET, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
PRIVATE = "PRIVATE_PROVIDER_VALUE"
CLAUDE = ("claude", "--map", "five_hour=short")
CODEX = ("codex", "--map", "primary=short")
CODEX_INVENTORY = ("codex", "--inventory", "--limit-id", "codex")
GOOGLE = ("antigravity", "--map", "bucket=short")
AGY = ("agy", "--group", "Gemini Models", "--map", "5h=short")
INVENTORY = ("agy", "--inventory")
LATE = "The CLI did not answer before the deadline. Check that it is online and signed in."
NO_READING = ("The CLI stopped or sent no usable reading. Check that it is signed in and up "
              "to date.")
NO_GROUP = ("The configured agy group is not in the usage report. Pipe the same "
            "snapshot into usage.py agy --inventory to list the exact group names.")
NO_BUCKET = ("The Codex usage report lacks the selected limit bucket. Check --limit-id "
             "and that Codex is signed in to the right plan.")
TWO_LIMITS = ("Your plan has a second limit. Start over in a new folder with codex-dual in "
              "place of codex.")
ONE_LIMIT = ("Your plan has only one limit. Start over in a new folder with codex in place "
             "of codex-dual.")
# usage.py prints this and exits when main() raises. Kept here so a direct call
# still produces the same stderr the process would.
OBSERVATION = "No observation. Check the snapshot, mappings and reset times with --help."
ARGUMENTS = "No observation. The command line is invalid. Check it with --help."
_DIRECT = threading.Lock()


def agy():
    groups = [
        {
            "name": "Other",
            "buckets": [{"window": "5h", "remaining_fraction": 1, "reset_time": STAMP}],
        },
        {
            "name": "Gemini Models",
            "buckets": [
                {
                    "id": PRIVATE,
                    "window": "weekly",
                    "remaining_fraction": 0.01,
                    "reset_time": STAMP,
                },
                {"window": "5h", "remaining_fraction": 0.98765, "reset_time": STAMP},
            ],
        },
    ]
    return {
        "status": "SUCCESS",
        "num_turns": 0,
        "command": {"name": "usage", "data": {"groups": groups}},
        "session_id": PRIVATE,
    }


class UsageTests(unittest.TestCase):
    def setUp(self):
        self.env = {}

    def invoke(self, data, *args):
        raw = data if isinstance(data, bytes) else json.dumps(data).encode()
        # A fetch arms a deadline and launches a CLI, so it has to be a process.
        if "--fetch" in args:
            return subprocess.run(
                [sys.executable, "-I", "-B", "-S", FILTER, *args],
                input=raw,
                env=self.env,
                capture_output=True,
                timeout=5,
            )
        out = io.BytesIO()
        err = io.StringIO()
        stdout = io.TextIOWrapper(out, encoding="utf-8", write_through=True)
        code = 0
        with _DIRECT:
            with (
                patch.object(sys, "argv", [str(FILTER), *args]),
                patch.object(sys, "stdin", io.TextIOWrapper(io.BytesIO(raw), encoding="utf-8")),
                contextlib.redirect_stdout(stdout),
                contextlib.redirect_stderr(err),
            ):
                try:
                    usage.main()
                except usage.Reason as why:
                    code = usage.refuse(why)
                except usage.Arguments:
                    print(ARGUMENTS, file=sys.stderr)
                    code = 1
                except Exception:
                    print(OBSERVATION, file=sys.stderr)
                    code = 1
            stdout.flush()
            payload, message = out.getvalue(), err.getvalue().encode()
        stdout.detach()
        return subprocess.CompletedProcess([str(FILTER), *args], code, payload, message)

    def check(self, data, *args, **bps):
        before = int(time.time())
        result = self.invoke(data, *args)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertNotIn(PRIVATE.encode(), result.stdout)
        output = json.loads(result.stdout)
        stamp = output.pop("observed_at")
        self.assertIs(type(stamp), int)
        self.assertLessEqual(before, stamp)
        self.assertLessEqual(stamp, int(time.time()))
        windows = {k: {"remaining_bps": v, "reset_at": RESET} for k, v in bps.items()}
        self.assertEqual(output, {"version": 1, "windows": windows})

    def reject(self, data, *args, why=None):
        result = self.invoke(data, *args)
        self.assertNotEqual(result.returncode, 0)
        if why is None:
            self.assertEqual(result.stdout, b"")
        else:
            self.assertEqual(json.loads(result.stdout), {"version": 1, "reason": why})
        self.assertNotIn(PRIVATE.encode(), result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)
        return result.returncode

    def fake_cli(self, name, code):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        home = Path(temp.name)
        program = home / "fake.py"
        program.write_text(
            """import json, os, sys, time
from pathlib import Path
home = Path(os.environ["HOME"])
assert os.environ["PATH"] == str(home)
assert not any(key in os.environ for key in ("OPENAI_API_KEY", "CODEX_HOME", "SSH_AUTH_SOCK"))
assert not list(Path.cwd().iterdir())
assert not sys.stdin.isatty()
(home / "called").write_text(str(Path.cwd()))
print("PRIVATE_PROVIDER_VALUE", file=sys.stderr)
"""
            + code
        )
        shim = home / name
        cmd = shlex.join([sys.executable, "-I", "-S", "-B", str(program)])
        shim.write_text(f'#!/bin/sh\nexec {cmd} "$@"\n')
        shim.chmod(0o700)
        self.env = dict(
            HOME=temp.name,
            PATH=temp.name,
            OPENAI_API_KEY=PRIVATE,
            CODEX_HOME=PRIVATE,
            SSH_AUTH_SOCK=PRIVATE,
        )
        return home

    def test_fetch_codex_sends_only_read_protocol_and_shuts_down(self):
        report = {
            "rateLimitsByLimitId": {"codex": {"primary": {"usedPercent": 55, "resetsAt": RESET}}}
        }
        home = self.fake_cli(
            "codex",
            """
assert sys.argv[1:] == ["app-server"]
request = json.loads(input())
assert request["id"] == 1 and request["method"] == "initialize"
assert request["params"]["clientInfo"]["name"] == "spool"
print(json.dumps({"id":1, "result":{}}), flush=True)
assert json.loads(input()) == {"method":"initialized"}
assert json.loads(input()) == {"method":"account/rateLimits/read","id":2,"params":{}}
print(json.dumps({"method":"notification","params":"PRIVATE_PROVIDER_VALUE"}))
print(json.dumps({"id":2,"result":%r}), flush=True)
assert sys.stdin.read() == ""
(home / "finished").touch()
"""
            % report,
        )
        self.check(PRIVATE, *CODEX, "--limit-id", "codex", "--fetch", short=4500)
        self.assertEqual(
            self.codex_inventory(PRIVATE, "--fetch"),
            {"recommended_track": "codex", "primary": {"remaining_bps": 4500, "reset_at": RESET}},
        )
        self.assertTrue((home / "finished").is_file())
        self.assertFalse(Path((home / "called").read_text()).exists())

    def test_the_models_of_codex_come_along_only_when_asked_for(self):
        report = {"rateLimitsByLimitId": {"codex": {"primary": {"usedPercent": 55, "resetsAt": RESET}}}}
        row = lambda name, first: dict(id=name, model=name, displayName="PRIVATE", isDefault=first,
                                       defaultReasoningEffort="medium", defaultServiceTier="priority" if first else None,
                                       supportedReasoningEfforts=[dict(reasoningEffort=level, description="PRIVATE") for level in ("low", "max", "ultra", "persistent")],
                                       serviceTiers=[dict(id="priority", name="Fast", description="PRIVATE")])
        models = {"data": [row("gpt-6.2-sol", False), row("gpt-6.3-astra", True)]}
        answer = """
json.loads(input())
print(json.dumps({"id":1, "result":{}}), flush=True)
input(); input()
print(json.dumps({"id":2,"result":%r}), flush=True)
asked = sys.stdin.readline()
if asked:
    assert json.loads(asked) == {"method":"model/list","id":3,"params":{"modelProvider":"openai"}}
    print(json.dumps(%r), flush=True)
"""
        self.fake_cli("codex", answer % (report, {"id": 3, "result": models}))
        args = (PRIVATE, *CODEX, "--limit-id", "codex", "--fetch")
        self.check(*args, short=4500)
        self.env["SPOOL_MODELS"] = "1"
        # Ultra is max with helpers, and Spool's worker lets Codex start none.
        efforts = {"effort": "medium", "efforts": ["low", "max"]}
        other = {"model": "gpt-6.2-sol", "fast": False, "faster": True, "place": 0, **efforts}
        new = {"model": "gpt-6.3-astra", "fast": True, "faster": False, "place": 1, **efforts}
        said = json.loads(self.invoke(*args).stdout)
        self.assertEqual(said["models"], {"codex": {"gpt-6.2-sol": other, "gpt-6.3-astra": new, "default": new}})
        # An older Codex has no such list. Its limits still count.
        self.fake_cli("codex", answer % (report, {"id": 3, "error": {"message": PRIVATE}}))
        self.env["SPOOL_MODELS"] = "1"
        self.check(*args, short=4500)
        # Unsafe model or effort names are dropped without leaking earlier rows.
        valid = row("gpt-6.3-astra", True)
        for bad in (
            dict(valid, model="--config=" + PRIVATE),
            dict(valid, defaultReasoningEffort="medium\n" + PRIVATE),
            dict(valid, supportedReasoningEfforts=[{"reasoningEffort": "--flag"}]),
        ):
            self.fake_cli("codex", answer % (report, {"id": 3, "result": {"data": [valid, bad]}}))
            self.env["SPOOL_MODELS"] = "1"
            self.check(*args, short=4500)
        # A non-default model may omit isDefault without dropping the list.
        omitted = dict(row("gpt-6.2-sol", False))
        del omitted["isDefault"]
        self.fake_cli("codex", answer % (report, {"id": 3, "result": {"data": [omitted, valid]}}))
        self.env["SPOOL_MODELS"] = "1"
        said = json.loads(self.invoke(*args).stdout)
        self.assertEqual(said["models"], {"codex": {"gpt-6.2-sol": other, "gpt-6.3-astra": new, "default": new}})

    def test_another_codex_bucket_never_carries_the_models(self):
        report = {"rateLimitsByLimitId": {"other": {"primary": {"usedPercent": 55, "resetsAt": RESET}}}}
        row = {"model": "gpt-6.3-astra", "isDefault": True, "defaultReasoningEffort": "medium"}
        self.fake_cli("codex", """
input()
print(json.dumps({"id":1, "result":{}}), flush=True)
input(); input()
print(json.dumps({"id":2,"result":%r}), flush=True)
if sys.stdin.readline():
    print(json.dumps({"id":3,"result":{"data":[%r]}}), flush=True)
""" % (report, row))
        self.env["SPOOL_MODELS"] = "1"
        self.check(PRIVATE, *CODEX, "--limit-id", "other", "--fetch", short=4500)

    def test_another_default_bucket_never_carries_the_models(self):
        report = {"rateLimits": {"limitId": "other", "primary": {"usedPercent": 55, "resetsAt": RESET}}}
        row = {"model": "gpt-6.3-astra", "isDefault": True, "defaultReasoningEffort": "medium",
               "supportedReasoningEfforts": [{"reasoningEffort": "medium"}]}
        home = self.fake_cli(
            "codex",
            """
input()
print(json.dumps({"id":1, "result":{}}), flush=True)
input(); input()
print(json.dumps({"id":2,"result":%r}), flush=True)
if sys.stdin.readline():
    (home / "models").touch()
    print(json.dumps({"id":3,"result":{"data":[%r]}}), flush=True)
"""
            % (report, row),
        )
        self.env["SPOOL_MODELS"] = "1"
        self.check(PRIVATE, *CODEX, "--fetch", short=4500)
        self.assertFalse((home / "models").exists())

    def test_what_is_left_of_metas_plan_is_asked_for_without_a_prompt(self):
        # The frames follow the protocol that Meta publishes. Nobody here has an account.
        used = {"observedAtMs": int(time.time()) * 1000 + 900, "tier": PRIVATE,
                "window": {"usedPercent": 37, "resetsAtMs": RESET * 1000 + 5, "windowDurationMins": 300},
                "weekly": {"usedPercent": 104, "resetsAtMs": RESET * 1000}}
        answer = """
assert sys.argv[1:] == ["serve"]
hello = json.loads(input())
assert hello == {"jsonrpc":"2.0","id":1,"method":"initialize","params":{
    "clientInfo":{"name":"spool","version":"1"},"capabilities":{"experimentalApi":True}}}
print(json.dumps({"jsonrpc":"2.0","id":1,"result":{"museHome":"PRIVATE_PROVIDER_VALUE"}}), flush=True)
assert json.loads(input()) == {"jsonrpc":"2.0","method":"initialized"}
assert json.loads(input()) == {"jsonrpc":"2.0","id":2,"method":"usage/refresh","params":{}}
print(json.dumps({"jsonrpc":"2.0","method":"usage/changed","params":{}}))
print(json.dumps({"jsonrpc":"2.0","id":2,**%r}), flush=True)
"""
        args = (PRIVATE, "muse", "--map", "window=short", "--map", "weekly=week", "--fetch")
        self.fake_cli("muse", answer % {"result": {"usage": used, "tierName": PRIVATE}})
        self.check(*args, short=6300, week=0)
        for silent in ({"result": {}}, {"error": {"code": -32081, "message": PRIVATE}}):
            self.fake_cli("muse", answer % silent)
            self.reject(*args, why=NO_READING if "error" in silent else None)
        # An old count says so itself, and Spool then waits for a newer one.
        self.fake_cli("muse", answer % {"result": {"usage": {**used, "observedAtMs": 1_700_000_000_000}}})
        self.assertEqual(json.loads(self.invoke(*args).stdout)["observed_at"], 1_700_000_000)

    def test_muse_disabled_window_never_authorizes_work(self):
        args = ("muse", "--map", "window=short")
        window = {"usedPercent": 0, "resetsAtMs": RESET * 1000}
        for disabled in (True, "false", 0, None):
            with self.subTest(disabled=disabled):
                self.reject({"usage": {"observedAtMs": int(time.time()) * 1000,
                                       "window": dict(window, disabled=disabled)}}, *args)
        self.check({"usage": {"observedAtMs": int(time.time()) * 1000,
                              "window": dict(window, disabled=False)}}, *args, short=10000)

    def test_muse_disabled_report_never_authorizes_work(self):
        args = ("muse", "--map", "window=short")
        report = {"observedAtMs": int(time.time()) * 1000,
                  "window": {"usedPercent": 0, "resetsAtMs": RESET * 1000}}
        for disabled in (True, "false", 0, None):
            with self.subTest(disabled=disabled):
                self.reject({"usage": dict(report, disabled=disabled)}, *args)
        self.check({"usage": dict(report, disabled=False)}, *args, short=10000)

    def test_muse_reads_each_observation_timestamp_once(self):
        reads = []

        class Report(dict):
            def __getitem__(self, key):
                if key == "observedAtMs":
                    reads.append(key)
                return super().__getitem__(key)

        for _ in range(64):
            data = {"usage": Report(
                observedAtMs=(RESET - 60) * 1000,
                window={"usedPercent": 37, "resetsAtMs": RESET * 1000},
            )}
            result = usage.normalize(data, "muse", {"window": "short"}, None, None, RESET - 60)
            self.assertEqual(result["observed_at"], RESET - 60)
            self.assertEqual(result["windows"]["short"],
                             {"remaining_bps": 6300, "reset_at": RESET})
        self.assertEqual(len(reads), 64)

    def test_muse_reads_each_window_field_once(self):
        reads = []

        class Window(dict):
            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        window = Window(usedPercent=37, resetsAtMs=RESET * 1000)
        data = {"usage": {"observedAtMs": (RESET - 60) * 1000, "window": window}}
        result = usage.normalize(data, "muse", {"window": "short"}, None, None, RESET - 60)
        self.assertEqual(result["windows"]["short"], {"remaining_bps": 6300, "reset_at": RESET})
        self.assertEqual(reads, ["usedPercent", "resetsAtMs"])

    def test_muse_rejects_expired_resets_and_non_positive_observation_times(self):
        args = ("muse", "--map", "window=short")
        fresh = {"usedPercent": 37, "resetsAtMs": RESET * 1000}
        expired = {"usedPercent": 37, "resetsAtMs": 1_700_000_060_000}
        for bad in (
            {"observedAtMs": 1_700_000_000_000, "window": expired},
            {"observedAtMs": (int(time.time()) + 10) * 1000, "window": fresh},
            {"observedAtMs": 0, "window": fresh},
            {"observedAtMs": 999, "window": fresh},
            {"observedAtMs": -1000, "window": {"usedPercent": 37, "resetsAtMs": 0}},
        ):
            self.reject({"usage": bad}, *args)

    def test_disabled_snapshots_never_authorize_work(self):
        cases = (
            (CLAUDE, {"rate_limits": {"five_hour": {
                "used_percentage": 0, "resets_at": RESET}}}),
            (GOOGLE, {"quota": {"bucket": {
                "remaining_fraction": 1, "reset_time": STAMP}}}),
            (("muse", "--map", "window=short"), {"usage": {
                "observedAtMs": int(time.time()) * 1000,
                "window": {"usedPercent": 0, "resetsAtMs": RESET * 1000}}}),
        )
        for args, data in cases:
            for disabled in (True, "false", 0, None):
                with self.subTest(provider=args[0], disabled=disabled):
                    self.reject(dict(data, disabled=disabled), *args)
            self.check(dict(data, disabled=False), *args, short=10000)

    def test_error_snapshots_never_authorize_work(self):
        self.reject(
            {"error": PRIVATE, "rate_limits": {"five_hour": {"used_percentage": 0, "resets_at": RESET}}},
            *CLAUDE,
        )
        self.reject(
            {"rate_limits": {"error": PRIVATE, "five_hour": {"used_percentage": 0, "resets_at": RESET}}},
            *CLAUDE,
        )
        self.reject(
            {"error": PRIVATE, "quota": {"bucket": {"remaining_fraction": 1, "reset_time": STAMP}}},
            *GOOGLE,
        )
        self.reject(
            {"quota": {"error": PRIVATE, "bucket": {"remaining_fraction": 1, "reset_time": STAMP}}},
            *GOOGLE,
        )
        muse = {"observedAtMs": int(time.time()) * 1000, "window": {"usedPercent": 0, "resetsAtMs": RESET * 1000}}
        self.reject({"error": PRIVATE, "usage": muse}, "muse", "--map", "window=short")
        self.reject({"usage": dict(muse, error=PRIVATE)}, "muse", "--map", "window=short")
        self.reject({"usage": dict(muse, window=dict(muse["window"], error=PRIVATE))},
                    "muse", "--map", "window=short")

    def test_fetch_agy_fixed_argv_and_empty_stdin(self):
        home = self.fake_cli(
            "agy",
            """
assert sys.argv[1:] == ["usage", "--json"]
assert sys.stdin.read() == ""
print(json.dumps(%r))
"""
            % agy(),
        )
        self.check(PRIVATE, *AGY, "--fetch", "--timeout", "3", short=9876)
        self.assertFalse(Path((home / "called").read_text()).exists())

    def test_agy_model_list_starts_without_usage_command_files(self):
        row = "gemini-4-neon-low\tGemini Neon (Low)"
        self.fake_cli(
            "agy",
            """
if sys.argv[1:] == ["usage", "--json"]:
    (Path.cwd() / "written-by-usage").touch()
    print(json.dumps(%r))
else:
    print(%r)
"""
            % (agy(), row),
        )
        self.env["SPOOL_MODELS"] = "1"
        said = json.loads(self.invoke(PRIVATE, *AGY, "--fetch").stdout)
        self.assertEqual(
            said["models"],
            {"agy": {"gemini-4-neon-low": {"model": "gemini-4-neon-low", "place": 0}}},
        )

    def test_the_models_of_antigravity_come_along_only_when_asked_for(self):
        rows = ["Fetching available models...", "gemini-4-neon-low\tGemini Neon (Low)", "claude-opus-5-5-low\tPRIVATE",
                "gemini-pro-orchestrator\tPRIVATE", "gemini-helium-high\tGemini Helium (High)"]
        self.fake_cli("agy", """
if sys.argv[1:] == ["models"]:
    print(%r)
    sys.exit()
assert sys.argv[1:] == ["usage", "--json"]
print(json.dumps(%r))
""" % ("\n".join(rows), agy()))
        args = (PRIVATE, *AGY, "--fetch")
        self.check(*args, short=9876)
        self.env["SPOOL_MODELS"] = "1"
        said = json.loads(self.invoke(*args).stdout)
        self.assertEqual(said["models"], {"agy": {
            name: {"model": name, "place": place} for place, name in enumerate(["gemini-4-neon-low", "gemini-helium-high"])
        }})
        # A failed model list is ignored without losing the limits.
        self.fake_cli("agy", """
if sys.argv[1:] == ["models"]:
    print(%r)
    sys.exit(1)
assert sys.argv[1:] == ["usage", "--json"]
print(json.dumps(%r))
""" % ("\n".join(rows), agy()))
        self.env["SPOOL_MODELS"] = "1"
        self.check(*args, short=9876)

    def test_another_agy_group_never_carries_the_gemini_models(self):
        self.fake_cli("agy", """
if sys.argv[1:] == ["models"]:
    print("gemini-4-neon-low\\tGemini Neon (Low)")
    sys.exit()
assert sys.argv[1:] == ["usage", "--json"]
print(json.dumps(%r))
""" % agy())
        self.env["SPOOL_MODELS"] = "1"
        self.check(PRIVATE, "agy", "--group", "Other", "--map", "5h=short", "--fetch", short=10000)

    def test_another_agy_group_never_launches_the_model_list(self):
        home = self.fake_cli("agy", """
if sys.argv[1:] == ["models"]:
    with (home / "models").open("a") as log:
        log.write("x")
    print("gemini-4-neon-low Gemini Neon (Low)")
    sys.exit()
assert sys.argv[1:] == ["usage", "--json"]
print(json.dumps(%r))
""" % agy())
        self.env["SPOOL_MODELS"] = "1"
        for _ in range(3):
            self.check(PRIVATE, "agy", "--group", "Other", "--map", "5h=short", "--fetch", short=10000)
        self.assertFalse((home / "models").exists())
        self.invoke(PRIVATE, *AGY, "--fetch")
        self.assertEqual((home / "models").read_text(), "x")

    def test_oversized_model_list_is_dropped_without_losing_limits(self):
        rows = [f"gemini-model-{i:04d}-{'a' * 40}\tLabel" for i in range(1000)]
        self.fake_cli("agy", """
if sys.argv[1:] == ["models"]:
    print(%r)
    sys.exit()
assert sys.argv[1:] == ["usage", "--json"]
print(json.dumps(%r))
""" % ("\n".join(rows), agy()))
        self.env["SPOOL_MODELS"] = "1"
        self.check(PRIVATE, *AGY, "--fetch", short=9876)

    def test_agy_models_rejects_output_over_max_bytes(self):
        self.fake_cli("agy", """
if sys.argv[1:] == ["models"]:
    print("gemini-4-neon-low\tGemini Neon (Low)")
    print(" " * (2 * 1024 * 1024))
    sys.exit()
assert sys.argv[1:] == ["usage", "--json"]
print(json.dumps(%r))
""" % agy())
        self.env["SPOOL_MODELS"] = "1"
        self.check(PRIVATE, *AGY, "--fetch", short=9876)

    def test_agy_models_drops_a_list_from_a_cli_that_does_not_exit(self):
        # The read has no timeout, so a CLI that keeps stdout open is ended instead.
        home = self.fake_cli(
            "agy", 'print("gemini-4-neon-low\\tGemini Neon (Low)", flush=True)\\ntime.sleep(30)'
        )
        soon = lambda seconds, expire: threading.Timer(0.5, expire)
        with _DIRECT, patch.object(usage, "Timer", soon):
            with tempfile.TemporaryDirectory() as cwd, self.assertRaises(ValueError):
                usage.agy_models(str(home / "agy"), cwd, {"HOME": str(home), "PATH": str(home)})

    def test_agy_models_ends_a_descendant_holding_stdout_open(self):
        # The descendant inherits stdout, so ending only the CLI leaves the read open.
        home = self.fake_cli(
            "agy",
            """
import subprocess
print("gemini-4-neon-low Gemini Neon (Low)", flush=True)
subprocess.Popen([
    sys.executable, "-I", "-S", "-c",
    "import sys,time;time.sleep(3);open(sys.argv[1],'w').close()",
    str(home / "helper"),
])
time.sleep(5)
""",
        )
        soon = lambda seconds, expire: threading.Timer(0.5, expire)
        with _DIRECT, patch.object(usage, "Timer", soon):
            with tempfile.TemporaryDirectory() as cwd, self.assertRaises(ValueError):
                usage.agy_models(str(home / "agy"), cwd, {"HOME": str(home), "PATH": str(home)})
        self.assertFalse((home / "helper").exists())

    def test_a_late_model_list_ends_the_fetch_at_the_deadline(self):
        # The list is optional, so its failure is quiet. Being late is not.
        self.fake_cli(
            "agy",
            """
if sys.argv[1:] == ["models"]:
    time.sleep(10)
print(json.dumps(%r))
"""
            % agy(),
        )
        self.env["SPOOL_MODELS"] = "1"
        self.assertEqual(self.reject({}, *AGY, "--fetch", "--timeout", "1", why=LATE), 75)

    def test_agy_models_uses_remaining_fetch_deadline(self):
        seen = []
        child = Mock(
            pid=1234,
            stdout=Mock(read=Mock(return_value=json.dumps(agy()).encode())),
            wait=Mock(return_value=0),
        )
        env = dict(HOME="home", PATH=str(FILTER.resolve().parent), SPOOL_MODELS="1", SYSTEMROOT="root", USERPROFILE="home")
        installed = str(FILTER.resolve().with_name("agy.exe"))

        def fake_models(binary, cwd, model_env, timeout=10):
            seen.append(timeout)
            return {}

        for elapsed, expected in ((2.5, [2.5]), (5.0, [])):
            seen.clear()
            times = iter([100.0, 100.0 + elapsed, 100.0 + elapsed])
            with self.subTest(elapsed=elapsed), _DIRECT, patch.multiple(
                usage,
                WINDOWS=True,
                os=Mock(environ=env, path=usage.os.path),
                shutil=Mock(which=Mock(return_value=installed)),
                spawn=Mock(return_value=child),
                stop=Mock(),
                Timer=Mock(),
                agy_models=fake_models,
                time=Mock(monotonic=lambda: next(times)),
            ):
                with self.assertRaises(TimeoutError) if not expected else contextlib.nullcontext():
                    usage.fetch("agy", 5)
            self.assertEqual(seen, expected)

    def test_model_list_ended_at_the_deadline_is_late_before_the_alarm_fires(self):
        # The list's timer and the alarm are both due at the deadline. Either may win.
        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=True,
            os=Mock(environ=dict(HOME="home", PATH=str(FILTER.resolve().parent), SPOOL_MODELS="1", SYSTEMROOT="root"), path=usage.os.path),
            shutil=Mock(which=Mock(return_value=str(FILTER.resolve().with_name("agy.exe")))),
            spawn=Mock(return_value=Mock(
                stdout=Mock(read=Mock(return_value=json.dumps(agy()).encode())), wait=Mock(return_value=0))),
            stop=Mock(),
            Timer=Mock(),
            agy_models=Mock(side_effect=ValueError),
            time=Mock(monotonic=Mock(side_effect=[100.0, 102.5, 105.0])),
        ), self.assertRaises(TimeoutError):
            usage.fetch("agy", 5)

    def test_late_rpc_reply_is_rejected_before_the_windows_timer_fires(self):
        installed = str(FILTER.resolve().with_name("codex.exe"))
        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=True,
            os=Mock(environ=dict(HOME="home", PATH=str(FILTER.resolve().parent), SYSTEMROOT="root"), path=usage.os.path),
            shutil=Mock(which=Mock(return_value=installed)),
            spawn=Mock(return_value=Mock()),
            read_codex=Mock(return_value=({}, {})),
            stop=Mock(),
            Timer=Mock(),
            time=Mock(monotonic=Mock(side_effect=[100.0, 105.0])),
        ), self.assertRaises(TimeoutError):
            usage.fetch("codex", 5)

    def test_late_agy_reply_is_rejected_before_the_windows_timer_fires(self):
        installed = str(FILTER.resolve().with_name("agy.exe"))
        child = Mock(
            stdout=Mock(read=Mock(return_value=json.dumps(agy()).encode())),
            wait=Mock(return_value=0),
        )
        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=True,
            os=Mock(environ=dict(HOME="home", PATH=str(FILTER.resolve().parent), SYSTEMROOT="root"), path=usage.os.path),
            shutil=Mock(which=Mock(return_value=installed)),
            spawn=Mock(return_value=child),
            stop=Mock(),
            Timer=Mock(),
            time=Mock(monotonic=Mock(side_effect=[100.0, 105.0])),
        ), self.assertRaises(TimeoutError):
            usage.fetch("agy", 5)

    def test_fetch_reaps_the_cli_when_the_alarm_arrives_while_disarming(self):
        child = Mock(
            stdout=Mock(read=Mock(return_value=json.dumps(agy()).encode())),
            wait=Mock(return_value=0),
        )
        handlers = {}
        sigalrm = object()

        def register(signum, handler):
            handlers[signum] = handler

        def alarm(seconds):
            if seconds == 0:
                handlers[sigalrm]()

        sig = Mock()
        sig.SIGALRM = sigalrm
        sig.signal.side_effect = register
        sig.alarm.side_effect = alarm
        env = dict(HOME="home", PATH=str(FILTER.resolve().parent))
        installed = str(FILTER.resolve().with_name("agy"))
        stop = Mock()
        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=False,
            os=Mock(environ=env, path=usage.os.path),
            shutil=Mock(which=Mock(return_value=installed)),
            spawn=Mock(return_value=child),
            stop=stop,
            signal=sig,
        ), self.assertRaises(TimeoutError):
            usage.fetch("agy", 1)
        stop.assert_called_once_with(child)

    def test_invalid_arguments_never_launch_a_command(self):
        home = self.fake_cli("codex", "raise SystemExit(2)")
        for extra in (
            ("--map", "invalid=extra"),
            ("--map", "secondary=../bad"),
            ("--limit-id", "codex", "--limit-id", "other"),
            ("--timeout", "0"),
            ("--timeout", "31"),
        ):
            self.reject(PRIVATE, *CODEX, "--fetch", *extra)
        self.reject(PRIVATE, *CODEX)
        self.reject({}, "codex", "--inventory", "--limit-id", PRIVATE, "--fetch")
        self.reject({}, *CODEX_INVENTORY, "--require-complete", "--fetch")
        self.reject({}, "codex", "--map", "secondary=week", "--require-complete", "--fetch")
        self.reject({}, *CLAUDE, "--require-complete")
        self.assertFalse((home / "called").exists())

    def test_mapping_help_lists_provider_source_names(self):
        out = io.StringIO()
        with _DIRECT, patch.object(sys, "argv", [str(FILTER), "--help"]), contextlib.redirect_stdout(out):
            with self.assertRaises(SystemExit) as stopped:
                usage.main()
        self.assertEqual(stopped.exception.code, 0)
        help_text = " ".join(out.getvalue().split())
        for names in ("claude five_hour/seven_day/spend_limit", "codex primary/secondary",
                      "muse window/weekly", "antigravity quota keys",
                      "for agy windows run usage.py agy --inventory --fetch"):
            self.assertIn(names, help_text)

    def test_complete_mapping_help_says_how_to_find_the_codex_profile(self):
        out = io.StringIO()
        with _DIRECT, patch.object(sys, "argv", [str(FILTER), "--help"]), contextlib.redirect_stdout(out):
            with self.assertRaises(SystemExit) as stopped:
                usage.main()
        self.assertEqual(stopped.exception.code, 0)
        self.assertIn("find your profile with usage.py codex --inventory --fetch",
                      " ".join(out.getvalue().split()))

    def test_group_help_says_how_to_find_exact_names(self):
        out = io.StringIO()
        with _DIRECT, patch.object(sys, "argv", [str(FILTER), "--help"]), contextlib.redirect_stdout(out):
            with self.assertRaises(SystemExit) as stopped:
                usage.main()
        self.assertEqual(stopped.exception.code, 0)
        self.assertIn("list names with usage.py agy --inventory --fetch",
                      " ".join(out.getvalue().split()))

    def test_invalid_arguments_say_what_happened_and_what_to_do(self):
        cases = (
            (*CLAUDE, "--timeout", "soon"),
            (*CLAUDE, "--limit-id", PRIVATE),
            (*CLAUDE, "--map", "seven_day=../" + PRIVATE),
            (*CODEX_INVENTORY, "--require-complete"),
        )
        for args in cases:
            with self.subTest(args=args):
                result = self.invoke(PRIVATE, *args)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                self.assertNotIn(PRIVATE.encode(), result.stderr)
                self.assertEqual(result.stderr.strip(), ARGUMENTS.encode())

    def test_unreadable_standard_input_says_what_happened_and_what_to_do(self):
        stdin = Mock()
        stdin.buffer.read.side_effect = OSError("closed pipe")
        with _DIRECT, patch.object(sys, "argv", [str(FILTER), *CLAUDE]), patch.object(
            sys, "stdin", stdin
        ):
            with self.assertRaises(usage.Reason) as stopped:
                usage.main()
        self.assertEqual(str(stopped.exception),
                         "Could not read the snapshot from standard input. Pipe a fresh provider "
                         "snapshot into this command again.")
        stdin.buffer.read.assert_called_once_with(usage.MAX_BYTES + 1)

    def test_closed_standard_input_says_what_happened_and_what_to_do(self):
        stdin = io.TextIOWrapper(io.BytesIO(), encoding="utf-8")
        stdin.close()
        with _DIRECT, patch.object(sys, "argv", [str(FILTER), *CLAUDE]), patch.object(
            sys, "stdin", stdin
        ):
            with self.assertRaises(usage.Reason) as stopped:
                usage.main()
        self.assertEqual(str(stopped.exception),
                         "Could not read the snapshot from standard input. Pipe a fresh provider "
                         "snapshot into this command again.")

    def test_standard_input_closed_at_startup_says_what_happened_and_what_to_do(self):
        # Python sets sys.stdin to None when the descriptor is closed at startup.
        with _DIRECT, patch.object(sys, "argv", [str(FILTER), *CLAUDE]), patch.object(
            sys, "stdin", None
        ):
            with self.assertRaises(usage.Reason) as stopped:
                usage.main()
        self.assertEqual(str(stopped.exception),
                         "Could not read the snapshot from standard input. Pipe a fresh provider "
                         "snapshot into this command again.")

    def test_empty_standard_input_says_what_happened_and_what_to_do(self):
        why = ("No snapshot arrived on standard input. Pipe a fresh provider snapshot into "
               "this command.")
        for raw in (b"", b" "):
            with self.subTest(raw=raw):
                self.assertEqual(self.reject(raw, *CLAUDE, why=why), 1)

    def test_stdin_emptiness_check_does_not_copy_the_snapshot(self):
        copied = []

        class Snapshot(bytes):
            def strip(self, *args):
                result = super().strip(*args)
                copied.append(len(result))
                return result

        data = {"rate_limits": {"five_hour": {"used_percentage": 0, "resets_at": RESET}}}
        raw = Snapshot(b'{"rate_limits":' + b" " * 4096 + b"}")
        stdin = Mock()
        stdin.buffer.read.return_value = raw
        out = io.StringIO()
        with _DIRECT, patch.object(sys, "argv", [str(FILTER), *CLAUDE]), patch.object(
            sys, "stdin", stdin
        ), patch.object(usage, "decode", return_value=data), contextlib.redirect_stdout(out):
            usage.main()
        self.assertEqual(json.loads(out.getvalue())["windows"]["short"]["remaining_bps"], 10000)
        self.assertEqual(copied, [])

    def test_fetching_claude_or_antigravity_says_to_pipe_a_snapshot(self):
        why = ("--fetch works only with codex, agy or muse. Feed this provider's snapshot "
               "on standard input without --fetch.")
        for args in (CLAUDE, GOOGLE):
            self.assertEqual(self.reject(PRIVATE, *args, "--fetch", why=why), 1)

    def test_posix_fetch_never_launches_a_cli_from_a_relative_path(self):
        env = dict(HOME="home", PATH=str(FILTER.resolve().parent))
        installed = str(FILTER.resolve().with_name("codex"))
        for found, error in (("./codex", ValueError), (installed, RuntimeError)):
            launch = Mock(side_effect=RuntimeError)
            with self.subTest(found=found), _DIRECT, patch.multiple(
                usage,
                WINDOWS=False,
                os=Mock(environ=env, path=usage.os.path),
                shutil=Mock(which=Mock(return_value=found)),
                subprocess=Mock(Popen=launch),
            ):
                with self.assertRaises(error):
                    usage.fetch("codex", 1)
                self.assertEqual(launch.called, found == installed)

    def test_relative_cli_path_says_how_to_fix_it(self):
        env = dict(HOME="home", PATH=str(FILTER.resolve().parent))
        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=False,
            os=Mock(environ=env, path=usage.os.path),
            shutil=Mock(which=Mock(return_value="./codex")),
        ):
            with self.assertRaises(usage.Reason) as stopped:
                usage.fetch("codex", 1)
        self.assertEqual(str(stopped.exception),
                         "The CLI path is not trusted. Put its installed executable on an absolute PATH entry.")

    def test_windows_fetch_never_launches_a_cli_from_the_current_folder(self):
        env = dict(HOME="home", PATH=str(FILTER.resolve().parent), SYSTEMROOT="root", USERPROFILE="home")
        installed = str(FILTER.resolve().with_name("codex.exe"))
        for found, error in ((".\\codex.exe", ValueError), (installed, RuntimeError)):
            launch = Mock(side_effect=RuntimeError)
            with self.subTest(found=found), _DIRECT, patch.multiple(
                usage,
                WINDOWS=True,
                os=Mock(environ=env, path=usage.os.path),
                shutil=Mock(which=Mock(return_value=found)),
                subprocess=Mock(Popen=launch),
            ):
                with self.assertRaises(error):
                    usage.fetch("codex", 1)
                self.assertEqual(launch.called, found == installed)

    def test_fetch_hands_the_cli_only_absolute_path_entries(self):
        home = self.fake_cli("agy", "print(json.dumps(%r))\n" % agy())
        # fake_cli itself asserts that PATH holds nothing but its own folder.
        self.env["PATH"] = ":".join((".", "", "bin", str(home)))
        self.check(PRIVATE, *AGY, "--fetch", short=9876)

    def test_fetch_never_searches_relative_path_entries(self):
        searched = []
        sep = usage.os.path.pathsep
        absolute = str(FILTER.resolve().parent)
        env = dict(HOME="home", PATH=sep.join((".", "bin", absolute)))

        def which(binary, path=None):
            searched.append(path)
            return None

        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=False,
            os=Mock(environ=env, path=usage.os.path),
            shutil=Mock(which=which),
        ):
            with self.assertRaises(usage.Reason):
                usage.fetch("codex", 1)
        self.assertEqual(searched, [absolute])

    def test_fetch_with_only_relative_path_entries_never_searches_cwd(self):
        searched = []
        sep = usage.os.path.pathsep
        env = dict(HOME="home", PATH=sep.join((".", "bin")))

        def which(binary, path=None):
            searched.append(path)
            return None

        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=False,
            os=Mock(environ=env, path=usage.os.path),
            shutil=Mock(which=which),
        ):
            with self.assertRaises(usage.Reason):
                usage.fetch("codex", 1)
        self.assertEqual(searched, [])

    def test_invalid_replies_fail_without_logging(self):
        for frame in (
            {"id": 1, "error": {"message": PRIVATE}},
            {"id": 2, "result": {}},
            {"id": True, "result": {}},
            {"id": 1, "method": "auth", "params": PRIVATE},
        ):
            self.fake_cli("codex", f"input()\nprint(json.dumps({frame!r}), flush=True)")
            self.reject({}, *CODEX, "--fetch", why=NO_READING)
        self.fake_cli("agy", f"print(json.dumps({agy()!r}))\nraise SystemExit(1)")
        self.reject({}, *AGY, "--fetch", why=NO_READING)

    def test_fetch_orphaned_pipe_holders_are_killed(self):
        together.outside(self, "ps")
        home = self.fake_cli(
            "agy",
            """
import subprocess
assert sys.argv[1:] == ["usage", "--json"]
assert sys.stdin.read() == ""
child = subprocess.Popen([sys.executable, "-I", "-S", "-c", "import time;time.sleep(30)"])
Path(os.environ["HOME"], "helper").write_text(str(child.pid))
""",
        )
        self.reject({}, *AGY, "--fetch", "--timeout", "1", why=LATE)
        ps = ["ps", "-o", "stat=", "-p", (home / "helper").read_text()]
        end = time.monotonic() + 5
        while (state := subprocess.run(ps, capture_output=True, text=True).stdout.strip()[:1]) not in ("", "Z"):
            self.assertLess(time.monotonic(), end, state)

    def test_stop_accepts_a_group_that_ends_just_before_the_signal(self):
        # The group is there when checked, then macOS refuses to signal what has ended.
        killpg = Mock(side_effect=[None, PermissionError, PermissionError])
        with _DIRECT, patch.multiple(usage, WINDOWS=False, os=Mock(killpg=killpg)):
            usage.stop(Mock(pid=1234))
        self.assertEqual(
            [call[0] for call in killpg.call_args_list],
            [(1234, 0), (1234, usage.signal.SIGTERM), (1234, 0)],
        )

    def test_stop_backs_off_while_waiting_for_a_group_to_exit(self):
        now = 0.0
        sleeps = []

        def sleep(seconds):
            nonlocal now
            sleeps.append(seconds)
            now += seconds

        alive = [True]

        def killpg(pid, sig):
            if sig == usage.signal.SIGKILL:
                alive[0] = False
            elif sig == 0 and not alive[0]:
                raise ProcessLookupError

        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=False,
            os=Mock(killpg=Mock(side_effect=killpg)),
            time=Mock(monotonic=lambda: now, sleep=sleep),
        ):
            usage.stop(Mock(pid=1234))
        self.assertLessEqual(len(sleeps), 5)
        self.assertAlmostEqual(sum(sleeps), 0.5)

    def test_stop_does_not_wait_again_before_sigkill(self):
        now = 0.0
        alive = [True]

        def sleep(seconds):
            nonlocal now
            now += seconds

        def killpg(pid, sig):
            if sig == usage.signal.SIGKILL:
                alive[0] = False
            elif sig == 0 and not alive[0]:
                raise ProcessLookupError

        child = Mock(pid=1234)
        child.wait.side_effect = subprocess.TimeoutExpired("cli", 0.5)
        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=False,
            os=Mock(killpg=Mock(side_effect=killpg)),
            time=Mock(monotonic=lambda: now, sleep=sleep),
        ):
            usage.stop(child)
        self.assertEqual(child.wait.call_count, 1)

    def test_stop_still_reaps_child_when_closing_pipes_raises(self):
        for stream in ("stdin", "stdout"):
            for error in (OSError, ValueError):
                child = Mock(pid=1234)
                getattr(child, stream).close.side_effect = error("closed")
                with self.subTest(stream=stream, error=error), _DIRECT, patch.multiple(
                    usage, WINDOWS=False, os=Mock(killpg=Mock(side_effect=ProcessLookupError))
                ):
                    usage.stop(child)
                child.stdout.close.assert_called_once_with()
                child.wait.assert_called_once_with(timeout=0.5)

    def test_stop_on_windows_tolerates_exited_kill_and_stuck_wait(self):
        child = Mock(pid=1234)
        child.wait.side_effect = [subprocess.TimeoutExpired("cli", 0.5), 0]
        child.kill.side_effect = PermissionError("exited")
        with _DIRECT, patch.object(usage, "WINDOWS", True):
            usage.stop(child)
        self.assertEqual(child.wait.call_count, 2)

        stuck = Mock(pid=1234)
        stuck.wait.side_effect = [
            subprocess.TimeoutExpired("cli", 0.5),
            subprocess.TimeoutExpired("cli", 1),
        ]
        with _DIRECT, patch.object(usage, "WINDOWS", True):
            usage.stop(stuck)
        stuck.kill.assert_called_once_with()
        self.assertEqual(stuck.wait.call_count, 2)

    def test_fetch_limits_total_output_and_elapsed_time(self):
        self.fake_cli("agy", f"print(' ' * (2 * 1024 * 1024) + json.dumps({agy()!r}))")
        self.reject({}, *AGY, "--fetch", why=NO_READING)
        self.fake_cli(
            "codex",
            """
input()
for _ in range(8):
    print(json.dumps({"method":"event","params":"x" * 300000}), flush=True)
time.sleep(10)
""",
        )
        self.reject({}, *CODEX, "--fetch", why=NO_READING)
        home = self.fake_cli("agy", "time.sleep(10)")
        self.reject({}, *AGY, "--fetch", "--timeout", "1", why=LATE)
        self.assertFalse(Path((home / "called").read_text()).exists())

    def test_fetch_timeout_says_what_happened_and_what_to_do(self):
        self.fake_cli("agy", "time.sleep(10)")
        self.assertEqual(self.reject({}, *AGY, "--fetch", "--timeout", "1", why=LATE), 75)

    def test_a_signed_out_codex_says_how_to_sign_in(self):
        # What Codex 0.179 answers without a sign-in, and with an API key.
        for who in ("codex account", "chatgpt"):
            refused = {"code": -32600, "message": who + " authentication required to read rate limits"}
            self.fake_cli(
                "codex",
                """
input()
print(json.dumps({"id":1, "result":{}}), flush=True)
input(), input()
print(json.dumps({"id":2, "error":%r}), flush=True)
"""
                % refused,
            )
            why = "Codex is signed out, or signed in with an API key. Sign in to your plan with codex login."
            for args in (CODEX, CODEX_INVENTORY):
                self.assertEqual(self.reject({}, *args, "--fetch", why=why), 1)

    def test_muse_auth_error_never_blames_codex(self):
        refused = {"code": -32600, "message": "muse authentication required to read rate limits"}
        self.fake_cli(
            "muse",
            """
input()
print(json.dumps({"jsonrpc": "2.0", "id": 1, "result": {}}), flush=True)
input(); input()
print(json.dumps({"jsonrpc": "2.0", "id": 2, "error": %r}), flush=True)
"""
            % refused,
        )
        self.assertEqual(
            self.reject({}, "muse", "--map", "window=short", "--fetch", why=NO_READING), 1
        )

    def test_fetch_says_when_the_cli_gives_no_usable_reading(self):
        refusal = {"id": 1, "error": {"message": PRIVATE}}
        for name, args, code in (
            ("codex", CODEX, f"input()\nprint(json.dumps({refusal!r}), flush=True)"),
            ("codex", CODEX, "raise SystemExit(1)"),
            ("agy", AGY, "raise SystemExit(1)"),
            ("agy", AGY, f"print(json.dumps({agy()!r}))\nraise SystemExit(1)"),
        ):
            with self.subTest(name=name, code=code):
                self.fake_cli(name, code)
                self.assertEqual(self.reject({}, *args, "--fetch", why=NO_READING), 1)

    def test_fetch_says_when_the_cli_cannot_be_started(self):
        message = "Could not start %s. Check that it is installed and on PATH."
        shim = self.fake_cli("agy", "") / "agy"
        for spoil in (
            lambda: self.env.pop("PATH", None),
            lambda: self.env.update(PATH=""),
            lambda: (self.env.update(PATH=str(shim.parent)), shim.chmod(0o600)),
            shim.unlink,
        ):
            spoil()
            self.assertEqual(self.reject({}, *AGY, "--fetch", why=message % "agy"), 1)
        env = dict(HOME="home", PATH=str(FILTER.resolve().parent), SYSTEMROOT="root", USERPROFILE="home")
        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=True,
            os=Mock(environ=env, path=usage.os.path),
            shutil=Mock(which=Mock(return_value=None)),
        ):
            with self.assertRaises(usage.Reason) as stopped:
                usage.fetch("codex", 1)
        self.assertEqual(str(stopped.exception), message % "codex")

    def test_fetch_says_when_home_is_not_set(self):
        message = "HOME is not set. Set HOME so the CLI can find your sign-in."
        self.fake_cli("agy", "")
        for spoil in (
            lambda: self.env.pop("HOME", None),
            lambda: self.env.update(HOME=""),
        ):
            spoil()
            self.assertEqual(self.reject({}, *AGY, "--fetch", why=message), 1)

    def test_fetch_says_when_a_private_working_folder_cannot_be_created(self):
        env = dict(HOME="home", PATH=str(FILTER.resolve().parent))
        installed = str(FILTER.resolve().with_name("agy"))
        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=False,
            os=Mock(environ=env, path=usage.os.path),
            shutil=Mock(which=Mock(return_value=installed)),
            tempfile=Mock(TemporaryDirectory=Mock(side_effect=OSError("denied"))),
        ):
            with self.assertRaises(usage.Reason) as stopped:
                usage.fetch("agy", 1)
        self.assertEqual(
            str(stopped.exception),
            "Could not create a private working folder for the CLI. Check that the system "
            "temporary folder exists, is writable and has free space.",
        )

    def test_fetch_says_when_systemroot_is_not_set_on_windows(self):
        message = "SYSTEMROOT is not set. Set SYSTEMROOT so Windows can start the CLI."
        installed = str(FILTER.resolve().with_name("codex.exe"))
        for value in (None, ""):
            env = dict(HOME="home", PATH=str(FILTER.resolve().parent), USERPROFILE="home")
            if value is not None:
                env["SYSTEMROOT"] = value
            with self.subTest(value=value), _DIRECT, patch.multiple(
                usage,
                WINDOWS=True,
                os=Mock(environ=env, path=usage.os.path),
                shutil=Mock(which=Mock(return_value=installed)),
            ):
                with self.assertRaises(usage.Reason) as stopped:
                    usage.fetch("codex", 1)
            self.assertEqual(str(stopped.exception), message)

    def test_repeated_integer_tokens_reuse_conversion(self):
        usage.integer.cache_clear()
        self.addCleanup(usage.integer.cache_clear)
        raw = b'{"resetsAt":1700000000}'
        with _DIRECT, patch.object(usage, "int", wraps=int, create=True) as convert:
            readings = [usage.decode(raw) for _ in range(64)]
            self.assertEqual(readings, [{"resetsAt": 1700000000}] * 64)
            self.assertEqual(convert.call_count, 1)
            with self.assertRaises(ValueError):
                usage.decode(b'{"resetsAt":' + b'1' * 65 + b'}')
            self.assertEqual(convert.call_count, 1)

    def test_repeated_decimal_tokens_reuse_conversion(self):
        value = usage.Decimal("32.001")
        usage.decimal.cache_clear()
        self.addCleanup(usage.decimal.cache_clear)
        raw = b'{"used_percentage":32.001}'
        with _DIRECT, patch.object(usage, "Decimal", wraps=usage.Decimal) as convert:
            readings = [usage.decode(raw) for _ in range(64)]
        self.assertEqual(readings, [{"used_percentage": value}] * 64)
        self.assertEqual(convert.call_count, 1)

    def test_oversized_decimal_tokens_are_rejected_before_conversion(self):
        raw = b'{"used_percentage":0.' + b'1' * 10000 + b'}'
        with _DIRECT, patch.object(usage, "Decimal", wraps=usage.Decimal) as convert:
            with self.assertRaises(ValueError):
                usage.decode(raw)
        convert.assert_not_called()
        self.assertEqual(usage.decode(b'{"value":32.001}')["value"],
                         usage.Decimal("32.001"))

    def test_integer_balances_need_no_fraction_objects(self):
        with _DIRECT, patch.object(usage, "Fraction", wraps=usage.Fraction) as exact:
            readings = [usage.remaining_bps(i) for i in range(64)]
            self.assertEqual(readings, [10000 - i * 100 for i in range(64)])
            self.assertEqual(usage.remaining_bps(100), 0)
            self.assertEqual(usage.remaining_bps(0, fraction=True), 0)
            self.assertEqual(usage.remaining_bps(1, fraction=True), 10000)
            for fraction, invalid in ((False, 101), (True, 2)):
                for value in (-1, invalid, True):
                    with self.assertRaises(ValueError):
                        usage.remaining_bps(value, fraction=fraction)
        self.assertEqual(exact.call_count, 0)

    def test_repeated_decimal_balances_reuse_exact_conversion(self):
        value = usage.Decimal("32.001")
        with _DIRECT, patch.object(usage, "Fraction", wraps=usage.Fraction) as exact:
            usage.exact_fraction.cache_clear()
            self.addCleanup(usage.exact_fraction.cache_clear)
            readings = [usage.remaining_bps(value) for _ in range(64)]
            self.assertEqual(readings, [6799] * 64)
            self.assertEqual(exact.call_count, 1)

    def test_an_expired_claude_reset_says_to_pipe_a_fresh_snapshot(self):
        why = ("The snapshot's reset time has already passed. Pipe a fresh Claude Code "
               "status-line snapshot into this command.")
        data = {"rate_limits": {"five_hour": {"used_percentage": 0,
                                              "resets_at": int(time.time()) - 1}}}
        self.assertEqual(self.reject(data, *CLAUDE, why=why), 1)

    def test_an_expired_antigravity_reset_says_to_pipe_a_fresh_snapshot(self):
        why = ("The snapshot's reset time has already passed. Pipe a fresh Antigravity "
               "status-line snapshot into this command.")
        data = {"quota": {"bucket": {"remaining_fraction": 1,
                                     "reset_time": "1970-01-01T00:00:00Z"}}}
        self.assertEqual(self.reject(data, *GOOGLE, why=why), 1)

    def test_a_snapshot_without_provider_limits_says_what_is_missing(self):
        cases = (
            (CLAUDE, "Claude Code", "rate_limits"),
            (GOOGLE, "Antigravity", "quota"),
        )
        for args, name, key in cases:
            why = (f"The snapshot has no {name} {key} object. Pipe the fresh "
                   f"status-line snapshot that {name} produces into this command.")
            with self.subTest(provider=args[0]):
                self.assertEqual(self.reject({"disabled": False}, *args, why=why), 1)

    def test_a_null_codex_window_says_what_to_check(self):
        why = "The configured window is not in the usage report. Check the --map source names."
        limit = {"primary": {"usedPercent": 0, "resetsAt": RESET}, "secondary": None}
        data = {"rateLimits": limit}
        self.assertEqual(self.reject(data, *CODEX, "--map", "secondary=week", why=why), 1)

    def test_missing_mapped_window_says_what_to_check(self):
        why = "The configured window is not in the usage report. Check the --map source names."
        cases = (
            (CLAUDE, {"rate_limits": {}}),
            (GOOGLE, {"quota": {}}),
            (CODEX, {"rateLimits": {}}),
            (("muse", "--map", "window=short"),
             {"usage": {"observedAtMs": int(time.time()) * 1000}}),
        )
        for args, data in cases:
            with self.subTest(provider=args[0]):
                self.assertEqual(self.reject(data, *args, why=why), 1)

    def test_claude_reads_each_mapped_window_once(self):
        reads = []

        class Limits(dict):
            def get(self, key, default=None):
                reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        for _ in range(64):
            limits = Limits(five_hour={"used_percentage": 0, "resets_at": RESET})
            result = usage.normalize({"rate_limits": limits}, "claude",
                                     {"five_hour": "short"}, None, None, RESET - 1)
            self.assertEqual(result["windows"]["short"],
                             {"remaining_bps": 10000, "reset_at": RESET})
        self.assertEqual(reads.count("five_hour"), 64)

    def test_claude_only_selected_fields_and_exact_rounding(self):
        data = {
            "transcript_path": "/" + PRIVATE,
            "session_id": PRIVATE,
            "context_window": {"remaining_percentage": 100},
            "rate_limits": {
                "five_hour": {"used_percentage": 32.001, "resets_at": RESET},
                "seven_day": {"used_percentage": 100, "resets_at": RESET},
                "spend_limit": {"used_percentage": 0, "resets_at": RESET, "used_usd": PRIVATE},
            },
        }
        self.check(
            data,
            *CLAUDE,
            "--map",
            "seven_day=week",
            "--map",
            "spend_limit=cap",
            short=6799,
            week=0,
            cap=10000,
        )
        # Subtracting in floating point would lose the tiny positive debit.
        raw = json.dumps(data).replace("32.001", "32.000000000000000000000000000001")
        self.check(raw.encode(), *CLAUDE, short=6799)
        self.check(json.dumps(data).replace("32.001", "32.01").encode(), *CLAUDE, short=6799)

    def test_google_and_agy_window_errors_never_authorize_work(self):
        bucket = {"remaining_fraction": 1, "reset_time": STAMP, "error": PRIVATE}
        self.reject({"quota": {"bucket": bucket}}, *GOOGLE)
        data = agy()
        data["command"]["data"]["groups"][-1]["buckets"][-1]["error"] = PRIVATE
        self.reject(data, *AGY)

    def test_agy_disabled_snapshot_never_authorizes_work(self):
        data = agy()
        for disabled in (True, "false", 0, None):
            with self.subTest(disabled=disabled):
                self.reject(dict(data, disabled=disabled), *AGY)
                self.reject(dict(data, disabled=disabled), *INVENTORY)
        self.check(dict(data, disabled=False), *AGY, short=9876)
        self.assertEqual(self.inventory(dict(data, disabled=False)), self.inventory(data))

    def test_agy_group_error_never_authorizes_work(self):
        data = agy()
        data["command"]["data"]["groups"][-1]["error"] = PRIVATE
        self.reject(data, *AGY)
        self.reject(data, *INVENTORY)

    def test_agy_inventory_rejects_duplicate_unreported_windows(self):
        data = agy()
        buckets = data["command"]["data"]["groups"][-1]["buckets"]
        buckets.append({"window": "daily"})
        self.assertEqual(self.inventory(data)[-1]["5h"]["state"], "reported")
        buckets.append({"window": "daily"})
        self.reject(data, *AGY)
        self.reject(data, *INVENTORY)

    def test_agy_inventory_reports_a_bucket_error_as_unknown(self):
        data = agy()
        bucket = data["command"]["data"]["groups"][-1]["buckets"][-1]
        bucket["error"] = PRIVATE
        self.assertEqual(self.inventory(data)[-1]["5h"], {"state": "unknown"})
        bucket["disabled"] = True
        self.assertEqual(self.inventory(data)[-1]["5h"], {"state": "unknown"})

    def test_claude_disabled_window_never_authorizes_work(self):
        window = {"used_percentage": 0, "resets_at": RESET}
        for disabled in (True, "false", 0, None):
            with self.subTest(disabled=disabled):
                self.reject({"rate_limits": {"five_hour": dict(window, disabled=disabled)}},
                            *CLAUDE)
        self.check({"rate_limits": {"five_hour": dict(window, disabled=False)}},
                   *CLAUDE, short=10000)

    def test_claude_disabled_report_never_authorizes_work(self):
        report = {"five_hour": {"used_percentage": 0, "resets_at": RESET}}
        for disabled in (True, "false", 0, None):
            with self.subTest(disabled=disabled):
                self.reject({"rate_limits": dict(report, disabled=disabled)}, *CLAUDE)
        self.check({"rate_limits": dict(report, disabled=False)}, *CLAUDE, short=10000)

    def test_claude_window_error_never_authorizes_work(self):
        window = {"used_percentage": 0, "resets_at": RESET, "error": PRIVATE}
        self.reject({"rate_limits": {"five_hour": window}}, *CLAUDE)

    def test_codex_single_and_rpc_with_explicit_bucket(self):
        default = {"limitId": "codex", "primary": {"usedPercent": 5, "resetsAt": RESET}}
        self.check({"rateLimits": default}, *CODEX, short=9500)
        self.check({"rateLimits": default}, *CODEX, "--limit-id", "codex", short=9500)
        other = {
            "limitId": "other",
            "primary": {"usedPercent": 80, "resetsAt": RESET},
            "secondary": {"usedPercent": 0.001, "resetsAt": RESET},
            "credits": {"balance": PRIVATE},
        }
        rpc = {
            "id": PRIVATE,
            "result": {
                "rateLimits": default,
                "rateLimitsByLimitId": {"other": other},
                "rateLimitResetCredits": {"credits": [{"id": PRIVATE}]},
            },
        }
        self.check(
            rpc, *CODEX, "--limit-id", "other", "--map", "secondary=week", short=2000, week=9999
        )
        self.reject(rpc, *CODEX, "--limit-id", "codex", why=NO_BUCKET)  # no fallback across buckets
        self.reject({"rateLimits": default}, *CODEX, "--limit-id", "other", why=NO_BUCKET)
        self.reject(dict(rpc, error=PRIVATE), *CODEX)
        other["limitId"] = "wrong"
        self.reject(rpc, *CODEX, "--limit-id", "other")

    def codex_inventory(self, data, *args):
        before = int(time.time())
        result = self.invoke(data, *CODEX_INVENTORY, *args)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertNotIn(PRIVATE.encode(), result.stdout)
        report = json.loads(result.stdout)
        self.assertEqual(report.pop("version"), 1)
        self.assertEqual(report.pop("source"), "codex")
        stamp = report.pop("observed_at")
        self.assertIs(type(stamp), int)
        self.assertLessEqual(before, stamp)
        self.assertLessEqual(stamp, int(time.time()))
        return report

    def test_codex_complete_primary_accepts_weekly_but_no_extra_gate(self):
        primary = {"usedPercent": 15, "resetsAt": RESET, "windowDurationMins": 10080}
        single = {"limitId": "codex", "primary": primary, "credits": {"balance": PRIVATE}}
        strict = (*CODEX, "--limit-id", "codex", "--require-complete")
        for row in (single, dict(single, secondary=None)):
            data = {"rateLimits": row, "accountId": PRIVATE}
            self.check(data, *strict, short=8500)
            self.assertEqual(self.codex_inventory(data), {
                "recommended_track": "codex",
                "primary": {"remaining_bps": 8500, "reset_at": RESET, "duration_minutes": 10080},
            })
            self.reject(data, *strict, "--map", "secondary=week", why=ONE_LIMIT)

        for secondary in ({"usedPercent": 100, "resetsAt": RESET}, primary, False, {}, PRIVATE):
            dual = dict(single, secondary=secondary)
            for default, named in ((dual, single), (single, dual), (dual, dual)):
                data = {"rateLimits": default, "rateLimitsByLimitId": {"codex": named}}
                # Two views that differ say nothing about the plan.
                self.reject(data, *strict, why=TWO_LIMITS if default is named else None)
                self.check(data, *CODEX, "--limit-id", "codex", short=8500)
        # A different bucket can neither add a constraint nor supply a missing one.
        data = {"rateLimits": dict(dual, limitId="other"), "rateLimitsByLimitId": {"codex": single}}
        self.check(data, *strict, short=8500)
        self.assertEqual(self.codex_inventory(data)["recommended_track"], "codex")

    def test_codex_inventory_and_admission_agree_on_dual_limits(self):
        primary = {"usedPercent": 50, "resetsAt": RESET}
        week = {"usedPercent": 100, "resetsAt": RESET + 1, "windowDurationMins": 10080}
        named = {"primary": primary, "secondary": week}
        default = {
            "limitId": "codex",
            "primary": dict(primary, usedPercent=0, windowDurationMins=300),
            "secondary": dict(week, usedPercent=0, resetsAt=RESET),
        }
        data = {"id": PRIVATE, "result": {"rateLimits": default, "rateLimitsByLimitId": {"codex": named}}}
        dual = (*CODEX, "--limit-id", "codex", "--require-complete", "--map", "secondary=week")
        self.check(data, *dual, short=5000, week=0)
        self.assertEqual(self.codex_inventory(data), {
            "recommended_track": "codex-dual",
            "primary": {"remaining_bps": 5000, "reset_at": RESET, "duration_minutes": 300},
            "secondary": {"remaining_bps": 0, "reset_at": RESET, "duration_minutes": 10080},
        })
        for bad in (
            {"primary": primary}, dict(named, secondary=None),
            dict(named, secondary=dict(week, disabled=True)),
            dict(named, secondary=dict(week, resetsAt=1)),
            dict(named, secondary=dict(week, windowDurationMins=60)),
            dict(named, spendControlReached=True),
        ):
            data["result"]["rateLimitsByLimitId"]["codex"] = bad
            self.reject(data, *dual)
            self.reject(data, *CODEX_INVENTORY)
        self.reject({"rateLimits": dict(default, limitId=PRIVATE)}, *CODEX_INVENTORY, why=NO_BUCKET)

    def test_codex_strict_views_require_the_same_windows_in_either_order(self):
        primary = {"usedPercent": 15, "resetsAt": RESET}
        week = {"usedPercent": 100, "resetsAt": RESET}
        single = {"limitId": "codex", "primary": primary}
        dual = dict(single, secondary=week)
        strict = (*CODEX, "--limit-id", "codex", "--require-complete")
        both = (*strict, "--map", "secondary=week")
        for partial in (
            single, dict(single, secondary=None),
            {"limitId": "codex", "secondary": week}, dict(dual, primary=None),
        ):
            for default, named in ((partial, dual), (dual, partial)):
                data = {"rateLimits": default, "rateLimitsByLimitId": {"codex": named}}
                with self.subTest(default=default, named=named):
                    self.reject(data, *both)
                    self.reject(data, *CODEX_INVENTORY)

        # Null and omitted secondaries both describe a primary-only profile.
        empty = dict(single, secondary=None)
        for default, named in ((empty, single), (single, empty)):
            data = {"rateLimits": default, "rateLimitsByLimitId": {"codex": named}}
            self.check(data, *strict, short=8500)
            self.assertEqual(self.codex_inventory(data)["recommended_track"], "codex")

        # Explicit legacy mappings still use a window omitted or null in the other view.
        for default in (single, empty):
            data = {"rateLimits": default, "rateLimitsByLimitId": {"codex": dual}}
            self.check(data, *CODEX, "--limit-id", "codex", "--map", "secondary=week",
                       short=8500, week=0)

    def test_codex_block_overrides_positive_weekly_balance(self):
        primary = {"windowDurationMins": 10080, "usedPercent": 1, "resetsAt": RESET}
        limit = {
            "primary": primary,
            "secondary": None,
            "rateLimitReachedType": None,
            "ordinaryUsageAllowed": True,
            "spendControlReached": False,
        }
        self.check({"rateLimits": limit}, *CODEX, short=9900)
        self.reject({"rateLimits": limit}, *CODEX, "--map", "secondary=other", why=(
            "The configured window is not in the usage report. Check the --map source names."))
        for block in (
            {"rateLimitReachedType": "weekly"},
            {"spendControlReached": True},
            {"ordinaryUsageAllowed": False},
            {"disabled": True},
            {"hasPermission": False},
        ):
            self.reject({"rateLimits": {**limit, **block}}, *CODEX)
        self.reject({"rateLimits": limit, "ordinaryUsageAllowed": False}, *CODEX)
        for block in ({"disabled": True}, {"ordinaryUsageAllowed": False}, {"rateLimitReachedType": "weekly"}):
            self.reject({"rateLimits": {"primary": dict(primary, **block)}}, *CODEX)
        data = {
            "rateLimitsByLimitId": {"first": dict(limit, spendControlReached=True), "second": limit}
        }
        self.reject(data, *CODEX, "--limit-id", "first")
        self.check(data, *CODEX, "--limit-id", "second", short=9900)

    def test_blocked_codex_window_needs_an_explicit_zero_balance(self):
        window = {"usedPercent": 99.999, "resetsAt": RESET, "ordinaryUsageAllowed": False}
        self.reject({"rateLimits": {"primary": window}}, *CODEX)
        window["usedPercent"] = 100
        self.check({"rateLimits": {"primary": window}}, *CODEX, short=0)

    def test_exhausted_codex_window_rejects_invalid_permission_flags(self):
        window = {"usedPercent": 100, "resetsAt": RESET}
        for allowed in (0, 1, "false"):
            with self.subTest(allowed=allowed):
                data = {"rateLimits": {"limitId": "codex", "primary": dict(
                    window, ordinaryUsageAllowed=allowed)}}
                self.reject(data, *CODEX)
                self.reject(data, *CODEX_INVENTORY)
        self.check({"rateLimits": {"primary": dict(window, ordinaryUsageAllowed=False)}},
                   *CODEX, short=0)

    def test_missing_codex_bucket_says_what_to_check(self):
        data = {"rateLimitsByLimitId": {
            "other": {"primary": {"usedPercent": 0, "resetsAt": RESET}}}}
        for args in ((*CODEX, "--limit-id", "codex"), CODEX_INVENTORY):
            with self.subTest(args=args):
                self.assertEqual(self.reject(data, *args, why=NO_BUCKET), 1)
                # An older report holds one bucket, named otherwise or not at all.
                for limit in ({"limitId": PRIVATE}, {}):
                    self.assertEqual(self.reject({"rateLimits": limit}, *args, why=NO_BUCKET), 1)

    def test_a_report_without_codex_limits_says_what_is_missing(self):
        why = ("The Codex usage report has no rateLimits object. Check that Codex is "
               "signed in and up to date, or pipe a fresh account/rateLimits/read result.")
        for data in ({}, {"result": {}}, {"rate_limits": {}}):
            for args in (CODEX, CODEX_INVENTORY):
                with self.subTest(data=data, args=args):
                    self.assertEqual(self.reject(data, *args, why=why), 1)

    def test_codex_rejects_invalid_limit_ids(self):
        window = {"usedPercent": 0, "resetsAt": RESET}
        for limit_id in (True, 0, 7, ""):
            with self.subTest(limit_id=limit_id):
                self.reject(
                    {"rateLimits": {"limitId": limit_id, "primary": window}}, *CODEX
                )
        self.check({"rateLimits": {"primary": window}}, *CODEX, short=10000)

    def test_codex_errors_never_authorize_work(self):
        window = {"usedPercent": 0, "resetsAt": RESET}
        limit = {"limitId": "codex", "primary": window}
        for bad in (dict(limit, error=PRIVATE), dict(limit, primary=dict(window, error=PRIVATE))):
            data = {"rateLimits": bad}
            self.reject(data, *CODEX)
            self.reject(data, *CODEX_INVENTORY)

    def test_codex_null_access_flags_never_authorize_work(self):
        window = {"usedPercent": 0, "resetsAt": RESET}
        limit = {"limitId": "codex", "primary": window}
        for flag in ("spendControlReached", "disabled", "permissionDenied",
                     "hasPermission", "enabled"):
            for data in (
                {"rateLimits": limit, flag: None},
                {"result": {"rateLimits": limit, flag: None}},
                {"rateLimits": dict(limit, **{flag: None})},
                {"rateLimits": dict(limit, primary=dict(window, **{flag: None}))},
            ):
                with self.subTest(flag=flag, data=data):
                    self.reject(data, *CODEX)
                    self.reject(data, *CODEX_INVENTORY)
        self.check({"rateLimits": limit}, *CODEX, short=10000)

    def test_codex_null_ordinary_usage_permission_never_authorizes_work(self):
        for used in (0, 100):
            window = {"usedPercent": used, "resetsAt": RESET}
            limit = {"limitId": "codex", "primary": window}
            for data in (
                {"rateLimits": limit, "ordinaryUsageAllowed": None},
                {"result": {"rateLimits": limit, "ordinaryUsageAllowed": None}},
                {"rateLimits": dict(limit, ordinaryUsageAllowed=None)},
                {"rateLimits": dict(limit, primary=dict(window, ordinaryUsageAllowed=None))},
            ):
                with self.subTest(used=used, data=data):
                    self.reject(data, *CODEX)
                    self.reject(data, *CODEX_INVENTORY)
            self.check({"rateLimits": limit}, *CODEX, short=10000 - used * 100)

    def test_codex_access_reads_each_flag_once(self):
        reads = []

        class Record(dict):
            def get(self, key, default=None):
                reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        flags = dict(spendControlReached=False, disabled=False, permissionDenied=False,
                     hasPermission=True, enabled=True)
        for _ in range(64):
            usage.require_codex_access(Record(flags))
        self.assertEqual(reads, list(flags) * 64)

    def test_codex_limits_reads_unwrapped_access_flags_once(self):
        reads = []
        flags = dict(spendControlReached=False, disabled=False, permissionDenied=False,
                     hasPermission=True, enabled=True)

        class Record(dict):
            def get(self, key, default=None):
                if key in flags:
                    reads.append(key)
                return super().get(key, default)

        limit = {"limitId": "codex", "primary": {"usedPercent": 0, "resetsAt": RESET}}
        for _ in range(64):
            data = Record(flags, rateLimits=limit)
            self.assertEqual(usage.codex_limits(data, None), (limit, None))
        self.assertEqual(reads, list(flags) * 64)

    def test_codex_outer_access_blocks_never_authorize_work(self):
        limit = {"limitId": "codex", "primary": {"usedPercent": 0, "resetsAt": RESET}}
        data = {"result": {"rateLimits": limit}}
        self.check(data, *CODEX, short=10000)
        for block in (
            {"permissionDenied": True},
            {"spendControlReached": True},
            {"disabled": True},
            {"hasPermission": False},
            {"enabled": False},
        ):
            with self.subTest(block=block):
                self.reject(dict(data, **block), *CODEX)
                self.reject(dict(data, **block), *CODEX_INVENTORY)

    def test_codex_outer_plan_block_applies_to_wrapped_results(self):
        window = {"usedPercent": 0, "resetsAt": RESET}
        data = {"ordinaryUsageAllowed": False, "result": {
            "rateLimits": {"limitId": "codex", "primary": window}}}
        self.reject(data, *CODEX)
        self.reject(data, *CODEX_INVENTORY)
        window["usedPercent"] = 100
        self.check(data, *CODEX, short=0)
        self.assertEqual(self.codex_inventory(data)["primary"]["remaining_bps"], 0)

    def test_codex_reading_reads_each_aliased_window_once(self):
        reads = []

        class View(dict):
            def get(self, key, default=None):
                if key == "primary":
                    reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                if key == "primary":
                    reads.append(key)
                return super().__getitem__(key)

        primary = {"usedPercent": 25, "resetsAt": RESET}
        alias = View(primary=dict(primary))
        for _ in range(64):
            self.assertEqual(
                usage.codex_reading({"primary": primary}, alias, "primary", RESET - 1),
                (7500, RESET, None),
            )
        self.assertEqual(reads, ["primary"] * 64)

    def test_codex_window_reads_each_balance_once(self):
        reads = []

        class Window(dict):
            def __getitem__(self, key):
                if key == "usedPercent":
                    reads.append(key)
                return super().__getitem__(key)

        for used in range(64):
            window = Window(usedPercent=used, resetsAt=RESET)
            self.assertEqual(usage.codex_window(window, RESET - 1),
                             (10000 - used * 100, RESET, None))
        self.assertEqual(len(reads), 64)

    def test_codex_plan_block_requires_an_explicit_exhausted_window(self):
        window = {"usedPercent": 99.999, "resetsAt": RESET}
        data = {"rateLimits": {"limitId": "codex", "primary": window},
                "ordinaryUsageAllowed": False}
        self.reject(data, *CODEX)
        self.reject(data, *CODEX_INVENTORY)
        window["usedPercent"] = 100
        self.check(data, *CODEX, short=0)
        self.assertEqual(self.codex_inventory(data)["primary"]["remaining_bps"], 0)

    def test_a_used_up_codex_plan_shows_nothing_left_and_when_it_returns(self):
        used = {"windowDurationMins": 10080, "usedPercent": 100, "resetsAt": RESET}
        limit = {"limitId": "codex", "primary": used, "secondary": None, "rateLimitReachedType": "rate_limit_reached"}
        data = {"ordinaryUsageAllowed": False, "rateLimits": limit, "rateLimitsByLimitId": {"codex": limit}}
        self.check(data, *CODEX, "--limit-id", "codex", "--require-complete", short=0)
        self.assertEqual(self.codex_inventory(data)["primary"],
                         {"remaining_bps": 0, "reset_at": RESET, "duration_minutes": 10080})
        # The window that ran out has to be among those that were asked for.
        both = dict(limit, primary=dict(used, usedPercent=20), secondary=used)
        data["rateLimits"] = data["rateLimitsByLimitId"]["codex"] = both
        self.check(data, *CODEX, "--map", "secondary=week", short=8000, week=0)
        self.reject(data, *CODEX)
        self.reject(dict(data, disabled=True), *CODEX, "--map", "secondary=week")
        self.reject(dict(data, ordinaryUsageAllowed="no"), *CODEX, "--map", "secondary=week")

    def test_codex_same_bucket_respects_both_balances_and_earliest_reset(self):
        default = {
            "limitId": "codex",
            "primary": {"usedPercent": 100, "resetsAt": RESET + 1},
            "secondary": {"usedPercent": 10, "resetsAt": RESET},
        }
        # A map key identifies the bucket even if its redundant limitId is absent.
        named = {
            "primary": {"usedPercent": 0, "resetsAt": RESET},
            "secondary": {"usedPercent": 99.99, "resetsAt": RESET + 1},
        }
        both = {"rateLimits": default, "rateLimitsByLimitId": {"codex": named}}
        for selector in ((), ("--limit-id", "codex")):
            args = (*CODEX, *selector, "--map", "secondary=week")
            self.check({"result": both}, *args, short=0, week=1)
            earlier = dict(default, primary=dict(default["primary"], usedPercent=0.00001))
            self.check(dict(both, rateLimits=earlier), *args, short=9999, week=1)

    def test_codex_optional_duration_is_valid_and_agrees_across_views(self):
        row = {"usedPercent": 10, "resetsAt": RESET}
        for invalid in (False, True, 0, -1, 300.0, "300", 10**63):
            bad = dict(row, windowDurationMins=invalid)
            self.reject({"rateLimits": {"primary": bad}}, *CODEX)
            self.reject({"rateLimits": {"limitId": "codex", "primary": bad}}, *CODEX_INVENTORY)

        with self.assertRaises(ValueError):
            usage.codex_window(dict(row, windowDurationMins=10081), RESET - 1)

        default = {"limitId": "codex", "primary": dict(row, windowDurationMins=300)}
        named = dict(row, usedPercent=5, resetsAt=RESET + 1)
        for selector in ((), ("--limit-id", "codex")):
            for extra in ({}, {"windowDurationMins": None}, {"windowDurationMins": 300}):
                buckets = {"codex": {"primary": dict(named, **extra)}}
                self.check(
                    {"rateLimits": default, "rateLimitsByLimitId": buckets},
                    *CODEX,
                    *selector,
                    short=9000,
                )
            for mismatch in (10080, 300.0):
                buckets = {"codex": {"primary": dict(named, windowDurationMins=mismatch)}}
                self.reject(
                    {"rateLimits": default, "rateLimitsByLimitId": buckets}, *CODEX, *selector
                )

    def test_codex_same_id_denial_or_staleness_never_grants_capacity(self):
        primary = {"usedPercent": 0, "resetsAt": RESET}
        healthy = {"limitId": "codex", "primary": primary}
        for change in (
            {"ordinaryUsageAllowed": False},
            {"primary": dict(primary, spendControlReached=True)},
            {"primary": dict(primary, resetsAt=0)},
            {"primary": dict(primary, resetsAt=RESET * 1000)},
            {"primary": dict(primary, usedPercent=True)},
        ):
            bad = dict(healthy, **change)
            for default, named, selection in (
                (bad, healthy, ("--limit-id", "codex")), (healthy, bad, ())
            ):
                with self.subTest(change=change, selection=selection):
                    self.reject(
                        {"rateLimits": default, "rateLimitsByLimitId": {"codex": named}},
                        *CODEX, *selection,
                    )
        # Independent buckets and explicitly unmapped windows cannot veto this selection.
        blocked = dict(healthy, limitId="other", disabled=True)
        selected = dict(healthy, secondary=dict(primary, disabled=True))
        self.check({"rateLimits": blocked, "rateLimitsByLimitId": {"codex": selected}},
                   *CODEX, "--limit-id", "codex", short=10000)
        self.check({"rateLimits": selected, "rateLimitsByLimitId": {"other": blocked}},
                   *CODEX, short=10000)
        self.check({"rateLimits": selected, "rateLimitsByLimitId": {"codex": healthy}},
                   *CODEX, "--limit-id", "codex", short=10000)

    def test_google_and_agy_read_each_fraction_once(self):
        reads = []

        class Window(dict):
            def __getitem__(self, key):
                if key == "remaining_fraction":
                    reads.append(key)
                return super().__getitem__(key)

        for provider in ("antigravity", "agy"):
            reads.clear()
            for _ in range(64):
                window = Window(remaining_fraction=1, reset_time=STAMP)
                if provider == "agy":
                    data = agy()
                    data["command"]["data"]["groups"][-1]["buckets"] = [
                        dict(window="5h", **window)
                    ]
                    data["command"]["data"]["groups"][-1]["buckets"][0] = window
                    window["window"] = "5h"
                    mappings = {"5h": "short"}
                else:
                    data = {"quota": {"bucket": window}}
                    mappings = {"bucket": "short"}
                result = usage.normalize(data, provider, mappings, None,
                                         "Gemini Models", RESET - 60)
                self.assertEqual(result["windows"]["short"],
                                 {"remaining_bps": 10000, "reset_at": RESET})
            self.assertEqual(len(reads), 64)

    def test_google_status_line_and_utc_offsets(self):
        bucket = {"remaining_fraction": 0.023499, "reset_time": STAMP, "disabled": False}
        data = {"quota": {"bucket": bucket}, "transcript_path": PRIVATE}
        self.check(data, *GOOGLE, short=234)
        offset = datetime.fromtimestamp(RESET + 3600, timezone.utc)
        bucket.update(
            reset_time=offset.strftime("%Y-%m-%dT%H:%M:%S.123456789+01:00"), remaining_fraction=1
        )
        self.check(data, *GOOGLE, short=10000)
        bucket["remaining_fraction"] = 0
        self.check(data, *GOOGLE, short=0)

    def test_rfc3339_lowercase_designator_keeps_the_utc_instant(self):
        bucket = {"remaining_fraction": 1, "reset_time": STAMP[:-1].lower() + "z"}
        self.check({"quota": {"bucket": bucket}}, *GOOGLE, short=10000)

    def test_reset_seconds_accepts_nanoseconds_with_a_python_39_parser(self):
        parse = usage.datetime.fromisoformat

        def python39(text):
            fraction = text.partition(".")[2].split("+", 1)[0].split("-", 1)[0]
            if fraction and len(fraction) not in (3, 6):
                raise ValueError()
            return parse(text)

        with _DIRECT, patch.object(usage, "datetime", Mock(fromisoformat=python39)):
            self.assertEqual(usage.reset_seconds(STAMP[:-1] + ".123456789Z"), RESET)

    def test_reset_seconds_reuses_compiled_timestamp_pattern(self):
        with _DIRECT, patch.object(usage.re, "fullmatch", wraps=usage.re.fullmatch) as fullmatch:
            readings = [usage.reset_seconds(STAMP) for _ in range(64)]
        self.assertEqual(readings, [RESET] * 64)
        self.assertEqual(fullmatch.call_count, 0)

    def test_reset_seconds_reuses_timestamp_conversion(self):
        clear = getattr(usage.reset_seconds, "cache_clear", None)
        parse = Mock(side_effect=usage.datetime.fromisoformat)
        with _DIRECT, patch.object(usage, "datetime", Mock(fromisoformat=parse)):
            if clear:
                clear()
            readings = [usage.reset_seconds(STAMP) for _ in range(64)]
        self.assertEqual(readings, [RESET] * 64)
        self.assertEqual(parse.call_count, 1)

    def test_agy_exact_named_group_and_window(self):
        data = agy()
        self.check(data, *AGY, "--map", "weekly=week", short=9876, week=100)
        self.reject(data, "agy", "--map", "5h=short")
        self.reject(data, "agy", "--group", "Gemini", "--map", "5h=short", why=NO_GROUP)
        self.reject(data, *AGY, "--map", "unknown=second", why=(
            "The configured agy window is not in the usage report. Pipe the same "
            "snapshot into usage.py agy --inventory to list the group's windows."
        ))
        self.reject(dict(data, status="ERROR"), *AGY)
        self.reject(dict(data, num_turns=1), *AGY)
        self.reject(dict(data, num_turns=False), *AGY)
        data["command"]["name"] = "chat"
        self.reject(data, *AGY)

    def test_fetched_agy_guidance_says_to_fetch_the_inventory(self):
        self.fake_cli(
            "agy",
            """
assert sys.argv[1:] == ["usage", "--json"]
print(json.dumps(%r))
"""
            % agy(),
        )
        missing_group = ("agy", "--group", "No Such Group", "--map", "5h=short", "--fetch")
        missing_window = (
            "agy", "--group", "Gemini Models", "--map", "unknown=second", "--fetch"
        )
        cases = (
            (missing_group, "The configured agy group is not in the usage report. Run usage.py "
                             "agy --inventory --fetch to list the exact group names."),
            (missing_window, "The configured agy window is not in the usage report. Run usage.py "
                              "agy --inventory --fetch to list the group's windows."),
        )
        for args, why in cases:
            with self.subTest(args=args):
                self.assertEqual(self.reject(PRIVATE, *args, why=why), 1)

    def test_missing_agy_window_guidance_lists_available_windows(self):
        data = agy()
        result = self.invoke(data, *AGY, "--map", "unknown=second")
        self.assertEqual(result.returncode, 1)
        self.assertIn("usage.py agy --inventory", json.loads(result.stdout)["reason"])
        group = next(row for row in self.inventory(data) if row["name"] == "Gemini Models")
        self.assertEqual(group["5h"]["state"], "reported")
        self.assertEqual(group["weekly"]["state"], "reported")

    def test_missing_agy_group_guidance_includes_the_required_provider(self):
        data = agy()
        result = self.invoke(data, "agy", "--group", "No Such Group", "--map", "5h=short")
        self.assertEqual(result.returncode, 1)
        self.assertIn("usage.py agy --inventory", json.loads(result.stdout)["reason"])
        listed = self.invoke(data, "agy", "--inventory")
        self.assertEqual(listed.returncode, 0, listed.stderr)
        self.assertIn("Gemini Models", [row["name"] for row in json.loads(listed.stdout)["groups"]])

    def test_an_absent_agy_group_says_how_to_list_exact_names(self):
        self.reject(
            agy(), "agy", "--group", "No Such Group", "--map", "5h=short", why=NO_GROUP
        )

    def test_agy_inventory_and_collector_reject_conflicting_evidence(self):
        data = agy()
        collision = agy()
        groups = collision["command"]["data"]["groups"]
        groups.append(dict(groups[-1], name="gemini MODELS", disabled=True))
        for bad in (
            dict(data, error={"message": PRIVATE}),
            dict(data, command=dict(data["command"], error=PRIVATE)),
            collision,
        ):
            self.reject(bad, *AGY)
            self.reject(bad, *INVENTORY)
        # An independent disabled group cannot invalidate the selected one.
        groups[-1]["name"] = "Gemini Models Preview"
        self.check(collision, *AGY, short=9876)
        self.assertEqual(self.inventory(collision)[-1]["5h"], {"state": "disabled"})
        self.reject(collision, "agy", "--group", "gemini models", "--map", "5h=short", why=NO_GROUP)

    def test_agy_disabled_usage_data_never_authorizes_work(self):
        for disabled in (True, "false", 0, None):
            data = agy()
            data["command"]["data"]["disabled"] = disabled
            with self.subTest(disabled=disabled):
                self.reject(data, *AGY)
                self.reject(data, *INVENTORY)
        data = agy()
        data["command"]["data"]["disabled"] = False
        self.check(data, *AGY, short=9876)
        self.assertEqual(self.inventory(data), self.inventory(agy()))

    def test_agy_disabled_command_never_authorizes_work(self):
        for disabled in (True, "false", 0, None):
            data = agy()
            data["command"]["disabled"] = disabled
            with self.subTest(disabled=disabled):
                self.reject(data, *AGY)
                self.reject(data, *INVENTORY)
        data = agy()
        data["command"]["disabled"] = False
        self.check(data, *AGY, short=9876)
        self.assertEqual(self.inventory(data), self.inventory(agy()))

    def test_agy_usage_data_error_never_authorizes_work(self):
        data = agy()
        data["command"]["data"]["error"] = PRIVATE
        self.reject(data, *AGY)
        self.reject(data, *INVENTORY)

    def test_agy_rejects_oversized_reports_before_authorizing_work(self):
        data = agy()
        selected = data["command"]["data"]["groups"].pop()
        data["command"]["data"]["groups"] = [
            {"name": f"Group {i}", "buckets": []} for i in range(32)
        ] + [selected]
        self.reject(data, *AGY)

        data = agy()
        buckets = data["command"]["data"]["groups"][-1]["buckets"]
        buckets.extend(
            {"window": f"extra-{i}", "remaining_fraction": 1, "reset_time": STAMP}
            for i in range(31)
        )
        self.reject(data, *AGY)

    def test_agy_reads_command_data_once_per_report(self):
        reads = []

        class Command(dict):
            def __getitem__(self, key):
                if key == "data":
                    reads.append(key)
                return super().__getitem__(key)

        for _ in range(64):
            data = agy()
            groups = data["command"]["data"]["groups"]
            data["command"] = Command(data["command"])
            self.assertEqual(usage.agy_groups(data), groups)
        self.assertEqual(reads, ["data"] * 64)

    def test_agy_reads_each_turn_count_once(self):
        reads = []

        class Report(dict):
            def __getitem__(self, key):
                if key == "num_turns":
                    reads.append(key)
                return super().__getitem__(key)

        for _ in range(64):
            data = Report(agy())
            self.assertEqual(usage.agy_groups(data), data["command"]["data"]["groups"])
        self.assertEqual(reads, ["num_turns"] * 64)

    def test_agy_group_names_are_folded_once_each(self):
        folds = []

        class Name(str):
            def casefold(self):
                folds.append(str(self))
                return str.casefold(self)

        data = agy()
        for count in (2, 32):
            folds.clear()
            names = [f"Group {i}" for i in range(count)]
            groups = [{"name": Name(name), "buckets": []} for name in names]
            data["command"]["data"]["groups"] = groups
            self.assertEqual(usage.agy_groups(data), groups)
            self.assertEqual(folds, names)

    def test_agy_inventory_rejects_oversized_groups_before_folding_names(self):
        folds = []

        class Name(str):
            def casefold(self):
                folds.append(1)
                return super().casefold()

        data = agy()
        for count in (33, 1000):
            data["command"]["data"]["groups"] = [
                {"name": Name(f"Group {i}"), "buckets": []} for i in range(count)
            ]
            with self.assertRaises(ValueError):
                usage.agy_inventory(data, RESET - 60)
            self.assertEqual(folds, [])

    def test_agy_selecting_a_group_scans_the_rows_once(self):
        scans = []

        class Rows(list):
            def __iter__(self):
                scans.append(1)
                return super().__iter__()

        data = agy()
        rows = Rows(data["command"]["data"]["groups"])
        data["command"]["data"]["groups"] = rows
        self.assertIn("5h", usage.agy_limits(data, "Gemini Models"))
        self.assertEqual(scans, [1])

    def test_agy_limits_rejects_none_group_even_with_one_group(self):
        data = agy()
        data["command"]["data"]["groups"] = data["command"]["data"]["groups"][-1:]
        with self.assertRaises(ValueError):
            usage.agy_limits(data, None)

    def test_agy_inventory_reuses_compiled_group_pattern(self):
        data = agy()
        data["command"]["data"]["groups"] = [
            {"name": f"Group {i}", "buckets": []} for i in range(32)
        ]
        with _DIRECT, patch.object(usage.re, "fullmatch", wraps=usage.re.fullmatch) as fullmatch:
            report = usage.agy_inventory(data, RESET - 60)
        self.assertEqual(len(report["groups"]), 32)
        self.assertEqual(fullmatch.call_count, 0)

    def test_agy_inventory_reads_each_bucket_disabled_flag_once(self):
        reads = []

        class Bucket(dict):
            def get(self, key, default=None):
                if key == "disabled":
                    reads.append(1)
                return super().get(key, default)

        for _ in range(64):
            bucket = Bucket(remaining_fraction=1, reset_time=STAMP)
            self.assertEqual(usage.agy_reading(bucket, False, RESET - 60),
                             {"state": "reported", "remaining_bps": 10000,
                              "reset_at": RESET})
        self.assertEqual(len(reads), 64)

    def test_agy_inventory_reads_each_reset_time_once(self):
        reads = []

        class Bucket(dict):
            def get(self, key, default=None):
                if key == "reset_time":
                    reads.append(self["window"])
                return super().get(key, default)

            def __getitem__(self, key):
                if key == "reset_time":
                    reads.append(self["window"])
                return super().__getitem__(key)

        data = agy()
        groups = data["command"]["data"]["groups"]
        groups[-1]["buckets"] = [
            Bucket(window=window, remaining_fraction=1, reset_time=STAMP)
            for window in ("5h", "weekly")
        ]
        report = usage.agy_inventory(data, RESET - 60)
        group = report["groups"][-1]
        self.assertEqual(group["5h"]["reset_at"], RESET)
        self.assertEqual(group["weekly"]["reset_at"], RESET)
        self.assertEqual(reads, ["5h", "weekly"])

    def inventory(self, data, *args):
        before = int(time.time())
        result = self.invoke(data, *INVENTORY, *args)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertNotIn(PRIVATE.encode(), result.stdout)
        report = json.loads(result.stdout)
        stamp = report.pop("observed_at")
        self.assertIs(type(stamp), int)
        self.assertLessEqual(before, stamp)
        self.assertLessEqual(stamp, int(time.time()))
        rows = report.pop("groups")
        self.assertEqual(report, {"version": 1, "source": "agy"})
        return rows

    def test_agy_inventory_stdin_and_one_read_only_fetch(self):
        data = agy()
        groups = data["command"]["data"]["groups"]
        groups[0]["buckets"].append({"window": "daily", "name": PRIVATE})
        groups[1]["account"] = PRIVATE
        reported = {"state": "reported", "reset_at": RESET}
        expected = [
            {
                "name": "Other",
                "5h": dict(reported, remaining_bps=10000),
                "weekly": {"state": "unknown"},
            },
            {
                "name": "Gemini Models",
                "5h": dict(reported, remaining_bps=9876),
                "weekly": dict(reported, remaining_bps=100),
            },
        ]
        self.assertEqual(self.inventory(data), expected)
        home = self.fake_cli(
            "agy",
            """
assert sys.argv[1:] == ["usage", "--json"] and sys.stdin.read() == ""
(home / "once").touch(exist_ok=False)
print(json.dumps(%r))
"""
            % data,
        )
        self.assertEqual(self.inventory(PRIVATE, "--fetch", "--timeout", "3"), expected)
        self.assertTrue((home / "once").is_file())
        self.assertFalse(Path((home / "called").read_text()).exists())

    def test_inventory_fetch_skips_model_lists_when_spool_models_is_set(self):
        data = agy()
        home = self.fake_cli(
            "agy",
            """
if sys.argv[1:] == ["models"]:
    (home / "models").touch()
    sys.exit()
assert sys.argv[1:] == ["usage", "--json"] and sys.stdin.read() == ""
print(json.dumps(%r))
"""
            % data,
        )
        self.env["SPOOL_MODELS"] = "1"
        self.inventory(PRIVATE, "--fetch", "--timeout", "3")
        self.assertFalse((home / "models").exists())
        report = {
            "rateLimitsByLimitId": {"codex": {"primary": {"usedPercent": 55, "resetsAt": RESET}}}
        }
        home = self.fake_cli(
            "codex",
            """
input()
print(json.dumps({"id": 1, "result": {}}), flush=True)
input(); input()
print(json.dumps({"id": 2, "result": %r}), flush=True)
assert sys.stdin.read() == ""
(home / "finished").touch()
"""
            % report,
        )
        self.env["SPOOL_MODELS"] = "1"
        self.assertEqual(
            self.codex_inventory(PRIVATE, "--fetch"),
            {"recommended_track": "codex", "primary": {"remaining_bps": 4500, "reset_at": RESET}},
        )
        self.assertTrue((home / "finished").is_file())

    def test_only_an_exact_spool_models_opt_in_fetches_model_lists(self):
        data = agy()
        home = self.fake_cli(
            "agy",
            """
if sys.argv[1:] == ["models"]:
    (home / "models").touch()
    sys.exit()
assert sys.argv[1:] == ["usage", "--json"] and sys.stdin.read() == ""
print(json.dumps(%r))
"""
            % data,
        )
        self.env["SPOOL_MODELS"] = "0"
        self.check(PRIVATE, *AGY, "--fetch", "--timeout", "3", short=9876)
        self.assertFalse((home / "models").exists())

    def test_agy_inventory_independent_partial_and_exhausted_windows(self):
        data = agy()
        groups = data["command"]["data"]["groups"]
        first = groups[0]["buckets"][0]
        first.pop("reset_time")
        week, short = groups[1]["buckets"]
        short["disabled"] = True
        week["remaining_fraction"] = 0
        seen = self.inventory(data)
        self.assertEqual(seen[0]["5h"], {"state": "reset_unknown", "remaining_bps": 10000})
        self.assertEqual(seen[1]["5h"], {"state": "disabled"})
        self.assertEqual(
            seen[1]["weekly"],
            {
                "state": "exhausted",
                "remaining_bps": 0,
                "reset_at": RESET,
            },
        )
        week["remaining_fraction"] = 0.00001
        groups[0]["disabled"] = True
        seen = self.inventory(data)
        self.assertEqual(seen[0]["5h"], {"state": "disabled"})
        self.assertEqual(
            seen[1]["weekly"],
            {
                "state": "reported",
                "remaining_bps": 0,
                "reset_at": RESET,
            },
        )
        week.pop("remaining_fraction")
        week["remaining_amount"] = 11
        self.assertEqual(self.inventory(data)[1]["weekly"], {"state": "unknown"})
        for change in (
            {"remaining_fraction": True},
            {"remaining_fraction": 2},
            {"disabled": 0},
            {"reset_time": "1970-01-01T00:00:00Z"},
            {"reset_time": PRIVATE},
        ):
            groups[1]["buckets"][0] = dict(
                {"window": "weekly", "remaining_fraction": 1, "reset_time": STAMP}, **change
            )
            self.assertEqual(self.inventory(data)[1]["weekly"], {"state": "unknown"})

    def test_agy_inventory_rejects_ambiguity_and_invalid_flags_before_fetch(self):
        data = agy()
        self.reject(dict(data, num_turns=1), *INVENTORY)
        self.reject(dict(data, status="ERROR"), *INVENTORY)
        groups = data["command"]["data"]["groups"]
        for malformed in (
            [],
            [dict(groups[0], name="A" * 97)],
            [dict(groups[0], name="a\n" + PRIVATE)],
            [dict(groups[0], name="a@example.org")],
            [dict(groups[0], name="a/../" + PRIVATE)],
            [dict(groups[0], name="other"), groups[0]],
            [dict(groups[0], disabled=0)],
            [dict(groups[0], buckets=groups[0]["buckets"] * 2)],
            [dict(groups[0], buckets=[{}] * 33)],
            [dict(groups[0], name=f"Group {i}") for i in range(33)],
        ):
            data["command"]["data"]["groups"] = malformed
            self.reject(data, *INVENTORY)
        home = self.fake_cli("agy", "raise SystemExit(2)")
        for extra in (("--map", "5h=a"), ("--limit-id", "a"), ("--group", PRIVATE)):
            self.reject({}, *INVENTORY, "--fetch", *extra)
        self.reject({}, *INVENTORY, "--require-complete", "--fetch")
        self.reject({}, "antigravity", "--inventory")
        self.assertFalse((home / "called").exists())

    def test_agy_disabled_short_is_never_extrapolated_from_a_positive_fraction(self):
        data = agy()
        week, short = data["command"]["data"]["groups"][-1]["buckets"]
        short["disabled"] = True
        del short["reset_time"]
        args = (*AGY, "--map", "weekly=week")
        self.reject(data, *args)
        # A fraction below one basis point still is not an explicit zero.
        week["remaining_fraction"] = 0.00009
        self.reject(data, *args)
        week["remaining_fraction"] = 0
        result = self.invoke(data, *args)
        self.assertEqual(result.returncode, 0)
        output = json.loads(result.stdout)
        self.assertEqual(output["disabled_windows"], ["short"])
        self.assertEqual(output["windows"], {"week": {"remaining_bps": 0, "reset_at": RESET}})
        self.reject(data, *AGY)

    def test_agy_ambiguous_and_disabled_quota(self):
        data = agy()
        groups = data["command"]["data"]["groups"]
        groups.append(groups[-1])
        self.reject(data, *AGY)
        groups.pop()
        buckets = groups[-1]["buckets"]
        buckets.append(buckets[-1])
        self.reject(data, *AGY)
        buckets.pop()
        buckets[-1]["disabled"] = True
        self.reject(data, *AGY)

    def test_unknown_cannot_become_available(self):
        for invalid in (True, None, "0", -0.1, 100.1, float("inf"), float("nan")):
            self.reject(
                {"rate_limits": {"five_hour": {"used_percentage": invalid, "resets_at": RESET}}},
                *CLAUDE,
            )
        for reset in (0, int(time.time()), str(RESET), RESET * 1000, True, None):
            self.reject({"rateLimits": {"primary": {"usedPercent": 0, "resetsAt": reset}}}, *CODEX)
        for change in (
            {"remaining_fraction": 1.1},
            {"remaining_fraction": -0.1},
            {"remaining_fraction": True},
            {"disabled": True},
            {"disabled": "false"},
            {"reset_time": STAMP[:-1]},
            {"reset_time": "2040-01-01T00:00:00+01:90"},
        ):
            bucket = {"remaining_fraction": 1, "reset_time": STAMP, **change}
            self.reject({"quota": {"bucket": bucket}}, *GOOGLE)
        self.reject({"quota": {"bucket": {"remaining_amount": 30, "reset_time": STAMP}}}, *GOOGLE)
        self.reject(
            {"quota": {"bucket": {"remaining_fraction": 1, "reset_in_seconds": 30}}}, *GOOGLE
        )

    def test_atomic_mapping_and_invalid_inputs_do_not_echo(self):
        data = {"rate_limits": {"five_hour": {"used_percentage": 0, "resets_at": RESET}}}
        for extra in (
            ("--map", "five_hour=second"),
            ("--map", "seven_day=short"),
            ("--limit-id", PRIVATE),
            ("--unknown", PRIVATE),
            ("--group", PRIVATE),
        ):
            self.reject(data, *CLAUDE, *extra)
        self.reject(data, *CLAUDE, "--map", "seven_day=other", why=(
            "The configured window is not in the usage report. Check the --map source names."))
        self.reject(data, "claude", "--map", "five_hour=../" + PRIVATE)
        self.reject(data, "claude")
        self.reject(
            json.dumps(data)
            .replace('"used_percentage":', '"used_percentage":42,"used_percentage":')
            .encode(),
            *CLAUDE,
        )
        for bad in (
            b"\xff",
            PRIVATE.encode(),
            b"[]" * 2,
            b"[" * 5000,
            b" " * (2 * 1024 * 1024) + json.dumps(data).encode(),
        ):
            self.reject(bad, *CLAUDE)

    def test_mappings_for_checks_duplicate_targets_without_scanning(self):
        checks = 0

        class Target(str):
            def __eq__(self, other):
                nonlocal checks
                checks += 1
                return super().__eq__(other)

            __hash__ = str.__hash__

        class Mapping(str):
            def rpartition(self, sep):
                source, mid, target = super().rpartition(sep)
                return source, mid, Target(target)

        mappings = [Mapping(f"s{i}=t{i}") for i in range(64)]
        parsed = usage.mappings_for("antigravity", mappings)
        self.assertEqual(len(parsed), 64)
        self.assertLess(checks, 64)
        with self.assertRaises(ValueError):
            usage.mappings_for("antigravity", ["a=dup", "b=dup"])

    def test_mappings_for_reuses_compiled_target_pattern(self):
        mappings = [f"s{i}=t{i}" for i in range(64)]
        with _DIRECT, patch.object(usage.re, "fullmatch", wraps=usage.re.fullmatch) as fullmatch:
            parsed = usage.mappings_for("antigravity", mappings)
        self.assertEqual(len(parsed), 64)
        self.assertEqual(fullmatch.call_count, 0)

    def test_read_codex_checks_model_names_with_one_pattern_call(self):
        rows = [
            {
                "model": f"gpt-6.{i}-sol",
                "isDefault": i == 0,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
            }
            for i in range(80)
        ]
        checked = []
        pattern = getattr(usage, "_MODELS", usage._MODEL)

        class Models:
            def fullmatch(self, value):
                checked.append(value)
                return pattern.fullmatch(value)

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        models_pattern = Models()
        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ), patch.object(usage, "_MODEL", models_pattern), patch.object(
            usage, "_MODELS", models_pattern, create=True
        ):
            _, models = usage.read_codex(Mock())
        self.assertEqual(len(models), 81)
        self.assertEqual(len(checked), 1)
        self.assertEqual(checked[0].count("\n"), len(rows) - 1)

    def test_read_codex_reuses_compiled_model_and_effort_patterns(self):
        rows = [
            {
                "model": f"gpt-6.{i}-sol",
                "isDefault": i == 0,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [
                    {"reasoningEffort": level} for level in ("low", "medium", "high", "max")
                ],
            }
            for i in range(20)
        ]

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ), patch.object(usage.re, "fullmatch", wraps=usage.re.fullmatch) as fullmatch:
            _, models = usage.read_codex(Mock())
        self.assertEqual(len(models), 21)
        self.assertEqual(fullmatch.call_count, 0)

    def test_read_codex_builds_effort_lists_without_a_second_pass(self):
        hashes = []

        class Effort(str):
            def __hash__(self):
                hashes.append(str(self))
                return super().__hash__()

        rows = [
            {
                "model": f"gpt-6.{i}-sol",
                "isDefault": i == 0,
                "defaultReasoningEffort": Effort("medium"),
                "supportedReasoningEfforts": [
                    {"reasoningEffort": Effort(level)} for level in ("medium", "low", "medium")
                ],
            }
            for i in range(8)
        ]

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ):
            _, models = usage.read_codex(Mock())
        self.assertEqual(models["gpt-6.0-sol"]["efforts"], ["medium", "low"])
        self.assertLessEqual(len(hashes), 5 * len(rows))

    def test_read_codex_deduplicates_efforts_with_one_lookup_each(self):
        hashes = []

        class Effort(str):
            def __hash__(self):
                hashes.append(str(self))
                return super().__hash__()

        rows = [
            {
                "model": f"gpt-6.{i}-sol",
                "isDefault": i == 0,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [
                    {"reasoningEffort": Effort(level)} for level in ("medium", "low", "medium")
                ],
            }
            for i in range(8)
        ]

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ):
            _, models = usage.read_codex(Mock())
        self.assertEqual(models["gpt-6.0-sol"]["efforts"], ["medium", "low"])
        self.assertEqual(len(hashes), 3 * len(rows))

    def test_read_codex_validates_a_repeated_effort_once_per_model(self):
        rows = [
            {
                "model": f"gpt-6.{i}-sol",
                "isDefault": i == 0,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [
                    {"reasoningEffort": level} for level in ("medium", "low", "medium")
                ],
            }
            for i in range(8)
        ]
        checked = []
        pattern = usage._EFFORT

        class Efforts:
            def fullmatch(self, value):
                checked.append(value)
                return pattern.fullmatch(value)

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ), patch.object(usage, "_EFFORT", Efforts()):
            _, models = usage.read_codex(Mock())
        self.assertEqual(len(models), 9)
        self.assertEqual(models["gpt-6.0-sol"]["efforts"], ["medium", "low"])
        self.assertEqual(sorted(checked), ["low", "medium", "medium"])

    def test_read_codex_checks_effort_names_per_list_not_per_model(self):
        rows = [
            {
                "model": f"gpt-6.{i}-sol",
                "isDefault": i == 0,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [
                    {"reasoningEffort": level} for level in ("low", "medium", "high", "max")
                ],
            }
            for i in range(80)
        ]
        checked = []
        pattern = usage._EFFORT

        class Efforts:
            def fullmatch(self, value):
                checked.append(value)
                return pattern.fullmatch(value)

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ), patch.object(usage, "_EFFORT", Efforts()):
            _, models = usage.read_codex(Mock())
            self.assertEqual(len(models), 81)
            self.assertEqual(len(checked), 5)
            # A bad name in the last row still drops the whole list.
            rows[-1]["supportedReasoningEfforts"].append({"reasoningEffort": "--flag"})
            self.assertEqual(usage.read_codex(Mock()), ({}, {}))

    def test_read_codex_never_validates_efforts_it_drops(self):
        rows = [
            {
                "model": f"gpt-6.{i}-sol",
                "isDefault": i == 0,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [
                    {"reasoningEffort": level} for level in ("low", "ultra", "persistent")
                ],
            }
            for i in range(8)
        ]
        checked = []
        pattern = usage._EFFORT

        class Efforts:
            def fullmatch(self, value):
                checked.append(value)
                return pattern.fullmatch(value)

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ), patch.object(usage, "_EFFORT", Efforts()):
            _, models = usage.read_codex(Mock())
        self.assertEqual(len(models), 9)
        self.assertEqual(checked, ["medium", "low"])

    def test_agy_models_keeps_a_row_whose_label_has_invalid_utf8(self):
        payload = b"gemini-4-neon-low\tGemini \xffNeon (Low)\n"
        child = Mock(stdout=Mock(read=Mock(return_value=payload)), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock()
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(
            models, {"gemini-4-neon-low": {"model": "gemini-4-neon-low", "place": 0}}
        )

    def test_agy_models_keeps_the_first_place_of_a_repeated_model(self):
        payload = (
            b"gemini-4-neon-low\tGemini Neon (Low)\n"
            b"gemini-4-neon-low\tGemini Neon (Low)\n"
            b"gemini-helium-high\tGemini Helium (High)\n"
        )
        child = Mock(stdout=Mock(read=Mock(return_value=payload)), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock()
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(
            models,
            {
                "gemini-4-neon-low": {"model": "gemini-4-neon-low", "place": 0},
                "gemini-helium-high": {"model": "gemini-helium-high", "place": 1},
            },
        )

    def test_agy_models_decodes_repeated_accepted_names_once(self):
        decoded = []

        class Rows(bytes):
            def decode(self, errors="strict"):
                decoded.append(1)
                return super().decode(errors=errors)

            def __getitem__(self, key):
                part = super().__getitem__(key)
                return type(self)(part) if isinstance(key, slice) else part

        # An invalid label must not hide a later valid row with the same name.
        rows = Rows(b"gemini-neon\t\xc2\xa0label\n" + b"gemini-neon\tLabel\n" * 64)
        child = Mock(stdout=Mock(read=Mock(return_value=rows)), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock()
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(models, {"gemini-neon": {"model": "gemini-neon", "place": 0}})
        self.assertEqual(len(decoded), 2)

    def test_agy_models_reuses_compiled_model_pattern(self):
        payload = b"gemini-4-neon-low\tGemini Neon (Low)\ngemini-helium-high\tGemini Helium (High)\n"
        child = Mock(stdout=Mock(read=Mock(return_value=payload)), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock()
        ), patch.object(usage.re, "findall", wraps=usage.re.findall) as findall:
            models = [usage.agy_models("agy", ".", {}) for _ in range(64)]
        expected = {
            "gemini-4-neon-low": {"model": "gemini-4-neon-low", "place": 0},
            "gemini-helium-high": {"model": "gemini-helium-high", "place": 1},
        }
        self.assertEqual(models, [expected] * 64)
        self.assertEqual(findall.call_count, 0)

    def test_agy_models_stops_at_rows_that_cannot_fit_the_wire(self):
        rows = "".join(
            f"gemini-4-neon-{i:05d}\tLabel\n" for i in range(20000)
        ).encode()
        child = Mock(stdout=Mock(read=Mock(return_value=rows)), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock()
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(len(models), 2000)

    def test_agy_models_decodes_only_rows_up_to_the_wire_limit(self):
        rows = "".join(
            f"gemini-4-neon-{i:05d}\tLabel\n" for i in range(20000)
        ).encode()
        decoded = []

        class Rows(bytes):
            def decode(self, errors="strict"):
                decoded.append(len(self))
                return super().decode(errors=errors)

            def __getitem__(self, key):
                part = super().__getitem__(key)
                return type(self)(part) if isinstance(key, slice) else part

        child = Mock(
            stdout=Mock(read=Mock(return_value=Rows(rows))), wait=Mock(return_value=0)
        )
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock()
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(len(models), 2000)
        self.assertLess(sum(decoded), len(rows) // 2)

    def test_agy_models_decodes_only_possible_gemini_rows(self):
        decoded = []

        class Rows(bytes):
            def decode(self, errors="strict"):
                decoded.append(1)
                return super().decode(errors=errors)

            def __getitem__(self, key):
                part = super().__getitem__(key)
                return type(self)(part) if isinstance(key, slice) else part

        rows = Rows(b"other-model\tLabel\n" * 64 + b"gemini-neon\tLabel\n")
        child = Mock(stdout=Mock(read=Mock(return_value=rows)), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock()
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(models, {"gemini-neon": {"model": "gemini-neon", "place": 0}})
        self.assertEqual(len(decoded), 1)

    def test_agy_models_skips_orchestrator_rows_without_decoding_them(self):
        decoded = []

        class Rows(bytes):
            def decode(self, errors="strict"):
                decoded.append(1)
                return super().decode(errors=errors)

            def __getitem__(self, key):
                part = super().__getitem__(key)
                return type(self)(part) if isinstance(key, slice) else part

        rows = Rows(b"gemini-pro-orchestrator\tLabel\n" * 64 + b"gemini-neon\tLabel\n")
        child = Mock(stdout=Mock(read=Mock(return_value=rows)), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock()
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(models, {"gemini-neon": {"model": "gemini-neon", "place": 0}})
        self.assertEqual(len(decoded), 1)

    def test_agy_models_skips_non_gemini_rows_without_slicing_them(self):
        slices = 0

        class Rows(bytes):
            def __getitem__(self, key):
                nonlocal slices
                if isinstance(key, slice):
                    slices += 1
                part = super().__getitem__(key)
                return type(self)(part) if isinstance(key, slice) else part

        rows = Rows(b"other-model\tLabel\n" * 64 + b"gemini-neon\tLabel\n")
        child = Mock(stdout=Mock(read=Mock(return_value=rows)), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock()
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(models, {"gemini-neon": {"model": "gemini-neon", "place": 0}})
        self.assertEqual(slices, 1)

    def test_agy_models_decodes_only_the_start_of_long_labels(self):
        decoded = []

        class Rows(bytes):
            def decode(self, errors="strict"):
                decoded.append(len(self))
                return super().decode(errors=errors)

            def __getitem__(self, key):
                part = super().__getitem__(key)
                return type(self)(part) if isinstance(key, slice) else part

        rows = Rows(b"".join(
            f"gemini-neon-{i}\t{'x' * 4096}\n".encode() for i in range(64)
        ) + b"gemini-space\t\xc2\xa0label\n")
        child = Mock(stdout=Mock(read=Mock(return_value=rows)), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock()
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(models, {
            f"gemini-neon-{i}": {"model": f"gemini-neon-{i}", "place": i}
            for i in range(64)
        })
        self.assertLess(sum(decoded), 4096)

    def test_agy_models_does_not_decode_indentation_for_unicode_labels(self):
        decoded = []

        class Rows(bytes):
            def decode(self, errors="strict"):
                decoded.append(len(self))
                return super().decode(errors=errors)

            def __getitem__(self, key):
                part = super().__getitem__(key)
                return type(self)(part) if isinstance(key, slice) else part

        rows = Rows(b"".join(
            b" " * 4096 + f"gemini-neon-{i}\t\u00e9Label\n".encode()
            for i in range(64)
        ) + b"gemini-space\t\xc2\xa0label\n")
        child = Mock(stdout=Mock(read=Mock(return_value=rows)), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock()
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(models, {
            f"gemini-neon-{i}": {"model": f"gemini-neon-{i}", "place": i}
            for i in range(64)
        })
        self.assertEqual(len(decoded), 65)
        self.assertLess(sum(decoded), 2048)

    def test_agy_models_skips_text_matching_for_ascii_labels(self):
        rows = b"".join(
            f"gemini-neon-{i}\tLabel\n".encode() for i in range(64)
        )
        matched = 0
        pattern = usage._AGY_MODEL

        class Models:
            def match(self, value):
                nonlocal matched
                matched += 1
                return pattern.match(value)

        child = Mock(stdout=Mock(read=Mock(return_value=rows)), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock(), _AGY_MODEL=Models()
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(len(models), 64)
        self.assertEqual(matched, 0)

    def test_agy_models_rejects_expiry_even_when_the_cli_exits_zero(self):
        child = Mock(
            stdout=Mock(read=Mock(return_value=b"gemini-neon\tLabel\n")),
            wait=Mock(return_value=0),
        )

        def timer(seconds, expire):
            return Mock(start=Mock(side_effect=expire))

        with _DIRECT, patch.multiple(
            usage, WINDOWS=True, spawn=Mock(return_value=child),
            stop=Mock(), Timer=timer
        ):
            with self.assertRaises(ValueError):
                usage.agy_models("agy", ".", {})
        child.kill.assert_called_once_with()
        child.wait.assert_called_once_with()

    def test_agy_models_joins_timer_before_reaping_child(self):
        events = []
        child = Mock(
            pid=1234,
            stdout=Mock(read=Mock(return_value=b"gemini-4-neon-low\tGemini Neon (Low)\n")),
            wait=Mock(return_value=0),
        )
        timer = Mock()
        timer.cancel.side_effect = lambda: events.append("cancel")
        timer.join.side_effect = lambda: events.append("join")
        stop = Mock(side_effect=lambda _: events.append("stop"))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=stop, Timer=Mock(return_value=timer)
        ):
            usage.agy_models("agy", ".", {})
        self.assertEqual(events, ["cancel", "join", "stop"])

    def test_agy_models_stops_the_cli_when_its_timer_cannot_start(self):
        class Late(threading.Timer):
            def start(self):
                raise TimeoutError()

        child, stop = Mock(), Mock()
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=stop, Timer=Late
        ), self.assertRaises(TimeoutError):
            usage.agy_models("agy", ".", {})
        stop.assert_called_once_with(child)

    def test_agy_models_kills_the_cli_when_the_deadline_interrupts_cleanup(self):
        child = Mock(stdout=Mock(read=Mock(return_value=b"")), wait=Mock(return_value=0))
        with _DIRECT, patch.multiple(
            usage, WINDOWS=True, spawn=Mock(return_value=child),
            stop=Mock(side_effect=TimeoutError), Timer=Mock()
        ), self.assertRaises(TimeoutError):
            usage.agy_models("agy", ".", {})
        child.kill.assert_called_once_with()

    def test_a_silent_codex_model_list_keeps_the_limits(self):
        ended = threading.Event()
        row = {"model": "gpt-6.3-astra", "isDefault": True, "defaultReasoningEffort": "medium"}

        def ask(method, request_id, params):
            if method != "model/list":
                return {"rateLimits": {}}
            if ended.wait(2):
                raise ValueError()  # An ended CLI closes its output.
            return {"data": [row]}

        soon = lambda seconds, expire: threading.Timer(0.1, expire)
        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.multiple(
            usage, WINDOWS=True, Timer=soon,
            rpc_client=Mock(return_value=(lambda *_: None, ask)),
        ):
            said = usage.read_codex(Mock(kill=Mock(side_effect=ended.set)))
        self.assertEqual(said, ({"rateLimits": {}}, {}))

    def test_read_codex_discards_models_returned_after_expiry(self):
        limits = {"rateLimits": {}}
        row = {"model": "gpt-6.3-astra", "isDefault": True,
               "defaultReasoningEffort": "medium"}

        def ask(method, request_id, params):
            return {"data": [row]} if method == "model/list" else limits

        def timer(seconds, expire):
            return Mock(start=Mock(side_effect=expire))

        child = Mock()
        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.multiple(
            usage, WINDOWS=True, Timer=timer,
            rpc_client=Mock(return_value=(lambda *_: None, ask)),
        ):
            self.assertEqual(usage.read_codex(child), (limits, {}))
        child.kill.assert_called_once_with()

    def test_read_codex_stops_at_rows_that_cannot_fit_the_wire(self):
        rows = [
            {
                "model": f"gpt-6.{i}-sol",
                "isDefault": i == 0,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
            }
            for i in range(10000)
        ]
        checked = 0
        pattern = usage._MODEL

        class Models:
            def fullmatch(self, value):
                nonlocal checked
                checked += 1
                return pattern.fullmatch(value)

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ), patch.object(usage, "_MODEL", Models()):
            _, models = usage.read_codex(Mock())
        self.assertEqual(models, {})
        self.assertLessEqual(checked, 800)

    def test_read_codex_rejects_oversized_model_list_before_validating_rows(self):
        rows = [
            {
                "model": f"gpt-6.{i}-sol",
                "isDefault": i == 0,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
            }
            for i in range(801)
        ]
        checked = 0
        pattern = usage._MODEL

        class Models:
            def fullmatch(self, value):
                nonlocal checked
                checked += 1
                return pattern.fullmatch(value)

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ), patch.object(usage, "_MODEL", Models()):
            _, models = usage.read_codex(Mock())
        self.assertEqual(models, {})
        self.assertEqual(checked, 0)

    def test_read_codex_keeps_the_last_of_800_models(self):
        rows = [
            {
                "model": f"gpt-6.{i}-sol",
                "isDefault": i == 1,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
            }
            for i in range(800)
        ]

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ):
            _, models = usage.read_codex(Mock())
        self.assertEqual(len(models), 801)
        self.assertEqual(models["default"]["model"], "gpt-6.1-sol")
        self.assertEqual(models["gpt-6.799-sol"]["place"], 799)

    def test_read_codex_reads_each_default_flag_once(self):
        reads = []

        class Row(dict):
            def get(self, key, default=None):
                if key == "isDefault":
                    reads.append(1)
                return super().get(key, default)

        rows = [
            Row(model=f"gpt-6.{i}-sol", isDefault=i == 0,
                defaultReasoningEffort="medium",
                supportedReasoningEfforts=[{"reasoningEffort": "medium"}])
            for i in range(8)
        ]

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ):
            _, models = usage.read_codex(Mock())
        self.assertEqual(len(models), 9)
        self.assertEqual(models["default"]["model"], "gpt-6.0-sol")
        self.assertEqual(len(reads), len(rows))

    def test_read_codex_rejects_non_boolean_default_flags(self):
        valid = {
            "model": "gpt-6.3-astra",
            "isDefault": True,
            "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
        }
        for flag in (None, 0, 1, "false"):
            rows = [valid, dict(valid, model="gpt-6.2-sol", isDefault=flag)]

            def ask(method, request_id, params):
                return {"data": rows} if method == "model/list" else {}

            with self.subTest(flag=flag), _DIRECT, patch.dict(
                usage.os.environ, {"SPOOL_MODELS": "1"}
            ), patch.object(usage, "rpc_client", return_value=(lambda *_: None, ask)):
                limits, models = usage.read_codex(Mock())
            self.assertEqual(limits, {})
            self.assertEqual(models, {})

    def test_read_codex_recognizes_both_fast_service_tiers(self):
        for tier in ("fast", "priority"):
            row = {
                "model": "gpt-6.3-astra",
                "isDefault": True,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
                "serviceTiers": [{"id": tier}],
            }

            def ask(method, request_id, params):
                return {"data": [row]} if method == "model/list" else {}

            with self.subTest(tier=tier), _DIRECT, patch.dict(
                usage.os.environ, {"SPOOL_MODELS": "1"}
            ), patch.object(usage, "rpc_client", return_value=(lambda *_: None, ask)):
                _, models = usage.read_codex(Mock())
            self.assertFalse(models["default"]["fast"])
            self.assertTrue(models["default"]["faster"])

    def test_read_codex_rejects_more_than_one_default_model(self):
        valid = {
            "model": "gpt-6.3-astra",
            "isDefault": True,
            "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
        }
        rows = [valid, dict(valid, model="gpt-6.2-sol")]

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ):
            _, models = usage.read_codex(Mock())
        self.assertEqual(models, {})

    def test_read_codex_drops_a_model_list_with_a_repeated_model(self):
        valid = {
            "model": "gpt-6.3-astra",
            "isDefault": True,
            "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
        }
        rows = [valid, dict(valid, isDefault=False)]

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ):
            _, models = usage.read_codex(Mock())
        self.assertEqual(models, {})

    def test_read_codex_drops_a_model_list_without_a_default(self):
        row = {
            "model": "gpt-6.3-astra",
            "isDefault": False,
            "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
        }

        def ask(method, request_id, params):
            return {"data": [row]} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ):
            _, models = usage.read_codex(Mock())
        self.assertEqual(models, {})

    def test_read_codex_rejects_a_model_named_default(self):
        valid = {
            "model": "gpt-6.3-astra",
            "isDefault": True,
            "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
        }
        rows = [valid, dict(valid, model="default", isDefault=False)]

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ):
            _, models = usage.read_codex(Mock())
        self.assertEqual(models, {})

    def test_read_codex_rejects_unsupported_default_reasoning_effort(self):
        valid = {
            "model": "gpt-6.3-astra",
            "isDefault": True,
            "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
        }
        for effort in ("ultra", "persistent"):
            rows = [
                valid,
                dict(valid, model="gpt-6.2-sol", isDefault=False, defaultReasoningEffort=effort),
            ]

            def ask(method, request_id, params):
                return {"data": rows} if method == "model/list" else {}

            with self.subTest(effort=effort), _DIRECT, patch.dict(
                usage.os.environ, {"SPOOL_MODELS": "1"}
            ), patch.object(usage, "rpc_client", return_value=(lambda *_: None, ask)):
                _, models = usage.read_codex(Mock())
            self.assertEqual(models, {})

    def test_closed_stdout_is_an_error_without_shutdown_noise(self):
        data = {"rate_limits": {"five_hour": {"used_percentage": 0, "resets_at": RESET}}}
        process = subprocess.Popen(
            [sys.executable, "-I", "-B", "-S", FILTER, *CLAUDE],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=self.env,
        )
        process.stdout.close()
        process.stdin.write(json.dumps(data).encode())
        process.stdin.close()
        try:
            code = process.wait(timeout=5)
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
        stderr = process.stderr.read()
        self.assertNotEqual(code, 0)
        self.assertEqual(
            stderr.strip(), b"No observation. Writing to standard output failed."
        )

    def test_closed_stdout_is_quiet_when_a_fetch_refuses(self):
        # A refusal, such as a late CLI's, can meet a reader that stopped waiting.
        process = subprocess.Popen(
            [sys.executable, "-I", "-B", "-S", FILTER, "agy", "--group", "Gemini Models",
             "--map", "5h=short", "--fetch"],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=self.env,
        )
        process.stdout.close()
        try:
            code = process.wait(timeout=5)
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
        stderr = process.stderr.read()
        self.assertEqual(code, 1)
        self.assertEqual(
            stderr.strip(), b"No observation. Writing to standard output failed."
        )

    def test_closed_stdout_keeps_the_exit_code_of_a_late_fetch(self):
        self.fake_cli("agy", "time.sleep(10)")
        process = subprocess.Popen(
            [sys.executable, "-I", "-B", "-S", FILTER, *AGY, "--fetch", "--timeout", "1"],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=self.env,
        )
        process.stdout.close()
        try:
            code = process.wait(timeout=5)
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
        stderr = process.stderr.read()
        self.assertEqual(code, 75)
        self.assertEqual(
            stderr.strip(), b"No observation. Writing to standard output failed."
        )

    def test_emit_keeps_the_exit_code_when_stdout_is_closed(self):
        stdout = io.TextIOWrapper(io.BytesIO(), encoding="utf-8")
        stdout.close()
        stderr = io.StringIO()
        with _DIRECT, patch.object(sys, "stdout", stdout), patch.object(
            sys, "stderr", stderr
        ), patch.object(usage.os, "open") as opened:
            with self.assertRaises(SystemExit) as stopped:
                usage.emit("{}", 75)
        self.assertEqual(stopped.exception.code, 75)
        self.assertEqual(stderr.getvalue().strip(),
                         "No observation. Writing to standard output failed.")
        opened.assert_not_called()

    def test_emit_keeps_the_exit_code_when_both_text_streams_are_closed(self):
        stdout = io.TextIOWrapper(io.BytesIO(), encoding="utf-8")
        stderr = io.TextIOWrapper(io.BytesIO(), encoding="utf-8")
        stdout.close()
        stderr.close()
        with _DIRECT, patch.object(sys, "stdout", stdout), patch.object(
            sys, "stderr", stderr
        ):
            with self.assertRaises(SystemExit) as stopped:
                usage.emit("{}", 75)
        self.assertEqual(stopped.exception.code, 75)

    def test_emit_keeps_the_exit_code_when_error_output_is_closed(self):
        with tempfile.TemporaryFile() as stream:
            stdout = Mock()
            stdout.write.side_effect = OSError("closed")
            stdout.fileno.return_value = stream.fileno()
            stderr = Mock()
            stderr.write.side_effect = OSError("closed")
            with _DIRECT, patch.object(sys, "stdout", stdout), patch.object(
                sys, "stderr", stderr
            ):
                with self.assertRaises(SystemExit) as stopped:
                    usage.emit("{}", 75)
        self.assertEqual(stopped.exception.code, 75)

    def test_stop_bounds_the_last_reap_after_sigkill(self):
        now = 0.0

        def sleep(seconds):
            nonlocal now
            now += seconds

        child = Mock(pid=1234)
        child.wait.side_effect = [subprocess.TimeoutExpired("cli", 0.5), 0]
        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=False,
            os=Mock(killpg=Mock(return_value=None)),
            time=Mock(monotonic=lambda: now, sleep=sleep),
        ):
            usage.stop(child)
        self.assertEqual(child.wait.call_args_list[-1][1], {"timeout": 0.5})


def load_tests(loader, tests, pattern):
    return together.suite(tests)


if __name__ == "__main__":
    unittest.main()
