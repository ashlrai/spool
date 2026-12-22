"""Plan and reclaim expired Spool inventory and abandoned compiler outputs.

Self-contained so the engine can run the identical reader on a selected host
with python -I -S -. The only accepted scope override is the pool's .spool cwd.
"""

import argparse
from contextlib import contextmanager, ExitStack
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import stat
import sys
import time

WINDOWS = os.name == "nt"
PLATFORM = "windows" if WINDOWS else "macos" if sys.platform == "darwin" else "linux"
WEEK = 7 * 86400
MIB = 1024 * 1024
MAX_READ = 32 * MIB
MAX_FILES = 4096
MAX_BYTES = 8192 * MIB
MAX_NAMES = 16384
MAX_INVENTORY = 128
MAX_BUILDS = 32
DIGEST = re.compile("[0-9a-f]{64}")
# Rust canonical paths can use the extended-length local drive prefix.
# Never accept network shares or arbitrary device paths.
LOCAL_DRIVE = re.compile(r"(?:\\\\\?\\)?[A-Za-z]:")
INVENTORY = re.compile(r"(?:(?:providers|software|integrations)-[0-9a-f]{64}|compute)-[0-9a-f]{64}\.json")
BUILD = re.compile(r"build-[0-9a-f]{32}")
LEASE = ".spool-build.json"
OBJECT = re.compile(r"lib[A-Za-z0-9_]+-[0-9a-f]{16}\.(rlib|rmeta|dylib|so)")
SIGNATURES = {
    "rlib": (b"!<arch>\n",),
    "rmeta": (b"rust\x00",),
    "dylib": (b"\xcf\xfa\xed\xfe", b"\xfe\xed\xfa\xcf"),
    "so": (b"\x7fELF",),
}


class Unsafe(Exception):
    """The current entry cannot be proven eligible."""


class Limit(Exception):
    """An incomplete preview can never authorize cleanup."""


class Changed(Exception):
    """The second pass found an entry outside the approved plan."""


def require(ok):
    if not ok:
        raise Unsafe()


def roots(pool):
    home = Path.home()
    data = home / {"macos": "Library/Application Support", "linux": ".local/share",
                   "windows": "AppData/Roaming"}[PLATFORM] / "Spool"
    state = Path.cwd() if pool else data / "pool/.spool"
    require(state.name == ".spool")
    return state / "inventory", data / "build-cache/v1"


def identity(info):
    return info.st_dev, info.st_ino


def stamp(info):
    return (*identity(info), info.st_nlink, info.st_mode, info.st_size,
            info.st_mtime_ns, info.st_ctime_ns)


def opening_stamp(info):
    # CPython on Windows can return creation time in lstat().st_ctime_ns
    # but metadata change time in fstat().st_ctime_ns. Use the explicit
    # creation timestamp across that boundary. Once opened, every check
    # and the reviewed cleanup plan retain the full descriptor stamp.
    fields = stamp(info)
    if WINDOWS and hasattr(info, "st_birthtime_ns"):
        return (*fields[:-1], info.st_birthtime_ns)
    return fields


def owned(info, private):
    if not WINDOWS:
        require(info.st_uid == os.geteuid() and not info.st_mode & (0o077 if private else 0o022))


def valid_file(info, device, private):
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_dev == device)
    owned(info, private)


