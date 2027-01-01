"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const code = file => fs.readFileSync(path.join(__dirname, file), "utf8");

const start = "https://claude.ai/settings/usage";
const redirect = "https://claude.ai/new";
const profile = { source: "claude", account: null, labels: ["This week"] };
const rows = [["This week", "12% used", "Resets Monday 3:30 PM"]];

function event() {
  return { addListener(fn) { this.fire = fn; } };
}

function area(data) {
  return {
    get: async key => ({ [key]: data[key] }),
    set: async values => Object.assign(data, structuredClone(values)),
    remove: async keys => { for (const key of [keys].flat()) delete data[key]; },
  };
}

// Execute an isolated service worker with simulated Chrome events and a virtual
// clock. No wall-clock sleeps, browser, native messaging or real account data.
function worker(opts = {}) {
  const { local = {}, session = {} } = opts;
  const tabs = new Map();
  const log = { opened: [], closed: [], reads: [], sent: [], badges: [], titles: [], loading: 0, local, session };
  let alarm;
  let now = 2_000_000_000_000;
  const timers = new Map();
  const later = (cb, delay) => {
    const id = Symbol();
    timers.set(id, { cb, at: now + delay });
    setImmediate(() => {
      const [next] = [...timers].sort(([, a], [, b]) => a.at - b.at);
      if (!next) return;
      timers.delete(next[0]);
      now = Math.max(now, next[1].at);
      next[1].cb();
    });
    return id;
  };
  const wait = ms => new Promise(done => later(done, ms));
  const chrome = {
    permissions: { contains: async ({ origins }) => !opts.denied?.includes(origins[0]) },
    storage: { local: area(local), session: area(session) },
    action: {
      onClicked: event(),
      setTitle: async ({ title }) => log.titles.push(title),
      setBadgeText: async ({ text }) => log.badges.push(text),
    },
    alarms: {
      onAlarm: event(),
      create: async (name, info) => { alarm = { name, ...info }; },
      clear: async name => { if (name === alarm?.name) alarm = undefined; },
    },
    runtime: {
      onInstalled: event(), onStartup: event(),
      sendNativeMessage: async (name, payload) => {
        log.sent.push({ name, payload: structuredClone(payload) });
        return opts.send ? opts.send(payload) : { ok: payload.rows !== null };
      },
    },
    tabs: {
      onUpdated: event(), onActivated: event(), onRemoved: event(),
      onMoved: event(), onDetached: event(), onReplaced: event(),
      create: async options => {
        log.opened.push(structuredClone(options));
        const id = log.opened.length;
        const tab = { ...options, id, windowId: 17, status: "complete" };
        opts.open?.(tab, { chrome, wait });
        tabs.set(id, tab);
        return { ...tab };
      },
      get: async id => {
        if (!log.reads.length) log.loading++;
        const tab = tabs.get(id);
        if (!tab) throw Error("closed");
        opts.get?.(tab);
        return { ...tab };
      },
      remove: async id => {
        log.closed.push(id);
        tabs.delete(id);
        chrome.tabs.onRemoved.fire(id);
      },
    },
    scripting: {
      executeScript: async ({ target, func, args }) => {
        log.reads.push(structuredClone({ target, args, fn: func.name }));
        const tab = tabs.get(target.tabId);
        const result = { frameId: 0, documentId: "doc-" + tab.id, result: rows };
        if (opts.read) await opts.read({ tab, result, chrome, args, wait, n: log.reads.length });
        return [result];
      },
    },
  };
  const context = vm.createContext({
    chrome, URL, TextEncoder,
    Date: { now: () => now },
    setTimeout: later,
    clearTimeout: id => timers.delete(id),
    importScripts(...files) {
      for (const file of files) {
        const config = { interval: 2, profiles: opts.profiles || [profile] };
        vm.runInContext(file === "config.js" ? "const SPOOL = " + JSON.stringify(config) : code(file), context);
      }
    },
  });
  vm.runInContext(code("worker.js"), context);
  return Object.assign(log, {
    chrome,
    click: () => chrome.action.onClicked.fire(),
    timer: () => alarm,
    tick: () => chrome.alarms.onAlarm.fire(alarm),
    restart: () => chrome.runtime.onStartup.fire(),
  });
}

test("default off, action starts polling, startup restores the alarm, off clears it", async () => {
  const w = worker();
  await w.chrome.runtime.onInstalled.fire();
  await w.restart();
  assert.equal(w.timer(), undefined);
  assert.deepEqual(w.opened, []);
  await w.click();
  const old = w.timer();
  assert.equal(old.periodInMinutes, 2);
  assert.equal(w.badges.at(-1), "ON");
  assert.match(w.titles.at(-1), /claude: accepted/);
  assert.deepEqual(w.local, { enabled: true });
  assert.deepEqual(w.opened, [{ url: start, active: false }]);
  assert.deepEqual(w.closed, [1]);
  assert.deepEqual(w.reads, [
    { target: { tabId: 1, frameIds: [0] }, fn: "readDashboard", args: ["claude", null, ["This week"]] },
    { target: { tabId: 1, documentIds: ["doc-1"] }, fn: "readDashboard", args: ["claude", null, ["This week"]] },
  ]);
  assert.deepEqual(w.sent, [{ name: "ai.ashlr.spool",
    payload: { version: 1, source: "claude", observed_at: 2_000_000_000, rows } }]);
  await w.chrome.alarms.clear(old.name);
  await w.restart();
  assert.deepEqual(w.timer(), old);
  await w.tick();
  await w.click();
  assert.equal(w.timer(), undefined);
  assert.equal(w.badges.at(-1), "OFF");
  await w.chrome.alarms.onAlarm.fire(old);
  assert.equal(w.sent.length, 3);
  assert.deepEqual(w.local, { enabled: false });
});

test("fresh tabs per approved source, no account information in native messages", async () => {
  const profiles = ["openai", "anthropic", "grok"].map(source => ({
    source, account: "Example Org", labels: [source === "grok" ? "weekly" : "credit"],
  }));
  const w = worker({ profiles, denied: ["https://platform.claude.com/*"],
    read: ({ result, args }) => {
      result.result = args[0] === "grok" ? [["weekly", "12% used", "Resets Mar 4, 2031 (UTC)"]] :
        [["Jan 1, 2031", "Active", "$1 / $4", "Feb 1, 2031"]];
    },
  });
  await w.click();
  assert.deepEqual(w.opened, [
    { url: "https://platform.openai.com/settings/organization/billing/credit-grants", active: false },
    { url: "https://grok.com/dashboard/usage", active: false },
  ]);
  assert.equal(w.sent.length, 3);
  assert.equal(w.sent.find(x => x.payload.source === "anthropic").payload.rows, null);
  assert.doesNotMatch(JSON.stringify([w.sent, w.local, w.titles]), /Example Org/);
  assert.match(w.titles.at(-1), /anthropic: dashboard unavailable/);
  assert.match(w.titles.at(-1), /grok: accepted/);
  assert.equal(w.badges.at(-1), "!");
});

