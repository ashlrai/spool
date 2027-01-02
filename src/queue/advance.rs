//! The producer alone knows the plan. Reconstruct each generation from
//! verified replies. Never edit the checkout or trust a worker directory.
pub(super) mod inbox;
use super::{land::replaced, *};
use crate::{Permissions, engine::Engine};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

#[derive(clap::Args)]
pub struct Options {
    /// Ordered trusted missions over the same source selection.
    plan: PathBuf,
    /// Stable lower-case name for this plan, up to 80 characters.
    #[arg(long)]
    id: String,
    /// Follow the queue and submit subsequent repairs while waiting.
    #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u64).range(0..=604800),conflicts_with="patch")]
    wait_seconds: u64,
    /// Recheck a completed series and emit only its combined Git patch.
    #[arg(long)]
    patch: bool,
    /// Register the entire plan for a queue consumer, without running its checks here.
    #[arg(long, conflicts_with_all = ["patch", "wait_seconds"])]
    enqueue: bool,
}

impl Options {
    /// Why there is no patch, or why nobody but the queue goes on with a plan.
    fn not_yet(&self, producer: &Producer) -> String {
        let id = &self.id;
        if let Some(why) = inbox::waits(producer.queue, id, &producer.suite.pool_sha256) {
            return format!("{id} waits. {why}");
        }
        if self.patch && inbox::passed(producer) {
            return format!(
                "{id} passed, and its plan, its files, its checks or the pool changed since. If \
                 you applied its patch, nothing is left to do. Otherwise put them back as they were"
            );
        }
        let why = if self.patch {
            "has no result yet"
        } else {
            "was given to the queue, which goes on with it by itself"
        };
        format!("{id} {why}. `spool queue status` says how far it is")
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    #[schemars(range(min = 1, max = 1))]
    version: u8,
    #[schemars(length(min = 1, max = 32))]
    missions: Vec<PathBuf>,
    #[schemars(range(min = 1))]
    budget: u32,
    #[serde(default)]
    priority: u8,
}

struct Suite {
    plan: Plan,
    missions: Vec<Mission>,
    files: Map<String>,
    verifier: Map<String>,
    pool_sha256: String,
    fingerprint: String,
}

type Passing = BTreeSet<usize>;

/// Why a plan cannot go on now, although nothing of it has changed: half of a file was
/// there, or a check did not end in time.
#[derive(Debug)]
struct Later(String);

impl std::fmt::Display for Later {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A file, a check or the pool is not as it was when the plan began. The same plan goes on once
/// it is, and with nothing else: its checks have passed on the files as they were.
#[derive(Debug)]
struct Changed(&'static str);

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Changed {}

impl Suite {
    /// All that a plan was approved with but its pool, by names that a person knows.
    fn inputs(&self) -> Result<Map<String>> {
        let mut all = Map::new();
        for (name, text) in &self.files {
            all.insert(name.clone(), digest(text.as_bytes()));
        }
        let root = &self.missions[0].root;
        for (path, sha) in &self.verifier {
            let name = Path::new(path).strip_prefix(root);
            let name = name.map_or(path.clone(), |name| name.display().to_string());
            all.insert(name, sha.clone());
        }
        for (name, mission) in self.plan.missions.iter().zip(&self.missions) {
            all.insert(name.display().to_string(), hash(mission)?);
        }
        all.insert("the plan itself".into(), hash(&self.plan)?);
        Ok(all)
    }

    fn load(path: &Path, pool: &Pool) -> Result<Self> {
        let path = crate::spec::find(path)?;
        let base = path.parent().context("missing plan directory")?;
        let plan: Plan = read(&path)?;
        ensure!(
            plan.version == 1 && (1..=32).contains(&plan.missions.len()) && plan.budget > 0,
            "expected plan v1 with 1–32 missions and a positive budget"
        );
        let mut missions: Vec<Mission> = vec![];
        let mut verifier = Map::new();
        let mut files = Map::new();
        for name in &plan.missions {
            let path = base
                .join(name)
                .canonicalize()
                .with_context(|| format!("missing mission file {}", name.display()))?;
            let parent = path.parent().context("missing mission directory")?;
            let mut m: Mission = read(&path)?;
            m.root = parent
                .join(&m.root)
                .canonicalize()
                .with_context(|| format!("missing mission root {}", m.root.display()))?;
            ensure!(m.guards.is_empty(), "list guards as separate plan missions");
            let selected = m.snapshot(parent)?;
            if let Some(first) = missions.first() {
                ensure!(
                    first.root == m.root && files == selected,
                    "missions must select the same source root and files"
                );
            } else {
                files = selected;
            }
            for rel in &m.verify_files {
                ensure!(
                    rel.is_relative()
                        && !rel
                            .components()
                            .any(|c| matches!(c, std::path::Component::ParentDir)),
                    "verifier file {} escapes the mission",
                    rel.display()
                );
            }
            let inputs = m.verifier(parent)?;
            m.verify_files = inputs.keys().map(PathBuf::from).collect();
            verifier.extend(inputs);
            missions.push(m);
        }
        let pool_sha256 = hash(pool)?;
        let fingerprint = hash(&(
            "advance-v1",
            &plan,
            &missions,
            &files,
            &verifier,
            &pool_sha256,
        ))?;
        Ok(Self {
            plan,
            missions,
            files,
            verifier,
            pool_sha256,
            fingerprint,
        })
    }

    // A job has just passed its own check and, as guards, all that passed before it, on these
    // very files. So only the others run, whose results are promoted together with those.
    fn classify(
        &self,
        queue: &Queue,
        pool: &Pool,
        files: &Map<String>,
        candidate: Option<(usize, &Passing)>,
        proceed: impl Fn() -> Result<bool>,
    ) -> Result<Option<Passing>> {
        crate::sandbox::prove(pool).context(Later("the checks need their sandbox".into()))?;
        let count = self.missions.len();
        let mut passing: Passing = candidate
            .into_iter()
            .flat_map(|(target, prior)| prior.iter().copied().chain([target]))
            .collect();
        for index in (0..count)
            .filter(|index| !passing.contains(index))
            .collect::<Vec<_>>()
        {
            if !proceed()? {
                return Ok(None);
            }
            let engine = Engine {
                pool,
                state: queue.state,
                permissions: &Permissions::default(),
                mission: &self.missions[index],
                files: Map::new(),
                verifier: self.verifier.clone(),
                plans: Default::default(),
            };
            let passed = engine
                .check(files)
                .with_context(|| Later(format!("check {} failed to run", index + 1)))?;
            if passed {
                passing.insert(index);
            }
        }
        Ok(Some(passing))
    }

    fn next(&self, passing: &Passing) -> Option<usize> {
        (0..self.missions.len()).find(|i| !passing.contains(i))
    }

    fn job(
        &self,
        target: usize,
        passing: &Passing,
        remaining: u64,
        files: &Map<String>,
    ) -> Result<Snapshot> {
        let mut mission = self.missions[target].clone();
        let root = std::mem::replace(&mut mission.root, "source".into());
        mission.budget = mission.budget.min(remaining.try_into()?);
        // A step before this one can have taken a file away.
        mission.files.retain(|name| files.contains_key(name));
        mission.writable.retain(|name| files.contains_key(name));
        ensure!(
            !mission.writable.is_empty(),
            "the steps before this one deleted all files that it may change"
        );
        mission.verify_files = self.verifier.keys().map(PathBuf::from).collect();
        for i in passing {
            let m = self.missions.get(*i).context("unknown regression check")?;
            mission.guards.push(Guard {
                verify: m.verify.clone(),
                timeout_ms: m.timeout_ms,
            });
        }
        ensure!(
            files.values().map(String::len).sum::<usize>() <= MAX,
            "next input exceeds 2 MiB"
        );
        let identity = Identity {
            version: 1,
            definition_sha256: hash(&(&self.fingerprint, target, passing, remaining))?,
            input_sha256: hash(&(&mission, files, &self.verifier))?,
            pool_sha256: self.pool_sha256.clone(),
            origin: origin(&mission, &root),
            ..Identity::default()
        };
        Ok(Snapshot {
            mission,
            files: files.clone(),
            identity,
            root,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Promotion {
    job: String,
    units: u64,
    candidate_sha256: String,
    passing: Passing,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    fingerprint: String,
    baseline: Passing,
    promotions: Vec<Promotion>,
    // A crash during publication can only retry the same deterministic ID.
    // Once acknowledged, a missing receipt must stop the producer.
    pending: Option<String>,
}

impl History {
    fn passing(&self) -> &Passing {
        self.promotions
            .last()
            .map_or(&self.baseline, |p| &p.passing)
    }
}

/// The job that passed in place of a step of a plan that did not, after somebody sent it back.
/// It has the same files and checks as the step.
fn instead(queue: &Queue, step: &Entry) -> Result<Option<Entry>> {
    if !step.status.finished() || step.status == Status::Verified {
        return Ok(None);
    }
    let made = |entry: &Entry| {
        entry.status == Status::Verified && replaced(queue, entry).any(|old| old.id == step.id)
    };
    let all = queue.entries()?.0.into_iter().filter(made);
    Ok(all.max_by_key(|entry| entry.submitted_ns))
}

/// What a step cost, with what was made in place of it.
fn cost(step: &Entry, done: &Entry) -> u64 {
    let more = if step.id == done.id { 0 } else { done.units };
    step.units + more
}

fn candidate(queue: &Queue, e: &Entry, job: &Snapshot) -> Result<Map<String>> {
    queue.check_verified(e)?;
    let mut identity = e.identity.clone();
    // What somebody said when they sent it back changes neither its files nor its checks, and
    // no more does the pool of that day.
    if identity.revises.take().is_some() {
        identity.revision_sha256 = None;
        identity.pool_sha256.clone_from(&job.identity.pool_sha256);
    }
    ensure!(
        identity == job.identity && e.counted() <= u64::from(job.mission.budget),
        "job or cost changed"
    );
    let (before, after) =
        patch::verified(queue.state, &queue.path(&e.id).join("mission.json"), &e.run)?;
    ensure!(before == job.files, "candidate has a different parent");
    Ok(after)
}

fn monotone(old: &Passing, new: &Passing, target: usize, count: usize) -> Result<()> {
    ensure!(
        new.contains(&target) && new.is_superset(old) && new.iter().all(|i| *i < count),
        "candidate failed its target or regressed a passing check"
    );
    Ok(())
}

fn key(id: &str, index: usize) -> String {
    format!("seq-{id}-{}", index + 1)
}

fn restore(
    queue: &Queue,
    suite: &Suite,
    id: &str,
    history: &History,
) -> Result<(Map<String>, u64)> {
    let mut files = suite.files.clone();
    let mut spent = 0;
    let mut prior = &history.baseline;
    let count = suite.missions.len();
    ensure!(prior.iter().all(|i| *i < count), "invalid baseline");
    for (index, promotion) in history.promotions.iter().enumerate() {
        let target = suite.next(prior).context("unexpected extra promotion")?;
        monotone(prior, &promotion.passing, target, count)?;
        let get = |job: &str| {
            let entry = queue.get(job);
            entry.with_context(|| format!("missing promoted job {job}"))
        };
        let (step, entry) = (get(&key(id, index))?, get(&promotion.job)?);
        ensure!(
            step.id == entry.id || replaced(queue, &entry).any(|old| old.id == step.id),
            "unexpected job"
        );
        let job = suite.job(target, prior, u64::from(suite.plan.budget) - spent, &files)?;
        files = candidate(queue, &entry, &job)?;
        ensure!(
            promotion.units == cost(&step, &entry) && promotion.candidate_sha256 == hash(&files)?,
            "changed promotion"
        );
        // What a person had made beside the plan is not for its budget.
        spent += step.counted();
        prior = &promotion.passing;
    }
    Ok((files, spent))
}

struct Producer<'a> {
    queue: &'a Queue<'a>,
    pool: &'a Pool,
    pool_path: &'a Path,
    opts: &'a Options,
    suite: Suite,
    checkpoint: PathBuf,
    generation: u64,
    cancelled: &'a AtomicBool,
}

impl Producer<'_> {
    fn interrupted(&self) -> Result<bool> {
        Ok(self.cancelled.load(Ordering::Acquire)
            || self.generation != self.queue.stop_generation()?
            || (self.queue.stopping()? && self.queue.consumer_active()?))
    }

    fn admission(&self, deadline: Option<Instant>) -> Result<bool> {
        Ok(!self.interrupted()?
            && !self.queue.paused()?
            && !self.queue.holding()?
            && deadline.is_none_or(|t| Instant::now() < t)
            && inbox::authorized(self)?)
    }

    fn unchanged(&self) -> Result<()> {
        let current = read::<Pool>(self.pool_path)
            .and_then(|pool| Suite::load(&self.opts.plan, &pool))
            .context(Later("the plan or a file of it cannot be read".into()))?;
        let same = self.suite.fingerprint == current.fingerprint;
        ensure!(same, Changed("plan, source, verifier or pool changed"));
        Ok(())
    }

    fn interruption(&self) -> String {
        format!("interrupted plan checkpoint {}", self.checkpoint.display())
    }

    fn recorded(&self) -> Result<Option<History>> {
        if !self.checkpoint.try_exists()? {
            return Ok(None);
        }
        read(&self.checkpoint).map(Some).map_err(|err| {
            let torn = fs::read(&self.checkpoint)
                .is_ok_and(|data| serde_json::from_slice::<Value>(&data).is_err());
            if torn {
                err.context(self.interruption())
            } else {
                err
            }
        })
    }

    // A crash may leave the temp file. The previous checkpoint stays in place.
    fn persist(&self, history: &History) -> Result<()> {
        let tmp = self.checkpoint.with_extension("part");
        save(&tmp, history)?;
        fs::rename(&tmp, &self.checkpoint).with_context(|| self.interruption())
    }

    fn advance(&self, deadline: Option<Instant>) -> Result<Value> {
        let _lock = lock(&self.checkpoint.with_extension("lock"))?;
        ensure!(inbox::authorized(self)?, "{}", self.opts.not_yet(self));
        let suite = &self.suite;
        let queue = self.queue;
        let opts = self.opts;
        let priority = suite.plan.priority;
        let budget = u64::from(suite.plan.budget);
        // Only a registered plan can be deferred between checks.
        let classify = |files: &Map<String>, candidate: Option<(usize, &Passing)>| {
            suite.classify(queue, self.pool, files, candidate, || {
                Ok(!opts.enqueue || self.admission(deadline)?)
            })
        };
        let deferred = || json!({"status":"ready"});
        let mut checked = false;
        let mut history: History = if let Some(history) = self.recorded()? {
            history
        } else {
            ensure!(!opts.patch, "{}", opts.not_yet(self));
            let Some(baseline) = classify(&suite.files, None)? else {
                return Ok(deferred());
            };
            checked = true;
            let history = History {
                fingerprint: suite.fingerprint.clone(),
                baseline,
                promotions: vec![],
                pending: None,
            };
            self.unchanged()?;
            self.persist(&history)?;
            history
        };
        ensure!(
            history.fingerprint == suite.fingerprint,
            "plan, source, verifier or pool changed; restore it or start over with a new --id"
        );
        let (mut files, mut spent) = restore(queue, suite, &opts.id, &history)?;
        // A crash may hide a published job. Adopt it instead of repeating the checks.
        let mut adopted = false;
        if !opts.patch && history.pending.is_none() && suite.next(history.passing()).is_some() {
            let id = key(&opts.id, history.promotions.len());
            if queue.path(&id).try_exists()? {
                history.pending = Some(id);
                adopted = true;
            }
        }
        if let Some(id) = &history.pending {
            ensure!(!opts.patch, "{}", opts.not_yet(self));
            ensure!(
                *id == key(&opts.id, history.promotions.len()),
                "pending ID changed"
            );
            let target = suite
                .next(history.passing())
                .context("unexpected pending job")?;
            let job = suite.job(target, history.passing(), budget - spent, &files)?;
            let e = queue
                .get(id)
                .with_context(|| format!("missing pending job {id}"))?;
            ensure!(
                job.identity == e.identity
                    && priority == e.priority
                    && (!opts.enqueue || e.plan.as_ref() == Some(&opts.id)),
                "pending job changed"
            );
            if adopted {
                self.persist(&history)?;
            }
            let instead = instead(queue, &e)?;
            let done = instead.as_ref().unwrap_or(&e);
            if done.status == Status::Verified {
                let after = candidate(queue, done, &job)?;
                let Some(passing) = classify(&after, Some((target, history.passing())))? else {
                    return Ok(deferred());
                };
                monotone(history.passing(), &passing, target, suite.missions.len())?;
                let sha = hash(&after)?;
                ensure!(
                    sha != hash(&suite.files)?
                        && !history.promotions.iter().any(|p| p.candidate_sha256 == sha),
                    "repeated source"
                );
                self.unchanged()?;
                history.promotions.push(Promotion {
                    job: done.id.clone(),
                    units: cost(&e, done),
                    candidate_sha256: sha,
                    passing,
                });
                history.pending = None;
                self.persist(&history)?;
                spent += e.counted();
                files = after;
                checked = true;
            }
        }
        let target = suite.next(history.passing());
        ensure!(
            !opts.patch || (target.is_none() && !history.promotions.is_empty()),
            "no completed changes"
        );
        let minimum = target.and_then(|t| {
            let m = &suite.missions[t];
            self.pool
                .actions
                .values()
                .filter(|a| {
                    a.readers.iter().chain([&a.writer]).all(|k| {
                        let r = &self.pool.resources[k];
                        !r.disabled
                            && (m.allow_resources.is_empty() || m.allow_resources.contains(k))
                            && m.requires.iter().all(|need| r.capabilities.contains(need))
                    })
                })
                .map(|a| a.units(self.pool))
                .min()
        });
        // Without an affordable action no repair can start, whatever the checks say.
        let blocked = target.is_some_and(|t| {
            let limit = u64::from(suite.missions[t].budget).min(budget - spent);
            spent == budget || minimum.is_none_or(|units| units > limit)
        });
        // A paused or stopping queue cannot accept a repair, so defer its checks.
        let held = !checked
            && !opts.enqueue
            && history.pending.is_none()
            && target.is_some()
            && !blocked
            && !self.admission(deadline)?;
        if !checked && history.pending.is_none() && !blocked && !held {
            let Some(passing) = classify(&files, None)? else {
                return Ok(deferred());
            };
            ensure!(passing == *history.passing(), "check results changed");
        }
        self.unchanged()?;
        if opts.patch {
            let diff = patch::diff(&suite.files, &files)?;
            self.unchanged()?;
            patch::print(diff)?;
            return Ok(Value::Null);
        }

        // Refused calls are told too, although they count on no budget.
        let promoted: u64 = history.promotions.iter().map(|p| p.units).sum();
        let mut result = json!({"version":1,"id":opts.id,"plan_sha256":suite.fingerprint,
            "source_sha256":hash(&suite.files)?,"current_sha256":hash(&files)?,
            "checks":suite.missions.len(),"passed":history.passing().len(),
            "promotions":history.promotions.iter().map(|p| &p.job).collect::<Vec<_>>(),
            "budget":budget,"units":promoted});
        let Some(target) = target else {
            result["status"] = json!(if history.promotions.is_empty() {
                "already_passing"
            } else {
                "verified"
            });
            return Ok(result);
        };
        result["target"] = json!(target + 1);
        if spent == budget {
            result["status"] = json!("budget_exhausted");
            return Ok(result);
        }
        if held {
            result["status"] = json!("ready");
            return Ok(result);
        }
        let id = key(&opts.id, history.promotions.len());
        if history.pending.is_none() {
            let job = suite.job(target, history.passing(), budget - spent, &files)?;
            // A timer can free a slot but cannot increase a frozen job's budget.
            let Some(units) = minimum else {
                result["status"] = json!("no_matching_action");
                return Ok(result);
            };
            if units > u64::from(job.mission.budget) {
                result["status"] = json!("budget_exhausted");
                result["required"] = json!(units);
                return Ok(result);
            }
            // A stop, cancellation or pause can arrive while a verifier
            // runs. Order the final admission with control changes and
            // check the deadline after staging the frozen inputs.
            let published = queue.publish_if(
                id.clone(),
                priority,
                job,
                opts.enqueue.then(|| opts.id.clone()),
                None,
                || {
                    if !self.admission(deadline)? {
                        return Ok(false);
                    }
                    self.unchanged()?;
                    self.admission(deadline)
                },
            )?;
            if published.is_none() {
                result["status"] = json!("ready");
                return Ok(result);
            }
            history.pending = Some(id.clone());
            self.persist(&history)?;
        }
        let e = queue.get(&id)?;
        let view = queue.view(&e, &Ledger::load(queue.state)?, queue.consumer_active()?)?;
        result["status"] = json!(if e.resumable() || e.status == Status::Verified {
            "waiting"
        } else {
            "stopped"
        });
        result["job"] = json!(id);
        result["job_status"] = view["status"].clone();
        if opts.enqueue {
            result["promoted_units"] = json!(promoted);
        }
        result["units"] = json!(
            promoted
                .checked_add(view["units"].as_u64().context("invalid units")?)
                .context("unit overflow")?
        );
        Ok(result)
    }
}

// Wait without holding the plan lock or repeatedly running the checks.
pub(super) fn run(queue: &Queue, pool: &Pool, pool_path: &Path, opts: Options) -> Result<Value> {
    validate_id(&opts.id)?;
    ensure!(opts.id.len() <= 80, "plan ID exceeds 80 characters");
    let dir = queue.dir.join("plans");
    fs::create_dir_all(&dir)?;
    let cancelled = AtomicBool::new(false);
    let producer = Producer {
        queue,
        pool,
        pool_path,
        opts: &opts,
        generation: queue.stop_generation()?,
        cancelled: &cancelled,
        suite: Suite::load(&opts.plan, pool)?,
        checkpoint: dir.join(format!("{}.json", opts.id)),
    };
    if opts.enqueue {
        return inbox::register(&producer);
    }
    ensure!(inbox::authorized(&producer)?, "{}", opts.not_yet(&producer));
    let end = Instant::now() + Duration::from_secs(opts.wait_seconds);
    loop {
        let result = producer.advance((opts.wait_seconds != 0).then_some(end))?;
        if result["status"] != "waiting"
            || result["job_status"] == "interrupted"
            || Instant::now() >= end
        {
            return Ok(result);
        }
        let id = result["job"].as_str().context("missing waiting job")?;
        while Instant::now() < end {
            if producer.interrupted()? || queue.paused()? || queue.holding()? {
                return Ok(result);
            }
            let e = queue.get(id)?;
            // Without its shift only an open call is worth waiting for.
            let left = e.status == Status::Running && !queue.works_on(&e)?;
            if !e.resumable() || left && !queue.record(&e).is_some_and(|rec| rec.unclear()) {
                break;
            }
            thread::sleep(
                Duration::from_millis(100).min(end.saturating_duration_since(Instant::now())),
            );
        }
    }
}
