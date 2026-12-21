// Private helper for desktop.py. No application names, selectors or actions
// come from arguments. Only the included-usage rows may cross stdout.
import Foundation

enum Failure: Error { case unavailable }

func require(_ condition: Bool) throws {
    if !condition { throw Failure.unavailable }
}

#if !SPOOL_SYNTHETIC_AX
import AppKit
import ApplicationServices

func attribute(_ item: AXUIElement, _ name: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(item, name as CFString, &value) == .success else {
        return nil
    }
    return value
}

func element(_ item: AXUIElement, _ name: String) -> AXUIElement? {
    guard let raw = attribute(item, name), CFGetTypeID(raw) == AXUIElementGetTypeID()
    else { return nil }
    return (raw as! AXUIElement)
}

func children(_ item: AXUIElement) throws -> [AXUIElement] {
    let items = attribute(item, kAXChildrenAttribute) as? [AXUIElement] ?? []
    try require(items.count <= 512)
    return items
}

func role(_ item: AXUIElement) -> String {
    attribute(item, kAXRoleAttribute) as? String ?? ""
}

func named(_ item: AXUIElement, _ label: String) -> Bool {
    attribute(item, kAXTitleAttribute) as? String == label ||
        attribute(item, kAXDescriptionAttribute) as? String == label ||
        (role(item) == "AXHeading" && attribute(item, kAXValueAttribute) as? String == label)
}

func selectedTab(_ item: AXUIElement) -> Bool {
    if let selected = attribute(item, kAXSelectedAttribute) as? Bool { return selected }
    return (attribute(item, kAXValueAttribute) as? NSNumber)?.intValue == 1
}

func staticText(_ item: AXUIElement) -> String? {
    attribute(item, kAXValueAttribute) as? String
}

func focusedWindow() throws -> AXUIElement {
    guard AXIsProcessTrusted(),
          let app = NSWorkspace.shared.frontmostApplication,
          app.bundleIdentifier == "com.exafunction.windsurf", app.isActive
    else { throw Failure.unavailable }
    let root = AXUIElementCreateApplication(app.processIdentifier)
    guard let window = element(root, kAXFocusedWindowAttribute),
          let title = attribute(window, kAXTitleAttribute) as? String,
          title.hasPrefix("Usage & limits "),
          attribute(window, kAXMinimizedAttribute) as? Bool != true
    else { throw Failure.unavailable }
    return window
}

// A node may still appear in the AX tree when scrolled offscreen or covered.
// Require a system-wide hit on its center or on a child of that node.
func visible(_ item: AXUIElement) -> Bool {
    guard let position = attribute(item, kAXPositionAttribute),
          let size = attribute(item, kAXSizeAttribute),
          CFGetTypeID(position) == AXValueGetTypeID(),
          CFGetTypeID(size) == AXValueGetTypeID()
    else { return false }
    var p = CGPoint.zero
    var s = CGSize.zero
    guard AXValueGetValue(position as! AXValue, .cgPoint, &p),
          AXValueGetValue(size as! AXValue, .cgSize, &s),
          s.width > 0, s.height > 0
    else { return false }
    var hit: AXUIElement?
    let status = AXUIElementCopyElementAtPosition(
        AXUIElementCreateSystemWide(), Float(p.x + s.width / 2), Float(p.y + s.height / 2), &hit)
    guard status == .success, let found = hit else { return false }
    if CFEqual(found, item) { return true }
    guard let parent = element(found, kAXParentAttribute) else { return false }
    return CFEqual(parent, item)
}
#endif

func overview(_ window: AXUIElement) throws -> AXUIElement {
    // Traverse containers by role only. Never descend into editors, text
    // fields, sidebars, trees, tables, links or arbitrary custom controls.
    let containers = ["AXWindow", "AXGroup", "AXSplitGroup", "AXScrollArea", "AXWebArea"]
    var pending = [(window, false)]
    var budget = 2400
    var panels: [AXUIElement] = []
    while let (parent, inWeb) = pending.popLast() {
        let items = try children(parent)
        budget -= items.count + 1
        try require(budget >= 0)
        var headings = 0
        var tabs: [AXUIElement] = []
        var groups: [AXUIElement] = []
        for item in items {
            let kind = role(item)
            if containers.contains(kind) {
                pending.append((item, inWeb || kind == "AXWebArea"))
            }
            guard inWeb else { continue }
            if kind == "AXHeading" && named(item, "Usage & limits") && visible(item) {
                headings += 1
            } else if kind == "AXTabGroup" {
                tabs.append(contentsOf: try children(item))
            } else if kind == "AXRadioButton" || kind == "AXTab" {
                tabs.append(item)
            } else if kind == "AXGroup" || kind == "AXTabPanel" {
                groups.append(item)
            }
        }
        guard headings > 0 else { continue }
        let selected = tabs.filter { tab in
            ["AXRadioButton", "AXTab"].contains(role(tab)) && named(tab, "Overview") &&
                selectedTab(tab) && visible(tab)
        }
        try require(headings == 1 && selected.count == 1)
        panels.append(contentsOf: groups.filter { named($0, "Overview") })
    }
    try require(panels.count == 1)
    return panels[0]
}

func rows(_ panel: AXUIElement) throws -> [[String]] {
    var inside = false
    var fields: [String] = []
    for item in try children(panel) where role(item) == "AXStaticText" {
        guard visible(item), let text = staticText(item) else {
            // Never skip a potentially hidden section boundary.
            throw Failure.unavailable
        }
        if text == "On-demand usage" {
            try require(inside && (fields.count == 3 || fields.count == 6))
            return stride(from: 0, to: fields.count, by: 3).map { Array(fields[$0..<($0+3)]) }
        } else if !inside {
            inside = text == "Your included usage"
        } else {
            try require(fields.count < 6 && text.utf8.count <= 48)
            switch fields.count % 3 {
            case 0: try require(text == "Daily quota" || text == "Weekly quota")
            case 1: try require(text.range(of: #"\A[0-9]{1,3}(\.[0-9]{1,6})?% used\z"#,
                                          options: .regularExpression) != nil)
            default: try require(text.range(of: #"\AResets in [0-9]{1,3} (days?|hours?|minutes?)\z"#,
                                            options: .regularExpression) != nil)
            }
            fields.append(text)
        }
    }
    throw Failure.unavailable
}

#if !SPOOL_SYNTHETIC_AX
do {
    let window = try focusedWindow()
    let panel = try overview(window)
    let values = try rows(panel)
    let fresh = try focusedWindow()
    try require(CFEqual(window, fresh))
    FileHandle.standardOutput.write(try JSONSerialization.data(withJSONObject: values))
} catch {
    exit(1)
}
#endif
