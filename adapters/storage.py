"""Measure what can be made again on this computer, and take it away when asked.

Runs on its own as `python3 -I -S -`, here and on peers. The engine can put WORK,
TEMP, CACHES and OLLAMA in front of it. It removes what is Spool's own and folders tagged
as a cache below a folder the operator listed, and only with --leftovers what
others left in the temp folder. It follows no link. It leaves alone what a program
has open, what somebody holds a lock on and what changed since it was measured.
It also lists the local models of this computer, and never removes one.
"""

import argparse
import bisect
from concurrent.futures import ThreadPoolExecutor
import contextlib
import glob
import hashlib
import http.client
import io
from itertools import chain
import json
import os
import re
import secrets
import shutil
import stat
import subprocess
import sys
import time
from urllib.parse import quote

MAC, WINDOWS = sys.platform == "darwin", os.name == "nt"
if WINDOWS:
    import msvcrt
else:
    import fcntl

GIVEN = {name: globals().get(name) for name in ("WORK", "TEMP", "CACHES", "OLLAMA")}
# Where the system keeps what may be thrown away. TMPDIR can lead anywhere.
# The number is _CS_DARWIN_USER_TEMP_DIR, the temp folder of one user of a Mac.
# In a sandbox nobody tells it.
TEMPS = ["/tmp"] if MAC else ["/tmp", "/var/tmp"]
if MAC:
    with contextlib.suppress(OSError):
        TEMPS.insert(0, os.confstr(65537))
# The home of Ollama where Linux runs it as a service.
SERVICE = "/usr/share/ollama"
USER = getattr(os, "getuid", int)()
MB, HOUR = 1 << 20, 3600
PEER_BUILD_AGE = 14 * 24 * HOUR
BATCH = 32  # Folders that are moved aside before one look at what is open.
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

    def __init__(self, kind, path, fits=None, quiet=0, dead=False, stays=False, build=False, laid=None):
        self.kind, self.path, self.quiet, self.dead, self.stays = kind, path, quiet, dead, stays
        self.fits = fits or (lambda path: True)  # Is it still what it was taken for?
        self.build, self.within, self.laid = build, False, laid  # A build has its lock and its list beside it.


def full(home, path):
    return home + path[1:] if path == "~" or path.startswith("~/") else path


def absolute(path):
    return path if isinstance(path, str) and "\0" not in path and os.path.isabs(path) else None


def within(path, paths):
    while path not in paths and (parent := os.path.dirname(path)) != path:
        path = parent
    return path in paths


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
            found = []
            for i in items:
                with contextlib.suppress(OSError):
                    if i.is_dir(follow_symlinks=False) and ours(i.stat(follow_symlinks=False)):
                        found.append(i)
            return found
    except OSError:
        return []


def empty(path):
    with contextlib.suppress(OSError):
        with os.scandir(path) as items:
            return next(items, None) is None
    return False


def real(path, own=False):
    """A real file open for reading. No link leads there."""
    if os.path.realpath(path) != os.path.abspath(path):
        raise FileNotFoundError(path)
    info = os.lstat(path)
    if not stat.S_ISREG(info.st_mode) or (own and (not ours(info) or info.st_nlink != 1)):
        raise FileNotFoundError(path)
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0) | getattr(os, "O_NONBLOCK", 0)
    file = os.fdopen(os.open(path, flags), "rb")
    if key(os.fstat(file.fileno())) != key(info):
        file.close()
        raise FileNotFoundError(path)
    return file


def start(path, size):
    """How a file begins, if it is a real file of this user."""
    try:
        with real(path, True) as file:
            return file.read(size)
    except OSError:
        return b""


def noted(path):
    return start(os.path.join(path, "lock"), len(NOTE)) == NOTE


def signed(path):
    return start(os.path.join(path, TAG), len(SIGNATURE)) == SIGNATURE


def tagged(path):
    # Some tools tag a virtual environment as well.
    return not os.path.lexists(os.path.join(path, "pyvenv.cfg")) and signed(path)


def gone(path, name):
    """Whether the repository of a check cache was deleted. An empty folder in
    its place may be where a disk belongs that is not connected."""
    try:
        repository = start(os.path.join(path, "repository"), 4096).decode()
        if not os.path.isabs(repository) or hashlib.sha256(json.dumps(repository, ensure_ascii=False).encode()).hexdigest()[:16] != name:
            return False
        try:
            os.lstat(repository)
            return False
        except (FileNotFoundError, NotADirectoryError):
            above = os.path.dirname(repository)
        while not os.path.lexists(above) and os.path.dirname(above) != above:
            above = os.path.dirname(above)
        parent = os.path.dirname(above)
        # Linux mounts the disks of each user in a folder of that user.
        top = parent in (above, "/media", "/run/media") or above in ("/Volumes", "/mnt", "/media", "/run", "/run/media")
        try:
            with os.scandir(above) as items:
                return not top and next(items, None) is not None
        except NotADirectoryError:
            return not top
    except (OSError, ValueError):
        return False


