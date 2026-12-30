//! Turn repeatable failures into bounded work. Only the reviewed template
//! supplies commands, goals, recipients and file names. Diagnostics are IDs.
use super::*;
use crate::{Permissions, engine::Engine};
pub(super) mod repair;
pub(super) mod terms;
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(super) enum Source {
    Profile(PathBuf),
    Repair {
        mission: Box<Mission>,
        expected: String,
    },
}

impl From<std::ffi::OsString> for Source {
    fn from(path: std::ffi::OsString) -> Self {
        Self::Profile(path.into())
    }
}

#[derive(clap::Args)]
pub struct Options {
    pub(super) profile: Source,
    /// Persistent budget name. Resume it across restarts.
    #[arg(long)]
    pub(super) id: String,
    /// Check local sources and report findings without submitting work.
    #[arg(long, conflicts_with = "for_seconds")]
    pub(super) plan: bool,
    /// Keep checking during this admission period.
    #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u64).range(0..=604800))]
    pub(super) for_seconds: u64,
    /// Delay between scans. Unchanged clean inputs are cached in memory.
    #[arg(long,default_value_t=30,value_parser=clap::value_parser!(u64).range(1..=3600))]
    pub(super) interval_seconds: u64,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(extend("oneOf" = [{"required":["mission"]},{"required":["missions"]}]))]
pub struct Discovery {
    #[schemars(range(min = 1, max = 1))]
    version: u8,
    /// One file at a time, with {file} and {original} argument expansion.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "PathBuf")]
    mission: Option<PathBuf>,
    /// Independent complete missions, with their original verifier arguments.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[schemars(with = "Vec<PathBuf>", length(min = 1, max = 32))]
    #[schemars(extend("uniqueItems" = true))]
    missions: Option<Vec<PathBuf>>,
    #[schemars(range(min = 1, max = 4096))]
    max_jobs: u32,
    #[schemars(range(min = 1))]
    budget: u32,
    #[schemars(range(min = 1, max = 64))]
    backlog: u32,
    #[serde(default)]
    priority: u8,
}

// Omitted keys are optional. An explicit null cannot mask a second selector.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

struct Template {
    source: PathBuf,
    mission: Mission,
    files: Map<String>,
    verifier: Map<String>,
}

struct Campaign {
    profile: Discovery,
    templates: Vec<Template>,
    targets: Vec<Target>,
    /// Of the pool it began with.
    pool_sha256: String,
    /// Of the pool as it is.
    now_sha256: String,
    pin: String,
}

impl Template {
    fn load(source: PathBuf) -> Result<Self> {
        let mission = read(&source)?;
        let base = source.parent().context("missing mission directory")?;
        Self::from_mission(&source, base, mission)
    }

    fn from_mission(source: &Path, base: &Path, mut mission: Mission) -> Result<Self> {
        let root = base.join(&mission.root);
        mission.root = root.canonicalize().with_context(|| {
            format!(
                "discovery mission {} cannot find root {}",
                source.display(),
                root.display()
            )
        })?;
        // A reviewed name must still land inside the root when it is a symlink.
        for rel in mission.files.iter().chain(mission.writable.iter()) {
            let canon = mission.root.join(rel).canonicalize().with_context(|| {
                format!("discovery mission {} cannot find {}", source.display(), rel)
            })?;
            ensure!(
                canon.starts_with(&mission.root),
                "discovery mission {} keeps {} inside its root",
                source.display(),
                rel
            );
        }
        let files = mission.snapshot(base)?;
        ensure!(
            !mission.verify_hints.is_empty(),
            "discovery mission {} needs verify_hints, the words that agents get when its check fails",
            source.display()
        );
        ensure!(
            mission.writable.iter().collect::<BTreeSet<_>>().len() == mission.writable.len(),
            "discovery mission {} requires distinct writable files",
            source.display()
        );
        let verifier = mission.verifier(base)?;
        for cmd in std::iter::once(&mission.verify).chain(mission.guards.iter().map(|g| &g.verify))
        {
            ensure!(
                !matches!(cmd[0].as_str(), "{file}" | "{original}"),
                "discovery mission {} requires a fixed verifier executable",
                source.display()
            );
        }
        Ok(Self {
            source: source.into(),
            mission,
            files,
            verifier,
        })
    }

