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
  context.countRows = opts.countRows;
  if (opts.Set) context.Set = opts.Set;
  const count = opts.countRows ?
    "const every = Array.prototype.every; Array.prototype.every = function (...args) { " +
    "if (this.length === 5 && typeof this[0] === 'string') countRows(); " +
    "return every.apply(this, args); }; " : "";
  return structuredClone(vm.runInNewContext(
    count + "(" + readDashboard.toString() + ")(source, account, labels, offers)", context));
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
  const t = Object.assign(element("table", {}, [head, body]), { tHead: head, tBodies: [body] });
  Object.defineProperty(t, "rows", {
    get() { return this.children.flatMap(c => c.tag === "tr" ? [c] : c.rows || []); },
  });
  return t;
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

test("progress bars cannot supply the billing account label", () => {
  const wrapped = element("div", { role: "progressbar" }, [button()]);
  const nested = element("button", {}, [element("div", { role: "progressbar" }, [], org)], org);
  for (const account of [wrapped, nested]) {
    assert.equal(run("openai", [account, table()]), null);
    assert.deepEqual(run("openai", [button(), account, table()]), [credit]);
  }
});

test("billing waits for the account selector to finish updating", () => {
  const busy = { "aria-busy": "true" };
  for (const selector of [element("button", busy, [], org), element("div", busy, [button()])]) {
    assert.equal(run("openai", [selector, table()]), null);
    selector.attrs["aria-busy"] = "false";
    assert.deepEqual(run("openai", [selector, table()]), [credit]);
    selector.attrs["aria-busy"] = "true";
  }
});

test("billing waits for an account label to finish updating", () => {
  const label = element("span", { "aria-busy": "true" }, [], org);
  const account = element("button", {}, [label], org);
  assert.equal(run("openai", [account, table()]), null);
  assert.equal(run("openai", [button(), account, table()]), null);
  label.attrs["aria-busy"] = "false";
  assert.deepEqual(run("openai", [account, table()]), [credit]);
});

test("billing waits for a busy account label after an unsafe child", () => {
  const account = element("button", {}, [
    element("input"), element("span", { "aria-busy": "true" }, [], org),
  ], org);
  assert.equal(run("openai", [button(), account, table()]), null);
});

