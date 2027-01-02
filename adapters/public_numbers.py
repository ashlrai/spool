#!/usr/bin/env python3
"""What a project on GitHub can prove about itself, counted from its history and from what
GitHub shows to everybody. `spool numbers` runs this in a clone. Standard library only.

Most of it needs Git alone. GitHub knows the stars, the releases, who has an account, and
whether the checks of a pull request had passed before it was merged. It deletes checks after
90 days. So `--publish` also writes down which merges had passed, on a branch of the project,
and what stands there once still counts later.
"""

import argparse
from bisect import bisect_right
from collections import Counter
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
from statistics import median
import subprocess
import sys
import time

BRANCH, NUMBERS, PROVEN = "numbers", "numbers.json", "verified.tsv"
LOOP = "spool@localhost"  # The author of what Spool lands. Its agents stand below each change.
HOUR, DAY = 3600, 86400
MONDAY = 4 * DAY  # The first one that computers count.
# GitHub keeps no check for longer.
KEPT = 400 * DAY
# Retain the latest actual observation on each UTC day, for at most this many days.
STAR_DAYS = 256
HEAD = "merge\tpull request\tmerged\tchecked commit\tpassed\tlent by\tagent"
# `spool contribute` writes this at the top of a request, and below it who did the work.
LENT = re.compile(r"<!-- spool-contribution -->\n(?:.*?^Agent: ([\w.-]{1,40})\s*$)?", re.S | re.M)
NAMED = re.compile(r"\w[\w .+-]{0,63}")
REQUESTS = """query($owner: String!, $name: String!, $after: String) {repository(owner: $owner, name: $name) {
  pullRequests(states: MERGED, first: 50, after: $after, orderBy: {field: UPDATED_AT, direction: DESC}) {
    pageInfo {hasNextPage endCursor} nodes {number updatedAt mergedAt body author {login} mergeCommit {oid} commits(last: 1) {nodes {commit {oid
      statusCheckRollup {contexts(first: 100) {pageInfo {hasNextPage} nodes {
        ... on CheckRun {name conclusion startedAt completedAt checkSuite {workflowRun {databaseId}}}
        ... on StatusContext {context state createdAt}}}}}}}}}}}"""


class Stop(Exception):
    """Says what a person can do about it."""


def call(*words, text=None, env=None):
    try:
        return subprocess.run(words, input=text, env=env, capture_output=True, encoding="utf-8", errors="replace", check=True).stdout
    except FileNotFoundError:
        raise Stop(f"{words[0]} is not installed") from None
    except subprocess.CalledProcessError as error:
        said = error.stderr.strip().splitlines()
        raise Stop(f"{' '.join(words[:3])} failed: {said[-1] if said else error.returncode}") from None


def git(*words, **more):
    return call("git", *words, **more).strip()


def github(path, *words):
    """The rows of all pages, or the one thing that is there."""
    rows = call("gh", "api", "--paginate", path, "--jq", 'if type == "array" then .[] else . end | tojson', *words)
    return [json.loads(row) for row in rows.splitlines()]


def published(name):
    """A file as it was written the last time. The last row of a table can end with empty fields."""
    try:
        return call("git", "show", f"refs/remotes/origin/{BRANCH}:{name}")
    except Stop:
        return ""


