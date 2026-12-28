"""Fixed-path POSIX peer installer. The coordinator appends a single main(...) call."""

import sys

# Read from stdin, Python looks for modules first where it starts: HOME over SSH.
if __name__ == "__main__":
    # PYTHONSAFEPATH leaves that folder out, but not those that PYTHONPATH names.
    if sys.path[:1] == [""]:
        del sys.path[0]
    # PYTHONPATH can name it again, by an empty or relative entry.
    if "posix" in sys.builtin_module_names:
        import posix

        def folder_id(path):
            try:
                info = posix.stat(path)
            except OSError:
                return None
            return info.st_dev, info.st_ino

        # A symlink can name the starting folder too, so compare what each path opens.
        # Nor may any other folder that PYTHONPATH names supply a module.
        named = posix.environ.get(b"PYTHONPATH", b"").split(b":")
        refused = {None, folder_id("."), *map(folder_id, named)}
        sys.path[:] = [path for path in sys.path
                       if path.startswith("/") and folder_id(path) not in refused]

from contextlib import ExitStack, suppress
import errno
import hashlib
import json
import os
import re
import secrets
import signal
import stat
import subprocess
import time

FOLDER = "spool-home"
WORKER = "worker.py"
# The worker puts this around agents that have no sandbox of their own. The
# coordinator sets its digest, those of older ones, and to install also its bytes.
BESIDE = "fence.py"
FENCE = None
LIMIT = 1024 * 1024
DIGEST = re.compile("[a-f0-9]{64}")
HEX = re.compile("[a-f0-9]*")
TOKEN = re.compile("[a-f0-9]{32}")
RENAME = {}


class Changed(Exception):
    """The reviewed state no longer holds."""


class Unsafe(ValueError):
    """An unsafe state that the operator can repair."""


def require(ok):
    if not ok:
        raise ValueError()


def unchanged(ok):
    if not ok:
        raise Changed()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def valid_digest(text): return isinstance(text, str) and DIGEST.fullmatch(text)


def writable(folder, shown):
    if not os.access(".", os.W_OK, dir_fd=folder):
        raise Unsafe(f"{shown} must be writable by you and not on a read-only disk; fix it, then retry")


def unhex(text, sha256):
    require(isinstance(text, str) and 0 < len(text) <= LIMIT * 2)
    require(HEX.fullmatch(text))
    data = bytes.fromhex(text)
    require(digest(data) == sha256)
    return data


def owned(info):
    # On a folder, setgid only picks the group of new entries. It lets nobody write.
    refused = 0o4022 if stat.S_ISDIR(info.st_mode) else 0o7022
    require(info.st_uid == os.geteuid() and not info.st_mode & refused)


def identity(info):
    return info.st_dev, info.st_ino


def stamp(info):
    # Renaming an entry changes ctime, but must preserve all these fields.
    return (*identity(info), info.st_mode, info.st_uid, info.st_nlink,
            info.st_size, info.st_mtime_ns)


def lookup(folder, name):
    with suppress(FileNotFoundError):
        return os.stat(name, dir_fd=folder, follow_symlinks=False)


def read(folder, name):
    before = lookup(folder, name)
    if before is None:
        return None
    try:
        owned(before)
        require(stat.S_ISREG(before.st_mode) and before.st_nlink == 1
                and before.st_mode & 0o400 and 0 < before.st_size <= LIMIT)
    except ValueError:
        raise Unsafe(f"~/{FOLDER}/{name} must be a file of 1 byte to 1 MiB with one link and no special mode bits, "
                     "that you own and can read and only you can write; fix it or move it elsewhere, then retry") from None
    seen = stamp(before)

    def check(info):
        unchanged(info is not None and stamp(info) == seen
                  and info.st_ctime_ns == before.st_ctime_ns)

    try:
        fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=folder)
    except OSError as error:
        if error.errno in (errno.EACCES, errno.EPERM, errno.ENXIO, errno.EOPNOTSUPP):
            check(lookup(folder, name))
        if error.errno in (errno.EACCES, errno.EPERM):
            raise Unsafe(f"~/{FOLDER}/{name} cannot be opened for reading; check its permissions and access rules, then retry") from None
        if error.errno != errno.ELOOP:
            raise
        raise Changed() from error
    try:
        source = os.fdopen(fd, "rb")
    except IsADirectoryError as error:
        os.close(fd)
        raise Changed() from error
    with source:
        check(os.fstat(fd))
        data = source.read(before.st_size + 1)
        unchanged(len(data) == before.st_size)
        check(os.fstat(fd))
        check(lookup(folder, name))
        return seen, data


