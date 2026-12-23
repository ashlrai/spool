#!/usr/bin/env python3
"""Format and post a single PR comment when Verify fails."""

from __future__ import annotations

import json
import os
from pathlib import Path
import shlex
import sys
import urllib.error
import urllib.request

MARKER = "<!-- spool-verified -->"
MAX_LINES = 15
MAX_SNIPPET_CHARS = 1500
MAX_COMMENT_CHARS = 60000

def gate_ok(
    plan_result: str,
    same_tree: bool,
    run_macos_1: bool,
    run_macos_2: bool,
    results: dict[str, str],
) -> tuple[bool, list[str]]:
    """Return (passed, reasons). Skipped jobs count as green only when planned."""
    reasons: list[str] = []
    if plan_result != "success":
        reasons.append(f"plan={plan_result or 'missing'}")
    expected = {
        "check": not same_tree,
        "windows": not same_tree,
        "macos_1": (not same_tree) and run_macos_1,
        "macos_2": (not same_tree) and run_macos_2,
    }
    for name, must_run in expected.items():
        res = results.get(name, "")
        if must_run:
            if res != "success":
                reasons.append(f"{name}={res or 'missing'}")
        elif res not in ("success", "skipped"):
            reasons.append(f"{name}={res or 'missing'}")
    return (not reasons, reasons)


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


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    reports_dir = Path(args[0]) if args else None
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    sha = os.environ.get("PR_HEAD_SHA") or os.environ.get("GITHUB_SHA", "")
    pr_number = os.environ.get("PR_NUMBER", "")
    token = os.environ.get("GITHUB_TOKEN", "")
    server = os.environ.get("GITHUB_SERVER_URL", "https://github.com")
    run_url = f"{server}/{repo}/actions/runs/{run_id}" if (repo and run_id) else server

    reports = load_reports(reports_dir)
    failed_jobs = fetch_failed_jobs(repo, run_id, token)
    plan_result = os.environ.get("PLAN_RESULT", "success")
    same_tree = os.environ.get("SAME_TREE", "").lower() == "true"
    run_macos_1 = os.environ.get("RUN_MACOS_1", "true").lower() == "true"
    run_macos_2 = os.environ.get("RUN_MACOS_2", "true").lower() == "true"
    needs_results = {
        "plan": plan_result,
        "check": os.environ.get("CHECK_RESULT", ""),
        "macos_1": os.environ.get("MACOS_1_RESULT", ""),
        "macos_2": os.environ.get("MACOS_2_RESULT", ""),
        "windows": os.environ.get("WINDOWS_RESULT", ""),
    }
    if args and args[0] == "--check-gate":
        ok, reasons = gate_ok(plan_result, same_tree, run_macos_1, run_macos_2, needs_results)
        if ok:
            print("All verification jobs passed.")
            return 0
        print("Verification failed: " + ", ".join(reasons), file=sys.stderr)
        return 1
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
    return 0


if __name__ == "__main__":
    sys.exit(main())
