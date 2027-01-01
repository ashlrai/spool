"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const { readDashboard } = require("./read.js");

const urls = {
  claude: "https://claude.ai/new",
  grok: "https://grok.com/dashboard/usage",
  anthropic: "https://platform.claude.com/spending/billing",
  openai: "https://platform.openai.com/settings/organization/billing/credit-grants",
};
const org = "Example Org";
const credit = ["Jan 1, 2031", "Active", "$3.25 / $20.00", "Feb 1, 2031"];
const promo = ["Sample grant", "$6 of $30", "API, Batch API", "Feb 1, 2031, 9:45 AM EST", "Jan 1, 2031"];
const week = ["This week", "12.345% used", "Resets Monday 9:45 AM"];
const daily = ["24-hour limit", "$3.17 / $12 USD used", "Resets at 3:20 PM"];

// Minimal rendered tree. No focus, viewport, browser APIs or writable page.
function element(tag, attrs = {}, children = [], value = "") {
  const node = {
    tag, attrs, children, innerText: value, colSpan: 1, rowSpan: 1,
    getAttribute(key) { return this.attrs[key] ?? null; },
    getBoundingClientRect() { return { left: -500, top: 5000, width: 40, height: 20 }; },
    matches(selectors) {
      return selectors.split(",").some(selector => {
        if (selector === ":popover-open") return this.openPopover === true;
        const [, tag, key, op, val] = /^(\w*)(?:\[([\w-]+)(?:(\*?=)"([^"]+)"(?: i)?)?\])?$/.exec(selector);
        if (tag && tag !== this.tag) return false;
        if (!key) return true;
        if (!op) return key in this.attrs;
        return op === "=" ? this.attrs[key] === val :
          (this.attrs[key] || "").toLowerCase().includes(val);
      });
    },
    contains(node) {
      return node === this || this.children.some(child => child.contains(node));
    },
    closest(selector) {
      return this.matches(selector) ? this : this.parentElement?.closest(selector) ?? null;
    },
    querySelectorAll(selector) {
      return this.children.flatMap(c => [
        ...(c.matches(selector) ? [c] : []), ...c.querySelectorAll(selector),
      ]);
    },
    querySelector(selector) { return this.querySelectorAll(selector)[0] || null; },
  };
  for (const child of children) child.parentElement = node;
  return node;
}

function run(source, children, opts = {}) {
  const document = element("html", {}, children);
  document.readyState = opts.ready || "complete";
  document.visibilityState = "hidden";
  const window = {};
  const context = {
    document, window, top: opts.frame ? {} : window, TextEncoder,
    location: opts.location || { href: urls[source] },
    getComputedStyle: node => ({
      visibility: "visible", display: "block", opacity: "1", ...node.css,
    }),
    source, offers: opts.offers === true,
    account: "account" in opts ? opts.account : source === "claude" ? null : org,
    labels: "labels" in opts ? opts.labels : source === "claude" ? [week[0]] : ["credit"],
  };
  // Chrome injects a copy of the function with only its serialized arguments.
  return structuredClone(vm.runInNewContext(
    "(" + readDashboard.toString() + ")(source, account, labels, offers)", context));
}

function button(name = org) { return element("button", {}, [], name); }
function table(rows = [credit], anthropic = false) {
  const headers = anthropic ? ["Name", "Remaining balance", "Applies to …", "Expires on", "Date granted"] :
    ["Received", "State", "Balance", "Expires"];
  const row = cells => {
    const tr = element("tr", {}, cells.map(s => element("td", {}, [], s)));
    tr.cells = tr.children;
    return tr;
  };
  const head = element("thead", {}, [row(headers)]);
  const body = element("tbody", {}, rows.map(row));
  head.rows = head.children;
  body.rows = body.children;
  return Object.assign(element("table", {}, [head, body]), { tHead: head, tBodies: [body] });
}

function panel(rows = [week], heading = "Usage") {
  return element("section", { role: "dialog" }, [
    element("h2", {}, [], heading),
    ...rows.map(([key, amount, reset]) => element("div", {}, [
      element("div", { role: "meter", "aria-valuetext": amount }),
    ], [key, reset].join("\n"))),
  ]);
}

test("background billing tabs yield only normalized cells from the intended table", () => {
  const expired = ["Oct 1, 2030", "Expired", "$0 / $10", "-"];
  const other = table([promo], true);
  assert.deepEqual(run("openai", [button(" Example\n Org "), other, table([expired, credit])]),
    [expired, credit]);
  assert.deepEqual(run("anthropic", [button(), table(), other], { labels: [] }), [promo]);
  // Outside North America a browser writes the offset.
  for (const zone of ["GMT+1", "GMT-3:30"]) {
    const abroad = promo.with(3, "Feb 1, 2031, 9:45 AM " + zone);
    assert.deepEqual(run("anthropic", [button(), table([abroad], true)], { labels: [] }), [abroad]);
  }
});

test("OpenAI billing reads the grant table, not the used bar or the blocked-until notice", () => {
  const used = element("div", { role: "progressbar", "aria-label": "Usage",
    "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": "65",
    "aria-valuetext": "$13.00 / $20.00 used" }, [], "$13.00 / $20.00 used");
  const blocked = element("p", {}, [], "Calls are blocked until Jan 19, 2031");
  assert.deepEqual(run("openai", [button(), used, blocked, table()]), [credit]);
  assert.equal(run("openai", [button(), used, blocked]), null);
});

test("billing requires one rendered exact organization button", () => {
  for (const buttons of [[], [button(org.toUpperCase())], [button(), button()],
    [element("form", {}, [button()])], [element("div", { inert: "" }, [button()])]]) {
    assert.equal(run("openai", [...buttons, table()]), null);
  }
  for (const account of ["", null, ".*", "Example", "x".repeat(129)]) {
    assert.equal(run("openai", [button(), table()], { account }), null);
  }
  assert.equal(run("openai", [button(), table()], { labels: ["anything"] }), null);
});

test("billing waits for the account button to finish updating", () => {
  const label = element("span", {}, [], org);
  const account = element("button", {}, [label], org);
  const header = element("header", {}, [account]);
  for (const node of [header, account, label]) {
    node.attrs["aria-busy"] = "true";
    assert.equal(run("openai", [header, table()]), null);
    node.attrs["aria-busy"] = "false";
    assert.deepEqual(run("openai", [header, table()]), [credit]);
  }
});

test("account choices in dialogs do not identify the active organization", () => {
  for (const [tag, attrs] of [
    ["dialog", { open: "" }], ["div", { role: "dialog" }], ["div", { role: "alertdialog" }],
  ]) {
    const picker = element(tag, attrs, [button()]);
    assert.equal(run("openai", [button("Other org"), picker, table()]), null);
    assert.deepEqual(run("openai", [button(), picker, table()]), [credit]);
    const wrapper = element("div", { role: "button" }, [element(tag, attrs, [], org)], org);
    assert.equal(run("anthropic", [wrapper, table([promo], true)]), null);
    const more = element(tag, attrs, [button("Next page")]);
    assert.equal(run("openai", [button(), more, table()]), null);
  }
});

test("account choices in open popovers do not identify the active organization", () => {
  const popover = (children, value = "") => Object.assign(
    element("div", { popover: "" }, children, value), { openPopover: true });
  const picker = popover([button()]);
  assert.equal(run("openai", [button("Other org"), picker, table()]), null);
  assert.deepEqual(run("openai", [button(), picker, table()]), [credit]);
  const floating = Object.assign(button(), { attrs: { popover: "" }, openPopover: true });
  assert.equal(run("openai", [button("Other org"), floating, table()]), null);
  const wrapper = element("div", { role: "button" }, [popover([], org)], org);
  assert.equal(run("anthropic", [wrapper, table([promo], true)]), null);
  assert.equal(run("openai", [button(), popover([button("Next page")]), table()]), null);

  const label = "Weekly included usage";
  const reset = "Resets Mar 4, 2031 (UTC)";
  const usage = element("div", { role: "region", "aria-label": label }, [
    element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
      "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" }),
  ], "Weekly\n" + reset);
  assert.equal(run("grok", [button("Other org"), picker, usage], { labels: ["weekly"] }), null);
  assert.deepEqual(run("grok", [button(), picker, usage], { labels: ["weekly"] }),
    [["weekly", "24% used", reset]]);
});

