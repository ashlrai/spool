//! A non-secret view of sign-in readiness on approved machines. This report
//! cannot authorize a call or transfer a user's provider identity.
use crate::{
    agents,
    fleet::{self, LOCAL, Scope, Snapshot},
    integrations, sign_ins,
    spec::{Map, Pool, hash, unique_map},
    store::{held, lock, now, save},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    time::UNIX_EPOCH,
};

const FRESH_FOR: u64 = 900;
const SCRIPT: &[u8] = include_bytes!("../adapters/access.py");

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
                    ("signed_in", "status", None | Some(1..), _)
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

// Record the last report's observation time before the scan. Failure leaves
// that marker behind, so the same report cannot become fresh again. An
// unreadable report records the top of the range. A file written after that
// marker still counts when clearing it was interrupted.
fn refresh_host(
    pool: &Pool,
    path: &Path,
    host: &str,
    saved: &mut Option<Option<Access>>,
) -> Result<(Access, Option<String>)> {
    fleet::ensure_dir(path)?;
    let scan_lock = path.with_extension("scan.lock");
    fleet::check_file(&scan_lock)?;
    let _scan = lock(&scan_lock)?;
    let failed = path.with_extension("failed");
    fleet::check_file(&failed)?;
    // An unreadable or far-future report must not look newer than this scan.
    let previous = match Access::open(path) {
        Ok(Some(row)) => {
            let observed = if row.observed_at.saturating_sub(now()) <= 300 {
                row.observed_at
            } else {
                u64::MAX
            };
            *saved = Some(Some(row));
            observed
        }
        Ok(None) => {
            *saved = Some(None);
            0
        }
        Err(_) => {
            *saved = Some(None);
            u64::MAX
        }
    };
    save(&failed, &previous)?;
    // Text and lists look the same in JSON and in Python.
    let further: Map<_> = sign_ins::accounts(pool, host)
        .into_iter()
        .filter_map(|(name, account)| {
            let console = account.tool != "claude" && account.tool.starts_with("claude");
            let tool = if console { "claude" } else { &account.tool };
            let said = json!({"tool":tool,"env":account.env?,"organization":console});
            Some((sign_ins::in_report(&name), said))
        })
        .collect();
    let mut script = Vec::new();
    if !further.is_empty() {
        let text = json!(further).to_string();
        script.extend(format!("import json\nACCOUNTS = json.loads({})\n", json!(text)).bytes());
    }
    script.extend(SCRIPT);
    // Account names can be longer than an inventory argument. `ACCOUNTS` already names them.
    let programs: Vec<_> = agents::programs()
        .map(|(_, name)| name.to_owned())
        .collect();
    let row = fleet::invoke_script::<Access>(pool, host, &script, &programs, 25_000)?;
    let cache_error = match row.store_at(path) {
        Ok(()) => None,
        Err(error) => {
            row.validate()?;
            ensure!(
                now().abs_diff(row.observed_at) <= 300,
                "machine clock mismatch"
            );
            Some(format!("sign-in report could not be saved: {error}"))
        }
    };
    if cache_error.is_none() {
        // Snapshot::store ignores an out-of-order result. Never use that result
        // to clear a failure for a newer observation.
        *saved = Some(None);
        let stored = Access::open(path)?;
        let current = stored
            .as_ref()
            .is_some_and(|s| s.observed_at == row.observed_at);
        *saved = Some(stored);
        ensure!(current, "sign-in check superseded");
        fs::remove_file(failed)?;
    }
    Ok((row, cache_error))
}

/// From when on a sign-in can end at any moment, by the last report.
pub(crate) fn ends_at(pool: &Pool, state: &Path, host: &str, name: &str) -> Option<u64> {
    let said = Access::cached(state, pool, host).ok()??;
    said.providers.get(&sign_ins::in_report(name))?.ends_at
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    let meta = fs::symlink_metadata(path).ok()?;
    meta.file_type().is_file().then(|| meta.modified().ok())?
}

/// Whether somebody asks the tools of a computer just now.
pub(crate) fn asking(pool: &Pool, state: &Path, host: &str) -> bool {
    Access::path(state, pool, host).is_ok_and(|path| held(&path.with_extension("scan.lock")))
}

