//! Count verified outcomes from the queue ledger. A merge counts only when its
//! checks passed and no revert landed inside the window. An agent's word is not
//! enough. Nothing here charges.
use anyhow::Result;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

const WINDOW: u64 = 604_800;

pub fn run() -> Result<Value> {
    let root = std::env::current_dir()?;
    Ok(json!({
        "verified_outcome": count(&ledger(&root), window(&root)),
        "billing": {"outcome": false},
    }))
}

fn window(root: &Path) -> u64 {
    let Ok(text) = fs::read_to_string(root.join("site/pricing.json")) else {
        return WINDOW;
    };
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| value["outcome"]["revert_window_seconds"].as_u64())
        .unwrap_or(WINDOW)
}

fn ledger(root: &Path) -> Vec<Value> {
    let mut lines = Vec::new();
    for name in ["outcomes.jsonl", "arrived.jsonl"] {
        let path = root.join(".spool/queue").join(name);
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        for line in text.lines().filter(|line| !line.is_empty()) {
            if let Ok(value) = serde_json::from_str(line) {
                lines.push(value);
            }
        }
    }
    lines
}

fn count(lines: &[Value], window: u64) -> u64 {
    let mut merges = BTreeMap::new();
    let mut reverts = BTreeMap::new();
    for line in lines {
        let Some(pr) = line["pr"].as_u64() else {
            continue;
        };
        let at = line["at"].as_u64().unwrap_or(0);
        if line["reverted"] == true {
            reverts
                .entry(pr)
                .and_modify(|old: &mut u64| *old = (*old).min(at))
                .or_insert(at);
            continue;
        }
        let merged = line["merged"] == true;
        let checks = line["checks"] == "passed" || line["checks_passed"] == true;
        if merged && checks {
            merges.entry(pr).or_insert(at);
        }
    }
    merges
        .into_iter()
        .filter(|(pr, merged_at)| {
            reverts
                .get(pr)
                .is_none_or(|reverted| reverted.saturating_sub(*merged_at) > window)
        })
        .count() as u64
}
