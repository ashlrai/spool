//! One private, persistent inbox per pool. Publication is an atomic directory
//! rename. Neither editing a live checkout nor appending work changes a claim.
mod advance;
pub(crate) mod after;
mod copies;
mod counts;
mod discover;
mod finishing;
mod forecast;
pub(crate) mod improve;
mod land;
mod receipt;
pub(crate) mod schedule;
mod split;
mod tree;
pub(crate) use forecast::forecast;
mod graph;
mod group;
pub(crate) mod notes;
pub(crate) mod revise;
mod work;
mod workspace;
pub use advance::Plan;
pub(crate) use counts::LAST;
pub use discover::Discovery;
pub(crate) use receipt::{held_why, open_receipt, proof_stage};
pub(crate) use work::app_allows;

use crate::{
    activity::{self, Spent},
    models::name,
    patch, show,
    spec::*,
    store::*,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Not zero once this process alone shall end, as if somebody had stopped the
/// queue. `spool service` can end one of its commands and keep the others.
pub(crate) static ENDED: AtomicU64 = AtomicU64::new(0);

const PROOF_SETUP_MS: u64 = 30_000;
/// Which jobs here were added on the other computer that shares this queue.
pub(crate) const ELSEWHERE: &str = "elsewhere.json";

#[derive(clap::Subcommand)]
pub enum Command {
    /// Print the fingerprints of a mission, or what a plan would add. Runs nothing.
    Inspect {
        mission: PathBuf,
        /// What a plan may use. Then the file is such a plan of jobs that wait for each other.
        #[arg(long, value_name = "LIMITS")]
        limits: Option<PathBuf>,
    },
    /// Add a mission with its files as they are now. Safe to repeat.
    Add(Submission),
    /// Fix problems that build on each other, one after another.
    Advance(advance::Options),
    /// Find problems with a check of your own and add jobs for them.
    Discover(discover::Options),
    /// Turn one failing check into a job. Only --submit JOB adds it.
    Repair(discover::repair::Options),
    /// Add missions that you approved when they are due, night after night.
    Schedule(schedule::Options),
    /// Have the agents do the jobs, and wait for more if you like.
    Work(work::Options),
    /// List the jobs, or show one. Prints no file contents.
    Status {
        id: Option<String>,
        /// List every job with every field, not only open ones and the last 20 that ended.
        #[arg(long)]
        all: bool,
    },
    /// Show the goal, files, limits and workers of a job.
    Describe { id: String },
    /// Start no new jobs. Those that run may finish.
    Pause,
    /// End the shift once the jobs it has begun are done.
    Stop {
        /// Finish reserved calls and pause claimed work before its next reservation.
        #[arg(long)]
        checkpoint: bool,
        /// Let go of the queue at once, so that a new shift can start while this one finishes
        /// the jobs it has begun.
        #[arg(long, conflicts_with = "checkpoint")]
        hand_over: bool,
    },
    /// Allow new jobs again. Starts no shift.
    Resume,
    /// Start a shift or an improvement loop again that ended without being told to.
    Again,
    /// Cancel a job. An agent that works on it is ended. What it spent stays spent.
    Cancel { id: String },
    /// Put a job that waits before all others.
    First {
        id: String,
        /// Put it back where it was in line.
        #[arg(long)]
        back: bool,
    },
    /// Cancel a plan and its waiting job. A job that runs goes on.
    CancelPlan { id: String },
    /// Put a held job back in line after you fixed what held it.
    Retry { id: String },
    /// Send a note to an unfinished job. All its later calls get it.
    ///
    /// Without TEXT, read {"text":"…"} from stdin to keep it out of the process list.
    Note { id: String, text: Option<String> },
    /// Show the notes of a job and which agents received them.
    Notes { id: String },
    /// Send a verified change back. A new job makes it again as you ask.
    ///
    /// Without TEXT, read {"text":"…"} from stdin to keep it out of the process list. There,
    /// "notes" can hold notes on lines of the change, each like {"file":"src/a.py","side":"new",
    /// "first":3,"last":5,"text":"…"}. The side is "old" for the lines before the change.
    Revise {
        job: String,
        /// ID of the new job.
        #[arg(long)]
        id: String,
        /// The pull request with this change. Its agent hears which checks failed there and
        /// what people of the project still ask for on the files of the job. This reads GitHub
        /// through `gh`. Words of your own come first.
        #[arg(long, value_name = "NUMBER")]
        pull: Option<u64>,
        /// Where that pull request is, if not in the repository of the job.
        #[arg(long, value_name = "OWNER/NAME", requires = "pull")]
        repo: Option<String>,
        text: Option<String>,
    },
    /// Print the verified change of a job as a Git diff.
    Patch {
        id: String,
        /// Emit the verified replacement text for changed files as a JSON object.
        #[arg(long)]
        json: bool,
    },
    /// Put verified changes on one branch, checked one after another.
    Land(land::Options),
}

#[derive(clap::Args)]
pub struct Submission {
    /// Mission file. Its checks run on this computer, so trust it first.
    #[arg(required_unless_present = "group")]
    mission: Option<PathBuf>,
    /// Stable lowercase identifier, up to 94 characters.
    #[arg(long, required_unless_present = "group")]
    id: Option<String>,
    /// Higher values go first, then earlier submissions.
    #[arg(long, default_value_t = 0)]
    priority: u8,
    /// Jobs that have to pass first. It starts from your files with their changes.
    #[arg(long, value_name = "JOB", value_delimiter = ',')]
    after: Vec<String>,
    /// Add a whole plan of jobs that wait for each other. This file says what it may use.
    #[arg(long, value_name = "LIMITS", conflicts_with_all = ["group", "workspace", "expect_input", "expect_pool", "expect_definition"])]
    limits: Option<PathBuf>,
    /// Add it only with this input_sha256, which inspect prints.
    #[arg(long)]
    expect_input: Option<String>,
    /// Add it only with this pool_sha256, which inspect prints.
    #[arg(long)]
    expect_pool: Option<String>,
    /// Add it only with this definition_sha256, which inspect prints.
    #[arg(long)]
    expect_definition: Option<String>,
    /// Folder outside the checkout for a working copy from `.spool-workspace.json`.
    #[arg(long, value_name = "DIR")]
    workspace: Option<PathBuf>,
    /// The preview_sha256 of that working copy. Without it, the copy is only shown.
    #[arg(long, requires = "workspace", value_name = "SHA256")]
    expect_workspace: Option<String>,
    /// Plan a change that spans several repositories. Nothing is added or merged.
    #[arg(long, value_name = "CHANGE", conflicts_with_all = ["mission", "id", "workspace", "after"])]
    group: Option<PathBuf>,
    /// Results of the missions of that change.
    #[arg(long, requires = "group", value_name = "RESULTS")]
    results: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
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
    Unanswered,
    Abandoned,
}

impl Status {
    pub(crate) fn finished(self) -> bool {
        matches!(
            self,
            Self::Cancelled
                | Self::Verified
                | Self::AlreadyPassing
                | Self::Failed
                | Self::Unanswered
                | Self::Abandoned
        )
    }
}

#[derive(Clone, Default, Serialize, Deserialize, Eq, PartialEq)]
pub(crate) struct Identity {
    version: u8,
    pub(crate) input_sha256: String,
    pool_sha256: String,
    pub(crate) definition_sha256: String,
    // Include reviewed team authority in duplicate checks and the existing
    // job binding without changing the serialized identity of ordinary jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    team_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    team_revision: Option<u64>,
    // The job whose change was sent back, and what the new one starts from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) revises: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision_sha256: Option<String>,
    // From a trial that is over. A job that had begun is bound to all of this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    as_before: Option<bool>,
    // Which repository was public when the job came, and the folder it was in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<(PathBuf, String)>,
    // In a trial of a part of a request, the half that this job is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trial: Option<improve::Lot>,
    // A smaller job says which one it is a piece of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    piece: Option<Piece>,
    // The jobs that it waits for, or whose changes it began with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<after::After>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Piece {
    of: String,
    /// Whether it has all the files and runs the checks of the whole. The others only show
    /// that they changed something.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    last: bool,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Entry {
    #[serde(flatten)]
    pub(crate) identity: Identity,
    pub(crate) id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grant_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) plan: Option<String>,
    pub(crate) run: String,
    priority: u8,
    /// When somebody put it first in line, after it had come. The last one wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first: Option<u64>,
    pub(crate) submitted_ns: u64,
    pub(crate) updated_at: u64,
    pub(crate) status: Status,
    pub(crate) units: u64,
    /// Of these units, those of calls that a provider refused.
    #[serde(default, skip_serializing_if = "is_zero")]
    refused: u64,
    pub(crate) action: Option<String>,
    pub(crate) writer: Option<String>,
    /// What its writer worked with. The same worker can have another model by now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    used: Option<name::Use>,
    pub(crate) handoffs: u64,
    pub(crate) binding: Option<String>,
    pub(crate) reason: Option<String>,
    candidate_sha256: Option<String>,
    /// The tests from before that fail with its change. That refuses nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) old_tests_that_fail: Vec<String>,
    #[serde(default)]
    learned: bool,
    #[serde(default)]
    evidence_recorded: bool,
    /// Why its first agent got the job, or what the job waits for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) why: Option<String>,
    /// What its calls took. Its record says the same and is a hundred times as long.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub(crate) spent: Map<Spent>,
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
        self.used = writer.and_then(|id| rec.worked_with(id));
        self.handoffs = handoffs;
        self.refused = rec.refused();
        // The steps beside a record say more only about a call that still runs.
        self.spent = activity::spent(&activity::calls(rec, Path::new(""), false).0);
    }

    /// What `spool run` or a batch did without a queue, as if it had been a job of one,
    /// and its state.
    pub(crate) fn alone(rec: &Record, alive: bool) -> (Self, String) {
        let at = |e: Option<&Value>| e.and_then(|e| e["at"].as_u64()).unwrap_or(0);
        let state = rec.state(alive).to_owned();
        let mut entry = Self {
            identity: Identity::default(),
            id: rec.id.clone(),
            grant_sha256: None,
            plan: None,
            run: rec.id.clone(),
            priority: 0,
            first: None,
            submitted_ns: at(rec.events.first()).saturating_mul(1_000_000_000),
            updated_at: at(rec.events.last()),
            // One that broke off can go on, as a paused one can.
            status: serde_json::from_value(json!(state)).unwrap_or(Status::Paused),
            units: rec.units,
            refused: 0,
            action: Some(rec.action.clone()),
            writer: None,
            used: None,
            handoffs: 0,
            binding: None,
            reason: None,
            candidate_sha256: None,
            old_tests_that_fail: vec![],
            learned: false,
            evidence_recorded: false,
            why: None,
            spent: Map::new(),
        };
        entry.update_route(rec);
        (entry, state)
    }

    /// The job that it is a smaller piece of. What counts is the result of that one.
    pub(crate) fn piece_of(&self) -> Option<&str> {
        Some(&self.identity.piece.as_ref()?.of)
    }

    /// Whether it is a smaller piece that has ended. One that is open is work like any other,
    /// and after that only the whole job counts.
    fn over_as_a_piece(&self) -> bool {
        self.piece_of().is_some() && self.status.finished()
    }

    /// Whether its check says something about its change.
    fn proves(&self) -> bool {
        self.identity.piece.as_ref().is_none_or(|piece| piece.last)
    }

    /// What counts on a budget.
    fn counted(&self) -> u64 {
        self.units.saturating_sub(self.refused)
    }

    /// Whether it goes on by itself.
    fn resumable(&self) -> bool {
        matches!(
            self.status,
            Status::Queued | Status::Blocked | Status::Running | Status::Paused | Status::Uncertain
        )
    }

    /// Whether it has a place in line.
    fn waits(&self) -> bool {
        self.resumable() && !matches!(self.status, Status::Running | Status::Uncertain)
    }

    /// Whether it has a place in line and no agent has begun it. One that only heard that a plan
    /// is used up has not.
    fn unbegun(&self) -> bool {
        self.waits() && self.counted() == 0
    }

    /// Whether it was approved for one version of the pool: a step of a plan, a find or
    /// a message of a team. Any other job outlives an edit of the pool.
    fn pinned(&self) -> bool {
        self.plan.is_some() || self.grant_sha256.is_some() || self.identity.team_sha256.is_some()
    }

    fn matches_submission(&self, identity: &Identity, priority: u8) -> bool {
        let mut known = self.identity.as_added();
        // The name of a find holds the pool it was found with.
        if !self.pinned() || self.grant_sha256.is_some() {
            known.pool_sha256.clone_from(&identity.pool_sha256);
        }
        known == identity.as_added() && self.priority == priority
    }

    /// Whether nobody put it before others. A judge has a priority, as has what a person
    /// puts first.
    fn ordinary(&self) -> bool {
        self.priority == 0 && self.first.is_none()
    }

    /// Whether it leaves the last tenth of a plan to others: nobody waits for it, and it
    /// had no try yet.
    pub(crate) fn leaves_last(&self) -> bool {
        self.ordinary() && self.units == 0 && self.identity.revises.is_none()
    }

    /// Whether something can still become of it.
    pub(crate) fn open(&self) -> bool {
        self.resumable() || self.status == Status::Held
    }

    /// Nobody was asked. A part of a split job can also end so after its agent found nothing to do.
    fn passed_at_once(&self) -> bool {
        self.status == Status::AlreadyPassing && self.units == 0
    }

    /// Its calls broke off, and it waits until an agent answers again.
    fn lost_calls(&self) -> bool {
        self.status == Status::Held && self.reason.as_deref() == Some("lost_calls")
    }

    /// It has begun, and nobody who may go on with it has room.
    fn no_room(&self) -> bool {
        self.status == Status::Paused && self.reason.as_deref() == Some("waiting_for_capacity")
    }

    /// Its receipt alone says how it ended.
    fn closed(&self) -> bool {
        self.status.finished() && self.status != Status::Abandoned
    }

    /// It could go on at once if an account had room for it.
    pub(crate) fn waits_for_room(&self) -> bool {
        match (self.status, self.reason.as_deref()) {
            (Status::Queued, _)
            | (Status::Paused | Status::Blocked, Some("waiting_for_capacity")) => true,
            // One that is too large for all of them waits for something else.
            (Status::Blocked, Some("no_eligible_route")) => {
                let why = self.why.as_deref();
                why.and_then(crate::engine::compact_input_size).is_none()
            }
            _ => false,
        }
    }

    /// A person cancels a job or gives it up, so that is no work of a factory.
    fn worked(&self) -> bool {
        matches!(
            self.status,
            Status::Verified | Status::AlreadyPassing | Status::Failed | Status::Unanswered
        )
    }

    /// Whether somebody may have to look at it for a week after it ended.
    fn asks_after_its_end(&self) -> bool {
        matches!(self.status, Status::Failed | Status::AlreadyPassing)
            || self.identity.revises.is_some()
    }

    /// The run and the ledger can know more than the receipt of such a job. Any
    /// other is what its receipt says.
    fn in_hand(&self, ledger: &Ledger) -> bool {
        matches!(self.status, Status::Running | Status::Uncertain)
            || ledger.pending.contains_key(&self.run)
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
    // A charged review protects its intended writer until the queue worker
    // finishes, even between the reader join and the writer's live probe.
    // These hints never debit capacity or outlive the active consumer.
    reviewing: std::sync::Mutex<Map<String>>,
    agents: std::sync::Mutex<Agents>,
    // The shift goes on as another version, or in its next round, once its calls have ended.
    changing: AtomicBool,
    // Runs whose repository is not public anymore. GitHub is not asked again.
    closed: std::sync::Mutex<BTreeSet<String>>,
    // Receipts of jobs that wait, as long as their files stay the same. A shift looks at
    // all of them each time that it has a place free.
    open: std::sync::Mutex<Map<(Stamp, Entry)>>,
    // Parents split in this process, so a drain can wait for their children
    // without opening every waiting job again.
    splits: std::sync::Mutex<BTreeSet<String>>,
    unrouted: std::sync::Mutex<BTreeSet<String>>,
}