def move(folder, source, target, exchange):
    # Python's os.replace can destroy an unreviewed concurrent edit. Require
    # native no-clobber creation or a swap that keeps both entries intact.
    import ctypes as c
    if sys.platform not in RENAME:
        libc = c.CDLL(None, use_errno=True)
        require(sys.platform in ("darwin", "linux"))
        name, create = ("renameatx_np", 4) if sys.platform == "darwin" else ("renameat2", 1)
        rename = getattr(libc, name, None)
        if rename is None:
            raise Unsafe(f"the system library lacks {name}, needed to rename without overwriting; "
                         "use a current system with this operation, then retry")
        rename.argtypes = [c.c_int, c.c_char_p, c.c_int, c.c_char_p, c.c_uint]
        RENAME[sys.platform] = (libc, rename, create)
    _, rename, create = RENAME[sys.platform]
    if rename(folder, os.fsencode(source), folder, os.fsencode(target), 2 if exchange else create) != 0:
        code = c.get_errno()
        if code in (errno.EEXIST, errno.ENOENT):
            raise Changed()
        if code in (errno.EINVAL, errno.ENOSYS, errno.ENOTSUP):
            # Some network disks and old kernels have neither operation. A retry alone cannot help.
            raise Unsafe(f"the disk or system under ~/{FOLDER} cannot rename without overwriting; "
                         "use a local disk and a current system, then retry")
        raise OSError(code, os.strerror(code))


def retain(folder, stage):
    # Other accounts must not read these bytes through a loose copy.
    with suppress(OSError):
        fd = os.open(stage, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=folder)
        try:
            info = os.fstat(fd)
            # Another link would be a file elsewhere. Leave its mode alone.
            if stat.S_ISREG(info.st_mode) and info.st_nlink == 1:
                os.fchmod(fd, 0o600)
        finally:
            os.close(fd)
    # Every retry can meet the same edit again. One copy of its bytes is enough.
    with suppress(Changed, OSError, ValueError):
        item = read(folder, stage)
        require(item)
        with os.scandir(folder) as entries:
            for entry in entries:
                if not (entry.name.startswith(".worker-stage-") and entry.name.endswith(".changed")):
                    continue
                # A copy that cannot be read proves nothing. Look at the others.
                with suppress(Changed, OSError, ValueError):
                    if entry.stat(follow_symlinks=False).st_size == len(item[1]):
                        copy = read(folder, entry.name)
                        if copy and copy[1] == item[1]:
                            unchanged(read(folder, stage) == item)
                            os.unlink(stage, dir_fd=folder)
                            return
    # Pruning removes stage names, so bytes that stay need another one.
    move(folder, stage, stage + ".changed", False)


