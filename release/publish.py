"""Release what is on main, start to finish: a version, what is new in it, its
checks, the packages of every system and the public page. Nobody has to approve
a step. Run it again at any time. It carries on where it stopped, and does
nothing when everything on main is already released.
"""

import argparse
from datetime import datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "release"))
import changelog  # noqa: E402
from spool_release import PLATFORMS, REPO, ReleaseError, api, app_name, asset_names, check_versions, names, require, run  # noqa: E402

# What the build of each system leaves, the source, the checksums and the provenance.
ASSETS = sum(len(asset_names("v0.0.0", target)) for target in PLATFORMS) + 3
VERSIONED = ("Cargo.toml", "Cargo.lock", "desktop/src-tauri/Cargo.toml", "desktop/src-tauri/Cargo.lock",
             "desktop/src-tauri/tauri.conf.json", "desktop/package.json", "desktop/package-lock.json",
             "docs/releases.md")
CHANGELOG = "CHANGELOG.md"
# The version, date and downloads that the website shows. `site/build.mjs` reads it.
SITE = "site/release.json"
# Homebrew reads this. Checksums exist only after the packages of a release do.
FORMULA = "Formula/spool.rb"
# Command-line files Homebrew installs, in the order the formula names them.
BREW = (
    ("macos", "arm", "aarch64-apple-darwin"),
    ("macos", "intel", "x86_64-apple-darwin"),
    ("linux", "arm", "aarch64-unknown-linux-gnu"),
    ("linux", "intel", "x86_64-unknown-linux-gnu"),
)
# Spool replaces these on another computer only if this file lists them.
SENT = {"PREVIOUS": "adapters/worker.py", "PREVIOUS_FENCES": "adapters/fence.py"}
WORKERS = "src/peer.rs"
# A release waits so many minutes for an agent to write what is new.
PATIENCE = 8
# So many hours a change from outside is on main before it goes to anybody. Whoever looks
# at main meanwhile can still take it back.
OUTSIDE = 6
SYSTEMS = {
    "aarch64-apple-darwin": ("Mac, Apple chip", "Spool.app"),
    "x86_64-apple-darwin": ("Mac, Intel", "Spool.app"),
    "x86_64-pc-windows-msvc": ("Windows, x64", "Setup"),
    "aarch64-pc-windows-msvc": ("Windows, Arm", "Setup"),
    "x86_64-unknown-linux-gnu": ("Debian and Ubuntu, x64", ".deb"),
    "aarch64-unknown-linux-gnu": ("Debian and Ubuntu, Arm", ".deb"),
}


def say(text):
    print(text, flush=True)


def version(root):
    found = re.search(r'^version = "([0-9]+\.[0-9]+\.[0-9]+)"$', (root / "Cargo.toml").read_text(encoding="utf-8"), re.M)
    require(found, "Cargo.toml has no version of the form X.Y.Z.")
    return found[1]


def bump(root, new):
    """Write one version everywhere it is stated, and nowhere else."""
    old = version(root)
    saved = []
    try:
        for name in VERSIONED:
            path = root / name
            text = path.read_text(encoding="utf-8")
            saved.append((path, text))
            if name.endswith("lock"):
                text = re.sub(rf'(name = "(?:ashlr-spool|spool-desktop)"\nversion = ")[0-9.]+"', rf'\g<1>{new}"', text)
            elif name.endswith("Cargo.toml"):
                text = text.replace(f'\nversion = "{old}"', f'\nversion = "{new}"', 1)
            elif name.endswith(".md"):
                text = text.replace(f"v{old}", f"v{new}")
            else:
                # Its own version comes first, and in the lock file twice.
                text = text.replace(f'"version": "{old}"', f'"version": "{new}"', 2 if "lock" in name else 1)
            path.write_text(text, encoding="utf-8")
        check_versions("v" + new, root)
    except BaseException:
        # write_text clears the file on open. Put back what was there.
        for path, text in saved:
            path.write_text(text, encoding="utf-8")
        raise


def successor(old):
    major, minor, patch = old.split(".")
    return f"{major}.{minor}.{int(patch) + 1}"


def releases():
    return api("/releases?per_page=100")


def drafted(tag):
    return next((r for r in releases() if r["tag_name"] == tag), None)


def tagged(tag):
    """The commit a tag on GitHub names, or None."""
    rows = run("git", "ls-remote", "origin", f"refs/tags/{tag}", f"refs/tags/{tag}^{{}}").splitlines()
    return rows[-1].split()[0] if rows else None


