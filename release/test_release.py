"""Offline release policy and byte checks. No GitHub credentials or network calls."""

import contextlib
import hashlib
import io
import json
from pathlib import Path
import re
import shutil
import tempfile
import unittest
from unittest.mock import patch

import spool_release as release

TAG = "v1.2.3"
SHA = "a" * 40
MOVED = "f" * 40


def asset_hash(data):
    return hashlib.sha256(data).hexdigest()


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.enterContext(patch.object(release, "run", side_effect=self.fake_gh))
        self.call = []
        self.uploaded = None
        self.bad_upload = False
        self.tag_object = {"type": "commit", "sha": SHA}
        self.repo = {"full_name": release.REPO, "id": release.REPO_ID,
                     "default_branch": "main", "private": False}
        self.workflow = {
            "id": 44, "name": "Verify", "event": "push", "path": ".github/workflows/ci.yml",
            "head_repository": self.repo, "head_branch": "main", "head_sha": SHA,
            "status": "completed", "conclusion": "success",
        }
        self.jobs = [
            {"name": n, "head_sha": SHA, "status": "completed", "conclusion": "success"}
            for n in sorted(release.REQUIRED_CI)
        ]
        self.files = {}
        sources = {path: path.encode("ascii") for path in release.SourceBuild.REQUIRED}
        self.enterContext(patch.object(release, "source_files", return_value=sources))
        release.source(TAG, SHA, self.root / "platforms/spool-release-source")
        name = release.source_name(TAG)
        self.files[name] = (self.root / "platforms/spool-release-source" / name).read_bytes()
        for target in release.PLATFORMS:
            directory = self.root / "platforms" / f"spool-release-{target}"
            directory.mkdir(parents=True)
            for name in release.names(TAG, target):
                self.files[name] = name.encode("ascii") + b"\x00\xff"
                (directory / name).write_bytes(self.files[name])
        checks = "".join(f"{asset_hash(data)}  {name}\n" for name, data in sorted(self.files.items()))
        self.files["SHA256SUMS"] = checks.encode("ascii")
        self.provenance = self.root / "provenance/bundle.json"
        self.provenance.parent.mkdir()
        self.provenance.write_text("offline test bundle", encoding="utf-8")

    def fake_gh(self, *args, **_):
        self.call.append(args)
        if args[:2] == ("gh", "api"):
            prefix = f"repos/{release.REPO}"
            self.assertTrue(args[2].startswith(prefix))
            route = args[2].removeprefix(prefix)
            if route == "":
                return json.dumps(self.repo)
            if route == f"/git/ref/tags/{TAG}":
                return json.dumps({"ref": f"refs/tags/{TAG}", "object": self.tag_object})
            if route == f"/git/tags/{MOVED}":
                return json.dumps({"tag": TAG, "object": {"type": "commit", "sha": SHA}})
            if route == f"/actions/workflows/ci.yml/runs?branch=main&event=push&head_sha={SHA}&per_page=1":
                return json.dumps({"workflow_runs": [self.workflow]})
            if route == "/actions/runs/44/jobs?filter=latest&per_page=100":
                return json.dumps({"jobs": self.jobs})
            if route == "/releases?per_page=100":
                self.assertIn("--paginate", args)
                return "77" if self.uploaded is not None else ""
            if route == "/releases/77":
                assets = [{"name": name, "state": "uploaded", "digest": "sha256:" + asset_hash(body)}
                          for name, body in self.uploaded.items()]
                if self.bad_upload:
                    assets[-1]["digest"] = "sha256:" + "0" * 64
                return json.dumps({"draft": True, "tag_name": TAG, "assets": assets})
        if args[:3] == ("gh", "attestation", "verify"):
            for flag, expected in (("--repo", release.REPO), ("--source-digest", SHA),
                                   ("--source-ref", release.BRANCH), ("--predicate-type", release.PREDICATE),
                                   ("--signer-workflow", release.WORKFLOW), ("--format", "json")):
                self.assertEqual(args[args.index(flag) + 1], expected)
            self.assertIn("--deny-self-hosted-runners", args)
            self.assertEqual(args[args.index("--bundle") + 1].read_bytes(), self.provenance.read_bytes())
            subjects = [{"name": n, "digest": {"sha256": asset_hash(body)}} for n, body in self.files.items()]
            statement = {"subject": subjects, "predicateType": release.PREDICATE}
            return json.dumps([{"verificationResult": {"statement": statement}}])
        if args[:3] == ("gh", "release", "create"):
            self.assertEqual(args[3], TAG)
            self.assertIn("--draft", args)
            self.assertIn("--verify-tag", args)
            self.assertEqual(args[args.index("--target") + 1], SHA)
            self.assertEqual(args[args.index("--repo") + 1], release.REPO)
            self.assertIsNone(self.uploaded)
            self.uploaded = {p.name: p.read_bytes() for p in args if isinstance(p, Path)}
            return "draft"
        self.fail(f"Unexpected external call: {args}")

    def test_manual_workflow_uses_only_pinned_actions_and_separates_permissions(self):
        config = (release.ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        triggers = config.split("on:\n", 1)[1].split("\npermissions:", 1)[0]
        self.assertEqual(re.findall(r"^  (\w+):", triggers, re.M), ["workflow_dispatch"])
        self.assertNotIn("secrets.", config)
        self.assertEqual(config.count("contents: write"), 1)
        self.assertEqual(config.count("id-token: write"), 1)
        self.assertNotIn("contents: write", config.split("\n  draft:", 1)[0])
        self.assertNotIn("id-token: write", config.split("\n  draft:", 1)[1])
        for action in re.findall(r"uses: (\S+)", config):
            self.assertRegex(action, r"^actions/[\w-]+@[0-9a-f]{40}$")
        for target in release.PLATFORMS:
            self.assertIn(f"target: {target}", config)

    def test_dispatch_is_pinned_to_repository_branch_workflow_and_checkout(self):
        env = {
            "GITHUB_REPOSITORY": release.REPO, "GITHUB_REPOSITORY_ID": str(release.REPO_ID),
            "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_REF": release.BRANCH,
            "GITHUB_SHA": SHA, "GITHUB_WORKFLOW_SHA": SHA,
            "GITHUB_WORKFLOW_REF": f"{release.WORKFLOW}@{release.BRANCH}",
        }
        self.assertEqual(release.check_context(env, SHA), SHA)
        for key in env:
            with self.subTest(key=key), self.assertRaises(release.ReleaseError):
                release.check_context({**env, key: "wrong"}, SHA)
        with self.assertRaises(release.ReleaseError):
            release.check_context(env, MOVED)

    def test_noncanonical_or_untrusted_tags_fail_before_any_external_process(self):
        for tag in ["", "1.0.0", "v1.2", "v1.2.3+meta", "v1.2.3-rc.1", "v01.2.3", "v1.2.3\n",
                    "v1.2.3/extra", "--help", "v1.2.$(echo bad)", "v" + "9" * 100 + ".2.3"]:
            with self.subTest(tag=tag), self.assertRaises(release.ReleaseError):
                release.check_tag(tag, SHA)
        self.assertEqual(self.call, [])

    def test_checked_out_versions_and_lockfiles_agree(self):
        package = json.loads((release.ROOT / "desktop/package.json").read_bytes())
        tag = "v" + package["version"]
        release.check_versions(tag, release.ROOT)
        files = ["Cargo.toml", "Cargo.lock", "desktop/package.json", "desktop/package-lock.json",
                 "desktop/src-tauri/Cargo.toml", "desktop/src-tauri/Cargo.lock",
                 "desktop/src-tauri/tauri.conf.json"]
        for name in files:
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(release.ROOT / name, path)
        for name in files:
            path = self.root / name
            original = path.read_bytes()
            path.write_bytes(original.replace(f'"{package["version"]}"'.encode(), b'"99.0.42"'))
            with self.subTest(name=name), self.assertRaises(release.ReleaseError):
                release.check_versions(tag, self.root)
            path.write_bytes(original)

    def test_draft_uses_only_checked_assets_and_an_exact_annotated_tag(self):
        self.tag_object = {"type": "tag", "sha": MOVED}
        release.draft(TAG, SHA, self.root)
        self.assertEqual(self.uploaded, {**self.files, f"spool-{TAG}.intoto.jsonl": self.provenance.read_bytes()})
        verified = [c[3].name for c in self.call if c[:3] == ("gh", "attestation", "verify")]
        self.assertEqual(sorted(verified), sorted(self.files))
        self.assertEqual(sum(c[:3] == ("gh", "release", "create") for c in self.call), 1)
        with self.assertRaisesRegex(release.ReleaseError, "already exists"):
            release.gate(TAG, SHA)

    def test_stale_or_skipped_verification_cannot_authorize_a_draft(self):
        for key, value in [("head_sha", MOVED), ("status", "queued"), ("conclusion", "failure"),
                           ("head_branch", "fork"), ("event", "pull_request"), ("path", "other.yml")]:
            with self.subTest(key=key), patch.dict(self.workflow, {key: value}):
                with self.assertRaises(release.ReleaseError):
                    release.gate(TAG, SHA)
        for job in self.jobs:
            with self.subTest(name=job["name"]), patch.dict(job, {"conclusion": "skipped"}):
                with self.assertRaisesRegex(release.ReleaseError, "Missing successful"):
                    release.gate(TAG, SHA)
        self.assertIsNone(self.uploaded)

    def test_tag_moving_after_build_stops_before_create(self):
        self.tag_object["sha"] = MOVED
        with self.assertRaisesRegex(release.ReleaseError, "does not point"):
            release.draft(TAG, SHA, self.root)
        self.assertIsNone(self.uploaded)

    def test_missing_or_unexpected_packages_fail_closed(self):
        folder = next((self.root / "platforms").iterdir())
        unexpected = folder / "unrelated"
        unexpected.write_bytes(b"extra")
        with self.assertRaises(release.ReleaseError):
            release.assemble(TAG, SHA, self.root / "platforms", self.root / "extra")
        unexpected.unlink()
        next(folder.iterdir()).unlink()
        with self.assertRaises(release.ReleaseError):
            release.assemble(TAG, SHA, self.root / "platforms", self.root / "missing")

    def test_missing_bundle_keeps_draft_absent(self):
        self.provenance.unlink()
        with self.assertRaisesRegex(release.ReleaseError, "provenance"):
            release.draft(TAG, SHA, self.root)
        self.assertIsNone(self.uploaded)

    def test_modified_digest_is_never_published(self):
        path = next((self.root / "platforms").glob("spool-release-x86*/*"))
        path.write_bytes(b"unexpected replacement")
        with self.assertRaisesRegex(release.ReleaseError, "Attestation missing"):
            release.draft(TAG, SHA, self.root)
        self.assertIsNone(self.uploaded)

    def test_incorrect_server_digest_fails_even_after_draft_creation(self):
        self.bad_upload = True
        with self.assertRaisesRegex(release.ReleaseError, "Leave the draft unpublished"):
            release.draft(TAG, SHA, self.root)
        self.assertIsNotNone(self.uploaded)

    def test_changed_source_at_the_same_commit_stops_before_attestation_or_draft(self):
        altered = {path: b"changed" for path in release.SourceBuild.REQUIRED}
        path = self.root / "platforms/spool-release-source" / release.source_name(TAG)
        path.write_bytes(release.SourceBuild.pack(altered, TAG, SHA))
        with self.assertRaisesRegex(release.ReleaseError, "staged source differs"):
            release.draft(TAG, SHA, self.root)
        self.assertFalse(self.call)
        self.assertIsNone(self.uploaded)


if __name__ == "__main__":
    unittest.main()
