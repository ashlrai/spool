"""Run a local file handoff with Python 3.9+, Git and Spool.

Run python3 examples/proposals.py with spool on PATH or set SPOOL_BIN.
The temporary factory disappears on exit. Its verified patch is in stdout JSON.
"""

from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def write(path, value):
    path.write_bytes(json.dumps(value, indent=2).encode("utf-8"))


def contribute(request_file, return_file):
    """This side of the exchange needs only the request, without a checkout or Spool."""
    task = json.loads(request_file.read_bytes())
    require(task["writable"] == ["slots.py"], "Unexpected edit scope")
    code = task["files"]["slots.py"].replace("total + busy", "total - busy")
    write(return_file, {"version": 1, "request_sha256": task["request_sha256"],
                        "edits": {"slots.py": code}})


def run(spool, root):
    env = {k: os.environ[k] for k in ("PATH", "SYSTEMROOT", "TMP", "TEMP", "TMPDIR") if k in os.environ}

    def cli(*args):
        return json.loads(subprocess.check_output(
            [spool, *args], cwd=root, env=env, stdin=subprocess.DEVNULL, timeout=60
        ))

    # The offline starter's trusted verifier compares bytes on disposable
    # copies. It never imports or executes the proposed Python file.
    kit = cli("init", "factory")
    factory = Path(kit["directory"])
    source = factory / "slots.py"
    original = source.read_bytes()
    check = factory / "check.py"
    check_hash = sha256(check.read_bytes()).hexdigest()
    verifier = [sys.executable, "-I", "-S", "-B", str(check)]
    mission = Path(kit["mission"])
    spec = json.loads(mission.read_bytes())
    write(mission, dict(spec, verify=verifier))
    team = ["--pool", kit["pool"], "team", "--expect-pool", kit["pool_sha256"]]
    ready = cli(*team, "init", "--share-all")
    cli(*team, "add-client", "--id", "peer", "--revision", str(ready["revision"]))

    def proposal(*args):
        return cli(*team, "proposal", *args)

    target = ["--id", "slots", "--agent", "peer"]
    offer = ["offer", mission, *target]
    preview = proposal(*offer)
    task = preview["request"]
    require(set(task) == {"version", "agent", "id", "role", "goal", "files", "writable", "request_sha256"}
            and task["files"] == {"slots.py": original.decode("utf-8")}
            and task["writable"] == ["slots.py"] and task["agent"] == "peer",
            "Unexpected source or recipient")
    proposal(*offer, "--expect", preview["offer_sha256"])
    request = proposal("request", *target)
    require(request == task, "The reviewed request changed")
    outgoing, incoming = root / "request.json", root / "return.json"
    write(outgoing, request)
    contribute(outgoing, incoming)
    submitted = proposal("submit", *target, "--file", incoming)

    # Back on the operator's machine, review before running the verifier.
    # For this fixed example we know the entire correct candidate.
    review = proposal("review", "--id", "slots")
    expected = {"slots.py": "def free_slots(total, busy):\n    return max(0, total - busy)\n"}
    candidate = json.dumps(expected, separators=(",", ":")).encode("utf-8")
    require(review["submission_sha256"] == submitted["submission_sha256"]
            and review["candidate_sha256"] == sha256(candidate).hexdigest()
            and review["verify"] == verifier and not review["guards"]
            and list(review["verify_files"].values()) == [check_hash],
            "Unexpected candidate or verifier")
    pin = ["--id", "slots", "--expect", review["review_sha256"]]
    verified = proposal("verify", *pin)
    require(verified["status"] == "verified", "The candidate failed verification")
    export = proposal("patch", *pin)
    patch = export["patch"].encode("utf-8")
    require(export["patch"] == review["patch"] and sha256(patch).hexdigest() == export["patch_sha256"],
            "Patch differs from the reviewed change")
    closed = proposal("close", "--id", "slots", "--expect", verified["close_sha256"])
    final = source.read_bytes()
    require(closed["status"] == "closed" and final == original, "Closure or source check failed")
    return dict(export, status=verified["status"], assignment=closed["status"],
                source_before_sha256=sha256(original).hexdigest(), source_after_sha256=sha256(final).hexdigest())


if __name__ == "__main__":
    binary = shutil.which(os.environ.get("SPOOL_BIN", "spool"))
    require(binary, "Install Spool or set SPOOL_BIN to its executable.")
    require(shutil.which("git"), "Install Git and put it on PATH to export the patch.")
    with TemporaryDirectory(prefix="Spool proposal ") as folder:
        report = run(Path(binary).resolve(), Path(folder).resolve())
    print(json.dumps(report, indent=2))
