"""Offline sign-in fixtures. No real provider, profile or credential access."""

import concurrent.futures
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import Mock, patch

import access
import together


VERSIONS = {
    "codex": "codex-cli 0.179.0",
    "claude": "2.1.354 (Claude Code)",
    "devin": "devin 3000.17.27 (42de450d5a72)",
    "agy": "1.6.1",
    "grok": "grok 1.0.116 (d45bc0d81417) [stable]",
}
STATUS = {"codex": ("login", "status"), "claude": ("auth", "status"), "devin": ("auth", "status"),
          "agy": ("login", "--status"), "grok": ("models",)}
IN = {"state": "signed_in", "evidence": "status"}
OUT = {"state": "signed_out", "evidence": "status"}
UNKNOWN = {"state": "unknown", "evidence": "unavailable"}
UNSUPPORTED = {"state": "unknown", "evidence": "unsupported"}
MISSING = {"state": "missing", "evidence": "missing"}


def told(tool, state):
    """The report of a tool that answered. It names the version, without the rest of that line."""
    return {**state, "version": re.search(r"[0-9.]+", VERSIONS[tool]).group()}


class Readiness(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        killpg = patch.object(access.os, "killpg", create=True)
        self.killpg = killpg.start()
        self.addCleanup(killpg.stop)
        for item in (patch.object(access, "SEARCH", (self.root,)),
                     patch.dict(os.environ, HOME=str(self.root), USERPROFILE=str(self.root))):
            item.start()
            self.addCleanup(item.stop)

    def stub(self, tool):
        exe = self.root / (tool + ".exe" if access.WINDOWS else tool)
        exe.touch()
        exe.chmod(0o700)
        return exe

    def test_exact_status_signals_and_private_fields(self):
        for tool, code, text, expected in [
            ("codex", 0, "Logged in using ChatGPT", IN),
            ("codex", 0, "WARNING: proceeding, could not create PATH PRIVATE\nLogged in using an API key - PRIVATE", IN),
            ("codex", 0, "WARNING: could not create PATH PRIVATE\nLogged in using an API key - PRIVATE", IN),
            ("codex", 0, "WARNING: proceeding, could not create PATH\nLogged in using an API key - PRIVATE", IN),
            ("codex", 1, "Not logged in", OUT),
            ("agy", 0, "Signed in as PRIVATE (PRIVATE ACCOUNT)", IN),
            ("agy", 1, "Error: not signed in; run 'agy login' to sign in", OUT),
            ("claude", 0, '{"loggedIn":true,"email":"PRIVATE_MAIL","orgName":"PRIVATE"}', IN),
            ("claude", 1, '{"loggedIn":false,"authMethod":"none","configDirectory":"PRIVATE"}', OUT),
            ("devin", 0, "Logged in as PRIVATE_ACCOUNT\n  Organization: PRIVATE", IN),
            ("devin", 0, "Logged in (via Devin).\n  Credentials file: PRIVATE", IN),
            ("devin", 0, "Logged in (via Devin).\n  Failed to fetch from server: Connection failed", IN),
            ("devin", 0, "Warning: could not open log file PRIVATE: Operation not permitted (os error 1)."
             "\nLogged in (via Devin).", IN),
            ("devin", 0, "Warning: could not open log file PRIVATE: Operation not permitted (os error 1)"
             "\nLogged in (via Devin).", IN),
            ("devin", 0, "Not logged in.\n  Credentials path: PRIVATE\nRun an interactive login.", OUT),
            ("devin", 1, "Not logged in", OUT),
            ("grok", 0, "You are logged in with PRIVATE.\n\nDefault model: PRIVATE", IN),
            ("grok", 0, "2026-12-23T02:41:31Z ERROR name=PRIVATE\nYou are using XAI_API_KEY.\n", IN),
            ("grok", 0, "You are not authenticated.\n\nDefault model: PRIVATE", OUT),
        ]:
            self.assertEqual(access.classify(tool, code, text), expected)

    def test_a_sign_in_in_a_keychain_that_is_locked_over_ssh_counts_as_none(self):
        text = ("W1222 21:43:25.198329       1 storage.go:905] Failed to load stored token from keyring, falling back to file: "
                "exit status 36\nError: not signed in; run 'agy login' to sign in")
        with patch.object(access, "SSH", True):
            self.assertEqual(access.classify("agy", 1, text), OUT)
            malformed = ("W1 x malformed\r"
                         "W2 x Failed to load stored token from keyring, falling back to file: exit status 36"
                         "\rSigned in as PRIVATE")
            with self.assertRaises(access.Unavailable):
                access.classify("agy", 0, malformed)
            for other in (text.replace("status 36", "status 1"), "PRIVATE\n" + text):
                with self.assertRaises(access.Unavailable):
                    access.classify("agy", 1, other)
        # Here it can be locked for a moment only.
        with patch.object(access, "SSH", False), self.assertRaises(access.Unavailable):
            access.classify("agy", 1, text)

    def test_agy_status_checks_keychain_warnings_in_one_pass(self):
        note = "W1 x Failed to load stored token from keyring, falling back to file: exit status 36"
        text = "\n".join([note] * 40 + ["Signed in as PRIVATE"])
        fullmatches = []
        real = access.re.fullmatch

        def fullmatch(pattern, string, flags=0):
            fullmatches.append(pattern)
            return real(pattern, string, flags=flags)

        with patch.object(access, "SSH", True), \
                patch.object(access.re, "fullmatch", side_effect=fullmatch):
            self.assertEqual(access.classify("agy", 0, text), IN)
        self.assertEqual(len(fullmatches), 1)

    def test_agy_status_accepts_crlf_and_trailing_newlines(self):
        note = "W1 x Failed to load stored token from keyring, falling back to file: exit status 36"
        for code, text, expected in [
            (0, "Signed in as PRIVATE\n", IN),
            (0, f"{note}\r\nSigned in as PRIVATE\r\n", IN),
            (1, f"{note}\r\nError: not signed in; run 'agy login' to sign in\r\n", OUT),
        ]:
            with patch.object(access, "SSH", True):
                self.assertEqual(access.classify("agy", code, text), expected)

    def test_duplicate_status_fields_stop_after_two_pairs(self):
        consumed = []

        class Pairs(list):
            def __iter__(self):
                for pair in super().__iter__():
                    consumed.append(pair)
                    yield pair

        pairs = Pairs([("loggedIn", True)] * 40)
        with self.assertRaises(access.Unavailable):
            access.unique(pairs)
        self.assertEqual(len(consumed), 2)
        self.assertEqual(access.unique([("loggedIn", True), ("authMethod", "oauth")]),
                         {"loggedIn": True, "authMethod": "oauth"})

    def test_a_sign_in_tells_from_when_on_it_can_end(self):
        said = '{"loggedIn":true,"loginExpiresAt":%s}'
        # The maker asks for a new one three days before the last moment.
        for stamp in ('"2027-01-07T13:58:05.095Z"', '"2027-01-07T13:58:05Z"',
                      '"2027-01-07T13:58:05.0951234Z"'):
            self.assertEqual(access.classify("claude", 0, said % stamp), {**IN, "ends_at": 1799071085})
        for unknown in ("null", '"soon"', "7", '"2027-01-07"'):
            self.assertEqual(access.classify("claude", 0, said % unknown), IN)

    def test_unrepresentable_expiry_keeps_the_sign_in(self):
        said = '{"loggedIn":true,"loginExpiresAt":"9999-01-01T00:00:00Z"}'
        for error in (OverflowError, OSError):
            date = Mock()
            date.timestamp.side_effect = error
            with patch.object(access, "datetime") as datetime:
                datetime.strptime.return_value = date
                self.assertEqual(access.classify("claude", 0, said), IN)

    def test_ambiguous_malformed_or_unsuccessful_status_never_claims_a_sign_in(self):
        for tool, code, text in [
            ("codex", 0, "Not logged in"), ("codex", 1, "Logged in using ChatGPT"),
            ("codex", 0, "Logged in using   "),
            ("agy", 0, "Error: not signed in; run 'agy login' to sign in"),
            ("agy", 1, "Signed in as PRIVATE"),
            ("agy", 1, "Error: could not verify credentials: network unavailable"),
            ("agy", 0, "Signed in as PRIVATE\nError: not signed in"),
            ("agy", 0, "Signed in as "),
            ("agy", 0, "Signed in as   "),
            ("codex", 1, "Not logged in\nLogged in using ChatGPT"),
            ("codex", 1, "WARNING: keychain locked\nNot logged in"),
            ("codex", 0, "Logged in using ChatGPT\nNot logged in"),
            ("claude", 0, '{"loggedIn":1}'), ("claude", 1, '{"loggedIn":true}'),
            ("claude", 0, '{"loggedIn":true,"loggedIn":false}'),
            ("claude", 0, '{"loggedIn":true,"authMethod":"none"}'),
            ("claude", 0, '{"loggedIn":true,"extra":NaN}'), ("claude", 1, "PRIVATE"),
            ("devin", 0, "Not logged in.\nLogged in as PRIVATE"),
            ("devin", 0, "Logged in as PRIVATE\nNot logged in."),
            ("devin", 0, "Not logged in.\nNetwork unavailable"),
            ("devin", 0, "Not logged in.\nFailed to read keychain"),
            ("devin", 0, "Not logged in.\nFailed to fetch from server: Connection failed"),
            ("devin", 0, "Logged in (via Devin).\nToken expired"),
            ("devin", 0, "Logged in (via Devin).\nFailed to fetch from server: Invalid token"),
            ("devin", 0, "Warning: could not open log file PRIVATE: Operation not permitted (os error 1)."
             " Token expired\nLogged in (via Devin)."),
            ("devin", 0, "Logged in as   "), ("devin", 0, "Authenticated as   "),
            ("devin", 0, "Logged in as ."), ("devin", 0, "Authenticated as   ."),
            ("devin", 0, "Authentication failed"), ("devin", 1, "Logged in"),
            ("devin", 2, "Not logged in."), ("devin", 0, ""),
            ("grok", 0, "You are logged in with   ."),
            ("grok", 1, "You are logged in with PRIVATE."), ("grok", 0, "Default model: PRIVATE"),
            ("grok", 0, "You are not authenticated.\nYou are logged in with PRIVATE."),
            ("grok", 0, "2026-12-23T02:41:31Z ERROR name=PRIVATE\nYou are not authenticated."),
        ]:
            with self.assertRaises((access.Unavailable, ValueError)):
                access.classify(tool, code, text)

    def test_inspect_rejects_an_executable_replaced_during_a_probe(self):
        self.stub("codex")
        steps = iter([VERSIONS["codex"],
                      "Usage: codex\nCommands:\n  login  Sign in",
                      "Usage: codex login\nCommands:\n  status  Show status",
                      "Logged in using ChatGPT"])

        def fake(exe, tool, args, folder, deadline):
            text = next(steps)
            if args == ("login", "status"):
                replacement = self.root / "replacement-codex"
                replacement.touch()
                os.replace(replacement, exe)
            return 0, text

        with patch.object(access, "run", side_effect=fake):
            with self.assertRaises(access.Unavailable):
                access.inspect("codex", 100)

    def test_inspect_rejects_an_executable_modified_in_place_during_a_probe(self):
        self.stub("codex")
        steps = iter([VERSIONS["codex"],
                      "Usage: codex\nCommands:\n  login  Sign in",
                      "Usage: codex login\nCommands:\n  status  Show status",
                      "Logged in using ChatGPT"])

        def fake(exe, tool, args, folder, deadline):
            text = next(steps)
            if args == ("login", "status"):
                exe.write_text("modified")
            return 0, text

        with patch.object(access, "run", side_effect=fake):
            with self.assertRaises(access.Unavailable):
                access.inspect("codex", 100)

    def test_probe_checks_both_help_levels_before_the_only_permitted_status_command(self):
        for tool, last in STATUS.items():
            group, exe = last[0], self.stub(tool)
            heading = "Setup" if tool == "devin" else "Commands"
            help_text = f"Usage: {tool} [OPTIONS]\n{heading}:\n  {group}  Sign in"
            sub_help = f"Usage: {tool} {group} [OPTIONS]\nCommands:\n  status [options]  Show status"
            if tool == "agy":
                help_text = "Usage of agy:\nAvailable subcommands:\n  login           Sign in to your account"
                sub_help = "Usage: agy login [flags]\nFlags:\n  --status      Check current authentication status"
            status = {"codex": "Logged in using ChatGPT", "claude": '{"loggedIn":true}',
                      "devin": "Logged in as PRIVATE", "agy": "Signed in as PRIVATE",
                      "grok": "You are logged in with PRIVATE."}[tool]
            results = [(0, value) for value in (VERSIONS[tool], help_text, sub_help, status)]
            calls = [("--version",), ("--help",), (group, "--help"), last]
            if tool == "grok":
                results.pop(2)
                calls.pop(2)
            for stop in range(len(results)):
                responses = results.copy()
                if stop < len(results) - 1:
                    responses[stop] = (0, "Usage: unknown\nExamples:\n  status  Private")
                with patch.object(access, "run", side_effect=responses) as run:
                    if stop == 0:
                        with self.assertRaises(access.Unavailable):
                            access.inspect(tool, 100)
                    else:
                        self.assertEqual(access.inspect(tool, 100), told(tool, IN) if stop == len(results) - 1 else UNSUPPORTED)
                    self.assertEqual([call.args[2] for call in run.call_args_list],
                                     calls[:stop+1])
                    self.assertTrue(all(call.args[0] == exe for call in run.call_args_list))

    def test_inspect_scans_a_version_line_once(self):
        self.stub("codex")
        steps = [(0, VERSIONS["codex"]),
                 (0, "Usage: codex\nCommands:\n  login  Sign in"),
                 (0, "Usage: codex login\nCommands:\n  status  Show status"),
                 (0, "Logged in using ChatGPT")]
        scans = []
        real_fullmatch = access.re.fullmatch
        real_search = access.re.search

        def fullmatch(pattern, string, flags=0):
            scans.append(string)
            return real_fullmatch(pattern, string, flags=flags)

        def search(pattern, string, flags=0):
            scans.append(string)
            return real_search(pattern, string, flags=flags)

        with patch.object(access, "run", side_effect=steps), \
                patch.object(access.re, "fullmatch", side_effect=fullmatch), \
                patch.object(access.re, "search", side_effect=search):
            inspected = access.inspect("codex", 100)
        self.assertEqual(inspected, told("codex", IN))
        self.assertEqual(scans.count(VERSIONS["codex"]), 1)

    def test_help_pages_as_devin_and_antigravity_write_them_today(self):
        page = ("A fast and minimal agent.\n\n  USAGE\n      devin [--flags] [path]... [command]\n\n  SESSIONS\n"
                "      list, ls        List sessions\n\n  SETUP\n      setup           Interactive setup wizard\n"
                "      auth            Authentication related commands\n\n  FLAGS\n      -h --help       Print help")
        below = ("Authentication related commands\n\n  USAGE\n      devin auth [--flags] <command>\n\n  COMMANDS\n"
                 "      login     Log in to Devin\n      status    Check authentication status")
        long = ("Usage of antigravity:\n  --add-dir  Add\n\nAvailable subcommands:\n  login           Sign in to your account",
                "Usage: antigravity login [flags]\n\nFlags:\n  --status      Check current authentication status",
                "Error: not signed in; run 'antigravity login' to sign in")
        for tool, code, pages in (("devin", 0, (page, below, "Not logged in.")), ("agy", 1, long)):
            self.stub(tool)
            steps = [(0, VERSIONS[tool]), (0, pages[0]), (0, pages[1]), (code, pages[2])]
            with patch.object(access, "run", side_effect=steps):
                self.assertEqual(access.inspect(tool, 100), told(tool, OUT))
        # Under another heading the same word is no command.
        for wrong in (page.replace("  SETUP\n", "  EXAMPLES\n"), page.replace("USAGE", "ABOUT")):
            with patch.object(access, "run", side_effect=[(0, VERSIONS["devin"]), (0, wrong)]):
                self.assertEqual(access.inspect("devin", 100), UNSUPPORTED)

    def test_a_devin_heading_of_several_words_ends_the_command_list(self):
        page = ("  USAGE\n      devin auth <command>\n\n  COMMANDS\n      login     Log in to Devin\n"
                "%s      status    Check authentication status")
        self.assertTrue(access.advertised(page % "", "devin auth", "status"))
        self.assertFalse(access.advertised(page % "\n  MORE EXAMPLES\n", "devin auth", "status"))

    def test_only_devin_help_is_scanned_for_capital_headings(self):
        text = "Usage: codex [OPTIONS]\nCommands:\n  login  Sign in"
        substitutions = []
        real = access.re.sub

        def substitute(pattern, repl, string, count=0, flags=0):
            substitutions.append(pattern)
            return real(pattern, repl, string, count=count, flags=flags)

        with patch.object(access, "WINDOWS", False), \
                patch.object(access.re, "sub", side_effect=substitute):
            self.assertTrue(access.advertised(text, "codex", "login"))
        self.assertEqual(len(substitutions), 0)

    def test_advertised_scans_a_help_section_in_one_pass(self):
        lines = ["Usage: codex [OPTIONS]", "Commands:",
                 *[f"  cmd{i}  Command {i}" for i in range(40)], "  login  Sign in"]
        matches = []
        real = access.re.match

        def match(pattern, string, flags=0):
            matches.append(pattern)
            return real(pattern, string, flags=flags)

        with patch.object(access.re, "match", side_effect=match):
            self.assertTrue(access.advertised("\n".join(lines), "codex", "login"))
        self.assertEqual(len(matches), 0)

    def test_indented_examples_do_not_advertise_a_command(self):
        text = "Usage: codex [OPTIONS]\nCommands:\n  other  Other command\n  Examples:\n  login  Example only"
        self.assertFalse(access.advertised(text, "codex", "login"))

    def test_a_command_row_ending_in_one_space_is_still_advertised(self):
        text = "Usage: codex [OPTIONS]\nCommands:\n  login \n"
        self.assertTrue(access.advertised(text, "codex", "login"))

    def test_command_description_ending_in_colon_does_not_end_section(self):
        text = "Usage: codex [OPTIONS]\nCommands:\n  other Details:\n  login  Sign in"
        self.assertTrue(access.advertised(text, "codex", "login"))

    def test_advertised_matches_command_names_literally(self):
        text = "Usage: codex [OPTIONS]\nCommands:\n  login  Sign in"
        self.assertFalse(access.advertised(text, "codex", "log.n"))
        self.assertFalse(access.advertised(text, "codex", ".*"))
        self.assertFalse(access.advertised(text.replace("  login", "  LOGIN"), "codex", "login"))
        self.assertFalse(access.advertised(
            "Usage: agy login [flags]\nFlags:\n  --STATUS  Check", "agy login", "--status"))

    def test_grok_status_scans_a_model_list_in_one_pass(self):
        lines = ["You are not authenticated.",
                 *[f"Model {i}: PRIVATE" for i in range(40)]]
        scans = []
        real = access.re.finditer

        def finditer(pattern, string, flags=0):
            scans.append(pattern)
            return real(pattern, string, flags=flags)

        with patch.object(access.re, "finditer", side_effect=finditer):
            self.assertEqual(access.classify("grok", 0, "\n".join(lines)), OUT)
        self.assertEqual(len(scans), 1)

    def test_grok_failed_status_skips_scanning_the_model_list(self):
        lines = ["You are logged in with PRIVATE.",
                 *[f"Model {i}: PRIVATE" for i in range(40)]]
        with patch.object(access.re, "finditer", wraps=access.re.finditer) as finditer:
            with self.assertRaises(access.Unavailable):
                access.classify("grok", 1, "\n".join(lines))
            finditer.assert_not_called()

    def test_grok_repeated_status_stops_after_two_claims(self):
        real = access.re.finditer
        for claim in ("You are not authenticated.", "You are using XAI_API_KEY.",
                      "You are logged in with PRIVATE."):
            matches = []

            def finditer(pattern, string, flags=0):
                for found in real(pattern, string, flags=flags):
                    matches.append(found)
                    yield found

            with patch.object(access.re, "finditer", side_effect=finditer):
                with self.assertRaises(access.Unavailable):
                    access.classify("grok", 0, "\n".join([claim] * 40))
            self.assertEqual(len(matches), 2)

    def test_grok_sign_out_stops_at_the_first_access_error(self):
        real = access.re.finditer
        matches = []

        def finditer(pattern, string, flags=0):
            for found in real(pattern, string, flags=flags):
                matches.append(found)
                yield found

        lines = ["You are not authenticated.", *["Token expired"] * 40]
        with patch.object(access.re, "finditer", side_effect=finditer):
            with self.assertRaises(access.Unavailable):
                access.classify("grok", 0, "\n".join(lines))
        self.assertEqual(len(matches), 2)

    def test_grok_sign_in_handles_a_run_of_logged_errors_as_one_match(self):
        real = access.re.finditer
        claim, errors = "You are using XAI_API_KEY.", ["ERROR name=PRIVATE: request failed"] * 40
        for lines in ([claim, *errors], [*errors, claim]):
            matches = []

            def finditer(pattern, string, flags=0):
                for found in real(pattern, string, flags=flags):
                    matches.append(found)
                    yield found

            with patch.object(access.re, "finditer", side_effect=finditer):
                self.assertEqual(access.classify("grok", 0, "\n".join(lines)), IN)
            self.assertEqual(len(matches), 2)
        # A run of errors hides no claim that follows it.
        for lines in ([claim, *errors, claim], [claim, *errors, "You are not authenticated"],
                      [*errors, "You are not authenticated."]):
            with self.assertRaises(access.Unavailable):
                access.classify("grok", 0, "\n".join(lines))

    def test_grok_sign_out_with_an_access_error_is_unknown(self):
        for error in ("Token expired", "Unauthorized", "Access denied", "Service unavailable",
                      "Request timed out", "Keychain locked", "Invalid token",
                      "Token unauthenticated", "Could not read keychain", "Unable to read keychain",
                      "Network offline"):
            with self.assertRaises(access.Unavailable):
                access.classify("grok", 0, f"{error}\nYou are not authenticated.")

    def test_claude_sign_out_with_an_error_is_unknown(self):
        with self.assertRaises(access.Unavailable):
            access.classify("claude", 1, '{"loggedIn":false,"error":"keychain locked"}')
        self.assertEqual(access.classify("claude", 1, '{"loggedIn":false,"error":null}'), OUT)

    def test_a_sign_out_that_cannot_read_the_keychain_is_unknown(self):
        for tool, code, text in [
            ("codex", 1, "WARNING: could not create PATH; cannot read keychain\nNot logged in"),
            ("devin", 0, "Not logged in.\nCannot read keychain"),
            ("grok", 0, "Cannot read keychain\nYou are not authenticated."),
        ]:
            with self.subTest(tool=tool), self.assertRaises(access.Unavailable):
                access.classify(tool, code, text)

    def test_grok_status_rejects_a_malformed_second_claim(self):
        for claim in ("You are logged in with   .", "You are not authenticated",
                      "You are using XAI_API_KEY. extra"):
            with self.subTest(claim=claim), self.assertRaises(access.Unavailable):
                access.classify("grok", 0, "You are using XAI_API_KEY.\n" + claim)

    def test_grok_status_reads_a_long_model_list(self):
        lines = ["You are logged in with PRIVATE.",
                 *[f"Model {i}: PRIVATE" for i in range(1200)]]
        text = "\n".join(lines)
        body = text.encode("utf8")
        self.assertGreater(len(body), 16 * 1024)
        self.assertLess(len(body), 96 * 1024)
        fake = Mock(returncode=0, stdout=io.BytesIO(body + b"\n"))
        fake.wait.return_value = 0
        fake.poll.return_value = None
        with patch.object(access.subprocess, "Popen", return_value=fake):
            code, output = access.run(self.root, "grok", ("models",), self.root,
                                      time.monotonic() + 2)
        self.assertEqual((code, output), (0, text))
        self.assertEqual(access.classify("grok", code, output), IN)

    def test_grok_status_accepts_crlf_line_endings(self):
        for text, expected in [
            ("You are logged in with PRIVATE.\r\n\r\nDefault model: PRIVATE\r\n", IN),
            ("You are not authenticated.\r\n\r\nDefault model: PRIVATE\r\n", OUT),
        ]:
            self.assertEqual(access.classify("grok", 0, text), expected)

    def test_devin_status_does_not_hide_extra_server_errors(self):
        text = ("Logged in (via Devin).\n"
                "  Failed to fetch from server: Connection failed due to timeout")
        with self.assertRaises(access.Unavailable):
            access.classify("devin", 0, text)

    def test_devin_status_rejects_a_token_the_server_calls_unauthenticated(self):
        text = "Logged in (via Devin).\n  Token unauthenticated"
        with self.assertRaises(access.Unavailable):
            access.classify("devin", 0, text)

    def test_devin_status_scans_extra_lines_together(self):
        lines = ["Logged in (via Devin).", "  Failed to fetch from server: Connection failed",
                 *[f"  Detail {i}: ok" for i in range(40)]]
        searches = []
        real = access.re.search

        def search(pattern, string, flags=0):
            searches.append(pattern)
            return real(pattern, string, flags=flags)

        with patch.object(access.re, "search", side_effect=search):
            self.assertEqual(access.classify("devin", 0, "\n".join(lines)), IN)
        self.assertEqual(len(searches), 1)

    def test_devin_status_strips_log_warnings_in_one_pass(self):
        lines = ["Warning: could not open log file PRIVATE: Operation not permitted (os error 1).",
                 "Logged in (via Devin).", *[f"  Detail {i}: ok" for i in range(40)]]
        fullmatches = []
        real = access.re.fullmatch

        def fullmatch(pattern, string, flags=0):
            fullmatches.append(pattern)
            return real(pattern, string, flags=flags)

        with patch.object(access.re, "fullmatch", side_effect=fullmatch):
            self.assertEqual(access.classify("devin", 0, "\n".join(lines)), IN)
        self.assertEqual(len(fullmatches), 0)

    def test_devin_status_strips_crlf_log_warnings(self):
        warning = "Warning: could not open log file PRIVATE: Operation not permitted (os error 1)."
        self.assertEqual(access.classify("devin", 0, f"{warning}\r\nLogged in (via Devin).\r\n"), IN)

    def test_codex_status_checks_warnings_in_one_pass(self):
        lines = [*[f"WARNING: {i} could not create PATH PRIVATE" for i in range(40)],
                 "Logged in using ChatGPT"]
        fullmatches = []
        real = access.re.fullmatch

        def fullmatch(pattern, string, flags=0):
            fullmatches.append(pattern)
            return real(pattern, string, flags=flags)

        with patch.object(access.re, "fullmatch", side_effect=fullmatch):
            self.assertEqual(access.classify("codex", 0, "\n".join(lines)), IN)
        self.assertEqual(len(fullmatches), 1)

    def test_codex_sign_out_with_a_path_warning_and_keychain_error_is_unknown(self):
        for detail in ("keychain locked", "Error reading the keychain", "keychain access timed out",
                       "unable to read keychain", "could not read keychain",
                       "could not create PATHETIC keychain",
                       "Token expired", "Token revoked", "Invalid token", "Unauthorized",
                       "Forbidden", "Token unauthenticated", "network offline"):
            text = f"WARNING: could not create PATH; {detail}\nNot logged in"
            with self.assertRaises(access.Unavailable):
                access.classify("codex", 1, text)

    def test_codex_status_accepts_crlf_and_trailing_newlines(self):
        warning = "WARNING: proceeding, could not create PATH PRIVATE"
        for code, text, expected in [
            (0, "Logged in using ChatGPT\n", IN),
            (0, f"{warning}\r\nLogged in using ChatGPT\r\n", IN),
            (1, f"{warning}\r\nNot logged in\r\n", OUT),
        ]:
            self.assertEqual(access.classify("codex", code, text), expected)

    def test_run_keeps_leading_blank_lines_invalid(self):
        fake = Mock(returncode=0, stdout=io.BytesIO(b"\nNot logged in\n"))
        fake.wait.return_value = 1
        with patch.object(access.subprocess, "Popen", return_value=fake):
            self.assertEqual(access.run(self.root, "codex", ("login", "status"), self.root, time.monotonic()+2),
                             (1, "\nNot logged in"))
        with self.assertRaises(access.Unavailable):
            access.classify("codex", 1, "\nNot logged in")

    def test_a_utf8_byte_order_mark_is_not_part_of_a_status(self):
        fake = Mock(returncode=1, stdout=io.BytesIO(b"\xef\xbb\xbfNot logged in\n"))
        fake.wait.return_value = 1
        with patch.object(access.subprocess, "Popen", return_value=fake):
            self.assertEqual(access.run(self.root, "codex", ("login", "status"), self.root, time.monotonic()+2),
                             (1, "Not logged in"))

    @unittest.skipIf(access.WINDOWS, "POSIX process group")
    def test_a_rejected_probe_signals_its_process_group_once(self):
        for code, body in ((1, b"PRIVATE"), (0, b"\xff")):
            self.killpg.reset_mock()
            fake = Mock(pid=4321, returncode=code, stdout=io.BytesIO(body))
            fake.poll.return_value = code
            fake.wait.return_value = code
            with patch.object(access, "MAC", False), \
                    patch.object(access.subprocess, "Popen", return_value=fake):
                with self.assertRaises((access.Unavailable, UnicodeDecodeError)):
                    access.run(self.root, "codex", ("--version",), self.root, time.monotonic()+2)
            self.killpg.assert_called_once_with(4321, access.signal.SIGKILL)

    def test_extra_blank_lines_after_a_status_are_not_hidden(self):
        fake = Mock(returncode=1, stdout=io.BytesIO(b"Not logged in\n\n"))
        fake.wait.return_value = 1
        with patch.object(access.subprocess, "Popen", return_value=fake):
            code, text = access.run(self.root, "codex", ("login", "status"), self.root,
                                    time.monotonic()+2)
        self.assertEqual((code, text), (1, "Not logged in\n\n"))
        with self.assertRaises(access.Unavailable):
            access.classify("codex", code, text)

    def test_each_probe_starts_in_an_empty_folder(self):
        self.stub("codex")
        steps = iter([VERSIONS["codex"], "Usage: codex\nCommands:\n  login  Sign in",
                      "Usage: codex login\nCommands:\n  status  Show status", "Logged in using ChatGPT"])
        seen = []

        def fake(exe, tool, args, folder, deadline):
            seen.append([path.name for path in folder.iterdir()])
            (folder / "settings.json").touch()
            return 0, next(steps)

        with patch.object(access, "run", side_effect=fake):
            self.assertEqual(access.inspect("codex", 100), told("codex", IN))
        self.assertEqual(seen, [[], [], [], []])

    def test_inspect_resolves_its_scratch_folder_once(self):
        self.stub("codex")
        steps = [(0, VERSIONS["codex"]),
                 (0, "Usage: codex\nCommands:\n  login  Sign in"),
                 (0, "Usage: codex login\nCommands:\n  status  Show status"),
                 (0, "Logged in using ChatGPT")]
        with patch.object(Path, "resolve", autospec=True, side_effect=Path.resolve) as resolve, \
                patch.object(access, "run", side_effect=steps) as run:
            self.assertEqual(access.inspect("codex", 100), told("codex", IN))
        self.assertEqual(resolve.call_count, 1)
        self.assertEqual(len({call.args[3] for call in run.call_args_list}), 4)

    def test_inspect_uses_an_absolute_folder_when_tmpdir_is_relative(self):
        self.stub("codex")
        steps = iter([VERSIONS["codex"], "Usage: codex\nCommands:\n  login  Sign in",
                      "Usage: codex login\nCommands:\n  status  Show status", "Logged in using ChatGPT"])
        seen = []

        def fake(exe, tool, args, folder, deadline):
            seen.append(folder)
            access.environment(folder, args == ("login", "status"))
            return 0, next(steps)

        with patch.object(access.tempfile, "mkdtemp", return_value="relative_probe_dir"), \
                patch.object(access, "run", side_effect=fake):
            self.assertEqual(access.inspect("codex", 100), told("codex", IN))
        self.assertEqual(len(seen), 4)
        self.assertTrue(all(folder.is_absolute() for folder in seen))

    def test_a_probe_folder_that_cannot_be_removed_keeps_the_answer(self):
        self.stub("grok")
        steps = [(0, VERSIONS["grok"]),
                 (0, "Usage: grok\nCommands:\n  models  List models"),
                 (0, "You are logged in with PRIVATE.")]
        # The folders that stay behind go away with the test's own folder.
        with patch.object(access.tempfile, "tempdir", str(self.root)), \
                patch.object(access, "run", side_effect=steps), \
                patch.object(os, "rmdir", side_effect=OSError(16, "Device or resource busy")):
            self.assertEqual(access.inspect("grok", 100), told("grok", IN))

    def test_grok_status_skips_a_help_probe_with_no_extra_argument(self):
        self.stub("grok")
        steps = [(0, VERSIONS["grok"]),
                 (0, "Usage: grok\nCommands:\n  models  List models"),
                 (0, "You are logged in with PRIVATE.")]
        with patch.object(access, "run", side_effect=steps) as run:
            self.assertEqual(access.inspect("grok", 100), told("grok", IN))
        self.assertEqual([call.args[2] for call in run.call_args_list],
                         [("--version",), ("--help",), ("models",)])

    def test_missing_and_unverified_providers_never_start_a_prompt(self):
        with patch.object(access, "run") as run:
            tools = [*access.COMMANDS, "gemini", "goose", "cursor-agent"]
            self.assertEqual(access.observe(tools)["providers"], {tool: MISSING for tool in tools})
            for name in ("gemini", "cursor-agent"):
                self.stub(name)
            report = access.observe(tools)
            self.assertEqual(set(report), {"version", "platform", "observed_at", "providers"})
            self.assertEqual(report["version"], 1)
            self.assertIn(report["platform"], ("windows", "macos", "linux"))
            for name, row in report["providers"].items():
                self.assertEqual(row, UNSUPPORTED if name in ("gemini", "cursor-agent") else MISSING)
            run.assert_not_called()

    def test_antigravity_only_uses_an_advertised_status_flag(self):
        exe = self.stub("agy")
        root = "Usage of agy:\nAvailable subcommands:\n  login   Sign in"
        for wrong in ("Examples:\n  --status   Check", "Flags:\n  --status-remote   Check",
                      "Commands:\n  status    Login", "Flags:\n  --no-browser   Sign in"):
            steps = [(0, VERSIONS["agy"]), (0, root), (0, "Usage: agy login [flags]\n" + wrong)]
            with patch.object(access, "run", side_effect=steps) as run:
                self.assertEqual(access.inspect("agy", 100), UNSUPPORTED)
                self.assertEqual(run.call_count, 3)
        with patch.object(access.subprocess, "Popen") as start:
            for args in (("login",), ("login", "status"), ("login", "--no-browser"),
                         ("login", "--status", "--no-browser")):
                with self.assertRaises(access.Unavailable):
                    access.run(exe, "agy", args, self.root, time.monotonic()+2)
            start.assert_not_called()

    def test_evidence_is_isolated_per_provider_and_exceptions_are_not_forwarded(self):
        def fake(tool, deadline):
            if tool == "codex":
                return IN
            raise OSError("PRIVATE_HOST_OR_ACCOUNT")

        with patch.object(access, "inspect", side_effect=fake):
            report = access.observe()
        self.assertNotIn("PRIVATE", json.dumps(report))
        self.assertEqual(set(report["providers"]), set(access.COMMANDS))
        for name, row in report["providers"].items():
            self.assertEqual(row, IN if name == "codex" else UNKNOWN)

    def test_duplicate_provider_names_are_probed_once(self):
        with patch.object(access, "inspect", return_value=IN) as inspect:
            report = access.observe(["codex", "codex"])
        self.assertEqual(report["providers"], {"codex": IN})
        self.assertEqual(inspect.call_count, 1)

    def test_an_interrupted_report_ends_the_probes_it_started(self):
        starting, interrupted, release = threading.Event(), threading.Event(), threading.Event()

        class Silent(io.BytesIO):
            def read1(self, size=-1):
                release.wait(2)
                return b""

        fake = Mock(pid=4321, returncode=None, stdout=Silent())
        fake.poll.return_value = None
        real, probes = access.background, []

        def interrupt(timeout):
            starting.wait(2)
            interrupted.set()
            raise KeyboardInterrupt()

        def popen(*args, **kwargs):
            starting.set()
            interrupted.wait(2)
            # The child exists only after the interrupt has arrived and the report's deadline has passed.
            time.sleep(1.5)
            return fake

        def background(fn, *args):
            future = real(fn, *args)
            if args != ("codex",):
                return future
            probes.append(future)
            return Mock(result=interrupt)

        def inspect(tool, deadline):
            # The probe's own deadline stays ahead, so only the interrupt can end this child.
            return access.run(self.root, tool, ("login", "status"), self.root, time.monotonic() + 5)

        with patch.object(access, "background", side_effect=background), \
                patch.object(access, "inspect", side_effect=inspect), \
                patch.object(access.subprocess, "Popen", side_effect=popen), \
                patch.object(access, "DEADLINE", 0):
            try:
                with self.assertRaises(KeyboardInterrupt):
                    access.observe(["codex"])
                if access.WINDOWS:
                    fake.kill.assert_called_once_with()
                else:
                    self.killpg.assert_called_once_with(4321, access.signal.SIGKILL)
            finally:
                release.set()
                concurrent.futures.wait(probes, 2)

    def test_thread_limit_only_hides_the_provider_that_could_not_start(self):
        real, threads = access.Thread, []

        def limited(**kwargs):
            thread = real(**kwargs)
            if not threads:
                thread.start = Mock(side_effect=RuntimeError("can't start new thread"))
            threads.append(thread)
            return thread

        with patch.object(access, "Thread", side_effect=limited):
            report = access.observe()
        self.assertEqual(report["providers"], {**dict.fromkeys(access.COMMANDS, MISSING), "codex": UNKNOWN})

    def test_clean_environment_and_blocked_arbitrary_commands(self):
        sensitive = ("OPENAI_API_KEY", "ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN", "DEVIN_API_KEY",
                     "NODE_OPTIONS", "SSH_AUTH_SOCK", "CODEX_HOME", "CLAUDE_CONFIG_DIR", "PYTHONPATH")
        folder = self.root / "temporary"
        with patch.dict(os.environ, {key: "PRIVATE" for key in sensitive}):
            for status in (True, False):
                env = access.environment(folder, status)
                self.assertTrue(set(sensitive).isdisjoint(env))
                self.assertEqual(env["HOME"], str(self.root if status else folder))
                if status and not access.WINDOWS:
                    self.assertEqual(env["USER"], env["LOGNAME"])
        with patch.object(access.subprocess, "Popen") as start:
            for tool, args in (("codex", ("login",)), ("codex", ("auth", "login")), ("codex", ("status", "--token")),
                               ("codex", ("exec",)), ("codex", ()), ("grok", ("login",)),
                               ("grok", ("models", "--help")), ("grok", ("models", "status"))):
                with self.assertRaises(access.Unavailable):
                    access.run(self.root, tool, args, folder, time.monotonic()+2)
            start.assert_not_called()

    def test_probe_environments_share_one_path_string(self):
        joins = []

        class Separator(str):
            def join(self, parts):
                parts = tuple(parts)
                joins.append(parts)
                return super().join(parts)

        with patch.object(os, "pathsep", Separator(os.pathsep)):
            for _ in range(12):
                access.environment(self.root, False)
        self.assertEqual(len(joins), 1)

    def test_unchanged_search_paths_validate_folder_names_once(self):
        conversions = []

        class Folder(str):
            def __str__(self):
                conversions.append(self)
                return super().__str__()

        folders = tuple(str(self.root / f"folder{i}") for i in range(20))
        search = tuple(map(Folder, folders))
        expected = os.pathsep.join(folders)
        for _ in range(20):
            self.assertEqual(access.join_search_path(search), expected)
        self.assertEqual(len(conversions), 20)

    def test_path_separator_in_a_directory_cannot_add_a_search_folder(self):
        folder = self.root / ("trusted" + os.pathsep + ".")
        with patch.object(access, "SEARCH", (folder,)):
            for status in (False, True):
                with self.assertRaises(access.Unavailable):
                    access.environment(self.root, status)

    def test_join_search_path_preserves_iterator_entries(self):
        search = (self.root / "first", self.root / "second")
        expected = os.pathsep.join(map(str, search))
        self.assertEqual(access.join_search_path(iter(search)), expected)
        self.assertEqual(access.join_search_path(iter(search)), expected)

    def test_join_search_path_recomputes_after_a_cached_list_is_mutated(self):
        first, second = self.root / "first", self.root / "second"
        search = [first]
        self.assertEqual(access.join_search_path(search), str(first))
        search.append(second)
        expected = os.pathsep.join((str(first), str(second)))
        self.assertEqual(access.join_search_path([first, second]), expected)
        self.assertEqual(access.join_search_path(search), expected)

    def test_empty_search_does_not_restore_working_folder_lookup(self):
        with patch.object(access, "SEARCH", ()):
            for status in (False, True):
                env = access.environment(self.root, status)
                self.assertEqual(env["PATH"], str(self.root / os.devnull))
                self.assertTrue(all(Path(entry).is_absolute()
                                    for entry in env["PATH"].split(os.pathsep)))

    def test_empty_search_rejects_a_separator_in_the_fallback_folder(self):
        folder = self.root / ("temporary" + os.pathsep + ".")
        with patch.object(access, "SEARCH", ()), patch.object(access.os, "devnull", "nul"):
            for status in (False, True):
                with self.assertRaises(access.Unavailable):
                    access.environment(folder, status)

    def test_relative_null_device_keeps_search_path_absolute(self):
        with patch.object(access, "SEARCH", ()), patch.object(access.os, "devnull", "nul"):
            env = access.environment(self.root, False)
        self.assertEqual(env["PATH"], str(self.root / "nul"))
        self.assertTrue(Path(env["PATH"]).is_absolute())
        self.assertFalse(Path(env["PATH"]).is_dir())

    def test_status_environment_rejects_a_relative_working_folder(self):
        with self.assertRaises(access.Unavailable):
            access.environment(Path("relative"), True)

    def test_windows_probe_locations_do_not_resolve_to_a_network_share(self):
        folder, home = self.root / "scratch", self.root / "home"

        def realpath(path):
            remote = str(path) in (str(folder), str(home))
            return r"\\server\share" if remote else str(path)

        with patch.object(access, "WINDOWS", True), \
                patch.object(Path, "home", return_value=home), \
                patch.object(os.path, "realpath", side_effect=realpath):
            for location, status in ((folder, False), (self.root, True)):
                with self.assertRaises(access.Unavailable):
                    access.environment(location, status)

    def test_windows_environment_resolves_a_shared_scratch_home_once(self):
        folder = self.root / "scratch"
        resolved = []

        def realpath(path):
            resolved.append(path)
            return str(path)

        with patch.object(access, "WINDOWS", True), \
                patch.dict(os.environ, {"SystemRoot": r"C:\Windows"}), \
                patch.object(os.path, "realpath", side_effect=realpath):
            access.environment(folder, False)
        self.assertEqual(resolved, [folder, r"C:\Windows"])

    def test_observe_resolves_each_windows_system_folder_once_for_all_launches(self):
        folders = {key: "C:\\" + key for key in ("SystemRoot", "APPDATA", "LOCALAPPDATA")}
        resolved = []

        def realpath(path):
            resolved.append(str(path))
            return str(path)

        def fake_inspect(tool, deadline):
            for status in (False, True):
                access.environment(self.root, status)
            return IN

        with patch.object(access, "WINDOWS", True), \
                patch.dict(os.environ, folders), \
                patch.object(os.path, "realpath", side_effect=realpath), \
                patch.object(access, "inspect", side_effect=fake_inspect):
            report = access.observe()
        self.assertEqual(report["providers"], dict.fromkeys(access.COMMANDS, IN))
        self.assertEqual(sorted(path for path in resolved if path in folders.values()),
                         sorted(folders.values()))

    def test_windows_environment_rejects_system_folder_links_to_network_shares(self):
        linked = r"C:\linked"
        real = os.path.realpath

        def realpath(path):
            return r"\\server\share" if path == linked else real(path)

        with patch.object(access, "WINDOWS", True), \
                patch.object(os.path, "realpath", side_effect=realpath):
            for key in ("SystemRoot", "APPDATA", "LOCALAPPDATA"):
                with self.subTest(key=key), patch.dict(os.environ, {key: linked}):
                    with self.assertRaises(access.Unavailable):
                        access.environment(self.root, True)

    def test_windows_environment_rejects_relative_or_unc_system_folders(self):
        with patch.object(access, "WINDOWS", True):
            for key in ("SystemRoot", "APPDATA", "LOCALAPPDATA"):
                for bad in ("relative", r"\\server\share", "C:relative"):
                    with patch.dict(os.environ, {key: bad}):
                        with self.assertRaises(access.Unavailable):
                            access.environment(self.root, True)
            with patch.dict(os.environ, {"SystemRoot": r"C:\Windows"}):
                self.assertEqual(access.environment(self.root, False)["SystemRoot"], r"C:\Windows")

    @unittest.skipIf(access.WINDOWS, "POSIX identity")
    def test_a_uid_that_no_passwd_entry_names_still_probes(self):
        import pwd
        fake = Mock(returncode=0, stdout=io.BytesIO(b'{"loggedIn":true}'))
        fake.wait.return_value = 0
        # A container or CI runner can start under a UID that no passwd entry names.
        with patch.object(pwd, "getpwuid", side_effect=KeyError("getpwuid(): uid not found: 1")), \
                patch.object(access.subprocess, "Popen", return_value=fake) as start:
            self.assertEqual(access.run(self.root, "claude", ("auth", "status"), self.root, time.monotonic()+2),
                             (0, '{"loggedIn":true}'))
        self.assertEqual([start.call_args.kwargs["env"][key] for key in ("USER", "LOGNAME")], [str(os.geteuid())] * 2)

    @unittest.skipIf(access.WINDOWS, "POSIX identity")
    def test_unreadable_passwd_entries_keep_the_numeric_uid(self):
        import pwd
        with patch.object(access.os, "geteuid", return_value=123, create=True), \
                patch.object(pwd, "getpwuid", side_effect=OSError(5, "Input/output error")):
            self.assertEqual(access.posix_user(), "123")
            env = access.environment(self.root, True)
        self.assertEqual(env["USER"], "123")
        self.assertEqual(env["LOGNAME"], "123")

    @unittest.skipIf(access.WINDOWS, "POSIX identity")
    def test_a_missing_passwd_module_keeps_the_numeric_uid(self):
        with patch.object(access.os, "geteuid", return_value=123, create=True), \
                patch.dict(sys.modules, {"pwd": None}):
            self.assertEqual(access.posix_user(), "123")
            env = access.environment(self.root, True)
        self.assertEqual(env["USER"], "123")
        self.assertEqual(env["LOGNAME"], "123")

    @unittest.skipIf(access.WINDOWS, "POSIX identity")
    def test_missing_passwd_entries_read_the_uid_once_per_lookup(self):
        import pwd
        with patch.object(access.os, "geteuid", return_value=123, create=True) as geteuid, \
                patch.object(pwd, "getpwuid", side_effect=KeyError) as getpwuid:
            for _ in range(20):
                self.assertEqual(access.posix_user(), "123")
        self.assertEqual(geteuid.call_count, 20)
        self.assertEqual(getpwuid.call_count, 20)
        getpwuid.assert_called_with(123)

    @unittest.skipIf(access.WINDOWS, "POSIX identity")
    def test_observe_looks_up_the_posix_user_once_for_all_providers(self):
        import pwd
        lookups = []
        real = pwd.getpwuid

        def getpwuid(uid):
            lookups.append(uid)
            return real(uid)

        def fake_inspect(tool, deadline):
            access.environment(self.root, True)
            return IN

        with patch.object(pwd, "getpwuid", side_effect=getpwuid), \
                patch.object(access, "inspect", side_effect=fake_inspect):
            report = access.observe()
        self.assertEqual(report["providers"], dict.fromkeys(access.COMMANDS, IN))
        self.assertEqual(len(lookups), 1)

    @unittest.skipIf(access.WINDOWS, "POSIX home directory")
    def test_observe_looks_up_the_os_home_once_for_all_launches(self):
        def popen(*args, **kwargs):
            return Mock(returncode=0, wait=Mock(return_value=0), stdout=io.BytesIO(b"PRIVATE"))

        def fake_inspect(tool, deadline):
            for _ in range(3):
                access.run(self.root, tool, ("--version",), self.root, time.monotonic() + 2)
            return IN

        with patch.object(access, "MAC", True), \
                patch.object(access, "posix_home", return_value=str(self.root)) as posix_home, \
                patch.object(access.subprocess, "Popen", side_effect=popen) as start, \
                patch.object(access, "inspect", side_effect=fake_inspect):
            report = access.observe()
        self.assertEqual(report["providers"], dict.fromkeys(access.COMMANDS, IN))
        self.assertEqual(start.call_count, 3 * len(access.COMMANDS))
        self.assertEqual(posix_home.call_count, 1)

    @unittest.skipIf(access.WINDOWS, "POSIX home directory")
    def test_observe_looks_up_the_environment_home_once_for_all_launches(self):
        def popen(*args, **kwargs):
            return Mock(returncode=0, wait=Mock(return_value=0), stdout=io.BytesIO(b"PRIVATE"))

        def fake_inspect(tool, deadline):
            status = access.COMMANDS[tool][0]
            for args in (("--version",), ("--help",)):
                access.run(self.root, tool, args, self.root, time.monotonic() + 2)
            if status[1:]:
                access.run(self.root, tool, (status[0], "--help"), self.root, time.monotonic() + 2)
            access.run(self.root, tool, status, self.root, time.monotonic() + 2)
            return IN

        launches = sum(3 + bool(args[1:]) for args, _ in access.COMMANDS.values())
        with patch.object(access, "MAC", True), \
                patch.object(access, "posix_home", return_value=str(self.root)), \
                patch.object(Path, "home", return_value=self.root) as home, \
                patch.object(access.subprocess, "Popen", side_effect=popen) as start, \
                patch.object(access, "inspect", side_effect=fake_inspect):
            report = access.observe()
        self.assertEqual(report["providers"], dict.fromkeys(access.COMMANDS, IN))
        self.assertEqual(start.call_count, launches)
        self.assertEqual(home.call_count, 1)

    @unittest.skipIf(access.WINDOWS, "POSIX home directory")
    def test_observe_resolves_the_home_folders_once_for_all_launches(self):
        def popen(*args, **kwargs):
            return Mock(returncode=0, wait=Mock(return_value=0), stdout=io.BytesIO(b"PRIVATE"))

        def fake_inspect(tool, deadline):
            for _ in range(3):
                access.run(self.root, tool, ("--version",), self.root, time.monotonic() + 2)
            return IN

        with patch.object(access, "MAC", True), \
                patch.object(access, "posix_home", return_value=str(self.root)), \
                patch.object(os.path, "realpath", wraps=os.path.realpath) as realpath, \
                patch.object(access.subprocess, "Popen", side_effect=popen) as start, \
                patch.object(access, "inspect", side_effect=fake_inspect):
            report = access.observe()
        self.assertEqual(report["providers"], dict.fromkeys(access.COMMANDS, IN))
        self.assertEqual(realpath.call_count, 2)
        for call in start.call_args_list:
            for name in ("PROFILE=", "OSPROFILE=", "SCRATCH="):
                self.assertIn(name + str(self.root), call.args[0])

    def test_executable_rejects_paths_outside_search_directories(self):
        outside = self.root.parent / "outside-probe"
        with patch.object(os.path, "isfile", return_value=True) as is_file:
            for bad in (str(outside), "../codex", "sub/codex", ""):
                with self.assertRaises(access.Unavailable):
                    access.executable(bad)
            self.assertEqual(access.observe([str(outside)])["providers"], {str(outside): UNKNOWN})
            is_file.assert_not_called()

    def test_unreadable_path_entry_does_not_hide_later_executables(self):
        blocked = self.root / "blocked"
        exe = self.stub("codex")

        def is_file(path):
            if path.parent == blocked:
                raise PermissionError(13, "Permission denied")
            return os.path.isfile(path)

        with patch.object(access, "SEARCH", (blocked, self.root)), patch.object(Path, "is_file", is_file):
            self.assertEqual(access.executable("codex"), exe)
            self.assertIsNone(access.executable("claude"))

    def test_unreadable_path_folder_is_unknown_unless_a_later_program_is_found(self):
        blocked = self.root / "blocked"
        exe = self.stub("codex")
        real = os.listdir

        def listdir(parent):
            if parent == blocked:
                raise PermissionError(13, "Permission denied")
            return real(parent)

        with patch.object(access.os, "listdir", side_effect=listdir):
            with patch.object(access, "SEARCH", (blocked,)):
                self.assertEqual(access.observe(["codex"])["providers"], {"codex": UNKNOWN})
            with patch.object(access, "SEARCH", (blocked, self.root)), \
                    patch.object(access, "run", side_effect=access.Unavailable) as run:
                self.assertEqual(access.observe(["codex"])["providers"], {"codex": UNKNOWN})
                self.assertEqual(run.call_args.args[0], exe)

    def test_path_folder_io_error_is_unknown_unless_a_later_program_is_found(self):
        blocked = self.root / "blocked"
        exe = self.stub("codex")
        real = os.listdir

        def listdir(parent):
            if parent == blocked:
                raise OSError(5, "Input/output error")
            return real(parent)

        with patch.object(access.os, "listdir", side_effect=listdir):
            with patch.object(access, "SEARCH", (blocked,)):
                self.assertEqual(access.observe(["codex"])["providers"], {"codex": UNKNOWN})
            with patch.object(access, "SEARCH", (blocked, self.root)), \
                    patch.object(access, "run", side_effect=access.Unavailable) as run:
                self.assertEqual(access.observe(["codex"])["providers"], {"codex": UNKNOWN})
                self.assertEqual(run.call_args.args[0], exe)

    @unittest.skipIf(access.WINDOWS, "POSIX permissions")
    def test_a_program_without_execute_permission_is_unknown_unless_a_later_one_runs(self):
        exe = self.stub("codex")
        first = self.root / "first"
        first.mkdir()
        blocked = first / "codex"
        blocked.touch()
        blocked.chmod(0o600)
        with patch.object(access, "SEARCH", (first,)), patch.object(access, "run") as run:
            self.assertEqual(access.observe(["codex"])["providers"], {"codex": UNKNOWN})
            run.assert_not_called()
        with patch.object(access, "SEARCH", (first, self.root)):
            self.assertEqual(access.executable("codex"), exe)

    def test_a_listed_program_in_a_folder_without_search_permission_is_unknown(self):
        exe = self.stub("codex")
        blocked = self.root / "blocked"
        blocked.mkdir()
        (blocked / exe.name).touch()
        is_file, can_access = os.path.isfile, os.access
        # Mocked, because root can search every folder.
        with patch.object(os.path, "isfile", side_effect=lambda path: Path(path).parent != blocked and is_file(path)), \
                patch.object(os, "access", side_effect=lambda path, mode: path != blocked and can_access(path, mode)):
            with patch.object(access, "SEARCH", (blocked,)), patch.object(access, "run") as run:
                self.assertEqual(access.observe(["codex"])["providers"], {"codex": UNKNOWN})
                run.assert_not_called()
            with patch.object(access, "SEARCH", (blocked, self.root)), \
                    patch.object(access.PATH_LISTINGS, "current", access.path_listings(), create=True):
                self.assertEqual(access.executable("codex"), exe)

    def test_a_listed_link_to_a_target_that_denies_checks_is_unknown(self):
        exe = self.stub("codex")
        folder = self.root / "links"
        folder.mkdir()
        link = folder / exe.name
        link.touch()
        is_file, real = os.path.isfile, os.stat
        # Mocked, because root can search every folder.
        for error, expected in ((PermissionError(13, "Permission denied"), UNKNOWN),
                                (OSError(5, "Input/output error"), UNKNOWN),
                                (FileNotFoundError(2, "No such file or directory"), MISSING)):
            def stat(path, *args, **kwargs):
                if path == link:
                    raise error
                return real(path, *args, **kwargs)

            with self.subTest(expected=expected), \
                    patch.object(os.path, "isfile", side_effect=lambda path: path != link and is_file(path)), \
                    patch.object(os, "stat", side_effect=stat):
                with patch.object(access, "SEARCH", (folder,)), patch.object(access, "run") as run:
                    self.assertEqual(access.observe(["codex"])["providers"], {"codex": expected})
                    run.assert_not_called()
                with patch.object(access, "SEARCH", (folder, self.root)), \
                        patch.object(access.PATH_LISTINGS, "current", access.path_listings(), create=True):
                    self.assertEqual(access.executable("codex"), exe)

    def test_unreadable_path_listing_is_attempted_once(self):
        entries = access.path_listings()
        with patch.object(access.os, "listdir", side_effect=PermissionError) as listdir:
            for _ in range(40):
                with self.assertRaises(PermissionError):
                    entries(self.root)
        self.assertEqual(listdir.call_count, 1)

    def test_a_path_folder_that_cannot_be_listed_still_finds_its_program(self):
        exe = self.stub("codex")
        with patch.object(access.os, "listdir", side_effect=PermissionError(13, "Permission denied")), \
                patch.object(access.PATH_LISTINGS, "current", access.path_listings(), create=True):
            self.assertEqual(access.executable("codex"), exe)

    def test_a_case_only_path_listing_difference_reaches_the_file_check(self):
        program = "codex.exe" if access.WINDOWS else "codex"
        (self.root / ("Codex.exe" if access.WINDOWS else "Codex")).touch()
        entries = access.path_listings()
        patches = (patch.object(access.PATH_LISTINGS, "current", entries, create=True),
                   patch.object(os.path, "normcase", lambda name: name),
                   patch.object(os.path, "isfile", return_value=True),
                   patch.object(os, "access", return_value=True))
        for item in patches:
            item.start()
            self.addCleanup(item.stop)
        self.assertEqual(access.executable("codex"), self.root / program)

    def test_executable_builds_the_program_name_once(self):
        additions = []

        class Name(str):
            def __add__(self, other):
                additions.append(other)
                return super().__add__(other)

        folders = tuple(self.root / f"folder{i}" for i in range(10))
        with patch.object(access, "WINDOWS", False), \
                patch.object(access, "SEARCH", folders), \
                patch.object(os.path, "isfile", return_value=False):
            self.assertIsNone(access.executable(Name("codex")))
        self.assertEqual(len(additions), 1)

    def test_windows_program_and_script_names_are_built_once_per_search(self):
        additions = []

        class Name(str):
            def __add__(self, other):
                additions.append(other)
                return super().__add__(other)

        folders = tuple(self.root / f"folder{i}" for i in range(20))
        with patch.object(access, "WINDOWS", True), \
                patch.object(access, "SEARCH", folders), \
                patch.object(access.PATH_LISTINGS, "current", lambda parent: set(), create=True):
            self.assertIsNone(access.executable(Name("codex")))
        self.assertEqual(additions, [".exe", ".cmd", ".bat"])

    def test_windows_script_names_are_normalized_once_per_search(self):
        folders = tuple(self.root / f"folder{i}" for i in range(20))
        with patch.object(access, "WINDOWS", True), \
                patch.object(access, "SEARCH", folders), \
                patch.object(access.PATH_LISTINGS, "current", lambda parent: set(), create=True), \
                patch.object(os.path, "normcase", wraps=os.path.normcase) as normcase:
            self.assertIsNone(access.executable("codex"))
        self.assertEqual(normcase.call_count, 2)

    def test_executable_skips_path_joins_for_unlisted_folders(self):
        joins = []

        class TrackedPath(type(self.root)):
            def __truediv__(self, key):
                joins.append((self, key))
                return super().__truediv__(key)

        folders = []
        for i in range(20):
            folder = self.root / f"folder{i}"
            folder.mkdir()
            folders.append(TrackedPath(folder))
        exe = folders[-1] / ("codex.exe" if access.WINDOWS else "codex")
        exe.touch()
        exe.chmod(0o700)
        joins.clear()
        entries = access.path_listings()
        with patch.object(access, "SEARCH", tuple(folders)), \
                patch.object(access.PATH_LISTINGS, "current", entries, create=True):
            self.assertEqual(access.executable("codex"), exe)
            self.assertIsNone(access.executable("claude"))
        self.assertEqual(len(joins), 1)

    def test_repeated_path_entries_are_searched_once(self):
        folders = [self.root / "first", self.root / "second"]
        spec = importlib.util.spec_from_file_location("fresh_access", access.__file__)
        fresh = importlib.util.module_from_spec(spec)
        with patch.dict(os.environ, PATH=os.pathsep.join(map(str, folders * 3))):
            spec.loader.exec_module(fresh)
        with patch.object(os.path, "isfile", return_value=False) as is_file:
            self.assertIsNone(fresh.executable("codex"))
        checked = [call.args[0] for call in is_file.call_args_list]
        self.assertEqual(len(checked), len(set(checked)))
        self.assertEqual(list(dict.fromkeys(path.parent for path in checked)), folders)

    def test_repeated_folder_lookups_create_their_locks_once(self):
        with patch.object(access, "Lock", wraps=threading.Lock) as lock, \
                patch.object(access.os, "listdir", return_value=[]):
            entries = access.path_listings()
            listed = entries(self.root)
            for _ in range(40):
                self.assertIs(entries(self.root), listed)
        self.assertEqual(lock.call_count, 3)

    def test_cached_directory_checks_take_the_listing_lock_once(self):
        acquired = []

        class CountingLock:
            def __init__(self):
                self.lock = threading.Lock()

            def __enter__(self):
                self.lock.acquire()
                acquired.append(self)
                return self

            def __exit__(self, *exc):
                self.lock.release()

        with patch.object(access, "Lock", CountingLock), \
                patch.object(access.os, "listdir", return_value=["Other"]):
            entries = access.path_listings()
            listed = entries(self.root)
            acquired.clear()
            for _ in range(40):
                self.assertIs(entries(self.root), listed)
            self.assertEqual(len(acquired), 0)
            for _ in range(40):
                self.assertNotIn("codex", listed)
            self.assertEqual(len(acquired), 1)
            self.assertIn("other", listed)
            self.assertEqual(len(acquired), 1)

    def test_a_slow_path_folder_does_not_delay_listings_of_other_folders(self):
        first, second = self.root / "first", self.root / "second"
        entered, release, finished = threading.Event(), threading.Event(), threading.Event()

        def listdir(parent):
            if Path(parent) == first:
                entered.set()
                release.wait()
            return []

        def scan():
            entered.wait(2)
            entries(second)
            finished.set()

        entries = access.path_listings()
        slow = threading.Thread(target=entries, args=(first,))
        fast = threading.Thread(target=scan)
        with patch.object(access.os, "listdir", side_effect=listdir):
            slow.start()
            fast.start()
            try:
                self.assertTrue(entered.wait(2))
                self.assertTrue(finished.wait(2))
            finally:
                release.set()
                slow.join(2)
                fast.join(2)
        self.assertFalse(slow.is_alive())
        self.assertFalse(fast.is_alive())

    def test_path_listings_casefold_only_entries_of_matching_length(self):
        folded = []

        class Entry(str):
            def casefold(self):
                folded.append(self)
                return super().casefold()

        names = [Entry(f"path-entry-{i}") for i in range(40)]
        names.append(Entry("other"))
        entries = access.path_listings()
        patches = (patch.object(access.os, "listdir", return_value=names),
                   patch.object(access, "WINDOWS", False),
                   patch.object(access.PATH_LISTINGS, "current", entries, create=True),
                   patch.object(os.path, "isfile", return_value=False))
        for item in patches:
            item.start()
            self.addCleanup(item.stop)
        self.assertIsNone(access.executable("codex"))
        self.assertEqual(folded, ["other"])

    def test_a_report_keeps_only_the_listed_names_it_can_look_up(self):
        self.stub("codex")
        for i in range(100):
            (self.root / f"other{i}").touch()
        kept = []

        def fake_inspect(tool, deadline):
            listed = access.PATH_LISTINGS.current(self.root)
            kept.append(sum(map(len, listed.ascii_by_length.values())) + len(listed.other))
            return IN

        with patch.object(access, "inspect", side_effect=fake_inspect):
            access.observe(["codex"])
        self.assertEqual(kept, [1])

    def test_a_report_builds_lookup_tables_only_for_folders_that_hold_a_program(self):
        folders = tuple(self.root / f"folder{i}" for i in range(40))
        for folder in folders:
            folder.mkdir()
            (folder / "other").touch()
        exe = folders[-1] / ("codex.exe" if access.WINDOWS else "codex")
        exe.touch()
        exe.chmod(0o700)
        listings, found = [], {}

        def fake_inspect(tool, deadline):
            listings.append(access.PATH_LISTINGS.current)
            found[tool] = access.executable(tool)
            return IN

        with patch.object(access, "SEARCH", folders), \
                patch.object(access, "inspect", side_effect=fake_inspect):
            access.observe()
        self.assertEqual(found, {**dict.fromkeys(access.COMMANDS), "codex": exe})
        built = sum(len(getattr(listings[0](folder), "folded_by_length", ())) for folder in folders)
        self.assertLessEqual(built, len(access.COMMANDS))

    def test_a_report_casefolds_only_names_of_a_searched_length(self):
        folded = []

        class Entry(str):
            def casefold(self):
                folded.append(self)
                return super().casefold()

        names = [Entry(f"path-entry-{i}") for i in range(40)] + [Entry("Codex")]

        def fake_inspect(tool, deadline):
            access.PATH_LISTINGS.current(self.root)
            return IN

        with patch.object(access.os, "listdir", return_value=names), \
                patch.object(access, "inspect", side_effect=fake_inspect):
            access.observe(["codex"])
        self.assertEqual(folded, ["Codex"])

    def test_a_report_casefolds_only_ascii_names_that_can_start_a_match(self):
        folded = []

        class Entry(str):
            def casefold(self):
                folded.append(self)
                return super().casefold()

        names = [Entry(f"z{i:04d}") for i in range(40)] + [Entry("Codex")]

        def fake_inspect(tool, deadline):
            access.PATH_LISTINGS.current(self.root)
            return IN

        with patch.object(access.os, "listdir", return_value=names), \
                patch.object(access, "inspect", side_effect=fake_inspect):
            access.observe(["codex"])
        self.assertEqual(folded, ["Codex"])

    def test_a_posix_report_casefolds_no_names_as_long_as_a_windows_program(self):
        folded = []

        class Entry(str):
            def casefold(self):
                folded.append(self)
                return super().casefold()

        # As long as codex.exe, and with the same first letter.
        names = [Entry(f"c{i:08d}") for i in range(40)] + [Entry("Codex")]

        def fake_inspect(tool, deadline):
            access.PATH_LISTINGS.current(self.root)
            return IN

        with patch.object(access, "WINDOWS", False), \
                patch.object(access.os, "listdir", return_value=names), \
                patch.object(access, "inspect", side_effect=fake_inspect):
            access.observe(["codex"])
        self.assertEqual(folded, ["Codex"])

    def test_a_report_checks_no_files_in_path_folders_that_do_not_exist(self):
        plain = self.root / "plain"
        plain.touch()
        folders = (*(self.root / f"gone{i}" for i in range(20)), plain)
        with patch.object(access, "SEARCH", folders), \
                patch.object(os.path, "isfile", wraps=os.path.isfile) as is_file:
            report = access.observe()
        self.assertEqual(report["providers"], dict.fromkeys(access.COMMANDS, MISSING))
        self.assertEqual(is_file.call_count, 0)

    def test_observe_scans_path_folders_once_for_all_providers(self):
        folders = [self.root / f"folder{i}" for i in range(10)]
        for folder in folders:
            folder.mkdir()
        for tool in access.COMMANDS:
            exe = folders[-1] / (tool + ".exe" if access.WINDOWS else tool)
            exe.touch()
            exe.chmod(0o700)
        checked = []
        real = os.path.isfile

        def is_file(path):
            checked.append(path)
            return real(path)

        def synchronous(fn, *args):
            future = concurrent.futures.Future()
            try:
                future.set_result(fn(*args))
            except Exception as exc:
                future.set_exception(exc)
            return future

        with patch.object(access, "SEARCH", tuple(folders)), \
                patch.object(os.path, "isfile", side_effect=is_file), \
                patch.object(access, "run", side_effect=access.Unavailable), \
                patch.object(access, "background", side_effect=synchronous):
            access.observe()
        self.assertEqual(len(checked), len(access.COMMANDS))

    @unittest.skipIf(access.WINDOWS, "POSIX symlink")
    def test_one_folder_under_many_path_names_is_searched_once(self):
        real, other = self.root / "real", self.root / "other"
        real.mkdir()
        links = [self.root / f"link{i}" for i in range(9)]
        for link in links:
            link.symlink_to(real)
        spec = importlib.util.spec_from_file_location("linked_access", access.__file__)
        fresh = importlib.util.module_from_spec(spec)
        with patch.dict(os.environ, PATH=os.pathsep.join(map(str, [real, *links, other]))):
            spec.loader.exec_module(fresh)
        with patch.object(os.path, "isfile", return_value=False) as is_file:
            self.assertIsNone(fresh.executable("codex"))
        self.assertEqual([os.path.realpath(call.args[0].parent) for call in is_file.call_args_list],
                         [str(real), str(other)])

    @unittest.skipIf(access.WINDOWS, "POSIX symlink")
    def test_a_retargeted_path_link_cannot_choose_another_command(self):
        real, other = self.root / "real", self.root / "other"
        link = self.root / "link"
        real.mkdir()
        other.mkdir()
        link.symlink_to(real)
        spec = importlib.util.spec_from_file_location("stable_access", access.__file__)
        fresh = importlib.util.module_from_spec(spec)
        with patch.dict(os.environ, PATH=str(link)):
            spec.loader.exec_module(fresh)
        link.unlink()
        exe = other / "codex"
        exe.touch()
        exe.chmod(0o700)
        link.symlink_to(other)
        self.assertIsNone(fresh.executable("codex"))

    @unittest.skipIf(access.WINDOWS, "POSIX symlink")
    def test_a_path_link_to_a_name_with_a_separator_does_not_stop_every_probe(self):
        real, other = self.root / ("one" + os.pathsep + "two"), self.root / "other"
        link = self.root / "link"
        real.mkdir()
        other.mkdir()
        link.symlink_to(real)
        spec = importlib.util.spec_from_file_location("separator_access", access.__file__)
        fresh = importlib.util.module_from_spec(spec)
        with patch.dict(os.environ, PATH=os.pathsep.join(map(str, (link, other)))):
            spec.loader.exec_module(fresh)
        self.assertEqual(fresh.SEARCH, (other,))
        self.assertEqual(fresh.environment(self.root, False)["PATH"], str(other))

    def test_a_path_link_to_a_unc_share_is_not_searched(self):
        spec = importlib.util.spec_from_file_location("unc_access", access.__file__)
        fresh = importlib.util.module_from_spec(spec)
        with patch.dict(os.environ, PATH=str(self.root)), \
                patch.object(os.path, "realpath", return_value=r"\\server\share"):
            spec.loader.exec_module(fresh)
        self.assertEqual(fresh.SEARCH, ())

    @unittest.skipIf(access.WINDOWS, "POSIX symlink")
    def test_macos_status_protects_the_target_of_a_symlinked_home(self):
        real, link = self.root / "real", self.root / "link"
        real.mkdir()
        link.symlink_to(real)
        fake = Mock(returncode=1, stdout=io.BytesIO(b"Not logged in"))
        fake.wait.return_value = 1
        with patch.object(access, "MAC", True), patch.dict(os.environ, HOME=str(link)), \
                patch.object(access.subprocess, "Popen", return_value=fake) as start:
            self.assertEqual(access.run(self.root, "codex", ("login", "status"), self.root, time.monotonic()+2),
                             (1, "Not logged in"))
        self.assertIn("PROFILE=" + str(real), start.call_args.args[0])
        self.assertEqual(start.call_args.kwargs["env"]["HOME"], str(link))

    @unittest.skipIf(access.WINDOWS, "POSIX symlink")
    def test_macos_probe_outside_a_report_allows_the_target_of_a_linked_scratch_folder(self):
        real, link = self.root / "real", self.root / "link"
        real.mkdir()
        link.symlink_to(real)
        fake = Mock(returncode=0, stdout=io.BytesIO(b"PRIVATE"))
        fake.wait.return_value = 0
        with patch.object(access, "MAC", True), \
                patch.object(access.subprocess, "Popen", return_value=fake) as start:
            access.run(self.root, "codex", ("--version",), link, time.monotonic()+2)
        self.assertIn("SCRATCH=" + str(real), start.call_args.args[0])

    @unittest.skipIf(access.WINDOWS, "POSIX home directory")
    def test_macos_probes_protect_the_os_home_when_home_points_elsewhere(self):
        import pwd
        os_home, other = self.root / "os-home", self.root / "other-home"
        os_home.mkdir()
        other.mkdir()
        fake = Mock(returncode=0, stdout=io.BytesIO(b"codex-cli 0.179.0"))
        fake.wait.return_value = 0
        with patch.object(access, "MAC", True), \
                patch.object(pwd, "getpwuid", return_value=Mock(pw_dir=str(os_home))), \
                patch.dict(os.environ, HOME=str(other)), \
                patch.object(access.subprocess, "Popen", return_value=fake) as start:
            access.run(self.root, "codex", ("--version",), self.root, time.monotonic()+2)
        argv = start.call_args.args[0]
        rule = argv[argv.index("-p") + 1]
        self.assertIn("OSPROFILE=" + os.path.realpath(os_home), argv)
        self.assertIn('(deny file-write* (subpath (param "OSPROFILE")))', rule)

    def test_macos_status_reuses_the_environment_home(self):
        def popen(*args, **kwargs):
            return Mock(returncode=1, wait=Mock(return_value=1),
                        stdout=io.BytesIO(b"Not logged in"))

        with patch.object(access, "MAC", True), \
                patch.object(access, "WINDOWS", False), \
                patch.object(Path, "home", return_value=self.root) as home, \
                patch.object(access.subprocess, "Popen", side_effect=popen) as start:
            for _ in range(20):
                self.assertEqual(
                    access.run(self.root, "codex", ("login", "status"), self.root,
                               time.monotonic() + 2),
                    (1, "Not logged in"))
        self.assertEqual(home.call_count, 20)
        self.assertEqual(start.call_count, 20)
        for call in start.call_args_list:
            self.assertEqual(call.kwargs["env"]["HOME"], str(self.root))
            self.assertIn("PROFILE=" + os.path.realpath(self.root), call.args[0])

    def test_macos_probes_allow_writes_only_in_their_scratch_folder(self):
        for args in (("--version",), ("login", "status")):
            fake = Mock(returncode=0, stdout=io.BytesIO(b"PRIVATE"))
            fake.wait.return_value = 0
            with patch.object(access, "MAC", True), \
                    patch.object(access.subprocess, "Popen", return_value=fake) as start:
                access.run(self.root, "codex", args, self.root, time.monotonic()+2)
            argv = start.call_args.args[0]
            rule = argv[argv.index("-p") + 1]
            self.assertIn("SCRATCH=" + os.path.realpath(self.root), argv)
            self.assertIn('(deny file-write*)', rule)
            self.assertIn('(allow file-write* (subpath (param "SCRATCH")))', rule)
            self.assertLess(rule.index('(deny file-write*)'),
                            rule.index('(allow file-write*'))
            self.assertLess(rule.index('(allow file-write*'),
                            rule.index('(deny file-write* (subpath (param "PROFILE")))'))

    def test_macos_antigravity_status_cannot_listen_for_network_input(self):
        fake = Mock(returncode=0, stdout=io.BytesIO(b"PRIVATE"))
        fake.wait.return_value = 0
        with patch.object(access, "MAC", True):
            with patch.object(access.subprocess, "Popen", return_value=fake) as start:
                access.run(self.root, "agy", ("login", "--status"), self.root, time.monotonic()+2)
        argv = start.call_args.args[0]
        rule = argv[argv.index("-p") + 1]
        self.assertIn("(deny network-inbound)", rule)
        self.assertIn("(deny network-bind)", rule)
        self.assertNotIn("(deny network*)", rule)
        self.assertNotIn("(deny network-outbound)", rule)

    def test_macos_help_probes_also_block_writes_to_the_real_home(self):
        folder = self.root / "temporary"
        fake = Mock(returncode=0, stdout=io.BytesIO(b"codex-cli 0.179.0"))
        fake.wait.return_value = 0
        with patch.object(access, "MAC", True), \
                patch.object(access.subprocess, "Popen", return_value=fake) as start:
            self.assertEqual(access.run(self.root, "codex", ("--version",), folder, time.monotonic()+2),
                             (0, "codex-cli 0.179.0"))
        argv = start.call_args.args[0]
        self.assertIn("PROFILE=" + os.path.realpath(self.root), argv)
        self.assertIn('(deny file-write* (subpath (param "PROFILE")))', argv[argv.index("-p") + 1])
        self.assertEqual(start.call_args.kwargs["env"]["HOME"], str(folder))

    @unittest.skipIf(access.WINDOWS, "POSIX symlink")
    def test_macos_probes_resolve_the_current_home_profile(self):
        first, second = self.root / "first", self.root / "second"
        link = self.root / "link"
        first.mkdir()
        second.mkdir()
        link.symlink_to(first)
        calls = []

        def popen(argv, *args, **kwargs):
            calls.append(argv)
            return Mock(returncode=0, wait=Mock(return_value=0),
                        stdout=io.BytesIO(b"codex-cli 0.179.0"))

        with patch.object(access, "MAC", True), patch.dict(os.environ, HOME=str(link)), \
                patch.object(access.subprocess, "Popen", side_effect=popen):
            access.run(self.root, "codex", ("--version",), self.root, time.monotonic() + 2)
            link.unlink()
            link.symlink_to(second)
            access.run(self.root, "codex", ("--version",), self.root, time.monotonic() + 2)
        self.assertEqual(len(calls), 2)
        self.assertIn("PROFILE=" + str(first), calls[0])
        self.assertIn("PROFILE=" + str(second), calls[1])

    def test_a_windows_script_shim_is_reported_as_unsupported(self):
        (self.root / "codex.cmd").touch()
        with patch.object(access, "WINDOWS", True), patch.object(access, "run") as run:
            self.assertEqual(access.inspect("codex", 100), UNSUPPORTED)
            run.assert_not_called()

    def test_a_windows_program_link_to_a_unc_share_is_refused(self):
        with patch.object(access, "WINDOWS", True):
            exe = self.stub("codex")
            self.assertEqual(access.executable("codex"), exe)
            with patch.object(os.path, "realpath", return_value=r"\\server\share\codex.exe"):
                with self.assertRaises(access.Unavailable):
                    access.executable("codex")

    def test_windows_checks_native_executables_only(self):
        with patch.object(access, "WINDOWS", True):
            (self.root / "codex.cmd").touch()
            with self.assertRaises(access.Unavailable):
                access.executable("codex")
            native = self.stub("codex")
            self.assertEqual(access.executable("codex"), native)
            self.assertEqual(access.environment(self.root, True)["USERPROFILE"], str(self.root))

    def test_windows_help_can_name_the_native_executable(self):
        with patch.object(access, "WINDOWS", True):
            self.stub("devin")
            for name, expected in (("devin.exe", told("devin", IN)), ("other.exe", UNSUPPORTED)):
                steps = [(0, VERSIONS["devin"]),
                         (0, f"Usage: {name} [OPTIONS]\nCommands:\n  auth  Sign in"),
                         (0, f"Usage: {name} auth <COMMAND>\nCommands:\n  status  Show status"),
                         (0, "Logged in (via Devin).")]
                with patch.object(access, "run", side_effect=steps):
                    self.assertEqual(access.inspect("devin", 100), expected)
            steps = [(0, VERSIONS["devin"]),
                     (0, "  USAGE\n      devin.exe [--flags] [command]\n\n  SETUP\n      auth  Sign in"),
                     (0, "  USAGE\n      devin.exe auth <command>\n\n  COMMANDS\n      status  Show status"),
                     (0, "Logged in (via Devin).")]
            with patch.object(access, "run", side_effect=steps):
                self.assertEqual(access.inspect("devin", 100), told("devin", IN))
            self.stub("agy")
            steps = [(0, VERSIONS["agy"]),
                     (0, "Usage of agy.exe:\nAvailable subcommands:\n  login  Sign in"),
                     (0, "Usage: agy.exe login [flags]\nFlags:\n  --status  Check"),
                     (0, "Signed in as PRIVATE")]
            with patch.object(access, "run", side_effect=steps):
                self.assertEqual(access.inspect("agy", 100), told("agy", IN))

    @unittest.skipIf(access.WINDOWS, "POSIX shell script")
    def test_a_grandchild_holding_stdout_open_does_not_hide_a_finished_status(self):
        exe = self.stub("codex")
        exe.write_text("#!/bin/sh\necho 'Logged in using PRIVATE'\n/bin/sleep 4 &\nexit 0\n")
        with patch.object(access, "MAC", False):
            code, text = access.run(exe, "codex", ("login", "status"), self.root,
                                    time.monotonic()+2)
        self.assertEqual(access.classify("codex", code, text), IN)
        self.killpg.assert_called_once()
        self.assertEqual(self.killpg.call_args[0][1], access.signal.SIGKILL)

    @unittest.skipIf(access.WINDOWS, "POSIX pipe")
    def test_a_probe_still_reads_when_no_selector_can_be_created(self):
        read_fd, write_fd = os.pipe()
        stream = os.fdopen(read_fd, "rb")
        self.addCleanup(stream.close)
        os.write(write_fd, b"Not logged in\n")
        os.close(write_fd)
        fake = Mock(returncode=None, stdout=stream)
        fake.wait.return_value = 1
        fake.poll.return_value = None
        error = OSError(24, "Too many open files")
        with patch.object(access.subprocess, "Popen", return_value=fake):
            with patch.object(access.selectors, "DefaultSelector", side_effect=error):
                self.assertEqual(
                    access.run(self.root, "codex", ("login", "status"), self.root,
                               time.monotonic()+2),
                    (1, "Not logged in"))

    @unittest.skipIf(access.WINDOWS, "POSIX pipe")
    def test_a_probe_reads_when_selector_registration_fails(self):
        read_fd, write_fd = os.pipe()
        stream = os.fdopen(read_fd, "rb")
        self.addCleanup(stream.close)
        os.write(write_fd, b"Not logged in\n")
        os.close(write_fd)
        fake = Mock(returncode=1, stdout=stream)
        fake.wait.return_value = 1
        fake.poll.return_value = 1
        selector = Mock()
        selector.register.side_effect = OSError(1, "Operation not permitted")
        with patch.object(access.subprocess, "Popen", return_value=fake), \
                patch.object(access.selectors, "DefaultSelector", return_value=selector):
            self.assertEqual(access.run(self.root, "codex", ("login", "status"), self.root,
                                        time.monotonic()+2), (1, "Not logged in"))
        selector.close.assert_called_once_with()

    @unittest.skipIf(access.WINDOWS, "POSIX pipe")
    def test_posix_pipe_reads_without_spawning_a_reader_thread(self):
        read_fd, write_fd = os.pipe()
        stream = os.fdopen(read_fd, "rb")
        self.addCleanup(stream.close)
        os.write(write_fd, b"Not logged in\n")
        os.close(write_fd)
        fake = Mock(returncode=1, stdout=stream)
        fake.wait.return_value = 1
        fake.poll.return_value = 1
        with patch.object(access.subprocess, "Popen", return_value=fake), \
                patch.object(access, "Thread", wraps=access.Thread) as thread:
            self.assertEqual(access.run(self.root, "codex", ("login", "status"), self.root, time.monotonic()+2),
                             (1, "Not logged in"))
        self.assertEqual(thread.call_count, 0)

    @unittest.skipIf(access.WINDOWS, "POSIX pipe")
    def test_waiting_on_a_silent_posix_probe_backs_off_select_polls(self):
        read_fd, write_fd = os.pipe()
        stream = os.fdopen(read_fd, "rb")
        self.addCleanup(stream.close)
        self.addCleanup(os.close, write_fd)
        now = [0.0]
        selects = []

        class FakeSelector:
            def __enter__(self):
                return self

            def __exit__(self, *exc):
                return False

            def register(self, fileobj, events):
                pass

            def select(self, timeout=None):
                selects.append(timeout)
                now[0] += timeout
                return []

        fake = Mock(returncode=0, stdout=stream)
        fake.poll.return_value = None
        with patch.object(access.subprocess, "Popen", return_value=fake), \
                patch.object(access.selectors, "DefaultSelector", FakeSelector), \
                patch.object(access.time, "monotonic", side_effect=lambda: now[0]):
            with self.assertRaises(access.Unavailable):
                access.run(self.root, "codex", ("login", "status"), self.root, 5.0)
        self.assertLessEqual(len(selects), 8)
        self.assertLessEqual(max(selects), 0.9)

    @unittest.skipIf(access.WINDOWS, "POSIX pipe")
    def test_posix_probe_drains_output_written_just_before_exit(self):
        read_fd, write_fd = os.pipe()
        stream = os.fdopen(read_fd, "rb")
        self.addCleanup(stream.close)
        wrote = False

        class FakeSelector:
            def __enter__(self):
                return self

            def __exit__(self, *exc):
                return False

            def register(self, fileobj, events):
                pass

            def select(self, timeout=None):
                nonlocal wrote
                if not wrote:
                    wrote = True
                    os.write(write_fd, b"Not logged in\n")
                    os.close(write_fd)
                    return []
                return [(None, access.selectors.EVENT_READ)]

        fake = Mock(returncode=1, stdout=stream)
        fake.poll.return_value = 1
        fake.wait.return_value = 1
        with patch.object(access.subprocess, "Popen", return_value=fake), \
                patch.object(access.selectors, "DefaultSelector", FakeSelector):
            self.assertEqual(access.run(self.root, "codex", ("login", "status"), self.root, time.monotonic()+2),
                             (1, "Not logged in"))

    def test_a_failed_launch_leaves_no_active_probe(self):
        launches = set()
        with patch.object(access, "MAC", False), \
                patch.object(access.PATH_LISTINGS, "report", (threading.Event(), launches), create=True), \
                patch.object(access.subprocess, "Popen", side_effect=OSError("cannot launch")):
            with self.assertRaises(OSError):
                access.run(self.root, "codex", ("--version",), self.root, time.monotonic()+2)
        self.assertEqual(launches, set())

    def test_deadline_expiring_during_environment_setup_prevents_launch(self):
        now = [0.0]

        def environment(folder, status):
            now[0] = 3.0
            return {}

        with patch.object(access.time, "monotonic", side_effect=lambda: now[0]), \
                patch.object(access, "environment", side_effect=environment), \
                patch.object(access.subprocess, "Popen") as start:
            with self.assertRaises(access.Unavailable):
                access.run(self.root, "codex", ("login", "status"), self.root, 2.0)
            start.assert_not_called()

    def test_bounded_output_and_deadline_before_launch(self):
        fake = Mock(returncode=0, stdout=io.BytesIO(b"PRIVATE" * 10000))
        with patch.object(access.subprocess, "Popen", return_value=fake) as start:
            with self.assertRaises(access.Unavailable):
                access.run(self.root, "claude", ("auth", "status"), self.root, time.monotonic()-1)
            start.assert_not_called()
            with self.assertRaises(access.Unavailable):
                access.run(self.root, "claude", ("auth", "status"), self.root, time.monotonic()+2)
            self.assertEqual(start.call_args.kwargs["stdin"], subprocess.DEVNULL)
            self.assertEqual(start.call_args.kwargs["stderr"], subprocess.STDOUT)

    def test_run_closes_stdout_when_reader_thread_cannot_start(self):
        fake = Mock(returncode=0, stdout=io.BytesIO(b"Not logged in"))
        thread = Mock(start=Mock(side_effect=RuntimeError("can't start new thread")))
        with patch.object(access.subprocess, "Popen", return_value=fake), \
                patch.object(access, "Thread", return_value=thread):
            with self.assertRaises(RuntimeError):
                access.run(self.root, "codex", ("login", "status"), self.root, time.monotonic()+2)
        self.assertTrue(fake.stdout.closed)

    def test_run_leaves_a_pipe_open_while_its_reader_is_active(self):
        release = threading.Event()

        class Blocking(io.BytesIO):
            def read(self, size=-1):
                release.wait(2)
                return b""

            def read1(self, size=-1):
                release.wait(2)
                return b""

        stream = Blocking()
        fake = Mock(returncode=None, stdout=stream)
        fake.poll.return_value = None
        try:
            with patch.object(access.subprocess, "Popen", return_value=fake):
                with self.assertRaises(concurrent.futures.TimeoutError):
                    access.run(self.root, "codex", ("login", "status"), self.root,
                               time.monotonic()+0.05)
            self.assertFalse(stream.closed)
        finally:
            release.set()

    def test_a_finished_probe_survives_a_grandchild_holding_stdout_open(self):
        release = threading.Event()

        class HeldOpen(io.BytesIO):
            def read(self, size=-1):
                release.wait(2)
                return super().read(size)

            def read1(self, size=-1):
                piece = super().read(size)
                if piece:
                    return piece
                release.wait(2)
                return b""

        stream = HeldOpen(b"Not logged in\n")
        fake = Mock(returncode=1, stdout=stream)
        fake.poll.return_value = 1
        fake.wait.return_value = 1
        try:
            with patch.object(access.subprocess, "Popen", return_value=fake):
                self.assertEqual(
                    access.run(self.root, "codex", ("login", "status"), self.root,
                               time.monotonic()+0.2),
                    (1, "Not logged in"))
        finally:
            release.set()

    def test_waiting_on_a_silent_probe_reader_backs_off_polls(self):
        now = [0.0]
        waits = []

        def background(fn, pieces, lock):
            def wait(timeout):
                waits.append(timeout)
                now[0] += timeout
                raise concurrent.futures.TimeoutError()

            return Mock(started=True, result=Mock(side_effect=wait))

        fake = Mock(returncode=None, stdout=io.BytesIO())
        fake.poll.return_value = None
        with patch.object(access.subprocess, "Popen", return_value=fake), \
                patch.object(access, "background", side_effect=background), \
                patch.object(access.time, "monotonic", side_effect=lambda: now[0]):
            with self.assertRaises(concurrent.futures.TimeoutError):
                access.run(self.root, "codex", ("login", "status"), self.root, 5.0)
        self.assertLessEqual(len(waits), 10)
        self.assertLessEqual(max(waits), 0.9)

    def test_output_unread_when_a_probe_exits_is_still_collected(self):
        fake = Mock(returncode=1, stdout=io.BytesIO())
        fake.poll.return_value = None
        fake.wait.return_value = 1

        def background(fn, pieces, lock):
            def wait(timeout):
                if fake.poll.return_value is None:
                    # The child writes and exits, but the reader has not run yet.
                    fake.poll.return_value = 1
                    raise concurrent.futures.TimeoutError()
                pieces.append(b"Not logged in\n")

            return Mock(started=True, result=Mock(side_effect=wait))

        with patch.object(access.subprocess, "Popen", return_value=fake), \
                patch.object(access, "background", side_effect=background):
            self.assertEqual(
                access.run(self.root, "codex", ("login", "status"), self.root, time.monotonic()+2),
                (1, "Not logged in"))

    def test_finished_probe_does_not_wait_until_the_reader_deadline(self):
        now = [0.0]

        def background(fn, pieces, lock):
            pieces.append(b"Not logged in\n")

            def wait(timeout):
                now[0] += timeout
                raise concurrent.futures.TimeoutError()

            return Mock(started=True, result=Mock(side_effect=wait))

        fake = Mock(returncode=1, stdout=io.BytesIO())
        fake.poll.return_value = 1
        fake.wait.return_value = 1
        with patch.object(access.subprocess, "Popen", return_value=fake), \
                patch.object(access, "background", side_effect=background), \
                patch.object(access.time, "monotonic", side_effect=lambda: now[0]):
            self.assertEqual(
                access.run(self.root, "codex", ("login", "status"), self.root, 2.0),
                (1, "Not logged in"))
        self.assertLessEqual(now[0], 0.1)

    def test_crlf_help_from_agy_is_still_advertised(self):
        fake = Mock(returncode=0, stdout=io.BytesIO(
            b"Usage of agy:\r\nAvailable subcommands:\r\n  login           Sign in to your account\r\n"))
        fake.wait.return_value = 0
        with patch.object(access.subprocess, "Popen", return_value=fake):
            text = access.run(self.root, "agy", ("--help",), self.root, time.monotonic()+2)[1]
        self.assertTrue(access.advertised(text, "agy", "login"))

    def test_plain_probe_output_skips_ansi_regex_substitution(self):
        substitutions = []
        real = access.re.sub

        def substitute(pattern, repl, string, count=0, flags=0):
            substitutions.append(pattern)
            return real(pattern, repl, string, count=count, flags=flags)

        with patch.object(access.re, "sub", side_effect=substitute), \
                patch.object(access.subprocess, "Popen",
                             side_effect=lambda *a, **kw: Mock(returncode=0, wait=Mock(return_value=0),
                                                               stdout=io.BytesIO(b"codex-cli 0.179.0\n"))):
            for _ in range(12):
                self.assertEqual(
                    access.run(self.root, "codex", ("--version",), self.root, time.monotonic() + 2),
                    (0, "codex-cli 0.179.0"),
                )
        self.assertEqual(len(substitutions), 0)
        colored = Mock(returncode=0, stdout=io.BytesIO(b"\x1b[32mLogged in using ChatGPT\x1b[0m\n"))
        colored.wait.return_value = 0
        with patch.object(access.subprocess, "Popen", return_value=colored):
            self.assertEqual(
                access.run(self.root, "codex", ("login", "status"), self.root, time.monotonic() + 2),
                (0, "Logged in using ChatGPT"),
            )

    def test_report_construction_os_errors_exit_with_an_output_error(self):
        source = Path(access.__file__).read_text()
        for target, name in ((access.time, "monotonic"), (access.json, "dumps")):
            with self.subTest(name=name):
                stdout, stderr = io.StringIO(), io.StringIO()
                with patch.object(sys, "argv", [access.__file__]), \
                        patch.object(sys, "stdout", stdout), \
                        patch.object(sys, "stderr", stderr), \
                        patch.dict(os.environ, PATH=str(self.root)), \
                        patch.object(target, name, side_effect=OSError(5, "Input/output error")) as failed:
                    with self.assertRaises(SystemExit) as ended:
                        exec(compile(source, access.__file__, "exec"),
                             {"__name__": "__main__"})
                failed.assert_called_once()
                self.assertEqual(ended.exception.code, 1)
                self.assertTrue(stdout.closed)
                self.assertEqual(stderr.getvalue(),
                                 "access.py could not write its report: Input/output error. "
                                 "Run it again with a writable output.\n")

    def test_a_closed_report_pipe_says_the_report_could_not_be_written(self):
        class Closed(io.StringIO):
            def flush(self):
                raise BrokenPipeError()

        stderr = io.StringIO()
        patches = (patch.object(sys, "argv", [access.__file__]),
                   patch.object(sys, "stdout", Closed()),
                   patch.object(sys, "stderr", stderr),
                   patch.dict(os.environ, PATH=str(self.root)))
        for item in patches:
            item.start()
            self.addCleanup(item.stop)
        source = Path(access.__file__).read_text()
        with self.assertRaises(SystemExit) as ended:
            exec(compile(source, access.__file__, "exec"),
                 {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 1)
        self.assertIn("could not write its report: standard output is closed",
                      stderr.getvalue())

    def test_a_full_disk_says_why_the_report_was_not_written_and_what_to_do(self):
        class Full(io.StringIO):
            def flush(self):
                raise OSError(28, "No space left on device")

        stderr = io.StringIO()
        patches = (patch.object(sys, "argv", [access.__file__]),
                   patch.object(sys, "stdout", Full()),
                   patch.object(sys, "stderr", stderr),
                   patch.dict(os.environ, PATH=str(self.root)))
        for item in patches:
            item.start()
            self.addCleanup(item.stop)
        source = Path(access.__file__).read_text()
        with self.assertRaises(SystemExit) as ended:
            exec(compile(source, access.__file__, "exec"),
                 {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 1)
        self.assertIn("could not write its report: No space left on device. Run it again",
                      stderr.getvalue())

    def test_an_os_error_without_errno_still_explains_why_writing_failed(self):
        class Broken(io.StringIO):
            def flush(self):
                raise OSError("write failed")

        stderr = io.StringIO()
        patches = (patch.object(sys, "argv", [access.__file__]),
                   patch.object(sys, "stdout", Broken()),
                   patch.object(sys, "stderr", stderr),
                   patch.dict(os.environ, PATH=str(self.root)))
        for item in patches:
            item.start()
            self.addCleanup(item.stop)
        source = Path(access.__file__).read_text()
        with self.assertRaises(SystemExit) as ended:
            exec(compile(source, access.__file__, "exec"),
                 {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 1)
        self.assertIn("could not write its report: write failed. Run it again",
                      stderr.getvalue())
        self.assertNotIn("None", stderr.getvalue())

    def test_an_already_closed_stdout_exits_with_an_output_error(self):
        stdout, stderr = io.StringIO(), io.StringIO()
        stdout.close()
        source = Path(access.__file__).read_text()
        with patch.object(sys, "argv", [access.__file__, "--help"]), \
                patch.object(sys, "stdout", stdout), \
                patch.object(sys, "stderr", stderr):
            with self.assertRaises(SystemExit) as ended:
                exec(compile(source, access.__file__, "exec"),
                     {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 1)
        self.assertIn("could not write its usage: standard output is closed",
                      stderr.getvalue())

    def test_a_stdout_closed_before_the_start_is_not_a_success(self):
        source = Path(access.__file__).read_text()
        for args, kind in (([], "report"), (["--help"], "usage")):
            with self.subTest(kind=kind):
                stderr = io.StringIO()
                with patch.object(sys, "argv", [access.__file__, *args]), \
                        patch.object(sys, "stdout", None), \
                        patch.object(sys, "stderr", stderr), \
                        patch.dict(os.environ, PATH=str(self.root)):
                    with self.assertRaises(SystemExit) as ended:
                        exec(compile(source, access.__file__, "exec"),
                             {"__name__": "__main__"})
                self.assertEqual(ended.exception.code, 1)
                self.assertIn(f"could not write its {kind}: standard output is closed",
                              stderr.getvalue())

    def test_a_closed_help_pipe_says_usage_could_not_be_written(self):
        class Closed(io.StringIO):
            def write(self, s):
                raise BrokenPipeError()

        stderr = io.StringIO()
        patches = (patch.object(sys, "argv", [access.__file__, "--help"]),
                   patch.object(sys, "stdout", Closed()),
                   patch.object(sys, "stderr", stderr))
        for item in patches:
            item.start()
            self.addCleanup(item.stop)
        source = Path(access.__file__).read_text()
        with self.assertRaises(SystemExit) as ended:
            exec(compile(source, access.__file__, "exec"),
                 {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 1)
        self.assertIn("could not write its usage: standard output is closed",
                      stderr.getvalue())

    def test_a_full_disk_says_why_usage_was_not_written_and_what_to_do(self):
        class Full(io.StringIO):
            def flush(self):
                raise OSError(28, "No space left on device")

        stderr = io.StringIO()
        patches = (patch.object(sys, "argv", [access.__file__, "--help"]),
                   patch.object(sys, "stdout", Full()),
                   patch.object(sys, "stderr", stderr))
        for item in patches:
            item.start()
            self.addCleanup(item.stop)
        source = Path(access.__file__).read_text()
        with self.assertRaises(SystemExit) as ended:
            exec(compile(source, access.__file__, "exec"),
                 {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 1)
        self.assertIn("could not write its usage: No space left on device. Run it again",
                      stderr.getvalue())

    def test_a_closed_pipe_on_both_streams_still_exits_with_status_one(self):
        class Closed(io.StringIO):
            def write(self, s):
                raise BrokenPipeError()

        patches = (patch.object(sys, "argv", [access.__file__, "--help"]),
                   patch.object(sys, "stdout", Closed()),
                   patch.object(sys, "stderr", Closed()))
        for item in patches:
            item.start()
            self.addCleanup(item.stop)
        source = Path(access.__file__).read_text()
        with self.assertRaises(SystemExit) as ended:
            exec(compile(source, access.__file__, "exec"),
                 {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 1)

    def test_a_truly_closed_stderr_still_exits_with_controlled_statuses(self):
        source = Path(access.__file__).read_text()
        for args, code in (([access.__file__, "--help"], 1), ([access.__file__, "PRIVATE"], 2)):
            with self.subTest(args=args):
                stdout, stderr = io.StringIO(), io.StringIO()
                stdout.close()
                stderr.close()
                with patch.object(sys, "argv", args), \
                        patch.object(sys, "stdout", stdout), \
                        patch.object(sys, "stderr", stderr):
                    with self.assertRaises(SystemExit) as ended:
                        exec(compile(source, access.__file__, "exec"),
                             {"__name__": "__main__"})
                self.assertEqual(ended.exception.code, code)

    def test_invalid_arguments_with_a_closed_stderr_still_exit_with_status_two(self):
        class Closed(io.StringIO):
            def write(self, s):
                raise BrokenPipeError()

        patches = (patch.object(sys, "argv", [access.__file__, "PRIVATE"]),
                   patch.object(sys, "stderr", Closed()))
        for item in patches:
            item.start()
            self.addCleanup(item.stop)
        source = Path(access.__file__).read_text()
        with self.assertRaises(SystemExit) as ended:
            exec(compile(source, access.__file__, "exec"),
                 {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 2)

    def test_invalid_arguments_with_a_full_stderr_still_exit_with_status_two(self):
        class Full(io.StringIO):
            def write(self, s):
                raise OSError(28, "No space left on device")

        with patch.object(sys, "argv", [access.__file__, "PRIVATE"]), \
                patch.object(sys, "stderr", Full()):
            source = Path(access.__file__).read_text()
            with self.assertRaises(SystemExit) as ended:
                exec(compile(source, access.__file__, "exec"),
                     {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 2)

    def test_a_stderr_closed_before_the_start_keeps_errors_out_of_stdout(self):
        source = Path(access.__file__).read_text()
        stdout = io.StringIO()
        with patch.object(sys, "argv", [access.__file__, "PRIVATE"]), \
                patch.object(sys, "stdout", stdout), \
                patch.object(sys, "stderr", None):
            with self.assertRaises(SystemExit) as ended:
                exec(compile(source, access.__file__, "exec"),
                     {"__name__": "__main__"})
            if sys.stderr:
                sys.stderr.close()
        self.assertEqual(ended.exception.code, 2)
        self.assertEqual(stdout.getvalue(), "")

    def test_an_interrupted_report_says_it_was_not_written(self):
        source = Path(access.__file__).read_text()
        stdout, stderr = io.StringIO(), io.StringIO()
        with patch.object(sys, "argv", [access.__file__]), \
                patch.object(sys, "stdout", stdout), \
                patch.object(sys, "stderr", stderr), \
                patch.dict(os.environ, PATH=str(self.root)), \
                patch.object(access.time, "monotonic", side_effect=KeyboardInterrupt):
            with self.assertRaises(SystemExit) as ended:
                exec(compile(source, access.__file__, "exec"),
                     {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 130)
        self.assertEqual(stdout.getvalue(), "")
        self.assertEqual(stderr.getvalue(), "access.py was interrupted before it wrote its report. Run it again.\n")

    def test_an_interrupt_during_the_write_does_not_say_nothing_was_written(self):
        class Interrupted(io.StringIO):
            def flush(self):
                raise KeyboardInterrupt()

        source = Path(access.__file__).read_text()
        stdout, stderr = Interrupted(), io.StringIO()
        with patch.object(sys, "argv", [access.__file__]), \
                patch.object(sys, "stdout", stdout), \
                patch.object(sys, "stderr", stderr), \
                patch.dict(os.environ, PATH=str(self.root)):
            with self.assertRaises(SystemExit) as ended:
                exec(compile(source, access.__file__, "exec"),
                     {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 130)
        self.assertIn('"providers"', stdout.getvalue())
        self.assertEqual(stderr.getvalue(), "access.py was interrupted while writing its report. Run it again.\n")

    def test_extra_arguments_explain_how_to_get_the_report(self):
        proc = subprocess.run([sys.executable, "-I", "-S", access.__file__, "PRIVATE"],
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=16)
        self.assertEqual(proc.returncode, 2)
        self.assertEqual(proc.stdout, b"")
        self.assertIn(b"No programs were checked", proc.stderr)
        self.assertIn(b"start with a lowercase letter", proc.stderr)
        self.assertIn(b"only lowercase letters, digits or hyphens, up to 32 characters", proc.stderr)
        self.assertIn(b"takes names of programs", proc.stderr)
        for name in access.COMMANDS:
            self.assertIn(name.encode("ascii"), proc.stderr)
        self.assertIn(b"none to check all", proc.stderr)
        self.assertNotIn(b"PRIVATE", proc.stderr)

    def test_invalid_names_are_reported_by_position(self):
        proc = subprocess.run([sys.executable, "-I", "-S", access.__file__, "codex", "PRIVATE", "claude", "-x"],
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=16)
        self.assertEqual(proc.returncode, 2)
        self.assertEqual(proc.stdout, b"")
        self.assertIn(b"not a valid name in argument 2, 4. Correct it and run access.py again.", proc.stderr)
        self.assertNotIn(b"PRIVATE", proc.stderr)

    def test_help_flag_prints_usage_and_exits_cleanly(self):
        for flag in ("-h", "--help"):
            proc = subprocess.run([sys.executable, "-I", "-S", access.__file__, flag],
                                  stdin=subprocess.DEVNULL, capture_output=True, timeout=16)
            self.assertEqual(proc.returncode, 0)
            self.assertEqual(proc.stderr, b"")
            self.assertIn(b"takes names of programs", proc.stdout)
            self.assertIn(b"A missing state means the program was not found on PATH.", proc.stdout)
            self.assertIn(b"Install its CLI or add it to PATH, then run access.py again.", proc.stdout)
            self.assertIn(b"PATH folders that are relative, start with ~ or, on Windows, are on a network share "
                          b"are skipped. Use the full path of a local folder.", proc.stdout)
            self.assertIn(b"A signed_out state means the program reported no sign-in.", proc.stdout)
            self.assertIn(b"Run the program's sign-in command, then run access.py again.", proc.stdout)
            self.assertIn(b"For Claude, ends_at is the renewal time in Unix seconds, "
                          b"three days before sign-in expires. Sign in again before that time.", proc.stdout)
            self.assertIn(b"Probes ignore API keys and profile overrides from the environment.", proc.stdout)
            self.assertIn(b"Sign in to the CLI's default profile, then run access.py again.", proc.stdout)
            self.assertIn(b"Over SSH a keychain can be locked, so agy can report signed_out", proc.stdout)
            self.assertIn(b"Sign in and run access.py at the computer itself.", proc.stdout)
            self.assertIn(b"An unknown state means sign-in could not be verified.", proc.stdout)
            self.assertIn(b"On Windows, .cmd and .bat shims are not used.", proc.stdout)
            self.assertIn(b"Install a native executable or put it first on PATH.", proc.stdout)
            self.assertIn(b"Unsupported evidence means access.py cannot verify that program as installed. "
                          b"Use a listed program with a compatible CLI or extend access.py before relying on it.", proc.stdout)
            self.assertIn(b"An unknown state means sign-in could not be verified. "
                          b"Run the program's own sign-in status command to diagnose it.", proc.stdout)
            self.assertNotIn(b"Otherwise, run the program's own sign-in status command", proc.stdout)
            for tool, args in STATUS.items():
                self.assertIn((tool + " " + " ".join(args)).encode("ascii"), proc.stdout)
            for name in access.COMMANDS:
                self.assertIn(name.encode("ascii"), proc.stdout)

    @unittest.skipIf(access.WINDOWS, "POSIX fake executable")
    def test_stdin_reader_runs_synthetic_commands_and_never_forwards_identity_or_rows(self):
        together.outside(self, "Another one")
        for tool, version in VERSIONS.items():
            group = STATUS[tool][0]
            if tool == "grok":
                self.stub(tool).write_text(f"""#!/bin/sh
if [ "$1" = --version ]; then echo '{version}'
elif [ "$1" = --help ]; then printf 'Usage: grok\\nCommands:\\n  models  List\\n'
elif [ "$1" = models ] && [ "$2" = --help ]; then printf 'List\\n\\nUsage: grok models [OPTIONS]\\n'
elif [ "$1" = models ] && [ "$#" = 1 ]; then echo 'You are not authenticated.'
else exit 5; fi
""")
                continue
            if tool == "agy":
                self.stub(tool).write_text(f"""#!/bin/sh
if [ "$1" = --version ]; then echo '{version}'
elif [ "$1" = --help ]; then printf 'Usage of agy:\\nAvailable subcommands:\\n  login  Sign in\\n' >&2
elif [ "$1" = login ] && [ "$2" = --help ]; then printf 'Usage: agy login [flags]\\nFlags:\\n  --status  Check\\n' >&2
elif [ "$1" = login ] && [ "$2" = --status ] && [ "$#" = 2 ]; then echo 'Signed in as PRIVATE'
else exit 5; fi
""")
                continue
            script = f"""#!/bin/sh
if [ "$1" = --version ]; then echo '{version}'
elif [ "$1" = --help ]; then printf 'Usage: {tool}\\nCommands:\\n  {group}  command\\n'
elif [ "$1" = {group} ] && [ "$2" = --help ]; then printf 'Usage: {tool} {group}\\nCommands:\\n  status  report\\n'
elif [ "$1" = {group} ] && [ "$2" = status ] && [ "$#" = 2 ]; then
"""
            script += {
                "codex": "  echo 'Logged in using PRIVATE_ACCOUNT' >&2\n",
                "claude": "  echo '{\"loggedIn\":true,\"email\":\"PRIVATE_EMAIL\"}'\n",
                "devin": "  echo 'Not logged in.'\n",
            }[tool]
            self.stub(tool).write_text(script + "else exit 5; fi\n")
        proc = subprocess.run([sys.executable, "-I", "-S", "-"], cwd=self.root,
                              input=Path(access.__file__).read_bytes(), capture_output=True,
                              env={"HOME": str(self.root), "PATH": str(self.root)}, timeout=16)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stderr, b"")
        self.assertNotIn(b"PRIVATE", proc.stdout)
        self.assertLess(len(proc.stdout), 2048)
        self.assertEqual(json.loads(proc.stdout)["providers"], {
            **dict.fromkeys(access.COMMANDS, MISSING),
            **{tool: told(tool, OUT if tool in ("devin", "grok") else IN) for tool in VERSIONS}
        })
