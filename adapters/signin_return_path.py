#!/usr/bin/env python3
"""Where a person goes after they sign in on the web: the page of this site that they
asked for, or else the account page.

Input, on stdin: {"return_path": "/account?tab=billing"}. The field may be missing or
null.

Output: {"path": "/account?tab=billing", "fallback": false}. `path` is what was asked
for, unchanged, if it starts with one slash and cannot lead to another site, also
after up to three rounds of percent-decoding. Else it is "/account" and `fallback`
is true.

Malformed input gives a message on stderr, exit 2 and nothing on stdout.
"""

import json
import re
import sys
import unicodedata
from urllib.parse import unquote

FALLBACK = "/account"
ROUNDS = 3
MOST = 2000


def local(path):
    """Whether this one reading of a path stays on the site."""
    if not path.startswith("/") or path.startswith("//") or "\\" in path:
        return False
    # Control, format and unassigned characters. A browser drops some of them.
    if any(unicodedata.category(c).startswith("C") for c in path):
        return False
    # "/a/..//host" becomes "//host" once the dots are followed.
    before = re.split(r"[?#]", path, maxsplit=1)[0]
    parts = []
    for part in before[1:].split("/"):
        if part == "..":
            del parts[-1:]
        elif part != ".":
            parts.append(part)
    return not (len(parts) > 1 and parts[0] == "")


def safe(path):
    if len(path) > MOST or re.search(r"%(?![0-9A-Fa-f]{2})", path):
        return False
    reading = path
    for _ in range(ROUNDS + 1):
        if not local(reading):
            return False
        try:
            decoded = unquote(reading, errors="strict")
        except UnicodeDecodeError:
            return False
        if decoded == reading:
            return True
        reading = decoded
    return False


def answer(request):
    if not isinstance(request, dict) or not request.keys() <= {"return_path"}:
        raise ValueError("expected an object with return_path")
    path = request.get("return_path")
    if path is not None and not isinstance(path, str):
        raise ValueError("return_path is a string")
    fallback = path is None or not safe(path)
    return {"path": FALLBACK if fallback else path, "fallback": fallback}


def unique(pairs):
    found = dict(pairs)
    if len(found) != len(pairs):
        raise ValueError("a name is there twice")
    return found


def main():
    try:
        request = json.loads(sys.stdin.buffer.read().decode("utf-8"), object_pairs_hook=unique)
        out = json.dumps(answer(request))
    except (ValueError, RecursionError):
        print("signin_return_path: stdin is not a request in JSON", file=sys.stderr)
        return 2
    print(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
