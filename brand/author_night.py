"""Reproduce author-night-receipt.json from the pinned public Git/check receipt.

Run from a checkout with the two public Git objects below locally available.
No GitHub call or local agent data is read. Print the receipt to stdout.
"""
import collections
import csv
import datetime
import io
import json
import re
import subprocess

RECEIPT = "8a207767daf3aef9b9e6c990b1b7d9fe543beb8f"
SOURCE = "e87ed621e24a2e2729f0724cb1bc44bebac14bd2"
START = "2026-12-23T00:00:00Z"
END = "2026-12-23T12:00:00Z"
LANES = ["claude","agy","devin","grok","cursor","instinct","anthropic","glm","unnamed"]


def git(*args):
    return subprocess.check_output(["git", *args], text=True).rstrip("\n")


def stamp(s):
    return int(datetime.datetime.fromisoformat(s.replace("Z","+00:00")).timestamp())


def make():
    count = json.loads(git("show", f"{RECEIPT}:numbers.json"))
    assert count["commit"] == SOURCE
    agents = {a["id"]:a for a in json.loads(git("show",f"{SOURCE}:adapters/agents.json"))}
    signs = {s:a["id"] for a in agents.values() for s in a.get("signs",[])}
    def signed(w):
        w = w.rpartition("<")[2].rstrip(">").strip().lower()
        n,_,h = w.partition("@")
        return signs.get(n.rpartition("+")[2] if h=="users.noreply.github.com" else w)
    def worker(w):
        if "@" in w and signed(w):
            return signed(w)
        name = w.partition("<")[0].strip()
        if not re.fullmatch(r"\w[\w .+-]{0,63}",name):
            return None
        matches = [k for k in agents if (name+"-").startswith(k+"-")]
        k = max(matches,key=len,default=name)
        a = agents.get(k,{})
        return k if "kind" in a else a.get("uses",k)
    fmt = "%H%x00%P%x00%at%x00%ct%x00%an <%ae>%x00%(trailers:key=Co-Authored-By,valueonly,unfold,separator=%x01)%x00%(trailers:key=Written-By,valueonly,unfold,separator=%x01)"
    commits = {}
    for row in git("log","--format="+fmt,SOURCE).splitlines():
        h, parents, at, ct, author, co, wr = row.split("\0")
        names = {x for x in [signed(w) for w in [author,*co.split("\1")]]+
                 [worker(w) for w in wr.split("\1") if w] if x}
        commits[h] = (parents.split(),int(at),int(ct),names)
    proven = {r["merge"]:r for r in csv.DictReader(
        io.StringIO(git("show",f"{RECEIPT}:verified.tsv")),delimiter="\t")}
    line,h = [],SOURCE
    while h:
        line.append(h)
        h = next(iter(commits[h][0]),None)
    seen,rows,all_names = set(),[],collections.Counter()
    lo,hi = stamp(START),stamp(END)
    for h in reversed(line):
        todo,distinct,unknown,multi,groups = [h],0,0,0,collections.defaultdict(list)
        landed = commits[h][2]
        while todo:
            x = todo.pop()
            if x in seen:
                continue
            seen.add(x)
            parents,at,_,names = commits[x]
            todo.extend(parents)
            if len(parents)>=2:
                continue
            all_names.update(names)
            if h not in proven or not lo<=landed<hi:
                continue
            assert at<=landed, "inverted author time"
            distinct+=1
            unknown+=not names
            multi+=len(names)>1
            names=names or {"unnamed"}
            assert names<=set(LANES), "unrecognized attribution"
            for name in names:
                groups[(LANES.index(name),at<lo)].append(at-lo)
        if h not in proven or not lo<=landed<hi:
            continue
        group = [dict(lane=lane,pre=pre,first=min(pts),last=max(pts),count=len(pts))
                 for (lane,pre),pts in sorted(groups.items())]
        assert sum(g["count"] for g in group)-multi==distinct
        rows.append(dict(step=h,pr=int(proven[h]["pull request"]),landing_second=landed-lo,
                         distinct=distinct,unknown=unknown,multi=multi,groups=group))
    rows.sort(key=lambda r:(r["landing_second"],r["step"]))
    assert all_names==collections.Counter({a["id"]:a["changes"] for a in count["agents"]})
    assert len(rows)==301 and sum(r["distinct"] for r in rows)==1423
    assert sum(START<=r["merged"]<END for r in proven.values())==300
    assert sum(r["unknown"] for r in rows)==71 and sum(r["multi"] for r in rows)==2
    assert sum(g["count"] for r in rows for g in r["groups"] if g["pre"])==114
    return dict(receipt=RECEIPT,counted_source=SOURCE,start=START,end=END,lanes=LANES,
        distinct=1423,checked_prs_by_github_merged_at=300,checked_steps_by_git_landing_at=301,
        prewindow_distinct=114,definition="One group per checked first-parent step, named attribution lane and whether its recorded Git author timestamp precedes window. The group starts at its earliest recorded Git author timestamp, reaches actual step landing timestamp; counts are named participation, duplicate names not unique.",events=rows)


if __name__=="__main__":
    print(json.dumps(make(),separators=(",",":")))
