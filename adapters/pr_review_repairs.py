#!/usr/bin/env python3
"""Gather the review comments of a pull request into one revision draft.

Orca sends the review comments of a pull request back to an agent. This adapter
is for pull requests that the owner's own factory made. It reads saved GitHub
review threads, or reads them through `gh` with --fetch, together with the
current head commit. It keeps unresolved, current threads written by owners,
members or collaborators, and puts their file, line and text into one draft of
at most 2,000 bytes for `spool queue revise`. Before them it names the checks
that failed on that commit, and nothing that they said. Text is quoted as the reviewer's
wish. It cannot change the files, the check, the workers or the budget of the
job. Comments are not replied to or resolved. Comments beyond the limit are
listed by ID as left over, never cut in the middle without saying so. Outdated
threads and comments on files outside the writable files of the job are listed
apart and left out.

By default it prints the draft and a sha256. Only --submit with that sha256
hands it in, and it refuses when the head or the comments changed since.
Nothing is posted to GitHub.

`spool queue revise JOB --id ID --pull NUMBER` runs this with --fetch and hands
the draft in by itself.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import unicodedata

# What `spool queue revise` takes as a comment.
LIMIT = 2000
# What GitHub calls those who work on the project.
RIGHTS = {"OWNER", "MEMBER", "COLLABORATOR"}
QUEUE_ID = re.compile(r"[a-z0-9_-]{1,94}")
# How GitHub says that a check did not pass.
FAILED = {"FAILURE", "ERROR", "TIMED_OUT", "STARTUP_FAILURE", "ACTION_REQUIRED"}
CHECKS = "These checks failed on the pull request of this change: "
LEAD = ("Review comments on the pull request of this change, "
        "quoted as each reviewer wrote them:")
QUERY = """query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      headRefOid
      commits(last: 1) { nodes { commit { oid statusCheckRollup { contexts(first: 100) { nodes {
        ... on CheckRun { name conclusion }
        ... on StatusContext { context state }
      } } } } } }
      reviewThreads(first: 100) {
        nodes {
          id isResolved isOutdated path line originalLine startLine
          comments(first: 100) { nodes { id databaseId bodyText authorAssociation author { login } } }
        }
      }
    }
  }
}"""


class Refused(Exception):
    """Why this run handed nothing in."""


def require(ok, why):
    if not ok:
        raise Refused(why)


def encode(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True,
                      separators=(",", ":"), allow_nan=False).encode()


def call(argv, stdin=b""):
    try:
        done = subprocess.run(argv, input=stdin, capture_output=True, timeout=60)
    except FileNotFoundError:
        raise Refused(os.path.basename(argv[0]) + "_missing")
    except subprocess.SubprocessError:
        raise Refused(os.path.basename(argv[0]) + "_did_not_answer")
    require(done.returncode == 0, os.path.basename(argv[0]) + "_refused")
    return done.stdout


def clean(text):
    """A comment without what nobody sees, as the engine does for issue text."""
    out = []
    for c in text.replace("\r\n", "\n").replace("\r", "\n"):
        o = ord(c)
        if o in (0x85, 0x2028, 0x2029):
            out.append("\n")
        elif c in "\n\t":
            out.append(c)
        elif (o in (0xAD, 0x34F, 0x115F, 0x1160, 0x3164, 0xFEFF, 0xFFA0)
              or 0x17B4 <= o <= 0x17B5 or 0x180B <= o <= 0x180F
              or 0x200B <= o <= 0x200F or 0x2060 <= o <= 0x206F
              or 0xFE00 <= o <= 0xFE0F or 0xFFF0 <= o <= 0xFFF8
              or 0x1BCA0 <= o <= 0x1BCA3 or 0x1D173 <= o <= 0x1D17A
              or 0xE0000 <= o <= 0xE0FFF
              or unicodedata.category(c) in ("Cc", "Cf", "Cs")):
            continue
        else:
            out.append(c)
    return "".join(out).strip()


def comment_of(node):
    author = node.get("author") or {}
    text = node.get("bodyText")
    text = node.get("body") if text is None else text
    return {"id": str(node.get("databaseId") or node.get("id") or ""),
            "author": str(author.get("login") or "?"),
            "association": str(node.get("authorAssociation") or ""),
            "text": clean(str(text or ""))}


def thread_of(node, prefix):
    comments = node.get("comments") or {}
    path = str(node.get("path") or "")
    nodes = comments.get("nodes") if isinstance(comments, dict) else comments
    line = node.get("line") or node.get("originalLine") or node.get("startLine")
    return {"id": str(node.get("id") or ""),
            "resolved": bool(node.get("isResolved", node.get("resolved"))),
            "outdated": bool(node.get("isOutdated", node.get("outdated"))),
            "path": path[len(prefix):] if path.startswith(prefix) else "../" + path,
            "line": line if isinstance(line, int) else None,
            "comments": [comment_of(c) for c in nodes or [] if isinstance(c, dict)]}


def pull_of(doc, prefix):
    """The pull request that a saved file or a `gh` answer describes."""
    require(isinstance(doc, dict), "no_threads")
    data = doc.get("data")
    data = data if isinstance(data, dict) else {}
    repository = doc.get("repository") or data.get("repository")
    repository = repository if isinstance(repository, dict) else {}
    pull = doc.get("pullRequest") or repository.get("pullRequest") or doc
    require(isinstance(pull, dict), "no_threads")
    head = pull.get("headRefOid") or pull.get("head")
    require(isinstance(head, str) and bool(head), "no_head")
    review = pull.get("reviewThreads") or {}
    nodes = review.get("nodes") if isinstance(review, dict) else review
    nodes = pull.get("threads") if nodes is None else nodes
    require(isinstance(nodes, list), "no_threads")
    return {"head": head, "failed": failed_of(pull, head),
            "threads": [thread_of(n, prefix) for n in nodes if isinstance(n, dict)]}


def failed_of(pull, head):
    """The names of the checks that failed on the newest commit, each once."""
    found = []
    try:
        for row in pull["commits"]["nodes"]:
            if row["commit"]["oid"] == head:
                for check in row["commit"]["statusCheckRollup"]["contexts"]["nodes"]:
                    name = clean(str(check.get("name") or check.get("context") or ""))
                    if name and (check.get("conclusion") or check.get("state")) in FAILED:
                        found.append(name.replace("\n", " ")[:100])
    except (AttributeError, KeyError, TypeError):
        # A commit without checks has none of this, and saved threads need not have it.
        pass
    return list(dict.fromkeys(found))


def read_threads(args):
    """The saved file, or GitHub when asked to fetch."""
    if args.fetch:
        require(args.pr is not None, "fetch_needs_--pr")
        if args.repo:
            owner, _, name = args.repo.partition("/")
            require(owner and name and "/" not in name, "repo_as_owner_name")
            where = ["-f", f"owner={owner}", "-f", f"name={name}"]
        else:
            # `gh` fills these with the repository of this folder, and only after -F.
            where = ["-F", "owner={owner}", "-F", "name={repo}"]
        raw = call(["gh", "api", "graphql", "-f", f"query={QUERY}", *where,
                    "-F", f"number={args.pr}"])
    else:
        try:
            raw = (sys.stdin.buffer.read() if args.threads == "-"
                   else Path(args.threads).read_bytes())
        except OSError:
            raise Refused("threads_missing")
    try:
        return pull_of(json.loads(raw), args.prefix)
    except ValueError:
        raise Refused("threads_not_json")


def writable_of(args):
    if args.writable:
        return set(args.writable)
    try:
        shown = json.loads(call([args.spool, "queue", "describe", args.job]))
    except ValueError:
        raise Refused("describe_not_json")
    writable = shown.get("writable") if isinstance(shown, dict) else None
    require(isinstance(writable, list), "describe_not_json")
    return {str(p)[2:] if str(p).startswith("./") else str(p) for p in writable}


def entry(thread, comment):
    where = thread["path"]
    if thread["line"] is not None:
        where += f":{thread['line']}"
    quoted = "\n".join(f"  > {line}" for line in comment["text"].splitlines() or [""])
    return f"- {where} @{comment['author']}:\n{quoted}"


def draft_of(said, writable, limit):
    kept, left_over, resolved, outdated, outside, strangers = [], [], [], [], [], []
    failed, first, pieces = said["failed"], [], []
    if failed:
        line = CHECKS + ", ".join(failed) + "."
        fits = len(line.encode()) <= limit
        first = [line if fits else f"{CHECKS}{len(failed)} of them."]
    size = sum(len(part.encode()) + 1 for part in first) + len(LEAD.encode())
    for thread in said["threads"]:
        if thread["resolved"]:
            resolved.append(thread["id"])
        elif thread["outdated"]:
            outdated.append(thread["id"])
        else:
            path = thread["path"]
            inside = (path[2:] if path.startswith("./") else path) in writable
            for comment in thread["comments"]:
                cid = comment["id"]
                if comment["association"] not in RIGHTS:
                    strangers.append(cid)
                elif not inside:
                    outside.append(cid)
                elif not comment["text"]:
                    continue
                else:
                    piece = entry(thread, comment)
                    if size + len(piece.encode()) + 1 > limit:
                        left_over.append(cid)
                    else:
                        pieces.append(piece)
                        size += len(piece.encode()) + 1
                        kept.append(cid)
    parts = first + ([LEAD, *pieces] if kept else [])
    if parts and left_over:
        # It says so: nothing is cut in the middle.
        tail = f"Left over on the pull request: {', '.join(left_over)}"
        if size + len(tail.encode()) + 1 <= limit:
            parts.append(tail)
    lists = dict(failed=failed, kept=kept, left_over=left_over, resolved=resolved,
                 outdated=outdated, outside=outside, strangers=strangers)
    return "\n".join(parts), lists


def run(args):
    require(QUEUE_ID.fullmatch(args.job), "job_id_check_help")
    require(args.id is None or QUEUE_ID.fullmatch(args.id), "id_check_help")
    said = read_threads(args)
    writable = writable_of(args)
    require(0 < args.limit <= LIMIT, "limit_check_help")
    draft, lists = draft_of(said, writable, args.limit)
    # This names what was seen: head, checks, every comment and what may be written.
    sha = hashlib.sha256(encode({**said, "writable": sorted(writable)})).hexdigest()
    require(args.submit is None or args.submit == sha,
            "changed_since_the_draft_print_it_again")
    rev = args.id or f"rev-{sha[:16]}"
    result = dict(version=1, state="draft", job=args.job, id=rev,
                  head=said["head"], sha256=sha, draft=draft, **lists)
    if args.submit is not None:
        require(draft, "nothing_to_send")
        call([args.spool, "queue", "revise", args.job, "--id", rev],
             encode({"text": draft}))
        result["state"] = "submitted"
    return result


class Parser(argparse.ArgumentParser):
    def error(self, _):
        raise Refused("arguments_check_help")


def parse(argv):
    parser = Parser(prog="pr_review_repairs.py", allow_abbrev=False,
                    description=__doc__.splitlines()[0])
    parser.add_argument("job", help="the queue job whose change the pull request holds")
    parser.add_argument("--id", help="the revision job ID; without one, rev- plus the sha256")
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--threads", metavar="FILE",
                        help="saved GitHub review threads, or - for standard input")
    source.add_argument("--fetch", action="store_true",
                        help="read the threads through gh instead")
    parser.add_argument("--pr", type=int, help="the pull request --fetch reads")
    parser.add_argument("--repo", metavar="OWNER/NAME",
                        help="the project --fetch reads; without it, the repository of this folder")
    parser.add_argument("--writable", metavar="PATH", action="append",
                        help="a file the job may change; without one, the spool program is asked")
    parser.add_argument("--prefix", default="", metavar="FOLDER/",
                        help="where the files of the job are in the repository")
    parser.add_argument("--limit", type=int, default=LIMIT, metavar="BYTES",
                        help="how long the draft can be")
    parser.add_argument("--spool", default="spool", help="the spool program")
    parser.add_argument("--submit", metavar="SHA256",
                        help="the printed sha256; hands the draft in only if nothing changed")
    return parser.parse_args(argv)


def main():
    try:
        result = run(parse(sys.argv[1:]))
    except Exception as exc:
        reason = str(exc) if isinstance(exc, Refused) else type(exc).__name__
        print(encode(dict(version=1, state="refused", why=reason)).decode())
        return 2
    print(encode(result).decode())
    return 0


if __name__ == "__main__":
    sys.exit(main())