    fn snapshot(&self, selection: Option<&str>, pool_sha256: &str) -> Result<Snapshot> {
        let mut mission = self.mission.clone();
        if let Some(name) = selection {
            // Only single-file templates expand arguments and share context.
            mission
                .files
                .retain(|p| p == name || !self.mission.writable.contains(p));
            mission.writable = vec![name.to_owned()];
            let original = mission.root.join(name);
            let original = original.to_str().context("expected a UTF-8 path")?;
            for command in std::iter::once(&mut mission.verify)
                .chain(mission.guards.iter_mut().map(|g| &mut g.verify))
            {
                for arg in &mut command[1..] {
                    match arg.as_str() {
                        // A file name must never be parsed as an option.
                        "{file}" if name.starts_with('-') => *arg = format!("./{name}"),
                        "{file}" => *arg = name.to_owned(),
                        "{original}" => *arg = original.to_owned(),
                        _ => {}
                    }
                }
            }
        }
        let files: Map<String> = mission
            .files
            .iter()
            .map(|p| (p.clone(), self.files[p].clone()))
            .collect();
        let mut verifier = self.verifier.clone();
        // Pin the exact live selection until verification finishes. A stale
        // discovered job must never spend on a superseded source snapshot.
        for (file, body) in &files {
            let path = mission.root.join(file);
            verifier.insert(
                path.to_str().context("expected a UTF-8 path")?.to_owned(),
                digest(body.as_bytes()),
            );
        }
        mission.verify_files = verifier.keys().map(PathBuf::from).collect();
        let definition_sha256 = hash(&(&mission, &verifier))?;
        let root = std::mem::replace(&mut mission.root, "source".into());
        let identity = Identity {
            version: 1,
            definition_sha256,
            input_sha256: hash(&(&mission, &files, &verifier))?,
            pool_sha256: pool_sha256.to_owned(),
            origin: origin(&mission, &root),
            ..Identity::default()
        };
        Ok(Snapshot {
            mission,
            files,
            identity,
            root,
        })
    }
}

// Preserve the single digest in existing grant.json files. Whole missions
// claim every writable path, using the same root-relative digest convention.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Target {
    File(String),
    Mission { index: usize, paths: Vec<String> },
}

impl Target {
    fn paths(&self) -> &[String] {
        match self {
            Self::File(path) => std::slice::from_ref(path),
            Self::Mission { paths, .. } => paths,
        }
    }
}