test("waits for complete and requires consecutive matching readings across dynamic loading", async () => {
  let complete = false;
  const w = worker({
    open: (tab, { chrome, wait }) => {
      tab.status = "loading";
      wait(1000).then(() => {
        complete = true;
        Object.assign(tab, { status: "complete", url: redirect });
        chrome.tabs.onUpdated.fire(tab.id, { status: "complete" }, { ...tab });
      });
    },
    read: ({ result, n }) => {
      if (!complete) throw Error("premature");
      if (n === 2) result.result = null;
      if (n === 3) result.result = [[rows[0][0], "13% used", rows[0][2]]];
    },
  });
  await w.click();
  assert.equal(w.reads.length, 5);
  assert.deepEqual(w.sent[0].payload.rows, rows);
  assert.equal(w.sent[0].payload.observed_at, 2_000_000_003);
  assert.deepEqual(w.closed, [1]);
});

test("a loading tab waits for Chrome events instead of ownership polling", async () => {
  const w = worker({
    open: (tab, { chrome, wait }) => {
      tab.status = "loading";
      wait(4900).then(() => {
        tab.status = "complete";
        chrome.tabs.onUpdated.fire(tab.id, { status: "complete" }, { ...tab });
      });
    },
  });
  await w.click();
  assert.deepEqual(w.sent[0].payload.rows, rows);
  assert.equal(w.loading, 1);
});

test("a failed page look breaks the run of consecutive matching readings", async () => {
  const w = worker({
    read: ({ n }) => {
      if (n === 2) throw Error("frame navigated");
    },
  });
  await w.click();
  assert.equal(w.reads.length, 4);
  assert.deepEqual(w.sent[0].payload.rows, rows);
  assert.deepEqual(w.closed, [1]);
});

test("a failed read during a canceled Claude redirect breaks the run of matching readings", async () => {
  const updated = [[rows[0][0], "13% used", rows[0][2]]];
  const w = worker({
    read: ({ tab, result, chrome, wait, n }) => {
      if (n > 3) result.result = updated;
      if (n !== 2) return;
      tab.status = "loading";
      tab.pendingUrl = redirect;
      chrome.tabs.onUpdated.fire(tab.id, { status: "loading" }, { ...tab });
      wait(100).then(() => {
        tab.status = "complete";
        delete tab.pendingUrl;
        chrome.tabs.onUpdated.fire(tab.id, { status: "complete" }, { ...tab });
      });
      throw Error("frame navigated");
    },
  });
  await w.click();
  assert.deepEqual(w.sent[0].payload.rows, updated);
  assert.equal(w.reads.length, 5);
  assert.deepEqual(w.closed, [1]);
});

test("a busy computer may take seconds to look at the page", async () => {
  const w = worker({ read: ({ wait }) => wait(4000) });
  await w.click();
  assert.deepEqual(w.sent[0].payload.rows, rows);
  // From before the last look, so that usage never moves past a reset.
  assert.equal(w.sent[0].payload.observed_at, 2_000_000_004);
  const late = worker({ read: ({ wait }) => wait(16_000) });
  await late.click();
  assert.equal(late.sent[0].payload.rows, null);
  assert.deepEqual(late.closed, [1]);
});

test("a rejected page look is retried while the owned tab stays put", async () => {
  const w = worker({
    read: ({ n }) => {
      if (n === 1) throw Error("frame navigated");
    },
  });
  await w.click();
  assert.equal(w.reads.length, 3);
  assert.deepEqual(w.sent[0].payload.rows, rows);
  assert.deepEqual(w.closed, [1]);
});

test("accepts Claude's usage settings fragment and refuses unrelated redirects", async () => {
  for (const path of ["#settings/usage", "#settings/profile", "#settings/usage?other", "#settings/usage/"]) {
    const w = worker({open: tab => { tab.url = redirect + path; }});
    await w.click();
    assert.deepEqual(w.sent[0]?.payload.rows, path === "#settings/usage" ? rows : null);
  }
});

test("initial about:blank is only provisional with an exact pending URL", async () => {
  const w = worker({
    open: tab => Object.assign(tab, { pendingUrl: start, url: "about:blank", status: "loading" }),
    get: tab => { tab.url = start; tab.status = "complete"; delete tab.pendingUrl; },
  });
  await w.click();
  assert.deepEqual(w.sent[0].payload.rows, rows);
  assert.deepEqual(w.closed, [1]);
  for (const pendingUrl of [undefined, "https://example.invalid/"]) {
    const unknown = worker({ open: tab => Object.assign(tab, { pendingUrl, url: "about:blank" }) });
    await unknown.click();
    assert.deepEqual(unknown.closed, []);
    assert.deepEqual(unknown.reads, []);
    assert.equal(unknown.sent[0].payload.rows, null);
    assert.match(unknown.titles.at(-1), /paused/);
  }
});

test("accepts an allowed Claude redirect while the initial blank tab is pending", async () => {
  for (const [blank, next] of [["", redirect], ["about:blank", redirect + "#settings/usage"]]) {
    let gets = 0;
    const w = worker({
      open: tab => Object.assign(tab, { pendingUrl: start, url: blank, status: "loading" }),
      get: tab => {
        if (++gets === 1) tab.pendingUrl = next;
        else { tab.url = next; tab.status = "complete"; delete tab.pendingUrl; }
      },
    });
    await w.click();
    assert.deepEqual(w.sent[0].payload.rows, rows);
    assert.deepEqual(w.closed, [1]);
    assert.deepEqual(w.session, {});
  }
  const other = worker({
    profiles: [{ source: "grok", account: "Example Org", labels: ["weekly"] }],
    open: tab => Object.assign(tab, { pendingUrl: redirect, url: "about:blank", status: "loading" }),
  });
  await other.click();
  assert.deepEqual(other.closed, []);
  assert.deepEqual(other.reads, []);
  assert.equal(other.sent[0].payload.rows, null);
  assert.equal(other.session["paused.grok"], true);
});

