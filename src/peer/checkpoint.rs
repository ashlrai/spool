//! Offline, versioned export of the queue state a standby needs to resume.
//!
//! Only an allowlist is read. Pairing books, vault files, auth, config, push
//! and chat state, and any other `.spool` path stay out. Unknown names inside
//! an allowlisted folder refuse the export rather than travel with it.
//!
//! A standby takes it into a factory without jobs as a whole: they all appear at once, after
//! everything they rely on is there. Into the factory that it once came from, and into one
//! that took an earlier one, only what changed on the other side since.
use super::common::{self, Common};
use crate::{
    queue::{
        ELSEWHERE, Queue,
        after::{ASKED, GIVEN},
    },
    spec::{Pool, digest, hash},
    store::{self, Ledger, Record},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime},
};

const VERSION: u8 = 1;

/// Job files the queue writes beside the frozen source tree.
const JOB_FILES: &[&str] = &[
    "mission.json",
    "receipt.json",
    "root.json",
    "revision.json",
    "grant.json",
    "notes.json",
    "split.json",
    // Somebody wants this job dropped as soon as its agent has ended.
    "cancel",
];

/// Run files that record an attempt.
const RUN_FILES: &[&str] = &["record.json"];
/// What a standby does not need: the lock of this computer, and what agents did here step by
/// step and in apps, which can name private things.
const RUN_SKIP: &[&str] = &["lock", "steps", "hands.jsonl", "hands.png"];
/// Lists of the plans that are still open. Each computer makes its own from the plans.
const PLAN_LISTS: &[&str] = &["open", "open-v2", "open-v2.next"];
/// Where `spool queue discover` keeps what each of its campaigns may do.
pub(super) const CAMPAIGNS: &str = "discovery";
/// And the pool that each of them began with. One goes on after an edit that allows no more.
const POOLS: &str = "discovery-pools";
/// Where a factory keeps what it took from another one last.
const COMMON: &str = "common.json";
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub version: u8,
    /// By the clock of this computer.
    #[serde(default)]
    pub made_at: u64,
    /// What the other computer has too, as far as this one knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub common: Option<Common>,
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<Value>,
    pub jobs: Vec<Job>,
    pub active: Vec<String>,
    pub plans: Vec<Named>,
    pub registered: Vec<Named>,
    /// What the jobs of each `spool queue discover` were approved for, as a fingerprint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub campaigns: Vec<Named>,
    /// The pool of each, with the fingerprints of its commands in place of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pools: Vec<Named>,
    pub runs: Vec<Run>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub id: String,
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub id: String,
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Named {
    pub id: String,
    pub body: Value,
}

impl Checkpoint {
    /// Each folder of the queue whose files are taken as they are.
    pub fn named(&self) -> [(&'static str, &Vec<Named>); 4] {
        [
            ("plans", &self.plans),
            ("registered", &self.registered),
            (CAMPAIGNS, &self.campaigns),
            (POOLS, &self.pools),
        ]
    }
}

/// Every command in a pool. A person writes it, so it can hold anything, also a key.
fn commands(pool: &mut Value) -> Vec<&mut Value> {
    let mut found = Vec::new();
    for (key, part) in pool.as_object_mut().into_iter().flatten() {
        match key.as_str() {
            "planner" | "check_inside" => found.push(part),
            "resources" | "collectors" => {
                let all = part.as_object_mut().into_iter().flatten();
                found.extend(all.filter_map(|(_, one)| one.get_mut("command")));
            }
            _ => {}
        }
    }
    found
}

/// A pool from the other computer, with the commands from the one here. Nothing if it has another
/// one there.
fn with_commands(mut pool: Value, here: &Path) -> Result<Option<Value>> {
    let mut own = serde_json::to_value(crate::spec::read::<Pool>(here)?)?;
    let mut known = BTreeMap::new();
    for command in commands(&mut own) {
        known.insert(hash(command)?, command.take());
    }
    for command in commands(&mut pool) {
        match command.as_str().and_then(|print| known.get(print)) {
            Some(own) => *command = own.clone(),
            None => return Ok(None),
        }
    }
    Ok(Some(pool))
}

pub fn export(state: &Path) -> Result<Value> {
    Ok(serde_json::to_value(collect(state)?)?)
}

/// Each folder of a checkpoint whose parts can travel one by one.
const SPLIT: [&str; 4] = ["jobs", "runs", "plans", "registered"];
/// All the rest of it.
pub(crate) const HEAD: &str = "head";

/// Whether a part of a checkpoint can have this name. No other one is taken, so a vault, a pairing,
/// a key, a setting or a chat stays where it is.
pub(crate) fn travels(name: &str) -> bool {
    let known = |(folder, id): (&str, &str)| {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte);
        SPLIT.contains(&folder) && (1..=200).contains(&id.len()) && id.bytes().all(plain)
    };
    name == HEAD || name.split_once('/').is_some_and(known)
}

