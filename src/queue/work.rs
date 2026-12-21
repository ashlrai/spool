//! A local scheduler. Active workers own their frozen inputs. Operations on
//! the queue lock are short, and the capacity ledger remains the final gate.
use super::*;
use crate::{
    Permissions,
    engine::{Choice, Engine},
    health, meter, outcomes,
};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

#[derive(clap::Args)]
pub struct Options {
    /// Number of concurrent repairs. The pool can impose a lower limit.
    #[arg(long,default_value_t=3,value_parser=clap::value_parser!(u8).range(1..=16))]
    jobs: u8,
    /// Accept arrivals and reconsider blocked work for this long, then drain in-flight jobs.
    #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u64).range(0..=604800))]
    for_seconds: u64,
    /// Refresh relevant meters on placement, after spending, at resets and once a minute.
    #[arg(long)]
    refresh: bool,
    /// Learn from completed jobs to break routing ties and, in all-in mode, rank solo retries.
    #[arg(long)]
    learn: bool,
    /// Run this trusted discovery profile alongside the whole queue.
    #[arg(long, requires = "campaign", value_name = "PROFILE")]
    discover: Option<PathBuf>,
    /// Persistent discovery budget ID. Reuse it when restarting a shift.
    #[arg(long, requires = "discover", value_name = "ID")]
    campaign: Option<String>,
    /// Delay between local checks in a timed shift. Defaults to 30 seconds.
    #[arg(long,requires="discover",value_parser=clap::value_parser!(u64).range(1..=3600))]
    interval_seconds: Option<u64>,
    #[command(flatten)]
    permissions: Permissions,
}

impl Options {
    fn binding(&self, e: &Entry) -> Result<String> {
        let p = &self.permissions;
        let grants: BTreeSet<_> = p.allow.iter().collect();
        hash(&(
            "queue-v1",
            &e.identity,
            &e.id,
            e.priority,
            p.all_in,
            p.live,
            grants,
            self.learn,
        ))
    }
}

struct Task {
    mission: Mission,
    files: Map<String>,
    verifier: Map<String>,
    entry: Entry,
    staged: Option<tempfile::TempDir>,
}

impl Task {
    fn load(queue: &Queue, entry: Entry) -> Result<Self> {
        let root = queue.path(&entry.id);
        let mission: Mission = read(&root.join("mission.json"))?;
        ensure!(mission.root == Path::new("source"), "changed frozen root");
        let files = mission.snapshot(&root)?;
        let verifier = mission.verifier(&root)?;
        ensure!(
            hash(&(&mission, &files, &verifier))? == entry.identity.input_sha256,
            "changed frozen input"
        );
        Ok(Self {
            mission,
            files,
            verifier,
            entry,
            staged: None,
        })
    }