test("alarm wakes a fresh worker, respects persistent pauses and continues other sources", async () => {
  const profiles = [profile, { source: "grok", account: "Example Org", labels: ["weekly"] }];
  const first = worker({ profiles, open: tab => {
    if (tab.url === start) tab.url = "https://claude.ai/login";
  } });
  await first.click();
  assert.equal(first.sent.find(msg => msg.payload.source === "claude").payload.rows, null);
  assert.deepEqual(first.closed, [2]);
  assert.deepEqual(first.local, { enabled: true });
  assert.deepEqual(first.session, { "paused.claude": true });
  const alarm = first.timer();
  const wake = worker({ profiles, local: first.local, session: first.session });
  await wake.chrome.alarms.onAlarm.fire(alarm);
  assert.deepEqual(wake.opened, [{ url: "https://grok.com/dashboard/usage", active: false }]);
  assert.equal(wake.sent.length, 1);
  assert.equal(wake.sent[0].payload.source, "grok");
  assert.match(wake.titles.at(-1), /claude: paused/);
  assert.equal(wake.badges.at(-1), "!");
  await wake.click();
  const disabled = worker({ profiles, local: wake.local, session: wake.session });
  await disabled.chrome.alarms.onAlarm.fire(alarm);
  assert.deepEqual(disabled.opened, []);
  await disabled.click();
  assert.equal(disabled.opened.length, 2);
  assert.deepEqual(disabled.local, { enabled: true });
  assert.deepEqual(disabled.session, {});
});

test("a start or update of Chrome during a read neither stops nor pauses it", async () => {
  for (const event of ["onStartup", "onInstalled"]) {
    let started, finish;
    const busy = new Promise(resolve => { started = resolve; });
    const w = worker({ local: { enabled: true }, read: ({ n }) => n > 1 ? null :
      new Promise(resolve => { finish = resolve; started(); }) });
    const work = w.chrome.alarms.onAlarm.fire({ name: "spool-usage" });
    await busy;
    const start = w.chrome.runtime[event].fire();
    finish();
    await Promise.all([work, start]);
    assert.deepEqual(w.sent.map(s => s.payload.rows), [rows]);
    assert.match(w.titles.at(-1), /claude: accepted/);
    await w.tick();
    assert.deepEqual(w.closed, [1, 2]);
    assert.deepEqual(w.session, {});
  }
});

test("quitting Chrome or closing the window during a read does not pause the source", async () => {
  let started;
  const busy = new Promise(resolve => { started = resolve; });
  const quit = worker({ local: { enabled: true }, read: () => new Promise(() => started()) });
  quit.chrome.alarms.onAlarm.fire({ name: "spool-usage" });
  await busy;
  const next = worker({ local: quit.local });
  await next.restart();
  assert.match(next.titles.at(-1), /claude: accepted/);

  const w = worker({ local: { enabled: true }, read: async ({ chrome, tab, n }) => {
    if (n === 1) await chrome.tabs.remove(tab.id);
  } });
  await w.restart();
  assert.equal(w.sent[0].payload.rows, null);
  assert.match(w.titles.at(-1), /claude: dashboard unavailable/);
  await w.tick();
  assert.deepEqual(w.sent[1].payload.rows, rows);
});

test("user intervention, unrelated navigation or mismatched documents relinquish the tab", async () => {
  for (const read of [
    ({ chrome }) => chrome.tabs.onActivated.fire({ tabId: 1 }),
    ({ chrome }) => chrome.tabs.onMoved.fire(1),
    ({ tab }) => { tab.active = true; },
    ({ tab }) => { tab.url = redirect + "?changed"; },
    ({ tab }) => { delete tab.url; },
    ({ tab }) => { tab.pendingUrl = "https://example.invalid/"; },
    ({ result }) => { result.frameId = 4; },
    ({ result, n }) => { if (n === 2) result.documentId = "replaced"; },
    ({ chrome, tab }) => {
      chrome.tabs.onUpdated.fire(tab.id, {}, { ...tab, url: "https://example.invalid/" });
    },
  ]) {
    const w = worker({ read });
    await w.click();
    assert.equal(w.sent[0].payload.rows, null);
    assert.deepEqual(w.closed, []);
    assert.ok(w.reads.length <= 2);
    await w.tick();
    assert.equal(w.opened.length, 1);
    assert.match(w.titles.at(-1), /paused/);
  }
});

test("timeout, malformed result and injection errors withdraw readings and clean up owned tabs", async () => {
  for (const read of [
    () => new Promise(() => {}),
    () => { throw Error("sensitive detail"); },
    ({ result }) => { result.result = null; },
    ({ result }) => { result.result = [["unsafe"]]; },
    ({ result }) => { result.result = [["This week", "12\u0007% used", rows[0][2]]]; },
    ({ result }) => { result.result = [["This week", " 12% used", rows[0][2]]]; },
    ({ result }) => { result.result = [["This week", "12% used", rows[0][2] + " "]]; },
    ({ result }) => { result.result = [["This week", "", rows[0][2]]]; },
    ({ result, n }) => { result.result = [["This week", n + "% used", rows[0][2]]]; },
  ]) {
    const w = worker({ read });
    await w.click();
    assert.deepEqual(w.closed, [1]);
    assert.equal(w.sent[0].payload.rows, null);
    assert.ok(w.reads.length <= 24);
    assert.doesNotMatch(w.titles.at(-1), /sensitive|unsafe/);
  }
});

test("a card that comes later than the others is waited for, and one that is gone is not", async () => {
  const day = ["24-hour limit", "$3 / $12 USD used", "Resets at 3:20 PM"];
  const both = { ...profile, labels: ["This week", "24-hour limit"] };
  const late = worker({ profiles: [both], read: ({ result, n }) => {
    result.result = n < 5 ? rows : [...rows, day];
  } });
  await late.click();
  assert.deepEqual(late.sent[0].payload.rows, [...rows, day]);
  assert.equal(late.reads.length, 6);
  const gone = worker({ profiles: [both] });
  await gone.click();
  assert.deepEqual(gone.sent[0].payload.rows, rows);
  assert.equal(gone.reads.length, 7);
});

test("a limit that nobody has used yet reaches the host without an end", async () => {
  const unused = [...rows, ["24-hour limit", "$0 / $12 USD used", ""]];
  const w = worker({ read: ({ result }) => { result.result = unused; } });
  await w.click();
  assert.deepEqual(w.sent[0].payload.rows, unused);
  // Every other page always names one.
  const grok = { source: "grok", account: "Example", labels: ["weekly"] };
  const other = worker({ profiles: [grok], read: ({ result }) => { result.result = [["weekly", "0% used", ""]]; } });
  await other.click();
  assert.equal(other.sent[0].payload.rows, null);
});

