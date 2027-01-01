#!/usr/bin/env python3
"""Inventory provider software, check official releases, or update one existing tool.

    python3 -I -S upkeep.py
    python3 -I -S upkeep.py --check --tool codex --tool claude
    python3 -I -S upkeep.py --apply --tool codex --expect-current 0.172.0 --expect-available 0.179.0

No model calls or login. Use --check without --apply to preview updates.
If --apply reports update_unconfirmed, the new version may already be
installed. Run --check without --apply and compare current with the
requested version before retrying.
If --check reports restart_to_update, the Mac app has downloaded an update.
When the app is idle, --apply can quit and reopen it without --now. See
docs/integrations.md for the supported managers and update boundaries.
"""

from __future__ import annotations

import argparse
from concurrent.futures import TimeoutError as FutureTimeout, wait
from contextlib import closing, suppress
from dataclasses import dataclass
from functools import cache
import hashlib
import http.client
from itertools import islice
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
from threading import Lock
import time
import unicodedata
from urllib.parse import unquote, urlsplit
from xml.etree import ElementTree


if not globals().get("READY"):
    import runpy
    _runtime = runpy.run_path(str(Path(__file__).resolve().with_name("runtime.py")))
    globals().update((key, _runtime[key]) for key in _runtime if not key.startswith("_"))

PLATFORM = "windows" if os.name == "nt" else "macos" if sys.platform == "darwin" else "linux"
HOME = Path.home()
PROC = Path("/proc")
BREW_ROOTS = (Path("/opt/homebrew"), Path("/usr/local"), Path("/home/linuxbrew/.linuxbrew"))
MAC_APPS = Path("/Applications")
# How long the updater of an app may take once the app has ended.
PATIENCE = 180
# How long a new version may take to load, and how long an installer may take to end when asked
# to. 230 MB take 5 minutes with 6 Mbit/s.
LOADING, GRACE = 600, 20
LIMIT = 1024 * 1024
MAX_ARCHIVE = 768 * LIMIT
MAX_INSTALL = 2 * 1024 * LIMIT
VERSION = r"(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){1,3}"
TOOLS = {
    "claude": "claude-code",
    "codex": "codex",
    "grok": "grok-build",
    "agy": "antigravity-cli",
    "devin": "devin-cli",
    "gemini": "gemini-cli",
    "ollama": "ollama",
    "lms": None,
    "cursor-cli": "cursor-cli",
}
# Exact bundle name, identifier, signing team and optional catalog token.
APPS = {
    "claude-desktop": ("Claude", "com.anthropic.claudefordesktop", "Q6L2SF6YDW", "claude"),
    "claude-duet": ("Claude Duet", "com.anthropic.aibo.macOS", "Q6L2SF6YDW", "claude-duet"),
    "chatgpt": ("ChatGPT", "com.openai.codex", "2DC432GLL2", "chatgpt"),
    "codex-app": ("Codex", "com.openai.codex", "2DC432GLL2", "codex-app"),
    "devin-desktop": ("Devin", "com.exafunction.windsurf", "83Z2LHX6XW", None),
    "grok-bot": ("Grok Bot", "com.anysphere.sand", "DCNK4UB866", "grok-bot"),
    "chrome": ("Google Chrome", "com.google.Chrome", "EQHXZ8M8AV", "google-chrome"),
    "lm-studio": ("LM Studio", "ai.elementlabs.lmstudio", "D65G88RHWN", "lm-studio"),
    "cursor": ("Cursor", "com.todesktop.230313mzl4w4u92", "VDXQ22DGB9", None),
    "ollama": ("Ollama", "com.electron.ollama", "3MU9H2V9Y9", "ollama-app"),
}
NAMES = tuple(dict.fromkeys((*TOOLS, *APPS)))
NPM = {
    "codex": ("@openai/codex", "bin/codex.js"),
    "gemini": ("@google/gemini-cli", "bundle/gemini.js"),
}
SIGNED = {
    "claude": ("com.anthropic.claude-code", "Q6L2SF6YDW"),
    "codex": ("codex", "2DC432GLL2"),
    "grok": ("xai-grok-pager", "5Y6N3AJ54S"),
    "devin": ("devin", "83Z2LHX6XW"),
    "agy": ("cli", "EQHXZ8M8AV"),
    "lms": ("lms", "D65G88RHWN"),
}


class Refusal(Exception):
    """A fixed reason, never a command's output."""


def require(ok, reason="identity_mismatch"):
    if not ok:
        raise Refusal(reason)


def version(tool, value):
    require(isinstance(value, str) and len(value) <= 48, "invalid_version")
    pattern = VERSION
    if tool == "cursor-cli":
        pattern = r"[0-9]{4}\.[0-9]{2}\.[0-9]{2}-[0-9a-f]{7,16}"
    if tool == "lm-studio":
        pattern += r"(?:\+[0-9]{1,8})?"
    require(re.fullmatch(pattern, value), "invalid_version")
    return value


def number(value):
    base, plus, build = value.split("-")[0].partition("+")
    parts = [int(part) for part in base.split(".")]
    parts += [0] * (4 - len(parts))
    if plus:
        parts.append(int(build))
    return tuple(parts)


def decode(raw, *, allow_empty_error=False):
    def invalid():
        raise Refusal("invalid_metadata")

    result = decode_object(raw, LIMIT, invalid, empty=True)
    require("error" not in result or (allow_empty_error and result["error"] is None))
    return result


def bounded(path):
    try:
        checked = path.lstat()
    except (FileNotFoundError, NotADirectoryError):
        raise Refusal("identity_mismatch") from None
    require(stat.S_ISREG(checked.st_mode))
    with path.open("rb") as file:
        opened = os.fstat(file.fileno())
        require(os.path.samestat(checked, opened) and opened.st_size <= LIMIT)
        data = file.read(LIMIT + 1)
    require(len(data) <= LIMIT)
    return data


def online(step, *args, **options):
    # A refused, slow or dropped line is one fixed reason, never its text.
    try:
        return step(*args, **options)
    except (OSError, http.client.HTTPException) as exc:
        raise Refusal("release_unavailable") from exc


def get(conn, path):
    # No ambient proxy, cookies, bearer token, user-supplied URL or redirects.
    online(conn.request, "GET", path, headers={"User-Agent": "Spool-Upkeep/1"})
    response = online(conn.getresponse)
    require(response.status == 200, "release_unavailable")
    return response


def public(host, path):
    with closing(http.client.HTTPSConnection(host, timeout=8, context=trust())) as conn:
        return read_metadata(get(conn, path))


def read_feed(host, path):
    # Named update feeds, not pages. 204 means this build is already the newest.
    with closing(http.client.HTTPSConnection(host, timeout=8, context=trust())) as conn:
        online(conn.request, "GET", path, headers={"User-Agent": "Spool-Upkeep/1"})
        response = online(conn.getresponse)
        if response.status == 204:
            online(read_upto, response, LIMIT)
            return None
        require(response.status == 200, "release_unavailable")
        return read_metadata(response)


def read_metadata(response):
    # HTTPResponse counts down the declared length as the body is read.
    require(not isinstance(response.length, int) or response.length <= LIMIT, "release_unavailable")
    raw = online(read_upto, response, LIMIT)
    require(len(raw) <= LIMIT, "release_unavailable")
    require(not isinstance(response.length, int) or response.length <= 0, "release_unavailable")
    return raw


def command(argv, cwd, *, env=None, timeout=8, mutate=False, include_errors=False, package_files=False):
    # Use an empty home for every probe. Native installers alone need the
    # user's own installation root. No inherited API keys or script options.
    windows = PLATFORM == "windows"
    paths = [Path(argv[0]).parent]
    if windows:
        system = os.environ["SYSTEMROOT"]
        paths.append(Path(system) / "System32")
    else:
        paths.extend(Path(p) for p in ("/usr/bin", "/bin", "/usr/sbin", "/sbin"))
    require(all(os.pathsep not in str(path) for path in paths), "unrecognized_path")
    child_env = dict(
        HOME=str(cwd),
        PATH=os.pathsep.join(map(str, paths)),
        LC_ALL="C",
        TERM="dumb",
        NO_COLOR="1",
        TMPDIR=str(cwd),
        DISABLE_AUTOUPDATER="1",
        CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1",
        CLAUDE_CONFIG_DIR=str(cwd / "claude"),
    )
    if windows:
        child_env.update(SYSTEMROOT=system, USERPROFILE=str(cwd), TEMP=str(cwd), TMP=str(cwd))
    child_env.update(env or {})
    child = subprocess.Popen(
        list(map(str, argv)),
        cwd=cwd,
        env=child_env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL if mutate else subprocess.PIPE,
        stderr=subprocess.STDOUT if include_errors else subprocess.DEVNULL,
        bufsize=0,
        # Spool's private state uses 077. Shared npm prefixes and staged
        # macOS bundles need normal package read and execute permissions.
        # Set this on the child only, never on this multithreaded adapter.
        umask=0o022 if package_files and not windows else -1,
        creationflags=subprocess.CREATE_NO_WINDOW if windows else 0,
    )

    try:
        deadline = time.monotonic() + timeout
        data = b"" if mutate else background(read_upto, child.stdout, LIMIT).result(timeout=timeout)
        require(
            len(data) <= LIMIT and child.wait(timeout=max(0, deadline - time.monotonic())) == 0,
            "command_failed",
        )
        return data.strip()
    finally:
        if mutate and child.poll() is None:
            # npm puts the old version back when it is asked to end, and cannot when it is killed.
            child.terminate()
            with suppress(subprocess.TimeoutExpired):
                child.wait(timeout=GRACE)
        if child.poll() is None:
            child.kill()
            child.wait()
        if child.stdout is not None:
            child.stdout.close()


def signed(path, bundle, team, cwd):
    requirement = (
        f'=anchor apple generic and certificate leaf[subject.OU] = "{team}" and identifier "{bundle}"'
    )
    command(["/usr/bin/codesign", "--verify", "--strict", "-R" + requirement, path], cwd, timeout=60)


def probed(tool, exe, cwd):
    flags = ["--no-auto-update"] if tool == "grok" else []
    raw = command([exe, *flags, "--version"], cwd, include_errors=tool == "ollama")
    return probe_version(tool, raw)


def probe_version(tool, raw):
    try:
        line = raw.decode("ascii").strip()
    except UnicodeDecodeError as exc:
        raise Refusal("invalid_version") from exc
    if tool == "lms" and re.fullmatch(r"CLI commit: [0-9a-f]{7,40}", line):
        return None
    patterns = {
        "claude": rf"({VERSION}) \(Claude Code\)",
        "codex": rf"codex-cli ({VERSION})",
        "grok": rf"grok ({VERSION})(?: \([0-9a-f]+\))?(?: \[[a-z]+\])?",
        "devin": rf"devin ({VERSION})(?: \([0-9a-f]+\))?",
        # Without a matching server, the binary's own version is on a second line.
        "ollama": rf"(?:(?:.*\n)?Warning: client|ollama) version is ({VERSION})",
        "lms": rf"(?:lms )?({VERSION})",
    }
    match = re.fullmatch(patterns.get(tool, r"(\S+)"), line)
    require(match)
    return version(tool, match[1])