    // Static candidates for meter selection and placement hints. Neither
    // operation probes a worker or grants permission to dispatch it.
    fn candidates<'a>(&self, pool: &'a Pool, permissions: &Permissions) -> Result<Vec<&'a Action>> {
        let m = &self.mission;
        let minimum = |role, writable| {
            serde_json::to_vec(&Request {
                version: 1,
                role,
                goal: &m.goal,
                files: &self.files,
                writable,
                briefs: &[],
                feedback: "",
            })
            .map(|bytes| bytes.len())
        };
        let writer = minimum("writer", &m.writable)?;
        let reader = minimum("reader", &[])?;
        let allowed = |key: &String, bytes| {
            let r = &pool.resources[key];
            r.input_limit() >= bytes
                && health::authorize(pool, permissions, key).is_ok()
                && (!permissions.live || r.probe)
                && (m.allow_resources.is_empty() || m.allow_resources.contains(key))
                && m.requires.iter().all(|need| r.capabilities.contains(need))
        };
        let mut actions = Vec::new();
        let budget = u64::from(m.budget);
        for (name, action) in &pool.actions {
            // A claimed job retains its original team. All-in can hand its
            // unfinished work to another authorized standalone writer.
            if self.entry.action.as_ref().is_some_and(|id| id != name)
                && !(permissions.all_in && action.readers.is_empty())
            {
                continue;
            }
            if action.units(pool) <= budget
                && allowed(&action.writer, writer)
                && action.readers.iter().all(|key| allowed(key, reader))
            {
                actions.push(action);
            }
        }
        Ok(actions)
    }

    fn meter_keys(&self, pool: &Pool, permissions: &Permissions) -> Result<BTreeSet<String>> {
        let left = u64::from(self.mission.budget).saturating_sub(self.entry.units);
        Ok(self
            .candidates(pool, permissions)?
            .into_iter()
            .flat_map(|a| a.readers.iter().chain([&a.writer]))
            .filter(|key| u64::from(pool.resources[*key].units) <= left)
            .cloned()
            .collect())
    }

    // If every remaining writer shares a single account, limit concurrent
    // resumes to its slot count. This hint only defers work. The engine still
    // chooses a writer and reserves it against the live ledger.
    fn resume_group(&self, pool: &Pool, opts: &Options, ledger: &Ledger) -> Result<Option<String>> {
        let keys = self.meter_keys(pool, &opts.permissions)?;
        let at = now();
        let mut group = None;
        for action in pool.actions.values() {
            let writer = &action.writer;
            let account = &pool.resources[writer].group;
            if !keys.contains(writer)
                || ledger.paused_until(account, at).is_some()
                || !ledger.can_recover(pool, &[writer], at)?
            {
                continue;
            }
            if group.is_some_and(|prior| prior != account) {
                return Ok(None);
            }
            group = Some(account);
        }
        Ok(group.cloned())
    }

    fn execute(self, state: &Path, pool: &Pool, options: &Options) -> Entry {
        let Self {
            mission,
            files,
            verifier,
            mut entry,
            staged: _,
        } = self;
        let engine = Engine {
            state,
            pool,
            permissions: &options.permissions,
            mission: &mission,
            files,
            verifier,
        };
        // Reconstruct the disposition from durable evidence even after a
        // verifier/transport error. Never turn a lost receipt into a retry.
        let completed = engine.execute_bound(&entry.run, None, entry.binding.as_deref());
        if reconcile(&mut entry, &engine, options, completed.is_ok()).is_err() {
            entry.set(Status::Held, Some("checkpoint_mismatch"));
        }
        entry
    }
}

fn reconcile(e: &mut Entry, engine: &Engine, options: &Options, ok: bool) -> Result<()> {
    let dir = run_dir(engine.state, &e.run)?;
    let ledger = Ledger::load(engine.state)?;
    let pending = ledger.pending.get(&e.run);
    let record = read::<Record>(&dir.join("record.json"));
    if let Some(r) = pending {
        e.units = r.total_units;
        if !record.as_ref().is_ok_and(|rec| r.confirmed(rec)) {
            e.set(Status::Uncertain, Some("unconfirmed_dispatch"));
            return Ok(());
        }
    }
    let rec = record?;
    ensure!(
        rec.id == e.run
            && rec.batch_sha256 == e.binding
            && e.binding.is_some()
            && rec.pool_sha256 == e.identity.pool_sha256
            && rec.input_sha256 == e.identity.input_sha256
            && Some(&rec.action) == e.action.as_ref()
            && rec.all_in() == options.permissions.all_in
            && rec.live == options.permissions.live,
        "checkpoint mismatch"
    );
    e.units = rec.units;
    let summary = rec.summary(&dir)?;
    e.writer = summary["writer"].as_str().map(str::to_owned);
    e.handoffs = summary["handoffs"].as_u64().unwrap_or_default();
    e.candidate_sha256 = rec.candidate_sha256.clone();
    let status = match rec.status.as_str() {
        "verified" => Status::Verified,
        "failed" => Status::Failed,
        "already_passing" => Status::AlreadyPassing,
        "uncertain" => Status::Uncertain,
        "abandoned" => Status::Abandoned,
        "paused" if ok => Status::Paused,
        _ => Status::Held,
    };
    let reason = match status {
        Status::Held => Some("execution_error"),
        Status::Paused => Some("waiting_for_capacity"),
        Status::Uncertain => Some("unconfirmed_dispatch"),
        _ => None,
    };
    e.set(status, reason);
    // A telemetry storage error cannot void a verified repair or cause replay.
    if options.learn && matches!(status, Status::Verified | Status::Failed) {
        match outcomes::record(engine.state, engine.pool, engine, &rec) {
            Ok(accepted) => e.evidence_recorded = accepted,
            Err(_) => e.reason = Some("history_write_failed".into()),
        }
        if options.permissions.all_in {
            match outcomes::recovery::record(engine, &rec) {
                Ok(true) => e.recovery_recorded = Some(true),
                Ok(false) => {}
                Err(_) => e.reason = Some("recovery_write_failed".into()),
            }
        }
    }
    Ok(())
}

