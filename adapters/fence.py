#!/usr/bin/env python3
"""Run a program that can write only inside the folders you name.

    python3 -I fence.py --write FOLDER [--write FOLDER ...] [--local] -- PROGRAM [ARGUMENT ...]
    python3 -I fence.py --write FOLDER [--write FOLDER ...] --serve

It can still read what you can read, and use the network. On Linux, /tmp and
/run/user are empty for it. The exit code is its own. Its output ends only when
all that it started is gone, even after a kill.

With --local it has no network. On this computer it reaches only the servers
that it starts itself. On Linux, all of /run is empty for it then.

With --serve, an agent runs shell commands like that. This is then a server for
the Model Context Protocol with one tool, "run". Commands start in the first
folder.

Uses sandbox-exec on macOS and bubblewrap on Linux. When the fence cannot start,
the program does not run and the exit code is not 0. To tell the two apart, run
a program that ends with a code of your choice first, such as sh -c "exit 7".
"""

import argparse
from collections import deque
from contextlib import suppress
import ctypes
import errno
import fcntl
import heapq
import json
import math
import os
from pathlib import Path
import re
import select
import shutil
import signal
import socket
import subprocess
import sys
import time
import weakref

# The last rule that fits counts. Whoever cannot write here can ask a program
# outside to do it, so mounting, preferences, other apps, their sockets and
# their memory are closed too. So are XPC services: macOS starts them outside,
# also one that the program brings under a known name. WebKit needs some, so it
# does not work in here. Only the terminals that it opens itself are its own.
RULES = """(version 1)
(allow default)
(deny file-write* file-mount user-preference-write appleevent-send lsopen signal mach-priv-task-port)
(allow signal mach-priv-task-port (target same-sandbox))
(deny network-outbound (remote unix-socket))
(allow network-outbound (literal "/private/var/run/mDNSResponder"))
(deny mach-lookup)
(deny mach-register)
(allow file-write* (literal "/dev/null") (literal "/dev/tty") (literal "/dev/ptmx") (subpath "/dev/fd")
  (require-all (regex #"^/dev/ttys[0-9]+$") (extension "com.apple.sandbox.pty")))
"""
# Services of macOS can use the network for a program, so all are closed but
# these: what changed in a folder, who the user is, and where the processes of
# Chromium meet. Found by closing all and opening one after the other until
# headless Chromium, Node, npm, Git, Cargo and Python worked. A server that was
# there before can pass things on, as a proxy does, so its port is closed.
LOCAL = """(deny network-outbound mach-lookup mach-register)
(deny network-outbound (remote unix-socket))
(allow network-outbound (remote tcp4 "localhost:*") (remote tcp6 "localhost:*") (remote udp4 "localhost:*") (remote udp6 "localhost:*"))
{}
"""
# Open with and without a network. They come after the rules that close all services.
SERVICES = """(allow mach-lookup mach-register (global-name-regex #"^org[.]chromium[.]Chromium[.]MachPortRendezvousServer[.][0-9]+$"))
(allow mach-lookup (global-name "com.apple.FSEvents") (global-name "com.apple.system.opendirectoryd.libinfo")
  (global-name (string-append (param "NAME") "-")))
"""
# Without the last line, the folder itself could make way for a link.
FOLDER = """(allow file-write* network-outbound (subpath (param "{0}")))
(deny file-write-unlink (literal (param "{0}")))
"""
# Of the Model Context Protocol. A newer client asks for more and then takes one of these.
VERSIONS = "2025-11-25", "2025-06-18"
# Claude Code and Codex cut the middle out of an answer with more than 10,000 characters.
KEPT = 8000
# Claude Code waits half an hour for a server that says nothing.
LONGEST = 1200
# A line without an end is not kept without end either.
LONGEST_LINE = 1 << 20
PARSE_ERROR = json.dumps({"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": "Parse error"}}) + "\n"
BLOCKED_SOCKETS = (
    "/run/dbus/system_bus_socket",  # Services outside act on what they hear there, such as to power off.
    "/run/docker.sock",
    "/run/systemd/journal/dev-log",
    "/run/systemd/journal/socket",
    "/run/systemd/journal/stdout",
)
# On macOS and Linux, select cannot watch a file descriptor numbered this high.
SELECT_FDS = 1 << 10
RUN = {
    "name": "run",
    "description": (
        "Run a shell command in the project folder, in a place where Chromium can start. On macOS, WebKit cannot. It has no"
        " network. On this computer it reaches only servers that it starts itself, and those end with it. You get its exit code"
        " and the end of its output."),
    "inputSchema": {
        "type": "object",
        "properties": {
            "command": {"type": "string"},
            "seconds": {"type": "number", "minimum": 1, "maximum": LONGEST, "default": 120, "description": "How long it may take."},
        },
        "required": ["command"],
    },
}


