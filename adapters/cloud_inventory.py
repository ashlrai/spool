#!/usr/bin/env python3
"""Discover advertised CLI capabilities without starting a session.

This standalone reader is also shipped over stdin to an approved Spool host.
Only normalized feature IDs, versions and an optional local count leave it.
"""

from concurrent.futures import TimeoutError as FutureTimeout
from contextlib import suppress
import errno
from functools import lru_cache
import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys
import tempfile
import time


if not globals().get("READY"):
    import runpy
    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

MAC = sys.platform == "darwin"
DEADLINE = 18
CLEANUP = 3  # Time kept for a late probe to stop its CLI and still report.
MAX_HELP = 96 * 1024
MAX_SESSIONS = 1024
PROBE_ERRORS = (OSError, ValueError, RuntimeError, FutureTimeout, subprocess.SubprocessError)
STDOUT_ERROR = "cloud inventory could not write its report; run it again with an open stdout"
WINDOWS_SUFFIXES = (".exe", ".cmd")
VERSION = r"([0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6})"
NEXT_USAGE = re.compile(r"\n[ \t]*usage:", re.I)
COMMAND_HEADING = re.compile(
    r"(?im)^[^\S\n]*(?:(?:available|additional) )?(?:sub)?commands:[^\S\n]*$"
)
DEVIN_HEADING = re.compile(
    r"(?im)^[^\S\n]*(?:(?:(?:available|additional) )?(?:sub)?commands|sessions):[^\S\n]*$"
)
IDENTITIES = {
    "codex": rf"codex-cli {VERSION}",
    "claude": rf"{VERSION} \(Claude Code\)",
    "devin": rf"devin {VERSION}(?: \([0-9a-f]{{5,40}}\))?",
    "grok": rf"grok {VERSION}(?: \([0-9a-f]{{5,40}}\))?(?: \[[a-z]+\])?",
}
def local_path(path):
    return path.is_absolute() and not str(path).startswith(("\\\\", "//"))


# Exclude relative, empty and double-slash entries even on Windows, where
# which() can otherwise resolve a file from the current checkout before PATH.
SEARCH = tuple(p for p in map(Path, dict.fromkeys(os.environ.get("PATH", "").split(os.pathsep)))
               if local_path(p) and (not WINDOWS or re.fullmatch(r"[A-Za-z]:", p.drive)))


@lru_cache(maxsize=1)
def search_entries(entries):
    return tuple(dict.fromkeys(entries))


@lru_cache(maxsize=1)
def search_path(entries):
    return os.pathsep.join(map(str, search_entries(entries)))


@lru_cache(maxsize=None)
def folder_entries(folder, windows):
    try:
        names = os.listdir(folder)
    except (FileNotFoundError, NotADirectoryError):
        return frozenset()
    except OSError:
        return None
    if windows:
        fold = str.casefold
        return frozenset(fold(name) for name in names
                         if fold(name[-4:]) in WINDOWS_SUFFIXES)
    return frozenset(names)


@lru_cache(maxsize=1)
def sandbox_exec(is_file):
    try:
        return is_file(Path("/usr/bin/sandbox-exec"))
    except OSError:
        return False


@lru_cache(maxsize=1)
def home_dir(home, env_home, userprofile):
    return home()


def user_home():
    return home_dir(Path.home, os.environ.get("HOME"), os.environ.get("USERPROFILE"))


class Invalid(Exception):
    """A command returned something outside the advertised protocol."""


def require(ok):
    if not ok:
        raise Invalid()


def executable(name):
    return executable_in(name, SEARCH, WINDOWS)


@lru_cache(maxsize=16)
def executable_in(name, entries, windows):
    suffixes = WINDOWS_SUFFIXES if windows else ("",)
    filenames = []
    for suffix in suffixes:
        filename = name + suffix
        key = filename.casefold() if windows else filename
        filenames.append((filename, key))
    for parent in search_entries(entries):
        names = folder_entries(parent, windows)
        if names is not None and not names:
            continue
        for filename, key in filenames:
            if names is not None and key not in names:
                continue
            try:
                candidate = parent / filename
                if candidate.is_file() and os.access(candidate, os.X_OK) and local_path(candidate.resolve()):
                    return candidate
            except OSError:
                continue  # An unreadable PATH entry must not hide later ones.
    return None


