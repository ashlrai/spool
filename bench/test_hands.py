import contextlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import hands


class WorkloadTests(unittest.TestCase):
    def test_shop_workload_matches_the_smoke_scenarios(self):
        jobs = hands.load(hands.WORKLOAD)
        self.assertEqual([j["id"] for j in jobs],
                         ["add-an-order", "read-the-size-menu", "read-the-embedded-page",
                          "read-the-empty-order", "find-the-last-item", "replace-the-order-summary",
                          "update-the-details-window", "cancel-an-order", "confirm-an-order",
                          "drop-an-item-from-its-menu", "load-the-delayed-preview"])
        self.assertEqual(jobs[9]["steps"], [
            {"args": ["see", "Item 8"], "contains": ['row "Item 8"']},
            {"args": ["press", "Item 8", "Drop"], "contains": ['text "Dropped 8"']},
        ])

    def test_delayed_preview_requires_the_loaded_control(self):
        job = next(job for job in hands.load(hands.WORKLOAD)
                   if job["id"] == "load-the-delayed-preview")
        for reply, outcome in [
            (("ok", 'button "Preview ready" @preview'), "ok"),
            (("ok", ""), "missing_observation"),
            (("command_failed", ""), "command_failed"),
        ]:
            with self.subTest(outcome=outcome):
                call = Mock(side_effect=[
                    ("ok", ""), ("ok", '+   button "Load preview" disabled'),
                    reply, ("ok", ""),
                ])
                report = hands.measure([job], call)
                self.assertEqual([args[0] for args, _ in call.call_args_list],
                                 [["open"], ["press", "Load preview"],
                                  ["wait", "Preview ready"], ["close"]])
                self.assertEqual(report["passed"], int(outcome == "ok"))
                self.assertEqual([step["outcome"] for step in report["jobs"][0]["steps"]],
                                 ["ok", outcome])

    def test_rejects_empty_workloads_and_non_fixture_steps(self):
        with tempfile.TemporaryDirectory() as directory:
            file = Path(directory) / "jobs.json"
            job = {"id": "read", "steps": [{"args": ["see"], "contains": ["Shop"]}]}
            for data in (
                [], [job, job], [{"id": "read", "steps": []}],
                *([{"id": "read", "steps": [{"args": args, "contains": expect}]}]
                  for args, expect in [
                      (["stop"], ["stopped"]), (["press"], ["Shop"]),
                      (["see", "--worker=other"], ["Shop"]), (["see"], []),
                  ]),
            ):
                with self.subTest(data=data):
                    file.write_text(json.dumps(data), encoding="utf-8")
                    with self.assertRaises(ValueError):
                        hands.load(file)

    def test_elapsed_time_excludes_setup_and_keeps_the_strict_limit(self):
        job = {"id": "read", "steps": [
            {"args": ["see"], "contains": ["Shop", "Ready"]},
            {"args": ["press", "Add"], "contains": ["Added"]},
        ]}
        calls = []

        def call(args):
            calls.append(args)
            return "ok", "Shop is Ready. Added."

        with patch.object(hands.time, "perf_counter_ns",
                          side_effect=[0, 499_999_999, 900_000_000, 1_400_000_000]):
            report = hands.measure([job], call)
        self.assertEqual(calls, [["open"], ["see"], ["press", "Add"], ["close"]])
        self.assertEqual(report["passed"], 1)
        steps = report["jobs"][0]["steps"]
        self.assertEqual([s["under_500_ms"] for s in steps], [True, False])
        self.assertEqual([s["ms"] for s in steps], [499.999999, 500])

    def test_fails_at_a_missing_observation_or_error_and_attempts_to_close(self):
        job = {"id": "read", "steps": [
            {"args": ["see"], "contains": ["Shop"]},
            {"args": ["press", "Add"], "contains": ["Added"]},
        ]}
        for failure, reason in [
            (("ok", "unrelated fixture text"), "missing_observation"),
            (("timeout", ""), "timeout"),
            (("command_failed", ""), "command_failed"),
        ]:
            with self.subTest(reason=reason):
                calls = []

                def call(args):
                    calls.append(args)
                    return failure if args[0] == "see" else ("ok", "")

                report = hands.measure([job], call)
                self.assertEqual(calls, [["open"], ["see"], ["close"]])
                self.assertEqual(report["passed"], 0)
                self.assertEqual(report["jobs"][0]["steps"][0]["outcome"], reason)
                self.assertNotIn("unrelated fixture text", json.dumps(report))

    def test_open_and_cleanup_failures_prevent_a_pass(self):
        job = {"id": "read", "steps": [{"args": ["see"], "contains": ["Shop"]}]}
        for verb in ("open", "close"):
            with self.subTest(verb=verb):
                seen = []

                def call(args):
                    seen.append(args[0])
                    return ("command_failed", "") if args[0] == verb else ("ok", "Shop")

                report = hands.measure([job], call)
                self.assertEqual(report["passed"], 0)
                self.assertEqual(report["jobs"][0][verb], "command_failed")
                self.assertEqual(seen, ["open", "close"] if verb == "open" else
                                 ["open", "see", "close"])

    def test_cli_uses_an_isolated_pool_and_leaves_the_fixture_in_place(self):
        with tempfile.TemporaryDirectory() as directory:
            # A Mac keeps temporary folders behind a link.
            root = Path(directory).resolve()
            fixture = root / "Demo Shop.app"
            fixture.mkdir()
            spool = root / "spool"
            spool.touch()
            workload = root / "jobs.json"
            workload.write_text(json.dumps([{
                "id": "read", "steps": [{"args": ["see", "main"], "contains": ["Shop"]}],
            }]), encoding="utf-8")
            workdirs = set()
            verbs = []

            def call(command, **options):
                pool = Path(command[2])
                workdirs.add(pool.parent)
                self.assertEqual(pool.parent, Path(options["cwd"]))
                self.assertEqual(json.loads(pool.read_text(encoding="utf-8"))
                                 ["resources"]["fixture"]["apps"], [fixture.name])
                self.assertEqual(command[:2], [str(spool), "--pool"])
                self.assertEqual(command[3:8], ["hands", "--worker", "fixture", "--in", str(root)])
                self.assertEqual(command[9], fixture.stem)
                self.assertEqual(command[10:], ["main"] if command[8] == "see" else [])
                verbs.append(command[8])
                self.assertEqual(options["stdin"], subprocess.DEVNULL)
                text = "Shop" if len(verbs) <= 3 else "different"
                return subprocess.CompletedProcess(command, 0, stdout=text)

            with patch.object(sys, "argv", ["hands.py", str(spool), str(fixture),
                                           "--workload", str(workload)]), \
                    patch.object(hands.subprocess, "run", side_effect=call):
                for exit_code in (0, 1):
                    with contextlib.redirect_stdout(io.StringIO()) as output:
                        self.assertEqual(hands.main(), exit_code)
                    self.assertEqual(json.loads(output.getvalue())["passed"], 1 - exit_code)
            self.assertEqual(verbs, ["open", "see", "close"] * 2)
            self.assertTrue(fixture.is_dir())
            self.assertTrue(all(not directory.exists() for directory in workdirs))


if __name__ == "__main__":
    unittest.main()