def aside(watch, *what):
    """Watch from a process that nobody waits for. The output stays open that long."""
    pid = os.fork()
    if not pid:
        try:
            watching = os.fork()
        except OSError:
            os._exit(1)
        if not watching:  # A child of its own would keep a program waiting that waits for all of them.
            try:
                os.setsid()
                watch(*what)
            finally:
                os._exit(0)
        os._exit(0)
    if os.waitpid(pid, 0)[1]:
        raise OSError("the watcher did not start; wait for other programs to finish or end some to free a process, then retry")


def end_the_rest(name, *starters):
    """End what is left in the fence called NAME when one of these processes is
    gone. A program can leave its group and its parent, but not its fence."""
    events = [select.kevent(pid, select.KQ_FILTER_PROC, select.KQ_EV_ADD, select.KQ_NOTE_EXIT) for pid in starters]
    with suppress(ProcessLookupError):  # A starter that is already gone needs cleanup now.
        select.kqueue().control(events, 1)
    ask = ctypes.CDLL(None).sandbox_check
    ask.argtypes = ctypes.c_int, ctypes.c_char_p, ctypes.c_int
    own, other = ctypes.c_char_p(name.encode()), ctypes.c_char_p((name + "-").encode())

    def refused(pid, service):  # 2 asks about a service, 1 << 30 keeps it out of the system's log.
        return ask(pid, b"mach-lookup", 2 | 1 << 30, service)

    pause, ended = 0.1, set()
    while True:
        listed = []
        with suppress(OSError, subprocess.CalledProcessError):  # Those that are left may have used up all the processes that the user can have.
            listed = subprocess.run(["/bin/ps", "-Axo", "pid="], stdout=subprocess.PIPE, check=True).stdout.split()
        held = not listed  # It lists at least itself, so it failed. That does not mean that all are gone.
        # Another fence may refuse everything. Only this one tells the two names apart.
        inside = [pid for pid in map(int, listed) if refused(pid, own) > 0 and refused(pid, other) == 0]
        held |= ended.issuperset(inside)  # Those still there need time to go. A new one may start more, so it gets none.
        ended.update(inside)
        for pid in inside:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            except PermissionError:  # It runs as another user now. The others still have to end.
                held = True
        if listed and not inside:
            return
        if held:
            time.sleep(pause)
            pause = min(2 * pause, 1)


