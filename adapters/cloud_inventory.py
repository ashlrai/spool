#!/usr/bin/env python3
"""Discover advertised CLI capabilities without starting a session.

This standalone reader is also shipped over stdin to an approved Spool host.
Only normalized feature IDs, versions and an optional local count leave it.
"""

from concurrent.futures import TimeoutError as FutureTimeout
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
VERSION = r"([0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6})"
IDENTITIES = {
    "codex": rf"codex-cli {VERSION}(?:-[0-9A-Za-z.-]{{1,40}})?",
    "claude": rf"{VERSION} \(Claude Code\)",
    "devin": rf"devin {VERSION}(?: \([0-9a-f]{{5,40}}\))?",
    "grok": rf"grok {VERSION}(?: \([0-9a-f]{{5,40}}\))?",
}
NAMES = frozenset((*IDENTITIES, "freefall", "noca", "chatgpt"))  # All that executable() is asked for.
FAILURES = (OSError, ValueError, RuntimeError, FutureTimeout, subprocess.SubprocessError)


def local_path(path):
    return (path.is_absolute() and "\0" not in str(path)
            and not str(path).startswith(("\\\\", "//"))
            and ".." not in path.parts)


# Exclude relative, empty and double-slash entries even on Windows, where
# which() can otherwise resolve a file from the current checkout before PATH.
# cmd.exe accepts a quoted PATH entry, and no Windows file name holds a quote.
# A semicolon between quotes belongs to the folder's name.
SEARCH = tuple(p for p in (Path(entry.replace('"', "") if WINDOWS else entry)
                           for entry in (re.findall(r'(?:"[^"]*"|[^;])+', os.environ.get("PATH", ""))
                                         if WINDOWS else os.environ.get("PATH", "").split(os.pathsep)))
               if local_path(p) and (not WINDOWS or re.fullmatch(r"[A-Za-z]:", p.drive)))


@lru_cache(maxsize=1)
def search_entries(entries):
    return tuple(dict.fromkeys(entries))


@lru_cache(maxsize=None)
def folder_entries(folder, windows):
    try:
        found = (name.casefold() for name in os.listdir(folder))
        return frozenset(name for name in found
                         if (name.partition(".")[0] if windows else name) in NAMES)
    except (FileNotFoundError, NotADirectoryError, ValueError):
        return frozenset()
    except OSError:
        return None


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
    if not re.fullmatch(r"[A-Za-z0-9_-]+", name):
        return None
    filenames = (name + ".exe", name + ".cmd") if windows else (name,)
    keys = tuple(filename.casefold() for filename in filenames) if windows else filenames
    for parent in search_entries(entries):
        names = folder_entries(parent, windows)
        for filename, key in zip(filenames, keys):
            if names is not None and key not in names:
                continue
            try:
                candidate = parent / filename
                # cmd.exe interprets metacharacters in a shim's path. Without a space
                # the path is not quoted, and these separators end the command name.
                if windows and filename.endswith(".cmd") and any(
                        char in str(candidate) for char in
                        '&|<>^%!"' + ("" if " " in str(candidate) else ",;=")):
                    continue
                if windows and candidate.is_symlink():
                    continue
                if candidate.is_file() and os.access(candidate, os.X_OK):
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
    return root if local_path(root) and re.fullmatch(r"[A-Za-z]:", root.drive) else None


@lru_cache(maxsize=1)
def system_directory():
    # Windows itself says where it is installed; SystemRoot can be forged.
    try:
        import ctypes
    except (ImportError, OSError):  # An application control policy can block its library.
        return Path(r"C:\Windows\System32")
    buffer = ctypes.create_unicode_buffer(260)
    if hasattr(ctypes, "windll"):
        ctypes.windll.kernel32.GetSystemDirectoryW(buffer, len(buffer))
    return Path(buffer.value or r"C:\Windows\System32")


def environment(folder):
    return environment_for(folder, SEARCH, WINDOWS, os.environ.get("SystemRoot", "")).copy()


@lru_cache(maxsize=8)
def search_path(entries):
    return os.pathsep.join('"' + entry + '"' if os.pathsep in entry else entry
                           for entry in map(str, search_entries(entries)))


