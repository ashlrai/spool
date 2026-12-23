#!/usr/bin/env python3
"""Plan which CI jobs need to run for this commit.

Uses `spool check --list` (the engine itself) to see which Linux and Interface
shards still have unpassed checks, checks Windows cache hits, and skips Linux,
Interface, and Windows on `main` when a green same-repo PR already verified
the exact Git tree (`HEAD^{tree}`).
"""
import concurrent.futures
import json
import os
import shlex
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ENGINE_GROUPS = (
    "--except style --except lint --except app "
    "--except ui --except page --except types --except bridge"
)
INTERFACE_GROUPS = "--only ui --only page --only types --only bridge"

LINUX_SHARDS = [
    {"name": "Linux 1", "os": "ubuntu-latest", "build": "lint", "part": "1/1", "groups": "--only style --only lint"},
    {"name": "Linux 2", "os": "ubuntu-latest", "build": "engine", "part": "1/3", "groups": ENGINE_GROUPS},
    {"name": "Linux 3", "os": "ubuntu-latest", "build": "engine", "part": "2/3", "groups": ENGINE_GROUPS},
    {"name": "Linux 4", "os": "ubuntu-latest", "build": "engine", "part": "3/3", "groups": ENGINE_GROUPS},
    {"name": "Interface 1", "os": "ubuntu-latest", "build": "ui", "part": "1/5", "groups": INTERFACE_GROUPS},
    {"name": "Interface 2", "os": "ubuntu-latest", "build": "ui", "part": "2/5", "groups": INTERFACE_GROUPS},
    {"name": "Interface 3", "os": "ubuntu-latest", "build": "ui", "part": "3/5", "groups": INTERFACE_GROUPS},
    {"name": "Interface 4", "os": "ubuntu-latest", "build": "ui", "part": "4/5", "groups": INTERFACE_GROUPS},
    {"name": "Interface 5", "os": "ubuntu-latest", "build": "ui", "part": "5/5", "groups": INTERFACE_GROUPS},
]
WINDOWS_PARTS = [1, 2, 3, 4]


def git_tree(root: Path = ROOT, rev: str = "HEAD") -> str:
    return subprocess.check_output(
        ["git", "rev-parse", f"{rev}^{{tree}}"], cwd=root, text=True
    ).strip()


def shard_needs_run(shard: dict, spool_bin: Path, memory_dir: Path, root: Path = ROOT) -> bool:
    cmd = [
        str(spool_bin), "check", "--list",
        "--memory", str(memory_dir),
        "--part", shard["part"],
        *shlex.split(shard["groups"]),
    ]
    res = subprocess.run(cmd, cwd=root, capture_output=True, text=True, check=False)
    if res.returncode != 0:
        return True
    try:
        data = json.loads(res.stdout)
    except ValueError:
        return True
    return len(data.get("run", [])) > 0


def needed_linux_shards(spool_bin: Path, memory_dir: Path, root: Path = ROOT) -> list[dict]:
    if not spool_bin.is_file():
        return list(LINUX_SHARDS)
    with concurrent.futures.ThreadPoolExecutor(max_workers=len(LINUX_SHARDS)) as pool:
        futs = [(shard, pool.submit(shard_needs_run, shard, spool_bin, memory_dir, root)) for shard in LINUX_SHARDS]
        return [shard for shard, fut in futs if fut.result()]


def needed_windows_parts(hits: dict[int, bool]) -> list[int]:
    return [part for part in WINDOWS_PARTS if not hits.get(part, False)]


def api_get(path: str, token: str):
    req = urllib.request.Request(
        f"https://api.github.com{path}",
        headers={
            "Accept": "application/vnd.github+json",
            "Authorization": f"Bearer {token}",
            "X-GitHub-Api-Version": "2022-11-28",
        },
    )
    with urllib.request.urlopen(req, timeout=15) as resp:
        return json.loads(resp.read().decode("utf-8"))


