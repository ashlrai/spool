#!/usr/bin/env python3
"""Order the ready jobs by the dependent work still ahead of them.

Read one JSON object from standard input, for example

    {"busy_files": ["docs"],
     "jobs": [{"id": "setup", "estimate": 10, "state": "done",
               "depends_on": [], "files": ["src/setup"]},
              {"id": "build", "estimate": 30, "state": "waiting",
               "depends_on": ["setup"], "files": ["src/a"]},
              {"id": "test", "estimate": 60, "state": "waiting",
               "depends_on": ["build"], "files": ["tests"]}]}

Every job needs a unique ID (a nonblank string or an integer), a
nonnegative "estimate" in seconds, a "state" of done, running, waiting or
failed, and a "depends_on" list of job IDs. "files" is an optional list of
relative paths the job touches; "busy_files" lists paths already held by
other work. Both slash styles separate path components and a ".."
component is invalid.

A waiting job is ready only when every dependency is done and none of its
files are held. A job's priority is its estimate plus the largest priority
among the jobs that depend on it, so work at the head of a long chain
starts first. Ready jobs write out in priority order, ties broken by ID
with integers before strings

    {"ready": [{"id": "build", "priority": 90}],
     "blocked": [{"id": "ship", "failed": ["test"]}],
     "waiting": [{"id": "docs", "reason": "busy file"}]}

"blocked" holds waiting jobs that can never start because a dependency
failed, with the failed IDs reached through their dependencies. "waiting"
holds the rest, each with a reason: "dependency unfinished" or "busy
file". Unknown dependency IDs and dependency cycles are errors, as is any
malformed input: a message on standard error, exit code 2 and nothing on
standard output.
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
        yield path.parts


STATES = {"done", "running", "waiting", "failed"}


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
            estimate = job.get("estimate")
            if type(estimate) not in (int, float) or estimate < 0:
                raise ValueError("estimate must be a nonnegative number")
            state = job.get("state")
            if state not in STATES:
                raise ValueError("state must be done, running, waiting or failed")
            needs = job_ids(job, "depends_on")
            files = list(paths(job, "files")) if "files" in job else []
        except ValueError as error:
            raise ValueError(f"jobs[{i}]: {error}") from error
        yield identifier, {"estimate": estimate, "state": state,
                           "needs": needs, "files": files}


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
    return order, dependents


def sort_key(identifier):
    return (0, identifier) if type(identifier) is int else (1, identifier)


def dispatch(request):
    if not isinstance(request, dict):
        raise ValueError("expected a JSON object")
    index = dict(jobs(request))
    held = FileTree()
    for path in paths(request, "busy_files"):
        held.add(path)

    order, dependents = dependency_order(index)
    # Dependencies sort before dependents, so one memoized pass in each
    # direction computes every priority and failure in linear time.
    priority = {}
    for identifier in reversed(order):
        job = index[identifier]
        priority[identifier] = job["estimate"] + max(
            (priority[down] for down in dependents[identifier]), default=0)
    failed = {}
    for identifier in order:
        reached = set()
        for need in index[identifier]["needs"]:
            reached |= failed[need]
            if index[need]["state"] == "failed":
                reached.add(need)
        failed[identifier] = reached

    ready, blocked, waiting = [], [], []
    for identifier, job in index.items():
        if job["state"] != "waiting":
            continue
        if failed[identifier]:
            blocked.append({"id": identifier,
                            "failed": sorted(failed[identifier], key=sort_key)})
        elif any(index[need]["state"] != "done" for need in job["needs"]):
            waiting.append({"id": identifier, "reason": "dependency unfinished"})
        elif any(held.conflicts(path) for path in job["files"]):
            waiting.append({"id": identifier, "reason": "busy file"})
        else:
            ready.append({"id": identifier, "priority": priority[identifier]})
    ready.sort(key=lambda entry: (-entry["priority"], sort_key(entry["id"])))
    return {"ready": ready, "blocked": blocked, "waiting": waiting}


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
        result = dispatch(request)
    except (ValueError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
