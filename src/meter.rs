//! Read-only commands translate a provider's public usage signal to a small
//! allowlisted envelope. They never receive the mission, ledger, or other meters.
use crate::{
    models::name,
    quota::{Reading, Window, recovery::Policy},
    spec::*,
    store::*,
    trace,
};
use anyhow::{Context, Result, bail, ensure};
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

mod queue;
pub(crate) use queue::QueueMeters;
mod source;
use source::{fetch, refusal};

const MAX_BYTES: usize = 65_536;
/// A busy computer can take half a minute just to start a CLI.
const LIMIT: Duration = Duration::from_secs(45);
/// How many sources read at the same time.
const READERS: usize = 4;
/// How long one look at a tool's own screen has to do.
const SCREEN: u64 = 600;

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
    /// How long one answer has to do, for a source that takes its time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    every_seconds: Option<u64>,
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
    // A sender that failed closes the pipe early. Say so, not that its format is wrong.
    ensure!(
        !bytes.trim_ascii().is_empty(),
        "invalid observation: no input, check the program that sends it"
    );
    // Serde also accepts a positional array for a struct. The wire format
    // requires named fields and must not echo arbitrary payloads on error.
    ensure!(
        bytes.trim_ascii_start().starts_with(b"{"),
        "invalid observation"
    );
    let invalid = |error: serde_json::Error| {
        anyhow::Error::msg(if error.is_eof() {
            "invalid observation: input ended early, check the program that sends it"
        } else {
            "invalid observation"
        })
    };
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

pub(crate) fn is_observed(pool: &Pool, id: &str) -> bool {
    matches!(pool.windows.get(id), Some(Window::Observed { .. }))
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
                assigned.insert(name) && is_observed(pool, name),
                "collector {id} requires unique observed windows"
            );
        }
    }
    Ok(())
}

fn window_unchanged(before: &Ledger, ledger: &Ledger, id: &str) -> bool {
    before.usage.revision(id) == ledger.usage.revision(id)
        && before.failures.get(id) == ledger.failures.get(id)
}

