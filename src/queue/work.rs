//! A local scheduler. Active workers own their frozen inputs. Operations on
//! the queue lock are short, and the capacity ledger remains the final gate.
mod along;
mod edited;
mod placement;
mod suits;

use super::{finishing::Finishing, *};
use crate::{
    Permissions,
    awake::Awake,
    compute, contribute,
    engine::{self, Choice, Desk, Engine, Running, Waits, workers},
    extra, factories,
    flow::places::{self, Places},
    health, inbox, meter,
    models::pick,
    outcomes,
    report::countdown,
    sign_ins,
    still::Looker,
    storage::{Keeper, NO_ROOM},
    teammates, upkeep,
};
use edited::Source;
pub(crate) use edited::app_allows;
use std::{
    cell::Cell,
    collections::{BTreeSet, VecDeque},
    io::IsTerminal,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Coordinator {
    Primary,
    Standby,
}

const WAITING: &str = "Waiting for the queue coordinator.";

#[derive(clap::Args)]
pub struct Options {
    /// How many jobs agents work on at once, by default as many as the pool has places. As
    /// many again can be checked meanwhile. With 1, each job waits for the end of the last.
    #[arg(long,value_parser=clap::value_parser!(u8).range(1..))]
    jobs: Option<u8>,
    /// Accept arrivals and reconsider blocked work for this long, then drain in-flight jobs.
    #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u64).range(0..=604800),overrides_with="for_seconds")]
    pub(super) for_seconds: u64,
    /// Go on without this terminal or the program that started it, and return once it works.
    #[arg(long)]
    pub(super) background: bool,
    /// Wait for exclusive ownership of a shared local queue, preferring the primary.
    #[arg(long, conflicts_with = "background")]
    coordinator: Option<Coordinator>,
    /// Return when it has ended, as without `--background`. It outlives this one all the same.
    #[arg(long, hide = true, requires = "background")]
    pub(super) wait: bool,
    /// Start nothing new after this long, even while jobs wait.
    #[arg(long, hide = true, value_name = "SECONDS", overrides_with = "at_most")]
    at_most: Option<u64>,
    /// What this shift had finished before it made a pause for an update. The
    /// older version says this to the newer one, so it has to stay.
    #[arg(
        long,
        hide = true,
        default_value_t = 0,
        overrides_with = "finished_before"
    )]
    finished_before: usize,
    /// How often somebody had stopped this queue when the shift began. A stop in
    /// its pause counts too. This has to stay as well.
    #[arg(long, hide = true, overrides_with = "stops_before")]
    stops_before: Option<u64>,
    /// For the app. It keeps in this file which version of the pool a person allowed, and
    /// the shift uses no other.
    #[arg(long, hide = true, value_name = "FILE")]
    allowed_pool: Option<PathBuf>,
    /// Refresh relevant meters on placement, after spending, at resets and once a minute.
    #[arg(long)]
    refresh: bool,
    /// Prefer agents that lately did this kind of job well and soon, wait for a busy one when it
    /// would still be first and, in all-in mode, give the best one what failed its check.
    #[arg(long)]
    learn: bool,
    /// Run this trusted discovery profile alongside the whole queue.
    #[arg(long, requires = "campaign", value_name = "PROFILE")]
    discover: Option<PathBuf>,
    /// Persistent discovery budget ID. Reuse it when restarting a shift.
    #[arg(long, requires = "discover", value_name = "ID")]
    campaign: Option<String>,
    /// Add a trusted discovery campaign. Repeat for up to eight total including --discover.
    #[arg(long, value_name = "ID=PROFILE", value_parser = parse_feed)]
    feed: Vec<(String, PathBuf)>,
    /// Delay between scans across all profiles. Defaults to 30 seconds.
    #[arg(long,value_parser=clap::value_parser!(u64).range(1..=3600))]
    interval_seconds: Option<u64>,
    #[command(flatten)]
    permissions: Permissions,
}

fn parse_feed(value: &str) -> Result<(String, PathBuf)> {
    let (id, path) = value.split_once('=').context("expected ID=PROFILE")?;
    validate_id(id)?;
    ensure!(!path.is_empty(), "missing feed profile");
    Ok((id.into(), path.into()))
}

impl Options {
    fn profiles(&self) -> Result<Vec<discover::Options>> {
        let mut ids = BTreeSet::new();
        let mut profiles = Vec::new();
        let original = self.campaign.as_ref().zip(self.discover.as_ref());
        for (id, profile) in original
            .into_iter()
            .chain(self.feed.iter().map(|(id, path)| (id, path)))
        {
            validate_id(id)?;
            ensure!(ids.insert(id), "duplicate discovery ID");
            ensure!(
                profiles.len() < 8,
                "expected at most eight discovery campaigns"
            );
            profiles.push(discover::Options {
                id: id.clone(),
                profile: discover::Source::Profile(profile.clone()),
                plan: false,
                for_seconds: self.for_seconds,
                interval_seconds: self.interval_seconds.unwrap_or(30),
            });
        }
        ensure!(
            !profiles.is_empty() || self.interval_seconds.is_none(),
            "--interval-seconds requires --feed or --discover"
        );
        Ok(profiles)
    }
}

/// What ties a job to the options that it began with. To learn from results gives an agent
/// no more rights, so a job goes on with it and without it.
pub(super) fn job_binding(e: &Entry, p: &Permissions, learn: bool) -> Result<String> {
    let mine = bound(e, mode(p, learn))?;
    if e.binding.as_ref().is_some_and(|first| *first != mine) {
        let other = bound(e, mode(p, !learn))?;
        if e.binding.as_ref() == Some(&other) {
            return Ok(other);
        }
    }
    Ok(mine)
}

/// What becomes of a job whose files are not as they were when it came. It waits, and `true`
/// says that only the other computer has what it needs.
pub(super) fn not_as_added(queue: &Queue, e: &Entry, error: &anyhow::Error) -> Result<bool> {
    if queue.came_from_elsewhere(&e.id) && lacks_a_file(queue, e) {
        // It can go on there, whether somebody had begun with it or not.
        let status = match e.binding {
            None => Status::Blocked,
            Some(_) => e.status,
        };
        queue.defer(e, status, OTHER, Some(only_there(&format!("{error:#}"))))?;
        return Ok(true);
    }
    let why = changed_files(queue, e).map(|said| {
        let what = match said.contains(MOVED) {
            true => "The folder of a file that its check reads is not there.",
            false => "A file that its check reads is not as it was.",
        };
        format!("{what} `spool queue describe {}` names it.", e.id)
    });
    queue.defer(e, Status::Held, "input_changed", why)?;
    Ok(false)
}

/// The permissions that a job began with, the way somebody types them. Its receipt has only
/// their hash, and there are few enough to try all.
pub(crate) fn began_with(e: &Entry) -> Option<Vec<String>> {
    const KINDS: [&str; 4] = ["api", "credit", "ssh", "subscription"];
    for some in 0..1 << KINDS.len() {
        let grants = (0..KINDS.len()).filter(|n| some >> n & 1 == 1);
        let grants: Vec<_> = grants.map(|n| KINDS[n].to_owned()).collect();
        for (all_in, live) in [(true, true), (true, false), (false, true), (false, false)] {
            let first = Permissions {
                all_in,
                live,
                allow: grants.clone(),
            };
            let same = job_binding(e, &first, false).ok();
            if e.binding.is_some() && e.binding == same {
                let flags = [(all_in, "--all-in"), (live, "--live")];
                let flags = flags
                    .into_iter()
                    .filter_map(|(on, flag)| on.then_some(flag));
                let mut words: Vec<_> = flags.map(String::from).collect();
                if !grants.is_empty() {
                    words.extend(["--allow".into(), grants.join(",")]);
                }
                return Some(words);
            }
        }
    }
    None
}

type Mode<'a> = (bool, bool, BTreeSet<&'a String>, bool);

fn bound(e: &Entry, (all_in, live, grants, learn): Mode) -> Result<String> {
    // The files say what it began with, and an older Spool does not know the names.
    let identity = Identity {
        after: None,
        ..e.identity.clone()
    };
    let binding = hash(&(
        "queue-v1", &identity, &e.id, e.priority, all_in, live, grants, learn,
    ))?;
    // Preserve the binding of non-discovery and pre-upgrade jobs.
    match &e.grant_sha256 {
        Some(grant) => hash(&("queue-grant-v1", binding, grant)),
        None => Ok(binding),
    }
}

fn mode(p: &Permissions, learn: bool) -> Mode<'_> {
    (p.all_in, p.live, p.allow.iter().collect(), learn)
}

struct Task {
    mission: Mission,
    files: Map<String>,
    verifier: Map<String>,
    entry: Entry,
    staged: Option<tempfile::TempDir>,
    /// It broke off before because a disk was full.
    again: bool,
}

impl Task {
    fn load(queue: &Queue, entry: Entry) -> Result<Self> {
        let root = queue.path(&entry.id);
        let mut mission: Mission = read(&root.join("mission.json"))?;
        ensure!(mission.root == Path::new("source"), "changed frozen root");
        let files = mission.snapshot(&root)?;
        let verifier = mission.verifier(&root)?;
        ensure!(
            hash(&(&mission, &files, &verifier))? == entry.identity.input_sha256,
            "changed frozen input"
        );
        discover::Grant::bound(queue, &entry, mission.budget)?;
        if let Some(expected) = &entry.identity.revision_sha256 {
            let revision = read(&root.join("revision.json"))?;
            ensure!(hash(&revision)? == *expected, "changed revision");
            mission.revision = Some(revision);
        }
        mission.piece_of = entry.piece_of().map(str::to_owned);
        mission.began = after::began(queue, &entry, &files);
        mission.source.at.clone_from(&entry.identity.origin);
        if let Some((dir, _)) = &mut mission.source.at
            && !dir.is_dir()
        {
            *dir = root;
        }
        if queue.closed().contains(&entry.run) {
            mission.source.close();
        }
        Ok(Self {
            mission,
            files,
            verifier,
            again: entry.reason.as_deref() == Some(NO_ROOM),
            entry,
            staged: None,
        })
    }

    // The mission limits who may write or review, whatever a saved plan says.
    fn permits(&self, pool: &Pool, action: &Action) -> bool {
        let mut keys = action.readers.iter().chain([&action.writer]);
        keys.all(|key| self.mission.permits(key, &pool.resources[key]))
    }

    // Static candidates for meters, placement hints and leftover plans. None
    // of these probes a worker or grants permission to dispatch it.
    fn candidates<'a>(&self, pool: &'a Pool, permissions: &Permissions) -> Result<Vec<&'a Action>> {
        let m = &self.mission;
        let sizes = InputSizes::minimum(m, &self.files)?;
        let allowed = |key: &String, bytes| {
            let r = &pool.resources[key];
            r.room(sizes.text) >= bytes
                && health::authorize(pool, permissions, key).is_ok()
                && (!permissions.live || r.probe)
                && (!pool.groups[&r.group].shared || m.shareable())
        };
        let mut actions = Vec::new();
        let budget = u64::from(m.budget);
        for (name, action) in &pool.actions {
            // Watch compatible writers for a claimed job. Only the engine
            // can establish that required reviews are complete.
            if let Some(id) = &self.entry.action
                && id != name
                && !(permissions.all_in
                    && pool
                        .actions
                        .get(id)
                        .is_some_and(|initial| action.accepts_reviews_from(initial)))
            {
                continue;
            }
            if action.units(pool) <= budget
                && self.permits(pool, action)
                && allowed(&action.writer, sizes.writer)
                && action.readers.iter().all(|key| allowed(key, sizes.reader))
            {
                actions.push(action);
            }
        }
        Ok(actions)
    }

    fn meter_keys(&self, pool: &Pool, permissions: &Permissions) -> Result<BTreeSet<String>> {
        let left = u64::from(self.mission.budget).saturating_sub(self.entry.counted());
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

    fn execute(self, queue: &Queue, pool: &Pool, options: &Options, limits: Map<u64>) -> Entry {
        let Self {
            mut mission,
            files,
            verifier,
            mut entry,
            staged: _,
            again,
        } = self;
        // The improvement loop puts what was measured in its own goals, and a
        // reviewer judges only the change.
        if !matches!(mission.family.split('-').next(), Some("improve" | "review")) {
            mission.last_time = crate::trace::last_time(queue.state, &entry.run, &mission, &files);
        }
        mission.limits = limits;
        let engine = Engine {
            state: queue.state,
            pool,
            permissions: &options.permissions,
            mission: &mission,
            files,
            verifier,
            plans: Default::default(),
        };
        // Reconstruct the disposition from durable evidence even after a
        // verifier/transport error. Never turn a lost receipt into a retry.
        let completed = engine.resume_queued(queue, &entry.run, entry.binding.as_deref());
        queue
            .reviewing
            .lock()
            .expect("review projections")
            .remove(&entry.run);
        if mission.source.closed() {
            queue.closed().insert(entry.run.clone());
        }
        if reconcile(&mut entry, &engine, options, completed.is_ok()).is_err() {
            entry.set(Status::Held, Some("checkpoint_mismatch"));
        }
        // What failed for want of room is tried once more when there is some. One that fills
        // the disk by itself would otherwise never end.
        if completed.is_err()
            && !again
            && entry.reason.as_deref() == Some("execution_error")
            && crate::storage::full(queue.state)
        {
            entry.set(Status::Paused, Some(NO_ROOM));
        }
        // Nobody can repair what they are not told. Who got the job says less now.
        if let (Err(error), Some("execution_error")) = (completed, entry.reason.as_deref()) {
            entry.why = Some(improve::line(&format!("{error:#}"), 600));
        }
        entry
    }
}

