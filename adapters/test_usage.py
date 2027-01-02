"""Exercise the public filter as a pipe with synthetic provider data only."""

import contextlib
from datetime import datetime, timezone
import io
import json
from os import defpath, pathsep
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
NO_GROUP = ("The configured agy group is not in the usage report. List the exact group "
            "names with --inventory.")
TWO_LIMITS = ("Your plan has a second limit, which this pool does not know. Start over in a new "
              "folder with spool init.")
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

    def run_filter(self, raw, *args):
        return subprocess.run(
            [sys.executable, "-I", "-B", "-S", FILTER, *args],
            input=raw,
            env=self.env,
            capture_output=True,
            timeout=5,
        )

    def invoke(self, data, *args):
        raw = data if isinstance(data, bytes) else json.dumps(data).encode()
        # A fetch arms a deadline and launches a CLI, so it has to be a process.
        if "--fetch" in args:
            return self.run_filter(raw, *args)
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
                    usage.cli()
                except SystemExit as stopped:
                    code = stopped.code
                    if isinstance(code, str):
                        print(code, file=sys.stderr)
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
assert not any(key in os.environ for key in ("OPENAI_API_KEY", "SSH_AUTH_SOCK"))
# The folder of a second account comes along for its own program only.
assert os.environ.get("CODEX_HOME") == ("PRIVATE_PROVIDER_VALUE" if sys.argv[1:] == ["app-server"] else None)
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
            {"primary": {"remaining_bps": 4500, "reset_at": RESET}},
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
        # Invalid model data drops the list without losing the limits.
        valid = row("gpt-6.3-astra", True)
        for bad in (
            row("gpt-6.2-sol", "true"),
            dict(row("gpt-6.2-sol", True), defaultReasoningEffort="persistent",
                 supportedReasoningEfforts=[{"reasoningEffort": "persistent"}]),
            dict(valid, isDefault=False, defaultServiceTier=None),
            dict(valid, model="--config=" + PRIVATE),
            dict(valid, defaultReasoningEffort="medium\n" + PRIVATE),
            dict(valid, supportedReasoningEfforts=[{"reasoningEffort": "--flag"}]),
            dict(valid, model="gpt-6.2-sol", isDefault=False,
                 defaultServiceTier=False),
            dict(valid, model="gpt-6.2-sol", isDefault=False,
                 defaultReasoningEffort="persistent",
                 supportedReasoningEfforts=[{"reasoningEffort": "persistent"}],
                 defaultServiceTier=False),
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

    def test_muse_rejects_expired_resets_and_non_positive_observation_times(self):
        args = ("muse", "--map", "window=short")
        fresh = {"usedPercent": 37, "resetsAtMs": RESET * 1000}
        expired = {"usedPercent": 37, "resetsAtMs": 1_700_000_060_000}
        for bad in (
            {"observedAtMs": 1_700_000_000_000, "window": expired},
            {"observedAtMs": (int(time.time()) + 60) * 1000, "window": fresh},
            {"observedAtMs": 0, "window": fresh},
            {"observedAtMs": 999, "window": fresh},
            {"observedAtMs": -1000, "window": {"usedPercent": 37, "resetsAtMs": 0}},
        ):
            self.reject({"usage": bad}, *args)

    def test_a_clock_that_is_a_few_seconds_off_costs_muse_no_reading(self):
        for off in (-20, 20):
            used = {"observedAtMs": (int(time.time()) + off) * 1000,
                    "window": {"usedPercent": 37, "resetsAtMs": RESET * 1000}}
            began = int(time.time())
            said = json.loads(self.invoke({"usage": used}, "muse", "--map", "window=short").stdout)
            # Whoever asked takes no reading from before that.
            self.assertGreaterEqual(said["observed_at"], began)
            self.assertLessEqual(said["observed_at"], int(time.time()))

    def test_muse_reads_each_usage_field_once(self):
        reads = []

        class Record(dict):
            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        now = int(time.time())
        window = Record(usedPercent=37, resetsAtMs=RESET * 1000)
        data = {"usage": Record(observedAtMs=now * 1000, window=window)}
        result = None
        for _ in range(32):
            result = usage.normalize(
                data, "muse", {"window": "short"}, None, None, now
            )
        for key in ("observedAtMs", "usedPercent", "resetsAtMs"):
            self.assertEqual(reads.count(key), 32, key)
        self.assertEqual(
            result["windows"], {"short": {"remaining_bps": 6300, "reset_at": RESET}}
        )

    def test_error_snapshots_never_authorize_work(self):
        self.reject(
            {"error": PRIVATE, "rate_limits": {"five_hour": {"used_percentage": 0, "resets_at": RESET}}},
            *CLAUDE,
        )
        self.reject(
            {"error": PRIVATE, "quota": {"bucket": {"remaining_fraction": 1, "reset_time": STAMP}}},
            *GOOGLE,
        )
        muse = {"observedAtMs": int(time.time()) * 1000, "window": {"usedPercent": 0, "resetsAtMs": RESET * 1000}}
        self.reject({"error": PRIVATE, "usage": muse}, "muse", "--map", "window=short")
        self.reject({"usage": dict(muse, error=PRIVATE)}, "muse", "--map", "window=short")

    def test_errors_beside_mapped_windows_never_authorize_work(self):
        five_hour = {"used_percentage": 0, "resets_at": RESET}
        self.reject({"rate_limits": {"error": PRIVATE, "five_hour": five_hour}}, *CLAUDE)
        bucket = {"remaining_fraction": 1, "reset_time": STAMP}
        self.reject({"quota": {"error": PRIVATE, "bucket": bucket}}, *GOOGLE)

    def test_errors_in_mapped_windows_never_authorize_work(self):
        five_hour = {"used_percentage": 0, "resets_at": RESET, "error": PRIVATE}
        self.reject({"rate_limits": {"five_hour": five_hour}}, *CLAUDE)
        window = {"usedPercent": 0, "resetsAtMs": RESET * 1000, "error": PRIVATE}
        muse = {"observedAtMs": int(time.time()) * 1000, "window": window}
        self.reject({"usage": muse}, "muse", "--map", "window=short")
        data = agy()
        week = data["command"]["data"]["groups"][-1]["buckets"][0]
        week["error"] = PRIVATE
        self.reject({"quota": {"bucket": week}}, *GOOGLE)
        self.check(data, *AGY, short=9876)
        self.reject(data, *AGY, "--map", "weekly=week")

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

    def test_failed_agy_usage_stops_before_the_model_request(self):
        data = agy()
        valid = data["command"]["data"]
        for status, payload, why in (
            ("ERROR", valid, NO_READING),
            ("SUCCESS", dict(valid, error=PRIVATE), NO_READING),
            ("SUCCESS", {}, NO_READING),
            ("SUCCESS", {"groups": PRIVATE}, NO_READING),
            ("SUCCESS", {"groups": []}, NO_GROUP),
            ("SUCCESS", {"groups": [{"name": "Other", "buckets": []}]}, NO_GROUP),
            ("SUCCESS", {"groups": [{"name": "Gemini Models", "buckets": []}]},
             "The configured agy group has no quota windows. Use --inventory instead of "
             "--group and --map to check other groups."),
            ("SUCCESS", {"groups": [{"name": "Gemini Models", "disabled": True}]},
             "The configured agy group is disabled. Use --inventory instead of "
             "--group and --map to find an enabled group."),
        ):
            data["status"] = status
            data["command"]["data"] = payload
            home = self.fake_cli("agy", """
(home / sys.argv[1]).touch()
print(json.dumps(%r))
""" % data)
            self.env["SPOOL_MODELS"] = "1"
            self.assertEqual(self.reject({}, *AGY, "--fetch", why=why), 1)
            self.assertTrue((home / "usage").is_file())
            self.assertFalse((home / "models").exists())

    def test_agy_checks_each_mapped_window_before_requesting_models(self):
        data = agy()
        week, _ = data["command"]["data"]["groups"][-1]["buckets"]
        week["error"] = PRIVATE
        home = self.fake_cli("agy", """
if sys.argv[1:] == ["models"]:
    (home / "models").touch()
    sys.exit()
print(json.dumps(%r))
""" % data)
        self.env["SPOOL_MODELS"] = "1"
        for source in ("weekly", "missing"):
            with self.subTest(source=source):
                self.assertEqual(self.reject({}, *AGY, "--map", source + "=week", "--fetch"), 1)
                self.assertFalse((home / "models").exists())
        self.check({}, *AGY, "--fetch", short=9876)
        self.assertTrue((home / "models").exists())

    def test_the_models_of_antigravity_come_along_only_when_asked_for(self):
        rows = ["Fetching available models...", "gemini-4-neon-low\tGemini Neon (Low)", "claude-opus-5-5-low\tPRIVATE",
                "gemini-pro-orchestrator\tPRIVATE", "gemini-helium-high\tGemini Helium (High)"]
        self.fake_cli("agy", """
if sys.argv[1:] == ["models"]:
    print(%r)
    sys.exit()
assert sys.argv[1:] == ["usage", "--json"]
# fake_cli checks for an empty working directory before each command.
Path("from-usage").touch()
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

    def test_agy_models_at_the_row_limit_skip_encoding(self):
        models = {
            f"gemini-{i}": {"model": f"gemini-{i}", "place": i}
            for i in range(usage._MODEL_ROWS)
        }
        data = usage.decode(json.dumps(agy()).encode())
        encoded = []

        def dumps(report, **options):
            encoded.append(len(report.get("models", {}).get("agy", {})))
            return json.dumps(report, **options)

        emit = Mock()
        with _DIRECT, patch.object(sys, "argv", [str(FILTER), *AGY, "--fetch"]), patch.multiple(
            usage, fetch=Mock(return_value=(data, models)), json=Mock(dumps=dumps), emit=emit
        ):
            usage.main()
        self.assertEqual(encoded, [0])
        report = json.loads(emit.call_args[0][0])
        self.assertNotIn("models", report)
        self.assertEqual(report["windows"], {"short": {"remaining_bps": 9876, "reset_at": RESET}})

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

    def test_agy_models_rejects_a_timeout_even_when_the_cli_exits_cleanly(self):
        child = Mock(pid=1234, wait=Mock(return_value=0))
        child.stdout.read.return_value = b"gemini-4-neon-low\tGemini Neon (Low)\n"
        with _DIRECT, patch.multiple(
            usage, WINDOWS=False, os=Mock(), signal=Mock(),
            spawn=Mock(return_value=child), stop=Mock(),
            Timer=lambda seconds, expire: Mock(start=expire),
        ), self.assertRaises(ValueError):
            usage.agy_models("agy", ".", {})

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
        env = dict(HOME="home", PATH="path", SPOOL_MODELS="1", SYSTEMROOT="root", USERPROFILE="home")
        installed = str(FILTER.resolve().with_name("agy.exe"))

        def fake_models(binary, cwd, model_env, timeout=10):
            seen.append(timeout)
            return {}

        for elapsed, want_models, expected in (
            (2.5, True, [2.5]), (5.0, True, []), (5.5, False, [])
        ):
            seen.clear()
            times = iter([100.0, 100.0, 100.0, 100.0 + elapsed, 100.0 + elapsed])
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
                if elapsed >= 5:
                    with self.assertRaises(TimeoutError):
                        usage.fetch("agy", 5, want_models=want_models)
                else:
                    usage.fetch("agy", 5, want_models=want_models)
            self.assertEqual(seen, expected)

    def test_model_list_ended_at_the_deadline_is_late_before_the_alarm_fires(self):
        # The list's timer and the alarm are both due at the deadline. Either may win.
        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=True,
            os=Mock(environ=dict(HOME="home", PATH="path", SPOOL_MODELS="1", SYSTEMROOT="root"), path=usage.os.path),
            shutil=Mock(which=Mock(return_value=str(FILTER.resolve().with_name("agy.exe")))),
            spawn=Mock(return_value=Mock(
                stdout=Mock(read=Mock(return_value=json.dumps(agy()).encode())), wait=Mock(return_value=0))),
            stop=Mock(),
            Timer=Mock(),
            agy_models=Mock(side_effect=ValueError),
            time=Mock(monotonic=Mock(side_effect=[100.0, 100.0, 100.0, 102.5, 105.0])),
        ), self.assertRaises(TimeoutError):
            usage.fetch("agy", 5)

    def test_fetch_ends_the_cli_group_before_requesting_its_models(self):
        # A reaped CLI frees its process group's ID. After a slow model request,
        # that ID can already belong to another job's CLI.
        events = []
        child = Mock(
            stdout=Mock(read=Mock(return_value=json.dumps(agy()).encode())),
            wait=Mock(return_value=0),
        )
        stop = Mock(side_effect=lambda _: events.append("stop"))

        def models(*_):
            events.append("models")
            return {}

        with _DIRECT, patch.multiple(
            usage,
            WINDOWS=False,
            os=Mock(environ=dict(HOME="home", PATH="path", SPOOL_MODELS="1"), path=usage.os.path),
            shutil=Mock(which=Mock(return_value=str(FILTER.resolve().with_name("agy")))),
            signal=Mock(),
            spawn=Mock(return_value=child),
            stop=stop,
            agy_models=models,
            time=Mock(monotonic=lambda: 100.0),
        ):
            self.assertEqual(usage.fetch("agy", 30)[1], {})
        self.assertEqual(events, ["stop", "models"])
        self.assertEqual(stop.call_count, 1)

    def test_ending_the_cli_group_does_not_count_toward_the_fetch_deadline(self):
        # The CLI answered in time. Ending a helper it left behind can outlast the deadline.
        for windows in (False, True):
            now, armed, quiet, seen = [100.0], [0], [], []
            timer = Mock()
            child = Mock(
                stdout=Mock(read=Mock(return_value=json.dumps(agy()).encode())),
                wait=Mock(return_value=0),
            )

            def alarm(seconds):
                left, armed[0] = armed[0], seconds
                return left

            def stop(_):
                quiet.append(timer.cancel.called if windows else armed[0] == 0)
                now[0] += 10

            def models(*args):
                seen.append((args[-1], armed[0]))
                return {}

            env = dict(HOME="home", PATH="path", SPOOL_MODELS="1", SYSTEMROOT="root")
            installed = str(FILTER.resolve().with_name("agy.exe" if windows else "agy"))
            with self.subTest(windows=windows), _DIRECT, patch.multiple(
                usage,
                WINDOWS=windows,
                os=Mock(environ=env, path=usage.os.path),
                shutil=Mock(which=Mock(return_value=installed)),
                signal=Mock(alarm=alarm),
                Timer=Mock(return_value=timer),
                spawn=Mock(return_value=child),
                stop=stop,
                agy_models=models,
                time=Mock(monotonic=lambda: now[0]),
            ):
                self.assertEqual(usage.fetch("agy", 5)[1], {})
                self.assertEqual(quiet, [True])
                self.assertEqual(seen, [(5.0, 0 if windows else 5)])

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

    def test_timeout_without_fetch_says_what_to_remove(self):
        data = agy()
        result = self.invoke(data, *AGY, "--timeout", "3")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(
            result.stderr,
            b"No observation. --timeout requires --fetch. "
            b"Omit --timeout when piping a snapshot.\n",
        )
        self.check(data, *AGY, short=9876)

    def test_duplicate_map_targets_say_what_happened_and_what_to_do(self):
        why = ("No observation. Two mappings cannot share a Spool window. "
               "Give each window a different name.")
        result = self.invoke({}, "codex", "--map", "primary=short", "--map", "secondary=short")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(result.stderr, (why + "\n").encode())

    def test_unknown_map_source_lists_the_providers_allowed_sources(self):
        for provider, allowed in (
            ("claude", "five_hour, seven_day, spend_limit"),
            ("codex", "primary, secondary"),
            ("muse", "window, weekly"),
        ):
            with self.subTest(provider=provider):
                result = self.invoke({}, provider, "--map", PRIVATE + "=short")
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                self.assertNotIn(PRIVATE.encode(), result.stderr)
                self.assertEqual(
                    result.stderr.strip(),
                    f"No observation. Unknown {provider} --map source. Use one of: {allowed}.".encode(),
                )

    def test_blank_check_does_not_copy_a_snapshot_with_a_final_newline(self):
        copied = []

        class Snapshot(bytes):
            def strip(self):
                trimmed = super().strip()
                copied.append(len(trimmed))
                return trimmed

        data = {"rate_limits": {"five_hour": {"used_percentage": 0, "resets_at": RESET}}}
        # Pad inside the object so stripping the newline would copy all 64 KiB.
        raw = Snapshot(json.dumps(data).encode()[:-1].ljust(65535) + b"}\n")
        stdin = Mock(isatty=Mock(return_value=False))
        stdin.buffer.read.return_value = raw
        decode = Mock(return_value=data)
        with _DIRECT, patch.multiple(sys, argv=[str(FILTER), *CLAUDE], stdin=stdin), patch.multiple(
            usage, decode=decode, emit=Mock()
        ):
            usage.main()
        decode.assert_called_once_with(raw)
        self.assertEqual(sum(copied), 0)

    def test_empty_standard_input_says_what_happened_and_what_to_do(self):
        why = ("No snapshot arrived on standard input. Pipe a fresh provider snapshot into "
               "this command.")
        for raw in (b"", b" "):
            with self.subTest(raw=raw):
                self.assertEqual(self.reject(raw, *CLAUDE, why=why), 1)
        with _DIRECT, patch.multiple(sys, argv=[str(FILTER), *CLAUDE], stdin=None):
            with self.assertRaises(usage.Reason) as stopped:
                usage.main()
        self.assertEqual(str(stopped.exception), why)
        terminal = Mock(isatty=Mock(return_value=True))
        terminal.buffer.read.return_value = b"{}"
        with _DIRECT, patch.multiple(sys, argv=[str(FILTER), *CLAUDE], stdin=terminal):
            with self.assertRaises(usage.Reason) as stopped:
                usage.main()
        self.assertEqual(str(stopped.exception), why)
        terminal.buffer.read.assert_not_called()

    def test_fetching_claude_or_antigravity_says_to_pipe_a_snapshot(self):
        why = ("--fetch works only with codex, agy or muse. Feed this provider's snapshot "
               "on standard input without --fetch.")
        for args in (CLAUDE, GOOGLE):
            self.assertEqual(self.reject(PRIVATE, *args, "--fetch", why=why), 1)

    def test_fetch_passes_only_absolute_path_entries_to_the_cli(self):
        # The fake CLI checks that PATH contains only its own directory.
        home = self.fake_cli("agy", f"print(json.dumps({agy()!r}))")
        self.env["PATH"] = pathsep.join((str(home), "", ".", "bin"))
        self.check(PRIVATE, *AGY, "--fetch", short=9876)

    def test_fetch_tells_the_cli_how_this_computer_reaches_the_internet(self):
        network = {"HTTPS_PROXY": "http://proxy.example:3128", "SSL_CERT_FILE": "/etc/company.pem"}
        self.fake_cli("agy", f"assert {network!r}.items() <= os.environ.items() and 'HTTP_PROXY' not in os.environ\nprint(json.dumps({agy()!r}))")
        self.env.update(network, HTTP_PROXY="http://proxy.example:3128")
        self.check(PRIVATE, *AGY, "--fetch", short=9876)

    def test_posix_fetch_never_launches_a_cli_from_a_relative_path(self):
        env = dict(HOME="home", PATH=".")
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

    def test_windows_fetch_never_launches_a_cli_from_the_current_folder(self):
        env = dict(HOME="home", PATH="path", SYSTEMROOT="root", USERPROFILE="home")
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

    def test_failed_initialization_stops_before_the_usage_request(self):
        for read in (usage.read_codex, usage.read_muse):
            send = Mock()
            ask = Mock(return_value={"error": PRIVATE})
            with self.subTest(read=read), _DIRECT, patch.object(
                usage, "rpc_client", return_value=(send, ask)
            ):
                with self.assertRaises(ValueError):
                    read(Mock())
                ask.assert_called_once()
                send.assert_not_called()

    def test_codex_access_flags_are_checked_without_key_lookups(self):
        reads = []

        class Record(dict):
            def get(self, key, default=None):
                reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        record = Record(
            spendControlReached=False,
            disabled=False,
            permissionDenied=False,
            hasPermission=True,
            enabled=True,
        )
        for _ in range(64):
            usage.require_codex_access(record)
        self.assertEqual(reads, [])

    def test_codex_usage_error_stops_before_the_model_request(self):
        limits = {"rateLimits": {"primary": {"usedPercent": 0, "resetsAt": RESET}}}
        for result in (
            {"error": PRIVATE}, dict(limits, spendControlReached=True), dict(limits, hasPermission=False),
        ):
            ask = Mock(side_effect=[{}, result, {"data": []}])
            with self.subTest(result=result), _DIRECT, patch.dict(
                usage.os.environ, {"SPOOL_MODELS": "1"}
            ), patch.object(usage, "rpc_client", return_value=(Mock(), ask)):
                with self.assertRaises(ValueError):
                    usage.read_codex(Mock())
                self.assertEqual(
                    [call[0][0] for call in ask.call_args_list], ["initialize", "account/rateLimits/read"]
                )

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
        # Tests beside this one change the environment of the process while `ps` begins with it.
        env = {"PATH": defpath}
        end = time.monotonic() + 5
        while (state := subprocess.run(ps, env=env, capture_output=True, text=True).stdout.strip()[:1]) not in ("", "Z"):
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

    def test_stop_still_reaps_child_when_closing_pipes_raises_oserror(self):
        for stream in ("stdin", "stdout"):
            child = Mock(pid=1234)
            getattr(child, stream).close.side_effect = OSError("closed")
            with self.subTest(stream=stream), _DIRECT, patch.multiple(
                usage, WINDOWS=False, os=Mock(killpg=Mock(side_effect=ProcessLookupError))
            ):
                usage.stop(child)
            child.stdout.close.assert_called_once_with()
            child.wait.assert_called_once_with(timeout=0.5)

    def test_stop_on_posix_bounds_the_wait_after_sigkill(self):
        child = Mock(pid=1234)
        child.wait.side_effect = subprocess.TimeoutExpired("cli", 1)
        killpg = Mock()
        # Both grace periods pass with the group still present.
        clock = Mock(monotonic=Mock(side_effect=range(4)))
        with _DIRECT, patch.multiple(usage, WINDOWS=False, os=Mock(killpg=killpg), time=clock):
            usage.stop(child)
        killpg.assert_any_call(child.pid, usage.signal.SIGKILL)
        child.wait.assert_called_with(timeout=1)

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
        message = ("Could not start %s. Check that it is installed and executable. "
                   "List its directory in PATH using an absolute path.")
        shim = self.fake_cli("agy", "") / "agy"
        for spoil in (
            lambda: self.env.pop("PATH", None),
            lambda: self.env.update(PATH=""),
            lambda: self.env.update(PATH=usage.os.path.relpath(shim.parent)),
            lambda: (self.env.update(PATH=str(shim.parent)), shim.chmod(0o600)),
            shim.unlink,
        ):
            spoil()
            self.assertEqual(self.reject({}, *AGY, "--fetch", why=message % "agy"), 1)
        env = dict(HOME="home", PATH="path", SYSTEMROOT="root", USERPROFILE="home")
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

    def test_fetch_says_when_home_is_not_set_on_windows(self):
        message = (
            "HOME or USERPROFILE is not set. Set HOME or USERPROFILE so the CLI can find "
            "your sign-in."
        )
        installed = str(FILTER.resolve().with_name("codex.exe"))
        for extra in ({}, {"HOME": "", "USERPROFILE": ""}):
            env = dict(PATH="path", SYSTEMROOT="root", **extra)
            with self.subTest(extra=extra), _DIRECT, patch.multiple(
                usage,
                WINDOWS=True,
                os=Mock(environ=env, path=usage.os.path),
                shutil=Mock(which=Mock(return_value=installed)),
            ):
                with self.assertRaises(usage.Reason) as stopped:
                    usage.fetch("codex", 1)
            self.assertEqual(str(stopped.exception), message)

    def test_fetch_says_when_systemroot_is_not_set_on_windows(self):
        message = "SYSTEMROOT is not set. Set SYSTEMROOT so Windows can start the CLI."
        installed = str(FILTER.resolve().with_name("codex.exe"))
        for value in (None, ""):
            env = dict(HOME="home", PATH="path", USERPROFILE="home")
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

    def test_integer_balances_need_no_fraction_objects(self):
        with _DIRECT, patch.object(usage, "Fraction", wraps=usage.Fraction) as convert:
            balances = [usage.remaining_bps(i) for i in range(101)]
            self.assertEqual(balances, [10000 - i * 100 for i in range(101)])
            self.assertEqual(usage.remaining_bps(0, fraction=True), 0)
            self.assertEqual(usage.remaining_bps(1, fraction=True), 10000)
            self.assertEqual(convert.call_count, 0)
            self.assertEqual(
                usage.remaining_bps(usage.Decimal("32.000000000000000000000000000001")), 6799
            )
            self.assertEqual(convert.call_count, 1)

    def test_whole_decimals_skip_fraction_conversion(self):
        values = [usage.Decimal(f"{i}.0") for i in range(64)]
        values.append(usage.Decimal("32.000000000000000000000000000001"))
        with _DIRECT, patch.object(usage, "Fraction", wraps=usage.Fraction) as convert:
            balances = [usage.remaining_bps(value) for value in values]
        self.assertEqual(convert.call_count, 1)
        self.assertEqual(balances, [10000 - i * 100 for i in range(64)] + [6799])
        with self.assertRaises(ValueError):
            usage.remaining_bps(usage.Decimal("0e-129"))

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

    def test_codex_without_a_default_says_how_to_select_a_bucket(self):
        bucket = {"primary": {"usedPercent": 5, "resetsAt": RESET}}
        data = {"rateLimitsByLimitId": {PRIVATE: bucket}}
        why = ("Codex reported no default bucket. Use --limit-id with a bucket ID "
               "from rateLimitsByLimitId.")
        self.assertEqual(self.reject(data, *CODEX, why=why), 1)
        self.check(data, *CODEX, "--limit-id", PRIVATE, short=9500)
        self.reject({"rateLimitsByLimitId": {}}, *CODEX)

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
        self.reject(rpc, *CODEX, "--limit-id", "codex")  # no fallback across buckets
        self.reject({"rateLimits": default}, *CODEX, "--limit-id", "other")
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
                "primary": {"remaining_bps": 8500, "reset_at": RESET, "duration_minutes": 10080},
            })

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
        self.assertEqual(list(self.codex_inventory(data)), ["primary"])

    def test_a_pool_that_knows_both_codex_limits_takes_a_plan_with_only_one(self):
        both = (*CODEX, "--map", "secondary=week", "--limit-id", "codex", "--require-complete")
        for minutes, there, absent in ((10080, "week", "short"), (None, "week", "short"), (300, "short", "week")):
            primary = {"usedPercent": 15, "resetsAt": RESET, "windowDurationMins": minutes}
            with self.subTest(minutes=minutes):
                result = self.invoke({"rateLimits": {"limitId": "codex", "primary": primary}}, *both)
                self.assertEqual(result.returncode, 0, result.stderr)
                reading = json.loads(result.stdout)
                self.assertEqual(reading["windows"], {there: {"remaining_bps": 8500, "reset_at": RESET}})
                self.assertEqual(reading["absent_windows"], [absent])

    def test_codex_reads_a_single_limit_once_for_two_mappings(self):
        primary = {"usedPercent": 15, "resetsAt": RESET, "windowDurationMins": 300}
        named = {"primary": {"usedPercent": 25, "resetsAt": RESET + 1}}
        data = {
            "rateLimits": {"limitId": "codex", "primary": primary},
            "rateLimitsByLimitId": {"codex": named},
        }
        mappings = {"primary": "short", "secondary": "week"}
        with _DIRECT, patch.object(usage, "codex_reading", wraps=usage.codex_reading) as reading:
            result = usage.normalize(
                data, "codex", mappings, "codex", None, RESET - 60, require_complete=True
            )
        self.assertEqual(reading.call_count, 1)
        self.assertEqual(result["windows"], {"short": {"remaining_bps": 7500, "reset_at": RESET}})
        self.assertEqual(result["absent_windows"], ["week"])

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
            "primary": {"remaining_bps": 5000, "reset_at": RESET, "duration_minutes": 300},
            "secondary": {"remaining_bps": 0, "reset_at": RESET, "duration_minutes": 10080},
        })
        for bad in (
            {"primary": primary}, dict(named, secondary=None),
            dict(named, secondary=dict(week, disabled=True)),
            dict(named, secondary=dict(week, ordinaryUsageAllowed="no")),
            dict(named, secondary=dict(week, resetsAt=1)),
            dict(named, secondary=dict(week, windowDurationMins=60)),
            dict(named, spendControlReached=True),
        ):
            data["result"]["rateLimitsByLimitId"]["codex"] = bad
            self.reject(data, *dual)
            self.reject(data, *CODEX_INVENTORY)
        self.reject({"rateLimits": dict(default, limitId=PRIVATE)}, *CODEX_INVENTORY)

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
            self.assertEqual(list(self.codex_inventory(data)), ["primary"])

        # Explicit legacy mappings still use a window omitted or null in the other view.
        for default in (single, empty):
            data = {"rateLimits": default, "rateLimitsByLimitId": {"codex": dual}}
            self.check(data, *CODEX, "--limit-id", "codex", "--map", "secondary=week",
                       short=8500, week=0)

    def test_codex_wrapped_limits_respect_outer_access_flags(self):
        primary = {"usedPercent": 0, "resetsAt": RESET}
        result = {"rateLimits": {"limitId": "codex", "primary": primary}}
        for block in ({"spendControlReached": True}, {"ordinaryUsageAllowed": False}):
            data = {"result": result, **block}
            self.reject(data, *CODEX)
            self.reject(data, *CODEX_INVENTORY)
        primary["usedPercent"] = 100
        self.check({"result": result, "ordinaryUsageAllowed": False}, *CODEX, short=0)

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
        self.reject({"rateLimits": limit}, *CODEX, "--map", "secondary=other")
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
            {"error": PRIVATE},
            {"primary": dict(primary, error=PRIVATE)},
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

    def test_agy_reads_each_mapped_disabled_flag_once(self):
        reads = []

        class Bucket(dict):
            def get(self, key, default=None):
                if key == "disabled":
                    reads.append(self["window"])
                return super().get(key, default)

        data = agy()
        group = data["command"]["data"]["groups"][-1]
        mappings = {f"bucket{i}": f"w{i}" for i in range(64)}
        group["buckets"] = [
            Bucket(window=name, remaining_fraction=1, reset_time=STAMP) for name in mappings
        ]
        group["buckets"][0].update(disabled=False, remaining_fraction=0)
        group["buckets"][-1]["disabled"] = True
        result = usage.normalize(data, "agy", mappings, None, group["name"], RESET - 60)
        self.assertEqual(reads, list(mappings))
        self.assertEqual(result["disabled_windows"], ["w63"])
        self.assertEqual(result["windows"], {
            f"w{i}": {"remaining_bps": 10000 if i else 0, "reset_at": RESET} for i in range(63)
        })

    def test_antigravity_reads_each_mapped_fraction_once(self):
        reads = []

        class Bucket(dict):
            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        mappings = {f"bucket{i}": f"w{i}" for i in range(64)}
        quota = {name: Bucket(remaining_fraction=1, reset_time=STAMP) for name in mappings}
        result = usage.normalize({"quota": quota}, "antigravity", mappings, None, None, RESET - 60)
        self.assertEqual(reads.count("remaining_fraction"), len(mappings))
        self.assertEqual(result["windows"], {
            target: {"remaining_bps": 10000, "reset_at": RESET} for target in mappings.values()
        })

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

    def test_rfc3339_resets_accept_more_than_nine_fractional_digits(self):
        data = agy()
        _, short = data["command"]["data"]["groups"][-1]["buckets"]
        short["reset_time"] = STAMP[:-1] + ".9999999999Z"
        self.check(data, *AGY, short=9876)
        self.check({"quota": {"bucket": short}}, *GOOGLE, short=9876)
        self.assertEqual(self.inventory(data)[1]["5h"]["reset_at"], RESET)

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

    def test_reset_seconds_cache_clear_forces_a_fresh_conversion(self):
        parse = Mock(side_effect=datetime.fromisoformat)
        with _DIRECT, patch.object(usage, "datetime", Mock(fromisoformat=parse)):
            for _ in range(2):
                usage.reset_seconds.cache_clear()
                self.assertEqual(usage.reset_seconds(STAMP), RESET)
        self.assertEqual(parse.call_count, 2)

    def test_reset_seconds_reuses_timestamp_conversion(self):
        stamp = datetime.fromtimestamp(RESET + 4801, timezone.utc).strftime(
            "%Y-%m-%dT%H:%M:%SZ"
        )
        parse = Mock(side_effect=usage.datetime.fromisoformat)
        with _DIRECT, patch.object(usage, "datetime", Mock(fromisoformat=parse)):
            usage.reset_seconds.cache_clear()
            readings = [usage.reset_seconds(stamp) for _ in range(64)]
        self.assertEqual(readings, [RESET + 4801] * 64)
        self.assertEqual(parse.call_count, 1)

    def test_reset_seconds_reuses_a_whole_second_with_any_fraction(self):
        stamp = datetime.fromtimestamp(RESET + 4800, timezone.utc).strftime(
            "%Y-%m-%dT%H:%M:%SZ"
        )
        parse = Mock(side_effect=usage.datetime.fromisoformat)
        with _DIRECT, patch.object(usage, "datetime", Mock(fromisoformat=parse)):
            usage.reset_seconds.cache_clear()
            readings = [
                usage.reset_seconds(stamp[:-1] + f".{i:09d}Z") for i in range(64)
            ]
        self.assertEqual(readings, [RESET + 4800] * 64)
        self.assertEqual(parse.call_count, 1)

    def test_agy_exact_named_group_and_window(self):
        data = agy()
        self.check(data, *AGY, "--map", "weekly=week", short=9876, week=100)
        self.reject(data, "agy", "--map", "5h=short")
        self.reject(data, "agy", "--group", "Gemini", "--map", "5h=short", why=NO_GROUP)
        self.reject(data, *AGY, "--map", "unknown=second")
        self.reject(dict(data, status="ERROR"), *AGY)
        self.reject(dict(data, num_turns=1), *AGY)
        self.reject(dict(data, num_turns=False), *AGY)
        data["command"]["name"] = "chat"
        self.reject(data, *AGY)

    def test_agy_help_says_how_to_find_an_enabled_group(self):
        result = self.invoke({}, *AGY, "--fetch", "--help")
        self.assertEqual(result.returncode, 0, result.stderr)
        help_text = b" ".join(result.stdout.split())
        self.assertIn(b"agy --map requires the exact name of an enabled group", help_text)
        self.assertIn(b"Use --inventory instead of --group and --map", help_text)

    def test_agy_map_without_a_group_says_how_to_list_exact_names(self):
        why = ("No observation. agy --map requires --group with the exact name "
               "of an enabled group. List the exact group names with --inventory.")
        raw = json.dumps(agy()).encode()
        for run in (self.run_filter, self.invoke):
            with self.subTest(run=run.__name__):
                result = run(raw, "agy", "--map", "5h=short")
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                self.assertEqual(result.stderr, (why + "\n").encode())

    def test_an_absent_agy_group_says_how_to_list_exact_names(self):
        self.reject(
            agy(), "agy", "--group", "No Such Group", "--map", "5h=short", why=NO_GROUP
        )

    def test_a_disabled_agy_group_says_how_to_find_an_enabled_one(self):
        data = agy()
        group = data["command"]["data"]["groups"][-1]
        group["disabled"] = True
        why = ("The configured agy group is disabled. Use --inventory instead of "
               "--group and --map to find an enabled group.")
        self.assertEqual(self.reject(data, *AGY, why=why), 1)
        for flag in (0, 1):
            group["disabled"] = flag
            self.reject(data, *AGY)

    def test_agy_group_error_invalidates_only_its_own_balances(self):
        data = agy()
        data["command"]["data"]["groups"][-1]["error"] = PRIVATE
        self.reject(data, *AGY)
        self.check(data, "agy", "--group", "Other", "--map", "5h=short", short=10000)
        other, failed = self.inventory(data)
        self.assertEqual(other["5h"]["remaining_bps"], 10000)
        for period in ("5h", "weekly"):
            self.assertEqual(failed[period], {"state": "unknown"})

    def test_agy_inventory_marks_disabled_errors_as_unknown(self):
        data = agy()
        groups = data["command"]["data"]["groups"]
        groups[0]["buckets"][0].update(disabled=True, error=PRIVATE)
        groups[1].update(disabled=True, error=PRIVATE)
        first, second = self.inventory(data)
        self.assertEqual(first["5h"], {"state": "unknown"})
        self.assertEqual(second["5h"], {"state": "unknown"})
        self.assertEqual(second["weekly"], {"state": "unknown"})

    def test_agy_inventory_allows_only_failed_groups_to_omit_buckets(self):
        data = agy()
        group = data["command"]["data"]["groups"][-1]
        del group["buckets"]
        self.reject(data, *INVENTORY)
        group["error"] = PRIVATE
        self.reject(data, *AGY)
        other, failed = self.inventory(data)
        self.assertEqual(other["5h"]["remaining_bps"], 10000)
        unknown = {"state": "unknown"}
        self.assertEqual(failed, {"name": group["name"], "5h": unknown, "weekly": unknown})

    def test_agy_inventory_and_collector_reject_conflicting_evidence(self):
        data = agy()
        collision = agy()
        groups = collision["command"]["data"]["groups"]
        groups.append(dict(groups[-1], name="gemini MODELS", disabled=True))
        failed = agy()
        failed["command"]["data"]["error"] = PRIVATE
        for bad in (
            dict(data, error={"message": PRIVATE}),
            dict(data, command=dict(data["command"], error=PRIVATE)),
            failed,
            collision,
        ):
            self.reject(bad, *AGY)
            self.reject(bad, *INVENTORY)
        # An independent disabled group cannot invalidate the selected one.
        groups[-1]["name"] = "Gemini Models Preview"
        self.check(collision, *AGY, short=9876)
        self.assertEqual(self.inventory(collision)[-1]["5h"], {"state": "disabled"})
        self.reject(collision, "agy", "--group", "gemini models", "--map", "5h=short", why=NO_GROUP)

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

    def test_agy_selecting_a_group_scans_the_rows_once(self):
        scans = []

        class Rows(list):
            def __iter__(self):
                scans.append(1)
                return super().__iter__()

        data = agy()
        rows = Rows(data["command"]["data"]["groups"])
        data["command"]["data"]["groups"] = rows
        rows.extend(dict(rows[0], name=f"Group {i}") for i in range(len(rows), 33))
        with self.assertRaises(ValueError):
            usage.agy_inventory(data, RESET - 60)
        self.assertEqual(scans, [])
        self.assertIn("5h", usage.agy_limits(data, "Gemini Models"))
        self.assertEqual(scans, [1])

    def test_agy_limits_rejects_none_group_even_with_one_group(self):
        data = agy()
        data["command"]["data"]["groups"] = data["command"]["data"]["groups"][-1:]
        with self.assertRaises(ValueError):
            usage.agy_limits(data, None)

    def test_agy_inventory_reads_each_bucket_field_once(self):
        reads = []

        class Bucket(dict):
            def get(self, key, default=None):
                reads.append(key)
                return super().get(key, default)

            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        data = usage.decode(json.dumps(agy()).encode())
        groups = data["command"]["data"]["groups"]
        buckets = groups[-1]["buckets"]
        groups[:] = [
            {"name": f"Group {i}", "buckets": [Bucket(b, disabled=False) for b in buckets]}
            for i in range(32)
        ]
        rows = usage.agy_inventory(data, RESET - 60)["groups"]
        for key in ("window", "disabled", "remaining_fraction", "reset_time"):
            self.assertEqual(reads.count(key), 64, key)
        self.assertEqual([row["5h"]["remaining_bps"] for row in rows], [9876] * 32)
        self.assertEqual([row["weekly"]["remaining_bps"] for row in rows], [100] * 32)

    def test_agy_inventory_skips_missing_fractions(self):
        data = agy()
        week, short = data["command"]["data"]["groups"][-1]["buckets"]
        del week["remaining_fraction"]
        short["remaining_fraction"] = 0
        with _DIRECT, patch.object(usage, "remaining_bps", wraps=usage.remaining_bps) as convert:
            rows = usage.agy_inventory(data, RESET - 60)["groups"]
        self.assertEqual(convert.call_count, 2)
        self.assertEqual([row["weekly"] for row in rows], [{"state": "unknown"}] * 2)
        self.assertEqual([row["5h"]["state"] for row in rows], ["reported", "exhausted"])

    def test_agy_decodes_repeated_integers_once_per_snapshot(self):
        data = agy()
        groups = data["command"]["data"]["groups"]
        week, short = groups[-1]["buckets"]
        week["remaining_fraction"] = 0
        short["remaining_fraction"] = 1
        groups[:] = [dict(groups[-1], name=f"Group {i}") for i in range(32)]
        raw = json.dumps(data).encode()
        with _DIRECT, patch.object(usage, "integer", wraps=usage.integer) as parse:
            for expected in (2, 4):
                self.assertEqual(usage.decode(raw), data)
                self.assertEqual(parse.call_count, expected)

    def test_agy_decodes_repeated_fractions_once_per_snapshot(self):
        data = agy()
        groups = data["command"]["data"]["groups"]
        groups[:] = [dict(groups[-1], name=f"Group {i}") for i in range(32)]
        with _DIRECT, patch.object(usage, "Decimal", wraps=usage.Decimal) as parse:
            data = usage.decode(json.dumps(data).encode())
        self.assertEqual(parse.call_count, 2)
        rows = usage.agy_inventory(data, RESET - 60)["groups"]
        self.assertEqual([row["5h"]["remaining_bps"] for row in rows], [9876] * 32)
        self.assertEqual([row["weekly"]["remaining_bps"] for row in rows], [100] * 32)

    def test_agy_inventory_reuses_a_decimal_balance_but_checks_each_reset(self):
        data = agy()
        groups = data["command"]["data"]["groups"]
        short = {"window": "5h", "remaining_fraction": usage.Decimal("0.25"), "reset_time": STAMP}
        groups[:] = [{"name": f"Group {i}", "buckets": [dict(short)]} for i in range(32)]
        last = groups[-1]["buckets"]
        del last[0]["reset_time"]
        # An equal fraction with an out-of-range exponent must still fail.
        invalid = usage.Decimal("0.25" + "0" * 127)
        last.append(dict(short, window="weekly", remaining_fraction=invalid))
        with _DIRECT, patch.object(usage, "Fraction", wraps=usage.Fraction) as convert:
            rows = usage.agy_inventory(data, RESET - 60)["groups"]
        self.assertEqual(convert.call_count, 1)
        reported = {"state": "reported", "remaining_bps": 2500, "reset_at": RESET}
        self.assertEqual([row["5h"] for row in rows[:-1]], [reported] * 31)
        self.assertEqual(rows[-1]["5h"], {"state": "reset_unknown", "remaining_bps": 2500})
        self.assertEqual(rows[-1]["weekly"], {"state": "unknown"})

    def test_agy_inventory_converts_only_decimal_balances_to_fractions(self):
        data = agy()
        groups = data["command"]["data"]["groups"]
        groups.extend(dict(groups[0], name=f"Group {i}") for i in range(30))
        data = usage.decode(json.dumps(data).encode())
        with _DIRECT, patch.object(usage, "Fraction", wraps=usage.Fraction) as convert:
            rows = usage.agy_inventory(data, RESET - 60)["groups"]
        self.assertEqual(convert.call_count, 2)
        self.assertEqual([row["5h"]["remaining_bps"] for row in rows], [10000, 9876] + [10000] * 30)
        self.assertEqual(rows[1]["weekly"]["remaining_bps"], 100)

    def test_agy_inventory_reuses_compiled_group_pattern(self):
        data = agy()
        data["command"]["data"]["groups"] = [
            {"name": f"Group {i}", "buckets": []} for i in range(32)
        ]
        with _DIRECT, patch.object(usage.re, "fullmatch", wraps=usage.re.fullmatch) as fullmatch:
            report = usage.agy_inventory(data, RESET - 60)
        self.assertEqual(len(report["groups"]), 32)
        self.assertEqual(fullmatch.call_count, 0)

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
            {"primary": {"remaining_bps": 4500, "reset_at": RESET}},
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
            {"error": PRIVATE},
            {"error": PRIVATE, "remaining_fraction": 0},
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

    def test_help_shows_how_to_map_both_codex_limits(self):
        result = self.invoke({}, "codex", "--fetch", "--help")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(b"--map primary=short --map secondary=week", b" ".join(result.stdout.split()))

    def test_help_says_how_to_check_reset_times(self):
        result = self.invoke({}, *CODEX, "--fetch", "--help")
        self.assertEqual(result.returncode, 0, result.stderr)
        help_text = b" ".join(result.stdout.split())
        self.assertIn(b"Reset times must be in the future", help_text)
        self.assertIn(b"Claude Code (resets_at) and Codex (resetsAt) use Unix seconds", help_text)
        self.assertIn(b"Muse Code (resetsAtMs) uses Unix milliseconds", help_text)
        self.assertIn(b"Antigravity and agy (reset_time) use RFC 3339 with Z or a UTC offset", help_text)
        self.assertIn(b"signed-in Codex, agy or Muse Code", help_text)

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
            {"reset_time": "1970-01-01T00:00:00Z"},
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
            ("--map", "seven_day=other"),
            ("--map", "five_hour=second"),
            ("--map", "seven_day=short"),
            ("--limit-id", PRIVATE),
            ("--unknown", PRIVATE),
            ("--group", PRIVATE),
        ):
            self.reject(data, *CLAUDE, *extra)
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

    def test_map_arguments_do_not_copy_earlier_entries(self):
        copied = 0

        class Args(usage.argparse.Namespace):
            def __setattr__(self, name, value):
                nonlocal copied
                if name == "map" and getattr(self, name, None) and self.map is not value:
                    copied += len(self.map)
                super().__setattr__(name, value)

        class Parser(usage.Parser):
            def parse_args(self):
                return super().parse_args(argv, namespace=Args())

        argv = ["antigravity"]
        quota = {}
        for i in range(64):
            argv.extend(("--map", f"b{i}=w{i}"))
            quota[f"b{i}"] = {"remaining_fraction": i % 2, "reset_time": STAMP}
        stdin = Mock(buffer=io.BytesIO(json.dumps({"quota": quota}).encode()), isatty=Mock(return_value=False))
        emit = Mock()
        with _DIRECT, patch.multiple(usage, Parser=Parser, emit=emit), patch.object(
            sys, "stdin", stdin
        ):
            usage.main()
        self.assertEqual(copied, 0)
        self.assertEqual(json.loads(emit.call_args[0][0])["windows"], {
            f"w{i}": {"remaining_bps": (i % 2) * 10000, "reset_at": RESET} for i in range(64)
        })

    def test_a_reused_parser_starts_with_a_fresh_mapping_list(self):
        parsers = []

        class Parser(usage.Parser):
            def __init__(self, *args, **kwargs):
                super().__init__(*args, **kwargs)
                parsers.append(self)

        data = {"quota": {"a": {"remaining_fraction": 1, "reset_time": STAMP}}}
        stdin = Mock(buffer=io.BytesIO(json.dumps(data).encode()), isatty=Mock(return_value=False))
        with _DIRECT, patch.multiple(usage, Parser=Parser, emit=Mock()), patch.multiple(
            sys, argv=[str(FILTER), "antigravity", "--map", "a=x"], stdin=stdin
        ):
            usage.main()
        args = parsers[0].parse_args(["antigravity", "--map", "b=y"])
        self.assertEqual(args.map, ["b=y"])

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

    def test_read_codex_keeps_fast_models_without_service_tier_ids(self):
        for tier in ("fast", "priority"):
            row = {
                "model": "gpt-6.3-astra",
                "isDefault": True,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
                "defaultServiceTier": tier,
                "serviceTiers": [{}],
            }
            ask = Mock(side_effect=[{}, {}, {"data": [row]}])
            with self.subTest(tier=tier), _DIRECT, patch.dict(
                usage.os.environ, {"SPOOL_MODELS": "1"}
            ), patch.object(usage, "rpc_client", return_value=(Mock(), ask)):
                _, models = usage.read_codex(Mock())
                self.assertTrue(models["gpt-6.3-astra"]["fast"])
                self.assertFalse(models["gpt-6.3-astra"]["faster"])

    def test_read_codex_scans_each_service_tier_once_per_model(self):
        scans = []

        class Tiers(list):
            def __iter__(self):
                for tier in super().__iter__():
                    scans.append(tier["id"])
                    yield tier

        rows = [
            {
                "model": f"gpt-6.{i}-sol",
                "isDefault": i == 0,
                "defaultReasoningEffort": "medium",
                "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
                "serviceTiers": Tiers([{"id": "standard"}, {"id": "priority"}]),
            }
            for i in range(8)
        ]

        def ask(method, request_id, params):
            return {"data": rows} if method == "model/list" else {}

        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ):
            _, models = usage.read_codex(Mock())
        self.assertEqual(len(models), 9)
        self.assertTrue(models["gpt-6.0-sol"]["faster"])
        self.assertEqual(len(scans), 2 * len(rows))

    def test_read_codex_drops_models_with_malformed_service_tiers(self):
        limits = {"rateLimits": {"primary": {"usedPercent": 55, "resetsAt": RESET}}}
        base = {
            "model": "gpt-6.3-astra",
            "isDefault": True,
            "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
        }
        for place, (tiers, tier) in enumerate((
            (PRIVATE, "priority"),
            ([PRIVATE], "priority"),
            ([{"id": 1}], None),
            ([{"id": "priority", "disabled": True}], None),
            ([{"id": "priority", "hasPermission": False}], "priority"),
            ([{}], None),
            (False, None),
            (0, None),
        )):
            row = dict(base, serviceTiers=tiers)
            if tier is not None:
                row["defaultServiceTier"] = tier
            ask = Mock(side_effect=[{}, limits, {"data": [row]}])
            with self.subTest(place=place), _DIRECT, patch.dict(
                usage.os.environ, {"SPOOL_MODELS": "1"}
            ), patch.object(usage, "rpc_client", return_value=(Mock(), ask)):
                self.assertEqual(usage.read_codex(Mock()), (limits, {}))

    def test_read_codex_drops_models_with_malformed_efforts(self):
        limits = {"rateLimits": {"primary": {"usedPercent": 55, "resetsAt": RESET}}}
        valid = {
            "model": "gpt-6.3-astra",
            "isDefault": True,
            "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
        }
        skipped = dict(
            valid,
            model="gpt-6.2-sol",
            isDefault=False,
            defaultReasoningEffort="persistent",
        )
        # A missing key also drops the list, so record reads past the first bad effort.
        reads = []

        class EmptyEntry(dict):
            def __getitem__(self, key):
                reads.append(key)
                return super().__getitem__(key)

        for place, rows in enumerate((
            [dict(valid, defaultReasoningEffort=None, supportedReasoningEfforts=[EmptyEntry()])],
            [dict(valid, defaultReasoningEffort="--flag", supportedReasoningEfforts=[EmptyEntry()])],
            [dict(valid, supportedReasoningEfforts=[{"reasoningEffort": "--flag"}, EmptyEntry()])],
            [dict(valid, supportedReasoningEfforts=False)],
            [dict(valid, supportedReasoningEfforts=0)],
            [dict(valid, supportedReasoningEfforts="")],
            [dict(valid, supportedReasoningEfforts={})],
            [valid, dict(skipped, supportedReasoningEfforts=False)],
            [valid, dict(skipped, supportedReasoningEfforts=[{"reasoningEffort": 1}])],
        )):
            ask = Mock(side_effect=[{}, limits, {"data": rows}])
            with self.subTest(place=place), _DIRECT, patch.dict(
                usage.os.environ, {"SPOOL_MODELS": "1"}
            ), patch.object(usage, "rpc_client", return_value=(Mock(), ask)):
                self.assertEqual(usage.read_codex(Mock()), (limits, {}))
        self.assertEqual(reads, [])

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
        self.assertEqual(checked, ["medium", "low"] * 8)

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
        self.assertEqual(checked, ["medium", "low"] * 8)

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

    def test_agy_models_scans_all_rows_with_one_pattern_call(self):
        names = [f"gemini-model-{i}" for i in range(60)]
        payload = (
            b"Fetching available models...\n"
            b"other gemini-embedded\tLabel\n"
            b"gemini-empty\t\n"
            b"gemini-space\t\xc2\xa0Label\n"
            + "".join(f"  {name}\tLabel\n" for name in names).encode()
            + b"gemini-trailing\t"
        )
        child = Mock(stdout=Mock(read=Mock(return_value=payload)), wait=Mock(return_value=0))
        pattern = Mock(wraps=usage._AGY_MODEL)
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=Mock(), Timer=Mock(), _AGY_MODEL=pattern
        ):
            models = usage.agy_models("agy", ".", {})
        self.assertEqual(list(models), names)
        self.assertEqual(len(pattern.method_calls), 1)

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
        labels = ("Label", "\u00c9tiquette")
        rows = "".join(
            f"gemini-4-neon-{i:05d}\t{labels[i % 2]}\n" for i in range(20000)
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
        self.assertEqual(len(decoded), 1000)
        self.assertLess(sum(decoded), len(rows) // 2)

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

    def test_agy_models_joins_timer_before_waiting_for_child(self):
        events = []
        child = Mock(
            pid=1234,
            stdout=Mock(read=Mock(return_value=b"gemini-4-neon-low\tGemini Neon (Low)\n")),
            wait=Mock(side_effect=lambda *args, **kwargs: (events.append("wait"), 0)[1]),
        )
        timer = Mock()
        timer.cancel.side_effect = lambda: events.append("cancel")
        timer.join.side_effect = lambda: events.append("join")
        stop = Mock(side_effect=lambda _: events.append("stop"))
        with _DIRECT, patch.multiple(
            usage, spawn=Mock(return_value=child), stop=stop, Timer=Mock(return_value=timer)
        ):
            usage.agy_models("agy", ".", {})
        self.assertEqual(events, ["cancel", "join", "wait", "stop"])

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

    def test_read_codex_keeps_limits_when_the_model_list_reports_an_error(self):
        limits = {"rateLimits": {"primary": {"usedPercent": 55, "resetsAt": RESET}}}
        valid = {
            "model": "gpt-6.3-astra",
            "isDefault": True,
            "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [{"reasoningEffort": "medium"}],
        }
        failed = dict(valid, model="gpt-6.2-sol", isDefault=False, error=PRIVATE)
        bad = dict(valid, supportedReasoningEfforts=[{"reasoningEffort": "max", "error": PRIVATE}])
        skipped_bad = dict(
            valid, model="gpt-6.2-sol", isDefault=False, defaultReasoningEffort="persistent",
            supportedReasoningEfforts=[{"reasoningEffort": "persistent", "error": PRIVATE}],
        )
        skipped_tier_bad = dict(
            valid, model="gpt-6.2-sol", isDefault=False, defaultReasoningEffort="persistent",
            supportedReasoningEfforts=[{"reasoningEffort": "persistent"}],
            serviceTiers=[{"id": "priority", "error": PRIVATE}],
        )
        tiers = [{"id": "priority"}, {"id": "fast", "error": PRIVATE}]
        skipped = dict(
            valid,
            model="gpt-6.2-sol",
            isDefault=False,
            defaultReasoningEffort="persistent",
            supportedReasoningEfforts=[{"reasoningEffort": "persistent"}],
            defaultServiceTier="priority",
            serviceTiers=[{"id": "priority", "error": PRIVATE}],
        )
        denied = {"reasoningEffort": "max", "hasPermission": False}
        for listing in (
            {"data": [valid], "error": PRIVATE},
            {"data": [valid], "permissionDenied": True},
            {"data": [dict(valid, disabled=True)]},
            {"data": [dict(valid, supportedReasoningEfforts=[denied])]},
            {"data": [dict(valid, defaultReasoningEffort="ultra",
                           supportedReasoningEfforts=[denied])]},
            {"data": [valid, failed]},
            {"data": [valid, skipped]},
            {"data": [bad]},
            {"data": [dict(bad, defaultReasoningEffort="ultra")]},
            {"data": [valid, skipped_bad]},
            {"data": [valid, skipped_tier_bad]},
            {"data": [dict(valid, serviceTiers=[{"id": "priority", "error": PRIVATE}])]},
            {"data": [dict(valid, serviceTiers=tiers)]},
            {"data": [dict(valid, serviceTiers=tiers, defaultServiceTier="priority")]}, 
        ):
            ask = Mock(side_effect=[{}, limits, listing])
            with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
                usage, "rpc_client", return_value=(Mock(), ask)
            ):
                self.assertEqual(usage.read_codex(Mock()), (limits, {}))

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

    def test_a_new_codex_model_that_works_with_helpers_leaves_the_others(self):
        row = lambda model, effort, *levels, default=False: dict(
            model=model, isDefault=default, defaultReasoningEffort=effort,
            supportedReasoningEfforts=[dict(reasoningEffort=level) for level in levels])
        rows = [
            # Ultra is max with helpers, and Spool starts none.
            row("gpt-7-sol", "ultra", "high", "max", "ultra", default=True),
            row("gpt-6-sol", "medium", "medium", "high"),
            row("gpt-7-terra", "persistent", "persistent"),
        ]
        ask = lambda method, request_id, params: {"data": rows} if method == "model/list" else {}
        with _DIRECT, patch.dict(usage.os.environ, {"SPOOL_MODELS": "1"}), patch.object(
            usage, "rpc_client", return_value=(lambda *_: None, ask)
        ):
            _, models = usage.read_codex(Mock())
        self.assertEqual({name: (uses["effort"], uses["efforts"], uses["place"]) for name, uses in models.items()}, {
            "gpt-7-sol": ("max", ["high", "max"], 0),
            "default": ("max", ["high", "max"], 0),
            "gpt-6-sol": ("medium", ["medium", "high"], 1),
        })

    def test_read_codex_leaves_out_a_model_without_an_effort_for_it(self):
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
                # A skipped row must not hide a duplicate in either order.
                rows[1]["model"] = valid["model"]
                _, skipped_last = usage.read_codex(Mock())
                rows.reverse()
                _, skipped_first = usage.read_codex(Mock())
            self.assertEqual(list(models), ["gpt-6.3-astra", "default"])
            self.assertEqual(skipped_last, {})
            self.assertEqual(skipped_first, {})

    def test_missing_stdout_is_an_error_for_a_valid_reading(self):
        data = {"rate_limits": {"five_hour": {"used_percentage": 0, "resets_at": RESET}}}
        code = """
import runpy, sys
sys.stdout = None
sys.argv.pop(0)
runpy.run_path(sys.argv[0], run_name="__main__")
"""
        result = subprocess.run(
            [sys.executable, "-I", "-B", "-S", "-c", code, FILTER, *CLAUDE],
            input=json.dumps(data).encode(),
            env=self.env,
            capture_output=True,
            timeout=5,
        )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stderr.strip(), b"No observation. Writing to standard output failed.")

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
        # One that nobody closes is a warning in what a test beside this one reads.
        with process.stderr as said:
            stderr = said.read()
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
        with process.stderr as said:
            stderr = said.read()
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
        with process.stderr as said:
            stderr = said.read()
        self.assertEqual(code, 75)
        self.assertEqual(
            stderr.strip(), b"No observation. Writing to standard output failed."
        )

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


def load_tests(loader, tests, pattern):
    return together.suite(tests)


if __name__ == "__main__":
    unittest.main()