if WINDOWS:
    import ctypes as c
    import ctypes.wintypes as w
    import msvcrt

    kernel = c.WinDLL("kernel32", use_last_error=True)
    security = c.WinDLL("advapi32", use_last_error=True)
    kernel.CreateFileW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID, w.DWORD, w.DWORD, w.HANDLE]
    kernel.CreateFileW.restype = w.HANDLE
    kernel.GetCurrentProcess.restype = w.HANDLE
    kernel.LocalFree.argtypes = [w.LPVOID]
    kernel.CloseHandle.argtypes = [w.HANDLE]
    kernel.SetFileInformationByHandle.argtypes = [w.HANDLE, c.c_int, w.LPVOID, w.DWORD]
    kernel.GetFileInformationByHandleEx.argtypes = [w.HANDLE, c.c_int, w.LPVOID, w.DWORD]
    security.GetSecurityInfo.argtypes = [w.HANDLE, c.c_int, w.DWORD] + [w.LPVOID] * 5
    security.OpenProcessToken.argtypes = [w.HANDLE, w.DWORD, w.LPVOID]
    security.GetTokenInformation.argtypes = [w.HANDLE, c.c_int, w.LPVOID, w.DWORD, w.LPVOID]
    security.EqualSid.argtypes = [w.LPVOID, w.LPVOID]

    def windows_owner(handle):
        # SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION and TokenUser.
        descriptor, owner, token = w.LPVOID(), w.LPVOID(), w.HANDLE()
        require(security.GetSecurityInfo(handle, 1, 1, c.byref(owner), None, None, None,
                                         c.byref(descriptor)) == 0)
        try:
            require(security.OpenProcessToken(kernel.GetCurrentProcess(), 8, c.byref(token)))
            try:
                user, size = c.create_string_buffer(512), w.DWORD()
                require(security.GetTokenInformation(token, 1, user, len(user), c.byref(size)))
                require(owner.value and security.EqualSid(owner, w.LPVOID.from_buffer(user)))
            finally:
                kernel.CloseHandle(token)
        finally:
            kernel.LocalFree(descriptor)

    @contextmanager
    def windows_handle(path, directory=False, check_owner=True, delete=False):
        # Deny delete sharing on each ancestor. OPEN_REPARSE_POINT prevents
        # opening the target of a link or junction in the final component.
        access = (0x80 if directory else 0x80000000) | (0x20000 if check_owner else 0)
        handle = kernel.CreateFileW(str(path), access | (0x10000 if delete else 0),
                                    3 if directory else 0, None, 3, 0x02200000, None)
        if handle == w.HANDLE(-1).value:
            raise c.WinError(c.get_last_error())
        try:
            attrs = (w.DWORD * 2)()
            require(kernel.GetFileInformationByHandleEx(handle, 9, attrs, c.sizeof(attrs)))
            require(not attrs[0] & 0x400 and bool(attrs[0] & 0x10) == directory)
            if check_owner:
                windows_owner(handle)
            if directory:
                yield None
            else:
                fd = msvcrt.open_osfhandle(handle, os.O_RDONLY | os.O_BINARY)
                handle = None
                try:
                    yield fd
                finally:
                    os.close(fd)
        finally:
            if handle is not None:
                kernel.CloseHandle(handle)

    def remove(folder, name, fd, info):
        require(stamp(os.fstat(fd)) == stamp(info))
        disposition = w.BOOL(1)
        require(kernel.SetFileInformationByHandle(msvcrt.get_osfhandle(fd), 4,
                                                  c.byref(disposition), c.sizeof(disposition)))
else:
    import fcntl

    def remove(folder, name, fd, info):
        # POSIX cannot unlink by handle. Isolate one name using renameat
        # and compare it to the still-open descriptor before unlinking. A
        # replacement raced into that slot is kept, never followed or erased.
        stage = ".spool-reclaim-" + secrets.token_hex(16)
        os.mkdir(stage, mode=0o700, dir_fd=folder.fd)
        with folder.child(stage, private=True) as temporary:
            moved = False
            try:
                require(stamp(os.fstat(fd)) == stamp(info))
                os.rename(name, "item", src_dir_fd=folder.fd, dst_dir_fd=temporary.fd)
                moved = True
                staged = temporary.stat("item")
                # A rename changes ctime. Compare all other fields and check
                # the open descriptor again including its new ctime.
                require(stamp(staged)[:-1] == stamp(info)[:-1] and stamp(os.fstat(fd)) == stamp(staged))
                require(identity(folder.stat(stage)) == temporary.key)
                os.unlink("item", dir_fd=temporary.fd)
            except (Unsafe, OSError):
                if moved:
                    restore(temporary.fd, folder.fd, name)
                raise
            finally:
                # Never delete a nonempty staging directory or undercount
                # removed files if just this empty directory cannot be removed.
                try:
                    if identity(folder.stat(stage)) == temporary.key:
                        os.rmdir(stage, dir_fd=folder.fd)
                except OSError:
                    pass

    def restore(stage, parent, name):
        # Best effort exclusive restore. Leave a conflicting entry held in
        # the private staging directory if its original name is now occupied.
        import ctypes
        libc = ctypes.CDLL(None)
        if sys.platform == "darwin":
            operation, flags = getattr(libc, "renameatx_np", None), 4
        else:
            operation, flags = getattr(libc, "renameat2", None), 1
        if operation:
            operation(stage, b"item", parent, os.fsencode(name), flags)


