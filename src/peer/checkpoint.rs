//! Offline, versioned export of the queue state a standby needs to resume.
//!
//! Only an allowlist is read. Pairing books, vault files, auth, config, push
//! and chat state, and any other `.spool` path stay out. Unknown names inside
//! an allowlisted folder refuse the export rather than travel with it.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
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
/// How the names of files begin that are not finished yet. A crash can leave one behind.
const UNFINISHED: &str = ".tmp";

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub version: u8,
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<Value>,
    pub jobs: Vec<Job>,
    pub active: Vec<String>,
    pub plans: Vec<Named>,
    pub registered: Vec<Named>,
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

pub fn export(state: &Path) -> Result<Value> {
    Ok(serde_json::to_value(collect(state)?)?)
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

fn collect(state: &Path) -> Result<Checkpoint> {
    let root = state_root(state)?;
    let mut jobs = Vec::new();
    let mut runs = Vec::new();
    let jobs_dir = root.join("queue").join("jobs");
    if exists_dir(&root, &jobs_dir)? {
        for id in names(&root, &jobs_dir)? {
            job_id(&id)?;
            let dir = jobs_dir.join(&id);
            ensure!(is_dir(&root, &dir)?, "job {id} is not a directory");
            let files = job_files(&root, &dir)?;
            if let Some(run) = run_of(&files) {
                run_id(&run)?;
                let run_dir = root.join("runs").join(&run);
                if exists_dir(&root, &run_dir)? {
                    runs.push(Run {
                        id: run,
                        files: run_files(&root, &run_dir)?,
                    });
                }
            }
            jobs.push(Job { id, files });
        }
    }
    jobs.sort_by(|a, b| a.id.cmp(&b.id));
    runs.sort_by(|a, b| a.id.cmp(&b.id));
    runs.dedup_by(|a, b| a.id == b.id);

    let mut active = Vec::new();
    let active_dir = root.join("queue").join("active");
    if exists_dir(&root, &active_dir)? {
        for id in names(&root, &active_dir)? {
            job_id(&id)?;
            let path = active_dir.join(&id);
            ensure!(is_file(&root, &path)?, "active marker {id} is not a file");
            active.push(id);
        }
        active.sort();
    }

    Ok(Checkpoint {
        version: VERSION,
        paused: paused(&root)?,
        capacity: capacity(&root)?,
        jobs,
        active,
        plans: named_json(&root, &root.join("queue").join("plans"))?,
        registered: named_json(&root, &root.join("queue").join("registered"))?,
        runs,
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
    }
    for id in &checkpoint.active {
        job_id(id)?;
    }
    for plan in checkpoint.plans.iter().chain(&checkpoint.registered) {
        job_id(&plan.id)?;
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
        } else if name == "source" {
            ensure!(is_dir(root, &path)?, "job source is not a directory");
            collect_tree(root, &path, "source", &mut files)?;
        } else {
            bail!("unrecognized job file {name}");
        }
    }
    ensure!(
        files.contains_key("mission.json") && files.contains_key("receipt.json"),
        "job is missing mission or receipt"
    );
    Ok(files)
}

fn run_files(root: &Path, dir: &Path) -> Result<BTreeMap<String, String>> {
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
        } else if name == "candidate" {
            ensure!(is_dir(root, &path)?, "candidate is not a directory");
            collect_tree(root, &path, "candidate", &mut files)?;
        } else {
            bail!("unrecognized run file {name}");
        }
    }
    ensure!(
        files.contains_key("record.json"),
        "run is missing record.json"
    );
    Ok(files)
}

fn collect_tree(
    root: &Path,
    dir: &Path,
    prefix: &str,
    files: &mut BTreeMap<String, String>,
) -> Result<()> {
    for name in names(root, dir)? {
        let path = dir.join(&name);
        let rel = format!("{prefix}/{name}");
        safe_rel(&rel)?;
        if is_dir(root, &path)? {
            collect_tree(root, &path, &rel, files)?;
        } else {
            files.insert(rel, read_text(root, &path)?);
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
        if name.ends_with(".lock") || name.ends_with(".part") {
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

/// The names in a folder that only Spool writes to.
fn finished(root: &Path, dir: &Path) -> Result<Vec<String>> {
    let mut names = names(root, dir)?;
    names.retain(|name| !name.starts_with(UNFINISHED));
    Ok(names)
}

fn names(root: &Path, dir: &Path) -> Result<Vec<String>> {
    ensure!(is_dir(root, dir)?, "{} is not a directory", dir.display());
    let mut names = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("non-utf8 name in state"))?;
        safe_name(&name)?;
        names.push(name);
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