fn reconcile(e: &mut Entry, engine: &Engine, options: &Options, ok: bool) -> Result<()> {
    let dir = run_dir(engine.state, &e.run)?;
    let ledger = Ledger::load(engine.state)?;
    let pending = ledger.pending.get(&e.run);
    let record = read::<Record>(&dir.join("record.json"));
    let bound = record.as_ref().ok().filter(|rec| {
        e.matches_record(rec)
            && rec.all_in() == options.permissions.all_in
            && rec.live == options.permissions.live
    });
    if let Some(rec) = bound {
        e.update_route(rec);
    }
    if let Some(call) = pending {
        // Its agent may still work, also when the checkpoint is missing or
        // displaced.
        e.units = call.total_units;
        e.set(Status::Uncertain, Some("unconfirmed_dispatch"));
        return Ok(());
    }
    let rec = bound.context("checkpoint mismatch")?;
    e.units = rec.units;
    rec.check_candidate(&dir)?;
    e.candidate_sha256 = rec.candidate_sha256.clone();
    let checked = rec.events.iter().rfind(|event| event["event"] == "check");
    let old = checked.map(|check| check["detail"][crate::prove::old::KEY].clone());
    e.old_tests_that_fail = old
        .and_then(|old| serde_json::from_value(old).ok())
        .unwrap_or_default();
    let last = rec.events.last().filter(|event| event["event"] == "paused");
    let stopped = last.and_then(|event| event["detail"]["reason"].as_str());
    let stopped = stopped.unwrap_or_default();
    let status = match rec.status.as_str() {
        "verified" => Status::Verified,
        "failed" if engine.mission.background_answer() => Status::Unanswered,
        "failed" => Status::Failed,
        "already_passing" => Status::AlreadyPassing,
        "uncertain" => Status::Uncertain,
        "abandoned" => Status::Abandoned,
        "held" if ok => Status::Held,
        // It goes on when a person has answered its agent.
        "paused" if ok && stopped == "asked" => Status::Held,
        "paused" if ok => Status::Paused,
        _ => Status::Held,
    };
    let reason = match status {
        Status::Paused if stopped == NO_ROOM => Some(NO_ROOM),
        Status::Held if stopped == "asked" => Some("asked"),
        Status::Held if rec.status == "held" => Some("lost_calls"),
        Status::Held => Some("execution_error"),
        Status::Paused if stopped == "checkpoint_requested" => Some("checkpoint_requested"),
        Status::Paused if last.is_some_and(|e| e["detail"]["signed_out"] == true) => {
            Some("signed_out")
        }
        Status::Paused => Some(ROOM),
        Status::Uncertain => Some("unconfirmed_dispatch"),
        Status::Verified | Status::Failed | Status::Unanswered => revise::reason(rec),
        _ => None,
    };
    e.set(status, reason);
    if matches!(
        status,
        Status::Verified | Status::Failed | Status::Unanswered
    ) {
        // A result that cannot be kept neither voids a repair nor repeats it.
        // One whose check proves nothing says nothing about its agent either.
        if e.proves() {
            let _ = outcomes::keep(engine, &e.id, rec);
            let proof = || outcomes::proof(engine.pool, engine, rec);
            e.evidence_recorded = options.learn && proof().is_some();
        }
    }
    Ok(())
}

impl Queue<'_> {
    fn closed(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.closed.lock().expect("runs that are not public")
    }

    /// Save a receipt if the job is as it was. One whose folder is closed stays as it is, and
    /// the shift goes on with the others.
    pub(super) fn replace(
        &self,
        old: &Entry,
        new: &Entry,
        admission: Option<&Pool>,
        staged: Option<&tempfile::TempDir>,
    ) -> Result<bool> {
        let done = self.put(old, new, admission, staged);
        done.or_else(|error| match self.shut(&old.id) {
            true => Ok(false),
            false => Err(error),
        })
    }

    fn put(
        &self,
        old: &Entry,
        new: &Entry,
        admission: Option<&Pool>,
        staged: Option<&tempfile::TempDir>,
    ) -> Result<bool> {
        let _lock = self.edit()?;
        if admission.is_some() && (self.paused()? || self.stopping()? || self.holding()?) {
            return Ok(false);
        }
        let current = self.get(&old.id)?;
        if current.status != old.status
            || current.binding != old.binding
            || current.grant_sha256 != old.grant_sha256
            || current.identity != old.identity
        {
            return Ok(false);
        }
        if let Some(pool) = admission
            && !advance::inbox::claimable(self, &current, pool)?
        {
            return Ok(false);
        }
        // Publish the first checkpoint before a job can become Running.
        // If interrupted between these two saves, only an untouched bound
        // plan can be adopted by another consumer in the same mode.
        if let Some(stage) = staged {
            let dir = run_dir(self.state, &old.run)?;
            ensure!(!dir.try_exists()?, "run directory already exists");
            rename(stage.path(), &dir)?;
            sync_directory(dir.parent().unwrap())?;
        }
        if current.status != new.status
            || current.reason != new.reason
            || current.why != new.why
            || admission.is_some()
            || current.units != new.units
        {
            // Somebody can put it first at any moment, also after this round began.
            let new = Entry {
                first: current.first,
                ..new.clone()
            };
            self.save_receipt(&current, &new)?;
        }
        Ok(true)
    }

    pub(super) fn defer(
        &self,
        old: &Entry,
        status: Status,
        reason: &str,
        why: Option<String>,
    ) -> Result<Entry> {
        let mut next = old.clone();
        if next.status == status && next.reason.as_deref() == Some(reason) && next.why == why {
            return Ok(next);
        }
        if let Some(rec) = self.record(old) {
            next.update_route(&rec);
            next.units = rec.units;
        }
        next.set(status, Some(reason));
        next.why = why;
        self.replace(old, &next, None, None)?;
        Ok(next)
    }
}

struct Slot<'a> {
    entry: Entry,
    /// As it was before it began here, if it had not begun anywhere.
    before: Option<Entry>,
    family: String,
    way: Option<String>,
    releases_at_start: usize,
    resume_group: Option<String>,
    handle: thread::ScopedJoinHandle<'a, Entry>,
}

// Counted from the claim, so a job in its second try soon looks overdue.
fn running(slot: &Slot, history: &outcomes::History, ledger: &Ledger, at: u64) -> Option<Running> {
    Some(Running {
        groups: ledger.pending.get(&slot.entry.run)?.groups.clone(),
        past: at.saturating_sub(slot.entry.updated_at) * 1000,
        usual: history.usual(&slot.family, slot.way.as_ref()?, at),
    })
}

fn reserve_projection(queue: &Queue, ledger: &mut Ledger, pool: &Pool, e: &Entry, at: u64) {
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
    let reviewed = queue
        .reviewing
        .lock()
        .expect("review projections")
        .get(&e.run)
        .cloned();
    let projected = reviewed.as_ref().unwrap_or(&action.writer);
    let writer = &pool.resources[projected].group;
    let mut project = |keys: &[String]| {
        // An active job can be between stages. Don't leave partial debits
        // if capacity changed or a stage was already charged.
        let mut trial = ledger.clone();
        if trial.stage_at(pool, keys, at).is_ok() {
            *ledger = trial;
        }
    };
    project(std::slice::from_ref(projected));
    let mut groups = if let Some(pending) = reading {
        pending.groups
    } else if reviewed.is_some() {
        // The reviews joined. Their real charges already appear in the ledger.
        vec![]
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
    if queue.is_checked(&e.run) {
        // Another try may still come and is paid for. It takes the next place.
        return;
    }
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
            until: None,
            first: false,
        },
    );
}

