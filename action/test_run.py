"""The action helper: checksums, inputs, cache keys, summaries. No network."""

import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import run


def sha(data):
    return hashlib.sha256(data).hexdigest()


def fake_cli(folder, target, tag="v0.1.10", body=None):
    """A release folder with one command line that prints its version."""
    folder = Path(folder)
    ending = ".exe" if "windows" in target else ""
    name = f"spool-{tag}-{target}{ending}"
    data = body if body is not None else b"#!/usr/bin/env python3\nprint('spool 0.1.10')\n"
    sums = f"{sha(data)}  {name}\n"
    for base in (folder / "latest" / "download", folder / "download" / tag):
        base.mkdir(parents=True, exist_ok=True)
        (base / name).write_bytes(data)
        (base / "SHA256SUMS").write_text(sums, encoding="ascii")
        (base / name).chmod((base / name).stat().st_mode | stat.S_IEXEC)
    return name, data, sums


class InputTests(unittest.TestCase):
    def test_empty_inputs_are_the_newest_release_and_every_check(self):
        self.assertEqual(run.validate("", "", "", ""), ("", "", "", ""))

    def test_version_accepts_with_or_without_v(self):
        self.assertEqual(run.tag_of("0.1.10"), "v0.1.10")
        self.assertEqual(run.tag_of("v0.1.10"), "v0.1.10")

    def test_version_rejects_a_path(self):
        with self.assertRaises(run.ActionError):
            run.tag_of("../v0.1.10")
        with self.assertRaises(run.ActionError):
            run.tag_of("latest")

    def test_part_must_be_a_share(self):
        self.assertEqual(run.share_of("2/3"), "2/3")
        for wrong in ("2", "0/3", "4/3", "2/0", "a/b", "2/3/4"):
            with self.assertRaises(run.ActionError):
                run.share_of(wrong)

    def test_only_and_except_cannot_be_used_together(self):
        with self.assertRaises(run.ActionError):
            run.validate("", "hello", "other", "")

    def test_only_rejects_a_newline(self):
        with self.assertRaises(run.ActionError):
            run.names_of("hello\nother", "only")


class PlatformTests(unittest.TestCase):
    def test_each_runner_has_a_release_file(self):
        cases = [
            ("Linux", "x86_64", "x86_64-unknown-linux-gnu"),
            ("Linux", "aarch64", "aarch64-unknown-linux-gnu"),
            ("Darwin", "arm64", "aarch64-apple-darwin"),
            ("Darwin", "x86_64", "x86_64-apple-darwin"),
            ("Windows", "AMD64", "x86_64-pc-windows-msvc"),
            ("Windows", "ARM64", "aarch64-pc-windows-msvc"),
        ]
        for system, machine, target in cases:
            self.assertEqual(run.system_of(system, machine), target)

    def test_unknown_system_stops(self):
        with self.assertRaises(run.ActionError):
            run.system_of("FreeBSD", "x86_64")

    def test_windows_file_ends_with_exe(self):
        self.assertTrue(run.binary_name("v0.1.10", "x86_64-pc-windows-msvc").endswith(".exe"))
        self.assertFalse(run.binary_name("v0.1.10", "x86_64-unknown-linux-gnu").endswith(".exe"))


class ChecksumTests(unittest.TestCase):
    def setUp(self):
        self.room = tempfile.TemporaryDirectory()
        self.addCleanup(self.room.cleanup)
        self.root = Path(self.room.name)

    def test_matching_checksum_is_accepted(self):
        path = self.root / "file"
        path.write_bytes(b"abc")
        sums = f"{sha(b'abc')}  spool-v0.1.10-x86_64-unknown-linux-gnu\n"
        self.assertEqual(run.verify(path, sums, "spool-v0.1.10-x86_64-unknown-linux-gnu"), sha(b"abc"))

    def test_wrong_checksum_is_rejected(self):
        path = self.root / "file"
        path.write_bytes(b"abc")
        sums = f"{sha(b'other')}  spool-v0.1.10-x86_64-unknown-linux-gnu\n"
        with self.assertRaises(run.ActionError) as raised:
            run.verify(path, sums, "spool-v0.1.10-x86_64-unknown-linux-gnu")
        self.assertIn("checksum", str(raised.exception))

    def test_missing_name_is_rejected(self):
        with self.assertRaises(run.ActionError):
            run.checksum_of("00  other\n", "spool")

    def test_star_before_the_name_still_matches(self):
        digest = sha(b"abc")
        self.assertEqual(run.checksum_of(f"{digest} *file\n", "file"), digest)


