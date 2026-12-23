#!/usr/bin/env python3
"""Does src/peer.rs know the worker and the fence that `main` has?

Spool replaces them on another computer only if it knows them from there. A
branch that changes one adds the one of `main`, and again after a merge.
"""
import hashlib
from pathlib import Path
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
named = len(sys.argv) > 1
commit = sys.argv[1] if named else "origin/main"
known = (root / "src/peer.rs").read_text(encoding="utf-8")
# Without its history, as in an archive of the source, there is nothing to ask.
# Whoever names a commit has it.
for file, where in ("worker", "PREVIOUS"), ("fence", "PREVIOUS_FENCES"):
    last = subprocess.run(["git", "cat-file", "blob", f"{commit}:adapters/{file}.py"], cwd=root, check=named,
                          stdout=subprocess.PIPE, stderr=None if named else subprocess.DEVNULL).stdout
    digest = hashlib.sha256(last).hexdigest()
    if last not in (b"", (root / f"adapters/{file}.py").read_bytes()) and digest not in known:
        sys.exit(f'src/peer.rs: add "{digest}" to {where}, the {file} of {commit}')
