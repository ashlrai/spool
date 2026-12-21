"""Create a private offline discovery example with two ineffective assertions."""

import argparse
import json
from pathlib import Path


SOURCES = {
    "src/quota.py": """def check_budget(spent, limit):
    assert (spent <= limit, "dispatch exceeded its budget")
""",
    "src/handoff.py": """def check_handoff(expected, received):
    assert (received == expected, "writer received a different snapshot")
""",
    "src/clean.py": """def check_attempts(attempts):
    assert attempts > 0, "expected at least one attempt"
""",
}

WORKER = r'''"""A local text rule for single-line assertions with a quoted message."""

import json
import re
import sys


if sys.argv[1:] == ["--probe"]:
    print(json.dumps({"version": 1, "state": "available", "evidence": "worker_ready"}))
else:
    request = json.load(sys.stdin)
    name, = request["writable"]
    text = request["files"][name]
    fixed = re.sub(r'(?m)^([ \t]*assert )\(([^,\n]+, "[^"\n]*")\)$', r'\1\2', text)
    print(json.dumps({"brief": "Separate the assertion message.", "edits": {name: fixed}}))
'''

CHECK = '''"""Inspect syntax and exact bytes. Never import or execute the proposed file."""

import ast
import json
from pathlib import Path
import sys


def reject(hint):
    print(json.dumps({"version": 1, "failed": [hint]}))
    return 1


def check(path, original):
    before = original.read_bytes()
    candidate = path.read_bytes()
    tree = ast.parse(before.decode("utf-8"))
    lines = before.splitlines(keepends=True)
    for node in ast.walk(tree):
        if not isinstance(node, ast.Assert) or not isinstance(node.test, ast.Tuple):
            continue
        # This demo supports one two-element assertion per affected line.
        pair = node.test
        if node.msg is not None or len(pair.elts) != 2 or pair.lineno != pair.end_lineno:
            return 2
        line = lines[pair.lineno - 1]
        left, right = pair.col_offset, pair.end_col_offset - 1
        if line[left:left + 1] != b"(" or line[right:right + 1] != b")":
            return 2
        # AST columns are UTF-8 byte offsets. Only the two delimiters may change.
        lines[pair.lineno - 1] = line[:left] + line[left + 1:right] + line[right + 1:]
        node.test, node.msg = pair.elts
    expected = b"".join(lines)
    if candidate == before and expected != before:
        return reject("tuple-assert")
    try:
        actual = ast.parse(candidate.decode("utf-8"))
    except (SyntaxError, UnicodeError, ValueError, RecursionError):
        return reject("syntax")
    if candidate != expected or ast.dump(actual) != ast.dump(tree):
        return reject("scope")
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(2)
    try:
        sys.exit(check(Path(sys.argv[1]), Path(sys.argv[2])))
    except (OSError, SyntaxError, UnicodeError, ValueError, RecursionError):
        sys.exit(2)
'''


def prepare(root):
    root.mkdir(mode=0o700, parents=True)
    root = root.resolve()
    (root / "src").mkdir()
    for name, body in SOURCES.items():
        (root / name).write_text(body, encoding="utf-8")
    (root / "worker.py").write_text(WORKER, encoding="utf-8")
    (root / "check.py").write_text(CHECK, encoding="utf-8")

    worker = {
        "group": "cpu",
        "units": 1,
        "context_bytes": 32768,
        "probe": True,
        "command": ["python3", "-I", "-S", str(root / "worker.py")],
    }
    pool = {
        "version": 1,
        "default": "repair",
        "groups": {"cpu": {"slots": 2, "limit": 2, "billing": "local"}},
        "resources": {"rule": worker},
        "actions": {"repair": {"writer": "rule"}},
    }
    mission = {
        "version": 1,
        "family": "assertions",
        "goal": "Repair ineffective assertions. Keep each original condition and message.",
        "root": ".",
        "files": list(SOURCES),
        "writable": list(SOURCES),
        "verify": [
            "python3",
            "-I",
            "-S",
            str(root / "check.py"),
            "{file}",
            "{original}",
        ],
        "verify_files": ["check.py"],
        "verify_hints": {
            "tuple-assert": "A nonempty tuple always passes. Separate the condition and message.",
            "syntax": "The edited file must be valid Python.",
            "scope": "Remove only the parentheses enclosing the condition and its message.",
        },
        "budget": 1,
        "attempts": 1,
        "timeout_ms": 5000,
    }
    profile = {
        "version": 1,
        "mission": "mission.json",
        "max_jobs": 2,
        "budget": 2,
        "backlog": 3,
    }
    for name, data in [("pool", pool), ("mission", mission), ("profile", profile)]:
        (root / f"{name}.json").write_text(
            json.dumps(data, indent=2) + "\n", encoding="utf-8"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    try:
        prepare(args.directory)
    except OSError as error:
        parser.error(str(error))
