#!/usr/bin/env python3
"""Plan which Verify jobs need to run for this commit.

Computes content hashes for macOS 1 and macOS 2 directly from checks.json so
macOS runners only boot when a check they run has uncached input changes. On
pushes to main, checks whether a green same-repo pull request already verified
the exact git tree (HEAD^{tree}) so main does not re-run identical checks.
"""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import urllib.error
import urllib.request

MACOS_ONLY = (
    "unit",
    "smoke",
    "installer",
    "engine/awake",
    "engine/browser",
    "engine/checks",
    "engine/hands",
    "engine/sandbox",
    "engine/schema",
    "engine/service",
    "engine/vault",
    "adapters/access",
    "adapters/vault",
)
ALWAYS_INCLUDE = (".github/workflows/ci.yml", "checks.json", "tests/ci_plan.py")


def matches(pattern: str, path: str) -> bool:
    """Match checks.json glob syntax: * stays inside one folder, ** crosses /."""
    if not pattern:
        return not path
    if pattern.startswith("**/"):
        rest = pattern[3:]
        if matches(rest, path):
            return True
        idx = path.find("/")
        while idx != -1:
            if matches(rest, path[idx + 1 :]):
                return True
            idx = path.find("/", idx + 1)
        return False
    if pattern.startswith("**"):
        rest = pattern[2:]
        return any(matches(rest, path[i:]) for i in range(len(path) + 1))
    if pattern.startswith("*"):
        rest = pattern[1:]
        end = path.find("/")
        limit = len(path) if end == -1 else end
        return any(matches(rest, path[i:]) for i in range(limit + 1))
    return bool(path) and pattern[0] == path[0] and matches(pattern[1:], path[1:])


def select(files: list[str], patterns: list[str]) -> list[str]:
    out = []
    for path in files:
        keep = False
        for pat in patterns:
            if pat.startswith("!"):
                keep = keep and not matches(pat[1:], path)
            else:
                keep = keep or matches(pat, path)
        if keep:
            out.append(path)
    return out


def varying(each: str, path: str) -> str | None:
    before, sep, after = each.partition("{name}")
    if not sep or not path.startswith(before) or not path.endswith(after):
        return None
    name = path[len(before) : len(path) - len(after) if after else len(path)]
    return name if name and "/" not in name else None


def part_of(check_id: str, parts: int) -> int:
    """Exact same sharding hash as src/checks.rs."""
    digest = hashlib.sha256(json.dumps(check_id).encode("utf-8")).hexdigest()
    return (sum(digest.encode("ascii")) % parts) + 1


def tracked_files(root: Path) -> list[str]:
    out = subprocess.run(["git", "ls-files", "-z"], cwd=root, stdout=subprocess.PIPE, check=True)
    return sorted(p for p in out.stdout.decode("utf-8").split("\0") if p and (root / p).is_file())


def git_tree(root: Path, ref: str = "HEAD") -> str:
    out = subprocess.run(
        ["git", "rev-parse", f"{ref}^{{tree}}"],
        cwd=root,
        stdout=subprocess.PIPE,
        text=True,
        check=True,
    )
    return out.stdout.strip()


def macos_shard_files(plan: dict, files: list[str], parts: int = 2) -> dict[int, list[str]]:
    """Return sorted file lists for each macOS shard (1..parts)."""
    groups = {g["id"]: g for g in plan["groups"]}
    only_set = set(MACOS_ONLY)
    per_part: dict[int, set[str]] = {k: set(p for p in ALWAYS_INCLUDE if p in files) for k in range(1, parts + 1)}

    for group in plan["groups"]:
        gid = group["id"]
        if group.get("on") and "macos" not in group["on"]:
            continue
        if not (gid in only_set or any(item.startswith(f"{gid}/") for item in only_set)):
            continue
        base_files = set(select(files, group.get("needs", [])))
        if group.get("from"):
            parent = groups[group["from"]]
            base_files.update(select(files, parent.get("needs", [])))
            if parent.get("each"):
                base_files = {p for p in base_files if varying(parent["each"], p) is None}
        each = group.get("each")
        if not each:
            if gid in only_set:
                per_part[part_of(gid, parts)].update(base_files)
            continue
        shared = {p for p in base_files if varying(each, p) is None}
        for path in files:
            name = varying(each, path)
            if name is None:
                continue
            cid = f"{gid}/{name}"
            if gid in only_set or cid in only_set:
                shard = part_of(cid, parts)
                per_part[shard].update(shared)
                per_part[shard].add(path)

    return {k: sorted(v) for k, v in per_part.items()}


