//! A non-secret view of sign-in readiness on approved machines. This report
//! cannot authorize a call or transfer a user's provider identity.
use crate::{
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
    path::Path,
};

/// What the checks before calls found out about sign-ins.
const CHECKED: &str = "signed-out.json";
/// Each is also the name of its program. Cursor's is `cursor-agent`.
pub(crate) const PROVIDERS: [&str; 17] = [
    "codex",
    "claude",
    "devin",
    "grok",
    "agy",
    "gemini",
    "cursor-cli",
    "opencode",
    "copilot",
    "goose",
    "qwen",
    "kimi",
    "kiro-cli",
    "cline",
    "droid",
    "pi",
    "aider",
];
const FRESH_FOR: u64 = 900;
const SCRIPT: &[u8] = include_bytes!("../adapters/access.py");

#[derive(clap::Args)]
pub struct Options {
    /// Run supported, non-interactive status commands. Never starts a login.
    #[arg(long)]
    pub refresh: bool,
    #[command(flatten)]
    scope: Scope,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Indicator {
    state: String,
    evidence: String,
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
                && self.providers.len() == PROVIDERS.len()
                && self
                    .providers
                    .iter()
                    .all(|(id, s)| PROVIDERS.contains(&id.as_str())
                        && matches!(
                            (s.state.as_str(), s.evidence.as_str()),
                            ("signed_in" | "signed_out", "status")
                                | ("unknown", "unsupported" | "unavailable")
                                | ("missing", "missing")
                        )),
            "invalid sign-in report"
        );
        Ok(())
    }
}

// Record the last report's observation time before the scan. Failure leaves
// that marker behind, so the same report cannot become fresh again. An
// unreadable report records the top of the range. A file written after that
// marker still counts when clearing it was interrupted.
fn refresh_host(pool: &Pool, state: &Path, host: &str) -> Result<(Access, Option<String>)> {
    let path = Access::path(state, pool, host)?;
    fs::create_dir_all(path.parent().unwrap())?;
    let _scan = lock(&path.with_extension("scan.lock"))?;
    let failed = path.with_extension("failed");
    // An unreadable report must not look newer than this scan.
    let previous = match Access::cached(state, pool, host) {
        Ok(Some(row)) => row.observed_at,
        Ok(None) => 0,
        Err(_) => u64::MAX,
    };
    save(&failed, &previous)?;
    let row = fleet::invoke_script::<Access>(pool, host, SCRIPT, &[], 25_000)?;
    let cache_error = match row.store(state, pool, host) {
        Ok(()) => None,
        Err(error) => {
            row.validate()?;
            ensure!(
                now().abs_diff(row.observed_at) <= 300,
                "machine clock mismatch"
            );
            Some(error.to_string())
        }
    };
    if cache_error.is_none() {
        // Snapshot::store ignores an out-of-order result. Never use that result
        // to clear a failure for a newer observation.
        ensure!(
            Access::cached(state, pool, host)?
                .is_some_and(|stored| stored.observed_at == row.observed_at),
            "sign-in check superseded"
        );
        fs::remove_file(failed)?;
    }
    Ok((row, cache_error))
}

// The unreadable sentinel is above every observation time. The replacement
// is the cache file written after that marker.
fn modified_after(file: &Path, marker: &Path) -> bool {
    let stamped = |path: &Path| fs::metadata(path).and_then(|meta| meta.modified()).ok();
    matches!(
        (stamped(file), stamped(marker)),
        (Some(written), Some(marked)) if written > marked
    )
}

