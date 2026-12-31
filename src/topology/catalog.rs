//! Evidence from the installed clients. The registry is intentionally closed:
//! a remote machine cannot inject arbitrary labels, tools or unvalidated states.
use crate::{
    fleet::{self, Snapshot},
    spec::{Map, Pool, unique_map},
    store::now,
    upkeep::tools,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;

const SCRIPT: &[u8] = include_bytes!("../../adapters/cloud_inventory.py");
pub(super) const PROVIDERS: [&str; 4] = ["codex", "claude", "devin", "grok"];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Capability {
    pub state: String,
    pub cli_version: Option<String>,
    pub local: bool,
    pub cloud: bool,
    pub evidence: Vec<String>,
    pub active_local: Option<u32>,
    /// When this was read, if the last look at it failed. No computer says this itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<u64>,
}

impl Capability {
    fn valid(&self, provider: &str) -> bool {
        if self.state != "ok" {
            return matches!(self.state.as_str(), "missing" | "failed" | "unrecognized")
                && self.cli_version.is_none()
                && !self.local
                && !self.cloud
                && self.evidence.is_empty()
                && self.active_local.is_none()
                && self.seen_at.is_none();
        }
        let Some(version) = self.cli_version.as_deref() else {
            return false;
        };
        if !tools::version(version)
            || version.split('.').count() != 3
            || !version
                .split('.')
                .all(|v| (1..=6).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()))
            || !self.evidence.windows(2).all(|e| e[0] < e[1])
        {
            return false;
        }
        let has = |id: &str| self.evidence.iter().any(|e| e == id);
        let (local, cloud, extra): (&str, &[&str], &[&str]) = match provider {
            "codex" => (
                "codex_exec",
                &[
                    "codex_exec_cloud",
                    "codex_cloud_legacy",
                    "codex_agents_cloud",
                ],
                &["codex_env", "codex_json", "codex_output_last_message"],
            ),
            "claude" => (
                "claude_print",
                &["claude_cloud"],
                &[
                    "claude_agents_json",
                    "claude_environment",
                    "claude_remote_control",
                ],
            ),
            "devin" => (
                "devin_print",
                &["devin_cloud"],
                &["devin_drs", "devin_blueprints"],
            ),
            "grok" => ("grok_single", &["grok_cloud"], &[]),
            _ => return false,
        };
        self.evidence
            .iter()
            .all(|e| e == local || cloud.contains(&e.as_str()) || extra.contains(&e.as_str()))
            && self.local == has(local)
            && self.cloud == cloud.iter().any(|e| has(e))
            && (!has("codex_env") || has("codex_exec_cloud"))
            && (!has("codex_exec_cloud") && !has("codex_json") && !has("codex_output_last_message")
                || self.local)
            && (!has("devin_blueprints") || has("devin_drs"))
            && (!has("grok_cloud")
                || version
                    .split('.')
                    .next()
                    .and_then(|x| x.parse::<u32>().ok())
                    .is_some_and(|n| n >= 2))
            && self
                .active_local
                .is_none_or(|n| n <= 1024 && has("claude_agents_json"))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Computer {
    pub freefall: bool,
    pub noca: bool,
    pub chatgpt_desktop: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Catalog {
    version: u8,
    pub observed_at: u64,
    pub computer_use: Computer,
    #[serde(deserialize_with = "unique_map")]
    pub providers: Map<Capability>,
}

impl Snapshot for Catalog {
    const NAME: &'static str = "cloud-inventory";
    fn observed_at(&self) -> u64 {
        self.observed_at
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && self.observed_at > 0
                && self.providers.len() == PROVIDERS.len()
                && PROVIDERS
                    .iter()
                    .all(|p| self.providers.get(*p).is_some_and(|s| s.valid(p)))
                && self
                    .providers
                    .values()
                    .all(|s| s.seen_at <= Some(self.observed_at)),
            "invalid cloud inventory"
        );
        Ok(())
    }
}
impl Catalog {
    /// A tool that was too slow once keeps what was known about it, with the time of that.
    fn keep(&mut self, old: Self) {
        for (tool, known) in old.providers {
            let row = self.providers.get_mut(&tool);
            if let Some(row) = row.filter(|row| row.state == "failed" && known.state == "ok") {
                let seen_at = known.seen_at.or(Some(old.observed_at));
                *row = Capability {
                    seen_at: seen_at.min(Some(self.observed_at)),
                    active_local: None,
                    ..known
                };
            }
        }
    }
}

pub(super) struct Scan {
    pub catalog: Option<Catalog>,
    pub failed: bool,
    pub cache_failed: bool,
}
pub(super) fn scan(pool: &Pool, state: &Path, hosts: &[String], online: bool) -> Map<Scan> {
    fleet::parallel(hosts, |host| {
        // A reading dated ahead would count as fresh on a later day.
        if online
            && let Ok(mut row) = fleet::invoke_script::<Catalog>(pool, host, SCRIPT, &[], 25_000)
            && row.observed_at <= now() + 300
            && row.providers.values().all(|s| s.seen_at.is_none())
        {
            if let Ok(Some(old)) = Catalog::cached(state, pool, host) {
                row.keep(old);
            }
            return Scan {
                cache_failed: row.store(state, pool, host).is_err(),
                catalog: Some(row),
                failed: false,
            };
        }
        let result = Catalog::cached(state, pool, host);
        Scan {
            failed: online || result.is_err(),
            catalog: result.ok().flatten(),
            cache_failed: false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_derived_evidence_can_claim_features() {
        let mut s = Capability {
            state: "ok".into(),
            cli_version: Some("1.0.116".into()),
            local: true,
            cloud: false,
            evidence: vec!["grok_single".into()],
            active_local: None,
            seen_at: None,
        };
        assert!(s.valid("grok"));
        s.cloud = true;
        assert!(!s.valid("grok"));
        s.evidence.insert(0, "grok_cloud".into());
        assert!(!s.valid("grok"));
        s.cli_version = Some("2.1.0".into());
        assert!(s.valid("grok"));
        s.evidence.push("private".into());
        assert!(!s.valid("grok"));
        s.evidence.pop();
        s.active_local = Some(4);
        assert!(!s.valid("grok"));
        assert!(!s.valid("codex"));
    }
}