def on_mac(folders, program, local=False):
    import termios

    name = "spool-fence-" + os.urandom(8).hex()
    rules, settings = [RULES], ["-D", "NAME=" + name]
    if local:
        # On macOS 27, netstat gets an empty list and no error below a program
        # without a developer's signature, such as a Spool built here. So this asks
        # nettop, and a server of our own has to be in its list.
        retry = "Check /usr/bin/nettop -L 1 -n -J state for errors, then retry."
        with socket.create_server(("127.0.0.1", 0)) as server:
            own = "tcp", str(server.getsockname()[1])
            try:
                listed = subprocess.run(["/usr/bin/nettop", "-L", "1", "-n", "-J", "state"], stdout=subprocess.PIPE, check=True, timeout=10).stdout
            except OSError as error:
                raise OSError(f"nettop did not start: {error}. {retry}") from error
            except subprocess.TimeoutExpired as error:
                raise OSError(f"nettop did not finish within 10 seconds. {retry}") from error
            except subprocess.CalledProcessError as error:
                raise OSError(f"nettop exited with status {error.returncode}. {retry}") from error
        taken = {*re.findall(r"^(tcp|udp).*[.:](\d+)<->[*]", listed.decode(errors="replace"), re.M)}
        if own not in taken:
            raise OSError(f"nettop did not list this computer's own test server. {retry}")
        others = " ".join(f'(remote {kind}{ip} "localhost:{port}")' for kind, port in taken for ip in "46")
        rules.append(LOCAL.format(others and f"(deny network-outbound {others})"))  # Without a port, it would refuse all.
    else:  # It checks the certificates of https for programs such as gh.
        rules.append('(allow mach-lookup (global-name "com.apple.trustd.agent"))\n')
    rules.append(SERVICES)
    for number, folder in enumerate(folders):
        rules.append(FOLDER.format(f"FOLDER{number}"))
        settings += ["-D", f"FOLDER{number}={folder}"]
    # It could type into the terminal that this was started from.
    try:
        terminal = os.open("/dev/tty", os.O_RDWR)
    except OSError as error:
        if error.errno != errno.ENXIO:
            raise
    else:
        try:
            fcntl.ioctl(terminal, termios.TIOCNOTTY)
        finally:
            os.close(terminal)
    aside(end_the_rest, name, os.getpid(), os.getppid())
    return ["/usr/bin/sandbox-exec", *settings, "-p", "".join(rules), "--", *program]


def wait_for_the_rest(status, ours):
    """Bubblewrap ends all that is left in the fence, but does not wait for it.
    The first process in there is the last to go. The kernel sees to that."""
    os.close(ours)
    with open(status, "rb") as said:  # One JSON object for each line, until bubblewrap ends.
        try:
            first = json.loads(said.readline() or "{}").get("child-pid")
        except (AttributeError, ValueError):
            first = None
        pidfd = None  # Opened while bubblewrap runs. Later, the number could belong to another process.
        if type(first) is int and first > 0:
            try:
                pidfd = os.pidfd_open(first)
            except ProcessLookupError:
                first = None  # It is gone already. In /proc, its number could soon name another process.
            except (AttributeError, OSError, OverflowError):
                pass  # Without a pidfd, use /proc below.
        while said.read(1 << 16):
            pass
    if type(first) is not int or first < 1:
        return
    if pidfd is not None:
        try:
            select.select([pidfd], [], [])
        except (OSError, ValueError):
            pass  # If select cannot watch this descriptor, use /proc below.
        else:
            return
        finally:
            os.close(pidfd)
    with suppress(OSError):
        pause = 0.001
        while Path(f"/proc/{first}/stat").read_text().rpartition(")")[2].split()[0] != "Z":
            time.sleep(pause)
            pause = min(2 * pause, 0.05)


def find_bubblewrap(folders):
    # An earlier command could have left a bwrap of its own where PATH looks.
    seen = set()
    writable = {Path(folder) for folder in folders}

    def inside(path):
        return path in writable or any(parent in writable for parent in path.parents)

    for place in dict.fromkeys(os.environ.get("PATH", os.defpath).split(os.pathsep)):
        if not os.path.isabs(place):  # The current folder could hold a bwrap from anyone.
            continue
        place = os.path.realpath(place)
        if place in seen:
            continue
        seen.add(place)
        if inside(Path(place)):
            continue
        found = shutil.which("bwrap", path=place)
        if found:
            target = Path(os.path.realpath(os.path.join(place, "bwrap")))
            if not inside(target):
                return str(target) if os.path.islink(found) else found
    raise OSError("no bwrap on PATH outside the folders to write in; install bubblewrap or add its folder outside those folders to PATH")


