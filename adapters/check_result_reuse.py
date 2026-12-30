#!/usr/bin/env python3
"""Plan which check requests can reuse a passing result instead of running.

Read one JSON object from standard input, for example

    {"now": 10000, "max_age": 3600,
     "deps": {"lint": ["src/**", "checks.json"]},
     "requests": [{"id": "a", "check": "lint",
                   "files": {"src/x.py": "fx", "docs/y.md": "fy"},
                   "lock": "L", "tool": "1.2", "config": "C"}],
     "results": [{"check": "lint", "files": {"src/x.py": "fx"},
                  "lock": "L", "tool": "1.2", "config": "C",
                  "result": "passed", "at": 9000}]}

`requests` holds check requests. Each has a unique `id`, the `check` name, a
`files` map from path to content hash, the dependency-lock hash `lock`, the
`tool` version and the configuration hash `config`. `deps` gives the
dependency paths of each check by name. A pattern that ends in `/**` matches
every path under that folder; any other pattern matches that path exactly.
`results` holds earlier results with the same input fields, a `result` of
"passed", "failed" or absent while the check is unfinished, and the
completion time `at`. `now` and `max_age` are in seconds on the same clock.

The cache key of a request is its check name, the path and content hash of
every file matching one of the check's dependency paths, the lock hash, the
tool version and the configuration hash, in canonical order. A change to a
file no dependency path matches does not change the key.

A request reuses the newest cached result with the same key when that result
passed and finished within `max_age` before `now`. Failed and unfinished
results are never reused. A request with `"reusable": false` always runs, as
does a request whose check has no dependency paths. Identical requests in one
input share a single run: the first runs and the rest wait for it.

Write one JSON object

    {"reused": [{"id": "b", "check": "lint", "at": 9000,
                 "reason": "passing result within maximum age"}],
     "run": [{"id": "a", "check": "build", "reason": "no cached result"}],
     "waiting": [{"id": "c", "waits": "a",
                  "reason": "identical request shares the run"}]}

This only plans reuse; it changes no required check. Nothing is read but
standard input and nothing is written but standard output. Bad input gives
an error on standard error, no output and exit code 2.
"""

import json
import math
import sys


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def matches(pattern, path):
    if pattern.endswith("/**"):
        prefix = pattern[:-3]
        return path == prefix or path.startswith(prefix + "/")
    return path == pattern


def nonblank(value, what):
    if not isinstance(value, str) or not value.strip():
        fail(f"{what} must be a nonblank string")
    return value


def moment(value, what):
    if not isinstance(value, (int, float)) or isinstance(value, bool) or not math.isfinite(value) or value < 0:
        fail(f"{what} must be a nonnegative number")
    return value


def files(record, what):
    mapping = record.get("files")
    if not isinstance(mapping, dict):
        fail(f"files of {what} must be an object")
    for path, digest in mapping.items():
        nonblank(path, f"a path in files of {what}")
        nonblank(digest, f"hash of {path} in files of {what}")
    return mapping


def inputs(record, what):
    """Validate the fields a request and a cached result share."""
    if not isinstance(record, dict):
        fail(f"{what} must be an object")
    check = nonblank(record.get("check"), f"check of {what}")
    return {
        "check": check,
        "files": files(record, what),
        "lock": nonblank(record.get("lock"), f"lock of {what}"),
        "tool": nonblank(record.get("tool"), f"tool of {what}"),
        "config": nonblank(record.get("config"), f"config of {what}"),
    }


def key(dep_paths, record):
    matched = sorted(
        (path, digest) for path, digest in record["files"].items()
        if any(matches(pattern, path) for pattern in dep_paths)
    )
    return json.dumps(
        [record["check"], matched, record["lock"], record["tool"], record["config"]],
        separators=(",", ":"),
    )


def plan(data):
    if not isinstance(data, dict):
        fail("input must be an object")
    now = moment(data.get("now"), "now")
    max_age = moment(data.get("max_age"), "max_age")
    deps = data.get("deps")
    requests = data.get("requests")
    results = data.get("results")
    if not isinstance(deps, dict) or not isinstance(requests, list) or not isinstance(results, list):
        fail("deps must be an object and requests and results must be lists")
    for check, paths in deps.items():
        nonblank(check, "a check name in deps")
        if not isinstance(paths, list) or any(not isinstance(p, str) or not p for p in paths):
            fail(f"deps of {check} must be a list of nonblank strings")

    cached = {}
    for i, entry in enumerate(results):
        what = f"results[{i}]"
        record = inputs(entry, what)
        outcome = entry.get("result")
        if outcome is not None and not isinstance(outcome, str):
            fail(f"result of {what} must be a string")
        record["result"] = outcome
        at = entry.get("at")
        record["at"] = moment(at, f"at of {what}") if at is not None else None
        if record["check"] in deps:
            cached.setdefault(key(deps[record["check"]], record), []).append(record)

    groups = {}
    order = []
    seen = set()
    for i, entry in enumerate(requests):
        what = f"requests[{i}]"
        record = inputs(entry, what)
        identifier = nonblank(entry.get("id"), f"id of {what}")
        if identifier in seen:
            fail("request id occurs twice")
        seen.add(identifier)
        reusable = entry.get("reusable")
        if reusable is not None and not isinstance(reusable, bool):
            fail(f"reusable of {what} must be true or false")
        record["id"] = identifier
        if record["check"] not in deps:
            reason = "dependency paths unknown"
        elif reusable is False:
            reason = "marked not reusable"
        else:
            cache_key = key(deps[record["check"]], record)
            if cache_key not in groups:
                groups[cache_key] = []
                order.append(cache_key)
            groups[cache_key].append(record)
            continue
        order.append({"id": identifier, "check": record["check"], "reason": reason})

    reused = []
    run = []
    waiting = []
    for item in order:
        if isinstance(item, dict):
            run.append(item)
            continue
        group = groups[item]
        candidates = cached.get(item, [])
        fresh = [
            entry for entry in candidates
            if entry["result"] == "passed" and entry["at"] is not None
            and 0 <= now - entry["at"] <= max_age
        ]
        if fresh:
            best = max(fresh, key=lambda entry: entry["at"])
            for record in group:
                reused.append({"id": record["id"], "check": record["check"],
                               "at": best["at"],
                               "reason": "passing result within maximum age"})
            continue
        if any(entry["result"] == "passed" for entry in candidates):
            reason = "cached result expired"
        elif candidates:
            reason = "no passing cached result"
        else:
            reason = "no cached result"
        leader, *rest = group
        run.append({"id": leader["id"], "check": leader["check"], "reason": reason})
        for record in rest:
            waiting.append({"id": record["id"], "waits": leader["id"],
                            "reason": "identical request shares the run"})
    return {"reused": reused, "run": run, "waiting": waiting}


def main():
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(plan(data), sys.stdout)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
