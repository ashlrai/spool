//! A non-secret view of sign-in readiness on approved machines. This report
//! cannot authorize a call or transfer a user's provider identity.
use crate::{
    agents,
    fleet::{self, LOCAL, Scope, Snapshot},
    integrations,
    spec::{Map, Pool, hash, unique_map},
    store::{lock, now, save},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const FRESH_FOR: u64 = 900;
const SCRIPT: &[u8] = include_bytes!("../adapters/access.py");
#[cfg(target_os = "linux")]
const NO_FOLLOW: i32 = 0x20000;
#[cfg(target_os = "macos")]
const NO_FOLLOW: i32 = 0x100;
#[cfg(target_os = "windows")]
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;

#[derive(clap::Args)]
pub struct Options {
    /// Ask each tool with its own status command. That starts no sign-in.
    #[arg(long)]
    pub refresh: bool,
    /// Ask once an hour while no shift is checking sign-ins.
    #[arg(long, conflicts_with_all = ["refresh", "sign_in"])]
    pub if_idle: bool,
    /// Open a terminal in which you sign in to this tool, and wait until you are done.
    #[arg(long, value_name = "TOOL", conflicts_with = "refresh")]
    pub sign_in: Option<String>,
    /// Open no terminal. The inbox shows the page and the code with which you sign in on a phone.
    #[arg(long, requires = "sign_in")]
    pub code: bool,
    #[command(flatten)]
    pub scope: Scope,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Indicator {
    state: String,
    evidence: String,
    /// From here on it can end at any moment. Only Claude Code tells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ends_at: Option<u64>,
    /// Of the tool that said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Access {
    version: u8,
    observed_at: u64,
    platform: String,
    #[serde(deserialize_with = "unique_map")]
    providers: Map<Indicator>,
}
impl Snapshot for Access {
    const NAME: &'static str = "access";
    fn observed_at(&self) -> u64 {
        self.observed_at
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && self.observed_at > 0
                && matches!(self.platform.as_str(), "linux" | "macos" | "windows")
                && self.providers.values().all(|s| matches!(
                    (s.state.as_str(), s.evidence.as_str(), s.ends_at, &s.version),
                    ("signed_in", "status", _, _)
                        | ("signed_out", "status", None, _)
                        | ("unknown", "unsupported" | "unavailable", None, None)
                        | ("missing", "missing", None, None)
                ) && s.version.as_ref().is_none_or(|version| {
                    version.len() <= 20
                        && version.split('.').all(|part| {
                            !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
                        })
                })),
            "invalid sign-in report"
        );
        Ok(())
    }
}

fn report_path(pool: &Pool, state: &Path, host: &str, pool_hash: Option<&str>) -> Result<PathBuf> {
    match pool_hash {
        Some(pool_hash) => Access::path_with_hash(state, pool, pool_hash, host),
        None => Access::path(state, pool, host),
    }
}

fn cached_report(
    pool: &Pool,
    state: &Path,
    host: &str,
    pool_hash: Option<&str>,
) -> Result<Option<Access>> {
    let path = report_path(pool, state, host, pool_hash)?;
    Access::read_path(&path)
}

// Record the last report's observation time before the scan. Failure leaves
// that marker behind, so the same report cannot become fresh again. An
// unreadable report records the top of the range. A file written after that
// marker still counts when clearing it was interrupted.
fn refresh_host(
    pool: &Pool,
    state: &Path,
    host: &str,
    pool_hash: Option<&str>,
) -> Result<(Access, Option<String>)> {
    let path = report_path(pool, state, host, pool_hash)?;
    fs::create_dir_all(path.parent().unwrap())?;
    let _scan = lock(&path.with_extension("scan.lock"))?;
    let failed = path.with_extension("failed");
    // An unreadable report must not look newer than this scan.
    let previous = match Access::read_path(&path) {
        Ok(Some(row)) => row.observed_at,
        Ok(None) => 0,
        Err(_) => u64::MAX,
    };
    save(&failed, &[previous])?;
    let programs: Vec<_> = agents::programs()
        .map(|(_, name)| name.to_owned())
        .collect();
    let row = fleet::invoke_script::<Access>(pool, host, SCRIPT, &programs, 25_000)?;
    let stored = match pool_hash {
        Some(pool_hash) => row.store_with_hash(state, pool, pool_hash, host),
        None => row.store(state, pool, host),
    };
    let cache_error = match stored {
        Ok(()) => None,
        Err(error) => {
            row.validate()?;
            ensure!(
                now().abs_diff(row.observed_at) <= 300,
                "machine clock mismatch"
            );
            let next = format!("run access --host {host} --refresh to try again");
            Some(format!(
                "sign-in report could not be saved: {error}; {next}"
            ))
        }
    };
    if cache_error.is_none() {
        // Snapshot::store ignores an out-of-order result. Never use that result
        // to clear a failure for a newer observation.
        ensure!(
            Access::read_path(&path)?.is_some_and(|stored| stored.observed_at == row.observed_at),
            "sign-in check superseded"
        );
        fs::remove_file(failed)?;
    }
    Ok((row, cache_error))
}

/// From when on a sign-in can end at any moment, by the last report.
pub(crate) fn ends_at(pool: &Pool, state: &Path, host: &str, tool: &str) -> Option<u64> {
    let said = Access::cached(state, pool, host).ok()??;
    said.providers.get(tool)?.ends_at
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn no_follow(options: &mut fs::OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.custom_flags(NO_FOLLOW);
}

#[cfg(target_os = "windows")]
fn no_follow(options: &mut fs::OpenOptions) {
    use std::os::windows::fs::OpenOptionsExt;
    options.custom_flags(OPEN_REPARSE_POINT);
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(crate) fn read_marker(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    no_follow(&mut options);
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() > 64 {
        return None;
    }
    let mut text = String::new();
    file.take(65).read_to_string(&mut text).ok()?;
    (text.len() <= 64).then_some(text)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(crate) fn read_marker(_: &Path) -> Option<String> {
    None
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    let meta = fs::symlink_metadata(path).ok()?;
    meta.file_type().is_file().then_some(meta)?.modified().ok()
}

/// When Spool last asked the tools of a computer, even if it got no answer.
pub(crate) fn asked(pool: &Pool, state: &Path, host: &str) -> Option<u64> {
    let path = Access::path(state, pool, host).ok()?;
    let last = modified(&path).max(modified(&path.with_extension("failed")))?;
    Some(last.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

pub(crate) fn scan(pool: &Pool, state: &Path, hosts: &[String], refresh: bool) -> Map<Value> {
    let wanted: BTreeSet<&str> = hosts.iter().map(String::as_str).collect();
    let mut by_host: BTreeMap<&str, BTreeMap<&str, Vec<&str>>> = BTreeMap::new();
    for (worker, w) in &pool.resources {
        let host = w.host.as_deref().unwrap_or(LOCAL);
        if w.disabled || w.target.is_some() || !wanted.contains(host) {
            continue;
        }
        if let ("cli", Some(id)) = integrations::adapter(w, &pool.groups[&w.group].billing) {
            by_host
                .entry(host)
                .or_default()
                .entry(id)
                .or_default()
                .push(worker.as_str());
        }
    }
    let pool_hash = if hosts.is_empty() {
        None
    } else {
        hash(pool).ok()
    };
    fleet::parallel(hosts, |host| {
        let cached = || cached_report(pool, state, host, pool_hash.as_deref());
        let (view, cache_error, reason) = if refresh {
            match refresh_host(pool, state, host, pool_hash.as_deref()) {
                Ok((row, cache_error)) => (Some(row), cache_error, None),
                Err(error) => {
                    let reason = format!("sign-in scan failed: {error}");
                    (cached().ok().flatten(), None, Some(reason))
                }
            }
        } else {
            // Read the marker first so a successful replacement cannot
            // accidentally clear a failure for an older row already in hand.
            report_path(pool, state, host, pool_hash.as_deref())
                .and_then(|path| {
                    let failed = path.with_extension("failed");
                    let meta = match fs::symlink_metadata(&failed) {
                        Ok(meta) => meta,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            return Ok((Access::read_path(&path)?, true));
                        }
                        Err(error) => return Err(error.into()),
                    };
                    // The marker stores the observation time the scan started
                    // with. A newer saved report means removal was interrupted.
                    let started = meta
                        .file_type()
                        .is_file()
                        .then(|| read_marker(&failed))
                        .flatten()
                        .and_then(|text| {
                            let text = text.trim();
                            serde_json::from_str::<[u64; 1]>(text)
                                .map(|started| started[0])
                                .or_else(|_| serde_json::from_str::<u64>(text))
                                .ok()
                        });
                    let row = Access::read_path(&path)?;
                    let replaced = modified(&path)
                        .zip(modified(&failed))
                        .is_some_and(|(a, b)| a > b);
                    let finished = match (&row, started) {
                        (Some(saved), Some(prior)) if prior < u64::MAX => {
                            saved.observed_at > prior || replaced
                        }
                        // The unreadable sentinel is above every observation time. The replacement
                        // is the cache file written after that marker.
                        (Some(_), Some(_)) => replaced,
                        _ => false,
                    };
                    Ok((row, finished))
                })
                .map(|(row, finished)| {
                    let reason = "last sign-in check did not finish";
                    (row, None, (!finished).then(|| reason.to_owned()))
                })
                .unwrap_or_else(|_| {
                    let reason = "saved sign-in report could not be read";
                    (None, None, Some(reason.to_owned()))
                })
        };
        let scan_error = reason.map(|reason| {
            let next = format!("run access --host {host} --refresh to try again");
            format!("{reason}; {next}")
        });
        let failed = scan_error.is_some();
        let at = now();
        let mut out = json!({"scan_failed":failed,"fresh":false,"providers":{}});
        if let Some(error) = cache_error {
            out["cache_error"] = json!(error);
        }
        if let Some(error) = scan_error {
            out["scan_error"] = json!(error);
        }
        if let Some(row) = &view {
            out["observed_at"] = json!(row.observed_at);
            out["platform"] = json!(row.platform);
            out["fresh"] = json!(
                !failed
                    && row.observed_at.saturating_sub(at) <= 300
                    && at.saturating_sub(row.observed_at) < FRESH_FOR
            );
        }
        let by_provider = by_host.get(host);
        for (id, program) in agents::programs() {
            let workers = by_provider
                .and_then(|providers| providers.get(id))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut info = view
                .as_ref()
                .and_then(|v| v.providers.get(program))
                .map(|row| json!(row))
                .unwrap_or_else(|| json!({"state":"unknown","evidence":"unavailable"}));
            info["workers"] = json!(workers);
            out["providers"][id] = info;
        }
        out
    })
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let hosts = opts.scope.select(pool)?;
    let machines = scan(pool, state, &hosts, opts.refresh);
    Ok(json!({"version":1,"pool_sha256":hash(pool)?,"as_of":now(),"machines":machines}))
}
