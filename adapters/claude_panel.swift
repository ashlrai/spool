// Read usage meters or organization grants in Chrome with macOS
// Accessibility. Do not change permissions, enumerate chats or read input
// fields. Only Claude has a separate, explicit redemption operation.
import AppKit
import ApplicationServices
import Carbon
import Foundation

enum PanelError: Error, Equatable {
    case unavailable, arguments, accessibility, automation, chromeNotRunning, chromeCopies, chromeActive, pageMissing, accountInput, accountMismatch, partialGrants, redeemCharge, tooManyWindows
    var stopsPolling: Bool {
        self == .chromeNotRunning || self == .chromeCopies || self == .tooManyWindows || self == .accessibility || self == .automation
    }
}
func check(_ value: Bool, _ error: PanelError = .unavailable) throws {
    if !value { throw error }
}
func attr(_ node: AXUIElement, _ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(node, key as CFString, &value) == .success else { return nil }
    return value
}
func text(_ value: String) -> String { value.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ") }
func text(_ node: AXUIElement, _ key: String) -> String { text(attr(node, key) as? String ?? "") }
// Roles and parent links already read for this snapshot. Keep one copy per reading.
var knownRoles = [AXUIElement: String]()
var knownSubroles = [AXUIElement: String]()
var knownParents = [AXUIElement: AXUIElement]()
func clearSnapshot() {
    knownRoles.removeAll()
    knownSubroles.removeAll()
    knownParents.removeAll()
}
func cached<Key: Hashable, Value>(_ key: Key, cache: inout [Key: Value],
                                  _ body: (Key) throws -> Value) rethrows -> Value {
    if let known = cache[key] { return known }
    let value = try body(key)
    cache[key] = value
    return value
}
func role(_ node: AXUIElement) -> String { cached(node, cache: &knownRoles) { text($0, "AXRole") } }
func subrole(_ node: AXUIElement) -> String { cached(node, cache: &knownSubroles) { text($0, "AXSubrole") } }
func address(_ node: AXUIElement) -> String? { (attr(node, "AXURL") as? URL)?.absoluteString }
func named(_ node: AXUIElement, _ label: String) -> Bool {
    text(node,"AXDescription") == label || text(node,"AXTitle") == label
}
func isBusy(_ node: AXUIElement) -> Bool { attr(node, kAXElementBusyAttribute) as? Bool == true }
func only<T>(_ items: [T]) throws -> T {
    guard items.count == 1, let first = items.first else { throw PanelError.unavailable }
    return first
}
func oneChrome<T>(_ apps: [T]) throws -> T {
    try check(!apps.isEmpty, .chromeNotRunning)
    try check(apps.count == 1, .chromeCopies)
    return apps[0]
}
var knownPatterns = [String:NSRegularExpression]()
func cachedRegex(_ pattern: String, cache: inout [String:NSRegularExpression],
                 compile: (String) throws -> NSRegularExpression = { try NSRegularExpression(pattern:$0) }) throws -> NSRegularExpression {
    try cached(pattern, cache: &cache) { try compile($0) }
}
func regexMatches(_ value: String, _ pattern: String, cache: inout [String:NSRegularExpression],
                  compile: (String) throws -> NSRegularExpression = { try NSRegularExpression(pattern:$0) }) -> Bool {
    guard let expression = try? cachedRegex(pattern,cache:&cache,compile:compile) else { return false }
    return expression.firstMatch(in:value,range:NSRange(value.startIndex...,in:value)) != nil
}
func matches(_ value: String, _ pattern: String) -> Bool { regexMatches(value,pattern,cache:&knownPatterns) }
func children(_ n: AXUIElement) throws -> [AXUIElement] {
    let nodes = try (attr(n, "AXChildren") as? [AXUIElement]).unwrap()
    try check(nodes.count <= 512)
    return nodes
}
// URLs in AppleScript come exclusively from this closed set. The Claude
// /new route permits reading an existing dialog, never a page reload.
enum UsageSite: String {
    case claude, grok, anthropic, openai
    var grants: Bool { self == .anthropic || self == .openai }
    var urls: [String] {
        switch self {
        case .claude: return ["https://claude.ai/settings/usage", "https://claude.ai/new#settings/usage"]
        case .grok: return ["https://grok.com/dashboard/usage"]
        case .anthropic: return ["https://platform.claude.com/spending/billing"]
        case .openai: return ["https://platform.openai.com/settings/organization/billing/credit-grants"]
        }
    }
}
func permitted(_ url: String, site: UsageSite = .claude) -> Bool {
    site.urls.contains(url) || (site == .claude && url == "https://claude.ai/new")
}
func permitted(_ n: AXUIElement, site: UsageSite = .claude) -> Bool {
    guard let url = address(n) else { return false }
    return permitted(url,site:site)
}
func windowList<Element>(_ windows: [Element]?) throws -> [Element] {
    let windows = try windows.unwrap()
    try check(windows.count <= 32, .tooManyWindows)
    return windows
}
func findAreas<Element>(_ windows: [Element], role: (Element) -> String,
                        permitted: (Element) -> Bool, children: (Element) throws -> [Element]) throws -> [Element] {
    // A role that failed to read in an earlier search must not hide the page now.
    clearSnapshot()
    var todo = windows, matches = [Element]()
    for visited in 0..<3000 {
        guard let n = todo.popLast() else { return matches }
        switch role(n) {
        case "AXWebArea":
            if permitted(n) { matches.append(n) }
        case "AXWindow", "AXGroup", "AXSplitGroup", "AXScrollArea", "AXTabGroup":
            let items = try children(n)
            try check(visited + 1 + todo.count + items.count <= 3000)
            todo.append(contentsOf: items)
        default: break
        }
    }
    try check(todo.isEmpty)
    return matches
}
func areas(_ site: UsageSite = .claude) throws -> [AXUIElement] {
    try check(AXIsProcessTrusted(), .accessibility)
    let apps = NSRunningApplication.runningApplications(withBundleIdentifier:"com.google.Chrome")
    let app = try oneChrome(apps)
    let root = AXUIElementCreateApplication(app.processIdentifier)
    AXUIElementSetMessagingTimeout(root, 0.45)
    let windows = try windowList(attr(root, "AXWindows") as? [AXUIElement])
    return try findAreas(windows,role:role,permitted:{ permitted($0,site:site) },children:children)
}
func descendants(_ root: AXUIElement, findDialogs: Bool = false, singleDialog: Bool = false, entering onlyDialog: AXUIElement? = nil) throws -> [AXUIElement] {
    var todo = try children(root)
    for item in todo {knownParents[item]=root}
    var out = [AXUIElement]()
    for visited in 0..<1800 {
        guard let n = todo.popLast() else { return out }
        let r = role(n)
        let kind = r == "AXGroup" ? subrole(n) : r
        let frame = r == "AXWebArea"
        if ["AXLandmarkForm","AXLandmarkNavigation","AXTextField","AXTextArea"].contains(kind) || (frame && !UsageSite.claude.urls.contains(address(n) ?? "")) {
            continue
        }
        let dialog = ["AXApplicationDialog","AXApplicationAlertDialog","AXDialog","AXSheet"].contains(kind)
        // A confirmation can be inside the dialog that it covers.
        if dialog && !findDialogs {throw PanelError.unavailable}
        if dialog == findDialogs {
            if singleDialog {
                try check(out.isEmpty)
                try check(!ancestors(of: n, in: root).dropLast().contains(where: isBusy))
            }
            out.append(n)
        }
        let enterDialog = dialog && (onlyDialog.map { CFEqual($0,n) } ?? true)
        if ((["AXGroup","AXScrollArea","AXTabGroup","AXSplitGroup","AXLandmarkRegion"].contains(r) && !dialog) || (r == "AXList" && !findDialogs)) || frame || enterDialog {
            let items=try children(n)
            try check(visited + 1 + todo.count + items.count <= 1800)
            for item in items {knownParents[item]=n}
            todo.append(contentsOf:items)
        }
    }
    try check(todo.isEmpty)
    return out
}
func usage(at url: String? = nil, replacing prior: AXUIElement? = nil) throws -> (area:AXUIElement, panel:AXUIElement, nodes:[AXUIElement]) {
    // A previous reading must not answer this one.
    clearSnapshot()
    let pages = try areas()
    if let prior, pages.count == 1, CFEqual(pages[0], prior) { throw PanelError.unavailable }
    let candidates = pages.filter { url == nil || address($0) == url }
    // A refresh must be unambiguous even when another dialog (for example a
    // confirmation) covers Usage. Do not dismiss it or reload underneath it.
    if url != nil { try check(candidates.count == 1) }
    if let prior, candidates.count == 1, CFEqual(candidates[0], prior) { throw PanelError.unavailable }
    let single = candidates.count == 1
    if single { try check(!isBusy(candidates[0])) }
    var dialogs = [(AXUIElement, AXUIElement)]()
    for area in candidates {
        let found = try descendants(area,findDialogs:true,singleDialog:single)
        if url != nil { try check(found.count == 1) }
        dialogs.append(contentsOf: found.map { (area,$0) })
    }
    // Drop roles and subroles from the dialog search. The next walk is the snapshot
    // reused for the heading, meters and offers. Keep the parent links that reach the dialog.
    knownRoles.removeAll()
    knownSubroles.removeAll()
    var matches = [(AXUIElement, AXUIElement, [AXUIElement])]()
    for (area,dialog) in dialogs {
        let nodes = try descendants(dialog)
        if nodes.contains(where: { role($0) == "AXHeading" && (named($0,"Usage") || text($0,"AXValue") == "Usage") }) {
            matches.append((area,dialog,nodes))
        }
    }
    let match = try only(matches)
    try check(dialogs.filter { CFEqual($0.0, match.0) }.count == 1)
    if let url { try check(address(match.0) == url) }
    if let prior { try check(!CFEqual(match.0, prior)) }
    return match
}

func parent(_ n: AXUIElement) throws -> AXUIElement {
    if let known=knownParents[n] { return known }
    guard let value=attr(n,"AXParent"), CFGetTypeID(value)==AXUIElementGetTypeID() else { throw PanelError.unavailable }
    return value as! AXUIElement
}
func ancestors(of panel: AXUIElement, in area: AXUIElement) throws -> [AXUIElement] {
    var around = [panel]
    while let p = around.last, !CFEqual(p, area) {
        try check(around.count <= 40)
        around.append(try parent(p))
    }
    return around
}

func inside(_ root: AXUIElement, _ grouped: [AXUIElement:[AXUIElement]], skipping: AXUIElement? = nil) throws -> [AXUIElement] {
    var todo=grouped[root] ?? [], out=[AXUIElement]()
    if let skipping { todo.removeAll { CFEqual($0,skipping) } }
    for _ in 0..<1800 {
        guard let n=todo.popLast() else {return out}
        out.append(n)
        todo.append(contentsOf:grouped[n] ?? [])
    }
    try check(todo.isEmpty)
    return out
}

func resetLabels(_ labels: [String], matching: (String, String) -> Bool = matches) -> [String] {
    var cache = [String:Bool]()
    return labels.filter {
        cached($0, cache: &cache) { value in
            value.hasPrefix("Resets ") && matching(value,#"^Resets (?:at|Mon(?:day)?|Tue(?:sday)?|Wed(?:nesday)?|Thu(?:rsday)?|Fri(?:day)?|Sat(?:urday)?|Sun(?:day)?) (?:0?[1-9]|1[0-2]):[0-5][0-9] [AP]M$"#)
        }
    }
}

func meter(_ bar: AXUIElement, _ panel: AXUIElement, _ grouped: [AXUIElement:[AXUIElement]]) throws -> [String]? {
    let keys = ["This week","Claude Duet credit","24-hour limit","Fable","Claude Fable"]
    let description=text(bar,"AXDescription")
    let title=text(bar,"AXTitle")
    guard let label = keys.first(where:{ description == $0 || title == $0 }) else {return nil}
    try check([description,title].filter{!$0.isEmpty}.allSatisfy{$0==label})
    let value = text(bar,"AXValueDescription")
    let readable = value.count <= 80 && matches(value,#"^([0-9]+(?:\.[0-9]+)?%|\$[0-9.,]+ / \$[0-9.,]+ USD) used$"#)
    // Only Duet can keep its reset without a readable value.
    try check(readable || label == "Claude Duet credit")
    var reset = "", p = bar
    for _ in 0..<6 where reset.isEmpty {
        let seen = p
        p = try knownParents[p].unwrap()
        if CFEqual(p,panel) {break}
        let scope=try inside(p,grouped,skipping:seen)
        // Past its own card, a reset can belong to another meter.
        if scope.contains(where:{role($0)=="AXLevelIndicator"}) {break}
        let resets=resetLabels(scope.filter{role($0)=="AXStaticText"}.map{text($0,"AXValue")})
        if !resets.isEmpty {reset=try only(resets)}
    }
    try check(!reset.isEmpty || label == "24-hour limit" || label == "Claude Duet credit")
    return [label,readable ? value : "",reset]
}
struct View {
    let area: AXUIElement
    let panel: AXUIElement
    let rows: [[String]]
    var buttons = [AXUIElement]()
    var offer: AXUIElement?
    var expiration = ""
    var boost = ""
    var deadline = ""
    init(at url: String? = nil, replacing prior: AXUIElement? = nil) throws {
        let (area,panel,nodes) = try usage(at:url,replacing:prior)
        self.area=area
        self.panel=panel
        // A page that says it is loading can show 0% before the real number.
        let around = try ancestors(of: panel, in: area)
        try check(!(around+nodes).contains(where: isBusy))
        let grouped=try Dictionary(grouping:nodes){try knownParents[$0].unwrap()}
        let bars=nodes.filter{role($0)=="AXLevelIndicator" && text($0,"AXSubrole")=="AXMeter"}
        let sections=nodes.filter{role($0)=="AXGroup" && subrole($0)=="AXApplicationGroup"}
        try check(bars.count <= 32)
        var labels = Set<String>()
        rows=try bars.compactMap { bar in
            guard let row = try meter(bar,panel,grouped) else { return nil }
            try check(labels.insert(row[0]).inserted)
            return row
        }
        try check(labels.contains("This week"))
        var groups=[AXUIElement](), promo=[AXUIElement]()
        for section in sections {
            let description=text(section,"AXDescription"), title=text(section,"AXTitle")
            let names=[description,title].filter{!$0.isEmpty}
            if names.contains("Weekly reset") {
                try check(names.allSatisfy{$0=="Weekly reset"})
                groups.append(section)
            }
            if names.contains("2x usage and a free reset") {
                try check(names.allSatisfy{$0=="2x usage and a free reset"})
                promo.append(section)
            }
        }
        if !groups.isEmpty {
            let weeklyReset=try only(groups)
            offer=weeklyReset
            let items=try inside(weeklyReset,grouped)
            let labels=items.filter{role($0)=="AXStaticText"}.map{text($0,"AXValue")}
            let expires=labels.filter{
                matches($0,#"^Expires [A-Za-z]{3} [0-9]{1,2}, [0-9]{1,2}:[0-9]{2} [AP]M [A-Z]{2,6}(?:[+-][0-9:]{1,5})?$"#)
            }
            if expires.count==1 {
                buttons=items.filter{role($0)=="AXButton" && named($0,"Reset for free Weekly reset") && attr($0,"AXEnabled") as? Bool==true}
                if buttons.count==1 && labels.contains("Weekly reset") {
                    expiration=String(expires[0].dropFirst(8))
                }
            }
        }
        if !promo.isEmpty {
            let texts=try inside(try only(promo),grouped).filter{role($0)=="AXStaticText"}.map{text($0,"AXValue")}
            let promoPattern = #"^As a holiday gift, you get up to 2x usage until ([A-Z][a-z]{2} [0-9]{1,2}, [0-9]{1,2}(?::[0-9]{2})? [AP]M PT), plus a limit reset to use by ([A-Z][a-z]{2} [0-9]{1,2}, [0-9]{1,2}:[0-9]{2} [AP]M [A-Z]{2,6}(?:[+-][0-9:]{1,5})?)\.\z"#
            let re = try cachedRegex(promoPattern,cache:&knownPatterns)
            for t in texts {
                if let m=re.firstMatch(in:t,range:NSRange(t.startIndex...,in:t)), let a=Range(m.range(at:1),in:t),let b=Range(m.range(at:2),in:t) {
                    try check(boost.isEmpty)
                    boost=String(t[a])
                    deadline=String(t[b])
                }
            }
        }
        let current = address(area)
        try check(current.map { permitted($0) } == true)
        if let url { try check(current == url) }
    }
    func payload() -> [String:Any] {
        ["rows":rows,"weekly_reset":expiration,"boost_until":boost,"claim_by":deadline,"timezone":TimeZone.current.identifier]
    }
}

// The expected account is a local comparison only. Accept one string field,
// rejecting duplicate JSON keys before Foundation can collapse them.
func panelAccount(_ data: Data) throws -> String {
    guard data.count <= 2048, let raw = String(data:data,encoding:.utf8),
          matches(raw,#"\A\s*\{\s*"account"\s*:\s*"(?:[^"\\]|\\.)*"\s*\}\s*\z"#),
          let object = try? JSONDecoder().decode([String:String].self, from:data),
          let label = object["account"],
          (1...128).contains(label.utf8.count),
          label.rangeOfCharacter(from:.controlCharacters) == nil, text(label) == label
    else { throw PanelError.accountInput }
    return label
}

func readPanelAccount() throws -> String {
    var data = Data()
    while data.count <= 2048 {
        let bytes = FileHandle.standardInput.readData(ofLength:2049 - data.count)
        if bytes.isEmpty { break }
        data.append(bytes)
    }
    return try panelAccount(data)
}

private enum GrokScope { case document, page, navigation, weekly }

// Only read button names in navigation, then meter values and reset text
// inside the named weekly region. Do not inspect inputs or API credit tables.
func grokRows<Element>(
    _ area: Element, account: String,
    field: (Element, String) -> String?, descend: (Element) throws -> [Element]
) throws -> (panel: Element, rows: [[String]]) {
    let label = "Weekly included usage"
    var accounts = 0, panels = [Element](), bars = [(Element,String)](), resets = [String]()
    var pending = [(area, GrokScope.document)]
    var budget = 1800
    while let (node, scope) = pending.popLast() {
        budget -= 1
        try check(budget >= 0)
        let role = try field(node,"AXRole").unwrap()
        // The only web area we traverse is the selected top-level document.
        try check((role == "AXWebArea") == (scope == .document))
        let kind = role == "AXGroup" ? field(node,"AXSubrole") ?? role : role
        var next = scope
        switch kind {
        case "AXApplicationDialog", "AXApplicationAlertDialog", "AXDialog", "AXSheet":
            throw PanelError.unavailable
        case "AXLandmarkNavigation":
            try check(scope == .page)
            next = .navigation
        case "AXLandmarkRegion":
            try check(scope != .weekly)
            let names = ["AXDescription","AXTitle"].compactMap { field(node,$0) }.filter { !$0.isEmpty }
            if names.contains(where: { $0.utf8.elementsEqual(label.utf8) }) {
                try check(scope == .page && names.allSatisfy { $0.utf8.elementsEqual(label.utf8) })
                panels.append(node)
                next = .weekly
            } else if !names.isEmpty {
                continue
            }
        case "AXButton", "AXPopUpButton":
            if scope == .navigation {
                try check(field(node,kAXElementBusyAttribute) == nil)
                let names = ["AXDescription","AXTitle"].compactMap { field(node,$0) }.filter { !$0.isEmpty }
                if names.contains(where: { $0.utf8.elementsEqual(account.utf8) }) {
                    try check(names.allSatisfy { $0.utf8.elementsEqual(account.utf8) })
                    accounts += 1
                }
            }
            continue
        case "AXLevelIndicator", "AXProgressIndicator":
            if scope == .weekly || role == "AXProgressIndicator" {
                try check(field(node,kAXElementBusyAttribute) == nil)
            }
            if scope == .weekly {
                bars.append((node,role))
            }
            continue
        case "AXStaticText":
            if scope == .weekly {
                try check(field(node,kAXElementBusyAttribute) == nil)
                if let line = field(node,"AXValue"), line.hasPrefix("Resets") {
                    resets.append(line)
                }
            }
            continue
        case "AXWebArea":
            next = .page
        case "AXLandmarkForm", "AXTextField", "AXTextArea", "AXTable":
            try check(scope != .weekly)
            continue
        default:
            guard ["AXGroup","AXScrollArea","AXList","AXSplitGroup"].contains(role)
                || ["AXLandmarkMain","AXLandmarkBanner"].contains(kind) else { continue }
        }
        try check(field(node,kAXElementBusyAttribute) == nil)
        let items = try descend(node)
        try check(items.count <= 512 && items.count + pending.count <= budget)
        pending.append(contentsOf:items.map { ($0,next) })
    }
    try check(accounts == 1, .accountMismatch)
    let (bar,barRole) = try only(bars), panel = try only(panels), reset = try only(resets)
    // Chrome reports a zero numeric range on a text-valued meter. Require
    // both strings to match. Never derive capacity from min/max alone.
    try check(barRole == "AXLevelIndicator" && field(bar,"AXSubrole") == "AXMeter")
    let names = ["AXDescription","AXTitle"].compactMap { field(bar,$0) }.filter { !$0.isEmpty }
    guard names.contains(where: { $0.utf8.elementsEqual(label.utf8) }), let used = field(bar,"AXValue"),
          used == field(bar,"AXValueDescription"),
          matches(used,#"\A(?:0|[1-9][0-9]?|100)% used\z"#),
          matches(reset,#"\AResets (?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) (?:0?[1-9]|[12][0-9]|3[01]), [0-9]{4} \(UTC\)\z"#)
    else { throw PanelError.unavailable }
    try check(names.allSatisfy { $0.utf8.elementsEqual(label.utf8) })
    // dashboard.normalize validates the UTC calendar date and seven-day horizon.
    return (panel,[["weekly",used,reset]])
}

func allDistinct<Row: Hashable>(_ rows: [Row]) -> Bool { Set(rows).count == rows.count }

func pagination(_ name: String, cache: inout [String:Bool],
                normalize: (String) -> String = { text($0).lowercased() },
                matching: (String, String) -> Bool = matches) -> Bool {
    cached(name, cache: &cache) { matching(normalize($0),#"\b(?:pagination|filters?|filtered|(?:next|previous|prev|first|last) page|(?:next|previous|prev) [0-9]+ (?:rows?|results?)|page [0-9]+|rows per page|(?:show|load|view) (?:[0-9]+ )?more)\b|^(?:next|previous|prev|first|last)$"#) }
}

func hasControls(_ value: String, cache: inout [String:Bool],
                 matching: (String, String) -> Bool = matches) -> Bool {
    cached(value, cache: &cache) { matching($0,#"\p{C}"#) }
}

// Only the two organization dashboards expose table data. Collect metadata
// before reading any rows. Never descend into forms, inputs or invoice bodies.
func grantRows<Element: Equatable>(
    _ area: Element, site: UsageSite, account: String,
    field: (Element,String) -> String?, list: (Element,String) throws -> [Element]?,
    normalize: (String) -> String = { text($0) }, matching: (String, String) -> Bool = matches
) throws -> (panel: Element, rows: [[String]]) {
    try check(site.grants && field(area,"AXRole") == "AXWebArea")
    let openAI = site == .openai
    let headings = openAI ? ["Received","State","Balance","Expires"]
                          : ["Name","Remaining balance","Applies to","Expires on","Date granted"]
    var budget = 2400
    func items(_ node: Element, _ key: String = "AXChildren") throws -> [Element] {
        try check(field(node,kAXElementBusyAttribute) == nil)
        let all = try list(node,key).unwrap()
        budget -= all.count
        try check(budget >= 0 && all.count <= 512)
        return all
    }
    func count(_ node: Element, _ key: String, _ expected: Int) throws {
        if let value = field(node,key) { try check(value == String(expected)) }
    }
    func verifyCell(_ cell: Element, _ row: Int, _ column: Int, roleChecked: Bool = false) throws {
        try check(roleChecked || field(cell,"AXRole") == "AXCell")
        try count(cell,"AXRowIndexRange",row)
        try count(cell,"AXColumnIndexRange",column)
        try count(cell,"AXARIARowIndex",row+1)
        try count(cell,"AXARIAColumnIndex",column+1)
    }
    var accounts = 0, partial = false, tables = [Element]()
    var paginationCache = [String:Bool]()
    var pending = try items(area)
    while let node = pending.popLast() {
        let role = try field(node,"AXRole").unwrap()
        let kind = role == "AXGroup" ? field(node,"AXSubrole") ?? role : role
        switch kind {
        case "AXApplicationDialog","AXApplicationAlertDialog","AXDialog","AXSheet":
            throw PanelError.unavailable
        case "AXTable":
            try check(field(node,kAXElementBusyAttribute) == nil)
            tables.append(node)
            try check(tables.count <= 8)
            continue
        case "AXLandmarkForm","AXTextField","AXTextArea","AXWebArea":
            continue
        case "AXComboBox":
            throw PanelError.unavailable
        default: break
        }
        let control = ["AXButton","AXPopUpButton","AXLink","AXComboBox"].contains(role)
        if role == "AXProgressIndicator" { try check(field(node,kAXElementBusyAttribute) == nil) }
        if control || ["AXLandmarkNavigation","AXLandmarkRegion","AXToolbar"].contains(kind) {
            if control { try check(field(node,kAXElementBusyAttribute) == nil) }
            let title = field(node,"AXTitle") ?? "", description = field(node,"AXDescription") ?? ""
            if role == "AXPopUpButton" && title.utf8.elementsEqual(account.utf8) {
                try check(description.isEmpty || description.utf8.elementsEqual(title.utf8))
                accounts += 1
            }
            for name in [title,description] where !name.isEmpty {
                try check(name.utf8.count <= 1024)
                if pagination(name,cache:&paginationCache) {
                    partial = true
                }
            }
            if control { continue }
        }
        if ["AXGroup","AXScrollArea","AXList","AXSplitGroup","AXTabGroup","AXToolbar"].contains(role)
            || ["AXLandmarkMain","AXLandmarkRegion","AXLandmarkNavigation","AXLandmarkBanner"].contains(kind) {
            pending.append(contentsOf:try items(node))
        }
    }
    try check(accounts == 1, .accountMismatch)
    try check(!partial, .partialGrants)

    var controlCache = [String:Bool](), textCache = [String:String]()
    func value(_ node: Element, roleChecked: Bool = false) throws -> String {
        try check((roleChecked || field(node,"AXRole") == "AXStaticText") && field(node,kAXElementBusyAttribute) == nil)
        let raw = try field(node,"AXValue").unwrap()
        try check(raw.utf8.count <= 1024 && !hasControls(raw,cache:&controlCache))
        return cached(raw, cache: &textCache) { normalize($0) }
    }
    var candidates = [(Element,[Element])]()
    for table in tables {
        let rows = try items(table,"AXRows")
        guard let header = rows.first, field(header,"AXRole") == "AXRow" else { continue }
        let cells = try items(header)
        guard !cells.isEmpty, field(cells[0],"AXRole") == "AXCell",
              let firstLeaves = try Optional(items(cells[0])), let start = firstLeaves.first, field(start,"AXRole") == "AXStaticText",
              try value(start,roleChecked:true) == headings[0] else { continue }
        // A matching first column with a changed layout is ambiguous.
        try check(cells.count == headings.count)
        for (index,cell) in cells.enumerated() {
            try verifyCell(cell,0,index,roleChecked:index == 0)
            var leaves = firstLeaves
            if index != 0 { leaves = try items(cell) }
            if !openAI && index == 2 {
                let info = try leaves.popLast().unwrap()
                try check(field(info,"AXRole") == "AXPopUpButton" && field(info,kAXElementBusyAttribute) == nil
                          && field(info,"AXTitle") == "More info" && field(info,"AXDescription") == "More info")
            }
            if index == 0 {
                try check(leaves.count == 1)
            } else {
                try check(try value(only(leaves)) == headings[index])
            }
        }
        candidates.append((table,rows))
    }
    let (table,rows) = try only(candidates)
    try check(rows.count <= 33, .partialGrants)
    if let visible = try list(table,"AXVisibleRows"), visible != rows {
        throw visible.count < rows.count && visible.allSatisfy { rows.contains($0) }
            ? PanelError.partialGrants : PanelError.unavailable
    }
    for attr in ["AXRowCount","AXARIARowCount"] {
        guard let value = field(table,attr) else { continue }
        if let reported = Int(value), String(reported) == value, reported > rows.count {
            throw PanelError.partialGrants
        }
        try check(value == String(rows.count))
    }
    try check(rows.count >= 2)
    for attr in ["AXColumnCount","AXARIAColumnCount"] { try count(table,attr,headings.count) }
    let date = #"\A(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) (?:0?[1-9]|[12][0-9]|3[01]), [0-9]{4}(?:, (?:0?[1-9]|1[0-2]):[0-5][0-9] [AP]M [A-Z]{2,6}(?:[+-][0-9:]{1,5})?)?\z"#
    func cents(_ amount: String) throws -> Int64 {
        try check(matches(amount,#"\A\$(?:0|[1-9][0-9]{0,9}|[1-9][0-9]{0,2}(?:,[0-9]{3}){1,3})(?:\.[0-9]{2})?\z"#))
        let digits = try Int64(amount.filter { $0.isNumber }).unwrap()
        return amount.contains(".") ? digits : digits * 100
    }
    var result = [[String]](), deadlines = Set<[String]>()
    var loadingCache = [String:Bool]()
    for (i,row) in rows.enumerated() {
        try check(field(row,"AXRole") == "AXRow")
        try count(row,"AXIndex",i)
        try count(row,"AXARIARowIndex",i+1)
        if i == 0 { continue }
        let cells = try items(row)
        try check(cells.count == headings.count)
        var data = [String]()
        for (j,cell) in cells.enumerated() {
            try verifyCell(cell,i,j)
            let leaves = try items(cell)
            let label: String
            if j == (openAI ? 2 : 1) {
                // Chrome can split "$x of $y" into four leaves, one blank.
                try check((1...4).contains(leaves.count))
                label = try leaves.map{try value($0)}.filter{!$0.isEmpty}.joined(separator:" ")
                let amounts = label.components(separatedBy:openAI ? " / " : " of ")
                try check(amounts.count == 2)
                let left = try cents(amounts[0]), total = try cents(amounts[1])
                try check(total > 0 && left <= total)
            } else {
                label = try value(only(leaves))
            }
            try check((1...256).contains(label.count) && !cached(label.lowercased(),cache:&loadingCache) {
                matching($0,#"…|\.{3}|\Aloading\z"#)
            })
            data.append(label)
        }
        try check(matches(data[openAI ? 0 : 4],date))
        if openAI { try check(["Active","Inactive","Expired"].contains(data[1])) }
        if !(openAI && data[1] != "Active" && data[3] == "-") {
            let deadline = data[3].replacingOccurrences(of:#" 0(?=[1-9][,:])"#,with:" ",options:.regularExpression)
            try check(matches(data[3],date) && deadlines.insert([deadline]).inserted)
        }
        result.append(data)
    }
    // dashboard.grants owns exact scope, calendar, expiry and positive-credit
    // checks. Preserve inactive and exhausted rows in the complete table.
    try check(allDistinct(result))
    return (table,result)
}

// A tab ID is stable across reordering. Never target the front window, send
// a keyboard shortcut or reload an arbitrary /new or /chat document. The
// URL predicate travels with the reload command as well as the preflight.
struct UsageTab: Equatable {
    let window: Int32
    let tab: Int32
    let url: String
    let loading: Bool
    let site: UsageSite

    init(window: String, tab: String, url: String, loading: Bool, site: UsageSite = .claude) throws {
        guard let w = Int32(window), w > 0, String(w) == window,
              let t = Int32(tab), t > 0, String(t) == tab,
              site.urls.contains(url)
        else { throw PanelError.unavailable }
        self.window = w
        self.tab = t
        self.url = url
        self.loading = loading
        self.site = site
    }

    func matches(_ next: UsageTab) -> Bool {
        window == next.window && tab == next.tab && url == next.url
    }

    private func windowScript(dedicated: Bool, _ body: String) throws -> String {
        try check(!loading)
        return chromeScript("false", """
            set w to window id \(window)
            if mode of w is not "normal" or not visible of w or minimized of w then return false
            \(dedicated ? "if (count of tabs of w) is not 1 then return false" : "")
            \(body)
            return true
            """)
    }

    func reloadScript(dedicated: Bool = false) throws -> String {
        try windowScript(dedicated: dedicated || site != .claude, """
            if (id of active tab of w as text) is not "\(tab)" then return false
            reload (first tab of window id \(window) whose id is "\(tab)" and URL is "\(url)" and loading is false)
            """)
    }

    func raiseScript() throws -> String {
        try windowScript(dedicated: true, """
            set t to active tab of w
            if (id of t as text) is not "\(tab)" or URL of t is not "\(url)" or loading of t then return false
            set index of w to 1
            """)
    }
}

func chromeScript(_ fallback: String, timeout: Int = 2, _ body: String) -> String {
    """
    tell application id "com.google.Chrome"
        if not running then return \(fallback)
        with timeout of \(timeout) seconds
            considering case, diacriticals, hyphens, punctuation and white space
    \(body)
            end considering
        end timeout
    end tell
    """
}

extension UsageSite {
    var findUsageTab: String { chromeScript("{}", """
        if (count of windows) > 32 then return {"crowded"}
        set found to {}
        repeat with w in windows
            if mode of w is "normal" then
                set t to active tab of w
                set address to URL of t
                if \(urls.map { "address is \"\($0)\"" }.joined(separator:" or ")) then
                    if not visible of w or minimized of w then return {}
                    if (count of found) is not 0 then return {}
                    set found to {(id of w as text), (id of t as text), address, loading of t, (count of tabs of w)}
                end if
            end if
        end repeat
        if (count of found) is 0 then return {"absent"}
        return found
        """) }

    // Only --open --reload can request this, after a successful empty lookup.
    // Navigate the one blank tab returned by Chrome, never a user's front tab.
    var createUsageWindow: String { chromeScript("{}", timeout: 3, """
        if (count of windows) >= 32 then return {}
        set existing to id of every window
        set w to make new window with properties {mode:"normal"}
        if (id of w) is in existing then return {}
        if mode of w is not "normal" or (count of tabs of w) is not 1 then return {}
        set t to active tab of w
        if URL of t is not in {"chrome://newtab/", "chrome://new-tab-page/", "about:blank", ""} then return {}
        set newID to id of t
        set URL of tab id newID of w to "\(urls[0])"
        return {(id of w as text), (newID as text)}
        """) }
}

final class ChromeUsage {
    let app: NSRunningApplication
    let site: UsageSite
    let allowOpen: Bool
    var dedicated: Bool { allowOpen || site != .claude }
    private let alive: () -> Bool
    private let compile: (String) throws -> () throws -> NSAppleEventDescriptor
    private var scripts = [String: () throws -> NSAppleEventDescriptor]()

    init(site: UsageSite, allowOpen: Bool) throws {
        self.site = site
        self.allowOpen = allowOpen
        try check(AXIsProcessTrusted(), .accessibility)
        let apps = NSRunningApplication.runningApplications(withBundleIdentifier: "com.google.Chrome")
        app = try oneChrome(apps)
        let target = NSAppleEventDescriptor(processIdentifier: app.processIdentifier)
        // A refresh may run unattended. Never prompt for a new permission.
        try check(AEDeterminePermissionToAutomateTarget(target.aeDesc, typeWildCard, typeWildCard, false) == noErr, .automation)
        alive = { [app] in !app.isTerminated }
        compile = { source in
            let script = try NSAppleScript(source:source).unwrap()
            var error: NSDictionary?
            try check(script.compileAndReturnError(&error) && error == nil)
            return {
                var error: NSDictionary?
                let result = script.executeAndReturnError(&error)
                try check(error == nil)
                return result
            }
        }
    }

    init(site: UsageSite, allowOpen: Bool, alive: @escaping () -> Bool,
         compile: @escaping (String) throws -> () throws -> NSAppleEventDescriptor) {
        self.app = NSRunningApplication.current
        self.site = site
        self.allowOpen = allowOpen
        self.alive = alive
        self.compile = compile
    }

    // Chrome having quit explains more than whatever the step returned or threw.
    private func whileAlive<T>(_ step: () throws -> T) throws -> T {
        let result = Result { try step() }
        try check(alive(), .chromeNotRunning)
        return try result.get()
    }

    func execute(_ source: String) throws -> NSAppleEventDescriptor {
        try check(alive(), .chromeNotRunning)
        let run = try scripts[source] ?? whileAlive({ try self.compile(source) })
        scripts[source] = run
        return try whileAlive(run)
    }

    func lookup() throws -> UsageTab? {
        let result = try execute(site.findUsageTab)
        if result.numberOfItems == 1, result.atIndex(1)?.stringValue == "absent" { return nil }
        try check(result.numberOfItems != 1 || result.atIndex(1)?.stringValue != "crowded", .tooManyWindows)
        guard result.numberOfItems == 5, let window = result.atIndex(1)?.stringValue,
              let tab = result.atIndex(2)?.stringValue, let url = result.atIndex(3)?.stringValue,
              let loading = result.atIndex(4)?.booleanValue else { throw PanelError.unavailable }
        try check(!dedicated || result.atIndex(5)?.int32Value == 1)
        return try UsageTab(window:window, tab:tab, url:url, loading:loading, site:site)
    }

    func selected() throws -> UsageTab { try lookup().unwrap() }

    func openMissing() throws -> UsageTab {
        try check(allowOpen)
        try check(try !areas(site).contains { site.urls.contains(address($0) ?? "") })
        try check(try lookup() == nil)
        let created = try execute(site.createUsageWindow)
        guard created.numberOfItems == 2, let window = created.atIndex(1)?.stringValue,
              let tab = created.atIndex(2)?.stringValue else { throw PanelError.unavailable }
        return try UsageTab(window:window,tab:tab,url:site.urls[0],loading:true,site:site)
    }

    func bringForward(_ tab: UsageTab) throws {
        try check(allowOpen && !tab.loading && tab.site == site)
        try check(try selected() == tab)
        if !app.isActive {
            try check(alive(), .chromeNotRunning)
            if !app.activate(options:[]) {
                try check(alive(), .chromeNotRunning)
                throw PanelError.unavailable
            }
            RunLoop.current.run(until:Date(timeIntervalSinceNow:0.45))
        }
        try check(alive(), .chromeNotRunning)
        try check(app.isActive)
        try check(try selected() == tab)
        try check(try execute(tab.raiseScript()).booleanValue)
        for _ in 0..<10 {
            RunLoop.current.run(until:Date(timeIntervalSinceNow:0.25))
            try check(alive(), .chromeNotRunning)
            try check(app.isActive)
            try check(try selected() == tab)
            if site != .claude {
                if try areas(site).count == 1 { return }
            } else {
                do { _ = try usage(at:tab.url); return }
                catch let error as PanelError where error.stopsPolling { throw error }
                catch {}
            }
        }
        throw PanelError.unavailable
    }
}

// Old controls can remain readable for a short time after reload. Reopening
// a dialog in the old document is insufficient evidence of a page refresh.
struct RenderedUsage<Element: Equatable>: Equatable {
    let area: Element
    let panel: Element
    var data = Data()

    func replaces(_ previous: Self) -> Bool {
        area != previous.area && panel != previous.panel
    }
}

// A fresh document can still be hydrating. Both loops wait for the same complete
// reading twice in a row, from one document, panel, account and browser tab.
private func stableUsage<Element: Equatable>(
    attempts: Int, waitFirst: Bool,
    replacing previous: RenderedUsage<Element>? = nil,
    lookup: () throws -> UsageTab?,
    sameTab: (UsageTab) -> Bool,
    read: (String) throws -> RenderedUsage<Element>?,
    pause: () -> Bool
) throws -> Data {
    func peek() throws -> UsageTab? {
        do { return try lookup() }
        catch let error as PanelError where error.stopsPolling { throw error }
        catch { return nil }
    }
    var last: RenderedUsage<Element>?
    var lastTab: UsageTab?
    var failure: PanelError?
    for _ in 0..<attempts {
        if waitFirst && !pause() { break }
        guard let current = try peek() else {
            last = nil
            failure = nil
            if !waitFirst && !pause() { break }
            continue
        }
        try check(sameTab(current))
        if lastTab != current { last = nil }
        lastTab = current
        var next: RenderedUsage<Element>?
        failure = nil
        if !current.loading {
            do { next = try read(current.url) }
            catch let error as PanelError where error.stopsPolling { throw error }
            catch let error as PanelError { failure = error }
            catch {}
        }
        if let usage = next, previous.map({ usage.replaces($0) }) ?? true {
            if let confirmation = try peek() {
                try check(sameTab(confirmation))
                if confirmation != current {
                    next = nil
                } else if usage == last { return usage.data }
            } else {
                next = nil
            }
        }
        last = next
        if !waitFirst && !pause() { break }
    }
    throw failure ?? PanelError.unavailable
}

func opened<Element: Equatable>(
    target: UsageTab, lookup: () throws -> UsageTab?,
    read: (String) throws -> RenderedUsage<Element>?, pause: () -> Void
) throws -> Data {
    try stableUsage(
        attempts: 40, waitFirst: true, lookup: lookup,
        sameTab: { $0.window == target.window && $0.tab == target.tab && $0.site == target.site },
        read: read, pause: { pause(); return true }
    )
}

func refreshed<Element: Equatable>(
    selected: () throws -> UsageTab,
    prior: (String) throws -> RenderedUsage<Element>,
    reload: (UsageTab) throws -> Bool,
    read: (String) throws -> RenderedUsage<Element>?,
    pause: () -> Bool
) throws -> Data {
    let tab = try selected()
    try check(!tab.loading)
    let previous = try prior(tab.url)
    try check(try selected() == tab)
    try check(try reload(tab))
    return try stableUsage(
        attempts: 64, waitFirst: false, replacing: previous, lookup: { try selected() },
        sameTab: tab.matches, read: read, pause: pause
    )
}

typealias Render = RenderedUsage<AXUIElement>
func panelData(_ value: Any) throws -> Data {
    let data = try JSONSerialization.data(withJSONObject:value,options:[.sortedKeys,.withoutEscapingSlashes])
    try check(data.count <= 8192)
    return data
}

// AX cell ranges are zero-based. If supplied, the cell must occupy just
// one slot. Never accept a number in place of a visible string or title.
func grantField(_ raw: CFTypeRef?, _ key: String) -> String? {
    guard let raw else { return nil }
    switch key {
    case kAXElementBusyAttribute: return (raw as? Bool) == false ? nil : "busy"
    case "AXRowIndexRange","AXColumnIndexRange":
        var range = CFRange()
        guard CFGetTypeID(raw) == AXValueGetTypeID(),
              AXValueGetValue(raw as! AXValue,.cfRange,&range), range.length == 1
        else { return "invalid" }
        return String(range.location)
    case "AXTitle","AXDescription","AXRole","AXSubrole","AXValue","AXValueDescription": return raw as? String
    default:
        if CFGetTypeID(raw) == CFBooleanGetTypeID() { return "invalid" }
        return (raw as? NSNumber)?.stringValue ?? raw as? String ?? "invalid"
    }
}

private func accountReading(_ site: UsageSite, _ account: String, replacing prior: AXUIElement? = nil) throws -> Render {
    clearSnapshot()
    let area = try only(areas(site))
    if let prior, CFEqual(area, prior) { throw PanelError.unavailable }
    try check(permitted(area,site:site))
    func field(_ node: AXUIElement, _ key: String) -> String? { grantField(attr(node,key),key) }
    let view: (panel:AXUIElement,rows:[[String]])
    if site.grants {
        view = try grantRows(area,site:site,account:account,field:field,list:{ node, key in
            guard let raw = attr(node,key) else { return nil }
            return try (raw as? [AXUIElement]).unwrap()
        })
    } else {
        try check(site == .grok)
        view = try grokRows(area,account:account,field:field,descend:children)
    }
    try check(try only(areas(site)) == area)
    try check(permitted(area,site:site))
    return Render(area:area,panel:view.panel,data:try panelData(view.rows))
}

func reloadUsage(focusIfNeeded: Bool = false, behind: Bool = false, site: UsageSite = .claude, account: String? = nil) throws -> Data {
    try check((site == .claude) == (account == nil))
    let chrome = try ChromeUsage(site:site,allowOpen:focusIfNeeded || behind)
    // Nobody asked for it just now, so a person who works in Chrome comes first.
    try check(!(behind && chrome.app.isActive), .chromeActive)
    var restore: NSRunningApplication?
    defer {
        // Respect a user switching apps while the refresh is in progress.
        if let restore, chrome.app.isActive, !restore.isTerminated {
            if restore.activate(options:[]) {
                for _ in 0..<8 {
                    if !chrome.app.isActive { break }
                    RunLoop.current.run(until:Date(timeIntervalSinceNow:0.05))
                }
            }
        }
    }
    func rememberApp() throws {
        let prior = try NSWorkspace.shared.frontmostApplication.unwrap()
        if prior.processIdentifier != chrome.app.processIdentifier { restore = prior }
    }
    func capture(_ url: String, replacing prior: AXUIElement? = nil) throws -> Render {
        try check(site.urls.contains(url))
        if let account { return try accountReading(site,account,replacing:prior) }
        let view = try View(at:url,replacing:prior)
        return Render(area:view.area,panel:view.panel,data:try panelData(view.payload()))
    }
    guard let target = try chrome.lookup() else {
        try check(focusIfNeeded || behind, .pageMissing)
        try rememberApp()
        // The new tab navigated from a blank document. Claude may normalize
        // its URL. Both tab and window IDs must survive the first navigation.
        return try opened(target:try chrome.openMissing(),lookup:chrome.lookup,read:{ try capture($0) },pause:{
            RunLoop.current.run(until:Date(timeIntervalSinceNow:0.3))
        })
    }
    try check(!target.loading)
    if focusIfNeeded, try !areas(site).contains(where: { address($0) == target.url }) {
        try rememberApp()
        try chrome.bringForward(target)
    }
    var priorArea: AXUIElement?
    let end = ProcessInfo.processInfo.systemUptime + 16
    return try refreshed(selected:{
        let selected = try chrome.selected()
        try check(target.matches(selected))
        return selected
    }, prior:{ url in
        let old: Render
        if let account { old = try accountReading(site,account) }
        else {
            let found = try usage(at:url)
            old = Render(area:found.area,panel:found.panel)
        }
        priorArea = old.area
        return old
    }, reload:{ tab in
        try chrome.execute(tab.reloadScript(dedicated:chrome.dedicated)).booleanValue
    }, read:{ try capture($0,replacing:priorArea) }, pause:{
        guard ProcessInfo.processInfo.systemUptime < end else { return false }
        Thread.sleep(forTimeInterval:0.25)
        return true
    })
}

extension Optional {
    func unwrap() throws -> Wrapped {
        guard let value=self else {throw PanelError.unavailable}
        return value
    }
}
func press(_ b: AXUIElement, _ area: AXUIElement) throws {
    // Re-read parents because a button can move after the usage snapshot.
    clearSnapshot()
    try check(permitted(area) && role(b)=="AXButton" && attr(b,"AXEnabled") as? Bool==true && !isBusy(b))
    let path = try ancestors(of:b,in:area)
    try check(path.last.map { CFEqual($0,area) } == true && path.dropLast().allSatisfy {
        role($0) != "AXWebArea" || UsageSite.claude.urls.contains(address($0) ?? "")
    })
    try check(path.dropFirst().allSatisfy { !isBusy($0) })
    try check(AXUIElementPerformAction(b,kAXPressAction as CFString) == .success)
}

// Chrome and macOS name a zone alike, but only newer ones write GMT as GMT+0.
func shows(_ label: String, _ deadline: Int, in zone: TimeZone = .current) -> Bool {
    let formatter=DateFormatter()
    formatter.locale=Locale(identifier:"en_US_POSIX")
    formatter.timeZone=zone
    formatter.dateFormat="MMM d, h:mm a z"
    let expected=text(formatter.string(from:Date(timeIntervalSince1970:TimeInterval(deadline))))
    return label.replacingOccurrences(of:"GMT+0",with:"GMT")==expected.replacingOccurrences(of:"GMT+0",with:"GMT")
}

// The banner, generic button, and all credit controls are ineligible. The
// only first action is the exact weekly item inside the Limit resets group.
// If confirmation changes, leave the reserved intent for human inspection.
func redeem(_ view: View, deadline: Int, remaining: Int) throws {
    let epoch=Int(Date().timeIntervalSince1970)
    try check(deadline>epoch+10 && deadline-epoch<=100*86400 && (0..<10000).contains(remaining))
    try check(remaining==0 || deadline-epoch<=1800)
    try check(shows(view.expiration,deadline) && (view.deadline.isEmpty || view.deadline==view.expiration))
    let weekly=try only(view.rows.filter{$0[0]=="This week"})
    try check(weekly[1].hasSuffix("% used"))
    guard let percent=Double(weekly[1].dropLast(6)) else {throw PanelError.unavailable}
    try check(percent.isFinite && percent>=0 && percent<=100 && abs(percent*100-Double(10000-remaining))<0.001)
    clearSnapshot()
    let dialogs=try descendants(view.area,findDialogs:true)
    try check(dialogs.count==1 && CFEqual(dialogs[0],view.panel))
    let button=try only(view.buttons)
    clearSnapshot()
    let path=try ancestors(of:button,in:view.area)
    try check(path.contains(where: { CFEqual($0,view.panel) }))
    try check(view.offer.map { offer in path.contains(where: { CFEqual($0,offer) }) } == true)
    let buttonNames = [text(button,"AXDescription"), text(button,"AXTitle")].filter { !$0.isEmpty }
    try check(!buttonNames.isEmpty && buttonNames.allSatisfy { $0 == "Reset for free Weekly reset" })
    try press(button,view.area)
    for _ in 0..<20 {
        Thread.sleep(forTimeInterval:0.2)
        try check(permitted(view.area))
        clearSnapshot()
        let next=try descendants(view.area,findDialogs:true,entering:view.panel).filter{!CFEqual($0,view.panel)}
        if next.isEmpty {continue}
        let modal = try only(next)
        // A slow page is still filling it. Read it again at the next poll.
        if isBusy(modal) {continue}
        // Walk every allowed role inside the confirmation so nothing hides inside a heading, image or button.
        let allowed = ["AXGroup","AXList","AXListMarker","AXScrollArea","AXStaticText","AXHeading","AXImage","AXButton"]
        var todo = try children(modal).map { ($0, false) }, items = [AXUIElement](), proseNodes = [AXUIElement]()
        for _ in 0..<1800 {
            guard let (n, inButton) = todo.popLast() else { break }
            try check(!isBusy(n))
            let r = role(n)
            let kind = r == "AXGroup" ? subrole(n) : r
            try check(!["AXApplicationDialog","AXApplicationAlertDialog","AXDialog","AXSheet","AXLandmarkForm"].contains(kind))
            try check(allowed.contains(r))
            items.append(n)
            if !inButton && ["AXStaticText","AXHeading"].contains(r) { proseNodes.append(n) }
            // A failed read is not an empty group: a charge could be in it.
            // Check the very list that is walked, so it is read only once.
            let kids = try children(n)
            try check(kids.count + todo.count <= 1800)
            todo.append(contentsOf: kids.map { ($0, inButton || r == "AXButton") })
        }
        try check(todo.isEmpty)
        var names = [AXUIElement: [String]]()
        var labelLength = 0
        func nameParts(_ node: AXUIElement) throws -> [String] {
            if let known = names[node] { return known }
            var value = [String]()
            for key in ["AXValue","AXTitle","AXDescription"] {
                let raw = attr(node,key) as? String ?? ""
                labelLength += raw.utf8.count
                try check(labelLength < 1500)
                value.append(text(raw))
            }
            names[node] = value
            return value
        }
        let prose = try proseNodes.flatMap { try nameParts($0) }
            .joined(separator:" ").lowercased()
        try check(prose.contains("weekly") && prose.contains("reset") && prose.count < 1500)
        // A charge can be named by the dialog, a picture or a group, not only in prose.
        let labels=try ([modal]+items).flatMap{try nameParts($0)}
            .filter{!$0.isEmpty}.joined(separator:" ").lowercased()
        try check(!matches(labels,#"\p{Sc}"#) && !["buy","upgrade","upgrading","charge","charging","pay","paid","purchas","bill","subscri","credit","enabl","cost","fee","pric","dollar","usd","not free"].contains(where:{labels.contains($0)}), .redeemCharge)
        let controls=items.filter{role($0)=="AXButton"}
        var confirmButtons=[AXUIElement]()
        for control in controls {
            let parts = try nameParts(control)
            let buttonNames = [parts[2],parts[1]].filter { !$0.isEmpty }
            try check(Set(buttonNames).count == 1 && ["Reset for free","Cancel","Close"].contains(buttonNames[0]))
            if buttonNames[0] == "Reset for free" { confirmButtons.append(control) }
        }
        let confirm=try only(confirmButtons)
        clearSnapshot()
        let path = try ancestors(of:confirm,in:view.area)
        try check(Int(Date().timeIntervalSince1970)<deadline && path.contains(where: { CFEqual($0,modal) }))
        // The page can rename the button after the scan. Read its name again.
        let confirmNames = [text(confirm,"AXDescription"), text(confirm,"AXTitle")].filter { !$0.isEmpty }
        try check(!confirmNames.isEmpty && confirmNames.allSatisfy { $0 == "Reset for free" })
        try press(confirm,view.area)
        return
    }
    throw PanelError.unavailable
}

enum PanelAction: Equatable {
    case reload, focusAndReload, reloadBehind, grok(open: Bool), grant(UsageSite, open: Bool)
    case redeemFree(deadline: Int, remaining: Int)

    init(_ arguments: [String]) throws {
        if arguments == ["--reload"] { self = .reload }
        else if arguments == ["--open","--reload"] { self = .focusAndReload }
        else if arguments == ["--behind","--reload"] { self = .reloadBehind }
        else if arguments == ["--grok","--reload"] { self = .grok(open:false) }
        else if arguments == ["--grok","--open","--reload"] { self = .grok(open:true) }
        else if arguments.count >= 3, arguments[0] == "--grant",
                let site = UsageSite(rawValue:arguments[1]), site.grants,
                [["--reload"], ["--open","--reload"]].contains(Array(arguments.dropFirst(2))) {
            self = .grant(site,open:arguments.count == 4)
        } else if arguments.count == 3, arguments[0] == "--redeem-free",
                let deadline = Int(arguments[1]), let remaining = Int(arguments[2]) {
            self = .redeemFree(deadline:deadline, remaining:remaining)
        } else { throw PanelError.arguments }
    }
}

func panelFailure(_ arguments: [String], _ error: Error = PanelError.unavailable) -> String {
    let target: UsageSite
    if arguments.first == "--grok" { target = .grok }
    else if arguments.count >= 2, arguments[0] == "--grant",
            let found = UsageSite(rawValue:arguments[1]), found.grants { target = found }
    else { target = .claude }
    let page = target.urls[0]
    let site = ["--grok":"Grok", "--grant":"organization grant"][arguments.first ?? ""] ?? "Claude"
    switch error as? PanelError ?? .unavailable {
    case .arguments:
        return "Invalid arguments. Use --reload, --open --reload, --behind --reload, --grok [--open] --reload, --grant <openai|anthropic> [--open] --reload, or --redeem-free <deadline> <remaining>.\n"
    case .accessibility:
        return "macOS Accessibility permission is not granted for this program. Copy the Pool sha256 from `spool pool`, then replace POOL_SHA256 in `spool browser access --request accessibility --expect-pool POOL_SHA256` and run it. If macOS does not ask, access was denied before: turn on this program in System Settings > Privacy & Security > Accessibility, then try again.\n"
    case .automation:
        return "macOS Automation permission for Google Chrome is not granted for this program. Copy the Pool sha256 from `spool pool`, then replace POOL_SHA256 in `spool browser access --request automation --expect-pool POOL_SHA256` and run it. If macOS does not ask, access was denied before: turn on Google Chrome under this program in System Settings > Privacy & Security > Automation, then try again.\n"
    case .chromeNotRunning:
        return "Google Chrome is not running. Open Chrome and leave one signed-in copy of \(page) alone in a normal window that is not minimized; then try again.\n"
    case .chromeCopies:
        return "More than one Google Chrome is running, so Spool cannot tell which one to read for \(page). Quit the extra one, such as a copy started by automation or with another profile folder, then try again.\n"
    case .chromeActive:
        return "Skipped background refresh because Google Chrome is active. Switch away from Chrome or run without `--behind`.\n"
    case .pageMissing:
        let missing = "No active Chrome tab at \(page). Open one signed-in copy of that page alone in a normal Chrome window that is not minimized"
        if arguments == ["--behind","--reload"] { return missing + ", then try again; or use `--open --reload` instead of `--behind --reload`.\n" }
        return missing + ", or insert `--open` immediately before `--reload` (for `spool browser`, add `--open-usage` to the same `--refresh` command).\n"
    case .accountInput:
        return "Invalid account input on standard input. Pass a single JSON object like {\"account\":\"...\"} matching `account` in `browser.json`. Keep the whole JSON object within 2048 bytes, including whitespace. Remove extra whitespace outside the account name if needed. Use 1 to 128 UTF-8 bytes for the account name with no control characters or leading, trailing or repeated spaces.\n"
    case .accountMismatch:
        return "The page did not show exactly one account button matching `account` in `browser.json` on \(page). Check that you are signed into that account, that `account` matches the page's account button exactly, including its Unicode form, and that only one matching account button is shown; copy the button text into `browser.json` and try again.\n"
    case .partialGrants:
        return "The organization grant table on \(page) appears filtered, paginated, or only partly visible. Clear any filters and keep all credit rows visible on one page (at most 32 rows), then try again. If there are more than 32 rows, read the page once in Safari with dashboard.py and pass its output to `spool observe`. Run `python3 -I dashboard.py --help` in the pool's folder for instructions.\n"
    case .redeemCharge:
        return "Spool stopped before confirming a free weekly reset on \(page) because the confirmation did not look free: it mentioned cost, payment, buying, upgrading or a currency amount. No confirmation was pressed. Inspect the dialog in Chrome; confirm it yourself only if it is the free weekly reset you intended, and otherwise close it. Do not retry while the wording is unchanged.\n"
    case .tooManyWindows:
        return "Google Chrome has more than 32 windows, too many for Spool to search for \(page). Close windows until at most 31 remain, so there is room to open that page, then try again.\n"
    case .unavailable:
        if arguments.first == "--redeem-free" {
            return "Spool did not confirm a free weekly reset on \(page). Read that page again before trying again; if the This week meter already reset, do not try again. If it did not, close other dialogs and extra copies and leave one signed-in copy of that page, in English, alone in a normal Chrome window that is not minimized.\n"
        }
        let hidden = arguments.contains("--open") ? "" : " If it still fails, the window may be on another desktop, where Spool cannot see it. Move it to this one, or " + (arguments.first == "--behind" ? "replace `--behind` with `--open`" : "insert `--open` immediately before `--reload`") + " (for `spool browser`, add `--open-usage` to the same `--refresh` command)."
        let unverified = "Spool could not verify the \(site) reading on \(page). Wait for the page to finish loading, close other dialogs and extra copies, and leave one signed-in copy of that page, in English, alone in a normal Chrome window that is not minimized; then try again."
        if target.grants { return unverified + " Two credits that end at the same time cannot be read by this reader. You can read the page once with dashboard.py in Safari and pass its output to `spool observe`; run `python3 -I dashboard.py --help` in the pool's folder for instructions.\(hidden)\n" }
        return unverified + "\(hidden)\n"
    }
}

/* Fixed, value-blind exit categories only for the Claude usage read. Other
 * modes keep their existing failure status, including the one-shot redemption. */
func claudeReadExitCode(_ arguments: [String], _ error: Error) -> Int32 {
    guard arguments == ["--reload"] || arguments == ["--open","--reload"] ||
          arguments == ["--behind","--reload"], let reason = error as? PanelError else { return 1 }
    switch reason {
    case .accessibility: return 41
    case .automation: return 42
    case .chromeNotRunning: return 43
    case .chromeActive: return 44
    case .pageMissing: return 45
    case .unavailable, .chromeCopies, .tooManyWindows: return 46
    case .arguments, .accountInput, .accountMismatch, .partialGrants, .redeemCharge: return 1
    }
}

#if !SPOOL_RELOAD_TEST
do {
    let action = try PanelAction(Array(CommandLine.arguments.dropFirst()))
    switch action {
    case let .redeemFree(deadline,remaining):
        try redeem(View(),deadline:deadline,remaining:remaining)
        print("submitted")
    case .reload, .focusAndReload, .reloadBehind:
        FileHandle.standardOutput.write(try reloadUsage(focusIfNeeded:action == .focusAndReload,behind:action == .reloadBehind))
    case let .grok(open):
        FileHandle.standardOutput.write(try reloadUsage(focusIfNeeded:open,site:.grok,account:readPanelAccount()))
    case let .grant(site,open):
        FileHandle.standardOutput.write(try reloadUsage(focusIfNeeded:open,site:site,account:readPanelAccount()))
    }
} catch {
    let arguments = Array(CommandLine.arguments.dropFirst())
    FileHandle.standardError.write(Data(panelFailure(arguments, error).utf8))
    exit(claudeReadExitCode(arguments, error))
}
#endif
