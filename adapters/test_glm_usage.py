"""Offline GLM checks with synthetic quota envelopes and a mocked TLS client."""

from contextlib import ExitStack, redirect_stderr, redirect_stdout
from fractions import Fraction
import io
import json
import os
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import Mock, patch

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


class Proxy:
    """Takes one tunnel and answers the request in it. What comes before the tunnel is all
    that a real one could read."""

    def __init__(self, body):
        self.server = socket.create_server(("127.0.0.1", 0))
        self.at = "127.0.0.1:%d" % self.server.getsockname()[1]
        self.body, self.heard = body, []
        threading.Thread(target=self.work, daemon=True).start()

    def work(self):
        line, _ = self.server.accept()
        with line, line.makefile("rb") as read:
            for answer in (b"", b"Content-Type: application/json\r\nContent-Length: %d\r\n" % len(self.body)):
                self.heard.append(b"".join(iter(read.readline, b"\r\n")).decode())
                line.sendall(b"HTTP/1.1 200 OK\r\n" + answer + b"\r\n")
            line.sendall(self.body)

    def ask(self, module, call, **variables):
        """What a reader says and where it wanted to go, with TLS that hides nothing."""
        context = Mock()
        context.wrap_socket.side_effect = lambda line, server_hostname: line
        self.named = context.wrap_socket
        with self.server, patch.object(module, "trust", return_value=context), patch.dict(os.environ, variables, clear=True):
            return call()


class ProxyTests(unittest.TestCase):
    def test_behind_a_proxy_the_plan_is_read_through_its_tunnel(self):
        for name, user, sent in (("HTTPS_PROXY", "", ""), ("all_proxy", "ann:p%40ss@", "Basic YW5uOnBAc3M=")):
            proxy = Proxy(b"the quota")
            raw = proxy.ask(glm_usage, lambda: glm_usage.fetch(key=KEY), **{name: f"http://{user}{proxy.at}"})
            self.assertEqual(raw, b"the quota")
            tunnel, request = proxy.heard
            self.assertTrue(tunnel.startswith("CONNECT api.z.ai:443 HTTP/1."), tunnel)
            self.assertEqual(sent, tunnel.partition("Proxy-Authorization: ")[2].partition("\r\n")[0])
            # The key goes only to Z.ai, and its certificate counts.
            self.assertNotIn(KEY, tunnel)
            self.assertIn(KEY, request)
            self.assertNotIn("Proxy-Authorization", request)
            self.assertEqual(proxy.named.call_args.kwargs, {"server_hostname": "api.z.ai"})

    def test_only_a_proxy_that_python_can_use_and_that_is_meant_for_it_is_asked(self):
        direct = ("api.z.ai", None)
        for variables, way in (
            ({}, direct),
            ({"HTTP_PROXY": "http://proxy.example:1"}, direct),
            ({"HTTPS_PROXY": "proxy.example"}, ("proxy.example:80", {})),
            ({"HTTPS_PROXY": "http://[::1]:3128/"}, ("[::1]:3128", {})),
            ({"HTTPS_PROXY": "http://proxy.example:1", "NO_PROXY": "localhost, z.ai"}, direct),
            ({"ALL_PROXY": "socks5://proxy.example:1"}, direct),
            ({"HTTPS_PROXY": "https://proxy.example:1"}, direct),
        ):
            with self.subTest(variables), patch.dict(os.environ, variables, clear=True):
                self.assertEqual(glm_usage.way_to("api.z.ai"), way)


def envelope(*rows):
    return {"success": True, "code": 200, "msg": PRIVATE, "data": {"limits": rows}}