impl Queue<'_> {
    fn replace(
        &self,
        old: &Entry,
        new: &Entry,
        admission: bool,
        staged: Option<&tempfile::TempDir>,
    ) -> Result<bool> {
        let _lock = self.edit()?;
        if admission && (self.paused()? || self.stopping()?) {
            return Ok(false);
        }
        let current = self.get(&old.id)?;
        if current.status != old.status
            || current.binding != old.binding
            || current.identity != old.identity
        {
            return Ok(false);
        }
        // Publish the first checkpoint before a job can become Running.
        // If interrupted between these two saves, only an untouched bound
        // plan can be adopted by another consumer in the same mode.
        if let Some(stage) = staged {
            let dir = run_dir(self.state, &old.run)?;
            ensure!(!dir.try_exists()?, "run directory already exists");
            fs::rename(stage.path(), &dir)?;
            File::open(dir.parent().unwrap())?.sync_all()?;
        }
        if current.status != new.status
            || current.reason != new.reason
            || admission
            || current.units != new.units
        {
            save(&self.receipt(&old.id), new)?;
        }
        Ok(true)
    }

    fn defer(&self, old: &Entry, status: Status, why: &str) -> Result<()> {
        let mut next = old.clone();
        next.set(status, Some(why));
        self.replace(old, &next, false, None)?;
        Ok(())
    }
}

struct Slot<'a> {
    entry: Entry,
    releases_at_start: usize,
    resume_group: Option<String>,
    handle: thread::ScopedJoinHandle<'a, Entry>,
}

fn reserve_projection(ledger: &mut Ledger, pool: &Pool, e: &Entry, at: u64) {
    let Some(action) = e.action.as_ref().and_then(|name| pool.actions.get(name)) else {
        return;
    };
    if ledger
        .pending
        .get(&e.run)
        .is_some_and(|p| p.role != "reader")
    {
        // A real writer reservation already accounts for this dispatch.
        return;
    }

    // Only the scheduler's private ledger is changed. Readers already in
    // flight have paid, but their writer still needs both a slot and quota.
    // Its stage can reuse a reader slot, so combine slots after staging.
    let reading = ledger.pending.remove(&e.run);
    let mut project = |keys: &[String]| {
        // An active job can be between stages. Don't leave partial debits
        // if capacity changed or a stage was already charged.
        let mut trial = ledger.clone();
        if trial.stage_at(pool, keys, at).is_ok() {
            *ledger = trial;
        }
    };
    project(std::slice::from_ref(&action.writer));
    let mut groups = if let Some(pending) = reading {
        pending.groups
    } else {
        if !action.readers.is_empty() {
            project(&action.readers);
        }
        action
            .readers
            .iter()
            .map(|k| pool.resources[k].group.clone())
            .collect()
    };
    let writer = &pool.resources[&action.writer].group;
    if !groups.contains(writer) {
        groups.push(writer.clone());
    }
    ledger.pending.insert(
        e.run.clone(),
        Reservation {
            groups,
            step: 0,
            role: "projection".into(),
            total_units: 0,
        },
    );
}

