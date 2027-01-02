#!/usr/bin/env python3
"""Stands in for GitHub: a bare repository, the open issues in `issues`, all
pull requests in `pulls`, the checks of each in `ci` and what was said there
in `said`. It merges for real. With `lost` an issue is opened and nobody
hears of it, with `rule` nothing may be merged, and with `shut` the issues
are closed before that shows in the list. With `queue` it holds there what it
shall merge, until a test does it. With `down` it opens no issue, and `beside`
has what another factory opens just before or after the next one. In `among` is what others
write on an issue just before and after the next comment, and what else changes there. With
`number` the issues count on from there, and with `squash` it makes one commit of each request
and refuses another way."""
import json, re, subprocess, sys, time
from pathlib import Path
root = Path(sys.argv[0]).parent.parent
argv = sys.argv[1:]
what, verb = argv[:2]
def git(*args):
    return subprocess.run(["git", "-C", str(root / "hub.git"), "-c", "user.name=Hub", "-c", "user.email=hub@localhost", *args],
                          check=True, capture_output=True, text=True).stdout.strip()
def load(name, other):
    return json.loads((root / name).read_text()) if (root / name).exists() else other
def save(name, value):
    (root / name).write_text(json.dumps(value))
def after(flag):
    return argv[argv.index(flag) + 1]
def checks(pull):
    # A check can fail while the files have a text, as in `github.py`.
    rows = load("ci", [dict(name="Linux", conclusion="SUCCESS")])
    for row in rows:
        if "with" in row:
            name, text = row["with"]
            has = ["git", "-C", str(root / "hub.git"), "grep", "-qFe", text, pull["headRefOid"], "--", name]
            row["conclusion"] = "SUCCESS" if subprocess.run(has).returncode else "FAILURE"
    return rows
def close(number, reason, comment=None):
    if number in [i["number"] for i in issues]:
        save("closed", load("closed", []) + [dict(number=number, reason=reason, comment=comment)])
    save("issues", [i for i in issues if i["number"] != number])
with (root / "calls").open("a") as log:
    print(json.dumps(argv), file=log)
issues, pulls = load("issues", []), load("pulls", {})
if what == "issue" and verb == "create":
    if (root / "down").exists():
        sys.exit(1)
    beside = load("beside", {})
    save("beside", {})
    issues.extend(beside.get("before", []))
    label, number = dict(name=after("--label")), load("number", 40 + len(issues) + len(load("closed", []))) + 1
    if (root / "number").exists():
        save("number", number)
    issues.append(dict(number=number, title=after("--title"), bodyText=sys.stdin.read(), lastEditedAt=None,
                       authorAssociation="OWNER", author=dict(login="keeper"), labels=dict(nodes=[label]),
                       comments=dict(nodes=[]), assignees=dict(nodes=[]), named=dict(nodes=[]), timelineItems=dict(nodes=[
                           dict(createdAt="2026-01-01T12:00:00Z", label=label, actor=dict(login="keeper"))])))
    save("issues", issues + beside.get("after", []))
    if (root / "lost").exists():
        sys.exit(1)
    print(f"https://github.com/acme/app/issues/{number}")