test("account choices in menus and listboxes do not identify the active organization", () => {
  const label = "Weekly included usage";
  const reset = "Resets Mar 4, 2031 (UTC)";
  const usage = element("div", { role: "region", "aria-label": label }, [
    element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
      "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" }),
  ], "Weekly\n" + reset);
  for (const role of ["menu", "listbox"]) {
    const picker = element("div", { role }, [button()]);
    assert.equal(run("openai", [button("Other org"), picker, table()]), null);
    assert.deepEqual(run("openai", [button(), picker, table()]), [credit]);
    const wrapper = element("div", { role: "button" }, [element("div", { role }, [], org)], org);
    assert.equal(run("anthropic", [wrapper, table([promo], true)]), null);
    const more = element("div", { role }, [button("Next page")]);
    assert.equal(run("openai", [button(), more, table()]), null);
    assert.equal(run("grok", [button("Other org"), picker, usage], { labels: ["weekly"] }), null);
    assert.deepEqual(run("grok", [button(), picker, usage], { labels: ["weekly"] }),
      [["weekly", "24% used", reset]]);
  }
  for (const role of ["menuitem", "menuitemradio", "menuitemcheckbox", "option"]) {
    const item = element("button", { role }, [], org);
    assert.equal(run("openai", [button("Other org"), item, table()]), null);
    assert.deepEqual(run("openai", [button(), item, table()]), [credit]);
    const wrapper = element("div", { role: "button" }, [element("span", { role }, [], org)], org);
    assert.equal(run("anthropic", [wrapper, table([promo], true)]), null);
    assert.equal(run("grok", [button("Other org"), item, usage], { labels: ["weekly"] }), null);
  }
});

test("reject ambiguous, incomplete, paginated or non-rendered grant tables", () => {
  for (const change of [
    t => { t.tHead.rows[0].cells[0].innerText = "New heading"; },
    t => { t.tHead.rows[0].cells[0].colSpan = 2; },
    t => { t.tHead.rows[0].cells[0].rowSpan = 2; },
    t => { t.attrs["aria-rowcount"] = "16"; },
    t => { t.attrs["aria-busy"] = "true"; },
    t => { t.css = { opacity: "0" }; },
    (_, r) => { r.attrs["aria-hidden"] = "true"; },
    (_, r) => { r.attrs["aria-rowindex"] = "7"; },
    (_, r) => { r.cells[0].innerText = "Loading…"; },
    (_, r) => { r.cells[0].children.push(element("span", { role: "progressbar" })); },
    (_, r) => { r.cells[0].css = { display: "none" }; },
    (_, r) => { r.cells[0].getBoundingClientRect = () => ({ width: 0, height: 0 }); },
    (_, r) => { r.cells[0].colSpan = 3; },
    (_, r) => { r.cells[0].children.push(element("input")); },
    t => {
      const foot = element("tfoot", {}, [button("Load more")]);
      foot.parentElement = t;
      t.children.push(foot);
    },
  ]) {
    const t = table();
    change(t, t.tBodies[0].rows[0]);
    assert.equal(run("openai", [button(), t]), null);
  }
  for (const extra of [table(), button("Next page"), element("nav", { "aria-label": "Pagination" })]) {
    assert.equal(run("openai", [button(), table(), extra]), null);
  }
});

test("reject grant tables nested in unsafe containers", () => {
  for (const tag of ["form", "table"]) {
    assert.equal(run("openai", [button(), element(tag, {}, [table()])]), null);
  }
  assert.deepEqual(run("openai", [button(), table()]), [credit]);
});

test("the style of a grant table is read once however many rows it has", () => {
  const rows = Array.from({ length: 32 }, (_, i) => [String(i), ...promo.slice(1)]);
  const t = table(rows, true);
  let looks = 0;
  Object.defineProperty(t, "css", { get() { looks++; return {}; } });
  assert.deepEqual(run("anthropic", [button(), t], { labels: [] }), rows);
  assert.equal(looks, 1);
});

test("reject duplicate grants, invalid balances and unbounded output", () => {
  const other = ["Jan 2, 2031", ...credit.slice(1)];
  for (const rows of [[credit, credit], [credit, other], [credit.slice(0, 3)],
    [[org, "Pending", credit[2], credit[3]]], [[org, "Active", "$21 / $20", credit[3]]],
    [[org, "Active", credit[2], "Unknown"]], [["\u200b", ...credit.slice(1)]],
    [["x".repeat(257), ...credit.slice(1)]]]) {
    assert.equal(run("openai", [button(), table(rows)]), null);
  }
  const bulk = n => Array.from({ length: n }, (_, i) => [String(i), ...promo.slice(1)]);
  assert.equal(run("anthropic", [button(), table(bulk(33), true)]), null);
  const large = bulk(20).map(([name, ...rest]) => [name + "例".repeat(200), ...rest]);
  assert.equal(run("anthropic", [button(), table(large, true)]), null);
});

test("keep dialog text out of Anthropic grant names", () => {
  for (const detail of [
    element("dialog", { open: "" }),
    element("div", { role: "dialog" }),
    element("div", { role: "alertdialog" }),
  ]) {
    const t = table([promo], true);
    const name = t.tBodies[0].rows[0].cells[0];
    detail.parentElement = name;
    name.children.push(detail);
    detail.innerText = "private note";
    name.innerText += "\n" + detail.innerText;
    assert.equal(run("anthropic", [button(), t]), null);
  }
});

test("reject grant scopes outside the fixed API names", () => {
  for (const scope of ["API, private note", "private note", "API access"]) {
    const row = [promo[0], promo[1], scope, promo[3], promo[4]];
    assert.equal(run("anthropic", [button(), table([row], true)], { labels: [] }), null);
  }
  const batch = [promo[0], promo[1], "Batch API", promo[3], promo[4]];
  assert.deepEqual(run("anthropic", [button(), table([batch], true)], { labels: [] }), [batch]);
});

test("retain complete overlapping credit rows without adding balances or inferring dates", () => {
  const later = ["Jan 8, 2031", "Active", "$40 / $60", "Feb 8, 2031"];
  const exhausted = ["Jan 1, 2031", "Active", "$0 / $20", "Feb 1, 2031"];
  const extra = [promo[0], "$2.10 of $5", "API", "Jan 20, 2031", "Jan 3, 2031"];
  for (const rows of [[later, credit], [credit, later], [exhausted, later]]) {
    assert.deepEqual(run("openai", [button(), table(rows)]), rows);
  }
  assert.deepEqual(run("anthropic", [button(), table([promo, extra], true)]), [promo, extra]);
  for (const rows of [[exhausted], [exhausted, later.with(2, "$0.00 / $60")]]) {
    assert.deepEqual(run("openai", [button(), table(rows)]), []);
  }
  for (const bad of [[credit, exhausted], [later, [...exhausted.slice(0, 3), "Unknown"]],
                     [later, exhausted, ["Jan 2, 2031", ...exhausted.slice(1)]]]) {
    assert.equal(run("openai", [button(), table(bad)]), null);
  }
  assert.equal(run("openai", [button("Other org"), table([credit, later])]), null);
  assert.equal(run("openai", [button(), table([credit, ["Pending", ...later.slice(1)]])]), null);
  assert.equal(run("anthropic", [button(), table([promo, [...extra.slice(0, 4), "Unknown"]], true)]), null);
  assert.equal(run("anthropic", [button(), table([promo, [...extra.slice(0, 3), promo[3], extra[4]]], true)]), null);
});

