"""Offline release policy and byte checks. No GitHub credentials or network calls."""

import contextlib
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import ssl
import subprocess
import sys
import tempfile
import threading
import tracemalloc
import unittest
from unittest.mock import patch
import zipfile

import signing_key
import publish
import spool_release as release
import install as updater

TAG = "v1.2.3"
SHA = "a" * 40
MOVED = "f" * 40


def asset_hash(data):
    return hashlib.sha256(data).hexdigest()


def mac_app(notarized, icon="Assets.car"):
    """An empty Mac package. Apple's tool leaves its ticket in a file beside Info.plist."""
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as app:
        for name in ("Info.plist", "CodeResources")[:1 + notarized]:
            app.writestr("Spool.app/Contents/" + name, "")
        app.writestr("Spool.app/Contents/Resources/" + icon, "")
    return data.getvalue()


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.said = self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.run_command = release.run
        self.enterContext(patch.object(release, "run", side_effect=self.fake_gh))
        self.call = []
        self.uploaded = None
        self.bad_upload = False
        self.cut_off = False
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
        self.build()
        self.provenance = self.root / "provenance/bundle.json"
        self.provenance.parent.mkdir()
        self.provenance.write_text("offline test bundle", encoding="utf-8")

    def build(self, notarized=()):
        self.files.pop("SHA256SUMS", None)
        for target in release.PLATFORMS:
            directory = self.root / "platforms" / f"spool-release-{target}"
            directory.mkdir(parents=True, exist_ok=True)
            for name in release.asset_names(TAG, target):
                self.files[name] = (mac_app(target in notarized) if name.endswith(".app.zip")
                                    else name.encode("ascii") + b"\x00\xff")
                (directory / name).write_bytes(self.files[name])
        checks = "".join(f"{asset_hash(data)}  {name}\n" for name, data in sorted(self.files.items()))
        self.files["SHA256SUMS"] = checks.encode("ascii")

    def fake_gh(self, *args, **_):
        self.call.append(args)
        if args[:2] == ("gh", "api"):
            prefix = f"repos/{release.REPO}"
            self.assertTrue(args[2].startswith(prefix))
            route = args[2].removeprefix(prefix)
            if route == "":
                return json.dumps(self.repo)
            if route == f"/git/matching-refs/tags/{TAG}":
                return json.dumps([{"ref": f"refs/tags/{TAG}", "object": self.tag_object}] if self.tag_object else [])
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
                if "DELETE" in args:
                    self.uploaded = None
                    return ""
                assets = [{"name": name, "state": "uploaded", "digest": "sha256:" + asset_hash(body)}
                          for name, body in self.uploaded.items()]
                if self.bad_upload:
                    assets[-1]["digest"] = "sha256:" + "0" * 64
                return json.dumps({"draft": True, "tag_name": TAG, "target_commitish": SHA,
                                   "body": self.notes, "assets": assets})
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
            self.assertNotIn("--verify-tag", args)
            self.assertEqual(args[args.index("--target") + 1], SHA)
            self.assertEqual(args[args.index("--repo") + 1], release.REPO)
            self.assertIsNone(self.uploaded)
            self.notes = args[args.index("--notes") + 1]
            self.uploaded = {p.name: p.read_bytes() for p in args if isinstance(p, Path)}
            if self.cut_off:
                self.uploaded.popitem()
                raise release.ReleaseError("gh release was cut off")
            return "draft"
        self.fail(f"Unexpected external call: {args}")

    def test_manual_workflow_uses_only_pinned_actions_and_separates_permissions(self):
        config = (release.ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        triggers = config.split("on:\n", 1)[1].split("\npermissions:", 1)[0]
        self.assertEqual(re.findall(r"^  (\w+):", triggers, re.M), ["workflow_dispatch"])
        self.assertEqual(config.count("contents: write"), 1)
        self.assertEqual(config.count("id-token: write"), 1)
        self.assertNotIn("contents: write", config.split("\n  draft:", 1)[0])
        self.assertNotIn("id-token: write", config.split("\n  draft:", 1)[1])
        for action in re.findall(r"uses: (\S+)", config):
            self.assertRegex(action, r"^actions/[\w-]+@[0-9a-f]{40}$")
        for target in release.PLATFORMS:
            self.assertIn(f"target: {target}", config)

    def test_signing_secrets_reach_one_step_after_the_build_and_nothing_else(self):
        folder = release.ROOT / ".github/workflows"
        config = (folder / "release.yml").read_text(encoding="utf-8")
        head, *steps = config.split("\n  build:\n", 1)[1].split("\n  attest:\n", 1)[0].split("\n      - ")
        # The maintainer opens this environment to main alone, so no pull request gets what is in it. Other
        # systems and a trial must not ask for it, or GitHub would refuse such a run on a branch.
        self.assertIn("    environment:\n      name: ${{ inputs.version && matrix.bundle == 'app' && 'signing' || '' }}\n"
                      "      deployment: false\n", head)
        (signing,) = [step for step in steps if "secrets." in step]
        names = [signing_key.SECRET, *release.SECRETS]
        self.assertEqual(re.findall(r"(\w+): \$\{\{ secrets\.(\w+) \}\}", signing), [(n, n) for n in names])
        self.assertEqual(config.count("secrets."), len(names))
        self.assertIn("if: runner.os == 'macOS'\n", signing)
        # Nothing is compiled beside the secrets, and every check sees the bytes people download.
        order = [[word in step for step in steps].index(True) for word in
                 ("npm run package", "spool_release.py sign", "spool_release.py stage", "desktop_launch.py")]
        self.assertEqual(order, sorted(order))
        self.assertEqual(steps[order[1]], signing)
        for path in folder.iterdir():
            if path.name != "release.yml":
                self.assertNotRegex(path.read_text(encoding="utf-8"), r"secrets\b|environment:")
        # The maintainer has only the guide to go by. A name that differs there would never arrive.
        guide = (release.ROOT / "docs/signing.md").read_text(encoding="utf-8")
        self.assertEqual(set(re.findall(r"APPLE_\w+", guide)), set(release.SECRETS))
        self.assertEqual(set(re.findall(r"--env (\w+)", guide)), {signing_key.ENVIRONMENT})
        self.assertIn("python3 release/signing_key.py\n", guide)

    @unittest.skipIf(os.name == "nt", "Only Macs sign, and Windows cannot start the script that stands in for Tauri.")
    def test_a_mac_build_signs_with_all_secrets_stays_local_with_none_and_stops_in_between(self):
        desktop, engine = self.root / "desktop", self.root / "engine"
        tauri = desktop / "node_modules/.bin/tauri"
        app = desktop / "src-tauri/target/release/bundle/macos/Spool.app/Contents/MacOS"
        for part in (tauri.parent, app):
            part.mkdir(parents=True)
        # It signs the engine by writing down everything it was given.
        tauri.write_text("""#!/bin/sh
printf '%s\\n' "$*" "$APPLE_SIGNING_IDENTITY" "$APPLE_CERTIFICATE" "$APPLE_CERTIFICATE_PASSWORD" \\
  "$APPLE_API_ISSUER" "$APPLE_API_KEY" "$(cat "$APPLE_API_KEY_PATH")" \\
  "${APPLE_API_PRIVATE_KEY-unset}" "$APPLE_API_KEY_PATH" \\
  > src-tauri/target/release/bundle/macos/Spool.app/Contents/MacOS/spool
exit "$RESULT"
""", encoding="utf-8")
        tauri.chmod(0o700)
        engine.write_text("local", encoding="utf-8")
        secrets = {name: "made-up " + name for name in release.SECRETS}
        env = {"PATH": os.defpath, "RESULT": "0", "SPOOL_RELEASE_TAG": TAG, signing_key.SECRET: ""}
        with patch.object(release, "run", self.run_command), patch.object(release, "sign_alike") as alike:
            for none in ({}, dict.fromkeys(secrets, "")):
                release.sign({**env, **none}, desktop, engine)
            for name in secrets:
                with self.subTest(missing=name), self.assertRaisesRegex(release.ReleaseError, f"secrets: {name}$"):
                    release.sign({**env, **secrets, name: ""}, desktop, engine)
            self.assertEqual(list(app.iterdir()), [])
            with self.assertRaisesRegex(release.ReleaseError, "tauri bundle did not complete"):
                release.sign({**env, **secrets, "RESULT": "1"}, desktop, engine)
            self.assertEqual(engine.read_text(encoding="utf-8"), "local")
            keys = [(app / "spool").read_text(encoding="utf-8").splitlines()[-1]]
            release.sign({**env, **secrets}, desktop, engine)
        *given, key = engine.read_text(encoding="utf-8").splitlines()
        self.assertEqual(given, ["bundle --ci --bundles app", "Developer ID Application", *secrets.values(), "unset"])
        for key in (*keys, key):
            self.assertFalse(Path(key).parent.exists())
        alike.assert_not_called()
        self.assertEqual(self.said.getvalue().count("keeps its local signature"), 2)
        self.assertNotIn("made-up", self.said.getvalue())

    def test_without_apple_every_release_has_the_name_and_certificate_of_the_one_before(self):
        desktop, engine = self.root / "desktop", self.root / "engine"
        app = desktop / "src-tauri/target/release/bundle/macos/Spool.app"
        inside = app / "Contents/MacOS/spool"
        inside.parent.mkdir(parents=True)
        pem = "made-up key\n" + ssl.DER_cert_to_PEM_cert(b"made up")
        certificate = hashlib.sha1(b"made up").hexdigest()
        calls, says = [], {}

        def apple(tool, *args, env=None, timeout=60):
            calls.append(args)
            if args[0] == "-d":
                return f'designated => {says[args[-1]]}'
            self.assertNotIn("made-up", " ".join(map(str, args)))
            # Neither the key nor the keychains of whoever runs this.
            self.assertEqual(set(env), {"PATH", "HOME"})
            self.assertNotEqual(env["HOME"], os.environ.get("HOME"))
            if args[0] == "import":
                self.assertEqual(args[1].read_text(encoding="ascii"), pem)
                self.assertEqual(args[1].parent, Path(env["HOME"]))
                self.key = args[1]
            if args[0] == "--force":
                self.assertIn(("list-keychains", "-d", "user", "-s", self.key.parent / "spool.keychain-db"), calls)
                given = dict(zip(args[1::2], args[2::2]))
                self.assertEqual(given["--options"], "runtime")
                says[args[-1]] = f'identifier "{given["--identifier"]}" and certificate leaf = H"{given["--sign"]}"'
                inside.write_text("signed", encoding="utf-8")
            return ""

        env = {"SPOOL_RELEASE_TAG": TAG, signing_key.SECRET: pem}
        with patch.object(release, "run", apple):
            release.sign(env, desktop, engine)
            self.assertEqual(says, {part: f'identifier "{name}" and certificate leaf = H"{certificate}"' for part, name
                                    in ((inside, "ai.ashlr.spool.cli"), (app, "ai.ashlr.spool"))})
            # The seal of the app covers the engine, so the app is signed last.
            self.assertEqual([call[-1] for call in calls if call[0] == "--force"], [inside, app])
            self.assertEqual(engine.read_text(encoding="utf-8"), "signed")
            self.assertFalse(self.key.parent.exists())
            self.assertIn(certificate, self.said.getvalue())
            self.assertNotIn("made-up", self.said.getvalue())
            # The Intel app is built on an Apple chip and has a folder of its own.
            intel = desktop / "src-tauri/target" / release.INTEL / "release/bundle/macos/Spool.app"
            (intel / "Contents/MacOS").mkdir(parents=True)
            shutil.copy2(inside, intel / "Contents/MacOS/spool")
            release.sign(env, desktop, engine, release.INTEL)
            self.assertIn(certificate, says[intel])
            # A trial has no key and tries the same way with one of its own.
            with patch.object(signing_key, "make", return_value=pem) as make:
                release.sign({"SPOOL_RELEASE_TAG": "", signing_key.SECRET: ""}, desktop, engine)
            make.assert_called_once_with()
        with patch.object(release, "run", lambda *args, **_: 'designated => cdhash H"00"'), \
                self.assertRaisesRegex(release.ReleaseError, "another app"):
            release.sign(env, desktop, engine)

    def test_a_signed_app_asks_for_nothing_but_apple_events(self):
        # Agents and Python are programs of their own, and starting one needs no entitlement.
        native = release.ROOT / "desktop/src-tauri"
        mac = json.loads((native / "tauri.conf.json").read_bytes())["bundle"]["macOS"]
        self.assertEqual(plistlib.loads((native / mac["entitlements"]).read_bytes()),
                         {"com.apple.security.automation.apple-events": True})
        # Apple notarizes only the hardened runtime, which Tauri uses unless told otherwise.
        self.assertTrue(mac.get("hardenedRuntime", True))

    def test_native_jobs_match_the_updater_and_the_six_target_matrix(self):
        runners = {
            "x86_64-unknown-linux-gnu": ("ubuntu-24.04", "x64", "deb"),
            "aarch64-unknown-linux-gnu": ("ubuntu-24.04-arm", "arm64", "deb"),
            "aarch64-apple-darwin": ("macos-latest", "arm64", "app"),
            "x86_64-apple-darwin": ("macos-latest", "arm64", "app"),
            "x86_64-pc-windows-msvc": ("windows-latest", "x64", "nsis"),
            "aarch64-pc-windows-msvc": ("windows-11-arm", "arm64", "nsis"),
        }
        self.assertEqual(set(release.PLATFORMS), set(updater.DESKTOP))
        self.assertEqual(set(release.PLATFORMS), set(runners))
        text = (release.ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        rows = re.findall(r"- os: (\S+)\s+target: (\S+)\s+arch: (\S+)\s+bundle: (\S+)"
                          r"\s+standalone: (\S+)", text)
        self.assertEqual(len(rows), 6)
        self.assertEqual({target: (os, arch, kind) for os, target, arch, kind, _ in rows}, runners)
        for _, target, _, kind, engine in rows:
            exe = ".exe" if kind == "nsis" else ""
            expected = (f"../target/linux-cli/{target.replace('-gnu', '-musl')}/release/spool"
                        if kind == "deb" else "../target/desktop-engine/x86_64-apple-darwin/release/spool"
                        if target == "x86_64-apple-darwin" else "../target/desktop-engine/release/spool" + exe)
            self.assertEqual(engine, expected)
            self.assertEqual(release.PLATFORMS[target], (kind, updater.DESKTOP[target]))
            self.assertEqual(release.names(TAG, target), tuple(
                updater.names(role, target, TAG)[0] for role in ("cli", "desktop")))
        self.assertNotIn("macos-26-intel", text)
        self.assertIn("rustup target add", text)
        self.assertIn("lipo -archs", text)
        self.assertIn("softwareupdate --install-rosetta --agree-to-license", text)
        self.assertIn("--target x86_64-apple-darwin", text)
        self.assertIn("working-directory: target/release-checkout/desktop", text)
        self.assertIn("release/spool_release.py stage ${{ matrix.target }}", text)
        # Every package has to open on a clean computer before it is published.
        self.assertIn("../tests/desktop_launch.py ${{ matrix.bundle }} --hosted-runner --target ${{ matrix.target }}",
                      text)
        install = (release.ROOT / ".github/workflows/install.yml").read_text(encoding="utf-8")
        self.assertIn("os: macos-26-intel", install)

    def test_the_gate_waits_for_every_job_that_checks_a_change(self):
        text = (release.ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        rows = re.findall(r"\{name: ([\w ]+), .*part: (\d)/(\d)", text)
        count = len(re.search(r"part: \[(.*?)\]", text)[1].split(","))
        self.assertIn(f"tests/windows.py ${{{{ matrix.part }}}}/{count}", text)
        rows += [(f"Windows {k}", k, count) for k in range(1, count + 1)]
        self.assertEqual(release.REQUIRED_CI, {name for name, *_ in rows})
        # No share of the checks is left out.
        for where in ("Linux", "macOS", "Interface", "Windows"):
            shares = [(int(k), int(n)) for name, k, n in rows if name.startswith(where) and n != "1"]
            self.assertEqual(shares, [(k, len(shares)) for k in range(1, len(shares) + 1)])
        for action in re.findall(r"uses: (\S+)", text):
            self.assertRegex(action, r"^actions/[\w-]+(/\w+)?@[0-9a-f]{40}$")

    def test_verified_job_gates_every_check_and_scopes_pr_comment_permission(self):
        text = (release.ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        head, jobs_body = text.split("\njobs:\n", 1)
        self.assertNotIn("pull-requests:", head)
        job_blocks = re.split(r"(?=^  [\w-]+:$)", jobs_body, flags=re.M)
        jobs = {}
        for block in job_blocks:
            match = re.match(r"^  ([\w-]+):$", block, re.M)
            if match:
                jobs[match[1]] = block
        self.assertIn("verified", jobs)
        verified = jobs["verified"]
        self.assertIn("    name: Verified\n", verified)
        self.assertIn("    if: always()\n", verified)
        needs_match = re.search(r"^    needs: \[(.*?)\]$", verified, re.M)
        self.assertIsNotNone(needs_match)
        needs = {name.strip() for name in needs_match[1].split(",") if name.strip()}
        self.assertEqual(needs, set(jobs) - {"verified"})
        self.assertIn("      pull-requests: write\n", verified)
        for name, block in jobs.items():
            if name != "verified":
                self.assertNotIn("pull-requests:", block)

    def test_stage_selects_only_builds_under_the_extracted_checkout(self):
        target = self.root / "target"
        archive = target / "release-source"
        archive.mkdir(parents=True)
        (archive / release.source_name(TAG)).write_bytes(self.files[release.source_name(TAG)])
        checkout = target / "release-checkout"
        with patch.object(release, "TARGET", target), patch.object(release, "os") as env, \
                patch.object(release, "run", return_value=SHA), patch.object(release, "check_versions") as versions, \
                patch.object(release, "check_context", return_value=SHA), patch.object(release, "stage") as stage:
            env.environ = {"SPOOL_RELEASE_TAG": TAG}
            with patch.object(sys, "argv", ["spool_release.py", "extract"]):
                release.main()
            versions.assert_called_with(TAG, checkout)
            self.assertTrue((checkout / "desktop/src-tauri/Cargo.toml").is_file())
            stage.assert_not_called()
            with patch.object(sys, "argv", ["spool_release.py", "sign"]), patch.object(release, "sign") as sign:
                release.main()
            sign.assert_called_once_with(env.environ, checkout / "desktop",
                                         checkout / "target/desktop-engine/release/spool", None)
            for triple, (kind, _) in release.PLATFORMS.items():
                with patch.object(sys, "argv", ["spool_release.py", "stage", triple]):
                    release.main()
                exe = "spool.exe" if kind == "nsis" else "spool"
                engine = (checkout / "target/linux-cli" / triple.replace("-gnu", "-musl") / "release/spool"
                          if kind == "deb" else checkout / "target/desktop-engine/release" / exe)
                stage.assert_called_with(TAG, triple, checkout / "desktop/src-tauri/target/release",
                                         engine, target / "release-assets")
            intel = checkout / "target/desktop-engine/x86_64-apple-darwin/release/spool"
            intel.parent.mkdir(parents=True)
            intel.write_bytes(b"intel")
            app = checkout / "desktop/src-tauri/target/x86_64-apple-darwin/release/bundle/macos/Spool.app"
            app.mkdir(parents=True)
            with patch.object(sys, "argv", ["spool_release.py", "sign"]), patch.object(release, "sign") as sign:
                release.main()
            sign.assert_called_once_with(env.environ, checkout / "desktop", intel, "x86_64-apple-darwin")
            with patch.object(sys, "argv", ["spool_release.py", "stage", "x86_64-apple-darwin"]):
                release.main()
            stage.assert_called_with(TAG, "x86_64-apple-darwin",
                                     checkout / "desktop/src-tauri/target/x86_64-apple-darwin/release",
                                     intel, target / "release-assets")

    def test_stage_checks_the_uploaded_cli_and_native_package_for_every_host(self):
        for target, (kind, suffix) in release.PLATFORMS.items():
            with self.subTest(target=target):
                checkout = self.root / target
                native = checkout / "desktop/src-tauri/target/release"
                engine = checkout / "target/desktop-engine/release" / ("spool.exe" if kind == "nsis" else "spool")
                engine.parent.mkdir(parents=True)
                engine.write_bytes(b"standalone")
                output = checkout / "release-assets"
                cli, desktop = (output / name for name in release.names(TAG, target))
                body = mac_app(False) if kind == "app" else b"packaged"
                ran = []

                def simulate(*argv, **_):
                    if argv == ("rustc", "-vV"):
                        return f"host: {target}"
                    if argv == (cli, "--version"):
                        ran.append("version")
                        return "spool " + TAG[1:]
                    self.assertEqual(argv[:4], (sys.executable, "-I", "-S", "-O"))
                    self.assertEqual(cli.read_bytes(), b"standalone")
                    if argv[4] == release.ROOT / "tests/desktop_bundle.py":
                        ran.append("bundle")
                        self.assertEqual(argv[5:-1], (kind, "--target", target, "--standalone", cli,
                                                     "--release", native, "--out"))
                        folder = argv[-1]
                        folder.mkdir()
                        package = folder / ("tested" + suffix)
                        package.write_bytes(body)
                        (folder / "SHA256SUMS").write_text(f"{asset_hash(body)}  {package.name}\n")
                        return f"How {target} is signed"
                    else:
                        ran.append("standalone")
                        self.assertEqual(argv[4:], (release.ROOT / "tests/platform_smoke.py", cli))

                def image(package, to):
                    self.assertEqual(package, desktop)
                    to.write_bytes(b"disk")

                with patch.object(release, "run", side_effect=simulate), patch.object(release, "disk_image", image):
                    release.stage(TAG, target, native, engine, output)
                self.assertEqual(ran, ["bundle", "version", "standalone"])
                self.assertIn(f"How {target} is signed", self.said.getvalue())
                self.assertEqual(set(output.iterdir()), {output / name for name in release.asset_names(TAG, target)})
                self.assertEqual(desktop.read_bytes(), body)
                compressed = release.compressed_name(TAG, target)
                if compressed:
                    self.assertEqual(gzip.decompress((output / compressed).read_bytes()), b"standalone")

    def test_wrong_compiler_and_changed_checked_executable_stop_before_launch(self):
        target = "x86_64-apple-darwin"
        output = self.root / "assets"
        engine = self.root / "engine"
        engine.write_bytes(b"standalone")
        with patch.object(release, "run", return_value="host: x86_64-unknown-linux-gnu"):
            with self.assertRaisesRegex(release.ReleaseError, "Expected Rust host"):
                release.stage(TAG, target, self.root, engine, output)
        self.assertFalse(output.exists())
        self.assertTrue(release.intel_cross(target, "aarch64-apple-darwin"))
        self.assertFalse(release.intel_cross("aarch64-apple-darwin", "aarch64-apple-darwin"))

        def change(*argv, **_):
            if argv == ("rustc", "-vV"):
                return f"host: {target}"
            self.assertIn("--standalone", argv)
            argv[argv.index("--standalone") + 1].write_bytes(b"changed")
            folder = argv[-1]
            folder.mkdir()
            (folder / "Spool.app.zip").write_bytes(package)
            (folder / "SHA256SUMS").write_text(f"{asset_hash(package)}  Spool.app.zip\n")

        for package, reason in ((mac_app(False), "after architecture verification"),
                                (mac_app(False, icon="icon.icns"), "needs Xcode 26")):
            with patch.object(release, "run", side_effect=change), patch.object(release, "disk_image"):
                with self.assertRaisesRegex(release.ReleaseError, reason):
                    release.stage(TAG, target, self.root, engine, self.root / reason)

    def disks(self, *images):
        """What a Mac says about the disks it has, with a disk of two parts for each image."""
        return plistlib.dumps({"images": [{"image-path": os.path.realpath(image), "system-entities": [
            {"dev-entry": f"/dev/disk{at}s1"}, {"dev-entry": f"/dev/disk{at}"}]}
            for at, image in enumerate(images, 4)]}).decode()

    def test_a_disk_that_a_mac_still_looks_into_is_taken_away_a_little_later(self):
        for code, busy, asked in ((16, 2, 3), (1, 1, 2), (16, 99, 6), (2, 99, 1)):
            with self.subTest(code=code, busy=busy):
                calls, rests = [], []

                def run(*argv, **_):
                    if argv[1] == "info":
                        return self.disks("Spool.dmg")
                    calls.append(argv[1])
                    if argv[1] == "detach" and calls.count("detach") <= busy:
                        raise release.Lost("still busy") from subprocess.CalledProcessError(code, argv)

                with patch.object(release, "run", run), patch.object(release.time, "sleep", rests.append), \
                        self.assertRaises(release.Lost) if busy == 99 else contextlib.nullcontext():
                    with release.mounted("Spool.dmg", "disk"):
                        calls.append("read")
                self.assertEqual(calls, ["attach", "read"] + ["detach"] * asked)
                self.assertEqual(len(rests), asked - 1)

    def test_a_disk_that_has_left_its_place_is_taken_away_by_its_name(self):
        # `detach` unmounts it first. If it fails after that, nothing is at that place any more.
        for disks, asked in ((("other.dmg", "Spool.dmg"), ["disk", "/dev/disk5"]), (("other.dmg",), ["disk"])):
            with self.subTest(disks=disks):
                calls = []

                def run(*argv, **_):
                    if argv[1] == "info":
                        return self.disks(*disks)
                    calls.append(argv[-1])
                    if argv[1] == "detach" and argv[-1] == "disk":
                        code = 16 if calls.count("disk") == 1 else 1
                        raise release.Lost("not there") from subprocess.CalledProcessError(code, argv)

                with patch.object(release, "run", run), patch.object(release.time, "sleep"):
                    with release.mounted("Spool.dmg", "disk"):
                        pass
                self.assertEqual(calls, ["Spool.dmg", *asked])

    @unittest.skipUnless(sys.platform == "darwin", "Only a Mac makes disk images.")
    def test_a_mac_app_comes_on_a_disk_that_opens_as_a_window(self):
        app, package, image = self.root / "Spool.app", self.root / "Spool.app.zip", self.root / "Spool.dmg"
        (app / "Contents/MacOS").mkdir(parents=True)
        shutil.copy("/usr/bin/true", app / "Contents/MacOS/Spool")
        (app / "Contents/Info.plist").write_bytes(plistlib.dumps(
            {"CFBundleExecutable": "Spool", "CFBundleIdentifier": "test.spool", "CFBundlePackageType": "APPL"}))
        self.run_command("/usr/bin/codesign", "--force", "--sign", "-", app)
        self.run_command("/usr/bin/ditto", "-c", "-k", "--keepParent", app, package)
        disk = self.root / "disk"
        with patch.object(release, "run", self.run_command):
            release.disk_image(package, image)
            with release.mounted(image, disk, "-readonly"):
                self.assertEqual({path.name for path in disk.iterdir()} - {".Trashes", ".fseventsd"},
                                 {"Spool.app", "Applications", ".background", ".DS_Store", ".VolumeIcon.icns"})
                self.assertEqual(os.readlink(disk / "Applications"), "/Applications")
                flags = self.run_command("/usr/bin/xattr", "-px", "com.apple.FinderInfo", disk).split()
                self.assertTrue(int(flags[8], 16) & 4, "The disk does not show its own icon.")
            # An app that changed after it was signed does not go on a disk.
            (app / "Contents/Info.plist").write_bytes(plistlib.dumps({"CFBundleExecutable": "Spool"}))
            package.unlink()
            self.run_command("/usr/bin/ditto", "-c", "-k", "--keepParent", app, package)
            with self.assertRaisesRegex(release.ReleaseError, "codesign"):
                release.disk_image(package, self.root / "changed.dmg")

    def test_dispatch_is_pinned_to_repository_branch_workflow_and_checkout(self):
        env = {
            "GITHUB_REPOSITORY": release.REPO, "GITHUB_REPOSITORY_ID": str(release.REPO_ID),
            "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_REF": release.BRANCH,
            "GITHUB_SHA": SHA, "GITHUB_WORKFLOW_SHA": SHA,
            "GITHUB_WORKFLOW_REF": f"{release.WORKFLOW}@{release.BRANCH}", "SPOOL_RELEASE_TAG": TAG,
            "SPOOL_RELEASE_COMMIT": SHA,
        }
        self.assertEqual(release.check_context(env, SHA), SHA)
        for key in env.keys() - {"SPOOL_RELEASE_TAG"}:
            with self.subTest(key=key), self.assertRaises(release.ReleaseError):
                release.check_context({**env, key: "wrong"}, SHA)
        with self.assertRaises(release.ReleaseError):
            release.check_context(env, MOVED)

    def test_a_trial_builds_any_branch_and_releases_nothing(self):
        branch = "refs/heads/faster"
        env = {
            "GITHUB_REPOSITORY": release.REPO, "GITHUB_REPOSITORY_ID": str(release.REPO_ID),
            "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_REF": branch, "GITHUB_SHA": SHA,
            "GITHUB_WORKFLOW_SHA": SHA, "GITHUB_WORKFLOW_REF": f"{release.WORKFLOW}@{branch}", "SPOOL_RELEASE_TAG": "",
        }
        self.assertEqual(release.check_context(env, SHA), SHA)
        with self.assertRaises(release.ReleaseError):
            release.check_context({**env, "SPOOL_RELEASE_TAG": TAG}, SHA)
        with patch.object(release, "os") as system, patch.object(release, "gate") as gate, \
                patch.object(release, "source") as source, patch.object(release, "run", return_value=SHA), \
                patch.object(release, "assemble") as assemble, patch.object(release, "draft") as draft:
            system.environ = env
            with patch.object(sys, "argv", ["spool_release.py", "gate"]):
                release.main()
            gate.assert_not_called()
            source.assert_called_once()
            for op in ("assemble", "draft"):
                with patch.object(sys, "argv", ["spool_release.py", op]), \
                        self.assertRaisesRegex(release.ReleaseError, "releases nothing"):
                    release.main()
            assemble.assert_not_called()
            draft.assert_not_called()
        # The jobs that vouch for it and publish it never start for one.
        config = (release.ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        for job in ("attest", "draft"):
            self.assertRegex(config, rf"\n  {job}:\n    if: inputs\.version\n")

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
        self.assertEqual(len(self.uploaded), 19)
        verified = [c[3].name for c in self.call if c[:3] == ("gh", "attestation", "verify")]
        self.assertEqual(sorted(verified), sorted(self.files))
        self.assertEqual(sum(c[:3] == ("gh", "release", "create") for c in self.call), 1)
        with self.assertRaisesRegex(release.ReleaseError, "already exists"):
            release.gate(TAG, SHA)

    def test_package_checks_overlap_and_a_failed_check_stops_the_draft(self):
        first, second = sorted(self.files.keys() - {"SHA256SUMS"})[:2]
        together = threading.Barrier(2, timeout=5)

        def run(*args, **kwargs):
            reply = self.fake_gh(*args, **kwargs)
            if args[:3] == ("gh", "attestation", "verify") and args[3].name in (first, second):
                together.wait()
                if args[3].name == second:
                    return "[]"
            return reply

        with patch.object(release, "run", run), \
                self.assertRaisesRegex(release.ReleaseError, "Attestation missing.*" + re.escape(second)):
            release.draft(TAG, SHA, self.root)
        self.assertIsNone(self.uploaded)
        self.assertFalse(any(c[:3] == ("gh", "release", "create") for c in self.call))

    def test_the_draft_says_whether_apple_notarized_the_mac_apps(self):
        for notarized, text in (
            ((), "It has no Developer ID notarization or Authenticode signature."),
            (updater.MAC_CPU, "Apple notarized its Mac apps, and the Mac command lines carry the same Developer ID "
                              "signature. It has no Authenticode signature."),
        ):
            with self.subTest(notarized=notarized):
                self.build(notarized)
                release.draft(TAG, SHA, self.root)
                self.assertIn("This build has GitHub provenance. " + text, self.notes)
                self.assertIn("Spool can update supported installations from verified GitHub releases.", self.notes)
                self.assertIn(f"https://github.com/{release.REPO}/blob/{SHA}/docs/releases.md#keep-spool-up-to-date",
                              self.notes)
                self.assertNotIn("in-app update channel", self.notes)
                public = publish.notes(TAG, "v1.2.2", {"body": self.notes})
                self.assertIn("[let Spool do it]", public)
                self.assertTrue(public.endswith(self.notes))
                self.assertNotIn("in-app update channel", public)
            self.uploaded = None
            shutil.rmtree(self.root / "release-assets")
        self.build([updater.MAC])
        with self.assertRaisesRegex(release.ReleaseError, "Only one of the two Mac apps"):
            release.draft(TAG, SHA, self.root)
        self.assertIsNone(self.uploaded)

    def test_a_draft_hashes_each_staged_file_only_when_staged_and_before_the_upload(self):
        with patch.object(release, "digest", wraps=release.digest) as digest:
            release.draft(TAG, SHA, self.root)
        read = [c.args[0] for c in digest.call_args_list]
        self.assertEqual({name: read.count(self.root / "release-assets" / name) for name in self.uploaded},
                         dict.fromkeys(self.uploaded, 2))

    def test_stale_or_skipped_verification_cannot_authorize_a_draft(self):
        for key, value in [("head_sha", MOVED), ("status", "queued"), ("conclusion", "failure"),
                           ("head_branch", "fork"), ("event", "pull_request"), ("path", "other.yml")]:
            with self.subTest(key=key), patch.dict(self.workflow, {key: value}):
                with self.assertRaises(release.ReleaseError):
                    release.check_ci(SHA)
        for job in self.jobs:
            for key, value in [("conclusion", "skipped"), ("head_sha", MOVED), ("status", "queued")]:
                with self.subTest(name=job["name"], key=key), patch.dict(job, {key: value}):
                    with self.assertRaisesRegex(release.ReleaseError, "Missing successful"):
                        release.check_ci(SHA)
        self.jobs.append(self.jobs[0])
        with self.assertRaisesRegex(release.ReleaseError, "ambiguous"):
            release.check_ci(SHA)
        self.assertIsNone(self.uploaded)

    def test_a_failed_verify_run_says_to_fix_or_rerun_instead_of_waiting(self):
        with patch.dict(self.workflow, {"conclusion": "failure"}):
            with self.assertRaisesRegex(release.ReleaseError, "ended with failure.*Fix or rerun"):
                release.check_ci(SHA)
        with patch.dict(self.workflow, {"status": "in_progress", "conclusion": None}):
            with self.assertRaisesRegex(release.Unfinished, "has not finished"):
                release.wait_ci(SHA, minutes=0)

    def test_a_lost_answer_does_not_end_the_wait_for_the_checks(self):
        good = release.api
        for lost, goes in ((14, True), (15, False)):
            left = [release.Lost("gh api did not complete successfully"), ValueError("no JSON")] * 8
            left = left[:lost]

            def api(route=""):
                if left and "ci.yml" in route:
                    raise left.pop()
                return good(route)

            with self.subTest(lost=lost), patch.object(release, "api", api), patch.object(release.time, "sleep"):
                if goes:
                    release.wait_ci(SHA)
                else:
                    with self.assertRaises((release.Lost, ValueError)):
                        release.wait_ci(SHA)
        # What GitHub did answer counts at once.
        with patch.dict(self.workflow, {"conclusion": "failure"}), patch.object(release.time, "sleep") as sleep:
            with self.assertRaisesRegex(release.ReleaseError, "ended with failure"):
                release.wait_ci(SHA)
        sleep.assert_not_called()

    def test_a_draft_waits_for_the_checks_of_its_commit(self):
        self.tag_object = None
        running = dict(self.workflow, status="in_progress", conclusion=None)
        done, tries = dict(self.workflow), []

        def sleep(_):
            tries.append(self.uploaded)
            self.workflow.update(done)

        self.workflow.update(running)
        with patch.object(release.time, "sleep", sleep):
            release.draft(TAG, SHA, self.root)
        self.assertEqual(tries, [None])
        self.assertIsNotNone(self.uploaded)
        self.assertIsNone(self.tag_object)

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

    def test_a_program_that_cannot_start_is_named_with_the_reason(self):
        gone = FileNotFoundError(2, "No such file or directory")
        with patch.object(release, "run", self.run_command), \
                patch.object(release.subprocess, "run", side_effect=gone):
            with self.assertRaisesRegex(release.ReleaseError, "^gh api could not start: No such file"):
                release.api()
            with self.assertRaisesRegex(release.ReleaseError, "attestation for bundle.json. gh attestation could not"):
                release.verify_asset(self.provenance, self.provenance, SHA, "0" * 64)
            with self.assertRaisesRegex(release.ReleaseError, "^git ls-tree could not start: No such file"):
                release.git_bytes("ls-tree", SHA)

    def test_a_tag_that_cannot_be_read_is_reported_with_the_reason(self):
        late = release.subprocess.TimeoutExpired("gh", 60)
        gone = FileNotFoundError(2, "No such file or directory")
        for error, reason in ((late, "took more than 60 seconds"), (gone, "could not start: No such file")):
            with self.subTest(reason=reason), patch.object(release, "run", self.run_command), \
                    patch.object(release.subprocess, "run", side_effect=error), \
                    self.assertRaisesRegex(release.ReleaseError, f"^Cannot read {TAG}. gh api {reason}"):
                release.check_tag(TAG, SHA)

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
        verified = [c[3].name for c in self.call if c[:3] == ("gh", "attestation", "verify")]
        self.assertEqual(verified, ["SHA256SUMS"])

    def test_incorrect_server_digest_fails_even_after_draft_creation(self):
        self.bad_upload = True
        with self.assertRaisesRegex(release.ReleaseError, "Leave the draft unpublished"):
            release.draft(TAG, SHA, self.root)
        self.assertIsNotNone(self.uploaded)

    def test_an_upload_that_was_cut_off_leaves_no_draft_in_the_way_of_a_retry(self):
        self.cut_off = True
        with self.assertRaisesRegex(release.ReleaseError, "was cut off"):
            release.draft(TAG, SHA, self.root)
        self.assertIsNone(self.uploaded)
        self.cut_off = False
        shutil.rmtree(self.root / "release-assets")
        release.draft(TAG, SHA, self.root)
        self.assertEqual(len(self.uploaded), 19)

    def test_a_tag_that_moves_during_the_upload_leaves_no_draft_in_the_way_of_a_retry(self):
        def move(*args, **_):
            result = self.fake_gh(*args)
            if args[:3] == ("gh", "release", "create"):
                self.tag_object = {"type": "commit", "sha": MOVED}
            return result

        with patch.object(release, "run", side_effect=move), \
                self.assertRaisesRegex(release.ReleaseError, "does not point"):
            release.draft(TAG, SHA, self.root)
        self.assertIsNone(self.uploaded)
        self.tag_object = {"type": "commit", "sha": SHA}
        shutil.rmtree(self.root / "release-assets")
        release.draft(TAG, SHA, self.root)
        self.assertEqual(len(self.uploaded), 19)

    def test_an_interrupt_or_a_malformed_reply_leaves_no_draft_in_the_way_of_a_retry(self):
        def interrupt(*args, **_):
            result = self.fake_gh(*args)
            if args[:3] == ("gh", "release", "create"):
                raise KeyboardInterrupt
            return result

        def malformed(*args, **_):
            result = self.fake_gh(*args)
            return "" if self.uploaded is not None and args[2].endswith(f"/git/matching-refs/tags/{TAG}") else result

        for stop, error in ((interrupt, KeyboardInterrupt), (malformed, ValueError)):
            with self.subTest(error=error):
                with patch.object(release, "run", side_effect=stop), self.assertRaises(error):
                    release.draft(TAG, SHA, self.root)
                self.assertIsNone(self.uploaded)
                shutil.rmtree(self.root / "release-assets")
                release.draft(TAG, SHA, self.root)
                self.assertEqual(len(self.uploaded), 19)
                self.uploaded = None
                shutil.rmtree(self.root / "release-assets")

    def test_a_failed_cleanup_does_not_hide_why_the_upload_failed(self):
        self.cut_off = True
        for step in ("--paginate", "DELETE"):
            def offline(*args, **_):
                if self.uploaded is not None and step in args:
                    raise release.ReleaseError("gh api did not complete successfully")
                return self.fake_gh(*args)

            with self.subTest(step=step), patch.object(release, "run", side_effect=offline), \
                    self.assertRaisesRegex(release.ReleaseError, "was cut off"):
                release.draft(TAG, SHA, self.root)
            self.assertIsNotNone(self.uploaded)
            self.uploaded = None
            shutil.rmtree(self.root / "release-assets")
        self.assertEqual(self.said.getvalue().count(f"draft of {TAG} may remain"), 2)

    def test_changed_source_at_the_same_commit_stops_before_attestation_or_draft(self):
        altered = {path: b"changed" for path in release.SourceBuild.REQUIRED}
        path = self.root / "platforms/spool-release-source" / release.source_name(TAG)
        path.write_bytes(release.SourceBuild.pack(altered, TAG, SHA))
        with self.assertRaisesRegex(release.ReleaseError, "staged source differs"):
            release.draft(TAG, SHA, self.root)
        self.assertFalse(self.call)
        self.assertIsNone(self.uploaded)

    def test_stage_streams_linux_gzip_verification_in_bounded_memory(self):
        target = "x86_64-unknown-linux-gnu"
        checkout = self.root / "stream-linux"
        native = checkout / "desktop/src-tauri/target/release"
        engine = checkout / "target/desktop-engine/release/spool"
        engine.parent.mkdir(parents=True)
        size = 16 * 1024 * 1024
        with engine.open("wb") as stream:
            for _ in range(size // 65536):
                stream.write(b"\x00" * 65536)
        output = checkout / "release-assets"
        cli, _ = (output / name for name in release.names(TAG, target))

        def simulate(*argv, **_):
            if argv == ("rustc", "-vV"):
                return f"host: {target}"
            if argv == (cli, "--version"):
                return "spool " + TAG[1:]
            if argv[4] == release.ROOT / "tests/desktop_bundle.py":
                folder = argv[-1]
                folder.mkdir()
                package = folder / "tested.deb"
                package.write_bytes(b"packaged")
                (folder / "SHA256SUMS").write_text(f"{asset_hash(b'packaged')}  {package.name}\n")
                return "signed"
            return ""

        tracemalloc.start()
        try:
            with patch.object(release, "run", side_effect=simulate):
                release.stage(TAG, target, native, engine, output)
            _, peak = tracemalloc.get_traced_memory()
        finally:
            tracemalloc.stop()
        self.assertLess(peak, 1024 * 1024)


if __name__ == "__main__":
    unittest.main()
