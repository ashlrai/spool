"""Fixed-path POSIX peer installer. The coordinator appends a single main(...) call."""

from contextlib import ExitStack, suppress
import errno
import hashlib
import json
import os
import re
import secrets
import stat
import subprocess
import sys
import time

FOLDER = "spool-home"
WORKER = "worker.py"
# The worker puts this around agents that have no sandbox of their own. The
# coordinator sets its digest, those of older ones, and to install also its bytes.
BESIDE = "fence.py"
FENCE = None
LIMIT = 1024 * 1024
DIGEST = re.compile("[a-f0-9]{64}")
TOKEN = re.compile(r"\.worker-(?:stage|prune)-[a-f0-9]{32}")
# What can be wrong with a path. The coordinator says what helps.
WHY = ("others_can_write", "not_yours", "link", "no_access", "other")
RENAME = {}


class Changed(Exception):
    """The reviewed state no longer holds."""


class Unsafe(ValueError):
    """One word of WHY, and the path."""


def require(ok, why="other", at=None):
    if not ok:
        raise Unsafe(why, at or place())


def unchanged(ok):
    if not ok:
        raise Changed()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def unhex(text, sha256):
    require(isinstance(text, str) and 0 < len(text) <= LIMIT * 2)
    data = bytes.fromhex(text)
    require(data.hex() == text and digest(data) == sha256)
    return data


def place(name=""):
    """What a person calls a file in the folder. Other names in there are only Spool's own."""
    return f"~/{FOLDER}/{name}" if name in (WORKER, BESIDE) else f"~/{FOLDER}"


def owned(info, at):
    # A link lets everybody write, as far as its own mode says.
    require(not stat.S_ISLNK(info.st_mode), "link", at)
    require(info.st_uid == os.geteuid(), "not_yours", at)
    require(not info.st_mode & 0o022, "others_can_write", at)
    # On a folder, setgid only picks the group of new entries. It lets nobody write.
    require(not info.st_mode & (0o5000 if stat.S_ISDIR(info.st_mode) else 0o7000), at=at)


def identity(info):
    return info.st_dev, info.st_ino


def stamp(info):
    # Renaming an entry changes ctime, but must preserve all these fields.
    return (*identity(info), info.st_mode, info.st_uid, info.st_nlink,
            info.st_size, info.st_mtime_ns)


def lookup(folder, name):
    try:
        return os.stat(name, dir_fd=folder, follow_symlinks=False)
    except FileNotFoundError:
        return None


def enter(name, flags, parent, at):
    """Open a folder, but not one that a link leads to."""
    try:
        return os.open(name, flags | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
    except PermissionError:
        raise Unsafe("no_access", at)
    except OSError:
        # Each system says this in its own way.
        info = lookup(parent, name)
        require(info is None or not stat.S_ISLNK(info.st_mode), "link", at)
        raise


def read(folder, name):
    before = lookup(folder, name)
    if before is None:
        return None
    owned(before, place(name))
    require(stat.S_ISREG(before.st_mode) and before.st_nlink == 1
            and 0 < before.st_size <= LIMIT, at=place(name))
    require(before.st_mode & 0o400, "no_access", place(name))
    seen = stamp(before)
    try:
        fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=folder)
    except PermissionError:
        raise Unsafe("no_access", place(name))
    except OSError as error:
        unchanged(error.errno != errno.ELOOP)
        raise

    def check(info):
        unchanged(info is not None and stamp(info) == seen
                  and info.st_ctime_ns == before.st_ctime_ns)

    try:
        check(os.fstat(fd))
        source = os.fdopen(fd, "rb")
    except BaseException:
        os.close(fd)
        raise
    with source:
        data = source.read(before.st_size + 1)
        unchanged(len(data) == before.st_size)
        check(os.fstat(fd))
        check(lookup(folder, name))
        return seen, data, before.st_ctime_ns


def same(current, expected):
    return current is not None and current[:2] == expected[:2]


