"""Measure what can be made again on this computer, and take it away when asked.

Runs on its own as `python3 -I -S -`, here and on peers. The engine can put WORK,
TEMP and CACHES in front of it. It removes what is Spool's own and folders tagged
as a cache below a folder the operator listed, and only with --leftovers what
others left in the temp folder. It follows no link. It leaves alone what a program
has open, what somebody holds a lock on and what changed since it was measured.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
import re
import secrets
import shutil
import stat
import subprocess
import sys
import time

MAC, WINDOWS = sys.platform == "darwin", os.name == "nt"
if WINDOWS:
    import msvcrt
else:
    import fcntl

GIVEN = {name: globals().get(name) for name in ("WORK", "TEMP", "CACHES")}
# Where the system keeps what may be thrown away. TMPDIR can lead anywhere.
# The number is _CS_DARWIN_USER_TEMP_DIR, the temp folder of one user of a Mac.
TEMPS = [os.confstr(65537), "/tmp"] if MAC else ["/tmp", "/var/tmp"]
USER = getattr(os, "getuid", int)()
MB, HOUR = 1 << 20, 3600
TAG, SIGNATURE = "CACHEDIR.TAG", b"Signature: 8a477f597d28d172789f06886806bc55"
# In the file `lock` of every folder made for one program. src/storage.rs and
# worker.py write it, and hold that lock for as long as they need the folder.
NOTE = b"Spool made this folder for one program and removes it afterwards.\n"
# A folder on its way out. Found again, its removal was interrupted.
ASIDE = re.compile(r"\.spool-removing-[0-9a-f]{32}")
LOCK = re.compile(r"lock|\d+\.lock|\.cargo-.*lock")
NONE = dict(items=0, bytes=0, removable=0, freed=0)


class Row:
    """A folder that may go, or one that `stays` and only counts."""

    def __init__(self, kind, path, fits=None, quiet=0, dead=False, stays=False, build=False):
        self.kind, self.path, self.quiet, self.dead, self.stays = kind, path, quiet, dead, stays
        self.fits = fits or (lambda path: True)  # Is it still what it was taken for?
        self.build, self.within = build, False  # A build has its lock and its list beside it.


def key(info):
    return info.st_dev, info.st_ino


def ours(info):
    # On Windows a junction leads elsewhere, like a link.
    return info.st_uid == USER and not getattr(info, "st_file_attributes", 0) & 0x400


def folders(path):
    """The real folders in a folder that belong to this user. None behind a link."""
    if os.path.realpath(path) != path:
        return []
    try:
        with os.scandir(path) as items:
            return [i for i in items if i.is_dir(follow_symlinks=False) and ours(i.stat(follow_symlinks=False))]
    except OSError:
        return []


def start(path, size):
    """How a file begins, if it is a real file of this user."""
    try:
        info = os.lstat(path)
        if stat.S_ISREG(info.st_mode) and ours(info):
            with open(path, "rb") as file:
                return file.read(size)
    except OSError:
        pass
    return b""


def noted(path):
    return start(os.path.join(path, "lock"), len(NOTE)) == NOTE


def tagged(path):
    # Some tools tag a virtual environment as well.
    environment = os.path.lexists(os.path.join(path, "pyvenv.cfg"))
    return start(os.path.join(path, TAG), len(SIGNATURE)) == SIGNATURE and not environment


def gone(path, name):
    """Whether the repository of a check cache was deleted. An empty folder in
    its place may be where a disk belongs that is not connected."""
    try:
        repository = start(os.path.join(path, "repository"), 4096).decode()
        text = json.dumps(repository, ensure_ascii=False).encode()
        if not os.path.isabs(repository) or hashlib.sha256(text).hexdigest()[:16] != name:
            return False
        try:
            os.lstat(repository)
            return False
        except (FileNotFoundError, NotADirectoryError):
            above = os.path.dirname(repository)
        while not os.path.lexists(above) and os.path.dirname(above) != above:
            above = os.path.dirname(above)
        top = os.path.dirname(above) == above or above in ("/Volumes", "/mnt", "/media")
        return not top and bool(os.listdir(above))
    except (OSError, ValueError):
        return False


def laid(build):
    """When a check last took this build. Without a list, it was interrupted."""
    for beside in (".json", ".lock"):
        try:
            return os.lstat(build + beside).st_mtime
        except OSError:
            pass
    return 0


def opened():
    """What this user's other programs have open. None when that cannot be told."""
    if WINDOWS:
        return set()  # It refuses to move a folder that is in use.
    own = str(os.getpid()), key(os.stat("."))
    try:
        listed = set(open_on_mac() if MAC else open_on_linux())
    except (OSError, subprocess.SubprocessError, ValueError):
        return None
    # A list that lacks this program itself cannot be trusted.
    return {item for pid, item in listed if pid != own[0]} if own in listed else None


