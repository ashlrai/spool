"""Synthetic quota panels only. The Swift fixture excludes native AX code."""

from contextlib import redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

import desktop
import together

NOW = 1798700000
PRIVATE = "PRIVATE_DESKTOP_DATA"
WEEK = ["Weekly quota", "37% used", "Resets in 4 days"]
DAY = ["Daily quota", "12.345% used", "Resets in 1 hour"]

# Compile the same selector with synthetic roles. No AppKit, Accessibility,
# System Events or real application objects are available in this build.
FIXTURE = """
#if !SPOOL_SYNTHETIC_AX
#error("Native UI must not be linked in the fixture")
#endif
final class AXUIElement {
    var role: String
    var label: String
    var items: [AXUIElement]
    var selected = false
    var visible = true
    init(_ role: String, _ label: String = "", _ children: [AXUIElement] = []) {
        self.role = role
        self.label = label
        self.items = children
    }
}
func children(_ item: AXUIElement) throws -> [AXUIElement] { item.items }
func role(_ item: AXUIElement) -> String { item.role }
func named(_ item: AXUIElement, _ label: String) -> Bool { item.label == label }
func visible(_ item: AXUIElement) -> Bool { item.visible }
func selectedTab(_ item: AXUIElement) -> Bool { item.selected }
func staticText(_ item: AXUIElement) -> String? {
    if item.label == "PRIVATE_DESKTOP_DATA" { exit(2) }
    return item.label
}
let heading = AXUIElement("AXHeading", "Usage & limits")
let tab = AXUIElement("AXRadioButton", "Overview")
tab.selected = true
let texts = [
    "Current plan", "Plan price", "$99", "Renews this month", "Your included usage",
    "Weekly quota", "37% used", "Resets in 4 days", "On-demand usage",
    "PRIVATE_DESKTOP_DATA", "13% used", "Resets in 1 day"
].map { AXUIElement("AXStaticText", $0) }
let panel = AXUIElement("AXGroup", "Overview", texts)
let group = AXUIElement("AXGroup", "", [heading, AXUIElement("AXTabGroup", "", [tab]), panel])
let web = AXUIElement("AXWebArea", "", [group])
let window = AXUIElement("AXWindow", "", [AXUIElement("AXTextArea", "", [group]), web])
func read() -> [[String]]? { try? rows(overview(window)) }
let good = read()
precondition(good == [["Weekly quota", "37% used", "Resets in 4 days"]])
for node in [heading, tab, texts[4], texts[5], texts[6], texts[7], texts[8]] {
    node.visible = false
    precondition(read() == nil)
    node.visible = true
}
tab.selected = false
precondition(read() == nil)
tab.selected = true
panel.label = "Billing"
precondition(read() == nil)
panel.label = "Overview"
web.items.append(group)
precondition(read() == nil)
web.items = []
precondition(read() == nil)
print("ok")
"""


@unittest.skipUnless(sys.platform == "darwin", "macOS Swift layout fixture")
class LayoutTests(unittest.TestCase):
    def test_selector_with_synthetic_app_and_no_ax_framework(self):
        source = desktop.HELPER.read_text() + "\n" + FIXTURE
        self.assertEqual(together.swift(self, "SPOOL_SYNTHETIC_AX", source), b"ok\n")


