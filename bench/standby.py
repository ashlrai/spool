"""Measure local queue takeover and handback without using any accounts."""

import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

from first_change import run_process


TARGET_SECONDS = 30
JOBS = ("interrupted", "standby", "returned")

WORKER = """
import time

started = time.monotonic_ns()

import json
from pathlib import Path
import sys

root = Path(__file__).parent
job = json.load(sys.stdin)["goal"].splitlines()[0]
mark = root / (job + ".started")
staging = root / (job + ".starting")
staging.write_text(str(started), encoding="ascii")
staging.replace(mark)
if job == "interrupted":
    deadline = time.monotonic() + 120
    while root.exists() and not (root / "release").exists() and time.monotonic() < deadline:
        time.sleep(0.01)
    sys.exit(1)
print(json.dumps(dict(brief="Fixed", edits={"code": "fixed"})))
"""


def ready(marker, deadline, primary=None):
    while True:
        try:
            return int(marker.read_text(encoding="ascii"))
        except FileNotFoundError:
            if primary is not None and primary.poll() is not None:
                raise ValueError("primary exited before the fake call started")
            if time.monotonic() >= deadline:
                return None
            time.sleep(0.01)


def elapsed(start, finish):
    return None if finish is None else (finish - start) / 1_000_000_000


def write_json(path, value):
    path.write_text(json.dumps(value), encoding="utf-8")


def scratch_environment(root):
    env = {key: os.environ[key] for key in ("PATH", "SystemRoot") if key in os.environ}
    env.update(dict.fromkeys(("HOME", "TMPDIR", "TMP", "TEMP", "USERPROFILE"), str(root)))
    env.update(XDG_CACHE_HOME=str(root / "cache"), XDG_CONFIG_HOME=str(root / "config"))
    return env


