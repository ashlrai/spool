#!/usr/bin/env python3
"""Report the local CLIs' own sign-in status. No account data leaves the host."""

from concurrent.futures import Future, TimeoutError
from contextlib import contextmanager, suppress
from datetime import datetime
import json
import os
from pathlib import Path
import re
import selectors
import shutil
import signal
import subprocess
import sys
import tempfile
from threading import Event, Lock, Thread, local
import time


WINDOWS = os.name == "nt"
MAC = sys.platform == "darwin"
SSH = "SSH_CONNECTION" in os.environ
PLATFORM = "windows" if WINDOWS else "macos" if MAC else "linux"
DEADLINE = 12
NAME = r"[a-z][a-z0-9-]{0,31}"
VERSION = r"[0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6}"
ERRORS = r"error|failed|cannot|denied|locked|unavailable|unable|timeout|timed out|expired|revoked|invalid|unauthorized|forbidden|unauthenticated|offline"
# Those that have a command which tells it and asks no model.
COMMANDS = {
    "codex": (("login", "status"), rf"codex-cli ({VERSION})"),
    "claude": (("auth", "status"), rf"({VERSION}) \(Claude Code\)"),
    "devin": (("auth", "status"), rf"devin ({VERSION})(?: \([0-9a-f]{{5,40}}\))?"),
    "agy": (("login", "--status"), rf"({VERSION})"),
    # The first line of its list of models tells it, and asks no model.
    "grok": (("models",), rf"grok ({VERSION})(?: \([0-9a-f]{{5,40}}\))?(?: \[[a-z]+\])?"),
}
def local_folders(paths):
    return tuple(dict.fromkeys(p for p in paths
                               # A link's target can have a name that would split PATH and fail every probe.
                               if p.is_absolute() and os.pathsep not in str(p) and (not WINDOWS or re.fullmatch(r"[A-Za-z]:", p.drive))))


# Nested shells often repeat PATH entries. Every provider would search them again.
SEARCH = local_folders(map(Path, os.environ.get("PATH", "").split(os.pathsep)))
# /bin is often a link to /usr/bin. One folder needs one search under any name.
SEARCH = local_folders(Path(os.path.realpath(p)) for p in SEARCH)
PATH_LISTINGS = local()
SYSTEM_FOLDERS = ("SystemRoot", "APPDATA", "LOCALAPPDATA")


class Unavailable(Exception):
    pass


class ScriptShim(Unavailable):
    pass


def require(ok):
    if not ok:
        raise Unavailable()


def result(state="unknown", evidence="unavailable"):
    return {"state": state, "evidence": evidence}


def path_listings(names=None):
    cache, locks, lock = {}, {}, Lock()
    # A report looks up only these. Other names in a folder need not be kept.
    wanted = None if names is None else {name + end for name in names for end in (("", ".exe", ".cmd", ".bat") if WINDOWS else ("",))}
    lengths = set(map(len, wanted or ()))
    firsts = {initial for name in wanted or () for initial in (name[:1], name[:1].upper())}

    class Listing:
        def __init__(self, entries):
            self.ascii_by_length = {}
            self.other = []
            for entry in entries:
                if entry.isascii():
                    self.ascii_by_length.setdefault(len(entry), set()).add(entry)
                else:
                    self.other.append(entry)
            self.folded_by_length = {}
            self.folded_other = None
            self.lock = Lock()

        def __contains__(self, name):
            if name in self.ascii_by_length.get(len(name), ()):
                return True
            folded = self.folded_by_length.get(len(name))
            if folded is None or self.folded_other is None:
                with self.lock:
                    folded = self.folded_by_length.get(len(name))
                    if folded is None:
                        entries = self.ascii_by_length.pop(len(name), ())
                        folded = {entry.casefold() for entry in entries}
                        self.folded_by_length[len(name)] = folded
                    if self.folded_other is None:
                        self.folded_other = {entry.casefold() for entry in self.other}
                        self.other = ()
            return name in folded or name in self.folded_other

    def entries(parent):
        if parent in cache and cache[parent] is not PermissionError:
            return cache[parent]
        with lock:
            if parent not in locks:
                locks[parent] = Lock()
            parent_lock = locks[parent]
        with parent_lock:
            if parent not in cache:
                try:
                    found = os.listdir(parent)
                    if wanted is not None:
                        # Folding keeps the length of an ASCII name, so another length cannot match.
                        found = [entry for entry in found
                                 if (not entry.isascii() or
                                     (len(entry) in lengths and entry[:1] in firsts)) and entry.casefold() in wanted]
                    # Most folders hold none of these names. They need no lock and no tables.
                    cache[parent] = Listing(found) if found or wanted is None else ()
                except (FileNotFoundError, NotADirectoryError):
                    # No folder, so no program. None would check for each file in it.
                    cache[parent] = ()
                except OSError:
                    cache[parent] = PermissionError
            if cache[parent] is PermissionError:
                raise PermissionError()
            return cache[parent]

    return entries


