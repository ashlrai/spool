"""Synthetic Swift selectors for the Grok Bot roster. No live app access."""

from pathlib import Path
import sys
import unittest

import together

SWIFT = Path(__file__).with_name("grokbot.swift")

FIXTURE = r"""
#if !SPOOL_SYNTHETIC_AX
#error("Unexpected access to native UI")
#endif

final class Node {
    var kind: String, semantic = "", selector = "", text = ""
    var items: [Node]
    var rect: CGRect
    var roleReads = 0
    var canRead = false, canDescribe = false, canList = true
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
var textRoleReads = 0
func role(_ n: Node) -> String {
    n.roleReads += 1
    if n.kind == "AXStaticText" { textRoleReads += 1 }
    return n.kind
}
var subroleReads = 0
func subrole(_ n: Node) -> String { subroleReads += 1; return n.semantic }
var frameReads = 0
func frame(_ n: Node) -> CGRect { frameReads += 1; return n.rect }
var childCopies = 0
var childCountReads = 0
func childCount(_ n: Node, max: Int) throws -> Int {
    precondition(n.semantic != "AXLandmarkMain" && n.kind != "AXTextArea")
    childCountReads += 1
    guard n.canList, (0...max).contains(n.items.count) else { throw Unavailable.budget }
    return n.items.count
}
func copyChildren(_ n: Node, count: Int, limit: Int, start: Int) throws -> [Node] {
    precondition(n.semantic != "AXLandmarkMain" && n.kind != "AXTextArea")
    let copied = start >= count ? 0 : min(count - start, limit)
    childCopies += copied
    return Array(n.items.dropFirst(start).prefix(copied))
}
func children(_ n: Node, limit: Int = 512, max: Int = 512, start: Int = 0) throws -> [Node] {
    let count = try childCount(n, max: max)
    return try copyChildren(n, count: count, limit: limit, start: start)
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
let window = Node("AXWindow", [Node("AXGroup", [Node("AXWebArea", [body])])], sub: "AXStandardWindow")
func read() -> Roster? {
    var reader = Reader()
    return try? reader.read([window])
}
var walker = Reader()
subroleReads = 0
precondition((try! walker.sidebars(window)).count == 1 && subroleReads == 6)
for kind in ["AXDialog", "AXSystemDialog", "AXFloatingWindow", "AXSheet", "AXLandmarkMain"] {
    let dialog = Node("AXWindow", [Node("AXWebArea", [Node("AXGroup", sub: "AXLandmarkComplementary")])], sub: kind)
    precondition((try! walker.sidebars(dialog)).isEmpty)
}
let firstWideSidebar = Node("AXGroup", sub: "AXLandmarkComplementary")
let secondWideSidebar = Node("AXGroup", sub: "AXLandmarkComplementary")
let wideFillers = (1...510).map { _ in Node("AXGroup") }
let wideWeb = Node("AXWebArea", [firstWideSidebar, secondWideSidebar] + wideFillers)
let wideWindow = Node("AXWindow", [wideWeb], sub: "AXStandardWindow")
childCopies = 0
precondition((try! walker.sidebars(wideWindow)).count == 2 && childCopies == 33)
precondition(wideFillers.allSatisfy { $0.roleReads == 0 })
let crowded = Node("AXButton", (1...32).map { _ in Node("AXStaticText") },
                   css: "sand-agent-item", h: 92)
for pinned in [false, true] {
    var result = Roster()
    textRoleReads = 0
    frameReads = 0
    childCopies = 0
    try! walker.row(crowded, pinned: pinned, result: &result)
    precondition(childCopies == 3)
    precondition(textRoleReads == (pinned ? 2 : 3) && frameReads == 1)
    precondition(result.incomplete && !result.clipped && result.counts.isEmpty)
}
let trioLabel = Node("AXStaticText", y: 9, h: 17, text: "Synthetic Trio")
trioLabel.canRead = true
let trioPreview = Node("AXStaticText", y: 29, h: 16, text: "PRIVATE_PREVIEW")
let trio = Node("AXButton", [trioLabel, trioPreview, Node("AXImage")], css: "sand-agent-item")
var trioResult = Roster()
childCountReads = 0
try! walker.row(trio, pinned: false, result: &trioResult)
precondition(childCountReads == 1 && trioResult.ids == [opaqueID("Synthetic Trio")!])
let dottedPin = Node("AXButton", css: "sand-agent-item", h: 92, text: "Synthetic · Five · active")
dottedPin.canDescribe = true
var dotted = Roster()
try! walker.row(dottedPin, pinned: true, result: &dotted)
precondition(dotted.ids == [opaqueID("Synthetic · Five")!])
let decoratedPin = Node("AXButton", [Node("AXImage")], css: "sand-agent-item", h: 92,
                        text: "Synthetic Six · active")
decoratedPin.canDescribe = true
var decorated = Roster()
try! walker.row(decoratedPin, pinned: true, result: &decorated)
precondition(decorated.ids == [opaqueID("Synthetic Six")!])
let edgeTile = Node("AXStaticText", y: 50, h: 12, text: "Edge Case")
edgeTile.canRead = true
edgeTile.rect.origin.x = 99
edgeTile.rect.size.width = 2
let edgePin = Node("AXButton", [Node("AXImage"), edgeTile], css: "sand-agent-item", h: 80)
edgePin.rect.size.width = 100
var edge = Roster()
try! walker.row(edgePin, pinned: true, result: &edge)
precondition(edge.clipped && !edge.incomplete && edge.ids.isEmpty)
frameReads = 0
let good = read()!
precondition(good.state == "ok" && good.ids.count == 4 && frameReads == 9)
precondition(good.ids == good.ids.sorted() && good.ids.allSatisfy { $0.hasPrefix("gb-") && $0.count == 35 })
list.items.insert(main, at: 0)
let mixed = read()!
precondition(mixed.incomplete && mixed.state == "partial" && mixed.ids == good.ids)
list.items.removeFirst()
let mainButton = Node("AXButton", [Node("AXTextArea")], sub: "AXLandmarkMain", css: "sand-agent-item", h: 92)
list.items.insert(mainButton, at: 0)
let mainInList = read()!
precondition(mainInList.incomplete && mainInList.state == "partial" && mainInList.ids == good.ids)
list.items.removeFirst()
list.items.reverse()
precondition(read() == good)
precondition(opaqueID("  SYNTHETIC ONE ") == opaqueID("Synthetic One"))
precondition(opaqueID("Café") == opaqueID("Cafe\u{301}"))
precondition(opaqueID("J\u{30C}") == opaqueID("\u{1F0}"))
precondition(opaqueID("https://example.invalid") == nil && opaqueID("a\nb") == nil)
precondition(opaqueID("a\u{2028}b") == nil && opaqueID("a\u{2029}b") == nil)
precondition(opaqueID("\u{1F469}\u{200D}\u{1F4BB}") != nil && opaqueID("a\u{200C}b") != nil)
precondition(opaqueID("\u{200C}") == nil && opaqueID("\u{200D}") == nil)
precondition(opaqueID("a\u{202E}b") == nil)
let data = String(decoding: try! JSONSerialization.data(withJSONObject: packet(good.state, good)), as: UTF8.self)
precondition(!data.contains("Synthetic") && !data.contains("PRIVATE") && data.contains("unknown"))
let upper = button("Upper Display")
for node in [upper] + upper.items { node.rect.origin.y -= 54 }
list.items.append(upper)
precondition(read()!.ids.count == 5)
upper.items[1].rect.origin.y = -5
let overflowingPreview = read()!
precondition(overflowingPreview.clipped && overflowingPreview.state == "partial" && overflowingPreview.ids == good.ids)
upper.items[1].rect = .zero
upper.items[0].canRead = false
let missingPreview = read()!
precondition(missingPreview.clipped && missingPreview.state == "partial" && missingPreview.ids == good.ids)
list.items.removeLast()
let tileSize = tile.rect.size
tile.canRead = false
for size in [CGSize(width: 1, height: tileSize.height), CGSize(width: tileSize.width, height: 1)] {
    tile.rect.size = size
    let clippedTile = read()!
    precondition(clippedTile.state == "partial" && clippedTile.ids.count == 3 && clippedTile.clipped)
}
tile.rect.size = tileSize
tile.rect.origin.y = 85
let overflowTile = read()!
precondition(overflowTile.state == "partial" && overflowTile.ids.count == 3 && overflowTile.clipped)
tile.rect.origin.y = 72
tile.rect.origin.x = 2
let sidewaysTile = read()!
precondition(sidewaysTile.state == "partial" && sidewaysTile.ids.count == 3 && sidewaysTile.clipped)
tile.rect.origin.x = 0
tile.canRead = true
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
pin.text = "Synthetic Four · active"
let ambiguous = read()!
precondition(ambiguous.ids.isEmpty && ambiguous.state == "partial")
pin.text = "Synthetic Three · active"
second.items[0].text = "Synthetic Two"
list.selector = "other"
let pinnedOnly = read()!
precondition(pinnedOnly.ids.count == 2)
list.selector = "sand-agents-list__list"
list.semantic = "AXLandmarkMain"
precondition(read() == pinnedOnly)
list.semantic = "AXContentList"
body.items.append(sidebar)
precondition(read() == nil)
body.items = [main]
precondition(read() == nil)
let trailing = Node("AXGroup", [Node("AXGroup")])
body.items = [sidebar, sidebar, trailing]
precondition(read() == nil && trailing.roleReads == 0)
body.items = [sidebar, main]
let extraWindow = Node("AXWindow", [Node("AXGroup")], sub: "AXStandardWindow")
var multiWindow = Reader()
precondition((try? multiWindow.read([window, window, extraWindow])) == nil && extraWindow.roleReads == 0)
region.items = [list, Node("AXGroup", sub: "AXLandmarkMain", css: "sand-pinned-grid__tiles")]
precondition(read()!.ids.count == 2)
for duplicate in [[list, list], [grid, grid]] {
    let trailingSection = Node("AXGroup", [Node("AXGroup")])
    region.items = duplicate + [trailingSection]
    precondition(read() == nil && trailingSection.roleReads == 0)
}
region.items = [list]
list.items = (1...257).map { button("Generated \($0)") }
let bounded = read()!
precondition(list.items.dropLast().allSatisfy { $0.roleReads == 1 })
precondition(list.items.last!.roleReads == 0)
precondition(bounded.ids.count == 256 && bounded.clipped && bounded.state == "partial")
let shortRows = (1...257).map { _ in Node("AXButton", css: "sand-agent-item") }
let longRows = (1...512).map { _ in Node("AXButton", css: "sand-agent-item") }
list.items = shortRows
childCopies = 0
precondition(read()!.clipped)
let shortCopies = childCopies
list.items = longRows
childCopies = 0
precondition(read()!.clipped && childCopies == shortCopies)
list.items = (1...513).map { button("Overflow \($0)") }
let overflow = read()!
precondition(overflow.ids.count == 256 && overflow.clipped && overflow.state == "partial")
let images = (1...32).map { _ in Node("AXImage") }
let busy = Node("AXButton", images, css: "sand-agent-item")
list.items = [busy]
precondition(read()!.incomplete)
list.items = Array(repeating: busy, count: 60)
precondition(read() == nil)
let flood = (1...512).map { _ in Node("AXImage") }
list.items = Array(repeating: Node("AXButton", flood, css: "sand-agent-item"), count: 4)
precondition(read()?.incomplete == true && flood.allSatisfy { $0.roleReads == 0 })
childCopies = 0
var floodReader = Reader()
var flooded = Roster()
try! floodReader.row(list.items[0], pinned: false, result: &flooded)
precondition(childCopies == 0 && flooded.incomplete && !flooded.clipped)
let multiWrapper = Node("AXGroup", [button("Wrap One"), button("Wrap Two")])
var wrapped = Roster()
try! floodReader.row(multiWrapper, pinned: false, result: &wrapped)
precondition(childCopies == 0 && wrapped.incomplete && !wrapped.clipped)
let closed = Node("AXButton", css: "sand-agent-item")
closed.canList = false
let brokenWrapper = Node("AXGroup", [button("Wrapped Synthetic")])
brokenWrapper.canList = false
let intact = button("Intact Synthetic")
list.items = [closed, brokenWrapper, intact]
let recovered = read()!
precondition(recovered.incomplete && recovered.state == "partial")
precondition(recovered.ids == [opaqueID("Intact Synthetic")!])
region.items = [grid, list]
list.items = [intact]
grid.canList = false
let degraded = read()!
precondition(degraded.incomplete && degraded.state == "partial")
precondition(degraded.ids == [opaqueID("Intact Synthetic")!])
grid.canList = true
let sealed = Node("AXGroup", [list])
sealed.canList = false
region.items = [sealed, grid]
let branched = read()!
precondition(branched.incomplete && branched.state == "partial" && branched.ids.count == 2)
precondition(branched.ids.contains(opaqueID("Synthetic Three")!))
precondition(branched.ids.contains(opaqueID("Synthetic Four")!))
print("ok")
"""


@unittest.skipUnless(sys.platform == "darwin", "macOS Swift fixture")
class RosterTests(unittest.TestCase):
    def test_exact_visible_sidebar_selectors_never_read_chat_preview_or_main_content(self):
        source = SWIFT.read_text() + "\n" + FIXTURE
        self.assertEqual(together.swift(self, "SPOOL_SYNTHETIC_AX", source), b"ok\n")


if __name__ == "__main__":
    unittest.main()
