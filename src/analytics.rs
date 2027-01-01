//! Summaries of dispatches. The private reply map, source trees, mission text,
//! command arguments and conversation history are never decoded. Receipt heads
//! that have not changed are kept beside the runs, so a later report need not
//! read every record again. The records stay the source of the totals.
mod enrollment;
mod spend;

use crate::{
    flow,
    lead::{ASKS, REPEATS, acts::apart},
    models,
    prices::Used,
    spec::{Map, Pool, hash, identifier, read, unique_map},
    store::{now, record_head, replace, spread},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const DAY: u64 = 86_400;
// A factory of 100,000 jobs still has to see every run directory.
const DIRECTORY_LIMIT: usize = 131_072;
const RECORD_LIMIT: usize = 10_000;
const HEADS: &str = "analytics-heads.json";
const HEADS_VERSION: u8 = 2;
/// Fewer new runs than these are read again at each look. With so many, all that is kept is
/// written once more.
const UNSAVED: usize = 256;
const MAX_BODY: u64 = 8 * 1024 * 1024;
// Smallest valid JSON receipt has id, pool_sha256, status, units, and a plan event.
const MIN_BODY: u64 = 262;
const MAX_CALLS: u64 = 100_000;
const MAX_SERIES: usize = 1024;

#[derive(clap::Args)]
pub struct Options {
    /// Number of UTC calendar days to include, counting today.
    #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u16).range(1..=365))]
    days: u16,
    /// Include a row for each day.
    #[arg(long)]
    all: bool,
    /// Validate a proposed local run-enrollment draft. Never enroll or collect.
    #[arg(long, conflicts_with_all = ["days", "all"])]
    pub(crate) check_run_enrollment: bool,
}

// Projection of record.json. Unknown fields, including replies, are skipped by
// serde. No part of the projection is serialized directly into the report.
#[derive(Deserialize, Serialize)]
struct Receipt {
    id: String,
    pool_sha256: String,
    #[serde(default)]
    action: String,
    status: String,
    units: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    candidate_sha256: Option<String>,
    events: Vec<Event>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Event {
    seq: usize,
    run: String,
    at: u64,
    event: String,
    detail: Detail,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct Detail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pool_sha256: Option<String>,
    /// The job that this one is a smaller piece of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    piece_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    family: Option<String>,
    step: u8,
    role: String,
    worker: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    workers: Vec<String>,
    writer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original_writer: Option<String>,
    units: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    passed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    changed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    added: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    removed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snapshot_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    used: Vec<Used>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    fast: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stage: Option<String>,
    #[serde(
        default,
        deserialize_with = "unique_map",
        skip_serializing_if = "Map::is_empty"
    )]
    groups: Map<String>,
    #[serde(
        default,
        deserialize_with = "unique_map",
        skip_serializing_if = "Map::is_empty"
    )]
    billing: Map<String>,
    #[serde(
        default,
        deserialize_with = "unique_map",
        skip_serializing_if = "Map::is_empty"
    )]
    worker_units: Map<u32>,
}

impl Detail {
    /// What the call took, also one whose answer was no use. The parts say it best.
    fn all_tokens(&self) -> Option<u64> {
        let parts = self.used.iter().filter_map(|used| used.clone().clean());
        let told = parts.map(|used| used.tokens()).reduce(u64::saturating_add);
        told.or(self.tokens.map(u64::from))
    }
}

fn digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone)]
struct Route {
    worker: String,
    group: Option<String>,
    billing: Option<String>,
    model: Option<String>,
}

struct Call {
    route: Route,
    family: Option<String>,
    ended: Option<Event>,
    /// Its run is over, and nobody wrote down how it ended.
    gone: bool,
    check: Option<Detail>,
    at: u64,
    writer: bool,
    units: Option<u64>,
    // A legacy parallel dispatch records the total, but not the split.
    // Charge that amount once to overall totals, never to a guessed worker.
    unsplit: u64,
    handoff: bool,
    source: Option<Route>,
    outcome: Option<Outcome>,
    tokens: Option<u64>,
    elapsed: Option<u32>,
    previous: bool,
    verified: bool,
    /// The job that its job is a smaller piece of. Only that one is a finished change.
    piece_of: Option<String>,
}

