"""Offline sign-in fixtures. No real provider, profile or credential access."""

import concurrent.futures
import importlib.util
import io
import json
import os
from pathlib import Path, PureWindowsPath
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

    def test_a_sign_in_tells_from_when_on_it_can_end(self):
        said = '{"loggedIn":true,"loginExpiresAt":%s}'
        # The maker asks for a new one three days before the last moment.
        for stamp in ('"2027-01-07T13:58:05.095Z"', '"2027-01-07T13:58:05.095123456Z"', '"2027-01-07T13:58:05Z"'):
            self.assertEqual(access.classify("claude", 0, said % stamp), {**IN, "ends_at": 1799071085})
        for unknown in ("null", '"soon"', "7", '"2027-01-07"'):
            self.assertEqual(access.classify("claude", 0, said % unknown), IN)

    def test_claude_checks_the_login_method_when_present(self):
        def classify(method):
            text = json.dumps({"loggedIn": True, "authMethod": method})
            return access.classify("claude", 0, text)

        self.assertEqual(classify("PRIVATE"), IN)
        for method in (None, False, 1, [], {}, "", " \t", ".", " NONE ", "PRIVATE\nPRIVATE"):
            with self.assertRaises(access.Unavailable):
                classify(method)

    def test_sign_in_details_reject_nul_characters(self):
        for tool, text in [
            ("codex", "Logged in using \x00"),
            ("agy", "Signed in as \x00"),
            ("claude", r'{"loggedIn":true,"authMethod":"none\u0000"}'),
            ("devin", "Logged in as PRIVATE\x00"),
            ("grok", "You are logged in with PRIVATE\x00."),
        ]:
            with self.assertRaises(access.Unavailable):
                access.classify(tool, 0, text)

    def test_sign_in_details_reject_terminal_escapes(self):
        for clear in ("\x1b[2K", "\x9b2K", "\x9d0;PRIVATE\x07",
                      "\x90PRIVATE\x9c"):
            for tool, text in [
                ("codex", f"Logged in using {clear}"),
                ("agy", f"Signed in as {clear}"),
                ("claude", json.dumps({"loggedIn": True, "authMethod": clear})),
                ("devin", f"Logged in as {clear}"),
                ("grok", f"You are logged in with {clear}."),
            ]:
                with self.assertRaises(access.Unavailable):
                    access.classify(tool, 0, text)

    def test_sign_in_details_reject_conflicting_status_or_credential_errors(self):
        for tool, text in [
            ("codex", "Logged in using PRIVATE token expired"),
            ("agy", "Signed in as PRIVATE error signed out"),
            ("claude", json.dumps({"loggedIn": True, "authMethod": "token expired"})),
            ("devin", "Logged in as PRIVATE signed out"),
            ("grok", "You are logged in with PRIVATE token expired."),
        ]:
            with self.assertRaises(access.Unavailable):
                access.classify(tool, 0, text)

    def test_sign_in_details_cannot_be_blank(self):
        for tool, text in [
            ("codex", "Logged in using  "),
            ("agy", "Signed in as \t"),
            ("devin", "Logged in as ."),
            ("grok", "You are logged in with  .\r\nDefault model: PRIVATE"),
        ]:
            with self.assertRaises(access.Unavailable):
                access.classify(tool, 0, text)

    def test_sign_out_rejects_wrapped_keychain_errors(self):
        for tool, status in (("devin", "Not logged in."), ("grok", "You are not authenticated.")):
            for error in ("Could\n  not read keychain", "Unable\tto read keychain",
                          "Keychain lookup timed\n  out", "Operation not  permitted"):
                with self.assertRaises(access.Unavailable):
                    access.classify(tool, 0, f"{status}\n{error}")

    def test_sign_out_rejects_keychain_interaction_that_is_not_allowed(self):
        warning = "WARNING: user interaction is not allowed, could not create PATH entries"
        for code, status in ((1, "Not logged in"), (0, "Logged in using ChatGPT")):
            with self.assertRaises(access.Unavailable):
                access.classify("codex", code, f"{warning}\n{status}")
        for tool, status in (("devin", "Not logged in."), ("grok", "You are not authenticated.")):
            with self.assertRaises(access.Unavailable):
                access.classify(tool, 0, f"{status}\nUser interaction is not allowed")

    def test_ambiguous_malformed_or_unsuccessful_status_never_claims_a_sign_in(self):
        for tool, code, text in [
            ("codex", 0, "Not logged in"), ("codex", 1, "Logged in using ChatGPT"),
            ("agy", 0, "Error: not signed in; run 'agy login' to sign in"),
            ("agy", 1, "Signed in as PRIVATE"),
            ("agy", 1, "Error: could not verify credentials: network unavailable"),
            ("agy", 0, "Signed in as PRIVATE\nError: not signed in"),
            ("agy", 0, "Signed in as "),
            ("codex", 1, "Not logged in\nLogged in using ChatGPT"),
            ("codex", 1, "WARNING: keychain locked\nNot logged in"),
            ("codex", 0, "Logged in using ChatGPT\nNot logged in"),
            ("claude", 0, '{"loggedIn":1}'), ("claude", 1, '{"loggedIn":true}'),
            ("claude", 0, '{"loggedIn":true,"loggedIn":false}'),
            ("claude", 0, '{"loggedIn":true,"authMethod":"none"}'),
            ("claude", 0, '{"loggedIn":true,"extra":NaN}'), ("claude", 1, "PRIVATE"),
            ("devin", 0, "Not logged in.\nLogged in as PRIVATE"),
            ("devin", 0, "Not logged in.\nLogged\tin as PRIVATE"),
            ("devin", 0, "Logged in as PRIVATE\nSigned\n  out."),
            ("devin", 0, "Logged in as PRIVATE\nNot logged in."),
            ("devin", 0, "Logged in as PRIVATE\nLogged out."),
            ("devin", 0, "Logged in as PRIVATE\nSigned out."),
            ("devin", 0, "Not logged in.\nNetwork unavailable"),
            ("devin", 0, "Not logged in.\nFailed to read keychain"),
            ("devin", 0, "Not logged in.\nKeychain: Operation not permitted"),
            ("devin", 0, "Not logged in.\nFailed to fetch from server: Connection failed"),
            ("devin", 0, "Logged in (via Devin).\nToken expired"),
            ("devin", 0, "Logged in (via Devin).\nFailed to fetch from server: Invalid token"),
            ("devin", 0, "Warning: could not open log file PRIVATE: Operation not permitted (os error 1)."
             " Token expired\nLogged in (via Devin)."),
            ("devin", 0, "Authentication failed"), ("devin", 1, "Logged in"),
            ("devin", 0, "Logged in"),
            ("devin", 0, "Logged in."),
            ("devin", 0, "Authenticated"),
            ("devin", 0, "Authenticated."),
            ("devin", 2, "Not logged in."), ("devin", 0, ""),
            ("grok", 1, "You are logged in with PRIVATE."), ("grok", 0, "Default model: PRIVATE"),
            ("grok", 0, "You are not authenticated.\nYou are logged in with PRIVATE."),
            ("grok", 0, "2026-12-23T02:41:31Z ERROR name=PRIVATE\nYou are not authenticated."),
            ("grok", 0, "Could not read keychain\nYou are not authenticated."),
            ("grok", 0, "You are not authenticated.\nUnable to read keychain"),
            ("grok", 0, "Keychain lookup timed out\nYou are not authenticated."),
            ("grok", 0, "Keychain locked\nYou are not authenticated."),
            ("grok", 0, "Keychain unavailable\nYou are not authenticated."),
            ("grok", 0, "You are not authenticated.\nKeychain lookup timeout"),
            ("grok", 0, "You are not authenticated.\nPermission denied"),
            ("grok", 0, "Keychain: Operation not permitted\nYou are not authenticated."),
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
            if last[1:]:
                results[2] = (0, sub_help.replace(group, group.upper()))
                with patch.object(access, "run", side_effect=results) as run:
                    self.assertEqual(access.inspect(tool, 100), UNSUPPORTED)
                    self.assertEqual([call.args[2] for call in run.call_args_list], calls[:3])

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

    def test_an_indented_heading_ends_the_command_list(self):
        for line, expected in (("help  Show help for:", True), ("Examples:", False), ("More examples:", False)):
            text = f"Usage: grok\nCommands:\n  {line}\n    models  List models"
            self.assertEqual(access.advertised(text, "grok", "models"), expected)

    def test_advertised_flags_belong_to_their_own_usage(self):
        login = "Usage: agy login [flags]\nFlags:\n  --no-browser   Sign in"
        other = "Usage: agy update [flags]\nFlags:\n  --status   Check"
        for text in (login + "\n" + other, other + "\n" + login):
            self.assertFalse(access.advertised(text, "agy login", "--status"))
            self.assertTrue(access.advertised(text, "agy login", "--no-browser"))

    def test_advertised_matches_command_names_literally(self):
        text = "Usage: codex [OPTIONS]\nCommands:\n  login  Sign in"
        self.assertFalse(access.advertised(text, "codex", "log.n"))
        self.assertFalse(access.advertised(text, "codex", ".*"))
        self.assertFalse(access.advertised(text.replace("login", "Login"), "codex", "login"))

    def test_grok_status_scans_a_model_list_in_one_pass(self):
        lines = ["You are not authenticated.",
                 *[f"Model {i}: PRIVATE" for i in range(40)]]
        scans = []
        real = access.re.finditer

        def finditer(pattern, string, flags=0):
            scans.append(pattern)
            return real(pattern, string, flags=flags)

        text = "\n".join(lines)
        with patch.object(access.re, "finditer", side_effect=finditer):
            with self.assertRaises(access.Unavailable):
                access.classify("grok", 1, text)
            self.assertEqual(len(scans), 0)
            self.assertEqual(access.classify("grok", 0, text), OUT)
        self.assertEqual(len(scans), 1)

    def test_grok_stops_scanning_when_the_status_is_ambiguous(self):
        status, error = "You are not authenticated.", "Keychain locked"
        matches = []
        real = access.re.finditer

        def finditer(pattern, string, flags=0):
            for found in real(pattern, string, flags=flags):
                matches.append(found)
                yield found

        for first, second in ((status, status), (status, error), (error, status)):
            matches.clear()
            text = "\n".join([first, second] + [error] * 40)
            with patch.object(access.re, "finditer", side_effect=finditer):
                with self.assertRaises(access.Unavailable):
                    access.classify("grok", 0, text)
            self.assertEqual(len(matches), 2)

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

    def test_devin_sign_out_checks_extra_lines_once(self):
        lines = ["Not logged in.", *[f"  Detail {i}: ok" for i in range(40)], "Failed to read keychain"]
        with patch.object(access.re, "search", wraps=access.re.search) as search:
            with self.assertRaises(access.Unavailable):
                access.classify("devin", 0, "\n".join(lines))
        search.assert_called_once()

    def test_devin_status_accepts_bare_carriage_returns(self):
        text = "Logged in (via Devin).\r Detail: ok"
        self.assertEqual(access.classify("devin", 0, text), IN)
        self.assertEqual(access.classify("devin", 1, "Not logged in.\r Detail: ok"), OUT)
        with self.assertRaises(access.Unavailable):
            access.classify("devin", 0, text + "\rToken expired")

    def test_devin_status_keeps_extra_lines_as_one_string(self):
        details = [f"  Detail {i}: ok" for i in range(40)]
        pieces = []

        class Text(str):
            def splitlines(self):
                lines = super().splitlines()
                pieces.extend(lines[1:])
                return lines

            def partition(self, separator):
                parts = super().partition(separator)
                if separator == "\n" and parts[1]:
                    pieces.append(parts[2])
                return parts

        real = access.re.sub

        def substitute(pattern, repl, string, count=0, flags=0):
            return Text(real(pattern, repl, string, count=count, flags=flags))

        text = "\n".join(["Logged in (via Devin).", *details])
        with patch.object(access.re, "sub", side_effect=substitute):
            self.assertEqual(access.classify("devin", 0, text), IN)
        self.assertEqual(len(pieces), 1)
        self.assertEqual(pieces[0], "\n".join(details))

    def test_devin_log_warnings_cannot_hide_credential_errors(self):
        for hidden in ("Failed to read keychain", "Token expired", "keychain locked"):
            warning = (f"Warning: could not open log file PRIVATE: {hidden}: "
                       "Operation not permitted (os error 1).")
            for status in ("Logged in (via Devin).", "Not logged in."):
                with self.assertRaises(access.Unavailable):
                    access.classify("devin", 0, status + "\n" + warning)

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

    def test_codex_status_accepts_crlf_and_trailing_newlines(self):
        warning = "WARNING: proceeding, could not create PATH PRIVATE"
        for code, text, expected in [
            (0, "Logged in using ChatGPT\n", IN),
            (0, f"{warning}\r\nLogged in using ChatGPT\r\n", IN),
            (1, f"{warning}\r\nNot logged in\r\n", OUT),
        ]:
            self.assertEqual(access.classify("codex", code, text), expected)

    def test_codex_path_warnings_cannot_hide_credential_errors(self):
        # An error before the PATH notice makes that line no warning.
        for warning in ("WARNING: Failed to read keychain, could not create PATH entries",
                        "WARNING: Token expired; could not create PATH entries",
                        "WARNING: keychain locked, could not create PATH entries",
                        "WARNING: could not read keychain, could not create PATH entries",
                        "WARNING: keychain unavailable, could not create PATH entries",
                        "WARNING: keychain lookup timeout, could not create PATH entries",
                        "WARNING: unable to verify credentials, could not create PATH entries"): 
            for code, status in ((1, "Not logged in"), (0, "Logged in using ChatGPT")):
                with self.assertRaises(access.Unavailable):
                    access.classify("codex", code, f"{warning}\n{status}")
        # The notice's own reason can be an operating system error.
        for reason in ("entries: Permission denied (os error 13)", "PRIVATE/bin: Operation not permitted (os error 1)"):
            warning = f"WARNING: proceeding, could not create PATH {reason}"
            self.assertEqual(access.classify("codex", 1, warning + "\nNot logged in"), OUT)
            self.assertEqual(access.classify("codex", 0, warning + "\nLogged in using ChatGPT"), IN)

    def test_run_keeps_leading_blank_lines_invalid(self):
        fake = Mock(returncode=0, stdout=io.BytesIO(b"\nNot logged in\n"))
        fake.wait.return_value = 1
        with patch.object(access.subprocess, "Popen", return_value=fake):
            self.assertEqual(access.run(self.root, "codex", ("login", "status"), self.root, time.monotonic()+2),
                             (1, "\nNot logged in"))
        with self.assertRaises(access.Unavailable):
            access.classify("codex", 1, "\nNot logged in")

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

    def test_grok_status_skips_a_help_probe_with_no_extra_argument(self):
        self.stub("grok")
        steps = [(0, VERSIONS["grok"]),
                 (0, "Usage: grok\nCommands:\n  models  List models"),
                 (0, "You are logged in with PRIVATE.")]
        with patch.object(access, "run", side_effect=steps) as run:
            self.assertEqual(access.inspect("grok", 100), told("grok", IN))
        self.assertEqual([call.args[2] for call in run.call_args_list],
                         [("--version",), ("--help",), ("models",)])

    @unittest.skipIf(access.WINDOWS, "the tool here is a shell script")
    def test_a_second_account_is_asked_in_its_own_folder(self):
        self.stub("grok").write_text(
            '#!/bin/sh\ncase "$*" in\n'
            "  --version) echo 'grok 1.0.116 (d45bc0d81417) [stable]';;\n"
            "  --help) printf 'Usage: grok\\nCommands:\\n  models  List\\n'; [ -z \"$GROK_HOME\" ];;\n"
            '  models) [ -e "${GROK_HOME:-$HOME/.grok}/in" ] && echo "You are logged in with grok.com." '
            '|| echo "You are not authenticated.";;\nesac\n')
        for first, second in ((".grok", "work"), ("work", ".grok")):
            with self.subTest(first=first), tempfile.TemporaryDirectory(dir=self.root) as home:
                home = Path(home)
                for name in (".grok", "work"):
                    (home / name).mkdir()
                (home / first / "in").touch()
                with patch.dict(os.environ, HOME=str(home), GROK_HOME=str(home / "work")), \
                        patch.object(access, "SEARCH", (self.root, Path("/usr/bin"), Path("/bin"))), \
                        patch.object(access, "MAC", False):
                    said = access.observe(["grok", "grok+GROK_HOME"])["providers"]
                usual, own = (IN, OUT) if first == ".grok" else (OUT, IN)
                self.assertEqual(said, {"grok": told("grok", usual), "grok+GROK_HOME": told("grok", own)})

    def test_second_accounts_without_settings_skip_the_probe(self):
        with patch.dict(os.environ), patch.object(access, "inspect", return_value=IN) as inspect:
            for name, (_, folder) in access.SECOND.items():
                os.environ.pop(folder, None)
                self.assertEqual(access.observe([name])["providers"], {name: UNKNOWN})
                os.environ[folder] = ""
                self.assertEqual(access.observe([name])["providers"], {name: UNKNOWN})
            inspect.assert_not_called()

    def test_second_account_folders_must_be_local_absolute_paths(self):
        with patch.object(access.PATH_LISTINGS, "own", "GROK_HOME", create=True):
            with patch.dict(os.environ, GROK_HOME="relative"):
                with self.assertRaises(access.Unavailable):
                    access.environment(self.root, True)
            local = PureWindowsPath(r"C:\Users\operator")

            def resolve(path):
                return r"\\server\share\work" if path == r"C:\link" else path

            with patch.object(access, "WINDOWS", True), patch.object(access, "Path", PureWindowsPath), \
                    patch.object(PureWindowsPath, "home", return_value=local, create=True), \
                    patch.object(os.path, "realpath", resolve):
                for bad in ("relative", r"\\server\share\work", "C:relative", r"C:\link"):
                    with patch.dict(os.environ, GROK_HOME=bad, clear=True):
                        with self.assertRaises(access.Unavailable):
                            access.environment(local, True)
                with patch.dict(os.environ, GROK_HOME=r"C:\work", clear=True):
                    self.assertEqual(access.environment(local, True)["GROK_HOME"], r"C:\work")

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

    def test_observe_checks_agy_installed_as_antigravity(self):
        steps = [(0, VERSIONS["agy"]),
                 (0, "Usage of antigravity:\nAvailable subcommands:\n  login  Sign in"),
                 (0, "Usage: antigravity login [flags]\nFlags:\n  --status  Check"),
                 (0, "Signed in as PRIVATE")]
        for windows in (False, True):
            with patch.object(access, "WINDOWS", windows), \
                    patch.object(access, "run", side_effect=steps) as run:
                exe = self.stub("antigravity")
                report = access.observe(["agy"])
            self.assertEqual(report["providers"], {"agy": told("agy", IN)})
            self.assertEqual(run.call_args.args[:3], (exe, "agy", STATUS["agy"]))

    def test_agy_output_is_never_rewritten_before_validation(self):
        rewrites = []

        class Output(str):
            def replace(self, old, new, count=-1):
                rewrites.append((old, new))
                return super().replace(old, new, count)

        self.stub("agy")
        steps = [(0, Output(VERSIONS["agy"])),
                 (0, Output("Usage of antigravity:\nAvailable subcommands:\n  login  Sign in")),
                 (0, Output("Usage: antigravity login [flags]\nFlags:\n  --status  Check")),
                 (0, Output("Signed in as PRIVATE"))]
        with patch.object(access, "run", side_effect=steps):
            self.assertEqual(access.inspect("agy", 100), told("agy", IN))
        self.assertEqual(rewrites, [])

    def test_antigravity_fallback_uses_one_path_pass(self):
        for windows in (False, True):
            kind = "windows" if windows else "posix"
            folders = [self.root / f"{kind}-folder{i}" for i in range(10)]
            for folder in folders:
                folder.mkdir()
            program = "antigravity.exe" if windows else "antigravity"
            exe = folders[0] / program
            exe.touch()
            exe.chmod(0o700)
            lookups = []
            with patch.object(access, "WINDOWS", windows), patch.object(access, "SEARCH", tuple(folders)):
                entries = access.path_listings(["agy"])

                def listed(parent):
                    lookups.append(parent)
                    return entries(parent)

                with patch.object(access.PATH_LISTINGS, "current", listed, create=True):
                    self.assertEqual(access.executable("agy"), exe)
            self.assertEqual(lookups, folders)

    def test_agy_wins_over_antigravity_earlier_on_path(self):
        later = self.root / "later"
        later.mkdir()
        for windows in (False, True):
            with patch.object(access, "WINDOWS", windows), patch.object(access, "SEARCH", (self.root, later)):
                fallback = self.stub("antigravity")
                agy = self.stub("later/agy")
                if windows:
                    (self.root / "antigravity.cmd").touch()
                self.assertEqual(access.executable("agy"), agy)
                if windows:
                    (self.root / "agy.cmd").touch()
                    self.assertEqual(access.executable("agy"), fallback)

    def test_antigravity_only_uses_an_advertised_status_flag(self):
        exe = self.stub("agy")
        root = "Usage of agy:\nAvailable subcommands:\n  login   Sign in"
        for wrong in ("Examples:\n  --status   Check", "Flags:\n  --status-remote   Check",
                      "Commands:\n  status    Login", "Flags:\n  --no-browser   Sign in",
                      "Flags:\n  --Status   Check"):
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

    def test_help_and_version_probes_validate_each_folder_once(self):
        folders = [self.root / f"probe{i}" for i in range(12)]
        with patch.object(Path, "is_absolute", autospec=True, side_effect=Path.is_absolute) as absolute:
            for folder in folders:
                self.assertEqual(access.environment(folder, False)["HOME"], str(folder))
        self.assertEqual(absolute.call_count, len(folders))

    def test_status_environment_rejects_a_relative_working_folder(self):
        with self.assertRaises(access.Unavailable):
            access.environment(Path("relative"), True)

    def test_windows_executables_cannot_resolve_to_network_shares(self):
        with patch.object(access, "WINDOWS", True):
            exe = self.stub("codex")
            self.assertEqual(access.executable("codex"), exe)
            share = r"\\server\share\codex.exe"
            with patch.object(os.path, "realpath", return_value=share):
                with self.assertRaises(access.Unavailable):
                    access.executable("codex")

    @unittest.skipIf(access.WINDOWS, "POSIX symlink")
    def test_windows_directory_links_to_network_shares_block_the_alias(self):
        first, later, target = self.root / "first", self.root / "later", self.root / "target"
        for folder in (first, later, target):
            folder.mkdir()
        link = first / "codex.exe"
        link.symlink_to(target, target_is_directory=True)
        exe = later / "codex.exe"
        exe.touch()
        exe.chmod(0o700)

        def resolve(path):
            return r"\\server\share\codex.exe" if path == str(link) else path

        with patch.object(access, "WINDOWS", True), patch.object(access, "SEARCH", (first, later)):
            with patch.object(os.path, "realpath", resolve), self.assertRaises(access.Unavailable):
                access.executable("codex")

    def test_windows_path_search_skips_realpath_for_missing_executables(self):
        folders = [self.root / f"folder{i}" for i in range(10)]
        for folder in folders:
            folder.mkdir()
        exe = folders[-1] / "codex.exe"
        exe.touch()
        exe.chmod(0o700)
        with patch.object(access, "WINDOWS", True), patch.object(access, "SEARCH", tuple(folders)), \
                patch.object(os.path, "realpath", wraps=os.path.realpath) as realpath:
            self.assertEqual(access.executable("codex"), exe)
        realpath.assert_called_once_with(str(exe))

    def test_windows_probes_reject_unc_profiles_and_temp_folders(self):
        local = PureWindowsPath(r"C:\Users\operator")
        share = PureWindowsPath(r"\\server\share\operator")
        with patch.object(access, "WINDOWS", True), patch.dict(os.environ, clear=True):
            for folder, home in ((local, share), (share, local)):
                with patch.object(Path, "home", return_value=home), self.assertRaises(access.Unavailable):
                    access.environment(folder, True)

    def test_windows_environment_rejects_relative_or_unc_system_folders(self):
        def resolve(path):
            return r"\\server\share" if path == r"C:\link" else path

        with patch.object(access, "WINDOWS", True), patch.object(os.path, "realpath", resolve):
            with patch.object(Path, "home", return_value=PureWindowsPath(r"C:\link")), \
                    patch.dict(os.environ, clear=True), self.assertRaises(access.Unavailable):
                access.environment(self.root, True)
            for key in ("SystemRoot", "APPDATA", "LOCALAPPDATA"): 
                for bad in ("relative", r"\\server\share", "C:relative", r"C:\link"): 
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

    def test_executable_rejects_paths_outside_search_directories(self):
        outside = self.root.parent / "outside-probe"
        with patch.object(os.path, "isfile", return_value=True) as is_file:
            for bad in (str(outside), "../codex", "sub/codex", ""):
                with self.assertRaises(access.Unavailable):
                    access.executable(bad)
            self.assertEqual(access.observe([str(outside)])["providers"], {str(outside): UNKNOWN})
            is_file.assert_not_called()

    def test_path_search_skips_missing_folders_and_plain_files(self):
        search = [self.root / f"entry{i}" for i in range(10)] + [self.root]
        errors = [FileNotFoundError, NotADirectoryError] * 5 + [PermissionError]
        for windows in (False, True):
            with patch.object(access, "WINDOWS", windows), patch.object(access, "SEARCH", search), \
                    patch.object(access.PATH_LISTINGS, "current", access.path_listings(["codex"]), create=True), \
                    patch.object(os, "scandir", side_effect=errors), \
                    patch.object(os.path, "isfile", wraps=os.path.isfile) as is_file:
                exe = self.stub("codex")
                self.assertEqual(access.executable("codex"), exe)
            is_file.assert_called_once_with(exe)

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

    def test_observe_keeps_only_requested_programs_in_path_listings(self):
        files = ["Goose", "Goose.EXE", "Goose.CMD", "Goose.BAT", *[f"other{i}" for i in range(96)]]
        kept = []
        real = access.inspect

        def inspect(tool, deadline):
            row = real(tool, deadline)
            kept.append(access.PATH_LISTINGS.current(self.root))
            return row

        for windows in (False, True):
            with patch.object(access, "WINDOWS", windows), \
                    patch.object(os, "scandir") as scan, \
                    patch.object(access, "inspect", side_effect=inspect):
                scan.return_value.__enter__.return_value = map(Path, files)
                self.stub("goose")
                report = access.observe(["goose"])
            self.assertEqual(report["providers"], {"goose": UNSUPPORTED})
        self.assertEqual([len(entries) for entries in kept], [1, 3])
        self.assertEqual(kept, [{"goose"}, {"goose.exe", "goose.cmd", "goose.bat"}])

    def test_path_listing_stops_after_finding_all_requested_programs(self):
        files = ["Codex", "Claude", *[f"other{i}" for i in range(98)]]
        seen = []

        def names():
            for name in files:
                seen.append(name)
                yield name

        with patch.object(access, "WINDOWS", False), \
                patch.object(os, "listdir", side_effect=lambda parent: list(names())), \
                patch.object(os, "scandir") as scan:
            scan.return_value.__enter__.return_value = map(Path, names())
            entries = access.path_listings(["codex", "claude"])
            self.assertEqual(entries(self.root), {"codex", "claude"})
        self.assertEqual(len(seen), 2)

    def test_large_path_listings_fall_back_to_direct_file_checks(self):
        program = "codex.exe" if access.WINDOWS else "codex"
        files = [f"other{i}" for i in range(1000)] + [program]
        exe = self.stub("codex")
        seen = []

        def scanned():
            for name in files:
                seen.append(name)
                yield Path(name)

        with patch.object(os, "scandir") as scan:
            scan.return_value.__enter__.return_value = scanned()
            listings = access.path_listings(["codex"])
            with patch.object(access.PATH_LISTINGS, "current", listings, create=True):
                self.assertEqual(access.executable("codex"), exe)
        self.assertEqual(len(seen), 65)

    def test_empty_path_listings_skip_program_and_shim_lookups(self):
        checked = []

        class Listing(set):
            def __contains__(self, name):
                checked.append(name)
                return super().__contains__(name)

        def entries(parent):
            return None if parent == self.root else Listing()

        folders = [self.root / f"folder{i}" for i in range(10)]
        with patch.object(access, "WINDOWS", True), patch.object(access, "SEARCH", [*folders, self.root]), \
                patch.object(access.PATH_LISTINGS, "current", entries, create=True):
            exe = self.stub("codex")
            self.assertEqual(access.executable("codex"), exe)
        self.assertEqual(len(checked), 0)

    def test_unlisted_programs_need_no_candidate_paths(self):
        entries = access.path_listings()
        with patch.object(access.PATH_LISTINGS, "current", entries, create=True), \
                patch.object(Path, "__truediv__") as join:
            for tool in access.COMMANDS:
                self.assertIsNone(access.executable(tool))
        join.assert_not_called()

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

    def test_windows_path_links_cannot_add_network_shares(self):
        local = PureWindowsPath(r"C:\bin")
        spec = importlib.util.spec_from_file_location("linked_access", access.__file__)
        fresh = importlib.util.module_from_spec(spec)
        with patch("pathlib.Path", PureWindowsPath), patch.object(os, "name", "nt"), \
                patch.object(os, "pathsep", ";"), patch.dict(os.environ, PATH=rf"C:\link;{local}", clear=True), \
                patch.object(os.path, "realpath", side_effect=[r"\\server\share\bin", str(local)]):
            spec.loader.exec_module(fresh)
            self.assertEqual(fresh.SEARCH, (local,))
            self.assertEqual(fresh.environment(local, False)["PATH"], str(local))

    def test_repeated_path_entries_are_validated_once(self):
        spec = importlib.util.spec_from_file_location("fresh_access", access.__file__)
        fresh = importlib.util.module_from_spec(spec)
        with patch.dict(os.environ, PATH=os.pathsep.join([str(self.root)] * 40)), \
                patch.object(Path, "is_absolute", autospec=True, side_effect=Path.is_absolute) as absolute:
            spec.loader.exec_module(fresh)
        self.assertEqual(absolute.call_count, 1)
        self.assertEqual(fresh.SEARCH, (self.root,))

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
    def test_a_path_link_cannot_add_directories_to_a_probe_path(self):
        target, link = self.root / "bin:extra", self.root / "link"
        target.mkdir()
        link.symlink_to(target)
        spec = importlib.util.spec_from_file_location("split_access", access.__file__)
        fresh = importlib.util.module_from_spec(spec)
        with patch.dict(os.environ, PATH=os.pathsep.join(map(str, [link, self.root]))):
            spec.loader.exec_module(fresh)
        self.assertEqual(fresh.SEARCH, (self.root,))
        self.assertEqual(fresh.environment(self.root, False)["PATH"], str(self.root))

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
    def test_macos_status_protects_a_second_account_settings_folder(self):
        real, link = self.root / "real", self.root / "link"
        real.mkdir()
        link.symlink_to(real)
        fake = Mock(returncode=0, stdout=io.BytesIO(b"You are not authenticated."))
        fake.wait.return_value = 0
        with patch.object(access, "MAC", True), \
                patch.object(access.PATH_LISTINGS, "own", "GROK_HOME", create=True), \
                patch.dict(os.environ, GROK_HOME=str(link)), \
                patch.object(access.subprocess, "Popen", return_value=fake) as start:
            self.assertEqual(access.run(self.root, "grok", ("models",), self.root, time.monotonic()+2),
                             (0, "You are not authenticated."))
        argv = start.call_args.args[0]
        self.assertIn("OWN=" + str(real), argv)
        self.assertIn('(deny file-write* (subpath (param "OWN")))', argv[argv.index("-p") + 1])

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

    def test_windows_builds_shim_names_once_per_path_search(self):
        suffixes = []

        class Name(str):
            def __add__(self, suffix):
                suffixes.append(suffix)
                return super().__add__(suffix)

        folders = [self.root / f"folder{i}" for i in range(10)]
        for folder in folders:
            folder.mkdir()
        (folders[-1] / "codex.bat").touch()
        for listings in (access.path_listings(), None):
            suffixes.clear()
            with patch.object(access, "WINDOWS", True), patch.object(access, "SEARCH", folders), \
                    patch.object(access.PATH_LISTINGS, "current", listings, create=True):
                with self.assertRaises(access.Unavailable):
                    access.executable(Name("codex"))
            self.assertCountEqual(suffixes, [".exe", ".cmd", ".bat"])

    def test_windows_cached_shims_ignore_program_name_case(self):
        (self.root / "codex.cmd").touch()
        strasse = self.root / "strasse.exe"
        strasse.touch()
        strasse.chmod(0o700)
        entries = access.path_listings()
        self.assertEqual(entries(self.root), {"codex.cmd", "strasse.exe"})
        folds = []

        class Name(str):
            def casefold(self):
                folds.append(self)
                return super().casefold()

        with patch.object(access, "WINDOWS", True), \
                patch.object(access.PATH_LISTINGS, "current", entries, create=True), \
                patch.object(os.path, "isfile", wraps=os.path.isfile) as is_file:
            with self.assertRaises(access.Unavailable):
                access.executable(Name("Codex"))
            self.assertIsNone(access.executable(Name("c")))
            self.assertEqual(folds, ["Codex"])
            with self.assertRaises(access.Unavailable):
                access.executable("straße")
        is_file.assert_called_once_with(self.root / "codex.cmd")

    def test_windows_path_listings_fold_mixed_case_program_names(self):
        exe = self.root / "codex.exe"
        exe.touch()
        exe.chmod(0o700)
        antigravity = self.root / "antigravity.exe"
        antigravity.touch()
        antigravity.chmod(0o700)
        with patch.object(access, "WINDOWS", True):
            entries = access.path_listings(["Codex", "Agy"])
            with patch.object(access.PATH_LISTINGS, "current", entries, create=True):
                self.assertEqual(access.executable("Codex"), exe)
                self.assertEqual(access.executable("Agy"), antigravity)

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
        self.assertLessEqual(len(selects), 5)

    @unittest.skipIf(access.WINDOWS, "POSIX pipe")
    def test_posix_probe_rejects_partial_output_at_the_deadline(self):
        read_fd, write_fd = os.pipe()
        stream = os.fdopen(read_fd, "rb")
        self.addCleanup(stream.close)
        os.write(write_fd, b"Not logged in\nError: keychain locked\n")
        os.close(write_fd)
        fake = Mock(returncode=1, stdout=stream)
        fake.wait.return_value = 1

        def read(size):
            clock.return_value = 2.0
            return stream.readline(size)

        with patch.object(access.time, "monotonic", return_value=0.0) as clock, \
                patch.object(access.subprocess, "Popen", return_value=fake), \
                patch.object(stream, "read1", side_effect=read) as read1:
            with self.assertRaises(access.Unavailable):
                access.run(self.root, "codex", ("login", "status"), self.root, 2.0)
            read1.assert_called_once()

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

    def test_version_probes_read_only_bounded_version_lines(self):
        for tool in ("codex", "claude", "devin", "agy"):
            reads = []

            class Output(io.BytesIO):
                def read(self, size=-1):
                    reads.append(size)
                    return super().read(size)

            fake = Mock(returncode=0, stdout=Output(VERSIONS[tool].encode()))
            fake.wait.return_value = 0
            with patch.object(access.subprocess, "Popen", return_value=fake):
                self.assertEqual(access.run(self.root, tool, ("--version",), self.root, time.monotonic()+2),
                                 (0, VERSIONS[tool]))
            self.assertEqual(reads, [257])

    def test_probe_does_not_start_if_environment_setup_exhausts_the_deadline(self):
        def slow_environment(folder, status):
            clock.return_value = 2.0
            return {}

        with patch.object(access.time, "monotonic", return_value=0.0) as clock, \
                patch.object(access, "environment", slow_environment), \
                patch.object(access.subprocess, "Popen", side_effect=access.Unavailable) as start:
            with self.assertRaises(access.Unavailable):
                access.run(self.root, "claude", ("auth", "status"), self.root, 2.0)
            start.assert_not_called()

    def test_probe_rejects_an_exit_code_received_after_the_deadline(self):
        fake = Mock(returncode=1, stdout=io.BytesIO(b"Not logged in\n"))

        def wait(timeout):
            clock.return_value = 3.0
            return 1

        fake.wait.side_effect = wait
        with patch.object(access.time, "monotonic", return_value=0.0) as clock, \
                patch.object(access.subprocess, "Popen", return_value=fake):
            with self.assertRaises(access.Unavailable):
                access.run(self.root, "codex", ("login", "status"), self.root, 2.0)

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

    @unittest.skipIf(access.WINDOWS, "POSIX process group")
    def test_rejected_probe_output_cleans_up_the_process_group_once(self):
        for code, body, error in ((1, b"Usage: codex", access.Unavailable), (0, b"\xff", UnicodeDecodeError)):
            fake = Mock(returncode=code, stdout=io.BytesIO(body))
            fake.wait.return_value = code
            self.killpg.reset_mock()
            with patch.object(access.subprocess, "Popen", return_value=fake):
                with self.assertRaises(error):
                    access.run(self.root, "codex", ("--help",), self.root, time.monotonic()+2)
            self.killpg.assert_called_once_with(fake.pid, access.signal.SIGKILL)
            fake.wait.assert_called_once()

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

        stream = Blocking()
        fake = Mock(returncode=0, stdout=stream)
        try:
            with patch.object(access.subprocess, "Popen", return_value=fake):
                with self.assertRaises(concurrent.futures.TimeoutError):
                    access.run(self.root, "codex", ("login", "status"), self.root,
                               time.monotonic()+0.05)
            self.assertFalse(stream.closed)
        finally:
            release.set()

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

    def test_lf_probe_output_skips_carriage_return_rewrites(self):
        rewrites = []

        class Text(str):
            def replace(self, old, new, count=-1):
                rewrites.append((old, new))
                return super().replace(old, new, count)

        class Raw(bytes):
            def decode(self, encoding="utf-8", errors="strict"):
                return Text(super().decode(encoding, errors))

        class Output(io.BytesIO):
            def read(self, size=-1):
                return Raw(super().read(size))

        with patch.object(access.subprocess, "Popen",
                          side_effect=lambda *a, **kw: Mock(returncode=0, wait=Mock(return_value=0),
                                                            stdout=Output(b"codex-cli 0.179.0\n"))):
            for _ in range(12):
                self.assertEqual(
                    access.run(self.root, "codex", ("--version",), self.root, time.monotonic() + 2),
                    (0, "codex-cli 0.179.0"),
                )
        self.assertEqual(rewrites, [])
        cr = Mock(returncode=0, stdout=Output(b"a\r\nb\rc\r\n"))
        cr.wait.return_value = 0
        with patch.object(access.subprocess, "Popen", return_value=cr):
            self.assertEqual(
                access.run(self.root, "codex", ("--help",), self.root, time.monotonic() + 2),
                (0, "a\nb\nc"),
            )

    def test_missing_stdout_stops_before_checking_programs(self):
        source = compile(Path(access.__file__).read_text(), access.__file__, "exec")
        closed = io.StringIO()
        closed.close()
        for args, kind, stdout in (([], "report", None), (["--help"], "usage", None),
                                   ([], "report", closed), (["--help"], "usage", closed)):
            stderr = io.StringIO()
            with patch.object(sys, "argv", [access.__file__, *args]), \
                    patch.object(sys, "stdout", stdout), patch.object(sys, "stderr", stderr), \
                    patch.dict(os.environ, PATH=str(self.root)), patch.object(os, "scandir") as scan:
                with self.assertRaises(SystemExit) as ended:
                    exec(source, {"__name__": "__main__"})
            self.assertEqual(ended.exception.code, 1)
            self.assertIn(f"could not write its {kind}: standard output is closed.", stderr.getvalue())
            scan.assert_not_called()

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
        self.assertIn("could not write its report: standard output is closed. "
                      "Retry without the pipe or redirect output to a file.", stderr.getvalue())

    def test_a_stdout_close_during_a_flush_is_reported_as_a_closed_pipe(self):
        class Closing(io.StringIO):
            def flush(self):
                raise ValueError("I/O operation on closed file")

        source = compile(Path(access.__file__).read_text(), access.__file__, "exec")
        for args, kind in ((["--help"], "usage"), ([], "report")):
            stderr = io.StringIO()
            with patch.object(sys, "argv", [access.__file__, *args]), \
                    patch.object(sys, "stdout", Closing()), patch.object(sys, "stderr", stderr), \
                    patch.dict(os.environ, PATH=str(self.root)):
                with self.assertRaises(SystemExit) as ended:
                    exec(source, {"__name__": "__main__"})
            self.assertEqual(ended.exception.code, 1)
            self.assertIn(f"could not write its {kind}: standard output is closed.",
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
        self.assertIn("could not write its usage: standard output is closed. "
                      "Retry without the pipe or redirect output to a file.", stderr.getvalue())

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

    def test_a_closed_stderr_file_keeps_the_intended_exit_status(self):
        source = Path(access.__file__).read_text()

        def run(args, stdout):
            stderr = io.StringIO()
            stderr.close()
            with patch.object(sys, "argv", [access.__file__, *args]), \
                    patch.object(sys, "stdout", stdout), \
                    patch.object(sys, "stderr", stderr):
                with self.assertRaises(SystemExit) as ended:
                    exec(compile(source, access.__file__, "exec"),
                         {"__name__": "__main__"})
            return ended.exception.code

        stdout = io.StringIO()
        self.assertEqual(run(["PRIVATE"], stdout), 2)
        self.assertEqual(stdout.getvalue(), "")
        stdout.close()
        self.assertEqual(run(["--help"], stdout), 1)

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

    def test_missing_stderr_keeps_argument_errors_off_stdout(self):
        source = compile(Path(access.__file__).read_text(), access.__file__, "exec")
        stdout = io.StringIO()
        with patch.object(sys, "argv", [access.__file__, "PRIVATE"]), \
                patch.object(sys, "stderr", None), patch.object(sys, "stdout", stdout):
            with self.assertRaises(SystemExit) as ended:
                exec(source, {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 2)
        self.assertEqual(stdout.getvalue(), "")

    def test_missing_stderr_keeps_broken_pipe_errors_off_stdout(self):
        written = []

        class Closed(io.StringIO):
            def write(self, s):
                written.append(s)
                return super().write(s)

            def flush(self):
                raise BrokenPipeError()

        source = compile(Path(access.__file__).read_text(), access.__file__, "exec")
        with patch.object(sys, "argv", [access.__file__, "--help"]), \
                patch.object(sys, "stderr", None), patch.object(sys, "stdout", Closed()):
            with self.assertRaises(SystemExit) as ended:
                exec(source, {"__name__": "__main__"})
        self.assertEqual(ended.exception.code, 1)
        self.assertNotIn("could not write", "".join(written))

    def test_extra_arguments_explain_how_to_get_the_report(self):
        proc = subprocess.run([sys.executable, "-I", "-S", access.__file__, "codex", "PRIVATE", "claude"],
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=16)
        self.assertEqual(proc.returncode, 2)
        self.assertEqual(proc.stdout, b"")
        self.assertIn(b"No programs were checked", proc.stderr)
        self.assertIn(b"argument 2", proc.stderr)
        self.assertIn(b"1 to 32 characters (a-z, 0-9 or hyphens)", proc.stderr)
        self.assertIn(b"starting with a letter", proc.stderr)
        self.assertIn(b"takes names of programs", proc.stderr)
        for name in access.COMMANDS:
            self.assertIn(name.encode("ascii"), proc.stderr)
        self.assertIn(b"none to check all", proc.stderr)
        self.assertNotIn(b"PRIVATE", proc.stderr)

    def test_commas_explain_how_to_separate_program_names(self):
        for args in (("codex,claude",), ("codex,", "claude")):
            proc = subprocess.run([sys.executable, "-I", "-S", access.__file__, *args],
                                  stdin=subprocess.DEVNULL, capture_output=True, timeout=16)
            self.assertEqual(proc.returncode, 2)
            self.assertEqual(proc.stdout, b"")
            self.assertIn(b"argument 1 contains a comma", proc.stderr)
            self.assertIn(b"Separate program names with spaces, as in access.py codex claude", proc.stderr)

    def test_invalid_second_account_names_explain_the_supported_forms(self):
        for name in ("grok+grok_home", "devin+PRIVATE"):
            proc = subprocess.run([sys.executable, "-I", "-S", access.__file__, "codex", name],
                                  stdin=subprocess.DEVNULL, capture_output=True, timeout=16)
            self.assertEqual(proc.returncode, 2)
            self.assertEqual(proc.stdout, b"")
            self.assertIn(b"argument 2 is not a supported second-account name", proc.stderr)
            self.assertIn(b"Use codex+CODEX_HOME, claude+CLAUDE_CONFIG_DIR or grok+GROK_HOME", proc.stderr)
            self.assertNotIn(b"PRIVATE", proc.stderr)

    def test_exe_suffix_explains_how_to_pass_the_program_name(self):
        for name in ("codex.exe", "PRIVATE.EXE"):
            proc = subprocess.run([sys.executable, "-I", "-S", access.__file__, name],
                                  stdin=subprocess.DEVNULL, capture_output=True, timeout=16)
            self.assertEqual(proc.returncode, 2)
            self.assertEqual(proc.stdout, b"")
            self.assertIn(b"argument 1 ends in .exe", proc.stderr)
            self.assertIn(b"Use the lowercase name without the extension, as in access.py codex", proc.stderr)
            self.assertNotIn(b"PRIVATE", proc.stderr)

    def test_program_paths_explain_how_to_check_a_program_by_name(self):
        for path in ("/PRIVATE/bin/codex", r"C:\PRIVATE\codex.exe"):
            proc = subprocess.run([sys.executable, "-I", "-S", access.__file__, "claude", path],
                                  stdin=subprocess.DEVNULL, capture_output=True, timeout=16)
            self.assertEqual(proc.returncode, 2)
            self.assertEqual(proc.stdout, b"")
            self.assertIn(b"argument 2 looks like a path", proc.stderr)
            self.assertIn(b"Add the program's folder to PATH using an absolute path", proc.stderr)
            self.assertIn(b"Pass only the program name, such as codex", proc.stderr)
            self.assertNotIn(b"PRIVATE", proc.stderr)

    def test_help_with_a_program_name_explains_how_to_run_them_separately(self):
        for args in (("-h", "codex"), ("codex", "--help")):
            proc = subprocess.run([sys.executable, "-I", "-S", access.__file__, *args],
                                  stdin=subprocess.DEVNULL, capture_output=True, timeout=16)
            self.assertEqual(proc.returncode, 2)
            self.assertEqual(proc.stdout, b"")
            self.assertIn(b"No programs were checked", proc.stderr)
            self.assertIn(b"Use -h or --help alone", proc.stderr)
            self.assertIn(b"remove the flag to check programs", proc.stderr)
            self.assertNotIn(b"not a valid program name", proc.stderr)

    def test_unsupported_flags_explain_that_only_help_flags_are_accepted(self):
        for args in (("--json",), ("codex", "-v")):
            proc = subprocess.run([sys.executable, "-I", "-S", access.__file__, *args],
                                  stdin=subprocess.DEVNULL, capture_output=True, timeout=16)
            self.assertEqual(proc.returncode, 2)
            self.assertEqual(proc.stdout, b"")
            self.assertIn(b"No programs were checked", proc.stderr)
            self.assertIn(b"is an unsupported flag", proc.stderr)
            self.assertIn(b"access.py only accepts -h or --help; remove the flag to check programs.", proc.stderr)
            self.assertNotIn(b"not a valid program name", proc.stderr)

    def test_help_flag_prints_usage_and_exits_cleanly(self):
        for flag in ("-h", "--help"):
            proc = subprocess.run([sys.executable, "-I", "-S", access.__file__, flag],
                                  stdin=subprocess.DEVNULL, capture_output=True, timeout=16)
            self.assertEqual(proc.returncode, 0)
            self.assertEqual(proc.stderr, b"")
            self.assertIn(b"takes names of programs", proc.stdout)
            self.assertIn(b"signed out even when access.py exits 0", proc.stdout)
            self.assertIn(b"Check that providers.<name>.state is signed_in", proc.stdout)
            self.assertIn(b"set CODEX_HOME, CLAUDE_CONFIG_DIR or GROK_HOME", proc.stdout)
            self.assertIn(b"pass codex+CODEX_HOME, claude+CLAUDE_CONFIG_DIR or grok+GROK_HOME", proc.stdout)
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