// Keep priority and FIFO admission order. When the head job has interchangeable
// solo writers, prefer the placement that leaves the next peer runnable. A
// later peer can break a remaining tie but cannot displace an earlier one.
fn preserve_capacity(
    queue: &Queue,
    engine: &Engine,
    entry: &Entry,
    peers: &[Entry],
    choice: &mut Choice,
    ledger: &Ledger,
    at: u64,
) -> Result<()> {
    const LIMIT: usize = 8;
    let pool = engine.pool;
    let selected = &pool.actions[&choice.action];
    if peers.is_empty()
        || !engine.permissions.all_in
        || choice.learning.is_some()
        || !selected.readers.is_empty()
    {
        return Ok(());
    }
    let billing = |a: &Action| &pool.groups[&pool.resources[&a.writer].group].billing;
    let tied = pool
        .actions
        .iter()
        .filter(|(id, a)| {
            !choice.excluded.contains_key(*id)
                && a.readers.is_empty()
                && a.writer != selected.writer
                && billing(a) == billing(selected)
                && a.units(pool) == selected.units(pool)
                && a.attempts(engine.mission) == selected.attempts(engine.mission)
                && ledger.usage.priority(pool, &a.writer, at) == choice.next_reset
        })
        .map(|(id, _)| id);
    let options: Vec<_> = std::iter::once(&choice.action)
        .chain(tied)
        .take(LIMIT)
        .collect();
    if options.len() == 1 {
        return Ok(());
    }
    let mut projections: Vec<_> = options
        .into_iter()
        .map(|id| {
            let mut claim = entry.clone();
            claim.action = Some(id.clone());
            let mut projection = ledger.clone();
            reserve_projection(&mut projection, pool, &claim, at);
            (id, projection)
        })
        .collect();
    for peer in peers.iter().take(LIMIT) {
        if peer.binding.is_some()
            || !matches!(peer.status, Status::Queued | Status::Blocked)
            || ledger.pending.contains_key(&peer.run)
            || !run_dir(queue.state, &peer.run).is_ok_and(|d| matches!(d.try_exists(), Ok(false)))
        {
            continue;
        }
        // Only consult verified snapshots and already available probe results.
        // Unknown alternatives could make an apparently scarce route plentiful.
        let Ok(task) = Task::load(queue, peer.clone()) else {
            continue;
        };
        let Ok(mut actions) = task.candidates(pool, engine.permissions) else {
            continue;
        };
        if actions.len() > LIMIT
            || (engine.permissions.live
                && actions
                    .iter()
                    .flat_map(|a| a.readers.iter().chain([&a.writer]))
                    .any(|id| !choice.observations.contains_key(id)))
        {
            continue;
        }
        actions.retain(|a| {
            health::require(
                &choice.observations,
                engine.permissions,
                a.readers.iter().chain([&a.writer]),
            )
            .is_ok()
        });
        let runnable = |projection: &Ledger| {
            actions.iter().any(|a| {
                let mut trial = projection.clone();
                trial.stage_at(pool, &a.readers, at).is_ok()
                    && trial
                        .stage_at(pool, std::slice::from_ref(&a.writer), at)
                        .is_ok()
            })
        };
        let (fit, blocked): (Vec<_>, Vec<_>) = projections
            .into_iter()
            .partition(|(_, ledger)| runnable(ledger));
        projections = if fit.is_empty() { blocked } else { fit };
        if projections.len() == 1 {
            break;
        }
    }
    let winner = projections[0].0;
    if winner != &choice.action {
        choice.policy = hash(&("queue-peer-v1", &choice.policy, &choice.action, winner))?;
        choice.action = winner.clone();
    }
    Ok(())
}

