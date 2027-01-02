#!/usr/bin/env python3
"""Show what one Orca project can bring into Spool, and write its memory notes to a file
that `spool team import` takes. It changes neither Orca nor a worktree and imports nothing.

    orca_import.py --repository ../project --note ../project/SOUL.md --note ../project/MEMORY.md

lists the Git worktrees of the project, each with its branch, its commit and whether it has
files that are not committed, then the notes that come over and what stays behind. Add
`--expect` with the `preview_sha256` it shows and `--out FILE.json` to write the notes. Only
the notes and their files count for that number, since agents may be at work in the worktrees.

It reads only the files that you name, and only if they are called SOUL.md or MEMORY.md. A
paragraph that looks like a key or a password stays behind. That check can miss one, so read
the file before you import it. Nothing that stands in `orca.yaml` runs.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys

# How to open one file and no link, what looks like a key, and how to write a new file.
_import = runpy.run_path(str(Path(__file__).resolve().with_name("context_import.py")))
Refused, SENSITIVE, digest, encode, require, resolve_exact, source_file, write_packet, check_output = (
    _import[name] for name in ("Refused", "SENSITIVE", "digest", "encode", "require", "resolve_exact",
                               "source_file", "write_packet", "check_output"))

NOTES = {"SOUL.md": "soul", "MEMORY.md": "memory"}
FILE, NOTE, PACKET = 256 * 1024, 4096, 1024 * 1024
SECONDS = 30
STAYS = ("live sessions", "settings and permissions", "keys and sign-ins", "commands in orca.yaml",
         "every file that you did not name")
# A private key in one piece, also when an empty line stands in it.
BLOCK = re.compile(r"-----BEGIN [^\n]*PRIVATE KEY[^\n]*(?:.*?-----END [^\n]*|.*)", re.S)
PARAGRAPH = re.compile(r"[^\n]*\S[^\n]*(?:\n[^\n]*\S[^\n]*)*")
LONG = re.compile(r"[A-Za-z0-9+/_=-]{36,}")
CONTROL = re.compile(r"[\x00-\x08\x0b-\x1f\x7f-\x9f]")


def git(folder, *words):
    # Nothing is written, not even the index, and no program that the project names for this runs.
    argv = ["git", "--no-optional-locks", "-c", "core.fsmonitor=false", "-C", str(folder), *words]
    env = {key: value for key, value in os.environ.items() if not key.upper().startswith("GIT_")}
    # Git would get a file that a partial clone lacks with a program that the project can name.
    env["GIT_ALLOW_PROTOCOL"] = "none"
    try:
        done = subprocess.run(argv, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=SECONDS)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return done.stdout.decode("utf-8", "surrogateescape") if done.returncode == 0 else None


def uncommitted(folder):
    """Whether files there are not committed. None says that nobody knows, for example
    because the folder is gone."""
    names = git(folder, "config", "--list", "--name-only", "-z")
    # To see whether a file changed, Git starts its filter, and a project can name that one.
    filters = {name for name in (names or "").split("\0") if name.startswith("filter.")}
    # With -c the first "=" ends the name.
    if names is None or any("=" in name for name in filters):
        return None
    blank = [word for name in sorted(filters) for word in ("-c", name + "=")]
    # A repository inside of this one has settings of its own, so nobody looks into it.
    found = git(folder, *blank, "status", "--porcelain", "--ignore-submodules=dirty")
    return None if found is None else bool(found)


def worktree(block):
    row = dict(path=None, branch=None, commit=None)
    for line in block.splitlines():
        name, _, value = line.partition(" ")
        if name == "worktree":
            row["path"] = value
        elif name == "HEAD":
            row["commit"] = value
        elif name == "branch":
            row["branch"] = value[len("refs/heads/"):] if value.startswith("refs/heads/") else value
    require(row["path"], "worktrees_unreadable")
    if row["commit"]:
        row["uncommitted"] = uncommitted(row["path"])
    return row


def worktrees(folder):
    resolve_exact(folder, "repository_path")
    listed = git(folder, "worktree", "list", "--porcelain")
    require(listed is not None, "not_a_git_repository")
    with ThreadPoolExecutor(8) as pool:
        rows = list(pool.map(worktree, filter(str.strip, listed.split("\n\n"))))
    # A folder inside a project, or a plain one below it, would give the list of that project.
    require(any(Path(row["path"]) == folder for row in rows), "name_the_top_of_a_worktree")
    return rows


def secret(text):
    return SENSITIVE.search(text) or any(
        re.search(r"[0-9]", found) and len(set(found)) >= 16 for found in LONG.findall(text))


def without_keys(text):
    """The text without paragraphs that look like they hold a key, and the line where each began."""
    lines = []

    def leave(match):
        if match.re is PARAGRAPH and not secret(match[0]):
            return match[0]
        lines.append(text.count("\n", 0, match.start()) + 1)
        # The lines stay, so that the next look counts them right.
        return "\n" * match[0].count("\n")

    for pattern in (BLOCK, PARAGRAPH):
        text = pattern.sub(leave, text)
    return re.sub(r"\n{3,}", "\n\n", text).strip(), sorted(lines)


def pieces(text):
    """At most 4 KB each, cut between lines or at least between words where that is possible."""
    raw = text.encode()
    while len(raw) > NOTE:
        # The first byte of a letter never looks like one from its middle.
        end = next(at for at in range(NOTE, 0, -1) if raw[at] & 0xC0 != 0x80)
        cut = max(raw.rfind(b"\n", NOTE // 2, end), 0) or max(raw.rfind(b" ", NOTE // 2, end), 0) or end
        yield raw[:cut].decode().strip()
        raw = raw[cut:].lstrip()
    if raw:
        yield raw.decode()


def notes(path):
    """What one file gives: its notes, the lines that stay behind and its sha256."""
    require(path.name in NOTES, "name_a_soul_or_memory_file")
    raw = source_file(path, FILE)
    try:
        text = raw.decode("utf-8-sig").replace("\r\n", "\n").replace("\r", "\n")
    except UnicodeDecodeError:
        raise Refused("not_utf8") from None
    require(not CONTROL.search(text), "control_characters")
    text, left = without_keys(text)
    kind = NOTES[path.name]
    whose = re.sub(r"[^a-z0-9]+", "-", path.parent.name.lower()).strip("-")[:32].strip("-") or "project"
    rows = [dict(id=f"orca-{whose}-{kind}-{n:02}", author="operator", source=f"orca-{kind}", text=piece)
            for n, piece in enumerate(filter(None, pieces(text)), 1)]
    return rows, left, digest(raw)


def whole(name):
    """A name below here as a whole path. A link on the way and a detour in a whole path stay
    refused, so that the file is the one that its name says."""
    return Path(name if os.path.isabs(name) else os.path.abspath(name))


def convert(options):
    folder, files = whole(options.repository), [whole(name) for name in options.note]
    require((options.out is None) == (options.expect is None), "use_expect_and_out_together")
    if options.out is not None:
        out = whole(options.out)
        check_output(out)
        require(not os.path.lexists(options.out), "output_exists_choose_new_path")
        require(files, "name_a_soul_or_memory_file")
    told = dict(version=1, status="preview", worktrees=worktrees(folder), notes=[], left_out=[], stays=STAYS)
    packet, sources = dict(version=1, agents=[], memories=[]), []
    for path in files:
        rows, left, sha = notes(path)
        sources.append([str(path), sha])
        packet["memories"] += rows
        told["notes"] += [dict(id=row["id"], file=str(path), bytes=len(row["text"].encode())) for row in rows]
        told["left_out"] += [dict(file=str(path), line=line, why="looks like a key or a password") for line in left]
    ids = [row["id"] for row in packet["memories"]]
    require(len(set(ids)) == len(ids), "two_notes_have_one_name")
    require(len(encode(packet)) < PACKET, "too_many_notes")
    told["preview_sha256"] = digest(encode(["spool-orca-v1", str(folder), sources, packet]))
    if options.out is not None:
        require(options.expect == told["preview_sha256"], "changed_since_preview_review_again")
        require(ids, "no_notes")
        write_packet(out, packet)
        told["status"] = "written"
    return told


def main():
    parser = argparse.ArgumentParser(prog="orca_import.py", allow_abbrev=False, description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--repository", required=True, help="Folder of the project, or of one of its worktrees")
    parser.add_argument("--note", action="append", default=[], metavar="FILE",
                        help="One SOUL.md or MEMORY.md. Repeat for more")
    parser.add_argument("--expect", metavar="SHA256", help="The `preview_sha256` you have read")
    parser.add_argument("--out", metavar="FILE", help="A new .json file for `spool team import`")
    try:
        told, code = convert(parser.parse_args()), 0
    except Refused as why:
        told, code = dict(version=1, status="error", reason=str(why)), 2
    except (OSError, ValueError):
        told, code = dict(version=1, status="error", reason="source_or_output_unavailable"), 2
    print(json.dumps(told, indent=2))
    return code


if __name__ == "__main__":
    sys.exit(main())