test("both Claude URLs read only requested meters in one open Usage dialog", () => {
  const unrequested = ["Fable", "17% used", "Resets Wed 4:45 PM"];
  for (const href of [urls.claude, "https://claude.ai/settings/usage"]) {
    const chat = element("main");
    Object.defineProperty(chat, "innerText", { get() { throw Error("out of scope"); } });
    const options = { location: { href }, labels: [daily[0], week[0]] };
    assert.deepEqual(run("claude", [chat, panel([week, daily, unrequested])], options), [daily, week]);
    assert.equal(run("claude", [chat], options), null);
    assert.equal(run("claude", [panel([daily, week], "Billing")], options), null);
  }
});

test("reads the banked weekly item and boost once, and only on an opted-in usage panel", () => {
  const p = panel([week, daily]);
  const group = element("div", {role: "group", "aria-label": "Weekly reset"},
    [button("Reset for free")], "Weekly reset\nExpires Dec 25, 2:59 AM EST\nReset for free");
  const promo = element("div", {role: "group", "aria-label": "2x usage and a free reset"},
    [], "As a holiday gift, you get up to 2x usage until Jan 3, 4 PM PT, plus a limit reset to use by Dec 25, 2:59 AM EST. Hidden unrelated strings");
  for (const item of [group, promo]) { item.parentElement = p; p.children.push(item); }
  const opts = {labels: [daily[0]], location: {href:"https://claude.ai/new#settings/usage"}};
  assert.deepEqual(run("claude", [p], opts), [daily]);
  opts.offers = true;
  const result = run("claude", [p], opts);
  assert.deepEqual(result, {rows:[daily], offer:{
    rows: [daily, week], weekly_reset: "Dec 25, 2:59 AM EST", boost_until: "Jan 3, 4 PM PT", claim_by:"Dec 25, 2:59 AM EST"
  }});
  for (const node of [group, promo]) node.innerText = node.innerText.replace("2:59 AM EST", "8:59 AM GMT+1");
  const { weekly_reset, claim_by } = run("claude", [p], opts).offer;
  assert.deepEqual([weekly_reset, claim_by], ["Dec 25, 8:59 AM GMT+1", "Dec 25, 8:59 AM GMT+1"]);
  group.children[0].disabled = true;
  assert.equal(run("claude", [p], opts).offer.weekly_reset, "");
  p.children.push(group);
  assert.equal(run("claude", [p], opts), null);
});

test("Claude reads meter values only for requested limits and offers", () => {
  const extra = Array.from({ length: 20 }, (_, i) => ["Other " + i, "10% used", week[2]]);
  const p = panel([week, daily, ...extra]);
  let reads = 0;
  for (const card of p.children.slice(1)) {
    const bar = card.children[0];
    const get = bar.getAttribute;
    bar.getAttribute = function (key) {
      if (key === "aria-valuetext") reads++;
      return get.call(this, key);
    };
  }
  const opts = { labels: [daily[0]] };
  assert.deepEqual(run("claude", [p], opts), [daily]);
  assert.equal(reads, 1);

  reads = 0;
  opts.offers = true;
  assert.deepEqual(run("claude", [p], opts).offer.rows, [daily, week]);
  assert.equal(reads, 2);
});

test("Claude usage skips offer controls unless requested", () => {
  const p = panel();
  const buttons = Array.from({ length: 20 }, () => button("Details"));
  for (const b of buttons) {
    const group = element("div", { role: "group" }, [b]);
    group.parentElement = p;
    p.children.push(group);
  }
  let hits = 0;
  const query = p.querySelectorAll;
  p.querySelectorAll = function (selector) {
    const nodes = query.call(this, selector);
    hits += nodes.length;
    return nodes;
  };
  assert.deepEqual(run("claude", [p]), [week]);
  assert.equal(hits, 2); // Only the heading and meter.

  buttons[0].attrs["aria-busy"] = "true";
  assert.equal(run("claude", [p]), null);
});

test("offer capture scans usage dialog nodes once for both group titles", () => {
  const extra = Array.from({ length: 20 }, (_, i) => ["Other " + i, "10% used", week[2]]);
  const p = panel([week, ...extra]);
  let scans = 0;
  for (const card of p.children.slice(1)) {
    const bar = card.children[0];
    const original = bar.matches;
    bar.matches = function (selector) {
      if (selector === 'div[role="group"]') scans++;
      return original.call(this, selector);
    };
  }
  assert.deepEqual(run("claude", [p], { offers: true }),
    { rows: [week], offer: { rows: [week], weekly_reset: "", boost_until: "", claim_by: "" } });
  assert.equal(scans, extra.length + 1);
});

test("offer capture ignores reset buttons inside nested dialogs", () => {
  for (const nested of [false, true]) {
    const p = panel([week]);
    const control = button("Reset for free");
    const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
      [nested ? element("div", { role: "dialog" }, [control]) : control],
      "Weekly reset\nExpires Dec 25, 2:59 AM EST\nReset for free");
    reset.parentElement = p;
    p.children.push(reset);
    const result = run("claude", [p], { offers: true });
    assert.deepEqual(result.rows, [week]);
    assert.equal(result.offer.weekly_reset, nested ? "" : "Dec 25, 2:59 AM EST");
  }
});

test("Claude ignores reset dates from native dialogs and alert dialogs", () => {
  for (const [tag, attrs] of [["dialog", { open: "" }], ["div", { role: "alertdialog" }]]) {
    const p = panel();
    const detail = element(tag, attrs, [], "Expires Dec 25, 2:59 AM EST");
    const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
      [detail, button("Reset for free")], "Weekly reset\n" + detail.innerText + "\nReset for free");
    reset.parentElement = p;
    p.children.push(reset);
    const result = run("claude", [p], { offers: true });
    assert.deepEqual(result.rows, [week]);
    assert.equal(result.offer.weekly_reset, "");
  }
});

test("offer capture takes reset buttons from the single dialog pass", () => {
  const p = panel([week]);
  const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
    [button("Reset for free")], "Weekly reset\nExpires Dec 25, 2:59 AM EST\nReset for free");
  reset.parentElement = p;
  p.children.push(reset);
  let scans = 0;
  const query = reset.querySelectorAll;
  reset.querySelectorAll = function (selector) {
    if (selector === "button") scans++;
    return query.call(this, selector);
  };
  const result = run("claude", [p], { offers: true });
  assert.equal(result.offer.weekly_reset, "Dec 25, 2:59 AM EST");
  assert.equal(scans, 0);
});