test("an offer reaches the host only with its known fields", async () => {
  const profiles = [{ ...profile, offers: true }];
  const good = { rows, weekly_reset: "Dec 25, 2:59 AM EST", boost_until: "", claim_by: "" };
  const w = worker({ profiles, read: ({ result }) => { result.result = { rows, offer: good }; } });
  await w.click();
  assert.deepEqual(w.sent[0].payload.rows, rows);
  assert.deepEqual(w.sent[0].payload.offer, good);
  for (const offer of [
    { ...good, note: "private" },
    { ...good, rows: [["private"]] },
    { ...good, weekly_reset: { note: "private" } },
    { ...good, weekly_reset: " " },
    { ...good, claim_by: "Dec 25\n2:59 AM EST" },
    "private",
  ]) {
    const bad = worker({ profiles, read: ({ result }) => { result.result = { rows, offer }; } });
    await bad.click();
    assert.equal(bad.sent[0].payload.rows, null);
    assert.doesNotMatch(JSON.stringify([bad.sent, bad.titles]), /private/);
    assert.deepEqual(bad.closed, [1]);
  }
});

test("offers belong to Claude alone, as in the host", async () => {
  const usage = [["weekly", "12% used", "Resets Mar 4, 2031 (UTC)"]];
  const w = worker({
    profiles: [{ source: "grok", account: "Example Org", labels: ["weekly"], offers: true }],
    read: ({ result }) => { result.result = usage; },
  });
  await w.click();
  assert.deepEqual(w.reads[0].args, ["grok", "Example Org", ["weekly"]]);
  assert.deepEqual(w.sent[0].payload, { version: 1, source: "grok", observed_at: 2_000_000_000, rows: usage });
  assert.match(w.titles.at(-1), /grok: accepted/);

  const truthy = worker({ profiles: [{ ...profile, offers: "yes" }] });
  await truthy.click();
  assert.deepEqual(truthy.reads[0].args, ["claude", null, ["This week"]]);
  assert.deepEqual(truthy.sent[0].payload.rows, rows);
  assert.equal("offer" in truthy.sent[0].payload, false);
});

test("activation during the last ownership check invalidates even two matching reads", async () => {
  const w = worker({ get(tab) {
    if (w.reads.length === 2 && w.finalCheck) w.chrome.tabs.onActivated.fire({ tabId: tab.id });
    if (w.reads.length === 2) w.finalCheck = true;
  } });
  await w.click();
  assert.equal(w.reads.length, 2);
  assert.deepEqual(w.closed, []);
  assert.equal(w.sent[0].payload.rows, null);
  assert.equal(w.session["paused.claude"], true);
});

test("a poll checks a closed tab only when Chrome has not confirmed removal", async () => {
  const w = worker();
  let checks = 0;
  const get = w.chrome.tabs.get;
  w.chrome.tabs.get = id => {
    if (w.closed.includes(id)) checks++;
    return get(id);
  };
  await w.click();
  assert.equal(checks, 0);
  w.chrome.tabs.onRemoved.fire = () => {};
  await w.tick();
  assert.equal(checks, 1);
  assert.deepEqual(w.closed, [1, 2]);
  assert.deepEqual(w.sent.map(s => s.payload.rows), [rows, rows]);
  assert.deepEqual(w.session, {});
});

test("activation while the owned tab closes invalidates matching readings", async () => {
  const w = worker();
  const close = w.chrome.tabs.remove;
  w.chrome.tabs.remove = async id => {
    w.chrome.tabs.onActivated.fire({ tabId: id });
    await close(id);
  };
  await w.click();
  assert.equal(w.reads.length, 2);
  assert.deepEqual(w.closed, [1]);
  assert.equal(w.sent[0].payload.rows, null);
});

test("no tab opens if storage cannot record a poll in progress", async () => {
  const w = worker();
  w.chrome.storage.session.set = async () => { throw Error("private"); };
  await w.click();
  assert.deepEqual(w.opened, []);
  assert.deepEqual(w.sent, []);
  assert.equal(w.badges.at(-1), "!");
  assert.match(w.titles.at(-1),
    /claude: browser storage unavailable\. It retries automatically\. If it continues, restart Chrome\./);
});

test("a click that storage cannot save is shown and the next click works", async () => {
  const w = worker();
  await w.click();
  assert.equal(w.badges.at(-1), "ON");
  const { set } = w.chrome.storage.local;
  w.chrome.storage.local.set = async () => { throw Error("private"); };
  await w.click();
  assert.equal(w.badges.at(-1), "!");
  assert.match(w.titles.at(-1), /could not be read or saved/);
  assert.doesNotMatch(w.titles.at(-1), /private/);
  w.chrome.storage.local.set = set;
  await w.click();
  assert.equal(w.badges.at(-1), "OFF");
  assert.equal(w.timer(), undefined);
  assert.deepEqual(w.local, { enabled: false });
  assert.equal(w.sent.length, 1);
});

test("overlapping alarms coalesce, disabling during a read suppresses delivery", async () => {
  let started, finish;
  const busy = new Promise(resolve => { started = resolve; });
  const w = worker({ read: () => new Promise(resolve => { finish = resolve; started(); }) });
  const work = w.click();
  await busy;
  const old = w.timer();
  await w.tick();
  assert.equal(w.opened.length, 1);
  const stop = w.click();
  const alarm = w.chrome.alarms.onAlarm.fire(old);
  finish();
  await Promise.all([work, stop, alarm]);
  assert.deepEqual(w.sent, []);
  assert.deepEqual(w.closed, [1]);
  assert.equal(w.timer(), undefined);
});

test("host rejection and native messaging failure are distinct and private", async () => {
  const w = worker({ send: () => ({ ok: false }) });
  await w.click();
  assert.match(w.titles.at(-1), /reading rejected/);
  const broken = worker({ send: () => { throw Error("sensitive detail"); } });
  await broken.click();
  assert.match(broken.titles.at(-1), /native host unavailable/);
  assert.doesNotMatch(broken.titles.at(-1), /sensitive/);
});

