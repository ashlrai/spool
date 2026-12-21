"""Verify trusted demo edits only. This process executes solution.py directly."""

import json
from pathlib import Path
import sys


def check():
    if len(sys.argv) != 2:
        return 2
    try:
        cases = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
        source = Path("solution.py").read_bytes()
    except (OSError, ValueError):
        return 2
    if not isinstance(cases, list) or not cases or not all(
        isinstance(case, dict) and isinstance(case.get("args"), list) and "expected" in case
        for case in cases
    ):
        return 2
    try:
        namespace = {"__name__": "candidate"}
        exec(compile(source, "solution.py", "exec"), namespace)
        solve = namespace["solve"]
        for case in cases:
            answer = solve(*case["args"])
            if type(answer) is not type(case["expected"]) or answer != case["expected"]:
                return 1
    except (Exception, SystemExit):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(check())
