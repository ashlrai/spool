// Read-only, English Grok Bot desktop roster. Never visit the conversation
// landmark. Only pseudonymous IDs and coverage can leave this process.
import CoreGraphics
import CryptoKit
import Foundation

enum Unavailable: Error { case layout, budget }

#if !SPOOL_SYNTHETIC_AX
import AppKit
import ApplicationServices

typealias Node = AXUIElement

func attr(_ node: Node, _ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(node, key as CFString, &value) == .success else { return nil }
    return value
}

func children(_ node: Node, limit: Int = 512, max: Int = 512) throws -> [Node] {
    var count: CFIndex = 0
    let status = AXUIElementGetAttributeValueCount(node, kAXChildrenAttribute as CFString, &count)
    if status == .noValue || status == .attributeUnsupported { return [] }
    guard status == .success, (0...max).contains(count) else { throw Unavailable.budget }
    let copied = min(count, limit)
    if copied == 0 { return [] }
    var values: CFArray?
    guard AXUIElementCopyAttributeValues(node, kAXChildrenAttribute as CFString, 0, copied,
                                       &values) == .success,
          let items = values as? [Node], items.count == copied else { throw Unavailable.layout }
    return items
}

func role(_ node: Node) -> String { attr(node, kAXRoleAttribute) as? String ?? "" }
func subrole(_ node: Node) -> String { attr(node, kAXSubroleAttribute) as? String ?? "" }
func marker(_ node: Node, _ name: String) -> Bool {
    (attr(node, "AXDOMClassList") as? [String])?.contains(name) == true
}
func caption(_ node: Node) -> String? { attr(node, kAXValueAttribute) as? String }
func pinnedLabel(_ node: Node) -> String? { attr(node, kAXDescriptionAttribute) as? String }

func frame(_ node: Node) -> CGRect {
    guard let value = attr(node, "AXFrame"), CFGetTypeID(value) == AXValueGetTypeID() else { return .zero }
    var rect: CGRect = .zero
    guard AXValueGetValue(value as! AXValue, .cgRect, &rect) else { return .zero }
    return rect
}
#endif

func opaqueID(_ name: String) -> String? {
    let text = name.trimmingCharacters(in: .whitespacesAndNewlines)
        .lowercased().precomposedStringWithCanonicalMapping
    guard (1...160).contains(text.utf8.count), !text.unicodeScalars.contains(where: { !$0.properties.isJoinControl && CharacterSet.controlCharacters.contains($0) }),
          !text.contains("://"), !text.contains("…"), !text.hasSuffix("...") else { return nil }
    let digest = SHA256.hash(data: Data(("spool.grokbot.agent.v1\0" + text).utf8))
    return "gb-" + digest.prefix(16).map { String(format: "%02x", $0) }.joined()
}

struct Roster: Equatable {
    var counts = [String: Int]()
    var clipped = false
    var incomplete = false

    var ids: [String] { counts.compactMap { $0.value == 1 ? $0.key : nil }.sorted() }
    var state: String {
        if clipped || incomplete || counts.count != ids.count { return "partial" }
        return ids.isEmpty ? "not_visible" : "ok"
    }

    mutating func record(_ label: String?) {
        guard let id = label.flatMap(opaqueID) else { incomplete = true; return }
        // A duplicate visible name is ambiguous even if it occurs in both
        // the pinned grid and the ordinary list. Never number by position.
        counts[id, default: 0] += 1
    }
}

func packet(_ state: String, _ roster: Roster = Roster()) -> [String: Any] {
    let members = roster.ids.map { ["id": $0, "kind": "agent"] }
    // Pinning, order, activity, primary status and sharing are NOT reporting
    // relationships. This layout has no explicit reporting or ownership edges.
    return ["version": 1, "observed_at": Int(Date().timeIntervalSince1970),
            "source": "accessibility", "state": state, "hierarchy": "unknown",
            "members": members, "links": [], "truncated": roster.clipped]
}

struct Reader {
    private var remaining = 1800
    private let end = ProcessInfo.processInfo.systemUptime + 6

    mutating func check() throws {
        remaining -= 1
        guard remaining >= 0, ProcessInfo.processInfo.systemUptime <= end else { throw Unavailable.budget }
    }

    // Stop at the first web landmark. In particular, never enumerate children
    // of AXLandmarkMain, AXDialog, any text field, or any other semantic area.
    mutating func sidebars(_ node: Node, depth: Int = 0, web: Bool = false) throws -> [Node] {
        var found = [Node]()
        try sidebars(node, depth: depth, web: web, found: &found)
        return found
    }

    private mutating func sidebars(_ node: Node, depth: Int = 0, web: Bool = false, found: inout [Node]) throws {
        try check()
        guard depth <= 14 else { throw Unavailable.layout }
        let name = role(node)
        guard ["AXWindow", "AXSplitGroup", "AXGroup", "AXScrollArea", "AXWebArea"].contains(name) else { return }
        let sub = subrole(node)
        if name == "AXGroup" && web && sub == "AXLandmarkComplementary" {
            found.append(node)
            return
        }
        guard sub.isEmpty || name == "AXWindow" && sub != "AXDialog" && sub != "AXSystemDialog" else { return }
        for child in try children(node) {
            try sidebars(child, depth: depth+1, web: web || name == "AXWebArea", found: &found)
            if found.count > 1 { return }
        }
    }

    mutating func sections(_ node: Node, depth: Int = 0) throws -> [(Node, Bool)] {
        var found = [(Node, Bool)]()
        try sections(node, depth: depth, found: &found)
        return found
    }