def wait(what, look, minutes):
    """Look until there is an answer. Only a run that ended well is one."""
    say(f"Waiting for {what}")
    end = time.monotonic() + minutes * 60
    failed = 0
    while time.monotonic() < end:
        try:
            row, failed = look(), 0
        except (OSError, ValueError, ReleaseError, subprocess.SubprocessError):
            # One lost answer does not end a long wait. Many in a row do.
            row, failed = None, failed + 1
            if failed == 15:
                raise
        if row and row["status"] == "completed":
            require(row["conclusion"] == "success",
                    f"{what} ended with {row['conclusion']}: {row['html_url']}. "
                    "Open the link, repair the cause, then run this again.")
            return row
        time.sleep(20)
    raise ReleaseError(f"{what} took more than {minutes} minutes. Run this again to carry on.")


def newest_build(tag, sha=None, legacy=False):
    require(sha is None or re.fullmatch(r"[a-f0-9]{40}", sha), f"Unexpected commit: {sha}.")
    exact = f"&head_sha={sha}" if sha else ""
    route = f"/actions/workflows/release.yml/runs?branch=main&event=workflow_dispatch{exact}"
    titles = {f"Build {tag}"}
    if legacy:
        titles.add("Draft release")
    # Look back through all 100 only if the newest five did not name this build.
    for count in (5, 100):
        rows = api(f"{route}&per_page={count}")["workflow_runs"]
        found = next((r for r in rows
                      if r["display_title"] in titles and re.fullmatch("[a-f0-9]{40}", r["head_sha"])
                      and (not sha or r["head_sha"] == sha)), None)
        if found or len(rows) < count:
            return found
    return None


def red():
    """The last checks of main, if they failed. A run that was stopped says nothing."""
    route = "/actions/workflows/ci.yml/runs?branch=main&event=push&status=completed"
    # Look back through all 50 only if the newest five were cancelled.
    for count in (5, 50):
        rows = api(f"{route}&per_page={count}")["workflow_runs"]
        last = next((r for r in rows if r["conclusion"] != "cancelled"), None)
        if last or len(rows) < count:
            break
    return last["html_url"] if last and last["conclusion"] != "success" else None


def newest_main(tag=None):
    """Fetch main and go to its newest commit. A public tag is made to match GitHub."""
    refs = () if tag is None else (f"+refs/tags/{tag}:refs/tags/{tag}",)
    run("git", "fetch", "--quiet", "--no-tags", "origin", "main", *refs, timeout=300)
    head = run("git", "rev-parse", "origin/main")
    here = run("git", "rev-parse", "HEAD")
    if here != head:
        require(run("git", "merge-base", "HEAD", "origin/main") == here, "Push your own commits first.")
        run("git", "merge", "--quiet", "--ff-only", "origin/main")
    require(run("git", "rev-parse", "HEAD") == head, "Push your own commits first.")
    return head


def commit(message, files, change):
    """Change these files on main, or leave everything as it was. Without files the commit is empty."""
    head = run("git", "rev-parse", "HEAD")
    saved = {}
    for name in files:
        path = ROOT
        for part in Path(name).parts:
            path = path / part
            require(not path.is_symlink(), f"Cannot write {name} through a symbolic link.")
        saved[name] = path.read_bytes()
    try:
        change()
        # Names the files instead of staging them, so a failure leaves nothing staged.
        run("git", "commit", "--quiet", *(() if files else ("--only", "--allow-empty")), "-m", message, "--", *files)
    except BaseException:
        # Also after Ctrl-C. Changes left here would block the next run.
        for name, data in saved.items():
            (ROOT / name).write_bytes(data)
        raise
    try:
        run("git", "push", "--quiet", "origin", "HEAD:main", timeout=300)
    except BaseException:
        # Main may have moved on. A commit left here would block the next run.
        run("git", "reset", "--quiet", "--keep", head)
        raise
    return run("git", "rev-parse", "HEAD")


def put(title, name, text):
    """Commit this text to a file on main, unless it is there already."""
    path = ROOT / name
    if path.is_file() and path.read_text(encoding="utf-8") == text:
        return None
    return commit(title, [name], lambda: path.write_text(text, encoding="utf-8"))


