"""Release archives and install records that were changed on the way. Offline."""
import gzip
import io
import json
import os
from pathlib import Path
import tarfile
import tempfile
import unittest
import zipfile

import install as updater
import source_build as source

TAG = "v1.2.3"
SHA = "a" * 40
Builder = source.SourceBuild
Stop = source.SourceError


class ReleaseAttacks(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.source = self.root / "source.tar.gz"
        self.output = self.root / "output"
        self.files = {path: path.encode("ascii") for path in Builder.REQUIRED}
        self.files["src/lead.rs"] = b"module"

    def pack_raw(self, entries):
        payload = io.BytesIO()
        with tarfile.open(fileobj=payload, mode="w", format=tarfile.USTAR_FORMAT) as archive:
            for name, body, kind in entries:
                entry = tarfile.TarInfo(name)
                entry.type = kind
                if kind == tarfile.REGTYPE:
                    entry.size = len(body)
                    archive.addfile(entry, io.BytesIO(body))
                else:
                    entry.linkname = body.decode() if isinstance(body, bytes) else body
                    archive.addfile(entry)
        raw = io.BytesIO()
        with gzip.GzipFile(fileobj=raw, mode="wb", filename="", mtime=0) as compressed:
            compressed.write(payload.getvalue())
        self.source.write_bytes(raw.getvalue())

    def test_parent_path_in_archive_is_refused(self):
        blob = Builder.pack(self.files, TAG, SHA)
        self.source.write_bytes(blob)
        files = dict(self.files)
        with self.assertRaises(Stop):
            Builder.pack({**files, "src/../lead.rs": b"x"}, TAG, SHA)

    def test_absolute_name_in_archive_is_refused(self):
        with self.assertRaises(Stop):
            Builder.pack({**self.files, "/src/lead.rs": b"x"}, TAG, SHA)

    def test_symlink_member_is_refused(self):
        self.pack_raw([(f"Spool-{TAG}/src/lead.rs", "../../etc/passwd", tarfile.SYMTYPE)])
        with self.assertRaises(Stop):
            Builder.unpack(self.source, TAG, SHA, self.output)
        self.assertFalse(self.output.exists())

    def test_hard_link_member_is_refused(self):
        self.pack_raw([(f"Spool-{TAG}/src/lead.rs", "src/main.rs", tarfile.LNKTYPE)])
        with self.assertRaises(Stop):
            Builder.unpack(self.source, TAG, SHA, self.output)

    def test_wrong_tag_prefix_is_refused(self):
        packed = Builder.pack(self.files, TAG, SHA)
        self.source.write_bytes(packed)
        with self.assertRaises(Stop):
            Builder.unpack(self.source, "v9.9.9", SHA, self.output)

    def test_wrong_commit_in_manifest_is_refused(self):
        packed = Builder.pack(self.files, TAG, SHA)
        self.source.write_bytes(packed)
        with self.assertRaises(Stop):
            Builder.unpack(self.source, TAG, "b" * 40, self.output)

    def test_truncated_gzip_is_refused(self):
        packed = Builder.pack(self.files, TAG, SHA)
        self.source.write_bytes(packed[:20])
        with self.assertRaises(Stop):
            Builder.unpack(self.source, TAG, SHA, self.output)

    def test_duplicate_member_is_refused(self):
        body = b"one"
        self.pack_raw([
            (f"Spool-{TAG}/SOURCE.json", b"{}", tarfile.REGTYPE),
            (f"Spool-{TAG}/src/lead.rs", body, tarfile.REGTYPE),
            (f"Spool-{TAG}/src/lead.rs", b"two", tarfile.REGTYPE),
        ])
        with self.assertRaises(Stop):
            Builder.unpack(self.source, TAG, SHA, self.output)

    def test_backslash_name_is_refused(self):
        with self.assertRaises(Stop):
            Builder.pack({**self.files, "src\\lead.rs": b"x"}, TAG, SHA)

    def test_device_node_is_refused(self):
        self.pack_raw([(f"Spool-{TAG}/src/lead.rs", "", tarfile.CHRTYPE)])
        with self.assertRaises(Stop):
            Builder.unpack(self.source, TAG, SHA, self.output)

    def test_zip_parent_path_is_refused(self):
        path = self.root / "app.zip"
        with zipfile.ZipFile(path, "w") as package:
            package.writestr("Spool.app/../evil", b"x")
        with self.assertRaises(Exception):
            updater.inspect_package(path, updater.MAC, "1.0.0")

    def test_zip_absolute_path_is_refused(self):
        path = self.root / "app.zip"
        with zipfile.ZipFile(path, "w") as package:
            package.writestr("/Spool.app/Contents/Info.plist", b"x")
        with self.assertRaises(Exception):
            updater.inspect_package(path, updater.MAC, "1.0.0")

    def test_digest_mismatch_is_refused(self):
        path = self.root / "asset"
        path.write_bytes(b"changed")
        bundle = self.root / "bundle"
        bundle.write_bytes(b"bundle")
        row = {"asset_size": 7, "bundle_size": 6, "asset": "0" * 64, "bundle": "1" * 64, "sha": SHA}
        with self.assertRaises(Exception):
            updater.verify(path, bundle, row)

    def test_empty_archive_is_refused(self):
        self.source.write_bytes(b"")
        with self.assertRaises(Stop):
            Builder.unpack(self.source, TAG, SHA, self.output)

    def test_pax_header_is_refused(self):
        payload = io.BytesIO()
        with tarfile.open(fileobj=payload, mode="w", format=tarfile.PAX_FORMAT) as archive:
            entry = tarfile.TarInfo(f"Spool-{TAG}/src/lead.rs")
            body = b"module"
            entry.size = len(body)
            archive.addfile(entry, io.BytesIO(body))
        raw = io.BytesIO()
        with gzip.GzipFile(fileobj=raw, mode="wb", filename="", mtime=0) as compressed:
            compressed.write(payload.getvalue())
        self.source.write_bytes(raw.getvalue())
        with self.assertRaises(Stop):
            Builder.unpack(self.source, TAG, SHA, self.output)
