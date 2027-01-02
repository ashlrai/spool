#!/usr/bin/env python3
"""Report the local CLIs' own sign-in status. No account data leaves the host."""

from concurrent.futures import Future
from contextlib import suppress
from datetime import datetime
import json
import os
from pathlib import Path
import re
import selectors
import signal
import subprocess
import sys
import tempfile
from threading import Lock, Thread, local
import time


WINDOWS = os.name == "nt"
MAC = sys.platform == "darwin"
SSH = "SSH_CONNECTION" in os.environ
PLATFORM = "windows" if WINDOWS else "macos" if MAC else "linux"
DEADLINE = 12
LISTING_LIMIT = 64
NAME = r"[a-z][a-z0-9-]{0,31}"
VERSION = r"[0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6}"
# Those that have a command which tells it and asks no model.
COMMANDS = {
    "codex": (("login", "status"), rf"codex-cli ({VERSION})"),
    "claude": (("auth", "status"), rf"({VERSION}) \(Claude Code\)"),
    "devin": (("auth", "status"), rf"devin ({VERSION})(?: \([0-9a-f]{{5,40}}\))?"),
    "agy": (("login", "--status"), rf"({VERSION})"),
    # The first line of its list of models tells it, and asks no model.
    "grok": (("models",), rf"grok ({VERSION})(?: \([0-9a-f]{{5,40}}\))?(?: \[[a-z]+\])?"),
}
# A second account of a tool has a settings folder of its own, which this variable names.
# Then the name of the tool is grok+GROK_HOME.
FOLDERS = {"codex": "CODEX_HOME", "claude": "CLAUDE_CONFIG_DIR", "grok": "GROK_HOME"}
SECOND = {f"{tool}+{folder}": (tool, folder) for tool, folder in FOLDERS.items()}
# Nested shells often repeat PATH entries. Parse each spelling once.
SEARCH = dict.fromkeys(os.environ.get("PATH", "").split(os.pathsep))
SEARCH = tuple(dict.fromkeys(p for p in map(Path, SEARCH)
                             if p.is_absolute() and (not WINDOWS or re.fullmatch(r"[A-Za-z]:", p.drive))))
# /bin is often a link to /usr/bin. One folder needs one search under any name.
# A link can lead to a network share or add directories to a probe's PATH.
SEARCH = tuple(dict.fromkeys(Path(p) for p in map(os.path.realpath, SEARCH)
                             if os.pathsep not in p and (not WINDOWS or re.match(r"[A-Za-z]:[\\/]", p))))
PATH_LISTINGS = local()
# Spool puts the further accounts of a tool in front of this: the name of each, with its
# tool and the variables of its settings folder.
ACCOUNTS = globals().get("ACCOUNTS", {})


class Unavailable(Exception):
    pass


def require(ok):
    if not ok:
        raise Unavailable()


def result(state="unknown", evidence="unavailable"):
    return {"state": state, "evidence": evidence}


def path_listings(names=None):
    cache, lock = {}, Lock()
    wanted = None
    if names is not None:
        # A Windows shim can rule out an executable later on PATH.
        suffixes = (".exe", ".cmd", ".bat") if WINDOWS else ("",)
        names = {name.casefold() if WINDOWS and name.isascii() else name
                 for name in names if isinstance(name, str)}
        if "agy" in names:
            names.add("antigravity")
        wanted = {name + suffix for name in names for suffix in suffixes}

    def scan(parent):
        listed = set()
        try:
            directory = os.scandir(parent)
        except (FileNotFoundError, NotADirectoryError):
            return listed
        with directory as files:
            for count, entry in enumerate(files, 1):
                if wanted is not None and count > LISTING_LIMIT:
                    return None
                name = entry.name.casefold()
                if wanted is None or name in wanted:
                    listed.add(name)
                    if listed == wanted:
                        break
        return listed

    def entries(parent):
        with lock:
            if parent not in cache:
                try:
                    cache[parent] = scan(parent)
                except OSError:
                    cache[parent] = None
            return cache[parent]

    return entries