def hash_files(root: Path, paths: list[str], cache: dict[str, str]) -> str:
    h = hashlib.sha256()
    h.update(b"macos-plan-v1\0")
    for rel in paths:
        digest = cache.get(rel)
        if digest is None:
            digest = hashlib.sha256((root / rel).read_bytes()).hexdigest()
            cache[rel] = digest
        h.update(f"{rel}\0{digest}\0".encode("utf-8"))
    return h.hexdigest()


def _api(url: str, token: str, opener=urllib.request.urlopen):
    headers = {
        "Accept": "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
        "User-Agent": "spool-ci-plan",
    }
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(url, headers=headers)
    with opener(req, timeout=15) as resp:
        return json.loads(resp.read().decode("utf-8"))


def same_tree_verified(
    repo: str,
    sha: str,
    tree: str,
    token: str,
    opener=urllib.request.urlopen,
) -> bool:
    """True iff a green same-repo PR Verify run already verified this exact git tree."""
    if not (repo and sha and tree):
        return False
    base = f"https://api.github.com/repos/{repo}"
    try:
        pulls = _api(f"{base}/commits/{sha}/pulls", token, opener=opener)
        if not isinstance(pulls, list):
            return False
        for pr in pulls:
            if not isinstance(pr, dict) or not pr.get("merged_at"):
                continue
            head = pr.get("head") or {}
            head_repo = head.get("repo") or {}
            if head_repo.get("full_name") != repo:
                continue
            merge_sha = pr.get("merge_commit_sha") or ""
            head_sha = head.get("sha") or ""
            if not (merge_sha and head_sha):
                continue
            commit = _api(f"{base}/git/commits/{merge_sha}", token, opener=opener)
            if (commit.get("tree") or {}).get("sha") != tree:
                continue
            runs = _api(
                f"{base}/actions/workflows/ci.yml/runs?event=pull_request&head_sha={head_sha}&status=completed&per_page=10",
                token,
                opener=opener,
            )
            for run in runs.get("workflow_runs") or []:
                if run.get("conclusion") != "success":
                    continue
                jobs_data = _api(
                    f"{base}/actions/runs/{int(run['id'])}/jobs?filter=latest&per_page=100",
                    token,
                    opener=opener,
                )
                jobs = jobs_data.get("jobs") or []
                verified_ok = any(
                    j.get("name") == "Verified"
                    and j.get("status") == "completed"
                    and j.get("conclusion") == "success"
                    for j in jobs
                )
                any_bad = any(
                    j.get("status") != "completed"
                    or j.get("conclusion") not in ("success", "skipped")
                    for j in jobs
                )
                if verified_ok and not any_bad:
                    return True
    except (urllib.error.URLError, OSError, ValueError, KeyError, TypeError) as err:
        print(f"Warning: same-tree lookup fell back to full run ({err})", file=sys.stderr)
    return False


def main() -> int:
    root = Path(".")
    plan = json.loads((root / "checks.json").read_text(encoding="utf-8"))
    files = tracked_files(root)
    tree = git_tree(root)
    shards = macos_shard_files(plan, files, parts=2)
    cache: dict[str, str] = {}
    mac1 = hash_files(root, shards[1], cache)
    mac2 = hash_files(root, shards[2], cache)

    event = os.environ.get("GITHUB_EVENT_NAME", "")
    ref = os.environ.get("GITHUB_REF", "")
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    sha = os.environ.get("GITHUB_SHA", "")
    token = os.environ.get("GITHUB_TOKEN", "")
    same_tree = (
        event == "push"
        and ref == "refs/heads/main"
        and same_tree_verified(repo, sha, tree, token)
    )

    result = {
        "tree": tree,
        "macos_1_hash": mac1,
        "macos_2_hash": mac2,
        "macos_1_files": len(shards[1]),
        "macos_2_files": len(shards[2]),
        "same_tree": same_tree,
    }
    gh_out = os.environ.get("GITHUB_OUTPUT", "")
    if gh_out:
        with open(gh_out, "a", encoding="utf-8") as handle:
            handle.write(f"tree={tree}\n")
            handle.write(f"macos_1_hash={mac1}\n")
            handle.write(f"macos_2_hash={mac2}\n")
            handle.write(f"same_tree={'true' if same_tree else 'false'}\n")
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    sys.exit(main())