def on_linux(folders, program, local=False, bwrap=None):
    if bwrap is None:
        bwrap = find_bubblewrap(folders)
    status, ours = os.pipe()
    try:
        os.set_inheritable(ours, True)
        aside(wait_for_the_rest, status, ours)
    except OSError:
        os.close(status)
        os.close(ours)
        raise
    # Sockets of other programs are mostly in these two.
    places = "/tmp", "/run" if local else "/run/user"
    empty = [place for place in places if os.path.isdir(place)]
    hidden = [word for place in empty for word in ("--tmpfs", place)]
    temporary = os.environ.get("TMPDIR", "")  # A program counts on this one being there.
    temporary_path = Path(os.path.normpath(temporary))
    # Bubblewrap also makes what is missing on the way there. Outside a hidden place, it cannot.
    above = [os.path.normpath(folder) for folder in Path(temporary).parents]
    made = [word for place in (*places, "/dev/shm") if temporary_path.is_relative_to(place)
            and all(Path(folder).is_relative_to(place) or os.path.isdir(folder) for folder in above) for word in ("--dir", temporary)]
    hidden += made
    binds = ["--unshare-net"] * local
    empty_parents = [(place, {str(parent) for parent in Path(place).parents}) for place in empty]
    # By its name, a folder could be another one by the next call of a server.
    # Bubblewrap closes what is open here before the program starts.
    for folder, held in folders.items():
        os.set_inheritable(held, True)
        binds += ("--bind-fd", str(held), folder)
        # Binding it would show them again. A folder inside them comes later.
        inside = [place for place, parents in empty_parents if folder in parents]
        binds += [word for place in inside for word in ("--tmpfs", place)]
        if any(temporary_path.is_relative_to(place) for place in inside):
            binds += made
    for path in BLOCKED_SOCKETS:
        # A folder to write in that holds it would show it again, so then it is covered later.
        shown = path in folders or any(str(parent) in folders for parent in Path(path).parents)
        if (shown or not local) and os.path.exists(path):
            (binds if shown else hidden).extend(("--ro-bind", "/dev/null", path))
    return [
        bwrap, "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", *hidden,
        *binds, "--unshare-ipc", "--unshare-pid", "--die-with-parent", "--new-session", "--json-status-fd", str(ours), "--", *program,
    ]


def end_inheritance():
    """Keep what the launcher had open from crossing an exec."""
    try:
        names = os.listdir("/dev/fd")
    except OSError:
        names = map(str, range(3, os.sysconf("SC_OPEN_MAX")))
    for name in names:
        with suppress(ValueError, OSError):
            fd = int(name)
            if fd > 2:
                os.set_inheritable(fd, False)


def enter(folders, program, local, environment=None, bwrap=None):
    """Become this program, in the fence."""
    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    if sys.platform == "darwin":
        argv = on_mac(folders, program, local)
    else:
        argv = on_linux(folders, program, local, bwrap)
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)  # Python ignores it, and `| head` relies on it.
    signal.signal(signal.SIGXFSZ, signal.SIG_DFL)  # Python ignores this too. Past `ulimit -f`, it ends a program.
    if environment is None:
        os.execv(argv[0], argv)
    else:
        os.execve(argv[0], argv, environment)


