"""How Spool keeps itself at the newest release. No network, no account, no real installation."""

import errno
import io
import json
import os
from pathlib import Path
import shutil
import stat
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import zipfile

import install as updater
from test_install import PowerLoss, archive, native_binary, sha

FETCH = updater.fetch


class GitHub:
    """A few public releases, each with a command line, an app and one proof for both."""

    def __init__(self, target):
        self.target = target
        self.rows = {}
        self.files = {}
        self.calls = []
        self.offline = False

    def publish(self, tag, body="", target=None, **files):
        target = target or self.target
        cli = files.get("cli", native_binary(target, f"spool {tag[1:]}\n".encode()))
        mac = target in updater.MAC_CPU
        app = files.get("desktop", archive(tag, target=target) if mac else
                        native_binary(target, tag.encode(), nsis=target in updater.WIN_CPU))
        names = {updater.names("cli", target, tag)[0]: cli, updater.names("desktop", target, tag)[0]: app}
        bundle = updater.names("cli", target, tag)[1]
        commit = sha(tag.encode())[:40]
        names[bundle] = json.dumps({"commit": commit, "subjects": {n: sha(d) for n, d in names.items()}}).encode()
        self.files.update(names)
        self.rows[tag] = {
            "tag_name": tag, "draft": False, "prerelease": False, "published_at": "2026-01-01T00:00:00Z", "body": body,
            "commit": commit,
            "assets": [{"name": n, "digest": "sha256:" + sha(d), "state": "uploaded", "size": len(d)}
                       for n, d in names.items()]}

    def api(self, path):
        self.calls.append(path)
        if self.offline:
            raise updater.Stop("network_error")
        if path == "":
            return {"id": updater.REPO_ID, "full_name": updater.REPO, "private": False, "default_branch": "main"}
        if path == "/releases/latest":
            public = [tag for tag, row in self.rows.items() if not row["prerelease"]]
            return self.rows[max(public, key=updater.tag_version)] if public else None
        if path.startswith("/releases/tags/"):
            return self.rows.get(path.rpartition("/")[2])
        tag = path.rpartition("/")[2]
        return {"ref": "refs/tags/" + tag, "object": {"type": "commit", "sha": self.rows[tag]["commit"]}}

    def fetch(self, url, limit, file):
        if updater.PARCEL:
            return FETCH(url, limit, file)
        self.calls.append(url)
        return file.write(self.files[url.rpartition("/")[2]])


