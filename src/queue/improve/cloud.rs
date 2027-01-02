//! Sessions on a maker's own computers. A worker that the program names in
//! `cloud` starts one for a job with a single text, and is asked how it goes or
//! told to stop it. What it did is looked for on GitHub, as from anybody else.
use super::{
    Round, issues, line,
    offer::{DAY, ENDED, LISTED, Offer, TAKING},
    ship::Hub,
};
use crate::{
    Permissions,
    engine::billing,
    health, hosted, meter,
    quota::Debit,
    sign_ins,
    spec::{Map, Pool, is_false, unlimited},
    store::{Ledger, change, now, went_by},
    transport,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, BinaryHeap},
    fs,
    iter::once,
    path::Path,
    slice::from_ref,
    thread::{JoinHandle, spawn},
};

/// Some makers answer a start only once the session runs.
const ERRAND_MS: u64 = 300_000;
const LOOK: u64 = 300;
const LOOKS: usize = 16;
/// Then a session is stopped, and its place is free again in any case.
const SHIFT: u64 = 6 * 3600;
/// A worker that could start nothing, or whose session failed, is left alone for this long.
const REST: u64 = 3600;
/// So often a session is told to stop, with `LOOK` between, before a person has to do it.
const STOPS: u8 = 12;
/// So often Spool tries to say on GitHub that a session has the job.
const SAYS: u8 = 6;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub worker: String,
    units: u64,
    at: u64,
    looked: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote: Option<String>,
    /// Who runs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    maker: Option<String>,
    /// Its maker said once that it works. An accepted start does not say so.
    #[serde(default)]
    worked: bool,
    /// What its maker calls it. Without it nobody knows whether it began.
    id: Option<String>,
    pub url: Option<String>,
    /// The pull request it opened. Its maker says so, or its branch does.
    pub pull: Option<String>,
    /// When it last added something to that.
    pub handed: Option<u64>,
    /// It asked the operator something.
    waits: bool,
    /// Its maker said that it failed, and it had handed in nothing.
    #[serde(default)]
    pub failed: bool,
    /// How often it was told to stop without an answer that it did.
    #[serde(default)]
    stops: u8,
    /// How often Spool may still try to say on GitHub that it has the job.
    #[serde(default)]
    unsaid: u8,
    pub over: bool,
    /// Nobody needs it any more, and only a person can stop it. It keeps its place for as
    /// long as it may run.
    #[serde(default, skip_serializing_if = "is_false")]
    by_hand: bool,
}

/// What only a person can do about a session.
#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Need {
    Answer,
    /// It is to end, and its maker has no way for Spool.
    Unneeded,
    /// It was told to stop, and nobody knows whether it did.
    Unstopped,
}

/// What a worker was told to do for a job.
struct Errand {
    number: u64,
    action: &'static str,
    run: JoinHandle<Result<Answer>>,
    start: Option<Start>,
}

// Kept only until this start answers. A later look cannot prove a refusal.
struct Start {
    job: String,
    worker: String,
    place: (String, u64),
    debit: Debit,
}

impl Start {
    fn release(self, ledger: &mut Ledger) -> bool {
        if ledger.sessions.get(&self.job) != Some(&self.place) {
            return false;
        }
        let Some(spent) = ledger.spent.get_mut(&self.place.0) else {
            return false;
        };
        let Some(left) = spent.checked_sub(self.debit.units) else {
            return false;
        };
        *spent = left;
        ledger.sessions.remove(&self.job);
        ledger.usage.refund(self.debit, &ledger.unavailable, now());
        true
    }
}

#[derive(Default)]
pub struct Errands {
    readiness: Map<health::Observation>,
    meters: meter::QueueMeters,
    /// One start or stop for each worker, so that a slow one keeps no other waiting.
    control: BTreeMap<String, Errand>,
    looks: BTreeMap<u64, Errand>,
}

impl Errands {
    fn contains(&self, number: u64) -> bool {
        self.looks.contains_key(&number) || self.control.values().any(|e| e.number == number)
    }
}