def move(folder, source, target, exchange):
    # Python's os.replace can destroy an unreviewed concurrent edit. Require
    # native no-clobber creation or a swap that keeps both entries intact.
    import ctypes as c
    entry = RENAME.get(sys.platform)
    if entry is None:
        libc = c.CDLL(None, use_errno=True)
        require(sys.platform in ("darwin", "linux"))
        name, create = ("renameatx_np", 4) if sys.platform == "darwin" else ("renameat2", 1)
        rename = getattr(libc, name, None)
        require(rename is not None)
        rename.argtypes = [c.c_int, c.c_char_p, c.c_int, c.c_char_p, c.c_uint]
        entry = RENAME[sys.platform] = (libc, rename, create)
    _, rename, create = entry
    if rename(folder, os.fsencode(source), folder, os.fsencode(target), 2 if exchange else create) != 0:
        error = c.get_errno()
        if error in (errno.EEXIST, errno.ENOENT):
            raise Changed()
        if error in (errno.EACCES, errno.EPERM, errno.EROFS):
            raise Unsafe("no_access", place())
        raise OSError()


def publish(folder, name, payload, previous, guard):
    stage = ".worker-stage-" + secrets.token_hex(16)
    flags = os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_WRONLY
    try:
        fd = os.open(stage, flags, 0o600, dir_fd=folder)
    except PermissionError:
        raise Unsafe("no_access", place())
    except OSError as error:
        # A read-only disk refuses the same way.
        require(error.errno != errno.EROFS, "no_access", place())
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
                cleanup = stamp(info)
            require(stat.S_IMODE(info.st_mode) == 0o600)
            staged = cleanup, payload
            current = lookup(folder, stage)
            unchanged(current is not None and stamp(current) == cleanup
                      and current.st_ctime_ns == info.st_ctime_ns)

        guard()
        swap = previous is not None
        try:
            # Ctrl-C can arrive as the rename returns, so it must be undone too.
            move(folder, stage, name, swap)
            # An edit in the last instant before a swap must be given back.
            if swap:
                unchanged(same(read(folder, stage), previous))
            verified = read(folder, name)
            unchanged(same(verified, staged))
            guard()
            os.fsync(folder)
        except BaseException:
            # Even Ctrl-C must not leave an unverified worker in place.
            current = lookup(folder, name)
            if current and stamp(current) == staged[0]:
                move(folder, name, stage, swap)
                # A power cut must not bring the rejected file back.
                with suppress(OSError):
                    os.fsync(folder)
            raise
        cleanup = previous[0] if swap else None
        return staged + (verified[2],)
    finally:
        # A later writer can replace either name. Never clean up its entry.
        with suppress(OSError):
            item = lookup(folder, stage) if cleanup is not None else None
            if item and stamp(item) == cleanup:
                os.unlink(stage, dir_fd=folder)


def works():
    """Whether an agent is at work here. It reads its files as it goes."""
    name = os.fsencode(f"{FOLDER}/{WORKER}")
    try:
        if sys.platform != "linux":
            return name in subprocess.run(["/bin/ps", "-xww", "-o", "args="], stdin=subprocess.DEVNULL,
                                          capture_output=True, env={}, timeout=20, check=True).stdout
        # A small Linux has no ps.
        uid = os.geteuid()
        for number in filter(str.isdecimal, os.listdir("/proc")):
            with suppress(FileNotFoundError, ProcessLookupError), open(f"/proc/{number}/cmdline", "rb") as called:
                if os.fstat(called.fileno()).st_uid == uid and name in called.read():
                    return True
    except FileNotFoundError:
        raise ValueError()
    except subprocess.TimeoutExpired:
        # A loaded computer answers late. That is not idle, so ask again later.
        return True
    return False