def open_on_mac():
    argv = ["/usr/sbin/lsof", "-n", "-P", "-w", "-F", "Di", "-u", str(USER)]
    out = subprocess.run(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                         timeout=60).stdout
    pid = disk = None
    for line in out.decode("ascii", "replace").splitlines():
        if line.startswith("p"):
            pid = line[1:]
        elif line.startswith("D"):
            disk = int(line[1:], 16)
        elif line.startswith("i") and line[1:].isdigit():
            yield pid, (disk, int(line[1:]))


def open_on_linux():
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            files = [file.path for file in os.scandir(f"/proc/{pid}/fd")]
        except OSError:
            continue  # Another user's, or it just ended.
        for name in (f"/proc/{pid}/cwd", f"/proc/{pid}/exe", *files):
            try:
                yield pid, key(os.stat(name))
            except OSError:
                pass


def hold(path):
    """Take a lock that nobody has. An error when somebody does."""
    handle = os.open(path, os.O_RDWR | getattr(os, "O_NOFOLLOW", 0))
    try:
        if WINDOWS:
            msvcrt.locking(handle, msvcrt.LK_NBLCK, 1)
        else:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        os.close(handle)
        raise
    return handle


def patiently(act, *paths):
    """Windows refuses while a virus scanner reads a new file in there, which is over in a moment."""
    for pause in (0.1, 0.4, 1) if WINDOWS else ():
        try:
            return act(*paths)
        except PermissionError:
            time.sleep(pause)
    return act(*paths)


def clear(top):
    if not os.path.isdir(top):
        return os.unlink(top)
    os.chmod(top, 0o700)
    with os.scandir(top) as items:
        # What tells whose it is goes last, for whoever finds half of it.
        items = sorted(items, key=lambda item: item.name in (TAG, "lock"))
    for item in items:
        if not item.is_dir(follow_symlinks=False) or not ours(item.stat(follow_symlinks=False)):
            os.unlink(item.path)
            continue
        try:
            shutil.rmtree(item.path)
        except PermissionError:
            # Go leaves folders that nobody may write to, git files that Windows keeps.
            for path, inner, files in os.walk(item.path):
                os.chmod(path, 0o700)
                inner[:] = [name for name in inner if ours(os.lstat(os.path.join(path, name)))]
                for name in files if WINDOWS else ():
                    os.chmod(os.path.join(path, name), 0o600)
            patiently(shutil.rmtree, item.path)
    os.rmdir(top)


