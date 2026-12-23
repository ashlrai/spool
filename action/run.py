#!/usr/bin/env python3
"""Helpers for the GitHub Action: install a release, plan the cache, run checks."""

from __future__ import annotations

import hashlib
import json
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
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


def cache_keys(fork, os_name, arch, part, only, except_, version, sha, attempt):
    """Trusted runs never restore a key that a fork pull request can write."""
    scope = "fork" if fork else "trusted"
    part = part or "all"
    base = "-".join(
        [
            "spool-passed",
            scope,
            os_name or "os",
            arch or "arch",
            part.replace("/", "-"),
            short(only),
            short(except_),
            version or "latest",
        ]
    )
    key = f"{base}-{sha}-{attempt}"
    restore = [f"{base}-{sha}-", f"{base}-"]
    if fork:
        trusted = base.replace("spool-passed-fork-", "spool-passed-trusted-", 1)
        restore.extend([f"{trusted}-{sha}-", f"{trusted}-"])
    return key, restore


def memory_dir():
    root = env("RUNNER_TEMP") or env("TMPDIR") or env("TEMP") or env("TMP")
    if not root:
        fail("The runner has no temporary folder.")
    memory = Path(root) / "spool-checks"
    (memory / "passed").mkdir(parents=True, exist_ok=True)
    return memory


def check_args(part, only, except_, memory):
    args = ["check", "--json", "--memory", str(memory)]
    if part:
        args.extend(["--part", part])
    if only:
        args.extend(["--only", only])
    if except_:
        args.extend(["--except", except_])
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
        failed = report.get("failed") or []
        if failed:
            lines.extend(["", "Failed:"])
            for item in failed:
                lines.extend(["", f"### {item.get('id', 'check')}", ""])
                end = (item.get("end") or "").rstrip()
                if not end and item.get("log"):
                    log = Path(item["log"])
                    if log.is_file():
                        text = log.read_text(encoding="utf-8", errors="replace")
                        end = "\n".join(text.splitlines()[-30:])
                if end:
                    lines.extend(["    " + line for line in end.splitlines()])
                else:
                    lines.append("    The log is empty.")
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


def plain_windows(path):
    """Git for Windows cannot open the \\\\?\\ path that canonicalize returns."""
    if path.startswith("\\\\?\\UNC\\"):
        return "\\\\" + path[8:]
    if path.startswith("\\\\?\\") and len(path) >= 6 and path[5] == ":":
        return path[4:]
    if path.startswith("//?/UNC/"):
        return "//" + path[8:]
    if path.startswith("//?/") and len(path) >= 6 and path[5] == ":":
        return path[4:]
    return path


# The released command line still hands Git those paths. This wrapper writes
# the plain spelling, then calls the Git that was already on the path.
GIT_WRAPPER = r"""
using System;
using System.Diagnostics;
using System.IO;
using System.Text;

class SpoolGit {
    static string Plain(string path) {
        if (string.IsNullOrEmpty(path)) return path;
        if (path.StartsWith(@"\\?\UNC\", StringComparison.OrdinalIgnoreCase))
            return @"\\" + path.Substring(8);
        if (path.StartsWith(@"\\?\") && path.Length >= 6 && path[5] == ':')
            return path.Substring(4);
        if (path.StartsWith("//?/UNC/", StringComparison.OrdinalIgnoreCase))
            return "//" + path.Substring(8);
        if (path.StartsWith("//?/") && path.Length >= 6 && path[5] == ':')
            return path.Substring(4);
        return path;
    }

    static string PlainList(string value) {
        if (string.IsNullOrEmpty(value)) return value;
        string[] parts = value.Split(';');
        for (int i = 0; i < parts.Length; i++) parts[i] = Plain(parts[i]);
        return string.Join(";", parts);
    }

    static string Quote(string arg) {
        if (arg.Length > 0 && arg.IndexOfAny(new char[] { ' ', '\t', '"' }) < 0)
            return arg;
        StringBuilder text = new StringBuilder("\"");
        int slash = 0;
        foreach (char c in arg) {
            if (c == '\\') { slash++; continue; }
            if (c == '"') {
                text.Append('\\', slash * 2 + 1);
                text.Append('"');
            } else {
                text.Append('\\', slash);
                text.Append(c);
            }
            slash = 0;
        }
        text.Append('\\', slash * 2);
        text.Append('"');
        return text.ToString();
    }

    static void Rewrite(string name, bool list) {
        string value = Environment.GetEnvironmentVariable(name);
        if (value != null)
            Environment.SetEnvironmentVariable(name, list ? PlainList(value) : Plain(value));
    }

    static string RealGit() {
        string self = Path.GetDirectoryName(Process.GetCurrentProcess().MainModule.FileName);
        string path = Environment.GetEnvironmentVariable("PATH") ?? "";
        foreach (string dir in path.Split(';')) {
            if (dir.Length == 0) continue;
            string full;
            try { full = Path.GetFullPath(dir); } catch (Exception) { continue; }
            if (string.Equals(full.TrimEnd('\\'), self.TrimEnd('\\'), StringComparison.OrdinalIgnoreCase))
                continue;
            string candidate = Path.Combine(full, "git.exe");
            if (File.Exists(candidate)) return candidate;
        }
        return null;
    }

    static int Main(string[] args) {
        string real = RealGit();
        if (string.IsNullOrEmpty(real)) return 127;
        Rewrite("GIT_INDEX_FILE", false);
        Rewrite("GIT_OBJECT_DIRECTORY", false);
        Rewrite("GIT_DIR", false);
        Rewrite("GIT_WORK_TREE", false);
        Rewrite("GIT_COMMON_DIR", false);
        Rewrite("GIT_ALTERNATE_OBJECT_DIRECTORIES", true);
        StringBuilder line = new StringBuilder();
        for (int i = 0; i < args.Length; i++) {
            if (i > 0) line.Append(' ');
            line.Append(Quote(Plain(args[i])));
        }
        ProcessStartInfo start = new ProcessStartInfo(real, line.ToString());
        start.UseShellExecute = false;
        Process child = Process.Start(start);
        child.WaitForExit();
        return child.ExitCode;
    }
}
"""


