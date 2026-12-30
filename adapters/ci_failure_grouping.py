#!/usr/bin/env python3
"""Plan repairs for failed checks. Read one JSON object from standard input.

    {"failures": [
       {"id": "f1", "user_id": "u1", "repository": "org/repo", "check": "build",
        "exit_code": 1, "error_lines": ["trace: start", "missing file 12ms"],
        "run_at": 100}],
     "existing": [
       {"id": "j1", "user_id": "u1", "repository": "org/repo",
        "fingerprint": "previous digest", "finished": false}],
     "ignore_prefixes": ["trace:"]}

IDs, repositories, check names, fingerprints and prefixes are nonblank strings.
IDs in each list are unique per user and repository. run_at is a nonnegative
whole Unix second, exit_code is an integer and finished is a boolean.

Write one JSON object to standard output. For example, if f1 needs a new
job and another failure f2 matches unfinished job j1, the plan looks like

    {"repairs": [{"user_id": "u1", "repository": "org/repo",
                  "fingerprint": "digest", "failure_ids": ["f1"]}],
     "attachments": [{"user_id": "u1", "repository": "org/repo",
                      "job_id": "j1", "failure_ids": ["f2"]}]}

The smallest job ID wins if several match. Both arrays and their failure_ids
follow run time, breaking ties by user, repository and failure ID.

Trim each string in error_lines, skip lines starting with an ignored prefix,
remove durations in ms or s and keep the remaining nonblank lines in order.
The fingerprint is the SHA-256 hex digest of compact ASCII JSON containing
[check, exit_code, normalized error lines]. When no lines remain, the failure
ID is the fourth element so each such run gets its own repair.
Malformed input prints an error to standard error, exits 2 and writes no plan.
"""

from collections import defaultdict
import hashlib
import json
import re
import sys


# A word boundary alone would remove the suffix of a name like file1.2s.
DURATION = re.compile(r"(?<![\w.])\d+(?:\.\d+)?(?:ms|s)\b\s*")


def unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def reject_constant(value):
    raise ValueError("invalid JSON number")


def text(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    return value


def items(row, field):
    values = row.get(field)
    if not isinstance(values, list):
        raise ValueError(f"{field} must be an array")
    return values


def records(data, field):
    seen = set()
    for row in items(data, field):
        if not isinstance(row, dict):
            raise ValueError(f"{field} must contain objects")
        key = tuple(text(row.get(name), name) for name in ("user_id", "repository", "id"))
        if key in seen:
            raise ValueError(f"duplicate ID in {field}")
        seen.add(key)
        yield row


def fingerprint(failure, prefixes):
    check = text(failure.get("check"), "check")
    code = failure.get("exit_code")
    if type(code) is not int:
        raise ValueError("exit_code must be an integer")
    lines = []
    for line in items(failure, "error_lines"):
        if not isinstance(line, str):
            raise ValueError("error_lines must contain strings")
        line = line.strip()
        if line.startswith(prefixes):
            continue
        line = DURATION.sub("", line).strip()
        if line:
            lines.append(line)
    parts = [check, code, lines]
    if not lines:
        parts.append(failure["id"])
    raw = json.dumps(parts, separators=(",", ":")).encode()
    return hashlib.sha256(raw).hexdigest()


def run_order(failure):
    at = failure.get("run_at")
    if type(at) is not int or at < 0:
        raise ValueError("run_at must be nonnegative whole Unix seconds")
    return at, failure["user_id"], failure["repository"], failure["id"]


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    prefixes = tuple(text(p, "prefix") for p in items(data, "ignore_prefixes"))
    active = {}
    for job in records(data, "existing"):
        digest = text(job.get("fingerprint"), "fingerprint")
        if type(job.get("finished")) is not bool:
            raise ValueError("finished must be a boolean")
        if not job["finished"]:
            key = job["user_id"], job["repository"], digest
            active[key] = min(job["id"], active.get(key, job["id"]))

    # Insertion order now gives each group the position of its earliest run.
    groups = defaultdict(list)
    for failure in sorted(records(data, "failures"), key=run_order):
        key = failure["user_id"], failure["repository"], fingerprint(failure, prefixes)
        groups[key].append(failure["id"])

    repairs, attachments = [], []
    for key, ids in groups.items():
        user, repository, digest = key
        row = {"user_id": user, "repository": repository, "failure_ids": ids}
        if key in active:
            attachments.append({**row, "job_id": active[key]})
        else:
            repairs.append({**row, "fingerprint": digest})
    return {"repairs": repairs, "attachments": attachments}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          object_pairs_hook=unique_fields, parse_constant=reject_constant)
        result = plan(data)
    except (ValueError, RecursionError) as error:
        print(f"Invalid input ({error})", file=sys.stderr)
        return 2
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