@dataclass(frozen=True)
class Install:
    tool: str
    current: str | None
    manager: str
    path: Path
    prefix: Path | None = None
    receipt: str | None = None

    @property
    def app(self):
        return self.path.suffix == ".app"

    @property
    def package(self):
        return APPS[self.tool][3] if self.app else TOOLS[self.tool]


def brew_version(tool, raw):
    # Some casks store a separate numeric build or a release hash after a comma.
    require(isinstance(raw, str) and re.fullmatch(r"[0-9a-f.+-]{1,48}(?:,[0-9a-f]{1,64})?", raw))
    label, _, build = raw.partition(",")
    if tool == "lm-studio" and build:
        label += "+" + build
    return version(tool, label)


def bundle_info(path, tool):
    try:
        contents = path / "Contents"
        require(not contents.is_symlink())
        info = plistlib.loads(bounded(contents / "Info.plist"))
    except Exception as exc:
        raise Refusal("invalid_metadata") from exc
    require(isinstance(info, dict), "invalid_metadata")
    require(info.get("CFBundleIdentifier") == APPS[tool][1])
    return info, version(tool, info.get("CFBundleShortVersionString"))


def cask_receipt(tool, markers, current):
    # LM Studio's cask updates itself, so Homebrew can keep an older receipt
    # or a leftover version folder after the app has already moved on.
    if tool != "lm-studio":
        markers = list(islice(markers, 2))
        require(len(markers) == 1 and not markers[0].is_symlink(), "manager_version_mismatch")
        return markers[0].name
    matching = []
    labels = []
    for marker in markers:
        require(not marker.is_symlink(), "manager_version_mismatch")
        try:
            label = brew_version(tool, marker.name)
        except Refusal:
            raise Refusal("manager_version_mismatch") from None
        labels.append(label)
        if label == current:
            matching.append(marker.name)
    require(labels and len(matching) <= 1, "manager_version_mismatch")
    if matching:
        return matching[0]
    installed = number(current)
    require(all(installed > number(label) for label in labels), "manager_version_mismatch")
    return None


def mac_app(tool):
    title, _, _, token = APPS[tool]
    path = MAC_APPS / (title + ".app")
    try:
        mode = path.lstat().st_mode
    except FileNotFoundError:
        return None
    require(stat.S_ISDIR(mode))
    _, current = bundle_info(path, tool)
    if token:
        for prefix in BREW_ROOTS:
            folder = prefix / "Caskroom" / token
            try:
                mode = folder.lstat().st_mode
            except FileNotFoundError:
                continue
            require(not stat.S_ISLNK(mode), "manager_version_mismatch")
            if stat.S_ISDIR(mode):
                require(folder.resolve(strict=True) == folder, "manager_version_mismatch")
                # Let cask_receipt reject links even when their targets are gone.
                markers = (
                    p for p in folder.iterdir()
                    if not p.name.startswith(".") and (p.is_symlink() or p.is_dir())
                )
                receipt = cask_receipt(tool, markers, current)
                if receipt:
                    return Install(tool, current, "homebrew-cask", path, prefix, receipt)
    return Install(tool, current, "app", path)


def downloaded(install):
    """The newer version that an app's own updater has ready, and since when.
    The app shows "Restart to update" then, and the new one goes in once it ends."""
    bundle = APPS[install.tool][1]
    caches = HOME / "Library/Caches"
    order = caches / (bundle + ".ShipIt") / "ShipItState.plist"
    sparkle = caches / bundle / "org.sparkle-project.Sparkle/Installation"
    # Sparkle unpacks the app. Squirrel also writes down which one it replaces.
    apps = []
    with suppress(Exception):
        require(sparkle.resolve(strict=True) == sparkle)
        apps.extend((app, app.parent, sparkle) for app in sparkle.glob("*/*/*.app"))
    with suppress(Exception):
        require(order.parent.resolve(strict=True) == order.parent)
        raw = bounded(order)
        said = decode(raw) if raw.lstrip().startswith(b"{") else plistlib.loads(raw)
        require(isinstance(said, dict))
        values = said.get("updateBundleURL"), said.get("targetBundleURL")
        require(all(isinstance(value, str) for value in values))
        urls = list(map(urlsplit, values))
        require(all(url.scheme == "file" and url.netloc.lower() in ("", "localhost") for url in urls))
        app, goal = (Path(unquote(url.path)) for url in urls)
        if (
            macos_key(str(goal)) == macos_key(str(install.path))
            and app.is_relative_to(order.parent)
            and ".." not in app.parts
            and app.resolve(strict=True).is_relative_to(order.parent)
        ):
            apps.append((app, order, order.parent))
    if not apps:
        return None
    ready = {}
    convert = cache(number)
    installed = None
    with suppress(Exception):
        installed = convert(install.current)
    for app, mark, root in apps:
        # What an earlier update left behind is not newer, and one that comes in can be half there.
        with suppress(Exception):
            require((app / "Contents/Info.plist").resolve(strict=True).is_relative_to(root))
            _, new = bundle_info(app, install.tool)
            newer = convert(new)
            if installed is not None and newer > installed:
                ready.setdefault((newer, new), []).append(mark)
    # An update can disappear. Among copies of the same version, keep the latest.
    for key in sorted(ready, reverse=True):
        stamps = []
        for mark in ready[key]:
            with suppress(Exception):
                stamps.append(int(mark.stat().st_mtime))
        if stamps:
            return key[1], max(stamps)
    return None


def https_feed(url, suffix=""):
    if not isinstance(url, str) or len(url) > 512 or re.search(r"[\x00-\x20\x7f]", url):
        return None
    try:
        parts = urlsplit(url)
        port = parts.port
    except ValueError:
        return None
    if (
        parts.scheme != "https"
        or not parts.hostname
        or parts.username
        or parts.password
        or port not in (None, 443)
        or parts.fragment
    ):
        return None
    path = parts.path or "/"
    if suffix and not path.endswith((".yml", ".yaml", ".json", ".xml")):
        path = path.rstrip("/") + suffix
    if parts.query:
        path += "?" + parts.query
    # http.client encodes the path and query as ASCII.
    return (parts.hostname, path) if path.isascii() else None


def yml_fields(raw):
    fields = {}
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        return fields
    for line in text.splitlines():
        key, sep, value = line.partition(":")
        if sep and not line.lstrip().startswith("#"):
            fields[key.strip()] = value.strip().strip("'\"")
    return fields


def named_feed(install):
    """The update feed this app names on disk, or None. No web pages."""
    root = install.path / "Contents"
    info, _ = bundle_info(install.path, install.tool)
    found = https_feed(info.get("SUFeedURL"))
    if found:
        return found
    if (root / "Resources").is_symlink():
        return None
    yml = root / "Resources/app-update.yml"
    if not yml.is_symlink() and yml.is_file():
        fields = yml_fields(bounded(yml))
        suffix = "/latest-mac.yml" if fields.get("provider", "generic") == "generic" else ""
        base = https_feed(fields.get("url"), suffix)
        if base:
            return base
    for product in (root / "Resources/app/product.json", root / "Resources/product.json"):
        if product.parent.is_symlink() or product.is_symlink() or not product.is_file():
            continue
        meta = decode(bounded(product))
        suffix = ""
        quality, commit = meta.get("quality"), meta.get("commit")
        if (
            isinstance(quality, str)
            and isinstance(commit, str)
            and re.fullmatch(r"[A-Za-z0-9._-]{1,32}", quality)
            and re.fullmatch(r"[0-9a-f]{7,64}", commit)
        ):
            arch = {"arm64": "darwin-arm64", "x86_64": "darwin"}.get(platform.machine())
            if arch:
                suffix = f"/api/update/{arch}/{quality}/{commit}"
        base = https_feed(meta.get("updateUrl"), suffix)
        if base:
            return base
    return None


def feed_version(tool, raw):
    require(raw, "invalid_metadata")
    raw = raw.removeprefix(b"\xef\xbb\xbf")
    start = raw.lstrip()[:32].lower()
    require(not start.startswith((b"<!doctype html", b"<html")), "invalid_metadata")
    found = []
    if start.startswith((b"{", b"[")):
        meta = decode(raw)
        found.extend(meta.get(key) for key in ("productVersion", "windsurfVersion", "shortVersion", "name", "version"))
    elif start.startswith(b"<"):
        try:
            tree = ElementTree.fromstring(raw)
        except (ElementTree.ParseError, LookupError, ValueError) as exc:
            raise Refusal("invalid_metadata") from exc
        sparkle = "{http://www.andymatuschak.org/xml-namespaces/sparkle}"
        root = tree.tag.rsplit("}", 1)[-1]
        require(root.lower() != "html", "invalid_metadata")
        if root == "rss":
            tree.attrib.pop("version", None)  # The RSS version describes the feed format.
        for node in tree.iter():
            found.append(node.attrib.get(sparkle + "shortVersionString") or node.attrib.get("shortVersionString"))
            found.append(node.attrib.get(sparkle + "version") or node.attrib.get("version"))
            if node.tag.rsplit("}", 1)[-1] in {"shortVersionString", "version"}:
                found.append(node.text)
    else:
        fields = yml_fields(raw)
        found.extend(fields.get(key) for key in ("productVersion", "version"))

    def versions():
        labels = (value.strip() for value in found if isinstance(value, str))
        for value in dict.fromkeys(labels):
            with suppress(Refusal):
                yield version(tool, value)

    newest = max(versions(), key=number, default=None)
    require(newest, "invalid_metadata")
    return newest


def feed_release(install):
    named = named_feed(install)
    if not named:
        return None
    raw = online(read_feed, *named)
    if raw is None:
        return install.current
    return feed_version(install.tool, raw)


# Seconds without a key or a pointer before a quiet restart. The same wait as Quit uses.
REST = 300
PROCESS_AGE_MINUTES = 15
# What Quit in the menu of an app does. macOS asks nobody for a permission, and an app
# with something that is not saved can stay open. A person may have come back meanwhile.
QUIT = """ObjC.import('AppKit'); ObjC.import('CoreGraphics')
function run([id, now]) {
  const all = $.NSRunningApplication.runningApplicationsWithBundleIdentifier(id)
  if (Number(all.count) === 0) return 'open_app_before_retry'
  if (Number(all.count) !== 1) return 'close_extra_instances_before_retry'
  const front = $.NSWorkspace.sharedWorkspace.frontmostApplication, app = all.objectAtIndex(0)
  if (!now) {
    if ($.CGEventSourceSecondsSinceLastEventType(0, 0xFFFFFFFF) < 300) return 'person_at_work'
    if (!front.isNil() && ObjC.unwrap(front.bundleIdentifier) === id) return 'app_in_front'
  }
  app.terminate()
  return String(app.processIdentifier)
}"""
# Over SSH the program is not on that person's desktop. Ask whether the apps can be
# seen, and never quit from this look.
LOOK = """ObjC.import('AppKit')
function run([id, now]) {
  const all = $.NSRunningApplication.runningApplicationsWithBundleIdentifier(id)
  if (Number(all.count) === 0) return 'open_app_before_retry'
  if (Number(all.count) !== 1) return 'close_extra_instances_before_retry'
  const front = $.NSWorkspace.sharedWorkspace.frontmostApplication
  if (!now && !front.isNil() && ObjC.unwrap(front.bundleIdentifier) === id) return 'app_in_front'
  return 'ready'
}"""


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def macos_key(value):
    return value.lower() if value.isascii() else unicodedata.normalize("NFD", value).casefold()


