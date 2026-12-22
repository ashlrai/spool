#!/usr/bin/env python3
"""Build every Rust test once, then run one of them.

`cargo test` puts a new copy of the program under test in place each time it
runs, even when nothing changed. Tests running side by side in one folder
would now and then find it missing.
"""
import json
import os
from pathlib import Path
import subprocess
import sys

LIST = Path("target/tests.json")


def build(only):
    # The program itself too, also when no test in this folder starts it.
    what = ["test", "--no-run", *only] if only else ["build", "--bins", "--tests"]
    out = subprocess.run(
        ["cargo", *what, "--locked", "--message-format", "json-render-diagnostics"],
        stdout=subprocess.PIPE)
    if out.returncode:
        return out.returncode
    rows = [json.loads(line) for line in out.stdout.splitlines() if line.startswith(b"{")]
    found = {row["target"]["name"]: row["executable"] for row in rows
             if row["reason"] == "compiler-artifact" and row["profile"]["test"] and row["executable"]}
    LIST.write_text(json.dumps(found))
    return 0


def run(name, args):
    program = json.loads(LIST.read_text())[name]
    # As Cargo would set them.
    env = dict(os.environ, CARGO_MANIFEST_DIR=os.getcwd())
    return subprocess.run([program, "--quiet", *args], env=env).returncode


if __name__ == "__main__":
    what, *rest = sys.argv[1:]
    sys.exit(build(rest) if what == "build" else run(rest[0], rest[1:]))
