"""Launch a freshly extracted Spool desktop only on an ephemeral GitHub-hosted runner.

Run after tests/desktop_bundle.py. The window must belong to the child and
remain visible for two seconds. This checks startup, not rendered contents.
Linux requires xvfb, xauth, x11-utils, dbus-daemon and procps. Active desktops
and pre-existing Spool profiles are never closed, changed or reused.
"""

import argparse
from contextlib import contextmanager
import ctypes
import errno
import importlib.util
import os
from pathlib import Path
import re
import signal
import struct
import subprocess
import tempfile
import time

spec = importlib.util.spec_from_file_location("desktop_bundle", Path(__file__).with_name("desktop_bundle.py"))
bundle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bundle)

OS = {"deb": "Linux", "app": "macOS", "nsis": "Windows"}
QUIET = dict(stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def hosted(kind, env):
    if not (env.get("GITHUB_ACTIONS") == "true"
            and env.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and env.get("RUNNER_OS") == OS[kind]):
        raise RuntimeError("desktop smoke requires a fresh GitHub-hosted runner")
    location = Path(env.get("RUNNER_TEMP", ""))
    if not location.is_absolute() or not location.is_dir():
        raise RuntimeError("missing runner temporary directory")
    return location.resolve()


def require_clean(kind):
    # Only look for the exact process and known profile directories. Windows
    # known folders can be independent of APPDATA and LOCALAPPDATA overrides.
    if kind == "nsis":
        system = Path(os.environ["SystemRoot"]) / "System32"
        result = subprocess.run([system / "tasklist.exe", "/NH", "/FO", "CSV", "/FI",
                                 "IMAGENAME eq spool-desktop.exe"], timeout=10,
                                check=True, stdout=subprocess.PIPE, **QUIET)
        active = b'"spool-desktop.exe"' in result.stdout.lower()
        directories = [Path(os.environ[key]) for key in ("APPDATA", "LOCALAPPDATA")]
    else:
        status = subprocess.run(["/usr/bin/pgrep", "-x", "spool-desktop"], timeout=5,
                                stdout=subprocess.DEVNULL, **QUIET).returncode
        if status not in (0, 1):
            raise RuntimeError("could not check for an existing desktop")
        active = status == 0
        directories = []
        if kind == "app":
            library = Path.home() / "Library"
            directories = [library / "Application Support", library / "WebKit", library / "Caches"]
    if active:
        raise RuntimeError("refusing to launch alongside another Spool desktop")
    for directory in directories:
        for name in ("ai.ashlr.spool", "Spool"):
            try:
                (directory / name).lstat()
            except FileNotFoundError:
                continue
            raise RuntimeError("refusing to reuse an existing Spool profile")


def profile(kind, root):
    # Allowlist the environment. Do not pass CI credentials, browser debug
    # flags, existing D-Bus/display sessions, shell profiles or provider paths.
    env = {"PATH": "/usr/bin:/bin", "LANG": "en_US.UTF-8"}
    paths = {"HOME": "home", "TMPDIR": "tmp"}
    if kind == "deb":
        env.update(GDK_BACKEND="x11", LANG="C.UTF-8", LC_ALL="C.UTF-8")
        paths.update(XDG_DATA_HOME="data", XDG_CONFIG_HOME="config",
                     XDG_CACHE_HOME="cache", XDG_RUNTIME_DIR="runtime", XDG_STATE_HOME="state")
    elif kind == "nsis":
        env = {k: os.environ[k] for k in ("SystemRoot", "SystemDrive", "WINDIR",
               "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432") if k in os.environ}
        env["PATH"] = str(Path(env["SystemRoot"]) / "System32")
        # Where Windows 11 looks for them, whatever the variables say.
        paths.update(APPDATA="home/AppData/Roaming", LOCALAPPDATA="home/AppData/Local",
                     WEBVIEW2_USER_DATA_FOLDER="webview")
    for key, name in paths.items():
        path = root / name
        path.mkdir(mode=0o700, parents=True)
        env[key] = str(path)
    if kind == "nsis":
        env.update(TEMP=env["TMPDIR"], TMP=env["TMPDIR"], USERPROFILE=env["HOME"])
    return env


def x11_window(pid, query):
    tree = query("xwininfo", "-root", "-tree")
    for window in re.findall(r'^\s*(0x[0-9a-fA-F]+) "Spool":', tree, re.MULTILINE):
        owner = query("xprop", "-id", window, "_NET_WM_PID").strip()
        if owner != f"_NET_WM_PID(CARDINAL) = {pid}":
            continue
        info = query("xwininfo", "-id", window)
        width = re.search(r"Width: (\d+)", info)
        height = re.search(r"Height: (\d+)", info)
        if ("Map State: IsViewable" in info and width and height
                and int(width[1]) >= 790 and int(height[1]) >= 580):
            return window
    return None


class EngineOpen:
    """Observe the fresh sibling used for the webview's startup catalog request."""

    def __init__(self, engine):
        libc = ctypes.CDLL(None)
        self.fd = libc.inotify_init1(os.O_CLOEXEC | os.O_NONBLOCK)
        if self.fd < 0:
            raise RuntimeError("could not initialize package observer")
        if libc.inotify_add_watch(self.fd, os.fsencode(engine), 0x20) < 0:  # IN_OPEN
            os.close(self.fd)
            raise RuntimeError("could not watch bundled engine")
        self.seen = False

    def opened(self):
        if not self.seen:
            try:
                data = os.read(self.fd, 4096)
            except BlockingIOError:
                return False
            # A watch on one regular file produces events without a name.
            self.seen = any(mask & 0x20 for _, mask, _, _ in struct.iter_unpack("iIII", data))
        return self.seen

    def close(self):
        os.close(self.fd)


def windows_window(pid):
    from ctypes import wintypes as win

    user = ctypes.WinDLL("user32", use_last_error=True)
    callback = ctypes.WINFUNCTYPE(win.BOOL, win.HWND, win.LPARAM)
    user.EnumWindows.argtypes = [callback, win.LPARAM]
    user.GetWindowThreadProcessId.argtypes = [win.HWND, ctypes.POINTER(win.DWORD)]
    user.IsWindowVisible.argtypes = [win.HWND]
    user.IsIconic.argtypes = [win.HWND]
    user.GetWindowTextW.argtypes = [win.HWND, win.LPWSTR, ctypes.c_int]
    user.GetWindowRect.argtypes = [win.HWND, ctypes.POINTER(win.RECT)]
    found = []

    @callback
    def visit(handle, _):
        owner = win.DWORD()
        user.GetWindowThreadProcessId(handle, ctypes.byref(owner))
        if owner.value == pid and user.IsWindowVisible(handle) and not user.IsIconic(handle):
            title = ctypes.create_unicode_buffer(32)
            rect = win.RECT()
            if (user.GetWindowTextW(handle, title, len(title)) and title.value == "Spool"
                    and user.GetWindowRect(handle, ctypes.byref(rect))
                    and rect.right - rect.left >= 790 and rect.bottom - rect.top >= 580):
                found.append(handle)
        return True

    if not user.EnumWindows(visit, 0):
        raise ctypes.WinError(ctypes.get_last_error())
    return found[0] if found else None


# CoreGraphics exposes window bounds and owner without Accessibility, window
# titles, pixels, automation, private APIs or permission prompts.
MAC_PROBE = """
import Foundation
import CoreGraphics

let pid = Int(CommandLine.arguments[1])!
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                         kCGNullWindowID) as? [[String: Any]]
for window in windows ?? [] {
    guard window[kCGWindowOwnerPID as String] as? Int == pid,
          window[kCGWindowLayer as String] as? Int == 0,
          let bounds = window[kCGWindowBounds as String] as? [String: NSNumber],
          let width = bounds["Width"], width.intValue >= 790,
          let height = bounds["Height"], height.intValue >= 580,
          let number = window[kCGWindowNumber as String] as? Int else { continue }
    print(number)
    break
}
"""


def window_probe(kind, root, env):
    if kind == "nsis":
        return windows_window
    if kind == "app":
        probe = root / "window-probe"
        subprocess.run(["/usr/bin/xcrun", "swiftc", "-module-cache-path", root / "modules",
                        "-o", probe, "-"], input=MAC_PROBE.encode(), check=True,
                       timeout=90, cwd=root, env=env)

        def mac_window(pid):
            result = subprocess.run([probe, str(pid)], stdout=subprocess.PIPE, check=True,
                                    cwd=root, env=env, timeout=4, **QUIET)
            return result.stdout.strip() or None

        return mac_window

    def query(*args):
        result = subprocess.run(args, stdout=subprocess.PIPE, cwd=root,
                                env=env, timeout=4, **QUIET)
        return result.stdout.decode(errors="replace") if result.returncode == 0 else ""

    return lambda pid: x11_window(pid, query)


def wait_ready(proc, probe, observer=None):
    deadline = time.monotonic() + 40
    current = None
    since = None
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"desktop exited during startup ({proc.returncode})")
        window = probe(proc.pid)
        now = time.monotonic()
        if not window or (observer and not observer.opened()):
            current = None
        elif window != current:
            current, since = window, now
        elif now - since >= 2 and proc.poll() is None:
            return
        time.sleep(0.25)
    if observer and not observer.opened():
        raise RuntimeError("desktop did not open its bundled engine")
    raise RuntimeError("desktop did not sustain a visible main window")