#[derive(Default, Deserialize)]
struct Answer {
    version: u8,
    state: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    pull_request: Option<String>,
    #[serde(default)]
    why: Option<String>,
    /// The maker itself calls the session failed.
    #[serde(default)]
    failed: bool,
}

/// A hosted job. Only an acknowledged start supplies an outcome.
pub struct Away {
    pub job: String,
    pub worker: String,
    pub units: u64,
    pub status: &'static str,
    pub start: u64,
    /// When it handed in, or ended without that.
    pub end: Option<u64>,
    pub outcome: Option<&'static str>,
    pub maker: Option<String>,
    /// Whether anything shows that it worked: its maker's word, or its pull request.
    pub worked: bool,
    /// When its pull request was merged.
    pub passed: Option<u64>,
    /// The issue with the job, and where to look.
    issue: Value,
}

impl Away {
    pub(super) fn of(number: u64, offer: &Offer) -> Option<Self> {
        let session = offer.session.as_ref()?;
        let alive = !session.over && now() < session.at + SHIFT;
        let open = offer.pulls.values().any(|p| p.by == session.worker);
        let own = session.landed(offer.done);
        let (end, outcome) = match session.handed {
            // A reservation survives a lost start reply to prevent a second start.
            _ if !session.acknowledged() => (session.handed, None),
            _ if alive && !open && !own => (None, Some("working")),
            Some(at) => (Some(at), Some("replied")),
            None if session.over => (Some(session.looked), Some("stopped")),
            // Nobody knows when.
            None => (Some(session.at), Some("lost")),
        };
        let status = match alive {
            _ if own => "verified",
            true if outcome.is_none() => "uncertain",
            true => "running",
            false if open => "ended",
            // Somebody closed the job, or another answer to it was merged.
            false if offer.withdrawn || offer.done.is_some() => "cancelled",
            false => "failed",
        };
        Some(Self {
            job: offer.job.clone(),
            worker: session.worker.clone(),
            units: session.units,
            status,
            start: session.at,
            end,
            outcome,
            maker: session.maker.clone(),
            worked: session.worked || session.handed.is_some() || session.pull.is_some(),
            passed: offer.over.filter(|_| own),
            issue: offer.view(number),
        })
    }

    /// Whether Spool still waits for it.
    pub fn open(&self) -> bool {
        matches!(self.status, "running" | "uncertain")
    }

    /// When something last happened.
    pub fn at(&self) -> u64 {
        self.passed.or(self.end).unwrap_or(self.start)
    }

    /// The same as a job of the queue.
    pub fn view(&self) -> Value {
        let calling = (self.outcome == Some("working"))
            .then(|| json!({"workers":[self.worker], "role":"writer", "step":1, "at":self.start}));
        let mut job = json!({"id":self.job, "run":self.job, "status":self.status, "writer":self.worker,
            "units":self.units, "updated_at":self.at(), "calling":calling, "away":self.issue});
        if self.status == "uncertain" {
            job["reason"] = json!("unconfirmed_dispatch");
        }
        job
    }
}

impl Session {
    pub(super) fn acknowledged(&self) -> bool {
        self.id.as_deref().is_some_and(|id| !id.trim().is_empty())
    }

    /// Whether the request that was merged is its own.
    fn landed(&self, done: Option<u64>) -> bool {
        let merged = format!("/pull/{}", done.unwrap_or_default());
        self.pull.as_ref().is_some_and(|p| p.ends_with(&merged))
    }

