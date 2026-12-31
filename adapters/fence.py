#!/usr/bin/env python3
"""Run a program that can write only inside the folders you name.

    python3 -I fence.py --write FOLDER [--write FOLDER ...] [--local] -- PROGRAM [ARGUMENT ...]
    python3 -I fence.py --write FOLDER [--write FOLDER ...] --serve

It can still read what you can read, and use the network. On Linux, /tmp,
/run/user and the folders where Docker Desktop, LXD, Incus, libvirt and Podman
listen are empty for it. The exit code is its own. Its output ends only when all that it started is gone, even
after a kill.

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
import unicodedata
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
(deny mach-lookup (global-name (param "NAME")) (xpc-service-name-prefix ""))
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
(allow mach-lookup mach-register (global-name-regex #"[.]MachPortRendezvousServer[.][0-9]+$"))
(allow mach-lookup (global-name "com.apple.FSEvents") (global-name "com.apple.system.opendirectoryd.libinfo")
  (global-name (string-append (param "NAME") "-")))
"""
# Without the last line, the folder itself could make way for a link.
FOLDER = """(allow file-write* network-outbound (subpath (param "{0}")))
(deny file-write-unlink (literal (param "{0}")))
"""
# Whoever may ask one of these for a container or a virtual computer can write
# anywhere outside. The socket of Docker itself is a file in /run.
HOSTS = ("/run/libvirt", "/run/podman", "/run/containerd", "/run/crio", "/var/lib/lxd", "/var/snap/lxd/common",
         "/var/lib/incus", "/var/lib/incus-user")
# Of the Model Context Protocol. A newer client asks for more and then takes one of these.
VERSIONS = "2025-11-25", "2025-06-18"
# Claude Code and Codex cut the middle out of an answer with more than 10,000 characters.
KEPT = 8000
# Claude Code waits half an hour for a server that says nothing.
LONGEST = 1200
# A line without an end is not kept without end either.
LONGEST_LINE = 1 << 20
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
            os.setsid()
            watch(*what)
        os._exit(0)
    if os.waitpid(pid, 0)[1]:
        raise OSError("the watcher did not start")


def end_the_rest(name, *starters):
    """End what is left in the fence called NAME when one of these processes is
    gone. A program can leave its group and its parent, but not its fence."""
    events = [select.kevent(pid, select.KQ_FILTER_PROC, select.KQ_EV_ADD, select.KQ_NOTE_EXIT) for pid in starters]
    with suppress(OSError):  # One may be gone already. Then there is nothing to wait for.
        select.kqueue().control(events, 1)
    ask = ctypes.CDLL(None).sandbox_check
    ask.argtypes = ctypes.c_int, ctypes.c_char_p, ctypes.c_int
    own, other = ctypes.c_char_p(name.encode()), ctypes.c_char_p((name + "-").encode())

    def refused(pid, service):  # 2 asks about a service, 1 << 30 keeps it out of the system's log.
        return ask(pid, b"mach-lookup", 2 | 1 << 30, service)

    while True:
        listed = []
        with suppress(OSError):  # Those that are left may have used up all the processes that the user can have.
            listed = subprocess.run(["/bin/ps", "-Axo", "pid="], stdout=subprocess.PIPE).stdout.split()
        if not listed:  # It lists at least itself, so it failed. That does not mean that all are gone.
            time.sleep(0.1)
            continue
        # Another fence may refuse everything. Only this one tells the two names apart.
        inside = [pid for pid in map(int, listed) if refused(pid, own) > 0 and refused(pid, other) == 0]
        for pid in inside:
            with suppress(ProcessLookupError):
                os.kill(pid, signal.SIGKILL)
        if not inside:
            return


