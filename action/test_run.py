"""The action helper: checksums, inputs, cache keys, summaries. No network."""

import hashlib
import io
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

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
    def planned(self, room, **told):
        """What the step `plan` tells the steps after it."""
        out = Path(room) / "out"
        out.write_text("")
        told = dict(dict(RUNNER_TEMP=room, GITHUB_OUTPUT=str(out), INSTALLED_TAG="v0.1.10", REPOSITORY="me/site", SHA="abc",
                         EVENT_NAME="pull_request", HEAD_REPO="me/site", JOB="test", MATRIX="null"), **told)
        with patch.dict(os.environ, told):
            run.cmd_plan()
        text = out.read_text()
        said = dict(line.split("=", 1) for line in text.splitlines() if "=" in line)
        return said["cache-key"], text.split("restore-keys<<EOF\n")[1].split("\nEOF")[0].splitlines(), said["fork"]

    def test_a_fork_reads_what_this_repository_saved_and_nothing_of_its_own(self):
        with tempfile.TemporaryDirectory() as room:
            own, fork = self.planned(room), self.planned(room, HEAD_REPO="other/site")
        self.assertEqual((own[2], fork[2]), ("false", "true"))
        # Forks once saved under names with their own word in it. Nobody reads those any more.
        for name in [own[0], *own[1], *fork[1]]:
            self.assertTrue(name.startswith("spool-passed-trusted-"), name)
        text = Path(__file__).resolve().parents[1].joinpath("action.yml").read_text(encoding="utf-8")
        save = text[:text.index("actions/cache/save@")].splitlines()[-2]
        self.assertIn("steps.plan.outputs.fork != 'true'", save)
        # The workflow of this project does the same by hand.
        text = Path(__file__).resolve().parents[1].joinpath(".github/workflows/ci.yml").read_text(encoding="utf-8")
        for before in text[:text.index("\n  interface:")].split("actions/cache/save@")[:-1]:
            save = before.splitlines()[-2]
            self.assertTrue("github.event_name == 'push'" in save or "head.repo.full_name == github.repository)" in save, save)

    def test_jobs_of_a_matrix_and_other_images_share_no_memory(self):
        with tempfile.TemporaryDirectory() as room:
            keys = [self.planned(room, **told) for told in (
                {}, dict(JOB="other"), dict(MATRIX='{\n  "python": "3.11"\n}'), dict(MATRIX='{\n  "python": "3.13"\n}'), dict(ImageOS="ubuntu24"))]
            again = self.planned(room, MATRIX='{\n  "python": "3.11"\n}', SHA="def", ATTEMPT="2")
        self.assertEqual(len({key for key, _, _ in keys}), 5)
        for key, restore, _ in keys:
            self.assertEqual([other for other, _, _ in keys if any(other.startswith(name) for name in restore)], [key])
        # The next commit of the same job goes on from it.
        self.assertTrue(any(keys[2][0].startswith(name) for name in again[1]))

    def test_fork_pull_request_is_detected_from_the_head_repository(self):
        self.assertTrue(run.fork_pr("pull_request", "other/spool", "ashlrai/spool"))
        self.assertTrue(run.fork_pr("pull_request_target", "other/spool", "ashlrai/spool"))
        self.assertFalse(run.fork_pr("pull_request", "ashlrai/spool", "ashlrai/spool"))
        self.assertFalse(run.fork_pr("push", "other/spool", "ashlrai/spool"))
        self.assertFalse(run.fork_pr("pull_request", "", "ashlrai/spool"))

    def test_part_only_and_except_change_the_key(self):
        a, _ = run.cache_keys("Linux", "X64", "", "", "", "v0.1.10", "abc", "1")
        b, _ = run.cache_keys("Linux", "X64", "1/2", "", "", "v0.1.10", "abc", "1")
        c, _ = run.cache_keys("Linux", "X64", "", "hello", "", "v0.1.10", "abc", "1")
        d, _ = run.cache_keys("Linux", "X64", "", "", "other", "v0.1.10", "abc", "1")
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

    def test_summary_names_what_passed_only_on_the_second_try(self):
        text = run.summary_of({"ran": 1, "known": 0, "failed": [], "unsteady": [{"id": "race", "end": "FAIL: test_race"}]}, 1)
        self.assertIn("passed on the second try:\n\n### race\n\n    FAIL: test_race", text)

    def test_summary_stays_below_what_github_takes(self):
        long = {"id": "bundle", "end": "error: " + "x" * 3_000_000}
        text = run.summary_of({"ran": 1, "known": 0, "failed": [long]}, 1)
        self.assertIn("error: xxx", text)
        self.assertLess(len(text), 3000)
        many = [{"id": f"c{n}", "end": "\n".join(["é" * 900] * 40)} for n in range(100)]
        text = run.summary_of({"ran": 100, "known": 0, "failed": many}, 1)
        self.assertLess(len(text.encode()), 1 << 20)
        self.assertIn("### c99", text)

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

    def test_only_these_inputs(self):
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
        self.assertEqual(found, ["part", "only", "except", "since", "version"])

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
                return Mock(stdout=io.StringIO(json.dumps({"passed": True}) + "\n"), stderr=io.StringIO(), wait=lambda: 0)

            with patch.object(run, "os", OnWindows()), patch.object(run.subprocess, "Popen", start), \
                    patch.dict(os.environ, RUNNER_TEMP=room):
                code, report, _, _ = run.run_check("spool.exe", "", "", "")
        self.assertEqual((code, report), (0, {"passed": True}))
        self.assertEqual([(argv[:2], env, seen) for argv, env, seen in begun], [(["spool.exe", "check"], None, path)])


    def said(self, script, **told):
        """What the step `check` prints, with a stand-in for Spool."""
        with tempfile.TemporaryDirectory() as room:
            program = Path(room, "spool")
            program.write_text(f"#!{sys.executable}\n{script}")
            program.chmod(0o755)
            return subprocess.run(
                [sys.executable, run.__file__, "check"], capture_output=True, text=True,
                env={**{k: v for k, v in os.environ.items() if not k.startswith("INPUT_")}, "SPOOL": str(program), "RUNNER_TEMP": room, **told})

    @unittest.skipIf(os.name == "nt", "the stand-in is a script")
    def test_the_log_ends_with_the_reason_of_each_failure(self):
        report = {"failed": [{"id": "quick", "end": "::set-env name=A::b\nerror: the reason"}]}
        done = self.said(f"import sys; print('✗ quick', file=sys.stderr); print({json.dumps(report)!r}); sys.exit(1)")
        self.assertEqual((done.returncode, done.stderr), (1, "✗ quick\n"))
        first, *lines, last = done.stdout.strip().splitlines()
        self.assertIn("  error: the reason", lines)
        # No line of a check is a command to GitHub.
        self.assertEqual(first.replace("::stop-commands::", "::") + "::", last)
        self.assertGreater(len(last), 30)

    @unittest.skipIf(os.name == "nt", "the stand-in is a script")
    def test_the_log_shows_each_check_as_it_ends(self):
        with tempfile.TemporaryDirectory() as room:
            script = f"""
import os, sys, time
print("✓ first", file=sys.stderr, flush=True)
until = time.monotonic() + 20
while not os.path.exists({room!r} + "/seen") and time.monotonic() < until:
    time.sleep(0.01)
print('{{"failed": []}}' if os.path.exists({room!r} + "/seen") else "nobody saw it")
"""
            program = Path(room, "spool")
            program.write_text(f"#!{sys.executable}\n{script}")
            program.chmod(0o755)
            step = subprocess.Popen([sys.executable, run.__file__, "check"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                    env={**os.environ, "SPOOL": str(program), "RUNNER_TEMP": room})
            self.assertEqual(step.stderr.readline(), "✓ first\n")
            Path(room, "seen").touch()
            out, _ = step.communicate(timeout=30)
        self.assertEqual((step.returncode, out), (0, ""))

    @unittest.skipIf(os.name == "nt", "the stand-in is a script")
    def test_since_goes_on_to_spool_and_is_one_name(self):
        done = self.said("import sys; print(sys.argv[1:])", INPUT_SINCE="HEAD^1")
        self.assertIn("'--since', 'HEAD^1'", done.stdout)
        for bad in ("--write", "HEAD^1 --write"):
            done = self.said("print('it ran')", INPUT_SINCE=bad)
            self.assertEqual((done.returncode, done.stdout), (1, ""))
            self.assertIn("Write since as", done.stderr)

    @unittest.skipIf(os.name == "nt", "folders there have no such owner")
    def test_git_trusts_the_checkout_of_another_user_for_this_step(self):
        with tempfile.TemporaryDirectory() as room:
            place = Path(room, 'a "b" c')
            place.mkdir()
            Path(room, ".gitconfig").write_text("[user]\n\tname = Op\n")
            told = dict(HOME=room, XDG_CONFIG_HOME="", GIT_CONFIG_GLOBAL="")
            with patch.dict(os.environ, told):
                self.assertIsNone(run.trusting(str(place), room))
                with patch.object(run.os, "geteuid", return_value=os.geteuid() + 1):
                    env = run.trusting(str(place), room)
            env.pop("XDG_CONFIG_HOME")
            asked = lambda name: subprocess.run(["git", "config", "--global", "--includes", "--get-all", name], env=env, cwd=room, capture_output=True, text=True).stdout
            self.assertEqual((asked("safe.directory"), asked("user.name")), (f"{place}\n", "Op\n"))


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