    pub fn status(&self) -> &'static str {
        if self.over && self.stops > 0 {
            "Its session could not be stopped."
        } else if self.over {
            "Spool waits no longer for its session."
        } else if !self.acknowledged() {
            "It was asked to start a session."
        } else if self.by_hand {
            "Nobody needs its session any more. Only you can stop it."
        } else if self.waits {
            "Its session waits for your answer."
        } else {
            "A session works on it."
        }
    }

    /// What only a person can do about it now, and until when that helps.
    pub(super) fn needs(&self) -> Option<(Need, u64)> {
        self.id.as_ref()?;
        let (need, until) = match self.over {
            false if self.by_hand => (Need::Unneeded, self.at + SHIFT),
            false if self.waits => (Need::Answer, self.at + SHIFT),
            true if self.stops > 0 => (Need::Unstopped, self.looked + DAY),
            _ => return None,
        };
        (now() < until).then_some((need, until))
    }

    /// What only a person can end now. It is said for as long as it may run, or for a day.
    pub(super) fn stuck(&self) -> Option<String> {
        let id = self.id.as_ref()?;
        let page = self.url.as_deref().unwrap_or("its page");
        let why = match self.needs()?.0 {
            Need::Answer => return None,
            Need::Unneeded => format!(
                "Nobody needs session {id} any more, and Spool cannot stop it. If it still runs, stop it on {page}. It keeps its place for up to six hours after it began."
            ),
            Need::Unstopped => {
                format!("Session {id} could not be stopped and may still run. Stop it on {page}.")
            }
        };
        Some(line(&format!("{}: {why}", self.worker), 300))
    }

    /// The same for the inbox.
    pub(super) fn asks(&self, number: u64) -> Option<Value> {
        let (need, until) = self.needs()?;
        Some(
            json!({"issue":number,"worker":self.worker,"need":need,"at":self.at,"until":until,
            "url":self.url}),
        )
    }

    /// What there is to do about it.
    fn due(&self, done: bool, at: u64) -> Option<&'static str> {
        let last = done && !self.by_hand || at >= self.at + SHIFT;
        let again = went_by(self.looked, LOOK, at);
        match self.over {
            true => None,
            false if last => (self.stops == 0 || again).then_some("stop"),
            false => again.then_some("look"),
        }
    }
}

/// Look at sessions together, but let each worker change only one at a time.
pub fn step(p: &mut Round, watch: &mut issues::Watch, hub: &Hub, held: bool) -> Result<()> {
    let errands = &mut watch.offers.errands;
    let room = LOOKS - errands.looks.len();
    let at = now();
    let mut stops = BTreeMap::new();
    let mut looks = BinaryHeap::new();
    let mut silent = vec![];
    for (&number, offer) in &p.progress.tracker.offers.jobs {
        let Some(session) = &offer.session else {
            continue;
        };
        if errands.contains(number) {
            continue;
        }
        if session.unsaid > 0 && !session.over && went_by(session.looked, LOOK, at) {
            silent.push(number);
        }
        match session.due(offer.over.is_some(), at) {
            Some("stop") if !errands.control.contains_key(&session.worker) => {
                stops.entry(session.worker.clone()).or_insert(number);
            }
            Some("look") if room > 0 => {
                looks.push((session.looked, number));
                if looks.len() > room {
                    looks.pop();
                }
            }
            _ => {}
        }
    }
    for (_, number) in looks.into_sorted_vec() {
        errands.looks.insert(number, send(p, hub, number, "look")?);
    }
    let mut said = Ok(());
    for number in silent {
        said = said.and(say(p, number, hub));
    }
    for (worker, number) in stops {
        let errand = send(p, hub, number, "stop")?;
        watch.offers.errands.control.insert(worker, errand);
    }
    while !held && start(p, watch, hub)? {}
    said
}

/// Give the places of sessions back that a person saw end. Not every maker says so itself.
pub fn ended(p: &mut Round, errands: &Errands) -> Result<()> {
    let files = fs::read_dir(p.dir.join(ENDED)).into_iter().flatten();
    for file in files.flatten() {
        let number = file.file_name().to_str().and_then(|name| name.parse().ok());
        // What its maker is asked just now would be taken for newer.
        if number.is_some_and(|number| errands.contains(number)) {
            continue;
        }
        let jobs = &mut p.progress.tracker.offers.jobs;
        let offer = number.and_then(|number| jobs.get_mut(&number));
        if let Some(offer) = offer
            && let Some(session) = &mut offer.session
        {
            (session.over, session.stops) = (true, 0);
            (session.by_hand, session.waits) = (false, false);
            let job = offer.job.clone();
            change(p.q.state, |ledger| {
                ledger.sessions.remove(&job);
                Ok(())
            })?;
            p.save()?;
        }
        fs::remove_file(file.path())?;
    }
    Ok(())
}