/// What a job that was split brought in the end. Its pieces have the calls.
#[derive(Clone, Default)]
struct Whole {
    at: u64,
    added: Option<u64>,
    removed: Option<u64>,
}

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Reply,
    Quota,
    Rejected,
    Unknown,
}

impl Detail {
    fn attribution(&self, pool: Option<&Pool>) -> Result<Vec<(Route, Option<u64>)>> {
        let count = self.workers.len();
        ensure!((1..=16).contains(&count) && (1..=8).contains(&self.step));
        ensure!(self.role == "reader" || (self.role == "writer" && count == 1));
        ensure!((count as u64..=count as u64 * u64::from(u32::MAX)).contains(&self.units));
        self.family.as_deref().map_or(Ok(()), identifier)?;
        for key in self
            .groups
            .keys()
            .chain(self.billing.keys())
            .chain(self.worker_units.keys())
        {
            ensure!(self.workers.contains(key));
        }
        let mut rows = Vec::with_capacity(count);
        let mut total = 0;
        for (index, worker) in self.workers.iter().enumerate() {
            identifier(worker)?;
            ensure!(!self.workers[..index].contains(worker));
            let current = pool
                .map(|p| p.resources.get(worker).context("worker"))
                .transpose()?;
            let group = self
                .groups
                .get(worker)
                .or_else(|| current.map(|r| &r.group));
            if let Some(group) = group {
                identifier(group)?;
                ensure!(current.is_none_or(|r| r.group == *group));
            }
            let paid = pool.and_then(|p| Some(&p.groups.get(group?)?.billing));
            let billing = self.billing.get(worker).or(paid);
            if let Some(billing) = billing {
                ensure!(paid.is_none_or(|p| p == billing));
            }
            let units = if !self.worker_units.is_empty() {
                let units = *self.worker_units.get(worker).context("units")?;
                ensure!(units > 0 && current.is_none_or(|r| r.units == units));
                Some(u64::from(units))
            } else if let Some(r) = current {
                Some(u64::from(r.units))
            } else if count == 1 {
                Some(self.units)
            } else {
                None
            };
            total += units.unwrap_or_default();
            rows.push((
                Route {
                    worker: worker.clone(),
                    group: group.cloned(),
                    billing: billing.cloned(),
                    model: None,
                },
                units,
            ));
        }
        ensure!(total == 0 || total == self.units);
        Ok(rows)
    }
}

impl Receipt {
    fn whole(&self) -> Option<Whole> {
        let split = self.action == "split" && self.status == "verified";
        let check = self.events.last().filter(|e| split && e.event == "check")?;
        Some(Whole {
            at: check.at,
            added: check.detail.added,
            removed: check.detail.removed,
        })
    }

