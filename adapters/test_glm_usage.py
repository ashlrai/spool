"""Offline GLM checks with synthetic quota envelopes and a mocked TLS client."""

from concurrent.futures import ThreadPoolExecutor, wait
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
import ssl
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

import glm_usage

NOW = 1_800_000_000
PRIVATE = "PRIVATE_PROVIDER_DATA"
KEY = "test." + PRIVATE
MAPS = ("--map", "5h=short", "--map", "weekly=week")
SHORT = {
    "type": "TOKENS_LIMIT",
    "unit": 3,
    "number": 5,
    "percentage": 12.345,
    "nextResetTime": (NOW + 600) * 1000 + 999,
}
WEEK = {
    "type": "CREDIT_LIMIT",
    "unit": 6,
    "number": 1,
    "percentage": 100,
    "nextResetTime": (NOW + 4 * 86400) * 1000,
}
MCP = {"type": "TIME_LIMIT", "unit": 5, "number": 1, "remaining": 500, "percentage": 0}


def envelope(*rows):
    return {"success": True, "code": 200, "msg": PRIVATE, "data": {"limits": rows}}


class GlmTests(unittest.TestCase):
    def setUp(self):
        glm_usage.trust.cache_clear()
        self.mock("glm_usage.time.time", return_value=NOW)
        self.stdin = self.mock("glm_usage.sys.stdin")
        self.stdin.isatty.return_value = False
        stdin_fd = os.open(os.devnull, os.O_RDONLY)  # Not a file.
        self.addCleanup(os.close, stdin_fd)
        self.stdin.fileno.return_value = stdin_fd
        self.tls = self.mock("glm_usage.ssl.SSLContext")
        self.https = self.mock("glm_usage.http.client.HTTPSConnection")
        self.connection = self.https.return_value
        self.response = self.connection.getresponse.return_value
        self.response.status = 200
        self.response.length = None
        self.mock(
            "glm_usage.os.environ",
            {
                "ZAI_CODING_PLAN_KEY": KEY,
                "ANTHROPIC_AUTH_TOKEN": "unrelated",
                "ZAI_API_KEY": "unrelated",
                "HTTPS_PROXY": "https://invalid.example",
                "SSLKEYLOGFILE": PRIVATE,
                "ZCODE_BIGMODEL_USAGE_QUOTA_URL": "https://invalid.example",
            },
        )

    def mock(self, target, *args, **kwargs):
        ctx = patch(target, *args, **kwargs)
        self.addCleanup(ctx.stop)
        return ctx.start()

    def invoke(self, data, *args, expected=None, reason=None):
        raw = data if isinstance(data, bytes) else json.dumps(data).encode()
        self.stdin.buffer.read.return_value = raw
        self.response.read.return_value = raw
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            code = glm_usage.main(list(args))
        self.assertNotIn(PRIVATE, out.getvalue() + err.getvalue())
        if expected is None:
            self.assertNotEqual(code, 0)
            told = json.loads(out.getvalue())
            self.assertEqual(told, {"version": 1, "reason": told["reason"]})
            self.assertIn(reason or "", told["reason"])
        else:
            self.assertEqual(code, 0, err.getvalue())
            self.assertEqual(err.getvalue(), "")
            sample = {"version": 1, "observed_at": NOW}
            sample["periods" if "--summary" in args else "windows"] = expected
            if "--map" not in args:
                sample["source"] = "glm-coding-plan"
            self.assertEqual(json.loads(out.getvalue()), sample)

    def test_original_envelope_explicit_mapping_and_display(self):
        data = envelope(WEEK, MCP, SHORT)
        short = {"remaining_bps": 8765, "reset_at": NOW + 600}
        week = {"remaining_bps": 0, "reset_at": NOW + 4 * 86400}
        self.invoke(data, expected={"5h": short, "weekly": week})
        self.invoke(data, *MAPS, expected={"short": short, "week": week})
        data["code"] = 0
        self.invoke(data, "--map", "weekly=weekly_budget", expected={"weekly_budget": week})
        self.https.assert_not_called()
        self.tls.assert_not_called()
        self.stdin.buffer.read.assert_called_with(glm_usage.MAX_BYTES + 1)

    def test_exact_percentage_rounding_and_alias(self):
        raw = json.dumps(envelope(dict(SHORT, type="CREDIT_LIMIT")))
        self.invoke(
            raw.replace("12.345", "20.000000000000000000000000000001").encode(),
            expected={"5h": {"remaining_bps": 7999, "reset_at": NOW + 600}},
        )
        weekly = dict(WEEK, type="TOKENS_LIMIT", percentage=0)
        del weekly["number"]
        self.invoke(
            envelope(weekly),
            expected={
                "weekly": {"remaining_bps": 10000, "reset_at": NOW + 4 * 86400},
            },
        )

    def test_summary_complete_missing_exhausted_and_disabled(self):
        short = {"state": "reported", "remaining_bps": 8765, "reset_at": NOW + 600}
        week = {"state": "exhausted", "remaining_bps": 0, "reset_at": NOW + 4 * 86400}
        self.invoke(
            envelope(WEEK, MCP, SHORT),
            "--fetch",
            "--summary",
            expected={"5h": short, "weekly": week},
        )
        self.connection.request.assert_called_once()
        self.invoke(
            envelope(SHORT, MCP),
            "--summary",
            expected={"5h": short, "weekly": {"state": "missing"}},
        )
        # Spool passes this on, so it has to name a command that a person can run.
        look = "python3 -I glm_usage.py --fetch --summary"
        self.invoke(envelope(SHORT), *MAPS, reason=look)
        # Disabled rows can carry stale numbers. Never return those numbers.
        disabled = envelope(dict(SHORT, disabled=True), WEEK)
        self.invoke(disabled, "--summary", expected={"5h": {"state": "disabled"}, "weekly": week})
        self.invoke(disabled, *MAPS, reason="disabled. " + glm_usage.LOOK)
        self.assertIn(look, glm_usage.LOOK)
        self.invoke(
            envelope(dict(SHORT, percentage=99.999)),
            "--summary",
            expected={
                "5h": dict(short, remaining_bps=0),
                "weekly": {"state": "missing"},
            },
        )

    def test_refused_map_says_why_without_a_second_fetch(self):
        unused = dict(SHORT, percentage=0, nextResetTime=None)
        for rows, found in (
            ((unused,), "This reading: 5h unused, weekly missing."),
            ((dict(SHORT, disabled=True), WEEK), "This reading: 5h disabled."),
            ((dict(SHORT, nextResetTime=NOW * 1000), WEEK), "This reading: 5h reset_elapsed."),
        ):
            with self.subTest(found=found):
                self.invoke(envelope(*rows), "--fetch", *MAPS, reason=found)
        self.assertEqual(self.connection.request.call_count, 3)

    def test_refused_map_decodes_the_response_once(self):
        with patch.object(glm_usage, "limits", wraps=glm_usage.limits) as decode:
            self.invoke(envelope(SHORT), *MAPS, reason="This reading: weekly missing.")
        self.assertEqual(decode.call_count, 1)

    def test_refused_map_scans_the_rows_once(self):
        with patch.object(glm_usage, "readings", wraps=glm_usage.readings) as scan:
            self.invoke(envelope(SHORT), *MAPS, reason="This reading: weekly missing.")
        self.assertEqual(scan.call_count, 1)

    def test_mapped_observations_diagnose_only_a_missing_reset(self):
        expected = {
            "short": {"remaining_bps": 8765, "reset_at": NOW + 600},
            "week": {"remaining_bps": 0, "reset_at": NOW + 4 * 86400},
        }
        with patch.object(
            glm_usage, "summary_state", wraps=glm_usage.summary_state
        ) as diagnose:
            for _ in range(10):
                self.invoke(envelope(SHORT, WEEK), *MAPS, expected=expected)
            self.assertEqual(diagnose.call_count, 0)
            self.invoke(
                envelope(SHORT, dict(WEEK, nextResetTime=None)),
                *MAPS,
                reason="This reading: weekly reset_missing.",
            )
        self.assertEqual(diagnose.call_count, 1)

    def test_refused_map_offers_first_use_only_for_an_unused_period(self):
        for rows in ((dict(SHORT, nextResetTime=NOW), WEEK), (WEEK,)):
            self.stdin.buffer.read.return_value = json.dumps(envelope(*rows)).encode()
            out = io.StringIO()
            with self.subTest(rows=rows), redirect_stdout(out):
                self.assertEqual(glm_usage.main(list(MAPS)), 1)
                self.assertNotIn("use the plan once", out.getvalue())

    def test_refused_map_with_a_missing_reset_explains_how_to_recover(self):
        missing = dict(SHORT)
        del missing["nextResetTime"]
        for row in (missing, dict(SHORT, nextResetTime=None)):
            for args in (MAPS, ("--fetch",) + MAPS):
                with self.subTest(row=row, args=args):
                    self.invoke(
                        envelope(row, WEEK),
                        *args,
                        reason="A used period has no reset time: check its reset in Z.ai, then try again with --fetch.",
                    )

    def test_refused_map_with_an_elapsed_reset_says_to_use_a_fresh_response(self):
        stale = dict(SHORT, nextResetTime=NOW * 1000)
        self.invoke(
            envelope(stale, WEEK),
            *MAPS,
            reason="A reset time has already passed: pipe in a fresh quota response or try again with --fetch.",
        )

    def test_refused_map_with_an_invalid_reset_says_to_use_a_fresh_response(self):
        invalid = dict(SHORT, nextResetTime=(NOW + 5 * 3600 + 1) * 1000)
        self.invoke(
            envelope(invalid, WEEK),
            *MAPS,
            reason="A reset time is invalid for its quota period: pipe in a fresh quota response or try again with --fetch.",
        )

    def test_disabled_unselected_period_does_not_block_a_selected_window(self):
        self.invoke(
            envelope(dict(SHORT, disabled=True), WEEK),
            "--map",
            "weekly=week",
            expected={
                "week": {"remaining_bps": 0, "reset_at": NOW + 4 * 86400},
            },
        )

    def test_disabled_unselected_period_does_not_hide_a_missing_selected_window(self):
        self.invoke(
            envelope(dict(SHORT, disabled=True)),
            "--map",
            "weekly=week",
            reason="selected period or future reset is missing",
        )

    def test_default_display_shows_reported_window_beside_a_disabled_one(self):
        short = {"remaining_bps": 8765, "reset_at": NOW + 600}
        week = {"remaining_bps": 0, "reset_at": NOW + 4 * 86400}
        no_short = dict(SHORT, disabled=True)
        no_week = dict(WEEK, disabled=True)
        self.invoke(envelope(no_short, WEEK), expected={"weekly": week})
        self.invoke(envelope(SHORT, no_week), expected={"5h": short})
        self.invoke(envelope(no_short, no_week), reason="disabled")

    def test_summary_diagnoses_resets_without_creating_an_observation(self):
        for reset, state in (
            (None, "reset_missing"),
            (NOW * 1000, "reset_elapsed"),
            (NOW * 1000 + 1, "reset_elapsed"),
            (NOW * 1000 + 999, "reset_elapsed"),
            ((NOW - 30) * 1000, "reset_elapsed"),
            (NOW + 5, "reset_invalid"),
            ((NOW + 5 * 3600 + 1) * 1000, "reset_invalid"),
            (PRIVATE, "reset_invalid"),
            (True, "reset_invalid"),
        ):
            with self.subTest(reset=reset):
                data = envelope(dict(SHORT, nextResetTime=reset), WEEK)
                self.invoke(
                    data,
                    "--summary",
                    expected={
                        "5h": {"state": state, "remaining_bps": 8765, "reset_at": None},
                        "weekly": {
                            "state": "exhausted",
                            "remaining_bps": 0,
                            "reset_at": NOW + 4 * 86400,
                        },
                    },
                )
                self.invoke(data, *MAPS, reason="--summary")
        self.https.assert_not_called()

    def test_summary_refuses_ambiguity_malformed_input_and_mixing_modes(self):
        self.invoke(
            envelope(SHORT, dict(SHORT, type="CREDIT_LIMIT")), "--summary", reason="Duplicate"
        )
        self.invoke(envelope(dict(WEEK, disabled=True), WEEK), "--summary", reason="Duplicate")
        self.invoke(envelope(MCP), "--summary", reason="No model quota")
        for data in (
            envelope(dict(SHORT, percentage=PRIVATE)),
            envelope(dict(SHORT, unit=True)),
            envelope(dict(WEEK, disabled=1)),
            b'{"code":200,"code":200}',
            b"\xff",
        ):
            self.invoke(data, "--summary")
        self.invoke(envelope(SHORT), "--fetch", "--summary", *MAPS, reason="--map")
        self.invoke(envelope(WEEK), "--fetch", *MAPS, "--summary", reason="--map")
        self.https.assert_not_called()

    def test_fixed_fetch_guidance_never_returns_exception_or_provider_details(self):
        for status, reason in (
            (401, "Plan Overview"),
            (403, "Plan Overview"),
            (429, "rate limited"),
            (500, "later"),
        ):
            self.response.status = status
            self.invoke(envelope(WEEK), "--fetch", "--summary", reason=reason)
        self.response.read.assert_not_called()
        self.response.status = 200
        for error, reason in (
            (TimeoutError(PRIVATE), "timed out"),
            (ssl.SSLError(PRIVATE), "TLS"),
            (ValueError(PRIVATE), "response"),
        ):
            self.response.read.side_effect = error
            self.invoke(envelope(WEEK), "--fetch", "--summary", reason=reason)
        with patch.object(glm_usage, "WINDOWS", True):
            self.response.read.side_effect = glm_usage.FutureTimeout(PRIVATE)
            self.invoke(envelope(WEEK), "--fetch", "--summary", reason="timed out")
        del glm_usage.os.environ["ZAI_CODING_PLAN_KEY"]
        self.invoke(envelope(WEEK), "--fetch", "--summary", reason="ZAI_CODING_PLAN_KEY")

    def test_missing_http_endpoint_names_the_problem_without_reading_the_body(self):
        self.response.status = 404
        for args in (("--fetch",), ("--fetch", "--summary"), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(
                    envelope(SHORT),
                    *args,
                    reason="The quota endpoint was not found. Check Z.ai's quota API documentation before retrying.",
                )
        self.response.read.assert_not_called()
        self.assertEqual(self.connection.close.call_count, 3)

    def test_missing_endpoint_inside_a_successful_http_reply_names_the_problem(self):
        data = {"code": 404, "msg": PRIVATE, "success": False}
        for args in ((), ("--summary",), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(
                    data,
                    *args,
                    reason="The quota endpoint was not found. Check Z.ai's quota API documentation before retrying.",
                )

    def test_http_timeout_status_says_to_retry_without_reading_the_body(self):
        for status in (408, 504):
            with self.subTest(status=status):
                self.response.status = status
                self.invoke(
                    envelope(SHORT),
                    "--fetch",
                    reason="The quota service timed out. Try again later.",
                )
        self.response.read.assert_not_called()
        self.assertEqual(self.connection.close.call_count, 2)

    def test_rejected_key_names_the_environment_variable_to_update(self):
        for status in (401, 403):
            with self.subTest(status=status):
                self.response.status = status
                self.invoke(envelope(SHORT), "--fetch", reason="Set ZAI_CODING_PLAN_KEY")
                self.response.status = 200
                self.invoke(
                    {"code": status, "success": False},
                    "--summary",
                    reason="Set ZAI_CODING_PLAN_KEY",
                )

    def test_server_closure_before_response_says_to_retry(self):
        self.connection.getresponse.side_effect = glm_usage.http.client.RemoteDisconnected(PRIVATE)
        for args in (("--fetch",), ("--fetch", "--summary"), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(
                    envelope(SHORT),
                    *args,
                    reason="closed the connection before sending a response. Try again.",
                )
        self.response.read.assert_not_called()
        self.assertEqual(self.connection.close.call_count, 3)

    def test_dropped_connection_says_to_retry(self):
        for step in (self.connection.request, self.response.read):
            for error in (ConnectionResetError, ConnectionAbortedError, BrokenPipeError):
                with self.subTest(error=error):
                    step.side_effect = error(PRIVATE)
                    self.invoke(envelope(SHORT), "--fetch", reason="dropped during the quota check. Try again.")
                    step.side_effect = None

    def test_abrupt_tls_closure_says_to_retry(self):
        for step in (self.connection.request, self.response.read):
            with self.subTest(step=step):
                step.side_effect = ssl.SSLEOFError(PRIVATE)
                self.invoke(
                    envelope(SHORT),
                    "--fetch",
                    reason="dropped during the quota check. Try again.",
                )
                step.side_effect = None

    def test_clean_tls_closure_says_to_retry(self):
        for step in (self.connection.request, self.response.read):
            with self.subTest(step=step):
                step.side_effect = ssl.SSLZeroReturnError(PRIVATE)
                self.invoke(
                    envelope(SHORT),
                    "--fetch",
                    reason="dropped during the quota check. Try again.",
                )
                step.side_effect = None

    def test_oversized_http_line_says_to_retry(self):
        self.connection.getresponse.side_effect = glm_usage.http.client.LineTooLong(PRIVATE)
        for args in (("--fetch",), ("--fetch", "--summary"), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(
                    envelope(SHORT),
                    *args,
                    reason="oversized HTTP line. Try again later.",
                )
        self.response.read.assert_not_called()
        self.assertEqual(self.connection.close.call_count, 3)

    def test_malformed_http_status_line_says_to_retry(self):
        self.connection.getresponse.side_effect = glm_usage.http.client.BadStatusLine(PRIVATE)
        for args in (("--fetch",), ("--fetch", "--summary"), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(
                    envelope(SHORT),
                    *args,
                    reason="malformed HTTP response. Try again later.",
                )
        self.response.read.assert_not_called()
        self.assertEqual(self.connection.close.call_count, 3)

    def test_unsupported_http_version_says_the_response_is_malformed(self):
        self.connection.getresponse.side_effect = glm_usage.http.client.UnknownProtocol(PRIVATE)
        for args in (("--fetch",), ("--fetch", "--summary"), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(
                    envelope(SHORT),
                    *args,
                    reason="malformed HTTP response. Try again later.",
                )
        self.response.read.assert_not_called()
        self.assertEqual(self.connection.close.call_count, 3)

    def test_too_many_http_headers_says_the_response_is_malformed(self):
        self.connection.getresponse.side_effect = glm_usage.http.client.HTTPException(
            "got more than 100 headers"
        )
        for args in (("--fetch",), ("--fetch", "--summary"), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(
                    envelope(SHORT),
                    *args,
                    reason="malformed HTTP response. Try again later.",
                )
        self.response.read.assert_not_called()
        self.assertEqual(self.connection.close.call_count, 3)

    def test_deadline_while_connecting_does_not_try_the_next_address(self):
        tried = []

        def connect(address):
            tried.append(address)
            if len(tried) == 1:
                glm_usage.deadline()

        addresses = [(2, 1, 6, "", ("192.0.2.1", 443)), (2, 1, 6, "", ("192.0.2.2", 443))]
        self.mock("glm_usage.socket.getaddrinfo", return_value=addresses)
        self.mock("glm_usage.socket.socket").return_value.connect.side_effect = connect
        self.connection.request.side_effect = lambda *args, **kwargs: (
            glm_usage.socket.create_connection(("api.z.ai", 443))
        )
        self.invoke(envelope(SHORT), "--fetch", reason="timed out")
        self.assertEqual(len(tried), 1)

    def test_refused_connection_names_the_host_and_how_to_recover(self):
        self.connection.request.side_effect = ConnectionRefusedError(PRIVATE)
        for args in (("--fetch",), ("--fetch", "--summary"), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(
                    envelope(SHORT),
                    *args,
                    reason="The connection to api.z.ai was refused. Check your network and firewall settings, then try again.",
                )
        self.response.read.assert_not_called()
        self.assertEqual(self.connection.close.call_count, 3)

    def test_dns_failure_names_the_host_and_how_to_recover(self):
        self.connection.request.side_effect = glm_usage.socket.gaierror(PRIVATE)
        self.invoke(
            envelope(SHORT),
            "--fetch",
            reason="Could not resolve api.z.ai. Check your network and DNS settings, then try again.",
        )
        self.response.read.assert_not_called()
        self.connection.close.assert_called_once_with()

    def test_socket_timeout_is_a_timeout_where_it_is_its_own_class(self):
        class SocketTimeout(OSError):
            """As on Python 3.9, not a TimeoutError."""

        with patch("socket.timeout", SocketTimeout):
            for step in (self.connection.request, self.response.read):
                step.side_effect = SocketTimeout(PRIVATE)
                self.invoke(envelope(SHORT), "--fetch", reason="timed out")
                step.side_effect = None

    def test_refusal_inside_a_successful_http_reply_names_the_cause(self):
        for code, reason in ((401, "Plan Overview"), (403, "Plan Overview"), (429, "rate limited")):
            with self.subTest(code=code):
                data = {"code": code, "msg": PRIVATE, "success": False}
                self.invoke(data, "--summary", reason=reason)
                self.invoke(data, "--fetch", *MAPS, reason=reason)

    def test_service_failure_inside_a_successful_http_reply_says_to_retry(self):
        data = {"code": 500, "msg": PRIVATE, "success": False}
        self.invoke(data, "--summary", reason="Try again later")
        self.invoke(data, "--fetch", *MAPS, reason="Try again later")
        data = {"msg": PRIVATE, "success": False}
        self.invoke(data, "--summary", reason="Try again later")
        self.invoke(data, "--fetch", *MAPS, reason="Try again later")

    def test_null_error_field_is_not_a_reported_service_error(self):
        data = dict(envelope(SHORT), error=None)
        expected = {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}}
        self.invoke(data, expected=expected)

    def test_error_field_in_a_successful_envelope_says_service_reported_error(self):
        data = dict(envelope(SHORT), error=PRIVATE)
        self.invoke(data, reason="service reported an error")
        self.invoke(data, "--summary", reason="service reported an error")
        self.invoke(data, "--fetch", *MAPS, reason="service reported an error")

    def test_error_field_does_not_hide_envelope_refusal_or_service_failure(self):
        for code, reason in (
            (401, "Plan Overview"),
            (403, "Plan Overview"),
            (429, "rate limited"),
            (500, "Try again later"),
        ):
            with self.subTest(code=code):
                data = {"code": code, "error": PRIVATE, "success": False}
                self.invoke(data, "--summary", reason=reason)
                self.invoke(data, "--fetch", *MAPS, reason=reason)

    def test_a_plan_that_nobody_used_yet_has_all_of_it(self):
        """Its times start with the first use, so there is no end to read before."""
        row = dict(SHORT, percentage=0)
        del row["nextResetTime"]
        full = {"remaining_bps": 10000, "reset_at": None}
        self.invoke(envelope(row), expected={"5h": full})
        self.invoke(envelope(dict(row, nextResetTime=None)), expected={"5h": full})
        self.invoke(envelope(row), "--map", "5h=short", reason="future reset")
        self.invoke(envelope(row), "--map", "5h=short", reason="use the plan once, then try again")
        # A time that cannot be right says nothing about that.
        self.invoke(envelope(dict(row, nextResetTime=NOW)), "--map", "5h=short")

    def test_summary_marks_an_unused_period_instead_of_a_reset_failure(self):
        row = dict(SHORT, percentage=0)
        del row["nextResetTime"]
        self.invoke(
            envelope(row, WEEK),
            "--summary",
            expected={
                "5h": {"state": "unused", "remaining_bps": 10000, "reset_at": None},
                "weekly": {
                    "state": "exhausted",
                    "remaining_bps": 0,
                    "reset_at": NOW + 4 * 86400,
                },
            },
        )

    def test_reset_beyond_period_by_part_of_a_second_is_not_admitted(self):
        row = dict(SHORT, nextResetTime=(NOW + 5 * 3600) * 1000 + 1)
        unknown = {"5h": {"remaining_bps": 8765, "reset_at": None}}
        self.invoke(envelope(row), expected=unknown)
        self.invoke(envelope(row), "--map", "5h=short", reason="future reset")

    def test_reset_of_a_period_that_began_this_second_is_admitted(self):
        end = NOW + 5 * 3600
        short = {"remaining_bps": 8765, "reset_at": end}
        row = dict(SHORT, nextResetTime=end * 1000 + 500)
        with patch.object(glm_usage.time, "time", return_value=NOW + 0.9):
            self.invoke(envelope(row), expected={"5h": short})
            self.invoke(envelope(row), "--map", "5h=short", expected={"short": short})
            self.invoke(
                envelope(row),
                "--summary",
                expected={"5h": dict(short, state="reported"), "weekly": {"state": "missing"}},
            )
            late = dict(SHORT, nextResetTime=end * 1000 + 950)
            self.invoke(envelope(late), "--map", "5h=short", reason="5h reset_invalid")

    def test_missing_stale_mistyped_or_implausible_reset_never_admits(self):
        unknown = {"5h": {"remaining_bps": 8765, "reset_at": None}}
        for reset in (
            None,
            False,
            PRIVATE,
            NOW + 10,
            NOW * 1000,
            (NOW - 60) * 1000,
            (NOW + 5 * 3600 + 1) * 1000,
            (NOW + 1.0) * 1000,
            (NOW + 1) * 1000000,
        ):
            row = dict(SHORT, nextResetTime=reset)
            self.invoke(envelope(row), expected=unknown)
            self.invoke(envelope(WEEK, row), *MAPS)
        row = dict(SHORT)
        del row["nextResetTime"]
        self.invoke(envelope(row), expected=unknown)
        self.invoke(envelope(row), "--map", "5h=short")
        self.invoke(
            envelope(WEEK, row),
            "--map",
            "weekly=w",
            expected={
                "w": {"remaining_bps": 0, "reset_at": NOW + 4 * 86400},
            },
        )
        self.invoke(envelope(SHORT), *MAPS)

    def test_nonstandard_json_constants_are_named_as_invalid_json(self):
        raw = json.dumps(envelope(SHORT)).encode()
        for constant in (b"NaN", b"Infinity", b"-Infinity"):
            for args in ((), ("--summary",), ("--fetch",)):
                with self.subTest(constant=constant, args=args):
                    self.invoke(
                        raw.replace(b"12.345", constant),
                        *args,
                        reason="not valid JSON",
                    )

    def test_non_json_input_is_named_instead_of_checked(self):
        for bad in (b"{", b"\xff"):
            with self.subTest(bad=bad):
                self.invoke(bad, reason="not valid JSON")
                self.invoke(bad, "--summary", reason="not valid JSON")
                self.invoke(bad, "--fetch", reason="not valid JSON")

    def test_duplicate_json_fields_stop_visiting_remaining_pairs(self):
        class CountingPairs(list):
            reads = 0

            def __iter__(self):
                for pair in super().__iter__():
                    self.reads += 1
                    yield pair

        pairs = CountingPairs([("code", 200), ("code", 0)] + [
            ("field" + str(index), index) for index in range(98)
        ])
        with self.assertRaises(glm_usage.QuotaError) as failure:
            glm_usage.unique(pairs)
        self.assertEqual(
            str(failure.exception),
            "The quota response has duplicate JSON fields. " + glm_usage.RETRY_FETCH,
        )
        self.assertEqual(pairs.reads, 2)
        self.assertEqual(glm_usage.unique([("code", 200), ("success", True)]),
                         {"code": 200, "success": True})

    def test_duplicate_json_fields_explain_why_the_response_is_rejected(self):
        raw = json.dumps(envelope(SHORT)).encode()
        for bad in (
            raw.replace(b'"code": 200', b'"code": 200, "code": 200'),
            raw.replace(b'"percentage": 12.345', b'"percentage": 0, "percentage": 12.345'),
        ):
            for args in ((), ("--summary",), ("--fetch",) + MAPS):
                with self.subTest(bad=bad, args=args):
                    self.invoke(bad, *args, reason="duplicate JSON fields")
                    self.invoke(bad, *args, reason="--fetch")

    def test_non_json_error_says_what_to_do_next(self):
        for bad in (b"{", b"\xff"):
            with self.subTest(bad=bad):
                self.invoke(bad, reason="--fetch")
                self.invoke(bad, "--fetch", reason="--fetch")

    def test_decoder_recursion_says_the_response_is_too_nested(self):
        class Decoder:
            def decode(self, _):
                raise RecursionError(PRIVATE)

        with patch.object(glm_usage, "DECODER", Decoder()):
            for args in ((), ("--summary",), ("--fetch",) + MAPS):
                with self.subTest(args=args):
                    data = envelope(SHORT)
                    self.invoke(data, *args, reason="too deeply nested")
                    self.invoke(data, *args, reason="--fetch")

    def test_a_missing_model_row_field_is_named(self):
        data = envelope({"type": "TOKENS_LIMIT"})
        for args in ((), ("--summary",), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(data, *args, reason="missing a required field")

    def test_mistyped_percentage_names_a_malformed_response(self):
        data = envelope(dict(SHORT, percentage=PRIVATE))
        for args in ((), ("--summary",), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(data, *args, reason="malformed")
                self.invoke(data, *args, reason="--fetch")

    def test_unsupported_decimal_exponent_names_a_malformed_response(self):
        raw = json.dumps(envelope(SHORT)).encode().replace(
            b"12.345", b"1e999999999999999999999999999999"
        )
        for args in ((), ("--summary",), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(raw, *args, reason="malformed")
                self.invoke(raw, *args, reason="try again with --fetch")

    def test_oversized_json_integer_names_a_malformed_response(self):
        raw = json.dumps(envelope(SHORT)).encode().replace(b"200", b"1" * 65, 1)
        for args in ((), ("--summary",), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(raw, *args, reason="malformed")
                self.invoke(raw, *args, reason="--fetch")

    def test_inconsistent_envelopes_and_ambiguous_windows(self):
        data = envelope(SHORT)
        for bad in (
            [],
            {},
            {"data": data["data"]},
            {"code": True, "data": data["data"]},
            dict(data, success=False),
            dict(data, success=1),
            dict(data, error=PRIVATE),
            dict(data, code=401),
            dict(data, code="200"),
            dict(data, code=200.0),
            envelope(),
            envelope(MCP),
            envelope(SHORT, dict(SHORT, type="CREDIT_LIMIT")),
            envelope(dict(SHORT, unit="3")),
            envelope(dict(SHORT, number=5.0)),
            envelope(dict(WEEK, number=True)),
            envelope(dict(SHORT, disabled=True)),
            envelope(*([MCP] * 32), WEEK),
            envelope({"type": "TOKENS_LIMIT"}),
        ):
            self.invoke(bad)
        for value in (None, PRIVATE, True, float("inf"), float("nan"), -1, 100.01):
            self.invoke(envelope(dict(SHORT, percentage=value)))
        raw = json.dumps(data).encode()
        for malformed in (
            b"\xff",
            raw + raw,
            b"[" * 5000,
            b" " * glm_usage.MAX_BYTES + raw,
            raw.replace(b"12.345", b"1e-99999999999"),
            raw.replace(b'"percentage":', b'"percentage":0,"percentage":'),
        ):
            self.invoke(malformed)

    def test_fetch_checks_body_length_once_per_response(self):
        class CountingBody(bytes):
            reads = 0

            def __len__(self):
                self.reads += 1
                return super().__len__()

        raw = CountingBody(json.dumps(envelope(SHORT)).encode())
        self.response.length = bytes.__len__(raw)
        self.response.read.return_value = raw
        for _ in range(10):
            self.assertIs(glm_usage.fetch(), raw)
        self.assertEqual(raw.reads, 10)
        self.assertEqual(self.response.read.call_count, 10)

    def test_fetch_reads_http_status_once_per_response(self):
        raw = json.dumps(envelope(SHORT)).encode()

        class Response:
            reads = 0
            length = None

            @property
            def status(self):
                self.reads += 1
                return 200

            def read(self, limit):
                return raw[:limit]

        response = Response()
        self.connection.getresponse.return_value = response
        for _ in range(10):
            self.assertEqual(glm_usage.fetch(), raw)
        self.assertEqual(response.reads, 10)
        self.assertEqual(self.connection.request.call_count, 10)

    def test_fetch_ignores_certificate_locations_from_the_environment(self):
        seen = {}

        def certs():
            for name in ("SSL_CERT_FILE", "SSL_CERT_DIR"):
                if name in glm_usage.os.environ:
                    seen[name] = glm_usage.os.environ[name]

        glm_usage.os.environ["SSL_CERT_FILE"] = PRIVATE
        glm_usage.os.environ["SSL_CERT_DIR"] = PRIVATE
        self.tls.return_value.load_default_certs.side_effect = certs
        self.invoke(
            envelope(SHORT),
            "--fetch",
            expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )
        self.assertEqual(seen, {})
        self.assertEqual(glm_usage.os.environ["SSL_CERT_FILE"], PRIVATE)
        self.assertEqual(glm_usage.os.environ["SSL_CERT_DIR"], PRIVATE)

    def test_fetch_ignores_tls_keylog_file_from_the_environment(self):
        seen = {}

        def certs():
            if "SSLKEYLOGFILE" in glm_usage.os.environ:
                seen["SSLKEYLOGFILE"] = glm_usage.os.environ["SSLKEYLOGFILE"]

        self.tls.return_value.load_default_certs.side_effect = certs
        self.invoke(
            envelope(SHORT),
            "--fetch",
            expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )
        self.assertEqual(seen, {})
        self.assertEqual(glm_usage.os.environ["SSLKEYLOGFILE"], PRIVATE)

    def test_concurrent_tls_setup_ignores_certificate_locations(self):
        names = ("SSL_CERT_FILE", "SSL_CERT_DIR")
        calls, seen = [], []
        first, second, restored = threading.Event(), threading.Event(), threading.Event()

        def certs():
            calls.append(None)
            if len(calls) == 1:
                first.set()
                second.wait(0.5)  # Times out when the second setup has to wait its turn.
            else:
                second.set()
                restored.wait(5)
            seen.append([name for name in names if name in glm_usage.os.environ])

        glm_usage.os.environ.update(dict.fromkeys(names, PRIVATE))
        self.tls.return_value.load_default_certs.side_effect = certs
        with ThreadPoolExecutor(2) as pool:
            one = pool.submit(glm_usage.trust)
            self.assertTrue(first.wait(5))
            two = pool.submit(glm_usage.trust)
            one.result(5)
            restored.set()
            two.result(5)
        self.assertEqual(seen, [[], []])
        for name in names:
            self.assertEqual(glm_usage.os.environ[name], PRIVATE)

    def test_tls_setup_does_not_replace_a_newer_certificate_location(self):
        glm_usage.os.environ["SSL_CERT_FILE"] = PRIVATE

        def certs():
            glm_usage.os.environ["SSL_CERT_FILE"] = "another-job"

        glm_usage.isolated_trust(certs)
        self.assertEqual(glm_usage.os.environ["SSL_CERT_FILE"], "another-job")

    def test_fetch_reuses_the_tls_context_across_calls(self):
        expected = {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}}
        for _ in range(2):
            self.invoke(envelope(SHORT), "--fetch", expected=expected)
        self.tls.assert_called_once_with(ssl.PROTOCOL_TLS_CLIENT)
        self.tls.return_value.load_default_certs.assert_called_once_with()
        self.assertEqual(self.https.call_count, 2)

    def test_only_fixed_direct_https_get_with_raw_plan_key(self):
        self.invoke(
            envelope(SHORT, MCP),
            "--fetch",
            expected={
                "5h": {"remaining_bps": 8765, "reset_at": NOW + 600},
            },
        )
        self.stdin.buffer.read.assert_not_called()
        self.tls.assert_called_once_with(ssl.PROTOCOL_TLS_CLIENT)
        self.tls.return_value.load_default_certs.assert_called_once_with()
        self.https.assert_called_once_with("api.z.ai", timeout=6, context=self.tls.return_value)
        self.connection.request.assert_called_once_with(
            "GET", "/api/monitor/usage/quota/limit", headers={"Authorization": KEY}
        )
        self.response.read.assert_called_once_with(glm_usage.MAX_BYTES + 1)
        self.connection.close.assert_called_once_with()

    def test_fetch_disables_http_debugging_before_sending_the_key(self):
        def request(*args, **kwargs):
            self.connection.set_debuglevel.assert_called_once_with(0)

        self.connection.request.side_effect = request
        self.invoke(
            envelope(SHORT),
            "--fetch",
            expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )
        self.connection.request.assert_called_once()

    def test_no_key_fallback_or_fetch_on_bad_arguments(self):
        for args in (
            ("--url", PRIVATE),
            ("--key", PRIVATE),
            ("--map", "daily=short"),
            ("--map", "5h=../../" + PRIVATE),
            ("--map", "5h=short", "--map", "weekly=short"),
            ("--map", "5h=short", "--map", "5h=other"),
        ):
            self.invoke(envelope(SHORT), "--fetch", *args)
        del glm_usage.os.environ["ZAI_CODING_PLAN_KEY"]
        self.invoke(envelope(SHORT), "--fetch")
        for invalid in ("", "Bearer " + KEY, KEY + "\r\nextra", "x" * 1025):
            glm_usage.os.environ["ZAI_CODING_PLAN_KEY"] = invalid
            self.invoke(envelope(SHORT), "--fetch")
        self.https.assert_not_called()

    def test_whitespace_around_the_plan_key_is_not_sent_or_refused(self):
        for windows in (glm_usage.WINDOWS, True):
            for key in (KEY + "\n", KEY + "\r\n", " " + KEY + " "):
                with self.subTest(windows=windows, key=key), patch.object(
                    glm_usage, "WINDOWS", windows
                ):
                    glm_usage.os.environ["ZAI_CODING_PLAN_KEY"] = key
                    self.connection.request.reset_mock()
                    self.invoke(
                        envelope(SHORT),
                        "--fetch",
                        expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
                    )
                    self.connection.request.assert_called_once_with(
                        "GET", "/api/monitor/usage/quota/limit", headers={"Authorization": KEY}
                    )

    def test_rejected_arguments_explain_the_input_modes(self):
        for args in (
            ("--fetsh", PRIVATE),
            ("--fetch", "--map"),
            ("--map", "5h=short", "--summary"),
        ):
            with self.subTest(args=args):
                for text in ("Arguments were not accepted", "standard input or --fetch"):
                    self.invoke(envelope(SHORT), *args, reason=text)
        self.https.assert_not_called()
        self.stdin.buffer.read.assert_not_called()

    def test_rejected_map_is_not_retained_in_argument_cache(self):
        glm_usage.parse_arguments.cache_clear()
        self.invoke(envelope(SHORT), "--map", "5h=../../" + PRIVATE)
        self.assertEqual(glm_usage.parse_arguments.cache_info().currsize, 0)

    def test_cached_mapping_cannot_redirect_a_later_observation(self):
        glm_usage.parse_arguments.cache_clear()
        self.addCleanup(glm_usage.parse_arguments.cache_clear)
        args = ("--map", "5h=short")
        _, mappings = glm_usage.parse_arguments(args)
        with self.assertRaises(TypeError):
            mappings["5h"] = "another-job"
        self.invoke(
            envelope(SHORT),
            *args,
            expected={"short": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )

    def test_cached_arguments_cannot_enable_fetch_for_a_later_observation(self):
        glm_usage.parse_arguments.cache_clear()
        self.addCleanup(glm_usage.parse_arguments.cache_clear)
        args, _ = glm_usage.parse_arguments(())
        with self.assertRaises(AttributeError):
            args.fetch = True
        self.invoke(
            envelope(SHORT),
            expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )
        self.https.assert_not_called()

    def test_rejected_map_preserves_cached_valid_arguments(self):
        glm_usage.parse_arguments.cache_clear()
        self.addCleanup(glm_usage.parse_arguments.cache_clear)
        glm_usage.parse_arguments(MAPS)
        with self.assertRaises(glm_usage.QuotaError):
            glm_usage.parse_arguments(("--map", "daily=short"))
        self.assertEqual(glm_usage.parse_arguments.cache_info().currsize, 1)
        glm_usage.parse_arguments(MAPS)
        self.assertEqual(glm_usage.parse_arguments.cache_info().hits, 1)

    def test_rejected_map_explains_the_argument_not_the_response(self):
        for args in (
            ("--map", "daily=short"),
            ("--map", "5h"),
            ("--map", "5h="),
            ("--map", "5h=short=" + PRIVATE),
            ("--map", "5h=../../" + PRIVATE),
            ("--map", "5h=short", "--map", "weekly=short"),
            ("--map", "5h=short", "--map", "5h=other"),
        ):
            with self.subTest(args=args):
                self.invoke(envelope(SHORT), *args, reason="--map 5h=WINDOW")
                self.invoke(envelope(SHORT), "--fetch", *args, reason="--map 5h=WINDOW")
        self.stdin.buffer.read.assert_not_called()
        self.https.assert_not_called()

    @unittest.skipIf(glm_usage.WINDOWS, "Windows has no signal timers.")
    def test_inactive_interval_timer_does_not_force_a_threaded_fetch(self):
        self.mock(
            "glm_usage.signal.getitimer", create=True, return_value=(0.0, 4.0)
        )
        self.mock("glm_usage.signal.getsignal", return_value=glm_usage.signal.SIG_DFL)
        self.mock(
            "glm_usage.signal.pthread_sigmask", create=True, return_value=set()
        )
        alarm = self.mock("glm_usage.signal.alarm", create=True)
        self.assertFalse(glm_usage.alarm_in_use())
        with patch.object(glm_usage, "windows_fetch") as threaded:
            self.invoke(
                envelope(SHORT),
                "--fetch",
                expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
            )
        threaded.assert_not_called()
        alarm.assert_any_call(10)

    def test_fetch_does_not_displace_an_existing_alarm(self):
        self.mock(
            "glm_usage.signal.getitimer", create=True, return_value=(4.0, 0.0)
        )
        alarm = self.mock("glm_usage.signal.alarm", create=True)
        handler = self.mock("glm_usage.signal.signal")
        self.invoke(
            envelope(SHORT),
            "--fetch",
            expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )
        alarm.assert_not_called()
        handler.assert_not_called()

    def test_fetch_falls_back_when_signal_alarm_is_unavailable_in_thread(self):
        self.mock("glm_usage.signal.signal", side_effect=ValueError("not main thread"))
        alarm = self.mock("glm_usage.signal.alarm", create=True)
        with patch.object(glm_usage, "WINDOWS", False), patch.object(
            glm_usage, "alarm_in_use", return_value=False
        ):
            self.invoke(
                envelope(SHORT),
                "--fetch",
                expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
            )
        alarm.assert_not_called()

    @unittest.skipIf(glm_usage.WINDOWS, "Windows has no signal mask.")
    def test_fetch_keeps_a_deadline_when_sigalrm_is_blocked(self):
        alarm = self.mock("glm_usage.signal.alarm")
        previous = glm_usage.signal.pthread_sigmask(
            glm_usage.signal.SIG_BLOCK, {glm_usage.signal.SIGALRM}
        )
        self.addCleanup(
            glm_usage.signal.pthread_sigmask, glm_usage.signal.SIG_SETMASK, previous
        )
        self.invoke(
            envelope(SHORT),
            "--fetch",
            expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )
        alarm.assert_not_called()

    @unittest.skipIf(glm_usage.WINDOWS, "Windows has no SIGALRM.")
    def test_deadline_while_stopping_the_alarm_restores_the_handler(self):
        def alarm(seconds):
            if seconds == 0:
                glm_usage.deadline()

        previous = glm_usage.signal.SIG_DFL
        self.mock("glm_usage.alarm_in_use", return_value=False)
        self.mock("glm_usage.signal.alarm", side_effect=alarm)
        handler = self.mock("glm_usage.signal.signal", return_value=previous)
        self.invoke(envelope(SHORT), "--fetch", reason="timed out")
        self.assertEqual(handler.call_count, 2)
        handler.assert_called_with(glm_usage.signal.SIGALRM, previous)

    def test_delayed_fetch_keeps_the_original_plan_key(self):
        raw = json.dumps(envelope(SHORT)).encode()
        self.response.read.return_value = raw

        class Pending:
            def __init__(self, work):
                self.work = work

            def result(self, timeout):
                glm_usage.os.environ["ZAI_CODING_PLAN_KEY"] = "another-job-key"
                return self.work()

        with patch.object(glm_usage, "background", Pending):
            self.assertEqual(glm_usage.windows_fetch(10), raw)
        self.connection.request.assert_called_once_with(
            "GET", "/api/monitor/usage/quota/limit", headers={"Authorization": KEY}
        )

    def test_timed_out_fetch_does_not_send_the_key_after_connecting(self):
        jobs = []

        def block(*args, **kwargs):
            connecting.set()
            given_up.wait(5)
            return self.connection

        class Pending:
            def result(self, timeout):
                raise glm_usage.FutureTimeout(PRIVATE)

        self.response.read.return_value = json.dumps(envelope(SHORT)).encode()
        with ThreadPoolExecutor(1) as pool:

            def start(work):
                jobs.append(pool.submit(work))
                self.assertTrue(connecting.wait(5))
                return Pending()

            # Before the connection is listed, and while it connects.
            for step in (self.https, self.connection.connect):
                connecting, given_up = threading.Event(), threading.Event()
                step.side_effect = block
                with patch.object(glm_usage, "background", start):
                    with self.assertRaises(glm_usage.FutureTimeout):
                        glm_usage.windows_fetch(10)
                given_up.set()
                self.assertIsInstance(jobs.pop().exception(5), TimeoutError)
                self.connection.request.assert_not_called()
                step.side_effect = None

    def test_interrupted_wait_does_not_send_the_key_later(self):
        jobs = []

        class Pending:
            def result(self, timeout):
                raise InterruptedError(PRIVATE)

        def start(work):
            jobs.append(work)
            return Pending()

        with patch.object(glm_usage, "background", start):
            with self.assertRaises(InterruptedError):
                glm_usage.windows_fetch(10)
        with self.assertRaises(TimeoutError):
            jobs[0]()
        self.connection.request.assert_not_called()

    def test_abandoned_fetch_does_not_connect_after_caller_gives_up(self):
        jobs = []

        class Pending:
            def result(self, timeout):
                raise glm_usage.FutureTimeout(PRIVATE)

        def start(work):
            jobs.append(work)
            return Pending()

        with patch.object(glm_usage, "background", start):
            with self.assertRaises(glm_usage.FutureTimeout):
                glm_usage.windows_fetch(10)
        with self.assertRaises(TimeoutError):
            jobs[0]()
        self.connection.connect.assert_not_called()
        self.connection.request.assert_not_called()

    def test_failed_fetch_is_not_closed_again_by_its_wait(self):
        self.connection.request.side_effect = InterruptedError(PRIVATE)
        with ThreadPoolExecutor(1) as pool, patch.object(glm_usage, "background", pool.submit):
            with self.assertRaises(InterruptedError):
                glm_usage.windows_fetch(10)
        self.connection.close.assert_called_once_with()

    def test_keyboard_interrupt_closes_a_connected_fetch(self):
        class Pending:
            def result(self, timeout):
                raise KeyboardInterrupt(PRIVATE)

        def fetching(connections=None, *, key=None):
            connections.append(self.connection)

        def start(work):
            work()
            return Pending()

        with patch.object(glm_usage, "fetch", fetching), patch.object(
            glm_usage, "background", start
        ):
            with self.assertRaises(KeyboardInterrupt):
                glm_usage.windows_fetch(10)
        self.connection.close.assert_called_once_with()

    def test_wait_ended_by_a_signal_handler_closes_a_connected_fetch(self):
        def fetching(connections=None, *, key=None):
            connections.append(self.connection)

        for ending in (SystemExit, glm_usage.Deadline):

            class Pending:
                def result(self, timeout):
                    raise ending(PRIVATE)

            def start(work):
                work()
                return Pending()

            self.connection.close.reset_mock()
            self.connection.auto_open = 1
            with self.subTest(ending=ending), patch.object(
                glm_usage, "fetch", fetching
            ), patch.object(glm_usage, "background", start):
                with self.assertRaises(ending):
                    glm_usage.windows_fetch(10)
                self.assertEqual(self.connection.auto_open, 0)
                self.connection.close.assert_called_once_with()

    def test_interrupted_wait_closes_a_connected_fetch(self):
        class Pending:
            def result(self, timeout):
                raise InterruptedError(PRIVATE)

        def fetching(connections=None, *, key=None):
            connections.append(self.connection)

        def start(work):
            work()
            return Pending()

        with patch.object(glm_usage, "fetch", fetching), patch.object(
            glm_usage, "background", start
        ):
            with self.assertRaises(InterruptedError):
                glm_usage.windows_fetch(10)
        self.assertEqual(self.connection.auto_open, 0)
        self.connection.close.assert_called_once_with()

    def test_windows_result_timeout_closes_the_connection(self):
        class Pending:
            def result(self, timeout):
                raise glm_usage.FutureTimeout(PRIVATE)

        def fetching(connections=None, *, key=None):
            if connections is not None:
                connections.append(self.connection)

        def start(work):
            work()
            return Pending()

        with patch.object(glm_usage, "WINDOWS", True), patch.object(
            glm_usage, "fetch", fetching
        ), patch.object(glm_usage, "background", start):
            self.invoke(envelope(SHORT), "--fetch", reason="timed out")
        self.connection.close.assert_called_once_with()

    def test_windows_timeout_survives_connection_close_error(self):
        class Pending:
            def result(self, timeout):
                raise glm_usage.FutureTimeout(PRIVATE)

        def fetching(connections=None, *, key=None):
            connections.append(self.connection)

        def start(work):
            work()
            return Pending()

        self.connection.close.side_effect = OSError(PRIVATE)
        with patch.object(glm_usage, "WINDOWS", True), patch.object(
            glm_usage, "fetch", fetching
        ), patch.object(glm_usage, "background", start):
            self.invoke(envelope(SHORT), "--fetch", reason="timed out")
        self.connection.close.assert_called_once_with()

    def test_windows_timeout_survives_connection_close_http_error(self):
        class Pending:
            def result(self, timeout):
                raise glm_usage.FutureTimeout(PRIVATE)

        def fetching(connections=None, *, key=None):
            connections.append(self.connection)

        def start(work):
            work()
            return Pending()

        self.connection.close.side_effect = glm_usage.http.client.HTTPException(PRIVATE)
        with patch.object(glm_usage, "WINDOWS", True), patch.object(
            glm_usage, "fetch", fetching
        ), patch.object(glm_usage, "background", start):
            self.invoke(envelope(SHORT), "--fetch", reason="timed out")
        self.connection.close.assert_called_once_with()

    def test_quota_redirect_says_to_check_the_endpoint_before_retrying(self):
        for status in (301, 302, 303, 307, 308):
            with self.subTest(status=status):
                self.connection.request.reset_mock()
                self.response.status = status
                self.invoke(
                    envelope(SHORT),
                    "--fetch",
                    reason="The quota endpoint returned a redirect. Check Z.ai's quota API documentation before retrying.",
                )
                self.connection.request.assert_called_once()
        self.response.read.assert_not_called()

    def test_reject_redirect_http_error_partial_oversize_timeout(self):
        for status in (302, 307, 400, 401, 500):
            self.response.status = status
            self.invoke(envelope(SHORT), "--fetch")
        self.response.read.assert_not_called()
        self.assertEqual(self.connection.request.call_count, 5)
        self.response.status = 200
        self.response.length = glm_usage.MAX_BYTES + 1
        self.invoke(envelope(SHORT), "--fetch")
        self.response.read.assert_not_called()
        self.response.length = 5
        self.invoke(envelope(SHORT), "--fetch")
        self.response.length = None
        self.response.read.side_effect = TimeoutError(PRIVATE)
        self.invoke(envelope(SHORT), "--fetch")
        self.assertEqual(self.connection.close.call_count, 8)

    def test_connection_closed_mid_response_says_it_was_cut_short(self):
        data = envelope(SHORT, WEEK)
        self.response.length = len(json.dumps(data).encode()) + 1
        for windows in (False, True):
            with self.subTest(windows=windows), patch.object(glm_usage, "WINDOWS", windows):
                self.invoke(data, "--fetch", *MAPS, reason="cut short")
        self.assertEqual(self.connection.request.call_count, 2)
        self.assertEqual(self.connection.close.call_count, 2)

    def test_chunked_response_cut_short_says_it_was_cut_short(self):
        incomplete = glm_usage.http.client.IncompleteRead(PRIVATE.encode())
        self.response.read.side_effect = incomplete
        with self.assertRaises(glm_usage.QuotaError) as failure:
            glm_usage.fetch()
        self.assertIs(failure.exception.__context__, incomplete)
        self.invoke(envelope(SHORT, WEEK), "--fetch", *MAPS, reason="cut short")
        self.assertEqual(self.connection.close.call_count, 2)

    def test_oversized_chunked_partial_body_says_it_is_too_large(self):
        self.response.read.side_effect = glm_usage.http.client.IncompleteRead(
            b" " * (glm_usage.MAX_BYTES + 1)
        )
        self.invoke(envelope(SHORT), "--fetch", reason="too large")
        self.connection.close.assert_called_once_with()

    def test_connection_close_error_preserves_the_quota_result(self):
        self.connection.close.side_effect = OSError(PRIVATE)
        self.response.status = 401
        self.invoke(envelope(SHORT), "--fetch", reason="Set ZAI_CODING_PLAN_KEY")
        self.response.status = 200
        self.response.read.side_effect = TimeoutError(PRIVATE)
        self.invoke(envelope(SHORT), "--fetch", reason="timed out")
        self.response.read.side_effect = None
        self.invoke(
            envelope(SHORT),
            "--fetch",
            expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )
        self.assertEqual(self.connection.close.call_count, 3)

    def test_http_cleanup_error_preserves_the_quota_result(self):
        self.connection.close.side_effect = glm_usage.http.client.HTTPException(PRIVATE)
        self.invoke(
            envelope(SHORT),
            "--fetch",
            expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )
        self.response.status = 401
        self.invoke(envelope(SHORT), "--fetch", reason="Set ZAI_CODING_PLAN_KEY")
        self.assertEqual(self.connection.close.call_count, 2)

    def test_deadline_during_cleanup_preserves_the_quota_result(self):
        self.connection.close.side_effect = glm_usage.deadline
        self.invoke(
            envelope(SHORT),
            "--fetch",
            expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )
        self.response.status = 401
        self.invoke(envelope(SHORT), "--fetch", reason="Set ZAI_CODING_PLAN_KEY")
        self.assertEqual(self.connection.close.call_count, 2)

    def test_interrupted_request_write_names_the_interruption(self):
        self.connection.request.side_effect = InterruptedError(PRIVATE)
        for args in (("--fetch",), ("--fetch", "--summary"), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(envelope(SHORT), *args, reason="interrupted. Try again")
        self.assertEqual(self.connection.close.call_count, 3)
        self.response.read.assert_not_called()

    def test_empty_fetch_body_is_no_reading_not_a_response_to_check(self):
        for length in (0, None):
            with self.subTest(length=length):
                self.response.length = length
                self.invoke(b"", "--fetch", reason="Try again later")
                self.invoke(b"", "--fetch", *MAPS, reason="Try again later")
        self.assertEqual(self.connection.close.call_count, 4)

    def test_numbers_are_not_scanned_again_after_json_parsing(self):
        details = [{"modelCode": "search", "usage": count} for count in range(100)]
        row = dict(MCP, usageDetails=details)
        raw = json.dumps(envelope(row, SHORT)).encode()
        fullmatch = glm_usage.re.fullmatch
        with patch.object(glm_usage.re, "fullmatch", wraps=fullmatch) as scan:
            rows = glm_usage.limits(raw)
        self.assertEqual(rows[0], row)
        self.assertEqual(scan.call_count, 0)

    def test_repeated_string_values_are_kept_once(self):
        details = [{"modelCode": "search", "usage": count} for count in range(100)]
        raw = json.dumps(envelope(dict(MCP, usageDetails=details))).encode()
        rows = glm_usage.limits(raw)
        names = [item["modelCode"] for item in rows[0]["usageDetails"]]
        self.assertEqual(len(names), 100)
        self.assertEqual(len({id(name) for name in names}), 1)
        self.assertEqual(glm_usage.short_string.cache_info().maxsize, 32)

    def test_repeated_long_string_values_are_kept_once_per_response(self):
        for name in ("m" * 1000, "\u00e9" * 200):
            with self.subTest(name=name[:1]):
                details = [{"modelCode": name, "usage": count} for count in range(100)]
                raw = json.dumps(envelope(dict(MCP, usageDetails=details))).encode()
                rows = glm_usage.limits(raw)
                names = [item["modelCode"] for item in rows[0]["usageDetails"]]
                self.assertEqual(names, [name] * 100)
                self.assertEqual(len({id(kept) for kept in names}), 1)
                self.assertEqual(glm_usage.long_string.cache_info().currsize, 0)
                with self.assertRaises(json.JSONDecodeError):
                    glm_usage.limits(raw + b"{")
                self.assertEqual(glm_usage.long_string.cache_info().currsize, 0)

    def test_provider_text_is_not_retained_after_its_response(self):
        glm_usage.short_string.cache_clear()
        self.addCleanup(glm_usage.short_string.cache_clear)
        raw = json.dumps(envelope(SHORT)).encode()
        self.assertEqual(len(glm_usage.limits(raw)), 1)
        self.assertEqual(glm_usage.short_string.cache_info().currsize, 0)
        with self.assertRaises(json.JSONDecodeError):
            glm_usage.limits(raw + b"{")
        self.assertEqual(glm_usage.short_string.cache_info().currsize, 0)

    def test_repeated_field_names_are_kept_once(self):
        field = "modelCode"
        keys = [(field + str(count))[:len(field)] for count in range(100)]
        rows = [glm_usage.unique([(name, "search")]) for name in keys]
        kept = [next(iter(row)) for row in rows]
        self.assertEqual(len({id(key) for key in kept}), 1)

    def test_repeated_field_names_are_checked_for_surrogates_once(self):
        checks = []

        class CountingName(str):
            def encode(self, *args):
                checks.append(None)
                return super().encode(*args)

        glm_usage.short_string.cache_clear()
        self.addCleanup(glm_usage.short_string.cache_clear)
        for count in range(100):
            row = glm_usage.unique([(CountingName("modelCode"), count)])
            self.assertEqual(row, {"modelCode": count})
        self.assertEqual(len(checks), 1)

    def test_long_ascii_text_is_not_encoded_to_find_surrogates(self):
        checks = []

        class CountingName(str):
            def encode(self, *args):
                checks.append(None)
                return super().encode(*args)

        name = "m" * 65
        for count in range(100):
            row = glm_usage.unique([(CountingName(name), count)])
            self.assertEqual(row, {name: count})
        self.assertEqual(len(checks), 0)
        for pair in ((name + "\ud800", 1), ("msg", name + "\ud800")):
            with self.assertRaises(json.JSONDecodeError):
                glm_usage.unique([pair])
        self.assertEqual(glm_usage.unique([("msg", name + "\u00e9")]), {"msg": name + "\u00e9"})

    def test_recurring_model_names_survive_larger_usage_details(self):
        glm_usage.short_string.cache_clear()
        self.addCleanup(glm_usage.short_string.cache_clear)
        names = ["model-" + str(count) for count in range(16)]
        details = [
            {"modelCode": name, "usage": count}
            for count, name in enumerate(names * 100)
        ]
        raw = json.dumps(envelope(dict(MCP, usageDetails=details))).encode()
        rows = glm_usage.limits(raw)
        actual = [item["modelCode"] for item in rows[0]["usageDetails"]]
        self.assertEqual(actual, names * 100)
        self.assertEqual(len({id(name) for name in actual}), 16)

    def test_integer_percentages_do_not_build_fractions(self):
        raw = json.dumps(envelope(SHORT, WEEK)).encode()
        with patch.object(glm_usage, "Fraction", create=True) as fraction:
            windows = glm_usage.readings(glm_usage.limits(raw), NOW)
        self.assertEqual(
            windows,
            {
                "5h": {"remaining_bps": 8765, "reset_at": NOW + 600},
                "weekly": {"remaining_bps": 0, "reset_at": NOW + 4 * 86400},
            },
        )
        self.assertEqual(fraction.call_count, 0)

    def test_fractional_percentages_do_not_build_fractions(self):
        raw = json.dumps(envelope(SHORT)).encode()
        with patch.object(glm_usage, "Fraction", create=True) as fraction:
            for _ in range(100):
                windows = glm_usage.readings(glm_usage.limits(raw), NOW)
                self.assertEqual(
                    windows, {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}}
                )
        self.assertEqual(fraction.call_count, 0)

    def test_repeated_periods_build_one_lookup_for_fresh_resets(self):
        glm_usage.quota_period.cache_clear()
        self.addCleanup(glm_usage.quota_period.cache_clear)
        for offset in range(100):
            reset = NOW + 600 + offset
            raw = json.dumps(envelope(dict(SHORT, nextResetTime=reset * 1000))).encode()
            self.assertEqual(
                glm_usage.readings(glm_usage.limits(raw), NOW + offset),
                {"5h": {"remaining_bps": 8765, "reset_at": reset}},
            )
        info = glm_usage.quota_period.cache_info()
        self.assertEqual(info.misses, 1)
        self.assertEqual(info.hits, 99)
        self.assertEqual(info.maxsize, 8)

    def test_repeated_percentages_build_one_decimal_for_fresh_readings(self):
        glm_usage.number.cache_clear()
        self.addCleanup(glm_usage.number.cache_clear)
        raw = json.dumps(envelope(SHORT)).encode()
        for offset in range(100):
            windows = glm_usage.readings(glm_usage.limits(raw), NOW + offset)
            self.assertEqual(
                windows, {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}}
            )
        info = glm_usage.number.cache_info()
        self.assertEqual(info.misses, 1)
        self.assertEqual(info.hits, 99)
        self.assertEqual(info.maxsize, 8)

    def test_repeated_resets_are_converted_once_for_fresh_readings(self):
        glm_usage.reset_seconds.cache_clear()
        self.addCleanup(glm_usage.reset_seconds.cache_clear)
        raw = json.dumps(envelope(SHORT)).encode()
        for offset in range(100):
            windows = glm_usage.readings(glm_usage.limits(raw), NOW + offset)
            self.assertEqual(
                windows, {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}}
            )
        info = glm_usage.reset_seconds.cache_info()
        self.assertEqual(info.misses, 1)
        self.assertEqual(info.hits, 99)
        self.assertEqual(info.maxsize, 8)

    def test_repeated_percentages_calculate_remaining_once_for_fresh_resets(self):
        glm_usage.remaining_bps.cache_clear()
        self.addCleanup(glm_usage.remaining_bps.cache_clear)
        for offset in range(100):
            reset = NOW + 600 + offset
            raw = json.dumps(envelope(dict(SHORT, nextResetTime=reset * 1000))).encode()
            windows = glm_usage.readings(glm_usage.limits(raw), NOW + offset)
            self.assertEqual(
                windows, {"5h": {"remaining_bps": 8765, "reset_at": reset}}
            )
        info = glm_usage.remaining_bps.cache_info()
        self.assertEqual(info.misses, 1)
        self.assertEqual(info.hits, 99)
        self.assertEqual(info.maxsize, 8)

    def test_repeated_integers_are_converted_once_for_fresh_readings(self):
        glm_usage.integer.cache_clear()
        self.addCleanup(glm_usage.integer.cache_clear)
        raw = json.dumps(envelope(dict(SHORT, percentage=0))).encode()
        for offset in range(100):
            windows = glm_usage.readings(glm_usage.limits(raw), NOW + offset)
            self.assertEqual(
                windows, {"5h": {"remaining_bps": 10000, "reset_at": NOW + 600}}
            )
        info = glm_usage.integer.cache_info()
        self.assertEqual(info.misses, 5)
        self.assertEqual(info.hits, 495)
        self.assertEqual(info.maxsize, 128)

    def test_repeated_float_tokens_build_one_wrapper_for_fresh_responses(self):
        glm_usage.real.cache_clear()
        self.addCleanup(glm_usage.real.cache_clear)
        details = [{"usage": 0.5} for _ in range(100)]
        with patch.object(glm_usage, "Real", wraps=glm_usage.Real) as make_real:
            for offset in range(10):
                row = dict(MCP, usageDetails=details, remaining=offset)
                raw = json.dumps(envelope(row)).encode()
                rows = glm_usage.limits(raw)
                self.assertEqual(rows[0]["remaining"], offset)
                self.assertEqual(len(rows[0]["usageDetails"]), 100)
                self.assertTrue(all(
                    item["usage"].text == "0.5" for item in rows[0]["usageDetails"]
                ))
        self.assertEqual(make_real.call_count, 1)
        self.assertEqual(glm_usage.real.cache_info().maxsize, 32)

    def test_recurring_float_tokens_survive_larger_usage_details(self):
        glm_usage.real.cache_clear()
        self.addCleanup(glm_usage.real.cache_clear)
        details = [{"usage": count + 0.5} for count in range(16)] * 100
        raw = json.dumps(envelope(dict(MCP, usageDetails=details))).encode()
        with patch.object(glm_usage, "Real", wraps=glm_usage.Real) as make_real:
            rows = glm_usage.limits(raw)
        self.assertEqual(
            [item["usage"].text for item in rows[0]["usageDetails"]],
            [str(count + 0.5) for count in range(16)] * 100,
        )
        self.assertEqual(make_real.call_count, 16)

    def test_repeated_long_float_tokens_build_one_wrapper_per_response(self):
        token = "0." + "1" * 1000
        details = [{"usage": 0.5} for _ in range(100)]
        raw = json.dumps(envelope(dict(MCP, usageDetails=details))).encode()
        raw = raw.replace(b"0.5", token.encode())
        with patch.object(glm_usage, "Real", wraps=glm_usage.Real) as make_real:
            first = glm_usage.limits(raw)[0]["usageDetails"]
            self.assertEqual([item["usage"].text for item in first], [token] * 100)
            make_real.assert_called_once_with(token)
            second = glm_usage.limits(raw)[0]["usageDetails"]
        self.assertEqual(make_real.call_count, 2)
        self.assertIsNot(first[0]["usage"], second[0]["usage"])

    def test_concurrent_response_does_not_split_repeated_long_tokens(self):
        token, between = "0." + "1" * 100, "0." + "2" * 100
        details = [{"modelCode": "m" * 100, "usage": usage} for usage in (0.5, 0.25, 0.5)]
        raw = json.dumps(envelope(dict(MCP, usageDetails=details))).encode()
        raw = raw.replace(b"0.5", token.encode()).replace(b"0.25", between.encode())
        other = json.dumps(envelope(SHORT)).encode()
        make_real = glm_usage.Real
        jobs = []
        with ThreadPoolExecutor(1) as pool:

            def build(text):
                if text == between:
                    jobs.append(pool.submit(glm_usage.limits, other))
                    wait(jobs, 0.5)  # Times out when the other response has to wait its turn.
                return make_real(text)

            with patch.object(glm_usage, "Real", build):
                items = glm_usage.limits(raw)[0]["usageDetails"]
                self.assertEqual(len(jobs[0].result(5)), 1)
        self.assertEqual([item["usage"].text for item in items], [token, between, token])
        self.assertIs(items[0]["usage"], items[2]["usage"])
        self.assertIs(items[0]["modelCode"], items[2]["modelCode"])

    def test_oversized_unused_float_tokens_are_not_retained_in_cache(self):
        glm_usage.real.cache_clear()
        self.addCleanup(glm_usage.real.cache_clear)
        for digit in range(1, 9):
            token = "0." + str(digit) * 10000
            raw = json.dumps(envelope(dict(MCP, usage=0.5))).encode()
            raw = raw.replace(b"0.5", token.encode())
            rows = glm_usage.limits(raw)
            self.assertEqual(rows[0]["usage"].text, token)
        self.assertEqual(glm_usage.real.cache_info().currsize, 0)
        raw = json.dumps(envelope(SHORT)).encode().replace(b"12.345", token.encode())
        with self.assertRaises(glm_usage.QuotaError):
            glm_usage.readings(glm_usage.limits(raw), NOW)

    def test_cached_float_cannot_change_a_later_quota_reading(self):
        glm_usage.real.cache_clear()
        self.addCleanup(glm_usage.real.cache_clear)
        raw = json.dumps(envelope(SHORT)).encode()
        token = glm_usage.limits(raw)[0]["percentage"]
        with self.assertRaises(AttributeError):
            token.text = "0"
        self.assertEqual(
            glm_usage.readings(glm_usage.limits(raw), NOW),
            {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )

    def test_unused_floats_do_not_build_decimals(self):
        details = [{"modelCode": "search", "usage": count + 0.5} for count in range(100)]
        raw = json.dumps(envelope(dict(MCP, usageDetails=details), SHORT)).encode()
        with patch.object(glm_usage, "number", wraps=glm_usage.number) as parse_decimal:
            windows = glm_usage.readings(glm_usage.limits(raw), NOW)
        self.assertEqual(windows, {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}})
        self.assertEqual(parse_decimal.call_count, 1)

    def test_missing_or_mistyped_limits_section_is_no_reading(self):
        for bad in (
            dict(envelope(SHORT), data=None),
            dict(envelope(SHORT), data={}),
            dict(envelope(SHORT), data={"limits": {}}),
        ):
            with self.subTest(bad=bad):
                self.invoke(bad, reason="did not return a reading")
                self.invoke(bad, "--summary", reason="did not return a reading")
                self.invoke(bad, "--fetch", *MAPS, reason="did not return a reading")

    def test_row_disabled_flag_is_read_once_for_each_row(self):
        class CountingRow(dict):
            def get(self, key, default=None):
                if key == "disabled":
                    self.reads += 1
                return super().get(key, default)

        raw = json.dumps(envelope(WEEK, SHORT)).encode()
        rows = []
        for row in glm_usage.limits(raw):
            counted = CountingRow(row)
            counted.reads = 0
            rows.append(counted)
        windows = glm_usage.readings(rows, NOW)
        self.assertEqual(
            windows,
            {
                "5h": {"remaining_bps": 8765, "reset_at": NOW + 600},
                "weekly": {"remaining_bps": 0, "reset_at": NOW + 4 * 86400},
            },
        )
        self.assertEqual([row.reads for row in rows], [1, 1])

    def test_summary_reads_each_reset_once(self):
        class CountingRow(dict):
            reads = 0

            def get(self, key, default=None):
                if key == "nextResetTime":
                    self.reads += 1
                return super().get(key, default)

        for reset, state, reset_at in (
            (None, "unused", None),
            (NOW * 1000, "reset_elapsed", None),
            ((NOW + 600) * 1000, "reported", NOW + 600),
        ):
            with self.subTest(reset=reset):
                row = CountingRow(SHORT, percentage=0, nextResetTime=reset)
                for offset in range(10):
                    self.assertEqual(
                        glm_usage.readings([row], NOW + offset, summary=True),
                        {
                            "5h": {
                                "state": state,
                                "remaining_bps": 10000,
                                "reset_at": reset_at,
                            },
                            "weekly": {"state": "missing"},
                        },
                    )
                self.assertEqual(row.reads, 10)

    def test_row_type_is_read_once_for_each_row(self):
        class CountingRow(dict):
            def __getitem__(self, key):
                if key == "type":
                    self.reads += 1
                return super().__getitem__(key)

        raw = json.dumps(envelope(WEEK, MCP, SHORT)).encode()
        rows = []
        for row in glm_usage.limits(raw):
            counted = CountingRow(row)
            counted.reads = 0
            rows.append(counted)
        windows = glm_usage.readings(rows, NOW)
        self.assertEqual(
            windows,
            {
                "5h": {"remaining_bps": 8765, "reset_at": NOW + 600},
                "weekly": {"remaining_bps": 0, "reset_at": NOW + 4 * 86400},
            },
        )
        self.assertEqual([row.reads for row in rows], [1, 1, 1])

    def test_limits_rejects_non_utf8_bom_and_lone_surrogates(self):
        text = json.dumps(envelope(SHORT))
        for bad in (
            text.encode("utf-8-sig"),
            text.encode("utf-16"),
            text.encode("utf-16-le"),
            text.encode("utf-16-be"),
            text.encode("utf-32"),
            text.encode("utf-32-le"),
            text.encode("utf-32-be"),
            text.encode("utf-8").replace(PRIVATE.encode(), b"\xed\xa0\x80"),
        ):
            with self.subTest(prefix=bad[:8]):
                with self.assertRaises((UnicodeDecodeError, json.JSONDecodeError)):
                    glm_usage.limits(bad)
                self.invoke(bad)

    def test_escaped_lone_surrogates_in_json_fields_are_rejected(self):
        raw = json.dumps(envelope(SHORT)).encode()
        for bad in (
            raw.replace(PRIVATE.encode(), b"\\ud800"),
            raw.replace(PRIVATE.encode(), b"\\udfff"),
            raw.replace(b'"msg"', b'"\\ud800"'),
        ):
            for args in ((), ("--summary",), ("--fetch",) + MAPS):
                with self.subTest(bad=bad, args=args):
                    self.invoke(bad, *args, reason="not valid JSON")
        self.invoke(
            raw.replace(PRIVATE.encode(), b"\\ud83d\\ude00"),
            expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )

    def test_escaped_lone_surrogate_in_array_is_rejected(self):
        raw = json.dumps(dict(envelope(SHORT), msg=[["\ud800"]])).encode()
        for args in ((), ("--summary",), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(raw, *args, reason="not valid JSON")

    def test_isolated_cli_stdin_display(self):
        snapshot = envelope(dict(SHORT, nextResetTime=None))
        child = subprocess.run(
            [sys.executable, "-I", "-B", "-S", glm_usage.__file__],
            input=json.dumps(snapshot).encode(),
            capture_output=True,
            env={},
            timeout=5,
        )
        self.assertEqual(child.returncode, 0, child.stderr)
        self.assertEqual(child.stderr, b"")
        self.assertNotIn(PRIVATE.encode(), child.stdout)
        self.assertEqual(
            json.loads(child.stdout)["windows"],
            {
                "5h": {"remaining_bps": 8765, "reset_at": None},
            },
        )

    def test_closed_stdout_is_reported_on_stderr_without_a_traceback(self):
        class Closed:
            def write(self, _):
                pass

            def flush(self):
                raise BrokenPipeError(PRIVATE)

        self.stdin.buffer.read.return_value = json.dumps(envelope(SHORT)).encode()
        err = io.StringIO()
        with redirect_stdout(Closed()), redirect_stderr(err):
            code = glm_usage.main([])
        self.assertEqual(code, 1)
        self.assertIn("standard output", err.getvalue())
        self.assertNotIn(PRIVATE, err.getvalue())

        closed = io.StringIO()
        closed.close()
        err = io.StringIO()
        with redirect_stdout(closed), redirect_stderr(err):
            code = glm_usage.main([])
        self.assertEqual(code, 1)
        self.assertIn("standard output", err.getvalue())
        self.assertNotIn(PRIVATE, err.getvalue())

    def test_stdout_pipe_without_a_reader_exits_one_with_only_the_fixed_message(self):
        read_end, write_end = os.pipe()
        os.close(read_end)
        self.addCleanup(os.close, write_end)
        child = subprocess.run(
            [sys.executable, "-I", "-B", "-S", glm_usage.__file__],
            input=json.dumps(envelope(SHORT)).encode(),
            stdout=write_end,
            stderr=subprocess.PIPE,
            env={},
            timeout=5,
        )
        self.assertEqual(child.returncode, 1, child.stderr)
        self.assertEqual(
            child.stderr.strip(),
            b"Could not write the quota result to standard output. Check the output destination and try again."
        )

    def test_missing_stdout_is_reported_on_stderr_and_fails(self):
        self.stdin.buffer.read.return_value = json.dumps(envelope(SHORT)).encode()
        err = io.StringIO()
        with patch.object(glm_usage.sys, "stdout", None), redirect_stderr(err):
            code = glm_usage.main([])
        self.assertEqual(code, 1)
        self.assertIn("Check the output destination and try again.", err.getvalue())
        self.assertNotIn(PRIVATE, err.getvalue())

    def test_idle_stdin_does_not_wait_forever(self):
        class Pending:
            def result(self, timeout):
                raise glm_usage.FutureTimeout(PRIVATE)

        with patch.object(glm_usage, "background", lambda work: Pending()):
            self.invoke(envelope(SHORT), reason="timed out")
            self.invoke(envelope(SHORT), "--summary", reason="timed out")
            self.invoke(envelope(SHORT), *MAPS, reason="timed out")
        self.stdin.buffer.read.assert_not_called()

    def test_stdin_replacement_cannot_bypass_stream_validation(self):
        descriptor = self.stdin.fileno.return_value
        with tempfile.TemporaryFile(mode="w+") as other:
            json.dump(envelope(WEEK), other)
            other.seek(0)

            def fileno():
                glm_usage.sys.stdin = other
                return descriptor

            self.stdin.fileno.side_effect = fileno
            with patch.object(glm_usage.sys, "stdin", self.stdin):
                self.invoke(
                    envelope(SHORT),
                    expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
                )
            self.assertEqual(other.tell(), 0)
        self.stdin.buffer.read.assert_called_once_with(glm_usage.MAX_BYTES + 1)

    def test_abandoned_stdin_read_does_not_consume_later_input(self):
        for ending in (glm_usage.FutureTimeout, InterruptedError, KeyboardInterrupt):
            work = []

            class Pending:
                def result(self, timeout):
                    raise ending(PRIVATE)

            def start(read):
                work.append(read)
                return Pending()

            reason = "timed out" if ending is glm_usage.FutureTimeout else "interrupted"
            with self.subTest(ending=ending), patch.object(glm_usage, "background", start):
                self.invoke(envelope(SHORT), reason=reason)
            self.stdin.buffer.read.return_value = json.dumps(envelope(WEEK)).encode()
            with patch.object(glm_usage.sys, "stdin") as other:
                self.assertEqual(work[0](), b"")
                other.buffer.read.assert_not_called()
            self.stdin.buffer.read.assert_not_called()

    @unittest.skipIf(glm_usage.WINDOWS, "Windows already reads the descriptor once.")
    def test_stdin_descriptor_is_read_once_per_check(self):
        self.stdin.fileno.reset_mock()
        for _ in range(10):
            self.invoke(
                envelope(SHORT),
                expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
            )
        self.assertEqual(self.stdin.fileno.call_count, 10)
        self.assertEqual(self.stdin.buffer.read.call_count, 10)

    def test_piped_input_is_not_asked_whether_it_is_a_terminal(self):
        read_end, write_end = os.pipe()
        self.addCleanup(os.close, read_end)
        self.addCleanup(os.close, write_end)
        self.stdin.fileno.return_value = read_end
        for _ in range(10):
            self.invoke(
                envelope(SHORT),
                expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
            )
        self.stdin.isatty.assert_not_called()

    @unittest.skipIf(glm_usage.WINDOWS, "The script leaves Windows pipes as they are.")
    def test_non_blocking_stdin_waits_for_a_slow_writer(self):
        read_end, write_end = os.pipe()
        os.set_blocking(read_end, False)
        self.stdin.fileno.return_value = read_end
        self.stdin.buffer = open(read_end, "rb")
        self.addCleanup(self.stdin.buffer.close)

        def write():
            with open(write_end, "wb") as pipe:
                pipe.write(json.dumps(envelope(SHORT)).encode())

        writer = threading.Timer(0.2, write)
        writer.start()
        self.addCleanup(writer.join)
        self.assertEqual(
            glm_usage.observe([])["windows"],
            {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )

    @unittest.skipIf(glm_usage.WINDOWS, "The script restores pipe blocking only off Windows.")
    def test_non_blocking_stdin_keeps_its_mode_after_the_read(self):
        read_end, write_end = os.pipe()
        os.set_blocking(read_end, False)
        self.stdin.fileno.return_value = read_end
        self.stdin.buffer = open(read_end, "rb")
        self.addCleanup(self.stdin.buffer.close)
        with os.fdopen(write_end, "wb") as pipe:
            pipe.write(json.dumps(envelope(SHORT)).encode())

        self.assertEqual(
            glm_usage.observe([])["windows"],
            {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
        )
        self.assertFalse(os.get_blocking(read_end))

    @unittest.skipIf(glm_usage.WINDOWS, "Windows leaves pipe blocking unchanged.")
    def test_blocking_stdin_needs_no_mode_changes(self):
        read_end, write_end = os.pipe()
        self.addCleanup(os.close, read_end)
        self.addCleanup(os.close, write_end)
        self.stdin.fileno.return_value = read_end
        self.assertTrue(os.get_blocking(read_end))
        with patch.object(glm_usage.os, "set_blocking", wraps=os.set_blocking) as change:
            for _ in range(10):
                self.invoke(
                    envelope(SHORT),
                    expected={"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}},
                )
        self.assertEqual(change.call_count, 0)
        self.assertEqual(self.stdin.buffer.read.call_count, 10)
        self.assertTrue(os.get_blocking(read_end))

    def test_terminal_stdin_is_refused_before_waiting_for_input(self):
        self.stdin.isatty.return_value = True
        self.invoke(b"", reason="terminal")
        self.invoke(b"", "--summary", reason="terminal")
        self.stdin.buffer.read.assert_not_called()

    def test_empty_stdin_says_nothing_arrived_and_offers_fetch(self):
        for args in ((), ("--summary",), MAPS):
            with self.subTest(args=args):
                self.invoke(b"", *args, reason="arrived on stdin")
                self.invoke(b"", *args, reason="--fetch")
        self.https.assert_not_called()

    def test_stdin_read_error_does_not_blame_connection_or_tls(self):
        self.stdin.buffer.read.side_effect = OSError(PRIVATE)
        with self.assertRaises(glm_usage.QuotaError) as failure:
            glm_usage.observe([])
        self.assertIsInstance(failure.exception.__context__, OSError)
        for args in ((), ("--summary",), MAPS):
            with self.subTest(args=args):
                self.invoke(b"", *args, reason="standard input")
        self.https.assert_not_called()

    def test_interrupted_stdin_read_names_the_interruption(self):
        self.stdin.buffer.read.side_effect = InterruptedError(PRIVATE)
        for args in ((), ("--summary",), MAPS):
            with self.subTest(args=args):
                self.invoke(b"", *args, reason="interrupted. Try again.")
        self.https.assert_not_called()

    def test_keyboard_interrupt_while_waiting_for_stdin_is_explained(self):
        class Pending:
            def result(self, timeout):
                raise KeyboardInterrupt(PRIVATE)

        with patch.object(glm_usage, "background", lambda work: Pending()):
            for args in ((), ("--summary",), MAPS):
                with self.subTest(args=args):
                    self.invoke(b"", *args, reason="interrupted. Try again.")
        self.stdin.buffer.read.assert_not_called()
        self.https.assert_not_called()

    def test_closed_stdin_reports_standard_input_error(self):
        self.stdin.isatty.side_effect = ValueError(PRIVATE)
        for args in ((), ("--summary",), MAPS):
            with self.subTest(args=args):
                self.invoke(b"", *args, reason="standard input")
        self.https.assert_not_called()

    def test_missing_stdin_reports_standard_input_error(self):
        with patch.object(glm_usage.sys, "stdin", None):
            for args in ((), ("--summary",), MAPS):
                with self.subTest(args=args):
                    self.invoke(b"", *args, reason="standard input")
        self.https.assert_not_called()

    def test_unrecognized_model_unit_is_not_spent_or_called_missing(self):
        extra = {
            "type": "TOKENS_LIMIT",
            "unit": 8,
            "number": 1,
            "percentage": 100,
            "nextResetTime": (NOW + 3600) * 1000,
        }
        self.invoke(envelope(SHORT, extra), reason="unrecognized")
        self.invoke(envelope(SHORT, extra), "--summary", reason="unrecognized")
        self.invoke(
            envelope(dict(extra, type="CREDIT_LIMIT")),
            "--summary",
            reason="unrecognized",
        )

    def test_unrecognized_model_period_count_reports_unrecognized_quota(self):
        for row in (dict(SHORT, number=1), dict(WEEK, number=2)):
            self.invoke(envelope(row), reason="unrecognized")
            self.invoke(envelope(row), "--summary", reason="unrecognized")

    def test_saved_file_on_stdin_is_not_a_fresh_reading(self):
        with tempfile.TemporaryFile() as saved:
            self.stdin.fileno.return_value = saved.fileno()
            for args in ((), ("--summary",), MAPS):
                with self.subTest(args=args):
                    self.invoke(envelope(SHORT, WEEK), *args, reason="saved file")
        self.stdin.buffer.read.assert_not_called()

    def test_saved_file_detection_does_not_stat_the_descriptor_as_a_path(self):
        with tempfile.TemporaryFile() as saved:
            self.stdin.fileno.return_value = saved.fileno()
            with patch.object(glm_usage.os, "stat", side_effect=OSError(PRIVATE)):
                self.invoke(envelope(SHORT, WEEK), reason="saved file")

    def test_non_stream_stdin_is_refused_before_reading(self):
        class Mode:
            def __init__(self, st_mode):
                self.st_mode = st_mode

        for mode in (glm_usage.stat.S_IFBLK, glm_usage.stat.S_IFDIR):
            with patch.object(glm_usage.os, "fstat", return_value=Mode(mode)):
                for args in ((), ("--summary",), MAPS):
                    with self.subTest(mode=mode, args=args):
                        self.invoke(envelope(SHORT, WEEK), *args, reason="standard input")
        self.stdin.buffer.read.assert_not_called()

    def test_fetch_rejects_oversized_body_without_content_length(self):
        self.response.length = None
        self.response.read.return_value = b" " * (glm_usage.MAX_BYTES + 1)
        with self.assertRaises(glm_usage.QuotaError) as failure:
            glm_usage.fetch()
        self.assertEqual(str(failure.exception), glm_usage.TOO_LARGE)
        self.response.read.assert_called_once_with(glm_usage.MAX_BYTES + 1)
        self.connection.close.assert_called_once_with()

    def test_oversize_response_says_it_is_too_large(self):
        oversize = b" " * (glm_usage.MAX_BYTES + 1)
        self.invoke(oversize, reason="too large")
        self.invoke(oversize, "--fetch", reason="too large")
        self.response.length = glm_usage.MAX_BYTES + 1
        self.invoke(envelope(SHORT), "--fetch", reason="too large")
        self.assertEqual(self.response.read.call_count, 1)

    def test_oversize_response_says_what_to_do_next(self):
        oversize = b" " * (glm_usage.MAX_BYTES + 1)
        self.invoke(oversize, reason="--fetch")
        self.invoke(oversize, "--fetch", reason="--fetch")
        self.response.length = glm_usage.MAX_BYTES + 1
        self.invoke(envelope(SHORT), "--fetch", reason="--fetch")

    def test_observe_reuses_argument_parser_across_calls(self):
        data = envelope(SHORT, WEEK)
        short = {"remaining_bps": 8765, "reset_at": NOW + 600}
        week = {"remaining_bps": 0, "reset_at": NOW + 4 * 86400}
        with patch.object(glm_usage, "Parser", wraps=glm_usage.Parser) as make_parser:
            self.invoke(data, expected={"5h": short, "weekly": week})
            self.invoke(data, *MAPS, expected={"short": short, "week": week})
            self.invoke(
                data,
                "--summary",
                expected={
                    "5h": dict(short, state="reported"),
                    "weekly": dict(week, state="exhausted"),
                },
            )
        self.assertEqual(make_parser.call_count, 0)

    def test_repeated_observations_parse_identical_arguments_once(self):
        if hasattr(glm_usage, "parse_arguments"):
            glm_usage.parse_arguments.cache_clear()
        data = envelope(SHORT, WEEK)
        expected = {
            "short": {"remaining_bps": 8765, "reset_at": NOW + 600},
            "week": {"remaining_bps": 0, "reset_at": NOW + 4 * 86400},
        }
        with patch.object(
            glm_usage.PARSER, "parse_args", wraps=glm_usage.PARSER.parse_args
        ) as parse_args:
            for _ in range(10):
                self.invoke(data, *MAPS, expected=expected)
        self.assertEqual(parse_args.call_count, 1)

    def test_repeated_observations_check_each_mapped_window_name_once(self):
        glm_usage.parse_arguments.cache_clear()
        self.addCleanup(glm_usage.parse_arguments.cache_clear)
        expected = {
            "short": {"remaining_bps": 8765, "reset_at": NOW + 600},
            "week": {"remaining_bps": 0, "reset_at": NOW + 4 * 86400},
        }
        with patch.object(glm_usage, "WINDOW_NAME", wraps=glm_usage.WINDOW_NAME) as names:
            for _ in range(10):
                self.invoke(envelope(SHORT, WEEK), *MAPS, expected=expected)
        self.assertEqual(names.fullmatch.call_count, 2)
        self.assertEqual(self.stdin.buffer.read.call_count, 10)

    def test_unrelated_allowances_explain_how_to_fetch_model_quota(self):
        for args in ((), ("--summary",), ("--fetch",) + MAPS):
            with self.subTest(args=args):
                self.invoke(
                    envelope(MCP),
                    *args,
                    reason="Set ZAI_CODING_PLAN_KEY to the key under Plan Overview",
                )
                self.invoke(envelope(MCP), *args, reason="try again with --fetch")

    def test_empty_limits_list_reports_no_model_quota(self):
        for args in ((), ("--summary",), MAPS):
            with self.subTest(args=args):
                self.invoke(envelope(), *args, reason="No model quota")

    def test_only_disabled_rows_report_disabled_not_missing(self):
        data = envelope(dict(SHORT, disabled=True), dict(WEEK, disabled=True))
        for args in ((), MAPS):
            with self.subTest(args=args):
                self.invoke(data, *args, reason="disabled")
        self.invoke(
            data,
            "--summary",
            expected={"5h": {"state": "disabled"}, "weekly": {"state": "disabled"}},
        )
        self.invoke(
            envelope(dict(SHORT, disabled=True)),
            "--summary",
            expected={"5h": {"state": "disabled"}, "weekly": {"state": "missing"}},
        )

    def test_envelope_code_is_read_once_per_observation(self):
        class CountingDict(dict):
            def __getitem__(self, key):
                if key == "code":
                    self.reads += 1
                return super().__getitem__(key)

        decoded = CountingDict(json.loads(json.dumps(envelope(SHORT))))
        decoded.reads = 0

        class Decoder:
            def decode(self, _):
                return decoded

        with patch.object(glm_usage, "DECODER", Decoder()):
            for _ in range(10):
                self.assertEqual(glm_usage.limits(b"{}"), [SHORT])
        self.assertEqual(decoded.reads, 10)

    def test_envelope_code_membership_is_checked_once_per_observation(self):
        class CountingDict(dict):
            def __contains__(self, key):
                if key == "code":
                    self.reads += 1
                return super().__contains__(key)

        decoded = CountingDict(json.loads(json.dumps(envelope(SHORT))))
        decoded.reads = 0

        class Decoder:
            def decode(self, _):
                return decoded

        with patch.object(glm_usage, "DECODER", Decoder()):
            for _ in range(10):
                self.assertEqual(glm_usage.limits(b"{}"), [SHORT])
        self.assertEqual(decoded.reads, 10)

    def test_envelope_success_flag_is_read_once_per_observation(self):
        class CountingDict(dict):
            def get(self, key, default=None):
                if key == "success":
                    self.reads += 1
                return super().get(key, default)

        decoded = CountingDict(json.loads(json.dumps(envelope(SHORT))))
        decoded.reads = 0

        class Decoder:
            def decode(self, _):
                return decoded

        with patch.object(glm_usage, "DECODER", Decoder()):
            for _ in range(10):
                self.assertEqual(glm_usage.limits(b"{}"), [SHORT])
        self.assertEqual(decoded.reads, 10)

    def test_success_flag_without_a_code_is_looked_up_once(self):
        class CountingDict(dict):
            reads = 0

            def __contains__(self, key):
                if key == "success":
                    self.reads += 1
                return super().__contains__(key)

            def get(self, key, default=None):
                if key == "success":
                    self.reads += 1
                return super().get(key, default)

        decoded = CountingDict(success=True, data={"limits": [SHORT]})

        class Decoder:
            def decode(self, _):
                return decoded

        with patch.object(glm_usage, "DECODER", Decoder()):
            for _ in range(10):
                self.assertEqual(glm_usage.limits(b"{}"), [SHORT])
        self.assertEqual(decoded.reads, 10)

    def test_json_hooks_do_not_call_require_per_item(self):
        details = [{"modelCode": "search", "usage": count} for count in range(100)]
        raw = json.dumps(envelope(dict(MCP, usageDetails=details), SHORT)).encode()
        with patch.object(glm_usage, "require", wraps=glm_usage.require) as check:
            rows = glm_usage.limits(raw)
        self.assertEqual(len(rows), 2)
        self.assertLessEqual(check.call_count, 10)

    def test_limits_reuses_json_decoder_across_calls(self):
        raw = json.dumps(envelope(SHORT, WEEK)).encode()
        with patch.object(
            glm_usage.json, "JSONDecoder", wraps=glm_usage.json.JSONDecoder
        ) as make_decoder:
            for _ in range(3):
                self.assertEqual(len(glm_usage.limits(raw)), 2)
        self.assertEqual(make_decoder.call_count, 0)

    def test_observe_reuses_compiled_window_name_regex_across_calls(self):
        data = envelope(SHORT, WEEK)
        short = {"remaining_bps": 8765, "reset_at": NOW + 600}
        week = {"remaining_bps": 0, "reset_at": NOW + 4 * 86400}
        with patch.object(
            glm_usage.re, "fullmatch", wraps=glm_usage.re.fullmatch
        ) as scan:
            for _ in range(10):
                self.invoke(data, *MAPS, expected={"short": short, "week": week})
        self.assertEqual(scan.call_count, 0)

    def test_main_reuses_json_encoder_across_calls(self):
        data = envelope(SHORT, WEEK)
        short = {"remaining_bps": 8765, "reset_at": NOW + 600}
        week = {"remaining_bps": 0, "reset_at": NOW + 4 * 86400}
        with patch.object(
            glm_usage.json, "JSONEncoder", wraps=glm_usage.json.JSONEncoder
        ) as make_encoder:
            for _ in range(10):
                self.invoke(data, expected={"5h": short, "weekly": week})
        self.assertEqual(make_encoder.call_count, 0)

    def test_main_reuses_json_encoder_on_error_replies(self):
        with patch.object(glm_usage.json, "dumps", wraps=glm_usage.json.dumps) as dump:
            for _ in range(10):
                self.invoke(b"{", reason="not valid JSON")
        self.assertEqual(dump.call_count, 0)

    def test_repeated_error_replies_are_encoded_once(self):
        cached_reply = getattr(glm_usage, "error_reply", None)
        if cached_reply is not None:
            cached_reply.cache_clear()
            self.addCleanup(cached_reply.cache_clear)
        with patch.object(
            glm_usage.ENCODER, "encode", wraps=glm_usage.ENCODER.encode
        ) as encode:
            for _ in range(10):
                self.invoke(b"{", reason="not valid JSON")
        self.assertEqual(encode.call_count, 1)

    def test_map_rejects_window_name_starting_with_hyphen(self):
        for target in ("-", "-short", "--fetch"):
            with self.subTest(target=target):
                self.invoke(envelope(SHORT), "--map", "5h=" + target, reason="--map 5h=WINDOW")
        self.stdin.buffer.read.assert_not_called()
        self.https.assert_not_called()

    def test_map_error_explains_window_names_cannot_start_with_hyphen(self):
        self.invoke(
            envelope(SHORT),
            "--map",
            "5h=-short",
            reason="not starting with a hyphen",
        )
        self.stdin.buffer.read.assert_not_called()
        self.https.assert_not_called()

    def test_map_error_explains_window_names_differ_despite_letter_case(self):
        self.invoke(
            envelope(SHORT, WEEK),
            "--map",
            "5h=Plan",
            "--map",
            "weekly=plan",
            reason="differ by more than letter case",
        )
        self.stdin.buffer.read.assert_not_called()
        self.https.assert_not_called()

    def test_map_rejects_window_names_that_collide_or_name_devices(self):
        for first, second in (
            ("5h=Plan", "weekly=plan"),
            ("5h=NUL", "weekly=week"),
            ("5h=short", "weekly=con"),
            ("5h=COM0", "weekly=week"),
            ("5h=short", "weekly=lpt0"),
        ):
            with self.subTest(first=first, second=second):
                self.invoke(
                    envelope(SHORT, WEEK),
                    "--map",
                    first,
                    "--map",
                    second,
                    reason="--map 5h=WINDOW",
                )
        self.stdin.buffer.read.assert_not_called()
        self.https.assert_not_called()

    def test_unexpected_read_failure_says_what_happened_and_how_to_recover(self):
        self.response.read.side_effect = ValueError(PRIVATE)
        for text in ("failed unexpectedly", "fresh response", "repair glm_usage.py"):
            self.invoke(envelope(SHORT), "--fetch", reason=text)

    def test_missing_and_invalid_key_explain_what_is_wrong(self):
        del glm_usage.os.environ["ZAI_CODING_PLAN_KEY"]
        self.invoke(envelope(SHORT), "--fetch", reason="ZAI_CODING_PLAN_KEY is not set.")
        glm_usage.os.environ["ZAI_CODING_PLAN_KEY"] = ""
        self.invoke(envelope(SHORT), "--fetch", reason="ZAI_CODING_PLAN_KEY is not set.")
        for invalid in ("Bearer " + KEY, KEY + "\r\nextra", "x" * 1025):
            with self.subTest(invalid=invalid[:10]):
                glm_usage.os.environ["ZAI_CODING_PLAN_KEY"] = invalid
                self.invoke(
                    envelope(SHORT),
                    "--fetch",
                    reason="ZAI_CODING_PLAN_KEY is not valid.",
                )
        self.https.assert_not_called()


if __name__ == "__main__":
    unittest.main()
