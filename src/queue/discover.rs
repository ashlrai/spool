//! Turn repeatable failures into bounded work. Only the reviewed template
//! supplies commands, goals, recipients and file names. Diagnostics are IDs.
use super::*;
use crate::{Permissions, engine::Engine};
use std::{
    collections::BTreeSet,
    thread,
    time::{Duration, Instant},
};

#[derive(clap::Args)]
pub struct Options {
    profile: PathBuf,
    /// Persistent budget name. Resume it across restarts.
    #[arg(long)]
    id: String,
    /// Check local sources and report findings without submitting work.
    #[arg(long, conflicts_with = "for_seconds")]
    plan: bool,
    /// Keep checking during this admission period.
    #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u64).range(0..=604800))]
    for_seconds: u64,
    /// Delay between scans. Unchanged clean inputs are cached in memory.
    #[arg(long,default_value_t=30,value_parser=clap::value_parser!(u64).range(1..=3600))]
    interval_seconds: u64,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Discovery {
    #[schemars(range(min = 1, max = 1))]
    version: u8,
    mission: PathBuf,
    #[schemars(range(min = 1, max = 4096))]
    max_jobs: u32,
    #[schemars(range(min = 1))]
    budget: u32,
    #[schemars(range(min = 1, max = 64))]
    backlog: u32,
    #[serde(default)]
    priority: u8,
}

struct Template {
    profile: Discovery,
    mission: Mission,
    files: Map<String>,
    verifier: Map<String>,
    pool_sha256: String,
    pin: String,
}

impl Template {
    fn load(path: &Path, pool: &Pool) -> Result<Self> {
        let path = path.canonicalize()?;
        let profile: Discovery = read(&path)?;
        let source = path
            .parent()
            .context("missing profile directory")?
            .join(&profile.mission)
            .canonicalize()?;
        let base = source.parent().context("missing mission directory")?;
        let mut mission: Mission = read(&source)?;
        mission.root = base.join(&mission.root).canonicalize()?;
        let files = mission.snapshot(base)?;
        ensure!(
            profile.version == 1
                && (1..=4096).contains(&profile.max_jobs)
                && (1..=64).contains(&profile.backlog)
                && profile.budget >= mission.budget,
            "expected discovery v1, 1–4096 jobs, backlog 1–64 and at least one mission budget"
        );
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
        let pool_sha256 = hash(pool)?;
        // A change to selected source creates new work. A change to authority
        // invalidates the entire campaign, even across process restarts.
        let pin = hash(&(
            "discovery-v1",
            &profile,
            source,
            &mission,
            &verifier,
            &pool_sha256,
        ))?;
        Ok(Self {
            profile,
            mission,
            files,
            verifier,
            pool_sha256,
            pin,
        })
    }

    fn target(&self, name: &str) -> Result<Snapshot> {
        let mut mission = self.mission.clone();
        // Non-writable inputs are shared context. Never send other targets.
        mission
            .files
            .retain(|p| p == name || !self.mission.writable.contains(p));
        mission.writable = vec![name.to_owned()];
        let files: Map<String> = mission
            .files
            .iter()
            .map(|p| (p.clone(), self.files[p].clone()))
            .collect();
        let mut verifier = self.verifier.clone();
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
            pool_sha256: self.pool_sha256.clone(),
        };
        Ok(Snapshot {
            mission,
            files,
            identity,
        })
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
    target: String,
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
    fn load(q: &Queue, t: &Template, id: &str) -> Result<Self> {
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
                grant.job == e.id && reserved(&e.id),
                "invalid discovery grant"
            );
            if grant.id == id {
                ensure!(
                    grant.pin == t.pin && grant.units == t.mission.budget,
                    "discovery profile changed"
                );
                cap.jobs += 1;
                cap.granted += u64::from(grant.units);
            }
            if e.resumable()
                || e.status == Status::Uncertain
                || (e.status == Status::Held && e.reason.as_deref() != Some("input_changed"))
            {
                cap.active.insert(grant.target);
            }
        }
        Ok(cap)
    }

    fn exhausted(&self, t: &Template) -> bool {
        self.jobs >= t.profile.max_jobs
            || self.granted + u64::from(t.mission.budget) > u64::from(t.profile.budget)
    }

    fn blocked(&self, t: &Template, target: &str) -> Option<&'static str> {
        if self.exhausted(t) {
            Some("limit")
        } else if self.active.contains(target) {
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
    opts: &'a Options,
    pin: String,
    end: Option<Instant>,
    generation: u64,
    clean: Map<String>,
    added: Vec<String>,
}