/// Say that a session has this job, so that nobody else begins with it.
fn say(p: &mut Round, number: u64, hub: &Hub) -> Result<()> {
    let offer = p.progress.tracker.offers.jobs.get_mut(&number);
    let offer = offer.context("missing job")?;
    let session = offer.session.as_mut().context("missing session")?;
    // On an issue that is closed it helps nobody.
    if offer.over.is_some() {
        session.unsaid = 0;
        return Ok(());
    }
    let argv = ["gh", "issue", "comment", &number.to_string(), "--body"];
    let said = hub.text(&[&argv[..], &[TAKING]].concat(), &[]);
    session.unsaid = match said {
        Ok(_) => 0,
        Err(_) => session.unsaid.saturating_sub(1),
    };
    said.map(drop)
}

/// Whoever is paid for each use begins only within a limit that a person has set.
fn capped(pool: &Pool, id: &str) -> bool {
    let group = &pool.groups[&pool.resources[id].group];
    !matches!(group.billing.as_str(), "api" | "credit") || group.limit < unlimited()
}

/// Probe and start in the same order, keeping the operator's order within each class.
fn prefer_included(pool: &Pool, ids: &mut [impl AsRef<str>]) {
    ids.sort_by_key(|id| match billing(pool, id.as_ref()) {
        "local" => 0,
        "subscription" => 1,
        _ => 2,
    });
}

/// Whether nobody knows what is left. A full place or a plan that is used up says something else.
fn unread(error: &anyhow::Error) -> bool {
    let said = error.to_string();
    [
        "stale observation",
        "missing observation",
        "collector unavailable",
    ]
    .iter()
    .any(|why| said.starts_with(why))
}

/// Whether this worker could begin one more session now. A shift is not always there to read its
/// plan, so that is done here, but only when the last reading says nothing any more. Why not is
/// kept for a person, unless its places are taken, as they mostly are.
fn has_room(
    p: &mut Round,
    meters: &mut meter::QueueMeters,
    ledger: &mut Ledger,
    id: &String,
) -> bool {
    let (pool, state) = (p.pool, p.q.state);
    let stage = |ledger: &Ledger| ledger.clone().stage_at(pool, from_ref(id), now());
    let mut said = stage(ledger);
    if said.as_ref().is_err_and(unread) {
        _ = meters.refresh(pool, state, ledger, &BTreeSet::from([id]));
        said = stage(ledger);
    }
    let Err(error) = said else { return true };
    let why = error.to_string();
    if !why.starts_with("no free slots in ") {
        let why = sign_ins::held_back(pool, ledger, now(), id).unwrap_or(why);
        let why = line(&why, 300);
        let resting = &mut p.progress.tracker.offers.resting;
        resting.insert(id.clone(), (now() + LOOK, why));
    }
    false
}

/// Whether one more offer has a place on a verified hosted worker.
pub fn has_place(p: &mut Round, errands: &mut Errands) -> Result<bool> {
    let at = now();
    let mut ledger = Ledger::load(p.q.state)?;
    let mut ids = p.program.cloud.clone();
    prefer_included(p.pool, &mut ids);
    for id in ids {
        let resting = &p.progress.tracker.offers.resting;
        if resting.get(&id).is_some_and(|(until, _)| at < *until) || !capped(p.pool, &id) {
            continue;
        }
        let units = u64::from(p.pool.resources[&id].units);
        if !p.affords(units) || !has_room(p, &mut errands.meters, &mut ledger, &id) {
            continue;
        }
        match ready(p.pool, p.q.state, &id, &mut errands.readiness) {
            Ok(()) => return Ok(true),
            Err(error) => {
                let why = (now() + REST, line(&error.to_string(), 300));
                p.progress.tracker.offers.resting.insert(id, why);
            }
        }
    }
    Ok(false)
}

