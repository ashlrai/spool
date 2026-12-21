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
    if "answer.json" in request["files"]:
        reply = {
            "answer": "The local worker can take the next job. Review its patch after both checks pass.",
            "action": "queue",
        }
        changes = {"answer.json": json.dumps(reply)}
    else:
        changes = {"value.txt": "after\n"}
    print(json.dumps({"brief": "Prepared a test change.", "edits": changes}))
