#!/usr/bin/env python3
"""Plan what a refund of prepaid credit takes away again.

Read one JSON object from standard input, for example

    {"packs": [{"pack_id": "p1", "user_id": "usr_1", "purchased_cents": 5000,
                "remaining_cents": 1200, "refunded_cents": 0}],
     "events": [{"event_id": "evt_1", "pack_id": "p1", "user_id": "usr_1", "refund_cents": 2000}],
     "processed": ["evt_0"]}

The refunds are already verified as from Stripe, and count in this order. An
event that is in "processed" or came before in the list counts once. A refund
takes the money back from what is left of its pack. Credit that is already
spent cannot be taken back, so what is missing is a shortfall for a person to
decide about, and never a balance below zero.

A refund is refused, and changes nothing, if no such pack is there
("unknown_pack"), it belongs to somebody else ("other_user"), or all refunds
together would be more than the pack cost ("more_than_paid").

Print the packs in their order, and what to write down with them

    {"packs": [{"pack_id": "p1", "user_id": "usr_1", "purchased_cents": 5000,
                "remaining_cents": 0, "refunded_cents": 2000}],
     "processed": ["evt_1"], "refused": [],
     "shortfalls": [{"event_id": "evt_1", "pack_id": "p1", "user_id": "usr_1", "cents": 800}],
     "remaining_cents": {"usr_1": 0}}

"processed" is only what is new, refused events too, so none is looked at
again. Save all of it at once. Nothing is charged or paid back here. Bad input
gives an error, no output and exit code 2.
"""

import json
import sys


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("a field is there twice")
    return row


def constant(name):
    raise ValueError(f"{name} is not a number")


def field(row, name, kind, what):
    """This field of a record, if it is of this kind."""
    if not isinstance(row, dict) or name not in row:
        raise ValueError(f"{what} needs {name}")
    value = row[name]
    if not isinstance(value, kind) or isinstance(value, bool) or value == "":
        raise ValueError(f"{name} of {what} is not valid")
    return value


def cents(row, name, what, least=0):
    value = field(row, name, int, what)
    if value < least:
        raise ValueError(f"{name} of {what} is not valid")
    return value


def plan(data):
    packs = {}
    for row in field(data, "packs", list, "the input"):
        pack = {name: field(row, name, str, "a pack") for name in ("pack_id", "user_id")}
        pack.update((name, cents(row, name, "a pack")) for name in ("purchased_cents", "remaining_cents", "refunded_cents"))
        if pack["pack_id"] in packs:
            raise ValueError("a pack is there twice")
        if pack["remaining_cents"] + pack["refunded_cents"] > pack["purchased_cents"] and pack["remaining_cents"]:
            raise ValueError("a pack has more left than was paid for it")
        packs[pack["pack_id"]] = pack
    seen = set()
    for event in field(data, "processed", list, "the input"):
        if not isinstance(event, str) or not event:
            raise ValueError("processed holds the ids of events")
        seen.add(event)

    new, refused, shortfalls = [], [], []
    for row in field(data, "events", list, "the input"):
        event, name, user = (field(row, part, str, "an event") for part in ("event_id", "pack_id", "user_id"))
        back = cents(row, "refund_cents", "an event", least=1)
        if event in seen:
            continue
        seen.add(event)
        new.append(event)
        pack, about = packs.get(name), {"event_id": event, "pack_id": name, "user_id": user}
        reason = ("unknown_pack" if pack is None else "other_user" if pack["user_id"] != user else
                  "more_than_paid" if pack["refunded_cents"] + back > pack["purchased_cents"] else None)
        if reason:
            refused.append({**about, "reason": reason})
            continue
        taken = min(back, pack["remaining_cents"])
        pack["remaining_cents"] -= taken
        pack["refunded_cents"] += back
        if taken < back:
            shortfalls.append({**about, "cents": back - taken})
    left = {}
    for pack in packs.values():
        left[pack["user_id"]] = left.get(pack["user_id"], 0) + pack["remaining_cents"]
    return {"packs": list(packs.values()), "processed": new, "refused": refused, "shortfalls": shortfalls,
            "remaining_cents": dict(sorted(left.items()))}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant)
        output = json.dumps(plan(data))
    except (ValueError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