fn prepare(
    queue: &Queue,
    pool: &Pool,
    opts: &Options,
    e: &Entry,
    ledger: &Ledger,
    cache: &mut Map<health::Observation>,
    peers: &[Entry],
) -> Result<Option<Task>> {
    let binding = opts.binding(e)?;
    if e.binding.as_ref().is_some_and(|v| v != &binding) {
        return Ok(None);
    }
    let mut task = match Task::load(queue, e.clone()) {
        Ok(t) => t,
        Err(_) => {
            queue.defer(e, Status::Held, "input_changed")?;
            return Ok(None);
        }
    };
    if e.binding.is_none() {
        let dir = run_dir(queue.state, &e.run)?;
        if ledger.pending.contains_key(&e.run) {
            queue.defer(e, Status::Held, "run_conflict")?;
            return Ok(None);
        }
        if dir.try_exists()? {
            if let Ok(rec) = read::<Record>(&dir.join("record.json"))
                && rec.id == e.run
                && rec.batch_sha256.as_ref() == Some(&binding)
                && rec.input_sha256 == e.identity.input_sha256
                && rec.pool_sha256 == e.identity.pool_sha256
                && rec.status == "running"
                && rec.units == 0
                && rec.replies.is_empty()
                && rec.candidate_sha256.is_none()
                && rec.live == opts.permissions.live
                && rec.all_in() == opts.permissions.all_in
                && pool.actions.contains_key(&rec.action)
                && rec.events.len() == 1
                && rec.events[0]["event"] == "plan"
                && rec.events[0]["run"] == e.run
                && rec.events[0]["detail"]["action"] == rec.action
            {
                task.entry.learned = !rec.events[0]["detail"]["learning"].is_null();
                task.entry.action = Some(rec.action);
                task.entry.binding = Some(binding);
                task.entry.set(Status::Running, None);
                return Ok(Some(task));
            }
            queue.defer(e, Status::Held, "run_conflict")?;
            return Ok(None);
        }
        let engine = Engine {
            state: queue.state,
            pool,
            permissions: &opts.permissions,
            mission: &task.mission,
            files: std::mem::take(&mut task.files),
            verifier: std::mem::take(&mut task.verifier),
        };
        let at = now();
        let Ok(mut choice) = engine.choose_on(None, None, false, ledger, cache, at) else {
            queue.defer(e, Status::Blocked, "no_eligible_route")?;
            return Ok(None);
        };
        if opts.learn && engine.rank_queue_choice(&mut choice, ledger, at).is_err() {
            // Do not let damaged optional history starve unrelated jobs.
            queue.defer(e, Status::Held, "history_unavailable")?;
            return Ok(None);
        }
        preserve_capacity(queue, &engine, e, peers, &mut choice, ledger, at)?;
        choice.learn_retries = opts.learn
            && opts.permissions.all_in
            && pool.actions[&choice.action].readers.is_empty();
        task.entry.action = Some(choice.action.clone());
        task.entry.learned = choice.learning.is_some();
        fs::create_dir_all(dir.parent().unwrap())?;
        let stage = tempfile::tempdir_in(dir.parent().unwrap())?;
        let rec = engine.write_plan(stage.path(), &e.run, choice, Some(&binding))?;
        ensure!(
            rec.input_sha256 == e.identity.input_sha256
                && rec.pool_sha256 == e.identity.pool_sha256,
            "staged input changed"
        );
        task.entry.binding = Some(binding);
        task.staged = Some(stage);
        task.files = engine.files;
        task.verifier = engine.verifier;
    }
    task.entry.set(Status::Running, None);
    Ok(Some(task))
}

// Only clock transitions and durable capacity changes need a new probe.
// Each distinct blocked job otherwise gets a periodic opportunity to recover.
struct Wait {
    ledger: String,
    until: u64,
}

impl Wait {
    fn from_ledger(pool: &Pool, ledger: &Ledger, fingerprint: &str) -> Self {
        let at = now();
        let until = pool
            .windows
            .keys()
            .filter_map(|id| ledger.usage.window_deadline(pool, id, at, 0))
            .chain(ledger.cooldowns.values().copied())
            .filter(|&t| t > at)
            .min()
            .unwrap_or(u64::MAX)
            .min(at.saturating_add(30));
        Self {
            ledger: fingerprint.into(),
            until,
        }
    }
}

