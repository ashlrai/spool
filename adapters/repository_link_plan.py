#!/usr/bin/env python3
"""Say which repositories a customer can link to a hosted factory.

Read one JSON object from standard input, for example

    {"user_id": "u1", "limit": 2,
     "requested": [{"owner": "acme", "name": "Web"}, {"owner": "acme", "name": "api"}],
     "linked": [{"owner": "acme", "name": "docs"}],
     "installations": [{"id": "i1", "user_id": "u1", "suspended": false,
       "repositories": [{"owner": "Acme", "name": "web"}, {"owner": "Acme", "name": "api"}]}]}

"limit" is how many repositories the plan links, "linked_repos" in
site/pricing.json, or null for no limit. "user_id" is who is signed in. An
installation is where the app may read, and belongs to the customer who put it
there. Capitals make no difference in the name of a repository.

Print

    {"add": [{"owner": "Acme", "name": "web", "installation_id": "i1"}],
     "keep": [{"owner": "acme", "name": "docs"}],
     "rejected": [{"owner": "acme", "name": "api", "reason": "limit"}]}

What is linked stays, also when there are more than the plan has now, and counts.
New ones are added in the order in which they were asked for, each once and as
the installation spells it, as long as there is room. The reasons are

    not_installed  no installation of this customer has it
    suspended      one has it, but it is suspended
    limit          the plan has no room for it

An installation of somebody else counts as none. The answer does not say that
there is one, because that is nobody's business. It holds no field of an
installation but its ID. Bad input gives an error, no output and exit code 2.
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


def repository(row, what):
    """How it is spelled, and how it is compared."""
    owner, name = field(row, "owner", str, what), field(row, "name", str, what)
    if "/" in owner + name:
        raise ValueError(f"{what} is not valid")
    return {"owner": owner, "name": name}, (owner.lower(), name.lower())


def repositories(row, name, what):
    """Each one once, as it is spelled first."""
    found = {}
    for one in field(row, name, list, what):
        spelled, key = repository(one, "a repository")
        found.setdefault(key, spelled)
    return found


def plan(data):
    who, limit = field(data, "user_id", str, "the input"), field(data, "limit", int, "the input", none=True)
    requested, linked = (repositories(data, name, "the input") for name in ("requested", "linked"))
    open_to, suspended, ids = {}, set(), set()
    for row in field(data, "installations", list, "the input"):
        what = "an installation"
        name, owner = field(row, "id", str, what), field(row, "user_id", str, what)
        off, has = field(row, "suspended", bool, what), repositories(row, "repositories", what)
        if name in ids:
            raise ValueError("an installation is there twice")
        ids.add(name)
        if owner != who:
            continue
        if off:
            suspended.update(has)
            continue
        for key, spelled in has.items():
            open_to.setdefault(key, {**spelled, "installation_id": name})

    add, rejected = [], []
    for key, spelled in requested.items():
        if key in linked:
            continue
        reason = None
        if key not in open_to:
            reason = "suspended" if key in suspended else "not_installed"
        elif limit is not None and len(linked) + len(add) >= limit:
            reason = "limit"
        if reason:
            rejected.append({**spelled, "reason": reason})
        else:
            add.append(open_to[key])
    return {"add": add, "keep": list(linked.values()), "rejected": rejected}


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
