"use strict";

importScripts("config.js", "read.js");

const pages = {
  claude: "https://claude.ai/settings/usage",
  anthropic: "https://platform.claude.com/spending/billing",
  openai: "https://platform.openai.com/settings/organization/billing/credit-grants",
  grok: "https://grok.com/dashboard/usage",
};
const alarmName = "spool-usage";
const marker = source => "paused." + source;
const incognitoMarker = source => "incognito." + source;
const paused = "paused. The dashboard tab was used or changed. Check sign-in, then toggle off and on.";
const pausedIncognito = "paused. Chrome opened an incognito tab. Open a normal Chrome window, then toggle off and on.";
const retry = "It retries automatically. If it continues, restart Chrome.";
const owned = new Map();
const waiting = new Map();
let generation = 0;
let polling = null;
let settings = Promise.resolve(true);

// Losing ownership is permanent, even if the tab becomes inactive again.
function inspect(state, tab) {
  if (owned.get(state.id) !== state) return false;
  const redirects = ["https://claude.ai/new", "https://claude.ai/new#settings/usage"];
  const redirected = redirects.includes(tab.pendingUrl) ? tab.pendingUrl : tab.url;
  const allowRedirect = state.source === "claude" && redirects.includes(redirected) &&
    (state.url === pages.claude || (state.url === redirects[0] && redirected === redirects[1]));
  const matches = url => url === state.url || (allowRedirect && url === redirected);
  const blank = !state.committed && (!tab.url || tab.url === "about:blank") && matches(tab.pendingUrl);
  if (tab.id !== state.id || tab.windowId !== state.windowId || tab.active !== false ||
      tab.highlighted || tab.discarded || tab.pinned || tab.frozen || tab.incognito ||
      (tab.pendingUrl && !matches(tab.pendingUrl)) || (!blank && !matches(tab.url)) ||
      (state.loaded && !allowRedirect && (tab.status !== "complete" || tab.pendingUrl || !tab.url))) {
    owned.delete(state.id);
    return false;
  }
  if (!blank) state.committed = true;
  if (matches(tab.url)) state.url = tab.url;
  state.loaded = tab.status === "complete" && tab.url === state.url && !tab.pendingUrl;
  return true;
}

function wake(id) {
  waiting.get(id)?.();
}

function release(id) {
  owned.delete(id);
  wake(id);
}

function waitForTab(id, ms) {
  return new Promise(resolve => {
    const done = () => {
      clearTimeout(timer);
      waiting.delete(id);
      resolve(null);
    };
    const timer = setTimeout(done, ms);
    waiting.set(id, done);
  });
}

chrome.tabs.onActivated.addListener(({ tabId }) => release(tabId));
chrome.tabs.onRemoved.addListener(id => {
  if (!owned.get(id)?.closing) release(id);
});
chrome.tabs.onMoved.addListener(id => release(id));
chrome.tabs.onDetached.addListener(id => release(id));
chrome.tabs.onReplaced.addListener((_, oldId) => release(oldId));
chrome.tabs.onUpdated.addListener((id, change, tab) => {
  const state = owned.get(id);
  if (!state) return;
  const loading = !state.loaded;
  const page = state.url;
  if ("groupId" in change || "pinned" in change || "mutedInfo" in change || !inspect(state, tab)) release(id);
  else if (state.loaded && (loading || state.url !== page)) wake(id);
});

async function current(state) {
  return owned.get(state.id) === state && inspect(state, await chrome.tabs.get(state.id));
}

async function bounded(promise, ms) {
  let timer;
  try {
    return await Promise.race([promise, new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error()), ms);
    })]);
  } finally {
    clearTimeout(timer);
  }
}

