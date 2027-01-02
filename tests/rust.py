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
# These tests mostly sleep, so more of them run side by side than there are cores.
THREADS = {"service": "16", "remote": "16", "feeds": "12", "away": "8"}


def wanted():
    """The checks that wait for this build."""
    return [part.strip() for part in os.environ.get("SPOOL_CHECK_IDS", "").split(",") if part.strip()]


def selected():
    """Targets this runner is about to run, from SPOOL_CHECK_IDS."""
    ids = wanted()
    if not ids:
        return None
    targets = []
    if "unit" in ids:
        targets.extend(["--bin", "spool"])
    for item in ids:
        if item.startswith("engine/"):
            targets.extend(["--test", item.split("/", 1)[1]])
    return targets


def build_jobs():
    # The check scheduler gives this build a share of the machine's cores.
    # Do not take the cores it left for other checks.
    raw = os.environ.get("SPOOL_CORES", "").strip()
    digits = raw.removeprefix("+")
    if not digits.isascii() or not digits.isdigit():
        return []
    try:
        cores = int(raw)
    except ValueError:
        return []
    return ["--jobs", str(cores)] if cores > 0 else []


def build(only):
    jobs = build_jobs()
    # The program itself too, also when no test in this folder starts it.
    picked = only if only else selected()
    # Cargo builds the program for each `--test`, but not for its own unit tests. `docs` and others start it.
    if picked is not None and "--test" not in picked and not only and wanted() != ["unit"]:
        out = subprocess.run(["cargo", "build", "--bin", "spool", "--locked", *jobs])
        if out.returncode:
            return out.returncode
        if not picked:
            LIST.parent.mkdir(parents=True, exist_ok=True)
            LIST.write_text("{}")
            return 0
    what = ["test", "--no-run", *picked] if picked else ["build", "--bins", "--tests"]
    out = subprocess.run(
        ["cargo", *what, "--locked", "--message-format", "json-render-diagnostics", *jobs],
        stdout=subprocess.PIPE)
    if out.returncode:
        return out.returncode
    rows = [json.loads(line) for line in out.stdout.splitlines() if line.startswith(b"{")]
    found = {row["target"]["name"]: row["executable"] for row in rows
             if row["reason"] == "compiler-artifact" and row["profile"]["test"] and row["executable"]}
    LIST.parent.mkdir(parents=True, exist_ok=True)
    LIST.write_text(json.dumps(found))
    return 0


def run(name, args):
    program = json.loads(LIST.read_text())[name]
    # As Cargo would set them.
    env = dict(os.environ, CARGO_MANIFEST_DIR=os.getcwd())
    if name in THREADS:
        env.setdefault("RUST_TEST_THREADS", THREADS[name])
    return subprocess.run([program, "--quiet", *args], env=env).returncode


if __name__ == "__main__":
    what, *rest = sys.argv[1:]
    sys.exit(build(rest) if what == "build" else run(rest[0], rest[1:]))
