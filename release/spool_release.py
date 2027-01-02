"""Build and verify Spool release assets. Only 'draft' can create a GitHub draft."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import contextlib
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import plistlib
import re
import secrets
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
# Python -I omits the script's own directory. Only import the checked-out
# sibling, never a module from the runner working directory or user profile.
sys.path.insert(0, str(ROOT / "release"))
import signing_key  # noqa: E402
from source_build import SourceBuild, SourceError  # noqa: E402

TARGET = ROOT / "target"
REPO = "ashlrai/spool"
REPO_ID = 1505198232
WORKFLOW = f"{REPO}/.github/workflows/release.yml"
BRANCH = "refs/heads/main"
PREDICATE = "https://slsa.dev/provenance/v1"
PLATFORMS = {
    "aarch64-apple-darwin": ("app", ".app.zip"),
    "x86_64-apple-darwin": ("app", ".app.zip"),
    "x86_64-unknown-linux-gnu": ("deb", ".deb"),
    "aarch64-unknown-linux-gnu": ("deb", ".deb"),
    "x86_64-pc-windows-msvc": ("nsis", "-setup.exe"),
    "aarch64-pc-windows-msvc": ("nsis", "-setup.exe"),
}
# Keep these names aligned with ci.yml. A successful workflow may contain skipped jobs.
REQUIRED_CI = {f"{where} {part}" for where, parts in (("Linux", 6), ("macOS", 2), ("Interface", 4), ("Windows", 4))
               for part in range(1, parts + 1)}
# Named as Tauri reads them, except the last one, which Tauri wants as a file.
# docs/signing.md says where each comes from.
SECRETS = ("APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD", "APPLE_API_ISSUER", "APPLE_API_KEY",
           "APPLE_API_PRIVATE_KEY")
APPLE = "aarch64-apple-darwin"
INTEL = "x86_64-apple-darwin"


class ReleaseError(Exception):
    pass


class Unfinished(ReleaseError):
    pass


class Lost(ReleaseError):
    """A program did not answer. For one that asks GitHub, that says nothing about the release."""


def require(condition, message):
    if not condition:
        raise ReleaseError(message)


def run(*argv, timeout=60, cwd=ROOT, env=None):
    try:
        return subprocess.run(
            argv, cwd=cwd, env=env, check=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
            encoding="utf-8", timeout=timeout,
        ).stdout.strip()
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
        # Avoid printing arbitrary API bodies, command lines or workflow environment.
        late = isinstance(error, subprocess.TimeoutExpired)
        end = f"took more than {timeout} seconds" if late else "did not complete successfully"
        raise Lost(f"{Path(argv[0]).name} {argv[1]} {end}") from error
    except OSError as error:
        raise Lost(f"{Path(argv[0]).name} {argv[1]} could not start: {error.strerror}") from error


def api(route=""):
    return json.loads(run("gh", "api", f"repos/{REPO}{route}"))


def version_for(tag):
    number = r"(?:0|[1-9][0-9]*)"
    require(len(tag) <= 64 and re.fullmatch(rf"v{number}\.{number}\.{number}", tag),
            "Expected a stable version such as v0.1.0.")
    return tag[1:]


def check_versions(tag, root):
    version = version_for(tag)
    desktop = root / "desktop"
    for folder, crate in [(root, "ashlr-spool"), (desktop / "src-tauri", "spool-desktop")]:
        manifest = tomllib.loads((folder / "Cargo.toml").read_text(encoding="utf-8"))
        lock = tomllib.loads((folder / "Cargo.lock").read_text(encoding="utf-8"))
        pinned = [p["version"] for p in lock["package"] if p["name"] == crate and "source" not in p]
        require(manifest["package"]["name"] == crate and manifest["package"]["version"] == version
                and pinned == [version], f"{crate} manifest or lockfile does not match {tag}.")
    config = json.loads((desktop / "src-tauri/tauri.conf.json").read_bytes())
    package = json.loads((desktop / "package.json").read_bytes())
    lock = json.loads((desktop / "package-lock.json").read_bytes())
    require(all(p["version"] == version for p in (config, package, lock, lock["packages"][""])),
            f"Desktop Tauri, npm or lockfile version does not match {tag}.")


def check_context(env, head):
    sha = env["GITHUB_SHA"]
    # Without a version it is a trial of any branch.
    branch = BRANCH if env["SPOOL_RELEASE_TAG"] else env["GITHUB_REF"]
    require(env["GITHUB_REPOSITORY"] == REPO and env["GITHUB_REPOSITORY_ID"] == str(REPO_ID)
            and env["GITHUB_EVENT_NAME"] == "workflow_dispatch" and env["GITHUB_REF"] == branch
            and env["GITHUB_WORKFLOW_REF"] == f"{WORKFLOW}@{branch}",
            "Dispatch release.yml from the canonical main branch.")
    require(re.fullmatch("[a-f0-9]{40}", sha) and head == sha == env["GITHUB_WORKFLOW_SHA"],
            "Workflow, checkout and source commit must match.")
    require(not env["SPOOL_RELEASE_TAG"] or env.get("SPOOL_RELEASE_COMMIT") == sha,
            "The requested release commit must match the main dispatch commit.")
    return sha


def check_tag(tag, sha):
    version_for(tag)
    try:
        refs = api(f"/git/matching-refs/tags/{tag}")
    except ReleaseError as error:
        raise ReleaseError(f"Cannot read {tag}. {error}.") from error
    exact = [ref for ref in refs if ref["ref"] == f"refs/tags/{tag}"]
    if not exact:
        return
    require(len(exact) == 1, "Expected one exact tag ref.")
    obj = exact[0]["object"]
    if obj["type"] == "tag":
        require(re.fullmatch("[a-f0-9]{40}", obj["sha"]), "Invalid annotated tag object.")
        annotated = api("/git/tags/" + obj["sha"])
        require(annotated["tag"] == tag, "Annotated tag has the wrong name.")
        obj = annotated["object"]
    require(obj["type"] == "commit" and obj["sha"] == sha,
            f"{tag} does not point to dispatch commit {sha}. Check the tag before retrying.")


def check_ci(sha):
    runs = api(f"/actions/workflows/ci.yml/runs?branch=main&event=push&head_sha={sha}&per_page=1")
    require(runs["workflow_runs"], f"No main push verification found for {sha}.")
    latest = runs["workflow_runs"][0]
    paths = {".github/workflows/ci.yml" + ref for ref in ("", "@main", f"@{BRANCH}", f"@{sha}")}
    require(latest["name"] == "Verify" and latest["event"] == "push"
            and latest["path"] in paths
            and latest["head_repository"]["id"] == REPO_ID and latest["head_branch"] == "main"
            and latest["head_sha"] == sha,
            f"No matching Verify main push run found for {sha}.")
    if latest["status"] != "completed":
        raise Unfinished(f"The latest Verify main push run on {sha} has not finished.")
    require(latest["conclusion"] == "success",
            f"The latest Verify main push run on {sha} ended with {latest['conclusion']}. "
            "Fix or rerun it before retrying.")
    jobs = api(f"/actions/runs/{int(latest['id'])}/jobs?filter=latest&per_page=100")
    job_names = [j["name"] for j in jobs["jobs"]]
    require(jobs.get("total_count", len(job_names)) == len(job_names)
            and all(job_names.count(name) <= 1 for name in REQUIRED_CI),
            "Incomplete or ambiguous Verify job list.")
    passed = {j["name"] for j in jobs["jobs"]
              if j["head_sha"] == sha and j["status"] == "completed" and j["conclusion"] == "success"}
    bad = [j["name"] for j in jobs["jobs"]
           if j["head_sha"] == sha and (j["status"] != "completed" or j["conclusion"] not in ("success", "skipped"))]
    if "Verified" in job_names:
        require("Verified" in passed and not bad,
                "Missing successful checks: " + ", ".join(sorted({"Verified"} - passed) + sorted(bad)))
        mac_missing = {name for name in REQUIRED_CI if name.startswith("macOS ")} - passed
        require(not mac_missing, "Missing successful checks: " + ", ".join(sorted(mac_missing)))
    else:
        missing = REQUIRED_CI - passed
        require(not missing, "Missing successful checks: " + ", ".join(sorted(missing)))
    print(f"Verified CI run {latest['id']} for {sha}")


def wait_ci(sha, minutes=40):
    """The packages are built while the checks run. Without all of them green there is no draft."""
    end = time.monotonic() + minutes * 60
    lost = 0
    while True:
        try:
            return check_ci(sha)
        except Unfinished:
            lost = 0
            if time.monotonic() > end:
                raise
        except (Lost, ValueError):
            # One lost answer does not throw away packages that are built. Many in a row do.
            lost += 1
            if lost == 15 or time.monotonic() > end:
                raise
        time.sleep(20)


def release_ids(tag):
    # Draft releases are not reliably returned by the public release-by-tag endpoint.
    version_for(tag)
    ids = run("gh", "api", f"repos/{REPO}/releases?per_page=100", "--paginate",
              "--jq", f'.[] | select(.tag_name == "{tag}") | .id')
    return [int(value) for value in ids.split()]


def gate(tag, sha):
    repo = api()
    require(repo["id"] == REPO_ID and repo["full_name"] == REPO and not repo["private"]
            and repo["default_branch"] == "main", "Unexpected repository or default branch.")
    check_tag(tag, sha)
    require(not release_ids(tag), f"A release or draft already exists for {tag}. Review it in GitHub.")


def names(tag, target):
    version_for(tag)
    kind, suffix = PLATFORMS[target]
    exe = ".exe" if kind == "nsis" else ""
    return f"spool-{tag}-{target}{exe}", f"Spool-{tag}-{target}{suffix}"


def compressed_name(tag, target):
    if target.endswith("-unknown-linux-gnu"):
        return names(tag, target)[0] + ".gz"
    return None


def app_name(tag, target):
    """The app as a person downloads it. An installed app updates itself from the archive in `names`."""
    desktop = names(tag, target)[1]
    return desktop.removesuffix(".app.zip") + ".dmg" if desktop.endswith(".app.zip") else desktop


def asset_names(tag, target):
    more = {app_name(tag, target), compressed_name(tag, target)} - {None}
    return *names(tag, target), *sorted(more - set(names(tag, target)))


def source_name(tag):
    version_for(tag)
    return f"Spool-{tag}-source.tar.gz"


def git_bytes(*args):
    try:
        return subprocess.run(
            ["git", "-c", "core.autocrlf=false", *args], cwd=ROOT, timeout=60,
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, check=True,
        ).stdout
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
        raise ReleaseError("Failed to read the release source tree.") from error
    except OSError as error:
        raise ReleaseError(f"git {args[0]} could not start: {error.strerror}") from error


def source_files(sha):
    require(re.fullmatch("[a-f0-9]{40}", sha), "Invalid source revision.")
    selected = {}
    for record in git_bytes("ls-tree", "-r", "-l", "-z", sha).split(b"\0"):
        if not record:
            continue
        entry, path = record.split(b"\t", 1)
        mode, kind, _, size = entry.split()
        require(mode in (b"100644", b"100755") and kind == b"blob",
                "Release sources cannot contain symlinks or submodules.")
        name = path.decode("utf-8")
        if SourceBuild.sends(name):
            selected[name] = int(size)
    missing = sorted(SourceBuild.REQUIRED - selected.keys())
    require(not missing, "Missing tracked build inputs: " + ", ".join(missing))
    require(len(selected) <= 2048 and sum(selected.values()) <= SourceBuild.SENT
            and max(selected.values()) <= SourceBuild.SENT // 4,
            "Source archive exceeds the release size budget.")
    data = git_bytes("archive", "--format=tar", sha, "--", *sorted(selected))
    files = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as archive:
        require(archive.pax_headers.get("comment") == sha, "Archive source commit changed.")
        for member in archive:
            if member.isdir():
                continue
            require(member.isreg() and member.name not in files
                    and selected.get(member.name) == member.size, "Unexpected git archive entry.")
            files[member.name] = archive.extractfile(member).read()
    require(files.keys() == selected.keys(), "Incomplete git archive.")
    return files


def source(tag, sha, folder):
    archive = folder / source_name(tag)
    files = source_files(sha)
    folder.mkdir(parents=True, exist_ok=False)
    archive.write_bytes(SourceBuild.pack(files, tag, sha))
    require(SourceBuild.unpack(archive, tag, sha) == files, "Archive round trip failed.")
    print(f"Archived {len(files)} tracked source files at {sha}.")


def digest(path):
    require(path.is_file() and not path.is_symlink() and path.stat().st_size > 0,
            f"Expected a regular, nonempty file named {path.name}.")
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def rust_host():
    for line in run("rustc", "-vV").splitlines():
        if line.startswith("host: "):
            return line[6:]
    raise ReleaseError("Rust did not report its host.")


def intel_cross(target, host=None):
    # Intel Mac packages are built on Apple silicon; every other package is native.
    return target == INTEL and (host or rust_host()) == APPLE


def mac_target(desktop):
    native = desktop / "src-tauri/target/release/bundle/macos/Spool.app"
    cross = desktop / "src-tauri/target" / INTEL / "release/bundle/macos/Spool.app"
    if cross.is_dir() and not native.is_dir():
        return INTEL
    return None


def built_paths(checkout, target, exe):
    engine = checkout / "target/desktop-engine/release" / exe
    native = checkout / "desktop/src-tauri/target/release"
    if target == INTEL:
        cross_engine = checkout / "target/desktop-engine" / INTEL / "release" / exe
        cross_native = checkout / "desktop/src-tauri/target" / INTEL / "release"
        if cross_engine.is_file():
            return cross_native, cross_engine
    return native, engine


def sign_alike(pem, desktop, app):
    """Sign with the project's own certificate. macOS keeps what a person allowed for whoever meets the
    requirement of the app that they allowed it to. A local signature requires these very bytes. This one
    requires the name and the certificate, and the next release has both."""
    certificate = signing_key.fingerprint(pem)
    parts = (app / "Contents/MacOS/spool", "ai.ashlr.spool.cli"), (app, "ai.ashlr.spool")
    with tempfile.TemporaryDirectory() as temp:
        key, keychain, password = Path(temp) / "key.pem", Path(temp) / "spool.keychain-db", secrets.token_hex()
        key.write_text(pem, encoding="ascii")
        # codesign looks only into listed keychains. The list is in the home folder, so with another home the
        # one of whoever runs this stays as it is.
        env = {"PATH": os.defpath, "HOME": temp}
        (Path(temp) / "Library/Preferences").mkdir(parents=True)
        for step in (("create-keychain", "-p", password, keychain), ("unlock-keychain", "-p", password, keychain),
                     ("list-keychains", "-d", "user", "-s", keychain),
                     ("import", key, "-k", keychain, "-f", "pemseq", "-T", "/usr/bin/codesign"),
                     ("set-key-partition-list", "-S", "apple-tool:,apple:", "-s", "-k", password, keychain)):
            run("/usr/bin/security", *step, env=env)
        # The app seals what is inside, so it comes last.
        for part, name in parts:
            run("/usr/bin/codesign", "--force", "--sign", certificate, "--keychain", keychain, "--identifier", name,
                "--options", "runtime", "--entitlements", desktop / "src-tauri/Entitlements.plist",
                "--timestamp=none", part, timeout=300, env=env)
    for part, name in parts:
        require(run("/usr/bin/codesign", "-d", "-r-", part) ==
                f'designated => identifier "{name}" and certificate leaf = H"{certificate}"',
                "macOS would take the next release for another app.")
    print(f"Signed with the certificate {certificate} of the project.")


def sign(env, desktop, engine, target=None):
    # What this starts needs none of the secrets, except Tauri its own.
    env = dict(env)
    own = env.pop(signing_key.SECRET, "")
    app = desktop / "src-tauri/target" / (target or "") / "release/bundle/macos/Spool.app"
    # GitHub passes a secret that does not exist as an empty text.
    missing = [name for name in SECRETS if not env.get(name)]
    if len(missing) == len(SECRETS):
        # A trial has no secrets. It signs with a key of its own, so what is wrong shows before a release.
        if not own and env["SPOOL_RELEASE_TAG"]:
            print("There are no signing secrets. The Mac app keeps its local signature.")
            return
        sign_alike(own or signing_key.make(), desktop, app)
        shutil.copy2(app / "Contents/MacOS/spool", engine)
        return
    require(not missing, "Missing signing secrets: " + ", ".join(missing))
    with tempfile.TemporaryDirectory() as temp:
        key = Path(temp) / "key.p8"
        # Tauri reads this key from the file, so neither it nor what it starts gets the text as well.
        key.write_text(env.pop("APPLE_API_PRIVATE_KEY"), encoding="ascii")
        # Only packages what is compiled already, so no build script runs beside the secrets.
        bundle = [desktop / "node_modules/.bin/tauri", "bundle", "--ci", "--bundles", "app"]
        if target:
            bundle.extend(["--target", target])
        run(*bundle, timeout=1800, cwd=desktop,
            env={**env, "APPLE_SIGNING_IDENTITY": "Developer ID Application", "APPLE_API_KEY_PATH": str(key)})
    # Apple's ticket for the app covers the engine inside. Offer that same file on its own.
    shutil.copy2(app / "Contents/MacOS/spool", engine)


def check_icon(package):
    """Tauri goes on without an icon it can't compile, and macOS 26 then shows an older one."""
    with zipfile.ZipFile(package) as app:
        require("Spool.app/Contents/Resources/Assets.car" in app.namelist(),
                "The Mac app lacks its icon for macOS 26. The build needs Xcode 26 or later.")


