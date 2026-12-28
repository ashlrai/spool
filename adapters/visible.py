#!/usr/bin/env python3
"""Read one visible balance when no supported usage feed is available.

macOS only. Use a trusted account and a freshly loaded, focused usage page.
The exact URL and label are case-sensitive. Keep that tab frontmost during
the check. Browser automation and JavaScript from Apple Events must already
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
    const concealed = new Map(), blank = new Map(), invisible = new Map();
    const hidden = el => {
        if (invisible.get(el)) return true;
        let result = false;
        const path = [];
        for (let p = el; p; p = p.parentElement) {
            if (concealed.has(p)) { result = concealed.get(p); break; }
            path.push(p);
            const style = getComputedStyle(p);
            if (!invisible.has(p)) invisible.set(p, style.visibility !== 'visible');
            if (p === el && invisible.get(p)) return true;
            if (Number(style.opacity) === 0 || EXTRA_HIDDEN) { result = true; break; }
            const fill = style.webkitTextFillColor || style.color;
            blank.set(p, !!fill && (/^rgba\(.*?,\s*0(?:\.0+)?\)$/.test(fill) || /\/\s*0(?:\.0+)?\)$/.test(fill)));
        }
        for (const p of path) concealed.set(p, result);
        return invisible.get(el) || result;
    };
"""

