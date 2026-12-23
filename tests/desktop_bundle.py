"""Unpack a native desktop build, exercise its sibling engine and stage only that package."""

import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import plistlib
import shlex
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "desktop" / "src-tauri"
# Python -I excludes repository paths. Load only the adjacent, archived
# installer so packaging and updates apply the same binary format checks.
spec = importlib.util.spec_from_file_location("spool_install", ROOT / "release/install.py")
install = importlib.util.module_from_spec(spec)
spec.loader.exec_module(install)
TARGETS = {**dict.fromkeys(install.MAC_CPU, "app"), **dict.fromkeys(install.DEB_ARCH, "deb"),
           **dict.fromkeys(install.WIN_CPU, "nsis")}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def run(*args):
    result = subprocess.run(args, stdin=subprocess.DEVNULL, capture_output=True, timeout=120)
    if result.returncode:
        raise RuntimeError(f"{args[0]} failed ({result.returncode}): {result.stderr[:800]!r}")
    return result.stdout


def single(paths, name):
    results = list(paths)
    require(len(results) == 1, f"expected one {name}, found {len(results)}")
    path = results[0]
    require(not path.is_symlink(), f"unexpected symlink for {name}")
    return path


def native_target(kind, target=None):
    actual = install.host("desktop")
    require(actual in TARGETS and TARGETS[actual] == kind, "run on a supported native package host")
    wanted = actual if target is None else target
    require(wanted in TARGETS and TARGETS[wanted] == kind, f"expected {wanted}, native host is {actual}")
    if wanted != actual:
        # Intel packages are opened on Apple silicon through Rosetta. The binary
        # check still requires Intel code, so an Apple silicon build cannot pass.
        require(kind == "app" and actual == install.MAC and wanted == install.MAC_INTEL,
                f"expected {wanted}, native host is {actual}")
    return wanted


def check_executable(path, target, *, nsis=False):
    require(path.is_file() and not path.is_symlink(), f"missing executable {path.name}")
    require(os.access(path, os.X_OK), f"missing execute permission on {path.name}")
    try:
        install.check_binary(path, target, nsis=nsis)
    except install.Stop as error:
        expected = "NSIS launcher" if nsis else target
        raise ValueError(f"wrong executable format or architecture for {path.name}, expected {expected}") from error


def macos(bundle, temp, config):
    # Round-trip the archive users download, including both execute bits.
    app = single((bundle / "macos").glob("*.app"), "macOS app")
    package = temp / "Spool.app.zip"
    run("ditto", "-c", "-k", "--keepParent", app, package)
    run("ditto", "-x", "-k", package, temp / "unpacked")
    contents = temp / "unpacked" / "Spool.app" / "Contents"
    # A linker can sign both executables without sealing the app resources.
    # Test the downloaded layout before running even the bundled engine.
    run("/usr/bin/codesign", "--verify", "--deep", "--strict", contents.parent)
    run("/usr/bin/codesign", "--verify", "--strict", contents / "MacOS/spool")
    with (contents / "Info.plist").open("rb") as info:
        plist = plistlib.load(info)
    require(plist["CFBundleIdentifier"] == config["identifier"], "unexpected app identifier")
    require(plist["CFBundleShortVersionString"] == config["version"], "wrong macOS version")
    require(plist["CFBundleExecutable"] == "spool-desktop", "wrong macOS launch target")
    description = plist.get("NSAppleEventsUsageDescription")
    require(isinstance(description, str) and "Google Chrome" in description and "usage" in description,
            "missing macOS usage reader consent description")
    return package, contents / "MacOS"


def signature(app, *commands):
    """Say how a Mac build is signed. One build never mixes the two kinds."""
    # The installer runs Apple's tools from a folder of its own, so no path can be relative.
    kinds = {install.mac_signature(app, "--deep")}
    kinds.update(install.mac_signature(path.absolute()) for path in commands if path)
    require(len(kinds) == 1, "the app, its engine and the standalone CLI are signed differently")
    if kinds == {"local"}:
        return "Signed locally. macOS can block a downloaded copy."
    # Without Apple's ticket inside, a Mac that is offline could still block it.
    run("/usr/bin/xcrun", "stapler", "validate", app)
    return "Signed with a Developer ID and notarized by Apple."


