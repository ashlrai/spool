"""Offline feeder tests. No worker, verifier, provider or real project access."""

import contextlib
import errno
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import watch


FAKE = r"""
import hashlib, json, os, sys
from pathlib import Path

root = Path(__file__).parent
def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

_, queue, action, mission, *args = sys.argv
assert queue == "queue" and action in ("inspect", "add")
assert "WATCH_SECRET" not in os.environ and sys.stdin.read() == ""
options = dict(zip(args[::2], args[1::2]))
pool = Path(options.pop("--pool"))
mission = Path(mission)
source = mission.parent / "src" / "a b"
with (root / "calls").open("a") as log:
    print(action, mission.name, file=log)
print("PRIVATE STDERR", file=sys.stderr)
# BEFORE
reply = dict(version=1, input_sha256=digest(source), pool_sha256=digest(pool),
             definition_sha256=digest(mission), other="PRIVATE")
if action == "add":
    key = options.pop("--id")
    for field in ("input", "pool", "definition"):
        if options.pop("--expect-" + field) != reply[field + "_sha256"]:
            sys.exit(17)
    path = root / key
    reply.update(id=key, accepted=True, duplicate=path.exists())
    path.touch()
assert not options
# AFTER
print(json.dumps(reply))
"""


class WatchTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="PRIVATE space ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.controller = self.root / "spool"
        self.mock_spool()
        self.guard = self.root / "guard.py"
        self.guard.write_text(
            "from pathlib import Path\nPath(__file__).with_suffix('.ran').touch()\n"
        )
        command = [sys.executable, "-I", str(self.guard)]
        self.pool = self.root / "pool.json"
        self.pool.write_text(
            json.dumps(
                dict(
                    version=1,
                    default="solo",
                    actions={"solo": {"writer": "local"}},
                    resources={
                        "local": dict(group="g", units=1, command=command, context_bytes=5000)
                    },
                    groups={"g": dict(billing="local", slots=1, limit=2)},
                )
            )
        )
        self.mission = self.root / "PRIVATE mission.json"
        self.mission.write_text(
            json.dumps(
                dict(
                    version=1,
                    family="test",
                    goal="PRIVATE",
                    root="src",
                    files=["a b"],
                    writable=["a b"],
                    verify=command,
                    verify_files=["guard.py"],
                    budget=1,
                    timeout_ms=1000,
                )
            )
        )
        self.source = self.root / "src" / "a b"
        self.source.parent.mkdir()
        self.source.write_text("PRIVATE text")
        self.calls = self.root / "calls"

    def mock_spool(self, before="", after=""):
        code = FAKE.replace("# BEFORE", before).replace("# AFTER", after)
        self.controller.write_text(f"#!{sys.executable}\n" + code)
        self.controller.chmod(0o700)

    def command(self, *more):
        return list(
            map(
                str,
                [
                    watch.__file__,
                    "--spool",
                    self.controller,
                    "--pool",
                    self.pool,
                    "--mission",
                    self.mission,
                    "--interval",
                    "0.01",
                    *more,
                ],
            )
        )

    def once(self, *more, code=0):
        result = subprocess.run(
            [sys.executable, "-I", "-B", "-S", *self.command("--once", *more)],
            capture_output=True,
            timeout=8,
            env={"WATCH_SECRET": "PRIVATE"},
        )
        self.assertEqual(result.returncode, code, (result.stdout, result.stderr))
        self.assertEqual(result.stderr, b"")
        self.assertNotIn(b"PRIVATE", result.stdout)
        self.assertFalse(self.guard.with_suffix(".ran").exists())
        return [json.loads(line) for line in result.stdout.splitlines()]

    def test_stable_id_across_restarts_and_reverts(self):
        (first,) = self.once()
        self.assertEqual(first["event"], "queued")
        self.assertRegex(first["id"], r"^watch-[a-f0-9]{64}$")
        self.assertEqual(self.once(), [dict(first, event="duplicate")])
        self.source.write_text("PRIVATE edit")
        self.assertNotEqual(self.once()[0]["id"], first["id"])
        self.source.write_text("PRIVATE text")
        self.assertEqual(self.once(), [dict(first, event="duplicate")])

    def test_idle_content_and_unlisted_files_are_ignored(self):
        def tick(count):
            if count == 2:
                self.source.touch()
                (self.source.parent / "unlisted").write_text("PRIVATE")
            if count == 4:
                self.source.write_text("changed")
            if count == 6:
                self.guard.write_text("changed trusted code")

        ticks = iter(range(1, 7))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            # Replace only the watcher's clock. subprocess.wait can sleep
            # while polling a child and must not consume a file edit.
            clock = SimpleNamespace(sleep=lambda _: tick(next(ticks)))
            with patch.object(watch, "time", clock):
                with self.assertRaises(ValueError):
                    watch.main()
        self.assertEqual(self.calls.read_text().count("inspect"), 2)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"] * 2
        )

    def test_source_race_does_not_block_other_missions(self):
        self.mock_spool(
            after="if action == 'inspect' and mission.name.startswith('PRIVATE'): source.write_text('edit')"
        )
        # A second mission with an independent source root.
        other = self.root / "other"
        other.mkdir()
        second = other / "other.json"
        second.write_bytes(self.mission.read_bytes())
        (other / "src").mkdir()
        (other / "src" / "a b").write_text("ok")
        (other / "guard.py").write_bytes(self.guard.read_bytes())
        events = self.once("--mission", second, code=1)
        self.assertEqual(
            [(e["mission"], e["event"]) for e in events], [(1, "unstable"), (2, "queued")]
        )
        self.assertNotIn("add PRIVATE", self.calls.read_text())

    def test_missing_source_is_not_reported_as_a_spool_exit(self):
        self.source.unlink()
        (unstable,) = self.once(code=1)
        self.assertEqual(
            unstable,
            dict(
                version=1,
                event="unstable",
                mission=1,
                code=1,
                reason="input_unstable",
                action="run watch again",
            ),
        )

    def test_unreadable_source_says_how_to_fix_it(self):
        mode = self.source.stat().st_mode & 0o777
        self.source.chmod(0o000)
        try:
            (failure,) = self.once(code=1)
        finally:
            self.source.chmod(mode)
        self.assertEqual(
            failure,
            dict(
                version=1,
                event="unstable",
                mission=1,
                code=1,
                reason="input_unreadable",
                action="make the listed files readable, then run watch again",
            ),
        )
        self.assertFalse(self.calls.exists())

    def test_directory_as_source_says_how_to_fix_it(self):
        self.source.unlink()
        self.source.mkdir()
        (failure,) = self.once(code=1)
        self.assertEqual(
            failure,
            dict(
                version=1,
                event="unstable",
                mission=1,
                code=1,
                reason="input_not_regular",
                action="make the listed paths regular files, then run watch again",
            ),
        )
        self.assertFalse(self.calls.exists())

    def test_oversized_sources_are_not_reported_as_unstable(self):
        self.source.write_bytes(b"a" * (watch.MAX + 1))
        (failure,) = self.once(code=1)
        self.assertEqual(
            failure,
            dict(
                version=1,
                event="unstable",
                mission=1,
                code=1,
                reason="input_too_large",
                action="shrink the listed files to at most 2 MiB in total, then restart watch",
            ),
        )
        self.assertFalse(self.calls.exists())

    def test_continuous_oversized_sources_do_not_ask_to_restart_watch(self):
        self.source.write_bytes(b"a" * (watch.MAX + 1))
        ticks = iter(range(1, 4))

        def shrink(_):
            if next(ticks) == 2:
                self.source.write_text("small")

        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=shrink)):
                with self.assertRaises(StopIteration):
                    watch.main()
        first, second = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual(
            first,
            dict(
                version=1,
                event="unstable",
                mission=1,
                code=1,
                reason="input_too_large",
                action="shrink the listed files to at most 2 MiB in total; watch retries on the next tick",
            ),
        )
        self.assertEqual(second["event"], "queued")

    def test_oversized_check_does_not_follow_symlinked_dir_or_hardlink(self):
        outside = self.root / "outside"
        outside.mkdir()
        large = outside / "a b"
        large.write_bytes(b"a" * (watch.MAX + 1))
        self.source.unlink()
        os.link(large, self.source)
        (failure,) = self.once(code=1)
        self.assertEqual(failure["reason"], "input_unstable")
        # Leave one link so the hardlink check cannot mask a symlinked folder.
        self.source.unlink()
        pkg = self.source.parent / "pkg"
        pkg.symlink_to(outside)
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["pkg/a b"])))
        (failure,) = self.once(code=1)
        self.assertEqual(failure["reason"], "input_unstable")

        # Simulate pkg becoming a symlink just after poll checks the folder.
        pins = watch.Pins()
        mission = watch.Mission(self.mission, pins, {})
        checks = [
            watch.directory(self.source.parent, False),
            watch.directory(outside),
            watch.directory(self.source.parent, False),
            watch.directory(pkg, False),
        ]
        with patch.object(mission, "sample", return_value=None), patch.object(
            watch, "directory", side_effect=checks
        ):
            result = mission.poll(SimpleNamespace(once=True), pins, 1, {})
        self.assertEqual(result, ("unstable", 1, "input_unstable"))
        self.assertFalse(self.calls.exists())

    def test_source_root_symlink_race_during_size_check_is_rejected(self):
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "a b").write_bytes(b"a" * (watch.MAX + 1))
        pins = watch.Pins()
        mission = watch.Mission(self.mission, pins, {})
        real_stamp = watch.stamp
        swapped = False

        def swap(path):
            nonlocal swapped
            if path == self.source and not swapped:
                swapped = True
                self.source.parent.rename(self.root / "moved")
                self.source.parent.symlink_to(outside)
            return real_stamp(path)

        with patch.object(mission, "sample", return_value=None), patch.object(
            watch, "stamp", swap
        ):
            result = mission.poll(SimpleNamespace(once=True), pins, 1, {})
        self.assertEqual(result, ("unstable", 1, "input_unstable"))
        self.assertFalse(self.calls.exists())

    def test_source_root_replacement_race_during_size_check_is_rejected(self):
        replacement = self.root / "replacement"
        replacement.mkdir()
        (replacement / "a b").write_bytes(b"a" * (watch.MAX + 1))
        pins = watch.Pins()
        mission = watch.Mission(self.mission, pins, {})
        real_stamp = watch.stamp
        swapped = False

        def swap(path):
            nonlocal swapped
            if path == self.source and not swapped:
                swapped = True
                self.source.parent.rename(self.root / "moved")
                replacement.rename(self.source.parent)
            return real_stamp(path)

        with patch.object(mission, "sample", return_value=None), patch.object(
            watch, "stamp", swap
        ):
            result = mission.poll(SimpleNamespace(once=True), pins, 1, {})
        self.assertEqual(result, ("unstable", 1, "input_unstable"))
        self.assertFalse(self.calls.exists())

    def test_nested_folder_replaced_during_sampling_is_not_sized(self):
        pkg = self.source.parent / "pkg"
        pkg.mkdir()
        target = pkg / "a b"
        target.write_text("ok")
        replacement = self.root / "replacement"
        replacement.mkdir()
        (replacement / "a b").write_bytes(b"a" * (watch.MAX + 1))
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["pkg/a b"])))
        pins = watch.Pins()
        mission = watch.Mission(self.mission, pins, {})
        real_stamp = watch.stamp
        swapped = False

        def swap(path):
            nonlocal swapped
            if path == target and not swapped:
                swapped = True
                pkg.rename(self.root / "moved")
                replacement.rename(pkg)
            return real_stamp(path)

        with patch.object(watch, "stamp", swap):
            result = mission.poll(SimpleNamespace(once=True), pins, 1, {})
        self.assertEqual(result, ("unstable", 1, "input_unstable"))
        self.assertFalse(self.calls.exists())

    def test_source_root_restored_after_size_measurement_is_rejected(self):
        replacement = self.root / "replacement"
        replacement.mkdir()
        (replacement / "a b").write_bytes(b"a" * (watch.MAX + 1))
        moved = self.root / "moved"
        pins = watch.Pins()
        mission = watch.Mission(self.mission, pins, {})
        real_stamp = watch.stamp
        swapped = False

        def swap(path):
            nonlocal swapped
            if path != self.source or swapped:
                return real_stamp(path)
            swapped = True
            self.source.parent.rename(moved)
            replacement.rename(self.source.parent)
            try:
                return real_stamp(path)
            finally:
                self.source.parent.rename(replacement)
                moved.rename(self.source.parent)

        with patch.object(mission, "sample", return_value=None), patch.object(
            watch, "stamp", swap
        ):
            result = mission.poll(SimpleNamespace(once=True), pins, 1, {})
        self.assertEqual(result, ("unstable", 1, "input_unstable"))
        self.assertFalse(self.calls.exists())

    def test_once_compares_content_between_samples(self):
        for edit, code, event in (
            (lambda _: os.utime(self.source, (1, 1)), 0, "queued"),
            (lambda _: self.source.write_text("PRIVATE edit"), 1, "unstable"),
        ):
            with self.subTest(event=event):
                output = io.StringIO()
                argv = self.command("--once")
                with patch.object(sys, "argv", argv), contextlib.redirect_stdout(output):
                    with patch.object(watch, "time", SimpleNamespace(sleep=edit)):
                        self.assertEqual(watch.main(), code)
                self.assertEqual(json.loads(output.getvalue())["event"], event)

    def test_edit_during_inspection_queues_on_next_stable_tick(self):
        self.mock_spool(
            after="if action == 'inspect' and source.read_text() != 'edit':\n"
            "    source.write_text('edit')"
        )
        ticks = iter(range(2))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock):
                with self.assertRaises(StopIteration):
                    watch.main()
        self.assertEqual(self.calls.read_text().count("inspect"), 2)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()],
            ["unstable", "queued"],
        )

    def test_touch_during_inspection_still_submits(self):
        self.mock_spool(after="if action == 'inspect': source.touch()")
        (first,) = self.once()
        self.assertEqual(first["event"], "queued")
        self.assertEqual(self.calls.read_text().count("add"), 1)

    def test_touch_during_inspection_settles_without_rehashing(self):
        self.mock_spool(after="if action == 'inspect': source.touch()")
        ticks = iter(range(1, 5))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(
                watch.hashlib, "sha256", wraps=watch.hashlib.sha256
            ) as digest:
                with self.assertRaises(StopIteration):
                    watch.main()
        # 5 startup fingerprints + 1 content hash + 1 post-touch fingerprint + 1 job id.
        self.assertEqual(digest.call_count, 8)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"]
        )

    def test_touch_during_inspection_retries_add_on_next_tick(self):
        self.mock_spool(after="if action == 'inspect': source.touch()")
        real = subprocess.run
        # Let inspect succeed (touching source), fail the first add, then let the retry succeed.
        blocked = iter([False, True, False])

        def run(*args, **kwargs):
            if next(blocked):
                raise BlockingIOError()
            return real(*args, **kwargs)

        ticks = iter(range(2))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(subprocess, "run", run):
                with self.assertRaises(StopIteration):
                    watch.main()
        self.assertEqual(self.calls.read_text().count("inspect"), 1)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()],
            ["add_failed", "queued"],
        )

    def test_drift_stops_submission(self):
        for path in (self.guard, self.pool, self.mission, self.controller):
            with self.subTest(path=path.name):
                self.mock_spool(
                    after=f"if action == 'inspect': (root / {path.name!r}).write_text('changed')"
                )
                original = path.read_bytes()
                self.assertEqual(self.once(code=2)[0]["event"], "refused")
                path.write_bytes(original)
        self.assertNotIn("add ", self.calls.read_text())

    def test_drift_refusal_names_the_component_and_next_step(self):
        self.mock_spool(
            after="if action == 'inspect': (root / 'pool.json').write_text('changed')"
        )
        (refusal,) = self.once(code=2)
        self.assertEqual(refusal["reason"], "trusted_input_changed")
        self.assertEqual(refusal["component"], "pool")
        self.assertEqual(
            refusal["action"], "review or revert the change, then restart watch"
        )

    def test_missing_startup_input_is_named(self):
        hidden = self.root / "hidden"
        for path, kind in (
            (self.controller, "spool"),
            (self.pool, "pool"),
            (self.mission, "mission"),
            (self.guard, "verify_file"),
            (self.source.parent, "source_root"),
        ):
            with self.subTest(kind=kind):
                path.rename(hidden)
                try:
                    (refusal,) = self.once(code=2)
                finally:
                    hidden.rename(path)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="missing",
                        component=kind,
                        action="restore it or correct its path, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_unreadable_startup_input_is_named(self):
        for path, kind in (
            (self.controller, "spool"),
            (self.pool, "pool"),
            (self.mission, "mission"),
            (self.guard, "verify_file"),
        ):
            with self.subTest(kind=kind):
                mode = path.stat().st_mode & 0o777
                path.chmod(0o000)
                try:
                    (refusal,) = self.once(code=2)
                finally:
                    path.chmod(mode)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="unreadable",
                        component=kind,
                        action="make it readable or correct its path, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_unreadable_pool_after_startup_is_named(self):
        mode = self.pool.stat().st_mode & 0o777
        self.mock_spool(
            after="if action == 'inspect': (root / 'pool.json').chmod(0o000)"
        )
        try:
            (refusal,) = self.once(code=2)
        finally:
            self.pool.chmod(mode)
        self.assertEqual(
            refusal,
            dict(
                version=1,
                event="refused",
                reason="unreadable",
                component="pool",
                action="make it readable or correct its path, then restart watch",
            ),
        )
        self.assertNotIn("add ", self.calls.read_text())

    def test_unresolvable_startup_input_is_named(self):
        loop = self.root / "loop"
        loop.symlink_to(loop)
        for bad in (loop, self.pool / "child"):
            for option, kind in (
                ("--spool", "spool"),
                ("--pool", "pool"),
                ("--mission", "mission"),
            ):
                with self.subTest(bad=bad, kind=kind):
                    (refusal,) = self.once(option, bad, code=2)
                    self.assertEqual(
                        refusal,
                        dict(
                            version=1,
                            event="refused",
                            reason="missing",
                            component=kind,
                            action="restore it or correct its path, then restart watch",
                        ),
                    )
        self.assertFalse(self.calls.exists())

    def test_nul_in_startup_input_is_named(self):
        for option, kind in (
            ("--spool", "spool"),
            ("--pool", "pool"),
            ("--mission", "mission"),
        ):
            with self.subTest(kind=kind):
                with patch.object(sys, "argv", self.command("--once", option, "bad\x00")):
                    with self.assertRaises(watch.Refused) as raised:
                        watch.main()
                self.assertEqual(
                    raised.exception.fields,
                    dict(
                        reason="missing",
                        component=kind,
                        action="restore it or correct its path, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_non_executable_spool_is_named(self):
        self.controller.chmod(0o600)
        (refusal,) = self.once(code=2)
        self.assertEqual(
            refusal,
            dict(
                version=1,
                event="refused",
                reason="not_executable",
                component="spool",
                action="make it executable or point --spool at a spool executable, then restart watch",
            ),
        )
        self.assertFalse(self.calls.exists())

    def test_non_executable_spool_after_startup_is_named(self):
        self.mock_spool(
            after="if action == 'inspect': (root / 'spool').chmod(0o600)"
        )
        (refusal,) = self.once(code=2)
        self.assertEqual(
            refusal,
            dict(
                version=1,
                event="refused",
                reason="not_executable",
                component="spool",
                action="make it executable or point --spool at a spool executable, then restart watch",
            ),
        )
        self.assertNotIn("add ", self.calls.read_text())

    def test_spool_execute_permission_error_is_named(self):
        def run(*args, **kwargs):
            raise PermissionError(errno.EACCES, "PRIVATE")

        with patch.object(sys, "argv", self.command("--once")):
            with patch.object(subprocess, "run", run):
                with self.assertRaises(watch.Refused) as raised:
                    watch.main()
        self.assertEqual(
            raised.exception.fields,
            dict(
                reason="not_executable",
                component="spool",
                action="make it executable or point --spool at a spool executable, then restart watch",
            ),
        )
        self.assertFalse(self.calls.exists())

    @unittest.skipUnless(os.name == "posix", "POSIX execute permission")
    def test_spool_execute_permission_is_refused_until_restored(self):
        pins = watch.Pins()
        pins.pin(self.controller, "spool")
        mode = self.controller.stat().st_mode & 0o777
        self.controller.chmod(0o600)
        try:
            for _ in range(2):
                with self.assertRaises(watch.Refused) as raised:
                    pins.check()
                self.assertEqual(raised.exception.fields["reason"], "not_executable")
        finally:
            self.controller.chmod(mode)

    def test_missing_check_key_leaves_earlier_pins_unchanged(self):
        pins = watch.Pins()
        pins.pin(self.pool, "pool")
        before = pins.files[self.pool]
        info = self.pool.stat()
        os.utime(self.pool, (info.st_atime + 2, info.st_mtime + 2))
        with self.assertRaises(KeyError):
            pins.check([self.pool, self.root / "missing"])
        self.assertEqual(pins.files[self.pool], before)

    def test_unrunnable_spool_is_named(self):
        for content in ("not an executable\n", "#!/nonexistent/spool-interpreter\n"):
            with self.subTest(content=content):
                self.controller.write_text(content)
                self.controller.chmod(0o700)
                (refusal,) = self.once(code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="not_executable",
                        component="spool",
                        action="make it executable or point --spool at a spool executable, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_invalid_options_are_explained(self):
        for more in (("--interval", "0"), ("--interval", "PRIVATE"), ("--PRIVATE",)):
            with self.subTest(more=more):
                (refusal,) = self.once(*more, code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="invalid_options",
                        action="run watch --help, correct the options, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_duplicate_mission_option_is_explained(self):
        alias = self.root / "alias.json"
        alias.symlink_to(self.mission)
        for duplicate in (self.mission, alias):
            with self.subTest(duplicate=duplicate.name):
                (refusal,) = self.once("--mission", duplicate, code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="invalid_options",
                        action="run watch --help, correct the options, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_oversized_mission_names_the_size_limit(self):
        raw = self.mission.read_bytes().ljust(watch.MAX)
        self.mission.write_bytes(raw + b" ")
        (refusal,) = self.once(code=2)
        self.assertEqual(
            refusal,
            dict(
                version=1,
                event="refused",
                reason="invalid",
                component="mission",
                action="shrink the mission file to at most 2 MiB, then restart watch",
            ),
        )
        self.assertFalse(self.calls.exists())
        self.mission.write_bytes(raw)
        self.assertEqual(self.once()[0]["event"], "queued")

    def test_oversized_mission_is_refused_without_being_opened(self):
        self.mission.write_bytes(b" " * (watch.MAX + 1))
        target = self.mission.resolve()
        real_open = os.open
        opened = []

        def count(path, flags, *args, **kwargs):
            if Path(path) == target:
                opened.append(path)
            return real_open(path, flags, *args, **kwargs)

        with patch.object(sys, "argv", self.command("--once")), patch.object(
            watch.os, "open", count
        ):
            with self.assertRaises(watch.Refused) as raised:
                watch.main()
        self.assertEqual(raised.exception.fields["reason"], "invalid")
        self.assertEqual(opened, [])

    def test_undecodable_mission_is_named(self):
        spec = json.loads(self.mission.read_text())
        bad_budget = json.dumps(dict(spec, budget=float("nan")))
        for text in ('{"version": 1,', "[]", '{"version": 2}', '{"PRIVATE": 1}', bad_budget):
            with self.subTest(text=text):
                self.mission.write_text(text)
                (refusal,) = self.once(code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="invalid",
                        component="mission",
                        action="correct its JSON or version, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_git_contained_input_names_the_relevant_action(self):
        # No filesystem lookup: a synthetic resolved path exercises the existing refusal.
        parent = self.root
        found = parent / ".git" / "src"
        with patch.object(Path, "resolve", return_value=found), patch.object(watch, "locate", return_value=found):
            with self.assertRaises(watch.Refused) as refused:
                watch.contained(parent, "src", "source_root", {})
        self.assertEqual(refused.exception.fields, {
            "reason": "invalid", "component": "mission",
            "action": "use a mission and its inputs outside .git, then restart watch",
        })
        self.assertFalse(self.calls.exists())

    def test_incomplete_mission_is_named(self):
        for spec in (
            {},
            dict(root="src"),
            dict(root=1, files=["a b"]),
            dict(root="src", files=[]),
            dict(root="src", files=[1]),
            dict(root="src", files=["a b"], verify_files="guard.py"),
        ):
            with self.subTest(spec=spec):
                self.mission.write_text(json.dumps(dict(spec, version=1)))
                (refusal,) = self.once(code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="invalid",
                        component="mission",
                        action="correct its JSON or version, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_file_as_source_root_is_not_reported_as_drift(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, root="guard.py")))
        (refusal,) = self.once(code=2)
        self.assertEqual(refusal["reason"], "missing")
        self.assertEqual(refusal["component"], "source_root")
        self.assertFalse(self.calls.exists())

    def test_directory_as_startup_file_is_named(self):
        folder = self.root / "folder"
        folder.mkdir()
        for more, kind in (
            (("--spool", folder), "spool"),
            (("--pool", folder), "pool"),
            (("--mission", folder), "mission"),
        ):
            with self.subTest(kind=kind):
                (refusal,) = self.once(*more, code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="missing",
                        component=kind,
                        action="restore it or correct its path, then restart watch",
                    ),
                )
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, verify_files=["folder"])))
        (refusal,) = self.once(code=2)
        self.assertEqual(
            refusal,
            dict(
                version=1,
                event="refused",
                reason="missing",
                component="verify_file",
                action="restore it or correct its path, then restart watch",
            ),
        )
        self.assertFalse(self.calls.exists())

    def test_expect_input_race_and_private_errors(self):
        self.mock_spool(before="if action == 'add': source.write_text('after inspection')")
        self.assertEqual(self.once(code=17)[0]["event"], "add_failed")
        self.mock_spool(after="reply['input_sha256'] = 'PRIVATE'")
        self.assertEqual(self.once(code=2)[0]["event"], "refused")
        self.mock_spool(after="if action == 'add': reply['duplicate'] = 1")
        self.assertEqual(self.once(code=2)[0]["event"], "refused")

    def test_reply_spool_rejected_is_not_resent(self):
        # The first inspect hashes a half-written file; the next sees it whole.
        self.mock_spool(
            after="if action == 'inspect' and not (root / 'partial').exists():\n"
            "    (root / 'partial').touch()\n"
            "    reply['input_sha256'] = '0' * 64"
        )
        ticks = iter(range(1, 5))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock):
                with self.assertRaises(StopIteration):
                    watch.main()
        self.assertEqual(self.calls.read_text().count("inspect"), 2)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()],
            ["add_failed", "queued"],
        )

    def test_invalid_spool_reply_is_explained(self):
        for after in (
            "reply['input_sha256'] = 'PRIVATE'",
            "if action == 'add': reply['duplicate'] = 1",
            "reply['other'] = float('inf')",
            "if action == 'add': reply['other'] = float('-inf')",
        ):
            with self.subTest(after=after):
                self.mock_spool(after=after)
                (refusal,) = self.once(code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="invalid_reply",
                        component="spool",
                        action="point --spool at a compatible spool executable, then restart watch",
                    ),
                )

    def test_definition_drift_is_fatal_even_with_a_stable_manifest(self):
        self.mock_spool(
            after="if source.read_text() == 'changed': reply['definition_sha256'] = '0' * 64"
        )
        ticks = iter(range(1, 4))

        def edit(_):
            if next(ticks) == 2:
                self.source.write_text("changed")

        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(io.StringIO()):
            with patch.object(watch, "time", SimpleNamespace(sleep=edit)), self.assertRaises(ValueError):
                watch.main()
        self.assertEqual(self.calls.read_text().count("inspect"), 2)
        self.assertEqual(self.calls.read_text().count("add"), 1)

    def test_reported_drift_names_the_component_and_next_step(self):
        for field, component in (("pool_sha256", "pool"), ("definition_sha256", "mission")):
            with self.subTest(component=component):
                self.source.write_text("PRIVATE text")
                self.mock_spool(
                    after=f"if source.read_text() == 'changed': reply[{field!r}] = '0' * 64"
                )
                ticks = iter(range(1, 4))

                def edit(_):
                    if next(ticks) == 2:
                        self.source.write_text("changed")

                with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(
                    io.StringIO()
                ):
                    with patch.object(watch, "time", SimpleNamespace(sleep=edit)):
                        with self.assertRaises(watch.Refused) as raised:
                            watch.main()
                self.assertEqual(
                    raised.exception.fields,
                    dict(
                        reason="trusted_input_changed",
                        component=component,
                        action="review or revert the change, then restart watch",
                    ),
                )

    def test_reverted_source_is_not_submitted_again(self):
        edits = {2: "changed", 4: "PRIVATE text"}
        ticks = iter(range(1, 6))

        def edit(_):
            count = next(ticks)
            if count in edits:
                self.source.write_text(edits[count])

        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=edit)):
                with self.assertRaises(StopIteration):
                    watch.main()
        self.assertEqual(self.calls.read_text().count("inspect"), 2)
        self.assertEqual(self.calls.read_text().count("add"), 2)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"] * 2
        )

    def test_process_limit_is_retried(self):
        real = subprocess.run
        # Fail the first inspect, then the first add.
        blocked = iter([True, False, True, False, False])

        def run(*args, **kwargs):
            if next(blocked):
                raise BlockingIOError()
            return real(*args, **kwargs)

        ticks = iter(range(3))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(subprocess, "run", run):
                with self.assertRaises(StopIteration):
                    watch.main()
        self.assertEqual(self.calls.read_text().count("inspect"), 1)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()],
            ["inspect_failed", "add_failed", "queued"],
        )

    def test_process_limit_failure_is_explained(self):
        real = subprocess.run
        blocked = iter([True, False, False])

        def run(*args, **kwargs):
            if next(blocked):
                raise BlockingIOError()
            return real(*args, **kwargs)

        ticks = iter(range(2))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(subprocess, "run", run):
                with self.assertRaises(StopIteration):
                    watch.main()
        first, second = [json.loads(x) for x in output.getvalue().splitlines()]
        self.assertEqual(
            first,
            dict(
                version=1,
                event="inspect_failed",
                mission=1,
                code=watch.EX_TEMPFAIL,
                reason="resource_limit",
                action="watch retries on the next tick",
            ),
        )
        self.assertEqual(second["event"], "queued")

    def test_once_failure_does_not_promise_automatic_retry(self):
        self.mock_spool(before="if action == 'add': source.write_text('after inspection')")
        (failure,) = self.once(code=17)
        self.assertEqual(
            failure,
            dict(
                version=1,
                event="add_failed",
                mission=1,
                code=17,
                reason="spool_exit",
                action="run watch again",
            ),
        )

    def test_spool_exit_codes_124_and_tempfail_are_reported_as_spool_exit(self):
        for code in (124, watch.EX_TEMPFAIL):
            with self.subTest(code=code):
                self.mock_spool(before=f"if action == 'inspect': sys.exit({code})")
                (failure,) = self.once(code=code)
                self.assertEqual(
                    failure,
                    dict(
                        version=1,
                        event="inspect_failed",
                        mission=1,
                        code=code,
                        reason="spool_exit",
                        action="run watch again",
                    ),
                )

    def test_process_limit_is_retried_without_ex_tempfail(self):
        real = subprocess.run
        real_os = watch.os

        class MissingTempfail:
            def __getattr__(self, name):
                if name == "EX_TEMPFAIL":
                    raise AttributeError(name)
                return getattr(real_os, name)

        blocked = iter([True, False, False])

        def run(*args, **kwargs):
            if next(blocked):
                raise BlockingIOError()
            return real(*args, **kwargs)

        ticks = iter(range(2))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(subprocess, "run", run):
                with patch.object(watch, "os", MissingTempfail()):
                    with self.assertRaises(StopIteration):
                        watch.main()
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()],
            ["inspect_failed", "queued"],
        )

    def test_memory_and_descriptor_limits_are_retried(self):
        real = subprocess.run
        for number, stop, expected in (
            (errno.ENOMEM, StopIteration, ["inspect_failed", "queued"]),
            (errno.EMFILE, StopIteration, ["inspect_failed", "duplicate"]),
            (errno.ENFILE, StopIteration, ["inspect_failed", "duplicate"]),
            (errno.EACCES, watch.Refused, []),
        ):
            with self.subTest(number=number):
                # Fail only the first inspect.
                blocked = iter([True, False, False])

                def run(*args, **kwargs):
                    if next(blocked):
                        raise OSError(number, "PRIVATE")
                    return real(*args, **kwargs)

                ticks = iter(range(2))
                clock = SimpleNamespace(sleep=lambda _: next(ticks))
                output = io.StringIO()
                with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
                    with patch.object(watch, "time", clock), patch.object(subprocess, "run", run):
                        with self.assertRaises(stop):
                            watch.main()
                self.assertEqual(
                    [json.loads(x)["event"] for x in output.getvalue().splitlines()], expected
                )

    def test_queue_environment_is_built_once(self):
        second = self.root / "second.json"
        second.write_bytes(self.mission.read_bytes())
        argv = self.command("--once", "--mission", second)
        output = io.StringIO()
        with patch.object(sys, "argv", argv), contextlib.redirect_stdout(output):
            with patch.object(watch, "shell", wraps=watch.shell) as build:
                self.assertEqual(watch.main(), 0)
        self.assertEqual(build.call_count, 1)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"] * 2
        )

    def test_the_queue_gets_the_programs_and_the_home_of_the_person_and_no_secret(self):
        # A mission for a public project asks GitHub whether that is true, as this person.
        real = subprocess.run
        said = []

        def run(*args, **kwargs):
            said.append(kwargs["env"])
            return real(*args, **kwargs)

        path = os.pathsep.join(("relative", str(self.root), ""))
        kept = {"HOME": str(self.root), "https_proxy": "http://proxy.invalid", "XDG_CONFIG_HOME": "/settings"}
        given = {"PATH": path, "WATCH_SECRET": "PRIVATE", **kept}
        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(output):
            with patch.dict(watch.os.environ, given, clear=True), patch.object(
                subprocess, "run", run
            ):
                self.assertEqual(watch.main(), 0)
        self.assertTrue(said)
        for env in said:
            self.assertEqual(env, {"PATH": str(self.root), **kept})

    def test_closed_output_exits_cleanly_and_keeps_the_job(self):
        reader, writer = os.pipe()
        os.close(reader)
        try:
            result = subprocess.run(
                [sys.executable, "-I", "-B", "-S", *self.command("--once")],
                stdout=writer,
                stderr=subprocess.PIPE,
                timeout=8,
                env={"WATCH_SECRET": "PRIVATE"},
            )
        finally:
            os.close(writer)
        self.assertEqual((result.returncode, result.stderr), (141, b""))
        self.assertEqual([e["event"] for e in self.once()], ["duplicate"])

    def test_closed_output_on_refusal_exits_cleanly(self):
        reader, writer = os.pipe()
        os.close(reader)
        try:
            result = subprocess.run(
                [sys.executable, "-I", "-B", "-S", *self.command("--interval", "0")],
                stdout=writer,
                stderr=subprocess.PIPE,
                timeout=8,
                env={"WATCH_SECRET": "PRIVATE"},
            )
        finally:
            os.close(writer)
        self.assertEqual((result.returncode, result.stderr), (141, b""))

    def test_missing_source_does_not_force_rereads_of_earlier_files(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["a b", "later"])))
        pins = watch.Pins()
        with patch.object(watch, "fingerprint", wraps=watch.fingerprint) as read:
            mission = watch.Mission(self.mission, pins, {})
            self.assertIsNone(mission.previous)
            for _ in range(5):
                self.assertIsNone(mission.sample({}))
            (self.source.parent / "later").write_text("ok")
            self.assertEqual(len(mission.sample({})), 2)
        self.assertEqual([c.args[0] for c in read.call_args_list].count(self.source), 1)

    def test_missions_sharing_a_source_read_it_once(self):
        second = self.root / "second.json"
        second.write_bytes(self.mission.read_bytes())
        argv = self.command("--once", "--mission", second)
        output = io.StringIO()
        with patch.object(sys, "argv", argv), contextlib.redirect_stdout(output):
            with patch.object(watch, "fingerprint", side_effect=watch.fingerprint) as read:
                self.assertEqual(watch.main(), 0)
        self.assertEqual([c.args[0] for c in read.call_args_list].count(self.source), 1)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"] * 2
        )

    def test_missing_shared_source_does_not_resize_every_file(self):
        names = ["a b", *(f"f{i}" for i in range(19))]
        for name in names[1:]:
            (self.source.parent / name).write_text("ok")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=[*names, "gone"])))
        extra = []
        for i in range(14):
            mission = self.root / f"mission-{i}.json"
            mission.write_bytes(self.mission.read_bytes())
            extra.extend(["--mission", mission])
        ticks = iter(range(2))

        def tick(_):
            next(ticks)
            stat.reset_mock()

        output = io.StringIO()
        with patch.object(sys, "argv", self.command(*extra)), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=tick)), patch.object(
                watch, "stamp", wraps=watch.stamp
            ) as stat:
                with self.assertRaises(StopIteration):
                    watch.main()
        # One tick: 20 present files once, then the missing file once per mission.
        read = [c for c in stat.call_args_list if c.args[0].parent == self.source.parent]
        self.assertEqual(len(read), 35)
        self.assertEqual(
            [json.loads(x)["reason"] for x in output.getvalue().splitlines()],
            ["input_unstable"] * 15,
        )

    def test_missions_sharing_a_source_stat_it_once_per_tick(self):
        extra = []
        for i in range(14):
            mission = self.root / f"mission-{i}.json"
            mission.write_bytes(self.mission.read_bytes())
            extra.extend(["--mission", mission])
        ticks = iter(range(1, 102))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command(*extra)), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(
                watch, "stamp", wraps=watch.stamp
            ) as stat:
                with self.assertRaises(StopIteration):
                    watch.main()
        # 3 startup stamps + 30 on submit tick + 1 per idle tick across 100 idle ticks.
        self.assertEqual([c.args[0] for c in stat.call_args_list].count(self.source), 133)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"] * 15
        )

    def test_idle_ticks_do_not_rehash_settled_sources(self):
        ticks = iter(range(1, 6))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(
                watch.hashlib, "sha256", wraps=watch.hashlib.sha256
            ) as digest, patch.object(watch, "same_content", wraps=watch.same_content) as compare:
                with self.assertRaises(StopIteration):
                    watch.main()
        # Only the first tick compares content before and after inspection.
        self.assertEqual(compare.call_count, 2)
        # 5 startup fingerprints + 1 content hash + 1 job id; idle ticks add none.
        self.assertEqual(digest.call_count, 7)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"]
        )

    def test_submission_does_not_repeat_pin_checks_between_queue_calls(self):
        real_check = watch.Pins.check
        checks = 0

        def count(pins, *args):
            nonlocal checks
            checks += 1
            return real_check(pins, *args)

        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(output):
            with patch.object(watch.Pins, "check", count):
                self.assertEqual(watch.main(), 0)
        # 1 tick check + 1 after inspect + 1 after add.
        self.assertEqual(checks, 3)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"]
        )

    def test_submission_checks_only_the_missions_own_pins(self):
        extra = []
        for i in range(49):
            mission = self.root / f"mission-{i}.json"
            mission.write_bytes(self.mission.read_bytes())
            extra.extend(["--mission", mission])
        hashes = dict(zip(watch.FIELDS, ("0" * 64, "1" * 64, "2" * 64)))

        def run(argv, **kwargs):
            reply = dict(version=1, **hashes)
            if argv[2] == "add":
                reply.update(
                    id=argv[argv.index("--id") + 1], accepted=True, duplicate=False
                )
            return subprocess.CompletedProcess(
                argv, 0, stdout=json.dumps(reply).encode()
            )

        real_unchanged = watch.unchanged
        checked = 0

        def count(path, before):
            nonlocal checked
            checked += 1
            return real_unchanged(path, before)

        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once", *extra)), contextlib.redirect_stdout(
            output
        ):
            with patch.object(subprocess, "run", run), patch.object(
                watch, "unchanged", count
            ):
                self.assertEqual(watch.main(), 0)
        self.assertEqual(checked, 453)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()],
            ["queued"] * 50,
        )

    def test_idle_ticks_do_not_resolve_pinned_paths(self):
        real_resolve = Path.resolve
        resolves = 0

        def count(path, strict=False):
            nonlocal resolves
            resolves += 1
            return real_resolve(path, strict=strict)

        ticks = iter(range(1, 101))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(Path, "resolve", count):
                with self.assertRaises(StopIteration):
                    watch.main()
        # 8 startup resolves. Every tick used to add 5: spool, pool, mission, guard and root.
        self.assertEqual(resolves, 8)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"]
        )

    def test_missions_sharing_verify_files_resolve_them_once(self):
        checks = []
        for i in range(10):
            name = f"v{i}.py"
            (self.root / name).write_text("ok")
            checks.append(name)
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, verify_files=checks)))
        extra = []
        for i in range(49):
            mission = self.root / f"mission-{i}.json"
            mission.write_bytes(self.mission.read_bytes())
            extra.extend(["--mission", mission])
        hashes = dict(zip(watch.FIELDS, ("0" * 64, "1" * 64, "2" * 64)))

        def run(argv, **kwargs):
            reply = dict(version=1, **hashes)
            if argv[2] == "add":
                reply.update(
                    id=argv[argv.index("--id") + 1], accepted=True, duplicate=False
                )
            return subprocess.CompletedProcess(
                argv, 0, stdout=json.dumps(reply).encode()
            )

        real_resolve = Path.resolve
        resolves = 0

        def count(path, strict=False):
            nonlocal resolves
            resolves += 1
            return real_resolve(path, strict=strict)

        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once", *extra)), contextlib.redirect_stdout(
            output
        ):
            with patch.object(subprocess, "run", run), patch.object(Path, "resolve", count):
                self.assertEqual(watch.main(), 0)
        self.assertEqual(resolves, 84)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()],
            ["queued"] * 50,
        )

    def test_shared_verify_files_are_not_resolved_for_every_mission(self):
        checks = []
        for i in range(32):
            name = f"v{i}.py"
            (self.root / name).write_text("ok")
            checks.append(name)
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, verify_files=checks)))
        second = self.root / "second.json"
        second.write_bytes(self.mission.read_bytes())
        pins = watch.Pins()
        seen = {}
        watch.Mission(self.mission, pins, seen)
        real_resolve = Path.resolve
        resolves = 0

        def count(path, strict=False):
            nonlocal resolves
            resolves += 1
            return real_resolve(path, strict=strict)

        with patch.object(Path, "resolve", count):
            watch.Mission(second, pins, seen)
        self.assertEqual(resolves, 1)

    def test_moved_cached_verify_file_is_resolved_again(self):
        nested = self.root / "nested"
        (nested / "src").mkdir(parents=True)
        (nested / "src" / "a b").write_text("ok")
        guard = nested / "guard.py"
        guard.write_text("ok")
        mission = nested / "mission.json"
        mission.write_bytes(self.mission.read_bytes())
        second = nested / "second.json"
        second.write_bytes(self.mission.read_bytes())
        outside = self.root / "outside"
        outside.mkdir()
        pins = watch.Pins()
        seen = {}
        watch.Mission(mission, pins, seen)
        moved = outside / "guard.py"
        guard.rename(moved)
        guard.symlink_to(moved)
        with self.assertRaises(ValueError):
            watch.Mission(second, pins, seen)

    def test_verify_file_containment_is_checked_for_every_mission(self):
        nested = self.root / "nested"
        (nested / "src").mkdir(parents=True)
        (nested / "src" / "a b").write_text("ok")
        guard = nested / "guard.py"
        guard.write_text("ok")
        mission = nested / "mission.json"
        mission.write_bytes(self.mission.read_bytes())
        second = nested / "second.json"
        second.write_bytes(self.mission.read_bytes())
        outside = self.root / "outside.py"
        outside.write_text("PRIVATE")
        real_sample = watch.Mission.sample
        swapped = False

        def swap(mission, seen):
            nonlocal swapped
            result = real_sample(mission, seen)
            if not swapped:
                swapped = True
                guard.unlink()
                guard.symlink_to(outside)
            return result

        pins = watch.Pins()
        with patch.object(watch.Mission, "sample", swap):
            watch.Mission(mission, pins, {})
            with self.assertRaises(ValueError):
                watch.Mission(second, pins, {})

    def test_verify_file_retargeted_after_containment_is_rejected(self):
        nested = self.root / "nested"
        (nested / "src").mkdir(parents=True)
        (nested / "src" / "a b").write_text("ok")
        guard = nested / "guard.py"
        guard.write_text("ok")
        mission = nested / "mission.json"
        spec = json.loads(self.mission.read_text())
        mission.write_text(json.dumps(dict(spec, verify_files=["guard_link.py"])))
        link = nested / "guard_link.py"
        link.symlink_to(guard)
        outside = self.root / "outside.py"
        outside.write_text("PRIVATE")
        real_contained = watch.contained
        swapped = False

        def swap(parent, name, kind, cache):
            nonlocal swapped
            result = real_contained(parent, name, kind, cache)
            if kind == "verify_file" and not swapped:
                swapped = True
                link.unlink()
                link.symlink_to(outside)
            return result

        pins = watch.Pins()
        with patch.object(watch, "contained", swap):
            with self.assertRaises(watch.Refused) as raised:
                watch.Mission(mission, pins, {})
        self.assertEqual(
            raised.exception.fields,
            dict(
                reason="trusted_input_changed",
                component="verify_file",
                action="review or revert the change, then restart watch",
            ),
        )

    @unittest.skipUnless(os.name == "posix", "POSIX metadata timestamps")
    def test_idle_ticks_do_not_recheck_spool_executable(self):
        real_os = watch.os
        accesses = 0

        class CountingAccess:
            def __getattr__(self, name):
                return getattr(real_os, name)

            def access(self, path, mode, *args, **kwargs):
                nonlocal accesses
                accesses += 1
                return real_os.access(path, mode, *args, **kwargs)

        ticks = iter(range(1, 102))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(
                watch, "os", CountingAccess()
            ):
                with self.assertRaises(StopIteration):
                    watch.main()
        self.assertEqual(accesses, 1)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"]
        )

    def test_touched_pin_is_not_statted_twice_before_rehashing(self):
        ticks = iter(range(1, 11))

        def touch(_):
            count = next(ticks)
            if count > 1:
                os.utime(self.pool, (count, count))

        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=touch)), patch.object(
                watch, "stamp", wraps=watch.stamp
            ) as stat:
                with self.assertRaises(StopIteration):
                    watch.main()
        # 2 startup stamps + 3 on submit tick + 3 per touched tick across 9 touched ticks.
        self.assertEqual([c.args[0] for c in stat.call_args_list].count(self.pool), 32)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"]
        )

    def test_source_parent_chain_stops_at_the_source_root(self):
        real_lstat = Path.lstat
        outside = []

        def count(path):
            if path == self.root:
                outside.append(path)
            return real_lstat(path)

        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(
            io.StringIO()
        ):
            with patch.object(Path, "lstat", count):
                self.assertEqual(watch.main(), 0)
        self.assertEqual(outside, [])

    def test_source_parent_chain_stops_at_seen_directories(self):
        nested = self.source.parent
        parts = [f"d{i}" for i in range(15)]
        for part in parts:
            nested = nested / part
        nested.mkdir(parents=True)
        prefix = "/".join(parts)
        names = []
        for i in range(100):
            (nested / f"f{i}").write_text("ok")
            names.append(f"{prefix}/f{i}")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=names)))
        real_parents = Path.parents
        steps = 0

        def count_parents(path):
            nonlocal steps
            for parent in real_parents.fget(path):
                if path.parent == nested:
                    steps += 1
                yield parent

        pins = watch.Pins()
        with patch.object(Path, "parents", property(count_parents)):
            watch.Mission(self.mission, pins, {})
        # First file walks 15 dirs + root (16); each of the other 99 stops at d14 (99).
        self.assertEqual(steps, 115)

    def test_source_root_replaced_with_symlink_is_refused(self):
        outside = self.root / "outside"
        outside.mkdir()
        moved = self.root / "moved"
        for target in (outside, moved):
            with self.subTest(target=target.name):
                ticks = iter(range(1))

                def edit(_):
                    next(ticks)
                    self.source.parent.rename(moved)
                    self.source.parent.symlink_to(target)

                try:
                    with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(
                        io.StringIO()
                    ):
                        with patch.object(watch, "time", SimpleNamespace(sleep=edit)):
                            with self.assertRaises(watch.Refused) as raised:
                                watch.main()
                finally:
                    if self.source.parent.is_symlink():
                        self.source.parent.unlink()
                    if moved.exists():
                        moved.rename(self.source.parent)
                self.assertEqual(raised.exception.fields["component"], "source_root")
                self.assertFalse(self.calls.exists())

    def test_second_mission_cannot_repin_a_replaced_source_root(self):
        second = self.root / "second.json"
        second.write_bytes(self.mission.read_bytes())
        pins = watch.Pins()
        seen = {}
        watch.Mission(self.mission, pins, seen)
        before = pins.roots.copy()
        self.source.parent.rename(self.root / "moved")
        self.source.parent.mkdir()
        self.source.write_text("replacement")
        with self.assertRaises(watch.Refused) as raised:
            watch.Mission(second, pins, seen)
        self.assertEqual(raised.exception.fields["reason"], "trusted_input_changed")
        self.assertEqual(raised.exception.fields["component"], "source_root")
        self.assertEqual(pins.roots, before)

    def test_replaced_source_root_is_refused_before_submission(self):
        ticks = iter(range(1))

        def replace(_):
            next(ticks)
            self.source.parent.rename(self.root / "moved")
            self.source.parent.mkdir()
            self.source.write_text("PRIVATE text")

        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(
            io.StringIO()
        ):
            with patch.object(watch, "time", SimpleNamespace(sleep=replace)):
                with self.assertRaises(watch.Refused) as raised:
                    watch.main()
        self.assertEqual(raised.exception.fields["component"], "source_root")
        self.assertFalse(self.calls.exists())

    def test_retargeted_root_symlink_cannot_hide_a_replacement(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, root="link")))
        link = self.root / "link"
        moved = self.root / "moved"
        link.symlink_to(self.source.parent)
        ticks = iter(range(2))

        def edit(_):
            if next(ticks) == 0:
                self.source.parent.rename(moved)
                link.unlink()
                link.symlink_to(moved)
                self.source.parent.mkdir()
                self.source.write_text("replaced")

        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(io.StringIO()):
            with patch.object(watch, "time", SimpleNamespace(sleep=edit)):
                with self.assertRaises(watch.Refused) as raised:
                    watch.main()
        self.assertEqual(raised.exception.fields["component"], "source_root")
        self.assertFalse(self.calls.exists())

    def test_retargeted_symlink_is_refused_without_touching_target(self):
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "a b").write_text("PRIVATE")
        (outside / "guard.py").write_text("PRIVATE")
        root_link = self.root / "root_link"
        root_link.symlink_to(self.source.parent)
        guard_link = self.root / "guard_link.py"
        guard_link.symlink_to(self.guard)
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(
            json.dumps(dict(spec, root="root_link", verify_files=["guard_link.py"]))
        )
        for link, target, component in (
            (root_link, outside, "source_root"),
            (guard_link, outside / "guard.py", "verify_file"),
        ):
            with self.subTest(component=component):
                original = link.readlink()
                self.mock_spool(
                    after=(
                        f"if action == 'inspect': "
                        f"(root / {link.name!r}).unlink(); "
                        f"(root / {link.name!r}).symlink_to({str(target)!r})"
                    )
                )
                try:
                    (refusal,) = self.once(code=2)
                finally:
                    link.unlink()
                    link.symlink_to(original)
                self.assertEqual(refusal["reason"], "trusted_input_changed")
                self.assertEqual(refusal["component"], component)
        self.assertNotIn("add ", self.calls.read_text())

    def test_sampling_many_sources_avoids_per_file_resolve(self):
        pkg = self.source.parent / "pkg"
        pkg.mkdir()
        names = []
        for i in range(100):
            (pkg / f"f{i}").write_text("ok")
            names.append(f"pkg/f{i}")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=names)))
        real_resolve = Path.resolve
        resolves = 0

        def count(path, strict=False):
            nonlocal resolves
            resolves += 1
            return real_resolve(path, strict=strict)

        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(output):
            with patch.object(Path, "resolve", count):
                self.assertEqual(watch.main(), 0)
        # 8 startup resolves; no Pins.check() (tick, after inspect, after add) or source resolves.
        self.assertEqual(resolves, 8)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"]
        )
        outside = self.root / "outside"
        pkg.rename(outside)
        pkg.symlink_to(outside)
        self.assertEqual(self.once(code=1)[0]["event"], "unstable")

    def test_source_hardlink_cannot_reach_git_metadata(self):
        git = self.root / ".git"
        git.mkdir()
        secret = git / "config"
        secret.write_text("PRIVATE")
        self.source.unlink()
        os.link(secret, self.source)
        self.assertEqual(self.once(code=1)[0]["event"], "unstable")
        self.assertFalse(self.calls.exists())

    def test_source_hardlink_race_during_sampling_is_rejected(self):
        git = self.root / ".git"
        git.mkdir()
        secret = git / "config"
        secret.write_text("PRIVATE")
        real_fingerprint = watch.fingerprint
        swapped = False

        def swap(path, *args):
            nonlocal swapped
            if path == self.source and not swapped:
                swapped = True
                self.source.unlink()
                os.link(secret, self.source)
            return real_fingerprint(path, *args)

        with patch.object(watch, "fingerprint", swap):
            pins = watch.Pins()
            mission = watch.Mission(self.mission, pins, {})
        self.assertIsNone(mission.previous)
        self.assertNotIn(self.source, pins.cache)

    def test_source_dir_symlink_race_during_sampling_is_rejected(self):
        pkg = self.source.parent / "pkg"
        pkg.mkdir()
        target = pkg / "a b"
        target.write_text("ok")
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "a b").write_text("PRIVATE")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["pkg/a b"])))
        real_fingerprint = watch.fingerprint
        swapped = False

        def swap(path, *args):
            nonlocal swapped
            if path == target and not swapped:
                swapped = True
                pkg.rename(self.root / "moved")
                pkg.symlink_to(outside)
            return real_fingerprint(path, *args)

        with patch.object(watch, "fingerprint", swap):
            pins = watch.Pins()
            mission = watch.Mission(self.mission, pins, {})
        self.assertIsNone(mission.previous)
        self.assertNotIn(target, pins.cache)

    def test_source_root_replacement_race_during_sampling_is_rejected(self):
        replacement = self.root / "replacement"
        replacement.mkdir()
        (replacement / "a b").write_text("PRIVATE")
        moved = self.root / "moved"
        real_fingerprint = watch.fingerprint
        swapped = False

        def swap(path, *args):
            nonlocal swapped
            if path == self.source and not swapped:
                swapped = True
                self.source.parent.rename(moved)
                replacement.rename(self.source.parent)
            return real_fingerprint(path, *args)

        with patch.object(watch, "fingerprint", swap):
            pins = watch.Pins()
            mission = watch.Mission(self.mission, pins, {})
        self.assertIsNone(mission.previous)
        self.assertNotIn(self.source, pins.cache)

    def test_source_root_symlink_race_during_sampling_is_rejected(self):
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "a b").write_text("PRIVATE")
        real_fingerprint = watch.fingerprint
        swapped = False

        def swap(path, *args):
            nonlocal swapped
            if path == self.source and not swapped:
                swapped = True
                self.source.parent.rename(self.root / "moved")
                self.source.parent.symlink_to(outside)
            return real_fingerprint(path, *args)

        with patch.object(watch, "fingerprint", swap):
            pins = watch.Pins()
            mission = watch.Mission(self.mission, pins, {})
        self.assertIsNone(mission.previous)
        self.assertNotIn(self.source, pins.cache)

    def test_no_symlink_escape_or_undeclared_reads(self):
        self.source.unlink()
        self.source.symlink_to(self.guard)
        self.assertEqual(self.once(code=1)[0]["event"], "unstable")
        for name in ("../guard.py", ".git/index", str(self.guard)):
            self.mission.write_text(
                json.dumps(dict(json.loads(self.mission.read_text()), files=[name]))
            )
            self.assertEqual(self.once(code=2)[0]["event"], "refused")
        self.assertFalse(self.calls.exists())

    def test_nul_in_mission_paths_is_invalid(self):
        spec = json.loads(self.mission.read_text())
        for patch_spec in (
            dict(root="bad\x00"),
            dict(files=["a\x00b"]),
            dict(verify_files=["guard\x00.py"]),
        ):
            with self.subTest(patch_spec=patch_spec):
                self.mission.write_text(json.dumps(dict(spec, **patch_spec)))
                (refusal,) = self.once(code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="invalid",
                        component="mission",
                        action="correct its JSON or version, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_invalid_mission_file_path_is_named(self):
        spec = json.loads(self.mission.read_text())
        for name in (
            "../guard.py",
            ".git/index",
            str(self.guard),
            "C:/project/src/file.py",
            "C:file.py",
            "..\\guard.py",
            ".git\\index",
            "./a b",
            "a//b",
        ):
            with self.subTest(name=name):
                self.mission.write_text(json.dumps(dict(spec, files=[name])))
                (refusal,) = self.once(code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="invalid",
                        component="mission",
                        action="correct its JSON or version, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_mission_inside_git_cannot_use_its_source_root(self):
        git = self.root / ".git"
        (git / "src").mkdir(parents=True)
        (git / "src" / "a b").write_text("ok")
        (git / "guard.py").write_bytes(self.guard.read_bytes())
        mission = git / "mission.json"
        mission.write_bytes(self.mission.read_bytes())
        self.mission = mission
        (refusal,) = self.once(code=2)
        self.assertEqual(refusal["reason"], "invalid")
        self.assertEqual(refusal["component"], "mission")
        self.assertFalse(self.calls.exists())

    def test_source_root_cannot_reach_git_metadata(self):
        spec = json.loads(self.mission.read_text())
        git = self.root / ".git"
        git.mkdir()
        (git / "config").write_text("PRIVATE")
        (self.root / "link").symlink_to(git)
        for root in (".git", "src/../.git", "link"):
            with self.subTest(root=root):
                self.mission.write_text(json.dumps(dict(spec, root=root, files=["config"])))
                (refusal,) = self.once(code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="invalid",
                        component="mission",
                        action="use a mission and its inputs outside .git, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_verify_files_cannot_reach_git_metadata(self):
        spec = json.loads(self.mission.read_text())
        git = self.root / ".git"
        git.mkdir()
        (git / "config").write_text("PRIVATE")
        (self.root / "link").symlink_to(git)
        for check in (".git/config", "src/../.git/config", "link/config"):
            with self.subTest(check=check):
                self.mission.write_text(json.dumps(dict(spec, verify_files=[check])))
                (refusal,) = self.once(code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="invalid",
                        component="mission",
                        action="use a mission and its inputs outside .git, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_root_and_verify_files_cannot_escape_mission_directory(self):
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "a b").write_text("PRIVATE")
        nested = self.root / "nested"
        nested.mkdir()
        (nested / "a b").write_text("ok")
        (nested / "link").symlink_to(outside)
        spec = json.loads(self.mission.read_text())
        self.mission = nested / "mission.json"
        for patch_spec in (
            dict(root="../outside", verify_files=[]),
            dict(root=str(outside), verify_files=[]),
            dict(root="link", verify_files=[]),
            dict(root=".", verify_files=["../guard.py"]),
            dict(root=".", verify_files=[str(self.guard)]),
        ):
            self.mission.write_text(json.dumps(dict(spec, **patch_spec)))
            self.assertEqual(self.once(code=2)[0]["event"], "refused")
        self.assertFalse(self.calls.exists())

    def test_outside_paths_do_not_reveal_existence(self):
        outside = self.root / "outside"
        nested = self.root / "nested"
        nested.mkdir()
        (nested / "a b").write_text("ok")
        (nested / "broken").symlink_to(outside / "missing")
        spec = json.loads(self.mission.read_text())
        self.mission = nested / "mission.json"
        for patch_spec in (
            dict(root="../missing", verify_files=[]),
            dict(root=str(outside / "missing"), verify_files=[]),
            dict(root="broken", verify_files=[]),
            dict(root=".", verify_files=["../missing"]),
            dict(root=".", verify_files=[str(outside / "missing")]),
            dict(root=".", verify_files=["broken"]),
        ):
            self.mission.write_text(json.dumps(dict(spec, **patch_spec)))
            self.assertEqual(self.once(code=2), [dict(version=1, event="refused")])
        self.assertFalse(self.calls.exists())

    def test_posix_open_flags_are_optional(self):
        real_os = watch.os

        class MissingFlags:
            def __getattr__(self, name):
                if name in ("O_NOFOLLOW", "O_NONBLOCK"):
                    raise AttributeError(name)
                return getattr(real_os, name)

        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(
            output
        ):
            with patch.object(watch, "os", MissingFlags()):
                self.assertEqual(watch.main(), 0)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"]
        )

    def test_open_flags_include_o_binary_when_present(self):
        fake_os = SimpleNamespace(O_RDONLY=0, O_BINARY=0x8000)
        with patch.object(watch, "os", fake_os):
            self.assertEqual(watch.open_flags(), 0x8000)

    def test_fingerprint_counts_bytes_without_seeking(self):
        self.source.write_bytes(b"a" * watch.MAX)
        real_fdopen = os.fdopen
        tells = 0
        reads = 0

        class CountingStream:
            def __init__(self, stream):
                self._stream = stream

            def __enter__(self):
                self._stream.__enter__()
                return self

            def __exit__(self, *args):
                return self._stream.__exit__(*args)

            def read(self, size=-1):
                nonlocal reads
                reads += 1
                return self._stream.read(size)

            def tell(self):
                nonlocal tells
                tells += 1
                return self._stream.tell()

        with patch.object(
            watch.os, "fdopen", lambda fd, mode: CountingStream(real_fdopen(fd, mode))
        ):
            mark, digest = watch.fingerprint(self.source)
        self.assertEqual(tells, 0)
        self.assertEqual(mark[2], watch.MAX)
        self.assertEqual(reads, 1)
        self.assertEqual(len(digest), 32)

    def test_mission_is_read_once_at_startup(self):
        mission_size = len(self.mission.read_bytes())
        mission = self.mission.resolve()
        real_open = os.open
        real_fdopen = os.fdopen
        watched = set()
        reads = []

        def open_counting(path, flags, *args, **kwargs):
            fd = real_open(path, flags, *args, **kwargs)
            if Path(path) == mission:
                watched.add(fd)
            return fd

        def fdopen_counting(fd, *args, **kwargs):
            stream = real_fdopen(fd, *args, **kwargs)
            if fd not in watched:
                return stream

            class CountingStream:
                def __enter__(self):
                    stream.__enter__()
                    return self

                def __exit__(self, *args):
                    watched.discard(fd)
                    return stream.__exit__(*args)

                def read(self, size=-1):
                    block = stream.read(size)
                    reads.append(len(block))
                    return block

            return CountingStream()

        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(
            io.StringIO()
        ):
            with patch.object(watch.os, "open", open_counting), patch.object(
                watch.os, "fdopen", fdopen_counting
            ):
                self.assertEqual(watch.main(), 0)
        self.assertEqual(sum(reads), mission_size)

    def test_startup_caches_only_one_mission_body_at_a_time(self):
        raw = self.mission.read_bytes()
        pins = watch.Pins()
        seen = {}
        pin = pins.pin
        sizes = []

        def count(path, kind="input"):
            target = pin(path, kind)
            if kind == "mission":
                sizes.append(sum(len(body) for body in pins.contents.values()))
            return target

        with patch.object(pins, "pin", count):
            for i in range(32):
                path = self.root / f"mission-{i}.json"
                path.write_bytes(raw)
                watch.Mission(path, pins, seen)
        self.assertEqual(sizes, [len(raw)] * 32)
        self.assertFalse(pins.contents)

    def test_mission_already_pinned_as_verify_file_is_still_loaded(self):
        second = self.root / "second.json"
        second.write_bytes(self.mission.read_bytes())
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, verify_files=["guard.py", "second.json"])))
        events = self.once("--mission", second)
        self.assertEqual([e["event"] for e in events], ["queued", "queued"])

    def test_mission_rewrite_after_pinning_is_named(self):
        real_pin = watch.Pins.pin

        def rewrite(pins, path, kind="input"):
            target = real_pin(pins, path, kind)
            if kind == "mission":
                target.write_text("changed")
            return target

        with patch.object(watch.Pins, "pin", rewrite):
            with self.assertRaises(watch.Refused) as raised:
                watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(
            raised.exception.fields,
            dict(
                reason="trusted_input_changed",
                component="mission",
                action="review or revert the change, then restart watch",
            ),
        )

    def test_mission_rewrite_during_pinning_is_named(self):
        real_stamp = watch.stamp
        rewritten = False

        def rewrite(path):
            nonlocal rewritten
            mark = real_stamp(path)
            if path == self.mission and not rewritten:
                rewritten = True
                self.mission.write_text("changed")
            return mark

        with patch.object(watch, "stamp", rewrite):
            with self.assertRaises(watch.Refused) as raised:
                watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(
            raised.exception.fields,
            dict(
                reason="trusted_input_changed",
                component="mission",
                action="review or revert the change, then restart watch",
            ),
        )

    def while_read(self, change):
        """Submit once, and change the program each time that somebody begins or ends to read it."""
        real_stamp, output = watch.stamp, io.StringIO()

        def stamp(path):
            mark = real_stamp(path)
            if path == self.controller:
                change()
            return mark

        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(output):
            with patch.object(watch, "stamp", stamp):
                try:
                    code = watch.main()
                except watch.Refused as error:
                    return error.fields
        return [code, *(json.loads(line)["event"] for line in output.getvalue().splitlines())]

    def test_program_that_gets_another_name_while_it_is_read_is_still_the_same(self):
        # Each shift gives the program another name. A finite change can settle.
        other = self.root / "older"

        def rename():
            if not other.exists():
                os.link(self.controller, other)

        self.assertEqual(self.while_read(rename), [0, "queued"])

    def test_controller_link_removal_during_recheck_can_settle(self):
        other = self.root / "older"
        os.link(self.controller, other)
        pins = watch.Pins()
        pins.pin(self.controller, "spool")
        info = self.controller.stat()
        os.utime(self.controller, ns=(info.st_atime_ns, info.st_mtime_ns + 1_000_000))
        real_stamp, visits = watch.stamp, 0

        def stamp(path):
            nonlocal visits
            mark = real_stamp(path)
            if path == self.controller:
                visits += 1
                if visits == 2:
                    other.unlink()
            return mark

        with patch.object(watch, "stamp", stamp):
            pins.check()
        self.assertFalse(other.exists())
        self.assertEqual(pins.files[self.controller][1], watch.stamp(self.controller))

    def test_program_whose_names_keep_changing_cannot_confirm_a_stable_read(self):
        other = self.root / "older"

        def rename():
            other.unlink() if other.exists() else os.link(self.controller, other)

        refused = self.while_read(rename)
        self.assertIsInstance(refused, dict)
        self.assertEqual((refused["reason"], refused["component"]), ("trusted_input_changed", "spool"))
        self.assertFalse(self.calls.exists())

    def test_non_controller_pins_require_a_stable_stamp(self):
        for kind, path in (("pool", self.pool), ("mission", self.mission), ("verify_file", self.guard)):
            for recheck in (False, True):
                with self.subTest(kind=kind, recheck=recheck):
                    pins, other = watch.Pins(), self.root / "another"
                    if recheck:
                        pins.pin(path, kind)
                        os.utime(path, ns=(path.stat().st_atime_ns, path.stat().st_mtime_ns + 1_000_000))
                    real_stamp, visits = watch.stamp, 0

                    def stamp(file):
                        nonlocal visits
                        mark = real_stamp(file)
                        if file == path:
                            visits += 1
                            if visits == (2 if recheck else 1):
                                os.link(path, other)
                        return mark

                    try:
                        with patch.object(watch, "stamp", stamp), self.assertRaises(watch.Refused) as raised:
                            pins.check() if recheck else pins.pin(path, kind)
                        self.assertEqual(
                            (raised.exception.fields["reason"], raised.exception.fields["component"]),
                            ("trusted_input_changed", kind),
                        )
                    finally:
                        other.unlink(missing_ok=True)

    def test_program_that_changes_while_it_is_read_is_refused_although_its_date_is_old(self):
        before, turns = self.controller.stat(), iter(range(1000))

        def rewrite():
            self.controller.write_bytes(self.controller.read_bytes()[:-3] + b"%03d" % next(turns))
            os.utime(self.controller, ns=(before.st_atime_ns, before.st_mtime_ns))

        self.controller.write_bytes(self.controller.read_bytes() + b"#000")
        before = self.controller.stat()
        refused = self.while_read(rewrite)
        self.assertEqual((refused["reason"], refused["component"]), ("trusted_input_changed", "spool"))
        self.assertFalse(self.calls.exists())

    def test_mission_swap_after_pinning_cannot_read_another_file(self):
        outside = self.root / "outside.json"
        outside.write_bytes(self.mission.read_bytes())
        real_pin = watch.Pins.pin

        def swap(pins, path, kind="input"):
            target = real_pin(pins, path, kind)
            if kind == "mission":
                target.unlink()
                target.symlink_to(outside)
            return target

        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(
            io.StringIO()
        ):
            with patch.object(watch.Pins, "pin", swap):
                with self.assertRaises(watch.Refused):
                    watch.main()
        self.assertFalse(self.calls.exists())

    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN for queue integration")
    def test_real_queue_freezes_without_dispatch(self):
        self.controller = Path(os.environ["SPOOL_BIN"]).resolve(strict=True)
        (first,) = self.once()
        self.assertEqual(first["event"], "queued")
        self.assertEqual(self.once(), [dict(first, event="duplicate")])
        self.source.write_text("new snapshot")
        self.assertNotEqual(self.once()[0]["id"], first["id"])
        job = self.root / ".spool" / "queue" / "jobs" / first["id"]
        self.assertEqual((job / "source" / "a b").read_text(), "PRIVATE text")
        self.assertEqual(json.loads((job / "receipt.json").read_text())["status"], "queued")

    def test_shared_source_root_is_checked_once_per_tick(self):
        spec = json.loads(self.mission.read_text())
        pins = watch.Pins()
        seen = {}
        watch.Mission(self.mission, pins, seen)
        for i in range(9):
            name = f"link-{i}"
            (self.root / name).symlink_to(self.source.parent)
            mission = self.root / f"mission-{i}.json"
            mission.write_text(json.dumps(dict(spec, root=name)))
            watch.Mission(mission, pins, seen)
        with patch.object(watch, "directory", wraps=watch.directory) as check:
            for _ in range(10):
                pins.check()
        direct = [
            c for c in check.call_args_list
            if c.args == (self.source.parent,) and c.kwargs == {"follow": False}
        ]
        self.assertEqual(len(direct), 10)

    def test_shared_verify_file_is_checked_once_per_tick(self):
        spec = json.loads(self.mission.read_text())
        pins = watch.Pins()
        seen = {}
        watch.Mission(self.mission, pins, seen)
        for i in range(9):
            name = f"guard-{i}.py"
            (self.root / name).symlink_to(self.guard)
            mission = self.root / f"mission-{i}.json"
            mission.write_text(json.dumps(dict(spec, verify_files=[name])))
            watch.Mission(mission, pins, seen)
        with patch.object(watch, "unchanged", wraps=watch.unchanged) as check:
            for _ in range(10):
                pins.check()
        direct = [c for c in check.call_args_list if c.args[0] == self.guard]
        self.assertEqual(len(direct), 10)

    def test_touched_shared_verify_file_is_hashed_once_per_check(self):
        spec = json.loads(self.mission.read_text())
        pins = watch.Pins()
        seen = {}
        watch.Mission(self.mission, pins, seen)
        for i in range(9):
            name = f"guard-{i}.py"
            (self.root / name).symlink_to(self.guard)
            mission = self.root / f"mission-{i}.json"
            mission.write_text(json.dumps(dict(spec, verify_files=[name])))
            watch.Mission(mission, pins, seen)
        with patch.object(watch, "fingerprint", wraps=watch.fingerprint) as read:
            for count in range(1, 6):
                os.utime(self.guard, (count, count))
                pins.check()
        direct = [c for c in read.call_args_list if c.args[0] == self.guard]
        self.assertEqual(len(direct), 5)

    def test_source_root_symlink_race_at_startup_is_refused(self):
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "a b").write_text("PRIVATE")
        real_contained = watch.contained
        swapped = False

        def swap(parent, name, kind, cache):
            nonlocal swapped
            result = real_contained(parent, name, kind, cache)
            if kind == "source_root" and not swapped:
                swapped = True
                self.source.parent.rename(self.root / "moved")
                self.source.parent.symlink_to(outside)
            return result

        pins = watch.Pins()
        with patch.object(watch, "contained", swap):
            with self.assertRaises(watch.Refused) as raised:
                watch.Mission(self.mission, pins, {})
        self.assertEqual(raised.exception.fields["reason"], "missing")
        self.assertEqual(raised.exception.fields["component"], "source_root")
        self.assertFalse(pins.roots)
        self.assertFalse(pins.cache)

    def test_replaced_source_root_is_not_read_during_sampling(self):
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "a b").write_text("PRIVATE")
        pins = watch.Pins()
        mission = watch.Mission(self.mission, pins, {})
        self.source.parent.rename(self.root / "moved")
        self.source.parent.symlink_to(outside)
        with patch.object(watch, "fingerprint", wraps=watch.fingerprint) as read:
            self.assertIsNone(mission.sample({}))
        self.assertEqual(read.call_count, 0)

    def test_replaced_shared_source_folder_is_not_read_during_sampling(self):
        pkg = self.source.parent / "pkg"
        pkg.mkdir()
        (pkg / "a b").write_text("ok")
        (pkg / "other").write_text("ok")
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "other").write_text("PRIVATE")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["pkg/a b"])))
        second = self.root / "second.json"
        second.write_text(json.dumps(dict(spec, files=["pkg/other"])))
        pins = watch.Pins()
        first_mission = watch.Mission(self.mission, pins, {})
        second_mission = watch.Mission(second, pins, {})
        seen = {}
        self.assertIsNotNone(first_mission.sample(seen))
        pkg.rename(self.root / "moved")
        pkg.symlink_to(outside)
        with patch.object(watch, "fingerprint", wraps=watch.fingerprint) as read:
            self.assertIsNone(second_mission.sample(seen))
        self.assertEqual(read.call_count, 0)


if __name__ == "__main__":
    unittest.main()