/// Which jobs of this shift have an agent, and how many may have one at once.
#[derive(Default)]
struct Agents {
    most: Option<usize>,
    runs: BTreeSet<String>,
    without: Map<Without>,
}

/// Why nobody works on a run just now.
#[derive(Clone, Copy, PartialEq)]
enum Without {
    /// Its last answer is only checked here.
    Checked,
    /// Its agent works on another job. It gets the next place.
    Busy,
    /// As many jobs as may at once have an agent. It goes on before a new one begins.
    Turn,
}

impl Agents {
    fn forget(&mut self, run: &str) {
        self.runs.remove(run);
        self.without.remove(run);
    }

    /// Whether this run may ask an agent now. Then it counts as one that has one.
    fn take(&mut self, run: &str) -> bool {
        let works = |other: &&String| *other != run && !self.without.contains_key(*other);
        let others = self.runs.iter().filter(works).count();
        let free = self.most.is_none_or(|most| others < most);
        match free {
            true => self.without.remove(run),
            false => self.without.insert(run.into(), Without::Turn),
        };
        free
    }
}

/// What tells a file from every one that was there before it. A save makes a new file.
#[derive(Clone, Copy, PartialEq)]
struct Stamp([i64; 6]);

impl Stamp {
    /// None right after a save. Some disks count in steps of two seconds, and the next file
    /// can get the number of the one before it.
    #[cfg(unix)]
    fn of(meta: &fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let age = meta.modified().ok()?.elapsed().ok()?;
        if age < Duration::from_secs(2) {
            return None;
        }
        let changed = [meta.ctime(), meta.ctime_nsec()];
        let saved = [meta.mtime(), meta.mtime_nsec()];
        let which = [meta.ino() as i64, meta.size() as i64];
        Some(Self([
            which[0], which[1], saved[0], saved[1], changed[0], changed[1],
        ]))
    }

    #[cfg(not(unix))]
    fn of(_: &fs::Metadata) -> Option<Self> {
        None
    }
}

/// The files that say how many jobs there are of each kind, as they look from outside.
#[derive(PartialEq)]
pub(crate) struct Marks(Vec<(PathBuf, Option<Stamp>)>);