# Text whose own fill is fully transparent shows nothing, whatever its color.
_CAPTURE = _PREAMBLE.replace("EXTRA_HIDDEN", "false") + r"""    // The address is committed before the body arrives; a TreeWalker rejects a null root.
    if (!document.body) return '';
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    const rows = [], namePattern = /^[A-Za-z0-9][A-Za-z0-9 ()/._-]{0,95}$/;
    const amountPattern = /[$%]/;
    let range;
    const excluded = new Map();
    const isExcluded = el => {
        if (!excluded.has(el))
            excluded.set(el, !!el.closest('form,input,select,textarea,button,[role="button"],iframe,object,embed,[contenteditable],[hidden],[inert],[aria-hidden="true" i],[aria-busy="true" i]'));
        return excluded.get(el);
    };
    let count = 0, node;
    // Text since the last label that may matter; measured only when an amount asks.
    const waiting = [];
    const measure = node => {
        if (!range) range = document.createRange();
        range.selectNodeContents(node);
        return range.getClientRects();
    };
    const box = rects => {
        if (rects.length !== 1) return null;
        const r = rects[0];
        return (r.width <= 0 || r.height <= 0 || r.left < 0 || r.top < 0 ||
            r.right > innerWidth || r.bottom > innerHeight) ? null : r;
    };
    while ((node = walker.nextNode())) {
        if (++count > 3000) return '';
        // Layout usually shows source line breaks and runs of spaces as one space.
        const el = node.parentElement, line = node.data.trim().split(/\s+/).join(' ');
        if (!el || !line) continue;
        const overlong = line.length > 160;
        const match = !overlong && amountPattern.test(line) ? /^(?:(.+?)(?:\s*:\s*|\s+))?(\$[0-9,.]+|[0-9.]+%(?: (?:used|remaining))?)$/.exec(line) : null;
        const label = (overlong || match) ? null : line.replace(/\s*:$/, '');
        const usable = !overlong && (!match || (match[2].length <= 40 &&
            (match[1] ? namePattern.test(match[1]) : waiting.length > 0)));
        const skip = !usable || isExcluded(el);
        const known = skip || concealed.get(el) || invisible.get(el) || blank.get(el);
        if (!match || skip) {
            // With no label waiting, skipped or known hidden text cannot matter.
            if (waiting.length || !known) waiting.push({node, el, label:!skip && !match && label});
            continue;
        }
        if (!waiting.length && known) continue;
        const rects = measure(node);
        if (!rects.length) continue;
        const r = box(rects);
        // Any other text may be the real label of the next amount, even if it
        // is wrapped, covered or faded and cannot be read itself.
        let prior = null;
        while (r && !known && !match[1] && !prior && waiting.length) {
            const last = waiting[waiting.length - 1], found = measure(last.node);
            if (found.length) prior = {label:last.label, el:last.el, rect:box(found)};
            else waiting.pop();
        }
        waiting.length = 0;
        if (!r || known) continue;
        // On a lower line, an amount outside the label's column belongs to another label.
        const paired = prior && prior.label && prior.rect &&
            r.right > prior.rect.left &&
            r.top >= prior.rect.top - 4 && r.top <= prior.rect.bottom + 32 &&
            (r.top + r.height/2 < prior.rect.bottom ||
             (r.left < prior.rect.right && r.right > prior.rect.left)) &&
            namePattern.test(prior.label) &&
            !hidden(prior.el) && !blank.get(prior.el);
        // An amount with no label of its own or above it needs no style read.
        if (!match[1] && !paired) continue;
        if (hidden(el) || blank.get(el)) continue;
        let name = match[1];
        if (document.elementFromPoint(r.left + r.width/2, r.top + r.height/2) !== el) continue;
        if (paired && document.elementFromPoint(prior.rect.left + prior.rect.width/2,
                prior.rect.top + prior.rect.height/2) === prior.el) name = prior.label;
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
_LABELS = ("This week", "Claude Duet credit", "24-hour limit", "Fable", "Claude Fable")
_DASHBOARD = _PREAMBLE.replace("EXTRA_HIDDEN", "style.display === 'none'") + r"""    function visible(el) {
        if (!el || el.closest('[hidden],[inert],[aria-hidden="true" i],[contenteditable]')) return false;
        if (hidden(el) || blank.get(el)) return false;
        const r = el.getBoundingClientRect();
        if (r.left < 0 || r.top < 0 || r.right > innerWidth || r.bottom > innerHeight) return false;
        if (r.right <= r.left || r.bottom <= r.top) return false;
        const hit = document.elementFromPoint((r.left+r.right)/2, (r.top+r.bottom)/2);
        return !!hit && el.contains(hit);
    }
    const clean = s => (s || '').trim().replace(/\s+/g, ' ');
    const text = el => clean(el.innerText);
    const rows = [], accounts = [];
    COLLECT_ROWS
    if (!focused() || !rows.length || rows.length > 32 ||
        rows.some(row => row.some(s => s.length > 256 && Array.from(s).length > 256))) return '';
    return JSON.stringify({rows, accounts});
})()
"""

_PAGING = r"/^(?:(?:go to )?(?:[‹«←<]+ ?)?(?:(?:next|prev(?:ious)?|first|last)(?: page)?|page\s+[0-9]+(?:\s+of\s+[0-9]+)?)|(?:show|load|view|see) more)(?: ?[›»→>]+)?$/i"

_TABLE = r"""
    const expected = HEADERS, plain = c => c.colSpan === 1 && c.rowSpan === 1 && visible(c);
    let table;
    for (const candidate of document.querySelectorAll('table')) {
        if (!candidate.tHead || candidate.tHead.rows.length !== 1) continue;
        const cells = candidate.tHead.rows[0].cells;
        if (cells.length !== expected.length) continue;
        const headers = Array.from(cells);
        if (headers.every((cell, i) =>
            expected[i] === null ? /^Applies to(?:$|\s|…|\.\.\.)/.test(text(cell))
                                 : text(cell) === expected[i]) && headers.every(plain) && visible(candidate)) {
            if (table) return '';
            table = candidate;
        }
    }
    if (!table) return '';
    if (table.tFoot && table.tFoot.rows.length) return '';
    const total = table.getAttribute('aria-rowcount');
    const bodies = Array.from(table.tBodies);
    const shown = bodies.reduce((count, body) => count + body.rows.length, 0);
    // The declared total includes the header row. A partial table needs no further reads.
    if (shown > 32 || (total !== null && total !== String(shown + 1))) return '';
    if (table.closest('form,[aria-busy="true" i]') ||
        table.querySelector('form,input,textarea,select,[contenteditable],table,iframe,object,embed,[aria-busy="true" i],[role="progressbar"]')) return '';
    var accountControls;
    ACCOUNT_CHECK
    if (accountControls === undefined && (
        document.querySelectorAll('[aria-label*="pagination" i],a[rel~="next" i],a[rel~="prev" i]').length ||
        Array.from(document.querySelectorAll('[role="button"],button,input[type="button" i],input[type="submit" i],input[type="reset" i],a[href]')).some(b =>
            [text(b), clean(b.getAttribute('aria-label')),
             clean((b.tagName || '').toUpperCase() === 'INPUT' ? b.value : '')].some(v => PAGING.test(v))))) return '';
    for (const body of bodies) {
        for (const tr of Array.from(body.rows)) {
            // A partial table cannot prove which grant is first or depleted.
            const index = tr.getAttribute('aria-rowindex');
            if (!visible(tr) || (index !== null && index !== String(rows.length + 2))) return '';
            const cells = Array.from(tr.cells);
            if (cells.length !== expected.length || !cells.every(plain)) return '';
            const hiddenText = '[aria-hidden="true" i]';
            if (cells.some(c => c.querySelector(hiddenText) &&
                Array.from(c.querySelectorAll(hiddenText)).some(e => e.textContent.trim()))) return '';
            rows.push(cells.map(text));
        }
    }
