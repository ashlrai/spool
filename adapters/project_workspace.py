#!/usr/bin/env python3
"""Prepare a separate working copy from the setup a project describes.

A project keeps .spool-workspace.json at its top: a setup command as an
argument list, and a list of ignored files or folders to copy into a working
copy, such as generated fixtures. This adapter reads that file from a named
base commit, never from changes a worker made, and prints what it would do.
Only --submit --expect SHA256, a hash of the configuration and the commit,
makes a Git worktree on a new branch spool/NAME in a folder outside the
checkout, copies the files within a size limit and runs the setup there,
never through a shell. A failure after the branch is there, such as a failed
setup, is reported and what was made stays for inspection; the adapter never
removes a worktree.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile

CONFIG = ".spool-workspace.json"
CONFIG_LIMIT = 64 * 1024
COPY_LIMIT = 64 * 1024 * 1024
SETUP_TIMEOUT = 900
OUTPUT_TAIL = 8 * 1024
NAME = re.compile(r"[a-z0-9][a-z0-9._-]{0,62}")
SHA256 = re.compile(r"[a-f0-9]{64}")
KEYS = {"setup", "copy"}


class Refused(Exception):
    """Static reasons only."""


def require(ok, reason):
    if not ok:
        raise Refused(reason)


class Parser(argparse.ArgumentParser):
    def error(self, _):
        raise Refused("arguments_check_help")


def encode(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def git(repo, *args):
    return subprocess.run(["git", "-C", str(repo), *args], stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)


def text(repo, *args):
    done = git(repo, *args)
    return done.returncode, done.stdout.decode("utf-8", "replace").strip()


def within(root, path):
    """Whether resolving every link of path still ends inside root."""
    root, real = os.path.realpath(root), os.path.realpath(path)
    return real == root or real.startswith(root + os.sep)


def configuration(repo, commit):
    """The project's own words, as the base commit has them and nothing newer."""
    done = git(repo, "show", f"{commit}:{CONFIG}")
    require(done.returncode == 0, "no_workspace_configuration")
    require(len(done.stdout) <= CONFIG_LIMIT, "configuration_too_large")
    try:
        config = json.loads(done.stdout.decode("utf-8"),
                            parse_constant=lambda _: require(False, "configuration_invalid"))
    except Refused:
        raise
    except (UnicodeDecodeError, ValueError):
        raise Refused("configuration_invalid")
    require(isinstance(config, dict) and set(config) <= KEYS, "configuration_invalid")
    setup = config.get("setup", [])
    copies = config.get("copy", [])
    require(isinstance(setup, list) and all(isinstance(word, str) and word for word in setup),
            "setup_invalid")
    require(isinstance(copies, list) and len(copies) == len(set(copies))
            and all(isinstance(path, str) for path in copies), "copies_invalid")
    return done.stdout, setup, copies


def size_of(repo, source):
    """The bytes a copy would take; refuses a link that leaves the repository."""
    total, pending = 0, [source]
    while pending:
        item = pending.pop()
        require(within(repo, item), "link_leaves_repository")
        info = os.lstat(item)
        if stat.S_ISDIR(info.st_mode):
            pending.extend(item.iterdir())
        elif stat.S_ISREG(info.st_mode):
            total += info.st_size
            require(total <= COPY_LIMIT, "too_many_bytes")
    return total


def copy_of(repo, path):
    """One ignored file or folder of the checkout that a working copy needs."""
    require(0 < len(path) <= 1024 and "\x00" not in path, "copy_path_invalid")
    require(not os.path.isabs(path) and not re.match(r"[a-zA-Z]:[/\\]", path), "absolute_copy_path")
    require(".." not in path.split("/") and os.path.normpath(path) != ".", "copy_leaves_checkout")
    source = repo / path
    require(within(repo, source), "link_leaves_repository")
    require(os.path.lexists(source), "copy_is_missing")
    require(not git(repo, "ls-files", "-z", "--", path).stdout, "copy_is_tracked")
    require(git(repo, "check-ignore", "-q", "--", path).returncode == 0, "copy_not_ignored")
    return dict(path=path, bytes=size_of(repo, source))


def overlap(paths):
    """Whether one of the paths is another, or inside it. The second copy would find it there."""
    parts = sorted(Path(os.path.normpath(path)).parts for path in paths)
    return any(inner[:len(outer)] == outer for outer, inner in zip(parts, parts[1:]))


def exists(repo, branch):
    return git(repo, "show-ref", "--verify", "--quiet", f"refs/heads/{branch}").returncode == 0