    // Validate each run before mutating any aggregates. A dispatch accounts
    // for each worker once. Only the matching writer's joined reply can own
    // the subsequent check, including a same-step retry after a quota stop.
    fn calls(&self, id: &str, pool: &Pool, revision: &str) -> Result<Vec<Call>> {
        ensure!(self.id == id && digest(&self.pool_sha256));
        ensure!(matches!(
            self.status.as_str(),
            "running"
                | "paused"
                | "uncertain"
                | "held"
                | "abandoned"
                | "verified"
                | "failed"
                | "already_passing"
        ));
        ensure!(self.events.first().is_some_and(|e| e.event == "plan"));
        let piece_of = self.events[0].detail.piece_of.clone();
        let mut calls: Vec<Call> = Vec::new();
        let mut batch: Option<(usize, &Detail)> = None;
        let mut writer: Option<(usize, u8)> = None;
        let mut prior: Option<usize> = None;
        let mut transfer: Option<&Detail> = None;
        let mut pool_was = None;
        let mut active = None;
        let mut charged = 0_u64;
        let mut verified = false;
        for (seq, event) in self.events.iter().enumerate() {
            ensure!(event.seq == seq && event.run == id && event.at > 0 && !verified);
            let d = &event.detail;
            match event.event.as_str() {
                "pool_changed" | "plan" if event.event == "pool_changed" || seq == 0 => {
                    let sha = d
                        .pool_sha256
                        .as_deref()
                        .filter(|s| digest(s))
                        .context("pool")?;
                    pool_was = Some(sha);
                    active = (sha == revision).then_some(pool);
                }
                "handoff" => {
                    ensure!(batch.is_none() && writer.is_none() && transfer.is_none());
                    identifier(&d.writer)?;
                    transfer = Some(d);
                }
                "dispatch" => {
                    ensure!(batch.is_none() && writer.is_none());
                    let rows = d.attribution(active)?;
                    batch = Some((calls.len(), d));
                    charged = charged.checked_add(d.units).context("units")?;
                    for (i, (route, units)) in rows.into_iter().enumerate() {
                        let is_writer = d.role == "writer";
                        let handoff = transfer.take();
                        let mut source = None;
                        if let Some(h) = handoff {
                            ensure!(is_writer && h.writer == route.worker && h.step == d.step);
                            let last = prior.take();
                            if let Some(original) = &h.original_writer {
                                identifier(original)?;
                                if *original != route.worker {
                                    source = calls
                                        .iter()
                                        .rfind(|c| c.writer && c.route.worker == *original)
                                        .map(|c| c.route.clone());
                                    if source.is_none() {
                                        let current = active
                                            .map(|p| p.resources.get(original).context("worker"))
                                            .transpose()?;
                                        source = Some(Route {
                                            worker: original.clone(),
                                            group: current.map(|r| r.group.clone()),
                                            billing: None,
                                            model: None,
                                        });
                                    }
                                }
                            } else {
                                let last = last.map(|i: usize| &calls[i].route);
                                source = last.filter(|r| r.worker != route.worker).cloned();
                            }
                        }
                        if is_writer {
                            prior = Some(calls.len());
                        }
                        calls.push(Call {
                            route,
                            family: d.family.clone(),
                            ended: None,
                            gone: false,
                            check: None,
                            at: event.at,
                            writer: is_writer,
                            units,
                            unsplit: if i == 0 && units.is_none() {
                                d.units
                            } else {
                                0
                            },
                            handoff: handoff.is_some(),
                            source,
                            outcome: None,
                            tokens: None,
                            elapsed: None,
                            previous: active.is_none(),
                            verified: false,
                            piece_of: piece_of.clone(),
                        });
                    }
                }
                "reply" | "quota_paused" | "unknown" | "edit_rejected" | "proposal_rejected"
                | "worker_stopped" | "dispatch_declined" | "asked" => {
                    let (start, dispatch) = batch.context("missing dispatch")?;
                    ensure!(
                        d.step == dispatch.step
                            && (d.role == dispatch.role
                                || (event.event == "unknown" && d.role.is_empty()))
                    );
                    let call = calls[start..]
                        .iter_mut()
                        .find(|c| c.route.worker == d.worker)
                        .context("unexpected worker")?;
                    ensure!(call.outcome.is_none());
                    call.route.model = d.model.as_deref().and_then(models::name::id);
                    call.tokens = d.all_tokens();
                    call.ended = Some(event.clone());
                    call.outcome = Some(match event.event.as_str() {
                        "reply" => {
                            call.elapsed = d.elapsed_ms;
                            Outcome::Reply
                        }
                        "quota_paused" => Outcome::Quota,
                        "unknown" => Outcome::Unknown,
                        _ => Outcome::Rejected,
                    });
                }
                "joined" => {
                    let (start, dispatch) = batch.take().context("missing dispatch")?;
                    ensure!(d.step == dispatch.step && d.role == dispatch.role);
                    let one = calls.len() == start + 1;
                    for call in &mut calls[start..] {
                        ensure!(call.outcome.is_some());
                        if one && matches!(call.outcome, Some(Outcome::Reply | Outcome::Unknown)) {
                            call.elapsed = call.elapsed.or(d.elapsed_ms);
                            if call.outcome == Some(Outcome::Reply) && call.writer {
                                writer = Some((start, d.step));
                            }
                        }
                    }
                }
                // It asks to look something up, so this reply is not the one that is checked.
                "looked" => {
                    let (_, step) = writer.take().context("unbound look")?;
                    ensure!(step == d.step);
                }
                "check" => {
                    // Nobody wrote a job that was put together from smaller ones.
                    let whole = self.action == "split" && calls.is_empty();
                    verified = d.passed.context("invalid check")?;
                    if verified {
                        ensure!(
                            d.changed == Some(true)
                                && d.snapshot_sha256.as_deref().is_some_and(digest)
                                && d.snapshot_sha256 == self.candidate_sha256
                        );
                    }
                    if !whole {
                        let (index, step) = writer.take().context("unbound check")?;
                        ensure!(step == d.step);
                        let call = &mut calls[index];
                        call.check = Some(d.clone());
                        call.verified |= verified;
                    }
                }
                _ => {}
            }
        }
        ensure!(
            verified == (self.status == "verified")
                && self.candidate_sha256.is_some() == verified
                && pool_was == Some(self.pool_sha256.as_str())
        );
        ensure!(charged == self.units);
        let open = ["running", "paused", "uncertain", "held"];
        if !open.contains(&self.status.as_str()) {
            for call in calls.iter_mut().filter(|c| c.ended.is_none()) {
                call.gone = true;
            }
        }
        Ok(calls)
    }
}

