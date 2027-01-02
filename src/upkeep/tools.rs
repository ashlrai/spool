//! Inventory and exact-target updates for already installed provider tools.
//! Only the embedded adapter knows installer arguments or download sources.
use crate::{
    fleet::{self, Snapshot},
    spec::{Map, Pool, hash, read, unique_map},
    store::{Ledger, lock, now, save, saved},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const SCRIPT: &[u8] = include_bytes!("../../adapters/upkeep.py");
pub const TOOLS: [&str; 18] = [
    "agy",
    "claude",
    "codex",
    "grok",
    "devin",
    "gemini",
    "ollama",
    "lms",
    "cursor-cli",
    "claude-desktop",
    "claude-duet",
    "chatgpt",
    "codex-app",
    "devin-desktop",
    "grok-bot",
    "chrome",
    "lm-studio",
    "cursor",
];

pub fn names(tools: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    ensure!(
        tools
            .iter()
            .all(|t| TOOLS.contains(&t.as_str()) && seen.insert(t)),
        "unknown or repeated tool"
    );
    Ok(())
}

pub fn version(s: &str) -> bool {
    s.len() <= 48
        && s.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && s.contains('.')
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() || b".+-".contains(&c))
}

/// Compares release numbers alone. Versions it cannot order are not newer.
pub(crate) fn newer(a: &str, b: &str) -> bool {
    let parts = |s: &str| -> Option<Vec<u64>> {
        s.split(['-', '+'])
            .next()?
            .split('.')
            .map(|n| n.parse().ok())
            .collect()
    };
    parts(b).is_some_and(|b| parts(a).is_some_and(|a| a > b))
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub current: Option<String>,
    pub available: Option<String>,
    manager: String,
    pub state: String,
    pub(crate) detail: String,
    /// Since when a newer version is known, or lies ready beside the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    since: Option<u64>,
    #[serde(default)]
    observed_at: u64,
}

impl Tool {
    pub(super) fn fresh_at(&self, at: u64) -> bool {
        self.observed_at != 0 && self.observed_at <= at && at - self.observed_at < 3600
    }

    /// The app itself brought the new version. It takes its place once the app ends.
    pub fn restarts(&self) -> bool {
        // The detail says so, or why the last try was no good moment.
        self.state == "available"
            && matches!(self.manager.as_str(), "app" | "homebrew-cask")
            && self.detail != "newer_release"
    }

