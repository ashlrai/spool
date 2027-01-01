#!/usr/bin/env python3
"""Read one visible balance when no supported usage feed is available.

macOS only. Use a trusted account and a freshly loaded, focused usage page.
The exact URL and label are case-sensitive. Keep the browser window
frontmost with that tab focused during the check. Browser automation and JavaScript from Apple Events must already
be authorized by the user. This program never grants permissions, opens a
page or signs in. It cannot check the selected account or freshness of the UI.

Example with an existing USD grant, replacing the label and expiry as needed:
  python3 -I adapters/visible.py --browser chrome \\
    --url https://platform.openai.com/settings/organization/billing/overview \\
    --label 'Promotional credits remaining' --limit-cents 50000 \\
    --reset-at 1798761600 --window promo

Use --percent-used or --percent-remaining instead of --limit-cents for
percentages. Only one plain, visible label and amount on one line or two
adjacent lines is supported. Complex layouts, frames and localized amounts
may fail. Verify the original grant and future Unix reset time yourself.
Only the normalized observation goes to stdout. No page contents are saved.
"""

import argparse
from fractions import Fraction
import json
import os
import re
import subprocess
import sys
import threading
import time

PAGES = (
    "https://platform.openai.com/settings/organization/billing/overview",
    "https://platform.openai.com/settings/organization/billing/credit-grants",
    "https://platform.openai.com/usage",
    "https://chatgpt.com/codex/settings/usage",
    "https://claude.ai/settings/usage",
    "https://platform.claude.com/settings/billing",
    "https://platform.claude.com/settings/usage",
    "https://console.anthropic.com/settings/billing",
    "https://console.anthropic.com/settings/usage",
)

# Each allowed URL has a fixed program. No argument becomes JavaScript.
# Project only short, visible balance rows, never the page body or form data.
_PREAMBLE = r"""
(function () {
    const focused = () => location.href === EXPECTED_URL && window === top &&
        document.visibilityState === 'visible' && document.hasFocus();
    if (!focused()) return '';
    const concealed = new Map(), invisible = new Set();
    const hidden = el => {
        if (invisible.has(el)) return true;
        // Text under a parent already known to be faded needs no style of its own.
        if (concealed.get(el.parentElement)) { concealed.set(el, true); return true; }
        let result = false;
        const path = [];
        for (let p = el; p; p = p.parentElement) {
            if (concealed.has(p)) { result = concealed.get(p); break; }
            path.push(p);
            const style = getComputedStyle(p);
            const mask = style.webkitTextSecurity;
            const fill = style.webkitTextFillColor || style.color;
            if (style.visibility !== 'visible' || (mask && mask !== 'none') ||
                (fill && (fill === 'transparent' || /^rgba\(.*,\s*0(?:\.0+)?%?\s*\)$/.test(fill) ||
                /\/\s*0(?:\.0+)?%?\s*\)$/.test(fill)))) invisible.add(p);
            if (p === el && invisible.has(p)) return true;
            if (Number(style.opacity) === 0 || EXTRA_HIDDEN ||
                /(?:^|\s)opacity\(0(?:\.0+)?%?\)(?:\s|$)/.test(style.filter)) { result = true; break; }
        }
        for (const p of path) concealed.set(p, result);
        return result || invisible.has(el);
    };
"""