#[derive(Default, Serialize)]
struct Stats {
    runs: u64,
    writer_runs: u64,
    reader_runs: u64,
    calls: u64,
    writer_calls: u64,
    reader_calls: u64,
    replies: u64,
    units: u64,
    checks: u64,
    verified: u64,
    handoffs: u64,
    handoffs_in: u64,
    handoffs_out: u64,
    quota_pauses: u64,
    rejected: u64,
    uncertain: u64,
    previous_calls: u64,
    tokens: u64,
    token_samples: u64,
    latency_samples: u64,
    p50_ms: Option<u32>,
    p95_ms: Option<u32>,
    #[serde(skip)]
    samples: Vec<u32>,
    // Runs are processed one at a time. The last nonzero serial in each
    // bucket deduplicates retries and members of the same reader team.
    #[serde(skip)]
    last: [usize; 3],
    /// Jobs that were split and had one of these calls. Each is one job, however many pieces
    /// it has.
    #[serde(skip)]
    split: BTreeSet<String>,
}

impl Stats {
    fn add(&mut self, serial: usize, c: &Call, overall: bool) {
        if let Some(whole) = &c.piece_of {
            // Its pieces have only a writer.
            let new = c.writer && self.split.insert(whole.clone());
            self.runs += u64::from(new);
            self.writer_runs += u64::from(new);
        } else {
            if self.last[0] != serial {
                self.runs += 1;
                self.last[0] = serial;
            }
            let role = if c.writer { 1 } else { 2 };
            if self.last[role] != serial {
                self.writer_runs += u64::from(c.writer);
                self.reader_runs += u64::from(!c.writer);
                self.last[role] = serial;
            }
        }
        self.calls += 1;
        self.writer_calls += u64::from(c.writer);
        self.reader_calls += u64::from(!c.writer);
        self.replies += u64::from(c.outcome == Some(Outcome::Reply));
        self.units += c.units.unwrap_or_default();
        if overall {
            self.units += c.unsplit;
            self.handoffs_out += u64::from(c.source.is_some());
        }
        // The check of a piece only says that it changed something.
        if c.piece_of.is_none() {
            self.checks += u64::from(c.check.is_some());
            self.verified += u64::from(c.verified);
        }
        self.handoffs += u64::from(c.handoff);
        self.handoffs_in += u64::from(c.handoff);
        self.quota_pauses += u64::from(c.outcome == Some(Outcome::Quota));
        self.rejected += u64::from(c.outcome == Some(Outcome::Rejected));
        self.uncertain += u64::from(c.outcome == Some(Outcome::Unknown));
        self.previous_calls += u64::from(c.previous);
        if let Some(tokens) = c.tokens {
            self.token_samples += 1;
            self.tokens += tokens;
        }
        if let Some(ms) = c.elapsed {
            self.samples.push(ms);
        }
    }