def compiler():
    roots = [
        Path(os.environ.get("SystemRoot", r"C:\Windows"))
        / "Microsoft.NET"
        / "Framework64"
        / "v4.0.30319"
        / "csc.exe",
        Path(os.environ.get("SystemRoot", r"C:\Windows"))
        / "Microsoft.NET"
        / "Framework"
        / "v4.0.30319"
        / "csc.exe",
    ]
    for path in roots:
        if path.is_file():
            return path
    fail("Windows needs the C# compiler to run Git.")


def ready_git():
    """Released spool 0.1.10 gives Git a path Windows Git cannot open."""
    if os.name != "nt":
        return
    real = shutil.which("git")
    if not real:
        fail("Git is not on the path.")
    folder = Path(env("RUNNER_TEMP") or env("TEMP") or ".") / "spool-git"
    folder.mkdir(parents=True, exist_ok=True)
    source = folder / "git.cs"
    program = folder / "git.exe"
    source.write_text(GIT_WRAPPER, encoding="utf-8")
    built = subprocess.run(
        [str(compiler()), "/nologo", "/out:" + str(program), str(source)],
        check=False,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        encoding="utf-8",
    )
    if built.returncode or not program.is_file():
        fail((built.stderr or built.stdout or "The Git wrapper did not compile.").strip())
    os.environ["PATH"] = str(folder) + os.pathsep + os.environ.get("PATH", "")


def run_check(program, part, only, except_):
    memory = memory_dir()
    ready_git()
    began = time.monotonic()
    done = subprocess.run(
        [str(program), *check_args(part, only, except_, memory)],
        check=False,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        encoding="utf-8",
    )
    elapsed = round(time.monotonic() - began, 1)
    report = parse_report(done.stdout)
    error = (done.stderr or done.stdout or "").strip()
    Path(memory / "report.json").write_text(
        json.dumps(report) if report else "", encoding="utf-8"
    )
    Path(memory / "elapsed").write_text(str(elapsed), encoding="utf-8")
    Path(memory / "error").write_text(error, encoding="utf-8")
    if done.stderr:
        sys.stderr.write(done.stderr)
    if done.stdout and not report:
        sys.stdout.write(done.stdout)
    return done.returncode, report, elapsed, error


def cmd_prepare():
    part, only, except_, version = validate(
        env("INPUT_PART"), env("INPUT_ONLY"), env("INPUT_EXCEPT"), env("INPUT_VERSION")
    )
    write_output("part", part)
    write_output("only", only)
    write_output("except", except_)
    write_output("version", version)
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
        fork,
        env("RUNNER_OS") or platform.system(),
        env("RUNNER_ARCH") or platform.machine(),
        part,
        only,
        except_,
        installed,
        env("SHA") or "sha",
        env("ATTEMPT") or "1",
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
    code, _, _, _ = run_check(program, part, only, except_)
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