# Text whose own fill is fully transparent shows nothing, whatever its color.
_CAPTURE = _PREAMBLE.replace("EXTRA_HIDDEN", "false") + r"""    // The address is committed before the body arrives; a TreeWalker rejects a null root.
    if (!document.body) return '';
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    const rows = [], namePattern = /^[A-Za-z0-9][A-Za-z0-9 ()/._-]{0,95}$/;
    const range = document.createRange(), excluded = new Map();
    const isExcluded = el => {
        if (!excluded.has(el))
            excluded.set(el, !!el.closest('form,input,select,textarea,button,[role="button"],[contenteditable],[hidden],[inert],[aria-hidden="true"],[aria-busy="true"]'));
        return excluded.get(el);
    };
    const hit = r => document.elementFromPoint(r.left + r.width/2, r.top + r.height/2);
    let previous = null, count = 0, node;
    while ((node = walker.nextNode())) {
        if (++count > 3000) return '';
        const el = node.parentElement;
        if (!el || (!previous && excluded.get(el))) continue;
        const line = node.data.trim();
        if (!line) continue;
        const match = /^(?:(.+?)(?:\s*:\s*|\s+))?(\$[0-9,.]+|[0-9.]+%(?: (?:used|remaining))?)$/.exec(line);
        let name = match ? match[1] : (line.endsWith(':') ? line.replace(/\s*:$/, '') : line);
        const usable = (!match || match[2].length <= 40) &&
            (name === undefined ? !!previous : namePattern.test(name));
        const skip = !usable || line.length > 160 || isExcluded(el);
        // With no label waiting, skipped text changes nothing and needs no layout read.
        if (skip && !previous) continue;
        range.selectNodeContents(node);
        const rects = range.getClientRects();
        if (!rects.length) continue;
        // Any other text may be the real label of the next amount, even if it
        // is wrapped, covered or faded and cannot be read itself.
        const prior = previous;
        previous = null;
        if (skip || rects.length > 1) continue;
        const r = rects[0];
        if (r.width <= 0 || r.height <= 0 || r.left < 0 || r.top < 0 ||
            r.right > innerWidth || r.bottom > innerHeight) continue;
        if (hidden(el)) {
            excluded.set(el, true);
            continue;
        }
        if (!match) {
            previous = {text:name, el:el, rect:r};
            continue;
        }
        if (!name) {
            // On a lower line, an amount outside the label's column belongs to another label.
            const aligned = r.top >= prior.rect.top - 4 && r.top <= prior.rect.bottom + 32 &&
                (r.top + r.height/2 < prior.rect.bottom ||
                 (r.left < prior.rect.right && r.right > prior.rect.left));
            if (!aligned) continue;
        }
        if (hit(r) !== el) continue;
        if (!name && hit(prior.rect) === prior.el) name = prior.text;
        if (name) rows.push([name, match[2]]);
        if (rows.length > 32) return '';
    }
    return focused() ? JSON.stringify(rows) : '';
})()
"""

# Dashboard profiles deliberately have a separate URL list. The Claude new
# chat page must never be a valid target for the general-purpose line reader.
# Claude opens the same dialog at three addresses.
_PROFILES = {
    "anthropic": ("https://platform.claude.com/spending/billing", 5),
    "openai": ("https://platform.openai.com/settings/organization/billing/credit-grants", 4),
    "claude": ("https://claude.ai/new https://claude.ai/new#settings/usage"
               " https://claude.ai/settings/usage", 3),
}
_DOLLARS = r"\$(?:0|[1-9][0-9]{0,11}|[1-9][0-9]{0,2}(?:,[0-9]{3}){1,3})(?:\.[0-9]{2})?"
_LABELS = ("This week", "Claude Duet credit", "24-hour limit", "Fable", "Claude Fable")
_DASHBOARD = _PREAMBLE.replace("EXTRA_HIDDEN", "style.display === 'none'") + r"""    function visible(el) {
        if (!el || el.closest('[hidden],[inert],[aria-hidden="true"],[contenteditable]') || hidden(el)) return false;
        const r = el.getBoundingClientRect();
        const left = Math.max(0, r.left), right = Math.min(innerWidth, r.right);
        const top = Math.max(0, r.top), bottom = Math.min(innerHeight, r.bottom);
        if (right <= left || bottom <= top) return false;
        const hit = document.elementFromPoint((left+right)/2, (top+bottom)/2);
        return !!hit && el.contains(hit);
    }
    const clean = s => (s || '').trim().replace(/\s+/g, ' ');
    const text = el => {
        const value = clean(el.innerText);
        if (el.querySelectorAll && (value || clean(el.textContent))) {
            const descendants = el.querySelectorAll('*');
            for (let i = descendants.length - 1; i >= 0; i--) {
                const child = descendants[i];
                if (clean(child.innerText || '') && !visible(child)) return null;
            }
        }
        return value;
    };
    const rows = [];
    let accounts = [];
    COLLECT_ROWS
    if (!focused() || !rows.length || rows.length > 32 ||
        rows.some(row => row.some(s => typeof s !== 'string' || Array.from(s).length > 256))) return '';
    return JSON.stringify({rows, accounts});
})()
"""

