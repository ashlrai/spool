"""Synthetic Chrome tabs and Accessibility roles for usage and organization grants."""

import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from zoneinfo import ZoneInfo

import together


SOURCE = Path(__file__).with_name("claude_panel.swift").read_text(encoding="utf-8")

FIXTURE = r"""
#if !SPOOL_RELOAD_TEST
#error("Native entry point must stay disabled")
#endif

let findUsageTab = UsageSite.claude.findUsageTab
let createUsageWindow = UsageSite.claude.createUsageWindow
let route = "https://claude.ai/new#settings/usage"
let direct = "https://claude.ai/settings/usage"
func fixture(_ window: String = "21", _ tab: String = "31", _ url: String = route,
             _ loading: Bool = false) throws -> UsageTab {
    try UsageTab(window:window, tab:tab, url:url, loading:loading)
}
let tab = try fixture()
let busy = try fixture("21","31",route,true)
let others = try [fixture("22"),fixture("21","32"),fixture("21","31",direct)]
for unsafe in ["0","01","-1","2147483648","1.0","+2","", "1 as text", "1\nquit"] {
    precondition((try? fixture(unsafe)) == nil)
    precondition((try? fixture("21",unsafe)) == nil)
}
for unsafe in ["https://claude.ai/new","https://claude.ai/chat/123","http://claude.ai/settings/usage",
               "https://claude.ai.example/settings/usage","https://CLAUDE.ai/settings/usage",
               route + "?other", direct + "#", direct + "/", direct + "\n", " " + route] {
    precondition((try? fixture("21","31",unsafe)) == nil)
}
precondition((try? busy.reloadScript()) == nil && (try? busy.raiseScript()) == nil)
let plain = try tab.reloadScript()
let dedicated = try tab.reloadScript(dedicated:true)
let raise = try tab.raiseScript()
for script in [findUsageTab, plain, dedicated, raise] {
    for forbidden in ["javascript", "keystroke", "make new", "set url", "open location",
                      "reset for free", "/chat/", "activate", "close window"] {
        precondition(!script.lowercased().contains(forbidden))
    }
}
precondition(findUsageTab.contains("if (count of found) is not 0 then return {}"))
precondition(findUsageTab.contains("if (count of found) is 0 then return {\"absent\"}"))
precondition(createUsageWindow.contains("if (id of w) is in existing then return {}"))
precondition(createUsageWindow.contains("if URL of t is not in"))
precondition(createUsageWindow.contains("set URL of tab id newID of w to \"\(direct)\""))
precondition(!createUsageWindow.contains("front window"))
precondition(plain.contains("reload (first tab of window id 21 whose id is \"31\" and URL is \"\(route)\" and loading is false)"))
precondition(!plain.contains("set index") && !dedicated.contains("set index"))
precondition(!raise.contains("reload") && raise.contains("set index of w to 1"))
precondition([raise,dedicated].allSatisfy { $0.contains("(count of tabs of w) is not 1") })

precondition((try? PanelAction([])) == .read)
precondition((try? PanelAction(["--open"])) == .open)
precondition((try? PanelAction(["--reload"])) == .reload)
precondition((try? PanelAction(["--open","--reload"])) == .focusAndReload)
precondition((try? PanelAction(["--redeem-free","15","5"])) == .redeemFree(deadline:15,remaining:5))
for flags in [["--reload","--open"],["--reload","--reload"],["--reload","--redeem-free","1","2"],
              ["--open","--reload","--redeem-free"],["--redeem-free","1","--reload"],["--reload",route]] {
    precondition((try? PanelAction(flags)) == nil)
}

typealias Screen = RenderedUsage<Int>
let old = Screen(area:1,panel:2)
let fresh = Screen(area:3,panel:4)

func simulate(_ timeline: [UsageTab], _ pages: [Screen?] = [], previous: Screen? = old,
              accepted: Bool = true, attempts: Int = 1, expected: Int? = nil) {
    var index = 0, reads = 0, calls = 0
    let result: Int? = try? refreshed(selected:{
        guard index < timeline.count else { throw PanelError.unavailable }
        defer { index += 1 }
        return timeline[index]
    }, prior:{ url in
        precondition(url == route)
        return try previous.unwrap()
    }, reload:{ target in
        precondition(target == tab)
        calls += 1
        return accepted
    }, read:{ url in
        precondition(url == route && reads < pages.count)
        defer { reads += 1 }
        return pages[reads].map { ($0,reads) }
    }, pause:{ index < timeline.count })
    precondition(calls == attempts && result == expected && reads == pages.count)
}
simulate([tab,tab,busy,tab,tab],[fresh],expected:0)
simulate([tab,tab,tab,tab,tab,tab],[nil,old,fresh],expected:2)
simulate([busy],attempts:0)
simulate([tab],previous:nil,attempts:0)
simulate([tab,tab],accepted:false)
simulate([tab,tab,busy,busy])
simulate([tab,tab,busy,tab],[old])
simulate([tab,tab,tab],[Screen(area:1,panel:4)])
simulate([tab,tab,tab],[Screen(area:3,panel:2)])
simulate([tab,tab,tab,tab],[nil,nil])
for changed in others {
    simulate([tab,changed],attempts:0)
    simulate([tab,tab,changed])
    simulate([tab,tab,tab,changed],[fresh])
}
simulate([tab,busy],attempts:0)
simulate([tab,tab,tab,busy],[fresh])
simulate([tab,tab] + Array(repeating:busy,count:64) + [tab,tab])

func opening(_ timeline: [UsageTab?], reads: Int, success: Bool) {
    var offset = 0, samples = 0
    let value: Bool? = try? opened(target:others[2], lookup:{
        defer { offset += 1 }
        return offset < timeline.count ? timeline[offset] : nil
    }, read:{ _ in samples += 1; return true }, pause:{})
    precondition(samples == reads && (value == true) == success)
}
opening([nil,busy,tab,tab],reads:1,success:true)
opening([others[2],others[2]],reads:1,success:true)
opening([others[0]],reads:0,success:false)
opening([others[1]],reads:0,success:false)
opening([tab,busy],reads:1,success:false)
opening([tab,others[0]],reads:1,success:false)
opening([],reads:0,success:false)
print("ok")
"""


