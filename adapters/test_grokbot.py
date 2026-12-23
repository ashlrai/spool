"""Roster packet checks and synthetic Swift selectors. No live app access."""

from copy import deepcopy
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import grokbot
import together

NOW = 1_799_999_000
PACKET = dict(grokbot.empty("partial"), observed_at=NOW, truncated=True,
              members=[{"id":"gb-"+str(n)*32, "kind":"agent"} for n in (1, 2)])

FIXTURE = r"""
#if !SPOOL_SYNTHETIC_AX
#error("Unexpected access to native UI")
#endif

final class Node {
    var kind: String, semantic = "", selector = "", text = ""
    var items: [Node]
    var rect: CGRect
    var canRead = false, canDescribe = false
    init(_ kind: String, _ items: [Node] = [], sub: String = "", css: String = "",
         y: Int = 0, h: Int = 54, text: String = "") {
        self.kind = kind
        self.items = items
        self.semantic = sub
        self.selector = css
        self.rect = CGRect(x: 0, y: y, width: 140, height: h)
        self.text = text
    }
}
func role(_ n: Node) -> String { n.kind }
func subrole(_ n: Node) -> String { n.semantic }
func frame(_ n: Node) -> CGRect { n.rect }
func children(_ n: Node) throws -> [Node] {
    precondition(n.semantic != "AXLandmarkMain" && n.kind != "AXTextArea")
    return n.items
}
func marker(_ n: Node, _ name: String) -> Bool { n.selector == name }
func caption(_ n: Node) -> String? { precondition(n.canRead); return n.text }
func pinnedLabel(_ n: Node) -> String? { precondition(n.canDescribe); return n.text }

func button(_ name: String) -> Node {
    let label = Node("AXStaticText", y: 9, h: 17, text: name)
    label.canRead = true
    let preview = Node("AXStaticText", y: 29, h: 16, text: "PRIVATE_PREVIEW")
    return Node("AXButton", [label, preview], css: "sand-agent-item")
}
let first = button("Synthetic One")
let second = button("Synthetic Two")
let pin = Node("AXButton", css: "sand-agent-item", h: 92, text: "Synthetic Three · active")
pin.canDescribe = true
let tile = Node("AXStaticText", y: 72, h: 15, text: "Synthetic Four")
tile.canRead = true
let grid = Node("AXGroup", [pin, Node("AXButton", [Node("AXImage"), tile],
                css: "sand-agent-item", h: 92)], sub: "AXApplicationGroup", css: "sand-pinned-grid__tiles")
let list = Node("AXList", [Node("AXGroup", [first]), Node("AXGroup", [second])],
                sub: "AXContentList", css: "sand-agents-list__list")
let region = Node("AXGroup", [grid, list], sub: "AXLandmarkRegion")
let sidebar = Node("AXGroup", [Node("AXButton"), region], sub: "AXLandmarkComplementary")
let main = Node("AXGroup", [Node("AXTextArea")], sub: "AXLandmarkMain")
let body = Node("AXGroup", [sidebar, main])
let window = Node("AXWindow", [Node("AXGroup", [Node("AXWebArea", [body])])])
func read() -> Roster? {
    var reader = Reader()
    return try? reader.read([window])
}
let good = read()!
precondition(good.state == "ok" && good.ids.count == 4)
precondition(good.ids == good.ids.sorted() && good.ids.allSatisfy { $0.hasPrefix("gb-") && $0.count == 35 })
list.items.reverse()
precondition(read() == good)
precondition(opaqueID("  SYNTHETIC ONE ") == opaqueID("Synthetic One"))
precondition(opaqueID("Café") == opaqueID("Cafe\u{301}"))
precondition(opaqueID("https://example.invalid") == nil && opaqueID("a\nb") == nil)
let data = String(decoding: try! JSONSerialization.data(withJSONObject: packet(good.state, good)), as: UTF8.self)
precondition(!data.contains("Synthetic") && !data.contains("PRIVATE") && data.contains("unknown"))
second.rect.size.height = 1
second.items[0].canRead = false
let clipped = read()!
precondition(clipped.state == "partial" && clipped.ids.count == 3 && clipped.clipped)
second.rect.size.height = 54
second.items[0].canRead = true
second.items.reverse()
precondition(read()!.ids.count == 3)
second.items.reverse()
second.items[0].text = "synthetic one"
precondition(read()!.ids.count == 2 && read()!.state == "partial")
second.items[0].text = "Synthetic Two"
list.selector = "other"
precondition(read()!.ids.count == 2)
list.selector = "sand-agents-list__list"
body.items.append(sidebar)
precondition(read() == nil)
body.items = [main]
precondition(read() == nil)
body.items = [sidebar, main]
region.items = [list]
list.items = (1...257).map { button("Generated \($0)") }
let bounded = read()!
precondition(bounded.ids.count == 256 && bounded.clipped && bounded.state == "partial")
print("ok")
"""


