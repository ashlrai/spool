#!/usr/bin/env python3
"""Submit stable snapshots of explicitly selected missions to the local Spool queue."""

import argparse
import contextlib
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
# HFS+ skips these characters in names, so a name holding one can still open .git or .spool.
IGNORABLE = dict.fromkeys(
    [*range(0x200C, 0x2010), *range(0x202A, 0x202F), *range(0x206A, 0x2070), 0xFEFF]
)


def require(ok):
    if not ok:
        raise ValueError()


REFUSALS = {
    "invalid_options": "run watch --help, correct the options, then restart watch",
    "duplicate_mission": "remove duplicate --mission options, then restart watch",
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


@contextlib.contextmanager
def refusing(kind, *changed):
    """Refuse file errors by name. The changed errors mean a trusted input moved under us."""
    try:
        yield
    except Refused:
        raise
    except PermissionError:
        raise Refused("unreadable", kind) from None
    except (FileNotFoundError, NotADirectoryError):
        raise Refused("missing", kind) from None
    except changed:
        raise Refused("trusted_input_changed", kind) from None


def locate(path, kind):
    try:
        return path.resolve(strict=True)
    except PermissionError:
        raise Refused("unreadable", kind) from None
    except (OSError, RuntimeError):
        raise Refused("missing", kind) from None


def contained(parent, name, kind, cache):
    if ":" in name:
        raise Refused("invalid", "mission")
    candidate = parent / name
    key = (parent, candidate)
    cached = cache.get(key)
    if cached is not None:
        resolved, device, inode, ctime = cached
        try:
            info = candidate.stat()
        except OSError:
            pass
        else:
            identity = (info.st_dev, info.st_ino, info.st_ctime_ns)
            if identity == (device, inode, ctime):
                return candidate, resolved
    resolution_error = None
    try:
        resolved = candidate.resolve(strict=True)
    except (OSError, RuntimeError) as error:
        try:
            resolved = candidate.resolve()
        except PermissionError:
            raise Refused("unreadable", kind) from None
        except (OSError, RuntimeError):
            raise Refused("missing", kind) from None
        if resolved.is_relative_to(parent):
            resolution_error = "unreadable" if isinstance(error, PermissionError) else "missing"
    if not resolved.is_relative_to(parent):
        raise Refused("invalid", "mission",
                      action="keep root and verify_files inside the mission directory, then restart watch")
    if cached is None or cached[0] != resolved:
        # FAT mounts also open these by short name or with trailing dots, and resolve() keeps that spelling.
        for folder, short in ((".git", "git~1"), (".spool", "spool~1")):
            if any(part.translate(IGNORABLE).rstrip(". ").casefold() == folder or re.fullmatch(short[:-1] + r"[0-9]+", part.translate(IGNORABLE).rstrip(". ").casefold()) for path in (candidate, resolved) for part in path.parts):
                raise Refused("invalid", "mission",
                              action=f"use a mission and its inputs outside {folder}, then restart watch")
    if resolution_error is None:
        try:
            info = resolved.stat()
        except (OSError, RuntimeError):
            pass
        else:
            cache[key] = (resolved, info.st_dev, info.st_ino, info.st_ctime_ns)
    if resolution_error is not None:
        raise Refused(resolution_error, kind) from None
    return candidate, resolved


def event(name, **fields):
    print(json.dumps(dict(version=1, event=name, **fields), separators=(",", ":")), flush=True)


def decode(raw):
    def unique(pairs):
        data = dict(pairs)
        require(len(data) == len(pairs))
        return data

    try:
        data = json.loads(raw.decode(), object_pairs_hook=unique)
    except RecursionError:
        raise ValueError() from None
    require(type(data["version"]) is int and data["version"] == 1)
    return data


def stamp(path):
    info = path.lstat()
    if stat.S_ISDIR(info.st_mode):
        raise IsADirectoryError()
    require(stat.S_ISREG(info.st_mode))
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
    except PermissionError:
        raise Refused("unreadable", "source_root",
                      action="restore source directory search permissions, then restart watch") from None
    except OSError:
        return None
    return (info.st_dev, info.st_ino) if stat.S_ISDIR(info.st_mode) else None


def real_dir(folder):
    """True for a folder that leads nowhere else. lstat calls a Windows junction a folder."""
    info = folder.lstat()
    # IO_REPARSE_TAG_MOUNT_POINT. The stat module only names it on Windows.
    return stat.S_ISDIR(info.st_mode) and getattr(info, "st_reparse_tag", 0) != 0xA0000003


def open_flags():
    return (
        os.O_RDONLY
        | getattr(os, "O_BINARY", 0)
        | getattr(os, "O_NOFOLLOW", 0)
        | getattr(os, "O_NONBLOCK", 0)
    )


def open_file(path):
    while True:
        try:
            return os.open(path, open_flags())
        except OSError as error:
            # A full file table or low memory passes. It says nothing about the file.
            if error.errno not in (errno.EMFILE, errno.ENFILE, errno.ENOMEM):
                raise
            time.sleep(1)


# Yields a stream over fd once it is known to be the file that carried the stamp before.
@contextlib.contextmanager
def reading(fd, before):
    try:
        stream = os.fdopen(fd, "rb")
    except BaseException:
        os.close(fd)
        raise
    with stream:
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and (info.st_dev, info.st_ino) == before[:2])
        require(info.st_nlink == before[5])
        yield stream