_TABLE = r"""
    const expected = HEADERS;
    const matchesIfPresent = (el, attr, value) => {
        const actual = el.getAttribute(attr);
        return actual === null || actual === String(value);
    };
    const positioned = (el, row, column) =>
        matchesIfPresent(el, 'aria-rowindex', row) &&
        matchesIfPresent(el, 'aria-colindex', column);
    const plain = row => (c, i) => c.colSpan === 1 && c.rowSpan === 1 &&
        matchesIfPresent(c, 'aria-colspan', 1) && matchesIfPresent(c, 'aria-rowspan', 1) &&
        positioned(c, row, i + 1) && visible(c);
    const matches = table => {
        const head = table.tHead, headerRows = head && head.rows;
        if (!headerRows || headerRows.length !== 1) return false;
        const headers = Array.from(headerRows[0].cells);
        return headers.length === expected.length && headers.every((cell, i) =>
            (expected[i] === null ? /^Applies to(?:$|\s|…|\.\.\.)/.test(text(cell))
                                  : text(cell) === expected[i])) &&
            positioned(headerRows[0], 1, 1) && visible(table) && headers.every(plain(1));
    };
    let table;
    for (const candidate of document.querySelectorAll('table')) {
        if (!matches(candidate)) continue;
        if (table) return '';
        table = candidate;
    }
    if (!table) return '';
    if (!matchesIfPresent(table, 'aria-colcount', expected.length)) return '';
    if (table.closest('form,[aria-busy="true"]') ||
        table.querySelector('form,input,textarea,select,[contenteditable],table,iframe,[aria-busy="true"],progress,[role="progressbar"]')) return '';
    const bodies = Array.from(table.tBodies, body => body.rows);
    const count = bodies.reduce((n, body) => n + body.length, 0);
    if (!count || count > 32) return '';
    // table.rows also counts footer rows and rows directly under the table.
    if (table.rows.length !== count + 1) return '';
    if (!matchesIfPresent(table, 'aria-rowcount', count + 1)) return '';
    var accountControls;
    ACCOUNT_CHECK
    if (accountControls === undefined &&
        document.querySelectorAll('[aria-label*="pagination" i],a[rel~="next" i],a[rel~="prev" i],a[rel~="previous" i]').length) return '';
    for (const body of bodies) {
        for (const tr of Array.from(body)) {
            // A partial table cannot prove which grant is first or depleted.
            const row = rows.length + 2;
            if (!positioned(tr, row, 1) || !visible(tr)) return '';
            const cells = Array.from(tr.cells);
            if (cells.length !== expected.length || !cells.every(plain(row))) return '';
            rows.push(cells.map(text));
        }
    }
"""

_BUTTONS = r"""
    var accountControls = Array.from(document.querySelectorAll('button,[role="button"],[aria-label*="pagination" i],a[rel~="next" i],a[rel~="prev" i],a[rel~="previous" i]'));
    for (const b of accountControls) {
        const label = b.getAttribute('aria-label') || '';
        if (/pagination/i.test(label) ||
            ((b.tagName || '').toUpperCase() === 'A' &&
             /(?:^|\s)(?:next|prev|previous)(?:\s|$)/i.test(b.getAttribute('rel') || ''))) return '';
        const name = text(b);
        // Partly hidden text rejects only a button in view. An unseen one is skipped below.
        if (name === null && visible(b)) return '';
        const paging = [name, label.trim().replace(/\s+/g, ' ')].some(v =>
            /^(?:(?:go to )?(?:(?:next|previous|first|last)(?: page)?|page\s+[0-9]+)|(?:show|load) more)$/i.test(v));
        // An open menu offers other accounts. Only a button outside it can name this one.
        const candidate = name && Array.from(name).length <= 128 &&
            !b.closest('form,table,[role="menu"],[role="listbox"],[aria-selected="false" i],[aria-pressed="false" i],[aria-pressed="mixed" i],[aria-busy="true"]') &&
            !b.querySelector('input,textarea,select,[contenteditable],[aria-busy="true"]');
        if (!paging && !candidate) continue;
        if (!visible(b)) continue;
        if (paging) return '';
        accounts.push(name);
        if (accounts.length > 64) return '';
    }
"""

