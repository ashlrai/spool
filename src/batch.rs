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
};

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
    /// Poll configured usage collectors before scheduling and during long batches.
    #[arg(long, conflicts_with = "plan")]
    refresh: bool,
    /// Wait up to this many seconds for previously unstarted jobs to become eligible.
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
    id: String,
    mission: PathBuf,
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
}

impl Task<'_> {
    fn receipt(&self, manifest: &Manifest) -> Result<Value> {
        let dir = run_dir(self.engine.state, &self.run)?;
        let record: Record =
            read(&dir.join("record.json")).context("missing child checkpoint, refusing replay")?;
        ensure!(
            record.id == self.run
                && record.batch_sha256.as_ref() == Some(&manifest.binding)
                && record.pool_sha256 == hash(self.engine.pool)?
                && record.input_sha256 == self.input
                && record.live == self.engine.permissions.live
                && manifest.started.get(&self.run) == Some(&record.action),
            "batch checkpoint mismatch"
        );
        let mut value = record.summary(&dir)?;
        if let Some(p) = Ledger::load(self.engine.state)?.pending.get(&self.run) {
            value["units"] = json!(p.total_units);
            if !p.confirmed(&record) {
                value["status"] = json!("uncertain");
            }
        }
        Ok(value)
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
        let mut receipt = self.receipt(manifest)?;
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
    let mut status = if options.plan {
        "planned"
    } else {
        "already_passing"
    };
    let mut units = 0;
    let mut projected = 0;
    for (job, v) in batch.jobs.iter().zip(results.iter_mut()) {
        v["id"] = json!(job.id);
        units += v["units"].as_u64().unwrap_or(0);
        projected += v["projected_units"].as_u64().unwrap_or(0);
    }
    for verdict in ["verified", "blocked", "failed", "abandoned", "uncertain"] {
        if results.iter().any(|v| v["status"] == verdict) {
            status = verdict;
        }
    }
    let mut out = json!({"version":1,"batch":options.id,"batch_sha256":binding,
        "status":status,"jobs":results,"units":units});
    if options.plan {
        out["projected_units"] = json!(projected);
        out["dispatched"] = json!(false);
    }
    out
}