/// Give the next job that nobody has to a worker with a free place. Returns whether one got it.
fn start(p: &mut Round, watch: &mut issues::Watch, hub: &Hub) -> Result<bool> {
    if p.program.cloud.is_empty() {
        return Ok(false);
    }
    let (pool, state) = (p.pool, p.q.state);
    let offers = &p.progress.tracker.offers;
    let free = |number: u64, offer: &Offer| {
        let area = p.program.area(&offer.area);
        // What GitHub does not list yet can have come second.
        watch.found.contains_key(&number)
            && area.is_some_and(|area| offers.first(number, area).is_none())
            && offer.over.is_none()
            && offer.session.is_none()
            && !offer.taken()
    };
    let mut waiting = offers
        .jobs
        .iter()
        .filter(|(number, offer)| free(**number, offer))
        .peekable();
    if waiting.peek().is_none() {
        return Ok(false);
    }
    let mut ledger = Ledger::load(state)?;
    let Some((&number, offer)) =
        waiting.find(|(_, offer)| !ledger.sessions.contains_key(&offer.job))
    else {
        return Ok(false);
    };
    let job = offer.job.clone();
    let rests = |id: &String| {
        offers
            .resting
            .get(id)
            .is_some_and(|(until, _)| now() < *until)
    };
    let mut ids = p.program.cloud.clone();
    ids.retain(|id| !rests(id) && !watch.offers.errands.control.contains_key(id));
    prefer_included(pool, &mut ids);
    for id in ids {
        if !capped(pool, &id) {
            let rest = (now() + REST, hosted::PAID.to_owned());
            p.progress.tracker.offers.resting.insert(id, rest);
            continue;
        }
        let units = u64::from(pool.resources[&id].units);
        if !p.affords(units) || !has_room(p, &mut watch.offers.errands.meters, &mut ledger, &id) {
            continue;
        }
        // Somebody can have taken it since the issues were last read.
        if went_by(watch.at, LISTED, now()) {
            if watch.at > 0 {
                watch.next = None;
            }
            return Ok(false);
        }
        if let Err(error) = ready(pool, state, &id, &mut watch.offers.errands.readiness) {
            let why = (now() + REST, line(&error.to_string(), 300));
            p.progress.tracker.offers.resting.insert(id, why);
            continue;
        }
        let remote = pool.resources[&id]
            .target
            .as_ref()
            .filter(|t| needs_remote(&t.provider))
            .and_then(|_| configured_remote(hub));
        let maker = pool.resources[&id].target.as_ref();
        let maker = maker.map(|target| target.provider.clone());
        let mut start = None;
        let place = change(state, |ledger| {
            ensure!(!ledger.sessions.contains_key(&job), "job already reserved");
            let at = now();
            let group = ledger.stage_at(pool, from_ref(&id), at)?.pop();
            let place = (group.context("missing group")?, now() + SHIFT);
            ledger.sessions.insert(job.clone(), place.clone());
            start = Some(Start {
                job: job.clone(),
                worker: id.clone(),
                place,
                debit: ledger.usage.debit(pool, &id, at),
            });
            Ok(())
        });
        if place.is_err() {
            continue;
        }
        p.progress.granted += units;
        let offer = p.progress.tracker.offers.jobs.get_mut(&number);
        offer.context("missing job")?.session = Some(Session {
            worker: id.clone(),
            units,
            at: now(),
            looked: now(),
            remote,
            maker,
            ..Session::default()
        });
        // Written down before anything begins, so a crash starts no second one.
        p.save()?;
        let mut errand = send(p, hub, number, "start")?;
        errand.start = start;
        watch.offers.errands.control.insert(id, errand);
        return Ok(true);
    }
    Ok(false)
}