/// Two changes right after each other can carry the same time. After this long there is only one.
const SETTLED: Duration = Duration::from_secs(2);

/// When a job last changed, and its run. Every file in there is written beside and then put into
/// its place, which changes the folder too.
type Stamp = [Option<SystemTime>; 2];

/// A checkpoint in parts: one for each job, run and plan, and `head`. Little of it changes from
/// one time to the next, so only that is read again and has to be sent.
#[derive(Default)]
pub(crate) struct Parts {
    /// The parts of the checkpoint, each with the hash of its text.
    pub hashes: BTreeMap<String, String>,
    /// The texts that were read and not sent yet, each under its hash.
    pub texts: BTreeMap<String, String>,
    /// The same as the hash of the head, without the time that is in it.
    pub head: String,
    seen: BTreeMap<String, (Stamp, Option<String>)>,
}

impl Parts {
    pub fn read(&mut self, state: &Path) -> Result<()> {
        let root = state_root(state)?;
        let mut before = std::mem::take(self);
        self.texts = std::mem::take(&mut before.texts);
        let stamp = |id: &str, run: Option<&String>| -> Stamp {
            let changed = |path: PathBuf| fs::metadata(path).and_then(|file| file.modified()).ok();
            [
                changed(root.join("queue/jobs").join(id)),
                run.and_then(|run| changed(root.join("runs").join(run))),
            ]
        };
        let settled = |stamp: &Stamp| {
            let old = |at: &SystemTime| at.elapsed().is_ok_and(|age| age > SETTLED);
            stamp.iter().flatten().all(old)
        };
        for id in job_names(&root)? {
            let names = |run: Option<&String>| {
                [
                    Some(format!("jobs/{id}")),
                    run.map(|run| format!("runs/{run}")),
                ]
            };
            if let Some((at, run)) = before.seen.get(&id)
                && *at == stamp(&id, run.as_ref())
            {
                for name in names(run.as_ref()).into_iter().flatten() {
                    if let Some(hash) = before.hashes.get(&name) {
                        self.hashes.insert(name, hash.clone());
                    }
                }
                self.seen.insert(id, (*at, run.clone()));
                continue;
            }
            // First the time, so what changes while this reads is read again.
            let known = before.seen.get(&id).and_then(|(_, run)| run.clone());
            let at = stamp(&id, known.as_ref());
            let (job, run) = read_job(&root, &id)?;
            let run_id = run.as_ref().map(|run| run.id.clone());
            let [job_name, run_name] = names(run_id.as_ref());
            self.add(job_name.unwrap_or_default(), serde_json::to_string(&job)?);
            if let (Some(name), Some(run)) = (run_name, run) {
                self.add(name, serde_json::to_string(&run)?);
            }
            if known == run_id && settled(&at) {
                self.seen.insert(id, (at, run_id));
            } else {
                // Read once more the next time.
                self.seen.insert(id, ([None, None], run_id));
            }
        }
        let mut head = serde_json::to_value(rest(&root)?)?;
        for folder in SPLIT {
            for row in head[folder].take().as_array().into_iter().flatten() {
                let id = row["id"].as_str().context("a part without a name")?;
                self.add(format!("{folder}/{id}"), row.to_string());
            }
        }
        self.add(HEAD.into(), head.to_string());
        head["made_at"] = Value::Null;
        self.head = digest(head.to_string().as_bytes());
        let used: BTreeSet<_> = self.hashes.values().collect();
        self.texts.retain(|hash, _| used.contains(hash));
        Ok(())
    }

    fn add(&mut self, name: String, text: String) {
        let hash = digest(text.as_bytes());
        self.hashes.insert(name, hash.clone());
        self.texts.insert(hash, text);
    }
}

