#!/usr/bin/env python3
"""Send notes on exact lines of a finished change back as one comment.

    python3 adapters/diff_notes.py JOB notes.json
    python3 adapters/diff_notes.py JOB notes.json --submit --id NEW

The first prints the comment and starts nothing. The second gives it to `spool queue
revise`: a new job makes the change again, and the first one stays as it is. The notes:

    {"version": 1, "diff_sha256": "...", "notes": [
        {"file": "stats.py", "side": "new", "first": 4, "last": 6, "text": "Return 0.0."}]}

`side` is "old" for lines as they were and "new" for lines as the change leaves them.
`diff_sha256` is the hash of all that `spool queue patch JOB` printed when somebody wrote
the notes. If it is missing or another one, the answer names the hash of the diff of now.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

# What `spool queue revise` takes.
MOST = 2000
# Room for the first words of a line, so that an agent does not have to count.
QUOTE = 60
HUNK = re.compile(r"@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@")
ESCAPE = re.compile(rb"\\([0-7]{3}|.)")
LETTERS = {b"a": b"\a", b"b": b"\b", b"t": b"\t", b"n": b"\n", b"v": b"\v", b"f": b"\f", b"r": b"\r"}
CONTROL = re.compile(r"[\x00-\x1f\x7f-\x9f]")


class Refused(Exception):
    pass


def name(path):
    """The file that a line of a Git diff names, or None for one that is not there."""
    # Git ends a name that has a space with a tab.
    path = path[:-1] if path.endswith("\t") else path
    if path.startswith('"'):
        def plain(found):
            one = found[1]
            return bytes([int(one, 8)]) if len(one) == 3 else LETTERS.get(one, one)
        path = ESCAPE.sub(plain, path[1:-1].encode()).decode("utf-8", "replace")
    return None if path == "/dev/null" else path[2:]


def hunks(diff):
    """Each hunk in the order of the diff: its file, and for both sides the place and the
    text of each line by its number."""
    found, file = [], None
    lines = iter(diff.split("\n"))
    for line in lines:
        if line.startswith(("--- ", "+++ ")):
            file = name(line[4:]) or file
        head = HUNK.match(line)
        if not head:
            continue
        old, olds, new, news = (1 if n is None else int(n) for n in head.groups())
        left, at, sides = {"old": olds, "new": news}, {"old": old, "new": new}, {"old": {}, "new": {}}
        place = 0
        while any(left.values()):
            line = next(lines, None)
            if line is None:
                raise Refused("The diff ends in the middle of a hunk.")
            if line.startswith("\\"):
                continue
            for side in {"-": ["old"], "+": ["new"]}.get(line[:1], ["old", "new"]):
                sides[side][at[side]] = (place, line[1:])
                at[side] += 1
                left[side] -= 1
            place += 1
        found.append((file, sides))
    return found


def where(note):
    first, last = note["first"], note["last"]
    lines = f"line {first}" if first == last else f"lines {first} to {last}"
    return f"{note['file']}, {note['side']} {lines}"


def listed(notes):
    return "".join(f"\n- {where(note)}: {note['text']}" for note in notes)


def read(path):
    """The notes, and the hash of the diff they are about."""
    try:
        said = json.loads(Path(path).read_bytes())
    except (OSError, ValueError) as error:
        raise Refused(f"Cannot read the notes: {error}")
    good = isinstance(said, dict) and said.keys() <= {"version", "diff_sha256", "notes"}
    if not good or said.get("version") != 1 or not isinstance(said.get("notes"), list) or not said["notes"]:
        raise Refused("The notes need `version` 1, `diff_sha256` and a list of `notes`.")
    for number, note in enumerate(said["notes"], 1):
        good = isinstance(note, dict) and note.keys() == {"file", "side", "first", "last", "text"}
        good = good and all(isinstance(note[key], str) and note[key].strip() for key in ("file", "text"))
        good = good and note["side"] in ("old", "new")
        good = good and type(note["first"]) is type(note["last"]) is int and 1 <= note["first"] <= note["last"]
        if not good:
            raise Refused(f"Note {number} needs a `file`, the `side` old or new, a `first` and a `last` "
                          "line and a `text`.")
        note["text"] = note["text"].replace("\r\n", "\n").strip()
    return said["notes"], said.get("diff_sha256")


def comment(raw, notes, about):
    """One comment with all notes, in the order of the diff."""
    sha256 = hashlib.sha256(raw).hexdigest()
    if about is None:
        raise Refused(f"The notes do not say which diff they are about. The one of now has the "
                      f"`diff_sha256` {sha256}.")
    if about != sha256:
        raise Refused("The diff is not the one these notes are about. The one of now has the "
                      f"`diff_sha256` {sha256}. Look at each of them again:" + listed(notes))
    rows, lost = [], []
    all_hunks = hunks(raw.decode("utf-8", "replace"))
    for note in notes:
        for order, (file, sides) in enumerate(all_hunks):
            lines = sides[note["side"]]
            if file == note["file"] and note["first"] in lines and note["last"] in lines:
                (begins, text), (ends, _) = lines[note["first"]], lines[note["last"]]
                rows.append(((order, begins, ends), note, CONTROL.sub(" ", text).strip()))
                break
        else:
            lost.append(note)
    if lost:
        raise Refused("Each note has to be on lines of one hunk of the diff. These are not:" + listed(lost))
    parts = [f"Notes on lines of the earlier change. Its diff has the sha256 {sha256}."]
    for _, note, text in sorted(rows, key=lambda row: row[0]):
        quote = text if len(text) <= QUOTE else text[:QUOTE - 1] + "…"
        parts.append(where(note) + (f", `{quote}`" if quote else "") + f":\n{note['text']}")
    whole = "\n\n".join(parts)
    size = len(whole.encode())
    if size > MOST:
        raise Refused(f"The notes do not fit. The comment has {size} bytes, {size - MOST} more than the "
                      f"{MOST} that `spool queue revise` takes.")
    return whole


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("job", metavar="JOB", help="a job that ended with a verified change")
    parser.add_argument("notes", metavar="NOTES", help="JSON file with the notes")
    parser.add_argument("--submit", action="store_true", help="start the new job")
    parser.add_argument("--id", metavar="NEW", help="ID of the new job")
    parser.add_argument("--pool", default="pool.json", help="pool file of the factory [default: pool.json]")
    parser.add_argument("--spool", default=os.environ.get("SPOOL_BIN", "spool"), help="Spool itself")
    options = parser.parse_args(argv)
    if options.submit != (options.id is not None):
        parser.error("--submit and --id go together")

    def spool(*args, **more):
        return subprocess.run([options.spool, "queue", *args, "--pool", options.pool], check=False, **more)

    try:
        notes, about = read(options.notes)
        shown = spool("patch", options.job, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
        if shown.returncode:
            return shown.returncode
        text = comment(shown.stdout, notes, about)
        if not options.submit:
            sys.stdout.buffer.write(text.encode() + b"\n")
            return 0
        sent = json.dumps({"text": text}).encode()
        return spool("revise", options.job, "--id", options.id, input=sent).returncode
    except Refused as error:
        print(error, file=sys.stderr)
    except OSError as error:
        print(f"Cannot start Spool: {error}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