def on_mac(folders, program, local=False):
    import fcntl
    import termios

    name = "spool-fence-" + os.urandom(8).hex()
    rules, settings = RULES, ["-D", "NAME=" + name]
    if local:
        # On macOS 27, netstat gets an empty list and no error below a program
        # without a developer's signature, such as a Spool built here. So this asks
        # nettop, and a server of our own has to be in its list.
        with socket.create_server(("127.0.0.1", 0)) as server:
            own = "tcp", str(server.getsockname()[1])
            listed = subprocess.run(["/usr/bin/nettop", "-L", "1", "-n", "-J", "state"], stdout=subprocess.PIPE, check=True).stdout
        taken = {*re.findall(r"^(tcp|udp).*[.:](\d+)<->[*]", listed.decode(errors="replace"), re.M)}
        if own not in taken:
            raise OSError("macOS does not say which servers run on this computer")
        others = " ".join(f'(remote {kind}{ip} "localhost:{port}")' for kind, port in taken - {own} for ip in "46")
        rules += LOCAL.format(others and f"(deny network-outbound {others})")  # Without a port, it would refuse all.
    for number, folder in enumerate(folders):
        rules += FOLDER.format(f"FOLDER{number}")
        settings += ["-D", f"FOLDER{number}={folder}"]
    with suppress(OSError):  # It could type into the terminal that this was started from.
        tty = os.open("/dev/tty", os.O_RDWR)
        try:
            fcntl.ioctl(tty, termios.TIOCNOTTY)
        finally:
            os.close(tty)
    aside(end_the_rest, name, os.getpid(), os.getppid())
    return ["/usr/bin/sandbox-exec", *settings, "-p", rules, "--", *program]


def wait_for_the_rest(status, ours):
    """Bubblewrap ends all that is left in the fence, but does not wait for it.
    The first process in there is the last to go. The kernel sees to that."""
    os.close(ours)
    with open(status) as said:  # One JSON object for each line, until bubblewrap ends.
        try:
            first = json.loads(said.readline() or "{}").get("child-pid")
        except (AttributeError, ValueError):
            first = None
        said.read()
    # True would name process 1. Linux takes a signed 32-bit PID.
    if type(first) is not int or not 0 < first < (1 << 31):
        return
    try:
        pidfd = os.pidfd_open(first)
    except (AttributeError, OSError):
        with suppress(OSError):
            while Path(f"/proc/{first}/stat").read_text().rpartition(")")[2].split()[0] != "Z":
                time.sleep(0.001)
        return
    try:
        select.select([pidfd], [], [])
    finally:
        os.close(pidfd)


def on_linux(folders, program, local=False):
    # An earlier command could have left a bwrap of its own where PATH looks.
    path = [os.path.realpath(place) for place in os.environ.get("PATH", os.defpath).split(os.pathsep) if place]
    path = [(Path(place), Path(os.path.realpath(os.path.join(place, "bwrap")))) for place in path]
    writable = set(map(Path, folders))

    def outside(place):
        return place not in writable and writable.isdisjoint(place.parents)

    path = [str(place) for place, target in path if not writable or (outside(place) and outside(target))]
    bwrap = path and shutil.which("bwrap", path=os.pathsep.join(path))
    if not bwrap:
        raise OSError("no bwrap on PATH outside the folders to write in")
    status, ours = os.pipe()
    os.set_inheritable(ours, True)
    aside(wait_for_the_rest, status, ours)
    # Sockets of other programs are mostly in these. Docker Desktop has its own in
    # the home folder. The whole folder goes, so that it also holds when that
    # starts later.
    docker = (os.path.realpath(os.path.expanduser("~/.docker/" + name)) for name in ("desktop", "run"))
    # All of /run is empty without the network.
    hosts = (os.path.realpath(place) for place in HOSTS if not (local and place.startswith("/run/")))
    places = *docker, *hosts, "/tmp", "/run" if local else "/run/user"
    hidden, covered = [], []
    for place in places:
        if os.path.isdir(place):
            (hidden if writable.isdisjoint(Path(place).parents) else covered).extend(("--tmpfs", place))
    binds = ["--unshare-net"] * local
    # By its name, a folder could be another one by the next call of a server.
    # Bubblewrap closes what is open here before the program starts.
    for folder, held in folders.items():
        os.set_inheritable(held, True)
        binds += ("--bind-fd", str(held), folder)
    if not local and os.path.exists("/run/docker.sock"):
        (hidden if writable.isdisjoint(Path("/run/docker.sock").parents) else covered).extend((
            "--ro-bind", "/dev/null", "/run/docker.sock"))
    return [
        bwrap, "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", *hidden,
        # Without the last pair, root could mount all of it again and write.
        *binds, *covered, "--unshare-ipc", "--unshare-pid", "--die-with-parent", "--new-session", "--cap-drop", "ALL",
        "--json-status-fd", str(ours), "--", *program,
    ]


def enter(folders, program, local):
    """Become this program, in the fence."""
    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    argv = (on_mac if sys.platform == "darwin" else on_linux)(folders, program, local)
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)  # Python ignores it, and `| head` relies on it.
    os.execv(argv[0], argv)