def path_key(value, platform_name=None):
    value = os.path.normcase(os.path.normpath(value))
    if platform_name is None:
        platform_name = PLATFORM
    if platform_name != "macos":
        return value
    return macos_key(value)


def over_ssh():
    """Whether this process reached the computer through SSH."""
    return any(os.environ.get(key) for key in ("SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"))


def hid_idle(cwd):
    """Seconds since a key or pointer, from the HID system. None if it cannot be read.

    SSH can read this without sitting on the desktop. CoreGraphics idle time can
    look like a long rest from an SSH session that never saw a key, so it is not
    used here.
    """
    try:
        raw = command(["/usr/sbin/ioreg", "-c", "IOHIDSystem", "-d", "4"], cwd)
        found = re.search(
            rb'^[ \t|]*(?:"HIDIdleTime"|HIDIdleTime)[ \t]*=[ \t]*(\d+)[ \t]*$', raw, re.MULTILINE
        )
        require(found, "idle_unknown")
        return int(found.group(1)) / 1_000_000_000
    except Exception:
        return None


def desktop_ready(install, cwd, now):
    """Whether this session can see the app. Does not end it."""
    words = ["/usr/bin/osascript", "-l", "JavaScript", "-e", LOOK, APPS[install.tool][1]]
    try:
        said = command([*words, "now"] if now else words, cwd, timeout=30).decode().strip()
    except Exception:
        return "desktop_unseen"
    return said


def quiet(install, cwd, now):
    """Refuse while something works in an app. Whatever works there starts a program now
    and then. In an app that rests, the same ones run for hours."""
    root = path_key(str(install.path))
    prefix = root.rstrip(os.sep) + os.sep
    rows = {}
    children = {}

    @cache
    def in_app(image):
        norm = path_key(image)
        return norm == root or norm.startswith(prefix)

    @cache
    def is_young(age):
        # ps reports [[days-]hours:]minutes:seconds.
        elapsed = re.fullmatch(r"(?:(?:([0-9]{1,9})-)?([0-9]{1,2}):)?([0-9]{1,2}):([0-9]{2})", age)
        require(elapsed, "process_state_unavailable")
        days, hours, minutes, seconds = map(int, elapsed.groups("0"))
        require(hours < 24 and minutes < 60 and seconds < 60, "process_state_unavailable")
        return not days and not hours and minutes < PROCESS_AGE_MINUTES

    for line in command(["/bin/ps", "-ww", "-axo", "pid=,ppid=,etime=,comm="], cwd).splitlines():
        fields = line.decode("utf-8", "replace").split(None, 3)
        require(len(fields) == 4, "process_state_unavailable")
        pid, parent, age, image = fields
        require(pid.isdecimal() and parent.isdecimal(), "process_state_unavailable")
        young, own = is_young(age), in_app(image)
        pid_num, parent_num = int(pid), int(parent)
        require(pid_num not in rows, "process_state_unavailable")
        rows[pid_num] = young, own
        children.setdefault(parent_num, []).append(pid_num)
    inside = {pid for pid in children.get(1, ()) if rows[pid][1]}
    # --now skips used_elsewhere, so trace app processes started by a shell too.
    if now and inside:
        inside.update(pid for pid, (_, own) in rows.items() if own)
    queue = list(inside)
    for pid in queue:
        for child in children.get(pid, ()):
            if child not in inside:
                inside.add(child)
                queue.append(child)
    require(os.getpid() not in inside, "asked_from_inside")
    if not now:
        require(not any(own and pid not in inside for pid, (_, own) in rows.items()), "used_elsewhere")
        require(not any(rows[pid][0] for pid in inside), "busy_inside")
    # Even --now needs the app's process tree to rule out a request from inside.
    require(inside, "process_state_unavailable")


def restart(install, target, now):
    """End an app that has its update ready, let the update in and open the app again."""
    asked, observed = False, install
    try:
        with tempfile.TemporaryDirectory(prefix="spool-restart-") as scratch:
            cwd = Path(scratch)
            require(not os.environ.get("DISABLE_UPDATES"), "updates_disabled")
            remote = over_ssh()
            if remote and not now:
                idle = hid_idle(cwd)
                # Nobody here can see when the person last typed. Leave the app.
                # The Spool on that computer can restart it from its own desktop.
                require(idle is not None, "idle_unknown")
                require(idle >= REST, "person_at_work")
            quiet(install, cwd, now)
            retry_reasons = {
                "open_app_before_retry",
                "close_extra_instances_before_retry",
                "app_in_front",
            }
            if remote:
                seen = desktop_ready(install, cwd, now)
                require(seen not in retry_reasons, seen)
                require(seen == "ready", "desktop_unseen")
            # The app or its download can change while we check for activity.
            observed = mac_app(install.tool)
            ready = downloaded(observed) if observed == install else None
            if not ready or ready[0] != target:
                return report("blocked", "plan_changed", observed, ready[0] if ready else None)
            plist = install.path / "Contents/Info.plist"
            stamp = None
            with suppress(OSError):
                item = plist.lstat()
                stamp = item.st_dev, item.st_ino, item.st_size, item.st_mtime_ns
            words = ["/usr/bin/osascript", "-l", "JavaScript", "-e", QUIT, APPS[install.tool][1]]
            asked = True
            said = command(
                [*words, "now"] if now or remote else words, cwd, timeout=30
            ).decode().strip()
            if said in retry_reasons or said == "person_at_work":
                asked = False
                raise Refusal(said)
            require(said.isdecimal(), "restart_failed")
            deadline = time.monotonic() + PATIENCE / 3
            while alive(int(said)):
                require(time.monotonic() < deadline, "app_stays_open")
                time.sleep(0.2)
            deadline = time.monotonic() + PATIENCE
            while observed == install:
                # The app can be gone for a moment.
                overdue = time.monotonic() > deadline
                with suppress(Exception):
                    item = plist.lstat()
                    marker = item.st_dev, item.st_ino, item.st_size, item.st_mtime_ns
                    if overdue or marker != stamp:
                        observed = mac_app(install.tool) or observed
                        stamp = marker
                if overdue or observed != install:
                    break
                time.sleep(0.5)
            # What is there now has to be by the same maker, even if it reads as before.
            # If not, it stays closed.
            require(
                observed != install or mac_app(install.tool) == install,
                "restart_brought_nothing",
            )
            verify(observed, cwd)
            require(
                observed == install
                or (observed.current == target and observed.manager == install.manager),
                "update_unconfirmed",
            )
            command(["/usr/bin/open", "-g", install.path], cwd)
            require(observed != install, "restart_brought_nothing")
            return report("updated", "verified", observed, target)
    except Exception as exc:
        reason = str(exc) if isinstance(exc, Refusal) else "restart_failed"
        return report("failed" if asked else "available", reason, observed, target)


def own_npm_install(tool, exe):
    """What npm put in a folder of this person, as with nvm, fnm or a prefix they chose. Only the
    package itself can say that npm did."""
    bin = exe.parent.resolve(strict=True)
    require(bin.name == "bin" and bin.is_relative_to(HOME.resolve()), "unrecognized_path")
    try:
        install = npm_install(tool, bin.parent, bin / exe.name)
    except (OSError, Refusal):
        raise Refusal("unrecognized_path") from None
    # mise and asdf keep each version in a folder of its name, and look there for that version.
    require(bin.parent.name != install.current, "managed_installation")
    return install


def npm_modules(prefix):
    return prefix / ("node_modules" if PLATFORM == "windows" else "lib/node_modules")


def npm_answers(tool, node, prefix, cwd, timeout=8):
    """The version that the program itself reports, or nothing if it does not start."""
    package, script = NPM[tool]
    try:
        argv = [node, npm_modules(prefix) / package / script, "--version"]
        return probe_version(tool, command(argv, cwd, timeout=timeout))
    except Refusal as exc:
        if str(exc) == "command_failed":
            return None
        raise


def npm_broken(install, cwd):
    """What npm put here does not start. A slow start, or no Node.js to try it with, proves nothing."""
    try:
        node, _ = npm_programs(install.prefix)
    except (OSError, Refusal):
        return False
    try:
        observed = npm_answers(install.tool, node, install.prefix, cwd)
    except (OSError, FutureTimeout, subprocess.TimeoutExpired):
        return False
    require(observed in (None, install.current))
    return observed is None


def npm_install(tool, root, launcher):
    package, suffix = NPM[tool]
    base = npm_modules(root) / package
    script = base / suffix
    require(base.resolve() == base and script.is_file() and script.resolve() == script)
    if PLATFORM != "windows":
        require(launcher.resolve() == script)
    else:
        shim = bounded(launcher).decode("utf-8").replace("\\", "/")
        require(f"node_modules/{package}/{suffix}" in shim)
    meta = decode(bounded(base / "package.json"))
    require(meta.get("name") == package and meta.get("bin", {}).get(tool) == suffix)
    return Install(tool, version(tool, meta.get("version")), "npm", launcher, root)


def grok_layout(exe, real):
    # Official install.sh and unified/install.sh keep the binary in ~/.grok
    # and put grok on PATH at ~/.grok/bin, ~/.local/bin or /usr/local/bin.
    home = HOME / ".grok"
    launchers = {HOME / ".local/bin", home / "bin"}
    if PLATFORM != "windows":
        launchers.add(Path("/usr/local/bin"))
    require(exe.parent in launchers, "unrecognized_path")
    if real.parent == home / "bin":
        match = re.fullmatch(rf"grok-({VERSION})(?:\.exe)?", real.name)
        require(match, "unrecognized_path")
        return match[1]
    require(real.parent == home / "downloads", "unrecognized_path")
    match = re.fullmatch(
        rf"(?:grok-(?:({VERSION})-)?|agent-host-({VERSION})-){PLATFORM}-(?:aarch64|x86_64)(?:\.exe)?",
        real.name,
    )
    require(match, "unrecognized_path")
    return match[1] or match[2]


