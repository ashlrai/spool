"""Offline archive, dependency isolation and local development build tests."""

import base64
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import Mock, patch

import source_build as source
import spool_release as release

TAG = "v1.2.3"
SHA = "a" * 40
Builder = source.SourceBuild
Stop = source.SourceError


class SourceTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.source = self.root / "source.tar.gz"
        self.output = self.root / "output"
        self.files = {path: path.encode("ascii") for path in Builder.REQUIRED}
        self.files["src/lead.rs"] = b"module"
        self.files["adapters/browser/read.js"] = b"reader"

    def test_everything_the_code_embeds_is_in_the_archive(self):
        root = Path(__file__).resolve().parents[1]
        embeds = re.compile(r'include_(str|bytes|image)!\(\s*"([^"]+)"')
        self.assertTrue(Builder.allowed("docs/queue.md"))  # A macro makes the names of the pages.
        names = set()
        for file in [*root.glob("src/**/*.rs"), *root.glob("desktop/src-tauri/src/**/*.rs")]:
            for kind, name in embeds.findall(file.read_text(encoding="utf-8")):
                # Tauri looks for a picture from the folder of the manifest.
                base = root / "desktop/src-tauri" if kind == "image" else file.parent
                names.add((base / name).resolve().relative_to(root).as_posix())
        self.assertIn("adapters/worker.py", names)
        self.assertEqual([name for name in sorted(names) if not Builder.allowed(name)], [])
        # What only the tests of a file embed is not needed for a build.
        self.assertEqual([name for name in sorted(names) if Builder.TESTS.fullmatch(name)], [])

    def test_every_script_the_release_runs_on_the_archive_is_in_it(self):
        root = Path(__file__).resolve().parents[1]
        config = (root / ".github/workflows/release.yml").read_text(encoding="utf-8")
        names = []
        for step in config.split("\n      - "):
            at = re.search(r"working-directory: target/release-checkout/(\S+)", step)
            for name in re.findall(r"python3? -I -S -O (\S+)", step) if at else ():
                names.append((root / at[1] / name).resolve().relative_to(root).as_posix())
        self.assertIn("tests/desktop_launch.py", names)
        for name in names:  # It grows by what each script loads itself.
            self.assertTrue(Builder.allowed(name), name)
            code = (root / name).read_text(encoding="utf-8")
            beside = [Path(name).with_name(n).as_posix() for n in re.findall(r'with_name\("([^"]+\.py)"\)', code)]
            names += {*beside, *re.findall(r'ROOT / "([^"]+\.py)"', code)} - {*names}
        self.assertIn("tests/platform_smoke.py", names)

    def test_git_source_reads_only_the_selected_commit_and_regular_inputs(self):
        source = {**self.files, ".spool/private.json": b"private", "desktop/dist/app.js": b"compiled"}
        records = b"".join(f"100644 blob {SHA} {len(body)}\t{path}\0".encode()
                           for path, body in source.items())
        contents = io.BytesIO()
        with tarfile.open(fileobj=contents, mode="w", pax_headers={"comment": SHA}) as archive:
            for path, body in self.files.items():
                entry = tarfile.TarInfo(path)
                entry.size = len(body)
                archive.addfile(entry, io.BytesIO(body))
        with patch.object(release, "git_bytes", side_effect=[records, contents.getvalue()]) as git:
            self.assertEqual(release.source_files(SHA), self.files)
            self.assertEqual(git.call_args_list[0].args, ("ls-tree", "-r", "-l", "-z", SHA))
            self.assertEqual(git.call_args_list[1].args,
                             ("archive", "--format=tar", SHA, "--", *sorted(self.files)))
        for kind in (b"120000 blob", b"160000 commit"):
            with patch.object(release, "git_bytes", return_value=records.replace(b"100644 blob", kind, 1)):
                with self.assertRaisesRegex(release.ReleaseError, "symlinks"):
                    release.source_files(SHA)
        with patch.object(release, "git_bytes", return_value=records.replace(b"icon.ico", b"ignored.ico")):
            with self.assertRaisesRegex(release.ReleaseError, "Missing tracked build inputs"):
                release.source_files(SHA)

    def test_the_archive_leaves_out_tests_and_tells_a_release_when_it_is_full(self):
        def records(files):
            return b"".join(f"100644 blob {SHA} {size}\t{path}\0".encode() for path, size in files.items())
        files = {path: len(body) for path, body in self.files.items()}
        tests = {"adapters/test_worker.py": 9, "src/spec/tests.rs": 9, "desktop/src-tauri/src/bridge/tests.rs": 9}
        with patch.object(release, "git_bytes", side_effect=[records(files | tests), StopIteration]) as git:
            with self.assertRaises(StopIteration):
                release.source_files(SHA)
            self.assertEqual(git.call_args.args, ("archive", "--format=tar", SHA, "--", *sorted(files)))
        # Every version that people have reads this much and no more.
        full = Builder.SENT - sum(files.values())
        parts = {f"src/part{n}.rs": full // 5 for n in range(5)}
        for extra, fits in ((0, True), (5, False)):
            sizes = files | parts | {"src/part0.rs": full // 5 + extra}
            with patch.object(release, "git_bytes", side_effect=[records(sizes), StopIteration]):
                with self.assertRaises(StopIteration if fits else release.ReleaseError):
                    release.source_files(SHA)
        # This one can read more, so that a later release can send more.
        more = self.files | {f"src/part{n}.rs": bytes(Builder.SENT // 4) for n in range(5)}
        self.source.write_bytes(Builder.pack(more, TAG, SHA))
        self.assertEqual(Builder.unpack(self.source, TAG, SHA), more)

    def test_packing_and_checking_each_read_a_large_source_file_once(self):
        self.files["src/large.rs"] = bytes(Builder.MAX // 8)
        addfile, reads = tarfile.TarFile.addfile, []

        def count_reads(archive, entry, stream):
            if entry.name != f"Spool-{TAG}/src/large.rs":
                return addfile(archive, entry, stream)
            with patch.object(stream, "read", wraps=stream.read) as read:
                addfile(archive, entry, stream)
            reads.append(read.call_count)

        with patch.object(tarfile.TarFile, "addfile", count_reads):
            self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
            self.assertEqual(Builder.unpack(self.source, TAG, SHA), self.files)
        self.assertEqual(reads, [1, 1])

    def test_a_source_filename_must_fit_the_ustar_name_field(self):
        stem = "src/" + "x" * 97
        files = {**self.files, stem + ".rs": b"module"}
        self.source.write_bytes(Builder.pack(files, TAG, SHA))
        self.assertEqual(Builder.unpack(self.source, TAG, SHA), files)
        with self.assertRaisesRegex(Stop, "invalid_source"):
            Builder.pack({**self.files, stem + "x.rs": b"module"}, TAG, SHA)

    def test_deterministic_archive_and_canonical_manifest(self):
        blob = Builder.pack(self.files, TAG, SHA)
        self.assertEqual(blob, Builder.pack(dict(reversed(list(self.files.items()))), TAG, SHA))
        self.source.write_bytes(blob)
        with tarfile.open(self.source) as archive:
            manifest = json.loads(archive.extractfile(f"Spool-{TAG}/SOURCE.json").read())
            self.assertEqual(manifest["sha"], SHA)
            self.assertEqual(manifest["tag"], TAG)
            self.assertEqual(manifest["files"], {name: hashlib.sha256(data).hexdigest()
                                                for name, data in self.files.items()})
            self.assertTrue(all(i.isreg() and i.mtime == 0 and i.mode == 0o644 for i in archive))
        Builder.unpack(self.source, TAG, SHA, self.output)
        result = {p.relative_to(self.output).as_posix(): p.read_bytes()
                  for p in self.output.rglob("*") if p.is_file()}
        self.assertEqual(result, self.files)

    def test_archived_checker_loads_with_only_required_build_inputs(self):
        files = {name: (release.ROOT / name).read_bytes() for name in Builder.REQUIRED}
        self.source.write_bytes(Builder.pack(files, TAG, SHA))
        Builder.unpack(self.source, TAG, SHA, self.output)
        flags = Builder.bundle_flags(self.output)
        self.assertTrue({b"--target", b"--release", b"--standalone"} <= flags)
        result = subprocess.run(
            [sys.executable, "-B", "-I", "-S", "-O", "tests/desktop_bundle.py", "--help"],
            cwd=self.output, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, timeout=20, check=True,
        )
        for target in release.PLATFORMS:
            self.assertIn(target.encode("ascii"), result.stdout)

    def test_mismatched_source_commit_manifest_or_member_never_writes_a_checkout(self):
        blob = Builder.pack(self.files, TAG, SHA)
        self.source.write_bytes(blob)
        for tag, sha in ((TAG, "b"*40), ("v2.0.0", SHA)):
            with self.assertRaises(Stop):
                Builder.unpack(self.source, tag, sha, self.output)
        changed = gzip.decompress(blob).replace(b"module", b"writer")
        self.source.write_bytes(gzip.compress(changed))
        with self.assertRaises(Stop):
            Builder.unpack(self.source, TAG, SHA, self.output)
        self.assertFalse(self.output.exists())

    def test_damaged_compressed_data_is_reported_as_an_invalid_source(self):
        blob = Builder.pack(self.files, TAG, SHA)
        # Keep the 10-byte gzip header. 0xff starts an impossible block.
        self.source.write_bytes(blob[:10] + b"\xff" + blob[11:])
        with self.assertRaisesRegex(Stop, "invalid_source"):
            Builder.unpack(self.source, TAG, SHA, self.output)
        self.assertFalse(self.output.exists())

    def test_a_failed_checkout_is_removed_so_the_next_try_can_start(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        opening = Path.open

        def full_disk(file, *args, **kwargs):
            if file == self.output / "src/main.rs":
                raise OSError(28, "No space left on device")
            return opening(file, *args, **kwargs)

        with patch.object(Path, "open", full_disk), self.assertRaisesRegex(OSError, "No space"):
            Builder.unpack(self.source, TAG, SHA, self.output)
        self.assertFalse(self.output.exists())
        Builder.unpack(self.source, TAG, SHA, self.output)
        self.assertEqual((self.output / "src/main.rs").read_bytes(), b"src/main.rs")

    def test_unpack_checks_each_source_path_once(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        with patch.object(Builder, "allowed", wraps=Builder.allowed) as allowed:
            self.assertEqual(Builder.unpack(self.source, TAG, SHA), self.files)
        self.assertCountEqual([c.args[0] for c in allowed.call_args_list], self.files)

    def test_unpack_creates_each_checkout_directory_once(self):
        files = {**self.files, **{f"src/mod_{i}.rs": b"fn main() {}" for i in range(200)}}
        self.source.write_bytes(Builder.pack(files, TAG, SHA))
        making, calls = Path.mkdir, 0

        def count_mkdir(path, *args, **kwargs):
            nonlocal calls
            calls += 1
            return making(path, *args, **kwargs)

        with patch.object(Path, "mkdir", count_mkdir):
            Builder.unpack(self.source, TAG, SHA, self.output)
        self.assertLessEqual(calls, 15)
        self.assertEqual((self.output / "src/mod_199.rs").read_bytes(), b"fn main() {}")

    def test_unpack_does_not_repeat_intermediate_directory_creation(self):
        deep = self.output / "desktop/src-tauri/src/deep"
        files = {**self.files,
                 "desktop/src-tauri/src/deep/nested/main.rs": b"nested",
                 "desktop/src-tauri/src/deep/util.rs": b"util"}
        self.source.write_bytes(Builder.pack(files, TAG, SHA))
        making, repeated = Path.mkdir, []

        def record_mkdir(path, *args, **kwargs):
            if path == deep and path.exists():
                repeated.append(path)
            return making(path, *args, **kwargs)

        with patch.object(Path, "mkdir", record_mkdir):
            Builder.unpack(self.source, TAG, SHA, self.output)
        self.assertEqual(repeated, [])
        self.assertEqual((deep / "util.rs").read_bytes(), b"util")

    def test_path_traversal_links_hidden_files_and_case_collisions_are_refused(self):
        excluded = ["src/../attack.rs", "/src/a.rs", "desktop/src/.env", "src/.git/config",
                    "src/other\\a.rs", "desktop/node_modules/demo.ts", "src/target/a.rs",
                    "src/Target/a.rs", "desktop/src/Node_Modules/demo.ts", "src/GEN/a.rs",
                    "desktop/src/Dist/app.mjs", "adapters/__PyCache__/worker.py",
                    "desktop/src/../../private.ts", "src/Lead.rs", "desktop/.npmrc",
                    "src/lead.rs/nested.rs", "src/Lead.rs/nested.rs",
                    "adapters/.spool/probe.py", "desktop/src-tauri/binaries/spool"]
        for name in excluded:
            with self.subTest(name=name), self.assertRaises(Stop):
                Builder.pack({**self.files, name:b"unexpected"}, TAG, SHA)
        for kind in (tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.CHRTYPE, tarfile.FIFOTYPE):
            with tarfile.open(self.source, "w:gz") as archive:
                entry = tarfile.TarInfo(f"Spool-{TAG}/src/lead.rs")
                entry.type = kind
                entry.linkname = "../../file"
                archive.addfile(entry)
            with self.assertRaises(Stop):
                Builder.unpack(self.source, TAG, SHA, self.output)
        self.assertFalse(self.output.exists())

    def test_a_cache_file_removed_during_the_copy_is_skipped(self):
        home = self.root / "operator"
        home.mkdir()
        cached = home / "cached.tar"
        cached.write_bytes(b"cache")
        opening = Path.open

        def remove_first(file, *args, **kwargs):
            if file == cached:
                cached.unlink()
            return opening(file, *args, **kwargs)

        with patch.object(Path, "open", remove_first):
            Builder.copy_cache(cached, self.output / "cached.tar")
        self.assertFalse((self.output / "cached.tar").exists())

    @unittest.skipUnless(os.name == "posix", "symlinks")
    def test_a_broken_symlink_in_the_dependency_cache_is_refused(self):
        home = self.root / "operator"
        home.mkdir()
        cached = home / "cached.tar"
        cached.symlink_to(home / "missing.tar")
        with self.assertRaisesRegex(Stop, "unsafe_dependency_cache"):
            Builder.copy_cache(cached, self.output / "cached.tar")
        self.assertFalse((self.output / "cached.tar").exists())

    @unittest.skipUnless(os.name == "posix", "hard links")
    def test_a_hard_link_in_the_dependency_cache_is_refused(self):
        private = self.root / "private"
        private.write_bytes(b"private")
        cached = self.root / "serde"
        os.link(private, cached)
        with self.assertRaisesRegex(Stop, "unsafe_dependency_cache"):
            Builder.copy_cache(cached, self.output)
        self.assertFalse(self.output.exists())

    def test_a_cache_path_below_a_regular_file_is_skipped(self):
        home = self.root / "operator"
        home.mkdir()
        (home / ".cargo").write_bytes(b"file")
        blocked = home / ".cargo/config.toml"
        Builder.copy_cache(blocked, self.output / "config.toml")
        cached = home / "cached.tar"
        cached.write_bytes(b"cache")
        error = NotADirectoryError("not a directory")
        opening = Path.open

        def blocked(file, *args, **kwargs):
            if file == self.output / "cached.tar":
                raise error
            return opening(file, *args, **kwargs)

        with patch.object(Path, "open", blocked):
            Builder.copy_cache(cached, self.output / "cached.tar")
        self.assertFalse((self.output / "config.toml").exists())
        self.assertFalse((self.output / "cached.tar").exists())

    def test_copy_cache_creates_a_shared_destination_directory_once(self):
        cached = self.root / "cached.tar"
        cached.write_bytes(b"cache")
        making, calls = Path.mkdir, 0

        def count_mkdir(path, *args, **kwargs):
            nonlocal calls
            if path == self.output:
                calls += 1
            return making(path, *args, **kwargs)

        with patch.object(Path, "mkdir", count_mkdir):
            Builder.copy_cache(cached, self.output / "one.tar")
            Builder.copy_cache(cached, self.output / "two.tar")
        self.assertEqual(calls, 1)
        self.assertEqual((self.output / "two.tar").read_bytes(), b"cache")

    def test_a_failed_cache_cleanup_does_not_hide_a_digest_mismatch(self):
        cached = self.root / "cached.tar"
        cached.write_bytes(b"changed")
        checksum = hashlib.sha256(b"pinned").hexdigest()
        with patch.object(Path, "unlink", side_effect=PermissionError("busy")) as remove, \
                self.assertRaisesRegex(Stop, "dependency_digest_mismatch"):
            Builder.copy_cache(cached, self.output, checksum)
        remove.assert_called_once()

    def test_copy_cache_hashes_a_large_dependency_in_two_chunks(self):
        cached = self.root / "cached.tar"
        body = b"abc" * (1024 * 1024)
        cached.write_bytes(body)
        digest = Mock(wraps=hashlib.sha256())
        with patch.object(hashlib, "new", return_value=digest):
            Builder.copy_cache(cached, self.output, hashlib.sha256(body).hexdigest())
        self.assertEqual(digest.update.call_count, 2)
        self.assertEqual(self.output.read_bytes(), body)

    def test_copy_cache_reads_a_large_dependency_in_large_chunks(self):
        cached = self.root / "cached.tar"
        body = b"a" * (10 * shutil.COPY_BUFSIZE + 1)
        cached.write_bytes(body)
        copyfileobj = shutil.copyfileobj
        readers = []

        class CountedReader:
            def __init__(self, stream):
                self.stream = stream
                self.reads = 0

            def read(self, size=-1):
                self.reads += 1
                return self.stream.read(size)

        def count_reads(source_file, dest_file, length=0):
            reader = CountedReader(source_file)
            readers.append(reader)
            return copyfileobj(reader, dest_file, length)

        with patch.object(shutil, "copyfileobj", count_reads):
            Builder.copy_cache(cached, self.output)
        chunk = min(2 * 1024 * 1024, len(body))
        self.assertEqual(readers[0].reads, (len(body) + chunk - 1) // chunk + 1)
        self.assertEqual(self.output.read_bytes(), body)

    def test_copy_cache_stats_each_source_file_once(self):
        home = self.root / "operator"
        home.mkdir()
        cached = home / "cached.tar"
        cached.write_bytes(b"cache")
        stat_fn, calls = os.stat, 0

        def count_stat(path, *args, **kwargs):
            nonlocal calls
            if isinstance(path, (str, os.PathLike)) and Path(path) == cached:
                calls += 1
            return stat_fn(path, *args, **kwargs)

        with patch("os.stat", side_effect=count_stat):
            Builder.copy_cache(cached, self.output / "cached.tar")
            Builder.copy_cache(home / "missing.tar", self.output / "missing.tar")
        self.assertEqual(calls, 1)

    def test_only_pinned_integrity_matched_npm_content_moves_into_the_fresh_profile(self):
        home = self.root / "operator"
        data = b"pinned"
        checksum = hashlib.sha512(data).digest()
        key = checksum.hex()
        path = Path(".npm/_cacache/content-v2/sha512") / key[:2] / key[2:4] / key[4:]
        (home / path).parent.mkdir(parents=True)
        (home / path).write_bytes(data)
        (home / ".npmrc").write_bytes(b"private")
        spec = {"resolved":"https://registry.npmjs.org/x/-/x.tgz",
                "integrity":"sha512-" + base64.b64encode(checksum).decode()}
        lock = self.root / "package-lock.json"
        lock.write_text(json.dumps({"lockfileVersion":3,"packages":{"node_modules/x":spec}}))
        Builder.npm_cache(lock, home, self.output)
        self.assertEqual((self.output / path).read_bytes(), data)
        self.assertEqual(len([p for p in self.output.rglob("*") if p.is_file()]), 1)
        (home / path).write_bytes(b"changed")
        with self.assertRaisesRegex(Stop, "dependency_digest_mismatch"):
            Builder.npm_cache(lock, home, self.output)
        self.assertFalse((self.output / path).exists())
        spec["resolved"] = "file:../x"
        lock.write_text(json.dumps({"lockfileVersion":3,"packages":{"node_modules/x":spec}}))
        with self.assertRaisesRegex(Stop, "unsupported_lockfile"):
            Builder.npm_cache(lock, home, self.output)

    def test_npm_content_that_several_folders_share_is_copied_once(self):
        home, packages, paths = self.root / "operator", {}, {}
        for name in ("x", "y"):
            data = name.encode("ascii")
            checksum = hashlib.sha512(data).digest()
            key = checksum.hex()
            path = Path(".npm/_cacache/content-v2/sha512") / key[:2] / key[2:4] / key[4:]
            (home / path).parent.mkdir(parents=True)
            (home / path).write_bytes(data)
            paths[path] = data
            spec = {"resolved": f"https://registry.npmjs.org/{name}/-/{name}.tgz",
                    "integrity": "sha512-" + base64.b64encode(checksum).decode()}
            packages[f"node_modules/{name}"] = packages[f"node_modules/z/node_modules/{name}"] = spec
        lock = self.root / "package-lock.json"
        lock.write_text(json.dumps({"lockfileVersion": 3, "packages": packages}))
        with patch.object(Builder, "copy_cache", wraps=Builder.copy_cache) as copy, \
                patch.object(base64, "b64decode", wraps=base64.b64decode) as decode:
            Builder.npm_cache(lock, home, self.output)
        self.assertEqual(decode.call_count, 2)
        self.assertEqual(copy.call_count, 2)
        for path, data in paths.items():
            self.assertEqual((self.output / path).read_bytes(), data)

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_rust_index_cache_is_checked_once_per_crate_name(self):
        home = self.root / "operator"
        registry = Path(".cargo/registry")
        index = "index.crates.io-1949cf8c6b5b557f"
        checksum = hashlib.sha256(b"crate").hexdigest()
        meta = registry / "index" / index / ".cache/se/rd/serde"
        (home / meta).parent.mkdir(parents=True)
        (home / meta).write_bytes(b"index")
        for version in ("1.0.0", "2.0.0"):
            crate = home / registry / "cache" / index / f"serde-{version}.crate"
            crate.parent.mkdir(parents=True, exist_ok=True)
            crate.write_bytes(b"crate")
        entries = [
            f'[[package]]\nname = "{name}"\nversion = "{version}"\n'
            f'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
            f'checksum = "{checksum}"\n'
            for name in ("serde", "win") for version in ("1.0.0", "2.0.0")
        ]
        (self.root / "Cargo.lock").write_text("version = 4\n\n" + "\n".join(entries))
        tauri = self.root / "desktop/src-tauri"
        tauri.mkdir(parents=True)
        (tauri / "Cargo.lock").write_text("version = 4\npackage = []\n")
        with patch.object(Builder, "copy_cache", wraps=Builder.copy_cache) as copy:
            Builder.rust_cache(self.root, home, self.output)
        self.assertEqual(copy.call_count, 6)
        self.assertEqual((self.output / meta).read_bytes(), b"index")

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_conflicting_case_variant_cargo_checksums_are_refused(self):
        first = hashlib.sha256(b"crate-a").hexdigest()
        second = hashlib.sha256(b"crate-b").hexdigest()
        (self.root / "Cargo.lock").write_text(
            'version = 4\n\n[[package]]\nname = "serde"\nversion = "1.0.0"\n'
            f'source = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "{first}"\n'
        )
        tauri = self.root / "desktop/src-tauri"
        tauri.mkdir(parents=True)
        (tauri / "Cargo.lock").write_text(
            'version = 4\n\n[[package]]\nname = "SERDE"\nversion = "1.0.0"\n'
            f'source = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "{second}"\n'
        )
        with self.assertRaisesRegex(Stop, "unsupported_lockfile"):
            Builder.rust_cache(self.root, self.root / "operator", self.output)

    def test_npm_packages_cannot_be_placed_outside_node_modules(self):
        spec = {"resolved": "https://registry.npmjs.org/x/-/x.tgz",
                "integrity": "sha512-" + base64.b64encode(hashlib.sha512(b"pinned").digest()).decode()}
        lock = self.root / "package-lock.json"
        lock.write_text(json.dumps({"lockfileVersion": 3, "packages": {"": {}, "node_modules/x/node_modules/@scope/y": spec}}))
        Builder.npm_cache(lock, self.root, self.output)
        for key in ("../../profile/x", "/tmp/x", "node_modules/../../x", "node_modules/x/..", "src/x",
                    "node_modules/", "node_modules/.", "node_modules//x", "node_modules/./x",
                    "node_modules/x\0y", "node_modules/" + "x" * 256,
                    "node_modules/x" + "/node_modules/x" * 80,
                    "node_modules/.bin", "node_modules/.BIN",
                    "node_modules/x/node_modules/.bin/y"):
            lock.write_text(json.dumps({"lockfileVersion": 3, "packages": {"node_modules/x": spec, key: spec}}))
            with self.subTest(key=key), self.assertRaisesRegex(Stop, "unsupported_lockfile"):
                Builder.npm_cache(lock, self.root, self.output)

    def test_npm_package_paths_that_differ_only_in_case_are_refused(self):
        packages = {}
        for key, name in (("node_modules/x", "x"), ("node_modules/X", "X")):
            checksum = hashlib.sha512(name.encode("ascii")).digest()
            packages[key] = {"resolved": f"https://registry.npmjs.org/{name}/-/{name}.tgz",
                             "integrity": "sha512-" + base64.b64encode(checksum).decode()}
        lock = self.root / "package-lock.json"
        lock.write_text(json.dumps({"lockfileVersion": 3, "packages": packages}))
        with self.assertRaisesRegex(Stop, "unsupported_lockfile"):
            Builder.npm_cache(lock, self.root, self.output)

    def test_linked_npm_packages_are_refused(self):
        spec = {"resolved": "https://registry.npmjs.org/x/-/x.tgz",
                "integrity": "sha512-" + base64.b64encode(hashlib.sha512(b"pinned").digest()).decode(),
                "link": True}
        lock = self.root / "package-lock.json"
        lock.write_text(json.dumps({"lockfileVersion": 3, "packages": {"node_modules/x": spec}}))
        with self.assertRaisesRegex(Stop, "unsupported_lockfile"):
            Builder.npm_cache(lock, self.root, self.output)

    def test_unsupported_npm_lockfile_versions_are_refused(self):
        lock = self.root / "package-lock.json"
        for version in (2, 3):
            lock.write_text(json.dumps({"lockfileVersion": version, "packages": {}}))
            Builder.npm_cache(lock, self.root, self.output)
        for version in (1, 4, "3"):
            lock.write_text(json.dumps({"lockfileVersion": version, "packages": {}}))
            with self.subTest(version=version), self.assertRaisesRegex(Stop, "unsupported_lockfile"):
                Builder.npm_cache(lock, self.root, self.output)

    def test_an_npm_lockfile_without_a_version_is_refused(self):
        lock = self.root / "package-lock.json"
        lock.write_text(json.dumps({"packages": {}, "dependencies": {"x": {"version": "1.0.0"}}}))
        with self.assertRaisesRegex(Stop, "unsupported_lockfile"):
            Builder.npm_cache(lock, self.root, self.output)

    def test_an_npm_lockfile_that_exceeds_the_json_recursion_limit_is_refused(self):
        lock = self.root / "package-lock.json"
        lock.write_text('{"packages":{}}')
        with patch.object(json, "loads", side_effect=RecursionError) as parse, \
                self.assertRaisesRegex(Stop, "unsupported_lockfile"):
            Builder.npm_cache(lock, self.root, self.output)
        parse.assert_called_once_with(lock.read_bytes())

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_a_cargo_lockfile_that_exceeds_the_parser_recursion_limit_is_refused(self):
        import tomllib
        cargo = self.root / "Cargo.lock"
        cargo.write_text("version = 4\npackage = []\n")
        with patch.object(tomllib, "load", side_effect=RecursionError), \
                self.assertRaisesRegex(Stop, "unsupported_lockfile"):
            Builder.rust_cache(self.root, self.root, self.output)

    def test_a_damaged_or_outdated_lockfile_is_reported_as_unsupported(self):
        lock, cargo = self.root / "desktop/package-lock.json", self.root / "Cargo.lock"
        lock.parent.mkdir()
        cases = [(lock, body) for body in ('{"packages"', '{"lockfileVersion":1}', "[]",
                                           '{"packages":{"node_modules/x":null}}')]
        if sys.version_info >= (3, 11):
            cases += [(cargo, body) for body in ("[[package", '[[package]]\nname = "x"\n', "version = 4\n",
                                                 'version = 4\n[package]\nname = "x"\n',
                                                 'version = 4\npackage = ["x"]\n')]
        for file, body in cases:
            lock.write_text('{"lockfileVersion":3,"packages":{}}')
            file.write_text(body)
            with self.subTest(file=file.name, body=body), patch.object(Builder, "run"), \
                    self.assertRaisesRegex(Stop, "unsupported_lockfile"):
                Builder.preflight(self.root, self.root / "operator", self.output, {})

    def test_an_unreadable_dependency_cache_is_reported_as_unsafe(self):
        home, lock = self.root / "operator", self.root / "desktop/package-lock.json"
        checksum = hashlib.sha512(b"pinned").digest()
        key = checksum.hex()
        file = home / ".npm/_cacache/content-v2/sha512" / key[:2] / key[2:4] / key[4:]
        file.parent.mkdir(parents=True)
        file.write_bytes(b"pinned")
        spec = {"resolved": "https://registry.npmjs.org/x/-/x.tgz",
                "integrity": "sha512-" + base64.b64encode(checksum).decode()}
        lock.parent.mkdir()
        lock.write_text(json.dumps({"lockfileVersion": 3, "packages": {"node_modules/x": spec}}))
        with patch.object(Builder, "run"), \
                patch("shutil.copyfileobj", side_effect=PermissionError("root only")) as copy, \
                self.assertRaisesRegex(Stop, "unsafe_dependency_cache"):
            Builder.preflight(self.root, home, self.output, {})
        copy.assert_called_once()

    def test_a_full_disk_while_copying_the_cache_is_reported_as_a_failed_build(self):
        home, lock = self.root / "operator", self.root / "desktop/package-lock.json"
        checksum = hashlib.sha512(b"pinned").digest()
        key = checksum.hex()
        file = home / ".npm/_cacache/content-v2/sha512" / key[:2] / key[2:4] / key[4:]
        file.parent.mkdir(parents=True)
        file.write_bytes(b"pinned")
        spec = {"resolved": "https://registry.npmjs.org/x/-/x.tgz",
                "integrity": "sha512-" + base64.b64encode(checksum).decode()}
        lock.parent.mkdir()
        lock.write_text(json.dumps({"lockfileVersion": 3, "packages": {"node_modules/x": spec}}))
        with patch.object(Builder, "run"), \
                patch("shutil.copyfileobj", side_effect=OSError(28, "No space left on device")) as copy, \
                self.assertRaisesRegex(Stop, "source_build_failed"):
            Builder.preflight(self.root, home, self.output, {})
        copy.assert_called_once()

    def test_offline_preflight_uses_no_operator_config_or_unverified_scripts(self):
        home, fresh = self.root / "operator", self.root / "fresh"
        with patch.dict(os.environ, {"TOKEN":"private", "CARGO_HOME":"external", "NPM_TOKEN":"hidden"}):
            env = Builder.env(home, fresh)
        self.assertEqual(env["HOME"], str(fresh))
        self.assertEqual(env["CARGO_HOME"], str(fresh / ".cargo"))
        self.assertTrue(env["NPM_CONFIG_OFFLINE"] == env["CARGO_NET_OFFLINE"] == "true")
        self.assertNotIn("TOKEN", env)
        self.assertNotIn("NPM_TOKEN", env)
        with patch.object(Builder, "npm_cache"), patch.object(Builder, "rust_cache"), \
                patch.object(Builder, "run") as command:
            Builder.preflight(self.root, home, fresh, env)
        commands = [c.args[2] for c in command.call_args_list]
        self.assertIn(["npm", "ci", "--offline", "--ignore-scripts", "--no-fund", "--no-audit"], commands)
        self.assertEqual(sum("--frozen" in argv for argv in commands), 2)

    @unittest.skipUnless(shutil.which("node"), "Node required for desktop")
    def test_preflight_matches_the_desktop_node_floor(self):
        with patch.object(Builder, "npm_cache"), patch.object(Builder, "rust_cache"), \
                patch.object(Builder, "run") as command:
            Builder.preflight(self.root, self.root, self.root, {})
        check = next(c.args[2][2] for c in command.call_args_list if c.args[2][:2] == ["node", "-e"])
        for version, code in [("21.15.0", 1), ("22.12.9", 1), ("22.13.0", 0), ("24.0.0", 0)]:
            script = check.replace("process.versions.node", json.dumps(version))
            self.assertEqual(subprocess.run(["node", "-e", script], timeout=60).returncode, code)

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_source_build_checks_both_local_engines_and_only_signs_at_compile_time(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        calls = []
        package = b"fixture-local-zip"
        digest = hashlib.sha256(package).hexdigest()
        def fake_run(root, env, argv, reason, timeout):
            calls.append((argv, env))
            if "tests/desktop_bundle.py" in argv:
                folder = Path(argv[-1])
                folder.mkdir()
                (folder / "Spool.app.zip").write_bytes(package)
                (folder / "SHA256SUMS").write_text(f"{digest}  Spool.app.zip\n", newline="\n")
        hashing = Mock(wraps=hashlib.file_digest)
        with patch.object(source.sys, "platform", "darwin"), patch.object(Builder, "preflight"), \
                patch.object(Builder, "run", side_effect=fake_run), \
                patch.object(hashlib, "file_digest", hashing):
            result = Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertEqual(hashing.call_count, 1)
        self.assertEqual(result, digest)
        self.assertEqual(len(calls), 3)
        self.assertEqual(calls[0][0], ["npm", "run", "package", "--", "--ci", "--bundles", "app", "--", "--frozen"])
        self.assertEqual(calls[0][1]["APPLE_SIGNING_IDENTITY"], "-")
        self.assertIn("tests/desktop_bundle.py", calls[1][0])
        # The original archive predates flags for alternate targets and
        # standalone inspection. Both smoke checks must still run.
        self.assertEqual(calls[1][0][4:-1], ["tests/desktop_bundle.py", "app", "--out"])
        self.assertEqual(calls[2][0][4:], ["tests/platform_smoke.py", "target/desktop-engine/release/spool"])
        self.assertFalse(any("APPLE_SIGNING_IDENTITY" in env for _, env in calls[1:]))
        self.assertEqual(self.output.read_bytes(), package)

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_current_checker_receives_the_same_standalone_path_as_the_smoke_test(self):
        self.files["tests/desktop_bundle.py"] = (release.ROOT / "tests/desktop_bundle.py").read_bytes()
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        calls = []

        def simulate(root, env, argv, reason, timeout):
            calls.append(argv)
            if "tests/desktop_bundle.py" in argv:
                folder = Path(argv[-1])
                folder.mkdir()
                (folder / "Spool.app.zip").write_bytes(b"package")
                checksum = hashlib.sha256(b"package").hexdigest()
                (folder / "SHA256SUMS").write_text(checksum + "  Spool.app.zip\n", newline="\n")

        with patch.object(source.sys, "platform", "darwin"), patch.object(Builder, "preflight"), \
                patch.object(Builder, "run", side_effect=simulate):
            Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertEqual(calls[1][4:-1], ["tests/desktop_bundle.py", "app", "--target",
                                          "aarch64-apple-darwin", "--standalone", calls[2][-1], "--out"])
        self.assertEqual(calls[2][-2:], ["tests/platform_smoke.py", "target/desktop-engine/release/spool"])

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_a_missing_or_corrupt_checksum_file_is_reported_as_a_digest_mismatch(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        line = hashlib.sha256(b"package").hexdigest().encode("ascii") + b"  Spool.app.zip\n"
        opening, reads = Path.open, []

        class CountedSums(io.BufferedReader):
            def read(self, size=-1):
                data = super().read(size)
                reads.append(len(data))
                return data

        def count_sums(file, mode="r", *args, **kwargs):
            if file.name == "Spool.app.zip" and mode == "rb":
                self.assertTrue(file.with_name("SHA256SUMS").is_file(),
                                "read the package without a checksum file")
            if file.name == "SHA256SUMS" and mode == "rb":
                return CountedSums(io.FileIO(file, mode))
            return opening(file, mode, *args, **kwargs)

        for body in (None, b"\xff", line * 1024):
            def simulate(root, env, argv, reason, timeout, body=body):
                if "tests/desktop_bundle.py" in argv:
                    folder = Path(argv[-1])
                    folder.mkdir()
                    (folder / "Spool.app.zip").write_bytes(b"package")
                    if body is not None:
                        (folder / "SHA256SUMS").write_bytes(body)
            with self.subTest(size=len(body) if body is not None else None), \
                    patch.object(source.sys, "platform", "darwin"), patch.object(Path, "open", count_sums), \
                    patch.object(Builder, "preflight"), patch.object(Builder, "run", side_effect=simulate), \
                    self.assertRaisesRegex(Stop, "digest_mismatch"):
                Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertEqual(reads, [1, len(line) + 1])
        self.assertFalse(self.output.exists())

    @unittest.skipUnless(os.name == "posix" and sys.version_info >= (3, 11), "macOS source build")
    def test_the_final_copy_does_not_write_through_a_linked_destination(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        package = b"fixture-local-zip"
        digest = hashlib.sha256(package).hexdigest()
        outside = self.root / "outside"
        outside.write_bytes(b"keep")
        self.output.symlink_to(outside)

        def simulate(root, env, argv, reason, timeout):
            if "tests/desktop_bundle.py" in argv:
                folder = Path(argv[-1])
                folder.mkdir()
                (folder / "Spool.app.zip").write_bytes(package)
                (folder / "SHA256SUMS").write_text(f"{digest}  Spool.app.zip\n")

        with patch.object(source.sys, "platform", "darwin"), patch.object(Builder, "preflight"), \
                patch.object(Builder, "run", side_effect=simulate):
            result = Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertEqual(result, digest)
        self.assertFalse(self.output.is_symlink())
        self.assertEqual(self.output.read_bytes(), package)
        self.assertEqual(outside.read_bytes(), b"keep")

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_an_empty_checked_package_does_not_replace_a_working_build(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        self.output.write_bytes(b"previous build")
        digest = hashlib.sha256(b"").hexdigest()

        def simulate(root, env, argv, reason, timeout):
            if "tests/desktop_bundle.py" in argv:
                folder = Path(argv[-1])
                folder.mkdir()
                (folder / "Spool.app.zip").write_bytes(b"")
                (folder / "SHA256SUMS").write_text(f"{digest}  Spool.app.zip\n", newline="\n")

        with patch.object(source.sys, "platform", "darwin"), patch.object(Builder, "preflight"), \
                patch.object(Builder, "run", side_effect=simulate), \
                self.assertRaisesRegex(Stop, "invalid_app"):
            Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertEqual(self.output.read_bytes(), b"previous build")

    @unittest.skipUnless(os.name == "posix" and sys.version_info >= (3, 11), "macOS source build")
    def test_a_linked_checked_directory_is_refused(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        package = b"outside-zip"
        digest = hashlib.sha256(package).hexdigest()
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "Spool.app.zip").write_bytes(package)
        (outside / "SHA256SUMS").write_text(f"{digest}  Spool.app.zip\n", newline="\n")

        def simulate(root, env, argv, reason, timeout):
            if "tests/desktop_bundle.py" in argv:
                Path(argv[-1]).symlink_to(outside, target_is_directory=True)

        with patch.object(source.sys, "platform", "darwin"), patch.object(Builder, "preflight"), \
                patch.object(Builder, "run", side_effect=simulate), \
                self.assertRaisesRegex(Stop, "invalid_app"):
            Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertFalse(self.output.exists())

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_a_full_disk_during_the_final_copy_is_reported_as_a_failed_build(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        package = b"fixture-local-zip"
        digest = hashlib.sha256(package).hexdigest()

        def simulate(root, env, argv, reason, timeout):
            if "tests/desktop_bundle.py" in argv:
                folder = Path(argv[-1])
                folder.mkdir()
                (folder / "Spool.app.zip").write_bytes(package)
                (folder / "SHA256SUMS").write_text(f"{digest}  Spool.app.zip\n", newline="\n")

        with patch.object(source.sys, "platform", "darwin"), patch.object(Builder, "preflight"), \
                patch.object(Builder, "run", side_effect=simulate), \
                patch("shutil.copyfile", side_effect=OSError(28, "No space left on device")), \
                self.assertRaisesRegex(Stop, "source_build_failed"):
            Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertFalse(self.output.exists())
        self.assertEqual(list(self.root.glob("output.*.tmp")), [])

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_an_unwritable_destination_directory_is_reported_as_a_failed_build(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        package = b"fixture-local-zip"
        digest = hashlib.sha256(package).hexdigest()

        def simulate(root, env, argv, reason, timeout):
            if "tests/desktop_bundle.py" in argv:
                folder = Path(argv[-1])
                folder.mkdir()
                (folder / "Spool.app.zip").write_bytes(package)
                (folder / "SHA256SUMS").write_text(f"{digest}  Spool.app.zip\n", newline="\n")

        unlink = Path.unlink

        def refuse_staged(file, *args, **kwargs):
            if file.parent == self.root and file.name.startswith(self.output.name + "."):
                raise PermissionError(13, "Permission denied")
            return unlink(file, *args, **kwargs)

        with patch.object(source.sys, "platform", "darwin"), patch.object(Builder, "preflight"), \
                patch.object(Builder, "run", side_effect=simulate), \
                patch("shutil.copyfile", side_effect=PermissionError(13, "Permission denied")), \
                patch.object(Path, "unlink", refuse_staged), \
                self.assertRaisesRegex(Stop, "source_build_failed"):
            Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertFalse(self.output.exists())

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_a_full_disk_during_checkout_is_reported_as_a_failed_build(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        opening = Path.open

        def full_disk(file, *args, **kwargs):
            if file.name == "main.rs" and "xb" in args:
                raise OSError(28, "No space left on device")
            return opening(file, *args, **kwargs)

        with patch.object(source.sys, "platform", "darwin"), patch.object(Path, "open", full_disk), \
                self.assertRaisesRegex(Stop, "source_build_failed"):
            Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertFalse(self.output.exists())

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_an_unreadable_checked_package_is_reported_as_a_failed_build(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        package = b"fixture-local-zip"
        digest = hashlib.sha256(package).hexdigest()

        def simulate(root, env, argv, reason, timeout):
            if "tests/desktop_bundle.py" in argv:
                folder = Path(argv[-1])
                folder.mkdir()
                (folder / "Spool.app.zip").write_bytes(package)
                (folder / "SHA256SUMS").write_text(f"{digest}  Spool.app.zip\n", newline="\n")

        opening = open

        def unreadable(file, *args, **kwargs):
            if Path(file).name == "Spool.app.zip" and "rb" in args:
                raise OSError(5, "Input/output error")
            return opening(file, *args, **kwargs)

        with patch.object(source.sys, "platform", "darwin"), patch.object(Builder, "preflight"), \
                patch.object(Builder, "run", side_effect=simulate), \
                patch("builtins.open", unreadable), \
                self.assertRaisesRegex(Stop, "source_build_failed"):
            Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertFalse(self.output.exists())

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_a_busy_temporary_folder_does_not_replace_the_build_result(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        package = b"fixture-local-zip"
        digest = hashlib.sha256(package).hexdigest()

        def simulate(root, env, argv, reason, timeout):
            if "tests/desktop_bundle.py" in argv:
                folder = Path(argv[-1])
                folder.mkdir()
                (folder / "Spool.app.zip").write_bytes(package)
                (folder / "SHA256SUMS").write_text(f"{digest}  Spool.app.zip\n", newline="\n")

        removing = os.rmdir

        def busy(path, *args, **kwargs):
            if Path(path).name == "profile":
                raise OSError("busy")
            return removing(path, *args, **kwargs)

        with patch.object(source.sys, "platform", "darwin"), patch.object(Builder, "preflight"), \
                patch.object(Builder, "run", side_effect=simulate), \
                patch.object(source.tempfile, "tempdir", str(self.root)), \
                patch("os.rmdir", side_effect=busy):
            result = Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertEqual(result, digest)
        self.assertEqual(self.output.read_bytes(), package)

    @unittest.skipUnless(os.name == "posix", "process groups")
    def test_an_interrupted_build_does_not_leave_its_command_running(self):
        children = []
        wait = subprocess.Popen.wait

        def interrupt(child, timeout=None):
            if not children:
                children.append(child)
                raise KeyboardInterrupt()
            return wait(child, timeout)

        with patch.object(subprocess.Popen, "wait", interrupt), self.assertRaises(KeyboardInterrupt):
            Builder.run(self.root, None, [sys.executable, "-I", "-S", "-c", "import time; time.sleep(60)"],
                        "source_build_failed")
        child, = children
        self.addCleanup(child.wait)
        self.addCleanup(child.kill)
        self.assertEqual(child.returncode, -source.signal.SIGKILL)

    @unittest.skipUnless(os.name == "posix", "process groups")
    def test_a_timed_out_build_that_exits_before_kill_still_reports_timeout(self):
        wait = subprocess.Popen.wait

        def timeout(child, timeout=None):
            if timeout is not None:
                raise subprocess.TimeoutExpired("cmd", timeout)
            return wait(child)

        with patch.object(subprocess.Popen, "wait", timeout), \
                patch("os.killpg", side_effect=ProcessLookupError), \
                self.assertRaisesRegex(Stop, "source_build_timeout"):
            Builder.run(self.root, None, [sys.executable, "-I", "-S", "-c", ""],
                        "source_build_failed", timeout=1)

    @unittest.skipUnless(os.name == "posix", "process groups")
    def test_a_timed_out_build_falls_back_to_killing_the_child_on_eperm(self):
        wait, kill, killed = subprocess.Popen.wait, subprocess.Popen.kill, []

        def timeout(child, timeout=None):
            if timeout is not None:
                raise subprocess.TimeoutExpired("cmd", timeout)
            return wait(child)

        def track_kill(child):
            killed.append(child.pid)
            return kill(child)

        with patch.object(subprocess.Popen, "wait", timeout), \
                patch.object(subprocess.Popen, "kill", track_kill), \
                patch("os.killpg", side_effect=PermissionError(1, "Operation not permitted")), \
                self.assertRaisesRegex(Stop, "source_build_timeout"):
            Builder.run(self.root, None, [sys.executable, "-I", "-S", "-c", ""],
                        "source_build_failed", timeout=1)
        self.assertEqual(len(killed), 1)

    @unittest.skipUnless(os.name == "posix", "process groups")
    def test_a_timed_out_build_still_reports_timeout_when_both_kills_are_denied(self):
        wait = subprocess.Popen.wait

        def timeout(child, timeout=None):
            if timeout is not None:
                raise subprocess.TimeoutExpired("cmd", timeout)
            return wait(child)

        eperm = PermissionError(1, "Operation not permitted")
        with patch.object(subprocess.Popen, "wait", timeout), \
                patch.object(subprocess.Popen, "kill", side_effect=eperm) as kill, \
                patch("os.killpg", side_effect=eperm), \
                self.assertRaisesRegex(Stop, "source_build_timeout"):
            Builder.run(self.root, None, [sys.executable, "-I", "-S", "-c", ""],
                        "source_build_failed", timeout=1)
        kill.assert_called_once()

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_an_unresolvable_workspace_is_reported_as_a_failed_build(self):
        with patch.object(source.sys, "platform", "darwin"), \
                patch.object(Path, "resolve", side_effect=OSError(5, "Input/output error")), \
                self.assertRaisesRegex(Stop, "source_build_failed"):
            Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertFalse(self.output.exists())

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_a_full_disk_before_checkout_is_reported_as_a_failed_build(self):
        for call in ("tempfile.mkdtemp", "pathlib.Path.mkdir"):
            with self.subTest(call=call), patch.object(source.sys, "platform", "darwin"), \
                    patch(call, side_effect=OSError(28, "No space left on device")), \
                    self.assertRaisesRegex(Stop, "source_build_failed"):
                Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertFalse(self.output.exists())

    @unittest.skipIf(sys.version_info < (3, 11), "development builds require Python 3.11")
    def test_an_oserror_from_preflight_propagates_unchanged(self):
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))
        error = OSError(5, "Input/output error")

        def fail(root, home, fresh, env):
            self.assertTrue((root / "src/main.rs").is_file())
            raise error

        with patch.object(source.sys, "platform", "darwin"):
            with patch.object(Builder, "preflight", side_effect=fail):
                with self.assertRaises(OSError) as raised:
                    Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertIs(raised.exception, error)
        self.assertFalse(self.output.exists())

    def prepare_targets(self):
        self.files["desktop/scripts/engine.mjs"] = b"process.env.SPOOL_ENGINE_TARGET_DIR"
        self.files["tests/desktop_bundle.py"] = b"parser.add_argument('--release')"
        self.source.write_bytes(Builder.pack(self.files, TAG, SHA))

    @unittest.skipUnless(os.name == "posix" and shutil.rmtree.avoids_symlink_attacks
                         and sys.version_info >= (3, 11), "macOS source build")
    def test_a_missing_build_script_is_reported_as_a_failed_build(self):
        self.prepare_targets()
        for script in ("tests/desktop_bundle.py", "desktop/scripts/engine.mjs"):
            def remove(root, home, fresh, env, script=script):
                (root / script).unlink()

            with self.subTest(script=script), patch.object(source.sys, "platform", "darwin"), \
                    patch.object(Builder, "preflight", side_effect=remove), patch.object(Builder, "run") as run:
                with self.assertRaisesRegex(Stop, "source_build_failed"):
                    Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
                run.assert_not_called()
        self.assertFalse(self.output.exists())

    @unittest.skipUnless(os.name == "posix" and sys.version_info >= (3, 11), "macOS source build")
    def test_the_checker_options_are_read_once_per_build(self):
        self.prepare_targets()
        package = b"fixture-local-zip"
        digest = hashlib.sha256(package).hexdigest()

        def simulate(root, env, argv, reason, timeout):
            if "tests/desktop_bundle.py" in argv:
                self.assertIn("--release", argv)  # The private targets were used.
                folder = Path(argv[-1])
                folder.mkdir()
                (folder / "Spool.app.zip").write_bytes(package)
                (folder / "SHA256SUMS").write_text(f"{digest}  Spool.app.zip\n", newline="\n")

        with patch.object(source.sys, "platform", "darwin"), patch.object(Builder, "preflight"), \
                patch.object(Builder, "run", side_effect=simulate), \
                patch.object(Builder, "bundle_flags", wraps=Builder.bundle_flags) as options:
            Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertEqual(options.call_count, 1)
        self.assertEqual(self.output.read_bytes(), package)

    @unittest.skipUnless(os.name == "posix" and sys.version_info >= (3, 11), "macOS source build")
    def test_targets_hold_a_private_lease_and_leave_sources_profiles_and_final_packages_isolated(self):
        import fcntl
        self.prepare_targets()
        packages = []
        targets = []
        runner = Builder.run

        def simulate(root, env, argv, reason, timeout):
            self.assertNotEqual(Path(env["HOME"]), self.root)
            self.assertEqual(env["HOME"], env["TMPDIR"])
            lease = source._BUILD_LEASE.get()
            self.assertIsNotNone(lease)
            if "package" in argv:
                target = Path(env["CARGO_TARGET_DIR"]).parent
                targets.append(target)
                self.assertEqual(target.parent, self.root / "Library/Application Support/Spool/build-cache/v1")
                self.assertEqual(Path(env["SPOOL_ENGINE_TARGET_DIR"]), target / "engine")
                self.assertEqual(Path(env["CARGO_TARGET_DIR"]), target / "desktop")
                self.assertFalse(root.is_relative_to(target))
                marker = target / ".spool-build.json"
                self.assertEqual(marker.stat().st_mode & 0o777, 0o600)
                receipt = json.loads(marker.read_bytes())
                self.assertEqual(receipt["tag"], TAG)
                self.assertEqual(receipt["sha"], SHA)
                self.assertEqual((receipt["dev"], receipt["ino"]), (target.stat().st_dev, target.stat().st_ino))
                with marker.open("rb") as guard, self.assertRaises(BlockingIOError):
                    fcntl.flock(guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
                # The immediate child retains the lease even if its parent exits.
                runner(root, env, [sys.executable, "-I", "-S", "-c",
                                  f"import os,sys;sys.exit(os.fstat({lease}).st_ino!={marker.stat().st_ino})"],
                       "lease_missing")
            elif "tests/desktop_bundle.py" in argv:
                self.assertEqual(Path(argv[argv.index("--release") + 1]), targets[0] / "desktop/release")
                self.assertNotIn("--standalone", argv)
                self.assertNotIn("--target", argv)
                folder = Path(argv[-1])
                self.assertFalse(folder.is_relative_to(targets[0]))
                folder.mkdir()
                packages.append(folder)
                package = b"tested-release"
                (folder / "Spool.app.zip").write_bytes(package)
                (folder / "SHA256SUMS").write_text(hashlib.sha256(package).hexdigest() + "  Spool.app.zip\n", newline="\n")
            elif "tests/platform_smoke.py" in argv:
                self.assertEqual(Path(argv[-1]), targets[0] / "engine/release/spool")

        with patch.object(source.sys, "platform", "darwin"), patch.object(Builder, "preflight"), \
                patch.object(Builder, "run", side_effect=simulate):
            Builder.build(self.root, self.source, {"sha": SHA, "tag": TAG}, self.output)
        self.assertIsNone(source._BUILD_LEASE.get())
        self.assertFalse(targets[0].exists() or packages[0].exists())
        self.assertEqual(self.output.read_bytes(), b"tested-release")
        self.assertTrue(self.source.is_file())

    @unittest.skipUnless(os.name == "posix" and sys.version_info >= (3, 11), "macOS source build")
    def test_targets_cleanup_on_failure_and_never_follow_linked_parents(self):
        self.prepare_targets()
        Builder.unpack(self.source, TAG, SHA, self.output)
        row = {"sha": SHA, "tag": TAG}
        with self.assertRaisesRegex(Stop, "build_failed"):
            with Builder.targets(self.root, self.output, row) as targets:
                (targets / "engine").mkdir()
                (targets / "engine/artifact").write_bytes(b"intermediate")
                raise Stop("build_failed")
        self.assertIsNone(source._BUILD_LEASE.get())
        self.assertFalse(targets.exists())
        self.assertTrue((self.output / "Cargo.toml").exists())
        home = self.root / "other"
        home.mkdir(mode=0o700)
        outside = self.root / "external"
        outside.mkdir(mode=0o700)
        (home / "Library").symlink_to(outside, target_is_directory=True)
        with Builder.targets(home, self.output, row) as targets:
            self.assertIsNone(targets)
        self.assertFalse(list(outside.iterdir()))

    @unittest.skipUnless(os.name == "posix" and sys.version_info >= (3, 11), "macOS source build")
    def test_a_failed_cache_cleanup_does_not_replace_the_build_result(self):
        self.prepare_targets()
        Builder.unpack(self.source, TAG, SHA, self.output)
        row = {"sha": SHA, "tag": TAG}
        with Builder.targets(self.root, self.output, row) as targets:
            shutil.rmtree(targets)
        self.assertIsNone(source._BUILD_LEASE.get())
        with self.assertRaisesRegex(Stop, "source_build_failed"):
            with Builder.targets(self.root, self.output, row) as targets:
                shutil.rmtree(targets)
                raise Stop("source_build_failed")
        with patch("os.rmdir", side_effect=OSError("busy")) as failed:
            with Builder.targets(self.root, self.output, row) as targets:
                (targets / "desktop").mkdir()
            failed.assert_called()
        self.assertIsNone(source._BUILD_LEASE.get())

    @unittest.skipUnless(os.name == "posix" and sys.version_info >= (3, 11), "macOS source build")
    def test_a_target_that_cannot_be_opened_is_removed_and_falls_back(self):
        self.prepare_targets()
        Builder.unpack(self.source, TAG, SHA, self.output)
        cache = self.root / "Library/Application Support/Spool/build-cache/v1"
        opening = os.open

        def refuse_target(path, *args, **kwargs):
            if isinstance(path, str) and re.fullmatch(r"build-[0-9a-f]{32}", path):
                raise OSError("cannot open")
            return opening(path, *args, **kwargs)

        with patch("os.open", side_effect=refuse_target):
            with Builder.targets(self.root, self.output, {"sha": SHA, "tag": TAG}) as targets:
                self.assertIsNone(targets)
        self.assertIsNone(source._BUILD_LEASE.get())
        self.assertEqual(list(cache.iterdir()), [])

    @unittest.skipUnless(os.name == "posix" and sys.version_info >= (3, 11), "macOS source build")
    def test_a_cache_that_cannot_hold_a_lease_falls_back_and_leaves_nothing(self):
        self.prepare_targets()
        Builder.unpack(self.source, TAG, SHA, self.output)
        cache = self.root / "Library/Application Support/Spool/build-cache/v1"
        for call in ("fcntl.flock", "os.fsync"):
            with self.subTest(call=call), patch(call, side_effect=OSError("unsupported")) as failed:
                with Builder.targets(self.root, self.output, {"sha": SHA, "tag": TAG}) as targets:
                    self.assertIsNone(targets)
                    self.assertIsNone(source._BUILD_LEASE.get())
                failed.assert_called_once()
                self.assertEqual(list(cache.iterdir()), [])

    @unittest.skipUnless(os.name == "posix" and sys.version_info >= (3, 11), "macOS source build")
    def test_an_interrupted_lease_setup_propagates_without_deleting_the_target(self):
        self.prepare_targets()
        Builder.unpack(self.source, TAG, SHA, self.output)
        cache = self.root / "Library/Application Support/Spool/build-cache/v1"
        with patch("fcntl.flock", side_effect=KeyboardInterrupt), self.assertRaises(KeyboardInterrupt):
            with Builder.targets(self.root, self.output, {"sha": SHA, "tag": TAG}):
                pass
        self.assertIsNone(source._BUILD_LEASE.get())
        self.assertEqual(len(list(cache.iterdir())), 1)

    @unittest.skipUnless(os.name == "posix" and sys.version_info >= (3, 11), "macOS source build")
    def test_a_moved_target_parent_is_reported_as_unsafe_and_leaves_nothing(self):
        self.prepare_targets()
        Builder.unpack(self.source, TAG, SHA, self.output)
        cache = self.root / "Library/Application Support/Spool/build-cache/v1"
        other = self.root / "other"
        other.mkdir()
        for effect in (FileNotFoundError("moved"), [other.lstat()]):
            with self.subTest(effect=effect), patch.object(Path, "lstat", side_effect=effect), \
                    self.assertRaisesRegex(Stop, "unsafe_dependency_cache"):
                with Builder.targets(self.root, self.output, {"sha": SHA, "tag": TAG}):
                    pass
            self.assertEqual(list(cache.iterdir()), [])

    @unittest.skipUnless(sys.platform == "darwin" and sys.version_info >= (3, 11), "macOS source build")
    def test_what_a_killed_build_leaves_goes_after_some_hours(self):
        import subprocess
        self.prepare_targets()
        Builder.unpack(self.source, TAG, SHA, self.output)
        env = {"HOME": str(self.root), "PATH": os.defpath}

        def python(*args, **more):
            return subprocess.run([sys.executable, "-I", "-S", "-c", *map(str, args)], cwd=self.root, env=env,
                                  check=True, timeout=60, **more)

        # Go through a real interrupted subprocess. Never run a compiler or
        # select the developer's real home directory as a cleanup target.
        python("""
import os, sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from source_build import SourceBuild
home = Path.home()
with SourceBuild.targets(home, home/"output", {"tag":"v1.2.3","sha":"a"*40}) as root:
    (root / "desktop").mkdir()
    # Cargo writes this into every target folder.
    (root / "desktop/CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\\n")
    (root / "desktop/library.rlib").write_bytes(bytes(11 << 20))
    os._exit(0)
""", Path(__file__).resolve().parent)
        target, = (self.root / "Library/Application Support/Spool/build-cache/v1").glob("build-*/desktop")
        script = Path(__file__).resolve().parents[1] / "adapters/storage.py"
        # Spool names the temp folders to it. Here that is this sandbox too.
        script = f"WORK = TEMP = {str(self.root)!r}\n" + script.read_text(encoding="utf-8")
        later = "import sys, time; at = time.time; hours = int(sys.argv.pop(1)); " \
                "time.time = lambda: at() + hours * 3600; exec(sys.stdin.read())"
        for hours in (2, 4):
            self.assertTrue(target.exists())
            out = python(later, hours, "--free", "all", input=script, text=True, stdout=subprocess.PIPE).stdout
            freed = json.loads(out)["kinds"]["caches"]["freed"]
            self.assertEqual(freed >= 11 << 20, hours == 4)
        self.assertFalse(target.exists())