class Call:
    """A command in the fence, until all that it started is gone."""

    def __init__(self, request, folders, room, command, seconds):
        self.request, self.seconds, self.ends = request, seconds, time.monotonic() + seconds
        self.size, self.kept, self.length, self.over = 0, deque(), 0, 0
        self.output, theirs = os.pipe()  # One for all it says, in the order it was said.
        try:
            self.pid = os.fork()
        except OSError:
            os.close(self.output)
            os.close(theirs)
            raise
        if not self.pid:
            try:
                for stream, file in enumerate((os.open(os.devnull, os.O_RDONLY), theirs, theirs)):
                    os.dup2(file, stream)
                os.chdir(room)
                enter(folders, ["/bin/sh", "-c", '/bin/sh -c "$1"; exit $?', "sh", command], True)
            except Exception as error:
                print(error, file=sys.stderr, flush=True)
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
            self.kept.append((said, 0))
            self.length += len(said)
            if b"\r" in said:
                self.fold()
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

    def fold(self):
        """Drop what is overwritten, so that it takes no room from what can still be read."""
        old = b"".join(part[at:] for part, at in self.kept)
        done, last, rest = old.rpartition(b"\r")  # What follows the last one may still grow.
        text = done.decode(errors="surrogateescape")  # So that bytes which are not UTF-8 stay as they were.
        shown = Call.folded(text)
        new = shown.encode(errors="surrogateescape") + last + rest
        self.over += len(text) - len(shown)
        self.size -= len(old) - len(new)
        self.length, self.kept = len(new), deque([(new, 0)])

    def stop(self):
        if self.ends != float("inf"):
            with suppress(ProcessLookupError):
                os.kill(self.pid, signal.SIGKILL)
            self.ends = float("inf")

    def result(self):
        os.close(self.output)
        code = os.waitstatus_to_exitcode(os.waitpid(self.pid, 0)[1])
        late = self.ends == float("inf") and code == -signal.SIGKILL  # It can end by itself before the kill.
        text = f"Stopped after {self.seconds:g} seconds, with all that it started." if late else f"Exit code {code if code >= 0 else 128 - code}."
        if self.size > self.length:
            text += f" The first {self.size - self.length} bytes of its output are left out; what follows is the end."
            text += " Write long output to a file and read that file in parts."
        kept = b"".join(part if at == 0 else part[at:] for part, at in self.kept).decode(errors="replace")
        shown = Call.folded(kept)
        if over := self.over + len(kept) - len(shown):
            text += f" Without {over} overwritten characters. To read those, pipe the output through tr '\\r' '\\n'."
        return {"content": [{"type": "text", "text": text + "\n" + shown}], "isError": late or code != 0}

    @staticmethod
    def folded(kept):
        """A carriage return moves to the start of the line and overwrites only as far as the new text reaches."""
        def width(ch):
            if unicodedata.combining(ch) or unicodedata.category(ch) in ("Mn", "Me", "Cf"):
                return 0
            return 2 if unicodedata.east_asian_width(ch) in ("W", "F") else 1

        shown = []
        for line in kept.split("\n"):
            body = line.rstrip("\r")
            if "\r" in body:
                chunks, covered = [], 0
                for part in reversed(body.split("\r")):
                    if not part or len(part) * 2 <= covered:
                        continue
                    if part.isascii():  # Each character counts as one column.
                        if len(part) > covered:
                            chunks.append(part[covered:])
                            covered = len(part)
                        continue
                    if covered:
                        col, at = 0, 0
                        while at < len(part) and col < covered:
                            col += width(part[at])
                            at += 1
                        while at < len(part) and width(part[at]) == 0:
                            at += 1
                        if col > covered:
                            chunks.append(" " * (col - covered))
                            covered = col
                        part = part[at:]
                    if part:
                        chunks.append(part)
                        covered += sum(map(width, part))
                line = "".join(chunks) + line[len(body):]
            shown.append(line)
        return "\n".join(shown)