/// Whether a session can be started. That its name is in the program is the
/// operator's permission.
fn ready(
    pool: &Pool,
    state: &Path,
    id: &String,
    checked: &mut Map<health::Observation>,
) -> Result<()> {
    let billing = pool.groups[&pool.resources[id].group].billing.clone();
    let may = Permissions {
        all_in: false,
        allow: vec![billing],
        live: true,
    };
    health::authorize(pool, &may, id)?;
    if health::require(checked, &may, once(id)).is_err() {
        let seen = health::inspect(pool, state, &may, once(id));
        health::require(&seen, &may, once(id))?;
        *checked = seen;
    }
    Ok(())
}

fn needs_remote(maker: &str) -> bool {
    matches!(maker, "devin" | "grok")
}

fn configured_remote(hub: &Hub) -> Option<String> {
    let remote = hub
        .text(&["git", "remote", "get-url", hub.remote()], &[])
        .ok()?;
    public_remote(&remote)
}

fn decimal_digit(c: char) -> bool {
    // Python's \d matches Unicode decimal digits, not all numeric characters.
    const ZEROES: &[u32] = &[
        0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66, 0xde6,
        0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90,
        0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0,
        0xff10, 0x104a0, 0x10d30, 0x10d40, 0x11066, 0x110f0, 0x11136, 0x111d0, 0x112f0, 0x11450,
        0x114d0, 0x11650, 0x116c0, 0x116d0, 0x116da, 0x11730, 0x118e0, 0x11950, 0x11bf0, 0x11c50,
        0x11d50, 0x11da0, 0x11de0, 0x11f50, 0x16130, 0x16a60, 0x16ac0, 0x16b50, 0x16d70, 0x1ccf0,
        0x1e140, 0x1e2f0, 0x1e4f0, 0x1e5f1, 0x1e950, 0x1fbf0,
    ];
    let code = c as u32;
    c.is_ascii_digit()
        || (0x1d7ce..=0x1d7ff).contains(&code)
        || ZEROES.iter().any(|&zero| (zero..zero + 10).contains(&code))
}