elif what == "issue" and verb == "comment":
    one = next(i for i in issues if i["number"] == int(argv[2]))
    said, among = one["comments"]["nodes"], load("among", {})
    save("among", {})
    own = dict(bodyText=after("--body"), authorAssociation="OWNER", author=dict(login="keeper"))
    for word in among.get("before", []) + [own] + among.get("after", []):
        word["url"] = f"https://github.com/acme/app/issues/{argv[2]}#issuecomment-{9 + len(said)}"
        word["createdAt"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        said.append(word)
    one.update(among.get("issue", {}))
    save("issues", issues)
    print(own["url"])
elif argv[:3] == ["api", "--method", "DELETE"]:
    gone = "issuecomment-" + argv[3].split("/issues/comments/")[1]
    for one in issues:
        said = one["comments"]["nodes"]
        said[:] = [word for word in said if not word.get("url", "").endswith(gone)]
    save("issues", issues)
elif what == "issue" and verb == "view":
    here = [i for i in issues if i["number"] == int(argv[2]) and not (root / "shut").exists()]
    print(json.dumps(dict(state="OPEN", labels=here[0]["labels"]["nodes"]) if here else dict(state="CLOSED", labels=[])))
elif what == "issue" and verb == "close":
    if int(argv[2]) == load("refuse", None):
        sys.exit(1)
    close(int(argv[2]), after("--reason"), after("--comment") if "--comment" in argv else None)
elif what == "api" and "/check-runs" in verb:
    # In `there` is what fails on each commit of the branch it goes to.
    if load("silent", False):
        sys.exit("GitHub gives no answer")
    commit = verb.split("/commits/")[1].split("/")[0]
    failed = load("there", {}).get(commit, [])
    whole = "details_url" in argv[-1]
    runs = [(name, None) for name in load("runs", {}).get(commit, [])] * whole
    rows = [(name, "failure") for name in failed] + runs or [("Linux", "success")] * whole
    print("\n".join(json.dumps(dict(name=name, conclusion=end)) if whole else name for name, end in rows))
elif what == "api" and "/commits/" in verb and "/status" in verb:
    print("")
elif what == "api" and verb.startswith("repos/"):
    print(json.dumps([["1", "completed"]]))
elif what == "api" and any("isInMergeQueue" in a for a in argv):
    print(json.dumps(dict(isInMergeQueue=int(next(a[7:] for a in argv if a.startswith("number="))) in load("queue", []), autoMergeRequest=None)))
elif what == "api" and verb == "graphql" and any("pullRequest(number:" in a or "issue(number:" in a for a in argv):
    query = next(a[6:] for a in argv if a.startswith("query="))
    repo = {}
    shut = (root / "shut").exists()
    for alias, kind, number in re.findall(r"(\w+):\s*(pullRequest|issue)\(number:\s*(\d+)\)", query):
        n = int(number)
        if kind == "pullRequest":
            pull = pulls.get(str(n))
            repo[alias] = None if pull is None else dict(state=pull["state"], headRefOid=pull["headRefOid"],
                                                         mergeCommit=pull.get("mergeCommit"), statusCheckRollup=checks(pull))
        else:
            here = [i for i in issues if i["number"] == n and not shut]
            repo[alias] = dict(state="OPEN", labels=dict(nodes=here[0]["labels"]["nodes"])) if here else dict(state="CLOSED", labels=dict(nodes=[]))
    print(json.dumps(dict(data=dict(repository=repo))))
elif what == "api":
    label = next(a[6:] for a in argv if a.startswith("label="))
    shown = [i for i in issues if label.lower() in [l["name"].lower() for l in i["labels"]["nodes"]]]
    print(json.dumps(dict(data=dict(viewer=dict(login="keeper"), repository=dict(nameWithOwner="acme/app", issues=dict(nodes=shown))))))
elif verb == "list":
    asked = after("--json").split(",")
    rows = []
    for p in pulls.values():
        if p["state"] != "OPEN":
            continue
        row = {key: p[key] for key in asked if key != "statusCheckRollup"}
        if "statusCheckRollup" in asked:
            # The real one shows no more of them in a list, only in `view`.
            row["statusCheckRollup"] = checks(p)[:100]
        rows.append(row)
    print(json.dumps(rows))
elif verb == "view":
    pull = dict(pulls[argv[2]], statusCheckRollup=checks(pulls[argv[2]]))
    print(json.dumps({key: pull[key] for key in after("--json").split(",")}))
elif verb == "review":
    assert "--comment" in argv
    save("said", load("said", []) + [[int(argv[2]), sys.stdin.read()]])
elif verb == "merge":
    pull = pulls[argv[2]]
    if (root / "rule").exists():
        sys.exit("At least 1 approving review is required")
    assert after("--match-head-commit") == pull["headRefOid"]
    if (root / "queue").exists() and "--from-queue" not in argv:
        save("queue", load("queue", []) + [pull["number"]])
        sys.exit()
    squash = (root / "squash").exists()
    if squash and not {"--squash", "--from-queue"} & set(argv):
        sys.exit("GraphQL: Merge commits are not allowed on this repository. (mergePullRequest)")
    files = git("merge-tree", "--write-tree", "main", pull["headRefOid"])
    made = git("commit-tree", files, "-p", "main", *([] if squash else ["-p", pull["headRefOid"]]), "-m", "Merge")
    git("update-ref", "refs/heads/main", made)
    pull.update(state="MERGED", mergeCommit=dict(oid=made))
    save("pulls", pulls)
    for issue in pull["closingIssuesReferences"]:
        close(issue["number"], "completed")