GROK_FIXTURE = r"""
#if !SPOOL_RELOAD_TEST
#error("Native entry point must stay disabled")
#endif

let action = try PanelAction(Array(CommandLine.arguments.dropFirst()))
precondition(action == .grok(open:false))
let label = try readPanelAccount()
precondition(label == "Example Plan")
func account(_ text: String) -> String? { try? panelAccount(Data(text.utf8)) }
precondition(account(#"{"account":"Example Plan"}"#) == label)
precondition(account(#" { "account" : "Demo \"α\"" } "#) == "Demo \"α\"")
for invalid in [
    "", "{}", #"{"account":""}"#, #"{"account":"  "}"#, #"{"account":"bad  label"}"#,
    #"{"account":"bad\tlabel"}"#, #"{"account":"Example Plan","account":"Other"}"#,
    #"{"account":"Example Plan","other":1}"#, #"{"account":"Example Plan"} {}"#,
    #"{"account":"Example Plan",}"#, #"{"account":true}"#, #"["Example Plan"]"#,
    #"{"account":""# + String(repeating:"a",count:129) + #""}"#,
    String(repeating:" ",count:2048) + #"{"account":"Example Plan"}"#
] { precondition(account(invalid) == nil) }
precondition((try? panelAccount(Data([0xff]))) == nil)

precondition((try? PanelAction(["--grok","--reload"])) == .grok(open:false))
precondition((try? PanelAction(["--grok","--open","--reload"])) == .grok(open:true))
for bad in [["--grok"],["--grok","--open"],["--grok","--reload","--open"],["--open","--grok","--reload"],
            ["--grok","--reload",label],["--grok","--redeem-free","100","0"],["--grok","--reload","--reload"]] {
    precondition((try? PanelAction(bad)) == nil)
}
let url = "https://grok.com/dashboard/usage"
func makeTab(_ url: String, tab: String = "37", loading: Bool = false) throws -> UsageTab {
    try UsageTab(window:"22",tab:tab,url:url,loading:loading,site:.grok)
}
let target = try makeTab(url)
let busy = try makeTab(url,loading:true)
let other = try makeTab(url,tab:"38")
let claude = try UsageTab(window:"22",tab:"37",url:UsageSite.claude.urls[0],loading:false)
precondition((try? UsageTab(window:"22",tab:"37",url:url,loading:false)) == nil)
for wrong in UsageSite.claude.urls + [url+"/",url+"#a",url+"?x",url+"\n","https://grok.com/",
                                       "https://grok.com.example/dashboard/usage","http://grok.com/dashboard/usage"] {
    precondition((try? makeTab(wrong)) == nil)
}
let find = UsageSite.grok.findUsageTab
let create = UsageSite.grok.createUsageWindow
let reload = try target.reloadScript()
precondition(find.contains("if address is \"\(url)\" then"))
precondition(find.contains("if not visible of w or minimized of w then return {}"))
precondition(create.contains("set URL of tab id newID of w to \"\(url)\""))
precondition(reload.contains("if (count of tabs of w) is not 1 then return false"))
precondition(reload.contains("id is \"37\" and URL is \"\(url)\" and loading is false"))
for script in [find,create,reload,try target.raiseScript()] {
    for phrase in ["claude.ai",label,"javascript","keystroke","click","press","redeem","/chat"] {
        precondition(!script.contains(phrase))
    }
}
for script in [find,reload] {
    for phrase in ["set index","set URL","make new","activate"] { precondition(!script.contains(phrase)) }
}
let wrongOpen: Bool? = try? opened(target:target,lookup:{ claude },read:{ _ in true },pause:{})
precondition(wrongOpen == nil)

final class Node {
    var fields: [String:String]
    var items: [Node]
    init(_ role: String, _ kind: String = "", _ items: [Node] = []) {
        self.fields = ["AXRole":role,"AXSubrole":kind]
        self.items = items
    }
    func field(_ key: String) -> String? {
        if fields[key] == "PRIVATE" { fatalError("Inspected an unrelated field") }
        return fields[key]
    }
}
let week = "Weekly included usage"
let button = Node("AXPopUpButton")
button.fields["AXTitle"] = label
let nav = Node("AXGroup","AXLandmarkNavigation",[button])
let bar = Node("AXLevelIndicator","AXMeter")
bar.fields["AXDescription"] = week
bar.fields["AXValue"] = "1% used"
bar.fields["AXValueDescription"] = "1% used"
let reset = Node("AXStaticText")
let line = "Resets Dec 28, 2026 (UTC)"
reset.fields["AXValue"] = line
let panel = Node("AXGroup","AXLandmarkRegion",[bar,reset])
panel.fields["AXDescription"] = week
let main = Node("AXGroup","AXLandmarkMain",[panel])
let editor = Node("AXTextField","",[nav,panel])
editor.fields["AXValue"] = "PRIVATE"
let credits = Node("AXGroup","AXLandmarkRegion",[Node("AXLevelIndicator","AXMeter"), Node("AXStaticText")])
credits.fields["AXTitle"] = "API credits"
credits.items.forEach { $0.fields["AXValue"] = "PRIVATE" }
let unrelated = Node("AXButton")
unrelated.fields["AXTitle"] = "PRIVATE"
let area = Node("AXWebArea","",[nav,main,credits,editor,unrelated])
func result(_ expected: String = label) -> [[String]]? {
    try? grokRows(area,account:expected,field:{ $0.field($1) },descend:{
        precondition($0 !== editor)
        return $0.items
    }).rows
}
let captured = try result().unwrap()
let expected = [["weekly","1% used",line]]
precondition(captured == expected)
precondition(result() == expected && result("Other") == nil)
button.fields["AXRole"] = "AXButton"
nav.fields["AXRole"] = "AXLandmarkNavigation"
panel.fields["AXRole"] = "AXLandmarkRegion"
precondition(result() == expected)

func invalid(_ node: Node, _ field: String, _ values: [String?]) {
    let old = node.fields[field]
    for value in values {
        node.fields[field] = value
        precondition(result() == nil)
    }
    node.fields[field] = old
}
invalid(button,"AXRole",["AXLink","AXTextField"])
invalid(button,"AXTitle",[nil,"example plan","Example Plan extra"])
invalid(nav,"AXRole",["AXScrollArea"])
invalid(panel,"AXRole",["AXScrollArea"])
invalid(panel,"AXDescription",["API usage",nil])
invalid(bar,"AXRole",["AXProgressIndicator","AXSlider"])
invalid(bar,"AXSubrole",["AXProgressIndicator",nil])
invalid(bar,"AXDescription",["Used",nil])
invalid(bar,"AXValue",["1","2% used",nil])
invalid(bar,"AXValueDescription",["1","2% used",nil])
invalid(reset,"AXValue",["Resets today",line+" extra","Resets Dec 28, 2026 (PT)",
                         "Resets Dec 0, 2026 (UTC)","Resets Xxx 2, 2026 (UTC)",nil])
for (parent,node) in [(nav,button),(main,panel),(panel,bar),(panel,reset),(panel,credits),
                      (area,Node("AXGroup","AXApplicationDialog")),(area,Node("AXWebArea"))] {
    parent.items.append(node)
    precondition(result() == nil)
    parent.items.removeLast()
}
for value in ["01% used","1.0% used","-1% used","101% used","100% left","10% used\n"," 1% used"] {
    bar.fields["AXValue"] = value
    bar.fields["AXValueDescription"] = value
    precondition(result() == nil)
}
for value in ["0% used","29% used","100% used"] {
    bar.fields["AXValue"] = value
    bar.fields["AXValueDescription"] = value
    precondition(result() == [["weekly",value,line]])
}
area.items.append(Node("AXGroup","",Array(repeating:unrelated,count:513)))
precondition(result() == nil)

typealias Screen = RenderedUsage<Int>
let fresh = Screen(area:1,panel:2)
let data = try JSONSerialization.data(withJSONObject:captured)
func confirmation(_ timeline: [UsageTab], screen: Screen = fresh, rows: Data = data) -> Data? {
    var offset = 0
    return try? confirmedPanel(tab:target,first:(fresh,data),selected:{
        defer { offset += 1 }
        return timeline[offset]
    },read:{ (screen,rows) },pause:{})
}
let stable = [target,target,target]
precondition(confirmation(stable) == data)
precondition(confirmation(stable,rows:Data()) == nil)
precondition(confirmation(stable,screen:Screen(area:3,panel:2)) == nil)
precondition(confirmation(stable,screen:Screen(area:1,panel:3)) == nil)
for changed in [other,busy,claude] {
    for i in stable.indices {
        var race = stable
        race[i] = changed
        precondition(confirmation(race) == nil)
    }
}
FileHandle.standardOutput.write(data)
"""