test("reject ambiguous, incomplete, paginated or non-rendered grant tables", () => {
  for (const change of [
    t => { t.tHead.rows[0].cells[0].innerText = "New heading"; },
    t => { t.tHead.rows[0].cells[0].colSpan = 2; },
    t => { t.tHead.rows[0].cells[0].rowSpan = 2; },
    t => { t.attrs["aria-rowcount"] = "16"; },
    t => { t.attrs["aria-colcount"] = "5"; },
    (t, r) => {
      t.tHead.rows[0].attrs["aria-rowindex"] = "3";
      r.attrs["aria-rowindex"] = "2";
    },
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
  for (const extra of [table(), button("Next page"), button("Prev"), button("Prev page"),
    button("Show more rows"), button("Load more rows"),
    element("nav", { "aria-label": "Pagination" })]) {
    assert.equal(run("openai", [button(), table(), extra]), null);
  }
});

test("grant rows must start in the first column", () => {
  const t = table();
  for (const row of [t.tHead.rows[0], t.tBodies[0].rows[0]]) {
    row.attrs["aria-colindex"] = "2";
    assert.equal(run("openai", [button(), t]), null);
    row.attrs["aria-colindex"] = "1";
    assert.deepEqual(run("openai", [button(), t]), [credit]);
  }
});

test("grant column indices must match their displayed positions", () => {
  for (const section of [t => t.tHead, t => t.tBodies[0]]) {
    const t = table();
    const balance = section(t).rows[0].cells[2];
    balance.attrs["aria-colindex"] = "4";
    assert.equal(run("openai", [button(), t]), null);
    balance.attrs["aria-colindex"] = "3";
    assert.deepEqual(run("openai", [button(), t]), [credit]);
  }
});

test("reject grant rows directly under the table", () => {
  const t = table();
  const row = table().tBodies[0].rows[0];
  row.parentElement = t;
  t.children.push(row);
  assert.equal(run("openai", [button(), t]), null);
});

test("reject grant tables with footer rows", () => {
  const t = table();
  const foot = element("tfoot", {}, [element("tr")]);
  foot.rows = foot.children;
  foot.parentElement = t;
  t.children.push(foot);
  t.tFoot = foot;
  assert.equal(run("openai", [button(), t]), null);
});

test("billing measures only tables with the expected header width", () => {
  const others = Array.from({ length: 20 }, () => table([promo], true));
  const target = table();
  let checks = 0;
  for (const t of [...others, target]) {
    const measure = t.getBoundingClientRect;
    t.getBoundingClientRect = function () {
      checks++;
      return measure.call(this);
    };
  }
  assert.deepEqual(run("openai", [button(), ...others, target]), [credit]);
  assert.equal(checks, 1);
});

test("billing stops inspecting tables after a second matching table", () => {
  let checks = 0;
  const tables = Array.from({ length: 20 }, () => {
    const t = table();
    const measure = t.getBoundingClientRect;
    t.getBoundingClientRect = function () {
      checks++;
      return measure.call(this);
    };
    return t;
  });
  assert.equal(run("openai", [button(), ...tables]), null);
  assert.equal(checks, 2);
});

test("reject grant tables nested in unsafe containers", () => {
  for (const tag of ["form", "table", "button", "a"]) {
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
  for (const rows of [[], [credit, credit], [credit, other], [credit.slice(0, 3)],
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

test("incomplete grant tables are rejected before measuring rows", () => {
  const rows = Array.from({ length: 20 }, (_, i) => [String(i), ...promo.slice(1)]);
  const t = table(rows, true);
  t.attrs["aria-rowcount"] = "22";
  let checks = 0;
  for (const tr of t.tBodies[0].rows) {
    const measure = tr.getBoundingClientRect;
    tr.getBoundingClientRect = function () {
      checks++;
      return measure.call(this);
    };
  }
  assert.equal(run("anthropic", [button(), t], { labels: [] }), null);
  assert.equal(checks, 0);
  t.attrs["aria-rowcount"] = "21";
  assert.deepEqual(run("anthropic", [button(), t], { labels: [] }), rows);
  assert.equal(checks, rows.length);
});

test("oversized grant tables are rejected before measuring rows", () => {
  const rows = Array.from({ length: 33 }, (_, i) => [String(i), ...promo.slice(1)]);
  const t = table(rows, true);
  let checks = 0;
  for (const tr of t.tBodies[0].rows) {
    const measure = tr.getBoundingClientRect;
    tr.getBoundingClientRect = function () {
      checks++;
      return measure.call(this);
    };
  }
  assert.equal(run("anthropic", [button(), t], { labels: [] }), null);
  assert.equal(checks, 0);
});

test("busy grant tables are rejected before reading page controls", () => {
  const t = table();
  let reads = 0;
  const nav = Array.from({ length: 20 }, () => {
    const b = button("Details");
    Object.defineProperty(b, "innerText", { get() { reads++; return "Details"; } });
    return b;
  });
  t.attrs["aria-busy"] = "true";
  assert.equal(run("openai", [button(), ...nav, t]), null);
  assert.equal(reads, 0);
  t.attrs["aria-busy"] = "false";
  assert.deepEqual(run("openai", [button(), ...nav, t]), [credit]);
  assert.equal(reads, nav.length);
});

test("oversized grant tables are rejected before checking their controls", () => {
  const rows = Array.from({ length: 33 }, (_, i) => [String(i), ...promo.slice(1)]);
  const t = table(rows, true);
  let checks = 0;
  for (const tr of t.tBodies[0].rows.slice(0, 20)) {
    const control = button("Details");
    const closest = control.closest;
    control.closest = function (selector) {
      if (selector === "form,table") checks++;
      return closest.call(this, selector);
    };
    control.parentElement = tr.cells[0];
    tr.cells[0].children.push(control);
  }
  assert.equal(run("anthropic", [button(), t], { labels: [] }), null);
  assert.equal(checks, 0);
});

test("grant duplicate checks do not compare every earlier row", () => {
  const rows = Array.from({ length: 32 }, (_, i) => [String(i), ...promo.slice(1)]);
  let checks = 0;
  assert.deepEqual(run("anthropic", [button(), table(rows, true)],
    { labels: [], countRows: () => { checks++; } }), rows);
  assert.equal(checks, 32);
  assert.equal(run("anthropic", [button(), table([...rows.slice(0, 31), rows[0]], true)],
    { labels: [] }), null);
});

test("grant cells share the page control search across table bodies", () => {
  const rows = Array.from({ length: 20 }, (_, i) => [String(i), ...promo.slice(1)]);
  const t = table(rows, true);
  const bodies = [t.tBodies[0]];
  for (let i = 1; i < rows.length; i++) {
    const extra = element("tbody");
    extra.parentElement = t;
    t.children.push(extra);
    bodies.push(extra);
  }
  const moving = [...bodies[0].rows];
  bodies[0].rows.length = 0;
  moving.forEach((tr, i) => {
    const body = bodies[i];
    body.children.push(tr);
    body.rows = body.children;
    tr.parentElement = body;
  });
  t.tBodies = bodies;
  const selector = 'button,[role="button"],a[href],[role="link"]';
  let bodySearches = 0, cellSearches = 0, inBody = false;
  for (const body of t.tBodies) {
    const queryBody = body.querySelectorAll;
    body.querySelectorAll = function (s) {
      if (s !== selector) return queryBody.call(this, s);
      bodySearches++;
      inBody = true;
      try { return queryBody.call(this, s); } finally { inBody = false; }
    };
  }
  for (const body of t.tBodies) for (const tr of body.rows) for (const cell of tr.cells) {
    const queryCell = cell.querySelectorAll;
    cell.querySelectorAll = function (s) {
      if (s === selector && !inBody) cellSearches++;
      return queryCell.call(this, s);
    };
  }
  assert.deepEqual(run("anthropic", [button(), t], { labels: [] }), rows);
  assert.equal(bodySearches, 0);
  assert.equal(cellSearches, 0);
});

test("grant cells cannot carry text from embedded controls", () => {
  for (const control of [button("private note"), element("a", { href: "#note" }, [], "private note")]) {
    const t = table([["Sample grant private note", ...promo.slice(1)]], true);
    const name = t.tBodies[0].rows[0].cells[0];
    control.parentElement = name;
    name.children.push(control);
    assert.equal(run("anthropic", [button(), t], { labels: [] }), null);
  }
});

test("grant cells cannot carry text from a plain link", () => {
  const t = table([["Sample grant private note", ...promo.slice(1)]], true);
  const name = t.tBodies[0].rows[0].cells[0];
  const link = element("a", {}, [], "private note");
  link.parentElement = name;
  name.children.push(link);
  assert.equal(run("anthropic", [button(), t], { labels: [] }), null);
});

test("readings cannot carry text from controls that are not visible", () => {
  const label = "Weekly included usage";
  const reset = "Resets Mar 4, 2031 (UTC)";
  for (const hide of [
    node => { node.css = { opacity: "0" }; },
    node => { node.attrs["aria-hidden"] = "true"; },
  ]) {
    const add = (parent, value) => {
      const control = button(value);
      hide(control);
      control.parentElement = parent;
      parent.children.push(control);
      return control;
    };
    const row = ["Sample grant private note", ...promo.slice(1)];
    const t = table([row], true);
    const note = add(t.tBodies[0].rows[0].cells[0], "private note");
    assert.equal(run("anthropic", [button(), t], { labels: [] }), null);
    note.innerText = "";
    assert.deepEqual(run("anthropic", [button(), t], { labels: [] }), [row]);

    const p = panel();
    add(p.children[1], week[2]);
    assert.equal(run("claude", [p]), null);

    const region = element("div", { role: "region", "aria-label": label }, [
      element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
        "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" }),
    ], "Weekly\n" + reset);
    add(region, reset);
    assert.equal(run("grok", [button(), region], { labels: ["weekly"] }), null);
  }
});

test("reject grant names supplied by form output", () => {
  const t = table([["private note", ...promo.slice(1)]], true);
  const name = t.tBodies[0].rows[0].cells[0];
  const output = element("output", {}, [], name.innerText);
  output.parentElement = name;
  name.children.push(output);
  assert.equal(run("anthropic", [button(), t]), null);
});

test("reject grant names supplied by a custom text box", () => {
  const t = table([["private note", ...promo.slice(1)]], true);
  const name = t.tBodies[0].rows[0].cells[0];
  const editor = element("div", { role: "textbox" }, [], name.innerText);
  editor.parentElement = name;
  name.children.push(editor);
  assert.equal(run("anthropic", [button(), t]), null);
});

test("reject grant names supplied by a combo, search or list box", () => {
  for (const role of ["combobox", "searchbox", "listbox"]) {
    const t = table([promo], true);
    const name = t.tBodies[0].rows[0].cells[0];
    const control = element("div", { role }, [], name.innerText);
    control.parentElement = name;
    name.children.push(control);
    assert.equal(run("anthropic", [button(), t], { labels: [] }), null);

    const direct = table([promo], true);
    direct.attrs.role = role;
    assert.equal(run("anthropic", [button(), direct], { labels: [] }), null);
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
  assert.equal(run("openai", [button(), table([exhausted])]), null);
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
  group.attrs["aria-disabled"] = "true";
  assert.equal(run("claude", [p], opts).offer.weekly_reset, "");
  delete group.attrs["aria-disabled"];
  group.children[0].disabled = true;
  assert.equal(run("claude", [p], opts).offer.weekly_reset, "");
  p.children.push(group);
  assert.equal(run("claude", [p], opts), null);
});

test("offer capture does not take promotion text from controls", () => {
  const message = "As a holiday gift, you get up to 2x usage until Jan 3, 4 PM PT, plus a limit reset to use by Dec 25, 2:59 AM EST.";
  for (const control of [button(message), element("a", {}, [], message),
    element("div", { role: "button" }, [], message), element("div", { role: "link" }, [], message)]) {
    const p = panel();
    const gift = element("div", { role: "group", "aria-label": "2x usage and a free reset" },
      [control], message);
    gift.parentElement = p;
    p.children.push(gift);
    const offer = run("claude", [p], { offers: true }).offer;
    assert.equal(offer.boost_until, "");
    assert.equal(offer.claim_by, "");
  }
});

test("offer capture does not take promotion text from controls that are not visible", () => {
  const message = "As a holiday gift, you get up to 2x usage until Jan 3, 4 PM PT, plus a limit reset to use by Dec 25, 2:59 AM EST.";
  for (const hide of [
    node => { node.css = { opacity: "0" }; },
    node => { node.attrs["aria-hidden"] = "true"; },
  ]) {
    const p = panel();
    const control = button(message);
    hide(control);
    const gift = element("div", { role: "group", "aria-label": "2x usage and a free reset" },
      [control], message);
    gift.parentElement = p;
    p.children.push(gift);
    const offer = run("claude", [p], { offers: true }).offer;
    assert.equal(offer.boost_until, "");
    assert.equal(offer.claim_by, "");
    for (const label of ["", "Details"]) {
      control.innerText = label;
      const kept = run("claude", [p], { offers: true }).offer;
      assert.equal(kept.boost_until, "Jan 3, 4 PM PT");
      assert.equal(kept.claim_by, "Dec 25, 2:59 AM EST");
    }
  }
});

test("offer capture ignores groups inside controls", () => {
  const p = panel();
  const gift = element("div", { role: "group", "aria-label": "2x usage and a free reset" },
    [], "As a holiday gift, you get up to 2x usage until Jan 3, 4 PM PT, plus a limit reset to use by Dec 25, 2:59 AM EST.");
  const control = element("button", {}, [gift]);
  control.parentElement = p;
  p.children.push(control);
  const offer = run("claude", [p], { offers: true }).offer;
  assert.equal(offer.boost_until, "");
  assert.equal(offer.claim_by, "");
});

test("offer capture climbs shared control ancestry once however many groups it has", () => {
  const depth = 20;
  const groups = Array.from({ length: 20 }, () =>
    element("div", { role: "group", "aria-label": "2x usage and a free reset" }));
  const holder = element("div", {}, groups);
  const chain = [holder];
  let branch = holder;
  for (let i = 0; i < depth; i++) {
    branch = element("div", {}, [branch]);
    chain.push(branch);
  }
  const control = element("button", {}, [branch]);
  let climbs = 0;
  for (const node of [...groups, ...chain]) {
    const parent = node.parentElement;
    Object.defineProperty(node, "parentElement", {
      configurable: true,
      get() { climbs++; return parent; },
    });
  }
  const p = panel([week]);
  control.parentElement = p;
  p.children.push(control);
  assert.deepEqual(run("claude", [p], { offers: true }),
    { rows: [week], offer: { rows: [week], weekly_reset: "", boost_until: "", claim_by: "" } });
  assert.equal(climbs, depth + groups.length + 1);
});

test("Claude usage skips offer controls when offers are off", () => {
  const p = panel();
  let checks = 0;
  const controls = Array.from({ length: 20 }, () => {
    const b = button("Details");
    const matches = b.matches;
    b.matches = function (selector) {
      if (selector === 'div[role="meter"]') checks++;
      return matches.call(this, selector);
    };
    return b;
  });
  const group = element("div", { role: "group" }, controls);
  group.parentElement = p;
  p.children.push(group);
  assert.deepEqual(run("claude", [p]), [week]);
  assert.equal(checks, 0);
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

test("offer capture stops measuring groups after a second visible match", () => {
  for (const title of ["Weekly reset", "2x usage and a free reset"]) {
    const p = panel();
    let checks = 0;
    for (let i = 0; i < 20; i++) {
      const g = element("div", { role: "group", "aria-label": title });
      const measure = g.getBoundingClientRect;
      g.getBoundingClientRect = function () {
        checks++;
        return measure.call(this);
      };
      g.parentElement = p;
      p.children.push(g);
    }
    assert.equal(run("claude", [p], { offers: true }), null);
    assert.equal(checks, 2);
  }
});

test("offer capture stops checking reset buttons after a second match", () => {
  const p = panel();
  let checks = 0;
  const controls = Array.from({ length: 20 }, () => {
    const b = button("Reset for free");
    const matches = b.matches;
    b.matches = function (selector) {
      if (selector === "button") checks++;
      return matches.call(this, selector);
    };
    return b;
  });
  const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
    controls, "Expires Dec 25, 2:59 AM EST");
  reset.parentElement = p;
  p.children.push(reset);
  assert.equal(run("claude", [p], { offers: true }).offer.weekly_reset, "");
  assert.equal(checks, 2);
});

test("offer capture skips reset text without exactly one usable button", () => {
  for (const count of [0, 1, 2]) {
    const p = panel();
    const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
      Array.from({ length: count }, () => button("Reset for free")));
    let reads = 0;
    Object.defineProperty(reset, "innerText", {
      get() { reads++; return "Expires Dec 25, 2:59 AM EST"; },
    });
    reset.parentElement = p;
    p.children.push(reset);
    const result = run("claude", [p], { offers: true });
    assert.equal(result.offer.weekly_reset, count === 1 ? "Dec 25, 2:59 AM EST" : "");
    assert.equal(reads, count === 1 ? 1 : 0);
  }
});

test("offer capture does not take expiry text from a reset button", () => {
  const p = panel();
  const control = element("button", { "aria-label": "Reset for free Weekly reset" },
    [], "Expires Dec 25, 2:59 AM EST");
  const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
    [control], "Expires Dec 25, 2:59 AM EST");
  reset.parentElement = p;
  p.children.push(reset);
  assert.equal(run("claude", [p], { offers: true }).offer.weekly_reset, "");
  control.innerText = "";
  assert.equal(run("claude", [p], { offers: true }).offer.weekly_reset, "Dec 25, 2:59 AM EST");
});

test("offer capture does not take expiry text from another button", () => {
  for (const label of ["Expires Dec 25, 2:59 AM EST", "Expires Dec 25, 2:59 AM EST\nDetails"]) {
    const p = panel();
    const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
      [button("Reset for free"), button(label)],
      "Weekly reset\nExpires Dec 25, 2:59 AM EST\nReset for free");
    reset.parentElement = p;
    p.children.push(reset);
    assert.equal(run("claude", [p], { offers: true }).offer.weekly_reset, "");
  }
});

test("offer capture does not take expiry text from links or ARIA controls", () => {
  const expiry = "Expires Dec 25, 2:59 AM EST";
  for (const control of [
    element("a", {}, [], "Details"),
    element("div", { role: "button" }, [], "Details"),
    element("div", { role: "link" }, [], "Details"),
  ]) {
    const p = panel();
    const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
      [button("Reset for free"), control],
      "Weekly reset\n" + expiry + "\nReset for free");
    reset.parentElement = p;
    p.children.push(reset);
    assert.equal(run("claude", [p], { offers: true }).offer.weekly_reset, "Dec 25, 2:59 AM EST");
    for (const label of [expiry, expiry + "\nDetails"]) {
      control.innerText = label;
      assert.equal(run("claude", [p], { offers: true }).offer.weekly_reset, "");
    }
  }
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

test("Grok stops measuring weekly regions and meters after a second visible match", () => {
  const label = "Weekly included usage";
  for (const role of ["region", "meter"]) {
    let checks = 0;
    const nodes = Array.from({ length: 32 }, () => {
      const node = element("div", { role, "aria-label": label });
      const measure = node.getBoundingClientRect;
      node.getBoundingClientRect = function () {
        checks++;
        return measure.call(this);
      };
      return node;
    });
    const regions = role === "region" ? nodes :
      [element("div", { role: "region", "aria-label": label }, nodes)];
    assert.equal(run("grok", [button(), ...regions], { labels: ["weekly"] }), null);
    assert.equal(checks, 2);
  }
});

test("Grok reads a single matching weekly meter and ignores plan and API values", () => {
  const label = "Weekly included usage";
  const reset = "Resets Mar 4, 2031 (UTC)";
  const bar = () => element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
    "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" });
  const region = () => element("div", { role: "region", "aria-label": label }, [bar()], "Weekly\n" + reset);
  const usage = region();
  const api = element("div", { role: "region", "aria-label": "API credit" }, [bar()]);
  Object.defineProperty(api, "innerText", { get() { throw Error("out of scope"); } });
  const options = { labels: ["weekly"] };
  assert.deepEqual(run("grok", [button(), api, usage], options), [["weekly", "24% used", reset]]);
  assert.equal(run("grok", [button("Other"), usage], options), null);
  assert.equal(run("grok", [button(), usage, region()], options), null);
  assert.equal(run("grok", [button(), usage], { labels: ["credit"] }), null);
  for (const change of [
    r => { r.innerText += "\n" + reset; },
    r => { r.innerText = reset.replace("UTC", "EST"); },
    r => { r.attrs.hidden = ""; },
    r => { r.children.push(element("div", { role: "progressbar" })); },
    r => { r.children.push(bar()); },
    r => { r.children[0].attrs["aria-valuenow"] = "25"; },
    r => { r.children[0].attrs["aria-valuemax"] = "99"; },
    r => { r.children[0].attrs["aria-label"] = "Plan"; },
  ]) {
    const r = region();
    change(r);
    assert.equal(run("grok", [button(), r], options), null);
  }
  for (const tag of ["form", "table", "button", "a"]) {
    assert.equal(run("grok", [button(), element(tag, {}, [region()])], options), null);
  }
  for (const role of ["button", "link"]) {
    const r = region();
    const control = element("div", { role }, [r.children[0]]);
    control.parentElement = r;
    r.children[0] = control;
    assert.equal(run("grok", [button(), r], options), null);
  }
});

test("Grok rejects reset dates supplied by embedded controls", () => {
  const label = "Weekly included usage";
  const reset = "Resets Mar 4, 2031 (UTC)";
  for (const control of [button("Details"), element("a", {}, [], "Details"),
    element("div", { role: "button" }, [], "Details"),
    element("div", { role: "link" }, [], "Details")]) {
    const bar = element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
      "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" });
    const region = element("div", { role: "region", "aria-label": label }, [bar, control],
      "Weekly\n" + reset);
    assert.deepEqual(run("grok", [button(), region], { labels: ["weekly"] }),
      [["weekly", "24% used", reset]]);
    control.innerText = reset;
    assert.equal(run("grok", [button(), region], { labels: ["weekly"] }), null);
  }
});

test("Grok searches ancestors only for buttons with the account label", () => {
  const label = "Weekly included usage";
  const reset = "Resets Mar 4, 2031 (UTC)";
  const region = element("div", { role: "region", "aria-label": label }, [
    element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
      "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" }),
  ], "Weekly\n" + reset);
  let searches = 0;
  const nav = Array.from({ length: 20 }, (_, i) => {
    const b = button("Nav " + i);
    const closest = b.closest;
    b.closest = function (selector) {
      searches++;
      return closest.call(this, selector);
    };
    return b;
  });
  const options = { labels: ["weekly"] };
  assert.deepEqual(run("grok", [button(), ...nav, region], options), [["weekly", "24% used", reset]]);
  assert.equal(searches, 0);
  assert.equal(run("grok", [element("form", {}, [button()]), ...nav, region], options), null);
});

