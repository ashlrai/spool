#!/usr/bin/env python3
"""Run a program that can write only inside the folders you name.

    python3 -I fence.py --write FOLDER [--write FOLDER ...] -- PROGRAM [ARGUMENT ...]

It can still read what you can read, and use the network. On Linux, /tmp and
/run/user are empty for it. The exit code is its own. Its output ends only when
all that it started is gone, even after a kill.

Uses sandbox-exec on macOS and bubblewrap on Linux. When the fence cannot start,
the program does not run and the exit code is not 0. To tell the two apart, run
a program that ends with a code of your choice first, such as sh -c "exit 7".
"""

import argparse
from contextlib import suppress
import ctypes
import json
import os
from pathlib import Path
import select
import shutil
import signal
import subprocess
import sys
import time

# The last rule that fits counts. Whoever cannot write here can ask a program
# outside to do it, so mounting, preferences, other apps, their sockets and
# their memory are closed too. Only the terminals that it opens itself are its own.
RULES = """(version 1)
(allow default)
(deny file-write* file-mount user-preference-write appleevent-send lsopen signal mach-priv-task-port)
(allow signal mach-priv-task-port (target same-sandbox))
(deny network-outbound (remote unix-socket))
(allow network-outbound (literal "/private/var/run/mDNSResponder"))
(deny mach-lookup (global-name (param "NAME")))
(allow file-write* (literal "/dev/null") (literal "/dev/tty") (literal "/dev/ptmx") (subpath "/dev/fd")
  (require-all (regex #"^/dev/ttys[0-9]+$") (extension "com.apple.sandbox.pty")))
"""
# Without the last line, the folder itself could make way for a link.
FOLDER = """(allow file-write* network-outbound (subpath (param "{0}")))
(deny file-write-unlink (literal (param "{0}")))
"""


def aside(watch, *what):
    """Watch from a process that nobody waits for. The output stays open that long."""
    if not os.fork():
        if not os.fork():  # A child of its own would keep a program waiting that waits for all of them.
            os.setsid()
            watch(*what)
        os._exit(0)
    os.wait()


def end_the_rest(name, *starters):
    """End what is left in the fence called NAME when one of these processes is
    gone. A program can leave its group and its parent, but not its fence."""
    events = [select.kevent(pid, select.KQ_FILTER_PROC, select.KQ_EV_ADD, select.KQ_NOTE_EXIT) for pid in starters]
    select.kqueue().control(events, 1)
    ask = ctypes.CDLL(None).sandbox_check
    ask.argtypes = ctypes.c_int, ctypes.c_char_p, ctypes.c_int

    def refused(pid, service):  # 2 asks about a service, 1 << 30 keeps it out of the system's log.
        return ask(pid, b"mach-lookup", 2 | 1 << 30, ctypes.c_char_p(service.encode()))

    while True:
        listed = []
        with suppress(OSError):  # Those that are left may have used up all the processes that the user can have.
            listed = subprocess.run(["/bin/ps", "-Axo", "pid="], stdout=subprocess.PIPE).stdout.split()
        if not listed:  # It lists at least itself, so it failed. That does not mean that all are gone.
            time.sleep(0.1)
            continue
        # Another fence may refuse everything. Only this one tells the two names apart.
        inside = [pid for pid in map(int, listed) if refused(pid, name) and not refused(pid, name + "-")]
        for pid in inside:
            with suppress(ProcessLookupError):
                os.kill(pid, signal.SIGKILL)
        if not inside:
            return


def on_mac(folders, program):
    import fcntl
    import termios

    name = "spool-fence-" + os.urandom(8).hex()
    rules, settings = RULES, ["-D", "NAME=" + name]
    for number, folder in enumerate(folders):
        rules += FOLDER.format(f"FOLDER{number}")
        settings += ["-D", f"FOLDER{number}={folder}"]
    with suppress(OSError):  # It could type into the terminal that this was started from.
        fcntl.ioctl(os.open("/dev/tty", os.O_RDWR), termios.TIOCNOTTY)
    aside(end_the_rest, name, os.getpid(), os.getppid())
    return ["/usr/bin/sandbox-exec", *settings, "-p", rules, *program]


def wait_for_the_rest(status, ours):
    """Bubblewrap ends all that is left in the fence, but does not wait for it.
    The first process in there is the last to go. The kernel sees to that."""
    os.close(ours)
    with open(status) as said:  # One JSON object for each line, until bubblewrap ends.
        first = json.loads(said.readline() or "{}").get("child-pid")
        said.read()
    with suppress(OSError):
        while Path(f"/proc/{first}/stat").read_text().rpartition(")")[2].split()[0] != "Z":
            time.sleep(0.001)


def on_linux(folders, program):
    status, ours = os.pipe()
    os.set_inheritable(ours, True)
    aside(wait_for_the_rest, status, ours)
    # Sockets of other programs are mostly in these two.
    hidden = [word for place in ("/tmp", "/run/user") if os.path.isdir(place) for word in ("--tmpfs", place)]
    if os.path.exists("/run/docker.sock"):
        hidden += ["--ro-bind", "/dev/null", "/run/docker.sock"]
    return [
        shutil.which("bwrap"), "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", *hidden,
        *(word for folder in folders for word in ("--bind", folder, folder)),
        "--unshare-pid", "--die-with-parent", "--new-session", "--json-status-fd", str(ours), "--", *program,
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("--write", action="append", default=[], metavar="FOLDER", help="a folder it may change")
    parser.add_argument("program", nargs="+", help="after --, what to run")
    args = parser.parse_args()
    mac, reason = sys.platform == "darwin", None
    if not mac and not shutil.which("bwrap"):
        reason = "Install bubblewrap. Its program bwrap keeps this one inside its folders."
    elif not all(map(os.path.exists, args.write)):
        reason = "A folder to write in is missing."
    if reason:
        print(reason, file=sys.stderr)
        sys.exit(69)
    # An outer folder goes first. After one inside it, it would undo the rules of that one.
    argv = (on_mac if mac else on_linux)(sorted(set(map(os.path.realpath, args.write))), args.program)
    os.execv(argv[0], argv)


if __name__ == "__main__":
    main()