/// Makes one checkpoint of its parts again.
pub(crate) fn joined(parts: &BTreeMap<String, String>) -> Result<Vec<u8>> {
    let head = parts.get(HEAD).context("a checkpoint without its head")?;
    let mut whole: Value = serde_json::from_str(head).context("invalid checkpoint")?;
    for folder in SPLIT {
        whole[folder] = json!([]);
    }
    for (name, text) in parts.iter().filter(|(name, _)| *name != HEAD) {
        let (folder, _) = name.split_once('/').context("invalid checkpoint")?;
        ensure!(SPLIT.contains(&folder), "invalid checkpoint");
        let part = serde_json::from_str(text).context("invalid checkpoint")?;
        whole[folder].as_array_mut().unwrap().push(part);
    }
    Ok(serde_json::to_vec(&whole)?)
}

pub fn parse(bytes: &[u8]) -> Result<Checkpoint> {
    let checkpoint: Checkpoint = serde_json::from_slice(bytes).context("invalid checkpoint")?;
    check(&checkpoint)?;
    Ok(checkpoint)
}

pub fn read_file(path: &Path) -> Result<Value> {
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    Ok(serde_json::to_value(parse(&bytes)?)?)
}

/// Put a checkpoint into a factory that has no jobs, or bring two together that went on
/// from the same one. After an error the same checkpoint can be tried again. One that looks older
/// than the last one needs its hash in `expect`.
pub fn restore(state: &Path, pool: &Path, file: &Path, expect: Option<&str>) -> Result<Value> {
    let bytes = fs::read(file).with_context(|| format!("read {}", file.display()))?;
    let print = digest(&bytes);
    ensure!(
        expect.is_none_or(|expect| expect == print),
        "this file has another sha256"
    );
    take(state, pool, &bytes, None, expect.is_some())
}

