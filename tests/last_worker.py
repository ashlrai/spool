#!/usr/bin/env python3
"""Does src/peer.rs know the worker that `main` has?

Spool replaces `worker.py` on another computer only if it knows it from there. A
branch that changes the file adds the one of `main`, and again after a merge.
"""
import hashlib
from pathlib import Path
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
named = len(sys.argv) > 1
commit = sys.argv[1] if named else "origin/main"
# Without its history, as in an archive of the source, there is nothing to ask.
# Whoever names a commit has it.
last = subprocess.run(["git", "cat-file", "blob", f"{commit}:adapters/worker.py"], cwd=root, check=named,
                      stdout=subprocess.PIPE, stderr=None if named else subprocess.DEVNULL).stdout
digest = hashlib.sha256(last).hexdigest()
if last not in (b"", (root / "adapters/worker.py").read_bytes()) \
        and digest not in (root / "src/peer.rs").read_text(encoding="utf-8"):
    sys.exit(f'src/peer.rs: add "{digest}" to PREVIOUS, the worker of {commit}')
