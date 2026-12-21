//! One private, persistent inbox per pool. Publication is an atomic directory
//! rename. Neither editing a live checkout nor appending work changes a claim.
mod advance;
mod attribution;
mod discover;
mod forecast;
pub(crate) use forecast::forecast;
mod work;
pub use advance::Plan;
pub use discover::Discovery;
pub(crate) use discover::retry_scope;

use crate::{patch, spec::*, store::*};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(clap::Subcommand)]
pub enum Command {
    /// Fingerprint a trusted mission without running its verifier or workers.
    Inspect { mission: PathBuf },
    /// Freeze an input snapshot. Repeating the same submission is idempotent.
    Add(Submission),
    /// Advance dependent repairs and export a cumulative patch with --patch.
    Advance(advance::Options),
    /// Find reproducible problems in selected files and fill available queue slots.
    Discover(discover::Options),
    /// Drain ready work or listen for arrivals for a bounded time.
    Work(work::Options),
    /// Inspect the queue or one submission. Prints no file contents.
    Status { id: Option<String> },
    /// Audit the reserve on an older rolling subscription from settled queue charges.
    Reconcile {
        /// One collected subscription window with a legacy reserve.
        window: String,
        /// Apply this preview only if queue and ledger have always shared one history.
        #[arg(long, value_name = "PREVIEW_SHA256")]
        apply_shared_history: Option<String>,
    },
    /// Stop new admissions. In-flight calls may finish.
    Pause,
    /// Stop discovery and let the active consumer finish its claimed jobs.
    Stop {
        /// Finish reserved calls and pause claimed work before its next reservation.
        #[arg(long)]
        checkpoint: bool,
    },
    /// Reopen admissions without starting a worker.
    Resume,
    /// Cancel a job before its first claim.
    Cancel { id: String },
    /// Cancel a registered plan and retract its unclaimed job. Claimed work continues.
    CancelPlan { id: String },
    /// Reconsider a held job after resolving the infrastructure problem.
    Retry { id: String },
    /// Export a verified diff against the frozen source snapshot.
    Patch {
        id: String,
        /// Emit the verified replacement text for changed files as a JSON object.
        #[arg(long)]
        json: bool,
    },
}

#[derive(clap::Args)]
pub struct Submission {
    mission: PathBuf,
    /// Stable lowercase identifier, up to 94 characters.
    #[arg(long)]
    id: String,
    /// Higher values go first, then earlier submissions.
    #[arg(long, default_value_t = 0)]
    priority: u8,
    #[arg(long)]
    expect_input: Option<String>,
    #[arg(long)]
    expect_pool: Option<String>,
    #[arg(long)]
    expect_definition: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Queued,
    Blocked,
    Running,
    Paused,
    Held,
    Uncertain,
    Cancelled,
    Verified,
    AlreadyPassing,
    Failed,
    Abandoned,
}

#[derive(Clone, Serialize, Deserialize, Eq, PartialEq)]
struct Identity {
    version: u8,
    input_sha256: String,
    pool_sha256: String,
    definition_sha256: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    #[serde(flatten)]
    identity: Identity,
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grant_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<String>,
    run: String,
    priority: u8,
    submitted_ns: u64,
    updated_at: u64,
    status: Status,
    units: u64,
    action: Option<String>,
    writer: Option<String>,
    handoffs: u64,
    binding: Option<String>,
    reason: Option<String>,
    candidate_sha256: Option<String>,
    #[serde(default)]
    learned: bool,
    #[serde(default)]
    evidence_recorded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery_recorded: Option<bool>,
}

impl Entry {
    fn matches_record(&self, rec: &Record) -> bool {
        self.binding.is_some()
            && rec.id == self.run
            && rec.batch_sha256 == self.binding
            && rec.input_sha256 == self.identity.input_sha256
            && rec.pool_sha256 == self.identity.pool_sha256
            && Some(&rec.action) == self.action.as_ref()
    }

