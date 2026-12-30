//! Read only leader-bound turns. A queue job may share a pool and a writer,
//! but its private mission and candidate must never appear in a conversation.
use super::*;
use crate::spec::MAX;
use std::{fs::File, time::SystemTime};

/// A turn is saved right after what it says happened last. A disk on another computer can
/// have a clock that is so many seconds late.
const LATE: u64 = 300;

pub(super) fn checkpoint<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= (MAX * 4) as u64,
        "invalid leader checkpoint; start again under a new --id"
    );
    let raw = fs::read(path)?;
    crate::io_counts::read(raw.len());
    object(&raw).context("invalid leader checkpoint; start again under a new --id")
}

fn terminal(r: &Record) -> bool {
    matches!(r.status.as_str(), "verified" | "failed")
}

fn has_proof(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

// An empty proof was created and never written. It seals nothing.
fn sealed(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() && meta.len() == 0 => Ok(false),
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

// Completions are immutable. Record a separate digest for the entire receipt,
// including events and private replies. Mutable turns stay resumable through
// the engine's original input binding and outstanding reservation checks.
pub(super) fn save_completion(r: &Record, dir: &Path, s: &Snapshot) -> Result<()> {
    if s.pool_sha256.is_some() && terminal(r) {
        let path = dir.join("lead-completion.json");
        if !sealed(&path)? {
            if has_proof(&path)? {
                fs::remove_file(&path)?;
            }
            save(&path, &json!({"version":1,"sha256":hash(r)?}))?;
        }
        verify_completion(r, dir, s)?;
    }
    Ok(())
}

pub(super) fn verify_completion(r: &Record, dir: &Path, s: &Snapshot) -> Result<()> {
    let path = dir.join("lead-completion.json");
    if !sealed(&path)? {
        return Ok(());
    }
    let proof: Value = checkpoint(&path)?;
    let saved = fs::read(dir.join("record.json"))?;
    crate::io_counts::read(saved.len());
    ensure!(
        s.pool_sha256.is_some()
            && terminal(r)
            && proof == json!({"version":1,"sha256":hash(r)?})
            && saved == serde_json::to_vec_pretty(r)?,
        "leader receipt changed; start again under a new --id"
    );
    Ok(())
}

// A leftover lock file alone says nothing about liveness.
fn idle(dir: &Path) -> Result<bool> {
    let path = dir.join("lock");
    // A link would lock, and report on, a file outside this turn.
    ensure!(path.symlink_metadata()?.is_file(), "invalid leader lock");
    let file = File::open(path)?;
    match file.try_lock_shared() {
        Err(fs::TryLockError::WouldBlock) => Ok(false),
        Err(fs::TryLockError::Error(err)) => Err(err.into()),
        Ok(()) => Ok(true),
    }
}

fn status<'a>(dir: &Path, r: &'a Record, ledger: &Ledger) -> Result<(&'a str, u64)> {
    let hold = ledger.pending.get(&r.id);
    let units = hold.map_or(r.units, |h| h.total_units);
    let status = match r.status.as_str() {
        s @ ("verified" | "failed" | "abandoned" | "held") if hold.is_none() => s,
        s @ ("running" | "paused" | "uncertain") if s != "paused" || hold.is_none() => {
            if !idle(dir)? {
                "running"
            } else if hold.is_some() && (s == "uncertain" || r.unclear()) {
                "uncertain"
            } else if s == "paused" {
                "paused"
            } else {
                "interrupted"
            }
        }
        _ => anyhow::bail!("invalid leader status"),
    };
    Ok((status, units))
}

fn project(
    pool: &Pool,
    pool_hash: &str,
    ledger: &Ledger,
    dir: &Path,
    id: &str,
    include_text: bool,
    oldest: Option<&(u64, SystemTime, String)>,
) -> Result<Option<(u64, SystemTime, Value)>> {
    let map = dir.join(MAP_REPLY);
    if has_proof(&map)? {
        let reply: MapReply = checkpoint(&map)?;
        if reply.pool_sha256 != pool_hash {
            return Ok(None);
        }
        let modified = map.metadata()?.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        return Ok(Some((reply.at, modified, reply.row(id, include_text))));
    }
    let path = dir.join("record.json");
    let s = Snapshot::saved(&dir.join("lead.json"))?;
    if s.pool_sha256.as_ref().is_some_and(|h| h != pool_hash) {
        return Ok(None);
    }
    let r: Record = checkpoint(&path)?;
    if s.pool_sha256.is_none() && r.pool_sha256 != pool_hash {
        return Ok(None);
    }
    ensure!(
        r.id == id
            && r.pool_sha256 == pool_hash
            && r.batch_sha256 == Some(s.binding(id, r.all_in(), r.live)?)
            && pool
                .actions
                .get(&r.action)
                .is_some_and(|a| a.readers.is_empty() && s.resources.contains(&a.writer))
            && r.events
                .iter()
                .enumerate()
                .all(|(seq, e)| e["run"] == id && e["seq"] == seq),
        "invalid leader binding"
    );
    let plan = r.events.first().context("missing leader plan")?;
    let d = &plan["detail"];
    ensure!(
        plan["event"] == "plan"
            && d["input_sha256"] == r.input_sha256
            && d["pool_sha256"] == pool_hash
            && d["action"] == r.action
            && d["policy_sha256"] == r.policy_sha256
            && d["live"] == r.live,
        "invalid leader plan"
    );
    // A coordinator can stop after the final record but before its proof.
    let unsealed =
        terminal(&r) && s.pool_sha256.is_some() && !sealed(&dir.join("lead-completion.json"))?;
    verify_completion(&r, dir, &s)?;
    let (mut state, units) = status(dir, &r, ledger)?;
    if s.spoke && !matches!(state, "verified" | "running") {
        // Nobody asked, so nobody misses it.
        return Ok(None);
    }
    let (writer, handoffs) = r.route();
    let last = r.events.last().context("missing leader event")?;
    let at = last["at"].as_u64().context("missing leader time")?;
    ensure!(
        units.saturating_sub(r.refused()) <= u64::from(s.budget)
            && writer.is_none_or(|w| s.resources.iter().any(|id| id == w))
            && ((state == "verified") == r.candidate_sha256.is_some()),
        "invalid leader result"
    );
    if state == "verified" {
        ensure!(
            last["event"] == "check"
                && last["detail"]["passed"] == true
                && last["detail"]["snapshot_sha256"].as_str() == r.candidate_sha256.as_deref(),
            "invalid leader verification"
        );
    }
    if unsealed {
        state = if idle(dir)? { "interrupted" } else { "running" };
    }
    let modified = path
        .metadata()?
        .modified()
        .unwrap_or(SystemTime::UNIX_EPOCH);
    // A full page of newer turns would drop this row, so skip its receipt. The time of its
    // file did not tell.
    if oldest.is_some_and(|o| (at, modified, id) < (o.0, o.1, o.2.as_str())) {
        return Ok(None);
    }
    let files = s.files()?;
    // The verifier includes the path of the program, which is saved beside a turn. Without
    // that, another installation may read it and cannot go on with its exact mission.
    let resume = if !s.spoke
        && matches!(state, "paused" | "interrupted" | "held")
        && s.grants.is_empty()
        && !id.starts_with('-')
        && r.input_sha256 == hash(&(&s.mission()?, &files, &Map::<String>::new()))?
    {
        Some(json!({"allIn":r.all_in(), "live":r.live}))
    } else {
        None
    };
    let value = receipt(&r, dir, files)?;
    // Resuming saves the proof without a new call. Until then, hide the result.
    let value = if unsealed { Value::Null } else { value };
    let mut row = json!({"id":id,"at":at,"status":state,"units":units,"writer":writer,
        "uses":value["uses"],"elapsed_ms":value["elapsed_ms"],"bills":value["bills"],"looked":value["looked"],"why":value["why"],"handoffs":handoffs,"action":value["action"],"resume":resume});
    s.add_focus_metadata(&mut row);
    if s.spoke {
        row["spoke"] = json!(true);
    }
    if include_text {
        row["message"] = json!(if s.spoke { "" } else { &s.request.message });
        row["answer"] = value["answer"].clone();
    }
    if s.quotes(&r) {
        row["quoted"] = json!(true);
    }
    Ok(Some((at, modified, row)))
}

pub(super) fn list(pool: &Pool, state: &Path, limit: usize, include_text: bool) -> Result<Value> {
    let runs = state.join("runs");
    let mut unreadable = 0usize;
    let mut turns = std::collections::BTreeMap::new();
    let exists = match runs.symlink_metadata() {
        Ok(meta) => {
            ensure!(meta.is_dir(), "invalid run directory");
            true
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => return Err(err.into()),
    };
    if exists {
        let ledger = Ledger::load(state)?;
        let revision = hash(pool)?;
        let steps = acts::rows(state);
        // Newest first, so that older turns can be left alone. The runs of jobs are no
        // turns, and there can be thousands of them.
        let mut files = fs::read_dir(runs)?.collect::<std::io::Result<Vec<_>>>()?;
        files.retain(|f| !f.file_name().to_string_lossy().starts_with("q-"));
        let saved = |f: &fs::DirEntry| {
            let meta = f.file_type().ok().filter(|t| t.is_dir()).and_then(|_| {
                let dir = f.path();
                dir.join("record.json")
                    .symlink_metadata()
                    .ok()
                    .filter(|m| m.is_file())
                    .or_else(|| {
                        dir.join(MAP_REPLY)
                            .symlink_metadata()
                            .ok()
                            .filter(|m| m.is_file())
                    })
            });
            meta.and_then(|m| m.modified().ok())
        };
        let mut files: Vec<_> = files.into_iter().map(|f| (saved(&f), f)).collect();
        files.sort_by_key(|(saved, _)| std::cmp::Reverse(*saved));
        for (saved, file) in files {
            let Ok(id) = file.file_name().into_string() else {
                continue;
            };
            let kind = file.file_type()?;
            if identifier(&id).is_err() {
                continue;
            }
            if kind.is_symlink() {
                unreadable += 1;
                continue;
            }
            if !kind.is_dir() {
                continue;
            }
            // With a full page of newer turns, none that was saved before them is even read.
            let oldest = turns.keys().next().filter(|_| turns.len() == limit);
            let before = |(saved, oldest): (SystemTime, &(u64, SystemTime, String))| {
                let saved = saved.duration_since(SystemTime::UNIX_EPOCH);
                saved.is_ok_and(|at| at.as_secs() + LATE < oldest.0)
            };
            if saved.zip(oldest).is_some_and(before) {
                continue;
            }
            let dir = file.path();
            match has_proof(&dir.join("lead.json")).and_then(|lead| {
                if lead {
                    Ok(true)
                } else {
                    has_proof(&dir.join(MAP_REPLY))
                }
            }) {
                Ok(false) => continue,
                Err(_) => {
                    unreadable += 1;
                    continue;
                }
                Ok(true) => {}
            }
            // Never include a parser diagnostic or a corrupt turn's ID.
            match project(pool, &revision, &ledger, &dir, &id, include_text, oldest) {
                Err(_) => unreadable += 1,
                Ok(None) => {}
                Ok(Some((at, modified, mut row))) => {
                    if include_text {
                        let steps = acts::shown(state, &steps, &id);
                        if !steps.is_empty() {
                            row["steps"] = json!(steps);
                        }
                    }
                    turns.insert((at, modified, id), row);
                    if turns.len() > limit {
                        turns.pop_first();
                    }
                }
            }
        }
    }
    Ok(
        json!({"version":1, "turns":turns.into_values().rev().collect::<Vec<_>>(),
        "unreadable":unreadable}),
    )
}
