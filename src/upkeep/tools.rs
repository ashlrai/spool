//! Inventory and exact-target updates for already installed provider tools.
//! Only the embedded adapter knows installer arguments or download sources.
use crate::{
    fleet::{self, Snapshot},
    spec::{Map, Pool, hash, read, unique_map},
    store::{lock, now, save, saved},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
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
fn newer(a: &str, b: &str) -> bool {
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
    detail: String,
    /// Since when a newer version is known, or lies ready beside the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    since: Option<u64>,
    #[serde(default)]
    observed_at: u64,
}

impl Tool {
    /// The app itself brought the new version. It takes its place once the app ends.
    pub fn restarts(&self) -> bool {
        self.detail == "restart_to_update"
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
                "available" => {
                    self.current.is_some()
                        && self.available.is_some()
                        && self.current != self.available
                }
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
    fn cache(&self, state: &Path, pool: &Pool, host: &str) -> Result<()> {
        // A targeted check must not erase other tools or refresh their ages.
        let mut merged = self.clone();
        if let Ok(Some(old)) = Report::cached(state, pool, host)
            && old.platform == self.platform
        {
            merged.observed_at = merged.observed_at.max(old.observed_at);
            for (id, v) in old.tools {
                merged.tools.entry(id).or_insert(v);
            }
        }
        merged.store(state, pool, host)
    }
}

enum Probe<'a> {
    Local,
    Check,
    Apply(&'a str, &'a str),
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
        Probe::Apply(a, b) => {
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
            timeout = if matches!(
                tools[0].as_str(),
                "cursor-cli" | "claude-desktop" | "claude-duet" | "grok-bot"
            ) {
                465_000
            } else {
                245_000
            };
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
    if let Probe::Apply(_, target) = mode {
        let result = &report.tools[&tools[0]];
        ensure!(
            !matches!(result.state.as_str(), "updated" | "current")
                || result.current.as_deref() == Some(target),
            "unexpected update result"
        );
    }
    let old = Report::cached(state, pool, host).ok().flatten();
    for (id, row) in &mut report.tools {
        row.observed_at = report.observed_at;
        let before = old.as_ref().and_then(|old| old.tools.get(id));
        let before = before.filter(|before| before.available == row.available);
        let known = row.current.as_deref().zip(row.available.as_deref());
        let waits = row.state == "available" || known.is_some_and(|(old, new)| newer(new, old));
        let since = row.since.or_else(|| before?.since);
        row.since = waits.then(|| since.unwrap_or(report.observed_at));
    }
    report.cache(state, pool, host)?;
    Ok(report)
}

pub fn inventory(state: &Path, pool: &Pool, host: &str, refresh: bool) -> Value {
    let cached = Report::cached(state, pool, host);
    // A collector runs alongside the connector pass only if there's no
    // recent complete software check. Preserve more informative versions.
    if refresh
        && !matches!(&cached,Ok(Some(v)) if v.tools.len()==TOOLS.len() && v.tools.values().all(|t| now().saturating_sub(t.observed_at)<3600))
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
    fleet::machines(pool)
        .iter()
        .filter_map(|host| Report::cached(state, pool, host).ok().flatten())
        .flat_map(|report| report.tools.into_values())
        .filter(|tool| tool.state == "available")
        .count()
}

/// When everybody was last asked.
const LOOKED: &str = "software-looked";

/// Whether an hour has passed since then.
pub fn due(state: &Path) -> bool {
    let age = saved(&state.join(LOOKED)).and_then(|at| at.elapsed().ok());
    age.is_none_or(|age| age >= Duration::from_secs(3600))
}

/// Know what waits on each computer without anybody asking. It changes nothing.
pub fn look(pool: &Pool, state: &Path) -> Result<()> {
    if due(state) {
        fs::File::create(state.join(LOOKED))?.set_modified(SystemTime::now())?;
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

pub fn apply(
    state: &Path,
    pool: &Pool,
    host: &str,
    tool: &str,
    current: &str,
    target: &str,
    seen: Option<&Tool>,
) -> Result<Value> {
    fleet::allowed(pool, host)?;
    let tools = [tool.to_owned()];
    names(&tools)?;
    ensure!(
        version(current) && version(target) && current != target,
        "expected exact current and target versions"
    );
    let dir = state.join("updates");
    fs::create_dir_all(&dir)?;
    // One in-flight effect per host/tool, shared by all pools in this
    // authority directory. Crashes and ambiguous writes require inspection.
    let id = hash(&(host, tool))?;
    let path = dir.join(format!("{id}.json"));
    let _guard = lock(&dir.join(format!("{id}.lock")))?;
    if path.try_exists()? {
        let last: Receipt = read(&path)?;
        ensure!(
            last.version == 1 && last.host == host && last.tool == tool,
            "invalid update history"
        );
        if matches!(last.status.as_str(), "started" | "failed" | "unknown") {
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
            if !installed || !matches!(row.state.as_str(), "current" | "available") {
                let next = format!(
                    "The update of {tool} to {} was not confirmed. Install that version or a \
                     newer one on {host} by hand, and Spool can update it again.",
                    last.to
                );
                return Ok(
                    json!({"status":"held","host":host,"tool":tool,"attempt":last,"result":row,"next":next}),
                );
            }
            let confirmed = Receipt {
                status: "observed".into(),
                ..last
            };
            save(&path, &confirmed)?;
            return Ok(json!({"status":"observed","host":host,"tool":tool,"result":row}));
        }
        if matches!(last.status.as_str(), "updated" | "observed")
            && last.from == current
            && last.to == target
        {
            return Ok(
                json!({"status":"already_attempted","host":host,"tool":tool,"attempt":last}),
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
    let mut report = inspect(state, pool, host, &tools, Probe::Apply(current, target))?;
    let result = report
        .tools
        .remove(tool)
        .context("missing software result")?;
    receipt.status.clone_from(&result.state);
    save(&path, &receipt)?;
    Ok(json!({"status":receipt.status,"host":host,"tool":tool,"result":result}))
}
