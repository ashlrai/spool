//! Read-only commands translate a provider's public usage signal to a small
//! allowlisted envelope. They never receive the mission, ledger, or other meters.
use crate::{
    quota::{Reading, Window, recovery::Policy},
    spec::*,
    store::*,
    transport,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::Path,
    thread,
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 65_536;

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Collector {
    #[schemars(length(min = 1))]
    command: Vec<String>,
    #[serde(default)]
    env: Vec<String>,
    #[schemars(length(min = 1))]
    #[schemars(extend("uniqueItems" = true))]
    windows: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    #[schemars(range(min = 1, max = 1))]
    version: u8,
    observed_at: u64,
    #[serde(deserialize_with = "unique_map")]
    #[schemars(with = "Map<Reading>", extend("minProperties" = 1))]
    #[schemars(extend("propertyNames" = {"pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    windows: Map<Reading>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unavailable {
    version: u8,
    observed_at: u64,
    windows: Vec<String>,
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    ensure!(bytes.len() <= MAX_BYTES, "observation exceeds 64 KiB");
    // Serde also accepts a positional array for a struct. The wire format
    // requires named fields and must not echo arbitrary payloads on error.
    ensure!(
        bytes.trim_ascii_start().starts_with(b"{"),
        "invalid observation"
    );
    let invalid = |_| anyhow::anyhow!("invalid observation");
    let sample = serde_json::from_slice(bytes).map_err(invalid)?;
    // Both passive and collected readings must be named objects too.
    // Keep the typed parse above to reject duplicate field names.
    if bytes.contains(&b'[') {
        let wire: Value = serde_json::from_slice(bytes).map_err(invalid)?;
        if let Some(windows) = wire["windows"].as_object() {
            ensure!(
                windows
                    .values()
                    .all(|row| row.is_object() && !row["grant"].is_array()),
                "invalid observation"
            );
        }
    }
    Ok(sample)
}

pub(crate) fn collected_windows(pool: &Pool) -> impl Iterator<Item = &String> {
    pool.collectors.values().flat_map(|c| &c.windows)
}

pub(crate) fn collected_by(pool: &Pool, source: &str, id: &str) -> bool {
    pool.collectors
        .get(source)
        .is_some_and(|c| c.windows.iter().any(|k| k == id))
}

pub fn collected(pool: &Pool, id: &str) -> bool {
    collected_windows(pool).any(|w| w == id)
}

pub fn validate(pool: &Pool) -> Result<()> {
    let mut assigned = BTreeSet::new();
    for (id, c) in &pool.collectors {
        identifier(id)?;
        ensure!(
            c.command.first().is_some_and(|s| !s.trim().is_empty())
                && c.command.iter().all(|s| !s.contains('\0'))
                && !c.windows.is_empty(),
            "invalid collector {id}"
        );
        for name in &c.env {
            identifier(name)?;
        }
        for name in &c.windows {
            ensure!(
                assigned.insert(name)
                    && matches!(pool.windows.get(name), Some(Window::Observed { .. })),
                "collector {id} requires unique observed windows"
            );
        }
    }
    Ok(())
}

impl Sample {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let sample: Self = parse(bytes)?;
        ensure!(
            sample.version == 1 && !sample.windows.is_empty(),
            "expected observation v1 with readings"
        );
        Ok(sample)
    }

    fn apply(
        &self,
        pool: &Pool,
        ledger: &mut Ledger,
        at: u64,
        poll: Option<&Ledger>,
    ) -> Result<()> {
        let mut usage = ledger.usage.clone();
        // A reservation can span a poll, or complete between its start
        // and commit. Never open another grant across either case.
        let settled = ledger.pending.is_empty()
            && poll.is_none_or(|before| before.pending.is_empty() && before.spent == ledger.spent);
        for (id, value) in &self.windows {
            if let Some(failure) = ledger.failures.get(id) {
                // Only a new poll started after a failed poll can prove
                // ordering within one second. Passive input has no such proof.
                let retry = !failure.passive
                    && self.observed_at == failure.at
                    && poll.is_some_and(|before| {
                        before.failures.get(id) == Some(failure)
                            && before.usage.revision(id) == ledger.usage.revision(id)
                    });
                ensure!(
                    self.observed_at > failure.at || retry,
                    "observation predates window failure"
                );
            }
            let unchanged = settled
                && poll.is_none_or(|before| {
                    before.usage.revision(id) == ledger.usage.revision(id)
                        && before.failures.get(id) == ledger.failures.get(id)
                });
            usage.apply_reading(pool, id, value, self.observed_at, at, unchanged)?;
        }
        ledger.usage = usage;
        for id in self.windows.keys() {
            ledger.clear_window(id);
        }
        Ok(())
    }
}

