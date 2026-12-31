//! Independent repairs share the normal ledger. A wave's speculative holds
//! exist only in memory. Each real dispatch still obtains its own reservation.
use crate::{
    Permissions,
    engine::{Choice, Engine},
    health,
    spec::*,
    store::*,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const CAPACITY_INTERVAL: Duration = Duration::from_secs(1);
const LOOK: Duration = Duration::from_millis(50);

#[derive(clap::Args)]
pub struct Options {
    file: PathBuf,
    #[arg(long)]
    id: String,
    /// Concurrent missions. The pool may impose lower limits.
    #[arg(long,default_value_t=3,value_parser=clap::value_parser!(u8).range(1..=16))]
    jobs: u8,
    /// Use a frozen policy instead of automatic placement for all jobs.
    #[arg(long)]
    policy: Option<PathBuf>,
    /// Project routes and capacity without dispatching or writing state.
    #[arg(long, conflicts_with = "resume")]
    plan: bool,
    /// Poll configured usage collectors when scheduling lacks fresh readings.
    #[arg(long, conflicts_with = "plan")]
    refresh: bool,
    /// Share this wait budget across unstarted jobs and confirmed quota pauses.
    #[arg(long,conflicts_with="plan",default_value_t=0,value_parser=clap::value_parser!(u64).range(0..=604800))]
    wait_seconds: u64,
    /// Continue the same batch with the original inputs and fresh grants.
    #[arg(long)]
    resume: bool,
    #[command(flatten)]
    permissions: Permissions,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    #[schemars(range(min = 1, max = 1))]
    version: u8,
    #[schemars(length(min = 1, max = 128))]
    jobs: Vec<Job>,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    #[schemars(regex(pattern = "^[A-Za-z0-9_-]{1,94}$"))]
    id: String,
    mission: PathBuf,
    #[schemars(regex(pattern = "^[A-Za-z0-9_-]{1,96}$"))]
    action: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    binding: String,
    started: Map<String>,
}

struct Task<'a> {
    run: String,
    engine: Engine<'a>,
    input: String,
    input_bytes: usize,
}

