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
VERSION_COMMIT = re.compile(r"Spool v\d+\.\d+\.\d+(?: on the website| in Homebrew)?")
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


def version(root, text=None):
    text = (root / "Cargo.toml").read_text(encoding="utf-8") if text is None else text
    found = re.search(r'^version = "(\d+\.\d+\.\d+)"$', text, re.M)
    require(found, "Cargo.toml must state a version in the form X.Y.Z. "
            "Set the package version to three numbers, such as 1.2.3, then run this again.")
    return found[1]


def bump(root, new):
    """Write one version everywhere it is stated, and nowhere else."""
    first = (root / "Cargo.toml").read_text(encoding="utf-8")
    old = version(root, first)
    saved = []
    try:
        for name in VERSIONED:
            path = root / name
            text = first if name == "Cargo.toml" else path.read_text(encoding="utf-8")
            saved.append((path, text))
            if name.endswith("lock"):
                text = re.sub(rf'(name = "(?:ashlr-spool|spool-desktop)"\nversion = ")[0-9.]+"', rf'\g<1>{new}"', text)
            elif name.endswith("Cargo.toml"):
                text = re.sub(rf'^version = "{re.escape(old)}"$', f'version = "{new}"', text, count=1, flags=re.M)
            elif name.endswith(".md"):
                text = re.sub(rf"\bv{re.escape(old)}(?![0-9]|\.[0-9])", f"v{new}", text)
            else:
                # Its own version comes first, and in the lock file twice.
                text = text.replace(f'"version": "{old}"', f'"version": "{new}"', 2 if "lock" in name else 1)
            if text != saved[-1][1]:
                path.write_text(text, encoding="utf-8")
        check_versions("v" + new, root)
    except BaseException:
        # write_text clears the file on open. Put back what was there, also after Ctrl-C.
        for path, text in saved:
            path.write_text(text, encoding="utf-8")
        raise


def successor(old):
    major, minor, patch = old.split(".")
    return f"{major}.{minor}.{int(patch) + 1}"


def releases():
    """The newest releases, down to a page with a public one. Nothing older matters to a run."""
    page, found = 1, []
    while True:
        rows = api(f"/releases?per_page=10&page={page}")
        found += rows
        if len(rows) < 10 or any(not r["draft"] and not r["prerelease"] for r in rows):
            return found
        page += 1


def drafted(tag):
    return next((r for r in releases() if r["tag_name"] == tag), None)


def tagged(tag):
    """The commit a tag on GitHub names, or None."""
    rows = run("git", "ls-remote", "origin", f"refs/tags/{tag}", f"refs/tags/{tag}^{{}}").splitlines()
    return rows[-1].split()[0] if rows else None


def remote_tags(prefix):
    """Tag names on GitHub that start with this prefix."""
    rows = run("git", "ls-remote", "origin", f"refs/tags/{prefix}*").splitlines()
    return {row.split("\t", 1)[1].removeprefix("refs/tags/").removesuffix("^{}")
            for row in rows if "\trefs/tags/" in row}


def wait(what, look, minutes):
    """Look until there is an answer. Only a run that ended well is one."""
    say(f"Waiting for {what}")
    end = time.monotonic() + minutes * 60
    failed = 0
    last = None
    while time.monotonic() < end:
        try:
            row, failed = look(), 0
        except (OSError, ValueError, ReleaseError, subprocess.SubprocessError) as error:
            # One lost answer does not end a long wait. Many in a row do.
            row, failed = None, failed + 1
            if failed == 15:
                raise ReleaseError(f"Could not check GitHub for {what} after {failed} tries. {error}\n"
                                   "Check that gh can reach GitHub and is signed in, then run this again.") from error
        if row:
            last = row
        if row and row["status"] == "completed":
            require(row["conclusion"] == "success",
                    f"{what} ended with {row['conclusion']}: {row['html_url']}. "
                    "Open the link, repair the cause, then run this again.")
            return row
        time.sleep(20)
    if last and last.get("html_url"):
        raise ReleaseError(f"{what} took more than {minutes} minutes: {last['html_url']}. "
                           "Open the link, repair the cause, then run this again.")
    raise ReleaseError(f"{what} took more than {minutes} minutes. "
                       "Check that GitHub started the workflow, then run this again.")


