#!/usr/bin/env python3
"""Helpers for the GitHub Action: install a release, plan the cache, run checks."""

from __future__ import annotations

import hashlib
import json
import os
import platform
import re
import secrets
import shutil
import stat
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

RELEASES = "https://github.com/ashlrai/spool/releases"
TAG = re.compile(r"^v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)$")
PART = re.compile(r"^([1-9][0-9]*)/([1-9][0-9]*)$")
SUM = re.compile(r"^([0-9a-f]{64}) [ *](.+)$")
SYSTEMS = {
    ("Linux", "x86_64"): "x86_64-unknown-linux-gnu",
    ("Linux", "amd64"): "x86_64-unknown-linux-gnu",
    ("Linux", "aarch64"): "aarch64-unknown-linux-gnu",
    ("Linux", "arm64"): "aarch64-unknown-linux-gnu",
    ("Darwin", "arm64"): "aarch64-apple-darwin",
    ("Darwin", "aarch64"): "aarch64-apple-darwin",
    ("Darwin", "x86_64"): "x86_64-apple-darwin",
    ("Windows", "amd64"): "x86_64-pc-windows-msvc",
    ("Windows", "x86_64"): "x86_64-pc-windows-msvc",
    ("Windows", "arm64"): "aarch64-pc-windows-msvc",
    ("Windows", "aarch64"): "aarch64-pc-windows-msvc",
}


class ActionError(Exception):
    """A problem the action can name without a traceback."""


def fail(message):
    raise ActionError(message)


def env(name, default=""):
    return os.environ.get(name, default).strip()


def write_output(name, value):
    path = os.environ.get("GITHUB_OUTPUT")
    if not path:
        return
    with open(path, "a", encoding="utf-8") as out:
        if "\n" in value:
            out.write(f"{name}<<EOF\n{value}\nEOF\n")
        else:
            out.write(f"{name}={value}\n")


def write_path(folder):
    path = os.environ.get("GITHUB_PATH")
    if path:
        with open(path, "a", encoding="utf-8") as out:
            out.write(folder + "\n")


def tag_of(version):
    """A release tag, or empty for the newest."""
    if not version:
        return ""
    tag = version if version.startswith("v") else f"v{version}"
    if not TAG.fullmatch(tag):
        fail("Write the version as v0.1.10.")
    return tag


def share_of(part):
    if not part:
        return ""
    found = PART.fullmatch(part)
    if not found or int(found.group(1)) > int(found.group(2)):
        fail("Write part as 2/3.")
    return part


def names_of(text, label):
    if "\n" in text or "\r" in text:
        fail(f"Write {label} as names separated by commas.")
    return text


def since_of(text):
    if text.startswith("-") or len(text.split()) > 1:
        fail("Write since as one commit, branch or tag, such as HEAD^1.")
    return text


def validate(part, only, except_, version):
    part = share_of(part.strip())
    only = names_of(only.strip(), "only")
    except_ = names_of(except_.strip(), "except")
    if only and except_:
        fail("Use only or except, not both.")
    return part, only, except_, tag_of(version.strip())


def system_of(system=None, machine=None):
    system = system or platform.system()
    machine = (machine or platform.machine()).lower()
    target = SYSTEMS.get((system, machine))
    if not target:
        fail(f"There is no download for {system} on {machine}.")
    return target


def binary_name(tag, target):
    name = f"spool-{tag}-{target}"
    return name + (".exe" if "windows" in target else "")


def digest(path):
    hashed = hashlib.sha256()
    with open(path, "rb") as data:
        for chunk in iter(lambda: data.read(1 << 16), b""):
            hashed.update(chunk)
    return hashed.hexdigest()


def checksum_of(sums, name):
    for line in sums.splitlines():
        found = SUM.fullmatch(line.strip())
        if found and found.group(2) == name:
            return found.group(1)
    fail(f"The release checksums have no file {name}.")


def verify(path, sums, name):
    expected = checksum_of(sums, name)
    got = digest(path)
    if got != expected:
        fail("The download does not match its checksum. It was not installed.")
    return expected


def releases_root():
    return env("SPOOL_RELEASES", RELEASES).rstrip("/")


