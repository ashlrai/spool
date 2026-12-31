#!/usr/bin/env python3
"""Whether the tests of a pull request fail without the rest of it. One that always passes proves nothing.

    python3 -B tests/ci_prove.py SPOOL MEMORY [BEFORE]

`HEAD` is the project with the change, and BEFORE the commit without it. For a pull request GitHub checks out a
merge, so that is `HEAD^1`. `checks.json` says which check runs a test.
"""
from __future__ import annotations

import fnmatch
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

INLINE = re.compile(r"^#\[cfg\(test\)\]\n(?=(?:#.*\n)*mod )", re.M)


def git(repo: Path, *args: str) -> str:
    return subprocess.run(["git", "-C", str(repo), *args], check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout


def before_and_tests(text: str) -> tuple[str, str]:
    """A Rust file, and the tests at its end."""
    found = INLINE.search(text)
    return (text[:found.start()], text[found.start():]) if found else (text, "")


def is_test(path: str) -> bool:
    """A test, or something that only tests use."""
    name = path.rsplit("/", 1)[-1]
    return (path.startswith(("tests/", "desktop/tests/")) or name == "tests.rs" or name.startswith("test_")
            or ".test." in name or ".spec." in name)


def names(test: Path, file: str) -> bool:
    """Whether a test names this file, as `naming` in `checks.json` means it."""
    text = test.read_text(encoding="utf-8") if test.is_file() else ""
    name = file.rsplit("/", 1)[-1]
    lines = [line for line in text.splitlines() if re.match(r"\s*(import|from|export|mod|use|require)\b", line)]
    return bool(re.search(rf"(?<![\w.-]){re.escape(name)}(?![\w.-])", text)
                or re.search(rf"(?<![\w-]){re.escape(name.split('.')[0])}(?![\w-])", "\n".join(lines)))


def check_of(path: str, groups: list[dict], repo: Path = Path()) -> str | None:
    """The check that runs this test."""
    if path.startswith("src/"):
        return "unit"
    for group in groups:
        name = re.fullmatch(re.escape(group["each"]).replace(r"\{name\}", r"([^/]+)"), path) if "each" in group else None
        naming = group.get("naming")
        if name and (not naming or names(repo / path, naming.lstrip("!")) != naming.startswith("!")):
            return f"{group['id']}/{name[1]}"
    # Others name the file or its folder in their command.
    words = {word.strip("'\""): group["id"] for group in groups if "each" not in group
             for part in group["run"] for word in re.sub(r"\bcd \S+", "", part).split()}
    for word, group in words.items():
        if "*" in word and fnmatch.fnmatch(path, word):
            return group
    parts = path.split("/")
    return next((words[at] for n in range(len(parts), 0, -1) if (at := "/".join(parts[:n])) in words), None)


def put_tests_back(repo: Path, tree: Path, changed: list[str]) -> tuple[list[str], bool]:
    """The tests of the change, each put into the project without it, and whether something else changed too."""
    tests, more = [], False
    there = set(git(repo, "ls-tree", "-r", "--name-only", "HEAD").splitlines())
    for path in changed:
        old, new = tree / path, repo / path
        if is_test(path):
            if path in there:
                old.parent.mkdir(parents=True, exist_ok=True)
                # Its mode counts too, for a test that is a program.
                git(tree, "checkout", "--quiet", git(repo, "rev-parse", "HEAD").strip(), "--", path)
                tests.append(path)
            continue
        code = [before_and_tests(file.read_text(encoding="utf-8")) if file.is_file() else ("", "")
                for file in (old, new)] if path.endswith(".rs") else None
        if code and old.is_file() and code[1][1] and code[0][1] != code[1][1]:
            old.write_text(code[0][0] + code[1][1], encoding="utf-8")
            tests.append(path)
        more |= not code or code[0][0] != code[1][0]
    return tests, more


def failing(spool: str, memory: str, tree: Path, checks: list[str]) -> set[str]:
    """Which of them fail here. One that cannot be built fails too."""
    only = [word for check in checks for word in ("--only", check)]
    out = subprocess.run([spool, "check", "--json", "--memory", memory, *only, str(tree)],
                         stdout=subprocess.PIPE, encoding="utf-8").stdout
    failed = {row["id"] for row in json.loads(out).get("failed") or []}
    return {check for check in checks if check in failed or check.split("/")[0] in failed}


def prove(repo: Path, spool: str, memory: str, before: str = "HEAD^1") -> tuple[bool, str]:
    groups = json.loads((repo / "checks.json").read_text(encoding="utf-8"))["groups"]
    changed = git(repo, "diff", "--name-only", "--no-renames", "-z", before, "HEAD").split("\0")[:-1]
    with tempfile.TemporaryDirectory() as folder:
        tree = Path(folder) / "before"
        git(repo, "worktree", "add", "--quiet", "--detach", str(tree), before)
        try:
            tests, more = put_tests_back(repo, tree, changed)
            if not tests or not more:
                return True, "It changes no test." if not tests else "It changes nothing but tests."
            checks = sorted({check for path in tests if (check := check_of(path, groups, repo))})
            if not checks:
                return False, f"No check runs {', '.join(tests)}."
            without = failing(spool, memory, tree, checks)
        finally:
            git(repo, "worktree", "remove", "--force", str(tree))
    if not without:
        return False, f"{', '.join(checks)} also passes without the change. Make a new test fail there."
    # What fails here for another reason says nothing about the change.
    proven = without - failing(spool, memory, repo, sorted(without))
    if not proven:
        return False, f"{', '.join(sorted(without))} fails with the change too."
    return True, f"{', '.join(sorted(proven))} fails without the change and passes with it."


if __name__ == "__main__":
    done, says = prove(Path.cwd(), *sys.argv[1:])
    print(says)
    sys.exit(not done)