fn prepare(
    queue: &Queue,
    pool: &Pool,
    opts: &Options,
    e: &Entry,
    ledger: &Ledger,
    cache: &mut Checks,
    peers: placement::Lookahead,
) -> Result<Option<Task>> {
    let binding = job_binding(e, &opts.permissions, opts.learn)?;
    if e.binding.as_ref().is_some_and(|v| v != &binding) {
        return Ok(None);
    }
    // A job that already has its team goes on where it was, once there is room.
    if e.binding.is_some()
        && let Some(action) = e.action.as_ref().and_then(|name| pool.actions.get(name))
        && let Some(host) = pool.resources[&action.writer].computer()
        && ledger.full.contains(host)
    {
        return Ok(None);
    }
    let mut task = match Task::load(queue, e.clone()) {
        Ok(t) => t,
        Err(error) => {
            if not_as_added(queue, e, &error)? {
                cache.left.insert(e.id.clone());
            }
            return Ok(None);
        }
    };
    if e.binding.is_none() {
        let job = (&task.mission, &task.files);
        if super::split::goes_on(queue, pool, &opts.permissions, e)?
            || super::split::unpaid(queue, pool, &opts.permissions, job, e)?
        {
            return Ok(None);
        }
        let dir = run_dir(queue.state, &e.run)?;
        if ledger.pending.contains_key(&e.run) {
            queue.defer(e, Status::Held, "run_conflict", None)?;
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
                && let Some(action) = pool.actions.get(&rec.action)
                && task
                    .candidates(pool, &opts.permissions)
                    .is_ok_and(|all| all.iter().any(|a| std::ptr::eq(*a, action)))
                && rec.events.len() == 1
                && rec.events[0]["event"] == "plan"
                && rec.events[0]["run"] == e.run
                && rec.events[0]["detail"]["action"] == rec.action
            {
                let plan = &rec.events[0]["detail"];
                task.entry.learned = !plan["learning"].is_null();
                task.entry.why = plan["why"].as_str().map(str::to_owned);
                task.entry.action = Some(rec.action);
                task.entry.binding = Some(binding);
                task.entry.set(Status::Running, None);
                return Ok(Some(task));
            }
            queue.defer(e, Status::Held, "run_conflict", None)?;
            return Ok(None);
        }
        let (at, family) = (now(), &task.mission.family);
        let open = pick::open(pool, ledger, at);
        let ordinary = e.ordinary() && e.units == 0 && e.identity.revises.is_none();
        let history = &cache.history;
        let picked = history.picked(pool, &open, ledger, family, (at, ordinary));
        let tried;
        let mut engine = Engine {
            state: queue.state,
            pool: &picked,
            permissions: &opts.permissions,
            mission: &task.mission,
            files: std::mem::take(&mut task.files),
            verifier: std::mem::take(&mut task.verifier),
            plans: Default::default(),
        };
        let mut choose =
            |ledger: &Ledger| engine.choose_on(None, None, false, ledger, &mut cache.live, at);
        let choice = choose(ledger);
        let busy = choice.as_ref().err().map(ToString::to_string);
        let Ok(mut choice) = choice else {
            let mut roomy = ledger.clone();
            roomy.pending.clear();
            roomy.sessions.clear();
            if let Err(nobody) = choose(&roomy) {
                roomy.full.clear();
                let may = |id: &String| !ledger.off.contains(id) && engine.allowed(id).is_ok();
                let mut teams = pool.actions.values();
                let mut again = None;
                let reason = if !ledger.full.is_empty() && choose(&roomy).is_ok() {
                    NO_ROOM
                } else if signed_out(&engine, ledger) {
                    "signed_out"
                } else if teams
                    .clone()
                    .any(|a| may(&a.writer) && a.readers.iter().all(may))
                    && let Some(end) = used_up(&nobody.to_string(), &engine, ledger, may, at)
                {
                    again = end.filter(|end| *end < crate::leftover::FAR);
                    ROOM
                } else if teams.any(|a| may(&a.writer) && a.readers.iter().all(may)) {
                    "no_eligible_route"
                } else {
                    // Time changes nothing about that, only a person.
                    NOBODY
                };
                let mut why = nobody.to_string();
                if reason == ROOM {
                    why += &match again {
                        Some(end) => format!(
                            "\nIt goes on once one of these limits starts over, on {} at the latest.",
                            crate::leftover::named(end, at)
                        ),
                        None => "\nIt goes on by itself once one of these gives something again. \
                                 `spool usage` says how they stand."
                            .into(),
                    };
                }
                if reason == "no_eligible_route"
                    && crate::engine::compact_input_size(&why).is_some()
                    && let Some(more) = super::split::too_poor(
                        pool,
                        &opts.permissions,
                        queue,
                        (&task.mission, &engine.files),
                        e,
                    )?
                {
                    why = format!("{why}\n{more}");
                }
                let blocked = queue.defer(e, Status::Blocked, reason, Some(why.clone()))?;
                if reason == "no_eligible_route" {
                    super::split::begin(
                        queue,
                        pool,
                        &opts.permissions,
                        (&task.mission, &engine.files, &blocked),
                        &why,
                    )?;
                }
            } else {
                // Nothing is wrong. It takes the next place that gets free.
                let mut next = e.clone();
                next.set(Status::Queued, None);
                // One that has a place and a plan that gives nothing now is not busy.
                let may = |id: &String| !ledger.off.contains(id) && engine.allowed(id).is_ok();
                let rows = busy.iter().flat_map(|busy| busy.lines());
                let rows = rows.filter(|row| used_up(row, &engine, ledger, may, at).is_some());
                let rows: String = rows.map(|row| format!("{}. ", row.trim())).collect();
                let everyone = if rows.is_empty() {
                    "Everyone"
                } else {
                    "Everyone else"
                };
                next.why = Some(format!("{rows}{everyone} {BUSY}"));
                queue.replace(e, &next, None, None)?;
            }
            let mut blocked = Blocked::new(&engine, ledger, at, at + 30);
            let away = |(id, seen): &(&String, &health::Observation)| {
                !seen.ready() && engine.allowed(id).is_ok()
            };
            let away = cache.live.iter().filter(away);
            blocked.away = away.map(|(id, _)| id.clone()).collect();
            cache.blocked.insert(e.id.clone(), blocked);
            return Ok(None);
        };
        let (history, desk) = (&cache.history, &mut cache.desk);
        let known = |pool| history.costs(&outcomes::ways(pool, ledger), family, at);
        choice.unproven = opts.learn && known(&picked).is_none_or(|costs| costs.unproven());
        // Nobody waits for a job without a priority, so it may try something new. A judge
        // has one: every verdict it gives counts as good, which says nothing about it.
        let open = if e.ordinary() { &open[..] } else { &[] };
        // What the improvement loop writes can wait for a slower agent as well.
        let unhurried = e.ordinary() && family.split('-').next() == Some("improve");
        let mut waits = None;
        if let Some((action, pool, why)) =
            history.untried(&engine, open, &choice.excluded, ledger, &e.id, at)
        {
            tried = pool;
            engine.pool = &tried;
            let best = known(&tried).map(|costs| engine.best(&costs));
            [choice.best, choice.second] = best.unwrap_or_default();
            choice.learning = Some(json!({"default_action":choice.action,"preferred":action}));
            choice.why = why;
            engine.update_choice(&mut choice, action, ledger, at);
        } else {
            let costs = known(&picked);
            if let Some(costs) = &costs {
                engine.rank_queue_choice(&mut choice, costs, unhurried, ledger, at)?;
                [choice.best, choice.second] = engine.best(costs);
            }
            let more = history.took_over((pool, &picked), &choice.action, ledger, family, at);
            choice.why += &more.unwrap_or_default();
            if let Some(costs) = &costs {
                // A place of a plan that stays empty is lost.
                let at_once = unhurried && engine.suits(&choice.action, costs);
                if !at_once {
                    waits = engine.worth_waiting(&choice, costs, ledger, at, desk)?;
                }
            }
            if waits.is_none() {
                waits = engine.stands_back(&choice, costs.as_ref(), ledger, at)?;
            }
            if let Some(other) = peers.before {
                choice.why += &format!(" It goes before {other}, which this agent does less well.");
            } else if waits.is_none()
                && let Some(costs) = costs.filter(|costs| !costs.unproven())
            {
                // Those that wait for something else cannot start instead.
                let ready = |next: &&Entry| {
                    let wait = cache.blocked.get(&next.id);
                    wait.is_none_or(|wait| wait.changed(pool, ledger, at))
                };
                let behind = peers.entries.iter().take(suits::LINE).filter(ready);
                let chosen = (&engine, &choice, &costs);
                let known = (history, pool, open, ledger);
                if (cache.suits).aside(queue, chosen, known, (e, behind), at) {
                    return Ok(None);
                }
            }
        }
        if let Some(waits) = waits {
            let mut next = e.clone();
            next.set(Status::Queued, None);
            next.why = Some(waits.why.clone());
            queue.replace(e, &next, None, None)?;
            *desk.waiting.entry(waits.group.clone()).or_default() += waits.work;
            let mut blocked = Blocked::new(&engine, ledger, at, waits.until);
            blocked.waits = Some(waits);
            cache.blocked.insert(e.id.clone(), blocked);
            return Ok(None);
        }
        peers.place(queue, &engine, &mut choice, ledger, at)?;
        if workers(&pool.actions[&choice.action]).any(|id| engine.may_get(id).is_err())
            && task.mission.source.closed()
        {
            queue.closed().insert(e.run.clone());
            return prepare(queue, pool, opts, e, ledger, cache, peers);
        }
        task.entry.action = Some(choice.action.clone());
        task.entry.learned = choice.learning.is_some();
        task.entry.why = Some(choice.why.clone());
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

/// For the folder of a project that has another name now, or lies elsewhere.
const MOVED: &str = "is not there. If it has another name now, give it the old one again, or cancel \
                     this job and add it again from where it is";

/// Which files of a check are no longer as they were when somebody added the job. The job
/// has one hash for all of them, so the time of the last change tells, and without that
/// it can be any of them. Only who asks for it by hand may read their names, and nobody for
/// a job of a team, which hears of its check from the same commands.
pub(super) fn changed_files(queue: &Queue, e: &Entry) -> Option<String> {
    if e.identity.team_sha256.is_some() {
        return None;
    }
    let mission: Mission = read(&queue.path(&e.id).join("mission.json")).ok()?;
    let added = SystemTime::UNIX_EPOCH + Duration::from_nanos(e.submitted_ns);
    let told = |path: &PathBuf| match path.metadata().and_then(|meta| meta.modified()) {
        Ok(at) if at > added => Some(format!("{} changed", path.display())),
        Ok(_) => None,
        Err(_) => {
            let above = path.ancestors().skip(1);
            let above = above.take_while(|folder| !folder.exists()).last();
            Some(match above {
                Some(folder) => format!("the folder {} {MOVED}", folder.display()),
                None => format!("{} is not there", path.display()),
            })
        }
    };
    let mut told: Vec<_> = mission.verify_files.iter().filter_map(told).collect();
    told.dedup();
    let all = mission
        .verify_files
        .iter()
        .map(|path| path.display().to_string());
    let all: Vec<_> = all.collect();
    match (told.is_empty(), all.is_empty()) {
        (false, _) => Some(format!("since this job was added, {}", told.join(", "))),
        (true, false) => Some(format!("one of these is not as it was: {}", all.join(", "))),
        (true, true) => None,
    }
}

/// Whether something that its check reads is not on this computer. What is here, and only not
/// as it was, is no reason to wait for the other one.
fn lacks_a_file(queue: &Queue, e: &Entry) -> bool {
    let job = queue.path(&e.id);
    let mission: Result<Mission> = read(&job.join("mission.json"));
    mission.map_or(true, |mission| {
        let mut files = mission.verify_files.iter();
        files.any(|path| !job.join(path).is_file())
    })
}

/// Whether one that may do it only waits until its plan gives something again, and by when
/// that is if a clock can tell. The others can have any reason, since that one is enough.
/// The `limit` of an account in the pool gives nothing again.
fn used_up(
    nobody: &str,
    engine: &Engine,
    ledger: &Ledger,
    may: impl Fn(&String) -> bool,
    at: u64,
) -> Option<Option<u64>> {
    let pool = engine.pool;
    let back = |key: &String| ledger.back_at(pool, key, at);
    // A tenth is kept until the longest of its limits starts over.
    let over = |key: &String| {
        let limits = pool.limits(&pool.resources[key]);
        limits
            .filter_map(|id| ledger.usage.left_and_end(pool, id, at).1)
            .max()
    };
    let rows = nobody
        .lines()
        .filter_map(|line| line.trim_start().split_once(": "));
    let ends = rows.filter_map(|(id, why)| {
        let team = pool.actions.get(id).filter(|a| may(&a.writer))?;
        if why.starts_with("quota exhausted in window ")
            || why.starts_with("group ") && why.contains(" paused until ")
            || why.contains(" rests until ")
            || why.ends_with(" stays for you")
        {
            Some(workers(team).filter_map(back).max())
        } else if why.starts_with("the last tenth of the plan of ") {
            Some(workers(team).filter_map(over).max())
        } else {
            // Only what else is done tells when these give something again.
            let waits = why.ends_with(" and now nothing would")
                || why.ends_with(" gave its share for today");
            waits.then_some(None)
        }
    });
    ends.reduce(|a, b| a.into_iter().chain(b).min())
}

/// Whether somebody who signs in again could get this job going.
fn signed_out(engine: &Engine, ledger: &Ledger) -> bool {
    let out = sign_ins::needed(engine.pool, ledger);
    let may = |id: &String| engine.allowed(id).is_ok() && !ledger.off.contains(id);
    let mut teams = engine.pool.actions.values();
    !out.is_empty()
        && teams.any(|team| workers(team).all(may) && workers(team).any(|id| out.contains(id)))
}

#[derive(Default)]
struct Checks {
    /// Jobs that only the other computer can do. This shift tries them no more.
    left: BTreeSet<String>,
    // Positive observations are shared only within one placement snapshot.
    live: Map<health::Observation>,
    blocked: Map<Blocked>,
    /// The accounts that gave their share for today, and those whose last tenth is kept.
    kept: (BTreeSet<String>, BTreeSet<String>),
    history: outcomes::History,
    desk: Desk,
    suits: suits::Suits,
}

impl Checks {
    /// Whoever nobody could take without a worker that this round sees ready again is
    /// looked at anew. Returns those that the round has already passed by.
    fn wake(&mut self, checked: &Map<Wait>, passed: &mut Vec<Entry>) -> Vec<Entry> {
        let back = |away: &BTreeSet<String>| health::back(away, &self.live);
        self.blocked.retain(|_, wait| !back(&wait.away));
        let paused = |e: &Entry| {
            let wait = checked.get(&e.id);
            e.status == Status::Paused && wait.is_some_and(|wait| !back(&wait.away))
        };
        let still = |e: &Entry| self.blocked.contains_key(&e.id) || paused(e);
        let (rest, woken) = std::mem::take(passed).into_iter().partition(still);
        *passed = rest;
        woken
    }
}

// For unclaimed work, only changes to a possible recipient can lift a block.
// Include projected debits and slots. An already-passing peer releases its
// slot without changing the durable ledger at all.
struct Blocked {
    /// Set when the job could start, but waits for a better agent.
    waits: Option<Waits>,
    /// Who may take it, but was signed out or out of reach when nobody could.
    away: BTreeSet<String>,
    until: u64,
    off: BTreeSet<String>,
    uses: crate::share::Choices,
    full: BTreeSet<String>,
    signed_out: sign_ins::AllEnded,
    groups: Map<(u64, usize, u32, Option<u64>)>,
    windows: Map<(bool, Option<u64>, Option<u64>)>,
}

impl Blocked {
    fn group(pool: &Pool, ledger: &Ledger, id: &str, at: u64) -> (u64, usize, u32, Option<u64>) {
        (
            ledger.spent.get(id).copied().unwrap_or_default(),
            // A hosted session can give back its place without changing spending.
            ledger.busy(pool, id),
            extra::places(ledger, pool, id, at),
            ledger.paused_until(id, at),
        )
    }

    fn window(pool: &Pool, ledger: &Ledger, id: &str, at: u64) -> (bool, Option<u64>, Option<u64>) {
        (
            ledger.unavailable.contains(id),
            ledger.usage.remaining(pool, id, at).ok(),
            ledger.usage.revision(id),
        )
    }

    fn new(engine: &Engine, ledger: &Ledger, at: u64, latest: u64) -> Self {
        let pool = engine.pool;
        let mut groups = Map::new();
        let mut windows = Map::new();
        let mut latest = latest;
        for (key, resource) in &pool.resources {
            if engine.allowed(key).is_err() {
                continue;
            }
            if let Some(rest) = crate::rests::until(ledger, key, at) {
                latest = latest.min(rest.until);
            }
            let id = &resource.group;
            groups
                .entry(id.clone())
                .or_insert_with(|| Self::group(pool, ledger, id, at));
            for window in pool.groups[id].windows.iter().chain(&resource.windows) {
                windows
                    .entry(window.clone())
                    .or_insert_with(|| Self::window(pool, ledger, window, at));
            }
        }
        let until = windows
            .keys()
            .filter_map(|id| ledger.usage.window_deadline(pool, id, at, 0))
            .chain(groups.keys().filter_map(|id| ledger.paused_until(id, at)))
            .chain(groups.keys().filter_map(|id| pool.groups[id].expires_at))
            .filter(|&end| end > at)
            .fold(latest, u64::min);
        Self {
            waits: None,
            away: BTreeSet::new(),
            until,
            off: ledger.off.clone(),
            uses: ledger.uses.clone(),
            full: ledger.full.clone(),
            signed_out: ledger.signed_out.clone(),
            groups,
            windows,
        }
    }

    fn changed(&self, pool: &Pool, ledger: &Ledger, at: u64) -> bool {
        at >= self.until
            || self.off != ledger.off
            || self.uses != ledger.uses
            || self.full != ledger.full
            || self.signed_out != ledger.signed_out
            || self
                .groups
                .iter()
                .any(|(id, old)| *old != Self::group(pool, ledger, id, at))
            || self
                .windows
                .iter()
                .any(|(id, old)| *old != Self::window(pool, ledger, id, at))
    }
}

// Paused handoffs use the pre-dispatch durable fingerprint. Their next
// eligible writer can differ from the original team after a quota stop.
struct Wait {
    ledger: String,
    until: u64,
    /// Who was signed out or out of reach when nobody could go on with it.
    away: BTreeSet<String>,
}

impl Wait {
    fn from_ledger(pool: &Pool, ledger: &Ledger, fingerprint: &str, at: u64) -> Self {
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
            away: BTreeSet::new(),
        }
    }
}

// Dropping the consumer (including on an early error) must also wake the
// discovery thread. A failed producer closes admissions while active jobs drain.
struct Signals<'a> {
    /// Those that look for work while this shift goes on.
    campaigns: Vec<String>,
    cancelled: AtomicBool,
    released: AtomicBool,
    /// An edit puts another one here.
    pool: Mutex<&'a Pool>,
    /// The lock of the queue, until a new shift may have it.
    consumer: Mutex<Option<File>>,
    /// How many threads look for work or answers beside the scheduler.
    looks: AtomicUsize,
}

