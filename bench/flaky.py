"""List checks that failed on a commit and passed on the same commit when they ran again,
the most frequent first. Reads saved GitHub check runs; writes nothing.

    for commit in $(git log -100 --format=%H origin/main); do
      gh api --paginate "repos/OWNER/NAME/commits/$commit/check-runs?filter=all&per_page=100"
    done > runs.json
    python3 -B bench/flaky.py runs.json

Without `filter=all`, GitHub leaves out every run but the last one."""

import argparse
from collections import defaultdict
import json
from pathlib import Path
import sys

ENDS = {"success": True, "failure": False, "timed_out": False}


def saved(text):
    """The check runs of every answer in the text. `gh` prints one page right after the other."""
    runs, text = [], text.strip()
    while True:
        page, end = json.JSONDecoder().raw_decode(text)
        if not isinstance(page, dict) or not isinstance(page.get("check_runs"), list):
            raise ValueError("expected GitHub's check runs of a commit")
        runs += page["check_runs"]
        text = text[end:].lstrip()
        if not text:
            return runs


def report(runs):
    # A suite is one start of a workflow. Another start can check the same commit together with
    # a newer `main`, and another workflow can use the same name.
    tries, commits = defaultdict(list), set()
    for run in runs:
        commits.add(run["head_sha"])
        if run["conclusion"] in ENDS:
            tries[run["name"], run["head_sha"], run["check_suite"]["id"]].append(
                (run["started_at"], run["id"], ENDS[run["conclusion"]]))
    ran, flaky = defaultdict(set), defaultdict(set)
    for (name, commit, _), found in tries.items():
        ran[name].add(commit)
        passed = [passed for _, _, passed in sorted(found)]
        if False in passed and True in passed[passed.index(False):]:
            flaky[name].add(commit)
    rows = [{"name": name, "flaky_on": len(on), "ran_on": len(ran[name]), "commits": sorted(on)}
            for name, on in flaky.items()]
    return {"commits": len(commits), "flaky": sorted(rows, key=lambda row: (-row["flaky_on"], row["name"]))}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("saved", nargs="+", type=Path, help="answers of GitHub about the check runs of commits")
    args = parser.parse_args(argv)
    try:
        found = report([run for path in args.saved for run in saved(path.read_text(encoding="utf-8"))])
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"No report: {exc}", file=sys.stderr)
        return 1
    print(json.dumps(found, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
