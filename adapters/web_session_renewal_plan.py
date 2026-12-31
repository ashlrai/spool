#!/usr/bin/env python3
"""Decide which signed-in web sessions stay signed in, which get a renewal
write and which are signed out. Nothing is changed and no secret is seen.

Input, on stdin:

    {"now": 1000, "idle_timeout": 600, "absolute_lifetime": 5000,
     "min_renewal_interval": 60,
     "sessions": [{"id": "rec-1", "user_id": "u", "created_at": 100,
                   "last_activity_at": 900, "expires_at": 2000,
                   "revoked": false}],
     "requests": ["rec-1"]}

Times are Unix seconds. A session `id` is a non-secret record id, never a
cookie, session token or token hash, and it is the only session field that
comes out. `requests` are the record ids carried by incoming web requests.
`min_renewal_interval` is the smallest gap allowed between renewal writes.

Output, on stdout, one decision per requested id in first-seen order, a
repeated id answered once:

    {"decisions": [{"id": "rec-1", "action": "renew",
                    "last_activity_at": 1000, "expires_at": 1600}]}

`action` is

- "signed_out" with "reason" when the session cannot serve the request:
  "missing" (no record), "revoked", "expired" (expires_at is now or past),
  "idle" (last activity is at least idle_timeout ago) or "absolute" (created
  at least absolute_lifetime ago), checked in that order.
- "active" when the session is valid and less than min_renewal_interval has
  passed since the last persisted activity: no write is due.
- "renew" otherwise: persist last_activity_at as now and expires_at as the
  earlier of now + idle_timeout and created_at + absolute_lifetime, never
  below the session's current valid expiry.

Malformed input gives a message on stderr, exit 2 and nothing on stdout.
"""

import json
import sys


def text(value):
    if not isinstance(value, str) or not value:
        raise ValueError("expected text")
    return value


def time(value):
    if type(value) is not int or value < 0:
        raise ValueError("expected a time")
    return value


def decide(session_id, record, now, idle, lifetime, interval):
    if record is None:
        return {"id": session_id, "action": "signed_out", "reason": "missing"}
    created, activity, expires, revoked = record
    reason = None
    if revoked:
        reason = "revoked"
    elif expires <= now:
        reason = "expired"
    elif now - activity >= idle:
        reason = "idle"
    elif now - created >= lifetime:
        reason = "absolute"
    if reason:
        return {"id": session_id, "action": "signed_out", "reason": reason}
    if now - activity < interval:
        return {"id": session_id, "action": "active"}
    renewal = min(now + idle, created + lifetime)
    return {"id": session_id, "action": "renew",
            "last_activity_at": now, "expires_at": max(expires, renewal)}


def plan(request):
    if not isinstance(request, dict) or not isinstance(request.get("sessions"), list) \
            or not isinstance(request.get("requests"), list):
        raise ValueError("expected an object with sessions and requests")
    now = time(request.get("now"))
    idle = time(request.get("idle_timeout"))
    lifetime = time(request.get("absolute_lifetime"))
    interval = time(request.get("min_renewal_interval"))
    records = {}
    for record in request["sessions"]:
        if not isinstance(record, dict):
            raise ValueError("expected a session")
        session_id = text(record.get("id"))
        text(record.get("user_id"))
        session = (time(record.get("created_at")), time(record.get("last_activity_at")),
                   time(record.get("expires_at")), record.get("revoked"))
        if type(session[3]) is not bool or session_id in records:
            raise ValueError("expected a session")
        records[session_id] = session
    decisions, seen = [], set()
    for wanted in request["requests"]:
        session_id = text(wanted)
        if session_id not in seen:
            seen.add(session_id)
            decisions.append(decide(session_id, records.get(session_id),
                                    now, idle, lifetime, interval))
    return {"decisions": decisions}


def reject_constant(value):
    raise ValueError("expected a finite JSON number")


def unique(pairs):
    found = dict(pairs)
    if len(found) != len(pairs):
        raise ValueError("a name is there twice")
    return found


def main():
    try:
        request = json.loads(sys.stdin.buffer.read().decode("utf-8"),
                             parse_constant=reject_constant, object_pairs_hook=unique)
        out = json.dumps(plan(request))
    except (ValueError, RecursionError):
        # The message of a parser can quote the input, so it is not passed on.
        print("web_session_renewal_plan: stdin is not a request in JSON", file=sys.stderr)
        return 2
    print(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
