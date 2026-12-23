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
SPOOL = Path("target/debug/spool.exe" if os.name == "nt" else "target/debug/spool").resolve()


def targets(names):
    return [part for name in names for part in ("--test", name)]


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
        ("check-stop", ([*python, "tests/windows.py", "check-stop"], ".")),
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
    elif "smoke" in jobs or "proposals" in jobs or "check-stop" in jobs:
        subprocess.run(["cargo", "build", "--bin", "spool", "--locked"], check=True)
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


def alive(pid):
    """Whether this process is still running."""
    if os.name == "nt":
        import ctypes
        handle = ctypes.windll.kernel32.OpenProcess(0x1000, False, pid)
        if not handle:
            return False
        code = ctypes.c_ulong()
        ctypes.windll.kernel32.GetExitCodeProcess(handle, ctypes.byref(code))
        ctypes.windll.kernel32.CloseHandle(handle)
        return code.value == 259
    try:
        os.kill(pid, 0)
        return True
    except OSError:
        return False


def check_stop():
    """A job object ends what a check started when Spool is ended."""
    import tempfile
    root = Path(tempfile.mkdtemp())
    app = root / "app"
    app.mkdir()
    leader, child = root / "leader.pid", root / "child.pid"
    (app / "hold.py").write_text(
        "import os, subprocess, sys, time\n"
        f"open(r'{leader}', 'w').write(str(os.getpid()))\n"
        "c = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\n"
        f"open(r'{child}', 'w').write(str(c.pid))\n"
        "time.sleep(60)\n"
    )
    plan = {"version": 1, "groups": [{"id": "hold", "run": [sys.executable, "hold.py"], "needs": ["hold.py"], "seconds": 60}]}
    (app / "checks.json").write_text(json.dumps(plan))
    git = ["git", "-c", "user.name=Op", "-c", "user.email=op@localhost", "-c", "commit.gpgsign=false"]
    subprocess.run(["git", "init", "-q"], cwd=app, check=True)
    subprocess.run(["git", "add", "-A"], cwd=app, check=True)
    subprocess.run([*git, "commit", "-qm", "Start"], cwd=app, check=True)
    env = dict(os.environ, XDG_CACHE_HOME=str(root / "cache"), LOCALAPPDATA=str(root / "cache"))
    spool = subprocess.Popen([str(SPOOL), "check", "--jobs", "1"], cwd=app, env=env)
    began = time.monotonic()
    while time.monotonic() - began < 15 and not (leader.exists() and child.exists()):
        time.sleep(0.05)
    if not (leader.exists() and child.exists()):
        spool.kill()
        raise SystemExit("the check did not start")
    ids = [int(leader.read_text()), int(child.read_text())]
    spool.terminate()
    try:
        spool.wait(timeout=5)
    except subprocess.TimeoutExpired:
        spool.kill()
        raise SystemExit("Spool is still running")
    began = time.monotonic()
    while time.monotonic() - began < 2 and any(alive(pid) for pid in ids):
        time.sleep(0.05)
    left = [pid for pid in ids if alive(pid)]
    if left:
        for pid in left:
            try:
                os.kill(pid, 9)
            except OSError:
                pass
        raise SystemExit("a check is still running")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["check-stop"]:
        sys.exit(check_stop())
    sys.exit(main(*map(int, sys.argv[1].split("/"))) if sys.argv[1:] else main())
