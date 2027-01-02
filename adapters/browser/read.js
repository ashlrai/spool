// Chrome copies this function into an isolated world. Keep every dependency local.
function readDashboard(source, account, labels, offers) {
  "use strict";
  const dialog = '[role="dialog"]';
  const anyDialog = [dialog, "dialog", '[role="alertdialog"]'].join(",");
  const meter = 'div[role="meter"]';
  const unsafe = "input,textarea,select,[contenteditable],form,table,iframe,:popover-open";
  const heading = 'h1,h2,h3,h4,h5,h6,[role="heading"]';
  const busy = '[aria-busy="true"]';
  const group = 'div[role="group"]';
  const names = ["This week", "Claude Duet credit", "24-hour limit", "Fable", "Claude Fable"];
  const clean = text => text.trim().replace(/\s+/g, " ");
  const valid = text => !!text && text.length <= 256 && !/\p{C}/u.test(text);
  const text = el => clean(el.innerText ?? "");

  // The page cannot change during one synchronous read. Check each node once,
  // caching both visible and hidden subtrees from the top down.
  const hidden = '[hidden],[inert],[aria-hidden="true"],[contenteditable]';
  const visible = new Map();
  const outcomes = new Map();

  // A dedicated tab can be inactive or scrolled. Still require rendered elements.
  function rendered(el) {
    if (outcomes.has(el)) return outcomes.get(el);
    const path = [];
    let p = el;
    for (; p && !visible.has(p); p = p.parentElement) path.push(p);
    let ok = !p || visible.get(p);
    while (path.length) {
      const node = path.pop();
      ok = ok && !node.matches(hidden);
      if (ok) {
        const css = getComputedStyle(node);
        ok = css.visibility === "visible" && css.display !== "none" &&
          css.contentVisibility !== "hidden" && Number(css.opacity) !== 0;
      }
      visible.set(node, ok);
    }
    if (ok) {
      const r = el.getBoundingClientRect();
      ok = r.width > 0 && r.height > 0;
    }
    outcomes.set(el, ok);
    return ok;
  }

  function knownHidden(el) {
    const path = [];
    let p = el.parentElement;
    for (; p && !visible.has(p); p = p.parentElement) path.push(p);
    if (!p || visible.get(p)) return false;
    for (const node of path) visible.set(node, false);
    return true;
  }

  // Check the displayed grammar here. The native normalizer owns calendar,
  // time zone, grant selection and exact arithmetic.
  function balance(value, separator) {
    const pair = value.split(separator);
    const dollars = /^\$(?:0|[1-9]\d{0,9}|[1-9]\d{0,2}(?:,\d{3}){1,3})(?:\.\d{2})?$/;
    if (pair.length !== 2 || !pair.every(v => dollars.test(v))) return null;
    const [left, total] = pair.map(v => Number(v.slice(1).replace(/,/g, "")));
    return total > 0 && left <= total ? left : null;
  }

  // What a meter says was used, in percent or dollars, or null for any other text.
  function used(value) {
    const pct = /^(\d{1,3}(?:\.\d{1,6})?)% used$/.exec(value);
    if (pct) return Number(pct[1]) <= 100 ? Number(pct[1]) : null;
    return value.endsWith(" USD used") ? balance(value.slice(0, -9), " / ") : null;
  }

  function inside(el, blocked) {
    if (blocked.size === 1) return false;
    const path = [];
    let p = el;
    for (; p && !blocked.has(p); p = p.parentElement) path.push(p);
    const hit = !!(p && blocked.get(p));
    for (const node of path) blocked.set(node, hit);
    return hit;
  }

  // Read fixed labels, never the dialog body. A weekly reset row and a
  // matching banner are two views of the same benefit.
  function bonus(rows, nodes, under, blocked) {
    const item = [], promos = [];
    let itemAt = -1;
    for (let i = 0; i < nodes.length; i++) {
      const g = nodes[i];
      if (!g.matches(group)) continue;
      const title = g.getAttribute("aria-label");
      const target = title === "Weekly reset" ? item :
        title === "2x usage and a free reset" ? promos : null;
      if (target && !under.has(g) && !inside(g, blocked) && rendered(g)) {
        if (target === item) itemAt = i;
        target.push(g);
      }
    }
    if (item.length > 1 || promos.length > 1) return null;
    let weekly_reset = "", boost_until = "", claim_by = "";
    if (item.length) {
      const matches = item[0].innerText.split(/\r?\n/).map(clean).filter(s =>
        /^Expires [A-Za-z]{3} [0-9]{1,2}, (?:0?[1-9]|1[0-2]):[0-5][0-9] [AP]M [A-Z]{2,6}(?:[+-][0-9:]{1,5})?$/.test(s));
      if (matches.length === 1) {
        let controls = 0;
        // Dialog nodes are in tree order, so descendants of the group follow it contiguously.
        for (let i = itemAt + 1; i < nodes.length && item[0].contains(nodes[i]); i++) {
          const b = nodes[i];
          if (b.matches("button") && !inside(b, blocked) && rendered(b) && !b.disabled &&
              b.getAttribute("aria-disabled") !== "true" &&
              (text(b) === "Reset for free" || b.getAttribute("aria-label") === "Reset for free Weekly reset") &&
              ++controls > 1) break;
        }
        if (controls === 1) weekly_reset = matches[0].slice(8);
      }
    }
    if (promos.length) {
      const match = /(?:^| )As a holiday gift, you get up to 2x usage until ([A-Za-z]{3} [0-9]{1,2}, (?:0?[1-9]|1[0-2])(?::[0-5][0-9])? [AP]M PT), plus a limit reset to use by ([A-Za-z]{3} [0-9]{1,2}, (?:0?[1-9]|1[0-2]):[0-5][0-9] [AP]M [A-Z]{2,6}(?:[+-][0-9:]{1,5})?)\./.exec(text(promos[0]));
      if (match) [, boost_until, claim_by] = match;
    }
    return { rows, weekly_reset, boost_until, claim_by };
  }

  function usage() {
    if ((account != null && account !== "") || (!offers && !labels.length) ||
        new Set(labels).size !== labels.length || !labels.every(label => names.includes(label))) return null;
    const needed = offers ? [...new Set([...labels, "This week"])] : labels;
    // Never examine chat text, including on /new. Start only at an open dialog.
    // One pass per dialog finds every node the read may look at. The ancestors
    // of unsafe controls and nested dialogs are kept so reads never pull their text.
    const exclude = [unsafe, anyDialog].join(",");
    const pass = [heading, busy, meter, exclude, ...(offers ? [group, "button"] : [])].join(",");
    const looks = [...document.querySelectorAll(dialog)].filter(d => rendered(d) && !d.closest(unsafe)).map(d => {
      const nodes = [...d.querySelectorAll(pass)];
      const under = new Set();
      const blocked = new Map([[d, false]]);
      for (const u of nodes) {
        if (u.matches(exclude)) {
          blocked.set(u, true);
          for (let p = u; p && p !== d; p = p.parentElement) {
            if (under.has(p)) break;
            under.add(p);
          }
        }
      }
      return { d, nodes, under, blocked };
    });
    const matches = looks.filter(({ nodes, under, blocked }) => nodes.some(h =>
      h.matches(heading) && !under.has(h) && !inside(h, blocked) && rendered(h) && text(h) === "Usage"));
    if (matches.length !== 1 || matches[0].d.closest(busy) || matches[0].nodes.some(n => n.matches(busy))) return null;
    const { d: panel, nodes, under, blocked } = matches[0];
    const meters = nodes.filter(n => n.matches(meter));
    if (meters.length > 32) return null;
    // Count meters per ancestor once so unrequested cards do not rescan shared containers.
    const counts = new Map();
    const deep = [];
    for (const bar of meters) {
      counts.set(bar, counts.has(bar) ? null : bar);
      let p = bar, depth = 0;
      for (; depth < 5; depth++) {
        p = p.parentElement;
        if (!p || p === panel) break;
        const seen = counts.get(p);
        if (seen === null) break;
        counts.set(p, seen ? null : bar);
      }
      if (depth === 5) deep.push(bar);
    }
    const found = new Map();
    let next = 0;
    for (const bar of meters) {
      const before = deep[next - 1];
      if (deep[next] === bar) next++;
      const after = deep[next];
      if (inside(bar, blocked) || !rendered(bar)) continue;
      let p = bar, pending = null, value;
      for (let depth = 0; depth < 5; depth++) {
        p = p.parentElement;
        // A wrapper spans consecutive meters in document order. If the cap missed
        // another meter inside it, the nearest capped one on that side is inside too.
        if (!p || p === panel || counts.get(p) !== bar || under.has(p) ||
            (before && p.contains(before)) || (after && p.contains(after))) break;
        if (!rendered(p)) continue;
        const lines = p.innerText.split(/\r?\n/).map(clean);
        const keys = lines.filter(line => names.includes(line));
        const resets = lines.filter(line => /^Resets\b/.test(line));
        if (!keys.some(k => needed.includes(k))) continue;
        if (keys.length !== 1 || resets.length > 1 || found.has(keys[0])) return null;
        value ??= clean(bar.getAttribute("aria-valuetext") || "");
        pending = resets.length ? null : keys[0];
        if (pending) continue;
        if (used(value) === null) return null;
        if (!/^Resets (?:at|Mon(?:day)?|Tue(?:sday)?|Wed(?:nesday)?|Thu(?:rsday)?|Fri(?:day)?|Sat(?:urday)?|Sun(?:day)?) (?:0?[1-9]|1[0-2]):[0-5]\d [AP]M$/.test(resets[0])) return null;
        found.set(keys[0], [keys[0], value, resets[0]]);
        break;
      }
      if (!pending) continue;
      // The time of a limit starts with its first use, and until then the page names no end.
      // Any other partial card must not be masked by a second card with the same label.
      if (used(value) !== 0) return null;
      found.set(pending, [pending, value, ""]);
    }
    // Claude can take a card of Duet away. While the week still stands there, this is the page
    // and the other limits count.
    if (found.size !== needed.length && !(labels.includes("This week") && found.has("This week"))) return null;
    const there = list => list.map(label => found.get(label)).filter(Boolean);
    const rows = there(labels);
    if (!offers) return rows;
    const offer = bonus(there(needed), nodes, under, blocked);
    return offer && { rows, offer };
  }

  function turnsPage(b, label = text(b)) {
    return [label, clean(b.getAttribute("aria-label") || "")].some(v =>
      /^(?:(?:go to )?(?:next|previous|first|last)(?: page)?|(?:go to )?page \d+(?: of \d+)?|(?:show|load) more)$/i.test(v));
  }

  function matchesAccount(tableButtons) {
    const wanted = typeof account === "string" ? clean(account) : "";
    if (!valid(wanted) || wanted.length > 128) return false;
    const button = 'button,[role="button"]';
    const excluded = [
      unsafe, anyDialog, busy,
      '[role="menu"]', '[role="listbox"]', '[role="menuitem"]',
      '[role="menuitemradio"]', '[role="menuitemcheckbox"]', '[role="option"]',
    ].join(",");
    const controls = document.querySelectorAll(tableButtons ? button + ',a[href],[role="link"]' : button);
    let count = 0, checked = 0;
    const owners = new Map();
    for (const b of controls) {
      // An earlier control may already have shown that a shared ancestor is hidden.
      if (knownHidden(b)) continue;
      if (++checked > 64) return false;
      const container = b.closest("form,table");
      if (!container) {
        if (!rendered(b)) continue;
        const label = text(b);
        if (tableButtons && turnsPage(b, label)) return false;
        // An account switcher can list organizations other than the active one.
        if (label === wanted && (!tableButtons || b.matches(button)) &&
            !b.closest(excluded) && !b.querySelector(excluded)) count++;
      } else if (tableButtons) {
        let owner = owners.get(container);
        if (owner === undefined) {
          // grants() rejects nested tables.
          for (let p = container; p; p = p.parentElement) {
            if (p.matches("form")) {
              owner = null;
              break;
            }
            if (p.matches("table")) owner = p;
          }
          owners.set(container, owner);
        }
        if (owner) tableButtons.push([owner, b]);
        else if (rendered(b) && turnsPage(b)) return false;
      }
    }
    return count === 1;
  }

  function weekly() {
    if (labels.length !== 1 || labels[0] !== "weekly" || !matchesAccount(null)) return null;
    const label = "Weekly included usage";
    const sections = [...document.querySelectorAll('div[role="region"]')].filter(el =>
      el.getAttribute("aria-label") === label && rendered(el));
    if (sections.length !== 1) return null;
    const section = sections[0];
    if (section.closest([unsafe, anyDialog, busy].join(","))) return null;
    const exclude = [unsafe, anyDialog, '[role="region"]', busy, '[role="progressbar"]'].join(",");
    const nodes = [...section.querySelectorAll(exclude + ',[role="meter"]')];
    if (nodes.some(n => n.matches(exclude))) return null;
    const bars = nodes.filter(rendered);
    if (bars.length !== 1 || bars[0].getAttribute("aria-label") !== label ||
        bars[0].getAttribute("aria-valuemin") !== "0" || bars[0].getAttribute("aria-valuemax") !== "100") return null;
    const amount = bars[0].getAttribute("aria-valuenow");
    const value = bars[0].getAttribute("aria-valuetext");
    if (!/^(?:0|[1-9]\d?|100)$/.test(amount) || value !== amount + "% used") return null;
    const resets = section.innerText.split(/\r?\n/).map(clean).filter(line => /^Resets\b/.test(line));
    if (resets.length !== 1 || !/^Resets [A-Z][a-z]{2} \d{1,2}, \d{4} \(UTC\)$/.test(resets[0])) return null;
    return [["weekly", value, resets[0]]];
  }

  function grants() {
    const tableButtons = [];
    if ((labels.length && (labels.length !== 1 || labels[0] !== "credit")) || !matchesAccount(tableButtons)) return null;
    const openai = source === "openai";
    const headers = openai ? ["Received", "State", "Balance", "Expires"] :
      ["Name", "Remaining balance", null, "Expires on", "Date granted"];
    const tables = [...document.querySelectorAll("table")].filter(table => {
      if (!rendered(table) || table.parentElement?.closest(unsafe) ||
          table.tHead?.rows.length !== 1) return false;
      const cells = [...table.tHead.rows[0].cells];
      return cells.length === headers.length && cells.every((cell, i) =>
        rendered(cell) && cell.colSpan === 1 && cell.rowSpan === 1 &&
        !cell.querySelector(unsafe) && (headers[i] === null ?
          /^Applies to(?:$|\s|…|\.\.\.)/.test(text(cell)) : text(cell) === headers[i]));
    });
    if (tables.length !== 1) return null;
    const table = tables[0];
    const pageLink = el => (el.getAttribute("rel") || "").split(/\s+/).some(token => /^(?:next|prev|first|last)$/i.test(token));
    if (table.closest(anyDialog + "," + busy) ||
        table.querySelector([unsafe, busy, anyDialog, '[role="progressbar"]'].join(",")) ||
        [...document.querySelectorAll('[aria-label*="pagination" i],a[rel]')].some(el =>
          (el.matches('[aria-label*="pagination" i]') || pageLink(el)) && rendered(el)) ||
        tableButtons.some(([owner, b]) => owner === table && rendered(b) && turnsPage(b))) return null;
    const rows = [];
    const deadlines = new Set();
    let hasCredit = false;
    const date = /^[A-Z][a-z]{2} \d{1,2}, \d{4}(?:, (?:0?[1-9]|1[0-2]):[0-5]\d [AP]M [A-Z]{2,6}(?:[+-][0-9:]{1,5})?)?$/;
    for (const body of table.tBodies) {
      for (const tr of body.rows) {
        const cells = [...tr.cells];
        const index = tr.getAttribute("aria-rowindex");
        if (index !== null && index !== String(rows.length + 2)) return null;
        if (rows.length >= 32 || !rendered(tr) || cells.length !== headers.length ||
            !cells.every(c => rendered(c) && c.colSpan === 1 && c.rowSpan === 1)) return null;
        const row = cells.map(text);
        if (!row.every(valid) || row.some(v => /^(?:loading(?:\.\.\.|…)?|\.\.\.|…)$/i.test(v)) ||
            rows.some(old => row.every((v, i) => old[i] === v))) return null;
        if (openai && !["Active", "Expired", "Inactive"].includes(row[1])) return null;
        // A row that gives no work still reaches the host. Keep other page text out of it.
        if (openai && (!date.test(row[0]) || !(date.test(row[3]) || /^(?:[-–—]|Never|None|N\/A)$/.test(row[3])))) return null;
        const left = openai ? balance(row[2], " / ") : balance(row[1], " of ");
        if (left === null) return null;
        if (!openai && !/^(?:API|Batch API)(?:, (?:API|Batch API))*$/.test(row[2])) return null;
        if (!openai || row[1] === "Active") {
          // Keep complete rows for native calendar and scope checks. Multiple
          // tranches may share a label, but identical deadlines are ambiguous.
          const key = JSON.stringify([openai ? "credit" : row[0], row[3]]);
          if (!date.test(row[3]) || !date.test(openai ? row[0] : row[4]) || deadlines.has(key)) return null;
          deadlines.add(key);
          if (left > 0) hasCredit = true;
        }
        rows.push(row);
      }
    }
    const total = table.getAttribute("aria-rowcount");
    if (total !== null && total !== String(rows.length + 1)) return null;
    // Nothing left is still a verified page. The worker says so.
    return hasCredit ? rows : [];
  }

  try {
    if (window !== top || document.readyState !== "complete" || !Array.isArray(labels)) return null;
    const url = location.href;
    if (source === "claude") {
      if (!["https://claude.ai/settings/usage", "https://claude.ai/new#settings/usage", "https://claude.ai/new"].includes(url)) return null;
    } else if (source === "grok") {
      if (url !== "https://grok.com/dashboard/usage") return null;
    } else if (source === "anthropic") {
      if (url !== "https://platform.claude.com/spending/billing") return null;
    } else if (source !== "openai" || url !== "https://platform.openai.com/settings/organization/billing/credit-grants") return null;
    const rows = source === "claude" ? usage() : source === "grok" ? weekly() : grants();
    return rows && location.href === url && new TextEncoder().encode(JSON.stringify(rows)).length <= 8192 ? rows : null;
  } catch {
    return null;
  }
}

if (typeof module !== "undefined") module.exports = { readDashboard };