/// When Spool last asked the tools of a computer, even if it got no answer.
pub(crate) fn asked(pool: &Pool, state: &Path, host: &str) -> Option<u64> {
    let path = Access::path(state, pool, host).ok()?;
    if !fleet::check_dir(&path).ok()? {
        return None;
    }
    let last = modified(&path).max(modified(&path.with_extension("failed")))?;
    Some(last.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

pub(crate) fn scan(pool: &Pool, state: &Path, hosts: &[String], refresh: bool) -> Map<Value> {
    scan_with_hash(pool, state, hosts, refresh, hash(pool).ok().as_deref())
}

fn scan_with_hash(
    pool: &Pool,
    state: &Path,
    hosts: &[String],
    refresh: bool,
    pool_sha256: Option<&str>,
) -> Map<Value> {
    let wanted: BTreeSet<&str> = hosts.iter().map(String::as_str).collect();
    let mut enabled: BTreeSet<&str> = BTreeSet::new();
    let mut by_host: BTreeMap<&str, BTreeMap<String, Vec<&str>>> = BTreeMap::new();
    for (worker, w) in &pool.resources {
        if w.disabled {
            continue;
        }
        let host = w.host.as_deref().unwrap_or(LOCAL);
        if !wanted.contains(host) {
            continue;
        }
        if host != LOCAL {
            enabled.insert(host);
        }
        if w.target.is_some() {
            continue;
        }
        if let ("cli", Some(tool)) = integrations::adapter(w, &pool.groups[&w.group].billing) {
            by_host
                .entry(host)
                .or_default()
                .entry(
                    sign_ins::kept(pool, worker)
                        .map(|(_, name)| name)
                        .unwrap_or_else(|| sign_ins::named(w, tool)),
                )
                .or_default()
                .push(worker.as_str());
        }
    }
    let dir_ready = (!refresh && !hosts.is_empty())
        .then_some(pool_sha256)
        .flatten()
        .map(|sha| fleet::check_dir(&Access::place(state, sha, LOCAL)));
    fleet::parallel(hosts, |host| {
        let path = match pool_sha256 {
            Some(sha) => {
                let check = if host == LOCAL || enabled.contains(host) {
                    Ok(())
                } else {
                    fleet::allowed(pool, host)
                };
                check.map(|()| Access::place(state, sha, host))
            }
            None => Access::path(state, pool, host),
        };
        let (view, cache_error, reason) = if refresh {
            let mut saved = None;
            let result = path.and_then(|path| {
                let res = refresh_host(pool, &path, host, &mut saved);
                if res.is_err() && saved.is_none() {
                    saved = Some(Access::open(&path).ok().flatten());
                }
                res
            });
            match result {
                Ok((row, cache_error)) => (Some(row), cache_error, None),
                Err(error) => (
                    saved.flatten(),
                    None,
                    Some(format!("sign-in scan failed: {error}")),
                ),
            }
        } else {
            let mut dir_error = None;
            // Read the marker first so a successful replacement cannot
            // accidentally clear a failure for an older row already in hand.
            path.and_then(|path| {
                let ready = match &dir_ready {
                    Some(Ok(ready)) => *ready,
                    Some(Err(error)) => {
                        dir_error = Some(error.to_string());
                        anyhow::bail!("{error}");
                    }
                    None => fleet::check_dir(&path).inspect_err(|error| {
                        dir_error = Some(error.to_string());
                    })?,
                };
                if !ready {
                    return Ok((None, true));
                }
                let failed = path.with_extension("failed");
                let meta = match fs::symlink_metadata(&failed) {
                    Ok(meta) => meta,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        return Ok((Access::open(&path)?, true));
                    }
                    Err(error) => return Err(error.into()),
                };
                ensure!(
                    meta.file_type().is_file() && meta.len() <= 64,
                    "invalid sign-in marker"
                );
                // The marker stores the observation time the scan started
                // with. A newer saved report means removal was interrupted.
                let started = fs::read_to_string(&failed)
                    .ok()
                    .and_then(|text| serde_json::from_str::<u64>(text.trim()).ok());
                let row = Access::open(&path)?;
                let written_after = modified(&path)
                    .zip(modified(&failed))
                    .is_some_and(|(report, marker)| report > marker);
                let finished = match (&row, started) {
                    (Some(saved), Some(prior)) if prior < u64::MAX => {
                        saved.observed_at > prior || (saved.observed_at == prior && written_after)
                    }
                    // The unreadable sentinel is above every observation time. The replacement
                    // is the cache file written after that marker.
                    (Some(_), Some(_)) => written_after,
                    _ => false,
                };
                Ok((row, finished))
            })
            .map(|(row, finished)| {
                let reason = "last sign-in check did not finish";
                (row, None, (!finished).then(|| reason.to_owned()))
            })
            .unwrap_or_else(|_| {
                let reason = match dir_error {
                    Some(error) => format!("saved sign-in report could not be read: {error}"),
                    None => "saved sign-in report could not be read".to_owned(),
                };
                (None, None, Some(reason))
            })
        };
        let failed = reason.is_some();
        let at = now();
        let mut out = json!({"scan_failed":failed,"fresh":false,"providers":{}});
        let with_next = |msg| format!("{msg}; run access --host {host} --refresh to try again");
        if let Some(error) = cache_error {
            out["cache_error"] = json!(with_next(error));
        }
        if let Some(error) = reason {
            out["scan_error"] = json!(with_next(error));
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
        let names = agents::programs().map(|(id, program)| (id.to_owned(), program.to_owned()));
        let seconds = by_provider.into_iter().flat_map(|all| all.keys());
        let seconds = seconds.filter(|name| name.contains(':') || *name == "claude-console");
        let seconds = seconds.map(|name| (name.clone(), sign_ins::in_report(name)));
        for (id, program) in names.chain(seconds) {
            let workers = by_provider
                .and_then(|providers| providers.get(&id))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut info = view
                .as_ref()
                .and_then(|v| v.providers.get(&program))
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
    let pool_sha256 = hash(pool)?;
    let machines = scan_with_hash(
        pool,
        state,
        &hosts,
        opts.refresh,
        Some(pool_sha256.as_str()),
    );
    Ok(json!({"version":1,"pool_sha256":pool_sha256,"as_of":now(),"machines":machines}))
}
