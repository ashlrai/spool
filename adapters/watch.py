#!/usr/bin/env python3
"""Submit stable snapshots of explicitly selected missions to the local Spool queue."""

import argparse
import errno
import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import re
import stat
import subprocess
import sys
import time

MAX = 2 * 1024 * 1024
FIELDS = ("input_sha256", "pool_sha256", "definition_sha256")
EX_TEMPFAIL = getattr(os, "EX_TEMPFAIL", 75)


def require(ok):
    if not ok:
        raise ValueError()


REFUSALS = {
    "invalid_options": "run watch --help, correct the options, then restart watch",
    "missing": "restore it or correct its path, then restart watch",
    "unreadable": "make it readable or correct its path, then restart watch",
    "invalid": "correct its JSON or version, then restart watch",
    "trusted_input_changed": "review or revert the change, then restart watch",
    "invalid_reply": "point --spool at a compatible spool executable, then restart watch",
    "not_executable": "make it executable or point --spool at a spool executable, then restart watch",
}


class Refused(ValueError):
    def __init__(self, reason, component=None, *, action=None):
        self.fields = dict(reason=reason, action=REFUSALS[reason] if action is None else action)
        if component is not None:
            self.fields["component"] = component


def locate(path, kind):
    try:
        return path.resolve(strict=True)
    except PermissionError:
        raise Refused("unreadable", kind) from None
    except (OSError, RuntimeError, ValueError):
        raise Refused("missing", kind) from None


def contained(parent, name, kind, cache):
    candidate = parent / name
    key = (parent, candidate)
    cached = cache.get(key)
    if cached is not None:
        found, identity = cached
        try:
            info = os.lstat(candidate)
        except OSError:
            info = None
        if info is not None and same(info) == identity:
            return candidate, found
    resolved = candidate.resolve()
    require(resolved.is_relative_to(parent))
    require((found := locate(candidate, kind)).is_relative_to(parent))
    if any(part.lower() == ".git" for part in found.parts):
        raise Refused("invalid", "mission",
                      action="use a mission and its inputs outside .git, then restart watch")
    try:
        info = os.stat(found)
    except OSError:
        pass
    else:
        cache[key] = found, same(info)
    return candidate, found


def same(info):
    # A link or a new file can get the number of the one that was just removed.
    return info.st_dev, info.st_ino, info.st_mode, info.st_ctime_ns


def event(name, **fields):
    print(json.dumps(dict(version=1, event=name, **fields), separators=(",", ":")), flush=True)


def decode(raw):
    def unique(pairs):
        data = dict(pairs)
        require(len(data) == len(pairs))
        return data

    def reject_constant(_):
        raise ValueError()

    data = json.loads(raw.decode(), object_pairs_hook=unique, parse_constant=reject_constant)
    require(type(data["version"]) is int and data["version"] == 1)
    return data


class NotRegular(ValueError):
    pass


class TooLarge(ValueError):
    pass


def stamp(path):
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode):
        raise NotRegular()
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns, info.st_nlink


def unchanged(path, before):
    """True when path is still the regular file that carried the stamp before."""
    try:
        return stamp(path) == before
    except (OSError, ValueError):
        return False


def directory(path, follow=True):
    """Device and inode of the folder at path, or None when it is gone or not a folder."""
    try:
        info = os.stat(path) if follow else os.lstat(path)
    except OSError:
        return None
    return (info.st_dev, info.st_ino) if stat.S_ISDIR(info.st_mode) else None


def open_flags():
    return (
        os.O_RDONLY
        | getattr(os, "O_BINARY", 0)
        | getattr(os, "O_NOFOLLOW", 0)
        | getattr(os, "O_NONBLOCK", 0)
    )


