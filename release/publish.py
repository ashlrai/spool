"""Release what is on main, start to finish: a version, its checks, the
packages of every system and the public page. Nobody has to approve a step.
Run it again at any time. It carries on where it stopped, and does nothing
when everything on main is already released.
"""

import argparse
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import re
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "release"))
from spool_release import PLATFORMS, REPO, ReleaseError, api, check_versions, names, require, run  # noqa: E402

# Two files per system, the source, the checksums and the provenance.
ASSETS = 2 * len(PLATFORMS) + 3
VERSIONED = ("Cargo.toml", "Cargo.lock", "desktop/src-tauri/Cargo.toml", "desktop/src-tauri/Cargo.lock",
             "desktop/src-tauri/tauri.conf.json", "desktop/package.json", "desktop/package-lock.json",
             "docs/releases.md")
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


def say(text):
    print(text, flush=True)


def version(root):
    found = re.search(r'^version = "([0-9.]+)"$', (root / "Cargo.toml").read_text(encoding="utf-8"), re.M)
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
    except (OSError, ReleaseError):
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
            require(row["conclusion"] == "success", f"{what} ended with {row['conclusion']}: {row['html_url']}")
            return row
        time.sleep(20)
    raise ReleaseError(f"{what} took more than {minutes} minutes.")


def newest(workflow, sha, event):
    rows = api(f"/actions/workflows/{workflow}/runs?branch=main&event={event}&head_sha={sha}&per_page=1")
    return next(iter(rows["workflow_runs"]), None)


def newest_main():
    """Fetch main and go to its newest commit."""
    run("git", "fetch", "--quiet", "--tags", "origin", "main", timeout=300)
    run("git", "merge", "--quiet", "--ff-only", "origin/main")
    head = run("git", "rev-parse", "origin/main")
    require(run("git", "rev-parse", "HEAD") == head, "Push your own commits first.")
    return head


def commit(title, files, change):
    """Change these files on main, or leave everything as it was."""
    head = run("git", "rev-parse", "HEAD")
    saved = {name: (ROOT / name).read_bytes() for name in files}
    try:
        change()
        # Names the files instead of staging them, so a failure leaves nothing staged.
        run("git", "commit", "--quiet", "-m", title, "--", *files)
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


def checksums(tag):
    """SHA-256 of every file of a public release, from its SHA256SUMS."""
    text = run("gh", "release", "download", tag, "--repo", REPO, "--pattern", "SHA256SUMS",
               "--output", "-", timeout=120)
    found = {}
    for line in text.splitlines():
        digest, _, name = line.partition("  ")
        require(re.fullmatch(r"[0-9a-f]{64}", digest) and name, f"{tag} has an unreadable SHA256SUMS.")
        found[name] = digest
    return found


def formula_text(tag, sums):
    """The Homebrew formula for this release, with a checksum for each system."""
    def chunk(system):
        rows = []
        for os_name, cpu, target in BREW:
            if os_name != system:
                continue
            name = names(tag, target)[0]
            require(name in sums, f"{tag} has no checksum for {name}.")
            url = f"https://github.com/{REPO}/releases/download/{tag}/{name}"
            rows.append(
                f"    on_{cpu} do\n"
                f'      url "{url}"\n'
                f'      sha256 "{sums[name]}"\n'
                f"    end"
            )
        return f"  on_{system} do\n" + "\n".join(rows) + "\n  end"

    return (
        "class Spool < Formula\n"
        '  desc "Turns the coding agents, models and computers you have into one team"\n'
        f'  homepage "https://github.com/{REPO}"\n'
        '  license "MIT"\n'
        "\n"
        f"{chunk('macos')}\n"
        "\n"
        f"{chunk('linux')}\n"
        "\n"
        "  def install\n"
        '    bin.install Dir["spool-v*"].fetch(0) => "spool"\n'
        "  end\n"
        "\n"
        "  test do\n"
        '    assert_match version.to_s, shell_output("#{bin}/spool --version")\n'
        "  end\n"
        "end\n"
    )


def formula(release):
    """Point Homebrew at this release. Until then the old formula still installs."""
    tag = release["tag_name"]
    files = {asset["name"] for asset in release["assets"]}
    needed = {names(tag, target)[0] for _, _, target in BREW} | {"SHA256SUMS"}
    if not needed <= files:
        return None  # Somebody made it by hand.
    text = formula_text(tag, checksums(tag))
    path = ROOT / FORMULA
    if path.is_file() and path.read_text(encoding="utf-8") == text:
        return None

    def write():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    return commit(f"Spool {tag} in Homebrew", [FORMULA], write)


def website(release):
    """Lead the downloads of the website to this release. Until then the old ones work."""
    files = {asset["name"]: asset for asset in release["assets"]}
    apps = {target: files.get(names(release["tag_name"], target)[1]) for target in PLATFORMS}
    if None in apps.values():
        return None  # Somebody made it by hand.
    text = json.dumps({
        "version": release["tag_name"][1:],
        "date": release["published_at"][:10],
        # The release workflow looks into the packages and says it in these words.
        "notarized": "Apple notarized its Mac apps" in (release["body"] or ""),
        "apps": {target: {"url": app["browser_download_url"], "size": app["size"]} for target, app in apps.items()},
    }, indent=2) + "\n"
    if (ROOT / SITE).read_text(encoding="utf-8") == text:
        return None
    return commit(f"Spool {release['tag_name']} on the website", [SITE],
                  lambda: (ROOT / SITE).write_text(text, encoding="utf-8"))