pub fn run(pool: &Pool, state: &Path, options: &Options) -> Result<Value> {
    identifier(&options.id)?;
    let batch: Batch = read(&options.file)?;
    ensure!(
        batch.version == 1 && (1..=128).contains(&batch.jobs.len()),
        "expected batch v1 with 1 to 128 jobs"
    );
    let policy: Option<Policy> = options.policy.as_deref().map(read).transpose()?;
    if let Some(p) = &policy {
        ensure!(
            p.version == 1
                && p.pool_sha256 == hash(pool)?
                && p.routes.values().all(|a| pool.actions.contains_key(a)),
            "invalid batch policy"
        );
    }
    let base = options.file.parent().unwrap();
    let mut seen = BTreeSet::new();
    let mut missions = vec![];
    for job in &batch.jobs {
        identifier(&job.id)?;
        identifier(&format!("{}-{}", options.id, job.id))?;
        ensure!(seen.insert(job.id.to_ascii_lowercase()), "duplicate job id");
        if let Some(a) = &job.action {
            ensure!(
                policy.is_none() && pool.actions.contains_key(a),
                "invalid action or action combined with policy"
            );
        }
        let path = base.join(&job.mission);
        missions.push((read::<Mission>(&path)?, path));
    }
    let mut tasks = vec![];
    let mut bytes = 0;
    for (job, (mission, path)) in batch.jobs.iter().zip(&missions) {
        let dir = path.parent().context("invalid mission path")?;
        let files = mission.snapshot(dir)?;
        bytes += files.values().map(String::len).sum::<usize>();
        ensure!(bytes <= 64 * 1024 * 1024, "batch inputs exceed 64 MiB");
        let engine = Engine {
            pool,
            state,
            permissions: &options.permissions,
            mission,
            files,
            verifier: mission.verifier(dir)?,
        };
        tasks.push(Task {
            run: format!("{}-{}", options.id, job.id),
            input: engine.input_hash()?,
            engine,
        });
    }
    let inputs: Vec<_> = tasks.iter().map(|t| &t.input).collect();
    let binding = hash(&(
        &options.id,
        &batch,
        hash(pool)?,
        &policy,
        options.permissions.live,
        inputs,
    ))?;
    let dir = state.join("batches").join(&options.id);
    let path = dir.join("manifest.json");
    let _guard = if options.resume {
        Some(lock(&dir.join("lock"))?)
    } else {
        None
    };
    let mut manifest = if options.resume {
        let prior: Manifest = read(&path)?;
        ensure!(prior.binding == binding, "batch inputs changed");
        prior
    } else {
        ensure!(
            !dir.try_exists()?,
            "batch exists, inspect runs or use --resume"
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
    let initial = Ledger::load(state)?;
    for (i, t) in tasks.iter().enumerate() {
        if manifest.started.contains_key(&t.run) {
            results.push(t.receipt(&manifest)?);
        } else {
            ensure!(
                !run_dir(state, &t.run)?.try_exists()? && !initial.pending.contains_key(&t.run),
                "run id {} already exists",
                t.run
            );
            remaining.insert(i);
            results.push(
                json!({"run":t.run,"units":0,"status":"blocked","action":batch.jobs[i].action}),
            );
        }
    }
    let _new = if !options.resume && !options.plan {
        fs::create_dir_all(dir.parent().unwrap())?;
        fs::create_dir(&dir)?;
        let guard = lock(&dir.join("lock"))?;
        save(&path, &manifest)?;
        Some(guard)
    } else {
        None
    };
    let mut refreshed = std::time::Instant::now();
    if options.refresh
        && (!remaining.is_empty() || results.iter().any(|r| r["status"] == "running"))
    {
        crate::meter::refresh(pool, state)?;
        refreshed = std::time::Instant::now();
    }
    for (task, result) in tasks.iter().zip(results.iter_mut()) {
        if result["status"] == "running" {
            *result = task.execute(None, &manifest)?;
        }
    }
    let mut projection = initial;
    let preview_time = now();
    let mut wave = 0;
    let mut waiting = std::time::Duration::from_secs(options.wait_seconds);
    while !remaining.is_empty() {
        wave += 1;
        if options.refresh && refreshed.elapsed().as_secs() >= 60 {
            crate::meter::refresh(pool, state)?;
            refreshed = std::time::Instant::now();
        }
        if !options.plan {
            projection = Ledger::load(state)?;
        }
        let at = if options.plan { preview_time } else { now() };
        let mut cache = Map::<health::Observation>::new();
        let mut chosen = vec![];
        for &i in &remaining {
            let t = &tasks[i];
            let route = t.engine.choose_on(
                batch.jobs[i].action.as_deref(),
                policy.as_ref(),
                false,
                &projection,
                &mut cache,
                at,
            );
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
            } else {
                manifest
                    .started
                    .insert(t.run.clone(), choice.action.clone());
            }
            chosen.push((i, choice));
            if chosen.len() == usize::from(options.jobs) {
                break;
            }
        }
        if chosen.is_empty() {
            if waiting.is_zero() {
                break;
            }
            // Only unstarted jobs remain here. Never automatically retry a
            // started worker after a transport error, including across resets.
            let delay = waiting.min(std::time::Duration::from_secs(60));
            let snapshot = summary(&batch, options, &mut results, &manifest.binding);
            save(&dir.join("report.json"), &snapshot)?;
            thread::sleep(delay);
            waiting -= delay;
            continue;
        }
        for (i, _) in &chosen {
            remaining.remove(i);
            projection.pending.remove(&tasks[*i].run);
        }
        if !options.plan {
            // Record intent before launching. Even if the coordinator dies
            // between creation and dispatch a missing receipt fails closed.
            save(&path, &manifest)?;
            let completed = thread::scope(|scope| {
                let bound = &manifest;
                let handles: Vec<_> = chosen
                    .into_iter()
                    .map(|(i, c)| {
                        let task = &tasks[i];
                        (i, scope.spawn(move || task.execute(Some(c), bound)))
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|(i, h)| {
                        Ok((
                            i,
                            h.join()
                                .map_err(|_| anyhow::anyhow!("batch worker panicked"))??,
                        ))
                    })
                    .collect::<Result<Vec<_>>>()
            })?;
            for (i, result) in completed {
                results[i] = result;
            }
        }
    }
    let report = summary(&batch, options, &mut results, &manifest.binding);
    if !options.plan {
        save(&dir.join("report.json"), &report)?;
    }
    Ok(report)
}