fn input() -> Result<Vec<u8>> {
    let mut bytes = vec![];
    std::io::stdin()
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub fn observe(pool: &Pool, state: &Path, withdraw_on_conflict: bool) -> Result<Value> {
    let sample = Sample::parse(&input()?)?;
    ensure!(
        sample
            .windows
            .keys()
            .all(|id| matches!(pool.windows.get(id), Some(Window::Observed { .. }))),
        "expected observed windows"
    );
    // Dashboard reports can be structurally valid yet disagree about the
    // active period. Withdraw the complete source in the same transaction,
    // retaining newer observations and all previously reserved work.
    let record = |ledger: &mut Ledger| -> Result<bool> {
        let mut withdrawn = false;
        let at = now();
        if let Err(error) = sample.apply(pool, ledger, at, None) {
            if !withdraw_on_conflict
                || !sample.windows.keys().all(|id| {
                    matches!(pool.windows.get(id), Some(Window::Observed { .. }))
                        && !collected(pool, id)
                })
            {
                return Err(error);
            }
            Unavailable {
                version: 1,
                observed_at: sample.observed_at,
                windows: sample.windows.keys().cloned().collect(),
            }
            .apply(ledger, at)?;
            withdrawn = true;
        }
        Ok(withdrawn)
    };
    if !state.exists() {
        record(&mut Ledger::load(state)?)?;
    }
    fs::create_dir_all(state)?;
    let mut withdrawn = false;
    change(state, |ledger| {
        withdrawn = record(ledger)?;
        Ok(())
    })?;
    ensure!(!withdrawn, "conflicting observation, source withdrawn");
    Ok(
        json!({"version":1,"observed_at":sample.observed_at,"accepted":sample.windows.keys().collect::<Vec<_>>()}),
    )
}

impl Unavailable {
    fn fresh(&self, at: u64) -> Result<()> {
        ensure!(
            self.observed_at <= at && at - self.observed_at <= 30,
            "stale or future failure"
        );
        Ok(())
    }

    fn apply(&self, ledger: &mut Ledger, at: u64) -> Result<()> {
        self.fresh(at)?;
        for id in &self.windows {
            ensure!(
                ledger
                    .usage
                    .observed_at(id)
                    .is_none_or(|t| t <= self.observed_at)
                    && ledger.failures.get(id).is_none_or(
                        |f| f.at < self.observed_at || (f.at == self.observed_at && !f.passive)
                    ),
                "out-of-order failure"
            );
        }
        for id in &self.windows {
            ledger.block_window(
                id,
                MeterFailure {
                    at: self.observed_at,
                    passive: true,
                    disabled: false,
                },
            );
        }
        Ok(())
    }
}

pub fn unavailable(pool: &Pool, state: &Path) -> Result<Value> {
    let report: Unavailable = parse(&input()?)?;
    let mut seen = BTreeSet::new();
    ensure!(
        report.version == 1
            && !report.windows.is_empty()
            && report.windows.iter().all(|id| seen.insert(id)
                && matches!(pool.windows.get(id), Some(Window::Observed { .. }))),
        "expected failure v1 with unique observed windows"
    );
    report.fresh(now())?;
    fs::create_dir_all(state)?;
    change(state, |ledger| report.apply(ledger, now()))?;
    Ok(json!({"version":1,"observed_at":report.observed_at,"unavailable":report.windows}))
}

// A CLI may explicitly disable a sibling without giving it a reset
// when another limit is exhausted. This form is collector-only. The
// passive observation protocol still requires a complete set of readings.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Collected {
    version: u8,
    observed_at: u64,
    #[serde(deserialize_with = "unique_map")]
    windows: Map<Reading>,
    #[serde(default)]
    disabled_windows: Vec<String>,
}

