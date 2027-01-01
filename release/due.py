"""Say whether a release is due: `main` is green, it has something the last release does
not have, and that release is old enough. This publishes nothing. It ends with 0 only when
a release is due, with 1 when none is, and with 2 when it could not tell.
"""

import argparse
from datetime import datetime, timedelta, timezone
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "release"))
from publish import FORMULA, SITE, say  # noqa: E402
from spool_release import ReleaseError, api, require, run, version_for  # noqa: E402


def green(head=None):
    """Whether the last finished checks of main passed, and a sentence that says so."""
    rows = api("/actions/workflows/ci.yml/runs?branch=main&event=push&status=completed&per_page=50")["workflow_runs"]
    # A newer push stops the run before it. Such a run says nothing.
    last = next((r for r in rows if r["conclusion"] != "cancelled"), None)
    if not last:
        return False, "No finished checks of main were found."
    if last["conclusion"] != "success":
        return False, f"main is red: {last['html_url']}"
    if head and last["head_sha"] != head:
        return True, (f"The last finished checks of main passed at {last['head_sha'][:9]}, "
                      f"but current main is {head[:9]}, which is not yet verified.")
    return True, f"main is green. Its last finished checks are those of {last['head_sha'][:9]}."


def due(every, now):
    """Whether a release is due, and a sentence for each reason."""
    last = next((r for r in api("/releases?per_page=100") if not r["draft"] and not r["prerelease"]), None)
    if not last:
        passed, checks = green()
        return passed, [checks, "There is no release yet."]
    tag = last["tag_name"]
    version_for(tag)
    run("git", "fetch", "--quiet", "--tags", "origin", "main", timeout=300, cwd=ROOT)
    head = run("git", "rev-parse", "origin/main", cwd=ROOT)
    passed, checks = green(head)
    # The website and Homebrew change after a release. That alone is nothing new.
    ahead = bool(run("git", "diff", "--name-only", tag, "origin/main", "--", ".", f":!{SITE}", f":!{FORMULA}", cwd=ROOT))
    age = now - datetime.strptime(last["published_at"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)
    old = age >= timedelta(hours=every)
    hours = int(age.total_seconds() // 3600)
    return passed and ahead and old, [
        checks,
        f"main has changes that {tag} does not have." if ahead else f"Nothing changed since {tag}.",
        f"{tag} is {hours} hour{'' if hours == 1 else 's'} old" + ("." if old else f", less than {every}."),
    ]


def main(argv=None, now=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--every", metavar="HOURS", type=int, default=24,
                        help="how old the last release has to be, 24 hours unless you say something else")
    every = parser.parse_args(argv).every
    try:
        require(every >= 0, "The age is a number of hours, 0 or more.")
        ready, reasons = due(every, now or datetime.now(timezone.utc))
    except (ReleaseError, OSError, ValueError, KeyError, TypeError) as error:
        print(f"Could not tell whether a release is due: {error}", file=sys.stderr)
        return 2
    say("\n".join([*reasons, "A release is due." if ready else "No release is due."]))
    return 0 if ready else 1


if __name__ == "__main__":
    sys.exit(main())