@lru_cache(maxsize=8)
def environment_for(folder, entries, windows, root):
    # A tool's starts share one disposable folder: build its settings once.
    # Copy the shared mapping to add to it; never write into it.
    clean = dict.fromkeys(
        "HOME USERPROFILE TMPDIR TMP TEMP APPDATA LOCALAPPDATA XDG_CONFIG_HOME"
        " XDG_CACHE_HOME XDG_DATA_HOME CODEX_HOME CLAUDE_CONFIG_DIR".split(), str(folder))
    if windows and validated_system_root(root):
        clean["SystemRoot"] = str(system_directory().parent)
    clean.update(PATH=search_path(entries),
                 LANG="C", CI="true", NO_COLOR="1",
                 DISABLE_AUTOUPDATER="1", DISABLE_UPDATES="1", DISABLE_TELEMETRY="1",
                 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
    return clean


def run(exe, args, cwd, deadline, *, limit=MAX_HELP, profile=None, wait=4, text=True):
    until = min(deadline, time.monotonic() + wait)
    if until <= time.monotonic():
        raise TimeoutError()
    env = environment_for(cwd, SEARCH, WINDOWS, os.environ.get("SystemRoot", ""))
    if profile is not None:
        # Only the supported active-session metadata command needs the
        # operator's default Claude directory. HOME and cwd stay disposable.
        # Other platforms cannot enforce read-only access to that directory.
        require(MAC and args == ["agents", "--json", "--setting-sources", ""])
        profile = Path(profile)
        require(local_path(profile))
        profile = profile.resolve()
        require(local_path(profile))
        env = {**env, "CLAUDE_CONFIG_DIR": str(profile)}
        require(sandbox_exec(Path.is_file))
    argv = [str(exe), *args]
    if MAC and sandbox_exec(Path.is_file):
        rule = "(version 1) (allow default) (deny network*)"
        options = []
        if profile:
            rule += ' (deny file-write* (subpath (param "PROFILE")))'
            options = ["-D", "PROFILE=" + str(profile)]
        argv = ["/usr/bin/sandbox-exec", *options, "-p", rule, *argv]
    if until <= time.monotonic():
        raise TimeoutError()
    child = subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                             start_new_session=not WINDOWS,
                             creationflags=subprocess.CREATE_NO_WINDOW if WINDOWS else 0)

    def read():
        with child.stdout as stream:
            return stream.read(limit + 1)

    started = killed = False
    try:
        task = background(read)
        started = True
        body = task.result(timeout=max(0, until - time.monotonic()))
        require(len(body) <= limit)
        if child.wait(timeout=max(0, until - time.monotonic())):
            raise OSError()
        require(body)
        return body.decode("utf8") if text else body
    except BaseException:
        if child.returncode is None:
            try:
                if WINDOWS:
                    # kill() alone ends a shim's cmd.exe but not its node child.
                    taskkill = system_directory() / "taskkill.exe"
                    try:
                        subprocess.run([str(taskkill), "/T", "/F", "/PID", str(child.pid)],
                                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                       stderr=subprocess.DEVNULL, timeout=2, check=False,
                                       creationflags=subprocess.CREATE_NO_WINDOW)
                    finally:
                        child.kill()
                else:
                    try:
                        os.killpg(child.pid, signal.SIGKILL)
                        killed = True
                    except OSError:
                        child.kill()
            except (OSError, subprocess.TimeoutExpired):
                pass
            try:
                child.wait(timeout=0.3)
            except (OSError, subprocess.TimeoutExpired):
                pass
        if not started:
            child.stdout.close()
        raise
    finally:
        if not (WINDOWS or killed):
            # A CLI that already exited can leave a helper in its group.
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except OSError:
                pass


@lru_cache(maxsize=16)
def usage_pattern(usage, windows):
    tool, *rest = usage.split(" ", 1)
    head = re.escape(tool) + (r"(?:\.(?:exe|cmd))?" if windows else "")
    tail = re.escape(" " + rest[0]).replace(r"\ ", r"[ \t]+") if rest else ""
    return re.compile(r"(?im)^usage:[ \t]*(?:\n[ \t]*)?" + head + tail + r"(?:\|[a-z0-9-]+)?(?:[ \t]|$)")


def help_fields(text, usage):
    return cached_help_fields(text, usage, WINDOWS)


