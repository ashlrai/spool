"""Devin CLI capability fixtures. No sign-ins, model calls or persistent changes."""

import errno
from io import BytesIO
import json
import os
from pathlib import Path
import runpy
import signal
import subprocess
import sys
import tempfile
import traceback
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import devin_inventory as devin
import worker


PRIVATE = "PRIVATE_ACCOUNT_METADATA"
HIGH = "swe-2-1-high"
MAX = "swe-2-1-max"
NOW = 1797887112


def model(uid, tier="Free"):
    return {"model_uid": uid, "cost_tier": tier, "description": PRIVATE, "name": PRIVATE}


def family(name, *variants):
    return {"slug": name, "variants": list(variants), "description": PRIVATE}


def payload(*families):
    return json.dumps({"families": families, "user": PRIVATE, "memberships": [PRIVATE]})


CATALOG = payload(
    family(
        "swe-2-1",
        model(HIGH),
        model(MAX),
        model("swe-2-1-low"),
        model("swe-2-1-priority-high", "High cost"),
        model("swe-2-1-ultrafast", "Med cost"),
    ),
    family("swe-2-flash", model("swe-2-flash-medium"), model("swe-2-flash-max")),
    family(
        "others",
        model("swe-2-high"),
        model("gpt-6.2", "Low cost"),
        model("named-model", "Changed tier"),
        model("custom/" + PRIVATE),
    ),
)