/// The same for a checkpoint that is not in a file. With `over`, the calls that the other
/// computer had open on itself are over in so many seconds, and not only when their time is. With
/// `last`, somebody knows that it is the newest, whatever the clock of that computer said.
pub(crate) fn take(
    state: &Path,
    pool: &Path,
    bytes: &[u8],
    over: Option<u64>,
    last: bool,
) -> Result<Value> {
    let checkpoint = parse(bytes)?;
    let mut marks = Common::of(&checkpoint)?;
    let spent: Option<Ledger> = checkpoint
        .capacity
        .clone()
        .map(serde_json::from_value)
        .transpose()
        .context("invalid checkpoint")?;
    fs::create_dir_all(state)?;
    let root = state_root(state)?;
    let dir = root.join("queue");
    inspect(&root, &dir)?;
    fs::create_dir_all(&dir)?;
    // No shift begins as long as this is held.
    let shift = store::lock_file(&dir.join("worker.lock"))?;
    let nobody_works = shift.try_lock().is_ok();
    // Whoever adds a job waits until the ones from the checkpoint are there.
    let queue = Queue::new(&root);
    let _alone = queue.edit()?;
    // One that was told to hand over keeps its jobs until they end, without that lock.
    let nobody_works = nobody_works && queue.finishing().is_empty();
    let jobs = dir.join("jobs");
    let ours = collect(&root)?;
    let alone = ours.jobs.is_empty();
    let before = common_of(&root)?;
    let mut known: Vec<&Common> = checkpoint.common.iter().chain(&before).collect();
    // Of two that never met, one can still be a copy that somebody made by hand. Then some jobs
    // are the same to the letter, and what the accounts used until then is counted on both.
    let mut copied = Common::of(&ours)?;
    copied
        .marks
        .retain(|key, mark| key.starts_with("jobs/") && marks.marks.get(key) == Some(mark));
    if before.is_some() {
        // An older program was cut off in its first takeover. It noted only what was counted.
        copied.spent.clear();
        copied.usage = <_>::default();
    }
    if !copied.marks.is_empty() && !known.iter().any(|common| common.jobs()) {
        known.push(&copied);
    }
    if let Some(before) = &before {
        ensure!(
            last || before.made_at <= checkpoint.made_at,
            "this checkpoint is older than the one that was restored here last. If you know that \
             it is newer, a clock was set since. Then add --expect {}",
            digest(bytes)
        );
    }
    if !alone {
        let shared = |job: &Job| {
            let key = format!("jobs/{}", job.id);
            known.iter().any(|c| c.marks.contains_key(&key))
        };
        ensure!(
            ours.jobs.iter().any(shared),
            "this factory has jobs of its own, and none that it shares with this checkpoint. \
             Restore it into a new one"
        );
        ensure!(
            nobody_works,
            "a shift works here and could be at the same jobs. End it with `spool queue stop`"
        );
    }
    let elsewhere = dir.join(ELSEWHERE);
    let mut guests: BTreeSet<String> = match inspect(&root, &elsewhere)? {
        Some(_) => serde_json::from_value(read_json(&root, &elsewhere)?)?,
        None => BTreeSet::new(),
    };
    let choice = common::choose(&ours, &checkpoint, &known, &guests)?;
    marks.follow(&known);
    let taken = |job: &&Job| choice.taken.contains(&format!("jobs/{}", job.id));
    let own: BTreeSet<&str> = ours.jobs.iter().map(|job| &*job.id).collect();
    let mine = |id: &str| own.contains(id);
    let new = checkpoint.jobs.iter().filter(|job| !mine(&job.id));
    guests.extend(new.map(|job| job.id.clone()));

    let stage = tempfile::tempdir_in(&dir)?;
    let staged = stage.path().join("jobs");
    fs::create_dir(&staged)?;
    let mut beside = BTreeMap::new();
    let mut runs = BTreeSet::new();
    for job in checkpoint.jobs.iter().filter(taken) {
        fs::create_dir(staged.join(&job.id))?;
        for (name, text) in &job.files {
            fresh(&staged.join(&job.id).join(name), text)?;
        }
        let id = run_of(&job.files);
        let Some(run) = checkpoint
            .runs
            .iter()
            .find(|run| Some(&run.id) == id.as_ref())
        else {
            continue;
        };
        for (name, text) in &run.files {
            let path = root.join("runs").join(&run.id).join(name);
            beside.insert(path, (text.clone(), mine(&job.id)));
        }
        runs.insert(&run.id);
    }
    for (folder, plans) in checkpoint.named() {
        for plan in plans {
            if choice.taken.contains(&format!("{folder}/{}", plan.id)) {
                let path = dir.join(folder).join(format!("{}.json", plan.id));
                let body = match folder {
                    POOLS => with_commands(plan.body.clone(), pool)?,
                    _ => Some(plan.body.clone()),
                };
                if let Some(body) = body {
                    beside.insert(path, (serde_json::to_string_pretty(&body)?, true));
                }
            }
        }
    }
    // A restore that was cut off can have left some of them.
    let mut missing = Vec::new();
    for (path, (text, known)) in &beside {
        match inspect(&root, path)? {
            Some(_) if read_text(&root, path)? == *text => {}
            Some(_) if !known => bail!(
                "this factory has another {}",
                path.strip_prefix(&root).unwrap_or(path).display()
            ),
            _ => missing.push((path, text)),
        }
    }
    if let Some(mut spent) = spent {
        if let Some(seconds) = over {
            // This second has begun already, and the other computer needs all of that time.
            let end = store::now() + seconds + 1;
            let pool: Pool = crate::spec::read(pool)?;
            for run in checkpoint.runs.iter().filter(|run| runs.contains(&run.id)) {
                let record = run.files.get("record.json");
                let record = record.and_then(|text| serde_json::from_str::<Record>(text).ok());
                // A worker on a third computer can go on without the one that asked it.
                if record.is_none_or(|record| !record.elsewhere(&pool))
                    && let Some(call) = spent.pending.get_mut(&run.id)
                {
                    call.until = Some(call.until.map_or(end, |until| until.min(end)));
                }
            }
        }
        store::change(&root, |here| {
            here.off = choice.off.clone();
            // If this is cut off right after that, the next try must not count it again.
            here.counted = Some((marks.spent.clone(), marks.usage.clone()));
            if alone {
                // What a person chose on this computer stays.
                spent.off = choice.off.clone();
                spent.counted = here.counted.clone();
                spent.uses.append(&mut here.uses.clone());
                let unused = here.spent.is_empty() && here.pending.is_empty();
                if unused || json!(&*here) == json!(spent) {
                    *here = spent;
                    return Ok(());
                }
                here.uses = spent.uses.clone();
            }
            // Who is signed in here and what is out of order here says nothing about the
            // other computer. What an account used does, wherever that was.
            for (group, units) in &spent.spent {
                let both = choice.spent.get(group).copied().unwrap_or(0);
                *here.spent.entry(group.clone()).or_default() += units.saturating_sub(both);
            }
            here.usage.join(&spent.usage, &choice.usage, store::now());
            for (group, until) in &spent.cooldowns {
                let own = here.cooldowns.entry(group.clone()).or_default();
                *own = (*own).max(*until);
            }
            // Whoever has the job has its open call too. Any other call stays where it is.
            here.pending.retain(|run, _| !runs.contains(run));
            spent.pending.retain(|run, _| runs.contains(run));
            here.pending.append(&mut spent.pending);
            Ok(())
        })?;
    }
    let paused = dir.join("paused");
    if choice.paused {
        place(&paused, "")?;
    } else {
        gone(fs::remove_file(paused))?;
    }
    // From here on the same checkpoint counts nothing twice. What was in common before still
    // tells which jobs to take, until all of them are here. Into a factory without jobs they all
    // come at once, and right after that they have to be known.
    let mut before = match alone {
        true => marks.marks.clone(),
        false => before.unwrap_or_default().marks,
    };
    before.extend(marks.switches());
    let halfway = Common {
        made_at: marks.made_at,
        marks: before,
        spent: marks.spent.clone(),
        usage: marks.usage.clone(),
    };
    store::save(&elsewhere, &guests)?;
    store::save(&dir.join(COMMON), &halfway)?;
    store::change(&root, |here| {
        here.counted = None;
        Ok(())
    })?;
    // A shift that waits here looks only at the lists of what is open. Whatever stands there
    // and has no job or plan yet keeps it waiting until this ends. The lists in the checkpoint
    // can be a moment older than the jobs, and what is missing there would never be done.
    let open = |job: &&Job| common::receipt(job).map_or(true, |e| e.open());
    let new = |folder: &'static str, id: &str| choice.taken.contains(&format!("{folder}/{id}"));
    let plans = checkpoint.registered.iter().map(|plan| &*plan.id);
    queue.expect(
        checkpoint
            .jobs
            .iter()
            .filter(taken)
            .filter(open)
            .map(|job| &*job.id),
        plans.filter(|id| new("registered", id)),
    )?;
    // A run that is not here yet comes as a whole, or a cut would leave a part of it.
    let (all, new) = (root.join("runs"), stage.path().join("runs"));
    let is_new = |path: &&Path| {
        path.iter()
            .next()
            .is_some_and(|run| !all.join(run).exists())
    };
    for (path, text) in missing {
        match path.strip_prefix(&all).ok().filter(is_new) {
            Some(file) => fresh(&new.join(file), text)?,
            None => place(path, text)?,
        }
    }
    fs::create_dir_all(&all)?;
    for run in &runs {
        let (dir, new) = (all.join(run), new.join(run));
        let is_new = new.exists();
        // Whoever reads a run locks it first, and `queue patch` does not make that file.
        store::lock_file(&if is_new { &new } else { &dir }.join("lock"))?;
        if is_new {
            store::rename(&new, &dir)?;
        }
    }
    store::sync_directory(&all)?;
    // A plan that has not begun relies on this folder, and has nothing in it yet.
    fs::create_dir_all(dir.join("plans"))?;
    if alone {
        gone(fs::remove_dir(&jobs))?;
        store::sync_directory(&staged)?;
        store::rename(&staged, &jobs)?;
    } else {
        // The pieces of a job come before it, as their names begin with its own. If this is cut
        // off, the next try still sees from which side the whole comes.
        for job in checkpoint.jobs.iter().rev().filter(taken) {
            let path = jobs.join(&job.id);
            if mine(&job.id) {
                store::rename(&path, &stage.path().join(format!("before-{}", job.id)))?;
            }
            store::rename(&staged.join(&job.id), &path)?;
        }
        store::sync_directory(&jobs)?;
    }
    for id in &choice.vain {
        // One that cannot be dropped costs a call at most. Nothing else here waits for that.
        let _ = queue.drop_piece(id);
    }
    store::save(&dir.join(COMMON), &marks)?;
    Ok(json!({
        "version": VERSION,
        "status": "restored",
        "jobs": checkpoint.jobs.iter().filter(taken).count(),
        "runs": runs.len(),
        "changed_on_both": choice.both,
        "paused": choice.paused,
    }))
}

