"""Synthetic Chrome tabs and Accessibility roles for usage and organization grants."""

import json
from pathlib import Path
import re
import runpy
import sys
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

precondition((try? PanelAction(["--reload"])) == .reload)
precondition((try? PanelAction(["--open","--reload"])) == .focusAndReload)
precondition((try? PanelAction(["--behind","--reload"])) == .reloadBehind)
precondition((try? PanelAction(["--redeem-free","15","5"])) == .redeemFree(deadline:15,remaining:5))
for flags in [[],["--open"],["--reload","--open"],["--reload","--reload"],["--reload","--redeem-free","1","2"],
              ["--open","--reload","--redeem-free"],["--redeem-free","1","--reload"],["--reload",route]] {
    precondition((try? PanelAction(flags)) == nil)
}

typealias Screen = RenderedUsage<Int>
func screen(_ area: Int, _ panel: Int, _ value: String = "9%") -> Screen {
    Screen(area:area,panel:panel,data:Data(value.utf8))
}
let old = screen(1,2)
let fresh = screen(3,4)
let later = screen(3,4,"12%")

func simulate(_ timeline: [UsageTab], _ pages: [Screen?] = [], previous: Screen? = old,
              accepted: Bool = true, attempts: Int = 1, expected: Screen? = nil) {
    var index = 0, reads = 0, calls = 0
    let result = try? refreshed(selected:{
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
        return pages[reads]
    }, pause:{ index < timeline.count })
    precondition(calls == attempts && result == expected?.data && reads == pages.count)
}
let twice = [tab,tab,tab,tab,tab,tab]
simulate([tab,tab,busy,tab,tab,tab,tab],[fresh,fresh],expected:fresh)
simulate([tab,tab,tab,busy,tab,tab,tab,tab],[fresh,fresh,fresh],expected:fresh)
simulate([tab,tab]+twice,[nil,old,fresh,fresh],expected:fresh)
// A page that is still loading shows other values, or none, for a moment.
simulate(twice+[tab,tab],[fresh,later,later],expected:later)
simulate(twice+[tab,tab,tab],[fresh,nil,fresh,fresh],expected:fresh)
simulate(twice+[tab],[fresh,nil,fresh])
simulate(twice,[fresh,later])
simulate(twice,[fresh,screen(5,4)])
simulate(twice,[fresh,screen(3,5)])
simulate([busy],attempts:0)
simulate([tab],previous:nil,attempts:0)
simulate([tab,tab],accepted:false)
simulate([tab,tab,busy,busy])
simulate([tab,tab,tab,tab],[old,old])
simulate([tab,tab,tab,tab],[screen(1,4),screen(1,4)])
simulate([tab,tab,tab,tab],[screen(3,2),screen(3,2)])
simulate([tab,tab,tab,tab],[nil,nil])
for changed in others + [busy] {
    simulate([tab,changed],attempts:0)
    simulate([tab,tab,tab,changed],[fresh])
    simulate([tab,tab,tab,tab,tab,changed],[fresh,fresh])
}
for changed in others {
    simulate([tab,tab,changed])
    simulate([tab,tab,tab,tab,changed],[fresh])
}
simulate([tab,tab] + Array(repeating:busy,count:64) + [tab,tab])

// A lookup can fail once after a read without ending the refresh.
var lookups = 0
let recovered = try? refreshed(selected:{
    lookups += 1
    if lookups == 4 { throw PanelError.unavailable }
    return tab
}, prior:{ url in
    precondition(url == route)
    return old
}, reload:{ target in
    precondition(target == tab)
    return true
}, read:{ url in
    precondition(url == route)
    return fresh
}, pause:{ true })
precondition(recovered == fresh.data)

// Exit categories are scoped to the existing Claude usage read modes.
let readErrors: [(PanelError, Int32)] = [
    (.accessibility,41), (.automation,42), (.chromeNotRunning,43),
    (.chromeActive,44), (.pageMissing,45), (.unavailable,46),
    (.chromeCopies,46), (.arguments,1), (.accountInput,1), (.accountMismatch,1), (.partialGrants,1)
]
for flags in [["--reload"],["--open","--reload"],["--behind","--reload"]] {
    for (error, code) in readErrors {
        precondition(claudeReadExitCode(flags, error) == code)
    }
    precondition(claudeReadExitCode(flags, NSError(domain:"fixture",code:42,userInfo:nil)) == 1)
}
for flags in [["--redeem-free","0","0"],["--grok","--reload"],["--grant","openai","--reload"],["--bad"]] {
    for (error, _) in readErrors {
        precondition(claudeReadExitCode(flags, error) == 1)
    }
}

func opening(_ timeline: [UsageTab?], _ pages: [Screen?], expected: Screen? = nil) {
    var offset = 0, samples = 0
    let value = try? opened(target:others[2], lookup:{
        defer { offset += 1 }
        return offset < timeline.count ? timeline[offset] : nil
    }, read:{ _ in
        defer { samples += 1 }
        return pages[samples]
    }, pause:{})
    precondition(samples == pages.count && value == expected?.data)
}
opening([nil,busy,tab,tab,tab,tab],[fresh,fresh],expected:fresh)
opening([others[2],others[2],tab,tab,tab,tab],[fresh,later,later],expected:later)
opening([others[2],others[2],tab,tab],[fresh,fresh])
opening([tab,tab,nil,tab,tab],[fresh,fresh])
opening([tab,tab,nil,tab,tab,tab,tab],[fresh,fresh,fresh],expected:fresh)
opening([tab,tab],[fresh])
opening([others[0]],[])
opening([others[1]],[])
opening([tab,busy],[fresh])
opening([tab,others[0]],[fresh])
opening([],[])
for (flags,site,page) in [(["--reload"],"Claude",direct),(["--grok","--reload"],"Grok","https://grok.com/dashboard/usage"),
                          (["--grant","openai","--reload"],"organization grant","https://platform.openai.com/settings/organization/billing/credit-grants")] {
    let message = panelFailure(flags)
    precondition(message.hasPrefix("Spool could not verify the \(site) reading on \(page)."))
    precondition(message.contains("finish loading") && message.contains("close other dialogs and extra copies"))
    precondition(message.contains("then try again") && !message.contains("spool browser access"))
}
for (flags,hint) in [(["--reload"],"insert `--open` immediately before `--reload`"),(["--behind","--reload"],"replace `--behind` with `--open`"),
                     (["--grant","openai","--reload"],"insert `--open` immediately before `--reload`")] {
    let message = panelFailure(flags)
    precondition(message.contains("another desktop") && message.contains(hint) && message.contains("--open-usage"))
}
precondition(!panelFailure(["--open","--reload"]).contains("another desktop"))
do {
    _ = try PanelAction(["--bad"])
    preconditionFailure("Expected invalid arguments error")
} catch let error as PanelError {
    precondition(error == .arguments)
    let message = panelFailure(["--bad"], error)
    precondition(message.contains("Invalid arguments") && message.contains("--reload"))
} catch {
    preconditionFailure("Unexpected error")
}
for (error, permission) in [(PanelError.accessibility,"accessibility"),(PanelError.automation,"automation")] {
    let message = panelFailure(["--reload"], error)
    precondition(message.contains("Pool sha256") && message.contains("`spool pool`"))
    precondition(message.contains("`spool browser access --request \(permission) --expect-pool POOL_SHA256`"))
}
precondition(panelFailure(["--redeem-free","15","5"], PanelError.unavailable).contains("if the This week meter already reset, do not try again"))
precondition(panelFailure(["--reload"], PanelError.chromeNotRunning).contains("Google Chrome is not running"))
precondition(panelFailure(["--reload"], PanelError.chromeNotRunning).contains("then try again"))
// macOS asks for Automation once. After a denial only System Settings can grant it.
let deniedAutomation = panelFailure(["--reload"], PanelError.automation)
precondition(deniedAutomation.contains("System Settings > Privacy & Security > Automation") && deniedAutomation.contains("then try again"))
let deniedAccessibility = panelFailure(["--reload"], PanelError.accessibility)
precondition(deniedAccessibility.contains("System Settings > Privacy & Security > Accessibility") && deniedAccessibility.contains("then try again"))
precondition(panelFailure(["--behind","--reload"], PanelError.chromeActive).contains("--behind"))
precondition((try? oneChrome([7])) == 7)
precondition((try? windowList(Optional<[Int]>.none)) == nil)
precondition((try? windowList([Int]())) == [])
precondition((try? windowList(Array(repeating: 1, count: 33))) == nil)
// A completed search at the node limit is valid; one more node is not.
func areaSearch(_ count: Int) throws -> [Int] {
    try findAreas(Array(0..<count),role:{ $0 == 0 ? "AXWebArea" : "AXStaticText" },
                  permitted:{ _ in true },children:{ _ in [] })
}
precondition((try? areaSearch(3000)) == [0])
precondition((try? areaSearch(3001)) == nil)
// Stop when the pending groups cannot fit in the remaining visits.
var groupReads = 0
let wideSearch = try? findAreas([0],role:{ _ in "AXGroup" },permitted:{ _ in false },children:{ _ in
    groupReads += 1
    return Array(repeating:0,count:512)
})
precondition(wideSearch == nil && groupReads == 6)
do {
    _ = try oneChrome([7,8])
    preconditionFailure("Expected a second Chrome to be refused")
} catch let error as PanelError {
    precondition(error == .chromeCopies)
    precondition(panelFailure(["--reload"], error).contains("Quit the extra one"))
} catch {
    preconditionFailure("Unexpected error")
}
let missingBehind = panelFailure(["--behind","--reload"], PanelError.pageMissing)
precondition(missingBehind.contains("No active Chrome tab") && missingBehind.contains("--open --reload") && missingBehind.contains("instead of `--behind --reload`"))
let missingGrok = panelFailure(["--grok","--reload"], PanelError.pageMissing)
precondition(missingGrok.contains("https://grok.com/dashboard/usage"))
precondition(missingGrok.contains("insert `--open` immediately before `--reload`"))
precondition(missingGrok.contains("add `--open-usage` to the same `--refresh` command"))
precondition(panelFailure(["--grant","anthropic","--reload"], PanelError.accountMismatch).contains("https://platform.claude.com/spending/billing"))
for provider in ["openai", "anthropic"] {
    let message = panelFailure(["--grant",provider,"--reload"], PanelError.unavailable)
    precondition(message.contains("Two credits that end at the same time") && message.contains("dashboard.py --help") && message.contains("spool observe"))
}
// Refresh and open polling compile the tab-lookup AppleScript once per session.
func descriptor(_ items: [NSAppleEventDescriptor]) -> NSAppleEventDescriptor {
    let list = NSAppleEventDescriptor.list()
    for (offset, item) in items.enumerated() { list.insert(item, at: offset + 1) }
    return list
}
func tabDescriptor(_ item: UsageTab, tabs: Int32 = 1) -> NSAppleEventDescriptor {
    descriptor([
        NSAppleEventDescriptor(string: String(item.window)),
        NSAppleEventDescriptor(string: String(item.tab)),
        NSAppleEventDescriptor(string: item.url),
        NSAppleEventDescriptor(boolean: item.loading),
        NSAppleEventDescriptor(int32: tabs)
    ])
}
var chromeAlive = true
var compiles = [String: Int](), runs = [String: Int]()
let reloadSource = try tab.reloadScript()
let chrome = ChromeUsage(site: .claude, allowOpen: false, alive: { chromeAlive }) { source in
    compiles[source, default: 0] += 1
    return {
        runs[source, default: 0] += 1
        if source == findUsageTab {
            let count = runs[source]!
            if count == 28 { throw PanelError.unavailable }
            return tabDescriptor(count >= 3 && count <= 26 ? busy : tab, tabs: 2)
        }
        precondition(source == reloadSource)
        return NSAppleEventDescriptor(boolean: true)
    }
}
let refreshedCached = try refreshed(selected: chrome.selected, prior: { url in
    precondition(url == route)
    return old
}, reload: { target in
    try chrome.execute(target.reloadScript(dedicated: chrome.dedicated)).booleanValue
}, read: { url in
    precondition(url == route)
    return fresh
}, pause: { true })
precondition(refreshedCached == fresh.data)
precondition(runs[findUsageTab] == 32 && compiles[findUsageTab] == 1)
precondition(runs[reloadSource] == 1 && compiles[reloadSource] == 1)
chromeAlive = false
precondition((try? chrome.selected()) == nil && runs[findUsageTab] == 32)