test("offer capture checks only nodes inside the weekly reset group for its button", () => {
  const p = panel([week]);
  const before = Array.from({ length: 20 }, (_, i) => button("Before " + i));
  const after = Array.from({ length: 20 }, (_, i) => button("After " + i));
  const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
    [element("h3", {}, [], "Weekly reset"), button("Reset for free")],
    "Weekly reset\nExpires Dec 25, 2:59 AM EST\nReset for free");
  for (const node of [...before, reset, ...after]) {
    node.parentElement = p;
    p.children.push(node);
  }
  let containsChecks = 0, outsideButtonChecks = 0;
  const origContains = reset.contains;
  reset.contains = function (node) {
    containsChecks++;
    return origContains.call(this, node);
  };
  for (const b of [...before, ...after]) {
    const origMatches = b.matches;
    b.matches = function (selector) {
      if (selector === "button") outsideButtonChecks++;
      return origMatches.call(this, selector);
    };
  }
  assert.equal(run("claude", [p], { offers: true }).offer.weekly_reset, "Dec 25, 2:59 AM EST");
  assert.equal(containsChecks, 3);
  assert.equal(outsideButtonChecks, 0);

  containsChecks = 0;
  const expiry = reset.innerText;
  reset.innerText = "Weekly reset\nReset for free";
  assert.equal(run("claude", [p], { offers: true }).offer.weekly_reset, "");
  assert.equal(containsChecks, 0);

  reset.innerText = expiry;
  const duplicate = button("Reset for free");
  duplicate.parentElement = reset;
  reset.children.push(duplicate);
  assert.equal(run("claude", [p], { offers: true }).offer.weekly_reset, "");
});

test("Grok reads a single matching weekly meter and ignores plan and API values", () => {
  const label = "Weekly included usage";
  const reset = "Resets Mar 4, 2031 (UTC)";
  const bar = () => element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
    "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" });
  const region = () => element("div", { role: "region", "aria-label": label }, [bar()], "Weekly\n" + reset);
  const usage = region();
  const extra = Array.from({ length: 20 }, () => element("span"));
  let checks = 0;
  for (const node of extra) {
    const matches = node.matches;
    node.matches = function (selector) {
      if (selector.includes("meter") || selector.includes("progressbar")) checks++;
      return matches.call(this, selector);
    };
    node.parentElement = usage;
    usage.children.push(node);
  }
  const api = element("div", { role: "region", "aria-label": "API credit" }, [bar()]);
  Object.defineProperty(api, "innerText", { get() { throw Error("out of scope"); } });
  const options = { labels: ["weekly"] };
  assert.deepEqual(run("grok", [button(), api, usage], options), [["weekly", "24% used", reset]]);
  assert.equal(checks, extra.length);
  assert.equal(run("grok", [button("Other"), usage], options), null);
  assert.equal(run("grok", [element("button", { "aria-busy": "true" }, [], org), usage], options), null);
  const picker = element("div", { role: "dialog" }, [button()]);
  assert.equal(run("grok", [button("Other"), picker, usage], options), null);
  assert.equal(run("grok", [button(), usage, region()], options), null);
  assert.equal(run("grok", [button(), usage], { labels: ["credit"] }), null);
  for (const change of [
    r => { r.innerText += "\n" + reset; },
    r => { r.innerText = reset.replace("UTC", "EST"); },
    r => { r.attrs.hidden = ""; },
    r => { r.children.push(element("div", { role: "progressbar" })); },
    r => { r.children.push(bar()); },
    r => { r.children[0].attrs["aria-busy"] = "true"; },
    r => { r.children[0].attrs["aria-valuenow"] = "25"; },
    r => { r.children[0].attrs["aria-valuemax"] = "99"; },
    r => { r.children[0].attrs["aria-label"] = "Plan"; },
  ]) {
    const r = region();
    change(r);
    assert.equal(run("grok", [button(), r], options), null);
  }
  for (const tag of ["form", "table"]) {
    assert.equal(run("grok", [button(), element(tag, {}, [region()])], options), null);
  }
});

test("Grok weekly ignores reset dates inside dialogs and open popovers", () => {
  const label = "Weekly included usage";
  const reset = "Resets Mar 4, 2031 (UTC)";
  for (const [tag, attrs, openPopover] of [
    ["dialog", { open: "" }], ["div", { role: "dialog" }], ["div", { role: "alertdialog" }],
    ["div", { popover: "" }, true],
  ]) {
    const detail = element(tag, attrs, [], reset);
    if (openPopover) detail.openPopover = true;
    const bar = element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
      "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" });
    const usage = element("div", { role: "region", "aria-label": label }, [bar, detail], reset);
    assert.equal(run("grok", [button(), usage], { labels: ["weekly"] }), null);
  }
});

test("reject missing, duplicate, obscured or malformed meters", () => {
  assert.equal(run("claude", [panel(), panel()]), null);
  assert.equal(run("claude", [panel()], { account: org }), null);
  for (const labels of [[], null, ["Reading"], [week[0], week[0]], [daily[0]]]) {
    assert.equal(run("claude", [panel()], { labels }), null);
  }
  assert.equal(run("claude", [panel()], { labels: [week[0], week[0]], offers: true }), null);
  for (const rows of [[week, week], [week.slice(0, 2), week], [[week[0], "101% used", week[2]]],
    [[week[0], "1% left", week[2]]], [[week[0], week[1], "Resets later"]],
    [[week[0], week[1], week[2] + "\n" + week[2]]]]) {
    assert.equal(run("claude", [panel(rows)]), null);
  }
  const p = panel();
  p.children[1].css = { visibility: "hidden" };
  assert.equal(run("claude", [p]), null);
});

test("a card of Duet that is gone takes no other limit with it, while the week stands there", () => {
  const credit = ["Claude Duet credit", "$1 / $20 USD used", "Resets Monday 9:45 AM"];
  const labels = [daily[0], credit[0], week[0]];
  for (const rows of [[daily, credit, week], [credit, week], [daily, week], [week]]) {
    assert.deepEqual(run("claude", [panel(rows)], { labels }), rows);
    assert.deepEqual(run("claude", [panel(rows)], { labels, offers: true }).offer.rows, rows);
  }
  // Without the week nothing shows that this is the page as it was.
  for (const rows of [[daily, credit], [credit]]) {
    assert.equal(run("claude", [panel(rows)], { labels }), null);
  }
  // One that is there and cannot be read is no missing card.
  assert.equal(run("claude", [panel([[daily[0], "a lot", daily[2]], week])], { labels }), null);
});

test("a limit that nobody has used yet keeps its row, without an end", () => {
  const labels = [week[0], "Claude Duet credit", daily[0]];
  const duet = [labels[1], "$1 / $20 USD used", "Resets Monday 9:45 AM"];
  for (const [amount, reset] of [["$0 / $12 USD used", ""], ["$0.00 / $12 USD used", ""], ["0% used", ""]]) {
    const unused = [daily[0], amount, reset];
    assert.deepEqual(run("claude", [panel([week, duet, unused])], { labels }), [week, duet, unused]);
    // A second card with the same name still makes both doubtful.
    for (const rows of [[unused, daily], [daily, unused], [unused, unused]]) {
      assert.equal(run("claude", [panel(rows)], { labels: [daily[0]] }), null);
    }
  }
  for (const amount of ["$0.01 / $12 USD used", "0.01% used", "$0 / $0 USD used", "0", ""]) {
    assert.equal(run("claude", [panel([week, duet, [daily[0], amount, ""]])], { labels }), null);
  }
});

test("exact URL, top frame and completed document are mandatory throughout", () => {
  for (const href of [urls.openai, urls.claude + "/", urls.claude + "?x", urls.claude + "#a",
    "https://claude.ai.example/new", "http://claude.ai/new"]) {
    assert.equal(run("claude", [panel()], { location: { href } }), null);
  }
  let seen = false;
  const location = { get href() { if (seen) return urls.openai; seen = true; return urls.claude; } };
  assert.equal(run("claude", [panel()], { location }), null);
  assert.equal(run("claude", [panel()], { frame: true }), null);
  assert.equal(run("claude", [panel()], { ready: "loading" }), null);
  assert.equal(run("unknown", [panel()]), null);
});