// Dropping the consumer (including on an early error) must also wake the
// discovery thread. A failed producer closes admissions while active jobs drain.
struct Cancel<'a>(&'a AtomicBool);
impl Drop for Cancel<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub(super) fn run(queue: &Queue, pool: &Pool, pool_path: &Path, opts: &Options) -> Result<Value> {
    fs::create_dir_all(&queue.dir)?;
    let consumer = {
        // Clear a past stop only after we hold exclusive ownership. A stop
        // concurrent with startup is ordered by the same admission lock.
        let _edit = queue.edit()?;
        let guard = lock(&queue.dir.join("worker.lock"))?;
        if queue.stopping()? {
            fs::remove_file(queue.dir.join("stop"))?;
        }
        let progress = queue.dir.join("discovery-active.json");
        if progress.try_exists()? {
            fs::remove_file(progress)?;
        }
        guard
    };
    let end = Instant::now() + Duration::from_secs(opts.for_seconds);
    let cancelled = AtomicBool::new(false);
    let producer = match (&opts.discover, &opts.campaign) {
        (Some(profile), Some(id)) => Some(discover::prepare(
            queue,
            pool,
            pool_path,
            discover::Options {
                profile: profile.clone(),
                id: id.clone(),
                plan: false,
                for_seconds: opts.for_seconds,
                interval_seconds: opts.interval_seconds.unwrap_or(30),
            },
            &cancelled,
            end,
        )?),
        _ => None,
    };
    let (report, discovery) = thread::scope(|scope| -> Result<_> {
        let mut scanned = None;
        // A one-shot drain must see the submissions from its one pass.
        // During a shift the verifier and scheduler must make progress independently.
        let background = match producer {
            Some(p) if opts.for_seconds == 0 => {
                scanned = Some(p.follow(true)?);
                None
            }
            Some(p) => Some(scope.spawn(|| {
                let outcome = p.follow(true);
                if outcome.is_err() {
                    cancelled.store(true, Ordering::Release);
                }
                outcome
            })),
            None => None,
        };
        let cancel = Cancel(&cancelled);
        let report = consume(queue, pool, pool_path, opts, end, &cancelled);
        drop(cancel);
        if let Some(handle) = background {
            scanned = Some(
                handle
                    .join()
                    .map_err(|_| anyhow::anyhow!("discovery panicked"))??,
            );
        }
        Ok((report?, scanned))
    })?;
    drop(consumer);
    let mut summary = queue.summary()?;
    summary["skipped"] = json!(report.skipped);
    summary["status"] = json!(if report.stopping { "stopped" } else { "idle" });
    summary["finished"] = json!(report.finished);
    if let Some(result) = discovery {
        summary["discovery"] = result;
    }
    Ok(summary)
}

struct Drain {
    skipped: Map<String>,
    stopping: bool,
    finished: usize,
}