impl Signals<'_> {
    /// Whether no other shift may have the queue yet.
    fn reigns(&self) -> bool {
        self.consumer.lock().expect("lock of the queue").is_some()
    }

    /// Count a thread for as long as it has this.
    fn looks(&self) -> Looks<'_> {
        self.looks.fetch_add(1, Ordering::AcqRel);
        Looks(&self.looks)
    }
}

struct Looks<'a>(&'a AtomicUsize);
impl Drop for Looks<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What goes on beside the work for as long as a shift has the same pool.
struct Beside {
    awake: Awake,
    disks: Keeper,
    _asks: Vec<mpsc::Sender<()>>,
}

impl Beside {
    fn new(queue: &Queue, pool: &Pool, opts: &Options) -> Self {
        let (p, state) = (&opts.permissions, queue.state);
        Self {
            awake: Awake::shift(pool, p, Some(queue.dir.join("awake.json"))),
            disks: Keeper::shift(pool, p, state, queue.dir.join("storage.json")),
            _asks: vec![
                sign_ins::follow(pool, p, state),
                teammates::follow(pool, state),
                contribute::follow(state),
            ],
        }
    }

    /// For a shift that only finishes its jobs. Its computers stay awake, and all else is up
    /// to the next one.
    fn quiet(pool: &Pool, opts: &Options) -> Self {
        Self {
            awake: Awake::shift(pool, &opts.permissions, None),
            disks: Keeper::default(),
            _asks: vec![],
        }
    }
}

struct Cancel<'a>(&'a AtomicBool);
impl Drop for Cancel<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub(super) fn run(queue: &Queue, pool: &Pool, pool_path: &Path, opts: &Options) -> Result<Value> {
    let stopped = || Ok(json!({"version":1,"status":"stopped","finished":opts.finished_before}));
    let profiles = opts.profiles()?;
    fs::create_dir_all(&queue.dir)?;
    let primary = queue.dir.join("primary.lock");
    let preference = if opts.coordinator == Some(Coordinator::Primary) {
        Some(claim_primary(
            queue,
            &primary,
            &opts.permissions,
            opts.learn,
        )?)
    } else {
        None
    };
    let generation = preference.as_ref().map(|(_, generation)| *generation);
    let source = opts
        .coordinator
        .is_none()
        .then(|| Source::new(pool_path, opts, pool))
        .transpose()?;
    let (consumer, stops) = {
        let Some((_edit, guard)) = admit(queue, opts.coordinator, &primary, generation)? else {
            return stopped();
        };
        crate::again::belongs(queue.state);
        queue.init_active()?;
        queue.forget_dead_shifts();
        upkeep::older::forget(queue.state);
        if queue.stopping()? {
            fs::remove_file(queue.dir.join("stop"))?;
        }
        let stops = queue.stop_generation()?;
        if opts.stops_before.is_some_and(|before| before != stops) {
            queue.drain(false, false)?;
        }
        let progress = queue.dir.join("discovery-active.json");
        if progress.try_exists()? {
            fs::remove_file(progress)?;
        }
        (guard, stops)
    };
    let (source, refreshed) = if let Some(source) = source {
        (source, None)
    } else {
        let (source, current) = Source::refresh(pool_path, opts)?;
        let _edit = queue.edit()?;
        if queue.stop_generation()? != stops || queue.stopping()? {
            return stopped();
        }
        (source, Some(current))
    };
    let pool = refreshed.as_ref().unwrap_or(pool);
    // Whoever runs a newer Spool beside this one can write what it wants.
    let speaks = queue.dir.join("worker.json");
    save(&speaks, &json!({"version":env!("CARGO_PKG_VERSION")}))?;
    crate::store::patient(queue.state, opts.for_seconds);
    // One look at calls whose shift is gone, so a place elsewhere can come back.
    change(queue.state, |_| Ok(()))?;
    let (seconds, most) = (opts.for_seconds, opts.at_most);
    let kept = (queue.state, pool);
    crate::again::begin(kept, crate::again::SHIFT, seconds, most, stops);
    factories::remember(pool_path, pool);
    if opts.for_seconds != 0 && std::io::stderr().is_terminal() {
        eprintln!(
            "Taking jobs for {}. In another terminal, spool queue status shows them\n\
             and spool queue stop ends this after those that run.",
            countdown(opts.for_seconds)
        );
    }
    let beside = Beside::new(queue, pool, opts);
    // Each has its budget for the workers and limits it began with.
    let campaigns = profiles.iter().filter(|_| opts.for_seconds != 0);
    let signals = &Signals {
        campaigns: campaigns.map(|p| p.id.clone()).collect(),
        cancelled: AtomicBool::new(false),
        released: AtomicBool::new(false),
        pool: Mutex::new(pool),
        consumer: Mutex::new(Some(consumer)),
        looks: AtomicUsize::new(0),
    };
    let began = Instant::now();
    let end = began + Duration::from_secs(opts.for_seconds);
    let feeds = discover::prepare(queue, pool, pool_path, profiles, &signals.cancelled, end)?;
    let (report, mut results) = thread::scope(|scope| -> Result<_> {
        // A one-shot drain sees one full pass before admitting any work.
        // During a shift the verifier and scheduler make progress independently.
        let scan =
            move || discover::follow(feeds, &signals.released, true, opts.campaign.as_deref());
        let mut scanned = Map::new();
        let background = if opts.for_seconds == 0 {
            scanned = scan()?;
            None
        } else if opts.discover.is_some() || !opts.feed.is_empty() {
            let looks = signals.looks();
            Some(crate::transport::beside(scope, move || {
                let _looks = looks;
                let outcome = scan();
                if outcome.is_err() {
                    signals.cancelled.store(true, Ordering::Release);
                }
                outcome
            }))
        } else {
            None
        };
        inbox::begin(queue.state, opts.permissions.all_in)?;
        if opts.for_seconds == 0 {
            // What it needs a person for stays in the list.
            let _ = inbox::by_itself(pool, queue.state, pool_path);
        } else {
            let looks = signals.looks();
            crate::transport::beside(scope, move || {
                let _looks = looks;
                inbox::follow(&signals.pool, queue.state, pool_path, &signals.cancelled);
            });
        }
        let cancel = Cancel(&signals.cancelled);
        let report = consume(queue, source, opts, end, signals, beside);
        if opts.for_seconds == 0 && signals.reigns() {
            // Questions asked in this pass are answered before the command returns.
            // Held jobs stay as consume left them; the next pass retries those.
            let _ = inbox::answer_asks_now(pool, queue.state, pool_path);
        }
        drop(cancel);
        if let Some(handle) = background {
            scanned = handle
                .join()
                .map_err(|_| anyhow::anyhow!("discovery panicked"))??;
        }
        Ok((report?, scanned))
    })?;
    let goes_on = report.pause && Instant::now() < end;
    // After a hand-over the file is the next shift's.
    if let Some(consumer) = signals.consumer.lock().expect("lock of the queue").take() {
        crate::again::lets_go(goes_on);
        let _ = fs::remove_file(speaks);
        drop(consumer);
    }
    let mut summary = queue.summary(false, pool_path)?;
    summary["skipped"] = json!(report.skipped);
    if report.skipped.values().any(|why| why == "pool_changed") {
        summary["note"] = json!(OTHER_POOL);
    }
    let stopped = report.stopping && !report.pause;
    summary["status"] = json!(if stopped { "stopped" } else { "idle" });
    let finished = opts.finished_before + report.finished;
    summary["finished"] = json!(finished);
    let left = |all: u64| all.saturating_sub(began.elapsed().as_secs()).to_string();
    if goes_on {
        // The last one of each counts, so these go behind what was typed.
        let mut rest = vec!["--for-seconds".to_owned(), left(opts.for_seconds)];
        rest.extend(["--finished-before".into(), finished.to_string()]);
        rest.extend(["--stops-before".into(), stops.to_string()]);
        if let Some(most) = opts.at_most {
            rest.extend(["--at-most".into(), left(most)]);
        }
        summary["goes_on"] = json!(rest);
    }
    if let Some(id) = &opts.campaign {
        summary["discovery"] = results.remove(id).context("missing discovery result")?;
    }
    if !results.is_empty() {
        summary["feeds"] = json!(results);
    }
    Ok(summary)
}

fn claim_primary(
    queue: &Queue,
    primary: &Path,
    permissions: &Permissions,
    learn: bool,
) -> Result<(File, u64)> {
    let _edit = queue.edit()?;
    let preference = lock(primary)?;
    // The visible claim and its stop generation belong to the same edit.
    let generation = queue.stop_generation()?;
    save(
        &queue.dir.join("primary-mode.json"),
        &mode(permissions, learn),
    )?;
    Ok((preference, generation))
}