    private mutating func sections(_ node: Node, depth: Int = 0, found: inout [(Node, Bool)]) throws {
        try check()
        guard depth <= 10 else { throw Unavailable.layout }
        let name = role(node)
        if name == "AXList", marker(node, "sand-agents-list__list"),
           subrole(node) != "AXLandmarkMain" {
            guard !found.contains(where: { !$0.1 }) else { throw Unavailable.layout }
            found.append((node, false))
            return
        }
        guard ["AXGroup", "AXScrollArea", "AXSplitGroup"].contains(name),
              ["", "AXLandmarkComplementary", "AXLandmarkRegion", "AXApplicationGroup"].contains(subrole(node))
        else { return }
        if name == "AXGroup" && marker(node, "sand-pinned-grid__tiles") {
            guard !found.contains(where: { $0.1 }) else { throw Unavailable.layout }
            found.append((node, true))
            return
        }
        for child in try children(node) {
            try sections(child, depth: depth+1, found: &found)
        }
    }

    mutating func row(_ cell: Node, pinned: Bool, result: inout Roster) throws {
        try check()
        var item = cell
        var itemRole = role(item)
        if !pinned && itemRole == "AXGroup" {
            guard subrole(cell) != "AXLandmarkMain", let controls = try? children(cell, max: 1),
                  controls.count == 1 else { result.incomplete = true; return }
            item = controls[0]
            itemRole = role(item)
        }
        guard itemRole == "AXButton", marker(item, "sand-agent-item"),
              subrole(item) != "AXLandmarkMain" else {
            result.incomplete = true; return
        }
        let box = frame(item)
        // Chromium can report an offscreen item as visible with a 1×1 frame.
        guard box.width >= 40, box.height >= (pinned ? 70 : 42) else { result.clipped = true; return }
        // A row has only a few children. Do not spend the budget on a flood.
        guard let parts = try? children(item, max: 32) else { result.incomplete = true; return }
        let expected = pinned ? 1 : 2
        var labels = [Node]()
        // Each role read calls the app. One extra label rules out the row.
        for part in parts {
            try check()
            guard role(part) == "AXStaticText" else { continue }
            labels.append(part)
            if labels.count > expected { break }
        }
        // A pinned tile has no conversation preview. Some tiles expose
        // their name as the prefix of the accessible button label.
        if pinned, labels.isEmpty, let text = pinnedLabel(item), let end = text.range(of: " · ", options: .backwards) {
            let name = String(text[..<end.lowerBound])
            result.record(name.contains(", ") ? nil : name)
            return
        }
        guard labels.count == expected else { result.incomplete = true; return }
        let first = frame(labels[0])
        guard first.height >= 10, first.width > 1 else { result.clipped = true; return }
        guard first.minX >= box.minX, first.maxX <= box.maxX + 1 else { result.clipped = true; return }
        if pinned {
            guard first.minY >= box.midY else { result.incomplete = true; return }
            guard first.maxY <= box.maxY + 1 else { result.clipped = true; return }
        } else {
            // A normal row has a name header above a separate preview. Do not
            // fetch the button description or the lower text node's value.
            guard first.minY >= box.minY, first.maxY <= box.midY + 1 else {
                result.clipped = true; return
            }
            // A failed frame read returns .zero, below rows on an upper display.
            let preview = frame(labels[1])
            guard preview != .zero, preview.minY >= box.midY else {
                result.clipped = true; return
            }
        }
        result.record(caption(labels[0]))
    }

    mutating func read(_ windows: [Node]) throws -> Roster {
        var bars = [Node]()
        for window in windows {
            try sidebars(window, found: &bars)
            if bars.count > 1 { throw Unavailable.layout }
        }
        guard bars.count == 1 else { throw Unavailable.layout }
        let groups = try sections(bars[0])
        guard !groups.isEmpty else { throw Unavailable.layout }
        var result = Roster()
        var count = 0
        for (group, pinned) in groups {
            guard let cells = try? children(group, limit: 257 - count, max: Int.max) else {
                result.incomplete = true
                continue
            }
            for cell in cells {
                count += 1
                if count > 256 { result.clipped = true; return result }
                try row(cell, pinned: pinned, result: &result)
            }
        }
        return result
    }
}

#if !SPOOL_SYNTHETIC_AX
func roster() -> [String: Any] {
    guard CommandLine.arguments.count == 1 else { return packet("unsupported") }
    let running = NSRunningApplication.runningApplications(withBundleIdentifier: "com.anysphere.sand")
    guard let app = running.first else { return packet("not_running") }
    guard running.count == 1, app.bundleURL?.standardizedFileURL.path == "/Applications/Grok Bot.app" else {
        return packet("unsupported")
    }
    guard AXIsProcessTrusted() else { return packet("permission_unavailable") }
    guard !app.isHidden else { return packet("not_visible") }
    let root = AXUIElementCreateApplication(app.processIdentifier)
    AXUIElementSetMessagingTimeout(root, 0.25)
    func windows() throws -> [Node] {
        guard !app.isTerminated, !app.isHidden,
              let all = attr(root, kAXWindowsAttribute) as? [Node], all.count <= 12 else {
            throw Unavailable.layout
        }
        return all.filter { attr($0, kAXMinimizedAttribute) as? Bool == false }
    }
    do {
        var reader = Reader()
        let first = try reader.read(windows())
        guard first == (try reader.read(windows())) else { return packet("not_visible") }
        return packet(first.state, first)
    } catch Unavailable.layout {
        return packet("not_visible")
    } catch {
        return packet("failed")
    }
}

if let data = try? JSONSerialization.data(withJSONObject: roster(), options: .sortedKeys) {
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write(Data([10]))
}
#endif
