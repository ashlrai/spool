//! Read-only summaries of dispatches. The private reply map, source trees,
//! mission text, command arguments and conversation history are never decoded.
mod spend;

use crate::{
    flow, init,
    prices::Used,
    spec::{Map, Pool, hash, identifier, unique_map},
    store::{now, record_head, spread},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

const DAY: u64 = 86_400;
const DIRECTORY_LIMIT: usize = 65_536;
const RECORD_LIMIT: usize = 10_000;
const MAX_BODY: u64 = 8 * 1024 * 1024;
const MAX_CALLS: u64 = 100_000;
const MAX_SERIES: usize = 1024;
const READ_BATCH: usize = 16;

#[derive(clap::Args)]
pub struct Options {
    /// Number of UTC calendar days to include, counting today.
    #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u16).range(1..=365))]
    days: u16,
    /// Include a row for each day.
    #[arg(long)]
    all: bool,
}

// Projection of record.json. Unknown fields, including replies, are skipped by
// serde. No part of the projection is serialized directly into the report.
#[derive(Deserialize)]
struct Receipt {
    id: String,
    pool_sha256: String,
    status: String,
    units: u64,
    #[serde(default)]
    live: bool,
    candidate_sha256: Option<String>,
    events: Vec<Event>,
}

#[derive(Clone, Deserialize)]
struct Event {
    seq: usize,
    run: String,
    at: u64,
    event: String,
    detail: Detail,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Detail {
    pool_sha256: Option<String>,
    family: Option<String>,
    step: u8,
    role: String,
    worker: String,
    workers: Vec<String>,
    writer: String,
    original_writer: Option<String>,
    units: u64,
    tokens: Option<u32>,
    elapsed_ms: Option<u32>,
    passed: Option<bool>,
    changed: Option<bool>,
    added: Option<u64>,
    removed: Option<u64>,
    snapshot_sha256: Option<String>,
    used: Vec<Used>,
    model: Option<String>,
    effort: Option<String>,
    fast: bool,
    #[serde(deserialize_with = "unique_map")]
    groups: Map<String>,
    #[serde(deserialize_with = "unique_map")]
    billing: Map<String>,
    #[serde(deserialize_with = "unique_map")]
    models: Map<String>,
    #[serde(deserialize_with = "unique_map")]
    worker_units: Map<u32>,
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
    tokens: Option<u32>,
    elapsed: Option<u32>,
    verified: bool,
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
            .chain(self.models.keys())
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
            let model = self.models.get(worker);
            ensure!(model.is_none_or(|id| crate::models::clean_id(id)));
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
                    model: model.cloned(),
                },
                units,
            ));
        }
        ensure!(total == 0 || total == self.units);
        Ok(rows)
    }
}

impl Receipt {
    fn qualification(&self, control_hash: &str) -> bool {
        if !self.live || !self.id.strip_prefix("model-").is_some_and(digest) {
            return false;
        }
        let mut dispatches = self.events.iter().filter(|e| e.event == "dispatch");
        let Some(dispatch) = dispatches.next() else {
            return false;
        };
        let d = &dispatch.detail;
        // A quota stop can be followed by a retry of the same dispatch.
        let repeated = dispatches.all(|e| {
            let r = &e.detail;
            (r.step, &r.role, &r.models, &r.family) == (d.step, &d.role, &d.models, &d.family)
        });
        repeated
            && d.role == "writer"
            && d.models.len() == 1
            && match &d.family {
                Some(family) => family == "model-qualification",
                // Older qualifications can be identified by the exact
                // bundled control. A user-supplied ID prefix is insufficient.
                None => self.events.iter().any(|e| {
                    e.event == "baseline"
                        && e.detail.snapshot_sha256.as_deref() == Some(control_hash)
                }),
            }
    }