def queue_verified(repo: str, sha: str, token: str, fetch=api_get) -> bool:
    """Whether GitHub's merge queue saw this very commit pass before `main` moved to it."""
    if not repo or not sha or not token:
        return False
    try:
        checks = fetch(f"/repos/{repo}/commits/{sha}/check-runs?check_name=Verified&filter=all", token)
    except (urllib.error.URLError, TimeoutError, ValueError):
        return False
    return any(
        check.get("conclusion") == "success" and (check.get("app") or {}).get("slug") == "github-actions"
        for check in checks.get("check_runs", [])
    )


def same_tree_verified(repo: str, sha: str, tree: str, token: str, fetch=api_get) -> bool:
    if not repo or not sha or not tree or not token:
        return False
    try:
        pulls = fetch(f"/repos/{repo}/commits/{sha}/pulls", token)
    except (urllib.error.URLError, TimeoutError, ValueError):
        return False
    for pr in pulls if isinstance(pulls, list) else []:
        head = pr.get("head") or {}
        base = pr.get("base") or {}
        head_repo = (head.get("repo") or {}).get("full_name")
        head_sha = head.get("sha")
        if head_repo != repo or base.get("ref") != "main" or not head_sha:
            continue
        try:
            commit = fetch(f"/repos/{repo}/git/commits/{head_sha}", token)
        except (urllib.error.URLError, TimeoutError, ValueError):
            continue
        if (commit.get("tree") or {}).get("sha") != tree:
            continue
        try:
            runs = fetch(f"/repos/{repo}/actions/runs?head_sha={head_sha}&event=pull_request&per_page=20", token)
        except (urllib.error.URLError, TimeoutError, ValueError):
            continue
        for run in runs.get("workflow_runs", []):
            if run.get("name") != "Verify" or run.get("status") != "completed" or run.get("conclusion") != "success":
                continue
            try:
                jobs = fetch(f"/repos/{repo}/actions/runs/{int(run['id'])}/jobs?filter=latest&per_page=100", token)
            except (urllib.error.URLError, TimeoutError, ValueError):
                continue
            for job in jobs.get("jobs", []):
                if job.get("name") == "Verified" and job.get("status") == "completed" and job.get("conclusion") == "success":
                    return True
    return False


def main() -> int:
    event = os.environ.get("GITHUB_EVENT_NAME", "")
    ref = os.environ.get("GITHUB_REF", "")
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    sha = os.environ.get("GITHUB_SHA", "")
    token = os.environ.get("GITHUB_TOKEN", "")
    memory_dir = Path(os.environ.get("SPOOL_MEMORY", "/tmp/spool-checks"))
    spool_bin = ROOT / "target/debug/spool"

    tree = git_tree(ROOT)
    same_tree = (
        event == "push"
        and ref == "refs/heads/main"
        and (queue_verified(repo, sha, token) or same_tree_verified(repo, sha, tree, token))
    )
    if same_tree:
        check_matrix: list[dict] = []
        windows_matrix: list[int] = []
    else:
        check_matrix = needed_linux_shards(spool_bin, memory_dir, ROOT)
        win_hits = {p: os.environ.get(f"WIN_HIT_{p}") == "true" for p in WINDOWS_PARTS}
        windows_matrix = needed_windows_parts(win_hits)

    outputs = {
        "same_tree": "true" if same_tree else "false",
        "run_check": "true" if check_matrix else "false",
        "check_matrix": json.dumps(check_matrix, separators=(",", ":")),
        "run_windows": "true" if windows_matrix else "false",
        "windows_matrix": json.dumps(windows_matrix, separators=(",", ":")),
    }
    gh_out = os.environ.get("GITHUB_OUTPUT")
    if gh_out:
        with open(gh_out, "a", encoding="utf-8") as fh:
            for key, value in outputs.items():
                fh.write(f"{key}={value}\n")

    names = ", ".join(s["name"] for s in check_matrix) or "none"
    win_names = ", ".join(f"Windows {p}" for p in windows_matrix) or "none"
    print(f"plan: same_tree={outputs['same_tree']} check={len(check_matrix)}/{len(LINUX_SHARDS)} ({names}) windows={len(windows_matrix)}/{len(WINDOWS_PARTS)} ({win_names})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