def fetch(url, dest, tries=(1, 2, 4, 0)):
    dest = Path(dest)
    dest.parent.mkdir(parents=True, exist_ok=True)
    last = None
    for wait in tries:
        try:
            request = urllib.request.Request(url, headers={"User-Agent": "spool-action"})
            with urllib.request.urlopen(request, timeout=60) as response, open(dest, "wb") as out:
                shutil.copyfileobj(response, out)
            return dest
        except (urllib.error.URLError, TimeoutError, OSError) as error:
            last = error
            if wait:
                time.sleep(wait)
    fail(f"The download failed. Try again. ({last})")


def download_url(tag, name):
    root = releases_root()
    if tag:
        return f"{root}/download/{tag}/{name}"
    return f"{root}/latest/download/{name}"


def sums_text(tag, room):
    path = fetch(download_url(tag, "SHA256SUMS"), Path(room) / "SHA256SUMS")
    return path.read_text(encoding="ascii")


def tag_from_sums(sums, target):
    found = []
    for line in sums.splitlines():
        row = SUM.fullmatch(line.strip())
        if not row:
            continue
        name = row.group(2)
        ending = ".exe" if "windows" in target else ""
        prefix, suffix = "spool-", f"-{target}{ending}"
        if name.startswith(prefix) and name.endswith(suffix):
            tag = name[len(prefix) : -len(suffix)]
            if TAG.fullmatch(tag):
                found.append(tag)
    if len(found) != 1:
        fail(f"The newest release has no file for {target}.")
    return found[0]


def install(room, dest, version="", system=None, machine=None):
    """Download the command line, compare its checksum, put it in dest."""
    room, dest = Path(room), Path(dest)
    dest.mkdir(parents=True, exist_ok=True)
    target = system_of(system, machine)
    tag = tag_of(version)
    sums = sums_text(tag, room)
    if not tag:
        tag = tag_from_sums(sums, target)
    name = binary_name(tag, target)
    downloaded = fetch(download_url(tag, name), room / name)
    verify(downloaded, sums, name)
    program = dest / ("spool.exe" if "windows" in target else "spool")
    shutil.copy2(downloaded, program)
    program.chmod(program.stat().st_mode | stat.S_IEXEC)
    started = subprocess.run(
        [str(program), "--version"],
        check=False,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        encoding="utf-8",
        timeout=30,
    )
    if started.returncode:
        fail("This system cannot run the download.")
    return program, tag, started.stdout.strip()


def short(text):
    return hashlib.sha256(text.encode()).hexdigest()[:12] if text else "all"


def fork_pr(event, head, repo):
    return event in ("pull_request", "pull_request_target") and bool(head) and head != repo


def cache_keys(os_name, arch, part, only, except_, version, sha, attempt, job=""):
    """`job` is everything that makes this job another one than those beside it: its name,
    its row of the matrix and the image it runs on. What passed in one of them says nothing
    about the others, whose tools can have other versions that `tools` does not ask for.
    A fork reads these keys too, but its runs save none."""
    part = part or "all"
    base = "-".join(
        [
            "spool-passed",
            "trusted",
            os_name or "os",
            arch or "arch",
            short(job),
            part.replace("/", "-"),
            short(only),
            short(except_),
            version or "latest",
        ]
    )
    return f"{base}-{sha}-{attempt}", [f"{base}-{sha}-", f"{base}-"]


def memory_dir():
    root = env("RUNNER_TEMP") or env("TMPDIR") or env("TEMP") or env("TMP")
    if not root:
        fail("The runner has no temporary folder.")
    memory = Path(root) / "spool-checks"
    (memory / "passed").mkdir(parents=True, exist_ok=True)
    return memory


def check_args(part, only, except_, memory, since=""):
    args = ["check", "--json", "--memory", str(memory)]
    if part:
        args.extend(["--part", part])
    if only:
        args.extend(["--only", only])
    if except_:
        args.extend(["--except", except_])
    if since:
        args.extend(["--since", since])
    return args