    /// `wholes` are the split jobs that passed in the end.
    fn finish(&mut self, wholes: &Map<Whole>) {
        let passed = self.split.iter().filter(|id| wholes.contains_key(*id));
        let passed = passed.count() as u64;
        self.checks += passed;
        self.verified += passed;
        let mut samples = std::mem::take(&mut self.samples);
        if !samples.is_empty() {
            samples.sort_unstable();
            self.latency_samples = samples.len() as u64;
            let rank = |p: usize| samples[(samples.len() * p).div_ceil(100) - 1];
            self.p50_ms = Some(rank(50));
            self.p95_ms = Some(rank(95));
        }
    }
}

#[derive(Default, Serialize)]
struct Coverage {
    records: usize,
    reads: usize,
    unreadable: usize,
    truncated: bool,
    ungrouped_calls: u64,
    unmodeled_calls: u64,
    unattributed_units: u64,
}

#[derive(Serialize)]
struct Day {
    day_start: u64,
    #[serde(flatten)]
    stats: Stats,
}

#[derive(Default, Serialize)]
struct Report {
    version: u8,
    as_of: u64,
    since: u64,
    days: u16,
    pool_sha256: String,
    workload: Stats,
    current: Stats,
    previous: Stats,
    lead: Stats,
    workers: Map<Stats>,
    groups: Map<Stats>,
    models: Map<Stats>,
    trend: Vec<Day>,
    coverage: Coverage,
    #[serde(skip)]
    spend: spend::Spend,
    #[serde(skip)]
    wholes: Map<Whole>,
}

/// A row of a table, unless the table is full.
fn row<'a, K: Ord, T: Default>(
    table: &'a mut BTreeMap<K, T>,
    key: K,
    full: &mut bool,
) -> Option<&'a mut T> {
    let room = table.len() < MAX_SERIES || table.contains_key(&key);
    *full |= !room;
    room.then(|| table.entry(key).or_default())
}

impl Report {
    fn new(pool: &Pool, days: u16) -> Result<Self> {
        let as_of = now();
        let since = (as_of / DAY + 1).saturating_sub(u64::from(days)) * DAY;
        Ok(Self {
            version: 1,
            as_of,
            since,
            days,
            pool_sha256: hash(pool)?,
            trend: (0..days)
                .map(|i| Day {
                    day_start: since + u64::from(i) * DAY,
                    stats: Stats::default(),
                })
                .collect(),
            ..Self::default()
        })
    }

    fn rows(&mut self, route: &Route, mut f: impl FnMut(&mut Stats)) {
        for (map, id) in [
            (&mut self.workers, Some(&route.worker)),
            (&mut self.groups, route.group.as_ref()),
            (&mut self.models, route.model.as_ref()),
        ] {
            let Some(id) = id else { continue };
            row(map, id.clone(), &mut self.coverage.truncated).map(&mut f);
        }
    }

    fn include(&mut self, calls: Vec<Call>, earlier: &[Call], lead: bool) {
        self.coverage.records += 1;
        let serial = self.coverage.records;
        self.spend
            .add(&calls, earlier, lead, &mut self.coverage.truncated);
        for c in &calls {
            if lead {
                self.lead.add(serial, c, true);
                continue;
            }
            self.workload.add(serial, c, true);
            let revision = if c.previous {
                &mut self.previous
            } else {
                &mut self.current
            };
            revision.add(serial, c, true);
            let day = ((c.at - self.since) / DAY) as usize;
            self.trend[day].stats.add(serial, c, true);
            self.coverage.ungrouped_calls += u64::from(c.route.group.is_none());
            self.coverage.unmodeled_calls += u64::from(c.route.model.is_none());
            self.coverage.unattributed_units += c.unsplit;
            self.rows(&c.route, |s| s.add(serial, c, false));
            if let Some(source) = &c.source {
                self.rows(source, |s| s.handoffs_out += 1);
            }
        }
    }