@lru_cache(maxsize=16)
def present(path):
    try:
        return path.is_file()
    except OSError:
        return False  # An unreadable app folder must not lose the report.


def computer_use():
    # Presence checks only. Never start an app, query its windows or inspect
    # a profile, model, integration, OS grant or screen for evidence.
    freefall = executable("freefall") is not None
    noca = executable("noca") is not None
    chatgpt = False
    if MAC:
        roots = [Path("/Applications")]
        try:
            home = user_home()
            if local_path(home):
                roots.append(home / "Applications")
        except (OSError, RuntimeError, KeyError):
            pass

        def installed(name):
            return any(present(parent / (name + ".app") / "Contents/Info.plist")
                       for parent in roots)
        freefall = freefall or installed("Freefall")
        chatgpt = installed("ChatGPT")
    elif WINDOWS:
        local = Path(os.environ.get("LOCALAPPDATA", ""))
        chatgpt = executable("ChatGPT") is not None or (local_path(local) and any(
            present(local / name) for name in
            ("Microsoft/WindowsApps/ChatGPT.exe", "Programs/ChatGPT/ChatGPT.exe")))
    return {"freefall": freefall, "noca": noca, "chatgpt_desktop": chatgpt}




@lru_cache(maxsize=1)
def validated_system_root(value):
    root = Path(value)
    return root if root.is_absolute() and re.fullmatch(r"[A-Za-z]:", root.drive) else None


def system_root():
    return validated_system_root(os.environ.get("SystemRoot", ""))


@lru_cache(maxsize=8)
def environment(folder):
    # A tool's starts share one disposable folder: build its settings once.
    # Copy the shared mapping to add to it; never write into it.
    home = str(folder)
    clean = dict.fromkeys(
        "HOME USERPROFILE TMPDIR TMP TEMP APPDATA LOCALAPPDATA XDG_CONFIG_HOME"
        " XDG_CACHE_HOME XDG_DATA_HOME CODEX_HOME CLAUDE_CONFIG_DIR".split(), home)
    if WINDOWS and system_root():
        clean["SystemRoot"] = os.environ["SystemRoot"]
    clean.update(PATH=search_path(SEARCH), LANG="C", CI="true", NO_COLOR="1",
                 DISABLE_AUTOUPDATER="1", DISABLE_UPDATES="1", DISABLE_TELEMETRY="1",
                 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
    return clean


def run(exe, args, cwd, deadline, *, limit=MAX_HELP, profile=None, wait=4):
    until = min(deadline, time.monotonic() + wait)
    if until <= time.monotonic():
        raise TimeoutError()
    cwd = Path(cwd)
    require(local_path(cwd))
    env = environment(cwd)
    if profile is not None:
        # Only the supported active-session metadata command needs the
        # operator's default Claude directory. HOME and cwd stay disposable.
        require(args == ["agents", "--json", "--setting-sources", ""])
        profile = Path(profile)
        require(local_path(profile))
        profile = profile.resolve(strict=True)
        require(local_path(profile) and profile.is_dir())
        env = {**env, "CLAUDE_CONFIG_DIR": str(profile)}
    argv = [str(exe), *args]
    if MAC and sandbox_exec(Path.is_file):
        work = cwd.resolve(strict=True)
        require(local_path(work))
        rule = ("(version 1) (allow default) (deny network*)"
                " (deny file-write*)"
                ' (allow file-write* (subpath (param "WORK")) (literal "/dev/null"))')
        options = ["-D", "WORK=" + str(work)]
        if profile:
            rule += ' (deny file-write* (subpath (param "PROFILE")))'
            options += ["-D", "PROFILE=" + str(profile)]
        argv = ["/usr/bin/sandbox-exec", *options, "-p", rule, *argv]
    elif MAC:
        require(profile is None)
    # An earlier CLI call may have replaced its disposable home with a symlink.
    require(stat.S_ISDIR(os.lstat(cwd).st_mode))
    if until <= time.monotonic():
        raise TimeoutError()
    child = subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             start_new_session=not WINDOWS,
                             creationflags=subprocess.CREATE_NO_WINDOW if WINDOWS else 0)

    def read():
        with child.stdout as stream:
            return stream.read(limit + 1)

    killed = False
    try:
        body = background(read).result(timeout=max(0, until - time.monotonic()))
        require(len(body) <= limit)
        if child.wait(timeout=max(0, until - time.monotonic())):
            raise OSError()
        require(body)
        return body if profile is not None else body.decode("utf8")
    except Exception:
        if child.returncode is None:
            with suppress(OSError, subprocess.TimeoutExpired):
                if WINDOWS:
                    # kill() alone ends a shim's cmd.exe but not its node child.
                    taskkill = (system_root() or Path(r"C:\Windows")) / "System32/taskkill.exe"
                    try:
                        subprocess.run([str(taskkill), "/T", "/F", "/PID", str(child.pid)],
                                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                       stderr=subprocess.DEVNULL, env=environment(cwd),
                                       timeout=2, check=False,
                                       creationflags=subprocess.CREATE_NO_WINDOW)
                    finally:
                        child.kill()
                else:
                    killed = True
                    os.killpg(child.pid, signal.SIGKILL)
            with suppress(OSError, subprocess.TimeoutExpired):
                child.wait(timeout=0.3)
        raise
    finally:
        if not WINDOWS and not killed:
            # A CLI that already exited can leave a helper in its group.
            with suppress(OSError):
                os.killpg(child.pid, signal.SIGKILL)