async function capture({ source, account, labels, offers }, ticket, lease) {
  if (!Object.hasOwn(pages, source)) return null;
  // Only Claude's page has an offer panel. The host takes an offer from no other source.
  offers = offers === true && source === "claude";
  const url = pages[source];
  const origins = [new URL(url).origin + "/*"];
  if (!await chrome.permissions.contains({ origins })) {
    lease.denied = true;
    return null;
  }
  if (generation !== ticket) return null;
  let tab;
  try {
    tab = await chrome.tabs.create({ url, active: false });
  } catch {
    lease.unopened = true;
    return null;
  }
  lease.id = tab.id;
  lease.incognito = tab.incognito;
  const state = { id: tab.id, windowId: tab.windowId, source, url };
  owned.set(tab.id, state);
  let sampledPage;
  try {
    if (!inspect(state, tab)) return null;
    let previous, previousAt, documentId, documentPage, waits = 0;
    const deadline = Date.now() + 15000;
    for (let attempt = 0; attempt < 24; attempt++) {
      if (attempt) {
        const left = deadline - Date.now();
        if (left <= 0) {
          lease.timedOut = true;
          return null;
        }
        await waitForTab(tab.id, Math.min(left, state.loaded ? 500 : ++waits === 1 ? 5000 : 1000));
      }
      if (ticket !== generation) return null;
      if ((attempt || state.loaded) && !await current(state)) return null;
      if (ticket !== generation) return null;
      if (Date.now() >= deadline) {
        lease.timedOut = true;
        return null;
      }
      if (!state.loaded) continue;
      if (documentId && state.url !== documentPage) {
        previous = undefined;
        documentId = undefined;
      }
      const target = documentId ? { tabId: tab.id, documentIds: [documentId] } :
        { tabId: tab.id, frameIds: [0] };
      // A busy computer can need seconds for a look. Date it from before, so
      // that a reset in between cannot move old usage into the next window.
      const observed_at = Math.floor(Date.now() / 1000);
      const page = state.url;
      let result = null;
      try {
        result = await Promise.race([
          waitForTab(tab.id, deadline - Date.now()),
          Promise.resolve(chrome.scripting.executeScript({
            target, func: readDashboard, args: offers ? [source, account, labels, true] : [source, account, labels],
          })).catch(() => null),
        ]);
      } catch {} finally {
        wake(tab.id);
      }
      if (ticket !== generation || !await current(state) || ticket !== generation) return null;
      if (!state.loaded || state.url !== page) continue;
      if (!result) {
        if (!await chrome.permissions.contains({ origins })) {
          lease.denied = true;
          return null;
        }
        previous = undefined;
        continue;
      }
      const entry = result[0];
      if (result.length !== 1 || entry?.frameId !== 0 || typeof entry.documentId !== "string" || !entry.documentId ||
          (documentId && entry.documentId !== documentId)) {
        owned.delete(tab.id);
        return null;
      }
      const { offer, rows } = offers ? entry.result ?? {} : { rows: entry.result };
      lease.unreadable = rows == null;
      if (lease.unreadable) {
        previous = undefined;
        continue;
      }
      const width = source === "anthropic" ? 5 : source === "openai" ? 4 : 3;
      const printable = (value, empty) => typeof value === "string" && value.length <= 256 &&
        (empty === true || value.length > 0) && value === value.trim() &&
        !/(?: {2}|[^\S ]|\p{C})/u.test(value);
      const grid = list => Array.isArray(list) && list.length <= 32 &&
        list.every(row => Array.isArray(row) && row.length === width &&
          row.every(v => printable(v)));
      if (!grid(rows) || (!rows.length && !offers)) return null;
      // The host gets the known fields of an offer and nothing else from the page.
      if (offers && (!offer || typeof offer !== "object" || Array.isArray(offer) ||
          !grid(offer.rows) || !offer.rows.length ||
          Object.keys(offer).sort().join() !== "boost_until,claim_by,rows,weekly_reset" ||
          ![offer.weekly_reset, offer.boost_until, offer.claim_by].every(v =>
            printable(v, true)))) return null;
      documentId = entry.documentId;
      documentPage = page;
      const snapshot = JSON.stringify(offer ? {rows, offer} : rows);
      if (new TextEncoder().encode(snapshot).length > 8192) return null;
      if (previous === snapshot && Date.now() < deadline) {
        sampledPage = page;
        return { rows, offer, observed_at: previousAt };
      }
      previous = snapshot;
      previousAt = observed_at;
    }
    if (Date.now() >= deadline) lease.timedOut = true;
    return null;
  } finally {
    try {
      // Chrome refuses to close a tab while the person drags any tab. Try again shortly.
      for (let tries = 1; !lease.closed; tries++) {
        // Recheck at the last possible point. A changed tab also voids the sample.
        if (!await current(state) || owned.get(tab.id) !== state) throw new Error();
        state.closing = true;
        try {
          await chrome.tabs.remove(tab.id);
          lease.closed = true;
        } catch (error) {
          if (tries === 5) throw error;
          await waitForTab(tab.id, 1000);
        }
      }
      if (owned.get(tab.id) !== state || (sampledPage && (!state.loaded || state.url !== sampledPage))) throw new Error();
    } finally {
      owned.delete(tab.id);
    }
  }
}