def stamp(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def seconds(text):
    return int(datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp())


# Manual recovery is tied to an exact successful Verify push, not just a current branch name.
SPOOL_REPO, VERIFY_WORKFLOW = "ashlrai/spool", 462106041


def verify_receipt(run_id):
    """Read only the fixed public run endpoint, without a token or redirects."""
    from urllib.error import URLError
    from urllib.request import build_opener, HTTPRedirectHandler, Request

    class NoRedirect(HTTPRedirectHandler):
        def redirect_request(self, req, fp, code, msg, headers, newurl):
            return None

    url = f"https://api.github.com/repos/{SPOOL_REPO}/actions/runs/{run_id}"
    try:
        with build_opener(NoRedirect).open(Request(url, headers={"Accept": "application/vnd.github+json",
                                                                  "User-Agent": "spool-numbers"}), timeout=10) as response:
            raw = response.read(128 * 1024 + 1)
        if len(raw) <= 128 * 1024:
            return json.loads(raw)
    except (URLError, OSError, ValueError):
        pass
    raise Stop("cannot read the public Verify run")


def bound_receipt(repo, expected, run_id, now):
    if repo != SPOOL_REPO or not expected or not re.fullmatch(r"[a-f0-9]{40}", expected) or not run_id or not re.fullmatch(r"[1-9][0-9]{0,19}", run_id):
        raise Stop("manual count requires the canonical commit and Verify run ID")
    if git("rev-parse", "--verify", "HEAD") != expected or git("rev-parse", "--verify", "refs/remotes/origin/main") != expected:
        raise Stop("the checkout or fetched main moved beyond the requested commit")
    run = verify_receipt(run_id)
    if not isinstance(run, dict) or any(run.get(key) != value for key, value in {
        "id": int(run_id), "workflow_id": VERIFY_WORKFLOW, "name": "Verify", "path": ".github/workflows/ci.yml",
        "event": "push", "status": "completed", "conclusion": "success", "head_branch": "main", "head_sha": expected,
    }.items()) or any(not isinstance(run.get(key), dict) or run[key].get("full_name") != repo for key in ("repository", "head_repository")):
        raise Stop("Verify did not prove this exact canonical main push")
    try:
        prior = json.loads(published(NUMBERS))
        old = prior["commit"]
        at = seconds(prior["read_at"])
        if (prior["version"] != 1 or prior["repository"] != repo or prior["branch"] != "main"
                or not re.fullmatch(r"[a-f0-9]{40}", old)
                or prior["read_at"] != stamp(at) or at > now - 45 * 60
                or stamp(seconds(prior["started_at"])) != prior["started_at"] or prior["started_at"] > prior["read_at"]
                or any(type(prior[key]) is not int or prior[key] < 0 for key in ("changes", "verified"))
                or prior["verified"] > prior["changes"]):
            raise ValueError
    except (ValueError, KeyError, TypeError, OverflowError, AttributeError):
        raise Stop("prior public count is missing, malformed or less than 45 minutes old") from None
    # The old published source must still be in the immutable tree being counted.
    git("merge-base", "--is-ancestor", old, expected)
    return prior


def bound_result(numbers, prior, expected):
    if (numbers.get("commit") != expected or numbers.get("repository") != prior["repository"]
            or numbers.get("branch") != "main" or numbers.get("version") != 1
            or numbers.get("started_at") != prior["started_at"]
            or numbers.get("read_at", "") <= prior["read_at"]
            or any(type(numbers.get(key)) is not int or numbers[key] < prior[key] for key in ("changes", "verified"))
            or numbers["verified"] > numbers["changes"]):
        raise Stop("the bound count is not a monotonic receipt for the requested commit")


class Agents:
    """Who of those that commits name is an agent."""

    def __init__(self, table):
        self.rows = {row["id"]: row for row in table}
        self.signs = {sign: row["id"] for row in table for sign in row.get("signs", [])}

    def signed(self, who):
        """An author, somebody that a commit thanks, or a login."""
        who = who.rpartition("<")[2].rstrip(">").strip().lower()
        name, _, home = who.partition("@")
        return self.signs.get(name.rpartition("+")[2] if home == "users.noreply.github.com" else who)

    def worker(self, name):
        """A worker of Spool has the name of its agent, and maybe more after it."""
        if "@" in name and self.signed(name):
            return self.signed(name)
        name = name.partition("<")[0].strip()
        if not NAMED.fullmatch(name):  # Anybody can write one, and it goes on a page. No address does.
            return None
        found = [key for key in self.rows if f"{name}-".startswith(f"{key}-")]
        key = max(found, key=len, default=name)
        row = self.rows.get(key, {})
        return key if "kind" in row else row.get("uses", key)  # A model works in the agent of its maker.

    def told(self, key, changes):
        row = self.rows.get(key, {})
        return {"id": key, "name": row.get("name", key), "mark": row.get("mark"), "changes": changes}


def steps(ref, agents):
    """Each step of the branch, oldest first, with the changes it brought. A merge is no change."""
    lists = "%x00".join(f"%(trailers:key={key},valueonly,unfold,separator=%x01)" for key in ("Co-Authored-By", "Written-By"))
    loop = set(git("rev-list", "--grep=^Spool-Job: ", ref).split())
    commits = {}
    for row in git("log", f"--format=%H%x00%P%x00%at%x00%ct%x00%an <%ae>%x00{lists}", ref).split("\n"):
        name, parents, *rest = row.split("\0")
        commits[name] = parents.split(), *rest
    line, name = [], next(iter(commits))
    while name:
        line.append(name)
        name = next(iter(commits[name][0]), None)
    seen = set()
    for step in reversed(line):
        brought, todo, landed = [], [step], int(commits[step][2])
        while todo:
            name = todo.pop()
            if name in seen:
                continue
            seen.add(name)
            parents, written, _, author, thanked, workers = commits[name]
            todo += parents
            if len(parents) < 2:
                who = {agents.signed(one) for one in [author, *thanked.split("\1")]} | {
                    agents.worker(one) for one in workers.split("\1") if one}
                brought.append({"commit": name, "written": int(written), "loop": name in loop, "agents": who - {None}})
        yield {"commit": step, "landed": landed, "merge": len(commits[step][0]) > 1, "changes": brought}


def passed(request, required):
    """The checks that prove a request, or nothing. They ran on its last commit and had passed
    when it was merged. Those that the project requires decide. Where there is none of them,
    every workflow of the project does that ran. One that the merge itself began proves nothing."""
    rollup = request["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
    if rollup and rollup["contexts"]["pageInfo"]["hasNextPage"]:
        return []  # One of those that were not read can have failed.
    checks = [(one.get("name") or one.get("context"), one.get("conclusion") or one.get("state"),
               one.get("completedAt") or one.get("createdAt"), (one.get("checkSuite") or {}).get("workflowRun"),
               one.get("startedAt") or "")
              for one in (rollup["contexts"]["nodes"] if rollup else [])]
    count = [one for one in checks if one[0] in required] or [one for one in checks if one[3] and one[4] <= request["mergedAt"]]
    fine = all(state in ("SUCCESS", "NEUTRAL", "SKIPPED") and at and at <= request["mergedAt"] for _, state, at, *_ in count)
    return sorted({name for name, state, *_ in count if state == "SUCCESS"}) if fine else []


def proven(repo, required, now):
    """The merges that had passed: what was written down before, and what GitHub shows of the rest."""
    rows = {row.split("\t")[0]: row for row in published(PROVEN).splitlines()[1:]}
    last = json.loads(published(NUMBERS) or "{}").get("read_at")
    # An hour more, in case GitHub was slow to say how a check ended.
    since = stamp(max(now - KEPT, seconds(last) - HOUR if last else 0))
    owner, name = repo.split("/")
    more = []
    while True:
        page = json.loads(call("gh", "api", "graphql", "-f", f"query={REQUESTS}", "-f", f"owner={owner}", "-f", f"name={name}", *more))
        page = page["data"]["repository"]["pullRequests"]
        for request in page["nodes"]:
            checks = passed(request, required)
            if checks and request["mergeCommit"]:
                merge, tested = request["mergeCommit"]["oid"], request["commits"]["nodes"][0]["commit"]["oid"]
                lent = LENT.match(request["body"].replace("\r", "")) if request["author"] else None
                rows[merge] = "\t".join([merge, str(request["number"]), request["mergedAt"], tested, ", ".join(checks),
                                         lent and request["author"]["login"] or "", lent and lent[1] or ""])
        if not page["pageInfo"]["hasNextPage"] or page["nodes"][-1]["updatedAt"] < since:
            return rows
        more = ["-f", f"after={page['pageInfo']['endCursor']}"]


def lenders(rows, line, agents):
    """Who lent an agent to the project, and what of that landed."""
    brought, people = {step["commit"]: len(step["changes"]) for step in line}, {}
    for merge, _, _, _, _, login, agent in (row.split("\t") for row in rows.values()):
        if login and merge in brought:
            one = people.setdefault(login, {"login": login, "requests": 0, "changes": 0, "agents": []})
            one["requests"] += 1
            one["changes"] += brought[merge]
            key = agent and agents.worker(agent)
            name = key and agents.told(key, 0)["name"]
            one["agents"] = sorted({*one["agents"], name or ""} - {""})
    return sorted(people.values(), key=lambda one: (-one["changes"], one["login"]))


def curve(start, now, *counted):
    """How many there were at the end of each hour, day or week, whichever gives a readable number of them."""
    step, width = next((row for row in (("hour", HOUR), ("day", DAY)) if now - start <= 200 * row[1]), ("week", 7 * DAY))
    first = start - (start - MONDAY) % width
    ends = [first, *range(first + width, now, width), now]
    return {"step": step, "rows": [[stamp(end), *(None if times is None else bisect_right(times, end) for times in counted)]
                                   for end in ends]}


PACE_SECONDS = 15 * 60


def pace(landed, verified, now):
    """Sparse UTC quarter-hours, counted from the same landing times as history. No chart shows more than the days
    of what is longer ago than a month, so such a day is one row, at its first quarter-hour. The website reads all
    of this again and again, and it would grow by thousands of rows each month."""
    every = Counter(at // PACE_SECONDS * PACE_SECONDS for at in landed)
    sound = Counter(at // PACE_SECONDS * PACE_SECONDS for at in verified)
    month, rows = (now // DAY - 30) * DAY, []
    for at in sorted(every):
        if at < month and rows and rows[-1][0] // DAY == at // DAY:
            rows[-1][1] += every[at]
            rows[-1][2] += sound[at]
        else:
            rows.append([at, every[at], sound[at]])
    return {"bucket_seconds": PACE_SECONDS, "rows": rows}


def recent_pace(numbers):
    """The README shows the same last 48 half-hours as the website's default."""
    end = seconds(numbers["read_at"]) // 1800 * 1800
    start = end - 47 * 1800
    bins = [[0, 0] for _ in range(48)]
    for at, all_changes, verified in numbers["pace"]["rows"]:
        i = (at - start) // 1800
        if 0 <= i < len(bins):
            bins[i][0] += all_changes
            bins[i][1] += verified
    return bins


def star_count(value):
    return type(value) is int and 0 <= value <= 2**53 - 1


def star_time(value):
    try:
        return isinstance(value, str) and stamp(seconds(value)) == value
    except (ValueError, TypeError, OverflowError, OSError):
        return False


def star_receipt(repo, branch, count, observed):
    """Only sampled public repository counts, never a reconstruction from user stars."""
    if not star_count(count) or not star_time(observed):
        raise Stop("GitHub did not supply a valid star count")
    days = {}

    def sample(at, value):
        if star_time(at) and star_count(value) and at <= observed:
            before = days.get(at[:10])
            if before is None or at >= before[0]:
                days[at[:10]] = [at, value]

    def prior(raw):
        try:
            receipt = json.loads(raw)
        except ValueError:
            return False
        if not isinstance(receipt, dict) or receipt.get("version") != 1 or receipt.get("repository") != repo or receipt.get("branch") != branch:
            return False
        at, value = receipt.get("read_at"), receipt.get("stars")
        history = receipt.get("star_history")
        if isinstance(history, dict) and history.get("kind") == "observed_github_counts":
            rows = history.get("rows")
            end = history.get("observed_at")
            if (isinstance(rows, list) and 0 < len(rows) <= STAR_DAYS and star_time(end)
                    and end <= observed and star_count(history.get("count")) and history["count"] == value
                    and all(isinstance(row, list) and len(row) == 2 and star_time(row[0]) and star_count(row[1]) for row in rows)
                    and all(a[0][:10] < b[0][:10] for a, b in zip(rows, rows[1:]))
                    and rows[-1] == [end, value]):
                for when, stars in rows:
                    sample(when, stars)
                return True
        # Legacy receipts have the star count sampled during the dated run.
        if history is None:
            sample(at, value)
        return False

    # Bootstrap once from recent actual publications, not the old inferred
    # stargazer curve. A missing or unreadable history is simply a gap.
    if not prior(published(NUMBERS)):
        try:
            revisions = git("log", "--first-parent", "-32", "--format=%H", f"refs/remotes/origin/{BRANCH}").splitlines()
            for revision in reversed(revisions):
                try:
                    prior(git("show", f"{revision}:{NUMBERS}"))
                except Stop:
                    continue
        except Stop:
            pass
    sample(observed, count)
    return {"kind": "observed_github_counts", "observed_at": observed, "count": count,
            "rows": [days[key] for key in sorted(days)[-STAR_DAYS:]]}


# Match complete release filenames, including the tag. The app zip and compressed
# Linux tool are also distributed to users. A source archive is neither.
PACKAGES = {
    "macOS": ("apple-darwin", (".app.zip", ".dmg"), ("",)),
    "Linux": ("unknown-linux-gnu", (".deb",), ("", ".gz")),
    "Windows": ("pc-windows-msvc", ("-setup.exe",), (".exe",)),
}


def release_downloads(releases, observed):
    """One snapshot of GitHub's counters. Never add a previous snapshot to it."""
    if not star_time(observed):
        return None
    by_system = {system: {"app": 0, "cli": 0} for system in PACKAGES}
    assets, seen = {}, set()
    for release in releases:
        if release.get("draft") is True or release.get("prerelease") is True:
            continue
        tag, rid = release.get("tag_name"), release.get("id")
        if (release.get("draft") is not False or release.get("prerelease") is not False
                or not star_time(release.get("published_at")) or release["published_at"] > observed
                or not isinstance(tag, str)
                or not star_count(rid) or not rid or rid in seen or not isinstance(release.get("assets"), list)):
            return None
        seen.add(rid)
        if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
            continue
        names = {}
        for system, (target, app, cli) in PACKAGES.items():
            for cpu in ("aarch64", "x86_64"):
                stem = f"{tag}-{cpu}-{target}"
                names.update({f"Spool-{stem}{end}": (system, "app") for end in app})
                names.update({f"spool-{stem}{end}": (system, "cli") for end in cli})
        for asset in release["assets"]:
            if not isinstance(asset, dict) or not isinstance(asset.get("name"), str):
                return None
            name = asset["name"]
            if name not in names:
                continue
            aid, value = asset.get("id"), asset.get("download_count")
            if (asset.get("state") != "uploaded" or not star_count(aid) or not aid
                    or aid in assets or not star_count(value)):
                return None
            system, kind = names[name]
            by_system[system][kind] += value
            assets[aid] = {"release_id": rid, "id": aid, "name": name, "download_count": value}
    total = sum(sum(group.values()) for group in by_system.values())
    if not assets or not star_count(total):
        return None
    return {"kind": "github_release_assets", "observed_at": observed, "total": total,
            "platforms": by_system, "assets": [assets[aid] for aid in sorted(assets)]}


RIGHTS = ("OWNER", "MEMBER", "COLLABORATOR")


def red_main(issues, start, now):
    """Seconds each UTC day that `main` was red, from issues titled Repair main that a workflow
    of the project or somebody with rights in it opened."""
    kept, spans = [], []
    for issue in issues:
        if not isinstance(issue, dict) or issue.get("pull_request") or issue.get("title") != "Repair main":
            continue
        # Anybody can open an issue with this title.
        by = issue.get("user") or {}
        if by.get("login") != "github-actions[bot]" and issue.get("author_association") not in RIGHTS:
            continue
        try:
            opened = seconds(issue["created_at"])
            closed_at = issue.get("closed_at")
            closed = seconds(closed_at) if closed_at else now
            number = issue["number"]
        except (KeyError, TypeError, ValueError, OverflowError, OSError, AttributeError):
            continue
        if type(number) is not int or closed < opened:
            continue
        kept.append({"number": number, "created_at": issue["created_at"], "closed_at": closed_at})
        spans.append((opened, min(closed, now)))
    kept.sort(key=lambda one: (one["created_at"], one["number"]))
    merged = []
    for opened, closed in sorted(spans):
        if merged and opened <= merged[-1][1]:
            merged[-1][1] = max(merged[-1][1], closed)
        else:
            merged.append([opened, closed])
    days, day, last = [], start - start % DAY, now - now % DAY
    while day <= last:
        red, end = 0, day + DAY
        for opened, closed in merged:
            lo, hi = max(opened, day), min(closed, end)
            if hi > lo:
                red += hi - lo
        days.append([stamp(day)[:10], red])
        day += DAY
    return {"kind": "repair_main_issues", "issues": kept, "days": days}


def first_released(releases):
    """When each commit first came out in a published release that is no prerelease."""
    out = sorted((seconds(one["published_at"]), one["tag_name"]) for one in releases if not one["draft"] and not one["prerelease"])
    if not out:
        return {}
    tags = git("rev-parse", *(f"refs/tags/{tag}^{{commit}}" for _, tag in out)).split()
    parents = {name: more for name, *more in map(str.split, git("rev-list", "--parents", *tags).splitlines())}
    first = {}
    for (at, _), tag in zip(out, tags):
        todo = [tag]
        while todo:
            name = todo.pop()
            if name not in first:
                first[name] = at
                todo += parents[name]
    return first


def release_wait(releases, changes):
    """How long half of the released changes waited for it at most, and how many still wait."""
    try:
        first = first_released(releases)
    except Stop:  # A tag is not in this clone, so nobody can tell what that release had.
        return {"minutes_to_release": None, "changes_not_released": None}
    # A release can be made from a branch that lands later.
    waited = [max(0, first[change["commit"]] - change["landed"]) for change in changes if change["commit"] in first]
    return {"minutes_to_release": round(median(waited) / 60) if waited else None, "changes_not_released": len(changes) - len(waited)}


def count(repo, options, agents, now):
    if git("rev-parse", "--is-shallow-repository") == "true":
        raise Stop("this clone has only the newest commits. Run git fetch --unshallow first")
    (about,) = github(f"repos/{repo}")
    branch, stars = about["default_branch"], about["stargazers_count"]
    stars_at = stamp(int(time.time()))
    if not star_count(stars):
        raise Stop("GitHub did not supply a valid star count")
    line = list(steps(getattr(options, "expected_sha", None) or f"refs/remotes/origin/{branch}", agents))
    # A project says in one of two places what has to pass.
    rules = [rule["parameters"]["required_status_checks"] for rule in github(f"repos/{repo}/rules/branches/{branch}")
             if rule["type"] == "required_status_checks"]
    (older,) = github(f"repos/{repo}/branches/{branch}")
    required = set(options.check or [one["context"] for rule in rules for one in rule] + (
        (older.get("protection") or {}).get("required_status_checks") or {}).get("contexts", []))
    # What landed since this clone was made, or on another branch, would make the list longer than the count.
    here = {step["commit"] for step in line}
    rows = {merge: row for merge, row in proven(repo, required, now).items() if merge in here}
    changes = [change | {"landed": min(step["landed"], now), "merge": step["merge"], "verified": step["commit"] in rows}
               for step in line for change in step["changes"]]
    landed = sorted(change["landed"] for change in changes)
    sound = sorted(change["landed"] for change in changes if change["verified"])
    waited = [change["landed"] - change["written"] for change in changes if change["merge"]]
    makers = Counter(name for change in changes for name in change["agents"])
    people, others = [], 0
    for one in github(f"repos/{repo}/contributors?anon=1&per_page=100"):
        login, mail = one.get("login"), one.get("email")
        if one["type"] != "Bot" and mail != LOOP and not agents.signed(login or f"<{mail}>"):
            others += not login
            people += [login] if login else []
    releases = github(f"repos/{repo}/releases?per_page=100")
    numbers = {
        "version": 1, "repository": repo, "branch": branch, "commit": line[-1]["commit"], "read_at": stamp(now),
        "started_at": stamp(landed[0]), "days": (now - landed[0]) // DAY,
        "changes": len(changes), "verified": len(sound), "verified_since": stamp(sound[0]) if sound else None,
        "written_by_loop": sum(change["loop"] for change in changes),
        "last_7_days": {"changes": len(landed) - bisect_right(landed, now - 7 * DAY), "verified": len(sound) - bisect_right(sound, now - 7 * DAY)},
        "merges": sum(step["merge"] for step in line), "verified_merges": sum(step["commit"] in rows for step in line),
        "required_checks": sorted(required), "minutes_to_land": round(median(waited) / 60) if waited else None,
        **release_wait(releases, changes),
        "releases": sum(not one["draft"] for one in releases), "stars": stars,
        "agents": [agents.told(*row) for row in makers.most_common()],
        "people": people, "people_without_account": others, "lent": lenders(rows, line, agents),
        "history": curve(landed[0], now, landed, sound, None),
        "star_history": star_receipt(repo, branch, stars, stars_at),
        "pace": pace(landed, sound, now),
        # Counted here so a missing bench/red_main.py does not hold the public receipt.
        "red_main": red_main(github(f"repos/{repo}/issues?state=all&per_page=100"), landed[0], now),
    }
    if repo == SPOOL_REPO and branch == "main":
        downloads = release_downloads(releases, stamp(int(time.time())))
        if downloads:
            numbers["downloads"] = downloads
    if options.topic:
        # Not all pages, since each of them has the total again.
        found = json.loads(call("gh", "api", f"search/repositories?q=topic:{options.topic}&per_page=1"))
        numbers |= {"topic": options.topic, "projects_with_topic": found["total_count"]}
    return numbers, "\n".join([HEAD, *sorted(rows.values(), key=lambda row: row.split("\t")[2::-1])]) + "\n"


def day(text):
    return datetime.fromisoformat(text[:10]).strftime("%B %d, %Y").replace(" 0", " ")


def picture(numbers, dark=False):
    """The number and its curve for a README. One for each theme, because GitHub has a theme of its own."""
    ink, soft, line, dye = ("#f2f4fa", "#a6acc4", "#30343f", "#a2afff") if dark else ("#171a3d", "#575c7c", "#dfe2f2", "#3f4bd1")
    rows, some, every, first = numbers["history"]["rows"], numbers["verified"], numbers["changes"], numbers["started_at"]
    # GitHub has deleted the checks of an older project. What came before the first one that is known would only look unproven.
    old = some and seconds(numbers["verified_since"]) - seconds(first) > 90 * DAY
    if old:
        first, rows = numbers["verified_since"], [row for row, after in zip(rows, rows[1:]) if after[2]] + rows[-1:]
    # A project without checks on GitHub has no number to be proud of yet, but it has changes.
    what, column, most = ("verified changes", 2, some) if some else ("changes", 1, every)
    left, right, top, bottom, start = 340, 818, 24, 156, seconds(rows[0][0])
    scale = (right - left) / max(seconds(rows[-1][0]) - start, 1)
    path = "M" + "L".join(f"{left + (seconds(row[0]) - start) * scale:.1f} {bottom - row[column] * (bottom - top) / most:.1f}" for row in rows)
    since = f"since {day(first)}"
    if some and not old:
        since = f"of {every:,} {since}"

    def text(x, y, size, color, words, more=""):
        return f'<text x="{x}" y="{y}" font-size="{size}" fill="{color}"{more}>{words}</text>'

    says = f"{most:,} {what} {since}"
    activity = []
    if "pace" in numbers:
        bins = recent_pace(numbers)
        ceiling = max(1, *(all_changes for all_changes, _ in bins))
        activity = [f'<path d="M0 240H818" stroke="{line}"/>',
                    text(0, 201, 17, ink, "Landing pace, last 24 hours", ' font-weight="600"'),
                    text(818, 201, 14, soft, "Half-hour intervals, UTC", ' text-anchor="end"')]
        for i, (all_changes, verified) in enumerate(bins):
            x = i * 17.2
            full, checked = 30 * all_changes / ceiling, 30 * verified / ceiling
            if all_changes:
                activity.append(f'<rect x="{x:.1f}" y="{240-full:.1f}" width="12" height="{full:.1f}" rx="2" fill="{soft}" fill-opacity=".5"/>')
            if verified:
                activity.append(f'<rect x="{x:.1f}" y="{240-checked:.1f}" width="12" height="{checked:.1f}" rx="2" fill="{dye}"/>')
        activity += [text(0, 260, 14, soft, f"{sum(v for _, v in bins):,} verified of {sum(a for a, _ in bins):,} changes"),
                     text(818, 260, 14, soft, "Newest count →", ' text-anchor="end"')]
        says += "; last 24 hours of landings"
    height = 276 if activity else 196
    return "".join([
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 830 {height}" width="830" height="{height}" role="img" fill="none" ',
        f'stroke-linejoin="round" stroke-linecap="round" font-family="system-ui, -apple-system, Segoe UI, sans-serif" aria-label="{says}">',
        text(0, 88, 76, ink, f"{most:,}", ' font-weight="650" letter-spacing="-2"'),
        text(2, 124, 24, ink, what, ' font-weight="600"'), text(2, 154, 17, soft, since),
        f'<path d="M{left} {bottom}H{right}" stroke="{line}"/><path d="{path}V{bottom}H{left}Z" fill="{dye}" fill-opacity=".1"/>',
        f'<path d="{path}" stroke="{dye}" stroke-width="6"/><circle cx="{right}" cy="{top}" r="9" fill="{dye}"/>',
        text(left, 184, 15, soft, day(rows[0][0])), text(right, 184, 15, soft, day(rows[-1][0]), ' text-anchor="end"'), *activity, "</svg>\n"])


def star_picture(history, dark=False):
    """A dated sample chart, with no line across a day that was not observed."""
    bg, ink, soft, grid, axis, dye = (
        ("#0d1117", "#f0f6fc", "#b1bac4", "#30363d", "#8b949e", "#ff7b72")
        if dark else
        ("#ffffff", "#171717", "#525252", "#e5e5e5", "#737373", "#dc2626")
    )
    rows, count = history["rows"], history["count"]
    start, end = seconds(rows[0][0]), seconds(rows[-1][0])
    # Integer, round-number ticks, including zero and one for a new repository.
    peak = max(1, *(value for _, value in rows))
    target = (peak + 4) // 5
    magnitude = 10 ** (len(str(target)) - 1)
    step = next(n * magnitude for n in (1, 2, 5, 10) if n * magnitude >= target)
    ceiling = ((peak + step - 1) // step) * step
    left, right, top, bottom = 64, 462, 92, 231
    x = lambda at: left + (right - left) * (seconds(at) - start) / (end - start) if end > start else (left + right) / 2
    y = lambda value: bottom - (bottom - top) * value / ceiling
    points = [(x(at), y(value)) for at, value in rows]

    def tick_label(value):
        for unit, suffix in ((10**15, "P"), (10**12, "T"), (10**9, "B"), (10**6, "M"), (10**3, "k")):
            if value >= unit:
                whole, rest = divmod(value, unit)
                fraction = f"{rest:0{len(str(unit)) - 1}d}".rstrip("0")
                return f"{whole}{'.' + fraction if fraction else ''}{suffix}"
        return str(value)

    # Observations on consecutive UTC dates may be joined. A disconnected point
    # (or segment) means the intervening dates were not measured.
    path = []
    previous = None
    for (at, _), (a, b) in zip(rows, points):
        day = seconds(at[:10] + "T00:00:00Z")
        move = "L" if previous is not None and day - previous == DAY else "M"
        path.append(f"{move}{a:.1f} {b:.1f}")
        previous = day
    text = lambda at, height, size, color, words, extra="": f'<text x="{at}" y="{height}" font-size="{size}" fill="{color}"{extra}>{words}</text>'
    when = history["observed_at"].replace("T", " ").replace("Z", " UTC")
    first, last = rows[0][0][:10], rows[-1][0][:10]
    label = f"{count:,} GitHub stars; observed {when}. Latest sample per UTC day; gaps are not measured."
    ticks = []
    for value in range(0, ceiling + 1, step):
        level = y(value)
        ticks += [f'<path d="M{left} {level:.1f}H{right}" stroke="{grid}"/>',
                  text(left - 9, f"{level + 5:.1f}", 15, soft, tick_label(value), ' text-anchor="end"')]
    dates = [text(left, 253, 15, soft, first), text(right, 253, 15, soft, last, ' text-anchor="end"')] if first != last else [
        text((left + right) / 2, 253, 15, soft, first, ' text-anchor="middle"')]
    return "".join([
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 300" width="480" height="300" role="img" aria-label="{label}" font-family="system-ui, sans-serif" fill="none">',
        f'<rect width="480" height="300" rx="8" fill="{bg}"/>',
        text(16, 29, 24, ink, "Star history", ' font-weight="650"'),
        text(16, 51, 18, ink, f"{count:,} GitHub stars", ' font-weight="600"'),
        text(16, 72, 14, soft, f"Observed {when}"),
        *ticks,
        f'<path d="M{left} {top}V{bottom}H{right}" stroke="{axis}" stroke-width="1.4"/>',
        f'<path data-series="stars" d="{"".join(path)}" stroke="{dye}" stroke-width="2.8" stroke-linejoin="round" stroke-linecap="round"/>',
        *(f'<circle cx="{a:.1f}" cy="{b:.1f}" r="3" fill="{dye}"/>' for a, b in points),
        *dates,
        text((left + right) / 2, 273, 14, soft, "Date (UTC)", ' text-anchor="middle"'),
        text(16, 291, 13, soft, "One sample per UTC day; gaps are not measured."),
        "</svg>\n"])



def publish(files, now, repository):
    """One commit on top of the branch. The files of the clone stay as they are."""
    tree = "".join(f"100644 blob {git('hash-object', '-w', '--stdin', text=text)}\t{name}\n" for name, text in sorted(files.items()))
    if repository == SPOOL_REPO:
        # Our Vercel project has site as its root. This branch carries receipts,
        # not the website, so its own configuration disables Git deployments.
        config = git("hash-object", "-w", "--stdin", text='{"git":{"deploymentEnabled":false}}\n')
        site = git("mktree", text=f"100644 blob {config}\tvercel.json\n")
        tree += f"040000 tree {site}\tsite\n"
    last = git("for-each-ref", "--format=%(objectname)", f"refs/remotes/origin/{BRANCH}")
    who = {f"GIT_{role}_{part}": value for role in ("AUTHOR", "COMMITTER") for part, value in (("NAME", "Spool"), ("EMAIL", LOOP))}
    commit = git("commit-tree", git("mktree", text=tree), *(["-p", last] if last else []), "-m", f"Numbers of {stamp(now)}", env=os.environ | who)
    git("push", "--quiet", "origin", f"{commit}:refs/heads/{BRANCH}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--publish", action="store_true")
    parser.add_argument("--check", action="append")
    parser.add_argument("--topic")
    parser.add_argument("--agents")
    parser.add_argument("--expected-sha")
    parser.add_argument("--verify-run")
    options = parser.parse_args()
    try:
        where = re.search(r"github\.com[:/]([^/]+/[^/]+?)(?:\.git)?/?$", git("config", "--default", "", "--get", "remote.origin.url"))
        if not where:
            raise Stop("this is no clone of a project on GitHub. Run it in one, with origin as its address there")
        table = json.loads(options.agents or Path(__file__).with_name("agents.json").read_text(encoding="utf-8"))
        now = int(time.time())
        prior = (bound_receipt(where[1], options.expected_sha, options.verify_run, now)
                 if options.expected_sha is not None or options.verify_run is not None else None)
        numbers, rows = count(where[1], options, Agents(table), now)
        if prior is not None:
            bound_result(numbers, prior, options.expected_sha)
        # Keep the per-asset evidence out of the bounded numbers.json response.
        downloads = numbers.get("downloads")
        assets = downloads.pop("assets") if downloads else None
        if options.publish:
            files = {NUMBERS: json.dumps(numbers, indent=1) + "\n", PROVEN: rows, "numbers.svg": picture(numbers),
                     "numbers-dark.svg": picture(numbers, True)}
            if assets:
                files["downloads.json"] = json.dumps({"repository": SPOOL_REPO, **downloads, "assets": assets}, indent=1) + "\n"
            if "star_history" in numbers:
                files |= {"stars.svg": star_picture(numbers["star_history"]),
                          "stars-dark.svg": star_picture(numbers["star_history"], True)}
            publish(files, now, where[1])
            numbers["published"] = f"https://github.com/{where[1]}/tree/{BRANCH}"
        print(json.dumps(numbers))
    except Stop as stop:
        print(json.dumps({"error": str(stop)}))
        sys.exit(1)


if __name__ == "__main__":
    main()
