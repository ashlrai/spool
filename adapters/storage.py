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
# Where disks are connected, and where a Linux desktop does that in a folder for each person.
DISKS, PEOPLE = ["/Volumes", "/mnt", "/media", "/run/media"], ["/media", "/run/media"]
USER = getattr(os, "getuid", int)()
MB, HOUR = 1 << 20, 3600
PEER_BUILD_AGE = 14 * 24 * HOUR
ENVIRONMENT, MODEL = "pyvenv.cfg", "models--"  # What Python and Hugging Face name so.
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

    def __init__(self, kind, path, fits=None, quiet=0, dead=False, stays=False, build=False, part=False, apart=()):
        self.kind, self.path, self.quiet, self.dead, self.stays = kind, path, quiet, dead, stays
        self.part, self.apart = part, apart  # One in `apart` has a row of its own, as a `part` that is no item.
        self.fits = fits or (lambda path: True)  # Is it still what it was taken for?
        self.build, self.within = build, False  # A build has its lock and its list beside it.
        self.laid = None


def key(info):
    return info.st_dev, info.st_ino


def ours(info):
    # On Windows a junction leads elsewhere, like a link.
    return info.st_uid == USER and not getattr(info, "st_file_attributes", 0) & 0x400


def owned(item):
    """Whether what a listing named belongs to this user. Things in a temp folder go all
    the time, and one that went since must not hide the others."""
    try:
        return ours(item.stat(follow_symlinks=False))
    except OSError:
        return False


def folders(path, wanted=None):
    """The real folders in a folder that belong to this user. None behind a link."""
    if os.path.realpath(path) != path:
        return []
    try:
        with os.scandir(path) as items:
            return [i for i in items if (wanted is None or wanted(i.name))
                    and i.is_dir(follow_symlinks=False) and owned(i)]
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
    if not stat.S_ISREG(info.st_mode) or (own and not ours(info)):
        raise FileNotFoundError(path)
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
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


def work_name(name):
    return name.startswith("spool-") or bool(ASIDE.fullmatch(name))


def noted(path):
    return start(os.path.join(path, "lock"), len(NOTE)) == NOTE


def tagged(path):
    # Some tools tag a virtual environment as well.
    environment = os.path.lexists(os.path.join(path, ENVIRONMENT))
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
        top = (os.path.dirname(above) == above or above in DISKS
               or os.path.dirname(above) in PEOPLE and not os.path.ismount(above))
        try:
            with os.scandir(above) as items:
                return not top and next(items, None) is not None
        except NotADirectoryError:
            return not top
    except (OSError, ValueError):
        return False


def laid(build):
    """When a check last took this build. Without a list, it was interrupted."""
    for beside in (".json", ".lock"):
        with contextlib.suppress(OSError):
            return os.lstat(build + beside).st_mtime
    return 0


def version(path):
    """What tells one writing of a file from another. None without the file."""
    with contextlib.suppress(OSError):
        info = os.lstat(path)
        return key(info), info.st_size, info.st_mtime_ns, info.st_ctime_ns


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
                         timeout=60)
    out.check_returncode()
    pid = disk = None
    for line in out.stdout.decode("ascii", "replace").splitlines():
        if line.startswith("p"):
            pid = line[1:]
        elif line.startswith("D"):
            disk = int(line[1:], 16)
        elif line.startswith("i") and line[1:].isdigit():
            yield pid, (disk, int(line[1:]))


def open_on_linux():
    loaded = {}
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            with os.scandir(f"/proc/{pid}/fd") as entries:
                # A library that a program has loaded is closed again, and still in use.
                with open(f"/proc/{pid}/maps", "rb") as maps:
                    libraries = {row[5].rstrip(b"\n") for row in (line.split(None, 5) for line in maps)
                                 if len(row) == 6 and row[5].startswith(b"/")}
                for name in (f"/proc/{pid}/cwd", f"/proc/{pid}/exe"):
                    try:
                        yield pid, key(os.stat(name))
                    except OSError:
                        pass
                for file in entries:
                    try:
                        yield pid, key(os.stat(file.path))
                    except OSError:
                        pass
        except OSError:
            continue  # Another user's, or it just ended.
        for name in libraries:
            if name not in loaded:
                loaded[name] = None
                with contextlib.suppress(OSError):
                    loaded[name] = key(os.stat(name))
            if loaded[name]:
                yield pid, loaded[name]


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
    info = os.lstat(top)
    if not stat.S_ISDIR(info.st_mode) or not ours(info):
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
                    # Another name for the file may lie outside this folder.
                    info = os.lstat(file)
                    if stat.S_ISREG(info.st_mode) and info.st_nlink == 1:
                        os.chmod(file, 0o600)
            patiently(shutil.rmtree, item.path)
    os.rmdir(top)