def checksums(tag):
    """SHA-256 of every file of a public release, from its SHA256SUMS."""
    require(re.fullmatch(r"v\d+\.\d+\.\d+", tag), f"Unexpected release tag: {tag}.")
    text = run("gh", "release", "download", tag, "--repo", REPO, "--pattern", "SHA256SUMS",
               "--output", "-", timeout=120)
    found = {}
    for line in text.splitlines():
        digest, _, name = line.partition("  ")
        require(re.fullmatch(r"[0-9a-f]{64}", digest) and name, f"{tag} has an unreadable SHA256SUMS.")
        require(name not in found, f"{tag} lists {name} twice in SHA256SUMS.")
        found[name] = digest
    return found


def formula_text(tag, sums):
    """The Homebrew formula for this release, with a checksum for each system."""
    require(re.fullmatch(r"v\d+\.\d+\.\d+", tag), f"Unexpected release tag: {tag}.")

    def chunk(system):
        rows = []
        for os_name, cpu, target in BREW:
            if os_name != system:
                continue
            name = names(tag, target)[0]
            digest = sums.get(name)
            require(digest is not None, f"{tag} has no checksum for {name}.")
            require(isinstance(digest, str) and re.fullmatch(r"[0-9a-f]{64}", digest),
                    f"{tag} has an invalid checksum for {name}.")
            url = f"https://github.com/{REPO}/releases/download/{tag}/{name}"
            rows.append(f'    on_{cpu} do\n      url "{url}"\n      sha256 "{digest}"\n    end')
        return f"  on_{system} do\n" + "\n".join(rows) + "\n  end"

    return f"""class Spool < Formula
  desc "Turns the coding agents, models and computers you have into one team"
  homepage "https://github.com/{REPO}"
  license "MIT"

{chunk('macos')}

{chunk('linux')}

  def install
    bin.install Dir["spool-v*"].fetch(0) => "spool"
  end

  test do
    assert_match version.to_s, shell_output("#{{bin}}/spool --version")
  end
end
"""


def formula(release):
    """Point Homebrew at this release. Until then the old formula still installs."""
    tag = release["tag_name"]
    files = {asset["name"] for asset in release["assets"]}
    needed = {names(tag, target)[0] for _, _, target in BREW} | {"SHA256SUMS"}
    if not needed <= files:
        return None  # Somebody made it by hand.
    path = ROOT / FORMULA
    if path.is_file() and f"https://github.com/{REPO}/releases/download/{tag}/" in path.read_text(encoding="utf-8"):
        return None
    text = formula_text(tag, checksums(tag))
    return put(f"Spool {tag} in Homebrew", FORMULA, text)


def website(release):
    """Lead the downloads of the website to this release. Until then the old ones work."""
    files = {asset["name"]: asset for asset in release["assets"]}
    apps = {target: files.get(names(release["tag_name"], target)[1]) for target in PLATFORMS}
    if None in apps.values():
        return None  # Somebody made it by hand.
    # People get the disk image of a Mac app. The zip is for updates.
    apps = {target: files.get(app["name"].replace(".app.zip", ".dmg"), app) for target, app in apps.items()}
    text = json.dumps({
        "version": release["tag_name"][1:],
        "date": release["published_at"][:10],
        # The release workflow looks into the packages and says it in these words.
        "notarized": "Apple notarized its Mac apps" in (release["body"] or "").rsplit("\n\n---\n\n", 1)[-1],
        "apps": {target: {"url": app["browser_download_url"], "size": app["size"]} for target, app in apps.items()},
    }, indent=2) + "\n"
    return put(f"Spool {release['tag_name']} on the website", SITE, text)


def outside(before, head):
    """What people who cannot write here sent, and what landed of it since that version. The newest is first.
    Without an answer from GitHub nothing goes out, because nobody could say whether something has to wait."""
    if not before:
        return []
    for rev in (before, head):
        require(re.fullmatch(r"[a-f0-9]{7,40}|v\d+\.\d+\.\d+", rev), f"Unexpected revision: {rev}.")
    commits = [line.split() for line in
               run("git", "log", "--format=%H %cI", f"{before}..{head}").splitlines()]
    if not commits:
        return []
    inside = {sha for sha, _ in commits}
    began = min(datetime.fromisoformat(when) for _, when in commits)
    found = {}
    for page in range(1, 51):
        rows = api(f"/pulls?state=closed&base=main&sort=updated&direction=desc&per_page=100&page={page}")
        for row in rows:
            # A fork that is gone has no name any more.
            home = (row["head"]["repo"] or {}).get("full_name", "")
            if row["merged_at"] and row["merge_commit_sha"] in inside and home.lower() != REPO.lower():
                found[row["number"]] = row
        if len(rows) < 100 or datetime.fromisoformat(rows[-1]["updated_at"]) < began:
            return sorted(found.values(), key=lambda row: row["merged_at"], reverse=True)
    raise ReleaseError(f"Too much changed on GitHub since {before} to find what came from outside.")