def laid(build):
    """When a check last took this build, and whether its list is there.
    Without a list, it was interrupted."""
    for beside in (".json", ".lock"):
        with contextlib.suppress(OSError):
            return os.lstat(build + beside).st_mtime, beside == ".json"
    return 0, False


def opened():
    """What this user's other programs have open. None when that cannot be told."""
    if WINDOWS:
        return set()  # It refuses to move a folder that is in use.
    try:
        own, here, others, seen = str(os.getpid()), key(os.stat(".")), set(), False
        # Many programs have the same files open, so each is kept once.
        for pid, item in open_on_mac() if MAC else open_on_linux():
            if pid != own:
                others.add(item)
            elif item == here:
                seen = True
    except (OSError, subprocess.SubprocessError, ValueError):
        return None
    # A list that lacks this program itself cannot be trusted.
    return others if seen else None


def open_on_mac():
    argv = ["/usr/sbin/lsof", "-n", "-P", "-w", "-F", "Di", "-u", str(USER)]
    result = subprocess.run(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            timeout=60)
    result.check_returncode()
    pid = disk = None
    for line in io.BytesIO(result.stdout):
        line = line.rstrip(b"\r\n")
        if line.startswith(b"p"):
            pid, disk = line[1:].decode("ascii", "replace"), None
        elif line.startswith(b"D"):
            disk = int(line[1:], 16)
        elif line.startswith(b"i"):
            if not line[1:].isdigit() or pid is None or disk is None:
                raise ValueError("lsof omitted a process or disk")
            yield pid, (disk, int(line[1:]))


def open_on_linux():
    own = str(os.getpid())
    for pid in filter(str.isdigit, os.listdir("/proc")):
        with contextlib.ExitStack() as stack:
            names = [f"/proc/{pid}/cwd"]
            # This program's working directory is enough to check the list.
            if pid != own:
                try:
                    files = stack.enter_context(os.scandir(f"/proc/{pid}/fd"))
                    names = chain(names, [f"/proc/{pid}/exe"], (file.path for file in files))
                except OSError:
                    pass  # Its working directory may still be readable.
            with contextlib.suppress(OSError):
                for name in names:
                    try:
                        yield pid, key(os.stat(name))
                    except OSError:
                        pass


def hold(path, base=None):
    """Take a lock that nobody has. An error when somebody does."""
    if base is not None and path.startswith(base + os.sep):
        folder = os.path.dirname(path)
        while True:
            info = os.lstat(folder)
            if not stat.S_ISDIR(info.st_mode) or not ours(info):
                raise OSError(path)
            if folder == base:
                break
            folder = os.path.dirname(folder)
    info = os.lstat(path)
    if not stat.S_ISREG(info.st_mode) or not ours(info):
        raise OSError(path)
    handle = os.open(path, os.O_RDWR | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0))
    try:
        before, info = info, os.fstat(handle)
        if key(info) != key(before) or not stat.S_ISREG(info.st_mode) or not ours(info) or info.st_nlink != 1:
            raise OSError(path)  # Another job may use the same file under another name.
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
    if not stat.S_ISDIR(os.lstat(top).st_mode):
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
                    file = os.path.join(path, name)
                    if not os.path.islink(file) and os.lstat(file).st_nlink == 1:
                        os.chmod(file, 0o600)
            patiently(shutil.rmtree, item.path)
    os.rmdir(top)


def weigh(path):
    """Bytes in a folder. What a link in it leads to counts where it lies."""
    size = 0
    for top, _, names in os.walk(path):
        for name in names:
            try:
                info = os.lstat(os.path.join(top, name))
                size += info.st_size if WINDOWS else info.st_blocks * 512
            except OSError:
                pass  # It went since it was listed.
    return size


def told(path):
    """A file of settings. Empty when there is none."""
    try:
        with real(path) as file:
            data = json.load(file)
    except (OSError, ValueError, RecursionError):
        return {}
    return data if isinstance(data, dict) else {}