impl Campaign {
    fn load(source: &Source, pool: &Pool, first: Option<&Pool>) -> Result<Self> {
        let path = match source {
            Source::Profile(path) => path,
            Source::Repair { mission, expected } => {
                let t = Self::repair(mission, pool)?;
                ensure!(
                    t.repair_job()? == *expected,
                    "repair inputs changed since preview"
                );
                return Ok(t);
            }
        };
        let path = crate::spec::find(path)?;
        let base = path.parent().context("missing profile directory")?;
        let profile: Discovery = read(&path)?;
        let paths = match (&profile.mission, &profile.missions) {
            (Some(path), None) => std::slice::from_ref(path),
            (None, Some(paths)) if (1..=32).contains(&paths.len()) => paths.as_slice(),
            _ => anyhow::bail!(
                "discovery profile {} must choose one mission or 1–32 complete missions",
                path.display()
            ),
        };
        ensure!(
            profile.version == 1
                && (1..=4096).contains(&profile.max_jobs)
                && (1..=64).contains(&profile.backlog),
            "discovery profile {} has version {}, max_jobs {} and backlog {}; set version to 1, max_jobs to 1–4096 and backlog to 1–64",
            path.display(),
            profile.version,
            profile.max_jobs,
            profile.backlog
        );
        let mut templates = Vec::new();
        let mut targets = Vec::new();
        let mut seen = BTreeSet::new();
        for (index, path) in paths.iter().enumerate() {
            let source = base.join(path);
            let source = source
                .canonicalize()
                .with_context(|| format!("cannot find discovery mission {}", source.display()))?;
            ensure!(
                seen.insert(source.clone()),
                "duplicate discovery mission {}",
                source.display()
            );
            let t = Template::load(source)?;
            let writes: Vec<_> = t
                .mission
                .writable
                .iter()
                .map(|p| hash(&t.mission.root.join(p)))
                .collect::<Result<_>>()?;
            if profile.mission.is_some() {
                targets.extend(writes.into_iter().map(Target::File));
            } else {
                targets.push(Target::Mission {
                    index,
                    paths: writes,
                });
            }
            templates.push(t);
        }
        let least = templates
            .iter()
            .map(|t| t.mission.budget)
            .min()
            .context("missing discovery mission")?;
        ensure!(
            least <= profile.budget,
            "discovery profile {} has budget {} but its cheapest mission needs {least}; raise the profile budget to at least {least}",
            path.display(),
            profile.budget
        );
        let pool_sha256 = terms::digest(first, pool)?;
        // Pin authority, not live source bytes. Keep the original v1 tuple
        // and profile serialization byte-for-byte for existing campaigns.
        let pin = if profile.mission.is_some() {
            let t = &templates[0];
            hash(&(
                "discovery-v1",
                &profile,
                &t.source,
                &t.mission,
                &t.verifier,
                &pool_sha256,
            ))?
        } else {
            let definitions: Vec<_> = templates
                .iter()
                .map(|t| (&t.source, &t.mission, &t.verifier))
                .collect();
            hash(&("discovery-missions-v1", &profile, definitions, &pool_sha256))?
        };
        Ok(Self {
            profile,
            templates,
            targets,
            pool_sha256,
            now_sha256: hash(pool)?,
            pin,
        })
    }

    fn snapshot(&self, index: usize) -> Result<Snapshot> {
        match self.targets[index] {
            Target::File(_) => {
                let t = &self.templates[0];
                t.snapshot(Some(&t.mission.writable[index]), &self.pool_sha256)
            }
            Target::Mission { .. } => self.templates[index].snapshot(None, &self.pool_sha256),
        }
    }

    fn budget(&self, target: &Target) -> Result<u32> {
        let index = match target {
            Target::File(_) if self.profile.mission.is_some() => 0,
            Target::Mission { index, .. } if self.targets.get(*index) == Some(target) => *index,
            _ => anyhow::bail!("invalid discovery target"),
        };
        Ok(self.templates[index].mission.budget)
    }
}

// Published in the same directory rename as the frozen source and receipt.
// A crash cannot leave an accepted job outside its lifetime spending cap.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    id: String,
    pin: String,
    job: String,
    target: Target,
    units: u32,
}

impl Grant {
    fn load(path: &Path, entry: &Entry) -> Result<Self> {
        ensure!(
            path.symlink_metadata()?.is_file(),
            "invalid discovery grant"
        );
        let grant: Self = read(path)?;
        ensure!(
            grant.job == entry.id && reserved(&entry.id) && !grant.target.paths().is_empty(),
            "invalid discovery grant"
        );
        if let Some(bound) = &entry.grant_sha256 {
            ensure!(hash(&grant)? == *bound, "discovery grant changed");
        }
        Ok(grant)
    }

    pub(super) fn bound(queue: &Queue, entry: &Entry, budget: u32) -> Result<Option<Self>> {
        if entry.grant_sha256.is_none() {
            return Ok(None);
        }
        let grant = Self::load(&queue.path(&entry.id).join("grant.json"), entry)?;
        validate_id(&grant.id)?;
        let path = queue
            .dir
            .join("discovery")
            .join(format!("{}.json", grant.id));
        // It may have come along to a later version of the pool since.
        let mut identity = entry.identity.clone();
        if let Some(first) = terms::first(queue, &grant.id)? {
            identity.pool_sha256 = hash(&first)?;
        }
        let ids = [&entry.identity, &identity].map(hash);
        let own = ids
            .into_iter()
            .flatten()
            .any(|id| entry.id == format!("find-{id}"));
        ensure!(
            own && path.symlink_metadata()?.is_file()
                && read::<String>(&path)? == grant.pin
                && grant.units == budget,
            "discovery pin changed"
        );
        Ok(Some(grant))
    }
}