_METERS = r"""
    const labels = ALLOWED_LABELS;
    const dialogSelector = 'dialog,[role="dialog"]';
    const matches = d =>
        Array.from(d.querySelectorAll('h1,h2,h3,h4,h5,h6,[role="heading"]'))
            .some(h => text(h) === 'Usage' && h.closest(dialogSelector) === d && visible(h)) && visible(d);
    let dialog;
    for (const candidate of document.querySelectorAll(dialogSelector)) {
        if (!matches(candidate)) continue;
        if (dialog) return '';
        dialog = candidate;
    }
    if (!dialog) return '';
    if (dialog.closest('form,[aria-busy="true"]') || dialog.querySelector('[aria-busy="true"]')) return '';
    const shared = new Set();
    const meterSelector = 'meter,[role="meter"]';
    for (const meter of Array.from(dialog.querySelectorAll(meterSelector))) {
        if (meter.closest('form,' + dialogSelector) !== dialog || !visible(meter)) continue;
        let p = meter;
        for (let depth = 0; depth < 5; depth++) {
            p = p.parentElement;
            // An element around two meters does not say whose name and reset it shows.
            if (!p || p === dialog || shared.has(p)) break;
            if (p.querySelectorAll(meterSelector).length !== 1) {
                shared.add(p);
                break;
            }
            if (p.querySelector('form,iframe,input,textarea,select,[contenteditable],' + dialogSelector)) break;
            if (!visible(p)) continue;
            for (const child of p.querySelectorAll ? p.querySelectorAll('*') : [])
                if (child !== meter && clean(child.innerText || '') && !visible(child)) return '';
            const lines = (p.innerText || '').split(/\r?\n/).map(clean);
            const names = lines.filter(line => labels.includes(line));
            const resets = lines.filter(line => /^Resets\s/.test(line));
            if (names.length === 1 && resets.length === 1) {
                const percent = clean(meter.getAttribute('aria-valuetext') || '');
                if (!percent) return '';
                rows.push([names[0], percent, resets[0]]);
                break;
            }
        }
    }
""".replace("ALLOWED_LABELS", json.dumps(_LABELS))

# macOS JXA checks the foreground application before addressing it. Select
# again after the read to reject a focus change, navigation or switched tab.
_JXA = r"""
ObjC.import('AppKit');
ObjC.import('Foundation');
function run(argv) {
    const scripts = FIXED_PROGRAMS;
    const chrome = argv[0] === 'chrome', urls = argv[1].split(' ');
    let label;
    if (argv[2] === 'stdin') {
        const input = $.NSFileHandle.fileHandleWithStandardInput.readDataToEndOfFile;
        const text = $.NSString.alloc.initWithDataEncoding(input, $.NSUTF8StringEncoding);
        if (!text) return '';
        try {
            const extra = JSON.parse(ObjC.unwrap(text));
            if (!Array.isArray(extra) || extra.length !== 1 || typeof extra[0] !== 'string') return '';
            label = extra[0];
        } catch (_) { return ''; }
    }
    const bundle = chrome ? 'com.google.Chrome' : 'com.apple.Safari';
    function foreground() {
        const front = $.NSWorkspace.sharedWorkspace.frontmostApplication;
        return !!front && ObjC.unwrap(front.bundleIdentifier) === bundle;
    }
    if (!foreground()) return '';
    const app = Application(bundle);
    if (!app.running()) return '';
    function current() {
        if (!app.windows.length) return null;
        const win = app.windows[0];
        const tab = chrome ? win.activeTab : win.currentTab;
        if (!tab) return null;
        const url = tab.url();
        if (!foreground() || !urls.includes(url)) return null;
        return {tab, url, window:win.id(), index:chrome ? tab.id() : tab.index()};
    }
    const before = current();
    if (!before) return '';
    const text = chrome ? before.tab.execute({javascript:scripts[before.url]}) :
                          app.doJavaScript(scripts[before.url], {in:before.tab});
    const after = current();
    if (!after || before.url !== after.url || before.window !== after.window || before.index !== after.index ||
        typeof text !== 'string' || !text || text.length > 8192) return '';
    let data;
    try { data = JSON.parse(text); } catch (_) { return ''; }
    PROJECT_RESULT
}
"""