def serve(folders, room):
    """Give an agent the tool until its input ends. Commands start in the room."""
    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    calls, by_id, rest, rest_size, cancelled = set(), {}, [], 0, object()
    deadlines = []
    overlong = False

    def finite_float(value):
        number = float(value)
        if not math.isfinite(number):
            raise ValueError(value)
        return number

    def say(request, **more):
        print(json.dumps({"jsonrpc": "2.0", "id": request, **more}), flush=True)

    def frozen(value):
        if isinstance(value, list):
            return list, tuple(map(frozen, value))
        if isinstance(value, dict):
            return dict, frozenset((key, frozen(item)) for key, item in value.items())
        return ("number" if type(value) in (int, float) else type(value)), value

    def take(frame):
        method, given = frame.get("method"), frame.get("params")
        given = given if isinstance(given, dict) else {}
        if "id" not in frame:
            if method == "notifications/cancelled" and "requestId" in given:
                for call in by_id.pop(frozen(given["requestId"]), ()):
                    call.request = cancelled
                    call.stop()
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
                text = f'Unknown tool {name!r}. Call "run" instead.'
            elif name == "run" and isinstance(command, str) and type(seconds) in (int, float) and 1 <= seconds <= LONGEST:
                key = frozen(frame["id"])
                try:
                    call = Call(frame["id"], folders, room, command, seconds)
                    calls.add(call)
                    reference = weakref.ref(call)
                    heapq.heappush(deadlines, (call.ends, id(reference), reference))
                    call.key = key
                    by_id.setdefault(key, set()).add(call)
                    return
                except OSError as error:  # No process or open file is left. The other calls go on.
                    text = f"The command did not start: {error}"
            result = {"content": [{"type": "text", "text": text}], "isError": True}
        else:
            say(frame["id"], error={"code": -32601, "message": f"Method not found: {method!r}. Use initialize, ping, tools/list, or tools/call."})
            return
        say(frame["id"], result=result)

    with suppress(ConnectionError, KeyboardInterrupt):  # The agent is gone.
        while True:
            if not calls:
                deadlines.clear()
            elif len(deadlines) > 2 * len(calls):
                deadlines[:] = [item for item in deadlines if item[2]() in calls]
                heapq.heapify(deadlines)
            now = time.monotonic() if deadlines else None  # Only a call that waits on time needs the clock.
            while deadlines:
                ends, _, reference = deadlines[0]
                call = reference()
                if call in calls:
                    if ends > now:
                        break
                    call.stop()
                heapq.heappop(deadlines)
            wait = min(deadlines[0][0] - now if deadlines else 3600, 3600)
            ready = select.select([0, *calls], [], [], wait)[0]
            for call in ready:
                if call != 0 and not call.read():
                    calls.remove(call)
                    request = call.request
                    if group := by_id.get(key := call.key):
                        group.discard(call)
                        if not group:
                            del by_id[key]
                    result = call.result()
                    if request is not cancelled:
                        say(request, result=result)
            if 0 in ready:
                try:
                    said = os.read(0, 1 << 16)
                except OSError:
                    break
                if not said:
                    if rest:
                        say(None, error={"code": -32700, "message": "Input ended mid-line. End each JSON request with a newline."})
                    break
                lines = said.split(b"\n")
                tail = lines.pop()  # Only the last part can be unfinished.
                for line in lines:
                    if overlong:  # We already reported this line.
                        overlong = False
                        continue
                    try:
                        if rest_size + len(line) > LONGEST_LINE:
                            raise ValueError(line)
                        if rest:
                            rest.append(line)
                            line = b"".join(rest)
                        take(json.loads(line, parse_constant=finite_float, parse_float=finite_float))
                    except (AttributeError, RecursionError, ValueError):  # Not JSON, or no object where one belongs.
                        say(None, error={"code": -32700, "message": "Parse error"})
                    rest.clear()
                    rest_size = 0
                if tail and not overlong:
                    rest_size += len(tail)
                    if rest_size > LONGEST_LINE:
                        say(None, error={"code": -32700, "message": "Parse error"})
                        rest.clear()
                        rest_size, overlong = 0, True
                    else:
                        rest.append(tail)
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
        parser.error("name a program after --, or start the server with --write FOLDER --serve")
    if sys.platform != "darwin" and not shutil.which("bwrap"):
        parser.exit(69, "Install bubblewrap. Its program bwrap keeps this one inside its folders.\n")
    for folder in args.write:
        if not os.path.exists(folder):
            parser.exit(69, f"A folder to write in is missing: {folder}. Create it or name an existing folder.\n")
        if not os.path.isdir(folder):
            parser.exit(69, f"A path to write in is not a folder: {folder}. Name a folder instead.\n")
    # Held once for all calls of a server. An agent could put a link in their place later.
    # An outer folder goes first. After one inside it, it would undo the rules of that one.
    given = [os.path.realpath(folder) for folder in args.write]
    try:
        folders = {folder: os.open(folder, os.O_RDONLY) for folder in sorted({*given})}
    except OSError as error:
        parser.exit(69, f"Could not open a folder to write in: {error}\n")
    if args.serve:
        serve(folders, folders[given[0]])
    else:
        enter(folders, args.program, args.local)


if __name__ == "__main__":
    main()
