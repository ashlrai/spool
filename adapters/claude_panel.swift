// Read usage meters or organization grants in Chrome with macOS
// Accessibility. Do not change permissions, enumerate chats or read input
// fields. Only Claude has a separate, explicit redemption operation.
import AppKit
import ApplicationServices
import Carbon
import Foundation

enum PanelError: Error {case unavailable}
func check(_ value: Bool) throws {
    if !value { throw PanelError.unavailable }
}
func attr(_ node: AXUIElement, _ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(node, key as CFString, &value) == .success else { return nil }
    return value
}
func text(_ node: AXUIElement, _ key: String) -> String {
    (attr(node, key) as? String ?? "").split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
}
func role(_ node: AXUIElement) -> String { text(node, "AXRole") }
func named(_ node: AXUIElement, _ label: String) -> Bool {
    text(node,"AXDescription") == label || text(node,"AXTitle") == label
}
func only<T>(_ items: [T]) throws -> T {
    guard items.count == 1, let first = items.first else { throw PanelError.unavailable }
    return first
}
func children(_ n: AXUIElement) throws -> [AXUIElement] {
    let nodes = attr(n, "AXChildren") as? [AXUIElement] ?? []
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
func permitted(_ n: AXUIElement, site: UsageSite = .claude) -> Bool {
    guard let url = attr(n, "AXURL") as? URL else { return false }
    return site.urls.contains(url.absoluteString) || (site == .claude && url.absoluteString == "https://claude.ai/new")
}
func areas(_ site: UsageSite = .claude) throws -> [AXUIElement] {
    try check(AXIsProcessTrusted())
    let app = try only(NSRunningApplication.runningApplications(withBundleIdentifier:"com.google.Chrome"))
    let root = AXUIElementCreateApplication(app.processIdentifier)
    AXUIElementSetMessagingTimeout(root, 0.45)
    var todo = attr(root, "AXWindows") as? [AXUIElement] ?? []
    try check(todo.count <= 32)
    var matches = [AXUIElement]()
    for _ in 0..<3000 {
        guard let n = todo.popLast() else { return matches }
        switch role(n) {
        case "AXWebArea":
            if permitted(n,site:site) { matches.append(n) }
        case "AXWindow", "AXGroup", "AXSplitGroup", "AXScrollArea", "AXTabGroup":
            todo.append(contentsOf: try children(n))
        default: break
        }
    }
    throw PanelError.unavailable
}
func descendants(_ root: AXUIElement, findDialogs: Bool = false) throws -> [AXUIElement] {
    var todo = try children(root)
    var out = [AXUIElement]()
    for _ in 0..<1800 {
        guard let n = todo.popLast() else { return out }
        let r = role(n)
        if r == "AXGroup" && ["AXApplicationDialog","AXApplicationAlertDialog","AXDialog"].contains(text(n, "AXSubrole")) {
            if findDialogs {out.append(n)}
            continue
        }
        if !findDialogs {out.append(n)}
        if ["AXGroup","AXList","AXScrollArea","AXTabGroup","AXSplitGroup","AXLandmarkRegion"].contains(r) {
            todo.append(contentsOf:try children(n))
        }
    }
    throw PanelError.unavailable
}
func usage(at url: String? = nil) throws -> (area:AXUIElement, panel:AXUIElement, nodes:[AXUIElement]) {
    var matches = [(AXUIElement, AXUIElement, [AXUIElement])]()
    let candidates = try areas().filter { area in
        guard let url else { return true }
        return (attr(area,"AXURL") as? URL)?.absoluteString == url
    }
    // A refresh must be unambiguous even when another dialog (for example a
    // confirmation) covers Usage. Do not dismiss it or reload underneath it.
    if url != nil { try check(candidates.count == 1) }
    for area in candidates {
        let dialogs = try descendants(area,findDialogs:true)
        if url != nil { try check(dialogs.count == 1) }
        for dialog in dialogs {
            let nodes = try descendants(dialog)
            if nodes.contains(where: { role($0) == "AXHeading" && (named($0,"Usage") || text($0,"AXValue") == "Usage") }) {
                matches.append((area,dialog,nodes))
            }
        }
    }
    let match = try only(matches)
    if let url { try check((attr(match.0,"AXURL") as? URL)?.absoluteString == url) }
    return match
}

func parent(_ n: AXUIElement) throws -> AXUIElement {
    guard let value=attr(n,"AXParent"), CFGetTypeID(value)==AXUIElementGetTypeID() else {
        throw PanelError.unavailable
    }
    return value as! AXUIElement
}

func meter(_ bar: AXUIElement, _ panel: AXUIElement) throws -> [String]? {
    let keys = ["This week","Claude Duet credit","24-hour limit","Fable","Claude Fable"]
    guard let label = keys.first(where:{named(bar,$0)}) else {return nil}
    let value = text(bar,"AXValueDescription")
    try check(!value.isEmpty && value.count <= 80 && value.range(of:#"^([0-9.]+%|\$[0-9.,]+ / \$[0-9.,]+ USD) used$"#, options:.regularExpression) != nil)
    var p = bar
    for _ in 0..<6 {
        p = try parent(p)
        try check(!CFEqual(p,panel))
        let nodes=try descendants(p)
        try check(nodes.filter{role($0)=="AXLevelIndicator"}.count == 1)
        let resets=nodes.filter{role($0)=="AXStaticText"}.map{text($0,"AXValue")}.filter{
            $0.range(of:#"^Resets (?:at|[A-Za-z]{3,9}) [0-9]{1,2}:[0-9]{2} [AP]M$"#, options:.regularExpression) != nil
        }
        if !resets.isEmpty {return [label,value,try only(resets)]}
    }
    throw PanelError.unavailable
}
struct View {
    let area: AXUIElement
    let panel: AXUIElement
    let rows: [[String]]
    let buttons: [AXUIElement]
    let expiration: String
    let boost: String
    let deadline: String
    init(at url: String? = nil) throws {
        let (area,panel,nodes) = try usage(at:url)
        self.area=area
        self.panel=panel
        let bars=nodes.filter{role($0)=="AXLevelIndicator" && text($0,"AXSubrole")=="AXMeter"}
        try check(bars.count <= 32)
        var rows=[[String]]()
        for b in bars {
            if let row=try meter(b,panel) {rows.append(row)}
        }
        try check(rows.filter{$0[0]=="This week"}.count==1)
        self.rows=rows
        let groups=nodes.filter{role($0)=="AXGroup" && text($0,"AXSubrole")=="AXApplicationGroup" && named($0,"Weekly reset")}
        var until="", controls=[AXUIElement]()
        if !groups.isEmpty {
            let items=try descendants(try only(groups))
            let labels=items.filter{role($0)=="AXStaticText"}.map{text($0,"AXValue")}
            let expires=labels.filter{
                $0.range(of:#"^Expires [A-Za-z]{3} [0-9]{1,2}, [0-9]{1,2}:[0-9]{2} [AP]M [A-Z]{2,6}$"#, options:.regularExpression) != nil
            }
            if expires.count==1 {
                controls=items.filter{role($0)=="AXButton" && named($0,"Reset for free Weekly reset") && attr($0,"AXEnabled") as? Bool==true}
                if controls.count==1 && labels.contains("Weekly reset") {
                    until=String(expires[0].dropFirst(8))
                }
            }
        }
        buttons=controls
        expiration=until
        let promo = nodes.filter{role($0)=="AXGroup" && text($0,"AXSubrole")=="AXApplicationGroup" && named($0,"2x usage and a free reset")}
        var bonus="", claimBy=""
        if promo.count==1 {
            let texts=try descendants(promo[0]).filter{role($0)=="AXStaticText"}.map{text($0,"AXValue")}
            let re = try NSRegularExpression(pattern:#"^As a holiday gift, you get up to 2x usage until ([A-Z][a-z]{2} [0-9]{1,2}, [0-9]{1,2}(?::[0-9]{2})? [AP]M PT), plus a limit reset to use by ([A-Z][a-z]{2} [0-9]{1,2}, [0-9]{1,2}:[0-9]{2} [AP]M [A-Z]{2,6})\."#)
            for t in texts {
                if let m=re.firstMatch(in:t,range:NSRange(t.startIndex...,in:t)), let a=Range(m.range(at:1),in:t),let b=Range(m.range(at:2),in:t) {
                    try check(bonus.isEmpty)
                    bonus=String(t[a])
                    claimBy=String(t[b])
                }
            }
        }
        boost=bonus
        deadline=claimBy
        try check(permitted(area))
        if let url { try check((attr(area,"AXURL") as? URL)?.absoluteString == url) }
    }
    func payload() -> [String:Any] {
        ["rows":rows,"weekly_reset":expiration,"boost_until":boost,"claim_by":deadline,"timezone":TimeZone.current.identifier]
    }
}

// The expected account is a local comparison only. Accept one string field,
// rejecting duplicate JSON keys before Foundation can collapse them.
func panelAccount(_ data: Data) throws -> String {
    guard data.count <= 2048, let raw = String(data:data,encoding:.utf8),
          raw.range(of:#"\A\s*\{\s*"account"\s*:\s*"(?:[^"\\]|\\.)*"\s*\}\s*\z"#,options:.regularExpression) != nil,
          let label = try JSONDecoder().decode([String:String].self, from:data)["account"],
          (1...128).contains(label.utf8.count),
          label.rangeOfCharacter(from:.controlCharacters) == nil,
          label.split(whereSeparator: { $0.isWhitespace }).joined(separator:" ") == label
    else { throw PanelError.unavailable }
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
    func hasName(_ node: Element, _ wanted: String) -> Bool {
        field(node,"AXDescription") == wanted || field(node,"AXTitle") == wanted
    }
    var accounts = 0, panels = [Element](), bars = [Element](), resets = [String]()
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
            if hasName(node,label) {
                try check(scope == .page)
                panels.append(node)
                next = .weekly
            }
        case "AXButton", "AXPopUpButton":
            if scope == .navigation && hasName(node,account) { accounts += 1 }
            continue
        case "AXLevelIndicator", "AXProgressIndicator":
            if scope == .weekly { bars.append(node) }
            continue
        case "AXStaticText":
            if scope == .weekly, let line = field(node,"AXValue"), line.hasPrefix("Resets") {
                resets.append(line)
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
        let items = try descend(node)
        try check(items.count <= 512 && items.count + pending.count <= budget)
        pending.append(contentsOf:items.map { ($0,next) })
    }
    try check(accounts == 1)
    let bar = try only(bars), panel = try only(panels), reset = try only(resets)
    // Chrome reports a zero numeric range on a text-valued meter. Require
    // both strings to match. Never derive capacity from min/max alone.
    guard field(bar,"AXRole") == "AXLevelIndicator", field(bar,"AXSubrole") == "AXMeter",
          hasName(bar,label), let used = field(bar,"AXValue"),
          used == field(bar,"AXValueDescription"),
          used.range(of:#"\A(?:0|[1-9][0-9]?|100)% used\z"#,options:.regularExpression) != nil,
          reset.range(of:#"\AResets (?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) (?:0?[1-9]|[12][0-9]|3[01]), [0-9]{4} \(UTC\)\z"#,options:.regularExpression) != nil
    else { throw PanelError.unavailable }
    // dashboard.normalize validates the UTC calendar date and seven-day horizon.
    return (panel,[["weekly",used,reset]])
}

// Only the two organization dashboards expose table data. Collect metadata
// before reading any rows. Never descend into forms, inputs or invoice bodies.
func grantRows<Element: Equatable>(
    _ area: Element, site: UsageSite, account: String,
    field: (Element,String) -> String?, list: (Element,String) throws -> [Element]?
) throws -> (panel: Element, rows: [[String]]) {
    try check(site.grants && field(area,"AXRole") == "AXWebArea")
    let openAI = site == .openai
    let headings = openAI ? ["Received","State","Balance","Expires"]
                          : ["Name","Remaining balance","Applies to","Expires on","Date granted"]
    var budget = 2400
    func items(_ node: Element, _ key: String = "AXChildren") throws -> [Element] {
        try check(field(node,"AXBusy") == nil)
        let all = try list(node,key).unwrap()
        budget -= all.count
        try check(budget >= 0 && all.count <= 512)
        return all
    }
    func count(_ node: Element, _ key: String, _ expected: Int) throws {
        if let value = field(node,key) { try check(value == String(expected)) }
    }
    func verifyCell(_ cell: Element, _ row: Int, _ column: Int) throws {
        try check(field(cell,"AXRole") == "AXCell")
        try count(cell,"AXRowIndexRange",row)
        try count(cell,"AXColumnIndexRange",column)
        try count(cell,"AXARIAColumnIndex",column+1)
    }
    func matches(_ value: String, _ pattern: String) -> Bool {
        value.range(of:pattern,options:.regularExpression) != nil
    }
    var accounts = 0, tables = [Element]()
    var pending = try items(area)
    while let node = pending.popLast() {
        let role = try field(node,"AXRole").unwrap()
        let kind = role == "AXGroup" ? field(node,"AXSubrole") ?? role : role
        switch kind {
        case "AXApplicationDialog","AXApplicationAlertDialog","AXDialog","AXSheet":
            throw PanelError.unavailable
        case "AXTable":
            tables.append(node)
            try check(tables.count <= 8)
            continue
        case "AXLandmarkForm","AXTextField","AXTextArea","AXWebArea":
            continue
        default: break
        }
        let control = ["AXButton","AXPopUpButton","AXLink","AXComboBox"].contains(role)
        if control || ["AXLandmarkNavigation","AXLandmarkRegion","AXToolbar"].contains(kind) {
            let title = field(node,"AXTitle") ?? "", description = field(node,"AXDescription") ?? ""
            if role == "AXPopUpButton" && title.utf8.elementsEqual(account.utf8) {
                try check(description.isEmpty || description == title)
                accounts += 1
            } else {
                for name in [title,description] where !name.isEmpty {
                    try check(name.utf8.count <= 1024 && !matches(name.lowercased(),
                        #"\b(?:pagination|filters?|filtered|(?:next|previous|prev|first|last) page|page [0-9]+|rows per page|(?:show|load|view) more)\b|^(?:next|previous|prev)$"#))
                }
            }
            if control { continue }
        }
        if ["AXGroup","AXScrollArea","AXList","AXSplitGroup","AXTabGroup","AXToolbar"].contains(role)
            || ["AXLandmarkMain","AXLandmarkRegion","AXLandmarkNavigation","AXLandmarkBanner"].contains(kind) {
            pending.append(contentsOf:try items(node))
        }
    }
    try check(accounts == 1)

    func value(_ node: Element) throws -> String {
        try check(field(node,"AXRole") == "AXStaticText" && field(node,"AXBusy") == nil)
        let raw = try field(node,"AXValue").unwrap()
        try check(raw.utf8.count <= 1024 && !matches(raw,#"\p{C}"#))
        return raw.split(whereSeparator:{ $0.isWhitespace }).joined(separator:" ")
    }
    var candidates = [(Element,[Element])]()
    for table in tables {
        let rows = try items(table,"AXRows")
        guard let header = rows.first, field(header,"AXRole") == "AXRow" else { continue }
        let cells = try items(header)
        guard cells.count == headings.count, field(cells[0],"AXRole") == "AXCell",
              let start = try items(cells[0]).first, field(start,"AXRole") == "AXStaticText",
              try value(start) == headings[0] else { continue }
        // A matching first column with a changed layout is ambiguous.
        for (index,cell) in cells.enumerated() {
            try verifyCell(cell,0,index)
            var leaves = try items(cell)
            if !openAI && index == 2 {
                let info = try leaves.popLast().unwrap()
                try check(field(info,"AXRole") == "AXPopUpButton" && field(info,"AXTitle") == "More info"
                          && field(info,"AXDescription") == "More info")
            }
            try check(try value(only(leaves)) == headings[index])
        }
        candidates.append((table,rows))
    }
    let (table,rows) = try only(candidates)
    try check((2...33).contains(rows.count))
    if let visible = try list(table,"AXVisibleRows") { try check(visible == rows) }
    for attr in ["AXRowCount","AXARIARowCount"] { try count(table,attr,rows.count) }
    for attr in ["AXColumnCount","AXARIAColumnCount"] { try count(table,attr,headings.count) }
    let date = #"\A(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) (?:0?[1-9]|[12][0-9]|3[01]), [0-9]{4}(?:, (?:0?[1-9]|1[0-2]):[0-5][0-9] [AP]M [A-Z]{2,6})?\z"#
    func cents(_ amount: String) throws -> Int64 {
        try check(matches(amount,#"\A\$(?:0|[1-9][0-9]{0,9}|[1-9][0-9]{0,2}(?:,[0-9]{3}){1,3})(?:\.[0-9]{2})?\z"#))
        let digits = try Int64(amount.filter { $0.isNumber }).unwrap()
        return amount.contains(".") ? digits : digits * 100
    }
    var result = [[String]](), deadlines = Set<[String]>()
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
            let leaves = try items(cell).map(value)
            let label: String
            if j == (openAI ? 2 : 1) {
                // Chrome can split "$x of $y" into four leaves, one blank.
                try check((1...4).contains(leaves.count))
                label = leaves.filter{!$0.isEmpty}.joined(separator:" ")
                let amounts = label.components(separatedBy:openAI ? " / " : " of ")
                try check(amounts.count == 2)
                let left = try cents(amounts[0]), total = try cents(amounts[1])
                try check(total > 0 && left <= total)
            } else {
                label = try only(leaves)
            }
            try check((1...256).contains(label.count) && !matches(label.lowercased(),#"…|\.{3}|\Aloading\z"#))
            data.append(label)
        }
        try check(!result.contains(data) && matches(data[openAI ? 0 : 4],date))
        if openAI { try check(["Active","Inactive","Expired"].contains(data[1])) }
        if openAI && data[1] != "Active" {
            try check(data[3] == "-" || matches(data[3],date))
        } else {
            try check(matches(data[3],date) && deadlines.insert([openAI ? "credit" : data[0],data[3]]).inserted)
        }
        result.append(data)
    }
    // dashboard.grants owns exact scope, calendar, expiry and positive-credit
    // checks. Preserve inactive and exhausted rows in the complete table.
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

    func reloadScript(dedicated: Bool = false) throws -> String {
        try check(!loading)
        return """
        tell application id "com.google.Chrome"
            if not running then return false
            with timeout of 2 seconds
                considering case, diacriticals, hyphens, punctuation and white space
                    set w to window id \(window)
                    if mode of w is not "normal" or not visible of w or minimized of w then return false
                    \(dedicated || site != .claude ? "if (count of tabs of w) is not 1 then return false" : "")
                    if (id of active tab of w as text) is not "\(tab)" then return false
                    reload (first tab of window id \(window) whose id is "\(tab)" and URL is "\(url)" and loading is false)
                    return true
                end considering
            end timeout
        end tell
        """
    }

    func raiseScript() throws -> String {
        try check(!loading)
        return """
        tell application id "com.google.Chrome"
            if not running then return false
            with timeout of 2 seconds
                considering case, diacriticals, hyphens, punctuation and white space
                    set w to window id \(window)
                    if mode of w is not "normal" or not visible of w or minimized of w then return false
                    if (count of tabs of w) is not 1 then return false
                    set t to active tab of w
                    if (id of t as text) is not "\(tab)" or URL of t is not "\(url)" or loading of t then return false
                    set index of w to 1
                    return true
                end considering
            end timeout
        end tell
        """
    }
}

extension UsageSite {
    var findUsageTab: String { """
        tell application id "com.google.Chrome"
            if not running then return {}
            with timeout of 2 seconds
                if (count of windows) > 32 then return {}
                set found to {}
                considering case, diacriticals, hyphens, punctuation and white space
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
                end considering
                if (count of found) is 0 then return {"absent"}
                return found
            end timeout
        end tell
        """ }

    // Only --open --reload can request this, after a successful empty lookup.
    // Navigate the one blank tab returned by Chrome, never a user's front tab.
    var createUsageWindow: String { """
        tell application id "com.google.Chrome"
            if not running then return {}
            with timeout of 3 seconds
                considering case, diacriticals, hyphens, punctuation and white space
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
                end considering
            end timeout
        end tell
        """ }
}

struct ChromeUsage {
    let app: NSRunningApplication
    let site: UsageSite
    let allowOpen: Bool
    var dedicated: Bool { allowOpen || site != .claude }

    init(site: UsageSite, allowOpen: Bool) throws {
        self.site = site
        self.allowOpen = allowOpen
        try check(AXIsProcessTrusted())
        app = try only(NSRunningApplication.runningApplications(withBundleIdentifier: "com.google.Chrome"))
        let target = NSAppleEventDescriptor(processIdentifier: app.processIdentifier)
        // A refresh may run unattended. Never prompt for a new permission.
        try check(AEDeterminePermissionToAutomateTarget(target.aeDesc, typeWildCard, typeWildCard, false) == noErr)
    }

    func execute(_ source: String) throws -> NSAppleEventDescriptor {
        try check(!app.isTerminated)
        let script = try NSAppleScript(source:source).unwrap()
        var error: NSDictionary?
        let result = script.executeAndReturnError(&error)
        try check(error == nil && !app.isTerminated)
        return result
    }

    func lookup() throws -> UsageTab? {
        let result = try execute(site.findUsageTab)
        if result.numberOfItems == 1, result.atIndex(1)?.stringValue == "absent" { return nil }
        guard result.numberOfItems == 5, let window = result.atIndex(1)?.stringValue,
              let tab = result.atIndex(2)?.stringValue, let url = result.atIndex(3)?.stringValue,
              let loading = result.atIndex(4)?.booleanValue else { throw PanelError.unavailable }
        try check(!dedicated || result.atIndex(5)?.int32Value == 1)
        return try UsageTab(window:window, tab:tab, url:url, loading:loading, site:site)
    }

    func selected() throws -> UsageTab { try lookup().unwrap() }

    func openMissing() throws -> UsageTab {
        try check(allowOpen)
        try check(try !areas(site).contains {
            guard let url = attr($0,"AXURL") as? URL else { return false }
            return site.urls.contains(url.absoluteString)
        })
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
            try check(app.activate(options:[]))
            RunLoop.current.run(until:Date(timeIntervalSinceNow:0.45))
        }
        try check(app.isActive)
        try check(try selected() == tab)
        try check(try execute(tab.raiseScript()).booleanValue)
        for _ in 0..<10 {
            RunLoop.current.run(until:Date(timeIntervalSinceNow:0.25))
            try check(app.isActive)
            try check(try selected() == tab)
            if site != .claude {
                if try areas(site).count == 1 { return }
            } else if (try? usage(at:tab.url)) != nil { return }
        }
        throw PanelError.unavailable
    }
}

func opened<Reading>(
    target: UsageTab, lookup: () throws -> UsageTab?,
    read: (String) -> Reading?, pause: () -> Void
) throws -> Reading {
    for _ in 0..<40 {
        pause()
        guard let current = try lookup() else { continue }
        try check(current.window == target.window && current.tab == target.tab && current.site == target.site)
        if !current.loading, let result = read(current.url) {
            try check(try lookup() == current)
            return result
        }
    }
    throw PanelError.unavailable
}

// Old controls can remain readable for a short time after reload. Reopening
// a dialog in the old document is insufficient evidence of a page refresh.
struct RenderedUsage<Element: Equatable>: Equatable {
    let area: Element
    let panel: Element

    func replaces(_ previous: Self) -> Bool {
        area != previous.area && panel != previous.panel
    }
}

func refreshed<Element: Equatable, Reading>(
    selected: () throws -> UsageTab,
    prior: (String) throws -> RenderedUsage<Element>,
    reload: (UsageTab) throws -> Bool,
    read: (String) -> (RenderedUsage<Element>, Reading)?,
    pause: () -> Bool
) throws -> Reading {
    let tab = try selected()
    try check(!tab.loading)
    let previous = try prior(tab.url)
    try check(try selected() == tab)
    try check(try reload(tab))
    for _ in 0..<64 {
        let current = try selected()
        try check(tab.matches(current))
        if !current.loading, let (panel, result) = read(tab.url), panel.replaces(previous) {
            try check(try selected() == tab)
            return result
        }
        if !pause() { break }
    }
    throw PanelError.unavailable
}

// A fresh document can still be hydrating. Require two complete matching
// readings from the same document, region or table, account and browser tab.
func confirmedPanel<Element: Equatable>(
    tab: UsageTab, first: (RenderedUsage<Element>, Data),
    selected: () throws -> UsageTab, read: () throws -> (RenderedUsage<Element>, Data),
    pause: () -> Void
) throws -> Data {
    try check(tab.site != .claude && !tab.loading)
    try check(try selected() == tab)
    pause()
    try check(try selected() == tab)
    let second = try read()
    try check(try selected() == tab)
    try check(first.0 == second.0 && first.1 == second.1)
    return first.1
}

typealias Render = RenderedUsage<AXUIElement>
func panelData(_ rows: [[String]]) throws -> Data {
    let data = try JSONSerialization.data(withJSONObject:rows,options:.withoutEscapingSlashes)
    try check(data.count <= 8192)
    return data
}

// AX cell ranges are zero-based. If supplied, the cell must occupy just
// one slot. Never accept a number in place of a visible string or title.
func grantField(_ raw: CFTypeRef?, _ key: String) -> String? {
    guard let raw else { return nil }
    switch key {
    case "AXBusy": return (raw as? Bool) == false ? nil : "busy"
    case "AXRowIndexRange","AXColumnIndexRange":
        var range = CFRange()
        guard CFGetTypeID(raw) == AXValueGetTypeID(),
              AXValueGetValue(raw as! AXValue,.cfRange,&range), range.length == 1
        else { return "invalid" }
        return String(range.location)
    case "AXTitle","AXDescription","AXRole","AXSubrole","AXValue": return raw as? String
    default: return (raw as? NSNumber)?.stringValue ?? raw as? String ?? "invalid"
    }
}

private func accountReading(_ site: UsageSite, _ account: String) throws -> (Render, Data) {
    let area = try only(areas(site))
    try check(permitted(area,site:site))
    let view: (panel:AXUIElement,rows:[[String]])
    if site.grants {
        view = try grantRows(area,site:site,account:account,field:{ node, key in
            grantField(attr(node,key),key)
        }, list:{ node, key in
            guard let raw = attr(node,key) else { return nil }
            return try (raw as? [AXUIElement]).unwrap()
        })
    } else {
        try check(site == .grok)
        view = try grokRows(area, account:account,
            field:{ attr($0,$1) as? String }, descend:{ node in
                try check(attr(node,"AXBusy") as? Bool != true)
                return try children(node)
            })
    }
    try check(permitted(area,site:site))
    try check(try only(areas(site)) == area)
    return (Render(area:area,panel:view.panel),try panelData(view.rows))
}

func reloadUsage(focusIfNeeded: Bool = false, site: UsageSite = .claude, account: String? = nil) throws -> Data {
    try check((site == .claude) == (account == nil))
    let chrome = try ChromeUsage(site:site,allowOpen:focusIfNeeded)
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
    func capture(_ url: String) throws -> (Render,Data) {
        try check(site.urls.contains(url))
        if let account { return try accountReading(site,account) }
        let view = try View(at:url)
        return (Render(area:view.area,panel:view.panel),try JSONSerialization.data(withJSONObject:view.payload()))
    }
    let target: UsageTab
    let first: (Render,Data)
    if let found = try chrome.lookup() {
        target = found
        try check(!target.loading)
        if focusIfNeeded, try !areas(site).contains(where: {
            (attr($0,"AXURL") as? URL)?.absoluteString == target.url
        }) {
            try rememberApp()
            try chrome.bringForward(target)
        }
        let end = ProcessInfo.processInfo.systemUptime + 16
        first = try refreshed(selected:{
            let selected = try chrome.selected()
            try check(target.matches(selected))
            return selected
        }, prior:{ url in
            if let account { return try accountReading(site,account).0 }
            let old = try usage(at:url)
            return Render(area:old.area,panel:old.panel)
        }, reload:{ tab in
            try chrome.execute(tab.reloadScript(dedicated:chrome.dedicated)).booleanValue
        }, read:{ url in
            guard let sample = try? capture(url) else { return nil }
            return (sample.0,sample)
        }, pause:{
            guard ProcessInfo.processInfo.systemUptime < end else { return false }
            Thread.sleep(forTimeInterval:0.25)
            return true
        })
    } else {
        try check(focusIfNeeded)
        try rememberApp()
        target = try chrome.openMissing()
        // The new tab navigated from a blank document. Claude may normalize
        // its URL. Both tab and window IDs must survive the first navigation.
        first = try opened(target:target,lookup:chrome.lookup,read:{ try? capture($0) },pause:{
            RunLoop.current.run(until:Date(timeIntervalSinceNow:0.3))
        })
    }
    if site != .claude {
        let tab = try chrome.selected()
        try check(target.matches(tab))
        return try confirmedPanel(tab:tab,first:first,selected:chrome.selected,
            read:{ try capture(tab.url) }, pause:{ Thread.sleep(forTimeInterval:0.35) })
    }
    return first.1
}

func openUsage() throws {
    try check(AXIsProcessTrusted())
    let url=URL(string:"https://claude.ai/settings/usage")!
    let browser=try NSWorkspace.shared.urlForApplication(withBundleIdentifier:"com.google.Chrome").unwrap()
    let config=NSWorkspace.OpenConfiguration()
    config.activates=false
    NSWorkspace.shared.open([url],withApplicationAt:browser,configuration:config)
    for _ in 0..<30 {
        RunLoop.current.run(until:Date(timeIntervalSinceNow:0.4))
        if (try? View()) != nil {return}
    }
    throw PanelError.unavailable
}
extension Optional {
    func unwrap() throws -> Wrapped {
        guard let value=self else {throw PanelError.unavailable}
        return value
    }
}
func press(_ b: AXUIElement, _ area: AXUIElement) throws {
    try check(permitted(area) && role(b)=="AXButton" && attr(b,"AXEnabled") as? Bool==true)
    try check(AXUIElementPerformAction(b,kAXPressAction as CFString) == .success)
}

// The banner, generic button, and all credit controls are ineligible. The
// only first action is the exact weekly item inside the Limit resets group.
// If confirmation changes, leave the reserved intent for human inspection.
func redeem(_ view: View, deadline: Int, remaining: Int) throws {
    let epoch=Int(Date().timeIntervalSince1970)
    try check(deadline>epoch+10 && deadline-epoch<=100*86400 && (0..<10000).contains(remaining))
    try check(remaining==0 || deadline-epoch<=1800)
    let formatter=DateFormatter()
    formatter.locale=Locale(identifier:"en_US_POSIX")
    formatter.timeZone=TimeZone.current
    formatter.dateFormat="MMM d, h:mm a z"
    let expected=formatter.string(from:Date(timeIntervalSince1970:TimeInterval(deadline))).split(whereSeparator:{$0.isWhitespace}).joined(separator:" ")
    try check(view.expiration==expected && (view.deadline.isEmpty || view.deadline==expected))
    let weekly=try only(view.rows.filter{$0[0]=="This week"})
    try check(weekly[1].hasSuffix("% used"))
    guard let percent=Double(weekly[1].dropLast(6)) else {throw PanelError.unavailable}
    try check(percent.isFinite && percent>=0 && percent<=100 && abs(percent*100-Double(10000-remaining))<0.001)
    let dialogs=try descendants(view.area,findDialogs:true)
    try check(dialogs.count==1 && CFEqual(dialogs[0],view.panel))
    let button=try only(view.buttons)
    try press(button,view.area)
    for _ in 0..<20 {
        Thread.sleep(forTimeInterval:0.2)
        try check(permitted(view.area))
        let next=try descendants(view.area,findDialogs:true).filter{!CFEqual($0,view.panel)}
        if next.isEmpty {continue}
        let modal=try only(next)
        let items=try descendants(modal)
        let prose=items.filter{["AXStaticText","AXHeading"].contains(role($0))}
            .flatMap{[text($0,"AXValue"),text($0,"AXTitle"),text($0,"AXDescription")]}
            .joined(separator:" ").lowercased()
        try check(prose.contains("weekly") && prose.contains("reset") && prose.count<1500)
        try check(!["$","buy","upgrade","charge","pay","purchase","billing","subscribe","add credits","enable"].contains(where:{prose.contains($0)}))
        try check(!items.contains{["AXCheckBox","AXTextField","AXLink","AXRadioButton","AXComboBox"].contains(role($0))})
        let controls=items.filter{role($0)=="AXButton"}
        try check(controls.allSatisfy{named($0,"Reset for free") || named($0,"Cancel") || named($0,"Close")})
        let confirm=try only(controls.filter{named($0,"Reset for free")})
        try check(Int(Date().timeIntervalSince1970)<deadline && CFEqual(try parentArea(confirm),view.area))
        try press(confirm,view.area)
        return
    }
    throw PanelError.unavailable
}
func parentArea(_ n: AXUIElement) throws -> AXUIElement {
    var p=n
    for _ in 0..<40 {
        p=try parent(p)
        if role(p)=="AXWebArea" {return p}
    }
    throw PanelError.unavailable
}

enum PanelAction: Equatable {
    case read, open, reload, focusAndReload, grok(open: Bool), grant(UsageSite, open: Bool)
    case redeemFree(deadline: Int, remaining: Int)

    init(_ arguments: [String]) throws {
        if arguments.isEmpty { self = .read }
        else if arguments == ["--open"] { self = .open }
        else if arguments == ["--reload"] { self = .reload }
        else if arguments == ["--open","--reload"] { self = .focusAndReload }
        else if arguments == ["--grok","--reload"] { self = .grok(open:false) }
        else if arguments == ["--grok","--open","--reload"] { self = .grok(open:true) }
        else if arguments.count >= 3, arguments[0] == "--grant",
                let site = UsageSite(rawValue:arguments[1]), site.grants,
                [["--reload"], ["--open","--reload"]].contains(Array(arguments.dropFirst(2))) {
            self = .grant(site,open:arguments.count == 4)
        } else if arguments.count == 3, arguments[0] == "--redeem-free",
                let deadline = Int(arguments[1]), let remaining = Int(arguments[2]) {
            self = .redeemFree(deadline:deadline, remaining:remaining)
        } else { throw PanelError.unavailable }
    }
}

#if !SPOOL_RELOAD_TEST
do {
    let action = try PanelAction(Array(CommandLine.arguments.dropFirst()))
    switch action {
    case let .redeemFree(deadline,remaining):
        try redeem(View(),deadline:deadline,remaining:remaining)
        print("submitted")
    case .read, .open:
        if action == .open, (try? usage()) == nil { try openUsage() }
        let view = try View()
        FileHandle.standardOutput.write(try JSONSerialization.data(withJSONObject:view.payload()))
    case .reload, .focusAndReload:
        FileHandle.standardOutput.write(try reloadUsage(focusIfNeeded:action == .focusAndReload))
    case let .grok(open):
        FileHandle.standardOutput.write(try reloadUsage(focusIfNeeded:open,site:.grok,account:readPanelAccount()))
    case let .grant(site,open):
        FileHandle.standardOutput.write(try reloadUsage(focusIfNeeded:open,site:site,account:readPanelAccount()))
    }
} catch {
    let site = ["--grok":"Grok", "--grant":"organization grant"][CommandLine.arguments.dropFirst().first ?? ""] ?? "Claude"
    FileHandle.standardError.write(Data("No unique \(site) Usage panel.\n".utf8))
    exit(1)
}
#endif