class GlmTests(unittest.TestCase):
    def setUp(self):
        glm_usage.trust.cache_clear()
        self.mock("glm_usage.time.time", return_value=NOW)
        self.stdin = self.mock("glm_usage.sys.stdin")
        self.stdin.isatty.return_value = False
        stdin_fd, write_fd = os.pipe()  # Not a file.
        self.addCleanup(os.close, stdin_fd)
        os.close(write_fd)
        self.stdin.fileno.return_value = stdin_fd
        self.stdin.buffer.isatty = self.stdin.isatty
        self.stdin.buffer.fileno = self.stdin.fileno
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

    def test_disabled_unselected_period_does_not_block_a_selected_window(self):
        self.invoke(
            envelope(dict(SHORT, disabled=True), WEEK),
            "--map",
            "weekly=week",
            expected={
                "week": {"remaining_bps": 0, "reset_at": NOW + 4 * 86400},
            },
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

    def test_summary_checks_elapsed_reset_age_to_the_millisecond(self):
        glm_usage.time.time.return_value = NOW + 0.5
        oldest = (NOW - 5 * 3600) * 1000 + 500
        for reset, state in ((oldest, "reset_elapsed"), (oldest - 1, "reset_invalid")):
            with self.subTest(reset=reset):
                self.invoke(
                    envelope(dict(SHORT, nextResetTime=reset)),
                    "--summary",
                    expected={
                        "5h": {"state": state, "remaining_bps": 8765, "reset_at": None},
                        "weekly": {"state": "missing"},
                    },
                )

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

    def test_fetch_does_not_build_cleanup_stacks(self):
        constructions = []

        class CountingExitStack(ExitStack):
            def __init__(self):
                constructions.append(None)
                super().__init__()

        expected = {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}}
        with patch.object(glm_usage, "ExitStack", CountingExitStack, create=True):
            for _ in range(16):
                self.invoke(envelope(SHORT), "--fetch", expected=expected)
        self.assertEqual(len(constructions), 0)

    def test_fetch_closes_an_unread_response_on_refusal(self):
        stream = io.BytesIO(b"HTTP/1.1 429 Too Many Requests\r\nConnection: close\r\n\r\nbusy")
        self.connection.sock.makefile.return_value = stream
        response = glm_usage.http.client.HTTPResponse(self.connection.sock)
        response.begin()
        self.connection.getresponse.return_value = response
        self.invoke(b"", "--fetch", reason="rate limited")
        self.assertTrue(stream.closed)
        self.connection.close.assert_called_once_with()

    def test_fetch_names_the_host_when_dns_lookup_fails(self):
        self.connection.request.side_effect = glm_usage.socket.gaierror(PRIVATE)
        self.invoke(envelope(SHORT), "--fetch", reason="Could not resolve api.z.ai. Check DNS")
        self.connection.close.assert_called_once_with()

    def test_socket_timeout_is_a_timeout_where_it_is_its_own_class(self):
        class SocketTimeout(OSError):
            """As on Python 3.9, not a TimeoutError."""

        with patch("socket.timeout", SocketTimeout):
            for step in (self.connection.request, self.response.read):
                step.side_effect = SocketTimeout(PRIVATE)
                self.invoke(envelope(SHORT), "--fetch", reason="timed out")
                step.side_effect = None

    def test_invalid_quota_code_names_the_field(self):
        reason = "code field in the quota response must be an integer"
        for code in (None, False, True, "200", 200.0, PRIVATE):
            with self.subTest(code=code):
                data = dict(envelope(SHORT, WEEK), code=code)
                self.invoke(data, reason=reason)
                self.invoke(data, "--fetch", *MAPS, reason=reason)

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

    def test_invalid_success_flag_explains_the_expected_values(self):
        reason = "success flag in the quota response. Check for true or false without quotes."
        for flag in (None, 0, 1, "true", PRIVATE):
            with self.subTest(flag=flag):
                data = dict(envelope(SHORT), success=flag)
                self.invoke(data, "--summary", reason=reason)
                self.invoke(data, "--fetch", *MAPS, reason=reason)

    def test_missing_code_and_success_names_both_fields(self):
        reason = "missing both the code and success fields"
        self.invoke({}, reason=reason)
        self.invoke({}, "--summary", reason=reason)
        self.invoke({}, "--fetch", *MAPS, reason=reason)

    def test_error_without_code_or_success_says_to_retry(self):
        data = {"error": PRIVATE}
        reason = "service reported an error. Try again later."
        self.invoke(data, reason=reason)
        self.invoke(data, "--summary", reason=reason)
        self.invoke(data, "--fetch", *MAPS, reason=reason)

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
        # A time that cannot be right says nothing about that.
        self.invoke(envelope(dict(row, nextResetTime=NOW)), "--map", "5h=short")

    def test_summary_reports_unused_quotas_without_reset_times(self):
        short = dict(SHORT, percentage=0)
        del short["nextResetTime"]
        week = dict(WEEK, percentage=0.0, nextResetTime=None)
        full = {"state": "reported", "remaining_bps": 10000, "reset_at": None}
        self.invoke(envelope(short, week), "--summary", expected={"5h": full, "weekly": full})

    def test_a_plan_that_rested_gets_work_again(self):
        """Do not turn this around, as was done once. Refusing here is a deadlock.

        After five hours without a call Z.ai names no reset until the next one. A plan
        without a reading gets no job, so that next call, and with it a reading, never
        comes. The week goes with it, because one source gives all its windows or none.
        """
        rested = dict(SHORT, percentage=0)
        del rested["nextResetTime"]
        week = dict(WEEK, percentage=12)
        soon = {"remaining_bps": 10000, "reset_at": NOW + 300}
        left = {"remaining_bps": 8800, "reset_at": NOW + 4 * 86400}
        for row in (rested, dict(rested, nextResetTime=None)):
            self.invoke(envelope(row, week), *MAPS, expected={"short": soon, "week": left})
        # Without --map nobody goes by it, so it shows only what Z.ai said.
        self.invoke(envelope(rested), expected={"5h": dict(soon, reset_at=None)})
        # What was used in part has started, and its reset is only missing.
        for percent in (0.001, 1, 100):
            self.invoke(envelope(dict(rested, percentage=percent), week), *MAPS, reason="future reset")

    def test_reset_exactly_five_hours_away_between_whole_seconds(self):
        glm_usage.time.time.return_value = NOW + 0.5
        end = NOW + 5 * 3600
        row = dict(SHORT, nextResetTime=end * 1000 + 500)
        data = envelope(row, dict(WEEK, percentage=0, nextResetTime=None))
        self.invoke(
            data,
            *MAPS,
            expected={
                "short": {"remaining_bps": 8765, "reset_at": end},
                "week": {"remaining_bps": 10000, "reset_at": NOW + 300},
            },
        )
        row["nextResetTime"] += 1
        self.invoke(data, *MAPS, reason="future reset")

    def test_reset_beyond_period_by_part_of_a_second_is_not_admitted(self):
        row = dict(SHORT, nextResetTime=(NOW + 5 * 3600) * 1000 + 1)
        unknown = {"5h": {"remaining_bps": 8765, "reset_at": None}}
        self.invoke(envelope(row), expected=unknown)
        self.invoke(envelope(row), "--map", "5h=short", reason="future reset")

    def test_oversize_integer_reset_is_invalid_even_at_zero_usage(self):
        row = dict(SHORT, percentage=0, nextResetTime=10 ** glm_usage.MAX_NUMBER_CHARS)
        data = envelope(row)
        short = {"remaining_bps": 10000, "reset_at": None}
        self.invoke(data, expected={"5h": short})
        self.invoke(
            data,
            "--summary",
            expected={"5h": dict(short, state="reset_invalid"), "weekly": {"state": "missing"}},
        )
        self.invoke(data, "--fetch", "--map", "5h=short", reason="future reset")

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

    def test_non_json_input_is_named_instead_of_checked(self):
        for bad in (b"{", b"\xff", b"NaN", b"Infinity", b"-Infinity"):
            with self.subTest(bad=bad):
                self.invoke(bad, reason="not valid JSON")
                self.invoke(bad, "--summary", reason="not valid JSON")
                self.invoke(bad, "--fetch", reason="not valid JSON")

    def test_non_object_json_response_explains_the_expected_shape(self):
        reason = "quota response must be a JSON object. Use the full response from Z.ai."
        for bad in ([SHORT], None, True, 200, PRIVATE):
            with self.subTest(bad=bad):
                self.invoke(bad, reason=reason)
                self.invoke(bad, "--summary", reason=reason)
                self.invoke(bad, "--fetch", *MAPS, reason=reason)

    def test_deeply_nested_json_is_named_instead_of_checked(self):
        reason = (
            "nested too deeply to read. "
            "Use the unmodified response from Z.ai."
        )
        self.mock(
            "glm_usage.DECODER.decode",
            side_effect=RecursionError(PRIVATE),
        )
        self.invoke(envelope(SHORT), reason=reason)
        self.invoke(envelope(SHORT), "--summary", reason=reason)
        self.invoke(envelope(SHORT), "--fetch", *MAPS, reason=reason)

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
        ):
            self.invoke(malformed)

    def test_duplicate_percentage_reports_duplicate_json_keys(self):
        raw = json.dumps(envelope(SHORT, WEEK)).encode()
        bad = raw.replace(b'"percentage":', b'"percentage":0,"percentage":', 1)
        self.invoke(bad, reason="duplicate JSON keys")
        self.invoke(bad, "--fetch", *MAPS, reason="duplicate JSON keys")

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

    def test_fetch_keeps_the_key_out_of_http_debug_output(self):
        self.mock("glm_usage.http.client.HTTPConnection.debuglevel", 1)
        # Exercise the real request writer with a mock socket.
        connection = glm_usage.http.client.HTTPConnection("api.z.ai")
        connection.sock = self.connection.sock
        connection.getresponse = self.connection.getresponse
        self.https.return_value = connection
        self.response.status = 401
        self.invoke(b"", "--fetch", reason="Plan Overview")
        self.assertEqual(glm_usage.http.client.HTTPConnection.debuglevel, 1)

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

    def test_fetch_explains_a_trailing_newline_in_the_plan_key(self):
        glm_usage.os.environ["ZAI_CODING_PLAN_KEY"] = KEY + "\n"
        self.invoke(envelope(SHORT), "--fetch", reason="spaces or line breaks")
        self.https.assert_not_called()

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

    def test_alarm_deadline_stops_the_connection_from_trying_another_address(self):
        self.mock("glm_usage.WINDOWS", False)
        self.mock("glm_usage.alarm_in_use", return_value=False)
        self.mock("glm_usage.signal.alarm", create=True)
        handlers = self.mock("glm_usage.signal.signal")
        address = (2, 1, 6, "", ("192.0.2.1", 443))
        self.mock("socket.getaddrinfo", return_value=[address, address])
        sock = self.mock("socket.socket").return_value

        def expire(_):
            if sock.connect.call_count == 1:
                handlers.call_args_list[0].args[1](14, None)

        sock.connect.side_effect = expire
        self.connection.request.side_effect = lambda *_, **__: glm_usage.socket.create_connection(
            ("api.z.ai", 443)
        )
        self.invoke(envelope(SHORT), "--fetch", reason="timed out")
        self.assertEqual(sock.connect.call_count, 1)
        self.connection.close.assert_called_once_with()

    def test_background_fetch_keeps_the_original_plan_key(self):
        background = glm_usage.background

        def start(work):
            glm_usage.os.environ["ZAI_CODING_PLAN_KEY"] = "next-job"
            return background(work)

        self.mock("glm_usage.WINDOWS", True)
        self.mock("glm_usage.background", start)
        week = {"remaining_bps": 0, "reset_at": NOW + 4 * 86400}
        self.invoke(envelope(WEEK), "--fetch", expected={"weekly": week})
        headers = self.connection.request.call_args.kwargs["headers"]
        self.assertEqual(headers, {"Authorization": KEY})

        del glm_usage.os.environ["ZAI_CODING_PLAN_KEY"]
        self.invoke(envelope(WEEK), "--fetch", reason="ZAI_CODING_PLAN_KEY")
        self.https.assert_called_once()

    def test_background_fetch_skips_a_request_that_already_timed_out(self):
        self.mock("glm_usage.WINDOWS", True)
        start = self.mock("glm_usage.background")
        start.return_value.result.side_effect = glm_usage.FutureTimeout(PRIVATE)
        self.invoke(envelope(SHORT), "--fetch", reason="timed out")
        work = start.call_args.args[0]
        work()
        self.https.assert_not_called()

    def test_windows_timeout_during_tls_setup_stops_the_request(self):
        self.mock("glm_usage.WINDOWS", True)
        with patch.object(glm_usage, "fetch", side_effect=glm_usage.FutureTimeout) as fetch:
            self.invoke(envelope(SHORT), "--fetch", reason="timed out")
        # Resume the worker after its initial timeout check.
        with self.assertRaises(TimeoutError):
            glm_usage.fetch(*fetch.call_args.args)
        self.connection.request.assert_not_called()
        self.connection.close.assert_called_once_with()

    def test_windows_timeout_prevents_a_late_request_from_reconnecting(self):
        self.mock("glm_usage.WINDOWS", True)
        client = glm_usage.http.client
        connection = client.HTTPConnection("api.z.ai")
        self.https.return_value = connection
        with patch.object(connection, "connect", side_effect=client.HTTPException) as connect:
            with patch.object(connection, "request", side_effect=glm_usage.FutureTimeout):
                self.invoke(b"", "--fetch", reason="timed out")
            with self.assertRaises(client.HTTPException):
                connection.request("GET", "/")
            connect.assert_not_called()

    def test_windows_timeout_during_request_skips_the_headers(self):
        connections = []

        def expire(*args, **kwargs):
            connections.append(None)  # windows_fetch timed out during request().

        self.connection.request.side_effect = expire
        with self.assertRaises(TimeoutError):
            glm_usage.fetch(connections)
        self.connection.getresponse.assert_not_called()
        self.connection.close.assert_called_once_with()

    def test_windows_timeout_during_headers_skips_the_body(self):
        connections = []

        def reply():
            connections.append(None)  # windows_fetch timed out during getresponse().
            return self.response

        self.connection.getresponse.side_effect = reply
        self.response.read.return_value = json.dumps(envelope(SHORT)).encode()
        with self.assertRaises(TimeoutError):
            glm_usage.fetch(connections)
        self.response.read.assert_not_called()
        self.response.close.assert_called_once_with()

    def test_windows_result_timeout_closes_the_connection(self):
        class Pending:
            def result(self, timeout):
                raise glm_usage.FutureTimeout(PRIVATE)

        def fetching(connections=None, key=None):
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

    def test_windows_timeout_still_reports_timeout_when_close_fails(self):
        class Pending:
            def result(self, timeout):
                raise glm_usage.FutureTimeout(PRIVATE)

        def fetching(connections=None, key=None):
            if connections is not None:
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

    def test_fetch_reports_http_redirects_instead_of_retry_later(self):
        for status in (301, 302, 307, 308):
            with self.subTest(status=status):
                self.response.status = status
                self.invoke(
                    envelope(SHORT),
                    "--fetch",
                    reason="redirected the request. Check whether the Z.ai quota endpoint changed.",
                )
        self.response.read.assert_not_called()
        self.assertEqual(self.connection.close.call_count, 4)

    def test_fetch_reports_a_disconnect_before_the_response(self):
        self.connection.getresponse.side_effect = glm_usage.http.client.RemoteDisconnected(PRIVATE)
        self.invoke(b"", "--fetch", reason="closed the connection before replying. Try again")
        self.connection.close.assert_called_once_with()

    def test_fetch_names_a_certificate_that_does_not_verify(self):
        # A wrong clock or a missing CA store fails here, not in the connection.
        reason = "The certificate from api.z.ai could not be verified."
        self.connection.request.side_effect = ssl.SSLCertVerificationError(1, PRIVATE)
        for windows in (False, True):
            with self.subTest(windows=windows), patch.object(glm_usage, "WINDOWS", windows):
                self.invoke(envelope(SHORT), "--fetch", reason=reason)
        self.assertEqual(self.connection.close.call_count, 2)

    def test_connection_closed_mid_response_says_it_was_cut_short(self):
        data = envelope(SHORT, WEEK)
        self.response.length = len(json.dumps(data).encode()) + 1
        for windows in (False, True):
            with self.subTest(windows=windows), patch.object(glm_usage, "WINDOWS", windows):
                self.invoke(data, "--fetch", *MAPS, reason="cut short")
        self.assertEqual(self.connection.request.call_count, 2)
        self.assertEqual(self.connection.close.call_count, 2)

    def test_close_failure_does_not_hide_a_completed_response_or_refusal(self):
        expected = {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}}
        self.connection.close.side_effect = OSError(PRIVATE)
        self.invoke(envelope(SHORT), "--fetch", expected=expected)
        self.response.status = 429
        self.invoke(envelope(SHORT), "--fetch", reason="rate limited")
        self.assertEqual(self.connection.close.call_count, 2)

    def test_connection_reset_during_body_read_says_it_was_cut_short(self):
        self.response.read.side_effect = ConnectionResetError(PRIVATE)
        self.invoke(envelope(SHORT), "--fetch", reason="cut short")
        self.connection.close.assert_called_once_with()

    def test_chunked_response_cut_short_says_it_was_cut_short(self):
        incomplete = glm_usage.http.client.IncompleteRead(PRIVATE.encode())
        self.response.read.side_effect = incomplete
        with self.assertRaises(glm_usage.QuotaError) as failure:
            glm_usage.fetch()
        self.assertIs(failure.exception.__context__, incomplete)
        self.invoke(envelope(SHORT, WEEK), "--fetch", *MAPS, reason="cut short")
        self.assertEqual(self.connection.close.call_count, 2)

    def test_fetch_skips_reads_for_known_empty_bodies(self):
        self.response.length = 0
        for _ in range(10):
            self.invoke(b"", "--fetch", reason="Try again later")
        self.assertEqual(self.response.read.call_count, 0)
        self.assertEqual(self.response.close.call_count, 10)

    def test_negative_content_length_is_no_reading(self):
        # http.client would clip read() to a negative amount and read without bound.
        self.response.length = -1
        self.invoke(envelope(SHORT), "--fetch", reason="Try again later")
        self.response.read.assert_not_called()
        self.response.close.assert_called_once_with()
        self.connection.close.assert_called_once_with()

    def test_empty_fetch_body_is_no_reading_not_a_response_to_check(self):
        for length in (0, None):
            with self.subTest(length=length):
                self.response.length = length
                self.invoke(b"", "--fetch", reason="Try again later")
                self.invoke(b"", "--fetch", *MAPS, reason="Try again later")
        self.assertEqual(self.connection.close.call_count, 4)

    def test_repeated_usage_counts_are_converted_once(self):
        details = [{"modelCode": "search", "usage": count % 2} for count in range(100)]
        row = dict(MCP, usageDetails=details)
        raw = json.dumps(envelope(row, WEEK))
        if hasattr(glm_usage.integer, "cache_clear"):
            glm_usage.integer.cache_clear()
        convert = self.mock("glm_usage.int", wraps=int, create=True)
        rows = glm_usage.DECODER.decode(raw)["data"]["limits"]
        self.assertEqual(rows, [row, WEEK])
        self.assertEqual(convert.call_count, 8)

    def test_numbers_are_not_scanned_again_after_json_parsing(self):
        details = [{"modelCode": "search", "usage": count} for count in range(100)]
        row = dict(MCP, usageDetails=details)
        raw = json.dumps(envelope(row, SHORT)).encode()
        fullmatch = glm_usage.re.fullmatch
        with patch.object(glm_usage.re, "fullmatch", wraps=fullmatch) as scan:
            rows = glm_usage.limits(raw)
        self.assertEqual(rows[0], row)
        self.assertEqual(scan.call_count, 0)

    def test_repeated_decimal_usage_shares_exact_tokens(self):
        details = [{"usage": 0.5}, {"usage": 1.5}] * 50
        raw = json.dumps(envelope(dict(MCP, usageDetails=details), SHORT)).encode()
        rows = glm_usage.limits(raw.replace(b"1.5", b"0.50"))
        tokens = [detail["usage"] for detail in rows[0]["usageDetails"]]
        self.assertEqual([token.text for token in tokens], ["0.5", "0.50"] * 50)
        self.assertEqual(len({id(token) for token in tokens}), 2)
        self.assertEqual(glm_usage.readings(rows, NOW)["5h"]["remaining_bps"], 8765)

    def test_unused_floats_do_not_build_decimals(self):
        details = [{"modelCode": "search", "usage": count + 0.5} for count in range(100)]
        raw = json.dumps(envelope(dict(MCP, usageDetails=details), SHORT)).encode()
        with patch.object(glm_usage, "number", wraps=glm_usage.number) as parse_decimal:
            windows = glm_usage.readings(glm_usage.limits(raw), NOW)
        self.assertEqual(windows, {"5h": {"remaining_bps": 8765, "reset_at": NOW + 600}})
        self.assertEqual(parse_decimal.call_count, 1)

    def test_oversize_decimals_are_not_cached_or_used_as_percentages(self):
        token = b"0." + b"1" * 63
        raw = json.dumps(envelope(dict(MCP, usage=0.5), SHORT)).encode()
        raw = raw.replace(b"0.5", token)
        rows = glm_usage.limits(raw)
        self.assertIsNot(rows[0]["usage"], glm_usage.limits(raw)[0]["usage"])
        self.assertEqual(glm_usage.readings(rows, NOW)["5h"]["remaining_bps"], 8765)
        self.invoke(raw.replace(b"12.345", token))

    def test_repeated_decimal_percentages_are_converted_once(self):
        if hasattr(glm_usage.number, "cache_clear"):
            glm_usage.number.cache_clear()
        convert = self.mock("glm_usage.Decimal", wraps=glm_usage.Decimal)
        for _ in range(50):
            for text in ("12.345", "20.000000000000000000000000000001"):
                self.assertEqual(str(glm_usage.number(text)), text)
        self.assertEqual(convert.call_count, 2)

    def test_decimal_percentages_do_not_build_fractions(self):
        fraction = self.mock("fractions.Fraction.__new__", wraps=Fraction.__new__)
        for used in range(100):
            row = dict(SHORT, percentage=glm_usage.Real(f"{used}.001"))
            windows = glm_usage.readings([row], NOW)
            self.assertEqual(windows["5h"]["remaining_bps"], 9999 - used * 100)
        self.assertEqual(fraction.call_count, 0)

    def test_integer_percentages_do_not_build_fractions(self):
        fraction = self.mock("fractions.Fraction.__new__", wraps=Fraction.__new__)
        for used in range(101):
            windows = glm_usage.readings([dict(SHORT, percentage=used)], NOW)
            self.assertEqual(windows["5h"]["remaining_bps"], 10000 - used * 100)
        self.assertEqual(fraction.call_count, 0)

    def test_percentage_outside_numeric_limits_names_the_field(self):
        raw = json.dumps(envelope(SHORT, WEEK)).encode()
        reason = "model quota percentage is missing or invalid"
        for token in (
            b"1" * (glm_usage.MAX_NUMBER_CHARS + 1),
            b"0." + b"1" * glm_usage.MAX_NUMBER_CHARS,
            b"1e-129",
            b"1e" + b"9" * 20,
        ):
            with self.subTest(token=token):
                data = raw.replace(b"12.345", token)
                self.invoke(data, "--summary", reason=reason)
                self.invoke(data, "--fetch", *MAPS, reason=reason)

    def test_missing_or_invalid_percentage_names_the_field(self):
        reason = "model quota percentage is missing or invalid"
        for value in (None, PRIVATE, True, -1, 100.01):
            with self.subTest(value=value):
                data = envelope(dict(SHORT, percentage=value), WEEK)
                self.invoke(data, "--summary", reason=reason)
                self.invoke(data, "--fetch", *MAPS, reason=reason)
        row = dict(SHORT)
        del row["percentage"]
        self.invoke(envelope(row, WEEK), "--summary", reason=reason)

    def test_invalid_disabled_flag_explains_the_expected_values(self):
        reason = "disabled flag on a model quota. Check for true or false without quotes."
        for flag in (None, 0, 1, "false", PRIVATE):
            with self.subTest(flag=flag):
                data = envelope(dict(SHORT, disabled=flag), WEEK)
                self.invoke(data, "--summary", reason=reason)
                self.invoke(data, "--fetch", *MAPS, reason=reason)

    def test_disabled_flag_is_read_once_per_model_row(self):
        class CountingRow(dict):
            reads = 0

            def get(self, key, default=None):
                if key == "disabled":
                    self.reads += 1
                return super().get(key, default)

        for row in (CountingRow(WEEK), CountingRow(WEEK, disabled=False)):
            windows = glm_usage.readings([row], NOW)
            self.assertEqual(windows["weekly"]["remaining_bps"], 0)
            self.assertEqual(row.reads, 1)

    def test_reset_time_is_read_once_for_mapping_and_summary(self):
        class CountingRow(dict):
            reads = 0

            def get(self, key, default=None):
                if key == "nextResetTime":
                    self.reads += 1
                return super().get(key, default)

        unused = CountingRow(SHORT, percentage=0, nextResetTime=None)
        windows = glm_usage.readings([unused], NOW, mapped=True)
        self.assertEqual(windows["5h"]["reset_at"], NOW + 300)
        self.assertEqual(unused.reads, 1)

        elapsed = CountingRow(WEEK, nextResetTime=NOW * 1000)
        windows = glm_usage.readings([elapsed], NOW, summary=True)
        self.assertEqual(windows["weekly"]["state"], "reset_elapsed")
        self.assertEqual(elapsed.reads, 1)

    def test_valid_mapped_windows_are_read_once_per_observation(self):
        counted = []

        class CountingWindow(dict):
            def __init__(self, window):
                super().__init__(window)
                self.reads = 0
                counted.append(self)

            def get(self, key, default=None):
                self.reads += 1
                return super().get(key, default)

        original = glm_usage.readings

        def counting(rows, now, **kwargs):
            windows = original(rows, now, **kwargs)
            return {
                period: CountingWindow(window) for period, window in windows.items()
            }

        self.mock("glm_usage.readings", counting)
        short = {"remaining_bps": 8765, "reset_at": NOW + 600}
        week = {"remaining_bps": 0, "reset_at": NOW + 4 * 86400}
        self.invoke(
            envelope(SHORT, WEEK),
            *MAPS,
            expected={"short": short, "week": week},
        )
        self.assertEqual([window.reads for window in counted], [1, 1])

    def test_default_display_does_not_recheck_returned_windows(self):
        counted = []

        class CountingWindow(dict):
            def __init__(self, window):
                super().__init__(window)
                self.reads = 0
                counted.append(self)

            def get(self, key, default=None):
                self.reads += 1
                return super().get(key, default)

        original = glm_usage.readings

        def counting(rows, now, **kwargs):
            windows = original(rows, now, **kwargs)
            return {
                period: CountingWindow(window) for period, window in windows.items()
            }

        self.mock("glm_usage.readings", counting)
        short = {"remaining_bps": 8765, "reset_at": NOW + 600}
        week = {"remaining_bps": 0, "reset_at": NOW + 4 * 86400}
        self.invoke(envelope(SHORT, WEEK), expected={"5h": short, "weekly": week})
        self.invoke(envelope(dict(SHORT, disabled=True), WEEK), expected={"weekly": week})
        self.assertEqual([window.reads for window in counted], [0, 0, 0])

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
                reason = "one UTF-8 JSON object without a byte order mark"
                self.invoke(bad, reason=reason)
                self.invoke(bad, "--fetch", *MAPS, reason=reason)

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

    def test_delayed_read_keeps_output_on_the_original_streams(self):
        other = io.StringIO()
        read = self.stdin.buffer.read

        def switch_streams(size):
            sys.stdout = sys.stderr = other
            return read.return_value

        read.side_effect = switch_streams
        read.return_value = b"{"
        with redirect_stdout(None), redirect_stderr(io.StringIO()) as err:
            self.assertEqual(glm_usage.main([]), 1)
        self.assertIn("standard output", err.getvalue())
        self.invoke(b"{", reason="not valid JSON")
        short = {"remaining_bps": 8765, "reset_at": NOW + 600}
        self.invoke(envelope(SHORT), expected={"5h": short})
        self.assertEqual(other.getvalue(), "")

    def test_closed_stdout_is_reported_on_stderr_without_a_traceback(self):
        class Closed:
            def write(self, text):
                return len(text)

            def flush(self):
                raise BrokenPipeError(PRIVATE)

        self.stdin.buffer.read.return_value = json.dumps(envelope(SHORT)).encode()
        err = io.StringIO()
        with redirect_stdout(Closed()), redirect_stderr(err):
            code = glm_usage.main([])
        self.assertEqual(code, 1)
        self.assertIn("standard output", err.getvalue())
        self.assertNotIn(PRIVATE, err.getvalue())

    def test_short_stdout_write_does_not_report_success(self):
        class ShortWrite(io.StringIO):
            def write(self, text):
                return super().write(text[:1])

        self.stdin.buffer.read.return_value = json.dumps(envelope(SHORT)).encode()
        err = io.StringIO()
        with redirect_stdout(ShortWrite()), redirect_stderr(err):
            code = glm_usage.main([])
        self.assertEqual(code, 1)
        self.assertIn("standard output", err.getvalue())
        self.assertNotIn(PRIVATE, err.getvalue())
        with redirect_stdout(ShortWrite()) as out, redirect_stderr(None):
            self.assertEqual(glm_usage.main([]), 1)
        self.assertEqual(out.getvalue(), "{")

    def test_show_checks_for_missing_stdout_before_using_line(self):
        err = io.StringIO()
        self.assertIs(glm_usage.show(None, None, err), False)
        self.assertEqual(
            err.getvalue(), "Could not write the quota result to standard output.\n"
        )

    def test_missing_stdout_does_not_consume_stdin_or_fetch(self):
        raw = json.dumps(envelope(SHORT)).encode()
        self.stdin.buffer = io.BytesIO(raw)
        self.response.read.return_value = raw
        with redirect_stdout(None), redirect_stderr(io.StringIO()) as err:
            self.assertEqual(glm_usage.main([]), 1)
            self.assertEqual(glm_usage.main(["--fetch"]), 1)
        self.assertEqual(self.stdin.buffer.tell(), 0)
        self.https.assert_not_called()
        self.assertEqual(err.getvalue().count("standard output"), 2)

    def test_missing_stdout_does_not_report_success(self):
        self.stdin.buffer.read.return_value = json.dumps(envelope(SHORT)).encode()
        err = io.StringIO()
        with redirect_stdout(None), redirect_stderr(err):
            code = glm_usage.main([])
        self.assertEqual(code, 1)
        self.assertIn("standard output", err.getvalue())
        self.assertNotIn(PRIVATE, err.getvalue())

    def test_binary_stdout_does_not_consume_stdin_or_fetch(self):
        raw = json.dumps(envelope(SHORT)).encode()
        self.stdin.buffer.read.return_value = raw
        self.response.read.return_value = raw
        with redirect_stdout(io.BytesIO()), redirect_stderr(io.StringIO()):
            self.assertEqual(glm_usage.main([]), 1)
            self.assertEqual(glm_usage.main(["--fetch"]), 1)
        self.stdin.buffer.read.assert_not_called()
        self.https.assert_not_called()

    def test_binary_output_streams_do_not_raise(self):
        self.stdin.buffer.read.return_value = json.dumps(envelope(SHORT)).encode()
        with redirect_stdout(io.BytesIO()) as out, redirect_stderr(io.StringIO()) as err:
            self.assertEqual(glm_usage.main([]), 1)
            self.assertIn("standard output", err.getvalue())
            self.assertNotIn(PRIVATE, err.getvalue())
            with redirect_stderr(io.BytesIO()):
                self.assertEqual(glm_usage.main([]), 1)
        self.assertEqual(out.getvalue(), b"")

    def test_closed_stdout_does_not_consume_stdin_or_fetch(self):
        raw = json.dumps(envelope(SHORT)).encode()
        self.stdin.buffer.read.return_value = raw
        self.response.read.return_value = raw
        out = io.StringIO()
        out.close()
        with redirect_stdout(out), redirect_stderr(io.StringIO()) as err:
            for _ in range(10):
                self.assertEqual(glm_usage.main([]), 1)
                self.assertEqual(glm_usage.main(["--fetch"]), 1)
        self.assertEqual(self.stdin.buffer.read.call_count, 0)
        self.assertEqual(self.connection.request.call_count, 0)
        self.https.assert_not_called()
        self.assertEqual(err.getvalue().count("standard output"), 20)

    def test_closed_text_streams_do_not_raise(self):
        self.stdin.buffer.read.return_value = json.dumps(envelope(SHORT)).encode()
        out, err = io.StringIO(), io.StringIO()
        out.close()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(glm_usage.main([]), 1)
            self.assertIn("standard output", err.getvalue())
            self.assertNotIn(PRIVATE, err.getvalue())
            err.close()
            self.assertEqual(glm_usage.main([]), 1)

    def test_idle_stdin_does_not_wait_forever(self):
        class Pending:
            def result(self, timeout):
                raise glm_usage.FutureTimeout(PRIVATE)

        with patch.object(glm_usage, "background", lambda work: Pending()):
            self.invoke(envelope(SHORT), reason="arrived on stdin")
            self.invoke(envelope(SHORT), "--summary", reason="arrived on stdin")
            self.invoke(envelope(SHORT), *MAPS, reason="arrived on stdin")
        self.stdin.buffer.read.assert_not_called()

    def test_stdin_timeout_tells_the_sender_to_close_the_pipe(self):
        pending = self.mock("glm_usage.background").return_value
        pending.result.side_effect = glm_usage.FutureTimeout(PRIVATE)
        self.invoke(envelope(SHORT), reason="within 10 seconds. Close the pipe")
        pending.result.assert_called_once_with(timeout=10)

    def test_stdin_worker_skips_a_read_after_timeout(self):
        start = self.mock("glm_usage.background")
        start.return_value.result.side_effect = glm_usage.FutureTimeout(PRIVATE)
        self.invoke(envelope(SHORT), reason="within 10 seconds")
        start.call_args.args[0]()
        self.stdin.buffer.read.assert_not_called()

    def test_delayed_read_does_not_consume_the_next_jobs_stdin(self):
        start = self.mock("glm_usage.background")

        def result(timeout):
            with patch.object(glm_usage.sys, "stdin") as other:
                raw = start.call_args.args[0]()
                other.buffer.read.assert_not_called()
                return raw

        start.return_value.result.side_effect = result
        self.invoke(b"{", reason="not valid JSON")
        self.stdin.buffer.read.assert_called_once_with(glm_usage.MAX_BYTES + 1)

    def test_delayed_read_keeps_the_original_stdin_buffer(self):
        start = self.mock("glm_usage.background")
        original = self.stdin.buffer

        def result(timeout):
            self.stdin.buffer = io.BytesIO(b"next job")
            return start.call_args.args[0]()

        start.return_value.result.side_effect = result
        self.invoke(b"{", reason="not valid JSON")
        self.assertEqual(self.stdin.buffer.tell(), 0)
        original.read.assert_called_once_with(glm_usage.MAX_BYTES + 1)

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

    def test_non_object_quota_entries_name_the_expected_shape(self):
        reason = "quota entry must be an object"
        for row in (None, [], PRIVATE, 0, True):
            with self.subTest(row=row):
                data = envelope(row)
                self.invoke(data, reason=reason)
                self.invoke(data, "--summary", reason=reason)
                self.invoke(data, "--fetch", *MAPS, reason=reason)

    def test_missing_or_mistyped_row_type_names_the_field(self):
        reason = "quota entry type is missing or is not a string"
        for row in (
            dict(SHORT, type=None),
            dict(SHORT, type=3),
            dict(SHORT, type=True),
        ):
            with self.subTest(row=row):
                self.invoke(envelope(row), reason=reason)
                self.invoke(envelope(row), "--fetch", *MAPS, reason=reason)
        row = dict(SHORT)
        del row["type"]
        self.invoke(envelope(row), reason=reason)
        self.invoke(envelope(row), "--fetch", *MAPS, reason=reason)

    def test_missing_or_mistyped_model_period_fields(self):
        for field, value in (("unit", "3"), ("number", 5.0)):
            with self.subTest(field=field):
                row = dict(SHORT)
                del row[field]
                self.invoke(envelope(row), "--summary", reason="unrecognized model quota")
                row[field] = value
                self.invoke(envelope(row, WEEK), "--fetch", *MAPS, reason="unrecognized")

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

    def test_saved_file_in_stdin_buffer_is_refused_before_reading(self):
        with tempfile.TemporaryFile() as saved:
            self.stdin.buffer.fileno = saved.fileno
            self.invoke(envelope(SHORT, WEEK), *MAPS, reason="saved file")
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

        for mode in (glm_usage.stat.S_IFBLK, glm_usage.stat.S_IFDIR, glm_usage.stat.S_IFCHR):
            with patch.object(glm_usage.os, "fstat", return_value=Mode(mode)):
                for args in ((), ("--summary",), MAPS):
                    with self.subTest(mode=mode, args=args):
                        self.invoke(envelope(SHORT, WEEK), *args, reason="standard input")
        self.stdin.buffer.read.assert_not_called()

    def test_oversize_response_says_it_is_too_large(self):
        oversize = b" " * (glm_usage.MAX_BYTES + 1)
        self.invoke(oversize, reason="too large")
        self.invoke(oversize, "--fetch", reason="too large")
        self.response.length = glm_usage.MAX_BYTES + 1
        self.invoke(envelope(SHORT), "--fetch", reason="too large")
        self.assertEqual(self.response.read.call_count, 1)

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

    def test_repeated_observations_validate_each_window_name_once(self):
        glm_usage.parse_arguments.cache_clear()
        names = self.mock("glm_usage.WINDOW_NAME", wraps=glm_usage.WINDOW_NAME)
        week = {"remaining_bps": 0, "reset_at": NOW + 4 * 86400}
        for used in range(10):
            data = envelope(dict(SHORT, percentage=used), WEEK)
            short = {"remaining_bps": 10000 - used * 100, "reset_at": NOW + 600}
            self.invoke(data, *MAPS, expected={"short": short, "week": week})
        self.assertEqual(names.fullmatch.call_count, 2)

    def test_missing_or_malformed_limits_list_names_the_field(self):
        for data in (
            {"code": 200},
            {"success": True, "data": None},
            {"code": 200, "data": {}},
            {"code": 200, "data": {"limits": PRIVATE}},
            envelope(*([MCP] * 32), WEEK),
        ):
            with self.subTest(data=data):
                self.invoke(data, reason="data.limits list with at most 32 entries")
                self.invoke(data, "--fetch", *MAPS, reason="data.limits list with at most 32 entries")

    def test_empty_limits_list_reports_no_model_quota(self):
        for args in ((), ("--summary",), MAPS):
            with self.subTest(args=args):
                self.invoke(envelope(), *args, reason="No model quota")

    def test_summary_points_to_zai_when_the_only_model_quota_is_disabled(self):
        data = envelope(MCP, dict(SHORT, disabled=True))
        self.invoke(data, "--fetch", "--summary", reason="disabled. Check Plan Overview in Z.ai")

    def test_only_disabled_rows_report_disabled_not_missing(self):
        for args in ((), ("--summary",), MAPS):
            with self.subTest(args=args):
                self.invoke(envelope(dict(SHORT, disabled=True), dict(WEEK, disabled=True)), *args, reason="disabled")

    def test_envelope_success_is_read_once_per_observation(self):
        class CountingDict(dict):
            reads = 0

            def get(self, key, default=None):
                if key == "success":
                    self.reads += 1
                return super().get(key, default)

        decoded = CountingDict(json.loads(json.dumps(envelope(SHORT))))
        self.mock("glm_usage.DECODER.decode", return_value=decoded)
        self.assertEqual(glm_usage.limits(b"{}"), [SHORT])
        self.assertEqual(decoded.reads, 1)
        del decoded["success"]
        self.assertEqual(glm_usage.limits(b"{}"), [SHORT])
        self.assertEqual(decoded.reads, 2)

    def test_envelope_success_and_error_are_read_once_without_code(self):
        class CountingDict(dict):
            def __contains__(self, key):
                if key in self.reads:
                    self.reads[key] += 1
                return super().__contains__(key)

            def get(self, key, default=None):
                if key in self.reads:
                    self.reads[key] += 1
                return super().get(key, default)

        decoded = CountingDict({"success": True, "data": {"limits": [SHORT]}})
        decoded.reads = {"success": 0, "error": 0}
        self.mock("glm_usage.DECODER.decode", return_value=decoded)
        for _ in range(10):
            self.assertEqual(glm_usage.limits(b"{}"), [SHORT])
        self.assertEqual(decoded.reads, {"success": 10, "error": 10})

        failed = CountingDict({"error": PRIVATE})
        failed.reads = {"success": 0, "error": 0}
        self.mock("glm_usage.DECODER.decode", return_value=failed)
        with self.assertRaises(glm_usage.QuotaError):
            glm_usage.limits(b"{}")
        self.assertEqual(failed.reads, {"success": 1, "error": 1})

    def test_envelope_code_is_read_once_per_observation(self):
        class CountingDict(dict):
            def __contains__(self, key):
                if key == "code":
                    self.reads += 1
                return super().__contains__(key)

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
            del decoded["code"]
            self.assertEqual(glm_usage.limits(b"{}"), [SHORT])
        self.assertEqual(decoded.reads, 11)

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

    def test_identical_failure_replies_are_encoded_once(self):
        if hasattr(glm_usage, "reason_json"):
            glm_usage.reason_json.cache_clear()
        encode = self.mock("glm_usage.ENCODER.encode", wraps=glm_usage.ENCODER.encode)
        for _ in range(32):
            self.invoke(b"{", reason="not valid JSON")
        self.assertEqual(encode.call_count, 1)

    def test_map_rejects_window_name_starting_with_hyphen(self):
        for target in ("-", "-short", "--fetch"):
            with self.subTest(target=target):
                self.invoke(envelope(SHORT), "--map", "5h=" + target, reason="--map 5h=WINDOW")
        self.stdin.buffer.read.assert_not_called()
        self.https.assert_not_called()

    def test_map_error_explains_that_window_names_must_be_ascii(self):
        self.invoke(envelope(SHORT), "--map", "5h=café", reason="ASCII letters")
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

    def test_stdin_reuse_during_a_delayed_read_is_rejected(self):
        original = os.fstat(self.stdin.fileno())
        fields = list(original)
        fields[1] += 1
        reused = os.stat_result(fields)
        with patch.object(glm_usage.os, "fstat", side_effect=(original, reused)):
            self.invoke(envelope(SHORT), reason="standard input")
        self.stdin.buffer.read.assert_called_once_with(glm_usage.MAX_BYTES + 1)


if __name__ == "__main__":
    unittest.main()