#[derive(Default)]
struct Capacity {
    granted: u64,
    jobs: u32,
    backlog: u32,
    active: BTreeSet<String>,
}

impl Capacity {
    fn load(q: &Queue, t: &Campaign, id: &str) -> Result<Self> {
        let mut cap = Self::default();
        let (entries, unreadable) = q.entries()?;
        // Only a find has a grant. Whatever else lies there counts for no campaign.
        if let Some(id) = unreadable.iter().find(|id| reserved(id)) {
            anyhow::bail!(
                "cannot read the job {}, so Spool does not know what it may still use. \
                 Restore this folder or take it away",
                q.path(id).display()
            );
        }
        for e in entries {
            if [&t.pool_sha256, &t.now_sha256].contains(&&e.identity.pool_sha256)
                && matches!(e.status, Status::Queued | Status::Running)
            {
                cap.backlog += 1;
            }
            let path = q.path(&e.id).join("grant.json");
            if !path.try_exists()? {
                ensure!(!reserved(&e.id), "missing discovery grant");
                continue;
            }
            let grant = Grant::load(&path, &e)?;
            if grant.id == id {
                ensure!(
                    grant.pin == t.pin && grant.units == t.budget(&grant.target)?,
                    "discovery profile changed"
                );
                cap.jobs += 1;
                cap.granted += u64::from(grant.units);
                // Nobody could take it yet, so nobody will take one more. That of another
                // campaign can wait for a person and must not hold this one up.
                if e.status == Status::Blocked {
                    cap.backlog += 1;
                }
            }
            if e.resumable()
                || (e.status == Status::Held && e.reason.as_deref() != Some("input_changed"))
            {
                cap.active.extend(grant.target.paths().iter().cloned());
            }
        }
        Ok(cap)
    }

    fn unaffordable(&self, t: &Campaign, units: u32) -> bool {
        self.jobs >= t.profile.max_jobs
            || self.granted + u64::from(units) > u64::from(t.profile.budget)
    }

    fn blocked(&self, t: &Campaign, target: &Target, units: u32) -> Option<&'static str> {
        if self.unaffordable(t, units) {
            Some("limit")
        } else if target.paths().iter().any(|p| self.active.contains(p)) {
            Some("active")
        } else if self.backlog >= t.profile.backlog {
            Some("backlog")
        } else {
            None
        }
    }
}