@lru_cache(maxsize=1)
def cached_help_fields(text, usage, windows):
    plain = re.sub(r"\x1b\[[0-9;:]*m", "", text) if "\x1b" in text else text
    if "\r\n" in plain:
        plain = plain.replace("\r\n", "\n")
    require(not re.search(r"[\x00-\x08\x0b-\x1f\x7f\x85\u2028\u2029]", plain))
    require(usage_pattern(usage, windows).search(plain))
    flags = set(re.findall(r"(?m)^[ \t]{1,8}(?:-[A-Za-z],[ \t]*)*--([a-z][a-z0-9-]*)(?=[\s=<\[,]|$)", plain))
    commands, section = set(), False
    seen = set()
    # Only a page with a table's heading can list commands: do not walk the
    # others, even when an option's description mentions the word.
    named = re.search(r"(?im)^(?=\S).*(?:commands|sessions):[^\S\n]*$", plain)
    for line in plain.splitlines() if named else ():
        if section and (not line or line.isspace()):
            section = not indented  # A blank line under the heading is not the end.
            continue
        indented = line[:1].isspace()
        if line and not line[0].isspace():
            # Cobra and the like qualify the table, e.g. "Available Commands:".
            heading = line.strip()
            section = heading.endswith(":") and (
                heading.rsplit(None, 1)[-1].lower() in ("commands:", "subcommands:")
                or (usage == "devin" and heading.lower() == "sessions:"))
        elif section and not line[:5].isspace() and line not in seen:
            seen.add(line)
            match = re.match(r"^[ \t]{1,4}((?:[a-z][a-z0-9-]*(?:,\s*|\|))*[a-z][a-z0-9-]*)"
                             r"(?=\t|\s{2,}|\s+[\[<]|\s*$)", line, re.I)
            if match:
                commands.update(name.strip().lower() for name in match[1].replace("|", ",").split(","))
    return frozenset(flags), frozenset(commands)


def active_count(body):
    rows = decode_object(body if isinstance(body, bytes) else body.encode("utf-8"),
                         256 * 1024, lambda: require(False), object_only=False)
    require(isinstance(rows, list) and len(rows) <= MAX_SESSIONS)
    seen = set()
    for row in rows:
        require(isinstance(row, dict) and type(row.get("startedAt")) is int and row["startedAt"] > 0
                and isinstance(row.get("cwd"), str) and row["cwd"]
                and not any(key in row for key in ("cloud", "remote", "cloudSessionId")))
        if row.get("kind") == "interactive":
            require(type(row.get("pid")) is int and row["pid"] > 0
                    and row.get("status") in ("busy", "waiting", "idle"))
            key = row["pid"]
        else:
            require(row.get("kind") == "background" and row.get("state") in ("working", "blocked")
                    and isinstance(row.get("id"), str) and row["id"])
            key = row["id"]
        require(key not in seen)
        seen.add(key)
    return len(rows)


def empty(state):
    return {"state": state, "cli_version": None, "local": False, "cloud": False,
            "evidence": [], "active_local": None}


def inspect(tool, exe, folder, deadline):
    prefix = ["--no-auto-update"] if tool == "grok" else []
    # The first start after an install or reboot can be slow; later ones are not.
    version = run(exe, [*prefix, "--version"], folder, deadline, limit=512, wait=DEADLINE).strip()
    identity = re.fullmatch(IDENTITIES[tool], version)
    require(identity)
    version = identity[1]

    def help_for(*commands):
        return help_fields(run(exe, [*prefix, *commands, "--help"], folder, deadline, wait=DEADLINE if not commands else 4), " ".join((tool, *commands)))

    try:
        flags, commands = help_for()
    except (Invalid, UnicodeError):
        return {**empty("unrecognized"), "cli_version": version}
    except FAILURES:
        return {**empty("failed"), "cli_version": version}

    answered = set()

    def optional(*path):
        # Never request nested help for a command the top-level help omits.
        try:
            if path[0] in commands:
                result = help_for(*path)
                answered.add(path)
                return result
        except UnicodeError:
            raise Invalid()
        except (Invalid, *FAILURES):
            pass
        return set(), set()

    evidence = []
    active = None

    def record(found, feature):
        if found:
            evidence.append(feature)
        return found

    if tool == "codex":
        command_flags, _ = optional("exec")
        local = record(("exec",) in answered, "codex_exec")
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
        record("remote-control" in flags | commands, "claude_remote_control")
        agent_flags, _ = optional("agents")
        if record("json" in agent_flags, "claude_agents_json") and "setting-sources" in agent_flags:
            try:
                profile = user_home() / ".claude"
                # On Windows, following a link can sign in to a network share.
                if local_path(profile) and (stat.S_ISDIR(profile.lstat().st_mode)
                                            or not WINDOWS and stat.S_ISDIR(profile.stat().st_mode)):
                    body = run(exe, ["agents", "--json", "--setting-sources", ""], folder, deadline,
                               limit=256 * 1024, profile=profile, text=False)
                    active = active_count(body)
            except (Invalid, KeyError, *FAILURES):
                pass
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
            try:
                tmp.cleanup()
            except (OSError, RecursionError):  # Windows can retry a busy folder without end.
                pass  # A CLI's leftover child must not lose the result.
    except (Invalid, UnicodeError):
        return empty("unrecognized")
    except FAILURES:
        return empty("failed")


