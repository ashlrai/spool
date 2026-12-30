#!/usr/bin/env python3
"""Compare the generated Homebrew formula's URLs with a supplied published tag.

This is a read-only source check, not a Homebrew installation or a release lookup.
"""
import argparse
from pathlib import Path
import re

FORMULA = Path(__file__).resolve().parent.parent / "Formula/spool.rb"
VERSION = r"(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){2}"
TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
)
URL = re.compile(
    rf'\s*url "https://github\.com/ashlrai/spool/releases/download/v({VERSION})/'
    rf'spool-v\1-({"|".join(TARGETS)})"\s*'
)


def formula_version(text):
    """All four generated URLs must agree, in their usual platform order."""
    lines = [line for line in text.splitlines() if re.match(r"\s*url\b", line)]
    matches = [URL.fullmatch(line) for line in lines]
    if len(matches) != len(TARGETS) or not all(matches):
        raise ValueError("unrecognized formula URLs")
    if tuple(m[2] for m in matches) != TARGETS:
        raise ValueError("unrecognized formula targets")
    versions = {m[1] for m in matches}
    if len(versions) != 1:
        raise ValueError("formula URLs disagree")
    # A version override is not part of the generated formula.
    if re.search(r"^\s*version\b", text, re.MULTILINE):
        raise ValueError("explicit formula version is unsupported")
    return versions.pop()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("published", help="newest published stable release tag, supplied by the caller")
    parser.add_argument("--formula", type=Path, default=FORMULA)
    args = parser.parse_args()
    expected = args.published.removeprefix("v")
    if not re.fullmatch(VERSION, expected):
        parser.error("expected a stable release version such as v0.1.56")
    try:
        with args.formula.open(encoding="utf-8") as file:
            text = file.read(65537)
        if len(text) > 65536:
            raise ValueError("formula too large")
        current = formula_version(text)
    except FileNotFoundError:
        print("Homebrew formula missing.")
        return 2
    except (OSError, UnicodeError, ValueError):
        print("Homebrew formula could not be recognized.")
        return 2
    if current == expected:
        print(f"Homebrew formula matches published v{expected}.")
        return 0
    parts = lambda value: tuple(map(int, value.split(".")))
    relation = "older" if parts(current) < parts(expected) else "newer"
    print(f"Homebrew formula v{current} is {relation} than published v{expected}.")
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