""".replace("PAGING", _PAGING)

_BUTTONS = r"""
    var accountControls = Array.from(document.querySelectorAll('button,input[type="button" i],input[type="submit" i],input[type="reset" i],[role="button"],[aria-label*="pagination" i],a[rel~="next" i],a[rel~="prev" i],a[href]'));
    for (const b of accountControls) {
        const aria = b.getAttribute('aria-label') || '';
        const tag = (b.tagName || '').toUpperCase();
        if (/pagination/i.test(aria) ||
            (tag === 'A' && /(?:^|\s)(?:next|prev)(?:\s|$)/i.test(b.getAttribute('rel') || ''))) return '';
        // Only a button input shows its value; any other input holds what was typed.
        const name = tag === 'INPUT' ? (/^(?:button|submit|reset)$/i.test(b.type) && b.value || '').trim().replace(/\s+/g, ' ') : text(b);
        if ([name, aria && aria.trim().replace(/\s+/g, ' ')].some(v => PAGING.test(v))) return '';
        if (tag === 'A' && b.getAttribute('role') !== 'button') continue;
        // An open menu offers other accounts. Only a button outside it can name this one.
        const candidate = name && (name.length <= 128 || Array.from(name).length <= 128) &&
            !b.closest('form,table,[aria-busy="true" i],[role="menu"],[role="listbox"],[role="menuitem"],[role="option"]') &&
            !b.querySelector('form,iframe,object,embed,input,textarea,select,[contenteditable],[aria-busy="true" i]') &&
            // A decorative icon holds no text, so it cannot supply the name.
            !(b.querySelector('[aria-hidden="true" i]') &&
              Array.from(b.querySelectorAll('[aria-hidden="true" i]')).some(e => e.textContent.trim()));
        if (!candidate || !visible(b)) continue;
        accounts.push(name);
        if (accounts.length > 64) return '';
    }
""".replace("PAGING", _PAGING)

_METERS = r"""
    const labels = ALLOWED_LABELS;
    let dialog;
    for (const d of document.querySelectorAll('[role="dialog"]')) {
        if (Array.from(d.querySelectorAll('h1,h2,h3,h4,h5,h6,[role="heading"]'))
            .some(h => text(h) === 'Usage' && h.closest('[role="dialog"]') === d && visible(h)) && visible(d)) {
            if (dialog) return '';
            dialog = d;
        }
    }
    if (!dialog) return '';
    if (dialog.closest('form,[aria-busy="true" i]') || dialog.querySelector('[aria-busy="true" i],form div[role="meter"],[contenteditable] div[role="meter"]')) return '';
    const meterCounts = new Map();
    const countMeters = el => {
        if (!meterCounts.has(el))
            meterCounts.set(el, el.querySelectorAll('div[role="meter"]').length);
        return meterCounts.get(el);
    };
    for (const meter of Array.from(dialog.querySelectorAll('div[role="meter"]'))) {
        if (meter.closest('[role="dialog"]') !== dialog) continue;
        if (!visible(meter)) return '';
        const percent = clean(meter.getAttribute('aria-valuetext') || '');
        let p = meter, known = false, found = false;
        for (let depth = 0; depth < 5; depth++) {
            p = p.parentElement;
            // An element around two meters does not say whose name and reset it shows.
            if (!p || p === dialog || countMeters(p) !== 1 ||
                p.querySelector('form,iframe,object,embed,input,textarea,select,[contenteditable]')) break;
            const lines = (p.innerText || '').split(/\r?\n/).map(clean);
            const names = lines.filter(line => labels.includes(line));
            const resets = lines.filter(line => /^Resets\s/.test(line));
            // A known name counts even if its card is cut off, or its meter would go missing.
            if (names.length) known = true;
            if (names.length === 1 && resets.length === 1 && visible(p)) {
                found = true;
                const hiddenText = '[aria-hidden="true" i]';
                if (!percent || (p.querySelector(hiddenText) &&
                    Array.from(p.querySelectorAll(hiddenText)).some(e => e.textContent.trim()))) return '';
                rows.push([names[0], percent, resets[0]]);
                if (rows.length > 32) return '';
                break;
            }
        }
        if (known && !found) return '';
    }
