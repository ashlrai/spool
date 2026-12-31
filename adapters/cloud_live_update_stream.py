#!/usr/bin/env python3
"""Say what a reconnecting view of a cloud factory gets: the updates it missed,
or the snapshot. Nothing is changed.

Read one JSON object from standard input, for example

    {"user_id": "u", "factory_id": "f", "cursor": 1, "page_size": 100,
     "events": [{"user_id": "u", "factory_id": "f", "cursor": 2,
                 "task": {"task_id": "t", "title": "Build", "status": "done",
                          "updated_at": 900}}],
     "snapshot": {"user_id": "u", "factory_id": "f", "cursor": 2, "tasks": []}}

`user_id` is the signed-in user and `factory_id` the factory asked for. A cursor
is a nonnegative integer that counts the updates of one factory. The top `cursor`
is the last one the view received, or null. `page_size` is from 1 to 10000.
`tasks` in the snapshot has the same shape as `task` in an event. Only the four
task fields shown come out.

Output:

    {"kind": "updates", "cursor": 2, "more": false,
     "events": [{"cursor": 2, "task": {"task_id": "t", "title": "Build",
                                      "status": "done", "updated_at": 900}}]}

Only events of this user and factory count, up to the cursor of the snapshot.
"kind" is "updates" with the events after the cursor, oldest first, where `more`
says that another page remains. It is "snapshot", with `tasks` in place of
`events`, when there is no cursor, or when the cursor is before the earliest kept event
minus one, or behind the snapshot with no event kept.
It is "not_found" when the snapshot is not this user's factory, and
"future_cursor" when the cursor is past the snapshot. Those two say no more.

Malformed input gives a message on stderr, exit 2 and nothing on stdout. So do
two events with one cursor that show different tasks.
"""

import json
import math
import sys

PAGE = 10000


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def text(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    value.encode()  # A lone surrogate cannot be written out.
    return value


def cursor(value):
    if type(value) is not int or value < 0:
        raise ValueError("a cursor must be a nonnegative integer")
    return value


def public(task):
    if not isinstance(task, dict):
        raise ValueError("a task must be an object")
    title, updated = task["title"], task["updated_at"]
    if not isinstance(title, str):
        raise ValueError("title must be a string")
    title.encode()
    if type(updated) not in (int, float) or not 0 <= updated < math.inf:
        raise ValueError("updated_at must be a nonnegative number")
    return {"task_id": text(task["task_id"], "task_id"), "title": title,
            "status": text(task["status"], "status"), "updated_at": updated}


def owner(row, field):
    if not isinstance(row, dict):
        raise ValueError(f"{field} must be an object")
    return text(row["user_id"], "user_id"), text(row["factory_id"], "factory_id")


def stream(data):
    if not isinstance(data, dict):
        raise ValueError("expected a JSON object")
    wanted = owner(data, "input")
    last = None if data["cursor"] is None else cursor(data["cursor"])
    size = data["page_size"]
    if type(size) is not int or not 1 <= size <= PAGE:
        raise ValueError(f"page_size must be an integer from 1 to {PAGE}")
    snapshot, rows = data["snapshot"], data["events"]
    whose = owner(snapshot, "snapshot")
    newest = cursor(snapshot["cursor"])
    if not isinstance(snapshot["tasks"], list) or not isinstance(rows, list):
        raise ValueError("tasks and events must be lists")
    tasks = [public(task) for task in snapshot["tasks"]]

    events = {}
    for row in rows:
        mine = owner(row, "an event") == wanted
        number, task = cursor(row["cursor"]), public(row["task"])
        if mine and events.setdefault(number, task) != task:
            raise ValueError("two events share a cursor and differ")

    if whose != wanted:
        return {"kind": "not_found"}
    if last is not None and last > newest:
        return {"kind": "future_cursor"}
    # What is kept starts at the earliest event, so a cursor before it has a gap.
    expired = last is not None and last < newest and (not events or last < min(events) - 1)
    if last is None or expired:
        return {"kind": "snapshot", "cursor": newest, "more": False, "tasks": tasks}
    after = sorted(n for n in events if last < n <= newest)
    page = after[:size]
    reached = page[-1] if page else last
    return {"kind": "updates", "cursor": reached, "more": reached < newest,
            "events": [{"cursor": n, "task": events[n]} for n in page]}


if __name__ == "__main__":
    try:
        report = stream(json.loads(sys.stdin.buffer.read().decode(), object_pairs_hook=unique))
    except (KeyError, ValueError, RecursionError) as error:
        detail = f"missing field {error}" if isinstance(error, KeyError) else error
        print(f"cloud live update stream: {detail}", file=sys.stderr)
        sys.exit(2)
    print(json.dumps(report, separators=(",", ":")))
