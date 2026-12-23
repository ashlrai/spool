#!/usr/bin/env python3
"""Everything Spool can check on Windows: one build, then all of it at once.
`2/4` runs the second quarter. `compile` only compiles and lints it, on any system, before a change lands.

Other test files still depend on Unix signals, shell programs or file modes.
"""
from concurrent.futures import ThreadPoolExecutor, as_completed
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

# Slowest checks first so round-robin sharding balances wall time across runners.
TESTS = ("community team_work lead declined bus overview team_cases mcp inventory proposal"
         " analytics grants init_devin peer repair schema slack").split()
ADAPTERS = "windows access cloud_inventory storage context_import team_mcp slack_bus".split()
RELEASES = "script install newcomer publish release source".split()
SPOOL = Path("target/debug/spool.exe" if os.name == "nt" else "target/debug/spool").resolve()
FAIL_PREFIXES = ("not ok ", "FAIL: ", "ERROR: ", "--- FAIL: ", "FAILED ", "error: ", "error[")

ENGINE_PREFIXES = ("src/", "tests/support/", "brand/", "examples/", "bench/", "desktop/public/")
ENGINE_EXACT = {"Cargo.toml", "Cargo.lock", "tests/rust.py", "tests/windows.py",
                "desktop/src/markdown.mjs", "docs/sandbox.md"}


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



def tracked_files(root=Path(".")):
    out = subprocess.run(["git", "ls-files", "-z"], cwd=root, stdout=subprocess.PIPE, check=True)
    return sorted(p for p in out.stdout.decode("utf-8").split("\0") if p and (root / p).is_file())


def needed_files(name, files):
    """Exact tracked files whose contents can affect check `name`."""
    def is_engine_common(p):
        if p in ENGINE_EXACT or p.startswith(ENGINE_PREFIXES):
            return True
        if p.startswith("adapters/") and not Path(p).name.startswith("test_"):
            return True
        if p.startswith("release/") and not Path(p).name.startswith("test_"):
            return True
        return False

    if name == "spool":
        return [p for p in files if is_engine_common(p)]
    if name in TESTS:
        own = {f"tests/{name}.rs"}
        prefix = f"tests/{name}/"
        return [p for p in files if is_engine_common(p) or p in own or p.startswith(prefix)]
    if name == "lint":
        return [p for p in files if is_engine_common(p) or p.startswith("tests/")]
    if name == "smoke":
        return [p for p in files if is_engine_common(p) or p == "tests/platform_smoke.py"]
    if name == "proposals":
        return [p for p in files if is_engine_common(p) or p == "examples/proposals.py"]
    if name.startswith("adapters/"):
        return [p for p in files if p.startswith(("adapters/", "examples/", "brand/"))
                or (p.startswith("release/") and not Path(p).name.startswith("test_"))
                or p == "tests/windows.py"]
    if name == "release/source":
        return [p for p in files if p in {"LICENSE", "Cargo.toml", "Cargo.lock", "tests/windows.py"}
                or p.startswith(("release/", "src/", "adapters/", "desktop/src-tauri/", "desktop/scripts/",
                                 "desktop/src/", "desktop/public/", ".github/"))
                or (p.startswith("desktop/") and "/" not in p[len("desktop/"):])]
    if name.startswith("release/"):
        return [p for p in files if p in {"LICENSE", "Cargo.toml", "Cargo.lock", "tests/windows.py",
                                          "docs/releases.md", "docs/signing.md"}
                or p.startswith(("release/", "site/install.", ".github/", "tests/", "Formula/"))
                and not p.endswith(".rs")]
    return files


