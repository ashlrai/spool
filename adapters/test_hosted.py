"""Sessions in a maker's cloud, with stand-ins for every maker. Nothing is started and no network is used."""
from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

import hosted

SCRIPT = str(Path(hosted.__file__).resolve())
ENVIRONMENT = "asenvcfg_synthetic"
ROUTINE = "trig_01Synthetic"
KEY = "synthetic-key-0123"
PULL = "https://github.com/ashlrai/spool/pull/55"
# Whoever has another repository is told to leave it alone.
TASK = ("This is about ashlrai/spool on GitHub. If that is not the repository you have, change nothing. "
        "Do not wait for a person: if a choice is unclear, make the smallest safe choice and go on; "
        "if no choice is safe, stop and say why.\n\nRepair it.")
# Notes how it was called and does what the file `how` says.
CODEX = """
import json, os, sys, time
home = os.environ["HOME"]
with open(home + "/called", "a") as f:
    print(json.dumps(dict(argv=sys.argv[1:], said=sys.stdin.read())), file=f)
how = open(home + "/how").read()
if how not in ("starts", "breaks"):
    sys.exit(how)
print("Starting", file=sys.stderr)
for kind in ("thread.started", "turn.started"):
    print(json.dumps(dict(type=kind, thread_id="0199-synthetic")), flush=True)
if how == "breaks":
    sys.exit("stream disconnected before completion")
while not os.path.exists(home + "/finish"):
    time.sleep(0.05)
print(json.dumps(dict(type="turn.completed")))
"""


