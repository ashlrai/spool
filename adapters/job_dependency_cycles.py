#!/usr/bin/env python3
"""Find dependency cycles and the unfinished jobs waiting on them.

Read one JSON object from standard input, for example

    {"jobs": [{"id": "build", "status": "waiting", "dependencies": ["test"]},
              {"id": "test", "status": "waiting", "dependencies": ["build"]},
              {"id": "ship", "status": "waiting", "dependencies": ["test"]},
              {"id": "docs", "status": "waiting", "dependencies": ["copy"]},
              {"id": "lint", "status": "waiting", "dependencies": []}]}

Each job needs a unique ID, a nonblank status and a list of dependency IDs.
IDs are integers or nonblank strings. A "merged" job satisfies its dependents
and its own dependencies are ignored. All other jobs are unfinished.

Write one JSON object to standard output

    {"cycles": [["build", "test"]],
     "affected": [{"id": "ship", "cycles": [["build", "test"]]}],
     "missing": ["copy"],
     "ready": ["lint"]}

Each cycle lists one strongly connected component, including self-loops.
"affected" lists jobs outside cycles with every cycle they depend on, directly
or indirectly. "missing" lists unknown dependency IDs once. "ready" lists
unfinished jobs whose dependencies have all merged. IDs sort numerically
before strings, jobs by ID and cycles by their smallest ID.

Malformed input writes an error to standard error and exits 2 without a report.
"""

from collections import defaultdict
import json
import sys


def sort_key(identifier):
    return (0, identifier) if type(identifier) is int else (1, identifier)


def job_id(value, field):
    if type(value) is int or (isinstance(value, str) and value.strip()):
        return value
    raise ValueError(f"{field} must be a nonblank string or integer")


def read_jobs(request):
    if not isinstance(request, dict) or not isinstance(request.get("jobs"), list):
        raise ValueError("expected an object with a jobs list")
    needs, merged = {}, set()
    for i, job in enumerate(request["jobs"]):
        field = f"jobs[{i}]"
        if not isinstance(job, dict):
            raise ValueError(f"{field} must be an object")
        identifier = job_id(job.get("id"), f"{field}.id")
        if identifier in needs or identifier in merged:
            raise ValueError(f"{field} has a duplicate job id")
        status = job.get("status")
        if not isinstance(status, str) or not status.strip():
            raise ValueError(f"{field}.status must be a nonblank string")
        if not isinstance(job.get("dependencies"), list):
            raise ValueError(f"{field}.dependencies must be a list")
        dependencies = {job_id(dep, f"{field}.dependencies") for dep in job["dependencies"]}
        if status == "merged":
            merged.add(identifier)
        else:
            needs[identifier] = dependencies
    return needs, merged


def postorder(graph, root, seen):
    """Finish each job after its DFS children, even on very long chains."""
    seen.add(root)
    stack = [(root, iter(graph[root]))]
    while stack:
        job, edges = stack[-1]
        for other in edges:
            if other not in seen:
                seen.add(other)
                stack.append((other, iter(graph[other])))
                break
        else:
            stack.pop()
            yield job


def components(needs, dependents):
    """Kosaraju's two passes, with each component before its dependents."""
    seen, order = set(), []
    for job in dependents:
        if job not in seen:
            order.extend(postorder(dependents, job, seen))
    seen.clear()
    for job in reversed(order):
        if job not in seen:
            yield set(postorder(needs, job, seen))


def report(request):
    needs, merged = read_jobs(request)
    dependents = {job: [] for job in needs}
    missing, ready = set(), []
    for job, dependencies in needs.items():
        unresolved = dependencies - merged
        if not unresolved:
            ready.append(job)
        needs[job] = {dep for dep in unresolved if dep in needs}
        missing.update(unresolved - needs[job])
        for dep in needs[job]:
            dependents[dep].append(job)

    cycles, affected = {}, []
    pending = defaultdict(set)
    for group in components(needs, dependents):
        # A cycle's smallest ID identifies it along every path to a dependent.
        blockers = set()
        for job in group:
            blockers.update(pending.pop(job, ()))
        first = min(group, key=sort_key)
        if len(group) > 1 or first in needs[first]:
            cycles[first] = sorted(group, key=sort_key)
            blockers.add(first)
        elif blockers:
            affected.append({"id": first, "cycles": [
                cycles[key] for key in sorted(blockers, key=sort_key)
            ]})
        if blockers:
            for job in group:
                for other in dependents[job]:
                    if other not in group:
                        pending[other].update(blockers)

    return {"cycles": [cycles[key] for key in sorted(cycles, key=sort_key)],
            "affected": sorted(affected, key=lambda entry: sort_key(entry["id"])),
            "missing": sorted(missing, key=sort_key),
            "ready": sorted(ready, key=sort_key)}


def unique_fields(pairs):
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
        result = report(request)
    except (ValueError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