def setup(worker_sha256, expected, payload_hex):
    require(os.name == "posix" and isinstance(worker_sha256, str) and DIGEST.fullmatch(worker_sha256))
    import fcntl

    install = expected is not None or payload_hex is not None
    require(FENCE is None or (isinstance(FENCE, (list, tuple)) and len(FENCE) == 3))
    sha256, older, fence_hex = (None, (), "") if FENCE is None else FENCE
    require(FENCE is None or (isinstance(sha256, str) and DIGEST.fullmatch(sha256)
            and isinstance(older, (list, tuple))
            and all(isinstance(item, str) and DIGEST.fullmatch(item) for item in older)
            and isinstance(fence_hex, str)))
    if install:
        require(expected == "absent" or (isinstance(expected, str) and DIGEST.fullmatch(expected)))
        require(payload_hex is not None or (sha256 and expected == worker_sha256))
        payload = unhex(payload_hex, worker_sha256) if payload_hex is not None else None
        fence_data = unhex(fence_hex, sha256) if sha256 else None

    # A login record may end HOME with a slash. It names the same folder.
    home = os.environ.get("HOME", "").rstrip("/")
    require(home.startswith("/") and not home.startswith("//")
            and os.path.normpath(home) == home, at="~")
    with ExitStack() as handles:
        def directory(name, parent, at):
            fd = enter(name, os.O_RDONLY, parent, at)
            handles.callback(os.close, fd)
            info = os.fstat(fd)
            owned(info, at)
            require(info.st_mode & 0o500 == 0o500, "no_access", at)
            return fd, identity(info)

        # A symlink in any part would name a different folder.
        flags = getattr(os, "O_PATH", os.O_RDONLY)
        parts = home.split("/")
        parent = None
        try:
            for part in ("/", *parts[1:-1]):
                # The next lookup needs only the directory we just opened.
                ancestor, parent = parent, enter(part, flags, parent, "~")
                if ancestor is not None:
                    os.close(ancestor)
            root, root_id = directory(parts[-1], parent, "~")
        except FileNotFoundError:
            require(lookup(None, home) is not None, at="~")
            raise
        except NotADirectoryError:
            raise Unsafe("other", "~")
        finally:
            if parent is not None:
                os.close(parent)
        initial = lookup(root, FOLDER)
        if initial is None:
            if not install:
                require(os.access(".", os.W_OK, dir_fd=root), "no_access", "~")
                return "missing", None, None
            unchanged(expected == "absent")
            if works():
                return "busy", None, None
            umask = os.umask(0o077)
            try:
                os.mkdir(FOLDER, mode=0o700, dir_fd=root)
            except PermissionError:
                raise Unsafe("no_access", "~")
            except OSError as error:
                require(error.errno != errno.EROFS, "no_access", "~")
                raise
            finally:
                os.umask(umask)
        folder, folder_id = directory(FOLDER, root, place())
        if initial is not None:
            unchanged(identity(initial) == folder_id)
        lock = fcntl.LOCK_EX if install else fcntl.LOCK_SH
        # Another check or install holds this only briefly. Nothing has changed yet.
        for retries in range(10, -1, -1):
            try:
                fcntl.flock(folder, lock | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if not retries:
                    return "busy", None, None
                time.sleep(0.1)

        def guard_file(name, verified):
            # Any write or change of mode moves ctime, so the bytes need no second read.
            seen, _, ctime = verified
            current = lookup(folder, name)
            unchanged(current is not None and stamp(current) == seen and current.st_ctime_ns == ctime)

        backup = None

        def guard():
            for parent, name, seen, at in ((None, home, root_id, "~"), (root, FOLDER, folder_id, place())):
                current = lookup(parent, name)
                unchanged(current is not None and identity(current) == seen)
                owned(current, at)
                require(current.st_mode & 0o500 == 0o500, "no_access", at)
            if backup is not None:
                guard_file(backup_name, backup)

        guard()
        previous = read(folder, WORKER)
        guard()
        old = digest(previous[1]) if previous else None
        stale = False
        if sha256 and (install or old == worker_sha256):
            fence = read(folder, BESIDE)
            beside = digest(fence[1]) if fence else None
            # One that a person changed stays as it is.
            stale = beside != sha256 and (beside is None or beside in older)
        backup_name = f".worker-{old}.bak" if old and old != worker_sha256 else None
        if not install:
            status = "missing" if not old else "current" if old == worker_sha256 else "different"
            if status == "current" and stale:
                status = "fence"
            # Never offer a write that the folder would refuse.
            require(status == "current" or os.access(".", os.W_OK, dir_fd=folder), "no_access")
            if backup_name:
                saved = read(folder, backup_name)
                # Never offer a write that would collide with another backup.
                require(saved is None or saved[1] == previous[1])
            return status, old, None

        unchanged(expected == (old or "absent") and (stale or old != worker_sha256))
        if initial is not None and works():
            return "busy", None, None
        # An interrupted upgrade leaves a valid backup. Reuse only an exact copy.
        saved = read(folder, backup_name) if backup_name else None
        unchanged(saved is None or saved[1] == previous[1])
        # A killed install leaves its stage file, and earlier upgrades leave old backups.
        # Stage files go before anything is written, so they cannot pile up and fill
        # the disk. Old backups go only once the upgrade holds.
        outdated = []
        uid = os.geteuid()
        with suppress(OSError), os.scandir(folder) as entries:
            for entry in entries:
                name = entry.name
                stage = TOKEN.fullmatch(name)
                if (stage
                        or (previous is not None and name != backup_name
                            and name.startswith(".worker-") and name.endswith(".bak")
                            and DIGEST.fullmatch(name[8:-4]))):
                    with suppress(OSError):
                        info = entry.stat(follow_symlinks=False)
                        if stat.S_ISREG(info.st_mode) and info.st_uid == uid:
                            if stage:
                                os.unlink(name, dir_fd=folder)
                            else:
                                outdated.append((name, stamp(info), info.st_ctime_ns))

        def prune():
            for name, seen, ctime in outdated:
                with suppress(OSError, Changed, Unsafe):
                    current = os.stat(name, dir_fd=folder, follow_symlinks=False)
                    if stamp(current) == seen and current.st_ctime_ns == ctime:
                        aside = ".worker-prune-" + secrets.token_hex(16)
                        move(folder, name, aside, False)
                        with suppress(OSError):
                            current = os.stat(aside, dir_fd=folder, follow_symlinks=False)
                            if stamp(current) == seen:
                                os.unlink(aside, dir_fd=folder)
                                continue
                        move(folder, aside, name, False)
        if not previous:
            # A crash must not lose a new folder, even one left by an earlier attempt.
            os.fsync(root)
        if stale:
            def guard_fence():
                guard()
                # A fence-only upgrade has no worker swap to catch a later edit.
                if old == worker_sha256:
                    guard_file(WORKER, previous)

            # First, so that a new worker never meets an old one.
            fence = publish(folder, BESIDE, fence_data, fence, guard_fence)
        if old == worker_sha256:
            prune()
            return "upgraded", old, old
        if previous:
            if saved is None or stat.S_IMODE(saved[0][2]) != 0o600:
                # Other accounts must not read the old worker through a loose copy.
                backup = publish(folder, backup_name, previous[1], saved, guard)
            else:
                backup = saved
                # The earlier attempt may have stopped before syncing its backup.
                try:
                    fd = os.open(backup_name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=folder)
                except PermissionError:
                    raise Unsafe("no_access", place(backup_name))
                except OSError as error:
                    unchanged(error.errno != errno.ELOOP)
                    raise
                try:
                    unchanged(stamp(os.fstat(fd)) == backup[0])
                    os.fsync(fd)
                finally:
                    os.close(fd)
                os.fsync(folder)
            guard_file(backup_name, backup)

        def guard_worker():
            guard()
            if sha256:
                guard_file(BESIDE, fence)

        publish(folder, WORKER, payload, previous, guard_worker)
        prune()
        return "upgraded" if old else "installed", worker_sha256, old


def main(worker_sha256, expected, payload_hex):
    why = {}
    try:
        status, installed, backup = setup(worker_sha256, expected, payload_hex)
    except (Changed, BlockingIOError, FileExistsError, FileNotFoundError):
        status, installed, backup = "changed", None, None
    except (OSError, ValueError, ImportError, AttributeError, NotImplementedError,
            subprocess.SubprocessError) as error:
        status, installed, backup = "unsafe", None, None
        word, at = error.args if isinstance(error, Unsafe) else ("other", place())
        why = dict(why=word, at=at)
    print(json.dumps(dict(version=1, status=status, installed_sha256=installed, backup_sha256=backup, **why)))
