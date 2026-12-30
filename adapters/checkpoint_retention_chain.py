#!/usr/bin/env python3
"""Free checkpoint storage while every hosted factory keeps a restore path.

Read one JSON object from standard input:

    {"now": 1000, "keep": 2,
     "factories": [{"user": "u1", "factory": "f1"}],
     "checkpoints": [{"id": "c2", "user": "u1", "factory": "f1",
                      "parent": "c1", "created": 300,
                      "confirmed": true, "size": 40}]}

"now" is a nonnegative number of seconds; no checkpoint may be created
after it. "keep" is a nonnegative integer: how many of each factory's
newest confirmed checkpoints must stay restorable. Each entry of
"factories" names a "user" and a "factory", both nonblank strings, and
the pair may not repeat; the same factory id under another user is a
different factory. Each checkpoint has a nonblank string "id" unique
across the whole input, the "user" and "factory" pair that owns it
(which must be listed), a "parent" checkpoint id or null, a finite
"created" time, a boolean "confirmed" flag and a nonnegative byte
"size". A checkpoint with a parent is a delta that cannot be restored
without it.

For every factory, in input order, the newest "keep" confirmed
checkpoints stay; created time decides, and a tie breaks by checkpoint
id. Every ancestor reachable through "parent" links stays too, so each
kept delta restores in full; a link is never followed into another
user's or factory's records. An unconfirmed checkpoint newer than the
factory's latest confirmed checkpoint stays, since it may still
confirm. When a factory has no confirmed checkpoint, all of its
unconfirmed ones stay. Everything else of that factory is proposed for
deletion.

Write one JSON object:

    {"factories": [{"user": "u1", "factory": "f1",
                    "kept": ["c1", "c2"], "delete": ["c0"],
                    "saved_bytes": 50}]}

"kept" and "delete" hold checkpoint ids in sorted order and
"saved_bytes" sums the sizes in "delete". If a kept checkpoint's parent
is missing, belongs to another user or factory, or the chain cycles,
the factory is reported instead and nothing of it is proposed:

    {"user": "u1", "factory": "f1", "kept": ["c0", "c1"],
     "delete": [], "saved_bytes": 0,
     "problem": "checkpoint \"c1\" has missing parent \"c9\""}

Nothing is deleted, the network is not used and no external state
changes. Malformed input writes an error to standard error, exits 2
and prints nothing.
"""

import json
import math
import sys

FACTORY_FIELDS = {"user", "factory"}
CHECKPOINT_FIELDS = {"id", "user", "factory", "parent", "created",
                     "confirmed", "size"}


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("a JSON field occurs twice")
    return obj


def nonblank(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    value.encode("utf-8")  # Reject lone surrogates before output repeats them.
    return value


def finite(value, field):
    if isinstance(value, bool) or not isinstance(value, (int, float)) \
            or not math.isfinite(value):
        raise ValueError(f"{field} must be a finite number")
    return value


def owners(rows):
    if not isinstance(rows, list):
        raise ValueError("factories must be a list")
    order, seen = [], set()
    for index, row in enumerate(rows):
        where = f"factories[{index}]"
        if not isinstance(row, dict) or row.keys() != FACTORY_FIELDS:
            raise ValueError(
                f"{where} needs exactly {', '.join(sorted(FACTORY_FIELDS))}")
        owner = (nonblank(row["user"], f"{where}.user"),
                 nonblank(row["factory"], f"{where}.factory"))
        if owner in seen:
            raise ValueError(f"{where} repeats a factory")
        seen.add(owner)
        order.append(owner)
    return order


def checkpoints(rows, known, now):
    if not isinstance(rows, list):
        raise ValueError("checkpoints must be a list")
    by_id = {}
    for index, row in enumerate(rows):
        where = f"checkpoints[{index}]"
        if not isinstance(row, dict) or row.keys() != CHECKPOINT_FIELDS:
            raise ValueError(
                f"{where} needs exactly {', '.join(sorted(CHECKPOINT_FIELDS))}")
        ident = nonblank(row["id"], f"{where}.id")
        owner = (nonblank(row["user"], f"{where}.user"),
                 nonblank(row["factory"], f"{where}.factory"))
        if owner not in known:
            raise ValueError(f"{where} names a factory that is not listed")
        parent = row["parent"]
        if parent is not None:
            nonblank(parent, f"{where}.parent")
        created = finite(row["created"], f"{where}.created")
        if created > now:
            raise ValueError(f"{where}.created is in the future")
        if type(row["confirmed"]) is not bool:
            raise ValueError(f"{where}.confirmed must be true or false")
        size = finite(row["size"], f"{where}.size")
        if size < 0:
            raise ValueError(f"{where}.size must be nonnegative")
        if ident in by_id:
            raise ValueError(f"{where}.id repeats")
        by_id[ident] = dict(id=ident, owner=owner, parent=parent,
                            created=created, confirmed=row["confirmed"],
                            size=size)
    return by_id


def chain_problem(start, by_id, owner, kept):
    """Keep the ancestors one kept checkpoint needs, or say why it cannot restore."""
    path = set()
    current = start
    while True:
        if current in path:
            return f'checkpoint "{start}" has a cycle through "{current}"'
        path.add(current)
        kept.add(current)
        parent = by_id[current]["parent"]
        if parent is None:
            return None
        above = by_id.get(parent)
        if above is None:
            return f'checkpoint "{current}" has missing parent "{parent}"'
        if above["owner"] != owner:
            return (f'checkpoint "{current}" has parent "{parent}" '
                    "in another factory")
        current = parent


def retention(owner, records, keep, by_id):
    confirmed = sorted((rec for rec in records if rec["confirmed"]),
                       key=lambda rec: (rec["created"], rec["id"]), reverse=True)
    kept = {rec["id"] for rec in confirmed[:keep]}
    latest = (confirmed[0]["created"], confirmed[0]["id"]) if confirmed else None
    for rec in records:
        if not rec["confirmed"] and (latest is None
                                     or (rec["created"], rec["id"]) > latest):
            kept.add(rec["id"])
    problem = None
    for start in sorted(kept):
        problem = chain_problem(start, by_id, owner, kept)
        if problem:
            break
    entry = {"user": owner[0], "factory": owner[1]}
    if problem:
        entry.update(kept=sorted(rec["id"] for rec in records), delete=[],
                     saved_bytes=0, problem=problem)
        return entry
    delete = sorted(rec["id"] for rec in records if rec["id"] not in kept)
    entry.update(kept=sorted(kept), delete=delete,
                 saved_bytes=sum(by_id[ident]["size"] for ident in delete))
    return entry


def plan(data):
    fields = {"now", "keep", "factories", "checkpoints"}
    if not isinstance(data, dict) or data.keys() != fields:
        raise ValueError(
            "expected an object with exactly now, keep, factories and checkpoints")
    now = finite(data["now"], "now")
    if now < 0:
        raise ValueError("now must be nonnegative")
    keep = data["keep"]
    if type(keep) is not int or keep < 0:
        raise ValueError("keep must be a nonnegative integer")
    order = owners(data["factories"])
    by_id = checkpoints(data["checkpoints"], set(order), now)
    grouped = {owner: [] for owner in order}
    for rec in by_id.values():
        grouped[rec["owner"]].append(rec)
    return {"factories": [retention(owner, grouped[owner], keep, by_id)
                          for owner in order]}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          object_pairs_hook=unique)
        result = plan(data)
        out = json.dumps(result, separators=(",", ":"), allow_nan=False)
    except (ValueError, RecursionError) as error:
        print(f"checkpoint retention chain: {error}", file=sys.stderr)
        return 2
    print(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
