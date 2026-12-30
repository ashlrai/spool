#!/usr/bin/env python3
"""Say whether one change that spans up to eight repositories can land.

    python3 -B repo_groups.py CHANGE.json [RESULTS.json]

A change file names each repository by a name, the folder it lives in, the commit
it builds on, the repositories it has to land after and the missions that do its
work:

{"version": 1, "repositories": [
  {"name": "lib", "path": "lib", "base": "a1b2c3", "after": [],
   "missions": [{"goal": "...", "files": ["x.py"], "writable": ["x.py"],
                 "verify": ["python3", "check.py"]}]}]}

A mission is the one of docs/protocol.md: it needs a check in "verify", and every
path it names has to stay inside its repository. A field that nobody knows is a
mistake, and so is a repository without missions. Without a results file this
prints the plan: each repository with a stable ID for each of its missions, and
the order in which the repositories could land. A results file names each mission
by its ID: {"lib/1": {"state": "verified", "base": "a1b2c3"}}. With one, this
says "verified" only when every mission of every repository was verified on the
base commit that the file recorded, and names whatever keeps it from that. The
repositories are only read: nothing is written to them and nothing is merged.
"""

import json
from pathlib import Path
import subprocess
import sys

MOST = 8
# Fields of a mission that hold paths inside its repository. "root" is one path,
# each of these is a list.
PATHS = ("files", "writable", "verify_files")
# What may stand in a change, and in a repository and a mission of it. The fields of a
# mission are those of `spool schema mission`, and tests/queue_group.rs compares them.
CHANGE = ("version", "repositories")
REPOSITORY = ("name", "path", "base", "after", "missions")
MISSION = ("version", "family", "goal", "root", *PATHS, "verify", "guards", "verify_hints",
           "verify_failure_line", "budget", "timeout_ms", "attempts", "requires",
           "allow_resources", "public")


def git(folder, *args):
    done = subprocess.run(["git", "-C", str(folder), *args],
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=30)
    return done.stdout.decode().strip() if not done.returncode else ""


def commit(folder, base):
    """The commit a recorded base names, or "" when the repository has no such commit."""
    return git(folder, "rev-parse", "--verify", f"{base}^{{commit}}")


def same(folder, said, base):
    """Whether a result names this commit, in full or in short. A branch does not: it moves."""
    return isinstance(said, str) and base.startswith(said.lower()) and commit(folder, said) == base


def unknown(who, given, fields):
    """The fields that nobody reads. A misspelled one would otherwise count as left out."""
    return [f"{who} has the unknown field {field}" for field in given if field not in fields]


def inside(folder, given, absolute=False):
    """Whether a path of the change stays in the repository. A link out counts too."""
    path = Path(given)
    if path.is_absolute() and not absolute or ".." in path.parts:
        return False
    try:
        return (folder / path).resolve().is_relative_to(folder)
    except OSError:
        return False


def missions(repo, name, folder):
    """The missions of one repository with a stable ID each, and what is wrong with them."""
    problems, checked = [], []
    given = repo.get("missions") or []
    if not isinstance(given, list):
        problems.append(f"{name} names missions that are no list")
        given = []
    elif not given:
        problems.append(f"{name} names no missions")
    for place, mission in enumerate(given, 1):
        mission = mission if isinstance(mission, dict) else {}
        mid = f"{name}/{place}"
        problems += unknown(mid, mission, MISSION)
        verify = mission.get("verify")
        if not isinstance(verify, list) or not verify or not all(isinstance(word, str) for word in verify):
            problems.append(f"{mid} has no check")
        for field in ("root", *PATHS):
            paths = mission.get(field)
            paths = [paths] if isinstance(paths, str) else paths or []
            for one in paths:
                # The queue takes `files` and `writable` only from the root of the mission on.
                absolute = field in ("root", "verify_files")
                if not isinstance(one, str) or not inside(folder, one, absolute):
                    problems.append(f"{mid} leaves its repository: {one}")
        checked.append({"id": mid, **mission})
    return checked, problems


def order(needs):
    """Names in an order that lands each after the ones it needs, and any caught in a cycle."""
    done, land = set(), []
    while len(land) < len(needs):
        ready = sorted(name for name, after in needs.items() if name not in done and after <= done)
        if not ready:
            return land, sorted(set(needs) - done)
        land += ready
        done.update(ready)
    return land, []


