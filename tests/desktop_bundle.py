"""Unpack a native desktop build, exercise its sibling engine and stage only that package."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import shlex
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "desktop" / "src-tauri"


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


def executable(path, kind):
    require(path.is_file() and not path.is_symlink(), f"missing executable {path.name}")
    require(os.access(path, os.X_OK), f"missing execute permission on {path.name}")
    with path.open("rb") as stream:
        header = stream.read(64)
        require(len(header) == 64, f"truncated {path.name}")
        if kind == "app":
            # Little-endian Mach-O 64 or a universal binary.
            valid = header[:4] in (bytes.fromhex("cffaedfe"), bytes.fromhex("cafebabe"),
                                   bytes.fromhex("cafebabf"))
        elif kind == "deb":
            valid = header[:4] == b"\x7fELF"
        else:
            stream.seek(int.from_bytes(header[60:64], "little"))
            valid = header[:2] == b"MZ" and stream.read(4) == b"PE\0\0"
    require(valid, f"wrong executable format for {path.name}")


def macos(bundle, temp, config):
    # Round-trip the archive users download, including both execute bits.
    app = single((bundle / "macos").glob("*.app"), "macOS app")
    package = temp / "Spool.app.zip"
    run("ditto", "-c", "-k", "--keepParent", app, package)
    run("ditto", "-x", "-k", package, temp / "unpacked")
    contents = temp / "unpacked" / "Spool.app" / "Contents"
    with (contents / "Info.plist").open("rb") as info:
        plist = plistlib.load(info)
    require(plist["CFBundleIdentifier"] == config["identifier"], "unexpected app identifier")
    require(plist["CFBundleShortVersionString"] == config["version"], "wrong macOS version")
    require(plist["CFBundleExecutable"] == "spool-desktop", "wrong macOS launch target")
    description = plist.get("NSAppleEventsUsageDescription")
    require(isinstance(description, str) and "Google Chrome" in description and "usage" in description,
            "missing macOS usage reader consent description")
    return package, contents / "MacOS"


def debian(bundle, temp, config):
    package = single((bundle / "deb").glob("*.deb"), "Debian package")
    version = run("dpkg-deb", "--field", package, "Version").decode().strip()
    require(version == config["version"], "wrong package version")
    run("dpkg-deb", "--extract", package, temp)
    entry = single((temp / "usr/share/applications").glob("*.desktop"), "app launcher")
    command = single_line(entry.read_text(encoding="utf-8"), "Exec=")
    require(Path(shlex.split(command)[0]).name == "spool-desktop", "wrong Linux launch target")
    return package, temp / "usr/bin"


def single_line(text, prefix):
    (line,) = [line for line in text.splitlines() if line.startswith(prefix)]
    return line[len(prefix):]


def windows(bundle, temp):
    package = single((bundle / "nsis").glob("*-setup.exe"), "NSIS installer")
    executable(package, "nsis")
    # Inspect the installer without modifying the runner's installed apps.
    sevenzip = shutil.which("7z") or Path(os.environ["ProgramFiles"]) / "7-Zip/7z.exe"
    run(sevenzip, "x", "-y", f"-o{temp}", package)
    app = single(temp.rglob("spool-desktop.exe"), "Windows desktop executable")
    return package, app.parent


def stage(kind, release, output):
    expected = {"Linux": "deb", "Windows": "nsis", "Darwin": "app"}
    require(expected[platform.system()] == kind, "run on the package's native host")
    config = json.loads((NATIVE / "tauri.conf.json").read_bytes())
    bundle = release / "bundle"
    with tempfile.TemporaryDirectory(prefix="spool package ") as tmp:
        temp = Path(tmp)
        if kind == "app":
            package, binaries = macos(bundle, temp, config)
        elif kind == "deb":
            package, binaries = debian(bundle, temp, config)
        else:
            package, binaries = windows(bundle, temp)
        suffix = ".exe" if kind == "nsis" else ""
        desktop = binaries / ("spool-desktop" + suffix)
        engine = binaries / ("spool" + suffix)
        for file in (desktop, engine):
            executable(file, kind)
        require(not desktop.samefile(engine), "desktop resolves to the engine")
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
        target = output / package.name
        shutil.copyfile(package, target)
        digest = hashlib.sha256()
        with target.open("rb") as src:
            for chunk in iter(lambda: src.read(1024 * 1024), b""):
                digest.update(chunk)
        checksum = f"{digest.hexdigest()}  {target.name}\n"
        (output / "SHA256SUMS").write_bytes(checksum.encode())
        print(checksum, end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=["deb", "app", "nsis"])
    parser.add_argument("--release", type=Path, default=NATIVE / "target/release")
    parser.add_argument("--out", type=Path, default=ROOT / "target/ci-artifacts")
    args = parser.parse_args()
    stage(args.kind, args.release.resolve(strict=True), args.out)
