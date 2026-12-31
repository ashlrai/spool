#!/usr/bin/env python3
"""Show a signed-in person their web and device sessions, so they can pick one to
sign out. Nothing is changed.

Input, on stdin:

    {"now": 1000, "user_id": "u", "current_session_id": "s",
     "sessions": [{"id": "s", "user_id": "u", "kind": "web", "label": "Laptop",
                   "created_at": 100, "last_used_at": 900, "expires_at": 2000,
                   "revoked_at": null}]}

Times are Unix seconds. `kind` is web or device. Other fields of a session are
ignored.

Output:

    {"sessions": [{"ref": "...", "kind": "web", "label": "Laptop", "created_at": 100,
                   "last_used_at": 900, "expires_at": 2000, "current": true}],
     "expired": 0, "revoked": 0}

Only this user's sessions are read into the answer. Active ones are listed, the
last used first. Expired and revoked ones are only counted. `ref` is a SHA-256
made from the session id, which itself never comes out.

Malformed input gives a message on stderr, exit 2 and nothing on stdout.
"""

import hashlib
import json
import sys

KINDS = ("web", "device")
TIMES = ("created_at", "last_used_at", "expires_at")


def text(value):
    if not isinstance(value, str) or not value:
        raise ValueError("expected text")
    return value


def time(value):
    if type(value) is not int or value < 0:
        raise ValueError("expected a time")
    return value


def reference(session_id):
    named = "spool.web-session.ref.v1\0" + session_id
    return hashlib.sha256(named.encode("utf-8")).hexdigest()


def overview(request):
    if not isinstance(request, dict) or not isinstance(request.get("sessions"), list):
        raise ValueError("expected an object with sessions")
    now = time(request.get("now"))
    user = text(request.get("user_id"))
    current = text(request.get("current_session_id"))
    active, expired, revoked, seen = [], 0, 0, set()
    for record in request["sessions"]:
        if not isinstance(record, dict) or "revoked_at" not in record:
            raise ValueError("expected a session")
        session_id, owner = text(record.get("id")), text(record.get("user_id"))
        kind, label = record.get("kind"), record.get("label")
        times = {name: time(record.get(name)) for name in TIMES}
        ended = record["revoked_at"]
        if ended is not None:
            time(ended)
        if kind not in KINDS or not isinstance(label, str) or session_id in seen:
            raise ValueError("expected a session")
        seen.add(session_id)
        if owner != user:
            continue
        if ended is not None:
            revoked += 1
        elif times["expires_at"] <= now:
            expired += 1
        else:
            active.append({"ref": reference(session_id), "kind": kind, "label": label,
                           **times, "current": session_id == current})
    active.sort(key=lambda row: (-row["last_used_at"], row["ref"]))
    return {"sessions": active, "expired": expired, "revoked": revoked}


def unique(pairs):
    found = dict(pairs)
    if len(found) != len(pairs):
        raise ValueError("a name is there twice")
    return found


def main():
    try:
        request = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique)
        out = json.dumps(overview(request))
    except (ValueError, RecursionError):
        # The message of a parser can quote the input, so it is not passed on.
        print("web_session_overview: stdin is not a request in JSON", file=sys.stderr)
        return 2
    print(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
