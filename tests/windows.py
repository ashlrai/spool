#!/usr/bin/env python3
"""Everything Spool can check on Windows: one build, then all of it at once.
`2/3` runs the second third.

Other test files still depend on Unix signals, shell programs or file modes.
"""
from concurrent.futures import ThreadPoolExecutor, as_completed
import json
import os
from pathlib import Path
import subprocess
import sys
import time

# Slowest checks first so round-robin sharding balances wall time across runners.
TESTS = ("community team_work lead declined models bus overview team_cases mcp inventory proposal"
         " analytics grants init_devin peer repair schema slack").split()
ADAPTERS = "windows access cloud_inventory storage context_import team_mcp slack_bus grokbot".split()
SPOOL = Path("target/debug/spool.exe").resolve()
FAIL_PREFIXES = ("not ok ", "FAIL: ", "ERROR: ", "--- FAIL: ", "FAILED ", "error: ", "error[")


def targets(names):
    return [part for name in names for part in ("--test", name)]


def failure_excerpt(text, most=30):
    lines = text.splitlines()
    if not lines:
        return ""
    last = max(0, len(lines) - most)
    start = next(
        (i for i, line in enumerate(lines)
         if line.strip().startswith(FAIL_PREFIXES)
         or line.strip().endswith(" FAILED")
         or " panicked at " in line),
        last,
    )
    return "\n".join(lines[start:start + most])


def display_command(name, job):
    argv, cwd = job
    if cwd == "adapters" and name.startswith("adapters/"):
        adapter = name.split("/", 1)[1]
        return f"python -B -m unittest discover -s adapters -p test_{adapter}.py"
    parts = [
        "python" if arg == sys.executable else ("target/debug/spool.exe" if arg == str(SPOOL) else arg)
        for arg in argv
    ]
    return " ".join(parts)


def main(part=1, parts=1):
    python = [sys.executable, "-I", "-S", "-O"]
    ordered = [
        ("release", ([*python, "-m", "unittest", "discover", "-s", "release"], ".")),
        ("community", ([sys.executable, "-B", "tests/rust.py", "run", "community"], ".")),
        ("team_work", ([sys.executable, "-B", "tests/rust.py", "run", "team_work"], ".")),
        ("spool", ([sys.executable, "-B", "tests/rust.py", "run", "spool"], ".")),
        ("lead", ([sys.executable, "-B", "tests/rust.py", "run", "lead"], ".")),
        ("lint", (["cargo", "clippy", "--locked", "--bin", "spool", *targets(TESTS), "--", "-D", "warnings"], ".")),
        ("declined", ([sys.executable, "-B", "tests/rust.py", "run", "declined"], ".")),
        ("models", ([sys.executable, "-B", "tests/rust.py", "run", "models"], ".")),
        ("smoke", ([*python, "tests/platform_smoke.py", str(SPOOL)], ".")),
        ("proposals", ([*python, "examples/proposals.py"], ".")),
    ]
    seen = {name for name, _ in ordered}
    for name in TESTS:
        if name not in seen:
            ordered.append((name, ([sys.executable, "-B", "tests/rust.py", "run", name], ".")))
    for name in ADAPTERS:
        ordered.append((f"adapters/{name}", ([sys.executable, "-m", "unittest", f"test_{name}"], "adapters")))
    jobs = dict(ordered[part - 1::parts])
    own = targets(name for name in TESTS if name in jobs)
    build_args = ["--bin", "spool", *own] if ("spool" in jobs or own) else []
    if build_args:
        subprocess.run([sys.executable, "-B", "tests/rust.py", "build", *build_args], check=True)
    elif "smoke" in jobs or "proposals" in jobs:
        subprocess.run(["cargo", "build", "--bin", "spool", "--locked"], check=True)
    env = dict(os.environ, SPOOL_BIN=str(SPOOL))

    def run(job):
        began = time.monotonic()
        done = subprocess.run(job[0], cwd=job[1], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        return done.returncode, done.stdout.decode(errors="replace"), round(time.monotonic() - began, 1)

    times, failed, failed_details = {}, [], []
    with ThreadPoolExecutor(4) as pool:
        running = {pool.submit(run, job): name for name, job in jobs.items()}
        for future in as_completed(running):
            name = running[future]
            code, said, times[name] = future.result()
            if code:
                failed.append(name)
                failed_details.append({
                    "id": name,
                    "first": failure_excerpt(said),
                    "command": display_command(name, jobs[name]),
                })
                print(f"::group::{name} failed\n{said}\n::endgroup::", flush=True)
    report_path = os.environ.get("SPOOL_CHECK_REPORT")
    if report_path and failed_details:
        report = {
            "version": 1,
            "status": "failed",
            "job": os.environ.get("SPOOL_CHECK_JOB", f"Windows {part}"),
            "checks": len(jobs),
            "failed": failed_details,
        }
        Path(report_path).write_text(json.dumps(report, indent=2), encoding="utf-8")
    slowest = sorted(times.items(), key=lambda row: -row[1])[:5]
    print(json.dumps(dict(checks=len(jobs), failed=failed, slowest=slowest)))
    return bool(failed)


if __name__ == "__main__":
    sys.exit(main(*map(int, sys.argv[1].split("/"))) if sys.argv[1:] else main())