/// A new job, a new state of one and a new shift all change these, and a look at them reads
/// no file. None right after a change, or if only a look at every job can tell.
pub(crate) fn marks(state: &Path) -> Option<Marks> {
    let q = Queue::new(state);
    let mut open = q.active_ids(false).ok()?;
    open.sort();
    let mark = |path: PathBuf| match path.symlink_metadata() {
        Ok(meta) => Some((path, Some(Stamp::of(&meta)?))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some((path, None)),
        Err(_) => None,
    };
    let files = ["counts.json", "worker.json"].map(|name| q.dir.join(name));
    let files = files.into_iter().chain([state.join(crate::store::LEDGER)]);
    let all = files.chain(open.iter().map(|id| q.receipt(id))).map(mark);
    all.collect::<Option<_>>().map(Marks)
}

impl<'a> Queue<'a> {
    pub(crate) fn new(state: &'a Path) -> Self {
        Self {
            state,
            dir: state.join("queue"),
            reviewing: Default::default(),
            agents: Default::default(),
            changing: Default::default(),
            closed: Default::default(),
            open: Default::default(),
            splits: Default::default(),
            unrouted: Default::default(),
        }
    }

    fn agents(&self) -> std::sync::MutexGuard<'_, Agents> {
        self.agents.lock().expect("runs and their agents")
    }

    /// Check an answer. Its agent has nothing to do meanwhile, so its place is
    /// free for another job.
    pub(crate) fn between_calls<T>(&self, run: &str, check: impl FnOnce() -> T) -> T {
        let checked = Without::Checked;
        self.agents().without.insert(run.into(), checked);
        let done = check();
        self.agents().without.remove(run);
        done
    }

    /// Wait a moment for an agent that is busy. Nobody works on the run meanwhile, so
    /// another job may begin with another agent.
    pub(crate) fn wait_for_agent(&self, run: &str, moment: Duration) {
        self.agents().without.insert(run.into(), Without::Busy);
        std::thread::sleep(moment);
        self.agents().without.remove(run);
    }

    /// Another job may have begun while this one had no agent. Then it waits until fewer
    /// of them have one than may at once, or until it has to stop anyway.
    pub(crate) fn take_turn(&self, run: &str, stops: impl Fn() -> Result<bool>) -> Result<()> {
        while !self.agents().take(run) && !stops()? {
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    fn is_checked(&self, run: &str) -> bool {
        self.agents().without.get(run) == Some(&Without::Checked)
    }

    /// Whether an agent works on this run or soon will, as far as this shift knows.
    fn has_agent(&self, run: &str) -> bool {
        let why = self.agents().without.get(run).copied();
        why.is_none_or(|why| why == Without::Turn)
    }

    pub(crate) fn project_writer(&self, run: &str, key: &str) {
        self.reviewing
            .lock()
            .expect("review projections")
            .insert(run.into(), key.into());
    }
}

fn validate_id(id: &str) -> Result<()> {
    identifier(id)?;
    ensure!(
        id.len() <= 94 && !id.bytes().any(|c| c.is_ascii_uppercase()),
        "expected lowercase queue ID of at most 94 characters"
    );
    Ok(())
}

/// Why a job ended with nothing done.
const PASSED: &str =
    "The check passed before anyone started. Write a check that fails without the change.";

/// What the tests of a change have to show.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Shows<'a> {
    /// A new one fails without it.
    New,
    /// They failed before already. They passed last on this commit, if that is known.
    Failing(Option<&'a str>),
    /// They are the first ones, and find faults that are put into the code.
    Faults,
}

pub(crate) struct Snapshot {
    pub(crate) mission: Mission,
    pub(crate) files: Map<String>,
    pub(crate) identity: Identity,
    /// The folder the files came from. A verified change lands there.
    pub(crate) root: PathBuf,
}

/// Where GitHub is asked about it before an account that is shared gets it.
fn origin(mission: &Mission, root: &Path) -> Option<(PathBuf, String)> {
    let named = || mission.source.at.clone().or_else(|| Source::of(root).at);
    mission.public.then(named).flatten()
}

/// A job makes a new file out of an empty one. So where it may write one that is not there yet,
/// it gets its files from a folder of its own, for as long as this is kept.
fn room_for_new(mission: &mut Mission) -> Result<Option<tempfile::TempDir>> {
    let new = |name: &String| !mission.root.join(name).exists();
    if !mission.writable.iter().any(new) {
        return Ok(None);
    }
    let text = |name: &String| {
        let text = match new(name) {
            true => String::new(),
            false => fs::read_to_string(mission.root.join(name))?,
        };
        Ok::<_, anyhow::Error>((name.clone(), text))
    };
    let files = mission.files.iter().map(text).collect::<Result<_>>()?;
    let room = tempfile::tempdir()?;
    crate::spec::materialize(room.path(), &files)?;
    mission.root = room.path().into();
    Ok(Some(room))
}

impl Snapshot {
    fn team_binding(&self, proof: &str) -> Result<String> {
        hash(&("team-job-v1", proof, &self.mission, &self.files))
    }

    pub(crate) fn capture(path: &Path, pool: &Pool) -> Result<Self> {
        let path = find(path)?;
        let parent = path.parent().context("missing parent")?;
        let mission: Mission = read(&path)?;
        mission.check_public(parent)?;
        Self::frozen(mission, parent, pool)
    }

    fn frozen(mission: Mission, parent: &Path, pool: &Pool) -> Result<Self> {
        Self::with_history(mission, parent, pool, None, None)
    }

    fn with_history(
        mut mission: Mission,
        parent: &Path,
        pool: &Pool,
        history: Option<(&str, &str)>,
        off: Option<&BTreeSet<String>>,
    ) -> Result<Self> {
        let root = mission.home(parent)?;
        mission.root = root.clone();
        let files = mission.snapshot(parent)?;
        if let Some((history, hint)) = history {
            improve::fit_history(&mut mission, &files, pool, history, hint, off)?;
        }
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
            origin: origin(&mission, &root),
            ..Identity::default()
        };
        Ok(Self {
            mission,
            files,
            identity,
            root,
        })
    }
}

impl Queue<'_> {
    /// What this shift says about its computers: which it keeps awake, and which
    /// have a full disk. The consumer lock, not a file left by an earlier
    /// process, says whether that is still true.
    fn computers(&self, active: bool, report: &mut Value) {
        for key in ["awake", "storage"] {
            if active && let Ok(row) = read::<Value>(&self.dir.join(format!("{key}.json"))) {
                report[key] = row;
            }
        }
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join("jobs").join(id)
    }
    fn receipt(&self, id: &str) -> PathBuf {
        self.path(id).join("receipt.json")
    }
    pub(crate) fn has_job(&self, id: &str) -> Result<bool> {
        validate_id(id)?;
        match self.path(id).symlink_metadata() {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    pub(crate) fn edit(&self) -> Result<File> {
        crate::again::ends_without(self.state);
        fs::create_dir_all(&self.dir)?;
        wait(&self.dir.join("edit.lock"))
    }
    pub(crate) fn paused(&self) -> Result<bool> {
        self.dir.join("paused").try_exists().map_err(Into::into)
    }
    /// Why new jobs wait, and until when. An end time in the past is over, even
    /// if the file is still there.
    pub(crate) fn hold(&self) -> Result<Option<Value>> {
        let path = self.dir.join("hold.json");
        if !path.try_exists()? {
            return Ok(None);
        }
        // A damaged request must not stop a factory.
        let Ok(hold) = read::<Value>(&path) else {
            return Ok(None);
        };
        let until = hold["until"].as_u64().unwrap_or(0);
        if until <= now() || hold["reason"].as_str() != Some("update") {
            return Ok(None);
        }
        // A pass that died cannot take its request back, and the clock may have been ahead then.
        if !crate::store::held(&self.state.join("upkeep.lock")) {
            return Ok(None);
        }
        Ok(Some(json!({"reason":"update","until":until})))
    }
    pub(crate) fn holding(&self) -> Result<bool> {
        Ok(crate::crashes::closed() || self.hold()?.is_some())
    }
    fn tell_hold(&self, report: &mut Value) -> Result<()> {
        match self.finishing() {
            finishing::Inventory::Known(jobs) if !jobs.is_empty() => {
                report["finishing"] = json!(jobs.len());
            }
            finishing::Inventory::Known(_) => {}
            finishing::Inventory::Unknown => {
                report["finishing_unknown"] = json!(true);
            }
        }
        if let Some(hold) = self.hold()? {
            report["hold"] = hold;
        }
        Ok(())
    }
    /// Whether the shift keeps what a newer Spool writes. It says so while it runs.
    pub(crate) fn speaks(&self) -> bool {
        self.dir.join("worker.json").exists()
    }
    pub(crate) fn stopping(&self) -> Result<bool> {
        self.dir.join("stop").try_exists().map_err(Into::into)
    }
    /// Read one snapshot: another shift can publish or clear the flag.
    fn stop_request(&self) -> Result<Option<Value>> {
        self.read_stop(read)
    }
    fn read_stop(&self, read: impl FnOnce(&Path) -> Result<Value>) -> Result<Option<Value>> {
        let path = self.dir.join("stop");
        match read(&path) {
            Ok(stop) => Ok(Some(stop)),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
    fn stop_says(&self, what: &str) -> Result<bool> {
        Ok(self.stop_request()?.is_some_and(|stop| stop[what] == true))
    }
    // Only the consumer that holds worker.lock can clear this flag at startup.
    // Legacy stops stored a bare true, which means drain to completion.
    pub(crate) fn checkpoint_requested(&self) -> Result<bool> {
        let changing = self.changing.load(Ordering::Acquire) || crate::service::last_calls();
        Ok(changing || self.stop_says("checkpoint")?)
    }
    /// Whether the shift should let a new one start while it finishes its jobs.
    fn hand_over_requested(&self) -> Result<bool> {
        self.stop_says("hand_over")
    }
    /// Tells the running shift to finish what it began. Needs `edit`.
    pub(crate) fn drain(&self, checkpoint: bool, hand_over: bool) -> Result<(bool, bool)> {
        let active = self.consumer_active()?;
        // A second stop can upgrade a drain but cannot revoke a checkpoint.
        let requested = active && (checkpoint || self.stop_says("checkpoint")?);
        if active {
            let hand_over = hand_over || self.hand_over_requested()?;
            let stop = json!({"checkpoint":requested,"hand_over":hand_over});
            save(&self.dir.join("stop"), &stop)?;
        }
        Ok((active, requested))
    }
    // A new consumer clears the worker stop flag. Keep an independent
    // generation so a slow discovery check cannot miss a stop/restart.
    pub(crate) fn stop_generation(&self) -> Result<u64> {
        if ENDED.load(Ordering::Acquire) > 0 {
            // A new one at each look, also for a loop that begins only now.
            return Ok(u64::MAX - ENDED.fetch_add(1, Ordering::AcqRel));
        }
        let path = self.dir.join("stop-generation.json");
        if path.try_exists()? {
            read(&path)
        } else {
            Ok(0)
        }
    }
    /// Take away the copies that a killed program had begun to make here. Nobody reads them, and
    /// to make one takes seconds.
    fn clear_halves(&self) {
        let old = |item: &fs::DirEntry| {
            item.file_name().to_string_lossy().starts_with(".tmp")
                && item.metadata().is_ok_and(|about| {
                    let age = about.modified().map(|at| at.elapsed().unwrap_or_default());
                    about.is_dir() && age.is_ok_and(|age| age > Duration::from_secs(3600))
                })
        };
        for folder in [&self.dir, &self.state.join("runs")] {
            let items = fs::read_dir(folder).into_iter().flatten().flatten();
            for item in items.filter(old) {
                let _ = fs::remove_dir_all(item.path());
            }
        }
    }
    // Probe the held lock itself. A PID or an old file is not a liveness signal.
    pub(crate) fn consumer_active(&self) -> Result<bool> {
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
    /// Whether a shift runs and has something to do. What nobody works on holds nothing up.
    pub(crate) fn at_work(&self) -> Result<bool> {
        let open =
            |e: &Entry| matches!(e.status, Status::Queued | Status::Running | Status::Paused);
        Ok(self.consumer_active()? && self.entries_at(None)?.0.iter().any(open))
    }
    pub(crate) fn get(&self, id: &str) -> Result<Entry> {
        self.get_at(id, None)
    }

    fn get_at(&self, id: &str, snapshot: Option<&Ledger>) -> Result<Entry> {
        validate_id(id)?;
        let (dir, receipt) = (self.path(id), self.receipt(id));
        let dir = match dir.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                bail!("there is no job called {id}")
            }
            found => found?,
        };
        let meta = receipt.symlink_metadata()?;
        ensure!(dir.is_dir() && meta.is_file(), "invalid queue receipt");
        let stamp = Stamp::of(&meta);
        let open = || self.open.lock().expect("open jobs");
        let known = open().get(id).filter(|(s, _)| Some(*s) == stamp).cloned();
        let mut e = match known {
            Some((_, e)) => e,
            None => {
                let e: Entry = read(&receipt)?;
                ensure!(
                    e.id == id
                        && e.run == format!("q-{id}")
                        && (e.identity.version == 1 || e.behind()),
                    "invalid submission"
                );
                // If it was saved between the look and the read, its stamp fits no file.
                match stamp.filter(|_| e.open()) {
                    Some(stamp) => open().insert(id.into(), (stamp, e.clone())),
                    None => open().remove(id),
                };
                e
            }
        };
        // A crash can leave the receipt at running. Settlement updates only
        // the bound run and ledger. Recover both the final route and debits
        // here so a settled claim cannot block discovery or be resumed.
        if (e.open() || e.status == Status::Abandoned)
            && let Some(rec) = self.record(&e)
            && rec.status == "abandoned"
            && match snapshot {
                Some(ledger) => !ledger.pending.contains_key(&e.run),
                None => !Ledger::load(self.state)?.pending.contains_key(&e.run),
            }
        {
            e.update_route(&rec);
            e.units = rec.units;
            // Somebody cancelled it, and the shift was killed before it wrote that down.
            let wish = self.wish(&e.run).filter(|wish| wish.exists());
            e.status = wish.map_or(Status::Abandoned, |_| Status::Cancelled);
            e.reason = None;
        }
        Ok(e)
    }
    /// The same for a list, where an open job counts as one that nobody can read if its folder
    /// is closed.
    fn usable(&self, id: &str, snapshot: Option<&Ledger>) -> Result<Entry> {
        let e = self.get_at(id, snapshot)?;
        ensure!(!e.open() || !self.shut(id), "its folder is closed");
        Ok(e)
    }
    /// Whether nothing can be written into the folder of this job, as into those of others.
    fn shut(&self, id: &str) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let closed = |path: &Path| {
                let path = std::ffi::CString::new(path.as_os_str().as_bytes());
                let all = libc::W_OK | libc::X_OK;
                // SAFETY: the path ends with a zero and lives as long as the call.
                path.is_ok_and(|path| unsafe { libc::access(path.as_ptr(), all) } != 0)
            };
            closed(&self.path(id)) && !closed(&self.dir.join("jobs"))
        }
        // The rights of a folder do not say that on Windows.
        #[cfg(not(unix))]
        {
            let _ = id;
            false
        }
    }
    fn entries(&self) -> Result<(Vec<Entry>, Vec<String>)> {
        self.entries_at(None)
    }

    // Share the status ledger across all rows. Live reads and admission
    // continue to check the current ledger when inspecting a settlement.
    fn entries_at(&self, snapshot: Option<&Ledger>) -> Result<(Vec<Entry>, Vec<String>)> {
        let dir = self.dir.join("jobs");
        let mut entries = Vec::new();
        let mut unreadable = Vec::new();
        let mut ids = Vec::new();
        if dir.try_exists()? {
            for item in fs::read_dir(dir)? {
                let item = item?;
                crate::io_counts::entry(false, false);
                let Ok(id) = item.file_name().into_string() else {
                    continue;
                };
                if validate_id(&id).is_err() {
                    continue;
                }
                // A link is no job, and a copy of its receipt could not tell.
                if item.file_type().is_ok_and(|kind| kind.is_dir()) {
                    ids.push(id);
                } else {
                    unreadable.push(id);
                }
            }
        }
        let found = copies::read(self, &ids, snapshot);
        for (id, entry) in ids.into_iter().zip(found) {
            // Never run a damaged submission or expose raw parser diagnostics.
            match entry {
                Ok(entry) => entries.push(entry),
                Err(_) => unreadable.push(id),
            }
        }
        Self::order(&mut entries);
        unreadable.sort();
        Ok((entries, unreadable))
    }

    fn order(entries: &mut [Entry]) {
        // Entries are large, so sort their keys and move each entry once.
        entries.sort_by_cached_key(|e| {
            let first = e.first.filter(|_| e.open());
            (Reverse((first, e.priority)), e.submitted_ns, e.id.clone())
        });
    }

    fn active_dir(&self) -> PathBuf {
        self.dir.join("active")
    }

    fn has_active_dir(&self) -> Result<bool> {
        match self.active_dir().symlink_metadata() {
            Ok(meta) => {
                ensure!(meta.is_dir(), "invalid active queue directory");
                Ok(true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    fn mark_active(dir: &Path, id: &str) -> Result<()> {
        let path = dir.join(id);
        match File::create_new(&path) {
            Ok(file) => {
                crate::io_counts::written(0);
                sync_file(&file)
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                ensure!(
                    path.symlink_metadata()?.is_file(),
                    "invalid active job marker"
                );
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Says that these jobs and plans are about to come. The caller holds edit.lock until
    /// they are there. Without a list of what is open the next shift makes one of all.
    pub(crate) fn expect<'a>(
        &self,
        jobs: impl Iterator<Item = &'a str>,
        plans: impl Iterator<Item = &'a str>,
    ) -> Result<()> {
        advance::inbox::expect(self, plans)?;
        if !self.has_active_dir()? {
            return Ok(());
        }
        let dir = self.active_dir();
        for id in jobs {
            Self::mark_active(&dir, id)?;
        }
        sync_directory(&dir)
    }

    // The caller holds edit.lock, so a publisher cannot miss the rebuild.
    fn init_active(&self) -> Result<()> {
        if self.has_active_dir()? {
            return Ok(());
        }
        let (jobs, unreadable) = self.entries()?;
        self.publish_active(&jobs, &unreadable)
    }

    fn publish_active(&self, jobs: &[Entry], unreadable: &[String]) -> Result<()> {
        let stage = tempfile::tempdir_in(&self.dir)?;
        for id in jobs
            .iter()
            .filter(|e| e.open())
            .map(|e| &e.id)
            .chain(unreadable)
        {
            Self::mark_active(stage.path(), id)?;
        }
        sync_directory(stage.path())?;
        rename(stage.path(), &self.active_dir())?;
        sync_directory(&self.dir)
    }

    fn forget_active(&self, id: &str) -> Result<()> {
        let dir = self.active_dir();
        match fs::remove_file(dir.join(id)) {
            Ok(()) => sync_directory(&dir),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    fn stale_active(&self, id: &str, receipt: &Result<Entry>) -> bool {
        match receipt {
            Ok(e) => e.status.finished(),
            Err(_) => matches!(self.path(id).symlink_metadata(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound),
        }
    }

    fn active_ids(&self, scheduling: bool) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        for item in fs::read_dir(self.active_dir())? {
            let item = item?;
            crate::io_counts::entry(scheduling, false);
            if let Ok(id) = item.file_name().into_string()
                && validate_id(&id).is_ok()
                && item.file_type()?.is_file()
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    pub(crate) fn active_entries(&self) -> Result<Vec<Entry>> {
        let ids = self.active_ids(true)?;
        let found = spread(&ids, |id| self.usable(id, None));
        let mut entries = Vec::new();
        let mut stale = Vec::new();
        for (id, receipt) in ids.into_iter().zip(found) {
            if self.stale_active(&id, &receipt) {
                stale.push(id);
            } else if let Ok(entry) = receipt {
                entries.push(entry);
            }
        }
        if !stale.is_empty() {
            let _edit = self.edit()?;
            for id in stale {
                let receipt = self.get(&id);
                if self.stale_active(&id, &receipt) {
                    if receipt.is_ok() {
                        self.invalidate_counts()?;
                    }
                    self.forget_active(&id)?;
                } else if let Ok(entry) = receipt {
                    entries.push(entry);
                }
            }
        }
        Self::order(&mut entries);
        Ok(entries)
    }

    /// The record of the run that a job has begun.
    fn record(&self, e: &Entry) -> Option<Record> {
        e.binding.as_ref()?;
        let path = run_dir(self.state, &e.run).ok()?.join("record.json");
        read::<Record>(&path)
            .ok()
            .filter(|rec| e.matches_record(rec))
    }

    fn view(&self, e: &Entry, ledger: &Ledger, active: bool) -> Result<Value> {
        let mut view = self.bare_view(e, ledger, active)?;
        self.count_notes(&mut view);
        Ok(view)
    }

    /// Only a count. A damaged notes file must not hide the whole queue.
    fn count_notes(&self, view: &mut Value) {
        if let Some(id) = view["id"].as_str()
            && let Ok(notes) = self.notes(id)
            && !notes.is_empty()
        {
            view["notes"] = json!(notes.len());
        }
    }

    /// What its agent asked, for a job that waits for the answer. Why it got this agent is of
    /// no use then.
    fn tell_question(&self, view: &mut Value) -> bool {
        let id = view["id"].as_str().filter(|_| view["reason"] == "asked");
        let asks = id.and_then(|id| crate::inbox::asks(self.state, id));
        let Some(asks) = asks else { return false };
        view["why"] = json!(format!("Its agent asks: {asks}"));
        true
    }

    /// A view that has not read the notes.
    fn bare_view(&self, e: &Entry, ledger: &Ledger, active: bool) -> Result<Value> {
        let mut view = serde_json::to_value(e)?;
        // The map answers for it. In a list of thousands it would only take time.
        view.as_object_mut().map(|row| row.remove("spent"));
        if e.passed_at_once() {
            view["why"] = json!(PASSED);
        }
        // The last shift left it, and without one nobody is busy.
        if !active && e.why.as_ref().is_some_and(|why| why.ends_with(work::BUSY)) {
            view.as_object_mut().map(|row| row.remove("why"));
        }
        view.as_object_mut().map(|row| row.remove("used"));
        view.as_object_mut().map(|row| row.remove("refused"));
        let tell = |view: &mut Value, used: Option<name::Use>| {
            if let Some(words) = used.and_then(|used| name::in_words(&used)) {
                view["uses"] = words;
            }
        };
        tell(&mut view, e.used.clone());
        // Only a call whose agent may still work is in there.
        let call = ledger.pending.get(&e.run);
        view["pending"] = json!(call.is_some());
        if e.lost_calls() || e.no_room() {
            // Who got it first, and why, says nothing about what it waits for now.
            view.as_object_mut().map(|row| row.remove("why"));
            let rec = self.record(e);
            let unsent = rec
                .as_ref()
                .and_then(|rec| rec.stopped_for("no_connection"));
            if let Some((_, worker)) = unsent.filter(|_| e.lost_calls()) {
                view["why"] = json!(format!(
                    "{worker} got no connection to its server, so nothing was sent and it cost \
                     nothing. Spool tries again by itself."
                ));
            }
            let waits = rec.as_ref().and_then(Record::waits_for);
            if let Some(waits) = waits {
                view["waiting_for"] = waits["waiting_for"].clone();
            }
            let until = rec.as_ref().and_then(|rec| rec.again_at());
            let until = until.or_else(|| waits?["until"].as_u64());
            if let Some(at) = until.filter(|at| *at > now()) {
                view["until"] = json!(at);
            }
        }
        after::tell(self, e, &mut view, Some(ledger));
        if !e.in_hand(ledger) {
            return Ok(view);
        }
        let record = self.record(e);
        if let Some(rec) = &record {
            let (writer, handoffs) = rec.route();
            view["writer"] = json!(writer);
            view["handoffs"] = json!(handoffs);
            view["units"] = json!(rec.units);
            tell(&mut view, writer.and_then(|id| rec.worked_with(id)));
        }
        if let Some(call) = call {
            view["units"] = json!(call.total_units);
        }
        if e.in_hand(ledger) && self.wish(&e.run).is_some_and(|wish| wish.exists()) {
            view["cancels"] = json!(true);
        }
        if e.status == Status::Running && (active || self.finishing().protects(&e.id)) {
            if let Some(calling) = record.as_ref().and_then(Record::open_call) {
                view["calling"] = calling;
            }
            return Ok(view);
        }
        // Without a record only the ledger can tell.
        let unclear = record.as_ref().map_or(call.is_some(), Record::unclear);
        if e.status == Status::Running {
            view["status"] = json!(if unclear { "uncertain" } else { "interrupted" });
            view["reason"] = json!(unclear.then_some("unconfirmed_dispatch"));
        }
        if unclear {
            if let Some(stage) = record.as_ref().and_then(Record::uncertain_stage) {
                view["stage"] = json!(stage);
            }
            if let Some(call) = call {
                view["until"] = json!(record.as_ref().map(|rec| call.end(rec)).or(call.until));
            }
        }
        Ok(view)
    }
    /// Every job with every field, or what somebody needs for the next step.
    fn summary(&self, all: bool, pool_path: &Path) -> Result<Value> {
        let edit = if !all && self.dir.is_dir() {
            self.edit().ok()
        } else {
            None
        };
        let ledger = Ledger::load(self.state)?;
        let active = self.consumer_active()?;
        let (entries, unreadable, index) = if edit.is_some() {
            self.compact_entries(&ledger)?
        } else {
            let (entries, unreadable) = self.entries_at(Some(&ledger))?;
            (entries, unreadable, None)
        };
        let mut counts = Map::new();
        let mut jobs = Vec::new();
        let mut units = 0u64;
        let views = spread(&entries, |e| self.bare_view(e, &ledger, active));
        for (e, view) in entries.iter().zip(views) {
            let view = view?;
            let key = view["status"].as_str().context("invalid receipt status")?;
            if !e.over_as_a_piece() {
                *counts.entry(key.into()).or_default() += 1;
            }
            units = units
                .checked_add(view["units"].as_u64().context("invalid units")?)
                .context("unit overflow")?;
            jobs.push(view);
        }
        let mut omitted = 0;
        if let Some(index) = index {
            omitted = index.add_omitted(&mut counts, &mut units)?;
        }
        drop(edit);
        let mut report = json!({"version":1,"paused":self.paused()?,"consumer_active":active,"stopping":active && self.stopping()?,"counts":counts,
            "units":units,"unreadable":unreadable});
        self.tell_hold(&mut report)?;
        report["jobs"] = Value::Array(jobs);
        let pool = read::<Pool>(pool_path).and_then(|pool| hash(&pool)).ok();
        advance::inbox::summarize(self, pool.as_deref(), &mut report, |id| {
            (!all)
                .then(|| self.get_at(id, Some(&ledger)).ok())
                .flatten()
                .map(|entry| self.bare_view(&entry, &ledger, active))
                .transpose()
        })?;
        if !all {
            brief(&mut report, omitted);
        }
        if let Some(still) = crate::still::told(self.state) {
            report["still"] = still;
        }
        // Only now is it clear which jobs are shown.
        for job in report["jobs"].as_array_mut().into_iter().flatten() {
            self.count_notes(job);
            if self.tell_question(job)
                && let Some(why) = job["why"].as_str()
            {
                job["why"] = json!(improve::line(why, show::CELL - 1));
            }
        }
        self.computers(active, &mut report);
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
        let (known, new) = (existing.identity.as_added(), identity.as_added());
        ensure!(
            existing.priority != priority
                || known.definition_sha256 != new.definition_sha256
                || known.input_sha256 == new.input_sha256,
            "the files of {id} changed since it was added. Use a new ID for work on them as they are now"
        );
        ensure!(
            existing.matches_submission(identity, priority),
            "ID belongs to a different submission, with another mission or priority. \
             Use a new ID"
        );
        // A crash can leave the receipt behind its run and reservation.
        let mut v = self.view(
            &existing,
            &Ledger::load(self.state)?,
            self.consumer_active()?,
        )?;
        v["duplicate"] = json!(true);
        v["accepted"] = json!(true);
        Ok(v)
    }

    /// Whether a person may give a job this name.
    fn free_name(&self, id: &str) -> Result<()> {
        validate_id(id)?;
        ensure!(!discover::reserved(id), "reserved discovery ID");
        if let Some(job) = split::owner(self, id) {
            bail!("a part of {job} has this name. Use a new ID");
        }
        Ok(())
    }

    /// What happens next to jobs that were just added.
    fn next(&self) -> Result<&'static str> {
        Ok(if self.paused()? {
            "The queue is paused. `spool queue resume` allows new jobs again."
        } else if self.consumer_active()? {
            "The shift that runs takes it."
        } else {
            "`spool queue work --all-in --live` starts a shift."
        })
    }

    fn add(&self, submission: Submission, pool: &Pool) -> Result<Value> {
        if let Some(limits) = &submission.limits {
            return graph::add(self, &submission, limits, pool);
        }
        let id = submission.id.as_deref().context("missing ID")?;
        self.free_name(id)?;
        let mission = submission.mission.as_ref().context("missing mission")?;
        let mut snapshot = Snapshot::capture(mission, pool)?;
        let identity = &snapshot.identity;
        for (expected, actual) in [
            (&submission.expect_input, &identity.input_sha256),
            (&submission.expect_pool, &identity.pool_sha256),
            (&submission.expect_definition, &identity.definition_sha256),
        ] {
            ensure!(
                expected.as_ref().is_none_or(|e| e == actual),
                "submission changed after inspection"
            );
        }
        after::wait_for(self, id, &submission.after, &mut snapshot, pool)?;
        // Only now, so that a job which is refused leaves no working copy behind.
        let workspace = if self.has_job(id)? {
            None
        } else {
            workspace::prepare(&submission, &snapshot.root)?
        };
        // A look adds nothing. The hash that it shows is for the same command again.
        if let Some(shown) = &workspace
            && submission.expect_workspace.is_none()
        {
            let summary = workspace::told(id, shown);
            return Ok(
                json!({"version":1, "id":id, "accepted":false, "workspace":shown, "summary":summary}),
            );
        }
        let mut job = self.publish(id.to_owned(), submission.priority, snapshot)?;
        if job["duplicate"] != true {
            let next = self.next()?;
            let next = job["why"].as_str().unwrap_or(next);
            let mut said = format!("{id} is in the queue. {next}");
            if let Some(made) = &workspace {
                said += &workspace::made(made);
            }
            job["summary"] = json!(said);
        }
        if let Some(workspace) = workspace {
            job["workspace"] = workspace;
        }
        Ok(job)
    }

    /// An open-ended job from the operator's own mission. Its test command
    /// must pass with the change and fail on the new tests without it. With no
    /// tests to extend, it must pass and leave less code than before. If it is `failing`
    /// already, the change needs no new test.
    pub(crate) fn improve(
        &self,
        id: &str,
        pool: &Pool,
        mission: &Path,
        (tests, shows): (&[String], Shows<'_>),
        note: &str,
        project: Option<([&Path; 3], Option<improve::Lot>, Option<u64>)>,
    ) -> Result<Value> {
        let path = find(mission)?;
        let mut mission: Mission = read(&path)?;
        // The loop of improvements has asked GitHub already.
        if project.is_none() {
            mission.check_public(path.parent().context("missing parent")?)?;
        }
        ensure!(
            (project.is_some() || !tests.is_empty())
                && tests.iter().all(|t| mission.writable.contains(t)),
            "choose test files the mission may write"
        );
        fs::create_dir_all(&self.dir)?;
        let original = self.path(id).join("source");
        let original = self
            .dir
            .canonicalize()?
            .join(original.strip_prefix(&self.dir)?);
        let text = |p: &Path| {
            Ok::<_, anyhow::Error>(p.to_str().context("expected a UTF-8 path")?.to_owned())
        };
        let mut verify = vec![
            text(&crate::upkeep::spool()?)?,
            "prove".into(),
            "--original".into(),
            text(&original)?,
        ];
        for (flag, value) in ["--project", "--at", "--memory"]
            .iter()
            .zip(project.iter().flat_map(|(paths, _, _)| paths))
        {
            verify.extend([(*flag).into(), text(value)?]);
        }
        for test in tests {
            verify.extend(["--test-file".into(), test.clone()]);
        }
        if tests.is_empty() {
            verify.push("--shorter".into());
        } else if let Some(seconds) = project.as_ref().and_then(|(_, _, seconds)| *seconds)
            && shows != Shows::Faults
        {
            verify.extend(["--parallel".into(), "--seconds".into(), seconds.to_string()]);
        }
        match shows {
            Shows::New => {}
            Shows::Failing(passed) => {
                verify.push("--failing".into());
                let passed = passed.into_iter();
                verify.extend(passed.flat_map(|at| ["--passed".into(), at.into()]));
            }
            Shows::Faults => verify.push("--planted".into()),
        }
        verify.push("--".into());
        verify.append(&mut mission.verify);
        mission.verify = verify;
        mission.verify_hints = crate::prove::hints();
        mission.verify_failure_line = None;
        // Allow two attempts with the change and two without it, even in serial fallback.
        let parallel = project.as_ref().and_then(|(_, _, seconds)| *seconds);
        let proof_ms = parallel.map_or(0, |seconds| 4000 * seconds + PROOF_SETUP_MS);
        mission.timeout_ms = mission
            .timeout_ms
            .saturating_mul(4)
            .max(proof_ms)
            .min(3_600_000);
        // Only the loop supplies optional history. A news job needs its whole note.
        mission.goal.push_str(note);
        // On the original files, prove always returns this hint before the first call.
        let hint = match (tests.is_empty(), shows) {
            (true, _) => "not-shorter",
            (_, Shows::Failing(_)) => "tests-fail",
            _ => "no-new-test",
        };
        let history = (project.is_some() && !note.is_empty()).then_some((note, hint));
        let parent = path.parent().context("missing parent")?;
        // The off switch is only a packing hint before this newly generated job
        // is frozen. Unknown or unreadable state keeps the static sizing rule.
        let off = history.and_then(|_| Ledger::off_snapshot(self.state));
        let root = mission.root.clone();
        let room = match project.is_some() {
            true => room_for_new(&mut mission)?,
            false => None,
        };
        let mut snapshot = Snapshot::with_history(mission, parent, pool, history, off.as_ref())?;
        if room.is_some() {
            snapshot.identity.origin = origin(&snapshot.mission, &root);
            snapshot.root = root;
        }
        snapshot.identity.trial = project.and_then(|(_, lot, _)| lot);
        self.publish(id.into(), 0, snapshot)
    }

    /// Add a job that Spool wrote itself. Its files are in a folder of its own, and what it
    /// changes belongs into `root`.
    pub(crate) fn hand_in(
        &self,
        id: &str,
        pool: &Pool,
        mission: Mission,
        parent: &Path,
        root: PathBuf,
    ) -> Result<Value> {
        fs::create_dir_all(&self.dir)?;
        let mut snapshot = Snapshot::frozen(mission, parent, pool)?;
        snapshot.root = root;
        self.publish(id.into(), 0, snapshot)
    }

    /// Whether a job of this family has not ended.
    pub(crate) fn unfinished_of(&self, family: &str) -> Result<bool> {
        let mut open = self.entries()?.0.into_iter();
        Ok(open.any(|entry| {
            let job = || self.stored_snapshot(&entry);
            !entry.status.finished() && job().is_ok_and(|job| job.mission.family == family)
        }))
    }

    pub(crate) fn unfinished(&self, id: &str) -> bool {
        read::<Entry>(&self.receipt(id)).is_ok_and(|e| !e.status.finished())
    }

    fn publish(&self, id: String, priority: u8, snapshot: Snapshot) -> Result<Value> {
        self.publish_if(id, priority, snapshot, None, None, || Ok(true))?
            .context("publication declined")
    }

    fn stored_snapshot(&self, entry: &Entry) -> Result<Snapshot> {
        let base = self.path(&entry.id);
        let path = base.join(after::mission(entry, &base));
        ensure!(path.symlink_metadata()?.is_file(), "invalid frozen mission");
        let mut mission: Mission = read(&path)?;
        let source = after::source(entry, &base);
        ensure!(
            mission.root == Path::new("source") && base.join(source).symlink_metadata()?.is_dir(),
            "invalid frozen source"
        );
        mission.root = source.into();
        let files = mission.snapshot(&base)?;
        mission.root = "source".into();
        mission.began = after::began(self, entry, &files);
        mission.gone = split::gone(self, entry, &files);
        // Older jobs did not keep it, and a worktree can be gone by now.
        let root = read(&base.join("root.json")).ok();
        let root = root.filter(|root: &PathBuf| root.is_dir());
        Ok(Snapshot {
            mission,
            files,
            identity: entry.identity.clone(),
            root: root.unwrap_or_else(|| ".".into()),
        })
    }

    fn frozen(&self, entry: &Entry) -> Result<Snapshot> {
        Ok(self.with_verifier(entry)?.0)
    }

    /// The same, with the files that its check reads.
    fn with_verifier(&self, entry: &Entry) -> Result<(Snapshot, Map<String>)> {
        let snapshot = self.stored_snapshot(entry)?;
        // One of its files that is gone changed too. Agents can ask about a job, and the names of
        // these files are not for them, so this says no more.
        let verifier = snapshot.mission.verifier(&self.path(&entry.id)).ok();
        let known = |verifier: &Map<String>| {
            let known = hash(&(&snapshot.mission, &snapshot.files, verifier));
            known.is_ok_and(|known| known == entry.identity.input_sha256)
        };
        let verifier = verifier
            .filter(known)
            .context("frozen mission or verifier changed")?;
        Ok((snapshot, verifier))
    }

    // A publication receipt can outlive its verifier. Reconstruct only the
    // mailbox link from the original pins and the frozen mission and files.
    pub(crate) fn reviewed(
        &self,
        id: &str,
        bind: impl FnOnce(&Identity, u64) -> Result<String>,
    ) -> Result<(Snapshot, u64, String)> {
        let entry = self.get(id)?;
        let revision = entry
            .identity
            .team_revision
            .filter(|r| *r > 0)
            .context("missing team revision")?;
        ensure!(
            entry.priority == 0 && entry.plan.is_none() && entry.grant_sha256.is_none(),
            "invalid team submission"
        );
        let mut snapshot = self.stored_snapshot(&entry)?;
        snapshot.identity.team_revision = None;
        let expected = snapshot
            .identity
            .team_sha256
            .take()
            .context("missing team binding")?;
        let proof = bind(&snapshot.identity, revision)?;
        ensure!(
            expected == snapshot.team_binding(&proof)?,
            "job belongs to another submission"
        );
        Ok((snapshot, revision, proof))
    }

    pub(crate) fn publish_reviewed(
        &self,
        id: &str,
        mut snapshot: Snapshot,
        proof: &str,
        revision: u64,
        existing: bool,
    ) -> Result<Value> {
        snapshot.identity.team_sha256 = Some(snapshot.team_binding(proof)?);
        snapshot.identity.team_revision = Some(revision);
        if existing {
            // Never recreate an accepted job from a missing receipt.
            self.duplicate(id, &snapshot.identity, 0)
        } else {
            self.publish(id.to_owned(), 0, snapshot)
        }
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
        let root = stage.path().join("source");
        snapshot.mission.place(&root, &snapshot.files)?;
        // Flush the frozen inputs before publishing the receipt, and the drive itself once.
        sync_tree(&root, &snapshot.files, sync_file)?;
        sync_directory(&root)?;
        save(&stage.path().join("root.json"), &snapshot.root)?;
        save(&stage.path().join("mission.json"), &snapshot.mission)?;
        if let Some(revision) = &snapshot.mission.revision {
            save(&stage.path().join("revision.json"), revision)?;
        }
        let run = format!("q-{id}");
        // This can wait in a shift, and `queue stop` needs the lock.
        let pending = Ledger::load(self.state)?.pending.contains_key(&run);
        // A concurrent producer can win publication while we stage.
        let _lock = self.edit()?;
        if self.path(&id).try_exists()? {
            return self.duplicate(&id, &identity, priority).map(Some);
        }
        ensure!(
            !pending && !run_dir(self.state, &run)?.try_exists()?,
            "run ID already in use"
        );
        if !admit()? {
            return Ok(None);
        }
        if let Some(g) = grant {
            save(&stage.path().join("grant.json"), g)?;
        }
        let mut e = Entry {
            id: id.clone(),
            identity,
            grant_sha256: grant.map(hash).transpose()?,
            plan,
            priority,
            first: None,
            run,
            submitted_ns: SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_nanos()
                .try_into()?,
            updated_at: now(),
            status: Status::Queued,
            units: 0,
            refused: 0,
            action: None,
            writer: None,
            used: None,
            handoffs: 0,
            binding: None,
            reason: None,
            candidate_sha256: None,
            old_tests_that_fail: vec![],
            learned: false,
            evidence_recorded: false,
            why: None,
            spent: Map::new(),
        };
        e.begin();
        save(&stage.path().join("receipt.json"), &e)?;
        if self.has_active_dir()? {
            let active = self.active_dir();
            Self::mark_active(&active, &id)?;
            sync_directory(&active)?;
        }
        let index = self.read_counts();
        rename(stage.path(), &self.path(&id))?;
        sync_directory(&self.dir.join("jobs"))?;
        if let Some(index) = index {
            self.save_counts(index)?;
        }
        after::instead(self, &e)?;
        let mut result = serde_json::to_value(&e)?;
        after::tell(self, &e, &mut result, None);
        result["duplicate"] = json!(false);
        result["accepted"] = json!(true);
        Ok(Some(result))
    }
    fn check_verified(&self, e: &Entry) -> Result<()> {
        ensure!(!e.passed_at_once(), PASSED);
        ensure!(e.status == Status::Verified, "the job is not verified");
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

    /// Cancel a job that no agent has begun. Returns whether it was one, because a worker can
    /// take it after whoever asks for this has looked.
    fn take_back(&self, id: &str) -> Result<bool> {
        let _lock = self.edit()?;
        let entry = self.get(id)?;
        let waits = entry.unbegun() && self.idle(&entry)?;
        if waits {
            self.controlled(id, false)?;
        }
        Ok(waits)
    }

    fn control(&self, id: &str, retry: bool) -> Result<Value> {
        let _lock = self.edit()?;
        self.controlled(id, retry)
    }

    fn controlled(&self, id: &str, retry: bool) -> Result<Value> {
        let mut told = self.control_one(id, retry)?;
        let parts = split::control(self, id, retry)?;
        if !parts.is_empty() {
            told["parts"] = json!(parts);
        }
        if !retry {
            let behind = after::behind(self, id)?;
            if !behind.is_empty() {
                told["behind"] = json!(behind);
            }
        }
        Ok(told)
    }

    fn control_one(&self, id: &str, retry: bool) -> Result<Value> {
        let mut e = self.get(id)?;
        if retry {
            let back = e.status == Status::Cancelled && can_return(self.state, id);
            let large = |why| crate::engine::compact_input_size(why).is_some();
            // One that was split and tried again says only that it is split.
            let size_blocked = e.status == Status::Blocked
                && e.reason.as_deref() == Some("no_eligible_route")
                && (split::marked(&e) || e.why.as_deref().is_some_and(large));
            ensure!(
                e.status == Status::Held || back || size_blocked,
                "only a held job can be tried again, a cancelled one that had not begun, or one \
                 blocked because it is too large. One that waits goes on with spool queue work, \
                 one that has ended needs a new ID"
            );
        } else {
            ensure!(e.open(), "only a job that has not ended can be cancelled");
        }
        if !self.idle(&e)? {
            ensure!(!retry, "its agent may still work");
            let asked = self.wish(&e.run).is_some_and(|wish| wish.exists());
            ensure!(
                asked || self.works_on(&e)?,
                "its agent may still work, and no shift runs that could end it"
            );
            return self.drop_soon(&e);
        }
        // A shift can die between the end of a run and its receipt.
        ensure!(
            retry || e.status != Status::Running || self.record(&e).is_none_or(|rec| rec.open()),
            "its run has ended already, the next shift records it"
        );
        if !retry {
            return Ok(serde_json::to_value(self.give_up(&e, None)?)?);
        }
        // Whoever wanted to drop it earlier has changed their mind.
        let _ = self.wish(&e.run).map(fs::remove_file);
        let old = e.clone();
        if e.lost_calls() {
            let dir = run_dir(self.state, &e.run)?;
            let _lock = lock(&dir.join("lock"))?;
            let mut rec = self.record(&e).context("run changed")?;
            rec.event(&dir, RETRY, json!({}))?;
        }
        e.begin();
        // What stopped it is repaired, as far as anybody knows.
        e.why = None;
        self.save_receipt(&old, &e)?;
        advance::inbox::expect(self, e.plan.as_deref().into_iter())?;
        Ok(serde_json::to_value(e)?)
    }

    /// Whether this job was added on the other computer that shares this queue.
    fn came_from_elsewhere(&self, id: &str) -> bool {
        read::<BTreeSet<String>>(&self.dir.join(ELSEWHERE)).is_ok_and(|all| all.contains(id))
    }

    /// Nobody comes back for these jobs, so they are like all others here.
    pub(crate) fn keep_all(&self) -> Result<()> {
        let list = self.dir.join(ELSEWHERE);
        if list.try_exists()? {
            let _edit = self.edit()?;
            fs::remove_file(list)?;
        }
        Ok(())
    }

    /// Put a job before all others that wait, or back where it was.
    fn put_first(&self, id: &str, back: bool) -> Result<Value> {
        let _lock = self.edit()?;
        let old = self.get(id)?;
        ensure!(
            old.waits(),
            "only a job that waits has a place in line. A held one gets it back with spool \
             queue retry"
        );
        let mut e = old.clone();
        if back {
            ensure!(e.first.is_some(), "nobody put it first");
            e.first = None;
        } else {
            let since = SystemTime::now().duration_since(UNIX_EPOCH)?;
            e.first = Some(since.as_nanos().try_into()?);
        }
        self.save_receipt(&old, &e)?;
        split::pass_on(self, id, None)?;
        after::pass_on(self, &e, old.first)?;
        Ok(serde_json::to_value(e)?)
    }

    /// The file that drops a job as soon as nobody works on it. The agent that
    /// works on it is ended for that.
    pub(crate) fn wish(&self, run: &str) -> Option<PathBuf> {
        let receipt = self.receipt(run.strip_prefix("q-")?);
        Some(receipt.with_file_name("cancel"))
    }

    fn drop_soon(&self, e: &Entry) -> Result<Value> {
        fs::write(self.wish(&e.run).context("not a run of a job")?, b"")?;
        let works = self.works_on(e)?;
        let lost = Ledger::load(self.state)?.pending.remove(&e.run);
        let left = lost.filter(|_| !works).map(|call| {
            let end = self.record(e).map(|rec| call.end(&rec));
            end.or(call.until).unwrap_or(0).saturating_sub(now())
        });
        let when = match left.map(|seconds| seconds.div_ceil(60)) {
            Some(minutes) => format!(
                "Nobody can tell whether its agent still works. The job is cancelled once that \
                 has surely ended, in {} at the latest",
                crate::trace::many(minutes.max(1), "minute")
            ),
            None => "Its agent ends within a few seconds, and then the job is cancelled. On \
                     another computer that can take a minute, or with a worker of an older \
                     version as long as the call may take. Tests that run just now finish first"
                .into(),
        };
        let mut told = serde_json::to_value(e)?;
        told["cancels"] = json!(when);
        Ok(told)
    }

    /// Cancel a job that somebody dropped while its agent worked, now that nobody
    /// works on it. A result that came first stays.
    fn dropped(&self, e: Entry) -> Result<Entry> {
        let Some(wish) = self.wish(&e.run).filter(|wish| wish.exists()) else {
            return Ok(e);
        };
        if e.status == Status::Uncertain {
            return Ok(e);
        }
        let e = if e.open() {
            let _lock = self.edit()?;
            self.give_up(&e, None)?
        } else {
            e
        };
        fs::remove_file(wish)?;
        Ok(e)
    }

    /// Whether a shift works on a job, as far as anybody can tell.
    pub(crate) fn works_on(&self, e: &Entry) -> Result<bool> {
        Ok(e.status == Status::Running
            && (self.consumer_active()? || self.finishing().protects(&e.id)))
    }

    /// Whether surely nobody works on a job. A shift that died has left it at
    /// running.
    fn idle(&self, e: &Entry) -> Result<bool> {
        let works = self.works_on(e)?;
        Ok(!works && !Ledger::load(self.state)?.pending.contains_key(&e.run))
    }

    /// Cancel such a job and the run it has begun. The caller holds the edit lock.
    fn give_up(&self, e: &Entry, why: Option<&str>) -> Result<Entry> {
        let old = e;
        let mut e = e.clone();
        if e.status != Status::Running {
            // What it waited for. Only the reason for an agent that began stays.
            e.why = None;
        }
        if self.record(&e).is_some() {
            let dir = run_dir(self.state, &e.run)?;
            let _lock = lock(&dir.join("lock"))?;
            let mut rec = self.record(&e).context("run changed")?;
            if rec.open() {
                rec.abandon(self.state, &dir)?;
            }
            // Only now it says what a call took that broke off.
            e.update_route(&rec);
            e.units = rec.units;
        }
        e.set(Status::Cancelled, why);
        self.save_receipt(old, &e)?;
        Ok(e)
    }
}

/// The same for a job in a report, where its state can say more than its receipt.
pub(crate) fn finished(job: &Value) -> bool {
    serde_json::from_value(job["status"].clone()).is_ok_and(Status::finished)
}

/// Whether a job in a report belongs to this version of the pool. The next shift takes
/// every open one along, but for those that were approved for the pool as it was.
pub(crate) fn of_pool(job: &Value, pool: &Value) -> bool {
    let pins = ["plan", "grant_sha256", "team_sha256"];
    job["pool_sha256"] == *pool || !finished(job) && pins.iter().all(|pin| job[*pin].is_null())
}

/// The command that shows what passed last, while somebody has only a few such jobs and may not
/// know it yet. What the loop makes has its own way into the project.
pub(crate) fn passed(jobs: &Value, counts: &Value) -> Option<String> {
    let jobs = jobs.as_array().into_iter().flatten();
    let own = jobs.filter(|job| job["status"] == "verified" && job["priority"] == 0);
    let last = own.max_by_key(|job| job["updated_at"].as_u64())?;
    let few = counts["verified"].as_u64().is_some_and(|n| n <= 3);
    let id = last["id"].as_str().filter(|_| few)?;
    Some(format!("spool queue patch {id}"))
}

/// Leaves every job that is not finished and the latest that are, each with what
/// tells what to do about it.
fn brief(report: &mut Value, omitted: usize) {
    let Value::Array(mut jobs) = report["jobs"].take() else {
        return;
    };
    let ended = |job: &Value| finished(job).then(|| job["updated_at"].as_u64().unwrap_or(0));
    let older = omitted + show::latest(&mut jobs, ended);
    if older > 0 {
        report["older"] = json!(older);
        report["more"] = json!("spool queue status --all");
    }
    // That can be a line for each agent, so a list only says where it is.
    let told = |job: &Value| job["status"] == "blocked" || job["reason"] == "execution_error";
    if older == 0 && jobs.iter().any(told) {
        report["more"] = json!("spool queue status ID");
    }
    // A terminal cuts a long table, so what still needs somebody comes first.
    jobs.sort_by_key(finished);
    if report["more"].is_null()
        && let Some(patch) = passed(&json!(jobs), &report["counts"])
    {
        report["more"] = json!(patch);
    }
    for job in &mut jobs {
        let mut row = show::pick(
            job,
            &[
                "id",
                "status",
                "reason",
                "after",
                "waiting_for",
                "until",
                "stage",
                "writer",
                "calling",
                "notes",
                "units",
                "updated_at",
                "plan",
                "revises",
            ],
        );
        // What it waits for, in one line. A reason says more than who got it.
        if !finished(job)
            && let Some(why) = job["why"].as_str()
        {
            if job["reason"].is_null() {
                row["why"] = json!(improve::line(why, show::CELL - 1));
            } else if job["reason"] == "no_eligible_route"
                && let Some(size) = crate::engine::compact_input_size(why)
            {
                row["why"] = json!(size);
            }
        }
        *job = row;
    }
    report["jobs"] = Value::Array(jobs);
}

/// Every job, or only one. Beside each is its state as its run and the ledger know it,
/// which can be more than its receipt says.
pub(crate) fn jobs(
    state: &Path,
    ledger: &Ledger,
    only: Option<&str>,
) -> Result<Vec<(Entry, String)>> {
    let q = Queue::new(state);
    let entries = match only {
        Some(id) => vec![q.get_at(id, Some(ledger))?],
        None => q.entries_at(Some(ledger))?.0,
    };
    let active = q.consumer_active()?;
    let known = spread(&entries, |e| -> Result<_> {
        let row = match e.in_hand(ledger) {
            true => q.bare_view(e, ledger, active)?["status"].take(),
            false => json!(e.status),
        };
        Ok(row.as_str().context("invalid receipt status")?.to_owned())
    });
    let rows = entries.into_iter().zip(known);
    rows.map(|(e, state)| Ok((e, state?))).collect()
}

/// A name for the job that does another one again. The app makes the same.
pub(crate) fn next_name(state: &Path, id: &str) -> String {
    let first = first_name(id);
    let first = match first.strip_prefix("find-") {
        Some(hash) if discover::reserved(first) => format!("repair-{}", &hash[..8]),
        _ => first[..first.len().min(88)].into(),
    };
    let jobs = state.join("queue/jobs");
    let mut names = (2..).map(|n| format!("{first}-r{n}"));
    names
        .find(|name| !jobs.join(name).exists())
        .expect("a name")
}

/// The name of a job without the number of its try.
pub(crate) fn first_name(id: &str) -> &str {
    match id.rsplit_once("-r") {
        Some((first, n)) if n.parse::<u32>().is_ok() => first,
        _ => id,
    }
}

/// So many jobs that are over a report lists at most. The app takes no answer
/// above 32 MiB, and a factory that never rests gets there in weeks.
const LISTED: usize = 10_000;
/// How long a hand-over waits for the old shift to let go.
const HAND_OVER: Duration = Duration::from_secs(60);

/// From when on jobs that ended are among the last so many, and how many ended before.
fn latest(mut ended: Vec<u64>, most: usize) -> (u64, usize) {
    ended.sort_unstable();
    let from = ended.len().checked_sub(most).map_or(0, |n| ended[n]);
    (from, ended.partition_point(|at| *at < from))
}

/// Keep historical receipts from an older pool revision out of the current
/// backlog. List jobs only when explicitly requested, and of those that are over
/// only what changed since then. Beside the report are the others that somebody
/// may have to look at.
/// Files that a job still in line or at work may change.
pub(crate) fn busy_files(state: &Path) -> BTreeSet<String> {
    let mut files = BTreeSet::new();
    let dir = state.join("queue").join("jobs");
    let Ok(items) = fs::read_dir(&dir) else {
        return files;
    };
    for item in items.flatten() {
        let path = item.path();
        if !item.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let receipt = path.join("receipt.json");
        let mission = path.join("mission.json");
        if !receipt.symlink_metadata().is_ok_and(|m| m.is_file())
            || !mission.symlink_metadata().is_ok_and(|m| m.is_file())
        {
            continue;
        }
        let Ok(receipt) = read::<Value>(&receipt) else {
            continue;
        };
        let open = matches!(
            receipt["status"].as_str(),
            Some("queued" | "running" | "paused" | "blocked" | "held" | "uncertain")
        );
        if !open {
            continue;
        }
        if let Ok(mission) = read::<Value>(&mission)
            && let Some(writable) = mission["writable"].as_array()
        {
            files.extend(
                writable
                    .iter()
                    .filter_map(|f| f.as_str().map(str::to_owned)),
            );
        }
    }
    files
}

/// What the inbox says of plans. One that cannot be read says nothing there.
pub(crate) fn stopped_plans(state: &Path, pool: Option<&str>) -> Map<Value> {
    advance::inbox::stopped(&Queue::new(state), pool).unwrap_or_default()
}

pub(crate) fn activity(
    state: &Path,
    ledger: &Ledger,
    pool_hash: &str,
    since: Option<u64>,
    last: bool,
) -> Result<(Value, Vec<Value>)> {
    let q = Queue::new(state);
    let known = match q.known(ledger, since, last) {
        Some(known) => known,
        None => {
            let (entries, unreadable) = q.entries_at(Some(ledger))?;
            counts::Known::all(entries, unreadable)
        }
    };
    let (entries, unreadable) = (known.entries, known.unreadable);
    let active = q.consumer_active()?;
    let mut counts = Map::<usize>::new();
    let mut units = 0_u64;
    let mut other_pending = 0;
    let mut last_verified = None;
    let mut last_finished = known.last_finished;
    let mut all_counts = Map::<usize>::new();
    // Smaller pieces that ended. They are listed like any job, and none of the counts has them.
    let mut pieces = 0;
    let mut jobs = Vec::new();
    let over = |e: &Entry| e.closed() && !e.in_hand(ledger);
    let ended = entries.iter().filter(|e| over(e)).map(|e| e.updated_at);
    let ended: Vec<_> = ended.collect();
    let not_read: usize = known.rest.values().flat_map(|s| s.statuses.values()).sum();
    let too_many = (ended.len() + not_read).saturating_sub(LISTED);
    let (from, mut older) = latest(ended, LISTED);
    if not_read > 0 {
        // All that are not read ended before `since`.
        older = too_many;
    }
    for (pool, sums) in &known.rest {
        pieces += sums.pieces.values().sum::<usize>();
        let whole = sums.statuses.iter().map(|(status, n)| {
            let pieces = sums.pieces.get(status).copied().unwrap_or(0);
            (status, n.saturating_sub(pieces))
        });
        for (status, n) in whole.filter(|(_, n)| *n > 0) {
            *all_counts.entry(status.clone()).or_default() += n;
            if pool == pool_hash {
                *counts.entry(status.clone()).or_default() += n;
            }
        }
        if pool == pool_hash {
            units += sums.units;
            last_verified = sums.last_verified;
        }
    }
    let ended = entries.iter().filter(|e| last && e.status.finished());
    let ended: BTreeSet<_> = ended.map(counts::ended).collect();
    let last: BTreeSet<_> = ended.iter().take(LAST).map(|(.., id)| id).collect();
    let listed = |e: &Entry| {
        last.contains(&e.id) || since.is_some_and(|at| !over(e) || e.updated_at >= at.max(from))
    };
    let lately = now().saturating_sub(crate::inbox::WEEK);
    let asks = |e: &Entry| e.open() || e.asks_after_its_end() && e.updated_at > lately;
    let mut asking = vec![];
    let rows = spread(&entries, |e| {
        if listed(e) || asks(e) || e.in_hand(ledger) {
            q.view(e, ledger, active)
        } else {
            Ok(json!({"status":e.status,"units":e.units}))
        }
    });
    for (e, row) in entries.iter().zip(rows) {
        let row = row?;
        if e.worked() {
            last_finished = last_finished.max(Some(e.updated_at));
        }
        let status = row["status"].as_str().context("invalid receipt status")?;
        let counts_too = !e.over_as_a_piece();
        if counts_too {
            *all_counts.entry(status.into()).or_default() += 1;
        } else {
            pieces += 1;
        }
        // The next shift takes the others along to its pool.
        if e.identity.pool_sha256 == pool_hash || e.open() && !e.pinned() {
            if counts_too {
                *counts.entry(status.into()).or_default() += 1;
            }
            units = units
                .checked_add(row["units"].as_u64().context("invalid units")?)
                .context("unit overflow")?;
            if status == "verified" && counts_too {
                last_verified = last_verified.max(Some(e.updated_at));
            }
        } else if e.open() {
            other_pending += 1;
        }
        if listed(e) {
            jobs.push(row);
        } else if asks(e) {
            asking.push(row);
        }
    }
    let mut skipped = Map::new();
    let plans = advance::inbox::Inbox::default().ready(&q, pool_hash, &mut skipped)?;
    let mut report = json!({
        "counts":counts, "all_counts":all_counts, "units":units, "paused":q.paused()?, "consumer_active":active,
        "kept":crate::service::kept_queue(state, q.stop_generation()?),
        "stopping":active && q.stopping()?, "ready_plans":plans.len(), "last_verified_at":last_verified,
        "last_finished_at":last_finished,
        "other_pool_pending":other_pending + skipped.len(), "unreadable":unreadable.len()
    });
    if pieces > 0 {
        report["pieces"] = json!(pieces);
    }
    q.tell_hold(&mut report)?;
    q.computers(active, &mut report);
    report["jobs"] = Value::Array(jobs);
    let day = now().saturating_sub(86_400);
    let away = improve::away(state).into_iter();
    let away = away.filter(|a| a.status == "running" || a.at() > day);
    report["away"] = away.map(|a| a.view()).collect();
    if since.is_some() && older > 0 {
        report["older"] = json!(older);
        report["more"] = json!("spool queue status --all");
    }
    Ok((report, asking))
}

/// Whether a job can go back in line after somebody cancelled it. One that never
/// began is as it was. The improvement loop goes on without its own.
pub(crate) fn can_return(state: &Path, id: &str) -> bool {
    let began = run_dir(state, &format!("q-{id}")).is_ok_and(|dir| dir.exists());
    !began && improve::origin(&improve::loops(state), id).is_none()
}

/// Whether somebody has put this job before all others.
pub(crate) fn is_first(state: &Path, id: &str) -> bool {
    let job = Queue::new(state).get(id);
    job.is_ok_and(|entry| entry.first.is_some())
}

/// The options of the shift in which a job began, if that is known.
pub(crate) fn first_options(state: &Path, id: &str) -> Option<Vec<String>> {
    work::began_with(&Queue::new(state).get(id).ok()?)
}

/// Whether a job still has a place in line.
pub(crate) fn in_line(state: &Path, id: &str) -> bool {
    let job = Queue::new(state).get(id);
    job.is_ok_and(|entry| entry.waits())
}

/// A job that was queued for an answer waits for the person again.
pub(crate) fn wait_asked(state: &Path, id: &str) -> Result<()> {
    let queue = Queue::new(state);
    let _lock = queue.edit()?;
    let mut entry = queue.get(id)?;
    if entry.status == Status::Queued {
        let old = entry.clone();
        entry.set(Status::Held, Some("asked"));
        queue.save_receipt(&old, &entry)?;
    }
    Ok(())
}

/// The job that asked has its answer, so it goes on. A crash can come between the two.
pub(crate) fn answered(state: &Path, id: &str) -> Result<()> {
    let queue = Queue::new(state);
    let waits = |e: &Entry| e.status == Status::Held && e.reason.as_deref() == Some("asked");
    if waits(&queue.get(id)?) {
        let _lock = queue.edit()?;
        let old = queue.get(id)?;
        if waits(&old) {
            let mut entry = old.clone();
            entry.set(Status::Queued, None);
            queue.save_receipt(&old, &entry)?;
        }
    }
    Ok(())
}

pub fn run(command: Command, state: &Path, pool_path: &Path) -> Result<Value> {
    let queue = Queue::new(state);
    match command {
        Command::Stop {
            checkpoint,
            hand_over,
        } => {
            let edit = queue.edit()?;
            let generation = queue
                .stop_generation()?
                .checked_add(1)
                .context("stop count overflow")?;
            save(&queue.dir.join("stop-generation.json"), &generation)?;
            let (active, requested) = queue.drain(checkpoint, hand_over)?;
            drop(edit);
            let mut result =
                json!({"version":1,"stop_requested":active,"discovery_generation":generation});
            if checkpoint || requested {
                result["checkpoint"] = json!(requested);
            }
            if active && hand_over {
                // It may still have to end a look for new work.
                let began = Instant::now();
                // A new shift that is already there took the request away.
                let waits = || {
                    Ok::<_, anyhow::Error>(queue.consumer_active()? && queue.hand_over_requested()?)
                };
                while waits()? && began.elapsed() < HAND_OVER {
                    thread::sleep(Duration::from_millis(20));
                }
                let free = !waits()?;
                let jobs = queue.known_finishing();
                let safe = free && jobs.is_ok();
                result["handed_over"] = json!(safe);
                if jobs.is_err() {
                    result["finishing_unknown"] = json!(true);
                }
                result["summary"] = json!(match (free, jobs) {
                    (true, Ok(jobs)) => {
                        let jobs = crate::trace::many(jobs.len() as u64, "job");
                        format!("You can start the queue again now. The old shift finishes {jobs}.")
                    }
                    (true, Err(why)) => {
                        format!("The old shift let go of the queue, but {why}.")
                    }
                    (false, _) => "The queue lets go once its look for new work is over.".into(),
                });
                return Ok(result);
            }
            result["summary"] = json!(match (active, requested) {
                (false, _) =>
                    "No queue is running now. If spool service or spool improve was going to \
                     start one, it no longer does.",
                (_, true) => "The queue ends after the calls that run. Start it again to go on.",
                _ => "The queue ends after the jobs that run.",
            });
            Ok(result)
        }
        Command::Again => crate::again::all(state),
        Command::Work(opts) if opts.background => {
            crate::again::background(state, crate::again::SHIFT, opts.for_seconds, opts.wait)
        }
        Command::Pause | Command::Resume => {
            let pause = matches!(command, Command::Pause);
            let _lock = queue.edit()?;
            let flag = queue.dir.join("paused");
            if pause {
                save(&flag, &true)?;
            } else if flag.try_exists()? {
                fs::remove_file(flag)?;
                sync_directory(&queue.dir)?;
            }
            Ok(json!({"version":1,"paused":pause}))
        }
        Command::Status { id: None, all } => queue.summary(all, pool_path),
        Command::Status { id: Some(id), .. } => {
            let active = queue.consumer_active()?;
            let mut view = queue.view(&queue.get(&id)?, &Ledger::load(state)?, active)?;
            view["consumer_active"] = json!(active);
            view["stopping"] = json!(active && queue.stopping()?);
            if queue.tell_question(&mut view) {
                view["more"] = json!("spool inbox");
            }
            if let Some(parts) = split::parts(&queue, &id)? {
                let used = parts.values().filter_map(|part| part["units"].as_u64());
                view["units"] = json!(used.sum::<u64>());
                view["parts"] = json!(parts);
            }
            if view["status"] == "failed" {
                // Only its log says what went wrong.
                view["more"] = json!(format!("spool trace q-{id}"));
            }
            Ok(view)
        }
        Command::Cancel { id } => queue.control(&id, false),
        Command::First { id, back } => queue.put_first(&id, back),
        Command::CancelPlan { id } => advance::inbox::cancel(&queue, &id),
        Command::Retry { id } => queue.control(&id, true),
        Command::Note { id, text } => queue.add_note(&id, &text.map_or_else(notes::stdin, Ok)?),
        Command::Notes { id } => queue.note_report(&id),
        Command::Describe { id } => {
            let entry = queue.get(&id)?;
            let m = queue.frozen(&entry).map_err(|why| {
                let which = work::changed_files(&queue, &entry);
                which.map_or(why, |which| anyhow::anyhow!(which))
            });
            let m = m?.mission;
            Ok(json!({
                "version":1, "id":id, "family":m.family, "goal":m.goal,
                "files":m.files, "writable":m.writable, "resources":m.allow_resources,
                "attempts":m.attempts, "budget":m.budget, "guards":m.guards.len()
            }))
        }
        Command::Patch { id, json } => {
            let e = queue.get(&id)?;
            queue.check_verified(&e)?;
            let mission = queue.path(&id).join("mission.json");
            if json {
                // Use the same locked reconstruction as Git export. A consuming
                // agent needs only the verified changes, never read-only inputs.
                let (before, after) = patch::verified(state, &mission, &e.run)?;
                ensure!(
                    Some(hash(&after)?) == e.candidate_sha256,
                    "job candidate changed"
                );
                let edits = edits_between(&before, &after);
                ensure!(!edits.is_empty(), "no change to export");
                return Ok(json!({
                    "version":1, "id":id, "input_sha256":e.identity.input_sha256,
                    "candidate_sha256":e.candidate_sha256, "edits":edits
                }));
            }
            let root = queue.stored_snapshot(&e)?.root;
            patch::emit(state, &mission, &e.run, &root)?;
            Ok(Value::Null)
        }
        cmd => {
            let pool: Pool = read(pool_path)?;
            pool.validate()?;
            match cmd {
                Command::Discover(options) => discover::run(&queue, &pool, pool_path, options),
                Command::Repair(options) => {
                    discover::repair::run(&queue, &pool, pool_path, options)
                }
                Command::Advance(options) => advance::run(&queue, &pool, pool_path, options),
                Command::Add(s) if s.group.is_some() => group::plan(&s),
                Command::Add(s) => {
                    let mut row = queue.add(s, &pool)?;
                    // Whoever pastes the command is where this one was typed.
                    let name = std::env::current_dir()
                        .map(|here| crate::service::naming(pool_path, &here))
                        .unwrap_or_default();
                    if let Some(said) = row["summary"].as_str() {
                        row["summary"] = json!(said.replace("`spool ", &format!("`spool {name}")));
                    }
                    Ok(row)
                }
                Command::Revise {
                    job,
                    id,
                    pull: Some(number),
                    repo,
                    text,
                } => {
                    let text = crate::words::heard(&text.unwrap_or_default(), state);
                    let asked = queue.asked(&job, number, repo.as_deref(), &text)?;
                    let mut row = queue.revise(&job, id, &asked.text, &pool)?;
                    row["pull"] = asked.told;
                    Ok(row)
                }
                Command::Revise { job, id, text, .. } => {
                    let heard = |text: String| Ok(crate::words::heard(&text, state));
                    let text = text.map_or_else(|| queue.said(&job), heard)?;
                    queue.revise(&job, id, &text, &pool)
                }
                Command::Inspect { mission, limits } => match limits {
                    Some(limits) => graph::inspect(&mission, &limits, &pool),
                    None => {
                        let identity = Snapshot::capture(&mission, &pool)?.identity;
                        Ok(serde_json::to_value(identity)?)
                    }
                },
                Command::Work(opts) => work::run(&queue, &pool, pool_path, &opts),
                Command::Land(options) => land::run(&queue, &pool, options),
                Command::Schedule(options) => schedule::run(&queue, pool_path, &options),
                _ => unreachable!(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, Entry, Path, Queue, Status, fs, latest, read, save};
    use serde_json::json;

    #[test]
    fn submission_equivalence_preserves_pinned_pool_and_immutable_identity() {
        let mut entry: Entry = serde_json::from_value(json!({
            "version":1,"input_sha256":"input","pool_sha256":"old","definition_sha256":"mission",
            "id":"name","run":"q-name","priority":10,"submitted_ns":1,"updated_at":1,
            "status":"queued","units":0,"handoffs":0
        }))
        .unwrap();
        let mut next = entry.identity.clone();
        next.pool_sha256 = "new".into();
        assert!(entry.matches_submission(&next, 10));
        assert!(!entry.matches_submission(&next, 11));
        for changed in [
            ("input_sha256", json!("different input")),
            ("definition_sha256", json!("different mission")),
            ("origin", json!(["repo", "dir"])),
            ("team_sha256", json!("different team")),
            ("team_revision", json!(1)),
            ("revision_sha256", json!("different revision")),
        ] {
            let mut identity = serde_json::to_value(&next).unwrap();
            identity[changed.0] = changed.1;
            assert!(!entry.matches_submission(&serde_json::from_value(identity).unwrap(), 10));
        }
        entry.plan = Some("plan".into());
        assert!(!entry.matches_submission(&next, 10));
        assert!(entry.matches_submission(&entry.identity, 10));
        entry.plan = None;
        entry.identity.team_sha256 = Some("team".into());
        next.team_sha256.clone_from(&entry.identity.team_sha256);
        assert!(!entry.matches_submission(&next, 10));
        entry.identity.team_sha256 = None;
        next.team_sha256 = None;
        entry.grant_sha256 = Some("grant".into());
        assert!(entry.matches_submission(&next, 10));
    }

    /// Between a look at a job and the lock a worker can take it.
    #[test]
    fn only_a_job_that_no_agent_has_begun_is_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let q = Queue::new(dir.path());
        for (status, units, refused, waits) in [
            ("queued", 0, 0, true),
            // It only heard that a plan is used up.
            ("paused", 1, 1, true),
            ("queued", 1, 0, false),
            ("running", 0, 0, false),
        ] {
            let job = q.path("job");
            fs::create_dir_all(&job).unwrap();
            let receipt = json!({
                "version":1,"input_sha256":"input","pool_sha256":"pool",
                "definition_sha256":"mission","id":"job","run":"q-job","priority":0,
                "submitted_ns":1,"updated_at":1,"status":status,"units":units,
                "refused":refused,"handoffs":0
            });
            save(&job.join("receipt.json"), &receipt).unwrap();
            assert_eq!(q.take_back("job").unwrap(), waits, "{status} {units}");
            let cancelled = q.get("job").unwrap().status == Status::Cancelled;
            assert_eq!(cancelled, waits, "{status} {units}");
        }
    }

    #[test]
    fn a_handback_published_after_a_missed_stop_read_is_seen_on_the_next_read() {
        let dir = tempfile::tempdir().unwrap();
        let q = Queue::new(dir.path());
        std::fs::create_dir_all(&q.dir).unwrap();
        let handback = json!({"checkpoint":true,"handback":true});
        let missed = q.read_stop(|path| {
            let missed = read(path);
            assert!(missed.is_err());
            save(path, &handback).unwrap();
            missed
        });
        assert!(missed.unwrap().is_none());
        assert_eq!(q.stop_request().unwrap(), Some(handback));
    }

    /// The window keeps each job that is over from one look to the next. With a word that it does
    /// not know, it lost the job, missed it in the total and read all jobs again, look by look.
    #[test]
    fn the_app_and_the_phone_page_know_every_word_for_how_a_job_stands() {
        let list = |text: &str, before: &str| -> BTreeSet<String> {
            let (_, rest) = text.split_once(before).expect(before);
            let (words, _) = rest.split_once(']').unwrap();
            serde_json::from_str(&format!("[{}]", words.replace('\'', "\""))).unwrap()
        };
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let app = fs::read_to_string(root.join("desktop/src/changed.ts")).unwrap();
        let phone = include_str!("remote/page/app.js");

        // Told a word that is none of them, serde names them all.
        let all = serde_json::from_value::<Status>(json!("?")).unwrap_err();
        let all = all.to_string();
        let all: Vec<&str> = all.split('`').skip(1).step_by(2).skip(1).collect();
        assert!(
            all.contains(&"queued") && all.contains(&"abandoned"),
            "{all:?}"
        );
        let mut entry: Entry = serde_json::from_value(json!({
            "version":1,"input_sha256":"input","pool_sha256":"pool","definition_sha256":"mission",
            "id":"job","run":"q-job","priority":0,"submitted_ns":1,"updated_at":1,
            "status":"queued","units":0,"handoffs":0
        }))
        .unwrap();
        let mut those = |is: &dyn Fn(&Entry) -> bool| -> BTreeSet<String> {
            let mut found = BTreeSet::new();
            for word in &all {
                entry.status = serde_json::from_value(json!(word)).unwrap();
                if is(&entry) {
                    found.insert((*word).to_owned());
                }
            }
            found
        };
        let closed = those(&|e| e.closed());
        assert_eq!(list(&app, "export const closed=["), closed);
        let ended = those(&|e| e.status.finished() && e.status != Status::Cancelled);
        assert_eq!(list(&app, "export const ended=["), ended);
        // One whose shift has ended is told as interrupted.
        let mut waits = those(&|e| e.resumable() && e.status != Status::Running);
        waits.insert("interrupted".into());
        assert_eq!(list(&app, "export const waits=["), waits);
        // On the phone, whatever is in neither of the two is over.
        waits.insert("held".into());
        assert_eq!(list(phone, "Waiting: ["), waits);
        assert_eq!(
            list(phone, "Working: ["),
            those(&|e| e.status == Status::Running)
        );
        assert_eq!(those(&|e| !e.open()), those(&|e| e.status.finished()));
    }

    #[test]
    fn compact_status_keeps_reason_and_only_safe_input_size_detail() {
        let note = "Input too large on every considered route: writer minimum request 201 bytes, largest rejected limit 200 bytes. Split into smaller jobs with the same checks.";
        let mut report = serde_json::json!({"jobs":[
            {"id":"oversized","status":"blocked","reason":"no_eligible_route",
             "why":format!("Nobody can take this job now.\n{note}\n  private-worker")},
            {"id":"other","status":"blocked","reason":"no_eligible_route",
             "why":"Nobody can take this job now.\n  private-worker: quota exhausted"}
        ]});
        super::brief(&mut report, 0);
        assert_eq!(report["jobs"][0]["reason"], "no_eligible_route");
        assert_eq!(report["jobs"][0]["why"], note);
        assert!(report["jobs"][1]["why"].is_null());
        assert!(!report.to_string().contains("private-worker"));
    }

    #[test]
    fn a_report_lists_the_latest_of_what_ended_and_counts_the_rest() {
        assert_eq!(latest(vec![], 2), (0, 0));
        assert_eq!(latest(vec![5, 3], 2), (3, 0));
        assert_eq!(latest(vec![5, 9, 3, 7], 2), (7, 2));
        // Those that ended in the same second belong together.
        assert_eq!(latest(vec![5, 7, 7, 7], 2), (7, 1));
    }
}