def measure(spool, control=False, automatic=False):
    executable = shutil.which(spool)
    if executable is None:
        raise ValueError("Spool executable not found")
    args = [Path(executable).absolute(), "--json", "--pool", "pool.json", "queue"]
    with tempfile.TemporaryDirectory(prefix="spool-standby-") as scratch, ExitStack() as cleanup:
        root = Path(scratch)
        cleanup.callback((root / "release").touch)
        env = scratch_environment(root)
        worker = root / "worker.py"
        worker.write_text(WORKER, encoding="utf-8")
        writers = ("primary", "reserve")
        write_json(root / "pool.json", {
            "version": 1, "default": "primary",
            "groups": {name: {"billing": "local", "slots": 2 if name == "primary" else 1,
                              "limit": 10} for name in writers},
            "resources": {name: {"group": name, "units": 1, "context_bytes": 8192,
                                 "command": [sys.executable, "-I", "-S", str(worker)]} for name in writers},
            "actions": {name: {"writer": name} for name in writers},
        })

        def command(*words, busy=False):
            out = run_process([*args, *words], root, env, 2 * TARGET_SECONDS)
            if busy and out.returncode and "another coordinator holds the lock" in out.stdout + out.stderr:
                return None
            if out.returncode or busy:
                raise ValueError(f"queue {words[0]} exited {out.returncode}: {out.stderr.strip() or out.stdout.strip()}")
            return json.loads(out.stdout)

        def add(job, resource, priority):
            place = root / job
            place.mkdir()
            (place / "code").write_text("broken", encoding="ascii")
            write_json(place / "mission.json", {
                "version": 1, "family": "repair", "goal": job, "root": ".", "files": ["code"],
                "writable": ["code"], "allow_resources": [resource], "budget": 1, "timeout_ms": 60_000,
                "verify": [sys.executable, "-I", "-S", "-c",
                           "from pathlib import Path; raise SystemExit(Path('code').read_bytes() != b'fixed')"],
            })
            command("add", f"{job}/mission.json", "--id", job, "--priority", str(priority))

        def stop_process(process):
            if process.poll() is None:
                process.kill()
            process.wait(timeout=5)

        def start_shift(role=None, timed=False):
            options = ["--coordinator", role] if role else []
            if timed:
                options.extend(["--for-seconds", str(4 * TARGET_SECONDS)])
            log = root / f"{role or 'manual'}.stderr"
            with log.open("wb") as stderr:
                process = subprocess.Popen([*args, "work", "--jobs", "1", *options], cwd=root,
                                           env=env, stdout=subprocess.DEVNULL, stderr=stderr)
            cleanup.callback(stop_process, process)
            return process, log

        def finish_shift(process, log, deadline):
            if process.wait(timeout=max(0, deadline - time.monotonic())):
                raise ValueError(log.read_text(encoding="utf-8", errors="replace"))

        add("interrupted", "primary", 9)
        add("standby", "reserve", 1)
        primary, _ = start_shift("primary" if automatic else None)
        if ready(root / "interrupted.started", time.monotonic() + TARGET_SECONDS, primary) is None:
            raise ValueError("primary did not dispatch the interrupted job")
        if control:
            command("work", "--jobs", "1", busy=True)
        if automatic:
            reserve, reserve_log = start_shift("standby", timed=True)
            deadline = time.monotonic() + TARGET_SECONDS
            while "Waiting for the queue coordinator." not in reserve_log.read_text(encoding="utf-8", errors="replace"):
                if reserve.poll() is not None or time.monotonic() >= deadline:
                    raise ValueError("standby did not wait for the primary")
                time.sleep(0.01)
        cut = time.monotonic_ns()
        stop_process(primary)
        if not control and not automatic:
            command("work", "--jobs", "1")
        standby = ready(root / "standby.started", cut / 1_000_000_000 + TARGET_SECONDS)
        handback = None
        if not control and standby is not None:
            restored = time.monotonic_ns()
            deadline = restored / 1_000_000_000 + TARGET_SECONDS
            returned, log = start_shift("primary" if automatic else None, timed=True)
            if automatic:
                finish_shift(reserve, reserve_log, deadline)
            add("returned", "primary", 1)
            handback = elapsed(restored, ready(root / "returned.started", deadline, returned))
            command("stop")
            finish_shift(returned, log, time.monotonic() + TARGET_SECONDS)

        expected = JOBS[:2] if control else JOBS
        rows = {row["id"]: row for row in command("status", "--all")["jobs"]}
        ledger = json.loads((root / ".spool/capacity.json").read_text(encoding="utf-8"))
        jobs = {}
        for job in expected:
            row = rows.get(job, {})
            record = root / f".spool/runs/q-{job}/record.json"
            events = json.loads(record.read_text(encoding="utf-8"))["events"] if record.exists() else []
            dispatches = [event for event in events if event["event"] == "dispatch"]
            jobs[job] = {
                "status": row.get("status"),
                "dispatches": len(dispatches),
                "writers": [writer for dispatch in dispatches for writer in dispatch["detail"]["workers"]],
                "pending": f"q-{job}" in ledger["pending"],
            }
        failover = elapsed(cut, standby)
        missing = [job for job, row in jobs.items() if row["status"] is None]
        unfinished = [job for job, row in jobs.items() if row["status"] not in (None, "verified")]
        duplicates = sum(max(0, row["dispatches"] - 1) for row in jobs.values())
        return {
            "version": 1, "mode": "control" if control else "automatic" if automatic else "local_rehearsal",
            "target_seconds": TARGET_SECONDS,
            "timing": "worker_start_upper_bound",
            "failover_seconds": failover, "handback_seconds": handback, "jobs": jobs,
            "missing_jobs": missing, "unfinished_jobs": unfinished, "duplicate_dispatches": duplicates,
            "completed_local_rehearsal": (not missing and not unfinished and not duplicates
                                          and all(s is not None and 0 <= s <= TARGET_SECONDS
                                                  for s in (failover, handback))),
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--spool", default="spool", help="Spool executable")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--control", action="store_true",
                      help="start the contender once before cutting the primary, with no retry")
    mode.add_argument("--automatic", action="store_true",
                      help="start the standby before the crash and let it yield to the returning primary")
    args = parser.parse_args()
    try:
        print(json.dumps(measure(args.spool, args.control, args.automatic), indent=2))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
