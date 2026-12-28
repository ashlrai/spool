// Chrome copies this function into an isolated world. Keep every dependency local.
function readDashboard(source, account, labels, offers) {
  "use strict";
  const dialog = '[role="dialog"]';
  const modal = 'dialog,[role="dialog"],[role="alertdialog"]';
  const meter = 'div[role="meter"]';
  const unsafe = 'input,textarea,select,output,[contenteditable],[role="textbox"],[role="searchbox"],[role="combobox"],[role="listbox"],form,table,iframe';
  const heading = 'h1,h2,h3,h4,h5,h6,[role="heading"]';
  const busy = '[aria-busy="true"]';
  // Nothing inside these belongs to the page around them.
  const foreign = [unsafe, modal, 'progress', '[role="progressbar"]'].join(",");
  // Never part of an account label, a weekly region or a grant table.
  const barred = foreign + "," + busy;
  const clickable = 'button,a,[role="button"],[role="link"],summary';
  const group = 'div[role="group"]';
  const names = ["This week", "Claude Duet credit", "24-hour limit", "Fable", "Claude Fable"];
  const clean = text => text.trim().replace(/\s+/g, " ");
  const valid = text => !!text && text.length <= 256 && !/\p{C}/u.test(text);
  const texts = new Map();
  const text = el => {
    if (!texts.has(el)) texts.set(el, clean(el.innerText ?? ""));
    return texts.get(el);
  };
  const fromControl = (el, ...lines) => {
    for (const control of el.querySelectorAll(clickable)) {
      if (lines.some(line => text(control).includes(line))) return true;
    }
    return false;
  };

  // The page cannot change during one synchronous read. Check each node once,
  // caching both visible and hidden subtrees from the top down.
  const hidden = '[hidden],[inert],[aria-hidden="true"],[contenteditable]';
  const visible = new Map();
  const outcomes = new Map();
  const controlled = new Set();
  const nearestControl = new Map();
  const controlAncestor = el => {
    if (nearestControl.has(el)) return nearestControl.get(el);
    const path = [];
    let p = el;
    for (; p && !nearestControl.has(p) && !p.matches(clickable); p = p.parentElement) path.push(p);
    let hit = null;
    if (p) hit = nearestControl.has(p) ? nearestControl.get(p) : p;
    if (p && !nearestControl.has(p)) nearestControl.set(p, hit);
    for (const node of path) nearestControl.set(node, hit);
    return hit;
  };

  // A dedicated tab can be inactive or scrolled. Still require rendered elements.
  function rendered(el) {
    if (outcomes.has(el)) return outcomes.get(el);
    const path = [];
    let p = el;
    for (; p && !visible.has(p); p = p.parentElement) path.push(p);
    let ok = !p || visible.get(p);
    let control = controlled.has(p);
    for (let i = path.length - 1; i >= 0; i--) {
      const node = path[i];
      if (source === "claude" && (control || node.matches(clickable))) {
        control = true;
        controlled.add(node);
      }
      if (ok) {
        if (node.matches(hidden)) {
          ok = false;
        } else {
          const css = getComputedStyle(node);
          ok = css.visibility === "visible" && css.display !== "none" &&
            css.contentVisibility !== "hidden" && Number(css.opacity) !== 0;
        }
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

  // Check the displayed grammar here. The native normalizer owns calendar,
  // time zone, grant selection and exact arithmetic.
  function balance(value, separator) {
    const pair = value.split(separator);
    const dollars = /^\$(?:0|[1-9]\d{0,9}|[1-9]\d{0,2}(?:,\d{3}){1,3})(?:\.\d{2})?$/;
    if (pair.length !== 2 || !pair.every(v => dollars.test(v))) return null;
    const [left, total] = pair.map(v => Number(v.slice(1).replace(/,/g, "")));
    return total > 0 && left <= total ? left : null;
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
    let item = null, itemAt = -1, promo = null, promoAt = -1;
    for (let i = 0; i < nodes.length; i++) {
      const g = nodes[i];
      if (!g.matches(group)) continue;
      const title = g.getAttribute("aria-label");
      const isItem = title === "Weekly reset";
      if (!isItem && title !== "2x usage and a free reset") continue;
      if (controlAncestor(g) || under.has(g) || inside(g, blocked) || !rendered(g)) continue;
      if (isItem) {
        if (item) return null;
        item = g;
        itemAt = i;
      } else {
        if (promo) return null;
        promo = g;
        promoAt = i;
      }
    }
    let weekly_reset = "", boost_until = "", claim_by = "";
    if (item) {
      const controls = [], buttons = [];
      // querySelectorAll returns tree order, so a group's descendants are contiguous.
      for (let i = itemAt + 1; i < nodes.length; i++) {
        const b = nodes[i];
        if (!item.contains(b)) break;
        if (!b.matches(clickable)) continue;
        buttons.push(b);
        if (b.matches("button") && !inside(b, blocked) && rendered(b) && !b.disabled && !b.closest('[aria-disabled="true"]') &&
            (text(b) === "Reset for free" ||
             (!text(b) && b.getAttribute("aria-label") === "Reset for free Weekly reset"))) {
          if (controls.push(b) > 1) break;
        }
      }
      const matches = controls.length === 1 ? item.innerText.split(/\r?\n/).map(clean).filter(s =>
        /^Expires [A-Za-z]{3} [0-9]{1,2}, (?:0?[1-9]|1[0-2]):[0-5][0-9] [AP]M [A-Z]{2,6}(?:[+-][0-9:]{1,5})?$/.test(s)) : [];
      if (matches.length === 1 && !buttons.some(b => text(b).includes(matches[0]))) {
        weekly_reset = matches[0].slice(8);
      }
    }
    // innerText keeps transparent and aria-hidden text, so check unseen controls too.
    if (promo) {
      let hasControl = false;
      for (let i = promoAt + 1; i < nodes.length; i++) {
        const b = nodes[i];
        if (!promo.contains(b)) break;
        if (b.matches(clickable) && (rendered(b) || (text(b) && text(promo).includes(text(b))))) {
          hasControl = true;
          break;
        }
      }
      if (!hasControl) {
        const match = /(?:^| )As a holiday gift, you get up to 2x usage until ([A-Za-z]{3} [0-9]{1,2}, (?:0?[1-9]|1[0-2])(?::[0-5][0-9])? [AP]M PT), plus a limit reset to use by ([A-Za-z]{3} [0-9]{1,2}, (?:0?[1-9]|1[0-2]):[0-5][0-9] [AP]M [A-Z]{2,6}(?:[+-][0-9:]{1,5})?)\./.exec(text(promo));
        if (match) [, boost_until, claim_by] = match;
      }
    }
    return { rows, weekly_reset, boost_until, claim_by };
  }

  function usage() {
    const requested = labels;
    if ((account != null && account !== "") || (!offers && !requested.length) ||
        new Set(requested).size !== requested.length || !requested.every(label => names.includes(label))) return null;
    if (offers) labels = [...new Set([...requested, "This week"])];
    // Never examine chat text, including on /new. Start only at an open dialog.
    // One pass per dialog finds every node the read may look at. The ancestors
    // of an unsafe control are kept, so no meter climbs with a search of its own.
    const pass = [heading, busy, meter, foreign].join(",") +
      (offers ? "," + group + "," + clickable : "");
    const matches = [];
    for (const d of document.querySelectorAll(dialog)) {
      if (d.closest(unsafe + ',progress,[role="alertdialog"],[role="progressbar"]') ||
          d.parentElement?.closest('dialog')) continue;
      const nodes = [...d.querySelectorAll(pass)];
      const under = new Set();
      const blocked = new Map([[d, false]]);
      for (const u of nodes) {
        if (!u.matches(foreign)) continue;
        blocked.set(u, true);
        for (let p = u; p && p !== d && !under.has(p); p = p.parentElement) under.add(p);
      }
      if (!nodes.some(h =>
        h.matches(heading) && !under.has(h) && !inside(h, blocked) && rendered(h) && !controlled.has(h) && text(h) === "Usage" &&
        !fromControl(h, "Usage"))) continue;
      if (!rendered(d)) continue;
      if (matches.push({ d, nodes, under, blocked }) > 1) return null;
    }
    if (matches.length !== 1 || matches[0].d.closest(busy) || matches[0].nodes.some(n => n.matches(busy))) return null;
    const { d: panel, nodes, under, blocked } = matches[0];
    const meters = nodes.filter(n => n.matches(meter));
    if (meters.length > 32) return null;
    // Count meters per ancestor once so unrequested cards do not rescan shared containers.
    const counts = new Map();
    const deep = [];
    const wrappers = new Map();
    for (const bar of meters) {
      counts.set(bar, counts.has(bar) ? null : bar);
      const chain = [];
      wrappers.set(bar, chain);
      let p = bar, depth = 0;
      for (; depth < 5; depth++) {
        p = p.parentElement;
        if (!p || p === panel) break;
        const seen = counts.get(p);
        if (seen === null) break;
        counts.set(p, seen ? null : bar);
        chain.push(p);
      }
      if (depth === 5) deep.push(bar);
    }
    // The outermost wrapper of one meter holds the text of all inner ones. Without
    // a requested label there, nothing else about that meter needs measuring.
    const asked = bar => {
      let outer = null;
      for (const p of wrappers.get(bar)) {
        if (counts.get(p) !== bar) break;
        outer = p;
      }
      if (!outer) return false;
      const all = text(outer);
      return !all || labels.some(label => all.includes(label));
    };
    const found = new Map();
    for (const bar of meters) {
      if (inside(bar, blocked) || !asked(bar) || !rendered(bar)) continue;
      let p = bar, pending = false;
      for (let depth = 0; depth < 5; depth++) {
        p = p.parentElement;
        if (!p || p === panel || counts.get(p) !== bar) break;
        if (!rendered(p)) continue;
        const lines = (p.innerText ?? "").split(/\r?\n/).map(clean);
        const keys = lines.filter(line => names.includes(line));
        const resets = lines.filter(line => /^Resets\b/.test(line));
        if (!keys.some(k => labels.includes(k))) continue;
        // The cap can miss a deep meter, so check only capped meters against a reached wrapper.
        if (deep.some(m => m !== bar && p.contains(m))) break;
        // A requested card that holds an unsafe or loading part is partial too.
        if (under.has(p) || controlled.has(bar)) return null;
        if (keys.length !== 1 || resets.length > 1 || found.has(keys[0])) return null;
        pending = !resets.length;
        if (pending) continue;
        const value = clean(bar.getAttribute("aria-valuetext") || "");
        const pct = /^((?:0|[1-9]\d{0,2})(?:\.\d{1,6})?)% used$/.exec(value);
        if (pct ? Number(pct[1]) > 100 :
            !value.endsWith(" USD used") || balance(value.slice(0, -9), " / ") === null) return null;
        if (!/^Resets (?:at|Mon(?:day)?|Tue(?:sday)?|Wed(?:nesday)?|Thu(?:rsday)?|Fri(?:day)?|Sat(?:urday)?|Sun(?:day)?) (?:0?[1-9]|1[0-2]):[0-5]\d [AP]M$/.test(resets[0])) return null;
        if (fromControl(p, keys[0], resets[0])) return null;
        found.set(keys[0], [keys[0], value, resets[0]]);
        break;
      }
      // A partial card must not be masked by a second card with the same label.
      if (pending) return null;
    }
    if (found.size !== labels.length) return null;
    const rows = requested.map(label => found.get(label));
    if (!offers) return rows;
    const offer = bonus(labels.map(label => found.get(label)), nodes, under, blocked);
    return offer && { rows, offer };
  }

  function turnsPage(b, label = text(b)) {
    return [label, clean(b.getAttribute("aria-label") || "")].some(v =>
      /^(?:(?:go to )?(?:next|prev(?:ious)?|first|last)(?: page)?|go to page 1|(?:go to )?page (?:[2-9]|[1-9]\d+)|(?:show|load) more(?: rows)?)$/i.test(v));
  }

  const pageLink = el => (el.getAttribute("rel") || "").split(/\s+/).some(token => /^(?:next|prev(?:ious)?)$/i.test(token));

  function scanAccountControls(table) {
    const wanted = typeof account === "string" ? clean(account) : "";
    if (!valid(wanted) || wanted.length > 128) return null;
    const button = 'button,[role="button"]';
    const control = table ? clickable : button;
    const paging = '[aria-label*="pagination" i],a[rel]';
    const controls = document.querySelectorAll(table ? control + "," + paging : control);
    const inTable = new Set();
    const containers = new Map();
    let controlCount = 0;
    let count = 0;
    const owners = new Map();
    for (const b of controls) {
      const isPaging = table && b.matches(paging);
      const isControl = !table || !isPaging || b.matches(control);
      if (isControl && ++controlCount > 64) return null;
      if (isPaging && (b.matches('[aria-label*="pagination" i]') || pageLink(b)) &&
          rendered(b)) return null;
      if (!isControl) continue;
      if (!table && text(b) !== wanted) continue;
      const container = b.closest("form,table");
      if (table && container) {
        if (!containers.has(container)) containers.set(container, table.contains(container));
        if (containers.get(container)) inTable.add(b);
      }
      if (!container) {
        const label = text(b);
        const pagingControl = table && turnsPage(b, label);
        const accountControl = label === wanted && (!table || b.matches(button));
        if (!pagingControl && !accountControl) continue;
        if (!rendered(b)) continue;
        if (pagingControl) return false;
        const hit = b.querySelector(barred) || b.closest(barred);
        if (hit?.closest(busy) || (hit && b.querySelector(busy))) return null;
        if (!hit && ++count > 1) return null;
      } else if (table) {
        if (!owners.has(container)) {
          let owner = container.closest("form");
          for (let p = container; !owner && p; p = p.parentElement) if (p === table) owner = p;
          owners.set(container, owner);
        }
        if (owners.get(container) && rendered(b) && turnsPage(b)) return null;
      }
    }
    return count === 1 ? inTable : null;
  }

    function singleRendered(nodes, label) {
    let found = null;
    for (const node of nodes) {
      if ((label && node.getAttribute("aria-label") !== label) || !rendered(node)) continue;
      if (found) return null;
      found = node;
    }
    return found;
  }

  function weekly() {
    if (labels.length !== 1 || labels[0] !== "weekly" || scanAccountControls(null) === null) return null;
    const label = "Weekly included usage";
    const section = singleRendered(document.querySelectorAll('div[role="region"]'), label);
    if (!section) return null;
    if (section.closest(barred) || section.querySelector(barred + ',[role="region"]')) return null;
    const bar = singleRendered(section.querySelectorAll('[role="meter"]'));
    if (!bar || bar.closest(clickable) || bar.getAttribute("aria-label") !== label ||
        bar.getAttribute("aria-valuemin") !== "0" || bar.getAttribute("aria-valuemax") !== "100") return null;
    const amount = bar.getAttribute("aria-valuenow");
    const value = bar.getAttribute("aria-valuetext");
    if (!/^(?:0|[1-9]\d?|100)$/.test(amount) || value !== amount + "% used") return null;
    const resets = section.innerText.split(/\r?\n/).map(clean).filter(line => /^Resets\b/.test(line));
    if (resets.length !== 1 || !/^Resets [A-Z][a-z]{2} \d{1,2}, \d{4} \(UTC\)$/.test(resets[0])) return null;
    if (fromControl(section, resets[0])) return null;
    return [["weekly", value, resets[0]]];
  }

  function grantCell(cell, i) {
    const index = cell.getAttribute("aria-colindex");
    if (i === 0) {
      const start = cell.parentElement.getAttribute("aria-colindex");
      if (start !== null && start !== "1") return false;
    }
    return (index === null || index === String(i + 1)) &&
      rendered(cell) && cell.colSpan === 1 && cell.rowSpan === 1;
  }

  function grants() {
    if (labels.length && (labels.length !== 1 || labels[0] !== "credit")) return null;
    const openai = source === "openai";
    const headers = openai ? ["Received", "State", "Balance", "Expires"] :
      ["Name", "Remaining balance", null, "Expires on", "Date granted"];
    const tables = [];
    for (const table of document.querySelectorAll("table")) {
      if (table.tHead?.rows.length !== 1 || table.tHead.rows[0].cells.length !== headers.length) continue;
      if (!rendered(table) || table.matches(modal + ',[role="textbox"],[role="searchbox"],[role="combobox"],[role="listbox"],[role="progressbar"]') ||
          table.parentElement?.closest(foreign)) continue;
      const cells = [...table.tHead.rows[0].cells];
      if (cells.every((cell, i) =>
        grantCell(cell, i) && !cell.querySelector(unsafe + "," + modal) && (headers[i] === null ?
          /^Applies to(?:$|\s|…|\.\.\.)/.test(text(cell)) : text(cell) === headers[i]))) {
        if (tables.push(table) > 1) return null;
      }
    }
    if (tables.length !== 1) return null;
    const table = tables[0];
    if (table.tFoot?.rows.length) return null;
    const columns = table.getAttribute("aria-colcount");
    if (columns !== null && columns !== String(headers.length)) return null;
    const index = table.tHead.rows[0].getAttribute("aria-rowindex");
    if (index !== null && index !== "1") return null;
    const count = [...table.tBodies].reduce((total, body) => total + body.rows.length, 0);
    const total = table.getAttribute("aria-rowcount");
    if (count > 32 || table.rows.length !== count + 1 ||
        (total !== null && total !== String(count + 1))) return null;
    if (table.closest(busy + "," + clickable) || table.querySelector(barred)) return null;
    const tableControls = scanAccountControls(table);
    if (!tableControls) return null;
    const controls = new Map();
    for (const control of tableControls) {
      const cell = control.closest("td,th");
      if (!controls.has(cell)) controls.set(cell, []);
      controls.get(cell).push(control);
    }
    const rows = [];
    const seen = new Set();
    const deadlines = new Set();
    let positive = false;
    const date = /^[A-Z][a-z]{2} \d{1,2}, \d{4}(?:, (?:0?[1-9]|1[0-2]):[0-5]\d [AP]M [A-Z]{2,6}(?:[+-][0-9:]{1,5})?)?$/;
    for (const body of table.tBodies) {
      for (const tr of body.rows) {
        const cells = [...tr.cells];
        const index = tr.getAttribute("aria-rowindex");
        if (index !== null && index !== String(rows.length + 2)) return null;
        if (!rendered(tr) || cells.length !== headers.length || !cells.every(grantCell)) return null;
        const row = cells.map(text);
        // innerText keeps transparent and aria-hidden text, so check unseen controls too.
        if (cells.some((cell, i) => (controls.get(cell) || [])
          .some(control => text(control) && row[i].includes(text(control))))) return null;
        const key = JSON.stringify(row);
        if (!row.every(valid) || row.some(v => /^(?:loading(?:\.\.\.|…)?|\.\.\.|…)$/i.test(v)) ||
            seen.has(key)) return null;
        seen.add(key);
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
          if (!date.test(row[3]) || (!openai && !date.test(row[4])) || deadlines.has(key)) return null;
          deadlines.add(key);
          if (left) positive = true;
        }
        rows.push(row);
      }
    }
    return positive ? rows : null;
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