def held(tag, rows):
    """Why no version begins here yet, or None."""
    if not rows:
        return None
    free = datetime.fromisoformat(rows[0]["merged_at"]) + timedelta(hours=OUTSIDE)
    if datetime.now(timezone.utc) >= free:
        return None
    return (f"#{rows[0]['number']} came from outside and landed less than {OUTSIDE} hours ago, "
            f"so {tag} waits until {free:%H:%M} UTC.")


def merged(since):
    """What came to main since then, with commits named Spool listed individually."""
    require(re.fullmatch(r"[a-f0-9]{7,40}|v\d+\.\d+\.\d+", since), f"Unexpected revision: {since}.")
    fields = run("git", "log", "-z", "--format=%H%x00%P%x00%an%x00%s%x00%b%x00%cI", f"{since}..HEAD").split("\0")
    commits = list(zip(*[iter(fields)] * 6))
    if not commits:
        return [], []
    # Nothing in this range was merged before its oldest commit was made.
    day = min(datetime.fromisoformat(row[5]) for row in commits).astimezone(timezone.utc).date()
    try:
        rows = json.loads(run("gh", "pr", "list", "--repo", REPO, "--state", "merged", "--limit", "500",
                              "--search", f"merged:>={day}", "--json", "mergeCommit,title,body,isCrossRepository"))
        told = {row["mergeCommit"]["oid"]: row for row in rows if row["mergeCommit"] and not row["isCrossRepository"]}
    except (ReleaseError, ValueError, KeyError, TypeError):
        told = {}  # The commits say most of it too.
    # Who cannot write here could still change this text after the merge. Their commits stay as they were.

    def change(sha, title, text, most):
        # What follows is for those who check a change, or a tool put it there.
        text = re.split(r"<!--|\U0001f916|^(?:Reviewed by |Spool-Job: |Co-Authored-By: )", text, flags=re.M)[0]
        return {"commit": sha[:8], "title": title, "text": " ".join(text.split())[:most]}

    by_sha = {row[0]: row for row in commits}
    cur, chain = commits[0][0], []
    while cur in by_sha:
        chain.append(cur)
        cur = (by_sha[cur][1].split() or [None])[0]
    owner = {}
    for sha in reversed(chain):
        stack = [sha]
        while stack:
            node = stack.pop()
            if node in owner or node not in by_sha:
                continue
            owner[node] = sha
            stack.extend(by_sha[node][1].split())
    buckets = {sha: [] for sha in chain}
    for row in commits:
        if " " not in row[1] and not re.fullmatch(
                r"Spool v\d+\.\d+\.\d+(?: on the website| in Homebrew)?", row[3]):
            buckets[owner[row[0]]].append(row)
    sent, own = [], []
    for sha in chain:
        inside = buckets[sha]
        others = [row for row in inside if row[2] != "Spool"]
        own += [change(row[0], row[3], row[4], 120) for row in inside if row[2] == "Spool"]
        if others and sha in told:
            # Its commits are the way there. Its own words say what came of it.
            others = [(sha, "", "", told[sha]["title"], told[sha]["body"] or "")]
        sent += [change(row[0], row[3], row[4], 1500) for row in others]
    return sent, own


def entries(path, count):
    """The newest entries of the changelog, without the rest of it."""
    parts, seen = ["\n"], 0
    with path.open(encoding="utf-8") as text:
        while line := text.readline():
            if line.startswith("## v"):
                if seen == count:
                    parts[-1] = parts[-1][:-1]
                    break
                seen += 1
            if seen:
                parts.append(line)
    return "".join(parts) if seen else ""