impl Task<'_> {
    /// Whether it got further than the manifest, which names it a moment before its plan is
    /// saved. Until then nobody is asked, and its folder holds nothing but the lock. When
    /// the folder is gone, only the ledger and the last report can tell.
    fn began(&self, ledger: &Ledger, report: &Value) -> Result<bool> {
        let mut told = report["jobs"].as_array().into_iter().flatten();
        let worked = |v: &Value| v["status"] != "blocked" || v["units"] != 0;
        let dir = run_dir(self.engine.state, &self.run)?;
        if ledger.pending.contains_key(&self.run) || told.any(|v| v["run"] == self.run && worked(v))
        {
            return Ok(true);
        }
        if !dir.try_exists()? {
            return Ok(false);
        }
        for item in fs::read_dir(dir)? {
            let item = item?;
            let name = item.file_name();
            // Or half of its first save.
            let half = name.as_encoded_bytes().starts_with(b".tmp") && item.path().is_file();
            if name != "lock" && !half {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn receipt(&self, manifest: &Manifest) -> Result<(Record, Value)> {
        let dir = run_dir(self.engine.state, &self.run)?;
        let record: Record = read(&dir.join("record.json")).with_context(|| {
            format!("missing child checkpoint for {}, refusing replay", self.run)
        })?;
        ensure!(
            record.id == self.run
                && record.batch_sha256.as_ref() == Some(&manifest.binding)
                && record.pool_sha256 == hash(self.engine.pool)?
                && record.input_sha256 == self.input
                && record.live == self.engine.permissions.live
                && record.all_in() == self.engine.permissions.all_in
                && manifest.started.get(&self.run) == Some(&record.action),
            "batch checkpoint mismatch for {}",
            self.run
        );
        let mut value = record.summary(&dir)?;
        if record.unclear() {
            let pending = Ledger::load(self.engine.state)?.pending;
            // Once its agent has surely ended, the job can go on.
            let works = pending.contains_key(&self.run);
            value["status"] = json!(if works { "uncertain" } else { "paused" });
        }
        Ok((record, value))
    }

    // Reserve the reader fan-out plus a writer slot only when it belongs
    // to a different group. Readers finish before the writer starts.
    fn project(&self, ledger: &mut Ledger, action: &Action, at: u64) -> Result<u64> {
        let pool = self.engine.pool;
        let writer = std::slice::from_ref(&action.writer);
        let mut groups = ledger.stage_at(pool, &action.readers, at)?;
        let writer_group = ledger.stage_at(pool, writer, at)?.remove(0);
        if !groups.contains(&writer_group) {
            groups.push(writer_group);
        }
        let mut units = action.units(pool);
        for _ in 1..action.funded_attempts(pool, self.engine.mission) {
            let mut next = ledger.clone();
            if next
                .stage_at(pool, &action.readers, at)
                .and_then(|_| next.stage_at(pool, writer, at))
                .is_err()
            {
                break;
            }
            *ledger = next;
            units += action.units(pool);
        }
        ledger.pending.insert(
            self.run.clone(),
            Reservation {
                groups,
                step: 0,
                role: "projection".into(),
                total_units: units,
                until: None,
                first: false,
            },
        );
        Ok(units)
    }

    fn execute(&self, choice: Option<Choice>, manifest: &Manifest) -> Result<Value> {
        let result = self
            .engine
            .execute_bound(&self.run, choice, Some(&manifest.binding));
        // A lost reply is a charged, unresolved dispatch. Only the ledger
        // and the durable checkpoint may classify it, never the exit code.
        // Without a receipt, the engine's own error is the only explanation.
        let mut receipt = match (self.receipt(manifest), &result) {
            (Err(lost), Err(err)) => {
                anyhow::bail!("run {} failed: {err:#}. Receipt: {lost:#}", self.run)
            }
            (receipt, _) => receipt?.1,
        };
        if receipt["status"] == "running" {
            receipt["status"] = json!("blocked");
            if let Err(err) = result {
                receipt["reason"] = json!(err.to_string());
            }
        }
        Ok(receipt)
    }
}

fn summary(batch: &Batch, options: &Options, results: &mut [Value], binding: &str) -> Value {
    let mut units = 0;
    let mut projected = 0;
    for (job, v) in batch.jobs.iter().zip(results.iter_mut()) {
        v["id"] = json!(job.id);
        units += v["units"].as_u64().unwrap_or(0);
        projected += v["projected_units"].as_u64().unwrap_or(0);
    }
    // The most severe verdict of any job names the batch.
    let status = [
        "uncertain",
        "abandoned",
        "failed",
        "held",
        "paused",
        "blocked",
        "verified",
    ]
    .into_iter()
    .find(|&word| results.iter().any(|v| v["status"] == word))
    .unwrap_or(if options.plan {
        "planned"
    } else {
        "already_passing"
    });
    let mut out = json!({"version":1,"batch":options.id,"batch_sha256":binding,"all_in":options.permissions.all_in,
        "status":status,"jobs":results,"units":units});
    if options.plan {
        out["projected_units"] = json!(projected);
        out["dispatched"] = json!(false);
    }
    out
}

fn save_report(path: &Path, report: &Value) -> Result<()> {
    if read::<Value>(path).ok().as_ref() != Some(report) {
        save(path, report)?;
    }
    Ok(())
}

fn fits(pool: &Pool, ledger: &Ledger, (readers, writer): (&[String], &String), at: u64) -> bool {
    let mut trial = ledger.clone();
    trial.stage_at(pool, readers, at).is_ok()
        && trial
            .stage_at(pool, std::slice::from_ref(writer), at)
            .is_ok()
}

// A passive observation can expire between collector polls. Check only the
// shared ledger here, each time it is saved and on every whole second, when
// windows reset. An unrelated write must not repeat probes or collectors.
// Normal placement and the locked reservation still decide whether to launch.
fn wait_for_capacity(
    pool: &Pool,
    state: &Path,
    blocked: &[(&[String], &String)],
    limit: Duration,
) -> Result<Duration> {
    let start = Instant::now();
    let path = state.join("capacity.json");
    let mut last = None;
    loop {
        let left = limit.saturating_sub(start.elapsed());
        if left.is_zero() {
            break;
        }
        thread::sleep(left.min(LOOK));
        let at = now();
        let seen = Some((at, saved(&path)));
        if seen == last {
            continue;
        }
        last = seen;
        let ledger = Ledger::load(state)?;
        if blocked.iter().any(|&a| fits(pool, &ledger, a, at)) {
            break;
        }
    }
    Ok(start.elapsed())
}

pub fn run(pool: &Pool, state: &Path, options: &Options) -> Result<Value> {
    identifier(&options.id)?;
    let batch: Batch = read(&options.file)
        .with_context(|| format!("cannot read the batch file {}", options.file.display()))?;
    ensure!(
        batch.version == 1,
        "batch file {} is version {}, use version 1",
        options.file.display(),
        batch.version
    );
    ensure!(
        !batch.jobs.is_empty(),
        "batch file {} has no jobs, add at least one job",
        options.file.display()
    );
    ensure!(
        batch.jobs.len() <= 128,
        "batch file {} has {} jobs, split it into batches of at most 128",
        options.file.display(),
        batch.jobs.len()
    );
    let all_in = options.permissions.all_in;
    ensure!(
        !all_in || (options.policy.is_none() && batch.jobs.iter().all(|job| job.action.is_none())),
        "--all-in requires automatic routing without --policy or job action pins"
    );
    let pool_sha256 = hash(pool)?;
    let policy: Option<Policy> = options
        .policy
        .as_deref()
        .map(|path| {
            read(path).with_context(|| format!("cannot read the batch policy {}", path.display()))
        })
        .transpose()?;
    if let Some(p) = &policy {
        ensure!(
            p.version == 1,
            "unsupported batch policy version {}",
            p.version
        );
        ensure!(
            p.pool_sha256 == pool_sha256,
            "batch policy does not match the current pool"
        );
        for (family, action) in &p.routes {
            ensure!(
                pool.actions.contains_key(action),
                "batch policy routes family {} to unknown action {}",
                family,
                action
            );
        }
    }
    let base = options.file.parent().unwrap();
    // A bare file name has an empty parent, which cannot be resolved.
    let home = base.join(".").canonicalize()?;
    let mut seen = BTreeSet::new();
    let mut missions = vec![];
    for job in &batch.jobs {
        identifier(&job.id)?;
        identifier(&format!("{}-{}", options.id, job.id))?;
        ensure!(
            seen.insert(job.id.to_ascii_lowercase()),
            "duplicate job id {}",
            job.id
        );
        if let Some(a) = &job.action {
            ensure!(
                policy.is_none(),
                "job {} cannot pin action {} with --policy",
                job.id,
                a
            );
            ensure!(
                pool.actions.contains_key(a),
                "unknown action {} for job {}",
                a,
                job.id
            );
        }
        let path = base.join(&job.mission);
        // A mission names files to send and a command to run. Resolve links
        // before reading it, so a batch cannot reach another project.
        let real = path
            .canonicalize()
            .with_context(|| format!("cannot find the mission of job {}", job.id))?;
        ensure!(
            real.starts_with(&home),
            "mission of job {} is outside the batch file's folder",
            job.id
        );
        let mission: Mission =
            read(&real).with_context(|| format!("cannot read the mission of job {}", job.id))?;
        let dir = real.parent().context("invalid mission path")?;
        let root = dir
            .join(&mission.root)
            .canonicalize()
            .with_context(|| format!("cannot find the root of job {}", job.id))?;
        ensure!(
            root.starts_with(&home),
            "root of job {} is outside the batch file's folder",
            job.id
        );
        mission.check_public(dir)?;
        missions.push((mission, real));
    }
    let mut tasks = vec![];
    let mut bytes = 0;
    for (job, (mission, path)) in batch.jobs.iter().zip(&missions) {
        let dir = path.parent().context("invalid mission path")?;
        let files = mission
            .snapshot(dir)
            .with_context(|| format!("cannot read the mission files of job {}", job.id))?;
        let input_bytes = files.values().map(String::len).sum::<usize>();
        bytes += input_bytes;
        ensure!(bytes <= 64 * 1024 * 1024, "batch inputs exceed 64 MiB");
        let engine = Engine {
            pool,
            state,
            permissions: &options.permissions,
            mission,
            files,
            verifier: mission.verifier(dir)?,
            plans: Default::default(),
        };
        tasks.push(Task {
            run: format!("{}-{}", options.id, job.id),
            input: engine.input_hash()?,
            input_bytes,
            engine,
        });
    }
    let inputs: Vec<_> = tasks.iter().map(|t| &t.input).collect();
    let mut binding = hash(&(
        &options.id,
        &batch,
        &pool_sha256,
        &policy,
        options.permissions.live,
        inputs,
    ))?;
    // Existing manifests keep their original digest. A resume cannot opt
    // an existing batch into or out of automatic provider handoffs.
    if all_in {
        binding = hash(&("all-in", binding))?;
    }
    let dir = state.join("batches").join(&options.id);
    let path = dir.join("manifest.json");
    let _guard = if options.resume {
        ensure!(dir.try_exists()?, "batch {} does not exist", options.id);
        Some(lock(&dir.join("lock"))?)
    } else {
        None
    };
    // A crash before the first save leaves a directory without a manifest.
    // Nothing was dispatched yet, and any existing run is refused below.
    let mut manifest = if options.resume && path.try_exists()? {
        let prior: Manifest = read(&path)
            .with_context(|| format!("cannot read the batch manifest {}", path.display()))?;
        ensure!(
            prior.binding == binding,
            "batch inputs changed, resume with the original jobs, missions, files, pool, \
             policy, live setting and --all-in choice, or start over with another --id"
        );
        prior
    } else {
        ensure!(
            options.resume || !dir.try_exists()?,
            "batch {} exists, inspect runs or use --resume",
            options.id
        );
        Manifest {
            binding,
            started: Map::new(),
        }
    };
    // Validate every old receipt before resuming any work, including jobs
    // previously blocked by grants or quota and missing from the manifest.
    let mut results = vec![];
    let mut remaining = BTreeSet::new();
    let mut resuming = BTreeSet::new();
    let mut paused = BTreeSet::new();
    let initial = Ledger::load(state)?;
    let report = read(&dir.join("report.json")).unwrap_or_default();
    for (i, t) in tasks.iter().enumerate() {
        let began = if options.resume {
            t.began(&initial, &report)?
        } else {
            run_dir(state, &t.run)?.try_exists()? || initial.pending.contains_key(&t.run)
        };
        if began && manifest.started.contains_key(&t.run) {
            let (record, receipt) = t.receipt(&manifest)?;
            if matches!(receipt["status"].as_str(), Some("running" | "paused"))
                || receipt["status"] == "held" && record.worker_recovered(&initial)
            {
                resuming.insert(i);
            }
            results.push(receipt);
        } else {
            ensure!(
                !began,
                "run id {} already exists, inspect it or use another --id",
                t.run
            );
            manifest.started.remove(&t.run);
            remaining.insert(i);
            results.push(
                json!({"run":t.run,"units":0,"status":"blocked","action":batch.jobs[i].action}),
            );
        }
    }
    let new = !options.resume && !options.plan;
    if new {
        fs::create_dir_all(dir.parent().unwrap())?;
        fs::create_dir(&dir)?;
    }
    let _new = new.then(|| lock(&dir.join("lock"))).transpose()?;
    if !options.plan && !path.try_exists()? {
        save(&path, &manifest)?;
    }
    let refresh = !options.plan && (options.refresh || all_in);
    let refresh_path = state.join("refresh.json");
    let mut refreshed = read::<(u64, String)>(&refresh_path)
        .ok()
        .and_then(|(at, digest)| (digest == pool_sha256).then_some(at));
    let mut projection = initial;
    let preview_time = now();
    let mut wave = 0;
    let mut siblings_finished = false;
    let mut attempted_at = now();
    let mut waiting = Duration::from_secs(options.wait_seconds);
    // Neither a new reading nor a free slot can supply a missing grant,
    // raise a mission's budget, or widen the resources a mission allows.
    let granted = |key: &String| health::authorize(pool, &options.permissions, key).is_ok();
    let allowed = |i: usize, key: &String| {
        let resources = &missions[i].0.allow_resources;
        resources.is_empty() || resources.contains(key)
    };
    while !remaining.is_empty()
        || !resuming.is_empty()
        || (!paused.is_empty() && !waiting.is_zero())
    {
        let wave_start = Instant::now();
        wave += 1;
        // A job whose agent may still work is uncertain and never enters this
        // set. Only an explicit resume may recover running work.
        if !resuming.is_empty() {
            projection = Ledger::load(state)?;
            let at = now();
            let mut ready = vec![];
            for &i in &resuming {
                let action = &pool.actions[&manifest.started[&tasks[i].run]];
                if action.readers.iter().chain([&action.writer]).all(granted)
                    && tasks[i].project(&mut projection, action, at).is_ok()
                {
                    ready.push(i);
                    if ready.len() == usize::from(options.jobs) {
                        break;
                    }
                }
            }
            attempted_at = now();
            if ready.is_empty() {
                for i in std::mem::take(&mut resuming) {
                    let had_paused = !paused.is_empty();
                    results[i] = tasks[i].execute(None, &manifest)?;
                    if results[i]["status"] == "paused" {
                        paused.insert(i);
                    } else if had_paused {
                        siblings_finished = true;
                    }
                }
            } else {
                for &i in &ready {
                    resuming.remove(&i);
                }
                let mut finished = false;
                let mut updated = false;
                let wave_err = thread::scope(|scope| {
                    let bound = &manifest;
                    let handles: Vec<_> = ready
                        .into_iter()
                        .map(|i| {
                            let task = &tasks[i];
                            (
                                i,
                                crate::transport::beside(scope, move || task.execute(None, bound)),
                            )
                        })
                        .collect();
                    let mut first_err = None;
                    for (i, h) in handles {
                        let outcome = match h.join() {
                            Ok(r) => r,
                            Err(_) => Err(anyhow::anyhow!("batch worker panicked")),
                        };
                        match outcome {
                            Ok(result) => {
                                results[i] = result;
                                updated = true;
                                if results[i]["status"] == "paused" {
                                    paused.insert(i);
                                } else {
                                    finished = true;
                                }
                            }
                            Err(err) => {
                                first_err.get_or_insert(err);
                            }
                        }
                    }
                    first_err
                });
                if let Some(err) = wave_err {
                    if updated {
                        let snapshot = summary(&batch, options, &mut results, &manifest.binding);
                        let _ = save_report(&dir.join("report.json"), &snapshot);
                    }
                    return Err(err);
                }
                if finished && !paused.is_empty() {
                    siblings_finished = true;
                }
                if !resuming.is_empty() {
                    continue;
                }
            }
        }
        if !options.plan {
            projection = Ledger::load(state)?;
        }
        let at = if options.plan { preview_time } else { now() };
        let due = refresh
            && refreshed
                .is_none_or(|last| now().saturating_sub(last) >= REFRESH_INTERVAL.as_secs());
        let before = due.then(|| projection.clone());
        let mut cache = Map::<health::Observation>::new();
        let mut chosen = vec![];
        for &i in &remaining {
            let t = &tasks[i];
            let action = batch.jobs[i].action.as_deref();
            let route = if options.plan {
                t.engine
                    .preview_on(action, policy.as_ref(), false, &projection, &mut cache, at)
            } else {
                t.engine
                    .choose_on(action, policy.as_ref(), false, &projection, &mut cache, at)
            };
            let choice = match route {
                Ok(choice) => choice,
                Err(e) => {
                    results[i]["reason"] = json!(e.to_string());
                    continue;
                }
            };
            let units = t.project(&mut projection, &pool.actions[&choice.action], at)?;
            if options.plan {
                results[i] = json!({"run":t.run,"units":0,"status":"planned","wave":wave,
                    "projected_units":units,"action":choice.action,"next_reset":choice.next_reset});
            }
            chosen.push((i, choice));
            if chosen.len() == usize::from(options.jobs) {
                break;
            }
        }
        let (blocked, just_reset) = if before.is_some() || chosen.is_empty() {
            let basis = before.as_ref().unwrap_or(&projection);
            let mut blocked: Vec<_> = pool
                .actions
                .iter()
                .filter_map(|(name, action)| {
                    let pair = (action.readers.as_slice(), &action.writer);
                    let keys = action.readers.iter().chain([&action.writer]);
                    let requested = remaining.iter().any(|&i| {
                        let family = &missions[i].0.family;
                        let pin = batch.jobs[i].action.as_ref().or_else(|| {
                            policy
                                .as_ref()
                                .map(|p| p.routes.get(family).unwrap_or(&pool.default))
                        });
                        !chosen.iter().any(|(j, _)| *j == i)
                            && pin.is_none_or(|id| name == id)
                            && action.funded_attempts(pool, &missions[i].0) > 0
                            && keys.clone().all(|key| {
                                allowed(i, key)
                                    && tasks[i].input_bytes as u128
                                        <= pool.resources[key].context_bytes as u128
                            })
                    });
                    (keys.clone().all(granted) && requested && !fits(pool, basis, pair, at))
                        .then_some(pair)
                })
                .collect();
            // A paused child may already have some or all reader briefs.
            // Watch each stage independently. Only the engine can decide
            // which unfinished work to admit when a resource becomes free.
            let mut watched = BTreeSet::new();
            for &i in &paused {
                let original = &pool.actions[&manifest.started[&tasks[i].run]];
                let backups = pool
                    .actions
                    .values()
                    .filter(|a| all_in && a.accepts_reviews_from(original))
                    .map(|a| &a.writer);
                watched.extend(
                    original
                        .readers
                        .iter()
                        .chain([&original.writer])
                        .chain(backups)
                        .filter(|key| allowed(i, key) && granted(key)),
                );
            }
            // wait_for_capacity only detects blocked -> available changes
            // after this snapshot. A short cooldown can expire during the
            // worker's join and checkpoint writes, before waiting even starts.
            let just_reset = watched.iter().any(|&key| {
                basis
                    .paused_until(&pool.resources[key].group, attempted_at)
                    .is_some_and(|end| end <= at)
            });
            blocked.extend(
                watched
                    .into_iter()
                    .map(|key| (&[] as &[String], key))
                    .filter(|&a| !fits(pool, basis, a, at)),
            );
            (blocked, just_reset)
        } else {
            (vec![], false)
        };
        if let Some(before) = before
            && chosen.len() < usize::from(options.jobs)
            && !blocked.is_empty()
        {
            projection = before;
            crate::meter::refresh(pool, state)?;
            let at = now();
            save(&refresh_path, &(at, &pool_sha256))?;
            refreshed = Some(at);
            resuming = std::mem::take(&mut paused);
            siblings_finished = false;
            continue;
        }
        if chosen.is_empty() {
            // A sibling may also have released a slot before this snapshot.
            // Recheck once, then wait for a capacity transition.
            let retry_now = just_reset || (siblings_finished && !paused.is_empty());
            // Waiting cannot help when no remaining or paused job has a blocked
            // granted action or resource within its mission's allowed resources.
            if waiting.is_zero() || (!retry_now && blocked.is_empty()) {
                break;
            }
            let snapshot = summary(&batch, options, &mut results, &manifest.binding);
            save_report(&dir.join("report.json"), &snapshot)?;
            let elapsed = if retry_now {
                wave_start.elapsed()
            } else {
                let interval = refreshed.map_or(REFRESH_INTERVAL, |last| {
                    Duration::from_secs(
                        REFRESH_INTERVAL
                            .as_secs()
                            .saturating_sub(now().saturating_sub(last)),
                    )
                    .max(CAPACITY_INTERVAL)
                });
                wait_for_capacity(pool, state, &blocked, waiting.min(interval))?
            };
            waiting = waiting.saturating_sub(elapsed);
            if retry_now && waiting.is_zero() {
                break;
            }
            resuming = std::mem::take(&mut paused);
            siblings_finished = false;
            continue;
        }
        for (i, choice) in &chosen {
            remaining.remove(i);
            projection.pending.remove(&tasks[*i].run);
            if !options.plan {
                manifest
                    .started
                    .insert(tasks[*i].run.clone(), choice.action.clone());
            }
        }
        if !options.plan {
            // Record intent before launching. Even if the coordinator dies
            // between creation and dispatch a missing receipt fails closed.
            save(&path, &manifest)?;
            attempted_at = now();
            siblings_finished = chosen.len() > 1 || !paused.is_empty();
            let mut updated = false;
            let wave_err = thread::scope(|scope| {
                let bound = &manifest;
                let handles: Vec<_> = chosen
                    .into_iter()
                    .map(|(i, c)| {
                        let task = &tasks[i];
                        (
                            i,
                            crate::transport::beside(scope, move || task.execute(Some(c), bound)),
                        )
                    })
                    .collect();
                let mut first_err = None;
                for (i, h) in handles {
                    let outcome = match h.join() {
                        Ok(r) => r,
                        Err(_) => Err(anyhow::anyhow!("batch worker panicked")),
                    };
                    match outcome {
                        Ok(result) => {
                            results[i] = result;
                            updated = true;
                            if results[i]["status"] == "paused" {
                                paused.insert(i);
                            }
                        }
                        Err(err) => {
                            first_err.get_or_insert(err);
                        }
                    }
                }
                first_err
            });
            if let Some(err) = wave_err {
                if updated {
                    let snapshot = summary(&batch, options, &mut results, &manifest.binding);
                    let _ = save_report(&dir.join("report.json"), &snapshot);
                }
                return Err(err);
            }
        }
    }
    let report = summary(&batch, options, &mut results, &manifest.binding);
    if !options.plan {
        save_report(&dir.join("report.json"), &report)?;
    }
    Ok(report)
}