def posix_user():
    # An env-cleared Claude process can report a false sign-out when
    # USER is missing. Recover the OS identity, never a provider account.
    uid = os.geteuid()
    try:
        import pwd
        return pwd.getpwuid(uid).pw_name
    except (ImportError, KeyError, OSError):
        # A missing or unreadable passwd entry keeps the UID's number.
        return str(uid)


def posix_home():
    try:
        import pwd
        return pwd.getpwuid(os.geteuid()).pw_dir
    except (ImportError, KeyError, OSError):
        return ""


def real_paths(*paths):
    return tuple(map(os.path.realpath, paths))


def cached(fn):
    cache, lock = [], Lock()

    def call(*args):
        with lock:
            if not cache or cache[0] != args:
                cache[:] = [args, fn(*args)]
            return cache[1]

    return call


@cached
def _join_search_path(search):
    # A resolved directory name must not introduce another PATH entry.
    search = tuple(map(str, search))
    require(all(os.pathsep not in folder for folder in search))
    return os.pathsep.join(search)


def join_search_path(search):
    return _join_search_path(tuple(search))


def executable(name):
    entries = getattr(PATH_LISTINGS, "current", None)
    # No relative paths, command interpreters or Windows script shims.
    require(isinstance(name, str) and re.fullmatch(NAME, name))
    program = name + (".exe" if WINDOWS else "")
    folded = program.casefold() if entries else None
    scripts = tuple((script, os.path.normcase(script)) for script in (name + ".cmd", name + ".bat")) if WINDOWS else ()
    unreadable = False
    for parent in SEARCH:
        try:
            listed = entries(parent) if entries else None
        except PermissionError:
            unreadable = True
            # Search permission alone still runs a program. Check for the file itself.
            listed = None
        # Path.is_file can raise on an unreadable PATH entry and end the search.
        if listed is None or folded in listed:
            candidate = parent / program
            if os.path.isfile(candidate):
                if not os.access(candidate, os.X_OK):
                    # It is on PATH, so it is not missing. A later folder can still hold one that runs.
                    unreadable = True
                    continue
                # A local folder can hold a link to a program on another computer's share.
                require(not WINDOWS or not os.path.realpath(candidate).startswith("\\\\"))
                return candidate
            elif listed is not None:
                # Its name is listed, but isfile hides that its folder or a link's target denies the check.
                unreadable = unreadable or not os.access(parent, os.X_OK)
                try:
                    os.stat(candidate)
                except (FileNotFoundError, NotADirectoryError):
                    pass
                except OSError:
                    unreadable = True
        if WINDOWS and any((listed is None or folded_script in listed)
                           and os.path.isfile(parent / script) for script, folded_script in scripts):
            raise ScriptShim()
    require(not unreadable)
    return None