test("missing site access explains how to re-enable it and recovers on the next poll", async () => {
  const denied = ["https://claude.ai/*"];
  const w = worker({ denied });
  await w.click();
  assert.deepEqual(w.opened, []);
  assert.equal(w.sent[0].payload.rows, null);
  assert.deepEqual(w.session, {});
  assert.equal(w.badges.at(-1), "!");
  assert.match(w.titles.at(-1), /claude: dashboard unavailable\. Site access is off\. Allow it in chrome:\/\/extensions\./);
  denied.length = 0;
  await w.tick();
  assert.deepEqual(w.sent[1].payload.rows, rows);
  assert.equal(w.badges.at(-1), "ON");
  assert.match(w.titles.at(-1), /claude: accepted/);

  const unreadable = worker({ read: ({ result }) => { result.result = null; } });
  await unreadable.click();
  assert.match(unreadable.titles.at(-1), /claude: dashboard unavailable\. It retries automatically\./);
  assert.match(unreadable.titles.at(-1), /check the time zone in browser\.json/);
  assert.match(unreadable.titles.at(-1), /page is in English with US dollars\./);
});

test("loading tab updates that keep ownership do not burn read attempts", async () => {
  const w = worker({
    open: (tab, { chrome, wait }) => {
      tab.status = "loading";
      for (let i = 1; i <= 25; i++) {
        wait(i * 100).then(() => {
          chrome.tabs.onUpdated.fire(tab.id, { title: "Loading " + i }, { ...tab });
        });
      }
      wait(3000).then(() => {
        tab.status = "complete";
        chrome.tabs.onUpdated.fire(tab.id, { status: "complete" }, { ...tab });
      });
    },
  });
  await w.click();
  assert.deepEqual(w.sent[0].payload.rows, rows);
  assert.deepEqual(w.closed, [1]);
  assert.equal(w.loading, 1);

  for (const breakTab of [
    (tab, chrome) => {
      tab.url = "https://claude.ai/login";
      chrome.tabs.onUpdated.fire(tab.id, { url: tab.url }, { ...tab });
    },
    (tab, chrome) => {
      chrome.tabs.onUpdated.fire(tab.id, { pinned: true }, { ...tab, pinned: true });
    },
  ]) {
    const lost = worker({
      open: (tab, { chrome, wait }) => {
        tab.status = "loading";
        wait(200).then(() => breakTab(tab, chrome));
      },
    });
    await lost.click();
    assert.equal(lost.sent[0].payload.rows, null);
    assert.deepEqual(lost.closed, []);
    assert.equal(lost.session["paused.claude"], true);
    assert.equal(lost.sent[0].payload.observed_at, 2_000_000_000);
  }
});

test("allowed Claude redirects during executeScript wait for the new page instead of aborting", async () => {
  const slow = worker({
    read: ({ tab, result, chrome, wait, n }) => {
      if (n !== 1) return;
      result.result = [["This week", "99% used", rows[0][2]]];
      tab.status = "loading";
      tab.pendingUrl = redirect;
      chrome.tabs.onUpdated.fire(tab.id, { status: "loading" }, { ...tab });
      wait(200).then(() => {
        tab.url = redirect;
        tab.status = "complete";
        delete tab.pendingUrl;
        chrome.tabs.onUpdated.fire(tab.id, { status: "complete", url: redirect }, { ...tab });
      });
    },
  });
  await slow.click();
  assert.deepEqual(slow.sent[0].payload.rows, rows);
  assert.deepEqual(slow.closed, [1]);
  assert.equal(slow.reads.length, 3);

  for (const settled of [false, true]) {
    const interrupted = worker({
      read: ({ tab, chrome, wait, n }) => {
        if (n !== 1) return;
        if (settled) {
          tab.url = redirect;
        } else {
          tab.status = "loading";
          tab.pendingUrl = redirect;
          wait(200).then(() => {
            tab.url = redirect;
            tab.status = "complete";
            delete tab.pendingUrl;
            chrome.tabs.onUpdated.fire(tab.id, { status: "complete", url: redirect }, { ...tab });
          });
        }
        throw Error("frame navigated");
      },
    });
    await interrupted.click();
    assert.deepEqual(interrupted.sent[0].payload.rows, rows);
    assert.deepEqual(interrupted.closed, [1]);
    assert.equal(interrupted.reads.length, 3);
  }

  const afterSample = worker({
    read: ({ tab, n }) => {
      if (n !== 2) return;
      tab.url = redirect;
      throw Error("frame navigated");
    },
  });
  await afterSample.click();
  assert.deepEqual(afterSample.sent[0].payload.rows, rows);
  assert.deepEqual(afterSample.closed, [1]);
  assert.equal(afterSample.reads.length, 4);
});

test("loaded tab waits wake on stop or tab loss and stay within the capture deadline", async () => {
  const taken = worker({
    read: ({ tab, chrome, wait, n }) => {
      if (n !== 1) return;
      return wait(900).then(() => {
        wait(50).then(() => chrome.tabs.onActivated.fire({ tabId: tab.id }));
      });
    },
  });
  await taken.click();
  assert.equal(taken.reads.length, 1);
  assert.deepEqual(taken.closed, []);
  assert.equal(taken.sent[0].payload.rows, null);
  assert.equal(taken.sent[0].payload.observed_at, 2_000_000_000);

  const steady = worker({
    read: ({ tab, chrome, wait, n }) => {
      if (n !== 1) return;
      return wait(900).then(() => {
        wait(50).then(() => chrome.tabs.onUpdated.fire(tab.id, { title: "Usage" }, { ...tab }));
      });
    },
  });
  await steady.click();
  assert.deepEqual(steady.sent[0].payload.rows, rows);
  assert.equal(steady.sent[0].payload.observed_at, 2_000_000_001);

  let stopped, closedEarly;
  const off = worker({
    read: ({ wait, n }) => {
      if (n !== 1) return;
      return wait(100).then(() => {
        wait(50).then(() => { stopped = off.click(); });
        closedEarly = wait(200).then(() => [...off.closed]);
      });
    },
  });
  await off.click();
  await stopped;
  assert.deepEqual(await closedEarly, [1]);
  assert.deepEqual(off.sent, []);

  const capped = worker({
    read: ({ tab, wait, n }) => {
      if (n !== 1) return;
      return wait(13_000).then(() => {
        tab.status = "loading";
        tab.pendingUrl = redirect;
      });
    },
  });
  await capped.click();
  assert.equal(capped.sent[0].payload.rows, null);
  assert.deepEqual(capped.closed, [1]);
  assert.equal(capped.sent[0].payload.observed_at, 2_000_000_015);
});