def startup_error(log, limit=4000):
    # The release app has no console on Windows. A panic there is only visible
    # through this handle. The profile is synthetic, so its output is too.
    with log.open("rb") as output:
        output.seek(max(0, log.stat().st_size - limit))
        text = output.read().decode("utf-8", errors="replace").strip()
    return text or "no error output"


def launch(kind, root, desktop, engine, env):
    probe = window_probe(kind, root, env)
    require_clean(kind)
    monitor = EngineOpen(engine) if kind == "deb" else None
    log = root / "desktop-stderr.log"
    try:
        with log.open("wb", buffering=0) as errors:
            proc = subprocess.Popen([desktop], cwd=root, env=env, stdin=subprocess.DEVNULL,
                                    stdout=subprocess.DEVNULL, stderr=errors)
        try:
            wait_ready(proc, probe, monitor)
        except RuntimeError as error:
            raise RuntimeError(f"{error}\n{startup_error(log)}") from error
        finally:
            # Terminate only the Popen child, never by executable name or a
            # window handle which could already belong to a different process.
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=5)
    finally:
        if monitor:
            monitor.close()


@contextmanager
def scratch(parent):
    area = tempfile.TemporaryDirectory(dir=parent, prefix="spool-window-")
    try:
        yield Path(area.name)
    finally:
        # What the window started can live a moment longer than the window. WebView2 then
        # still holds files, WebKit on Linux still writes some. Never close other
        # processes or silently ignore leftover files.
        for attempt in range(21):
            try:
                area.cleanup()
                break
            except OSError as error:
                late = getattr(error, "winerror", None) in (5, 32, 145) or error.errno == errno.ENOTEMPTY
                if not late or attempt == 20:
                    raise
                time.sleep(0.25)