def notes(tag, before, given):
    if given:
        words = Path(given).read_text(encoding="utf-8").strip()
    else:
        range_ = f"{before}..{tag}" if before else tag
        titles = run("git", "log", "--no-merges", "--format=%s", range_).splitlines()
        # Anyone may have written a title. As code it mentions nobody and loads nothing. Cut first, so each is closed.
        text = "\n".join(t.replace("`", "'") for t in titles if not t.startswith("Spool v"))[:20000]
        words = "## What changed\n\n" + "\n".join(f"- `{t}`" for t in text.splitlines())
    return words


def publish(given, every=0):
    require(not run("git", "status", "--porcelain", "--untracked-files=no"), "Commit or undo your changes first.")
    head = newest_main()
    rows = releases()
    known = {r["tag_name"]: r for r in rows}
    public = [r["tag_name"] for r in rows if not r["draft"] and not r["prerelease"]]
    before = public[0] if public else None
    if before:
        # The run that published it may have been cut off before this.
        head = website(known[before]) or head
        head = formula(known[before]) or head
    if before and not run("git", "diff", "--name-only", before, head, "--", ".", f":!{SITE}", f":!{FORMULA}"):
        return say(f"{before} is already released, and nothing changed since.")
    if before and every:
        out = datetime.strptime(known[before]["published_at"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
        if datetime.now(timezone.utc) < out + timedelta(hours=every):
            return say(f"{before} is less than {every} hours old. What came since waits for the next one.")
    tag = "v" + version(ROOT)
    release = known.get(tag)
    at = tagged(tag)
    older = None
    if at and at != head and (not release or release["draft"]):
        older = newest("release.yml", at, "workflow_dispatch")
        if older and older["status"] != "completed" and every:
            return say(f"{tag} is being built. What came since waits for the next one.")
        # What was begun goes out first, unless its build failed.
        older = older and older["conclusion"] in (None, "success")
    if older:
        head = at
    elif (release and (not release["draft"] or not at)) or (at and at != head):
        # That version is taken. A tag never moves to other source.
        new = successor(version(ROOT))
        while "v" + new in known or tagged("v" + new):
            new = successor(new)
        tag, release, at = "v" + new, None, None
        head = commit(f"Spool {tag}", VERSIONED, lambda: bump(ROOT, new))
    say(f"Releasing {tag} from {head[:12]}")
    if not release:
        wait("the checks on main", lambda: newest("ci.yml", head, "push"), 90)
        if not at:
            run("git", "fetch", "--quiet", "origin", "main", timeout=300)
            if run("git", "rev-parse", "origin/main") != head:
                # GitHub builds the newest commit there. Take along what came in.
                return publish(given, every)
            left = run("git", "tag", "--list", tag) and run("git", "rev-parse", f"{tag}^{{commit}}")
            if left and left != head:
                # A stopped push left it, and main moved on. One on GitHub comes back with the next fetch.
                run("git", "tag", "-d", tag)
                require(not tagged(tag), f"Another run put {tag} on GitHub. Run this again.")
            if left != head:
                run("git", "tag", "-m", f"Spool {tag}", tag, head)
            run("git", "push", "--quiet", "origin", f"refs/tags/{tag}", timeout=300)
        begun = newest("release.yml", head, "workflow_dispatch")
        ended = begun and begun["conclusion"]
        last = None
        # Also when it ended well, but somebody deleted the draft that it left.
        if not begun or ended and (ended != "success" or not drafted(tag)):
            last = begun["id"] if begun else 0
            run("gh", "workflow", "run", "release.yml", "--repo", REPO, "--ref", "main", "-f", f"tag={tag}")

        def look():
            # A build started here has another id than the last one.
            row = newest("release.yml", head, "workflow_dispatch")
            return row if row and row["id"] != last else None
        wait("the packages", look, 90)
        release = drafted(tag)
    if release and not release["draft"]:
        return say(f"{tag} was published by another run.")
    require(release, f"Expected a draft of {tag}.")
    require(len(release["assets"]) == ASSETS, f"{tag} has {len(release['assets'])} files instead of {ASSETS}.")
    body = notes(tag, before, given) + "\n\n---\n\n" + (release["body"] or "")
    subprocess.run(["gh", "release", "edit", tag, "--repo", REPO, "--draft=false", "--latest", "--notes-file", "-"],
                   input=body.encode(), cwd=ROOT, check=True, stdout=subprocess.DEVNULL, timeout=120)
    say(f"Published https://github.com/{REPO}/releases/tag/{tag}")
    if older:
        return publish(None, every)
    # Main moved on while the packages were built.
    newest_main()
    published = drafted(tag)
    website(published)
    formula(published)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--notes", metavar="FILE", help="Markdown to lead the release page with")
    parser.add_argument("--every", metavar="HOURS", type=int, default=0, help="Do nothing if the last one is younger")
    options = parser.parse_args()
    try:
        publish(options.notes, options.every)
    except ReleaseError as error:
        sys.exit(f"Release stopped. {error}")
    except (OSError, ValueError, KeyError, TypeError, IndexError, subprocess.SubprocessError) as error:
        sys.exit(f"Release stopped ({type(error).__name__}). Run it again to carry on.")