def junction(path):
    """Whether a folder leads elsewhere on Windows, where os.walk does not take that for a link."""
    with contextlib.suppress(OSError):
        return getattr(os.lstat(path), "st_file_attributes", 0) & 0x400


def weigh(path):
    """Bytes in a folder. What a link in it leads to counts where it lies."""
    size = 0
    for top, inner, names in os.walk(path):
        inner[:] = [name for name in inner if not junction(os.path.join(top, name))]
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
    except (OSError, ValueError):
        return {}
    return data if isinstance(data, dict) else {}


def ask(port, what):
    """What an Ollama on this computer tells of its models. Nothing when none answers."""
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        conn.request("GET", "/api/" + what)
        models = json.loads(conn.getresponse().read())["models"]
        if not isinstance(models, list):
            return []
        return [model for model in models if isinstance(model, dict) and isinstance(model.get("name"), str)
                and type(model.get("size")) is int and model["size"] >= 0]
    except (OSError, ValueError, KeyError, TypeError, http.client.HTTPException):
        return []
    finally:
        conn.close()


def full(home, path): return home + path[1:] if path == "~" or path.startswith("~/") else path


class Models:
    """The local models on this disk, whatever program keeps them. `ids` are the names
    under which a server has one."""

    def __init__(self, home):
        self.home, self.found, self.refused = home, {}, {}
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
        return row

    def ollama(self, base):
        given, usual = GIVEN["OLLAMA"] or [], os.path.realpath(os.path.join(base, "models"))
        stores = [usual, SERVICE + "/.ollama/models", *(folder for _, folder in given), os.environ.get("OLLAMA_MODELS")]
        if MAC and not stores[-1]:  # The app finds it only here.
            asked = ["/bin/launchctl", "getenv", "OLLAMA_MODELS"]
            with contextlib.suppress(OSError, subprocess.SubprocessError):
                stores.append(subprocess.run(asked, capture_output=True, text=True, timeout=10).stdout.strip())
        named = {}
        for store in sorted({os.path.realpath(full(self.home, at)) for at in stores if at}):
            under = store == self.home or store.startswith(self.home + os.sep)
            folder, owner = None if store == usual else ("~" + store[len(self.home):] if under else store), {}
            for tree, host in (("manifests", "registry.ollama.ai/"), ("manifests-v2", "ollama.com/")):
                top = os.path.join(store, tree)
                for path in sorted(glob.glob(os.path.join(glob.escape(top), "*", "*", "*", "*"))):
                    name = os.path.relpath(path, top).replace(os.sep, "/")
                    for part in (host, "library/"):
                        name = name.removeprefix(part)
                    name = ":".join(name.rsplit("/", 1))
                    try:
                        layers = {layer["digest"]: layer["size"] for layer in told(path)["layers"]}
                        more = sum(layers[digest] for digest in layers.keys() - owner.keys())
                        row = owner.get(max(layers, key=layers.get))
                    except (OSError, KeyError, TypeError, ValueError):
                        self.refused["~/.ollama"] = "keeps its models in a way that Spool does not know"
                        continue
                    if not row:
                        row = self.add(path, name, "Ollama", more, "Ollama", folder=folder)
                    elif ("Ollama", name) not in row["ids"]:  # Another name for the same weights.
                        row["ids"].append(("Ollama", name))
                        row["bytes"] += more
                    owner.update((digest, row) for digest in layers.keys() - owner.keys())
                    named[name] = row
        here = [11434] if os.path.isdir(base) or os.path.isdir(SERVICE) else []
        for port in sorted({*here, *(port for port, _ in given)}):
            for model in ask(port, "tags"):  # Its models may lie in a folder that nobody named.
                if model["name"] not in named:
                    named[model["name"]] = self.add(
                        (port, model["name"]), model["name"], "Ollama", model["size"], "Ollama")
            for model in ask(port, "ps"):
                if model["name"] in named:
                    named[model["name"]].update(memory_bytes=model["size"], used_at=int(time.time()))

    def lm_studio(self, base):
        root = told(os.path.join(base, "settings.json")).get("downloadsFolder")
        root = full(self.home, root) if isinstance(root, str) and root else os.path.join(base, "models")
        for maker in folders(os.path.realpath(root)):
            for model in folders(maker.path):
                self.add(model.path, model.name, "LM Studio", weigh(model.path), "LM Studio")

    def hugging_face(self, base):
        cache = os.environ.get("XDG_CACHE_HOME")
        base = os.environ.get("HF_HOME") or (os.path.join(cache, "huggingface") if cache else base)
        hub = full(self.home, os.environ.get("HF_HUB_CACHE") or os.path.join(base, "hub"))
        for item in folders(os.path.realpath(hub), lambda name: name.startswith(MODEL)):
            self.add(item.path, item.name.removeprefix(MODEL).replace("--", "/"), "Hugging Face", weigh(item.path))

    def omlx(self, base):
        settings, last, usage = told(os.path.join(base, "settings.json")), {}, os.path.join(base, "usage.sqlite3")
        if os.path.exists(usage) and os.path.realpath(usage) == os.path.abspath(usage):
            with contextlib.suppress(ImportError):
                import sqlite3  # Not every Python has it.
                # Half written, locked or not to be opened. The models are still listed, only not when each was last used.
                with contextlib.suppress(sqlite3.Error):
                    with contextlib.closing(sqlite3.connect(f"file:{quote(usage)}?mode=ro", uri=True, timeout=5)) as db:
                        last = dict(db.execute("select model_id, max(timestamp_hour) from model_usage_hourly where typeof(timestamp_hour) in ('integer', 'real') group by 1"))
        prefixes, keys, links = {}, None, []
        model = settings.get("model")
        dirs = model.get("model_dirs") if isinstance(model, dict) else None

        def known(path):
            hit = min((prefixes[path[:end + 1]] for end, char in enumerate(path)
                       if char == os.sep and path[:end + 1] in prefixes), default=None)
            return hit[1] if hit else None

        for root in (dirs if isinstance(dirs, list) else []) or [os.path.join(base, "models")]:
            root = full(self.home, root) if isinstance(root, str) else root
            try:
                names = sorted(os.listdir(root)) if isinstance(root, str) and os.path.isdir(root) else []
            except (FileNotFoundError, NotADirectoryError):
                continue
            except OSError as error:
                self.refused[root] = (
                    f"cannot be read ({error.strerror}), "
                    "check that this model folder is yours and can be read")
                continue
            for name in names:
                if keys is None:
                    for place, (other, row) in enumerate(self.found.items()):
                        prefixes.setdefault(str(other) + os.sep, (place, row))
                    keys = sorted(prefixes)
                path = os.path.realpath(os.path.join(root, name)) + os.sep
                row = known(path)
                if row:  # A link to what another keeps.
                    row["ids"].append(("oMLX", name))
                else:
                    try:
                        info = os.lstat(os.path.join(root, name))
                    except OSError:
                        continue
                    if stat.S_ISLNK(info.st_mode):
                        links.append((root, name))
                    elif stat.S_ISDIR(info.st_mode):
                        at = bisect.bisect_left(keys, path)
                        if at == len(keys) or not keys[at].startswith(path):
                            row = self.add(path[:-1], name, "oMLX", weigh(path), "oMLX")
                            if self.found.get(path[:-1]) is row:
                                bisect.insort(keys, path)
                                prefixes.setdefault(path, (len(self.found), row))
                if row:
                    row["used_at"] = max(row["used_at"] or 0, last.get(name) or 0) or None
        for root, name in links:
            path = os.path.realpath(os.path.join(root, name)) + os.sep
            row = known(path)
            if row:
                row["ids"].append(("oMLX", name))
                row["used_at"] = max(row["used_at"] or 0, last.get(name) or 0) or None
        cache = settings.get("cache")
        kept = cache.get("ssd_cache_dir") if isinstance(cache, dict) else None
        kept = os.path.realpath(full(self.home, kept)) if isinstance(kept, str) and kept else os.path.join(base, "kvcache")
        self.add(kept, "Earlier prompts", "oMLX", weigh(kept), prompts=True, ids=[])