def packaged(kind, target, release):
    if release is not None:
        return release
    folder = bundle.NATIVE / "target"
    host = bundle.install.host("desktop")
    if target and host and target != host:
        folder = folder / target
    return folder / "release"


def smoke(kind, release, *, hosted_runner=False, target=None):
    if not hosted_runner:
        raise RuntimeError("pass --hosted-runner on an ephemeral GitHub-hosted runner")
    temp = hosted(kind, os.environ)
    target = bundle.native_target(kind, target)
    release = packaged(kind, target, release)
    require_clean(kind)
    with scratch(temp) as root:
        package = root / "package"
        package.mkdir()
        _, desktop, engine, _ = bundle.unpack(kind, release, package, target)
        env = profile(kind, root)
        if kind == "deb":
            # Run this same probe inside a new private X server and session bus.
            # Ubuntu's system Python needs no inherited library search paths.
            authority = root / "tmp/Xauthority"
            authority.touch(mode=0o600, exist_ok=False)
            command = [
                "/usr/bin/xvfb-run", "-a", "-f", authority, "-s", "-screen 0 1920x1080x24",
                "/usr/bin/dbus-run-session", "--", "/usr/bin/python3", "-I", "-S", "-B", "-c",
                "import runpy,sys; runpy.run_path(sys.argv[1])['linux_probe'](*sys.argv[2:])",
                Path(__file__).resolve(), desktop, engine,
            ]
            runner = subprocess.Popen(command, env=env, cwd=root, start_new_session=True,
                                      stdin=subprocess.DEVNULL)
            try:
                if runner.wait(timeout=80):
                    raise RuntimeError("private display or desktop smoke failed")
            except subprocess.TimeoutExpired:
                # The entire, newly created display session belongs to this test.
                os.killpg(runner.pid, signal.SIGKILL)
                runner.wait(timeout=5)
                raise
        else:
            launch(kind, root, desktop, engine, env)
    print(f"Verified a stable Spool window from the extracted {kind} package on {target}.")


def linux_probe(desktop, engine):
    root = Path.cwd()
    if (not os.environ.get("DISPLAY", "").startswith(":")
            or not os.environ.get("DBUS_SESSION_BUS_ADDRESS")
            or Path(os.environ.get("XAUTHORITY", "")) != root / "tmp/Xauthority"):
        raise RuntimeError("missing isolated X11 session")
    launch("deb", root, Path(desktop), Path(engine), dict(os.environ))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=tuple(OS))
    parser.add_argument("--hosted-runner", action="store_true", required=True)
    parser.add_argument("--target", choices=sorted(bundle.TARGETS))
    parser.add_argument("--release", type=Path)
    options = parser.parse_args()
    smoke(options.kind, options.release, hosted_runner=options.hosted_runner, target=options.target)