def help_fields(text, usage):
    tool, *rest = usage.split()
    head = re.escape(tool) + (r"(?:\.(?:exe|cmd))?" if WINDOWS else "")
    tail = "".join(r"[ \t]+" + re.escape(command) for command in rest)
    if "\x1b" in text:
        text = re.sub(r"\x1b\[[0-9;]*m", "", text)
    match = re.search(r"(?im)^[ \t]*usage:\s*" + head + tail + r"(?=[ \t]|\r(?=\n)|$)", text)
    require(match)
    following = NEXT_USAGE.search(text, match.end())
    end = following.start() if following else len(text)
    if following and text[end - 1] == "\r":
        end -= 1
    plain = text[match.start():end].replace("\r\n", "\n")
    flags = set()
    if "--" in plain:
        skip_indent = None
        for block in re.split(r"(?m)\n(?=[ \t]*[A-Za-z][^:\n]*:[ \t]*$)", plain):
            indent = re.match(r"[ \t]*", block).end()
            if skip_indent is not None and indent > skip_indent:
                continue  # Indented captions belong to the skipped section.
            skip = re.match(r"[^:\n]*\b(unsupported|removed|examples?)\b", block, re.I)
            skip_indent = indent if skip else None
            if skip or "--" not in block:
                continue
            flags.update(re.findall(r"(?m)^[ \t]{1,8}(?:-[A-Za-z],[ \t]*)?--([a-z][a-z0-9-]*)(?=[\s=<\[,]|$)", block))
    commands, section = set(), False
    first = (DEVIN_HEADING if usage == "devin" else COMMAND_HEADING).search(plain)
    for line in plain[first.start():].splitlines() if first else ():
        if not line or line.isspace():
            section = False
        elif not line[0].isspace() or (not section and line.rstrip().endswith(":")):
            # A list of "Unsupported Commands:" must never trigger a probe.
            heading = line.strip().lower()
            section = (heading in ("commands:", "subcommands:",
                                   "available commands:", "available subcommands:",
                                   "additional commands:", "additional subcommands:")
                       or (usage == "devin" and heading == "sessions:"))
        elif section and not line[:5].isspace():
            match = re.match(r"^[ \t]{1,4}((?:[a-z][a-z0-9-]*,\s*)*[a-z][a-z0-9-]*)"
                             r"(?=\t|\s{2,}|\s+[\[<]|$)", line, re.I)
            if match:
                commands.update(name.strip().lower() for name in match[1].split(","))
            elif line.rstrip().endswith(":"):
                section = False
    return flags, commands


