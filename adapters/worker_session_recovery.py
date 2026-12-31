#!/usr/bin/env python3
"""Plan recovery for worker sessions that exited without finishing.

Read one UTF-8 JSON object from standard input:

    {"now": 100, "retry_limit": 2,
     "sessions": [{"issue": 1317, "state": "exited", "last_activity": 90,
                   "branch": "agent/1317",
                   "result": {"finished": false, "uncommitted": true,
                              "pushed": false}}],
     "pull_requests": [{"number": 42, "closes": 1317, "state": "open",
                        "branch": "agent/1317"}],
     "issues": [{"number": 1317, "state": "open"}]}

Times are nonnegative whole Unix seconds. retry_limit is a nonnegative
integer. A session's state is running or exited, branch is a nonblank
string or null, and result is null or an object whose finished,
uncommitted and pushed flags are booleans. A pull request's state is open,
merged or closed, and closes is the issue it closes. An issue's state is
open or closed.

Print {"plans": [...]} with one plan per issue, in the order issues first
appear in sessions. Only issues holding a session that exited without
finishing get a plan:

- "done": a merged pull request closes the issue.
- "continue": an open pull request closes it; go on with that pull
  request on its existing branch.
- "resume": the latest such session still holds uncommitted or pushed
  work; resume it in the same working copy and preserve that work.
- "start": no work exists and the recorded starts are under the retry
  limit; begin one fresh start.
- "repair": the recorded starts reached the retry limit; report the
  issue for repair.

Sessions still running and sessions whose issue is not listed as open
are ignored, except that a merged pull request still reports done. No
plan deletes a branch or discards changes. Malformed input writes an
error on standard error, exits 2 and writes nothing to standard output.
"""

import json
import sys


def fail(message):
    sys.stderr.write(message + "\n")
    raise SystemExit(2)


def whole(value, field):
    if type(value) is not int or value < 0:
        fail(f"{field} must be nonnegative whole Unix seconds")
    return value


def positive(value, field):
    if type(value) is not int or value < 1:
        fail(f"{field} must be a positive integer")
    return value


def branch_name(value, field):
    if value is not None and (not isinstance(value, str) or not value.strip()):
        fail(f"{field} must be a nonblank string or null")
    return value


def flag(result, name):
    value = result.get(name, False)
    if type(value) is not bool:
        fail(f"result.{name} must be a boolean")
    return value


def read_session(raw, index):
    where = f"sessions[{index}]"
    if not isinstance(raw, dict):
        fail(f"{where} must be an object")
    if raw.get("state") not in ("running", "exited"):
        fail(f"{where}.state must be running or exited")
    result = raw.get("result")
    if result is not None and not isinstance(result, dict):
        fail(f"{where}.result must be an object or null")
    return {
        "issue": positive(raw.get("issue"), f"{where}.issue"),
        "state": raw["state"],
        "last_activity": whole(raw.get("last_activity"), f"{where}.last_activity"),
        "branch": branch_name(raw.get("branch"), f"{where}.branch"),
        "finished": flag(result or {}, "finished"),
        "work": flag(result or {}, "uncommitted") or flag(result or {}, "pushed"),
    }


def read_request(raw, index):
    where = f"pull_requests[{index}]"
    if not isinstance(raw, dict):
        fail(f"{where} must be an object")
    if raw.get("state") not in ("open", "merged", "closed"):
        fail(f"{where}.state must be open, merged or closed")
    return {
        "number": positive(raw.get("number"), f"{where}.number"),
        "closes": positive(raw.get("closes"), f"{where}.closes"),
        "state": raw["state"],
        "branch": branch_name(raw.get("branch"), f"{where}.branch"),
    }


def read_issue(raw, index):
    where = f"issues[{index}]"
    if not isinstance(raw, dict):
        fail(f"{where} must be an object")
    if raw.get("state") not in ("open", "closed"):
        fail(f"{where}.state must be open or closed")
    return positive(raw.get("number"), f"{where}.number"), raw["state"]


def choose_request(requests, sessions):
    branches = {s["branch"] for s in sessions}
    for request in requests:
        if request["branch"] in branches:
            return request
    return requests[0]


def plan(data):
    if not isinstance(data, dict):
        fail("input is not an object")
    now = whole(data.get("now"), "now")
    limit = data.get("retry_limit")
    if type(limit) is not int or limit < 0:
        fail("retry_limit must be a nonnegative integer")
    if not isinstance(data.get("sessions"), list):
        fail("sessions must be an array")
    if not isinstance(data.get("pull_requests"), list):
        fail("pull_requests must be an array")
    if not isinstance(data.get("issues"), list):
        fail("issues must be an array")

    sessions = {}
    for index, raw in enumerate(data["sessions"]):
        seen = read_session(raw, index)
        sessions.setdefault(seen["issue"], []).append(seen)
    requests = {}
    for index, raw in enumerate(data["pull_requests"]):
        seen = read_request(raw, index)
        requests.setdefault(seen["closes"], []).append(seen)
    states = {}
    for index, raw in enumerate(data["issues"]):
        number, state = read_issue(raw, index)
        states[number] = state

    plans = []
    for issue, rows in sessions.items():
        merged = sorted(p for p in requests.get(issue, []) if p["state"] == "merged")
        if merged:
            plans.append({"issue": issue, "action": "done",
                          "pull_request": merged[0]["number"]})
            continue
        if states.get(issue) != "open" or any(s["state"] == "running" for s in rows):
            continue
        unfinished = [s for s in rows if not s["finished"]]
        if not unfinished:
            continue
        open_requests = sorted(
            (p for p in requests.get(issue, []) if p["state"] == "open"),
            key=lambda p: p["number"])
        if open_requests:
            request = choose_request(open_requests, unfinished)
            plans.append({"issue": issue, "action": "continue",
                          "pull_request": request["number"],
                          "branch": request["branch"]})
            continue
        holders = [s for s in unfinished if s["work"]]
        if holders:
            latest = max(holders, key=lambda s: s["last_activity"])
            plans.append({"issue": issue, "action": "resume",
                          "branch": latest["branch"], "preserve": True,
                          "idle_seconds": max(0, now - latest["last_activity"])})
            continue
        if len(rows) < limit:
            plans.append({"issue": issue, "action": "start", "attempt": len(rows) + 1})
        else:
            plans.append({"issue": issue, "action": "repair", "starts": len(rows),
                          "reason": "retry limit reached"})
    return {"plans": plans}


def unique(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        fail("a JSON field occurs twice")
    return fields


def reject_constant(value):
    fail(f"invalid JSON number {value}")


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                          object_pairs_hook=unique, parse_constant=reject_constant)
    except (json.JSONDecodeError, UnicodeDecodeError, RecursionError):
        fail("input is not JSON")
    json.dump(plan(data), sys.stdout, separators=(",", ":"))
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