def tool_signature():
    parts = [sys.platform, sys.version.split()[0]]
    for argv in (["rustc", "--version"], ["cargo", "clippy", "--version"]):
        out = subprocess.run(argv, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        parts.append(out.stdout.decode(errors="replace").strip())
    return "|".join(parts)


def check_key(name, paths, root, file_hashes, tools_sig):
    h = hashlib.sha256()
    h.update(f"v1\0{name}\0{tools_sig}\0".encode("utf-8"))
    for rel in paths:
        digest = file_hashes.get(rel)
        if digest is None:
            digest = hashlib.sha256((root / rel).read_bytes()).hexdigest()
            file_hashes[rel] = digest
        h.update(f"{rel}\0{digest}\0".encode("utf-8"))
    return h.hexdigest()


def build_jobs():
    python = [sys.executable, "-I", "-S", "-O"]
    ordered = [
        ("release/script", ([*python, "-m", "unittest", "discover", "-s", "release", "-p", "test_script.py"], ".")),
        ("community", ([sys.executable, "-B", "tests/rust.py", "run", "community"], ".")),
        ("team_work", ([sys.executable, "-B", "tests/rust.py", "run", "team_work"], ".")),
        ("spool", ([sys.executable, "-B", "tests/rust.py", "run", "spool"], ".")),
        ("lead", ([sys.executable, "-B", "tests/rust.py", "run", "lead"], ".")),
        ("lint", (["cargo", "clippy", "--locked", "--bin", "spool", *targets(TESTS), "--", "-D", "warnings"], ".")),
        ("declined", ([sys.executable, "-B", "tests/rust.py", "run", "declined"], ".")),
        ("smoke", ([*python, "tests/platform_smoke.py", str(SPOOL)], ".")),
        ("proposals", ([*python, "examples/proposals.py"], ".")),
        ("check-stop", ([*python, "tests/windows.py", "check-stop"], ".")),
    ]
    seen = {name for name, _ in ordered}
    for name in RELEASES:
        key = f"release/{name}"
        if key not in seen:
            ordered.append((key, ([*python, "-m", "unittest", "discover", "-s", "release", "-p", f"test_{name}.py"], ".")))
    for name in TESTS:
        if name not in seen:
            ordered.append((name, ([sys.executable, "-B", "tests/rust.py", "run", name], ".")))
    for name in ADAPTERS:
        ordered.append((f"adapters/{name}", ([sys.executable, "-m", "unittest", f"test_{name}"], "adapters")))
    return ordered


def main(part=1, parts=1):
    ordered = build_jobs()
    jobs = dict(ordered[part - 1::parts])
    mem_env = os.environ.get("SPOOL_WINDOWS_MEMORY", "").strip()
    memory = Path(mem_env) if mem_env else None
    keys = {}
    known = 0
    if memory is not None:
        memory.mkdir(parents=True, exist_ok=True)
        root = Path(".")
        files = tracked_files(root)
        file_hashes = {}
        tools_sig = tool_signature()
        todo = {}
        for name, job in jobs.items():
            k = check_key(name, needed_files(name, files), root, file_hashes, tools_sig)
            keys[name] = k
            if (memory / k).exists():
                known += 1
            else:
                todo[name] = job
        jobs = todo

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

    times, failed, failed_details = {}, [], []
    if jobs:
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
                elif memory is not None and name in keys:
                    (memory / keys[name]).write_text(f"{name}\n", encoding="utf-8")
    report_path = os.environ.get("SPOOL_CHECK_REPORT")
    if report_path and failed_details:
        report = {
            "version": 1,
            "status": "failed",
            "job": os.environ.get("SPOOL_CHECK_JOB", f"Windows {part}"),
            "checks": known + len(jobs),
            "failed": failed_details,
        }
        Path(report_path).write_text(json.dumps(report, indent=2), encoding="utf-8")
    slowest = sorted(times.items(), key=lambda row: -row[1])[:5]
    print(json.dumps(dict(checks=known + len(jobs), known=known, ran=len(jobs), failed=failed, slowest=slowest)))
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
    if sys.argv[1:2] == ["compile"]:
        sys.exit(subprocess.run(["cargo", "clippy", "--locked", "--profile", "test", "--target", "x86_64-pc-windows-gnu",
                                 "--bin", "spool", *targets(TESTS), *sys.argv[2:], "--", "-D", "warnings"]).returncode)
    if sys.argv[1:] == ["check-stop"]:
        sys.exit(check_stop())
    sys.exit(main(*map(int, sys.argv[1].split("/"))) if sys.argv[1:] else main())