def _read_fingerprint(path, collect):
    digest = hashlib.sha256()
    before = stamp(path)
    if collect is not None and before[2] > MAX:
        raise TooLarge()
    # A rename between lstat and open must not redirect us to a link or block on a FIFO.
    fd = os.open(path, open_flags())
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and (info.st_dev, info.st_ino) == before[:2])
        total = 0
        while total < before[2]:
            block = stream.read(min(before[2] + 1 - total, MAX + 1))
            require(block)
            total += len(block)
            require(total <= before[2])
            digest.update(block)
            if collect is not None and len(collect) <= MAX:
                collect.extend(block[: MAX + 1 - len(collect)])
    after = stamp(path)
    return before, after, digest.digest()


def fingerprint(path, collect=None, renamed=False):
    """All reads need a stable full stamp; only the controller may retry a link change."""
    previous = None
    for _ in range(3 if renamed else 1):
        before, after, digest = _read_fingerprint(path, collect)
        if previous is not None:
            require((before, digest) == previous)
        if before == after:
            return before, digest
        # A shift can add or remove another name for its program, but that is no
        # proof that the bytes stayed the same. Re-read until one full stamp and
        # the digest agree. Never retry a non-controller pin or a collected body.
        require(renamed and collect is None and before[:4] == after[:4] and before[5] != after[5])
        previous = after, digest
    raise ValueError()


class Pins:
    """Retain both the operator's original path and its canonical destination."""

    def __init__(self):
        self.files = {}
        self.roots = {}
        self.roles = {}
        self.pool_hash = None
        # Missions often list the same sources. Share their fingerprints to read each edit once.
        self.cache = {}
        self.contained = {}
        self.contents = {}

    def pin(self, path, kind="input"):
        if kind in ("spool", "pool"):
            self.roles[kind] = path
        if path in self.files:
            return self.files[path][0]
        target = locate(path, kind)
        if not target.is_file():
            raise Refused("missing", kind)
        contents = bytearray() if kind == "mission" else None
        try:
            self.files[path] = (target, *fingerprint(target, contents, kind == "spool"), kind)
        except TooLarge:
            raise Refused("invalid", "mission",
                          action="shrink the mission file to at most 2 MiB, then restart watch") from None
        except PermissionError:
            raise Refused("unreadable", kind) from None
        except (OSError, ValueError):
            raise Refused("trusted_input_changed", kind) from None
        if contents is not None:
            self.contents[path] = bytes(contents)
        return target

    def check(self, keys=None, root_keys=None):
        roots = self.roots.items() if root_keys is None else [
            (key, self.roots[key]) for key in root_keys
        ]
        checked_roots = {}
        for path, (root, inode) in roots:
            actual = checked_roots.get(root)
            if actual is None:
                actual = checked_roots[root] = directory(root, follow=False)
            if actual != inode or (path != root and directory(path) != inode):
                raise Refused("trusted_input_changed", "source_root")
        files = self.files.items() if keys is None else [
            (key, self.files[key]) for key in keys
        ]
        checked_files = {}
        rehashed = {}
        for path, (target, before, digest, kind) in files:
            try:
                key = (target, before)
                ok = checked_files.get(key)
                if ok is None:
                    ok = checked_files[key] = unchanged(target, before)
                changed = not ok
                if not changed and path != target:
                    info = os.stat(path)
                    changed = (info.st_dev, info.st_ino) != before[:2]
                if changed:
                    require(path.resolve(strict=True) == target)
                    key = (target, kind == "spool")
                    if key not in rehashed:
                        rehashed[key] = fingerprint(target, None, kind == "spool")
                    now, current = rehashed[key]
                    require(digest == current)
            except PermissionError:
                raise Refused("unreadable", kind) from None
            except (OSError, ValueError, RuntimeError):
                raise Refused("trusted_input_changed", kind) from None
            if (
                kind == "spool"
                and (changed or os.name != "posix")
                and not os.access(target, os.X_OK)
            ):
                raise Refused("not_executable", "spool")
            if changed:
                self.files[path] = (target, now, digest, kind)


