//! One authority per pool directory. Hold the ledger lock only while reserving
//! or releasing slots. Leave ambiguous reservations charged across crashes.
use crate::spec::*;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::{
    fs::File,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let dir = path.parent().unwrap();
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut temp, value)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

pub fn lock(path: &Path) -> Result<File> {
    let f = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    f.try_lock()
        .context("busy, another coordinator holds the lock")?;
    Ok(f)
}

pub fn run_dir(state: &Path, id: &str) -> Result<PathBuf> {
    identifier(id)?;
    Ok(state.join("runs").join(id))
}

#[derive(Default, Serialize, Deserialize, Clone)]
pub struct Ledger {
    #[serde(default, skip_serializing_if = "crate::quota::Usage::is_empty")]
    pub usage: crate::quota::Usage,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub unavailable: std::collections::BTreeSet<String>,
    pub spent: Map<u64>,
    pub pending: Map<Reservation>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Reservation {
    pub groups: Vec<String>,
    pub step: u8,
    pub role: String,
    pub total_units: u64,
}

impl Reservation {
    pub fn confirmed(&self, rec: &Record) -> bool {
        rec.units == self.total_units
            && rec.events.iter().any(|e| {
                e["event"] == "joined"
                    && e["detail"]["step"] == self.step
                    && e["detail"]["role"] == self.role
            })
    }
}

impl Ledger {
    pub fn balances(&self, pool: &Pool, at: u64) -> Value {
        let mut rows = self.usage.report(pool, at);
        for key in &self.unavailable {
            if pool.windows.contains_key(key) {
                rows[key]["remaining"] = json!(0);
                rows[key]["error"] = json!("collector unavailable");
            }
        }
        rows
    }
    pub fn load(state: &Path) -> Result<Self> {
        let path = state.join("capacity.json");
        if path.try_exists()? {
            read(&path)
        } else {
            Ok(Self::default())
        }
    }

    pub fn stage(&mut self, pool: &Pool, keys: &[String]) -> Result<Vec<String>> {
        self.stage_at(pool, keys, now())
    }

    pub fn stage_at(&mut self, pool: &Pool, keys: &[String], at: u64) -> Result<Vec<String>> {
        let mut active = Map::<u32>::new();
        for key in self.pending.values().flat_map(|p| &p.groups) {
            *active.entry(key.clone()).or_default() += 1;
        }
        let mut groups = vec![];
        for key in keys {
            let r = &pool.resources[key];
            let g = &pool.groups[&r.group];
            ensure!(
                g.expires_at.is_none_or(|expiry| expiry > at),
                "expired group {}",
                r.group
            );
            let count = active.entry(r.group.clone()).or_default();
            ensure!(*count < g.slots, "no free slots in {}", r.group);
            *count += 1;
            let used = self.spent.entry(r.group.clone()).or_default();
            ensure!(
                g.limit.saturating_sub(*used) >= u64::from(r.units),
                "quota exhausted in {}",
                r.group
            );
            for id in g.windows.iter().chain(&r.windows) {
                ensure!(
                    !self.unavailable.contains(id),
                    "collector unavailable for {id}"
                );
            }
            self.usage.charge(pool, key, at)?;
            *used += u64::from(r.units);
            groups.push(r.group.clone());
        }
        Ok(groups)
    }
}

pub fn change(state: &Path, f: impl FnOnce(&mut Ledger) -> Result<()>) -> Result<()> {
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.join("capacity.lock"))?;
    guard.lock()?;
    let mut ledger = Ledger::load(state)?;
    f(&mut ledger)?;
    save(&state.join("capacity.json"), &ledger)
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Record {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_sha256: Option<String>,
    pub id: String,
    pub input_sha256: String,
    pub pool_sha256: String,
    pub policy_sha256: String,
    pub action: String,
    #[serde(default)]
    pub live: bool,
    pub status: String,
    pub units: u64,
    pub events: Vec<Value>,
    pub candidate_sha256: Option<String>,
    pub replies: Map<Reply>,
    // Stage zero is the baseline. Keep selected IDs in the private
    // checkpoint, separate from metadata-only trace events.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub hint_ids: std::collections::BTreeMap<u8, Vec<String>>,
}

impl Record {
    pub fn event(&mut self, dir: &Path, kind: &str, detail: Value) -> Result<()> {
        self.events.push(
            json!({"seq":self.events.len(),"run":self.id,"at":now(),"event":kind,"detail":detail}),
        );
        save(&dir.join("record.json"), self)
    }

    pub fn summary(&self, dir: &Path) -> Result<Value> {
        if let Some(expected) = &self.candidate_sha256 {
            ensure!(
                tree_hash(&dir.join("candidate"))? == *expected,
                "verified candidate has changed"
            );
        }
        Ok(self.metadata(dir))
    }

    fn metadata(&self, dir: &Path) -> Value {
        json!({"run":self.id, "status":self.status, "units":self.units, "action":self.action, "live":self.live,
            "input_sha256":self.input_sha256,"policy_sha256":self.policy_sha256,"pool_sha256":self.pool_sha256,
            "candidate_sha256":self.candidate_sha256,
            "candidate":self.candidate_sha256.as_ref().map(|_|dir.join("candidate"))})
    }
}

pub fn tree_hash(dir: &Path) -> Result<String> {
    fn visit(root: &Path, dir: &Path, files: &mut Map<String>) -> Result<()> {
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "candidate directory replaced"
        );
        for item in fs::read_dir(dir)? {
            let item = item?;
            let path = item.path();
            if item.file_type()?.is_dir() {
                visit(root, &path, files)?;
            } else {
                ensure!(item.file_type()?.is_file(), "unexpected entry in candidate");
                files.insert(
                    path.strip_prefix(root)?
                        .to_str()
                        .context("invalid file name")?
                        .to_string(),
                    fs::read_to_string(path)?,
                );
            }
        }
        Ok(())
    }
    let mut files = Map::new();
    visit(dir, dir, &mut files)?;
    hash(&files)
}

pub fn settle(state: &Path, id: &str) -> Result<()> {
    let dir = run_dir(state, id)?;
    let _guard = lock(&dir.join("lock"))?;
    let mut record: Record = read(&dir.join("record.json"))?;
    let ledger = Ledger::load(state)?;
    let reservation = ledger.pending.get(id).context("no pending dispatch")?;
    ensure!(
        !reservation.confirmed(&record),
        "confirmed checkpoint, use resume"
    );
    record.units = reservation.total_units;
    record.status = "abandoned".into();
    record.event(&dir, "abandoned", json!({"refunded":false}))?;
    change(state, |ledger| {
        ledger.pending.remove(id);
        Ok(())
    })
}
