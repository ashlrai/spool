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

func childCount(_ node: Node, max: Int) throws -> Int {
    var count: CFIndex = 0
    let status = AXUIElementGetAttributeValueCount(node, kAXChildrenAttribute as CFString, &count)
    if status == .noValue || status == .attributeUnsupported { return 0 }
    guard status == .success, (0...max).contains(count) else { throw Unavailable.budget }
    return count
}

func copyChildren(_ node: Node, count: Int, limit: Int, start: Int) throws -> [Node] {
    let copied = start >= count ? 0 : min(count - start, limit)
    if copied == 0 { return [] }
    var values: CFArray?
    guard AXUIElementCopyAttributeValues(node, kAXChildrenAttribute as CFString, start, copied,
                                       &values) == .success,
          let items = values as? [Node], items.count == copied else { throw Unavailable.layout }
    return items
}

func children(_ node: Node, limit: Int = 512, max: Int = 512, start: Int = 0) throws -> [Node] {
    let count = try childCount(node, max: max)
    return try copyChildren(node, count: count, limit: limit, start: start)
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
    let rejected = CharacterSet.controlCharacters.union(CharacterSet.newlines)
    guard (1...160).contains(text.utf8.count), !text.unicodeScalars.contains(where: { !$0.properties.isJoinControl && rejected.contains($0) }),
          !text.unicodeScalars.allSatisfy({ $0.properties.isJoinControl }),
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
    mutating func sidebars(_ node: Node, depth: Int = 0, web: Bool = false, seen: Int = 0) throws -> [Node] {
        try check()
        guard depth <= 14 else { throw Unavailable.layout }
        let name = role(node)
        guard ["AXWindow", "AXSplitGroup", "AXGroup", "AXScrollArea", "AXWebArea"].contains(name) else { return [] }
        let sub = subrole(node)
        if name == "AXGroup" && web && sub == "AXLandmarkComplementary" { return [node] }
        guard sub.isEmpty || name == "AXWindow" && sub == "AXStandardWindow" else { return [] }
        var found = [Node]()
        let count = try childCount(node, max: 512)
        for start in stride(from: 0, to: count, by: 32) {
            for child in try copyChildren(node, count: count, limit: 32, start: start) {
                let more = try sidebars(child, depth: depth+1, web: web || name == "AXWebArea", seen: seen + found.count)
                found += more
                if seen + found.count > 1 { return found }
            }
        }
        return found
    }

    mutating func sections(_ node: Node, depth: Int = 0) throws -> ([(Node, Bool)], Bool) {
        var found = [(Node, Bool)]()
        var incomplete = false
        try sections(node, depth: depth, found: &found, incomplete: &incomplete)
        return (found, incomplete)
    }

    private mutating func sections(_ node: Node, depth: Int = 0, found: inout [(Node, Bool)], incomplete: inout Bool) throws {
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
        guard let items = try? children(node) else {
            incomplete = true
            return
        }
        for child in items {
            try sections(child, depth: depth+1, found: &found, incomplete: &incomplete)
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
        guard let total = try? childCount(item, max: 32) else { result.incomplete = true; return }
        guard var parts = try? copyChildren(item, count: total, limit: 3, start: 0) else {
            result.incomplete = true; return
        }
        let expected = pinned ? 1 : 2
        var labels = [Node]()
        // Each role read calls the app. One extra label rules out the row.
        for pass in 0...1 {
            for part in parts {
                try check()
                guard role(part) == "AXStaticText" else { continue }
                labels.append(part)
                if labels.count > expected { break }
            }
            guard pass == 0, parts.count == 3, labels.count <= expected else { break }
            guard let rest = try? copyChildren(item, count: total, limit: 29, start: 3) else {
                result.incomplete = true; return
            }
            parts = rest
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
        guard first.minX >= box.minX, first.maxX <= box.maxX else { result.clipped = true; return }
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
            guard preview != .zero, preview.minX >= box.minX, preview.maxX <= box.maxX,
                  preview.minY >= box.midY, preview.maxY <= box.maxY + 1 else {
                result.clipped = true; return
            }
        }
        result.record(caption(labels[0]))
    }

    mutating func read(_ windows: [Node]) throws -> Roster {
        var bars = [Node]()
        for window in windows {
            let more = try sidebars(window, seen: bars.count)
            bars += more
            if bars.count > 1 { throw Unavailable.layout }
        }
        guard bars.count == 1 else { throw Unavailable.layout }
        let (groups, incomplete) = try sections(bars[0])
        guard !groups.isEmpty else { throw Unavailable.layout }
        var result = Roster()
        result.incomplete = incomplete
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