def plan(file):
    """The change file read and checked: its problems, or a stable plan."""
    problems, repositories = [], []
    file = Path(file)
    try:
        change = json.loads(file.read_text())
        if not isinstance(change, dict):
            raise ValueError("the top is no object")
    except (OSError, ValueError):
        return {"state": "invalid", "problems": [f"{file} is no JSON change"],
                "repositories": [], "land": []}
    problems += unknown("the change", change, CHANGE)
    repos = change.get("repositories")
    if change.get("version") != 1 or not isinstance(repos, list) or not 1 <= len(repos) <= MOST:
        problems.append(f"a change is version 1 and names one to {MOST} repositories")
        repos = ()
    seen = set()
    for place, entry in enumerate(repos or (), 1):
        repo = entry if isinstance(entry, dict) else {}
        name = repo.get("name")
        if not isinstance(name, str) or not name.strip():
            name = Path(str(repo.get("path") or f"repository-{place}")).name
        if name in seen:
            problems.append(f"two repositories are named {name}")
            continue
        seen.add(name)
        problems += unknown(name, repo, REPOSITORY)
        record = {"name": name, "after": [], "missions": []}
        path = repo.get("path")
        if not isinstance(path, str) or not path:
            problems.append(f"{name} names no folder")
        else:
            folder = (file.resolve().parent / path).resolve()
            record["path"] = str(folder)
            if not folder.is_dir():
                problems.append(f"{name} has no folder {path}")
            else:
                base = repo.get("base")
                full = commit(folder, base) if isinstance(base, str) and base and not base.startswith("-") else ""
                if not full:
                    problems.append(f"{name} has no commit {base}")
                else:
                    record["base"] = full
                record["missions"], found = missions(repo, name, folder)
                problems += found
        after = repo.get("after") or []
        if not isinstance(after, list):
            problems.append(f"{name} lands after something that is no list")
            after = []
        record["after"] = [one for one in after if isinstance(one, str)]
        if len(record["after"]) != len(after):
            problems.append(f"{name} lands after something that is no name")
        repositories.append(record)
    known = {repo["name"] for repo in repositories}
    for repo in repositories:
        for one in repo["after"]:
            if one not in known:
                problems.append(f"{repo['name']} lands after {one}, which is no repository of the change")
    needs = {repo["name"]: {one for one in repo["after"] if one in known} for repo in repositories}
    land, cycled = order(needs)
    if cycled:
        problems.append("the landing order has a cycle: " + ", ".join(cycled))
    return {"state": "invalid" if problems else "planned", "problems": problems,
            "repositories": repositories, "land": land}


def verdict(file, results):
    """The plan checked against results: "verified", or what keeps it from that."""
    answer = plan(file)
    if answer["problems"]:
        return answer
    if isinstance(results, dict) and isinstance(results.get("results"), dict):
        results = results["results"]
    if not isinstance(results, dict):
        return dict(answer, state="unverified", problems=[
            "the results cannot be read: the file is not there or holds no JSON object"])
    problems = []
    for repo in answer["repositories"]:
        for mission in repo["missions"]:
            mid = mission["id"]
            got = results.get(mid)
            state = got.get("state") if isinstance(got, dict) else None
            if state is None:
                problems.append(f"{mid} has no result")
            elif state != "verified":
                problems.append(f"{mid} is {state}")
            elif not same(repo["path"], got.get("base"), repo["base"]):
                problems.append(f"{mid} was verified on another base")
    return dict(answer, state="verified" if not problems else "unverified", problems=problems)


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit("call: python3 -B repo_groups.py CHANGE.json [RESULTS.json]\n")
    if len(sys.argv) == 2:
        out = plan(sys.argv[1])
    else:
        try:
            results = json.loads(Path(sys.argv[2]).read_text())
        except (OSError, ValueError):
            results = None
        out = verdict(sys.argv[1], results)
    json.dump(out, sys.stdout, indent=2)
    sys.stdout.write("\n")
    sys.exit(1 if out["problems"] else 0)


if __name__ == "__main__":
    main()