impl Collected {
    fn validate(&self, c: &Collector, start: u64) -> Result<()> {
        let all: BTreeSet<_> = self.windows.keys().chain(&self.disabled_windows).collect();
        ensure!(
            self.version == 1
                && self.observed_at >= start
                && self.windows.len() + self.disabled_windows.len() == c.windows.len()
                && c.windows.iter().all(|id| all.contains(id))
                && (self.disabled_windows.is_empty()
                    || self.windows.values().any(|r| r.remaining_bps == 0)),
            "collector snapshot mismatch"
        );
        Ok(())
    }

    fn apply(self, pool: &Pool, ledger: &mut Ledger, at: u64, before: &Ledger) -> Result<()> {
        for id in &self.disabled_windows {
            ensure!(
                before.usage.revision(id) == ledger.usage.revision(id)
                    && before.failures.get(id) == ledger.failures.get(id)
                    && ledger
                        .usage
                        .observed_at(id)
                        .is_none_or(|t| t <= self.observed_at)
                    && ledger.failures.get(id).is_none_or(
                        |f| f.at < self.observed_at || (f.at == self.observed_at && !f.passive)
                    ),
                "disabled window changed during collection"
            );
        }
        Sample {
            version: self.version,
            observed_at: self.observed_at,
            windows: self.windows,
        }
        .apply(pool, ledger, at, Some(before))?;
        for id in self.disabled_windows {
            ledger.block_window(
                &id,
                MeterFailure {
                    at,
                    passive: false,
                    disabled: true,
                },
            );
        }
        Ok(())
    }
}

fn fetch(c: &Collector) -> Result<Collected> {
    let wd = tempfile::tempdir()?;
    let start = now();
    let result = transport::invoke(&c.command, wd.path(), &[], 20_000, MAX_BYTES, &c.env)?;
    ensure!(result.success, "collector unavailable");
    let sample: Collected = parse(&result.stdout)?;
    sample.validate(c, start)?;
    Ok(sample)
}

// Snapshot just before launching this command. Commit as soon as it finishes
// so a slow peer cannot keep a failed window spendable or age out a reading.
fn poll(pool: &Pool, state: &Path, collector: &Collector, policy: &Policy) -> Result<Option<u64>> {
    let before = Ledger::load(state)?;
    let sample = std::panic::catch_unwind(|| fetch(collector))
        .ok()
        .and_then(Result::ok);
    let mut committed_at = None;
    change(state, |ledger| {
        let at = now();
        // The sample may still lower the balance after a concurrent poll.
        // Never let it confirm a return across a race or disabled sibling.
        let complete = sample
            .as_ref()
            .is_some_and(|s| s.disabled_windows.is_empty())
            && collector.windows.iter().all(|id| {
                before.usage.revision(id) == ledger.usage.revision(id)
                    && before.failures.get(id) == ledger.failures.get(id)
            });
        if sample.is_some_and(|s| s.apply(pool, ledger, at, &before).is_ok()) {
            if complete {
                for id in &collector.windows {
                    policy.consider(id, &before, ledger, at);
                }
            }
            committed_at = Some(at);
        } else {
            for key in &collector.windows {
                // Preserve any result committed while this poll was running.
                // Worker reservations do not advance the observation revision.
                if before.usage.revision(key) == ledger.usage.revision(key)
                    && before.failures.get(key) == ledger.failures.get(key)
                    && ledger.failures.get(key).is_none_or(|f| f.at < at)
                {
                    ledger.block_window(
                        key,
                        MeterFailure {
                            at,
                            passive: false,
                            disabled: false,
                        },
                    );
                }
            }
        }
        Ok(())
    })?;
    Ok(committed_at)
}