test("a Claude fragment change wakes a stalled read without a loading event", async () => {
  const w = worker({
    open: tab => { tab.url = redirect; },
    read: ({ tab, chrome, wait, n }) => {
      if (n !== 2) return;
      wait(100).then(() => {
        tab.url = redirect + "#settings/usage";
        chrome.tabs.onUpdated.fire(tab.id, { url: tab.url }, { ...tab });
      });
      return new Promise(() => {});
    },
  });
  await w.click();
  assert.deepEqual(w.sent[0].payload.rows, rows);
  assert.deepEqual(w.reads.map(({ target }) => target.frameIds ? "frame" : "document"),
    ["frame", "document", "frame", "document"]);
  assert.deepEqual(w.closed, [1]);
});

test("in-flight page reads wake on stop, tab loss, or allowed redirect", async () => {
  const taken = worker({
    read: ({ tab, chrome, wait, n }) => {
      if (n !== 1) return;
      wait(100).then(() => chrome.tabs.onActivated.fire({ tabId: tab.id }));
      return new Promise(() => {});
    },
  });
  await taken.click();
  assert.equal(taken.reads.length, 1);
  assert.deepEqual(taken.closed, []);
  assert.equal(taken.sent[0].payload.rows, null);
  assert.equal(taken.session["paused.claude"], true);
  assert.equal(taken.sent[0].payload.observed_at, 2_000_000_000);

  let stopped, closedEarly;
  const off = worker({
    read: ({ wait, n }) => {
      if (n !== 1) return;
      wait(100).then(() => { stopped = off.click(); });
      closedEarly = wait(200).then(() => [...off.closed]);
      return new Promise(() => {});
    },
  });
  await off.click();
  await stopped;
  assert.deepEqual(await closedEarly, [1]);
  assert.deepEqual(off.sent, []);

  const redirected = worker({
    read: ({ tab, chrome, wait, n }) => {
      if (n !== 1) return;
      wait(100).then(() => {
        tab.status = "loading";
        tab.pendingUrl = redirect;
        chrome.tabs.onUpdated.fire(tab.id, { status: "loading" }, { ...tab });
      });
      wait(200).then(() => {
        tab.url = redirect;
        tab.status = "complete";
        delete tab.pendingUrl;
        chrome.tabs.onUpdated.fire(tab.id, { status: "complete", url: redirect }, { ...tab });
      });
      return new Promise(() => {});
    },
  });
  await redirected.click();
  assert.deepEqual(redirected.sent[0].payload.rows, rows);
  assert.deepEqual(redirected.closed, [1]);
  assert.equal(redirected.reads.length, 3);

  const sampled = worker({
    read: ({ tab, chrome, wait, n }) => {
      if (n !== 2) return;
      wait(100).then(() => {
        tab.status = "loading";
        tab.pendingUrl = redirect;
        chrome.tabs.onUpdated.fire(tab.id, { status: "loading" }, { ...tab });
      });
      wait(200).then(() => {
        tab.url = redirect;
        tab.status = "complete";
        delete tab.pendingUrl;
        chrome.tabs.onUpdated.fire(tab.id, { status: "complete", url: redirect }, { ...tab });
      });
      return new Promise(() => {});
    },
  });
  await sampled.click();
  assert.deepEqual(sampled.sent[0].payload.rows, rows);
  assert.deepEqual(sampled.closed, [1]);
  assert.deepEqual(sampled.reads.map(({ target }) => target.frameIds ? "frame" : "document"),
    ["frame", "document", "frame", "document"]);

  const steady = worker({
    read: ({ tab, chrome, wait, n }) => {
      if (n !== 1) return;
      wait(100).then(() => chrome.tabs.onUpdated.fire(tab.id, { title: "Usage" }, { ...tab }));
      return wait(400);
    },
  });
  await steady.click();
  assert.deepEqual(steady.sent[0].payload.rows, rows);
  assert.deepEqual(steady.closed, [1]);
  assert.equal(steady.reads.length, 2);
});

test("host rejection and native host failure tooltips tell the user what to run", async () => {
  const rejected = worker({ send: () => ({ ok: false }) });
  await rejected.click();
  assert.equal(rejected.badges.at(-1), "!");
  assert.match(rejected.titles.at(-1), /claude: reading rejected\. Run spool browser status and check browser\.json\./);

  const missing = worker({ send: () => { throw Error("sensitive detail"); } });
  await missing.click();
  assert.equal(missing.badges.at(-1), "!");
  assert.match(missing.titles.at(-1), /claude: native host unavailable\. Run spool browser status or spool browser register\./);
  assert.doesNotMatch(missing.titles.at(-1), /sensitive/);

  const pausedAndMissing = worker({
    open: tab => { tab.url = "https://claude.ai/login"; },
    send: () => { throw Error("sensitive detail"); },
  });
  await pausedAndMissing.click();
  assert.equal(pausedAndMissing.badges.at(-1), "!");
  assert.match(
    pausedAndMissing.titles.at(-1),
    /claude: paused\. Check sign-in, then toggle off and on\. Native host unavailable\. Run spool browser status or spool browser register\./,
  );
  assert.doesNotMatch(pausedAndMissing.titles.at(-1), /sensitive/);
});

test("incognito tabs are rejected without reading, closing, or reopening on alarms", async () => {
  const incognito = worker({ open: tab => { tab.incognito = true; } });
  await incognito.click();
  assert.deepEqual(incognito.reads, []);
  assert.deepEqual(incognito.closed, []);
  assert.equal(incognito.sent[0].payload.rows, null);
  assert.equal(incognito.session["paused.claude"], true);
  assert.match(incognito.titles.at(-1), /paused/);
  await incognito.tick();
  assert.equal(incognito.opened.length, 1);

  const normal = worker({ open: tab => { tab.incognito = false; } });
  await normal.click();
  assert.deepEqual(normal.sent[0].payload.rows, rows);
  assert.deepEqual(normal.closed, [1]);
});

test("a poll that cannot read the setting shows unknown and recovers on the next alarm", async () => {
  const w = worker();
  await w.click();
  assert.equal(w.badges.at(-1), "ON");
  const { get } = w.chrome.storage.local;
  w.chrome.storage.local.get = async () => { throw Error("private"); };
  await w.tick();
  assert.equal(w.badges.at(-1), "!");
  assert.match(w.titles.at(-1), /could not be read or saved/);
  assert.doesNotMatch(w.titles.at(-1), /private/);
  assert.equal(w.opened.length, 1);
  assert.equal(w.sent.length, 1);
  w.chrome.storage.local.get = get;
  await w.tick();
  assert.equal(w.badges.at(-1), "ON");
  assert.match(w.titles.at(-1), /claude: accepted/);
  assert.equal(w.sent.length, 2);

  let started, fail;
  const busy = new Promise(resolve => { started = resolve; });
  w.chrome.storage.local.get = () => {
    started();
    return new Promise((_, reject) => { fail = reject; });
  };
  const reading = w.tick();
  await busy;
  w.chrome.storage.local.get = get;
  const stop = w.click();
  fail(Error("private"));
  await Promise.all([reading, stop]);
  assert.equal(w.badges.at(-1), "OFF");
  assert.match(w.titles.at(-1), /Spool usage off/);
});