/// Writes a file that must not be there, also not under a name that only differs in case.
fn fresh(path: &Path, text: &str) -> Result<()> {
    fs::create_dir_all(path.parent().context("refused path")?)?;
    let mut file = fs::File::create_new(path)?;
    file.write_all(text.as_bytes())?;
    store::sync_file(&file)
}

/// Writes a file so that it is there as a whole or not at all.
fn place(path: &Path, text: &str) -> Result<()> {
    let dir = path.parent().context("refused path")?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(text.as_bytes())?;
    store::replace(file, path)?;
    store::sync_directory(dir)
}

/// What is not there needs no removing.
fn gone(removed: std::io::Result<()>) -> Result<()> {
    match removed {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

fn collect(state: &Path) -> Result<Checkpoint> {
    let root = state_root(state)?;
    let mut checkpoint = rest(&root)?;
    for id in job_names(&root)? {
        let (job, run) = read_job(&root, &id)?;
        checkpoint.jobs.push(job);
        checkpoint.runs.extend(run);
    }
    let runs = &mut checkpoint.runs;
    runs.sort_by(|a, b| a.id.cmp(&b.id));
    runs.dedup_by(|a, b| a.id == b.id);
    Ok(checkpoint)
}

fn job_names(root: &Path) -> Result<Vec<String>> {
    let jobs = root.join("queue").join("jobs");
    if !exists_dir(root, &jobs)? {
        return Ok(Vec::new());
    }
    finished(root, &jobs)
}

/// A job, and its run once it has one.
fn read_job(root: &Path, id: &str) -> Result<(Job, Option<Run>)> {
    job_id(id)?;
    let dir = root.join("queue").join("jobs").join(id);
    ensure!(is_dir(root, &dir)?, "job {id} is not a directory");
    let files = job_files(root, &dir)?;
    let mut run = None;
    if let Some(id) = run_of(&files) {
        run_id(&id)?;
        let dir = root.join("runs").join(&id);
        // A folder without a record is no run yet. What was cut off can leave one.
        if inspect(root, &dir.join("record.json"))?.is_some() {
            let files = run_files(root, &dir, &mission_files(&files))?;
            run = Some(Run { id, files });
        }
    }
    let id = id.to_owned();
    Ok((Job { id, files }, run))
}

/// All of it but the jobs and their runs.
fn rest(root: &Path) -> Result<Checkpoint> {
    let mut active = Vec::new();
    let active_dir = root.join("queue").join("active");
    if exists_dir(root, &active_dir)? {
        for id in finished(root, &active_dir)? {
            job_id(&id)?;
            let path = active_dir.join(&id);
            ensure!(is_file(root, &path)?, "active marker {id} is not a file");
            active.push(id);
        }
        active.sort();
    }

    let mut pools = named_json(root, &root.join("queue").join(POOLS))?;
    for command in pools.iter_mut().flat_map(|pool| commands(&mut pool.body)) {
        *command = json!(hash(command)?);
    }
    Ok(Checkpoint {
        version: VERSION,
        made_at: store::now(),
        common: common_of(root)?,
        paused: paused(root)?,
        capacity: capacity(root)?,
        jobs: Vec::new(),
        active,
        plans: named_json(root, &root.join("queue").join("plans"))?,
        registered: named_json(root, &root.join("queue").join("registered"))?,
        campaigns: named_json(root, &root.join("queue").join(CAMPAIGNS))?,
        pools,
        runs: Vec::new(),
    })
}

fn check(checkpoint: &Checkpoint) -> Result<()> {
    ensure!(
        checkpoint.version == VERSION,
        "unknown checkpoint version {}",
        checkpoint.version
    );
    for job in &checkpoint.jobs {
        job_id(&job.id)?;
        for path in job.files.keys() {
            allowed_job_path(path)?;
        }
        ensure!(whole(&job.files), "job is missing mission or receipt");
    }
    for id in &checkpoint.active {
        job_id(id)?;
    }
    for (_, named) in checkpoint.named() {
        for one in named {
            job_id(&one.id)?;
        }
    }
    for campaign in &checkpoint.campaigns {
        let print = campaign.body.as_str().unwrap_or_default();
        let hex = print.bytes().all(|b| b.is_ascii_hexdigit());
        ensure!(print.len() == 64 && hex, "invalid campaign");
    }
    for run in &checkpoint.runs {
        run_id(&run.id)?;
        for path in run.files.keys() {
            allowed_run_path(path)?;
        }
    }
    Ok(())
}

fn state_root(state: &Path) -> Result<PathBuf> {
    ensure!(
        state
            .components()
            .all(|c| !matches!(c, Component::ParentDir)),
        "state path must not contain .."
    );
    let meta = fs::symlink_metadata(state).with_context(|| format!("state {}", state.display()))?;
    ensure!(!meta.file_type().is_symlink(), "state path is a symlink");
    ensure!(meta.is_dir(), "state path is not a directory");
    Ok(state.to_path_buf())
}

fn paused(root: &Path) -> Result<bool> {
    let path = root.join("queue").join("paused");
    Ok(inspect(root, &path)?.is_some_and(|meta| meta.is_file()))
}

/// What was in the checkpoint that was restored here last. If that was cut off, its calls can be in
/// the ledger already.
fn common_of(root: &Path) -> Result<Option<Common>> {
    let path = root.join("queue").join(COMMON);
    let mut common: Option<Common> = match inspect(root, &path)? {
        Some(_) => Some(serde_json::from_value(read_json(root, &path)?)?),
        None => None,
    };
    let counted = capacity(root)?.map(|mut ledger| ledger["counted"].take());
    if let Some((spent, usage)) = serde_json::from_value(counted.unwrap_or_default())? {
        let common = common.get_or_insert_default();
        (common.spent, common.usage) = (spent, usage);
    }
    Ok(common)
}

fn capacity(root: &Path) -> Result<Option<Value>> {
    let path = root.join("capacity.json");
    match inspect(root, &path)? {
        Some(_) => Ok(Some(read_json(root, &path)?)),
        None => Ok(None),
    }
}

fn job_files(root: &Path, dir: &Path) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    for name in finished(root, dir)? {
        let path = dir.join(&name);
        if JOB_FILES.contains(&name.as_str()) {
            files.insert(name, read_text(root, &path)?);
        } else {
            ensure!(name == "source", "unrecognized job file {name}");
            ensure!(is_dir(root, &path)?, "job source is not a directory");
        }
    }
    ensure!(whole(&files), "job is missing mission or receipt");
    // The files of a job that waits for others lie here while it gets new ones.
    let behind = common::receipt_in(&files).is_ok_and(|e| e.behind());
    let asked = dir.join(ASKED);
    if behind && inspect(root, &asked)?.is_some() {
        files.insert("mission.json".into(), read_text(root, &asked)?);
    }
    let named = mission_files(&files);
    let own = if behind && exists_dir(root, &dir.join(GIVEN))? {
        GIVEN
    } else {
        "source"
    };
    collect_named(root, dir, (own, "source"), &named, &mut files)?;
    Ok(files)
}

/// The files that a job works on. Its result has the same ones.
fn mission_files(job: &BTreeMap<String, String>) -> Vec<String> {
    let mission = job
        .get("mission.json")
        .map(|text| serde_json::from_str(text));
    let files = mission.and_then(|mission: serde_json::Result<Value>| {
        serde_json::from_value(mission.ok()?["files"].take()).ok()
    });
    files.unwrap_or_default()
}

fn whole(job: &BTreeMap<String, String>) -> bool {
    job.contains_key("mission.json") && job.contains_key("receipt.json")
}

fn run_files(root: &Path, dir: &Path, named: &[String]) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    for name in finished(root, dir)? {
        let path = dir.join(&name);
        if RUN_SKIP.contains(&name.as_str()) {
            ensure!(
                is_file(root, &path)? || is_dir(root, &path)?,
                "run {name} is not a local file"
            );
            continue;
        }
        if RUN_FILES.contains(&name.as_str()) {
            files.insert(name, read_text(root, &path)?);
        } else {
            ensure!(name == "candidate", "unrecognized run file {name}");
            ensure!(is_dir(root, &path)?, "candidate is not a directory");
        }
    }
    collect_named(root, dir, ("candidate", "candidate"), named, &mut files)?;
    Ok(files)
}