fn admit(
    queue: &Queue,
    coordinator: Option<Coordinator>,
    primary: &Path,
    mut generation: Option<u64>,
) -> Result<Option<(File, File)>> {
    let worker = queue.dir.join("worker.lock");
    // Clearing a past stop and taking ownership are ordered with queue stop.
    if coordinator.is_none() {
        let edit = queue.edit()?;
        queue.forget_dead_shifts();
        queue.known_finishing()?;
        // Another one that starts at this moment ends the same way.
        let own = lock(&worker).context(
            "a shift works on this queue already. See it with `spool queue status`, and end it \
             with `spool queue stop`",
        )?;
        return Ok(Some((edit, own)));
    }
    let mut waiting = false;
    loop {
        {
            let edit = queue.edit()?;
            let current = queue.stop_generation()?;
            if ENDED.load(Ordering::Acquire) > 0 || generation.is_some_and(|at| at != current) {
                return Ok(None);
            }
            queue.forget_dead_shifts();
            if (coordinator != Some(Coordinator::Standby) || !held(primary))
                && queue.finishing().is_empty()
            {
                let file = lock_file(&worker)?;
                match file.try_lock() {
                    Ok(()) => return Ok(Some((edit, file))),
                    Err(fs::TryLockError::WouldBlock) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            if !waiting {
                eprintln!("{WAITING}");
                waiting = true;
            }
            generation = Some(current);
        }
        thread::sleep(Duration::from_millis(75));
    }
}

fn can_launch_producers(elsewhere: &finishing::Inventory, running: usize) -> bool {
    elsewhere.is_known() && running < MAX_PRODUCERS
}

/// Why a job waits for the other computer.
fn only_there(error: &str) -> String {
    improve::line(
        &format!(
            "What it needs is only on the other computer. If that one is gone for good, say \
             spool cloud standby --off. {error}"
        ),
        600,
    )
}

/// A job from the other computer whose check does not even start here waits for that one as it
/// was. Nothing was spent on it, and what began here must not be in its way there.
fn leave(queue: &Queue, before: Option<Entry>, ended: &Entry) -> Option<Entry> {
    let mut before = before?;
    let broke = ended.status == Status::Held && ended.reason.as_deref() == Some("execution_error");
    if !broke || ended.units > 0 || !queue.came_from_elsewhere(&ended.id) {
        return None;
    }
    fs::remove_dir_all(run_dir(queue.state, &ended.run).ok()?).ok()?;
    before.set(Status::Blocked, Some(OTHER));
    before.why = Some(only_there(ended.why.as_deref().unwrap_or_default()));
    Some(before)
}

struct Drain {
    skipped: Map<String>,
    stopping: bool,
    /// Ends only to let an update in.
    pause: bool,
    finished: usize,
}

const MAX_PRODUCERS: usize = 4;
const NOBODY: &str = "no_agent_allowed";
/// It waits for the other computer that shares this queue.
const OTHER: &str = "other_computer";
/// Only a plan that is used up is in the way, before a call or in the middle of the work.
const ROOM: &str = "waiting_for_capacity";
const OTHER_POOL: &str = "Some plans, finds or team messages are skipped, because they were approved \
                          for the pool\nas it was. Approve them again, or undo the edit.";
const POOL_CHANGED: &str = "Undo that and start it again, or give it a new ID and budget. Its jobs \
                            stay";

#[derive(PartialEq, Eq)]
struct PoolStamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl PoolStamp {
    fn read(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            len: meta.len(),
            modified: meta.modified().ok()?,
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
        })
    }
}

/// What is true of the agents only as long as a shift works.
pub(super) const BUSY: &str = "who may do it is busy.";

/// How many agents could take a job now and have none.
fn idle(pool: &Pool, ledger: &Ledger) -> u32 {
    let at = now();
    let occupancy = ledger.occupancy(true);
    let mut working = std::collections::BTreeMap::new();
    for group in ledger.pending.values().flat_map(|call| &call.groups) {
        *working.entry(group).or_insert(0u32) += 1;
    }
    let mut counted = BTreeSet::new();
    let mut free = 0;
    for (id, resource) in &pool.resources {
        let group = &resource.group;
        if !resource.disabled
            && !counted.contains(group)
            && Staging::default()
                .stage(ledger, pool, std::slice::from_ref(id), at, &occupancy)
                .is_ok()
        {
            counted.insert(group);
            let working = working.get(group).copied().unwrap_or(0);
            free += extra::places(ledger, pool, group, at).saturating_sub(working);
        }
    }
    free
}

// Wake the scheduler on success, early return and unwind. Never block a
// child during scope teardown. Joining the handle still determines the result.
struct Completion<'a>(&'a mpsc::SyncSender<thread::ThreadId>);

impl Drop for Completion<'_> {
    fn drop(&mut self) {
        let _ = self.0.try_send(thread::current().id());
    }
}

/// What each place of an account does at this moment, and why it does nothing. The
/// jobs under way come with whether no other may begin beside them. So many open
/// `issues` could be work too.
fn look(
    queue: &Queue,
    pool: &Pool,
    opts: &Options,
    (active, full, over): (&[Slot], bool, Option<&'static str>),
    cache: &Checks,
    disks: &Keeper,
    issues: usize,
) -> Result<Vec<(String, &'static str, u64)>> {
    let mut ledger = Ledger::load(queue.state)?;
    for slot in active {
        reserve_projection(queue, &mut ledger, pool, &slot.entry, now());
    }
    ledger.full = disks.full();
    (ledger.given, ledger.last) = cache.kept.clone();
    let mut waiting = queue.active_entries()?;
    waiting.retain(|e| {
        matches!(e.status, Status::Queued | Status::Blocked | Status::Paused)
            && !e.behind()
            && !active.iter().any(|slot| slot.entry.id == e.id)
    });
    let waiting = waiting.iter().map(|e| {
        let blocked = cache.blocked.get(&e.id);
        // One that already has its team goes on there.
        let team = e.binding.as_ref().and(e.action.as_ref());
        let own =
            team.and_then(|id| Some(&pool.resources.get(&pool.actions.get(id)?.writer)?.group));
        places::Waiting {
            groups: match own {
                Some(group) => Some(vec![group.clone()]),
                None => blocked.map(|b| b.groups.keys().cloned().collect()),
            },
            on_purpose: blocked.and_then(|b| b.waits.as_ref()).map(|w| w.idle),
        }
    });
    let used = pool.actions.values().flat_map(workers);
    let used = used.filter(|id| health::authorize(pool, &opts.permissions, id).is_ok());
    let used: BTreeSet<_> = used.collect();
    let answers = |id: &String| cache.live.get(id).is_none_or(health::Observation::ready);
    let group = |id: &String| &pool.resources[id].group;
    let accounts: BTreeSet<_> = used.iter().map(|id| group(id)).collect();
    // A call can also belong to a run that somebody started by hand.
    let here = |run: &&String| {
        let works = || run_dir(queue.state, run).is_ok_and(|dir| crate::activity::alive(&dir));
        active.iter().any(|slot| slot.entry.run == **run) || works()
    };
    let speaking: BTreeSet<_> = used
        .iter()
        .filter(|id| answers(id))
        .map(|id| group(id))
        .collect();
    Ok(places::now_do(places::Look {
        pool,
        ledger: &ledger,
        silent: &accounts - &speaking,
        accounts,
        running: ledger.pending.keys().filter(here).collect(),
        waiting: waiting.collect(),
        issues,
        paused: queue.paused()?,
        over,
        full,
    }))
}

fn names<'a>(active: &'a [Slot]) -> BTreeSet<&'a str> {
    active.iter().map(|slot| slot.entry.id.as_str()).collect()
}

fn take_tools(state: &Path) -> Result<Option<File>> {
    match upkeep::existing_lease(state)? {
        Some(file) => Ok(Some(file)),
        // The first shift on a pool makes the lock, as a call would.
        None => Ok(Some(upkeep::using_tools(state)?)),
    }
}

/// The program that this shift goes on with while the next one works already. Without it, or
/// if a pass needs a moment of rest that somebody allowed, all wait for the calls that run.
fn step_aside(
    queue: &Queue,
    pool: &Pool,
    program: Option<&upkeep::older::Program>,
) -> Result<upkeep::older::Kept> {
    ensure!(cfg!(unix), "no program is replaced while it runs");
    ensure!(!upkeep::due(queue.state, pool), "a pass is due");
    let program = program.context("nobody knows this program")?;
    let kept = {
        let _edit = queue.edit()?;
        program.keep(queue.state)?
    };
    kept.begin()?;
    Ok(kept)
}

/// Whether the program of this worker is here now.
fn finds(worker: &Resource) -> bool {
    let program = worker.command.first().filter(|_| worker.host.is_none());
    program.is_some_and(|name| match name.contains(['/', '\\']) {
        true => Path::new(name).exists(),
        false => crate::transport::program(name).is_some(),
    })
}