test("an offer-only reading keeps its empty rows for the host", async () => {
  const offer = { rows, weekly_reset: "", boost_until: "", claim_by: "" };
  const w = worker({
    profiles: [{ ...profile, labels: [], offers: true }],
    read: ({ result }) => { result.result = { rows: [], offer }; },
  });
  await w.click();
  assert.deepEqual(w.reads[0].args, ["claude", null, [], true]);
  assert.deepEqual(w.sent[0].payload.rows, []);
  assert.deepEqual(w.sent[0].payload.offer, offer);
  assert.match(w.titles.at(-1), /claude: accepted/);
});

test("a slow offer capture reply within the host bounds is accepted", async () => {
  let waitForReply;
  const offer = { rows, weekly_reset: "", boost_until: "", claim_by: "" };
  const w = worker({
    profiles: [{ ...profile, offers: true }],
    read: ({ result, wait }) => {
      waitForReply = wait;
      result.result = { rows, offer };
    },
    send: () => waitForReply(12_000).then(() => ({ ok: true })),
  });
  await w.click();
  assert.equal(w.badges.at(-1), "ON");
  assert.match(w.titles.at(-1), /claude: accepted/);
});

test("unreadable dashboard guidance names only the settings each source uses", async () => {
  const profiles = [
    profile,
    { source: "grok", account: "Example Org", labels: ["weekly"] },
    { source: "openai", account: "Example Org", labels: ["credit"] },
  ];
  const w = worker({ profiles, read: ({ result }) => { result.result = null; } });
  await w.click();
  assert.deepEqual(w.titles.at(-1).split("\n").slice(1), [
    "claude: dashboard unavailable. It retries automatically. If it continues, check the time zone " +
      "in browser.json, and that the page is in English with US dollars.",
    "grok: dashboard unavailable. It retries automatically. If it continues, check the account text " +
      "in browser.json, and that the page is in English.",
    "openai: dashboard unavailable. It retries automatically. If it continues, check the account text " +
      "and time zone in browser.json, and that the page is in English with US dollars.",
  ]);
});

test("an unopened browser tab is named and the next poll retries it", async () => {
  const w = worker();
  const create = w.chrome.tabs.create;
  w.chrome.tabs.create = async () => { throw Error("private"); };
  await w.click();
  assert.deepEqual(w.opened, []);
  assert.equal(w.sent[0].payload.rows, null);
  assert.equal(w.badges.at(-1), "!");
  assert.match(w.titles.at(-1),
    /claude: dashboard unavailable\. Chrome did not open a tab\. It retries automatically\. If it continues, restart Chrome\./);
  assert.doesNotMatch(w.titles.at(-1), /private/);
  w.chrome.tabs.create = create;
  await w.tick();
  assert.deepEqual(w.sent[1].payload.rows, rows);
  assert.match(w.titles.at(-1), /claude: accepted/);
});

test("alarms still recover after a startup or install storage error", async () => {
  for (const event of ["onStartup", "onInstalled"]) {
    const w = worker({ local: { enabled: true } });
    const { get } = w.chrome.storage.local;
    w.chrome.storage.local.get = async () => { throw Error("private"); };
    await w.chrome.runtime[event].fire();
    assert.equal(w.badges.at(-1), "!");
    assert.match(w.titles.at(-1), /could not be read or saved/);
    assert.doesNotMatch(w.titles.at(-1), /private/);
    assert.deepEqual(w.opened, []);
    assert.deepEqual(w.sent, []);
    w.chrome.storage.local.get = get;
    await w.chrome.alarms.onAlarm.fire({ name: "spool-usage" });
    assert.equal(w.badges.at(-1), "ON");
    assert.match(w.titles.at(-1), /claude: accepted/);
    assert.deepEqual(w.sent[0].payload.rows, rows);
  }

  const w = worker();
  await w.click();
  const old = w.timer();
  w.chrome.storage.local.set = async () => { throw Error("private"); };
  await w.click();
  assert.equal(w.timer(), undefined);
  assert.equal(w.badges.at(-1), "!");
  await w.chrome.alarms.onAlarm.fire(old);
  assert.equal(w.badges.at(-1), "!");
  assert.equal(w.sent.length, 1);
});

test("an alarm after a failed startup or install re-reads disabled settings and clears itself", async () => {
  for (const event of ["onStartup", "onInstalled"]) {
    const w = worker({ local: { enabled: false } });
    await w.chrome.alarms.create("spool-usage", { periodInMinutes: 2 });
    const old = w.timer();
    const { get } = w.chrome.storage.local;
    w.chrome.storage.local.get = async () => { throw Error("private"); };
    await w.chrome.runtime[event].fire();
    assert.equal(w.badges.at(-1), "!");
    assert.deepEqual(w.timer(), old);
    await w.tick();
    assert.equal(w.badges.at(-1), "!");
    assert.deepEqual(w.opened, []);
    assert.deepEqual(w.sent, []);
    w.chrome.storage.local.get = get;
    await w.tick();
    assert.equal(w.timer(), undefined);
    assert.equal(w.badges.at(-1), "OFF");
    assert.match(w.titles.at(-1), /Spool usage off/);
    assert.deepEqual(w.opened, []);
    assert.deepEqual(w.sent, []);
    let reads = 0;
    w.chrome.storage.local.get = async key => { reads++; return get(key); };
    await w.chrome.alarms.onAlarm.fire(old);
    assert.equal(reads, 0);
  }

  const clearFail = worker({ local: { enabled: false } });
  await clearFail.chrome.alarms.create("spool-usage", { periodInMinutes: 2 });
  const { clear } = clearFail.chrome.alarms;
  clearFail.chrome.alarms.clear = async () => { throw Error("private"); };
  await clearFail.restart();
  assert.equal(clearFail.badges.at(-1), "!");
  clearFail.chrome.alarms.clear = clear;
  await clearFail.tick();
  assert.equal(clearFail.timer(), undefined);
  assert.equal(clearFail.badges.at(-1), "OFF");
  assert.deepEqual(clearFail.opened, []);
  assert.deepEqual(clearFail.sent, []);
});