def active_count(body):
    if isinstance(body, str):
        body = body.encode("utf-8")
    rows = decode_object(body, 256 * 1024, lambda: require(False), object_only=False)
    require(isinstance(rows, list) and len(rows) <= MAX_SESSIONS)
    seen = set()
    for row in rows:
        require(isinstance(row, dict)
                and type(started := row.get("startedAt")) is int and started > 0
                and isinstance(cwd := row.get("cwd"), str) and cwd
                and not any(key in row for key in ("cloud", "remote", "cloudSessionId")))
        kind = row.get("kind")
        if kind == "interactive":
            key = row.get("pid")
            require(type(key) is int and key > 0 and row.get("status") in ("busy", "waiting", "idle"))
        else:
            key = row.get("id")
            require(kind == "background" and row.get("state") in ("working", "blocked")
                    and isinstance(key, str) and key)
        seen.add(key)
    require(len(seen) == len(rows))
    return len(rows)


def empty(state):
    return {"state": state, "cli_version": None, "local": False, "cloud": False,
            "evidence": [], "active_local": None}


def is_directory_or_symlink(path):
    return stat.S_IFMT(path.lstat().st_mode) in (stat.S_IFDIR, stat.S_IFLNK)


def inspect(tool, exe, folder, deadline):
    prefix = ["--no-auto-update"] if tool == "grok" else []
    # The first start after an install or reboot can be slow; later ones are not.
    version = run(exe, [*prefix, "--version"], folder, deadline, limit=512, wait=DEADLINE).strip()
    identity = re.fullmatch(IDENTITIES[tool], version)
    require(identity)
    version = identity[1]

    def help_for(*commands):
        args = [*prefix, *commands, "--help"]
        return help_fields(run(exe, args, folder, deadline), " ".join((tool, *commands)))

    flags, commands = help_for()

    def optional(*path):
        # Never request nested help for a command the top-level help omits.
        with suppress(Invalid, *PROBE_ERRORS):
            if path[0] in commands:
                return (*help_for(*path), True)
        return set(), set(), False

    evidence = []
    active = None

    def record(found, feature):
        if found:
            evidence.append(feature)
        return found

    if tool == "codex":
        command_flags, _, answered = optional("exec")
        local = record(answered, "codex_exec")
        cloud = record("cloud" in command_flags, "codex_exec_cloud")
        record(cloud and "env" in command_flags, "codex_env")
        record("json" in command_flags, "codex_json")
        record("output-last-message" in command_flags, "codex_output_last_message")
        cloud |= record("cloud" in optional("agents")[0], "codex_agents_cloud")
        cloud |= record("exec" in optional("cloud")[1], "codex_cloud_legacy")
    elif tool == "claude":
        local = record("print" in flags, "claude_print")
        cloud = record("cloud" in flags, "claude_cloud")
        record("environment" in flags, "claude_environment")
        record("remote-control" in flags or "remote-control" in commands, "claude_remote_control")
        agent_flags = optional("agents")[0]
        if record("json" in agent_flags, "claude_agents_json") and "setting-sources" in agent_flags:
            with suppress(Invalid, KeyError, *PROBE_ERRORS):
                profile = user_home() / ".claude"
                if local_path(profile) and is_directory_or_symlink(profile):
                    body = run(exe, ["agents", "--json", "--setting-sources", ""], folder, deadline,
                               limit=256 * 1024, profile=profile)
                    active = active_count(body)
    elif tool == "devin":
        local = record("print" in flags, "devin_print")
        cloud = record("cloud" in flags, "devin_cloud")
        if record("drs" in optional("cloud")[1], "devin_drs"):
            record("blueprint-list" in optional("cloud", "drs")[1], "devin_blueprints")
    else:
        local = record("single" in flags, "grok_single")
        # Older versions treat unrecognized words as prompt text. Only
        # request nested help when the command table explicitly lists cloud.
        cloud = record(int(version.split(".")[0]) >= 2
                       and "send" in optional("cloud")[1], "grok_cloud")
    return {"state": "ok", "cli_version": version, "local": local, "cloud": cloud,
            "evidence": sorted(evidence), "active_local": active}