impl Scanner<'_> {
    fn reload(&self) -> Result<Template> {
        let pool: Pool = read(self.pool_path)?;
        let t = Template::load(&self.opts.profile, &pool)?;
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
            } else if self.q.stop_generation()? != self.generation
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

    fn inspect(&mut self, t: &Template, name: &str, cap: &mut Capacity) -> Result<Value> {
        let s = t.target(name)?;
        let job = format!("find-{}", hash(&s.identity)?);
        if self.q.path(&job).try_exists()? {
            let e = self.q.get(&job)?;
            ensure!(e.identity == s.identity, "discovery receipt changed");
            return Ok(json!({"state":"duplicate","job":job,"status":e.status}));
        }
        let target = hash(&t.mission.root.join(name))?;
        if self.clean.get(name) == Some(&job) {
            return Ok(json!({"state":"clean"}));
        }
        let ids = match self.detect(&s) {
            Ok(ids) if ids.is_empty() => {
                self.clean.insert(name.to_owned(), job);
                return Ok(json!({"state":"clean"}));
            }
            Ok(ids) => ids,
            Err(_) => return Ok(json!({"state":"check_error"})),
        };
        if self.opts.plan {
            return Ok(json!({"state":"finding","job":job,"diagnostics":ids}));
        }
        if let Some(reason) = cap.blocked(t, &target) {
            return Ok(json!({"state":reason}));
        }
        let grant = Grant {
            id: self.opts.id.clone(),
            pin: t.pin.clone(),
            job: job.clone(),
            target,
            units: s.mission.budget,
        };
        let identity = s.identity.clone();
        let mut refusal = "deferred";
        let published = self
            .q
            .publish_if(job.clone(), t.profile.priority, s, |dir| {
                // Other producers and the consumer may have changed the queue
                // while we were checking. Never hold the lock across a command.
                *cap = Capacity::load(self.q, t, &self.opts.id)?;
                if let Some(reason) = self.controls()?.or_else(|| cap.blocked(t, &grant.target)) {
                    refusal = reason;
                    return Ok(false);
                }
                if self.reload()?.target(name)?.identity != identity {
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
                cap.active.insert(grant.target);
                self.added.push(job.clone());
                Ok(json!({"state":"queued","job":job,"diagnostics":ids}))
            }
        }
    }

    fn scan(&mut self, t: &Template) -> Result<Value> {
        let mut cap = Capacity::load(self.q, t, &self.opts.id)?;
        let mut items = vec![];
        let mut counts = Map::<usize>::new();
        for (index, name) in t.mission.writable.iter().enumerate() {
            if self.controls()?.is_some() {
                break;
            }
            let mut item = self.inspect(t, name, &mut cap)?;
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
            ensure!(fresh.files == t.files, "source changed during preview");
        }
        let cap = Capacity::load(self.q, t, &self.opts.id)?;
        let status = if self.opts.plan {
            "plan"
        } else if let Some(reason) = self.controls()? {
            reason
        } else if cap.exhausted(t) {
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
    validate_id(&opts.id)?;
    let generation = q.stop_generation()?;
    let start = Instant::now();
    let end = (opts.for_seconds != 0).then(|| start + Duration::from_secs(opts.for_seconds));
    let mut template = Template::load(&opts.profile, pool)?;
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
    let mut scanner = Scanner {
        q,
        pool,
        pool_path,
        opts: &opts,
        pin: template.pin.clone(),
        end,
        generation,
        clean: Map::new(),
        added: vec![],
    };
    let mut passes = 0u64;
    loop {
        let mut result = scanner.scan(&template)?;
        passes += 1;
        result["passes"] = json!(passes);
        let Some(end) = end else { return Ok(result) };
        if matches!(
            result["status"].as_str(),
            Some("limit" | "expired" | "stopped")
        ) {
            return Ok(result);
        }
        let wake = end.min(Instant::now() + Duration::from_secs(opts.interval_seconds));
        let paused = result["status"] == "paused";
        while Instant::now() < wake && q.stop_generation()? == generation && paused == q.paused()? {
            thread::sleep(
                Duration::from_millis(500).min(wake.saturating_duration_since(Instant::now())),
            );
        }
        template = scanner.reload()?;
    }
}