GRANT_FIXTURE = r"""
#if !SPOOL_RELOAD_TEST
#error("Native entry point must stay disabled")
#endif

guard case let .grant(site,open) = try PanelAction(Array(CommandLine.arguments.dropFirst())) else {
    fatalError("Expected grant action")
}
let label = try readPanelAccount()
precondition(label == "Sample Org" && !open)
let openAI = site == .openai
let url = openAI ? "https://platform.openai.com/settings/organization/billing/credit-grants" :
                   "https://platform.claude.com/spending/billing"
let flags = ["--grant",site.rawValue]
precondition((try? PanelAction(flags+["--open","--reload"])) == .grant(site,open:true))
for bad in [flags,flags+["--open"],flags+["--reload",label],flags+["--reload","--open"],
            flags+["--redeem-free","100","0"],["--grant","grok","--reload"],
            ["--grant","claude","--reload"],["--grant",url,"--reload"]] {
    precondition((try? PanelAction(bad)) == nil)
}
func make(_ address: String, _ id: String = "2") throws -> UsageTab {
    try UsageTab(window:"1",tab:id,url:address,loading:false,site:site)
}
let tab = try make(url)
let other = try make(url,"3")
for bad in [url+"/",url+"?a",url+"#x",url.replacingOccurrences(of:"https:",with:"http:"),
            UsageSite.claude.urls[0],UsageSite.grok.urls[0],(openAI ? UsageSite.anthropic : .openai).urls[0]] {
    precondition((try? make(bad)) == nil)
}
let reload = try tab.reloadScript()
precondition(reload.contains("(count of tabs of w) is not 1"))
precondition(reload.contains("id is \"2\" and URL is \"\(url)\" and loading is false"))
for script in [reload,site.findUsageTab,site.createUsageWindow,try tab.raiseScript()] {
    for phrase in ["javascript","keystroke","click","press","redeem",label,"/chat"] {
        precondition(!script.contains(phrase))
    }
}
for script in [reload,site.findUsageTab] {
    for phrase in ["set index","set URL","make new","activate"] { precondition(!script.contains(phrase)) }
}

final class Node: Equatable {
    static func == (a: Node, b: Node) -> Bool { a === b }
    var fields: [String:String]
    var items: [Node]
    var visible: [Node]? = nil
    var unreadable = false
    init(_ role: String, _ items: [Node] = [], _ title: String = "") {
        self.fields = ["AXRole":role,"AXTitle":title]
        self.items = items
    }
    func field(_ key: String) -> String? {
        precondition(!unreadable || key == "AXRole", "Read unrelated content")
        precondition(key != "AXValue" || fields["AXRole"] == "AXStaticText")
        return fields[key]
    }
    func nodes(_ key: String) -> [Node]? {
        precondition(!unreadable, "Inspected payment or invoice details")
        if key == "AXVisibleRows" { return visible }
        precondition(key == (fields["AXRole"] == "AXTable" ? "AXRows" : "AXChildren"))
        return items
    }
}
func leaf(_ value: String) -> Node {
    let node = Node("AXStaticText")
    node.fields["AXValue"] = value
    return node
}
func row(_ fields: [String]) -> Node { Node("AXRow",fields.map{ Node("AXCell",[leaf($0)]) }) }
let headers = row(openAI ? ["Received","State","Balance","Expires"] :
                           ["Name","Remaining balance","Applies to","Expires on","Date granted"])
let info = Node("AXPopUpButton",[],"More info")
info.fields["AXDescription"] = "More info"
if !openAI { headers.items[2].items.append(info) }
let first = openAI ? ["Jan 1, 2030","Active","$12.35 / $30","Feb 1, 2030"] :
                     ["Trial","$12.35 of $30","API, Batch API","Feb 1, 2030","Jan 1, 2030"]
let prior = openAI ? ["Dec 1, 2029","Inactive","$0.00 / $1,000.00","-"] :
                     ["Trial","$0.00 of $1,000.00","API","Jan 15, 2030","Dec 1, 2029"]
let active = row(first), inactive = row(prior)
let money = active.items[openAI ? 2 : 1]
if !openAI { money.items = ["$12.35"," ","of","$30"].map(leaf) }
let table = Node("AXTable",[headers,active,inactive])
table.visible = table.items
let button = Node("AXPopUpButton",[],label)
button.fields["AXDescription"] = label
let invoice = Node("AXRow")
invoice.unreadable = true
let invoices = Node("AXTable",[row(["Invoice","Date","Cost","Status","Receipt"]),invoice])
let sensitive = [Node("AXTextField"),Node("AXTextArea"),Node("AXStaticText")]
sensitive.forEach { $0.unreadable = true }
let main = Node("AXGroup",[table,invoices] + sensitive)
main.fields["AXSubrole"] = "AXLandmarkMain"
let area = Node("AXWebArea",[main,button])
func capture(_ name: String = label) -> [[String]]? {
    try? grantRows(area,site:site,account:name,field:{ $0.field($1) },list:{ $0.nodes($1) }).rows
}
let expected = [first,prior]
precondition(capture() == expected && capture("Other") == nil)
button.fields["AXDescription"] = nil
precondition(capture() == expected)
func invalid(_ node: Node, _ key: String, _ values: [String?]) {
    let old = node.fields[key]
    for value in values {
        node.fields[key] = value
        precondition(capture() == nil)
    }
    node.fields[key] = old
}
invalid(button,"AXRole",["AXButton","AXLink"])
invalid(button,"AXTitle",[nil,"Sample","Sample Org ","SAMPLE ORG"])
invalid(button,"AXDescription",["Other"])
invalid(table,"AXRowCount",["2","14"])
invalid(table,"AXARIARowCount",["-1"])
invalid(table,"AXColumnCount",["15"])
invalid(active,"AXIndex",["2"])
invalid(active,"AXARIARowIndex",["6"])
invalid(active,"AXRole",["AXGroup"])
invalid(active.items[0],"AXRole",["AXButton"])
invalid(active.items[0],"AXRowIndexRange",["0","2"])
invalid(headers.items[1],"AXColumnIndexRange",["0","3"])
var single = CFRange(location:3,length:1), merged = CFRange(location:3,length:2)
precondition(grantField(AXValueCreate(.cfRange,&single),"AXColumnIndexRange") == "3")
precondition(grantField(AXValueCreate(.cfRange,&merged),"AXRowIndexRange") == "invalid")
precondition(grantField(NSNumber(value:3),"AXTitle") == nil)
invalid(active.items[0].items[0],"AXValue",["Loading…","...",String(repeating:"a",count:257),"Trial\u{200B}"])
invalid(active.items[3].items[0],"AXValue",["-","Feb 30…","tomorrow"])
invalid(headers.items[2].items[0],"AXValue",["Changed"])
if openAI {
    invalid(active.items[1].items[0],"AXValue",["Pending","active","Active…"])
    invalid(inactive.items[3].items[0],"AXValue",["Unknown","Loading"])
} else {
    invalid(info,"AXTitle",["Filters",nil])
    invalid(info,"AXDescription",["Filters",nil])
    invalid(info,"AXRole",["AXButton"])
}
for node in [main,table,active,money,money.items[0]] { invalid(node,"AXBusy",["busy"]) }
for extra in [table,button,Node("AXButton",[],"Next page"),Node("AXLink",[],"Show more"),
              Node("AXLandmarkNavigation",[],"Pagination"),Node("AXPopUpButton",[],"Filters"),
              Node("AXDialog")] {
    main.items.append(extra)
    precondition(capture() == nil)
    main.items.removeLast()
}
for extra in [Node("AXTextField"),Node("AXButton"),Node("AXProgressIndicator"),leaf("extra")] {
    active.items[0].items.append(extra)
    precondition(capture() == nil)
    active.items[0].items.removeLast()
}
let original = money.items
for bad in ["$31|$30","$0|$0","$2.3|$30","$2,00|$30","USD 1|$30","$12|$30|$40"] {
    money.items = [leaf(bad.replacingOccurrences(of:"|",with:openAI ? " / " : " of "))]
    precondition(capture() == nil)
}
money.items = original
table.visible = [headers,active]
precondition(capture() == nil)
table.visible = nil
let complete = table.items
table.items = [headers,inactive]
precondition(capture() == [prior])
for bad in [[headers], [headers,active,active], [headers,active,row(Array(prior.dropLast()))],
            [headers,active,row(first.enumerated().map{ i,s in i == (openAI ? 2 : 1) ? prior[i] : s })],
            [headers]+Array(repeating:active,count:33)] {
    table.items = bad
    precondition(capture() == nil)
}
table.items = complete
precondition(capture() == expected)
let result = try panelData(try capture().unwrap())
precondition((try? panelData([[String(repeating:"a",count:8192)]])) == nil)
let fresh = RenderedUsage(area:1,panel:2)
func accepted(_ selected: UsageTab, _ panel: Int, _ value: Data) -> Data? {
    try? confirmedPanel(tab:tab,first:(fresh,result),selected:{selected},
                        read:{ (RenderedUsage(area:1,panel:panel),value) },pause:{})
}
precondition(accepted(tab,2,result) == result)
precondition(accepted(tab,3,result) == nil && accepted(tab,2,Data()) == nil && accepted(other,2,result) == nil)
FileHandle.standardOutput.write(result)
"""