class DevinCatalogTests(unittest.TestCase):
    def test_preview_requires_exact_non_swe_uid_and_current_free_price(self):
        uid = "glm-5.3"
        for plan in ("pro", "max", "teams", "team"):
            data = devin.project(payload(family("glm", model(uid), model("glm-5.4"))), plan)
            with patch("devin_inventory.inventory", return_value=(data, True)):
                self.assertEqual(devin.permit(uid, preview=uid), (uid, True))
                for model_id, choice in [(uid, None), ("glm-5.4", uid), (uid, "glm-5.4")]:
                    with self.assertRaises(ValueError):
                        devin.permit(model_id, preview=choice)
        for plan, family_id, variant, price in [
            ("max", "glm", uid, "Low cost"),
            ("pro", "glm", uid, "free"),
            ("pro", "glm", uid, "Free "),
            ("pro", "glm", uid, None),
            ("free", "glm", uid, "Free"),
            ("unknown", "glm", uid, "Free"),
            ("enterprise", "glm", uid, "Free"),
            ("trial", "glm", uid, "Free"),
            ("max", "swe-2", uid, "Free"),
            ("max", "other", HIGH, "Free"),
            ("max", "other", "swe-2-1-max-priority", "Free"),
            ("max", "other", "glm-latest", "Free"),
            ("max", "other", "auto", "Free"),
        ]:
            report = devin.project(payload(family(family_id, model(variant, price))), plan)
            self.assertFalse(devin.eligible(report, variant, variant), (plan, variant, price))
        self.assertFalse(devin.preview_uid("../invalid"))
        for level in ("low", "medium", "high", "xhigh", "max"):
            self.assertTrue(devin.preview_uid(f"{uid}-{level}"))
            for alias in ("glm-latest", "glm-default", "auto"):
                for separator in ("-", ".", "_"):
                    uid = f"{alias}{separator}{level}"
                    self.assertFalse(devin.preview_uid(uid), uid)

    def test_preview_skips_name_regex_for_oversize_model_ids(self):
        calls = 0
        real = devin.NAME

        def fullmatch(uid):
            nonlocal calls
            calls += 1
            return real.fullmatch(uid)

        with patch.object(devin, "NAME", SimpleNamespace(fullmatch=fullmatch)):
            for i in range(100):
                self.assertFalse(devin.preview_uid("a" * 128 + str(i)))
            self.assertTrue(devin.preview_uid("a" * 127))
        self.assertEqual(calls, 1)

    def test_preview_skips_regex_for_plain_non_swe_model_ids(self):
        calls = 0
        real_match, real_search = devin.re.match, devin.re.search

        def match(*args, **kwargs):
            nonlocal calls
            calls += 1
            return real_match(*args, **kwargs)

        def search(*args, **kwargs):
            nonlocal calls
            calls += 1
            return real_search(*args, **kwargs)

        with (
            patch.object(devin.re, "match", side_effect=match),
            patch.object(devin.re, "search", side_effect=search),
        ):
            for i in range(100):
                self.assertTrue(devin.preview_uid(f"glm-5.{i}"))
            self.assertFalse(devin.preview_uid("swe-2-1-high"))
            self.assertTrue(devin.preview_uid("sweep-1"))
            self.assertFalse(devin.preview_uid("glm-latest"))
        self.assertEqual(calls, 1)

    def test_plan_requires_one_recognized_line_and_discards_identity(self):
        self.assertEqual(devin.parse_plan("Logged in\n  Plan:              Max\n"), "max")
        self.assertEqual(devin.parse_plan("\x1b[32m✓\x1b[0m Logged in\nPlan: Pro\n"), "pro")
        self.assertEqual(devin.parse_plan("Checking...\r✓ Logged in\nPlan: Max\n"), "max")
        self.assertEqual(devin.parse_plan("Status: ✓ Logged in\nPlan: Max\n"), "max")
        self.assertEqual(
            devin.parse_plan("\x1b]8;;https://app.devin.ai\x9cLogged in\x1b]8;;\x9c\nPlan: Max\n"),
            "max",
        )
        self.assertEqual(
            devin.parse_plan("\x1b]8;;https://app.devin.ai\x07Logged in\x1b]8;;\x07\nPlan: Max\n"),
            "max",
        )
        self.assertEqual(
            devin.parse_plan("\x1b]8;;https://app.devin.ai\x1b\\Logged in\x1b]8;;\x1b\\\nPlan: Pro\n"),
            "pro",
        )
        for label in ("Pro", "Max", "TEAMS", "Team", "Free", "Trial", "Enterprise"):
            text = (
                f"Signed in as {PRIVATE}\n  \x1b[1mPlan:\x1b[0m {label}\r\nWorkspace: {PRIVATE}\n"
            )
            self.assertEqual(devin.parse_plan(text), label.lower())
        for text in (
            "",
            PRIVATE,
            "Plan: NewPlan",
            "Plan: Max+",
            "Plan: Team Pro",
            "Not signed in\nPlan: Max",
            "Plan: Pro\nUnauthenticated",
            "not logged in\nPlan: Teams",
            "Plan: Pro\nPlan: Max",
            "Logged in\nPlan Max\nPlan: Pro",
            "Logged in\nPlan: Pro\nPlan Teams",
            "Plan: Max\nPlan: Max",
            "Logged in\nPlan: Max\nPlan : Free",
            "Logged in\nPlan : Max",
            "Membership plan: Max",
            "Organization: Plan: Pro",
            "Plan: Max",
            "Logged in\nPlan:\nMax",
            "Signed in\nPlan: Max\nPlan: Pro+",
            "Logged in\nPlan: Max\nSession expired",
            "Logged in\nPlan: Max\nSession has expired",
            "Signed in: no\nPlan: Max",
            "Logged in: false\nPlan: Max",
            "Signed in\nPlan: Max\nLogged in: false",
            "Signed in\nPlan: Max\nAuthenticated: no",
            "Signed in\nPlan: Max\nAuthenticated: false",
            "Signed in\nPlan: Max\nAuthenticated:\nfalse",
            "Signed in\nPlan: Pro\nNot authenticated",
            "Logged in\nPlan: Pro\nLogged out",
            "Signed in\nPlan: Pro\nNot currently logged in",
            "Logged in\nPlan: Max\nAuthentication failed",
            "Logged in\nPlan: Max\nAuthentication failure",
            "Signed in failed\nPlan: Max",
            "Logged in failed\nPlan: Pro",
            "Logged in\nPlan: Max\nNot\nsigned in",
            "Logged in\nPlan: Max\nSigned in:\nno",
            "Logged in\nPlan: Max\nSigned\nout",
            "Logged in\nPlan: Max\nAuthentication\nfailed",
            "Logged in\nPlan: Team\nSigned out",
            "Status: Logged in\nPlan: Max\nUnauthenticated",
            "Message: Logged in\nPlan: Max",
            "Logged in\nPlan: Max\n\x1b[KPlan: Free",
            "Logged in\nPlan: Max\n\x1b[2KNot authenticated",
            "Logged in\nPlan: Max\n\x1b[2KExpired",
            "Logged in\nPlan: Max\n\x1b[?25hSigned out",
            "Logged in\nPlan: Max\n\x9bKPlan: Free",
            "Logged in\nPlan: Max\n\x9b2KExpired",
            "Logged in\nPlan: Max\n\x1b(BPlan: Free",
            "Logged in\nPlan: Max\n\x1b(BExpired",
            "\x1b_Logged in\x1b\\\nPlan: Max",
            "\x1b_Logged in\nPlan: Max",
            "\x1b]Logged in\nPlan: Max",
            "\x1b_Logged in\nPlan: Max\x1b[0m",
            "\x9d0;title\nLogged in\nPlan: Max",
            "Logged in\n\u2028Plan: Max",
        ):
            self.assertEqual(devin.parse_plan(text), "unknown", text)

    def test_ascii_plan_checks_controls_without_python_character_reads(self):
        class Counted(str):
            def __iter__(self):
                for char in super().__iter__():
                    self.reads += 1
                    yield char

        text = Counted("Logged in\nPlan: Max\n" + "Workspace: active\n" * 100)
        text.reads = 0
        self.assertEqual(devin.parse_plan(text), "max")
        self.assertEqual(text.reads, 0)
        for code in (*range(9), 11, 12, *range(14, 32), 127):
            with self.subTest(code=code):
                self.assertEqual(devin.parse_plan(text + chr(code)), "unknown")

    def test_ascii_plan_checks_controls_in_the_signout_evidence_scan(self):
        scans = 0
        real_search = devin.re.search
        controls = devin.re.compile(r"[^\x20-\x7e\t\r\n]")

        def search(*args, **kwargs):
            nonlocal scans
            scans += 1
            return real_search(*args, **kwargs)

        def control_search(text):
            nonlocal scans
            scans += 1
            return controls.search(text)

        with (
            patch.object(devin.re, "search", side_effect=search),
            patch.object(
                devin, "ASCII_CONTROL", SimpleNamespace(search=control_search), create=True
            ),
        ):
            for _ in range(100):
                self.assertEqual(devin.parse_plan("Logged in\nPlan: Max\n"), "max")
        self.assertEqual(scans, 100)

    def test_marked_plan_checks_printability_without_python_character_reads(self):
        class Counted(str):
            def __iter__(self):
                for char in super().__iter__():
                    self.reads += 1
                    yield char

        text = Counted("✓ Logged in\nPlan: Max\n" + "Workspace:\tactive\r\n" * 100)
        text.reads = 0
        self.assertEqual(devin.parse_plan(text), "max")
        self.assertEqual(text.reads, 0)
        self.assertEqual(devin.parse_plan(text + "\u2028"), "unknown")

    def test_marked_plan_removes_allowed_whitespace_in_one_pass(self):
        class Counted(str):
            def replace(self, *args):
                self.replacements += 1
                return super().replace(*args)

            def translate(self, table):
                self.translations += 1
                return super().translate(table)

        text = Counted("✓ Logged in\nPlan: Max\n" + "Workspace:\tactive\r\n" * 100)
        text.replacements = 0
        text.translations = 0
        self.assertEqual(devin.parse_plan(text), "max")
        self.assertEqual((text.replacements, text.translations), (0, 1))

    def test_plan_checks_error_codes_without_splitting_at_each_underscore(self):
        class Counted(str):
            def split(self, *args):
                parts = super().split(*args)
                self.pieces += len(parts)
                return parts

        text = Counted("Logged in\nPlan: Max\n" + "Workspace: my_team\n" * 100)
        text.pieces = 0
        self.assertEqual(devin.parse_plan(text), "max")
        self.assertEqual(text.pieces, 0)
        for code in ("token_expired", "login-required"):
            with self.subTest(code=code):
                self.assertEqual(devin.parse_plan(text + f"Error: {code}\n"), "unknown")

    def test_unfinished_terminal_string_cannot_hide_signout_evidence(self):
        for start in ("\x1b]0;devin", "\x1b_", "\x1bP", "\x9d0;devin", "\x90"):
            for end in ("", "\x1b[0m"):
                text = f"Logged in\nPlan: Max\n{start}\nSigned out{end}"
                with self.subTest(text=text):
                    self.assertEqual(devin.parse_plan(text), "unknown")

    def test_completed_terminal_strings_cannot_hide_status_lines(self):
        for start, end in (
            ("\x1b]0;devin", "\x07"),
            ("\x1b]0;devin", "\x1b\\"),
            ("\x9d0;devin", "\x9c"),
            ("\x1b_", "\x1b\\"),
            ("\x1bP", "\x1b\\"),
            ("\x90", "\x9c"),
        ):
            for newline in ("\n", "\r"):
                text = f"Logged in\nPlan: Max\n{start}{newline}Signed out{end}"
                with self.subTest(text=text):
                    self.assertEqual(devin.parse_plan(text), "unknown")

    def test_cursor_moves_cannot_join_words_and_hide_signout_evidence(self):
        for status in ("Signed\x1b[1Cout", "Not\x1b[5Gsigned in", "Session\x9b2Cexpired"):
            with self.subTest(status=status):
                self.assertEqual(devin.parse_plan(f"Logged in\nPlan: Max\n{status}"), "unknown")
        self.assertEqual(devin.parse_plan("Logged\x1b[1Cin\nPlan:\x1b[9GMax"), "max")

    def test_every_cursor_move_keeps_signout_words_apart(self):
        for start in ("\x1b[", "\x9b"):
            for final in "ABDEFHIZ`adef":
                for status in (f"Signed{start}1{final}out", f"Session{start}1{final}expired"):
                    with self.subTest(status=status):
                        self.assertEqual(devin.parse_plan(f"Logged in\nPlan: Max\n{status}"), "unknown")
        self.assertEqual(devin.parse_plan("Logged in\nPlan: Max\nNot\x1b[3;5Hsigned in"), "unknown")
        self.assertEqual(devin.parse_plan("\x1b[2J\x1b[HLogged in\nPlan: Max"), "max")

    def test_cursor_restore_cannot_join_words_and_hide_signout_evidence(self):
        for code in ("\x1b8", "\x1b[u", "\x9bu"):
            for status in (f"Signed{code}out", f"Session{code}expired", f"Not{code}signed in"):
                with self.subTest(status=status):
                    self.assertEqual(devin.parse_plan(f"Logged in\nPlan: Max\n{status}"), "unknown")
            self.assertEqual(devin.parse_plan(f"{code}Logged in{code}\nPlan: Max\n"), "max")

    def test_two_byte_line_moves_cannot_hide_signout_evidence(self):
        for code in ("\x1bD", "\x1bE", "\x1bM"):
            for status in (f"Signed{code}out", f"Session{code}expired", f"Workspace: acme{code}Plan: Free"):
                with self.subTest(status=status):
                    self.assertEqual(devin.parse_plan(f"Logged in\nPlan: Max\n{status}"), "unknown")

    def test_moves_to_the_start_of_another_line_cannot_hide_a_plan(self):
        for start in ("\x1b[", "\x9b"):
            for move in ("E", "1E", "F", "2F"):
                code = start + move
                for status in (f"Workspace: acme{code}Plan: Free", f"Signed{code}out"):
                    with self.subTest(status=status):
                        self.assertEqual(devin.parse_plan(f"Logged in\nPlan: Max\n{status}"), "unknown")

    def test_plan_ignores_two_byte_terminal_codes(self):
        for code in ("\x1bC", "\x1bG"):
            with self.subTest(code=code):
                self.assertEqual(devin.parse_plan(f"Logged{code} in\nPlan: M{code}ax"), "max")
        for code in ("\x1b7", "\x1b8", "\x1b=", "\x1b>", "\x1b(0"):
            with self.subTest(code=code):
                text = f"{code}Logged in{code}\nPlan: Max\n"
                self.assertEqual(devin.parse_plan(text), "max")
                self.assertEqual(devin.parse_plan(f"{text}{code}Signed out"), "unknown")

    def test_plain_plan_skips_terminal_cleanup(self):
        real = devin.re.sub
        with patch.object(devin.re, "sub", wraps=real) as cleanup:
            for _ in range(100):
                self.assertEqual(devin.parse_plan("Logged in\nPlan: Max\n"), "max")
            self.assertEqual(cleanup.call_count, 0)
            self.assertEqual(devin.parse_plan("\x1b[32mLogged in\x1b[0m\nPlan: Max"), "max")
            self.assertEqual(cleanup.call_count, 1)

    def test_plain_plan_does_not_scan_once_per_terminal_control(self):
        class Counted(str):
            def __contains__(self, item):
                if item in "\x1b\x9b\x9d\x90\x98\x9e\x9f":
                    self.control_reads += 1
                return super().__contains__(item)

        text = Counted("Logged in\nPlan: Max\n")
        text.control_reads = 0
        self.assertEqual(devin.parse_plan(text), "max")
        self.assertLessEqual(text.control_reads, 1)

    def test_plan_accepts_checkmarked_plan_lines(self):
        colored = "\x1b[32m✓\x1b[0m Logged in\n\x1b[32m✓\x1b[0m Plan: Max\n"
        self.assertEqual(devin.parse_plan(colored), "max")
        self.assertEqual(devin.parse_plan("✔ Logged in\n✔ Plan: Pro\n"), "pro")

    def test_plan_rejects_unprintable_characters_that_hide_signout_evidence(self):
        for text in (
            "Logged in\nPlan: Max\nNot\tsigned in",
            "Logged in\nPlan: Max\nNot\x00signed in",
            "Logged in\nPlan: Max\nNot\u2028signed in",
        ):
            self.assertEqual(devin.parse_plan(text), "unknown", text)

    def test_uncertain_sign_in_lines_conflict_with_a_confirmed_sign_in(self):
        for status in (
            "Signed in: pending",
            "Logged in: unknown",
            "Signed in?",
            "Status: Logged in maybe",
            "Logged in-progress",
        ):
            text = f"Logged in\n{status}\nPlan: Max\n"
            with self.subTest(status=status):
                self.assertEqual(devin.parse_plan(text), "unknown")

    def test_plan_checks_each_status_line_once(self):
        lines = ["Workspace busy"] * 50 + ["Logged in", "Plan: Max"]
        calls = 0
        real = devin.re.match

        def match(*args, **kwargs):
            nonlocal calls
            calls += 1
            return real(*args, **kwargs)

        with patch.object(devin.re, "match", side_effect=match):
            self.assertEqual(devin.parse_plan("\n".join(lines)), "max")
        self.assertEqual(calls, 1)

    def test_plan_skips_regex_for_unrelated_status_and_profile_lines(self):
        lines = (
            ["Status: checking"] * 30
            + ["Session: active"] * 30
            + ["Profile: default"] * 30
            + ["Location: us"] * 30
            + ["Logged in", "Plan: Max"]
        )
        calls = 0
        real = devin.re.match

        def match(*args, **kwargs):
            nonlocal calls
            calls += 1
            return real(*args, **kwargs)

        with patch.object(devin.re, "match", side_effect=match):
            self.assertEqual(devin.parse_plan("\n".join(lines)), "max")
        self.assertEqual(calls, 1)

    def test_plan_skips_extra_sign_in_lines_once_signed_in(self):
        lines = (
            ["Logged in"]
            + ["Signed in as workspace"] * 50
            + ["Status: logged in"] * 50
            + ["Plan: Max"]
        )
        calls = 0
        real = devin.re.match

        def match(*args, **kwargs):
            nonlocal calls
            calls += 1
            return real(*args, **kwargs)

        with patch.object(devin.re, "match", side_effect=match):
            self.assertEqual(devin.parse_plan("\n".join(lines)), "max")
        self.assertEqual(calls, 1)

    def test_plan_confirms_repeated_sign_in_lines_without_regex_replays(self):
        lines = (
            ["Logged in"]
            + ["Signed in as workspace"] * 50
            + ["Status: logged in"] * 50
            + ["Plan: Max"]
        )
        calls = 0
        real = devin.SIGN_IN

        def match(line):
            nonlocal calls
            calls += 1
            return real.match(line)

        with patch.object(devin, "SIGN_IN", SimpleNamespace(match=match)):
            self.assertEqual(devin.parse_plan("\n".join(lines)), "max")
        self.assertEqual(calls, 0)

    def test_plan_stops_scanning_once_status_cannot_succeed(self):
        tail = ["Status: checking"] * 50
        matches, searches = 0, 0
        real_match, real_search = devin.re.match, devin.re.search

        def match(*args, **kwargs):
            nonlocal matches
            matches += 1
            return real_match(*args, **kwargs)

        def search(*args, **kwargs):
            nonlocal searches
            searches += 1
            return real_search(*args, **kwargs)

        with (
            patch.object(devin.re, "match", side_effect=match),
            patch.object(devin.re, "search", side_effect=search),
        ):
            self.assertEqual(devin.parse_plan("\n".join(["Plan Max", *tail])), "unknown")
            self.assertEqual((matches, searches), (1, 0))
            matches = searches = 0
            self.assertEqual(devin.parse_plan("\n".join(["Plan: NewPlan", *tail])), "unknown")
            self.assertEqual((matches, searches), (1, 0))
            matches = searches = 0
            self.assertEqual(
                devin.parse_plan("\n".join(["Plan: Max", "Plan: Pro", *tail])), "unknown"
            )
            self.assertEqual((matches, searches), (2, 0))
            matches = searches = 0
            self.assertEqual(devin.parse_plan("Plan: Max"), "unknown")
            self.assertEqual((matches, searches), (1, 0))

    def test_plan_does_not_produce_unused_lines_after_rejection(self):
        produced = 0
        real_split, real_finditer = devin.re.split, devin.re.finditer

        def split(*args, **kwargs):
            nonlocal produced
            lines = real_split(*args, **kwargs)
            produced += len(lines)
            return lines

        def finditer(*args, **kwargs):
            nonlocal produced
            for match in real_finditer(*args, **kwargs):
                produced += 1
                yield match

        with (
            patch.object(devin.re, "split", side_effect=split),
            patch.object(devin.re, "finditer", side_effect=finditer),
        ):
            text = "\n".join(["Plan Max"] + ["Status: checking"] * 100)
            self.assertEqual(devin.parse_plan(text), "unknown")
        self.assertEqual(produced, 1)

    def test_plan_skips_line_matches_for_unrelated_status_lines(self):
        produced = 0
        real_finditer = devin.re.finditer

        def finditer(*args, **kwargs):
            nonlocal produced
            for match in real_finditer(*args, **kwargs):
                produced += 1
                yield match

        lines = ["Workspace busy"] * 100 + ["Logged in", "Plan: Max"]
        with patch.object(devin.re, "finditer", side_effect=finditer):
            self.assertEqual(devin.parse_plan("\n".join(lines)), "max")
        self.assertEqual(produced, 2)

    def test_plan_skips_matches_for_words_that_only_begin_with_plan(self):
        produced = 0
        real_finditer = devin.re.finditer

        def finditer(*args, **kwargs):
            nonlocal produced
            for match in real_finditer(*args, **kwargs):
                produced += 1
                yield match

        lines = ["Planned maintenance: Sunday", "✓ Planning: active"] * 50 + ["Logged in", "Plan: Max"]
        with patch.object(devin.re, "finditer", side_effect=finditer):
            self.assertEqual(devin.parse_plan("\n".join(lines)), "max")
        self.assertEqual(produced, 2)
        for line in ("Plan Max", "Plan: Pro", "Planned sign-out: session expired"):
            with self.subTest(line=line):
                self.assertEqual(devin.parse_plan("\n".join([*lines, line])), "unknown")

    def test_plan_skips_matches_for_status_words_inside_unrelated_lines(self):
        produced = 0
        real_finditer = devin.re.finditer

        def finditer(*args, **kwargs):
            nonlocal produced
            for match in real_finditer(*args, **kwargs):
                produced += 1
                yield match

        lines = ["Workspace: plan signed in logged in"] * 100
        with patch.object(devin.re, "finditer", side_effect=finditer):
            self.assertEqual(devin.parse_plan("\n".join([*lines, "Logged in", "Plan: Max"])), "max")
        self.assertEqual(produced, 2)
        self.assertEqual(
            devin.parse_plan("Logged in\nPlan: Max\nWorkspace: authentication failed"),
            "unknown",
        )

    def test_project_skips_name_regex_for_oversize_family_labels(self):
        calls = 0
        real = devin.NAME

        def fullmatch(label):
            nonlocal calls
            calls += 1
            return real.fullmatch(label)

        raw = payload(
            *(family("a" * 128 + str(i)) for i in range(100)),
            family("swe", model(HIGH)),
        )
        with patch.object(devin, "NAME", SimpleNamespace(fullmatch=fullmatch)):
            report = devin.project(raw, "max")
        self.assertEqual(calls, 2)
        self.assertEqual(report["other"], 0)
        self.assertEqual(report["families"], [{"id": "swe", "tiers": {"free": [HIGH]}}])
        self.assertTrue(devin.eligible(report, HIGH, None))

    def test_project_skips_name_regex_for_oversize_model_ids(self):
        models = [model("a" * 128) for _ in range(100)] + [model(HIGH)]
        calls = 0
        real = devin.NAME

        def fullmatch(label):
            nonlocal calls
            calls += 1
            return real.fullmatch(label)

        with patch.object(devin, "NAME", SimpleNamespace(fullmatch=fullmatch)):
            report = devin.project(payload(family("swe", *models)), "max")
        self.assertEqual(calls, 2)
        self.assertEqual(report["other"], 100)
        self.assertEqual(report["families"], [{"id": "swe", "tiers": {"free": [HIGH]}}])
        self.assertTrue(devin.eligible(report, HIGH, None))

    def test_project_skips_swe_matching_for_free_models_that_cannot_be_swe(self):
        models = [model(f"glm-{i}") for i in range(100)]
        calls = 0
        real = devin.SWE

        def fullmatch(uid):
            nonlocal calls
            calls += 1
            return real.fullmatch(uid)

        data = payload(family("glm", *models), family("swe", model(HIGH)))
        with patch.object(devin, "SWE", SimpleNamespace(fullmatch=fullmatch)):
            report = devin.project(data, "max")
        self.assertEqual(calls, 1)
        self.assertEqual(devin.newest(report, "swe-high"), HIGH)

    def test_project_reads_each_free_swe_suffix_once(self):
        reads = 0
        real = devin.SWE

        class Match:
            def __init__(self, match):
                self.match = match

            def __getitem__(self, index):
                nonlocal reads
                if index == 3:
                    reads += 1
                return self.match[index]

        def fullmatch(uid):
            match = real.fullmatch(uid)
            return Match(match) if match else None

        models = [model(f"swe-{i}-high") for i in range(1, 101)]
        with patch.object(devin, "SWE", SimpleNamespace(fullmatch=fullmatch)):
            report = devin.project(payload(family("swe", *models)), "max")
        self.assertEqual(reads, len(models))
        self.assertEqual(devin.newest(report, "swe-high"), "swe-100-high")

    def test_only_included_swe_counts_in_a_mixed_account_catalog(self):
        data = devin.project(
            payload(
                family(
                    "swe-2-1",
                    model(MAX),
                    model("swe-2-1-max-priority", "Med cost"),
                    model("swe-2-1-max-lightning", "High cost"),
                ),
                family("swe-2-flash", model("swe-2-flash-high")),
                *(
                    family(uid, model(uid, "Low cost"))
                    for uid in ("glm-5.3", "glm-5.3-flash", "glm-5.2")
                ),
            ),
            "max",
        )
        self.assertEqual(
            data["families"][0]["tiers"],
            {
                "free": [MAX],
                "medium": ["swe-2-1-max-priority"],
                "high": ["swe-2-1-max-lightning"],
            },
        )
        self.assertEqual(devin.newest(data, "swe-max"), MAX)
        self.assertEqual(devin.newest(data, "swe-flash-high"), "swe-2-flash-high")

    def test_canonical_tiers_and_private_metadata_projection(self):
        with patch("devin_inventory.time.time", return_value=NOW):
            data = devin.project(CATALOG, "max")
        self.assertEqual(set(data), {"version", "plan", "observed_at", "families", "other"})
        self.assertEqual(
            (data["version"], data["observed_at"], data["plan"], data["other"]), (1, NOW, "max", 1)
        )
        self.assertNotIn(PRIVATE, json.dumps(data))
        self.assertEqual(
            data["families"][0],
            {
                "id": "swe-2-1",
                "tiers": {
                    "free": [HIGH, MAX, "swe-2-1-low"],
                    "high": ["swe-2-1-priority-high"],
                    "medium": ["swe-2-1-ultrafast"],
                },
            },
        )
        self.assertEqual(
            data["families"][2]["tiers"],
            {"free": ["swe-2-high"], "low": ["gpt-6.2"], "unknown": ["named-model"]},
        )

    def test_project_drops_private_fields_as_each_object_is_parsed(self):
        kept = 0
        keys = {"families", "slug", "variants", "model_uid", "cost_tier"}
        loads = devin.json.loads

        def count(raw, object_pairs_hook, parse_constant=None):
            def counted(pairs):
                nonlocal kept
                obj = object_pairs_hook(pairs)
                kept += sum(1 for key in obj if key not in keys)
                return obj

            return loads(raw, object_pairs_hook=counted, parse_constant=parse_constant)

        with patch.object(devin.json, "loads", side_effect=count):
            devin.project(CATALOG, "max")
        self.assertEqual(kept, 0)

    def test_project_keeps_one_copy_of_each_cost_tier(self):
        tiers = []
        loads = devin.json.loads

        def keep(raw, object_pairs_hook, parse_constant=None):
            def kept(pairs):
                obj = object_pairs_hook(pairs)
                if "cost_tier" in obj:
                    tiers.append(obj["cost_tier"])
                return obj

            return loads(raw, object_pairs_hook=kept, parse_constant=parse_constant)

        models = [model(f"glm-{i}", ("Free", "Low cost")[i % 2]) for i in range(200)]
        with patch.object(devin.json, "loads", side_effect=keep):
            devin.project(payload(family("glm", *models)), "max")
        self.assertEqual(len(tiers), 200)
        self.assertEqual(len({id(tier) for tier in tiers}), 2)

    def test_project_reuses_cost_tier_constants_without_interning_each_model(self):
        models = [model(f"glm-{i}", ("Free", "Low cost")[i % 2]) for i in range(200)]
        with patch.object(devin.sys, "intern", wraps=sys.intern) as intern:
            devin.project(payload(family("glm", *models)), "max")
        self.assertEqual(intern.call_count, 0)

    def test_project_never_interns_unrecognized_cost_tier_text(self):
        raw = payload(family("swe", model(HIGH, PRIVATE), model(MAX, [PRIVATE])))
        with patch.object(devin.sys, "intern", wraps=sys.intern) as intern:
            report = devin.project(raw, "max")
        intern.assert_not_called()
        self.assertEqual(report["families"][0]["tiers"], {"unknown": [HIGH, MAX]})

    def test_project_rejects_non_json_constants_in_model_fields(self):
        raw = (
            '{"families":[{"slug":"swe","variants":[{"model_uid":"swe-2-1-high",'
            '"cost_tier":NaN}]}]}'
        )
        with self.assertRaises(ValueError):
            devin.project(raw, "max")

    def test_unknown_cost_is_never_interpreted_as_free(self):
        for tier in (None, False, "", "free", "Free ", "FREE", "Included", "No cost", "New", [], {}):
            report = devin.project(payload(family("swe", model(HIGH, tier))), "max")
            self.assertEqual(report["families"][0]["tiers"], {"unknown": [HIGH]})
            self.assertFalse(devin.eligible(report, HIGH, None))
        data = devin.project(payload(family("swe", {"model_uid": HIGH})), "pro")
        self.assertIn("unknown", data["families"][0]["tiers"])

    def test_included_skips_swe_matching_for_unrelated_model_ids(self):
        calls = 0
        real = devin.SWE

        def fullmatch(uid):
            nonlocal calls
            calls += 1
            return real.fullmatch(uid)

        with patch.object(devin, "SWE", SimpleNamespace(fullmatch=fullmatch)):
            for i in range(100):
                self.assertFalse(devin.included("max", f"glm-{i}", "free"))
            self.assertTrue(devin.included("max", HIGH, "free"))
        self.assertEqual(calls, 1)

    def test_tier_plan_and_exact_variant_must_all_match(self):
        for plan in ("max", "pro", "team", "teams"):
            for uid in (
                HIGH,
                MAX,
                "swe-2-1-xhigh",
                "swe-2-medium",
                "swe-2-flash-high",
                "swe-2-flash-max",
                "swe-2-1-low",
                "swe-2",
                "swe-2-1",
            ):
                self.assertTrue(devin.included(plan, uid, "free"), (plan, uid))
        for uid in (
            "swe-2-1-high-priority",
            "swe-2-1-ultrafast-high",
            "swe-2-1-max-fast",
            "swe-2-1-ultrafast",
            "SWE-2-1-high",
            "swe-2-1-high ",
            "swe-2-high\n",
            "swe-2-1.1-high",
            "swe-2--max",
            "swe-2-1-2-high",
            "swe-9999",
            "swe-\u0662-high",
            "swe-2-\uff11-high",
            "swe-2-1-max/secret",
            "swe-2-flash-extra",
            "swe-2-speed-high",
            "swe-2-1-fast",
            "gpt-6.2",
            "claude-opus",
        ):
            self.assertFalse(devin.included("max", uid, "free"), uid)
        for tier in ("low", "medium", "high", "unknown", "Free", None):
            self.assertFalse(devin.included("max", HIGH, tier))
        for plan in ("free", "trial", "enterprise", "unknown", "Max", None):
            self.assertFalse(devin.included(plan, HIGH, "free"))

    def test_only_safe_labels_survive_and_empty_duplicate_or_oversize_catalogs_fail(self):
        invalid = (
            "bad/uid",
            "../name",
            "sp ace",
            "a..b",
            "é",
            "private@host",
            "_reserved",
            "a" * 128,
        )
        data = devin.project(
            payload(
                family("../path", model("x"), model("y")),
                family("safe", model(HIGH), *(model(x) for x in invalid)),
            ),
            "max",
        )
        self.assertEqual(data["other"], len(invalid) + 2)
        self.assertEqual(data["families"], [{"id": "safe", "tiers": {"free": [HIGH]}}])
        for raw in [
            payload(),
            payload(family("empty")),
            payload(family("x", model("bad/name"))),
            payload(family("x", model(HIGH), model(HIGH, "Low cost"))),
            payload(family("x", model(HIGH)), family("y", model(HIGH))),
            payload(family("x", model(HIGH)), family("hidden/slug", model(HIGH, "High cost"))),
            payload(family("x", model(HIGH)), family("x", model(MAX))),
            '{"families":[],"families":[]}',
            '{"families":{}}',
            "null",
            "[]",
            "{}",
            '{"families":[null]}',
            '{"families":[{"slug":"x"}]}',
            '{"families":[{"slug":"x","variants":[null]}]}',
            '{"families":[{"slug":"x","variants":[{}]}]}',
            payload(*(family("f" + str(i), model("v" + str(i))) for i in range(257))),
            payload(family("x", *(model("v" + str(i)) for i in range(8193)))),
        ]:
            with self.assertRaises(ValueError):
                devin.project(raw, "max")

    def test_permit_requires_the_exact_free_id_even_when_its_family_has_a_free_peer(self):
        for modern in (True, False):
            with patch(
                "devin_inventory.inventory", return_value=(devin.project(CATALOG, "max"), modern)
            ) as load:
                self.assertEqual(devin.permit(HIGH), (HIGH, modern))
                self.assertEqual(devin.permit(MAX), (MAX, modern))
                for uid in ("swe-2-1-medium", "swe-2-1-priority-high", "gpt-6.2", "named-model"):
                    with self.assertRaises(ValueError):
                        devin.permit(uid)
                self.assertEqual(load.call_count, 3)

    def test_permit_skips_alias_resolution_for_exact_and_preview_models(self):
        uid = "glm-5.3"
        report = devin.project(
            payload(family("swe", model(HIGH)), family("glm", model(uid))), "max"
        )
        calls = 0
        real = devin.SWE_FAMILY

        def fullmatch(name):
            nonlocal calls
            calls += 1
            return real.fullmatch(name)

        with (
            patch("devin_inventory.inventory", return_value=(report, True)),
            patch.object(devin, "SWE_FAMILY", SimpleNamespace(fullmatch=fullmatch)),
        ):
            self.assertEqual(devin.permit(HIGH), (HIGH, True))
            self.assertEqual(devin.permit(uid, preview=uid), (uid, True))
        self.assertEqual(calls, 0)

    def test_a_name_without_a_version_is_the_newest_free_model(self):
        free = [*map(model, ("swe-2-high", HIGH, "swe-10-high", "swe-3", "swe-2-flash-high"))]
        paid = model("swe-11-high", "Low cost"), model("swe-12-priority-high")
        for models, name, newest in [
            (free[:2], "swe-high", HIGH),
            ([*free, *paid], "swe-high", "swe-10-high"),
            (free, "swe-flash-high", "swe-2-flash-high"),
            (free, "swe", "swe-3"),
            (free, "swe-2-high", "swe-2-high"),
            (free, "swe-max", None),
            (paid, "swe-high", None),
        ]:
            report = devin.project(payload(family("swe", *models)), "max")
            with patch("devin_inventory.inventory", return_value=(report, True)):
                if newest:
                    self.assertEqual(devin.permit(name), (newest, True), name)
                else:
                    self.assertRaises(ValueError, devin.permit, name)

    def test_newest_skips_catalog_scan_for_concrete_model_ids(self):
        models = [model(f"swe-{i}-high") for i in range(1, 101)]
        report = devin.project(payload(family("swe", *models)), "max")
        calls = 0
        real = devin.SWE

        def fullmatch(uid):
            nonlocal calls
            calls += 1
            return real.fullmatch(uid)

        with patch.object(devin, "SWE", SimpleNamespace(fullmatch=fullmatch)):
            self.assertEqual(devin.newest(report, HIGH), HIGH)
            self.assertEqual(devin.newest(report, "glm-5.3"), "glm-5.3")
            self.assertEqual(calls, 0)
            self.assertEqual(devin.newest(report, "swe-high"), "swe-100-high")
            self.assertEqual(calls, 0)

    def test_newest_reads_one_index_entry_instead_of_scanning_free_models(self):
        class CountingList(list):
            def __init__(self, items):
                super().__init__(items)
                self.reads = 0

            def __iter__(self):
                for item in super().__iter__():
                    self.reads += 1
                    yield item

        models = [model(f"swe-{i}-high") for i in range(1, 101)]
        report = devin.project(payload(family("swe", *models)), "max")
        free = report["families"][0]["tiers"]["free"]
        report["families"][0]["tiers"]["free"] = CountingList(free)
        self.assertEqual(devin.newest(report, "swe-high"), "swe-100-high")
        self.assertEqual(report["families"][0]["tiers"]["free"].reads, 0)

    def test_newest_matches_family_without_rescanning_uids_with_regex(self):
        models = [model(f"swe-{i}-high") for i in range(1, 101)]
        report = devin.project(payload(family("swe", *models)), "max")
        calls = 0
        real = devin.re.sub

        def count_sub(*args, **kwargs):
            nonlocal calls
            calls += 1
            return real(*args, **kwargs)

        with patch.object(devin.re, "sub", side_effect=count_sub):
            self.assertEqual(devin.newest(report, "swe-high"), "swe-100-high")
        self.assertEqual(calls, 0)

    def test_newest_skips_unrelated_models_in_plain_dict_reports(self):
        models = [model(f"glm-{i}") for i in range(100)] + [model(HIGH)]
        report = json.loads(json.dumps(devin.project(payload(family("mixed", *models)), "max")))
        calls = 0
        real = devin.SWE

        def fullmatch(uid):
            nonlocal calls
            calls += 1
            return real.fullmatch(uid)

        with patch.object(devin, "SWE", SimpleNamespace(fullmatch=fullmatch)):
            self.assertEqual(devin.newest(report, "swe-high"), HIGH)
        self.assertEqual(calls, 1)

    def test_newest_skips_regex_for_models_without_the_requested_suffix(self):
        models = [model(f"swe-{i}-low") for i in range(1, 101)] + [model(HIGH)]
        report = json.loads(json.dumps(devin.project(payload(family("swe", *models)), "max")))
        calls = 0
        real = devin.SWE

        def fullmatch(uid):
            nonlocal calls
            calls += 1
            return real.fullmatch(uid)

        with patch.object(devin, "SWE", SimpleNamespace(fullmatch=fullmatch)):
            self.assertEqual(devin.newest(report, "swe-high"), HIGH)
        self.assertEqual(calls, 1)

    def test_newest_skips_regex_for_other_families_in_plain_dict_reports(self):
        models = [model(f"swe-{i}-flash-high") for i in range(1, 101)] + [model(HIGH), model("swe-3")]
        report = json.loads(json.dumps(devin.project(payload(family("swe", *models)), "max")))
        calls = 0
        real = devin.SWE

        def fullmatch(uid):
            nonlocal calls
            calls += 1
            return real.fullmatch(uid)

        with patch.object(devin, "SWE", SimpleNamespace(fullmatch=fullmatch)):
            for name, newest in (("swe", "swe-3"), ("swe-high", HIGH)):
                calls = 0
                self.assertEqual(devin.newest(report, name), newest)
                self.assertEqual(calls, 1, name)
            self.assertEqual(devin.newest(report, "swe-flash-high"), "swe-100-flash-high")

    def test_newest_skips_empty_suffix_checks_in_plain_dict_reports(self):
        class Counted(str):
            calls = 0

            def endswith(self, *args):
                Counted.calls += 1
                return super().endswith(*args)

        names = [Counted(f"swe-{i}") for i in range(1, 101)] + [Counted(HIGH)]
        report = {"families": [{"id": "swe", "tiers": {"free": names}}]}
        self.assertEqual(devin.newest(report, "swe"), "swe-100")
        self.assertEqual(Counted.calls, 0)
        self.assertEqual(devin.newest(report, "swe-high"), HIGH)
        self.assertEqual(Counted.calls, len(names))

    def test_newest_falls_back_to_families_for_plain_dict_reports(self):
        models = [model(f"swe-{i}-high") for i in range(1, 101)]
        report = json.loads(json.dumps(devin.project(payload(family("swe", *models)), "max")))
        self.assertEqual(devin.newest(report, "swe-high"), "swe-100-high")
        self.assertEqual(devin.newest(report, "swe-max"), "swe-max")

    def test_eligible_skips_catalog_scan_for_ineligible_plan_or_model(self):
        class CountingList(list):
            def __init__(self, items):
                super().__init__(items)
                self.scans = 0

            def __iter__(self):
                self.scans += 1
                return super().__iter__()

        models = [model(f"swe-{i}-high") for i in range(1, 51)]
        report = devin.project(payload(family("swe", *models)), "free")
        report["families"] = CountingList(report["families"])
        self.assertFalse(devin.eligible(report, "swe-1-high", None))
        report["plan"] = "max"
        self.assertFalse(devin.eligible(report, "gpt-6.2", None))
        self.assertFalse(devin.eligible(report, "glm-5.3", "glm-5.4"))
        self.assertFalse(devin.eligible(report, "glm-latest", "glm-latest"))
        self.assertEqual(report["families"].scans, 0)
        self.assertTrue(devin.eligible(report, "swe-1-high", None))
        self.assertEqual(report["families"].scans, 0)

    def test_eligible_skips_preview_validation_for_ineligible_plans(self):
        uid = "glm-5.3"
        report = devin.project(payload(family("glm", model(uid))), "free")
        with patch.object(devin, "preview_uid", wraps=devin.preview_uid) as validate:
            for i in range(100):
                report["plan"] = ("free", "trial", "enterprise", "unknown")[i % 4]
                self.assertFalse(devin.eligible(report, uid, uid))
            self.assertEqual(validate.call_count, 0)
            report["plan"] = "max"
            self.assertTrue(devin.eligible(report, uid, uid))
            validate.assert_called_once_with(uid)

    def test_eligible_skips_validation_for_models_absent_from_the_free_index(self):
        report = devin.project(
            payload(family("swe", model(HIGH), model(MAX, "Low cost"))), "max"
        )
        with patch.object(devin, "included", wraps=devin.included) as validate:
            for i in range(100):
                self.assertFalse(devin.eligible(report, f"swe-{i + 10}-high", None))
                self.assertFalse(devin.eligible(report, MAX, None))
            validate.assert_not_called()
            self.assertTrue(devin.eligible(report, HIGH, None))
            validate.assert_called_once_with("max", HIGH, "free")

    def test_eligible_reads_one_index_entry_instead_of_scanning_the_catalog(self):
        class CountingList(list):
            def __init__(self, items):
                super().__init__(items)
                self.reads = 0

            def __iter__(self):
                for item in super().__iter__():
                    self.reads += 1
                    yield item

        others = [family(f"f{i}", model(f"v{i}")) for i in range(99)]
        report = devin.project(payload(family("swe", model(HIGH)), *others), "max")
        report["families"] = CountingList(report["families"])
        self.assertTrue(devin.eligible(report, HIGH, None))
        self.assertEqual(report["families"].reads, 0)

    def test_indexed_report_checks_each_preview_family_once(self):
        uid = "glm-5.3"
        report = devin.project(payload(family("glm", model(uid))), "max")
        calls = 0
        real = devin.re.match

        def match(pattern, text, *args, **kwargs):
            nonlocal calls
            if text == "glm":
                calls += 1
            return real(pattern, text, *args, **kwargs)

        with patch.object(devin.re, "match", side_effect=match):
            for _ in range(100):
                self.assertTrue(devin.eligible(report, uid, uid))
        self.assertEqual(calls, 1)

    def test_eligible_stops_at_a_forbidden_preview_family_in_plain_dict_reports(self):
        class CountingList(list):
            def __init__(self, items):
                super().__init__(items)
                self.reads = 0

            def __iter__(self):
                for item in super().__iter__():
                    self.reads += 1
                    yield item

        uid = "glm-5.3"
        for name in ("swe", "swe-2", "swe.flash", "swe_high"):
            families = CountingList(
                [{"id": name, "tiers": {"free": [uid]}}]
                + [{"id": f"f{i}", "tiers": {"free": [f"v{i}"]}} for i in range(100)]
            )
            self.assertFalse(devin.eligible({"plan": "max", "families": families}, uid, uid))
            self.assertEqual(families.reads, 1)

    def test_eligible_checks_plain_report_preview_family_once(self):
        uid = "glm-5.3"
        report = {"plan": "max", "families": [{"id": "glm", "tiers": {"free": [uid]}}]}
        calls = 0
        real = devin.re.match

        def match(pattern, text, *args, **kwargs):
            nonlocal calls
            if text == "glm":
                calls += 1
            return real(pattern, text, *args, **kwargs)

        with patch.object(devin.re, "match", side_effect=match):
            for _ in range(100):
                self.assertTrue(devin.eligible(report, uid, uid))
        self.assertEqual(calls, 100)

    def test_eligible_counts_plain_tier_matches_without_python_uid_reads(self):
        class CountingList(list):
            def __init__(self, items):
                super().__init__(items)
                self.reads = 0

            def __iter__(self):
                for item in super().__iter__():
                    self.reads += 1
                    yield item

        for tier, copies, expected in (("free", 1, True), ("free", 2, False), ("low", 1, False)):
            names = CountingList([f"v{i}" for i in range(100 - copies)] + [HIGH] * copies)
            report = {"plan": "max", "families": [{"id": "swe", "tiers": {tier: names}}]}
            with self.subTest(tier=tier, copies=copies):
                self.assertEqual(devin.eligible(report, HIGH, None), expected)
                self.assertEqual(names.reads, 0)

    def test_eligible_rejects_string_tier_values_in_plain_dict_reports(self):
        report = {
            "plan": "max",
            "families": [{"id": "swe", "tiers": {"free": f"wrapped {HIGH}"}}],
        }
        self.assertFalse(devin.eligible(report, HIGH, None))

    def test_eligible_rejects_duplicate_uids_in_plain_dict_reports(self):
        mixed = {
            "plan": "max",
            "families": [{"id": "swe", "tiers": {"free": [HIGH], "low": [HIGH]}}],
        }
        duplicated = {
            "plan": "max",
            "families": [
                {"id": "swe-a", "tiers": {"free": [HIGH]}},
                {"id": "swe-b", "tiers": {"free": [HIGH]}},
            ],
        }
        self.assertFalse(devin.eligible(mixed, HIGH, None))
        self.assertFalse(devin.eligible(duplicated, HIGH, None))

    def test_eligible_rejects_repeated_uid_in_same_tier_of_plain_dict_report(self):
        repeated = {
            "plan": "max",
            "families": [{"id": "swe", "tiers": {"free": [HIGH, HIGH]}}],
        }
        self.assertFalse(devin.eligible(repeated, HIGH, None))

    def test_eligible_stops_scanning_plain_dict_report_after_non_free_or_duplicate_match(self):
        class CountingList(list):
            def __init__(self, items):
                super().__init__(items)
                self.reads = 0

            def __iter__(self):
                for item in super().__iter__():
                    self.reads += 1
                    yield item

        tail = [{"id": f"f{i}", "tiers": {"free": [f"v{i}"]}} for i in range(98)]
        paid = CountingList([{"id": "swe", "tiers": {"low": [HIGH]}}, *tail])
        self.assertFalse(devin.eligible({"plan": "max", "families": paid}, HIGH, None))
        self.assertEqual(paid.reads, 1)
        duplicated = CountingList(
            [
                {"id": "swe-a", "tiers": {"free": [HIGH]}},
                {"id": "swe-b", "tiers": {"free": [HIGH]}},
                *tail,
            ]
        )
        self.assertFalse(devin.eligible({"plan": "max", "families": duplicated}, HIGH, None))
        self.assertEqual(duplicated.reads, 2)

    def test_permit_explains_models_unavailable_for_free_use(self):
        report = devin.project(
            payload(family("swe", model(HIGH, "Low cost"), model(MAX))), "max"
        )
        with patch("devin_inventory.inventory", return_value=(report, True)):
            for uid, preview in (
                (HIGH, None),
                ("swe-9-high", None),
                ("swe-high", None),
                ("glm-5.3", "glm-5.3"),
            ):
                with self.subTest(uid=uid, preview=preview):
                    with self.assertRaises(ValueError) as stopped:
                        devin.permit(uid, preview=preview)
                    self.assertEqual(
                        str(stopped.exception),
                        "Devin did not list the selected model as eligible for free use; "
                        "run python3 -I -S devin_inventory.py and select an eligible free model",
                    )

    def test_permit_explains_unsupported_included_model_names(self):
        with patch("devin_inventory.inventory") as load:
            for uid in ("gpt-6.2", "swe-2-1-priority-high", "glm-5.3"):
                with self.subTest(uid=uid), self.assertRaises(ValueError) as stopped:
                    devin.permit(uid)
                self.assertEqual(
                    str(stopped.exception),
                    "Devin included model name is unsupported; "
                    "use a versioned SWE model such as swe-2-1-high or a family such as swe-high",
                )
            load.assert_not_called()

    def test_permit_explains_invalid_preview_selections(self):
        with patch("devin_inventory.inventory") as load:
            for uid, preview in (
                ("glm-5.3", "glm-5.4"),
                ("glm-latest", "glm-latest"),
                (HIGH, HIGH),
            ):
                with self.subTest(uid=uid, preview=preview):
                    with self.assertRaises(ValueError) as stopped:
                        devin.permit(uid, preview=preview)
                    self.assertEqual(
                        str(stopped.exception),
                        "Devin preview selection is unsupported; "
                        "use the same exact non-SWE model ID for the model and preview, without a moving alias",
                    )
            load.assert_not_called()

    def test_permit_skips_inventory_for_ineligible_model_or_preview(self):
        with patch("devin_inventory.inventory") as load:
            for uid, preview in (
                ("gpt-6.2", None),
                ("swe-2-1-priority-high", None),
                ("glm-5.3", None),
                ("glm-5.3", "glm-5.4"),
                ("glm-latest", "glm-latest"),
                (HIGH, HIGH),
                ("swe-high", "swe-high"),
            ):
                with self.assertRaises(ValueError):
                    devin.permit(uid, preview=preview)
            self.assertEqual(load.call_count, 0)

    def test_project_stops_once_hidden_variant_limit_is_exceeded(self):
        raw = payload(
            *(
                family(f"f{i}", *({"model_uid": "bad/uid"} for _ in range(1000)))
                for i in range(100)
            )
        )
        calls = 0
        real = devin.NAME

        def fullmatch(label):
            nonlocal calls
            calls += 1
            return real.fullmatch(label)

        with (
            patch.object(devin, "NAME", SimpleNamespace(fullmatch=fullmatch)),
            self.assertRaises(ValueError),
        ):
            devin.project(raw, "max")
        self.assertEqual(calls, 8202)


class DevinCommandTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.home = Path(directory.name).resolve()
        self.workspace = self.home / "spool-home" / "devin"
        self.workspace.mkdir(parents=True)
        self.scratch = self.home / "scratch"
        self.scratch.mkdir()
        self.binary = self.home / "devin.exe"
        self.binary.touch()
        self.args = []
        self.modern = True
        self.account = f"Signed in as {PRIVATE}\nPlan: Max\n"
        self.catalog = CATALOG
        self.write_during_scan = False
        self.policy = None
        self.answer = '{"answer":"synthetic"}'
        self.ambient = {
            "HOME": str(self.home),
            "PATH": str(self.home),
            "DEVIN_API_KEY": PRIVATE,
            "DEVIN_PERMISSION_MODE": "dangerous",
            "ANTHROPIC_API_KEY": PRIVATE,
            "OPENAI_API_KEY": PRIVATE,
            "ZAI_CODING_PLAN_KEY": PRIVATE,
            "NODE_OPTIONS": PRIVATE,
            "SYSTEMROOT": os.environ.get("SYSTEMROOT", str(self.home)),
        }
        for patcher in (
            patch.dict(os.environ, self.ambient, clear=True),
            patch("shutil.which", return_value=str(self.binary)),
            patch("subprocess.run", side_effect=self.command),
        ):
            patcher.start()
            self.addCleanup(patcher.stop)

    def command(self, argv, **options):
        args = argv[1:]
        self.args.append(args)
        self.assertIn(argv[0], ("devin", str(self.binary)))
        self.assertNotIn(PRIVATE, json.dumps(args))
        self.assertNotIn(PRIVATE, json.dumps(options["env"]))
        self.assertNotIn("DEVIN_PERMISSION_MODE", options["env"])
        self.assertGreater(options["timeout"], 0)
        if "--print" in args:
            self.assertEqual(Path(options["cwd"]), self.workspace)
            self.assertNotIn("--respect-workspace-trust", args)
            self.assertNotIn("dangerous", args)
            self.assertEqual(options["input"], b"")
            options["stderr"].write(PRIVATE.encode())  # It can name the account, and goes nowhere.
            policy = Path(args[args.index("--config") + 1])
            self.policy = json.loads(policy.read_text())
            self.assertIn(PRIVATE, Path(args[args.index("--prompt-file") + 1]).read_text())
            if isinstance(self.answer, Exception):
                raise self.answer
            data = self.answer
        elif options["stdout"] == subprocess.PIPE:  # The worker's own question, without an inventory.
            self.assertEqual((args, options["stdin"]), (["--help"], subprocess.DEVNULL))
            # An old version can end its help with an error. That is no reason to stop.
            return SimpleNamespace(returncode=2, stdout=b"--process-model MODE" if self.modern else b"Devin help")
        else:
            self.assertEqual(options["stdin"], subprocess.DEVNULL)
            self.assertEqual(options["env"]["NO_COLOR"], "1")
            self.assertNotEqual(Path(options["cwd"]), self.workspace)
            self.assertLessEqual(options["timeout"], 20)
            mode = ["--process-model", "in-process"] if self.modern else []
            if args == ["--help"]:
                data = "--process-model" if self.modern else "Devin help"
            elif args == ["auth", "status", *mode]:
                data = self.account
            elif args == ["models", "list", "--format", "json", *mode]:
                data = self.catalog
                if self.write_during_scan:
                    (self.workspace / "unexpected").write_text("occupied")
            else:
                self.fail("unexpected provider command")
        options["stdout"].write(data.encode())
        return subprocess.CompletedProcess(argv, 0)

    def options(self, *more, provider="devin"):
        with patch.object(sys, "argv", ["worker.py", provider, "--allow-remote", *map(str, more)]):
            return worker.options()

    def included_args(self, uid=HIGH):
        return self.options("--devin-included", "--devin-home-workspace", "--model", uid)

    def dispatch(self, args):
        return worker.cli_request(args, PRIVATE, "writer", self.scratch)

    def receipt(self, role="writer", enrolled=True, preview=None):
        # Run the real entry point, retaining the synthetic command transport.
        payload = dict(
            version=1,
            role=role,
            goal=PRIVATE,
            files={"x.py": "x=2\n"},
            writable=["x.py"],
            briefs=[],
            feedback="",
        )
        argv = [
            worker.__file__,
            "devin",
            "--devin-included",
            "--allow-remote",
            "--devin-workspace",
            str(self.workspace),
            "--model",
            HIGH,
        ]
        if enrolled:
            argv.append("--decline-events")
        if preview:
            argv[argv.index("--model") + 1] = preview
            argv.extend(["--devin-preview", preview])
        wire = BytesIO()
        request = BytesIO(json.dumps(payload).encode())
        with (
            patch.object(sys, "argv", argv),
            patch.object(sys, "stdin", SimpleNamespace(buffer=request)),
            patch.object(sys, "stdout", SimpleNamespace(buffer=wire)),
            patch.object(signal, "signal"),
            # Else a call that failed ends this test on a computer without ps.
            patch.object(os, "killpg", create=True),
            self.assertRaises(SystemExit) as exit,
        ):
            runpy.run_path(worker.__file__, run_name="__main__")
        self.assertNotIn(PRIVATE, str(exit.exception.code))
        self.assertNotIn(PRIVATE.encode(), wire.getvalue())
        return exit.exception.code, wire.getvalue()

    def test_preview_uid_is_bound_to_the_exact_model_before_every_prompt(self):
        uid = "glm-5.3"
        base = ["--devin-home-workspace", "--model", uid]
        for argv in (
            [*base, "--devin-preview", uid],
            [*base, "--devin-included"],
            [*base, "--devin-included", "--devin-preview", "glm-5.4"],
            [
                "--devin-home-workspace",
                "--model",
                HIGH,
                "--devin-included",
                "--devin-preview",
                HIGH,
            ],
        ):
            with self.assertRaises(worker.Refusal):
                self.options(*argv)
        args = self.options(*base, "--devin-included", "--devin-preview", uid, "--decline-events")
        self.catalog = payload(family("glm", model(uid), model("glm-5.4")))
        self.dispatch(args)
        self.assertEqual(self.args[-1][-2:], ["--model", uid])
        self.catalog = payload(family("glm", model(uid, "Med cost"), model("glm-5.4")))
        self.assertEqual(
            self.receipt(preview=uid), (67, b'{"version":1,"status":"dispatch_declined"}')
        )
        self.assertEqual(sum("--print" in args for args in self.args), 1)

    def test_every_free_model_may_be_named_and_is_looked_up_before_every_prompt(self):
        free = ["--devin-home-workspace", "--devin-included", "--devin-free", "--decline-events", "--model"]
        glm = "glm-5.3"
        for argv in (
            ["--devin-home-workspace", "--devin-free", "--model", glm],
            [*free, glm, "--devin-preview", glm],
            [*free, "glm-latest"],
            [*free, "swe-2-1-priority-high"],
        ):
            with self.assertRaises(worker.Refusal):
                self.options(*argv)
        self.catalog = payload(family("glm", model(glm), model("glm-5.4", "Low cost")), family("swe", model(HIGH)))
        for uid in (glm, HIGH):
            self.dispatch(self.options(*free, uid))
            self.assertEqual(self.args[-1][-2:], ["--model", uid])
        for uid in ("glm-5.4", "glm-9"):
            with self.assertRaises(worker.DispatchDeclined):
                self.dispatch(self.options(*free, uid))
        self.assertEqual(sum("--print" in args for args in self.args), 2)

    def test_a_model_that_ended_without_a_word_is_looked_up_again_before_the_next_prompt(self):
        glm, real = "glm-5.3", self.command
        for later, turns in (("Free", 2), ("Low cost", 1)):
            self.args.clear()
            self.catalog = payload(family("glm", model(glm)))

            def cli(argv, **options):
                if argv[1:3] == ["list", "--format"]:
                    return SimpleNamespace(stdout=json.dumps([dict(id="calm-river", title=self.title)]))
                if "--print" not in argv:
                    return real(argv, **options)
                if "--resume" in argv:
                    self.args.append(argv[1:])
                    options["stdout"].write(self.answer.encode())
                    return subprocess.CompletedProcess(argv, 0)
                self.args.append(argv[1:])
                self.title = Path(argv[argv.index("--prompt-file") + 1]).read_text().split("\n")[0]
                self.catalog = payload(family("glm", model(glm, later)))
                options["stderr"].write(worker.SILENT)
                raise subprocess.CalledProcessError(1, argv)

            args = self.options("--devin-home-workspace", "--devin-included", "--devin-free", "--decline-events", "--model", glm)
            with self.subTest(later=later), patch("subprocess.run", side_effect=cli):
                if turns == 2:
                    self.dispatch(args)
                else:
                    # The first turn has run, so this is no call that never began.
                    with self.assertRaises(worker.Refusal) as end:
                        self.dispatch(args)
                    self.assertNotIsInstance(end.exception, worker.DispatchDeclined)
            self.assertEqual(sum("--print" in args for args in self.args), turns)

    def over(self, code, data):
        """The call ended, and it does not claim that it never began."""
        self.assertIn((code, json.loads(data)["status"]), ((66, "proposal_rejected"), (68, "worker_stopped")))

    def test_only_opted_in_preflight_failure_can_attest_non_dispatch(self):
        marker = (67, b'{"version":1,"status":"dispatch_declined"}')
        self.catalog = payload(family("swe", model(HIGH, "Low cost"), model(MAX)))
        self.assertEqual(self.receipt(), marker)
        for role, enabled in (("reader", True), ("writer", False)):
            self.over(*self.receipt(role, enabled))
        self.catalog = CATALOG
        self.account = "Signed out\nPlan: Max"
        self.assertEqual(self.receipt(), marker)
        self.account = "Logged in\nPlan: Max"
        self.write_during_scan = True
        self.assertEqual(self.receipt(), marker)
        self.assertEqual(self.receipt(), marker)
        self.assertFalse(any("--print" in args for args in self.args))

    def test_deadline_or_post_launch_content_and_exit_cannot_certify_non_dispatch(self):
        marker = '{"version":1,"status":"dispatch_declined"}'
        for timeout in (TimeoutError(PRIVATE), subprocess.TimeoutExpired(PRIVATE, 1)):
            with patch("subprocess.run", side_effect=timeout):
                self.over(*self.receipt())
        for self.answer in (
            marker,
            "broken",
            subprocess.TimeoutExpired(PRIVATE, 1),
            subprocess.CalledProcessError(67, PRIVATE, output=marker),
        ):
            self.args.clear()
            self.over(*self.receipt())
            self.assertEqual(sum("--print" in args for args in self.args), 1)

    def test_inventory_commands_do_not_inherit_an_interactive_terminal(self):
        seen = []
        real = self.command

        def capture(argv, **options):
            seen.append(
                {
                    key: options[key]
                    for key in ("creationflags", "start_new_session")
                    if key in options
                }
            )
            return real(argv, **options)

        with patch("subprocess.run", side_effect=capture):
            devin.inventory()
        detached = getattr(subprocess, "DETACHED_PROCESS", 0x00000008)
        wanted = (
            {"creationflags": detached}
            if os.name == "nt"
            else {"start_new_session": True}
        )
        self.assertEqual(seen, [wanted] * 3)

    def test_inventory_only_uses_documented_status_and_structured_models(self):
        for self.modern in (True, False):
            self.args.clear()
            report, modern = devin.inventory()
            self.assertIs(modern, self.modern)
            self.assertEqual(report["plan"], "max")
            self.assertNotIn(PRIVATE, json.dumps(report))
            mode = ["--process-model", "in-process"] if modern else []
            self.assertEqual(
                self.args,
                [
                    ["--help"],
                    ["auth", "status", *mode],
                    ["models", "list", "--format", "json", *mode],
                ],
            )

    def test_help_ending_in_an_error_still_shows_its_features(self):
        real = self.command

        def cli(argv, **options):
            done = real(argv, **options)
            return subprocess.CompletedProcess(argv, 2) if argv[1:] == ["--help"] else done

        for self.modern in (True, False):
            with patch("subprocess.run", side_effect=cli):
                report, modern = devin.inventory()
            self.assertIs(modern, self.modern)
            self.assertEqual(report["plan"], "max")
            self.assertEqual(report["families"], devin.project(CATALOG, "max")["families"])

    def test_help_requires_the_exact_process_model_option(self):
        self.modern = False
        real = self.command

        def cli(argv, **options):
            if argv[1:] == ["--help"]:
                self.args.append(argv[1:])
                options["stdout"].write(b"Usage: devin --process-models")
                return subprocess.CompletedProcess(argv, 0)
            return real(argv, **options)

        with patch("subprocess.run", side_effect=cli):
            report, modern = devin.inventory()
        self.assertFalse(modern)
        self.assertEqual(report["plan"], "max")
        self.assertEqual(
            self.args,
            [["--help"], ["auth", "status"], ["models", "list", "--format", "json"]],
        )

    def test_help_written_to_stderr_still_shows_its_features(self):
        real = self.command

        def cli(argv, **options):
            if argv[1:] == ["--help"]:
                if options["stderr"] == subprocess.STDOUT:
                    options["stdout"].write(
                        b"--process-model" if self.modern else b"Devin help"
                    )
                return subprocess.CompletedProcess(argv, 2)
            return real(argv, **options)

        for self.modern in (True, False):
            with patch("subprocess.run", side_effect=cli):
                report, modern = devin.inventory()
            self.assertIs(modern, self.modern)
            self.assertEqual(report["plan"], "max")
            self.assertEqual(report["families"], devin.project(CATALOG, "max")["families"])

    def test_failed_authentication_status_never_fetches_the_model_catalog(self):
        for failure in ("Authentication: failed", "Login: failed"):
            self.account = f"Signed in\nPlan: Max\n{failure}"
            self.args.clear()
            with self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_authentication_that_has_failed_never_fetches_the_model_catalog(self):
        for failure in ("Authentication has failed", "Login has failed"):
            self.account = f"Signed in\nPlan: Max\n{failure}"
            self.args.clear()
            with self.subTest(failure=failure), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_denied_authentication_never_fetches_the_model_catalog(self):
        for failure in ("Authentication: denied", "Login denied", "Sign-in: denied"):
            self.account = f"Signed in\nPlan: Max\n{failure}"
            self.args.clear()
            with self.subTest(failure=failure), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_authentication_error_never_fetches_the_model_catalog(self):
        for failure in ("Authentication: error", "Login error", "Sign-in: error"):
            self.account = f"Signed in\nPlan: Max\n{failure}"
            self.args.clear()
            with self.subTest(failure=failure), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_failure_to_sign_in_never_fetches_the_model_catalog(self):
        for failure in ("Failed to authenticate", "Failed to log in", "Unable to sign in", "Failed to\nlogin"):
            self.account = f"Signed in\nPlan: Max\n{failure}"
            self.args.clear()
            with self.subTest(failure=failure), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_sign_in_that_could_not_be_done_never_fetches_the_model_catalog(self):
        for failure in ("Could not log in", "Couldn't sign in", "Cannot authenticate", "Can’t log in"):
            self.account = f"Signed in\nPlan: Max\n{failure}"
            self.args.clear()
            with self.subTest(failure=failure), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_unauthorized_status_never_fetches_the_model_catalog(self):
        for status in ("Unauthorized", "401 Unauthorized"):
            self.account = f"Signed in\nPlan: Max\n{status}"
            self.args.clear()
            with self.subTest(status=status), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_unsuccessful_authentication_never_fetches_the_model_catalog(self):
        for failure in (
            "Authentication: unsuccessful",
            "Authentication was unsuccessful",
            "Login: unsuccessful",
        ):
            self.account = f"Signed in\nPlan: Max\n{failure}"
            self.args.clear()
            with self.subTest(failure=failure), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_hyphenated_sign_in_failure_never_fetches_the_model_catalog(self):
        for failure in ("Sign-in: failed", "Log-in: failed"):
            self.account = f"Signed in\nPlan: Max\n{failure}"
            self.args.clear()
            with self.subTest(failure=failure), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_hyphenated_signed_in_failure_never_fetches_the_model_catalog(self):
        for failure in ("Signed-in: failed", "Logged-in failed"):
            self.account = f"Signed in\nPlan: Max\n{failure}"
            self.args.clear()
            with self.subTest(failure=failure), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_whitespace_sign_in_failure_never_fetches_the_model_catalog(self):
        for failure in ("Sign in: failed", "Log in failed", "Sign\tin: unsuccessful", "Log\nin: failure"):
            self.account = f"Signed in\nPlan: Max\n{failure}"
            self.args.clear()
            with self.subTest(failure=failure), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_empty_sign_in_field_never_fetches_the_model_catalog(self):
        for status in ("Signed in:", "Logged in:  ", "Status: Logged in :"):
            self.account = f"{status}\nPlan: Max\n"
            self.args.clear()
            with self.subTest(status=status), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_hyphenated_signed_out_status_never_fetches_the_model_catalog(self):
        for status in ("Signed-out", "Session: logged-out", "Not signed-in", "Not currently logged-in", "Signed-in: no"):
            self.account = f"Logged in\nPlan: Max\n{status}\n"
            self.args.clear()
            with self.subTest(status=status), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_no_longer_signed_in_never_fetches_the_model_catalog(self):
        for status in ("You are no longer logged in", "No longer signed in", "No longer authenticated"):
            self.account = f"Logged in\nPlan: Max\n{status}\n"
            self.args.clear()
            with self.subTest(status=status), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_contracted_sign_out_never_fetches_the_model_catalog(self):
        for status in ("You aren't logged in", "You aren’t signed in", "Devin isn't authenticated"):
            self.account = f"Logged in\nPlan: Max\n{status}\n"
            self.args.clear()
            with self.subTest(status=status), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_numeric_false_sign_in_never_fetches_the_model_catalog(self):
        for status in ("Signed in: 0", "Logged in: 0"):
            self.account = f"{status}\nPlan: Max\n"
            self.args.clear()
            with self.subTest(status=status), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_incomplete_sign_in_phrase_never_fetches_the_model_catalog(self):
        for status in ("Signed in-progress", "Logged in-progress", "Status: Logged in-progress"):
            self.account = f"{status}\nPlan: Max\n"
            self.args.clear()
            with self.subTest(status=status), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_unconfirmed_sign_in_state_never_fetches_the_model_catalog(self):
        for status in (
            "Signed in: pending",
            "Logged in: unknown",
            "Signed in pending",
            "Status: Logged in maybe",
        ):
            self.account = f"{status}\nPlan: Max\n"
            self.args.clear()
            with self.subTest(status=status), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_sign_in_request_never_fetches_the_model_catalog(self):
        for status in ("Please sign in", "Please log in", "Sign-in required", "Login required",
                       "Authentication required", "Authentication is required", "Login is required",
                       "Authentication: required", "Login: required", "Sign-in: required"):
            self.account = f"Signed in\nPlan: Max\n{status}\n"
            self.args.clear()
            with self.subTest(status=status), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_sign_in_error_code_never_fetches_the_model_catalog(self):
        for code in ("token_expired", "login_required", "not_authenticated", "logged_out", "logged_in: false",
                     "login-required", "not-authenticated", "authentication-failed",
                     "token_revoked", "session revoked"):
            self.account = f"Signed in\nPlan: Max\nError: {code}\n"
            self.args.clear()
            with self.subTest(code=code), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_sign_in_question_never_fetches_the_model_catalog(self):
        for status in (
            "Signed in?", "Status: Logged in ?", "Signed in: ?", "Status: Logged in : ?"
        ):
            self.account = f"{status}\nPlan: Max\n"
            self.args.clear()
            with self.subTest(status=status), self.assertRaises(ValueError):
                devin.permit(HIGH)
            self.assertEqual(
                self.args,
                [["--help"], ["auth", "status", "--process-model", "in-process"]],
            )

    def test_ineligible_plan_never_fetches_the_model_catalog(self):
        status = [["--help"], ["auth", "status", "--process-model", "in-process"]]
        for self.account in (
            "Logged in\nPlan: Free",
            "Logged in\nPlan: Enterprise",
            "Signed out\nPlan: Max",
        ):
            for uid, preview in ((HIGH, None), ("glm-5.3", "glm-5.3")):
                self.args.clear()
                with self.assertRaises(ValueError):
                    devin.permit(uid, preview=preview)
                self.assertEqual(self.args, status)
            self.args.clear()
            report, _ = devin.inventory()
            self.assertTrue(report["families"])
            self.assertEqual(len(self.args), 3)

    def test_permit_says_how_to_restore_an_included_plan(self):
        self.account = "Signed out\nPlan: Max\n"
        with self.assertRaises(ValueError) as stopped:
            devin.permit(HIGH)
        self.assertEqual(
            str(stopped.exception),
            "Devin could not confirm an included plan; "
            "run `devin auth login`, sign in with a Pro, Max, or Team plan and try again",
        )
        self.assertEqual(
            self.args,
            [["--help"], ["auth", "status", "--process-model", "in-process"]],
        )

    def test_permit_names_a_recognized_plan_that_is_not_included(self):
        for plan in ("Free", "Trial", "Enterprise"):
            self.account = f"Signed in as {PRIVATE}\nPlan: {plan}\n"
            with self.subTest(plan=plan), self.assertRaises(ValueError) as stopped:
                devin.permit(HIGH)
            self.assertEqual(
                str(stopped.exception),
                f"Devin reports the {plan.lower()} plan, which is not an included plan; "
                "run `devin auth login`, sign in with a Pro, Max, or Team plan and try again",
            )

    def test_worker_checks_the_model_and_tier_again_before_every_dispatch(self):
        args = self.included_args()
        self.assertEqual(args.devin_workspace, self.workspace)
        self.assertEqual(self.dispatch(args), ('{"answer":"synthetic"}', None))
        self.assertEqual(len(self.args), 4)
        argv = self.args[-1]
        self.assertEqual(argv[argv.index("--model") + 1], HIGH)
        self.assertEqual(argv[argv.index("--permission-mode") + 1], "normal")
        self.assertEqual(argv[argv.index("--process-model") + 1], "in-process")
        self.assertFalse(self.policy["subagents_enabled"])
        self.assertFalse(any(self.policy["read_config_from"].values()))
        for rule in ("exec", "edit", "read", "mcp__*", "Fetch(https://*/*)"):
            self.assertIn(rule, self.policy["permissions"]["deny"])
        self.catalog = payload(family("swe", model(HIGH, "Low cost"), model(MAX)))
        with self.assertRaises(worker.Refusal):
            self.dispatch(args)
        self.assertEqual(sum("--print" in argv for argv in self.args), 1)
        self.assertEqual(sum("status" in argv for argv in self.args), 2)

    def test_legacy_auto_and_explicit_absolute_workspace(self):
        self.modern = False
        args = self.options("--devin-workspace", self.workspace, "--devin-included", "--model", MAX)
        self.dispatch(args)
        argv = self.args[-1]
        self.assertEqual(argv[argv.index("--permission-mode") + 1], "auto")
        self.assertNotIn("--process-model", argv)
        self.assertEqual(argv[argv.index("--model") + 1], MAX)

    def test_a_family_asks_for_its_newest_model_and_says_which(self):
        args = self.included_args("swe-high")
        with patch.object(args.steps, "tell") as tell:
            self.dispatch(args)
        self.assertEqual(self.args[-1][-2:], ["--model", HIGH])
        tell.assert_any_call(model=HIGH)

    def test_metered_uid_does_not_masquerade_as_a_verified_free_variant(self):
        args = self.options("--devin-workspace", self.workspace, "--model", "gpt-6.2")
        self.assertFalse(args.devin_included)
        for self.modern in (True, False):
            self.args.clear()
            self.dispatch(args)
            self.assertEqual(self.args[:-1], [["--help"]])
            self.assertEqual(self.args[-1][-2:], ["--model", "gpt-6.2"])
            # Else its session could go on in the background after the call.
            mode = self.args[-1][self.args[-1].index("--verbosity") + 2:self.args[-1].index("--prompt-file")]
            self.assertEqual(mode, ["--process-model", "in-process"] if self.modern else [])

    def test_missing_plan_unlisted_uid_and_workspace_change_stop_before_prompt(self):
        args = self.included_args()
        for self.account, self.catalog in [
            ("Logged in\nPlan: Free", CATALOG),
            ("Logged in\nPlan: Trial", CATALOG),
            ("Logged in\nPlan: Enterprise", CATALOG),
            ("Plan: Pro", CATALOG),
            ("not logged in\nPlan: Pro", CATALOG),
            (PRIVATE, CATALOG),
            ("Logged in\nPlan: Max", PRIVATE),
            ("Logged in\nPlan: Max", payload(family("swe", model(MAX)))),
        ]:
            with self.assertRaises(worker.Refusal) as refusal:
                self.dispatch(args)
            self.assertNotIn(PRIVATE, str(refusal.exception))
        self.catalog = CATALOG
        self.account = "Signed in\nPlan: Max"
        self.write_during_scan = True
        with self.assertRaises(worker.Refusal):
            self.dispatch(args)
        self.assertFalse(any("--print" in argv for argv in self.args))

    def test_workspace_and_model_flags_are_specific_to_devin(self):
        for flags in [
            ["--devin-home-workspace", "--decline-events", "--model", HIGH],
            ["--devin-home-workspace", "--devin-workspace", self.workspace],
            ["--devin-home-workspace", "--devin-included"],
            ["--devin-included", "--model", HIGH],
            ["--devin-included", "--model", "swe-2-1-priority-high", "--devin-home-workspace"],
            ["--devin-included", "--model", "swe-2-1-ultrafast", "--devin-home-workspace"],
            ["--devin-included", "--model", "gpt-6.2", "--devin-home-workspace"],
        ]:
            with self.assertRaises(worker.Refusal):
                self.options(*flags)
        for flag in ("--devin-home-workspace", "--devin-included"):
            with self.assertRaises(worker.Refusal):
                self.options(flag, "--model", HIGH, provider="codex")
        args = self.options("--devin-workspace", "relative", "--devin-included", "--model", HIGH)
        with self.assertRaises(worker.Refusal):
            self.dispatch(args)
        self.assertEqual(self.args, [])

    def test_unsupported_cli_and_oversize_reply_fail_closed(self):
        with patch("shutil.which", return_value=None), self.assertRaises(ValueError):
            devin.inventory()
        with patch("devin_inventory.LIMIT", 8), self.assertRaises(ValueError):
            devin.inventory()
        with (
            patch("subprocess.run", return_value=SimpleNamespace(returncode=1)),
            self.assertRaises(ValueError),
        ):
            devin.inventory()
        with (
            patch("devin_inventory.time.monotonic", side_effect=[1, 25]),
            self.assertRaises(TimeoutError),
        ):
            devin.inventory()

    def test_reading_command_output_reserves_only_a_small_block(self):
        asked = []

        class Output(BytesIO):
            def read(self, size=-1):
                asked.append(size)
                return super().read(size)

        self.catalog = CATALOG + " " * 200_000
        with patch.object(devin.tempfile, "TemporaryFile", side_effect=lambda **_: Output()):
            report, _ = devin.inventory()
        self.assertEqual(report["families"], devin.project(CATALOG, "max")["families"])
        self.assertLessEqual(max(asked), len(self.catalog))

    def test_each_command_output_is_read_in_one_step(self):
        read = []

        class Output(BytesIO):
            def read(self, size=-1):
                chunk = super().read(size)
                read.append(len(chunk))
                return chunk

        self.catalog = CATALOG + " " * 4_000_000
        with patch.object(devin.tempfile, "TemporaryFile", side_effect=lambda **_: Output()):
            report, _ = devin.inventory()
        self.assertEqual(report["families"], devin.project(CATALOG, "max")["families"])
        self.assertEqual(len(read), 3)

    def test_catalog_output_that_grows_while_reading_is_rejected(self):
        class GrowingOutput(BytesIO):
            grown = False

            def read(self, size=-1):
                chunk = super().read(size)
                if (
                    chunk
                    and not self.grown
                    and self.getvalue().startswith(b"{\"families\"")
                ):
                    position = self.tell()
                    self.seek(0, 2)
                    self.write(b"!")
                    self.seek(position)
                    self.grown = True
                return chunk

        with (
            patch.object(devin.tempfile, "TemporaryFile", side_effect=lambda **_: GrowingOutput()),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertIn("Could not read temporary storage", str(stopped.exception))
        self.assertEqual(len(self.args), 3)

    def test_incomplete_command_output_is_rejected(self):
        class ShortOutput(BytesIO):
            def read(self, size=-1):
                return b""

        with (
            patch.object(devin.tempfile, "TemporaryFile", side_effect=lambda **_: ShortOutput()),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertIn("Could not read temporary storage", str(stopped.exception))
        self.assertEqual(self.args, [["--help"]])

    def test_command_output_is_not_read_again_once_it_is_complete(self):
        read = []

        class Output(BytesIO):
            def read(self, size=-1):
                chunk = super().read(size)
                read.append(len(chunk))
                return chunk

        with patch.object(devin.tempfile, "TemporaryFile", side_effect=lambda **_: Output()):
            devin.inventory()
        self.assertEqual(len(read), 3)
        self.assertNotIn(0, read)

    def test_successful_catalog_command_cannot_exceed_the_inventory_deadline(self):
        elapsed = [0]
        real = self.command

        def cli(argv, **options):
            result = real(argv, **options)
            if argv[1:3] == ["models", "list"]:
                elapsed[0] = 21
            return result

        with (
            patch("devin_inventory.time.monotonic", side_effect=lambda: elapsed[0]),
            patch("subprocess.run", side_effect=cli),
            self.assertRaises(TimeoutError) as stopped,
        ):
            devin.inventory()
        self.assertEqual(str(stopped.exception), devin.TIMEOUT_MESSAGE)
        self.assertEqual(len(self.args), 3)

    def test_catalog_parsing_cannot_exceed_the_inventory_deadline(self):
        elapsed = [0]
        real = devin.project

        def project(raw, plan):
            report = real(raw, plan)
            elapsed[0] = 21
            return report

        with (
            patch("devin_inventory.time.monotonic", side_effect=lambda: elapsed[0]),
            patch.object(devin, "project", side_effect=project),
            self.assertRaises(TimeoutError) as stopped,
        ):
            devin.inventory()
        self.assertEqual(str(stopped.exception), devin.TIMEOUT_MESSAGE)
        self.assertEqual(len(self.args), 3)

    def test_expired_inventory_command_is_reported_as_a_deadline(self):
        message = (
            "Devin did not answer within 20 seconds; check the connection and try again"
        )
        with (
            patch(
                "subprocess.run", side_effect=subprocess.TimeoutExpired("devin", 1)
            ),
            self.assertRaises(TimeoutError) as stopped,
        ):
            devin.inventory()
        self.assertEqual(str(stopped.exception), message)
        with (
            patch("devin_inventory.time.monotonic", side_effect=[1, 25]),
            self.assertRaises(TimeoutError) as stopped,
        ):
            devin.inventory()
        self.assertEqual(str(stopped.exception), message)

    def test_transport_timeout_details_do_not_enter_logs(self):
        with (
            patch("subprocess.run", side_effect=TimeoutError(PRIVATE)),
            self.assertRaises(TimeoutError) as stopped,
        ):
            devin.inventory()
        self.assertEqual(str(stopped.exception), devin.TIMEOUT_MESSAGE)
        rendered = "".join(
            traceback.format_exception(
                type(stopped.exception),
                stopped.exception,
                stopped.exception.__traceback__,
            )
        )
        self.assertNotIn(PRIVATE, rendered)

    def test_timeout_is_reported_apart_from_other_failures(self):
        message = "Devin did not answer within 20 seconds; check the connection and try again"
        for slow in (
            patch("subprocess.run", side_effect=subprocess.TimeoutExpired(PRIVATE, 1)),
            patch("devin_inventory.time.monotonic", side_effect=[1, 25]),
        ):
            with (
                patch.object(sys, "argv", [devin.__file__]),
                slow,
                self.assertRaises(SystemExit) as stopped,
            ):
                runpy.run_path(devin.__file__, run_name="__main__")
            self.assertEqual(stopped.exception.code, message)

    def test_unusable_catalog_is_reported_apart_from_other_failures(self):
        message = (
            "Devin returned an unusable model catalog; "
            "update the Devin CLI and try again"
        )
        for self.catalog in (PRIVATE,):
            with (
                patch.object(sys, "argv", [devin.__file__]),
                self.assertRaises(SystemExit) as stopped,
            ):
                runpy.run_path(devin.__file__, run_name="__main__")
            self.assertEqual(stopped.exception.code, message)
            self.assertEqual(self.args[-1][:3], ["models", "list", "--format"])
            self.assertNotIn(PRIVATE, str(stopped.exception.code))

    def test_empty_catalog_names_the_command_and_explains_recovery(self):
        self.catalog = ""
        with (
            patch.object(sys, "argv", [devin.__file__]),
            self.assertRaises(SystemExit) as stopped,
        ):
            runpy.run_path(devin.__file__, run_name="__main__")
        self.assertEqual(
            stopped.exception.code,
            "`devin models list` produced no output; "
            "check the Devin CLI installation and try again",
        )
        self.assertEqual(len(self.args), 3)

    def test_unusable_catalog_error_does_not_keep_the_raw_output(self):
        self.catalog = PRIVATE
        with self.assertRaises(devin.UnusableCatalog) as stopped:
            devin.inventory()
        self.assertIsNone(stopped.exception.__context__)

    def test_unusable_catalog_without_a_confirmed_sign_in_says_to_sign_in(self):
        self.catalog = f"Please sign in {PRIVATE}"
        for self.account in ("Signed out\n", "Please sign in\n"):
            with (
                self.subTest(account=self.account),
                patch.object(sys, "argv", [devin.__file__]),
                self.assertRaises(SystemExit) as stopped,
            ):
                runpy.run_path(devin.__file__, run_name="__main__")
            self.assertEqual(
                stopped.exception.code,
                "Devin returned an unusable model catalog and could not confirm the sign-in; "
                "run `devin auth login` and try again, then update the Devin CLI if it still fails",
            )

    def test_deeply_nested_catalog_is_reported_as_unusable(self):
        self.catalog = "[" * 500_000
        with self.assertRaises(devin.UnusableCatalog) as stopped:
            devin.inventory()
        self.assertEqual(
            str(stopped.exception),
            "Devin returned an unusable model catalog; "
            "update the Devin CLI and try again",
        )
        self.assertEqual(len(self.args), 3)

    def test_signaled_help_stops_inventory_and_names_its_signal(self):
        def cli(argv, **options):
            self.args.append(argv[1:])
            options["stdout"].write(b"--process-model")
            return subprocess.CompletedProcess(argv, -signal.SIGTERM)

        with (
            patch("subprocess.run", side_effect=cli),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertEqual(
            str(stopped.exception),
            f"`devin --help` was stopped by signal {signal.SIGTERM.value}; "
            "check why the Devin CLI was stopped and try again",
        )
        self.assertEqual(self.args, [["--help"]])

    def test_signaled_command_is_named_with_its_signal(self):
        real = self.command

        def cli(argv, **options):
            if argv[1:3] == ["auth", "status"]:
                self.args.append(argv[1:])
                return subprocess.CompletedProcess(argv, -signal.SIGTERM)
            return real(argv, **options)

        with (
            patch("subprocess.run", side_effect=cli),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertEqual(
            str(stopped.exception),
            f"`devin auth status` was stopped by signal {signal.SIGTERM.value}; "
            "check why the Devin CLI was stopped and try again",
        )
        self.assertEqual(
            self.args,
            [["--help"], ["auth", "status", "--process-model", "in-process"]],
        )

    def test_failed_command_is_named_with_its_exit_status(self):
        real = self.command
        for failing, step in (
            ("auth status", "`devin auth login` to sign in"),
            ("models list", "`devin auth status` to check sign-in"),
        ):

            def cli(argv, **options):
                done = real(argv, **options)
                return subprocess.CompletedProcess(argv, 1) if " ".join(argv[1:3]) == failing else done

            with (
                patch.object(sys, "argv", [devin.__file__]),
                patch("subprocess.run", side_effect=cli),
                self.assertRaises(SystemExit) as stopped,
            ):
                runpy.run_path(devin.__file__, run_name="__main__")
            self.assertEqual(
                stopped.exception.code,
                f"`devin {failing}` failed with exit status 1; "
                f"run {step}, check the connection and try again",
            )

    def test_failed_catalog_without_a_confirmed_sign_in_says_to_sign_in(self):
        real = self.command
        self.account = "Signed out\n"

        def cli(argv, **options):
            done = real(argv, **options)
            return subprocess.CompletedProcess(argv, 1) if argv[1:3] == ["models", "list"] else done

        with (
            patch("subprocess.run", side_effect=cli),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertEqual(
            str(stopped.exception),
            "`devin models list` failed with exit status 1; "
            "run `devin auth login` to sign in, check the connection and try again",
        )
        self.assertEqual(len(self.args), 3)

    def test_empty_or_oversize_help_or_status_is_reported_apart_from_other_failures(self):
        real = self.command
        for target in ("--help", "auth status"):

            def cli(argv, **options):
                if " ".join(argv[1:3]) == target:
                    return subprocess.CompletedProcess(argv, 0)
                return real(argv, **options)

            with (
                patch.object(sys, "argv", [devin.__file__]),
                patch("subprocess.run", side_effect=cli),
                self.assertRaises(SystemExit) as stopped,
            ):
                runpy.run_path(devin.__file__, run_name="__main__")
            self.assertEqual(
                stopped.exception.code,
                f"`devin {target}` produced no output; check the Devin CLI installation and try again",
            )
        with (
            patch("devin_inventory.LIMIT", 8),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertEqual(
            str(stopped.exception),
            "`devin --help` produced too much output; check the Devin CLI installation and try again",
        )

    def test_oversize_output_is_refused_before_any_of_it_is_read(self):
        read = []

        class Output(BytesIO):
            def read(self, size=-1):
                chunk = super().read(size)
                read.append(len(chunk))
                return chunk

        with (
            patch("devin_inventory.LIMIT", 8),
            patch.object(devin.tempfile, "TemporaryFile", side_effect=lambda **_: Output()),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertIn("produced too much output", str(stopped.exception))
        self.assertEqual(sum(read), 0)

    def test_oversize_catalog_names_the_failed_command(self):
        with (
            patch("devin_inventory.LIMIT", 128),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertEqual(
            str(stopped.exception),
            "`devin models list` produced too much output; "
            "check the Devin CLI installation and try again",
        )
        self.assertEqual(len(self.args), 3)

    def test_missing_cli_is_reported_apart_from_other_failures(self):
        message = "Devin CLI not found; install it or add its absolute directory to PATH and try again"
        with (
            patch.object(sys, "argv", [devin.__file__]),
            patch("shutil.which", return_value=None),
            self.assertRaises(SystemExit) as stopped,
        ):
            runpy.run_path(devin.__file__, run_name="__main__")
        self.assertEqual(stopped.exception.code, message)

    def test_unsupported_cli_path_explains_how_to_fix_it(self):
        message = (
            "Devin CLI lookup returned an unsupported path; "
            "install the Devin CLI at an absolute path (an .exe on Windows) and try again"
        )
        for binary in ("relative/devin.exe", str(self.home / "devin.cmd")):
            with (
                patch.object(devin.os, "name", "nt"),
                patch.object(devin, "Path", type(self.home)),
                patch.object(sys, "argv", [devin.__file__]),
                patch("shutil.which", return_value=binary),
                self.assertRaises(devin.MissingCLI) as stopped,
            ):
                devin.inventory()
            self.assertEqual(str(stopped.exception), message)
        self.assertEqual(self.args, [])

    def test_nul_in_cli_path_is_reported_before_launch(self):
        with (
            patch("shutil.which", return_value=str(self.binary) + "\x00" + PRIVATE),
            patch("subprocess.run", side_effect=ValueError(PRIVATE)) as launch,
            self.assertRaises(devin.MissingCLI) as stopped,
        ):
            devin.inventory()
        self.assertEqual(
            str(stopped.exception),
            "Devin CLI lookup returned an unsupported path; "
            "install the Devin CLI at an absolute path (an .exe on Windows) and try again",
        )
        launch.assert_not_called()

    def test_unstartable_cli_is_reported_apart_from_other_failures(self):
        message = (
            "Could not start the Devin CLI; "
            "check that it is installed and executable and try again"
        )
        with (
            patch.object(sys, "argv", [devin.__file__]),
            patch("subprocess.run", side_effect=FileNotFoundError(PRIVATE)),
            self.assertRaises(SystemExit) as stopped,
        ):
            runpy.run_path(devin.__file__, run_name="__main__")
        self.assertEqual(stopped.exception.code, message)
        self.assertNotIn(PRIVATE, str(stopped.exception.code))

    def test_execution_denied_explains_how_to_recover(self):
        with (
            patch.object(sys, "argv", [devin.__file__]),
            patch("subprocess.run", side_effect=PermissionError(PRIVATE)),
            self.assertRaises(SystemExit) as stopped,
        ):
            runpy.run_path(devin.__file__, run_name="__main__")
        self.assertEqual(
            stopped.exception.code,
            "Permission denied when starting the Devin CLI; "
            "check its file permissions, allow execution and try again",
        )
        self.assertNotIn(PRIVATE, str(stopped.exception.code))

    def test_os_failure_details_do_not_follow_inventory_errors_into_logs(self):
        with (
            patch.object(
                devin.tempfile,
                "TemporaryFile",
                side_effect=OSError(PRIVATE),
            ),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        rendered = "".join(
            traceback.format_exception(
                type(stopped.exception),
                stopped.exception,
                stopped.exception.__traceback__,
            )
        )
        self.assertNotIn(PRIVATE, rendered)
        self.assertEqual(
            str(stopped.exception),
            "Could not create temporary storage for Devin output; "
            "check the temporary directory and free disk space and try again",
        )

    def test_output_cleanup_failure_hides_private_details(self):
        class BrokenOutput(BytesIO):
            def __exit__(self, *exc):
                super().__exit__(*exc)
                raise OSError(PRIVATE)

        with patch.object(devin.tempfile, "TemporaryFile", return_value=BrokenOutput()):
            try:
                devin.inventory()
            except devin.FailedCommand as error:
                self.assertEqual(
                    str(error),
                    "Could not create temporary storage for Devin output; "
                    "check the temporary directory and free disk space and try again",
                )
                self.assertNotIn(PRIVATE, traceback.format_exc())
            else:
                self.fail("output cleanup failure was not reported")
        self.assertEqual(self.args, [["--help"]])

    def test_output_cleanup_value_error_hides_private_details(self):
        class BrokenOutput(BytesIO):
            def __exit__(self, *exc):
                super().__exit__(*exc)
                raise ValueError(PRIVATE)

        with patch.object(devin.tempfile, "TemporaryFile", return_value=BrokenOutput()):
            try:
                devin.inventory()
            except devin.FailedCommand as error:
                self.assertEqual(
                    str(error),
                    "Could not create temporary storage for Devin output; "
                    "check the temporary directory and free disk space and try again",
                )
                self.assertNotIn(PRIVATE, traceback.format_exc())
            else:
                self.fail("output cleanup failure was not reported")
        self.assertEqual(self.args, [["--help"]])

    def test_directory_cleanup_failure_hides_private_details(self):
        directory = str(self.scratch)

        class BrokenDirectory:
            def __enter__(self):
                return directory

            def __exit__(self, *exc):
                raise OSError(PRIVATE)

        with patch.object(devin.tempfile, "TemporaryDirectory", return_value=BrokenDirectory()):
            try:
                devin.inventory()
            except devin.FailedCommand as error:
                self.assertEqual(
                    str(error),
                    "Could not create temporary storage for Devin output; "
                    "check the temporary directory and free disk space and try again",
                )
                self.assertNotIn(PRIVATE, traceback.format_exc())
            else:
                self.fail("cleanup failure was not reported")
        self.assertEqual(len(self.args), 3)

    def test_cleanup_failure_does_not_replace_the_error_that_ended_inventory(self):
        directory = str(self.scratch)

        class BrokenDirectory:
            def __enter__(self):
                return directory

            def __exit__(self, *exc):
                raise OSError(PRIVATE)

        with (
            patch.object(devin.tempfile, "TemporaryDirectory", return_value=BrokenDirectory()),
            patch("subprocess.run", side_effect=subprocess.TimeoutExpired("devin", 1)),
            self.assertRaises(TimeoutError) as stopped,
        ):
            devin.inventory()
        self.assertEqual(str(stopped.exception), devin.TIMEOUT_MESSAGE)

    def test_missing_temporary_directory_is_reported_apart_from_other_failures(self):
        message = (
            "Could not create temporary storage for Devin output; "
            "check the temporary directory and free disk space and try again"
        )
        with (
            patch.object(
                devin.tempfile,
                "TemporaryDirectory",
                side_effect=FileNotFoundError(PRIVATE),
            ),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertEqual(str(stopped.exception), message)
        self.assertNotIn(PRIVATE, str(stopped.exception))
        self.assertEqual(self.args, [])

    def test_uncreatable_temporary_file_is_reported_apart_from_other_failures(self):
        message = (
            "Could not create temporary storage for Devin output; "
            "check the temporary directory and free disk space and try again"
        )
        with (
            patch.object(
                devin.tempfile,
                "TemporaryFile",
                side_effect=OSError(PRIVATE),
            ),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertEqual(str(stopped.exception), message)
        self.assertNotIn(PRIVATE, str(stopped.exception))
        self.assertEqual(self.args, [])

    def test_unreadable_temporary_file_is_reported_apart_from_other_failures(self):
        message = (
            "Could not read temporary storage for Devin output; "
            "check the temporary directory and free disk space and try again"
        )

        class BrokenFile:
            def __enter__(self):
                return self

            def __exit__(self, *exc):
                return False

            def write(self, data):
                return len(data)

            def seek(self, offset, whence=0):
                return 1

            def read(self, size=-1):
                raise OSError(PRIVATE)

        with (
            patch.object(devin.tempfile, "TemporaryFile", return_value=BrokenFile()),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertEqual(str(stopped.exception), message)
        self.assertNotIn(PRIVATE, str(stopped.exception))

    def test_already_closed_temporary_output_explains_how_to_recover(self):
        output = BytesIO()
        output.close()
        with (
            patch.object(devin.tempfile, "TemporaryFile", return_value=output),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertEqual(
            str(stopped.exception),
            "Could not create temporary storage for Devin output; "
            "check the temporary directory and free disk space and try again",
        )
        self.assertEqual(self.args, [])

    def test_closed_temporary_output_is_reported_as_a_storage_failure(self):
        class ClosedOutput(BytesIO):
            def seek(self, offset, whence=0):
                self.close()
                return super().seek(offset, whence)

        with (
            patch.object(devin.tempfile, "TemporaryFile", return_value=ClosedOutput()),
            self.assertRaises(devin.FailedCommand) as stopped,
        ):
            devin.inventory()
        self.assertEqual(
            str(stopped.exception),
            "Could not read temporary storage for Devin output; "
            "check the temporary directory and free disk space and try again",
        )
        self.assertEqual(self.args, [["--help"]])

    def test_missing_or_relative_home_is_reported_apart_from_other_failures(self):
        var = "USERPROFILE" if os.name == "nt" else "HOME"
        message = f"{var} must be set to an absolute path; set {var} and try again"
        for bad in ({}, {"HOME": ""}, {"HOME": "relative"}):
            env = {k: v for k, v in self.ambient.items() if k not in ("HOME", "USERPROFILE")}
            env.update(bad)
            with (
                patch.object(sys, "argv", [devin.__file__]),
                patch.dict(os.environ, env, clear=True),
                self.assertRaises(SystemExit) as stopped,
            ):
                runpy.run_path(devin.__file__, run_name="__main__")
            self.assertEqual(stopped.exception.code, message)
        self.assertEqual(self.args, [])

    def test_inventory_rejects_nul_in_home_before_starting_cli(self):
        getenv = os.getenv
        bad = str(self.home) + "\x00" + PRIVATE
        var = "USERPROFILE" if os.name == "nt" else "HOME"

        def environment(name, default=None):
            return bad if name in ("HOME", "USERPROFILE") else getenv(name, default)

        with (
            patch.object(devin.os, "getenv", side_effect=environment),
            self.assertRaises(devin.MissingEnvironment) as stopped,
        ):
            devin.inventory()
        self.assertEqual(
            str(stopped.exception),
            f"{var} contains a NUL character; set {var} to a valid absolute path and try again",
        )
        self.assertEqual(self.args, [])

    def test_inventory_ignores_userprofile_on_posix(self):
        message = "HOME must be set to an absolute path; set HOME and try again"
        for bad in ({}, {"HOME": ""}, {"HOME": "relative"}):
            env = {k: v for k, v in self.ambient.items() if k != "HOME"}
            env.update(bad, USERPROFILE=str(self.home))
            with (
                patch.object(devin.os, "name", "posix"),
                patch.dict(os.environ, env, clear=True),
                self.assertRaises(devin.MissingEnvironment) as stopped,
            ):
                devin.inventory()
            self.assertEqual(str(stopped.exception), message)
        self.assertEqual(self.args, [])

    def test_inventory_uses_absolute_userprofile_when_home_is_relative(self):
        seen = []
        original = self.command

        def capture(argv, **options):
            seen.append(options["env"])
            return original(argv, **options)

        env = {**self.ambient, "HOME": "relative", "USERPROFILE": str(self.home)}
        with (
            patch.object(devin.os, "name", "nt"),
            patch.object(devin, "Path", type(self.home)),
            patch.dict(os.environ, env, clear=True),
            patch("subprocess.run", side_effect=capture),
        ):
            report, _ = devin.inventory()
        self.assertEqual(report["plan"], "max")
        self.assertEqual(len(seen), 3)
        for child_env in seen:
            self.assertEqual(child_env["HOME"], str(self.home))
            self.assertEqual(child_env["USERPROFILE"], str(self.home))

    def test_inventory_prefers_userprofile_over_a_different_windows_home(self):
        seen = []
        original = self.command

        def capture(argv, **options):
            seen.append(options["env"])
            return original(argv, **options)

        env = {**self.ambient, "HOME": str(self.scratch), "USERPROFILE": str(self.home)}
        with (
            patch.object(devin.os, "name", "nt"),
            patch.object(devin, "Path", type(self.home)),
            patch.dict(os.environ, env, clear=True),
            patch("subprocess.run", side_effect=capture),
        ):
            report, _ = devin.inventory()
        self.assertEqual(report["plan"], "max")
        self.assertEqual(len(seen), 3)
        for child_env in seen:
            self.assertEqual(child_env["HOME"], str(self.home))
            self.assertEqual(child_env["USERPROFILE"], str(self.home))

    def test_interrupted_inventory_says_so_without_a_traceback(self):
        with (
            patch.object(sys, "argv", [devin.__file__]),
            patch("subprocess.run", side_effect=KeyboardInterrupt),
        ):
            try:
                runpy.run_path(devin.__file__, run_name="__main__")
            except SystemExit as stopped:
                self.assertEqual(
                    stopped.code,
                    "Devin inventory was interrupted; run python3 -I -S devin_inventory.py again",
                )
            except KeyboardInterrupt:
                self.fail("the interrupt escaped as a traceback")
            else:
                self.fail("the interrupted inventory did not stop")

    def test_unexpected_arguments_are_reported_apart_from_other_failures(self):
        message = "Devin inventory takes no arguments; run python3 -I -S devin_inventory.py"
        with (
            patch.object(sys, "argv", [devin.__file__, "--help"]),
            self.assertRaises(SystemExit) as stopped,
        ):
            runpy.run_path(devin.__file__, run_name="__main__")
        self.assertEqual(stopped.exception.code, message)
        self.assertEqual(self.args, [])

    def test_inventory_checks_repeated_path_entry_once(self):
        entry = str(self.scratch)
        path = os.pathsep.join([str(self.home)] + [entry] * 100)
        with (
            patch.dict(os.environ, {"PATH": path}),
            patch.object(devin, "Path", wraps=type(self.home)) as path_check,
        ):
            report, _ = devin.inventory()
        self.assertEqual(report["plan"], "max")
        self.assertEqual(sum(call.args == (entry,) for call in path_check.call_args_list), 1)

    def test_inventory_drops_path_entries_containing_nul(self):
        getenv = os.getenv
        dirty = os.pathsep.join((str(self.home), str(self.scratch) + "\x00"))
        original = self.command

        def environment(name, default=None):
            return dirty if name == "PATH" else getenv(name, default)

        def capture(argv, **options):
            self.assertNotIn("\x00", options["env"]["PATH"])
            self.assertIn(str(self.home), options["env"]["PATH"].split(os.pathsep))
            return original(argv, **options)

        with (
            patch.object(devin.os, "getenv", side_effect=environment),
            patch("subprocess.run", side_effect=capture),
        ):
            report, _ = devin.inventory()
        self.assertEqual(report["plan"], "max")
        self.assertEqual(len(self.args), 3)

    def test_inventory_drops_relative_path_entries(self):
        seen = []
        original = self.command

        def capture(argv, **options):
            seen.append(options["env"]["PATH"].split(os.pathsep))
            return original(argv, **options)

        dirty = os.pathsep.join(("", ".", "relative/bin", str(self.home)))
        with (
            patch.dict(os.environ, {"PATH": dirty}),
            patch("subprocess.run", side_effect=capture),
        ):
            devin.inventory()
        self.assertEqual(len(seen), 3)
        for entries in seen:
            self.assertTrue(entries)
            self.assertTrue(all(entry and Path(entry).is_absolute() for entry in entries))
            self.assertIn(str(self.home), entries)
            self.assertEqual(entries[0], str(self.home))

    def test_inventory_omits_home_bin_from_path_when_home_contains_pathsep(self):
        seen = []
        original = self.command

        def capture(argv, **options):
            seen.append(options["env"]["PATH"].split(os.pathsep))
            return original(argv, **options)

        dirty_home = f"{self.home}{os.pathsep}relative"
        with (
            patch.object(devin.os, "name", "posix"),
            patch.dict(os.environ, {"HOME": dirty_home}),
            patch("subprocess.run", side_effect=capture),
        ):
            devin.inventory()
        self.assertEqual(len(seen), 3)
        for entries in seen:
            self.assertEqual(entries, [str(self.home), "/opt/homebrew/bin", "/usr/local/bin"])

    def test_inventory_without_an_absolute_path_entry_reports_a_missing_cli(self):
        # Windows adds no fallback entry, and which() would search the current directory.
        message = "Devin CLI not found; install it or add its absolute directory to PATH and try again"
        for dirty in ("", ".", os.pathsep.join(("", ".", "relative/bin"))):
            with (
                patch.object(devin.os, "name", "nt"),
                patch.object(devin, "Path", type(self.home)),
                patch.dict(os.environ, {"PATH": dirty}),
                patch("shutil.which", return_value=os.path.join(os.curdir, "devin.exe")),
                self.assertRaises(devin.MissingCLI) as stopped,
            ):
                devin.inventory()
            self.assertEqual(str(stopped.exception), message)
        self.assertEqual(self.args, [])

    def test_relative_path_error_explains_the_required_absolute_directory(self):
        with (
            patch.object(devin.os, "name", "nt"),
            patch.object(devin, "Path", type(self.home)),
            patch.dict(os.environ, {"PATH": "relative/bin"}),
            self.assertRaises(devin.MissingCLI) as stopped,
        ):
            devin.inventory()
        self.assertEqual(
            str(stopped.exception),
            "Devin CLI not found; install it or add its absolute directory to PATH and try again",
        )
        self.assertEqual(self.args, [])

    def test_inventory_windows_parses_each_path_entry_once_for_cli_lookup(self):
        entries = [str(self.scratch / name) for name in ("one", "two", "three")]
        with (
            patch.object(devin.os, "name", "nt"),
            patch.object(devin, "Path", wraps=type(self.home)) as paths,
            patch.dict(os.environ, {"PATH": os.pathsep.join(entries)}),
            patch("shutil.which", return_value=None),
            self.assertRaises(devin.MissingCLI),
        ):
            devin.inventory()
        for entry in entries:
            self.assertEqual(sum(call.args == (entry,) for call in paths.call_args_list), 1)

    def test_inventory_windows_checks_each_missing_directory_once(self):
        with (
            patch.object(devin.os, "name", "nt"),
            patch.object(devin, "Path", type(self.home)),
            patch.dict(os.environ, {"PATH": os.pathsep.join([str(self.home)] * 100)}),
            patch("shutil.which", return_value=None) as which,
            self.assertRaises(devin.MissingCLI),
        ):
            devin.inventory()
        which.assert_called_once_with(str(self.binary), path=str(self.home))
        self.assertEqual(self.args, [])

    def test_inventory_windows_lookup_uses_an_absolute_candidate(self):
        def lookup(command, path):
            self.assertEqual(command, str(self.binary))
            return str(self.binary)

        with (
            patch.object(devin.os, "name", "nt"),
            patch.object(devin, "Path", type(self.home)),
            patch("shutil.which", side_effect=lookup) as which,
        ):
            report, _ = devin.inventory()
        self.assertEqual(report["plan"], "max")
        which.assert_called_once_with(str(self.binary), path=str(self.home))

    def test_inventory_rejects_missing_or_relative_systemroot_on_windows(self):
        for bad in ({}, {"SYSTEMROOT": ""}, {"SYSTEMROOT": "relative"}):
            env = {k: v for k, v in self.ambient.items() if k != "SYSTEMROOT"}
            env.update(bad)
            with (
                patch.object(devin.os, "name", "nt"),
                patch.object(devin, "Path", type(self.home)),
                patch.dict(os.environ, env, clear=True),
                self.assertRaises(ValueError),
            ):
                devin.inventory()
        self.assertEqual(self.args, [])

    def test_inventory_accepts_utf8_byte_order_mark(self):
        real = self.command

        def cli(argv, **options):
            options["stdout"].write(b"\xef\xbb\xbf")
            return real(argv, **options)

        with patch("subprocess.run", side_effect=cli):
            report, modern = devin.inventory()
        self.assertTrue(modern)
        self.assertEqual(report["plan"], "max")
        self.assertEqual(report["families"], devin.project(CATALOG, "max")["families"])

    def test_inventory_tolerates_non_utf8_in_status_but_not_catalog(self):
        real = self.command

        def bad_status(argv, **options):
            if argv[1:3] == ["auth", "status"]:
                options["stdout"].write(b"Signed in as \xff\nPlan: Max\n")
                return subprocess.CompletedProcess(argv, 0)
            return real(argv, **options)

        with patch("subprocess.run", side_effect=bad_status):
            report, _ = devin.inventory()
        self.assertEqual(report["plan"], "max")

        def bad_catalog(argv, **options):
            if argv[1:3] == ["models", "list"]:
                options["stdout"].write(b"\xff")
                return subprocess.CompletedProcess(argv, 0)
            return real(argv, **options)

        with (
            patch("subprocess.run", side_effect=bad_catalog),
            self.assertRaises(devin.UnusableCatalog),
        ):
            devin.inventory()

    def test_closed_report_stream_explains_how_to_recover(self):
        output = tempfile.TemporaryFile(mode="w+")
        output.close()
        with (
            patch.object(sys, "argv", [devin.__file__]),
            patch.object(sys, "stdout", output),
            self.assertRaises(SystemExit) as stopped,
        ):
            runpy.run_path(devin.__file__, run_name="__main__")
        self.assertEqual(
            stopped.exception.code,
            "Devin inventory could not write its report; "
            "check the output destination and try again",
        )

    def test_interrupted_report_write_is_reported_apart_from_other_failures(self):
        class Output:
            def write(self, data):
                return len(data)

            def flush(self):
                raise BrokenPipeError(PRIVATE)

        with (
            patch.object(sys, "argv", [devin.__file__]),
            patch.object(sys, "stdout", Output()),
            self.assertRaises(SystemExit) as stopped,
        ):
            runpy.run_path(devin.__file__, run_name="__main__")
        self.assertEqual(
            stopped.exception.code,
            "Devin inventory could not write its report; "
            "check the output destination and try again",
        )
        self.assertNotIn(PRIVATE, str(stopped.exception.code))

    def test_full_disk_or_device_error_during_report_write_names_the_output(self):
        for code in (errno.ENOSPC, errno.EIO):

            class Output:
                def write(self, data):
                    return len(data)

                def flush(self):
                    raise OSError(code, PRIVATE)

            with (
                self.subTest(code=code),
                patch.object(sys, "argv", [devin.__file__]),
                patch.object(sys, "stdout", Output()),
                self.assertRaises(SystemExit) as stopped,
            ):
                runpy.run_path(devin.__file__, run_name="__main__")
            self.assertEqual(
                stopped.exception.code,
                "Devin inventory could not write its report; "
                "check the output destination and try again",
            )

    def test_unexpected_inventory_failure_says_how_to_retry(self):
        with (
            patch.object(sys, "argv", [devin.__file__]),
            patch("subprocess.run", side_effect=RuntimeError(PRIVATE)),
            self.assertRaises(SystemExit) as stopped,
        ):
            runpy.run_path(devin.__file__, run_name="__main__")
        self.assertEqual(
            stopped.exception.code,
            "Devin inventory failed unexpectedly; "
            "run python3 -I -S devin_inventory.py again",
        )
        self.assertNotIn(PRIVATE, str(stopped.exception.code))


if __name__ == "__main__":
    unittest.main()
