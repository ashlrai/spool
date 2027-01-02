"""Shared archive policy and isolated, opt-in developer build for Spool.

Rust embeds this module before install.py. No build or file access on import.
"""

import base64
from contextlib import contextmanager, ExitStack, suppress
from contextvars import ContextVar
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import zlib


_BUILD_LEASE = ContextVar("spool_source_build_lease", default=None)


class SourceError(Exception):
    """Fixed errors safe to return from the installer."""


class SourceBuild:
    # Positive list. Never archive an entire worktree, local state, git
    # metadata, user settings, generated code, node_modules or build outputs.
    REQUIRED = frozenset({
        "Cargo.lock", "Cargo.toml", "LICENSE", "src/main.rs",
        "desktop/package.json", "desktop/package-lock.json", "desktop/index.html",
        "desktop/scripts/engine.mjs", "desktop/tsconfig.json", "desktop/vite.config.ts",
        "desktop/src-tauri/Cargo.toml", "desktop/src-tauri/Cargo.lock",
        "desktop/src-tauri/tauri.conf.json", "desktop/src-tauri/build.rs",
        "desktop/src-tauri/Info.plist", "desktop/src-tauri/Entitlements.plist",
        "desktop/src-tauri/src/main.rs", "desktop/src-tauri/icons/32x32.png",
        "desktop/src-tauri/icons/128x128.png", "desktop/src-tauri/icons/128x128@2x.png",
        "desktop/src-tauri/icons/icon.icns", "desktop/src-tauri/icons/icon.ico",
        "desktop/src-tauri/tauri.macos.conf.json", "desktop/src-tauri/icons/Spool.icon/icon.json",
        "release/install.py", "release/source_build.py",
        "tests/platform_smoke.py", "tests/desktop_bundle.py", "tests/desktop_launch.py",
    })
    # An installed version checks the next archive with the list it came with. A
    # kind of file that is new here stops the update of everybody who has an older one.
    ALLOWED = re.compile(
        r"(?:src/.*\.(?:rs|html|css|js|json|webmanifest)|adapters/.*\.(?:py|swift|mjs|js)|"
        r"adapters/(?:agents|workbenches)\.json|"
        r"brand/spool-(?:mark\.svg|app-icon\.png)|"
        r"adapters/claude-usage/package(?:-lock)?\.json|bench/[^/]+\.py|bench/tasks/[^/]+\.json|"
        r"examples/(?:community/cases|discover/returns)\.json|docs/[^/]+\.md|CHANGELOG\.md|"
        r"desktop/[^/]+\.html|desktop/src/.*\.(?:ts|tsx|css|mjs|json)|desktop/public/.*\.(?:svg|txt)|"
        r"desktop/src-tauri/icons/(?:[^/]+\.png|Spool\.icon/Assets/[^/]+\.svg)|"
        r"desktop/src-tauri/(?:src|examples)/.*\.rs)"
    )
    # What this version reads. Those before v0.1.60 read half as much, so a release may only grow
    # beyond SENT once nobody has one of them any more.
    MAX = 64 * 1024 * 1024
    FILES = 4096
    SENT = 16 * 1024 * 1024
    # Nothing that is built needs these, and they were a fifth of an archive that was nearly full.
    TESTS = re.compile(r"adapters/test_[^/]+\.py|(?:src|desktop/src-tauri/src)/(?:.*/)?tests\.rs")

    @staticmethod
    def check(ok, reason="invalid_source"):
        if not ok:
            raise SourceError(reason)

    @classmethod
    def allowed(cls, path):
        parts = path.split("/")
        return (len(path) <= 210 and len(parts) <= 12
                and all(re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_@.+-]*", p)
                        and p.casefold() not in {"target", "node_modules", "gen", "dist", "__pycache__"}
                        for p in parts)
                and bool(path in cls.REQUIRED or cls.ALLOWED.fullmatch(path)))

    @classmethod
    def sends(cls, path):
        """Whether a release takes this file along."""
        return cls.allowed(path) and not cls.TESTS.fullmatch(path)

    @classmethod
    def tar(cls, files, tag, sha):
        cls.check(re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag) and len(tag) <= 64
                  and re.fullmatch("[0-9a-f]{40}", sha))
        cls.check(cls.REQUIRED <= files.keys() and len(files) <= cls.FILES
                  and all(cls.allowed(p) and len(b) <= cls.MAX // 8 for p, b in files.items())
                  and sum(map(len, files.values())) <= cls.MAX // 2)
        paths = {Path(p.casefold()) for p in files}
        cls.check(len(paths) == len(files) and all(paths.isdisjoint(p.parents) for p in paths))
        hashes = {p: hashlib.sha256(b).hexdigest() for p, b in files.items()}
        receipt = {"version": 1, "tag": tag, "sha": sha, "files": hashes}
        metadata = json.dumps(receipt, sort_keys=True, separators=(",", ":")).encode("ascii")
        payload = io.BytesIO()
        # Each file is already in memory. Let tarfile read it in one piece.
        with tarfile.open(fileobj=payload, mode="w", format=tarfile.USTAR_FORMAT,
                          copybufsize=cls.MAX // 8) as archive:
            for path, body in [("SOURCE.json", metadata), *sorted(files.items())]:
                entry = tarfile.TarInfo(f"Spool-{tag}/{path}")
                entry.size = len(body)
                entry.mode = 0o644
                try:
                    archive.addfile(entry, io.BytesIO(body))
                except ValueError as error:
                    # A short path may still exceed the USTAR name field.
                    raise SourceError("invalid_source") from error
        return payload.getvalue()

    @classmethod
    def pack(cls, files, tag, sha):
        return gzip.compress(cls.tar(files, tag, sha), mtime=0)

    @classmethod
    def unpack(cls, path, tag, sha, output=None):
        # Canonical headers reject links, duplicate paths, hidden records,
        # unexpected metadata or a manifest for a different tag or commit.
        try:
            with gzip.open(path, "rb") as compressed:
                data = compressed.read(cls.MAX + 1)
            cls.check(len(data) <= cls.MAX)
            files = {}
            prefix = f"Spool-{tag}/"
            with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as archive:
                for entry in archive:
                    name = entry.name.removeprefix(prefix)
                    cls.check(entry.name.startswith(prefix) and entry.type == tarfile.REGTYPE
                              and not entry.pax_headers and not entry.sparse and not entry.linkname
                              and 0 <= entry.size <= cls.MAX // 8 and len(files) <= cls.FILES
                              and name not in files)
                    files[name] = archive.extractfile(entry).read()
            # Rebuilding the canonical archive checks every source path before checkout.
            cls.check(files.pop("SOURCE.json", None) and data == cls.tar(files, tag, sha))
        except (tarfile.TarError, zlib.error, EOFError, OSError, ValueError) as error:
            raise SourceError("invalid_source") from error
        if output is None:
            return files
        # Never ask a tar reader to materialize arbitrary filesystem objects.
        output.mkdir(mode=0o700)
        try:
            dirs = {output}
            for name, body in files.items():
                file = output / name
                if file.parent not in dirs:
                    file.parent.mkdir(parents=True, exist_ok=True)
                    dirs.update(file.parents)
                with file.open("xb") as stream:
                    stream.write(body)
        except BaseException:
            shutil.rmtree(output, ignore_errors=True)
            raise

    @classmethod
    def copy_cache(cls, source, dest, checksum=None, algorithm="sha256"):
        # Missing cross-platform optional dependencies are fine. npm ci and
        # cargo metadata must resolve the actual host with networking disabled.
        try:
            info = os.stat(source, follow_symlinks=False)
        except (FileNotFoundError, NotADirectoryError):
            return
        cls.check(source.parent.resolve() / source.name == source and stat.S_ISREG(info.st_mode)
                  and info.st_nlink == 1 and info.st_size <= 128 * 1024 * 1024, "unsafe_dependency_cache")
        if not dest.parent.is_dir():
            dest.parent.mkdir(parents=True, exist_ok=True)
        size = min(2 * 1024 * 1024, max(io.DEFAULT_BUFFER_SIZE, info.st_size))
        try:
            with source.open("rb") as stream:
                try:
                    with dest.open("xb") as output:
                        shutil.copyfileobj(stream, output, size)
                except FileExistsError:
                    shutil.copyfile(source, dest)
        except (FileNotFoundError, NotADirectoryError):
            return
        if checksum:
            digest = hashlib.new(algorithm)
            # Size the reusable buffer from the source, but hash the copy through EOF.
            chunk = memoryview(bytearray(size))
            with dest.open("rb") as stream:
                while count := stream.readinto(chunk):
                    digest.update(chunk[:count])
            if digest.hexdigest() != checksum:
                with suppress(OSError):
                    dest.unlink(missing_ok=True)
                raise SourceError("dependency_digest_mismatch")

    @classmethod
    def npm_cache(cls, lock, home, fresh):
        try:
            data = json.loads(lock.read_bytes())
        except RecursionError as error:
            raise SourceError("unsupported_lockfile") from error
        packages = data["packages"]
        cls.check(data.get("lockfileVersion") in (2, 3) and len(packages) < 4096, "unsupported_lockfile")
        decoded, copied, folded = set(), set(), set()
        for key, package in packages.items():
            if not key:
                continue
            integrity = package.get("integrity", "")
            parts = key.split("/")
            # npm takes the install folder of each package from its key.
            cls.check(key.startswith("node_modules/") and "\0" not in key
                      and {"", ".", ".."}.isdisjoint(parts)
                      and all(len(os.fsencode(part)) <= 255 for part in parts)
                      and len(os.fsencode(key)) < 1024
                      and ".bin" not in map(str.casefold, parts)
                      and key.casefold() not in folded and not package.get("link")
                      and package.get("resolved", "").startswith("https://registry.npmjs.org/"),
                      "unsupported_lockfile")
            folded.add(key.casefold())
            # Nested folders often repeat one package. Decode its integrity string once.
            if integrity in decoded:
                continue
            cls.check(re.fullmatch(r"sha512-[A-Za-z0-9+/]{86}==", integrity), "unsupported_lockfile")
            checksum = base64.b64decode(integrity[7:], validate=True).hex()
            decoded.add(integrity)
            # Different base64 strings can decode to the same checksum.
            if checksum in copied:
                continue
            copied.add(checksum)
            path = Path(".npm/_cacache/content-v2/sha512") / checksum[:2] / checksum[2:4] / checksum[4:]
            cls.copy_cache(home / path, fresh / path, checksum, "sha512")

    @classmethod
    def rust_cache(cls, root, home, fresh):
        cls.check(sys.version_info >= (3, 11), "source_python_required")
        import tomllib
        crates, seen = {}, {}
        for tree in (root, root / "desktop/src-tauri"):
            try:
                with (tree / "Cargo.lock").open("rb") as stream:
                    lock = tomllib.load(stream)
            except RecursionError as error:
                raise SourceError("unsupported_lockfile") from error
            cls.check(lock["version"] == 4 and isinstance(lock["package"], list)
                      and len(lock["package"]) < 4096, "unsupported_lockfile")
            for package in lock["package"]:
                cls.check(isinstance(package, dict), "unsupported_lockfile")
                if "source" not in package:
                    continue
                name, version = package["name"], package["version"]
                checksum = package.get("checksum", "")
                cls.check(package["source"] == "registry+https://github.com/rust-lang/crates.io-index"
                          and re.fullmatch("[a-zA-Z0-9_-]+", name)
                          and re.fullmatch(r"[0-9][a-zA-Z0-9.+-]*", version)
                          and re.fullmatch("[0-9a-f]{64}", checksum)
                          and seen.setdefault((name.casefold(), version.casefold()), checksum) == checksum,
                          "unsupported_lockfile")
                crates[(name, version)] = checksum
        registry = Path(".cargo/registry")
        index = "index.crates.io-1949cf8c6b5b557f"
        settings = fresh / registry / "index" / index / "config.json"
        settings.parent.mkdir(parents=True)
        settings.write_text('{"dl":"https://static.crates.io/crates","api":"https://crates.io"}')
        copied = set()
        for (name, version), checksum in crates.items():
            file = registry / "cache" / index / f"{name}-{version}.crate"
            cls.copy_cache(home / file, fresh / file, checksum)
            key = name.lower()
            if key in copied:
                continue
            copied.add(key)
            prefix = (str(len(key)) if len(key) <= 2 else f"3/{key[0]}" if len(key) == 3
                      else f"{key[:2]}/{key[2:4]}")
            meta = registry / "index" / index / ".cache" / prefix / key
            cls.copy_cache(home / meta, fresh / meta)

    @staticmethod
    def run(root, env, args, reason, timeout=120):
        lease = _BUILD_LEASE.get()
        try:
            with subprocess.Popen(args, cwd=root, env=env, start_new_session=True,
                                  pass_fds=() if lease is None else (lease,),
                                  stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.DEVNULL) as child:
                try:
                    if child.wait(timeout=timeout):
                        raise SourceError(reason)
                except BaseException as error:
                    # Ctrl-C does not reach a child in its own session.
                    timed_out = isinstance(error, subprocess.TimeoutExpired)
                    if timed_out or child.poll() is None:
                        try:
                            os.killpg(child.pid, signal.SIGKILL)
                        except (ProcessLookupError, PermissionError):
                            with suppress(ProcessLookupError, PermissionError):
                                child.kill()
                        child.wait()
                    if timed_out:
                        raise SourceError("source_build_timeout")
                    raise
        except OSError as error:
            raise SourceError(reason) from error

    @classmethod
    def env(cls, home, fresh):
        tools = home / ".rustup/toolchains/stable-aarch64-apple-darwin/bin"
        paths = [str(tools), "/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"]
        return {
            "HOME": str(fresh), "TMPDIR": str(fresh), "PATH": os.pathsep.join(paths),
            "LANG": "en_US.UTF-8", "CI": "true", "CARGO_HOME": str(fresh / ".cargo"),
            "CARGO_NET_OFFLINE": "true", "CARGO_INCREMENTAL": "0", "CARGO_BUILD_JOBS": "4",
            "NPM_CONFIG_USERCONFIG": str(fresh / "user.npmrc"),
            "NPM_CONFIG_GLOBALCONFIG": str(fresh / "global.npmrc"),
            "NPM_CONFIG_OFFLINE": "true", "NPM_CONFIG_UPDATE_NOTIFIER": "false",
            "NPM_CONFIG_AUDIT": "false", "NPM_CONFIG_FUND": "false",
        }

    @classmethod
    def preflight(cls, root, home, fresh, env):
        desktop = root / "desktop"
        cls.run(root, env, ["/usr/bin/xcodebuild", "-version"], "xcode_required")
        node_check = ("const [major,minor]=process.versions.node.split('.').map(Number);"
                      "process.exit(major>22||(major===22&&minor>=13)?0:1)")
        cls.run(root, env, ["node", "-e", node_check], "node_required")
        cls.run(root, env, ["npm", "--version"], "npm_required")
        cls.run(root, env, ["cargo", "--version"], "rust_required")
        try:
            cls.npm_cache(desktop / "package-lock.json", home, fresh)
            cls.rust_cache(root, home, fresh)
        except (AttributeError, KeyError, TypeError, ValueError) as error:
            # Old formats lack whole tables. Damaged files may not parse.
            raise SourceError("unsupported_lockfile") from error
        except PermissionError as error:
            # A past sudo npm or cargo can leave files only root may read.
            raise SourceError("unsafe_dependency_cache") from error
        except OSError as error:
            # A full or failing disk can stop the copy into the fresh profile.
            raise SourceError("source_build_failed") from error
        cls.run(desktop, env, ["npm", "ci", "--offline", "--ignore-scripts", "--no-fund", "--no-audit"],
                "offline_npm_cache_required")
        for tree in (root, desktop / "src-tauri"):
            cls.run(tree, env, ["cargo", "metadata", "--format-version", "1", "--frozen",
                                "--filter-platform", "aarch64-apple-darwin"], "offline_cargo_cache_required")

    @staticmethod
    def read_script(path):
        try:
            return path.read_bytes()
        except OSError as error:
            raise SourceError("source_build_failed") from error

    @classmethod
    def bundle_flags(cls, root):
        # The checker belongs to the attested source release. Read its
        # option declarations without importing the downloaded script here.
        script = cls.read_script(root / "tests/desktop_bundle.py")
        return set(re.findall(rb"""\.add_argument\(\s*["'](--[a-z-]+)["']""", script))

    @classmethod
    @contextmanager
    def targets(cls, home, root, row, flags=None):
        # Only direct compiler targets into a private, disposable tree.
        # Keep Cargo discovery, the unpacked checkout, profiles, package
        # verification and the final archive inside the isolated workspace.
        if (os.name != "posix" or not shutil.rmtree.avoids_symlink_attacks
                or b"SPOOL_ENGINE_TARGET_DIR" not in cls.read_script(root / "desktop/scripts/engine.mjs")
                or b"--release" not in (flags if flags is not None else cls.bundle_flags(root))
                or not home.is_absolute() or ".." in home.parts):
            yield None
            return
        import fcntl
        with ExitStack() as stack:
            def directory(parent, part):
                fd = os.open(part, os.O_RDONLY | os.O_NOFOLLOW | os.O_DIRECTORY, dir_fd=parent)
                stack.callback(os.close, fd)
                return fd

            # Preserve the original temporary build on hosts without a
            # suitable private cache, or for releases predating the flags.
            try:
                parent = None
                for part in home.parts:
                    parent = directory(parent, part)
                base = home / "Library/Application Support/Spool/build-cache/v1"
                for part in ("", *base.relative_to(home).parts):
                    if part:
                        with suppress(FileExistsError):
                            os.mkdir(part, 0o700, dir_fd=parent)
                        parent = directory(parent, part)
                    info = os.fstat(parent)
                    mask = 0o077 if part in {"build-cache", "v1"} else 0o022
                    if info.st_uid != os.geteuid() or info.st_mode & mask:
                        raise OSError()
                name = "build-" + secrets.token_hex(16)
                os.mkdir(name, 0o700, dir_fd=parent)
            except OSError:
                yield None
                return

            try:
                build = directory(parent, name)
                target = base / name
                info = os.fstat(build)
            except OSError:
                with suppress(OSError):
                    os.rmdir(name, dir_fd=parent)
                yield None
                return
            try:
                same = False
                with suppress(OSError):
                    same = os.path.samestat(info, target.lstat())
                cls.check(same, "unsafe_dependency_cache")
                lease = os.open(".spool-build.json", os.O_RDWR | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                                0o600, dir_fd=build)
                stack.callback(os.close, lease)
                fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
                receipt = {"version": 1, "kind": "source-build-targets", "id": name,
                           "created_at": int(time.time()), "tag": row["tag"], "sha": row["sha"],
                           "platform": "macos", "dev": info.st_dev, "ino": info.st_ino}
                with os.fdopen(lease, "w", closefd=False) as out:
                    json.dump(receipt, out)
                    out.flush()
                    os.fsync(lease)
            except (OSError, SourceError) as error:
                # A cache without locks or free space is not suitable either.
                shutil.rmtree(name, ignore_errors=True, dir_fd=parent)
                if isinstance(error, OSError):
                    yield None
                    return
                raise
            token = _BUILD_LEASE.set(lease)
            try:
                yield target
            finally:
                _BUILD_LEASE.reset(token)
                # Retain the lease through normal success and failure cleanup.
                # A folder that is gone or busy must not cost the build result.
                with suppress(OSError):
                    if os.path.samestat(info, os.stat(name, dir_fd=parent, follow_symlinks=False)):
                        shutil.rmtree(name, ignore_errors=True, dir_fd=parent)

    @classmethod
    def build(cls, home, source, row, destination):
        cls.check(sys.platform == "darwin", "unsupported_platform")
        cls.check(sys.version_info >= (3, 11), "source_python_required")
        with ExitStack() as stack:
            try:
                # As with the targets, a busy folder must not cost the build result.
                tmp = stack.enter_context(tempfile.TemporaryDirectory(
                    prefix="spool-local-", ignore_cleanup_errors=True))
                work = Path(tmp).resolve()
                fresh, root, checked = work / "profile", work / "checkout", work / "tested"
                fresh.mkdir(mode=0o700)
                cls.unpack(source, row["tag"], row["sha"], root)
            except OSError as error:
                raise SourceError("source_build_failed") from error
            env = cls.env(home, fresh)
            cls.preflight(root, home, fresh, env)
            # Ask Tauri to sign ONLY the new local build for local use. No
            # downloaded executable or previously installed app is re-signed.
            # The private targets and the smoke checks share one read of the options.
            flags = cls.bundle_flags(root)
            with cls.targets(home, root, row, flags) as targets:
                local = dict(env, APPLE_SIGNING_IDENTITY="-")
                extra = []
                engine = "target/desktop-engine/release/spool"
                if targets is not None:
                    local.update(CARGO_TARGET_DIR=str(targets / "desktop"),
                                 SPOOL_ENGINE_TARGET_DIR=str(targets / "engine"))
                    extra = ["--release", targets / "desktop/release"]
                    engine = targets / "engine/release/spool"
                # Older archives still run both smoke tests. Only pass the
                # extra header checks to versions of the checker that accept them.
                if b"--target" in flags:
                    extra.extend(["--target", "aarch64-apple-darwin"])
                if b"--standalone" in flags:
                    extra.extend(["--standalone", engine])
                cls.run(root / "desktop", local, ["npm", "run", "package", "--", "--ci",
                        "--bundles", "app", "--", "--frozen"], "source_build_failed", 1800)
                python = [sys.executable, "-I", "-S", "-O"]
                cls.run(root, env, [*python, "tests/desktop_bundle.py", "app", *extra, "--out", checked],
                        "source_smoke_failed", 480)
                cls.run(root, env, [*python, "tests/platform_smoke.py", engine],
                        "source_smoke_failed", 300)
            package = checked / "Spool.app.zip"
            try:
                cls.check(not checked.is_symlink() and package.is_file() and not package.is_symlink()
                          and 0 < package.stat().st_size <= 192 * 1024 * 1024, "invalid_app")
                sums = checked / "SHA256SUMS"
                cls.check(sums.is_file() and not sums.is_symlink(), "digest_mismatch")
                with sums.open("rb") as stream:
                    # One extra byte catches trailing data without reading the rest.
                    line = stream.read(81)
                match = re.fullmatch(rb"([0-9a-f]{64})  Spool\.app\.zip\n", line)
                cls.check(match, "digest_mismatch")
                checksum = match[1].decode("ascii")
            except OSError as error:
                raise SourceError("source_build_failed") from error
            staged = destination.with_name(destination.name + "." + secrets.token_hex(16) + ".tmp")
            try:
                shutil.copyfile(package, staged)
                with staged.open("rb") as stream:
                    cls.check(hashlib.file_digest(stream, "sha256").hexdigest() == checksum,
                              "digest_mismatch")
                os.replace(staged, destination)
            except BaseException as error:
                with suppress(OSError):
                    staged.unlink(missing_ok=True)
                if isinstance(error, OSError):
                    raise SourceError("source_build_failed") from error
                raise
            return checksum
