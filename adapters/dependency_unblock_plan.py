#!/usr/bin/env python3
"""Name the waiting jobs that can start once what they wait for merges.

Read one JSON object from standard input, for example

    {"held_files": ["docs"],
     "jobs": [{"id": "setup", "state": "merged",
               "dependencies": [], "files": ["src/setup"]},
              {"id": "build", "state": "waiting",
               "dependencies": ["setup"], "files": ["src/a"]},
              {"id": "write", "state": "waiting",
               "dependencies": [], "files": ["docs/index"]}]}

Every job needs a unique ID (a nonblank string or an integer), a "state" of
waiting, running, merged, failed or canceled, and a "dependencies" list of
job IDs. "files" is an optional list of relative paths the job touches, and
"held_files" lists the paths that open work already holds. Both slash styles
separate path components and a ".." component is invalid.

A waiting job is ready only when every dependency is merged. It conflicts
when one of its files is held, by open work or by a ready job that sorts
before it in this plan, and its cause names those files. A waiting job that
reaches a failed or canceled job through its dependencies can never start:
it is blocked, and its cause names the failed or canceled job IDs reached.
Every other waiting job still waits for a dependency that has not merged.
Each list sorts by job ID, integers before strings

    {"ready": [{"id": "build"}],
     "conflicting": [{"id": "write", "files": ["docs/index"]}],
     "blocked": [{"id": "ship", "failed": ["setup"]}],
     "waiting": [{"id": "queued", "reason": "dependency unfinished"}]}

Unknown dependency IDs and dependency cycles are errors, as is any malformed
input: a message on standard error, exit code 2 and nothing on standard
output.
"""

from collections import defaultdict, deque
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
        yield name, path.parts


STATES = {"waiting", "running", "merged", "failed", "canceled"}
DEAD = {"failed", "canceled"}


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
            state = job.get("state")
            if state not in STATES:
                raise ValueError("state must be waiting, running, merged, failed or canceled")
            needs = job_ids(job, "dependencies")
            files = list(paths(job, "files")) if "files" in job else []
        except ValueError as error:
            raise ValueError(f"jobs[{i}]: {error}") from error
        yield identifier, {"state": state, "needs": needs, "files": files}


class FileTree:
    """Look up a conflict in one walk, regardless of the number of paths."""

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


def dependency_order(index):
    """Return jobs sorted so each follows its dependencies, and the dependents."""
    dependents = defaultdict(list)
    degree = {}
    for identifier, job in index.items():
        degree[identifier] = len(job["needs"])
        for need in job["needs"]:
            if need not in index:
                raise ValueError(f"unknown dependency {need!r} for job {identifier!r}")
            dependents[need].append(identifier)
    pending = deque(identifier for identifier, count in degree.items() if count == 0)
    order = []
    while pending:
        identifier = pending.popleft()
        order.append(identifier)
        for dependent in dependents[identifier]:
            degree[dependent] -= 1
            if degree[dependent] == 0:
                pending.append(dependent)
    if len(order) != len(index):
        raise ValueError("dependency cycle")
    return order


def sort_key(identifier):
    return (0, identifier) if type(identifier) is int else (1, identifier)


def by_id(entry):
    return sort_key(entry["id"])


def plan(request):
    if not isinstance(request, dict):
        raise ValueError("expected a JSON object")
    index = dict(jobs(request))
    held = FileTree()
    for _, parts in paths(request, "held_files"):
        held.add(parts)

    order = dependency_order(index)
    # Dependencies sort before dependents, so one memoized pass carries every
    # failed or canceled job to all of its descendants in linear time.
    dead = {}
    for identifier in order:
        reached = set()
        for need in index[identifier]["needs"]:
            reached |= dead[need]
            if index[need]["state"] in DEAD:
                reached.add(need)
        dead[identifier] = reached

    ready, conflicting, blocked, waiting = [], [], [], []
    candidates = []
    for identifier, job in index.items():
        if job["state"] != "waiting":
            continue
        if dead[identifier]:
            blocked.append({"id": identifier,
                            "failed": sorted(dead[identifier], key=sort_key)})
        elif any(index[need]["state"] != "merged" for need in job["needs"]):
            waiting.append({"id": identifier, "reason": "dependency unfinished"})
        else:
            candidates.append(identifier)
    # Only a job that starts holds its files, so a conflicting one frees them.
    for identifier in sorted(candidates, key=sort_key):
        taken = sorted(name for name, parts in index[identifier]["files"]
                       if held.conflicts(parts))
        if taken:
            conflicting.append({"id": identifier, "files": taken})
        else:
            ready.append({"id": identifier})
            for _, parts in index[identifier]["files"]:
                held.add(parts)
    return {"ready": ready, "conflicting": conflicting,
            "blocked": sorted(blocked, key=by_id),
            "waiting": sorted(waiting, key=by_id)}


def unique_fields(pairs):
    # A repeated field could silently replace the list of jobs.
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
        result = plan(request)
    except (ValueError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