def posix_user():
    # An env-cleared Claude process can report a false sign-out when
    # USER is missing. Recover the OS identity, never a provider account.
    import pwd
    try:
        return pwd.getpwuid(os.geteuid()).pw_name
    except KeyError:
        # A UID that no passwd entry names, as in a container, keeps its number.
        return str(os.geteuid())


def cached(fn):
    cache, lock = [], Lock()

    def call(*args):
        with lock:
            if not cache or cache[0] != args:
                cache[:] = [args, fn(*args)]
            return cache[1]

    return call


join_search_path = cached(lambda search: os.pathsep.join(map(str, search)))


def executable(name):
    entries = getattr(PATH_LISTINGS, "current", None)
    # No relative paths, command interpreters or Windows script shims.
    if WINDOWS and isinstance(name, str) and name.isascii() and not name.islower():
        name = name.casefold()
    require(isinstance(name, str) and re.fullmatch(NAME, name))
    suffix = ".exe" if WINDOWS else ""
    targets = tuple((alias, alias + suffix, (alias + ".cmd", alias + ".bat") if WINDOWS else ())
                    for alias in (("agy", "antigravity") if name == "agy" else (name,)))
    blocked = set()
    fallback = None
    for parent in SEARCH:
        listed = entries(parent) if entries else None
        if listed is not None and not listed:
            continue
        for alias, program, shims in targets:
            if alias in blocked:
                continue
            if listed is None or program in listed:
                candidate = parent / program
                # Path.is_file can raise on an unreadable PATH entry and end the search.
                is_file = os.path.isfile(candidate)
                if is_file or (WINDOWS and os.path.islink(candidate)):
                    if WINDOWS and os.path.realpath(str(candidate)).startswith("\\\\"):
                        blocked.add(alias)
                        continue
                    if is_file and os.access(candidate, os.X_OK):
                        if alias == name:
                            return candidate
                        # Keep the first antigravity and look only for agy.
                        fallback = candidate
                        targets = targets[:1]
                        break
            if any((listed is None or shim in listed)
                   and os.path.isfile(parent / shim) for shim in shims):
                blocked.add(alias)
        if len(blocked) == len(targets):
            break
    require(not blocked or fallback is not None)
    return fallback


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
    home = Path.home() if status else folder
    own = getattr(PATH_LISTINGS, "own", None)
    own_value = os.environ.get(own) if status and own else None
    paths = [folder, home] if status else [folder]
    if own_value:
        paths.append(Path(own_value))
    # Windows network shares are absolute too. inspect resolves the working
    # folder; check the profile and second-account targets too.
    for i, path in enumerate(paths):
        require(path.is_absolute() and (not path.drive or re.fullmatch(r"[A-Za-z]:", path.drive)))
        if i and path.drive:
            require(re.match(r"[A-Za-z]:[\\/]", os.path.realpath(str(path))))
    env = dict(PATH=join_search_path(SEARCH), HOME=str(home), USERPROFILE=str(home),
               TMPDIR=str(folder), TMP=str(folder), TEMP=str(folder), LANG="C", CI="true",
               DISABLE_AUTOUPDATER="1", DISABLE_UPDATES="1", DISABLE_TELEMETRY="1",
               NO_COLOR="1", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
    if WINDOWS:
        for key in ("SystemRoot", "APPDATA", "LOCALAPPDATA"):
            if not status and key != "SystemRoot":
                env[key] = str(folder)
            elif key in os.environ:
                value = os.environ[key]
                require(re.match(r"[A-Za-z]:[\\/]", value))
                require(re.match(r"[A-Za-z]:[\\/]", os.path.realpath(value)))
                env[key] = value
    elif status:
        user = getattr(PATH_LISTINGS, "user", posix_user)()
        env.update(USER=user, LOGNAME=user)
    if own_value:
        env[own] = own_value
    if status:
        for name, given in getattr(PATH_LISTINGS, "account", {}).items():
            path = Path(given).expanduser()
            require(path.is_absolute())
            env[name] = str(path)
    return env


def run(exe, tool, args, folder, deadline):
    status_args = COMMANDS[tool][0]
    status = args == status_args
    require(status or args in (("--version",), ("--help",)) or
            (len(status_args) > 1 and args == (status_args[0], "--help")))
    until = min(deadline, time.monotonic() + (5 if status else 3))
    require(until > time.monotonic())
    env = environment(folder, status)
    argv = [str(exe), *args]
    if MAC:
        rule = '(version 1) (allow default) (deny file-write* (subpath (param "PROFILE")))'
        # Only the exact, advertised Antigravity status operation verifies
        # its current sign-in with Google. Help probes stay offline.
        if not (tool == "agy" and status):
            rule += " (deny network*)"
        profile = Path.home()
        require(profile.is_absolute())
        # The sandbox matches resolved paths, so a symlinked home needs its target.
        params = ["-D", "PROFILE=" + os.path.realpath(profile)]
        own = getattr(PATH_LISTINGS, "own", None)
        if own and own in env:
            rule += ' (deny file-write* (subpath (param "OWN")))'
            params += ["-D", "OWN=" + os.path.realpath(env[own])]
        argv = ["/usr/bin/sandbox-exec", *params, "-p", rule, *argv]
    require(until > time.monotonic())
    # Antigravity prints both help pages on stderr. Codex emits its status
    # there too. Errors on either stream invalidate a reported sign-out.
    child = subprocess.Popen(argv, cwd=folder, env=env, stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT if status or tool == "agy" else subprocess.DEVNULL,
                             start_new_session=not WINDOWS,
                             creationflags=subprocess.CREATE_NO_WINDOW if WINDOWS else 0)
    limit = (256 if args == ("--version",) and tool != "grok"
             else 16 * 1024 if status else 96 * 1024)

    def read():
        with child.stdout as stream:
            return stream.read(limit + 1)

    reader = None
    try:
        selectable = False
        if not WINDOWS:
            with suppress(AttributeError, OSError):
                child.stdout.fileno()
                selectable = True
        if selectable:
            with child.stdout as stream, selectors.DefaultSelector() as selector:
                selector.register(stream, selectors.EVENT_READ)
                body, delay = bytearray(), 0.1
                while len(body) <= limit:
                    remaining = until - time.monotonic()
                    require(remaining > 0)
                    if selector.select(min(delay, remaining)):
                        piece = stream.read1(limit + 1 - len(body))
                        if not piece:
                            break
                        body.extend(piece)
                        delay = 0.1
                    elif child.poll() is None:
                        delay *= 3
                    elif not selector.select(0):
                        break
        else:
            reader = background(read)
            body = reader.result(timeout=max(0, until - time.monotonic()))
        require(0 < len(body) <= limit)
        code = child.wait(timeout=max(0, until - time.monotonic()))
        require(until > time.monotonic())
        if not WINDOWS:
            with suppress(OSError):
                os.killpg(child.pid, signal.SIGKILL)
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

    require(status or code == 0)
    text = body.decode("utf8")
    if "\x1b" in text:
        text = re.sub(r"\x1b\[[0-9;]*m", "", text)
    if "\r" in text:
        text = text.replace("\r\n", "\n").replace("\r", "\n")
    return code, text.rstrip("\n")


def unique(pairs):
    value = dict(pairs)
    require(len(pairs) == len(value))
    return value


def classify(tool, code, text):
    require(code in (0, 1) and text)
    signed_in = code == 0
    # A trailing period alone cannot identify an account or login method.
    # Control characters can still introduce terminal commands after color removal.
    conflict = (r"\b(?:(?:logged|signed)\s+(?:in|out)|(?:un)?authenticated|invalid|expired|revoked|"
                r"unauthorized|forbidden|failed|error|denied|not\s+permitted|not\s+allowed|unavailable|"
                r"timeout|locked|offline|unable)\b|could\s+not|timed\s+out")
    detail = rf"(?![\s.]*$)(?:(?!(?i:{conflict}))[^\x00-\x1f\x7f-\x9f]){{1,512}}"
    if tool == "agy":
        # A keychain is locked for all that comes over SSH. A sign-in in there helps no agent.
        locked = r"W\d+ [^\r\n]+ Failed to load stored token from keyring, falling back to file: exit status 36"
        notes = rf"(?:{locked}(?:\r?\n|\r))*" if SSH else ""
        state = rf"Signed in as {detail}" if signed_in else r"Error: not signed in; run '(?:agy|antigravity) login' to sign in"
        require(re.fullmatch(notes + state + r"\r?\n?", text))
    elif tool == "claude":
        data = json.loads(text, object_pairs_hook=unique, parse_constant=lambda _: require(False))
        require(isinstance(data, dict) and data.get("loggedIn") is signed_in)
        if signed_in and "authMethod" in data:
            method = data["authMethod"]
            require(isinstance(method, str) and re.fullmatch(detail, method))
            require(method.strip().casefold() != "none")
    elif tool == "codex":
        # Read-only installations can warn when PATH setup is skipped.
        # The reason it gives can be an error. One before it hides the status.
        errors = (r"(?:(?:(?!could not create PATH )[^\r\n])*\b(?i:error|failed|denied|not\s+permitted|locked|"
                  r"unauthorized|expired|revoked|invalid|unavailable|timeout|not\s+allowed|unable\s+to|timed\s+out|"
                  r"(?!could not create PATH )could\s+not)\b)")
        warnings = rf"(?:WARNING: (?!{errors})[^\r\n]+could not create PATH [^\r\n]+(?:\r?\n|\r))*"
        require(re.fullmatch(warnings + (rf"Logged in using {detail}" if signed_in else r"Not logged in") + r"\r?\n?", text))
    elif tool == "grok":
        require(code == 0)
        signed_in, error = None, False
        for found in re.finditer(
                rf"(?m)^You are (not authenticated|using XAI_API_KEY|logged in with {detail})\.\r?$"
                r"|(?i:\b(?:error|failed|denied|not\s+permitted|not\s+allowed|locked|unavailable|timeout|"
                r"could\s+not|unable\s+to|timed\s+out)\b)", text):
            said = found.group(1)
            if said:
                require(signed_in is None)
                signed_in = said != "not authenticated"
            else:
                error = True
            # An error can be why it found no sign-in.
            require(not error or signed_in is not False)
        require(signed_in is not None)
    else:
        # Devin can exit successfully even when it reports no login.
        require(tool == "devin")
        if "\r" in text:
            text = text.replace("\r\n", "\n").replace("\r", "\n")
        # The macOS profile intentionally prevents writes to local CLI logs.
        text = re.sub(
            r"(?im)^warning: could not open log file "
            rf"(?:(?!{conflict})[^\r\n])+"
            r"operation not permitted \(os error 1\)\.?(?:\r?\n|\r|$)",
            "", text)
        require(text)
        first, newline, body = text.partition("\n")
        signed_in = first in ("Logged in (via Devin).", "Logged in (via Windsurf).") or bool(
            re.fullmatch(rf"(?:Logged in|Authenticated)(?: as {detail})?\.?", first))
        require((signed_in and code == 0) or first in ("Not logged in.", "Not logged in"))
        if newline:
            # A local login is independent of Devin's optional server lookup.
            # With network disabled the CLI still identifies its login method.
            if signed_in:
                body = re.sub(r"(?im)^[^\S\n]*failed to fetch from server: connection failed[^\S\n]*$", "", body)
            require(not re.search(conflict, body, re.I))
    out = result("signed_in" if signed_in else "signed_out", "status")
    if tool == "claude" and signed_in:
        # Work does not extend it. Its maker asks for a new one three days before the last moment.
        with suppress(KeyError, TypeError, ValueError):
            raw = re.sub(r"(\.\d{6})\d+", r"\1", data["loginExpiresAt"])
            last = datetime.strptime(raw, "%Y-%m-%dT%H:%M:%S.%f%z" if "." in raw else "%Y-%m-%dT%H:%M:%S%z")
            out["ends_at"] = max(0, int(last.timestamp()) - 3 * 86400)
    return out


def advertised(text, usage, name):
    # Devin writes a heading in capitals since 3000.18, indented and without a colon.
    if usage.split()[0] == "devin":
        text = re.sub(r"(?m)^ *([A-Z]+)$", r"\1:", text)
    if WINDOWS:
        # Native builds can name themselves after the launched .exe file.
        text = re.sub(r"(?im)^(usage(?::\s*| of )[a-z]+)\.exe\b", r"\1", text)
    agy_root = usage == "agy" and text.startswith(("Usage of agy:\n", "Usage of antigravity:\n"))
    usage_pattern = re.escape(usage)
    if usage.split()[0] == "agy":
        usage_pattern = r"(?:agy|antigravity)" + re.escape(usage[3:])
    if not agy_root:
        found = re.search(r"(?m)^(?i:usage):\s*" + usage_pattern + r"(?:[ \t]|$)", text)
        if not found:
            return False
        text = text[found.start():]
    # Another usage line can introduce a different command's flags.
    text = re.split(r"(?i)\n[ \t]*usage(?::| of )", text, maxsplit=1)[0]
    heading = "flags:" if usage == "agy login" else "(?:sub)?commands:"
    if usage == "devin":
        heading += "|setup:"
    if agy_root:
        heading += "|available subcommands:"
    # Two spaces introduce a command description, which can also end in a colon.
    next_heading = r"[ \t]+\S+(?: \S+)*:[ \t]*$"
    return bool(re.search(
        rf"(?im)^(?:{heading})(?:\n(?!{next_heading})(?:[^\S\n].*)?)*\n"
        rf"[ \t]{{1,6}}(?-i:{re.escape(name)})(?:[^\S\n]{{2,}}|[^\S\n]+\[options\]|$)",
        text,
    ))


def inspect(tool, deadline):
    exe = executable(tool)
    if exe is None:
        return result("missing", "missing")
    if tool not in COMMANDS:
        return result(evidence="unsupported")
    args, version = COMMANDS[tool]
    with tempfile.TemporaryDirectory() as temporary:
        # Each command gets its own folder, so no probe sees another's files.
        def identity():
            st = exe.stat()
            return (st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns)

        before = identity()

        def command(*args):
            require(identity() == before)
            folder = Path(tempfile.mkdtemp(dir=temporary)).resolve()
            code, text = run(exe, tool, args, folder, deadline)
            require(identity() == before)
            # Installed by its long name, it also calls itself that.
            return code, text

        said = command("--version")[1]
        matched = re.fullmatch(version, said)
        require(matched)
        # Some CLIs treat an unknown subcommand as a model prompt.
        for i, name in enumerate(args):
            group = args[:i]
            usage = " ".join((tool, *group))
            if not advertised(command(*group, "--help")[1], usage, name):
                return result(evidence="unsupported")
        code, text = command(*args)
        said = classify(tool, code, text)
        # A plan is no organization.
        organization = getattr(PATH_LISTINGS, "organization", False)
        if organization and code == 0 and json.loads(text).get("authMethod") == "claude.ai":
            said = result("signed_out", "status")
        return {**said, "version": matched.group(1)}


def observe(names=COMMANDS):
    end = time.monotonic() + DEADLINE
    names = tuple(dict.fromkeys(names))
    extra = [a["tool"] for a in ACCOUNTS.values()]
    entries = path_listings([SECOND.get(name, (name,))[0] for name in (*names, *extra)])
    user = cached(posix_user)

    def probe(name):
        PATH_LISTINGS.current = entries
        PATH_LISTINGS.user = user
        account = ACCOUNTS.get(name)
        PATH_LISTINGS.account = (account or {}).get("env") or {}
        PATH_LISTINGS.organization = bool(account and account.get("organization"))
        tool, PATH_LISTINGS.own = SECOND.get(name, (name, None))
        if account:
            tool, PATH_LISTINGS.own = account["tool"], None
        try:
            # Without its settings folder the CLI would check the default account again.
            missing = PATH_LISTINGS.own and not os.environ.get(PATH_LISTINGS.own)
            require(not missing and (not account or account.get("env")))
            return inspect(tool, end)
        finally:
            del PATH_LISTINGS.current
            del PATH_LISTINGS.user
            del PATH_LISTINGS.own
            del PATH_LISTINGS.account
            del PATH_LISTINGS.organization

    probes = {name: background(probe, name) for name in dict.fromkeys((*names, *ACCOUNTS))}
    providers = {}
    for name, probe in probes.items():
        try:
            providers[name] = probe.result(timeout=max(0, end + 0.5 - time.monotonic()))
        except Exception:
            providers[name] = result()
    return {"version": 1, "observed_at": int(time.time()), "platform": PLATFORM, "providers": providers}


if __name__ == "__main__":
    def closed_pipe(kind):
        if sys.stderr is not None:
            with suppress(OSError, ValueError):
                print(f"access.py could not write its {kind}: standard output is closed. "
                      "Retry without the pipe or redirect output to a file.", file=sys.stderr)
        if sys.stdout is not None:
            with suppress(OSError, ValueError):
                sys.stdout.close()
        raise SystemExit(1)

    help_flags = ("-h", "--help")
    helping = len(sys.argv) == 2 and sys.argv[1] in help_flags
    invalid = next((i for i, name in enumerate(sys.argv[1:], 1)
                    if name not in SECOND and name not in ACCOUNTS and not re.fullmatch(NAME, name)), None)
    # A missing stdout discards output silently. A closed one raises ValueError.
    if (helping or invalid is None) and (sys.stdout is None or getattr(sys.stdout, "closed", False)):
        closed_pipe("usage" if helping else "report")
    if helping or invalid is not None:
        names = ", ".join(COMMANDS)
        usage = (f"access.py takes names of programs ({names}), or none to check all. "
                 "It prints the sign-in status of each as JSON. "
                 "For a second account, set CODEX_HOME, CLAUDE_CONFIG_DIR or GROK_HOME "
                 "and pass codex+CODEX_HOME, claude+CLAUDE_CONFIG_DIR or grok+GROK_HOME. "
                 "A program can be signed out even when access.py exits 0. "
                 "Check that providers.<name>.state is signed_in.")
        if helping:
            try:
                print(usage, flush=True)
            except (BrokenPipeError, ValueError):
                closed_pipe("usage")
            raise SystemExit(0)
        with suppress(BrokenPipeError, ValueError):
            if sys.argv[invalid] in help_flags:
                reason = "is a help flag. Use -h or --help alone, or remove the flag to check programs."
            elif sys.argv[invalid].startswith("-"):
                reason = "is an unsupported flag. access.py only accepts -h or --help; remove the flag to check programs."
            elif re.search(r"[\\/]", sys.argv[invalid]):
                reason = ("looks like a path. Add the program's folder to PATH using an absolute path. "
                          "Pass only the program name, such as codex.")
            elif re.fullmatch(NAME + r"\.exe", sys.argv[invalid], re.I):
                reason = "ends in .exe. Use the lowercase name without the extension, as in access.py codex."
            elif "," in sys.argv[invalid]:
                reason = "contains a comma. Separate program names with spaces, as in access.py codex claude."
            elif "+" in sys.argv[invalid]:
                reason = ("is not a supported second-account name. "
                          "Use codex+CODEX_HOME, claude+CLAUDE_CONFIG_DIR or grok+GROK_HOME.")
            else:
                reason = ("is not a valid program name. "
                          "Use 1 to 32 characters (a-z, 0-9 or hyphens), starting with a letter.")
            # With stderr missing, print(file=None) writes to stdout.
            if sys.stderr is not None:
                print(f"No programs were checked because argument {invalid} {reason}", file=sys.stderr)
                print(usage, file=sys.stderr)
        raise SystemExit(2)
    try:
        print(json.dumps(observe(sys.argv[1:] or COMMANDS), separators=(",", ":")), flush=True)
    except (BrokenPipeError, ValueError):
        closed_pipe("report")