let grokURL = UsageSite.grok.urls[0]
let grokBusy = try UsageTab(window: "21", tab: "31", url: grokURL, loading: true, site: .grok)
let grokTab = try UsageTab(window: "21", tab: "31", url: grokURL, loading: false, site: .grok)
var openCompiles = 0, openRuns = 0
let opener = ChromeUsage(site: .grok, allowOpen: true, alive: { true }) { source in
    precondition(source == UsageSite.grok.findUsageTab)
    openCompiles += 1
    return {
        openRuns += 1
        if openRuns <= 5 { return descriptor([NSAppleEventDescriptor(string: "absent")]) }
        if openRuns <= 18 { return tabDescriptor(grokBusy) }
        return tabDescriptor(grokTab)
    }
}
let openedCached = try opened(target: grokBusy, lookup: opener.lookup, read: { _ in fresh }, pause: {})
precondition(openedCached == fresh.data && openRuns == 22 && openCompiles == 1)

var retryCompiles = 0, retryRuns = 0
let retryChrome = ChromeUsage(site: .claude, allowOpen: true, alive: { true }) { _ in
    retryCompiles += 1
    if retryCompiles == 1 { throw PanelError.unavailable }
    return {
        retryRuns += 1
        return tabDescriptor(tab, tabs: retryRuns == 2 ? 2 : 1)
    }
}
precondition((try? retryChrome.selected()) == nil && retryCompiles == 1 && retryRuns == 0)
precondition((try? retryChrome.selected()) == tab && retryCompiles == 2 && retryRuns == 1)
precondition((try? retryChrome.selected()) == nil && retryCompiles == 2 && retryRuns == 2)
var openLookups = 0, openReads = 0
let recoveredOpen = try? opened(target:tab, lookup:{
    openLookups += 1
    if openLookups == 2 { throw PanelError.unavailable }
    return tab
}, read:{ url in
    precondition(url == route)
    openReads += 1
    return fresh
}, pause:{})
precondition(recoveredOpen == fresh.data && openLookups == 6 && openReads == 3)
// One failed lookup at the start of a poll ends neither a refresh nor an open.
var polls = 0
let slowRefresh = try? refreshed(selected:{
    polls += 1
    if polls == 3 { throw PanelError.unavailable }
    return tab
}, prior:{ _ in old }, reload:{ _ in true }, read:{ _ in fresh }, pause:{ true })
precondition(slowRefresh == fresh.data && polls == 7)
var openPolls = 0
let slowOpen = try? opened(target:tab, lookup:{
    openPolls += 1
    if openPolls == 1 { throw PanelError.unavailable }
    return tab
}, read:{ _ in fresh }, pause:{})
precondition(slowOpen == fresh.data && openPolls == 5)
// Opening or refreshing preserves a read's PanelError after retries finish,
// while still recovering if hydration only mismatches transiently.
let mismatchRead: (String) throws -> Screen? = { _ in throw PanelError.accountMismatch }
do {
    _ = try opened(target: grokTab, lookup: { grokTab }, read: mismatchRead, pause: {})
    preconditionFailure("Expected account mismatch on open")
} catch let error as PanelError {
    precondition(error == .accountMismatch)
    precondition(panelFailure(["--grok", "--open", "--reload"], error).contains("browser.json"))
} catch {
    preconditionFailure("Unexpected error")
}
var openAttempts = 0
let hydratedOpen = try opened(target: grokTab, lookup: { grokTab }, read: { _ in
    openAttempts += 1
    if openAttempts <= 2 { throw PanelError.accountMismatch }
    return fresh
}, pause: {})
precondition(hydratedOpen == fresh.data && openAttempts == 4)
var openSteps = 0
do {
    _ = try opened(target: grokTab, lookup: {
        openSteps += 1
        return openSteps <= 2 ? grokTab : nil
    }, read: mismatchRead, pause: {})
    preconditionFailure("Expected unavailable after tab disappears")
} catch let error as PanelError {
    precondition(error == .unavailable)
} catch {
    preconditionFailure("Unexpected error")
}
let otherRead: (String) throws -> Screen? = { _ in throw NSError(domain: "fixture", code: 1, userInfo: nil) }
do {
    _ = try opened(target: grokTab, lookup: { grokTab }, read: otherRead, pause: {})
    preconditionFailure("Expected unavailable for non-PanelError")
} catch let error as PanelError {
    precondition(error == .unavailable)
} catch {
    preconditionFailure("Unexpected error")
}
var refreshPolls = 0
do {
    _ = try refreshed(selected: { tab }, prior: { _ in old }, reload: { _ in true },
                      read: mismatchRead, pause: { refreshPolls += 1; return refreshPolls < 3 })
    preconditionFailure("Expected account mismatch on refresh")
} catch let error as PanelError {
    precondition(error == .accountMismatch)
} catch {
    preconditionFailure("Unexpected error")
}
var refreshAttempts = 0
let hydratedRefresh = try refreshed(selected: { tab }, prior: { _ in old }, reload: { _ in true }, read: { _ in
    refreshAttempts += 1
    if refreshAttempts <= 2 { throw PanelError.accountMismatch }
    return fresh
}, pause: { true })
precondition(hydratedRefresh == fresh.data && refreshAttempts == 4)
var loadingPolls = 0
do {
    _ = try refreshed(selected: {
        loadingPolls += 1
        return loadingPolls == 4 ? busy : tab
    }, prior: { _ in old }, reload: { _ in true },
       read: mismatchRead, pause: { loadingPolls < 4 })
    preconditionFailure("Expected unavailable when page is still loading")
} catch let error as PanelError {
    precondition(error == .unavailable)
} catch {
    preconditionFailure("Unexpected error")
}
// Chrome quitting during open or refresh stops polling right away with chromeNotRunning.
do {
    _ = try chrome.selected()
    preconditionFailure("Expected chromeNotRunning after Chrome quits")
} catch let error as PanelError {
    precondition(error == .chromeNotRunning && claudeReadExitCode(["--reload"], error) == 43)
} catch {
    preconditionFailure("Unexpected error")
}
var compileQuitAlive = true
let compileQuitChrome = ChromeUsage(site: .claude, allowOpen: false, alive: { compileQuitAlive }) { _ -> () throws -> NSAppleEventDescriptor in
    compileQuitAlive = false
    throw PanelError.unavailable
}
do {
    _ = try compileQuitChrome.selected()
    preconditionFailure("Expected chromeNotRunning when Chrome quits during compile")
} catch let error as PanelError {
    precondition(error == .chromeNotRunning)
} catch {
    preconditionFailure("Unexpected error")
}
var quitAlive = true, quitPauses = 0, quitRuns = 0
let quitChrome = ChromeUsage(site: .claude, allowOpen: false, alive: { quitAlive }) { source in
    return {
        if source == findUsageTab {
            quitRuns += 1
            if quitRuns == 4 {
                quitAlive = false
                throw PanelError.unavailable
            }
            return tabDescriptor(quitRuns == 3 ? busy : tab, tabs: 2)
        }
        precondition(source == reloadSource)
        return NSAppleEventDescriptor(boolean: true)
    }
}
do {
    _ = try refreshed(selected: quitChrome.selected, prior: { _ in old }, reload: { target in
        try quitChrome.execute(target.reloadScript(dedicated: quitChrome.dedicated)).booleanValue
    }, read: { _ in fresh }, pause: {
        quitPauses += 1
        return true
    })
    preconditionFailure("Expected chromeNotRunning on refresh")
} catch let error as PanelError {
    precondition(error == .chromeNotRunning && quitRuns == 4 && quitPauses == 1)
} catch {
    preconditionFailure("Unexpected error")
}
var confirmQuitPauses = 0, confirmQuitLookups = 0
do {
    _ = try refreshed(selected: {
        confirmQuitLookups += 1
        if confirmQuitLookups == 4 { throw PanelError.chromeNotRunning }
        return tab
    }, prior: { _ in old }, reload: { _ in true }, read: { _ in fresh }, pause: {
        confirmQuitPauses += 1
        return true
    })
    preconditionFailure("Expected chromeNotRunning on refresh confirmation")
} catch let error as PanelError {
    precondition(error == .chromeNotRunning && confirmQuitLookups == 4 && confirmQuitPauses == 0)
} catch {
    preconditionFailure("Unexpected error")
}
let quitRead: (String) throws -> Screen? = { _ in throw PanelError.chromeNotRunning }
var refreshReadQuitPauses = 0
do {
    _ = try refreshed(selected: { tab }, prior: { _ in old }, reload: { _ in true },
                      read: quitRead, pause: {
        refreshReadQuitPauses += 1
        return true
    })
    preconditionFailure("Expected chromeNotRunning from refresh read")
} catch let error as PanelError {
    precondition(error == .chromeNotRunning && refreshReadQuitPauses == 0)
} catch {
    preconditionFailure("Unexpected error")
}
var openQuitAlive = true, openQuitPauses = 0, openQuitRuns = 0
let openQuitChrome = ChromeUsage(site: .grok, allowOpen: true, alive: { openQuitAlive }) { source in
    precondition(source == UsageSite.grok.findUsageTab)
    return {
        openQuitRuns += 1
        if openQuitRuns == 2 {
            openQuitAlive = false
            return descriptor([])
        }
        return tabDescriptor(grokBusy)
    }
}
do {
    _ = try opened(target: grokBusy, lookup: openQuitChrome.lookup, read: { _ in fresh }, pause: {
        openQuitPauses += 1
    })
    preconditionFailure("Expected chromeNotRunning on open")
} catch let error as PanelError {
    precondition(error == .chromeNotRunning && openQuitRuns == 2 && openQuitPauses == 2)
} catch {
    preconditionFailure("Unexpected error")
}
var openReadQuitPauses = 0
do {
    _ = try opened(target: grokTab, lookup: { grokTab }, read: quitRead, pause: {
        openReadQuitPauses += 1
    })
    preconditionFailure("Expected chromeNotRunning from open read")
} catch let error as PanelError {
    precondition(error == .chromeNotRunning && openReadQuitPauses == 1)
} catch {
    preconditionFailure("Unexpected error")
}
var openConfirmQuitPauses = 0, openConfirmQuitLookups = 0
do {
    _ = try opened(target: grokTab, lookup: {
        openConfirmQuitLookups += 1
        if openConfirmQuitLookups == 2 { throw PanelError.chromeNotRunning }
        return grokTab
    }, read: { _ in fresh }, pause: {
        openConfirmQuitPauses += 1
    })
    preconditionFailure("Expected chromeNotRunning on open confirmation")
} catch let error as PanelError {
    precondition(error == .chromeNotRunning && openConfirmQuitLookups == 2 && openConfirmQuitPauses == 1)
} catch {
    preconditionFailure("Unexpected error")
}
// Permission failures, extra Chrome copies and too many windows stop polling at once.
for fatal in [PanelError.chromeCopies, .tooManyWindows, .accessibility, .automation] {
    var refreshReads = 0, refreshLookups = 0, refreshPauses = 0
    do {
        _ = try refreshed(selected: {
            refreshLookups += 1
            return tab
        }, prior: { _ in old }, reload: { _ in true }, read: { (_: String) throws -> Screen? in
            refreshReads += 1
            throw fatal
        }, pause: {
            refreshPauses += 1
            return true
        })
        preconditionFailure("Expected fatal error from refresh read")
    } catch let error as PanelError {
        precondition(error == fatal && refreshReads == 1 && refreshLookups == 3 && refreshPauses == 0)
    } catch {
        preconditionFailure("Unexpected error")
    }
    var refreshConfirmLookups = 0, refreshConfirmPauses = 0
    do {
        _ = try refreshed(selected: {
            refreshConfirmLookups += 1
            if refreshConfirmLookups == 4 { throw fatal }
            return tab
        }, prior: { _ in old }, reload: { _ in true }, read: { _ in fresh }, pause: {
            refreshConfirmPauses += 1
            return true
        })
        preconditionFailure("Expected fatal error on refresh confirmation")
    } catch let error as PanelError {
        precondition(error == fatal && refreshConfirmLookups == 4 && refreshConfirmPauses == 0)
    } catch {
        preconditionFailure("Unexpected error")
    }
    var openReads = 0, openFatalLookups = 0, openFatalPauses = 0
    do {
        _ = try opened(target: grokTab, lookup: {
            openFatalLookups += 1
            return grokTab
        }, read: { (_: String) throws -> Screen? in
            openReads += 1
            throw fatal
        }, pause: {
            openFatalPauses += 1
        })
        preconditionFailure("Expected fatal error from open read")
    } catch let error as PanelError {
        precondition(error == fatal && openReads == 1 && openFatalLookups == 1 && openFatalPauses == 1)
    } catch {
        preconditionFailure("Unexpected error")
    }
    var openConfirmLookups = 0, openConfirmPauses = 0
    do {
        _ = try opened(target: grokTab, lookup: {
            openConfirmLookups += 1
            if openConfirmLookups == 2 { throw fatal }
            return grokTab
        }, read: { _ in fresh }, pause: {
            openConfirmPauses += 1
        })
        preconditionFailure("Expected fatal error on open confirmation")
    } catch let error as PanelError {
        precondition(error == fatal && openConfirmLookups == 2 && openConfirmPauses == 1)
    } catch {
        preconditionFailure("Unexpected error")
    }
}
let crowdedChrome = ChromeUsage(site: .claude, allowOpen: false, alive: { true }) { _ in
    { descriptor([NSAppleEventDescriptor(string: "crowded")]) }
}
let crowdedSteps: [() throws -> Void] = [
    { _ = try crowdedChrome.lookup() },
    { _ = try windowList(Array(repeating: 1, count: 33)) }
]
for step in crowdedSteps {
    do {
        try step()
        preconditionFailure("Expected too many windows")
    } catch let error as PanelError {
        precondition(error == .tooManyWindows && claudeReadExitCode(["--reload"], error) == 46)
        precondition(panelFailure(["--reload"], error).contains("at most 31 remain"))
    } catch {
        preconditionFailure("Unexpected error")
    }
}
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
do {
    _ = try panelAccount(Data(#"{"account":"Example  Plan"}"#.utf8))
    preconditionFailure("Expected account input error for repeated spaces")
} catch let error as PanelError {
    precondition(error == .accountInput)
    let message = panelFailure(["--grok","--reload"], error)
    precondition(message.contains("128 UTF-8 bytes") && message.contains("repeated spaces"))
    precondition(message.contains("2048 bytes") && message.contains("whitespace outside the account name"))
}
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
do {
    _ = try panelAccount(Data(#"{"account":"\x"}"#.utf8))
    preconditionFailure("Expected account input error")
} catch let error as PanelError {
    precondition(error == .accountInput)
    precondition(panelFailure(["--grok","--reload"], error).contains("browser.json"))
} catch {
    preconditionFailure("Unexpected error")
}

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
let wrongOpen = try? opened(target:target,lookup:{ claude },read:{ _ in RenderedUsage(area:1,panel:2) },pause:{})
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
let privateCredit = Node("AXGroup")
privateCredit.fields["AXRole"] = "PRIVATE"
credits.items.append(privateCredit)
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
var titleReads = 0, barRoleReads = 0, barBusyReads = 0, barNameReads = 0
let counted = try grokRows(area,account:label,field:{ node, key in
    if key == "AXTitle" { titleReads += 1 }
    if node === bar && key == "AXRole" { barRoleReads += 1 }
    if node === bar && key == kAXElementBusyAttribute { barBusyReads += 1 }
    if node === bar && ["AXDescription","AXTitle"].contains(key) { barNameReads += 1 }
    return node.field(key)
},descend:{ $0.items })
// Check the meter title for a conflicting name too.
precondition(counted.rows == expected && titleReads == 4)
precondition(barRoleReads == 1 && barBusyReads == 1 && barNameReads == 2)
precondition(result() == expected && result("Other") == nil)
let precomposed = "Caf\u{E9} Plan"
let decomposed = "Cafe\u{301} Plan"
button.fields["AXTitle"] = decomposed
precondition(result(precomposed) == nil && result(decomposed) == expected)
button.fields["AXTitle"] = label
do {
    _ = try grokRows(area,account:"Other",field:{ $0.field($1) },descend:{ $0.items })
    preconditionFailure("Expected account mismatch")
} catch let error as PanelError {
    precondition(error == .accountMismatch)
    let message = panelFailure(["--grok","--reload"], error)
    precondition(message.contains("exactly one account button") && message.contains("browser.json") && message.contains(url) && !message.contains("Other"))
    precondition(message.contains("Unicode form") && message.contains("copy the button text"))
} catch {
    preconditionFailure("Unexpected error")
}
let duplicateAccount = Node("AXPopUpButton")
duplicateAccount.fields["AXTitle"] = label
nav.items.append(duplicateAccount)
do {
    _ = try grokRows(area,account:label,field:{ $0.field($1) },descend:{ $0.items })
    preconditionFailure("Expected duplicate account error")
} catch let error as PanelError {
    precondition(error == .accountMismatch)
} catch {
    preconditionFailure("Unexpected error")
}
nav.items.removeLast()
precondition(result() == expected)
duplicateAccount.fields["AXDescription"] = "Other Plan"
nav.items.append(duplicateAccount)
precondition(result() == nil)
nav.items.removeLast()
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
invalid(button,"AXDescription",["Other Plan"])
button.fields["AXDescription"] = label
precondition(result() == expected)
invalid(button,"AXTitle",["Other Plan"])
button.fields["AXDescription"] = nil
invalid(nav,"AXRole",["AXScrollArea"])
invalid(panel,"AXRole",["AXScrollArea"])
invalid(panel,"AXDescription",["API usage",nil])
invalid(panel,"AXTitle",["API usage"])
invalid(bar,"AXRole",["AXProgressIndicator","AXSlider"])
invalid(bar,"AXSubrole",["AXProgressIndicator",nil])
invalid(bar,"AXDescription",["Used",nil])
invalid(bar,"AXTitle",["API credits"])
invalid(bar,"AXValue",["1","2% used",nil])
invalid(bar,"AXValueDescription",["1","2% used",nil])
for node in [area,main,nav,button,panel,bar,reset] { invalid(node,kAXElementBusyAttribute,["busy"]) }
// A busy control in navigation or busy text in the weekly panel is still loading,
// not an account mismatch or a settled reading.
let busyNavButton = Node("AXButton")
busyNavButton.fields[kAXElementBusyAttribute] = "busy"
nav.items.append(busyNavButton)
precondition(result() == nil)
nav.items.removeLast()
button.fields["AXTitle"] = ""
button.fields[kAXElementBusyAttribute] = "busy"
do {
    _ = try grokRows(area,account:label,field:{ $0.field($1) },descend:{ $0.items })
    preconditionFailure("Expected unavailable for busy account button")
} catch let error as PanelError {
    precondition(error == .unavailable)
} catch {
    preconditionFailure("Unexpected error")
}
button.fields[kAXElementBusyAttribute] = nil
bar.fields[kAXElementBusyAttribute] = "busy"
do {
    _ = try grokRows(area,account:label,field:{ $0.field($1) },descend:{ $0.items })
    preconditionFailure("Expected unavailable for busy meter")
} catch let error as PanelError {
    precondition(error == .unavailable)
} catch {
    preconditionFailure("Unexpected error")
}
bar.fields[kAXElementBusyAttribute] = nil
let busySpinner = Node("AXProgressIndicator")
busySpinner.fields[kAXElementBusyAttribute] = "busy"
panel.items.append(busySpinner)
do {
    _ = try grokRows(area,account:label,field:{ $0.field($1) },descend:{ $0.items })
    preconditionFailure("Expected unavailable for busy progress indicator")
} catch let error as PanelError {
    precondition(error == .unavailable)
} catch {
    preconditionFailure("Unexpected error")
}
panel.items.removeLast()
button.fields["AXTitle"] = label
main.items.append(busySpinner)
precondition(result() == nil)
busySpinner.fields[kAXElementBusyAttribute] = nil
precondition(result() == expected)
main.items.removeLast()
let busyText = Node("AXStaticText")
busyText.fields["AXValue"] = "Loading"
busyText.fields[kAXElementBusyAttribute] = "busy"
panel.items.append(busyText)
precondition(result() == nil)
panel.items.removeLast()
precondition(result() == expected)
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
precondition(grantField("1% used" as CFString,"AXValueDescription") == "1% used")
precondition(grantField(NSNumber(value:1),"AXValueDescription") == nil)
precondition(grantField(kCFBooleanTrue,"AXValueDescription") == nil)

FileHandle.standardOutput.write(try panelData(captured))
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
func make(_ address: String) throws -> UsageTab {
    try UsageTab(window:"1",tab:"2",url:address,loading:false,site:site)
}
let tab = try make(url)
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
final class EqualityCount { var value = 0 }
struct CountedRow: Hashable {
    let id: Int
    let count: EqualityCount
    static func == (left: Self, right: Self) -> Bool {
        left.count.value += 1
        return left.id == right.id
    }
    func hash(into hasher: inout Hasher) { hasher.combine(id) }
}
let comparisons = EqualityCount()
let distinct = (0..<32).map { CountedRow(id:$0,count:comparisons) }
var earlier = [CountedRow]()
for row in distinct {
    precondition(!earlier.contains(row))
    earlier.append(row)
}
precondition(comparisons.value == 496)
comparisons.value = 0
precondition(allDistinct(distinct) && comparisons.value < 49)
precondition(!allDistinct(distinct + [distinct[0]]))
var controlCache = [String:Bool](), controlChecks = 0
for value in Array(repeating:"Active",count:100) + Array(repeating:"Trial\u{200B}",count:100) {
    let found = hasControls(value,cache:&controlCache) { value, pattern in
        controlChecks += 1
        return matches(value,pattern)
    }
    precondition(found == (value == "Trial\u{200B}"))
}
precondition(controlChecks == 2)
var paginationCache = [String:Bool](), paginationChecks = 0, normalizations = 0
for name in Array(repeating:" Export  CSV ",count:100) + Array(repeating:" Next\npage ",count:100) {
    let found = pagination(name,cache:&paginationCache,normalize:{ value in
        normalizations += 1
        return text(value).lowercased()
    }) { value, pattern in
        paginationChecks += 1
        return matches(value,pattern)
    }
    precondition(found == (name == " Next\npage "))
}
precondition(paginationChecks == 2 && normalizations == 2)
var headerReads = 0, headerValueReads = 0, headerRoleReads = 0, rowCountReads = [String:Int]()
var headingRoleReads = 0
let counted = try grantRows(area,site:site,account:label,field:{ node, key in
    if node === headers.items[0] && key == "AXRole" { headerRoleReads += 1 }
    if node === headers.items[0].items[0] && key == "AXValue" { headerValueReads += 1 }
    if key == "AXRole" && (node === headers.items[0].items[0] || node === invoices.items[0].items[0].items[0]) { headingRoleReads += 1 }
    if node === table && ["AXRowCount","AXARIARowCount"].contains(key) {
        rowCountReads[key,default:0] += 1
        return String(table.items.count)
    }
    return node.field(key)
},list:{ node, key in
    if node === headers.items[0] && key == "AXChildren" { headerReads += 1 }
    return node.nodes(key)
})
precondition(counted.rows == expected && headerReads == 1 && headerValueReads == 1 && headerRoleReads == 1)
precondition(rowCountReads == ["AXRowCount":1,"AXARIARowCount":1])
precondition(headingRoleReads == 2)
let originalRows = table.items
let repeatName = openAI ? "Active" : "Trial"
let repeatedRows = (1...30).map { day in
    let expires = "Mar " + String(day) + ", 2030"
    return row(openAI ? ["Jan 1, 2030","Active","$1.00 / $2.00",expires] :
                        ["Trial","$1.00 of $2.00","API",expires,"Jan 1, 2030"])
}
table.items.append(contentsOf:repeatedRows)
table.visible = table.items
var repeatedNormalizations = 0, repeatedChecks = 0
let repeatedReading = try grantRows(area,site:site,account:label,field:{ $0.field($1) },list:{ $0.nodes($1) },normalize:{ value in
    if value == repeatName { repeatedNormalizations += 1 }
    return text(value)
},matching:{ value, pattern in
    if value == repeatName.lowercased() { repeatedChecks += 1 }
    return matches(value,pattern)
})
precondition(repeatedReading.rows.count == 32 && repeatedNormalizations == 1 && repeatedChecks == 1)
table.items = originalRows
table.visible = table.items
precondition(capture() == expected && capture("Other") == nil)
do {
    _ = try grantRows(area,site:site,account:"Other",field:{ $0.field($1) },list:{ $0.nodes($1) })
    preconditionFailure("Expected account mismatch")
} catch let error as PanelError {
    precondition(error == .accountMismatch)
    let message = panelFailure(flags+["--reload"], error)
    precondition(message.contains("browser.json") && message.contains(url) && !message.contains("Other"))
} catch {
    preconditionFailure("Unexpected error")
}
let extraAccount = Node("AXPopUpButton",[],label)
area.items.append(extraAccount)
do {
    _ = try grantRows(area,site:site,account:label,field:{ $0.field($1) },list:{ $0.nodes($1) })
    preconditionFailure("Expected duplicate account error")
} catch let error as PanelError {
    precondition(error == .accountMismatch)
} catch {
    preconditionFailure("Unexpected error")
}
area.items.removeLast()
precondition(capture() == expected)
button.fields["AXDescription"] = nil
precondition(capture() == expected)
let composedAccount = "Caf\u{E9} Org"
button.fields["AXTitle"] = composedAccount
button.fields["AXDescription"] = "Cafe\u{301} Org"
precondition(capture(composedAccount) == nil)
button.fields["AXTitle"] = label
button.fields["AXDescription"] = nil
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
invalid(active.items[0],"AXARIARowIndex",["1","3"])
invalid(headers.items[1],"AXColumnIndexRange",["0","3"])
var single = CFRange(location:3,length:1), merged = CFRange(location:3,length:2)
precondition(grantField(AXValueCreate(.cfRange,&single),"AXColumnIndexRange") == "3")
precondition(grantField(AXValueCreate(.cfRange,&merged),"AXRowIndexRange") == "invalid")
precondition(grantField(NSNumber(value:3),"AXTitle") == nil)
precondition(grantField(kCFBooleanTrue,"AXRowCount") == "invalid")
precondition(grantField(kCFBooleanFalse,"AXRowCount") == "invalid")
precondition(grantField(NSNumber(value:3),"AXRowCount") == "3")
invalid(active.items[0].items[0],"AXValue",["Loading…","...",String(repeating:"a",count:257),"Trial\u{200B}"])
let expiry = active.items[3].items[0]
invalid(expiry,"AXValue",["-","Feb 30…","tomorrow","Feb 1, 2030, 9:45 AM GMT+","Feb 1, 2030, 9:45 AM +1"])
// Outside North America a browser writes the offset.
for zone in ["EST","GMT+1","GMT-3:30"] {
    expiry.fields["AXValue"] = "Feb 1, 2030, 9:45 AM " + zone
    precondition(capture()?.first?[3].hasSuffix(zone) == true)
}
expiry.fields["AXValue"] = first[3]
invalid(headers.items[2].items[0],"AXValue",["Changed"])
if openAI {
    invalid(active.items[1].items[0],"AXValue",["Pending","active","Active…"])
    invalid(inactive.items[3].items[0],"AXValue",["Unknown","Loading"])
} else {
    invalid(info,"AXTitle",["Filters",nil])
    invalid(info,"AXDescription",["Filters",nil])
    invalid(info,"AXRole",["AXButton"])
}
for node in [area,main,button,table,active,money,money.items[0]] { invalid(node,kAXElementBusyAttribute,["busy"]) }
precondition(grantField(kCFBooleanTrue,kAXElementBusyAttribute) == "busy")
precondition(grantField(kCFBooleanFalse,kAXElementBusyAttribute) == nil)
let prev = Node("AXButton")
prev.fields["AXDescription"] = " Prev "
for extra in [table,button,Node("AXTable",[row([openAI ? "Received" : "Name"])]),
              Node("AXButton",[],"Next page"),Node("AXLink",[],"Show more"),
              Node("AXButton",[],"Next 10 rows"),Node("AXButton",[],"Previous 10 rows"),
              Node("AXButton",[],"Next 10 results"),Node("AXButton",[],"Previous 10 results"),
              Node("AXLandmarkNavigation",[],"Pagination"),Node("AXPopUpButton",[],"Filters"),
              Node("AXButton",[],"Show 5 more"),Node("AXButton",[]," Next "),
              Node("AXButton",[],"Next\npage"),Node("AXLink",[],"Show  5\u{00A0}more"),
              Node("AXLandmarkNavigation",[],"\tPage  2\n"),prev,Node("AXDialog")] {
    main.items.append(extra)
    precondition(capture() == nil)
    main.items.removeLast()
}
main.items.append(Node("AXButton",[]," Export  CSV "))
precondition(capture() == expected)
main.items.removeLast()
let combo = Node("AXComboBox")
combo.unreadable = true
main.items.append(combo)
precondition(capture() == nil)
main.items.removeLast()
for pageControl in [Node("AXButton",[],"First"),Node("AXButton",[],"Last")] {
    main.items.append(pageControl)
    precondition(capture() == nil)
    main.items.removeLast()
}
for extra in [Node("AXTextField"),Node("AXButton"),Node("AXProgressIndicator"),leaf("extra")] {
    active.items[0].items.append(extra)
    precondition(capture() == nil)
    active.items[0].items.removeLast()
}
let original = money.items
let oversized = (0..<128).map { _ in leaf("$1") }
money.items = oversized
var oversizedReads = 0
do {
    _ = try grantRows(area,site:site,account:label,field:{ node, key in
        if key == "AXValue" && oversized.contains(node) { oversizedReads += 1 }
        return node.field(key)
    },list:{ $0.nodes($1) })
    preconditionFailure("Expected oversized balance rejection")
} catch let error as PanelError {
    precondition(error == .unavailable && oversizedReads == 0)
} catch {
    preconditionFailure("Unexpected error")
}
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
func grantError(_ name: String = label) -> PanelError? {
    do {
        _ = try grantRows(area,site:site,account:name,field:{ $0.field($1) },list:{ $0.nodes($1) })
        return nil
    } catch let error as PanelError {
        return error
    } catch {
        preconditionFailure("Unexpected error")
    }
}
button.fields["AXTitle"] = "Filters"
precondition(grantError("Filters") == .partialGrants)
button.fields["AXTitle"] = label
main.items.append(Node("AXPopUpButton",[],"Filters"))
precondition(grantError() == .partialGrants)
precondition(grantError("Other") == .accountMismatch)
do {
    _ = try opened(target:tab, lookup:{ tab }, read:{ (_: String) throws -> RenderedUsage<Int>? in
        _ = try grantRows(area,site:site,account:label,field:{ $0.field($1) },list:{ $0.nodes($1) })
        return RenderedUsage(area:1,panel:2)
    }, pause:{})
    preconditionFailure("Expected partial grants error")
} catch let error as PanelError {
    precondition(error == .partialGrants)
    let message = panelFailure(flags+["--open","--reload"], error)
    precondition(message.contains(url) && message.contains("filtered") && message.contains("32") && !message.contains(label))
} catch {
    preconditionFailure("Unexpected error")
}
main.items.removeLast()
table.visible = [headers,active]
precondition(grantError() == .partialGrants)
table.visible = [headers,active,Node("AXRow")]
precondition(grantError() == .unavailable)
table.visible = nil
table.fields["AXRowCount"] = "14"
precondition(grantError() == .partialGrants)
table.fields["AXRowCount"] = "2"
precondition(grantError() == .unavailable)
table.fields["AXRowCount"] = nil
table.items = [headers]+Array(repeating:active,count:33)
precondition(grantError() == .partialGrants)
let tooManyRows = panelFailure(flags+["--reload"], grantError()!)
precondition(tooManyRows.contains("more than 32 rows") && tooManyRows.contains("Safari"))
precondition(tooManyRows.contains("dashboard.py --help") && tooManyRows.contains("spool observe"))
table.items = [headers]
table.fields["AXRowCount"] = "14"
precondition(grantError() == .partialGrants)
table.fields["AXRowCount"] = nil
precondition(grantError() == .unavailable)
table.items = complete
precondition(capture() == expected)
// Busy controls are still loading, not an account mismatch or a complete page.
let busyProgress = Node("AXProgressIndicator")
busyProgress.fields[kAXElementBusyAttribute] = "busy"
main.items.append(busyProgress)
precondition(grantError() == .unavailable)
main.items.removeLast()
let busyControl = Node("AXButton")
busyControl.fields[kAXElementBusyAttribute] = "busy"
main.items.append(busyControl)
precondition(grantError() == .unavailable)
main.items.removeLast()
let busyFilter = Node("AXPopUpButton",[],"Filters")
busyFilter.fields[kAXElementBusyAttribute] = "busy"
main.items.append(busyFilter)
precondition(grantError() == .unavailable)
main.items.removeLast()
button.fields["AXTitle"] = ""
button.fields[kAXElementBusyAttribute] = "busy"
precondition(grantError() == .unavailable)
button.fields[kAXElementBusyAttribute] = nil
table.fields[kAXElementBusyAttribute] = "busy"
precondition(grantError() == .unavailable)
button.fields["AXTitle"] = label
main.items.append(Node("AXPopUpButton",[],"Filters"))
precondition(grantError() == .unavailable)
main.items.removeLast()
table.fields[kAXElementBusyAttribute] = nil
if !openAI {
    info.fields[kAXElementBusyAttribute] = "busy"
    precondition(grantError() == .unavailable)
    info.fields[kAXElementBusyAttribute] = nil
}
precondition(capture() == expected)
let sameEnd = row(openAI ? ["Jan 2, 2030","Active","$1.00 / $2.00","Feb 1, 2030"] :
                           ["Extra","$1.00 of $2.00","API","Feb 1, 2030","Jan 2, 2030"])
table.items.append(sameEnd)
precondition(capture() == nil)
sameEnd.items[3].items[0].fields["AXValue"] = "Feb 01, 2030"
precondition(capture() == nil)
expiry.fields["AXValue"] = "Feb 1, 2030, 9:45 AM EST"
sameEnd.items[3].items[0].fields["AXValue"] = "Feb 1, 2030, 09:45 AM EST"
precondition(capture() == nil)
expiry.fields["AXValue"] = first[3]
table.items.removeLast()
precondition(capture() == expected)
if openAI {
    let inactiveSameEnd = row(["Dec 2, 2029","Inactive","$0.00 / $2.00","Feb 1, 2030"])
    table.items.append(inactiveSameEnd)
    precondition(capture() == nil)
    table.items.removeLast()
    precondition(capture() == expected)
}
// A landmark or toolbar is asked once whether it is busy.
let marks = [Node("AXToolbar"),Node("AXGroup"),Node("AXGroup")]
marks[1].fields["AXSubrole"] = "AXLandmarkNavigation"
marks[2].fields["AXSubrole"] = "AXLandmarkRegion"
main.items.append(contentsOf:marks)
var markReads = 0
let marked = try grantRows(area,site:site,account:label,field:{ node, key in
    if key == kAXElementBusyAttribute && marks.contains(node) { markReads += 1 }
    return node.field(key)
},list:{ $0.nodes($1) })
precondition(marked.rows == expected && markReads == marks.count)
for mark in marks { invalid(mark,kAXElementBusyAttribute,["busy"]) }
main.items.removeLast(marks.count)
let result = try panelData(try capture().unwrap())
precondition((try? panelData([[String(repeating:"a",count:8192)]])) == nil)
FileHandle.standardOutput.write(result)
"""


# Elements of made-up processes are only keys here. These three functions replace
# the ones that ask macOS, so no permission, app or window is involved.
CLAUDE_FIXTURE = r"""
var fields = [AXUIElement:[String:Any]](), page = AXUIElementCreateApplication(900_000), extraPages = [AXUIElement]()
var reads = [AXUIElement:Int](), subroleReads = [AXUIElement:Int](), childReads = [AXUIElement:Int](), valueReads = [AXUIElement:Int](), pressed = [AXUIElement](), modal = page
var onPress: (() -> Void)? = nil
var moveConfirm = false
var renameConfirm = false
var lastRedeemError: PanelError? = nil
var nameReads = 0
var parentReads = [AXUIElement:Int]()
var attrReads = 0, areaCalls = 0, urlReads = 0
var navigateOnAreaCall = 0
var busyReads = [AXUIElement:Int](), slowPolls = 0
func press(_ b: AXUIElement, _ area: AXUIElement) throws {
    pressed.append(b)
    if pressed.count > 1 { return }
    if let hook = onPress { hook(); return }
    let items = try children(area) + [modal]
    fields[area]!["AXChildren"] = items
    fields[modal]!["AXParent"] = area
}
func attr(_ node: AXUIElement, _ key: String) -> CFTypeRef? {
    attrReads += 1
    if key == "AXURL" { urlReads += 1 }
    if key == "AXRole" { reads[node,default:0] += 1 }
    if key == kAXElementBusyAttribute, let left = busyReads[node], left > 0 {
        busyReads[node] = left - 1
        return kCFBooleanTrue
    }
    if key == "AXSubrole" { subroleReads[node,default:0] += 1 }
    if key == "AXChildren" { childReads[node,default:0] += 1 }
    if key == "AXValue" {
        valueReads[node,default:0] += 1
        if moveConfirm && fields[node]?["AXTitle"] as? String == "Reset for free" {
            fields[node]!["AXParent"] = page
        }
    }
    if key == "AXDescription" || key == "AXTitle" { nameReads += 1 }
    if key == "AXParent" { parentReads[node,default:0] += 1 }
    if renameConfirm && key == "AXParent" && fields[node]?["AXTitle"] as? String == "Reset for free" {
        fields[node]!["AXTitle"] = "Buy credits"
    }
    return fields[node]?[key] as CFTypeRef?
}
var windowRoot: AXUIElement? = nil
func areas(_ site: UsageSite = .claude) throws -> [AXUIElement] {
    areaCalls += 1
    if areaCalls == navigateOnAreaCall { fields[page]!["AXURL"] = URL(string:"https://example.com")! }
    if let windowRoot = windowRoot {
        guard role(windowRoot) == "AXWindow" else { return [] }
        return try children(windowRoot).filter { role($0) == "AXWebArea" && permitted($0,site:site) }
    }
    return [page] + extraPages
}

func node(_ role: String, _ values: [String:Any] = [:], _ items: [AXUIElement] = []) -> AXUIElement {
    let me = AXUIElementCreateApplication(900_001 + pid_t(fields.count))
    fields[me] = values.merging(["AXRole":role,"AXChildren":items]) { $1 }
    for item in items { fields[item]!["AXParent"] = me }
    return me
}
func card(_ name: String, _ used: String, _ reset: String) -> AXUIElement {
    let bar = node("AXLevelIndicator",["AXSubrole":"AXMeter","AXDescription":name,"AXValueDescription":used])
    return node("AXGroup",[:],[bar] + [name,used,reset].map { node("AXStaticText",["AXValue":$0]) })
}
func deepCard(_ name: String, _ used: String, _ reset: String) -> AXUIElement {
    let bar = node("AXLevelIndicator",["AXSubrole":"AXMeter","AXDescription":name,"AXValueDescription":used])
    var box = node("AXGroup",[:],[bar] + [name,used].map { node("AXStaticText",["AXValue":$0]) })
    for _ in 0..<4 { box = node("AXGroup",[:],[box]) }
    return node("AXGroup",[:],[box,node("AXStaticText",["AXValue":reset])])
}
func rows(_ cards: [[String]], _ others: [AXUIElement] = []) -> [[String]]? {
    let dialog = node("AXGroup",["AXSubrole":"AXApplicationDialog"],[
        node("AXHeading",["AXTitle":"Usage"]),node("AXGroup",[:],cards.map { card($0[0],$0[1],$0[2]) })] + others)
    let main = node("AXGroup",["AXSubrole":"AXLandmarkMain"],[dialog])
    page = node("AXWebArea",["AXURL":URL(string:UsageSite.claude.urls[0])!],[main])
    return (try? View(at:UsageSite.claude.urls[0]))?.rows.sorted { $0[0] > $1[0] }
}
var patternCache = [String:NSRegularExpression](), patternCompiles = 0
for value in Array(repeating:"Resets Friday 6:00 PM",count:100) {
    precondition(regexMatches(value,#"^Resets [A-Za-z]+ [0-9]+:[0-9]+ [AP]M$"#,cache:&patternCache) { pattern in
        patternCompiles += 1
        return try NSRegularExpression(pattern:pattern)
    })
}
precondition(patternCompiles == 1)
precondition(!regexMatches("other",#"^Resets [A-Za-z]+ [0-9]+:[0-9]+ [AP]M$"#,cache:&patternCache))
precondition(!regexMatches("anything","[",cache:&patternCache))
var resetChecks = 0
let resetCandidates = Array(repeating:"Unrelated label",count:100) + ["Resets Friday 6:00 PM"]
let foundResets = resetLabels(resetCandidates) { value, pattern in
    resetChecks += 1
    return matches(value,pattern)
}
precondition(foundResets == ["Resets Friday 6:00 PM"] && resetChecks == 1)
resetChecks = 0
let repeatedResets = Array(repeating:"Resets Friday 6:00 PM",count:100)
let repeatedFound = resetLabels(repeatedResets) { value, pattern in
    resetChecks += 1
    return matches(value,pattern)
}
precondition(repeatedFound == repeatedResets && resetChecks == 1)
precondition(resetLabels(["Resets tomorrow", "Resets at 19:08 AM", "Resets at 9:99 AM", "Resets at 9:08 AM"]) == ["Resets at 9:08 AM"])
precondition(resetLabels(["Resets Funday 6:00 PM", "Resets Monday 6:00 PM", "Resets Thu 6:00 PM"]) == ["Resets Monday 6:00 PM", "Resets Thu 6:00 PM"])
let week = ["This week","70% used","Resets Friday 6:00 PM"]
let credit = ["Claude Duet credit","$3.48 / $15 USD used","Resets Fri 6:00 PM"]
let day = ["24-hour limit","$3.21 / $20 USD used","Resets at 9:08 AM"]
nameReads = 0
precondition(rows([day,credit,week]) == [week,credit,day])
precondition(nameReads == 8)
let conflictingCard = card(week[0],week[1],week[2])
let conflictingBar = try children(conflictingCard)[0]
fields[conflictingBar]!["AXTitle"] = credit[0]
precondition(rows([],[conflictingCard]) == nil)
childReads = [:]
valueReads = [:]
let deepWeek = deepCard(week[0],week[1],week[2])
let deepCredit = deepCard(credit[0],credit[1],credit[2])
precondition(rows([],[deepWeek,deepCredit]) == [week,credit])
precondition(childReads.values.reduce(0){ $0+max(0,$1-2) } == 0)
precondition(valueReads.count == 6 && valueReads.values.allSatisfy { $0 == 1 })
// Duet can show no reset before its first use. Never lend it another meter's.
let unused = [day[0],"$0 / $20 USD used",""]
precondition(rows([unused,credit,week]) == [week,credit,unused])
let nestedUnused = node("AXGroup",[:],[node("AXGroup",[:],[card(unused[0],unused[1],unused[2])])])
valueReads = [:]
precondition(rows([],[node("AXGroup",[:],[deepWeek,nestedUnused])]) == [week,unused])
precondition(valueReads.count == 6 && valueReads.values.allSatisfy { $0 == 1 })
let crowded = node("AXGroup",[:],[node("AXGroup",[:],[card(week[0],week[1],"")]),
                                  node("AXLevelIndicator"),node("AXStaticText",["AXValue":week[2]])])
precondition(rows([],[crowded]) == nil)
precondition(rows([week,[credit[0],"Unlimited",credit[2]]]) == [week,[credit[0],"",credit[2]]])
precondition(rows([week,[day[0],"Unlimited",day[2]]]) == nil)
// An unreadable week cannot be rescued by any of its reset labels.
let unreadableWeek = node("AXLevelIndicator",["AXSubrole":"AXMeter","AXDescription":week[0],"AXValueDescription":"Unlimited"])
let resetNotes = (0..<100).map { _ in node("AXStaticText",["AXValue":week[2]]) }
let unreadableCard = node("AXGroup",[:],[unreadableWeek] + resetNotes)
valueReads = [:]
precondition(rows([],[unreadableCard]) == nil)
precondition(valueReads.values.reduce(0,+) == 0)
for bad in [["This week","70% used",""],["This week","70%",week[2]],["This week","",week[2]],["This week","1..2% used",week[2]]] {
    precondition(rows([bad,credit,day]) == nil)
}
for fable in [["Fable","5% used",""],["Fable","",week[2]]] { precondition(rows([week,fable]) == nil) }
precondition(rows([week,["Extra usage","2% used",""]]) == [week])
precondition(rows([week,week]) == nil && rows([credit,day]) == nil)
// Two identical meters already make the whole reading ambiguous.
valueReads = [:]
precondition(rows(Array(repeating:week,count:32)) == nil)
precondition(valueReads.values.reduce(0,+) == 6)
let fable = ["Fable","5% used",week[2]]
precondition(rows([week,fable]) == [week,fable])
precondition(rows([week,fable,fable]) == nil)
// A confirmation inside Usage covers it like one beside it.
let confirmation = node("AXGroup",["AXSubrole":"AXApplicationAlertDialog"],[node("AXButton",["AXTitle":"Cancel"])])
precondition(rows([week],[confirmation]) == nil && (try? View()) == nil)
let coveredList = node("AXList",[:],[confirmation])
precondition(rows([week],[coveredList]) == nil && (try? View()) == nil)
for covering in [node("AXSheet"),node("AXDialog"),node("AXApplicationDialog"),
                 node("AXApplicationAlertDialog"),node("AXGroup",["AXSubrole":"AXSheet"])] {
    precondition(rows([week],[covering]) == nil && (try? View()) == nil)
}
precondition(rows([week]) == [week])
urlReads = 0
precondition((try? View(at:UsageSite.claude.urls[0])) != nil && urlReads == 3)
let sheet = node("AXSheet")
fields[page]!["AXChildren"] = try children(page) + [sheet]
fields[sheet]!["AXParent"] = page
precondition((try? View(at:UsageSite.claude.urls[0])) == nil && (try? View()) == nil)
// Two walks read each role. Heading, meters and offers reuse the second.
let note = node("AXStaticText",["AXValue":"Note"])
var spare = [AXUIElement]()
for _ in 0..<24 { spare.append(node("AXStaticText",["AXValue":"Spare"])) }
reads = [:]
subroleReads = [:]
precondition(rows([week],[note]+spare) == [week])
precondition(reads[note] == 2 && spare.allSatisfy { reads[$0] == 2 })
precondition(subroleReads.values.contains(2) && subroleReads.values.allSatisfy { $0 <= 2 })
// Another permitted Claude tab after Usage must not clear its snapshot.
let blank = node("AXWebArea",["AXURL":URL(string:"https://claude.ai/new")!])
let other = node("AXGroup",["AXSubrole":"AXApplicationDialog"],[node("AXHeading",["AXTitle":"Settings"])])
let settings = node("AXWebArea",["AXURL":URL(string:"https://claude.ai/new")!],[other])
for sibling in [blank,settings] {
    precondition(permitted(sibling))
    extraPages = [sibling]
    reads = [:]
    precondition((try? View())?.rows == [week] && reads[note] == 2)
}
extraPages = []
let deepDialog = node("AXGroup",["AXSubrole":"AXApplicationDialog"],[
    node("AXHeading",["AXTitle":"Usage"]),node("AXGroup",[:],[card(week[0],week[1],week[2])])])
var shell = deepDialog
for _ in 0..<12 { shell = node("AXGroup",[:],[shell]) }
let deepMain = node("AXGroup",["AXSubrole":"AXLandmarkMain"],[shell])
page = node("AXWebArea",["AXURL":URL(string:UsageSite.claude.urls[0])!],[deepMain])
parentReads = [:]
precondition((try? View())?.rows == [week])
precondition(parentReads.values.reduce(0,+) == 0)
let boundary = node("AXGroup",[:],(0..<4).map { _ in
    node("AXGroup",[:],(0..<449).map { _ in node("AXStaticText") })
})
precondition((try? descendants(boundary).count) == 1800)
let insideRoot = node("AXGroup")
let insideItems = (0..<1801).map { _ in node("AXStaticText") }
precondition((try? inside(insideRoot,[insideRoot:Array(insideItems.prefix(1800))]).count) == 1800)
precondition((try? inside(insideRoot,[insideRoot:insideItems])) == nil)
// Stop as soon as the pending nodes cannot fit in the remaining budget.
var oversized = [AXUIElement]()
for _ in 0..<4 {
    let leaves = (0..<450).map { _ in node("AXStaticText") }
    oversized = [node("AXGroup",[:],leaves + oversized)]
}
let oversizedRoot = node("AXGroup",[:],oversized)
clearSnapshot()
reads = [:]
precondition((try? descendants(oversizedRoot)) == nil)
precondition(reads.values.reduce(0,+) == 4)
// Never enumerate chats, forms, input fields or nested web areas on Claude.
let chat = node("AXStaticText",["AXValue":"Secret chat"])
let chatList = node("AXList",[:],[chat])
let looseChat = node("AXStaticText",["AXValue":"Loose secret chat"])
let looseChatList = node("AXList",[:],[looseChat])
let chatNav = node("AXGroup",["AXSubrole":"AXLandmarkNavigation"],[chatList])
let draft = node("AXTextArea",["AXValue":"Secret draft"])
let fakeDialog = node("AXGroup",["AXSubrole":"AXApplicationDialog"],[node("AXHeading",["AXTitle":"Usage"])])
let composer = node("AXGroup",["AXSubrole":"AXLandmarkForm"],[draft,fakeDialog])
let formMeter = card("This week","1% used",week[2])
let dialogForm = node("AXGroup",["AXSubrole":"AXLandmarkForm"],[formMeter,node("AXTextField",["AXValue":"Secret"])])
let navItem = node("AXStaticText",["AXValue":"Billing"])
let dialogNav = node("AXGroup",["AXSubrole":"AXLandmarkNavigation"],[navItem])
let dialogField = node("AXTextField",["AXValue":"Secret",kAXElementBusyAttribute:true])
let dialogArea = node("AXTextArea",["AXValue":"Secret",kAXElementBusyAttribute:true])
let iframe = node("AXWebArea",["AXURL":URL(string:"https://example.com")!,kAXElementBusyAttribute:true],[
    node("AXGroup",["AXSubrole":"AXApplicationDialog"],[node("AXHeading",["AXTitle":"Usage"])])])
let chatPage = node("AXWebArea",["AXURL":URL(string:"https://claude.ai/new")!],[chatNav,composer,looseChatList])
extraPages = [chatPage]
reads = [:]
childReads = [:]
valueReads = [:]
precondition(rows([week],[dialogForm,dialogNav,dialogField,dialogArea,iframe]) == [week])
precondition((try? View())?.rows == [week])
for skipped in [chatNav,composer,dialogForm,dialogNav,dialogField,dialogArea,iframe,looseChatList] {
    precondition(childReads[skipped] == nil)
}
for untouched in [chatList,chat,looseChat,draft,fakeDialog,formMeter,navItem] {
    precondition(reads[untouched] == nil && childReads[untouched] == nil && valueReads[untouched] == nil)
}
precondition(valueReads[dialogField] == nil && valueReads[dialogArea] == nil)
extraPages = []
// Usage can be inside the page's own nested frame, unlike a foreign frame.
let nestedMeter = card(week[0],week[1],week[2])
let nestedDialog = node("AXGroup",["AXSubrole":"AXApplicationDialog"],[
    node("AXHeading",["AXTitle":"Usage"]),node("AXGroup",[:],[nestedMeter])])
let ownFrame = node("AXWebArea",["AXURL":URL(string:UsageSite.claude.urls[0])!],[nestedDialog])
let foreignDialog = node("AXGroup",["AXSubrole":"AXApplicationDialog"],[
    node("AXHeading",["AXTitle":"Usage"]),node("AXGroup",[:],[card(week[0],week[1],week[2])])])
let foreignFrame = node("AXWebArea",["AXURL":URL(string:"https://example.com")!],[foreignDialog])
let frameMain = node("AXGroup",["AXSubrole":"AXLandmarkMain"],[ownFrame,foreignFrame])
page = node("AXWebArea",["AXURL":URL(string:UsageSite.claude.urls[0])!],[frameMain])
childReads = [:]
reads = [:]
precondition((try? View())?.rows == [week])
precondition(childReads[foreignFrame] == nil)
precondition(reads[foreignDialog] == nil && childReads[foreignDialog] == nil)
fields[foreignFrame]!["AXURL"] = URL(string:"https://claude.ai/new")!
reads = [:]
childReads = [:]
precondition((try? View())?.rows == [week])
precondition(childReads[foreignFrame] == nil)
precondition(reads[foreignDialog] == nil && childReads[foreignDialog] == nil)
// A page that says it is loading can show 0% before the real number.
fields = [:]
_ = rows([week])
for node in fields.keys where role(node) == "AXWebArea"
    || ["AXLandmarkMain","AXApplicationDialog","AXMeter"].contains(text(node,"AXSubrole")) {
    fields[node]![kAXElementBusyAttribute] = false
    precondition((try? View()) != nil)
    fields[node]![kAXElementBusyAttribute] = true
    precondition((try? View()) == nil)
    fields[node]![kAXElementBusyAttribute] = nil
}
// The end of a free reset, as Chrome writes it in each place.
let end = 1798185540
for (zone,label) in [("America/New_York","Dec 25, 2:59 AM EST"),("Europe/Berlin","Dec 25, 8:59 AM GMT+1"),
                     ("Asia/Kolkata","Dec 25, 1:29 PM GMT+5:30"),("Europe/London","Dec 25, 7:59 AM GMT"),
                     ("Europe/London","Dec 25, 7:59 AM GMT+0")] {
    let place = TimeZone(identifier:zone)!
    precondition(shows(label,end,in:place) && !shows(label,end+60,in:place))
    let reset = node("AXButton",["AXDescription":"Reset for free Weekly reset","AXEnabled":true])
    let offer = node("AXGroup",["AXSubrole":"AXApplicationGroup","AXDescription":"Weekly reset"],
                     [node("AXGroup",[:],[reset])] + ["Weekly reset","Expires "+label].map { node("AXStaticText",["AXValue":$0]) })
    let banner = node("AXGroup",["AXSubrole":"AXApplicationGroup","AXDescription":"2x usage and a free reset"],[
        node("AXGroup",[:],[node("AXStaticText",["AXValue":"As a holiday gift, you get up to 2x usage until Jan 3, 4 PM PT, plus a limit reset to use by "+label+"."])])])
    precondition(rows([week],[offer,banner]) == [week])
    childReads = [:]
    let view = try View()
    precondition(view.expiration == label && view.boost == "Jan 3, 4 PM PT" && view.deadline == label && view.buttons == [reset])
    precondition(childReads.values.reduce(0){ $0+max(0,$1-2) } == 0)
}
let trailingBanner = node("AXGroup",["AXSubrole":"AXApplicationGroup","AXDescription":"2x usage and a free reset"],[
    node("AXGroup",[:],[node("AXStaticText",["AXValue":"As a holiday gift, you get up to 2x usage until Jan 3, 4 PM PT, plus a limit reset to use by Dec 25, 2:59 AM EST. Terms apply."])])])
precondition(rows([week],[trailingBanner]) == [week])
let trailingView = try View()
precondition(trailingView.boost.isEmpty && trailingView.deadline.isEmpty)
// Offer and promo lookup reads each application group's description and title once.
let sectionReset = node("AXButton",["AXDescription":"Reset for free Weekly reset","AXEnabled":true])
let titledOffer = node("AXGroup",["AXSubrole":"AXApplicationGroup","AXTitle":"Weekly reset"],
                       [sectionReset] + ["Weekly reset","Expires Dec 25, 2:59 AM EST"].map { node("AXStaticText",["AXValue":$0]) })
let titledBanner = node("AXGroup",["AXSubrole":"AXApplicationGroup","AXTitle":"2x usage and a free reset"],[
    node("AXStaticText",["AXValue":"As a holiday gift, you get up to 2x usage until Jan 3, 4 PM PT, plus a limit reset to use by Dec 25, 2:59 AM EST."])])
let extraSections = (0..<12).map { _ in node("AXGroup",["AXSubrole":"AXApplicationGroup","AXTitle":"Other"]) }
precondition(rows([week],[titledOffer,titledBanner]+extraSections) == [week])
var captureCache = [String:NSRegularExpression](), captureCompiles = 0
let capturePattern = #"^As a holiday gift"#
for _ in 0..<10 {
    _ = try cachedRegex(capturePattern,cache:&captureCache) { pattern in
        captureCompiles += 1
        return try NSRegularExpression(pattern:pattern)
    }
}
precondition(captureCompiles == 1)
knownPatterns.removeAll()
_ = try View()
let promoPatterns = knownPatterns.count
_ = try View()
precondition(promoPatterns == 4 && knownPatterns.count == promoPatterns)
nameReads = 0
let sectionView = try View()
precondition(sectionView.expiration == "Dec 25, 2:59 AM EST" && sectionView.boost == "Jan 3, 4 PM PT" && sectionView.deadline == "Dec 25, 2:59 AM EST" && sectionView.buttons == [sectionReset])
precondition(nameReads == 5 + 2 * (extraSections.count + 2))
for conflict in [node("AXGroup",["AXSubrole":"AXApplicationGroup","AXDescription":"Weekly reset","AXTitle":"Other"]),
                 node("AXGroup",["AXSubrole":"AXApplicationGroup","AXDescription":"2x usage and a free reset","AXTitle":"Other"]),
                 node("AXGroup",["AXSubrole":"AXApplicationGroup","AXDescription":"Weekly reset","AXTitle":"2x usage and a free reset"])] {
    precondition(rows([week],[conflict]) == nil)
}
precondition(rows([week],[titledOffer,node("AXGroup",["AXSubrole":"AXApplicationGroup","AXDescription":"Weekly reset"])]) == nil)
precondition(rows([week],[titledOffer,titledBanner,node("AXGroup",["AXSubrole":"AXApplicationGroup","AXDescription":"2x usage and a free reset"])]) == nil)
// Confirm a free reset only if everything in its confirmation was read.
let deadline = Int(Date().timeIntervalSince1970) + 86400
let format = DateFormatter()
format.locale = Locale(identifier:"en_US_POSIX")
format.dateFormat = "MMM d, h:mm a z"
let expires = "Expires " + format.string(from:Date(timeIntervalSince1970:TimeInterval(deadline)))
func confirms(_ extra: [AXUIElement], _ title: String = "") -> Bool {
    let reset = node("AXButton",["AXDescription":"Reset for free Weekly reset","AXEnabled":true])
    let offer = node("AXGroup",["AXSubrole":"AXApplicationGroup","AXDescription":"Weekly reset"],
                     [reset] + ["Weekly reset",expires].map { node("AXStaticText",["AXValue":$0]) })
    precondition(rows([["This week","100% used",week[2]]],[offer]) != nil)
    let confirm = node("AXButton",["AXTitle":"Reset for free"])
    var branch = node("AXGroup",[:],[confirm])
    for _ in 0..<12 { branch = node("AXGroup",[:],[branch]) }
    modal = node("AXGroup",["AXSubrole":"AXApplicationAlertDialog","AXTitle":title],
                 [node("AXStaticText",["AXValue":"Use your weekly reset?"]),branch] + extra)
    guard let view = try? View() else { return false }
    busyReads[modal] = slowPolls
    pressed = []
    parentReads = [:]
    valueReads = [:]
    subroleReads = [:]
    nameReads = 0
    var done = false
    do {
        try redeem(view,deadline:deadline,remaining:0)
        done = true
        lastRedeemError = nil
    } catch let error as PanelError {
        lastRedeemError = error
    } catch {
        preconditionFailure("Unexpected error")
    }
    precondition(pressed == (done ? [reset,confirm] : [reset]))
    precondition(!done || parentReads.values.reduce(0,+) > 0)
    precondition(valueReads.values.allSatisfy { $0 <= 1 })
    precondition(!done || subroleReads[branch,default:0] == 1)
    return done
}
precondition(confirms([]) && confirms([node("AXImage")]))
renameConfirm = true
precondition(!confirms([]))
renameConfirm = false
moveConfirm = true
precondition(!confirms([]))
moveConfirm = false
precondition(!confirms([node("AXButton",["AXTitle":"Cancel","AXDescription":"Close"])]))
// Confirmation button checks reuse cached names from the modal scan.
let extraCancels = (0..<9).map { _ in node("AXButton",["AXTitle":"Cancel"]) } + [node("AXButton",["AXDescription":"Close"])]
precondition(confirms(extraCancels) && nameReads == 56)
// Finding the confirmation does not walk it; the verification does.
let counted = node("AXGroup",[:],[node("AXStaticText",["AXValue":"Once"])])
childReads = [:]
precondition(confirms([counted]) && childReads[counted] == 1)
precondition(childReads[modal] == 1)
let unread = node("AXGroup")
fields[unread]!["AXChildren"] = "unread"
precondition(!confirms([unread]))
let unreadText = node("AXStaticText",["AXValue":"Note"])
fields[unreadText]!["AXChildren"] = "unread"
precondition(!confirms([unreadText]))
// A confirmation that is still loading is read again, never confirmed while busy.
slowPolls = 2
precondition(confirms([]))
slowPolls = 100
precondition(!confirms([]))
slowPolls = 0
precondition(!confirms([node("AXStaticText",["AXValue":"Loading",kAXElementBusyAttribute:true])]))
precondition(!confirms([node("AXImage",["AXDescription":String(repeating:"x",count:1500)])]))
for kind in ["AXRadioGroup","AXPopUpButton","AXTable"] {
    precondition(!confirms([node(kind,[:],[node("AXRadioButton",["AXTitle":"Pay $5"])])]))
}
precondition(!confirms([node("AXGroup",["AXSubrole":"AXSheet"])]))
let privateText = node("AXStaticText",["AXValue":"Private account details"])
let privateForm = node("AXGroup",["AXSubrole":"AXLandmarkForm"],[privateText])
precondition(!confirms([privateForm]))
precondition(valueReads[privateText] == nil)
// A charge named outside the prose still stops the confirmation.
precondition(!confirms([],"Buy extra usage"))
precondition(!confirms([node("AXStaticText",["AXValue":"This weekly reset is not","AXDescription":"free"])]))
precondition(lastRedeemError == .redeemCharge)
precondition(!confirms([node("AXStaticText",["AXValue":"This reset costs €5"])]))
precondition(lastRedeemError != nil && String(describing:lastRedeemError!) == "redeemCharge")
precondition(panelFailure(["--redeem-free","15","5"], lastRedeemError!).contains("No confirmation was pressed"))
for wording in ["Charging your card","Upgrading your plan","This reset costs 5 dollars","A fee applies to this reset","The price is 5 dollars","Total USD5.00","You will be billed for this reset","This is a paid reset","This reset uses 5 credits","This weekly reset is not free",
                "Purchasing more usage restarts this limit","See our pricing","This changes your subscription","Enabling extra usage restarts this limit"] {
    precondition(!confirms([node("AXStaticText",["AXValue":wording])]))
}
for kind in ["AXImage","AXGroup"] {
    precondition(!confirms([node(kind,["AXDescription":"You will be charged $5"])]))
}
// Children inside headings, images, buttons and static text must be read too.
for kind in ["AXHeading","AXImage","AXStaticText"] {
    precondition(!confirms([node(kind,[:],[node("AXStaticText",["AXValue":"Pay $5"])])]))
}
precondition(!confirms([node("AXButton",["AXTitle":"Cancel"],[node("AXStaticText",["AXValue":"Pay $5"])])]))
precondition(!confirms([node("AXHeading",[:],[node("AXRadioGroup",[:],[node("AXRadioButton",["AXTitle":"Pay $5"])])])]))
precondition(!confirms([node("AXHeading",[:],[node("AXGroup",["AXSubrole":"AXSheet"])])]))
precondition(confirms([node("AXHeading",[:],[node("AXStaticText",["AXValue":"Confirm reset"])]),
                       node("AXButton",["AXTitle":"Cancel"],[node("AXStaticText",["AXValue":"Cancel"])])]))
// Redeem clears cached roles, subroles and parents before checking dialogs.
func redeemSetup(_ others: [AXUIElement]) throws -> (View, AXUIElement) {
    let reset = node("AXButton",["AXDescription":"Reset for free Weekly reset","AXEnabled":true])
    let offer = node("AXGroup",["AXSubrole":"AXApplicationGroup","AXDescription":"Weekly reset"],
                     [reset] + ["Weekly reset",expires].map { node("AXStaticText",["AXValue":$0]) })
    precondition(rows([["This week","100% used",week[2]]],[offer] + others) != nil)
    return (try View(), reset)
}
let (movedView, movedReset) = try redeemSetup([])
fields[movedReset]!["AXParent"] = page
pressed = []
precondition((try? redeem(movedView,deadline:deadline,remaining:0)) == nil && pressed.isEmpty)
let straySlot = node("AXGroup")
let (strayView, strayReset) = try redeemSetup([straySlot])
fields[strayReset]!["AXParent"] = straySlot
pressed = []
precondition((try? redeem(strayView,deadline:deadline,remaining:0)) == nil && pressed.isEmpty)
let (conflictingView, conflictingReset) = try redeemSetup([])
fields[conflictingReset]!["AXTitle"] = "Buy credits"
pressed = []
precondition((try? redeem(conflictingView,deadline:deadline,remaining:0)) == nil && pressed.isEmpty)
let (renamedView, renamedReset) = try redeemSetup([])
fields[renamedReset]!["AXDescription"] = "Buy credits"
pressed = []
precondition((try? redeem(renamedView,deadline:deadline,remaining:0)) == nil && pressed.isEmpty)
let coveringSlot = node("AXGroup")
let (staleView, _) = try redeemSetup([coveringSlot])
fields[coveringSlot]!["AXSubrole"] = "AXApplicationAlertDialog"
pressed = []
precondition((try? redeem(staleView,deadline:deadline,remaining:0)) == nil && pressed.isEmpty)
let reusedConfirm = node("AXButton",["AXTitle":"Reset for free"])
let reusedSlot = node("AXGroup")
let (reusedView, reusedReset) = try redeemSetup([])
fields[page]!["AXChildren"] = try children(page) + [reusedSlot]
fields[reusedSlot]!["AXParent"] = page
onPress = {
    fields[reusedSlot]!["AXSubrole"] = "AXApplicationAlertDialog"
    let prompt = node("AXStaticText",["AXValue":"Use your weekly reset?"])
    fields[reusedSlot]!["AXChildren"] = [prompt, reusedConfirm]
    fields[prompt]!["AXParent"] = reusedSlot
    fields[reusedConfirm]!["AXParent"] = reusedSlot
}
pressed = []
parentReads = [:]
precondition((try? redeem(reusedView,deadline:deadline,remaining:0)) != nil)
precondition(pressed == [reusedReset, reusedConfirm] && parentReads.values.reduce(0,+) > 0)
let morphedChild = node("AXGroup")
let morphedConfirm = node("AXButton",["AXTitle":"Reset for free"])
let morphedSlot = node("AXGroup",[:],[morphedChild])
let (morphedView, morphedReset) = try redeemSetup([])
fields[page]!["AXChildren"] = try children(page) + [morphedSlot]
fields[morphedSlot]!["AXParent"] = page
onPress = {
    fields[morphedSlot]!["AXSubrole"] = "AXApplicationAlertDialog"
    fields[morphedChild]!["AXRole"] = "AXRadioGroup"
    let prompt = node("AXStaticText",["AXValue":"Use your weekly reset?"])
    fields[morphedSlot]!["AXChildren"] = [prompt, morphedConfirm, morphedChild]
    fields[prompt]!["AXParent"] = morphedSlot
    fields[morphedConfirm]!["AXParent"] = morphedSlot
}
pressed = []
precondition((try? redeem(morphedView,deadline:deadline,remaining:0)) == nil && pressed == [morphedReset])
onPress = nil
// Refresh polling skips walking an unchanged document before Chrome swaps it.
func claudePage(_ used: String, _ count: Int) -> AXUIElement {
    let extra = (0..<count).map { _ in node("AXStaticText",["AXValue":"Spare"]) }
    let dialog = node("AXGroup",["AXSubrole":"AXApplicationDialog"],[
        node("AXHeading",["AXTitle":"Usage"]),
        node("AXGroup",[:],[card("This week",used,week[2])])] + extra)
    let main = node("AXGroup",["AXSubrole":"AXLandmarkMain"],[dialog])
    return node("AXWebArea",["AXURL":URL(string:UsageSite.claude.urls[0])!],[main])
}
let claudeURL = UsageSite.claude.urls[0]
let staleClaude = claudePage("70% used", 40)
let freshClaude = claudePage("80% used", 40)
let claudeTab = try UsageTab(window:"21",tab:"31",url:claudeURL,loading:false)
page = staleClaude
extraPages = []
var priorArea: AXUIElement?
var poll = 0, staleReads = 0, staleRoleReads = 0
let refreshedClaude = try refreshed(selected:{ claudeTab }, prior:{ url in
    let old = try usage(at:url)
    priorArea = old.area
    return Render(area:old.area,panel:old.panel)
}, reload:{ _ in
    attrReads = 0
    reads = [:]
    return true
}, read:{ url in
    defer { poll += 1 }
    if poll == 10 {
        staleReads = attrReads
        staleRoleReads = reads.values.reduce(0, +)
        page = freshClaude
    }
    guard let view = try? View(at:url,replacing:priorArea), let data = try? panelData(view.payload()) else { return nil }
    return Render(area:view.area,panel:view.panel,data:data)
}, pause:{ poll < 16 })
precondition(poll == 12 && staleRoleReads == 0 && staleReads == 0)
precondition(String(data:refreshedClaude,encoding:.utf8)?.contains("80% used") == true)
let siblingBlank = node("AXWebArea",["AXURL":URL(string:"https://claude.ai/new")!])
page = staleClaude
extraPages = [siblingBlank]
precondition((try? usage(at:nil,replacing:staleClaude)) == nil)
extraPages = []
// Refresh polling skips walking a busy Claude page or dialog until it settles.
let busyClaude = claudePage("85% used", 40)
fields[busyClaude]![kAXElementBusyAttribute] = true
page = staleClaude
priorArea = nil
poll = 0
var busyPageReads = 0, busyPageRoles = 0, busyPageChildren = 0
let refreshedBusyClaude = try refreshed(selected:{ claudeTab }, prior:{ url in
    let old = try usage(at:url)
    priorArea = old.area
    return Render(area:old.area,panel:old.panel)
}, reload:{ _ in
    page = busyClaude
    attrReads = 0
    reads = [:]
    childReads = [:]
    return true
}, read:{ url in
    defer { poll += 1 }
    if poll == 10 {
        busyPageReads = attrReads
        busyPageRoles = reads.values.reduce(0, +)
        busyPageChildren = childReads.values.reduce(0, +)
        fields[busyClaude]![kAXElementBusyAttribute] = nil
    }
    guard let view = try? View(at:url,replacing:priorArea), let data = try? panelData(view.payload()) else { return nil }
    return Render(area:view.area,panel:view.panel,data:data)
}, pause:{ poll < 16 })
precondition(poll == 12 && busyPageReads == 20 && busyPageRoles == 0 && busyPageChildren == 0)
precondition(String(data:refreshedBusyClaude,encoding:.utf8)?.contains("85% used") == true)
let busyDialogPage = claudePage("90% used", 40)
let busyMain = (fields[busyDialogPage]!["AXChildren"] as! [AXUIElement])[0]
let busyDialog = (fields[busyMain]!["AXChildren"] as! [AXUIElement])[0]
page = busyDialogPage
extraPages = []
fields[busyDialog]![kAXElementBusyAttribute] = true
attrReads = 0
reads = [:]
childReads = [:]
precondition((try? View(at:claudeURL)) == nil)
precondition(attrReads == 9 && reads.values.reduce(0, +) == 2 && childReads[busyDialog] == nil)
fields[busyDialog]![kAXElementBusyAttribute] = nil
fields[busyMain]![kAXElementBusyAttribute] = true
attrReads = 0
reads = [:]
childReads = [:]
precondition((try? View(at:claudeURL)) == nil)
precondition(attrReads == 10 && reads.values.reduce(0, +) == 2 && childReads[busyDialog] == nil)
fields[busyMain]![kAXElementBusyAttribute] = nil
let busySibling = node("AXWebArea",["AXURL":URL(string:"https://claude.ai/new")!,kAXElementBusyAttribute:true])
extraPages = [busySibling]
precondition((try? View())?.rows == [["This week","90% used",week[2]]])
fields[busyDialogPage]![kAXElementBusyAttribute] = true
precondition((try? View()) == nil)
fields[busyDialogPage]![kAXElementBusyAttribute] = nil
extraPages = []
func grokPage(_ used: String, _ count: Int) -> AXUIElement {
    let extra = (0..<count).map { _ in node("AXStaticText",["AXValue":"Note"]) }
    let account = node("AXPopUpButton",["AXTitle":"Example Plan"])
    let nav = node("AXGroup",["AXSubrole":"AXLandmarkNavigation"],[account])
    let bar = node("AXLevelIndicator",["AXSubrole":"AXMeter","AXDescription":"Weekly included usage",
                                       "AXValue":used,"AXValueDescription":used])
    let reset = node("AXStaticText",["AXValue":"Resets Dec 28, 2026 (UTC)"])
    let panel = node("AXGroup",["AXSubrole":"AXLandmarkRegion","AXDescription":"Weekly included usage"],[bar,reset])
    let main = node("AXGroup",["AXSubrole":"AXLandmarkMain"],[panel] + extra)
    return node("AXWebArea",["AXURL":URL(string:UsageSite.grok.urls[0])!],[nav,main])
}
let staleGrok = grokPage("1% used", 40)
let freshGrok = grokPage("2% used", 40)
let grokTab = try UsageTab(window:"22",tab:"37",url:UsageSite.grok.urls[0],loading:false,site:.grok)
page = staleGrok
priorArea = nil
poll = 0
var staleGrokReads = 0, staleGrokAreas = 0
let refreshedGrok = try refreshed(selected:{ grokTab }, prior:{ _ in
    let old = try accountReading(.grok,"Example Plan")
    priorArea = old.area
    return old
}, reload:{ _ in
    attrReads = 0
    areaCalls = 0
    return true
}, read:{ _ in
    defer { poll += 1 }
    if poll == 10 {
        staleGrokReads = attrReads
        staleGrokAreas = areaCalls
        page = freshGrok
    }
    return try? accountReading(.grok,"Example Plan",replacing:priorArea)
}, pause:{ poll < 16 })
precondition(poll == 12 && staleGrokReads == 0 && staleGrokAreas == 10)
urlReads = 0
precondition((try? accountReading(.grok,"Example Plan")) != nil)
precondition(urlReads == 2)
areaCalls = 0
navigateOnAreaCall = 2
precondition((try? accountReading(.grok,"Example Plan")) == nil)
navigateOnAreaCall = 0
fields[page]!["AXURL"] = URL(string:UsageSite.grok.urls[0])!
precondition(String(data:refreshedGrok,encoding:.utf8) == #"[["weekly","2% used","Resets Dec 28, 2026 (UTC)"]]"#)
do {
    _ = try opened(target:grokTab, lookup:{ grokTab }, read:{ _ in
        try accountReading(.grok,"Other Plan")
    }, pause:{})
    preconditionFailure("Expected account mismatch")
} catch let error as PanelError {
    precondition(error == .accountMismatch)
} catch {
    preconditionFailure("Unexpected error")
}
let shellWindow = node("AXWindow",[:],[page])
windowRoot = shellWindow
precondition((try? accountReading(.grok,"Example Plan")) != nil)
fields[shellWindow]!["AXRole"] = "AXStaticText"
precondition((try? accountReading(.grok,"Example Plan")) == nil)
windowRoot = nil
// A role that could not be read once is read again by the next search.
let lateWindow = node("",[:],[page])
func lateSearch() -> [AXUIElement]? {
    try? findAreas([lateWindow],role:role,permitted:{ permitted($0,site:.grok) },children:children)
}
precondition(lateSearch() == [])
fields[lateWindow]!["AXRole"] = "AXWindow"
precondition(lateSearch() == [page])
_ = rows([week,credit,unused])
let hiddenGroup = node("AXGroup")
let visibleItems = try children(page)
fields[page]!["AXChildren"] = visibleItems + [hiddenGroup]
fields[hiddenGroup]!["AXParent"] = page
fields[hiddenGroup]!["AXChildren"] = nil
precondition((try? View()) == nil)
fields[hiddenGroup]!["AXChildren"] = "unread"
precondition((try? View()) == nil)
fields[page]!["AXChildren"] = visibleItems
FileHandle.standardOutput.write(try panelData(View().payload()))
"""


@unittest.skipUnless(sys.platform == "darwin", "macOS Swift fixture")
class ClaudePanel(unittest.TestCase):
    def run_fixture(self, code, *flags, data=b"", source=SOURCE):
        return together.swift(self, "SPOOL_RELOAD_TEST", source + "\n" + code, *flags, data=data)

    def test_moved_reset_button_is_checked_again_before_press(self):
        native = r"(?s)\nfunc attr\(.*?\n}\n"
        code = r"""
var fields = [AXUIElement:[String:Any]]()
var parentReads = 0
func attr(_ node: AXUIElement, _ key: String) -> CFTypeRef? {
    if key == "AXParent" { parentReads += 1 }
    return fields[node]?[key] as CFTypeRef?
}
let area = AXUIElementCreateApplication(900100)
let foreign = AXUIElementCreateApplication(900101)
let button = AXUIElementCreateApplication(900102)
fields[area] = ["AXRole":"AXWebArea","AXURL":URL(string:UsageSite.claude.urls[0])!]
fields[foreign] = ["AXRole":"AXWebArea","AXURL":URL(string:"https://example.com")!]
fields[button] = ["AXRole":"AXButton","AXEnabled":true,"AXParent":foreign]
knownParents[button] = area
 do {
    try press(button,area)
    preconditionFailure("Expected moved button to be refused")
} catch {
    precondition(parentReads > 0)
}
parentReads = 0
let busyButton = AXUIElementCreateApplication(900103)
fields[busyButton] = ["AXRole":"AXButton","AXEnabled":true,"AXParent":area,kAXElementBusyAttribute:true]
do {
    try press(busyButton,area)
    preconditionFailure("Expected busy button to be refused")
} catch {
    precondition(parentReads == 0)
}
"""
        self.run_fixture(code, source=re.sub(native, "\n", SOURCE))

    def test_exact_reload_and_racing_tabs_without_chrome(self):
        self.assertEqual(self.run_fixture(FIXTURE), b"ok\n")

    def test_week_survives_an_unused_duet_but_not_a_loading_page(self):
        native = r"(?s)\nfunc (?:attr|areas|press)\(.*?\n}\n"
        self.assertEqual(len(re.findall(native, SOURCE)), 3)
        output = self.run_fixture(CLAUDE_FIXTURE, source=re.sub(native, "\n", SOURCE))
        offers = runpy.run_path(str(Path(__file__).with_name("offers.py")))
        panel = json.loads(output) | {"timezone": "America/New_York"}
        reading = offers["parse"](panel, 1797879600)
        self.assertEqual((reading["remaining_bps"], reading["reset_at"]), (3000, 1798239600))
        self.assertEqual(reading["duet"], {
            "duet-week": {"remaining_bps": 7680, "reset_at": 1798239600},
            "duet-day": {"remaining_bps": 10000, "reset_at": 1797879600 + 900}})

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
