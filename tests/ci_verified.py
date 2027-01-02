#!/usr/bin/env python3
"""Say what failed in Verify: once on a pull request, or in one issue while `main` is red.

With `--alone` and a commit, ends well only if that commit has passed by itself.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
import re
import shlex
import sys
import time
import urllib.error
import urllib.request

MARKER = "<!-- spool-verified -->"
# The daily run also tries what no push does, so a green push says nothing about it.
DAILY = "<!-- spool-daily -->"
MAX_LINES = 15
MAX_SNIPPET_CHARS = 1500
MAX_COMMENT_CHARS = 60000


def rerun_command(check_id: str, command: str | None = None) -> str:
    if command:
        return command
    return f"./target/debug/spool check --only {shlex.quote(check_id)}"


def first_lines(text: str, max_lines: int = MAX_LINES, max_chars: int = MAX_SNIPPET_CHARS) -> str:
    lines = text.strip().splitlines()
    if not lines:
        return ""
    clipped = len(lines) > max_lines
    excerpt = "\n".join(lines[:max_lines])
    if len(excerpt) > max_chars:
        excerpt = excerpt[: max_chars - 3].rstrip()
        clipped = True
    return f"{excerpt}\n..." if clipped else excerpt


def _job_name_from_path(path: Path) -> str:
    if path.stem.startswith("check-report-"):
        return path.stem[len("check-report-") :]
    parent = path.parent.name
    if parent.startswith("check-report-"):
        return parent[len("check-report-") :]
    return parent or path.stem


def load_reports(reports_dir: Path | None) -> list[dict]:
    if not reports_dir or not reports_dir.is_dir():
        return []
    reports = []
    for path in sorted(reports_dir.rglob("*.json")):
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        if not isinstance(data, dict):
            continue
        failed = data.get("failed")
        if not isinstance(failed, list):
            continue
        job = data.get("job") if isinstance(data.get("job"), str) and data.get("job") else _job_name_from_path(path)
        entries = [item for item in failed if isinstance(item, dict) and isinstance(item.get("id"), str)]
        if entries:
            reports.append({"job": job, "failed": entries})
    return reports


def format_comment(
    reports: list[dict],
    *,
    sha: str,
    run_url: str,
    failed_jobs: list[dict] | None = None,
    needs_results: dict[str, str] | None = None,
) -> str:
    short = sha[:8] if sha else ""
    head = f"**Verify failed** on `{short}` ([workflow run]({run_url}))." if short else f"**Verify failed** ([workflow run]({run_url}))."
    parts = [MARKER, head]

    grouped: dict[tuple[str, str], dict] = {}
    reported_jobs: set[str] = set()
    for report in reports:
        job = report.get("job", "")
        if job:
            reported_jobs.add(job)
        for item in report.get("failed", []):
            check_id = item["id"]
            cmd = rerun_command(check_id, item.get("command"))
            snippet = item.get("first") or item.get("end") or ""
            key = (check_id, cmd)
            entry = grouped.setdefault(key, {"jobs": [], "snippet": ""})
            if job and job not in entry["jobs"]:
                entry["jobs"].append(job)
            if not entry["snippet"] and isinstance(snippet, str) and snippet.strip():
                entry["snippet"] = snippet

    for (check_id, cmd), info in sorted(grouped.items()):
        jobs = f" ({', '.join(info['jobs'])})" if info["jobs"] else ""
        block = [f"### `{check_id}`{jobs}", "", "```sh", cmd, "```"]
        excerpt = first_lines(info["snippet"])
        if excerpt:
            block.extend(["", "```text", excerpt, "```"])
        parts.append("\n".join(block))

    unreported = [
        job for job in (failed_jobs or [])
        if job.get("name") and job["name"] != "Verified" and job["name"] not in reported_jobs
    ]
    if unreported:
        lines = ["### Failed jobs without a check report", ""]
        for job in sorted(unreported, key=lambda j: j["name"]):
            conclusion = job.get("conclusion") or "failed"
            url = job.get("html_url") or run_url
            lines.append(f"- **{job['name']}** ({conclusion}): [job log]({url})")
        parts.append("\n".join(lines))

    if not grouped and not unreported:
        bad_needs = [(k, v) for k, v in (needs_results or {}).items() if v and v != "success"]
        if bad_needs:
            lines = ["### Failed job groups", ""]
            lines.extend(f"- **{name}**: {result}" for name, result in sorted(bad_needs))
            parts.append("\n".join(lines))
        else:
            parts.append(f"See the [workflow run]({run_url}) for details.")

    body = "\n\n".join(parts)
    if len(body) > MAX_COMMENT_CHARS:
        suffix = f"\n\n...(truncated; see [workflow run]({run_url}))"
        body = body[: MAX_COMMENT_CHARS - len(suffix)].rstrip() + suffix
    return body


def _request(url: str, token: str, *, method: str = "GET", payload: dict | None = None, opener=urllib.request.urlopen):
    headers = {
        "Accept": "application/vnd.github+json",
        "Authorization": f"Bearer {token}",
        "X-GitHub-Api-Version": "2022-11-28",
        "User-Agent": "spool-verified",
    }
    data = None
    if payload is not None:
        data = json.dumps(payload).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    with opener(req, timeout=20) as resp:
        return json.loads(resp.read().decode("utf-8"))


def fetch_failed_jobs(repo: str, run_id: str, token: str, opener=urllib.request.urlopen) -> list[dict]:
    if not (repo and run_id and token):
        return []
    url = f"https://api.github.com/repos/{repo}/actions/runs/{run_id}/jobs?filter=latest&per_page=100"
    try:
        data = _request(url, token, opener=opener)
    except (urllib.error.URLError, OSError, ValueError) as err:
        print(f"Warning: could not fetch workflow jobs ({err}); continuing.", file=sys.stderr)
        return []
    jobs = data.get("jobs", []) if isinstance(data, dict) else []
    return [
        {
            "name": job.get("name", ""),
            "conclusion": job.get("conclusion") or job.get("status") or "failed",
            "html_url": job.get("html_url", ""),
        }
        for job in jobs
        if isinstance(job, dict)
        and job.get("name") != "Verified"
        and job.get("conclusion") not in ("success", "skipped")
    ]


def upsert_pr_comment(repo: str, pr_number: str, body: str, token: str, opener=urllib.request.urlopen) -> bool:
    if not (repo and pr_number and token):
        return False
    base = f"https://api.github.com/repos/{repo}"
    try:
        comments = _request(f"{base}/issues/{pr_number}/comments?per_page=100", token, opener=opener)
        existing_id = None
        if isinstance(comments, list):
            for comment in comments:
                if isinstance(comment, dict) and MARKER in (comment.get("body") or ""):
                    existing_id = comment.get("id")
                    break
        if existing_id is not None:
            _request(f"{base}/issues/comments/{existing_id}", token, method="PATCH", payload={"body": body}, opener=opener)
        else:
            _request(f"{base}/issues/{pr_number}/comments", token, method="POST", payload={"body": body}, opener=opener)
        return True
    except (urllib.error.HTTPError, urllib.error.URLError, OSError, ValueError) as err:
        print(f"Warning: could not post PR comment ({err}); continuing to report Verified failure.", file=sys.stderr)
        return False


def daily_run(repo):
    # Run numbers are per workflow, and attempts increment on reruns of the same run.
    if os.environ.get("GITHUB_WORKFLOW_REF") != f"{repo}/.github/workflows/ci.yml@refs/heads/main":
        return None
    words = [os.environ.get(name, "") for name in ("GITHUB_RUN_NUMBER", "GITHUB_RUN_ATTEMPT")]
    if all(re.fullmatch(r"[1-9][0-9]{0,19}", word) for word in words):
        return tuple(map(int, words))
    return None


def daily_order(body):
    lines = body.splitlines()
    if len(lines) < 2:
        return None
    match = re.fullmatch(r"<!-- spool-daily-run: ([1-9][0-9]{0,19}) ([1-9][0-9]{0,19}) -->", lines[1])
    return tuple(map(int, match.groups())) if match else None


def tell_main(repo: str, body: str, results: set[str], token: str, daily: tuple[int, int] | None = None, opener=urllib.request.urlopen) -> None:
    """One open issue while `main` is red, for the next agent that looks for a job. Another one
    while the daily run is."""
    issues = f"https://api.github.com/repos/{repo}/issues"
    red = "failure" in results
    if not red and results - {"skipped"} != {"success"}:
        return  # Somebody stopped this run, so it says nothing.
    known = _request(f"{issues}?state=open&labels=agent%20ready&per_page=100", token, opener=opener)
    marker = DAILY if daily else MARKER
    if daily:
        own = [i for i in known if (i.get("body") or "").splitlines()[:1] == [DAILY]]
        if len(own) > 1:
            print("Warning: more than one daily issue; leaving them open.", file=sys.stderr)
            return
        if own:
            prior = daily_order(own[0]["body"])
            if prior is None:
                print("Warning: daily issue has no run order; leaving it open for review.", file=sys.stderr)
                return
            if daily <= prior:
                return
        number = own[0]["number"] if own else None
    else:
        number = next((i["number"] for i in known if MARKER in (i.get("body") or "")), None)
    if red:
        ask = "`main` is red. Repair it, or take back the change that broke it. This issue closes by itself."
        title = "Repair main"
        if daily:
            ask = "No push runs all of this. Repair it. This issue closes by itself after a daily run that passes."
            title = "Repair the daily check of main on a Mac"
        if daily:
            marker += f"\n<!-- spool-daily-run: {daily[0]} {daily[1]} -->"
            body = body.replace(MARKER, marker, 1)
        text = {"title": title, "body": f"{body}\n\n{ask}"}
        if number:
            where, method = f"{issues}/{number}", "PATCH"
        else:
            where, method = issues, "POST"
            # The loop reads `agent ready`. `for the factory` is for Spool's own loop first.
            text["labels"] = ["agent ready", "for the factory"]
        _request(where, token, method=method, payload=text, opener=opener)
    elif number:
        _request(f"{issues}/{number}", token, method="PATCH", payload={"state": "closed"}, opener=opener)


def queued(ref: str) -> str:
    """The pull request that a branch of GitHub's merge queue is for."""
    found = re.match(r"refs/heads/gh-readonly-queue/main/pr-(\d+)-", ref)
    return found[1] if found else ""


