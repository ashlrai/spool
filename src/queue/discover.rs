//! Turn repeatable failures into bounded work. Only the reviewed template
//! supplies commands, goals, recipients and file names. Diagnostics are IDs.
use super::*;
use crate::{Permissions, engine::Engine};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

#[derive(clap::Args)]
pub struct Options {
    pub(super) profile: PathBuf,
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
    pool_sha256: String,
    pin: String,
}

impl Template {
    fn load(source: PathBuf) -> Result<Self> {
        let base = source.parent().context("missing mission directory")?;
        let mut mission: Mission = read(&source)?;
        mission.root = base.join(&mission.root).canonicalize()?;
        let files = mission.snapshot(base)?;
        ensure!(
            !mission.verify_hints.is_empty()
                && mission.writable.iter().collect::<BTreeSet<_>>().len() == mission.writable.len(),
            "discovery requires approved verifier hints and distinct writable files"
        );
        let verifier = mission.verifier(base)?;
        for cmd in std::iter::once(&mission.verify).chain(mission.guards.iter().map(|g| &g.verify))
        {
            ensure!(
                !matches!(cmd[0].as_str(), "{file}" | "{original}"),
                "fixed verifier executable required"
            );
        }
        Ok(Self {
            source,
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
        mission.root = "source".into();
        let identity = Identity {
            version: 1,
            definition_sha256,
            input_sha256: hash(&(&mission, &files, &verifier))?,
            pool_sha256: pool_sha256.to_owned(),
        };
        Ok(Snapshot {
            mission,
            files,
            identity,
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
    fn load(path: &Path, pool: &Pool) -> Result<Self> {
        let path = path.canonicalize()?;
        let base = path.parent().context("missing profile directory")?;
        let profile: Discovery = read(&path)?;
        let paths = match (&profile.mission, &profile.missions) {
            (Some(path), None) => std::slice::from_ref(path),
            (None, Some(paths)) if (1..=32).contains(&paths.len()) => paths.as_slice(),
            _ => anyhow::bail!("choose one mission or 1–32 complete missions"),
        };
        ensure!(
            profile.version == 1
                && (1..=4096).contains(&profile.max_jobs)
                && (1..=64).contains(&profile.backlog),
            "expected discovery v1, 1–4096 jobs and backlog 1–64"
        );
        let mut templates = Vec::new();
        let mut targets = Vec::new();
        let mut seen = BTreeSet::new();
        for (index, path) in paths.iter().enumerate() {
            let source = base.join(path).canonicalize()?;
            ensure!(seen.insert(source.clone()), "duplicate discovery mission");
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
        ensure!(
            templates.iter().any(|t| t.mission.budget <= profile.budget),
            "discovery needs at least one mission budget"
        );
        let pool_sha256 = hash(pool)?;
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
struct Grant {
    id: String,
    pin: String,
    job: String,
    target: Target,
    units: u32,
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
        let (entries, unreadable) = q.entries(&BTreeSet::new())?;
        ensure!(
            unreadable.is_empty(),
            "cannot account for unreadable queue entries"
        );
        for e in entries {
            if e.identity.pool_sha256 == t.pool_sha256
                && matches!(e.status, Status::Queued | Status::Running)
            {
                cap.backlog += 1;
            }
            let path = q.path(&e.id).join("grant.json");
            if !path.try_exists()? {
                ensure!(!reserved(&e.id), "missing discovery grant");
                continue;
            }
            let grant: Grant = read(&path)?;
            ensure!(
                grant.job == e.id && reserved(&e.id) && !grant.target.paths().is_empty(),
                "invalid discovery grant"
            );
            if grant.id == id {
                ensure!(
                    grant.pin == t.pin && grant.units == t.budget(&grant.target)?,
                    "discovery profile changed"
                );
                cap.jobs += 1;
                cap.granted += u64::from(grant.units);
            }
            if e.resumable()
                || e.status == Status::Uncertain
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

struct Scanner<'a> {
    q: &'a Queue<'a>,
    pool: &'a Pool,
    pool_path: &'a Path,
    opts: Options,
    cancelled: &'a AtomicBool,
    pin: String,
    end: Option<Instant>,
    generation: u64,
    clean: std::collections::BTreeMap<usize, String>,
    added: Vec<String>,
}

impl Scanner<'_> {
    fn reload(&self) -> Result<Campaign> {
        let pool: Pool = read(self.pool_path)?;
        let t = Campaign::load(&self.opts.profile, &pool)?;
        ensure!(
            self.pin == t.pin,
            "discovery profile, pool or verifier changed"
        );
        Ok(t)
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
                || (self.q.stopping()? && self.q.consumer_active()?)
            {
                Some("stopped")
            } else if self.q.paused()? {
                Some("paused")
            } else {
                None
            },
        )
    }

    fn detect(&self, s: &Snapshot) -> Result<Vec<String>> {
        let engine = Engine {
            pool: self.pool,
            state: self.q.state,
            permissions: &Permissions::default(),
            files: Map::new(),
            verifier: s.mission.verifier(Path::new("."))?,
            mission: &s.mission,
        };
        ensure!(
            hash(&(&s.mission, &s.files, &engine.verifier))? == s.identity.input_sha256,
            "source changed"
        );
        let (clean, ids) = engine.assess(&s.files)?;
        if clean {
            return Ok(vec![]);
        }
        ensure!(!ids.is_empty(), "expected approved diagnostics");
        let (passed, reproduced) = engine.assess(&s.files)?;
        ensure!(!passed && ids == reproduced, "inconsistent diagnostics");
        Ok(ids)
    }

    fn inspect(&mut self, t: &Campaign, index: usize, cap: &mut Capacity) -> Result<Value> {
        let s = t.snapshot(index)?;
        let job = format!("find-{}", hash(&s.identity)?);
        if self.q.path(&job).try_exists()? {
            let e = self.q.get(&job)?;
            ensure!(e.identity == s.identity, "discovery receipt changed");
            return Ok(json!({"state":"duplicate","job":job,"status":e.status}));
        }
        let target = &t.targets[index];
        if self.clean.get(&index) == Some(&job) {
            return Ok(json!({"state":"clean"}));
        }
        // Look up receipts first, then avoid starting costly local checks
        // for work we already know cannot be submitted. Preview checks all.
        if !self.opts.plan
            && let Some(reason) = cap.blocked(t, target, s.mission.budget)
        {
            return Ok(json!({"state":reason}));
        }
        let ids = match self.detect(&s) {
            Ok(ids) if ids.is_empty() => {
                self.clean.insert(index, job);
                return Ok(json!({"state":"clean"}));
            }
            Ok(ids) => ids,
            Err(_) => return Ok(json!({"state":"check_error"})),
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
        let mut refusal = "deferred";
        let published = self
            .q
            .publish_if(job.clone(), t.profile.priority, s, None, |dir| {
                // Other producers and the consumer may have changed the queue
                // while we were checking. Never hold the lock across a command.
                *cap = Capacity::load(self.q, t, &self.opts.id)?;
                if let Some(reason) = self
                    .controls()?
                    .or_else(|| cap.blocked(t, target, grant.units))
                {
                    refusal = reason;
                    return Ok(false);
                }
                if self.reload()?.snapshot(index)?.identity != identity {
                    refusal = "unstable";
                    return Ok(false);
                }
                if let Some(reason) = self.controls()? {
                    refusal = reason;
                    return Ok(false);
                }
                save(&dir.join("grant.json"), &grant)?;
                Ok(true)
            })?;
        match published {
            None => Ok(json!({"state":refusal})),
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

    fn scan(&mut self, t: &Campaign) -> Result<Value> {
        let mut cap = Capacity::load(self.q, t, &self.opts.id)?;
        let mut items = vec![];
        let mut counts = Map::<usize>::new();
        for index in 0..t.targets.len() {
            if self.controls()?.is_some() {
                break;
            }
            let mut item = self.inspect(t, index, &mut cap)?;
            item["target"] = json!(index + 1);
            *counts
                .entry(
                    item["state"]
                        .as_str()
                        .context("invalid discovery result")?
                        .into(),
                )
                .or_default() += 1;
            items.push(item);
        }
        let fresh = self.reload()?;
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

pub(super) fn run(q: &Queue, pool: &Pool, pool_path: &Path, opts: Options) -> Result<Value> {
    let end = Instant::now() + Duration::from_secs(opts.for_seconds);
    prepare(q, pool, pool_path, opts, &AtomicBool::new(false), end)?.follow(false)
}

#[derive(Serialize, Deserialize)]
pub(super) struct Progress {
    id: String,
    status: String,
    counts: Map<u32>,
    jobs: u32,
    granted_units: u64,
    passes: u64,
    updated_at: u64,
}

pub(super) struct Prepared<'a> {
    scanner: Scanner<'a>,
    template: Campaign,
}

// Check the profile and its persistent authority before allowing a combined
// consumer to accept any work, including previously queued jobs.
pub(super) fn prepare<'a>(
    q: &'a Queue<'a>,
    pool: &'a Pool,
    pool_path: &'a Path,
    opts: Options,
    cancelled: &'a AtomicBool,
    deadline: Instant,
) -> Result<Prepared<'a>> {
    validate_id(&opts.id)?;
    let generation = q.stop_generation()?;
    let end = (opts.for_seconds != 0).then_some(deadline);
    let template = Campaign::load(&opts.profile, pool)?;
    let dir = q.dir.join("discovery");
    let path = dir.join(format!("{}.json", opts.id));
    if !opts.plan {
        let _edit = q.edit()?;
        if !path.try_exists()? {
            fs::create_dir_all(&dir)?;
            save(&path, &template.pin)?;
        }
    }
    if path.try_exists()? {
        ensure!(
            read::<String>(&path)? == template.pin,
            "discovery profile, pool or verifier changed"
        );
    }
    let scanner = Scanner {
        q,
        pool,
        pool_path,
        opts,
        cancelled,
        pin: template.pin.clone(),
        end,
        generation,
        clean: Default::default(),
        added: vec![],
    };
    Ok(Prepared { scanner, template })
}
impl Prepared<'_> {
    pub(super) fn follow(self, publish_progress: bool) -> Result<Value> {
        let Self {
            mut scanner,
            mut template,
        } = self;
        let q = scanner.q;
        let generation = scanner.generation;
        let mut passes = 0u64;
        loop {
            let mut result = scanner.scan(&template)?;
            passes += 1;
            result["passes"] = json!(passes);
            if publish_progress {
                // No paths, prompts, job IDs, diagnostics or raw verifier output.
                let progress = Progress {
                    id: scanner.opts.id.clone(),
                    status: result["status"]
                        .as_str()
                        .context("missing scan status")?
                        .into(),
                    counts: serde_json::from_value(result["counts"].clone())?,
                    jobs: serde_json::from_value(result["jobs"].clone())?,
                    granted_units: serde_json::from_value(result["granted_units"].clone())?,
                    passes,
                    updated_at: now(),
                };
                save(&q.dir.join("discovery-active.json"), &progress)?;
            }
            let Some(end) = scanner.end else {
                return Ok(result);
            };
            if matches!(
                result["status"].as_str(),
                Some("limit" | "expired" | "stopped")
            ) {
                return Ok(result);
            }
            let wake = end.min(Instant::now() + Duration::from_secs(scanner.opts.interval_seconds));
            let paused = result["status"] == "paused";
            while Instant::now() < wake
                && !scanner.cancelled.load(Ordering::Acquire)
                && q.stop_generation()? == generation
                && paused == q.paused()?
            {
                thread::sleep(
                    Duration::from_millis(500).min(wake.saturating_duration_since(Instant::now())),
                );
            }
            template = scanner.reload()?;
        }
    }
}
