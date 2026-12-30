#!/usr/bin/env python3
"""Say who in a team has a seat after the number of paid seats changed.

Read one JSON object from standard input, for example

    {"now": 1772100000, "team_id": "t1", "seats": 2, "preferred": ["cy"],
     "members": [{"id": "ann", "role": "owner", "joined": 1770000000},
                 {"id": "bo", "role": "member", "joined": 1770000100},
                 {"id": "cy", "role": "member", "joined": 1770000200}],
     "factories": [{"id": "f1", "member_id": "bo"}],
     "invitations": [{"id": "i1", "expires": 1772200000}]}

The owner comes first, then the preferred members in their order, then the
others by the time they joined, and by ID if that is the same. A name in
"preferred" that is no member any more counts for nothing. A role is "owner",
"admin" or "member", and a team has one owner. Times are Unix seconds.

Print

    {"team_id": "t1", "seated": ["ann", "cy"], "waiting": ["bo"], "unused": 0,
     "changes": [{"action": "wait", "member_id": "bo"},
                 {"action": "drain", "factory_id": "f1", "member_id": "bo"},
                 {"action": "hold", "invitation_id": "i1"}]}

"wait" is for a member without a seat. "drain" lets the factory of such a member
finish what it began and start nothing more. Nothing is deleted, so a seat brings
both back. An invitation needs a seat that no member has, in the order in which
they stand. "hold" is for one that finds none. One that has expired needs no seat
and is not named. "unused" is what is left after that. Bad input gives an error,
no output and exit code 2.
"""

import json
import sys

ROLES = ("owner", "admin", "member")


def unique(pairs):
    row = dict(pairs)
    if len(row) != len(pairs):
        raise ValueError("a field is there twice")
    return row


def constant(name):
    raise ValueError(f"{name} is not a number")


def field(row, name, kind, what, none=False):
    """This field of a record, if it is of this kind. With `none`, it can also be null."""
    if not isinstance(row, dict) or name not in row:
        raise ValueError(f"{what} needs {name}")
    value = row[name]
    if none and value is None:
        return None
    if not isinstance(value, kind) or (isinstance(value, bool) and kind is not bool):
        raise ValueError(f"{name} of {what} is not valid")
    if kind is str and not value.strip() or kind is int and value < 0:
        raise ValueError(f"{name} of {what} is not valid")
    return value


def rows(data, name, what):
    """These records by their ID, in their order."""
    found = {}
    for row in field(data, name, list, "the input"):
        key = field(row, "id", str, what)
        if key in found:
            raise ValueError(f"{what} is there twice")
        found[key] = row
    return found


def allocate(data):
    now, team, seats = field(data, "now", int, "the input"), field(data, "team_id", str, "the input"), field(data, "seats", int, "the input")
    preferred = field(data, "preferred", list, "the input")
    if any(not isinstance(name, str) for name in preferred):
        raise ValueError("a preferred member is no ID")
    joined, owners = {}, []
    for name, row in rows(data, "members", "a member").items():
        joined[name], role = field(row, "joined", int, "a member"), field(row, "role", str, "a member")
        if role not in ROLES:
            raise ValueError("a role is not known")
        owners += [name] if role == "owner" else []
    if len(owners) != 1:
        raise ValueError("a team has one owner")
    factories = {name: field(row, "member_id", str, "a factory") for name, row in rows(data, "factories", "a factory").items()}
    if not joined.keys() >= set(factories.values()):
        raise ValueError("a factory belongs to nobody in the team")
    invited = [name for name, row in rows(data, "invitations", "an invitation").items() if field(row, "expires", int, "an invitation") > now]

    # A dictionary keeps the first place of each.
    order = dict.fromkeys(owners + [name for name in preferred if name in joined] + sorted(joined, key=lambda name: (joined[name], name)))
    order = list(order)
    seated, waiting = order[:seats], order[seats:]
    room = seats - len(seated)
    changes = []
    for member in waiting:
        changes.append({"action": "wait", "member_id": member})
        changes += [{"action": "drain", "factory_id": name, "member_id": member} for name, owner in factories.items() if owner == member]
    changes += [{"action": "hold", "invitation_id": name} for name in invited[room:]]
    return {"team_id": team, "seated": seated, "waiting": waiting, "unused": max(0, room - len(invited)), "changes": changes}


def main():
    try:
        data = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique, parse_constant=constant)
        output = json.dumps(allocate(data))
    except (ValueError, RecursionError) as error:
        print(f"The input cannot be read: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
