//! A non-secret view of sign-in readiness on approved machines. This report
//! cannot authorize a call or transfer a user's provider identity.
use crate::{
    fleet::{self, LOCAL, Scope, Snapshot},
    integrations,
    spec::{Map, Pool, hash, unique_map},
    store::now,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

const PROVIDERS: [&str; 6] = ["codex", "claude", "devin", "grok", "agy", "gemini"];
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

pub(crate) fn scan(pool: &Pool, state: &Path, hosts: &[String], refresh: bool) -> Map<Value> {
    fleet::parallel(hosts, |host| {
        let cached = || Access::cached(state, pool, host);
        let result = if refresh {
            fleet::invoke_script::<Access>(pool, host, SCRIPT, &[], 25_000).and_then(|r| {
                r.store(state, pool, host)?;
                Ok(Some(r))
            })
        } else {
            cached()
        };
        let failed = result.is_err();
        let view = result.unwrap_or_else(|_| cached().ok().flatten());
        let at = now();
        let mut out = json!({"scan_failed":failed,"fresh":false,"providers":{}});
        if let Some(row) = &view {
            out["observed_at"] = json!(row.observed_at);
            out["platform"] = json!(row.platform);
            out["fresh"] = json!(
                !failed
                    && at
                        .checked_sub(row.observed_at)
                        .is_some_and(|n| n < FRESH_FOR)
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
            info["workers"] = json!(workers);
            out["providers"][p] = info;
        }
        out
    })
}
pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let hosts = opts.scope.select(pool)?;
    let machines = scan(pool, state, &hosts, opts.refresh);
    Ok(json!({"version":1,"pool_sha256":hash(pool)?,"as_of":now(),"machines":machines}))
}