class Storage:
    def __init__(self, seconds):
        self.seconds = seconds
        self.begin()
        self.complete, self.open, self.refused = True, opened(), {}
        if self.open is None:
            # Everything counts as in use then, which looks like nothing to clean.
            self.refused["/usr/sbin/lsof" if MAC else "/proc"] = (
                "did not tell what programs have open, so nothing can be removed, "
                "check that this user can read it or run it and clean again")
        self.home = os.path.realpath(os.environ.get("HOME") or os.environ.get("USERPROFILE") or os.sep)
        base = os.environ.get("XDG_CACHE_HOME") or WINDOWS and os.environ.get("LOCALAPPDATA")
        if not base and os.environ.get("HOME"):
            base = os.path.join(self.home, "Library/Caches" if MAC else ".cache")
        self.base = base and os.path.join(os.path.realpath(base), "spool", "checks")

    def begin(self):
        """A part of the work that has its own time."""
        self.end = time.monotonic() + self.seconds

    def measure(self, row, path, busy, moved=False):
        """What it holds and when it was last used. An error unless all of it
        can be read, belongs to this user and lies on one disk."""
        top = os.lstat(path)
        if not ours(top):
            raise PermissionError(path)
        # A lock is kept as what follows the folder's own path, which changes when it moves.
        row.key, row.locks = key(top), [".lock"] * row.build
        row.bytes = top.st_size if WINDOWS else top.st_blocks * 512
        # Moving it changes this time of its own entry, and of no other.
        row.used = top.st_mtime if moved else max(top.st_mtime, top.st_ctime)
        row.active = busy is None or row.key in busy
        stack, once = [path] if stat.S_ISDIR(top.st_mode) else [], set()
        while stack:
            if time.monotonic() >= self.end:
                raise TimeoutError(path)
            with os.scandir(stack.pop()) as items:
                for item in items:
                    s = item.stat(follow_symlinks=False)
                    folder = stat.S_ISDIR(s.st_mode)
                    if s.st_uid != USER or s.st_dev != top.st_dev and not WINDOWS:
                        raise PermissionError(item.path)
                    if folder and row.stays and item.name == "built":
                        continue  # Its builds are rows of their own.
                    if folder and ours(s):
                        stack.append(item.path)
                    if not folder and LOCK.fullmatch(item.name):
                        row.locks.append(item.path[len(path):])
                    if row.kind == "caches":
                        # Somebody works in a checkout there, and that is no cache.
                        row.active = row.active or item.name == ".git"
                        if not folder and item.name != TAG:
                            row.used = max(row.used, s.st_atime)
                    row.used = max(row.used, s.st_mtime, s.st_ctime)
                    row.active = row.active or key(s) in busy
                    if s.st_nlink > 1 and not folder:
                        if s.st_ino in once:
                            continue
                        once.add(s.st_ino)
                    row.bytes += s.st_size if WINDOWS else s.st_blocks * 512

    def look(self, row):
        """Measure a row and tell whether it can go. None when that is unknown."""
        try:
            self.measure(row, row.path, self.open)
        except TimeoutError:
            self.complete = False
            return None
        except OSError:
            return None
        for lock in [] if row.active or row.stays else row.locks:
            try:
                os.close(hold(row.path + lock))
            except OSError:
                row.active = True
        row.idle = not row.stays and not row.active and time.time() - row.used >= row.quiet
        return row

    def work(self):
        """Folders made for one program. The lock of one is free when its maker is gone."""
        for base in {os.path.realpath(path) for path in (GIVEN["WORK"] or "/tmp", GIVEN["TEMP"] or TEMPS[0])}:
            for item in folders(base):
                if (item.name.startswith("spool-") or ASIDE.fullmatch(item.name)) and noted(item.path):
                    yield Row("work", item.path, noted, quiet=600, dead=True)

    def checks(self):
        """The caches of `spool check`: a whole one when its repository is gone,
        else its builds."""
        if not self.base or not os.path.lexists(self.base):
            return
        if os.path.realpath(self.base) != self.base:
            self.refused[self.base] = "is a link to " + os.path.realpath(self.base)
            return
        for cache in folders(self.base):
            if ASIDE.fullmatch(cache.name):
                yield Row("checks", cache.path, dead=True)
            elif re.fullmatch("[0-9a-f]{16}", cache.name):
                if gone(cache.path, cache.name):
                    yield Row("checks", cache.path, lambda path, name=cache.name: gone(path, name), 600, dead=True)
                    continue
                for group in folders(os.path.join(cache.path, "built")):
                    for build in folders(group.path):
                        if ASIDE.fullmatch(build.name):
                            yield Row("checks", build.path, dead=True)
                        elif build.name.isdigit():
                            # Several were in use at once. The first is enough again.
                            extra = build.name != "0" and laid(build.path) < time.time() - 2 * HOUR
                            yield Row("checks", build.path, build=True, dead=extra)
                yield Row("checks", cache.path, stays=True)

    def caches(self):
        """The outermost tagged folders below the roots. In one that is in use, look on."""
        found = {}
        # The last is what an interrupted build of Spool itself leaves.
        for given in [*(GIVEN["CACHES"] or []), *["~/Library/Application Support/Spool/build-cache"] * MAC]:
            root = os.path.normpath(self.home + given[1:] if given.startswith("~/") else given)
            why = None
            if not os.path.isdir(root):
                why = "is not there"
            elif os.path.realpath(root) != root:
                why = "is a link to " + os.path.realpath(root)
            elif (self.home + os.sep).startswith(root.rstrip(os.sep) + os.sep):
                why = "holds a whole home folder"
            if why:
                if given in (GIVEN["CACHES"] or []):
                    self.refused[given] = why
                continue
            disk, stack = os.lstat(root).st_dev, [root]
            while stack:
                if time.monotonic() >= self.end:
                    self.complete = False
                    break
                path = stack.pop()
                try:
                    with os.scandir(path) as items:
                        items = list(items)
                except OSError:
                    continue
                names = {item.name for item in items}
                # Not in a virtual environment, and not in what counts as another kind.
                if path == self.base or "pyvenv.cfg" in names or "lock" in names and noted(path):
                    continue
                if path != root and TAG in names and tagged(path):
                    half = bool(ASIDE.fullmatch(os.path.basename(path)))
                    row = self.look(Row("caches", path, tagged, 0 if half else 3 * HOUR, dead=half))
                    if row and (half or row.bytes >= 10 * MB):
                        found[path] = row
                    if row and (row.idle or row.bytes < 10 * MB):
                        continue
                for item in items:
                    if item.name != ".git" and item.is_dir(follow_symlinks=False):
                        try:
                            info = os.lstat(item.path)
                        except OSError:
                            continue  # A build took it away since it was listed.
                        if ours(info) and info.st_dev == disk:
                            stack.append(item.path)
        for path, row in found.items():
            row.within = any(path.startswith(other + os.sep) for other in found)
        return found.values()

    def leftovers(self):
        """What lies in the temp folder. Only what is large and was left alone
        for half a day can go."""
        base = os.path.realpath(GIVEN["TEMP"] or TEMPS[0])
        if (self.home + os.sep).startswith(base + os.sep):
            return  # That would be somebody's home.
        if not WINDOWS and not any((base + "/").startswith(os.path.realpath(temp) + "/") for temp in TEMPS):
            return
        try:
            with os.scandir(base) as items:
                rows = [Row("leftovers", item.path, quiet=12 * HOUR) for item in items
                        if not item.is_symlink() and not (item.name.startswith("spool-") and noted(item.path))]
        except OSError as error:
            # What went before this still has to be reported.
            self.refused[base] = f"cannot be read ({error.strerror}), check that this temp folder exists and is yours"
            return
        with ThreadPoolExecutor(8) as pool:
            for row in filter(None, pool.map(self.look, rows)):
                half = ASIDE.fullmatch(os.path.basename(row.path))
                row.idle = not row.active if half else row.idle and row.bytes >= 100 * MB
                yield row

    def remove(self, row):
        """Take one folder away, or leave it as it was."""
        parent, name = os.path.split(row.path)
        held, aside, was = [], ".spool-removing-" + secrets.token_hex(16), (row.key, row.used)
        try:
            # From here on a name means what it means in this very folder,
            # whatever takes the folder's own place.
            os.chdir(parent)
            if os.path.realpath(parent) != parent or key(os.stat(parent)) != key(os.stat(".")):
                return 0
            if key(os.lstat(name)) != row.key:
                return 0
            for lock in row.locks:
                held.append(hold(name + lock))
            while WINDOWS and len(held) > row.build:
                os.close(held.pop())  # It moves no folder with an open file in it.
            if row.build and os.path.lexists(name + ".json"):
                os.unlink(name + ".json")
            patiently(os.rename, name, aside)
            try:
                self.measure(row, aside, opened(), moved=True)
                if row.active or row.key != was[0] or row.used > was[1] or not row.fits(aside):
                    raise PermissionError(name)
            except OSError:
                if not os.path.lexists(name):
                    os.rename(aside, name)
                return 0
            clear(aside)
            return row.bytes
        except OSError:
            return 0
        finally:
            for handle in held:
                os.close(handle)
            os.chdir(os.path.abspath(os.sep))


