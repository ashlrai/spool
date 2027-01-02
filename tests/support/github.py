#!/usr/bin/env python3
"""Stands in for GitHub: one bare repository, one pull request for each branch, the checks
named in `ci` and the open issues in `issues`. With `strict` it merges only what has the
newest commit of `main`, and says that otherwise. With `squash` it makes one commit of each
request and refuses another way. It lists the issues with the label,
one on a page, merges for real and closes what the merged text says it does.
A check can fail while a file has a text (`with`), and can say something
else once it was started again (`then`). What failed on `main` is in `red`, or in
`statuses` if it says so as a status, and `heads` has the commits it checked."""
import json, os, re, subprocess, sys
from pathlib import Path
root = Path(sys.argv[0]).parent.parent
argv, hub, file, issues = sys.argv[1:], root / "hub.git", root / "request", root / "issues"
def git(*args):
    return subprocess.run(["git", "-C", str(hub), "-c", "user.name=Hub", "-c", "user.email=hub@localhost", *args],
                          check=True, capture_output=True, text=True).stdout.strip()
with (root / "calls").open("a") as log:
    print(json.dumps(argv), file=log)
if len(argv) > 2 and (root / f"request-{argv[2]}").exists():
    file = root / f"request-{argv[2]}"
login = os.environ.get("LOGIN")
now = json.loads(file.read_text()) if file.exists() else None
verb = argv[1]
def lines(name):
    return (root / name).read_text().splitlines() if (root / name).exists() else []
def behind():
    # Each request needs the newest commit of `main` there.
    if not (root / "strict").exists():
        return False
    args = ["merge-base", "--is-ancestor", "main", now.get("headRefName", "spool/improve")]
    return subprocess.run(["git", "-C", str(hub), *args]).returncode != 0
def result(check, head):
    if "with" in check:
        name, text = check["with"]
        has = subprocess.run(["git", "-C", str(hub), "grep", "-qFe", text, head, "--", name]).returncode == 0
        check["conclusion"] = "FAILURE" if has else "SUCCESS"
    if "then" in check and head in lines("again"):
        check["conclusion"] = check["then"]
    return check
if argv[:2] == ["api", "user"]:
    print(login or sys.exit("HTTP 403: Resource not accessible by integration"))
elif argv[0] == "repo" and "visibility" in argv:
    print((root / "visibility").read_text())
elif argv[0] == "api" and "/check-runs" in verb and "details_url" in argv[-1]:
    link = "https://github.com/acme/app/actions/runs/1/job/22"
    said = root / ("runs-" + verb.split("/commits/")[1].split("/")[0])
    runs = [[name, "failure"] for name in lines("red")] or [["Linux", "success"]]
    for name, end in json.loads(said.read_text()) if said.exists() else runs:
        print(json.dumps(dict(name=name, conclusion=end, detailsUrl=link)))
elif argv[0] == "api" and "/check-runs" in verb:
    print("\n".join(lines("red")))
elif argv[0] == "api" and "/commits/" in verb and "/status" in verb:
    print("\n".join(lines("statuses")))
elif argv[0] == "api" and verb.startswith("repos/"):
    runs = root / "runs"
    started = json.loads((root / "ci").read_text()) != []
    print(runs.read_text() if runs.exists() else json.dumps([["1", "completed"]] if started else []))
elif argv[0] == "api" and "isInMergeQueue" in argv[-3]:
    print(json.dumps(dict(isInMergeQueue=bool(now.get("queued")), autoMergeRequest=None)))
elif argv[0] == "api" and any("isDraft" in a for a in argv):
    print(json.dumps(dict(data=dict(repository=json.loads((root / "pulls").read_text())))))
elif argv[0] == "api":
    said = issues.read_text()
    if not said.startswith("["):
        sys.exit(print(said))
    label = next(a[6:] for a in argv if a.startswith("label="))
    pages = [[i] for i in json.loads(said) if dict(name=label) in i["labels"]["nodes"]] or [[]]
    for page in pages if "--paginate" in argv else pages[:1]:
        print(json.dumps(dict(data=dict(viewer=dict(login=login or "op"), repository=dict(issues=dict(nodes=page))))))
