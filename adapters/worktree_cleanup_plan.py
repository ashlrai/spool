#!/usr/bin/env python3
"""Pick finished factory worktrees for removal before disk space stops jobs.

Reads one JSON object from standard input, for example

    {"free_bytes": 200, "target_free_bytes": 500,
     "worktrees": [{"id": "a", "size": 400, "kind": "worktree",
                    "managed": true, "in_use": false, "merged": true,
                    "uncommitted": false, "unpushed": false,
                    "personal": false, "last_used": 100}]}

free_bytes and target_free_bytes are nonnegative byte counts. Each record
has a unique nonblank string id, a nonnegative size in bytes and a kind of
worktree, cache or build (a build output). managed says the factory made
it, in_use that a worker holds it, merged that its change landed and
personal that it is not the factory's. uncommitted and unpushed mark work
that never left the machine. last_used is a number of seconds or null,
which counts as never used.

Only managed records that are not personal take part; the rest are left
out of the answer. One a worker uses, one with uncommitted changes or
unpushed commits and a worktree whose change has not merged are preserved
with the reason. Caches and build outputs have no change to merge, so
merged does not hold them. Candidates are ordered rebuildable first, then
least recently used, then id, and selected until free_bytes plus the
selected sizes reach target_free_bytes.

Writes one JSON object

    {"remove": [{"id": "a", "size": 400}],
     "preserved": [{"id": "b", "reason": "unpushed commits"}],
     "target_met": true}

target_met says whether removing everything in remove reaches the target.
Nothing is deleted, no network is used and no external state changes.
Malformed input writes an error to standard error, exits 2 and prints
nothing.
"""

import json
import math
import sys

KINDS = ("worktree", "cache", "build")
FIELDS = {"id", "size", "kind", "managed", "in_use", "merged",
          "uncommitted", "unpushed", "personal", "last_used"}
FLAGS = ("managed", "in_use", "merged", "uncommitted", "unpushed", "personal")


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("a JSON field occurs twice")
    return row


def amount(value, field):
    if isinstance(value, bool) or not isinstance(value, (int, float)) \
            or not math.isfinite(value) or value < 0:
        raise ValueError(f"{field} must be a nonnegative number")
    return value


def record(row, index):
    where = f"worktrees[{index}]"
    if not isinstance(row, dict) or row.keys() != FIELDS:
        raise ValueError(f"{where} needs exactly {', '.join(sorted(FIELDS))}")
    if not isinstance(row["id"], str) or not row["id"].strip():
        raise ValueError(f"{where}.id must be a nonblank string")
    if row["kind"] not in KINDS:
        raise ValueError(f"{where}.kind must be one of {', '.join(KINDS)}")
    for name in FLAGS:
        if not isinstance(row[name], bool):
            raise ValueError(f"{where}.{name} must be true or false")
    last_used = row["last_used"]
    if last_used is not None and (isinstance(last_used, bool)
                                  or not isinstance(last_used, (int, float))
                                  or not math.isfinite(last_used)):
        raise ValueError(f"{where}.last_used must be seconds or null")
    rec = {name: row[name] for name in FIELDS}
    rec["size"] = amount(rec["size"], f"{where}.size")
    rec["last_used"] = last_used if last_used is not None else 0
    return rec


def holds(rec):
    """Why a managed record stays, or None when it may go."""
    if rec["in_use"]:
        return "in use"
    if rec["uncommitted"]:
        return "uncommitted changes"
    if rec["unpushed"]:
        return "unpushed commits"
    if rec["kind"] == "worktree" and not rec["merged"]:
        return "not merged"
    return None


def plan(data):
    if not isinstance(data, dict) \
            or data.keys() != {"free_bytes", "target_free_bytes", "worktrees"}:
        raise ValueError(
            "expected an object with exactly free_bytes, target_free_bytes and worktrees")
    free = amount(data["free_bytes"], "free_bytes")
    target = amount(data["target_free_bytes"], "target_free_bytes")
    if not isinstance(data["worktrees"], list):
        raise ValueError("worktrees must be a list")

    seen, candidates, preserved = set(), [], []
    for index, row in enumerate(data["worktrees"]):
        rec = record(row, index)
        if rec["id"] in seen:
            raise ValueError(f"worktrees[{index}].id repeats")
        seen.add(rec["id"])
        if not rec["managed"] or rec["personal"]:
            continue
        reason = holds(rec)
        if reason:
            preserved.append({"id": rec["id"], "reason": reason})
        else:
            candidates.append(rec)

    candidates.sort(key=lambda rec: (rec["kind"] == "worktree",
                                     rec["last_used"], rec["id"]))
    remove = []
    for rec in candidates:
        if free >= target:
            break
        remove.append({"id": rec["id"], "size": rec["size"]})
        free += rec["size"]
    return {"remove": remove, "preserved": preserved, "target_met": free >= target}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          object_pairs_hook=unique)
        result = plan(data)
    except (ValueError, RecursionError) as error:
        print(f"worktree cleanup plan: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    sys.exit(main())
