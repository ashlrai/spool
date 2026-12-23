from contextlib import ExitStack
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from first_change import run_process


@unittest.skipUnless(os.name == "posix", "requires POSIX process groups")
class FirstChangeTest(unittest.TestCase):
    def check_descendant_cleanup(self, interrupted):
        worker = """import os, signal, socket
from pathlib import Path

pending = Path("worker.pid.tmp")
pending.write_text(str(os.getpid()), encoding="ascii")
pending.replace("worker.pid")
with socket.socket(socket.AF_UNIX) as conn:
    conn.connect("worker.sock")
    signal.pause()
"""
        parent = """import signal, subprocess, sys
subprocess.Popen([sys.executable, "-c", sys.argv[1]])
signal.pause()
"""
        with tempfile.TemporaryDirectory() as cwd, socket.socket(socket.AF_UNIX) as listener:
            root = Path(cwd).resolve()
            listener.bind(str(root / "worker.sock"))
            listener.listen()
            if not interrupted:
                listener.settimeout(3)
            with ExitStack() as stack:
                def worker_stream():
                    client, _ = listener.accept()
                    stack.enter_context(client)
                    client.settimeout(3)
                    return stack.enter_context(client.makefile("rb"))

                stream = None

                def interrupt(*args, **kwargs):
                    nonlocal stream
                    stream = worker_stream()
                    os.kill(os.getpid(), signal.SIGINT)

                argv = [sys.executable, "-c", parent, worker]
                if interrupted:
                    with patch.object(subprocess.Popen, "communicate", interrupt):
                        with self.assertRaises(KeyboardInterrupt):
                            run_process(argv, cwd, os.environ, 3)
                else:
                    with self.assertRaises(subprocess.TimeoutExpired):
                        run_process(argv, cwd, os.environ, 3)
                    stream = worker_stream()
                pid = int((root / "worker.pid").read_text(encoding="ascii"))
                try:
                    self.assertEqual(stream.read(1), b"")
                except socket.timeout:
                    os.kill(pid, signal.SIGKILL)
                    self.fail("the interrupted command left a descendant running")

    def test_timeout_kills_descendants(self):
        self.check_descendant_cleanup(interrupted=False)

    def test_keyboard_interrupt_kills_descendants(self):
        self.check_descendant_cleanup(interrupted=True)