@unittest.skipUnless(sys.platform == "darwin", "macOS Swift fixture")
class ClaudePanel(unittest.TestCase):
    def run_fixture(self, code, *flags, data=b""):
        options = dict(cwd="/", env={"PATH": "/usr/bin:/bin"}, capture_output=True)
        if subprocess.run(["/usr/bin/xcode-select", "--print-path"], timeout=2, **options).returncode:
            self.skipTest("No selected Apple developer tools")
        swift = ["/usr/bin/swift", "-D", "SPOOL_RELOAD_TEST"]
        source = SOURCE + "\n" + code
        if flags:
            with tempfile.TemporaryDirectory() as tmp:
                script = Path(tmp) / "panel.swift"
                script.write_text(source, encoding="utf-8")
                result = subprocess.run([*swift, script, *flags], input=data, timeout=45, **options)
        else:
            result = subprocess.run([*swift, "-"], input=source.encode(), timeout=45, **options)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        return result.stdout

    def test_exact_reload_and_racing_tabs_without_chrome(self):
        self.assertEqual(self.run_fixture(FIXTURE), b"ok\n")

    def test_grok_only_matches_verified_weekly_usage_in_a_stable_tab(self):
        output = self.run_fixture(GROK_FIXTURE, "--grok", "--reload",
                                  data=b'{"account":"Example Plan"}')
        self.assertEqual(output, b'[["weekly","1% used","Resets Dec 28, 2026 (UTC)"]]')

    def test_complete_grants_are_normalized_by_the_existing_dashboard(self):
        dashboard = runpy.run_path(str(Path(__file__).with_name("dashboard.py")))
        jobs = []
        for provider in ("openai", "anthropic"):
            def one(copy, provider=provider):
                raw = copy.run_fixture(GRANT_FIXTURE, "--grant", provider, "--reload",
                                       data=b'{"account":"Sample Org"}')
                copy.assertNotIn(b"Sample Org", raw)
                rows = json.loads(raw)
                copy.assertEqual(len(rows), 2)
                name = "Trial" if provider == "anthropic" else None

                def observe(sample):
                    return dashboard["normalize"](provider, sample, ZoneInfo("UTC"), 1894310400,
                                                  ["credit=grant"], name, "Sample Org")

                reading = observe(rows)["windows"]["grant"]
                copy.assertEqual(reading["remaining_bps"], 4116)
                copy.assertEqual(reading["reset_at"], 1896134400)
                copy.assertEqual(len(reading["grant"]["depleted"]), int(provider == "anthropic"))
                with copy.assertRaises(ValueError):
                    observe(rows[1:])
            jobs.append(({"provider": provider}, one))
        together.cases(self, jobs)


def load_tests(loader, tests, pattern):
    return together.suite(tests)