@unittest.skipIf(os.name == "nt", "the stand-in is a Unix program")
class CodexTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.addCleanup((self.root / "finish").touch)
        file = self.root / "codex"
        file.write_text(f"#!{sys.executable} -IS\n{CODEX}")
        file.chmod(0o700)
        # Those that stand in for Codex without a process of their own.
        when = patch.object(hosted, "began", return_value="once")
        when.start()
        self.addCleanup(when.stop)
        self.env = dict(HOME=str(self.root), PATH=f"{self.root}{os.pathsep}{os.environ['PATH']}")
        self.job = dict(job="offer-main-tree-12", title="tree: Repair it", task="Repair it.", commit="dc" * 20,
                        remote="https://keeper:secret@github.com/ashlrai/spool.git", folder=str(self.root / "cloud"))

    def say(self, how, *args):
        (self.root / "how").write_text(how)
        done = subprocess.run([sys.executable, "-I", "-S", SCRIPT, *args], input=json.dumps(self.job).encode(),
                              stdout=subprocess.PIPE, env=self.env, check=True, timeout=60)
        said = json.loads(done.stdout)
        self.assertEqual(said.pop("version"), 1)
        return said

    def called(self):
        path = self.root / "called"
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def test_codex_goes_on_by_itself_and_starts_once_for_a_job(self):
        codex = ["codex", "--environment", ENVIRONMENT]
        said = self.say("starts", *codex, "start")
        self.assertEqual(said, dict(state="started", id="0199-synthetic", url="https://chatgpt.com/codex"))
        self.assertEqual(self.say("starts", *codex, "look"), dict(state="working"))
        self.assertEqual(self.say("starts", *codex, "start"), said)
        [call] = self.called()
        self.assertEqual(call["said"], TASK)
        self.assertEqual(call["argv"], ["exec", "--cloud", "--env", ENVIRONMENT, "--ignore-user-config",
                                        "--skip-git-repo-check", "--json", "-"])
        (self.root / "finish").touch()
        for _ in range(200):
            state = self.say("starts", *codex, "look")["state"]
            if state == "ended":
                break
            time.sleep(0.05)
        self.assertEqual(state, "ended")

    def test_a_second_codex_start_reads_no_log_bytes(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        noise = (b"x" * 1023 + b"\n") * 1024

        class FakeRun:
            pid = 1
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write(noise)
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
            stdout.flush()
            return FakeRun()

        with patch.object(hosted.subprocess, "Popen", start):
            self.assertEqual(hosted.codex_start(args, self.job)["id"], "0199-synthetic")
        read, real = [], Path.open

        class Counted:
            def __init__(self, file):
                self.file = file

            def __enter__(self):
                return self

            def __exit__(self, *args):
                self.file.close()

            def __iter__(self):
                return self

            def __next__(self):
                line = next(self.file)
                read.append(len(line))
                return line

        def opened(target, *open_args, **options):
            file = real(target, *open_args, **options)
            mode = open_args[0] if open_args else "r"
            return Counted(file) if target == path and "r" in mode else file

        with patch.object(Path, "open", opened):
            self.assertEqual(hosted.codex_start(args, self.job)["id"], "0199-synthetic")
        self.assertEqual(sum(read), 0)

    def test_a_look_at_codex_reads_only_the_end_of_a_long_log(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        item = json.dumps(dict(type="item.completed", text="x" * 1000)) + "\n"
        path.write_text(item * 1000)
        read, real = [], Path.open

        def opened(path, *args, **options):
            file = real(path, *args, **options)
            inner = file.read

            def counted(*most):
                data = inner(*most)
                read.append(len(data))
                return data

            file.read = counted
            return file

        for more, state in [("", "working"), ('{"type": "turn.completed"}\nBye\n', "ended")]:
            with path.open("a") as log:
                log.write(more)
            read.clear()
            with patch.object(Path, "open", opened):
                self.assertEqual(hosted.codex_look(None, self.job), dict(state=state))
            self.assertTrue(0 < sum(read) <= 1 << 16, sum(read))

    def test_codex_looks_read_an_unchanged_log_only_once(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes((b"x" * 1023 + b"\n") * 64)
        read, real = [], Path.open

        def opened(target, *args, **options):
            file = real(target, *args, **options)
            if target == path and "r" in (args[0] if args else "r"):
                inner = file.read

                def counted(*most):
                    data = inner(*most)
                    read.append(len(data))
                    return data

                file.read = counted
            return file

        with patch.object(Path, "open", opened):
            for _ in range(16):
                self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
            self.assertEqual(sum(read), 1 << 16)
            for chunk in (b"x" * (1 << 16), b"x"):
                with real(path, "ab") as log:
                    log.write(chunk)
                read.clear()
                self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
                self.assertEqual(sum(read), len(chunk))

    def test_codex_looks_read_an_unfinished_line_again_only_after_the_log_grows(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type": "turn.started"}\n{"type": "turn.comp')
        read, real = [], Path.open

        def opened(target, *args, **options):
            file = real(target, *args, **options)
            if target == path and "r" in (args[0] if args else "r"):
                inner = file.read

                def counted(*most):
                    data = inner(*most)
                    read.append(len(data))
                    return data

                file.read = counted
            return file

        with patch.object(Path, "open", opened):
            for _ in range(16):
                self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        self.assertEqual(sum(read), path.stat().st_size)
        with path.open("ab") as log:
            log.write(b'leted"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_codex_look_reads_an_unfinished_line_again_only_when_it_ends(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        first = b'{"type":"turn.completed","text":"' + b"x" * 4096
        path.write_bytes(first)
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        read, real = [], Path.open

        def opened(target, *args, **options):
            file = real(target, *args, **options)
            if target == path and "r" in (args[0] if args else "r"):
                inner = file.read

                def counted(*most):
                    data = inner(*most)
                    read.append(len(data))
                    return data

                file.read = counted
            return file

        chunks = [b"x" * 16] * 32 + [b'"}\n']
        with patch.object(Path, "open", opened):
            for chunk in chunks[:-1]:
                with real(path, "ab") as log:
                    log.write(chunk)
                self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
            with real(path, "ab") as log:
                log.write(chunks[-1])
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertLessEqual(sum(read), 2 * path.stat().st_size)

    def test_codex_look_splits_new_output_once(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_text('{"type": "turn.completed"}\n')
        splits, real = [], Path.open

        class Counted(bytes):
            def splitlines(self, *args):
                splits.append(len(self))
                return super().splitlines(*args)

        def opened(target, *args, **options):
            file = real(target, *args, **options)
            if target == path and "r" in (args[0] if args else "r"):
                inner = file.read
                file.read = lambda *most: Counted(inner(*most))
            return file

        with patch.object(Path, "open", opened):
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertEqual(splits, [path.stat().st_size])

    def test_codex_says_why_a_session_failed_each_time_it_is_asked(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        end = dict(type="turn.failed", error=dict(message="The environment is not published."))
        for error, why in [(end["error"], "The session failed: The environment is not published."),
                           ({}, "The session failed."), ("odd", "The session failed.")]:
            path.write_text('{"type":"thread.started"}\n' + json.dumps({**end, "error": error}) + "\n")
            hosted.codex_mark(path).unlink(missing_ok=True)
            for _ in range(2):
                self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended", failed=True, why=why))

    def test_a_codex_that_ended_without_a_last_word_works_no_more(self):
        codex = ["codex", "--environment", ENVIRONMENT]
        self.assertEqual(self.say("breaks", *codex, "start")["state"], "started")
        self.job["id"], end = "0199-synthetic", time.monotonic() + 20
        while (said := self.say("breaks", *codex, "look")) == dict(state="working") and time.monotonic() < end:
            time.sleep(0.05)
        self.assertEqual(said, dict(state="ended"))

        # After a restart another process can have its number.
        self.job["job"] = "offer-main-tree-13"
        self.say("starts", *codex, "start")
        self.assertEqual(self.say("starts", *codex, "look"), dict(state="working"))
        note = hosted.codex_note(hosted.codex_log(self.job))
        pid, _ = json.loads(note.read_text())
        note.write_text(json.dumps([pid, "another time"]))
        self.assertEqual(self.say("starts", *codex, "look"), dict(state="ended"))

        # One that an older Spool started has no such note.
        self.job["job"] = "offer-main-tree-14"
        self.say("breaks", *codex, "start")
        hosted.codex_note(hosted.codex_log(self.job)).unlink()
        self.assertEqual(self.say("breaks", *codex, "look"), dict(state="working"))

    def test_codex_look_waits_for_a_completion_line_to_end(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.started"}\n{"type":"turn.completed"}')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write(b"\n")
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_codex_look_ignores_a_completion_split_by_a_unicode_line_end(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        event = json.dumps(dict(type="turn.completed", text="before\u2028after"), ensure_ascii=False)
        path.write_bytes(event.encode() + b"\n")
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))

    def test_codex_says_what_is_missing_and_can_be_asked_again(self):
        for how, why in [("Not logged in. Run `codex login`.", "codex login"), ("no such environment", "published")]:
            said = self.say(how, "codex", "--environment", ENVIRONMENT, "start")
            self.assertEqual(said["state"], "refused")
            self.assertIn(why, said["why"])
        self.job["remote"] = "https://example.invalid/project.git"
        self.assertEqual(self.say("starts", "codex", "--environment", ENVIRONMENT, "start")["state"], "refused")
        self.assertEqual(len(self.called()), 2)

    def test_only_its_owner_can_read_a_codex_log(self):
        self.addCleanup(os.umask, os.umask(0o022))
        said = self.say("starts", "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "started")
        self.assertEqual(hosted.codex_log(self.job).stat().st_mode & 0o777, 0o600)

    def test_a_refused_codex_start_says_what_codex_said(self):
        said = self.say("The model `gpt-99` does not exist.", "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("It said: The model `gpt-99` does not exist.", said["why"])

    def test_a_refused_codex_start_does_not_pass_on_terminal_controls(self):
        said = self.say("\x1b[2KThe model does not exist.", "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertTrue(said["why"].isprintable())
        self.assertIn("The model does not exist.", said["why"])

    def test_a_probe_starts_nothing_and_says_what_is_missing(self):
        ready = dict(state="available", evidence="worker_ready", billing_class="subscription")
        codex, claude = ["codex", "--environment", ENVIRONMENT], ["claude", "--routine", ROUTINE]
        for args in (["codex"], ["codex", "--environment", "main"], claude, ["devin"], ["grok"]):
            self.assertEqual(self.say("starts", *args, "--probe"),
                             dict(state="unavailable", evidence="settings_missing"))
        self.assertEqual(self.say("starts", "codex", "start")["state"], "refused")
        self.env[hosted.CLAUDE_KEY] = KEY
        self.assertEqual(self.say("starts", "claude", "--routine", "../fire", "--probe")["evidence"],
                         "settings_missing")
        for args in (claude, codex):
            target = dict(kind="hosted_session", provider=args[0])
            self.assertEqual(self.say("starts", *args, "--probe"), dict(ready, target=target))
        (self.root / "codex").unlink()
        self.env["PATH"] = str(self.root)
        self.assertEqual(self.say("starts", *codex, "--probe")["evidence"], "cli_missing")
        self.assertEqual(self.called(), [])

    def test_refused_codex_start_says_how_to_fix_a_missing_cli(self):
        (self.root / "codex").unlink()
        self.env["PATH"] = str(self.root)
        said = self.say("starts", "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("PATH", said["why"])
        self.assertIn("docs/hosted.md", said["why"])
        self.assertEqual(self.called(), [])

    def test_codex_rejects_non_positive_seconds(self):
        for bad in ("0", "-1"):
            args = ["codex", "--environment", ENVIRONMENT, "--seconds", bad]
            self.assertEqual(self.say("starts", *args, "--probe"),
                             dict(state="unavailable", evidence="settings_missing"))
            self.assertEqual(self.say("starts", *args, "start")["state"], "refused")
        self.assertEqual(self.called(), [])

    def test_codex_start_reads_the_log_once_while_waiting(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        read, real, polls = [], Path.open, [0]

        def opened(target, *open_args, **options):
            file = real(target, *open_args, **options)
            if target == path and "r" in (open_args[0] if open_args else "r"):
                inner = file.read

                def counted(*most):
                    data = inner(*most)
                    read.append(len(data))
                    return data

                file.read = counted
            return file

        class FakeRun:
            pid = 1
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write(b"Starting...\n" * 100)
            stdout.flush()
            return FakeRun()

        def wait(_):
            polls[0] += 1
            if polls[0] == 5:
                with real(path, "ab") as log:
                    log.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')

        with patch.object(hosted.subprocess, "Popen", start), patch.object(hosted.time, "sleep", wait), \
                patch.object(Path, "open", opened):
            said = hosted.codex_start(args, self.job)
        self.assertEqual(said["id"], "0199-synthetic")
        self.assertEqual(sum(read), path.stat().st_size)

    def test_a_refused_codex_start_reads_a_long_log_once_in_chunks(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        read, real = [], Path.open
        body = (b"x" * 1000 + b"\n") * 1000 + b"The model does not exist.\n"

        def opened(target, *open_args, **options):
            file = real(target, *open_args, **options)
            if target == path and "r" in (open_args[0] if open_args else "r"):
                inner = file.read

                def counted(*most):
                    data = inner(*most)
                    read.append(len(data))
                    return data

                file.read = counted
            return file

        class FakeRun:
            pid = 1
            stdin = io.BytesIO()
            poll = staticmethod(lambda: 1)

        def start(argv, stdout, **options):
            stdout.write(body)
            stdout.flush()
            return FakeRun()

        with patch.object(hosted.subprocess, "Popen", start), patch.object(Path, "open", opened), \
                self.assertRaises(hosted.Refused) as raised:
            hosted.codex_start(args, self.job)
        self.assertIn("It said: The model does not exist.", str(raised.exception))
        self.assertFalse(path.exists())
        self.assertEqual(sum(read), len(body))
        self.assertLessEqual(max(read), 1 << 16)

    def test_codex_rejects_a_job_id_that_escapes_its_folder(self):
        (self.root / "cloud").mkdir()
        (self.root / "outside.jsonl").write_text('{"type": "turn.completed"}\n')
        self.job["job"] = "../outside"
        self.assertEqual(self.say("starts", "codex", "--environment", ENVIRONMENT, "look"), dict(state="unknown"))
        self.job["job"] = "../new"
        said = self.say("starts", "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("not a safe file name", said["why"])
        self.assertFalse((self.root / "new.jsonl").exists())
        self.assertEqual(self.called(), [])

    def test_codex_refuses_and_cleans_up_when_cli_cannot_start(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        with patch.object(hosted.subprocess, "Popen", side_effect=PermissionError(13, "Permission denied")), \
                self.assertRaises(hosted.Refused) as raised:
            hosted.codex_start(args, self.job)
        self.assertIn("Permission denied", str(raised.exception))
        self.assertFalse(path.exists())

    def test_codex_refuses_when_the_log_cannot_be_created(self):
        (self.root / "cloud").write_text("not a folder")
        said = self.say("starts", "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("could not be created", said["why"])
        self.assertEqual(self.called(), [])

        (self.root / "cloud").unlink()
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        with patch.object(hosted.os, "open", side_effect=PermissionError(13, "Permission denied")), \
                self.assertRaises(hosted.Refused) as raised:
            hosted.codex_start(args, self.job)
        self.assertIn("Permission denied", str(raised.exception))

    def test_codex_refuses_and_cleans_up_when_no_executable_was_found(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10, cli=None)

        def start(argv, **options):
            if argv[0] is None:
                raise TypeError("expected str, bytes or os.PathLike object, not NoneType")
            raise FileNotFoundError(2, "No such file or directory")

        with patch.object(hosted.subprocess, "Popen", start), \
                self.assertRaises(hosted.Refused) as raised:
            hosted.codex_start(args, self.job)
        self.assertIn("No such file or directory", str(raised.exception))
        self.assertFalse(path.exists())

    def test_codex_start_hides_other_makers_keys(self):
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        environments = []

        class FakeRun:
            pid = 1
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            environments.append(dict(options.get("env", os.environ)))
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
            return FakeRun()

        keys = dict.fromkeys([hosted.CLAUDE_KEY, hosted.DEVIN_KEY, hosted.GROK_KEY], KEY)
        with patch.dict(os.environ, keys), patch.object(hosted.subprocess, "Popen", start):
            said = hosted.codex_start(args, self.job)
        self.assertEqual(said["id"], "0199-synthetic")
        [environment] = environments
        for name in keys:
            self.assertNotIn(name, environment)

    def test_codex_look_does_not_scan_path_for_the_cli(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_text('{"type": "turn.completed"}\n')
        args = hosted.argparse.Namespace(maker="codex", action="look", probe=False, environment=ENVIRONMENT,
                                         seconds=10, routine=None, organization=None, most_acus=None, model=None)
        with patch.object(hosted.shutil, "which", wraps=hosted.shutil.which) as which, \
                patch.object(sys, "stdin", io.StringIO(json.dumps(self.job))):
            self.assertEqual(hosted.answer(args), dict(state="ended"))
        self.assertEqual(which.call_count, 0)

    def test_codex_start_scans_path_once_for_the_cli(self):
        args = hosted.argparse.Namespace(maker="codex", action="start", probe=False, environment=ENVIRONMENT,
                                         seconds=10, routine=None, organization=None, most_acus=None, model=None)

        class FakeRun:
            pid = 1
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        programs = []

        def start(argv, stdout, **options):
            programs.append(argv[0])
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
            return FakeRun()

        with patch.object(hosted.subprocess, "Popen", start), \
                patch.object(hosted.shutil, "which", return_value=str(self.root / "codex")) as which, \
                patch.object(sys, "stdin", io.StringIO(json.dumps(self.job))):
            said = hosted.answer(args)
        self.assertEqual(said, dict(state="started", id="0199-synthetic", url="https://chatgpt.com/codex"))
        self.assertEqual(programs, [str(self.root / "codex")])
        self.assertEqual(which.call_count, 1)

    def test_codex_only_parses_log_lines_for_needed_events(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        noise = (json.dumps(dict(type="item.completed", text="x" * 100)) + "\n") * 200
        path.write_text(noise + json.dumps(dict(type="turn.completed")) + "\n")
        with patch.object(hosted.json, "loads", wraps=hosted.json.loads) as loads:
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertEqual(loads.call_count, 1)

    def test_codex_look_stops_scanning_after_the_first_ending_event(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_text((json.dumps(dict(type="turn.completed")) + "\n") * 50)
        with patch.object(hosted.json, "loads", wraps=hosted.json.loads) as loads:
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertEqual(loads.call_count, 1)

    def test_codex_start_stops_reading_a_busy_log_at_its_deadline(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=1)
        now, real = [0.0], Path.open

        class FakeRun:
            pid = 1
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write((b"x\n" * (1 << 15)) * 2)
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
            stdout.flush()
            return FakeRun()

        def opened(target, *open_args, **options):
            file = real(target, *open_args, **options)
            if target == path and "r" in (open_args[0] if open_args else "r"):
                inner = file.read

                def counted(*most):
                    data = inner(*most)
                    if data:
                        now[0] += 0.5
                    return data

                file.read = counted
            return file

        def wait(_):
            now[0] += 0.5

        with patch.object(hosted.subprocess, "Popen", start), patch.object(hosted.time, "sleep", wait), \
                patch.object(Path, "open", opened), \
                patch.object(hosted.time, "monotonic", side_effect=lambda: now[0]), \
                self.assertRaises(TimeoutError):
            hosted.codex_start(args, self.job)

    def test_codex_start_reads_the_log_after_the_final_wait(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=1)
        now = [0.0]

        class FakeRun:
            pid = 1
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            return FakeRun()

        def wait(_):
            now[0] = 1.0
            with path.open("ab") as log:
                log.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')

        with patch.object(hosted.subprocess, "Popen", start), patch.object(hosted.time, "sleep", wait), \
                patch.object(hosted.time, "monotonic", side_effect=lambda: now[0]):
            said = hosted.codex_start(args, self.job)
        self.assertEqual(said["id"], "0199-synthetic")

    def test_codex_start_reads_output_written_just_before_exit(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        polls = [0]

        class FakeRun:
            pid = 1
            stdin = io.BytesIO()

            def poll(self):
                polls[0] += 1
                if polls[0] == 1:
                    return None
                if polls[0] == 2:
                    with path.open("ab") as log:
                        log.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
                return 0

        def start(argv, stdout, **options):
            return FakeRun()

        with patch.object(hosted.subprocess, "Popen", start):
            said = hosted.codex_start(args, self.job)
        self.assertEqual(said["id"], "0199-synthetic")

    def test_codex_start_does_not_poll_the_program_for_every_log_chunk(self):
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=1)
        now, polls = [0.0], [0]

        class FakeRun:
            pid = 1
            stdin = io.BytesIO()

            def poll(self):
                polls[0] += 1
                return None

        def start(argv, stdout, **options):
            stdout.write((b"x" * 4095 + b"\n") * 1024)
            stdout.flush()
            return FakeRun()

        def wait(_):
            now[0] = 2.0

        with patch.object(hosted.subprocess, "Popen", start), patch.object(hosted.time, "sleep", wait), \
                patch.object(hosted.time, "monotonic", side_effect=lambda: now[0]), \
                self.assertRaises(TimeoutError):
            hosted.codex_start(args, self.job)
        self.assertEqual(polls[0], 4)

    def test_codex_start_backs_off_while_waiting_for_a_session(self):
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=120)
        now, sleeps = [0.0], []

        class FakeRun:
            pid = 1
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            return FakeRun()

        def wait(seconds):
            sleeps.append(seconds)
            now[0] += seconds

        with patch.object(hosted.subprocess, "Popen", start), patch.object(hosted.time, "sleep", wait), \
                patch.object(hosted.time, "monotonic", side_effect=lambda: now[0]), \
                self.assertRaises(TimeoutError):
            hosted.codex_start(args, self.job)
        self.assertLessEqual(len(sleeps), 30)


class ServiceTests(unittest.TestCase):
    """All others are asked over HTTPS, here through a connection that only notes."""

    def setUp(self):
        self.asked, self.replies, self.read = [], [], []
        self.job = dict(job="offer-main-tree-12", title="tree: Repair it", task="Repair it.", commit="dc" * 20,
                        remote="git@github.com:ashlrai/spool.git", id="devin-1")
        test = self

        class Line:
            def __init__(self, host, **options):
                test.assertEqual(options["context"].verify_mode, hosted.ssl.CERT_REQUIRED)
                self.host, self.sock, self.wait = host, self, options["timeout"]

            def settimeout(self, seconds):
                self.wait = seconds

            def connect(self):
                if not test.replies:
                    raise ConnectionRefusedError

            def request(self, method, path, body, headers):
                test.assertEqual(headers["Authorization"], "Bearer " + KEY)
                test.asked.append((method, f"{self.host}{path}", body and json.loads(body)))
                test.headers = headers

            def getresponse(self):
                self.status, self.body, *slow = test.replies.pop(0)
                if self.status is None or slow and slow[0] > self.wait:
                    raise TimeoutError
                return self

            def read(self, most):
                data = self.body if isinstance(self.body, bytes) else json.dumps(self.body).encode()
                test.read.append(len(data))
                return data

            def close(self):
                pass

        self.enterContext(patch.object(hosted.http.client, "HTTPSConnection", Line))
        self.enterContext(patch.dict(os.environ, dict.fromkeys(
            [hosted.CLAUDE_KEY, hosted.DEVIN_KEY, hosted.GROK_KEY], KEY)))

    if sys.version_info < (3, 11):
        def enterContext(self, context):
            context.start()
            self.addCleanup(context.stop)

    def say(self, *args):
        out = io.StringIO()
        with patch.object(sys, "argv", ["hosted.py", *args]), redirect_stdout(out), \
                patch.object(sys, "stdin", io.StringIO(json.dumps(self.job))):
            hosted.main()
        self.assertNotIn(KEY, out.getvalue())
        return json.loads(out.getvalue())

    def test_a_malformed_job_is_answered_in_json(self):
        out = io.StringIO()
        with patch.object(sys, "argv", ["hosted.py", "grok", "start"]), redirect_stdout(out), \
                patch.object(sys, "stdin", io.StringIO("{")):
            hosted.main()
        said = json.loads(out.getvalue())
        self.assertEqual(said["state"], "refused")
        self.assertIn("not valid JSON", said["why"])

    def test_a_non_object_job_is_refused(self):
        for raw in ("null", "[]", '"text"', "123"):
            with self.subTest(raw):
                out = io.StringIO()
                with patch.object(sys, "argv", ["hosted.py", "grok", "start"]), redirect_stdout(out), \
                        patch.object(sys, "stdin", io.StringIO(raw)):
                    hosted.main()
                said = json.loads(out.getvalue())
                self.assertEqual(said["state"], "refused")
                self.assertIn("JSON object", said["why"])
        self.assertEqual(self.asked, [])

    def test_an_incomplete_start_job_is_refused(self):
        original = self.job
        for key in ("remote", "task", "title"):
            with self.subTest(key):
                self.job = {part: value for part, value in original.items() if part != key}
                said = self.say(*self.DEVIN, "start")
                self.assertEqual(said["state"], "refused")
                self.assertIn(key, said["why"])
        self.assertEqual(self.asked, [])

    def test_a_stop_by_hand_says_where_to_stop_the_session(self):
        for maker in ("claude", "codex"):
            with self.subTest(maker):
                said = self.say(maker, "stop")
                self.assertEqual(said["state"], "by_hand")
                self.assertIn(hosted.PAGES[maker], said["why"])
                self.assertIn("stop it there", said["why"])
        self.assertEqual(self.asked, [])

    def test_a_routine_of_claude_gets_the_task(self):
        claude, link = ["claude", "--routine", ROUTINE], "https://claude.ai/code/session_01Synthetic"
        self.replies = [(200, dict(type="routine_fire", claude_code_session_id="session_01Synthetic",
                                   claude_code_session_url=link)), (503, {})]
        self.assertEqual(self.say(*claude, "start"),
                         dict(version=1, state="started", id="session_01Synthetic", url=link))
        self.assertEqual(self.asked, [
            ("POST", f"api.anthropic.com/v1/claude_code/routines/{ROUTINE}/fire", dict(text=TASK))])
        self.assertEqual(self.headers["anthropic-version"], "2026-10-21")
        self.assertTrue(self.headers["anthropic-beta"])
        # It can have begun anyway, and a second request would begin a second one.
        said = self.say(*claude, "start")
        self.assertEqual(said["state"], "unclear")
        self.assertIn("https://claude.ai/code", said["why"])
        # Its maker has no way to ask about it or to stop it.
        self.assertEqual([self.say(*claude, act)["state"] for act in ("look", "stop")], ["unknown", "by_hand"])
        self.assertEqual(len(self.asked), 2)

    DEVIN = ["devin", "--organization", "org-1", "--most-acus", "5"]
    PLACE = "api.devin.ai/v3/organizations/org-1/sessions"

    def test_a_task_tells_the_worker_not_to_wait_for_a_person(self):
        self.replies = [(200, dict(session_id="devin-1"))]
        self.say(*self.DEVIN, "start")
        prompt = self.asked[0][2]["prompt"]
        self.assertIn("Do not wait for a person", prompt)
        self.assertIn("if no choice is safe, stop and say why", prompt)

    def test_devin_gets_the_task_with_a_limit(self):
        self.replies = [(200, dict(session_id="devin-1", url="https://app.devin.ai/sessions/1", status="new"))]
        said = self.say(*self.DEVIN, "start")
        self.assertEqual(said, dict(version=1, state="started", id="devin-1", url="https://app.devin.ai/sessions/1"))
        self.assertEqual(self.asked, [("POST", self.PLACE, dict(
            prompt=TASK, title="tree: Repair it", repos=["ashlrai/spool"], tags=["spool"], max_acu_limit=5))])
        for bad in (self.DEVIN[:3], ["devin", "--organization", "org-1", "--most-acus", "-1"],
                    ["devin", "--organization", "../other", "--most-acus", "5"]):
            self.assertEqual(self.say(*bad, "--probe")["evidence"], "settings_missing")
            self.assertEqual(self.say(*bad, "start")["state"], "refused")
        self.assertEqual(len(self.asked), 1)

    def test_devin_is_looked_at_and_stopped(self):
        for status, detail, state in [
            ("running", "working", "working"),
            ("running", "waiting_for_user", "waiting"),
            ("running", "finished", "ended"),
            ("suspended", None, "ended"),
        ]:
            self.replies = [(200, dict(status=status, status_detail=detail, pull_requests=[dict(pr_url=PULL)]))]
            self.assertEqual(self.say(*self.DEVIN, "look"), dict(version=1, state=state, pull_request=PULL))
        self.replies = [(200, {}), (500, {}), (500, {})]
        self.assertEqual([self.say(*self.DEVIN, "stop")["state"] for _ in range(2)], ["stopped", "unknown"])
        self.assertEqual(self.asked[-2], ("DELETE", self.PLACE + "/devin-1?archive=true", None))

    def test_a_stop_that_was_refused_is_no_trouble_once_the_session_is_over(self):
        for status, state in [("exit", "stopped"), ("running", "unknown"), ("odd", "unknown")]:
            self.replies = [(404, {}), (200, dict(status=status))]
            self.assertEqual(self.say(*self.DEVIN, "stop"), dict(version=1, state=state))
        self.replies = [(200, dict(latestRunId="run-1")), (400, {}),
                        (200, dict(latestRunId="run-1")), (200, dict(status="FINISHED"))]
        self.assertEqual(self.say("grok", "stop"), dict(version=1, state="stopped"))

    def test_a_session_that_somebody_deleted_at_its_maker_is_over(self):
        agent = (200, dict(latestRunId="run-1"))
        for status in 404, 410:
            gone = status, {}
            for maker, *before in (self.DEVIN,), (("grok",),), (("grok",), agent):
                self.replies = [*before, gone]
                self.assertEqual(self.say(*maker, "look"), dict(version=1, state="ended"))
            # Nobody can end it a second time, and a look says why.
            for maker, *before in (self.DEVIN, gone), (("grok",),), (("grok",), agent, gone):
                self.replies = [*before, gone]
                self.assertEqual(self.say(*maker, "stop"), dict(version=1, state="stopped"))
        # A key that is refused or a service that is down says nothing about the session.
        for status in 401, 403, 429, 500:
            for action in "look", "stop":
                self.replies = [(status, {})] * 2
                self.assertEqual(self.say(*self.DEVIN, action), dict(version=1, state="unknown"))

    def test_a_session_failed_only_where_its_maker_says_so(self):
        why = "The session failed."
        for status, detail, more in [
            ("error", None, dict(failed=True, why=why)),
            ("error", "setup_failed\x1b[2K", dict(failed=True, why=f"{why[:-1]}: setup_failed[2K.")),
            ("exit", None, {}), ("suspended", "inactivity", {}), ("running", "finished", {}),
        ]:
            self.replies = [(200, dict(status=status, status_detail=detail))]
            self.assertEqual(self.say(*self.DEVIN, "look"),
                             dict(version=1, state="ended", pull_request=None, **more))

    def test_grok_refuses_a_commit_that_is_not_a_hash(self):
        self.replies = [(200, dict(agent=dict(id="bc-1")))]
        self.job["commit"] = "refs/heads/evil"
        said = self.say("grok", "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("commit", said["why"])
        self.assertEqual(self.asked, [])

    def test_a_grok_session_opens_the_pull_request_and_begins_once(self):
        agent = "bc-00000000-0000-0000-0000-000000000001"
        made = (201, dict(agent=dict(id=agent, url="https://cursor.com/agents/" + agent)))
        self.replies = [made, made]
        for _ in range(2):
            self.assertEqual(self.say("grok", "--model", "grok-4.7", "start")["id"], agent)
        (_, place, body), again = self.asked
        self.assertEqual((place, body), ("api.cursor.com/v1/agents", again[2]))
        self.assertRegex(body.pop("agentId"), r"^bc-[0-9a-f-]{36}$")
        self.assertEqual(body, dict(
            name="tree: Repair it", prompt=dict(text=TASK), model=dict(id="grok-4.7"), autoCreatePR=True,
            repos=[dict(url="https://github.com/ashlrai/spool", startingRef="dc" * 20)]))
        self.job["id"] = agent
        branches = [dict(prUrl="https://elsewhere.example/pull/1"), dict(prUrl=PULL)]
        self.replies = [(200, dict(latestRunId="run-1")), (200, dict(status="FINISHED", git=dict(branches=branches)))]
        self.assertEqual(self.say("grok", "look"), dict(version=1, state="ended", pull_request=PULL))
        self.replies = [(200, dict(latestRunId="run-1")), (200, {})]
        self.assertEqual(self.say("grok", "stop")["state"], "stopped")
        self.assertEqual(self.asked[-1], ("POST", f"api.cursor.com/v1/agents/{agent}/runs/run-1/cancel", {}))

    def test_a_grok_start_conflict_recovers_the_existing_session(self):
        link = "https://cursor.com/agents/bc-synthetic"
        self.replies = [(409, {}), (200, dict(url=link))]
        said = self.say("grok", "start")
        self.assertEqual(said["state"], "started")
        self.assertEqual(said["id"], self.asked[0][2]["agentId"])
        self.assertEqual(said["url"], link)
        self.assertEqual(self.asked[1], ("GET", "api.cursor.com/v1/agents/" + said["id"], None))
        self.replies = [(409, {})]
        self.assertEqual(self.say("grok", "start")["state"], "unclear")

    def test_a_start_that_is_answered_late_is_no_lost_session(self):
        # Rust waits 300 seconds, because some answer only once the session runs.
        grok = dict(agent=dict(id="bc-1", url="https://cursor.com/agents/bc-1"))
        for args, made in ((("grok",), grok), (self.DEVIN, dict(session_id="devin-1")),
                           (("claude", "--routine", ROUTINE), dict(claude_code_session_id="session_1"))):
            with self.subTest(args[0]):
                self.replies = [(200, made, 240)]
                self.assertEqual(self.say(*args, "start")["state"], "started")
                self.replies = [(200, made, 300)]
                self.assertEqual(self.say(*args, "start")["state"], "unclear")
        # A look has no reason to take that long.
        self.replies = [(200, dict(status="running"), 60)]
        self.assertEqual(self.say(*self.DEVIN, "look")["state"], "unknown")

    def test_a_grok_session_whose_start_lost_its_answer_is_found_by_its_name(self):
        link = "https://cursor.com/agents/bc-synthetic"
        for lost in ((None, {}), (502, {}), (200, b"<html>"), (200, {})):
            with self.subTest(lost):
                self.asked, self.replies = [], [lost, (200, dict(url=link))]
                said = self.say("grok", "start")
                self.assertEqual(said, dict(version=1, state="started", id=self.asked[0][2]["agentId"], url=link))
                self.assertEqual(self.asked[1][:2], ("GET", "api.cursor.com/v1/agents/" + said["id"]))
        # Nobody knows whether one begins that is not there yet.
        self.replies = [(None, {}), (404, {})]
        self.assertEqual(self.say("grok", "start")["state"], "unclear")

    def test_only_an_answer_or_no_connection_is_a_clear_no(self):
        # Without a reply nobody is there at all.
        for replies, state in [([], "refused"), ([(403, {})], "refused"), ([(409, {})], "unclear"),
                               ([(302, {})], "unclear"), ([(502, {})], "unclear"), ([(None, {})], "unclear"),
                               ([(200, dict(agent=dict(id="../odd", url="")))], "unclear")]:
            with self.subTest(replies):
                self.replies = replies
                self.assertEqual(self.say("grok", "start")["state"], state)
        self.replies = [(401, {})]
        self.assertEqual(self.say(*self.DEVIN, "look")["state"], "unknown")

    def test_a_probe_rejects_malformed_api_keys(self):
        for key, args in [
            (hosted.CLAUDE_KEY, ["claude", "--routine", ROUTINE]),
            (hosted.DEVIN_KEY, self.DEVIN),
            (hosted.GROK_KEY, ["grok"]),
        ]:
            for bad in ("short", "bad key", "synthetic-é-key"):
                with self.subTest((key, bad)), patch.dict(os.environ, {key: bad}):
                    self.assertEqual(self.say(*args, "--probe"),
                                     dict(version=1, state="unavailable", evidence="settings_missing"))

    def test_only_github_remotes_are_accepted(self):
        for remote in (
            "https://github.com/ashlrai/spool.git",
            "https://keeper:secret@github.com/ashlrai/spool.git",
            "git@github.com:ashlrai/spool.git",
            "ssh://git@github.com/ashlrai/spool",
            "ssh://git@github.com:22/ashlrai/spool.git",
        ):
            self.assertEqual(hosted.repository(remote), "ashlrai/spool")
        for bad in (
            "https://notgithub.com/ashlrai/spool.git",
            "https://evil.example/github.com/ashlrai/spool.git",
            "git@notgithub.com:ashlrai/spool.git",
            "https://github.com/../spool.git",
            "https://github.com/ashlrai/..",
            "git@github.com:./spool.git",
            "https://github.com/ashlrai/spöol.git",
        ):
            with self.subTest(bad), self.assertRaises(hosted.Refused):
                hosted.repository(bad)

    def test_refused_start_names_the_missing_or_invalid_setting(self):
        with patch.dict(os.environ, {hosted.GROK_KEY: ""}):
            self.assertIn(hosted.GROK_KEY, self.say("grok", "start")["why"])
        self.assertIn("--routine", self.say("claude", "--routine", "main", "start")["why"])
        self.assertIn("--most-acus", self.say("devin", "--organization", "org-1", "start")["why"])

    def test_untrusted_session_urls_fall_back_to_the_makers_page(self):
        for maker, args, reply in [
            ("claude", ["claude", "--routine", ROUTINE],
             (200, dict(claude_code_session_id="session_1", claude_code_session_url="https://evil.example/s"))),
            ("devin", self.DEVIN,
             (200, dict(session_id="devin-1", url="javascript:alert(1)"))),
            ("grok", ["grok"],
             (201, dict(agent=dict(id="bc-1", url="https://cursor.com/agents/1\nfake")))),
        ]:
            with self.subTest(maker):
                self.replies = [reply]
                self.assertEqual(self.say(*args, "start")["url"], hosted.PAGES[maker])

    def test_looks_without_pull_requests_do_not_scan_the_remote(self):
        self.replies = [(200, dict(status="running", pull_requests=[])), (200, dict(latestRunId="run-1")),
                        (200, dict(status="RUNNING", git=dict(branches=[])))]
        with patch.object(hosted, "repository", wraps=hosted.repository) as scan:
            self.assertEqual(self.say(*self.DEVIN, "look"), dict(version=1, state="working", pull_request=None))
            self.assertEqual(self.say("grok", "look"), dict(version=1, state="working", pull_request=None))
        self.assertEqual(scan.call_count, 0)

    def test_pull_request_folds_the_repository_once(self):
        class Repository(str):
            calls = 0

            def casefold(self):
                self.calls += 1
                return super().casefold()

        own = Repository("ashlrai/spool")
        items = [dict(pr_url="https://github.com/a/b/pull/1")] * 20 + [dict(pr_url=PULL)]
        with patch.object(hosted, "repository", return_value=own):
            self.assertEqual(hosted.pull_request(items, "pr_url", self.job["remote"]), PULL)
        self.assertEqual(own.calls, 1)

    def test_look_skips_non_dict_pull_request_entries(self):
        wrong = "https://github.com/a/b/pull/1"
        self.replies = [(200, dict(status="exit", pull_requests=[None, "bad", dict(pr_url=wrong), dict(pr_url=PULL)]))]
        self.assertEqual(self.say(*self.DEVIN, "look"), dict(version=1, state="ended", pull_request=PULL))
        self.replies = [(200, dict(latestRunId="run-1")),
                        (200, dict(status="FINISHED", git=dict(branches=[None, "main", dict(prUrl=wrong), dict(prUrl=PULL)])))]
        self.assertEqual(self.say("grok", "look"), dict(version=1, state="ended", pull_request=PULL))

    def test_a_malformed_grok_status_is_not_called_ended(self):
        for bad in (None, 123):
            with self.subTest(bad):
                self.replies = [(200, dict(latestRunId="run-1")), (200, dict(status=bad))]
                self.assertEqual(self.say("grok", "look"), dict(version=1, state="unknown"))

    def test_a_failed_grok_run_has_ended(self):
        self.replies = [(200, dict(latestRunId="run-1")), (200, dict(status="FAILED"))]
        self.assertEqual(self.say("grok", "look"), dict(version=1, state="ended", pull_request=None,
                                                        failed=True, why="The session failed."))

    def test_an_unrecognized_grok_status_is_not_called_ended(self):
        self.replies = [(200, dict(latestRunId="run-1")), (200, dict(status="UNRECOGNIZED"))]
        self.assertEqual(self.say("grok", "look"), dict(version=1, state="unknown"))

    def test_a_malformed_devin_status_is_not_called_working(self):
        for bad in (None, 123):
            with self.subTest(bad):
                self.replies = [(200, dict(status=bad))]
                self.assertEqual(self.say(*self.DEVIN, "look"), dict(version=1, state="unknown"))

    def test_an_unrecognized_devin_status_is_not_called_working(self):
        self.replies = [(200, dict(status="UNRECOGNIZED"))]
        self.assertEqual(self.say(*self.DEVIN, "look"), dict(version=1, state="unknown"))

    def test_look_handles_malformed_optional_fields(self):
        self.replies = [(200, dict(status="running", status_detail=123, pull_requests=456))]
        self.assertEqual(self.say(*self.DEVIN, "look"), dict(version=1, state="working", pull_request=None))
        self.replies = [(200, dict(latestRunId="run-1")),
                        (200, dict(status="FINISHED", git="unexpected"))]
        self.assertEqual(self.say("grok", "look"), dict(version=1, state="ended", pull_request=None))
        self.replies = [(200, dict(latestRunId="run-1")),
                        (200, dict(status="FINISHED", git=dict(branches=123)))]
        self.assertEqual(self.say("grok", "look"), dict(version=1, state="ended", pull_request=None))

    def test_a_malformed_successful_start_remains_unclear(self):
        for maker, options in (("claude", ["claude", "--routine", ROUTINE]),
                               ("devin", self.DEVIN), ("grok", ["grok"])):
            for status, raw in ((200, b"not json"), (201, b"\xff")):
                with self.subTest(maker=maker, status=status):
                    self.replies = [(status, raw)]
                    before = len(self.asked)
                    said = self.say(*options, "start")
                    self.assertEqual(said["state"], "unclear")
                    self.assertIn("returned invalid JSON", said["why"])
                    self.assertIn(hosted.PAGES[maker], said["why"])
                    self.assertEqual(len(self.asked), before + 1)
                    self.assertEqual(self.asked[-1][0], "POST")

    def test_a_malformed_refusal_still_refuses(self):
        self.replies = [(403, b"not json")]
        said = self.say("grok", "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("status 403", said["why"])

    def test_a_malformed_look_or_stop_remains_unconfirmed(self):
        self.replies = [(200, b"not json")] * 3
        self.assertEqual(self.say(*self.DEVIN, "look"), dict(version=1, state="unknown"))
        self.assertEqual(self.say(*self.DEVIN, "stop"), dict(version=1, state="unknown"))

    def test_stop_accepts_a_whitespace_only_reply(self):
        self.replies = [(204, b" \n")]
        self.assertEqual(self.say(*self.DEVIN, "stop"), dict(version=1, state="stopped"))

    def test_non_ok_api_replies_read_no_body(self):
        body = b"x" * (1 << 16)
        for status, state in [(403, "refused"), (409, "unclear"), (502, "unclear"), (302, "unclear")]:
            with self.subTest(status=status):
                self.read.clear()
                self.replies = [(status, body)]
                self.assertEqual(self.say("grok", "start")["state"], state)
                self.assertEqual(sum(self.read), 0)


if __name__ == "__main__":
    unittest.main()