test("Grok rejects weekly usage inside a progress bar", () => {
  const label = "Weekly included usage";
  const bar = element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
    "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" });
  const region = element("div", { role: "region", "aria-label": label }, [bar],
    "Weekly\nResets Mar 4, 2031 (UTC)");
  const wrapped = element("div", { role: "progressbar" }, [region]);
  assert.equal(run("grok", [button(), wrapped], { labels: ["weekly"] }), null);
});

test("reject missing, duplicate, obscured or malformed meters", () => {
  assert.equal(run("claude", [panel(), panel()]), null);
  assert.equal(run("claude", [panel()], { account: org }), null);
  for (const labels of [[], null, ["Reading"], [week[0], week[0]], [week[0], daily[0]]]) {
    assert.equal(run("claude", [panel()], { labels }), null);
  }
  assert.equal(run("claude", [panel()], { labels: [week[0], week[0]], offers: true }), null);
  for (const rows of [[week, week], [week.slice(0, 2), week], [[week[0], "101% used", week[2]]],
    [[week[0], "1% left", week[2]]], [[week[0], "01% used", week[2]]], [[week[0], week[1], "Resets later"]],
    [[week[0], week[1], week[2] + "\n" + week[2]]]]) {
    assert.equal(run("claude", [panel(rows)]), null);
  }
  const p = panel();
  p.children[1].css = { visibility: "hidden" };
  assert.equal(run("claude", [p]), null);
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

test("hidden subtrees and visible ancestors are checked once per read", () => {
  let styles = 0;
  const hidden = Array.from({ length: 60 }, (_, i) => {
    const b = element("button", { "aria-label": "Next page" });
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

test("billing scans the page once for account controls and pagination", () => {
  const probe = button("Nav");
  let scans = 0;
  const query = probe.querySelectorAll;
  probe.querySelectorAll = function (selector) {
    if (selector.includes("button") || selector.includes("pagination")) scans++;
    return query.call(this, selector);
  };
  const links = Array.from({ length: 20 }, (_, i) =>
    element("a", { href: "#help-" + i, rel: "help" }, [], "Help " + i));
  assert.deepEqual(run("openai", [button(), probe, table(), ...links]), [credit]);
  assert.equal(scans, 1);
});

test("billing does not copy page controls into a set", () => {
  let copied = 0;
  class CountingSet extends Set {
    constructor(values) {
      if (values) {
        values = Array.from(values);
        copied += values.length;
      }
      super(values);
    }
  }
  const nav = Array.from({ length: 20 }, (_, i) => button("Nav " + i));
  assert.deepEqual(run("openai", [button(), table(), ...nav], { Set: CountingSet }), [credit]);
  assert.equal(copied, 0);
});

test("billing measures only controls that can affect account or pagination checks", () => {
  let rects = 0;
  const watch = control => {
    const measure = control.getBoundingClientRect;
    control.getBoundingClientRect = function () {
      rects++;
      return measure.call(this);
    };
    return control;
  };
  const account = watch(button());
  const links = Array.from({ length: 20 }, (_, i) =>
    watch(element("a", { href: "#help-" + i, rel: "help" }, [], "Help " + i)));
  assert.deepEqual(run("openai", [account, table(), ...links]), [credit]);
  assert.equal(rects, 1);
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

test("reject grant tables paginated by a plain link", () => {
  for (const extra of [
    element("a", { href: "#next" }, [], "Next page"),
    element("span", { role: "link", "aria-label": "Next page" }, [], ">"),
    element("a", { href: "#previous", "aria-label": "Go to previous page" }, [], ">"),
    element("a", { href: "#2", rel: "nofollow next" }, [], "2"),
    element("a", { href: "#2", rel: "NEXT" }, [], "2"),
    element("a", { href: "#1", rel: "previous" }, [], "1"),
  ]) {
    assert.equal(run("openai", [button(), table(), extra]), null);
  }
  const hidden = element("a", { href: "#next", hidden: "" }, [], "Next page");
  assert.deepEqual(run("openai", [button(), table(), hidden]), [credit]);
});

test("reject grant tables paginated by numbered page controls", () => {
  for (const label of ["Go to page 1", "Page 2", "Go to page 12"]) {
    for (const extra of [
      button(label),
      element("button", { "aria-label": label }, [], "2"),
      element("a", { href: "#page" }, [], label),
    ]) {
      assert.equal(run("openai", [button(), table(), extra]), null);
    }
  }
  assert.deepEqual(run("openai", [button(), table(), button("Page 1")]), [credit]);
});

test("Claude usage stops scanning dialogs after a second Usage match", () => {
  const first = panel();
  const second = panel();
  const others = Array.from({ length: 18 }, () => panel([], "Billing"));
  let scans = 0;
  for (const d of [first, second, ...others]) {
    const query = d.querySelectorAll;
    d.querySelectorAll = function (selector) {
      if (selector.includes('div[role="meter"]')) scans++;
      return query.call(this, selector);
    };
  }
  assert.equal(run("claude", [first, second, ...others]), null);
  assert.equal(scans, 2);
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
    const detailsLabel = details.innerText;
    Object.defineProperty(details, "innerText", { get() { textReads++; return detailsLabel; } });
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
  assert.equal(textReads, nav.length + rows.length);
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

test("billing checks table containment once for controls sharing a container", () => {
  const rows = Array.from({ length: 20 }, (_, i) => [String(i), ...promo.slice(1)]);
  const t = table(rows, true);
  for (const tr of t.tBodies[0].rows) {
    const details = button("Details");
    details.parentElement = tr.cells[0];
    tr.cells[0].children.push(details);
  }
  let checks = 0;
  const contains = t.contains;
  t.contains = function (node) {
    checks++;
    return contains.call(this, node);
  };
  assert.deepEqual(run("anthropic", [button(), t], { labels: [] }), rows);
  assert.equal(checks, 1);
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

test("Claude usage rejects a card containing a progress bar", () => {
  const p = panel();
  const card = p.children[1];
  const progress = element("div", { role: "progressbar" }, [], week[2]);
  progress.parentElement = card;
  card.children.push(progress);
  assert.equal(run("claude", [p]), null);

  const nativePanel = panel();
  const nativeCard = nativePanel.children[1];
  const native = element("progress", {}, [], week[2]);
  native.parentElement = nativeCard;
  nativeCard.children.push(native);
  assert.equal(run("claude", [nativePanel]), null);
});

test("a loading Claude card is not masked by a complete card with the same label", () => {
  for (const [partial, expected] of [[week, null], [daily, [week]]]) {
    const p = panel([partial.slice(0, 2), week]);
    const card = p.children[1];
    const progress = element("div", { role: "progressbar" });
    progress.parentElement = card;
    card.children.push(progress);
    assert.deepEqual(run("claude", [p]), expected);
  }
});

test("Claude usage ignores a dialog inside a progress bar", () => {
  const wrapped = element("div", { role: "progressbar" }, [panel()]);
  assert.equal(run("claude", [wrapped]), null);
  const native = element("progress", {}, [panel()]);
  assert.equal(run("claude", [native]), null);
  assert.deepEqual(run("claude", [panel(), wrapped]), [week]);
});

test("Claude usage rejects a heading wrapped in a control", () => {
  for (const [tag, attrs] of [["button", {}], ["a", {}],
    ["div", { role: "button" }], ["div", { role: "link" }]]) {
    const p = panel();
    const control = element(tag, attrs, [p.children[0]]);
    control.parentElement = p;
    p.children[0] = control;
    assert.equal(run("claude", [p]), null);
    assert.deepEqual(run("claude", [p, panel()]), [week]);
  }
});

test("Claude usage rejects a heading supplied by a control", () => {
  const p = panel();
  const control = button("Usage");
  control.parentElement = p.children[0];
  p.children[0].children.push(control);
  assert.equal(run("claude", [p]), null);
  control.innerText = "Details";
  assert.deepEqual(run("claude", [p]), [week]);
});

test("Claude usage rejects a label supplied by a control", () => {
  const p = panel();
  const card = p.children[1];
  const control = button(week[0]);
  control.parentElement = card;
  card.children.push(control);
  assert.equal(run("claude", [p]), null);
  control.innerText = "Details";
  assert.deepEqual(run("claude", [p]), [week]);
});

test("Claude usage rejects a reset supplied by a control", () => {
  for (const control of [button(week[2]), element("a", {}, [], week[2]),
    element("div", { role: "button" }, [], week[2]),
    element("div", { role: "link" }, [], week[2])]) {
    const p = panel();
    const card = p.children[1];
    control.parentElement = card;
    card.children.push(control);
    assert.equal(run("claude", [p]), null);
    control.innerText = "Details";
    assert.deepEqual(run("claude", [p]), [week]);
  }
});

test("Claude usage rejects a reset supplied by a summary control", () => {
  const p = panel();
  const card = p.children[1];
  const control = element("summary", {}, [], week[2]);
  control.parentElement = card;
  card.children.push(control);
  assert.equal(run("claude", [p]), null);
  control.innerText = "Details";
  assert.deepEqual(run("claude", [p]), [week]);
});

test("Claude usage rejects a meter supplied by a control", () => {
  for (const [tag, attrs] of [["button", {}], ["a", {}],
    ["div", { role: "button" }], ["div", { role: "link" }]]) {
    const p = panel();
    const card = p.children[1];
    assert.deepEqual(run("claude", [p]), [week]);
    const control = element(tag, attrs, [card.children[0]]);
    control.parentElement = card;
    card.children[0] = control;
    assert.equal(run("claude", [p]), null);
  }
  for (const role of ["button", "link"]) {
    const p = panel();
    p.children[1].attrs.role = role;
    assert.equal(run("claude", [p]), null);
  }
});

test("Claude usage rejects a complete card wrapped in a control", () => {
  for (const [tag, attrs] of [["button", {}], ["a", {}],
    ["div", { role: "button" }], ["div", { role: "link" }]]) {
    const p = panel();
    const control = element(tag, attrs, [p.children[1]]);
    control.parentElement = p;
    p.children[1] = control;
    assert.equal(run("claude", [p]), null);
  }
});

test("a complete Claude card cannot mask a wrapped partial card with the same label", () => {
  for (const [tag, attrs] of [["button", {}], ["a", {}],
    ["div", { role: "button" }], ["div", { role: "link" }]]) {
    const p = panel([week.slice(0, 2), week]);
    const control = element(tag, attrs, [p.children[1]]);
    control.parentElement = p;
    p.children[1] = control;
    assert.equal(run("claude", [p]), null);
  }
});

test("a complete Claude card cannot mask a clickable partial card or meter", () => {
  for (const [tag, attrs] of [["button", {}], ["a", {}],
    ["div", { role: "button" }], ["div", { role: "link" }]]) {
    for (const [partial, expected] of [[week, null], [daily, [week]]]) {
      const p = panel([partial.slice(0, 2), week]);
      const card = p.children[1];
      const control = element(tag, attrs, [card.children[0]]);
      control.parentElement = card;
      card.children[0] = control;
      assert.deepEqual(run("claude", [p]), expected);
      control.innerText = card.innerText;
      control.parentElement = p;
      p.children[1] = control;
      assert.deepEqual(run("claude", [p]), expected);
    }
  }
});

test("Claude usage rejects a reset supplied by a nested dialog", () => {
  const p = panel();
  const card = p.children[1];
  const nested = element("div", { role: "dialog" }, [], week[2]);
  nested.parentElement = card;
  card.children.push(nested);
  assert.equal(run("claude", [p]), null);
});

test("Claude usage stops reading controls at the first matching label or reset", () => {
  for (const label of [week[0], week[2], "Details"]) {
    const p = panel();
    const card = p.children[1];
    let reads = 0;
    for (let i = 0; i < 20; i++) {
      const control = button("Details");
      Object.defineProperty(control, "innerText", {
        get() { reads++; return i === 0 ? label : "Details"; },
      });
      control.parentElement = card;
      card.children.push(control);
    }
    assert.deepEqual(run("claude", [p]), label === "Details" ? [week] : null);
    assert.equal(reads, label === "Details" ? 20 : 1);
  }
});

test("Claude usage scans card controls once for label and reset", () => {
  const p = panel();
  const card = p.children[1];
  let scans = 0;
  const query = card.querySelectorAll;
  card.querySelectorAll = function (selector) {
    if (selector === 'button,a,[role="button"],[role="link"],summary') scans++;
    return query.call(this, selector);
  };
  assert.deepEqual(run("claude", [p]), [week]);
  assert.equal(scans, 1);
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
});

test("Claude usage looks once at each meter nobody asked for", () => {
  let looks = 0;
  const watch = node => {
    const value = node.innerText;
    Object.defineProperty(node, "innerText", { get() { looks++; return value; } });
    Object.defineProperty(node, "css", { get() { looks++; return {}; } });
    const measure = node.getBoundingClientRect;
    node.getBoundingClientRect = function () {
      looks++;
      return measure.call(this);
    };
    return node;
  };
  const others = Array.from({ length: 31 }, (_, i) => {
    let card = watch(element("div", { role: "meter", "aria-valuetext": "10% used" }));
    for (let depth = 0; depth < 5; depth++) {
      card = watch(element("div", {}, [card], ["Other " + i, week[2]].join("\n")));
    }
    return card;
  });
  const p = panel();
  // An outer line may join the label with the text beside it.
  const wrapper = element("div", {}, [p.children[1]], [week[0] + " Details", week[2]].join("\n"));
  wrapper.parentElement = p;
  p.children[1] = wrapper;
  for (const card of others) {
    card.parentElement = p;
    p.children.push(card);
  }
  assert.deepEqual(run("claude", [p]), [week]);
  assert.equal(looks, others.length);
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
  assert.equal(checks, 1);

  const nested = element("div", { role: "meter", "aria-valuetext": daily[1] }, [
    element("div", { role: "meter", "aria-valuetext": week[1] }),
  ], [week[0], week[2]].join("\n"));
  const dialog = element("section", { role: "dialog" }, [element("h2", {}, [], "Usage"), nested]);
  assert.equal(run("claude", [dialog]), null);
});

test("Claude usage checks deep containment only for requested cards", () => {
  const extra = Array.from({ length: 20 }, (_, i) => ["Other " + i, "10% used", week[2]]);
  const p = panel([week, ...extra]);
  const deepBar = element("div", { role: "meter", "aria-valuetext": daily[1] });
  let deep = element("div", {}, [deepBar], [daily[0], daily[2]].join("\n"));
  for (let i = 0; i < 6; i++) deep = element("div", {}, [deep]);
  deep.parentElement = p;
  p.children.push(deep);
  let checks = 0;
  for (const card of p.children.slice(1, -1)) {
    const contains = card.contains;
    card.contains = function (node) {
      checks++;
      return contains.call(this, node);
    };
  }
  assert.deepEqual(run("claude", [p]), [week]);
  assert.equal(checks, 1);
});

test("account matching stops after the second safe match", () => {
  let scans = 0;
  const buttons = Array.from({ length: 64 }, () => {
    const b = button();
    const query = b.querySelector;
    b.querySelector = function (selector) {
      scans++;
      return query.call(this, selector);
    };
    return b;
  });
  assert.equal(run("openai", [...buttons, table()]), null);
  assert.equal(scans, 2);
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
  assert.equal(run("claude", [host], { labels: [week[0], daily[0]] }), null);
  assert.deepEqual(run("claude", [host], { offers: true }),
    { rows: [week], offer: { rows: [week], weekly_reset: "", boost_until: "", claim_by: "" } });
  assert.deepEqual(run("claude", [element("div", { role: "dialog" }, [panel([week])])]), [week]);
});

test("offer capture checks reset buttons in one containment pass", () => {
  const p = panel([week]);
  const controls = [button("Reset for free"),
    ...Array.from({ length: 20 }, (_, i) => button("Details " + i))];
  const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
    controls, "Weekly reset\nExpires Dec 25, 2:59 AM EST\nReset for free");
  reset.parentElement = p;
  p.children.push(reset);
  let checks = 0;
  const contains = reset.contains;
  reset.contains = function (node) {
    checks++;
    return contains.call(this, node);
  };
  const result = run("claude", [p], { offers: true });
  assert.equal(result.offer.weekly_reset, "Dec 25, 2:59 AM EST");
  assert.equal(checks, controls.length);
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

test("an unrelated meter wrapper without innerText does not break Claude usage", () => {
  const p = panel();
  const wrapper = element("svg", {}, [element("div", { role: "meter", "aria-valuetext": "10% used" })]);
  delete wrapper.innerText;
  wrapper.parentElement = p;
  p.children.push(wrapper);
  assert.deepEqual(run("claude", [p]), [week]);
});

test("account matching rejects unsafe controls and buttons inside them", () => {
  const label = "Weekly included usage";
  const reset = "Resets Mar 4, 2031 (UTC)";
  const region = element("div", { role: "region", "aria-label": label }, [
    element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
      "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" }),
  ], "Weekly\n" + reset);
  for (const tag of ["input", "textarea", "select", "iframe"]) {
    const control = element(tag, { role: "button" }, [], org);
    const wrapped = element(tag, {}, [button()]);
    assert.equal(run("openai", [button("Other Org"), control, table()]), null);
    assert.equal(run("openai", [wrapped, table()]), null);
    assert.equal(run("grok", [control, region], { labels: ["weekly"] }), null);
    const busy = element("div", { "aria-busy": "true" }, [control]);
    assert.equal(run("openai", [button(), busy, table()]), null);
    assert.equal(run("grok", [button(), busy, region], { labels: ["weekly"] }), null);
  }
  assert.deepEqual(run("openai", [button(), element("textarea", { role: "button" }, [], org), table()]), [credit]);
});

test("dialogs cannot supply grant text, account labels, Grok usage, or nested Claude readings", () => {
  const wrap = (kind, children, value = "") => kind === "dialog" ?
    element("dialog", {}, children, value) : element("div", { role: kind }, children, value);
  const label = "Weekly included usage";
  const reset = "Resets Mar 4, 2031 (UTC)";
  const grok = (extra = []) => element("div", { role: "region", "aria-label": label }, [
    element("div", { role: "meter", "aria-label": label, "aria-valuemin": "0",
      "aria-valuemax": "100", "aria-valuenow": "24", "aria-valuetext": "24% used" }),
    ...extra,
  ], "Weekly\n" + reset);

  for (const kind of ["dialog", "alertdialog"]) {
    const p = panel();
    const card = p.children[1];
    const nested = wrap(kind, [], week[2]);
    nested.parentElement = card;
    card.children.push(nested);
    assert.equal(run("claude", [p]), null);

    const offerPanel = panel([week]);
    const offerGroup = element("div", { role: "group", "aria-label": "Weekly reset" },
      [wrap(kind, [button("Reset for free")])],
      "Weekly reset\nExpires Dec 25, 2:59 AM EST\nReset for free");
    offerGroup.parentElement = offerPanel;
    offerPanel.children.push(offerGroup);
    assert.equal(run("claude", [offerPanel], { offers: true }).offer.weekly_reset, "");
  }
  assert.equal(run("claude", [wrap("alertdialog", [panel([week])])]), null);
  assert.equal(run("claude", [wrap("dialog", [panel([week])])]), null);

  for (const kind of ["dialog", "alertdialog", "modal"]) {
    const popup = (children, value = "") => kind === "modal" ?
      element("div", { role: "dialog" }, children, value) : wrap(kind, children, value);
    const t = table([["private note", ...promo.slice(1)]], true);
    const name = t.tBodies[0].rows[0].cells[0];
    const note = popup([], name.innerText);
    note.parentElement = name;
    name.children.push(note);
    assert.equal(run("anthropic", [button(), t], { labels: [] }), null);
    assert.equal(run("openai", [button(), popup([table()])]), null);
    assert.equal(run("openai", [button("Other Org"), popup([button()]), table()]), null);
    assert.deepEqual(run("openai", [button(), popup([button()]), table()]), [credit]);
    assert.equal(run("grok", [button("Other Org"), popup([button()]), grok()], { labels: ["weekly"] }), null);
    assert.equal(run("grok", [button(), popup([grok()])], { labels: ["weekly"] }), null);
    assert.equal(run("grok", [button(), grok([popup([], reset)])], { labels: ["weekly"] }), null);
  }
  const fake = table();
  fake.attrs.role = "dialog";
  assert.equal(run("openai", [button(), fake]), null);
});

test("Claude usage measures only dialogs that contain a Usage heading", () => {
  let measures = 0;
  const count = dialog => {
    const measure = dialog.getBoundingClientRect;
    dialog.getBoundingClientRect = function () {
      measures++;
      return measure.call(this);
    };
    return dialog;
  };
  const unrelated = Array.from({ length: 20 }, () => count(panel([], "Billing")));
  assert.deepEqual(run("claude", [...unrelated, count(panel())]), [week]);
  assert.equal(measures, 1);
});

test("reject grant tables inside progress bars", () => {
  assert.equal(run("openai", [button(), element("div", { role: "progressbar" }, [table()])]), null);
  assert.equal(run("anthropic", [button(), element("div", { role: "progressbar" }, [table([promo], true)])],
    { labels: [] }), null);
});

test("reject grant tables inside ARIA buttons or links", () => {
  for (const role of ["button", "link"]) {
    const wrapped = element("div", { role }, [table([promo], true)]);
    assert.equal(run("anthropic", [button(), wrapped]), null);
  }
});

test("reject grant tables marked as controls or progress bars", () => {
  for (const role of ["textbox", "progressbar", "button", "link"]) {
    const fake = table();
    fake.attrs.role = role;
    assert.equal(run("openai", [button(), fake]), null);
    const anthropic = table([promo], true);
    anthropic.attrs.role = role;
    assert.equal(run("anthropic", [button(), anthropic], { labels: [] }), null);
  }
});

test("offer capture checks controls only inside each offer group subtree", () => {
  const before = Array.from({ length: 25 }, (_, i) => button("Before " + i));
  const after = Array.from({ length: 25 }, (_, i) => button("After " + i));
  const message = "As a holiday gift, you get up to 2x usage until Jan 3, 4 PM PT, plus a limit reset to use by Dec 25, 2:59 AM EST.";
  const reset = element("div", { role: "group", "aria-label": "Weekly reset" },
    [element("h3", {}, [], "Bonus"), button("Reset for free")],
    "Weekly reset\nExpires Dec 25, 2:59 AM EST\nReset for free");
  const gift = element("div", { role: "group", "aria-label": "2x usage and a free reset" },
    [element("h3", {}, [], "Holiday")], message);
  const p = panel([week]);
  for (const node of [...before, reset, gift, ...after]) {
    node.parentElement = p;
    p.children.push(node);
  }
  let resetChecks = 0, giftChecks = 0;
  const resetContains = reset.contains;
  reset.contains = function (node) {
    resetChecks++;
    return resetContains.call(this, node);
  };
  const giftContains = gift.contains;
  gift.contains = function (node) {
    giftChecks++;
    return giftContains.call(this, node);
  };
  const result = run("claude", [p], { offers: true });
  assert.deepEqual(result, {
    rows: [week],
    offer: {
      rows: [week],
      weekly_reset: "Dec 25, 2:59 AM EST",
      boost_until: "Jan 3, 4 PM PT",
      claim_by: "Dec 25, 2:59 AM EST",
    },
  });
  assert.equal(resetChecks, 3);
  assert.equal(giftChecks, 2);

  const link = element("a", { href: "#details" }, [], "Details");
  link.parentElement = gift;
  gift.children.push(link);
  const blocked = run("claude", [p], { offers: true }).offer;
  assert.equal(blocked.boost_until, "");
  assert.equal(blocked.claim_by, "");
});
