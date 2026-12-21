"""Compare offline retry routes with learning off and on. Usage: recovery.py SPOOL"""

import json
import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

# Each quota leaves a fractional call. A rounds up, B counts whole calls.
# The first two jobs teach the rule. The last has only two attempts.
CASES = [
    ("train-week", 100, 9950, 1, 3),
    ("train-month", 200, 5080, 3, 3),
    ("day", 128, 7480, 8, 3),
    ("burst", 48, 6199, 5, 3),
    ("tight", 44, 2999, 7, 2),
]
HINT = "Count only whole calls. Do not round fractional headroom up."


def expect(actual, expected):
    if actual != expected:
        raise AssertionError(f"Expected {expected!r}, got {actual!r}")


def writer(name, log, *flags):
    if "--probe" in flags:
        print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
        return
    request = json.load(sys.stdin)
    with Path(log).open("a") as calls:
        calls.write(name.upper())
    limit, bps, cost = json.loads(request["files"]["window.json"])
    numerator, divisor = limit * bps, 10000 * cost
    count = (numerator + divisor // 2) // divisor
    if name == "b":
        feedback = json.loads(request["feedback"])
        expect(feedback["stage"], "retry")
        expect(feedback["hints"], [HINT])
        expect(feedback["previous_edits"], {"calls.json": f"{count}\n"})
        count = numerator // divisor
    print(json.dumps(dict(brief="Capacity", edits={"calls.json": f"{count}\n"})))


def valid(root):
    # Independently check that the proposed calls fit but one more would not.
    limit, bps, cost = json.loads((root / "window.json").read_bytes())
    n = json.loads((root / "calls.json").read_bytes())
    step = cost * 10000
    return type(n) is int and n * step <= limit * bps < (n + 1) * step


def run(spool, root, learn):
    def cli(*args, code=0, raw=False):
        result = subprocess.run(
            [spool, *args], cwd=root, stdout=subprocess.PIPE, timeout=120
        )
        expect(result.returncode, code)
        return result.stdout if raw else json.loads(result.stdout)

    def write(name, value):
        (root / name).write_text(json.dumps(value) + "\n")

    script = str(Path(__file__).resolve())
    python = [sys.executable, "-I", "-S", "-B", script]
    log = root / "dispatches"
    pool = dict(version=1, default="a", resources={}, groups={}, actions={})
    for name in ("a", "b"):
        cmd = python + ["--writer", name, str(log)]
        pool["groups"][name] = dict(slots=1, limit=20, billing="local")
        pool["actions"][name] = dict(writer=name)
        pool["resources"][name] = dict(
            command=cmd, group=name, units=1, context_bytes=4096, probe=True
        )
    write("pool.json", pool)
    source = root / "source"
    source.mkdir()
    work = ["queue", "work", "--all-in", "--live"] + (["--learn"] if learn else [])
    mission = dict(version=1, family="capacity", root="source", timeout_ms=10000)
    mission.update(
        goal="Set calls.json to the maximum whole calls funded by window.json.",
        files=["window.json", "calls.json"],
        writable=["calls.json"],
        verify=python + ["--check"],
        verify_files=[script],
        verify_hints={"whole": HINT},
    )

    routes, results = [], []
    for job, limit, bps, cost, cap in CASES:
        write("source/window.json", [limit, bps, cost])
        write("source/calls.json", 0)
        write("mission.json", dict(mission, attempts=cap, budget=cap))
        train = job.startswith("train-")
        accelerated = learn and not train
        expected = "AB" if accelerated else ("AAB" if cap == 3 else "AA")
        status = "verified" if expected.endswith("B") else "failed"
        log.write_text("")
        add = ["queue", "add", "mission.json", "--id", job]
        expect(cli(*add)["accepted"], True)
        expect(cli(*work)["finished"], 1)
        route = log.read_text()
        expect(route, expected)
        receipt = cli("queue", "status", job)
        record = cli("status", receipt["run"], code=1 if status == "failed" else 0)
        for row in (receipt, record):
            expect((row["status"], row["units"]), (status, len(route)))
            expect(row["pending"], False)
            expect((row["action"], row["writer"]), ("a", route[-1].lower()))
        expect(bool(receipt.get("recovery_recorded")), learn and train)
        if accelerated:
            trace = cli("trace", receipt["run"], raw=True)
            events = map(json.loads, trace.splitlines())
            retry = next(e for e in events if e["event"] == "check")["detail"]["retry"]
            expect((retry["action"], retry["recoveries"]), ("b", 2))
        expect(cli(*add)["duplicate"], True)
        expect(cli(*work)["finished"], 0)
        expect(log.read_text(), route)
        if status == "verified":
            patch = cli("queue", "patch", job, raw=True)
            env = dict(PATH=os.environ["PATH"], GIT_DIR=os.devnull)
            subprocess.check_output(
                ["git", "apply", "-"], input=patch, cwd=source, env=env, timeout=30
            )
            expect(valid(source), True)
        routes.append(route)
        results.append(receipt["status"] == "verified")
    usage = cli("usage")
    expect(usage["pending"], {})
    units = sum(map(len, routes))
    expect(sum(usage["spent"].values()), units)
    held = dict(units=sum(map(len, routes[2:])), verified=sum(results[2:]))
    return dict(routes=routes, units=units, verified=sum(results), held_out=held)


if __name__ == "__main__":
    if sys.argv[1:] == ["--check"]:
        if not valid(Path.cwd()):
            print(json.dumps(dict(version=1, failed=["whole"])))
            sys.exit(1)
    elif sys.argv[1:2] == ["--writer"]:
        writer(*sys.argv[2:])
    elif len(sys.argv) == 2:
        binary = Path(sys.argv[1]).resolve(strict=True)
        with TemporaryDirectory() as first, TemporaryDirectory() as second:
            off = run(binary, Path(first).resolve(), False)
            on = run(binary, Path(second).resolve(), True)
        saved = off["units"] - on["units"]
        expect((saved, on["verified"] - off["verified"]), (2, 1))
        report = dict(without_learn=off, with_learn=on)
        print(json.dumps(dict(report, saved_dispatches=saved, replay_calls=0)))
    else:
        sys.exit("usage: python3 examples/recovery.py PATH_TO_SPOOL")