test("reject credit and reset clocks that are not a 12-hour time", () => {
  const bad = [promo[0], promo[1], promo[2], "Feb 1, 2031, 99:99 AM EST", promo[4]];
  assert.equal(run("anthropic", [button(), table([bad], true)]), null);
  const p = panel([week]);
  const group = element("div", {role: "group", "aria-label": "Weekly reset"},
    [button("Reset for free")], "Expires Dec 25, 99:99 AM EST");
  const gift = element("div", {role: "group", "aria-label": "2x usage and a free reset"},
    [], "As a holiday gift, you get up to 2x usage until Jan 3, 99 PM PT, plus a limit reset to use by Dec 25, 2:59 AM EST.");
  for (const item of [group, gift]) { item.parentElement = p; p.children.push(item); }
  const opts = {offers: true, labels: [week[0]], location: {href: "https://claude.ai/new#settings/usage"}};
  const offer = run("claude", [p], opts).offer;
  assert.equal(offer.weekly_reset, "");
  assert.equal(offer.boost_until, "");
});

test("an old OpenAI grant row carries only dates or a dash to the host", () => {
  for (const state of ["Expired", "Inactive"]) {
    const old = ["Oct 1, 2030", state, "$0 / $10", "—"];
    assert.deepEqual(run("openai", [button(), table([old, credit])]), [old, credit]);
    for (const bad of [old.with(0, "private note"), old.with(3, "private note")]) {
      assert.equal(run("openai", [button(), table([bad, credit])]), null);
    }
  }
});

test("an old OpenAI grant row allows fixed no-expiry words only when inactive", () => {
  for (const expires of ["Never", "None", "N/A"]) {
    for (const state of ["Expired", "Inactive"]) {
      const old = ["Oct 1, 2030", state, "$0 / $10", expires];
      assert.deepEqual(run("openai", [button(), table([old, credit])]), [old, credit]);
      assert.equal(run("openai", [button(), table([old.with(0, expires), credit])]), null);
    }
    assert.equal(run("openai", [button(), table([credit.with(3, expires)])]), null);
  }
  for (const bad of ["never", "Nevermind", "N/A note"]) {
    assert.equal(run("openai", [button(), table([["Oct 1, 2030", "Expired", "$0 / $10", bad], credit])]), null);
  }
});

test("hidden menu siblings do not count toward the billing control cap", () => {
  const items = Array.from({ length: 65 }, (_, i) => button("Item " + i));
  const menu = element("nav", { hidden: "" }, items);
  assert.deepEqual(run("openai", [button(), menu, table()]), [credit]);

  const visibleItems = Array.from({ length: 64 }, (_, i) => button("Item " + i));
  assert.equal(run("openai", [button(), ...visibleItems, table()]), null);
});

test("billing searches for a form or table only once in a hidden menu", () => {
  const items = Array.from({ length: 59 }, () => button("Details"));
  items.push(button("Next page"));
  const menu = element("nav", { hidden: "" }, items);
  let walks = 0;
  for (const b of items) {
    const closest = b.closest;
    b.closest = function (selector) {
      walks++;
      return closest.call(this, selector);
    };
  }
  assert.deepEqual(run("openai", [button(), menu, table()]), [credit]);
  assert.equal(walks, 1);

  delete menu.attrs.hidden;
  items[0].attrs.hidden = "";
  assert.equal(run("openai", [button(), menu, table()]), null);
});

test("billing skips wrapped controls inside hidden menus", () => {
  const wrap = b => element("li", {}, [b]);
  const items = Array.from({ length: 59 }, () => button("Details"));
  items.push(button("Next page"));
  const list = element("ul", {}, items.map(wrap));
  const menu = element("nav", { hidden: "" }, [list]);
  let walks = 0;
  const watch = b => {
    const closest = b.closest;
    b.closest = function (selector) {
      walks++;
      return closest.call(this, selector);
    };
    return b;
  };
  items.forEach(watch);
  assert.deepEqual(run("openai", [button(), menu, table()]), [credit]);
  assert.equal(walks, 1);

  delete menu.attrs.hidden;
  list.children[0].attrs.hidden = "";
  assert.equal(run("openai", [button(), menu, table()]), null);

  delete list.children[0].attrs.hidden;
  menu.attrs.hidden = "";
  for (let i = 0; i < 5; i++) {
    const li = wrap(watch(button("Extra " + i)));
    li.parentElement = list;
    list.children.push(li);
  }
  walks = 0;
  assert.deepEqual(run("openai", [button(), menu, table()]), [credit]);
  assert.equal(walks, 1);
});

test("hidden subtrees and visible ancestors are checked once per read", () => {
  let styles = 0;
  const hidden = Array.from({ length: 60 }, (_, i) => {
    const b = button("Item " + i);
    Object.defineProperty(b, "css", { get() { styles++; return {}; } });
    return b;
  });
  const drawer = element("div", {}, hidden);
  Object.defineProperty(drawer, "css", { get() { styles++; return { display: "none" }; } });
  assert.deepEqual(run("openai", [button(), drawer, table()]), [credit]);
  assert.equal(styles, 1);

  const rows = Array.from({ length: 32 }, (_, i) => [String(i), ...promo.slice(1)]);
  const t = table(rows, true);
  let checks = 0;
  const orig = t.matches;
  t.matches = function (selector) {
    if (selector.includes("[hidden]")) checks++;
    return orig.call(this, selector);
  };
  assert.deepEqual(run("anthropic", [button(), t], { labels: [] }), rows);
  assert.equal(checks, 1);
});

test("billing measures rel links once across account and pagination checks", () => {
  let rects = 0;
  const links = Array.from({ length: 20 }, (_, i) => {
    const link = element("a", { href: "#help-" + i, rel: "help" }, [], "Help " + i);
    const measure = link.getBoundingClientRect;
    link.getBoundingClientRect = function () {
      rects++;
      return measure.call(this);
    };
    return link;
  });
  assert.deepEqual(run("openai", [button(), table(), ...links]), [credit]);
  assert.equal(rects, links.length);
});

test("reject grant tables paginated by a form button or padded aria-label", () => {
  const padded = () => element("button", { "aria-label": " Go to\nnext page " }, [], ">");
  for (const extra of [
    element("form", {}, [button("Next page")]),
    element("form", {}, [padded()]),
    padded(),
  ]) {
    assert.equal(run("openai", [button(), table(), extra]), null);
  }
  const hidden = element("form", { hidden: "" }, [button("Next page")]);
  assert.deepEqual(run("openai", [button(), table(), hidden]), [credit]);
  const t = table();
  const foot = element("tfoot", {}, [element("button", { "aria-label": " Load more " }, [], "+")]);
  foot.parentElement = t;
  t.children.push(foot);
  assert.equal(run("openai", [button(), t]), null);

  const rowTable = table();
  const cell = rowTable.tBodies[0].rows[0].cells[0];
  const more = element("button", { "aria-label": " Load more " }, [], "");
  more.parentElement = cell;
  cell.children.push(more);
  assert.equal(run("openai", [button(), rowTable]), null);
});

test("billing rejects visible ARIA pagination links and ignores hidden ones", () => {
  for (const next of [
    element("span", { role: "link", "aria-label": "Next page" }, [], ">"),
    element("a", { href: "#2", "aria-label": "Go to page 2" }, [], "2"),
  ]) {
    assert.equal(run("openai", [button(), table(), next]), null);
    next.attrs.hidden = "";
    assert.deepEqual(run("openai", [button(), table(), next]), [credit]);
  }
});

