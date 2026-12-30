//! Which model an agent works with, and which others it could.
pub(crate) mod name;
pub(crate) mod pick;

use crate::{
    outcomes::{self, History},
    spec::{Map, Pool, Resource, hash},
    store::{Ledger, now},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn clean_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id.len() <= 128
        && !id.contains("..")
        && !id.contains("//")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:+/".contains(&b))
}

/// The command of a worker. What was picked takes the place of all that it says
/// about the model.
pub fn command(r: &Resource) -> Vec<String> {
    let mut argv = r.command.clone();
    let Some(pick) = &r.pick else { return argv };
    for (flag, value) in [("--model", 1), ("--effort", 1), ("--fast", 0)] {
        if let Some(i) = argv.iter().position(|s| s == flag) {
            argv.drain(i..argv.len().min(i + 1 + value));
        }
    }
    let (model, effort) = (&pick.uses.model, &pick.uses.effort);
    for (flag, value) in [("--model", model), ("--effort", effort)] {
        let words = value.iter().flat_map(|value| [flag, value]);
        argv.extend(words.map(str::to_owned));
    }
    argv.extend(pick.uses.fast.map(|_| "--fast".to_owned()));
    argv
}

/// Which models each tool lists, and with which of them the agents did their latest jobs.
/// With `weeks`, also how each worker did in each of so many last weeks.
pub fn run(pool: &Pool, state: &Path, weeks: Option<u16>) -> Result<Value> {
    let (ledger, at) = (Ledger::load(state)?, now());
    let mut history = History::default();
    history.refresh(state)?;
    let mut report = json!({
        "version":1, "as_of":at, "pool_sha256":hash(pool)?,
        "offered":pick::offered(pool, &ledger), "work":history.work(pool, &ledger, at),
    });
    if let Some(weeks) = weeks {
        report["weeks"] = outcomes::by_week(state, weeks.into(), at)?.into();
    }
    Ok(report)
}

pub fn annotate<'a>(pool: &Pool, keys: impl Iterator<Item = &'a String>, value: &mut Value) {
    let picked: Map<_> = keys
        .filter_map(|id| Some((id.clone(), &pool.resources[id].pick.as_ref()?.exact)))
        .collect();
    if !picked.is_empty() {
        value["picked"] = json!(picked)
    }
}