    fn update_route(&mut self, rec: &Record) {
        let (writer, handoffs) = rec.route();
        self.writer = writer.map(str::to_owned);
        self.handoffs = handoffs;
    }

    fn resumable(&self) -> bool {
        matches!(
            self.status,
            Status::Queued | Status::Blocked | Status::Running | Status::Paused
        )
    }

    fn set(&mut self, status: Status, reason: Option<&str>) {
        self.status = status;
        self.reason = reason.map(str::to_string);
        self.updated_at = now();
    }
}

pub(crate) struct Queue<'a> {
    state: &'a Path,
    dir: PathBuf,
}

fn validate_id(id: &str) -> Result<()> {
    identifier(id)?;
    ensure!(
        id.len() <= 94 && !id.bytes().any(|c| c.is_ascii_uppercase()),
        "expected lowercase queue ID of at most 94 characters"
    );
    Ok(())
}

struct Snapshot {
    mission: Mission,
    files: Map<String>,
    identity: Identity,
}

impl Snapshot {
    fn capture(path: &Path, pool: &Pool) -> Result<Self> {
        let path = path.canonicalize()?;
        let parent = path.parent().context("missing parent")?;
        let mut mission: Mission = read(&path)?;
        let root = parent.join(&mission.root).canonicalize()?;
        mission.root = root;
        let files = mission.snapshot(parent)?;
        let verifier = mission.verifier(parent)?;
        let definition_sha256 = hash(&(&mission, &verifier))?;
        // Preserve the verifier command as exact argv. Bind the declared
        // verifier dependencies in place so drift stops the job.
        mission.verify_files = verifier.keys().map(PathBuf::from).collect();
        mission.root = "source".into();
        let identity = Identity {
            version: 1,
            input_sha256: hash(&(&mission, &files, &verifier))?,
            definition_sha256,
            pool_sha256: hash(pool)?,
        };
        Ok(Self {
            mission,
            files,
            identity,
        })
    }
}

