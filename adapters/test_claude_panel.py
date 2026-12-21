"""Exercise the native Usage refresh with synthetic tab, page and dialog IDs."""

from pathlib import Path
import subprocess
import sys
import unittest


SOURCE = Path(__file__).with_name("claude_panel.swift").read_text(encoding="utf-8")

FIXTURE = r"""
#if !SPOOL_RELOAD_TEST
#error("Native entry point must stay disabled")
#endif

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


class ClaudePanel(unittest.TestCase):
    @unittest.skipUnless(sys.platform == "darwin", "macOS Swift fixture")
    def test_exact_reload_and_racing_tabs_without_chrome(self):
        options = dict(cwd="/", env={"PATH": "/usr/bin:/bin"}, capture_output=True)
        if subprocess.run(["/usr/bin/xcode-select", "--print-path"], timeout=2, **options).returncode:
            self.skipTest("No selected Apple developer tools")
        result = subprocess.run(["/usr/bin/swift", "-D", "SPOOL_RELOAD_TEST", "-"],
                                input=(SOURCE + "\n" + FIXTURE).encode(), timeout=45, **options)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, b"ok\n")