def disk_tool(*argv, disk=None):
    """macOS looks into every new disk by itself. As long as it does, the disk is busy: `detach` ends
    with 16, and `create`, which takes its own disk away at the end, with 1. So ask again a little later."""
    for rest in (1, 2, 4, 8, 16, None):
        try:
            return run("/usr/bin/hdiutil", *argv, timeout=300)
        except Lost as lost:
            if rest is None or getattr(lost.__cause__, "returncode", None) not in (1, 16):
                raise
            time.sleep(rest)
        if disk:
            # One that says so can have unmounted it before. Then nothing is at that place any more,
            # and only what the system calls the disk leads to it, if it is still there.
            left = disk()
            if left is None:
                return None
            argv = (*argv[:-1], left)


def attached(image):
    """What the system calls the disk of this image, or None once it is gone."""
    known = plistlib.loads(run("/usr/bin/hdiutil", "info", "-plist").encode())
    for each in known["images"]:
        if os.path.realpath(each["image-path"]) == os.path.realpath(image):
            # Its parts have longer names, as in /dev/disk4 and /dev/disk4s1.
            return min((part["dev-entry"] for part in each["system-entities"]), key=len, default=None)
    return None


@contextlib.contextmanager
def mounted(image, where, *more):
    run("/usr/bin/hdiutil", "attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint", where, *more, image, timeout=300)
    try:
        yield where
    finally:
        disk_tool("detach", "-quiet", "-force", where, disk=lambda: attached(image))