def fingerprint(path, collect=None, before=None):
    digest = hashlib.sha256()
    if before is None:
        before = stamp(path)
    # A rename between lstat and open must not redirect us to a link or block on a FIFO.
    fd = open_file(path)
    with reading(fd, before) as stream:
        total = 0
        while total < before[2]:
            block = stream.read(min(131072, before[2] - total))
            require(0 < len(block) <= before[2] - total)
            total += len(block)
            digest.update(block)
            if collect is not None and len(collect) <= MAX:
                collect.extend(block[: MAX + 1 - len(collect)])
    require(before == stamp(path))
    return before, digest.digest()


def admit(kind, mark):
    """Refuse oversized missions and pools or verify files that have other links."""
    if kind == "mission" and mark[2] > MAX:
        raise Refused("invalid", "mission",
                      action=f"reduce the mission JSON to {MAX} bytes or fewer, then restart watch")
    if kind == "pool" and mark[5] != 1:
        raise Refused("invalid", "pool",
                      action="use a pool file with a single link, then restart watch")
    if kind == "verify_file" and mark[5] != 1:
        raise Refused("invalid", "mission",
                      action="use a verify file with a single link, then restart watch")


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
        self.verify_files = set()

    def pin(self, path, kind="input", expected=None):
        if kind in ("spool", "pool"):
            self.roles[kind] = path
        if kind == "verify_file":
            self.verify_files.add(path)
        if path in self.files:
            if expected is not None and self.files[path][0] != expected:
                raise Refused("trusted_input_changed", kind)
            if kind == "verify_file" and self.files[path][3] != kind:
                with refusing(kind):
                    admit(kind, stamp(self.files[path][0]))
            return self.files[path][0]
        target = locate(path, kind)
        if expected is not None and target != expected:
            raise Refused("trusted_input_changed", kind)
        try:
            before = stamp(target)
        except PermissionError:
            raise Refused("unreadable", kind) from None
        except (OSError, ValueError):
            raise Refused("missing", kind) from None
        contents = bytearray() if kind == "mission" else None
        with refusing(kind, OSError, ValueError):
            admit(kind, before)
            self.files[path] = (target, *fingerprint(target, contents, before), kind)
        if contents is not None:
            self.contents[path] = bytes(contents)
        return target

    def check(self, keys=None, root_keys=None):
        roots = self.roots.items() if root_keys is None else [
            (key, self.roots[key]) for key in root_keys
        ]
        for path, (root, inode) in roots:
            if directory(root, follow=False) != inode or (
                path != root and directory(path) != inode
            ):
                raise Refused("trusted_input_changed", "source_root")
        files = self.files.items() if keys is None else [
            (key, self.files[key]) for key in keys
        ]
        for path, (target, before, digest, kind) in files:
            try:
                changed = not unchanged(target, before)
                if not changed and path != target:
                    info = os.stat(path)
                    changed = (info.st_dev, info.st_ino) != before[:2]
                if changed:
                    require(path.resolve(strict=True) == target)
                    for retries in (2, 1, 0):
                        now = stamp(target)
                        require(now[5] == 1 or (path not in self.verify_files and kind != "pool"))
                        try:
                            now, current = fingerprint(target, None, now)
                            break
                        except ValueError:
                            # A touch or save during the read proves nothing. Read it again.
                            require(retries and not unchanged(target, now))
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