def plan(repo, commit, name, folder):
    """Everything a preview prints and a submit needs, checked before anything changes."""
    repo = Path(os.path.realpath(repo))
    require(repo.is_dir(), "no_repository")
    code, resolved = text(repo, "rev-parse", "--verify", f"{commit}^{{commit}}")
    require(code == 0 and re.fullmatch(r"[a-f0-9]{40}|[a-f0-9]{64}", resolved), "unknown_commit")
    raw, setup, copies = configuration(repo, resolved)
    require(isinstance(name, str) and NAME.fullmatch(name), "branch_name_invalid")
    branch = f"spool/{name}"
    require(git(repo, "check-ref-format", "--branch", branch).returncode == 0, "branch_name_invalid")
    require(not exists(repo, branch), "branch_exists")
    folder = Path(os.path.realpath(folder))
    require(not within(repo, folder), "folder_inside_checkout")
    require(not os.path.lexists(folder), "folder_exists")
    entries = [copy_of(repo, path) for path in copies]
    require(not overlap(copies), "copies_overlap")
    require(sum(entry["bytes"] for entry in entries) <= COPY_LIMIT, "too_many_bytes")
    checksum = digest(encode(["spool-workspace-v1", resolved, digest(raw)]))
    return dict(repo=repo, commit=resolved, branch=branch, folder=folder,
                setup=setup, copies=entries, checksum=checksum)


def describe(plan, status):
    return dict(version=1, status=status, preview_sha256=plan["checksum"], commit=plan["commit"],
                branch=plan["branch"], dir=str(plan["folder"]), setup=plan["setup"],
                copies=plan["copies"], copy_limit=COPY_LIMIT)


def without_number(why):
    return re.sub(r"\A\[(?:Errno|WinError) \d+\] ", "", str(why))


def run_setup(plan):
    """It is done when its command ends. A server that it starts keeps its output open, so a
    pipe would wait for that server, too."""
    try:
        with tempfile.TemporaryFile() as output:
            try:
                code = subprocess.run(plan["setup"], cwd=plan["folder"], stdin=subprocess.DEVNULL,
                                      stdout=output, stderr=subprocess.STDOUT,
                                      timeout=SETUP_TIMEOUT, check=False).returncode
            except subprocess.TimeoutExpired:
                code = None
            output.seek(max(0, output.seek(0, os.SEEK_END) - OUTPUT_TAIL))
            return code, output.read(OUTPUT_TAIL).decode("utf-8", "replace")
    except OSError as why:
        return None, without_number(why)


def copy(source, target, path):
    if os.path.lexists(target):
        raise FileExistsError(f"{path} is there already")
    target.parent.mkdir(parents=True, exist_ok=True)
    if source.is_dir() and not source.is_symlink():
        shutil.copytree(source, target, symlinks=True)
    else:
        shutil.copy2(source, target, follow_symlinks=False)


def unfinished(plan, reason, output):
    """What was made stays where it is, for inspection, and another try is refused as long as it does."""
    return dict(describe(plan, "failed"), reason=reason, output=output[-OUTPUT_TAIL:])


def submit(plan):
    done = git(plan["repo"], "worktree", "add", "-q", "-b", plan["branch"],
               str(plan["folder"]), plan["commit"])
    if done.returncode != 0:
        # Git makes the branch first, then the files, and runs the hook of the repository last.
        # Only a failure at the start leaves nothing.
        require(exists(plan["repo"], plan["branch"]), "worktree_refused")
        said = done.stderr.decode("utf-8", "replace")
        return unfinished(plan, "worktree_failed", said.strip() or f"Git ended with {done.returncode}")
    for entry in plan["copies"]:
        try:
            copy(plan["repo"] / entry["path"], plan["folder"] / entry["path"], entry["path"])
        except OSError as exc:
            # Of a folder, all that failed comes in one list: from, to and why.
            why = exc.args[0][-1][-1] if isinstance(exc.args[0], list) else str(exc)
            return unfinished(plan, "copy_failed", without_number(why))
    result = describe(plan, "ready")
    if plan["setup"]:
        code, output = run_setup(plan)
        result.update(setup_code=code, setup_output=output)
        if code != 0:
            # The worktree stays where it is, for inspection.
            result.update(status="failed", reason="setup_failed")
    return result


def run(argv):
    args = parse(argv)
    made = plan(args.repo, args.commit, args.name, args.dir)
    if not args.submit:
        return describe(made, "preview")
    require(args.expect == made["checksum"], "changed_since_preview")
    return submit(made)


def parse(argv):
    parser = Parser(prog="project_workspace.py", allow_abbrev=False, description=__doc__)
    parser.add_argument("repo", help="the checkout whose project describes the workspace")
    parser.add_argument("commit", help="the base commit the worktree and its configuration come from")
    parser.add_argument("--name", required=True, help="the worktree's branch is spool/NAME")
    parser.add_argument("--dir", required=True, help="a folder for the worktree, outside the checkout")
    parser.add_argument("--submit", action="store_true", help="make the worktree, copy and set up")
    parser.add_argument("--expect", help="preview_sha256 of a reviewed preview")
    args = parser.parse_args(argv)
    require(args.submit == (args.expect is not None), "submit_and_expect_go_together")
    if args.expect is not None:
        require(SHA256.fullmatch(args.expect), "expect_sha256")
    return args


def main():
    try:
        result = run(sys.argv[1:])
    except Refused as exc:
        result = dict(version=1, status="error", reason=str(exc))
        status = 2
    except (OSError, subprocess.SubprocessError):
        result = dict(version=1, status="error", reason="workspace_unavailable")
        status = 2
    else:
        status = 0 if result["status"] != "failed" else 1
    print(json.dumps(result, ensure_ascii=False, separators=(",", ":"), allow_nan=False))
    return status


if __name__ == "__main__":
    sys.exit(main())