class InstallTests(unittest.TestCase):
    def setUp(self):
        self.room = tempfile.TemporaryDirectory()
        self.addCleanup(self.room.cleanup)
        self.root = Path(self.room.name)
        self.releases = self.root / "releases"
        self.target = run.system_of()
        fake_cli(self.releases, self.target)
        self.env = patch.dict(os.environ, {"SPOOL_RELEASES": self.releases.as_uri()})
        self.env.start()
        self.addCleanup(self.env.stop)

    def test_install_newest_release_and_check_the_checksum(self):
        dest = self.root / "bin"
        program, tag, version = run.install(self.root / "dl", dest)
        self.assertEqual(tag, "v0.1.10")
        self.assertTrue(program.is_file())
        self.assertIn("0.1.10", version)

    def test_install_named_version(self):
        dest = self.root / "bin"
        _, tag, _ = run.install(self.root / "dl", dest, "0.1.10")
        self.assertEqual(tag, "v0.1.10")

    def test_install_refuses_a_file_that_does_not_match(self):
        name = run.binary_name("v0.1.10", self.target)
        bad = self.releases / "download" / "v0.1.10" / name
        bad.write_bytes(b"#!/usr/bin/env python3\nprint('no')\n")
        dest = self.root / "bin"
        with self.assertRaises(run.ActionError) as raised:
            run.install(self.root / "dl", dest, "v0.1.10")
        self.assertIn("checksum", str(raised.exception))
        self.assertFalse((dest / "spool").exists() or (dest / "spool.exe").exists())

    def test_install_refuses_when_the_release_has_no_file_for_this_system(self):
        sums = self.releases / "latest" / "download" / "SHA256SUMS"
        sums.write_text(f"{sha(b'x')}  spool-v0.1.10-other\n", encoding="ascii")
        with self.assertRaises(run.ActionError):
            run.install(self.root / "dl", self.root / "bin")


class CacheTests(unittest.TestCase):
    def keys(self, fork):
        return run.cache_keys(
            fork, "Linux", "X64", "1/2", "hello", "", "v0.1.10", "abc", "1"
        )

    def test_trusted_restore_keys_never_include_the_fork_prefix(self):
        key, restore = self.keys(False)
        self.assertTrue(key.startswith("spool-passed-trusted-"))
        self.assertTrue(all(item.startswith("spool-passed-trusted-") for item in restore))
        self.assertFalse(any("fork" in item for item in restore))

    def test_fork_saves_under_its_own_prefix_and_may_restore_trusted(self):
        key, restore = self.keys(True)
        self.assertTrue(key.startswith("spool-passed-fork-"))
        self.assertTrue(any(item.startswith("spool-passed-fork-") for item in restore))
        self.assertTrue(any(item.startswith("spool-passed-trusted-") for item in restore))

    def test_fork_pull_request_is_detected_from_the_head_repository(self):
        self.assertTrue(run.fork_pr("pull_request", "other/spool", "ashlrai/spool"))
        self.assertTrue(run.fork_pr("pull_request_target", "other/spool", "ashlrai/spool"))
        self.assertFalse(run.fork_pr("pull_request", "ashlrai/spool", "ashlrai/spool"))
        self.assertFalse(run.fork_pr("push", "other/spool", "ashlrai/spool"))
        self.assertFalse(run.fork_pr("pull_request", "", "ashlrai/spool"))

    def test_part_only_and_except_change_the_key(self):
        a, _ = run.cache_keys(False, "Linux", "X64", "", "", "", "v0.1.10", "abc", "1")
        b, _ = run.cache_keys(False, "Linux", "X64", "1/2", "", "", "v0.1.10", "abc", "1")
        c, _ = run.cache_keys(False, "Linux", "X64", "", "hello", "", "v0.1.10", "abc", "1")
        d, _ = run.cache_keys(False, "Linux", "X64", "", "", "other", "v0.1.10", "abc", "1")
        self.assertEqual(len({a, b, c, d}), 4)