class DesktopTests(unittest.TestCase):
    def setUp(self):
        self.mock("desktop.sys.platform", "darwin")
        self.mock("desktop.time.time", return_value=NOW)
        self.monotonic = self.mock("desktop.time.monotonic", return_value=0)
        self.tools = self.mock("subprocess.run")
        self.launch = self.mock("subprocess.Popen")
        self.child = self.launch.return_value.__enter__.return_value
        self.child.wait.return_value = 0
        self.read = self.mock("desktop.os.read", return_value=b"")
        self.select = self.mock("desktop.select.select", return_value=([1], [], []))
        self.killpg = self.mock("desktop.os.killpg")
        self.mock("desktop.TOOLS_READY", False)

    def mock(self, key, *args, **kwargs):
        ctx = patch(key, *args, **kwargs)
        self.addCleanup(ctx.stop)
        return ctx.start()

    def display(self, rows, expected=None, argv=None):
        payload = rows if isinstance(rows, bytes) else json.dumps(rows).encode()
        self.read.side_effect = [payload, b""]
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            result = desktop.main(["devin"] if argv is None else argv)
        self.assertNotIn(PRIVATE, err.getvalue() + out.getvalue())
        if expected is None:
            self.assertNotEqual(result, 0)
            self.assertEqual(out.getvalue(), "")
            self.assertTrue(err.getvalue().startswith("No display reading."))
            return
        self.assertEqual(result, 0, err.getvalue())
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(
            json.loads(out.getvalue()),
            {
                "version": 1,
                "source": "devin-desktop",
                "observed_at": NOW,
                "windows": expected,
            },
        )
        self.assertNotIn("reset_at", out.getvalue())

    def test_exact_display_only_rows_and_private_child(self):
        weekly = {"remaining_bps": 6300, "reset_hint": "Resets in 4 days"}
        daily = {"remaining_bps": 8765, "reset_hint": "Resets in 1 hour"}
        self.display([WEEK], {"weekly": weekly})
        self.display([DAY, WEEK], {"daily": daily, "weekly": weekly})
        self.display(
            [["Daily quota", "100% used", "Resets in 10 minutes"], WEEK],
            {
                "daily": {"remaining_bps": 0, "reset_hint": "Resets in 10 minutes"},
                "weekly": weekly,
            },
        )
        self.display(
            [["Weekly quota", "0% used", "Resets in 1 day"]],
            {"weekly": {"remaining_bps": 10000, "reset_hint": "Resets in 1 day"}},
        )
        self.tools.assert_not_called()
        self.assertEqual(self.launch.call_args.args[0], ["/usr/bin/swift", str(desktop.HELPER)])
        for call in (self.launch.call_args,):
            self.assertEqual(call.kwargs["env"], {"PATH": "/usr/bin:/bin"})
            self.assertEqual(call.kwargs["stdin"], subprocess.DEVNULL)
            self.assertEqual(call.kwargs["stderr"], subprocess.DEVNULL)
            self.assertEqual(call.kwargs["cwd"], "/")
        self.child.wait.assert_called_with(timeout=15)

    def test_reader_terminated_by_signal_is_named(self):
        for code in (-signal.SIGTERM, -signal.SIGKILL):
            with self.subTest(code=code):
                self.child.wait.return_value = code
                self.read.side_effect = [b""]
                out, err = io.StringIO(), io.StringIO()
                with redirect_stdout(out), redirect_stderr(err):
                    self.assertEqual(desktop.main(["devin"]), 1)
                self.assertEqual(out.getvalue(), "")
                self.assertEqual(
                    err.getvalue(),
                    "No display reading. The macOS reader was terminated by a signal. "
                    "Try again or use an offline mode listed in --help.\n",
                )
        self.tools.assert_not_called()

    def test_terminated_reader_stops_swift_child_too(self):
        self.child.wait.return_value = -signal.SIGTERM
        self.read.side_effect = [b""]
        with self.assertRaisesRegex(desktop.Failure, "terminated by a signal"):
            desktop.read_rows()
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_failed_reader_stops_swift_child_too(self):
        self.child.wait.return_value = 1
        self.read.side_effect = [b""]
        with self.assertRaises(ValueError):
            desktop.read_rows()
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_panel_row_order_does_not_reach_report_bytes(self):
        outputs = []
        for rows in ([DAY, WEEK], [WEEK, DAY]):
            self.read.side_effect = [json.dumps(rows).encode(), b""]
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin"]), 0)
            self.assertEqual(err.getvalue(), "")
            outputs.append(out.getvalue())
        self.assertEqual(outputs[0], outputs[1])

    def test_repeated_panel_reads_check_developer_tools_once(self):
        self.child.wait.return_value = 1
        self.display([WEEK])
        self.display([WEEK])
        self.assertEqual(self.launch.call_count, 2)
        self.assertEqual(self.tools.call_count, 1)

    def test_cold_successful_panel_reads_never_check_developer_tools(self):
        weekly = {"remaining_bps": 6300, "reset_hint": "Resets in 4 days"}
        for _ in range(10):
            with patch("desktop.TOOLS_READY", False):
                self.display([WEEK], {"weekly": weekly})
        self.assertEqual(self.launch.call_count, 10)
        self.tools.assert_not_called()

    def test_unsupported_inputs_never_launch(self):
        for args in (
            [],
            ["Devin"],
            ["devin", PRIVATE],
            ["claude"],
            ["--url", PRIVATE],
            ["devin", "--stdin"],
            ["devin", "--plan", "teams"],
            ["devin", "--plan", "pro", "--demo", "--stdin"],
        ):
            self.display([WEEK], argv=args)
        self.mock("desktop.sys.platform", "linux")
        self.display([WEEK])
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_explicit_plan_requires_complete_rows_and_stays_display_only(self):
        weekly = {"remaining_bps": 6300, "reset_hint": "Resets in 4 days"}
        daily = {"remaining_bps": 8765, "reset_hint": "Resets in 1 hour"}
        pro, max_plan = ["devin", "--plan", "pro"], ["devin", "--plan", "max"]
        self.display([WEEK, DAY], {"weekly": weekly, "daily": daily}, pro)
        self.display([WEEK], {"weekly": weekly}, max_plan)
        self.display([WEEK], argv=pro)
        self.display([DAY], argv=pro)
        self.display([DAY, WEEK], argv=max_plan)

    def test_daily_rows_alone_are_rejected(self):
        self.display([DAY])

    def test_plan_mismatch_in_display_is_named(self):
        expected = (
            "No display reading. The visible quota rows do not match the selected --plan. "
            "Check --plan or run without it.\n"
        )
        for rows, plan in (([WEEK], "pro"), ([DAY, WEEK], "max")):
            self.read.side_effect = [json.dumps(rows).encode(), b""]
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin", "--plan", plan]), 1)
            self.assertEqual(out.getvalue(), "")
            self.assertEqual(err.getvalue(), expected)

    def test_missing_weekly_row_with_plan_is_not_plan_mismatch(self):
        expected = "No display reading. Check Devin's focused Usage & limits panel and --help.\n"
        for plan in ("pro", "max"):
            self.read.side_effect = [json.dumps([DAY]).encode(), b""]
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin", "--plan", plan]), 1)
            self.assertEqual(out.getvalue(), "")
            self.assertEqual(err.getvalue(), expected)

    def test_reject_partial_ambiguous_or_unrelated_data(self):
        for rows in (
            [],
            None,
            {},
            [WEEK, WEEK],
            [DAY, DAY, WEEK],
            [WEEK, DAY[:-1]],
            [["On-demand usage", "40% used", WEEK[2]]],
            [["Current plan", "$50.00", PRIVATE]],
            [WEEK, ["Weekly quota", "100% remaining", DAY[2]]],
            [WEEK + [PRIVATE]],
            [WEEK, [PRIVATE, "5% used", DAY[2]]],
            b"\xff",
            b"[]\n[]",
            b" " * 512 + json.dumps([WEEK]).encode(),
        ):
            self.display(rows)
        for value in ("-1% used", "100.001% used", "8%", "8% remaining", "$8 used", None):
            self.display([[WEEK[0], value, WEEK[2]]])
        for hint in (
            "Resets in 1 days",
            "Resets in 0 days",
            "Resets tomorrow",
            PRIVATE,
            "Resets in 4 days\n" + PRIVATE,
            "Resets in 4 days at midnight",
        ):
            self.display([DAY, [WEEK[0], WEEK[1], hint]])

    def test_nontext_panel_row_values_are_named(self):
        expected = (
            "No display reading. desktop.swift printed a quota row with a nontext value. "
            "Restore the original file or use an offline mode listed in --help.\n"
        )
        for row in (
            [None, WEEK[1], WEEK[2]],
            [WEEK[0], None, WEEK[2]],
            [WEEK[0], WEEK[1], None],
        ):
            self.read.side_effect = [json.dumps([row]).encode(), b""]
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin"]), 1)
            self.assertEqual(out.getvalue(), "")
            self.assertEqual(err.getvalue(), expected)

    def test_malformed_helper_output_is_named(self):
        for payload in (b"\xff", b"{"):
            self.read.side_effect = [payload, b""]
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin"]), 1)
            self.assertEqual(out.getvalue(), "")
            self.assertEqual(
                err.getvalue(),
                "No display reading. desktop.swift did not print one UTF-8 JSON document. "
                "Restore the original file or use an offline mode listed in --help.\n",
            )

    def test_nonlist_helper_output_is_named(self):
        for payload in (b"{}", b"null", b"0", b"\"rows\""):
            with self.subTest(payload=payload):
                self.read.side_effect = [payload, b""]
                out, err = io.StringIO(), io.StringIO()
                with redirect_stdout(out), redirect_stderr(err):
                    self.assertEqual(desktop.main(["devin"]), 1)
                self.assertEqual(out.getvalue(), "")
                self.assertEqual(
                    err.getvalue(),
                    "No display reading. desktop.swift did not print a list of quota rows. "
                    "Restore the original file or use an offline mode listed in --help.\n",
                )

    def test_misshapen_helper_rows_are_named(self):
        for rows in ([1], [None], [{}], [PRIVATE], [WEEK[:-1]], [WEEK + [PRIVATE]], [WEEK, DAY[:-1]]):
            with self.subTest(rows=rows):
                self.read.side_effect = [json.dumps(rows).encode(), b""]
                out, err = io.StringIO(), io.StringIO()
                with redirect_stdout(out), redirect_stderr(err):
                    self.assertEqual(desktop.main(["devin"]), 1)
                self.assertEqual(out.getvalue(), "")
                self.assertEqual(
                    err.getvalue(),
                    "No display reading. desktop.swift did not print a list of quota rows. "
                    "Restore the original file or use an offline mode listed in --help.\n",
                )

    def test_deeply_nested_helper_output_is_named(self):
        self.read.side_effect = [b"[]", b""]
        out, err = io.StringIO(), io.StringIO()
        with patch("desktop.json.loads", side_effect=RecursionError), redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No display reading. desktop.swift printed JSON nested too deeply. "
            "Restore the original file or use an offline mode listed in --help.\n",
        )

    def test_non_json_constants_in_helper_output_are_named(self):
        for payload in (b"NaN", b"Infinity", b"-Infinity"):
            with self.subTest(payload=payload):
                self.read.side_effect = [payload, b""]
                out, err = io.StringIO(), io.StringIO()
                with redirect_stdout(out), redirect_stderr(err):
                    self.assertEqual(desktop.main(["devin"]), 1)
                self.assertEqual(out.getvalue(), "")
                self.assertEqual(
                    err.getvalue(),
                    "No display reading. desktop.swift did not print one UTF-8 JSON document. "
                    "Restore the original file or use an offline mode listed in --help.\n",
                )

    def test_oversized_helper_output_is_named(self):
        self.read.return_value = b" " * 513
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No display reading. desktop.swift printed more than 512 bytes. "
            "Restore the original file or use an offline mode listed in --help.\n",
        )

    def test_oversized_helper_output_is_read_before_reader_exit(self):
        self.read.return_value = b" " * 513
        self.child.wait.side_effect = subprocess.TimeoutExpired(PRIVATE, 15)
        with self.assertRaisesRegex(desktop.Failure, "printed more than 512 bytes"):
            desktop.read_rows()
        self.child.wait.assert_not_called()
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_oversized_helper_output_stops_reader_descendants(self):
        for failure in (None, ProcessLookupError(), PermissionError()):
            with self.subTest(failure=failure):
                self.killpg.reset_mock()
                self.killpg.side_effect = failure
                self.test_oversized_helper_output_is_named()
                self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_oversized_helper_output_stops_group_before_context_exit(self):
        self.read.return_value = b" " * 513

        def exit_child(*args):
            self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)
            return False

        self.launch.return_value.__exit__.side_effect = exit_child
        with self.assertRaisesRegex(desktop.Failure, "printed more than 512 bytes"):
            desktop.read_rows()
        self.launch.return_value.__exit__.assert_called_once()

    def test_unreadable_helper_output_is_named(self):
        self.read.side_effect = OSError(PRIVATE)
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No display reading. The macOS reader's output could not be read. Try again.\n",
        )
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_unselectable_helper_output_is_named(self):
        self.select.side_effect = OSError(PRIVATE)
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No display reading. The macOS reader's output could not be read. Try again.\n",
        )
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_out_of_range_helper_fd_is_named(self):
        for failure in (
            lambda: setattr(self.select, "side_effect", ValueError(PRIVATE)),
            lambda: setattr(self.child.stdout.fileno, "side_effect", ValueError(PRIVATE)),
        ):
            self.select.side_effect = None
            self.child.stdout.fileno.side_effect = None
            self.killpg.reset_mock()
            failure()
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin"]), 1)
            self.assertEqual(out.getvalue(), "")
            self.assertEqual(
                err.getvalue(),
                "No display reading. The macOS reader's output could not be read. Try again.\n",
            )
            self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_interrupted_helper_read_stops_reader_descendants(self):
        self.select.side_effect = KeyboardInterrupt()
        with self.assertRaises(KeyboardInterrupt):
            desktop.read_rows()
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_fragmented_helper_output_appends_each_byte_once(self):
        payload = json.dumps([WEEK]).encode().ljust(512)
        appended = []
        lookups = []

        class Buffer(bytearray):
            def __getattribute__(self, name):
                if name == "extend":
                    lookups.append(True)
                return super().__getattribute__(name)

            def extend(self, chunk):
                appended.append(len(chunk))
                super().extend(chunk)

        self.read.side_effect = [bytes([value]) for value in payload] + [b""]
        with patch("desktop.bytearray", Buffer, create=True):
            self.assertEqual(desktop.read_rows(), [WEEK])
        self.assertEqual(appended, [1] * 512)
        self.assertEqual(len(lookups), 1)
        self.assertEqual(self.read.call_count, 513)
        self.killpg.assert_not_called()

    def test_fragmented_helper_output_checks_length_once_per_read(self):
        payload = json.dumps([WEEK]).encode().ljust(512)
        self.read.side_effect = [bytes([value]) for value in payload] + [b""]
        with patch("desktop.len", wraps=len, create=True) as length:
            self.assertEqual(desktop.read_rows(), [WEEK])
        self.assertEqual(self.read.call_count, 513)
        self.assertEqual(length.call_count, 514)

    def test_fragmented_helper_output_looks_up_len_once(self):
        import dis

        lookups = []
        offsets = {
            instruction.offset
            for instruction in dis.get_instructions(desktop.read_rows)
            if instruction.opname in ("LOAD_GLOBAL", "LOAD_NAME")
            and instruction.argval == "len"
        }

        def trace(frame, event, arg):
            if frame.f_code is desktop.read_rows.__code__:
                frame.f_trace_opcodes = True
                if event == "opcode" and frame.f_lasti in offsets:
                    lookups.append(True)
                return trace
            return None

        payload = json.dumps([WEEK]).encode()
        self.read.side_effect = [bytes([value]) for value in payload] + [b""]
        previous = sys.gettrace()
        try:
            sys.settrace(trace)
            self.assertEqual(desktop.read_rows(), [WEEK])
        finally:
            sys.settrace(previous)
        self.assertEqual(len(lookups), 1)

    def test_fragmented_helper_output_looks_up_stdout_fd_once(self):
        payload = json.dumps([WEEK]).encode()
        self.read.side_effect = [bytes([value]) for value in payload] + [b""]
        self.assertEqual(desktop.read_rows(), [WEEK])
        self.assertEqual(self.child.stdout.fileno.call_count, 1)

    def test_fragmented_helper_output_looks_up_read_once(self):
        payload = json.dumps([WEEK]).encode().ljust(512)
        self.read.side_effect = [bytes([value]) for value in payload] + [b""]
        lookups = []
        read = self.read

        class OperatingSystem:
            def __getattr__(self, name):
                if name == "read":
                    lookups.append(True)
                    return read
                return getattr(os, name)

        with patch("desktop.os", OperatingSystem()):
            self.assertEqual(desktop.read_rows(), [WEEK])
        self.assertEqual(len(lookups), 1)
        self.assertEqual(read.call_count, 513)

    def test_fragmented_helper_output_looks_up_select_and_monotonic_once(self):
        payload = json.dumps([WEEK]).encode().ljust(512)
        self.read.side_effect = [bytes([value]) for value in payload] + [b""]
        select_lookups = []
        monotonic_lookups = []
        real_select = desktop.select
        wait_ready = self.select
        monotonic = self.monotonic

        class SelectModule:
            def __getattr__(self, name):
                if name == "select":
                    select_lookups.append(True)
                    return wait_ready
                return getattr(real_select, name)

        class TimeModule:
            def __getattr__(self, name):
                if name == "monotonic":
                    monotonic_lookups.append(True)
                    return monotonic
                return getattr(time, name)

        with patch("desktop.select", SelectModule()), patch("desktop.time", TimeModule()):
            self.assertEqual(desktop.read_rows(), [WEEK])
        self.assertEqual(len(select_lookups), 1)
        self.assertEqual(len(monotonic_lookups), 1)
        self.assertEqual(wait_ready.call_count, 513)

    def test_fragmented_helper_output_is_read_to_end(self):
        payload = json.dumps([WEEK]).encode()
        self.read.side_effect = [payload[:7], payload[7:19], payload[19:], b""]
        weekly = {"remaining_bps": 6300, "reset_hint": "Resets in 4 days"}
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin"]), 0)
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(json.loads(out.getvalue())["windows"], {"weekly": weekly})
        self.assertEqual(self.read.call_count, 4)

    def test_displayed_reset_fits_its_quota_period(self):
        for label, key, good, bad in (
            ("Daily quota", "daily", ("1 day", "25 hours", "1440 minutes", "1500 minutes"),
             ("4 days", "26 hours", "1501 minutes")),
            ("Weekly quota", "weekly", ("7 days", "169 hours", "10080 minutes", "10140 minutes"),
             ("8 days", "170 hours", "10141 minutes")),
        ):
            for length in good:
                hint = "Resets in " + length
                row = [label, "37% used", hint]
                rows = [row, WEEK] if key == "daily" else [row]
                expected = {key: {"remaining_bps": 6300, "reset_hint": hint}}
                if key == "daily":
                    expected["weekly"] = {"remaining_bps": 6300, "reset_hint": WEEK[2]}
                self.display(rows, expected)
            for length in bad:
                row = [label, "37% used", "Resets in " + length]
                self.display([row, WEEK] if key == "daily" else [row])

    def test_missing_developer_tools_are_named(self):
        def failure():
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin"]), 1)
            self.assertEqual(out.getvalue(), "")
            self.assertNotIn(PRIVATE, err.getvalue())
            return err.getvalue()

        self.child.wait.return_value = 1
        self.tools.side_effect = subprocess.CalledProcessError(2, PRIVATE)
        message = failure()
        self.assertIn("xcode-select --install", message)
        self.assertNotIn("panel", message)
        self.launch.assert_called_once()
        self.tools.side_effect = None
        self.assertIn("panel", failure())

    def test_missing_developer_tool_binaries_are_named(self):
        self.child.wait.return_value = 1
        for step in (self.tools, self.launch):
            step.side_effect = FileNotFoundError(PRIVATE)
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin"]), 1)
            step.side_effect = None
            self.assertEqual(out.getvalue(), "")
            self.assertIn("xcode-select --install", err.getvalue())
            self.assertNotIn("panel", err.getvalue())
            self.assertNotIn(PRIVATE, err.getvalue())

    def test_refused_reader_launch_is_named(self):
        self.launch.side_effect = PermissionError(PRIVATE)
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No display reading. macOS did not let the reader start. "
            "Try again or use an offline mode listed in --help.\n",
        )
        self.assertNotIn(PRIVATE, err.getvalue())
        self.launch.assert_called_once()
        self.tools.assert_not_called()
        self.killpg.assert_not_called()

    def test_reader_failures_do_not_chain_system_error_details(self):
        import traceback

        failures = []
        for step in (self.launch, self.select):
            step.side_effect = PermissionError(PRIVATE)
            with self.assertRaises(desktop.Failure) as stopped:
                desktop.read_rows()
            step.side_effect = None
            failures.append(stopped.exception)
        with (
            patch("desktop.sys.stdin", io.TextIOWrapper(io.BytesIO(b"{}"))),
            patch("threading.Thread.start", side_effect=RuntimeError(PRIVATE)),
            patch("builtins.print", side_effect=lambda text, **kwargs: failures.append(text)),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        self.assertEqual(len(failures), 3)
        for failure in failures:
            with self.subTest(failure=str(failure)):
                self.assertIsInstance(failure, desktop.Failure)
                details = "".join(
                    traceback.format_exception(type(failure), failure, failure.__traceback__)
                )
                self.assertNotIn(PRIVATE, details)

    def test_reader_wait_uses_time_left_in_deadline(self):
        self.monotonic.side_effect = [0, 0, 14, 14]
        self.read.side_effect = [json.dumps([WEEK]).encode(), b""]
        self.assertEqual(desktop.read_rows(), [WEEK])
        self.child.wait.assert_called_with(timeout=1)

    def test_reader_times_out_when_eof_uses_remaining_time(self):
        self.monotonic.side_effect = [0, 0, 14, 15]
        self.read.side_effect = [json.dumps([WEEK]).encode(), b""]
        with self.assertRaises(subprocess.TimeoutExpired):
            desktop.read_rows()
        self.child.wait.assert_not_called()
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_reader_times_out_when_read_uses_remaining_time(self):
        self.monotonic.side_effect = [0, 0, 15]
        self.read.side_effect = [b"[", b"]", b""]
        with self.assertRaises(subprocess.TimeoutExpired):
            desktop.read_rows()
        self.assertEqual(self.select.call_count, 1)
        self.assertEqual(self.read.call_count, 1)
        self.child.wait.assert_not_called()
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_reader_timeout_is_named(self):
        self.child.wait.return_value = 1
        for step in (self.tools, self.child.wait):
            step.side_effect = subprocess.TimeoutExpired(PRIVATE, 15)
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin"]), 1)
            step.side_effect = None
            self.assertEqual(out.getvalue(), "")
            self.assertIn("timed out", err.getvalue())
            self.assertNotIn("panel", err.getvalue())
            self.assertNotIn(PRIVATE, err.getvalue())
        self.assertEqual(self.killpg.call_count, 2)
        self.assertTrue(self.read.called)

    def test_reader_timeout_names_offline_modes(self):
        self.child.wait.side_effect = subprocess.TimeoutExpired(PRIVATE, 15)
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No display reading. The macOS reader timed out. "
            "Try again or use an offline mode listed in --help.\n",
        )

    def test_developer_tools_launch_errors_preserve_missing_binary_advice(self):
        self.child.wait.return_value = 1
        for failure, expected in (
            (PermissionError(PRIVATE),
             "No display reading. The Apple developer tools check could not start. "
             "Try again or use an offline mode listed in --help."),
            (OSError(PRIVATE),
             "No display reading. The Apple developer tools check could not start. "
             "Try again or use an offline mode listed in --help."),
            (FileNotFoundError(PRIVATE), desktop.TOOLS_ERROR),
        ):
            with self.subTest(failure=type(failure).__name__):
                self.tools.side_effect = failure
                out, err = io.StringIO(), io.StringIO()
                with redirect_stdout(out), redirect_stderr(err):
                    self.assertEqual(desktop.main(["devin"]), 1)
                self.assertEqual(out.getvalue(), "")
                self.assertEqual(err.getvalue(), expected + "\n")
                self.assertFalse(desktop.TOOLS_READY)
        self.assertEqual(self.killpg.call_count, 3)

    def test_developer_tools_check_terminated_by_signal_is_named(self):
        self.child.wait.return_value = 1
        for number in (signal.SIGTERM, signal.SIGKILL):
            with self.subTest(number=number):
                self.tools.side_effect = subprocess.CalledProcessError(-number, PRIVATE)
                out, err = io.StringIO(), io.StringIO()
                with redirect_stdout(out), redirect_stderr(err):
                    self.assertEqual(desktop.main(["devin"]), 1)
                self.assertEqual(out.getvalue(), "")
                self.assertEqual(
                    err.getvalue(),
                    "No display reading. The Apple developer tools check was terminated by a signal. "
                    "Try again or use an offline mode listed in --help.\n",
                )
                self.assertFalse(desktop.TOOLS_READY)

    def test_timed_out_developer_tools_check_is_named(self):
        self.child.wait.return_value = 1
        self.tools.side_effect = subprocess.TimeoutExpired(PRIVATE, 2)
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No display reading. The Apple developer tools check timed out. Try again.\n",
        )
        self.assertNotIn(PRIVATE, err.getvalue())
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_open_helper_pipe_times_out(self):
        self.select.return_value = ([], [], [])
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertIn("timed out", err.getvalue())
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)
        self.read.assert_not_called()

    def test_timed_out_reader_stops_swift_child_too(self):
        self.child.wait.side_effect = subprocess.TimeoutExpired(PRIVATE, 15)
        self.display([WEEK])
        self.assertIs(self.launch.call_args.kwargs["start_new_session"], True)
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)
        self.child.kill.assert_not_called()

    def test_interrupted_reader_stops_swift_child_too(self):
        self.child.wait.side_effect = KeyboardInterrupt()
        with self.assertRaises(KeyboardInterrupt):
            desktop.read_rows()
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)
        self.assertTrue(self.read.called)

    def test_terminated_adapter_stops_swift_child_too(self):
        previous = signal.signal(signal.SIGTERM, signal.SIG_DFL)
        self.addCleanup(signal.signal, signal.SIGTERM, previous)

        def terminate(*args):
            handler = signal.getsignal(signal.SIGTERM)
            self.assertTrue(callable(handler))
            handler(signal.SIGTERM, None)

        self.select.side_effect = terminate
        with self.assertRaises(SystemExit) as stopped:
            desktop.read_rows()
        self.assertEqual(stopped.exception.code, 128 + signal.SIGTERM)
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)
        self.assertEqual(signal.getsignal(signal.SIGTERM), signal.SIG_DFL)

    def test_second_signal_does_not_interrupt_reader_cleanup(self):
        for number in (signal.SIGTERM, signal.SIGHUP):
            self.addCleanup(signal.signal, number, signal.signal(number, signal.SIG_DFL))
        stopped_groups = []

        def stop_group(pid, _number):
            signal.raise_signal(signal.SIGTERM)
            signal.raise_signal(signal.SIGHUP)
            stopped_groups.append(pid)

        self.select.side_effect = lambda *args: signal.raise_signal(signal.SIGTERM)
        self.killpg.side_effect = stop_group
        with self.assertRaises(SystemExit) as stopped:
            desktop.read_rows()
        self.assertEqual(stopped.exception.code, 128 + signal.SIGTERM)
        self.assertEqual(stopped_groups, [self.child.pid])
        self.assertEqual(signal.getsignal(signal.SIGTERM), signal.SIG_DFL)
        self.assertEqual(signal.getsignal(signal.SIGHUP), signal.SIG_DFL)

    def test_second_interrupt_does_not_interrupt_reader_cleanup(self):
        previous = signal.signal(signal.SIGINT, signal.default_int_handler)
        self.addCleanup(signal.signal, signal.SIGINT, previous)
        stopped_groups = []

        def stop_group(pid, _number):
            signal.raise_signal(signal.SIGINT)
            stopped_groups.append(pid)

        self.select.side_effect = lambda *args: signal.raise_signal(signal.SIGINT)
        self.killpg.side_effect = stop_group
        with self.assertRaises(KeyboardInterrupt):
            desktop.read_rows()
        self.assertEqual(stopped_groups, [self.child.pid])
        self.assertEqual(signal.getsignal(signal.SIGINT), signal.default_int_handler)

    def test_first_signal_during_failed_reader_cleanup_still_stops_group(self):
        for number in (signal.SIGTERM, signal.SIGHUP):
            self.addCleanup(signal.signal, number, signal.signal(number, signal.SIG_DFL))
        stopped_groups = []

        def stop_group(pid, _number):
            signal.raise_signal(signal.SIGTERM)
            signal.raise_signal(signal.SIGHUP)
            stopped_groups.append(pid)

        self.killpg.side_effect = stop_group
        self.child.wait.return_value = 1
        for ready, failure in (([], subprocess.TimeoutExpired), ([1], ValueError)):
            with self.subTest(failure=failure.__name__):
                stopped_groups.clear()
                self.select.return_value = (ready, [], [])
                with self.assertRaises(failure):
                    desktop.read_rows()
                self.assertEqual(stopped_groups, [self.child.pid])
                self.assertEqual(signal.getsignal(signal.SIGTERM), signal.SIG_DFL)
                self.assertEqual(signal.getsignal(signal.SIGHUP), signal.SIG_DFL)

    def test_hung_up_adapter_stops_swift_child_too(self):
        previous = signal.signal(signal.SIGHUP, signal.SIG_DFL)
        self.addCleanup(signal.signal, signal.SIGHUP, previous)

        def hang_up(*args):
            handler = signal.getsignal(signal.SIGHUP)
            self.assertTrue(callable(handler))
            handler(signal.SIGHUP, None)

        self.select.side_effect = hang_up
        with self.assertRaises(SystemExit) as stopped:
            desktop.read_rows()
        self.assertEqual(stopped.exception.code, 128 + signal.SIGHUP)
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)
        self.assertEqual(signal.getsignal(signal.SIGHUP), signal.SIG_DFL)

    def test_quit_adapter_stops_swift_child_too(self):
        previous = signal.signal(signal.SIGQUIT, signal.SIG_DFL)
        self.addCleanup(signal.signal, signal.SIGQUIT, previous)

        def quit_adapter(*args):
            handler = signal.getsignal(signal.SIGQUIT)
            self.assertTrue(callable(handler))
            handler(signal.SIGQUIT, None)

        self.select.side_effect = quit_adapter
        with self.assertRaises(SystemExit) as stopped:
            desktop.read_rows()
        self.assertEqual(stopped.exception.code, 128 + signal.SIGQUIT)
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)
        self.assertEqual(signal.getsignal(signal.SIGQUIT), signal.SIG_DFL)

    def test_worker_thread_read_keeps_reader_cleanup(self):
        import threading

        for number in (signal.SIGTERM, signal.SIGHUP):
            self.addCleanup(signal.signal, number, signal.signal(number, signal.SIG_DFL))
        results = []

        def run():
            try:
                results.append(desktop.read_rows())
            except BaseException as exc:
                results.append(type(exc))

        def read_in_worker():
            worker = threading.Thread(target=run)
            worker.start()
            worker.join(5)

        self.read.side_effect = [json.dumps([WEEK]).encode(), b""]
        read_in_worker()
        self.assertEqual(results, [[WEEK]])
        self.killpg.assert_not_called()
        self.select.side_effect = KeyboardInterrupt()
        read_in_worker()
        self.assertEqual(results, [[WEEK], KeyboardInterrupt])
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)

    def test_signal_during_handler_installation_restores_default(self):
        real_signal = signal.signal
        for number in (signal.SIGTERM, signal.SIGHUP):
            self.addCleanup(real_signal, number, real_signal(number, signal.SIG_DFL))

        for target in (signal.SIGTERM, signal.SIGHUP):
            with self.subTest(target=target):
                self.killpg.reset_mock()

                def install(number, handler, target=target):
                    previous = real_signal(number, handler)
                    if number == target and handler is desktop.exit_on_signal:
                        handler(number, None)
                    return previous

                with patch("desktop.signal.signal", side_effect=install):
                    with self.assertRaises(SystemExit) as stopped:
                        desktop.read_rows()
                self.assertEqual(stopped.exception.code, 128 + target)
                self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)
                self.assertEqual(signal.getsignal(signal.SIGTERM), signal.SIG_DFL)
                self.assertEqual(signal.getsignal(signal.SIGHUP), signal.SIG_DFL)

    def test_timed_out_reader_that_already_exited_still_reports_timeout(self):
        self.child.wait.side_effect = subprocess.TimeoutExpired(PRIVATE, 15)
        self.killpg.side_effect = ProcessLookupError()
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertIn("timed out", err.getvalue())
        self.assertNotIn("panel", err.getvalue())
        self.assertNotIn(PRIVATE, err.getvalue())
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)
        self.assertTrue(self.read.called)

    def test_timed_out_reader_killpg_permission_error_still_reports_timeout(self):
        self.child.wait.side_effect = subprocess.TimeoutExpired(PRIVATE, 15)
        self.killpg.side_effect = PermissionError()
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertIn("timed out", err.getvalue())
        self.assertNotIn("panel", err.getvalue())
        self.assertNotIn(PRIVATE, err.getvalue())
        self.killpg.assert_called_once_with(self.child.pid, signal.SIGKILL)
        self.assertTrue(self.read.called)

    def test_unsupported_computer_is_named(self):
        for key, value, expected in (
            ("desktop.sys.platform", "linux", "This computer is not macOS"),
            ("desktop.HELPER", Path("/nonexistent/desktop.swift"), "desktop.swift is missing"),
        ):
            out, err = io.StringIO(), io.StringIO()
            with patch(key, value), redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin"]), 1)
            self.assertEqual(out.getvalue(), "")
            self.assertIn(expected, err.getvalue())
            self.assertNotIn("panel", err.getvalue())
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_symlinked_helper_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "other.swift"
            target.write_text('print("[]")\n')
            link = Path(tmp) / "desktop.swift"
            link.symlink_to(target)
            with patch("desktop.HELPER", link):
                self.display([WEEK])
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_world_writable_helper_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            helper = Path(tmp) / "desktop.swift"
            helper.write_text('print("[]")\n')
            helper.chmod(0o666)
            with patch("desktop.HELPER", helper):
                self.display([WEEK])
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_group_writable_helper_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            helper = Path(tmp) / "desktop.swift"
            helper.write_text('print("[]")\n')
            helper.chmod(0o660)
            with patch("desktop.HELPER", helper):
                self.display([WEEK])
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_writable_helper_folder_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp) / "folder"
            folder.mkdir()
            helper = folder / "desktop.swift"
            helper.write_text('print("[]")\n')
            helper.chmod(0o600)
            folder.chmod(0o777)
            try:
                with patch("desktop.HELPER", helper):
                    self.display([WEEK])
            finally:
                folder.chmod(0o700)
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_writable_helper_ancestor_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            shared = Path(tmp) / "shared"
            shared.mkdir()
            folder = shared / "folder"
            folder.mkdir()
            helper = folder / "desktop.swift"
            helper.write_text('print("[]")\n')
            helper.chmod(0o600)
            folder.chmod(0o700)
            shared.chmod(0o777)
            try:
                out, err = io.StringIO(), io.StringIO()
                with patch("desktop.HELPER", helper), redirect_stdout(out), redirect_stderr(err):
                    self.assertEqual(desktop.main(["devin"]), 1)
                self.assertEqual(out.getvalue(), "")
                self.assertIn("ancestor directory", err.getvalue())
                self.assertNotIn(str(shared), err.getvalue())
            finally:
                shared.chmod(0o700)
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_relative_helper_with_writable_working_directory_ancestor_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            shared = Path(tmp).resolve() / "shared"
            shared.mkdir()
            folder = shared / "folder"
            folder.mkdir(mode=0o700)
            helper = folder / "desktop.swift"
            helper.write_text('print("[]")\n')
            helper.chmod(0o600)
            previous = os.getcwd()
            shared.chmod(0o777)
            try:
                os.chdir(folder)
                self.assertIs(desktop.regular_file(Path("desktop.swift")), False)
            finally:
                os.chdir(previous)
                shared.chmod(0o700)

    def test_symlink_in_writable_helper_ancestor_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            folder = root / "folder"
            folder.mkdir()
            helper = folder / "desktop.swift"
            helper.write_text('print("[]")\n')
            helper.chmod(0o600)
            folder.chmod(0o700)
            shared = root / "shared"
            shared.mkdir()
            (shared / "link").symlink_to(folder)
            shared.chmod(0o777)
            try:
                with patch("desktop.HELPER", shared / "link" / "nested" / "desktop.swift"):
                    (folder / "nested").mkdir()
                    (folder / "nested" / "desktop.swift").write_text('print("[]")\n')
                    self.display([WEEK])
            finally:
                shared.chmod(0o700)
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_other_user_helper_or_folder_is_refused(self):
        real_lstat = Path.lstat
        other_uid = os.geteuid() + 1

        class Stat:
            def __init__(self, mode, uid):
                self.st_mode = mode
                self.st_uid = uid

        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp) / "folder"
            folder.mkdir()
            helper = folder / "desktop.swift"
            helper.write_text('print("[]")\n')
            helper.chmod(0o600)
            for target in (helper, folder):
                def fake_lstat(path, *args, target=target, **kwargs):
                    st = real_lstat(path, *args, **kwargs)
                    uid = other_uid if os.fspath(path) == os.fspath(target) else st.st_uid
                    return Stat(st.st_mode, uid)

                with patch("desktop.HELPER", helper), patch.object(Path, "lstat", fake_lstat):
                    self.display([WEEK])
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_unreadable_helper_is_refused_and_named(self):
        with tempfile.TemporaryDirectory() as tmp:
            helper = Path(tmp) / "desktop.swift"
            helper.write_text('print("[]")\n')
            helper.chmod(0o000)
            self.read.return_value = json.dumps([WEEK]).encode()
            out, err = io.StringIO(), io.StringIO()
            with (
                patch("desktop.HELPER", helper),
                patch("desktop.os.access", return_value=False),
                redirect_stdout(out),
                redirect_stderr(err),
            ):
                self.assertEqual(desktop.main(["devin"]), 1)
            self.assertEqual(out.getvalue(), "")
            self.assertIn("is not readable", err.getvalue())
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_refused_helper_file_is_named(self):
        def failure(path):
            out, err = io.StringIO(), io.StringIO()
            with patch("desktop.HELPER", path), redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin"]), 1)
            self.assertEqual(out.getvalue(), "")
            return err.getvalue()

        refused = (
            "No display reading. desktop.swift beside this adapter is a link, is not "
            "readable, or the helper, its folder or an ancestor directory is not trusted. "
            "Restore the original helper in a trusted private location, or use an offline mode listed in --help.\n"
        )
        missing = (
            "No display reading. desktop.swift is missing beside this adapter. "
            "Restore the original file there or use an offline mode listed in --help.\n"
        )
        with tempfile.TemporaryDirectory() as tmp:
            helper = Path(tmp) / "desktop.swift"
            link = Path(tmp) / "other.swift"
            self.assertEqual(failure(helper), missing)
            helper.write_text('print("[]")\n')
            link.symlink_to(helper)
            self.assertEqual(failure(link), refused)
            helper.chmod(0o666)
            self.assertEqual(failure(helper), refused)
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_inaccessible_helper_status_is_refused_not_missing(self):
        real_lstat = Path.lstat

        def deny(path, *args, **kwargs):
            if os.fspath(path) == os.fspath(desktop.HELPER):
                raise PermissionError("denied")
            return real_lstat(path, *args, **kwargs)

        out, err = io.StringIO(), io.StringIO()
        with (
            patch.object(Path, "lstat", deny),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertIn("is not readable", err.getvalue())
        self.assertNotIn("missing", err.getvalue())
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_panel_reads_helper_status_once(self):
        reads = []
        real_stat, real_lstat = Path.stat, Path.lstat
        depth = {"n": 0}

        def note(kind, real, path, args, kwargs):
            if os.fspath(path) == os.fspath(desktop.HELPER) and depth["n"] == 0:
                reads.append(kind)
            depth["n"] += 1
            try:
                return real(path, *args, **kwargs)
            finally:
                depth["n"] -= 1

        weekly = {"remaining_bps": 6300, "reset_hint": "Resets in 4 days"}
        with patch.object(
            Path, "stat", lambda path, *args, **kwargs: note("stat", real_stat, path, args, kwargs)
        ), patch.object(
            Path, "lstat", lambda path, *args, **kwargs: note("lstat", real_lstat, path, args, kwargs)
        ):
            self.display([WEEK], {"weekly": weekly})
            self.display([WEEK], {"weekly": weekly})
        self.assertEqual(reads, ["lstat", "lstat"])

    def test_missing_or_refused_helper_reads_status_once(self):
        reads = []
        real_lstat = Path.lstat
        real_lexists = os.path.lexists

        def note_lstat(path, *args, **kwargs):
            if os.fspath(path) == os.fspath(desktop.HELPER):
                reads.append("lstat")
            return real_lstat(path, *args, **kwargs)

        def note_lexists(path):
            if os.fspath(path) == os.fspath(desktop.HELPER):
                reads.append("lexists")
            return real_lexists(path)

        with tempfile.TemporaryDirectory() as tmp:
            missing = Path(tmp) / "desktop.swift"
            writable = Path(tmp) / "writable.swift"
            writable.write_text('print("[]")\n')
            writable.chmod(0o666)
            with (
                patch.object(Path, "lstat", note_lstat),
                patch("desktop.os.path.lexists", side_effect=note_lexists),
            ):
                for helper in (missing, writable):
                    with patch("desktop.HELPER", helper):
                        self.display([WEEK])
        self.assertEqual(reads, ["lstat", "lstat"])

    def test_refused_helper_skips_ancestor_lstat_walk(self):
        calls = []
        real_lstat = os.lstat

        def note_lstat(path, *args, **kwargs):
            if os.fspath(path) != os.fspath(desktop.HELPER):
                calls.append(path)
            return real_lstat(path, *args, **kwargs)

        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            for i in range(10):
                folder = folder / f"d{i}"
            folder.mkdir(parents=True)
            helper = folder / "desktop.swift"
            helper.write_text('print("[]")\n')
            helper.chmod(0o666)
            with patch("desktop.HELPER", helper), patch("desktop.os.lstat", side_effect=note_lstat):
                self.display([WEEK])
        self.assertEqual(calls, [])

    def test_unreadable_panel_text_does_not_reach_exception(self):
        for payload in (PRIVATE.encode() + b"\xff", PRIVATE.encode()):
            with self.subTest(payload=payload):
                self.read.side_effect = [payload, b""]
                with self.assertRaises(ValueError) as failure:
                    desktop.read_rows()
                details = repr(failure.exception) + repr(vars(failure.exception))
                self.assertNotIn(PRIVATE, details)
                self.assertIsInstance(failure.exception, desktop.Failure)
                self.assertIsNone(failure.exception.__context__)

    def test_unknown_panel_label_does_not_reach_exception(self):
        with self.assertRaises((KeyError, ValueError)) as failure:
            desktop.report([[PRIVATE, WEEK[1], WEEK[2]]], NOW)
        self.assertNotIn(PRIVATE, repr(failure.exception))

    def test_report_reuses_compiled_patterns(self):
        calls = []
        real_fullmatch = desktop.re.fullmatch

        def note(*args, **kwargs):
            calls.append(args[0])
            return real_fullmatch(*args, **kwargs)

        with patch("desktop.re.fullmatch", side_effect=note):
            desktop.report([DAY, WEEK], NOW)
            desktop.report([DAY, WEEK], NOW)
        self.assertEqual(calls, [])

    def test_report_never_sorts_fixed_window_keys(self):
        calls = []
        real_sorted = sorted

        def note(values):
            calls.append(list(values))
            return real_sorted(values)

        with patch("desktop.sorted", side_effect=note, create=True):
            for _ in range(10):
                desktop.report([DAY, WEEK], NOW)
        self.assertEqual(calls, [])

    def test_error_map_reuses_cached_mapping(self):
        with patch.dict(desktop.ERROR_MAPS, {}, clear=True):
            maps = [desktop.error_map() for _ in range(10)]
        self.assertEqual(len({id(mapping) for mapping in maps}), 1)
        self.assertEqual(maps[0][FileNotFoundError], desktop.TOOLS_ERROR)
        self.assertEqual(maps[0][subprocess.CalledProcessError], desktop.TOOLS_ERROR)
        self.assertIn("timed out", maps[0][subprocess.TimeoutExpired])

    def test_help_flags_print_usage_without_launching(self):
        for argv in (["--help"], ["-h"], ["devin", "--help"], ["devin", "-h"]):
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(argv), 0)
            self.assertEqual(out.getvalue(), desktop.__doc__ + "\n")
            self.assertEqual(err.getvalue(), "")
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_help_flag_after_plan_or_mode_prints_usage(self):
        for command in (
            ["devin", "--plan"],
            ["devin", "--plan", "pro"],
            ["devin", "--plan", "max", "--stdin"],
        ):
            for flag in ("--help", "-h"):
                with self.subTest(command=command, flag=flag):
                    out, err = io.StringIO(), io.StringIO()
                    with redirect_stdout(out), redirect_stderr(err):
                        self.assertEqual(desktop.main(command + [flag]), 0)
                    self.assertEqual(out.getvalue(), desktop.__doc__ + "\n")
                    self.assertEqual(err.getvalue(), "")
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_stripped_help_text_never_reads_the_panel(self):
        for argv in (["--help"], ["-h"], ["devin", "--help"], ["devin", "-h"]):
            out, err = io.StringIO(), io.StringIO()
            with patch("desktop.__doc__", None), redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(argv), 0)
            self.assertEqual(out.getvalue(), "No help text under -OO. Run again without it.\n")
            self.assertEqual(err.getvalue(), "")
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_unwritable_stdout_on_help_is_named(self):
        class BlockedOutput:
            def write(self, _text):
                raise BrokenPipeError()

        err = io.StringIO()
        with patch("desktop.sys.stdout", BlockedOutput()), redirect_stderr(err):
            self.assertEqual(desktop.main(["--help"]), 1)
        self.assertEqual(
            err.getvalue(),
            "No output. The report could not be written to standard output. "
            "Run again with it open and writable.\n",
        )

    def test_unwritable_stdout_does_not_chain_system_error_details(self):
        import traceback

        failures = []

        def write(text, file=None, flush=False):
            if file is None:
                raise OSError(PRIVATE)
            failures.append(text)

        with redirect_stdout(io.StringIO()), patch("builtins.print", side_effect=write):
            self.assertEqual(desktop.main(["--help"]), 1)
        self.assertEqual(len(failures), 1)
        failure = failures[0]
        self.assertIsInstance(failure, desktop.Failure)
        details = "".join(
            traceback.format_exception(type(failure), failure, failure.__traceback__)
        )
        self.assertNotIn(PRIVATE, details)

    def test_missing_stdout_is_named(self):
        err = io.StringIO()
        with patch("desktop.sys.stdout", None), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--demo"]), 1)
        self.assertEqual(
            err.getvalue(),
            "No output. The report could not be written to standard output. "
            "Run again with it open and writable.\n",
        )

    def test_missing_stdout_launches_no_reader(self):
        err = io.StringIO()
        with patch("desktop.sys.stdout", None), redirect_stderr(err):
            for _ in range(10):
                self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(self.launch.call_count, 0)
        self.assertEqual(
            err.getvalue(),
            10 * (
                "No output. The report could not be written to standard output. "
                "Run again with it open and writable.\n"
            ),
        )

    def test_closed_stdout_launches_no_reader(self):
        out, err = io.StringIO(), io.StringIO()
        out.close()
        with patch("desktop.sys.stdout", out), redirect_stderr(err):
            for _ in range(10):
                self.assertEqual(desktop.main(["devin"]), 1)
        self.assertEqual(self.launch.call_count, 0)
        self.assertEqual(
            err.getvalue(),
            10 * (
                "No output. The report could not be written to standard output. "
                "Run again with it open and writable.\n"
            ),
        )

    def test_unlisted_mode_is_named_when_stdout_is_missing(self):
        err = io.StringIO()
        with patch("desktop.sys.stdout", None), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin", "--plan", "pro", PRIVATE]), 1)
        self.assertEqual(err.getvalue(), "No reading. The mode is not one listed in --help.\n")
        self.launch.assert_not_called()

    def test_missing_stderr_does_not_send_failure_to_stdout(self):
        out = io.StringIO()
        with patch("desktop.sys.stderr", None), redirect_stdout(out):
            self.assertEqual(desktop.main([]), 1)
        self.assertEqual(out.getvalue(), "")
        self.launch.assert_not_called()

    def test_unwritable_stderr_still_returns_failure(self):
        class BlockedError:
            closed = False

            def write(self, _text):
                raise BrokenPipeError()

            def close(self):
                self.closed = True

        out, blocked = io.StringIO(), BlockedError()
        with patch("desktop.sys.stderr", blocked), redirect_stdout(out):
            self.assertEqual(desktop.main([]), 1)
        self.assertTrue(blocked.closed)
        self.assertEqual(out.getvalue(), "")
        self.launch.assert_not_called()

    def test_unlisted_command_is_named(self):
        def failure(argv):
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(argv), 1)
            self.assertEqual(out.getvalue(), "")
            self.assertNotIn(PRIVATE, err.getvalue())
            return err.getvalue()

        for argv in (
            [],
            ["devin", "--stdin"],
            ["devin", "--plan", "teams"],
            ["devin", "--plan", "pro", PRIVATE],
            ["devin", "--plan", "pro", "--demo", "--stdin"],
        ):
            message = failure(argv)
            self.assertIn("not one listed in --help", message)
            self.assertNotIn("panel", message)
            self.assertNotIn("limits", message)
        self.tools.assert_not_called()
        self.launch.assert_not_called()
        self.child.wait.return_value = 1
        self.assertIn("panel", failure(["devin"]))

    def test_unsupported_plan_names_valid_choices(self):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(desktop.main(["devin", "--plan", "teams", "--stdin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No display reading. The selected plan is not one listed in --help. "
            "Use --plan pro or --plan max.\n",
        )
        self.launch.assert_not_called()

    def test_mode_without_plan_names_missing_plan(self):
        for mode in ("--demo", "--stdin", "--unavailable"):
            with self.subTest(mode=mode):
                out, err = io.StringIO(), io.StringIO()
                with redirect_stdout(out), redirect_stderr(err):
                    self.assertEqual(desktop.main(["devin", mode]), 1)
                self.assertEqual(out.getvalue(), "")
                self.assertEqual(
                    err.getvalue(),
                    "No display reading. The command is not one listed in --help. "
                    f"Put --plan pro or --plan max before {mode}.\n",
                )
        self.tools.assert_not_called()
        self.launch.assert_not_called()

    def test_no_tools_permission_or_stale_child_output(self):
        self.child.wait.return_value = 1
        self.tools.side_effect = subprocess.CalledProcessError(1, PRIVATE)
        self.display([WEEK])
        self.tools.side_effect = None
        self.display([WEEK])
        self.child.wait.side_effect = subprocess.TimeoutExpired(PRIVATE, 15)
        self.display([WEEK])
        self.assertEqual(self.killpg.call_count, 3)
        self.assertTrue(self.read.called)


class IncludedTests(unittest.TestCase):
    def read(self, payload, plan="pro", valid=False, error=None, now=NOW):
        raw = payload if isinstance(payload, bytes) else json.dumps(payload).encode()
        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.sys.stdin", io.TextIOWrapper(io.BytesIO(raw))),
            patch("desktop.time.time", return_value=now),
            patch("desktop.read_rows") as panel,
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            result = desktop.main(["devin", "--plan", plan, "--stdin"])
        panel.assert_not_called()
        self.assertNotIn(PRIVATE, out.getvalue() + err.getvalue())
        self.assertEqual(result == 0, valid)
        if valid:
            self.assertEqual(err.getvalue(), "")
            return json.loads(out.getvalue())
        self.assertEqual(out.getvalue(), "")
        if error is None:
            self.assertTrue(err.getvalue().startswith("No reading."))
        else:
            self.assertEqual(err.getvalue(), error + "\n")

    def test_interrupted_script_exits_without_a_traceback(self):
        import runpy

        with (
            patch("desktop.sys.argv", ["desktop.py", "devin", "--plan", "max", "--stdin"]),
            patch("desktop.sys.stdin", io.TextIOWrapper(io.BytesIO(b"{}"))),
            patch("threading.Thread.join", side_effect=KeyboardInterrupt),
        ):
            try:
                runpy.run_path(desktop.__file__, run_name="__main__")
            except SystemExit as stopped:
                code = stopped.code
            except KeyboardInterrupt:
                code = None
        self.assertEqual(code, 128 + signal.SIGINT)

    def test_empty_stdin_is_named(self):
        message = (
            "No reading. Standard input contains no balance. "
            "Send the included balance shown in --demo, then close standard input."
        )
        for payload in (b"", b" \t\r\n"):
            self.read(payload, error=message)

    def test_empty_stdin_after_byte_order_mark_is_named(self):
        message = (
            "No reading. Standard input contains no balance. "
            "Send the included balance shown in --demo, then close standard input."
        )
        for payload in (b"\xef\xbb\xbf", b"\xef\xbb\xbf\r\n"):
            with self.subTest(payload=payload):
                self.read(payload, error=message)

    def test_stdin_blank_check_does_not_copy_input(self):
        copies = []

        class Buffer(bytearray):
            def strip(self):
                copies.append(len(self))
                return super().strip()

            def removeprefix(self, prefix):
                copies.append(len(self))
                return super().removeprefix(prefix)

        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        payload = json.dumps(obj).encode()
        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.bytearray", Buffer, create=True),
            patch("desktop.sys.stdin", io.TextIOWrapper(io.BytesIO(payload))),
            patch("desktop.time.time", return_value=NOW),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 0)
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(json.loads(out.getvalue())["windows"], {"devin-max-week": week})
        self.assertGreater(len(payload), 100)
        self.assertEqual(copies, [])

    def test_unparseable_stdin_is_named(self):
        message = "No reading. The input is not one UTF-8 JSON document. Compare it with --demo."
        for payload in (b"\xff", b"{", b"[]\n{}"):
            self.read(payload, error=message)
        for payload in ([], None, True, 1, 1.5, PRIVATE):
            with self.subTest(payload=payload):
                self.read(
                    payload,
                    error=(
                        "No reading. The input must be a JSON object. "
                        "Send the included balance in the input format shown in --demo."
                    ),
                )

    def test_unparseable_stdin_does_not_chain_parser_details(self):
        import traceback

        printed = []

        def capture(*args, **kwargs):
            printed.append(args[0])

        with (
            patch("desktop.sys.stdin", io.TextIOWrapper(io.BytesIO(PRIVATE.encode() + b"\xff"))),
            patch("builtins.print", side_effect=capture),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        self.assertEqual(len(printed), 1)
        failure = printed[0]
        self.assertIsInstance(failure, desktop.Failure)
        details = "".join(
            traceback.format_exception(type(failure), failure, failure.__traceback__)
        )
        self.assertNotIn("UnicodeDecodeError", details)
        self.assertNotIn("0xff", details)

    def test_non_json_constants_in_stdin_are_named(self):
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        for constant in ("NaN", "Infinity", "-Infinity"):
            with self.subTest(constant=constant):
                payload = json.dumps(obj).replace('"remaining_bps": 6300',
                                                  '"remaining_bps": ' + constant)
                self.read(
                    payload.encode(), "max",
                    error="No reading. The input is not one UTF-8 JSON document. Compare it with --demo.",
                )

    def test_stdin_byte_order_mark_is_accepted(self):
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        result = self.read(b"\xef\xbb\xbf" + json.dumps(obj).encode(), "max", valid=True)
        self.assertEqual(result["windows"], {"devin-max-week": week})

    def test_deeply_nested_stdin_is_named(self):
        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.sys.stdin", io.TextIOWrapper(io.BytesIO(b"[]"))),
            patch("desktop.json.loads", side_effect=RecursionError),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No reading. The input JSON is nested too deeply. Compare it with --demo.\n",
        )

    def test_unwritable_stdout_is_named(self):
        class BlockedOutput:
            def write(self, text):
                return len(text)

            def flush(self):
                raise BrokenPipeError()

        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        raw = json.dumps(obj).encode()
        err = io.StringIO()
        with (
            patch("desktop.sys.stdin", io.TextIOWrapper(io.BytesIO(raw))),
            patch("desktop.time.time", return_value=NOW),
            patch("desktop.sys.stdout", BlockedOutput()),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        self.assertEqual(
            err.getvalue(),
            "No output. The report could not be written to standard output. "
            "Run again with it open and writable.\n",
        )

    def test_fragmented_stdin_appends_each_byte_once(self):
        import threading

        events = []
        lookups = []

        class Event(threading.Event):
            def __init__(self):
                super().__init__()
                events.append(self)

            def __getattribute__(self, name):
                if name == "is_set" and events and self is events[0]:
                    lookups.append(True)
                return super().__getattribute__(name)

        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        payload = json.dumps(obj).encode()
        appended = []
        extend_lookups = []
        starts = []

        class Starts(bytes):
            def __contains__(self, value):
                starts.append(value)
                return super().__contains__(value)

        class Buffer(bytearray):
            def __getattribute__(self, name):
                if name == "extend":
                    extend_lookups.append(True)
                return super().__getattribute__(name)

            def extend(self, chunk):
                appended.append(len(chunk))
                super().extend(chunk)

        class FragmentedInput:
            buffer = None

            def __init__(self):
                self.buffer = self
                self.chunks = iter(bytes([value]) for value in payload)

            def read(self, _limit):
                return next(self.chunks, b"")

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.bytearray", Buffer, create=True),
            patch("desktop.JSON_STARTS", Starts(desktop.JSON_STARTS)),
            patch("threading.Event", Event),
            patch("desktop.sys.stdin", FragmentedInput()),
            patch("desktop.time.time", return_value=NOW),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 0)
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(json.loads(out.getvalue())["windows"], {"devin-max-week": week})
        self.assertEqual(appended, [1] * len(payload))
        self.assertEqual(starts, [b"{"])
        self.assertEqual(len(extend_lookups), 1)
        self.assertGreater(len(payload), 100)
        self.assertEqual(len(lookups), 1)

    def test_fragmented_stdin_checks_stop_before_and_after_each_read(self):
        import threading

        events = []
        checks = []
        reads = []

        class Event(threading.Event):
            def __init__(self):
                super().__init__()
                events.append(self)

            def is_set(self):
                if self is events[0]:
                    checks.append(True)
                return super().is_set()

        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        payload = json.dumps(obj).encode()

        class FragmentedInput:
            buffer = None

            def __init__(self):
                self.buffer = self
                self.chunks = iter(bytes([value]) for value in payload)

            def read(self, _limit):
                reads.append(True)
                return next(self.chunks, b"")

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("threading.Event", Event),
            patch("desktop.sys.stdin", FragmentedInput()),
            patch("desktop.time.time", return_value=NOW),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 0)
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(json.loads(out.getvalue())["windows"], {"devin-max-week": week})
        self.assertEqual(len(reads), len(payload) + 1)
        self.assertEqual(len(checks), 2 * len(reads))

    def test_stdin_reader_stopped_during_append_starts_no_further_read(self):
        import threading

        events = []
        reads = []

        class Event(threading.Event):
            def __init__(self):
                super().__init__()
                events.append(self)

        class Buffer(bytearray):
            def extend(self, chunk):
                super().extend(chunk)
                events[0].set()

        class OpenInput:
            @property
            def buffer(self):
                return self

            def read(self, _limit):
                reads.append(True)
                return b" "

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.bytearray", Buffer, create=True),
            patch("threading.Event", Event),
            patch("desktop.sys.stdin", OpenInput()),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        self.assertEqual(reads, [True])
        self.assertEqual(out.getvalue(), "")
        self.assertIn("did not finish within 15 seconds", err.getvalue())

    def test_fragmented_stdin_looks_up_read_once(self):
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        payload = json.dumps(obj).encode()
        lookups = []

        class FragmentedInput:
            @property
            def buffer(self):
                return self

            @property
            def read(self):
                lookups.append(True)
                return self.chunk

            def __init__(self):
                self.chunks = iter(bytes([value]) for value in payload)

            def chunk(self, _limit):
                return next(self.chunks, b"")

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.sys.stdin", FragmentedInput()),
            patch("desktop.time.time", return_value=NOW),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 0)
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(json.loads(out.getvalue())["windows"], {"devin-max-week": week})
        self.assertEqual(len(lookups), 1)

    def test_fragmented_stdin_checks_length_once_per_chunk(self):
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        payload = json.dumps(obj).encode()
        checks = []

        def counted_len(value):
            if isinstance(value, bytearray):
                checks.append(True)
            return len(value)

        class FragmentedInput:
            buffer = None

            def __init__(self):
                self.buffer = self
                self.chunks = iter(bytes([value]) for value in payload)

            def read(self, _limit):
                return next(self.chunks, b"")

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.len", counted_len, create=True),
            patch("desktop.sys.stdin", FragmentedInput()),
            patch("desktop.time.time", return_value=NOW),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 0)
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(json.loads(out.getvalue())["windows"], {"devin-max-week": week})
        self.assertEqual(len(checks), len(payload) + 1)

    def test_fragmented_stdin_computes_read_limit_once(self):
        additions = []

        class Limit(int):
            def __add__(self, other):
                additions.append(True)
                return super().__add__(other)

        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        payload = json.dumps(obj).encode()
        payload += b" " * (desktop.MAX_BYTES - len(payload))

        class FragmentedInput:
            buffer = None

            def __init__(self):
                self.buffer = self
                self.chunks = iter(bytes([value]) for value in payload)

            def read(self, _limit):
                return next(self.chunks, b"")

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.MAX_BYTES", Limit(desktop.MAX_BYTES)),
            patch("desktop.sys.stdin", FragmentedInput()),
            patch("desktop.time.time", return_value=NOW),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 0)
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(json.loads(out.getvalue())["windows"], {"devin-max-week": week})
        self.assertEqual(len(payload), desktop.MAX_BYTES)
        self.assertEqual(len(additions), 1)

    def test_stdin_that_cannot_be_json_is_refused_at_its_first_nonblank_byte(self):
        text = b"Error: not signed in\n" * 300
        self.assertGreater(len(text), desktop.MAX_BYTES)
        broken = "No reading. The input is not one UTF-8 JSON document. Compare it with --demo.\n"
        scalar = (
            "No reading. The input must be a JSON object. "
            "Send the included balance in the input format shown in --demo.\n"
        )
        cases = [(b"", text, broken), (b"\xef\xbb\xbf ", text, broken)]
        # These logs start like other JSON, which can never be an accepted object.
        cases.append((b"", b"2026-12-27 not signed in\n" * 300, scalar))
        cases.append((b"", b"[error] not signed in\n" * 300, broken))
        for leading, text, expected in cases:
            with self.subTest(leading=leading, start=text[:8]):
                reads = []

                class FragmentedInput:
                    buffer = None

                    def __init__(self, payload):
                        self.buffer = self
                        self.chunks = iter(bytes([value]) for value in payload)

                    def read(self, _limit, reads=reads):
                        reads.append(True)
                        return next(self.chunks, b"")

                out, err = io.StringIO(), io.StringIO()
                with (
                    patch("desktop.sys.stdin", FragmentedInput(leading + text)),
                    redirect_stdout(out),
                    redirect_stderr(err),
                ):
                    self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
                self.assertEqual(out.getvalue(), "")
                self.assertEqual(err.getvalue(), expected)
                self.assertEqual(len(reads), len(leading) + 1)

    def test_stdin_blank_that_json_does_not_allow_is_refused_at_once(self):
        for chunks in ((b"\f{", b"}"), (b"\v{", b"}"), (b"\f", b"{}"), (b"\v", b"{}")):
            with self.subTest(chunks=chunks):
                reads = []

                class FragmentedInput:
                    buffer = None

                    def __init__(self, chunks):
                        self.buffer = self
                        self.chunks = iter(chunks)

                    def read(self, _limit, reads=reads):
                        reads.append(True)
                        return next(self.chunks, b"")

                out, err = io.StringIO(), io.StringIO()
                with (
                    patch("desktop.sys.stdin", FragmentedInput(chunks)),
                    redirect_stdout(out),
                    redirect_stderr(err),
                ):
                    self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
                self.assertEqual(out.getvalue(), "")
                self.assertEqual(
                    err.getvalue(),
                    "No reading. The input is not one UTF-8 JSON document. Compare it with --demo.\n",
                )
                self.assertEqual(len(reads), 1)

    def test_fragmented_stdin_rejects_trailing_data(self):
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))

        class FragmentedInput:
            buffer = None

            def __init__(self):
                self.buffer = self
                self.chunks = iter((json.dumps(obj).encode(), b"{}", b""))

            def read(self, _limit):
                return next(self.chunks)

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.sys.stdin", FragmentedInput()),
            patch("desktop.time.time", return_value=NOW),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertIn("not one UTF-8 JSON document", err.getvalue())

    def test_nonblocking_stdin_does_not_accept_a_json_prefix(self):
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))

        class NonblockingInput:
            buffer = None

            def __init__(self):
                self.buffer = self
                self.chunks = iter((json.dumps(obj).encode(), None, b"{}", b""))

            def read(self, _limit):
                return next(self.chunks)

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.sys.stdin", NonblockingInput()),
            patch("desktop.time.time", return_value=NOW),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No reading. Standard input could not be read. "
            "Run again with it open and readable.\n",
        )

    def test_stdin_reader_failure_does_not_reach_error_output(self):
        class RejectingInput:
            buffer = None

            def __init__(self):
                self.buffer = self

            def read(self, _limit):
                raise desktop.Failure(PRIVATE)

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.sys.stdin", RejectingInput()),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No reading. Standard input could not be read. "
            "Run again with it open and readable.\n",
        )

    def test_stdin_reader_exit_does_not_terminate_caller(self):
        class ExitingInput:
            @property
            def buffer(self):
                return self

            def read(self, _limit):
                raise SystemExit(PRIVATE)

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.sys.stdin", ExitingInput()),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No reading. Standard input could not be read. "
            "Run again with it open and readable.\n",
        )

    def test_stdin_reader_start_failure_is_named(self):
        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.sys.stdin", io.TextIOWrapper(io.BytesIO(b"{}"))),
            patch("threading.Thread.start", side_effect=RuntimeError(PRIVATE)),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No reading. Standard input could not be read. "
            "Run again with it open and readable.\n",
        )

    def test_unreadable_stdin_is_named(self):
        class BrokenInput:
            def read(self, _limit=-1):
                raise OSError("io error")

        class StdinWithBrokenBuffer:
            buffer = BrokenInput()

        closed = io.TextIOWrapper(io.BytesIO(b""))
        closed.close()
        expected = (
            "No reading. Standard input could not be read. "
            "Run again with it open and readable.\n"
        )
        for stream in (closed, StdinWithBrokenBuffer(), None):
            out, err = io.StringIO(), io.StringIO()
            with (
                patch("desktop.sys.stdin", stream),
                redirect_stdout(out),
                redirect_stderr(err),
            ):
                self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
            self.assertEqual(out.getvalue(), "")
            self.assertEqual(err.getvalue(), expected)

    def test_open_stdin_pipe_times_out(self):
        import threading

        for name in ("posix", "nt"):
            gate = threading.Event()

            class OpenInput:
                buffer = None

                def __init__(self):
                    self.buffer = self

                def fileno(self):
                    return 1

                def read(self, _limit):
                    gate.wait()
                    return b""

            out, err = io.StringIO(), io.StringIO()
            try:
                with (
                    patch("desktop.sys.stdin", OpenInput()),
                    patch("threading.Thread.join"),
                    patch("desktop.os.name", name),
                    redirect_stdout(out),
                    redirect_stderr(err),
                ):
                    self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
            finally:
                gate.set()
            self.assertEqual(out.getvalue(), "")
            self.assertEqual(
                err.getvalue(),
                "No reading. Standard input did not finish within 15 seconds. "
                "Close it after the included balance shown in --demo.\n",
            )

    def test_stdin_startup_counts_toward_deadline(self):
        elapsed = [0]
        waits = []
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))

        def start(reader):
            elapsed[0] = 16
            reader.run()

        def join(reader, timeout):
            waits.append(timeout)

        with (
            patch("threading.Thread.start", start),
            patch("threading.Thread.join", join),
            patch("desktop.time.monotonic", side_effect=lambda: elapsed[0]),
        ):
            self.read(
                obj, "max",
                error=(
                    "No reading. Standard input did not finish within 15 seconds. "
                    "Close it after the included balance shown in --demo."
                ),
            )
        self.assertEqual(waits, [0])

    def test_completed_stdin_is_accepted_before_reader_thread_exits(self):
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        payload = json.dumps(obj).encode()
        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.sys.stdin", io.TextIOWrapper(io.BytesIO(payload))),
            patch("desktop.time.time", return_value=NOW),
            patch("threading.Thread.is_alive", return_value=True),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 0)
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(json.loads(out.getvalue())["windows"], {"devin-max-week": week})

    def test_interrupted_stdin_reader_does_not_keep_draining(self):
        import threading

        entered = threading.Event()
        release = threading.Event()
        calls = []
        threads = []

        class OpenInput:
            @property
            def buffer(self):
                return self

            def read(self, _limit):
                calls.append(True)
                entered.set()
                release.wait()
                return b" "

        def join(reader, _timeout):
            threads.append(reader)
            self.assertTrue(entered.wait(2))
            raise KeyboardInterrupt()

        try:
            with (
                patch("desktop.sys.stdin", OpenInput()),
                patch("threading.Thread.join", join),
                self.assertRaises(KeyboardInterrupt),
            ):
                desktop.main(["devin", "--plan", "max", "--stdin"])
        finally:
            release.set()
            for reader in threads:
                reader.join(2)
        self.assertEqual(calls, [True])
        self.assertTrue(threads)
        self.assertFalse(threads[0].is_alive())

    def test_timed_out_stdin_reader_does_not_keep_draining(self):
        import threading

        entered = threading.Event()
        release = threading.Event()
        finished = threading.Event()
        calls = []
        threads = []

        class OpenInput:
            @property
            def buffer(self):
                return self

            def read(self, _limit):
                calls.append(True)
                entered.set()
                release.wait()
                return b" "

        def join(reader, _timeout):
            threads.append(reader)
            self.assertTrue(entered.wait(2))

        out, err = io.StringIO(), io.StringIO()
        try:
            with (
                patch("desktop.sys.stdin", OpenInput()),
                patch("threading.Thread.join", join),
                redirect_stdout(out),
                redirect_stderr(err),
            ):
                self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        finally:
            release.set()
            for reader in threads:
                reader.join(2)
                if not reader.is_alive():
                    finished.set()
        self.assertTrue(finished.is_set())
        self.assertEqual(calls, [True])
        self.assertEqual(out.getvalue(), "")
        self.assertIn("did not finish within 15 seconds", err.getvalue())

    def test_stdin_completed_after_timeout_is_not_accepted(self):
        import threading

        entered = threading.Event()
        release = threading.Event()
        threads = []
        reader_threads = set()
        test_case = self
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        payload = json.dumps(obj).encode()
        real_join = threading.Thread.join
        real_monotonic = time.monotonic

        class OpenInput:
            buffer = None

            def __init__(self):
                self.buffer = self
                self.chunks = iter((payload, None))

            def read(self, _limit):
                reader_threads.add(threading.get_ident())
                chunk = next(self.chunks)
                if chunk is None:
                    entered.set()
                    release.wait()
                    return b""
                return chunk

        def join(reader, _timeout):
            threads.append(reader)
            test_case.assertTrue(entered.wait(2))

        patched_events = []

        class StoppedEvent(threading.Event):
            def __init__(self):
                super().__init__()
                patched_events.append(self)

            def set(self):
                if self is patched_events[0]:
                    release.set()
                    real_join(threads[0], 2)
                    test_case.assertFalse(threads[0].is_alive())
                super().set()

        def monotonic():
            offset = 16.0 if threading.get_ident() in reader_threads else 0.0
            return real_monotonic() + offset

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.sys.stdin", OpenInput()),
            patch("threading.Thread.join", join),
            patch("threading.Event", StoppedEvent),
            patch("desktop.time.time", return_value=NOW),
            patch("desktop.time.monotonic", monotonic),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No reading. Standard input did not finish within 15 seconds. "
            "Close it after the included balance shown in --demo.\n",
        )

    def test_stdin_chunk_completed_after_stop_is_not_accepted(self):
        import threading

        entered = threading.Event()
        release = threading.Event()
        entered_read = []
        threads = []
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        payload = json.dumps(obj).encode()

        class OpenInput:
            buffer = None

            def __init__(self):
                self.buffer = self
                self.chunks = iter((payload, b"{}"))

            def read(self, _limit):
                chunk = next(self.chunks)
                if chunk != payload:
                    entered.set()
                    release.wait()
                return chunk

        real_join = threading.Thread.join
        real_is_alive = threading.Thread.is_alive

        def join(reader, _timeout):
            threads.append(reader)
            entered_read.append(entered.wait(2))

        def is_alive(reader):
            if reader in threads:
                release.set()
                real_join(reader, 2)
            return real_is_alive(reader)

        out, err = io.StringIO(), io.StringIO()
        try:
            with (
                patch("desktop.sys.stdin", OpenInput()),
                patch("threading.Thread.join", join),
                patch("threading.Thread.is_alive", is_alive),
                patch("desktop.time.time", return_value=NOW),
                redirect_stdout(out),
                redirect_stderr(err),
            ):
                result = desktop.main(["devin", "--plan", "max", "--stdin"])
        finally:
            release.set()
            for reader in threads:
                real_join(reader, 2)
        self.assertEqual(entered_read, [True])
        self.assertEqual(result, 1)
        self.assertEqual(out.getvalue(), "")
        self.assertEqual(
            err.getvalue(),
            "No reading. Standard input did not finish within 15 seconds. "
            "Close it after the included balance shown in --demo.\n",
        )

    def test_open_stdin_pipe_exits_cleanly(self):
        script = (
            "import sys, threading; sys.path.insert(0, sys.argv[1]); import desktop; "
            "join = threading.Thread.join; "
            "threading.Thread.join = lambda self, timeout: join(self, 0.1); "
            "sys.exit(desktop.main(['devin', '--plan', 'max', '--stdin']))"
        )
        with subprocess.Popen(
            [sys.executable, "-I", "-B", "-c", script, str(desktop.HELPER.parent)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as child:
            try:
                child.wait(timeout=5)
            finally:
                if child.poll() is None:
                    child.kill()
                out, err = child.communicate()
        self.assertEqual(child.returncode, 1, err)
        self.assertEqual(out, b"")
        self.assertEqual(
            err,
            b"No reading. Standard input did not finish within 15 seconds. "
            b"Close it after the included balance shown in --demo.\n",
        )

    def test_high_fd_stdin_is_read(self):
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        payload = json.dumps(obj).encode()

        class HighFdInput:
            buffer = None

            def __init__(self):
                self.buffer = self
                self.chunks = iter((payload, b""))

            def fileno(self):
                return 2000

            def read(self, _limit):
                return next(self.chunks, b"")

        out, err = io.StringIO(), io.StringIO()
        with (
            patch("desktop.sys.stdin", HighFdInput()),
            patch("desktop.time.time", return_value=NOW),
            redirect_stdout(out),
            redirect_stderr(err),
        ):
            self.assertEqual(desktop.main(["devin", "--plan", "max", "--stdin"]), 0)
        self.assertEqual(err.getvalue(), "")
        self.assertEqual(json.loads(out.getvalue())["windows"], {"devin-max-week": week})

    def test_unique_stops_at_first_duplicate_key(self):
        seen = 0

        def pairs():
            nonlocal seen
            for item in [("a", 1), ("a", 2)] + [(f"k{i}", i) for i in range(100)]:
                seen += 1
                yield item

        with self.assertRaises(ValueError):
            desktop.unique(pairs())
        self.assertEqual(seen, 2)

    def test_unique_does_not_wrap_each_pair_in_an_enumeration_tuple(self):
        wrapped = []

        def counted(pairs):
            for item in enumerate(pairs):
                wrapped.append(item)
                yield item

        pairs = [(f"k{i}", i) for i in range(100)]
        with patch("desktop.enumerate", counted, create=True):
            result = desktop.unique(iter(pairs))
        self.assertEqual(result, dict(pairs))
        self.assertEqual(len(wrapped), 0)

    def test_unique_looks_up_setdefault_once_per_document(self):
        import dis

        lookups = []
        offsets = {
            instruction.offset
            for instruction in dis.get_instructions(desktop.unique)
            if instruction.opname in ("LOAD_ATTR", "LOAD_METHOD")
            and instruction.argval == "setdefault"
        }

        def trace(frame, event, arg):
            if frame.f_code is desktop.unique.__code__:
                frame.f_trace_opcodes = True
                if event == "opcode" and frame.f_lasti in offsets:
                    lookups.append(True)
                return trace
            return None

        pairs = [(f"k{i}", i) for i in range(100)]
        previous = sys.gettrace()
        try:
            sys.settrace(trace)
            result = desktop.unique(iter(pairs))
        finally:
            sys.settrace(previous)
        self.assertEqual(result, dict(pairs))
        self.assertEqual(len(lookups), 1)

    def test_unique_looks_up_len_once_per_object(self):
        import dis

        lookups = []
        offsets = {
            instruction.offset
            for instruction in dis.get_instructions(desktop.unique)
            if instruction.opname in ("LOAD_GLOBAL", "LOAD_NAME")
            and instruction.argval == "len"
        }

        def trace(frame, event, arg):
            if frame.f_code is desktop.unique.__code__:
                frame.f_trace_opcodes = True
                if event == "opcode" and frame.f_lasti in offsets:
                    lookups.append(True)
                return trace
            return None

        pairs = [(f"k{i}", i) for i in range(100)]
        previous = sys.gettrace()
        try:
            sys.settrace(trace)
            result = desktop.unique(iter(pairs))
        finally:
            sys.settrace(previous)
        self.assertEqual(result, dict(pairs))
        self.assertEqual(len(lookups), 1)

    def test_unique_reads_length_once_per_key(self):
        pairs = [(f"k{i}", i) for i in range(100)]
        with patch("desktop.len", wraps=len, create=True) as length:
            result = desktop.unique(iter(pairs))
        self.assertEqual(result, dict(pairs))
        self.assertEqual(length.call_count, 100)

    def test_unique_hashes_each_new_key_once(self):
        hashes = []

        class Key:
            def __hash__(self):
                hashes.append(True)
                return 1

        desktop.unique([(Key(), 1)])
        self.assertEqual(len(hashes), 1)

    def test_duplicate_input_key_is_named(self):
        message = (
            "No reading. The input contains a duplicate key. "
            "Remove it and send the included balance shown in --demo."
        )
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        repeated = json.dumps(obj).replace('"version":', '"version":1,"version":', 1)
        self.read(repeated.encode(), "max", error=message)

    def test_wrong_input_fields_are_named(self):
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        missing = {key: value for key, value in obj.items() if key != "observed_at"}
        for payload in ({}, missing, dict(obj, account=PRIVATE), dict(missing, observedAt=NOW)):
            self.read(
                payload, "max",
                error=(
                    "No reading. The input must have exactly version, plan, observed_at "
                    "and included. Use the input format shown in --demo."
                ),
            )

    def test_unsupported_input_version_is_named(self):
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        for version in (0, 2, True, "1", 1.0, None):
            with self.subTest(version=version):
                self.read(
                    dict(obj, version=version), "max",
                    error=(
                        "No reading. The input version must be integer 1. "
                        "Use the input format shown in --demo."
                    ),
                )
        self.read(obj, "max", valid=True)

    def test_plan_mismatch_in_stdin_is_named(self):
        for input_plan, cli_plan in (("pro", "max"), ("max", "pro")):
            example = desktop.demo(input_plan)["input"]
            included = {
                period: dict(remaining_bps=6300, reset_at=NOW + 3600)
                for period in desktop.PLANS[input_plan]
            }
            reading = dict(example, observed_at=NOW, included=included)
            self.read(
                reading,
                cli_plan,
                error=(
                    f"No reading. The input plan does not match --plan {cli_plan}. "
                    "Pass the matching --plan or send a balance for that plan."
                ),
            )

    def test_normalize_looks_up_plan_once_per_balance(self):
        lookups = []

        class Plans(dict):
            def __getitem__(self, key):
                lookups.append(key)
                return super().__getitem__(key)

        day = dict(remaining_bps=0, reset_at=NOW + 3600)
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="pro", observed_at=NOW, included=dict(daily=day, weekly=week))
        with patch("desktop.PLANS", Plans(desktop.PLANS)):
            for _ in range(10):
                result = desktop.normalize(obj, "pro", NOW)
                self.assertEqual(result["windows"], {"devin-pro-day": day, "devin-pro-week": week})
        self.assertEqual(lookups, ["pro"] * 10)

    def test_demo_reuses_normalized_example(self):
        calls = []
        real_normalize = desktop.normalize

        def note(*args, **kwargs):
            calls.append(args[1])
            return real_normalize(*args, **kwargs)

        with patch.dict(desktop.DEMOS, {}, clear=True), patch("desktop.normalize", side_effect=note):
            first = desktop.demo("pro")
            second = desktop.demo("pro")
            desktop.demo("max")
            desktop.demo("max")
        self.assertEqual(first, second)
        self.assertEqual(calls, ["pro", "max"])

    def test_demo_mutation_does_not_reach_later_output(self):
        with patch.dict(desktop.DEMOS, {}, clear=True), patch.dict(desktop.DEMO_JSON, {}, clear=True):
            first = desktop.demo("max")
            first["input"]["included"]["weekly"]["remaining_bps"] = 0
            second = desktop.demo("max")
            second["output"]["windows"]["devin-max-week"]["remaining_bps"] = 0
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin", "--plan", "max", "--demo"]), 0)
            self.assertEqual(err.getvalue(), "")
            result = json.loads(out.getvalue())
            self.assertEqual(result["input"]["included"]["weekly"]["remaining_bps"], 6300)
            self.assertEqual(result["output"]["windows"]["devin-max-week"]["remaining_bps"], 6300)

    def test_demo_cli_reuses_serialized_json(self):
        calls = []
        real_dumps = desktop.json.dumps

        def note(*args, **kwargs):
            calls.append(args[0])
            return real_dumps(*args, **kwargs)

        with (
            patch.dict(desktop.DEMOS, {}, clear=True),
            patch.dict(desktop.DEMO_JSON, {}, clear=True),
            patch("desktop.json.dumps", side_effect=note),
        ):
            outputs = []
            for _ in range(10):
                out, err = io.StringIO(), io.StringIO()
                with redirect_stdout(out), redirect_stderr(err):
                    self.assertEqual(desktop.main(["devin", "--plan", "pro", "--demo"]), 0)
                self.assertEqual(err.getvalue(), "")
                outputs.append(out.getvalue())
        self.assertEqual(len(set(outputs)), 1)
        self.assertEqual(json.loads(outputs[0]), desktop.demo("pro"))
        self.assertEqual(len(calls), 1)

    def test_same_second_unavailable_reports_reuse_serialized_json(self):
        calls = []
        real_dumps = desktop.json.dumps

        def note(*args, **kwargs):
            calls.append(args[0])
            return real_dumps(*args, **kwargs)

        same = []
        with (
            patch.object(desktop, "UNAVAILABLE_JSON", {}, create=True),
            patch("desktop.time.time", return_value=NOW) as clock,
            patch("desktop.json.dumps", side_effect=note),
        ):
            for _ in range(10):
                out, err = io.StringIO(), io.StringIO()
                with redirect_stdout(out), redirect_stderr(err):
                    self.assertEqual(desktop.main(["devin", "--plan", "max", "--unavailable"]), 0)
                self.assertEqual(err.getvalue(), "")
                same.append(out.getvalue())
            clock.return_value = NOW + 1
            out, err = io.StringIO(), io.StringIO()
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(desktop.main(["devin", "--plan", "max", "--unavailable"]), 0)
            self.assertEqual(err.getvalue(), "")
        self.assertEqual(len(set(same)), 1)
        self.assertEqual(
            json.loads(same[0]),
            {"version": 1, "observed_at": NOW, "windows": ["devin-max-week"]},
        )
        self.assertEqual(json.loads(out.getvalue())["observed_at"], NOW + 1)
        self.assertEqual(len(calls), 2)

    def test_closed_stdout_pipe_exits_with_named_failure(self):
        read_end, write_end = os.pipe()
        os.close(read_end)
        try:
            result = subprocess.run(
                [sys.executable, "-I", "-B", str(desktop.HELPER.with_suffix(".py"))]
                + ["devin", "--plan", "max", "--demo"],
                stdout=write_end,
                stderr=subprocess.PIPE,
                timeout=10,
            )
        finally:
            os.close(write_end)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertEqual(
            result.stderr,
            b"No output. The report could not be written to standard output. "
            b"Run again with it open and writable.\n",
        )

    def test_oversized_stdin_is_named(self):
        message = (
            f"No reading. The input is larger than {desktop.MAX_BYTES} bytes. "
            "Send only the included balance shown in --demo."
        )
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        body = json.dumps(obj).encode()
        self.read(b" " * (desktop.MAX_BYTES - len(body)) + body, "max", valid=True)
        self.read(b" " * (desktop.MAX_BYTES + 1 - len(body)) + body, "max", error=message)

    def test_demo_envelope_in_stdin_is_named(self):
        message = (
            "No reading. The input is a --demo example. "
            "Send a fresh included balance in the input format shown in --demo."
        )
        for plan in desktop.PLANS:
            self.read(desktop.demo(plan), plan, error=message)

    def test_display_report_in_stdin_is_named(self):
        self.read(
            desktop.report([WEEK], NOW),
            "max",
            error=(
                "No reading. The input is a devin-desktop display report "
                "with rounded reset times. Send exact Unix reset_at seconds "
                "in the input format shown in --demo."
            ),
        )

    def test_normalized_report_in_stdin_is_named(self):
        message = (
            "No reading. The input is already a normalized report. "
            "Send a fresh included balance in the input format shown in --demo."
        )
        for plan in desktop.PLANS:
            self.read(desktop.demo(plan)["output"], plan, error=message)

    def test_stale_reading_is_named(self):
        message = (
            "No reading. observed_at is not within the last 30 seconds. "
            "Read the balance again and send that time in Unix seconds."
        )
        for plan in desktop.PLANS:
            example = desktop.demo(plan)["input"]
            self.read(example, plan, error=message)
            for observed in (NOW - 31, NOW + 1, NOW * 1000):
                self.read(dict(example, observed_at=observed), plan, error=message)
            included = {
                period: dict(remaining_bps=0, reset_at=NOW + 3600)
                for period in desktop.PLANS[plan]
            }
            reading = dict(example, observed_at=NOW - 30, included=included)
            self.read(reading, plan, now=NOW + 0.9, error=message)
        general = "No reading. Check the plan and fresh included limits against --demo."
        pro = desktop.demo("pro")["input"]
        self.read(dict(pro, included=None), "pro", error=general)

    def test_noninteger_observed_at_is_named(self):
        message = (
            "No reading. observed_at must be integer Unix seconds. "
            "Use the input format shown in --demo."
        )
        week = dict(remaining_bps=6300, reset_at=NOW + 86400)
        obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
        for observed in (str(NOW), float(NOW), True, None):
            with self.subTest(observed=observed):
                self.read(dict(obj, observed_at=observed), "max", error=message)

    def test_included_periods_mismatching_plan_are_named(self):
        example = desktop.demo("pro")["input"]
        reading = dict(example, observed_at=NOW)
        message = (
            "No reading. The input included limits do not match --plan pro. "
            "Send exactly the included periods shown in --demo."
        )
        for included in (
            {"weekly": example["included"]["weekly"]},
            dict(example["included"], on_demand=example["included"]["weekly"]),
        ):
            self.read(dict(reading, included=included), "pro", error=message)

    def test_invalid_remaining_bps_is_named(self):
        good = dict(remaining_bps=6300, reset_at=NOW + 3600)
        for period in ("daily", "weekly"):
            for remaining in (-1, 10001, 6300.0, "6300", True, None):
                with self.subTest(period=period, remaining=remaining):
                    included = dict(daily=good, weekly=good)
                    included[period] = dict(good, remaining_bps=remaining)
                    self.read(
                        dict(version=1, plan="pro", observed_at=NOW, included=included),
                        error=(
                            f"No reading. The {period} remaining_bps must be an integer from 0 to 10000. "
                            "Send basis points, where 6300 means 63% remaining, as shown in --demo."
                        ),
                    )

    def test_noninteger_reset_is_named(self):
        for reset in (str(NOW + 3600), float(NOW + 3600), True, None):
            with self.subTest(reset=reset):
                week = dict(remaining_bps=6300, reset_at=reset)
                obj = dict(version=1, plan="max", observed_at=NOW, included=dict(weekly=week))
                self.read(
                    obj, "max",
                    error=(
                        "No reading. The weekly reset_at must be integer Unix seconds. "
                        "Send exact reset_at seconds in the input format shown in --demo."
                    ),
                )

    def test_reset_beyond_quota_period_is_named(self):
        message = (
            "No reading. The weekly reset_at is later than its quota period allows. "
            "Send exact Unix reset_at seconds in the input format shown in --demo."
        )
        day = dict(remaining_bps=0, reset_at=NOW + 3600)
        week = dict(remaining_bps=6300, reset_at=NOW + 169 * 3600 + 1)
        obj = dict(
            version=1, plan="pro", observed_at=NOW, included=dict(daily=day, weekly=week)
        )
        self.read(obj, "pro", error=message)

    def test_reset_before_reading_is_named(self):
        day = dict(remaining_bps=0, reset_at=NOW - 11)
        week = dict(remaining_bps=0, reset_at=NOW + 3600)
        obj = dict(
            version=1, plan="pro", observed_at=NOW - 10, included=dict(daily=day, weekly=week)
        )
        self.read(
            obj,
            "pro",
            error=(
                "No reading. The daily reset_at is earlier than observed_at. "
                "Read the balance again and send exact Unix reset_at seconds."
            ),
        )

    def test_reset_since_reading_is_named(self):
        message = "No reading. A limit reset after it was read. Read the balance again."

        def reading(reset):
            week = dict(remaining_bps=0, reset_at=reset)
            return dict(version=1, plan="max", observed_at=NOW - 10, included=dict(weekly=week))

        for reset in (NOW - 10, NOW - 5, NOW):
            self.read(reading(reset), "max", error=message)
        self.read(
            reading(NOW - 11),
            "max",
            error=(
                "No reading. The weekly reset_at is earlier than observed_at. "
                "Read the balance again and send exact Unix reset_at seconds."
            ),
        )
        day = dict(remaining_bps=0, reset_at=NOW)
        week = dict(remaining_bps=0, reset_at=NOW + 3600)
        pro = dict(
            version=1, plan="pro", observed_at=NOW - 10, included=dict(daily=day, weekly=week)
        )
        self.read(pro, "pro", error=message)
        for bad_week in (dict(week, extra=0), {"remaining_bps": 0}, None):
            with self.subTest(weekly=bad_week):
                self.read(
                    dict(pro, included=dict(daily=day, weekly=bad_week)),
                    "pro",
                    error=(
                        "No reading. The weekly limit must be an object with exactly "
                        "remaining_bps and reset_at. Use the input format shown in --demo."
                    ),
                )

    def test_offline_modes_never_load_panel_arithmetic(self):
        script = (
            "import sys; sys.path.insert(0, sys.argv[1]); import desktop; "
            "code = desktop.main(sys.argv[2:]); "
            "print(len({'fractions', 'decimal', 'subprocess', 'copy'} & set(sys.modules)), file=sys.stderr); "
            "sys.exit(code)"
        )
        now = int(time.time())
        week = dict(remaining_bps=6300, reset_at=now + 86400)
        obj = dict(version=1, plan="max", observed_at=now, included=dict(weekly=week))
        for mode in ("--stdin", "--unavailable", "--demo"):
            with self.subTest(mode=mode):
                result = subprocess.run(
                    [sys.executable, "-I", "-B", "-c", script, str(desktop.HELPER.parent)]
                    + ["devin", "--plan", "max", mode],
                    input=json.dumps(obj).encode(),
                    capture_output=True,
                    timeout=10,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stderr, b"0\n")

    def test_panel_report_loads_no_extra_modules(self):
        script = (
            "import sys; sys.path.insert(0, sys.argv[1]); import desktop; "
            "before = set(sys.modules); "
            "desktop.report([['Weekly quota', '12.345% used', 'Resets in 1 hour']], 1798700000); "
            "print(*sorted(set(sys.modules) - before), file=sys.stderr)"
        )
        result = subprocess.run(
            [sys.executable, "-I", "-B", "-c", script, str(desktop.HELPER.parent)],
            capture_output=True,
            timeout=10,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr.split(), [])

    def test_exact_window_shape_and_freshness(self):
        day = dict(remaining_bps=0, reset_at=NOW + 3600)
        week = dict(remaining_bps=10000, reset_at=NOW + 7 * 86400)
        obj = dict(version=1, plan="pro", observed_at=NOW, included=dict(daily=day, weekly=week))
        result = self.read(obj, valid=True)
        self.assertEqual(result["windows"], {"devin-pro-day": day, "devin-pro-week": week})
        self.read(obj, "max")
        self.read(dict(obj, plan="max"), "max")
        for included in (
            {"weekly": week},
            {"daily": day},
            {"on_demand": day, "weekly": week},
            dict(obj["included"], extra_usage=PRIVATE),
            [day, week],
            None,
        ):
            self.read(dict(obj, included=included))
        for bad in (
            [],
            dict(obj, version=True),
            dict(obj, version=2),
            dict(obj, account=PRIVATE),
            dict(obj, observed_at=NOW + 1),
            dict(obj, observed_at=NOW - 31),
            dict(obj, plan="max"),
            b"\xff",
            b"[]\n{}",
            b" " * 4096 + json.dumps(obj).encode(),
            json.dumps(obj).replace('"version":', '"version":1,"version":').encode(),
            json.dumps(obj).replace('"daily":', '"daily":{},"daily":').encode(),
        ):
            self.read(bad)
        self.assertEqual(
            self.read(dict(obj, observed_at=NOW - 30), valid=True)["observed_at"], NOW - 30
        )
        for patch_row in (
            dict(remaining_bps=-1),
            dict(remaining_bps=10001),
            dict(remaining_bps=True),
            dict(remaining_bps=0.5),
            dict(remaining_bps="0"),
            dict(remaining_bps=float("nan")),
            dict(reset_at=True),
            dict(reset_at=NOW),
            dict(reset_at=NOW * 1000),
            dict(reset_at=NOW + 25 * 3600 + 1),
            dict(reset_hint="Resets in 1 hour"),
            dict(on_demand=PRIVATE),
        ):
            self.read(dict(obj, included=dict(weekly=week, daily={**day, **patch_row})))
        self.read(
            dict(obj, included=dict(daily=day, weekly=dict(week, reset_at=NOW + 169 * 3600 + 1)))
        )

    @unittest.skipUnless(os.environ.get("SPOOL_BIN"), "set SPOOL_BIN for ledger integration")
    def test_isolated_kit_demo_import_and_withdrawal(self):
        spool = Path(os.environ["SPOOL_BIN"]).resolve(strict=True)
        for plan in ("pro", "max"):
            with self.subTest(plan=plan), tempfile.TemporaryDirectory() as tmp:
                kit = Path(tmp) / "kit"

                def call(*args, data=None, cwd=kit, valid=True):
                    result = subprocess.run(
                        args, cwd=cwd, input=data or b"", capture_output=True, timeout=10
                    )
                    self.assertEqual(result.returncode == 0, valid, result.stderr)
                    return result.stdout

                setup = json.loads(call(spool, "init", "kit", "--track", "devin-" + plan, cwd=tmp))
                argv = setup["steps"][1]["argv"]
                demo = call(*argv)
                self.assertTrue(json.loads(demo)["demo"])
                observe = [spool, "observe", "--pool-sha256", setup["pool_sha256"]]
                call(*observe, data=demo, valid=False)
                example = json.loads(demo)["input"]
                call(*argv[:-1], "--stdin", data=json.dumps(example).encode(), valid=False)
                self.assertFalse((kit / ".spool").exists())
                now = int(time.time())
                included = dict(weekly=dict(remaining_bps=6300, reset_at=now + 86400))
                expected = {"devin-" + plan + "-week": included["weekly"]}
                if plan == "pro":
                    included["daily"] = dict(remaining_bps=0, reset_at=now + 3600)
                    expected["devin-pro-day"] = included["daily"]
                payload = dict(version=1, plan=plan, observed_at=now, included=included)
                reading = call(*argv[:-1], "--stdin", data=json.dumps(payload).encode())
                receipt = json.loads(call(*observe, "--withdraw-on-conflict", data=reading))
                self.assertCountEqual(receipt["accepted"], expected)
                rows = json.loads(call(spool, "usage"))["windows"]
                for key, data in expected.items():
                    self.assertEqual(rows[key]["observed_remaining_bps"], data["remaining_bps"])
                    self.assertEqual(rows[key]["remaining"], data["remaining_bps"] // 100)
                    self.assertEqual(rows[key]["reset_at"], data["reset_at"])
                failure = call(*argv[:-1], "--unavailable")
                call(*observe, "--unavailable", data=failure)
                blocked = json.loads(call(spool, "usage"))["windows"]
                for key in expected:
                    self.assertEqual(blocked[key]["remaining"], 0)
                    self.assertEqual(blocked[key]["error"], "collector unavailable")


if __name__ == "__main__":
    unittest.main()
