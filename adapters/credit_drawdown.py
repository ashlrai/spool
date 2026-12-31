#!/usr/bin/env python3
"""Draw prepaid credit packs down before a card is charged.

Reads one JSON object from stdin and writes one JSON object to stdout.

Input:
  packs: each with id, bought_at, amount and left. amount is 20, 50 or 100.
  charges: each with id, at and amount.

Charges apply in time order, then id. Packs are used oldest first, then id.
Each charge reports how much came from credit and how much is owed to the
card. A repeated charge id counts once. Packs left are returned in the same
oldest-first order.

Malformed input writes one line to stderr, nothing to stdout, and exits 2.
"""

import json
import sys

PACKS = {20, 50, 100}


class Bad(ValueError):
    pass


def text(value, name):
    if not isinstance(value, str) or not value:
        raise Bad(f"{name} must be a non-empty string")
    return value


def number(value, name):
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise Bad(f"{name} must be a number")
    if value < 0:
        raise Bad(f"{name} must not be negative")
    return float(value)


def draw(raw):
    if not isinstance(raw, dict):
        raise Bad("input must be a JSON object")
    packs_in = raw.get("packs")
    charges_in = raw.get("charges")
    if not isinstance(packs_in, list) or not isinstance(charges_in, list):
        raise Bad("packs and charges must be lists")
    packs = []
    seen_packs = set()
    for i, item in enumerate(packs_in):
        if not isinstance(item, dict):
            raise Bad(f"packs[{i}] must be an object")
        pid = text(item.get("id"), f"packs[{i}].id")
        if pid in seen_packs:
            raise Bad("pack ids must be unique")
        seen_packs.add(pid)
        amount = number(item.get("amount"), f"packs[{i}].amount")
        if amount not in PACKS:
            raise Bad("pack amount must be 20, 50 or 100")
        left = number(item.get("left"), f"packs[{i}].left")
        if left > amount:
            raise Bad("pack left must not exceed its amount")
        packs.append({
            "id": pid,
            "bought_at": number(item.get("bought_at"), f"packs[{i}].bought_at"),
            "amount": amount,
            "left": left,
        })
    packs.sort(key=lambda p: (p["bought_at"], p["id"]))
    charges = []
    seen = set()
    for i, item in enumerate(charges_in):
        if not isinstance(item, dict):
            raise Bad(f"charges[{i}] must be an object")
        cid = text(item.get("id"), f"charges[{i}].id")
        if cid in seen:
            continue
        seen.add(cid)
        charges.append({
            "id": cid,
            "at": number(item.get("at"), f"charges[{i}].at"),
            "amount": number(item.get("amount"), f"charges[{i}].amount"),
        })
    charges.sort(key=lambda c: (c["at"], c["id"]))
    applied = []
    for charge in charges:
        need = charge["amount"]
        from_credit = 0.0
        for pack in packs:
            if need <= 0:
                break
            take = min(pack["left"], need)
            pack["left"] -= take
            from_credit += take
            need -= take
        applied.append({
            "id": charge["id"],
            "from_credit": from_credit,
            "card": need,
        })
    return {"charges": applied, "packs": packs}


def main():
    try:
        raw = json.load(sys.stdin)
        out = draw(raw)
    except (Bad, json.JSONDecodeError, UnicodeDecodeError) as err:
        print(err if isinstance(err, Bad) else "input is not valid JSON", file=sys.stderr)
        return 2
    json.dump(out, sys.stdout, separators=(",", ":"))
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