async function sample(profile, ticket) {
  // Store a boolean before opening. If Chrome kills this worker, or ownership
  // changes, a later alarm cannot accumulate unattended tabs for this source.
  // Session storage ends with Chrome, so quitting during a read pauses nothing.
  const key = marker(profile.source);
  const inc = incognitoMarker(profile.source);
  const stored = await chrome.storage.session.get([key, inc]);
  if (stored[key]) return stored[inc] ? pausedIncognito : paused;
  if (generation !== ticket) return "off";
  await chrome.storage.session.set({ [key]: true });
  const lease = {};
  const reading = await capture(profile, ticket, lease).catch(() => null);
  // The tab may also be gone because the person closed it or its window.
  const open = lease.id !== undefined && lease.closed !== true &&
    await chrome.tabs.get(lease.id).then(() => true, () => false);
  if (generation !== ticket) return "off";
  if (!open) await chrome.storage.session.remove([key, inc]);
  else if (lease.incognito) await chrome.storage.session.set({ [inc]: true }).catch(() => {});
  if (generation !== ticket) return "off";
  const payload = {
    version: 1, source: profile.source,
    observed_at: reading?.observed_at ?? Math.floor(Date.now() / 1000),
    rows: reading?.rows ?? null,
  };
  if (reading?.offer) payload.offer = reading.offer;
  const note = lease.incognito ? pausedIncognito : paused;
  const next = " Run spool browser status or spool browser register reader --extension-id ID. Use your reader folder and the Spool Usage ID from chrome://extensions. For Chromium, add --browser chromium to either command.";
  try {
    const reply = await bounded(chrome.runtime.sendNativeMessage("ai.ashlr.spool", payload), 13000);
    if (!reply || typeof reply !== "object" || typeof reply.ok !== "boolean") throw new Error();
    if (open) return note;
    if (lease.denied) return "dashboard unavailable. Site access is off. In chrome://extensions, open Spool Usage details and allow site access.";
    if (lease.unopened) return "dashboard unavailable. Chrome did not open a tab. " + retry;
    // A page that answered without a reading needs its settings checked, however slowly it loaded.
    if (lease.timedOut && !lease.unreadable) return "dashboard unavailable. The page stayed unreadable or kept changing for 15 seconds. " + retry;
    if (!reading) {
      const setting = profile.source === "claude" ? "the time zone" :
        profile.source === "grok" ? "the account text" : "the account text and time zone";
      return "dashboard unavailable. It retries automatically. If it continues, check sign-in and " + setting +
        " in browser.json, and that the page is in English" +
        (profile.source === "grok" ? "." : " with US dollars.") +
        // The reader also returns nothing when every credit is used up.
        (["openai", "anthropic"].includes(profile.source) ? " If no credit is left there, nothing needs fixing." : "") +
        " After editing browser.json, unregister the reader and prepare a new one in a new folder.";
    }
    return reply.ok === true ? "accepted" : "reading rejected. Run spool browser status and check browser.json. After editing it, unregister the reader and prepare a new one in a new folder.";
  } catch {
    return (open ? note + " Native host unavailable." : "native host unavailable.") + next;
  }
}

async function display(ticket, enabled, results = [], clicked = false) {
  if (ticket !== generation) return;
  const text = enabled === null || results.some(status => status !== "accepted") ? "!" : enabled ? "ON" : "OFF";
  // Without a click the next alarm reads the setting again. A click then would stop a reader that is on.
  const head = enabled === null ? "unknown. The setting could not be read or saved. " +
    (clicked ? "Click again." : retry) :
    enabled ? "on. Click to stop." : "off. Click to start.";
  const lines = results.map((status, i) => SPOOL.profiles[i].source + ": " + status);
  const title = ["Spool usage " + head, ...lines].join("\n");
  await Promise.all([chrome.action.setBadgeText({ text }), chrome.action.setTitle({ title })]);
}

async function poll(ticket) {
  if (ticket !== generation || polling === ticket) return;
  polling = ticket;
  try {
    let enabled;
    try {
      ({ enabled } = await chrome.storage.local.get("enabled"));
    } catch {
      await display(ticket, null);
      return;
    }
    if (ticket !== generation) return;
    if (enabled !== true) {
      await configure(false);
      return;
    }
    const results = await Promise.all(SPOOL.profiles.map(profile =>
      sample(profile, ticket).catch(() => "browser storage unavailable. " + retry)));
    await display(ticket, true, results);
  } finally {
    if (polling === ticket) polling = null;
  }
}

function configure(toggle) {
  // A click invalidates in-flight reads synchronously, before touching storage.
  // A start or update of Chrome joins the read that an overdue alarm began.
  const ticket = toggle ? ++generation : generation;
  if (toggle) for (const done of [...waiting.values()]) done();
  settings = settings.then(async () => {
    const stored = await chrome.storage.local.get("enabled");
    const enabled = toggle ? stored.enabled !== true : stored.enabled === true;
    if (!enabled) await chrome.alarms.clear(alarmName);
    else await chrome.alarms.create(alarmName, { periodInMinutes: SPOOL.interval });
    if (toggle) {
      await chrome.storage.session.remove(
        SPOOL.profiles.flatMap(p => [marker(p.source), incognitoMarker(p.source)]));
      // Save last. After a failed step, the next click must try the same change again.
      await chrome.storage.local.set({ enabled });
    }
    await display(ticket, enabled);
    return enabled;
  }).catch(async () => {
    // The alarm and the stored setting may disagree now. Do not leave an old ON or OFF.
    // A start may have no alarm. Promise a retry only when one is scheduled.
    const unscheduled = toggle || await chrome.alarms.create(alarmName, { periodInMinutes: SPOOL.interval })
      .then(() => false, () => true);
    await display(ticket, null, [], unscheduled);
    return toggle ? false : null;
  }).catch(() => toggle ? false : null);
  return settings.then(enabled => enabled && poll(ticket)).catch(() => {});
}

chrome.runtime.onInstalled.addListener(() => configure(false));
chrome.runtime.onStartup.addListener(() => configure(false));
chrome.action.onClicked.addListener(() => configure(true));
chrome.alarms.onAlarm.addListener(alarm => {
  const ticket = generation;
  if (alarm.name !== alarmName) return;
  const prior = settings;
  return prior.then(on => {
    if (ticket !== generation) return;
    if (on === true) return poll(ticket);
    if (on === null && settings === prior) return configure(false);
  }).catch(() => {});
});