def debian(bundle, temp, config, target=None):
    expected = install.DEB_ARCH[native_target("deb", target)]
    package = single((bundle / "deb").glob("*.deb"), "Debian package")
    version = run("dpkg-deb", "--field", package, "Version").decode().strip()
    require(version == config["version"], "wrong package version")
    arch = run("dpkg-deb", "--field", package, "Architecture").decode().strip()
    require(arch == expected, f"wrong Debian architecture, expected {expected}")
    run("dpkg-deb", "--extract", package, temp)
    entry = single((temp / "usr/share/applications").glob("*.desktop"), "app launcher")
    command = single_line(entry.read_text(encoding="utf-8"), "Exec=")
    require(Path(shlex.split(command)[0]).name == "spool-desktop", "wrong Linux launch target")
    return package, temp / "usr/bin"


def single_line(text, prefix):
    (line,) = [line for line in text.splitlines() if line.startswith(prefix)]
    return line[len(prefix):]


def windows(bundle, temp, target=None):
    package = single((bundle / "nsis").glob("*-setup.exe"), "NSIS installer")
    check_executable(package, native_target("nsis", target), nsis=True)
    # Inspect the installer without modifying the runner's installed apps.
    sevenzip = shutil.which("7z") or Path(os.environ["ProgramFiles"]) / "7-Zip/7z.exe"
    run(sevenzip, "x", "-y", f"-o{temp}", package)
    app = single(temp.rglob("spool-desktop.exe"), "Windows desktop executable")
    return package, app.parent


def unpack(kind, release, temp, target=None):
    target = native_target(kind, target)
    config = json.loads((NATIVE / "tauri.conf.json").read_bytes())
    bundle = release / "bundle"
    if kind == "app":
        package, binaries = macos(bundle, temp, config)
    elif kind == "deb":
        package, binaries = debian(bundle, temp, config, target)
    else:
        package, binaries = windows(bundle, temp, target)
    suffix = ".exe" if kind == "nsis" else ""
    desktop = binaries / ("spool-desktop" + suffix)
    engine = binaries / ("spool" + suffix)
    for file in (desktop, engine):
        check_executable(file, target)
    require(not desktop.samefile(engine), "desktop resolves to the engine")
    # Exercise the same metadata checks users run during updater staging.
    try:
        install.inspect_package(package.absolute(), target, config["version"])
    except install.Stop as error:
        raise ValueError(f"updater rejected {package.name} for {target} ({error})") from error
    return package, desktop, engine, config


def stage(kind, release, output, target=None, standalone=None):
    target = native_target(kind, target)
    if standalone is not None:
        check_executable(standalone, target)
    with tempfile.TemporaryDirectory(prefix="spool package ") as tmp:
        package, desktop, engine, config = unpack(kind, release, Path(tmp), target)
        if kind == "app":
            print(signature(desktop.parents[2], engine, standalone))
        # Use the extracted sibling directly. A previously installed CLI on
        # the runner's PATH must never be able to make a broken package pass.
        version = run(engine, "--version").decode("utf-8").strip()
        require(version == "spool " + config["version"], "wrong bundled engine version")
        subprocess.run(
            [sys.executable, "-I", "-S", "-O", ROOT / "tests/platform_smoke.py", engine],
            check=True,
            timeout=300,
        )
        output.mkdir(parents=True, exist_ok=False)
        staged = output / package.name
        shutil.copyfile(package, staged)
        digest = hashlib.sha256()
        with staged.open("rb") as src:
            for chunk in iter(lambda: src.read(1024 * 1024), b""):
                digest.update(chunk)
        checksum = f"{digest.hexdigest()}  {staged.name}\n"
        (output / "SHA256SUMS").write_bytes(checksum.encode())
        print(checksum, end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=["deb", "app", "nsis"])
    parser.add_argument("--target", choices=sorted(TARGETS), help="Require this native Rust target")
    parser.add_argument("--standalone", type=Path, help="Also inspect the separate release CLI")
    parser.add_argument("--release", type=Path, default=NATIVE / "target/release")
    parser.add_argument("--out", type=Path, default=ROOT / "target/ci-artifacts")
    args = parser.parse_args()
    stage(args.kind, args.release.resolve(strict=True), args.out, args.target, args.standalone)