    fn finalize(mut self) -> Result<Value> {
        for day in &mut self.trend {
            // It passed on one day, and its pieces can have taken more.
            let own = |whole: &Whole| whole.at / DAY * DAY == day.day_start;
            let mut wholes = self.wholes.clone();
            wholes.retain(|_, whole| own(whole));
            day.stats.finish(&wholes);
        }
        for stats in [
            &mut self.workload,
            &mut self.current,
            &mut self.previous,
            &mut self.lead,
        ]
        .into_iter()
        .chain(self.workers.values_mut())
        .chain(self.groups.values_mut())
        .chain(self.models.values_mut())
        {
            stats.finish(&self.wholes);
        }
        Ok(serde_json::to_value(self)?)
    }
}

#[derive(Deserialize, Serialize)]
struct Head {
    saved: u64,
    nanos: u32,
    len: u64,
    receipt: Receipt,
}

#[derive(Default, Deserialize)]
struct Heads {
    version: u8,
    runs: Map<Head>,
    /// Whether it has a line for each run. An older Spool wrote it in one piece.
    #[serde(skip)]
    lines: bool,
}

fn stamp(saved: SystemTime) -> (u64, u32) {
    let part = saved.duration_since(UNIX_EPOCH).unwrap_or_default();
    (part.as_secs(), part.subsec_nanos())
}

/// The first line of that file. Then comes one for each run, the last saved first, so that a
/// look reads no more of it than its days take. An older Spool reads it as one JSON object.
fn heads_begin() -> String {
    format!("{{\"version\":{HEADS_VERSION},\"runs\":{{")
}

/// What is kept of the runs that were saved from then on.
fn load_heads(state: &Path, from: u64) -> Heads {
    let path = state.join(HEADS);
    if let Some(runs) = head_lines(&path, from) {
        return Heads {
            version: HEADS_VERSION,
            runs,
            lines: true,
        };
    }
    let heads: Heads = read(&path).unwrap_or_default();
    if heads.version == HEADS_VERSION {
        heads
    } else {
        Heads::default()
    }
}

fn head_lines(path: &Path, from: u64) -> Option<Map<Head>> {
    let file = BufReader::with_capacity(1 << 16, fs::File::open(path).ok()?);
    let mut lines = file.lines().map_while(std::result::Result::ok);
    let mut size = lines.next().filter(|line| *line == heads_begin())?.len();
    let mut runs = Map::new();
    for line in lines {
        size += line.len();
        let row = line.strip_suffix(',').unwrap_or(&line);
        // The last line only closes the object. After a damaged one the records are read.
        let row = serde_json::from_str::<Map<Head>>(&format!("{{{row}}}"));
        let Some((id, head)) = row.ok().and_then(|mut row| row.pop_first()) else {
            break;
        };
        if head.saved < from {
            break;
        }
        runs.insert(id, head);
    }
    crate::io_counts::read(size);
    Some(runs)
}

/// The file is as large as all runs of the longest look together, and a factory at work has
/// a new one at each look. So it is written once many are new. The others only cost time,
/// because a record that is not in here is read again.
fn keep_heads(state: &Path, heads: Heads, new: Map<Head>) -> Result<()> {
    if heads.lines && new.len() < UNSAVED {
        return Ok(());
    }
    // A short look leaves what a longer one found, as far as any look can ask for it.
    let mut runs = match heads.lines {
        true => load_heads(state, 0).runs,
        false => heads.runs,
    };
    runs.extend(new);
    let (dir, oldest) = (state.join("runs"), now().saturating_sub(366 * DAY));
    runs.retain(|id, head| head.saved >= oldest && dir.join(id).is_dir());
    let mut runs: Vec<_> = runs.into_iter().collect();
    runs.sort_by_key(|(_, head)| std::cmp::Reverse((head.saved, head.nanos)));
    runs.truncate(RECORD_LIMIT);
    let row = |(id, head): &(String, Head)| -> Result<String> {
        let id = serde_json::to_string(id)?;
        Ok(format!("{id}:{}", serde_json::to_string(head)?))
    };
    let rows: Vec<_> = runs.iter().map(row).collect::<Result<_>>()?;
    let text = format!("{}\n{}\n}}}}\n", heads_begin(), rows.join(",\n"));
    // A stopped write leaves the previous file, or none. Totals never come
    // from a half-written summary: a bad file is ignored and the records read.
    let mut file = tempfile::NamedTempFile::new_in(state)?;
    file.write_all(text.as_bytes())?;
    crate::io_counts::written(text.len());
    replace(file, &state.join(HEADS))
}

