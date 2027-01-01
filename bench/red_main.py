"""List each Repair main issue and how long main stayed red. Reads public GitHub data; writes nothing.

The count matches adapters/public_numbers.py: an issue titled Repair main is red from when it
opened until it closed, or until the chosen end if it is still open. Only a workflow of the
project, or somebody with rights in it, can open one that counts.
"""

import argparse
from datetime import datetime, timezone
import json
import os
import re
import sys
from pathlib import Path
from statistics import median
import urllib.error
import urllib.parse
import urllib.request

API = "https://api.github.com"
REPO = "ashlrai/spool"
TITLE = "Repair main"
RIGHTS = ("OWNER", "MEMBER", "COLLABORATOR")


def seconds(text):
    value = datetime.fromisoformat(text.replace("Z", "+00:00"))
    if value.tzinfo is None:
        raise ValueError("timestamps need a timezone")
    return int(value.timestamp())


def stamp(value):
    return datetime.fromtimestamp(value, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, response, code, message, headers, new_url):
        return None


def fetch(repo, token=None):
    """Public issues of the repository, all pages. Pull requests come with them and are skipped later."""
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo):
        raise ValueError("repository must be owner/name")
    opener = urllib.request.build_opener(NoRedirect())
    path = f"/repos/{repo}/issues?" + urllib.parse.urlencode({"state": "all", "per_page": 100})
    rows, seen = [], set()
    while path:
        if path in seen:
            raise ValueError("GitHub repeated a pagination link")
        seen.add(path)
        headers = {"Accept": "application/vnd.github+json", "User-Agent": "spool-red-main"}
        if token:
            headers["Authorization"] = "Bearer " + token
        request = urllib.request.Request(API + path, headers=headers)
        try:
            with opener.open(request, timeout=30) as response:
                page, links = json.load(response), response.headers.get("Link", "")
        except urllib.error.HTTPError as exc:
            raise ValueError(f"GitHub HTTP {exc.code}; snapshot incomplete (no report written)") from None
        if not isinstance(page, list):
            raise ValueError("expected a GitHub list")
        rows.extend(page)
        path = ""
        for url in re.findall(r'<([^>]+)>; rel="next"', links):
            parsed = urllib.parse.urlsplit(url)
            if parsed.scheme != "https" or parsed.netloc != "api.github.com" or not parsed.query:
                raise ValueError("unexpected GitHub pagination link")
            path = f"/repos/{repo}/issues?" + parsed.query
    return rows


def repairs(issues, until):
    """Each Repair main issue, oldest first, with seconds main was red."""
    kept = []
    for issue in issues:
        if not isinstance(issue, dict) or issue.get("pull_request") or issue.get("title") != TITLE:
            continue
        # Anybody can open an issue with this title.
        by = issue.get("user") or {}
        if by.get("login") != "github-actions[bot]" and issue.get("author_association") not in RIGHTS:
            continue
        try:
            opened = seconds(issue["created_at"])
            closed_at = issue.get("closed_at")
            closed = seconds(closed_at) if closed_at else until
            number = issue["number"]
        except (KeyError, TypeError, ValueError, OverflowError, OSError, AttributeError):
            continue
        if type(number) is not int or closed < opened or opened >= until:
            continue
        kept.append({"number": number, "created_at": issue["created_at"], "closed_at": closed_at,
                     "red_seconds": min(closed, until) - opened, "opened": opened})
    kept.sort(key=lambda one: (one["created_at"], one["number"]))
    return kept


def report(issues, since, until):
    rows = []
    for one in repairs(issues, until):
        if since is not None and one["opened"] < since:
            continue
        rows.append({key: one[key] for key in ("number", "created_at", "closed_at", "red_seconds")})
    lengths = [one["red_seconds"] for one in rows]
    return {"since": stamp(since) if since is not None else None, "until": stamp(until),
            "issues": rows, "median_seconds": median(lengths) if lengths else None}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", default=REPO, help="owner/name; defaults to ashlrai/spool")
    parser.add_argument("--since", help="inclusive start with timezone")
    parser.add_argument("--until", help="exclusive cutoff with timezone; defaults to now")
    parser.add_argument("--from", dest="saved", type=Path, help="saved GitHub issue list; skips the network")
    args = parser.parse_args(argv)
    try:
        until = seconds(args.until) if args.until else int(datetime.now(timezone.utc).timestamp())
        since = seconds(args.since) if args.since else None
        if (since is not None and since >= until) or until > int(datetime.now(timezone.utc).timestamp()):
            raise ValueError("use an elapsed window with start before cutoff")
        issues = json.loads(args.saved.read_text(encoding="utf-8")) if args.saved else fetch(
            args.repo, os.environ.get("GITHUB_TOKEN"))
        if not isinstance(issues, list):
            raise ValueError("saved answers must be a list of issues")
        output = report(issues, since, until)
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"No report: {exc}", file=sys.stderr)
        return 1
    print(json.dumps(output, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
