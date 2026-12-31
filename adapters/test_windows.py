"""Exercise native Windows adapter paths offline, including on Unix CI."""

from concurrent.futures import TimeoutError as FutureTimeout
import io
import json
import os
from pathlib import Path
import sys
import tempfile
from threading import Event
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import glm_usage
import test_worker
import usage
import worker


class WindowsAdapters(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.binary = str(self.root / "codex.exe")
        Path(self.binary).touch()
        self.env = {
            "PATH": str(self.root), "USERPROFILE": str(self.root),
            "SYSTEMROOT": "C:\\Windows", "OPENAI_API_KEY": "ignore-me",
        }
        for module in [worker, usage, glm_usage]:
            for name, value in [("WINDOWS", True), ("signal", None)]:
                ctx = patch.object(module, name, value)
                ctx.start()
                self.addCleanup(ctx.stop)

    def test_cli_requires_native_program_and_only_allowed_environment(self):
        args = SimpleNamespace(
            provider="codex", model=None, effort=None, fast=False, timeout=4, quota_events=False, replace=False,
            shell=False, devin_workspace=None, console=None, release=None, project=None, steps=worker.Steps(),
            reading=worker.Reading(),
        )
        with (
            patch.dict(os.environ, self.env, clear=True),
            patch("shutil.which", return_value=self.binary) as which,
            patch("subprocess.run", return_value=SimpleNamespace(returncode=0)) as execute,
        ):
            self.assertEqual(worker.prerequisites(args), ("available", "cli_present"))
            worker.cli_request(args, "task", "writer", self.root)
            which.assert_called_with("codex.exe")
            self.assertEqual(execute.call_args.args[0][0], self.binary)
            env = execute.call_args.kwargs["env"]
            self.assertEqual(env["HOME"], self.env["USERPROFILE"])
            self.assertEqual(env["USERPROFILE"], env["HOME"])
            self.assertEqual(env["SYSTEMROOT"], self.env["SYSTEMROOT"])
            self.assertNotIn("OPENAI_API_KEY", env)
            for ext in [".cmd", ".BAT"]:
                launcher = self.root / ("codex" + ext)
                launcher.touch()
                which.return_value = str(launcher)
                self.assertEqual(worker.prerequisites(args), ("unavailable", "cli_missing"))
                with self.assertRaises(worker.Refusal):
                    worker.cli_request(args, "task", "writer", self.root)
            self.assertEqual(execute.call_count, 1)

    def test_http_worker_and_probe_without_signals(self):
        def respond(body):
            if body is None:
                return {"data": [{"id": "fixture"}]}
            return test_worker.CHAT

        port, requests = test_worker.AdapterTests.serve(self, respond)
        argv = ["worker", "local", "--model", "fixture", "--port", port]
        # A probe allows two seconds, and a loaded runner can spend them all before
        # the fixture answers. The deadline test below covers a hung server.
        for _ in range(3):
            with (
                patch.object(sys, "argv", [*argv, "--probe"]),
                patch("builtins.print") as emit,
            ):
                worker.main()
            state = json.loads(emit.call_args.args[0])["state"]
            if state == "available":
                break
        self.assertEqual(state, "available")
        data = json.dumps(test_worker.REQUEST).encode()
        output = io.BytesIO()
        with (
            patch.object(sys, "argv", argv),
            patch.object(sys, "stdin", SimpleNamespace(buffer=io.BytesIO(data))),
            patch.object(sys, "stdout", SimpleNamespace(buffer=output)),
        ):
            worker.main()
        self.assertEqual(json.loads(output.getvalue()), dict(test_worker.ANSWER, tokens=11))
        paths = [path for path, _, _ in requests]
        self.assertEqual((set(paths[:-1]), paths[-1]), ({"/v1/models"}, "/v1/chat/completions"))
        self.assertNotIn("Authorization", requests[-1][1])
        self.assertNotIn("DO_NOT_FORWARD", json.dumps(requests[-1][2]))

    def test_http_deadline_does_not_wait_for_blocked_server(self):
        ready = Event()
        self.addCleanup(ready.set)
        with self.assertRaises(TimeoutError):
            worker.windows_request(0.05, ready.wait, 5)
        with patch.object(glm_usage, "fetch", side_effect=lambda *_: ready.wait(5)):
            with self.assertRaises(FutureTimeout):
                glm_usage.windows_fetch(0.05)

    def test_glm_filtered_fetch_uses_the_windows_deadline(self):
        envelope = {"success": True, "data": {"limits": [
            {"type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 54},
        ]}}
        with patch.object(glm_usage, "fetch", return_value=json.dumps(envelope).encode()) as fetch:
            sample = glm_usage.observe(["--fetch"])
            self.assertEqual(sample["windows"]["5h"]["remaining_bps"], 4600)
            fetch.assert_called_once()

    def test_cli_fetch_reaps_child_and_rejects_late_data(self):
        child = Mock()
        child.stdin, child.stdout = io.BytesIO(), io.BytesIO()
        child.wait.return_value = 0
        with (
            patch.dict(os.environ, self.env, clear=True),
            patch("shutil.which", return_value=self.binary),
            patch("subprocess.Popen", return_value=child) as spawn,
            patch("usage.read_codex", return_value={"worked": True}) as read,
        ):
            self.assertEqual(usage.fetch("codex", 2), {"worked": True})
            self.assertEqual(spawn.call_args.args[0], [self.binary, "app-server"])
            self.assertFalse(spawn.call_args.kwargs["start_new_session"])
            self.assertNotIn("OPENAI_API_KEY", spawn.call_args.kwargs["env"])
            child.wait.assert_called_once()
            child.kill.assert_not_called()
            stopped = Event()
            child.kill.side_effect = stopped.set
            read.side_effect = lambda _: stopped.wait(5)
            with self.assertRaises(TimeoutError):
                usage.fetch("codex", 0.05)
            child.kill.assert_called_once()
            self.assertEqual(child.wait.call_count, 2)


if __name__ == "__main__":
    unittest.main()
