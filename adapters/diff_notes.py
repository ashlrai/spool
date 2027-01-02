#!/usr/bin/env python3
"""Send notes on exact lines of a finished change as one revision comment.

Reads the unified diff of a finished job from `spool queue patch ID` and a
JSON file of notes:

    {"version": 1, "sha256": "<hex of the diff the notes were written for>",
     "notes": [{"file": "src/a.py", "side": "old", "first": 3, "last": 5,
                "text": "..."}]}

Each note names a file, the old or new side, and a first and last line that
lie on one hunk. The notes become one comment of at most 2,000 bytes with the
diff's sha256 attached, ordered as the diff is. Without --submit it only
prints the comment, and below it the command that hands it in. With --submit
--id NEW it gives the comment to `spool queue revise` on standard input, so the
original job, check and files stay as they are. Spool itself starts this with --patch when notes come from its
app or from the input of `spool queue revise`.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys

MAX_COMMENT = 2000
MAX_PATCH = 24 * 1024 * 1024
MAX_NOTES_FILE = 1024 * 1024
DIGEST = re.compile(r"[0-9a-f]{64}")
HUNK = re.compile(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@")
NOTE_KEYS = {"file", "side", "first", "last", "text"}


class Refuse(Exception):
    """A reason the notes cannot become one comment."""


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # Note text never reaches argparse, so its message is safe to show.
        self.exit(2, f"{self.prog}: error: {message}\n")


def unique(items):
    obj = dict(items)
    if len(obj) != len(items):
        raise Refuse("a key repeats in the notes file")
    return obj


def run(binary, args, data=b""):
    try:
        return subprocess.run([binary, *args], input=data, capture_output=True,
                              timeout=60)
    except (OSError, subprocess.TimeoutExpired):
        raise Refuse(f"{binary} did not run or did not answer in time")


def unquote(label):
    # Git ends a name that has a space with a tab. A name with other special
    # characters is in C-style quotes, with each byte of a letter by itself.
    label = label[:-1] if label.endswith("\t") else label
    if len(label) < 2 or label[0] != '"' or label[-1] != '"':
        return label
    simple = {b"a": b"\a", b"b": b"\b", b"f": b"\f", b"n": b"\n", b"r": b"\r",
              b"t": b"\t", b"v": b"\v"}

    def byte(found):
        one = found[1]
        return bytes([int(one, 8)]) if len(one) == 3 else simple.get(one, one)
    raw = re.sub(rb"\\([0-7]{3}|.)", byte, label[1:-1].encode())
    return raw.decode("utf-8", "replace")


def parse_diff(patch):
    """Files and hunks of `git diff --no-index --no-prefix` output.

    A removed line can spell `--- a/x`, so like git apply this trusts the
    line counts that each @@ header declares, never line prefixes alone.
    """
    files = []
    cur = hunk = None
    old_no = new_no = 0
    for raw in patch.split("\n"):
        if hunk is not None and hunk["left"] <= 0:
            hunk = None
        if hunk is not None:
            if raw.startswith("\\"):
                continue
            pair = None
            if raw.startswith(" ") or raw == "":
                # git apply also reads a bare empty line as context.
                pair = (old_no, new_no)
                old_no += 1
                new_no += 1
            elif raw.startswith("-"):
                pair = (old_no, None)
                old_no += 1
            elif raw.startswith("+"):
                pair = (None, new_no)
                new_no += 1
            else:
                # A header where content was due: the diff is malformed.
                hunk = None
            if pair is not None:
                hunk["lines"].append(pair)
                hunk["left"] -= 1
                continue
        if raw.startswith("diff --git "):
            cur = {"old": None, "new": None, "hunks": []}
            files.append(cur)
        elif cur is not None and raw.startswith("--- "):
            label = unquote(raw[4:])
            cur["old"] = None if label == "/dev/null" else label.removeprefix("a/")
        elif cur is not None and raw.startswith("+++ "):
            label = unquote(raw[4:])
            cur["new"] = None if label == "/dev/null" else label.removeprefix("b/")
        elif cur is not None and (m := HUNK.match(raw)):
            old_no, new_no = int(m[1]), int(m[3])
            hunk = {"old_start": old_no, "old_count": int(m[2] or 1),
                    "new_start": new_no, "new_count": int(m[4] or 1),
                    "left": int(m[2] or 1) + int(m[4] or 1), "lines": []}
            cur["hunks"].append(hunk)
    if not files:
        raise Refuse("`spool queue patch` gave no diff")
    for f in files:
        f["path"] = f["new"] if f["new"] is not None else f["old"]
    return files


def load_notes(path):
    try:
        raw = path.read_bytes()
    except OSError:
        raise Refuse(f"cannot read {path}") from None
    if len(raw) > MAX_NOTES_FILE:
        raise Refuse(f"the notes file can have {MAX_NOTES_FILE} bytes")
    try:
        data = json.loads(raw, object_pairs_hook=unique)
    except (ValueError, RecursionError):
        raise Refuse("the notes file is not JSON") from None
    if not (isinstance(data, dict)
            and type(data.get("version")) is int and data["version"] == 1
            and isinstance(data.get("sha256"), str)
            and DIGEST.fullmatch(data["sha256"])
            and isinstance(data.get("notes"), list) and data["notes"]):
        raise Refuse("the notes file needs version 1, the sha256 of the diff "
                     "the notes were written for, and at least one note")
    for i, note in enumerate(data["notes"]):
        ok = (isinstance(note, dict) and set(note) == NOTE_KEYS
              and isinstance(note["file"], str) and note["file"]
              and note["side"] in ("old", "new")
              and type(note["first"]) is int and type(note["last"]) is int
              and 1 <= note["first"] <= note["last"]
              and isinstance(note["text"], str) and note["text"].strip())
        if not ok:
            raise Refuse(f"note {i + 1} needs a file, the old or new side, a "
                         "first and last line, and text")
        if any(ord(c) < 32 or 0x7F <= ord(c) < 0xA0
               for c in note["text"] if c not in "\n\t"):
            raise Refuse(f"note {i + 1} has a control character")
    return data


def describe(note):
    lines = str(note["first"])
    if note["last"] != note["first"]:
        lines += f"-{note['last']}"
    return f"{note['file']} {note['side']} {lines}: {note['text']}"


def anchor(files, note):
    """(file, hunk, first covered diff line) of a note, or None."""
    side = 0 if note["side"] == "old" else 1
    for fi, f in enumerate(files):
        if f["path"] != note["file"]:
            continue
        for hi, h in enumerate(f["hunks"]):
            lo = (h["old_start"], h["new_start"])[side]
            count = (h["old_count"], h["new_count"])[side]
            if lo <= note["first"] and note["last"] <= lo + count - 1:
                for li, nos in enumerate(h["lines"]):
                    if nos[side] is not None and note["first"] <= nos[side] <= note["last"]:
                        return fi, hi, li
    return None


def comment(job, have, placed):
    lines = [f"Notes on the change of {job}, diff sha256:{have}", ""]
    lines += [describe(note) for _, _, note in placed]
    return "\n".join(lines)


def hand_in_with(argv, *more):
    """Print the same command with what hands it in, for whoever typed it. Spool itself starts this
    without a file, and hands it in on its own."""
    if sys.argv[0].endswith(".py"):
        windows = os.name == "nt"
        words = ["python" if windows else "python3", sys.argv[0], *argv, *more]
        line = subprocess.list2cmdline(words) if windows else shlex.join(words)
        print(f"Nothing was handed in. This does it:\n  {line}", file=sys.stderr)


def notes(argv=None):
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("job", help="finished job ID")
    parser.add_argument("notes", type=Path, help="JSON file of notes")
    parser.add_argument("--submit", action="store_true",
                        help="give the comment to `spool queue revise` on standard input")
    parser.add_argument("--id", dest="new_id", metavar="NEW",
                        help="ID of the new job, needed with --submit")
    parser.add_argument("--spool", default="spool", help="spool binary")
    parser.add_argument("--patch", type=Path, metavar="FILE",
                        help="read the diff here and do not ask spool for it")
    parser.add_argument("--limit", type=int, default=MAX_COMMENT, metavar="BYTES",
                        help="room for the comment, %(default)s at most")
    argv = sys.argv[1:] if argv is None else list(argv)
    args = parser.parse_args(argv)
    if args.submit and not args.new_id:
        parser.error("--submit needs --id NEW")
    if args.new_id and not args.submit:
        parser.error("--id only goes with --submit")
    if not 0 <= args.limit <= MAX_COMMENT:
        parser.error(f"--limit is a number up to {MAX_COMMENT}")

    data = load_notes(args.notes)
    if args.patch:
        try:
            patch = args.patch.read_bytes()
        except OSError:
            raise Refuse(f"cannot read {args.patch}") from None
    else:
        result = run(args.spool, ["queue", "patch", args.job])
        if result.returncode != 0:
            why = result.stderr.decode("utf-8", "replace").strip().splitlines() or [""]
            raise Refuse(f"`spool queue patch {args.job}` failed: {why[0]}")
        patch = result.stdout
    if len(patch) > MAX_PATCH or not patch.startswith(b"diff --git "):
        raise Refuse("`spool queue patch` gave no diff")

    have = hashlib.sha256(patch).hexdigest()
    if have != data["sha256"]:
        listed = "\n".join("  " + describe(n) for n in data["notes"])
        raise Refuse("the diff changed since these notes were written "
                     f"(now sha256:{have}). Anchor them again:\n{listed}")
    files = parse_diff(patch.decode("utf-8", "replace"))

    placed = []
    for i, note in enumerate(data["notes"]):
        if all(f["path"] != note["file"] for f in files):
            raise Refuse(f"note {i + 1} is on {note['file']}, which this "
                         "change does not touch")
        pos = anchor(files, note)
        if pos is None:
            raise Refuse(f"note {i + 1} does not lie on lines of one hunk: "
                         f"{describe(note)}")
        placed.append((pos, i, note))
    placed.sort(key=lambda row: (row[0], row[1]))
    text = comment(args.job, have, placed)
    size = len(text.encode("utf-8"))
    if size > args.limit:
        raise Refuse(f"the comment can have {args.limit} bytes; these notes "
                     f"need {size} ({size - args.limit} too many)")

    if not args.submit:
        print(text, flush=True)
        again = re.fullmatch(r"(.+)-r(\d+)", args.job)
        first, number = (again[1], int(again[2]) + 1) if again else (args.job, 2)
        hand_in_with(argv, "--submit", "--id", f"{first}-r{number}")
        return 0
    sent = run(args.spool, ["queue", "revise", args.job, "--id", args.new_id],
               json.dumps({"text": text}).encode("utf-8"))
    if sent.returncode != 0:
        why = sent.stderr.decode("utf-8", "replace").strip().splitlines() or [""]
        raise Refuse(f"`spool queue revise {args.job}` failed: {why[0]}")
    sys.stdout.write(sent.stdout.decode("utf-8", "replace"))
    return 0


def main(argv=None):
    try:
        return notes(argv)
    except Refuse as why:
        print(f"refused: {why}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
