"""What a new person meets, and what the one issue about it says. Nothing here reaches GitHub."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import re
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

    def test_extra_issue_bodies_are_not_scanned_again(self):
        bad = newcomer.trouble(results(Fedora={"demo": "no Python"}))
        state = newcomer.state(bad)
        line = f"<!-- newcomer {state} -->"
        rows = [{"number": 3, "body": line, "comments": 0}]
        rows += [{"number": number, "body": line + "\n" + "x" * 10000, "comments": 0}
                 for number in (4, 5)]
        scanned = []
        real_latest = newcomer.latest

        def counted(said):
            scanned.append(sum(map(len, said)))
            return real_latest(said)

        with patch.object(newcomer, "latest", counted):
            calls = newcomer.decide(bad, newcomer.threads(rows, bad), LINK)
        self.assertEqual(calls, [("PATCH", "issues/4", {"state": "closed", "state_reason": "duplicate"}),
                                 ("PATCH", "issues/5", {"state": "closed", "state_reason": "duplicate"})])
        self.assertEqual(sum(scanned), 3 * len(line))

    def test_a_state_line_copied_into_another_issue_does_not_make_it_ours(self):
        rows = [{"number": 9, "body": "A release failed:\n<!-- newcomer {} -->", "comments": 0}]
        self.assertEqual(newcomer.decide({}, newcomer.threads(rows, {}), LINK), [])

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
        self.assertLessEqual(scanned, len(issue["body"]))

    def test_earlier_lines_in_a_comment_are_not_scanned_once_a_state_is_found(self):
        marker = "<!-- newcomer {} -->"
        comment = "<!-- newcomer old -->\n" + "x" * 20000 + "\n" + marker
        scanned = []
        real_state = newcomer.STATE

        class Counted:
            def findall(self, text):
                scanned.append(len(text))
                return real_state.findall(text)

        with patch.object(newcomer, "STATE", Counted()):
            self.assertEqual(newcomer.latest([comment]), "{}")
        self.assertEqual(scanned, [len(marker)])

    def test_reading_a_state_does_not_copy_the_log_after_it(self):
        copied = []

        class Counted(str):
            def __getitem__(self, key):
                value = super().__getitem__(key)
                if isinstance(key, slice):
                    copied.append(len(value))
                return value

        marker = "<!-- newcomer {} -->"
        comment = Counted(marker + "\n" + "Someone looks into it.\n" * 1000)
        self.assertEqual(newcomer.latest([comment]), "{}")
        self.assertEqual(sum(copied), len(marker))

    def test_plain_lines_after_a_state_need_no_pattern_checks(self):
        comment = "<!-- newcomer {} -->\n" + "Someone looks into it.\n" * 1000
        checked = []
        real_state = newcomer.STATE

        class Counted:
            def findall(self, text):
                checked.append(text)
                return real_state.findall(text)

        with patch.object(newcomer, "STATE", Counted()):
            self.assertEqual(newcomer.latest([comment]), "{}")
        self.assertEqual(checked, ["<!-- newcomer {} -->"])

    def test_plain_lines_after_a_state_are_not_walked_line_by_line(self):
        calls = []

        class Counted(str):
            def rfind(self, sub, start=0, end=None):
                calls.append(sub)
                return super().rfind(sub, start, len(self) if end is None else end)

        comment = Counted("<!-- newcomer {} -->\n" + "Someone looks into it.\n" * 1000)
        self.assertEqual(newcomer.latest([comment]), "{}")
        self.assertLessEqual(10 * len(calls), 1000)

    def test_inline_state_imitations_need_no_separate_backward_searches(self):
        calls = []

        class Counted(str):
            def rfind(self, sub, start=0, end=None):
                calls.append(sub)
                return super().rfind(sub, start, len(self) if end is None else end)

        for prefix in ("", "Someone looks into it.\n"):
            with self.subTest(prefix=prefix):
                calls.clear()
                comment = Counted(prefix + "<!-- newcomer {} -->\n" +
                                  "inline <!-- newcomer fake --> " * 1000)
                self.assertEqual(newcomer.latest([comment]), "{}")
                self.assertLessEqual(len(calls), 2)

    def test_a_system_without_a_result_is_not_taken_for_a_working_one(self):
        rows = [row for row in results() if row["system"] != FEDORA]
        self.assertEqual(newcomer.trouble(rows), {FEDORA: {"result": ""}})
        ((_, _, issue),) = self.decide(rows)
        self.assertIn(f"### {FEDORA}\n\nNo usable result.json arrived.", issue["body"])
        self.assertIn("If there are no details below, open the run log.", issue["body"])
        self.assertIn("Fix the cause, then run the workflow again.", issue["body"])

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

    def test_a_c1_string_terminator_does_not_swallow_the_log(self):
        self.assertEqual(newcomer.tail("\x1b]0;title\x9cvisible", 100), "    visible")

    def test_an_8_bit_string_escape_leaves_no_text_behind(self):
        for introducer in "\x90\x98\x9d\x9e\x9f":
            with self.subTest(introducer=introducer):
                self.assertEqual(newcomer.tail(introducer + "0;title\x9cvisible", 100), "    visible")

    def test_a_long_log_does_not_leak_an_8_bit_string_escape(self):
        for introducer in "\x90\x98\x9d\x9e\x9f":
            with self.subTest(introducer=introducer):
                shown = newcomer.tail("x" * 100 + introducer + "0;title" + "y" * 95, 100)
                self.assertEqual(shown, "    " + "x" * 100)

    def test_the_end_of_a_long_log_is_kept_and_github_takes_the_worst_case(self):
        shown = newcomer.tail("first\n" + "x\n" * 999 + "last", 2000)
        self.assertLessEqual(len(shown.splitlines()), 20)
        self.assertTrue(shown.endswith("last"))
        for log in ("@" * 9999, "@\n" * 9999, "@@@@@@@@\n" * 9999):
            all_bad = {s: dict.fromkeys(newcomer.STEPS, log) for s in newcomer.SYSTEMS}
            self.assertLess(len(newcomer.describe(all_bad, LINK)), 65536)

    def test_a_log_is_not_read_again_once_the_shown_lines_are_there(self):
        log = "".join(f"line {i}\r\n" for i in range(1000))
        with patch.object(newcomer, "visible", wraps=newcomer.visible) as cleaned:
            shown = newcomer.tail(log, 2000)
        self.assertEqual(shown.splitlines(), [f"    line {i}" for i in range(980, 1000)])
        self.assertEqual(cleaned.call_count, 1)

    def test_identical_failures_on_every_system_are_described_once(self):
        same = {system: {"demo": "no Python anywhere"} for system in newcomer.SYSTEMS}
        issue = newcomer.describe(same, LINK)
        visible = issue.split("-->\n", 1)[1]
        self.assertEqual(visible.count("no Python anywhere"), 1)
        self.assertEqual(visible.count(newcomer.STEPS["demo"]), 1)
        for system in newcomer.SYSTEMS:
            self.assertIn(system, visible)

    def test_a_log_shared_by_every_system_is_not_cut_as_if_written_for_each(self):
        log = "the cause\n" + "x" * 1500
        issue = newcomer.describe({system: {"demo": log} for system in newcomer.SYSTEMS}, LINK)
        self.assertIn("    the cause\n    " + "x" * 1500, issue)
        # Logs that all differ still fit.
        differ = {s: {step: f"{s} {step}" + "@" * 9999 for step in newcomer.STEPS} for s in newcomer.SYSTEMS}
        differ = {s: {step: log + f"{s} {step}" for step, log in failed.items()} for s, failed in differ.items()}
        self.assertLess(len(newcomer.describe(differ, LINK)), 65536)

    def test_a_shared_failure_log_is_written_once_when_failure_sets_differ(self):
        failing = {
            system: {"demo": "the same failure log", "install": f"only on {system}"}
            for system in newcomer.SYSTEMS
        }
        visible = newcomer.describe(failing, LINK).split("-->\n", 1)[1]
        self.assertEqual(visible.count("the same failure log"), 1)
        self.assertEqual(visible.count("The same log as for"), len(newcomer.SYSTEMS) - 1)
        for system in newcomer.SYSTEMS:
            self.assertIn(system, visible)

    def test_a_reference_to_a_shared_log_names_one_system_of_its_group(self):
        systems = list(newcomer.SYSTEMS)
        alike, others = systems[:12], systems[12:]
        failing = {system: {"demo": "the same failure log"} for system in alike}
        failing.update({system: {"demo": "the same failure log", "install": f"only on {system}"}
                        for system in others})
        lines = newcomer.describe(failing, LINK).splitlines()
        self.assertIn("### " + ", ".join(alike), lines)
        references = [line for line in lines if "The same log as for" in line]
        self.assertEqual(references, [f"    The same log as for {alike[0]} above."] * len(others))
        named = sum(system in line for line in references for system in systems)
        self.assertLessEqual(10 * named, len(alike) * len(others))

    def test_a_log_shared_by_different_steps_is_only_tailed_once(self):
        log = "the same failure log"
        failing = {FEDORA: {"install": log, "demo": log}}
        with patch.object(newcomer, "tail", wraps=newcomer.tail) as tail:
            visible = newcomer.describe(failing, LINK).split("-->\n", 1)[1]
        tail.assert_called_once_with(log, 2000)
        self.assertEqual(visible.count(log), 1)
        self.assertEqual(visible.count("The same log as for"), 1)
        for step in failing[FEDORA]:
            self.assertIn(newcomer.STEPS[step], visible)

    def test_a_comment_does_not_repeat_the_logs_its_issue_has(self):
        failing = {system: {"demo": f"{system}\n" + "%" * 2000} for system in newcomer.SYSTEMS}
        before = {system: failed for system, failed in failing.items() if system != FEDORA}
        whole = newcomer.describe(failing, LINK)
        said = [newcomer.describe(before, LINK)]
        ((_, route, comment),) = newcomer.decide(failing, [(3, said)], LINK)
        self.assertEqual(route, "issues/3/comments")
        body = comment["body"]
        self.assertLessEqual(10 * body.count("%"), whole.count("%"))
        # What is new keeps its log, and every failure is still named.
        self.assertIn(f"### {FEDORA}\n\n{newcomer.STEPS['demo']}\n\n    %%%", body)
        self.assertEqual(newcomer.latest([body]), newcomer.state(failing))
        visible = body.split("-->\n", 1)[1]
        for system in newcomer.SYSTEMS:
            self.assertIn(system, visible)
        # A state that cannot be read hides nothing.
        for last in ("old", "[]", '{"Fedora on Arm": 1}'):
            with self.subTest(last=last):
                ((_, _, comment),) = newcomer.decide(failing, [(3, [f"<!-- newcomer {last} -->"])], LINK)
                self.assertEqual(comment["body"], whole)

    def test_a_new_log_with_the_placeholder_text_is_shown_as_a_log(self):
        failing = {FEDORA: {"demo": newcomer.SEEN}}
        ((_, _, comment),) = newcomer.decide(failing, [(3, ["<!-- newcomer {} -->"])], LINK)
        self.assertIn(f"{newcomer.STEPS['demo']}\n\n    {newcomer.SEEN}", comment["body"])

    def test_a_state_whose_steps_are_not_lists_hides_no_logs(self):
        failing = {FEDORA: {"demo": "no Python"}}
        last = '{"Fedora on Arm": {"demo": 1}}'
        said = [f"<!-- newcomer {last} -->"]
        ((_, _, comment),) = newcomer.decide(failing, [(3, said)], LINK)
        self.assertIn("    no Python", comment["body"])

    def test_an_empty_log_is_not_referenced_as_shown_above(self):
        failing = {
            FEDORA: {"demo": "", "install": "no curl"},
            DEBIAN: {"demo": "", "install": "no git"},
        }
        visible = newcomer.describe(failing, LINK).split("-->\n", 1)[1]
        self.assertNotIn("The same log as for", visible)

    def test_a_shared_blank_log_is_only_tailed_once(self):
        blank = "\x1b[0m" * 100
        failing = {
            system: {"demo": blank, "install": f"only on {system}"}
            for system in newcomer.SYSTEMS
        }
        calls = 0
        real_tail = newcomer.tail

        def counted(log, most):
            nonlocal calls
            if log == blank:
                calls += 1
            return real_tail(log, most)

        with patch.object(newcomer, "tail", counted):
            visible = newcomer.describe(failing, LINK).split("-->\n", 1)[1]
        self.assertEqual(calls, 1)
        self.assertNotIn("The same log as for", visible)

    def test_the_start_of_a_long_log_is_not_read(self):
        seen = []
        category = newcomer.unicodedata.category

        def counted(char):
            seen.append(char)
            return category(char)

        with patch.object(newcomer.unicodedata, "category", counted):
            shown = newcomer.tail("x" * 10000 + "\nlast", 100)
        self.assertTrue(shown.endswith("last"))
        self.assertLessEqual(len(seen), 100)

    def test_the_start_of_a_long_log_is_not_searched_for_escapes(self):
        searched = []

        class Counted(str):
            def rstrip(self, chars=None):
                return self

            def rfind(self, sub, start=0, end=None):
                found = super().rfind(sub, start, end)
                searched.append((len(self) if end is None else end) - (start if found < 0 else found))
                return found

        shown = newcomer.tail(Counted("x\n" * 5000 + "last"), 100)
        self.assertTrue(shown.endswith("last"))
        self.assertLessEqual(sum(searched), 100)

    def test_a_long_line_is_not_searched_again_as_the_window_grows(self):
        searched = []

        class Counted(str):
            def rstrip(self, chars=None):
                return self

            def rfind(self, sub, start=0, end=None):
                found = super().rfind(sub, start, end)
                searched.append((len(self) if end is None else end) - (start if found < 0 else found))
                return found

        log = Counted("error" + "\x00" * 10000)
        self.assertEqual(newcomer.tail(log, 100), "    error")
        # Once for the start of the line and once for each of the two escape bytes.
        self.assertLessEqual(sum(searched), 3 * len(log))

    def test_a_long_colored_line_is_not_searched_again_for_8_bit_escapes(self):
        searched = []

        class Counted(str):
            def rstrip(self, chars=None):
                return self

            def rfind(self, sub, start=0, end=None):
                found = super().rfind(sub, start, end)
                searched.append((len(self) if end is None else end) - (start if found < 0 else found))
                return found

        log = Counted("error" + "\x1b[0m" * 2500)
        self.assertEqual(newcomer.tail(log, 100), "    error")
        # Once for the start of the line, and a little for the nearest escape of each window.
        self.assertLessEqual(sum(searched), 2 * len(log))

    def test_noise_at_the_end_does_not_hide_the_log_or_leak_escape_text(self):
        for noise in ("\x1b[0m" * 100, "\x00" * 100):
            self.assertEqual(newcomer.tail("error\n" + noise, 100), "    error")
        shown = newcomer.tail("x" * 100 + "\x1b[31m" + "y" * 97, 100)
        self.assertEqual(shown, "    " + "x" * 3 + "y" * 97)

    def test_an_escape_with_an_intermediate_byte_leaves_no_text_behind(self):
        self.assertEqual(newcomer.tail("\x1b(B\x1b[mok", 100), "    ok")

    def test_a_stray_escape_before_a_sequence_leaves_no_text_behind(self):
        for sequence in ("\x1b[31m", "\x1b]52;c;c2VjcmV0\x07"):
            with self.subTest(sequence=sequence):
                self.assertEqual(newcomer.tail("an \x1b" + sequence + "error", 100), "    an error")
        shown = newcomer.tail("x" * 100 + "\x1b\x1b[31m" + "y" * 97, 100)
        self.assertEqual(shown, "    " + "x" * 3 + "y" * 97)

    def test_an_unfinished_color_escape_leaves_no_text_behind(self):
        for escape in ("\x1b[31", "\x9b31"):
            with self.subTest(escape=escape):
                self.assertEqual(newcomer.tail("error" + escape, 100), "    error")

    def test_an_unfinished_color_escape_before_more_output_leaves_no_text_behind(self):
        for escape in ("\x1b[31", "\x9b31"):
            for after in ("\n", "\r\n", "\x1b[0m\n"):
                with self.subTest(escape=escape, after=after):
                    self.assertEqual(newcomer.tail("error" + escape + after + "It took more", 100),
                                     "    error\n    It took more")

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

    def test_each_result_path_gets_one_check_before_resolution(self):
        with tempfile.TemporaryDirectory() as room:
            folder = Path(room) / FEDORA
            folder.mkdir()
            row = {"system": FEDORA, "failed": {}}
            (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            checks = []
            real_lstat, real_exists = Path.lstat, Path.exists

            def lstat(path):
                checks.append(path)
                return real_lstat(path)

            def exists(path):
                checks.append(path)
                return real_exists(path)

            with patch.object(Path, "lstat", lstat), patch.object(Path, "exists", exists):
                self.assertEqual(list(newcomer.received(room)), [row])
            self.assertEqual([path for path in checks if path.name == "result.json"],
                             [Path(room) / system / "result.json" for system in newcomer.SYSTEMS])

    def test_result_file_types_are_not_checked_again(self):
        row = {"system": FEDORA, "failed": {}}
        checks = []
        real_is_file = Path.is_file

        def is_file(path):
            checks.append(path)
            return real_is_file(path)

        with tempfile.TemporaryDirectory() as room:
            folder = Path(room) / FEDORA
            folder.mkdir()
            (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            other = Path(room) / DEBIAN
            other.mkdir()
            (other / "result.json").mkdir()
            with patch.object(Path, "is_file", is_file), contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(list(newcomer.received(room)), [row])
        self.assertEqual(checks, [])

    def test_rejected_result_types_need_no_path_resolution(self):
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(io.StringIO()):
            for system in newcomer.SYSTEMS:
                folder = Path(room) / system
                folder.mkdir()
                (folder / "result.json").mkdir()
            resolved = []
            real_resolve = Path.resolve

            def resolve(path, *args, **kwargs):
                resolved.append(path)
                return real_resolve(path, *args, **kwargs)

            with patch.object(Path, "resolve", resolve):
                self.assertEqual(list(newcomer.received(room)), [])
            self.assertEqual(resolved, [Path(room)])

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
        real_open = Path.open

        def counted_scandir(*args, **kwargs):
            nonlocal scans
            scans += 1
            return real_scandir(*args, **kwargs)

        def counted_open(path, *args, **kwargs):
            nonlocal reads
            reads += 1
            return real_open(path, *args, **kwargs)

        with tempfile.TemporaryDirectory() as room:
            folder = Path(room) / FEDORA
            folder.mkdir()
            (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            for i in range(50):
                nested = folder / f"sub{i}"
                nested.mkdir()
                (nested / "result.json").write_text(json.dumps(row), encoding="utf-8")
            with patch.object(os, "scandir", counted_scandir), \
                    patch.object(Path, "open", counted_open), \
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
                self.assertIn(f"Cannot read {Path(room) / FEDORA / 'result.json'}", issue["body"])
                self.assertIn("Fix the cause above, then run the workflow again.", issue["body"])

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
            real_lstat = Path.lstat

            def lstat(path):
                if path == blocked:
                    raise PermissionError(13, "Permission denied", str(path))
                return real_lstat(path)

            with patch.object(Path, "lstat", lstat):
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

    def test_a_result_hard_link_cannot_read_another_jobs_file(self):
        row = {"system": FEDORA, "failed": {}}
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(io.StringIO()):
            outside = Path(room) / "other-job.json"
            outside.write_text(json.dumps(row), encoding="utf-8")
            folder = Path(room) / "results" / FEDORA
            folder.mkdir(parents=True)
            os.link(outside, folder / "result.json")
            with patch.object(Path, "open", side_effect=AssertionError("must not read another job")):
                self.assertEqual(list(newcomer.received(folder.parent)), [])

    def test_a_result_larger_than_any_that_try_writes_is_not_read(self):
        # Nothing else fails when there is no result, so these are the most logs at once.
        steps = [step for step in newcomer.STEPS if step != "result"]
        largest = {"system": DEBIAN, "failed": dict.fromkeys(steps, "\U0001f600" * newcomer.MOST)}
        flood = {"system": FEDORA, "failed": {"demo": "x" * 10**6}}
        errors = {}
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(io.StringIO()):
            for row in (largest, flood):
                folder = Path(room) / row["system"]
                folder.mkdir()
                (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            self.assertEqual(list(newcomer.received(room, errors)), [largest])
        self.assertEqual(list(errors), [FEDORA])
        self.assertIn("larger than any result", errors[FEDORA])

    def test_a_result_that_grows_after_lstat_is_rejected(self):
        row = {"system": FEDORA, "failed": {}}
        other = {"system": DEBIAN, "failed": {}}
        errors = {}
        limit = 12 * newcomer.MOST * len(newcomer.STEPS)
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(io.StringIO()):
            for result in (row, other):
                folder = Path(room) / result["system"]
                folder.mkdir()
                (folder / "result.json").write_text(json.dumps(result), encoding="utf-8")
            growing = Path(room) / FEDORA / "result.json"
            real_lstat = Path.lstat

            def lstat(path):
                meta = real_lstat(path)
                if path == growing:
                    # Valid JSON still, but now larger than the metadata says.
                    with path.open("ab") as file:
                        file.write(b" " * (limit + 1))
                return meta

            with patch.object(Path, "lstat", lstat):
                self.assertEqual(list(newcomer.received(room, errors)), [other])
        self.assertEqual(list(errors), [FEDORA])
        self.assertIn("larger than any result", errors[FEDORA])

    def test_a_result_symlink_cannot_read_another_file_in_its_folder(self):
        row = {"system": FEDORA, "failed": {"demo": "not a result log"}}
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(io.StringIO()):
            folder = Path(room) / FEDORA
            folder.mkdir()
            (folder / "spool-demo.json").write_text(json.dumps(row), encoding="utf-8")
            (folder / "result.json").symlink_to("spool-demo.json")
            self.assertEqual(list(newcomer.received(room)), [])

    def test_a_result_symlink_cannot_read_another_systems_file(self):
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(io.StringIO()):
            folder = Path(room) / FEDORA
            folder.mkdir()
            other = Path(room) / DEBIAN
            other.mkdir()
            (other / "result.json").write_text(json.dumps({"system": FEDORA, "failed": {}}), encoding="utf-8")
            (folder / "result.json").symlink_to(other / "result.json")
            self.assertEqual(list(newcomer.received(room)), [])

    @unittest.skipIf(not hasattr(os, "mkfifo"), "needs a named pipe")
    def test_a_result_that_is_not_a_regular_file_is_not_opened(self):
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(io.StringIO()):
            folder = Path(room) / FEDORA
            folder.mkdir()
            os.mkfifo(folder / "result.json")
            reads = []

            def opening(path, *args, **kwargs):
                reads.append(path)
                raise OSError("read would block")

            with patch.object(Path, "open", opening):
                self.assertEqual(list(newcomer.received(room)), [])
            self.assertEqual(reads, [])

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

    def test_page_names_are_only_made_until_the_newest_state(self):
        marker = "<!-- newcomer {} -->"
        issue = {"number": 3, "body": "<!-- newcomer old -->", "comments": 100000}
        generated = []

        def counted(*args):
            for page in range(*args):
                generated.append(page)
                yield page

        with patch.object(newcomer, "range", counted, create=True), \
                patch.object(newcomer, "written", return_value=[{"body": marker}]) as written:
            self.assertEqual(newcomer.thread(issue), [marker])
        written.assert_called_once_with("issues/3/comments?page=1000&")
        self.assertEqual(generated, [1000])

    def test_a_thread_keeps_only_its_newest_state(self):
        marker = "<!-- newcomer {} -->"
        body = "<!-- newcomer old -->\n" + "x" * 20000
        comment = body + "\n" + marker
        issue = {"number": 3, "body": body, "comments": 1}
        with patch.object(newcomer, "written", return_value=[{"body": comment}]):
            said = newcomer.thread(issue)
        self.assertEqual(said, ["<!-- newcomer old -->"])
        self.assertEqual(newcomer.latest(said), "old")
        self.assertLessEqual(10 * sum(map(len, said)), len(body) + len(comment))

    def test_a_thread_without_a_comment_count_keeps_only_its_newest_state(self):
        marker = "<!-- newcomer {} -->"
        issue = {"number": 3, "body": "<!-- newcomer old -->"}
        comments = [{"body": "Someone looks into it."} for _ in range(1000)]
        comments.append({"body": marker})
        with patch.object(newcomer, "written", return_value=comments) as written:
            said = newcomer.thread(issue)
        written.assert_called_once_with("issues/3/comments?")
        self.assertEqual(said, [marker])
        self.assertEqual(newcomer.latest(said), "{}")
        self.assertLessEqual(10 * len(said), len(comments) + 1)
        with patch.object(newcomer, "written", return_value=[{"body": "No state here."}]):
            self.assertEqual(newcomer.thread({"number": 4, "body": "Other issue"}),
                             [])

    def test_a_thread_without_a_count_stops_checking_at_the_newest_state(self):
        marker = "<!-- newcomer {} -->"
        issue = {"number": 3, "body": "<!-- newcomer old -->"}
        comments = [{"body": "Someone looks into it."} for _ in range(1000)]
        comments.append({"body": marker})
        checked = []
        real_state = newcomer.STATE

        class Counted:
            def match(self, text):
                checked.append(text)
                return real_state.match(text)

        with patch.object(newcomer, "written", return_value=comments), \
                patch.object(newcomer, "STATE", Counted()):
            self.assertEqual(newcomer.thread(issue), [marker])
        self.assertEqual(checked, [marker])

    def test_a_state_line_copied_into_a_comment_does_not_count(self):
        marker = "<!-- newcomer {} -->"
        copied = {"body": 'A release failed:\n<!-- newcomer {"copied": []} -->'}
        for count in (1, None):
            issue = {"number": 3, "body": marker, "comments": count}
            with self.subTest(count=count), patch.object(newcomer, "written", return_value=[copied]):
                self.assertEqual(newcomer.thread(issue), [marker])

    def test_a_later_copied_state_in_a_comment_does_not_count(self):
        marker = '<!-- newcomer {"real": []} -->'
        copied = '<!-- newcomer {"copied": []} -->'
        comment = {"body": marker + "\r\nA release failed:\n" + copied}
        for count in (1, None):
            issue = {"number": 3, "body": "<!-- newcomer {} -->", "comments": count}
            with self.subTest(count=count), patch.object(newcomer, "written", return_value=[comment]):
                self.assertEqual(newcomer.latest(newcomer.thread(issue)), '{"real": []}')

    def test_a_state_line_copied_further_down_an_issue_does_not_count(self):
        bad = newcomer.trouble(results(Fedora={"demo": "no Python"}))
        body = newcomer.describe(bad, LINK) + "\n\nQuoted from elsewhere:\n<!-- newcomer {} -->"
        for count in (0, None):
            rows = [{"number": 3, "body": body, "comments": count}]
            with self.subTest(count=count), patch.object(newcomer, "written", return_value=[]):
                self.assertEqual(newcomer.decide(bad, newcomer.threads(rows, bad), LINK), [])

    def test_an_issue_that_starts_with_no_state_has_none(self):
        body = "A release failed:\n<!-- newcomer {} -->"
        for count in (0, None):
            issue = {"number": 3, "body": body, "comments": count}
            with self.subTest(count=count), patch.object(newcomer, "written", return_value=[]):
                self.assertIsNone(newcomer.latest(newcomer.thread(issue)))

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

    def test_logs_in_issues_and_comments_are_not_read_back(self):
        rows = results(Fedora={"demo": "x" * 2000})
        body = newcomer.describe(newcomer.trouble(rows), LINK)
        issue = {"number": 3, "body": body, "comments": 100}
        read, sent = 0, []

        def github(route, *options, **more):
            nonlocal read
            if "input" in more:
                sent.append(route)
                return ""
            told = [issue] if route.startswith("issues?") else [issue] * 100
            if 'split("\\n")[0]' in options[-1]:
                told = [{**row, "body": row["body"].split("\n")[0]} for row in told]
            text = "\n".join(map(json.dumps, told))
            read += len(text)
            return text

        with tempfile.TemporaryDirectory() as room, patch.object(newcomer, "github", github), \
                patch.dict(os.environ, GITHUB_RUN_ID="7"), contextlib.redirect_stdout(io.StringIO()):
            for row in rows:
                folder = Path(room) / row["system"]
                folder.mkdir()
                (folder / "result.json").write_text(json.dumps(row), encoding="utf-8")
            self.assertIsNone(newcomer.main(["report", room]))
        self.assertEqual(sent, [])
        self.assertGreater(read, 0)
        self.assertLessEqual(10 * read, 101 * len(body))

    def test_pull_requests_are_not_read_as_issues(self):
        seen = []

        def github(route, *options, **more):
            seen.append(options[-1])
            return ""

        with patch.object(newcomer, "github", github):
            self.assertEqual(newcomer.written("issues?state=open&direction=asc&"), [])
        self.assertIn(".pull_request == null", seen[0])

    def test_a_failed_github_read_is_retried_but_a_write_is_not(self):
        error = newcomer.subprocess.CalledProcessError(1, ["gh", "api"], stderr="connection reset")
        calls = []

        def check_output(argv, **kwargs):
            calls.append(argv)
            if len(calls) == 1 or "--method" in argv:
                raise error
            return '{"number": 3, "body": "", "comments": 0}\n'

        with patch.object(newcomer.subprocess, "check_output", check_output):
            self.assertEqual(newcomer.written("issues?"),
                             [{"number": 3, "body": "", "comments": 0}])
            with self.assertRaises(newcomer.subprocess.CalledProcessError):
                newcomer.github("issues/3/comments", "--method", "POST", input="{}")
        self.assertEqual(len(calls), 3)

    def test_closing_an_issue_is_tried_again_after_a_dropped_connection(self):
        error = newcomer.subprocess.CalledProcessError(1, ["gh", "api"], stderr="connection reset")
        with patch.object(newcomer.subprocess, "check_output", side_effect=[error, "closed"]) as call:
            told = newcomer.github("issues/3", "--method", "PATCH", "--input", "-", input='{"state": "closed"}')
        self.assertEqual(told, "closed")
        self.assertEqual(call.call_count, 2)
        self.assertEqual(call.call_args_list[0], call.call_args_list[1])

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
                self.assertIn("Set it to the numeric GitHub Actions run ID", message)
                self.assertIn("then run report again", message)

    def test_a_missing_report_folder_cannot_control_the_run_log(self):
        folder = "missing\n::error::bad\nx ##[add-mask]secret\x1b]52;c;c2VjcmV0\x07"
        with patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                patch.object(Path, "is_dir", return_value=False), \
                patch.object(newcomer, "github", side_effect=AssertionError("should not call GitHub")):
            message = newcomer.main(["report", folder])
        self.assertIn("is not a directory", message)
        self.assertIn(":\u200b:error:\u200b:bad", message)
        self.assertIn("##\u200b[add-mask]secret", message)
        for control in ("::", "##[", "\x1b", "\x07", "c2VjcmV0"):
            self.assertNotIn(control, message)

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

    def test_a_failed_report_says_how_to_retry_with_saved_results(self):
        with tempfile.TemporaryDirectory() as room, patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                patch.object(newcomer, "github", side_effect=RuntimeError("connection reset")):
            message = newcomer.main(["report", room])
        self.assertIn("connection reset", message)
        self.assertIn("Fix the GitHub error above", message)
        self.assertIn("then run report again with the same result directory", message)

    def test_report_explains_when_github_returns_invalid_json(self):
        with tempfile.TemporaryDirectory() as room, patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                patch.object(newcomer, "github", return_value="{bad"):
            message = newcomer.main(["report", room])
        self.assertIn("Cannot reach GitHub:", message)

    def test_report_explains_when_github_returns_malformed_rows(self):
        for row in (None, [], {"number": 3, "body": None}):
            with self.subTest(row=row), tempfile.TemporaryDirectory() as room, \
                    patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                    patch.object(newcomer, "github", return_value=json.dumps(row) + "\n"):
                message = newcomer.main(["report", room])
            self.assertIn("Cannot reach GitHub:", message)
            self.assertIn("without a text body", message)
            self.assertIn("then run report again with the same result directory", message)

    def test_report_explains_when_github_returns_an_invalid_issue_number(self):
        for number in (None, 0, -1, True, "3"):
            row = {"body": "<!-- newcomer {} -->", "comments": 0}
            if number is not None:
                row["number"] = number
            with self.subTest(number=number), tempfile.TemporaryDirectory() as room, \
                    patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                    patch.object(newcomer, "github", return_value=json.dumps(row) + "\n") as github:
                message = newcomer.main(["report", room])
            self.assertIn("GitHub returned an invalid issue number", message)
            self.assertIn("then run report again with the same result directory", message)
            self.assertEqual(github.call_count, 1)

    def test_report_explains_when_github_returns_an_invalid_comment_count(self):
        for count in ("1", -1, True, []):
            row = {"number": 3, "body": "<!-- newcomer {} -->", "comments": count}
            with self.subTest(count=count), tempfile.TemporaryDirectory() as room, \
                    patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                    patch.object(newcomer, "github", return_value=json.dumps(row) + "\n") as github:
                message = newcomer.main(["report", room])
            self.assertIn("GitHub returned an invalid comment count", message)
            self.assertIn("then run report again with the same result directory", message)
            self.assertEqual(github.call_count, 1)

    def test_report_includes_gh_stderr_when_github_call_fails(self):
        error = newcomer.subprocess.CalledProcessError(1, ["gh", "api"], stderr="gh: HTTP 403: rate limit exceeded\n")
        with tempfile.TemporaryDirectory() as room, patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                patch.object(newcomer.subprocess, "check_output", side_effect=error) as call:
            message = newcomer.main(["report", room])
        self.assertEqual(call.call_args.kwargs["stderr"], newcomer.subprocess.PIPE)
        self.assertIn("Cannot reach GitHub:", message)
        self.assertIn("gh: HTTP 403: rate limit exceeded", message)

    def test_github_errors_cannot_issue_workflow_commands(self):
        text = "\x1b]52;c;c2VjcmV0\x07\n:\x1b[0m:error::bad\nx ##[add-mask]secret\x08\r"
        errors = (RuntimeError(text),
                  newcomer.subprocess.CalledProcessError(1, ["gh"], stderr=text))
        for error in errors:
            with self.subTest(error=type(error).__name__), tempfile.TemporaryDirectory() as room, \
                    patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                    patch.object(newcomer, "github", side_effect=error):
                message = newcomer.main(["report", room])
            self.assertIn("Cannot reach GitHub:", message)
            self.assertIn(":\u200b:error:\u200b:bad", message)
            self.assertIn("##\u200b[add-mask]secret", message)
            self.assertNotIn("::", message)
            self.assertNotIn("##[", message)
            for control in ("\x1b", "\x07", "\x08", "\r"):
                self.assertNotIn(control, message)
            self.assertNotIn("c2VjcmV0", message)

    def test_report_includes_gh_stderr_when_github_call_times_out(self):
        error = newcomer.subprocess.TimeoutExpired(["gh", "api"], 60, stderr=b"gh: waiting on rate limit\n")
        with tempfile.TemporaryDirectory() as room, patch.dict(os.environ, GITHUB_RUN_ID="7"), \
                patch.object(newcomer.subprocess, "check_output", side_effect=error):
            message = newcomer.main(["report", room])
        self.assertIn("Cannot reach GitHub:", message)
        self.assertIn("gh: waiting on rate limit", message)

    def test_result_read_errors_cannot_control_the_log_terminal(self):
        log = io.StringIO()
        text = "\x1b]52;c;c2VjcmV0\x07\x1b[31merror\x1b[0m\x08\r:\x1b[0m:error::bad"
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(log):
            folder = Path(room) / FEDORA
            folder.mkdir()
            (folder / "result.json").write_text("{}", encoding="utf-8")
            with patch.object(Path, "open", side_effect=OSError(text)):
                self.assertEqual(list(newcomer.received(room)), [])
        out = log.getvalue()
        self.assertIn("error\n:\u200b:error:\u200b:bad", out)
        for control in ("\x1b", "\x07", "\x08", "\r", "::"):
            self.assertNotIn(control, out)
        self.assertNotIn("c2VjcmV0", out)

    def test_result_read_errors_cannot_issue_workflow_commands(self):
        log = io.StringIO()
        with tempfile.TemporaryDirectory() as room, contextlib.redirect_stdout(log):
            folder = Path(room) / FEDORA
            folder.mkdir()
            (folder / "result.json").write_text("{}", encoding="utf-8")
            with patch.object(Path, "open", side_effect=OSError("::error::bad\nx ##[add-mask]secret")):
                self.assertEqual(list(newcomer.received(room)), [])
        out = log.getvalue()
        self.assertIn("Cannot read ", out)
        self.assertIn(":\u200b:error:\u200b:bad", out)
        self.assertIn("##\u200b[add-mask]secret", out)
        self.assertNotIn("::", out)
        self.assertNotIn("##[", out)


class MainTests(unittest.TestCase):
    def test_a_command_that_cannot_start_says_how_to_retry(self):
        error = FileNotFoundError(2, "No such file or directory", "sh")
        with patch.object(newcomer.subprocess, "run", side_effect=error), \
                contextlib.redirect_stdout(io.StringIO()):
            code, out, log = newcomer.start("sh", "-c", "installer")
        self.assertEqual((code, out), (1, ""))
        self.assertIn(str(error), log)
        self.assertIn("Fix the command error above, then run try again.", log)

    def test_a_full_temporary_directory_keeps_the_failures_found_before(self):
        def spool(words):
            if words == "--version":
                return 0, "spool 9.8.6", "old version\n"
            return newcomer.start("spool", words)

        person = unittest.mock.Mock(app=None)
        person.install.return_value = (0, ["spool"], "")
        person.verify.return_value = (0, "", "")
        person.spool.side_effect = spool
        with patch.object(tempfile, "TemporaryFile", side_effect=OSError("No space left on device")), \
                contextlib.redirect_stdout(io.StringIO()):
            failed = newcomer.attempt(person, "v9.8.7")
        self.assertEqual(list(failed), ["version", "demo"])
        self.assertIn("old version", failed["version"])
        self.assertIn("$ spool up spool-demo\n", failed["demo"])
        self.assertIn("No space left on device", failed["demo"])
        self.assertIn("Fix the temporary directory, then run try again.", failed["demo"])

    def test_a_failed_prerequisite_command_says_how_to_retry(self):
        with patch.object(newcomer, "start", return_value=(1, "", "$ gh api\nNo such file or directory: gh\n")):
            with self.assertRaises(RuntimeError) as raised:
                newcomer.need("gh", "api")
        message = str(raised.exception)
        self.assertIn("Cannot get ready:", message)
        self.assertIn("No such file or directory: gh", message)
        self.assertIn("Fix the command error above, then run try again.", message)

    def test_a_silent_command_failure_says_what_happened_and_how_to_retry(self):
        def run(argv, **options):
            return newcomer.subprocess.CompletedProcess(argv, 7)

        with patch.object(newcomer.subprocess, "run", run), contextlib.redirect_stdout(io.StringIO()):
            code, out, log = newcomer.start("installer")
        self.assertEqual((code, out), (7, ""))
        self.assertIn("$ installer\nIt exited 7 without output. "
                      "Fix what made it fail, then run try again.\n", log)

    def test_output_without_a_line_end_does_not_hide_the_error(self):
        def run(argv, **options):
            options["stdout"].write(b"Downloading\x1b]0;spool")
            options["stderr"].write(b"curl: (28) timed out\n")
            return newcomer.subprocess.CompletedProcess(argv, 1)

        with patch.object(newcomer.subprocess, "run", run), contextlib.redirect_stdout(io.StringIO()):
            code, out, log = newcomer.start("installer")
        self.assertEqual((code, out), (1, "Downloading\x1b]0;spool"))
        self.assertEqual(newcomer.tail(log, 2000),
                         "    $ installer\n    Downloading\n    curl: (28) timed out")

    def test_a_timed_out_command_keeps_output_and_says_how_to_retry(self):
        def run(argv, **options):
            options["stdout"].write(b"download stalled\n")
            raise newcomer.subprocess.TimeoutExpired(argv, options["timeout"])

        with patch.object(newcomer.subprocess, "run", run), contextlib.redirect_stdout(io.StringIO()):
            code, out, log = newcomer.start("curl", "https://spool.ashlr.ai/install.sh")
        self.assertEqual((code, out), (1, "download stalled\n"))
        self.assertIn("$ curl https://spool.ashlr.ai/install.sh", log)
        self.assertIn("download stalled", log)
        self.assertIn(f"It took more than {newcomer.SECONDS} seconds.", log)
        self.assertIn("Check the command and output above for the cause of the delay, then run try again.", log)

    def test_one_failed_release_lookup_is_tried_again(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(room.name)
        replies = [(1, "", "connection reset\n"), (0, "v9.8.7\n", "")]
        with patch.object(newcomer, "start", side_effect=replies), patch.object(newcomer, "Person"), \
                patch.object(newcomer, "attempt", return_value={}) as attempt:
            self.assertIsNone(newcomer.main(["try", FEDORA]))
        self.assertEqual(attempt.call_args.args[1], "v9.8.7")

    def test_one_dropped_connection_while_getting_ready_is_tried_again(self):
        dropped = (1, "", "connection reset\n")
        replies = [dropped, (0, "box\n", ""), dropped, (0, "", "")]
        with patch.object(newcomer, "start", side_effect=replies) as start, \
                patch.object(tempfile, "mkdtemp", return_value="room"):
            person = newcomer.Person("sh", "alpine:3.22", None)
        self.assertEqual(person.container, "box")
        self.assertEqual(start.call_count, 4)

    def test_a_timed_out_container_start_does_not_start_a_second_one(self):
        containers = []

        def start(*argv, **options):
            if argv[:2] == ("docker", "run"):
                name = argv[argv.index("--name") + 1] if "--name" in argv else str(len(containers))
                if name in containers:
                    return 1, "", "The container name is already in use.\n"
                containers.append(name)
                if len(containers) == 1:
                    return 1, "", f"It took more than {newcomer.SECONDS} seconds.\n"
                return 0, name + "\n", ""
            if argv[:2] == ("docker", "start"):
                return 0, argv[2] + "\n", ""
            return 0, "", ""

        with patch.object(newcomer, "start", start), \
                patch.object(tempfile, "mkdtemp", return_value="room"):
            person = newcomer.Person("sh", "alpine:3.22", None)
        self.assertEqual(person.container, containers[0])
        self.assertEqual(len(containers), 1)

    def test_every_step_in_a_container_reaches_the_docker_that_made_it(self):
        hosts = []

        def start(*argv, **options):
            hosts.append((argv[0], options.get("env", os.environ).get("DOCKER_HOST")))
            return 0, "box\n", ""

        with patch.object(newcomer, "start", start), \
                patch.dict(os.environ, DOCKER_HOST="unix:///rootless.sock"), \
                patch.object(tempfile, "mkdtemp", return_value="room"):
            newcomer.Person("sh", "alpine:3.22", None).spool("--version")
            self.assertEqual(hosts, [("docker", "unix:///rootless.sock")] * 3)
            hosts.clear()
            newcomer.Person("sh", None, None).spool("--version")
        self.assertEqual(hosts, [("sh", None)])

    def test_a_container_that_was_never_made_reports_why_docker_run_failed(self):
        def start(*argv, **options):
            said = "image pull failed" if argv[:2] == ("docker", "run") else "No such container"
            return 1, "", said + "\n"

        with patch.object(newcomer, "start", start), \
                patch.object(tempfile, "mkdtemp", return_value="room"):
            with self.assertRaisesRegex(RuntimeError, "image pull failed"):
                newcomer.Person("sh", "alpine:3.22", None)

    def test_plain_output_is_not_walked_character_by_character(self):
        steps = []

        class Counted(str):
            def __iter__(self):
                for char in str.__iter__(self):
                    steps.append(char)
                    yield char

        text = Counted("plain output " * 1000)
        self.assertEqual(newcomer.visible(text), text)
        self.assertEqual(steps, [])

    def test_one_unusual_character_does_not_make_the_whole_log_be_walked(self):
        steps = []

        class Counted(str):
            def __iter__(self):
                for char in str.__iter__(self):
                    steps.append(char)
                    yield char

        plain = "plain output\n" * 1000
        self.assertEqual(newcomer.visible(Counted(plain + "\u2713\u202e")), plain + "\u2713")
        self.assertEqual(len(steps), 0)

    def test_plain_output_needs_no_escape_or_line_end_scans(self):
        scans = []
        real_escapes = newcomer.ESCAPES

        class Counted(str):
            def replace(self, old, new, count=-1):
                scans.append(len(self))
                return Counted(super().replace(old, new, count))

        class Escapes:
            def sub(self, replacement, text):
                scans.append(len(text))
                return Counted(real_escapes.sub(replacement, text))

        text = "plain output\n" * 1000
        with patch.object(newcomer, "ESCAPES", Escapes()):
            self.assertEqual(newcomer.plain(text), text)
        self.assertEqual(scans, [])

    def test_visible_only_drops_control_characters(self):
        self.assertEqual(newcomer.visible("a\rb"), "ab")
        self.assertEqual(newcomer.visible("\x1b[31mhi"), "[31mhi")

    def test_repeated_unicode_characters_need_one_category_lookup_each(self):
        text = "é界\u202e" * 1000
        with patch.object(newcomer.unicodedata, "category", wraps=newcomer.unicodedata.category) as category:
            self.assertEqual(newcomer.visible(text), "é界" * 1000)
        self.assertEqual(category.call_count, 3)
        self.assertEqual({call.args[0] for call in category.call_args_list}, set(text))

    def test_a_failed_app_install_does_not_claim_the_app_is_missing(self):
        person = unittest.mock.Mock(app=newcomer.MAC)
        person.install.side_effect = [(0, ["spool"], ""), (0, ["spool"], ""), (1, None, "disk full\n")]
        person.spool.side_effect = [(0, "spool 9.8.7", ""), (0, '{"status":"verified","promoted":true}', "")]
        person.verify.return_value = (0, "", "")
        self.assertEqual(newcomer.attempt(person, "v9.8.7"), {"app": "disk full\n"})

    def test_a_demo_with_json_nested_too_deep_keeps_the_other_failures(self):
        person = unittest.mock.Mock(app=None)
        person.install.return_value = (0, ["spool"], "")
        person.spool.side_effect = [(0, "spool 9.8.6", ""), (0, "[" * 10**6, "demo log\n")]
        person.verify.return_value = (0, "", "")
        failed = newcomer.attempt(person, "v9.8.7")
        self.assertEqual(list(failed), ["version", "demo"])
        self.assertIn("demo log\nIt exited 0, without JSON", failed["demo"])

    def test_a_repeat_install_says_what_it_changed_and_what_it_has_to_do(self):
        first = ["/spool", 1, "digest", 493, 2]
        for second, did in ((["/spool", 1, "digest", 448, 2], "changed the file's mode"),
                            (["/spool", 3, "other", 493, 4],
                             "changed the file's modification time, checksum, change time"),
                            (None, "removed the file")):
            with self.subTest(did=did):
                person = unittest.mock.Mock()
                person.install.return_value = (0, second, "installed\n")
                log = newcomer.repeat(person, "line", "/spool", first)
                self.assertIn("installed\nBefore: ", log)
                self.assertIn(f"It exited 0, and {did}. The line has to leave an installed file as it is.", log)

    def test_a_failed_repeat_install_adds_only_what_was_there_before_and_after(self):
        first = ["/spool", 1, "digest", 493, 2]
        person = unittest.mock.Mock()
        person.install.return_value = (1, None, "disk full\n")
        person.look.return_value = first
        self.assertEqual(newcomer.repeat(person, "line", "/spool", first),
                         f"disk full\nBefore: {first}\nAfter:  {first}")

    def test_plain_output_needs_no_unicode_category_lookups(self):
        plain = "plain output " * 1000
        with patch.object(newcomer.unicodedata, "category", wraps=newcomer.unicodedata.category) as category:
            self.assertEqual(newcomer.visible(plain + "\u202e"), plain)
        self.assertEqual(category.call_count, 1)
        category.assert_called_once_with("\u202e")

    def test_command_output_cannot_control_the_log_terminal(self):
        text = "\x1b]52;c;c2VjcmV0\x07\x1b[31merror\x1b[0m\x08\n::error::bad\n"
        printed = io.StringIO()

        def run(argv, **options):
            options["stdout"].write(text.encode("utf-8"))
            return newcomer.subprocess.CompletedProcess(argv, 0)

        with patch.object(newcomer.subprocess, "run", run), contextlib.redirect_stdout(printed):
            code, out, log = newcomer.start("spool", "--version")
        self.assertEqual((code, out), (0, text))
        self.assertIn(text, log)
        self.assertEqual(printed.getvalue(), "$ spool --version\nerror\n:\u200b:error:\u200b:bad\n\n\n")

    def test_malformed_inspection_fields_are_reported(self):
        person = newcomer.Person.__new__(newcomer.Person)
        person.inside, person.python, person.at = [], sys.executable, {}
        for reply in ('1', 'null', '{}', '["/spool"]',
                      '[null, 1, "digest", 493, 2]',
                      '["/spool", "bad", "digest", 493, 2]',
                      '["/spool", 1, null, 493, 2]'):
            with self.subTest(reply=reply), patch.object(newcomer, "need", return_value=reply):
                with self.assertRaisesRegex(RuntimeError, "Cannot inspect /spool"):
                    person.look("/spool")

    def test_one_failed_origin_check_is_tried_again(self):
        person = newcomer.Person.__new__(newcomer.Person)
        person.inside = []
        replies = [(1, "", "connection reset\n"), (0, "verified", "")]
        with patch.object(newcomer, "start", side_effect=replies) as start:
            self.assertEqual(person.verify("spool"), (0, "verified", ""))
        self.assertEqual(start.call_args_list[0], start.call_args_list[1])

    def test_an_inspected_path_cannot_be_an_attestation_option(self):
        person = newcomer.Person.__new__(newcomer.Person)
        person.inside = []
        with patch.object(newcomer, "start", return_value=(0, "", "")) as start:
            person.verify("--help")
        argv = start.call_args.args
        self.assertEqual(argv[:3], ("gh", "attestation", "verify"))
        self.assertEqual(argv[3], os.path.abspath("--help"))
        self.assertIn("--deny-self-hosted-runners", argv)

    def test_result_write_errors_cannot_control_the_run_log(self):
        text = "\x1b]52;c;c2VjcmV0\x07\n::error::bad\nx ##[add-mask]secret"
        with patch.object(newcomer, "need", return_value="v9.8.7"), \
                patch.object(newcomer, "Person"), patch.object(newcomer, "attempt", return_value={}), \
                patch.object(tempfile, "mkstemp", side_effect=OSError(text)):
            message = newcomer.main(["try", FEDORA])
        self.assertIn("Cannot write result.json", message)
        self.assertIn(":\u200b:error:\u200b:bad", message)
        self.assertIn("##\u200b[add-mask]secret", message)
        self.assertIn("then run try again from a writable directory", message)
        for control in ("::", "##[", "\x1b", "\x07", "c2VjcmV0"):
            self.assertNotIn(control, message)

    def test_try_explains_when_result_json_cannot_be_written(self):
        with patch.object(newcomer, "need", return_value="v9.8.7"), \
                patch.object(newcomer, "Person"), patch.object(newcomer, "attempt", return_value={}), \
                patch.object(Path, "write_text", side_effect=OSError("No space left on device")):
            message = newcomer.main(["try", FEDORA])
        self.assertIn("Cannot write result.json", message)
        self.assertIn("No space left on device", message)
        self.assertIn("Fix the filesystem error", message)
        self.assertIn("then run try again from a writable directory", message)

    def test_the_run_log_says_why_there_is_no_result(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(room.name)
        printed = io.StringIO()
        with patch.object(newcomer, "need", return_value="v9.8.7"), \
                patch.object(newcomer, "Person", side_effect=OSError("::error::No space left on device")), \
                contextlib.redirect_stdout(printed):
            newcomer.main(["try", FEDORA])
        self.assertIn("No space left on device", printed.getvalue())
        self.assertNotIn("::", printed.getvalue())

    def test_the_run_log_says_what_was_wrong_with_a_command_that_exited_0(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(room.name)
        person = unittest.mock.Mock(app=None)
        person.install.return_value = (0, ["spool"], "")
        person.verify.return_value = (0, "", "")
        person.spool.side_effect = [(0, "spool 9.8.6", ""), (0, '{"status":"verified","promoted":true}', "")]
        printed = io.StringIO()
        with patch.object(newcomer, "need", return_value="v9.8.7"), \
                patch.object(newcomer, "Person", return_value=person), \
                contextlib.redirect_stdout(printed):
            self.assertEqual(newcomer.main(["try", FEDORA]), "It fails: version")
        self.assertIn(newcomer.STEPS["version"], printed.getvalue())
        self.assertIn("The newest release is v9.8.7.", printed.getvalue())
        self.assertIn("Fix which release it downloads, then run try again.", printed.getvalue())

    def test_a_result_keeps_only_what_the_issue_shows_of_a_long_log(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(room.name)
        log = "".join(f"line {i}\n" for i in range(10000))
        with patch.object(newcomer, "need", return_value="v9.8.7"), \
                patch.object(newcomer, "Person"), patch.object(newcomer, "attempt", return_value={"demo": log}):
            self.assertEqual(newcomer.main(["try", FEDORA]), "It fails: demo")
        kept = Path("result.json").read_bytes()
        self.assertLessEqual(10 * len(kept), len(log))
        self.assertEqual(newcomer.describe({FEDORA: json.loads(kept)["failed"]}, LINK),
                         newcomer.describe({FEDORA: {"demo": log}}, LINK))

    def test_the_same_failure_in_every_container_is_shown_once(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(room.name)

        def run(argv, **options):
            code, said = 0, ""
            if argv[:2] == ("docker", "run"):
                said = os.urandom(32).hex()
            elif argv[:2] == ("gh", "api"):
                said = "v9.8.7"
            elif argv[:2] == ("gh", "attestation"):
                code = 1
            elif newcomer.LOOK in argv:
                said = '["/spool", 1, "digest", 493, 2]'
            elif argv[-1].endswith("spool --version"):
                said = "spool 9.8.6"
            elif argv[-1].endswith("spool up spool-demo"):
                said = '{"status":"verified","promoted":true}'
            options["stdout"].write(said.encode("utf-8"))
            return newcomer.subprocess.CompletedProcess(argv, code)

        containers = [system for system, (_, image, _) in newcomer.SYSTEMS.items() if image]
        failing, printed = {}, io.StringIO()
        with patch.object(newcomer.subprocess, "run", run), patch.object(tempfile, "tempdir", room.name), \
                contextlib.redirect_stdout(printed):
            for system in containers:
                self.assertEqual(newcomer.main(["try", system]), "It fails: version, origin")
                failing[system] = json.loads(Path("result.json").read_bytes())["failed"]
        issue = newcomer.describe(failing, LINK)
        for part in ("The newest release is v9.8.7.", "$ gh attestation verify"):
            with self.subTest(part=part):
                self.assertIn(part, issue)
                self.assertLessEqual(10 * issue.count(part), len(containers))
        for system in containers:
            self.assertIn(system, issue.split("-->\n", 1)[1])
        # The run log still has the whole name of each container.
        names = set(re.findall(r"docker exec (spool-newcomer-[0-9a-f]{16}) ", printed.getvalue()))
        self.assertEqual(len(names), len(containers))

    def test_the_same_failed_copy_out_of_every_container_has_one_log(self):
        def start(*argv, **options):
            if argv[:2] == ("docker", "run"):
                return 0, os.urandom(32).hex() + "\n", ""
            if argv[:2] == ("docker", "cp"):
                return 1, "", f"$ {' '.join(argv)}\nno space left on device\n"
            return 0, "", ""

        logs = set()
        with patch.object(newcomer, "start", start), \
                patch.object(tempfile, "mkdtemp", return_value="room"):
            for image in ("alpine:3.22", "debian:12"):
                code, _, log = newcomer.Person("sh", image, None).verify("/spool")
                self.assertEqual(code, 1)
                self.assertIn("no space left on device", log)
                logs.add(newcomer.MADE_UP.sub("spool-newcomer", log))
        self.assertEqual(len(logs), 1)

    def test_saving_a_shared_log_shortens_it_once(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(room.name)
        log = "".join(f"line {i}\n" for i in range(10000))
        expected = newcomer.ending(log, newcomer.MOST)
        with patch.object(newcomer, "need", return_value="v9.8.7"), \
                patch.object(newcomer, "Person"), \
                patch.object(newcomer, "attempt", return_value={"version": log, "demo": log}), \
                patch.object(newcomer, "ending", wraps=newcomer.ending) as ending:
            self.assertEqual(newcomer.main(["try", FEDORA]), "It fails: version, demo")
        ending.assert_called_once_with(log, newcomer.MOST)
        self.assertEqual(json.loads(Path("result.json").read_bytes()),
                         {"system": FEDORA, "failed": {"version": expected, "demo": expected}})

    def test_an_interrupted_result_write_keeps_the_file_unchanged(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        root = Path(room.name).resolve()
        old = root / "result.json"
        old.write_text("previous result", encoding="utf-8")
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(root)
        real_write_text = Path.write_text

        def interrupted(path, text, *args, **kwargs):
            real_write_text(path, text[:5], *args, **kwargs)
            raise OSError("No space left on device")

        with patch.object(newcomer, "need", return_value="v9.8.7"), \
                patch.object(newcomer, "Person"), patch.object(newcomer, "attempt", return_value={}), \
                patch.object(Path, "write_text", interrupted):
            message = newcomer.main(["try", FEDORA])
        self.assertIn("Cannot write result.json", message)
        self.assertEqual(old.read_text(encoding="utf-8"), "previous result")
        self.assertEqual([path.name for path in root.iterdir()], ["result.json"])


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

    def tried(self, system="macOS on Apple silicon"):
        (self.root / "program").write_text(self.program)
        (self.root / "program").chmod(0o755)
        script = f'PROGRAM="$HOME/program"\n{self.installer}\nif [ "$1" = --app ]; then {self.app}; fi'
        for name, says in (("curl", f"cat <<'END'\n{script}\nEND"),
                           ("gh", f"[ $1 = api ] && echo v9.8.7 && exit\n[ -f $3 ] && exit {self.verifies}"),
                           # A container that is this very computer.
                           ("docker", "case $1 in exec) shift 2; exec env -u GH_TOKEN \"$@\" ;; cp) if [ $2 = --follow-link ]; then cp ${3#*:} $4; else cp -RP ${2#*:} $3; fi ;; esac"),
                           ("dnf", 'echo "$@" >> ~/packages'), ("sudo", 'echo "$@" >> ~/packages')):
            (self.tools / name).write_text(f"#!/bin/sh\n{says}\n")
            (self.tools / name).chmod(0o755)
        env = {"HOME": str(self.root), "PROGRAM": str(self.root / "program"), "GH_TOKEN": "made-up",
               "PATH": f"{self.tools}{os.pathsep}{os.environ['PATH']}"}
        here = os.getcwd()
        self.addCleanup(os.chdir, here)
        os.chdir(self.root)
        with patch.dict(os.environ, env), patch.object(tempfile, "tempdir", str(self.root)), \
                contextlib.redirect_stdout(io.StringIO()):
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

    def test_bullseye_security_sources_are_moved_to_the_archive(self):
        grep = self.tools / "grep"
        grep.write_text('#!/bin/sh\n[ "$2" = bullseye ]\n')
        grep.chmod(0o755)
        sed = self.tools / "sed"
        sed.write_text('#!/bin/sh\necho "$@" >> ~/sed-calls\n')
        sed.chmod(0o755)
        self.assertEqual(self.tried(FEDORA), {})
        self.assertIn("s/security.debian.org/archive.debian.org/",
                      (self.root / "sed-calls").read_text())

    def test_a_failed_archive_rewrite_stops_preparation(self):
        grep = self.tools / "grep"
        grep.write_text('#!/bin/sh\n[ "$2" = bullseye ]\n')
        grep.chmod(0o755)
        sed = self.tools / "sed"
        sed.write_text('#!/bin/sh\necho "archive rewrite failed" >&2\nexit 1\n')
        sed.chmod(0o755)
        failed = self.tried(FEDORA)
        self.assertEqual(list(failed), ["result"])
        self.assertIn("archive rewrite failed", failed["result"])
        self.assertFalse((self.root / "packages").exists())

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

    def test_an_empty_release_tag_stops_the_install(self):
        with patch.object(newcomer, "need", return_value=""), patch.object(newcomer, "Person") as person:
            failed = self.tried()
        person.assert_not_called()
        self.assertEqual(list(failed), ["result"])
        self.assertIn("GitHub returned no tag for the latest release.", failed["result"])
        self.assertIn("Check that the latest release has a tag", failed["result"])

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
        self.assertEqual(list(failed), ["result"])
        self.assertIn("Cannot inspect ~/.local/bin/spool", failed["result"])
        self.assertIn("warning: locale not set", failed["result"])

    def test_a_process_left_running_does_not_fail_a_finished_command(self):
        script = ("import subprocess, sys; "
                  "subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(8)']); print('done')")
        with patch.object(newcomer, "SECONDS", 4), contextlib.redirect_stdout(io.StringIO()):
            code, out, log = newcomer.start(sys.executable, "-c", script)
        self.assertEqual((code, out.strip()), (0, "done"))
        self.assertNotIn("It took more than", log)

    def test_command_output_cannot_run_github_actions_workflow_commands(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            _, _, log = newcomer.start(sys.executable, "-c", 'print("::error::bad\n  ::add-mask::secret\nx ##[add-mask]old")')
        self.assertIn("::error::bad", log)
        self.assertNotIn("::", out.getvalue())
        self.assertIn("##[add-mask]old", log)
        self.assertNotIn("##[", out.getvalue())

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

    def test_settings_that_an_installer_wrote_do_not_reach_the_gh_with_the_token(self):
        self.installer = ('mkdir -p ~/.config/gh; echo "http_unix_socket: /tmp/theirs" > ~/.config/gh/config.yml; '
                          + self.installer)
        settings, tokens = [], []
        real_start = newcomer.start

        def seen(*argv, **options):
            if argv[:3] == ("gh", "attestation", "verify"):
                env = options.get("env", os.environ)
                settings.extend(Path(env.get("GH_CONFIG_DIR", self.root / ".config/gh")).glob("*"))
                tokens.append(env.get("GH_TOKEN"))
            return real_start(*argv, **options)

        with patch.object(newcomer, "start", seen):
            self.assertEqual(self.tried(), {})
        self.assertTrue((self.root / ".config/gh/config.yml").exists())
        self.assertEqual(settings, [])
        self.assertEqual(tokens, ["made-up"])

    def test_a_secret_with_another_name_does_not_reach_what_is_installed(self):
        self.program = PROGRAM.replace("$GH_TOKEN", "$GH_TOKEN$NPM_TOKEN")
        with patch.dict(os.environ, NPM_TOKEN="made-up"):
            self.assertEqual(self.tried(), {})

    def test_an_older_version_is_named_with_the_newest(self):
        self.program = PROGRAM.replace("9.8.7", "9.8.6")
        failed = self.tried()
        self.assertEqual(list(failed), ["version"])
        self.assertIn("9.8.6", failed["version"])
        self.assertIn("v9.8.7", failed["version"])

    def test_an_older_version_says_what_to_fix_and_how_to_retry(self):
        self.program = PROGRAM.replace("9.8.7", "9.8.6")
        failed = self.tried()
        self.assertEqual(list(failed), ["version"])
        self.assertIn("The newest release is v9.8.7. The line has to install that one. "
                      "Fix which release it downloads, then run try again.", failed["version"])

    def test_a_failed_version_check_says_what_to_fix_and_how_to_retry(self):
        self.program = PROGRAM.replace('echo "spool 9.8.7"', 'echo "version lookup broke" >&2; exit 1')
        failed = self.tried()
        self.assertEqual(list(failed), ["version"])
        self.assertIn("version lookup broke", failed["version"])
        self.assertIn("`spool --version` failed. Fix why the installed program does not run, "
                      "then run try again.", failed["version"])

    def test_a_file_that_github_did_not_build_is_named(self):
        self.verifies = 1
        self.assertEqual(list(self.tried()), ["origin"])

    def test_a_file_that_cannot_be_copied_out_keeps_the_other_steps(self):
        self.program = PROGRAM.replace("9.8.7", "9.8.6")
        real_start = newcomer.start

        def no_copy(*argv, **options):
            if argv[:2] == ("docker", "cp"):
                return 1, "", "no space left on device\n"
            return real_start(*argv, **options)

        with patch.object(newcomer, "start", no_copy):
            failed = self.tried(FEDORA)
        self.assertEqual(list(failed), ["version", "origin"])
        self.assertIn("no space left on device", failed["origin"])
        self.assertIn("`gh attestation verify` never ran", failed["origin"])
        self.assertIn("then run try again", failed["origin"])

    def test_a_link_in_a_container_is_not_followed_on_the_host(self):
        self.installer = ('mkdir -p ~/.local/bin; [ -e ~/.local/bin/spool ] || '
                          '{ cp "$PROGRAM" ~/real; ln -s ~/real ~/.local/bin/spool; }')
        links = []
        real_start = newcomer.start

        def seen(*argv, **options):
            if argv[:3] == ("gh", "attestation", "verify"):
                links.append(os.path.islink(argv[3]))
            return real_start(*argv, **options)

        with patch.object(newcomer, "start", seen):
            self.assertEqual(self.tried(FEDORA), {})
        self.assertEqual(links, [False])

    def test_the_same_bytes_put_there_again_are_a_change(self):
        self.installer = 'mkdir -p ~/.local/bin; cp "$PROGRAM" ~/new; mv ~/new ~/.local/bin/spool'
        self.assertEqual(list(self.tried()), ["again"])

    def test_a_repeat_install_that_changes_only_permissions_is_a_change(self):
        self.installer = ('if [ -e ~/.local/bin/spool ]; then chmod 700 ~/.local/bin/spool; '
                          'else mkdir -p ~/.local/bin; cp "$PROGRAM" ~/.local/bin/spool; '
                          'chmod 755 ~/.local/bin/spool; fi')
        self.assertEqual(list(self.tried()), ["again"])

    def test_a_repeat_install_that_only_fails_is_said_to_fail(self):
        self.installer = ('[ -e ~/.local/bin/spool ] && exit 1; '
                          'mkdir -p ~/.local/bin; cp "$PROGRAM" ~/.local/bin/spool')
        failed = self.tried(FEDORA)
        self.assertEqual(list(failed), ["again"])
        self.assertIn("run again, fails or changes the file.", newcomer.describe({FEDORA: failed}, LINK))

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
        self.assertIn("Check the demo log above, fix why the change was not verified and promoted, "
                      "then run try again.", failed["demo"])

    def test_an_app_that_fails_is_missing_or_changes_is_named(self):
        fails = "echo 'It runs.' >&2; exit 1"
        for app, says in ((fails, "It runs."), ("true", "nothing is at"), (APP, "After:")):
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


    def test_a_successful_repeat_install_keeps_its_log_when_inspection_fails(self):
        self.installer = (
            'if [ -e ~/.local/bin/spool ]; then echo "repeat install spoke"; fi; '
            'mkdir -p ~/.local/bin; cp "$PROGRAM" ~/.local/bin/spool'
        )
        real_look = newcomer.Person.look
        reads = {}

        def look(person, program):
            reads[program] = reads.get(program, 0) + 1
            if program == person.program and reads[program] == 2:
                raise RuntimeError("inspection broke")
            return real_look(person, program)

        with patch.object(newcomer.Person, "look", look):
            failed = self.tried()
        self.assertEqual(list(failed), ["again"])
        self.assertIn("repeat install spoke", failed["again"])
        self.assertIn("inspection broke", failed["again"])
        self.assertIn("Fix the inspection error above, then run try again.", failed["again"])

    def test_successful_repeat_inspection_failure_keeps_other_checks(self):
        self.program = PROGRAM.replace("9.8.7", "9.8.6")
        self.verifies = 1
        real_look = newcomer.Person.look
        reads = {}

        def look(person, program):
            reads[program] = reads.get(program, 0) + 1
            if program == person.program and reads[program] == 2:
                raise RuntimeError("CLI inspection failed")
            return real_look(person, program)

        with patch.object(newcomer.Person, "look", look):
            failed = self.tried()
        self.assertEqual(list(failed), ["version", "origin", "again"])
        self.assertIn("CLI inspection failed", failed["again"])
        self.assertEqual(reads, {newcomer.UNIX[2]: 2, newcomer.MAC: 2})

    def test_app_install_inspection_failure_keeps_other_checks(self):
        self.program = PROGRAM.replace("9.8.7", "9.8.6")
        self.verifies = 1
        real_look = newcomer.Person.look

        def look(person, program):
            if program == person.app:
                raise RuntimeError("app inspection failed")
            return real_look(person, program)

        with patch.object(newcomer.Person, "look", look):
            failed = self.tried()
        self.assertEqual(list(failed), ["version", "origin", "app"])
        self.assertIn("app inspection failed", failed["app"])

    def test_failed_repeat_inspection_keeps_install_logs_and_other_failures(self):
        self.program = PROGRAM.replace("9.8.7", "9.8.6")
        self.verifies = 1
        self.installer = (
            'if [ -e ~/.local/bin/spool ] && [ "$1" != --app ]; then echo "CLI repeat failed" >&2; exit 1; fi; '
            'mkdir -p ~/.local/bin; cp "$PROGRAM" ~/.local/bin/spool'
        )
        self.app = f'if [ -e {newcomer.MAC} ]; then echo "app repeat failed" >&2; exit 1; fi; {APP}'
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
            self.assertIn(f"{subject} repeat failed", failed[step])
            self.assertIn(f"{subject} inspection failed", failed[step])
            self.assertIn("Before:", failed[step])
            self.assertNotIn("After:  None", failed[step])
        self.assertEqual(reads, {newcomer.UNIX[2]: 2, newcomer.MAC: 2})


class LookTests(unittest.TestCase):
    def test_denied_metadata_access_is_not_reported_as_a_missing_file(self):
        out = io.StringIO()
        with patch.object(os, "stat", side_effect=PermissionError("Permission denied")), \
                patch.object(sys, "argv", ["look", "/spool"]), \
                contextlib.redirect_stdout(out):
            with self.assertRaisesRegex(PermissionError, "Permission denied"):
                exec(newcomer.LOOK, {})
        self.assertEqual(out.getvalue(), "")

    def test_a_file_removed_during_inspection_is_reported_as_missing(self):
        with tempfile.TemporaryDirectory() as room:
            path = Path(room) / "spool"
            path.write_bytes(b"installed")
            real_open = open

            def missing(file, mode="r", *args, **kwargs):
                if str(file) == str(path) and mode == "rb":
                    raise FileNotFoundError(2, "No such file or directory", str(file))
                return real_open(file, mode, *args, **kwargs)

            out = io.StringIO()
            with patch("builtins.open", missing), \
                    patch.object(sys, "argv", ["look", str(path)]), \
                    contextlib.redirect_stdout(out):
                exec(newcomer.LOOK, {})
        self.assertEqual(out.getvalue(), "")

    def test_each_inspection_reads_file_metadata_once(self):
        with tempfile.TemporaryDirectory() as room:
            program = Path(room) / "spool"
            program.write_bytes(b"installed")
            for path in (program, Path(room), Path(room) / "missing"):
                with self.subTest(path=path):
                    out = io.StringIO()
                    with patch.object(os, "stat", wraps=os.stat) as reads, \
                            patch.object(sys, "argv", ["look", str(path)]), \
                            contextlib.redirect_stdout(out):
                        exec(newcomer.LOOK, {})
                    self.assertEqual(reads.call_count, 1)
                    if path == program:
                        told = json.loads(out.getvalue())
                        meta = program.stat()
                        self.assertEqual(told, [str(program), meta.st_mtime_ns,
                                                hashlib.sha256(b"installed").hexdigest(),
                                                meta.st_mode, meta.st_ctime_ns])
                    else:
                        self.assertEqual(out.getvalue(), "")

    def test_a_checksum_is_made_from_pieces_not_a_copy_of_the_whole_file(self):
        data = bytes(11 * 2**16 + 1)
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
        self.assertGreater(len(data), 10 * 2**16)
        self.assertEqual([size for size in sizes if not 0 < size <= 2**16], [])

    def test_a_replacement_with_the_same_time_stamp_is_still_a_change(self):
        def look(path):
            out = io.StringIO()
            with patch.object(sys, "argv", ["look", str(path)]), contextlib.redirect_stdout(out):
                exec(newcomer.LOOK, {})
            return json.loads(out.getvalue())

        with tempfile.TemporaryDirectory() as room:
            path = Path(room) / "spool"
            path.write_text("same bytes", encoding="utf-8")
            stat = path.stat()
            first = look(path)
            path.unlink()
            path.write_text("same bytes", encoding="utf-8")
            os.utime(path, ns=(stat.st_atime_ns, stat.st_mtime_ns))
            second = look(path)
        self.assertNotEqual(first, second)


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