def alone():
    """Whether no other cleaning of this user is at work. The lock ends with this program."""
    if WINDOWS or not os.environ.get("HOME"):
        return True
    try:
        fcntl.flock(os.open(os.environ["HOME"], os.O_RDONLY), fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return False
    except OSError:
        pass  # Some network homes have no locks.
    return True


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    # 0 removes only what can never be used again. A number also takes unused
    # caches, oldest use first, until that much is free. `all` takes every one.
    parser.add_argument("--free", type=lambda text: float("inf") if text == "all" else int(text))
    parser.add_argument("--leftovers", action="store_true")
    parser.add_argument("--seconds", type=int, default=240)
    args = parser.parse_args()
    if not WINDOWS:
        # A shift already gives way, and that adds up.
        os.nice(max(0, 10 - os.nice(0)))
    busy = args.free is not None and not alone()
    want = None if busy else args.free
    storage, freed = Storage(args.seconds), 0
    kinds = {kind: dict(NONE) for kind in ("work", "checks", "caches")}
    disk = os.stat(storage.home).st_dev

    def sweep(rows, allowed=True):
        """Add them up. Then take what can go, oldest use first, until there is enough."""
        nonlocal freed
        idle = []
        storage.begin()
        for row in filter(None, rows()):
            kind = kinds[row.kind]
            if not row.within:
                kind["items"] += not row.stays
                kind["bytes"] += row.bytes
            kind["removable"] += row.bytes * row.idle
            idle += [row] * row.idle
        if want is None or not allowed:
            return
        storage.begin()
        for row in sorted(idle, key=lambda row: (not row.dead, row.used)):
            # Another disk gains nothing when this one is short of room.
            enough = freed >= want or want < float("inf") and row.key[0] != disk
            if (row.dead or not enough) and time.monotonic() < storage.end:
                done = storage.remove(row)
                kinds[row.kind]["freed"] += done
                freed += done

    own = [*storage.work(), *storage.checks()]
    sweep(lambda: map(storage.look, [row for row in own if row.dead]))
    if want != 0:
        sweep(lambda: [*map(storage.look, [row for row in own if not row.dead]), *storage.caches()])
        # When all that was not enough, at least tell what else takes the room.
        if want is None or freed < want:
            kinds["leftovers"] = dict(NONE)
            sweep(storage.leftovers, args.leftovers)
    print(json.dumps(dict(version=1, observed_at=int(time.time()), complete=storage.complete and want != 0,
                          busy=busy, kinds=kinds, refused=storage.refused)))


if __name__ == "__main__":
    main()
