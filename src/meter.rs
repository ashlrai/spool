//! Read-only commands translate a provider's public usage signal to a small
//! allowlisted envelope. They never receive the mission, ledger, or other meters.
use crate::{
    quota::{Window, recovery::Policy},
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
    serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("invalid observation"))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Reading {
    #[schemars(range(max = 10000))]
    remaining_bps: u16,
    #[schemars(range(min = 1))]
    reset_at: u64,
}

pub fn collected(pool: &Pool, id: &str) -> bool {
    pool.collectors
        .values()
        .any(|c| c.windows.iter().any(|w| w == id))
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
            usage.observe(
                pool,
                id,
                value.remaining_bps,
                value.reset_at,
                self.observed_at,
                at,
            )?;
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
    fs::create_dir_all(state)?;
    // Dashboard reports can be structurally valid yet disagree about the
    // active period. Withdraw the complete source in the same transaction,
    // retaining newer observations and all previously reserved work.
    let mut withdrawn = false;
    change(state, |ledger| {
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
                    && ledger
                        .failures
                        .get(id)
                        .is_none_or(|f| f.at <= self.observed_at && !f.passive),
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
    refresh_with(pool, state, &Policy::default())
}

fn refresh_with(pool: &Pool, state: &Path, policy: &Policy) -> Result<Map<bool>> {
    Ok(
        collect(pool, state, pool.collectors.iter().collect(), policy)?
            .into_iter()
            .map(|(id, committed_at)| (id, committed_at.is_some()))
            .collect(),
    )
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

pub fn usage(
    pool: &Pool,
    state: &Path,
    collect: bool,
    recovery: &[String],
    rolling: &[String],
) -> Result<Value> {
    let collectors = if collect {
        refresh_with(pool, state, &Policy::configured(pool, recovery, rolling)?)?
    } else {
        Map::new()
    };
    let ledger = Ledger::load(state)?;
    let at = now();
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
            other => other,
        };
        ensure!(
            seen.insert(provider),
            "choose a single tracking profile per provider"
        );
        let mut command = vec!["python3".into(), "-I".into()];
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
            // Passive meters are fed by the dashboard bridge. Dedicated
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
mod tests {
    use super::*;
    #[test]
    fn disabled_windows_require_one_complete_unambiguous_zero_snapshot() -> Result<()> {
        let collector = Collector {
            command: vec![],
            env: vec![],
            windows: vec!["week".into(), "short".into()],
        };
        let snapshot = |remaining, disabled: Value| -> Result<()> {
            let sample: Collected = serde_json::from_value(json!({
                "version":1,"observed_at":100,"windows":{"week":{"remaining_bps":remaining,"reset_at":200}},
                "disabled_windows":disabled
            }))?;
            sample.validate(&collector, 99)
        };
        snapshot(0, json!(["short"]))?;
        for disabled in [
            json!([]),
            json!(["week"]),
            json!(["short", "short"]),
            json!(["other"]),
        ] {
            assert!(snapshot(0, disabled).is_err());
        }
        assert!(snapshot(5, json!(["short"])).is_err());
        Ok(())
    }

    #[test]
    fn same_second_recovery_requires_a_poll_started_after_a_collector_failure() -> Result<()> {
        let pool: Pool = serde_json::from_value(json!({
            "version":1,"groups":{},"resources":{},"actions":{},"default":"test",
            "windows":{"one":{"kind":"observed","limit":10,"max_age_seconds":60}}
        }))?;
        let sample = Sample::parse(br#"{"version":1,"observed_at":100,"windows":{"one":{"remaining_bps":5000,"reset_at":200}}}"#)?;
        let mut ledger = Ledger::default();
        let before_failure = ledger.clone();
        ledger.block_window(
            "one",
            MeterFailure {
                at: 100,
                passive: false,
                disabled: false,
            },
        );
        assert!(sample.apply(&pool, &mut ledger, 100, None).is_err());
        assert!(
            sample
                .apply(&pool, &mut ledger, 100, Some(&before_failure))
                .is_err()
        );
        let retry = ledger.clone();
        sample.apply(&pool, &mut ledger, 100, Some(&retry))?;
        // Success followed by another failure can recreate an identical
        // timestamp. A poll started before that success cannot clear it.
        ledger.block_window(
            "one",
            MeterFailure {
                at: 100,
                passive: false,
                disabled: false,
            },
        );
        assert!(sample.apply(&pool, &mut ledger, 100, Some(&retry)).is_err());
        let latest = ledger.clone();
        sample.apply(&pool, &mut ledger, 100, Some(&latest))?;
        let unavailable = Unavailable {
            version: 1,
            observed_at: 100,
            windows: vec!["one".into()],
        };
        assert!(unavailable.fresh(131).is_err());
        unavailable.apply(&mut ledger, 130)?;
        let after = ledger.clone();
        assert!(sample.apply(&pool, &mut ledger, 130, Some(&after)).is_err());
        assert!(ledger.unavailable.contains("one"));
        Ok(())
    }

    #[test]
    fn no_duplicate_window_can_override_a_zero_balance() {
        let raw=br#"{"version":1,"observed_at":100,"windows":{"one":{"remaining_bps":0,"reset_at":110},"one":{"remaining_bps":10000,"reset_at":110}}}"#;
        assert!(Sample::parse(raw).is_err());
    }
}