def alone(repo: str, sha: str, token: str, opener=urllib.request.urlopen, sleep=time.sleep) -> str:
    """How Verify of this commit ended, and nothing if it still runs after ten minutes.

    GitHub can queue a request before it knows any check of its latest commit. The queue runs few
    checks, so it would merge what only an earlier commit has passed.
    """
    url = f"https://api.github.com/repos/{repo}/commits/{sha}/check-runs?check_name=Verified&per_page=100"
    for _ in range(40):
        try:
            runs = _request(url, token, opener=opener)["check_runs"]
        except (urllib.error.URLError, OSError, ValueError) as err:
            print(f"GitHub gave no answer ({err}).", file=sys.stderr)
            runs = []
        newest = max(runs, key=lambda run: run["id"], default={})
        if newest.get("status") == "completed":
            return newest["conclusion"]
        sleep(15)
    return ""


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if args[:1] == ["--alone"]:
        end = alone(os.environ["GITHUB_REPOSITORY"], args[1], os.environ["GITHUB_TOKEN"])
        print(f"Verify of {args[1]} by itself: {end or 'no end yet'}")
        return 0 if end == "success" else 1
    reports_dir = Path(args[0]) if args else None
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    sha = os.environ.get("PR_HEAD_SHA") or os.environ.get("GITHUB_SHA", "")
    pr_number = os.environ.get("PR_NUMBER") or queued(os.environ.get("GITHUB_REF", ""))
    token = os.environ.get("GITHUB_TOKEN", "")
    server = os.environ.get("GITHUB_SERVER_URL", "https://github.com")
    run_url = f"{server}/{repo}/actions/runs/{run_id}" if (repo and run_id) else server

    reports = load_reports(reports_dir)
    failed_jobs = fetch_failed_jobs(repo, run_id, token)
    needs = json.loads(os.environ.get("NEEDS") or "{}")
    needs_results = {name: need.get("result", "") for name, need in needs.items()}
    body = format_comment(reports, sha=sha, run_url=run_url, failed_jobs=failed_jobs, needs_results=needs_results)

    summary_path = os.environ.get("GITHUB_STEP_SUMMARY", "")
    if summary_path:
        try:
            with open(summary_path, "a", encoding="utf-8") as handle:
                handle.write(body + "\n")
        except OSError:
            pass

    if pr_number and token:
        upsert_pr_comment(repo, pr_number, body, token)
    elif token:
        try:
            daily = None
            results = set(needs_results.values())
            if os.environ.get("GITHUB_EVENT_NAME") == "schedule":
                daily = daily_run(repo)
                if daily is None:
                    print("Warning: no daily run order; leaving issues unchanged.", file=sys.stderr)
                    return 0
                if "failure" not in results and any(
                    needs_results.get(name) != "success" for name in ("mac", "mac_daily")
                ):
                    return 0
            tell_main(repo, body, results, token, daily)
        except (urllib.error.URLError, OSError, ValueError) as err:
            print(f"Warning: could not say how main is ({err}).", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