fn consume(
    queue: &Queue,
    pool: &Pool,
    pool_path: &Path,
    opts: &Options,
    end: Instant,
    cancelled: &AtomicBool,
) -> Result<Drain> {
    let mut stopping = false;
    // Terminal IDs are immutable. Avoid reopening and decoding their
    // receipts twice a second throughout a long-running shift.
    let mut terminal = BTreeSet::new();
    let digest = hash(pool)?;
    let timed = opts.for_seconds != 0;
    let mut meters = meter::QueueMeters::default();
    let mut meter_keys = Map::new();
    let mut checked = Map::<Wait>::new();
    let mut paused = BTreeSet::new();
    // During a single drain, resume a contended handoff only after a
    // *different* job has actually spent units and released its claim.
    // Two capacity checks that both pause cannot wake one another.
    let mut releases = 0usize;
    let mut waiting_for_peer = BTreeSet::new();
    let mut skipped = Map::<String>::new();
    let mut next_scan = Instant::now();
    let mut final_rescan = false;
    let mut finished = 0usize;
    thread::scope(|scope| -> Result<()> {
        let mut active: Vec<Slot> = Vec::new();
        loop {
            for i in (0..active.len()).rev() {
                if active[i].handle.is_finished() {
                    let slot = active.swap_remove(i);
                    let receipt = slot
                        .handle
                        .join()
                        .map_err(|_| anyhow::anyhow!("job panicked"))?;
                    ensure!(
                        queue.replace(&slot.entry, &receipt, false, None)?,
                        "job changed during execution"
                    );
                    let peer_finished = releases > slot.releases_at_start;
                    if !timed
                        && receipt.status != Status::Uncertain
                        && receipt.units > slot.entry.units
                    {
                        releases += 1;
                        for id in std::mem::take(&mut waiting_for_peer) {
                            paused.remove(&id);
                        }
                    }
                    if receipt.status != Status::Paused {
                        finished += 1;
                    } else {
                        // Retain the pre-dispatch ledger fingerprint. A fresh
                        // reading may have arrived after admission was denied.
                        if timed || !peer_finished {
                            paused.insert(receipt.id.clone());
                            if !timed && !active.is_empty() {
                                waiting_for_peer.insert(receipt.id);
                            }
                        }
                    }
                    // A released slot can unblock an unstarted job. A paused
                    // peer needs a capacity change or its own clock deadline.
                    checked.retain(|id, _| paused.contains(id));
                    next_scan = Instant::now();
                }
            }
            if active.is_empty() {
                waiting_for_peer.clear();
            }
            stopping = stopping || cancelled.load(Ordering::Acquire) || queue.stopping()?;
            if stopping && active.is_empty() {
                break;
            }
            let mut started = false;
            if !stopping
                && Instant::now() >= next_scan
                && active.len() < usize::from(opts.jobs)
                && (!timed || Instant::now() < end)
                && !queue.paused()?
            {
                next_scan = Instant::now() + Duration::from_millis(500);
                // Skip incompatible work before any provider account is polled.
                let mut jobs = Vec::new();
                for e in queue.entries(&terminal)?.0 {
                    if !e.resumable() {
                        meter_keys.remove(&e.id);
                        if e.status != Status::Held {
                            terminal.insert(e.id.clone());
                            checked.remove(&e.id);
                            paused.remove(&e.id);
                        }
                        continue;
                    }
                    if (!timed && paused.contains(&e.id))
                        || active.iter().any(|a| a.entry.id == e.id)
                    {
                        continue;
                    }
                    if e.identity.pool_sha256 != digest {
                        skipped.insert(e.id, "pool_changed".into());
                    } else if let Some(binding) = &e.binding
                        && *binding != opts.binding(&e)?
                    {
                        skipped.insert(e.id, "requires_original_mode".into());
                    } else {
                        jobs.push(e);
                    }
                }
                if !jobs.is_empty() {
                    ensure!(
                        hash(&read::<Pool>(pool_path)?)? == digest,
                        "pool changed, restart the queue"
                    );
                    // Poll on admission. A slow collector needed only by later work
                    // must not consume the shift while an earlier local job waits.
                    // Keep projections out of the ledger used for meter decisions.
                    let refresh =
                        (opts.refresh || opts.permissions.all_in) && !pool.collectors.is_empty();
                    let mut seen = BTreeSet::new();
                    let mut observed = Ledger::load(queue.state)?;
                    let mut actual = hash(&observed)?;
                    let project = |observed: &Ledger, slots: &[Slot<'_>]| {
                        let mut ledger = observed.clone();
                        for slot in slots {
                            reserve_projection(&mut ledger, pool, &slot.entry, now());
                        }
                        ledger
                    };
                    let mut ledger = project(&observed, &active);
                    let mut cache = Map::new();
                    let interrupted = || -> Result<bool> {
                        Ok((timed && Instant::now() >= end)
                            || cancelled.load(Ordering::Acquire)
                            || queue.paused()?
                            || queue.stopping()?)
                    };
                    let mut jobs = jobs.into_iter();
                    while let Some(e) = jobs.next() {
                        if active.len() >= usize::from(opts.jobs) || interrupted()? {
                            break;
                        }
                        if refresh {
                            // Cache resource IDs only. prepare() revalidates the
                            // snapshot before claiming. Poll each route once per
                            // scan, even when many jobs share a blocked account.
                            let candidates = meter_keys.entry(e.id.clone()).or_insert_with(|| {
                                Task::load(queue, e.clone())
                                    .and_then(|task| task.meter_keys(pool, &opts.permissions))
                                    .unwrap_or_default()
                            });
                            let keys: BTreeSet<_> = candidates
                                .iter()
                                .filter(|key| seen.insert((*key).clone()))
                                .collect();
                            if !keys.is_empty() {
                                meters.refresh(pool, queue.state, &mut observed, &keys)?;
                                let fingerprint = hash(&observed)?;
                                if fingerprint != actual {
                                    actual = fingerprint;
                                    ledger = project(&observed, &active);
                                    cache.clear();
                                }
                                if interrupted()? {
                                    break;
                                }
                            }
                        }
                        if matches!(e.status, Status::Blocked | Status::Paused)
                            && checked
                                .get(&e.id)
                                .is_some_and(|wait| wait.ledger == actual && now() < wait.until)
                        {
                            continue;
                        }
                        let wait = Wait::from_ledger(pool, &ledger, &actual);
                        checked.insert(e.id.clone(), wait);
                        let peers = if active.len() + 1 < usize::from(opts.jobs) {
                            jobs.as_slice()
                        } else {
                            &[]
                        };
                        let Some(task) =
                            prepare(queue, pool, opts, &e, &ledger, &mut cache, peers)?
                        else {
                            continue;
                        };
                        let resume_group = if e.status == Status::Paused && opts.permissions.all_in
                        {
                            task.resume_group(pool, opts, &ledger).unwrap_or_default()
                        } else {
                            None
                        };
                        if let Some(group) = &resume_group
                            && active
                                .iter()
                                .filter(|slot| slot.resume_group.as_ref() == Some(group))
                                .count()
                                >= pool.groups[group].slots as usize
                        {
                            // Recheck after a peer exits even if its reservation
                            // never made it to disk, for example on probe failure.
                            checked.remove(&e.id);
                            continue;
                        }
                        if cancelled.load(Ordering::Acquire) || (timed && Instant::now() >= end) {
                            break;
                        }
                        ensure!(
                            hash(&read::<Pool>(pool_path)?)? == digest,
                            "pool changed, restart the queue"
                        );
                        if !queue.replace(&e, &task.entry, true, task.staged.as_ref())? {
                            continue;
                        }
                        meter_keys.remove(&e.id);
                        reserve_projection(&mut ledger, pool, &task.entry, now());
                        active.push(Slot {
                            entry: task.entry.clone(),
                            releases_at_start: releases,
                            resume_group,
                            handle: scope.spawn(move || task.execute(queue.state, pool, opts)),
                        });
                        started = true;
                    }
                    // A later poll can cross an earlier reset or commit a
                    // reading that wakes a blocked job. Reconsider once at
                    // drain exit, without sleeping for a future window or
                    // reviving a paused handoff without a peer release.
                    if !timed
                        && refresh
                        && active.is_empty()
                        && !final_rescan
                        && checked.iter().any(|(id, w)| {
                            !paused.contains(id) && (actual != w.ledger || now() >= w.until)
                        })
                        && !interrupted()?
                    {
                        final_rescan = true;
                        next_scan = Instant::now();
                        continue;
                    }
                }
            }
            if active.is_empty() && (!timed || Instant::now() >= end) {
                break;
            }
            if !started {
                thread::sleep(Duration::from_millis(75));
            }
        }
        Ok(())
    })?;
    Ok(Drain {
        skipped,
        stopping,
        finished,
    })
}