def discover(tool, cwd):
    if PLATFORM == "macos" and tool in APPS:
        result = mac_app(tool)
        if result or tool != "ollama":
            return result
    if tool not in TOOLS:
        return desktop_package(tool, cwd)
    name = "cursor-agent" if tool == "cursor-cli" else tool
    windows = PLATFORM == "windows"
    local = HOME / ".local/bin"
    prefixes = (*BREW_ROOTS, Path("/usr"))
    bins = [local, *(root / "bin" for root in prefixes), HOME / ".lmstudio/bin", HOME / ".grok/bin"]
    if windows:
        bins = [local, HOME / "AppData/Roaming/npm"]
    # Match the active installation. Never execute an unfamiliar PATH entry.
    active = shutil.which(name)
    if active:
        exe = Path(active)
    else:
        suffix = ".cmd" if windows and tool in NPM else ".exe" if windows else ""
        exe = next((p / (name + suffix) for p in bins if (p / (name + suffix)).is_file()), None)
    if exe is None:
        return None
    require(exe.is_absolute() and exe.is_file(), "unrecognized_path")
    if exe.parent not in bins:
        require(not windows and tool in NPM, "unrecognized_path")
        return own_npm_install(tool, exe)
    real = exe.resolve(strict=True)
    if windows and tool in NPM and exe.parent == bins[1]:
        require(exe.name.lower() == name + ".cmd" and not exe.is_symlink())
        return npm_install(tool, exe.parent, exe)
    if not windows:
        found = brew_install(tool, name, exe, real)
        if found:
            return found
        if tool in NPM:
            return npm_install(tool, exe.parent.parent, exe)
    if tool == "claude" and exe.parent == local:
        versions = HOME / ".local/share/claude/versions"
        if real.parent == versions:
            current = version(tool, real.name.removesuffix(".exe"))
        else:
            # New native macOS builds sign a versioned application bundle.
            require(PLATFORM == "macos" and real.is_relative_to(versions / "bundles"))
            match = re.fullmatch(
                rf"({VERSION})@[0-9a-f]{{12}}\.[0-9a-f]{{8}}/claude\.app/Contents/MacOS/claude",
                real.relative_to(versions / "bundles").as_posix(),
            )
            require(match and (versions / match[1]).resolve(strict=True) == real)
            current = version(tool, match[1])
    elif tool == "grok":
        current = grok_layout(exe, real)
    elif tool == "cursor-cli" and real.parent.parent == HOME / ".local/share/cursor-agent/versions":
        require(real.name == "cursor-agent")
        return Install(tool, version(tool, real.parent.name), "native", exe)
    elif PLATFORM == "macos" and tool in {"agy", "devin", "lms"} and real == exe:
        current = None  # The path contains no version to check against the probe.
    else:
        raise Refusal("unrecognized_path")
    if PLATFORM == "macos":
        signed(real, *SIGNED[tool], cwd)
    observed = probed(tool, real, cwd)
    require(not current or current == observed)
    return Install(tool, observed, "native", exe)


def brew_install(tool, name, exe, real):
    # Homebrew identity is the resolved path under one prefix, not the launcher name.
    for prefix in BREW_ROOTS:
        if exe.parent != prefix / "bin" or not TOOLS[tool]:
            continue
        for folder, manager in (("Caskroom", "homebrew-cask"), ("Cellar", "homebrew-formula")):
            root = prefix / folder / TOOLS[tool]
            if not real.is_relative_to(root):
                continue
            parts = real.relative_to(root).parts
            require(len(parts) >= 2 and real.name == ("gemini.js" if tool == "gemini" else name))
            if folder == "Cellar":
                require(tool in {"gemini", "ollama"}, "unsupported_manager")
            return Install(tool, brew_version(tool, parts[0]), manager, exe, prefix, parts[0])
    return None


def desktop_package(tool, cwd):
    # Native desktop stores are advisory. Do not launch an app to discover it.
    if PLATFORM == "windows":
        import winreg

        title = APPS[tool][0]
        key = r"Software\Microsoft\Windows\CurrentVersion\Uninstall" + "\\" + title
        for hive in (winreg.HKEY_CURRENT_USER, winreg.HKEY_LOCAL_MACHINE):
            try:
                with winreg.OpenKey(hive, key) as app:
                    require(winreg.QueryValueEx(app, "DisplayName")[0] == title)
                    value = winreg.QueryValueEx(app, "DisplayVersion")[0]
                    return Install(tool, version(tool, value), "system", Path(title))
            except FileNotFoundError:
                continue
    elif PLATFORM == "linux":
        deb = {
            "chrome": "google-chrome-stable",
            "cursor": "cursor",
            "lm-studio": "lm-studio",
            "claude-desktop": "claude-desktop",
        }.get(tool)
        if deb and Path("/usr/bin/dpkg-query").is_file():
            try:
                raw = command(["/usr/bin/dpkg-query", "-W", "-f=${db:Status-Status} ${Version}", deb], cwd)
            except Refusal:
                return None
            if raw.startswith(b"installed "):
                value = raw.split()[1].decode("ascii").split("-")[0]
                return Install(tool, version(tool, value), "system", Path(deb))
    return None


def catalog(install):
    token = install.package
    formula = install.manager == "homebrew-formula"
    kind, key, tap = ("formula", "name", "homebrew/core") if formula else ("cask", "token", "homebrew/cask")
    meta = decode(public("formulae.brew.sh", f"/api/{kind}/{token}.json"))
    require(meta.get(key) == token and meta.get("tap") == tap)
    require(not any(meta.get(k) for k in ("disabled", "deprecated", "pinned")), "unsupported_package")
    if formula:
        versions = meta.get("versions")
        require(
            isinstance(versions, dict) and isinstance(versions.get("stable"), str),
            "invalid_metadata",
        )
    else:
        require(isinstance(meta.get("version"), str), "invalid_metadata")
    return meta


def claude_channel():
    """The channel that this person chose in Claude Code itself."""
    folder = os.environ.get("CLAUDE_CONFIG_DIR") or HOME / ".claude"
    try:
        # Many keep this file elsewhere, with a link here.
        chosen = decode(bounded((Path(folder) / "settings.json").resolve(strict=True)))
    except (OSError, ValueError, Refusal):
        return "latest"
    return "stable" if chosen.get("autoUpdatesChannel") == "stable" else "latest"


def release(install, channel, cwd):
    tool = install.tool
    if install.manager == "system":
        # A Windows or Debian application need not share the macOS build
        # number, publisher schedule or update mechanism.
        return None
    if tool == "claude" and install.manager == "native":
        channel = channel or claude_channel()
        value = public("downloads.claude.ai", "/claude-code-releases/" + channel)
        return version(tool, value.decode("ascii", "replace").strip())
    if tool == "grok" and install.manager == "native":
        raw = command([install.path, "--no-auto-update", "update", "--check", "--json"], cwd, timeout=12)
        info = decode(raw, allow_empty_error=True)
        require(
            info.get("installer") == "internal" and info.get("channel") == "stable", "unsupported_channel"
        )
        target = version(tool, info.get("latestVersion"))
        require(
            info.get("currentVersion") == install.current
            and info.get("updateAvailable") is (number(target) > number(install.current))
        )
        return target
    if install.manager == "npm":
        name, suffix = NPM[tool]
        meta = decode(public("registry.npmjs.org", "/" + name.replace("/", "%2f") + "/latest"))
        require(meta.get("name") == name and meta.get("bin", {}).get(tool) == suffix)
        return version(tool, meta.get("version"))
    if install.package is None:
        # Devin and Cursor have no catalog entry. Only a feed the app names.
        return feed_release(install) if install.app and PLATFORM == "macos" else None
    meta = catalog(install)
    if install.manager == "homebrew-formula":
        return version(tool, meta["versions"]["stable"])
    target = brew_version(tool, meta["version"])
    if native_package(install) and number(target) > number(install.current):
        package_source(install, target, meta)
    return target