def parse_report(text):
    text = text.strip()
    if not text:
        return None
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        start, end = text.find("{"), text.rfind("}")
        if start >= 0 and end > start:
            try:
                return json.loads(text[start : end + 1])
            except json.JSONDecodeError:
                return None
        return None


def measured(value):
    """A number the run measured. Anything else is left out."""
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    return value


# GitHub takes 1 MiB from a step, and nothing of what is longer.
SUMMARY = 900_000
# So much of one check is enough to see why it failed.
END = 20_000


def ending(item):
    """The last lines of a check that failed, for a person to read."""
    end = (item.get("end") or "").rstrip()
    if not end and item.get("log"):
        log = Path(item["log"])
        if log.is_file():
            text = log.read_text(encoding="utf-8", errors="replace")
            end = "\n".join(text.splitlines()[-30:])
    lines = [line if len(line) <= 1000 else line[:1000] + " …" for line in end.splitlines()]
    return "\n".join(lines)[-END:] or "The log is empty."


def summary_of(report, elapsed, error=""):
    lines = ["## Checks", ""]
    seconds = measured(report.get("seconds") if report else None)
    if seconds is None:
        seconds = measured(elapsed)
    if report:
        ran = report.get("ran", 0)
        known = report.get("known", 0)
        lines.append(f"Ran {ran}. Already known: {known}.")
        if seconds is not None:
            lines.append(f"{seconds} s.")
        failed, unsteady = report.get("failed") or [], report.get("unsteady") or []
        room = SUMMARY
        for title, items in (("Failed:", failed), ("Failed first and passed on the second try:", unsteady)):
            if items:
                lines.extend(["", title])
            for item in items:
                end = "\n".join("    " + line for line in ending(item).splitlines())
                room -= len(end.encode()) + 200
                lines.extend(["", f"### {item.get('id', 'check')}", "", end if room > 0 else "    Its end is in the log of this step."])
    else:
        lines.append("The checks did not finish.")
        if seconds is not None:
            lines.append(f"{seconds} s.")
        if error:
            lines.extend(["", "    " + error.strip().splitlines()[-1]])
    lines.append("")
    return "\n".join(lines)


def write_summary(text):
    path = os.environ.get("GITHUB_STEP_SUMMARY")
    if path:
        with open(path, "a", encoding="utf-8") as out:
            out.write(text)
    else:
        sys.stdout.write(text)


def trusting(folder, memory):
    """In a job with `container:` the checkout belongs to another user, and then Git reads
    it only for somebody who trusts it. This says so to the Git of this step alone."""
    if not folder or not hasattr(os, "geteuid") or not os.path.isdir(folder) or os.stat(folder).st_uid == os.geteuid():
        return None
    own = [env("GIT_CONFIG_GLOBAL")] if env("GIT_CONFIG_GLOBAL") else [
        os.path.join(env("XDG_CONFIG_HOME") or os.path.join(env("HOME"), ".config"), "git", "config"),
        os.path.join(env("HOME"), ".gitconfig"),
    ]
    quoted = lambda text: json.dumps(text, ensure_ascii=False)
    settings = Path(memory) / "gitconfig"
    settings.write_text(
        "".join(f"[include]\n\tpath = {quoted(path)}\n" for path in own) + f"[safe]\n\tdirectory = {quoted(folder)}\n",
        encoding="utf-8",
    )
    return {**os.environ, "GIT_CONFIG_GLOBAL": str(settings)}


def tell(report):
    """The reason of each failure, where people look first. A log can hold anything, so
    GitHub is told to take no line of it for a command."""
    failed = (report or {}).get("failed") or []
    if not failed:
        return
    word = secrets.token_hex(16)
    print(f"::stop-commands::{word}")
    for item in failed:
        print(f"\n{item.get('id', 'check')} failed:\n")
        print("\n".join("  " + line for line in ending(item).splitlines()))
    print(f"\n::{word}::", flush=True)