/// Poll up to four sources concurrently. Each source commits all its windows
/// together, and the capacity lock never spans a command or a thread join.
pub fn refresh(pool: &Pool, state: &Path) -> Result<Map<bool>> {
    refresh_with(pool, state, &Policy::default(), &[])
}

/// A reset uses an independent, authenticated CLI reading. An offer label
/// itself can neither supply this balance nor approve additional spend.
pub(crate) fn claude(pool: &Pool, state: &Path, rolling: bool) -> Result<bool> {
    let Some(c) = pool
        .collectors
        .get("claude")
        .filter(|c| c.windows.iter().any(|w| w == "claude-week"))
    else {
        return Ok(false);
    };
    let policy = if rolling {
        Policy::configured(pool, &[], &c.windows)?
    } else {
        Policy::default()
    };
    Ok(poll(pool, state, c, &policy)?.is_some())
}

pub(crate) struct GrantReview<'a> {
    pub binding: &'a str,
    pub interval_seconds: u64,
    pub inactive: bool,
}

/// Apply one window read through a native dashboard. A tab can take seconds
/// to reload. Never replace a conflicting read or failure from another
/// source that finished in that time. Preserve all outstanding reservations.
pub(crate) fn dashboard(
    pool: &Pool,
    state: &Path,
    id: &str,
    before: &Ledger,
    start: u64,
    bytes: Option<&[u8]>,
    review: Option<GrantReview<'_>>,
) -> Result<bool> {
    ensure!(
        matches!(pool.windows.get(id), Some(Window::Observed { .. })) && !collected(pool, id),
        "expected a dedicated browser window"
    );
    let sample = bytes.and_then(|b| Sample::parse(b).ok()).filter(|s| {
        s.observed_at >= start
            && s.windows.len() == 1
            && s.windows
                .get(id)
                .is_some_and(|row| row.has_grant_proof() == review.is_some())
    });
    let mut accepted = false;
    change(state, |ledger| {
        ensure!(
            before.usage.revision(id) == ledger.usage.revision(id)
                && before.failures.get(id) == ledger.failures.get(id),
            "meter changed during refresh"
        );
        let at = now();
        if sample
            .as_ref()
            .is_some_and(|s| s.apply(pool, ledger, at, Some(before)).is_ok())
        {
            accepted = true;
        } else {
            Unavailable {
                version: 1,
                observed_at: at,
                windows: vec![id.to_owned()],
            }
            .apply(ledger, at)?;
        }
        // Store this alongside the decision in the same ledger transaction.
        // clear_window and block_window discard it on any later reading.
        if let Some(review) = review {
            let (checked_at, status) = if accepted {
                (
                    sample.context("missing accepted reading")?.observed_at,
                    GrantStatus::Observed,
                )
            } else if review.inactive && bytes.is_none() {
                (at, GrantStatus::Inactive)
            } else {
                (at, GrantStatus::Unavailable)
            };
            ledger.grant_checks.insert(
                id.to_owned(),
                GrantCheck {
                    binding_sha256: review.binding.to_owned(),
                    interval_seconds: review.interval_seconds,
                    checked_at,
                    status,
                },
            );
        }
        Ok(())
    })?;
    Ok(accepted)
}