def disk_image(package, image):
    """Put the app of this archive on a disk that opens as a window: the app, the Applications folder and
    a picture. brand/window.py draws and arranges it, because a runner has no Finder to do that."""
    look = ROOT / "desktop/src-tauri"
    with tempfile.TemporaryDirectory(prefix="spool-image-") as temp:
        disk, draft, seen = (Path(temp) / name for name in ("disk", "draft.dmg", "seen"))
        run("/usr/bin/ditto", "-x", "-k", package, disk)
        (disk / "Applications").symlink_to("/Applications")
        (disk / ".background").mkdir()
        for source, name in (("dmg/window.png", ".background/window.png"), ("dmg/DS_Store", ".DS_Store"),
                             ("icons/icon.icns", ".VolumeIcon.icns")):
            shutil.copyfile(look / source, disk / name)
        # `makehybrid` would do without mounting, but it writes on every file, and the signature forbids that.
        disk_tool("create", "-quiet", "-ov", "-volname", "Spool", "-srcfolder", disk, "-fs", "HFS+",
                  "-format", "UDRW", draft)
        with mounted(draft, seen):
            # This bit of the Finder flags says that the disk has an icon of its own.
            run("/usr/bin/xattr", "-wx", "com.apple.FinderInfo", "00" * 8 + "04" + "00" * 23, seen)
        run("/usr/bin/hdiutil", "convert", "-quiet", draft, "-format", "ULFO", "-o", image, timeout=300)
        # What people open has to be the app that was checked.
        with mounted(image, seen, "-readonly"):
            run("/usr/bin/diff", "-r", disk / "Spool.app", seen / "Spool.app", timeout=300)
            run("/usr/bin/codesign", "--verify", "--deep", "--strict", seen / "Spool.app", timeout=300)


