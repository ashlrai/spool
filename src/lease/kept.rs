//! The lease that this computer keeps for a laptop that shares its queue with it, and the
//! checkpoint of whoever holds it. It answers what the one in the cloud (`cloudflare/`) answers.
//! The laptop asks over SSH and this computer asks directly, and nothing listens on a port.
use super::{Action, Book};
use crate::{
    peer::checkpoint::{HEAD, travels},
    spec::digest,
    store::{self, save, wait},
};
use anyhow::{Context, Result, anyhow, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// About how much one answer holds.
const MUCH: usize = 2_000_000;
/// The error of a lease that nobody opened here, or that somebody ended.
pub(crate) const UNSHARED: &str = "unshared";
const NO_HOLDER: &str = "this host does not hold the lease";

/// Its own clock, which tests make quicker.
fn clock() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let quick = since.unwrap_or_default().as_millis() * u128::from(super::pace()) / 1000;
    quick.try_into().unwrap_or(u64::MAX)
}

/// Not in the folder of a project, because the laptop knows only the name.
fn leases() -> Result<PathBuf> {
    Ok(store::home()?.join("leases"))
}

pub(crate) fn name_ok(name: &str) -> Result<()> {
    ensure!(
        (1..=64).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        "that is no name of a factory"
    );
    Ok(())
}

/// The answer to one question. A refusal is one, too, as it is in the cloud.
pub(crate) fn answer(name: &str, asked: &Value) -> Value {
    said(name, asked).unwrap_or_else(|err| json!({"error": format!("{err:#}")}))
}

fn said(name: &str, asked: &Value) -> Result<Value> {
    name_ok(name)?;
    let leases = leases()?;
    let dir = leases.join(name);
    let op = asked["op"].as_str().unwrap_or_default();
    if op == "open" {
        private(&dir)?;
    } else if !leases.exists() {
        // Nobody opened one, so a question leaves nothing behind.
        return missing(op);
    }
    // One question after the other. The lease goes with its folder, so the lock is beside it.
    let _alone = wait(&leases.join("lock"))?;
    let path = Book::path(&dir);
    let at = asked["at"].as_u64().unwrap_or_else(clock);
    if op == "leave" && dir.exists() {
        // Without this file there is no lease, whatever ends the rest.
        if path.exists() {
            fs::remove_file(&path)?;
        }
        fs::remove_dir_all(&dir)?;
    }
    if op == "open" && !path.exists() {
        // Either computer can remember a turn of an older lease with this name. No turn of
        // this one is the same.
        Book::new(at).save(&dir)?;
    }
    if !path.exists() {
        return missing(op);
    }
    let mut book = Book::load(&dir).with_context(|| {
        format!(
            "the lease {name} on the standby cannot be read. Nobody knows who works, so nothing \
             starts. Say spool cloud standby --off on both computers and share the queue anew"
        )
    })?;
    match op {
        "open" => {}
        "load_checkpoint" => return Ok(json!({"checkpoint": checkpoint(&dir)?})),
        "get_parts" => return get(&dir, asked),
        "put_parts" | "save_checkpoint" => {
            let holds = asked["host"] == book.holder.as_str() && asked["epoch"] == book.epoch;
            ensure!(holds, NO_HOLDER);
            return if op == "put_parts" {
                put(&dir, asked)
            } else {
                keep(&dir, asked)
            };
        }
        _ => {
            let action = serde_json::from_value::<Action>(asked.clone());
            let action = action.map_err(|_| anyhow!("unknown action"))?;
            if book.apply(action, at)? {
                book.save(&dir)?;
            }
        }
    }
    let mut view = book.view();
    // Each computer has its own clock, so it goes by this one to tell how long ago something was.
    view["at"] = json!(at);
    Ok(view)
}

/// Whoever leaves a lease that is not here has left it.
fn missing(op: &str) -> Result<Value> {
    Ok(match op {
        "leave" => json!({}),
        _ => json!({"error": UNSHARED}),
    })
}

/// The code of a person is in there.
fn private(dir: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    Ok(builder.create(dir)?)
}

/// Each text is a file that is called by its hash.
fn part(dir: &Path, hash: &str) -> Result<PathBuf> {
    let hex = hash.bytes().all(|byte| byte.is_ascii_hexdigit());
    ensure!(hash.len() == 64 && hex, "that is no hash");
    Ok(dir.join("parts").join(hash))
}

/// Keeps texts for the next checkpoint. Nobody reads them before that is saved.
fn put(dir: &Path, asked: &Value) -> Result<Value> {
    let parts: BTreeMap<String, String> =
        serde_json::from_value(asked["parts"].clone()).context("invalid parts")?;
    let all = dir.join("parts");
    private(&all)?;
    for (hash, text) in &parts {
        ensure!(
            digest(text.as_bytes()) == *hash,
            "this part is not what its hash says"
        );
        let path = part(dir, hash)?;
        if !path.exists() {
            let mut file = tempfile::NamedTempFile::new_in(&all)?;
            file.write_all(text.as_bytes())?;
            store::replace(file, &path)?;
        }
    }
    store::sync_directory(&all)?;
    Ok(json!({"kept": parts.len()}))
}

/// Takes a checkpoint once all of its parts are here. Until then it names the missing ones, and
/// the last one stays.
fn keep(dir: &Path, asked: &Value) -> Result<Value> {
    let records: BTreeMap<String, String> =
        serde_json::from_value(asked["records"].clone()).context("invalid records")?;
    if let Some(key) = records.keys().find(|name| !travels(name)) {
        return Ok(json!({"error": "refused", "key": key}));
    }
    ensure!(records.contains_key(HEAD), "a checkpoint has a head");
    let wanted: BTreeSet<&String> = records.values().collect();
    let mut missing = vec![];
    for hash in &wanted {
        if !part(dir, hash)?.is_file() {
            missing.push(hash);
        }
    }
    if !missing.is_empty() {
        return Ok(json!({"stored": false, "missing": missing}));
    }
    let new = json!({"host": asked["host"], "epoch": asked["epoch"], "records": records});
    save(&dir.join("checkpoint.json"), &new)?;
    for file in fs::read_dir(dir.join("parts"))? {
        let file = file?;
        // Also what an end in the middle of a write left there.
        let name = file.file_name().to_string_lossy().into_owned();
        if !wanted.contains(&name) {
            fs::remove_file(file.path())?;
        }
    }
    Ok(json!({"stored": true}))
}

fn checkpoint(dir: &Path) -> Result<Value> {
    match fs::read(dir.join("checkpoint.json")) {
        Ok(raw) => serde_json::from_slice(&raw).context("the lease lost its checkpoint"),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Value::Null),
        Err(err) => Err(err.into()),
    }
}

/// As many of these texts as fit into one answer, and at least one.
fn get(dir: &Path, asked: &Value) -> Result<Value> {
    let hashes: Vec<String> =
        serde_json::from_value(asked["hashes"].clone()).context("invalid hashes")?;
    let mut parts = BTreeMap::new();
    let mut much = 0;
    for hash in hashes {
        if much > MUCH {
            break;
        }
        let path = part(dir, &hash)?;
        ensure!(path.exists(), "this part is not here any more");
        let text = fs::read_to_string(path)?;
        much += text.len();
        parts.insert(hash, text);
    }
    Ok(json!({"parts": parts}))
}