    // Validate each run before mutating any aggregates. A dispatch accounts
    // for each worker once. Only the matching writer's joined reply can own
    // the subsequent check, including a same-step retry after a quota stop.
    fn calls(&self, id: &str, pool: Option<&Pool>) -> Result<Vec<Call>> {
        ensure!(self.id == id && digest(&self.pool_sha256));
        ensure!(matches!(
            self.status.as_str(),
            "running"
                | "paused"
                | "uncertain"
                | "abandoned"
                | "verified"
                | "failed"
                | "already_passing"
        ));
        let first = self.events.first().context("plan")?;
        let mut pools = self.events.iter().rev();
        let pool_was = pools.find(|e| e.event == "pool_changed").unwrap_or(first);
        ensure!(
            first.event == "plan"
                && pool_was.detail.pool_sha256.as_ref() == Some(&self.pool_sha256)
        );
        let mut calls: Vec<Call> = Vec::new();
        let mut batch: Option<(usize, &Detail)> = None;
        let mut writer: Option<(usize, u8)> = None;
        let mut prior: Option<Route> = None;
        let mut transfer: Option<&Detail> = None;
        let mut charged = 0_u64;
        let mut verified = false;
        for (seq, event) in self.events.iter().enumerate() {
            ensure!(event.seq == seq && event.run == id && event.at > 0 && !verified);
            let d = &event.detail;
            match event.event.as_str() {
                "handoff" => {
                    ensure!(batch.is_none() && writer.is_none() && transfer.is_none());
                    identifier(&d.writer)?;
                    transfer = Some(d);
                }
                "dispatch" => {
                    ensure!(batch.is_none() && writer.is_none());
                    let rows = d.attribution(pool)?;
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
                                        source = Some(Route {
                                            worker: original.clone(),
                                            group: pool
                                                .and_then(|p| p.resources.get(original))
                                                .map(|r| r.group.clone()),
                                            billing: None,
                                            model: None,
                                        });
                                    }
                                }
                            } else {
                                source = last.filter(|r| r.worker != route.worker);
                            }
                        }
                        if is_writer {
                            prior = Some(route.clone());
                        }
                        calls.push(Call {
                            route,
                            family: d.family.clone(),
                            ended: None,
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
                            verified: false,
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
                    call.ended = Some(event.clone());
                    call.outcome = Some(match event.event.as_str() {
                        "reply" => {
                            call.tokens = d.tokens;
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
                        if call.outcome == Some(Outcome::Reply) && one {
                            call.elapsed = call.elapsed.or(d.elapsed_ms);
                            if call.writer {
                                writer = Some((start, d.step));
                            }
                        }
                    }
                }
                "check" => {
                    let (index, step) = writer.take().context("unbound check")?;
                    ensure!(step == d.step);
                    let call = &mut calls[index];
                    call.check = Some(d.clone());
                    verified = d.passed.context("invalid check")?;
                    if verified {
                        ensure!(
                            d.changed == Some(true)
                                && d.snapshot_sha256.as_deref().is_some_and(digest)
                                && d.snapshot_sha256 == self.candidate_sha256
                        );
                        call.verified = true;
                    }
                }
                _ => {}
            }
        }
        ensure!(
            verified == (self.status == "verified") && self.candidate_sha256.is_some() == verified
        );
        ensure!(charged == self.units);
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
}

impl Stats {
    fn add(&mut self, serial: usize, c: &Call, previous: bool, overall: bool) {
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
        self.calls += 1;
        self.writer_calls += u64::from(c.writer);
        self.reader_calls += u64::from(!c.writer);
        self.replies += u64::from(c.outcome == Some(Outcome::Reply));
        self.units += c.units.unwrap_or_default();
        if overall {
            self.units += c.unsplit;
            self.handoffs_out += u64::from(c.source.is_some());
        }
        self.checks += u64::from(c.check.is_some());
        self.verified += u64::from(c.verified);
        self.handoffs += u64::from(c.handoff);
        self.handoffs_in += u64::from(c.handoff);
        self.quota_pauses += u64::from(c.outcome == Some(Outcome::Quota));
        self.rejected += u64::from(c.outcome == Some(Outcome::Rejected));
        self.uncertain += u64::from(c.outcome == Some(Outcome::Unknown));
        self.previous_calls += u64::from(previous);
        if let Some(tokens) = c.tokens {
            self.token_samples += 1;
            self.tokens += u64::from(tokens);
        }
        if let Some(ms) = c.elapsed {
            self.samples.push(ms);
        }
    }