test("reject grant tables paginated by a plain link", () => {
  for (const extra of [
    element("a", { href: "#next" }, [], "Next page"),
    element("a", { href: "#previous", "aria-label": "Go to previous page" }, [], ">"),
    element("a", { href: "#2", rel: "nofollow next" }, [], "2"),
    element("a", { href: "#2", rel: "NEXT" }, [], "2"),
    element("a", { href: "#1", rel: "first" }, [], "1"),
    element("a", { href: "#last", rel: "LAST" }, [], "»"),
  ]) {
    assert.equal(run("openai", [button(), table(), extra]), null);
  }
  const hidden = element("a", { href: "#next", hidden: "" }, [], "Next page");
  assert.deepEqual(run("openai", [button(), table(), hidden]), [credit]);
});

test("Claude usage counts meters once instead of rescanning the dialog per meter", () => {
  const card = ([key, amount, reset]) => element("div", {}, [
    element("div", {}, [element("div", { role: "meter", "aria-valuetext": amount })]),
  ], [key, reset].join("\n"));
  const cards = [
    card(week),
    ...Array.from({ length: 20 }, (_, i) => card(["Other " + i, "10% used", week[2]])),
  ];
  const list = element("div", {}, cards);
  const dialog = element("section", { role: "dialog" }, [
    element("h2", {}, [], "Usage"),
    list,
  ]);
  // Count each search the read starts on the dialog or on a node above a meter.
  let scans = 0;
  const count = (node, method, skip) => {
    const orig = node[method];
    node[method] = function (selector) {
      if (selector !== skip) scans++;
      return orig.call(this, selector);
    };
  };
  count(dialog, "querySelectorAll", '[role="dialog"]');
  for (const node of cards.flatMap(c => [c, c.children[0]])) count(node, "querySelector");
  assert.deepEqual(run("claude", [dialog]), [week]);
  assert.equal(scans, 1);
  scans = 0;
  assert.deepEqual(run("claude", [dialog], { offers: true }),
    { rows: [week], offer: { rows: [week], weekly_reset: "", boost_until: "", claim_by: "" } });
  assert.equal(scans, 1);

  const shared = element("div", {}, [
    element("div", { role: "meter", "aria-valuetext": week[1] }),
    element("div", { hidden: "" }, [element("div", { role: "meter", "aria-valuetext": daily[1] })]),
  ], [week[0], week[2]].join("\n"));
  const mixed = element("section", { role: "dialog" }, [element("h2", {}, [], "Usage"), shared]);
  assert.equal(run("claude", [mixed]), null);
});

test("billing reads each page button once and does not rescan the grant table for buttons", () => {
  let textReads = 0, ancestorWalks = 0, tableButtonScans = 0, rowButtonRects = 0;
  const nav = Array.from({ length: 20 }, (_, i) => {
    const b = button("Nav " + i);
    const label = b.innerText;
    Object.defineProperty(b, "innerText", { get() { textReads++; return label; } });
    const origClosest = b.closest;
    b.closest = function (selector) {
      ancestorWalks++;
      return origClosest.call(this, selector);
    };
    return b;
  });
  const rows = Array.from({ length: 20 }, (_, i) => [String(i), ...promo.slice(1)]);
  const t = table(rows, true);
  for (const tr of t.tBodies[0].rows) {
    const details = button("Details");
    const origRect = details.getBoundingClientRect;
    details.getBoundingClientRect = function () {
      rowButtonRects++;
      return origRect.call(this);
    };
    details.parentElement = tr.cells[0];
    tr.cells[0].children.push(details);
  }
  const origQuery = t.querySelectorAll;
  t.querySelectorAll = function (selector) {
    if (selector.includes("button")) tableButtonScans++;
    return origQuery.call(this, selector);
  };
  assert.deepEqual(run("anthropic", [button(), ...nav, t], { labels: [] }), rows);
  assert.equal(textReads, nav.length);
  assert.equal(ancestorWalks, nav.length);
  assert.equal(tableButtonScans, 1);
  assert.equal(rowButtonRects, rows.length);

  const foot = element("tfoot", {}, [button("Load more")]);
  foot.parentElement = t;
  t.children.push(foot);
  assert.equal(run("anthropic", [button(), ...nav, t], { labels: [] }), null);
});

test("nested footer pagination is matched to the containing grant table", () => {
  const t = table();
  const foot = element("tfoot");
  foot.parentElement = t;
  t.children.push(foot);
  const more = button("Load more");
  const nested = element("table", {}, [more]);
  nested.parentElement = foot;
  const holder = element("div");
  holder.children.push(nested);
  assert.equal(run("openai", [button(), t, holder]), null);

  const complete = table();
  const other = element("table", {}, [button("Load more")]);
  assert.deepEqual(run("openai", [button(), complete, other]), [credit]);
});

test("unrelated table controls are not inspected for pagination", () => {
  let ariaReads = 0, textReads = 0, rectReads = 0;
  const control = button("Details");
  Object.defineProperty(control, "innerText", { get() { textReads++; return "Details"; } });
  const measure = control.getBoundingClientRect;
  control.getBoundingClientRect = function () {
    rectReads++;
    return measure.call(this);
  };
  const origGetAttr = control.getAttribute;
  control.getAttribute = function (key) {
    if (key === "aria-label") ariaReads++;
    return origGetAttr.call(this, key);
  };
  const other = element("table", {}, [control]);
  assert.deepEqual(run("openai", [button(), table(), other]), [credit]);
  assert.equal(ariaReads, 0);
  assert.equal(textReads, 0);
  assert.equal(rectReads, 0);

  const inForm = element("form", {}, [element("table", {}, [button("Next page")])]);
  assert.equal(run("openai", [button(), table(), inForm]), null);
});

test("billing checks shared table ancestry once however many row buttons it has", () => {
  const rows = Array.from({ length: 32 }, (_, i) => [String(i), ...promo.slice(1)]);
  const t = table(rows, true);
  for (const tr of t.tBodies[0].rows) {
    const details = button("Details");
    details.parentElement = tr.cells[0];
    tr.cells[0].children.push(details);
  }
  const wrap = element("div", {}, [t]);
  let formChecks = 0;
  const matches = wrap.matches;
  wrap.matches = function (selector) {
    if (selector === "form") formChecks++;
    return matches.call(this, selector);
  };
  assert.deepEqual(run("anthropic", [button(), wrap], { labels: [] }), rows);
  assert.equal(formChecks, 1);
});

test("Claude usage ignores headings, meters and offers inside unsafe containers", () => {
  const meter = () => element("div", { role: "meter", "aria-valuetext": week[1] });
  const card = (tag = "div") => element(tag, {}, [meter()], [week[0], week[2]].join("\n"));
  for (const tag of ["form", "table"]) {
    assert.equal(run("claude", [element("section", { role: "dialog" }, [
      element("h2", {}, [], "Usage"), card(tag),
    ])]), null);
    assert.equal(run("claude", [element("section", { role: "dialog" }, [
      element("h2", {}, [], "Usage"), element(tag, {}, [card()]),
    ])]), null);
    assert.equal(run("claude", [element("section", { role: "dialog" }, [
      element(tag, {}, [element("h2", {}, [], "Usage")]), card(),
    ])]), null);
    assert.equal(run("claude", [element("section", { role: "dialog" }, [
      element(tag, { role: "heading" }, [], "Usage"), card(),
    ])]), null);
    assert.equal(run("claude", [element(tag, {}, [panel([week])])]), null);

    const p = panel([week]);
    const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
      [button("Reset for free")], "Weekly reset\nExpires Dec 25, 2:59 AM EST\nReset for free");
    const gift = element("div", { role: "group", "aria-label": "2x usage and a free reset" },
      [], "As a holiday gift, you get up to 2x usage until Jan 3, 4 PM PT, plus a limit reset to use by Dec 25, 2:59 AM EST.");
    const wrapped = element(tag, {}, [reset, gift]);
    wrapped.parentElement = p;
    p.children.push(wrapped);
    assert.deepEqual(run("claude", [p], { offers: true }),
      { rows: [week], offer: { rows: [week], weekly_reset: "", boost_until: "", claim_by: "" } });
  }
});