    /// The app is behind, and its own updater has not brought the new version.
    pub fn stalled(&self) -> bool {
        self.manager == "app"
            && !self.restarts()
            && self
                .current
                .as_deref()
                .zip(self.available.as_deref())
                .is_some_and(|(current, available)| newer(available, current))
    }
    fn valid(&self) -> bool {
        self.current.as_deref().is_none_or(version)
            && self.available.as_deref().is_none_or(version)
            && matches!(
                self.state.as_str(),
                "missing"
                    | "installed"
                    | "current"
                    | "available"
                    | "updated"
                    | "running"
                    | "manual"
                    | "unknown"
                    | "blocked"
                    | "failed"
            )
            && matches!(
                self.manager.as_str(),
                "none"
                    | "unknown"
                    | "app"
                    | "native"
                    | "system"
                    | "homebrew-cask"
                    | "homebrew-formula"
                    | "npm"
            )
            && !self.detail.is_empty()
            && self.detail.len() <= 64
            && self
                .detail
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'_')
            && match self.state.as_str() {
                "available" => self
                    .current
                    .as_deref()
                    .zip(self.available.as_deref())
                    .is_some_and(|(current, available)| newer(available, current)),
                "updated" | "current" => self.current.is_some() && self.available == self.current,
                "missing" => self.current.is_none() && self.available.is_none(),
                _ => true,
            }
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Report {
    version: u8,
    observed_at: u64,
    platform: String,
    #[serde(deserialize_with = "unique_map")]
    pub tools: Map<Tool>,
}
impl Snapshot for Report {
    const NAME: &'static str = "software";
    fn place(state: &Path, _: &str, host: &str) -> PathBuf {
        fleet::of_computer(state, Self::NAME, host)
    }
    fn observed_at(&self) -> u64 {
        self.observed_at
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && matches!(self.platform.as_str(), "macos" | "windows" | "linux")
                && !self.tools.is_empty()
                && self.tools.iter().all(|(k, v)| TOOLS.contains(&k.as_str())
                    && v.valid()
                    && v.observed_at <= self.observed_at),
            "invalid software inventory"
        );
        Ok(())
    }
}
impl Report {
    /// What an earlier look knew stays known unless this one knows better: tools it left out,
    /// newer versions it did not ask for or could not hear of, and since when they wait. A
    /// time that has not come yet is no knowledge, because the clock was ahead then.
    fn learn(&mut self, old: Option<Self>) -> Self {
        let mut all = old
            .filter(|old| old.platform == self.platform)
            .unwrap_or_else(|| Self {
                tools: Map::new(),
                ..self.clone()
            });
        if all.observed_at > now() + 300 {
            all.observed_at = 0;
        }
        all.observed_at = all.observed_at.max(self.observed_at);
        let come = |at: &u64| *at <= all.observed_at;
        for row in all.tools.values_mut() {
            row.since = row.since.filter(come);
            row.observed_at = Some(row.observed_at).filter(come).unwrap_or(0);
        }
        for (id, row) in &mut self.tools {
            row.observed_at = self.observed_at;
            let mut since = row.since.filter(come);
            if let Some(before) = all.tools.get(id) {
                let same = row.current == before.current;
                // It only looked at what is here, and a download that is gone does not wait.
                if row.state == "installed"
                    && same
                    && row.manager == before.manager
                    && !before.restarts()
                {
                    row.clone_from(before);
                    continue;
                }
                if matches!(row.state.as_str(), "blocked" | "unknown")
                    && (same || row.current.is_none())
                {
                    row.current.clone_from(&before.current);
                    row.available = row.available.take().or_else(|| before.available.clone());
                }
                if row.available == before.available {
                    since = since.or(before.since);
                }
            }
            let known = row.current.as_deref().zip(row.available.as_deref());
            let waits = row.state == "available" || known.is_some_and(|(old, new)| newer(new, old));
            row.since = waits.then(|| since.unwrap_or(self.observed_at));
        }
        let looked = self.tools.iter().map(|(id, row)| (id.clone(), row.clone()));
        all.tools.extend(looked);
        all
    }
}