def stage(tag, target, native, engine, output):
    host = rust_host()
    require(host == target or intel_cross(target, host), f"Expected Rust host {target}.")
    cli, desktop = names(tag, target)
    kind, suffix = PLATFORMS[target]
    output.mkdir(parents=True, exist_ok=False)
    # The standalone bytes can differ from the application's signed sibling.
    # Inspect and exercise the exact copy that will be uploaded, under its release name.
    binary = output / cli
    original = digest(engine)
    shutil.copy2(engine, binary)
    require(digest(binary) == original, "Standalone CLI changed while staging.")
    with tempfile.TemporaryDirectory(prefix="Spool package ") as temp:
        package = Path(temp) / "checked"
        print(run(sys.executable, "-I", "-S", "-O", ROOT / "tests/desktop_bundle.py", kind,
                  "--target", target, "--standalone", binary, "--release", native, "--out", package,
                  timeout=480))
        (installer,) = [p for p in package.iterdir() if p.name.endswith(suffix)]
        checksum = digest(installer)
        require((package / "SHA256SUMS").read_text(encoding="utf-8") == f"{checksum}  {installer.name}\n",
                "Package changed after the bundled engine smoke test.")
        if kind == "app":
            check_icon(installer)
        shutil.copyfile(installer, output / desktop)
        require(digest(output / desktop) == checksum, "Staged installer digest changed.")
        if kind == "app":
            disk_image(output / desktop, output / app_name(tag, target))
    require(digest(binary) == original, "Standalone CLI changed after architecture verification.")
    require(run(binary, "--version") == f"spool {version_for(tag)}", "Standalone CLI version mismatch.")
    run(sys.executable, "-I", "-S", "-O", ROOT / "tests/platform_smoke.py", binary, timeout=300)
    require(digest(binary) == original, "Standalone CLI changed during the smoke test.")
    compressed = compressed_name(tag, target)
    if compressed:
        packed = output / compressed
        with packed.open("wb") as stream:
            with gzip.GzipFile(fileobj=stream, mode="wb", filename="", mtime=0, compresslevel=1) as archive:
                with binary.open("rb") as source:
                    # Windows' default copy buffer is 1 MiB; keep this bounded everywhere.
                    shutil.copyfileobj(source, archive, 64 * 1024)
        with gzip.open(packed, "rb") as stream:
            require(hashlib.file_digest(stream, "sha256").hexdigest() == original,
                    "Compressed standalone CLI changed while staging.")
    print(f"Checked {cli} and {desktop}")