class SummaryTests(unittest.TestCase):
    def test_summary_names_what_ran_what_was_known_and_measured_seconds(self):
        text = run.summary_of({"ran": 2, "known": 1, "seconds": 1.5, "failed": []}, 9)
        self.assertIn("Ran 2. Already known: 1.", text)
        self.assertIn("1.5 s.", text)
        self.assertNotIn("9", text)
        self.assertNotIn("saved", text)

    def test_summary_includes_the_end_of_a_failed_log(self):
        text = run.summary_of(
            {
                "ran": 1,
                "known": 0,
                "seconds": 0.2,
                "failed": [{"id": "hello", "end": "AssertionError: no"}],
            },
            0.2,
        )
        self.assertIn("### hello", text)
        self.assertIn("AssertionError: no", text)

    def test_summary_reads_the_log_when_the_end_is_empty(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        log = Path(room.name) / "hello.log"
        log.write_text("first\nlast line\n", encoding="utf-8")
        text = run.summary_of(
            {"ran": 1, "known": 0, "seconds": 0.2, "failed": [{"id": "hello", "end": "", "log": str(log)}]},
            0.2,
        )
        self.assertIn("last line", text)

    def test_summary_does_not_invent_seconds(self):
        text = run.summary_of({"ran": 0, "known": 2, "failed": []}, None)
        self.assertIn("Already known: 2.", text)
        self.assertNotIn(" s.", text)
        text = run.summary_of(None, None, "no checks.json")
        self.assertIn("did not finish", text)
        self.assertNotIn(" s.", text)
        self.assertIn("no checks.json", text)

    def test_summary_ignores_a_boolean_pretending_to_be_seconds(self):
        text = run.summary_of({"ran": 1, "known": 0, "seconds": True, "failed": []}, None)
        self.assertNotIn(" s.", text)

    def test_parse_report_reads_json_after_the_progress_lines(self):
        report = run.parse_report('✓ hello 0.1 s\n{"ran":1,"known":0,"seconds":0.1,"failed":[]}\n')
        self.assertEqual(report["ran"], 1)


class ActionFileTests(unittest.TestCase):
    def setUp(self):
        self.text = Path(__file__).resolve().parents[1].joinpath("action.yml").read_text(encoding="utf-8")

    def test_only_the_four_inputs(self):
        found = []
        in_inputs = False
        for line in self.text.splitlines():
            if line == "inputs:":
                in_inputs = True
                continue
            if in_inputs:
                if line and not line.startswith(" "):
                    break
                if line.startswith("  ") and not line.startswith("    ") and line.endswith(":"):
                    found.append(line.strip()[:-1])
        self.assertEqual(found, ["part", "only", "except", "version"])

    def test_cache_is_saved_after_a_failure_too(self):
        self.assertIn("actions/cache/save@", self.text)
        self.assertIn("if: always() && steps.plan.outcome == 'success'", self.text)
        self.assertIn("continue-on-error: true", self.text)

    def test_restore_happens_before_the_check(self):
        restore = self.text.index("actions/cache/restore@")
        check = self.text.index("action/run.py\" check")
        save = self.text.index("actions/cache/save@")
        self.assertLess(restore, check)
        self.assertLess(check, save)


class OnWindows:
    """`os`, as a computer with Windows has it."""
    name = "nt"

    def __getattr__(self, name):
        return getattr(os, name)


class CheckTests(unittest.TestCase):
    def test_the_check_is_all_that_starts_on_windows_too(self):
        with tempfile.TemporaryDirectory() as room:
            begun, path = [], os.environ["PATH"]

            def start(argv, **options):
                begun.append((argv, options.get("env"), os.environ["PATH"]))
                return subprocess.CompletedProcess(argv, 0, json.dumps({"passed": True}) + "\n", "")

            with patch.object(run, "os", OnWindows()), patch.object(run.subprocess, "run", start), \
                    patch.dict(os.environ, RUNNER_TEMP=room):
                code, report, _, _ = run.run_check("spool.exe", "", "", "")
        self.assertEqual((code, report), (0, {"passed": True}))
        self.assertEqual([(argv[:2], env, seen) for argv, env, seen in begun], [(["spool.exe", "check"], None, path)])


class ExampleWorkflowTests(unittest.TestCase):
    def test_the_example_repository_leaves_out_the_nested_checkout(self):
        text = Path(__file__).resolve().parents[1].joinpath(".github/workflows/example.yml").read_text(encoding="utf-8")
        self.assertIn("printf 'spool/\\n' > .gitignore", text)
        self.assertIn("git add .gitignore checks.json hello.py test_hello.py other.py test_other.py", text)


class CommandTests(unittest.TestCase):
    def test_check_args_pass_only_the_inputs_that_are_set(self):
        memory = Path("/tmp/memory")
        self.assertEqual(
            run.check_args("", "", "", memory),
            ["check", "--json", "--memory", str(memory)],
        )
        self.assertEqual(
            run.check_args("2/3", "hello,other", "", memory),
            ["check", "--json", "--memory", str(memory), "--part", "2/3", "--only", "hello,other"],
        )
        self.assertEqual(
            run.check_args("", "", "hello", memory)[-2:],
            ["--except", "hello"],
        )


if __name__ == "__main__":
    unittest.main()
