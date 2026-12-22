#!/usr/bin/env python3
"""Walk the paths a new person takes, with the real program and no account.

A repair from a mission, the demo that `spool up` makes, and a repair that a
watcher submits, the queue does and learns from, and Git can apply.
"""
import json
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
SPOOL = str(Path(sys.argv[1]).resolve())


def run(*args):
    done = subprocess.run([str(a) for a in args], cwd=ROOT, stdout=subprocess.PIPE, timeout=300)
    if done.returncode:
        raise SystemExit(f"{' '.join(map(str, args))} ended with {done.returncode}: {done.stdout.decode()[-2000:]}")
    return done.stdout


def expect(ok, what):
    if not ok:
        raise SystemExit(f"expected {what}")


def example(where):
    run(sys.executable, "examples/cycle-repair/prepare.py", where)
    return ["--pool", where / "pool.json"], where / "mission.json", (where / "fixed.txt").read_bytes()


def main(room):
    pool, mission, fixed = example(room / "repair")
    run(SPOOL, "run", mission, "--id", "repair", "--live", *pool)
    found = room / "repair/.spool/runs/repair/candidate/src/lab.rs"
    expect(found.read_bytes() == fixed, "the repaired file")

    told = json.loads(run(SPOOL, "up", room / "demo", "--live"))["summary"]
    story = told.split("\nPrint it as")[0]
    expect(story in (ROOT / "README.md").read_text(encoding="utf-8"), f"the README to show this:\n{story}")
    demo = ["--pool", room / "demo/pool.json"]
    expect(run(SPOOL, "trace", "next", *demo), "a trace")
    expect(run(SPOOL, "patch", room / "demo/next/mission.json", "--id", "next", *demo), "a patch")

    pool, mission, fixed = example(room / "queue")
    sent = json.loads(run(
        sys.executable, "-I", "adapters/watch.py", "--once", "--interval", "0.05",
        "--spool", SPOOL, *pool, "--mission", mission))
    report = json.loads(run(SPOOL, "queue", "work", "--live", "--learn", *pool))
    expect(report["counts"] == {"verified": 1} and report["units"] == 2, "one verified job of two calls")
    row = json.loads(run(SPOOL, "queue", "status", sent["id"], *pool))
    expect(row["evidence_recorded"], "recorded evidence")
    expect(run(SPOOL, "queue", "patch", sent["id"], *pool), "a patch from the queue")
    found = room / f"queue/.spool/runs/q-{sent['id']}/candidate/src/lab.rs"
    expect(found.read_bytes() == fixed, "the queue's repaired file")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as room:
        main(Path(room).resolve())
