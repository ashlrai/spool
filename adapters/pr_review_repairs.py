#!/usr/bin/env python3
"""Gather the review comments of a pull request into one revision draft.

Orca sends the review comments of a pull request back to an agent. This adapter
is for pull requests that the owner's own factory made. It reads saved GitHub
review threads, or reads them through `gh` with --fetch, together with the
current head commit. It keeps unresolved, current threads written by owners,
members or collaborators, and puts their file, line and text into one draft of
at most 2,000 bytes for `spool queue revise`. What they wrote about the whole
change when they last asked for changes comes first. Before all of that it names
the checks that failed on that commit, and nothing that they said. Text is quoted as the reviewer's
wish. It cannot change the files, the check, the workers or the budget of the
job. Comments are not replied to or resolved. Comments beyond the limit are
listed by ID as left over, never cut in the middle without saying so. Outdated
threads and comments on files outside the writable files of the job are listed
apart and left out.

By default it prints the draft and a sha256, and below them the command that
hands it in. Only --submit with that sha256 does, and it refuses when the head
or the comments changed since.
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
import shlex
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
QUERY = """query($owner: String!, $name: String!, $number: Int!, $threads: String, $checks: String) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      headRefOid
      commits(last: 1) { nodes { commit { oid statusCheckRollup { contexts(first: 100, after: $checks) { pageInfo { hasNextPage endCursor } nodes {
        ... on CheckRun { name conclusion }
        ... on StatusContext { context state }
      } } } } } }
      latestOpinionatedReviews(first: 100) {
        nodes { id databaseId state bodyText authorAssociation author { login } }
      }
      reviewThreads(first: 100, after: $threads) {
        pageInfo { hasNextPage endCursor }
        nodes {
          id isResolved isOutdated path line originalLine startLine
          comments(first: 100) { nodes { id databaseId bodyText authorAssociation author { login } } }
        }
      }
    }
  }
}"""


# GitHub gives a hundred of each at a time.
PAGES = 20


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
    said = {"head": head, "failed": failed_of(pull, head),
            "threads": [thread_of(n, prefix) for n in nodes if isinstance(n, dict)]}
    reviews = reviews_of(pull)
    # Without one the draft keeps the name that it had before Spool read them.
    return {**said, "reviews": reviews} if reviews else said


def reviews_of(pull):
    """What was written about the whole change by those who still ask for changes."""
    reviews = pull.get("latestOpinionatedReviews") or {}
    nodes = reviews.get("nodes") if isinstance(reviews, dict) else reviews
    asks = [comment_of(n) for n in nodes or []
            if isinstance(n, dict) and n.get("state") == "CHANGES_REQUESTED"]
    return [comment for comment in asks if comment["text"]]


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


def lists_of(doc):
    """The newest commit, and the lists of an answer that can go on in the next one."""
    pull = ((doc.get("data") or {}).get("repository") or {}).get("pullRequest") or {}
    commits = (pull.get("commits") or {}).get("nodes") or [{}]
    checks = (commits[0].get("commit") or {}).get("statusCheckRollup") or {}
    # A commit without checks has no list of them. `pull_of` says what else is missing.
    lists = {"threads": pull.get("reviewThreads"), "checks": checks.get("contexts")}
    return pull.get("headRefOid"), {name: found for name, found in lists.items() if found}


def fetch(argv):
    """What GitHub says about the pull request, with every page of its lists."""
    whole = json.loads(call(argv))
    head, lists = lists_of(whole)
    for _ in range(PAGES):
        pages = {name: found.get("pageInfo") or {} for name, found in lists.items()}
        more = {name: page["endCursor"] for name, page in pages.items() if page.get("hasNextPage")}
        if not more:
            return whole
        after = [arg for name, cursor in more.items() for arg in ("-f", f"{name}={cursor}")]
        now, found = lists_of(json.loads(call([*argv, *after])))
        require(now == head, "changed_meanwhile")
        # A list that has ended comes from its start again, and nobody looks at it.
        for name in more:
            lists[name]["nodes"] += found[name]["nodes"]
            lists[name]["pageInfo"] = found[name].get("pageInfo")
    raise Refused("too_long")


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
        read = lambda: fetch(["gh", "api", "graphql", "-f", f"query={QUERY}", *where,
                              "-F", f"number={args.pr}"])
    else:
        read = lambda: json.loads(sys.stdin.buffer.read() if args.threads == "-"
                                  else Path(args.threads).read_bytes())
    try:
        return pull_of(read(), args.prefix)
    except OSError:
        raise Refused("threads_missing")
    except ValueError:
        raise Refused("threads_not_json")
    except (AttributeError, KeyError, TypeError):
        raise Refused("no_threads")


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
    where = thread["path"] if thread else "The whole change"
    if thread and thread["line"] is not None:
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

    def take(comment, thread=None):
        nonlocal size
        piece = entry(thread, comment)
        if size + len(piece.encode()) + 1 > limit:
            left_over.append(comment["id"])
        else:
            pieces.append(piece)
            size += len(piece.encode()) + 1
            kept.append(comment["id"])

    for review in said.get("reviews", []):
        if review["association"] in RIGHTS:
            take(review)
        else:
            strangers.append(review["id"])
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
                    take(comment, thread)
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
    require(args.submit != "", "submit_needs_the_sha256_of_the_draft")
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


def hand_in_with(argv, *more):
    """Print the same command with what hands it in, for whoever typed it. Spool itself starts this
    without a file, and hands it in on its own."""
    if sys.argv[0].endswith(".py"):
        windows = os.name == "nt"
        words = ["python" if windows else "python3", sys.argv[0], *argv, *more]
        line = subprocess.list2cmdline(words) if windows else shlex.join(words)
        print(f"Nothing was handed in. This does it:\n  {line}", file=sys.stderr)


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
    parser.add_argument("--submit", metavar="SHA256", nargs="?", const="",
                        help="the printed sha256; hands the draft in only if nothing changed")
    return parser.parse_args(argv)


def main():
    try:
        result = run(parse(sys.argv[1:]))
    except Exception as exc:
        reason = str(exc) if isinstance(exc, Refused) else type(exc).__name__
        print(encode(dict(version=1, state="refused", why=reason)).decode())
        return 2
    print(encode(result).decode(), flush=True)
    if result["state"] == "draft" and result["draft"]:
        hand_in_with(sys.argv[1:], "--submit", result["sha256"])
    return 0


if __name__ == "__main__":
    sys.exit(main())