# The way to the internet where that leads through a proxy or needs certificates of its own, and where
# settings are. `spool service` keeps the same ones.
WAYS = ("HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy", "SSL_CERT_FILE",
        "SSL_CERT_DIR", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME")


def shell():
    """What the queue needs of ours: its programs, where a person is signed in to them, and how they
    get there."""
    path = os.environ.get("PATH", os.defpath).split(os.pathsep)
    kept = {key: os.environ[key] for key in ("HOME", "USERPROFILE", "SystemRoot", *WAYS) if key in os.environ}
    return dict(kept, PATH=os.pathsep.join(filter(os.path.isabs, path)))


def same_content(left, right):
    """A touch changes a file's stamp without changing its content."""
    return left is not None and right is not None and (
        left == right or [digest for _, digest in left] == [digest for _, digest in right]
    )


class Mission:
    def __init__(self, path, pins, seen):
        self.path = pins.pin(path, "mission")
        before = pins.files[path][1]
        raw = pins.contents.pop(path, None)
        try:
            fd = os.open(self.path, open_flags())
            with os.fdopen(fd, "rb") as stream:
                info = os.fstat(fd)
                require(stat.S_ISREG(info.st_mode) and (info.st_dev, info.st_ino) == before[:2])
                if raw is None:
                    raw = stream.read(MAX + 1)
            require(stamp(self.path) == before)
        except PermissionError:
            raise Refused("unreadable", "mission") from None
        except (OSError, ValueError):
            raise Refused("trusted_input_changed", "mission") from None
        if len(raw) > MAX:
            raise Refused("invalid", "mission",
                          action="shrink the mission file to at most 2 MiB, then restart watch")
        try:
            spec = decode(raw)
            files, checks = spec["files"], spec.get("verify_files", [])
            require(isinstance(files, list) and isinstance(checks, list) and 1 <= len(files) <= 512)
            require(all(isinstance(p, str) and "\x00" not in p for p in [spec["root"], *files, *checks]))
        except (ValueError, KeyError, TypeError):
            raise Refused("invalid", "mission") from None
        root, self.root = contained(self.path.parent, spec["root"], "source_root", pins.contained)
        self.pin_keys = {path, *pins.roles.values()}
        self.root_keys = {root}
        if (inode := directory(self.root, False)) is None:
            raise Refused("missing", "source_root")
        self.root_inode = inode
        identity = self.root, inode
        if pins.roots.setdefault(root, identity) != identity:
            raise Refused("trusted_input_changed", "source_root")
        for check in checks:
            # Pin the named path; contained() already checked its resolved target.
            check_path, found = contained(self.path.parent, check, "verify_file", pins.contained)
            if pins.pin(check_path, "verify_file") != found:
                raise Refused("trusted_input_changed", "verify_file")
            self.pin_keys.add(check_path)
        self.sources = []
        self.dirs = []
        seen_dirs = {self.root}
        for name in files:
            if "\\" in name or PureWindowsPath(name).drive or any(
                p.lower() in ("", ".", "..", ".git") for p in name.split("/")
            ):
                raise Refused("invalid", "mission")
            path = self.root / name
            self.sources.append(path)
            chain = []
            for parent in path.parents:
                if parent in seen_dirs:
                    break
                chain.append(parent)
                seen_dirs.add(parent)
            self.dirs.extend(reversed(chain))
        self.definition = self.last_error = self.settled = self.pending = None
        # One digest per accepted snapshot. Returning to old content needs no queue calls.
        self.sent = set()
        self.cache = pins.cache
        self.previous = self.sample(seen)

    def sample(self, seen):
        """Only source files can be transiently absent during an editor save."""
        updates = {}
        self.gone = False
        self.unreadable = False
        self.not_regular = False
        try:
            require(directory(self.root, False) == self.root_inode)
            for folder in self.dirs:
                key = ("dir", folder)
                identity = directory(folder, False)
                require(identity)
                if key in seen:
                    require(seen[key] == identity)
                else:
                    seen[key] = identity
            marks = []
            remaining = MAX
            for path in self.sources:
                entry = seen.get(path) or updates.get(path)
                if entry is None:
                    mark = stamp(path)
                    require(mark[2] <= remaining and mark[5] == 1)
                    if path not in self.cache or self.cache[path][0] != mark:
                        entry = fingerprint(path)
                        require(entry[0][5] == 1)
                        updates[path] = entry
                    else:
                        entry = self.cache[path]
                        seen[path] = entry
                remaining -= entry[0][2]
                require(remaining >= 0)
                marks.append(entry)
        except (OSError, ValueError, RuntimeError) as error:
            marks = None
            self.not_regular = isinstance(error, NotRegular)
            self.unreadable = isinstance(error, PermissionError)
            # A missing file cannot be sized, so poll need not measure the others.
            self.gone = isinstance(error, FileNotFoundError)
        if directory(self.root, False) != self.root_inode or not all(
            directory(d, False) == seen.get(("dir", d)) for d in self.dirs
        ):
            # poll must not size files in a replacement folder.
            self.gone = True
            return None
        if updates:
            # Keep verified fingerprints even if a later file was missing.
            self.cache.update(updates)
            if marks is not None:
                seen.update(updates)
        return marks

    def poll(self, app, pins, index, seen):
        current = self.sample(seen)
        previous, self.previous = self.previous, current
        if current is not None and current == self.settled:
            return None, 0, None
        stable = same_content(current, previous)
        if current is None or (app.once and not stable):
            if self.not_regular and not self.gone:
                return "unstable", 1, "input_not_regular"
            if self.unreadable and not self.gone:
                return "unstable", 1, "input_unreadable"
            try:
                require(not self.gone)
                require(directory(self.root, False) == self.root_inode)
                dirs = [directory(d, False) for d in self.dirs]
                require(all(dirs))
                marks = [stamp(path) for path in self.sources]
                large = all(m[5] == 1 for m in marks) and sum(m[2] for m in marks) > MAX
                if large:
                    # A folder may have been replaced while we collected sizes.
                    require(directory(self.root, False) == self.root_inode)
                    require([directory(d, False) for d in self.dirs] == dirs)
                    # A folder put back since then leaves different files at these paths.
                    require([stamp(path) for path in self.sources] == marks)
            except (OSError, ValueError):
                large = False
            return "unstable", 1, "input_too_large" if large else "input_unstable"
        if not stable:
            return None, 0, None
        contents = hashlib.sha256(b"".join(digest for _, digest in current)).digest()
        if contents in self.sent:
            self.settled = current
            return None, 0, None

        def queue(action, *args):
            try:
                result = subprocess.run(
                    [app.spool, "queue", action, self.path, "--pool", app.pool, *args],
                    env=app.env,
                    stdin=subprocess.DEVNULL,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.DEVNULL,
                    timeout=10,
                )
            except subprocess.TimeoutExpired:
                return None, 124, "spool_timeout"
            except OSError as error:
                if error.errno in (errno.ENOEXEC, errno.ENOENT, errno.EACCES):
                    raise Refused("not_executable", "spool") from None
                # Process, memory and descriptor limits are transient. The next tick can retry.
                limits = (errno.ENOMEM, errno.EMFILE, errno.ENFILE)
                if not isinstance(error, BlockingIOError) and error.errno not in limits:
                    raise
                return None, EX_TEMPFAIL, "resource_limit"
            finally:
                seen.clear()
                pins.check(self.pin_keys, self.root_keys)
            if result.returncode:
                return (
                    None,
                    result.returncode if result.returncode > 0 else 128 - result.returncode,
                    "spool_exit",
                )
            try:
                require(len(result.stdout) <= 65536)
                data = decode(result.stdout)
                require(all(re.fullmatch("[0-9a-f]{64}", data[k]) for k in FIELDS))
            except (ValueError, KeyError, TypeError):
                raise Refused("invalid_reply", "spool") from None
            return data, 0, None

        cached = self.pending and self.pending[0] == contents
        data, code, reason = (self.pending[1], 0, None) if cached else queue("inspect")
        if code:
            return "inspect_failed", code, reason
        source, pool, definition = [data[k] for k in FIELDS]
        if pins.pool_hash not in (None, pool):
            raise Refused("trusted_input_changed", "pool")
        if self.definition not in (None, definition):
            raise Refused("trusted_input_changed", "mission")
        pins.pool_hash, self.definition = pool, definition
        # Rust hashed content, so a touch during inspection is not a change.
        after = current if cached else self.sample({})
        self.previous = after
        if not same_content(after, current):
            return "unstable", 1, "input_unstable"
        self.pending = (contents, data)
        # Rust owns the content hashes and checks all three again at publication.
        identity = json.dumps([str(self.path), source, pool, definition]).encode()
        job = "watch-" + hashlib.sha256(identity).hexdigest()
        receipt, code, reason = queue(
            "add",
            "--id",
            job,
            "--expect-input",
            source,
            "--expect-pool",
            pool,
            "--expect-definition",
            definition,
        )
        if code:
            if reason == "spool_exit":
                # Spool refused the reply it gave. Hash again instead of resending it.
                self.pending = None
            return "add_failed", code, reason
        try:
            require(receipt["id"] == job and all(receipt[k] == data[k] for k in FIELDS))
            require(receipt["accepted"] is True and type(receipt["duplicate"]) is bool)
        except (ValueError, KeyError, TypeError):
            raise Refused("invalid_reply", "spool") from None
        self.sent.add(contents)
        self.settled = after
        event("duplicate" if receipt["duplicate"] else "queued", mission=index, id=job)
        return None, 0, None


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # The message can repeat private arguments.
        raise Refused("invalid_options")


def main():
    cli = Parser(description=__doc__, allow_abbrev=False)
    cli.add_argument(
        "--spool", required=True, type=Path, help="path to the trusted Spool executable"
    )
    cli.add_argument("--pool", required=True, type=Path)
    cli.add_argument("--mission", required=True, action="append", type=Path)
    cli.add_argument(
        "--interval", type=float, default=1, help="seconds between samples, 0.01-3600 (default 1)"
    )
    cli.add_argument(
        "--once", action="store_true", help="sample twice, submit stable inputs and exit"
    )
    app = cli.parse_args()
    if not 0.01 <= app.interval <= 3600:
        cli.error("interval")
    app.env = shell()
    pins = Pins()
    app.spool, app.pool = pins.pin(app.spool, "spool"), pins.pin(app.pool, "pool")
    if not os.access(app.spool, os.X_OK):
        raise Refused("not_executable", "spool")
    seen = {}
    missions = [Mission(path, pins, seen) for path in app.mission]
    if len({m.path for m in missions}) != len(missions):
        cli.error("mission")
    while True:
        time.sleep(app.interval)
        pins.check()
        failure = 0
        seen = {}
        for index, mission in enumerate(missions, 1):
            name, code, reason = mission.poll(app, pins, index, seen)
            if code and mission.last_error != (name, code, reason):
                fix, retry = {
                    "input_too_large": (
                        "shrink the listed files to at most 2 MiB in total",
                        ", then restart watch",
                    ),
                    "input_not_regular": (
                        "make the listed paths regular files",
                        ", then run watch again",
                    ),
                    "input_unreadable": (
                        "make the listed files readable",
                        ", then run watch again",
                    ),
                }.get(reason, ("", "run watch again"))
                action = fix + (
                    retry if app.once else ("; " if fix else "") + "watch retries on the next tick"
                )
                event(name, mission=index, code=code, reason=reason, action=action)
            mission.last_error = (name, code, reason)
            failure = failure or code
        if app.once:
            return failure


if __name__ == "__main__":
    try:
        try:
            sys.exit(main())
        except BrokenPipeError:
            raise
        except Refused as error:
            event("refused", **error.fields)
            sys.exit(2)
        except (ValueError, OSError, RuntimeError, TypeError, KeyError, AttributeError, OverflowError):
            # Configuration, child diagnostics and parser errors can include private source or paths.
            event("refused")
            sys.exit(2)
    except KeyboardInterrupt:
        sys.exit(130)
    except BrokenPipeError:
        # Nobody reads our events. Drop the unsent one so the exit flush cannot fail again.
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
        sys.exit(141)