def assemble(tag, sha, platforms, output):
    expected_dirs = {f"spool-release-{t}" for t in [*PLATFORMS, "source"]}
    require({p.name for p in platforms.iterdir()} == expected_dirs,
            "Expected one artifact directory for every release target.")
    output.mkdir(parents=True, exist_ok=False)
    checks = {}
    for target in [*PLATFORMS, "source"]:
        folder = platforms / f"spool-release-{target}"
        expected = (source_name(tag),) if target == "source" else asset_names(tag, target)
        require(folder.is_dir() and not folder.is_symlink()
                and {p.name for p in folder.iterdir()} == set(expected),
                f"Unexpected or missing {target} assets.")
        for name in expected:
            checks[name] = digest(folder / name)
            shutil.copyfile(folder / name, output / name)
            require(digest(output / name) == checks[name], f"Asset changed while staging {name}.")
    require(SourceBuild.unpack(output / source_name(tag), tag, sha) == source_files(sha),
            "The staged source differs from the selected git commit.")
    report = "".join(f"{checks[name]}  {name}\n" for name in sorted(checks))
    (output / "SHA256SUMS").write_bytes(report.encode("ascii"))
    print(report, end="")
    return checks


def verify_asset(path, bundle, sha, checksum):
    try:
        result = json.loads(run(
            "gh", "attestation", "verify", path, "--repo", REPO, "--signer-workflow", WORKFLOW,
            "--source-ref", BRANCH, "--source-digest", sha, "--deny-self-hosted-runners",
            "--predicate-type", PREDICATE, "--bundle", bundle, "--format", "json",
        ))
        matched = any(
            item["verificationResult"]["statement"]["predicateType"] == PREDICATE
            and subject["name"] == path.name and subject["digest"]["sha256"] == checksum
            for item in result for subject in item["verificationResult"]["statement"]["subject"]
        )
    except (ReleaseError, KeyError, ValueError, TypeError) as error:
        raise ReleaseError(f"Could not verify the release workflow attestation for {path.name}. {error}") from error
    require(matched, f"Attestation missing the exact name and digest of {path.name}.")


