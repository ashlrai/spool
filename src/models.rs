//! Which model an agent works with, and which others it could.
pub(crate) mod name;
pub(crate) mod pick;

use crate::{
    outcomes::History,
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
    let Some(pick) = &r.pick else {
        return r.command.clone();
    };
    let mut args = r.command.iter().peekable();
    let mut argv = Vec::with_capacity(r.command.len());
    argv.extend(args.next().cloned()); // The program can itself look like a flag.
    while let Some(arg) = args.next_if(|arg| *arg != "--") {
        let flag = arg.split_once('=').map_or(arg.as_str(), |(flag, _)| flag);
        if !matches!(flag, "--model" | "--effort" | "--fast") {
            argv.push(arg.clone());
        } else if arg == "--model" || arg == "--effort" {
            args.next_if(|value| !value.starts_with("--"));
        }
    }
    let (model, effort) = (&pick.uses.model, &pick.uses.effort);
    for (flag, value) in [("--model", model), ("--effort", effort)] {
        let words = value.iter().flat_map(|value| [flag, value]);
        argv.extend(words.map(str::to_owned));
    }
    argv.extend(pick.uses.fast.map(|_| "--fast".to_owned()));
    argv.extend(args.cloned());
    argv
}

/// Which models each tool lists, and with which of them the agents did their latest jobs.
pub fn run(pool: &Pool, state: &Path) -> Result<Value> {
    let (ledger, at) = (Ledger::load(state)?, now());
    let mut history = History::default();
    history.refresh(state)?;
    Ok(json!({
        "version":1, "as_of":at, "pool_sha256":hash(pool)?,
        "offered":pick::offered(pool, &ledger), "work":history.work(pool, &ledger, at),
        "weeks":history.weeks(),
    }))
}

pub fn annotate<'a>(pool: &Pool, keys: impl Iterator<Item = &'a String>, value: &mut Value) {
    let picked: Map<_> = keys
        .filter_map(|id| Some((id.clone(), &pool.resources[id].pick.as_ref()?.exact)))
        .collect();
    if !picked.is_empty() {
        value["picked"] = json!(picked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(command: Value, uses: Value) -> Result<Resource> {
        let mut r: Resource = serde_json::from_value(json!({
            "group":"test", "command":command, "units":1, "context_bytes":1024
        }))?;
        r.pick = Some(serde_json::from_value(json!({"uses":uses, "exact":uses}))?);
        Ok(r)
    }

    #[cfg(unix)]
    #[test]
    fn a_chosen_model_replaces_inline_and_repeated_flags() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().canonicalize()?.join("args.json");
        let script = r#"import json, sys
sys.stdin.read()
with open(sys.argv[1], "w") as f:
    json.dump(sys.argv[2:], f)"#;
        let r = picked(
            json!([
                crate::transport::PYTHON,
                "-I",
                "-S",
                "-B",
                "-c",
                script,
                path,
                "--model=old",
                "--model",
                "older",
                "--effort=low",
                "--fast=true",
                "--",
                "--model=literal"
            ]),
            json!({"model":"new", "effort":"high"}),
        )?;
        let out = crate::transport::worker(&r, Some((b"{}", 60_000)), None, None)?;
        assert!(out.success);
        let args: Vec<String> = serde_json::from_slice(&std::fs::read(path)?)?;
        assert_eq!(
            args,
            [
                "--model",
                "new",
                "--effort",
                "high",
                "--",
                "--model=literal"
            ]
        );
        Ok(())
    }

    #[test]
    fn a_pick_keeps_the_program_and_appends_only_the_chosen_options() -> Result<()> {
        let mut r = picked(
            json!([
                "--model",
                "--model",
                "old",
                "--model",
                "older",
                "--model-name=keep",
                "--effort",
                "low",
                "--effort",
                "medium",
                "--fast",
                "--fast",
                "--fastest"
            ]),
            json!({"model":"new", "fast":true}),
        )?;
        assert_eq!(
            command(&r),
            [
                "--model",
                "--model-name=keep",
                "--fastest",
                "--model",
                "new",
                "--fast"
            ]
        );
        r.pick = None;
        assert_eq!(command(&r), r.command);
        Ok(())
    }

    #[test]
    fn a_missing_value_cannot_consume_the_separator() -> Result<()> {
        let r = picked(
            json!(["worker", "--effort", "--", "--model", "literal", "--fast"]),
            json!({"model":"new", "fast":true}),
        )?;
        assert_eq!(
            command(&r),
            [
                "worker", "--model", "new", "--fast", "--", "--model", "literal", "--fast"
            ]
        );
        Ok(())
    }
}