def probe(tool, deadline):
    try:
        exe = executable(tool)
        if exe is None:
            return empty("missing")
        tmp = tempfile.TemporaryDirectory(prefix="spool-cloud-")
        try:
            return inspect(tool, exe, Path(tmp.name).resolve(), deadline)
        finally:
            # A CLI's leftover child must not lose the result.
            with suppress(OSError, RecursionError):
                tmp.cleanup()
    except (Invalid, UnicodeError):
        return empty("unrecognized")
    except PROBE_ERRORS:
        return empty("failed")


def report():
    deadline = time.monotonic() + DEADLINE
    work = {}
    for tool in IDENTITIES:
        try:
            work[tool] = background(probe, tool, deadline - CLEANUP)
        except Exception:
            work[tool] = None
    providers = {}
    for tool, task in work.items():
        try:
            providers[tool] = task.result(timeout=max(0, deadline - time.monotonic()))
        except Exception:
            providers[tool] = empty("failed")
    return {"version": 1, "observed_at": int(time.time()), "providers": providers,
            "computer_use": computer_use()}


def check_stdout():
    try:
        closed = sys.stdout is None or getattr(sys.stdout, "closed", False) is True
    except ValueError:  # A detached text stream has no buffer to check.
        closed = True
    if closed:
        sys.exit(STDOUT_ERROR)
    writable = getattr(sys.stdout, "writable", None)
    if callable(writable) and not writable():
        sys.exit("cloud inventory could not write its report because stdout is read-only. "
                 "Redirect stdout to a writable file and run it again.")


def write_report(data):
    check_stdout()
    message = STDOUT_ERROR
    terminal = False
    pipe = False
    with suppress(AttributeError, OSError, ValueError):
        terminal = sys.stdout.isatty()
    if WINDOWS:
        with suppress(AttributeError, OSError, TypeError, ValueError):
            pipe = stat.S_ISFIFO(os.fstat(sys.stdout.fileno()).st_mode)
    output = json.dumps(data, separators=(",", ":"))
    try:
        print(output)
        sys.stdout.flush()
    except (OSError, ValueError, TypeError) as error:
        reason = None
        if isinstance(error, ValueError):
            pass
        elif isinstance(error, TypeError):
            reason = "stdout does not accept text. Redirect stdout to a terminal or a file"
        elif error.errno == errno.ENOSPC:
            reason = "the disk is full. Free space or redirect stdout to another disk"
        elif hasattr(errno, "EDQUOT") and error.errno == errno.EDQUOT:
            reason = "the disk quota was exceeded. Free space or redirect stdout to another disk"
        elif error.errno == errno.EFBIG:
            reason = "the file size limit was reached. Raise the limit or redirect stdout to a new file"
        elif error.errno == errno.EROFS:
            reason = "the file system is read-only. Redirect stdout to a writable disk"
        elif isinstance(error, PermissionError):
            reason = "writing to stdout was denied. Redirect stdout to a writable file"
        elif isinstance(error, BlockingIOError):
            reason = "stdout would block. Let the reader catch up or redirect stdout to a file"
        elif not WINDOWS and error.errno == errno.EIO and terminal:
            reason = "writing to the terminal failed. Redirect stdout to a file"
        # Windows can report a closed pipe as an invalid argument on flush.
        elif (not isinstance(error, ConnectionError) and error.errno != errno.EBADF
                and not (WINDOWS and pipe and error.errno == errno.EINVAL)):
            raise
        if reason:
            message = f"cloud inventory could not write its report because {reason} and run it again."
        with suppress(AttributeError, OSError, ValueError):
            fd = sys.stdout.fileno()
            devnull = os.open(os.devnull, os.O_WRONLY)
            try:
                os.dup2(devnull, fd)
            finally:
                if devnull != fd:
                    os.close(devnull)
        sys.exit(message)


if __name__ == "__main__":
    if len(sys.argv) != 1:
        sys.exit("cloud inventory takes no arguments; run it again without any")
    check_stdout()
    write_report(report())