def check_draft(tag, sha, expected):
    ids = release_ids(tag)
    require(len(ids) == 1, f"Expected one draft for {tag}. Inspect GitHub Releases.")
    release = api(f"/releases/{ids[0]}")
    require(release["draft"] is True and release["tag_name"] == tag,
            f"Expected an unpublished draft of {tag}.")
    require(release["target_commitish"] == sha, f"The draft of {tag} must target {sha}.")
    assets = release["assets"]
    require(len(assets) == len(expected) and {a["name"] for a in assets} == expected.keys()
            and all(a["state"] == "uploaded" and a["digest"] == "sha256:" + expected[a["name"]]
                    for a in assets),
            "Uploaded asset digests differ. Leave the draft unpublished and inspect it.")


def draft(tag, sha, target):
    output = target / "release-assets"
    checks = assemble(tag, sha, target / "platforms", output)
    assets = sorted(output.iterdir())
    provenance = target / "provenance"
    require(provenance.is_dir() and not provenance.is_symlink(), "Missing provenance artifact.")
    sources = list(provenance.iterdir())
    require(len(sources) == 1, "Expected one provenance bundle from the signing job.")
    digest(sources[0])
    bundle = output / f"spool-{tag}.intoto.jsonl"
    shutil.copyfile(sources[0], bundle)
    sums = output / "SHA256SUMS"
    expected = {**checks, **{p.name: digest(p) for p in (sums, bundle)}}

    def verify(asset):
        # Use only the current run's bundle. No indexing delay or fallback to older attestations.
        verify_asset(asset, bundle, sha, expected[asset.name])

    # Reject a bad manifest before starting other processes. Each package still needs its own verdict.
    verify(sums)
    with ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(verify, (asset for asset in assets if asset != sums)))
    wait_ci(sha)
    gate(tag, sha)
    require(all(digest(output / name) == checksum for name, checksum in expected.items()),
            "Staged bytes changed after verification.")
    # A notarized app carries Apple's ticket, so the packages themselves say which text is true.
    tickets = {zipfile.Path(app, "Spool.app/Contents/CodeResources").exists() for app in output.glob("*.app.zip")}
    require(len(tickets) == 1, "Only one of the two Mac apps is notarized.")
    mac = ("Apple notarized its Mac apps, and the Mac command lines carry the same Developer ID signature. It has no"
           if tickets == {True} else "It has no Developer ID notarization or")
    notes = (
        f"Built from {REPO}@{sha}.\n\n"
        f"[Verify the downloads](https://github.com/{REPO}/blob/{sha}/docs/releases.md) "
        f"before installing. This build has GitHub provenance. {mac} "
        "Authenticode signature. Spool can update supported installations from verified GitHub releases. "
        f"[Update requirements](https://github.com/{REPO}/blob/{sha}/docs/releases.md#keep-spool-up-to-date)."
    )
    try:
        run("gh", "release", "create", tag, "--repo", REPO, "--draft",
            "--target", sha, "--title", f"Spool {tag}", "--notes", notes, *assets, bundle, timeout=300)
        check_tag(tag, sha)
    except BaseException:
        # An upload that was cut off or interrupted, or whose tag moved meanwhile, leaves its draft behind,
        # and the gate would refuse every retry.
        try:
            for number in release_ids(tag):
                made = api(f"/releases/{number}")
                if made["draft"] is True and f"{REPO}@{sha}." in (made["body"] or ""):
                    run("gh", "api", f"repos/{REPO}/releases/{number}", "--method", "DELETE")
        except (ReleaseError, KeyError, ValueError, TypeError):
            # Why the upload failed matters more than why its cleanup did.
            print(f"An unfinished draft of {tag} may remain. Delete it in GitHub before a retry.")
        raise
    check_draft(tag, sha, expected)
    print(f"Verified {len(expected)} assets in the unpublished {tag} draft.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="op", required=True)
    commands.add_parser("gate")
    commands.add_parser("extract")
    commands.add_parser("sign")
    commands.add_parser("stage").add_argument("target", choices=PLATFORMS)
    commands.add_parser("assemble")
    commands.add_parser("draft")
    args = parser.parse_args()
    trial = not os.environ["SPOOL_RELEASE_TAG"]
    require(not trial or args.op in ("gate", "extract", "sign", "stage"), "A trial releases nothing.")
    stated = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    tag = os.environ["SPOOL_RELEASE_TAG"] or "v" + stated
    check_versions(tag, ROOT)
    sha = check_context(os.environ, run("git", "rev-parse", "HEAD"))
    checkout = TARGET / "release-checkout"
    archive = TARGET / "release-source"
    if args.op == "gate":
        if not trial:
            gate(tag, sha)
        source(tag, sha, archive)
    elif args.op == "extract":
        SourceBuild.unpack(archive / source_name(tag), tag, sha, checkout)
        check_versions(tag, checkout)
    elif args.op == "sign":
        desktop = checkout / "desktop"
        target = mac_target(desktop)
        _, engine = built_paths(checkout, target or APPLE, "spool")
        sign(os.environ, desktop, engine, target)
    elif args.op == "stage":
        exe = "spool.exe" if PLATFORMS[args.target][0] == "nsis" else "spool"
        native, engine = built_paths(checkout, args.target, exe)
        if PLATFORMS[args.target][0] == "deb":
            # The desktop package stays GNU; only the standalone CLI is static.
            # Keep release file names stable for older managed updaters.
            engine = checkout / "target/linux-cli" / args.target.replace("-gnu", "-musl") / "release/spool"
        stage(tag, args.target, native, engine, TARGET / "release-assets")
    elif args.op == "assemble":
        assemble(tag, sha, TARGET / "platforms", TARGET / "release-assets")
    elif args.op == "draft":
        draft(tag, sha, TARGET)


if __name__ == "__main__":
    try:
        main()
    except (ReleaseError, SourceError, signing_key.Stopped) as error:
        sys.exit(f"Release stopped. {error}")
    except (OSError, ValueError, KeyError, TypeError, IndexError) as error:
        sys.exit(f"Release stopped. Missing or malformed release inputs ({type(error).__name__}).")