// Prioritize the most recently updated records only when scan limits matter.
// The actual reporting window always uses dispatch times from the events.
fn scan(report: &mut Report, pool: &Pool, state: &Path) -> Result<()> {
    let runs = state.join("runs");
    // Looking up runs needs access to the state directory, not to runs itself,
    // so a failed lookup names the state directory.
    for dir in [state, &runs] {
        match dir.symlink_metadata() {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            meta => {
                let meta = meta.with_context(|| {
                    format!(
                        "could not read {}. Check its permissions, then retry",
                        state.display()
                    )
                })?;
                ensure!(
                    !meta.is_symlink(),
                    "{} is a symbolic link, not a directory. Replace it with its target, then retry",
                    dir.display()
                );
                ensure!(
                    meta.is_dir(),
                    "{} is not a directory. Move it, then retry",
                    dir.display()
                );
            }
        }
    }
    // A run is saved after each of its calls, so one last saved before the window
    // has no call in it. The extra day is for a clock that was set back.
    let from = report.since.saturating_sub(DAY);
    let floor = SystemTime::UNIX_EPOCH + Duration::from_secs(from);
    let entries = fs::read_dir(&runs).with_context(|| {
        format!(
            "could not read {}. Check its permissions, then retry",
            runs.display()
        )
    })?;
    let mut entries: Vec<_> = entries.take(DIRECTORY_LIMIT + 1).collect();
    report.coverage.truncated = entries.len() > DIRECTORY_LIMIT;
    entries.truncate(DIRECTORY_LIMIT);
    let found = spread(&entries, |entry| -> Result<_> {
        let entry = entry.as_ref().ok().context("entry")?;
        let id = entry.file_name().into_string().ok().context("invalid id")?;
        identifier(&id)?;
        ensure!(entry.file_type()?.is_dir());
        let meta = entry.path().join("record.json").symlink_metadata()?;
        ensure!(meta.is_file());
        let saved = meta.modified()?;
        if saved < floor {
            return Ok(None);
        }
        ensure!(meta.len() <= MAX_BODY);
        let min = MIN_BODY + 2 * id.len() as u64;
        let intact = meta.len() >= min;
        #[cfg(unix)]
        let intact = intact && std::os::unix::fs::MetadataExt::nlink(&meta) == 1;
        Ok(Some((
            std::cmp::Reverse(saved),
            id,
            intact,
            meta.len(),
            stamp(saved),
        )))
    });
    let mut records = Vec::new();
    for row in found {
        match row {
            Ok(row) => records.extend(row),
            Err(_) => report.coverage.unreadable += 1,
        }
    }
    records.sort_unstable();
    report.coverage.truncated |= records.len() > RECORD_LIMIT;
    records.truncate(RECORD_LIMIT);
    let (since, as_of) = (report.since, report.as_of);
    let revision = report.pool_sha256.clone();
    let heads = load_heads(state, from);
    let mut new = Map::new();
    // Don't leak parse diagnostics, raw identifiers or filesystem paths.
    // Open in priority order. The receipt that crosses the call cap is opened,
    // and every later receipt stays closed.
    for (_, id, intact, len, saved) in &records {
        if report.workload.calls + report.lead.calls >= MAX_CALLS {
            report.coverage.truncated = true;
            break;
        }
        if !*intact {
            report.coverage.unreadable += 1;
            continue;
        }
        let row = (|| -> Result<_> {
            let dir = runs.join(id);
            ensure!(dir.symlink_metadata()?.is_dir());
            let cached = heads.runs.get(id).filter(|head| {
                head.len == *len && (head.saved, head.nanos) == *saved && head.receipt.id == *id
            });
            report.coverage.reads += 1;
            let unsaved: Option<Receipt> = match cached {
                Some(_) => None,
                None => Some(record_head(&dir.join("record.json"), MAX_BODY)?),
            };
            let receipt = unsaved.as_ref().or(cached.map(|head| &head.receipt));
            let receipt = receipt.context("receipt")?;
            let calls = receipt.calls(id, pool, &revision)?.into_iter();
            let whole = receipt.whole().filter(|w| (since..=as_of).contains(&w.at));
            let (calls, earlier): (Vec<_>, Vec<_>) =
                calls.partition(|c| (since..=as_of).contains(&c.at));
            if report.workload.calls + report.lead.calls + calls.len() as u64 > MAX_CALLS {
                return Ok(None);
            }
            // This only decides where calls in the window are counted.
            let lead = match calls.first() {
                None => false,
                Some(call) => leads(&dir, id, call.family.as_deref())?,
            };
            Ok(Some((calls, earlier, lead, whole, unsaved)))
        })();
        match row {
            Ok(Some((calls, earlier, lead, whole, unsaved))) => {
                let job = id.strip_prefix("q-").unwrap_or(id);
                report.wholes.extend(whole.map(|w| (job.to_owned(), w)));
                let head = |receipt| Head {
                    saved: saved.0,
                    nanos: saved.1,
                    len: *len,
                    receipt,
                };
                new.extend(unsaved.map(|receipt| (id.clone(), head(receipt))));
                report.include(calls, &earlier, lead);
            }
            Ok(None) => {
                report.coverage.truncated = true;
                break;
            }
            Err(_) => report.coverage.unreadable += 1,
        }
    }
    // Without it the next look only takes longer.
    let _ = keep_heads(state, heads, new);
    Ok(())
}

