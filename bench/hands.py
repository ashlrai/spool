"""Measure scripted window steps against a local Hands fixture."""

import argparse
import json
from pathlib import Path
import re
import subprocess
import tempfile
import time

WORKLOAD = Path(__file__).with_name("hands-shop.json")
ARITY = {"see": (0, 1), "press": (1, 2), "type": (2,), "wait": (1,)}


def words(value, *, options=False):
    return isinstance(value, list) and all(
        isinstance(word, str) and word and "\0" not in word
        and (options or not word.startswith("-"))
        for word in value
    )


def load(path):
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, list) or not data:
        raise ValueError("expected a nonempty list of jobs")
    seen = set()
    for job in data:
        if not isinstance(job, dict) or set(job) != {"id", "steps"}:
            raise ValueError("expected a job with id and steps")
        name, steps = job["id"], job["steps"]
        if not isinstance(name, str) or not re.fullmatch(r"[a-z0-9][a-z0-9-]*", name) or name in seen:
            raise ValueError("expected unique job ids")
        seen.add(name)
        if not isinstance(steps, list) or not steps:
            raise ValueError(f"{name}: expected at least one step")
        for step in steps:
            if not isinstance(step, dict) or set(step) != {"args", "contains"}:
                raise ValueError(f"{name}: expected step args and contains")
            args, expected = step["args"], step["contains"]
            if not words(args) or not args or len(args) - 1 not in ARITY.get(args[0], ()):
                raise ValueError(f"{name}: expected see, press, type or wait with fixture arguments")
            if not words(expected, options=True) or not expected:
                raise ValueError(f"{name}: expected nonempty observations")
    return data


def measure(jobs, call):
    results = []
    for job in jobs:
        steps = []
        try:
            opening, _ = call(["open"])
            if opening == "ok":
                for step in job["steps"]:
                    args = step["args"]
                    start = time.perf_counter_ns()
                    outcome, text = call(args)
                    elapsed = time.perf_counter_ns() - start
                    if outcome == "ok" and not all(item in text for item in step["contains"]):
                        outcome = "missing_observation"
                    steps.append({
                        "verb": args[0], "outcome": outcome,
                        "ms": elapsed / 1_000_000, "under_500_ms": elapsed < 500_000_000,
                    })
                    if outcome != "ok":
                        break
        finally:
            closing, _ = call(["close"])
        passed = opening == closing == "ok" and all(s["outcome"] == "ok" for s in steps)
        results.append({"id": job["id"], "open": opening, "close": closing,
                        "passed": passed, "steps": steps})
    return {"jobs": results, "passed": sum(result["passed"] for result in results)}


def run(spool, fixture, jobs):
    with tempfile.TemporaryDirectory(prefix="spool-hands-bench-") as scratch:
        pool = Path(scratch) / "pool.json"
        pool.write_text(json.dumps({
            "version": 1, "default": "fixture",
            "groups": {"fixture": {"billing": "local", "slots": 1, "limit": 1}},
            "resources": {"fixture": {"group": "fixture", "units": 1, "context_bytes": 8192,
                                      "command": ["unused"], "apps": [fixture.name]}},
            "actions": {"fixture": {"writer": "fixture"}},
        }), encoding="utf-8")
        command = [str(spool), "--pool", str(pool), "hands", "--worker", "fixture",
                   "--in", str(fixture.parent)]

        def call(args):
            verb, *rest = args
            try:
                reply = subprocess.run([*command, verb, fixture.stem, *rest], cwd=scratch,
                                       stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                       stderr=subprocess.DEVNULL, encoding="utf-8",
                                       errors="replace", timeout=60, check=False)
            except subprocess.TimeoutExpired:
                return "timeout", ""
            except OSError:
                return "spool_unavailable", ""
            return ("ok", reply.stdout) if reply.returncode == 0 else ("command_failed", "")

        return measure(jobs, call)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("spool", type=Path, help="path to the Spool executable")
    parser.add_argument("fixture", type=Path, help="built, disposable .app fixture; never removed")
    parser.add_argument("--workload", type=Path, default=WORKLOAD)
    args = parser.parse_args()
    try:
        jobs = load(args.workload)
        fixture = args.fixture.resolve(strict=True)
        if args.fixture.is_symlink() or fixture.suffix != ".app" or not fixture.is_dir():
            raise ValueError("expected a built .app fixture directory, not a symlink")
        spool = args.spool.resolve(strict=True)
        report = run(spool, fixture, jobs)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(json.dumps(report))
    return 0 if report["passed"] == len(jobs) else 1


if __name__ == "__main__":
    raise SystemExit(main())
