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
if how != "starts":
    sys.exit(how)
print("Starting", file=sys.stderr)
for kind in ("thread.started", "turn.started"):
    print(json.dumps(dict(type=kind, thread_id="0199-synthetic")), flush=True)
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

    def test_codex_skips_bad_thread_events_when_starting_and_recovering(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            for event in [dict(type="thread.started"),
                          dict(type="thread.started", thread_id=123),
                          dict(type="thread.started", thread_id="../odd"),
                          dict(type="thread.started", thread_id="0199-synthetic")]:
                stdout.write(json.dumps(event).encode() + b"\n")
            stdout.flush()
            return FakeRun()

        with patch.object(hosted.subprocess, "Popen", side_effect=start) as opened:
            self.assertEqual(hosted.codex_start(args, self.job)["id"], "0199-synthetic")
            hosted.codex_thread(path).unlink()
            self.assertEqual(hosted.codex_start(args, self.job)["id"], "0199-synthetic")
            self.assertEqual(opened.call_count, 1)

    def test_codex_retry_does_not_recover_a_thread_from_a_missing_log(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        hosted.codex_write_json(hosted.codex_thread(path), "old-thread")
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=1)

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        with patch.object(hosted.subprocess, "Popen", return_value=FakeRun()) as opened, \
                patch.object(hosted.time, "monotonic", side_effect=[0, 1]):
            with self.assertRaises(TimeoutError):
                hosted.codex_start(args, self.job)
            with self.assertRaises(FileExistsError):
                hosted.codex_start(args, self.job)
        self.assertEqual(opened.call_count, 1)
        self.assertFalse(hosted.codex_thread(path).exists())

    def test_codex_recovery_ignores_an_invalid_cached_thread(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"thread.started","thread_id":"0199-synthetic"}\n')
        hosted.codex_write_json(hosted.codex_thread(path), "../odd")
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        with patch.object(hosted.subprocess, "Popen") as opened:
            self.assertEqual(hosted.codex_start(args, self.job)["id"], "0199-synthetic")
        opened.assert_not_called()
        self.assertEqual(json.loads(hosted.codex_thread(path).read_text()), "0199-synthetic")

    def test_codex_recovery_checks_log_metadata_once(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"thread.started","thread_id":"0199-synthetic"}\n')
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        checked, real = [], Path.lstat

        def counted(target):
            if target == path:
                checked.append(target)
            return real(target)

        with patch.object(Path, "lstat", counted):
            self.assertEqual(hosted.codex_start(args, self.job)["id"], "0199-synthetic")
        self.assertEqual(checked, [path])

    def test_a_second_codex_start_reads_no_log_bytes(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        noise = (b"x" * 1023 + b"\n") * 1024

        class FakeRun:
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

    def test_a_first_look_reads_a_completion_at_the_start_of_a_full_piece(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        ending = b'{"type":"turn.completed"}\n'
        path.write_bytes(ending + b"x" * ((1 << 16) - len(ending)))
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_codex_first_look_ignores_a_partial_log_line(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        suffix = b'{"type":"turn.completed"}\n'
        path.write_bytes(b"x" * (1 << 17) + b" " * ((1 << 16) - len(suffix)) + suffix)
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write(suffix)
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_a_first_look_at_an_ended_long_codex_log_reads_only_its_tail(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        item = json.dumps(dict(type="item.completed", text="x" * 1000)) + "\n"
        path.write_text(item * 1000 + "noise\n" * 100 + '{"type": "turn.completed"}\n')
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
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertTrue(0 < sum(read) <= 1 << 12, sum(read))

    def test_a_look_at_a_grown_codex_log_checks_its_metadata_once(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type": "turn.started"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write(b"still working\n")
        checked, real = [], Path.lstat

        def counted(target):
            if target == path:
                checked.append(target)
            return real(target)

        with patch.object(Path, "lstat", counted):
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        self.assertEqual(checked, [path])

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
        with patch.object(hosted, "codex_read", wraps=hosted.codex_read) as opened:
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertEqual(sum(call.args[:1] == (path,) for call in opened.call_args_list), 1)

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

    def test_a_codex_look_scans_a_piece_without_line_ends_once(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.started"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write(b"x" * 1024)
        scans, real = [], Path.open

        class Counted(bytes):
            def __contains__(self, needle):
                scans.append(len(self))
                return super().__contains__(needle)

        class LineEnds:
            def __init__(self, pattern):
                self.pattern = pattern

            def search(self, data):
                scans.append(len(data))
                return self.pattern.search(data)

        def opened(target, *args, **options):
            file = real(target, *args, **options)
            if target == path and "r" in (args[0] if args else "r"):
                inner = file.read
                file.read = lambda *most: Counted(inner(*most))
            return file

        with patch.object(Path, "open", opened), \
                patch.object(hosted, "LINE_ENDS", LineEnds(hosted.LINE_ENDS)), \
                patch.object(hosted, "RARE_ENDS", LineEnds(hosted.RARE_ENDS)):
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        self.assertEqual(scans, [1024])

    def test_codex_look_keeps_the_start_of_a_long_growing_completion_line(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.completed","text":"')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write(b"x" * (1 << 17))
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write(b'"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_a_codex_look_holds_one_piece_of_a_log_that_grew_a_lot(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.started"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write((b"x" * 1022 + b"\n") * 4096 + b'{"type":"turn.completed"}\n')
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
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertLessEqual(max(read), 1 << 16)

    def test_a_later_look_at_an_ended_codex_log_that_grew_a_lot_reads_only_its_tail(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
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

        # An end that is not in the tail is still found, piece by piece.
        for more, most in ((b"", 1 << 12), (b"y\n" * (1 << 16), 5 << 20)):
            with self.subTest(most=most):
                path.write_bytes(b'{"type":"turn.started"}\n')
                self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
                with path.open("ab") as log:
                    log.write((b"x" * 1022 + b"\n") * 4096 + b'{"type":"turn.completed"}\n' + more)
                read.clear()
                with patch.object(Path, "open", opened):
                    self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
                self.assertTrue(0 < sum(read) <= most, sum(read))
                self.assertLessEqual(max(read), 1 << 16)

    def test_a_later_look_finds_an_end_shortly_before_the_tail_without_reading_the_whole_log(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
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

        for ending in (b'{"type":"turn.failed","error":"' + b"y" * 8192 + b'"}\n',
                       b'{"type":"turn.completed"}\n' + b"y\n" * 4096):
            with self.subTest(ending=ending[:24]):
                path.write_bytes(b'{"type":"turn.started"}\n')
                self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
                with path.open("ab") as log:
                    log.write((b"x" * 1022 + b"\n") * 4096 + ending)
                read.clear()
                with patch.object(Path, "open", opened):
                    self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
                self.assertTrue(0 < sum(read) <= (1 << 16) + (1 << 12), sum(read))
                self.assertLessEqual(max(read), 1 << 16)

    def test_a_first_look_finds_a_completion_before_a_long_tail(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.completed"}\n' + b"x" * (1 << 17))
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_a_first_look_leaves_what_the_log_gains_meanwhile_for_the_next(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.started"}\n' * 4000)
        read, real = [], hosted.codex_read

        def grown(*args):
            file = real(*args)
            with path.open("ab") as log:
                log.write((b"x" * 1023 + b"\n") * 256)
            inner = file.read

            def counted(*most):
                data = inner(*most)
                read.append(len(data))
                return data

            file.read = counted
            return file

        with patch.object(hosted, "codex_read", grown):
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        self.assertLessEqual(sum(read), 1 << 16)

    def test_a_later_look_leaves_new_output_for_the_next_check(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.started"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write(b"still working\n")
        real = hosted.codex_read

        def grown(target, checked=None):
            file = real(target, checked)
            if target == path:
                with path.open("ab") as log:
                    log.write(b'{"type":"turn.completed"}\n')
            return file

        with patch.object(hosted, "codex_read", grown):
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_a_look_reads_a_line_cut_between_two_pieces_once(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.started"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        line = b"x" * 40000 + b"\n"
        with path.open("ab") as log:
            log.write(line * 16)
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
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        # The tail is tried first, and then every piece is read.
        self.assertEqual(sum(read), len(line) * 16 + (1 << 12))
        # An end that is cut between two pieces is still found.
        with path.open("ab") as log:
            log.write(line + b'{"type":"turn.completed","text":"' + b"y" * 40000 + b'"}\n' + line * 2)
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_a_look_opens_a_log_that_grew_a_lot_once(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.started"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write((b"x" * 1022 + b"\n") * 256 + b'{"type":"turn.completed"}\n')
        with patch.object(hosted, "codex_read", wraps=hosted.codex_read) as opened:
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertEqual(sum(call.args[0] == path for call in opened.call_args_list), 1)

    def test_a_look_checks_a_log_that_grew_a_lot_once(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.started"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write((b"x" * 1022 + b"\n") * 256 + b'{"type":"turn.completed"}\n')
        checked, real = [], Path.lstat

        def counted(target):
            if target in (path.parent, path):
                checked.append(target)
            return real(target)

        with patch.object(Path, "lstat", counted):
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertEqual(checked, [path.parent, path])

    def test_codex_look_does_not_split_lines_that_cannot_end_a_turn(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        noise = b'{"type":"item.completed"}\n' * 400
        path.write_bytes(noise)
        splits, real = [], Path.open

        class Counted(bytes):
            def splitlines(self, *args):
                lines = super().splitlines(*args)
                splits.append(sum(len(line) for line in lines))
                return lines

        def opened(target, *args, **options):
            file = real(target, *args, **options)
            if target == path and "r" in (args[0] if args else "r"):
                inner = file.read
                file.read = lambda *most: Counted(inner(*most))
            return file

        with patch.object(Path, "open", opened):
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        self.assertEqual(sum(splits), 0)

    def test_codex_look_splits_fresh_log_bytes_once(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.completed"}\n')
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

    def test_codex_look_ignores_a_completion_with_invalid_utf_8(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.completed","text":"\xff"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write(b'{"type":"turn.completed"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_codex_look_recognizes_an_escaped_event_name(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.\\u0063ompleted"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_codex_look_waits_for_a_completion_line_to_end(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.started"}\n{"type":"turn.completed"}')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write(b"\n")
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_codex_look_recognizes_a_rare_line_end(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.completed"}\v')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_codex_look_does_not_split_lines_for_byte_85_inside_a_character(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        noise = json.dumps(dict(type="item.completed", text="\u2705"), ensure_ascii=False).encode() + b"\n"
        path.write_bytes(noise * 400)
        with patch.object(hosted, "codex_events", wraps=hosted.codex_events) as events:
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        events.assert_not_called()
        with path.open("ab") as log:
            log.write('{"type":"turn.completed","text":"\u2705'.encode())
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write(b'"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_codex_look_ignores_a_completion_split_by_a_unicode_line_end(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        event = json.dumps(dict(type="turn.completed", text="before\u2028after"), ensure_ascii=False)
        path.write_bytes(event.encode() + b"\n")
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))

    def test_codex_look_does_not_split_a_log_line_at_a_unicode_line_end(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        line = 'noise "type":"turn.completed"\u2028{"type":"turn.completed"}\n'
        path.write_bytes(line.encode())
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))

    def test_codex_refuses_a_task_that_cannot_be_written_as_utf_8(self):
        path = hosted.codex_log(self.job)
        self.job["task"] = "Repair it. " + chr(0xD800)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        with patch.object(hosted.subprocess, "Popen") as opened, self.assertRaises(hosted.Refused) as raised:
            hosted.codex_start(args, self.job)
        self.assertIn("cannot be written as UTF-8", str(raised.exception))
        opened.assert_not_called()
        self.assertFalse(path.exists())

    def test_codex_says_what_is_missing_and_can_be_asked_again(self):
        for how, why in [("Not logged in. Run `codex login`.", "codex login"), ("no such environment", "published")]:
            said = self.say(how, "codex", "--environment", ENVIRONMENT, "start")
            self.assertEqual(said["state"], "refused")
            self.assertIn(why, said["why"])
        self.job["remote"] = "https://example.invalid/project.git"
        self.assertEqual(self.say("starts", "codex", "--environment", ENVIRONMENT, "start")["state"], "refused")
        self.assertEqual(len(self.called()), 2)

    def test_a_codex_start_keeps_its_deadline_when_codex_does_not_read_the_task(self):
        (self.root / "codex").write_text(f"#!{sys.executable} -IS\nimport time\ntime.sleep(10)\n")
        self.job["task"] = "x" * (1 << 20)
        said = self.say("deaf", "codex", "--environment", ENVIRONMENT, "--seconds", "1", "start")
        self.assertEqual(said["state"], "unclear")
        self.assertIn("did not say within 1 seconds", said["why"])

    def test_a_refused_codex_start_says_what_codex_said(self):
        said = self.say("The model `gpt-99` does not exist.", "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("It said: The model `gpt-99` does not exist.", said["why"])

    def test_codex_start_ignores_session_events_written_to_stderr(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: 1)

        def start(argv, stdout, stderr, **options):
            stderr.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
            stderr.write(b"The model does not exist.\n")
            stderr.flush()
            return FakeRun()

        with patch.object(hosted.subprocess, "Popen", start), \
                self.assertRaises(hosted.Refused) as raised:
            hosted.codex_start(args, self.job)
        self.assertIn("It said: The model does not exist.", str(raised.exception))
        self.assertFalse(hosted.codex_thread(path).exists())

    def test_a_refused_codex_start_reads_long_stderr_in_chunks(self):
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        read = []
        body = (b"x" * 1000 + b"\n") * 1000 + b"The model does not exist.\n"

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: 1)

        def start(argv, stdout, stderr, **options):
            stderr.write(body)
            stderr.flush()
            inner = stderr.read

            def counted(*most):
                data = inner(*most)
                read.append(len(data))
                return data

            stderr.read = counted
            return FakeRun()

        with patch.object(hosted.subprocess, "Popen", start), \
                self.assertRaises(hosted.Refused) as raised:
            hosted.codex_start(args, self.job)
        self.assertIn("It said: The model does not exist.", str(raised.exception))
        self.assertEqual(sum(read), len(body))
        self.assertLessEqual(max(read), 1 << 16)

    def test_a_refused_codex_start_does_not_repeat_secrets(self):
        self.env.update(OPENAI_API_KEY=KEY, CODEX_API_KEY="other-" + "key-4567")
        how = f"Keys {KEY} {self.env['CODEX_API_KEY']} failed at http://keeper:hunter2@proxy.example:8080"
        said = self.say(how, "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        for secret in (KEY, self.env["CODEX_API_KEY"], "hunter2"):
            self.assertNotIn(secret, said["why"])
        self.assertIn("proxy.example:8080", said["why"])

    def test_a_refused_codex_start_hides_a_proxy_password_without_a_scheme(self):
        self.env["HTTPS_PROXY"] = "keeper:hunter2@proxy.example:8080"
        how = f"Cannot connect to proxy {self.env['HTTPS_PROXY']}"
        said = self.say(how, "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("It said: Cannot connect to proxy [hidden]@proxy.example:8080.", said["why"])

    def test_a_refused_codex_start_keeps_what_comes_before_a_proxy_password(self):
        self.env["HTTPS_PROXY"] = "keeper:hunter2@proxy.example:8080"
        how = f"Cannot connect with proxy={self.env['HTTPS_PROXY']}"
        said = self.say(how, "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("It said: Cannot connect with proxy=[hidden]@proxy.example:8080.", said["why"])
        self.assertNotIn("hunter2", said["why"])

    def test_a_refused_codex_start_hides_proxy_passwords_after_empty_or_equals_ending_user_names(self):
        for user in ("", "dXNlcg=="):
            for prefix in ("", "proxy="):
                with self.subTest(user=user, prefix=prefix):
                    self.env["HTTPS_PROXY"] = f"{user}:hunter2@proxy.example:8080"
                    how = f"Cannot connect with {prefix}{self.env['HTTPS_PROXY']}"
                    said = self.say(how, "codex", "--environment", ENVIRONMENT, "start")
                    self.assertEqual(said["state"], "refused")
                    self.assertNotIn("hunter2", said["why"])
                    self.assertIn("[hidden]@proxy.example:8080.", said["why"])

    def test_a_refused_codex_start_hides_all_of_a_key_that_begins_with_the_other(self):
        self.env.update(OPENAI_API_KEY=KEY, CODEX_API_KEY=KEY + "-tail")
        said = self.say(f"Key {KEY}-tail failed", "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("It said: Key [hidden] failed.", said["why"])

    def test_a_refused_codex_start_hides_a_key_that_was_set_with_space_around_it(self):
        for name in ("OPENAI_API_KEY", "CODEX_API_KEY"):
            for padded in (KEY + "\n", f" {KEY} "):
                with self.subTest(name=name, padded=padded), patch.dict(self.env, {name: padded}):
                    said = self.say(f"Key {KEY} failed", "codex", "--environment", ENVIRONMENT, "start")
                    self.assertEqual(said["state"], "refused")
                    self.assertNotIn(KEY, said["why"])
                    self.assertIn("[hidden]", said["why"])

    def test_a_refused_codex_start_hides_keys_after_removing_invisible_characters(self):
        for name in ("OPENAI_API_KEY", "CODEX_API_KEY"):
            key = KEY[:10] + chr(0x200B) + KEY[10:]
            with self.subTest(name=name), patch.dict(self.env, {name: key}):
                said = self.say(f"Key {key} failed", "codex", "--environment", ENVIRONMENT, "start")
                self.assertEqual(said["state"], "refused")
                self.assertNotIn(KEY, said["why"])
                self.assertIn("It said: Key [hidden] failed.", said["why"])

    def test_a_refused_codex_start_does_not_pass_on_terminal_controls(self):
        said = self.say("\x1b[2KThe model does not exist.", "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertTrue(said["why"].isprintable())
        self.assertIn("The model does not exist.", said["why"])

    def test_a_refused_codex_start_says_the_reason_before_a_final_color_reset(self):
        said = self.say("\x1b[31mThe model does not exist.\n\x1b[0m", "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("It said: The model does not exist.", said["why"])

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
        said = self.say("starts", *codex, "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("not found on PATH", said["why"])
        self.assertIn("Install it", said["why"])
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

    def test_codex_start_searches_only_lines_that_can_start_a_thread(self):
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        noise = (json.dumps(dict(type="item.completed", text="x")) + "\n").encode() * 64

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write(noise)
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
            stdout.flush()
            return FakeRun()

        searches, real = [], hosted.THREAD_STARTS

        class Counted:
            def search(self, data):
                searches.append(len(data))
                return real.search(data)

        with patch.object(hosted.subprocess, "Popen", start), \
                patch.object(hosted, "THREAD_STARTS", Counted()):
            self.assertEqual(hosted.codex_start(args, self.job)["id"], "0199-synthetic")
        self.assertEqual(len(searches), 1)

    def test_codex_start_looks_for_a_thread_once_in_each_unrelated_line(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        noise = b'{"type": "item.completed"}\n'
        scans, real = [], hosted.codex_lines

        class Line(bytes):
            def __contains__(self, needle):
                if needle == b"thread.started":
                    scans.append(bytes(self))
                return super().__contains__(needle)

        def counted(pending, chunk):
            lines, pending = real(pending, chunk)
            return [Line(line) for line in lines], pending

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write(noise * 64)
            stdout.flush()
            return FakeRun()

        def wait(_):
            with path.open("ab") as log:
                log.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')

        with patch.object(hosted.subprocess, "Popen", start), patch.object(hosted.time, "sleep", wait), \
                patch.object(hosted, "codex_lines", counted):
            self.assertEqual(hosted.codex_start(args, self.job)["id"], "0199-synthetic")
        self.assertEqual(scans.count(noise), 64)

    def test_codex_start_copies_no_log_bytes_without_a_rare_line_end(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        translated, real = [], Path.open

        class Counted(bytes):
            def translate(self, table):
                translated.append(len(self))
                return super().translate(table)

        def opened(target, *open_args, **options):
            file = real(target, *open_args, **options)
            if target == path and "r" in (open_args[0] if open_args else "r"):
                inner = file.read
                file.read = lambda *most: Counted(inner(*most))
            return file

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write((b"x" * 4095 + b"\n") * 16)
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
            stdout.flush()
            return FakeRun()

        with patch.object(hosted.subprocess, "Popen", start), patch.object(Path, "open", opened):
            said = hosted.codex_start(args, self.job)
        self.assertEqual(said["id"], "0199-synthetic")
        self.assertEqual(translated, [])

    def test_codex_start_recognizes_a_rare_line_end_without_more_output(self):
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=1)
        now = [0.0]

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\v')
            stdout.flush()
            return FakeRun()

        def wait(seconds):
            now[0] += seconds

        with patch.object(hosted.subprocess, "Popen", start), patch.object(hosted.time, "sleep", wait), \
                patch.object(hosted.time, "monotonic", side_effect=lambda: now[0]):
            said = hosted.codex_start(args, self.job)
        self.assertEqual(said["id"], "0199-synthetic")

    def test_codex_start_does_not_end_a_line_inside_a_utf_8_character(self):
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=1)
        prefix = (b'{"type":"thread.started","thread_id":"0199-synthetic","text":"'
                  + chr(0xC5).encode())
        noise = b"x" * ((1 << 16) - len(prefix) - 1) + b"\n"
        now = [0.0]

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write(noise + prefix + b'"}\n')
            stdout.flush()
            return FakeRun()

        def wait(seconds):
            now[0] += seconds

        with patch.object(hosted.subprocess, "Popen", start), patch.object(hosted.time, "sleep", wait), \
                patch.object(hosted.time, "monotonic", side_effect=lambda: now[0]):
            said = hosted.codex_start(args, self.job)
        self.assertEqual(said["id"], "0199-synthetic")

    def test_codex_reads_an_event_before_a_rare_line_end_and_an_unfinished_line(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=1)
        now = [0.0]

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\vmore')
            stdout.flush()
            return FakeRun()

        def wait(seconds):
            now[0] += seconds

        with patch.object(hosted.subprocess, "Popen", start), patch.object(hosted.time, "sleep", wait), \
                patch.object(hosted.time, "monotonic", side_effect=lambda: now[0]):
            said = hosted.codex_start(args, self.job)
        self.assertEqual(said["id"], "0199-synthetic")
        path.write_bytes(b'{"type":"turn.completed"}\vmore')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

    def test_codex_start_scans_a_long_unfinished_line_once(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        first = b"x" * ((1 << 16) - 1) + b"\n"
        noise = b"x" * (4 << 20)
        ending = b'\n{"type": "thread.started", "thread_id": "0199-synthetic"}\n'
        split, buffers, real = [], [], Path.open

        class Counted(bytes):
            def splitlines(self, *open_args):
                split.append(len(self))
                return [Counted(line) for line in super().splitlines(*open_args)]

            def __add__(self, other):
                return Counted(bytes(self) + bytes(other))

            def __radd__(self, other):
                return Counted(bytes(other) + bytes(self))

        class Buffer(bytearray):
            def __init__(self):
                buffers.append(self)

            def splitlines(self, *open_args):
                split.append(len(self))
                return super().splitlines(*open_args)

        def opened(target, *open_args, **options):
            file = real(target, *open_args, **options)
            if target == path and "r" in (open_args[0] if open_args else "r"):
                inner = file.read
                file.read = lambda *most: Counted(inner(*most))
            return file

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write(first + noise)
            stdout.flush()
            return FakeRun()

        def wait(_):
            with real(path, "ab") as log:
                log.write(ending)

        with patch.object(hosted.subprocess, "Popen", start), patch.object(hosted.time, "sleep", wait), \
                patch.object(Path, "open", opened), patch.object(hosted, "bytearray", Buffer, create=True):
            said = hosted.codex_start(args, self.job)
        self.assertEqual(said["id"], "0199-synthetic")
        self.assertIn(len(noise) + len(ending), [len(buffer) for buffer in buffers])
        self.assertTrue(0 < sum(split) < len(noise) + (2 << 16), sum(split))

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

    def test_codex_thread_note_does_not_follow_a_symlink(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        other = self.root / "other-job"
        other.write_text("keep this")
        hosted.codex_thread(path).symlink_to(other)
        self.assertEqual(hosted.codex_note_thread(path, {"thread_id": "thread-1"}), "thread-1")
        self.assertEqual(other.read_text(), "keep this")
        self.assertEqual(json.loads(hosted.codex_thread(path).read_text()), "thread-1")

    def test_codex_mark_does_not_follow_a_symlink(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_text('{"type": "turn.completed"}\n')
        other = self.root / "other-job"
        other.write_text("keep this")
        hosted.codex_mark(path).symlink_to(other)
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertEqual(other.read_text(), "keep this")
        self.assertTrue(json.loads(hosted.codex_mark(path).read_text())["end"])

    def test_codex_write_json_keeps_the_last_good_note_after_a_failed_write(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        mark = hosted.codex_mark(path)
        hosted.codex_write_json(mark, dict(at=1, end=False, seen=1))
        before = mark.read_text()
        real = Path.open

        class Partial:
            def __init__(self, file):
                self.file = file

            def __enter__(self):
                return self

            def __exit__(self, *args):
                self.file.close()

            def write(self, data):
                self.file.write(data[:5])
                raise OSError(28, "No space left on device")

        def opened(target, *args, **options):
            file = real(target, *args, **options)
            if target.parent == mark.parent and target.name.startswith(mark.name):
                return Partial(file)
            return file

        with patch.object(Path, "open", opened):
            hosted.codex_write_json(mark, dict(at=2, end=True, seen=2))
        self.assertEqual(mark.read_text(), before)
        self.assertEqual([item.name for item in mark.parent.iterdir()], [mark.name])

    def test_codex_write_json_leaves_an_existing_temporary_file_alone(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        mark = hosted.codex_mark(path)
        hosted.codex_write_json(mark, dict(at=1))
        name = hosted.uuid.uuid4()
        temp = mark.with_name(f"{mark.name}.{name.hex}.tmp")
        temp.write_text("another write")
        with patch.object(hosted.uuid, "uuid4", return_value=name):
            hosted.codex_write_json(mark, dict(at=2))
        self.assertEqual(temp.read_text(), "another write")
        self.assertEqual(json.loads(mark.read_text()), dict(at=1))

    def test_codex_write_json_removes_nothing_after_a_good_write(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        mark = hosted.codex_mark(path)
        with patch.object(Path, "unlink", autospec=True) as removed:
            for at in range(16):
                hosted.codex_write_json(mark, dict(at=at))
        self.assertEqual(removed.call_count, 0)
        self.assertEqual(json.loads(mark.read_text()), dict(at=15))

    def test_a_second_codex_start_does_not_read_a_symlinked_log(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        other = self.root / "other-job"
        other.write_text('{"type": "thread.started", "thread_id": "thread-1"}\n')
        path.symlink_to(other)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        with self.assertRaises(OSError):
            hosted.codex_start(args, self.job)

    def test_codex_retry_checks_its_log_before_using_a_cached_thread(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        other = self.root / "other-job"
        other.write_text("keep this")
        hosted.codex_write_json(hosted.codex_thread(path), "thread-1")
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        with patch.object(hosted.subprocess, "Popen") as opened:
            path.symlink_to(other)
            with self.assertRaisesRegex(OSError, "symbolic link"):
                hosted.codex_start(args, self.job)
            path.unlink()
            path.mkdir()
            with self.assertRaisesRegex(OSError, "not a regular file"):
                hosted.codex_start(args, self.job)
        opened.assert_not_called()
        self.assertEqual(other.read_text(), "keep this")

    def test_codex_does_not_read_a_hard_linked_log(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        other = self.root / "other-job"
        content = ('{"type":"thread.started","thread_id":"other-thread"}\n'
                   '{"type":"turn.completed"}\n')
        other.write_text(content)
        os.link(other, path)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        with patch.object(hosted, "codex_read", wraps=hosted.codex_read) as opened:
            with self.assertRaisesRegex(OSError, "hard link"):
                hosted.codex_start(args, self.job)
            with self.assertRaisesRegex(OSError, "hard link"):
                hosted.codex_look(None, self.job)
        self.assertFalse(any(call.args[0] == path for call in opened.call_args_list))
        self.assertEqual(other.read_text(), content)

    def test_codex_look_does_not_follow_a_symlinked_log(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        other = self.root / "other-job"
        other.write_text('{"type": "turn.started"}\n')
        path.write_text('{"type": "turn.started"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        path.unlink()
        path.symlink_to(other)
        with self.assertRaisesRegex(OSError, "symbolic link"):
            hosted.codex_look(None, self.job)

    def test_codex_rejects_a_symlinked_log_folder(self):
        path = hosted.codex_log(self.job)
        other = self.root / "other-folder"
        other.mkdir()
        path.parent.symlink_to(other, target_is_directory=True)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
            stdout.flush()
            return FakeRun()

        with patch.object(hosted.subprocess, "Popen", side_effect=start) as opened, \
                self.assertRaisesRegex(hosted.Refused, "log folder is a symbolic link"):
            hosted.codex_start(args, self.job)
        opened.assert_not_called()
        self.assertFalse((other / path.name).exists())
        with self.assertRaisesRegex(OSError, "log folder is a symbolic link"):
            hosted.codex_look(None, self.job)

    def test_codex_look_rejects_a_symlinked_folder_before_reading_an_ended_mark(self):
        path = hosted.codex_log(self.job)
        other = self.root / "other-folder"
        other.mkdir()
        hosted.codex_mark(other / path.name).write_text(json.dumps(dict(at=0, end=True, seen=0)))
        path.parent.symlink_to(other, target_is_directory=True)
        with patch.object(hosted, "codex_read", wraps=hosted.codex_read) as opened:
            with self.assertRaisesRegex(OSError, "log folder is a symbolic link"):
                hosted.codex_look(None, self.job)
        opened.assert_not_called()

    def test_codex_read_checks_file_metadata_once(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_text("this job")
        real = Path.lstat
        checked = []

        def counted(target):
            checked.append(target)
            return real(target)

        with patch.object(Path, "lstat", counted):
            self.assertEqual(hosted.codex_read_text(path), "this job")
        self.assertEqual(checked, [path])
        link = path.with_name("linked.jsonl")
        link.symlink_to(path)
        checked.clear()
        with patch.object(Path, "lstat", counted), \
                self.assertRaisesRegex(OSError, "symbolic link"):
            hosted.codex_read_text(link)
        self.assertEqual(checked, [link])

    def test_codex_read_rejects_a_pipe_before_open(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        os.mkfifo(path)
        with patch.object(Path, "open", side_effect=AssertionError("opened a pipe")) as opened:
            with self.assertRaisesRegex(OSError, "not a regular file"):
                hosted.codex_read_text(path)
        opened.assert_not_called()

    def test_codex_read_rejects_a_hard_link_added_before_open(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_text("this job")
        other = self.root / "other-job"
        real, files = Path.open, []

        def linked(target, *args, **options):
            os.link(target, other)
            file = real(target, *args, **options)
            files.append(file)
            return file

        with patch.object(Path, "open", linked), self.assertRaises(OSError):
            hosted.codex_read_text(path)
        self.assertTrue(files[0].closed)
        self.assertEqual(other.read_text(), "this job")

    def test_codex_read_rejects_a_log_swapped_before_open(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_text("this job")
        other = self.root / "other-job"
        other.write_text("keep this private")
        real, files = Path.open, []

        def swapped(target, *args, **options):
            target.unlink()
            target.symlink_to(other)
            file = real(target, *args, **options)
            files.append(file)
            return file

        with patch.object(Path, "open", swapped), self.assertRaises(OSError):
            hosted.codex_read_text(path)
        self.assertTrue(files[0].closed)
        self.assertEqual(other.read_text(), "keep this private")

    def test_codex_start_does_not_read_a_log_swapped_after_it_was_created(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
            stdout.flush()
            path.unlink()
            path.write_bytes(b'{"type": "thread.started", "thread_id": "other-thread"}\n')
            return FakeRun()

        with patch.object(hosted.subprocess, "Popen", start), \
                self.assertRaises(OSError):
            hosted.codex_start(args, self.job)

    def test_codex_rejects_a_job_id_that_escapes_its_folder(self):
        (self.root / "cloud").mkdir()
        (self.root / "outside.jsonl").write_text('{"type": "turn.completed"}\n')
        self.job["job"] = "../outside"
        said = self.say("starts", "codex", "--environment", ENVIRONMENT, "look")
        self.assertEqual(said["state"], "unknown")
        self.assertIn("not a safe file name", said["why"])
        self.job["job"] = "../new"
        said = self.say("starts", "codex", "--environment", ENVIRONMENT, "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("not a safe file name", said["why"])
        self.assertFalse((self.root / "new.jsonl").exists())
        self.assertEqual(self.called(), [])

    def test_codex_rejects_a_job_id_that_can_share_another_jobs_log(self):
        self.job["job"] = "Offer-Main-Tree-12"
        for action, state in (("start", "refused"), ("look", "unknown")):
            with self.subTest(action=action):
                said = self.say("starts", "codex", "--environment", ENVIRONMENT, action)
                self.assertEqual(said["state"], state)
                self.assertIn("not a safe file name", said["why"])
        self.assertFalse((self.root / "cloud" / "offer-main-tree-12.jsonl").exists())
        self.assertEqual(self.called(), [])

    def test_a_codex_look_names_a_missing_log_field(self):
        del self.job["folder"]
        said = self.say("starts", "codex", "--environment", ENVIRONMENT, "look")
        self.assertEqual(said["state"], "unknown")
        self.assertIn("text field folder", said["why"])
        self.assertEqual(self.called(), [])

    def test_codex_refuses_when_its_log_folder_cannot_be_created(self):
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        with patch.object(Path, "mkdir", side_effect=PermissionError(13, "Permission denied")), \
                patch.object(hosted.subprocess, "Popen") as opened, \
                self.assertRaises(hosted.Refused) as raised:
            hosted.codex_start(args, self.job)
        self.assertIn("log folder could not be created", str(raised.exception))
        self.assertIn("Permission denied", str(raised.exception))
        opened.assert_not_called()

    def test_codex_refuses_when_its_job_log_cannot_be_created(self):
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        hosted.codex_log(self.job).parent.mkdir()
        with patch.object(Path, "open", side_effect=PermissionError(13, "Permission denied")), \
                patch.object(hosted.subprocess, "Popen") as opened, \
                self.assertRaises(hosted.Refused) as raised:
            hosted.codex_start(args, self.job)
        self.assertIn("job log could not be created: Permission denied", str(raised.exception))
        self.assertIn("Check that Spool can write to the log folder", str(raised.exception))
        opened.assert_not_called()

    def test_codex_refuses_and_cleans_up_when_cli_cannot_start(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        with patch.object(hosted.subprocess, "Popen", side_effect=PermissionError(13, "Permission denied")), \
                self.assertRaises(hosted.Refused) as raised:
            hosted.codex_start(args, self.job)
        self.assertIn("Permission denied", str(raised.exception))
        self.assertFalse(path.exists())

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
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            environments.append(dict(options.get("env", os.environ)))
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
            return FakeRun()

        keys = dict.fromkeys([hosted.CLAUDE_KEY, hosted.DEVIN_KEY, hosted.GROK_KEY,
                              "OTHER_JOB_SECRET", "LC_OTHER_JOB_SECRET"], KEY)
        with patch.dict(os.environ, keys), patch.object(hosted.subprocess, "Popen", start):
            said = hosted.codex_start(args, self.job)
        self.assertEqual(said["id"], "0199-synthetic")
        [environment] = environments
        for name in keys:
            self.assertNotIn(name, environment)

    def test_codex_start_passes_on_every_proxy_setting(self):
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        environments = []

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def start(argv, stdout, **options):
            environments.append(options["env"])
            stdout.write(b'{"type": "thread.started", "thread_id": "0199-synthetic"}\n')
            return FakeRun()

        proxies = dict.fromkeys(["https_proxy", "http_proxy", "no_proxy", "ALL_PROXY", "all_proxy"],
                                "proxy.example:8080")
        with patch.dict(os.environ, proxies), patch.object(hosted.subprocess, "Popen", start):
            hosted.codex_start(args, self.job)
        [environment] = environments
        for name, value in proxies.items():
            self.assertEqual(environment.get(name), value, name)

    def test_codex_look_explains_a_missing_log(self):
        for folder_exists in (False, True):
            with self.subTest(folder_exists=folder_exists):
                if folder_exists:
                    hosted.codex_log(self.job).parent.mkdir()
                said = self.say("starts", "codex", "--environment", ENVIRONMENT, "look")
                self.assertEqual(said["state"], "unknown")
                self.assertIn("The Codex job log is missing", said["why"])
                self.assertIn("Session completion cannot be confirmed", said["why"])
                self.assertIn(f"Open {hosted.PAGES['codex']} to check the session", said["why"])
        self.assertEqual(self.called(), [])

    def test_codex_look_rejects_an_ended_mark_without_its_log(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_text('{"type": "turn.completed"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        path.unlink()
        with self.assertRaisesRegex(hosted.InvalidReply, "job log is missing"):
            hosted.codex_look(None, self.job)

    def test_codex_look_rechecks_completion_after_log_replacement(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        for event in (b'{"type":"turn.started"}\n', b'{"type":"turn.completed"}\n'):
            with self.subTest(event=event):
                path.write_bytes(event)
                expected = "ended" if b"completed" in event else "working"
                self.assertEqual(hosted.codex_look(None, self.job), dict(state=expected))
                other = path.with_name("replacement.jsonl")
                other.write_bytes(b"x" * len(event))
                other.replace(path)
                self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))

    def test_codex_look_rechecks_completion_after_log_truncation(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.completed"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        path.write_bytes(b"")
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="working"))
        with path.open("ab") as log:
            log.write(b'{"type":"turn.completed"}\n')
        self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))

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

    def test_a_repeated_codex_start_before_confirmation_says_what_happened(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        path.write_bytes(b'{"type":"turn.started"}\n')
        args = hosted.argparse.Namespace(maker="codex", action="start", probe=False, environment=ENVIRONMENT,
                                         seconds=10, routine=None, organization=None, most_acus=None, model=None)
        with patch.object(hosted.shutil, "which", return_value=str(self.root / "codex")), \
                patch.object(sys, "stdin", io.StringIO(json.dumps(self.job))):
            said = hosted.answer(args)
        self.assertEqual(said["state"], "unclear")
        self.assertIn("already exists", said["why"])
        self.assertIn("no new session was started", said["why"])
        self.assertIn("may still be running", said["why"])
        self.assertIn(hosted.PAGES["codex"], said["why"])

    def test_a_repeated_codex_start_says_why_its_log_cannot_be_used(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        other = self.root / "other-job"
        other.write_text("keep this")
        path.symlink_to(other)
        args = hosted.argparse.Namespace(maker="codex", action="start", probe=False, environment=ENVIRONMENT,
                                         seconds=10, routine=None, organization=None, most_acus=None, model=None)
        with patch.object(hosted.shutil, "which", return_value=str(self.root / "codex")), \
                patch.object(hosted.subprocess, "Popen") as opened, \
                patch.object(sys, "stdin", io.StringIO(json.dumps(self.job))):
            said = hosted.answer(args)
        opened.assert_not_called()
        self.assertEqual(said["state"], "unclear")
        self.assertIn("The file is a symbolic link. ", said["why"])
        self.assertIn(hosted.PAGES["codex"], said["why"])

    def test_a_codex_session_without_a_usable_identity_is_not_refused_or_repeated(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(maker="codex", action="start", probe=False, environment=ENVIRONMENT,
                                         seconds=10, routine=None, organization=None, most_acus=None, model=None)

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: 1)

        def start(argv, stdout, **options):
            stdout.write(b'{"type": "thread.started", "thread_id": "../odd"}\n')
            stdout.flush()
            return FakeRun()

        said = []
        with patch.object(hosted.subprocess, "Popen", side_effect=start) as opened, \
                patch.object(hosted.shutil, "which", return_value=str(self.root / "codex")):
            for _ in range(2):
                with patch.object(sys, "stdin", io.StringIO(json.dumps(self.job))):
                    said.append(hosted.answer(args))
        self.assertEqual([each["state"] for each in said], ["unclear", "unclear"])
        self.assertIn("no usable session identity", said[0]["why"])
        self.assertIn(hosted.PAGES["codex"], said[0]["why"])
        self.assertTrue(path.exists())
        self.assertEqual(opened.call_count, 1)

    def test_a_codex_start_ended_by_a_signal_is_not_refused_or_repeated(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(maker="codex", action="start", probe=False, environment=ENVIRONMENT,
                                         seconds=10, routine=None, organization=None, most_acus=None, model=None)

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: -9)

        said = []
        with patch.object(hosted.subprocess, "Popen", return_value=FakeRun()) as opened, \
                patch.object(hosted.shutil, "which", return_value=str(self.root / "codex")):
            for _ in range(2):
                with patch.object(sys, "stdin", io.StringIO(json.dumps(self.job))):
                    said.append(hosted.answer(args))
        self.assertEqual([each["state"] for each in said], ["unclear", "unclear"])
        self.assertIn(hosted.PAGES["codex"], said[0]["why"])
        self.assertTrue(path.exists())
        self.assertEqual(opened.call_count, 1)

    def test_a_codex_start_that_ends_well_without_a_session_event_is_not_refused_or_repeated(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(maker="codex", action="start", probe=False, environment=ENVIRONMENT,
                                         seconds=10, routine=None, organization=None, most_acus=None, model=None)

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: 0)

        def start(argv, stdout, **options):
            stdout.write(b'{"type": "turn.completed"}\n')
            stdout.flush()
            return FakeRun()

        said = []
        with patch.object(hosted.subprocess, "Popen", side_effect=start) as opened, \
                patch.object(hosted.shutil, "which", return_value=str(self.root / "codex")):
            for _ in range(2):
                with patch.object(sys, "stdin", io.StringIO(json.dumps(self.job))):
                    said.append(hosted.answer(args))
        self.assertEqual([each["state"] for each in said], ["unclear", "unclear"])
        self.assertIn("no usable session identity", said[0]["why"])
        self.assertIn(hosted.PAGES["codex"], said[0]["why"])
        self.assertTrue(path.exists())
        self.assertEqual(opened.call_count, 1)

    def test_a_codex_start_timeout_says_what_to_do_next(self):
        args = hosted.argparse.Namespace(maker="codex", action="start", probe=False, environment=ENVIRONMENT,
                                         seconds=10, routine=None, organization=None, most_acus=None, model=None)
        now = [0.0]

        class FakeRun:
            stdin = io.BytesIO()
            poll = staticmethod(lambda: None)

        def wait(_):
            now[0] = 11.0

        with patch.object(hosted.subprocess, "Popen", return_value=FakeRun()), \
                patch.object(hosted.shutil, "which", return_value=str(self.root / "codex")), \
                patch.object(hosted.time, "sleep", wait), \
                patch.object(hosted.time, "monotonic", side_effect=lambda: now[0]), \
                patch.object(sys, "stdin", io.StringIO(json.dumps(self.job))):
            said = hosted.answer(args)
        self.assertEqual(said["state"], "unclear")
        self.assertIn("did not say within 10 seconds", said["why"])
        self.assertIn("may still start", said["why"])
        self.assertIn(hosted.PAGES["codex"], said["why"])

    def test_codex_reuses_event_patterns_across_log_chunks(self):
        cases = [(("thread.started",), dict(type="thread.started", thread_id="thread-1")),
                 (("turn.completed", "turn.failed"), dict(type="turn.completed")),
                 (("turn.completed", "turn.failed"), dict(type="turn.failed"))]
        with patch.object(hosted.re, "compile", wraps=hosted.re.compile) as compile:
            for kinds, event in cases:
                for _ in range(100):
                    lines = [b'{"type":"item.completed"}\n', json.dumps(event).encode() + b"\n"]
                    self.assertEqual(list(hosted.codex_events(lines, *kinds)), [event])
            self.assertEqual(compile.call_count, 0)
        event = dict(type="turn.started")
        self.assertEqual(list(hosted.codex_events([json.dumps(event).encode()], "turn.started")), [event])

    def test_codex_scans_a_log_line_once_for_unicode_line_ends(self):
        scans = []

        class Text(str):
            def __contains__(self, needle):
                scans.append(len(self))
                return super().__contains__(needle)

        class Line(bytes):
            def decode(self, encoding):
                return Text(super().decode(encoding))

        event = dict(type="turn.completed", text="done")
        line = Line(json.dumps(event).encode() + b"\n")
        events = hosted.codex_events([line], "turn.completed", "turn.failed")
        self.assertEqual(list(events), [event])
        self.assertLessEqual(len(scans), 1)

    def test_codex_only_parses_log_lines_for_needed_events(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        noise = (json.dumps(dict(type="item.completed", text="x" * 100)) + "\n") * 200
        path.write_text(noise + json.dumps(dict(type="turn.completed")) + "\n")
        with patch.object(hosted.json, "loads", wraps=hosted.json.loads) as loads:
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertEqual(loads.call_count, 1)

    def test_codex_uses_the_end_pattern_only_for_lines_that_can_end_a_turn(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        noise = (json.dumps(dict(type="turn.started", text="x" * 100)) + "\n") * 200
        path.write_text(noise + json.dumps(dict(type="turn.completed")) + "\n")
        searches, real = [], hosted.TURN_ENDS

        class Counted:
            def search(self, data):
                searches.append(len(data))
                return real.search(data)

        with patch.object(hosted, "TURN_ENDS", Counted()):
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertEqual(len(searches), 2)

    def test_codex_skips_lines_that_only_mention_a_needed_event(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        noise = (json.dumps(dict(type="item.completed", text="turn.completed")) + "\n") * 200
        path.write_bytes(noise.encode() + b'{"\\u0074ype":"turn.completed"}\n')
        with patch.object(hosted.json, "loads", wraps=hosted.json.loads) as loads:
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertEqual(loads.call_count, 1)

    def test_codex_checks_a_repeated_unicode_escape_once(self):
        noise = b"\\u00e9" * 200
        need = (b"type", b"turn.completed", b"turn.failed")
        with patch.object(hosted, "int", wraps=int, create=True) as converted:
            self.assertFalse(hosted.codex_escaped(noise, need))
        self.assertEqual(converted.call_count, 1)
        with patch.object(hosted, "int", wraps=int, create=True) as converted:
            self.assertTrue(hosted.codex_escaped(noise + b"\\u0074", need))
        self.assertEqual(converted.call_count, 2)
        self.assertFalse(hosted.codex_escaped(b"\\uXXXX" * 200, need))

    def test_codex_checks_alternating_unicode_escapes_once_each(self):
        noise = b"\\u00e9\\u00e8" * 100
        need = (b"type", b"turn.completed", b"turn.failed")
        with patch.object(hosted, "int", wraps=int, create=True) as converted:
            self.assertFalse(hosted.codex_escaped(noise, need))
        self.assertEqual(converted.call_count, 2)
        with patch.object(hosted, "int", wraps=int, create=True) as converted:
            self.assertTrue(hosted.codex_escaped(noise + b"\\u0074", need))
        self.assertEqual(converted.call_count, 3)

    def test_codex_converts_no_unicode_escape_that_cannot_be_ascii(self):
        noise = json.dumps("".join(map(chr, range(0x4E00, 0x4E00 + 400))) * 10).encode()
        need = (b"type", b"turn.completed", b"turn.failed")
        with patch.object(hosted, "int", wraps=int, create=True) as converted:
            self.assertFalse(hosted.codex_escaped(noise, need))
        self.assertEqual(converted.call_count, 0)
        with patch.object(hosted, "int", wraps=int, create=True) as converted:
            self.assertTrue(hosted.codex_escaped(noise + b"\\u0074", need))
        self.assertEqual(converted.call_count, 1)

    def test_codex_skips_unrelated_lines_with_unicode_escapes(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        noise = (json.dumps(dict(type="item.completed", text="café")) + "\n") * 200
        path.write_text(noise + json.dumps(dict(type="turn.completed")) + "\n")
        with patch.object(hosted.json, "loads", wraps=hosted.json.loads) as loads:
            self.assertEqual(hosted.codex_look(None, self.job), dict(state="ended"))
        self.assertEqual(loads.call_count, 1)

    def test_codex_skips_unrelated_lines_with_common_json_escapes(self):
        path = hosted.codex_log(self.job)
        path.parent.mkdir()
        noise = (json.dumps(dict(type="item.completed", text='line 1\n"line 2"\t\\end')) + "\n") * 200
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

    def test_codex_start_does_not_poll_the_program_for_every_log_chunk(self):
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=1)
        now, polls = [0.0], [0]

        class FakeRun:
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

    def test_codex_start_reads_output_written_just_before_exit(self):
        path = hosted.codex_log(self.job)
        args = hosted.argparse.Namespace(environment=ENVIRONMENT, model=None, seconds=10)
        polls = [0]

        class FakeRun:
            stdin = io.BytesIO()

            def poll(self):
                polls[0] += 1
                if polls[0] == 1:
                    return None
                if polls[0] == 2:
                    with path.open("ab") as log:
                        log.write(b"Not logged in. Run `codex login`.\n")
                return 1

        with patch.object(hosted.subprocess, "Popen", lambda *a, **kw: FakeRun()), \
                self.assertRaises(hosted.Refused) as raised:
            hosted.codex_start(args, self.job)
        self.assertIn("codex login", str(raised.exception))


class ServiceTests(unittest.TestCase):
    """All others are asked over HTTPS, here through a connection that only notes."""

    def setUp(self):
        self.asked, self.replies, self.contexts = [], [], []
        self.job = dict(job="offer-main-tree-12", title="tree: Repair it", task="Repair it.", commit="dc" * 20,
                        remote="git@github.com:ashlrai/spool.git", id="devin-1")
        test = self

        class Line:
            def __init__(self, host, **options):
                test.assertEqual(options["context"].verify_mode, hosted.ssl.CERT_REQUIRED)
                test.contexts.append(options["context"])
                self.host = host

            def connect(self):
                if getattr(test, "connect_error", None):
                    raise test.connect_error
                if not test.replies:
                    raise ConnectionRefusedError

            def request(self, method, path, body, headers):
                test.assertEqual(headers["Authorization"], "Bearer " + KEY)
                test.asked.append((method, f"{self.host}{path}", body and json.loads(body)))
                test.headers = headers

            def getresponse(self):
                self.status, self.body = test.replies.pop(0)
                self.length = None
                if self.status is None:
                    raise TimeoutError
                return self

            def read(self, most):
                return self.body if isinstance(self.body, bytes) else json.dumps(self.body).encode()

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

    def test_unsupported_actions_say_where_to_handle_the_session(self):
        for maker, action, state, next_step in (
            ("claude", "look", "unknown", "check"),
            ("claude", "stop", "by_hand", "stop"),
            ("codex", "stop", "by_hand", "stop"),
        ):
            with self.subTest(maker=maker, action=action):
                said = self.say(maker, action)
                self.assertEqual(said["state"], state)
                self.assertIn(f"Spool cannot {action} a {maker} session", said["why"])
                self.assertIn(f"Open {hosted.PAGES[maker]} to {next_step} it", said["why"])
        self.assertEqual(self.asked, [])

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

    def test_a_look_or_stop_without_a_usable_session_id_says_what_to_use(self):
        original = self.job
        self.job = {part: value for part, value in original.items() if part != "id"}
        for maker, args in (("devin", self.DEVIN), ("grok", ["grok"])):
            for action, state in (("look", "unknown"), ("stop", "by_hand")):
                with self.subTest(maker=maker, action=action):
                    said = self.say(*args, action)
                    self.assertEqual(said["state"], state)
                    self.assertIn("no usable session id", said["why"])
                    self.assertIn("start returned", said["why"])
        self.assertEqual(self.asked, [])

    def test_a_look_without_a_text_remote_explains_the_missing_field(self):
        for remote in (None, 123):
            for maker, args in (("devin", self.DEVIN), ("grok", ["grok"])):
                with self.subTest(maker=maker, remote=remote):
                    self.job = {part: value for part, value in self.job.items() if part != "remote"}
                    if remote is not None:
                        self.job["remote"] = remote
                    said = self.say(*args, "look")
                    self.assertEqual(said["state"], "unknown")
                    self.assertIn("text field remote", said["why"])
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
        self.replies = [(200, {}), (500, {})]
        self.assertEqual([self.say(*self.DEVIN, "stop")["state"] for _ in range(2)], ["stopped", "by_hand"])
        self.assertEqual(self.asked[-1], ("DELETE", self.PLACE + "/devin-1?archive=true", None))

    def test_a_failed_stop_says_where_to_stop_the_session(self):
        self.replies = [(500, {})]
        said = self.say(*self.DEVIN, "stop")
        self.assertEqual(said["state"], "by_hand")
        self.assertIn("could not confirm that the devin session stopped", said["why"])
        self.assertIn(f"Open {hosted.PAGES['devin']} to stop it", said["why"])
        self.assertEqual(self.asked, [("DELETE", self.PLACE + "/devin-1?archive=true", None)])

    def test_a_devin_look_or_stop_without_an_organization_names_the_setting(self):
        for args in (["devin"], ["devin", "--organization", "../other"]):
            for action, state in (("look", "unknown"), ("stop", "by_hand")):
                with self.subTest(args=args, action=action):
                    said = self.say(*args, action)
                    self.assertEqual(said["state"], state)
                    self.assertIn("--organization", said.get("why", ""))
        self.assertEqual(self.asked, [])

    def test_grok_refuses_a_commit_that_is_not_a_hash(self):
        self.replies = [(200, dict(agent=dict(id="bc-1")))]
        self.job["commit"] = "refs/heads/evil"
        said = self.say("grok", "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("commit is not a full hash", said["why"])
        self.assertIn("git rev-parse <ref>", said["why"])
        self.assertIn("use the full commit hash in the commit field", said["why"])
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

    def test_a_grok_look_reuses_one_checked_context(self):
        self.replies = [(200, dict(latestRunId="run-1")), (200, dict(status="RUNNING"))]
        self.assertEqual(self.say("grok", "look"), dict(version=1, state="working", pull_request=None))
        self.assertEqual(len(self.contexts), 2)
        self.assertIs(self.contexts[0], self.contexts[1])

    def test_grok_retries_use_the_same_identity_for_commit_casing(self):
        for commit in ("dc" * 20, "dc" * 32):
            self.replies = [(201, dict(agent=dict(id="bc-1")))] * 2
            for spelling in (commit, commit.title()):
                self.job["commit"] = spelling
                self.assertEqual(self.say("grok", "start")["state"], "started")
            first, second = [body for _, _, body in self.asked[-2:]]
            self.assertEqual(first["repos"][0]["startingRef"], commit)
            self.assertEqual(first, second)

    def test_grok_retries_use_the_same_identity_for_repository_casing(self):
        self.replies = [(201, dict(agent=dict(id="bc-1")))] * 2
        for remote in ("git@github.com:Ashlrai/Spool.git", "https://github.com/ashlrai/spool"):
            self.job["remote"] = remote
            self.assertEqual(self.say("grok", "start")["state"], "started")
        first, second = [body for _, _, body in self.asked]
        self.assertEqual(first["agentId"], second["agentId"])
        self.assertEqual(first["repos"], second["repos"])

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

    def test_a_grok_start_with_a_lost_reply_finds_its_session(self):
        link = "https://cursor.com/agents/bc-synthetic"
        for lost in ((None, {}), (502, {}), (200, b"not json")):
            with self.subTest(lost=lost):
                self.asked.clear()
                self.replies = [lost, (200, dict(url=link))]
                said = self.say("grok", "start")
                self.assertEqual(said["state"], "started")
                self.assertEqual(said["id"], self.asked[0][2]["agentId"])
                self.assertEqual(said["url"], link)
                self.assertEqual([method for method, _, _ in self.asked], ["POST", "GET"])
                self.replies = [lost, (503, {})]
                self.assertEqual(self.say("grok", "start")["state"], "unclear")

    def test_a_grok_start_without_a_usable_identity_finds_its_session(self):
        link = "https://cursor.com/agents/bc-synthetic"
        for body in ({}, dict(agent="odd"), dict(agent={}), dict(agent=dict(id="../odd"))):
            with self.subTest(body=body):
                self.asked.clear()
                self.replies = [(201, body), (200, dict(url=link))]
                said = self.say("grok", "start")
                self.assertEqual(said["state"], "started")
                self.assertEqual(said["id"], self.asked[0][2]["agentId"])
                self.assertEqual(said["url"], link)
                self.assertEqual([method for method, _, _ in self.asked], ["POST", "GET"])
                self.replies = [(201, body), (503, {})]
                said = self.say("grok", "start")
                self.assertEqual(said["state"], "unclear")
                self.assertIn("no usable session identity", said["why"])

    def test_only_an_answer_or_no_connection_is_a_clear_no(self):
        # Without a reply nobody is there at all.
        for replies, state in [([], "refused"), ([(403, {})], "refused"), ([(409, {})], "unclear"),
                               ([(302, {})], "unclear"), ([(502, {})], "unclear"), ([(None, {})], "unclear"),
                               ([(200, dict(agent=dict(id="../odd", url="")))], "unclear")]:
            with self.subTest(replies):
                self.replies = replies
                self.assertEqual(self.say("grok", "start")["state"], state)

    def test_a_timed_out_start_response_remains_unclear(self):
        self.replies = [(408, {})]
        said = self.say(*self.DEVIN, "start")
        self.assertEqual(said["state"], "unclear")
        self.assertIn(hosted.PAGES["devin"], said["why"])
        self.assertEqual(len(self.asked), 1)
        self.assertEqual(self.asked[0][0], "POST")

    def test_a_failed_connection_says_how_to_retry(self):
        said = self.say("grok", "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn(f"{hosted.GROK} cannot be reached", said["why"])
        self.assertIn("No session request was sent", said["why"])
        self.assertIn("Check the network connection and try again", said["why"])
        self.assertEqual(self.asked, [])

    def test_a_start_is_refused_when_the_trusted_certificates_cannot_be_loaded(self):
        with patch.object(hosted, "trust", side_effect=PermissionError(13, "Permission denied")):
            said = self.say("grok", "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("certificates could not be loaded: Permission denied", said["why"])
        self.assertIn("No session request was sent", said["why"])
        self.assertEqual(self.asked, [])

    def test_a_tls_failure_says_how_to_retry(self):
        self.connect_error = hosted.ssl.SSLError("certificate verify failed")
        said = self.say("grok", "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("could not be reached over a trusted connection", said["why"])
        self.assertIn("certificate verify failed", said["why"])
        self.assertIn("No session request was sent", said["why"])
        self.assertIn("Check the certificate trust settings and the network", said["why"])
        self.assertEqual(self.asked, [])

    def test_a_rate_limited_start_says_to_try_again_later(self):
        self.replies = [(429, {})]
        said = self.say("grok", "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("limiting requests", said["why"])
        self.assertIn("Try again later", said["why"])
        self.assertNotIn(f"Check {hosted.GROK_KEY}", said["why"])
        self.assertEqual(len(self.asked), 1)

    def test_other_timeouts_do_not_claim_a_codex_start_deadline(self):
        self.job["folder"] = "unused"
        for maker in hosted.ACTIONS:
            for stage in ("settings", "start"):
                with self.subTest(maker=maker, stage=stage):
                    attempted = []

                    def start(args, job):
                        attempted.append(args.maker)
                        raise TimeoutError

                    args = hosted.argparse.Namespace(maker=maker, action="start", probe=False, seconds=10)
                    with patch.object(hosted, "lacks", return_value=None,
                                      side_effect=TimeoutError if stage == "settings" else None), \
                            patch.dict(hosted.ACTIONS[maker], start=start), \
                            patch.object(sys, "stdin", io.StringIO(json.dumps(self.job))):
                        said = hosted.answer(args)
                    self.assertEqual(said, dict(
                        state="unclear", why=f"{maker} did not say whether it started a session. "
                                             f"Look for one at {hosted.PAGES[maker]}."))
                    self.assertEqual(attempted, [] if stage == "settings" else [maker])

    def test_a_start_says_when_the_maker_does_not_answer(self):
        self.replies = [(None, {})]
        said = self.say("grok", "start")
        self.assertEqual(said["state"], "unclear")
        self.assertIn("did not send a complete answer", said["why"])
        self.assertIn(hosted.PAGES["grok"], said["why"])

    def test_an_unclear_start_names_the_http_status(self):
        for status in (408, 503):
            with self.subTest(status=status):
                self.replies = [(status, {})]
                said = self.say(*self.DEVIN, "start")
                self.assertEqual(said["state"], "unclear")
                self.assertIn(f"answered with status {status}", said["why"])
                self.assertIn(hosted.PAGES["devin"], said["why"])

    def test_a_refused_session_check_or_stop_says_what_to_check(self):
        for action, state in [("look", "unknown"), ("stop", "by_hand")]:
            with self.subTest(action):
                self.replies = [(401, {})]
                said = self.say(*self.DEVIN, action)
                self.assertEqual(said["state"], state)
                self.assertIn("refused with status 401", said["why"])
                self.assertIn("Check DEVIN_API_KEY", said["why"])

    def test_a_probe_checks_only_its_makers_key(self):
        with patch.object(hosted, "token", wraps=hosted.token) as checked:
            self.assertEqual(self.say("grok", "--probe")["state"], "available")
        self.assertEqual(checked.call_count, 1)
        checked.assert_called_once_with(hosted.GROK_KEY)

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

    def test_a_probe_rejects_non_ascii_identity_settings(self):
        with self.assertRaises(ValueError):
            hosted.identity("session-é")
        with patch.object(hosted.shutil, "which", return_value=sys.executable):
            for args in (
                ["claude", "--routine", ROUTINE + "é"],
                ["codex", "--environment", ENVIRONMENT + "é"],
                ["devin", "--organization", "org-é", "--most-acus", "5"],
            ):
                with self.subTest(args):
                    self.assertEqual(self.say(*args, "--probe"),
                                     dict(version=1, state="unavailable", evidence="settings_missing"))

    def test_github_remote_hosts_are_case_insensitive(self):
        for remote in (
            "https://GITHUB.COM/ashlrai/spool.git",
            "ssh://git@GitHub.Com:22/ashlrai/spool.git",
            "git@GITHUB.COM:ashlrai/spool.git",
        ):
            with self.subTest(remote=remote):
                self.assertEqual(hosted.repository(remote), "ashlrai/spool")
        with self.assertRaises(hosted.Refused):
            hosted.repository("https://github.com/ashlrai/ſpool.git")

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

    def test_refused_start_checks_settings_once(self):
        with patch.dict(os.environ, {hosted.GROK_KEY: ""}), \
                patch.object(hosted, "missing_settings", wraps=hosted.missing_settings) as checked:
            said = self.say("grok", "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn(hosted.GROK_KEY, said["why"])
        self.assertEqual(checked.call_count, 1)
        self.assertEqual(self.asked, [])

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

    def test_a_maker_session_url_is_bounded_in_length(self):
        long_url = "https://claude.ai/" + "a" * 4000
        self.assertEqual(hosted.started("claude", "session_1", long_url)["url"], hosted.PAGES["claude"])
        kept = "https://claude.ai/code/session_1"
        self.assertEqual(hosted.started("claude", "session_1", kept)["url"], kept)

    def test_looks_without_pull_requests_do_not_scan_the_remote(self):
        self.replies = [(200, dict(status="running", pull_requests=[])), (200, dict(latestRunId="run-1")),
                        (200, dict(status="RUNNING", git=dict(branches=[])))]
        with patch.object(hosted, "repository", wraps=hosted.repository) as scan:
            self.assertEqual(self.say(*self.DEVIN, "look"), dict(version=1, state="working", pull_request=None))
            self.assertEqual(self.say("grok", "look"), dict(version=1, state="working", pull_request=None))
        self.assertEqual(scan.call_count, 0)

    def test_pull_request_skips_remote_scans_for_missing_or_external_links(self):
        items = [None, "bad", {}, dict(pr_url=None),
                 dict(pr_url="https://elsewhere.example/pull/1")] * 100
        with patch.object(hosted, "repository", wraps=hosted.repository) as scan:
            for _ in range(16):
                self.assertIsNone(hosted.pull_request(items, "pr_url", self.job["remote"]))
            self.assertEqual(scan.call_count, 0)
            self.assertEqual(hosted.pull_request(items + [dict(pr_url=PULL)],
                                                 "pr_url", self.job["remote"]), PULL)
            self.assertEqual(scan.call_count, 1)

    def test_pull_request_skips_unrelated_links_before_matching(self):
        items = [dict(pr_url="https://elsewhere.example/pull/1")] * 100 + [dict(pr_url=PULL)]
        with patch.object(hosted.re, "fullmatch", wraps=hosted.re.fullmatch) as match, \
                patch.object(hosted, "repository", return_value="ashlrai/spool"):
            self.assertEqual(hosted.pull_request(items, "pr_url", self.job["remote"]), PULL)
        self.assertEqual(match.call_count, 1)

    def test_pull_request_checks_only_links_from_the_same_repository(self):
        wrong = "https://github.com/elsewhere/example/pull/1"
        items = [dict(pr_url=wrong)] * 100 + [dict(pr_url=PULL)]
        with patch.object(hosted.re, "fullmatch", wraps=hosted.re.fullmatch) as match, \
                patch.object(hosted, "repository", return_value="ashlrai/spool"):
            self.assertEqual(hosted.pull_request(items, "pr_url", self.job["remote"]), PULL)
        self.assertEqual(match.call_count, 1)

    def test_pull_request_checks_repeated_malformed_links_once(self):
        wrong = "https://github.com/ashlrai/spool/pull/invalid"
        items = [dict(pr_url=wrong)] * 100 + [dict(pr_url=PULL)]
        with patch.object(hosted.re, "fullmatch", wraps=hosted.re.fullmatch) as match, \
                patch.object(hosted, "repository", return_value="ashlrai/spool"):
            self.assertEqual(hosted.pull_request(items, "pr_url", self.job["remote"]), PULL)
        self.assertEqual(match.call_count, 2)

    def test_pull_request_checks_alternating_malformed_links_once_each(self):
        items = [dict(pr_url="https://github.com/ashlrai/spool/pull/invalid"),
                 dict(pr_url="https://github.com/ashlrai/spool/pull/other")] * 100
        with patch.object(hosted.re, "fullmatch", wraps=hosted.re.fullmatch) as match, \
                patch.object(hosted, "repository", return_value="ashlrai/spool"):
            self.assertEqual(hosted.pull_request(items + [dict(pr_url=PULL)],
                                                 "pr_url", self.job["remote"]), PULL)
        self.assertEqual(match.call_count, 3)

    def test_pull_request_rejects_non_ascii_numbers(self):
        wrong = "https://github.com/ashlrai/spool/pull/٥٥"
        self.assertIsNone(hosted.pull_request([dict(pr_url=wrong)], "pr_url", self.job["remote"]))
        self.assertEqual(hosted.pull_request([dict(pr_url=wrong), dict(pr_url=PULL)],
                                             "pr_url", self.job["remote"]), PULL)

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
                said = self.say("grok", "look")
                self.assertEqual(said["state"], "unknown")
                self.assertIn(repr(bad), said["why"])
                self.assertIn("does not recognize", said["why"])
                self.assertIn(hosted.PAGES["grok"], said["why"])

    def test_a_grok_answer_without_a_usable_latest_run_is_explained(self):
        for action, state in (("look", "unknown"), ("stop", "by_hand")):
            for body in ({}, dict(latestRunId=None), dict(latestRunId="../odd")):
                with self.subTest(action=action, body=body):
                    self.replies = [(200, body)]
                    said = self.say("grok", action)
                    self.assertEqual(said["state"], state)
                    self.assertIn("latest run", said["why"])
                    self.assertIn(f"Open {hosted.PAGES['grok']} to check or stop the session", said["why"])

    def test_a_failed_grok_run_has_ended(self):
        self.replies = [(200, dict(latestRunId="run-1")), (200, dict(status="FAILED"))]
        self.assertEqual(self.say("grok", "look"), dict(version=1, state="ended", pull_request=None))

    def test_a_stopped_or_expired_grok_run_has_ended(self):
        for status in ("ERROR", "CANCELLED", "EXPIRED"):
            with self.subTest(status):
                self.replies = [(200, dict(latestRunId="run-1")), (200, dict(status=status))]
                self.assertEqual(self.say("grok", "look"), dict(version=1, state="ended", pull_request=None))

    def test_an_unrecognized_grok_status_is_not_called_ended(self):
        self.replies = [(200, dict(latestRunId="run-1")), (200, dict(status="UNRECOGNIZED"))]
        said = self.say("grok", "look")
        self.assertEqual(said["state"], "unknown")
        self.assertIn("'UNRECOGNIZED'", said["why"])
        self.assertIn("does not recognize", said["why"])
        self.assertIn(hosted.PAGES["grok"], said["why"])

    def test_a_malformed_devin_status_is_not_called_working(self):
        for bad in (None, 123):
            with self.subTest(bad):
                self.replies = [(200, dict(status=bad))]
                said = self.say(*self.DEVIN, "look")
                self.assertEqual(said["state"], "unknown")
                self.assertIn(repr(bad), said["why"])
                self.assertIn("does not recognize", said["why"])
                self.assertIn(hosted.PAGES["devin"], said["why"])

    def test_a_status_does_not_repeat_an_api_key(self):
        self.replies = [(200, dict(status="bad " + KEY))]
        said = self.say(*self.DEVIN, "look")
        self.assertEqual(said["state"], "unknown")
        self.assertIn("[hidden]", said["why"])

    def test_an_unrecognized_devin_status_is_not_called_working(self):
        self.replies = [(200, dict(status="UNRECOGNIZED"))]
        said = self.say(*self.DEVIN, "look")
        self.assertEqual(said["state"], "unknown")
        self.assertIn("'UNRECOGNIZED'", said["why"])
        self.assertIn("does not recognize", said["why"])
        self.assertIn(hosted.PAGES["devin"], said["why"])

    def test_a_look_without_a_status_is_explained(self):
        for maker, args, replies in (
            ("devin", self.DEVIN, [(200, {})]),
            ("grok", ["grok"], [(200, dict(latestRunId="run-1")), (200, dict(git={}))]),
        ):
            with self.subTest(maker):
                self.replies = replies
                said = self.say(*args, "look")
                self.assertEqual(said["state"], "unknown")
                self.assertIn("status None, which Spool does not recognize", said.get("why", ""))
                self.assertIn(hosted.PAGES[maker], said["why"])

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

    def test_a_successful_start_without_a_usable_session_id_is_explained(self):
        for maker, options, reply in (
            ("claude", ["claude", "--routine", ROUTINE], (200, {})),
            ("devin", self.DEVIN, (200, {})),
            ("grok", ["grok"], (201, {})),
        ):
            with self.subTest(maker):
                self.replies = [reply]
                said = self.say(*options, "start")
                self.assertEqual(said["state"], "unclear")
                self.assertIn("returned no usable session identity", said["why"])
                self.assertIn(hosted.PAGES[maker], said["why"])

    def test_an_oversized_start_reply_remains_unclear(self):
        raw = json.dumps(dict(session_id="devin-1")).encode().ljust(4 << 20) + b"invalid"
        self.replies = [(200, raw)]

        def read(line, most):
            return line.body[:most]

        with patch.object(hosted.http.client.HTTPSConnection, "read", read):
            said = self.say(*self.DEVIN, "start")
        self.assertEqual(said["state"], "unclear")
        self.assertIn("answer that is too large", said["why"])
        self.assertEqual(len(self.asked), 1)

    def test_a_truncated_start_response_remains_unclear(self):
        self.replies = [(200, b'{"session_id":"devin-1"}')]
        read = hosted.http.client.HTTPSConnection.read

        def truncated(line, most):
            line.length = 10
            return read(line, most)

        with patch.object(hosted.http.client.HTTPSConnection, "read", truncated):
            said = self.say(*self.DEVIN, "start")
        self.assertEqual(said["state"], "unclear")
        self.assertIn("did not send a complete answer", said["why"])
        self.assertEqual(len(self.asked), 1)

    def test_a_malformed_refusal_still_refuses(self):
        self.replies = [(403, b"not json")]
        said = self.say("grok", "start")
        self.assertEqual(said["state"], "refused")
        self.assertIn("status 403", said["why"])

    def test_a_refusal_with_a_lost_body_still_refuses(self):
        def lost(line, most):
            raise TimeoutError

        for status, state in ((403, "refused"), (429, "refused"), (502, "unclear"), (200, "unclear")):
            with self.subTest(status=status), \
                    patch.object(hosted.http.client.HTTPSConnection, "read", lost):
                self.replies = [(status, {})]
                self.assertEqual(self.say(*self.DEVIN, "start")["state"], state)

    def test_a_non_object_json_start_reply_says_the_json_was_invalid(self):
        for raw in (b"null", b"[]", b'"ok"', b"123"):
            with self.subTest(raw):
                self.replies = [(200, raw)]
                said = self.say(*self.DEVIN, "start")
                self.assertEqual(said["state"], "unclear")
                self.assertIn("returned invalid JSON", said["why"])
                self.assertIn(hosted.PAGES["devin"], said["why"])

    def test_a_malformed_look_or_stop_remains_unconfirmed(self):
        for reply, why in [((200, b"not json"), "returned invalid JSON"),
                           ((None, {}), "did not send a complete answer")]:
            for action, state in [("look", "unknown"), ("stop", "by_hand")]:
                with self.subTest(reply=reply, action=action):
                    self.replies = [reply]
                    said = self.say(*self.DEVIN, action)
                    self.assertEqual(said["state"], state)
                    self.assertIn(why, said["why"])
                    self.assertIn(hosted.DEVIN, said["why"])
                    next_step = "check" if action == "look" else "stop"
                    self.assertIn(f"Open {hosted.PAGES['devin']} to {next_step} the session.", said["why"])

    def test_a_failed_look_says_why_and_where_to_check(self):
        self.replies = [(500, {})]
        said = self.say(*self.DEVIN, "look")
        self.assertEqual(said["state"], "unknown")
        self.assertIn("answered with status 500", said.get("why", ""))
        self.assertIn(hosted.PAGES["devin"], said["why"])

    def test_stop_accepts_a_whitespace_only_reply(self):
        self.replies = [(204, b" \n")]
        self.assertEqual(self.say(*self.DEVIN, "stop"), dict(version=1, state="stopped"))

    def test_a_look_or_stop_with_a_missing_key_says_what_to_do(self):
        with patch.dict(os.environ, {hosted.DEVIN_KEY: ""}):
            for action, state in (("look", "unknown"), ("stop", "by_hand")):
                with self.subTest(action=action):
                    said = self.say(*self.DEVIN, action)
                    self.assertEqual(said["state"], state)
                    self.assertIn("DEVIN_API_KEY is not set", said["why"])
                    self.assertIn("Set it and see docs/hosted.md", said["why"])
        self.assertEqual(self.asked, [])

    def test_api_distinguishes_a_malformed_key_from_a_missing_one(self):
        with patch.dict(os.environ, {hosted.GROK_KEY: ""}), self.assertRaises(hosted.Refused) as raised:
            hosted.grok("GET", "/bc-1")
        self.assertIn("not set", str(raised.exception))
        with patch.dict(os.environ, {hosted.GROK_KEY: "bad key"}), self.assertRaises(hosted.Refused) as raised:
            hosted.grok("GET", "/bc-1")
        self.assertIn("not a valid API key", str(raised.exception))


if __name__ == "__main__":
    unittest.main()
