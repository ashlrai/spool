#!/usr/bin/env python3
"""Plan one batch of waiting jobs without starting them.

Read one JSON object from standard input, for example

    {"capacity": 2, "busy_files": ["docs"], "completed": ["setup"],
     "jobs": [{"id": "build", "files": ["src/a"], "depends_on": ["setup"]},
              {"id": "write", "files": ["docs/index"], "depends_on": []}]}

Capacity is a positive integer. Job IDs are nonblank strings or integers.
Each job needs a unique ID and at least one relative path. Both slash styles
separate path components. A ".." component is invalid. Only IDs in completed
satisfy dependencies.

Write the selected IDs and the reason for each skip in input order

    {"selected": ["build"], "skipped": [{"id": "write", "reason": "busy file"}]}
"""

from collections import defaultdict
import json
from pathlib import PurePosixPath, PureWindowsPath
import sys


def items(record, field):
    values = record.get(field)
    if not isinstance(values, list):
        raise ValueError(f"{field} must be a list")
    return values


def job_id(value, field):
    if type(value) is int or (isinstance(value, str) and value.strip()):
        return value
    raise ValueError(f"{field} must be a nonblank string or integer")


def job_ids(record, field):
    return {job_id(value, f"{field}[{i}]") for i, value in enumerate(items(record, field))}


def paths(record, field):
    for i, name in enumerate(items(record, field)):
        if not isinstance(name, str) or not name.strip() or "\0" in name:
            raise ValueError(f"{field}[{i}] must be a nonempty path")
        # Remove dot components before checking for a drive, as in "./C:/src".
        path = PurePosixPath(name.replace("\\", "/"))
        if path.is_absolute() or PureWindowsPath(str(path)).drive or ".." in path.parts:
            raise ValueError(f"{field}[{i}] must be a relative path without '..' components")
        yield path.parts


def jobs(request):
    seen = set()
    for i, job in enumerate(items(request, "jobs")):
        try:
            if not isinstance(job, dict):
                raise ValueError("expected an object")
            identifier = job_id(job.get("id"), "id")
            if identifier in seen:
                raise ValueError("duplicate job id")
            seen.add(identifier)
            files = list(paths(job, "files"))
            if not files:
                raise ValueError("at least one file is required")
            needs = job_ids(job, "depends_on")
        except ValueError as error:
            raise ValueError(f"jobs[{i}]: {error}") from error
        yield identifier, files, needs


class FileTree:
    """Look up a conflict in one walk, regardless of the number of jobs."""

    def __init__(self):
        self.children = defaultdict(FileTree)
        self.taken = False

    def add(self, parts):
        node = self
        for part in parts:
            node = node.children[part]
        node.taken = True

    def conflicts(self, parts):
        node = self
        for part in parts:
            if node.taken:
                return True
            node = node.children.get(part)
            if node is None:
                return False
        return node.taken or bool(node.children)


def batch(request):
    if not isinstance(request, dict):
        raise ValueError("expected a JSON object")
    capacity = request.get("capacity")
    if type(capacity) is not int or capacity < 1:
        raise ValueError("capacity must be a positive integer")
    completed = job_ids(request, "completed")
    busy = FileTree()
    for path in paths(request, "busy_files"):
        busy.add(path)

    reserved = FileTree()
    selected, skipped = [], []
    for identifier, files, needs in jobs(request):
        if len(selected) == capacity:
            reason = "capacity reached"
        elif not needs <= completed:
            reason = "dependency not completed"
        elif any(busy.conflicts(path) for path in files):
            reason = "busy file"
        elif any(reserved.conflicts(path) for path in files):
            reason = "conflict with selected job"
        else:
            selected.append(identifier)
            for path in files:
                reserved.add(path)
            continue
        skipped.append({"id": identifier, "reason": reason})
    return {"selected": selected, "skipped": skipped}


def unique_fields(pairs):
    # A repeated field could silently replace a list of busy files.
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def invalid_number(value):
    raise ValueError(f"invalid JSON number {value}")


def main():
    try:
        request = json.load(sys.stdin.buffer, object_pairs_hook=unique_fields,
                            parse_constant=invalid_number)
        result = batch(request)
    except (ValueError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