    fn finish(&mut self) {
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
    records_read: usize,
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
    qualifications: Stats,
    workers: Map<Stats>,
    groups: Map<Stats>,
    models: Map<Stats>,
    trend: Vec<Day>,
    coverage: Coverage,
    #[serde(skip)]
    spend: spend::Spend,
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

    fn include(
        &mut self,
        calls: Vec<Call>,
        previous: bool,
        lead: bool,
        qualification: bool,
    ) -> bool {
        let total = self.workload.calls + self.lead.calls + self.qualifications.calls;
        if total + calls.len() as u64 > MAX_CALLS {
            self.coverage.truncated = true;
            return false;
        }
        self.coverage.records += 1;
        let serial = self.coverage.records;
        self.spend.add(&calls, &mut self.coverage.truncated);
        for c in &calls {
            if lead {
                self.lead.add(serial, c, previous, true);
                continue;
            }
            if qualification {
                self.qualifications.add(serial, c, previous, true);
                continue;
            }
            self.workload.add(serial, c, previous, true);
            let revision = if previous {
                &mut self.previous
            } else {
                &mut self.current
            };
            revision.add(serial, c, previous, true);
            let day = ((c.at - self.since) / DAY) as usize;
            self.trend[day].stats.add(serial, c, previous, true);
            self.coverage.ungrouped_calls += u64::from(c.route.group.is_none());
            self.coverage.unmodeled_calls += u64::from(c.route.model.is_none());
            self.coverage.unattributed_units += c.unsplit;
            self.rows(&c.route, |s| s.add(serial, c, previous, false));
            if let Some(source) = &c.source {
                self.rows(source, |s| s.handoffs_out += 1);
            }
        }
        true
    }

    fn finalize(mut self) -> Result<Value> {
        for stats in [
            &mut self.workload,
            &mut self.current,
            &mut self.previous,
            &mut self.lead,
            &mut self.qualifications,
        ]
        .into_iter()
        .chain(self.trend.iter_mut().map(|d| &mut d.stats))
        .chain(self.workers.values_mut())
        .chain(self.groups.values_mut())
        .chain(self.models.values_mut())
        {
            stats.finish();
        }
        Ok(serde_json::to_value(self)?)
    }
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
    let floor = SystemTime::UNIX_EPOCH + Duration::from_secs(report.since.saturating_sub(DAY));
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
        Ok(Some((std::cmp::Reverse(saved), id)))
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
    let control = hash(&Map::from([(
        "slots.py".to_owned(),
        init::SOURCE.to_owned(),
    )]))?;
    let (since, as_of) = (report.since, report.as_of);
    let revision = report.pool_sha256.clone();
    // Don't leak parse diagnostics, raw identifiers or filesystem paths.
    'scan: for chunk in records.chunks(READ_BATCH) {
        let read = spread(chunk, |(_, id)| -> Result<_> {
            let dir = runs.join(id);
            ensure!(dir.symlink_metadata()?.is_dir());
            let receipt: Receipt = record_head(&dir.join("record.json"), MAX_BODY)?;
            let previous = receipt.pool_sha256 != revision;
            let mut calls = receipt.calls(id, (!previous).then_some(pool))?;
            calls.retain(|c| (since..=as_of).contains(&c.at));
            let qualification = receipt.qualification(&control);
            // The marker only decides where calls in the window are counted.
            // The receipt alone already decides that for a qualification.
            let lead = !calls.is_empty()
                && !qualification
                && match dir.join("lead.json").symlink_metadata() {
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                    meta => {
                        ensure!(meta?.is_file());
                        true
                    }
                };
            Ok((calls, previous, lead, qualification))
        });
        report.coverage.records_read += read.len();
        for row in read {
            match row {
                Ok((calls, previous, lead, qualification)) => {
                    if !report.include(calls, previous, lead, qualification) {
                        break 'scan;
                    }
                }
                Err(_) => report.coverage.unreadable += 1,
            }
        }
    }
    Ok(())
}

/// What the last 24 hours cost, in words. A day of the report begins at midnight
/// UTC, which can be the middle of a person's day.
pub(crate) fn last_day(pool: &Pool, state: &Path) -> Result<String> {
    let mut report = Report::new(pool, 1)?;
    report.since = report.as_of + 1 - DAY;
    scan(&mut report, pool, state)?;
    Ok(report.spend.summary())
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let mut report = Report::new(pool, opts.days)?;
    scan(&mut report, pool, state)?;
    let spend = std::mem::take(&mut report.spend).report(state, opts.all);
    let mut report = report.finalize()?;
    report["spend"] = spend;
    // Always the last day, because they say what is slow now.
    let requests = flow::requests::report(state);
    let (mut way, places) = (flow::report(state), flow::places::report(state)?);
    let longest = way["longest"].as_str();
    if let Some(does) = longest.and_then(|part| crate::queue::improve::does(state, part)) {
        way["does"] = does.into();
    }
    let says = [
        &way["says"],
        &way["does"],
        &requests["says"],
        &places["says"],
    ];
    let says = says.into_iter().filter_map(Value::as_str);
    let says = says.collect::<Vec<_>>().join(" ");
    if !says.is_empty() {
        report["says"] = says.into();
    }
    (report["way"], report["places"]) = (way, places);
    report["requests"] = requests;
    if !opts.all {
        report.as_object_mut().map(|row| row.remove("trend"));
        report["more"] = "trend with --all".into();
    }
    Ok(report)
}