pub(super) fn reserved(id: &str) -> bool {
    id.strip_prefix("find-")
        .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

enum Detection {
    Clean,
    Interrupted(&'static str),
    Finding(Vec<String>),
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanCache {
    pin: String,
    clean: std::collections::BTreeMap<usize, String>,
}

struct Scanner<'a> {
    q: &'a Queue<'a>,
    pool: &'a Pool,
    pool_path: &'a Path,
    opts: Options,
    cancelled: &'a AtomicBool,
    pin: String,
    /// The pool that the campaign began with.
    first: Option<Pool>,
    end: Option<Instant>,
    generation: u64,
    clean: std::collections::BTreeMap<usize, String>,
    check_errors: std::collections::BTreeMap<usize, String>,
    added: Vec<String>,
}

impl Scanner<'_> {
    fn clean_cache_path(&self) -> PathBuf {
        self.q
            .dir
            .join("discovery-clean")
            .join(format!("{}.json", self.opts.id))
    }

    fn load_clean(&mut self) -> Result<()> {
        if self.opts.plan || !self.clean.is_empty() {
            return Ok(());
        }
        let path = self.clean_cache_path();
        if !path.try_exists()? {
            return Ok(());
        }
        if let Ok(cache) = read::<CleanCache>(&path)
            && cache.pin == self.pin
        {
            self.clean = cache.clean;
        }
        Ok(())
    }

    fn save_clean(&self) -> Result<()> {
        if self.opts.plan {
            return Ok(());
        }
        let path = self.clean_cache_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let bytes = serde_json::to_vec(&CleanCache {
            pin: self.pin.clone(),
            clean: self.clean.clone(),
        })?;
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    fn reload(&self) -> Result<Campaign> {
        let pool: Pool = read(self.pool_path)?;
        let t = Campaign::load(&self.opts.profile, &pool, self.first.as_ref())?;
        ensure!(
            self.pin == t.pin,
            "discovery profile, mission, pool or verifier changed"
        );
        Ok(t)
    }

    /// An editor or a checkout can leave a file missing or cut off for a moment.
    fn settled(&self, t: &Campaign) -> Result<Campaign> {
        let since = Instant::now();
        loop {
            let result = self.reload();
            let Err(error) = &result else { return result };
            let lasting = self.opts.plan
                || matches!(self.opts.profile, Source::Repair { .. })
                || feeds::authority_changed(error)
                || feeds::source_missing(t)
                || since.elapsed() >= Duration::from_secs(5);
            if lasting {
                return result;
            }
            thread::sleep(Duration::from_millis(75));
        }
    }

    fn controls(&self) -> Result<Option<&'static str>> {
        if self.opts.plan {
            return Ok(None);
        }
        Ok(
            if self.end.is_some_and(|deadline| Instant::now() >= deadline) {
                Some("expired")
            } else if self.cancelled.load(Ordering::Acquire)
                || self.q.stop_generation()? != self.generation
            {
                Some("stopped")
            } else if let Some(stop) = self.q.stop_request()?
                && self.q.consumer_active()?
            {
                if stop["handback"] == true {
                    Some("paused")
                } else {
                    Some("stopped")
                }
            } else if self.q.paused()? || self.q.holding()? {
                Some("paused")
            } else {
                None
            },
        )
    }

    fn detect(&self, s: &Snapshot) -> Result<Detection> {
        let engine = Engine {
            pool: self.pool,
            state: self.q.state,
            permissions: &Permissions::default(),
            files: Map::new(),
            verifier: s.mission.verifier(Path::new("."))?,
            mission: &s.mission,
            plans: Default::default(),
        };
        if hash(&(&s.mission, &s.files, &engine.verifier))? != s.identity.input_sha256 {
            return Ok(Detection::Interrupted("unstable"));
        }
        crate::sandbox::prove(self.pool)?;
        let first = engine.assess(&s.files)?;
        if first.passed {
            return Ok(Detection::Clean);
        }
        if let Some(reason) = self.controls()? {
            return Ok(Detection::Interrupted(reason));
        }
        ensure!(!first.hints.is_empty(), "expected approved diagnostics");
        let again = engine.assess(&s.files)?;
        let same = !again.passed && first.hints == again.hints;
        ensure!(same, "inconsistent diagnostics");
        Ok(Detection::Finding(again.hints))
    }

    fn inspect(&mut self, t: &Campaign, index: usize, cap: &mut Capacity) -> Result<Value> {
        let s = t.snapshot(index)?;
        let job = format!("find-{}", hash(&s.identity)?);
        if self.q.path(&job).try_exists()? {
            let e = self.q.get(&job)?;
            // Its name holds the pool it was found with, and it can be in a later one now.
            let mut found = e.identity.clone();
            found.pool_sha256.clone_from(&s.identity.pool_sha256);
            ensure!(found == s.identity, "discovery receipt changed");
            let mut row = json!({"state":"duplicate","job":job,"status":e.status});
            if self.opts.plan {
                // Duplicate inputs are shared across campaigns. A follow-up
                // may only claim receipts actually funded by its own profile.
                let grant = Grant::load(&self.q.path(&job).join("grant.json"), &e)?;
                row["campaign"] = json!(grant.id);
            }
            return Ok(row);
        }
        let target = &t.targets[index];
        self.load_clean()?;
        if self.clean.get(&index) == Some(&job) {
            return Ok(json!({"state":"clean"}));
        }
        if self.check_errors.get(&index) == Some(&job) {
            return Ok(json!({"state":"check_error"}));
        }
        // Look up receipts first, then avoid starting costly local checks
        // for work we already know cannot be submitted. Preview checks all.
        if !self.opts.plan
            && let Some(reason) = cap.blocked(t, target, s.mission.budget)
        {
            return Ok(json!({"state":reason}));
        }
        if let Some(reason) = self.controls()? {
            return Ok(json!({"state":reason}));
        }
        let ids = match self.detect(&s) {
            Ok(Detection::Clean) => {
                self.clean.insert(index, job);
                self.save_clean()?;
                return Ok(json!({"state":"clean"}));
            }
            Ok(Detection::Interrupted(reason)) => return Ok(json!({"state":reason})),
            Ok(Detection::Finding(ids)) => ids,
            Err(_) => {
                // An edit during the check is not a checker failure. Caching
                // it would skip this input after the edit is undone.
                if self.settled(t)?.snapshot(index)?.identity != s.identity {
                    return Ok(json!({"state":"unstable"}));
                }
                self.check_errors.insert(index, job);
                return Ok(json!({"state":"check_error"}));
            }
        };
        if self.opts.plan {
            return Ok(json!({"state":"finding","job":job,"diagnostics":ids}));
        }
        let grant = Grant {
            id: self.opts.id.clone(),
            pin: t.pin.clone(),
            job: job.clone(),
            target: target.clone(),
            units: s.mission.budget,
        };
        let identity = s.identity.clone();
        let mut refusal = None;
        let published = self.q.publish_if(
            job.clone(),
            t.profile.priority,
            s,
            None,
            Some(&grant),
            || {
                // Other producers and the consumer may have changed the queue
                // while we were checking. Never hold the lock across a command.
                *cap = Capacity::load(self.q, t, &self.opts.id)?;
                refusal = self
                    .controls()?
                    .or_else(|| cap.blocked(t, target, grant.units));
                if refusal.is_none() {
                    let same = match self.reload() {
                        Ok(fresh) => fresh.snapshot(index)?.identity == identity,
                        // Whether it lasts shows after the lock is given back.
                        Err(error) if !feeds::authority_changed(&error) => false,
                        Err(error) => return Err(error),
                    };
                    refusal = (!same).then_some("unstable");
                }
                if refusal.is_none() {
                    refusal = self.controls()?;
                }
                Ok(refusal.is_none())
            },
        )?;
        match published {
            None => Ok(json!({"state":refusal.unwrap_or("deferred")})),
            Some(v) if v["duplicate"] == true => Ok(json!({"state":"duplicate","job":job})),
            Some(_) => {
                cap.jobs += 1;
                cap.backlog += 1;
                cap.granted += u64::from(grant.units);
                cap.active.extend(target.paths().iter().cloned());
                self.added.push(job.clone());
                Ok(json!({"state":"queued","job":job,"diagnostics":ids}))
            }
        }
    }

    fn finish(&self, t: &Campaign, items: Vec<Value>) -> Result<Value> {
        let mut counts = Map::<usize>::new();
        for item in &items {
            let state = item["state"].as_str().context("invalid discovery result")?;
            *counts.entry(state.into()).or_default() += 1;
        }
        let fresh = self.settled(t)?;
        if self.opts.plan {
            ensure!(
                fresh
                    .templates
                    .iter()
                    .zip(&t.templates)
                    .all(|(a, b)| a.files == b.files),
                "source changed during preview"
            );
        }
        let cap = Capacity::load(self.q, t, &self.opts.id)?;
        let status = if self.opts.plan {
            "plan"
        } else if let Some(reason) = self.controls()? {
            reason
        } else if t
            .templates
            .iter()
            .all(|m| cap.unaffordable(t, m.mission.budget))
        {
            "limit"
        } else if counts.contains_key("check_error") {
            "check_error"
        } else {
            "idle"
        };
        Ok(
            json!({"version":1,"id":self.opts.id,"profile_sha256":self.pin,
            "status":status,"granted_units":cap.granted,"jobs":cap.jobs,
            "added":self.added,"counts":counts,"items":items}),
        )
    }
}

mod feeds;
pub(super) use feeds::{Active, follow, prepare};

pub(super) fn run(q: &Queue, pool: &Pool, pool_path: &Path, opts: Options) -> Result<Value> {
    let end = Instant::now() + Duration::from_secs(opts.for_seconds);
    let idle = AtomicBool::new(false);
    let feeds = prepare(q, pool, pool_path, vec![opts], &idle, end)?;
    follow(feeds, &AtomicBool::new(false), false, None)?
        .into_values()
        .next()
        .context("missing discovery result")
}