_MATCH = r"""
    if (!Array.isArray(data) || data.length > 32) return '';
    const matches = data.filter(row => Array.isArray(row) && row.length === 2 && row[0] === label);
    if (matches.length !== 1 || typeof matches[0][1] !== 'string' ||
        !/^[0-9$%,. ]{1,32}(?:used|remaining)?$/.test(matches[0][1])) return '';
    return matches[0][1];
"""
_ROWS = r"""
    if (!data || typeof data !== 'object' || !Array.isArray(data.rows)) return '';
    if (argv.length === 3 && (!Array.isArray(data.accounts) ||
        data.accounts.filter(name => name === label).length !== 1)) return '';
    return JSON.stringify(data.rows);
"""
def _program(result, page, urls):
    return _JXA.replace("PROJECT_RESULT", result).replace("FIXED_PROGRAMS", json.dumps(
        {u: page.replace("EXPECTED_URL", json.dumps(u)) for u in urls}))


_SCRIPT = _program(_MATCH, _CAPTURE, PAGES)


def _fixed_programs():
    programs = {}
    for source, (url, _) in _PROFILES.items():
        headers = (["Received", "State", "Balance", "Expires"] if source == "openai"
                   else ["Name", "Remaining balance", None, "Expires on", "Date granted"])
        body = _METERS if source == "claude" else _TABLE.replace("HEADERS", json.dumps(headers))
        for account in ([False] if source == "claude" else [False, True]):
            page = _DASHBOARD.replace("COLLECT_ROWS", body.replace("ACCOUNT_CHECK", _BUTTONS if account else ""))
            programs[source, account] = _program(_ROWS, page, url.split())
    return programs


_PROGRAMS = _fixed_programs()


class _Problem(ValueError):
    pass


class _ReadFailed(ValueError):
    pass


def _problem(error, target, fallback):
    if isinstance(error, _Problem):
        return str(error)
    # An empty dashboard reply means no visible match.
    if isinstance(error, json.JSONDecodeError) and error.doc:
        return f"The browser returned invalid JSON. Reload the {target} and retry."
    if isinstance(error, _ReadFailed):
        return (f"The browser read failed. Open the {target} in the front tab, allow "
                "Automation and JavaScript from Apple Events, and retry.")
    if isinstance(error, subprocess.TimeoutExpired):
        return ("The browser did not answer in time. Check for a macOS permission prompt "
                "or a hung browser and retry.")
    return fallback


def require(ok):
    if not ok:
        raise ValueError()


def require_option(ok):
    if not ok:
        raise _Problem("The options are invalid, so the browser was not read. Run this program "
                       "with --help, correct them, and retry.")


_LABEL_FORMAT = ("Use 1 to 96 ASCII letters, digits, spaces, parentheses, slashes, dots, "
                 "underscores or hyphens, start with a letter or digit, and use no leading "
                 "or trailing whitespace.")