def publish(folder, name, payload, previous, guard):
    flags = os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_WRONLY
    for retries in range(10):
        stage = ".worker-stage-" + secrets.token_hex(16)
        try:
            fd = os.open(stage, flags, 0o600, dir_fd=folder)
            break
        except FileExistsError:
            if retries == 9:
                raise
    cleanup = None
    try:
        with os.fdopen(fd, "wb") as output:
            try:
                os.fchmod(fd, 0o600)
                output.write(payload)
                output.flush()
                os.fsync(fd)
            finally:
                info = os.fstat(fd)
                staged = stamp(info), payload
                # A failed write leaves only the start of the payload, or nothing.
                cleanup = staged[0], payload[:info.st_size]
                # Closing the buffer first would write what is left in it after this stamp.
                output.raw.close()
            require(stat.S_IMODE(info.st_mode) == 0o600)
            unchanged(read(folder, stage) == staged)

        guard()
        swap = previous is not None
        try:
            # Ctrl-C can arrive as the rename returns, so it must be undone too.
            move(folder, stage, name, swap)
            # An edit in the last instant before a swap must be given back.
            if swap:
                unchanged(read(folder, stage) == previous)
            unchanged(read(folder, name) == staged)
            guard()
            os.fsync(folder)
        except BaseException:
            # Even Ctrl-C must not leave an unverified worker in place.
            current = lookup(folder, name)
            if current and identity(current) == staged[0][:2]:
                move(folder, name, stage, swap)
                os.fsync(folder)
                item = lookup(folder, stage)
                if item and identity(item) == staged[0][:2]:
                    recovered = None
                    with suppress(Changed, OSError, ValueError):
                        recovered = read(folder, stage)
                    if recovered != staged:
                        retain(folder, stage)
                        os.fsync(folder)
            raise
        if swap:
            cleanup = previous
        return staged
    finally:
        # A later writer can replace or edit either name. Keep its bytes.
        with suppress(Changed, OSError, ValueError):
            item = lookup(folder, stage)
            if cleanup and item:
                same = False
                # An edit during this read makes it fail. Keep those bytes too.
                with suppress(Changed, OSError, ValueError):
                    # An empty file has no bytes to keep, and read refuses it.
                    same = stamp(item) == cleanup[0] and (not item.st_size or read(folder, stage) == cleanup)
                if same:
                    os.unlink(stage, dir_fd=folder)
                else:
                    retain(folder, stage)


def works():
    """Whether an agent is at work here. It reads its files as it goes."""
    name = os.fsencode(f"{FOLDER}/{WORKER}")
    try:
        basename = name.rpartition(b"/")[2]
        suffix = b"/" + name
        cached = {}

        def matches(arg):
            if arg not in cached:
                path = os.path.normpath(arg)
                cached[arg] = path == name or path.endswith(suffix)
            return cached[arg]

        if sys.platform != "linux":
            args = subprocess.run(["/bin/ps", "-xww", "-o", "args="], stdin=subprocess.DEVNULL,
                                  capture_output=True, env={}, timeout=20, check=True).stdout
            return basename in args and any(
                matches(arg.group())
                for arg in re.finditer(rb"(?<!\S)\S*" + re.escape(basename) + rb"\S*", args))
        # A small Linux has no ps.
        uid = os.geteuid()
        def expired(signum, frame):
            raise Unsafe("timed out scanning for running workers in /proc; retry when the computer responds")

        with ExitStack() as handles:
            # Interrupt blocked process-table reads as well as a long scan.
            require(signal.getitimer(signal.ITIMER_REAL) == (0, 0))
            previous = signal.signal(signal.SIGALRM, expired)
            handles.callback(signal.signal, signal.SIGALRM, previous)
            handles.callback(signal.setitimer, signal.ITIMER_REAL, 0)
            deadline = time.monotonic() + 20
            signal.setitimer(signal.ITIMER_REAL, 20)
            numbers = list(filter(str.isdecimal, os.listdir("/proc")))
            if not numbers:
                # An unmounted /proc can be an empty folder. A real one lists this process.
                raise FileNotFoundError()
            pattern = None
            for count, number in enumerate(numbers):
                if count % 16 == 0 and time.monotonic() >= deadline:
                    expired(None, None)
                with suppress(FileNotFoundError, ProcessLookupError), open(f"/proc/{number}/cmdline", "rb") as called:
                    if os.fstat(called.fileno()).st_uid == uid:
                        cmdline = called.read(LIMIT + 1)
                        require(len(cmdline) <= LIMIT)
                        if basename in cmdline:
                            if pattern is None:
                                pattern = re.compile(rb"(?<![^\0])[^\0]*" + re.escape(basename) + rb"[^\0]*")
                            for arg in re.finditer(pattern, cmdline):
                                if matches(arg.group()):
                                    require(os.fstat(called.fileno()).st_uid == uid)
                                    return True
            if time.monotonic() >= deadline:
                expired(None, None)
    except subprocess.CalledProcessError:
        raise Unsafe("/bin/ps failed while scanning for running workers; check that /bin/ps works for this account, then retry") from None
    except subprocess.TimeoutExpired:
        raise Unsafe("timed out scanning for running workers with /bin/ps; retry when the computer responds") from None
    except PermissionError:
        if sys.platform == "linux":
            # With hidepid=1, processes of other accounts are listed but cannot be opened.
            raise Unsafe("access to a process in /proc was denied while scanning for running workers; "
                         "if /proc is mounted with hidepid=1, remount it with hidepid=0, then retry") from None
        raise Unsafe("access to /bin/ps was denied while scanning for running workers; "
                     "let this account run /bin/ps, then retry") from None
    except FileNotFoundError:
        if sys.platform == "linux":
            raise Unsafe("cannot scan for running workers without /proc; mount /proc, then retry")
        raise Unsafe("cannot scan for running workers without /bin/ps; restore /bin/ps, then retry")
    return False