def newest_build(tag, sha=None, legacy=False):
    exact = f"&head_sha={sha}" if sha else ""
    titles = {f"Build {tag}"} | ({"Draft release"} if legacy else set())
    page, seen = 1, 0
    while True:
        rows = api(f"/actions/workflows/release.yml/runs?branch=main&event=workflow_dispatch{exact}"
                   f"&per_page=10&page={page}")
        batch = rows["workflow_runs"]
        seen += len(batch)
        found = next((r for r in batch
                      if r["display_title"] in titles and re.fullmatch("[a-f0-9]{40}", r["head_sha"])
                      and (not sha or r["head_sha"] == sha)), None)
        if found:
            return found
        if len(batch) < 10 or seen >= rows.get("total_count", seen):
            return None
        page += 1


def red():
    """The last checks of main, if they failed. A run that was stopped says nothing."""
    page, size = 1, 5
    while True:
        rows = api("/actions/workflows/ci.yml/runs?branch=main&event=push&status=completed"
                   f"&per_page={size}&page={page}")["workflow_runs"]
        last = next((r for r in rows if r["conclusion"] != "cancelled"), None)
        if last or len(rows) < size:
            return last["html_url"] if last and last["conclusion"] != "success" else None
        if size == 5:
            # Begin again with full pages so no run falls between page sizes.
            page, size = 1, 100
        else:
            page += 1


def newest_main():
    """Fetch main and go to its newest commit."""
    run("git", "fetch", "--quiet", "--tags", "--force", "origin", "main", timeout=300)
    try:
        run("git", "merge", "--quiet", "--ff-only", "origin/main")
    except (ReleaseError, subprocess.SubprocessError) as error:
        raise ReleaseError(f"Git could not fast-forward this checkout to the newest main. {error}\n"
                           "Rebase your own commits onto it and push them, "
                           "or move them aside, then run this again.") from error
    head = run("git", "rev-parse", "origin/main")
    require(run("git", "rev-parse", "HEAD") == head,
            "This checkout has commits that are not on origin/main. "
            "Push them to main or move them aside, then run this again.")
    return head


def commit(message, files, change):
    """Change these files on main, or leave everything as it was."""
    head = run("git", "rev-parse", "HEAD")
    saved = {}
    for name in files:
        try:
            saved[name] = (ROOT / name).read_bytes()
        except FileNotFoundError:
            saved[name] = None
    # Missing working files may already have staged changes, including deletions.
    index = run("git", "write-tree") if None in saved.values() else head
    created = []
    try:
        change()
        created = [name for name, data in saved.items() if data is None and (ROOT / name).is_file()]
        if created:
            run("git", "add", "--", *created)
        # New files have to be staged. Naming the files commits nothing else.
        run("git", "commit", "--quiet", "-m", message, "--", *files)
    except BaseException:
        # Also after Ctrl-C. Changes left here would block the next run.
        if created:
            run("git", "reset", "--quiet", index, "--", *created)
        for name, data in saved.items():
            path = ROOT / name
            if data is None:
                path.unlink(missing_ok=True)
            else:
                path.write_bytes(data)
        raise
    try:
        run("git", "push", "--quiet", "origin", "HEAD:main", timeout=300)
    except BaseException:
        # Main may have moved on. A commit left here would block the next run.
        run("git", "reset", "--quiet", "--keep", head)
        raise
    return run("git", "rev-parse", "HEAD")


def put(title, name, text, current=None):
    """Commit this text to a file on main, unless it is there already."""
    path = ROOT / name
    if current is None and path.is_file():
        current = path.read_text(encoding="utf-8")
    if current == text:
        return None
    return commit(title, [name], lambda: path.write_text(text, encoding="utf-8"))


def withdraw(tag):
    """A public release is never changed, so a bad one makes way for the next."""
    return f"Run `gh release edit {tag} --prerelease`, then run this again."