pub(crate) fn scan(pool: &Pool, state: &Path, hosts: &[String], refresh: bool) -> Map<Value> {
    fleet::parallel(hosts, |host| {
        let cached = || Access::cached(state, pool, host);
        let (view, cache_error, reason) = if refresh {
            match refresh_host(pool, state, host) {
                Ok((row, cache_error)) => (Some(row), cache_error, None),
                Err(error) => {
                    let reason = format!("sign-in scan failed: {error}");
                    (cached().ok().flatten(), None, Some(reason))
                }
            }
        } else {
            // Read the marker first so a successful replacement cannot
            // accidentally clear a failure for an older row already in hand.
            Access::path(state, pool, host)
                .and_then(|path| {
                    let failed = path.with_extension("failed");
                    if !failed.try_exists()? {
                        return Ok((cached()?, true));
                    }
                    // The marker stores the observation time the scan started
                    // with. A newer saved report means removal was interrupted.
                    let started = fs::read_to_string(&failed)
                        .ok()
                        .and_then(|text| serde_json::from_str::<u64>(text.trim()).ok());
                    let row = cached()?;
                    let finished = match (&row, started) {
                        (Some(saved), Some(prior)) if prior < u64::MAX => saved.observed_at > prior,
                        (Some(_), Some(_)) => modified_after(&path, &failed),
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
        for p in PROVIDERS {
            let workers: Vec<_> = pool
                .resources
                .iter()
                .filter_map(|(id, w)| {
                    let provider = integrations::adapter(w, &pool.groups[&w.group].billing);
                    (!w.disabled
                        && w.target.is_none()
                        && w.host.as_deref().unwrap_or(LOCAL) == host
                        && provider == ("cli", Some(p)))
                        .then_some(id)
                })
                .collect();
            let mut info = view
                .as_ref()
                .map(|v| json!(v.providers[p]))
                .unwrap_or_else(|| json!({"state":"unknown","evidence":"unavailable"}));
            if refresh && !failed && info["state"] == "signed_in" {
                let _ = learn(state, workers.iter().map(|id| (*id, true)));
            }
            info["workers"] = json!(workers);
            out["providers"][p] = info;
        }
        out
    })
}

/// Workers that a check before a call found signed out, and since when.
fn checked(state: &Path) -> Map<u64> {
    let saved = fs::read(state.join(CHECKED)).ok();
    saved
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

/// Keep what such checks found out: whether somebody is signed in. A report
/// that checks nothing could not say it, and no call depends on it.
pub(crate) fn learn<'a>(
    state: &Path,
    found: impl Iterator<Item = (&'a String, bool)>,
) -> Result<()> {
    let known = checked(state);
    let news: Vec<_> = found
        .filter(|(id, signed_in)| known.contains_key(*id) == *signed_in)
        .collect();
    if news.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(state)?;
    let path = state.join(CHECKED);
    let _change = lock(&path.with_extension("lock"))?;
    let mut known = checked(state);
    for (id, signed_in) in news {
        if signed_in {
            known.remove(id);
        } else {
            known.insert(id.clone(), now());
        }
    }
    save(&path, &known)
}

/// Workers that need a sign-in which nobody has made.
pub(crate) struct Lapsed {
    pub(crate) workers: Vec<String>,
    pub(crate) at: u64,
    /// Whether that is from a moment ago or from the last check.
    fresh: bool,
    /// Whether the tool itself said so. Then it can be asked again.
    pub(crate) asked: bool,
}

/// Every missing sign-in by its tool and computer. A worker that Spool does not
/// know has its own ID for a tool. Only a person can change it, so it stands
/// until somebody asks or checks again.
pub(crate) fn lapsed(pool: &Pool, state: &Path) -> BTreeMap<(String, String), Lapsed> {
    let mut out = BTreeMap::new();
    for (host, row) in scan(pool, state, &fleet::machines(pool), false) {
        for tool in PROVIDERS {
            let said = &row["providers"][tool];
            if said["state"] == "signed_out" {
                let workers = said["workers"].as_array().into_iter().flatten();
                let workers = workers.filter_map(Value::as_str).map(str::to_owned);
                let lapsed = Lapsed {
                    workers: workers.collect(),
                    at: row["observed_at"].as_u64().unwrap_or(0),
                    fresh: row["fresh"] == true,
                    asked: true,
                };
                out.insert((tool.to_owned(), host.clone()), lapsed);
            }
        }
    }
    for (id, at) in checked(state) {
        let Some(r) = pool.resources.get(&id) else {
            continue;
        };
        let tool = integrations::adapter(r, &pool.groups[&r.group].billing).1;
        let host = r.host.as_deref().unwrap_or(LOCAL);
        let tool = out
            .entry((tool.unwrap_or(&id).to_owned(), host.to_owned()))
            .or_insert(Lapsed {
                workers: vec![],
                at,
                fresh: true,
                asked: false,
            });
        tool.fresh = true;
        if !tool.workers.contains(&id) {
            tool.workers.push(id);
        }
    }
    out
}

/// Workers that nobody is signed in for.
pub(crate) fn signed_out(pool: &Pool, state: &Path) -> BTreeSet<String> {
    let fresh = lapsed(pool, state).into_values().filter(|tool| tool.fresh);
    fresh.flat_map(|tool| tool.workers).collect()
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let hosts = opts.scope.select(pool)?;
    let machines = scan(pool, state, &hosts, opts.refresh);
    Ok(json!({"version":1,"pool_sha256":hash(pool)?,"as_of":now(),"machines":machines}))
}