def ask(port, what):
    """What an Ollama on this computer tells of its models. Nothing when none answers."""
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        conn.request("GET", "/api/" + what)
        # Another user can take the port while Ollama is down, and send without end.
        answer = conn.getresponse().read(16 * MB + 1)
        if len(answer) > 16 * MB:
            return []
        models = json.loads(answer)["models"]
        if not isinstance(models, list):
            return []
        return [model for model in models if isinstance(model, dict) and isinstance(model.get("name"), str)
                and type(model.get("size")) is int and model["size"] >= 0]
    except (OSError, ValueError, KeyError, TypeError, RecursionError, http.client.HTTPException):
        return []
    finally:
        conn.close()


class Models:
    """The local models on this disk, whatever program keeps them. `ids` are the names
    under which a server has one."""

    def __init__(self, home):
        self.home, self.found, self.refused, self.small = home, {}, {}, {}
        # oMLX comes last, because it links to what the others keep.
        for keeper, folder in ((self.ollama, ".ollama"), (self.lm_studio, ".lmstudio"),
                               (self.hugging_face, ".cache/huggingface"), (self.omlx, ".omlx")):
            try:
                keeper(os.path.join(home, *folder.split("/")))
            except Exception:  # Each can change how it keeps them. That must not hide the rest.
                self.refused["~/" + folder] = "keeps its models in a way that Spool does not know"

    def add(self, path, name, keeper, size, server=None, **more):
        """One row, unless it is as small as the note of a model that runs elsewhere."""
        row = dict(name=name, keeper=keeper, bytes=size, memory_bytes=None, ids=[(server, name)], used_at=None,
                   folder=None, prompts=False)
        row.update(more)
        if size >= 10 * MB:
            self.found[path] = row
        else:
            self.small[id(row)] = path, row
        return row

    def ollama(self, base):
        given, usual = GIVEN["OLLAMA"] or [], os.path.realpath(os.path.join(base, "models"))
        stores = [usual, SERVICE + "/.ollama/models", *(folder for _, folder in given), os.environ.get("OLLAMA_MODELS")]
        if MAC and not stores[-1]:  # The app finds it only here.
            asked = ["/bin/launchctl", "getenv", "OLLAMA_MODELS"]
            with contextlib.suppress(OSError, subprocess.SubprocessError):
                stores.append(subprocess.run(asked, capture_output=True, text=True, timeout=10).stdout.strip())
        named = {}
        for store in sorted({os.path.realpath(full(self.home, at)) for at in stores if at and absolute(full(self.home, at))}):
            under = store == self.home or store.startswith(self.home + os.sep)
            folder, owner = None if store == usual else ("~" + store[len(self.home):] if under else store), {}
            aliases = set()
            for tree, host in (("manifests", "registry.ollama.ai/"), ("manifests-v2", "ollama.com/")):
                top = os.path.join(store, tree)
                for path in sorted(glob.glob(os.path.join(glob.escape(top), "*", "*", "*", "*"))):
                    name = os.path.relpath(path, top).replace(os.sep, "/")
                    for part in (host, "library/"):
                        name = name.removeprefix(part)
                    name = ":".join(name.rsplit("/", 1))
                    try:
                        layers = {layer["digest"]: layer["size"] for layer in told(path)["layers"]}
                        if any(type(size) is not int or size < 0 for size in layers.values()):
                            raise ValueError("invalid layer size")
                        missing = [digest for digest in layers if digest not in owner]
                        more = sum(layers[digest] for digest in missing)
                        row = owner.get(max(layers, key=layers.get))
                    except (OSError, KeyError, TypeError, ValueError):
                        self.refused[folder or "~/.ollama"] = "keeps its models in a way that Spool does not know"
                        continue
                    if not row:
                        row = self.add(path, name, "Ollama", more, "Ollama", folder=folder)
                    else:
                        if (id(row), name) not in aliases:  # Another name for the same weights.
                            row["ids"].append(("Ollama", name))
                        row["bytes"] += more
                        if row["bytes"] >= 10 * MB and id(row) in self.small:
                            self.found[self.small.pop(id(row))[0]] = row
                    aliases.add((id(row), name))
                    owner.update((digest, row) for digest in missing)
                    named[name] = row
        here = [11434] if os.path.isdir(base) or os.path.isdir(SERVICE) else []
        for port in sorted({*here, *(port for port, _ in given)}):
            for model in ask(port, "tags"):  # Its models may lie in a folder that nobody named.
                if model["name"] not in named:
                    named[model["name"]] = self.add(
                        (port, model["name"]), model["name"], "Ollama", model["size"], "Ollama")
            if not named:
                continue
            for model in ask(port, "ps"):
                if model["name"] in named:
                    named[model["name"]].update(memory_bytes=model["size"], used_at=int(time.time()))

    def lm_studio(self, base):
        root = absolute(told(os.path.join(base, "settings.json")).get("downloadsFolder")) or os.path.join(base, "models")
        for maker in folders(os.path.realpath(root)):
            for model in folders(maker.path):
                self.add(model.path, model.name, "LM Studio", weigh(model.path), "LM Studio")

    def hugging_face(self, base):
        cache = absolute(os.environ.get("XDG_CACHE_HOME"))
        base = absolute(os.environ.get("HF_HOME")) or (os.path.join(cache, "huggingface") if cache else base)
        for item in folders(os.path.realpath(absolute(os.environ.get("HF_HUB_CACHE")) or os.path.join(base, "hub"))):
            if item.name.startswith("models--"):
                self.add(item.path, item.name[8:].replace("--", "/"), "Hugging Face", weigh(item.path))

    def omlx(self, base):
        settings, last, usage = told(os.path.join(base, "settings.json")), {}, os.path.join(base, "usage.sqlite3")
        if os.path.exists(usage) and os.path.realpath(usage) == os.path.abspath(usage):
            with contextlib.suppress(ImportError):
                import sqlite3  # Not every Python has it.
                # Half written, locked or not to be opened. The models are still listed, only not when each was last used.
                with contextlib.suppress(sqlite3.Error):
                    with contextlib.closing(sqlite3.connect(f"file:{quote(usage)}?mode=ro", uri=True, timeout=5)) as db:
                        last = {name: stamp for name, stamp in db.execute(
                            "select model_id, max(timestamp_hour) from model_usage_hourly group by 1")
                            if type(stamp) is int and stamp >= 0}
        prefixes, ancestors = {}, set()

        def know(path, row):
            # The number tells which came first, for a path inside several.
            prefixes.setdefault(path, (len(prefixes), row))
            while path and path not in ancestors:
                ancestors.add(path)
                path = path[:path.rfind(os.sep, 0, -1) + 1]

        for other, row in self.found.items():
            know(str(other) + os.sep, row)
        roots = settings.get("model", {})
        roots = roots.get("model_dirs") if isinstance(roots, dict) else []
        if not isinstance(roots, list):
            roots = []
        roots = [root for root in roots if absolute(root)]
        for root in dict.fromkeys(roots or [os.path.join(base, "models")]):
            try:
                names = sorted(os.listdir(root)) if os.path.isdir(root) else []
            except (FileNotFoundError, NotADirectoryError):
                continue  # The folder went away after it was checked.
            except OSError as error:
                self.refused[root] = f"cannot be read ({error.strerror}), check that this model folder is yours and can be read"
                continue
            for name in names:
                path = os.path.realpath(os.path.join(root, name)).rstrip(os.sep) + os.sep
                row = min((prefixes[path[:end + 1]] for end, char in enumerate(path)
                           if char == os.sep and path[:end + 1] in prefixes), default=(0, None))[1]
                if row:  # A link to what another keeps.
                    row["ids"].append(("oMLX", name))
                elif path not in ancestors and not (self.home + os.sep).startswith(path) and os.path.isdir(path):
                    row = self.add(path[:-1], name, "oMLX", weigh(path), "oMLX")
                    if self.found.get(path[:-1]) is row:
                        know(path, row)
                if row:
                    row["used_at"] = max(row["used_at"] or 0, last.get(name) or 0) or None
        cache = settings.get("cache", {})
        kept = absolute(cache.get("ssd_cache_dir") if isinstance(cache, dict) else None) or os.path.join(base, "kvcache")
        kept = os.path.realpath(kept)  # The sweep knows it only by its real path.
        if (self.home + os.sep).startswith(kept.rstrip(os.sep) + os.sep):
            # As a model it would keep every cache in there from being cleaned.
            self.refused[kept] = "holds a whole home folder, set a smaller folder as the cache of oMLX instead"
            return
        self.add(kept, "Earlier prompts", "oMLX", weigh(kept), prompts=True, ids=[])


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
        base = absolute(os.environ.get("XDG_CACHE_HOME")) or WINDOWS and absolute(os.environ.get("LOCALAPPDATA"))
        if not base and os.environ.get("HOME"):
            base = os.path.join(self.home, "Library/Caches" if MAC else ".cache")
        self.base = base and os.path.join(os.path.realpath(base), "spool", "checks")
        self.peer_base = os.path.join(self.home, "spool-home", "checks")

    def begin(self):
        """A part of the work that has its own time."""
        self.end = time.monotonic() + self.seconds

    def refuse(self, path, why):
        """Say why a path was not dealt with in full. The sweep is then not complete."""
        self.complete = False
        self.refused[path] = why

    def measure(self, row, path, busy, moved=False, since=None):
        """What it holds and when it was last used. An error unless all of it
        can be read, belongs to this user and lies on one disk."""
        top = os.lstat(path)
        if stat.S_ISLNK(top.st_mode):
            # What was listed here is gone. To empty a link is to empty what it leads to.
            raise FileNotFoundError(path)
        if not ours(top) or row.kind == "checks" and not stat.S_ISDIR(top.st_mode):
            raise PermissionError(path)
        # A lock is kept as what follows the folder's own path, which changes when it moves.
        row.key, row.locks = key(top), [".lock"] * row.build
        row.bytes = top.st_size if WINDOWS else top.st_blocks * 512
        # Moving it changes this time of its own entry, and of no other.
        row.used = top.st_mtime if moved else max(top.st_mtime, top.st_ctime)
        if row.kind == "leftovers" and not stat.S_ISDIR(top.st_mode):
            row.used = max(row.used, top.st_atime)
        if row.build and not moved:
            taken, row.listed = laid(path)
            if row.laid is not None:
                row.dead = taken < time.time() - 2 * HOUR
            row.used = max(row.used, taken)
        row.active = busy is None or row.key in busy
        if moved and (row.active or since is not None and row.used > since):
            return
        any_open = bool(busy)
        stack, once = [path] if stat.S_ISDIR(top.st_mode) else [], {}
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
                    checkout = row.kind == "caches" and item.name == ".git"
                    if folder and ours(s) and not checkout:
                        stack.append(item.path)
                    if not folder and item.name.endswith("lock") and LOCK.fullmatch(item.name):
                        row.locks.append(item.path[len(path):])
                    if row.kind == "caches":
                        # Somebody works in a checkout there, and that is no cache.
                        row.active = row.active or checkout
                    if not folder and (row.kind == "leftovers" or row.kind == "caches" and item.name != TAG):
                        row.used = max(row.used, s.st_atime)
                    row.used = max(row.used, s.st_mtime, s.st_ctime)
                    row.active = row.active or any_open and key(s) in busy
                    if moved and (row.active or since is not None and row.used > since):
                        return
                    size = s.st_size if WINDOWS else s.st_blocks * 512
                    if s.st_nlink > 1 and not folder:
                        shared = once.setdefault(key(s), [0, s.st_nlink, size])
                        shared[0] += 1
                        row.bytes += shared[2] * (shared[0] == shared[1])
                        continue
                    row.bytes += size
        if not stat.S_ISDIR(top.st_mode) and top.st_nlink > 1:
            row.bytes = 0

    def look(self, row):
        """Measure a row and tell whether it can go. None when that is unknown."""
        try:
            self.measure(row, row.path, self.open)
        except TimeoutError:
            self.refuse(row.path,
                "was still being measured when time ran out, so it was left alone, "
                "clean again with more seconds")
            return None
        except FileNotFoundError:
            return None
        except OSError:
            self.refuse(row.path,
                "was not measured in full, so it was left alone, check that it and everything inside belong to this user, "
                "can be read and lie on one disk, and clean again")
            return None
        age = time.time() - row.used
        # Without a quiet time nothing waits, even when its last use lies in the future.
        old = not row.quiet or (age > row.quiet if row.build else age >= row.quiet)
        # What was used too recently stays anyway, whoever holds its locks.
        for lock in row.locks if old and not row.active and not row.stays else []:
            try:
                os.close(hold(row.path + lock, row.path))
            except OSError:
                row.active = True
                break
        row.idle = not row.stays and not row.active and old
        return row

    def work(self):
        """Folders made for one program. The lock of one is free when its maker is gone."""
        for base in {os.path.realpath(path) for path in (GIVEN["WORK"] or "/tmp", GIVEN["TEMP"] or TEMPS[0])}:
            for item in folders(base):
                own = item.name.startswith("spool-")
                aside = bool(ASIDE.fullmatch(item.name))
                if (own and noted(item.path)) or (aside and (noted(item.path) or empty(item.path))):
                    yield Row("work", item.path, noted if own else None, quiet=600 if own else 0, dead=True)

    def checks(self):
        """The caches of `spool check`: a whole one when its repository is gone,
        else its builds."""
        if not self.base or not os.path.lexists(self.base):
            return
        if os.path.realpath(self.base) != self.base:
            self.refused[self.base] = "is a link to " + os.path.realpath(self.base) + ", replace it with a real folder and clean again"
            return
        for cache in folders(self.base):
            if ASIDE.fullmatch(cache.name):
                yield Row("checks", cache.path, dead=True)
            elif re.fullmatch("[0-9a-f]{16}", cache.name):
                if gone(cache.path, cache.name):
                    yield Row("checks", cache.path, lambda path, name=cache.name: gone(path, name), 600, dead=True)
                    continue
                yield from self.builds(cache.path)
                yield Row("checks", cache.path, stays=True)

    def builds(self, cache, quiet=0, ascii_only=False):
        for group in folders(os.path.join(cache, "built")):
            for build in folders(group.path):
                if ASIDE.fullmatch(build.name):
                    yield Row("checks", build.path, dead=True)
                elif build.name.isdigit() and (not ascii_only or build.name.isascii()):
                    # Several were in use at once. The first is enough again.
                    seen = None if quiet or build.name == "0" else laid(build.path)
                    dead = bool(quiet) or seen is not None and seen[0] < time.time() - 2 * HOUR
                    yield Row("checks", build.path, quiet=quiet, build=True, dead=dead, laid=seen)

    def peer_builds(self):
        """Only builds, not the rest of what a peer keeps for checks."""
        for cache in folders(self.peer_base):
            if re.fullmatch("[0-9a-fA-F]{16}", cache.name):
                yield from self.builds(cache.path, PEER_BUILD_AGE, ascii_only=True)

    def caches(self, models):
        """The outermost tagged folders below the roots. In one that is in use, look on."""
        found, seen, roots = {}, set(), {}
        # The last is what an interrupted build of Spool itself leaves.
        for given, listed in [*((path, True) for path in GIVEN["CACHES"] or []),
                              *[("~/Library/Application Support/Spool/build-cache", False)] * MAC]:
            root = os.path.normpath(full(self.home, given))
            marker = os.path.normcase(root)
            if marker in seen:
                continue
            seen.add(marker)
            if not os.path.isabs(root):
                why = "is not an absolute path, list its full path instead"
            elif os.path.isfile(root):
                why = "is a file, list a folder instead"
            elif not os.path.isdir(root):
                why = "is not there, create it or list an existing folder instead"
            elif (resolved := os.path.realpath(root)) != root:
                why = "is a link to " + resolved + ", list that folder instead"
            elif (self.home + os.sep).startswith(root.rstrip(os.sep) + os.sep):
                why = "holds a whole home folder, list a smaller folder instead"
            else:
                roots[marker] = root
                continue
            if listed:
                self.refused[given] = why
        unseen = set(roots)
        model_trees = sorted(os.path.normcase(model) for model in models.found if isinstance(model, str))
        model_paths = set(model_trees)
        for marker, root in sorted(roots.items(), key=lambda item: len(item[1])):
            if marker not in unseen or within(marker, model_paths) or within(os.path.dirname(root), found):
                continue
            try:
                disk, stack = os.lstat(root).st_dev, [(root, False)]
            except OSError:
                continue
            while stack:
                if time.monotonic() >= self.end:
                    self.refuse(root, "was not scanned in full before time ran out, clean again with more seconds")
                    break
                path, inside = stack.pop()
                marker = os.path.normcase(path)
                unseen.discard(marker)
                try:
                    with os.scandir(path) as items:
                        items = list(items)
                except OSError as error:
                    self.refuse(path,
                        f"cannot be read ({error.strerror}), "
                        "check that this cache folder is yours and can be read")
                    continue
                names = {item.name for item in items}
                # What is on its way out is Spool's by its name alone. Its tag may be gone already.
                half = bool(ASIDE.fullmatch(os.path.basename(path)))
                # Not in a virtual environment, and not in what counts as another kind.
                if not half and (path in (self.base, self.peer_base) or "pyvenv.cfg" in names or "lock" in names and noted(path)):
                    continue
                # Hugging Face tags the folder that keeps its models. It holds models, so it stays.
                if half or TAG in names:
                    at = bisect.bisect_left(model_trees, marker + os.sep)
                    holds_model = at < len(model_trees) and model_trees[at].startswith(marker + os.sep)
                    if marker in model_paths or holds_model:
                        continue
                if marker not in roots and (half or TAG in names and signed(path)):
                    row = self.look(Row("caches", path, None if half else tagged, 0 if half else 3 * HOUR, dead=half))
                    if row and (half or row.bytes >= 10 * MB):
                        row.within = inside
                        found[path] = row
                        inside = True
                    if row and (row.idle or self.open is None or row.bytes < 10 * MB):
                        continue
                for item in items:
                    try:
                        if item.name == ".git" or not item.is_dir(follow_symlinks=False):
                            continue
                        info = item.stat(follow_symlinks=False)
                    except OSError:
                        continue  # A build took it away since it was listed.
                    if ours(info) and info.st_dev == disk and os.path.normcase(item.path) not in model_paths:
                        stack.append((item.path, inside))
        return found.values()

    def leftovers(self, held=()):
        """What lies in the temp folder. Only what is large and was left alone
        for half a day can go."""
        base = os.path.realpath(GIVEN["TEMP"] or TEMPS[0])
        if os.path.dirname(base) == base:
            return  # That would be a filesystem root.
        if (self.home + os.sep).startswith(base.rstrip(os.sep) + os.sep):
            return  # That would be somebody's home.
        if not WINDOWS and not any((base + "/").startswith(os.path.realpath(temp) + "/") for temp in TEMPS):
            return
        rows = []
        try:
            with os.scandir(base) as items:
                for item in items:
                    try:
                        if not ours(item.stat(follow_symlinks=False)):
                            continue
                    except FileNotFoundError:
                        continue
                    except OSError as error:
                        self.refuse(item.path,
                            f"cannot be read ({error.strerror}), "
                            "check that it is yours and can be read")
                        continue
                    aside = ASIDE.fullmatch(item.name)
                    if (item.path not in held and not item.is_symlink()
                            and not ((item.name.startswith("spool-") or aside) and noted(item.path))
                            and not (aside and item.is_dir(follow_symlinks=False) and empty(item.path))):
                        rows.append(Row("leftovers", item.path, quiet=0 if aside else 12 * HOUR))
        except OSError as error:
            # What went before this still has to be reported.
            self.refuse(base, f"cannot be read ({error.strerror}), check that this temp folder exists and is yours")
            return
        with ThreadPoolExecutor(8) as pool:
            for row in filter(None, pool.map(self.look, rows)):
                row.idle = row.idle and (not row.quiet or row.bytes >= 100 * MB)
                yield row

    def remove(self, row):
        """Take one folder away, or leave it as it was."""
        return self.together([row])[0]

    def together(self, rows):
        """Move them all aside, then ask once what is open. The bytes freed of each."""
        for row in rows:
            row.freed = 0
        going = [self.going(row) for row in rows]
        moved = [next(one, False) for one in going]
        busy = opened() if any(moved) else None
        for one, there in zip(going, moved):
            if there:
                with contextlib.suppress(StopIteration):
                    one.send(busy)
        return [row.freed for row in rows]

    def going(self, row):
        """Move one folder aside and wait to be told what is open."""
        parent, name = os.path.split(row.path)
        held, aside, was = [], ".spool-removing-" + secrets.token_hex(16), (row.key, row.used)
        listed = None
        try:
            # From here on a name means what it means in this very folder,
            # whatever takes the folder's own place.
            os.chdir(parent)
            if os.path.realpath(parent) != parent or key(os.stat(parent)) != key(os.stat(".")):
                return 0
            info = os.lstat(name)
            if key(info) != row.key or info.st_ctime > was[1]:
                return 0
            for lock in row.locks:
                held.append(hold(name + lock, name))
            while WINDOWS and len(held) > row.build:
                os.close(held.pop())  # It moves no folder with an open file in it.
            if row.build:
                with contextlib.suppress(OSError):
                    listed = os.lstat(name + ".json")
                if (listed is not None) != row.listed or (listed.st_mtime if listed else laid(name)[0]) > was[1]:
                    return 0
            here = key(os.stat("."))
            try:
                patiently(os.rename, name, aside)
            except OSError as error:
                # Windows refuses when it is in use, and that is no fault.
                if not WINDOWS and os.path.lexists(name):
                    self.refuse(row.path,
                        f"could not be moved aside ({error.strerror}), so it was left alone, "
                        f"check that you can write to {parent} and clean again")
                return 0
            try:
                busy = yield True
                os.chdir(parent)
                if key(os.stat(".")) != here or busy is None or not row.fits(aside):
                    raise PermissionError(name)
                self.measure(row, aside, busy, moved=True, since=was[1])
                if row.build:
                    same = listed is None
                    with contextlib.suppress(OSError):
                        now = os.lstat(name + ".json")
                        same = listed is not None and (
                            (key(now), now.st_size, now.st_mtime_ns, now.st_ctime_ns)
                            == (key(listed), listed.st_size, listed.st_mtime_ns, listed.st_ctime_ns))
                    if not same:
                        raise PermissionError(name)
                if row.active or row.key != was[0] or row.used > was[1]:
                    raise PermissionError(name)
            except OSError as error:
                if isinstance(error, TimeoutError):
                    self.refuse(row.path,
                        "was still being measured again when time ran out, so its removal was stopped, "
                        "clean again with more seconds")
                if not os.path.lexists(name):
                    try:
                        patiently(os.rename, aside, name)
                    except OSError as denied:
                        self.refuse(row.path,
                            f"could not be put back ({denied.strerror}), look for it in {os.path.join(parent, aside)} "
                            "and move it back before you clean again")
                return 0
            try:
                if row.build and os.path.lexists(name + ".json"):
                    os.unlink(name + ".json")
                clear(aside)
            except OSError as error:
                self.refuse(row.path,
                    f"was not removed in full ({error.strerror}), what is left is in {os.path.join(parent, aside)}, "
                    "check that it can be removed and clean again")
                return 0
            row.freed = row.bytes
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