class Call:
    """A command in the fence, until all that it started is gone."""

    def __init__(self, request, folders, room, command, seconds, running=(), bwrap=None):
        self.request, self.seconds, self.ends = request, seconds, time.monotonic() + seconds
        self.size, self.kept, self.length = 0, deque(), 0
        self.output, theirs = os.pipe()  # One for all it says, in the order it was said.
        try:
            if self.output >= SELECT_FDS:
                raise OSError("select cannot watch the output of another command")
            self.pid = os.fork()
        except OSError:
            os.close(self.output)
            os.close(theirs)
            raise
        if not self.pid:
            try:
                for call in running:
                    with suppress(OSError):
                        os.close(call.output)
                with suppress(OSError):
                    os.close(self.output)
                null = os.open(os.devnull, os.O_RDONLY)
                for stream, file in enumerate((null, theirs, theirs)):
                    os.dup2(file, stream)
                    os.set_inheritable(stream, True)
                if null > 2:
                    with suppress(OSError):
                        os.close(null)
                os.chdir(room)
                inherit = "HOME", "LANG", "LC_ALL", "LC_CTYPE", "PATH", "TERM", "TMPDIR", "TZ", "USER", "LOGNAME"
                environment = {key: os.environ[key] for key in inherit if key in os.environ}
                enter(folders, ["/bin/sh", "-c", '/bin/sh -c "$1"; exit $?', "sh", command], True, environment=environment, bwrap=bwrap)
            except Exception as error:
                long = getattr(error, "errno", None) == errno.E2BIG
                advice = ". Write long text to files in parts and use those in a shorter command." if long else ""
                print(f"The command did not start, so it changed nothing: {error}{advice}", file=sys.stderr, flush=True)
            finally:
                os._exit(69)
        os.close(theirs)

    def fileno(self):
        return self.output

    def read(self):
        """Take what it said by now. That is nothing only at its end."""
        said = os.read(self.output, 1 << 16)
        if said:
            self.size += len(said)
            if len(said) >= KEPT:
                self.kept.clear()
                self.length = 0
            if len(said) >= 512:
                self.kept.append((said[-KEPT:] if len(said) >= KEPT else said, 0))
            elif self.kept and type(last := self.kept[-1][0]) is bytearray and len(last) < 1024:
                last += said  # A piece for every short write would take far more room than what it says.
            else:
                self.kept.append((bytearray(said), 0))
            self.length += min(len(said), KEPT)
            while self.length > KEPT:
                first, at = self.kept[0]
                left = len(first) - at
                if left <= self.length - KEPT:
                    self.length -= left
                    self.kept.popleft()
                else:
                    self.kept[0] = first, at + self.length - KEPT
                    self.length = KEPT
        return said

    def stop(self):
        if self.ends != float("inf"):
            with suppress(ProcessLookupError):
                os.kill(self.pid, signal.SIGKILL)
            self.ends = float("inf")

    def result(self):
        os.close(self.output)
        code = os.waitstatus_to_exitcode(os.waitpid(self.pid, 0)[1])
        late = self.ends == float("inf") and code == -signal.SIGKILL  # It may have ended by itself just before.
        text = (f"Stopped after {self.seconds:g} seconds, with all that it started. Changes already made are kept. Check them before retrying."
                + (f" For longer commands, set seconds up to {LONGEST}." if self.seconds < LONGEST else " It already had the most time allowed.")
                + " Split commands that need longer.") if late else f"Exit code {code if code >= 0 else 128 - code}."
        kept = b"".join(part if at == 0 else part[at:] for part, at in self.kept)
        if self.size > KEPT:
            kept = re.sub(rb"^[\x80-\xbf]{1,3}", b"", kept)  # The cut can be inside a character. Its rest says nothing.
            text += f" The first {self.size - len(kept)} bytes of its output are left out; what follows is the end. Write long output to a file and read that file in parts."
        return {"content": [{"type": "text", "text": text + "\n" + kept.decode(errors="replace")}], "isError": late or code != 0}


