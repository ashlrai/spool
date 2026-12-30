"""Say whether a release is due. Publishes nothing.

A release is due when main is green, main is ahead of the last release, and that
release is at least as old as the chosen age. The script says each of those and
ends with 0 only when a release is due.
"""

import argparse
from datetime import datetime, timedelta, timezone
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
# Python -I omits the script's own directory. Only import the checked-out
# sibling, never a module from the runner working directory or user profile.
sys.path.insert(0, str(ROOT / "release"))
from spool_release import ReleaseError, api, require, run  # noqa: E402

# The website and Homebrew change after a release. Those files are not new work.
SITE = "site/release.json"
FORMULA = "Formula/spool.rb"
# Milestone 7: a green main that is ahead is released within a day.
AGE = 24


def say(text):
    print(text, flush=True)


def last_public(rows):
    """The newest public release, or None."""
    public = [row for row in rows if not row["draft"] and not row["prerelease"]]
    return public[0] if public else None


def green(read):
    """Whether the last finished checks of main passed. A run that was stopped says nothing."""
    rows = read("/actions/workflows/ci.yml/runs?branch=main&event=push&status=completed&per_page=50")["workflow_runs"]
    last = next((row for row in rows if row["conclusion"] != "cancelled"), None)
    return bool(last and last["conclusion"] == "success")


def hours_old(published_at, now):
    began = datetime.fromisoformat(published_at.replace("Z", "+00:00"))
    return max(0, int((now - began).total_seconds() // 3600))


def look(every=AGE, read=api, git=run, now=None, fetch=True):
    """Read main, the last release and its checks. Tests pass read, git and now."""
    now = now or datetime.now(timezone.utc)
    if fetch:
        git("git", "fetch", "--quiet", "--tags", "origin", "main", timeout=300)
    head = git("git", "rev-parse", "origin/main")
    last = last_public(read("/releases?per_page=100"))
    tag = last["tag_name"] if last else None
    require(tag is None or re.fullmatch(r"v\d+\.\d+\.\d+", tag), f"Unexpected release tag: {tag}.")
    is_green = green(read)
    if tag:
        changed = git("git", "diff", "--name-only", tag, head, "--", ".", f":!{SITE}", f":!{FORMULA}")
        ahead = bool(changed)
        age = hours_old(last["published_at"], now)
    else:
        ahead, age = True, None
    young = tag is not None and every and datetime.fromisoformat(
        last["published_at"].replace("Z", "+00:00")) + timedelta(hours=every) > now
    due = is_green and ahead and not young
    return {"green": is_green, "ahead": ahead, "age": age, "tag": tag, "due": due, "every": every}


def tell(found):
    say("Main is green." if found["green"] else "Main is red.")
    if found["tag"] is None:
        say("There is no last release.")
    else:
        say(f"Main is ahead of {found['tag']}." if found["ahead"] else f"Main is not ahead of {found['tag']}.")
        say(f"{found['tag']} is {found['age']} hours old.")
    say("A release is due." if found["due"] else "A release is not due.")
    return 0 if found["due"] else 1


def main(argv=None, read=api, git=run, now=None, fetch=True):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--every", metavar="HOURS", type=int, default=AGE,
                        help="A release is due only if the last one is this old")
    options = parser.parse_args(argv)
    require(options.every >= 0, "The chosen age is a number of hours, 0 or more.")
    return tell(look(options.every, read, git, now, fetch))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except ReleaseError as error:
        sys.exit(f"Due check stopped. {error}")
    except (OSError, ValueError, KeyError, TypeError, IndexError) as error:
        detail = f": {error}" if str(error) else ""
        sys.exit(f"Due check stopped ({type(error).__name__}){detail}.")
