"""Synthetic fleet for the native bridge tests. Never calls a provider."""
import json
import os
from pathlib import Path
import sys
import time

root = Path(sys.argv[1])
mode = sys.argv[2]
with (root / "events").open("a", encoding="utf-8") as report:
    print(mode, "probe" if "--probe" in sys.argv else "run", file=report)

if mode == "meter":
    now = int(time.time())
    sampled = int((root / "pool.json").stat().st_mtime)
    windows = {
        "claude-week": (2800, 97200),
        "google-week": (750, 23000),
        "codex-primary": (5700, 234000),
        "fable": (3800, 97200),
    }
    lists, left = root / "models.json", root / "left.json"
    for name, bps in json.loads(left.read_text(encoding="utf-8")).items() if left.exists() else ():
        windows[name] = (bps, windows[name][1])
    print(json.dumps({
        "version": 1, "observed_at": now,
        "models": json.loads(lists.read_text(encoding="utf-8")) if lists.exists() else {},
        "windows": {
            k: {"remaining_bps": v, "reset_at": sampled + seconds}
            for k, (v, seconds) in windows.items()
        },
    }))
elif mode in ("verify", "guard"):
    if Path("value.txt").read_text(encoding="utf-8").split("\n")[0] != "after":
        sys.exit(1)
elif "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
else:
    request = json.load(sys.stdin)
    with (root / "goals").open("a", encoding="utf-8") as log:
        print(json.dumps([mode, request["role"], request["goal"]]), file=log)
    if (root / "story").exists() and os.environ.get("LC_SPOOL_TRACE") == "1":
        started = time.monotonic()
        number = 0
        hold = root / ("hold-again" if request["feedback"] else "hold")

        def step(kind, seconds, **more):
            """One step for the trace, told when it starts and when it ends."""
            global number
            number += 1
            row = dict(n=number, kind=kind, at=int((time.monotonic() - started) * 1000))
            print(json.dumps(row | more | {"failed": False}), file=sys.stderr, flush=True)
            time.sleep(seconds)
            while kind == "testing" and hold.exists():
                (root / "holding").touch()
                time.sleep(0.02)
            row["end"] = int((time.monotonic() - started) * 1000)
            print(json.dumps(row | more), file=sys.stderr, flush=True)

        step("waiting", 0.08)
        step("thinking", 0.12)
        for _ in range(3):
            step("reading", 0.02, target="value.txt")
        step("testing", 0.1, target="python3 unittest", failed=True)
        step("editing", 0.03, target="value.txt")
        step("testing", 0.1, target="python3 unittest", failed=not request["feedback"])
        step("replying", 0.06, tokens=1204)
    if (root / "crash").exists():
        # Only this call, so the next one can do the job.
        (root / "crash").unlink()
        sys.exit(3)
    if (root / "stopped").exists():
        # It surely ended without an answer, so the job waits.
        print(json.dumps(dict(version=1, status="worker_stopped")))
        sys.exit(68)
    if (root / "hold").exists():
        # Keep one call open while a test acts on the running job.
        (root / "holding").touch()
        deadline = time.monotonic() + 60
        while (root / "hold").exists() and time.monotonic() < deadline:
            time.sleep(0.02)
    asks = root / "asks"
    if "answer.json" in request["files"] and asks.exists() and not request["feedback"]:
        # A leader that looks something up first.
        ask = json.dumps({"ask": json.loads(asks.read_text(encoding="utf-8"))})
        print(json.dumps({"brief": "", "edits": {"answer.json": ask}}))
        sys.exit(0)
    says, told = root / "says", 0
    while says.exists() and os.environ.get("LC_SPOOL_TEXT") == "1":
        # A test writes here what the model says next, and at last "done".
        *rows, _ = says.read_text(encoding="utf-8").split("\n")
        for row in rows[told:]:
            print(row, file=sys.stderr, flush=True)
        told = len(rows)
        if "done" in rows:
            break
        time.sleep(0.02)
    if "answer.json" in request["files"]:
        reply = {
            "answer": "The local worker can take the next job. Review its patch after both checks pass.",
            "action": "queue",
        }
        if (root / "answer.md").exists():
            reply["answer"] = (root / "answer.md").read_text(encoding="utf-8")
        if (root / "steps").exists():
            reply["do"] = json.loads((root / "steps").read_text(encoding="utf-8"))
        changes = {"answer.json": json.dumps(reply)}
    elif (root / "wrong-first").exists() and not request["feedback"]:
        changes = {"value.txt": "wrong\n"}
    elif "second line" in request["goal"]:
        changes = {"value.txt": "after\nsecond\n"}
    else:
        changes = {"value.txt": "after\n"}
    print(json.dumps({"brief": "Prepared a test change.", "edits": changes}))
