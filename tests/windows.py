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

TESTS = ("analytics bus community declined grants init_devin inventory lead mcp models overview peer"
         " proposal repair schema slack team_cases team_work").split()
ADAPTERS = "windows access cloud_inventory storage context_import team_mcp slack_bus grokbot".split()
SPOOL = Path("target/debug/spool.exe").resolve()


def targets(names):
    return [part for name in names for part in ("--test", name)]


def main(part=1, parts=1):
    python = [sys.executable, "-I", "-S", "-O"]
    jobs = {name: ([sys.executable, "-B", "tests/rust.py", "run", name], ".") for name in ("spool", *TESTS)}
    jobs.update({f"adapters/{n}": ([sys.executable, "-m", "unittest", f"test_{n}"], "adapters") for n in ADAPTERS})
    jobs.update({
        "lint": (["cargo", "clippy", "--locked", "--bin", "spool", *targets(TESTS), "--", "-D", "warnings"], "."),
        "release": ([*python, "-m", "unittest", "discover", "-s", "release"], "."),
        "smoke": ([*python, "tests/platform_smoke.py", str(SPOOL)], "."),
        "proposals": ([*python, "examples/proposals.py"], "."),
    })
    jobs = dict(list(jobs.items())[part - 1::parts])
    own = targets(name for name in TESTS if name in jobs)
    subprocess.run([sys.executable, "-B", "tests/rust.py", "build", "--bin", "spool", *own], check=True)
    env = dict(os.environ, SPOOL_BIN=str(SPOOL))

    def run(job):
        began = time.monotonic()
        done = subprocess.run(job[0], cwd=job[1], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        return done.returncode, done.stdout.decode(errors="replace"), round(time.monotonic() - began, 1)

    times, failed = {}, []
    with ThreadPoolExecutor(4) as pool:
        running = {pool.submit(run, job): name for name, job in jobs.items()}
        for future in as_completed(running):
            name = running[future]
            code, said, times[name] = future.result()
            if code:
                failed.append(name)
                print(f"::group::{name} failed\n{said}\n::endgroup::", flush=True)
    slowest = sorted(times.items(), key=lambda row: -row[1])[:5]
    print(json.dumps(dict(checks=len(jobs), failed=failed, slowest=slowest)))
    return bool(failed)


if __name__ == "__main__":
    sys.exit(main(*map(int, sys.argv[1].split("/"))) if sys.argv[1:] else main())