def _valid_label(label):
    return (isinstance(label, str) and label == label.strip() and
            bool(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9 ()/._-]{0,95}", label)))


def _read(browser, script, url, limit, extra=None):
    if sys.platform != "darwin":
        raise _Problem("Reading the browser directly is only supported on macOS.")
    require(browser in ("chrome", "safari"))
    argv = ["/usr/bin/osascript", "-l", "JavaScript", "-e", script, "--", browser, url]
    payload = b""
    if extra is not None:
        argv.append("stdin")
        payload = json.dumps([extra]).encode() + b"\n"
    missing = False
    try:
        with subprocess.Popen(argv, stdin=subprocess.PIPE if payload else subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              env={"PATH": "/usr/bin:/bin"}) as process:
            if payload:
                try:
                    process.stdin.write(payload)
                    process.stdin.close()
                except OSError:
                    # Popen waits without a timeout on context exit.
                    process.kill()
                    raise
            # Drain the pipe while waiting: a valid result can exceed its capacity.
            # A producer past the bound is terminated by the same deadline as a hung one.
            data = b""
            stream = process.stdout.fileno()
            utf8_limit = limit * 3 + 1

            def drain():
                nonlocal data
                try:
                    while len(data) <= utf8_limit and (chunk := os.read(stream, utf8_limit + 1 - len(data))):
                        data += chunk
                except OSError:
                    data = None

            reader = threading.Thread(target=drain, daemon=True)
            reader.start()
            deadline = time.monotonic() + 5
            expired = None
            try:
                status = process.wait(timeout=5)
            except subprocess.TimeoutExpired as error:
                process.kill()
                expired = subprocess.TimeoutExpired(argv[0], error.timeout)
            # Raise outside the handler to keep the command out of the exception chain.
            if expired is not None:
                raise expired
            reader.join(max(0, deadline - time.monotonic()))
            if reader.is_alive():
                raise subprocess.TimeoutExpired(argv[0], 5)
    except OSError as error:
        # A failed kill can retain the original timeout and its command.
        status = None
        missing = isinstance(error, FileNotFoundError) and error.filename == argv[0]
    if missing:
        raise _Problem(f"{argv[0]} was not found. Check your macOS installation and retry.")
    if status != 0 or data is None:
        raise _ReadFailed()
    require(data.endswith(b"\n") and data.count(b"\n") == 1)
    try:
        result = data[:-1].decode("utf-8")
    except UnicodeDecodeError:
        result = None
    # Raise outside the handler to keep the raw bytes out of the exception chain.
    require(result is not None and len(result.encode("utf-16-le")) // 2 <= limit)
    return result


def read_visible(browser, url, label):
    if browser not in ("chrome", "safari"):
        raise ValueError("Unsupported browser. Use 'chrome' or 'safari'.")
    if url not in PAGES:
        raise ValueError("Unsupported URL. Use an exact URL from PAGES.")
    if not _valid_label(label):
        raise ValueError(f"Invalid label. {_LABEL_FORMAT}")
    return _read(browser, _SCRIPT, url, 64, label)


def capture_dashboard(browser: str, source: str, account=None) -> list[list[str]]:
    """Read visible grant rows or Claude Usage meters, without navigation.

    Optional account matching requires exactly one visible button with that
    text on a billing dashboard. It does not authenticate an organization.
    The caller must keep rows private and validate their meaning and dates.
    """
    if browser not in ("chrome", "safari"):
        raise ValueError("Unsupported browser. Use 'chrome' or 'safari'.")
    if source not in _PROFILES:
        raise ValueError(f"Unsupported dashboard source. Use one of: {', '.join(sorted(_PROFILES))}.")
    if (source, account is not None) not in _PROGRAMS:
        raise ValueError(f"Account matching is not supported for {source}. Omit account and retry.")
    name = " ".join(account.split()) if isinstance(account, str) else None
    if account is not None and (not name or len(name) > 128 or not account.isprintable()):
        raise ValueError("Invalid account name. Pass 1 to 128 printable characters.")
    try:
        url, width = _PROFILES[source]
        program = _PROGRAMS[source, account is not None]
        rows = json.loads(_read(browser, program, url, 8192, name))
        require(isinstance(rows, list) and 1 <= len(rows) <= 32)
        for row in rows:
            require(isinstance(row, list) and len(row) == width)
            require(all(isinstance(s, str) and s.isprintable() and len(s) <= 256 for s in row))
            if source == "claude":
                require(row[0] in _LABELS and row[2].startswith("Resets ") and row[2][7:].strip())
                match = re.fullmatch(r"(0|[1-9][0-9]{0,2})(\.[0-9]{1,9})?%(?: (?:used|remaining))?", row[1])
                # The page shows a credit in dollars, such as "$3.48 / $15 USD used".
                money = re.fullmatch(f"({_DOLLARS}) / ({_DOLLARS}) USD used", row[1])
                if money:
                    used, total = (Fraction(amount[1:].replace(",", ""))
                                   for amount in money.groups())
                    require(total > 0 and used <= total)
                else:
                    require(match and Fraction(match[1] + (match[2] or "")) <= 100)
            else:
                balance = row[2 if source == "openai" else 1]
                if not balance.strip():
                    raise _Problem("A grant balance is blank. Wait for the usage dashboard "
                                   "to finish loading and retry.")
                money = re.fullmatch(rf"({_DOLLARS})(?:\s*/\s*({_DOLLARS}))?", balance)
                require(money)
                if money[2]:
                    amount, total = (Fraction(value[1:].replace(",", ""))
                                     for value in money.groups())
                    require(total > 0 and amount <= total)
        if source == "claude":
            require(len({row[0] for row in rows}) == len(rows))
        return rows
    except Exception as error:
        message = _problem(error, "usage dashboard",
                           "No matching visible usage dashboard. Open the usage dashboard in the "
                           "front tab, check the account, wait for it to finish loading, and retry.")
    # Raise outside the handler to keep JSONDecodeError.doc out of the exception chain.
    raise ValueError(message)


def remaining(value, args):
    if match := re.fullmatch(r"\$(0|[1-9][0-9]{0,12}|[1-9][0-9]{0,2}(?:,[0-9]{3}){1,4})(?:\.([0-9]{2}))?", value):
        if args.limit_cents is None:
            raise _Problem("The visible amount is in dollars. Check the label and retry with "
                           "--limit-cents instead of a percentage option.")
        cents = int(match[1].replace(",", "")) * 100 + int(match[2] or 0)
        if cents > args.limit_cents:
            raise _Problem("The visible balance exceeds --limit-cents. Check the account and "
                           "label, verify the original grant amount in cents, and retry.")
        return cents * 10000 // args.limit_cents
    match = re.fullmatch(r"(0|[1-9][0-9]{0,2})(\.[0-9]{1,9})?%(?: (used|remaining))?", value)
    require(match)
    if args.limit_cents is not None:
        raise _Problem("The visible amount is a percentage. Check the label and retry with "
                       "--percent-used or --percent-remaining instead of --limit-cents.")
    percent = Fraction(match[1] + (match[2] or ""))
    if percent > 100:
        raise _Problem("The visible percentage exceeds 100%. Check the account and "
                       "label, reload the page, and retry.")
    if match[3] not in (None, "used" if args.percent_used else "remaining"):
        raise _Problem(f"The visible percentage is marked '{match[3]}'. Check the label and "
                       f"retry with --percent-{match[3]}.")
    return int((100 - percent if args.percent_used else percent) * 100)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        require_option(False)


def observe(argv):
    # Reject a second URL, limit or direction instead of silently replacing it.
    flags = [word.partition("=")[0] for word in argv if word.startswith("--")]
    require_option(len(flags) == len(set(flags)))
    parser = Parser(description=__doc__, allow_abbrev=False,
                    formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--browser", choices=("chrome", "safari"), required=True)
    parser.add_argument("--url", choices=PAGES, required=True)
    parser.add_argument("--label", required=True)
    parser.add_argument("--window", required=True)
    parser.add_argument("--reset-at", required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--limit-cents")
    mode.add_argument("--percent-used", action="store_true")
    mode.add_argument("--percent-remaining", action="store_true")
    args = parser.parse_args(argv)
    try:
        args.reset_at = int(args.reset_at)
    except ValueError:
        args.reset_at = None
    if args.reset_at is None:
        raise _Problem("Invalid --reset-at. Use a future Unix timestamp in seconds "
                       "and retry.")
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,96}", args.window):
        raise _Problem("Invalid --window. Use 1 to 96 ASCII letters, digits, hyphens or "
                       "underscores and retry.")
    if not _valid_label(args.label):
        raise _Problem(f"Invalid --label. {_LABEL_FORMAT}")
    if args.limit_cents is not None:
        try:
            args.limit_cents = int(args.limit_cents)
        except ValueError:
            args.limit_cents = None
        if args.limit_cents is None or not 1 <= args.limit_cents <= 10**14:
            raise _Problem("Invalid --limit-cents. Use the original grant amount in whole cents "
                           "(1 to 100000000000000) and retry.")
    def check_reset(at):
        if at >= args.reset_at:
            raise _Problem("The reset time has passed. Set --reset-at to a future Unix timestamp "
                           "and retry.")
    now = time.time()
    if args.reset_at > 253402300799:
        raise _Problem("The reset time is out of range. Set --reset-at to a future Unix "
                       "timestamp in seconds and retry.")
    check_reset(now)
    bps = remaining(read_visible(args.browser, args.url, args.label), args)
    finished = time.time()
    if finished < now:
        raise _Problem("The system clock moved backward during the browser read. "
                       "Check the system clock and retry.")
    check_reset(finished)
    return {"version": 1, "observed_at": int(now), "windows": {
        args.window: {"remaining_bps": bps, "reset_at": args.reset_at},
    }}


def main(argv):
    try:
        print(json.dumps(observe(argv), separators=(",", ":")))
        return 0
    except Exception as error:
        problem = _problem(error, "--url page",
                           "No visible amount matched the case-sensitive label exactly once. "
                           "Open the exact page given by --url in the front tab, keep the "
                           "browser window frontmost with that tab focused, check the exact "
                           "label given by --label, and retry.")
    print(problem, file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
