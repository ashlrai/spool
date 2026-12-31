#!/usr/bin/env python3
"""Keep the device-code sign-in states of one login.

Read one JSON object from standard input:

    {"now": 1000, "seed": "made-up", "interval": 5, "ttl": 600,
     "steps": [{"do": "start"}, {"do": "poll"}, {"do": "confirm", "user_code": "ABCD-EFGH"},
               {"do": "poll"}, {"do": "expire"}]}

`now` is a Unix second. Codes come from `seed`, never from a real secret.
`interval` and `ttl` default to 5 and 600. Each step is start, poll, confirm
or expire.

Start writes a device code, a user code, a verification URI and the interval.
Poll before confirm writes `authorization_pending`. A poll sooner than the
interval writes `slow_down`. After confirm, one poll writes a device token.
A later poll writes `used` and no token. After expiry, poll writes `expired`.
Confirm of an unknown user code is refused.

Output is one JSON object with a `results` list, one entry per step.
Malformed input writes a message on stderr, exits 2 and writes nothing on
stdout.
"""

from __future__ import annotations

import hashlib
import json
import sys


def fail(message: str) -> None:
    print(message, file=sys.stderr)
    raise SystemExit(2)


def codes(seed: str, now: int) -> tuple[str, str]:
    digest = hashlib.sha256(f"{seed}:{now}".encode()).hexdigest()
    device = f"dev_{digest[:16]}"
    user = f"{digest[16:20].upper()}-{digest[20:24].upper()}"
    return device, user


def run(payload: object) -> dict:
    if not isinstance(payload, dict):
        fail("input must be an object")
    now = payload.get("now")
    seed = payload.get("seed")
    steps = payload.get("steps")
    interval = payload.get("interval", 5)
    ttl = payload.get("ttl", 600)
    if not isinstance(now, int) or isinstance(now, bool):
        fail("now must be an integer")
    if not isinstance(seed, str) or not seed:
        fail("seed must be a nonempty string")
    if not isinstance(interval, int) or isinstance(interval, bool) or interval < 1:
        fail("interval must be a positive integer")
    if not isinstance(ttl, int) or isinstance(ttl, bool) or ttl < 1:
        fail("ttl must be a positive integer")
    if not isinstance(steps, list):
        fail("steps must be a list")

    state = None
    results = []
    clock = now
    for step in steps:
        if not isinstance(step, dict) or not isinstance(step.get("do"), str):
            fail("each step needs a do field")
        action = step["do"]
        if "now" in step:
            if not isinstance(step["now"], int) or isinstance(step["now"], bool):
                fail("step now must be an integer")
            clock = step["now"]
        if action == "start":
            device, user = codes(seed, clock)
            state = {
                "device_code": device,
                "user_code": user,
                "started": clock,
                "expires": clock + ttl,
                "confirmed": False,
                "used": False,
                "last_poll": None,
            }
            results.append({
                "device_code": device,
                "user_code": user,
                "verification_uri": "https://spoolsf.com/cloud/device",
                "interval": interval,
            })
        elif action == "poll":
            if state is None:
                fail("poll before start")
            if clock >= state["expires"]:
                results.append({"status": "expired"})
                continue
            if state["used"]:
                results.append({"status": "used"})
                continue
            last = state["last_poll"]
            if last is not None and clock - last < interval:
                results.append({"status": "slow_down"})
                continue
            state["last_poll"] = clock
            if not state["confirmed"]:
                results.append({"status": "authorization_pending"})
                continue
            token = "tok_" + hashlib.sha256(state["device_code"].encode()).hexdigest()[:16]
            state["used"] = True
            results.append({"status": "ok", "device_token": token})
        elif action == "confirm":
            if state is None:
                fail("confirm before start")
            user_code = step.get("user_code")
            if user_code != state["user_code"]:
                results.append({"status": "refused"})
                continue
            if clock >= state["expires"]:
                results.append({"status": "expired"})
                continue
            state["confirmed"] = True
            results.append({"status": "confirmed"})
        elif action == "expire":
            if state is None:
                fail("expire before start")
            state["expires"] = clock
            results.append({"status": "expired"})
        else:
            fail("unknown step")
    return {"results": results}


def main() -> None:
    raw = sys.stdin.read()
    try:
        payload = json.loads(raw)
    except json.JSONDecodeError:
        fail("input is not JSON")
    json.dump(run(payload), sys.stdout, separators=(",", ":"))
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