class RosterTests(unittest.TestCase):
    def test_versioned_packet_rejects_names_duplicates_unsorted_rows_and_inferred_links(self):
        def decode(data):
            return grokbot.validate(json.dumps(data).encode(), NOW)
        self.assertEqual(decode(PACKET), PACKET)
        for change in [
            {"version":True}, {"observed_at":NOW-31}, {"source":"official_export"},
            {"state":"not_visible"}, {"state":"ok"}, {"truncated":1}, {"extra":"PRIVATE"},
            {"hierarchy":"confirmed"}, {"links":[{"kind":"reports_to"}]},
            {"members":[]}, {"members":[{"id":"PRIVATE", "kind":"agent"}]},
            {"members":[{**PACKET["members"][0], "name":"PRIVATE"}]},
            {"members":list(reversed(PACKET["members"]))},
            {"members":PACKET["members"]*2},
            {"members":[{"kind":"agent","id":f"gb-{n:032x}"} for n in range(257)]},
        ]:
            with self.assertRaises(grokbot.Invalid):
                decode({**PACKET, **change})
        for raw in (b" "*(grokbot.MAX_PACKET+1), b'{"version":1,"version":1}', b"[]", b"NaN"):
            with self.assertRaises(grokbot.Invalid):
                grokbot.validate(raw, NOW)

    def test_validation_never_builds_a_spare_packet_or_reads_the_clock(self):
        raw = json.dumps(PACKET).encode()
        with patch.object(grokbot.time, "time", return_value=NOW) as clock:
            for _ in range(3):
                self.assertEqual(grokbot.validate(raw, NOW), PACKET)
        self.assertEqual(clock.call_count, 0)

    def test_unsupported_hosts_and_missing_tools_never_prompt_or_open_an_app(self):
        with patch.object(grokbot.sys, "platform", "linux"), patch.object(grokbot.subprocess, "run") as launch:
            self.assertEqual(grokbot.observe()["state"], "unsupported")
            launch.assert_not_called()
        with patch.object(grokbot.sys, "platform", "darwin"), patch.object(grokbot.subprocess, "run") as launch:
            launch.return_value.returncode = 1
            with patch.object(grokbot.sys, "stderr", new_callable=io.StringIO) as hint:
                self.assertEqual(grokbot.observe()["state"], "unsupported")
            self.assertIn("run xcode-select --install, then retry", hint.getvalue())
            self.assertEqual(launch.call_count, 1)
            self.assertEqual(launch.call_args.args[0], ["/usr/bin/xcode-select", "--print-path"])

    def test_missing_helper_is_a_failure_not_an_unsupported_host(self):
        missing = Path(grokbot.__file__).resolve().with_name("missing-grokbot.swift")
        with patch.object(grokbot.sys, "platform", "darwin"), patch.object(grokbot, "SWIFT", missing), \
                patch.object(grokbot.sys, "stderr", new_callable=io.StringIO) as hint, \
                patch.object(grokbot.subprocess, "run") as launch:
            self.assertEqual(grokbot.observe()["state"], "failed")
            self.assertIn("restore the file beside grokbot.py, then retry", hint.getvalue())
            launch.assert_not_called()

    def test_killed_tools_check_is_a_failure_not_an_unsupported_host(self):
        with patch.object(grokbot.sys, "platform", "darwin"), patch.object(grokbot.subprocess, "run") as launch:
            launch.return_value.returncode = -9
            self.assertEqual(grokbot.observe()["state"], "failed")
            self.assertEqual(launch.call_count, 1)
            self.assertEqual(launch.call_args.args[0], ["/usr/bin/xcode-select", "--print-path"])

    def test_deleted_selected_tools_give_a_hint_and_never_launch_swift(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(grokbot.sys, "platform", "darwin"), \
                patch.object(grokbot.subprocess, "run") as launch, \
                patch.object(grokbot.sys, "stderr", new_callable=io.StringIO) as hint:
            launch.return_value.returncode = 0
            launch.return_value.stdout = os.fsencode(Path(folder, "gone")) + b"\n"
            self.assertEqual(grokbot.observe()["state"], "unsupported")
            self.assertIn("run sudo xcode-select --reset, then retry", hint.getvalue())
            self.assertEqual(launch.call_count, 1)
            self.assertEqual(launch.call_args.args[0], ["/usr/bin/xcode-select", "--print-path"])

    @unittest.skipUnless(hasattr(os, "O_NOFOLLOW"), "Windows cannot refuse a link")
    def test_helper_swapped_for_a_link_during_the_tools_check_never_runs(self):
        with tempfile.TemporaryDirectory() as folder:
            helper, other = Path(folder, "grokbot.swift"), Path(folder, "other.swift")
            helper.write_text("helper")
            other.write_text("PRIVATE")

            def swap(*args, **kwargs):
                if not helper.is_symlink():
                    helper.unlink()
                    helper.symlink_to(other)
                return subprocess.CompletedProcess([], 0, json.dumps(PACKET).encode())
            with patch.object(grokbot.sys, "platform", "darwin"), patch.object(grokbot, "SWIFT", helper), \
                    patch.object(grokbot.os.path, "isdir", return_value=True), \
                    patch.object(grokbot.time, "time", return_value=NOW), \
                    patch.object(grokbot.subprocess, "run", side_effect=swap) as launch:
                self.assertEqual(grokbot.observe(), grokbot.empty("failed"))
                self.assertEqual(launch.call_count, 1)
                self.assertEqual(launch.call_args.args[0], ["/usr/bin/xcode-select", "--print-path"])

    def test_missing_accessibility_access_names_the_setting_to_change(self):
        with patch.object(grokbot.sys, "platform", "darwin"), patch.object(grokbot.time, "time", return_value=NOW), \
                patch.object(grokbot.os.path, "isdir", return_value=True), \
                patch.object(grokbot.sys, "stderr", new_callable=io.StringIO) as hint, \
                patch.object(grokbot.subprocess, "run") as launch:
            denied = grokbot.empty("permission_unavailable")
            launch.return_value.returncode = 0
            launch.return_value.stdout = json.dumps(denied).encode()
            self.assertEqual(grokbot.observe(), denied)
            self.assertIn("Privacy & Security > Accessibility, then retry", hint.getvalue())

    def test_process_errors_and_unexpected_fields_are_not_echoed(self):
        with patch.object(grokbot.sys, "platform", "darwin"), patch.object(grokbot.time, "time", return_value=NOW), \
                patch.object(grokbot.os.path, "isdir", return_value=True), \
                patch.object(grokbot.subprocess, "run") as launch:
            launch.return_value.returncode = 0
            launch.return_value.stdout = json.dumps(PACKET).encode()
            self.assertEqual(grokbot.observe(), PACKET)
            self.assertEqual(launch.call_args.args[0], ["/usr/bin/swift","-"])
            self.assertEqual(launch.call_args.kwargs["env"], {"PATH":"/usr/bin:/bin"})
            bad = deepcopy(PACKET)
            bad["members"][0]["extra"] = "PRIVATE"
            launch.return_value.stdout = json.dumps(bad).encode()
            self.assertEqual(grokbot.observe(), grokbot.empty("failed"))
            launch.side_effect = subprocess.TimeoutExpired("PRIVATE", 25)
            self.assertEqual(grokbot.observe(), grokbot.empty("failed"))

    @unittest.skipUnless(sys.platform == "darwin", "macOS Swift fixture")
    def test_exact_visible_sidebar_selectors_never_read_chat_preview_or_main_content(self):
        source = Path(grokbot.SWIFT).read_text() + "\n" + FIXTURE
        self.assertEqual(together.swift(self, "SPOOL_SYNTHETIC_AX", source), b"ok\n")