test("nested unsafe regions are climbed once however deeply they overlap", () => {
  const depth = 32;
  const editors = [];
  let inner = null;
  for (let i = 0; i < depth; i++) {
    inner = element("div", { contenteditable: "" }, inner ? [inner] : []);
    editors.push(inner);
  }
  const p = panel([week]);
  inner.parentElement = p;
  p.children.push(inner);
  let climbs = 0;
  for (const editor of editors) {
    const parent = editor.parentElement;
    Object.defineProperty(editor, "parentElement", {
      configurable: true,
      get() { climbs++; return parent; },
    });
  }
  assert.deepEqual(run("claude", [p]), [week]);
  assert.equal(climbs, depth);
});

test("Claude usage counts only nearby ancestors of a deep meter card", () => {
  const bar = element("div", { role: "meter", "aria-valuetext": week[1] });
  const title = element("h2", {}, [], "Usage");
  let counting = false;
  Object.defineProperty(title, "innerText", { get() { counting = true; return "Usage"; } });
  const wrappers = [];
  let card = element("div", {}, [bar, title], [week[0], week[2]].join("\n"));
  wrappers.push(card);
  for (let i = 0; i < 100; i++) {
    card = element("div", {}, [card]);
    wrappers.push(card);
  }
  const dialog = element("section", { role: "dialog" }, [card]);
  const ancestors = [];
  for (let p = bar.parentElement; p; p = p.parentElement) ancestors.push(p);
  bar.closest = selector => bar.matches(selector) ? bar :
    ancestors.find(ancestor => ancestor.matches(selector)) || null;
  let looks = 0;
  for (const node of [bar, ...wrappers]) {
    const parent = node.parentElement;
    Object.defineProperty(node, "parentElement", {
      configurable: true,
      get() {
        if (counting) looks++;
        return parent;
      },
    });
  }
  assert.deepEqual(run("claude", [dialog]), [week]);
  assert.equal(looks, 7);
});

test("Claude usage stops at containers shared with a deeper meter card", () => {
  const shallow = element("div", { role: "meter", "aria-valuetext": daily[1] });
  const unrequested = element("div", {}, [shallow], [daily[0], daily[2]].join("\n"));
  const bar = element("div", { role: "meter", "aria-valuetext": week[1] });
  const card = element("div", {}, [bar], [week[0], week[2]].join("\n"));
  let deep = card;
  for (let i = 0; i < 6; i++) deep = element("div", {}, [deep]);
  const shared = element("div", {}, [unrequested, deep],
    [daily[0], daily[2], week[0], week[2]].join("\n"));
  const dialog = element("section", { role: "dialog" }, [
    element("h2", {}, [], "Usage"),
    shared,
  ]);
  assert.deepEqual(run("claude", [dialog]), [week]);
  shared.children.reverse();
  assert.deepEqual(run("claude", [dialog]), [week]);
});

test("Claude usage checks only neighboring deep meters for each card", () => {
  const extra = Array.from({ length: 31 }, (_, i) => ["Other " + i, "10% used", week[2]]);
  const p = panel([week, ...extra]);
  const cards = p.children.slice(1);
  let checks = 0;
  for (const card of cards) {
    let inner = card.children[0];
    for (let i = 0; i < 4; i++) inner = element("div", {}, [inner]);
    inner.parentElement = card;
    card.children[0] = inner;
    const contains = card.contains;
    card.contains = function (node) {
      checks++;
      return contains.call(this, node);
    };
  }
  assert.deepEqual(run("claude", [p]), [week]);
  assert.equal(checks, 2 * (cards.length - 1));
});

test("Claude usage checks only capped meters when verifying card wrappers", () => {
  const extra = Array.from({ length: 20 }, (_, i) => ["Other " + i, "10% used", week[2]]);
  const p = panel([week, ...extra]);
  let checks = 0;
  for (const card of p.children.slice(1)) {
    const orig = card.contains;
    card.contains = function (node) {
      checks++;
      return orig.call(this, node);
    };
  }
  assert.deepEqual(run("claude", [p]), [week]);
  assert.equal(checks, 0);

  const deepBar = element("div", { role: "meter", "aria-valuetext": daily[1] });
  let deep = element("div", {}, [deepBar], [daily[0], daily[2]].join("\n"));
  for (let i = 0; i < 6; i++) deep = element("div", {}, [deep]);
  deep.parentElement = p;
  p.children.push(deep);
  assert.deepEqual(run("claude", [p]), [week]);
  assert.equal(checks, extra.length + 1);

  const nested = element("div", { role: "meter", "aria-valuetext": daily[1] }, [
    element("div", { role: "meter", "aria-valuetext": week[1] }),
  ], [week[0], week[2]].join("\n"));
  const dialog = element("section", { role: "dialog" }, [element("h2", {}, [], "Usage"), nested]);
  assert.equal(run("claude", [dialog]), null);
});

test("account matching scans only buttons with the expected label for unsafe children", () => {
  let scans = 0, roleChecks = 0;
  const watch = node => {
    const query = node.querySelector;
    node.querySelector = function (selector) {
      scans++;
      return query.call(this, selector);
    };
    const matches = node.matches;
    node.matches = function (selector) {
      if (selector === 'button,[role="button"]') roleChecks++;
      return matches.call(this, selector);
    };
    return node;
  };
  const account = watch(button());
  const nav = Array.from({ length: 20 }, (_, i) => watch(button("Nav " + i)));
  const links = Array.from({ length: 20 }, (_, i) =>
    watch(element("a", { href: "#help-" + i }, [], "Help " + i)));
  assert.deepEqual(run("openai", [account, ...nav, ...links, table()]), [credit]);
  assert.equal(scans, 1);
  assert.equal(roleChecks, 1);

  const unsafeAccount = element("button", {}, [element("input")], org);
  assert.equal(run("openai", [unsafeAccount, table()]), null);
  assert.equal(run("openai", [element("a", { href: "#org" }, [], org), table()]), null);
});

test("Claude usage caches dialog and unsafe ancestry inside the dialog instead of climbing per meter", () => {
  const extra = Array.from({ length: 24 }, (_, i) => ["Other " + i, "10% used", week[2]]);
  const cards = [week, ...extra].map(([key, amount, reset]) => element("div", {}, [
    element("div", { role: "meter", "aria-valuetext": amount }),
  ], [key, reset].join("\n")));
  const inner = [];
  let list = element("div", {}, cards);
  inner.push(list);
  for (let i = 0; i < 9; i++) {
    list = element("div", {}, [list]);
    inner.push(list);
  }
  const dialog = element("section", { role: "dialog" }, [
    element("h2", {}, [], "Usage"),
    element("input"),
    list,
  ]);
  const outer = [];
  let root = dialog;
  for (let i = 0; i < 20; i++) {
    root = element("div", {}, [root]);
    outer.push(root);
  }
  let unsafeChecks = 0, dialogChecks = 0, climbs = 0;
  for (const node of [...outer, ...inner]) {
    const orig = node.matches;
    node.matches = function (selector) {
      if (selector.startsWith("input,")) unsafeChecks++;
      else if (selector === '[role="dialog"]') dialogChecks++;
      return orig.call(this, selector);
    };
  }
  for (const node of inner.slice(3)) {
    const parent = node.parentElement;
    Object.defineProperty(node, "parentElement", {
      configurable: true,
      get() { climbs++; return parent; },
    });
  }
  assert.deepEqual(run("claude", [root]), [week]);
  assert.equal(unsafeChecks, outer.length);
  assert.equal(dialogChecks, outer.length + inner.length);
  assert.equal(climbs, inner.slice(3).length * 2);

  const nestedOffer = element("div", { role: "group", "aria-label": "Weekly reset" },
    [button("Reset for free")], "Weekly reset\nExpires Dec 25, 2:59 AM EST\nReset for free");
  const nestedMeter = element("div", {}, [
    element("div", { role: "meter", "aria-valuetext": daily[1] }),
  ], [daily[0], daily[2]].join("\n"));
  const nestedDialog = element("div", { role: "dialog" }, [nestedMeter, nestedOffer]);
  const host = panel([week]);
  nestedDialog.parentElement = host;
  host.children.push(nestedDialog);
  assert.deepEqual(run("claude", [host], { labels: [week[0], daily[0]] }), [week]);
  assert.equal(run("claude", [host], { labels: [daily[0]] }), null);
  assert.deepEqual(run("claude", [host], { offers: true }),
    { rows: [week], offer: { rows: [week], weekly_reset: "", boost_until: "", claim_by: "" } });
  assert.deepEqual(run("claude", [element("div", { role: "dialog" }, [panel([week])])]), [week]);
});

