#!/usr/bin/env python3
"""Combine a burst of factory events into one prompt round per user and factory.

Read one JSON object from standard input, for example

    {"now": 9000, "debounce_seconds": 20, "max_wait_seconds": 600,
     "running": ["factory-2"],
     "processed": {"factory-1": ["evt-0"]},
     "events": [
       {"id": "evt-1", "user": "u-ada", "factory": "factory-1",
        "kind": "new_issue", "subject": "spool#42", "received_at": 8950},
       {"id": "evt-2", "user": "u-ada", "factory": "factory-1",
        "kind": "new_issue", "subject": "spool#42", "received_at": 8990}]}

All times are seconds on one clock and received_at is never later than now.
kind is new_issue, failed_check, job_finished or computer_returned; subject
names what the event is about. running holds the ids of factories whose round
is in progress, and processed maps a factory to the event ids a round already
took. running and processed may be left out and then mean none.

An event already in processed, or a second event with the same factory, user
and id, is dropped. The rest group by user and factory. Inside a group the
latest event of each kind and subject stands for the whole slot and covers the
ids of the ones it replaces. A group is due once its newest event is
debounce_seconds old or its oldest has waited max_wait_seconds; a job_finished
event is due at its own received_at. A group on a running factory joins its
one follow-up round instead.

Write one JSON object:

    {"rounds": [{"user": "u-ada", "factory": "factory-1", "at": 8970,
                 "events": [{"id": "evt-2", "kind": "new_issue",
                             "subject": "spool#42", "received_at": 8990}],
                 "event_ids": ["evt-1", "evt-2"]}],
     "deferred": [{"user": "u-bo", "factory": "factory-2",
                   "events": [...], "event_ids": [...]}],
     "wake_at": 9010}

rounds holds the due groups of free factories, earliest at first, then by
factory and user. at is the second the group became due, never later than
now, so each listed round starts at once. event_ids names every id the round
covers, so all of them can be marked processed after it. deferred holds the
groups that wait on a running factory's follow-up round, ordered by factory
and user. wake_at is the next second a still-waiting group turns due, or null
when nothing waits. Nothing is sent anywhere and nothing outside standard
output changes.

Malformed input writes an error to standard error, exits 2 and prints nothing
to standard output.
"""

import json
import math
import sys

KINDS = ("new_issue", "failed_check", "job_finished", "computer_returned")


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("a field is there twice")
    return row


def constant(name):
    raise ValueError(f"{name} is not a number")


def moment(value, name):
    if not isinstance(value, (int, float)) or isinstance(value, bool) or not math.isfinite(value):
        raise ValueError(f"{name} must be a finite number of seconds")
    if value < 0:
        raise ValueError(f"{name} must not be negative")
    return value


def text(value, name):
    if not isinstance(value, str) or not value:
        raise ValueError(f"{name} must be a nonempty string")
    return value


def listing(value, name):
    if not isinstance(value, list):
        raise ValueError(f"{name} must be a list")
    return value


def event(row, index, now):
    if not isinstance(row, dict):
        raise ValueError(f"events[{index}] must be an object")
    received = moment(row.get("received_at"), f"events[{index}].received_at")
    if received > now:
        raise ValueError(f"events[{index}].received_at is later than now")
    kind = row.get("kind")
    if kind not in KINDS:
        raise ValueError(f"events[{index}].kind is one of {', '.join(KINDS)}")
    return {
        "id": text(row.get("id"), f"events[{index}].id"),
        "user": text(row.get("user"), f"events[{index}].user"),
        "factory": text(row.get("factory"), f"events[{index}].factory"),
        "kind": kind,
        "subject": text(row.get("subject"), f"events[{index}].subject"),
        "received_at": received,
    }


def processed_ids(value):
    if value is None:
        return {}
    if not isinstance(value, dict):
        raise ValueError("processed must be an object")
    out = {}
    for factory, ids in value.items():
        out[factory] = {
            text(one, f"processed[{factory}][{i}]")
            for i, one in enumerate(listing(ids, f"processed[{factory}]"))
        }
    return out


def running_set(value):
    if value is None:
        return set()
    out = set()
    for i, one in enumerate(listing(value, "running")):
        name = text(one, f"running[{i}]")
        if name in out:
            raise ValueError(f"running[{i}] is there twice")
        out.add(name)
    return out


def collect(data):
    """The deduplicated events, grouped by user and factory, in input order."""
    now = moment(data.get("now"), "now")
    done = processed_ids(data.get("processed"))
    seen, groups, order = set(), {}, []
    for i, row in enumerate(listing(data.get("events"), "events")):
        item = event(row, i, now)
        if item["id"] in done.get(item["factory"], ()):
            continue
        key = (item["factory"], item["user"], item["id"])
        if key in seen:
            continue
        seen.add(key)
        where = (item["user"], item["factory"])
        if where not in groups:
            groups[where] = {"latest": {}, "covered": []}
            order.append(where)
        group = groups[where]
        group["covered"].append((item["received_at"], item["id"]))
        slot = (item["kind"], item["subject"])
        kept = group["latest"].get(slot)
        if kept is None or item["received_at"] > kept["received_at"]:
            group["latest"][slot] = item
    return now, groups, order


def summary(group, user, factory):
    """One group as a round-sized share of events."""
    kept = sorted(group["latest"].values(), key=lambda e: (e["received_at"], e["id"]))
    return {
        "user": user,
        "factory": factory,
        "events": [
            {"id": e["id"], "kind": e["kind"], "subject": e["subject"], "received_at": e["received_at"]}
            for e in kept
        ],
        "event_ids": [ident for _, ident in sorted(group["covered"])],
    }


def plan(data):
    if not isinstance(data, dict):
        raise ValueError("the input must be an object")
    now, groups, order = collect(data)
    debounce = moment(data.get("debounce_seconds"), "debounce_seconds")
    max_wait = moment(data.get("max_wait_seconds"), "max_wait_seconds")
    running = running_set(data.get("running"))
    rounds, deferred, waiting = [], [], []
    for user, factory in order:
        group = groups[(user, factory)]
        if factory in running:
            deferred.append(summary(group, user, factory))
            continue
        times = [at for at, _ in group["covered"]]
        due = min(max(times) + debounce, min(times) + max_wait)
        for kept in group["latest"].values():
            if kept["kind"] == "job_finished":
                due = min(due, kept["received_at"])
        if due <= now:
            row = summary(group, user, factory)
            row["at"] = due
            rounds.append(row)
        else:
            waiting.append(due)
    rounds.sort(key=lambda row: (row["at"], row["factory"], row["user"]))
    deferred.sort(key=lambda row: (row["factory"], row["user"]))
    return {"rounds": rounds, "deferred": deferred, "wake_at": min(waiting) if waiting else None}


def main():
    try:
        data = json.loads(
            sys.stdin.buffer.read().decode("utf-8"),
            object_pairs_hook=unique, parse_constant=constant,
        )
        output = json.dumps(plan(data), sort_keys=True)
    except (ValueError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