def run_check(program, part, only, except_, since=""):
    memory = memory_dir()
    began, error = time.monotonic(), []
    done = subprocess.Popen(
        [str(program), *check_args(part, only, except_, memory, since)],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        encoding="utf-8",
        errors="replace",
        env=trusting(env("GITHUB_WORKSPACE"), memory),
    )

    def follow():
        # A person who watches the run sees each check as it ends.
        for line in done.stderr:
            error.append(line)
            sys.stderr.write(line)
            sys.stderr.flush()

    beside = threading.Thread(target=follow, daemon=True)
    beside.start()
    said = done.stdout.read()
    code = done.wait()
    beside.join()
    elapsed = round(time.monotonic() - began, 1)
    report = parse_report(said)
    error = ("".join(error) or said).strip()
    Path(memory / "report.json").write_text(
        json.dumps(report) if report else "", encoding="utf-8"
    )
    Path(memory / "elapsed").write_text(str(elapsed), encoding="utf-8")
    Path(memory / "error").write_text(error, encoding="utf-8")
    if said and not report:
        sys.stdout.write(said)
    tell(report)
    return code, report, elapsed, error


def cmd_prepare():
    part, only, except_, version = validate(
        env("INPUT_PART"), env("INPUT_ONLY"), env("INPUT_EXCEPT"), env("INPUT_VERSION")
    )
    write_output("part", part)
    write_output("only", only)
    write_output("except", except_)
    write_output("version", version)
    since_of(env("INPUT_SINCE"))
    memory_dir()


def cmd_install():
    room = Path(env("RUNNER_TEMP") or ".") / "spool-download"
    dest = Path(env("RUNNER_TEMP") or ".") / "spool-bin"
    if room.exists():
        shutil.rmtree(room)
    room.mkdir(parents=True)
    program, tag, version = install(room, dest, env("INPUT_VERSION") or env("VERSION"))
    write_path(str(dest))
    write_output("tag", tag)
    write_output("program", str(program))
    print(version or tag)


def cmd_plan():
    part, only, except_, version = validate(
        env("INPUT_PART"), env("INPUT_ONLY"), env("INPUT_EXCEPT"), env("INPUT_VERSION")
    )
    installed = env("INSTALLED_TAG") or version or "latest"
    fork = fork_pr(env("EVENT_NAME"), env("HEAD_REPO"), env("REPOSITORY"))
    key, restore = cache_keys(
        env("RUNNER_OS") or platform.system(),
        env("RUNNER_ARCH") or platform.machine(),
        part,
        only,
        except_,
        installed,
        env("SHA") or "sha",
        env("ATTEMPT") or "1",
        # The matrix comes as JSON, and "null" without one. GitHub's images name themselves.
        "\n".join([env("JOB"), env("MATRIX"), env("ImageOS")]).strip(),
    )
    write_output("cache-key", key)
    write_output("restore-keys", "\n".join(restore))
    write_output("fork", "true" if fork else "false")
    memory_dir()


def cmd_check():
    program = env("SPOOL") or shutil.which("spool")
    if not program:
        fail("spool is not on the path.")
    part, only, except_, _ = validate(
        env("INPUT_PART"), env("INPUT_ONLY"), env("INPUT_EXCEPT"), env("INPUT_VERSION")
    )
    code, _, _, _ = run_check(program, part, only, except_, since_of(env("INPUT_SINCE")))
    raise SystemExit(code)


def cmd_summary():
    memory = memory_dir()
    report = parse_report((memory / "report.json").read_text(encoding="utf-8")) if (memory / "report.json").is_file() else None
    elapsed = None
    if (memory / "elapsed").is_file():
        try:
            elapsed = float((memory / "elapsed").read_text(encoding="utf-8"))
        except ValueError:
            elapsed = None
    error = (memory / "error").read_text(encoding="utf-8") if (memory / "error").is_file() else ""
    write_summary(summary_of(report, elapsed, error))


def main(argv):
    if len(argv) != 2 or argv[1] not in {"prepare", "install", "plan", "check", "summary"}:
        fail("Use prepare, install, plan, check or summary.")
    {
        "prepare": cmd_prepare,
        "install": cmd_install,
        "plan": cmd_plan,
        "check": cmd_check,
        "summary": cmd_summary,
    }[argv[1]]()


if __name__ == "__main__":
    try:
        main(sys.argv)
    except ActionError as error:
        print(error, file=sys.stderr)
        raise SystemExit(1)