test("non-HTML controls and headings without innerText do not break reads", () => {
  const svg = (tag, attrs) => {
    const node = element(tag, attrs);
    delete node.innerText;
    return node;
  };
  const icon = svg("svg", { role: "button", "aria-label": "Help" });
  const link = svg("a", { href: "#help" });
  assert.deepEqual(run("openai", [button(), icon, link, table()]), [credit]);
  for (const extra of [
    svg("svg", { role: "button", "aria-label": "Next page" }),
    element("form", {}, [svg("svg", { role: "button", "aria-label": "Next page" })]),
  ]) {
    assert.equal(run("openai", [button(), table(), extra]), null);
  }
  const paged = table();
  const foot = element("tfoot", {}, [svg("svg", { role: "button", "aria-label": "Load more" })]);
  foot.parentElement = paged;
  paged.children.push(foot);
  assert.equal(run("openai", [button(), paged]), null);

  const p = panel([week]);
  const badge = svg("svg", { role: "heading" });
  badge.parentElement = p;
  p.children.unshift(badge);
  assert.deepEqual(run("claude", [p]), [week]);
});

test("Claude usage rejects headings, meter cards and offers containing nested dialogs", () => {
  const headingDialog = element("section", { role: "dialog" }, [
    element("h2", {}, [element("div", { role: "dialog" }, [], "Usage")], "Usage"),
    element("div", {}, [
      element("div", { role: "meter", "aria-valuetext": week[1] }),
    ], [week[0], week[2]].join("\n")),
  ]);
  assert.equal(run("claude", [headingDialog]), null);

  const cardDialog = element("section", { role: "dialog" }, [
    element("h2", {}, [], "Usage"),
    element("div", {}, [
      element("div", { role: "meter", "aria-valuetext": week[1] }),
      element("div", { role: "dialog" }, [], [week[0], week[2]].join("\n")),
    ], [week[0], week[2]].join("\n")),
  ]);
  assert.equal(run("claude", [cardDialog]), null);

  const p = panel([week]);
  const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
    [button("Reset for free"), element("div", { role: "dialog" }, [], "Expires Dec 25, 2:59 AM EST")],
    "Weekly reset\nExpires Dec 25, 2:59 AM EST\nReset for free");
  const gift = element("div", { role: "group", "aria-label": "2x usage and a free reset" },
    [element("div", { role: "dialog" }, [],
      "As a holiday gift, you get up to 2x usage until Jan 3, 4 PM PT, plus a limit reset to use by Dec 25, 2:59 AM EST.")],
    "As a holiday gift, you get up to 2x usage until Jan 3, 4 PM PT, plus a limit reset to use by Dec 25, 2:59 AM EST.");
  for (const item of [reset, gift]) { item.parentElement = p; p.children.push(item); }
  assert.deepEqual(run("claude", [p], { offers: true }),
    { rows: [week], offer: { rows: [week], weekly_reset: "", boost_until: "", claim_by: "" } });
});

test("a balance on an expired or inactive OpenAI grant gives no credit", () => {
  for (const state of ["Expired", "Inactive"]) {
    assert.deepEqual(run("openai", [button(), table([credit.with(1, state)])]), []);
  }
});

test("a verified grant table with nothing left is an empty reading, not a failure", () => {
  const used = credit.with(2, "$0 / $20");
  const old = ["Oct 1, 2030", "Expired", "$0 / $10", "-"];
  for (const rows of [[], [old], [used, old]]) {
    assert.deepEqual(run("openai", [button(), table(rows)]), []);
  }
  const drained = promo.with(1, "$0 of $30");
  for (const rows of [[], [drained]]) {
    assert.deepEqual(run("anthropic", [button(), table(rows, true)], { labels: [] }), []);
  }
  // A used-up row with a bad date still fails the whole table.
  assert.equal(run("openai", [button(), table([used.with(3, "soon")])]), null);
});

test("reject billing grant tables and Grok weekly readings inside dialogs", () => {
  const label = "Weekly included usage";
  const reset = "Resets Mar 4, 2031 (UTC)";
  const region = () => element("div", { role: "region", "aria-label": label }, [
    element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
      "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" }),
  ], "Weekly\n" + reset);
  for (const [tag, attrs] of [
    ["dialog", { open: "" }], ["div", { role: "dialog" }], ["div", { role: "alertdialog" }],
  ]) {
    assert.equal(run("openai", [button(), element(tag, attrs, [table()])]), null);
    assert.equal(run("anthropic", [button(), element(tag, attrs, [table([promo], true)])], { labels: [] }), null);
    assert.equal(run("grok", [button(), element(tag, attrs, [region()])], { labels: ["weekly"] }), null);
  }
  for (const role of ["dialog", "alertdialog"]) {
    const t = table();
    t.attrs.role = role;
    assert.equal(run("openai", [button(), t]), null);
  }
  const notice = () => element("dialog", { open: "" }, [], "Notice");
  assert.deepEqual(run("openai", [button(), notice(), table()]), [credit]);
  assert.deepEqual(run("grok", [button(), notice(), region()], { labels: ["weekly"] }),
    [["weekly", "24% used", reset]]);
});

test("billing skips layout checks on non-pagination rel links", () => {
  let rects = 0, styles = 0;
  const watch = link => {
    const measure = link.getBoundingClientRect;
    link.getBoundingClientRect = function () {
      rects++;
      return measure.call(this);
    };
    Object.defineProperty(link, "css", { get() { styles++; return {}; } });
    return link;
  };
  const invoiceLinks = Array.from({ length: 20 }, (_, i) =>
    watch(element("a", { href: "#invoice-" + i, rel: "noopener noreferrer" }, [], "Invoice " + i)));
  const invoices = element("table", {}, invoiceLinks);
  const plain = watch(element("a", { rel: "noopener" }, [], "Docs"));
  assert.deepEqual(run("openai", [button(), table(), invoices, plain]), [credit]);
  assert.equal(rects, 0);
  assert.equal(styles, 0);

  const next = element("a", { href: "#2", rel: "noopener next" }, [], "2");
  next.parentElement = invoices;
  invoices.children.push(next);
  assert.equal(run("openai", [button(), table(), invoices, plain]), null);

  next.attrs.hidden = "";
  assert.deepEqual(run("openai", [button(), table(), invoices, plain]), [credit]);

  const nav = element("nav", { "aria-label": "Table pagination" });
  assert.equal(run("openai", [button(), table(), invoices, nav]), null);
  nav.attrs.hidden = "";
  assert.deepEqual(run("openai", [button(), table(), invoices, nav]), [credit]);
});
