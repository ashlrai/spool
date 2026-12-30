#!/usr/bin/env python3
"""Plan speculative merge batches for ready changes. Nothing is merged.

Read one JSON object from standard input, for example

    {"batch_size": 2,
     "landing": [{"id": "queued", "files": ["docs/next"], "base": "main"}],
     "ready": [{"id": "a", "files": ["src/a"], "base": "main"},
               {"id": "b", "files": ["src/a"], "base": "main"}]}

Ready changes are in queue order. Each change has a unique nonblank string
id, a list of nonempty file paths, and a nonblank base. Batch size is a
positive integer. Landing lists the changes about to land, in that order.

A batch holds up to the batch size, in queue order. Two changes that touch
the same file are not put in the same batch; the later one starts the next
batch. Later disjoint changes do not fill a batch that a conflict closed.

Write the batches in queue order

    {"batches": [
      {"changes": ["a"], "speculative": ["queued", "a"]},
      {"changes": ["b"], "speculative": ["queued", "a", "b"]}]}

The speculative view of a batch lists the changes about to land before it,
then the batch. Earlier planned batches count as about to land. Malformed
input prints an error on stderr, exits 2 and writes nothing on stdout.
"""

import json
import sys


def unique_fields(pairs):
    # A repeated field could silently replace the ready queue.
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def invalid_number(value):
    raise ValueError(f"invalid JSON number {value}")


def items(record, field):
    values = record.get(field)
    if not isinstance(values, list):
        raise ValueError(f"{field} must be a list")
    return values


def text(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{field} must be a nonblank string")
    return value


def files_of(record, field):
    names = []
    for i, name in enumerate(items(record, field)):
        if not isinstance(name, str) or not name.strip() or "\0" in name:
            raise ValueError(f"{field}[{i}] must be a nonempty path")
        names.append(name)
    return names


def changes(request, field, seen):
    rows = []
    for i, change in enumerate(items(request, field)):
        try:
            if not isinstance(change, dict):
                raise ValueError("expected an object")
            identifier = text(change.get("id"), "id")
            if identifier in seen:
                raise ValueError("duplicate change id")
            seen.add(identifier)
            files = files_of(change, "files")
            text(change.get("base"), "base")
        except ValueError as error:
            raise ValueError(f"{field}[{i}]: {error}") from error
        rows.append((identifier, files))
    return rows


def plan(request):
    if not isinstance(request, dict):
        raise ValueError("expected a JSON object")
    size = request.get("batch_size")
    if type(size) is not int or size < 1:
        raise ValueError("batch_size must be a positive integer")
    seen = set()
    landing = [identifier for identifier, _files in changes(request, "landing", seen)]
    ready = changes(request, "ready", seen)

    batches = []
    planned = []
    current = []
    taken = set()

    def close():
        if current:
            batches.append({
                "changes": list(current),
                "speculative": landing + planned + current,
            })
            planned.extend(current)

    for identifier, files in ready:
        conflict = any(name in taken for name in files)
        if current and (len(current) == size or conflict):
            close()
            current = []
            taken = set()
        current.append(identifier)
        taken.update(files)
    close()
    return {"batches": batches}


def main():
    try:
        request = json.load(sys.stdin.buffer, object_pairs_hook=unique_fields,
                            parse_constant=invalid_number)
        result = plan(request)
    except (ValueError, RecursionError) as error:
        print(f"Invalid input: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