class Storage:
    def __init__(self, seconds):
        self.seconds = seconds
        self.begin()
        self.complete, self.refused = True, {}
        self.open = self.in_use()
        self.home = os.path.realpath(os.environ.get("HOME") or os.environ.get("USERPROFILE") or os.sep)
        base = os.environ.get("XDG_CACHE_HOME", "")
        if not os.path.isabs(base):  # As Spool itself sees it in src/store.rs.
            base = WINDOWS and os.environ.get("LOCALAPPDATA")
        if not base and os.environ.get("HOME"):
            base = os.path.join(self.home, "Library/Caches" if MAC else ".cache")
        self.base = base and os.path.join(os.path.realpath(base), "spool", "checks")
        self.peer_base = os.path.join(self.home, "spool-home", "checks")

    def in_use(self, again=False):
        busy = opened()
        if busy is None:
            # Everything counts as in use then, which looks like nothing to clean.
            why = ("could not recheck open files, so some removals were skipped" if again else
                   "did not tell what programs have open, so nothing can be removed")
            self.refused["/usr/sbin/lsof" if MAC else "/proc"] = (
                f"{why}, check that this user can read it or run it and clean again")
        return busy

    def begin(self):
        """A part of the work that has its own time."""
        self.end = time.monotonic() + self.seconds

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
        if not stat.S_ISDIR(top.st_mode):
            row.used = max(row.used, top.st_atime)
        if row.build and not moved:
            at, row.laid = row.laid, None
            row.used = max(row.used, at if at is not None else laid(path))
        row.active = busy is None or row.key in busy
        # What was half removed is no work of anybody.
        kept = row.kind in ("caches", "leftovers") and not ASIDE.fullmatch(os.path.basename(row.path))
        if moved and (row.active or since is not None and row.used > since):
            return
        stack, once = [path] if stat.S_ISDIR(top.st_mode) else [], {}
        while stack:
            if time.monotonic() >= self.end:
                raise TimeoutError(path)
            within = stack.pop()
            with os.scandir(within) as items:
                for item in items:
                    s = item.stat(follow_symlinks=False)
                    folder = stat.S_ISDIR(s.st_mode)
                    if s.st_uid != USER or s.st_dev != top.st_dev and not WINDOWS:
                        raise PermissionError(item.path)
                    if folder and item.path in row.apart:
                        continue  # What is in it are rows of their own.
                    # A checkout can hold work that is nowhere else.
                    checkout = kept and item.name == ".git"
                    row.active = row.active or checkout
                    if folder and ours(s) and not checkout:
                        stack.append(item.path)
                    if not folder and LOCK.fullmatch(item.name):
                        row.locks.append(item.path[len(path):])
                    if row.kind == "caches":
                        # A model is no cache, nor is an environment such as those in `.tox`. A tool's
                        # own lie deeper in its cache.
                        row.active = (row.active or folder and item.name.startswith(MODEL)
                                      or item.name == ENVIRONMENT and os.path.dirname(within) == path)
                    if not folder and (row.kind == "leftovers" or row.kind == "caches" and item.name != TAG):
                        row.used = max(row.used, s.st_atime)
                    # A listing on Windows can tell an older time of a folder than the folder itself.
                    changed = os.lstat(item.path) if folder and WINDOWS else s
                    row.used = max(row.used, changed.st_mtime, changed.st_ctime)
                    row.active = row.active or key(s) in busy
                    if moved and (row.active or since is not None and row.used > since):
                        return
                    size = s.st_size if WINDOWS else s.st_blocks * 512
                    if s.st_nlink > 1 and not folder:
                        shared = once.setdefault(key(s), [0, s.st_nlink, size])
                        shared[0] += 1
                        continue
                    row.bytes += size
        for count, copies, size in once.values():
            if count >= copies:
                row.bytes += size
        if not stat.S_ISDIR(top.st_mode) and top.st_nlink > 1:
            row.bytes = 0

    def look(self, row):
        """Measure a row and tell whether it can go. None when that is unknown."""
        try:
            self.measure(row, row.path, self.open)
        except TimeoutError:
            self.complete = False
            return None
        except PermissionError:
            self.refused[row.path] = (
                "was not measured in full, so it was left alone, check that it and everything inside belong to this user, "
                "can be read and lie on one disk, and clean again")
            return None
        except OSError:
            return None
        for lock in [] if row.active or row.stays else row.locks:
            try:
                os.close(hold(row.path + lock, row.path))
            except OSError:
                row.active = True
                break
        age = time.time() - row.used
        old = age > row.quiet if row.build and row.quiet else age >= row.quiet
        row.idle = not row.stays and not row.active and old
        return row

    def work(self):
        """Folders made for one program. The lock of one is free when its maker is gone."""
        for base in {os.path.realpath(path) for path in (GIVEN["WORK"] or "/tmp", GIVEN["TEMP"] or TEMPS[0])}:
            for item in folders(base, work_name):
                own = item.name.startswith("spool-")
                if noted(item.path) or not own and empty(item.path):
                    yield Row("work", item.path, noted if own else None, quiet=600 if own else 0, dead=True)

    def checks(self):
        """The caches of `spool check`: a whole one when its repository is gone,
        else its builds."""
        if not self.base or not os.path.lexists(self.base):
            return
        if os.path.realpath(self.base) != self.base:
            self.refused[self.base] = "is a link to " + os.path.realpath(self.base)
            return
        wanted = lambda name: bool(ASIDE.fullmatch(name) or re.fullmatch("[0-9a-f]{16}", name))
        for cache in folders(self.base, wanted):
            if ASIDE.fullmatch(cache.name):
                yield Row("checks", cache.path, dead=True)
            elif re.fullmatch("[0-9a-f]{16}", cache.name):
                if gone(cache.path, cache.name):
                    yield Row("checks", cache.path, lambda path, name=cache.name: gone(path, name), 600, dead=True)
                    continue
                yield from self.builds(cache.path)
                apart = [os.path.join(cache.path, "built")]
                for item in folders(cache.path):
                    # What Git stored of files that no commit has. A check stores again what it needs.
                    # An older version had no lock, so nobody knows whether it is at work there.
                    stored = item.name == "objects" and os.path.lexists(item.path + ".lock")
                    if stored or ASIDE.fullmatch(item.name):
                        apart.append(item.path)
                        yield Row("checks", item.path, quiet=24 * HOUR if stored else 0, build=stored, dead=True, part=True)
                yield Row("checks", cache.path, stays=True, apart=apart)

    def builds(self, cache, quiet=0, ascii_only=False):
        wanted = lambda name: bool(ASIDE.fullmatch(name)) or name.isdigit() and (not ascii_only or name.isascii())
        for group in folders(os.path.join(cache, "built")):
            for build in folders(group.path, wanted):
                if ASIDE.fullmatch(build.name):
                    yield Row("checks", build.path, dead=True)
                else:
                    # Several were in use at once. The first is enough again.
                    row = Row("checks", build.path, quiet=quiet, build=True)
                    if not quiet and build.name != "0":
                        row.laid = laid(build.path)
                    row.dead = bool(quiet) or row.laid is not None and row.laid < time.time() - 2 * HOUR
                    yield row

    def peer_builds(self):
        """Only builds, not the rest of what a peer keeps for checks."""
        for cache in folders(self.peer_base, lambda name: bool(re.fullmatch("[0-9a-fA-F]{16}", name))):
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
            elif not os.path.lexists(root):
                why = "is not there"
            elif os.path.realpath(root) != root:
                why = "is a link to " + os.path.realpath(root)
            elif not os.path.isdir(root):
                why = "is not a folder, list a folder instead"
            elif (self.home + os.sep).startswith(root.rstrip(os.sep) + os.sep):
                why = "holds a whole home folder, list a smaller folder instead"
            else:
                roots[marker] = (root, given if listed else None)
                continue
            if listed:
                self.refused[given] = why
        if not roots:
            return found.values()
        unseen = set(roots)
        model_trees = sorted(os.path.normcase(model) for model in models.found if isinstance(model, str))
        model_paths = set(model_trees)

        def has_parent(path, paths):
            return any(path[:end] in paths for end, char in enumerate(path) if char == os.sep)

        for marker, (root, given) in sorted(roots.items(), key=lambda item: len(item[1][0])):
            if marker not in unseen:
                continue
            # A root may lie inside a model. The last separator checks the root itself.
            if has_parent(marker + os.sep, model_paths):
                if given is not None:
                    self.refused[given] = (
                        "is a model or inside one, "
                        "list a folder outside the model instead")
                continue
            try:
                inside = has_parent(root, found)
                disk, stack = os.lstat(root).st_dev, [(root, inside)]
            except OSError:
                continue
            while stack:
                if time.monotonic() >= self.end:
                    self.complete = False
                    break
                path, inside = stack.pop()
                marker = os.path.normcase(path)
                unseen.discard(marker)
                try:
                    with os.scandir(path) as items:
                        items = list(items)
                except OSError as error:
                    if marker in roots:
                        self.refused[path] = (
                            f"cannot be read ({error.strerror}), "
                            "check that this cache folder is yours and can be read")
                    continue
                names = {item.name for item in items}
                # What is on its way out is Spool's by its name alone. Its tag may be gone already.
                half = bool(ASIDE.fullmatch(os.path.basename(path)))
                # Not in a virtual environment, and not in what counts as another kind.
                if not half and (path in (self.base, self.peer_base) or ENVIRONMENT in names or "lock" in names and noted(path)):
                    continue
                # Hugging Face tags the folder that keeps its models, wherever that is. It holds models,
                # so it stays.
                if not half and TAG in names:
                    if any(name.startswith(MODEL) for name in names):
                        continue
                    at = bisect.bisect_left(model_trees, marker + os.sep)
                    holds_model = at < len(model_trees) and model_trees[at].startswith(marker + os.sep)
                    if marker in model_paths or holds_model:
                        continue
                if marker not in roots and (half or TAG in names and tagged(path)):
                    row = self.look(Row("caches", path, None if half else tagged, 0 if half else 3 * HOUR, dead=half))
                    if row and (half or row.bytes >= 10 * MB):
                        row.within = inside
                        found[path] = row
                        inside = True
                    if row and (row.idle or row.bytes < 10 * MB):
                        continue
                for item in items:
                    if item.name != ".git" and not item.name.startswith(MODEL) and item.is_dir(follow_symlinks=False):
                        try:
                            info = os.lstat(item.path)
                        except OSError:
                            continue  # A build took it away since it was listed.
                        if ours(info) and info.st_dev == disk and os.path.normcase(item.path) not in model_paths:
                            stack.append((item.path, inside))
        return found.values()

    def leftovers(self):
        """What lies in the temp folder. Only what is large and was left alone
        for half a day can go."""
        base = os.path.realpath(GIVEN["TEMP"] or TEMPS[0])
        if os.path.dirname(base) == base:
            return  # That would be a filesystem root.
        if (self.home + os.sep).startswith(base.rstrip(os.sep) + os.sep):
            return  # That would be somebody's home.
        if not WINDOWS and not any((base + "/").startswith(os.path.realpath(temp) + "/") for temp in TEMPS):
            return
        try:
            with os.scandir(base) as items:
                rows = [Row("leftovers", item.path, quiet=12 * HOUR) for item in items
                        if not item.is_symlink() and owned(item)
                        and not (work_name(item.name) and noted(item.path))
                        and not (ASIDE.fullmatch(item.name) and item.is_dir(follow_symlinks=False)
                                 and empty(item.path))]
        except OSError as error:
            # What went before this still has to be reported.
            self.refused[base] = f"cannot be read ({error.strerror}), check that this temp folder exists and is yours"
            return
        with ThreadPoolExecutor(8) as pool:
            for row in filter(None, pool.map(self.look, rows)):
                half = ASIDE.fullmatch(os.path.basename(row.path))
                row.idle = not row.active if half else row.idle and row.bytes >= 100 * MB
                yield row

    def remove(self, *rows):
        """Take folders away, or leave each as it was. All move aside before any is
        checked, so that one list of what programs have open serves them all."""
        steps = [self.removal(row) for row in rows]
        moved = [step for step in steps if next(step, False)]
        self.busy = self.in_use(again=True) if moved else None
        ready = [step for step in moved if next(step, False)]
        for done, step in enumerate(ready):
            with contextlib.suppress(StopIteration):
                step.send(done > 0 and time.monotonic() >= self.end)
        return sum(row.freed for row in rows)

    def removal(self, row):
        """The steps of `remove` for one folder: move it aside, check it, clear it."""
        row.freed = 0
        parent, name = os.path.split(row.path)
        held, aside, was = [], ".spool-removing-" + secrets.token_hex(16), (row.key, row.used)
        try:
            # From here on a name means what it means in this very folder,
            # whatever takes the folder's own place.
            os.chdir(parent)
            if os.path.realpath(parent) != parent or key(os.stat(parent)) != key(os.stat(".")):
                return
            if key(os.lstat(name)) != row.key:
                return
            for lock in row.locks:
                held.append(hold(name + lock, name))
            while WINDOWS and len(held) > row.build:
                os.close(held.pop())  # It moves no folder with an open file in it.
            if row.build:
                listed = version(name + ".json")
                if laid(name) > was[1]:
                    return
            where = parent
            if not WINDOWS:
                where = os.open(".", os.O_RDONLY)  # The way back to this very folder.
                held.append(where)
            patiently(os.rename, name, aside)
            yield True
            os.chdir(where)
            try:
                if self.busy is None or not row.fits(aside):
                    raise PermissionError(name)
                self.measure(row, aside, self.busy, moved=True, since=was[1])
                if row.build and version(name + ".json") != listed:
                    raise PermissionError(name)
                if row.active or row.key != was[0] or row.used > was[1]:
                    raise PermissionError(name)
                late = yield True
                os.chdir(where)
                if late:
                    raise TimeoutError(name)
            except OSError as error:
                if isinstance(error, TimeoutError):
                    self.complete = False
                if not os.path.lexists(name):
                    os.rename(aside, name)
                return
            if row.build and os.path.lexists(name + ".json"):
                os.unlink(name + ".json")
            clear(aside)
            row.freed = row.bytes
        except OSError:
            return
        finally:
            for handle in held:
                os.close(handle)
            os.chdir(os.path.abspath(os.sep))


