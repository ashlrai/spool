//! Count verified outcomes: pull requests of the loop whose checks had passed when they
//! were merged, and that nobody took back inside the window. An agent's word is not
//! enough. Nothing here charges.
use crate::flow;
use anyhow::Result;
use serde_json::{Value, json};
use std::{fs, path::Path};

const WINDOW: u64 = 604_800;

/// Those of the factory with this pool.
pub fn run(pool: &Path) -> Result<Value> {
    let root = pool.parent().unwrap_or(Path::new(""));
    Ok(json!({
        "verified_outcome": flow::verified(&root.join(".spool"), window(root)),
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
