#!/usr/bin/env python3
"""Keep only what may travel in a checkpoint that is stored in the cloud.

Input, on stdin: a JSON object whose keys name the parts of a checkpoint.

Output: {"checkpoint": {...}, "dropped": [...]}. Only `queue`, `receipts`, `runs`
and `plans` stay. Inside them, a field named like a token, key, secret, cookie or
password goes too, at any depth. `dropped` names each part and field that went, such
as "vault" or "runs[0].api_key", and never its value. A count of tokens stays, as
long as it holds numbers only.

This goes by names. A secret inside ordinary text, such as a log line, is not found.

Malformed input gives a message on stderr, exit 2 and nothing on stdout.
"""

import json
import re
import sys

PARTS = ("queue", "receipts", "runs", "plans")
# Also inside a longer name, such as `authtoken` or `clientsecret`.
INSIDE = ("token", "secret", "cookie", "password", "passwd", "passphrase", "credential",
          "apikey", "privatekey", "accesskey", "sshkey", "signingkey", "authorization")
WORDS = {"key", "keys"}


def secret(name):
    """Whether a field of this name may hold something that must stay at home."""
    words = re.sub(r"([a-z0-9])([A-Z])|([A-Z])([A-Z][a-z])", r"\1\3 \2\4", name)
    words = [word for word in re.split(r"[^a-z0-9]+", words.lower()) if word]
    joined = "".join(words)
    return any(word in joined for word in INSIDE) or not WORDS.isdisjoint(words)


def count(name, value):
    """Run records say how many tokens a call took. That is a number, not a token."""
    def numbers(value):
        if isinstance(value, dict):
            return all(not secret(key) or "token" in key.lower() for key in value) and all(
                numbers(item) for item in value.values())
        return value is None or type(value) in (int, float)

    return name.lower().endswith("tokens") and numbers(value)


def clean(value, path, dropped):
    if isinstance(value, dict):
        kept = {}
        for name, item in value.items():
            where = f"{path}.{name}"
            if secret(name) and not count(name, item):
                dropped.append(where)
            else:
                kept[name] = clean(item, where, dropped)
        return kept
    if isinstance(value, list):
        return [clean(item, f"{path}[{n}]", dropped) for n, item in enumerate(value)]
    return value


def filtered(checkpoint):
    if not isinstance(checkpoint, dict):
        raise ValueError("a checkpoint is a JSON object")
    dropped = [name for name in checkpoint if name not in PARTS]
    kept = {name: clean(checkpoint[name], name, dropped) for name in PARTS if name in checkpoint}
    return {"checkpoint": kept, "dropped": dropped}


def unique(pairs):
    """Of two fields with one name, a reader may see the other one."""
    found = dict(pairs)
    if len(found) != len(pairs):
        raise ValueError("a name is there twice")
    return found


def constant(_):
    raise ValueError("not a JSON number")


def main():
    try:
        checkpoint = json.loads(
            sys.stdin.buffer.read().decode("utf-8"),
            object_pairs_hook=unique, parse_constant=constant)
        out = json.dumps(filtered(checkpoint), allow_nan=False)
    except (ValueError, RecursionError):
        # The message of a parser can quote the input, so it is not passed on.
        print("checkpoint_filter: stdin is not a checkpoint in JSON", file=sys.stderr)
        return 2
    print(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