def serve(folders, room, bwrap=None):
    """Give an agent the tool until its input ends. Commands start in the room."""
    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    calls, by_id, rest, rest_size, cancelled = set(), {}, [], 0, object()
    deadlines, written = [], []
    watching = None  # What select waits for, until the calls change.
    overlong = False

    def finite_float(value):
        number = float(value)
        if not math.isfinite(number):
            raise ValueError(value)
        return number

    def say(request, **more):
        written.append(json.dumps({"jsonrpc": "2.0", "id": request, **more}) + "\n")

    def flush():
        if written:
            print("".join(written), end="", flush=True)
            written.clear()

    def shortened(value):  # The agent knows what it sent. To read all of it again only costs it room.
        if isinstance(value, str):
            return repr(value[:100]) + "..." * (len(value) > 100)
        shown = repr(value)
        return shown if len(shown) <= 100 else shown[:100] + "..."

    def frozen(value):
        if isinstance(value, list):
            return list, tuple(map(frozen, value))
        if isinstance(value, dict):
            return dict, frozenset((key, frozen(item)) for key, item in value.items())
        return ("number" if type(value) in (int, float) else type(value)), value

    def take(frame):
        nonlocal watching
        method, given = frame.get("method"), frame.get("params")
        given = given if isinstance(given, dict) else {}
        if method == "notifications/cancelled" and "id" not in frame and "requestId" in given:
            if call := by_id.pop(frozen(given["requestId"]), None):
                call.request = cancelled
                call.stop()
        if "id" not in frame:
            return
        if method == "initialize":
            asked = given.get("protocolVersion")
            result = {"protocolVersion": asked if asked in VERSIONS else VERSIONS[0],
                      "capabilities": {"tools": {}}, "serverInfo": {"name": "spool-fence", "version": "1"}}
        elif method == "ping":
            result = {}
        elif method == "tools/list":
            result = {"tools": [RUN]}
        elif method == "tools/call":
            words = given.get("arguments")
            words = words if isinstance(words, dict) else {}  # Or the agent would wait for an answer to this call.
            command, seconds = words.get("command"), words.get("seconds", 120)
            name = given.get("name")
            text = "Follow the schema of the tool."
            if isinstance(name, str) and name != "run":
                text = f'Unknown tool {shortened(name)}. Call "run" instead.'
            elif name == "run" and isinstance(command, str) and "\0" not in command and type(seconds) in (int, float) and 1 <= seconds <= LONGEST:
                try:
                    key = frozen(frame["id"])
                    if key in by_id:
                        raise OSError("a command with this request ID is still running")
                    call = Call(frame["id"], folders, room, command, seconds, calls, bwrap)
                    calls.add(call)
                    watching = None
                    reference = weakref.ref(call)
                    heapq.heappush(deadlines, (call.ends, id(reference), reference))
                    call.key = key
                    by_id[key] = call
                    return
                except OSError as error:  # No process or open file is left. The other calls go on.
                    text = f"The command did not start: {error}. Wait for running commands to finish or cancel them, then retry."
            elif name == "run" and isinstance(command, str) and "\0" in command:
                text = "The command contains a NUL character. Remove it and retry."
            elif name == "run" and type(seconds) in (int, float) and seconds < 1:
                text = f"Seconds must be at least 1. Retry with a value from 1 to {LONGEST}."
            elif name == "run" and type(seconds) in (int, float) and LONGEST < seconds:
                text = f"Seconds must be at most {LONGEST}. Split commands that need longer."
            result = {"content": [{"type": "text", "text": text}], "isError": True}
        else:
            say(frame["id"], error={"code": -32601, "message": f"Method not found: {shortened(method)}. Use initialize, ping, tools/list, or tools/call."})
            return
        say(frame["id"], result=result)

    with suppress(BrokenPipeError, ConnectionResetError, KeyboardInterrupt):  # The agent is gone.
        while True:
            if not calls:
                deadlines.clear()
            elif len(deadlines) > 2 * len(calls):
                deadlines[:] = [item for item in deadlines if item[2]() in calls]
                heapq.heapify(deadlines)
            while True:
                now = time.monotonic() if deadlines else None  # Only a call that waits on time needs the clock.
                while deadlines:
                    ends, _, reference = deadlines[0]
                    call = reference()
                    if call in calls:
                        if ends > now:
                            break
                        call.stop()
                    heapq.heappop(deadlines)
                if not written:
                    break
                flush()  # A slow agent can hold this up past the next deadline, so look again.
            wait = min(deadlines[0][0] - now if deadlines else 3600, 3600)
            watching = watching or [0, *calls]
            ready = select.select(watching, [], [], wait)[0]
            for call in ready:
                if call != 0 and not call.read():
                    calls.remove(call)
                    watching = None
                    request = call.request
                    if by_id.get(call.key) is call:  # Once cancelled, its ID can belong to a newer one.
                        del by_id[call.key]
                    result = call.result()
                    if request is not cancelled:
                        say(request, result=result)
            if 0 in ready:
                try:
                    said = os.read(0, 1 << 16)
                except OSError:
                    flush()
                    break
                if not said:
                    if rest:
                        written.append(PARSE_ERROR)
                    flush()
                    break
                if overlong:
                    at = said.find(b"\n")
                    if at < 0:
                        continue
                    said, overlong = said[at + 1:], False
                    if not said:
                        continue
                parts = said.split(b"\n")
                if len(parts) == 1:
                    rest_size += len(said)
                    if rest_size > LONGEST_LINE:
                        written.append(PARSE_ERROR)
                        rest.clear()
                        rest_size, overlong = 0, True
                    elif len(said) < 512 and rest and type(last := rest[-1]) is bytearray and len(last) < 1024:
                        last += said  # As in Call.read, a piece for every short read would take far more room.
                    else:
                        rest.append(bytearray(said) if len(said) < 512 else said)
                    continue
                first, tail = parts[0], parts[-1]
                if rest:
                    if rest_size + len(first) > LONGEST_LINE:
                        first = None
                    else:
                        rest.append(first)
                        first = b"".join(rest)
                    rest.clear()
                    rest_size = 0
                parts[0] = first
                for at in range(len(parts) - 1):
                    line = parts[at]
                    try:
                        if not line or len(line) > LONGEST_LINE:
                            raise ValueError(line)
                        take(json.loads(line, parse_constant=finite_float, parse_float=finite_float))
                    except (AttributeError, RecursionError, ValueError):  # Not JSON, or no object where one belongs.
                        written.append(PARSE_ERROR)
                if tail:
                    rest.append(tail)
                    rest_size = len(tail)
    for call in calls:
        call.stop()
    for call in calls:
        while call.read():
            pass
        call.result()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("--write", action="append", default=[], metavar="FOLDER", help="a folder it may change")
    parser.add_argument("--local", action="store_true", help="no network, and on this computer only the servers it starts itself")
    parser.add_argument("--serve", action="store_true", help="let an agent run commands like that, over the Model Context Protocol")
    parser.add_argument("program", nargs="*", help="after --, what to run")
    args = parser.parse_args()
    if args.serve == bool(args.program) or args.serve and not args.write:
        parser.error("Use -- PROGRAM to run a program, or --write FOLDER --serve to start a server. Do not combine --serve with a program.")
    args.write = list(dict.fromkeys(args.write))
    for folder in args.write:
        if not os.path.exists(folder):
            parser.exit(69, f"A folder to write in is missing: {folder}. Create it or name an existing folder.\n")
        if not os.path.isdir(folder):
            parser.exit(69, f"A path to write in is not a folder: {folder}. Name a folder instead.\n")
    end_inheritance()
    # Held once for all calls of a server. An agent could put a link in their place later.
    # An outer folder goes first. After one inside it, it would undo the rules of that one.
    given = [os.path.realpath(folder) for folder in args.write]
    folders = {}
    try:
        for folder in sorted({*given}):
            held = os.open(folder, os.O_RDONLY | os.O_DIRECTORY)
            if held < 3:
                moved = fcntl.fcntl(held, fcntl.F_DUPFD, 3)
                os.set_inheritable(moved, False)
                os.close(held)
                held = moved
            folders[folder] = held
    except OSError as error:
        for held in folders.values():
            os.close(held)
        parser.exit(69, f"Could not open a folder to write in: {error}. Check its access permissions or name another folder, then retry.\n")
    if args.serve:
        try:
            bwrap = None if sys.platform == "darwin" else find_bubblewrap(folders)
        except OSError as error:
            parser.exit(69, f"Could not start the fence: {error}\n")
        with suppress(OSError):  # The launcher may have set it not to block. A full pipe would then end the server.
            os.set_blocking(1, True)
        serve(folders, folders[given[0]], bwrap)
        try:
            print(end="", flush=True)
        except OSError:  # The agent is gone. At exit, Python would try to tell it again and end with 120.
            os.dup2(os.open(os.devnull, os.O_WRONLY), 1)
    else:
        try:
            enter(folders, args.program, args.local)
        except OSError as error:
            parser.exit(69, f"Could not start the fence: {error}\n")


if __name__ == "__main__":
    main()