def entry_for(path, tag):
    """One entry of the changelog, without reading what follows it."""
    parts = []
    prefix = f"## {tag} "
    match = re.fullmatch(r"v(\d+)\.(\d+)\.(\d+)", tag)
    wanted = tuple(map(int, match.groups())) if match else None
    with path.open(encoding="utf-8") as text:
        while line := text.readline():
            if line.startswith(prefix) or line.rstrip() == f"## {tag}":
                parts.append(line)
            elif parts:
                if line.startswith("## "):
                    break
                parts.append(line)
            elif wanted and (seen := re.match(r"## v(\d+)\.(\d+)\.(\d+)(?:\s|$)", line)):
                if tuple(map(int, seen.groups())) < wanted:
                    break
    return changelog.find("".join(parts), tag) if parts else None


def heading(path):
    """The title of a docs page, without the rest of it."""
    with path.open(encoding="utf-8") as text:
        return (text.readline().splitlines() or [""])[0][2:]


def written(before, changes):
    """An entry by an agent of the factory at work on this computer, or None."""
    def spool(*argv):
        return json.loads(run(os.environ.get("SPOOL_BIN", "spool"), *argv))

    try:
        working = [row["pool"] for row in spool("factories", "--json")["factories"] if row["state"] == "working"]
        if not working:
            return None
        # The one that this checkout is a part of, if there are several.
        pool = max(working, key=lambda path: (Path(path).parent in (ROOT, *ROOT.parents), len(Path(path).parent.parts)))
        # All of it has to fit in one request, with room for what else is in it. The more there is, the less each one says.
        changes, most = changes[:800], 1500
        while len((payload := json.dumps(changes, indent=0, ensure_ascii=False)).encode("utf-8")) > 110_000:
            if most and any(change["text"] for change in changes):
                most //= 2
                changes = [{**change, "text": change["text"][:most]} for change in changes]
            elif len(changes) > 1:
                changes = changes[:len(changes) // 2]
            elif changes:
                title = changes[0]["title"]
                changes = [{**changes[0], "title": title[:len(title) // 2]}] if title else []
        older = entries(ROOT / CHANGELOG, 2)
        docs = ROOT / "docs"
        pages = {} if docs.is_symlink() else {
            path.stem: heading(path) for path in sorted(docs.glob("*.md"))
            if path.stem != "README" and not path.is_symlink() and path.is_file()
        }
        files = dict(zip(changelog.FILES, ("", payload,
                                           older, json.dumps(pages, indent=0))))
        check = str(ROOT / "release/changelog.py")
        mission = {"version": 1, "family": "changelog", "root": ".", "goal": changelog.goal(before),
                   "files": list(files), "writable": ["entry.md"], "verify": [sys.executable, "-I", "-S", check],
                   "verify_files": [check], "verify_hints": changelog.RULES,
                   "timeout_ms": 240_000, "budget": 6, "attempts": 3}
        with tempfile.TemporaryDirectory() as room:
            for name, text in {**files, "mission.json": json.dumps(mission)}.items():
                Path(room, name).write_text(text, encoding="utf-8")
            first = f"changelog-{int(time.time())}"
            say("An agent writes what is new")
            end = time.monotonic() + PATIENCE * 60
            for job in (first, f"{first}-retry"):
                if time.monotonic() >= end:
                    break
                spool("--pool", pool, "queue", "add", f"{room}/mission.json", "--id", job, "--priority", "255")
                while time.monotonic() < end:
                    time.sleep(5)
                    row = spool("--pool", pool, "queue", "status", job)
                    status = row["status"]
                    if status == "verified":
                        return spool("--pool", pool, "queue", "patch", job, "--json")["edits"]["entry.md"]
                    if status == "unanswered":
                        break
                    if status not in ("queued", "running", "paused") and not (
                            status == "held" and row.get("reason") == "lost_calls"):
                        return None
                else:
                    spool("--pool", pool, "queue", "cancel", job)
                    break
    except (OSError, ValueError, KeyError, TypeError, ReleaseError, subprocess.SubprocessError):
        pass  # A release goes out without it.
    return None


def entry(tag, before):
    """What is new in a version, for the changelog."""
    if not before:
        return "The first release."
    require(re.fullmatch(r"v\d+\.\d+\.\d+", before), f"Unexpected release tag: {before}.")

    def added_in(revisions=()):
        return run("git", "log", "-1", "--format=%H%x00%(trailers:key=Changes-Until,valueonly)",
                   "-S", f"## {before} (", *revisions, "--", CHANGELOG)

    # Up to there the last entry goes. Some of what came later was released with it.
    try:
        found = added_in((f"{before}^..HEAD",))
    except (ReleaseError, subprocess.CalledProcessError):
        found = ""
    if not found:
        found = added_in()
    added, _, noted = found.partition("\0")
    cutoff = noted.strip()
    sent, own = merged(cutoff if re.fullmatch("[a-f0-9]{7,40}", cutoff) else added or before)
    # The Git author name used for grouping does not establish who made a change or how it was verified.
    return (written(before, sent + own) or changelog.titles(sent + own, before, tag)).strip()


def unlisted(known=None):
    """What goes out now and later versions would not know, for each list."""
    if known is None:
        known = (ROOT / WORKERS).read_text(encoding="utf-8")
    sent = {name: hashlib.sha256((ROOT / file).read_bytes()).hexdigest() for name, file in SENT.items()}

    def listed(name):
        found = re.search(rf"const {name}: &\[&str\] = &\[(.*?)\];", known, re.S)
        require(found and found[1].startswith("\n"), f"{WORKERS} has no list {name}.")
        return found[1]

    return {name: digest for name, digest in sent.items() if digest not in listed(name)}


def state(tag, text):
    """Write a version everywhere, its worker, and what is new in it."""
    bump(ROOT, tag[1:])
    known = (ROOT / WORKERS).read_text(encoding="utf-8")
    if missing := unlisted(known):
        for name, digest in missing.items():
            first = f"const {name}: &[&str] = &[\n"
            require(first in known, f"{WORKERS} has no list {name}.")
            known = known.replace(first, f'{first}    "{digest}", // {tag}\n')
        (ROOT / WORKERS).write_text(known, encoding="utf-8")
    if text:
        path = ROOT / CHANGELOG
        old, date = path.read_text(encoding="utf-8"), datetime.now(timezone.utc).date()
        require(not changelog.find(old, tag), f"Another run wrote about {tag}. Run this again.")
        path.write_text(changelog.add(old, tag, date, changelog.finished(text, tag)), encoding="utf-8")


def thanks(rows):
    """Who sent something from outside, for the page of a release. Their own titles are not in it: they can
    still change them, and nobody would read that again."""
    if not rows:
        return ""
    def one(row):
        login = (row["user"] or {}).get("login", "")
        who = f" by [{login}](https://github.com/{login})" if re.fullmatch("[A-Za-z0-9-]+", login) else ""
        return f"- [#{row['number']}](https://github.com/{REPO}/pull/{row['number']}){who}"
    return "\n\n## Sent from outside\n\n" + "\n".join(map(one, rows))


def notes(tag, before, release, sent=()):
    """The page of a release: where to get it, and what the changelog says about it."""
    text = entry_for(ROOT / CHANGELOG, tag)
    # Without an entry somebody tagged it by hand.
    fallback = f"[What changed]({changelog.SOURCE}/compare/{before}...{tag})" if before else "The first release."
    first, _, rest = (text or fallback).partition("\n\n")
    files = f"https://github.com/{REPO}/releases/download/{tag}"
    rows = "\n".join(f"| {system} | [{app}]({files}/{app_name(tag, target)}) | [spool]({files}/{names(tag, target)[0]}) |"
                     for target, (system, app) in SYSTEMS.items())
    docs = f"https://github.com/{REPO}/blob/{tag}/docs"
    return f"""Spool turns the coding agents, models and computers you already have into one team. {first}

## Get it

| System | App | Command line |
| --- | --- | --- |
{rows}

For the command line alone, one line is enough, also to update:

```sh
curl -fsSL https://spoolsf.com/install.sh | sh
```

On Windows it is `irm https://spoolsf.com/install.ps1 | iex`.

To update the app, put the new one in the place of the old one, or [let Spool do it]({docs}/releases.md#keep-spool-up-to-date). Your pool, limits and jobs stay. Your system may ask before it opens the app: [what to do then]({docs}/releases.md#open-the-app-for-the-first-time).

{re.sub(r"^### ", "## ", rest, flags=re.M)}{thanks(sent)}

[Read the docs](https://github.com/{REPO}/tree/{tag}/docs) or [talk to us on Discord](https://discord.gg/rtBcPuDJxG).

---

{release["body"] or ""}"""


def publish(given, every=0, at_once=False):
    require(not run("git", "status", "--porcelain", "--untracked-files=no"), "Commit or undo your changes first.")
    rows = releases()
    known = {r["tag_name"]: r for r in rows}
    before = next((r["tag_name"] for r in rows if not r["draft"] and not r["prerelease"]), None)
    require(before is None or re.fullmatch(r"v\d+\.\d+\.\d+", before), f"Unexpected release tag: {before}.")
    head = newest_main(before)
    if before:
        # The run that published it may have been cut off before this.
        head = website(known[before]) or head
        head = formula(known[before]) or head
        if not run("git", "diff", "--name-only", before, head, "--", ".", f":!{SITE}", f":!{FORMULA}"):
            return say(f"{before} is already released, and nothing changed since.")
        if every and datetime.now(timezone.utc) < datetime.fromisoformat(known[before]["published_at"]) + timedelta(hours=every):
            return say(f"{before} is less than {every} hours old. What came since waits for the next one.")
    base = version(ROOT)
    if before and tuple(map(int, base.split("."))) <= tuple(map(int, before[1:].split("."))):
        base = successor(before[1:])
    tag = "v" + base
    release = known.get(tag)
    at = tagged(tag)
    begun = None
    if not release or release["draft"]:
        target = at or (release or {}).get("target_commitish")
        if not release or target and re.fullmatch("[a-f0-9]{40}", target):
            begun = newest_build(tag, target, legacy=bool(at))
    ready = release and release["draft"] and (begun["conclusion"] == "success" if begun else at)
    active = begun and begun["status"] != "completed"
    pinned = (begun and begun["head_sha"]) or at
    older = (ready or active) and pinned and pinned != head
    if older and active and every:
        return say(f"{tag} is being built. What came since waits for the next one.")
    if older:
        head = pinned
    elif (release and not (ready or active)) or (at and at != head):
        # That version is taken. A tag never moves to other source.
        new = successor(base)
        taken = set(known)
        while "v" + new in taken or tagged("v" + new):
            if "v" + new not in taken:
                # Other tags may be missing from the list of releases too.
                pattern = f"refs/tags/v{new.rsplit('.', 1)[0]}.*"
                refs = run("git", "ls-remote", "origin", pattern)
                taken.update(line.split()[1].removeprefix("refs/tags/") for line in refs.splitlines())
            new = successor(new)
        tag, release, at, begun, active = "v" + new, None, None, None, False
    if not ready:
        release = None
    starting = not (at or release or active)
    if starting and (failed := red()):
        require(every, f"main is red: {failed}. Open the link, repair the cause, then run this again.")
        return say(f"main is red, so {tag} waits: {failed}")
    # Spool's own loop begins this once a judge has read what it made up to here.
    seen, sent = os.environ.get("SPOOL_COMMIT"), None

    def waiting(at_head):
        nonlocal sent
        if seen:
            require(re.fullmatch(r"[a-f0-9]{7,40}", seen), "SPOOL_COMMIT is not a commit hash.")
            if run("git", "log", "--format=%h", "--max-count=1", "--grep=^Spool-Job: ", f"{seen}..{at_head}"):
                return f"More came in since {seen[:12]} that no judge has read yet, so {tag} waits."
        return None if at_once else held(tag, sent := outside(before, at_head))

    if starting and (why := waiting(head)):
        return say(why)
    found = entry_for(ROOT / CHANGELOG, tag) if starting else None
    if starting and not (found and tag == "v" + version(ROOT) and not unlisted()):
        # The source says what is new before its packages are built.
        text = "" if found else given or entry(tag, before)
        newest = newest_main()
        # Something from outside or an unread loop change can land while an agent writes.
        if newest != head and (why := waiting(newest)):
            return say(why)
        # The message keeps what each point rests on. What came in while an agent wrote is left to the next entry.
        head = commit(f"Spool {tag}\n\n{text}\n\nChanges-Until: {head}", (*VERSIONED, WORKERS, CHANGELOG), lambda: state(tag, text))
    if not release and not active:
        run("git", "fetch", "--quiet", "--no-tags", "origin", "main", timeout=300)
        if run("git", "rev-parse", "origin/main") != head:
            # GitHub builds the newest commit there. Take along what came in.
            return publish(given, every, at_once)
        if not at and not run("git", "log", "-1", "--format=%s", head).startswith("Spool v"):
            # The name keeps the checks of this commit apart, as .github/workflows/ci.yml says.
            # Those of any other one end once two more commits are on main, and the release with them.
            head = commit(f"Spool {tag}\n\nBuilt from here. Nothing else changed.", (), lambda: None)
    say(f"Releasing {tag} from {head[:12]}")
    if not at and run("git", "tag", "--list", tag):
        # An old publisher may have stopped before pushing. Its local ref would
        # prevent the next fetch from receiving the public tag, even for a resumed draft.
        require(not tagged(tag), f"Another run put {tag} on GitHub. Run this again.")
        run("git", "tag", "-d", tag)
    if not release:
        begun = newest_build(tag, head, legacy=bool(at))
        last = None
        if begun and begun["conclusion"] == "success":
            release = drafted(tag)
        if not release and (not begun or begun["status"] == "completed"):
            last = begun["id"] if begun else 0
            run("gh", "workflow", "run", "release.yml", "--repo", REPO, "--ref", "main",
                "-f", f"version={tag}", "-f", f"commit={head}")

        def look():
            # A build started here has another id than the last one.
            row = newest_build(tag, head, legacy=bool(at))
            return row if row and row["id"] != last else None
        if not release:
            for _ in range(24):
                if look():
                    break
                time.sleep(5)
            else:
                raise ReleaseError(f"GitHub does not build {tag} from {head[:12]}. Run this again.")
            # They become a draft only if every check of this commit is green.
            wait("the packages and the checks", look, 90)
            release = drafted(tag)
    if release and not release["draft"]:
        return say(f"{tag} was published by another run.")
    require(release, f"GitHub lists no draft of {tag} after its build. Run this again to carry on.")
    remote = tagged(tag)
    require(not remote or remote == head, f"{tag} does not point to {head}. Run this again.")
    require(remote or release.get("target_commitish") == head,
            f"The draft of {tag} targets {release.get('target_commitish') or 'nothing'} instead of {head}. Delete the draft and run this again.")
    require(len(release["assets"]) == ASSETS,
            f"{tag} has {len(release['assets'])} files instead of {ASSETS}. Delete the draft and run this again.")
    needed = {name for target in PLATFORMS for name in asset_names(tag, target)} | {"SHA256SUMS"}
    missing = needed - {asset["name"] for asset in release["assets"]}
    require(not missing, f"{tag} is missing {', '.join(sorted(missing))}. Delete the draft and run this again.")
    for asset in release["assets"]:
        require(asset["size"] > 0,
                f"{asset['name']} is empty in {tag}. Delete the draft and run this again.")
    if sent is None:
        sent = outside(before, head)
    subprocess.run(["gh", "release", "edit", tag, "--repo", REPO, "--draft=false", "--latest",
                    "--target", head, "--notes-file", "-"],
                   input=notes(tag, before, release, sent).encode(), cwd=ROOT, check=True, stdout=subprocess.DEVNULL, timeout=120)
    say(f"Published https://github.com/{REPO}/releases/tag/{tag}")
    if older:
        return publish(given, every, at_once)
    # Main moved on while the packages were built.
    newest_main()
    published = drafted(tag)
    require(published, f"GitHub does not list {tag} after publication. Run this again.")
    require(not published["draft"], f"GitHub still lists {tag} as a draft. Run this again once it is public.")
    website(published)
    formula(published)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--notes", metavar="FILE", type=Path, help="What is new, in your own words")
    parser.add_argument("--every", metavar="HOURS", type=int, default=0, help="Do nothing if the last one is younger")
    parser.add_argument("--at-once", action="store_true",
                        help=f"Do not wait {OUTSIDE} hours after a change from outside, because you have read it")
    options = parser.parse_args()
    try:
        given = options.notes and options.notes.read_text(encoding="utf-8").strip()
    except (OSError, ValueError) as error:
        detail = getattr(error, "strerror", None) or error
        sys.exit(f"Release stopped ({type(error).__name__}): cannot read notes file {options.notes}: "
                 f"{detail}. Create or fix the file, or run without --notes.")
    if options.notes and not given:
        sys.exit(f"Release stopped: notes file {options.notes} is empty. "
                 "Write what is new in it or run without --notes.")
    try:
        publish(given, options.every, options.at_once)
    except ReleaseError as error:
        sys.exit(f"Release stopped. {error}")
    except (OSError, ValueError, KeyError, TypeError, IndexError, subprocess.SubprocessError) as error:
        detail = f": {error}" if str(error) else ""
        sys.exit(f"Release stopped ({type(error).__name__}){detail}. Run it again to carry on.")
