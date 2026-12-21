"""Watch the reviewed Rust schema bounds in this checkout for exact regressions."""

import argparse
import json
from pathlib import Path
import shutil
import sys

# Only these declarations can lose an annotation and trigger a job. Any other
# change to either source requires a fresh review of the baseline.
FIELDS = {
    "src/spec.rs": {
        "pub slots: u32,": "range(min = 1)",
        "pub units: u32,": "range(min = 1)",
        "pub context_bytes: usize,": "range(min = 1)",
        "pub readers: Vec<String>,": "length(max = 16)",
        "pub guards: Vec<Guard>,": "length(max = 32)",
        "pub files: Vec<String>,": "length(min = 1, max = 512)",
        "pub writable: Vec<String>,": "length(min = 1)",
        "pub budget: u32,": "range(min = 1)",
    },
    "src/lab.rs": {
        "train: Vec<PathBuf>,": "length(min = 1)",
        "test: Vec<PathBuf>,": "length(min = 1)",
        "minimum_per_family: usize,": "range(min = 1)",
        "rounds: Vec<PathBuf>,": "length(min = 1)",
        "work: Vec<PathBuf>,": "length(min = 1)",
        "version: u8,": "range(min = 1, max = 1)",
    },
}


def declarations(name):
    for field, bounds in FIELDS[name].items():
        yield f"    {field}\n".encode(), f"    #[schemars({bounds})]\n".encode()


def restore(name, text):
    for field, attribute in declarations(name):
        if text.count(b"\n" + field) != 1:
            raise ValueError("Missing or ambiguous field")
        if b"\n" + attribute + field not in text:
            text = text.replace(b"\n" + field, b"\n" + attribute + field)
    return text


def check(directory, name, original, candidate):
    expected = (directory / (Path(name).stem + ".baseline")).read_bytes()
    # Both inputs are data. Even a byte outside the approved edit on the
    # live branch prevents admission. Workers must reproduce the exact fix.
    if restore(name, original) != expected:
        return 2
    if candidate == expected:
        return 0
    if candidate == original and original != expected:
        print(json.dumps({"version": 1, "failed": ["schema"]}))
        return 1
    if original == expected:
        return 2
    print(json.dumps({"version": 1, "failed": ["scope"]}))
    return 1


def prepare(directory, root, resources):
    directory = directory.resolve()
    snapshots = {}
    rules = []
    for name in FIELDS:
        path = root / name
        text = path.read_bytes()
        if path.resolve() != path or restore(name, text) != text:
            raise ValueError("Start from a verified checkout with all bounds present")
        snapshots[Path(name).stem + ".baseline"] = text
        for field, bounds in FIELDS[name].items():
            rules.append(f"{field} requires #[schemars({bounds})]")
    command = directory / "schema.py"
    mission = {
        "version": 1,
        "root": str(root),
        "files": list(FIELDS),
        "writable": list(FIELDS),
        "family": "schema-validation",
        "budget": 2,
        "attempts": 2,
        "timeout_ms": 150000,
        "allow_resources": resources,
        "goal": (
            "Insert only missing schemars bounds for the supplied file, directly "
            "above each named field after serde, indented four spaces. Keep every "
            "existing byte unchanged. Match full declarations exactly.\n"
            + "\n".join(rules)
        ),
        "verify": [
            "python3",
            "-I",
            "-S",
            str(command),
            "--check",
            "{file}",
            "{original}",
        ],
        "verify_files": ["schema.py", *snapshots],
        "verify_hints": {
            "schema": "Add only the missing attributes from the goal.",
            "scope": "Restore the exact attributes without reformatting other text.",
        },
    }
    profile = {
        "version": 1,
        "mission": "mission.json",
        "budget": 4,
        "max_jobs": 2,
        "backlog": 3,
    }
    directory.mkdir(mode=0o700, parents=True)
    shutil.copyfile(__file__, command)
    for name, body in snapshots.items():
        (directory / name).write_bytes(body)
    for name, data in [("mission", mission), ("profile", profile)]:
        (directory / f"{name}.json").write_text(json.dumps(data, indent=2) + "\n")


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
        except (OSError, KeyError, ValueError):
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