enum Probe<'a> {
    Local,
    Check,
    /// From one version to another, and whether a person said that it may
    /// interrupt what an app does.
    Apply([&'a str; 2], bool),
}

fn inspect(
    state: &Path,
    pool: &Pool,
    host: &str,
    tools: &[String],
    mode: Probe<'_>,
) -> Result<Report> {
    names(tools)?;
    let mut args = Vec::new();
    let mut timeout = 60_000;
    match mode {
        Probe::Local => {}
        Probe::Check => args.push("--check".into()),
        Probe::Apply([a, b], now) => {
            ensure!(
                tools.len() == 1 && a != b && version(a) && version(b),
                "expected one tool and two exact versions"
            );
            args.extend([
                "--apply".to_owned(),
                "--expect-current".into(),
                a.into(),
                "--expect-available".into(),
                b.into(),
            ]);
            args.extend(now.then(|| "--now".into()));
            // The script lets a new version load for 10 minutes.
            timeout = 900_000;
        }
    }
    for id in tools {
        args.extend(["--tool".into(), id.clone()]);
    }
    let mut report: Report = fleet::invoke_script(pool, host, SCRIPT, &args, timeout)?;
    report.validate()?;
    let expected = if tools.is_empty() {
        TOOLS.len()
    } else {
        tools.len()
    };
    ensure!(
        report.tools.len() == expected && tools.iter().all(|id| report.tools.contains_key(id)),
        "incomplete software inventory"
    );
    if let Probe::Apply([_, target], _) = mode {
        let result = &report.tools[&tools[0]];
        ensure!(
            !matches!(result.state.as_str(), "updated" | "current")
                || result.current.as_deref() == Some(target),
            "unexpected update result"
        );
    }
    let all = report.learn(Report::cached(state, pool, host).ok().flatten());
    let saved = all.store(state, pool, host);
    // An update that went in is no failure because this could not be saved.
    if !matches!(mode, Probe::Apply(..)) {
        saved?;
    }
    Ok(report)
}

pub fn inventory(state: &Path, pool: &Pool, host: &str, refresh: bool) -> Value {
    let cached = Report::cached(state, pool, host);
    // A collector runs alongside the connector pass only if there's no
    // recent complete software check. Preserve more informative versions.
    if refresh
        && !matches!(&cached,Ok(Some(v)) if v.tools.len()==TOOLS.len() && v.tools.values().all(|t| t.fresh_at(now())))
    {
        match inspect(state, pool, host, &[], Probe::Local) {
            Ok(v) => return json!(v),
            Err(_) => return json!({"scan_failed":true,"previous":cached.ok().flatten()}),
        }
    }
    match cached {
        Ok(v) => json!(v),
        Err(_) => json!({"scan_failed":true}),
    }
}

/// How many tools have a newer version waiting, going by saved checks alone.
pub fn waiting(state: &Path, pool: &Pool) -> usize {
    seen(state, pool)
        .into_iter()
        .flat_map(|(_, report)| report.tools.into_values())
        .filter(|tool| tool.state == "available")
        .count()
}

/// When everybody was last asked.
const LOOKED: &str = "software-looked";

/// Whether an hour has passed since then.
pub fn due(state: &Path) -> bool {
    older(state, LOOKED, 3600)
}

fn older(state: &Path, mark: &str, seconds: u64) -> bool {
    let age = saved(&state.join(mark)).and_then(|at| at.elapsed().ok());
    age.is_none_or(|age| age >= Duration::from_secs(seconds))
}

fn mark(state: &Path, mark: &str) -> Result<()> {
    Ok(fs::File::create(state.join(mark))?.set_modified(SystemTime::now())?)
}

/// Apps on this computer that have their update ready restart for it, once nobody
/// uses them and nothing works in them. The script finds that moment.
pub fn restart(state: &Path, pool: &Pool, allowed: &[String]) -> Result<()> {
    const TRIED: &str = "software-restarted";
    let Some(report) = Report::cached(state, pool, "local")?.filter(|_| older(state, TRIED, 300))
    else {
        return Ok(());
    };
    mark(state, TRIED)?;
    let _guard = super::using_tools(state)?;
    // An agent of the queue may be using one of these apps.
    let hands = pool
        .resources
        .values()
        .any(|worker| !worker.apps.is_empty());
    if hands && !Ledger::load(state)?.pending.is_empty() {
        return Ok(());
    }
    for (tool, row) in report.tools.iter().filter(|(_, row)| row.restarts()) {
        if allowed.contains(tool)
            && let (Some(from), Some(to)) = (&row.current, &row.available)
        {
            let _ = apply(state, pool, "local", tool, [from, to], Some(row), false);
        }
    }
    Ok(())
}

/// What each computer of the pool had when somebody last looked.
pub type Seen = Vec<(String, Report)>;

pub fn seen(state: &Path, pool: &Pool) -> Seen {
    let read = |host: String| {
        let report = Report::open(&Report::place(state, "", &host));
        Some((host, report.ok()??))
    };
    fleet::machines(pool).into_iter().filter_map(read).collect()
}

fn here(seen: &Seen) -> impl Iterator<Item = (&String, &Tool)> {
    let local = seen.iter().filter(|(host, _)| host == "local");
    local.flat_map(|(_, report)| &report.tools)
}

/// An app that a person has to restart: its update waits for a day, or Spool tried it
/// without success.
pub struct Stuck {
    pub tool: String,
    pub from: String,
    pub to: String,
    pub tried: bool,
}

pub fn stuck(state: &Path, seen: &Seen) -> Vec<Stuck> {
    here(seen)
        .filter(|(_, row)| row.restarts())
        .filter_map(|(tool, row)| {
            let last: Option<Receipt> = receipt(state, "local", tool)
                .ok()
                .and_then(|p| read(&p).ok());
            let tried =
                last.is_some_and(|last| Some(&last.to) == row.available.as_ref() && last.held());
            let old = row
                .since
                .is_some_and(|since| now().saturating_sub(since) >= 86400);
            (tried || old).then_some(Stuck {
                from: row.current.clone()?,
                to: row.available.clone()?,
                tool: tool.clone(),
                tried,
            })
        })
        .collect()
}

/// A tool whose update by Spool broke off. That version is not tried a second time.
pub struct Broken {
    pub host: String,
    pub tool: String,
    pub from: String,
    pub to: String,
}

pub fn broken(state: &Path, seen: &Seen) -> Vec<Broken> {
    let rows = seen.iter().flat_map(|(host, report)| {
        report
            .tools
            .iter()
            .map(move |(tool, row)| (host, tool, row))
    });
    // An app asks for its restart in its own words.
    let rows = rows.filter(|(_, _, row)| row.state == "available" && !row.restarts());
    let held = |(host, tool, row): (&String, &String, &Tool)| {
        let last: Receipt = read(&receipt(state, host, tool).ok()?).ok()?;
        (last.held() && Some(&last.to) == row.available.as_ref()).then_some(Broken {
            host: host.clone(),
            tool: tool.clone(),
            from: row.current.clone()?,
            to: last.to,
        })
    };
    rows.filter_map(held).collect()
}

/// A tool that gets no update by Spool until a person changes something.
pub struct Hindered {
    pub host: String,
    pub tool: String,
    pub detail: String,
    pub from: String,
    pub to: String,
}

pub fn hindered(seen: &Seen) -> impl Iterator<Item = Hindered> {
    let rows = seen
        .iter()
        .flat_map(|(host, report)| report.tools.iter().map(move |row| (host, row)));
    rows.filter_map(|(host, (tool, row))| {
        let known = match row.detail.as_str() {
            "npm_not_found" | "npm_too_old" | "not_writable" => row.state == "manual",
            "does_not_start" => row.state == "failed",
            _ => false,
        };
        known.then_some(Hindered {
            host: host.clone(),
            tool: tool.clone(),
            detail: row.detail.clone(),
            from: row.current.clone()?,
            to: row.available.clone()?,
        })
    })
}

/// An app that has been behind for a day, and whose own updater fetched nothing.
pub struct Stalled {
    pub tool: String,
    pub from: String,
    pub to: String,
}

pub fn stalled(seen: &Seen) -> Vec<Stalled> {
    here(seen)
        .filter(|(_, row)| row.stalled())
        .filter_map(|(tool, row)| {
            let old = row
                .since
                .is_some_and(|since| now().saturating_sub(since) >= 86400);
            old.then_some(Stalled {
                from: row.current.clone()?,
                to: row.available.clone()?,
                tool: tool.clone(),
            })
        })
        .collect()
}

/// Know what waits on each computer without anybody asking. It changes nothing.
pub fn look(pool: &Pool, state: &Path) -> Result<()> {
    if due(state) {
        mark(state, LOOKED)?;
        let _guard = super::using_tools(state)?;
        fleet::parallel(&fleet::machines(pool), |host| {
            check(state, pool, host, &[]).is_ok()
        });
    }
    Ok(())
}

pub fn check(state: &Path, pool: &Pool, host: &str, tools: &[String]) -> Result<Report> {
    inspect(state, pool, host, tools, Probe::Check)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    host: String,
    tool: String,
    from: String,
    to: String,
    at: u64,
    status: String,
}

impl Receipt {
    /// Nobody knows how it ended, so nothing repeats it. An older Spool wrote `unknown` when
    /// its first look failed, before it touched anything.
    fn held(&self) -> bool {
        matches!(self.status.as_str(), "started" | "failed")
    }
}

/// One in-flight effect per host/tool, shared by all pools in this authority
/// directory. Crashes and ambiguous writes require inspection.
fn receipt(state: &Path, host: &str, tool: &str) -> Result<PathBuf> {
    let id = hash(&(host, tool))?;
    Ok(state.join("updates").join(format!("{id}.json")))
}

pub fn apply(
    state: &Path,
    pool: &Pool,
    host: &str,
    tool: &str,
    [current, target]: [&str; 2],
    seen: Option<&Tool>,
    asked: bool,
) -> Result<Value> {
    fleet::allowed(pool, host)?;
    let tools = [tool.to_owned()];
    names(&tools)?;
    ensure!(
        version(current) && version(target) && newer(target, current),
        "expected an exact current version and a newer target"
    );
    fs::create_dir_all(state.join("updates"))?;
    let path = receipt(state, host, tool)?;
    let _guard = lock(&path.with_extension("lock"))?;
    if path.try_exists()? {
        let last: Receipt = read(&path)?;
        ensure!(
            last.version == 1 && last.host == host && last.tool == tool,
            "invalid update history"
        );
        if last.held() && !asked {
            // Only fresh evidence that the exact target or a newer version is
            // installed can clear an interrupted write. A maintenance pass
            // has just seen it, so it does not ask the provider again.
            let report;
            let row = if let Some(row) = seen {
                row
            } else {
                report = check(state, pool, host, &tools)?;
                &report.tools[tool]
            };
            let installed = row
                .current
                .as_deref()
                .is_some_and(|v| v == last.to || newer(v, &last.to));
            // A newer version repeats nothing. The one from before still answers, so nothing
            // is half in place either.
            let next = row.state == "available"
                && row.current.as_deref() == Some(current)
                && newer(target, &last.to);
            let read = matches!(row.state.as_str(), "current" | "available");
            if !(installed && read || next) {
                let next = format!(
                    "The update of {tool} to {} was not confirmed. Install that version or a \
                     newer one on {host} by hand, and Spool can update it again.",
                    last.to
                );
                return Ok(
                    json!({"status":"held","host":host,"tool":tool,"attempt":last,"result":row,"next":next}),
                );
            }
            if installed {
                let confirmed = Receipt {
                    status: "observed".into(),
                    ..last
                };
                save(&path, &confirmed)?;
                return Ok(json!({"status":"observed","host":host,"tool":tool,"result":row}));
            }
        }
        if matches!(last.status.as_str(), "updated" | "observed")
            && last.from == current
            && last.to == target
            && !asked
        {
            let next = format!(
                "Spool updated {tool} to {target} before. Whoever went back to {current} keeps \
                 that until the next version. Add --now to update it again."
            );
            return Ok(
                json!({"status":"already_attempted","host":host,"tool":tool,"attempt":last,"next":next}),
            );
        }
    }
    let mut receipt = Receipt {
        version: 1,
        host: host.into(),
        tool: tool.into(),
        from: current.into(),
        to: target.into(),
        at: now(),
        status: "started".into(),
    };
    save(&path, &receipt)?;
    let mut report = inspect(
        state,
        pool,
        host,
        &tools,
        Probe::Apply([current, target], asked),
    )?;
    let result = report
        .tools
        .remove(tool)
        .context("missing software result")?;
    receipt.status.clone_from(&result.state);
    save(&path, &receipt)?;
    Ok(json!({"status":receipt.status,"host":host,"tool":tool,"result":result}))
}