class KeepTests(unittest.TestCase):
    target = updater.MAC

    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.home = Path(root.name).resolve() / "home"
        self.home.mkdir()
        self.github = GitHub(self.target)
        self.github.publish("v1.0.0")
        self.running = []
        self.lent = False
        self.refused = False
        self.roots = 0, b'{"mediaType":"application/vnd.dev.sigstore.trustedroot+json;version=0.1"}\n'
        self.approved = True
        self.lasting = True
        self.swaps = []
        self.now = 1_800_000_000
        self.gh = str(self.home / "gh.exe")
        for name, fake in [("api", self.github.api), ("fetch", self.github.fetch), ("execute", self.execute),
                           ("processes", lambda: iter(self.running)), ("mac_replace", self.swap),
                           ("worker_active", lambda: self.lent)]:
            self.enter(patch.object(updater, name, side_effect=fake))
        self.enter(patch.object(updater.Keeper, "BRIEF", 0))
        self.enter(patch.object(updater, "APPLICATIONS", self.home.parent / "Applications"))
        self.enter(patch.object(updater.shutil, "which", side_effect=lambda name, path=None: self.gh))
        self.enter(patch.object(updater.time, "time", side_effect=lambda: self.now))
        self.enter(patch.dict(os.environ, {"SystemRoot": str(self.home), "LOCALAPPDATA": str(self.home / "local"),
                                           "APPDATA": str(self.home / ".config")}))
        os.environ.pop("XDG_CONFIG_HOME", None)

    def enter(self, manager):
        manager.__enter__()
        self.addCleanup(manager.__exit__, None, None, None)

    def swap(self, source, destination, both):
        self.swaps.append(str(destination))
        if both:
            other = source.with_name("other")
            destination.rename(other)
            source.rename(destination)
            other.rename(source)
        else:
            source.rename(destination)

    def execute(self, args, reason, **options):
        name = Path(args[0]).name
        if str(args[0]) == self.gh:
            if args[1] == "--version":
                return 0, b"gh version 2.88.1 (2026-03-12)"
            if args[1:] == ["attestation", "trusted-root"]:
                return self.roots
            if self.refused or self.roots[0]:
                raise updater.Stop(reason)
            proof = json.loads(args[args.index("--bundle") + 1].read_bytes())
            self.assertEqual(args[args.index("--source-digest") + 1], proof["commit"])
            subject = [{"name": n, "digest": {"sha256": d}} for n, d in proof["subjects"].items()]
            return 0, json.dumps([{"verificationResult": {"statement": {
                "predicateType": updater.PREDICATE, "subject": subject}}}]).encode()
        if name == "ditto":
            with zipfile.ZipFile(args[-2]) as package:
                package.extractall(args[-1])
            return 0, b""
        if name == "codesign":
            if args[1] == "-d":
                return 0, b'# designated => cdhash H"00"\n'
            needs = args[args.index("-R") + 1]
            self.assertIn(needs, (updater.DEVELOPER_ID, '=cdhash H"00"'))
            return (0 if self.lasting and needs != updater.DEVELOPER_ID else 3), b""
        if name == "spctl":
            return (0 if self.approved else 3), b""
        if name == "dpkg-deb":
            return 0, {"Package": b"spool", "Version": self.newest().encode(), "Architecture": b"amd64"}[args[-1]]
        if name == "powershell.exe":
            return 0, f"NotSigned\n{self.newest()}\n".encode()
        if args[1:] == ["--version"]:
            return 0, args[0].read_bytes()[96:]
        if args[1:] == ["/S", "/UPDATE"]:
            return self.setup(args[0])
        self.fail(f"Unexpected subprocess {args}")

    def newest(self):
        return max(self.github.rows, key=updater.tag_version)[1:]

    def tool(self, tag="v1.0.0", folder=".local/bin"):
        path = self.home / folder / "spool"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(self.github.files[updater.names("cli", self.target, tag)[0]])
        path.chmod(0o755)
        return path

    def bundle(self, tag="v1.0.0", folder=None):
        folder = folder or self.home / "Applications"
        folder.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(self.home / "app.zip", "w"):
            pass
        (self.home / "app.zip").write_bytes(self.github.files[updater.names("desktop", self.target, tag)[0]])
        with zipfile.ZipFile(self.home / "app.zip") as package:
            package.extractall(folder)
        (self.home / "app.zip").unlink()
        return folder / "Spool.app"

    def factory(self, name):
        """The locks of those who work with one of this person's pools."""
        state = self.home / name / ".spool"
        (state / "queue").mkdir(parents=True)
        for lock in ("software.lock", "queue/worker.lock"):
            (state / lock).touch()
        known = self.home / ".config/spool/factories"
        known.mkdir(parents=True, exist_ok=True)
        (known / (name + ".json")).write_text(json.dumps({"pool": str(state.with_name("pool.json"))}))
        return state

    def keep(self, when="now", running=None, **options):
        return updater.Keeper(self.home, self.target, running, **options).run(when)

    def row(self, report, path):
        return report["places"][str(path)]

    def main(self, *args, home=None, sent=b"", current="1.1.0"):
        """The same through the command that Rust calls."""
        with patch.object(sys, "argv", ["install.py", *map(str, args), "--current", current]), \
                patch.object(updater.Path, "home", return_value=home or self.home), \
                patch.object(updater, "host", return_value=self.target), \
                patch.object(sys, "stdin", SimpleNamespace(buffer=io.BytesIO(sent))):
            return updater.main()

    def test_what_the_one_line_installer_and_a_download_brought_follow_the_next_release(self):
        tool, app = self.tool(), self.bundle()
        shared = self.bundle(folder=updater.APPLICATIONS)
        self.github.publish("v1.1.0", "## What changed\n\n- Faster\n- Safer\n\n---\n\n- not this")
        report = self.keep()
        for path in (tool, app, shared):
            self.assertEqual(self.row(report, path)["version"], "1.1.0", path)
            self.assertEqual(self.row(report, path)["state"], "current")
        self.assertEqual(tool.read_bytes(), self.github.files["spool-v1.1.0-" + self.target])
        self.assertEqual(updater.here("desktop", app, self.target), "1.1.0")
        self.assertEqual(report["notes"], ["Faster", "Safer"])
        self.assertEqual(report["updated"], {"from": "1.0.0", "to": "1.1.0", "at": self.now})
        # Nothing is left beside them.
        self.assertEqual([p.name for p in tool.parent.iterdir()], ["spool"])
        self.assertEqual([p.name for p in app.parent.iterdir()], ["Spool.app"])

    def test_what_is_new_is_plain_text(self):
        body = "Intro\n\n- **It looks better.** [More](https://example.invalid/a)\n- Run `spool` as [docs](b) say\n\n---\n- a file"
        with patch.object(updater, "api", return_value={"body": body}):
            self.assertEqual(updater.changes("latest"), ["It looks better.", "Run spool as docs say"])

    def test_a_link_leads_to_the_program_that_is_replaced(self):
        real = self.tool(folder="tools")
        link = self.home / ".local/bin/spool"
        link.parent.mkdir(parents=True)
        link.symlink_to(real)
        self.github.publish("v1.1.0")
        report = self.keep()
        self.assertEqual(list(report["places"]), [str(real)])
        self.assertTrue(link.is_symlink())
        self.assertEqual(updater.here("cli", link.resolve(), self.target), "1.1.0")

    def test_a_link_into_an_app_is_about_the_whole_app(self):
        app = self.bundle(folder=self.home / "elsewhere")
        engine, link = app / "Contents/MacOS/spool", self.home / ".local/bin/spool"
        link.parent.mkdir(parents=True)
        link.symlink_to(engine)
        self.github.publish("v1.1.0")
        for running in (None, engine):
            self.assertEqual({path: row["kind"] for path, row in self.keep("due", running)["places"].items()},
                             {str(app): "desktop"})
        self.assertEqual(updater.here("desktop", app, self.target), "1.1.0")

    def test_builds_of_ones_own_and_other_programs_stay(self):
        own = self.tool()
        own.write_bytes(native_binary(self.target, b"spool 1.0.0\n") + b"")
        own.write_bytes(own.read_bytes()[:40] + b"mine" + own.read_bytes()[44:])
        app = self.bundle()
        (app / "Contents/MacOS/spool-desktop").write_bytes(native_binary(self.target, b"my app"))
        checkout = self.tool(folder="checkout/target/release")
        checkout.write_bytes(checkout.read_bytes()[:40] + b"dev!" + checkout.read_bytes()[44:])
        script = self.home / ".local/share/spool/bin/spool"
        script.parent.mkdir(parents=True)
        script.write_text("#!/bin/sh\necho spool 0.0.1\n")
        before = {p: updater.fingerprint(p) for p in (own, app, checkout, script)}
        self.github.publish("v1.1.0")
        report = self.keep(running=checkout)
        self.assertEqual({p: updater.fingerprint(p) for p in before}, before)
        for path in (own, app, checkout):
            self.assertEqual(self.row(report, path)["state"], "own")
            self.assertEqual(self.row(report, path)["to"], "1.1.0")
        self.assertNotIn(str(script), report["places"])
        # It is not downloaded and compared again until it changes.
        self.github.calls.clear()
        self.keep()
        self.assertFalse([c for c in self.github.calls if "download" in c or "tags/v1.0.0" in c])

    def test_a_registered_build_is_only_replaced_with_a_policy(self):
        tool = self.tool(folder=".local/share/spool/bin")
        tool.write_bytes(tool.read_bytes()[:40] + b"mine" + tool.read_bytes()[44:])
        updater.Installer(self.home, "cli", self.target, "1.0.0").run(
            "adopt", None, running=str(tool), checksum=updater.digest(tool))
        self.github.publish("v1.1.0")
        self.assertEqual(self.row(self.keep(), tool)["state"], "own")
        self.assertEqual(self.row(self.keep(registered=["cli"]), tool)["version"], "1.1.0")

    def test_a_system_without_a_release_is_told_so_and_not_asked_all_the_time(self):
        self.target = None
        for when in ("due", "now"):
            report = self.keep(when)
            self.assertEqual((report["status"], report["reason"]), ("unsupported", "unsupported_platform"))
            self.assertEqual(report["next_at"], self.now + 6 * 3600)
        self.assertEqual(self.github.calls, [])
        # Its worker is renewed all the same, so this is not the answer of an owner who said no.
        self.assertEqual(self.main("look")["status"], "unsupported")

    def test_what_came_from_a_computer_with_another_chip_needs_a_person_once(self):
        # An Intel Mac that updated itself.
        self.target = self.github.target = updater.MAC_INTEL
        self.github.publish("v1.0.0")
        tool, app = self.tool(), self.bundle()
        self.github.publish("v1.1.0")
        self.keep()
        # Its files go to one with an Apple chip, which runs them all the same.
        self.target = self.github.target = updater.MAC
        self.github.publish("v1.1.0")
        report = self.keep()
        self.assertEqual([(row["version"], row["state"]) for row in report["places"].values()], [("1.1.0", "current")] * 2)
        self.github.publish("v1.2.0")
        self.github.calls.clear()
        report = self.keep()
        for path in (tool, app):
            row = self.row(report, path)
            self.assertEqual((row["version"], row["state"], row.get("reason"), row["to"]),
                             ("1.1.0", "manual", "other_chip", "1.2.0"), path)
        # Whoever sends updates to this computer hears the same.
        seen = [(p["version"], p["state"], p.get("reason"), p["behind"]) for p in self.main("look", current="1.2.0")["places"]]
        self.assertEqual(seen, [("1.1.0", "manual", "other_chip", False)] * 2)
        self.assertEqual([p["version"] for p in self.main("look")["places"]], [])
        self.assertFalse([call for call in self.github.calls if "download" in call])
        # The install line brings the right ones. The record is still about the other computer.
        shutil.rmtree(app)
        self.tool("v1.1.0"), self.bundle("v1.1.0")
        for tag in ("v1.2.0", "v1.3.0"):
            self.github.publish(tag)
            self.now += 7 * 3600
            report = self.keep("due")
            for path in (tool, app):
                self.assertEqual((self.row(report, path)["version"], self.row(report, path)["state"]), (tag[1:], "current"))
        self.assertEqual(self.main("rollback", "--kind", "cli", "--running-cli", tool, current="1.3.0")["installed"], "1.2.0")

    def test_an_old_python_is_named(self):
        with patch.object(sys, "version_info", (3, 8, 20)):
            for action, status in (("keep", "error"), ("look", "stopped"), ("receive", "stopped")):
                self.assertEqual(self.main(action), {"version": 1, "status": status, "reason": "python_required"})

    def test_off_is_final_and_touches_nothing(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        base = self.home / ".local/share/spool/updates"
        base.mkdir(parents=True)
        (base / "off").touch()
        for when in ("due", "pause", "now", "finish"):
            self.assertEqual(self.keep(when)["status"], "off")
        self.assertFalse(self.github.calls)
        self.assertEqual([p.name for p in base.iterdir()], ["off"])
        self.assertEqual(updater.here("cli", tool, self.target), "1.0.0")

    def test_a_pass_is_due_after_six_hours_and_a_wrong_clock_does_not_stop_it(self):
        self.tool()
        self.assertEqual(self.keep("due")["status"], "complete")
        self.now += 6 * 3600 - 1
        self.assertEqual(self.keep("due")["status"], "not_due")
        self.now += 2
        self.assertEqual(self.keep("due")["status"], "complete")
        self.now -= 40 * 86400
        self.assertEqual(self.keep("due")["status"], "complete")

    def test_without_a_network_all_stays_and_the_next_try_comes_soon(self):
        tool = self.tool()
        self.keep()
        self.github.offline = True
        self.now += 7 * 3600
        report = self.keep("due")
        self.assertEqual((report["reason"], report["next_at"]), ("network_error", self.now + 900))
        self.assertEqual(self.row(report, tool)["version"], "1.0.0")

    def test_a_download_that_was_cut_off_comes_again_soon(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        whole = self.github.fetch
        with patch.object(updater, "fetch", side_effect=lambda url, limit, file: whole(url, limit, file) - 1):
            report = self.keep()
        self.assertEqual((self.row(report, tool)["reason"], report["next_at"]), ("network_error", self.now + 900))

    @unittest.skipIf(os.name == "nt", "there it means that another program holds the file")
    def test_what_sudo_left_to_root_is_named(self):
        self.tool()
        self.assertEqual(self.main("keep")["status"], "complete")
        with patch.object(updater, "exclusive", side_effect=PermissionError):
            with patch.object(updater.os, "access", return_value=False):
                self.assertEqual(self.main("keep"), {"version": 1, "status": "error", "reason": "not_yours"})
            with patch.object(updater.os, "access", return_value=True):
                self.assertEqual(self.main("keep")["reason"], "destination_busy")

    def test_without_githubs_command_line_nothing_is_fetched_and_the_reason_is_said(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        self.gh = None
        report = self.keep()
        self.assertEqual(report["reason"], "gh_required")
        row = self.row(report, tool)
        self.assertEqual((row["state"], row["reason"], row["to"]), ("waiting", "gh_required", "1.1.0"))
        self.assertFalse([c for c in self.github.calls if "download" in c])
        self.gh = str(self.home / "gh.exe")
        self.assertEqual(self.row(self.keep(), tool)["version"], "1.1.0")

    # What gh 2.89 says without a network. It ends with 1, as it does for a proof that is wrong.
    AWAY = 1, b"Failed to verify the TUF repository: failed to create TUF client: failed to load metadata"

    def test_a_line_that_drops_before_the_proof_is_no_forged_release(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        fetched = lambda: [call for call in self.github.calls if "download" in call]
        there, self.roots = self.roots, self.AWAY
        for _ in range(3):
            report = self.keep("due")
            row = self.row(report, tool)
            self.assertEqual((row["state"], row["reason"], row["version"]), ("waiting", "proof_unreachable", "1.0.0"))
            self.assertEqual(report["next_at"], self.now + 900)
            self.assertEqual(updater.here("cli", tool, self.target), "1.0.0")
            # Some networks never let it through, so the files are not fetched each time.
            self.assertEqual(len(fetched()), 2)
            self.now += 901
        self.roots = there
        self.assertEqual(self.row(self.keep("due"), tool)["version"], "1.1.0")

    def test_a_proof_that_is_wrong_is_never_a_dropped_line(self):
        tool = self.tool()
        self.keep()
        self.github.publish("v1.1.0")
        self.refused = True
        # The second one is for private repositories, and an older or newer gh may lack the command.
        for self.roots in (self.roots, (1, self.roots[1] + self.AWAY[1]), (1, b""), (1, b'unknown command "trusted-root"')):
            self.now += 7 * 3600
            report = self.keep("due")
            row = self.row(report, tool)
            self.assertEqual((row["state"], row["reason"]), ("waiting", "attestation_failed"), self.roots)
            self.assertEqual(report["next_at"], self.now + 6 * 3600)
            self.assertEqual(updater.here("cli", tool, self.target), "1.0.0")

    def test_an_exchange_waits_until_nobody_works_in_any_factory(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        here, other, new = self.factory("here"), self.factory("other"), self.home / "new/.spool"
        (new / "queue").mkdir(parents=True)
        (new / "software.lock").touch()
        for lock in (here / "software.lock", other / "software.lock", other / "queue/worker.lock",
                     new / "software.lock"):
            with updater.exclusive(lock):
                report = self.keep("due", state=new)
            row = self.row(report, tool)
            self.assertEqual((row["state"], row["reason"], row["tries"]), ("ready", "at_work", 0), lock)
            self.assertEqual(report["next_at"], self.now + 300)
            self.now += 300
        self.assertEqual(updater.here("cli", tool, self.target), "1.0.0")
        # A pause comes when it comes, and GitHub was just asked.
        self.now -= 1
        self.github.calls.clear()
        self.assertEqual(self.keep("due")["status"], "not_due")
        real = updater.Installer.activate

        def nobody_can_begin(*args, **options):
            with self.assertRaisesRegex(updater.Stop, "update_busy"), updater.exclusive(other / "software.lock"):
                pass
            return real(*args, **options)

        with patch.object(updater.Installer, "activate", autospec=True, side_effect=nobody_can_begin) as activate:
            self.assertEqual(self.row(self.keep("pause"), tool)["version"], "1.1.0")
        self.assertTrue(activate.called)
        self.assertFalse(self.github.calls)
        with updater.exclusive(other / "software.lock"):
            pass  # They go on.

    def test_an_update_never_waits_with_another_factorys_software_lock(self):
        tool = self.tool()
        first, second = self.factory("first"), self.factory("second")
        self.github.publish("v1.1.0")
        before = tool.read_bytes()
        clock = [0.0]
        acquired, waited = set(), []
        real = updater.exclusive
        blocked = None

        @updater.contextlib.contextmanager
        def lock(path, wait=0):
            nonlocal blocked
            if path.name != "software.lock":
                with real(path, wait):
                    yield
                return
            # Whichever factory the updater sees second is busy for 0.4 seconds.
            if acquired and path not in acquired and blocked is None:
                blocked = path
            if path == blocked and clock[0] < 0.4:
                self.assertEqual(wait, 0, "do not wait while another software lock is held")
                raise updater.Stop("update_busy")
            with real(path, wait):
                acquired.add(path)
                try:
                    yield
                finally:
                    acquired.remove(path)

        def wait(seconds):
            self.assertEqual(acquired, set(), "no factory is held between attempts")
            self.assertEqual(tool.read_bytes(), before)
            waited.append(seconds)
            clock[0] += seconds

        real_activate = updater.Installer.activate
        def activate(app, *args, **kwargs):
            self.assertEqual(acquired, {first / "software.lock", second / "software.lock"})
            return real_activate(app, *args, **kwargs)

        with patch.object(updater, "exclusive", side_effect=lock), \
                patch.object(updater.Keeper, "BRIEF", 1), \
                patch.object(updater.time, "monotonic", side_effect=lambda: clock[0]), \
                patch.object(updater.time, "sleep", side_effect=wait), \
                patch.object(updater.Installer, "activate", autospec=True, side_effect=activate):
            row = self.row(self.keep("due"), tool)
        self.assertEqual(row["version"], "1.1.0")
        self.assertEqual(waited, [0.2, 0.4])
        self.assertEqual(acquired, set())

    def test_a_wait_for_factory_locks_has_one_deadline_and_rechecks_registry(self):
        first, second = self.factory("first"), self.factory("second")
        keeper = updater.Keeper(self.home, self.target)
        clock = [0.0]
        acquired, scans = set(), []
        bad = [False]

        @updater.contextlib.contextmanager
        def lock(path, wait=0):
            self.assertEqual(wait, 0)
            if path == second / "software.lock":
                raise updater.Stop("update_busy")
            acquired.add(path)
            try:
                yield
            finally:
                acquired.remove(path)

        def wait(seconds):
            self.assertEqual(acquired, set())
            clock[0] += seconds

        def registry(_):
            scans.append(clock[0])
            if bad[0] and clock[0] > 0:
                raise ValueError("unreadable fixture")
            return {first, second}

        with patch.object(updater, "exclusive", side_effect=lock), \
                patch.object(updater, "factory_states", side_effect=registry), \
                patch.object(updater.time, "monotonic", side_effect=lambda: clock[0]), \
                patch.object(updater.time, "sleep", side_effect=wait):
            with self.assertRaisesRegex(updater.Stop, "^at_work$"), keeper.rest(0.5):
                self.fail("an active factory must not be exchanged")
            self.assertEqual(clock[0], 0.5)
            self.assertGreater(len(scans), 1)
            self.assertEqual(acquired, set())
            clock[0], bad[0] = 0.0, True
            with self.assertRaisesRegex(updater.Stop, "^factory_registry_unreadable$"), keeper.rest(0.5):
                self.fail("an unknown factory registry must not be exchanged")
            self.assertEqual(clock[0], 0.2)
            self.assertEqual(acquired, set())

    def test_an_unreadable_existing_factory_lock_holds_the_staged_exchange(self):
        tool, state = self.tool(), self.factory("here")
        other = self.factory("other")
        self.github.publish("v1.1.0")
        old = tool.read_bytes()
        real = updater.exclusive
        for fault in (state / "software.lock", other / "queue/worker.lock"):
            def closed(path, wait=0):
                if path == fault:
                    raise PermissionError(path)
                return real(path, wait)
            with patch.object(updater, "exclusive", side_effect=closed):
                report = self.keep()
            row = self.row(report, tool)
            self.assertEqual((row["state"], row["reason"], row["tries"]), ("waiting", "factory_closed", 0), fault)
            # No pause of the agents opens it, so there is no hurry.
            self.assertEqual(report["next_at"], self.now + 6 * 3600)
            self.assertEqual(tool.read_bytes(), old)
            self.now += 300
        # lstat must not mistake an inaccessible path for an absent lock.
        real_stat = Path.lstat
        fault = other / "software.lock"
        def unreadable(path, *args, **kwargs):
            if path == fault:
                raise PermissionError(path)
            return real_stat(path, *args, **kwargs)
        with patch.object(Path, "lstat", unreadable):
            report = self.keep()
        row = self.row(report, tool)
        self.assertEqual((row["state"], row["reason"], row["tries"]), ("waiting", "factory_closed", 0))
        self.assertEqual(tool.read_bytes(), old)
        self.now += 300
        # Once the same locks are known idle, no new approval or stage is required.
        self.assertEqual(self.row(self.keep(), tool)["version"], "1.1.0")

    @unittest.skipIf(os.name == "nt", "a link needs a right there")
    def test_a_factory_with_its_work_on_another_disk_waits_only_while_somebody_works(self):
        tool, state = self.tool(), self.factory("here")
        disk = state.rename(self.home.parent / "disk")
        state.symlink_to(disk)
        self.github.publish("v1.1.0")
        with updater.exclusive(disk / "queue/worker.lock"):
            row = self.row(self.keep(), tool)
        self.assertEqual((row["state"], row["reason"]), ("ready", "at_work"))
        # Whoever asks can name the same folder by its link.
        self.assertEqual(self.row(self.keep(state=state), tool)["version"], "1.1.0")
        # While that disk is away, nobody works there.
        disk.rename(disk.with_name("away"))
        self.github.publish("v1.2.0")
        self.assertEqual(self.row(self.keep(), tool)["version"], "1.2.0")

    def test_an_absent_factory_registration_holds_nothing_up(self):
        tool = self.tool()
        self.factory("here")
        self.factory("gone")
        shutil.rmtree(self.home / "gone")
        # A second intact record for the same factory adds no extra lock.
        known = self.home / ".config/spool/factories"
        shutil.copyfile(known / "here.json", known / "duplicate.json")
        self.github.publish("v1.1.0")
        self.assertEqual(self.row(self.keep(), tool)["version"], "1.1.0")

    def test_an_unknown_factory_registration_holds_the_staged_exchange(self):
        tool = self.tool()
        self.factory("here")
        hidden = self.factory("hidden")
        self.github.publish("v1.1.0")
        old = tool.read_bytes()
        known = self.home / ".config/spool/factories"
        record = known / "hidden.json"
        valid = record.read_bytes()
        real_open, real_stat, real_list = os.open, Path.lstat, os.listdir

        def refused(reason="factory_registry_unreadable", wait=300):
            report = self.keep()
            row = self.row(report, tool)
            self.assertEqual(tool.read_bytes(), old)
            self.assertEqual((row.get("state"), row.get("reason"), row.get("tries")), ("waiting", reason, 0))
            self.assertEqual(report["next_at"], self.now + wait)
            self.now += 300

        def unreadable(path, *args, **kwargs):
            if path in (record, record.name):
                raise PermissionError(path)
            return real_open(path, *args, **kwargs)

        def unsafe_stat(fault, *, mode, attributes=0):
            def changed(path, *args, **kwargs):
                if path == fault:
                    return SimpleNamespace(st_mode=mode, st_file_attributes=attributes)
                return real_stat(path, *args, **kwargs)
            return changed

        def hidden_entries(path):
            if path == known or (isinstance(path, int)
                                  and os.path.samestat(os.fstat(path), known.stat())):
                raise PermissionError(path)
            return real_list(path)

        duplicate = ('{"pool":' + json.dumps(str(hidden.with_name("pool.json"))) +
                     ',"pool":' + json.dumps(str(self.home / "gone/pool.json")) + '}').encode()
        with updater.exclusive(hidden / "software.lock"):
            for bad in (b"{", b"{}", b'{"pool":null}', b'{"pool":"relative/pool.json"}', duplicate):
                record.write_bytes(bad)
                refused()
            record.write_bytes(valid)
            with patch.object(os, "open", unreadable):
                refused()
            for fault, mode, attributes in (
                    (record, stat.S_IFLNK, 0), (record, stat.S_IFREG, 0x400),
                    (known, stat.S_IFLNK, 0), (known, stat.S_IFDIR, 0x400)):
                with patch.object(Path, "lstat", unsafe_stat(fault, mode=mode, attributes=attributes)):
                    # A link stays one until somebody changes it. No look before that can bring more.
                    refused(*(("unsafe_settings", 6 * 3600) if fault == known else ()))
            with patch.object(os, "listdir", hidden_entries):
                refused()
            if os.name == "posix":
                # Substitute the path only during open, restoring the original
                # before any post-read path check. The open descriptor must still
                # prove it names the original registration.
                alternate = known / "alternate"
                alternate.write_bytes(json.dumps({"pool": str(self.home / "gone/pool.json")}).encode())
                saved = known / "saved"
                def substituted(path, *args, **kwargs):
                    if path not in (record, record.name):
                        return real_open(path, *args, **kwargs)
                    record.rename(saved)
                    alternate.rename(record)
                    try:
                        return real_open(path, *args, **kwargs)
                    finally:
                        record.rename(alternate)
                        saved.rename(record)
                with patch.object(os, "open", substituted):
                    refused()
                alternate.unlink()
            # With the same record readable, its live software lease is known.
            row = self.row(self.keep(), tool)
            self.assertEqual((row["state"], row["reason"], row["tries"]),
                             ("ready", "at_work", 0))
            self.assertEqual(tool.read_bytes(), old)
        self.assertEqual(self.row(self.keep(), tool)["version"], "1.1.0")

    def test_an_unreadable_registry_waits_for_its_next_check_not_a_queue_pause(self):
        tool = self.tool()
        self.factory("here")
        hidden = self.factory("hidden")
        self.github.publish("v1.1.0")
        record = self.home / ".config/spool/factories/hidden.json"
        valid = record.read_bytes()
        old = tool.read_bytes()
        with updater.exclusive(hidden / "software.lock"):
            record.write_bytes(b"{")
            report = self.keep("due")
            row = self.row(report, tool)
            self.assertEqual((row["state"], row["reason"], row["tries"]),
                             ("waiting", "factory_registry_unreadable", 0))
            slot = row["slot"]
            self.assertEqual(report["next_at"], self.now + 300)
            self.assertEqual(tool.read_bytes(), old)
            # A shift or app finishing early cannot make an unknown registry readable.
            for when in ("pause", "finish", "due"):
                self.assertEqual(self.keep(when)["status"], "not_due")
            self.now += 300
            report = self.keep("due")
            row = self.row(report, tool)
            self.assertEqual((row["state"], row["reason"], row["tries"], row["slot"]),
                             ("waiting", "factory_registry_unreadable", 0, slot))
            self.assertEqual(report["next_at"], self.now + 300)
            self.assertEqual(tool.read_bytes(), old)
            record.write_bytes(valid)
            self.now += 300
            row = self.row(self.keep("due"), tool)
            # Once the registry can be read, a real live lease may need its normal pause.
            self.assertEqual((row["state"], row["reason"], row["tries"], row["slot"]),
                             ("ready", "at_work", 0, slot))
            self.assertEqual(tool.read_bytes(), old)
        self.assertEqual(self.row(self.keep("pause"), tool)["version"], "1.1.0")

    @unittest.skipIf(os.name == "nt", "Windows symlinks require extra user privileges")
    def test_settings_behind_a_link_hold_the_exchange_until_the_next_usual_look(self):
        tool = self.tool()
        self.factory("here")
        self.github.publish("v1.1.0")
        old = tool.read_bytes()
        settings = self.home / ".config/spool"
        settings.rename(self.home / "dotfiles")
        settings.symlink_to(self.home / "dotfiles")
        report = self.keep()
        row = self.row(report, tool)
        self.assertEqual((row["state"], row["reason"], row["tries"]), ("waiting", "unsafe_settings", 0))
        self.assertEqual((report["next_at"], tool.read_bytes()), (self.now + 6 * 3600, old))
        settings.unlink()
        (self.home / "dotfiles").rename(settings)
        self.assertEqual(self.row(self.keep(), tool)["version"], "1.1.0")

    def test_registry_directory_aliases_that_appear_during_scan_hold_the_exchange(self):
        tool = self.tool()
        self.factory("here")
        self.github.publish("v1.1.0")
        old = tool.read_bytes()
        known = self.home / ".config/spool/factories"
        real_stat = Path.lstat

        # Simulate Windows reporting a reparse attribute at the end of a scan
        # without changing the other stat fields, including file identity.
        for fault in (known, known.parent):
            seen = 0
            def changed(path, *args, **kwargs):
                nonlocal seen
                info = real_stat(path, *args, **kwargs)
                if path != fault:
                    return info
                seen += 1
                if seen == 1:
                    return info
                fields = ("st_mode", "st_nlink", "st_dev", "st_ino", "st_size",
                          "st_mtime_ns", "st_ctime_ns")
                return SimpleNamespace(**{field: getattr(info, field) for field in fields},
                                       st_file_attributes=0x400)
            with patch.object(Path, "lstat", changed):
                row = self.row(self.keep(), tool)
            self.assertGreaterEqual(seen, 2)
            self.assertEqual(tool.read_bytes(), old)
            self.assertEqual((row.get("state"), row.get("reason"), row.get("tries")),
                             ("waiting", "factory_registry_unreadable", 0))
            self.now += 300
        self.assertEqual(self.row(self.keep(), tool)["version"], "1.1.0")

    def test_in_a_pause_the_app_reads_that_it_can_end_now(self):
        tool, app = self.tool(), self.bundle()
        self.github.publish("v1.1.0")
        self.running = [app / "Contents/MacOS/spool-desktop"]
        self.keep("due", tool)
        # It may be in use all the time. That is no failed try.
        with patch.object(updater.time, "monotonic", side_effect=range(0, 10 ** 6, 50)), \
                patch.object(updater.time, "sleep") as slept:
            row = self.row(self.keep("pause", tool), app)
        self.assertEqual((row["state"], row["reason"], row["tries"], slept.call_count), ("ready", "in_use", 0, 1))

        def ends(_):
            said = json.loads((self.home / ".local/share/spool/updates/auto.json").read_bytes())
            self.assertEqual(self.row(said, app)["reason"], "in_use")
            # The service can run from inside the app, and becomes the new one.
            self.running = [app / "Contents/MacOS/spool"]

        with patch.object(updater.time, "sleep", side_effect=ends):
            report = self.keep("pause", tool)
        self.assertEqual([row["version"] for row in report["places"].values()], ["1.1.0", "1.1.0"])
        # The app that ended asks too, and finds nothing to do.
        self.github.calls.clear()
        self.assertEqual(self.keep("finish", app / "Contents/MacOS/spool")["status"], "not_due")
        self.assertFalse(self.github.calls)

    def test_a_command_line_waits_for_the_app_that_is_open_but_not_for_ever(self):
        tool, app = self.tool(), self.bundle()
        self.github.publish("v1.1.0")
        self.running = [app / "Contents/MacOS/spool-desktop"]
        report = self.keep("due")
        self.assertEqual(self.row(report, app)["reason"], "in_use")
        self.assertEqual(self.row(report, tool)["reason"], "with_app")
        self.now += 86401
        self.assertEqual(self.row(self.keep("due"), tool)["version"], "1.1.0")
        self.assertEqual(updater.here("desktop", app, self.target), "1.0.0")
        # A look while the clock is ahead makes it no longer than that.
        self.github.publish("v1.2.0")
        right = self.now
        self.now += 30 * 86400
        self.assertEqual(self.row(self.keep("due"), tool)["reason"], "with_app")
        self.now = right + 7 * 3600
        self.assertEqual(self.row(self.keep("due"), tool)["reason"], "with_app")
        self.now += 86401
        self.assertEqual(self.row(self.keep("due"), tool)["version"], "1.2.0")

    def test_the_app_that_ends_is_exchanged_together_with_the_command_line(self):
        tool, app = self.tool(), self.bundle()
        self.github.publish("v1.1.0")
        engine = app / "Contents/MacOS/spool"
        self.running = [app / "Contents/MacOS/spool-desktop"]
        self.keep("due", engine)
        self.github.calls.clear()
        with patch.object(updater.time, "sleep", side_effect=lambda _: self.running.clear()):
            report = self.keep("finish", engine)
        self.assertEqual([row["version"] for row in report["places"].values()], ["1.1.0", "1.1.0"])
        self.assertEqual(updater.here("desktop", app, self.target), "1.1.0")
        self.assertEqual(updater.here("cli", tool, self.target), "1.1.0")
        # What was asked a moment ago is not asked again while the app is closed.
        self.assertFalse(self.github.calls)

    def test_an_older_app_has_the_command_line_wait_for_its_end(self):
        tool, app = self.tool(folder=".local/share/spool/bin"), self.bundle()
        self.github.publish("v1.1.0")
        self.running = [app / "Contents/MacOS/spool-desktop"]
        self.keep("due", tool)
        with patch.object(updater.time, "sleep", side_effect=lambda _: self.running.clear()) as slept:
            report = self.keep("finish", tool)
        self.assertTrue(slept.called)
        self.assertEqual(self.row(report, app)["version"], "1.1.0")

    def test_what_homebrew_brought_is_left_to_homebrew(self):
        tool = self.tool(folder="prefix/Cellar/spool/1.0.0/bin")
        link = self.home / "prefix/bin/spool"
        link.parent.mkdir()
        link.symlink_to(tool)
        self.assertEqual(self.row(self.keep("now", link), tool)["state"], "current")
        self.github.publish("v1.1.0")
        row = self.row(self.keep("now", link), tool)
        self.assertEqual((row["state"], row["reason"], row["to"]), ("manual", "homebrew", "1.1.0"))
        self.assertEqual(updater.here("cli", tool, self.target), "1.0.0")

    def test_what_homebrew_brought_renews_other_computers_if_it_is_the_release(self):
        tool = self.tool(folder="prefix/Cellar/spool/1.0.0/bin")
        untouched = tool.read_bytes()

        def look():
            with patch.object(updater, "published", wraps=updater.published) as asked:
                row = self.row(self.keep("now", tool, peers=True), tool)
            return row["state"], row["exact"], "v1.0.0" in [call.args[-1] for call in asked.call_args_list]

        self.assertEqual(look(), ("current", True, True))
        self.assertEqual(look(), ("current", True, False), "compared once")
        tool.write_bytes(untouched[:40] + b"mine" + untouched[44:])
        self.assertEqual(look(), ("current", False, True))
        self.assertEqual(look(), ("current", False, False))
        tool.write_bytes(untouched)
        self.assertEqual(look(), ("current", True, True))

    def test_whoever_turns_it_off_during_a_pass_stops_the_exchange(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        real = updater.verify

        def turned_off(*args):
            (self.home / ".local/share/spool/updates/off").touch()
            return real(*args)

        with patch.object(updater, "verify", side_effect=turned_off):
            self.keep()
        self.assertEqual(updater.here("cli", tool, self.target), "1.0.0")

    def test_an_app_only_waits_for_an_exchange_that_was_tried_beside_it(self):
        app = self.bundle()
        self.github.publish("v1.1.0")
        self.running = [app / "Contents/MacOS/spool-desktop"]
        with patch.object(updater, "approved", side_effect=lambda path: path == app):
            row = self.row(self.keep(), app)
        self.assertEqual((row["state"], row["reason"]), ("waiting", "os_not_approved"))
        # Neither one is approved, so the next may follow.
        self.approved = False
        self.assertEqual(self.row(self.keep(), app)["state"], "ready")

    def test_an_app_that_macos_would_ask_about_again_waits_for_a_person(self):
        tool, app = self.tool(), self.bundle()
        engine = app / "Contents/MacOS/spool"
        self.github.publish("v1.1.0")
        self.lasting = False
        for when in ("due", "pause", "finish", "check"):
            self.now += 7 * 3600
            report = self.keep(when, engine)
            row = self.row(report, app)
            self.assertEqual((row["state"], row["reason"], row["version"]), ("manual", "asks_again", "1.0.0"), when)
            # A terminal has its own permission, so its command line is new long since.
            self.assertEqual(self.row(report, tool)["version"], "1.1.0")
        # Somebody says yes while the app is open. That holds until it ends.
        self.running = [app / "Contents/MacOS/spool-desktop"]
        row = self.row(self.keep("now", engine), app)
        self.assertEqual((row["state"], row["reason"], row["agreed"]), ("ready", "in_use", True))
        self.running = []
        self.assertEqual(self.row(self.keep("finish", engine), app)["version"], "1.1.0")
        # That yes was for one version.
        self.github.publish("v1.2.0")
        self.now += 7 * 3600
        self.assertEqual(self.row(self.keep("due", engine), app)["reason"], "asks_again")

    def test_a_command_line_that_the_system_starts_waits_for_a_person_too(self):
        tool, agents = self.tool(), self.home / "Library/LaunchAgents"
        agents.mkdir(parents=True)
        (agents / "ai.ashlr.spool.0123.plist").touch()
        self.github.publish("v1.1.0")
        self.lasting = False
        self.assertEqual(self.row(self.keep("due"), tool)["reason"], "asks_again")
        self.assertEqual(self.row(self.keep("now"), tool)["version"], "1.1.0")
        # With a signature that lasts nobody has to be there.
        self.github.publish("v1.2.0")
        self.lasting = True
        self.now += 7 * 3600
        self.assertEqual(self.row(self.keep("due"), tool)["version"], "1.2.0")

    def test_two_failed_tries_then_only_the_next_version_or_a_click(self):
        app = self.bundle()
        self.github.publish("v1.1.0")
        with patch.object(updater, "mac_replace", side_effect=updater.Stop("swap_failed")) as swap:
            for state, calls in (("waiting", 1), ("failed", 2), ("failed", 2)):
                row = self.row(self.keep("due"), app)
                self.assertEqual((row["state"], row["reason"], swap.call_count), (state, "swap_failed", calls))
                self.now += 7 * 3600
            self.assertEqual(updater.here("desktop", app, self.target), "1.0.0")
            self.keep("now")
            self.assertEqual(swap.call_count, 3)
        self.now += 7 * 3600
        self.github.publish("v1.2.0")
        self.assertEqual(self.row(self.keep("due"), app)["version"], "1.2.0")

    def closed(self, tool):
        """A system that lets nobody write to this program."""
        real = os.replace

        def replace(source, destination):
            if destination == tool:
                raise PermissionError(1, "no", "/a/path")
            real(source, destination)

        return patch.object(updater.os, "replace", side_effect=replace)

    def test_a_try_that_the_system_stops_counts_too(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        with self.closed(tool):
            row = self.row(self.keep("due"), tool)
        self.assertEqual((row["state"], row["reason"], row["tries"]), ("waiting", "destination_busy", 1))
        tool.unlink()
        self.github.rows.pop("v1.1.0")
        app = self.bundle()
        self.github.publish("v1.1.0")
        for error, reason in ((PermissionError(1, "no", "/a/path"), "destination_busy"),
                              (OSError(5, "no", "/a/path"), "invalid_or_unavailable")):
            with patch.object(updater, "mac_replace", side_effect=error) as swap:
                self.keep("now")
                for _ in range(3):
                    self.now += 7 * 3600
                    row = self.row(self.keep("due"), app)
                # Otherwise the app would end again and again for nothing.
                self.assertEqual((row["state"], row["reason"], swap.call_count), ("failed", reason, 2))

    def test_a_rollback_that_fails_holds_nothing_back(self):
        tool, app = self.tool(), self.bundle()
        self.github.publish("v1.1.0")
        self.keep()
        self.assertEqual(self.main("rollback", "--kind", "cli", "--running-cli", tool)["status"], "rolled_back")
        said = self.home / ".local/share/spool/updates/auto.json"
        before = json.loads(said.read_bytes())
        ask = ("rollback", "--kind", "desktop", "--running-cli", app / "Contents/MacOS/spool", "--failed")
        # One that is open has opened after all.
        self.running = [app / "Contents/MacOS/spool-desktop"]
        self.assertEqual(self.main(*ask)["reason"], "desktop_running")
        self.assertEqual(json.loads(said.read_bytes()), before)
        self.running = []
        with patch.object(updater, "mac_replace", side_effect=updater.Stop("swap_failed")):
            self.assertEqual(self.main(*ask)["reason"], "swap_failed")
        self.assertEqual(self.row(json.loads(said.read_bytes()), app)["state"], "current")
        # What was chosen for the command line still holds.
        self.assertEqual({key: json.loads(said.read_bytes())[key] for key in ("held", "held_for")},
                         {key: before[key] for key in ("held", "held_for")})

    def test_a_rollback_is_not_undone(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        self.keep()
        place = updater.Installer(self.home, "cli", self.target, "1.1.0", tool)
        self.assertEqual(place.run("rollback", None)["status"], "rolled_back")
        self.assertEqual(updater.here("cli", tool, self.target), "1.0.0")
        held = {"kind": "cli", "version": "1.0.0", "state": "held", "to": "1.1.0"}
        # This is said at once, and by every pass that comes.
        said = json.loads((self.home / ".local/share/spool/updates/auto.json").read_bytes())
        self.assertEqual(self.row(said, tool), held)
        row = self.row(self.keep("due"), tool)
        self.assertEqual({key: row[key] for key in held}, held)
        # Somebody presses Check for updates, perhaps for another program.
        row = self.row(self.keep("check"), tool)
        self.assertEqual({key: row[key] for key in held}, held)
        # Only their own word brings it back.
        self.assertEqual(self.row(self.keep("now"), tool)["version"], "1.1.0")
        self.assertEqual(place.run("rollback", None)["status"], "rolled_back")
        self.github.publish("v1.2.0")
        self.now += 7 * 3600
        self.assertEqual(self.row(self.keep("due"), tool)["version"], "1.2.0")

    def test_a_way_back_waits_for_no_agent_but_says_to_end_the_shift(self):
        tool, app = self.tool(), self.bundle()
        self.factory("here")
        new = self.home / "new/.spool"
        (new / "queue").mkdir(parents=True)
        self.github.publish("v1.1.0")
        self.keep()
        said = (self.home / ".local/share/spool/updates/auto.json").read_bytes()
        ask = ("rollback", "--kind", "cli", "--running-cli", tool, "--state", new)
        # One of the list, wherever this was typed, and the one beside the pool that was named.
        for state in (self.home / "here/.spool", new):
            with updater.exclusive(state / "queue/worker.lock"):
                done = self.main(*ask)
                self.assertEqual((done["status"], done["reason"]), ("error", "end_work"))
                self.assertEqual(updater.here("cli", tool, self.target), "1.1.0")
                self.assertEqual((self.home / ".local/share/spool/updates/auto.json").read_bytes(), said)
        # An app that did not open is taken back all the same, as nobody has one until then.
        with updater.exclusive(self.home / "here/.spool/queue/worker.lock"):
            back = self.main("rollback", "--kind", "desktop", "--running-cli", app / "Contents/MacOS/spool", "--failed")
        self.assertEqual(back["status"], "rolled_back")
        self.assertEqual(self.main(*ask)["status"], "rolled_back")

    def test_a_way_back_that_was_cut_off_is_finished_and_one_that_failed_is_undone(self):
        paths = {"cli": self.tool(), "desktop": self.bundle()}
        self.github.publish("v1.1.0")
        real = updater.probe
        for error, version, state in ((PowerLoss(), "1.0.0", "held"), (updater.Stop("version_mismatch"), "1.1.0", "current")):
            for kind, path in paths.items():
                self.keep()
                place = updater.Installer(self.home, kind, self.target, "1.1.0", path)

                def fault(tried, *args, **options):
                    if tried == path:
                        raise error
                    return real(tried, *args, **options)

                with patch.object(updater, "probe", side_effect=fault), self.assertRaises(type(error)):
                    place.run("rollback", None)
                self.assertEqual(updater.here(kind, path, self.target), version)
                # The next pass keeps to what the person chose, and nothing is left beside it.
                row = self.row(self.keep("due"), path)
                self.assertEqual((row["version"], row["state"]), (version, state), kind)
                self.assertEqual(updater.here(kind, path, self.target), version)
                place.load()
                self.assertEqual((place.managed, place.state["pending"]), (True, None))
                self.assertFalse(list(path.parent.glob(".spool-update-*")))

    def test_an_app_that_did_not_open_is_tried_again_when_somebody_asks(self):
        app = self.bundle()
        self.github.publish("v1.1.0")
        self.keep()
        engine = app / "Contents/MacOS/spool"
        self.assertEqual(self.main("rollback", "--kind", "desktop", "--running-cli", engine, "--failed")["status"], "rolled_back")
        # The button says Try again then.
        self.assertEqual(self.row(self.keep("due"), app)["reason"], "did_not_open")
        self.assertEqual(self.row(self.keep("check"), app)["version"], "1.1.0")

    @unittest.skipIf(os.name == "nt", "Windows has other rights")
    def test_whoever_could_start_the_old_one_can_start_the_new_one(self):
        tool = self.tool()
        modes = (0o700, 0o700), (0o750, 0o750), (0o711, 0o711), (0o755, 0o755), (0o777, 0o755), (0o4775, 0o755)
        for number, (before, after) in enumerate(modes, 1):
            tool.chmod(before)
            self.github.publish(f"v1.{number}.0")
            self.assertEqual(self.row(self.keep(), tool)["version"], f"1.{number}.0")
            self.assertEqual(oct(stat.S_IMODE(tool.stat().st_mode)), oct(after))
            self.assertEqual(self.main("rollback", "--kind", "cli", "--running-cli", tool)["status"], "rolled_back")
            self.assertEqual(oct(stat.S_IMODE(tool.stat().st_mode)), oct(after))

    def test_going_back_is_about_the_program_that_asks(self):
        tool, app = self.tool(), self.bundle()
        self.github.publish("v1.1.0")
        self.keep()
        engine = app / "Contents/MacOS/spool"
        status = self.main("status", "--kind", "desktop", "--running-cli", tool)
        self.assertEqual((status["installed"], status["previous"]), ("1.1.0", "1.0.0"))
        back = self.main("rollback", "--kind", "cli", "--running-cli", tool)
        self.assertEqual((back["status"], back["destination"]), ("rolled_back", str(tool)))
        self.assertEqual(updater.here("desktop", app, self.target), "1.1.0")
        # An app that did not open is taken back by the engine that it left.
        back = self.main("rollback", "--kind", "desktop", "--running-cli", engine, "--failed")
        self.assertEqual(back["status"], "rolled_back")
        row = self.row(self.keep("due"), app)
        self.assertEqual((row["state"], row["reason"], row["version"]), ("held", "did_not_open", "1.0.0"))

    def test_the_way_back_is_open_where_nobody_can_be_asked(self):
        tool, app = self.tool(), self.bundle()
        self.github.publish("v1.1.0")
        there, gh = self.roots, self.gh
        for nobody in ((self.AWAY, gh), (there, None)):
            self.roots, self.gh = there, gh
            self.keep()
            self.roots, self.gh = nobody
            # An app that did not open is taken back like this, too.
            for kind, path, running in (("cli", tool, tool), ("desktop", app, app / "Contents/MacOS/spool")):
                self.assertEqual(updater.here(kind, path, self.target), "1.1.0")
                back = self.main("rollback", "--kind", kind, "--running-cli", running, "--failed")
                self.assertEqual((back["status"], back["reason"]), ("rolled_back", None), (kind, nobody))
                self.assertEqual(updater.here(kind, path, self.target), "1.0.0")

    def test_a_way_back_that_is_refused_or_was_changed_stays_closed(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        self.keep()
        said = self.home / ".local/share/spool/updates/auto.json"
        old, = self.home.rglob("spool-v1.0.0-" + self.target)
        whole = old.read_bytes()

        def back(reason):
            done = self.main("rollback", "--kind", "cli", "--running-cli", tool)
            self.assertEqual((done["status"], done["reason"]), ("error", reason))
            self.assertEqual(updater.here("cli", tool, self.target), "1.1.0")
            after = json.loads(said.read_bytes())
            self.assertEqual((self.row(after, tool)["state"], after["held"]), ("current", None))

        self.refused = True
        back("attestation_failed")
        self.refused, self.roots = False, self.AWAY
        other = whole[:40] + b"mine" + whole[44:]
        old.write_bytes(other)
        back("digest_mismatch")
        # Also if somebody changes it after it was compared, or changes its checksum in the record as well.
        real = updater.verify

        def swapped(*args):
            try:
                real(*args)
            finally:
                old.write_bytes(other)

        old.write_bytes(whole)
        with patch.object(updater, "verify", side_effect=swapped):
            back("digest_mismatch")
        record, = self.home.rglob("state.json")
        state = json.loads(record.read_bytes())
        state["previous"]["asset"] = sha(other)
        record.write_text(json.dumps(state))
        back("digest_mismatch")

    def test_what_is_new_is_never_taken_without_an_answer(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        with updater.exclusive(self.factory("here") / "software.lock"):
            self.assertEqual(self.row(self.keep("due"), tool)["state"], "ready")
        there, gh = self.roots, self.gh
        for self.roots, self.gh, reason in ((self.AWAY, gh, "proof_unreachable"), (there, None, "gh_required")):
            self.now += 901
            row = self.row(self.keep("due"), tool)
            self.assertEqual((row["state"], row["reason"]), ("waiting", reason))
            with self.assertRaisesRegex(updater.Stop, reason):
                updater.Installer(self.home, "cli", self.target, "1.0.0", tool).run("install", "v1.1.0")
            self.assertEqual(updater.here("cli", tool, self.target), "1.0.0")

    def test_no_downgrade_and_no_release_that_was_withdrawn(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        with updater.exclusive(self.factory("here") / "software.lock"):
            self.assertEqual(self.row(self.keep("due"), tool)["state"], "ready")
        # It waits in the cache, and the maintainers take it back.
        self.github.rows["v1.1.0"]["prerelease"] = True
        self.now += 7 * 3600
        self.assertEqual(self.row(self.keep("due"), tool), {"kind": "cli", "version": "1.0.0", "state": "current"})
        self.assertEqual(updater.here("cli", tool, self.target), "1.0.0")
        self.assertFalse(list(self.home.rglob("spool-v1.1.0-*")))
        # Whoever has one that was withdrawn keeps it until there is a newer one.
        tool.write_bytes(self.github.files["spool-v1.1.0-" + self.target])
        self.now += 7 * 3600
        self.assertEqual(self.row(self.keep("due"), tool)["version"], "1.1.0")
        self.github.publish("v1.2.0")
        self.now += 7 * 3600
        self.assertEqual(self.row(self.keep("due"), tool)["version"], "1.2.0")

    def test_a_full_disk_stops_it_before_the_download(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        full = shutil._ntuple_diskusage(10 ** 12, 10 ** 12 - 1000, 1000)
        with patch.object(updater.shutil, "disk_usage", return_value=full):
            row = self.row(self.keep(), tool)
        self.assertEqual((row["state"], row["reason"]), ("waiting", "disk_full"))
        self.assertFalse([c for c in self.github.calls if "download" in c])

    def test_a_full_quota_is_no_lost_network(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        # The disk has room, but not for this person or not for a file of this size.
        for number in (errno.ENOSPC, errno.EDQUOT, errno.EFBIG):
            with patch.object(updater, "fetch", side_effect=OSError(number, "no")):
                report = self.keep()
            row = self.row(report, tool)
            self.assertEqual((row["state"], row["reason"]), ("waiting", "disk_full"))
            # Everything would be fetched again after a quarter of an hour otherwise.
            self.assertEqual(report["next_at"], self.now + 6 * 3600)

    def test_somebody_elses_folder_needs_a_person(self):
        tool = self.tool()
        self.github.publish("v1.1.0")
        with patch.object(updater.os, "access", return_value=False):
            row = self.row(self.keep(), tool)
        self.assertEqual((row["state"], row["reason"], row["to"]), ("manual", "not_writable", "1.1.0"))

    def test_two_never_do_this_at_once(self):
        self.tool()
        self.keep()
        with updater.exclusive(self.home / ".local/share/spool/updates/auto.lock"):
            with self.assertRaisesRegex(updater.Stop, "update_busy"):
                self.keep()

    def test_power_that_fails_at_any_step_leaves_a_program_that_starts(self):
        for name in ("write", "sync_dir", "sync_file", "mac_replace", "verify"):
            real = getattr(updater, name)
            for count in range(1, 60):
                shutil.rmtree(self.home, ignore_errors=True)
                self.home.mkdir()
                self.github.rows.pop("v1.1.0", None)
                app, tool = self.bundle(), self.tool()
                self.keep()
                self.github.publish("v1.1.0")
                calls = [0]

                def fails(*args, **options):
                    calls[0] += 1
                    if calls[0] == count:
                        raise PowerLoss()
                    return self.swap(*args) if name == "mac_replace" else real(*args, **options)

                try:
                    with patch.object(updater, name, side_effect=fails):
                        self.keep()
                except PowerLoss:
                    pass
                else:
                    break
                with self.subTest(step=name, count=count):
                    whole = {updater.fingerprint(self.bundle(tag, self.home / tag)): tag for tag in self.github.rows}
                    self.assertIn(updater.fingerprint(app), whole)
                    self.assertIn(updater.here("cli", tool, self.target), ("1.0.0", "1.1.0"))
                    for _ in range(2):
                        self.now += 7 * 3600
                        report = self.keep("due")
                    self.assertEqual({row["version"] for row in report["places"].values()}, {"1.1.0"}, report)
            else:
                self.fail("never came to an end")

    def test_a_file_that_a_person_put_there_after_an_update_broke_off_follows_the_next_release(self):
        real = os.replace

        def replace(source, destination):
            real(source, destination)
            if destination == tool:
                raise PowerLoss()

        def swap(source, destination, both):
            self.swap(source, destination, both)
            raise PowerLoss()

        for kind, run in (("cli", self.tool), ("desktop", self.bundle)):
            with self.subTest(kind=kind):
                shutil.rmtree(self.home)
                self.home.mkdir()
                for tag in ("v1.1.0", "v1.2.0", "v1.3.0"):
                    self.github.rows.pop(tag, None)
                tool = path = run()
                self.keep()
                self.github.publish("v1.1.0")
                with patch.object(updater.os, "replace", side_effect=replace), \
                        patch.object(updater, "mac_replace", side_effect=swap), self.assertRaises(PowerLoss):
                    self.keep()
                self.assertEqual(updater.here(kind, path, self.target), "1.1.0")
                self.github.publish("v1.2.0")
                if kind == "desktop":
                    shutil.rmtree(path)
                run("v1.2.0")
                self.github.publish("v1.3.0")
                # By hand it still touches nothing that somebody else put there.
                running = path / "Contents/MacOS/spool" if kind == "desktop" else path
                for action, reason in (("recover", "recovery_conflict"), ("rollback", "recovery_required")):
                    done = self.main(action, "--kind", kind, "--running-cli", running)
                    self.assertEqual((done["status"], done["reason"]), ("error", reason))
                    self.assertEqual(updater.here(kind, path, self.target), "1.2.0")
                row = self.row(self.keep(), path)
                self.assertEqual((row["version"], row["state"]), ("1.3.0", "current"))
                self.assertEqual(updater.here(kind, path, self.target), "1.3.0")
                # What the broken update left behind goes after a day.
                self.now = max(self.now, int(path.stat().st_mtime)) + 2 * 86400
                self.keep()
                self.assertFalse(list(self.home.rglob(".spool-update-*")))

    def test_a_build_of_ones_own_that_took_the_place_of_a_broken_update_stays(self):
        tool, real = self.tool(), os.replace
        self.keep()
        self.github.publish("v1.1.0")

        def replace(source, destination):
            real(source, destination)
            if destination == tool:
                raise PowerLoss()

        with patch.object(updater.os, "replace", side_effect=replace), self.assertRaises(PowerLoss):
            self.keep()
        own = tool.read_bytes()[:40] + b"mine" + tool.read_bytes()[44:]
        tool.write_bytes(own)
        # Somebody may have tidied up beside it, too.
        shutil.rmtree(next(tool.parent.glob(".spool-update-*")))
        self.github.publish("v1.2.0")
        self.assertEqual(self.row(self.keep(), tool)["state"], "own")
        self.assertEqual(tool.read_bytes(), own)

    def test_leftovers_of_a_broken_pass_go_after_a_day(self):
        tool = self.tool()
        self.keep(peers=True)
        old = tool.parent / (".spool-update-" + "a" * 32)
        new = tool.parent / (".spool-update-" + "b" * 32)
        other = tool.parent / ".spool-update-notes"
        for folder in (old, new, other):
            folder.mkdir()
            os.utime(folder, (self.now - 90000 if folder != new else self.now,) * 2)
        self.keep()
        self.assertEqual([p.exists() for p in (old, new, other)], [False, True, True])
        # So does what the install line left when it was ended by force.
        file, folder, own = (tool.with_name(name) for name in (".spool-new-123", ".spool-new-AbC123", ".spool-notes"))
        for path in (file, own):
            path.write_text("half")
        (folder / "old").mkdir(parents=True)
        for when, there in ((self.now, True), (self.now - 90000, False)):
            for path in (file, folder, own):
                os.utime(path, (when, when))
            self.keep()
            self.assertEqual([p.exists() for p in (file, folder, own)], [there, there, True])
        # The way back stays.
        self.assertTrue(list(self.home.rglob("spool-v1.0.0-*")))

    def month(self, days=32):
        """One look on each day, as long as some other Spool is here. Returns where the copies are."""
        for _ in range(days):
            self.now += 86400
            self.keep("due")
        return self.home / ".local/share/spool/updates"

    def moving(self):
        """A program in a folder of one's own beside the usual one, and the record with its copies."""
        self.tool()
        path = self.tool(folder="disk/tools")
        self.github.publish("v1.1.0")
        self.keep(running=path)
        own = updater.Installer(self.home, "cli", self.target, None, path).base
        self.assertEqual(len(list(own.glob("cache-*"))), 2)
        return path, own

    def test_the_copies_of_a_program_that_is_gone_go_after_a_month(self):
        path, own = self.moving()
        # An older Spool reads this one, and takes no word there that it does not know.
        self.assertEqual(json.loads((own / "state.json").read_bytes()).keys(),
                         updater.Installer(self.home, "cli", self.target, None, path).state.keys())
        path.rename(path.with_name("old"))
        self.month(29)
        self.assertEqual(len(list(own.glob("cache-*"))), 2)
        # Whoever puts it back in time has all of it, and its month begins again when it goes once more.
        path.with_name("old").rename(path)
        self.month(1)
        path.unlink()
        self.month(29)
        self.assertEqual(len(list(own.glob("cache-*"))), 2)
        updates = self.month(3)
        self.assertFalse(own.exists())
        # The usual one is there, and keeps its way back.
        self.assertEqual([len(list(folder.glob("cache-*"))) for folder in updates.glob("cli-*")], [2])

    def test_copies_stay_while_the_disk_of_a_program_may_only_be_away(self):
        path, own = self.moving()
        disk = path.parent
        disk.rename(self.home / "unplugged")
        self.month(40)
        self.assertEqual(len(list(own.glob("cache-*"))), 2)
        # Linux shows the empty folder below a disk that is not there.
        disk.mkdir()
        self.month(40)
        self.assertEqual(len(list(own.glob("cache-*"))), 2)
        disk.rmdir()
        (self.home / "unplugged").rename(disk)
        path.unlink()
        self.month(29)
        self.assertTrue(own.exists())
        self.month(3)
        self.assertFalse(own.exists())

    def test_copies_stay_where_spool_cannot_know_or_somebody_works(self):
        path, own = self.moving()
        path.unlink()
        note = own / "place.json"
        said = note.read_bytes()
        note.unlink()
        self.month(40)  # As after an older Spool, which wrote no such note.
        self.assertEqual(len(list(own.glob("cache-*"))), 2)
        # It is about another program that is gone.
        note.write_text(json.dumps(dict(json.loads(said), path=str(path.with_name("other")))))
        self.month(40)
        self.assertEqual(len(list(own.glob("cache-*"))), 2)
        note.write_bytes(said)
        with updater.exclusive(own / "lock"):
            self.month(40)
            self.assertEqual(len(list(own.glob("cache-*"))), 2)
        state = json.loads((own / "state.json").read_bytes())
        (own / "state.json").write_text(json.dumps(dict(state, pending={"slot": "a"})))
        self.month(40)  # An exchange that broke off can still have the program.
        self.assertEqual(len(list(own.glob("cache-*"))), 2)
        (own / "state.json").write_text(json.dumps(state))
        (own / "mine").touch()
        self.month(1)
        # What Spool did not make stays.
        self.assertEqual([p.name for p in own.iterdir()], ["mine"])

    @unittest.skipIf(os.name == "nt", "Windows symlinks require extra user privileges")
    def test_nothing_behind_a_link_goes(self):
        path, own = self.moving()
        path.unlink()
        self.month(1)
        elsewhere = self.home / "elsewhere"
        own.rename(elsewhere)
        own.symlink_to(elsewhere)
        updates = self.month(40)
        self.assertEqual(len(list(elsewhere.glob("cache-*"))), 2)
        (updates / "tmp0123abcd").symlink_to(elsewhere)
        os.utime(updates / "tmp0123abcd", (1, 1), follow_symlinks=False)
        self.month(1)
        self.assertTrue((updates / "tmp0123abcd").is_symlink())
        self.assertEqual(len(list(elsewhere.glob("cache-*"))), 2)

    def test_what_came_halfway_goes_after_a_day(self):
        tool = self.tool()
        self.keep()
        updates = self.home / ".local/share/spool/updates"
        own = updater.Installer(self.home, "cli", self.target, None, tool).base
        paths = {}
        for name, folder, age in (("tmpabc_1234", True, 90000), ("tmpabc_1235", True, 80000), ("tmpabc_1236", False, 90000),
                                  ("tmp-notes", True, 90000), ("tmpabc_12345", False, 90000)):
            for base in (updates, own):
                path = base / name
                if folder:
                    path.mkdir()
                    (path / "spool-v1.1.0-part").touch()
                else:
                    path.touch()
                os.utime(path, (self.now - age,) * 2)
                paths[path] = name in ("tmpabc_1235", "tmp-notes", "tmpabc_12345")
        self.keep()
        self.assertEqual({path: path.exists() for path in paths}, paths)

    def test_files_for_other_computers_go_after_a_day(self):
        folder = self.home / ".local/share/spool/updates/parcels"
        folder.mkdir(parents=True)
        for name, age in (("old", 90000), ("new", 80000)):
            (folder / name).touch()
            os.utime(folder / name, (self.now - age,) * 2)
        self.keep()
        self.assertEqual([path.name for path in folder.iterdir()], ["new"])

    def test_what_is_newest_is_only_proven_for_other_computers(self):
        tool = self.tool()
        self.assertNotIn("exact", self.row(self.keep(), tool))
        self.assertTrue(self.row(self.keep(peers=True), tool)["exact"])
        tool.write_bytes(tool.read_bytes()[:40] + b"mine" + tool.read_bytes()[44:])
        self.assertEqual(self.row(self.keep(peers=True), tool)["state"], "own")


class PeerTests(KeepTests):
    """One computer checks, another takes it. That one has no GitHub and no tool of it."""

    def setUp(self):
        super().setUp()
        self.checks = self.home
        self.home = self.home.with_name("there")
        self.home.mkdir()
        self.addCleanup(setattr, updater, "PARCEL", None)
        self.old, self.app = self.tool(), self.bundle()
        self.github.publish("v1.1.0", "- Faster")

    def look(self):
        updater.PARCEL = None
        return self.main("look")

    def pack(self, *needs):
        needs = [word for need in needs for word in ("--need", need)]
        packed = self.main("pack", "--target", self.target, *needs, home=self.checks)
        self.assertEqual(packed["status"], "packed", packed)
        files = [Path(path) for path in packed["paths"]]
        head = {"rows": packed["rows"], "notes": packed["notes"], "files": [[f.name, f.stat().st_size] for f in files]}
        return json.dumps(head).encode() + b"\n" + b"".join(f.read_bytes() for f in files)

    def send(self, parcel):
        with patch.object(self.github, "offline", True), patch.object(self, "gh", None):
            return self.main("receive", sent=parcel)

    everything = ("cli", "cli@1.0.0", "desktop", "desktop@1.0.0")

    def test_the_other_computer_takes_what_was_checked_here(self):
        look = self.look()
        self.assertEqual((look["status"], look["target"]), ("ready", self.target))
        self.assertEqual(sorted((p["kind"], p["version"], p["behind"], p["known"], p["staged"], p["busy"])
                                for p in look["places"]),
                         [(kind, "1.0.0", True, False, False, False) for kind in ("cli", "desktop")])
        report = self.send(self.pack(*self.everything))
        self.assertEqual({row["version"] for row in report["places"].values()}, {"1.1.0"}, report)
        self.assertEqual(report["notes"], ["Faster"])
        self.assertEqual(self.old.read_bytes(), self.github.files["spool-v1.1.0-" + self.target])
        self.assertEqual([(p["behind"], p["known"]) for p in self.look()["places"]], [(False, True)] * 2)
        # The files that were sent are gone, and so is the folder they came in.
        self.assertFalse([p for p in (self.home / ".local/share/spool/updates").iterdir() if p.name.startswith("tmp")])
        # There is a way back, also without a network.
        self.assertEqual(self.main("rollback", "--kind", "cli")["installed"], "1.0.0")

    def test_what_a_person_changed_there_stays_and_is_not_sent_again(self):
        self.old.write_bytes(self.old.read_bytes()[:40] + b"mine" + self.old.read_bytes()[44:])
        report = self.send(self.pack(*self.everything))
        self.assertEqual(self.row(report, self.old)["state"], "own")
        self.assertEqual(self.row(report, self.app)["version"], "1.1.0")
        self.assertEqual([p["state"] for p in self.look()["places"] if p["behind"]], [])

    def test_nothing_is_replaced_there_while_an_agent_works_or_against_its_owner(self):
        parcel = self.pack(*self.everything)
        self.lent = True
        self.assertEqual(self.look()["status"], "busy")
        self.assertEqual(self.send(parcel)["reason"], "agent_works")
        self.lent = False
        (self.home / ".local/share/spool/updates").mkdir(parents=True)
        (self.home / ".local/share/spool/updates/off").touch()
        self.assertEqual(self.look(), {"version": 1, "status": "off", "target": self.target, "places": []})
        self.assertEqual(self.send(parcel)["reason"], "off")
        self.assertEqual(updater.here("cli", self.old, self.target), "1.0.0")

    def test_an_agent_that_comes_while_the_files_do_is_not_disturbed(self):
        parcel, real = self.pack(*self.everything), updater.receive

        def comes(folder):
            real(folder)
            self.lent = True

        with patch.object(updater, "receive", side_effect=comes):
            report = self.send(parcel)
        self.assertEqual(self.row(report, self.app)["reason"], "at_work")
        self.assertEqual([(row["version"], row["state"]) for row in report["places"].values()], [("1.0.0", "ready")] * 2)

    def test_whoever_said_no_there_is_heard_before_any_spool_ran(self):
        parcel = self.pack(*self.everything)
        with patch.dict(os.environ, {"DISABLE_UPDATES": "1"}):
            self.assertEqual(self.look()["status"], "off")
        # That is for good, as anywhere.
        self.assertEqual(self.send(parcel)["reason"], "off")
        self.assertEqual((self.home / ".local/share/spool/updates/off").read_text(), "DISABLE_UPDATES=1 was set")

    def test_what_was_withdrawn_here_is_not_handed_on(self):
        self.github.rows["v1.1.0"]["prerelease"] = True
        packed = self.main("pack", "--target", self.target, "--need", "cli", home=self.checks)
        self.assertEqual((packed["status"], packed["reason"]), ("error", "tag_mismatch"))

    def test_what_is_in_use_there_is_exchanged_later_without_sending_it_again(self):
        with updater.exclusive(self.factory("there") / "software.lock"):
            report = self.send(self.pack(*self.everything))
            self.assertEqual(self.row(report, self.old)["state"], "ready")
            found = {p["kind"]: p for p in self.look()["places"]}["cli"]
            self.assertEqual((found["behind"], found["known"], found["staged"], found["busy"]), (True,) * 4)
        parcel = self.pack()
        self.assertTrue(parcel.endswith(b"\n") and parcel.count(b"\n") == 1)
        self.assertEqual(self.row(self.send(parcel), self.old)["version"], "1.1.0")

    def test_a_file_that_was_changed_or_cut_off_on_its_way_is_never_started(self):
        parcel = self.pack(*self.everything)
        at = parcel.index(b"spool 1.1.0")
        for bad in (parcel[:at] + b"spool 6" + parcel[at + 7:], parcel[:-20]):
            report = self.send(bad)
            self.assertIn("digest_mismatch" if len(bad) == len(parcel) else "download_incomplete", json.dumps(report))
            self.assertEqual(updater.here("cli", self.old, self.target), "1.0.0")
            updater.PARCEL = None

    def test_files_are_fetched_once_for_all_other_computers(self):
        self.pack(*self.everything)
        self.github.calls.clear()
        self.pack(*self.everything)
        self.assertFalse([call for call in self.github.calls if "download" in call])


class WindowsTests(KeepTests):
    """The setup program does the work there, and nobody may write to what runs."""

    target = updater.WIN

    def setUp(self):
        super().setUp()
        self.folder = self.home / "local/Spool"
        self.folder.mkdir(parents=True)
        self.shell = self.folder / "spool-desktop.exe"
        self.shell.write_bytes(b"app")
        self.engine = self.folder / "spool.exe"
        self.engine.write_bytes(self.github.files["spool-v1.0.0-x86_64-pc-windows-msvc.exe"])
        self.enter(patch.object(updater, "in_use", side_effect=lambda path: path in self.running))

    def setup(self, program):
        self.engine.write_bytes(self.github.files[program.name.replace("Spool", "spool").replace("-setup", "")])
        return 0, b""

    def test_the_setup_program_runs_once_the_app_has_ended(self):
        self.github.publish("v1.1.0")
        self.running = [self.shell]
        row = self.row(self.keep("due", self.engine), self.shell)
        self.assertEqual((row["state"], row["reason"]), ("ready", "in_use"))
        self.running = []
        self.assertEqual(self.row(self.keep("finish", self.engine), self.shell)["version"], "1.1.0")

    def test_a_setup_program_that_changes_nothing_is_a_failed_try(self):
        self.github.publish("v1.1.0")
        with patch.object(self, "setup", return_value=(0, b"")):
            row = self.row(self.keep("due", self.engine), self.shell)
        self.assertEqual((row["state"], row["reason"], row["tries"]), ("waiting", "setup_failed", 1))

    def test_a_command_line_that_runs_is_no_failed_try(self):
        tool = self.home / "local/Programs/Spool/spool.exe"
        tool.parent.mkdir(parents=True)
        self.engine.replace(tool)
        shutil.rmtree(self.folder)
        self.github.publish("v1.1.0")
        with self.closed(tool):
            row = self.row(self.keep("due"), tool)
        self.assertEqual((row["state"], row["reason"], row["tries"]), ("ready", "in_use", 0))
        self.now += 301
        self.assertEqual(self.row(self.keep("due"), tool)["version"], "1.1.0")

    def test_a_setup_program_that_may_not_start_does_not_end_the_app_for_ever(self):
        self.github.publish("v1.1.0")
        with patch.object(self, "setup", side_effect=PermissionError(5, "no")) as setup:
            for state in ("waiting", "failed", "failed"):
                self.assertEqual(self.row(self.keep("due", self.engine), self.shell)["state"], state)
                self.now += 7 * 3600
        self.assertEqual(setup.call_count, 2)

    def test_the_setup_program_only_starts_with_room_for_the_app(self):
        self.github.publish("v1.1.0")
        real = updater.room

        def full(folder, row):
            updater.require(folder != self.folder, "disk_full")
            real(folder, row)

        with patch.object(updater, "room", side_effect=full), patch.object(self, "setup") as setup:
            self.assertEqual(self.row(self.keep("due", self.engine), self.shell)["reason"], "disk_full")
        self.assertFalse(setup.called)

    def test_a_spool_for_intel_on_windows_for_arm_needs_a_person(self):
        self.target = self.github.target = updater.WIN_ARM
        self.github.publish("v1.1.0")
        row = self.row(self.keep("due", self.engine), self.shell)
        self.assertEqual((row["version"], row["state"], row["reason"]), ("1.0.0", "manual", "other_chip"))
        self.assertFalse([call for call in self.github.calls if "download" in call])

    def test_a_build_of_ones_own_stays(self):
        self.engine.write_bytes(self.engine.read_bytes()[:40] + b"mine" + self.engine.read_bytes()[44:])
        self.github.publish("v1.1.0")
        self.assertEqual(self.row(self.keep("due", self.engine), self.shell)["state"], "own")


class LinuxTests(KeepTests):
    """A package needs an administrator, so a person installs it."""

    target = updater.LINUX

    def test_a_package_is_checked_and_named(self):
        folder = self.home / "usr/bin"
        folder.mkdir(parents=True)
        (folder / "spool-desktop").write_bytes(b"app")
        engine = folder / "spool"
        engine.write_bytes(self.github.files["spool-v1.0.0-x86_64-unknown-linux-gnu"])
        self.github.publish("v1.1.0")
        real = updater.inspect_package
        with patch.object(updater, "inspect_package", side_effect=real) as checked:
            row = self.row(self.keep("due", engine), folder / "spool-desktop")
        self.assertEqual((row["state"], row["reason"]), ("manual", "package"))
        self.assertTrue(checked.called and row["package"].endswith("Spool-v1.1.0-x86_64-unknown-linux-gnu.deb"))
        self.assertTrue(Path(row["package"]).is_file())


for case in (PeerTests, WindowsTests, LinuxTests):
    # Everything else is the same for a Mac and is tried there.
    for inherited in [name for name in dir(KeepTests) if name.startswith("test_")]:
        if inherited not in vars(case):
            setattr(case, inherited, None)


class ProcessTests(unittest.TestCase):
    """These look at what really runs."""

    def run_beside(self, *args, **options):
        child = updater.subprocess.Popen(args, **options)
        self.addCleanup(child.wait)
        self.addCleanup(child.kill)

    @unittest.skipUnless(sys.platform == "darwin", "only a Mac app is looked for in this way")
    def test_the_real_list_names_the_file_a_program_runs_from(self):
        self.run_beside("/bin/sleep", "60")
        self.assertIn(Path("/bin/sleep"), updater.processes())

    @unittest.skipIf(os.name == "nt", "no agent comes to Windows from another computer")
    def test_a_worker_for_another_computer_is_found_by_its_name(self):
        self.run_beside(sys.executable, "-c", "import time; time.sleep(60)", "spool-home/worker.py")
        until = time.monotonic() + 10  # Linux tells its words a moment after it has begun.
        while not updater.worker_active() and time.monotonic() < until:
            time.sleep(0.01)
        self.assertTrue(updater.worker_active())


if __name__ == "__main__":
    unittest.main()