/// These files in a folder that people look into as well, under the name that it has there. What
/// else lies there is not of the job, such as what the Finder leaves behind.
fn collect_named(
    root: &Path,
    dir: &Path,
    (folder, there): (&str, &str),
    named: &[String],
    files: &mut BTreeMap<String, String>,
) -> Result<()> {
    for name in named {
        safe_rel(name)?;
        let path = dir.join(folder).join(name);
        if inspect(root, &path)?.is_some() {
            files.insert(format!("{there}/{name}"), read_text(root, &path)?);
        }
    }
    Ok(())
}

fn named_json(root: &Path, dir: &Path) -> Result<Vec<Named>> {
    let mut out = Vec::new();
    if !exists_dir(root, dir)? {
        return Ok(out);
    }
    for name in finished(root, dir)? {
        let half = [".lock", ".part", ".tmp"];
        if half.iter().any(|end| name.ends_with(end)) || PLAN_LISTS.contains(&name.as_str()) {
            continue;
        }
        let Some(id) = name.strip_suffix(".json") else {
            bail!("unrecognized plan file {name}");
        };
        job_id(id)?;
        out.push(Named {
            id: id.to_owned(),
            body: read_json(root, &dir.join(&name))?,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// The names in a folder that only Spool writes to. Only a file that is not finished yet begins
/// with a dot there, and what the Finder leaves beside them.
fn finished(root: &Path, dir: &Path) -> Result<Vec<String>> {
    ensure!(is_dir(root, dir)?, "{} is not a directory", dir.display());
    let mut names = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("non-utf8 name in state"))?;
        safe_name(&name)?;
        if !name.starts_with('.') {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

fn read_text(root: &Path, path: &Path) -> Result<String> {
    let bytes = read_bytes(root, path)?;
    String::from_utf8(bytes).context("checkpoint file is not utf-8")
}

fn read_json(root: &Path, path: &Path) -> Result<Value> {
    let text = read_text(root, path)?;
    serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))
}

fn read_bytes(root: &Path, path: &Path) -> Result<Vec<u8>> {
    walk_safe(root, path)?;
    let meta = fs::symlink_metadata(path)?;
    ensure!(!meta.file_type().is_symlink(), "refused symlink");
    ensure!(meta.is_file(), "expected a file");
    ensure!(under(root, path)?, "path left the state dir");
    Ok(fs::read(path)?)
}

fn walk_safe(root: &Path, path: &Path) -> Result<()> {
    inspect(root, path)?.context("missing path")?;
    Ok(())
}

/// Walk from the state root without following a symlink at any step.
fn inspect(root: &Path, path: &Path) -> Result<Option<fs::Metadata>> {
    ensure!(path.starts_with(root), "path left the state dir");
    let mut current = root.to_path_buf();
    let rest = path.strip_prefix(root).unwrap_or(path);
    let mut last = fs::symlink_metadata(root)?;
    ensure!(!last.file_type().is_symlink(), "refused symlink");
    for component in rest.components() {
        match component {
            Component::Normal(name) => current.push(name),
            Component::CurDir => {}
            _ => bail!("refused path"),
        }
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                ensure!(!meta.file_type().is_symlink(), "refused symlink");
                last = meta;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
    ensure!(under(root, path)?, "path left the state dir");
    Ok(Some(last))
}

fn exists_dir(root: &Path, path: &Path) -> Result<bool> {
    Ok(inspect(root, path)?.is_some_and(|meta| meta.is_dir()))
}

fn is_dir(root: &Path, path: &Path) -> Result<bool> {
    walk_safe(root, path)?;
    Ok(fs::symlink_metadata(path)?.is_dir())
}

fn is_file(root: &Path, path: &Path) -> Result<bool> {
    walk_safe(root, path)?;
    Ok(fs::symlink_metadata(path)?.is_file())
}

fn under(root: &Path, path: &Path) -> Result<bool> {
    let root = fs::canonicalize(root)?;
    let path = fs::canonicalize(path)?;
    Ok(path.starts_with(&root))
}

fn run_of(files: &BTreeMap<String, String>) -> Option<String> {
    let receipt: Value = serde_json::from_str(files.get("receipt.json")?).ok()?;
    receipt.get("run")?.as_str().map(str::to_owned)
}

fn job_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 94
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b)),
        "invalid job id"
    );
    Ok(())
}