""".replace("ALLOWED_LABELS", json.dumps(_LABELS))

# macOS JXA checks the foreground application before addressing it. Select
# again after the read to reject a focus change, navigation or switched tab.
_JXA = r"""
ObjC.import('AppKit');
function run(argv) {
    const page = FIXED_PAGE, allowed = FIXED_URLS;
    const chrome = argv[0] === 'chrome', urls = argv[1].split(' '), label = argv[2];
    const bundle = chrome ? 'com.google.Chrome' : 'com.apple.Safari';
    function foreground() {
        const front = $.NSWorkspace.sharedWorkspace.frontmostApplication;
        return !!front && ObjC.unwrap(front.bundleIdentifier) === bundle;
    }
    if (!foreground()) return '';
    const app = Application(bundle);
    if (!app.running()) return '';
    function current() {
        const windows = app.windows;
        if (!windows.length) return null;
        const win = windows[0];
        const tab = chrome ? win.activeTab : win.currentTab;
        if (!tab) return null;
        const url = tab.url();
        if (!foreground() || !urls.includes(url) || !allowed.includes(url)) return null;
        return {tab, url, window:win.id(), index:chrome ? tab.id() : tab.index()};
    }
    const before = current();
    if (!before) return '';
    const script = page.replace('EXPECTED_URL', () => JSON.stringify(before.url));
    const text = chrome ? before.tab.execute({javascript:script}) :
                          app.doJavaScript(script, {in:before.tab});
    if (typeof text !== 'string' || !text || text.length > 8192) return '';
    const after = current();
    if (!after || before.url !== after.url || before.window !== after.window || before.index !== after.index) return '';
    let data;
    try { data = JSON.parse(text); } catch (_) { return ''; }
    PROJECT_RESULT
}
"""

_MATCH = r"""
    if (!Array.isArray(data) || data.length > 32) return '';
    let match;
    for (const row of data) {
        if (Array.isArray(row) && row.length === 2 && row[0] === label) {
            if (match) return '';
            match = row;
        }
    }
    if (!match || typeof match[1] !== 'string' ||
        !/^[0-9$%,. ]{1,32}(?:used|remaining)?$/.test(match[1])) return '';
    return match[1];
"""
_ROWS = r"""
    if (!data || typeof data !== 'object' || !Array.isArray(data.rows)) return '';
    if (argv.length === 3) {
        if (!Array.isArray(data.accounts)) return '';
        let matches = 0;
        for (const name of data.accounts)
            if (name === label && ++matches > 1) return '';
        if (matches !== 1) return '';
    }
    return JSON.stringify(data.rows);
