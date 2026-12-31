#!/usr/bin/env python3
"""Move queued jobs from the longest worker queues to idle workers.

Read one JSON object from standard input, for example

    {"workers": [{"id": "a", "capabilities": ["cpu"],
                  "running": ["build"], "queued": ["test", "lint"]},
                 {"id": "b", "capabilities": ["cpu"], "running": [], "queued": []}],
     "jobs": [{"id": "build", "requires": ["cpu"], "files": ["src"]},
              {"id": "test", "requires": ["cpu"], "files": ["tests"]},
              {"id": "lint", "requires": [], "files": ["src/lint"]}],
     "reserved_files": ["docs"]}

Worker and job ids are nonblank strings or integers, unique within their list.
Capabilities and requirements are lists of nonblank strings. Files are relative
paths; both slash styles separate components and a ".." component is invalid.
Every running or queued id names a job in jobs, and no job is placed twice.
Reserved files are paths held by open work outside the queues.

A worker is idle while it runs and queues nothing. Take the first movable job
from the longest queue, breaking ties by worker id, and give it to the
lowest-idled idle worker that has every required capability and whose files do
not overlap a reserved path or the files of a job already moved. Running jobs
never move. Repeat until no queued job can move.

Write the moves in the order they were chosen and the queued jobs left behind

    {"moves": [{"job": "test", "from": "a", "to": "b"}],
     "stayed": [{"job": "lint", "worker": "a"}]}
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


def identifier(value, field):
    if type(value) is int or (isinstance(value, str) and value.strip()):
        return value
    raise ValueError(f"{field} must be a nonblank string or integer")


def identifiers(record, field):
    return [identifier(value, f"{field}[{i}]")
            for i, value in enumerate(items(record, field))]


def names(record, field):
    values = items(record, field)
    if not all(isinstance(value, str) and value.strip() for value in values):
        raise ValueError(f"{field} must be a list of nonblank strings")
    return set(values)


def paths(record, field):
    for i, name in enumerate(items(record, field)):
        if not isinstance(name, str) or not name.strip() or "\0" in name:
            raise ValueError(f"{field}[{i}] must be a nonempty path")
        # Remove dot components before checking for a drive, as in "./C:/src".
        path = PurePosixPath(name.replace("\\", "/"))
        if path.is_absolute() or PureWindowsPath(str(path)).drive or ".." in path.parts:
            raise ValueError(f"{field}[{i}] must be a relative path without '..' components")
        yield path.parts


def order(identifier):
    # Sort integers before strings so mixed ids still order deterministically.
    return (isinstance(identifier, str), identifier)


def parse(request):
    if not isinstance(request, dict):
        raise ValueError("expected a JSON object")
    jobs = {}
    for i, record in enumerate(items(request, "jobs")):
        try:
            if not isinstance(record, dict):
                raise ValueError("expected an object")
            jid = identifier(record.get("id"), "id")
            if jid in jobs:
                raise ValueError("duplicate job id")
            jobs[jid] = {"requires": names(record, "requires"),
                         "files": list(paths(record, "files"))}
        except ValueError as error:
            raise ValueError(f"jobs[{i}]: {error}") from error

    workers = []
    seen = set()
    for i, record in enumerate(items(request, "workers")):
        try:
            if not isinstance(record, dict):
                raise ValueError("expected an object")
            wid = identifier(record.get("id"), "id")
            if wid in seen:
                raise ValueError("duplicate worker id")
            seen.add(wid)
            workers.append({"id": wid,
                            "capabilities": names(record, "capabilities"),
                            "running": identifiers(record, "running"),
                            "queued": identifiers(record, "queued")})
        except ValueError as error:
            raise ValueError(f"workers[{i}]: {error}") from error

    placed = set()
    for i, worker in enumerate(workers):
        for field in ("running", "queued"):
            for jid in worker[field]:
                if jid not in jobs:
                    raise ValueError(f"workers[{i}].{field}: unknown job {jid!r}")
                if jid in placed:
                    raise ValueError(f"workers[{i}].{field}: job {jid!r} is already placed")
                placed.add(jid)
    return workers, jobs, list(paths(request, "reserved_files"))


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


def plan(request):
    workers, jobs, reserved = parse(request)
    blocked = FileTree()
    for parts in reserved:
        blocked.add(parts)
    idle = sorted((w for w in workers if not w["running"] and not w["queued"]),
                  key=lambda w: order(w["id"]))

    moves = []
    while idle:
        sources = sorted((w for w in workers if w["queued"]),
                         key=lambda w: (-len(w["queued"]), order(w["id"])))
        moved = False
        for source in sources:
            for jid in source["queued"]:
                job = jobs[jid]
                if any(blocked.conflicts(parts) for parts in job["files"]):
                    continue
                needs = job["requires"]
                target = next((w for w in idle if needs <= w["capabilities"]), None)
                if target is None:
                    continue
                for parts in job["files"]:
                    blocked.add(parts)
                source["queued"].remove(jid)
                idle.remove(target)
                moves.append({"job": jid, "from": source["id"], "to": target["id"]})
                moved = True
                break
            if moved:
                break
        if not moved:
            break
    stayed = [{"job": jid, "worker": w["id"]}
              for w in workers for jid in w["queued"]]
    return {"moves": moves, "stayed": stayed}


def unique_fields(pairs):
    # A repeated field could silently replace a list of queued jobs.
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
