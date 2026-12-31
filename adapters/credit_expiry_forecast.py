#!/usr/bin/env python3
"""Forecast when prepaid credit expires or runs out.

Reads one JSON object from stdin and writes one JSON object to stdout.

Input:
  now: when the forecast is made, in seconds,
  user_id: the customer the packs and spending belong to,
  window_seconds: the observation window that ends at now,
  packs: each with id, purchased_at, remaining and optional expires_at,
  spending: each with amount and at.

Spending records inside [now - window_seconds, now] give a constant spend
per day. Packs that expired at or before now are not spent; their
remaining amounts come back in expired. The rest are spent in expiry
order, packs without expiry last. When a pack expires with credit left,
the rest is projected to expire then and the next pack takes over.

Output:
  projection: always true; every number here is a projection,
  user_id, daily_spend and order: pack ids in consumption order,
  exhausted_at: when usable credit runs out, null when daily_spend is 0,
  expired and projected_expired: id, amount and expiry at, for credit
  already gone and credit the forecast expects to expire unused.

Malformed input writes one line to stderr, nothing to stdout, and exits 2.
"""

import json
import math
import sys

DAY = 86400


class Bad(ValueError):
    pass


def text(value, name):
    if not isinstance(value, str) or not value:
        raise Bad(f"{name} must be a non-empty string")
    return value


def number(value, name):
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise Bad(f"{name} must be a number")
    if not math.isfinite(value) or value < 0:
        raise Bad(f"{name} must be a finite nonnegative number")
    return float(value)


def forecast(raw):
    if not isinstance(raw, dict):
        raise Bad("input must be a JSON object")
    now = number(raw.get("now"), "now")
    user = text(raw.get("user_id"), "user_id")
    window = number(raw.get("window_seconds"), "window_seconds")
    if window <= 0:
        raise Bad("window_seconds must be positive")
    spending = raw.get("spending")
    if not isinstance(spending, list):
        raise Bad("spending must be a list")
    since = now - window
    total = 0.0
    for i, item in enumerate(spending):
        if not isinstance(item, dict):
            raise Bad(f"spending[{i}] must be an object")
        amount = number(item.get("amount"), f"spending[{i}].amount")
        at = number(item.get("at"), f"spending[{i}].at")
        if since <= at <= now:
            total += amount
    daily = total / window * DAY
    if not math.isfinite(daily):
        raise Bad("spending is too large to forecast")

    packs = raw.get("packs")
    if not isinstance(packs, list):
        raise Bad("packs must be a list")
    expired, live, seen = [], [], set()
    for i, item in enumerate(packs):
        if not isinstance(item, dict):
            raise Bad(f"packs[{i}] must be an object")
        pid = text(item.get("id"), f"packs[{i}].id")
        if pid in seen:
            raise Bad("pack ids must be unique")
        seen.add(pid)
        pack = {
            "id": pid,
            "purchased_at": number(item.get("purchased_at"), f"packs[{i}].purchased_at"),
            "remaining": number(item.get("remaining"), f"packs[{i}].remaining"),
        }
        expiry = item.get("expires_at")
        if expiry is not None:
            expiry = number(expiry, f"packs[{i}].expires_at")
            if expiry < pack["purchased_at"]:
                raise Bad(f"packs[{i}].expires_at must be at or after purchased_at")
        if expiry is not None and expiry <= now:
            expired.append({"id": pid, "amount": pack["remaining"], "at": expiry})
        else:
            pack["expires_at"] = expiry
            live.append(pack)

    live.sort(key=lambda p: (p["expires_at"] is None, p["expires_at"] or 0,
                             p["purchased_at"], p["id"]))
    projected, order = [], []
    t = now
    for pack in live:
        order.append(pack["id"])
        expiry = pack["expires_at"]
        run_out = t + pack["remaining"] / daily * DAY if daily else float("inf")
        if expiry is not None and expiry < run_out:
            rest = pack["remaining"] - daily * (expiry - t) / DAY
            if rest > 0:
                projected.append({"id": pack["id"], "amount": rest, "at": expiry})
            t = expiry
        else:
            t = run_out
    return {
        "projection": True,
        "user_id": user,
        "daily_spend": daily,
        "exhausted_at": t if daily and math.isfinite(t) else None,
        "expired": expired,
        "projected_expired": projected,
        "order": order,
    }


def main():
    try:
        raw = json.load(sys.stdin)
        out = forecast(raw)
    except (Bad, json.JSONDecodeError, UnicodeDecodeError) as err:
        print(err if isinstance(err, Bad) else "input is not valid JSON", file=sys.stderr)
        return 2
    json.dump(out, sys.stdout, separators=(",", ":"))
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
