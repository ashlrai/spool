"""Offline feeder tests. No worker, verifier, provider or real project access."""

import contextlib
import errno
import io
import json
import os
from pathlib import Path
import runpy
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
                reason="input_missing",
                action="restore missing source files, then run watch again",
            ),
        )

    def test_directory_as_source_explains_the_next_step(self):
        self.source.unlink()
        self.source.mkdir()
        (unstable,) = self.once(code=1)
        self.assertEqual(unstable["reason"], "input_directory")
        self.assertEqual(
            unstable["action"],
            "replace source directories with regular files, then run watch again",
        )
        self.assertFalse(self.calls.exists())
        self.source.rmdir()
        self.source.write_text("restored")
        self.assertEqual(self.once()[0]["event"], "queued")

    def test_missing_source_replaced_by_directory_is_named(self):
        self.source.unlink()
        mission = watch.Mission(self.mission, watch.Pins(), {})
        self.source.mkdir()
        self.assertIsNone(mission.sample({}))
        self.assertEqual(mission.unstable_reason, "input_directory")
        self.assertFalse(self.calls.exists())

    def test_missing_source_folder_is_reported_as_missing(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["pkg/f"])))
        (unstable,) = self.once(code=1)
        self.assertEqual(unstable["reason"], "input_missing")
        self.assertEqual(
            unstable["action"], "restore missing source files, then run watch again"
        )
        self.assertFalse(self.calls.exists())

    def test_source_folder_blocked_by_a_file_is_reported_as_missing(self):
        pkg = self.source.parent / "pkg"
        pkg.write_text("not a folder")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["pkg/f"])))
        (unstable,) = self.once(code=1)
        self.assertEqual(unstable["reason"], "input_missing")
        self.assertEqual(
            unstable["action"], "restore missing source files, then run watch again"
        )
        self.assertFalse(self.calls.exists())
        pkg.unlink()
        pkg.mkdir()
        (pkg / "f").write_text("restored")
        self.assertEqual(self.once()[0]["event"], "queued")

    def test_unreadable_source_explains_the_next_step(self):
        self.source.chmod(0o000)
        try:
            (unstable,) = self.once(code=1)
        finally:
            self.source.chmod(0o600)
        self.assertEqual(
            unstable,
            dict(
                version=1,
                event="unstable",
                mission=1,
                code=1,
                reason="input_unreadable",
                action="make source files readable, then run watch again",
            ),
        )
        self.assertFalse(self.calls.exists())

    def test_oversized_sources_explain_the_limit(self):
        self.source.write_bytes(b"x" * (watch.MAX + 1))
        (unstable,) = self.once(code=1)
        self.assertEqual(
            unstable,
            dict(
                version=1,
                event="unstable",
                mission=1,
                code=1,
                reason="input_too_large",
                action="reduce total listed source size to 2097152 bytes or fewer, then run watch again",
            ),
        )
        self.assertFalse(self.calls.exists())

    def test_combined_source_size_explains_the_total_limit(self):
        self.source.write_bytes(b"x" * watch.MAX)
        (self.source.parent / "b").write_bytes(b"x")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["a b", "b"])))
        (unstable,) = self.once(code=1)
        self.assertEqual(unstable["reason"], "input_too_large")
        self.assertEqual(
            unstable["action"],
            "reduce total listed source size to 2097152 bytes or fewer, then run watch again",
        )
        self.assertFalse(self.calls.exists())
        (self.source.parent / "b").write_bytes(b"")
        self.assertEqual(self.once()[0]["event"], "queued")

    def test_unstable_source_explains_automatic_retry(self):
        self.source.unlink()
        self.source.symlink_to(self.guard)
        ticks = iter(range(1))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=lambda _: next(ticks))):
                with self.assertRaises(StopIteration):
                    watch.main()
        (failure,) = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual(failure["reason"], "input_unstable")
        self.assertEqual(failure["action"], "check source files; watch retries on the next tick")
        self.assertFalse(self.calls.exists())

    def test_missing_source_explains_automatic_retry(self):
        self.source.unlink()
        ticks = iter(range(1))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=lambda _: next(ticks))):
                with self.assertRaises(StopIteration):
                    watch.main()
        (failure,) = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual(failure["reason"], "input_missing")
        self.assertEqual(
            failure["action"], "restore missing source files; watch retries on the next tick"
        )
        self.assertFalse(self.calls.exists())

    def test_once_touch_between_samples_still_submits(self):
        def touch(_):
            info = self.source.stat()
            os.utime(self.source, ns=(info.st_atime_ns, info.st_mtime_ns + 2000000000))

        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=touch)):
                self.assertEqual(watch.main(), 0)
        self.assertEqual(
            [json.loads(line)["event"] for line in output.getvalue().splitlines()],
            ["queued"],
        )
        self.assertEqual(self.calls.read_text().count("add"), 1)

    def test_repeated_touches_between_samples_still_submit(self):
        ticks = iter(range(3))

        def touch(_):
            next(ticks)
            info = self.source.stat()
            os.utime(self.source, ns=(info.st_atime_ns, info.st_mtime_ns + 2000000000))

        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=touch)):
                with self.assertRaises(StopIteration):
                    watch.main()
        self.assertEqual(
            [json.loads(line)["event"] for line in output.getvalue().splitlines()],
            ["queued"],
        )
        self.assertEqual(self.calls.read_text().count("add"), 1)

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

    def test_change_during_inspection_settles_on_the_next_tick(self):
        self.mock_spool(
            after=(
                "if action == 'inspect' and source.read_text() == 'PRIVATE text': "
                "source.write_text('settled')"
            )
        )
        ticks = iter(range(2))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock):
                with self.assertRaises(StopIteration):
                    watch.main()
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()],
            ["unstable", "queued"],
        )
        self.assertEqual(self.calls.read_text().count("inspect"), 2)
        self.assertEqual(self.calls.read_text().count("add"), 1)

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

    def test_mission_input_resolution_errors_are_named(self):
        for kind in ("source_root", "verify_file"):
            for error, reason in (
                (PermissionError("PRIVATE"), "unreadable"),
                (OSError(errno.ELOOP, "PRIVATE"), "missing"),
                (RuntimeError("PRIVATE symlink loop"), "missing"),
            ):
                with self.subTest(kind=kind, reason=reason, error=type(error)):
                    with patch.object(Path, "resolve", side_effect=error):
                        with self.assertRaises(watch.Refused) as raised:
                            watch.contained(self.root, "loop", kind, {})
                    self.assertEqual(
                        raised.exception.fields,
                        dict(reason=reason, component=kind, action=watch.REFUSALS[reason]),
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

    def test_startup_input_removed_while_pinning_is_named(self):
        real_stamp = watch.stamp

        def remove(path):
            if path == self.pool:
                self.pool.unlink()
            return real_stamp(path)

        with patch.object(watch, "stamp", remove):
            with self.assertRaises(watch.Refused) as raised:
                watch.Pins().pin(self.pool, "pool")
        self.assertEqual(
            raised.exception.fields,
            dict(
                reason="missing",
                component="pool",
                action="restore it or correct its path, then restart watch",
            ),
        )

    def test_startup_input_changed_while_pinning_is_named(self):
        real_open = os.open

        def edit_before_open(path, flags, *args, **kwargs):
            if path == self.pool:
                self.pool.write_text("changed")
            return real_open(path, flags, *args, **kwargs)

        with patch.object(watch.os, "open", edit_before_open):
            with self.assertRaises(watch.Refused) as raised:
                watch.Pins().pin(self.pool, "pool")
        self.assertEqual(
            raised.exception.fields,
            dict(
                reason="trusted_input_changed",
                component="pool",
                action="review or revert the change, then restart watch",
            ),
        )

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
        linked = self.root / "linked.json"
        os.link(self.mission, linked)
        for duplicate in (self.mission, alias, linked):
            with self.subTest(duplicate=duplicate.name):
                (refusal,) = self.once("--mission", duplicate, code=2)
                self.assertEqual(
                    refusal,
                    dict(
                        version=1,
                        event="refused",
                        reason="duplicate_mission",
                        action="remove duplicate --mission options, then restart watch",
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_undecodable_mission_is_named(self):
        for text in ('{"version": 1,', "[]", '{"version": 2}', '{"PRIVATE": 1}'):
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

    def test_deeply_nested_mission_is_named(self):
        self.mission.write_text("[" * 1000000)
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

    def test_too_many_source_files_explains_the_limit(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["a b"] * 513)))
        (refusal,) = self.once(code=2)
        self.assertEqual(
            refusal,
            dict(
                version=1,
                event="refused",
                reason="invalid",
                component="mission",
                action="reduce files to 512 entries or fewer, then restart watch",
            ),
        )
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

    def test_add_retries_hash_the_job_id_once(self):
        real_run = subprocess.run
        attempts = []

        def run(argv, **kwargs):
            if argv[2] == "add":
                attempts.append(argv[argv.index("--id") + 1])
                if len(attempts) < 20:
                    raise BlockingIOError()
            return real_run(argv, **kwargs)

        ticks = iter(range(20))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(subprocess, "run", run):
                with patch.object(watch.hashlib, "sha256", wraps=watch.hashlib.sha256) as digest:
                    with self.assertRaises(StopIteration):
                        watch.main()
        first, queued = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual((first["event"], queued["event"]), ("add_failed", "queued"))
        self.assertEqual(attempts, [queued["id"]] * 20)
        prefix = json.dumps([str(self.mission)]).encode()[:-1] + b","
        self.assertEqual(
            sum(bool(call.args) and call.args[0].startswith(prefix) for call in digest.call_args_list),
            1,
        )

    def test_add_retries_do_not_rehash_snapshot_contents(self):
        real_run = subprocess.run
        attempts = 0

        def run(argv, **kwargs):
            nonlocal attempts
            if argv[2] == "add":
                attempts += 1
                if attempts < 20:
                    raise BlockingIOError()
            return real_run(argv, **kwargs)

        ticks = iter(range(20))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(subprocess, "run", run):
                with patch.object(watch.hashlib, "sha256", wraps=watch.hashlib.sha256) as digest:
                    with self.assertRaises(StopIteration):
                        watch.main()
        # 5 startup fingerprints + 1 content hash + 1 job id; 19 retry ticks add none.
        self.assertEqual(digest.call_count, 7)
        self.assertEqual(attempts, 20)
        self.assertEqual(
            [json.loads(line)["event"] for line in output.getvalue().splitlines()],
            ["add_failed", "queued"],
        )

    def test_repeated_spool_failures_back_off(self):
        ticks = iter(range(100))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        failed = subprocess.CompletedProcess([], 1, stdout=b"")
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(
                subprocess, "run", return_value=failed
            ) as run:
                with self.assertRaises(StopIteration):
                    watch.main()
        # Ticks 1, 2, 4, 8, 16, 32 and 64.
        self.assertEqual(run.call_count, 7)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["inspect_failed"]
        )

    def test_accepted_edit_ends_the_delay_of_earlier_content(self):
        real = subprocess.run
        # Ticks 1, 2, 4 and 8 fail. The next call for this content would wait for tick 16.
        failures = iter([subprocess.CompletedProcess([], 1, stdout=b"")] * 4)
        edits = {9: "changed", 11: "PRIVATE text"}
        ticks = iter(range(1, 13))

        def edit(_):
            count = next(ticks)
            if count in edits:
                self.source.write_text(edits[count])

        def run(*args, **kwargs):
            return next(failures, None) or real(*args, **kwargs)

        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=edit)), patch.object(
                subprocess, "run", run
            ):
                with self.assertRaises(StopIteration):
                    watch.main()
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()],
            ["inspect_failed", "queued", "queued"],
        )
        self.assertEqual(self.calls.read_text().count("add"), 2)

    def test_backed_off_ticks_do_not_rehash_snapshot_contents(self):
        ticks = iter(range(100))

        def tick(_):
            if next(ticks) == 40:
                info = self.source.stat()
                os.utime(self.source, ns=(info.st_atime_ns, info.st_mtime_ns + 2000000000))

        failed = subprocess.CompletedProcess([], 1, stdout=b"")
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=tick)), patch.object(
                subprocess, "run", return_value=failed
            ), patch.object(watch.hashlib, "sha256", wraps=watch.hashlib.sha256) as digest:
                with self.assertRaises(StopIteration):
                    watch.main()
        # 5 startup fingerprints + 1 content hash + 1 fingerprint and 1 content hash after the touch.
        self.assertEqual(digest.call_count, 8)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["inspect_failed"]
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

    def test_source_read_memory_error_is_reported_as_resource_limit(self):
        mission = watch.Mission(self.mission, watch.Pins(), {})
        self.source.write_text("changed")
        failing = MemoryError("PRIVATE")
        with patch.object(watch.os, "fdopen", side_effect=failing):
            self.assertIsNone(mission.sample({}))
        self.assertEqual(mission.unstable_reason, "resource_limit")

    def test_memory_error_while_calling_spool_is_retried(self):
        real = subprocess.run
        # Fail the first inspect, then the first add.
        blocked = iter([True, False, True, False])

        def run(*args, **kwargs):
            if next(blocked):
                raise MemoryError("PRIVATE")
            return real(*args, **kwargs)

        ticks = iter(range(3))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(subprocess, "run", run):
                with self.assertRaises(StopIteration):
                    watch.main()
        events = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual(
            [(e["event"], e.get("reason")) for e in events],
            [
                ("inspect_failed", "resource_limit"),
                ("add_failed", "resource_limit"),
                ("queued", None),
            ],
        )
        self.assertEqual(self.calls.read_text().count("add"), 1)

    def test_once_resource_limit_explains_what_to_free(self):
        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(output):
            with patch.object(subprocess, "run", side_effect=BlockingIOError()) as run:
                self.assertEqual(watch.main(), watch.EX_TEMPFAIL)
        run.assert_called_once()
        (failure,) = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual(
            failure,
            dict(
                version=1,
                event="inspect_failed",
                mission=1,
                code=watch.EX_TEMPFAIL,
                reason="resource_limit",
                action="free process, memory or file descriptor capacity, then run watch again",
            ),
        )
        self.assertFalse(self.calls.exists())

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

    def test_once_timeout_explains_what_to_check(self):
        output = io.StringIO()
        timeout = subprocess.TimeoutExpired([str(self.controller), "queue", "inspect"], 10)
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(output):
            with patch.object(subprocess, "run", side_effect=timeout) as run:
                self.assertEqual(watch.main(), 124)
        run.assert_called_once()
        (failure,) = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual(
            failure,
            dict(
                version=1,
                event="inspect_failed",
                mission=1,
                code=124,
                reason="spool_timeout",
                action="check that spool responds, then run watch again",
            ),
        )

    def test_hung_spool_is_called_once_per_tick(self):
        extra = []
        for i in range(11):
            mission = self.root / f"mission-{i}.json"
            mission.write_bytes(self.mission.read_bytes())
            extra.extend(["--mission", mission])
        real = subprocess.run
        ticks = iter(range(13))
        calls = []

        def tick(_):
            next(ticks)
            calls.append(0)

        def run(argv, **kwargs):
            calls[-1] += 1
            if len(calls) <= 12:
                raise subprocess.TimeoutExpired(argv, 10)
            return real(argv, **kwargs)

        output = io.StringIO()
        with patch.object(sys, "argv", self.command(*extra)), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=tick)), patch.object(
                subprocess, "run", run
            ):
                with self.assertRaises(StopIteration):
                    watch.main()
        # One call per hung tick, then inspect and add for all 12 once Spool answers.
        self.assertEqual(calls, [1] * 12 + [24])
        events = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual(
            [(e["event"], e["mission"]) for e in events],
            [(name, i) for name in ("inspect_failed", "queued") for i in range(1, 13)],
        )

    def test_timeout_explains_automatic_retry(self):
        output = io.StringIO()
        timeout = subprocess.TimeoutExpired([str(self.controller), "queue", "inspect"], 10)
        ticks = iter(range(1))
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", SimpleNamespace(sleep=lambda _: next(ticks))), patch.object(
                subprocess, "run", side_effect=timeout
            ) as run:
                with self.assertRaises(StopIteration):
                    watch.main()
        run.assert_called_once()
        (failure,) = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual(
            failure,
            dict(
                version=1,
                event="inspect_failed",
                mission=1,
                code=124,
                reason="spool_timeout",
                action="check that spool responds; watch retries on the next tick",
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
            (errno.EINTR, StopIteration, ["inspect_failed", "duplicate"]),
            (errno.EBUSY, StopIteration, ["inspect_failed", "duplicate"]),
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

    @unittest.skipUnless(hasattr(errno, "ETXTBSY"), "executable busy error")
    def test_busy_spool_is_retried(self):
        real = subprocess.run
        attempts = 0

        def run(*args, **kwargs):
            nonlocal attempts
            attempts += 1
            if attempts == 1:
                raise OSError(errno.ETXTBSY, "PRIVATE")
            return real(*args, **kwargs)

        ticks = iter(range(2))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(subprocess, "run", run):
                with self.assertRaises(StopIteration):
                    watch.main()
        self.assertEqual(
            [json.loads(line)["event"] for line in output.getvalue().splitlines()],
            ["inspect_failed", "queued"],
        )
        self.assertEqual(self.calls.read_text().splitlines(), [
            f"inspect {self.mission.name}", f"add {self.mission.name}",
        ])

    def test_spool_start_permission_error_is_explained(self):
        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(output):
            with patch.object(subprocess, "run", side_effect=OSError(errno.EACCES, "PRIVATE")):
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

    def test_other_permanent_spool_start_errors_are_explained(self):
        # macOS reports 86 for a program built for another processor.
        for number in (errno.EPERM, 86):
            with self.subTest(number=number):
                with patch.object(sys, "argv", self.command("--once")), patch.object(
                    subprocess, "run", side_effect=OSError(number, "PRIVATE")
                ):
                    with self.assertRaises(watch.Refused) as raised:
                        watch.main()
                self.assertEqual(
                    raised.exception.fields,
                    dict(
                        reason="not_executable",
                        component="spool",
                        action=watch.REFUSALS["not_executable"],
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_spool_start_non_directory_error_is_explained(self):
        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(output):
            with patch.object(subprocess, "run", side_effect=OSError(errno.ENOTDIR, "PRIVATE")):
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

    def test_spool_path_drops_relative_command_directories(self):
        real = subprocess.run
        paths = []

        def run(*args, **kwargs):
            paths.append(kwargs["env"]["PATH"])
            return real(*args, **kwargs)

        path = os.pathsep.join(("relative", str(self.root), ""))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(output):
            with patch.object(watch.os, "defpath", path), patch.object(
                subprocess, "run", run
            ):
                self.assertEqual(watch.main(), 0)
        self.assertTrue(paths)
        for value in paths:
            self.assertEqual(value.split(os.pathsep), [str(self.root)])

    def test_queue_environment_is_built_once(self):
        splits = []

        class CountingDefpath(str):
            def split(self, sep):
                splits.append(sep)
                return super().split(sep)

        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(
            output
        ):
            with patch.object(watch.os, "defpath", CountingDefpath(str(self.root))):
                self.assertEqual(watch.main(), 0)
        self.assertEqual(len(splits), 1)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"]
        )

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

    def test_unwritable_output_is_explained_and_keeps_the_job(self):
        # Writing to a read-only descriptor fails every time, like a log on a full disk.
        with open(os.devnull, "rb") as unwritable:
            result = subprocess.run(
                [sys.executable, "-I", "-B", "-S", *self.command("--once")],
                stdout=unwritable,
                stderr=subprocess.PIPE,
                timeout=8,
                env={"WATCH_SECRET": "PRIVATE"},
            )
        self.assertEqual(
            (result.returncode, result.stderr.decode().strip()),
            (74, "watch: cannot write events: " + os.strerror(errno.EBADF)),
        )
        self.assertEqual([e["event"] for e in self.once()], ["duplicate"])

    def test_memory_error_at_startup_is_refused_without_a_traceback(self):
        output = io.StringIO()
        with patch.object(sys, "argv", self.command("--once")), contextlib.redirect_stdout(output):
            with patch.object(watch.hashlib, "sha256", side_effect=MemoryError("PRIVATE")):
                with self.assertRaises(SystemExit) as raised:
                    runpy.run_path(watch.__file__, run_name="__main__")
        self.assertEqual(raised.exception.code, 2)
        self.assertEqual(json.loads(output.getvalue()), dict(version=1, event="refused"))
        self.assertFalse(self.calls.exists())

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

    def test_hashing_a_changed_source_does_not_repeat_the_first_stat(self):
        pins = watch.Pins()
        mission = watch.Mission(self.mission, pins, {})
        self.source.write_text("changed")
        events = []
        real_stamp = watch.stamp
        real_open = os.open

        def stamp_counting(path):
            events.append("stamp")
            return real_stamp(path)

        def open_counting(path, flags, *args, **kwargs):
            events.append("open")
            return real_open(path, flags, *args, **kwargs)

        with patch.object(watch, "stamp", stamp_counting), patch.object(
            watch.os, "open", open_counting
        ):
            self.assertIsNotNone(mission.sample({}))
        self.assertEqual(events, ["stamp", "open", "stamp"])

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
        # 2 startup stamps + 30 on submit tick + 1 per idle tick across 100 idle ticks.
        self.assertEqual([c.args[0] for c in stat.call_args_list].count(self.source), 132)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"] * 15
        )

    def test_idle_polls_do_not_scan_unchanged_snapshot_digests(self):
        pins = watch.Pins()
        mission = watch.Mission(self.mission, pins, {})
        scans = 0

        class CountingMarks(list):
            def __iter__(self):
                nonlocal scans
                scans += 1
                return super().__iter__()

        marks = CountingMarks(mission.previous)
        mission.previous = mission.settled = marks
        with patch.object(mission, "sample", return_value=marks):
            for _ in range(100):
                self.assertEqual(
                    mission.poll(SimpleNamespace(once=False), pins, 1, {}),
                    (None, 0, None),
                )
        self.assertEqual(scans, 0)
        self.assertFalse(self.calls.exists())

    def test_missing_source_does_not_reread_the_others_every_tick(self):
        other = self.source.parent / "b"
        other.write_text("ok")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["a b", "b"])))
        mission = watch.Mission(self.mission, watch.Pins(), {})
        self.source.write_text("changed")
        other.unlink()
        with patch.object(watch, "fingerprint", wraps=watch.fingerprint) as read:
            for _ in range(100):
                self.assertIsNone(mission.sample({}))
        self.assertEqual(read.call_count, 1)

    def test_missions_sharing_a_missing_source_stat_it_once_per_tick(self):
        self.source.unlink()
        pins = watch.Pins()
        missions = [watch.Mission(self.mission, pins, {}) for _ in range(15)]
        with patch.object(watch, "stamp", wraps=watch.stamp) as stat:
            seen = {}
            for mission in missions:
                self.assertIsNone(mission.sample(seen))
        self.assertEqual(stat.call_count, 1)

    def test_missions_sharing_a_missing_source_stat_it_once_at_startup(self):
        self.source.unlink()
        pins = watch.Pins()
        seen = {}
        with patch.object(watch, "stamp", wraps=watch.stamp) as stat:
            for i in range(15):
                mission = self.root / f"mission-{i}.json"
                mission.write_bytes(self.mission.read_bytes())
                watch.Mission(mission, pins, seen)
        self.assertEqual(
            [c.args[0] for c in stat.call_args_list].count(self.source), 1
        )

    def test_shared_unreadable_source_is_read_once_per_tick(self):
        pins = watch.Pins()
        missions = [watch.Mission(self.mission, pins, {}) for _ in range(20)]
        self.source.write_text("changed")
        with patch.object(watch, "fingerprint", side_effect=PermissionError()) as read:
            for tick in range(2):
                seen = {}
                for mission in missions:
                    self.assertIsNone(mission.sample(seen))
                    self.assertEqual(mission.unstable_reason, "input_unreadable")
                self.assertEqual(read.call_count, tick + 1)
        seen = {}
        for mission in missions:
            self.assertIsNotNone(mission.sample(seen))
        self.assertFalse(self.calls.exists())

    def test_shared_source_saved_during_read_is_read_once_per_tick(self):
        pins = watch.Pins()
        missions = [watch.Mission(self.mission, pins, {}) for _ in range(20)]
        self.source.write_text("changed")
        real_open = os.open
        reads = []

        def save_during_read(path, flags):
            fd = real_open(path, flags)
            reads.append(path)
            with open(path, "a") as source:
                source.write("more")
            return fd

        with patch.object(watch.os, "open", save_during_read):
            for tick in range(2):
                seen = {}
                for mission in missions:
                    self.assertIsNone(mission.sample(seen))
                    self.assertEqual(mission.unstable_reason, "input_unstable")
                self.assertEqual(reads, [self.source] * (tick + 1))
        seen = {}
        for mission in missions:
            self.assertIsNotNone(mission.sample(seen))
        self.assertFalse(self.calls.exists())

    def test_missions_sharing_an_oversized_source_stat_it_once_per_tick(self):
        self.source.write_bytes(b"x" * (watch.MAX + 1))
        pins = watch.Pins()
        missions = [watch.Mission(self.mission, pins, {}) for _ in range(15)]
        with patch.object(watch, "stamp", wraps=watch.stamp) as stat:
            seen = {}
            for mission in missions:
                self.assertIsNone(mission.sample(seen))
                self.assertEqual(mission.unstable_reason, "input_too_large")
        self.assertEqual(stat.call_count, 1)

    def test_missions_sharing_a_hardlinked_source_stat_it_once_per_tick(self):
        os.link(self.source, self.root / "linked_source")
        pins = watch.Pins()
        missions = [watch.Mission(self.mission, pins, {}) for _ in range(15)]
        with patch.object(watch, "stamp", wraps=watch.stamp) as stat:
            seen = {}
            for mission in missions:
                self.assertIsNone(mission.sample(seen))
                self.assertEqual(mission.unstable_reason, "input_hardlinked")
        self.assertEqual(stat.call_count, 1)

    @unittest.skipUnless(os.name == "posix", "POSIX search permission")
    def test_missing_source_that_turns_unreadable_is_named(self):
        self.source.unlink()
        mission = watch.Mission(self.mission, watch.Pins(), {})
        self.source.parent.chmod(0o600)
        try:
            self.assertIsNone(mission.sample({}))
        finally:
            self.source.parent.chmod(0o700)
        self.assertEqual(mission.unstable_reason, "input_unreadable")

    def test_restored_source_reuses_the_missing_file_probe(self):
        self.source.unlink()
        mission = watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(mission.missing, self.source)
        self.source.write_text("restored")
        with patch.object(watch, "stamp", wraps=watch.stamp) as stat:
            self.assertIsNotNone(mission.sample({}))
        # The missing-file probe supplies the pre-read stamp; fingerprint checks after reading.
        self.assertEqual([c.args[0] for c in stat.call_args_list], [self.source] * 2)
        self.assertIsNone(mission.missing)

    def test_missions_sharing_a_restored_source_probe_it_once_per_tick(self):
        self.source.unlink()
        pins = watch.Pins()
        missions = [watch.Mission(self.mission, pins, {}) for _ in range(15)]
        self.source.write_text("restored")
        seen = {}
        with patch.object(watch, "stamp", wraps=watch.stamp) as stat:
            for mission in missions:
                self.assertIsNotNone(mission.sample(seen))
                self.assertIsNone(mission.missing)
        # One pre-read probe and one post-read check, shared across all missions.
        self.assertEqual(
            [call.args[0] for call in stat.call_args_list], [self.source] * 2
        )

    def test_missing_source_replaced_by_symlink_is_unstable(self):
        self.source.unlink()
        mission = watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(mission.unstable_reason, "input_missing")
        self.source.symlink_to(self.guard)
        self.assertIsNone(mission.sample({}))
        self.assertEqual(mission.unstable_reason, "input_unstable")
        self.assertFalse(self.calls.exists())

    def test_missing_source_does_not_restat_the_others_every_tick(self):
        other = self.source.parent / "b"
        other.write_text("ok")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["a b", "b"])))
        mission = watch.Mission(self.mission, watch.Pins(), {})
        other.unlink()
        with patch.object(watch, "stamp", wraps=watch.stamp) as stat:
            for _ in range(100):
                self.assertIsNone(mission.sample({}))
        self.assertEqual([c.args[0] for c in stat.call_args_list].count(self.source), 1)

    def test_idle_ticks_do_not_rehash_settled_sources(self):
        ticks = iter(range(1, 6))
        clock = SimpleNamespace(sleep=lambda _: next(ticks))
        output = io.StringIO()
        with patch.object(sys, "argv", self.command()), contextlib.redirect_stdout(output):
            with patch.object(watch, "time", clock), patch.object(
                watch.hashlib, "sha256", wraps=watch.hashlib.sha256
            ) as digest:
                with self.assertRaises(StopIteration):
                    watch.main()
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

    def test_existing_contained_inputs_are_resolved_once(self):
        real_resolve = Path.resolve
        paths = []

        def count(path, strict=False):
            paths.append(path)
            return real_resolve(path, strict=strict)

        with patch.object(Path, "resolve", count):
            watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(paths.count(self.source.parent), 1)
        self.assertEqual(paths.count(self.guard), 2)
        self.assertEqual(len(paths), 4)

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
        # 6 startup resolves. Every tick used to add 5: spool, pool, mission, guard and root.
        self.assertEqual(resolves, 6)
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
        self.assertEqual(resolves, 73)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()],
            ["queued"] * 50,
        )

    def test_shared_verify_files_are_not_resolved_for_every_mission(self):
        checks = []
        for i in range(10):
            name = f"v{i}.py"
            (self.root / name).write_text("ok")
            checks.append(name)
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, verify_files=checks)))
        verify_paths = {self.root / name for name in checks}
        real_resolve = Path.resolve
        resolutions = []

        def count(path, strict=False):
            if path in verify_paths:
                resolutions.append(path)
            return real_resolve(path, strict=strict)

        pins = watch.Pins()
        seen = {}
        with patch.object(Path, "resolve", count):
            watch.Mission(self.mission, pins, seen)
            for i in range(49):
                mission = self.root / f"shared-{i}.json"
                mission.write_bytes(self.mission.read_bytes())
                watch.Mission(mission, pins, seen)
        self.assertEqual(len(resolutions), 20)

    def test_duplicate_verify_paths_are_checked_once(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, verify_files=["guard.py"] * 100)))
        with patch.object(watch, "contained", wraps=watch.contained) as contained:
            mission = watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(
            [call.args[1] for call in contained.call_args_list if call.args[2] == "verify_file"],
            ["guard.py"],
        )
        self.assertIn(self.guard, mission.pin_keys)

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

    def test_verify_file_retargeted_after_containment_is_not_read(self):
        outside = self.root.parent / (self.root.name + "-outside")
        outside.write_text("PRIVATE")
        self.addCleanup(outside.unlink)
        link = self.root / "check.py"
        link.symlink_to(self.guard)
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, verify_files=["check.py"])))
        real_contained = watch.contained
        real_fingerprint = watch.fingerprint
        reads = []

        def swap(parent, name, kind, cache):
            result = real_contained(parent, name, kind, cache)
            if kind == "verify_file":
                link.unlink()
                link.symlink_to(outside)
            return result

        def record(path, *args):
            reads.append(path)
            return real_fingerprint(path, *args)

        with patch.object(watch, "contained", swap), patch.object(watch, "fingerprint", record):
            with self.assertRaises(ValueError):
                watch.Mission(self.mission, watch.Pins(), {})
        self.assertNotIn(outside, reads)
        self.assertFalse(self.calls.exists())

    def test_hardlinked_pool_cannot_reach_another_job(self):
        linked = self.root / ".spool" / "queue" / "jobs" / "other" / "pool.json"
        linked.parent.mkdir(parents=True)
        os.link(self.pool, linked)
        (refusal,) = self.once(code=2)
        self.assertEqual(
            refusal,
            dict(
                version=1,
                event="refused",
                reason="invalid",
                component="pool",
                action="use a pool file with a single link, then restart watch",
            ),
        )
        self.assertFalse(self.calls.exists())
        linked.unlink()
        pins = watch.Pins()
        pins.pin(self.pool, "pool")
        os.link(self.pool, linked)
        with self.assertRaises(watch.Refused) as raised:
            pins.check()
        self.assertEqual(raised.exception.fields["reason"], "trusted_input_changed")

    def test_verify_file_hardlink_is_rejected_before_reading(self):
        pins = watch.Pins()
        pins.pin(self.guard, "verify_file")
        outside = self.root.parent / (self.root.name + "-linked")
        os.link(self.guard, outside)
        self.addCleanup(outside.unlink)
        reads = []
        real_fingerprint = watch.fingerprint

        def record(path, *args):
            reads.append(path)
            return real_fingerprint(path, *args)

        with patch.object(watch, "fingerprint", record):
            with self.assertRaises(watch.Refused) as raised:
                pins.check()
        self.assertEqual(reads, [])
        self.assertEqual(raised.exception.fields["component"], "verify_file")

    def test_missing_reused_verify_file_is_named(self):
        pins = watch.Pins()
        pins.pin(self.pool, "pool")
        self.pool.unlink()
        with self.assertRaises(watch.Refused) as raised:
            pins.pin(self.pool, "verify_file", self.pool)
        self.assertEqual(
            raised.exception.fields,
            dict(
                reason="missing",
                component="verify_file",
                action="restore it or correct its path, then restart watch",
            ),
        )

    def test_reused_verify_pin_checks_links_without_changing_its_role(self):
        pins = watch.Pins()
        pins.pin(self.pool, "pool")
        link = self.root / "pool_link.json"
        os.link(self.pool, link)
        with self.assertRaises(watch.Refused) as raised:
            pins.pin(self.pool, "verify_file", self.pool)
        self.assertEqual(raised.exception.fields["reason"], "invalid")
        link.unlink()

        pins = watch.Pins()
        pins.pin(self.pool, "pool")
        pins.pin(self.pool, "verify_file", self.pool)
        self.assertEqual(pins.files[self.pool][3], "pool")
        os.link(self.pool, link)
        with self.assertRaises(watch.Refused) as raised:
            pins.check()
        self.assertEqual(raised.exception.fields["reason"], "trusted_input_changed")
        self.assertEqual(raised.exception.fields["component"], "pool")

    def test_verify_file_hardlink_cannot_reach_git_metadata(self):
        git = self.root / ".git"
        git.mkdir()
        secret = git / "config"
        secret.write_text("PRIVATE")
        os.link(secret, self.root / "check.py")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, verify_files=["check.py"])))
        (refusal,) = self.once(code=2)
        self.assertEqual(refusal["reason"], "invalid")
        self.assertEqual(refusal["component"], "mission")
        self.assertFalse(self.calls.exists())

    def test_hardlinked_verify_file_explains_the_next_step(self):
        os.link(self.guard, self.root / "guard_link.py")
        (refusal,) = self.once(code=2)
        self.assertEqual(
            refusal,
            dict(
                version=1,
                event="refused",
                reason="invalid",
                component="mission",
                action="use a verify file with a single link, then restart watch",
            ),
        )
        self.assertFalse(self.calls.exists())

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

    def test_full_file_table_does_not_refuse_a_touched_input(self):
        pins = watch.Pins()
        pins.pin(self.guard, "verify_file")
        info = self.guard.stat()
        os.utime(self.guard, ns=(info.st_atime_ns, info.st_mtime_ns + 2000000000))
        real_open = os.open
        full = iter([True, False])

        def open_once_full(path, flags):
            if next(full):
                raise OSError(errno.ENFILE, "PRIVATE")
            return real_open(path, flags)

        with patch.object(watch, "time") as clock:
            with patch.object(watch.os, "open", open_once_full):
                pins.check()
        clock.sleep.assert_called_once_with(1)

    def test_input_touched_while_rehashing_is_read_again(self):
        pins = watch.Pins()
        pins.pin(self.guard, "verify_file")
        info = self.guard.stat()

        def touch(seconds):
            os.utime(self.guard, ns=(info.st_atime_ns, info.st_mtime_ns + seconds * 10**9))

        touch(2)
        later = iter([4])
        real_open = os.open

        def open_then_touch(path, flags):
            fd = real_open(path, flags)
            for seconds in later:
                touch(seconds)
            return fd

        with patch.object(watch.os, "open", open_then_touch):
            pins.check()
        self.assertEqual(pins.files[self.guard][1], watch.stamp(self.guard))

    def test_touched_verify_file_is_not_statted_twice_before_rehashing(self):
        pins = watch.Pins()
        pins.pin(self.guard, "verify_file")
        info = self.guard.stat()
        os.utime(self.guard, ns=(info.st_atime_ns, info.st_mtime_ns + 2000000000))
        with patch.object(watch, "stamp", wraps=watch.stamp) as stat:
            pins.check()
        # 1 in unchanged() + 1 pre-read hardlink check + 1 post-read check in fingerprint().
        self.assertEqual([c.args[0] for c in stat.call_args_list].count(self.guard), 3)

    def test_unchanged_sources_recheck_parent_dirs(self):
        parts = [f"d{i}" for i in range(20)]
        nested = self.source.parent
        for part in parts:
            nested = nested / part
        nested.mkdir(parents=True)
        target = nested / "f"
        target.write_text("ok")
        name = "/".join(parts + ["f"])
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=[name])))
        mission = watch.Mission(self.mission, watch.Pins(), {})
        watched = set(mission.dirs)
        real_lstat = Path.lstat
        walks = 0

        def count(path):
            nonlocal walks
            if path in watched:
                walks += 1
            return real_lstat(path)

        with patch.object(Path, "lstat", count):
            self.assertIsNotNone(mission.sample({}))
        self.assertEqual(walks, len(watched))

    def test_shared_missing_source_directory_is_checked_once_per_tick(self):
        pkg = self.source.parent / "pkg"
        pkg.mkdir()
        target = pkg / "f"
        target.write_text("ok")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["pkg/f"])))
        pins = watch.Pins()
        missions = [watch.Mission(self.mission, pins, {}) for _ in range(20)]
        target.unlink()
        pkg.rmdir()
        real_lstat = Path.lstat
        checks = []

        def count(path):
            if path == pkg:
                checks.append(path)
            return real_lstat(path)

        with patch.object(Path, "lstat", count):
            seen = {}
            for mission in missions:
                self.assertIsNone(mission.sample(seen))
                self.assertEqual(mission.unstable_reason, "input_missing")
        self.assertEqual(len(checks), 1)
        pkg.mkdir()
        target.write_text("restored")
        seen = {}
        for mission in missions:
            self.assertIsNotNone(mission.sample(seen))

    def test_cached_source_parent_replaced_with_symlink_is_unstable(self):
        pkg = self.source.parent / "pkg"
        pkg.mkdir()
        target = pkg / "f"
        target.write_text("ok")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["pkg/f"])))
        mission = watch.Mission(self.mission, watch.Pins(), {})
        self.assertIsNotNone(mission.previous)
        before = watch.stamp(target)
        moved = self.source.parent / "moved"
        pkg.rename(moved)
        pkg.symlink_to(moved, target_is_directory=True)
        self.assertEqual(watch.stamp(target), before)
        with patch.object(watch, "fingerprint", wraps=watch.fingerprint) as read:
            self.assertIsNone(mission.sample({}))
        read.assert_not_called()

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

    def test_duplicate_source_names_are_validated_once(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["a b"] * 100)))
        with patch.object(watch, "PureWindowsPath", wraps=watch.PureWindowsPath) as parse:
            mission = watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(parse.call_count, 1)
        self.assertEqual(mission.sources, [self.source] * 100)

    def test_duplicate_mission_paths_are_encoded_once(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(
            json.dumps(dict(spec, files=["a b"] * 100, verify_files=["guard.py"] * 100))
        )
        with patch.object(watch.os, "fsencode", wraps=os.fsencode) as encode:
            mission = watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(
            [call.args[0] for call in encode.call_args_list],
            ["src", "a b", "guard.py"],
        )
        self.assertEqual(mission.sources, [self.source] * 100)
        self.assertIn(self.guard, mission.pin_keys)

    def test_duplicate_sources_look_up_the_sample_once(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["a b"] * 100)))
        mission = watch.Mission(self.mission, watch.Pins(), {})

        class CountingSeen(dict):
            def __init__(self):
                super().__init__()
                self.lookups = 0

            def get(self, key, default=None):
                self.lookups += 1
                return super().get(key, default)

        seen = CountingSeen()
        self.assertEqual(mission.sample(seen), mission.previous)
        self.assertEqual(seen.lookups, 1)

    def test_alternating_sources_look_up_each_sample_once(self):
        other = self.source.parent / "b"
        other.write_text("ok")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["a b", "b"] * 50)))
        mission = watch.Mission(self.mission, watch.Pins(), {})

        class CountingSeen(dict):
            def __init__(self):
                super().__init__()
                self.lookups = 0

            def get(self, key, default=None):
                self.lookups += 1
                return super().get(key, default)

        seen = CountingSeen()
        self.assertEqual(mission.sample(seen), mission.previous)
        self.assertEqual(seen.lookups, 2)
        self.assertEqual(len(mission.previous), 100)

    def test_duplicate_sources_construct_the_path_once(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["a b"] * 100)))
        real_join = Path.__truediv__
        joins = 0

        def count(path, name):
            nonlocal joins
            if path == self.source.parent and name == "a b":
                joins += 1
            return real_join(path, name)

        with patch.object(Path, "__truediv__", count):
            mission = watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(joins, 1)
        self.assertEqual(mission.sources, [self.source] * 100)
        self.assertEqual(len(mission.previous), 100)

    def test_duplicate_sources_walk_parent_chain_once(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["a b"] * 100)))
        real_parents = Path.parents
        walks = 0

        def count_parents(path):
            nonlocal walks
            if path == self.source:
                walks += 1
            return real_parents.fget(path)

        with patch.object(Path, "parents", property(count_parents)):
            mission = watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(walks, 1)
        self.assertEqual(mission.sources, [self.source] * 100)
        self.assertEqual(len(mission.previous), 100)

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

    def test_directory_access_error_explains_search_permissions(self):
        for follow in (True, False):
            with self.subTest(follow=follow):
                with patch.object(
                    watch.os, "stat" if follow else "lstat",
                    side_effect=PermissionError("PRIVATE"),
                ):
                    with self.assertRaises(watch.Refused) as raised:
                        watch.directory(self.source.parent, follow=follow)
                self.assertEqual(
                    raised.exception.fields,
                    dict(
                        reason="unreadable",
                        component="source_root",
                        action="restore source directory search permissions, then restart watch",
                    ),
                )

    @unittest.skipUnless(os.name == "posix", "POSIX search permission")
    def test_source_root_that_turns_unreadable_is_named(self):
        parent = self.root / "parent"
        (parent / "src").mkdir(parents=True)
        (parent / "src" / "a b").write_text("ok")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, root="parent/src")))
        pins = watch.Pins()
        watch.Mission(self.mission, pins, {})
        parent.chmod(0o000)
        try:
            with self.assertRaises(watch.Refused) as raised:
                pins.check()
        finally:
            parent.chmod(0o700)
        self.assertEqual(
            raised.exception.fields,
            dict(
                reason="unreadable",
                component="source_root",
                action="restore source directory search permissions, then restart watch",
            ),
        )
        pins.check()

    def test_second_mission_cannot_repin_a_replaced_source_root(self):
        second = self.root / "second.json"
        second.write_bytes(self.mission.read_bytes())
        pins = watch.Pins()
        watch.Mission(self.mission, pins, {})
        self.source.parent.rename(self.root / "moved")
        self.source.parent.mkdir()
        self.source.write_text("replacement")
        with self.assertRaises(watch.Refused) as raised:
            watch.Mission(second, pins, {})
        self.assertEqual(raised.exception.fields["reason"], "trusted_input_changed")
        self.assertEqual(raised.exception.fields["component"], "source_root")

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
        # 6 startup resolves; no Pins.check() (tick, after inspect, after add) or source resolves.
        self.assertEqual(resolves, 6)
        self.assertEqual(
            [json.loads(x)["event"] for x in output.getvalue().splitlines()], ["queued"]
        )
        outside = self.root / "outside"
        pkg.rename(outside)
        pkg.symlink_to(outside)
        self.assertEqual(self.once(code=1)[0]["event"], "unstable")

    def test_shared_source_with_multiple_links_is_unstable(self):
        pins = watch.Pins()
        mission = watch.Mission(self.mission, pins, {})
        mark, digest = mission.previous[0]
        linked = (*mark[:5], 2)
        self.assertIsNone(mission.sample({self.source: (linked, digest)}))

    def test_source_hardlink_cannot_reach_git_metadata(self):
        git = self.root / ".git"
        git.mkdir()
        secret = git / "config"
        secret.write_text("PRIVATE")
        self.source.unlink()
        os.link(secret, self.source)
        self.assertEqual(self.once(code=1)[0]["event"], "unstable")
        self.assertFalse(self.calls.exists())

    def test_hardlinked_source_explains_the_next_step(self):
        os.link(self.source, self.root / "linked_source")
        (unstable,) = self.once(code=1)
        self.assertEqual(
            unstable,
            dict(
                version=1,
                event="unstable",
                mission=1,
                code=1,
                reason="input_hardlinked",
                action="remove extra hard links to source files, then run watch again",
            ),
        )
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

    def test_source_folder_junction_is_not_followed(self):
        pkg = self.source.parent / "pkg"
        pkg.mkdir()
        (pkg / "f").write_text("PRIVATE")
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["pkg/f"])))
        real_lstat = Path.lstat

        def junction(path):
            info = real_lstat(path)
            if path == pkg:
                # Windows reports a directory that carries the mount point tag.
                return SimpleNamespace(st_mode=info.st_mode, st_reparse_tag=0xA0000003)
            return info

        with patch.object(Path, "lstat", junction), patch.object(
            watch, "fingerprint", wraps=watch.fingerprint
        ) as read:
            mission = watch.Mission(self.mission, watch.Pins(), {})
        self.assertIsNone(mission.previous)
        self.assertNotIn(pkg / "f", [call.args[0] for call in read.call_args_list])

    def test_source_root_symlink_race_during_sampling_is_rejected(self):
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "a b").write_text("PRIVATE")
        real_stamp = watch.stamp

        def swap(path):
            if path == self.source and not self.source.parent.is_symlink():
                self.source.parent.rename(self.root / "moved")
                self.source.parent.symlink_to(outside)
            return real_stamp(path)

        with patch.object(watch, "stamp", swap):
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

    def test_source_path_cannot_select_an_alternate_data_stream(self):
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, files=["pkg/file:secret"])))
        with patch.object(watch.Mission, "sample", return_value=[]) as sample:
            with self.assertRaises(watch.Refused) as raised:
                watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(raised.exception.fields["reason"], "invalid")
        self.assertEqual(raised.exception.fields["component"], "mission")
        sample.assert_not_called()
        self.assertFalse(self.calls.exists())

    @unittest.skipUnless(os.name == "posix", "colon-named file fixture")
    def test_existing_verify_file_with_stream_separator_is_rejected(self):
        check = self.root / "guard.py:secret"
        check.write_bytes(self.guard.read_bytes())
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, verify_files=[check.name])))
        (refusal,) = self.once(code=2)
        self.assertEqual(refusal["reason"], "invalid")
        self.assertEqual(refusal["component"], "mission")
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
            "a\ud800b",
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

    def test_windows_spellings_of_metadata_are_refused(self):
        spec = json.loads(self.mission.read_text())
        # Refused by name alone. Creating these folders would collide on Windows.
        for folder in (".git.", ".git ", ".spool. ", "GIT~1", "spool~1", "GIT~2", "spool~12"):
            name = folder + "/config"
            with self.subTest(folder=folder):
                self.mission.write_text(json.dumps(dict(spec, files=[name])))
                (refusal,) = self.once(code=2)
                self.assertEqual(refusal["reason"], "invalid")
                self.assertEqual(refusal["component"], "mission")
        self.assertFalse(self.calls.exists())

    @unittest.skipUnless(os.name == "posix", "these folders collide on Windows")
    def test_windows_spellings_cannot_disguise_root_or_verify_files(self):
        spec = json.loads(self.mission.read_text())
        for folder in (".git.", "GIT~1", ".spool ", "spool~1", "GIT~2", "spool~12"):
            name = folder + "/config"
            (self.root / folder).mkdir()
            (self.root / name).write_text("PRIVATE")
            for patch_spec in (dict(root=folder, files=["config"]), dict(verify_files=[name])):
                with self.subTest(patch_spec=patch_spec):
                    self.mission.write_text(json.dumps(dict(spec, **patch_spec)))
                    (refusal,) = self.once(code=2)
                    self.assertEqual(refusal["reason"], "invalid")
                    self.assertEqual(refusal["component"], "mission")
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

    def test_mission_inputs_cannot_reach_spool_metadata(self):
        spec = json.loads(self.mission.read_text())
        name = ".spool/queue/jobs/other/source/a b"
        source = self.root / name
        source.parent.mkdir(parents=True)
        source.write_text("PRIVATE")
        for patch_spec, action in (
            (
                dict(
                    root=".spool/queue/jobs/other/source",
                    files=["a b"],
                    writable=["a b"],
                ),
                "use a mission and its inputs outside .spool, then restart watch",
            ),
            (
                dict(root=".", files=[name], writable=[name]),
                "correct its JSON or version, then restart watch",
            ),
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
                        action=action,
                    ),
                )
        self.assertFalse(self.calls.exists())

    def test_unicode_spelling_of_spool_metadata_is_refused(self):
        spec = json.loads(self.mission.read_text())
        # APFS folds the long s to s, so this spelling opens .spool there.
        folder = ".\u017fpool/other"
        name = folder + "/a b"
        (self.root / folder).mkdir(parents=True)
        (self.root / name).write_text("PRIVATE")
        for patch_spec in (dict(root=folder), dict(root=".", files=[name])):
            with self.subTest(patch_spec=patch_spec):
                self.mission.write_text(json.dumps(dict(spec, **patch_spec)))
                (refusal,) = self.once(code=2)
                self.assertEqual(refusal["reason"], "invalid")
                self.assertEqual(refusal["component"], "mission")
        self.assertFalse(self.calls.exists())

    def test_ignorable_characters_cannot_disguise_metadata(self):
        spec = json.loads(self.mission.read_text())
        for folder in (".g\u200cit", ".sp\ufeffool"):
            name = folder + "/config"
            (self.root / folder).mkdir()
            (self.root / name).write_text("PRIVATE")
            for patch_spec in (
                dict(root=folder, files=["config"]),
                dict(root=".", files=[name]),
                dict(verify_files=[name]),
            ):
                with self.subTest(patch_spec=patch_spec):
                    self.mission.write_text(json.dumps(dict(spec, **patch_spec)))
                    (refusal,) = self.once(code=2)
                    self.assertEqual(refusal["reason"], "invalid")
                    self.assertEqual(refusal["component"], "mission")
        self.assertFalse(self.calls.exists())

    def test_symlinked_git_metadata_cannot_be_a_source_root(self):
        spec = json.loads(self.mission.read_text())
        gitdir = self.root / "gitdir"
        gitdir.mkdir()
        (gitdir / "config").write_text("PRIVATE")
        (self.root / ".git").symlink_to(gitdir)
        self.mission.write_text(
            json.dumps(dict(spec, root=".git", files=["config"]))
        )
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

    def test_missing_git_inputs_are_still_invalid(self):
        git = self.root / ".git"
        git.mkdir()
        (self.root / "link").symlink_to(git)
        spec = json.loads(self.mission.read_text())
        for patch_spec in (
            dict(root=".git/missing", files=["config"]),
            dict(verify_files=[".git/config"]),
            dict(verify_files=["link/config"]),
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
            self.assertEqual(self.once(code=2), [dict(
                version=1,
                event="refused",
                reason="invalid",
                component="mission",
                action="keep root and verify_files inside the mission directory, then restart watch",
            )])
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

    def test_fingerprint_rejects_new_hardlink_before_reading(self):
        real_open = os.open
        collected = bytearray()

        def link_before_open(path, flags):
            os.link(path, self.root / "linked")
            return real_open(path, flags)

        with patch.object(watch.os, "open", link_before_open):
            with self.assertRaises(ValueError):
                watch.fingerprint(self.source, collected)
        self.assertEqual(collected, b"")

    def test_fingerprint_closes_descriptor_if_fdopen_fails(self):
        descriptors = []

        def fail(fd, mode):
            descriptors.append(fd)
            raise OSError(errno.EMFILE, "PRIVATE")

        with patch.object(watch.os, "fdopen", fail):
            with self.assertRaises(OSError):
                watch.fingerprint(self.source)
        self.assertEqual(len(descriptors), 1)
        with self.assertRaises(OSError) as raised:
            os.fstat(descriptors[0])
        self.assertEqual(raised.exception.errno, errno.EBADF)

    def test_fingerprint_rejects_premature_eof(self):
        real_fdopen = os.fdopen

        class ShortStream:
            def __init__(self, stream):
                self.stream = stream

            def __enter__(self):
                self.stream.__enter__()
                return self

            def __exit__(self, *args):
                return self.stream.__exit__(*args)

            def read(self, size=-1):
                return b""

        with patch.object(
            watch.os, "fdopen", lambda fd, mode: ShortStream(real_fdopen(fd, mode))
        ):
            with self.assertRaises(ValueError):
                watch.fingerprint(self.source)

    def test_empty_fingerprints_do_not_read(self):
        self.source.write_bytes(b"")
        real_fdopen = os.fdopen
        reads = 0

        @contextlib.contextmanager
        def counting_stream(fd, mode):
            with real_fdopen(fd, mode) as stream:
                class CountingStream:
                    def read(self, size=-1):
                        nonlocal reads
                        reads += 1
                        return stream.read(size)

                yield CountingStream()

        with patch.object(watch.os, "fdopen", counting_stream):
            for _ in range(100):
                mark, digest = watch.fingerprint(self.source)
                self.assertEqual(mark[2], 0)
                self.assertEqual(digest, watch.hashlib.sha256(b"").digest())
        self.assertEqual(reads, 0)

    def test_fingerprint_counts_bytes_without_seeking(self):
        self.source.write_bytes(b"a" * (131072 * 3))
        real_fdopen = os.fdopen
        tells = 0

        class CountingStream:
            def __init__(self, stream):
                self._stream = stream

            def __enter__(self):
                self._stream.__enter__()
                return self

            def __exit__(self, *args):
                return self._stream.__exit__(*args)

            def read(self, size=-1):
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
        self.assertEqual(mark[2], 131072 * 3)
        self.assertEqual(len(digest), 32)

    def test_oversized_mission_is_rejected_without_reading(self):
        self.mission.write_bytes(b" " * (watch.MAX * 10))
        real_fdopen = os.fdopen
        read_bytes = 0

        @contextlib.contextmanager
        def counting_stream(fd, mode):
            with real_fdopen(fd, mode) as stream:
                class CountingStream:
                    def read(self, size=-1):
                        nonlocal read_bytes
                        block = stream.read(size)
                        read_bytes += len(block)
                        return block

                yield CountingStream()

        with patch.object(watch.os, "fdopen", counting_stream):
            with self.assertRaises(watch.Refused) as raised:
                watch.Mission(self.mission, watch.Pins(), {})
        self.assertEqual(raised.exception.fields["reason"], "invalid")
        self.assertEqual(raised.exception.fields["component"], "mission")
        self.assertEqual(
            raised.exception.fields["action"],
            "reduce the mission JSON to 2097152 bytes or fewer, then restart watch",
        )
        self.assertEqual(read_bytes, 0)
        self.assertFalse(self.calls.exists())

    def test_pinning_does_not_probe_a_regular_file_before_reading_it(self):
        real_is_file = Path.is_file
        probes = []

        def count(path):
            probes.append(path)
            return real_is_file(path)

        with patch.object(Path, "is_file", count):
            watch.Pins().pin(self.pool, "pool")
        self.assertEqual(probes, [])

    def test_mission_is_read_once_at_startup(self):
        mission_size = len(self.mission.read_bytes())
        mission = self.mission.resolve()
        real_open = os.open
        real_fdopen = os.fdopen
        watched = set()
        reads = []
        opens = 0

        def open_counting(path, flags, *args, **kwargs):
            nonlocal opens
            fd = real_open(path, flags, *args, **kwargs)
            if Path(path) == mission:
                opens += 1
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
        self.assertEqual(opens, 1)
        self.assertEqual(sum(reads), mission_size)

    def test_loaded_missions_release_collected_json(self):
        pins = watch.Pins()
        seen = {}
        missions = []
        for i in range(20):
            path = self.root / f"mission-{i}.json"
            path.write_bytes(self.mission.read_bytes())
            missions.append(watch.Mission(path, pins, seen))
        self.assertEqual(sum(len(raw) for raw in pins.contents.values()), 0)
        self.assertEqual(len(missions), 20)
        for mission in missions:
            self.assertEqual(mission.sources, [self.source])
            self.assertIsNotNone(mission.previous)
        pins.check()

    def test_mission_already_pinned_as_verify_file_is_still_loaded(self):
        second = self.root / "second.json"
        second.write_bytes(self.mission.read_bytes())
        spec = json.loads(self.mission.read_text())
        self.mission.write_text(json.dumps(dict(spec, verify_files=["guard.py", "second.json"])))
        events = self.once("--mission", second)
        self.assertEqual([e["event"] for e in events], ["queued", "queued"])

    def test_oversized_reused_mission_is_rejected_without_reading(self):
        self.mission.write_bytes(b" " * (watch.MAX + 1))
        pins = watch.Pins()
        pins.pin(self.mission, "verify_file")
        with patch.object(watch.os, "fdopen") as opened:
            with self.assertRaises(watch.Refused) as raised:
                watch.Mission(self.mission, pins, {})
        opened.assert_not_called()
        self.assertEqual(
            raised.exception.fields,
            dict(
                reason="invalid",
                component="mission",
                action="reduce the mission JSON to 2097152 bytes or fewer, then restart watch",
            ),
        )
        self.assertFalse(self.calls.exists())

    def test_reused_mission_open_retries_a_full_file_table(self):
        pins = watch.Pins()
        pins.pin(self.mission, "verify_file")
        real_open = os.open
        full = iter([True, False])

        def open_once_full(path, flags):
            if Path(path) == self.mission.resolve() and next(full):
                raise OSError(errno.ENFILE, "PRIVATE")
            return real_open(path, flags)

        with patch.object(watch, "time") as clock:
            with patch.object(watch.os, "open", open_once_full):
                mission = watch.Mission(self.mission, pins, {})
        clock.sleep.assert_called_once_with(1)
        self.assertEqual(mission.sources, [self.source])

    def test_reused_mission_closes_descriptor_if_fdopen_fails(self):
        pins = watch.Pins()
        pins.pin(self.mission, "verify_file")
        descriptors = []

        def fail(fd, mode):
            descriptors.append(fd)
            raise OSError(errno.EMFILE, "PRIVATE")

        with patch.object(watch.os, "fdopen", fail):
            with self.assertRaises(watch.Refused):
                watch.Mission(self.mission, pins, {})
        self.assertEqual(len(descriptors), 1)
        with self.assertRaises(OSError) as raised:
            os.fstat(descriptors[0])
        self.assertEqual(raised.exception.errno, errno.EBADF)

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
                with self.assertRaises(watch.Refused) as raised:
                    watch.main()
        self.assertEqual(
            raised.exception.fields,
            dict(
                reason="trusted_input_changed",
                component="mission",
                action="review or revert the change, then restart watch",
            ),
        )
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


if __name__ == "__main__":
    unittest.main()