def windows_images():
    # tasklist exposes only basenames. The same CLI can also ship embedded
    # inside a desktop app, so compare the actual executable image paths.
    import ctypes as c
    from ctypes import wintypes as win

    kernel = c.WinDLL("kernel32")
    kernel.OpenProcess.restype = win.HANDLE
    ids = (win.DWORD * 32768)()
    size = win.DWORD()
    require(
        kernel.K32EnumProcesses(ids, c.sizeof(ids), c.byref(size)) and 0 < size.value < c.sizeof(ids),
        "process_state_unavailable",
    )
    image = c.create_unicode_buffer(32768)
    for pid in ids[: size.value // c.sizeof(win.DWORD)]:
        handle = win.HANDLE(kernel.OpenProcess(0x1000, False, pid))  # QUERY_LIMITED_INFORMATION
        if handle:
            try:
                length = win.DWORD(len(image))
                if kernel.QueryFullProcessImageNameW(handle, 0, image, c.byref(length)):
                    yield image.value
            finally:
                kernel.CloseHandle(handle)


def node_script(words, resolve=os.path.realpath):
    """The program that Node.js runs, from the words after `node`. Only that one is kept."""
    words = iter(words)
    for word in words:
        if word in {"-r", "--require", "--import", "--loader", "--experimental-loader", "-C", "--conditions"}:
            next(words, None)
        elif word == "-" or word.partition("=")[0] in {"-e", "--eval", "-p", "--print", "-pe"}:
            # Inline code and scripts read from stdin have no script path.
            return []
        elif not word.startswith("-"):
            return [resolve(word)] if os.path.isabs(word) else []
    return []


def proc_words(file):
    # Linux separates arguments with NUL. A word can span several reads.
    parts = []
    # A short script path can precede a long prompt. Split only the first block.
    size, first = 4096, 256
    sizes = iter((first, size - first))
    while block := file.read(next(sizes, size)):
        start = 0
        while (end := block.find(b"\0", start)) >= 0:
            parts.append(block[start:end])
            yield b"".join(parts)
            parts.clear()
            start = end + 1
        parts.append(block[start:])
    yield b"".join(parts)


def process_images(cwd):
    # Never request the environment, and arguments only of Node.js, whose processes all have
    # the same image. Both can contain private input.
    if PLATFORM == "windows":
        return list(windows_images())

    @cache
    def is_node(image):
        return os.path.basename(image) == "node"

    # A launcher may point elsewhere on the next scan.
    resolve = cache(os.path.realpath)
    if PLATFORM == "linux" and (PROC / "self/exe").exists():
        images = []
        for path in PROC.glob("[0-9]*/exe"):
            try:
                images.append(os.readlink(path).removesuffix(" (deleted)"))
            except (FileNotFoundError, PermissionError, ProcessLookupError):
                continue
            if is_node(images[-1]):
                try:
                    with path.with_name("cmdline").open("rb", buffering=0) as file:
                        words = proc_words(file)
                        next(words, None)  # Skip Node itself.
                        images.extend(node_script(map(os.fsdecode, words), resolve))
                except (FileNotFoundError, ProcessLookupError):
                    continue
                except OSError as exc:
                    raise Refusal("process_state_unavailable") from exc
        return images
    raw = command(["/bin/ps", "-ww", "-axo", "pid=,comm="], cwd)
    rows = [line.split(None, 1) for line in raw.decode("utf-8", "replace").splitlines()]
    require(all(len(row) == 2 and row[0].isdecimal() for row in rows), "process_state_unavailable")
    images = [image for _, image in rows]
    nodes = [pid for pid, image in rows if is_node(image.strip())]
    if nodes:
        try:
            raw = command(["/bin/ps", "-ww", "-o", "pid=,args=", "-p", ",".join(nodes)], cwd)
        except Refusal:
            raw = b""
        # ps can omit processes that ended between scans, or fail if all ended.
        missing = set(nodes)
        for line in raw.decode("utf-8", "replace").splitlines():
            # A long prompt can follow the script. Split only the words we need.
            words = (match[0] for match in re.finditer(r"\S+", line))
            pid = next(words, None)
            if pid in missing and next(words, None) is not None:  # Skip Node itself.
                missing.remove(pid)
                images.extend(node_script(words, resolve))
        require(not any(alive(int(pid)) for pid in missing), "process_state_unavailable")
    return images


def process_keys(cwd):
    unique = dict.fromkeys(image.strip() for image in process_images(cwd))
    keys = {}
    for image in unique:
        norm = path_key(image)
        if norm not in keys:
            # Keep the whole path for ShipIt and split relative names once for all tools.
            keys[norm] = None if os.path.isabs(norm) else norm.rsplit(os.sep, 1)[-1]
    return keys


def shared_scan():
    # Tools checked together can share one process list. An update never uses
    # it: apply takes a fresh list immediately before each change.
    lock = Lock()
    scans = []

    def scan(cwd):
        with lock:
            if not scans:
                scans.append(background(process_keys, cwd))
        return scans[0].result()

    return scan


def ensure_stopped(install, cwd, scan=None):
    paths = [install.path, install.path.resolve()]
    if install.tool == "cursor-cli":
        # An update replaces both launchers, so a session under either name counts.
        paths.append(install.path.with_name("agent"))
    aliases = {path.name.removesuffix(".cmd") for path in paths}
    roots = []
    if install.app:
        roots.append(install.path)
        aliases.add(APPS[install.tool][0])
        if install.tool == "lm-studio":
            aliases.update(("lms", "llmster"))
        if install.tool == "claude-duet":
            aliases.add("Aibo")
        for title in tuple(aliases):
            aliases.update({title + " Helper", title + " Helper (Renderer)", title + " Helper (GPU)"})
    elif install.manager == "native":
        # Updaters can prune older versions even though PATH now points
        # elsewhere. Include signed macOS .app bundles nested here.
        roots.extend(
            {
                "claude": [HOME / ".local/share/claude/versions"],
                "grok": [HOME / ".grok/bin", HOME / ".grok/downloads"],
                "cursor-cli": [HOME / ".local/share/cursor-agent/versions"],
            }.get(install.tool, [])
        )
    elif install.manager == "npm":
        roots.append(npm_modules(install.prefix) / NPM[install.tool][0])
    elif install.manager.startswith("homebrew-"):
        kind = "Caskroom" if install.manager == "homebrew-cask" else "Cellar"
        roots.append(install.prefix / kind / install.package)
    sep = os.sep
    exact = {path_key(str(path)) for path in (*paths, *roots)}
    prefixes = tuple(path_key(str(root)).rstrip(sep) + sep for root in roots)
    shipit = path_key(APPS[install.tool][1] + ".ShipIt") if install.app else None
    aliases = {path_key(alias) for alias in aliases}
    images = (scan or process_keys)(cwd)
    require(images, "process_state_unavailable")
    for norm, title in images.items():
        # When only a process title is available, err on the side of waiting.
        # A complete path outside these roots belongs to a separate install.
        if title is None:
            busy = norm in exact or norm.startswith(prefixes)
        else:
            busy = title in aliases
        if shipit and shipit in norm and shipit in norm.split(sep):
            busy = True
        require(not busy, "process_running")


def npm_programs(prefix):
    """Node.js and the npm that comes with it. A prefix somebody chose has neither, so there the
    npm that they use serves."""
    if PLATFORM == "windows":
        root = Path(os.environ["ProgramFiles"]) / "nodejs"
        return root / "node.exe", root / "node_modules/npm/bin/npm-cli.js"
    active = None if (prefix / "bin/npm").exists() else shutil.which("npm")
    root = Path(active).parent.resolve(strict=True).parent if active else prefix
    require((root / "bin/npm").exists(), "npm_not_found")
    npm = (root / "bin/npm").resolve(strict=True)
    require(npm.is_relative_to(root) and npm.parts[-4:] == ("node_modules", "npm", "bin", "npm-cli.js"))
    return root / "bin/node", npm


def npm_ready(install):
    """Node.js and an npm that can update this. What stands in the way does not go by itself, so
    a look says it already, and nothing waits or loads for an update that cannot come."""
    package, _ = NPM[install.tool]
    node, npm = npm_programs(install.prefix)
    require(node.is_file() and node.resolve().is_relative_to(node.parent.parent))
    meta = decode(bounded(npm.parent.parent / "package.json"))
    require(meta.get("name") == "npm" and meta.get("bin", {}).get("npm") == "bin/npm-cli.js")
    # Since npm 11 the plan includes absolute paths for every change. A summary
    # containing just counters cannot establish that global siblings survive.
    require(number(version("npm", meta.get("version")))[0] >= 11, "npm_too_old")
    # npm moves the old version aside, and writes the new one and its launcher in its place.
    base = npm_modules(install.prefix) / package
    folders = (base, base.parent, install.path.parent)
    require(all(os.access(folder, os.W_OK | os.X_OK) for folder in folders), "not_writable")
    return node, npm


def npm_command(install, target, cwd):
    package, _ = NPM[install.tool]
    prefix = install.prefix
    node, npm = npm_ready(install)
    modules = npm_modules(prefix)
    argv = [
        node,
        npm,
        "install",
        "--global",
        "--prefix",
        prefix,
        "--ignore-scripts",
        "--no-audit",
        "--no-fund",
        "--no-update-notifier",
        "--fetch-retries=1",
        "--fetch-timeout=20000",
        "--userconfig",
        cwd / "user.npmrc",
        "--globalconfig",
        cwd / "system.npmrc",
        "--registry=https://registry.npmjs.org/",
        "--json",
        f"{package}@{target}",
    ]
    raw = command([*argv, "--dry-run"], cwd, timeout=40)
    # npm prints human-readable change rows before the JSON on some releases.
    preview, mark, body = raw.partition(b"{")
    plan = decode(mark + body)
    validate_npm_plan(plan, modules / package, package, install.current, target)
    if preview.strip():
        lines = [
            f"{label} {row['name']} {row['version']}" for label in ("add", "remove") for row in plan[label]
        ]
        lines.extend(
            f"change {row['from']['name']} {row['from']['version']} => {row['to']['version']}"
            for row in plan["change"]
        )
        require(sorted(preview.decode().strip().splitlines()) == sorted(lines), "unexpected_package")
    return argv, {}


def npm_load(tool, argv, target, cwd):
    """Load all that this command needs, beside what is installed, and start it there. npm moves
    the old version aside before it downloads the new one, so a slow line would leave none. It
    also calls it done when the part for this system did not come."""
    stage, cache = cwd / "stage", ["--cache", cwd / "npm"]
    stage.mkdir()
    at = argv.index("--prefix") + 1
    command([*argv[:at], stage, *argv[at + 1 :], *cache], cwd, timeout=LOADING, mutate=True)
    # The first start of a large program can take a while.
    said = npm_answers(tool, argv[0], stage, cwd, timeout=30)
    require(said == target, "new_version_does_not_start")
    shutil.rmtree(stage, ignore_errors=True)
    return [*argv, *cache, "--prefer-offline"]


def validate_npm_plan(plan, root, package, current, target):
    counts = {"add": "added", "remove": "removed", "change": "changed"}
    require(set(plan) <= {*counts, *counts.values(), "audited", "funding"}, "unsupported_plan")

    modules = root / "node_modules"
    depth = len(modules.parts)

    def location(row):
        path = Path(row["path"])
        parts = path.parts
        if path != root:
            # Only the ancestor at the depth of node_modules can match.
            levels = len(parts) - depth
            require(levels > 0 and path.parents[levels - 1] == modules, "unexpected_package")
        require(
            path.is_absolute() and ".." not in parts and path.resolve() == path, "unexpected_package"
        )
        return path

    matched = 0
    for label, count_key in counts.items():
        rows, count = plan.get(label), plan.get(count_key)
        require(isinstance(rows, list) and type(count) is int and len(rows) == count, "unsupported_plan")
        for item in rows:
            if label == "change":
                old, new = item["from"], item["to"]
                path = location(old)
                if new["path"] != old["path"]:
                    require(path == location(new), "unexpected_package")
                if path == root:
                    require(
                        old["name"] == new["name"] == package
                        and old["version"] == current
                        and new["version"] == target,
                        "plan_changed",
                    )
                    matched += 1
            else:
                require(location(item) != root, "unexpected_package")
    require(matched == 1, "plan_changed")


def validate_cask(install, cask, target):
    require(cask.get("token") == install.package and cask.get("tap") == "homebrew/cask")
    require(brew_version(install.tool, cask["version"]) == target, "plan_changed")
    require(cask.get("installed") == install.receipt, "plan_changed")
    checksum = cask.get("sha256")
    require(isinstance(checksum, str) and re.fullmatch("[a-f0-9]{64}", checksum), "unpinned_package")
    require(set(cask.get("depends_on", {})) <= {"arch", "macos"}, "unexpected_package")
    found = 0
    allowed = {"app", "binary", "target", "zap", "uninstall"}
    for item in cask["artifacts"]:
        require(set(item) <= allowed, "unsupported_plan")
        if "uninstall" in item:
            require(install.app, "unsupported_plan")
            bundle = APPS[install.tool][1]
            for action in item["uninstall"]:
                require(set(action) == {"quit"}, "unsupported_plan")
                ids = action["quit"]
                ids = [ids] if isinstance(ids, str) else ids
                require(ids and set(ids) <= {bundle, bundle + ".helper"}, "unexpected_package")
        if "app" in item:
            require(install.app and item.get("target") == str(install.path), "unexpected_package")
            found += 1
        if "binary" in item:
            require(
                not install.app
                and item.get("target")
                in {
                    str(install.path),
                    "$HOMEBREW_PREFIX/bin/" + install.path.name,
                },
                "unexpected_package",
            )
            found += 1
    require(found == 1, "unsupported_plan")


def brew_command(install, target, cwd):
    cask = install.manager == "homebrew-cask"
    kind = "--cask" if cask else "--formula"
    token = install.package
    brew = install.prefix / "bin/brew"
    require(brew.is_file() and brew.resolve().is_relative_to(install.prefix))
    env = {
        "HOMEBREW_NO_AUTO_UPDATE": "1",
        "HOMEBREW_NO_ANALYTICS": "1",
        "HOMEBREW_NO_COLOR": "1",
        "HOMEBREW_NO_INSTALL_CLEANUP": "1",
        "HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK": "1",
        "HOMEBREW_NO_ENV_HINTS": "1",
        "HOMEBREW_CACHE": str(cwd / "brew-cache"),
        "NONINTERACTIVE": "1",
    }
    reported = command([brew, "--version"], cwd, env=env)
    require(re.match(rb"Homebrew [5-7]\.", reported), "unsupported_manager")
    listing = decode(command([brew, "info", "--json=v2", kind, token], cwd, env=env, timeout=25))
    key = "casks" if cask else "formulae"
    require(
        len(listing[key]) == 1 and not listing.get("formulae" if cask else "casks"), "unexpected_package"
    )
    item = listing[key][0]
    require(not any(item.get(k) for k in ("pinned", "disabled", "deprecated")), "unsupported_package")
    if cask:
        validate_cask(install, item, target)
        raw_target = item["version"]
    else:
        require(item.get("name") == token and item.get("tap") == "homebrew/core")
        require(item["versions"]["stable"] == target and not item.get("revision"), "plan_changed")
        require(install.current in {row.get("version") for row in item["installed"]}, "plan_changed")
        raw_target = target
    argv = [brew, "upgrade", kind, token]
    summary = command([*argv, "--dry-run"], cwd, env=env, timeout=30, include_errors=True).decode("utf-8")
    validate_brew_plan(summary, token, install.receipt, raw_target)
    return argv, env


def validate_brew_plan(summary, name, old, target):
    lines = [line.strip() for line in summary.splitlines() if line.strip()]
    require(
        len(lines) == 2
        and re.fullmatch(
            r"(?:==> )?Would upgrade 1 (?:requested )?outdated (?:package|formula|cask):?", lines[0]
        )
        and re.fullmatch(
            re.escape(f"{name} {old} -> {target}") + r"(?: +\([0-9.]+ ?[kMGT]?B\))?", lines[1]
        ),
        "unexpected_package",
    )


# Native macOS releases use vendor artifacts. Homebrew supplies an independent
# version and checksum only. Never execute a downloaded installer or install a
# missing tool, change managers, or launch a desktop app.
NATIVE_APPS = {"claude-desktop": "Claude.app", "claude-duet": "Aibo.app", "grok-bot": "Grok Bot.app"}


def native_package(install):
    return PLATFORM == "macos" and (
        (install.manager == "native" and install.tool == "cursor-cli")
        or (install.manager == "app" and install.tool in NATIVE_APPS)
    )


def check_macos_minimum(minimum):
    require(isinstance(minimum, str), "unsupported_platform")
    require(re.fullmatch(r"[0-9]{1,2}(?:\.[0-9]{1,3}){0,2}", minimum), "unsupported_platform")
    require(number(platform.mac_ver()[0]) >= number(minimum), "unsupported_platform")


def package_source(install, target, meta):
    require(
        native_package(install) and brew_version(install.tool, meta["version"]) == target, "plan_changed"
    )
    arch = {"arm64": "arm64", "x86_64": "x64"}.get(platform.machine())
    require(arch, "unsupported_platform")
    requirements = meta.get("depends_on", {})
    require(isinstance(requirements, dict) and set(requirements) <= {"arch", "macos"}, "unsupported_package")
    if "macos" in requirements:
        minimum = requirements["macos"]
        require(
            isinstance(minimum, dict)
            and set(minimum) == {">="}
            and isinstance(minimum[">="], list)
            and len(minimum[">="]) == 1,
            "unsupported_platform",
        )
        check_macos_minimum(minimum[">="][0])
    host = "downloads.cursor.com"
    suffix = meta["version"].partition(",")[2]
    if install.tool == "cursor-cli":
        path = f"/lab/{target}/darwin/{arch}/agent-cli-package.tar.gz"
    elif install.tool == "grok-bot":
        extra = "_x64" if arch == "x64" else ""
        path = f"/sand/stable/darwin-{arch}/{target}/Grok_Bot_{target}{extra}.dmg"
    elif install.tool == "claude-desktop":
        host = "downloads.claude.ai"
        require(re.fullmatch("[0-9a-f]{40}", suffix), "unsupported_package")
        path = f"/releases/darwin/universal/{target}/Claude-{suffix}.zip"
    else:
        host = "downloads.claude.ai"
        require(arch == "arm64" and re.fullmatch("[0-9]{1,18}", suffix), "unsupported_platform")
        path = f"/claude-duet/mac/builds/{suffix}/AiboMac-{target}.zip"
    # Intel casks can expose per-OS checksums. Only one unambiguous digest
    # for the exact same first-party URL and release is accepted.
    hashes = {
        entry.get("sha256")
        for entry in [meta, *meta.get("variations", {}).values()]
        if entry.get("url") == f"https://{host}{path}"
        and entry.get("version", meta["version"]) == meta["version"]
    }
    require(len(hashes) == 1, "unsupported_package")
    checksum = hashes.pop()
    require(isinstance(checksum, str) and re.fullmatch("[0-9a-f]{64}", checksum), "unpinned_package")
    return host, path, checksum


def fetch_package(source, output, deadline):
    host, path, expected = source
    if path.endswith(".tar.gz"):
        publisher = public(host, path + ".sha256").decode("ascii", "replace").strip()
        require(publisher == f"{expected}  agent-cli-package.tar.gz", "checksum_mismatch")
    with closing(http.client.HTTPSConnection(host, timeout=15, context=trust())) as conn:
        response = get(conn, path)
        header = response.getheader("Content-Length", "")
        require(isinstance(header, str) and re.fullmatch("[0-9]{1,12}", header), "unsupported_package")
        length = int(header)
        require(0 < length <= MAX_ARCHIVE, "unsupported_package")
        digest = hashlib.sha256()
        written = 0
        with output.open("xb") as package:
            while written < length:
                require(time.monotonic() < deadline, "preflight_timeout")
                block = online(response.read, min(LIMIT, length - written))
                require(block, "release_unavailable")
                digest.update(block)
                package.write(block)
                written += len(block)
        require(digest.hexdigest() == expected, "checksum_mismatch")


def current_user(path, *, directory=False):
    info = path.lstat()
    require(info.st_uid == os.getuid() and not info.st_mode & 0o022, "permissions_mismatch")
    require(stat.S_ISDIR(info.st_mode) if directory else stat.S_ISREG(info.st_mode) and info.st_nlink == 1)
    require(path.resolve(strict=True) == path, "unrecognized_path")
    return info


def cursor_files(root):
    current_user(root, directory=True)
    for file in ["package.json", "node", "index.js", "cursor-agent"]:
        current_user(root / file)
    require(decode(bounded(root / "package.json")).get("name") == "@anysphere/agent-cli-runtime")
    require(os.access(root / "node", os.X_OK) and os.access(root / "cursor-agent", os.X_OK))


def cursor_links(install):
    local = HOME / ".local"
    versions = local / "share/cursor-agent/versions"
    active = versions / install.current
    for base in [local, local / "bin", local / "share", versions.parent, versions]:
        current_user(base, directory=True)
    cursor_files(active)
    links = [local / "bin" / name for name in ("cursor-agent", "agent")]
    require(install.path == links[0] and versions.stat().st_dev == links[0].parent.stat().st_dev)
    for link in links:
        try:
            info = link.lstat()
            require(stat.S_ISLNK(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.getuid())
            require(link.resolve(strict=True) == active / "cursor-agent", "launcher_mismatch")
        except FileNotFoundError as exc:
            raise Refusal("launcher_mismatch") from exc
    return links


def extract_cursor(archive, staged):
    # Extract only ordinary files under the vendor's single package directory.
    # Never apply member-supplied owners, special modes or link targets.
    with tarfile.open(archive, "r|gz") as bundle:
        total = 0
        folders = set()

        def directory(path):
            if path not in folders:
                path.mkdir(parents=True, exist_ok=True)
                folders.add(path)
                for parent in path.parents:
                    if parent in folders:
                        break  # Its parents are already recorded too.
                    folders.add(parent)

        # tarfile keeps headers even in stream mode. We read by item and reject links.
        for count, item in enumerate(iter(bundle.next, None)):
            bundle.members.clear()
            parts = item.name.split("/")
            require(
                count < 20_000
                and (item.isfile() or item.isdir())
                and parts[0] == "dist-package"
                and all(p not in ("", ".", "..") for p in parts)
                and not item.sparse,
                "unsupported_package",
            )
            file = staged.joinpath(*parts[1:])
            total += item.size
            require(0 <= item.size <= total <= MAX_INSTALL, "unsupported_package")
            if item.isdir():
                directory(file)
                file.chmod(0o755)
            else:
                directory(file.parent)
                with bundle.extractfile(item) as src, file.open("xb") as out:
                    shutil.copyfileobj(src, out, LIMIT)
                    require(out.tell() == item.size)
                file.chmod(0o755 if item.mode & 0o111 else 0o644)
    cursor_files(staged)


def mac_policy(install, cwd, *, allow_disabled=False):
    if not allow_disabled:
        require(not os.environ.get("DISABLE_UPDATES"), "updates_disabled")
    # Leave centrally managed software with IT. No profile payload or
    # application preferences are read.
    lines = command(["/usr/bin/profiles", "status", "-type", "enrollment"], cwd).splitlines()
    require(lines == [b"Enrolled via DEP: No", b"MDM enrollment: No"], "managed_installation")
    if install.app:
        app = install.path
        require(app == MAC_APPS / (APPS[install.tool][0] + ".app"))
        current_user(app, directory=True)
        parent = app.parent.stat()
        require(
            parent.st_uid in {0, os.getuid()}
            and not parent.st_mode & 0o002
            and os.access(app.parent, os.W_OK)
            and not os.path.lexists(app / "Contents/_MASReceipt"),
            "managed_installation",
        )
        require(
            not any(os.path.lexists(p / "Caskroom" / install.package) for p in BREW_ROOTS),
            "manager_version_mismatch",
        )
    else:
        cursor_links(install)


def validate_zip(archive, expected):
    import posixpath
    import zipfile

    # Preserve the vendor's framework symlinks with ditto. Validate every
    # target first and reject an archive that writes through one of its links.
    links = set()
    names = set()
    folder_key = cache(macos_key)
    total = 0
    with zipfile.ZipFile(archive) as z:
        for item in z.infolist():
            name = item.filename.rstrip("/")
            # macOS volumes usually ignore case and Unicode composition in names.
            if name.isascii():
                key = macos_key(name)
            else:
                # Unicode normalization cannot cross a slash.
                folder, slash, leaf = name.rpartition("/")
                key = folder_key(folder) + slash + macos_key(leaf)
            parts = name.split("/")
            total += item.file_size
            require(
                len(names) < 60_000
                and key not in names
                and total <= MAX_INSTALL
                and parts[0] == expected
                and all(p not in ("", ".", "..") for p in parts),
                "unsupported_package",
            )
            names.add(key)
            mode = item.external_attr >> 16
            if stat.S_ISLNK(mode):
                require(item.file_size < 4096, "unsupported_package")
                try:
                    dest = z.read(item).decode("utf-8")
                except UnicodeDecodeError as exc:
                    raise Refusal("unsupported_package") from exc
                joined = posixpath.normpath(posixpath.join(posixpath.dirname(name), dest))
                require(dest and joined.startswith(expected + "/") and "\0" not in dest, "unsupported_package")
                # A ".." after a name can follow another link, unlike the text above.
                climbs = dest.split("/").count("..")
                require(
                    not climbs or posixpath.normpath(dest).split("/").count("..") == climbs,
                    "unsupported_package",
                )
                links.add(key)
            else:
                require(stat.S_ISREG(mode) or stat.S_ISDIR(mode), "unsupported_package")
    if links:
        checked = set()
        for name in names:
            parent = name
            while "/" in parent:
                parent = parent.rsplit("/", 1)[0]
                if parent in checked:
                    break
                require(parent not in links, "unsupported_package")
                checked.add(parent)


def stage_app(install, archive, stage, cwd):
    name = NATIVE_APPS[install.tool]
    result = stage / name
    if install.tool != "grok-bot":
        validate_zip(archive, name)
        command(["/usr/bin/ditto", "-x", "-k", archive, stage], cwd, timeout=55, package_files=True)
    else:
        # Use a fresh private mount point. Never open Finder or launch the
        # enclosed app. On failure leave a busy mount alone for user review.
        mount = stage / "volume"
        mount.mkdir()
        image = "/usr/bin/hdiutil"
        try:
            info = command(
                [
                    image,
                    "attach",
                    "-plist",
                    "-readonly",
                    "-nobrowse",
                    "-noautoopen",
                    "-mountpoint",
                    mount,
                    archive,
                ],
                cwd,
                timeout=40,
            )
            volumes = [
                e["mount-point"] for e in plistlib.loads(info)["system-entities"] if "mount-point" in e
            ]
            require(volumes == [str(mount)] and mount.is_mount(), "unexpected_volume")
            source = mount / name
            require(not source.is_symlink() and source.is_dir())
            command(["/usr/bin/ditto", source, result], cwd, timeout=55, package_files=True)
        finally:
            if mount.is_mount():
                command([image, "detach", mount], cwd, timeout=18)
    return result


def check_bundle(path, tool, target, cwd):
    current_user(path, directory=True)
    info, current = bundle_info(path, tool)
    require(current == target)
    program = info.get("CFBundleExecutable")
    require(
        isinstance(program, str)
        and re.fullmatch(r"[A-Za-z0-9 _.-]+", program)
        and program not in {".", ".."},
        "invalid_metadata",
    )
    executable = path / "Contents/MacOS" / program
    require(not executable.parent.is_symlink(), "unrecognized_path")
    current_user(executable)
    require(os.access(executable, os.X_OK), "permissions_mismatch")
    signed(path, *APPS[tool][1:3], cwd)
    command(["/usr/bin/codesign", "--verify", "--deep", "--strict", path], cwd, timeout=25)
    # A first Gatekeeper assessment of a universal app can take over 25s
    # on a low-power Mac. Keep the assessment mandatory and bounded.
    try:
        command(["/usr/sbin/spctl", "--assess", "--type", "execute", path], cwd, timeout=75)
    except (FutureTimeout, subprocess.TimeoutExpired) as exc:
        raise Refusal("preflight_timeout") from exc
    archs = command(["/usr/bin/lipo", "-archs", executable], cwd).decode("ascii").split()
    require(platform.machine() in archs, "unsupported_platform")
    if "LSMinimumSystemVersion" in info:
        check_macos_minimum(info["LSMinimumSystemVersion"])


def rename_macos(src, dst, *, swap):
    # Darwin RENAME_SWAP exchanges both entries atomically. RENAME_EXCL
    # publishes a new version directory only if it is still absent.
    import ctypes as c

    rename = c.CDLL(None, use_errno=True).renamex_np
    rename.argtypes = [c.c_char_p, c.c_char_p, c.c_uint]
    rename.restype = c.c_int
    require(rename(os.fsencode(src), os.fsencode(dst), 2 if swap else 4) == 0, "rename_failed")


def fingerprint(path):
    item = path.lstat()
    return item.st_dev, item.st_ino, item.st_uid, item.st_gid, item.st_mode


def replacement(install, target, archive, stage, cwd):
    if install.app:
        app = stage_app(install, archive, stage, cwd)
        check_bundle(app, install.tool, target, cwd)
        require(fingerprint(app)[2:] == fingerprint(install.path)[2:], "permissions_mismatch")
        return [(app, install.path)], None
    fresh = stage / "package"
    destination = HOME / ".local/share/cursor-agent/versions" / target
    require(not os.path.lexists(destination), "version_exists")
    extract_cursor(archive, fresh)
    links = []
    for entry in cursor_links(install):
        staged = stage / entry.name
        staged.symlink_to(destination / "cursor-agent")
        if hasattr(os, "lchmod"):
            os.lchmod(staged, stat.S_IMODE(entry.lstat().st_mode))
        require(fingerprint(entry)[2:] == fingerprint(staged)[2:], "permissions_mismatch")
        links.append((staged, entry))
    return links, (fresh, destination)


def transaction(install, target, swaps, payload, identity, cwd):
    # Every previous entry stays in the private staging directory until
    # identity, version and ownership of the replacement are confirmed.
    moved = []
    published = None
    try:
        original = [(src, dst, fingerprint(src), fingerprint(dst)) for src, dst in swaps]
        require([old for _, _, _, old in original] == identity, "plan_changed")
        if payload:
            staged, location = payload
            token = fingerprint(staged)
            rename_macos(staged, location, swap=False)
            published = (location, staged, token)
        for src, dst, fresh, old in original:
            require(fingerprint(dst) == old and fingerprint(src) == fresh, "plan_changed")
            rename_macos(src, dst, swap=True)
            moved.append((src, dst, fresh, old))
            require(fingerprint(src) == old and fingerprint(dst) == fresh, "plan_changed")
        observed = discover(install.tool, cwd)
        require(observed == Install(install.tool, target, install.manager, install.path))
        if install.app:
            check_bundle(observed.path, install.tool, target, cwd)
        else:
            cursor_links(observed)
            require(probed(install.tool, observed.path, cwd) == target)
        require(
            all(fingerprint(dst) == fresh and fingerprint(src) == old for src, dst, fresh, old in moved)
        )
        return report("updated", "verified", observed, target), True
    except Exception as exc:
        if not moved and not published:
            # The installation is untouched, so the stage holds nothing to recover.
            reason = str(exc) if isinstance(exc, Refusal) else "preflight_failed"
            return report("blocked", reason, install, target), True
        try:
            ensure_stopped(install, cwd)
            for src, dst, fresh, old in reversed(moved):
                require(fingerprint(src) == old and fingerprint(dst) == fresh, "plan_changed")
                rename_macos(src, dst, swap=True)
                require(fingerprint(dst) == old)
            if published:
                location, staged, token = published
                require(fingerprint(location) == token)
                rename_macos(location, staged, swap=False)
            require(discover(install.tool, cwd) == install)
            verify(install, cwd)
            return report("failed", "restored_previous", install, target), True
        except Exception:
            return report("failed", "recovery_required", None, target), False


def prepare_directory_group(stage, marker, target_group):
    # On macOS a new directory in /Applications inherits the admin group.
    # Set only the newly created 0700 staging directory to the original
    # app's group via an open descriptor. Never alter the installed app.
    if marker[3] == target_group:
        return
    require(target_group in {os.getgid(), *os.getgroups()}, "permissions_mismatch")
    fd = os.open(stage, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        info = os.fstat(fd)
        require((info.st_dev, info.st_ino, info.st_uid, info.st_gid, info.st_mode) == marker
                and info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == 0o700, "plan_changed")
        os.fchown(fd, -1, target_group)
        require(fingerprint(stage) == (*marker[:3], target_group, marker[4]), "permissions_mismatch")
    finally:
        os.close(fd)


def apply_package(install, target, cwd):
    validate_pair(install, target)
    require(target != install.current, "plan_changed")
    mac_policy(install, cwd)
    source = package_source(install, target, catalog(install))
    before = [install.path] if install.app else cursor_links(install)
    identity = [fingerprint(path) for path in before]
    deadline = time.monotonic() + 380
    stage = install.path.parent / (".spool-recovery-" + install.tool)
    require(not os.path.lexists(stage), "recovery_required")
    require(shutil.disk_usage(stage.parent).free > MAX_INSTALL + MAX_ARCHIVE, "insufficient_space")
    archive = cwd / "package"
    fetch_package(source, archive, deadline - (245 if install.app else 145))
    stage.mkdir(mode=0o700)
    marker = fingerprint(stage)
    cleanup = True
    try:
        if install.app:
            prepare_directory_group(stage, marker, identity[0][3])
            marker = fingerprint(stage)
        swaps, payload = replacement(install, target, archive, stage, cwd)
        require(time.monotonic() + (125 if install.app else 65) < deadline, "preflight_timeout")
        require(package_source(install, target, catalog(install)) == source, "plan_changed")
        require(discover(install.tool, cwd) == install, "plan_changed")
        mac_policy(install, cwd)
        verify(install, cwd)
        require([fingerprint(path) for path in before] == identity, "plan_changed")
        ensure_stopped(install, cwd)
        require(fingerprint(stage) == marker, "plan_changed")
        cleanup = False
        result, cleanup = transaction(install, target, swaps, payload, identity, cwd)
        return result
    finally:
        if (
            cleanup
            and stage.is_dir()
            and fingerprint(stage) == marker
            and not (stage / "volume").is_mount()
        ):
            shutil.rmtree(stage, ignore_errors=True)


def supported(install):
    if native_package(install) or install.manager == "npm":
        return True
    if install.manager in ("homebrew-cask", "homebrew-formula"):
        return install.tool != "grok" and not (install.app and install.tool in {"chrome", "ollama"})
    return install.manager == "native" and install.tool in {"claude", "grok"}


def validate_pair(install, target):
    if install.receipt:
        require(brew_version(install.tool, install.receipt) == install.current, "manager_version_mismatch")
    current, target_number = number(install.current), number(target)
    major = {"claude": 2, "grok": 1, "codex": 0, "gemini": 0}.get(install.tool)
    require(major is None or current[0] == target_number[0] == major, "unsupported_major")
    require(target_number >= current, "installed_newer")
    require(target == install.current or target_number > current, "ambiguous_version")


def prepare(install, target, cwd):
    require(supported(install), "unsupported_manager")
    validate_pair(install, target)
    require(not os.environ.get("DISABLE_UPDATES"), "updates_disabled")
    require(number(target) > number(install.current), "plan_changed")
    if install.manager == "npm":
        return npm_command(install, target, cwd)
    if install.manager.startswith("homebrew-"):
        return brew_command(install, target, cwd)
    env = {"HOME": str(HOME)}
    if PLATFORM == "windows":
        env["USERPROFILE"] = str(HOME)
    if install.tool == "claude":
        return [install.path, "install", target], env
    require(install.tool == "grok")
    return [install.path, "--no-auto-update", "update", "--version", target], env


def verify(install, cwd):
    if install.app:
        _, identifier, team, _ = APPS[install.tool]
        try:
            signed(install.path, identifier, team, cwd)
        except Refusal:
            raise Refusal("signature_mismatch") from None
    elif native_package(install):
        cursor_links(install)
    elif install.manager == "npm" and (PLATFORM == "windows" or not (install.prefix / "bin/node").exists()):
        node, _ = npm_programs(install.prefix)
        package, bin_path = NPM[install.tool]
        script = npm_modules(install.prefix) / package / bin_path
        raw = command([node, script, "--version"], cwd)
        require(probe_version(install.tool, raw) == install.current)
    elif install.manager != "native":
        if (
            PLATFORM == "macos"
            and install.manager == "homebrew-cask"
            and install.tool in {"claude", "codex", "devin"}
        ):
            signed(install.path.resolve(strict=True), *SIGNED[install.tool], cwd)
        require(probed(install.tool, install.path, cwd) == install.current)


def report(state, detail, install=None, target=None, since=None):
    row = {
        "current": install.current if install else None,
        "available": target,
        "manager": install.manager if install else ("none" if state == "missing" else "unknown"),
        "state": state,
        "detail": detail,
    }
    return {**row, "since": since} if since else row


# What only a person can change.
BY_HAND = {
    "unsupported_package", "managed_installation", "unsupported_platform",
    "npm_not_found", "npm_too_old", "not_writable",
}


def inspect(tool, args, scan):
    install = None
    target = None
    try:
        with tempfile.TemporaryDirectory(prefix="spool-upkeep-") as scratch:
            cwd = Path(scratch)
            install = discover(tool, cwd)
            if not install:
                return None, report("missing", "not_found")
            if not install.current:
                detail = "update_lms_with_lm_studio" if tool == "lms" else "version_not_reported"
                return install, report("manual", detail, install)
            ready = downloaded(install) if install.app and install.manager == "app" else None
            if (ready or args.check or args.apply) and native_package(install):
                stage = install.path.parent / (".spool-recovery-" + install.tool)
                require(not os.path.lexists(stage), "recovery_required")
            if ready:
                try:
                    ensure_stopped(install, cwd, scan)
                except Refusal as exc:
                    require(str(exc) == "process_running", str(exc))
                    planned = args.expect_current, args.expect_available
                    require(planned in ((None, None), (install.current, ready[0])), "plan_changed")
                    return install, report("available", "restart_to_update", install, *ready)
            if not args.check and not args.apply:
                return install, report("installed", "inventory", install)
            target = release(install, args.claude_channel, cwd)
            if not target:
                return install, report("manual", "use_app_updater", install)
            if args.expect_available and target != args.expect_available:
                raise Refusal("plan_changed")
            validate_pair(install, target)
            if target == install.current:
                if args.apply:
                    verify(install, cwd)
                elif install.manager == "npm" and npm_broken(install, cwd):
                    return install, report("failed", "does_not_start", install, target)
                return install, report("current", "matches_release", install, target)
            if args.expect_current and install.current != args.expect_current:
                raise Refusal("plan_changed")
            if not supported(install):
                return install, report("manual", "use_vendor_updater", install, target)
            if install.manager == "npm":
                npm_ready(install)
            # A stopped app with a download already passed this check on the same list.
            if not ready:
                ensure_stopped(install, cwd, scan)
            if native_package(install):
                mac_policy(install, cwd, allow_disabled=not args.apply)
                if install.app:
                    verify(install, cwd)
            return install, report("available", "newer_release", install, target)
    except Refusal as exc:
        if str(exc) in BY_HAND:
            return install, report("manual", str(exc), install, target)
        state = "running" if str(exc) == "process_running" else "blocked"
        return install, report(state, str(exc), install, target)
    except Exception:
        return install, report("unknown", "check_failed", install, target)


def apply(install, target):
    changed = False
    observed = install
    deadline = time.monotonic() + 170
    try:
        with tempfile.TemporaryDirectory(prefix="spool-upgrade-") as scratch:
            cwd = Path(scratch)
            ensure_stopped(install, cwd)
            if install.manager != "native":
                require(discover(install.tool, cwd) == install, "plan_changed")
            # The new version repairs one that does not start.
            if install.manager != "npm" or not npm_broken(install, cwd):
                verify(install, cwd)
            if native_package(install):
                return apply_package(install, target, cwd)
            argv, env = prepare(install, target, cwd)
            if install.manager == "npm":
                began = time.monotonic()
                argv = npm_load(install.tool, argv, target, cwd)
                deadline += time.monotonic() - began
            require(discover(install.tool, cwd) == install, "plan_changed")
            ensure_stopped(install, cwd)
            remaining = deadline - time.monotonic()
            require(remaining >= 45, "preflight_timeout")
            changed = True
            # Some native installers replace the binary before a final step
            # fails. Always verify the installation and never replay the write.
            observed = None
            error = None
            try:
                shared = install.manager == "npm" and install.prefix in (*BREW_ROOTS, Path("/usr"))
                # Homebrew and the updaters of the makers load the new version in this step.
                limit = min(115, remaining) + (0 if install.manager == "npm" else LOADING)
                command(argv, cwd, env=env, timeout=limit, mutate=True, package_files=shared)
            except Exception as exc:
                error = exc
            observed = discover(install.tool, cwd)
            require(
                observed
                and observed.manager == install.manager
                and observed.current == target
                and observed.path == install.path
                and observed.prefix == install.prefix
            )
            if observed.app:
                # Homebrew can replace the app before updating its receipt.
                validate_pair(observed, target)
            verify(observed, cwd)
            if observed.tool == "grok":
                require(release(observed, "stable", cwd) == target)
            if error:
                require(isinstance(error, Refusal) and str(error) == "command_failed")
                return report("updated", "verified_after_nonzero", observed, target)
            return report("updated", "verified", observed, target)
    except Exception as exc:
        if changed:
            return report("failed", "update_unconfirmed", observed, target)
        if isinstance(exc, Refusal):
            reason = str(exc)
        elif isinstance(exc, (FutureTimeout, subprocess.TimeoutExpired)):
            reason = "preflight_timeout"
        else:
            reason = "preflight_failed"
        # A version that does not start is not loaded a second time.
        states = {"process_running": "running", "new_version_does_not_start": "failed"}
        return report(states.get(reason, "blocked"), reason, install, target)


class Parser(argparse.ArgumentParser):
    def refuse(self, problem):
        self.exit(2, f"Nothing was updated. {problem}\n")

    def error(self, message):
        if message.startswith("argument --tool: invalid choice:"):
            problem = "The --tool value is not one of the supported tool names."
        elif message.startswith("argument --claude-channel: invalid choice:"):
            problem = "The --claude-channel value is neither latest nor stable."
        elif message.startswith("unrecognized arguments:"):
            problem = "An option or positional value is not part of this command."
        elif message.startswith("argument --"):
            option, _, reason = message.removeprefix("argument ").partition(": ")
            if reason == "expected one argument":
                problem = f"The {option} option is missing its value. Add a value or remove the option."
            elif reason.startswith("ignored explicit argument "):
                problem = f"The {option} option takes no value. Include it for true or omit it for false."
            else:
                problem = "An option is missing its value or has an unexpected value."
        else:
            problem = "The command line is incomplete or inconsistent."
        self.refuse(f"{problem} Run with --help for valid options and tool names.")


def parse(argv):
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--check", action="store_true", help="Read release metadata")
    parser.add_argument(
        "--tool", choices=NAMES, action="append", help="Select a tool. Repeat to check several."
    )
    parser.add_argument(
        "--apply",
        action="store_true",
        help=(
            "Update one named installation. For insufficient_space, free up space on the volume "
            "that holds the app or launcher. Retry when it has more than "
            f"{(MAX_INSTALL + MAX_ARCHIVE) // (1024 * 1024)} MiB free."
        ),
    )
    parser.add_argument(
        "--now",
        action="store_true",
        help=(
            "Let --apply restart a Mac app while it is in use. "
            f"For person_at_work, retry after {REST // 60} minutes "
            "without keyboard or pointer input. "
            "For app_in_front, switch to another app and leave the Mac idle "
            f"for {REST // 60} minutes before retrying. "
            "For used_elsewhere, a program from the app bundle is running separately. "
            "Wait for that program to finish before retrying. "
            "For busy_inside, the app or one of its subprocesses started recently. "
            f"Retry when all have run for at least {PROCESS_AGE_MINUTES} minutes. "
            "If upkeep cannot read idle time (idle_unknown) or see the app (desktop_unseen) "
            "over SSH, retry from a terminal on the Mac's desktop. "
            "For app_stays_open, the app did not quit in time. Save your work and quit the app normally. "
            "Run --check without --apply before retrying. "
            "Even with --now, upkeep will not quit the app that launched it. "
            "For asked_from_inside, retry from a terminal outside the app."
        ),
    )
    parser.add_argument(
        "--expect-current", help="Require this installed version from --check before --apply"
    )
    parser.add_argument(
        "--expect-available", help="Require this target version from --check before --apply"
    )
    parser.add_argument(
        "--claude-channel",
        choices=("latest", "stable"),
        help="Native Claude Code release channel (default: the one in its settings, or else latest)",
    )
    args = parser.parse_args(argv)
    if args.apply and len(args.tool or []) != 1:
        parser.refuse("Use --apply with exactly one --tool, such as --apply --tool codex.")
    if args.now and not args.apply:
        parser.refuse("Use --now together with --apply and one --tool.")
    if args.expect_current is not None or args.expect_available is not None:
        if not args.apply or args.expect_current is None or args.expect_available is None:
            parser.refuse(
                "Use --expect-current and --expect-available together with --apply. "
                "Copy both versions from --check."
            )
        for flag, value in (
            ("--expect-current", args.expect_current),
            ("--expect-available", args.expect_available),
        ):
            try:
                version(args.tool[0], value)
            except Refusal:
                parser.refuse(
                    f"The {flag} value is not a valid version for this tool. "
                    "Copy the version from --check."
                )
    return args


def main(argv=None):
    args = parse(argv)
    selected = tuple(dict.fromkeys(args.tool or NAMES))
    scan = shared_scan()
    tasks = {tool: background(inspect, tool, args, scan) for tool in selected}
    done, _ = wait(tasks.values(), timeout=34)
    tools = {}
    for tool, task in tasks.items():
        if task not in done or task.exception():
            result = report("unknown", "check_incomplete")
        else:
            install, result = task.result()
            if args.apply and result["detail"] == "restart_to_update":
                result = restart(install, result["available"], args.now)
            elif args.apply and result["state"] == "available":
                result = apply(install, result["available"])
        tools[tool] = result
    print(
        json.dumps(
            dict(version=1, observed_at=int(time.time()), platform=PLATFORM, tools=tools),
            separators=(",", ":"),
        )
    )


if __name__ == "__main__":
    main()
