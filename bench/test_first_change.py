import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import unittest

from first_change import run_process


class FirstChangeTest(unittest.TestCase):
    @unittest.skipUnless(os.name == "posix", "requires POSIX process groups")
    def test_timeout_kills_descendants(self):
        worker = r"""import os, signal, socket
with socket.socket(socket.AF_UNIX) as conn:
    conn.connect("worker.sock")
    conn.sendall(f"{os.getpid()}\n".encode())
    signal.pause()
"""
        parent = """import signal, subprocess, sys
subprocess.Popen([sys.executable, "-c", sys.argv[1]])
signal.pause()
"""
        with tempfile.TemporaryDirectory() as cwd, socket.socket(socket.AF_UNIX) as listener:
            listener.bind(str(Path(cwd).resolve() / "worker.sock"))
            listener.listen()
            listener.settimeout(3)
            with self.assertRaises(subprocess.TimeoutExpired):
                run_process([sys.executable, "-c", parent, worker], cwd, os.environ, 3)
            client, _ = listener.accept()
            with client, client.makefile("rb") as stream:
                client.settimeout(3)
                pid = int(stream.readline())
                try:
                    self.assertEqual(stream.read(1), b"")
                except socket.timeout:
                    os.kill(pid, signal.SIGKILL)
                    self.fail("the timed-out process left a descendant running")
