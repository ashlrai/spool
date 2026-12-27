"""Fill a new factory with finished jobs and time the commands that report on them.

    python3 bench/history.py target/release/spool FOLDER

The engine first runs every bundled mission with the offline workers. Each further
job is a copy of one of those with its own name and times, so it has whatever shape
the engine gives a job. A folder that is already there is only timed."""

import argparse
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import time

TASKS = ["context-tail", "fair-limit", "finish-time", "relay-reach", "slot-packs", "stitch-handoff"]
REPORTS = ["status", "queue status", "activity", "analytics", "trace --summary"]
SECOND = {"at": 1, "checked_at": 1, "updated_at": 1, "submitted_ns": 10**9}
DAY = 86400


def spool(binary, factory, *command):
    return subprocess.run([binary, *command], cwd=factory, stdout=subprocess.PIPE, check=True).stdout


def load(path):
    return json.loads(path.read_text(encoding="utf-8"))


def save(path, value):
    path.write_bytes(json.dumps(value, indent=2, ensure_ascii=False).encode())


def moved(value, names, seconds):
    """The same receipt or record under another name and that much earlier."""
    if isinstance(value, dict):
        return {key: old - seconds * SECOND[key] if key in SECOND else moved(old, names, seconds)
                for key, old in value.items()}
    if isinstance(value, list):
        return [moved(old, names, seconds) for old in value]
    return names.get(value, value) if isinstance(value, str) else value


def repeat(state, task, job, seconds):
    """Copy a finished job. Returns what it cost."""
    names = {task: job, f"q-{task}": f"q-{job}"}
    for folder, old, file in [("queue/jobs", task, "receipt.json"), ("runs", f"q-{task}", "record.json")]:
        source, target = (state / folder / name for name in (old, names[old]))
        shutil.copytree(source, target)
        path = target / file
        ended = path.stat().st_mtime - seconds
        row = moved(load(path), names, seconds)
        save(path, row)
        os.utime(path, (ended, ended))
    return row["units"]


def fill(binary, factory, jobs, days):
    """Leave that many finished jobs, one after the other over the last days."""
    spool(binary, None, "up", str(factory), "--live")
    pool = load(factory / "pool.json")
    # This is a fixed-cost reporting fixture, not a routing experiment. The
    # demo's alternative pair action costs three units and may win automatically.
    pool["resources"] = {"quick": pool["resources"]["quick"]}
    pool["actions"] = {"solo": dict(pool["actions"]["solo"], max_attempts=1)}
    pool["default"] = "solo"
    pool["groups"]["cpu"]["limit"] = 2 * jobs + 1000
    save(factory / "pool.json", pool)
    for task in TASKS:
        spool(binary, factory, "queue", "add", f"{task}/mission.json", "--id", task)
    spool(binary, factory, "queue", "work", "--live", "--learn")
    state = factory / ".spool"
    for task in TASKS:
        receipt = load(state / "queue/jobs" / task / "receipt.json")
        record = load(state / "runs" / f"q-{task}" / "record.json")
        if (receipt["status"] not in ("verified", "failed")
                or record["status"] != receipt["status"]
                or any(row["action"] != "solo" or row["units"] != 1 for row in (receipt, record))):
            raise SystemExit(f"{task}: expected a finished, one-unit solo job")
    units = sum(repeat(state, TASKS[n % len(TASKS)], f"job-{n:05}", n * days * DAY // jobs)
                for n in range(1, jobs - len(TASKS) + 1))
    ledger = load(state / "capacity.json")
    ledger["spent"]["cpu"] += units
    save(state / "capacity.json", ledger)
    counts = json.loads(spool(binary, factory, "queue", "status"))["counts"]
    if sum(counts.values()) != jobs:
        raise SystemExit(f"expected {jobs} finished jobs, the engine reads {counts}")


def measure(binary, factory, rounds):
    for report in REPORTS:
        spent = []
        for _ in range(rounds):
            start = time.perf_counter()
            spool(binary, factory, *report.split())
            spent.append(time.perf_counter() - start)
        print(f"{report:16}{statistics.median(spent) * 1000:6.0f} ms")


def main():
    options = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    options.add_argument("spool", type=Path)
    options.add_argument("folder", type=Path)
    options.add_argument("--jobs", type=int, default=10_000)
    options.add_argument("--days", type=int, default=90)
    options.add_argument("--rounds", type=int, default=3, help="0 times nothing")
    args = options.parse_args()
    binary, factory = args.spool.resolve(), args.folder.resolve()
    if not factory.exists():
        fill(binary, factory, args.jobs, args.days)
    if args.rounds:
        measure(binary, factory, args.rounds)


if __name__ == "__main__":
    main()