class Folder:
    """Bound directory descriptor (POSIX) or ancestor-pinned path (Windows)."""

    def __init__(self, path, fd, info):
        self.path, self.fd, self.key = path, fd, identity(info)

    @classmethod
    @contextmanager
    def open(cls, path, parent=None, private=None):
        with ExitStack() as stack:
            if WINDOWS:
                stack.enter_context(windows_handle(path, directory=True, check_owner=private is not None))
                fd, info = None, path.lstat()
            else:
                fd = os.open(path.name if parent else path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW,
                             dir_fd=parent.fd if parent else None)
                stack.callback(os.close, fd)
                info = os.fstat(fd)
            if private is not None:
                owned(info, private)
            yield cls(path, fd, info)

    def child(self, name, private=False):
        return self.open(self.path / name, self, private)

    def stat(self, name):
        if WINDOWS:
            return (self.path / name).lstat()
        return os.stat(name, dir_fd=self.fd, follow_symlinks=False)

    @contextmanager
    def file(self, name, *, private=True, lock=False, delete=False):
        initial = self.stat(name)
        valid_file(initial, self.key[0], private)
        with ExitStack() as stack:
            if WINDOWS:
                fd = stack.enter_context(windows_handle(self.path / name, delete=delete))
            else:
                fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=self.fd)
                stack.callback(os.close, fd)
                if lock:
                    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            info = os.fstat(fd)
            require(opening_stamp(info) == opening_stamp(initial))
            yield fd, info


@contextmanager
def directory(path):
    require(path.is_absolute() and ".." not in path.parts and len(path.parts) <= 64)
    if WINDOWS:
        require(LOCAL_DRIVE.fullmatch(path.drive))
    with ExitStack() as stack:
        folder = stack.enter_context(Folder.open(Path(path.anchor)))
        for i, part in enumerate(path.parts[1:], start=1):
            # Only the final two directories are managed private state.
            private = True if i >= len(path.parts) - 2 else None
            folder = stack.enter_context(folder.child(part, private))
        yield folder


def unique(pairs):
    obj = dict(pairs)
    require(len(pairs) == len(obj))
    return obj


def fields(obj, keys):
    require(isinstance(obj, dict) and obj.keys() == set(keys.split()))


def old(value, cutoff):
    require(type(value) is int and 0 < value <= cutoff)


def snapshot(kind, data, cutoff):
    """Only recognize serialized Spool snapshots, never generic JSON files."""
    if kind == "compute":
        fields(data, "machines")
        machines = data["machines"]
        require(isinstance(machines, dict) and 0 < len(machines) <= 65)
        samples = 0
        for machine in machines.values():
            fields(machine, "scan_failed trend")
            require(type(machine["scan_failed"]) is bool and isinstance(machine["trend"], list)
                    and len(machine["trend"]) <= 30)
            for row in machine["trend"]:
                # Older histories predate disk sampling. Current reports
                # serialize all three optional fields even if unavailable.
                require(isinstance(row, dict))
                disk = " disk_total_bytes disk_free_bytes disk_pressure" if "disk_total_bytes" in row else ""
                fields(row, "version platform observed_at sample_ms cpu_threads cpu_busy_bps load_1m "
                       "ram_total_bytes ram_available_bytes swap_total_bytes swap_used_bytes "
                       "compressed_bytes commit_limit_bytes commit_used_bytes swap_in_bytes_per_sec "
                       "swap_out_bytes_per_sec pressure memory_pressure" + disk)
                if disk:
                    total, free = row["disk_total_bytes"], row["disk_free_bytes"]
                    require((total is None and free is None) or
                            (type(total) is int and type(free) is int and 0 <= free <= total and 0 < total < 2**64))
                    require(row["disk_pressure"] in (None, "normal", "elevated", "critical", "unknown"))
                require(type(row["version"]) is int and row["version"] == 1)
                old(row["observed_at"], cutoff)
                samples += 1
        require(samples)
        return
    keys = {"providers": "devin grok cloud", "integrations": "refresh sources", "software": "platform tools"}
    fields(data, "version observed_at " + keys[kind])
    require(type(data["version"]) is int and data["version"] == 1)
    old(data["observed_at"], cutoff)
    if kind == "providers":
        for key, shape in (("devin", "plan families other"),
                           ("grok", "cli cli_version usage used_percent reset_at cloud_key billing"),
                           ("cloud", "cloud_key state models billing")):
            if data[key] is not None:
                fields(data[key], "version observed_at " + shape)
                require(type(data[key]["version"]) is int and data[key]["version"] == 1)
                old(data[key]["observed_at"], cutoff)
    elif kind == "software":
        require(data["platform"] in ("linux", "macos", "windows")
                and isinstance(data["tools"], dict) and 0 < len(data["tools"]) <= 128)
        for tool in data["tools"].values():
            fields(tool, "current available manager state detail observed_at")
            old(tool["observed_at"], cutoff)
    else:
        require(data["refresh"] is True)
        fields(data["sources"], "codex_mcp codex_apps codex_plugins claude_plugins python_sdks node_sdks")
        for source in data["sources"].values():
            fields(source, "state items other")
            require(isinstance(source["items"], list) and len(source["items"]) <= 128)
            for item in source["items"]:
                fields(item, "id enabled reachable callable auth tools")