def checksums(tag):
    """SHA-256 of every file of a public release, from its SHA256SUMS."""
    require(re.fullmatch(r"v\d+\.\d+\.\d+", tag), f"Unexpected release tag: {tag}.")
    text = run("gh", "release", "download", tag, "--repo", REPO, "--pattern", "SHA256SUMS",
               "--output", "-", timeout=120)
    found = {}
    for line in text.splitlines():
        digest, _, name = line.partition("  ")
        require(re.fullmatch(r"[0-9a-f]{64}", digest) and name, f"{tag} has an unreadable SHA256SUMS. {withdraw(tag)}")
        require(name not in found, f"{tag} lists {name} twice in SHA256SUMS. {withdraw(tag)}")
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
            require(name in sums, f"{tag} has no checksum for {name}. {withdraw(tag)}")
            digest = sums[name]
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
    current = path.read_text(encoding="utf-8") if path.is_file() else None
    if current is not None and f"https://github.com/{REPO}/releases/download/{tag}/" in current:
        return None
    return put(f"Spool {tag} in Homebrew", FORMULA, formula_text(tag, checksums(tag)), current=current)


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
        "apps": {target: {"url": f"https://github.com/{REPO}/releases/download/{release['tag_name']}/{app['name']}",
                          "size": app["size"]} for target, app in apps.items()},
    }, indent=2) + "\n"
    return put(f"Spool {release['tag_name']} on the website", SITE, text)


def outside(before, head):
    """What people who cannot write here sent, and what landed of it since that version. The newest is first.
    Without an answer from GitHub nothing goes out, because nobody could say whether something has to wait."""
    if not before:
        return []
    require(re.fullmatch(r"[a-f0-9]{7,40}|v\d+\.\d+\.\d+", before), f"Unexpected revision: {before}.")
    require(re.fullmatch(r"[a-f0-9]{7,40}|v\d+\.\d+\.\d+", head), f"Unexpected revision: {head}.")
    inside = set(run("git", "log", "--format=%H", f"{before}..{head}").split())
    if not inside:
        return []
    began = datetime.fromisoformat(run("git", "log", "-1", "--format=%cI", before))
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
    if datetime.now(timezone.utc) < free:
        return (f"#{rows[0]['number']} came from outside and landed less than {OUTSIDE} hours ago, "
                f"so {tag} waits until {free:%H:%M} UTC.")