def readable(value):
    """The same with names that every reader takes. One that is not UTF-8 or has a line break
    would make a whole report unreadable."""
    if isinstance(value, dict):
        return {readable(name): readable(one) for name, one in value.items()}
    if isinstance(value, (list, tuple)):
        return [readable(one) for one in value]
    return re.sub("[\\0-\\x1f\\x7f-\\x9f\\ud800-\\udfff]", "\ufffd", value) if isinstance(value, str) else value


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
        # A shift already gives way, and that adds up. At the lowest priority a Mac
        # refuses even to add nothing.
        with contextlib.suppress(PermissionError):
            os.nice(max(0, 10 - os.nice(0)))
    busy = args.free is not None and not alone()
    want = None if busy else args.free
    storage, freed = Storage(args.seconds), 0
    kinds = {kind: dict(NONE) for kind in ("work", "checks", "caches")}
    try:
        disk = os.stat(storage.home).st_dev
    except OSError as error:
        disk = None
        storage.refused[storage.home] = (
            f"cannot be measured ({error.strerror}), so the home disk cannot be told, "
            "check that this home folder exists and can be reached, and clean again")

    def sweep(rows, allowed=True):
        """Add them up. Then take what can go, oldest use first, until there is enough."""
        nonlocal freed
        idle = []
        storage.begin()
        for row in filter(None, rows()):
            kind = kinds[row.kind]
            if not row.within:
                kind["items"] += not (row.stays or row.part)
                kind["bytes"] += row.bytes
            kind["removable"] += row.bytes * row.idle
            idle += [row] * row.idle
        if want is None or not allowed:
            return
        storage.begin()
        rest = sorted(idle, key=lambda row: (not row.dead, row.used))
        while rest:
            batch, later, coming, handles = [], [], freed, 0
            for row in rest:
                here = row.key[0] == disk
                # Another disk gains nothing when this one is short of room.
                if not row.dead and (freed >= want or want < float("inf") and not here):
                    continue
                # Each keeps its locks and its folder open, and a program can open only so much.
                if batch and handles + len(row.locks) >= 128 or not row.dead and coming >= want:
                    later.append(row)
                    continue
                batch.append(row)
                handles += len(row.locks) + 1
                coming += row.bytes * here
            if batch and time.monotonic() >= storage.end:
                storage.complete = False
                break
            storage.remove(*batch)
            rest = later
            for row in batch:
                kinds[row.kind]["freed"] += row.freed
                freed += row.freed if row.key[0] == disk else 0

    models = Models(storage.home)  # Before the sweep, which leaves what holds a model.
    own = [*storage.work(), *storage.checks(), *storage.peer_builds()]
    sweep(lambda: map(storage.look, [row for row in own if row.dead]))
    if want != 0:
        sweep(lambda: [*map(storage.look, [row for row in own if not row.dead]), *storage.caches(models)])
        # When all that was not enough, at least tell what else takes the room.
        if want is None or freed < want:
            kinds["leftovers"] = dict(NONE)
            sweep(storage.leftovers, args.leftovers)
    print(json.dumps(readable(dict(
        version=1, observed_at=int(time.time()), complete=storage.complete and want != 0, busy=busy, kinds=kinds,
        refused=dict(storage.refused, **models.refused), models=[*models.found.values()]))))


if __name__ == "__main__":
    main()