impl Sample {
    fn parse(bytes: &[u8]) -> Result<Self> {
        if let Some(why) = refusal(bytes) {
            bail!("no reading came. {why}");
        }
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
        ledger.heard.extend(self.windows.iter().map(|(id, r)| {
            let left = r.remaining_bps.into();
            let level = crate::leftover::Level::new(self.observed_at, left, r.reset_at);
            (id.clone(), level)
        }));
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
                    && poll.is_some_and(|before| window_unchanged(before, ledger, id));
                ensure!(
                    self.observed_at > failure.at || retry,
                    "observation predates window failure"
                );
            }
            let unchanged =
                settled && poll.is_none_or(|before| window_unchanged(before, ledger, id));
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
        sample.windows.keys().all(|id| is_observed(pool, id)),
        "expected observed windows"
    );
    // Dashboard reports can be structurally valid yet disagree about the
    // active period. Withdraw the complete source in the same transaction,
    // retaining newer observations and all previously reserved work.
    let record = |ledger: &mut Ledger| -> Result<bool> {
        let mut withdrawn = false;
        let at = now();
        if let Err(error) = sample.apply(pool, ledger, at, None) {
            if !withdraw_on_conflict || sample.windows.keys().any(|id| collected(pool, id)) {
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
            && report
                .windows
                .iter()
                .all(|id| seen.insert(id) && is_observed(pool, id)),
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
    /// What the models of a tool are called, for each tool and alias.
    #[serde(default)]
    models: Map<Map<name::Offer>>,
}

impl Collected {
    fn validate(&self, c: &Collector, start: u64) -> Result<()> {
        let all: BTreeSet<_> = self.windows.keys().chain(&self.disabled_windows).collect();
        ensure!(
            self.version == 1
                && self.observed_at >= start
                // A call during the poll must not excuse an impossible reading as late.
                && self.windows.values().all(|r| r.remaining_bps <= 10_000)
                && self.windows.len() + self.disabled_windows.len() == c.windows.len()
                && c.windows.iter().all(|id| all.contains(id))
                && (self.disabled_windows.is_empty()
                    || self.windows.values().any(|r| r.remaining_bps == 0)),
            "Its reading is too old or does not fit its windows in pool.json. This page shows \
             the form: https://github.com/ashlrai/spool/blob/main/docs/usage.md#your-own-source"
        );
        Ok(())
    }

    fn apply(self, pool: &Pool, ledger: &mut Ledger, at: u64, before: &Ledger) -> Result<()> {
        for id in &self.disabled_windows {
            ensure!(
                window_unchanged(before, ledger, id)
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
        for (tool, models) in self.models {
            let plain = |offer: name::Offer| offer.shown(|text| trace::shown(text, &[]));
            let models = models.into_iter().map(|(id, offer)| (id, plain(offer)));
            let (at, models) = (self.observed_at, models.collect());
            ledger.listed.insert(tool, name::Listed { at, models });
        }
        for id in self.disabled_windows {
            ledger.block_window(
                &id,
                MeterFailure {
                    at: self.observed_at,
                    passive: false,
                    disabled: true,
                },
            );
        }
        Ok(())
    }
}

/// When the readings of a source were kept, or why it gave none.
type Polled = Result<u64, String>;

// Snapshot just before launching this command. Commit as soon as it finishes
// so a slow peer cannot keep a failed window spendable or age out a reading.
fn poll(
    pool: &Pool,
    state: &Path,
    name: &str,
    collector: &Collector,
    policy: &Policy,
) -> Result<Polled> {
    let before = Ledger::load(state)?;
    let last = before.asked.get(name).zip(collector.every_seconds);
    if let Some(((at, why), every)) = last
        && now() < at.saturating_add(every)
    {
        return Ok(why.clone().map_or(Ok(*at), Err));
    }
    let answer = std::panic::catch_unwind(|| fetch(collector, LIMIT))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("reading it broke off").into()));
    let mut polled = Ok(0);
    change(state, |ledger| {
        let at = now();
        let late = match &answer {
            Err(missed) => missed.late,
            // A call that began after a reading makes it useless, not wrong.
            Ok(s) => {
                let mut ids = s.windows.keys();
                ids.any(|id| ledger.usage.charged_after(id, s.observed_at))
            }
        };
        // The sample may still lower the balance after a concurrent poll.
        // Never let it confirm a return across a race or disabled sibling.
        let complete = answer.as_ref().is_ok_and(|s| s.disabled_windows.is_empty())
            && collector
                .windows
                .iter()
                .all(|id| window_unchanged(&before, ledger, id));
        polled = match answer {
            Ok(sample) => sample
                .apply(pool, ledger, at, &before)
                .map(|()| at)
                .map_err(|e| format!("{e:#}")),
            Err(missed) => Err(missed.why),
        };
        if collector.every_seconds.is_some() {
            let last = (at, polled.as_ref().err().cloned());
            ledger.asked.insert(name.to_owned(), last);
        }
        if polled.is_ok() {
            if complete {
                for id in &collector.windows {
                    policy.consider(id, &before, ledger, at);
                }
            }
        } else {
            for key in &collector.windows {
                // A disabled window has no balance, but its reading counts as long.
                let disabled = ledger.failures.get(key).is_some_and(|f| {
                    f.disabled
                        && matches!(pool.windows.get(key),
                            Some(Window::Observed { max_age_seconds, .. })
                                if at.saturating_sub(f.at) <= *max_age_seconds)
                });
                // Preserve any result committed while this poll was running.
                // Worker reservations do not advance the observation revision.
                // After a late one, the last reading counts until it is too old.
                if window_unchanged(&before, ledger, key)
                    && ledger.failures.get(key).is_none_or(|f| f.at < at)
                    && !(late && (disabled || ledger.usage.remaining(pool, key, at).is_ok()))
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
    Ok(polled)
}

/// Poll up to four sources concurrently. Each source commits all its windows
/// together, and the capacity lock never spans a command or a thread join.
pub fn refresh(pool: &Pool, state: &Path) -> Result<Map<Polled>> {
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
    Ok(poll(pool, state, "claude", c, &policy)?.is_ok())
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
        is_observed(pool, id) && !collected(pool, id),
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
            window_unchanged(before, ledger, id),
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
) -> Result<Map<Polled>> {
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
    collect(pool, state, sources, policy)
}

fn join<T>(reader: thread::ScopedJoinHandle<'_, Result<T>>) -> Result<T> {
    let result = reader.join();
    result.map_err(|_| anyhow::anyhow!("collector panicked"))?
}

fn collect(
    pool: &Pool,
    state: &Path,
    sources: Vec<(&String, &Collector)>,
    policy: &Policy,
) -> Result<Map<Polled>> {
    let mut outcomes = Map::new();
    if sources.is_empty() {
        return Ok(outcomes);
    }
    fs::create_dir_all(state)?;
    for chunk in sources.chunks(READERS) {
        thread::scope(|scope| -> Result<()> {
            let threads: Vec<_> = chunk
                .iter()
                .map(|&(id, c)| (id, scope.spawn(move || poll(pool, state, id, c, policy))))
                .collect();
            for (id, reader) in threads {
                outcomes.insert(id.clone(), join(reader)?);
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
) -> Result<Map<Polled>> {
    if collect {
        if !selected.is_empty() {
            for id in recovery.iter().chain(rolling) {
                if !selected.iter().any(|name| collected_by(pool, name, id)) {
                    if let Some((collector, _)) = pool
                        .collectors
                        .iter()
                        .find(|(_, c)| c.windows.iter().any(|w| w == id))
                    {
                        anyhow::bail!(
                            "recovery window {id} needs --collector {collector} (or omit --collector)"
                        );
                    }
                    anyhow::bail!("select the collector for every recovery window");
                }
            }
        }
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
    let ledger = Ledger::load(state)?;
    let mut usage = snapshot(pool, &ledger, now(), collectors)?;
    crate::leftover::add_report(pool, state, &mut usage);
    let signed_out = crate::sign_ins::needed(pool, &ledger);
    usage["accounts"] = crate::holdings::list(
        pool,
        &ledger,
        &usage,
        &signed_out,
        &Value::Null,
        &crate::vault::has,
    );
    Ok(usage)
}

pub(crate) fn snapshot(
    pool: &Pool,
    ledger: &Ledger,
    at: u64,
    polled: Map<Polled>,
) -> Result<Value> {
    let accounts:Map<_>=pool.groups.iter().map(|(id,g)|{
        let used=ledger.spent.get(id).copied().unwrap_or(0);
        let active=ledger.pending.values().flat_map(|r|&r.groups).filter(|k|*k==id).count();
        let expired=g.expires_at.is_some_and(|t|t<=at);
        (id.clone(),json!({"billing":g.billing,"windows":g.windows,"used":used,"limit":g.limit,
            "remaining":if expired{0}else{g.limit.saturating_sub(used)},"active":active,"slots":g.slots,
            "expires_at":g.expires_at,"expired":expired,"paused_until":ledger.paused_until(id,at)}))
    }).collect();
    let mut failed = Map::new();
    let mut collectors = Map::new();
    for (id, polled) in polled {
        collectors.insert(id.clone(), polled.is_ok());
        if let Err(why) = polled {
            failed.insert(id, why);
        }
    }
    let status = if failed.is_empty() { "ok" } else { "blocked" };
    let mut report = json!({"version":1,"status":status,"as_of":at,"pool_sha256":hash(pool)?,
        "groups":accounts,"spent":ledger.spent,"collectors":collectors,"windows":ledger.balances(pool,at),"pending":ledger.pending});
    for (id, row) in report["windows"].as_object_mut().into_iter().flatten() {
        // Whether Spool reads it, or waits until another program does.
        row["reads"] = json!(collected(pool, id));
    }
    if !failed.is_empty() {
        report["failed"] = json!(failed);
    }
    Ok(report)
}

/// Common account shapes. A fully available period budgets 100 normalized
/// dispatch units. Keep the original provider percentage alongside this estimate.
pub fn configure(pool: &mut Pool, script: &Path, names: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for source in names {
        let provider = match source.as_str() {
            "codex-dual" => "codex",
            "claude-web" | "claude-cli" | "claude-cli-dual" => "claude",
            "devin-pro" | "devin-max" | "devin-max-cli" => "devin",
            "grok-cli" => "grok",
            other => other,
        };
        ensure!(
            seen.insert(provider),
            "choose a single tracking profile per provider"
        );
        let screen = matches!(source.as_str(), "grok-cli" | "devin-max-cli");
        ensure!(
            !screen || cfg!(unix),
            "{source} needs macOS or Linux, see docs/usage.md"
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
        } else if screen {
            let reader = script.with_file_name("screen_usage.py");
            command.push(reader.to_str().context("expected UTF-8 path")?.into());
            command.push(provider.to_owned());
            let mut workers = pool.resources.values().filter(|r| r.group == provider);
            let folder = workers.find_map(|r| r.argument(|a| a == "--devin-workspace"));
            if let Some(folder) = folder.filter(|f| !f.starts_with("/REPLACE/")) {
                command.extend(["--folder".into(), folder.into()]);
            }
        } else {
            command.push(script.to_str().context("expected UTF-8 path")?.into());
            command.push(provider.to_owned());
        }
        if !screen {
            command.push("--fetch".into());
        }
        let mut windows = vec![];
        let mut map = |source: &str, id: &str| {
            windows.push(id.to_owned());
            pool.windows.insert(
                id.to_owned(),
                Window::Observed {
                    limit: 100,
                    max_age_seconds: if screen { 3 * SCREEN } else { 300 },
                    // Devin can charge for what goes beyond the week.
                    estimate: screen && provider == "grok",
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
            "devin" => map("weekly", "devin-max-week"),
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
        if claude_cli || screen || matches!(provider, "codex" | "agy" | "glm") {
            pool.collectors.insert(
                provider.into(),
                Collector {
                    command,
                    env,
                    windows,
                    every_seconds: screen.then_some(SCREEN),
                },
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