def merged(since):
    """What came to main since then, with commits named Spool listed individually."""
    require(re.fullmatch(r"[a-f0-9]{7,40}|v\d+\.\d+\.\d+", since), f"Unexpected revision: {since}.")
    fields = run("git", "log", "-z", "--format=%H%x00%P%x00%an%x00%s%x00%b%x00%cI", f"{since}..HEAD").split("\0")
    commits = list(zip(*[iter(fields)] * 6))
    if not commits:
        return [], []
    told = {}
    if any(row[2] != "Spool" and not VERSION_COMMIT.fullmatch(row[3]) for row in commits):
        # Nothing in this range was merged before its oldest commit was made.
        day = min(map(datetime.fromisoformat, {row[5] for row in commits})).astimezone(timezone.utc).date()
        try:
            rows = json.loads(run("gh", "pr", "list", "--repo", REPO, "--state", "merged", "--limit", "500",
                                  "--search", f"merged:>={day}", "--json", "mergeCommit,title,body,isCrossRepository"))
            told = {row["mergeCommit"]["oid"]: row for row in rows if row["mergeCommit"] and not row["isCrossRepository"]}
        except (OSError, ReleaseError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
            pass  # The commits say most of it too.
    # Who cannot write here could still change this text after the merge. Their commits stay as they were.

    def plain(text):
        return " ".join(re.sub(r"[\x00-\x08\x0e-\x1f\x7f-\x9f]", "", text).split())

    def change(sha, title, text, most):
        # What follows is for those who check a change, or a tool put it there.
        text = re.split(r"<!--|\U0001f916|^(?:Reviewed by |Spool-Job: |(?i:Co-authored-by): )", text, maxsplit=1, flags=re.M)[0]
        return {"commit": sha[:8], "title": plain(title), "text": plain(text)[:most]}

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
        if " " not in row[1] and not VERSION_COMMIT.fullmatch(row[3]):
            buckets[owner[row[0]]].append(row)
    sent, own = [], []
    for sha in chain:
        inside = buckets[sha]
        others = [row for row in inside if row[2] != "Spool"]
        own += [change(row[0], row[3], row[4], 120) for row in inside if row[2] == "Spool"]
        if sha in told and (others or by_sha[sha][2] != "Spool"):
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
    require(path.resolve() == path.parent.resolve() / path.name,
            "The changelog is not the file in this checkout.")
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
        return re.split(r"[\n\r\v\f\x1c-\x1e\x85\u2028\u2029]", text.readline(), maxsplit=1)[0][2:]


def written(before, changes):
    """An entry by an agent of the factory at work on this computer, or None."""
    def spool(*argv):
        return json.loads(run(os.environ.get("SPOOL_BIN", "spool"), *argv))

    try:
        working = [row["pool"] for row in spool("factories", "--json")["factories"] if row["state"] == "working"]
        if not working:
            return None
        # The one that this checkout is a part of, if there are several.
        pool = max(working, key=lambda path: len(Path(path).parent.parts)
                   if Path(path).parent in (ROOT, *ROOT.parents) else 0)
        # All of it has to fit in one request, with room for what else is in it. The more there is, the less each one says.
        changes = changes[:800]
        most = 1500 if any(change["text"] for change in changes) else 0
        payload = json.dumps(changes, indent=0, ensure_ascii=False)
        while len(payload.encode("utf-8")) > 110_000 and (most or changes):
            if most:
                most //= 2
                changes = [{**change, "text": change["text"][:most]} for change in changes]
            else:
                changes = changes[:len(changes) // 2]
            payload = json.dumps(changes, indent=0, ensure_ascii=False)
        root = ROOT.resolve()
        require((ROOT / CHANGELOG).resolve() == root / CHANGELOG,
                "The changelog is not the file in this checkout.")
        older = entries(ROOT / CHANGELOG, 2)
        pages = {path.stem: heading(path)
                 for path in sorted((ROOT / "docs").glob("*.md"))
                 if path.stem != "README" and path.resolve().is_relative_to(root / "docs")}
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
            first = f"changelog-{Path(room).name}"
            say("An agent writes what is new")
            end = time.monotonic() + PATIENCE * 60
            for job in (first, f"{first}-retry"):
                if time.monotonic() >= end:
                    break
                spool("--pool", pool, "queue", "add", f"{room}/mission.json", "--id", job, "--priority", "255")
                lost = 0
                while time.monotonic() < end:
                    time.sleep(5)
                    try:
                        row = spool("--pool", pool, "queue", "status", job)
                        status = row["status"]
                        require(isinstance(status, str), "The factory returned a malformed job status.")
                        if status == "verified":
                            text = spool("--pool", pool, "queue", "patch", job, "--json")["edits"]["entry.md"]
                    except (OSError, ValueError, KeyError, TypeError, ReleaseError,
                            subprocess.SubprocessError):
                        lost += 1
                        if lost == 15:
                            spool("--pool", pool, "queue", "cancel", job)
                            return None
                        continue
                    lost = 0
                    if status == "verified":
                        require(isinstance(text, str) and text.strip(), "The release note job returned no text.")
                        return text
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
    # Up to there the last entry goes. Some of what came later was released with it.
    added, _, noted = run("git", "log", "-1", "--format=%H%x00%(trailers:key=Changes-Until,valueonly)",
                          "-S", f"## {before} (", "--", CHANGELOG).partition("\0")
    cutoff = noted.strip()
    sent, own = merged(cutoff if re.fullmatch("[a-f0-9]{7,40}", cutoff) else added or before)
    # The Git author name used for grouping does not establish who made a change or how it was verified.
    changes = sent + own
    return (written(before, changes) or changelog.titles(changes, before, tag)).strip()


def source(file, read=Path.read_bytes):
    try:
        return read(ROOT / file)
    except (OSError, UnicodeError) as error:
        detail = getattr(error, "strerror", None) or error
        raise ReleaseError(f"Cannot read {file}: {detail}. Restore it, then run this again.") from error


def read_workers():
    return source(WORKERS, lambda path: path.read_text(encoding="utf-8"))


def unlisted(known=None):
    """What goes out now and later versions would not know, for each list."""
    if known is None:
        known = read_workers()
    sent = {name: hashlib.sha256(source(file)).hexdigest() for name, file in SENT.items()}

    def listed(name):
        found = re.search(rf"const {name}: &\[&str\] = &\[(.*?)\];", known, re.S)
        require(found, f"{WORKERS} has no list {name}.")
        return found[1]

    return {name: digest for name, digest in sent.items()
            if not re.search(rf'^\s*"{digest}"\s*(?:,|(?://[^\n]*\n\s*)?\])', listed(name) + "]", re.M)}


def state(tag, text):
    """Write a version everywhere, its worker, and what is new in it."""
    bump(ROOT, tag[1:])
    known = read_workers()
    missing = unlisted(known)
    if missing:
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
    rest = re.sub(r"^### ", "## ", rest, flags=re.M)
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

{rest}{thanks(sent)}

[Read the docs](https://github.com/{REPO}/tree/{tag}/docs) or [talk to us on Discord](https://discord.gg/rtBcPuDJxG).

---

{release["body"] or ""}"""


def publish(given, every=0, at_once=False):
    dirty = run("git", "status", "--porcelain", "--untracked-files=no")
    require(not dirty, "The checkout has uncommitted changes:\n" + dirty + "\nCommit or undo them first.")
    head = newest_main()
    rows = releases()
    known = {r["tag_name"]: r for r in rows}
    before = next((r["tag_name"] for r in rows if not r["draft"] and not r["prerelease"]), None)
    if before is not None:
        require(re.fullmatch(r"v\d+\.\d+\.\d+", before), f"Unexpected release tag: {before}. "
                "Mark that release as a pre-release on GitHub, then run this again.")
        # The run that published it may have been cut off before this.
        head = website(known[before]) or head
        head = formula(known[before]) or head
        if not run("git", "diff", "--name-only", before, head, "--", ".", f":!{SITE}", f":!{FORMULA}"):
            return say(f"{before} is already released, and nothing changed since.")
        if every:
            out = datetime.strptime(known[before]["published_at"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
            if datetime.now(timezone.utc) < out + timedelta(hours=every):
                return say(f"{before} is less than {every} hours old. What came since waits for the next one.")
    tag = "v" + version(ROOT)
    release = known.get(tag)
    at = tagged(tag)
    begun = None
    if not release or release["draft"]:
        target = at or (release or {}).get("target_commitish")
        if not release or target and re.fullmatch("[a-f0-9]{40}", target):
            begun = newest_build(tag, target, legacy=bool(at))
    ready = release and release["draft"] and (at or begun and begun["conclusion"] == "success")
    active = begun and begun["status"] != "completed"
    pinned = (begun and begun["head_sha"]) or at
    older = (ready or active) and pinned and pinned != head
    if older and active and every:
        return say(f"{tag} is being built. What came since waits for the next one.")
    if older:
        head = pinned
    elif (release and not (ready or active)) or (at and at != head):
        # That version is taken. A tag never moves to other source.
        new = successor(version(ROOT))
        major, minor, _ = new.split(".")
        taken = set(known) | remote_tags(f"v{major}.{minor}.")
        while "v" + new in taken:
            new = successor(new)
        tag, release, at, begun, active = "v" + new, None, None, None, False
    if not ready:
        release = None
    sent = seen = None
    if not (at or release or active):
        if failed := red():
            require(every, f"main is red: {failed}. Open the link, repair the cause, then run this again.")
            return say(f"main is red, so {tag} waits: {failed}")
        # Spool's own loop begins this once a judge has read what it made up to here.
        if seen := os.environ.get("SPOOL_COMMIT"):
            require(re.fullmatch(r"[a-f0-9]{7,40}", seen),
                    f"SPOOL_COMMIT is not a commit hash: {seen!r}. "
                    "Set it to the commit the judge read, or unset it for a manual release, then run this again.")
            if run("git", "log", "--format=%h", "--grep=^Spool-Job: ", f"{seen}..{head}"):
                return say(f"More came in since {seen[:12]} that no judge has read yet, so {tag} waits.")
        if not at_once and (why := held(tag, sent := outside(before, head))):
            return say(why)
    found = entry_for(ROOT / CHANGELOG, tag)
    if not (at or release or active) and not (found and tag == "v" + version(ROOT) and not unlisted()):
        # The source says what is new before its packages are built.
        had = version(ROOT)
        text = "" if found else given or entry(tag, before)
        newest = newest_main()
        # Something from the loop or from outside can land while an agent writes.
        if newest != head:
            # Somebody raised the version meanwhile. The tag chosen before would take that back.
            if version(ROOT) != had:
                return publish(given, every, at_once)
            if seen and run("git", "log", "--format=%h", "--grep=^Spool-Job: ", f"{seen}..{newest}"):
                return say(f"More came in since {seen[:12]} that no judge has read yet, so {tag} waits.")
            if not at_once and (why := held(tag, sent := outside(before, newest))):
                return say(why)
        # The message keeps what each point rests on. What came in while an agent wrote is left to the next entry.
        # GitHub runs no checks for a message with such a mark, and these words can come from anybody.
        said = re.sub(r"\[(skip ci|ci skip|no ci|skip actions|actions skip)\]", r"(\1)", text, flags=re.I)
        head = commit(f"Spool {tag}\n\n{said}\n\nChanges-Until: {head}", (*VERSIONED, WORKERS, CHANGELOG), lambda: state(tag, text))
    say(f"Releasing {tag} from {head[:12]}")
    if not release and not active:
        run("git", "fetch", "--quiet", "origin", "main", timeout=300)
        if run("git", "rev-parse", "origin/main") != head:
            # GitHub builds the newest commit there. Take along what came in.
            return publish(given, every, at_once)
    if not at and run("git", "tag", "--list", tag):
        # An old publisher may have stopped before pushing. Its local ref must not
        # stay for a tag that GitHub does not have, even for a resumed draft.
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
            for left in range(23, -1, -1):
                try:
                    row = begun if last is None else look()  # A running build is known already.
                except (OSError, ValueError, ReleaseError, subprocess.SubprocessError):
                    if not left:
                        raise
                    row = None  # The build has started. One lost answer does not end the search.
                if row:
                    break
                time.sleep(5)
            else:
                raise ReleaseError(f"GitHub does not build {tag} from {head[:12]}. Run this again.")
            # They become a draft only if every check of this commit is green.
            wait("the packages and the checks", lambda: api(f"/actions/runs/{row['id']}"), 90)
            release = drafted(tag)
    if release and not release["draft"]:
        return say(f"{tag} was published by another run.")
    require(release, f"GitHub does not list a draft of {tag} after the build. Run this again.")
    remote = tagged(tag)
    require(not remote or remote == head, f"{tag} does not point to {head}. Run this again.")
    require(remote or release.get("target_commitish") == head,
            f"The draft of {tag} targets {release.get('target_commitish') or 'nothing'} instead of {head}. Delete the draft and run this again.")
    present = {asset["name"] for asset in release["assets"]}
    require(len(present) == len(release["assets"]),
            f"{tag} has duplicate file names. Delete the draft and run this again.")
    require(len(release["assets"]) == ASSETS,
            f"{tag} has {len(release['assets'])} files instead of {ASSETS}. Delete the draft and run this again.")
    require({name for target in PLATFORMS for name in asset_names(tag, target)} <= present,
            f"{tag} is missing a package. Delete the draft and run this again.")
    require("SHA256SUMS" in present,
            f"{tag} is missing SHA256SUMS. Delete the draft and run this again.")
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