pub(crate) fn duet(
    pool: &Pool,
    ledger: &mut Ledger,
    at: u64,
    observed: u64,
    rows: &Value,
) -> Result<()> {
    let sample = Sample::parse(&serde_json::to_vec(
        &json!({"version":1,"observed_at":observed,"windows":rows}),
    )?)?;
    ensure!(
        sample.windows.len() == 2
            && ["duet-week", "duet-day"]
                .iter()
                .all(|id| sample.windows.contains_key(*id) && !collected(pool, id)),
        "expected two dashboard Duet windows"
    );
    sample.apply(pool, ledger, at, None)
}

fn refresh_with(
    pool: &Pool,
    state: &Path,
    policy: &Policy,
    selected: &[String],
) -> Result<Map<bool>> {
    let sources = if selected.is_empty() {
        pool.collectors.iter().collect()
    } else {
        let mut unique = BTreeSet::new();
        selected
            .iter()
            .map(|name| {
                ensure!(unique.insert(name), "duplicate collector");
                pool.collectors.get_key_value(name).with_context(|| {
                    format!(
                        "unknown collector {name}, choose from [{}] or add it to pool.json",
                        pool.collectors
                            .keys()
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
            })
            .collect::<Result<Vec<_>>>()?
    };
    Ok(collect(pool, state, sources, policy)?
        .into_iter()
        .map(|(id, committed_at)| (id, committed_at.is_some()))
        .collect())
}

/// Queue-only polling state. Deadlines wake a collector; only fresh, committed
/// observations can authorize work. A failed poll consumes its wakeup too.
#[derive(Default)]
pub(crate) struct QueueMeters {
    policy: Policy,
    polled: Map<Instant>,
    resets: Map<u64>,
    spent: Map<u64>,
    dirty: BTreeSet<String>,
}

impl QueueMeters {
    pub fn new(pool: &Pool, windows: &[String], rolling: &[String]) -> Result<Self> {
        Ok(Self {
            policy: Policy::configured(pool, windows, rolling)?,
            ..Self::default()
        })
    }

    pub fn refresh(
        &mut self,
        pool: &Pool,
        state: &Path,
        ledger: &mut Ledger,
        keys: &BTreeSet<&String>,
    ) -> Result<()> {
        let at = now();
        let mut needed = BTreeSet::new();
        for key in keys {
            let r = &pool.resources[*key];
            let group = &pool.groups[&r.group];
            if ledger.paused_until(&r.group, at).is_none()
                && group.expires_at.is_none_or(|expiry| expiry > at)
                && group
                    .limit
                    .saturating_sub(ledger.spent.get(&r.group).copied().unwrap_or_default())
                    >= u64::from(r.units)
            {
                needed.extend(ledger.usage.windows(pool, key)?);
            }
        }
        if needed.is_empty() {
            return Ok(());
        }

        // Reconcile real usage once the last reservation clears. A different
        // alias may need the same window later, so retain unpolled changes.
        let busy: BTreeSet<_> = ledger.pending.values().flat_map(|r| &r.groups).collect();
        let mut changed = BTreeSet::new();
        for (group, spent) in &ledger.spent {
            if !busy.contains(group) && self.spent.get(group) != Some(spent) {
                self.spent.insert(group.clone(), *spent);
                changed.insert(group);
            }
        }
        for (key, worker) in &pool.resources {
            if changed.contains(&worker.group) {
                self.dirty
                    .extend(ledger.usage.windows(pool, key)?.into_iter().cloned());
            }
        }

        // A newer reading from another process can move a reset forward.
        for id in &needed {
            if ledger.unavailable.contains(*id) {
                self.resets.remove(*id);
            } else if let Some(reset) = ledger.usage.window_deadline(pool, id, at, 0) {
                self.resets.insert((*id).clone(), reset);
            }
        }
        let sources: Vec<_> = pool
            .collectors
            .iter()
            .filter(|(name, c)| {
                let due = self
                    .polled
                    .get(*name)
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(60));
                c.windows.iter().any(|id| {
                    needed.contains(id)
                        && (due
                            || self.policy.due(ledger, id, at)
                            || self.dirty.contains(id)
                            || self.resets.get(id).is_some_and(|reset| *reset <= at))
                })
            })
            .collect();
        if sources.is_empty() {
            return Ok(());
        }
        let results = collect(pool, state, sources, &self.policy)?;
        *ledger = Ledger::load(state)?;
        for (name, committed_at) in results {
            for id in &pool.collectors[&name].windows {
                self.dirty.remove(id);
                self.resets.remove(id);
                // Even a reset that elapsed while waiting for a slower
                // peer was a valid deadline at this collector's commit.
                if let Some(at) = committed_at
                    && !ledger.unavailable.contains(id)
                    && let Some(reset) = ledger.usage.window_deadline(pool, id, at, 0)
                {
                    self.resets.insert(id.clone(), reset);
                }
            }
            self.polled.insert(name, Instant::now());
        }
        Ok(())
    }
}

fn collect(
    pool: &Pool,
    state: &Path,
    sources: Vec<(&String, &Collector)>,
    policy: &Policy,
) -> Result<Map<Option<u64>>> {
    let mut outcomes = Map::new();
    if sources.is_empty() {
        return Ok(outcomes);
    }
    fs::create_dir_all(state)?;
    for chunk in sources.chunks(4) {
        thread::scope(|scope| -> Result<()> {
            let threads: Vec<_> = chunk
                .iter()
                .map(|&(id, c)| (id, scope.spawn(move || poll(pool, state, c, policy))))
                .collect();
            for (id, h) in threads {
                let applied = h
                    .join()
                    .map_err(|_| anyhow::anyhow!("collector panicked"))??;
                outcomes.insert(id.clone(), applied);
            }
            Ok(())
        })?;
    }
    Ok(outcomes)
}

pub(crate) fn collect_usage(
    pool: &Pool,
    state: &Path,
    collect: bool,
    recovery: &[String],
    rolling: &[String],
    selected: &[String],
) -> Result<Map<bool>> {
    if collect {
        ensure!(
            selected.is_empty()
                || recovery
                    .iter()
                    .chain(rolling)
                    .all(|id| selected.iter().any(|name| collected_by(pool, name, id))),
            "select the collector for every recovery window"
        );
        refresh_with(
            pool,
            state,
            &Policy::configured(pool, recovery, rolling)?,
            selected,
        )
    } else {
        Ok(Map::new())
    }
}

pub fn usage(
    pool: &Pool,
    state: &Path,
    collect: bool,
    recovery: &[String],
    rolling: &[String],
    selected: &[String],
) -> Result<Value> {
    let collectors = collect_usage(pool, state, collect, recovery, rolling, selected)?;
    snapshot(pool, &Ledger::load(state)?, now(), collectors)
}

pub(crate) fn snapshot(
    pool: &Pool,
    ledger: &Ledger,
    at: u64,
    collectors: Map<bool>,
) -> Result<Value> {
    let accounts:Map<_>=pool.groups.iter().map(|(id,g)|{
        let used=ledger.spent.get(id).copied().unwrap_or(0);
        let active=ledger.pending.values().flat_map(|r|&r.groups).filter(|k|*k==id).count();
        let expired=g.expires_at.is_some_and(|t|t<=at);
        (id.clone(),json!({"billing":g.billing,"windows":g.windows,"used":used,"limit":g.limit,
            "remaining":if expired{0}else{g.limit.saturating_sub(used)},"active":active,"slots":g.slots,
            "expires_at":g.expires_at,"expired":expired,"paused_until":ledger.paused_until(id,at)}))
    }).collect();
    let status = if collectors.values().all(|ok| *ok) {
        "ok"
    } else {
        "blocked"
    };
    Ok(
        json!({"version":1,"status":status,"as_of":at,"pool_sha256":hash(pool)?,
        "groups":accounts,"spent":ledger.spent,"collectors":collectors,"windows":ledger.balances(pool,at),"pending":ledger.pending}),
    )
}

/// Common account shapes. A fully available period budgets 100 normalized
/// dispatch units. Keep the original provider percentage alongside this estimate.
pub fn configure(pool: &mut Pool, script: &Path, names: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for source in names {
        let provider = match source.as_str() {
            "codex-dual" => "codex",
            "claude-web" | "claude-cli" | "claude-cli-dual" => "claude",
            "devin-pro" | "devin-max" => "devin",
            other => other,
        };
        ensure!(
            seen.insert(provider),
            "choose a single tracking profile per provider"
        );
        let mut command = vec![crate::transport::PYTHON.into(), "-I".into()];
        let mut env = vec!["HOME".into()];
        if provider == "glm" {
            command.push(
                script
                    .with_file_name("glm_usage.py")
                    .to_str()
                    .context("expected UTF-8 path")?
                    .into(),
            );
            env = vec!["ZAI_CODING_PLAN_KEY".into()];
        } else {
            command.push(script.to_str().context("expected UTF-8 path")?.into());
            command.push(provider.to_owned());
        }
        command.push("--fetch".into());
        let mut windows = vec![];
        let mut map = |source: &str, id: &str| {
            windows.push(id.to_owned());
            pool.windows.insert(
                id.to_owned(),
                Window::Observed {
                    limit: 100,
                    max_age_seconds: 300,
                },
            );
            command.extend(["--map".into(), format!("{source}={id}")]);
        };
        match provider {
            "codex" => {
                map("primary", "codex-primary");
                if source == "codex-dual" {
                    map("secondary", "codex-secondary");
                }
                command.extend(["--limit-id".into(), "codex".into()]);
                command.push("--require-complete".into());
            }
            "agy" => {
                map("5h", "google-short");
                map("weekly", "google-week");
                command.extend(["--group".into(), "Gemini Models".into()]);
            }
            "claude" => {
                if matches!(source.as_str(), "claude" | "claude-cli-dual") {
                    map("five_hour", "claude-short");
                }
                map("seven_day", "claude-week");
            }
            "glm" => {
                map("5h", "glm-short");
                map("weekly", "glm-week");
            }
            // Plan-specific IDs prevent a weekly-only Max observation
            // from partially refreshing a Pro account or vice versa.
            "devin" if source == "devin-pro" => {
                map("daily", "devin-pro-day");
                map("weekly", "devin-pro-week");
            }
            "devin" if source == "devin-max" => map("weekly", "devin-max-week"),
            // Other passive meters use the dashboard bridge. Dedicated
            // product quotas must not constrain unrelated general workers.
            "grok" => map("weekly", "grok-week"),
            "openai" => map("credit", "openai-grant"),
            "anthropic" => map("credit", "anthropic-grant"),
            "duet" => {
                map("Claude Duet credit", "duet-week");
                map("24-hour limit", "duet-day");
            }
            "fable" => map("Claude Fable", "fable"),
            _ => anyhow::bail!("unknown tracking profile"),
        }
        if let Some(group) = pool.groups.get_mut(provider) {
            group.windows = windows.clone();
        }
        let claude_cli = matches!(source.as_str(), "claude-cli" | "claude-cli-dual");
        if claude_cli {
            let reader = script.with_file_name("claude-usage").join("read.mjs");
            command = vec![
                "node".into(),
                reader.to_str().context("expected UTF-8 path")?.into(),
            ];
            if source == "claude-cli-dual" {
                command.push("--dual".into());
            }
            // Collect all tracked Claude balances in one call. Fable is a
            // separate model allowance, never a gate on the entire group.
            if names.iter().any(|id| id == "fable") {
                command.push("--fable".into());
                windows.push("fable".into());
            }
        }
        if claude_cli || matches!(provider, "codex" | "agy" | "glm") {
            pool.collectors.insert(
                provider.into(),
                Collector {
                    command,
                    env,
                    windows,
                },
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