def lease(data, name, key, cutoff):
    fields(data, "version kind id created_at tag sha platform dev ino")
    require(type(data["version"]) is int and data["version"] == 1
            and data["kind"] == "source-build-targets" and data["id"] == name
            and data["platform"] == PLATFORM and type(data["dev"]) is int and type(data["ino"]) is int
            and (data["dev"], data["ino"]) == key
            and isinstance(data["tag"], str) and len(data["tag"]) <= 64
            and re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", data["tag"])
            and isinstance(data["sha"], str) and re.fullmatch("[0-9a-f]{40}", data["sha"]))
    old(data["created_at"], cutoff)


def digest(value):
    return hashlib.sha256(json.dumps(value, separators=(",", ":")).encode()).hexdigest()


class Scan:
    def __init__(self, cutoff, deadline, expected=None):
        self.cutoff, self.deadline, self.expected = cutoff, deadline, expected
        self.seen = self.read = self.scanned = self.size = self.deleted = self.reclaimed = 0
        self.truncated = self.blocked = self.interrupted = False
        self.categories = {kind: {"files": 0, "bytes": 0} for kind in ("inventory", "scratch")}
        self.rows = {}

    def bound(self, condition=True):
        if not condition or time.monotonic() > self.deadline:
            raise Limit()

    def names(self, folder, pattern, quota=MAX_NAMES):
        names = []
        with os.scandir(folder.path if WINDOWS else folder.fd) as entries:
            for entry in entries:
                self.seen += 1
                self.bound(self.seen <= MAX_NAMES)
                if pattern.fullmatch(entry.name):
                    self.bound(len(names) < quota)
                    names.append(entry.name)
        return sorted(names)

    def parse(self, fd, info, maximum):
        require(0 < info.st_size <= maximum)
        self.read += info.st_size
        self.bound(self.read <= MAX_READ)
        body = os.read(fd, info.st_size)
        require(len(body) == info.st_size and stamp(os.fstat(fd)) == stamp(info))
        try:
            data = json.loads(body.decode("utf8"), object_pairs_hook=unique,
                              parse_constant=lambda _: require(False))
        except (ValueError, RecursionError) as exc:
            raise Unsafe() from exc
        return data, hashlib.sha256(body).hexdigest()

    def stale(self, info):
        return 0 < info.st_mtime_ns <= self.cutoff * 1_000_000_000

    def accept(self, kind, key, folder, name, fd, info, locked, fingerprint):
        self.bound(len(self.rows) < MAX_FILES and self.size + info.st_size <= MAX_BYTES)
        if kind == "inventory":
            self.bound(self.categories[kind]["files"] < MAX_INVENTORY)
        lock_folder, lock_name, lock_fd, lock_info = locked
        require(stamp(os.fstat(lock_fd)) == stamp(lock_info) and self.stale(info))
        if not WINDOWS:
            require(stamp(lock_folder.stat(lock_name)) == stamp(lock_info))
        row = (folder.key, stamp(info), lock_folder.key, stamp(lock_info), fingerprint)
        if self.expected is not None:
            if self.expected.get(key) != row:
                raise Changed()
            self.interrupted = True
            remove(folder, name, fd, info)
            self.interrupted = False
            self.deleted += 1
            self.reclaimed += info.st_size
        self.rows[key] = row
        self.size += info.st_size
        self.categories[kind]["files"] += 1
        self.categories[kind]["bytes"] += info.st_size

    def inventory(self, folder):
        for name in self.names(folder, INVENTORY, 1024):
            self.bound()
            self.scanned += 1
            kind = name.split("-", 1)[0]
            lock = name[:-5] + ".lock"
            try:
                if not self.stale(folder.stat(name)):
                    continue
                with folder.file(lock, lock=True) as (guard, receipt):
                    require(receipt.st_size == 0)
                    with folder.file(name, delete=self.expected is not None) as (fd, info):
                        require(self.stale(info))
                        data, checksum = self.parse(fd, info, (4 if kind == "compute" else 1) * MIB)
                        snapshot(kind, data, self.cutoff)
                        self.accept("inventory", name, folder, name, fd, info,
                                    (folder, lock, guard, receipt), checksum)
            except (OSError, Unsafe):
                if self.interrupted:
                    raise

    def artifacts(self, build, tool, guard, checksum):
        with ExitStack() as stack:
            folder = build
            for part in (tool, "release", "deps"):
                folder = stack.enter_context(folder.child(part))
                require(folder.key[0] == build.key[0])
            for name in self.names(folder, OBJECT):
                self.bound()
                self.scanned += 1
                try:
                    with folder.file(name, private=False, delete=self.expected is not None) as (fd, info):
                        require(self.stale(info) and info.st_size >= 8)
                        self.read += 8
                        self.bound(self.read <= MAX_READ)
                        header = os.read(fd, 8)
                        require(len(header) == 8 and stamp(os.fstat(fd)) == stamp(info))
                        require(header.startswith(SIGNATURES[name.rsplit(".", 1)[1]]))
                        key = f"{build.path.name}/{tool}/release/deps/{name}"
                        self.accept("scratch", key, folder, name, fd, info, guard, (checksum, header.hex()))
                except (OSError, Unsafe):
                    if self.interrupted:
                        raise

    def scratch(self, folder):
        for name in self.names(folder, BUILD, MAX_BUILDS):
            try:
                with folder.child(name, private=True) as build, build.file(LEASE, lock=True) as (fd, info):
                    require(build.key[0] == folder.key[0] and self.stale(info))
                    data, checksum = self.parse(fd, info, 1024)
                    lease(data, name, build.key, self.cutoff)
                    for tool in ("desktop", "engine"):
                        try:
                            self.artifacts(build, tool, (build, LEASE, fd, info), checksum)
                        except (OSError, Unsafe):
                            if self.interrupted:
                                raise
            except (OSError, Unsafe):
                if self.interrupted:
                    raise

    def run(self, paths):
        try:
            for path, scan in zip(paths, (self.inventory, self.scratch)):
                self.bound()
                try:
                    with directory(path) as folder:
                        scan(folder)
                except FileNotFoundError:
                    if self.interrupted:
                        raise
            self.bound()
        except Limit:
            self.truncated = True
        except (Changed, OSError, Unsafe):
            self.blocked = True


