"""Synthetic fleet for the native bridge tests. Never calls a provider."""
import json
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
    print(json.dumps({
        "version": 1, "observed_at": now,
        "windows": {
            k: {"remaining_bps": v, "reset_at": sampled + seconds}
            for k, (v, seconds) in windows.items()
        },
    }))
elif mode in ("verify", "guard"):
    if Path("value.txt").read_text(encoding="utf-8") != "after\n":
        sys.exit(1)
elif "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
else:
    request = json.load(sys.stdin)
    with (root / "goals").open("a", encoding="utf-8") as log:
        print(json.dumps([mode, request["role"], request["goal"]]), file=log)
    if (root / "hold").exists():
        # Keep one call open while a test acts on the running job.
        (root / "holding").touch()
        deadline = time.monotonic() + 10
        while (root / "hold").exists() and time.monotonic() < deadline:
            time.sleep(0.02)
    if "answer.json" in request["files"]:
        reply = {
            "answer": "The local worker can take the next job. Review its patch after both checks pass.",
            "action": "queue",
        }
        if (root / "answer.md").exists():
            reply["answer"] = (root / "answer.md").read_text(encoding="utf-8")
        changes = {"answer.json": json.dumps(reply)}
    elif (root / "wrong-first").exists() and not request["feedback"]:
        changes = {"value.txt": "wrong\n"}
    else:
        changes = {"value.txt": "after\n"}
    print(json.dumps({"brief": "Prepared a test change.", "edits": changes}))
