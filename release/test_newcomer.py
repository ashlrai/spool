"""What a new person meets, and what the one issue about it says. Nothing here reaches GitHub."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import re
import signal
import sys
import tempfile
import unittest
from unittest.mock import patch
from urllib.parse import parse_qs, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))
import newcomer  # noqa: E402

LINK = "https://github.com/ashlrai/spool/actions/runs/7"
FEDORA, DEBIAN = "Fedora on Arm", "Debian 12 on x64"
# Stands in for Spool. The test changes one word to break one thing.
PROGRAM = """#!/bin/sh
case "$1" in
  --version) echo "spool 9.8.7" ;;
  up) [ -z "$GH_TOKEN" ] && echo '{"status":"verified","promoted":true}' ;;
esac
"""

APP = f'{{ mkdir -p {os.path.dirname(newcomer.MAC)}; cp "$PROGRAM" {newcomer.MAC}; }}'


def results(**failed):
    """Everything works but for what is named, by the first word of a system."""
    return [{"system": s, "failed": failed.get(s.split()[0], {})} for s in newcomer.SYSTEMS]


class IssueTests(unittest.TestCase):
    def decide(self, rows, *issues):
        return newcomer.decide(newcomer.trouble(rows), issues, LINK)

    def test_one_issue_is_opened_extended_only_by_news_and_closed(self):
        self.assertEqual(self.decide(results()), [])
        bad = results(Fedora={"demo": "no Python"})
        ((method, route, issue),) = self.decide(bad)
        self.assertEqual((method, route, issue["title"]), ("POST", "issues", newcomer.TITLE))
        for part in (FEDORA, newcomer.STEPS["demo"], "    no Python", LINK):
            self.assertIn(part, issue["body"])
        self.assertNotIn(DEBIAN, issue["body"])
        said = [issue["body"]]
        # The same trouble is no news, also when its log reads differently.
        self.assertEqual(self.decide(results(Fedora={"demo": "still no Python"}), (3, said)), [])
        worse = results(Fedora={"demo": "no Python"}, Debian={"install": "no curl"})
        ((method, route, comment),) = self.decide(worse, (3, said))
        self.assertEqual((method, route), ("POST", "issues/3/comments"))
        self.assertIn(DEBIAN, comment["body"])
        said += ["Someone looks into it.", comment["body"]]
        self.assertEqual(self.decide(worse, (3, said)), [])
        self.assertEqual(self.decide(bad, (3, said))[0][1], "issues/3/comments")
        done, closed = self.decide(results(), (3, said))
        self.assertEqual(done[:2], ("POST", "issues/3/comments"))
        self.assertEqual(closed, ("PATCH", "issues/3", {"state": "closed", "state_reason": "completed"}))
        # Still open or open again, the same trouble is news after that.
        said.append(done[2]["body"])
        ((method, route, comment),) = self.decide(worse, (3, said))
        self.assertEqual((method, route), ("POST", "issues/3/comments"))
        self.assertIn(DEBIAN, comment["body"])

    def test_extra_issues_are_closed_while_the_first_one_reports_a_failure(self):
        bad = results(Fedora={"demo": "no Python"})
        ((_, _, issue),) = self.decide(bad)
        said = [issue["body"]]
        calls = self.decide(bad, (3, said), (4, said))
        self.assertEqual(calls, [("PATCH", "issues/4", {"state": "closed", "state_reason": "duplicate"})])

    def test_an_issue_about_something_else_is_left_alone(self):
        other = (2, ["A release failed.", "    <!-- newcomer {} -->"])
        self.assertEqual(self.decide(results(), other), [])
        self.assertEqual(self.decide(results(Fedora={"demo": ""}), other)[0][1], "issues")

    def test_a_state_line_ending_with_crlf_is_still_recognized(self):
        bad = results(Fedora={"demo": "no Python"})
        ((_, _, issue),) = self.decide(bad)
        crlf = issue["body"].replace("\n", "\r\n")
        self.assertEqual(self.decide(bad, (3, [crlf])), [])
        done, closed = self.decide(results(), (3, [crlf]))
        self.assertEqual(done[:2], ("POST", "issues/3/comments"))
        self.assertEqual(closed[:2], ("PATCH", "issues/3"))

    def test_earlier_comments_in_a_thread_are_not_scanned_once_a_state_is_found(self):
        bad = results(Fedora={"demo": "no Python"})
        ((_, _, issue),) = self.decide(bad)
        said = [issue["body"], *("Someone looks into it." * 50 for _ in range(100)), issue["body"]]
        scanned = 0
        real_state = newcomer.STATE

        class Counted:
            def findall(self, text):
                nonlocal scanned
                scanned += len(text)
                return real_state.findall(text)

        with patch.object(newcomer, "STATE", Counted()):
            self.assertEqual(self.decide(bad, (3, said)), [])
        self.assertEqual(scanned, len(issue["body"]))

    def test_a_system_without_a_result_is_not_taken_for_a_working_one(self):
        rows = [row for row in results() if row["system"] != FEDORA]
        self.assertEqual(newcomer.trouble(rows), {FEDORA: {"result": ""}})
        ((_, _, issue),) = self.decide(rows)
        self.assertIn(newcomer.STEPS["result"], issue["body"])

    def test_a_log_is_only_text(self):
        log = ("\x1b[31mred\x1b[0m \x1b]8;;https://example.com\x07link\x1b]8;;\x07 \x9b1mbold\r\n```\n~~~\n</pre>\n"
               "<!-- newcomer {} -->\u2028# big\r50%\r@someone \u202eback\x00\x08\nend\n\n")
        shown = newcomer.tail(log, 2000)
        self.assertTrue(all(line.startswith("    ") for line in shown.splitlines()))
        self.assertEqual([line[4:] for line in shown.splitlines()],
                         ["red link bold", "```", "~~~", "</pre>", "<!-- newcomer {} -->", "# big", "50%",
                          "@\u200bsomeone back", "end"])
        ((_, _, issue),) = self.decide(results(Fedora={"demo": log}))
        self.assertEqual(len(newcomer.STATE.findall(issue["body"])), 1)
        self.assertNotRegex(issue["body"], r"@\w")

    def test_the_end_of_a_long_log_is_kept_and_github_takes_the_worst_case(self):
        shown = newcomer.tail("first\n" + "x\n" * 999 + "last", 2000)
        self.assertLessEqual(len(shown.splitlines()), 20)
        self.assertTrue(shown.endswith("last"))
        for log in ("@" * 9999, "@\n" * 9999, "@@@@@@@@\n" * 9999):
            all_bad = {s: dict.fromkeys(newcomer.STEPS, log) for s in newcomer.SYSTEMS}
            self.assertLess(len(newcomer.describe(all_bad, LINK)), 65536)

    def test_identical_failures_on_every_system_are_described_once(self):
        same = {system: {"demo": "no Python anywhere"} for system in newcomer.SYSTEMS}
        issue = newcomer.describe(same, LINK)
        visible = issue.split("-->\n", 1)[1]
        self.assertEqual(visible.count("no Python anywhere"), 1)
        self.assertEqual(visible.count(newcomer.STEPS["demo"]), 1)
        for system in newcomer.SYSTEMS:
            self.assertIn(system, visible)

    def test_a_shared_log_is_cleaned_once_when_other_failures_differ(self):
        log = "✗ no Python"
        versions = {s: f"v1.{i}" for i, s in enumerate(newcomer.SYSTEMS)}
        failing = {s: {"version": version, "demo": log} for s, version in versions.items()}
        category = newcomer.unicodedata.category
        with patch.object(newcomer.unicodedata, "category", wraps=category) as counted:
            issue = newcomer.describe(failing, LINK)
        counted.assert_called_once_with("✗")
        self.assertEqual(issue.count("    " + log), len(failing))
        for version in versions.values():
            self.assertIn(f"    {version}\n", issue)

    def test_printable_ascii_in_a_log_needs_no_unicode_category_checks(self):
        log = "ok\t~/spool\n" * 100 + "café\x7f\u202e"
        category = newcomer.unicodedata.category
        with patch.object(newcomer.unicodedata, "category", wraps=category) as counted:
            shown = newcomer.tail(log, 2000)
        self.assertEqual(shown, "    ok\t~/spool\n" * 19 + "    café")
        self.assertLessEqual(counted.call_count, 3)

    def test_the_start_of_a_long_log_is_not_read(self):
        seen = []
        category = newcomer.unicodedata.category

        def counted(char):
            seen.append(char)
            return category(char)

        heavy = "".join(map(chr, range(0x100, 0x100 + 95)))
        with patch.object(newcomer.unicodedata, "category", counted):
            shown = newcomer.tail("α" * 10000 + heavy + "\nlast", 100)
        self.assertTrue(shown.endswith("last"))
        self.assertEqual(seen, list(heavy))

    def test_a_unicode_character_is_checked_once_in_a_log_excerpt(self):
        category = newcomer.unicodedata.category
        with patch.object(newcomer.unicodedata, "category", wraps=category) as counted:
            shown = newcomer.tail("café ok\n" * 20, 2000)
        self.assertEqual(shown, "    café ok\n" * 19 + "    café ok")
        self.assertEqual(counted.call_count, 1)

    def test_escape_search_stops_at_the_previous_newline(self):
        scanned = 0

        class CountedLog(str):
            def rstrip(self, chars=None):
                return CountedLog(super().rstrip(chars))

            def rfind(self, sub, start=0, end=None):
                nonlocal scanned
                end = len(self) if end is None else end
                pos = super().rfind(sub, start, end)
                scanned += end - (start if pos == -1 else pos)
                return pos

        log = CountedLog("x" * 10000 + "\n" + "y" * 200)
        self.assertEqual(newcomer.tail(log, 100), "    " + "y" * 100)
        self.assertLessEqual(scanned, 400)

    def test_a_colored_log_is_read_only_until_twenty_whole_lines_fit(self):
        marks = [chr(0xE000 + i) for i in range(21)]
        lines = [f"no \x1b[31mPython{mark}\x1b[0m\n" for mark in marks]
        line = lines[0]
        log = "".join(lines) * 48
        category = newcomer.unicodedata.category
        shown = "\n".join(["    no Python"] * 20)
        # The final newline is stripped before counting back from the end.
        for most, checks in ((21 * len(line), 21), (20 * len(line) - 1, 20)):
            with self.subTest(most=most), patch.object(newcomer.unicodedata, "category", wraps=category) as counted:
                self.assertEqual(newcomer.tail(log, most), shown)
                self.assertEqual(counted.call_count, checks)
        # Exactly 20 lines, with the first missing its initial n.
        self.assertEqual(newcomer.tail(log, 20 * len(line) - 2), shown)
        # Removing the color can reveal indentation on the first line.
        indented = "\x1b[31m  no Python\x1b[0m\n"
        self.assertEqual(newcomer.tail(indented * 21, 20 * len(indented) - 1),
                         "\n".join(["      no Python"] * 20))

    def test_noise_at_the_end_does_not_hide_the_log_or_leak_escape_text(self):
        for noise in ("\x1b[0m" * 100, "\x00" * 100):
            self.assertEqual(newcomer.tail("error\n" + noise, 100), "    error")
        shown = newcomer.tail("x" * 100 + "\x1b[31m" + "y" * 97, 100)
        self.assertEqual(shown, "    " + "x" * 3 + "y" * 97)

    def test_only_what_the_workflow_wrote_is_read_and_each_call_is_made(self):
        calls = []

        def github(route, *options, **more):
            calls.append((route, *options[:2], more.get("input")))
            if "--jq" not in options:
                return ""
            self.assertIn('.user.login == "github-actions[bot]"', options[-1])
            body = newcomer.describe({FEDORA: {"demo": ""}}, LINK)
            return json.dumps({"number": 3, "body": body, "comments": 0}) + "\n" if route.startswith("issues?") else ""

        with tempfile.TemporaryDirectory() as room, patch.object(newcomer, "github", github), \
                patch.dict(os.environ, GITHUB_RUN_ID="7"), contextlib.redirect_stdout(io.StringIO()):
            for row in results():
                folder = Path(room) / row["system"]
                folder.mkdir()
                (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            newcomer.main(["report", room])
        self.assertEqual([call[:3] for call in calls[1:]],
                         [("issues/3/comments", "--method", "POST"), ("issues/3", "--method", "PATCH")])
        self.assertIn(LINK, calls[1][3])

    def test_only_a_file_named_result_json_is_read_as_a_result(self):
        row = {"system": FEDORA, "failed": {"demo": "no Python"}}
        stray = {"system": FEDORA, "failed": {}}
        with tempfile.TemporaryDirectory() as room:
            folder = Path(room) / FEDORA
            folder.mkdir()
            (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            (folder / "spool-demo.json").write_text(json.dumps(stray), encoding="utf-8")
            self.assertEqual(list(newcomer.received(room)), [row])

    def test_a_result_cannot_speak_for_another_system(self):
        row = {"system": FEDORA, "failed": {}}
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(io.StringIO()):
            folder = Path(room) / DEBIAN
            folder.mkdir()
            (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            self.assertEqual(list(newcomer.received(room)), [])

    def test_unrelated_directories_and_nested_results_are_not_scanned(self):
        row = {"system": FEDORA, "failed": {"demo": "no Python"}}
        scans, reads = 0, 0
        real_scandir = os.scandir
        real_read_text = Path.read_text

        def counted_scandir(*args, **kwargs):
            nonlocal scans
            scans += 1
            return real_scandir(*args, **kwargs)

        def counted_read_text(path, *args, **kwargs):
            nonlocal reads
            reads += 1
            return real_read_text(path, *args, **kwargs)

        with tempfile.TemporaryDirectory() as room:
            folder = Path(room) / FEDORA
            folder.mkdir()
            (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            for i in range(50):
                nested = folder / f"sub{i}"
                nested.mkdir()
                (nested / "result.json").write_text(json.dumps(row), encoding="utf-8")
            with patch.object(os, "scandir", counted_scandir), \
                    patch.object(Path, "read_text", counted_read_text), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(list(newcomer.received(room)), [row])
        self.assertEqual(scans, 0)
        self.assertEqual(reads, 1)

    def test_a_result_that_was_cut_short_does_not_silence_the_report(self):
        for cut in (0, 20):
            calls, log = [], io.StringIO()

            def github(route, *options, **more):
                if "input" in more:
                    calls.append((route, json.loads(more["input"])))
                return ""

            with self.subTest(cut=cut), tempfile.TemporaryDirectory() as room, \
                    patch.object(newcomer, "github", github), patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                    contextlib.redirect_stdout(log):
                for row in results():
                    folder = Path(room) / row["system"]
                    folder.mkdir()
                    text = json.dumps(row)
                    (folder / "result.json").write_text(text[:cut] if row["system"] == FEDORA else text,
                                                        encoding="utf-8")
                newcomer.main(["report", room])
                ((route, issue),) = calls
                self.assertEqual(route, "issues")
                self.assertIn(f"### {FEDORA}\n\n{newcomer.STEPS['result']}", issue["body"])
                self.assertEqual(issue["body"].count("### "), 1)
                self.assertIn(f"Cannot read {Path(room) / FEDORA / 'result.json'}", log.getvalue())

    @unittest.skipUnless(hasattr(os, "mkfifo"), "needs named pipes")
    def test_a_result_pipe_does_not_wait_for_a_writer(self):
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(io.StringIO()) as log:
            path = Path(room) / FEDORA / "result.json"
            path.parent.mkdir()
            os.mkfifo(path)
            with patch.object(Path, "read_text", side_effect=AssertionError("reading a pipe would block")):
                self.assertEqual(newcomer.trouble(newcomer.received(room))[FEDORA], {"result": ""})
            self.assertIn(f"Cannot read {path}: not a regular file", log.getvalue())

    def test_a_result_file_that_cannot_be_read_does_not_silence_the_report(self):
        calls, log = [], io.StringIO()

        def github(route, *options, **more):
            if "input" in more:
                calls.append((route, json.loads(more["input"])))
            return ""

        with tempfile.TemporaryDirectory() as room, \
                patch.object(newcomer, "github", github), patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                contextlib.redirect_stdout(log):
            for row in results():
                folder = Path(room) / row["system"]
                folder.mkdir()
                if row["system"] == FEDORA:
                    (folder / "result.json").mkdir()
                else:
                    (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            newcomer.main(["report", room])
            ((route, issue),) = calls
            self.assertEqual(route, "issues")
            self.assertIn(f"### {FEDORA}\n\n{newcomer.STEPS['result']}", issue["body"])
            self.assertEqual(issue["body"].count("### "), 1)
            self.assertIn(f"Cannot read {Path(room) / FEDORA / 'result.json'}", log.getvalue())

    def test_an_unreadable_result_directory_does_not_silence_the_report(self):
        calls, log = [], io.StringIO()

        def github(route, *options, **more):
            if "input" in more:
                calls.append((route, json.loads(more["input"])))
            return ""

        with tempfile.TemporaryDirectory() as room, \
                patch.object(newcomer, "github", github), patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                contextlib.redirect_stdout(log):
            blocked = Path(room) / FEDORA / "result.json"
            for row in results():
                folder = Path(room) / row["system"]
                folder.mkdir()
                (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            real_is_symlink = Path.is_symlink

            def is_symlink(path):
                if path == blocked:
                    raise PermissionError(13, "Permission denied", str(path))
                return real_is_symlink(path)

            with patch.object(Path, "is_symlink", is_symlink):
                newcomer.main(["report", room])
            ((route, issue),) = calls
            self.assertEqual(route, "issues")
            self.assertIn(f"### {FEDORA}\n\n{newcomer.STEPS['result']}", issue["body"])
            self.assertEqual(issue["body"].count("### "), 1)
            self.assertIn(f"Cannot read {blocked}", log.getvalue())

    def test_a_result_symlink_pointing_outside_the_folder_is_not_read(self):
        calls, log = [], io.StringIO()

        def github(route, *options, **more):
            if "input" in more:
                calls.append((route, json.loads(more["input"])))
            return ""

        with tempfile.TemporaryDirectory() as room, tempfile.TemporaryDirectory() as other, \
                patch.object(newcomer, "github", github), patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                contextlib.redirect_stdout(log):
            outside = Path(other) / "result.json"
            outside.write_text(json.dumps({"system": FEDORA, "failed": {}}), encoding="utf-8")
            for row in results():
                folder = Path(room) / row["system"]
                folder.mkdir()
                if row["system"] == FEDORA:
                    (folder / "result.json").symlink_to(outside)
                else:
                    (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            newcomer.main(["report", room])
            ((route, issue),) = calls
            self.assertEqual(route, "issues")
            self.assertIn(f"### {FEDORA}\n\n{newcomer.STEPS['result']}", issue["body"])
            self.assertEqual(issue["body"].count("### "), 1)
            self.assertIn(f"Cannot read {Path(room) / FEDORA / 'result.json'}", log.getvalue())

    def test_a_result_symlink_cannot_read_another_systems_file(self):
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(io.StringIO()):
            folder = Path(room) / FEDORA
            folder.mkdir()
            other = Path(room) / DEBIAN
            other.mkdir()
            (other / "result.json").write_text(json.dumps({"system": FEDORA, "failed": {}}), encoding="utf-8")
            (folder / "result.json").symlink_to(other / "result.json")
            self.assertEqual(list(newcomer.received(room)), [])

    def test_a_result_symlink_loop_does_not_silence_the_report(self):
        calls, log = [], io.StringIO()

        def github(route, *options, **more):
            if "input" in more:
                calls.append((route, json.loads(more["input"])))
            return ""

        with tempfile.TemporaryDirectory() as room, \
                patch.object(newcomer, "github", github), patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                contextlib.redirect_stdout(log):
            for row in results():
                folder = Path(room) / row["system"]
                folder.mkdir()
                if row["system"] == FEDORA:
                    loop = folder / "result.json"
                    loop.symlink_to("result.json")
                else:
                    (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            real_resolve = Path.resolve

            def resolve(path, *args, **kwargs):
                if path == loop:
                    raise RuntimeError(f"Symlink loop from {path!r}")
                return real_resolve(path, *args, **kwargs)

            with patch.object(Path, "resolve", resolve):
                newcomer.main(["report", room])
            ((route, issue),) = calls
            self.assertEqual(route, "issues")
            self.assertIn(f"### {FEDORA}\n\n{newcomer.STEPS['result']}", issue["body"])
            self.assertEqual(issue["body"].count("### "), 1)
            self.assertIn(f"Cannot read {loop}", log.getvalue())

    def test_a_malformed_result_file_does_not_silence_the_report(self):
        for bad in ("null", "[]", "{}", json.dumps({"failed": {}}),
                    json.dumps({"system": FEDORA, "failed": ["demo"]}),
                    json.dumps({"system": FEDORA, "failed": {"invented": "log"}}),
                    json.dumps({"system": FEDORA, "failed": {"demo": None}})): 
            calls, log = [], io.StringIO()

            def github(route, *options, **more):
                if "input" in more:
                    calls.append((route, json.loads(more["input"])))
                return ""

            with self.subTest(bad=bad), tempfile.TemporaryDirectory() as room, \
                    patch.object(newcomer, "github", github), patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                    contextlib.redirect_stdout(log):
                for row in results():
                    folder = Path(room) / row["system"]
                    folder.mkdir()
                    text = bad if row["system"] == FEDORA else json.dumps(row)
                    (folder / "result.json").write_text(text, encoding="utf-8")
                newcomer.main(["report", room])
                ((route, issue),) = calls
                self.assertEqual(route, "issues")
                self.assertIn(f"### {FEDORA}\n\n{newcomer.STEPS['result']}", issue["body"])
                self.assertEqual(issue["body"].count("### "), 1)
                self.assertIn(f"Cannot read {Path(room) / FEDORA / 'result.json'}", log.getvalue())

    def test_an_unusual_line_break_in_an_issue_does_not_cut_its_row(self):
        rows = [{"number": 2, "body": "a\u2028b\u2029c\x85d\ne"}, {"number": 3, "body": ""}]
        told = "".join(json.dumps(row, ensure_ascii=False) + "\n" for row in rows)
        for out, expected in ((told, rows), ("", [])):
            with self.subTest(out=out), patch.object(newcomer, "github", return_value=out):
                self.assertEqual(newcomer.written("issues?"), expected)

    def test_threads_after_the_issue_in_use_are_not_read(self):
        rows = [(2, "<!-- newcomer {} -->"), (3, "A release failed.")]
        rows += [(number, "<!-- newcomer {} -->") for number in range(4, 15)]
        calls = []

        def github(route, *options, **more):
            if "input" in more:
                return ""
            calls.append(route)
            if route.startswith("issues?"):
                return "\n".join(json.dumps({"number": number, "body": body}) for number, body in rows)
            if route.endswith("/comments?per_page=100"):
                return ""
            self.fail(route)

        with tempfile.TemporaryDirectory() as room, patch.object(newcomer, "github", github), \
                patch.dict(os.environ, GITHUB_RUN_ID="7"), contextlib.redirect_stdout(io.StringIO()):
            for row in results(Fedora={"demo": "no Python"}):
                folder = Path(room) / row["system"]
                folder.mkdir()
                (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            newcomer.main(["report", room])
        self.assertEqual(calls.count("issues/2/comments?per_page=100"), 1)
        self.assertEqual(calls.count("issues/3/comments?per_page=100"), 0)
        self.assertEqual(sum(route.endswith("/comments?per_page=100") for route in calls), 1)

    def test_threads_of_issues_about_something_else_are_not_read(self):
        rows = [{"number": number, "body": "A release failed."} for number in (2, 3, 4)]
        rows.append({"number": 5, "body": "<!-- newcomer {} -->"})
        read, sent = [], []

        def github(route, *options, **more):
            if "input" in more:
                sent.append(route)
                return ""
            if route.startswith("issues?"):
                return "\n".join(map(json.dumps, rows))
            read.append(route)
            return ""

        # Without any result, every system counts as failing.
        with tempfile.TemporaryDirectory() as room, patch.object(newcomer, "github", github), \
                patch.dict(os.environ, GITHUB_RUN_ID="7"), contextlib.redirect_stdout(io.StringIO()):
            newcomer.main(["report", room])
        self.assertEqual(read, ["issues/5/comments?per_page=100"])
        self.assertEqual(sent, ["issues/5/comments"])

    def test_comments_before_the_newest_state_on_a_page_are_not_decoded(self):
        old = "<!-- newcomer {} -->"
        newest = newcomer.describe({FEDORA: {"demo": "no Python"}}, LINK)
        bodies = [old] * 98 + [newest, "Someone looks into it."]
        issue = {"number": 3, "body": old, "comments": len(bodies)}
        page = "".join(json.dumps({"body": body}) + "\n" for body in bodies)
        with patch.object(newcomer, "github", return_value=page), \
                patch.object(newcomer.json, "loads", wraps=json.loads) as counted:
            self.assertEqual(newcomer.thread(issue), [old, newest])
        self.assertEqual(counted.call_count, 2)

    def test_comment_pages_are_read_backward_until_the_newest_state(self):
        rows = results(Fedora={"demo": "no Python"})
        comment = newcomer.describe(newcomer.trouble(rows), LINK)
        old = newcomer.state({FEDORA: {"install": ""}})
        issue = {"number": 3, "body": f"<!-- newcomer {old} -->", "comments": 901}
        pages, read, sent = [], 0, []

        def github(route, *options, **more):
            nonlocal read
            if "input" in more:
                sent.append(route)
                return ""
            if route.startswith("issues?"):
                return json.dumps(issue) + "\n"
            pages.append(route)
            if route == "issues/3/comments?per_page=100":
                bodies = ["No state here."] * 900 + [comment]
            elif route == "issues/3/comments?page=10&per_page=100":
                bodies = [comment]
            else:
                bodies = ["No state here."] * 100
            read += len(bodies)
            return "\n".join(json.dumps({"body": body}) for body in bodies)

        with tempfile.TemporaryDirectory() as room, patch.object(newcomer, "github", github), \
                patch.dict(os.environ, GITHUB_RUN_ID="7"), contextlib.redirect_stdout(io.StringIO()):
            for row in rows:
                folder = Path(room) / row["system"]
                folder.mkdir()
                (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            newcomer.main(["report", room])
        self.assertEqual(pages, ["issues/3/comments?page=10&per_page=100"])
        self.assertEqual(read, 1)
        self.assertEqual(sent, [])

    def test_a_completion_comment_is_not_posted_twice(self):
        old = newcomer.state({FEDORA: {"demo": ""}})
        empty = newcomer.state({})
        comment = f"<!-- newcomer {empty} -->\nEverything works again."
        issues = [{"number": n, "body": f"<!-- newcomer {old} -->", "comments": 900} for n in (3, 4)]
        comment_reads, sent = [], []

        def github(route, *options, **more):
            if "input" in more:
                sent.append(route)
                return ""
            if route.startswith("issues?"):
                return "\n".join(map(json.dumps, issues))
            comment_reads.append(route)
            if route.endswith("comments?page=9&per_page=100"):
                return json.dumps({"body": comment}) + "\n"
            return ""

        with tempfile.TemporaryDirectory() as room, patch.object(newcomer, "github", github), \
                patch.dict(os.environ, GITHUB_RUN_ID="7"), contextlib.redirect_stdout(io.StringIO()):
            for row in results():
                folder = Path(room) / row["system"]
                folder.mkdir()
                (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            newcomer.main(["report", room])
        self.assertEqual(comment_reads, ["issues/3/comments?page=9&per_page=100",
                                         "issues/4/comments?page=9&per_page=100"])
        self.assertEqual(sent, ["issues/3", "issues/4"])

    def test_open_issues_from_others_are_filtered_on_github(self):
        old = newcomer.state({FEDORA: {"demo": ""}})
        issue = {"number": 3, "body": f"<!-- newcomer {old} -->", "comments": 0}
        pages, read, sent = 0, 0, []

        def github(route, *options, **more):
            nonlocal pages, read
            if "input" in more:
                sent.append(route)
                return ""
            if route.startswith("issues?"):
                query = parse_qs(urlsplit(route).query)
                if query.get("creator") == [newcomer.BOT]:
                    pages += 1
                    read += 1
                else:
                    pages += 11
                    read += 1001
                return json.dumps(issue) + "\n"
            self.fail(route)

        with tempfile.TemporaryDirectory() as room, patch.object(newcomer, "github", github), \
                patch.dict(os.environ, GITHUB_RUN_ID="7"), contextlib.redirect_stdout(io.StringIO()):
            for row in results():
                folder = Path(room) / row["system"]
                folder.mkdir()
                (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            newcomer.main(["report", room])
        self.assertEqual(pages, 1)
        self.assertEqual(read, 1)
        self.assertEqual(sent, ["issues/3/comments", "issues/3"])

    def test_pull_requests_are_not_read_as_issues(self):
        seen = []

        def github(route, *options, **more):
            seen.append(options[-1])
            return ""

        with patch.object(newcomer, "github", github):
            self.assertEqual(newcomer.written("issues?state=open&direction=asc&"), [])
        self.assertIn(".pull_request == null", seen[0])

    def test_report_explains_when_github_run_id_is_missing(self):
        for env in ({}, {"GITHUB_RUN_ID": ""}):
            with self.subTest(env=env), tempfile.TemporaryDirectory() as room, \
                    patch.dict(os.environ, env, clear=True), \
                    patch.object(newcomer, "github", side_effect=AssertionError("should not call GitHub")):
                message = newcomer.main(["report", room])
                self.assertIn("GITHUB_RUN_ID", message)
                self.assertIn("GitHub Actions run ID", message)

    def test_report_rejects_a_non_numeric_github_run_id(self):
        for bad in ("7/../../other", "7)[click](https://example.com)", "7\n<!-- newcomer {} -->", "²"):
            with self.subTest(bad=bad), tempfile.TemporaryDirectory() as room, \
                    patch.dict(os.environ, {"GITHUB_RUN_ID": bad}, clear=True), \
                    patch.object(newcomer, "github", side_effect=AssertionError("should not call GitHub")):
                message = newcomer.main(["report", room])
                self.assertIn("GITHUB_RUN_ID", message)
                self.assertIn("digits", message)

    def test_report_explains_when_folder_is_not_a_directory(self):
        with tempfile.TemporaryDirectory() as room, patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                patch.object(newcomer, "github", side_effect=AssertionError("should not call GitHub")):
            file = Path(room) / "result.json"
            file.write_text("{}", encoding="utf-8")
            for bad in (Path(room) / "missing", file):
                with self.subTest(bad=bad):
                    message = newcomer.main(["report", str(bad)])
                    self.assertIn(str(bad), message)
                    self.assertIn("not a directory", message)

    def test_report_explains_when_github_cannot_be_reached(self):
        errors = (
            FileNotFoundError(2, "No such file or directory", "gh"),
            newcomer.subprocess.TimeoutExpired(["gh"], 60),
            newcomer.subprocess.CalledProcessError(1, ["gh"]),
            RuntimeError("Cannot get ready: gh api exited 1"),
        )
        for error in errors:
            with self.subTest(error=type(error).__name__), tempfile.TemporaryDirectory() as room, \
                    patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                    patch.object(newcomer, "github", side_effect=error):
                message = newcomer.main(["report", room])
                self.assertIn("Cannot reach GitHub:", message)
                self.assertIn(str(error), message)

    def test_report_explains_when_github_returns_invalid_json(self):
        with tempfile.TemporaryDirectory() as room, patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                patch.object(newcomer, "github", return_value="{bad"):
            message = newcomer.main(["report", room])
        self.assertIn("Cannot reach GitHub:", message)

    def test_report_includes_gh_stderr_when_github_call_fails(self):
        error = newcomer.subprocess.CalledProcessError(1, ["gh", "api"], stderr="gh: HTTP 403: rate limit exceeded\n")
        with tempfile.TemporaryDirectory() as room, patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                patch.object(newcomer.subprocess, "check_output", side_effect=error) as call:
            message = newcomer.main(["report", room])
        self.assertEqual(call.call_args.kwargs["stderr"], newcomer.subprocess.PIPE)
        self.assertIn("Cannot reach GitHub:", message)
        self.assertIn("gh: HTTP 403: rate limit exceeded", message)

    def test_report_keeps_gh_stderr_when_a_timeout_cuts_a_character_short(self):
        error = newcomer.subprocess.TimeoutExpired(["gh", "api"], 60, stderr=b"gh: connection stalled \xe2\x80")
        with tempfile.TemporaryDirectory() as room, patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                patch.object(newcomer.subprocess, "check_output", side_effect=error):
            message = newcomer.main(["report", room])
        self.assertIn(str(error), message)
        self.assertIn("gh: connection stalled \ufffd", message)

    def test_report_errors_cannot_run_github_actions_workflow_commands(self):
        error = newcomer.subprocess.CalledProcessError(
            1, ["gh", "api"], stderr="::error::bad\n##[add-mask]secret\n",
        )
        with tempfile.TemporaryDirectory() as room, patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                patch.object(newcomer.subprocess, "check_output", side_effect=error):
            message = newcomer.main(["report", room])
        self.assertIn("Cannot reach GitHub:", message)
        self.assertNotIn("::", message)
        self.assertNotIn("##[", message)

    def test_unreadable_result_errors_cannot_run_github_actions_workflow_commands(self):
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(io.StringIO()) as log:
            path = Path(room) / FEDORA / "result.json"
            path.parent.mkdir()
            path.write_text("{}", encoding="utf-8")
            error = OSError("::error::bad\n##[add-mask]secret")
            with patch.object(Path, "read_text", side_effect=error):
                self.assertEqual(list(newcomer.received(room)), [])
        self.assertIn(f"Cannot read {path}:", log.getvalue())
        self.assertNotIn("::", log.getvalue())
        self.assertNotIn("##[", log.getvalue())


@unittest.skipIf(os.name == "nt", "stands in for the tools of a Unix shell")
class PersonTests(unittest.TestCase):
    """The real shell and the real steps, with stand-ins for what they fetch."""

    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.root = Path(room.name).resolve()
        self.tools = self.root / "tools"
        self.tools.mkdir()
        self.program = PROGRAM
        self.installer = 'mkdir -p ~/.local/bin; [ -e ~/.local/bin/spool ] || cp "$PROGRAM" ~/.local/bin/spool'
        self.app = f"[ -e {newcomer.MAC} ] || {APP}"
        self.verifies = 0

    def ready(self, system="macOS on Apple silicon"):
        (self.root / "program").write_text(self.program)
        (self.root / "program").chmod(0o755)
        script = f'{self.installer}\nif [ "$1" = --app ]; then {self.app}; fi'
        for name, says in (("curl", f"cat <<'END'\n{script}\nEND"),
                           ("gh", f"[ $1 = api ] && echo v9.8.7 && exit\n[ -f $3 ] && exit {self.verifies}"),
                           # A container that is this very computer.
                           ("docker", "case $1 in exec) shift 2; exec env -u GH_TOKEN \"$@\" ;; "
                                      "cp) if [ $2 = --follow-link ]; then cp ${3#*:} $4; else cp -RP ${2#*:} $3; fi ;; esac"),
                           ("dnf", 'echo "$@" >> ~/packages'), ("sudo", 'echo "$@" >> ~/packages')):
            (self.tools / name).write_text(f"#!/bin/sh\n{says}\n")
            (self.tools / name).chmod(0o755)
        env = {"HOME": str(self.root), "PROGRAM": str(self.root / "program"), "GH_TOKEN": "made-up",
               "PATH": f"{self.tools}{os.pathsep}{os.environ['PATH']}"}
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(self.root)
        return env

    def tried(self, system="macOS on Apple silicon"):
        env = self.ready(system)
        with patch.dict(os.environ, env), patch.object(tempfile, "tempdir", str(self.root)), \
                contextlib.redirect_stdout(io.StringIO()) as self.printed:
            ended = newcomer.main(["try", system])
        told = json.loads((self.root / "result.json").read_bytes())
        self.assertEqual(told["system"], system)
        self.assertEqual(bool(ended), bool(told["failed"]))
        return told["failed"]

    def test_all_is_well_here_and_in_a_container(self):
        self.assertEqual(self.tried(), {})
        self.assertFalse((self.root / "packages").exists())
        self.app = "exit 1"
        self.assertEqual(self.tried(FEDORA), {})
        self.tried("Ubuntu 24.04 on x64")
        self.assertEqual((self.root / "packages").read_text(), "-y install git python3\napt-get update\n")

    def test_alpine_gets_its_own_prerequisites_and_no_desktop(self):
        apk = self.tools / "apk"
        apk.write_text('#!/bin/sh\necho "$@" >> ~/packages\n')
        apk.chmod(0o755)
        self.app = "exit 1"
        self.assertEqual(self.tried("Alpine on x64"), {})
        self.assertEqual((self.root / "packages").read_text(),
                         "add --no-cache ca-certificates curl git python3\n")

    def test_a_container_left_running_does_not_block_the_next_try(self):
        containers = set()

        def need(*argv, **options):
            if argv[:2] == ("docker", "run"):
                if "--name" in argv:
                    name = argv[argv.index("--name") + 1]
                    if name in containers:
                        raise RuntimeError("The container name is already in use.")
                    container = name
                else:
                    container = f"container-{len(containers)}"
                containers.add(container)
                return container
            return ""

        with patch.object(tempfile, "tempdir", str(self.root)), patch.object(newcomer, "need", need):
            first = newcomer.Person("sh", "alpine:3.22", None)
            second = newcomer.Person("sh", "debian:12", None)
        self.assertNotEqual(first.container, second.container)

    def test_a_computer_that_cannot_get_ready_says_why(self):
        # The stand-in for dnf cannot write its list here, so it fails.
        (self.root / "packages").mkdir()
        failed = self.tried(FEDORA)
        self.assertEqual(list(failed), ["result"])
        self.assertIn("Cannot get ready", failed["result"])
        issue = newcomer.describe({FEDORA: failed}, LINK)
        self.assertIn(newcomer.STEPS["result"], issue)
        self.assertIn("Is a directory", issue)

    def test_a_computer_without_room_for_a_working_directory_says_why(self):
        with patch.object(tempfile, "mkdtemp", side_effect=OSError("No space left on device")):
            failed = self.tried()
        self.assertEqual(list(failed), ["result"])
        self.assertIn("No space left on device", failed["result"])

    def test_a_missing_command_is_reported_instead_of_crashing(self):
        with patch.object(newcomer.subprocess, "run",
                          side_effect=FileNotFoundError(2, "No such file or directory", "gh")):
            failed = self.tried()
        self.assertEqual(list(failed), ["result"])
        self.assertIn("Cannot get ready", failed["result"])
        self.assertIn("No such file or directory", failed["result"])

    def test_unparseable_look_output_is_reported_instead_of_crashing(self):
        real_need = newcomer.need

        def noisy(*argv, **options):
            if newcomer.LOOK in argv:
                return "warning: locale not set"
            return real_need(*argv, **options)

        with patch.object(newcomer, "need", noisy):
            failed = self.tried()
        self.assertEqual(list(failed), ["install"])
        self.assertIn("The installed file cannot be inspected.", failed["install"])
        self.assertIn("Cannot inspect ~/.local/bin/spool", failed["install"])
        self.assertIn("warning: locale not set", failed["install"])
        self.assertIn("curl -fsSL https://spoolsf.com/install.sh | sh", failed["install"])

    def test_a_process_left_running_does_not_fail_a_finished_command(self):
        script = ("import subprocess, sys; "
                  "subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(8)']); print('done')")
        with patch.object(newcomer, "SECONDS", 4), contextlib.redirect_stdout(io.StringIO()):
            code, out, log = newcomer.start(sys.executable, "-c", script)
        self.assertEqual((code, out.strip()), (0, "done"))
        self.assertNotIn("It took more than", log)

    def test_stderr_is_not_copied_when_there_is_nothing_to_add(self):
        copied = 0

        class CountedBytes(bytes):
            def __add__(self, other):
                nonlocal copied
                copied += len(self) + len(other)
                return super().__add__(other)

        class CountedFile:
            def __init__(self, file):
                self.file = file

            def __enter__(self):
                return self

            def __exit__(self, *args):
                self.file.close()

            def __getattr__(self, name):
                return getattr(self.file, name)

            def read(self):
                return CountedBytes(self.file.read())

        real_file = tempfile.TemporaryFile

        def counted_file():
            return CountedFile(real_file())

        script = "import sys; sys.stderr.write('noted')"
        with patch.object(tempfile, "TemporaryFile", counted_file), contextlib.redirect_stdout(io.StringIO()):
            code, _, _ = newcomer.start(sys.executable, "-c", script)
        self.assertEqual((code, copied), (0, 0))

    def test_a_failing_command_is_not_copied_to_check_its_final_byte(self):
        copies = []
        real_file = tempfile.TemporaryFile

        class CountedText(str):
            def __add__(self, other):
                if len(self) >= 1000:
                    copies.append(len(self) + len(other))
                return str.__add__(self, other)

        class DecodedBytes(bytes):
            def decode(self, encoding="utf-8", errors="strict"):
                return CountedText(super().decode(encoding, errors))

        class CountedFile:
            def __init__(self, file):
                self.file = file

            def __enter__(self):
                return self

            def __exit__(self, *args):
                self.file.close()

            def __getattr__(self, name):
                return getattr(self.file, name)

            def read(self):
                return DecodedBytes(self.file.read())

        def counted_file():
            return CountedFile(real_file())

        script = ("import sys; sys.stdout.write('o' * 1000); "
                  "sys.exit(1)")
        with patch.object(tempfile, "TemporaryFile", counted_file), contextlib.redirect_stdout(io.StringIO()):
            code, _, log = newcomer.start(sys.executable, "-c", script)
        self.assertEqual((code, copies), (1, []))
        self.assertIn("It exited 1.", log)

    def test_stdout_and_stderr_are_kept_apart_in_the_log(self):
        for err, expected in ((b"err\n", "out\nerr\n"), (b"\r\nerr\n", "out\r\nerr\n")):
            script = f"import sys; sys.stdout.buffer.write(b'out'); sys.stderr.buffer.write({err!r})"
            with self.subTest(err=err), contextlib.redirect_stdout(io.StringIO()):
                code, out, log = newcomer.start(sys.executable, "-c", script)
            self.assertEqual((code, out), (0, "out"))
            self.assertIn(expected, log)

    def test_command_output_cannot_run_github_actions_workflow_commands(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            _, _, log = newcomer.start(sys.executable, "-c", 'print("::error::bad\n  ::add-mask::secret\nx ##[add-mask]old")')
        self.assertIn("::error::bad", log)
        self.assertNotIn("::", out.getvalue())
        self.assertIn("##[add-mask]old", log)
        self.assertNotIn("##[", out.getvalue())

    def test_a_failing_command_records_its_exit_code_in_the_log(self):
        with contextlib.redirect_stdout(io.StringIO()):
            code, out, log = newcomer.start(sys.executable, "-c", "import sys; sys.exit(7)")
        self.assertEqual((code, out), (7, ""))
        self.assertIn("It exited 7.", log)

    def test_a_command_killed_by_a_signal_names_the_signal(self):
        killed = "import os, signal; os.kill(os.getpid(), signal.SIGTERM)"
        with contextlib.redirect_stdout(io.StringIO()):
            code, out, log = newcomer.start(sys.executable, "-c", killed)
        self.assertEqual((code, out), (-signal.SIGTERM, ""))
        self.assertIn(f"It was killed by signal {signal.SIGTERM}.\n", log)
        self.assertNotIn("It exited", log)

    def test_the_run_has_the_whole_of_each_failure_and_obeys_none_of_it(self):
        self.program = PROGRAM.replace("9.8.7", "9.8.6")
        failed = self.tried()
        self.assertIn(failed["version"], self.printed.getvalue())
        with patch.object(tempfile, "mkdtemp", side_effect=OSError("::error::no room")):
            self.tried()
        self.assertIn(":\u200b:error:\u200b:no room", self.printed.getvalue())
        self.assertNotIn("::", self.printed.getvalue())

    def test_a_result_file_that_cannot_be_written_still_shows_each_failure(self):
        self.program = PROGRAM.replace("9.8.7", "9.8.6")
        real = Path.write_text

        def no_room(path, *args, **kwargs):
            if path.name == "result.json":
                raise OSError(28, "No space left on device")
            return real(path, *args, **kwargs)

        env = self.ready()
        out = io.StringIO()
        with patch.dict(os.environ, env), patch.object(tempfile, "tempdir", str(self.root)), \
                patch.object(Path, "write_text", no_room), contextlib.redirect_stdout(out):
            ended = newcomer.main(["try", "macOS on Apple silicon"])
        self.assertEqual(ended, "It fails: version, result")
        self.assertIn("must print 'spool 9.8.7'", out.getvalue())
        self.assertIn("Cannot write result.json: [Errno 28] No space left on device", out.getvalue())
        self.assertFalse((self.root / "result.json").exists())

    def test_the_first_line_of_an_excerpt_keeps_its_indentation(self):
        self.assertEqual(newcomer.tail("  indented\nsecond", 2000), "      indented\n    second")

    def test_an_installer_that_fails_or_never_came_ends_it(self):
        self.installer = "echo 'no room' >&2; exit 1"
        self.assertIn("no room", self.tried()["install"])
        self.installer = ""
        self.assertEqual(list(self.tried()), ["install"])

    def test_an_installer_that_exits_0_and_leaves_nothing_names_the_path(self):
        self.installer = ""
        failed = self.tried()
        self.assertEqual(list(failed), ["install"])
        self.assertIn("It exited 0, and nothing is at ~/.local/bin/spool", failed["install"])
        self.assertIn("The line has to put the program there.", failed["install"])

    def test_a_failed_install_is_not_read(self):
        self.installer = 'mkdir -p ~/.local/bin; cp "$PROGRAM" ~/.local/bin/spool; exit 1'
        reads = []
        real_start = newcomer.start

        def counted(*argv, **options):
            if newcomer.LOOK in argv:
                reads.append(argv)
            return real_start(*argv, **options)

        with patch.object(newcomer, "start", counted):
            self.assertEqual(list(self.tried()), ["install"])
        self.assertEqual(len(reads), 0)

    def test_an_installer_that_leaves_a_directory_is_an_install_failure(self):
        self.installer = "mkdir -p ~/.local/bin; mkdir ~/.local/bin/spool"
        self.assertEqual(list(self.tried()), ["install"])

    def test_what_is_installed_gets_no_token_and_cannot_steer_the_job(self):
        steers = self.root / "steers"
        steers.touch()
        self.installer = 'echo "GH_HOST=example.com" >> "${GITHUB_ENV:-/dev/null}"; ' + self.installer
        self.program = PROGRAM.replace("$GH_TOKEN", "$GH_TOKEN$GITHUB_TOKEN$ACTIONS_RUNTIME_TOKEN")
        with patch.dict(os.environ, GITHUB_ENV=str(steers), GITHUB_TOKEN="made-up", ACTIONS_RUNTIME_TOKEN="made-up"):
            self.assertEqual(self.tried(), {})
        self.assertEqual(steers.read_text(), "")

    def test_what_is_installed_is_not_told_where_the_runner_keeps_its_files(self):
        self.installer = '[ -z "$RUNNER_TEMP$RUNNER_WORKSPACE$RUNNER_TOOL_CACHE" ] || echo told >> ~/told; ' + self.installer
        with patch.dict(os.environ, RUNNER_TEMP=str(self.root), RUNNER_WORKSPACE=str(self.root),
                        RUNNER_TOOL_CACHE=str(self.root)):
            self.assertEqual(self.tried(), {})
        self.assertFalse((self.root / "told").exists())

    def test_an_older_version_is_named_with_the_newest(self):
        self.program = PROGRAM.replace("9.8.7", "9.8.6")
        failed = self.tried()
        self.assertEqual(list(failed), ["version"])
        self.assertIn("9.8.6", failed["version"])
        self.assertIn("v9.8.7", failed["version"])

    def test_the_right_version_without_the_program_name_shows_what_to_print(self):
        self.program = PROGRAM.replace("spool 9.8.7", "9.8.7")
        failed = self.tried()
        self.assertEqual(list(failed), ["version"])
        self.assertIn("spool --version must print 'spool 9.8.7'", failed["version"])

    def test_a_file_that_github_did_not_build_is_named(self):
        self.verifies = 1
        self.assertEqual(list(self.tried()), ["origin"])

    def test_a_failed_container_copy_keeps_earlier_and_later_failures(self):
        self.program = PROGRAM.replace("9.8.7", "9.8.6").replace("true", "false")
        real_start = newcomer.start

        def start(*argv, **options):
            if argv[:2] == ("docker", "cp"):
                return 1, "", "No space left on device"
            if argv[:2] == ("gh", "attestation"):
                self.fail("Cannot verify a failed copy")
            return real_start(*argv, **options)

        with patch.object(newcomer, "start", start):
            failed = self.tried(FEDORA)
        self.assertEqual(list(failed), ["version", "origin", "demo"])
        self.assertIn("No space left on device", failed["origin"])

    def test_a_link_in_a_container_is_followed_there_not_on_this_computer(self):
        self.installer = ('mkdir -p ~/.local/bin; [ -e ~/.local/bin/spool ] || '
                          '{ cp "$PROGRAM" ~/.local/bin/real; ln -s real ~/.local/bin/spool; }')
        self.assertEqual(self.tried(FEDORA), {})

    def test_the_same_bytes_put_there_again_are_a_change(self):
        self.installer = 'mkdir -p ~/.local/bin; cp "$PROGRAM" ~/new; mv ~/new ~/.local/bin/spool'
        self.assertEqual(list(self.tried()), ["again"])

    def test_a_repeat_install_that_only_fails_is_not_called_just_a_change(self):
        self.installer = '[ -e ~/.local/bin/spool ] && exit 1; mkdir -p ~/.local/bin; cp "$PROGRAM" ~/.local/bin/spool'
        failed = self.tried(FEDORA)
        self.assertEqual(list(failed), ["again"])
        self.assertIn("It exited 1.", failed["again"])
        issue = newcomer.describe({FEDORA: failed}, LINK)
        self.assertIn("The same line, run again, fails or changes the file.", issue)

    def test_a_demo_without_a_proven_change_is_named(self):
        for old, new in (("true", "false"), ("verified", "failed"), ("echo '{", "echo 'x{"), ("}'", "}'; exit 1")):
            with self.subTest(new=new):
                self.program = PROGRAM.replace(old, new)
                self.assertEqual(list(self.tried()), ["demo"])
                (self.root / ".local/bin/spool").unlink()

    def test_a_demo_that_exits_0_without_proven_json_explains_what_was_expected(self):
        self.program = PROGRAM.replace("true", "false")
        failed = self.tried()
        self.assertEqual(list(failed), ["demo"])
        self.assertIn('It exited 0, without JSON having "status": "verified" and "promoted": true.', failed["demo"])

    def test_an_app_that_fails_is_missing_or_changes_is_named(self):
        fails = "echo 'It runs.' >&2; exit 1"
        for app, says in ((fails, "Before: None"), ("true", "Before: None"), (APP, "After:"), (fails, "It runs.")):
            with self.subTest(app=app):
                self.app = app
                failed = self.tried()
                self.assertEqual(list(failed), ["app"])
                self.assertIn(says, failed["app"])

    def test_an_app_installer_that_exits_0_and_leaves_nothing_names_the_path(self):
        self.app = "true"
        failed = self.tried()
        self.assertEqual(list(failed), ["app"])
        self.assertIn(f"It exited 0, and nothing is at {newcomer.MAC}", failed["app"])
        self.assertIn("The line has to put the app there.", failed["app"])

    def test_a_failed_app_install_is_not_read(self):
        self.app = f"{APP}; exit 1"
        reads = []
        real_start = newcomer.start

        def counted(*argv, **options):
            if newcomer.LOOK in argv and newcomer.MAC in argv:
                reads.append(argv)
            return real_start(*argv, **options)

        with patch.object(newcomer, "start", counted):
            self.assertEqual(list(self.tried()), ["app"])
        self.assertEqual(len(reads), 0)

    def test_an_app_that_loses_execute_permission_on_repeat_is_named(self):
        self.app = f"if [ -e {newcomer.MAC} ]; then chmod a-x {newcomer.MAC}; else {APP}; fi"
        self.assertEqual(list(self.tried()), ["app"])

    def test_a_failed_repeat_install_reports_the_installed_file(self):
        changed = hashlib.sha256((PROGRAM + "# changed\n").encode()).hexdigest()
        self.installer = (
            'if [ -e ~/.local/bin/spool ]; then echo "# changed" >> ~/.local/bin/spool; exit 1; fi; '
            'mkdir -p ~/.local/bin; cp "$PROGRAM" ~/.local/bin/spool'
        )
        failed = self.tried(FEDORA)
        self.assertEqual(list(failed), ["again"])
        self.assertNotIn("After:  None", failed["again"])
        self.assertIn(changed, failed["again"])

        (self.root / ".local/bin/spool").unlink()
        self.installer = 'mkdir -p ~/.local/bin; [ -e ~/.local/bin/spool ] || cp "$PROGRAM" ~/.local/bin/spool'
        self.app = f'if [ -e {newcomer.MAC} ]; then echo "# changed" >> {newcomer.MAC}; exit 1; fi; {APP}'
        failed = self.tried()
        self.assertEqual(list(failed), ["app"])
        self.assertNotIn("After:  None", failed["app"])
        self.assertIn(changed, failed["app"])


    def test_failed_app_inspection_keeps_install_log_and_other_failures(self):
        self.program = PROGRAM.replace("9.8.7", "9.8.6")
        self.verifies = 1
        self.app = f'echo "app installed" >&2; {APP}'
        real_look = newcomer.Person.look

        def look(person, program):
            if program == person.app:
                raise PermissionError("app inspection failed")
            return real_look(person, program)

        with patch.object(newcomer.Person, "look", look):
            failed = self.tried()
        self.assertEqual(list(failed), ["version", "origin", "app"])
        self.assertIn("app installed", failed["app"])
        self.assertIn("app inspection failed", failed["app"])
        self.assertIn("Before: Unknown:", failed["app"])

    def test_failed_repeat_inspection_keeps_install_logs_and_other_failures(self):
        self.check_failed_repeat_inspection(1)

    def test_failed_inspection_after_successful_repeats_keeps_other_failures(self):
        self.check_failed_repeat_inspection(0)

    def check_failed_repeat_inspection(self, code):
        self.program = PROGRAM.replace("9.8.7", "9.8.6")
        self.verifies = 1
        self.installer = (
            'if [ -e ~/.local/bin/spool ] && [ "$1" != --app ]; then '
            f'echo "CLI repeat {code}" >&2; exit {code}; fi; '
            'mkdir -p ~/.local/bin; cp "$PROGRAM" ~/.local/bin/spool'
        )
        self.app = f'if [ -e {newcomer.MAC} ]; then echo "app repeat {code}" >&2; exit {code}; fi; {APP}'
        real_look = newcomer.Person.look
        reads = {}

        def look(person, program):
            reads[program] = reads.get(program, 0) + 1
            if reads[program] == 2:
                if program == person.program:
                    raise RuntimeError("CLI inspection failed")
                raise PermissionError("app inspection failed")
            return real_look(person, program)

        with patch.object(newcomer.Person, "look", look):
            failed = self.tried()
        self.assertEqual(list(failed), ["version", "origin", "again", "app"])
        for step, subject in (("again", "CLI"), ("app", "app")):
            self.assertIn(f"{subject} repeat {code}", failed[step])
            self.assertIn(f"{subject} inspection failed", failed[step])
            self.assertIn("Before:", failed[step])
            self.assertNotIn("After:  None", failed[step])
        self.assertEqual(reads, {newcomer.UNIX[2]: 2, newcomer.MAC: 2})

    def test_only_generated_names_are_normalized_in_result(self):
        words = "spool-newcomer-0123456789abcdef\n/tmp/spool-newcomer-evidence/spool"
        created = []

        def fake_need(*argv, **options):
            if argv[:2] == ("docker", "run"):
                container = f"container-{len(created):016x}"
                created.append(container)
                return container
            if argv[:2] == ("gh", "api"):
                return "v9.8.7"
            return ""

        def fake_attempt(person, newest):
            return {"demo": f"$ docker exec {person.container} sh\n{person.at['cwd']}\n{words}"}

        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(self.root)
        logs = set()
        for _ in range(2):
            with patch.object(newcomer, "need", fake_need), \
                    patch.object(newcomer, "attempt", fake_attempt), \
                    patch.object(tempfile, "tempdir", str(self.root)), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(newcomer.main(["try", FEDORA]), "It fails: demo")
            kept = json.loads((self.root / "result.json").read_bytes())["failed"]["demo"]
            logs.add(kept)
            self.assertEqual(kept, f"$ docker exec spool-newcomer sh\n{self.root / 'spool-newcomer'}\n{words}")
        self.assertEqual(len(logs), 1)

    def test_the_working_directory_is_the_path_programs_see(self):
        real = self.root / "real-temp"
        real.mkdir()
        linked = self.root / "linked-temp"
        linked.symlink_to(real)
        with patch.object(tempfile, "tempdir", str(linked)):
            person = newcomer.Person("sh", None, None)
        with contextlib.redirect_stdout(io.StringIO()):
            code, out, _ = newcomer.start(sys.executable, "-c", "import os; print(os.getcwd())", **person.at)
        self.assertEqual((code, out.strip()), (0, person.at["cwd"]))

    def test_sibling_path_sharing_working_directory_prefix_is_not_normalized(self):
        with patch.object(tempfile, "tempdir", str(self.root)):
            person = newcomer.Person("sh", None, None)
        cwd = person.at["cwd"]
        sibling = f"{cwd}-old/spool"
        inside = os.path.join(cwd, "spool")
        normalized = os.path.join(os.path.dirname(cwd), "spool-newcomer")
        self.assertEqual(
            person.clean(f"{cwd}\n{inside}\n{sibling}"),
            f"{normalized}\n{os.path.join(normalized, 'spool')}\n{sibling}",
        )

    def test_a_sentence_ending_period_does_not_keep_a_generated_name(self):
        with patch.object(tempfile, "tempdir", str(self.root)):
            person = newcomer.Person("sh", None, None)
        person.container = "0123456789abcdef"
        cwd = person.at["cwd"]
        normalized = os.path.join(os.path.dirname(cwd), "spool-newcomer")
        self.assertEqual(
            person.clean(f"Cannot write to {cwd}. Stopped {person.container}.\n{cwd}.bak"),
            f"Cannot write to {normalized}. Stopped spool-newcomer.\n{cwd}.bak",
        )


class LookTests(unittest.TestCase):
    def test_a_checksum_is_made_from_pieces_not_a_copy_of_the_whole_file(self):
        data = bytes(11 * 2**20 + 1)
        with tempfile.TemporaryDirectory() as room:
            path = Path(room) / "spool"
            path.write_bytes(data)
            sizes = []
            real_open = open

            class Counted:
                def __init__(self, opened):
                    self.opened = opened

                def read(self, size=-1):
                    sizes.append(size)
                    return self.opened.read(size)

                def __enter__(self):
                    return self

                def __exit__(self, *args):
                    self.opened.close()

            def opening(file, mode="r", *args, **kwargs):
                opened = real_open(file, mode, *args, **kwargs)
                return Counted(opened) if str(file) == str(path) and mode == "rb" else opened

            out = io.StringIO()
            with patch("builtins.open", opening), patch.object(sys, "argv", ["look", str(path)]), \
                    contextlib.redirect_stdout(out):
                exec(newcomer.LOOK, {})
            told = json.loads(out.getvalue())
        self.assertEqual(told[2], hashlib.sha256(data).hexdigest())
        self.assertGreater(len(data), 10 * 2**20)
        self.assertEqual([size for size in sizes if not 0 < size <= 2**20], [])
        self.assertLessEqual(len(sizes), 13)


class WorkflowTests(unittest.TestCase):
    def test_it_tries_every_system_and_only_the_report_can_write(self):
        folder = Path(__file__).resolve().parents[1] / ".github/workflows"
        config = (folder / "install.yml").read_text(encoding="utf-8")
        self.assertEqual(re.findall(r"\{system: (.+), os: [\w.-]+\}", config), list(newcomer.SYSTEMS))
        self.assertNotIn("pull_request", config)
        tries, report = config.split("\n  report:\n")
        self.assertEqual(re.findall(r"(\w+): write", tries), [])
        self.assertEqual(re.findall(r"(\w+): write", report), ["issues"])
        self.assertIn("(github.event_name == 'release' || github.ref == 'refs/heads/main')", report)
        # The same actions at the same commits as a release.
        known = set(re.findall(r"uses: (.+)", (folder / "release.yml").read_text(encoding="utf-8")))
        self.assertLessEqual(set(re.findall(r"uses: (.+)", config)), known)


if __name__ == "__main__":
    unittest.main()
