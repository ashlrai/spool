"""Run the installed CLI against local fixtures, including with Python -O.

No provider, account, browser session or pre-existing pool is needed. The only
live probes go to the embedded search worker and Python rules from spool up.
"""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

CHECK = """from pathlib import Path
import sys
before = Path(sys.argv[1]).read_bytes()
if Path("solution.py").read_bytes() == before.replace(b"total + busy", b"total - busy"):
    sys.exit(0)
print("wrong count")
sys.exit(1)
"""


def require(ok, message):
    if not ok:
        raise ValueError(message)


def verify(binary, root):
    # As in newest::ask, a check must not start detached upkeep. It can write
    # the pool's inventory after the last command exits.
    env = dict(os.environ, SPOOL_FROM_APP="1")

    def raw(*args):
        result = subprocess.run(
            [binary, *args], cwd=root, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=180
        )
        if result.returncode:
            raise RuntimeError(f"{args} exited {result.returncode}: {result.stderr[:800]!r}")
        return result.stdout

    def spool(*args):
        return json.loads(raw(*args))

    # Include spaces, punctuation and non-ASCII characters in real command
    # paths. A silent fallback to a shell would mishandle these names.
    starter = spool("init", "Pat's pool & β", "--track", "codex,agy")
    require(starter["contacted"] is False and not starter["enabled"], "init contacted a worker")
    info = spool("--pool", starter["pool"], "status")
    require(info["pool_sha256"] == starter["pool_sha256"], "starter revision changed")
    require(info["dispatched"] is False and not info["pending_reservations"], "unexpected work")
    cmd = json.loads(Path(starter["mission"]).read_bytes())["verify"]
    require(cmd[0] == ("python" if os.name == "nt" else "python3"), "wrong local interpreter")

    # This challenge costs one deterministic local search. Re-submission,
    # dashboard polling, pausing and resuming must preserve that single debit.
    challenge = "alias-1"
    demo = spool("community", "demo", challenge)
    first, second = demo["evidence"]["before"]
    require(first == 1 and second >= 1, "unexpected control")
    require(demo["evidence"]["after"] == [1, second + 1], "unexpected answer")
    prepared = spool("community", "prepare", challenge, "Practice mission", "--practice")
    require(prepared["offline"] and prepared["practice"], "expected local search")
    pool = ["--pool", prepared["pool"]]
    mission, job = prepared["mission"], prepared["job"]
    queue = [*pool, "queue"]
    identity = spool(*queue, "inspect", mission)
    submit = [*queue, "add", mission, "--id", job]
    for field in ["input", "pool", "definition"]:
        submit.extend([f"--expect-{field}", identity[f"{field}_sha256"]])
    require(spool(*submit)["status"] == "queued", "job was not queued")
    require(spool(*submit)["duplicate"] is True, "duplicate submission accepted twice")
    require(spool(*queue, "pause")["paused"] is True, "pause failed")
    require(spool(*pool, "status")["queue"]["paused"] is True, "pause did not persist")
    require(spool(*queue, "resume")["paused"] is False, "resume failed")
    report = spool(*queue, "work", "--learn", "--live")
    require(report["counts"] == {"verified": 1} and report["units"] == 1, "wrong charge")
    overview = spool(*pool, "status", "--jobs")
    (entry,) = overview["queue"]["jobs"]
    require(entry["status"] == "verified" and entry["id"] == job, "missing job")
    require(entry["evidence_recorded"] and not entry["pending"], "unsettled evidence")
    require(overview["pending_reservations"] == 0, "outstanding charge")
    require(raw(*queue, "patch", job).startswith(b"diff --git "), "missing Git patch")
    edits = spool(*queue, "patch", job, "--json")["edits"]
    require(list(edits) == [f"case-{challenge}.json"], "unexpected patch")
    case = spool(*pool, "community", "export", job, "--out", "case.json")
    require(case == demo == spool("community", "check", "case.json"), "replay mismatch")
    require(json.loads(next(iter(edits.values()))) == case["values"], "wrong verified edit")

    # Also exercise a second process tree, the learned planner and Git's
    # disposable round-trip. Python rules and their data ship in the CLI.
    result = spool("up", "Demo with spaces", "--live")
    require(result["status"] == "verified" and result["promoted"] is True, "demo failed")
    directory = Path(result["directory"])
    pool = ["--pool", directory / "pool.json"]
    record = spool(*pool, "status", "next")
    require(record["status"] == "verified" and not record["pending"], "demo did not settle")
    require(record["candidate_sha256"] == result["next"]["candidate_sha256"], "candidate drift")
    trace = [json.loads(line) for line in raw(*pool, "trace", "next").splitlines()]
    require(any(row["event"] == "check" for row in trace), "no verification in trace")
    patch = raw(*pool, "patch", directory / "next" / "mission.json", "--id", "next")
    require(patch.startswith(b"diff --git a/solution.py b/solution.py"), "missing demo patch")
    # Connect the demo's local rule to a separate project. Both the checker
    # and its read-only source argument must survive path rewriting and spaces.
    project = Path(starter["directory"])
    original = (project / "slots.py").read_bytes()
    (project / "solution.py").write_bytes(original)
    (project / "check slots.py").write_bytes(CHECK.encode())
    repair = [
        *pool, "queue", "repair", "--root", project, "--write", "solution.py",
        "--pin", "check slots.py", "--pin", "slots.py", "--failure-line", "wrong count",
        "--resource", "quick", "--budget", "1", "--goal", "Fix free slots.",
    ]
    check = ["--", cmd[0], "-I", "-S", "check slots.py", "slots.py"]
    preview = spool(*repair, *check)
    require(preview["state"] == "finding" and not preview["granted_units"], "repair preview")
    submitted = spool(*repair, "--submit", preview["job"], *check)
    require(submitted["state"] == "queued" and submitted["granted_units"] == 1, "repair grant")
    done = spool(*pool, "queue", "work", "--live", "--learn")
    require(done["counts"] == {"verified": 1} and done["units"] == 1, "repair failed")
    edits = spool(*pool, "queue", "patch", preview["job"], "--json")["edits"]
    require(edits["solution.py"].encode() == original.replace(b"total + busy", b"total - busy"),
            "wrong replacement")
    require((project / "solution.py").read_bytes() == original, "repair edited the source")
    return raw("--version").decode().strip()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="spool smoke ") as directory:
        version = verify(args.binary.resolve(strict=True), Path(directory))
    print(f"{version} passed starter, queue, community, demo and repair checks")