def report():
    deadline = time.monotonic() + DEADLINE
    work = {}
    for folder in search_entries(SEARCH):
        folder_entries(folder, WINDOWS)  # Or probes starting together each list it.
    for tool in IDENTITIES:
        try:
            work[tool] = background(probe, tool, deadline - CLEANUP)
        except Exception:
            work[tool] = None
    use = computer_use()
    providers = {}
    for tool, task in work.items():
        try:
            providers[tool] = task.result(timeout=max(0, deadline - time.monotonic()))
        except Exception:
            providers[tool] = empty("failed")
    return {"version": 1, "observed_at": int(time.time()), "providers": providers,
            "computer_use": use}


def write_report(data):
    if sys.stdout is None:
        sys.exit("cloud inventory could not write its report; run it again with an open stdout")
    try:
        print(json.dumps(data, separators=(",", ":")))
        sys.stdout.flush()
    except (OSError, ValueError) as error:
        if isinstance(error, OSError) and error.errno in (
                errno.EACCES, errno.EPERM, errno.EROFS, errno.EFBIG,
                errno.ENOSPC if WINDOWS else errno.EIO, getattr(errno, "ENXIO", errno.ENOSPC),
                errno.ENOSPC, getattr(errno, "EDQUOT", errno.ENOSPC), getattr(errno, "ESTALE", errno.ENOSPC)):
            try:
                sys.stdout.close()  # Or shutdown retries the write and exits with 120.
            except OSError: pass
            if error.errno in (errno.EACCES, errno.EPERM, errno.EROFS):
                sys.exit("cloud inventory could not write its report; choose an output destination you can write to and run it again")
            elif error.errno == getattr(errno, "ESTALE", None):
                sys.exit("cloud inventory could not write its report because the output file handle is stale; reopen the output destination and run it again")
            elif error.errno in (errno.EIO, errno.ENXIO):
                sys.exit("cloud inventory could not write its report because the output device failed or its terminal closed; choose another output destination and run it again")
            elif error.errno == errno.EFBIG:
                sys.exit("cloud inventory could not write its report; choose an output destination with a higher file size limit and run it again")
            elif error.errno == getattr(errno, "EDQUOT", None):
                sys.exit("cloud inventory could not write its report because the disk quota is exhausted; free space within your quota or ask for a higher quota, then run it again")
            sys.exit("cloud inventory could not write its report; free space on the output device and run it again")
        # Windows can report a closed pipe as an invalid argument on flush.
        timed_out = isinstance(error, TimeoutError)
        unreachable = getattr(error, "errno", -1) in [
            getattr(errno, name, 0) for name in ("ENETDOWN", "ENETUNREACH", "EHOSTUNREACH", "EHOSTDOWN", "ENOTCONN")]
        if isinstance(error, ValueError):
            if not sys.stdout.closed:
                raise
        elif (not timed_out and not unreachable and not isinstance(error, (ConnectionError, BlockingIOError))
                and error.errno != errno.EBADF
                and not (WINDOWS and error.errno == errno.EINVAL)):
            raise
        try:
            fd = sys.stdout.fileno()
            devnull = os.open(os.devnull, os.O_WRONLY)
            try:
                os.dup2(devnull, fd)
            finally:
                if devnull != fd:
                    os.close(devnull)
        except (OSError, ValueError):
            try:
                sys.stdout.close()  # Without a redirect, shutdown would retry the write here too.
            except (OSError, ValueError): pass
        if isinstance(error, (ConnectionResetError, ConnectionAbortedError)):
            sys.exit("cloud inventory could not write its report because the output connection was lost; run it again when the connection is restored")
        if unreachable:
            sys.exit("cloud inventory could not write its report because the output network was unreachable; run it again when the connection is restored")
        if timed_out:
            sys.exit("cloud inventory could not write its report because the output connection timed out; run it again when the connection is responsive")
        if isinstance(error, BlockingIOError):
            sys.exit("cloud inventory could not write its report because the output connection was not ready; run it again when the connection is responsive")
        sys.exit("cloud inventory could not write its report; run it again with an open stdout")


if __name__ == "__main__":
    if len(sys.argv) != 1:
        sys.exit("cloud inventory takes no arguments; run it again without any")
    write_report(report())