impl Queue<'_> {
    fn reconcile(
        &self,
        pool: &Pool,
        pool_path: &Path,
        id: &str,
        apply: Option<&str>,
    ) -> Result<Value> {
        let policy = crate::quota::recovery::Policy::configured(pool, &[], &[id.to_owned()])?;
        let before = Ledger::load(self.state)?;
        let clock = now();
        ensure!(before.pending.is_empty(), "outstanding reservations");
        ensure!(
            before.usage.window_deadline(pool, id, clock, 0).is_some(),
            "refresh the subscription before reconciliation"
        );
        // Terminal evidence is immutable. Do all filesystem scans outside
        // the capacity lock. Bind the decision to this exact ledger snapshot.
        let evidence = attribution::inspect(self, pool, &before)?;
        let ledger_hash = hash(&before)?;
        let pool_hash = hash(pool)?;
        let mut preview = before.clone();
        let audit = policy.reconcile(id, &mut preview, &evidence.credited, clock)?;
        let proof = hash(&(
            "reconcile-v1",
            &pool_hash,
            id,
            &ledger_hash,
            &evidence,
            &audit,
        ))?;
        if let Some(expected) = apply {
            ensure!(expected == proof, "preview changed, inspect again");
            ensure!(
                audit["previous_bound"] != audit["proposed_bound"],
                "no improvement"
            );
            change(self.state, |ledger| {
                let at = now();
                ensure!(
                    hash(ledger)? == ledger_hash && hash(&read::<Pool>(pool_path)?)? == pool_hash,
                    "pool or ledger changed during reconciliation"
                );
                ensure!(
                    ledger.usage.window_deadline(pool, id, at, 0).is_some(),
                    "subscription expired during reconciliation"
                );
                ensure!(
                    policy.reconcile(id, ledger, &evidence.credited, at)? == audit,
                    "reconciliation changed"
                );
                Ok(())
            })?;
        }
        Ok(
            json!({"version":1,"window":id,"status":if apply.is_some() {"applied"} else {"preview"},
            "preview_sha256":proof,"pool_sha256":pool_hash,
            "accepted_jobs":evidence.accepted,"skipped_jobs":evidence.skipped,"audit":audit}),
        )
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join("jobs").join(id)
    }
    fn receipt(&self, id: &str) -> PathBuf {
        self.path(id).join("receipt.json")
    }
    pub(crate) fn edit(&self) -> Result<File> {
        fs::create_dir_all(&self.dir)?;
        let file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.dir.join("edit.lock"))?;
        file.lock()?;
        Ok(file)
    }
    fn paused(&self) -> Result<bool> {
        self.dir.join("paused").try_exists().map_err(Into::into)
    }
    fn stopping(&self) -> Result<bool> {
        self.dir.join("stop").try_exists().map_err(Into::into)
    }
    // Only the consumer that holds worker.lock can clear this flag at startup.
    // Legacy stops stored a bare true, which means drain to completion.
    pub(crate) fn checkpoint_requested(&self) -> Result<bool> {
        Ok(self.stopping()? && read::<Value>(&self.dir.join("stop"))?["checkpoint"] == true)
    }
    // A new consumer clears the worker stop flag. Keep an independent
    // generation so a slow discovery check cannot miss a stop/restart.
    fn stop_generation(&self) -> Result<u64> {
        let path = self.dir.join("stop-generation.json");
        if path.try_exists()? {
            read(&path)
        } else {
            Ok(0)
        }
    }
    // Probe the held lock itself. A PID or an old file is not a liveness signal.
    fn consumer_active(&self) -> Result<bool> {
        let file = match File::open(self.dir.join("worker.lock")) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err.into()),
        };
        match file.try_lock_shared() {
            Ok(()) => Ok(false),
            Err(std::fs::TryLockError::WouldBlock) => Ok(true),
            Err(std::fs::TryLockError::Error(err)) => Err(err.into()),
        }
    }
    fn get(&self, id: &str) -> Result<Entry> {
        validate_id(id)?;
        ensure!(
            self.path(id).symlink_metadata()?.is_dir()
                && self.receipt(id).symlink_metadata()?.is_file(),
            "invalid queue receipt"
        );
        let mut e: Entry = read(&self.receipt(id))?;
        ensure!(
            e.id == id && e.run == format!("q-{id}") && e.identity.version == 1,
            "invalid submission"
        );
        // Older consumers saved an uncertain receipt before projecting the
        // last route. Settlement updates the run and ledger only. Rebuild
        // the view in memory without rewriting receipts or reviving a job.
        if matches!(e.status, Status::Uncertain | Status::Abandoned)
            && let Ok(rec) = read::<Record>(&run_dir(self.state, &e.run)?.join("record.json"))
            && e.matches_record(&rec)
            && rec.status == "abandoned"
            && !Ledger::load(self.state)?.pending.contains_key(&e.run)
        {
            e.update_route(&rec);
            e.status = Status::Abandoned;
            e.reason = None;
        }
        Ok(e)
    }
    fn entries(
        &self,
        skip: &std::collections::BTreeSet<String>,
    ) -> Result<(Vec<Entry>, Vec<String>)> {
        let dir = self.dir.join("jobs");
        let mut entries = vec![];
        let mut unreadable = Vec::new();
        if dir.try_exists()? {
            for item in fs::read_dir(dir)? {
                let item = item?;
                let Ok(id) = item.file_name().into_string() else {
                    continue;
                };
                if skip.contains(&id) || validate_id(&id).is_err() {
                    continue;
                }
                // Never run a damaged submission or let it starve siblings.
                // Do not echo raw parser diagnostics in the queue feed.
                match self.get(&id) {
                    Ok(entry) => entries.push(entry),
                    Err(_) => unreadable.push(id),
                }
            }
        }
        entries.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then(a.submitted_ns.cmp(&b.submitted_ns))
                .then(a.id.cmp(&b.id))
        });
        unreadable.sort();
        Ok((entries, unreadable))
    }

    fn view(&self, e: &Entry, ledger: &Ledger, active: bool) -> Result<Value> {
        let mut view = serde_json::to_value(e)?;
        let pending = ledger.pending.get(&e.run);
        view["pending"] = json!(pending.is_some());
        if e.status == Status::Running || pending.is_some() {
            let dir = run_dir(self.state, &e.run)?;
            let record = read::<Record>(&dir.join("record.json"))
                .ok()
                .filter(|r| e.matches_record(r));
            if let Some(rec) = &record {
                let (writer, handoffs) = rec.route();
                view["writer"] = json!(writer);
                view["handoffs"] = json!(handoffs);
            }
            if let Some(hold) = pending {
                view["units"] = json!(hold.total_units);
                if !record.as_ref().is_some_and(|r| hold.confirmed(r)) {
                    if let Some(stage) = record.as_ref().and_then(Record::uncertain_stage) {
                        view["stage"] = json!(stage);
                    }
                    if !active {
                        view["status"] = json!("uncertain");
                        view["reason"] = json!("unconfirmed_dispatch");
                    }
                }
            } else if let Some(rec) = record {
                view["units"] = json!(rec.units);
            }
            if !active && view["status"] == "running" {
                view["status"] = json!("interrupted");
            }
        }
        Ok(view)
    }
    fn summary(&self) -> Result<Value> {
        let (entries, unreadable) = self.entries(&Default::default())?;
        let ledger = Ledger::load(self.state)?;
        let active = self.consumer_active()?;
        let mut counts = Map::<usize>::new();
        let mut jobs = Vec::new();
        let mut units = 0u64;
        for e in &entries {
            let view = self.view(e, &ledger, active)?;
            let key = view["status"].as_str().context("invalid receipt status")?;
            *counts.entry(key.into()).or_default() += 1;
            units = units
                .checked_add(view["units"].as_u64().context("invalid units")?)
                .context("unit overflow")?;
            jobs.push(view);
        }
        let mut report = json!({"version":1,"paused":self.paused()?,"consumer_active":active,"stopping":active && self.stopping()?,"counts":counts,
            "units":units,"jobs":jobs,"unreadable":unreadable});
        advance::inbox::summarize(self, &mut report)?;
        // The lock, not a leftover report from a previous process, establishes liveness.
        if active
            && let Ok(progress) = read::<discover::Active>(&self.dir.join("discovery-active.json"))
        {
            if let Some(row) = progress.discovery {
                report["discovery"] = json!(row);
            }
            if !progress.feeds.is_empty() {
                report["feeds"] = json!(progress.feeds);
            }
        }
        Ok(report)
    }
    fn duplicate(&self, id: &str, identity: &Identity, priority: u8) -> Result<Value> {
        let existing = self.get(id)?;
        ensure!(
            &existing.identity == identity && existing.priority == priority,
            "ID belongs to a different submission"
        );
        let mut v = serde_json::to_value(existing)?;
        v["duplicate"] = json!(true);
        v["accepted"] = json!(true);
        Ok(v)
    }

    fn add(&self, submission: Submission, pool: &Pool) -> Result<Value> {
        let Submission {
            mission,
            id,
            priority,
            expect_input,
            expect_pool,
            expect_definition,
        } = submission;
        validate_id(&id)?;
        ensure!(!discover::reserved(&id), "reserved discovery ID");
        let snapshot = Snapshot::capture(&mission, pool)?;
        let identity = &snapshot.identity;
        for (expected, actual) in [
            (expect_input, &identity.input_sha256),
            (expect_pool, &identity.pool_sha256),
            (expect_definition, &identity.definition_sha256),
        ] {
            ensure!(
                expected.as_ref().is_none_or(|e| e == actual),
                "submission changed after inspection"
            );
        }
        self.publish(id, priority, snapshot)
    }

    fn publish(&self, id: String, priority: u8, snapshot: Snapshot) -> Result<Value> {
        self.publish_if(id, priority, snapshot, None, None, || Ok(true))?
            .context("publication declined")
    }

    // The admission check and any grant publication run under the same
    // lock that serializes all producers and queue controls.
    fn publish_if(
        &self,
        id: String,
        priority: u8,
        snapshot: Snapshot,
        plan: Option<String>,
        grant: Option<&discover::Grant>,
        admit: impl FnOnce() -> Result<bool>,
    ) -> Result<Option<Value>> {
        validate_id(&id)?;
        let identity = snapshot.identity;
        if self.path(&id).try_exists()? {
            return self.duplicate(&id, &identity, priority).map(Some);
        }
        fs::create_dir_all(self.dir.join("jobs"))?;
        let stage = tempfile::tempdir_in(&self.dir)?;
        materialize(&stage.path().join("source"), &snapshot.files)?;
        let root = stage.path().join("source");
        // Flush the frozen inputs before publishing the receipt.
        for file in snapshot.files.keys() {
            let path = root.join(file);
            File::open(&path)?.sync_all()?;
            let mut parent = path.parent();
            while let Some(dir) = parent.filter(|p| p.starts_with(&root)) {
                File::open(dir)?.sync_all()?;
                parent = dir.parent();
            }
        }
        save(&stage.path().join("mission.json"), &snapshot.mission)?;
        // A concurrent producer can win publication while we stage.
        let _lock = self.edit()?;
        if self.path(&id).try_exists()? {
            return self.duplicate(&id, &identity, priority).map(Some);
        }
        let run = format!("q-{id}");
        ensure!(
            !run_dir(self.state, &run)?.try_exists()?
                && !Ledger::load(self.state)?.pending.contains_key(&run),
            "run ID already in use"
        );
        if !admit()? {
            return Ok(None);
        }
        if let Some(g) = grant {
            save(&stage.path().join("grant.json"), g)?;
        }
        let e = Entry {
            id: id.clone(),
            identity,
            grant_sha256: grant.map(hash).transpose()?,
            plan,
            priority,
            run,
            submitted_ns: SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_nanos()
                .try_into()?,
            updated_at: now(),
            status: Status::Queued,
            units: 0,
            action: None,
            writer: None,
            handoffs: 0,
            binding: None,
            reason: None,
            candidate_sha256: None,
            learned: false,
            evidence_recorded: false,
            recovery_recorded: None,
        };
        save(&stage.path().join("receipt.json"), &e)?;
        fs::rename(stage.path(), self.path(&id))?;
        File::open(self.dir.join("jobs"))?.sync_all()?;
        let mut result = serde_json::to_value(e)?;
        result["duplicate"] = json!(false);
        result["accepted"] = json!(true);
        Ok(Some(result))
    }
    fn check_verified(&self, e: &Entry) -> Result<()> {
        ensure!(e.status == Status::Verified, "expected verified job");
        let rec: Record = read(&run_dir(self.state, &e.run)?.join("record.json"))?;
        ensure!(
            rec.id == e.run
                && rec.status == "verified"
                && rec.units == e.units
                && e.binding.is_some()
                && rec.batch_sha256 == e.binding
                && rec.input_sha256 == e.identity.input_sha256
                && rec.pool_sha256 == e.identity.pool_sha256
                && e.candidate_sha256 == rec.candidate_sha256,
            "job receipt changed"
        );
        Ok(())
    }

    fn control(&self, id: &str, retry: bool) -> Result<Value> {
        let _lock = self.edit()?;
        let mut e = self.get(id)?;
        if retry {
            ensure!(
                e.status == Status::Held,
                "only held infrastructure failures are retryable"
            );
            ensure!(
                !Ledger::load(self.state)?.pending.contains_key(&e.run),
                "dispatch still reserved"
            );
            e.set(Status::Queued, None);
        } else {
            ensure!(
                matches!(e.status, Status::Queued | Status::Blocked) && e.binding.is_none(),
                "only unclaimed work can be cancelled"
            );
            e.set(Status::Cancelled, None);
        }
        save(&self.receipt(id), &e)?;
        Ok(serde_json::to_value(e)?)
    }
}