def report(pool=False, expected=None):
    import socket

    now = int(time.time())
    start = time.monotonic()
    preview = Scan(now - WEEK, start + 6)
    paths = ()
    hostname = ""
    try:
        hostname = socket.gethostname()
        paths = roots(pool)
        preview.run(paths)
    except (OSError, Unsafe, RuntimeError):
        preview.blocked = True
    scope = [PLATFORM, hostname, [str(path) for path in paths]]
    plan = digest([1, scope, sorted(preview.rows.items())])
    state = "preview"
    files = reclaimed = 0
    if preview.blocked or preview.truncated:
        state = "blocked"
    elif expected is not None:
        state = "changed"
        if expected == plan:
            apply = Scan(preview.cutoff, start + 12, preview.rows)
            apply.run(paths)
            files, reclaimed = apply.deleted, apply.reclaimed
            if apply.blocked or apply.truncated or apply.rows != preview.rows:
                state = "partial" if files or apply.interrupted else "changed"
            else:
                state = "applied"
    return dict(version=1, observed_at=now, platform=PLATFORM, state=state,
                plan_sha256=plan, scanned_files=preview.scanned, eligible_files=len(preview.rows),
                eligible_bytes=preview.size, reclaimed_files=files, reclaimed_bytes=reclaimed,
                skipped_files=preview.scanned - len(preview.rows), truncated=preview.truncated,
                categories=preview.categories)


class Arguments(argparse.ArgumentParser):
    def error(self, message):
        self.exit(2, "invalid storage request\n")


def main():
    parser = Arguments(allow_abbrev=False)
    parser.add_argument("--pool-inventory", action="store_true")
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--expect-plan")
    args = parser.parse_args()
    if args.apply != (args.expect_plan is not None) or (args.apply and not DIGEST.fullmatch(args.expect_plan)):
        parser.error("invalid plan")
    print(json.dumps(report(args.pool_inventory, args.expect_plan), separators=(",", ":")))


if __name__ == "__main__":
    main()
