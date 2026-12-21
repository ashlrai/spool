"""Prepare one independent, local repair run in a new directory."""

import argparse
import json
from pathlib import Path
import shutil


def prepare(root, either_order=False):
    root.mkdir(mode=0o700)
    root = root.resolve()
    here = Path(__file__).resolve().parent
    (root / "src").mkdir()
    shutil.copyfile(here / "before.txt", root / "src/lab.rs")
    for name in ("writer.py", "check.py", "fixed.txt"):
        shutil.copyfile(here / name, root / name)

    pool = {
        "version": 1,
        "groups": {"cpu": {"slots": 1, "limit": 2, "billing": "local"}},
        "resources": {
            "rule": {
                "group": "cpu",
                "command": ["python3", "-I", "-S", str(root / "writer.py")],
                "units": 1,
                "probe": True,
                "context_bytes": 32768,
            }
        },
        "actions": {"repair": {"writer": "rule"}},
        "default": "repair",
    }
    mission = {
        "version": 1,
        "family": "cycle",
        "goal": (
            "Repair cycle status reporting in this Rust excerpt. Report already_passing "
            "if all work already passed. Report verified when at least one task needed "
            "a verified repair and none failed. A failure must stop the loop and report "
            "failed. Preserve all unrelated bytes, indentation and the final newline. "
            "Return the complete excerpt."
        ),
        "root": ".",
        "files": ["src/lab.rs"],
        "writable": ["src/lab.rs"],
        "verify": ["python3", "-I", "-S", str(root / "check.py")],
        "verify_files": ["check.py", "fixed.txt"],
        "verify_hints": {
            "unchanged": "For [already_passing] the cycle must report already_passing.",
            "earned": "For [verified, already_passing] the cycle must report verified.",
            "failure": "For [verified, failed, verified] report failed and stop after the second task.",
            "status-domain": "The only record.status values are already_passing, verified and failed.",
            "extra-state": "Use the existing status accumulator. No extra flags or post-loop processing.",
            "order": "The historical patch handles successful repairs before checking failure.",
            "scope": "Match the original formatting and keep unrelated lines and the final newline intact.",
        },
        "budget": 2,
        "attempts": 2,
        "timeout_ms": 120000,
    }
    if either_order:
        mission["verify"].append("--either-order")
    for name, config in (("pool", pool), ("mission", mission)):
        (root / f"{name}.json").write_text(json.dumps(config, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument(
        "--either-order", action="store_true", help="also accept the equivalent guard order"
    )
    args = parser.parse_args()
    try:
        prepare(args.directory, args.either_order)
    except OSError as error:
        parser.error(str(error))
