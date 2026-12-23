"""Snapshot Spool's reviewed Rust schema attributes as independent regression checks."""

import argparse
from collections import defaultdict
import json
from pathlib import Path
import shutil
import sys


# Keep an explicit list. New files in a checkout are never enrolled by discovery.
# Those with room to grow before they no longer fit in one request.
SOURCES = (
    "src/teammates.rs",
    "src/storage.rs",
    "src/batch.rs",
    "src/browser.rs",
    "src/queue/advance.rs",
    "src/queue/discover.rs",
)


def attributes(lines):
    for i, line in enumerate(lines):
        if line.lstrip().startswith(b"#[schemars("):
            if not line.rstrip().endswith(b")]") or i + 1 == len(lines):
                raise ValueError("Review the new schema attribute format")
            yield i


def baseline(name):
    if name not in SOURCES:
        raise ValueError("Unknown source")
    return Path(name).stem + ".baseline"


def check(directory, name, original, candidate):
    expected = (directory / baseline(name)).read_bytes()
    # Only a deletion of approved attributes can admit work. Any other source
    # change requires reviewing a new snapshot. Never execute proposed source.
    lines = expected.splitlines(keepends=True)
    optional = set(attributes(lines))
    current = iter(original.splitlines(keepends=True))
    actual = next(current, None)
    for i, line in enumerate(lines):
        if line == actual:
            actual = next(current, None)
        elif i not in optional:
            return 2
    if actual is not None:
        return 2
    if candidate == expected:
        return 0
    if original == expected:
        return 2
    hint = "schema" if candidate == original else "scope"
    print(json.dumps({"version": 1, "failed": [hint]}))
    return 1


def goal(text):
    lines = text.splitlines(keepends=True)
    groups = defaultdict(list)
    for i in attributes(lines):
        groups[lines[i].strip()].append(str(i + 1))
    if not groups:
        raise ValueError("Expected schema attributes in every selected file")
    # Line numbers describe the final file, so multiple missing attributes
    # can be restored in ascending order. Keep even the largest prompt small.
    return (
        "Restore only missing Rust attributes. Use the field's indentation. "
        "Final line numbers (1-based) after all insertions. Keep every other byte.\n"
        + "\n".join(
            f"{','.join(numbers)} {attr.decode()}" for attr, numbers in groups.items()
        )
    )


def prepare(directory, root, resources):
    if not resources or not all(r.strip() for r in resources):
        raise ValueError("Choose the allowed workers")
    directory = directory.resolve()
    artifacts = {}
    jobs = []
    for name in SOURCES:
        path = root / name
        if path.resolve() != path or not path.is_file():
            raise ValueError("Use a checkout without symlinks in selected paths")
        expected = path.read_bytes()
        artifacts[baseline(name)] = expected
        mission = {
            "version": 1,
            "root": str(root),
            "files": [name],
            "writable": [name],
            "family": "schema-validation",
            "budget": 2,
            "attempts": 2,
            "timeout_ms": 150000,
            "allow_resources": resources,
            "goal": goal(expected),
            "verify": [
                "python3",
                "-I",
                "-S",
                str(directory / "schema.py"),
                "--check",
                name,
                str(path),
            ],
            "verify_files": ["schema.py", baseline(name)],
            "verify_hints": {
                "schema": "Restore missing attributes at their final line numbers.",
                "scope": "Keep all other bytes unchanged.",
            },
        }
        filename = Path(name).stem + ".json"
        jobs.append(filename)
        artifacts[filename] = (json.dumps(mission, indent=2) + "\n").encode()
    profile = {
        "version": 1,
        "missions": jobs,
        "budget": 2 * len(jobs),
        "max_jobs": len(jobs),
        "backlog": 3,
    }
    directory.mkdir(mode=0o700, parents=True)
    shutil.copyfile(__file__, directory / "schema.py")
    for name, data in artifacts.items():
        (directory / name).write_bytes(data)
    (directory / "profile.json").write_text(json.dumps(profile, indent=2) + "\n")


def main():
    if sys.argv[1:2] == ["--check"]:
        try:
            name, path = sys.argv[2:]
            return check(
                Path(__file__).parent,
                name,
                Path(path).read_bytes(),
                Path(name).read_bytes(),
            )
        except (OSError, ValueError):
            return 2
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument(
        "--root", type=Path, default=Path(__file__).resolve().parents[2]
    )
    parser.add_argument("--resource", action="append", required=True)
    args = parser.parse_args()
    try:
        prepare(args.directory, args.root.resolve(), args.resource)
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
    return 0


if __name__ == "__main__":
    sys.exit(main())