pub fn run(command: Command, state: &Path, pool_path: &Path) -> Result<Value> {
    let queue = Queue {
        state,
        dir: state.join("queue"),
    };
    match command {
        Command::Stop { checkpoint } => {
            let _edit = queue.edit()?;
            let active = queue.consumer_active()?;
            let generation = queue
                .stop_generation()?
                .checked_add(1)
                .context("stop count overflow")?;
            save(&queue.dir.join("stop-generation.json"), &generation)?;
            // A second stop can upgrade a drain but cannot revoke a checkpoint.
            let requested = active && (checkpoint || queue.checkpoint_requested()?);
            if active {
                save(&queue.dir.join("stop"), &json!({"checkpoint":requested}))?;
            }
            let mut result =
                json!({"version":1,"stop_requested":active,"discovery_generation":generation});
            if checkpoint || requested {
                result["checkpoint"] = json!(requested);
            }
            Ok(result)
        }
        Command::Pause | Command::Resume => {
            let pause = matches!(command, Command::Pause);
            let _lock = queue.edit()?;
            let flag = queue.dir.join("paused");
            if pause {
                save(&flag, &true)?;
            } else if flag.try_exists()? {
                fs::remove_file(flag)?;
                File::open(&queue.dir)?.sync_all()?;
            }
            Ok(json!({"version":1,"paused":pause}))
        }
        Command::Status { id: None } => queue.summary(),
        Command::Status { id: Some(id) } => {
            let active = queue.consumer_active()?;
            let mut view = queue.view(&queue.get(&id)?, &Ledger::load(state)?, active)?;
            view["consumer_active"] = json!(active);
            view["stopping"] = json!(active && queue.stopping()?);
            Ok(view)
        }
        Command::Cancel { id } => queue.control(&id, false),
        Command::CancelPlan { id } => advance::inbox::cancel(&queue, &id),
        Command::Retry { id } => queue.control(&id, true),
        Command::Patch { id, json } => {
            let e = queue.get(&id)?;
            queue.check_verified(&e)?;
            let mission = queue.path(&id).join("mission.json");
            if json {
                // Use the same locked reconstruction as Git export. A consuming
                // agent needs only the verified changes, never read-only inputs.
                let (before, mut edits) = patch::verified(state, &mission, &e.run)?;
                ensure!(
                    Some(hash(&edits)?) == e.candidate_sha256,
                    "job candidate changed"
                );
                edits.retain(|path, text| before.get(path) != Some(text));
                ensure!(!edits.is_empty(), "no change to export");
                return Ok(json!({
                    "version":1, "id":id, "input_sha256":e.identity.input_sha256,
                    "candidate_sha256":e.candidate_sha256, "edits":edits
                }));
            }
            patch::emit(state, &mission, &e.run)?;
            Ok(Value::Null)
        }
        cmd => {
            let pool: Pool = read(pool_path)?;
            pool.validate()?;
            match cmd {
                Command::Discover(options) => discover::run(&queue, &pool, pool_path, options),
                Command::Advance(options) => advance::run(&queue, &pool, pool_path, options),
                Command::Add(s) => queue.add(s, &pool),
                Command::Reconcile {
                    window,
                    apply_shared_history,
                } => queue.reconcile(&pool, pool_path, &window, apply_shared_history.as_deref()),
                Command::Inspect { mission } => Ok(serde_json::to_value(
                    Snapshot::capture(&mission, &pool)?.identity,
                )?),
                Command::Work(opts) => work::run(&queue, &pool, pool_path, &opts),
                _ => unreachable!(),
            }
        }
    }
}