def amount(text):
    """How many bytes to free. `all` has no end."""
    try:
        return float("inf") if text == "all" else int(text)
    except ValueError:
        raise argparse.ArgumentTypeError(
            f"{text!r} is not a number of bytes, give a whole number such as 1000000000, or all")


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    # 0 removes only what can never be used again. A number also takes unused
    # caches, oldest use first, until that much is free. `all` takes every one.
    parser.add_argument("--free", type=amount)
    parser.add_argument("--leftovers", action="store_true")
    parser.add_argument("--seconds", type=int, default=240)
    args = parser.parse_args()
    if args.free is not None and args.free < 0:
        parser.error("--free must be zero or more")
    if args.seconds < 0:
        parser.error("--seconds must be zero or more")
    if not WINDOWS:
        # A shift already gives way, and that adds up. At the lowest priority a Mac
        # refuses even to add nothing.
        with contextlib.suppress(PermissionError):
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
        idle = sorted(idle, key=lambda row: (not row.dead, row.used), reverse=True)
        while idle:
            batch, ahead, locks = [], freed, 0
            while idle and len(batch) < BATCH and locks < 100:
                row = idle[-1]
                # Another disk gains nothing when this one is short of room.
                enough = ahead >= want or want < float("inf") and row.key[0] != disk
                if row.dead or not enough:
                    if time.monotonic() >= storage.end:
                        storage.refuse(row.path, "was not removed before time ran out, clean again with more seconds")
                        idle.clear()
                        break
                    batch.append(row)
                    locks += len(row.locks)
                    ahead += row.bytes if row.key[0] == disk else 0
                elif ahead > freed:
                    break  # See first whether the batch frees enough.
                idle.pop()
            for row, done in zip(batch, storage.together(batch) if batch else []):
                kinds[row.kind]["freed"] += done
                freed += done if row.key[0] == disk else 0

    models = Models(storage.home)  # Before the sweep, which leaves what holds a model.
    own = [*storage.work(), *storage.checks(), *storage.peer_builds()]
    # One that was taken since it was listed is not dead. It counts with the others, if they are looked at.
    sweep(lambda: [row for row in map(storage.look, [row for row in own if row.dead]) if row and (row.dead or want == 0)])
    if want != 0:
        sweep(lambda: [*map(storage.look, [row for row in own if not row.dead]), *storage.caches(models)])
        # When all that was not enough, at least tell what else takes the room.
        if want is None or freed < want:
            kinds["leftovers"] = dict(NONE)
            model_paths = {path for path in models.found if isinstance(path, str)}
            held = set()  # Every model and every folder above one.
            for path in model_paths:
                while path not in held:
                    held.add(path)
                    path = os.path.dirname(path)
            temp = os.path.realpath(GIVEN["TEMP"] or TEMPS[0])
            rows = [] if within(temp, model_paths) else storage.leftovers(held)
            sweep(lambda: rows, args.leftovers)
    print(json.dumps(dict(version=1, observed_at=int(time.time()), complete=storage.complete and want != 0,
                          busy=busy, kinds=kinds, refused=dict(storage.refused, **models.refused),
                          models=[*models.found.values()])))


if __name__ == "__main__":
    main()