fn run_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 96
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        "invalid run id"
    );
    Ok(())
}

fn allowed_job_path(path: &str) -> Result<()> {
    safe_rel(path)?;
    if JOB_FILES.contains(&path) {
        return Ok(());
    }
    ensure!(
        path.starts_with("source/") && path.len() > "source/".len(),
        "path is not on the checkpoint allowlist"
    );
    Ok(())
}

fn allowed_run_path(path: &str) -> Result<()> {
    safe_rel(path)?;
    if RUN_FILES.contains(&path) {
        return Ok(());
    }
    ensure!(
        path.starts_with("candidate/") && path.len() > "candidate/".len(),
        "path is not on the checkpoint allowlist"
    );
    Ok(())
}

fn safe_rel(path: &str) -> Result<()> {
    ensure!(!path.is_empty(), "empty path");
    let parsed = Path::new(path);
    ensure!(!parsed.is_absolute(), "absolute path");
    ensure!(!path.contains('\\') && !path.contains('\0'), "refused path");
    for component in parsed.components() {
        match component {
            Component::Normal(name) => {
                let name = name.to_str().context("non-utf8 path")?;
                safe_name(name)?;
            }
            _ => bail!("refused path"),
        }
    }
    Ok(())
}

fn safe_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name != "."
            && name != ".."
            && !name.contains('/')
            && !name.contains('\\'),
        "refused path"
    );
    Ok(())
}
