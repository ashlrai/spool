use super::tools::{TOOLS, Tool, newer, version};
use crate::{
    fleet::LOCAL,
    spec::Map,
    store::{Ledger, now},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum HandoffBlocker {
    StaleInventory,
    MissingExactVersion,
    NotNewerVersion,
    ActiveJobsOrSession,
    ActivityUnavailable,
    AuthorizationUnverified,
}

impl HandoffBlocker {
    fn status(self) -> &'static str {
        match self {
            Self::StaleInventory | Self::AuthorizationUnverified => "unknown",
            Self::MissingExactVersion
            | Self::NotNewerVersion
            | Self::ActiveJobsOrSession
            | Self::ActivityUnavailable => "blocked",
        }
    }
}

fn inventory_blocker(row: &Tool, at: u64) -> Option<HandoffBlocker> {
    if !row.fresh_at(at) {
        return Some(HandoffBlocker::StaleInventory);
    }
    let versions = row
        .current
        .as_deref()
        .zip(row.available.as_deref())
        .filter(|(from, to)| version(from) && version(to));
    match versions {
        None => Some(HandoffBlocker::MissingExactVersion),
        Some((from, to)) if !newer(to, from) => Some(HandoffBlocker::NotNewerVersion),
        Some(_) => None,
    }
}

fn local_blocker(state: &Path) -> HandoffBlocker {
    match Ledger::load(state) {
        Ok(ledger)
            if !ledger.pending.is_empty() || !ledger.sessions.is_empty() || super::works(state) =>
        {
            HandoffBlocker::ActiveJobsOrSession
        }
        Ok(_) => HandoffBlocker::AuthorizationUnverified,
        Err(_) => HandoffBlocker::ActivityUnavailable,
    }
}

pub(super) fn status(state: &Path, machines: &Map<Value>) -> Map<Vec<Value>> {
    let at = now();
    let mut local = None;
    machines
        .iter()
        .filter_map(|(host, report)| {
            let mut rows = Vec::new();
            for tool in TOOLS {
                let Some(row) = report["tools"].get(tool).and_then(|v| Tool::deserialize(v).ok())
                else {
                    continue;
                };
                if row.state != "manual"
                    || !matches!(row.detail.as_str(), "use_app_updater" | "use_vendor_updater")
                {
                    continue;
                }
                let blocker = inventory_blocker(&row, at).unwrap_or_else(|| {
                    if host == LOCAL {
                        *local.get_or_insert_with(|| local_blocker(state))
                    } else {
                        HandoffBlocker::AuthorizationUnverified
                    }
                });
                // An inventory row cannot prove a current grant or signed readback.
                rows.push(json!({
                    "tool":tool, "detail":row.detail,
                    "current":row.current, "available":row.available, "status":blocker.status(), "blocker":blocker
                }));
            }
            (!rows.is_empty()).then(|| (host.clone(), rows))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn future_or_missing_inventory_does_not_count_as_fresh() {
        let row = |observed_at| {
            Tool::deserialize(json!({
                "state":"manual", "detail":"use_app_updater", "manager":"app",
                "current":"1.0", "available":"2.0", "observed_at":observed_at
            }))
            .unwrap()
        };
        for observed_at in [0, 6400, 10001] {
            assert!(matches!(
                inventory_blocker(&row(observed_at), 10000),
                Some(HandoffBlocker::StaleInventory)
            ));
        }
        for observed_at in [6401, 10000] {
            assert!(inventory_blocker(&row(observed_at), 10000).is_none());
        }
    }
}