/// Whether this run is a turn of the leader and no job. A person can give a run of their
/// own such a name.
pub(crate) fn leads(dir: &Path, id: &str, family: Option<&str>) -> Result<bool> {
    if apart(id) {
        return Ok(family.is_none_or(|family| [ASKS, REPEATS].contains(&family)));
    }
    match dir.join("lead.json").symlink_metadata() {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        meta => {
            ensure!(meta?.is_file());
            Ok(true)
        }
    }
}

/// What the last 24 hours cost, in words. A day of the report begins at midnight
/// UTC, which can be the middle of a person's day.
pub(crate) fn last_day(pool: &Pool, state: &Path) -> Result<String> {
    let mut report = Report::new(pool, 1)?;
    report.since = report.as_of + 1 - DAY;
    scan(&mut report, pool, state)?;
    Ok(report.spend.summary())
}

pub(crate) fn check_run_enrollment(pool: &Path) -> Value {
    enrollment::check(pool)
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let mut report = Report::new(pool, opts.days)?;
    scan(&mut report, pool, state)?;
    let truncated = report.coverage.truncated;
    let unreadable = report.coverage.unreadable;
    let spend = std::mem::take(&mut report.spend);
    let spend = spend.report(state, &report.wholes, opts.all);
    let stills = crate::still::ended(state, report.since);
    let mut report = report.finalize()?;
    report["spend"] = spend;
    // Always the last day, because they say what is slow now.
    let requests = flow::requests::report(state);
    let (mut way, places) = (flow::report(state), flow::places::report(state)?);
    let longest = way["longest"].as_str();
    if let Some(does) = longest.and_then(|part| crate::queue::improve::does(state, part)) {
        way["does"] = does.into();
    }
    let note = truncated.then_some(if opts.days > 1 {
        "Report was truncated; narrow --days for complete counts."
    } else {
        "Report was truncated even at --days 1; counts are partial."
    });
    let skipped = (unreadable > 0).then(|| {
        let word = if unreadable == 1 {
            "receipt was"
        } else {
            "receipts were"
        };
        format!(
            "{unreadable} unreadable {word} skipped. Repair each one or move it out of the runs directory, then retry."
        )
    });
    let says = [
        way["says"].as_str(),
        way["does"].as_str(),
        requests["says"].as_str(),
        places["says"].as_str(),
        note,
        skipped.as_deref(),
    ];
    let says = says.into_iter().flatten().collect::<Vec<_>>().join(" ");
    if !says.is_empty() {
        report["says"] = says.into();
    }
    (report["way"], report["places"]) = (way, places);
    report["requests"] = requests;
    report["stills"] = stills.into();
    if !opts.all {
        report.as_object_mut().map(|row| row.remove("trend"));
        report["more"] = "trend with --all".into();
    }
    Ok(report)
}
