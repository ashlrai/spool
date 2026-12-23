"""Synthetic Grok Build CLI and API contract tests. No live requests."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from threading import Barrier
import unittest
from unittest.mock import Mock, patch

import grok


PRIVATE = "SYNTHETIC_PRIVATE_VALUE"
MODEL = "grok-4.7"
SHA = "dc" * 20
RUN = "run-00000000-0000-0000-0000-000000000001"
ENGINE = os.environ.get("SPOOL_BIN")
CASE = {"version": 1, "challenge": "alias-3", "values": [1, 2, 3, 6]}
MISSION = ["plan", "--model", MODEL, "--challenge", "alias-3"]
PUBLIC = ["plan", "--model", MODEL, "--repo", "AshlrAI/Spool", "--commit", SHA]


def example_agent(body):
    return dict(
        id=body["agentId"],
        name=body["name"],
        env={"type": "cloud"},
        repos=[],
        autoCreatePR=False,
        workOnCurrentBranch=False,
        latestRunId=RUN,
        url=PRIVATE,
    )


def example_run(body, status="FINISHED", **extras):
    return dict(id=RUN, agentId=body["agentId"], status=status, **extras)


class GrokTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.state = self.root / "state"
        self.output = self.root / "out.json"
        environment = patch.dict(
            os.environ,
            {grok.KEY: PRIVATE, "HOME": str(self.root), "PATH": str(self.root)},
            clear=True,
        )
        environment.start()
        self.addCleanup(environment.stop)
        network = patch(
            "grok.http.client.HTTPSConnection", side_effect=AssertionError("unexpected network")
        )
        self.network = network.start()
        self.addCleanup(network.stop)
        self.calls = []
        self.payload = None
        self.result = json.dumps(CASE)
        self.lose = False
        self.commit = SHA

    def invoke(self, args, expected=0):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            code = grok.main([str(arg) for arg in args])
        self.assertEqual(err.getvalue(), "")
        self.assertNotIn(PRIVATE, out.getvalue())
        self.assertEqual(code, expected, out.getvalue()[:180])
        return json.loads(out.getvalue())

    def provider(self, host, path, body=None):
        self.calls.append((host, path, body))
        if host == grok.GITHUB:
            self.assertIsNone(body)
            if path == "/repos/ashlrai/spool":
                return {"private": False, "visibility": "public", "full_name": "AshlrAI/Spool"}
            self.assertEqual(path, "/repos/ashlrai/spool/git/commits/" + SHA)
            return {"sha": self.commit}
        self.assertEqual(host, grok.BUILD)
        if path == "/v1/models":
            self.assertIsNone(body)
            return {
                "items": [
                    {"id": MODEL, "displayName": PRIVATE},
                    {"id": "composer-2.5"},
                    {"id": PRIVATE},
                    {"id": "composer-latest"},
                    {"id": "claude-4.6-sonnet-thinking"},
                ]
            }
        if path == "/v1/agents":
            self.assertTrue(list(self.state.glob("*.intent.json")))
            self.assertIsNotNone(body)
            self.payload = body
            if self.lose:
                raise TimeoutError(PRIVATE)
            return {"agent": example_agent(body), "run": example_run(body, "CREATING")}
        self.assertIsNone(body)
        base = "/v1/agents/" + self.payload["agentId"]
        if path == base:
            return example_agent(self.payload)
        if path == base + "/runs?limit=2":
            return {"items": [example_run(self.payload)], "nextCursor": None}
        if path == base + "/usage?runId=" + RUN:
            totals = {
                "inputTokens": 10,
                "outputTokens": 5,
                "cacheReadTokens": 7,
                "cacheWriteTokens": 2,
                "totalTokens": 24,
            }
            return {
                "totalUsage": totals,
                "runs": [{"id": RUN, "usage": totals, "usageUuid": PRIVATE}],
            }
        self.assertEqual(path, base + "/runs/" + RUN)
        return example_run(self.payload, result=self.result, ignored=PRIVATE)

    def params(self, mission=MISSION):
        preview = self.invoke(mission)
        key = preview["plan_sha256"]
        launch = mission + ["--launch", "--state", self.state, "--expect-plan", key]
        status = ["status", "--state", self.state, "--id", key]
        return key, launch, status

    def test_previews_are_stable_offline_and_cannot_attach_repositories(self):
        for args in [MISSION, PUBLIC]:
            preview = self.invoke(args)
            self.assertEqual(preview, self.invoke(args))
            self.assertEqual(preview.pop("state"), "preview")
            approved = preview.pop("plan_sha256")
            self.assertEqual(approved, grok.digest(preview))
            body = preview["request"]
            self.assertEqual(
                set(body), {"agentId", "name", "model", "mode", "prompt", "autoCreatePR"}
            )
            self.assertEqual(body["mode"], "plan")
            self.assertFalse(body["autoCreatePR"])
            self.assertRegex(body["agentId"], "^bc-" + grok.UUID + "$")
            self.assertEqual(preview["billing"], "unknown")
        self.network.assert_not_called()
        self.assertEqual(list(self.root.iterdir()), [])

    def test_every_bundled_challenge_has_a_fixed_prompt(self):
        cases = Path(__file__).resolve().parents[1] / "examples" / "community" / "cases.json"
        for identity in json.loads(cases.read_bytes()):
            text = self.invoke([*MISSION[:-1], identity])["request"]["prompt"]["text"]
            self.assertIn(identity, text)
            self.assertNotIn("https:", text)

    @unittest.skipUnless(ENGINE, "set SPOOL_BIN to a built Spool CLI to compare the sizes")
    def test_sizes_end_where_those_of_the_engine_end(self):
        rows = json.loads(subprocess.run([ENGINE, "community", "list"], check=True, stdout=subprocess.PIPE).stdout)
        self.assertEqual({row["id"].split("-")[0] for row in rows["challenges"]}, set(grok.RULES))
        for rule, (first, last, _) in grok.RULES.items():
            for size, known in [(first - 1, False), (first, True), (last, True), (last + 1, False)]:
                identity = f"{rule}-{size}"
                run = [ENGINE, "community", "prompt", identity]
                with self.subTest(identity):
                    done = subprocess.run(run, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                    self.assertEqual(done.returncode == 0, known)
                    report = self.invoke([*MISSION[:-1], identity], 0 if known else 1)
                    if known:
                        self.assertIn(f'"{identity}"', report["request"]["prompt"]["text"])

    def test_unapproved_input_never_contacts_a_provider(self):
        key, launch, _ = self.params()
        for args in [
            [*launch[:-1], "0" * 64],
            [*launch[:-2]],
            [*launch[:4], "busy-2", *launch[5:]],
            [*MISSION, "--commit", SHA],
            [*MISSION, "--extra", PRIVATE],
            [*MISSION, "--lau"],
            [*MISSION[:-1], "alias-33"],
            [*MISSION[:-1], "alias-03"],
            [*MISSION[:-1], "alias-"],
            [*MISSION[:-1], "alias"],
            [*MISSION[:-1], "alias-3-1"],
            [*MISSION[:-1], "other-1"],
            [*PUBLIC[:-1], "main"],
            [*PUBLIC[:4], "../repo", *PUBLIC[5:]],
            [*PUBLIC[:4], "user:pass@host/repo", *PUBLIC[5:]],
            ["plan", "--model", "auto", "--challenge", "tie-1"],
            ["plan", "--model", PRIVATE, "--challenge", "tie-1"],
            ["status", "--state", self.root, "--id", "../" + key],
        ]:
            self.invoke(args, 1)
        self.network.assert_not_called()
        self.assertFalse(self.state.exists())

    def test_dry_inventory_and_missing_build_key_are_distinct(self):
        os.environ.pop(grok.KEY)
        os.environ["XAI_API_KEY"] = PRIVATE
        with patch("grok.shutil.which", return_value=None):
            row = self.invoke(["inventory"])
            self.assertEqual(
                (row["cli"], row["usage"], row["cloud_key"]), ("missing", "offline", False)
            )
            self.assertEqual(self.invoke(["inventory", "--usage"])["usage"], "missing")
        self.assertEqual(self.invoke(["cloud"])["state"], "missing")
        self.network.assert_not_called()

    def test_isolated_stdin_invocation_and_no_session_usage_arguments(self):
        if os.name == "nt":
            self.skipTest("test executable uses a Unix shebang")
        exe = self.root / "grok"
        exe.write_text(
            "#!"
            + sys.executable
            + """