elif argv[0] == "run" and verb == "rerun":
    with (root / "again").open("a") as log:
        print(git("rev-parse", "spool/improve"), file=log)
elif argv[0] == "run":
    job = root / ("said" + argv[argv.index("--job") + 1])
    said = job if job.exists() else root / "said"
    print("test\tRun\t" + (said.read_text() if said.exists() else "KeyError: 'windows'"))
elif verb == "list":
    each = [json.loads(one.read_text()) for name in ("request", "request-*") for one in root.glob(name)]
    named = lambda one: "--head" not in argv or one.get("headRefName", "spool/improve") in argv
    print(json.dumps([one for one in each if one["state"] == "OPEN" and named(one)]))
elif verb == "create":
    number, head = 7, argv[argv.index("--head") + 1]
    other = lambda one: one["state"] == "OPEN" and one.get("headRefName", "spool/improve") != head
    while file.exists() and other(json.loads(file.read_text())):
        number += 1
        file = root / f"request-{number}"
    now = dict(number=number, url=f"https://github.com/acme/app/pull/{number}", state="OPEN",
               body=sys.stdin.read(), headRefName=head, author=dict(login=login or "app/bot"),
               title=argv[argv.index("--title") + 1], mergeCommit=None, isCrossRepository=False)
    print(now["url"])
elif verb == "view":
    branch = now.get("headRefName", "spool/improve")
    # What comes to the branch after the merge is not part of the request.
    head = now["headRefOid"] = now["state"] == "MERGED" and now.get("headRefOid") or git("rev-parse", branch)
    if head not in lines("heads"):
        with (root / "heads").open("a") as log:
            print(head, file=log)
    now["statusCheckRollup"] = [result(check, head) for check in json.loads((root / "ci").read_text())]
    fits = subprocess.run(["git", "-C", str(hub), "merge-tree", "--write-tree", "main", branch], capture_output=True)
    now["mergeable"] = "CONFLICTING" if fits.returncode else "MERGEABLE"
    if (root / "unknown").exists():
        now["mergeable"] = "UNKNOWN"
    print(json.dumps(dict(now, mergeStateStatus="BEHIND" if behind() else "CLEAN")))
elif verb == "edit":
    now.update(title=argv[argv.index("--title") + 1], body=sys.stdin.read())
elif verb == "close":
    now.update(state="CLOSED", said=argv[argv.index("--comment") + 1])
elif verb == "merge" and (root / "queue").exists() and "--from-queue" not in argv:
    now.update(queued=argv[argv.index("--match-head-commit") + 1])
elif verb == "merge" and behind():
    sys.exit((root / "strict").read_text())
elif verb == "merge" and (root / "squash").exists() and not {"--squash", "--from-queue"} & set(argv):
    sys.exit((root / "squash").read_text())
elif verb == "merge":
    head = argv[argv.index("--match-head-commit") + 1]
    branch = now.get("headRefName", "spool/improve")
    assert head == git("rev-parse", branch)
    if issues.exists():
        words = r"(?i)\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?):?\s+(?:[\w./-]*#|gh-|https://\S+/(?:issues|pull)/)(\d+)"
        closed = re.findall(words, now["body"] + git("log", "--format=%B", f"main..{branch}"))
        issues.write_text(json.dumps([i for i in json.loads(issues.read_text()) if str(i["number"]) not in closed]))
    both = git("merge-tree", "--write-tree", "main", head)
    squash = (root / "squash").exists()
    said = f"{now['title']} (#{argv[2]})\n\n{sys.stdin.read()}" if squash else "Merge"
    made = git("commit-tree", both, "-p", "main", *([] if squash else ["-p", head]), "-m", said)
    git("update-ref", "refs/heads/main", made)
    now.update(state="MERGED", headRefOid=head, mergeCommit=dict(oid=made))
if now:
    file.write_text(json.dumps(now))