def setup(worker_sha256, expected, payload_hex):
    require(os.name == "posix" and valid_digest(worker_sha256))
    import fcntl

    install = expected is not None or payload_hex is not None
    require(FENCE is None or (isinstance(FENCE, (list, tuple)) and len(FENCE) == 3))
    sha256, older, fence_hex = (None, (), "") if FENCE is None else FENCE
    require(FENCE is None or (valid_digest(sha256)
            and isinstance(older, (list, tuple)) and all(valid_digest(item) for item in older)))
    if install:
        require(expected == "absent" or valid_digest(expected))
        require(payload_hex is not None or expected == worker_sha256)
        payload = unhex(payload_hex, worker_sha256) if payload_hex is not None else None
        fence_data = None

    # A login record may end HOME with a slash. It names the same folder.
    home = os.environ.get("HOME", "").rstrip("/")
    wrong_home = Unsafe("HOME must be the absolute path of an existing folder, with no empty, . or .. parts; "
                        "fix it for this account, then retry")
    if not home.startswith("/") or home.startswith("//") or os.path.normpath(home) != home:
        raise wrong_home
    with ExitStack() as handles:
        def directory(shown, name, parent):
            try:
                fd = os.open(name, os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW, dir_fd=parent)
                handles.callback(os.close, fd)
                info = os.fstat(fd)
                owned(info)
                require(info.st_mode & 0o500 == 0o500)
            except (OSError, ValueError) as error:
                # A symlink, a file or an unreadable folder already fails to open.
                if isinstance(error, OSError) and error.errno not in (errno.EACCES, errno.EPERM, errno.ELOOP, errno.ENOTDIR):
                    raise
                raise Unsafe(f"{shown} must be a folder with no setuid bit, that you own and can read and enter "
                             "and only you can write; fix it, then retry") from None
            return fd, identity(info)

        # A symlink in any part would name a different folder.
        flags = os.O_DIRECTORY | getattr(os, "O_PATH", os.O_RDONLY) | os.O_NOFOLLOW
        parts = home.split("/")
        parent = None
        unsafe = []
        uid = os.geteuid()
        parents = handles.enter_context(ExitStack())
        try:
            for depth, part in enumerate(("/", *parts[1:-1])):
                fd = os.open(part, flags, dir_fd=parent)
                try:
                    # The next folder is pinned; earlier handles are no longer needed.
                    parents.close()
                finally:
                    parent = fd
                    parents.callback(os.close, parent)
                info = os.fstat(parent)
                if info.st_uid not in (0, uid) or info.st_mode & 0o022 and not info.st_mode & 0o1000:
                    unsafe.append(f"{'/'.join(parts[:depth + 1]) or '/'} is above HOME and must be owned by you or root, "
                                  "and not writable by group or others unless sticky; fix it, then retry")
            root, root_id = directory("~", parts[-1], parent)
        except Unsafe as error:
            unsafe.extend(error.args)
        except OSError as error:
            if not unsafe:
                if isinstance(error, FileNotFoundError) and lookup(None, home) is None:
                    raise wrong_home from None
                raise
        # Name them all at once, so that one repair is enough.
        if unsafe:
            raise Unsafe(*unsafe)
        initial = lookup(root, FOLDER)
        if initial is None:
            if not install:
                writable(root, "~")
                return "missing", None, None
            unchanged(expected == "absent")
            if sha256:
                fence_data = unhex(fence_hex, sha256)
            writable(root, "~")
            if works():
                return "busy", None, None
            umask = os.umask(0o077)
            try:
                with suppress(FileExistsError):
                    os.mkdir(FOLDER, mode=0o700, dir_fd=root)
            finally:
                os.umask(umask)
        folder, folder_id = directory(f"~/{FOLDER}", FOLDER, root)
        if initial is not None:
            unchanged(identity(initial) == folder_id)
        lock = fcntl.LOCK_EX if install else fcntl.LOCK_SH
        # Another check or install holds this only briefly. Nothing has changed yet.
        for retries in range(10, -1, -1):
            try:
                fcntl.flock(folder, lock | fcntl.LOCK_NB)
                break
            except OSError as error:
                # Retry interrupted calls as well as EACCES or EAGAIN contention.
                if error.errno not in (errno.EINTR, errno.EACCES, errno.EAGAIN):
                    raise
                if not retries:
                    return "busy", None, None
                time.sleep(0.1)

        kept = {}

        def guard():
            for parent, name, seen in ((None, home, root_id), (root, FOLDER, folder_id)):
                current = lookup(parent, name)
                unchanged(current is not None and identity(current) == seen)
                owned(current)
            for name, seen in kept.items():
                # Any write or change of mode moves ctime, so the bytes need no second read.
                current = lookup(folder, name)
                unchanged(current is not None and (stamp(current), current.st_ctime_ns) == seen)

        def keep(name, published):
            info = lookup(folder, name)
            unchanged(info is not None and read(folder, name) == published)
            kept[name] = published[0], info.st_ctime_ns

        guard()
        previous = read(folder, WORKER)
        guard()
        old = digest(previous[1]) if previous else None
        stale = False
        if install:
            unchanged(expected == (old or "absent"))
        if sha256 and (install or old == worker_sha256):
            fence = read(folder, BESIDE)
            beside = digest(fence[1]) if fence else None
            # One that a person changed stays as it is.
            stale = beside != sha256 and (beside is None or beside in older)
            if install and fence is not None and not stale:
                keep(BESIDE, fence)
        if not install:
            status = "missing" if not old else "different" if old != worker_sha256 else "fence" if stale else "current"
            # Never offer a write that the folder would refuse.
            if status != "current":
                writable(folder, f"~/{FOLDER}")
            if status == "different":
                saved = read(folder, f".worker-{old}.bak")
                # Never offer a write that would collide with another backup.
                if saved is not None and saved[1] != previous[1]:
                    raise Unsafe(f"~/{FOLDER}/.worker-{old}.bak differs from {WORKER}; move it elsewhere, then retry")
            return status, old, None

        unchanged(stale or old != worker_sha256)
        writable(folder, f"~/{FOLDER}")
        backup_name = f".worker-{old}.bak" if previous and old != worker_sha256 else None
        if backup_name:
            # An interrupted upgrade leaves a valid backup. Reuse only an exact copy.
            saved = read(folder, backup_name)
            unchanged(saved is None or saved[1] == previous[1])
        if stale and fence_data is None:
            fence_data = unhex(fence_hex, sha256)
        if works():
            return "busy", None, None
        # Earlier upgrades leave old backups. Keep them until this one is complete.
        outdated = []

        def prune():
            for name, before in outdated:
                with suppress(OSError):
                    current = lookup(folder, name)
                    if (current is not None and stamp(current) == stamp(before)
                            and current.st_ctime_ns == before.st_ctime_ns):
                        os.unlink(name, dir_fd=folder)

        # A killed install leaves its stage file. Remove it before writing another,
        # or every killed retry keeps one more until the disk is full.
        with suppress(OSError), os.scandir(folder) as entries:
            for entry in entries:
                name = entry.name
                stage = name.startswith(".worker-stage-") and TOKEN.fullmatch(name[14:])
                if (stage or previous is not None and name != backup_name
                        and name.startswith(".worker-") and name.endswith(".bak")
                        and DIGEST.fullmatch(name[8:-4])):
                    with suppress(OSError):
                        if entry.is_file(follow_symlinks=False):
                            if stage:
                                os.unlink(name, dir_fd=folder)
                            else:
                                outdated.append((name, entry.stat(follow_symlinks=False)))
        if not previous:
            # A crash must not lose a new folder, even one left by an earlier attempt.
            os.fsync(root)
        if stale:
            # First, so that a new worker never meets an old one.
            keep(BESIDE, publish(folder, BESIDE, fence_data, fence, guard))
        if old == worker_sha256:
            prune()
            return "upgraded", old, old
        if previous:
            if saved is None:
                backup = publish(folder, backup_name, previous[1], saved, guard)
            else:
                backup = saved
                # The earlier attempt may have stopped before syncing its backup.
                fd = os.open(backup_name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=folder)
                try:
                    unchanged(stamp(os.fstat(fd)) == backup[0])
                    if stat.S_IMODE(backup[0][2]) != 0o600:
                        # Other accounts must not read the old worker through a loose copy.
                        os.fchmod(fd, 0o600)
                        fixed = stamp(os.fstat(fd))
                        unchanged(stat.S_IMODE(fixed[2]) == 0o600)
                        unchanged(fixed[:2] == backup[0][:2] and fixed[3:] == backup[0][3:])
                        backup = fixed, backup[1]
                    os.fsync(fd)
                finally:
                    os.close(fd)
                os.fsync(folder)
            keep(backup_name, backup)
        publish(folder, WORKER, payload, previous, guard)
        prune()
        return "upgraded" if old else "installed", worker_sha256, old


def main(worker_sha256, expected, payload_hex):
    try:
        status, installed, backup = setup(worker_sha256, expected, payload_hex)
    except (Changed, BlockingIOError, FileExistsError, FileNotFoundError):
        status, installed, backup = "changed", None, None
    except Unsafe as error:
        status, installed, backup = "unsafe", None, None
        with suppress(OSError, ValueError):
            # A folder name can hold a newline or a terminal escape. Neither may reach a log.
            for line in error.args:
                print("".join(char if char.isprintable() else ascii(char)[1:-1] for char in line), file=sys.stderr)
    except (OSError, ValueError, ImportError, AttributeError, NotImplementedError, subprocess.SubprocessError) as error:
        status, installed, backup = "unsafe", None, None
        if getattr(error, "errno", None) in (errno.ENOSPC, errno.EDQUOT):
            with suppress(OSError, ValueError):
                print("no disk space for the worker; free space or quota, then retry", file=sys.stderr)
    print(json.dumps(dict(version=1, status=status, installed_sha256=installed, backup_sha256=backup)))