fn consume(
    queue: &Queue,
    mut source: Source,
    opts: &Options,
    end: Instant,
    signals: &Signals,
    mut beside: Beside,
) -> Result<Drain> {
    let cancelled = &signals.cancelled;
    let pool_path = source.path;
    let mut pool = *signals.pool.lock().expect("pool of the shift");
    let (began, began_at) = (Instant::now(), now());
    let (mut stopping, mut pause) = (false, false);
    let primary = queue.dir.join("primary.lock");
    let mode_path = queue.dir.join("primary-mode.json");
    let own_mode = serde_json::to_value(mode(&opts.permissions, opts.learn))?;
    let standby = opts.coordinator == Some(Coordinator::Standby);
    let matching_primary =
        || -> Result<bool> { Ok(held(&primary) && read::<Value>(&mode_path)? == own_mode) };
    let yields = || -> Result<bool> {
        if !standby || !held(&primary) {
            return Ok(false);
        }
        let _edit = queue.edit()?;
        matching_primary()
    };
    let handback = || -> Result<bool> {
        if !standby || (!held(&primary) && !queue.stop_says("handback")?) {
            return Ok(false);
        }
        let _edit = queue.edit()?;
        let requested = matching_primary()?;
        let stop = queue.dir.join("stop");
        if queue.stop_says("handback")? {
            if !requested {
                fs::remove_file(stop)?;
            }
            return Ok(requested);
        }
        if requested && !queue.stopping()? {
            save(&stop, &json!({"checkpoint":true,"handback":true}))?;
            return Ok(true);
        }
        Ok(false)
    };
    // Set once a new shift may have the queue.
    let mut finishing: Option<Finishing> = None;
    let mut handover_failed = false;
    // When a job whose calls broke off last went on without an answer of any agent.
    let mut tried = None;
    // Set once the next round, or a version that the loop built, need not wait for the calls
    // that run. This shift then only ends those.
    let mut aside = None;
    let mut stays = false;
    // Held together with other shifts, and let go while new jobs wait for an update. The jobs
    // of this shift have no lease of their own.
    let mut tools = take_tools(queue.state)?;
    let program = upkeep::older::Program::here();
    queue.clear_halves();
    let mut digest = hash(pool)?;
    let timed = opts.for_seconds != 0;
    let watching = timed && (opts.discover.is_some() || !opts.feed.is_empty());
    let mut meters = meter::QueueMeters::default();
    let mut meter_keys = Map::new();
    // The workers whose limits the last look read for the jobs that wait.
    let mut asked = BTreeSet::new();
    let mut cache = Checks::default();
    let mut timeouts = outcomes::History::default();
    let mut checked = Map::<Wait>::new();
    let mut paused = BTreeSet::new();
    // During a single drain, resume a contended handoff only after a
    // *different* job has actually spent units and released its claim.
    // Two capacity checks that both pause cannot wake one another.
    let mut releases = 0usize;
    let mut waiting_for_peer = BTreeSet::new();
    let mut skipped = Map::<String>::new();
    let mut next_scan = Instant::now();
    let mut next_places = Instant::now();
    let watched = [
        "queue/active",
        "queue/registered",
        "queue/storage.json",
        "capacity.json",
    ]
    .map(|p| queue.state.join(p));
    let mut last_saved = [None; 4];
    // A shift that `spool service` keeps is followed by the next one.
    let over = (timed && !crate::service::kept()).then(|| match opts.at_most {
        Some(most) => end.min(began + Duration::from_secs(most)),
        None => end,
    });
    let mut record = Places::new(queue.state, over);
    let (mut left, mut told) = (false, false);
    let mut final_rescan = false;
    let mut finished = 0usize;
    let mut inbox = advance::inbox::Inbox::for_shift(queue)?;
    let mut behind = after::Look::default();
    let places = |pool: &Pool| pool.groups.values().map(|group| group.slots as usize).sum();
    let most = |pool: &Pool| opts.jobs.map_or_else(|| places(pool), usize::from);
    let most_now = Cell::new(most(pool));
    // A job that is only checked needs no agent, and one that waits for a busy agent has
    // none. If as many of them are here as agents work, more answers would not help.
    // Who asks for one at a time wants each to know how the last one went.
    // The jobs that an older shift still finishes count too, where somebody said how many.
    let older = Cell::new(0);
    let count_older = |elsewhere: &finishing::Inventory| {
        older.set(opts.jobs.map_or(0, |_| elsewhere.len()));
        let most = opts
            .jobs
            .map(|jobs| usize::from(jobs).saturating_sub(older.get()));
        queue.agents().most = most;
    };
    count_older(&queue.finishing());
    let room = |active: &[Slot]| {
        let most = most_now.get().saturating_sub(older.get());
        let all = if opts.jobs == Some(1) { most } else { 2 * most };
        let works = |slot: &&Slot| queue.has_agent(&slot.entry.run);
        most.saturating_sub(active.iter().filter(works).count())
            .min(all.saturating_sub(active.len()))
    };
    // One that finds it full is noticed a moment later.
    let (sender, notices) = mpsc::sync_channel(2 * most(pool) + MAX_PRODUCERS);
    let mut looker = Looker::new(queue.state);
    thread::scope(|scope| -> Result<()> {
        let mut active: Vec<Slot> = Vec::new();
        let mut producers: Vec<(String, thread::ScopedJoinHandle<'_, Result<()>>)> = vec![];
        let signal = &sender;
        let mut readers = vec![];
        let mut ready = Vec::new();
        loop {
            // A notice can arrive just before is_finished() changes. Join
            // the precise thread even if the same job resumes in a new one.
            ready.extend(notices.try_iter());
            for i in (0..producers.len()).rev() {
                let handle = &producers[i].1;
                if handle.is_finished() || ready.contains(&handle.thread().id()) {
                    let (_, handle) = producers.swap_remove(i);
                    handle
                        .join()
                        .map_err(|_| anyhow::anyhow!("plan producer panicked"))??;
                    next_scan = Instant::now();
                }
            }
            for i in (0..active.len()).rev() {
                let handle = &active[i].handle;
                if handle.is_finished() || ready.contains(&handle.thread().id()) {
                    let slot = active.swap_remove(i);
                    queue.agents().forget(&slot.entry.run);
                    let mut receipt = slot
                        .handle
                        .join()
                        .map_err(|_| anyhow::anyhow!("job panicked"))?;
                    if let Some(before) = leave(queue, slot.before, &receipt) {
                        cache.left.insert(receipt.id);
                        receipt = before;
                    }
                    let saved = queue.replace(&slot.entry, &receipt, None, None)?;
                    ensure!(
                        saved || queue.shut(&slot.entry.id),
                        "job changed during execution"
                    );
                    if saved {
                        receipt = queue.dropped(receipt)?;
                    }
                    if let Some(finishing) = &mut finishing {
                        finishing.keep(&names(&active))?;
                    }
                    if !saved {
                        // Its run says how it ended, and whoever finds the folder open goes on
                        // from there.
                        next_scan = Instant::now();
                        continue;
                    }
                    // Notify only after the receipt exposing the free slot is durable.
                    signals.released.store(true, Ordering::Release);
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
                    if receipt.status == Status::Paused
                        && let Some(wait) = checked.get_mut(&receipt.id)
                        && let Some(rec) = queue.record(&receipt)
                    {
                        wait.away = rec.away();
                    }
                    match receipt.status {
                        // A revoked handback can resume a checkpoint in this shift.
                        Status::Paused
                            if standby
                                && receipt.reason.as_deref() == Some("checkpoint_requested") => {}
                        // Retain the pre-dispatch ledger fingerprint. A fresh
                        // reading may have arrived after admission was denied.
                        Status::Paused if timed || !peer_finished => {
                            paused.insert(receipt.id.clone());
                            if !timed && !active.is_empty() {
                                waiting_for_peer.insert(receipt.id);
                            }
                        }
                        Status::Paused | Status::Uncertain | Status::Blocked => {}
                        Status::Held if receipt.reason.as_deref() == Some("lost_calls") => {}
                        _ => finished += 1,
                    }
                    // Preserve only paused handoffs here. Unclaimed jobs
                    // compare their own projected capacity on the next scan.
                    checked.retain(|id, _| paused.contains(id));
                    next_scan = Instant::now();
                }
            }
            ready.clear();
            // A sibling can finish while earlier receipts become durable.
            // Drain those completions before making a placement decision.
            if let Ok(id) = notices.try_recv() {
                ready.push(id);
                continue;
            }
            if active.is_empty() {
                waiting_for_peer.clear();
            }
            if (!stopping || pause) && ENDED.load(Ordering::Acquire) > 0 {
                (stopping, pause) = (true, false);
                // Say so where everyone looks, unless somebody deleted it all.
                if queue.dir.exists() {
                    let _edit = queue.edit()?;
                    // Only a kept shift hears this. The next one has another version or other
                    // options, or its supervisor is gone. It starts while these jobs finish.
                    queue.drain(false, true)?;
                }
            }
            let handing_back = handback()?;
            let ends = cancelled.load(Ordering::Acquire)
                || (!handing_back && queue.stopping()?)
                || opts
                    .at_most
                    .is_some_and(|most| began.elapsed().as_secs() >= most);
            let ended = timed && Instant::now() >= end;
            // At the end of its round a kept shift makes room anyway.
            let new = || {
                !(ended && crate::service::goes_on()) && crate::upkeep::pause(began)
                    || improve::newest::aim(queue.state, true).is_some()
            };
            pause = !ends && !handing_back && (pause || timed && !stopping && new());
            // Every place waits for the last job, so each stops after the call that runs.
            // The next version goes on with it, or the next round of a shift that is kept.
            // A shift that only finishes its jobs would keep all others from that round.
            let goes_on = match finishing.is_some() {
                true => crate::service::kept(),
                false => !ends && crate::service::goes_on(),
            };
            let round = ended && goes_on;
            if aside.is_none()
                && !stays
                && finishing.is_none()
                && !active.is_empty()
                && crate::service::goes_on()
                && opts.coordinator.is_none()
                && (round || pause && improve::newest::aim(queue.state, true).is_some())
            {
                match step_aside(queue, pool, program.as_ref()) {
                    Ok(program) => aside = Some(program),
                    // Then all wait for the calls that run, as without a supervisor.
                    Err(_) => stays = true,
                }
            }
            let makes_room = pause || round || aside.is_some();
            queue.changing.store(makes_room, Ordering::Release);
            stopping = stopping || ends || pause || aside.is_some();
            if (stopping || handing_back) && active.is_empty() {
                stopping = true;
                break;
            }
            if finishing.is_some() {
                ready.extend(notices.recv_timeout(Duration::from_millis(500)));
                continue;
            }
            if !handover_failed
                && stopping
                && opts.coordinator.is_none()
                && (aside.is_some() || queue.hand_over_requested()?)
            {
                // What looks for work or answers questions would do it twice.
                cancelled.store(true, Ordering::Release);
                if producers.is_empty() && signals.looks.load(Ordering::Acquire) == 0 {
                    beside = Beside::quiet(pool, opts);
                    crate::again::leave();
                    let _edit = queue.edit()?;
                    match Finishing::new(queue, &names(&active)) {
                        Ok(shift) => {
                            finishing = Some(shift);
                            drop(signals.consumer.lock().expect("lock of the queue").take());
                            if aside.is_some() {
                                // Nothing here needs the file that an update replaces.
                                tools = None;
                            }
                            continue;
                        }
                        Err(_) => {
                            // Keep worker.lock and drain active jobs in this shift rather than
                            // dropping receipt processing when handover setup fails.
                            handover_failed = true;
                        }
                    }
                }
            }
            let holding = queue.holding()?;
            if holding && active.is_empty() && producers.is_empty() {
                tools = None;
            } else if !holding && tools.is_none() {
                tools = take_tools(queue.state)?;
            }
            looker.look(pool, queue.state, |ledger| idle(pool, ledger));
            if opts.jobs.is_some() {
                count_older(&queue.finishing());
            }
            let cleaning = beside.disks.cleaning();
            // A new job, a new plan, a changed ledger or room on a disk is worth
            // a look at once.
            let latest = watched.each_ref().map(|path| saved(path));
            if latest != last_saved {
                last_saved = latest;
                (next_scan, next_places) = (Instant::now(), Instant::now());
            }
            // An edit can add places, so this also looks while all are busy.
            if !stopping && !handing_back && Instant::now() >= next_scan && !source.current() {
                next_scan = Instant::now() + Duration::from_millis(500);
                match source.edited() {
                    Ok(None) => {}
                    Ok(Some(next)) => {
                        for id in &signals.campaigns {
                            if let Some(why) = discover::terms::refuses(queue, id, &next)? {
                                bail!(
                                    "the pool changed, and campaign {id} cannot go on: {why}. \
                                     {POOL_CHANGED}"
                                );
                            }
                        }
                        // What runs still needs the one before, and edits are few.
                        pool = Box::leak(Box::new(next));
                        digest = hash(pool)?;
                        *signals.pool.lock().expect("pool of the shift") = pool;
                        meters = Default::default();
                        readers.clear();
                        beside.awake = Awake::default();
                        beside = Beside::new(queue, pool, opts);
                        most_now.set(most(pool));
                        (meter_keys, checked, skipped) = Default::default();
                        asked.clear();
                        (cache, inbox) = Default::default();
                    }
                    Err(error) if timed => {
                        if !told && std::io::stderr().is_terminal() {
                            eprintln!("Nothing new starts, and what runs goes on. {error:#}");
                        }
                        told = true;
                    }
                    Err(error) if active.is_empty() && producers.is_empty() => return Err(error),
                    Err(_) => {}
                }
                if source.current() {
                    (next_scan, told) = (Instant::now(), false);
                }
            }
            // While all are at work, one more place can still use what would be lost. Once the
            // first of them is done it may be too late.
            if left
                && !stopping
                && !handing_back
                && opts.permissions.all_in
                && opts.jobs.is_none()
                && room(&active) == 0
                && Instant::now() >= next_places
                && (!timed || Instant::now() < end)
                && !queue.paused()?
            {
                next_places = Instant::now() + Duration::from_secs(60);
                let mut ledger = Ledger::load(queue.state)?;
                if timed && !pool.collectors.is_empty() {
                    let (source, keys) = ((pool, queue.state), asked.iter().collect());
                    meters.refresh_beside(scope, &mut readers, source, &mut ledger, &keys)?;
                }
                let standing = crate::leftover::standing(pool, queue.state, &ledger, now());
                extra::look(pool, queue.state, &mut ledger, &standing.needed)?;
                most_now.set(extra::all(&ledger, pool, now()));
            }
            let mut started = false;
            if !stopping
                && !handing_back
                && Instant::now() >= next_scan
                && room(&active) > 0
                && (!timed || Instant::now() < end)
                && tools.is_some()
                && !queue.paused()?
                && !queue.holding()?
            {
                // Windows reset on whole seconds, so always look right then.
                next_scan = Instant::now() + next_second().min(Duration::from_millis(500));
                // Check finisher ownership before producers or receipts so unknown
                // ownership blocks all new mutations while active jobs still finish.
                let elsewhere = queue.finishing();
                // Keep local verifier latency off the dispatch thread. At most
                // one generation per plan can be in production at a time.
                if can_launch_producers(&elsewhere, producers.len()) {
                    inbox.restore(queue, pool);
                    for id in inbox.ready(queue, &digest, &mut skipped)? {
                        if producers.iter().any(|(name, _)| name == &id) {
                            continue;
                        }
                        let child = id.clone();
                        producers.push((
                            id,
                            crate::transport::beside(scope, move || {
                                let _notice = Completion(signal);
                                advance::inbox::step(
                                    queue,
                                    pool,
                                    pool_path,
                                    &child,
                                    timed.then_some(end),
                                    cancelled,
                                )
                            }),
                        ));
                        if producers.len() == MAX_PRODUCERS {
                            break;
                        }
                    }
                    while producers.len() < MAX_PRODUCERS {
                        let next = {
                            let mut left = queue.unrouted();
                            left.retain(|id| producers.iter().all(|(name, _)| name != id));
                            left.pop_first()
                        };
                        let Some(id) = next else {
                            break;
                        };
                        let last = id.clone();
                        producers.push((
                            id,
                            crate::transport::beside(scope, move || {
                                let _notice = Completion(signal);
                                let permissions = &opts.permissions;
                                super::split::check_without_route(queue, pool, permissions, &last)
                            }),
                        ));
                    }
                }
                // Skip incompatible work before any provider account is polled.
                let mut jobs = Vec::new();
                let calls = Ledger::load(queue.state)?;
                let mut entries = queue.active_entries()?;
                // Here and not beside it, so that nobody behind such a job goes before it.
                if elsewhere.is_known() && behind.go_on(queue, pool, &entries)? {
                    entries = queue.active_entries()?;
                }
                for e in &entries {
                    if super::split::marked(e) {
                        queue.note_split(&e.id);
                    }
                }
                let ids: BTreeSet<_> = entries.iter().map(|e| e.id.as_str()).collect();
                meter_keys.retain(|id, _| ids.contains(id.as_str()));
                cache.blocked.retain(|id, _| ids.contains(id.as_str()));
                checked.retain(|id, _| ids.contains(id.as_str()));
                cache.suits.round(&ids);
                paused.retain(|id| ids.contains(id.as_str()));
                for mut e in entries {
                    let lost_calls = e.lost_calls();
                    if e.behind() || !e.resumable() && !lost_calls {
                        meter_keys.remove(&e.id);
                        cache.blocked.remove(&e.id);
                        continue;
                    }
                    if (!timed && paused.contains(&e.id))
                        || elsewhere.protects(&e.id)
                        || active.iter().any(|a| a.entry.id == e.id)
                        // A child receipt can appear before the plan has
                        // acknowledged it. Avoid caching a blocked result
                        // during that gap, including after a crash.
                        || e.plan.as_ref().is_some_and(|name| producers.iter().any(|(id,_)|name==id))
                    {
                        continue;
                    }
                    if skipped.get(&e.id).is_some_and(|why| why == NOBODY) {
                        continue;
                    }
                    if cache.left.contains(&e.id) {
                        skipped.insert(e.id, OTHER.into());
                        continue;
                    }
                    let moved = e.identity.pool_sha256 != digest;
                    let known = skipped.get(&e.id).is_some_and(|why| why == "pool_changed");
                    let approved = || !known && discover::terms::goes_on(queue, &e, pool);
                    let other = if moved && e.pinned() && !approved() {
                        Some("pool_changed")
                    } else if let Some(binding) = &e.binding
                        && *binding != job_binding(&e, &opts.permissions, opts.learn)?
                    {
                        Some("requires_original_mode")
                    } else {
                        None
                    };
                    // Nobody works on this job now, but a shift that died can have
                    // left it at running.
                    if e.binding.is_some() && calls.pending.contains_key(&e.run) {
                        queue.defer(&e, Status::Uncertain, "unconfirmed_dispatch", None)?;
                        continue;
                    }
                    if e.binding.is_some() && queue.wish(&e.run).is_some_and(|w| w.exists()) {
                        e.set(Status::Paused, None);
                        queue.dropped(e)?;
                        continue;
                    }
                    if (moved || queue.lost_its_run(&e)) && other.is_none() {
                        let Some(next) = queue.take_along(&e, pool, &digest, opts)? else {
                            if lost_calls {
                                continue;
                            }
                            let why = "Its agent left the pool, and nobody else in it may go on.";
                            queue.defer(&e, Status::Blocked, NOBODY, Some(why.into()))?;
                            skipped.insert(e.id, NOBODY.into());
                            continue;
                        };
                        e = next;
                        if e.identity.pool_sha256 != digest {
                            continue;
                        }
                    }
                    if lost_calls {
                        let Some(mut rec) = queue.record(&e).filter(|_| other.is_none()) else {
                            continue;
                        };
                        // Its agent did not start in an earlier shift. This one may find it,
                        // so the job need not wait for an answer of somebody else.
                        let found = rec.stopped_for("not_started").is_some_and(|(at, id)| {
                            at <= began_at && pool.resources.get(id).is_some_and(finds)
                        });
                        if found {
                            let dir = run_dir(queue.state, &e.run)?;
                            let _lock = lock(&dir.join("lock"))?;
                            rec.event(&dir, RETRY, json!({"found":true}))?;
                        }
                        if !rec.worker_answers(&calls) {
                            // If all agents are out of reach, one job is enough to see
                            // when that is over. Its answer brings the others back.
                            let pause = Duration::from_secs(crate::rests::pause(0));
                            if !rec.worker_recovered(&calls)
                                || tried.is_some_and(|at: Instant| at.elapsed() < pause)
                            {
                                continue;
                            }
                            tried = Some(Instant::now());
                        }
                    } else if e.binding.is_some()
                        && (other.is_some() || e.status == Status::Running)
                    {
                        let options = other.and_then(|_| began_with(&e));
                        let why = options.map(|words| {
                            let command = [&["spool queue work".into()], &words[..]].concat();
                            format!(
                                "It goes on in a shift that may do the same as the first one: {}",
                                command.join(" ")
                            )
                        });
                        e = queue.defer(&e, Status::Paused, other.unwrap_or("interrupted"), why)?;
                    }
                    let Some(why) = other else {
                        jobs.push(e);
                        continue;
                    };
                    // The summary comes only when a long shift is over.
                    if timed
                        && why == "pool_changed"
                        && !skipped.values().any(|known| known == why)
                        && std::io::stderr().is_terminal()
                    {
                        eprintln!("{OTHER_POOL}");
                    }
                    skipped.insert(e.id, why.into());
                }
                left = !jobs.is_empty();
                if left {
                    // Poll on admission. A slow collector needed only by later work
                    // must not consume the shift while an earlier local job waits.
                    // Keep projections out of the ledger used for meter decisions.
                    let refresh =
                        (opts.refresh || opts.permissions.all_in) && !pool.collectors.is_empty();
                    let mut seen = BTreeSet::new();
                    let mut observed = Ledger::load(queue.state)?;
                    let mut actual = hash(&observed)?;
                    let standing = match opts.permissions.all_in {
                        true => crate::leftover::standing(pool, queue.state, &observed, now()),
                        false => Default::default(),
                    };
                    if extra::look(pool, queue.state, &mut observed, &standing.needed)? {
                        actual = hash(&observed)?;
                    }
                    if opts.jobs.is_none() {
                        most_now.set(extra::all(&observed, pool, now()));
                    }
                    cache.kept = (standing.given.clone(), standing.last.clone());
                    // Work that runs keeps its place, and nothing new comes on top.
                    let no_more = crate::cores::crowded();
                    let crowded = compute::History::all_crowded(queue.state, pool, now());
                    let project = |observed: &Ledger, slots: &[Slot<'_>]| {
                        let mut ledger = observed.clone();
                        for slot in slots {
                            reserve_projection(queue, &mut ledger, pool, &slot.entry, now());
                        }
                        // After the jobs that already run, which may finish.
                        ledger.full = beside.disks.full();
                        ledger.crowded = crowded.clone();
                        ledger.early = standing.early.clone();
                        ledger.given = standing.given.clone();
                        ledger.last = standing.last.clone();
                        ledger.unbegun = standing.unbegun.clone();
                        ledger.holds_back = standing.holds_back.clone();
                        if no_more {
                            extra::only_fewer(&mut ledger);
                        }
                        ledger
                    };
                    let mut ledger = project(&observed, &active);
                    cache.live.clear();
                    cache.desk.waiting.clear();
                    let mut learned = !opts.learn;
                    let interrupted = || -> Result<bool> {
                        Ok((timed && Instant::now() >= end)
                            || cancelled.load(Ordering::Acquire)
                            || yields()?
                            || queue.paused()?
                            || queue.holding()?
                            || queue.stopping()?)
                    };
                    let mut jobs = jobs.into_iter();
                    let mut passed = Vec::new();
                    // One that suits an agent with room better, and the job that let it go first.
                    let mut first = VecDeque::new();
                    let mut whole = false;
                    while let Some(e) = first.pop_front().or_else(|| jobs.next()) {
                        if room(&active) == 0 || interrupted()? {
                            break;
                        }
                        // What becomes of a split job depends on its parts alone.
                        let mode = (&opts.permissions, opts.learn);
                        if e.binding.is_none() && super::split::watch(queue, pool, mode, &e)? {
                            whole |= queue.get(&e.id)?.status.finished();
                            continue;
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
                                // A drain ends once nothing can start, so it needs
                                // to know. A shift goes on and hears of it later.
                                if timed {
                                    let source = (pool, queue.state);
                                    meters.refresh_beside(
                                        scope,
                                        &mut readers,
                                        source,
                                        &mut observed,
                                        &keys,
                                    )?;
                                } else {
                                    meters.refresh(pool, queue.state, &mut observed, &keys)?;
                                }
                                let fingerprint = hash(&observed)?;
                                if fingerprint != actual {
                                    actual = fingerprint;
                                    ledger = project(&observed, &active);
                                    cache.live.clear();
                                }
                                if interrupted()? {
                                    break;
                                }
                            }
                        }
                        let at = now();
                        if !ledger.pending.contains_key(&e.run)
                            && let Some(wait) = cache.blocked.get(&e.id)
                            && !wait.changed(pool, &ledger, at)
                        {
                            if let Some(Waits { group, work, .. }) = &wait.waits {
                                *cache.desk.waiting.entry(group.clone()).or_default() += work;
                            }
                            passed.push(e);
                            continue;
                        }
                        // It waits for room, and no account has any to give.
                        let disk = e.reason.as_deref() == Some(NO_ROOM);
                        if e.status == Status::Paused && disk {
                            if crate::storage::full(queue.state) {
                                continue;
                            }
                        } else if e.status == Status::Paused
                            && checked.get(&e.id).is_some_and(|wait| {
                                wait.ledger == actual
                                    && at < wait.until
                                    && !health::back(&wait.away, &cache.live)
                            })
                        {
                            passed.push(e);
                            continue;
                        }
                        cache.blocked.remove(&e.id);
                        if !learned {
                            // Without readable results, the usual order decides.
                            let _ = cache.history.refresh(queue.state);
                            learned = true;
                        }
                        cache.desk.running = active
                            .iter()
                            .filter_map(|slot| running(slot, &cache.history, &ledger, at))
                            .collect();
                        let peers = placement::Lookahead {
                            entries: jobs.as_slice(),
                            slots: room(&active),
                            before: first.front().map(|e: &Entry| e.id.as_str()),
                        };
                        ledger.leaves_last = e.leaves_last() && e.binding.is_none();
                        let task = prepare(queue, pool, opts, &e, &ledger, &mut cache, peers)?;
                        // This job made the round ask a worker. Those before it that
                        // waited for the answer go first.
                        let woken = cache.wake(&checked, &mut passed);
                        let better = cache.suits.first.take();
                        let task = if woken.is_empty() {
                            let near = |id| jobs.as_slice().iter().position(|e| e.id == id);
                            if let Some(n) = better.and_then(near) {
                                jobs.as_mut_slice()[..=n].rotate_right(1);
                                first.extend(jobs.next().into_iter().chain([e.clone()]));
                            }
                            task
                        } else {
                            let again = (task.is_some() || better.is_some()).then(|| e.clone());
                            jobs = woken
                                .into_iter()
                                .chain(again)
                                .chain(jobs)
                                .collect::<Vec<_>>()
                                .into_iter();
                            None
                        };
                        let Some(task) = task else {
                            // A stale blocked or paused input can release its
                            // discovery path without freeing a backlog slot.
                            // Rechecking an unchanged block must not wake a scan.
                            if watching {
                                let next = queue.get(&e.id)?;
                                if next.status != e.status
                                    && (matches!(e.status, Status::Queued | Status::Running)
                                        || (next.status == Status::Held
                                            && next.reason.as_deref() == Some("input_changed")))
                                {
                                    signals.released.store(true, Ordering::Release);
                                }
                            }
                            continue;
                        };
                        checked.insert(e.id.clone(), Wait::from_ledger(pool, &ledger, &actual, at));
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
                                >= extra::places(&ledger, pool, group, now()) as usize
                        {
                            // Recheck after a peer exits even if its reservation
                            // never made it to disk, for example on probe failure.
                            checked.remove(&e.id);
                            continue;
                        }
                        if !source.current() {
                            // It gets its agent from the pool as it is now.
                            checked.remove(&e.id);
                            next_scan = Instant::now();
                            break;
                        }
                        if cancelled.load(Ordering::Acquire) || (timed && Instant::now() >= end) {
                            break;
                        }
                        if queue.finishing().protects(&e.id) {
                            checked.remove(&e.id);
                            continue;
                        }
                        if !queue.replace(&e, &task.entry, Some(pool), task.staged.as_ref())? {
                            checked.remove(&e.id);
                            continue;
                        }
                        let before = task.staged.is_some().then_some(e);
                        meter_keys.remove(&task.entry.id);
                        ledger.leaves_last = false;
                        reserve_projection(queue, &mut ledger, pool, &task.entry, now());
                        let planned = engine::planned(pool, &ledger, queue.state, &task.entry.run);
                        let history = if opts.learn {
                            &mut cache.history
                        } else {
                            &mut timeouts
                        };
                        let limits = if history.refresh(queue.state).is_ok() {
                            history.limits(&planned, &task.mission.family)
                        } else {
                            Map::new()
                        };
                        let mut ways = outcomes::ways(&planned, &ledger);
                        queue.agents().runs.insert(task.entry.run.clone());
                        active.push(Slot {
                            entry: task.entry.clone(),
                            before,
                            family: task.mission.family.clone(),
                            way: task.entry.action.as_ref().and_then(|id| ways.remove(id)),
                            releases_at_start: releases,
                            resume_group,
                            handle: crate::transport::beside(scope, move || {
                                let _notice = Completion(signal);
                                task.execute(queue, &planned, opts, limits)
                            }),
                        });
                        started = true;
                    }
                    asked = seen;
                    // The jobs that waited for one that was split come into line with the next
                    // look, and no agent that ends would bring that about.
                    if whole && active.is_empty() && !interrupted()? {
                        next_scan = Instant::now();
                        continue;
                    }
                    // A later poll can cross an earlier reset or commit a
                    // reading that wakes a blocked job. Reconsider once at
                    // drain exit, without sleeping for a future window or
                    // reviving a paused handoff without a peer release.
                    if !timed
                        && refresh
                        && active.is_empty()
                        && !final_rescan
                        && (cache
                            .blocked
                            .values()
                            .any(|w| w.changed(pool, &ledger, now()))
                            || checked.iter().any(|(id, w)| {
                                !paused.contains(id) && (actual != w.ledger || now() >= w.until)
                            }))
                        && !interrupted()?
                    {
                        final_rescan = true;
                        next_scan = Instant::now();
                        continue;
                    }
                }
            }
            if record.due() || started {
                // A look that fails now must not end the shift.
                let over = match pause {
                    true => Some(places::NEW_VERSION),
                    false if stopping || timed && Instant::now() >= end => Some(places::SHIFT_ENDS),
                    false => None,
                };
                let jobs = (&active[..], room(&active) == 0, over);
                let (disks, issues) = (&beside.disks, looker.issues());
                let seen = look(queue, pool, opts, jobs, &cache, disks, issues);
                record.turn(seen.unwrap_or_default(), started);
            }
            // A drain without an end waits only for room that is being made.
            let splitting = queue.split_busy() && !queue.paused()?;
            let full = older.get() > 0 && room(&active) == 0 && !queue.paused()?;
            let over = if timed {
                Instant::now() >= end
            } else {
                !(left && cleaning) && source.current() && !splitting && !full
            };
            if active.is_empty() && producers.is_empty() && over && !holding {
                inbox.restore(queue, pool);
                break;
            }
            if !started && let Ok(id) = notices.recv_timeout(Duration::from_millis(75)) {
                ready.push(id);
            }
        }
        Ok(())
    })?;
    Ok(Drain {
        skipped,
        stopping,
        pause,
        finished,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_after_the_primary_claim_prevents_admission() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let queue = Queue::new(dir.path());
        fs::create_dir_all(&queue.dir)?;
        let primary = queue.dir.join("primary.lock");
        let standby = lock(&queue.dir.join("worker.lock"))?;
        let (preference, before) = claim_primary(&queue, &primary, &Permissions::default(), false)?;
        let after = before + 1;
        {
            let _edit = queue.edit()?;
            save(&queue.dir.join("stop-generation.json"), &after)?;
            assert_eq!(queue.drain(false, false)?, (true, false));
        }
        drop(standby);
        let stop = queue.stop_request()?.expect("operator stop");
        let rejected = admit(&queue, Some(Coordinator::Primary), &primary, Some(before))?;
        assert!(rejected.is_none());
        assert_eq!(queue.stop_generation()?, after);
        assert_eq!(queue.stop_request()?, Some(stop));
        assert!(crate::store::soon(|| {
            queue.consumer_active().is_ok_and(|active| !active)
        }));
        drop(preference);

        // A person may still explicitly start a new shift after that stop.
        let (_preference, generation) =
            claim_primary(&queue, &primary, &Permissions::default(), false)?;
        assert_eq!(generation, after);
        let admitted = admit(
            &queue,
            Some(Coordinator::Primary),
            &primary,
            Some(generation),
        )?;
        assert!(admitted.is_some());
        Ok(())
    }

    #[test]
    fn a_primary_claim_with_an_unchanged_generation_can_be_admitted() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let queue = Queue::new(dir.path());
        let primary = queue.dir.join("primary.lock");
        let (_preference, generation) =
            claim_primary(&queue, &primary, &Permissions::default(), false)?;
        let admitted = admit(
            &queue,
            Some(Coordinator::Primary),
            &primary,
            Some(generation),
        )?;
        assert!(admitted.is_some());
        Ok(())
    }

    #[test]
    fn manual_admit_and_producers_fail_closed_on_unknown_finishing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let queue = Queue::new(dir.path());
        let folder = queue.dir.join("finishing");
        fs::create_dir_all(&folder)?;
        let primary = queue.dir.join("primary.lock");

        // Orphan JSON makes finishing inventory unknown; manual admit must refuse.
        let orphan = folder.join("100-1.json");
        fs::write(&orphan, "[\"hold\"]")?;
        let refused = |file: &Path| {
            let error = admit(&queue, None, &primary, None).unwrap_err().to_string();
            assert!(error.contains(file.to_str().unwrap()), "{error}");
        };
        refused(&orphan);
        assert!(!queue.consumer_active()?);
        assert!(!can_launch_producers(&queue.finishing(), 0));
        assert!(queue.finishing().protects("any-job"));
        fs::remove_file(&orphan)?;

        // One with a name that Spool gives to no list could still be somebody's.
        let copy = folder.join("100-1 copy.json");
        fs::write(&copy, "[\"hold\"]")?;
        refused(&copy);
        fs::remove_file(&copy)?;

        // Known-dead lock-only entry is cleaned during admit and does not wedge recovery.
        let dead_lock = folder.join("100-2.lock");
        fs::write(&dead_lock, "")?;
        let admitted = admit(&queue, None, &primary, None)?;
        assert!(admitted.is_some());
        assert!(!dead_lock.exists());
        drop(admitted);

        // Live known handover still permits manual admit and producer launch.
        let live = Finishing::new(&queue, &BTreeSet::from(["hold"]))?;
        assert!(can_launch_producers(&queue.finishing(), 0));
        assert!(queue.finishing().protects("hold"));
        assert!(!queue.finishing().protects("other"));
        let admitted = admit(&queue, None, &primary, None)?;
        assert!(admitted.is_some());
        drop(admitted);
        drop(live);
        Ok(())
    }

    #[test]
    fn idle_requires_an_eligible_worker_and_counts_places_once() -> Result<()> {
        let mut pool = json!({
            "version":1,"default":"ready","resources":{},"actions":{"ready":{"writer":"ready"}},
            "groups":{
                "local":{"slots":3,"billing":"local","spare":false},
                "plan":{"slots":2,"billing":"subscription"},
                "spent":{"slots":1,"limit":1,"billing":"local"},
                "empty":{"slots":4,"billing":"local"}
            }
        });
        for (id, group) in [
            ("disabled", "local"),
            ("off", "local"),
            ("ready", "local"),
            ("ready-too", "local"),
            ("plan", "plan"),
            ("spent", "spent"),
        ] {
            pool["resources"][id] = json!({
                "group":group,"disabled":id=="disabled","command":["unused"],
                "units":1,"context_bytes":4096
            });
        }
        let pool = serde_json::from_value(pool)?;
        let mut ledger: Ledger = serde_json::from_value(json!({
            "off":["off"],"spent":{"spent":1},"sessions":{"session":["local",u64::MAX]},
            "pending":{
                "job":{"groups":["local"],"step":1,"role":"writer","total_units":1},
                "leader":{"groups":["plan"],"step":1,"role":"writer","total_units":1,"first":true}
            }
        }))?;
        assert_eq!(idle(&pool, &ledger), 3);
        ledger.pending.clear();
        ledger.sessions.clear();
        assert_eq!(idle(&pool, &ledger), 5);
        ledger
            .off
            .extend(["ready", "ready-too", "plan"].map(str::to_owned));
        assert_eq!(idle(&pool, &ledger), 0);
        Ok(())
    }

    #[test]
    fn idle_counts_at_scale() -> Result<()> {
        let mut observed = Vec::new();
        for total in [10, 100, 1_000] {
            let mut pool = json!({
                "version":1,"default":"agent-0000","resources":{},"groups":{},"actions":{}
            });
            let mut ledger = Ledger::default();
            for n in 0..total {
                let id = format!("agent-{n:04}");
                let group = format!("group-{n:04}");
                pool["resources"][&id] =
                    json!({"group":group,"command":["unused"],"units":1,"context_bytes":4096});
                pool["groups"][&group] = json!({"slots":2,"limit":10,"billing":"local"});
                pool["actions"][&id] = json!({"writer":id});
                ledger.pending.insert(
                    id,
                    Reservation {
                        groups: vec![group],
                        step: 1,
                        role: "writer".into(),
                        total_units: 1,
                        until: None,
                        first: false,
                    },
                );
            }
            let pool = serde_json::from_value(pool)?;
            LEDGER_CLONES.set(0);
            RESERVATION_VISITS.set(0);
            assert_eq!(idle(&pool, &ledger), total);
            let (clones, visits) = (LEDGER_CLONES.get(), RESERVATION_VISITS.get());
            println!(
                "{total} accounts and reservations: ledger_clones={clones}, occupancy_visits={visits}"
            );
            observed.push((total as usize, clones, visits));
        }
        for (total, clones, visits) in observed {
            assert_eq!(clones, 0, "{total} accounts");
            assert_eq!(visits, total, "{total} accounts");
        }
        Ok(())
    }

    #[test]
    fn a_completion_notice_preserves_child_errors_and_panics() {
        let (sender, notices) = mpsc::sync_channel(1);
        thread::scope(|scope| {
            let failed = scope.spawn(|| {
                let _notice = Completion(&sender);
                Err::<(), _>("check failed")
            });
            let id = failed.thread().id();
            assert_eq!(failed.join().unwrap(), Err("check failed"));
            assert_eq!(notices.try_recv(), Ok(id));

            let panicked = scope.spawn(|| {
                let _notice = Completion(&sender);
                panic!("worker stopped");
            });
            let id = panicked.thread().id();
            assert!(panicked.join().is_err());
            assert_eq!(notices.try_recv(), Ok(id));
        });
    }

    #[test]
    fn a_full_notification_channel_cannot_strand_a_worker_at_shutdown() {
        let (sender, notices) = mpsc::sync_channel(1);
        sender.try_send(thread::current().id()).unwrap();
        let (finished, result) = mpsc::channel();
        let child = thread::spawn(move || {
            drop(Completion(&sender));
            finished.send(()).unwrap();
        });
        let status = result.recv_timeout(Duration::from_secs(5));
        // Unblock a regressed sender before asserting so this test stays bounded.
        drop(notices);
        child.join().unwrap();
        assert_eq!(status, Ok(()));
    }
}
