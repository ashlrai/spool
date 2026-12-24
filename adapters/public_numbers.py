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
# From here on a list of who gave a star takes too many requests.
MANY_STARS = 10_000
HEAD = "merge\tpull request\tmerged\tchecked commit\tpassed\tlent by\tagent"
# `spool contribute` writes this at the top of a request, and below it who did the work.
LENT = re.compile(r"<!-- spool-contribution -->\n(?:.*?^Agent: ([\w.-]{1,40})\s*$)?", re.S | re.M)
REQUESTS = """query($owner: String!, $name: String!, $after: String) {repository(owner: $owner, name: $name) {
  pullRequests(states: MERGED, first: 50, after: $after, orderBy: {field: UPDATED_AT, direction: DESC}) {
    pageInfo {hasNextPage endCursor} nodes {number updatedAt mergedAt body author {login} mergeCommit {oid} commits(last: 1) {nodes {commit {oid
      statusCheckRollup {contexts(first: 100) {nodes {
        ... on CheckRun {name conclusion completedAt checkSuite {workflowRun {databaseId}}}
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
    """A file as it was written the last time."""
    try:
        return git("show", f"refs/remotes/origin/{BRANCH}:{name}")
    except Stop:
        return ""


def stamp(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def seconds(text):
    return int(datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp())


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
                brought.append({"written": int(written), "loop": name in loop, "agents": who - {None}})
        yield {"commit": step, "landed": landed, "merge": len(commits[step][0]) > 1, "changes": brought}


def passed(request, required):
    """The checks that prove a request, or nothing. They ran on its last commit and had passed
    when it was merged. Those that the project requires decide. Where there is none of them,
    every workflow of the project does that ran."""
    rollup = request["commits"]["nodes"][0]["commit"]["statusCheckRollup"]
    checks = [(one.get("name") or one.get("context"), one.get("conclusion") or one.get("state"),
               one.get("completedAt") or one.get("createdAt"), (one.get("checkSuite") or {}).get("workflowRun"))
              for one in (rollup["contexts"]["nodes"] if rollup else [])]
    count = [one for one in checks if one[0] in required] or [one for one in checks if one[3]]
    fine = all(state in ("SUCCESS", "NEUTRAL", "SKIPPED") and at and at <= request["mergedAt"] for _, state, at, _ in count)
    return sorted({name for name, state, _, _ in count if state == "SUCCESS"}) if fine else []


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
            name = agent and agents.told(agents.worker(agent), 0)["name"]
            one["agents"] = sorted({*one["agents"], name} - {""})
    return sorted(people.values(), key=lambda one: (-one["changes"], one["login"]))


def curve(start, now, *counted):
    """How many there were at the end of each hour, day or week, whichever gives a readable number of them."""
    step, width = next((row for row in (("hour", HOUR), ("day", DAY)) if now - start <= 200 * row[1]), ("week", 7 * DAY))
    first = start - (start - MONDAY) % width
    ends = [first, *range(first + width, now, width), now]
    return {"step": step, "rows": [[stamp(end), *(None if times is None else bisect_right(times, end) for times in counted)]
                                   for end in ends]}


PACE_SECONDS = 15 * 60


def pace(landed, verified):
    """Sparse UTC quarter-hours, counted from the same landing times as history."""
    every = Counter(at // PACE_SECONDS * PACE_SECONDS for at in landed)
    sound = Counter(at // PACE_SECONDS * PACE_SECONDS for at in verified)
    return {"bucket_seconds": PACE_SECONDS,
            "rows": [[at, every[at], sound[at]] for at in sorted(every)]}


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


def count(repo, options, agents, now):
    if git("rev-parse", "--is-shallow-repository") == "true":
        raise Stop("this clone has only the newest commits. Run git fetch --unshallow first")
    (about,) = github(f"repos/{repo}")
    branch, stars = about["default_branch"], about["stargazers_count"]
    line = list(steps(f"refs/remotes/origin/{branch}", agents))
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
    given = None
    if stars <= MANY_STARS:
        given = github(f"repos/{repo}/stargazers?per_page=100", "-H", "Accept: application/vnd.github.star+json")
        given = sorted(seconds(star["starred_at"]) for star in given)
    waited = [change["landed"] - change["written"] for change in changes if change["merge"]]
    makers = Counter(name for change in changes for name in change["agents"])
    people, others = [], 0
    for one in github(f"repos/{repo}/contributors?anon=1&per_page=100"):
        login, mail = one.get("login"), one.get("email")
        if one["type"] != "Bot" and mail != LOOP and not agents.signed(login or f"<{mail}>"):
            others += not login
            people += [login] if login else []
    numbers = {
        "version": 1, "repository": repo, "branch": branch, "commit": line[-1]["commit"], "read_at": stamp(now),
        "started_at": stamp(landed[0]), "days": (now - landed[0]) // DAY,
        "changes": len(changes), "verified": len(sound), "verified_since": stamp(sound[0]) if sound else None,
        "written_by_loop": sum(change["loop"] for change in changes),
        "last_7_days": {"changes": len(landed) - bisect_right(landed, now - 7 * DAY), "verified": len(sound) - bisect_right(sound, now - 7 * DAY)},
        "merges": sum(step["merge"] for step in line), "verified_merges": sum(step["commit"] in rows for step in line),
        "required_checks": sorted(required), "minutes_to_land": round(median(waited) / 60) if waited else None,
        "releases": sum(not one["draft"] for one in github(f"repos/{repo}/releases?per_page=100")), "stars": stars,
        "agents": [agents.told(*row) for row in makers.most_common()],
        "people": people, "people_without_account": others, "lent": lenders(rows, line, agents),
        "history": curve(landed[0], now, landed, sound, given),
        "pace": pace(landed, sound),
    }
    if options.topic:
        (found,) = github(f"search/repositories?q=topic:{options.topic}&per_page=1")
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


def publish(files, now):
    """One commit on top of the branch. The files of the clone stay as they are."""
    tree = "".join(f"100644 blob {git('hash-object', '-w', '--stdin', text=text)}\t{name}\n" for name, text in sorted(files.items()))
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
    options = parser.parse_args()
    try:
        where = re.search(r"github\.com[:/]([^/]+/[^/]+?)(?:\.git)?/?$", git("config", "--default", "", "--get", "remote.origin.url"))
        if not where:
            raise Stop("this is no clone of a project on GitHub. Run it in one, with origin as its address there")
        table = json.loads(options.agents or Path(__file__).with_name("agents.json").read_text(encoding="utf-8"))
        now = int(time.time())
        numbers, rows = count(where[1], options, Agents(table), now)
        if options.publish:
            publish({NUMBERS: json.dumps(numbers, indent=1) + "\n", PROVEN: rows, "numbers.svg": picture(numbers),
                     "numbers-dark.svg": picture(numbers, True)}, now)
            numbers["published"] = f"https://github.com/{where[1]}/tree/{BRANCH}"
        print(json.dumps(numbers))
    except Stop as stop:
        print(json.dumps({"error": str(stop)}))
        sys.exit(1)


if __name__ == "__main__":
    main()
