"""Synthetic quota panels only. The Swift fixture excludes native AX code."""

from contextlib import redirect_stderr, redirect_stdout
import io
import json
import subprocess
import sys
import unittest
from unittest.mock import patch

import desktop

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
        options = dict(cwd="/", env={"PATH": "/usr/bin:/bin"}, capture_output=True)
        tools = subprocess.run(
            ["/usr/bin/xcode-select", "--print-path"],
            stdin=subprocess.DEVNULL,
            timeout=2,
            **options,
        )
        if tools.returncode:
            self.skipTest("No selected Apple developer tools")
        result = subprocess.run(
            ["/usr/bin/swift", "-D", "SPOOL_SYNTHETIC_AX", "-"],
            input=(desktop.HELPER.read_text() + "\n" + FIXTURE).encode(),
            timeout=45,
            **options,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, b"ok\n")


class DesktopTests(unittest.TestCase):
    def setUp(self):
        self.mock("desktop.sys.platform", "darwin")
        self.mock("desktop.time.time", return_value=NOW)
        self.tools = self.mock("desktop.subprocess.run")
        self.launch = self.mock("desktop.subprocess.Popen")
        self.child = self.launch.return_value.__enter__.return_value
        self.child.wait.return_value = 0
        self.read = self.mock("desktop.os.read")

    def mock(self, key, *args, **kwargs):
        ctx = patch(key, *args, **kwargs)
        self.addCleanup(ctx.stop)
        return ctx.start()

    def display(self, rows, expected=None, argv=None):
        self.read.return_value = rows if isinstance(rows, bytes) else json.dumps(rows).encode()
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
            [["Daily quota", "100% used", "Resets in 10 minutes"]],
            {"daily": {"remaining_bps": 0, "reset_hint": "Resets in 10 minutes"}},
        )
        self.display(
            [["Weekly quota", "0% used", "Resets in 1 day"]],
            {"weekly": {"remaining_bps": 10000, "reset_hint": "Resets in 1 day"}},
        )
        self.assertEqual(self.tools.call_args.args[0], ["/usr/bin/xcode-select", "--print-path"])
        self.assertEqual(self.launch.call_args.args[0], ["/usr/bin/swift", str(desktop.HELPER)])
        for call in (self.tools.call_args, self.launch.call_args):
            self.assertEqual(call.kwargs["env"], {"PATH": "/usr/bin:/bin"})
            self.assertEqual(call.kwargs["stdin"], subprocess.DEVNULL)
            self.assertEqual(call.kwargs["stderr"], subprocess.DEVNULL)
            self.assertEqual(call.kwargs["cwd"], "/")
        self.child.wait.assert_called_with(timeout=15)

    def test_unsupported_inputs_never_launch(self):
        for args in ([], ["Devin"], ["devin", PRIVATE], ["claude"], ["--url", PRIVATE]):
            self.display([WEEK], argv=args)
        self.mock("desktop.sys.platform", "linux")
        self.display([WEEK])
        self.tools.assert_not_called()
        self.launch.assert_not_called()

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

    def test_no_tools_permission_or_stale_child_output(self):
        self.tools.side_effect = subprocess.CalledProcessError(1, PRIVATE)
        self.display([WEEK])
        self.launch.assert_not_called()
        self.tools.side_effect = None
        self.child.wait.return_value = 1
        self.display([WEEK])
        self.child.wait.side_effect = subprocess.TimeoutExpired(PRIVATE, 15)
        self.display([WEEK])
        self.child.kill.assert_called_once()
        self.read.assert_not_called()


if __name__ == "__main__":
    unittest.main()