class Mission:
    def __init__(self, path, pins, seen):
        self.path = pins.pin(path, "mission")
        before = pins.files[path][1]
        raw = pins.contents.pop(path, None)
        with refusing("mission", OSError, ValueError, RuntimeError):
            admit("mission", before)
            if raw is None:
                with reading(open_file(self.path), before) as stream:
                    raw = stream.read(MAX + 1)
            require(stamp(self.path) == before)
        try:
            require(len(raw) <= MAX)
            spec = decode(raw)
            files, checks = spec["files"], spec.get("verify_files", [])
            require(isinstance(files, list) and isinstance(checks, list) and 1 <= len(files))
            if len(files) > 512:
                raise Refused("invalid", "mission",
                              action="reduce files to 512 entries or fewer, then restart watch")
            paths = [spec["root"], *files, *checks]
            for p in dict.fromkeys(paths):
                require(isinstance(p, str) and "\x00" not in p)
                os.fsencode(p)
        except Refused:
            raise
        except (ValueError, KeyError, TypeError):
            raise Refused("invalid", "mission") from None
        root, self.root = contained(self.path.parent, spec["root"], "source_root", pins.contained)
        self.pin_keys = {path, *pins.roles.values()}
        self.root_keys = {root}
        if (inode := directory(self.root)) is None:
            raise Refused("missing", "source_root")
        if pins.roots.setdefault(root, (self.root, inode)) != (self.root, inode):
            raise Refused("trusted_input_changed", "source_root")
        for check in dict.fromkeys(checks):
            # Pin the named path; contained() already checked its resolved target.
            check_path, target = contained(self.path.parent, check, "verify_file", pins.contained)
            pins.pin(check_path, "verify_file", target)
            self.pin_keys.add(check_path)
        paths = {name: self.root / name for name in dict.fromkeys(files)}
        self.sources = [paths[name] for name in files]
        self.dirs = []
        seen_dirs = {self.root}
        for name in dict.fromkeys(files):
            windows = PureWindowsPath(name)
            # Windows opens .git as ".git." or by its short name "GIT~1".
            if "\\" in name or ":" in name or windows.is_absolute() or windows.drive or not all(
                p.translate(IGNORABLE).rstrip(". ").casefold() not in ("", ".git", "git~1", ".spool", "spool~1") and not re.fullmatch(r"(?:git|spool)~[0-9]+", p.translate(IGNORABLE).rstrip(". ").casefold()) for p in name.split("/")
            ):
                raise Refused("invalid", "mission")
            path = paths[name]
            chain = []
            for parent in path.parents:
                if parent in seen_dirs:
                    break
                chain.append(parent)
                seen_dirs.add(parent)
            self.dirs.extend(reversed(chain))
        self.definition = self.last_error = self.settled = self.pending = self.hold = None
        self.missing = None
        self.unstable_reason = "input_unstable"
        # One digest per accepted snapshot. Returning to old content needs no queue calls.
        self.sent = set()
        self.cache = pins.cache
        self.previous = self.sample(seen)

    def check_dirs(self, seen):
        for folder in self.dirs:
            key = ("dir", folder)
            if key not in seen:
                try:
                    if not real_dir(folder):
                        raise NotADirectoryError()
                except (OSError, ValueError, RuntimeError) as error:
                    seen[key] = error
                    raise
                seen[key] = True
            if seen[key] is not True:
                raise seen[key]

    def sample(self, seen):
        """Only source files can be transiently absent during an editor save."""
        self.unstable_reason = "input_unstable"
        updates = {}
        try:
            if self.missing is not None:
                if ("missing", self.missing) in seen:
                    self.unstable_reason = "input_missing"
                    return None
                if self.missing not in seen and ("rejected", self.missing) not in seen:
                    try:
                        seen["rejected", self.missing] = stamp(self.missing)
                    except (PermissionError, IsADirectoryError):
                        raise
                    except (OSError, RuntimeError):
                        seen["missing", self.missing] = True
                        self.unstable_reason = "input_missing"
                        return None
                self.missing = None
            self.check_dirs(seen)
            marks = []
            remaining = MAX
            entries = {}
            for path in self.sources:
                try:
                    entry = entries.get(path) or seen.get(path) or updates.get(path)
                    if entry is None:
                        if ("unreadable", path) in seen:
                            raise PermissionError()
                        if ("missing", path) in seen:
                            raise FileNotFoundError()
                        if ("changing", path) in seen:
                            raise ValueError()
                        mark = seen["rejected", path] if ("rejected", path) in seen else stamp(path)
                        if mark[2] > remaining:
                            seen["rejected", path] = mark
                            self.unstable_reason = "input_too_large"
                            raise ValueError()
                        if mark[5] != 1:
                            seen["rejected", path] = mark
                            self.unstable_reason = "input_hardlinked"
                            raise ValueError()
                        if (entry := self.cache.get(path)) is None or entry[0] != mark:
                            try:
                                entry = fingerprint(path, None, mark)
                            except ValueError:
                                seen["changing", path] = True
                                raise
                            updates[path] = entry
                        else:
                            seen[path] = entry
                    remaining -= entry[0][2]
                    if remaining < 0:
                        self.unstable_reason = "input_too_large"
                        raise ValueError()
                    if entry[0][5] != 1:
                        self.unstable_reason = "input_hardlinked"
                        raise ValueError()
                    marks.append(entry)
                    entries[path] = entry
                except PermissionError:
                    seen["unreadable", path] = True
                    raise
                except (FileNotFoundError, NotADirectoryError):
                    seen["missing", path] = True
                    self.missing = path
                    self.unstable_reason = "input_missing"
                    raise
        except IsADirectoryError:
            marks, self.unstable_reason = None, "input_directory"
        except PermissionError:
            marks, self.unstable_reason = None, "input_unreadable"
        except MemoryError:
            marks, self.unstable_reason = None, "resource_limit"
        except (FileNotFoundError, NotADirectoryError):
            # A missing or non-directory parent fails before any file is looked at.
            marks, self.unstable_reason = None, "input_missing"
        except (OSError, ValueError, RuntimeError):
            marks = None
        # Keep what was read even if a later file failed, or every tick reads it again.
        try:
            if updates:
                for folder in (self.root, *self.dirs):
                    require(real_dir(folder))
                self.cache.update(updates)
                seen.update(updates)
        except (OSError, ValueError, RuntimeError):
            return None
        return marks

    def poll(self, app, pins, index, seen):
        current = self.sample(seen)
        previous, self.previous = self.previous, current
        unstable = (
            current is None or previous is None
            or (current != previous
                and [digest for _, digest in current] != [digest for _, digest in previous])
        )
        if current is None or (app.once and unstable):
            return "unstable", 1, self.unstable_reason
        if unstable or current == self.settled:
            return None, 0, None
        if self.pending and self.pending[3] == current:
            contents = self.pending[0]
            cached = True
        else:
            if self.hold and self.hold[4] == current:
                contents = self.hold[0]
            else:
                contents = hashlib.sha256(b"".join(digest for _, digest in current)).digest()
            if contents in self.sent:
                self.settled = current
                return None, 0, None
            cached = bool(self.pending and self.pending[0] == contents)

        # A call Spool keeps failing for the same content waits 1, 2, 4 ... 64 ticks.
        if self.hold and self.hold[0] == contents and self.hold[1]:
            self.hold[1] -= 1
            self.hold[4] = current
            return self.hold[3]

        def fail(*failure):
            if failure[2] in ("spool_exit", "spool_timeout"):
                again = self.hold and self.hold[0] == contents
                delay = min(2 * self.hold[2], 64) if again else 1
                self.hold = [contents, delay - 1, delay, failure, self.previous]
            return failure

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
            except (OSError, MemoryError) as error:
                # Retry temporary failures to launch Spool on the next tick. Refuse all others.
                transient = (
                    errno.ENOMEM, errno.EMFILE, errno.ENFILE, errno.EINTR, errno.EBUSY,
                    getattr(errno, "ETXTBSY", errno.EAGAIN),
                )
                if not isinstance(error, (BlockingIOError, MemoryError)) and error.errno not in transient:
                    raise Refused("not_executable", "spool") from None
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

        data, code, reason = (self.pending[1], 0, None) if cached else queue("inspect")
        if code:
            return fail("inspect_failed", code, reason)
        source, pool, definition = [data[k] for k in FIELDS]
        if pins.pool_hash not in (None, pool):
            raise Refused("trusted_input_changed", "pool")
        if self.definition not in (None, definition):
            raise Refused("trusted_input_changed", "mission")
        pins.pool_hash, self.definition = pool, definition
        # Rust hashed content, so a touch during inspection is not a change.
        after = current if cached else self.sample({})
        if after is None:
            self.previous = None
            return "unstable", 1, self.unstable_reason
        self.previous = after
        if [digest for _, digest in after] != [digest for _, digest in current]:
            return "unstable", 1, "input_unstable"
        if cached:
            job = self.pending[2]
        else:
            identity = json.dumps([str(self.path), source, pool, definition]).encode()
            job = "watch-" + hashlib.sha256(identity).hexdigest()
        self.pending = (contents, data, job, after)
        # Rust owns the content hashes and checks all three again at publication.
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
            return fail("add_failed", code, reason)
        try:
            require(receipt["id"] == job and all(receipt[k] == data[k] for k in FIELDS))
            require(receipt["accepted"] is True and type(receipt["duplicate"]) is bool)
        except (ValueError, KeyError, TypeError):
            raise Refused("invalid_reply", "spool") from None
        self.pending = None
        self.sent.add(contents)
        # Spool works again. Older content must not wait out a delay from before.
        self.hold = None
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
    app.env = {
        "PATH": os.pathsep.join(
            entry
            for entry in os.defpath.split(os.pathsep)
            if os.path.isabs(entry)
        )
    }
    if not 0.01 <= app.interval <= 3600:
        cli.error("interval")
    pins = Pins()
    app.spool, app.pool = pins.pin(app.spool, "spool"), pins.pin(app.pool, "pool")
    if not os.access(app.spool, os.X_OK):
        raise Refused("not_executable", "spool")
    seen = {}
    missions = [Mission(path, pins, seen) for path in app.mission]
    if len({pins.files[path][1][:2] for path in app.mission}) != len(missions):
        raise Refused("duplicate_mission")
    pins.contents.clear()
    turns = list(enumerate(missions, 1))
    while True:
        time.sleep(app.interval)
        pins.check()
        failure = 0
        seen = {}
        for place, (index, mission) in enumerate(turns, 1):
            name, code, reason = mission.poll(app, pins, index, seen)
            if code and mission.last_error != (name, code, reason):
                action = "run watch again" if app.once else "watch retries on the next tick"
                if reason == "resource_limit" and app.once:
                    action = "free process, memory or file descriptor capacity, then run watch again"
                prefix = {
                    "input_missing": "restore missing source files",
                    "input_directory": "replace source directories with regular files",
                    "input_hardlinked": "remove extra hard links to source files",
                    "input_unreadable": "make source files readable",
                    "input_too_large": f"reduce total listed source size to {MAX} bytes or fewer",
                    "input_unstable": "check source files",
                    "spool_timeout": "check that spool responds",
                }.get(reason)
                if prefix:
                    action = prefix + (", then " if app.once else "; ") + action
                event(
                    name,
                    mission=index,
                    code=code,
                    reason=reason,
                    action=action,
                )
            mission.last_error = (name, code, reason)
            failure = failure or code
            # A full hold means the call timed out just now. The others would wait as long,
            # so end this tick and let the next one start after this mission.
            if (
                reason == "spool_timeout"
                and not app.once
                and mission.hold[1] == mission.hold[2] - 1
            ):
                turns = turns[place:] + turns[:place]
                break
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
        except (ValueError, OSError, RuntimeError, TypeError, KeyError, AttributeError, OverflowError, MemoryError):
            # Configuration, child diagnostics and parser errors can include private source or paths.
            event("refused")
            sys.exit(2)
    except KeyboardInterrupt:
        sys.exit(130)
    except OSError as error:
        # Our events reach nobody. Drop the unsent ones so the exit flush cannot fail again.
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
        if isinstance(error, BrokenPipeError):
            sys.exit(141)
        # A full disk, for example. The traceback would include private paths.
        print(f"watch: cannot write events: {os.strerror(error.errno)}", file=sys.stderr)
        sys.exit(74)