test("losing site access during a read stops retries and names the cause", async () => {
  const denied = [];
  const w = worker({
    denied,
    read: ({ n }) => {
      if (n !== 1) return;
      denied.push("https://claude.ai/*");
      throw Error("private");
    },
  });
  await w.click();
  assert.equal(w.reads.length, 1);
  assert.deepEqual(w.closed, [1]);
  assert.equal(w.sent[0].payload.rows, null);
  assert.match(w.titles.at(-1),
    /claude: dashboard unavailable\. Site access is off\. Allow it in chrome:\/\/extensions\./);
  assert.doesNotMatch(w.titles.at(-1), /private/);
  denied.length = 0;
  await w.tick();
  assert.deepEqual(w.sent[1].payload.rows, rows);
  assert.match(w.titles.at(-1), /claude: accepted/);
});

test("a worker killed during a read leaves a mark that names its tab, which closing resumes", async () => {
  let started;
  const busy = new Promise(resolve => { started = resolve; });
  const dead = worker({ local: { enabled: true }, read: () => new Promise(() => started()) });
  dead.chrome.alarms.onAlarm.fire({ name: "spool-usage" });
  await busy;
  // The worker dies here. Its tab stays open, and nothing more of it runs.
  dead.chrome.tabs.get = () => new Promise(() => {});
  assert.equal(dead.session["paused.claude"], 1);
  const wake = worker({ local: dead.local, session: dead.session });
  await wake.chrome.tabs.create({ url: start, active: false });
  await wake.chrome.alarms.onAlarm.fire({ name: "spool-usage" });
  assert.equal(wake.opened.length, 1);
  assert.match(wake.titles.at(-1),
    /claude: paused\. The last read left a dashboard tab open\. Close it to resume on the next poll\./);
  // Closing the leftover tab is enough. Nobody has to toggle the extension.
  await wake.chrome.tabs.remove(1);
  await wake.chrome.alarms.onAlarm.fire({ name: "spool-usage" });
  assert.deepEqual(wake.opened.at(-1), { url: start, active: false });
  assert.deepEqual(wake.sent.at(-1).payload.rows, rows);
  assert.deepEqual(wake.session, {});
  assert.match(wake.titles.at(-1), /claude: accepted/);
});

test("a page whose grants are all used up says so and still withdraws its limits", async () => {
  for (const source of ["openai", "anthropic"]) {
    const profiles = [{ source, account: "Example Org", labels: ["credit"] }];
    const w = worker({ profiles, read: ({ result }) => { result.result = []; } });
    await w.click();
    assert.equal(w.reads.length, 2);
    assert.deepEqual(w.closed, [1]);
    assert.deepEqual(w.session, {});
    assert.deepEqual(w.sent, [{ name: "ai.ashlr.spool",
      payload: { version: 1, source, observed_at: 2_000_000_000, rows: null } }]);
    assert.equal(w.badges.at(-1), "!");
    assert.match(w.titles.at(-1),
      new RegExp(source + ": no credit to use now\\. The page is right\\. The next poll looks again\\."));
    assert.doesNotMatch(w.titles.at(-1), /browser\.json/);
  }
});

test("tab updates while recording the tab ID do not break ownership", async () => {
  for (const [initial, next] of [
    [{ url: "about:blank", pendingUrl: start, status: "loading" },
      { url: start, pendingUrl: undefined, status: "complete" }],
    [{ url: start, status: "loading" }, { url: start, status: "complete" }],
    [{ url: start, status: "loading" }, { url: redirect, status: "complete" }],
  ]) {
    let tab;
    const w = worker({ open: created => { tab = Object.assign(created, initial); } });
    const { set } = w.chrome.storage.session;
    w.chrome.storage.session.set = async values => {
      if (values["paused.claude"] === 1) {
        Object.assign(tab, next);
        w.chrome.tabs.onUpdated.fire(tab.id, { status: tab.status, url: tab.url }, { ...tab });
      }
      return set(values);
    };
    await w.click();
    assert.deepEqual(w.sent[0].payload.rows, rows);
    assert.deepEqual(w.closed, [1]);
    assert.deepEqual(w.session, {});
  }

  let tab;
  const lost = worker({ open: created => { tab = Object.assign(created, { status: "loading" }); } });
  const { set } = lost.chrome.storage.session;
  lost.chrome.storage.session.set = async values => {
    if (values["paused.claude"] === 1) lost.chrome.tabs.onActivated.fire({ tabId: tab.id });
    return set(values);
  };
  await lost.click();
  assert.deepEqual(lost.reads, []);
  assert.deepEqual(lost.closed, []);
  assert.equal(lost.sent[0].payload.rows, null);
  assert.equal(lost.sent[0].payload.observed_at, 2_000_000_000);
  assert.equal(lost.session["paused.claude"], true);
});

test("toggling off while a tab opens closes it without writing a pause marker", async () => {
  let opening, finishCreate;
  const creating = new Promise(resolve => { opening = resolve; });
  const w = worker();
  const { create } = w.chrome.tabs;
  w.chrome.tabs.create = options => {
    opening();
    return new Promise(resolve => { finishCreate = () => resolve(create(options)); });
  };
  const first = w.click();
  await creating;
  await w.click();
  finishCreate();
  await first;
  assert.deepEqual(w.reads, []);
  assert.deepEqual(w.closed, [1]);
  assert.deepEqual(w.sent, []);
  assert.deepEqual(w.session, {});

  let started, finishRead, pausedOn;
  const reading = new Promise(resolve => { started = resolve; });
  const restarted = worker({
    read: ({ n }) => n > 1 ? null : new Promise(resolve => {
      pausedOn = restarted.session["paused.claude"];
      finishRead = resolve;
      started();
    }),
  });
  let firstOpening, finishFirst;
  const firstCreating = new Promise(resolve => { firstOpening = resolve; });
  const createTab = restarted.chrome.tabs.create;
  let creates = 0;
  restarted.chrome.tabs.create = options => {
    if (++creates > 1) return createTab(options);
    firstOpening();
    return new Promise(resolve => { finishFirst = () => resolve(createTab(options)); });
  };
  const old = restarted.click();
  await firstCreating;
  await restarted.click();
  const fresh = restarted.click();
  await reading;
  assert.equal(pausedOn, 1);
  finishFirst();
  await old;
  assert.equal(restarted.session["paused.claude"], 1);
  finishRead();
  await fresh;
  assert.deepEqual(restarted.closed, [2, 1]);
  assert.deepEqual(restarted.sent.map(s => s.payload.rows), [rows]);
  assert.deepEqual(restarted.session, {});
});