fn public_remote(remote: &str) -> Option<String> {
    let path = if let Some((scheme, address)) = remote.split_once("://") {
        if !matches!(scheme, "http" | "https" | "ssh" | "git") {
            return None;
        }
        let (authority, path) = address.split_once('/')?;
        let host = match authority.split_once('@') {
            Some((user, host)) if !user.is_empty() => host,
            Some(_) => return None,
            None => authority,
        };
        let port = host.strip_prefix("github.com")?;
        if !port.is_empty() {
            let digits = port.strip_prefix(':')?;
            if digits.is_empty() || !digits.chars().all(decimal_digit) {
                return None;
            }
        }
        path
    } else {
        let (user, address) = remote.split_once('@')?;
        if user.is_empty() || user.contains(['/', ':']) {
            return None;
        }
        address.strip_prefix("github.com:")?
    };
    let path = path.strip_suffix('/').unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    let name = repo
        .strip_suffix(".git")
        .filter(|s| !s.is_empty())
        .unwrap_or(repo);
    let valid = |name: &str| {
        !matches!(name, "" | "." | "..")
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    (valid(owner) && valid(name)).then(|| format!("https://github.com/{path}"))
}

fn send(p: &Round, hub: &Hub, number: u64, action: &'static str) -> Result<Errand> {
    let offer = &p.progress.tracker.offers.jobs[&number];
    let session = offer.session.as_ref().context("missing session")?;
    // It can have left the pool since, and then nobody can be asked.
    let worker = p.pool.resources.get(&session.worker).cloned();
    let mut input = json!({});
    if action == "start" {
        let area = p.program.area(&offer.area).context("missing area")?;
        let target = worker.as_ref().and_then(|w| w.target.as_ref());
        let maker = &target.context("missing target")?.provider;
        let commit = p.tree.text(&["rev-parse", &hub.there()])?;
        let remote = if needs_remote(maker) {
            session
                .remote
                .as_deref()
                .and_then(public_remote)
                .unwrap_or_default()
        } else {
            hub.text(&["git", "remote", "get-url", hub.remote()], &[])?
        };
        input = json!({
            "title":offer.title, "task":offer.told(area, number, maker, hub.target(), &commit),
            "remote":remote, "commit":commit,
        });
    } else if worker
        .as_ref()
        .and_then(|w| w.target.as_ref())
        .is_some_and(|t| needs_remote(&t.provider))
    {
        let remote = match session.remote.as_deref() {
            Some(remote) => public_remote(remote),
            // Old sessions did not record where they started.
            None => configured_remote(hub),
        };
        if let Some(remote) = remote {
            input["remote"] = json!(remote);
        }
    }
    input["job"] = json!(offer.job);
    input["id"] = json!(session.id);
    input["folder"] = json!(p.dir.join("cloud").join(&session.worker));
    let old = Ledger::load(p.q.state)
        .ok()
        .and_then(|all| crate::rehearsal::fits(&all, p.pool, &session.worker));
    let run = spawn(move || {
        let mut worker = worker.context("missing worker")?;
        if let Some(old) = old {
            worker.command.extend(["--release".into(), old]);
        }
        worker.command.push(action.into());
        let input = serde_json::to_vec(&input)?;
        let out = transport::worker(&worker, Some((&input, ERRAND_MS)), None, None)?;
        ensure!(out.success, "no answer");
        let answer = transport::object::<Answer>(&out.stdout);
        answer.filter(|a| a.version == 1).context("odd answer")
    });
    Ok(Errand {
        number,
        action,
        run,
        start: None,
    })
}

/// Take in what a worker answered, waiting for it if asked to.
pub fn hear(p: &mut Round, errands: &mut Errands, wait: bool, hub: &Hub) -> Result<()> {
    let ready = |errand: &Errand| wait || errand.run.is_finished();
    let mut heard = Ok(());
    let done: Vec<_> = errands
        .control
        .iter()
        .filter(|(_, errand)| ready(errand))
        .map(|(worker, _)| worker.clone())
        .collect();
    for worker in done {
        if let Some(errand) = errands.control.remove(&worker) {
            heard = heard.and(receive(p, errand, hub));
        }
    }
    let done: Vec<_> = errands
        .looks
        .iter()
        .filter_map(|(&number, errand)| ready(errand).then_some(number))
        .collect();
    for number in done {
        if let Some(errand) = errands.looks.remove(&number) {
            heard = heard.and(receive(p, errand, hub));
        }
    }
    heard
}

fn receive(p: &mut Round, errand: Errand, hub: &Hub) -> Result<()> {
    let Errand {
        number,
        action,
        run,
        start,
    } = errand;
    // Without an answer nobody knows what it did.
    let said = run.join().ok().and_then(Result::ok).unwrap_or_default();
    let offers = &mut p.progress.tracker.offers;
    // While another session of that account runs, its maker may only have no place for one more.
    let full = start.as_ref().is_some_and(|start| {
        let own = |s: &Session| {
            let worker = p.pool.resources.get(&s.worker);
            worker.is_some_and(|worker| worker.group == start.place.0)
        };
        let mut sessions = offers.jobs.values().filter_map(|o| o.session.as_ref());
        sessions.any(|s| !s.over && s.acknowledged() && own(s))
    });
    let Some(offer) = offers.jobs.get_mut(&number) else {
        return Ok(());
    };
    let session = offer.session.as_mut().context("missing session")?;
    let (job, worker) = (offer.job.clone(), session.worker.clone());
    session.looked = now();
    session.waits = said.state == "waiting";
    session.pull = said.pull_request.or(session.pull.take());
    session.over = said.state == "ended";
    // The next one would fail in the same way, and cost as much.
    session.failed = action == "look" && session.over && said.failed && session.pull.is_none();
    if session.failed {
        let why = said.why.as_deref().unwrap_or("The session failed.");
        let why = (now() + REST, line(why, 300));
        offers.resting.insert(worker.clone(), why);
    }
    session.worked |= action == "look"
        && matches!(said.state.as_str(), "working" | "waiting" | "ended")
        && !session.failed;
    if action == "stop" {
        // Some makers have no way at all. Then it may go on, unless its own request was merged.
        session.by_hand = said.state == "by_hand"
            && session.acknowledged()
            && !session.landed(offer.done)
            && now() < session.at + SHIFT;
        // One without a name cannot be told to stop.
        let done = matches!(said.state.as_str(), "stopped" | "by_hand" | "ended")
            || !session.acknowledged();
        session.stops = if done { 0 } else { session.stops + 1 };
        session.over = !session.by_hand && (done || session.stops >= STOPS);
    }
    let left = session.over;
    if action == "start" && said.state == "started" {
        (session.id, session.url, session.unsaid) = (said.id, said.url, SAYS);
    } else if action == "start" {
        let why = said.why.as_deref();
        let why = why.unwrap_or("It did not say whether it started a session.");
        let rest = if full && said.state == "refused" {
            LOOK
        } else {
            REST
        };
        offers
            .resting
            .insert(worker.clone(), (now() + rest, line(why, 300)));
        if said.state == "refused"
            && said.id.is_none()
            && said.url.is_none()
            && session.id.is_none()
            && session.url.is_none()
            && session.pull.is_none()
            && let Some(start) = start
            && start.debit.units == session.units
            && start.job == job
            && start.worker == worker
        {
            let mut released = false;
            change(p.q.state, |ledger| {
                released = start.release(ledger);
                Ok(())
            })?;
            if released {
                p.progress.granted = p.progress.granted.saturating_sub(session.units);
                offer.session = None;
            }
        }
    }
    if left {
        change(p.q.state, |ledger| {
            ledger.sessions.remove(&job);
            Ok(())
        })?;
    }
    if action == "start" && said.state == "started" {
        say(p, number, hub)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::public_remote;

    #[test]
    fn a_hosted_remote_keeps_the_repository_but_not_the_authority_details() {
        for (remote, path) in [
            ("https://github.com/Owner/Repo", "Owner/Repo"),
            ("http://github.com:80/a/b.git/", "a/b.git"),
            ("ssh://git@github.com:22/a/b", "a/b"),
            ("git://github.com/a/b", "a/b"),
            ("git@github.com:a/b.git", "a/b.git"),
            ("https://user:synthetic@github.com/a/b.git", "a/b.git"),
            ("ssh://github.com:٢٢/a/b", "a/b"),
            ("https://github.com:99999/a/b", "a/b"),
            ("https://github.com/a/.git", "a/.git"),
            ("https://github.com/a/b.git.git", "a/b.git.git"),
            ("https://github.com/a_.-/b_-.", "a_.-/b_-."),
        ] {
            assert_eq!(
                public_remote(remote),
                Some(format!("https://github.com/{path}")),
                "{remote}"
            );
        }
    }

    #[test]
    fn malformed_hosted_remotes_are_not_turned_into_github_repositories() {
        for remote in [
            "https://@github.com/a/b",
            "https://user@@github.com/a/b",
            "https://one@two@github.com/a/b",
            "https://user/name@github.com/a/b",
            "@github.com:a/b",
            "one@two@github.com:a/b",
            "user:secret@github.com:a/b",
            "user/name@github.com:a/b",
            "github.com:a/b",
            "ftp://github.com/a/b",
            "https://evil.com/a/b",
            "https://github.com.evil.com/a/b",
            "https://github.com:abc/a/b",
            "https://github.com:/a/b",
            "https://github.com:²/a/b",
            "https://github.com:22:80/a/b",
            "https://github.com/:22/a/b",
            "https://github.com//b",
            "https://github.com/a/",
            "https://github.com/./b",
            "https://github.com/../b",
            "https://github.com/a/.",
            "https://github.com/a/..",
            "https://github.com/a/..git",
            "https://github.com/a/...git",
            "https://github.com/a/b/c",
            "https://github.com/a/b//",
            "https://github.com/a/b?x=synthetic",
            "https://github.com/a/b#synthetic",
            "https://github.com/a/b%20c",
        ] {
            assert_eq!(public_remote(remote), None, "{remote}");
        }
    }
}