import json,os,sys
assert not set(os.environ)&{'GROK_BUILD_API_KEY','XAI_API_KEY','CLOAK','NODE_OPTIONS'}
commands={
 ("--version",):"grok 1.0.116 (d45bc0d81417)",
 ("--help",):"  usage    Print your plan's usage limit",
 ("usage","--help"):"  --json   Print plan JSON",
 ("usage","--json"):json.dumps({"private":"SYNTHETIC_PRIVATE_VALUE","used_percent":0}),
}
assert sys.argv[1]=="--no-auto-update"
print("SYNTHETIC_PRIVATE_VALUE",file=sys.stderr)
print(commands[tuple(sys.argv[2:])])
"""
        )
        exe.chmod(0o700)
        result = subprocess.run(
            [sys.executable, "-I", "-S", "-", "inventory", "--usage"],
            input=Path(__file__).with_name("runtime.py").read_bytes()
            + b"\n"
            + Path(grok.__file__).read_bytes(),
            capture_output=True,
            check=True,
            env=dict(os.environ, XAI_API_KEY=PRIVATE, CLOAK=PRIVATE),
            cwd=self.root,
            timeout=10,
        )
        self.assertNotIn(PRIVATE.encode(), result.stdout + result.stderr)
        self.assertEqual(result.stderr, b"")
        value = json.loads(result.stdout)
        self.assertEqual(value["cli_version"], "1.0.116")
        self.assertEqual(value["usage"], "unrecognized")
        self.assertTrue(value["cloud_key"])
        self.assertIsNone(value["used_percent"])
        self.assertIsNone(value["reset_at"])

    def test_older_cli_never_treats_usage_as_a_prompt(self):
        with (
            patch("grok.shutil.which", return_value=str(self.root / "grok.exe")),
            patch("grok.local_command", side_effect=[b"grok 1.0.0", b"  models   Models"]) as run,
        ):
            self.assertEqual(self.invoke(["inventory", "--usage"])["usage"], "unsupported")
            self.assertEqual(run.call_count, 2)

    def test_capability_exposes_only_exact_numeric_first_party_ids(self):
        with patch("grok.exchange", side_effect=self.provider):
            result = self.invoke(["cloud"])
        self.assertEqual(result["models"], ["composer-2.5", MODEL])
        self.assertEqual(result["billing"], "unknown")
        self.assertEqual(self.calls, [(grok.BUILD, "/v1/models", None)])

    def test_cloud_and_github_origins_never_share_auth(self):
        for status, expected in [
            (200, "ok"),
            (307, "failed"),
            (401, "unauthorized"),
            (403, "forbidden"),
            (429, "rate_limited"),
            (500, "failed"),
        ]:
            reply = Mock(status=status, length=None)
            reply.getheader.side_effect = lambda h, default="": (
                "application/json" if h == "Content-Type" else default
            )
            reply.read.return_value = b'{"items":[]}'
            client = Mock()
            client.getresponse.return_value = reply
            with patch("grok.http.client.HTTPSConnection", return_value=client):
                self.assertEqual(self.invoke(["cloud"])["state"], expected)
                self.assertEqual(client.request.call_count, 1)
                self.assertEqual(
                    client.request.call_args.kwargs["headers"]["Authorization"], "Bearer " + PRIVATE
                )
                if status != 200:
                    reply.read.assert_not_called()
                else:
                    grok.exchange(grok.GITHUB, "/repos/ashlrai/spool")
                    self.assertNotIn("Authorization", client.request.call_args.kwargs["headers"])
        for host, path, body in [
            ("other.example", "/v1/models", None),
            (grok.BUILD, "//other", None),
            (grok.GITHUB, "/repo", {}),
            (grok.BUILD, "/v1/agents/id/runs", {}),
        ]:
            with self.assertRaises(grok.Problem):
                grok.exchange(host, path, body)

    def test_duplicate_keys_oversized_output_and_impossible_numbers_rejected(self):
        for raw in [
            b'{"items":[],"items":[]}',
            b'{"n":NaN}',
            b'{"n":' + b"1" * 25 + b"}",
            b" " * grok.LIMIT + b"{}",
        ]:
            with self.assertRaises(grok.Problem):
                grok.decode(raw)

    def test_single_post_then_bounded_status_and_private_new_file(self):
        key, launch, check = self.params()
        with patch("grok.exchange", side_effect=self.provider):
            reply = self.invoke(launch)
            self.assertEqual((reply["state"], reply["run_id"]), ("submitted", RUN))
            self.assertEqual(self.invoke(launch)["state"], "already_submitted")
            result = self.invoke(check + ["--usage", "--out", self.output])
            self.assertEqual(result["status"], "FINISHED")
            self.assertEqual(result["tokens"]["totalTokens"], 24)
            self.assertEqual(result["artifact"], "unverified")
            self.assertTrue(result["exported"])
            self.assertEqual(result["plan_sha256"], key)
            self.assertEqual(json.loads(self.output.read_bytes()), CASE)
            self.assertEqual(
                self.invoke(check + ["--out", self.output], 1)["state"], "already_exists"
            )
            self.assertEqual(sum(body is not None for _, _, body in self.calls), 1)
            for path in [*self.state.iterdir(), self.output]:
                if os.name != "nt":
                    self.assertEqual(path.stat().st_mode & 0o077, 0)
                self.assertNotIn(PRIVATE.encode(), path.read_bytes())

    def test_existing_result_file_is_refused_before_any_request(self):
        _, launch, check = self.params()
        with patch("grok.exchange", side_effect=self.provider):
            self.invoke(launch)
            before = len(self.calls)
            self.output.write_text("kept")
            report = self.invoke(check + ["--out", f"{self.output}/"], 1)
            self.assertEqual(report["state"], "already_exists")
            report = self.invoke(check + ["--usage", "--out", self.output], 1)
            self.assertEqual(report["state"], "already_exists")
            self.assertEqual(len(self.calls), before)
            self.assertEqual(self.output.read_text(), "kept")
            self.output.unlink()
            self.assertTrue(self.invoke(check + ["--out", self.output])["exported"])

    def test_missing_result_directory_is_named_before_any_request(self):
        _, launch, check = self.params()
        path = self.root / "results" / "out.json"
        with patch("grok.exchange", side_effect=self.provider):
            self.invoke(launch)
            before = len(self.calls)
            report = self.invoke(check + ["--out", path], 1)
            self.assertEqual(report["state"], "output_directory_missing")
            self.assertEqual(len(self.calls), before)
            path.parent.mkdir()
            self.assertTrue(self.invoke(check + ["--out", path])["exported"])
            self.assertEqual(json.loads(path.read_bytes()), CASE)

    def test_empty_result_path_is_refused_before_any_request(self):
        _, launch, check = self.params()
        with patch("grok.exchange", side_effect=self.provider):
            self.invoke(launch)
            before = len(self.calls)
            report = self.invoke(check + ["--out", ""], 1)
            self.assertEqual(report["state"], "arguments")
            self.assertEqual(len(self.calls), before)

    def test_missing_or_file_state_directory_is_reported_as_invalid_state(self):
        _, launch, check = self.params()
        self.assertEqual(self.invoke(check, 1)["state"], "invalid_state")
        self.state.write_text("not a directory")
        self.assertEqual(self.invoke(launch, 1)["state"], "invalid_state")
        self.assertEqual(self.state.read_text(), "not a directory")
        nested = [*launch[:-3], self.root / "missing" / "state", *launch[-2:]]
        self.assertEqual(self.invoke(nested, 1)["state"], "invalid_state")
        self.network.assert_not_called()

    def test_result_never_becomes_the_receipt_of_another_job(self):
        _, launch, check = self.params()
        other, launch_other, _ = self.params([*MISSION[:-1], "alias-4"])
        with patch("grok.exchange", side_effect=self.provider):
            self.invoke(launch)
            before = len(self.calls)
            for suffix in [".intent.json", ".run.json", ".INTENT.JSON", ".intent.json/", ".run.json/."]:
                path = f"{self.state}/{other}{suffix}"
                self.assertEqual(self.invoke(check + ["--out", path], 1)["state"], "arguments")
                self.assertFalse(Path(path).exists())
            self.assertEqual(len(self.calls), before)
            self.assertEqual(self.invoke(launch_other)["state"], "submitted")

    def test_uncertain_submission_recovers_after_restart_without_another_post(self):
        self.lose = True
        _, launch, check = self.params()
        with patch("grok.exchange", side_effect=self.provider):
            first = self.invoke(launch, 1)
            self.assertEqual(first["state"], "uncertain")
            self.assertEqual(self.invoke(launch, 1), first)
            self.assertEqual(len(self.calls), 2)
            result = self.invoke(check)
            self.assertEqual(result["run_id"], RUN)
            self.assertEqual(len(self.calls), 5)
            self.assertEqual(self.invoke(launch)["state"], "already_submitted")
            self.assertEqual(len(self.calls), 5)
            self.assertEqual(sum(body is not None for _, _, body in self.calls), 1)

    def test_recovered_run_is_looked_up_once_when_reading_it_fails(self):
        self.lose = True
        _, launch, check = self.params()

        def limited(host, path, body=None):
            reply = self.provider(host, path, body)
            if path.endswith("/runs/" + RUN):
                raise grok.Problem("rate_limited")
            return reply

        with patch("grok.exchange", side_effect=limited):
            self.invoke(launch, 1)
            counts = []
            for _ in range(3):
                before = len(self.calls)
                self.assertEqual(self.invoke(check, 1)["state"], "rate_limited")
                counts.append(len(self.calls) - before)
            self.assertEqual(counts, [3, 1, 1])
        with patch("grok.exchange", side_effect=self.provider):
            before = len(self.calls)
            self.assertEqual(self.invoke(check)["run_id"], RUN)
            self.assertEqual(len(self.calls), before + 1)
        self.assertEqual(sum(body is not None for _, _, body in self.calls), 1)

    def test_torn_run_receipt_is_recovered_without_another_post(self):
        key, launch, check = self.params()
        path = self.state / (key + ".run.json")
        with patch("grok.exchange", side_effect=self.provider):
            self.invoke(launch)
            whole = path.read_bytes()
            for torn in [b"", whole[:20], b"\0" * 20]:
                with self.subTest(torn=torn):
                    path.write_bytes(torn)
                    self.assertEqual(self.invoke(launch, 1)["state"], "uncertain")
                    self.assertEqual(self.invoke(check)["run_id"], RUN)
                    self.assertEqual(path.read_bytes(), whole)
                    self.assertEqual(self.invoke(launch)["state"], "already_submitted")
            self.assertEqual(sum(body is not None for _, _, body in self.calls), 1)

    def test_repeated_status_reads_each_receipt_once_and_never_saves_again(self):
        _, launch, check = self.params()
        with patch("grok.exchange", side_effect=self.provider):
            self.invoke(launch)
            with (
                patch("grok.save_once") as save,
                patch("grok.read_record", wraps=grok.read_record) as read,
            ):
                for _ in range(3):
                    self.assertEqual(self.invoke(check)["run_id"], RUN)
                save.assert_not_called()
                self.assertEqual(read.call_count, 6)

    def test_existing_state_directory_is_not_synced_again_on_launch(self):
        _, launch, _ = self.params()
        with (
            patch("grok.exchange", side_effect=self.provider),
            patch("grok.sync_directory", wraps=grok.sync_directory) as sync,
        ):
            self.invoke(launch)
            self.assertEqual(
                [call.args[0] for call in sync.call_args_list].count(self.state.parent), 1
            )
            sync.reset_mock()
            for _ in range(3):
                self.assertEqual(self.invoke(launch)["state"], "already_submitted")
            sync.assert_not_called()

    def test_reviewed_receipt_survives_template_change_without_dispatching_again(self):
        _, launch, check = self.params()
        with patch("grok.exchange", side_effect=self.provider):
            self.invoke(launch)
            with patch("grok.prompt", return_value="Updated public template"):
                self.assertEqual(self.invoke(launch, 1)["state"], "plan_mismatch")
                self.assertEqual(self.invoke(check)["status"], "FINISHED")
            with patch.dict(grok.RULES):
                del grok.RULES["alias"]
                report = self.invoke(check + ["--out", self.output])
                self.assertEqual(report["artifact"], "unverified")
                self.assertTrue(report["exported"])
            rule = grok.RULES["alias"]
            with patch.dict(grok.RULES, {"alias": (4, rule[1], rule[2])}):
                self.assertEqual(self.invoke(check)["status"], "FINISHED")
            self.assertEqual(sum(body is not None for _, _, body in self.calls), 1)

    def test_receipt_storage_failure_blocks_network_write(self):
        _, launch, _ = self.params()
        with (
            patch("grok.exchange", side_effect=self.provider),
            patch("grok.sync_directory", side_effect=[None, OSError(PRIVATE)]),
        ):
            self.invoke(launch, 1)
        self.assertEqual(self.calls, [(grok.BUILD, "/v1/models", None)])
        self.assertEqual(self.invoke(launch, 1)["state"], "uncertain")

    def test_ambiguous_or_unrelated_response_never_becomes_a_receipt(self):
        self.lose = True
        _, launch, check = self.params()
        with patch("grok.exchange", side_effect=self.provider):
            self.invoke(launch, 1)
        agent = example_agent(self.payload)
        run = example_run(self.payload)
        for invalid in [
            dict(agent, name="wrong"),
            dict(agent, repos=[{"url": PRIVATE}]),
            dict(agent, autoCreatePR=True),
            dict(agent, env={"type": "pool"}),
            dict(agent, latestRunId="../../x"),
        ]:
            with patch("grok.exchange", return_value=invalid) as lookup:
                self.invoke(check, 1)
                self.assertEqual(lookup.call_count, 1)
        for rows in [
            dict(items=[]),
            dict(items=[run, run]),
            dict(items=[run], nextCursor=PRIVATE),
            dict(items=[dict(run, agentId="foreign")]),
            dict(items=[dict(run, status=PRIVATE)]),
            dict(items=[dict(run, git={"branches": [{"branch": PRIVATE}]})]),
        ]:
            with patch("grok.exchange", side_effect=[agent, rows]):
                self.invoke(check + ["--out", self.output], 1)
        self.assertFalse(self.output.exists())
        self.assertFalse(list(self.state.glob("*.run.json")))

    def test_approval_torn_or_changed_receipt_and_symlink_are_fail_closed(self):
        key, launch, check = self.params()
        self.state.mkdir(mode=0o700)
        path = self.state / (key + ".intent.json")
        path.write_text("{}")
        self.invoke(launch, 1)
        self.invoke(check, 1)
        self.network.assert_not_called()
        if os.name != "nt":
            path.unlink()
            path.symlink_to(self.root / "missing")
            self.invoke(launch, 1)
            self.invoke(check, 1)
            self.assertFalse((self.root / "missing").exists())
            self.network.assert_not_called()

    def test_concurrent_launch_has_exactly_one_dispatch_owner(self):
        key, _, _ = self.params()
        approved = grok.plan(dict(repo=None, commit=None, challenge="alias-3", model=MODEL))
        self.state.mkdir(mode=0o700)
        barrier = Barrier(2)

        def shared():
            barrier.wait(timeout=4)
            return {"state": "ok", "models": [MODEL]}

        def start():
            try:
                return grok.launch(approved, self.state, key)["state"]
            except grok.Problem as exc:
                return str(exc)

        with (
            patch("grok.cloud", side_effect=shared),
            patch("grok.exchange", side_effect=self.provider),
        ):
            with ThreadPoolExecutor(max_workers=2) as pool:
                replies = [
                    job.result(timeout=7) for job in [pool.submit(start), pool.submit(start)]
                ]
        self.assertEqual(replies.count("submitted"), 1)
        self.assertEqual(len(self.calls), 1)

    def test_refused_launch_names_the_cause_and_leaves_no_receipt(self):
        _, launch, _ = self.params()
        with patch.dict(os.environ, {grok.KEY: ""}):
            self.assertEqual(self.invoke(launch, 1)["state"], "missing")
        self.network.assert_not_called()
        for error, expected in [
            (grok.Problem("unauthorized"), "unauthorized"),
            (grok.Problem("forbidden"), "forbidden"),
            (grok.Problem("rate_limited"), "rate_limited"),
            (TimeoutError(PRIVATE), "cloud_unavailable"),
        ]:
            with patch("grok.exchange", side_effect=error) as network:
                self.assertEqual(self.invoke(launch, 1)["state"], expected)
                self.assertEqual(network.call_count, 1)
        self.assertFalse(list(self.state.iterdir()))

    def test_public_exact_commit_is_verified_before_launch(self):
        _, launch, check = self.params(PUBLIC)
        self.commit = "a" * 40
        with patch("grok.exchange", side_effect=self.provider):
            self.assertEqual(self.invoke(launch, 1)["state"], "public_reference_unavailable")
            self.assertFalse(list(self.state.iterdir()))
            self.commit = SHA
            self.result = json.dumps(
                dict(file="src/main.rs", line=1, input="Empty pool", expected="Reject input")
            )
            self.assertEqual(self.invoke(launch)["state"], "submitted")
            self.assertIn(
                "https://github.com/ashlrai/spool/tree/" + SHA, self.payload["prompt"]["text"]
            )
            self.assertNotIn("repos", self.payload)
            self.assertTrue(self.invoke(check + ["--out", self.output])["exported"])
        result = json.loads(self.output.read_bytes())
        self.assertTrue(result["untrusted"])
        self.assertEqual(result["commit"], SHA)

    def test_result_that_repeats_the_key_is_never_saved(self):
        _, launch, check = self.params(PUBLIC)
        clean = dict(file="src/main.rs", line=1, input="Empty pool", expected="Reject input")
        with patch("grok.exchange", side_effect=self.provider):
            self.invoke(launch)
            for field in ["file", "input", "expected"]:
                plain = json.dumps(dict(clean, **{field: PRIVATE}))
                for reply in [plain, plain.replace(PRIVATE, "\\u0053" + PRIVATE[1:])]:
                    with self.subTest(reply=reply):
                        self.result = reply
                        report = self.invoke(check + ["--out", self.output])
                        self.assertEqual(report["artifact"], "invalid")
                        self.assertFalse(self.output.exists())
            self.result = json.dumps(clean)
            self.assertTrue(self.invoke(check + ["--out", self.output])["exported"])

    def test_incomplete_public_reference_is_reported_as_unavailable(self):
        _, launch, _ = self.params(PUBLIC)
        public = dict(private=False, visibility="public", full_name="AshlrAI/Spool")
        models = {"items": [{"id": MODEL}]}
        for replies in [
            [dict(public, full_name=None)],
            [public, {}],
        ]:
            with patch("grok.exchange", side_effect=[models, *replies]) as network:
                report = self.invoke(launch, 1)
                self.assertEqual(report["state"], "public_reference_unavailable")
                self.assertEqual(network.call_count, 1 + len(replies))
        self.assertFalse(list(self.state.iterdir()))

    def test_private_moved_repository_and_unlisted_model_are_rejected(self):
        _, launch, _ = self.params(PUBLIC)
        public = dict(private=False, visibility="public", full_name="ashlrai/spool")
        for reply in [
            dict(public, private=True),
            dict(public, visibility="internal"),
            dict(public, full_name="different/repo"),
        ]:
            with patch("grok.exchange", side_effect=[{"items": [{"id": MODEL}]}, reply]) as network:
                self.invoke(launch, 1)
                self.assertEqual(network.call_count, 2)
        with patch("grok.exchange", return_value={"items": []}) as network:
            self.assertEqual(self.invoke(launch, 1)["state"], "model_unavailable")
            self.assertEqual(network.call_count, 1)
        self.assertFalse(list(self.state.iterdir()))

    def test_result_data_never_executes_or_publishes_and_bad_totals_stay_unknown(self):
        _, launch, check = self.params()
        with patch("grok.exchange", side_effect=self.provider):
            self.invoke(launch)
            for case in [
                dict(CASE, version=True),
                dict(CASE, values=[True, 2, 3, 4]),
                dict(CASE, values=[1, 2, 3, 9999]),
                dict(CASE, challenge="busy-4"),
                dict(CASE, script=PRIVATE),
                PRIVATE * 500,
            ]:
                self.result = json.dumps(case)
                report = self.invoke(check + ["--out", self.output])
                self.assertEqual(report["artifact"], "invalid")
                self.assertFalse(self.output.exists())
        with patch(
            "grok.exchange",
            side_effect=[
                example_run(self.payload, result=json.dumps(CASE)),
                {"runs": [{"id": "foreign"}]},
            ],
        ):
            self.assertIsNone(self.invoke(check + ["--usage"])["tokens"])
        # Each kind has numbers of its own. The older ones never went past 64.
        for challenge, values in [("checks-3", [9, 3, 7, 8]), ("pause-150", [5, 2, 75, 6]), ("turn-1", [250, 1, 1, 8])]:
            spec = {"challenge": challenge}
            told = {"version": 1, "challenge": challenge, "values": values}
            self.assertEqual(grok.artifact(spec, json.dumps(told)), told)
            for wrong in (0, 251):
                with self.subTest(challenge=challenge, wrong=wrong), self.assertRaises(grok.Problem):
                    grok.artifact(spec, json.dumps(dict(told, values=[wrong] + values[1:])))
        for path in ["../../file", "/absolute", "../folder", "dir\\file", ".env", "name:stream"]:
            with self.assertRaises(grok.Problem):
                grok.artifact(
                    {"challenge": None, "commit": SHA, "repo": "ashlrai/spool"},
                    json.dumps(dict(file=path, line=1, input="example", expected="test")),
                )


if __name__ == "__main__":
    unittest.main()
