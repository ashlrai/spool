#!/usr/bin/env python3
"""Draft follow-up issues when there are fewer to take than idle agents. Nothing is posted.

Read one JSON object from standard input, for example

    {"free": 1, "idle": 3,
     "parents": [{"number": 7, "title": "Count idle places",
                  "follow_ups": [{"title": "Show them", "files": ["src/show.rs"]}],
                  "parts": [{"title": "Name the reason", "files": ["src/idle.rs"],
                             "done_when": "each idle place names its reason"}]}]}

`free` counts the open issues that are ready for an agent and that nobody has taken, and
`idle` the agents without work. A parent is a finished issue. `follow_ups` are its issues
that are still open, and `parts` are what could come next. Files are paths in the
repository, at least one for each. One that is a folder stands for all that is in it.

Print {"drafts": [...]}, in the order of the parents and their parts, each with its parent,
title, files, done_when and labels. There are as many as it takes until there is an issue for
each idle agent, or fewer if the parts run out. A part is left out if an open follow-up of
any parent, or a draft before it, has its title or one of its files. Input that cannot be
read ends with exit code 2, a message on standard error and nothing on standard output.
"""

import json
import posixpath
import sys

LABELS = ["agent ready", "for the factory"]


def count(row, key, path="", least=0):
    if type(row.get(key)) is not int or row[key] < least:
        raise ValueError(f"{path}{key} must be a whole number from {least}")
    return row[key]


def text(row, key, path):
    if not isinstance(row.get(key), str) or not row[key].strip():
        raise ValueError(f"{path}{key} must be a nonempty string")
    return row[key]


def rows(row, key, path=""):
    found = row.get(key)
    if not isinstance(found, list) or not all(isinstance(one, dict) for one in found):
        raise ValueError(f"{path}{key} must be a list of objects")
    return [(f"{path}{key}[{index}].", one) for index, one in enumerate(found)]


def files(row, path):
    """The paths as they compare with each other."""
    names = row.get("files")
    if not isinstance(names, list) or not names:
        raise ValueError(f"{path}files must name at least one file")
    found = []
    for name in names:
        clean = posixpath.normpath(name) if isinstance(name, str) and name.strip() else "."
        if clean == "." or clean.split("/")[0] in ("", ".."):
            raise ValueError(f"{path}files must be paths in the repository")
        found.append(clean)
    return found


def same(title):
    return " ".join(title.casefold().split())


def shares(one, other):
    return any(a == b or a.startswith(b + "/") or b.startswith(a + "/") for a in one for b in other)


def draft(data):
    if not isinstance(data, dict):
        raise ValueError("expected an object with free, idle and parents")
    wanted = count(data, "idle") - count(data, "free")
    numbers, titles, taken, parts = set(), set(), [], []
    # All of it is read first, since open work of a later parent counts too.
    for path, parent in rows(data, "parents"):
        number = count(parent, "number", path, least=1)
        if number in numbers:
            raise ValueError(f"{path}number repeats")
        numbers.add(number)
        source = {"number": number, "title": text(parent, "title", path)}
        for where, row in rows(parent, "follow_ups", path):
            titles.add(same(text(row, "title", where)))
            taken += files(row, where)
        for where, row in rows(parent, "parts", path):
            parts.append((files(row, where), {
                "parent": source, "title": text(row, "title", where), "files": row["files"],
                "done_when": text(row, "done_when", where), "labels": LABELS}))
    drafts = []
    for paths, one in parts:
        if len(drafts) >= wanted:
            break
        if same(one["title"]) in titles or shares(paths, taken):
            continue
        titles.add(same(one["title"]))
        taken += paths
        drafts.append(one)
    return {"drafts": drafts}


def main():
    try:
        output = json.dumps(draft(json.loads(sys.stdin.buffer.read().decode("utf-8"))))
    except (ValueError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
