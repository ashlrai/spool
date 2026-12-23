//! A non-secret view of sign-in readiness on approved machines. This report
//! cannot authorize a call or transfer a user's provider identity.
use crate::{
    fleet::{self, LOCAL, Scope, Snapshot},
    inbox, integrations,
    spec::{Map, Pool, hash, unique_map},
    store::{lock, now, save},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};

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
                inbox::sign_ins(state, workers.iter().map(|id| (*id, true)));
            }
            info["workers"] = json!(workers);
            out["providers"][p] = info;
        }
        out
    })
}

/// A tool that said nobody is signed in to it, and the workers that need it.
pub(crate) struct Lapsed {
    pub(crate) tool: &'static str,
    pub(crate) host: String,
    pub(crate) workers: Vec<String>,
    pub(crate) at: u64,
    /// Whether it said so a moment ago.
    pub(crate) fresh: bool,
}

/// What each tool said last. Only a person can change that, so it stands until
/// somebody asks the tool again.
pub(crate) fn lapsed(pool: &Pool, state: &Path) -> Vec<Lapsed> {
    let mut out = vec![];
    for (host, row) in scan(pool, state, &fleet::machines(pool), false) {
        for tool in PROVIDERS {
            let said = &row["providers"][tool];
            let workers = said["workers"].as_array().into_iter().flatten();
            let workers = workers.filter_map(Value::as_str).map(str::to_owned);
            if said["state"] == "signed_out" {
                out.push(Lapsed {
                    tool,
                    host: host.clone(),
                    workers: workers.collect(),
                    at: row["observed_at"].as_u64().unwrap_or(0),
                    fresh: row["fresh"] == true,
                });
            }
        }
    }
    out
}

/// Workers whose tool said so a moment ago.
pub(crate) fn signed_out(pool: &Pool, state: &Path) -> BTreeSet<String> {
    let fresh = lapsed(pool, state).into_iter().filter(|tool| tool.fresh);
    fresh.flat_map(|tool| tool.workers).collect()
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let hosts = opts.scope.select(pool)?;
    let machines = scan(pool, state, &hosts, opts.refresh);
    Ok(json!({"version":1,"pool_sha256":hash(pool)?,"as_of":now(),"machines":machines}))
}