def background(fn, *args):
    future = Future()

    def work():
        try:
            future.set_result(fn(*args))
        except Exception as exc:
            future.set_exception(exc)

    try:
        Thread(target=work, daemon=True).start()
        future.started = True
    except RuntimeError as exc:
        # A host at its thread limit loses this probe, not the whole report.
        future.set_exception(exc)
    return future


def environment(folder, status):
    # Identity and help probes use an empty home. Only the exact documented
    # status command can see the host's default profile via the official CLI.
    home = getattr(PATH_LISTINGS, "env_home", Path.home)() if status else folder
    require(folder.is_absolute() and home.is_absolute())
    require(not WINDOWS or not os.path.realpath(folder).startswith("\\\\"))
    require(not WINDOWS or home == folder or not os.path.realpath(home).startswith("\\\\"))
    env = dict(PATH=join_search_path(SEARCH or (folder / os.devnull,)), HOME=str(home), USERPROFILE=str(home),
               TMPDIR=str(folder), TMP=str(folder), TEMP=str(folder), LANG="C", CI="true",
               DISABLE_AUTOUPDATER="1", DISABLE_UPDATES="1", DISABLE_TELEMETRY="1",
               NO_COLOR="1", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
    if WINDOWS:
        resolvers = getattr(PATH_LISTINGS, "system_paths", {})
        for key in SYSTEM_FOLDERS:
            if not status and key != "SystemRoot":
                env[key] = str(folder)
            elif key in os.environ:
                value = os.environ[key]
                require(re.match(r"[A-Za-z]:[\\/]", value) and
                        not resolvers.get(key, os.path.realpath)(value).startswith("\\\\"))
                env[key] = value
    elif status:
        user = getattr(PATH_LISTINGS, "user", posix_user)()
        env.update(USER=user, LOGNAME=user)
    return env


def run(exe, tool, args, folder, deadline):
    status_args = COMMANDS[tool][0]
    status = args == status_args
    require(status or args in (("--version",), ("--help",)) or
            bool(status_args[1:]) and args == (status_args[0], "--help"))
    until = min(deadline, time.monotonic() + (5 if status else 3))
    require(until > time.monotonic())
    env = environment(folder, status)
    argv = [str(exe), *args]
    if MAC:
        rule = ('(version 1) (allow default) (deny file-write*) '
                '(allow file-write* (subpath (param "SCRATCH"))) '
                '(deny file-write* (subpath (param "PROFILE"))) '
                '(deny file-write* (subpath (param "OSPROFILE")))')
        # Only the exact, advertised Antigravity status operation verifies
        # its current sign-in with Google. Help probes stay offline.
        if tool == "agy" and status:
            rule += " (deny network-inbound) (deny network-bind)"
        else:
            rule += " (deny network*)"
        env_home = getattr(PATH_LISTINGS, "env_home", Path.home)
        profile = Path(env["HOME"]) if status and "HOME" in env else env_home()
        require(profile.is_absolute())
        os_profile = Path(getattr(PATH_LISTINGS, "home", posix_home)() or profile)
        require(os_profile.is_absolute())
        # The sandbox matches resolved paths, so a symlinked home needs its target.
        # A report's scratch folder was made inside a resolved one. Another caller's may be a link.
        profile, os_profile = getattr(PATH_LISTINGS, "real_paths", real_paths)(profile, os_profile)
        argv = ["/usr/bin/sandbox-exec", "-D", "PROFILE=" + profile,
                "-D", "OSPROFILE=" + os_profile,
                "-D", "SCRATCH=" + (str(folder) if hasattr(PATH_LISTINGS, "real_paths") else os.path.realpath(folder)), "-p", rule, *argv]
    # Antigravity prints both help pages on stderr. Codex emits its status
    # there too. Errors on either stream invalidate a reported sign-out.
    require(until > time.monotonic())
    stopped, launches = getattr(PATH_LISTINGS, "report", None) or (Event(), set())
    # Registered before the launch, so an interrupt can wait for a child that is still starting.
    launch, child = Future(), None
    launches.add(launch)
    try:
        require(not stopped.is_set())
        child = subprocess.Popen(argv, cwd=folder, env=env, stdin=subprocess.DEVNULL,
                                 stdout=subprocess.PIPE,
                                 stderr=subprocess.STDOUT if status or tool == "agy" else subprocess.DEVNULL,
                                 start_new_session=not WINDOWS,
                                 creationflags=subprocess.CREATE_NO_WINDOW if WINDOWS else 0)
    finally:
        launch.set_result(child)
        if child is None:
            launches.discard(launch)
    limit = 96 * 1024 if not status or tool == "grok" else 16 * 1024

    def read(pieces, lock):
        with child.stdout as stream:
            read1 = getattr(stream, "read1", stream.read)
            received = 0
            while received <= limit:
                piece = read1(limit + 1 - received)
                if not piece:
                    break
                with lock:
                    pieces.append(piece)
                received += len(piece)

    reader = None
    try:
        selector = None
        if not WINDOWS:
            with suppress(AttributeError, OSError):
                child.stdout.fileno()
                selector = selectors.DefaultSelector()
        if selector is not None:
            try:
                selector.register(child.stdout, selectors.EVENT_READ)
            except OSError:
                selector.close()
                selector = None
        if selector is not None:
            with child.stdout as stream, selector:
                pieces, received, delay = [], 0, 0.1
                while received <= limit:
                    remaining = until - time.monotonic()
                    if remaining <= 0:
                        break
                    if selector.select(min(delay, remaining)):
                        piece = stream.read1(limit + 1 - received)
                        if not piece:
                            break
                        pieces.append(piece)
                        received += len(piece)
                        delay = 0.1
                    elif child.poll() is None:
                        delay = min(delay * 3, 0.9)
                    elif not selector.select(0):
                        break
                body = b"".join(pieces)
        else:
            pieces, piece_lock = [], Lock()
            reader = background(read, pieces, piece_lock)
            delay = 0.1
            while True:
                # Output can arrive with the exit. Only a wait that began after it may give up on the reader.
                exited = child.poll() is not None
                try:
                    reader.result(timeout=min(delay, max(0, until - time.monotonic())))
                    break
                except TimeoutError:
                    if exited:
                        break
                    if time.monotonic() >= until and child.poll() is None:
                        raise
                delay = min(delay * 3, 0.9)
            with piece_lock:
                body = b"".join(pieces)
        require(0 < len(body) <= limit)
        code = child.wait(timeout=max(0, until - time.monotonic()))
        require(status or code == 0)
        text = body.decode("utf-8-sig")
        if "\x1b" in text:
            text = re.sub(r"\x1b\[[0-9;]*m", "", text)
        text = text.replace("\r\n", "\n").replace("\r", "\n")
        if text.endswith("\n") and not text.endswith("\n\n"):
            text = text[:-1]
        # After the checks: a rejected answer ends the group below, and must not signal its freed number again.
        if not WINDOWS:
            with suppress(OSError):
                os.killpg(child.pid, signal.SIGKILL)
        return code, text
    except Exception:
        if child.returncode is None or not WINDOWS:
            with suppress(OSError):
                child.kill() if WINDOWS else os.killpg(child.pid, signal.SIGKILL)
            with suppress(OSError, subprocess.TimeoutExpired):
                child.wait(timeout=0.25)
        if not getattr(reader, "started", False):
            with suppress(OSError):
                child.stdout.close()
        raise
    finally:
        launches.discard(launch)


def unique(pairs):
    value = {}
    for key, item in pairs:
        require(key not in value)
        value[key] = item
    return value


def classify(tool, code, text):
    require(code in (0, 1) and text)
    signed_in = code == 0
    if tool == "agy":
        # A keychain is locked for all that comes over SSH. A sign-in in there helps no agent.
        locked = r"W\d+ [^\r\n]+ Failed to load stored token from keyring, falling back to file: exit status 36"
        notes = rf"(?:{locked}(?:\r?\n|\r))*" if SSH else ""
        state = r"Signed in as (?=[^\r\n]*\S)[^\r\n]{1,512}" if signed_in else r"Error: not signed in; run 'agy login' to sign in"
        require(re.fullmatch(notes + state + r"\r?\n?", text))
    elif tool == "claude":
        data = json.loads(text, object_pairs_hook=unique, parse_constant=lambda _: require(False))
        require(isinstance(data, dict) and type(data.get("loggedIn")) is bool)
        require(data["loggedIn"] == signed_in)
        require(not data.get("error"))
        require(not signed_in or data.get("authMethod") != "none")
    elif tool == "codex":
        # Read-only installations can warn when PATH setup is skipped.
        warnings = rf"(?:WARNING: (?![^\r\n]*\b(?i:{ERRORS}|could not (?!create PATH\b))\b)[^\r\n]*could not create PATH[^\r\n]*(?:\r?\n|\r))*"
        require(re.fullmatch(warnings + (r"Logged in using (?=[^\r\n]*\S)[^\r\n]{1,512}" if signed_in else r"Not logged in") + r"\r?\n?", text))
    elif tool == "grok":
        require(code == 0)
        signed_in, error = None, False
        # One error tells as much as many. Its match runs on to the next line that can be a claim.
        for found in re.finditer(
                r"(?m)^You are (not authenticated|using XAI_API_KEY|logged in with (?=[^\r\n]*\S[ \t]*\.\r?$)[^\r\n]{1,512})\.\r?$"
                r"|(?m:^(You are (?:not authenticated|using XAI_API_KEY|logged in with)[^\r\n]*)\r?$)"
                rf"|(?i:\b(?:{ERRORS}|could not)\b)[^\n]*(?:\n(?!You are )[^\n]*)*", text):
            require(not found.group(2))
            if claim := found.group(1):
                require(signed_in is None)
                signed_in = claim != "not authenticated"
            else:
                error = True
            # A sign-out with an error is already unusable.
            require(signed_in is not False or not error)
        require(signed_in is not None)
    else:
        # Devin can exit successfully even when it reports no login.
        require(tool == "devin")
        # The macOS profile intentionally prevents writes to local CLI logs.
        lines = re.sub(
            r"(?im)^warning: could not open log file [^\r\n]+operation not permitted \(os error 1\)\.?(?:\r?\n|\r|$)",
            "", text).splitlines()
        require(lines)
        first, *rest = lines
        signed_in = first in ("Logged in (via Devin).", "Logged in (via Windsurf).") or bool(
            re.fullmatch(r"(?:Logged in|Authenticated)(?: as (?!\s*\.?\s*$).{1,512})?\.?", first))
        require((signed_in and code == 0) or first in ("Not logged in.", "Not logged in"))
        if rest:
            body = "\n".join(rest)
            # A local login is independent of Devin's optional server lookup.
            # With network disabled the CLI still identifies its login method.
            if signed_in:
                body = re.sub(r"(?im)^[^\S\n]*failed to fetch from server: connection failed[^\S\n]*$", "", body)
            require(not re.search(rf"\b(?:logged in|authenticated|signed in|{ERRORS})\b|could not|timed out", body, re.I))
    out = result("signed_in" if signed_in else "signed_out", "status")
    if tool == "claude" and signed_in:
        # Work does not extend it. Its maker asks for a new one three days before the last moment.
        with suppress(KeyError, TypeError, ValueError, OverflowError, OSError):
            raw = re.sub(r"(\.[0-9]{6})[0-9]+", r"\1", data["loginExpiresAt"], count=1)
            last = datetime.strptime(raw, "%Y-%m-%dT%H:%M:%S.%f%z" if "." in raw else "%Y-%m-%dT%H:%M:%S%z")
            out["ends_at"] = max(0, int(last.timestamp()) - 3 * 86400)
    return out


def advertised(text, usage, name):
    # Devin writes a heading in capitals since 3000.18, indented and without a colon.
    if usage.split()[0] == "devin":
        text = re.sub(r"(?m)^ *([A-Z]+(?: [A-Z]+)*)$", r"\1:", text)
    if WINDOWS:
        # Native builds can name themselves after the launched .exe file.
        text = re.sub(r"(?im)^(usage(?::\s*| of )[a-z]+)\.exe\b", r"\1", text)
    agy_root = usage == "agy" and text.startswith("Usage of agy:\n")
    if not agy_root and not re.search(r"(?im)^usage:\s*" + re.escape(usage) + r"(?:[ \t]|$)", text):
        return False
    heading = "flags:" if usage == "agy login" else "(?:sub)?commands:"
    if usage == "devin":
        heading += "|setup:"
    if agy_root:
        heading += "|available subcommands:"
    return bool(re.search(
        rf"(?im)^(?:{heading})(?:\n(?!(?:[ \t]+(?:(?-i:[A-Z])[^:\n]*|[^\s:\n]+):)[ \t]*$)(?:[^\S\n].*)?)*\n[ \t]{{1,6}}(?-i:{re.escape(name)})(?:[^\S\n]{{2,}}|[^\S\n]+\[options\]|[ \t]*$)",
        text,
    ))


@contextmanager
def scratch():
    folder = tempfile.mkdtemp()
    try:
        yield folder
    finally:
        # A process left behind can still hold it. That must not lose the answer.
        shutil.rmtree(folder, ignore_errors=True)


def inspect(tool, deadline):
    try:
        exe = executable(tool)
    except ScriptShim:
        return result(evidence="unsupported")
    if exe is None:
        return result("missing", "missing")
    if tool not in COMMANDS:
        return result(evidence="unsupported")
    args, version = COMMANDS[tool]
    group = args[0]
    with scratch() as temporary:
        # Resolved once. A new folder inside it adds no link to follow.
        root = Path(temporary).resolve()

        # Each command gets its own folder, so no probe sees another's files.
        def identity():
            st = exe.stat()
            return (st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns)

        before = identity()

        def command(*args):
            require(identity() == before)
            folder = root / os.path.basename(tempfile.mkdtemp(dir=root))
            code, text = run(exe, tool, args, folder, deadline)
            require(identity() == before)
            # Installed by its long name, it also calls itself that.
            return code, text.replace("antigravity", "agy") if tool == "agy" else text

        matched = re.fullmatch(version, command("--version")[1])
        require(matched)
        # Some CLIs treat an unknown subcommand as a model prompt.
        if not advertised(command("--help")[1], tool, group) or (
                args[1:] and not advertised(command(group, "--help")[1], f"{tool} {group}", *args[1:])):
            return result(evidence="unsupported")
        return {**classify(tool, *command(*args)), "version": matched.group(1)}


def observe(names=COMMANDS):
    end = time.monotonic() + DEADLINE
    names = tuple(dict.fromkeys(names))
    stopped, launches = Event(), set()
    # Every probe of this report shares these, so each is looked up once.
    shared = dict(report=(stopped, launches), current=path_listings(names), user=cached(posix_user),
                  home=cached(posix_home), env_home=cached(Path.home), real_paths=cached(real_paths),
                  system_paths={key: cached(os.path.realpath) for key in SYSTEM_FOLDERS})

    def probe(name):
        vars(PATH_LISTINGS).update(shared)
        try:
            return inspect(name, end)
        finally:
            vars(PATH_LISTINGS).clear()

    providers = {}
    try:
        probes = {name: background(probe, name) for name in names}
        for name, probe in probes.items():
            try:
                providers[name] = probe.result(timeout=max(0, end + 0.5 - time.monotonic()))
            except Exception:
                providers[name] = result()
    except KeyboardInterrupt:
        # Ctrl-C does not reach a probe's own session, and no deadline outlives this process.
        stopped.set()
        for launch in tuple(launches):
            # No time limit: a launch given up on can still start a child.
            with suppress(OSError):
                child = launch.result()
                if child:
                    child.kill() if WINDOWS else os.killpg(child.pid, signal.SIGKILL)
        raise
    return {"version": 1, "observed_at": int(time.time()), "platform": PLATFORM, "providers": providers}


if __name__ == "__main__":
    # Closed before Python started, it is None and print() would write to standard output instead.
    if sys.stderr is None:
        sys.stderr = open(os.devnull, "w")

    def closed_pipe(kind, why="standard output is closed"):
        with suppress(OSError, ValueError):
            print(f"access.py could not write its {kind}: {why or 'output failed'}. Run it again with a writable output.",
                  file=sys.stderr)
        with suppress(AttributeError, OSError):
            sys.stdout.close()
        raise SystemExit(1)

    def write(kind, text):
        when = "before it wrote"
        try:
            # Closed before Python started, it is None and print() drops the text without an error.
            if sys.stdout is None:
                raise BrokenPipeError()
            body = text()
            # From here on, some or all of it can reach the destination.
            when = "while writing"
            print(body, flush=True)
        except BrokenPipeError:
            closed_pipe(kind)
        except KeyboardInterrupt:
            with suppress(OSError, ValueError):
                print(f"access.py was interrupted {when} its {kind}. Run it again.", file=sys.stderr)
            raise SystemExit(130)
        except ValueError:
            if not sys.stdout.closed:
                raise
            closed_pipe(kind)
        except OSError as error:
            closed_pipe(kind, error.strerror or str(error))

    helping = sys.argv[1:] in (["-h"], ["--help"])
    # Positions only: a rejected argument can be private.
    wrong = [str(i) for i, name in enumerate(sys.argv[1:], 1) if not re.fullmatch(NAME, name)]
    if helping or wrong:
        names = ", ".join(COMMANDS)
        checks = ", ".join(tool + " " + " ".join(args) for tool, (args, _) in COMMANDS.items())
        usage = (f"access.py takes names of programs ({names}), or none to check all. "
                 "It prints the sign-in status of each as JSON. "
                 "A missing state means the program was not found on PATH. "
                 "Install its CLI or add it to PATH, then run access.py again. "
                 "PATH folders that are relative, start with ~ or, on Windows, are on a network share are skipped. "
                 "Use the full path of a local folder. "
                 "On Windows, .cmd and .bat shims are not used. "
                 "Install a native executable or put it first on PATH. "
                 "A signed_out state means the program reported no sign-in. "
                 "Run the program's sign-in command, then run access.py again. "
                 "For Claude, ends_at is the renewal time in Unix seconds, three days before sign-in expires. "
                 "Sign in again before that time. "
                 "Probes ignore API keys and profile overrides from the environment. "
                 "Sign in to the CLI's default profile, then run access.py again. "
                 "Over SSH a keychain can be locked, so agy can report signed_out and a sign-in there helps no agent. "
                 "Sign in and run access.py at the computer itself. "
                 "An unknown state means sign-in could not be verified. "
                 "Run the program's own sign-in status command to diagnose it. "
                 "Unsupported evidence means access.py cannot verify that program as installed. "
                 "Use a listed program with a compatible CLI or extend access.py "
                 "before relying on it. "
                 f"The commands are: {checks}.")
        if helping:
            write("usage", lambda: usage)
            raise SystemExit(0)
        with suppress(OSError, ValueError):
            print(f"No programs were checked: not a valid name in argument {', '.join(wrong)}. "
                  "Correct it and run access.py again. Names must start with a lowercase letter and contain "
                  "only lowercase letters, digits or hyphens, up to 32 characters.", file=sys.stderr)
            print(usage, file=sys.stderr)
        raise SystemExit(2)
    write("report", lambda: json.dumps(observe(sys.argv[1:] or COMMANDS), separators=(",", ":")))