"""
def _program(result, page, urls):
    return (_JXA.replace("PROJECT_RESULT", result)
                .replace("FIXED_PAGE", json.dumps(page))
                .replace("FIXED_URLS", json.dumps(list(urls))))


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


_INVALID_URL = "Unsupported URL. Use an exact URL listed by --help and retry."

_INVALID_LABEL = ("Invalid label. Use 1 to 96 ASCII letters, digits, spaces or ()/._-; "
                  "start with a letter or digit and omit surrounding spaces.")


def _valid_label(label):
    return (isinstance(label, str) and label == label.strip() and
            bool(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9 ()/._-]{0,95}", label)))


def _read(browser, script, url, limit, *extra):
    if sys.platform != "darwin":
        raise _Problem("Reading the browser directly is only supported on macOS. Run this on a Mac and retry.")
    argv = ["/usr/bin/osascript", "-l", "JavaScript", "-e", script, "--", browser, url, *extra]
    try:
        with subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, env={"PATH": "/usr/bin:/bin"}) as process:
            # Drain the pipe while waiting: a valid result can exceed its capacity.
            # A producer past the bound is terminated by the same deadline as a hung one.
            data = bytearray()
            errors = []
            utf8_limit = limit * 3 + 1

            def stop():
                try:
                    process.kill()
                except ProcessLookupError:
                    pass

            def drain(pipe):
                try:
                    while len(data) <= utf8_limit and (chunk := os.read(pipe.fileno(), utf8_limit + 1 - len(data))):
                        data.extend(chunk)
                        if len(data) > utf8_limit:
                            stop()
                except OSError as error:
                    errors.append(error)
                    stop()

            deadline = time.monotonic() + 5
            reader = threading.Thread(target=drain, args=(process.stdout,), daemon=True)
            try:
                reader.start()
            except RuntimeError:  # Leaving Popen would wait for the child without a deadline.
                stop()
                raise _Problem("The computer could not start another thread, so the browser was not "
                               "read. Close some programs and retry.") from None

            try:
                status = process.wait(timeout=max(0, deadline - time.monotonic()))
                reader.join(max(0, deadline - time.monotonic()))
                if reader.is_alive():
                    raise subprocess.TimeoutExpired(argv, 5)
            except BaseException:  # Leaving Popen on an interrupt does not stop the child.
                stop()
                reader.join(0.1)
                # Closing a pipe still being read would let another file take its number.
                if reader.is_alive():
                    process.stdout = None
                raise
            if errors:
                raise errors[0]
            if status != 0 and len(data) <= utf8_limit:
                raise _ReadFailed()
    except OSError:
        raise _ReadFailed() from None
    if len(data) > utf8_limit:
        raise _Problem("The browser read returned more output than this reader allows. "
                       "Check the front tab and retry.")
    require(data.endswith(b"\n") and data.count(b"\n") == 1)
    try:
        result = data[:-1].decode("utf-8")
    except UnicodeDecodeError:
        result = None
    require(result and len(result.encode("utf-16-le")) // 2 <= limit)
    return result


_NO_OBSERVATION = (
    "No visible amount matched the case-sensitive label exactly once. "
    "Open the exact page given by --url in the front tab, keep that tab "
    "focused, check the exact label given by --label, and retry."
)


_DOLLARS = r"\$(0|[1-9][0-9]{0,12}|[1-9][0-9]{0,2}(?:,[0-9]{3}){1,4})(?:\.([0-9]{2}))?"


def _percentage(value):
    """The number and direction of a shown percentage up to 100, or None."""
    match = re.fullmatch(r"((?:0|[1-9][0-9]{0,2})(?:\.[0-9]{1,9})?)%(?: (used|remaining))?", value)
    if not match:
        return None
    percent = Fraction(match[1])
    return (percent, match[2]) if percent <= 100 else None


def read_visible(browser, url, label):
    if browser not in ("chrome", "safari"):
        raise ValueError("Unsupported browser. Use 'chrome' or 'safari'.")
    if url not in PAGES:
        raise ValueError(_INVALID_URL)
    if not _valid_label(label):
        raise ValueError(_INVALID_LABEL)
    try:
        # The page reads runs of spaces as one, so the label must too.
        value = _read(browser, _SCRIPT, url, 64, " ".join(label.split()))
        require(re.fullmatch(_DOLLARS, value) or _percentage(value))
        return value
    except Exception as error:
        message = _problem(error, "--url page", _NO_OBSERVATION)
    raise _Problem(message)


def capture_dashboard(browser: str, source: str, account=None) -> list[list[str]]:
    """Read visible grant rows or Claude Usage meters, without navigation.

    Optional account matching requires exactly one visible button with that
    text on a billing dashboard. It does not authenticate an organization.
    The caller must keep rows private and validate their meaning and dates.
    """
    if browser not in ("chrome", "safari"):
        raise ValueError("Unsupported browser. Use 'chrome' or 'safari'.")
    if not isinstance(source, str) or source not in _PROFILES:
        raise ValueError(f"Unsupported dashboard source. Use one of: {', '.join(sorted(_PROFILES))}.")
    if (source, account is not None) not in _PROGRAMS:
        raise ValueError(f"Account matching is not supported for {source}. Omit account and retry.")
    name = " ".join(account.split()) if isinstance(account, str) and account.isprintable() else ""
    if account is not None and (not name or len(account) > 128):
        raise ValueError("Invalid account name. Pass 1 to 128 printable characters.")
    extra = [name] if name else []
    try:
        url, width = _PROFILES[source]
        rows = json.loads(_read(browser, _PROGRAMS[source, account is not None], url, 8192, *extra))
        require(isinstance(rows, list) and 1 <= len(rows) <= 32)
        for row in rows:
            require(isinstance(row, list) and len(row) == width)
            require(all(isinstance(s, str) and s.isprintable() and len(s) <= 256 for s in row))
            if source == "claude":
                require(row[0] in _LABELS)
                require(re.fullmatch(
                    r"Resets (?:Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday) "
                    r"(?:[1-9]|1[0-2]):[0-5][0-9] [AP]M", row[2]))
                percent = _percentage(row[1])
                require(percent and percent[1] != "remaining")
            else:
                require(re.fullmatch(_DOLLARS + "(?: / " + _DOLLARS + ")?",
                                     row[2 if source == "openai" else 1]))
        if source == "claude":
            require(len({row[0] for row in rows}) == len(rows))
        return rows
    except Exception as error:
        message = _problem(error, "usage dashboard",
                           "No matching visible usage dashboard. Open the usage dashboard in the "
                           "front tab, check the account, wait for it to finish loading, and retry.")
    raise ValueError(message)


def remaining(value, args):
    dollars = re.fullmatch(_DOLLARS, value)
    percentage = _percentage(value)
    if args.limit_cents is not None:
        if percentage:
            raise _Problem("The visible value is a percentage. Check --label, or use "
                           "--percent-used or --percent-remaining, then retry.")
        require(dollars)
        cents = int(dollars[1].replace(",", "")) * 100 + int(dollars[2] or 0)
        if cents > args.limit_cents:
            raise _Problem("The visible balance exceeds --limit-cents. Check the original grant "
                           "and --limit-cents, then retry.")
        return cents * 10000 // args.limit_cents
    if dollars:
        raise _Problem("The visible value is a dollar amount. Check --label, or use "
                       "--limit-cents, then retry.")
    require(percentage)
    percent, shown = percentage
    direction = "used" if args.percent_used else "remaining"
    if shown not in (None, direction):
        raise _Problem(f"The visible percentage says {shown}, but --percent-{direction} "
                       "was selected. Check --label and the percentage direction, then retry.")
    return int((100 - percent if args.percent_used else percent) * 100)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        # These argparse messages name options only, never a typed value.
        if (message.startswith(("the following arguments are required: ", "one of the arguments ")) or
                (message.startswith("argument --") and message.endswith(": expected one argument"))):
            raise _Problem(f"The browser was not read: {message}. Add what is missing and retry.")
        if message.startswith("argument --reset-at: "):
            raise _Problem("The reset time is not a whole number, so the browser was not read. Set "
                           "--reset-at to a future Unix timestamp in seconds and retry.")
        if message.startswith("argument --limit-cents: invalid int value:"):
            raise _Problem("The grant limit is not a whole number, so the browser was not read. Set "
                           "--limit-cents to a whole number of cents and retry.")
        if message.startswith("argument --url: invalid choice:"):
            raise _Problem(_INVALID_URL)
        if message.startswith("argument --browser: invalid choice:"):
            raise _Problem("Unsupported browser. Use 'chrome' or 'safari' and retry.")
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
    parser.add_argument("--reset-at", required=True, type=int)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--limit-cents", type=int)
    mode.add_argument("--percent-used", action="store_true")
    mode.add_argument("--percent-remaining", action="store_true")
    args = parser.parse_args(argv)
    if not re.fullmatch(r"[A-Za-z0-9_-]{1,96}", args.window):
        raise _Problem("The window name is invalid, so the browser was not read. Set --window to "
                       "1 to 96 ASCII letters, digits, underscores or hyphens, then retry.")
    if not _valid_label(args.label):
        raise _Problem(_INVALID_LABEL)
    if args.limit_cents is not None and args.limit_cents > 10**14:
        raise _Problem("The grant limit exceeds 100000000000000 cents. Check the original grant "
                       "and enter --limit-cents in cents within that limit, then retry.")
    if args.limit_cents is not None and args.limit_cents < 1:
        raise _Problem("The grant limit must be at least 1 cent. Check the original grant "
                       "and enter --limit-cents in cents, then retry.")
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
        result = json.dumps(observe(argv), separators=(",", ":"))
    except Exception as error:
        problem = _problem(error, "--url page", _NO_OBSERVATION)
    else:
        try:
            require(sys.stdout)  # print() to a missing stream silently does nothing.
            print(result, flush=True)
            return 0
        except (OSError, ValueError):
            # Unwritten bytes stay buffered; flushing them again at exit would exit 120.
            sys.stdout = None
            problem = ("The observation could not be written to standard output. "
                       "Check the output stream and retry.")
    try:
        if sys.stderr:  # print(file=None) would write to stdout.
            print(problem, file=sys.stderr, flush=True)
    except (OSError, ValueError):
        sys.stderr = None
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
