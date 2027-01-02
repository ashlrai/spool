//! One authority per pool directory. Hold the ledger lock only while reserving
//! or releasing slots. Leave ambiguous reservations charged across crashes.
use crate::models::name;
use crate::spec::*;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::{Path, PathBuf},
    sync::{
        OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Somebody wants a run that is held tried again.
pub(crate) const RETRY: &str = "retry";

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Whether so many seconds went by since then. A time later than now was written while the
/// clock was wrong, so nothing waits for it.
pub(crate) fn went_by(since: u64, seconds: u64, at: u64) -> bool {
    !(since..since.saturating_add(seconds)).contains(&at)
}

/// How long until `now` changes. Windows reset on whole seconds, so nothing
/// that waits for one needs to look in between.
pub(crate) fn next_second() -> Duration {
    let part = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    Duration::from_nanos(1_000_000_000 - u64::from(part))
}

/// When a file was last saved. It costs far less than reading the file again.
/// Two saves in one clock tick can look alike, so a caller also has to read
/// the file now and then.
pub(crate) fn saved(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Do the same with many files on a few threads. Most of the time goes into
/// opening them, and that can overlap. The results keep the order of `items`.
/// If the system starts fewer threads, the others do their part.
pub(crate) fn spread<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    const THREADS: usize = 8;
    const PART: usize = 32;
    let parts = std::sync::Mutex::new(items.chunks(PART).enumerate());
    let next = || parts.lock().expect("parts").next();
    let some = || {
        let mut done = vec![];
        while let Some((at, part)) = next() {
            done.push((at, part.iter().map(&work).collect::<Vec<_>>()));
        }
        done
    };
    let mut done = std::thread::scope(|scope| {
        let start = |_| std::thread::Builder::new().spawn_scoped(scope, some).ok();
        let helpers = 1..THREADS.min(items.len().div_ceil(PART));
        let helpers: Vec<_> = helpers.filter_map(start).collect();
        let mut done = some();
        for helper in helpers {
            done.extend(helper.join().expect("helper"));
        }
        done
    });
    done.sort_unstable_by_key(|(at, _)| *at);
    done.into_iter().flat_map(|(_, rows)| rows).collect()
}

fn user_dir(xdg: &str, win: &str, fallback: &str) -> Result<PathBuf> {
    // What is empty or begins nowhere would mean the folder that somebody is in, such as a
    // project. The rules for these names say that it counts as not set.
    let set = |name: &str| {
        let dir = std::env::var_os(name).map(PathBuf::from);
        dir.filter(|dir| dir.is_absolute())
    };
    let base = if let Some(dir) = set(xdg) {
        dir
    } else if cfg!(windows) {
        set(win).with_context(|| format!("{win} is not set"))?
    } else {
        set("HOME").context("HOME is not set")?.join(fallback)
    };
    Ok(base.join("spool"))
}

/// This person's own Spool folder, shared by every project. Private, like all
/// that Spool writes.
pub(crate) fn home() -> Result<PathBuf> {
    user_dir("XDG_CONFIG_HOME", "APPDATA", ".config")
}

/// Where Spool keeps what it can make again, for every project of this person.
pub(crate) fn cache() -> Result<PathBuf> {
    let fallback = if cfg!(target_os = "macos") {
        "Library/Caches"
    } else {
        ".cache"
    };
    user_dir("XDG_CACHE_HOME", "LOCALAPPDATA", fallback)
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    // One write. Straight to the file would be a system call per JSON token,
    // which was once nine tenths of the time a run took.
    write(path, &serde_json::to_vec_pretty(value)?)
}

/// The same with bytes that are ready. Whoever reads the file meanwhile gets all of the old one.
pub(crate) fn write(path: &Path, raw: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap();
    let write = || {
        #[cfg(debug_assertions)]
        crate::storage::pretend()?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        std::io::Write::write_all(&mut temp, raw)?;
        crate::io_counts::written(raw.len());
        replace(temp, path)?;
        sync_directory(dir)
    };
    // What an agent did is lost if it is not written down, and room can come back at any
    // moment. So a shift and a loop wait for it with all that they have in hand.
    loop {
        match write() {
            Err(error)
                if no_room(&error) && OWN.get().is_some_and(|state| waits(state, &error)) => {}
            said => return said,
        }
    }
}

/// Whether this went wrong because a disk is full.
pub(crate) fn no_room(error: &anyhow::Error) -> bool {
    use std::io::ErrorKind::{QuotaExceeded, StorageFull};
    let of = |error: &(dyn std::error::Error + 'static)| {
        let error = error.downcast_ref::<std::io::Error>().map(|e| e.kind());
        error.is_some_and(|kind| [StorageFull, QuotaExceeded].contains(&kind))
    };
    error.chain().any(of)
}

/// Put a finished file in the place of an older one.
pub(crate) fn replace(new: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    // Windows does not flush a file that is still marked as temporary.
    let (file, new) = new.keep()?;
    let done = sync_file(&file).and_then(|()| Ok(rename(&new, path)?));
    if done.is_err() {
        let _ = fs::remove_file(new);
    }
    done
}

/// Windows moves nothing that somebody has open, which can be another Spool
/// or a virus scanner that looks at every new file. Both are soon done.
pub(crate) fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut left = if cfg!(windows) { 300 } else { 0 };
    loop {
        let done = fs::rename(from, to);
        // Access denied, or in use.
        let busy = |e: &std::io::Error| matches!(e.raw_os_error(), Some(5 | 32));
        if left == 0 || !done.as_ref().is_err_and(busy) {
            return done;
        }
        left -= 1;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Only a power failure can lose what is not flushed yet. A development build
/// does without, because its tests write thousands of records and cut no power.
const DURABLE: bool = !cfg!(debug_assertions);

/// Put a file on the drive ahead of whatever is written next. On macOS this
/// does not wait for the drive to empty its own cache, which is slow. The
/// `sync_directory` that must follow does that once, for everything before it.
pub(crate) fn sync_file(file: &File) -> Result<()> {
    if !DURABLE {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor stays open for the call, which has no pointer.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_BARRIERFSYNC) } == 0 {
            return Ok(());
        }
        // Not every file system has it.
    }
    file.sync_all()?;
    Ok(())
}

/// Unix can fsync the containing directory after a rename or deletion.
/// Windows has no corresponding directory flush here, so we sync the files
/// themselves and rely on the filesystem for directory metadata durability.
pub(crate) fn sync_directory(_dir: &Path) -> Result<()> {
    #[cfg(unix)]
    if DURABLE {
        File::open(_dir)?.sync_all()?;
    }
    Ok(())
}

/// Put these files below a folder on the drive ahead of whatever is written next, and each
/// of their folders once.
pub(crate) fn sync_tree(
    root: &Path,
    files: &Map<String>,
    flush: impl Fn(&File) -> Result<()>,
) -> Result<()> {
    let mut folders = BTreeSet::new();
    for file in files.keys() {
        let path = root.join(file);
        flush(&File::options().write(true).open(&path)?)?;
        let above = path.ancestors().skip(1);
        folders.extend(
            above
                .take_while(|p| p.starts_with(root))
                .map(Path::to_owned),
        );
    }
    #[cfg(unix)]
    for dir in &folders {
        flush(&File::open(dir)?)?;
    }
    Ok(())
}

/// Put what passed the check in the folder of its run. The record that names it is saved
/// next, which flushes that folder too. After a power failure it must not name files that
/// are empty.
pub(crate) fn keep_candidate(dir: &Path, mission: &Mission, files: &Map<String>) -> Result<()> {
    keep_candidate_with(dir, mission, files, sync_file)
}

fn keep_candidate_with(
    dir: &Path,
    mission: &Mission,
    files: &Map<String>,
    flush: impl Fn(&File) -> Result<()>,
) -> Result<()> {
    let staged = tempfile::tempdir_in(dir)?;
    mission.place(staged.path(), files)?;
    let dest = dir.join("candidate");
    if dest.try_exists()? {
        ensure!(tree_hash(&dest)? == hash(files)?, "candidate drift");
        return Ok(());
    }
    sync_tree(staged.path(), files, flush)?;
    Ok(rename(staged.path(), &dest)?)
}

/// Part of what every command says that finds another one at its work.
pub(crate) const BUSY: &str = "busy, another coordinator holds the lock";

/// A file that is there to be locked. A lock ends with its program.
pub(crate) fn lock_file(path: &Path) -> std::io::Result<File> {
    let mut file = File::options();
    file.read(true).write(true).create(true).truncate(false);
    // A lock that is a link would serialize on another file, or create one.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        file.custom_flags(libc::O_NOFOLLOW);
    }
    file.open(path)
}

pub fn lock(path: &Path) -> Result<File> {
    lock_within(path, std::time::Duration::ZERO)
}

/// The same, but whoever has it now may finish first. For what is lost if it is not kept.
pub(crate) fn lock_within(path: &Path, wait: std::time::Duration) -> Result<File> {
    let f = lock_file(path)?;
    let end = std::time::Instant::now() + wait;
    let mut taken = patiently(|| f.try_lock());
    while matches!(taken, Err(fs::TryLockError::WouldBlock)) && std::time::Instant::now() < end {
        taken = patiently(|| f.try_lock());
    }
    match taken {
        Ok(()) => {
            crate::io_counts::locked();
            Ok(f)
        }
        Err(fs::TryLockError::WouldBlock) => bail!(BUSY),
        Err(e) => Err(e.into()),
    }
}

/// Waits until nobody else has this lock.
pub(crate) fn wait(path: &Path) -> Result<File> {
    let f = lock_file(path)?;
    f.lock()?;
    crate::io_counts::locked();
    Ok(f)
}

/// Whether somebody has this lock. That the file is there says nothing.
pub(crate) fn held(path: &Path) -> bool {
    File::open(path).is_ok_and(|f| matches!(f.try_lock_shared(), Err(fs::TryLockError::WouldBlock)))
}

/// Hold a lock file together with other readers.
pub fn share(f: &File) -> Result<(), fs::TryLockError> {
    patiently(|| f.try_lock_shared())?;
    crate::io_counts::locked();
    Ok(())
}

/// A program being started holds a copy of every descriptor until it runs, so a
/// lock another thread just released can look taken for a moment.
fn patiently(take: impl Fn() -> Result<(), fs::TryLockError>) -> Result<(), fs::TryLockError> {
    for _ in 0..40 {
        match take() {
            Err(fs::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(1))
            }
            other => return other,
        }
    }
    take()
}

/// For a test that looks right after it gave up a lock. What `patiently` waits for, a mere look
/// at the lock does not.
#[cfg(test)]
pub(crate) fn soon(free: impl Fn() -> bool) -> bool {
    (0..2000).any(|_| {
        free() || {
            std::thread::sleep(std::time::Duration::from_millis(1));
            false
        }
    })
}

pub fn run_dir(state: &Path, id: &str) -> Result<PathBuf> {
    identifier(id)?;
    Ok(state.join("runs").join(id))
}

static LOCAL_RUNS: RwLock<BTreeMap<PathBuf, usize>> = RwLock::new(BTreeMap::new());

pub(crate) struct RunLock {
    dir: PathBuf,
    file: File,
}

pub(crate) fn lock_run(dir: &Path) -> Result<RunLock> {
    let file = lock(&dir.join("lock"))?;
    let dir = dir.to_owned();
    *LOCAL_RUNS
        .write()
        .expect("local runs")
        .entry(dir.clone())
        .or_default() += 1;
    Ok(RunLock { dir, file })
}

impl Drop for RunLock {
    fn drop(&mut self) {
        // Forget the run before dropping its lock. A concurrent read can probe
        // the file in this gap, but cannot mistake an unlocked run for a live one.
        let mut runs = LOCAL_RUNS.write().expect("local runs");
        let count = runs.get_mut(&self.dir).expect("registered run");
        *count -= 1;
        if *count == 0 {
            runs.remove(&self.dir);
        }
        // A program that another thread starts right now has a copy of the file until it runs.
        // To close ours would leave the lock with that.
        let _ = self.file.unlock();
    }
}

/// The folder of a run that has started, by its own name or by that of its job in the queue.
pub fn past_run(state: &Path, id: &str) -> Result<PathBuf> {
    let mut dir = run_dir(state, id)?;
    if !dir.is_dir()
        && let Ok(job) = run_dir(state, &format!("q-{id}"))
        && job.is_dir()
    {
        dir = job;
    }
    ensure!(dir.is_dir(), "there is no run called {id}");
    Ok(dir)
}

/// Another version of Spool can work with the same ledger. So none of its types may
/// refuse a field that it does not know. `keep` saves those for the other one.
#[derive(Default, Serialize, Deserialize, Clone)]
pub struct Ledger {
    #[cfg(test)]
    #[serde(skip)]
    pub(crate) _clone_counter: CloneCounter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_offer: Option<crate::offers::Evidence>,
    /// Why the last try did not read the credit of Claude Duet. Only for people to read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_page: Option<crate::offers::Missed>,
    #[serde(default, skip_serializing_if = "crate::quota::Usage::is_empty")]
    pub usage: crate::quota::Usage,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub unavailable: std::collections::BTreeSet<String>,
    // Keep the original block list for ledgers written before failures were dated.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub failures: Map<MeterFailure>,
    // Display provenance only. Eligibility is always determined by Usage,
    // the withdrawal list and any outstanding reservations.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub grant_checks: Map<GrantCheck>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub cooldowns: Map<u64>,
    /// When each of them was written down.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub cooled: Map<u64>,
    // Kept here and not in the pool, whose hash binds queued jobs and trust.
    /// Workers the operator turned off. A call that already runs finishes.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub off: std::collections::BTreeSet<String>,
    /// How much of each account Spool may use, if that is not everything.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub uses: crate::share::Choices,
    #[serde(skip)]
    pub lost: crate::share::Lost,
    /// Which model each worker last said it works with. Only for people to read,
    /// like what the tools list as their models.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub models: Map<crate::models::name::Last>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub listed: Map<crate::models::name::Listed>,
    /// Tools and keys that nobody can work with until somebody signs in again.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub signed_out: crate::sign_ins::AllEnded,
    /// When a slow source was read last, and why that failed. Of the others only that.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub asked: Map<(u64, Option<String>)>,
    /// Which version of a tool did a made-up job last, and who did not understand it.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub rehearsed: crate::rehearsal::AllRehearsed,
    /// Workers whose last calls broke off. See `rests`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub rests: Map<crate::rests::Rest>,
    #[serde(default, skip_serializing_if = "crate::rests::Calls::is_empty")]
    pub calls: crate::rests::Calls,
    /// Computers without room on their disk. Only a running shift knows them.
    #[serde(skip)]
    pub full: std::collections::BTreeSet<String>,
    /// Computers that have no room for more work at this moment.
    #[serde(skip)]
    pub crowded: std::collections::BTreeSet<String>,
    /// Accounts whose plan is used up before it starts over anyway. Others go first, or
    /// what they have left would be lost.
    #[serde(skip)]
    pub early: std::collections::BTreeSet<String>,
    /// Accounts whose credit gave its share of the last 24 hours. They get nothing new for
    /// now, or it would be gone long before it ends.
    #[serde(skip)]
    pub given: std::collections::BTreeSet<String>,
    /// Limits whose time begins with the first request, and there was none yet. The end that
    /// their provider names until then is made up.
    #[serde(skip)]
    pub unbegun: std::collections::BTreeSet<String>,
    /// Whether a shorter limit holds back the longest one of its plan, where that is known.
    #[serde(skip)]
    pub holds_back: std::collections::BTreeMap<String, bool>,
    /// Accounts of `early` with less than a tenth left, and whether who asks has to leave
    /// that to judges and second tries.
    #[serde(skip)]
    pub last: std::collections::BTreeSet<String>,
    #[serde(skip)]
    pub leaves_last: bool,
    /// What providers just said, also what the rest of this does not count. It goes
    /// into the history of each window.
    #[serde(skip)]
    pub heard: Vec<(String, crate::leftover::Level)>,
    /// The leader asks, and a person waits for it. It never waits for a job, and an
    /// agent that gets no jobs may still answer.
    #[serde(skip)]
    pub first: bool,
    pub spent: Map<u64>,
    pub pending: Map<Reservation>,
    /// What another computer had used in all when that was added here. Only until the queue that
    /// comes with it notes that too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counted: Option<(Map<u64>, crate::quota::Usage)>,
    /// Places that accounts have beside `slots`, as something of them would be lost.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<crate::extra::Extra>,
    /// Sessions on a maker's own computers by the job they do, with their
    /// account and until when they hold its place. They go on for hours, and
    /// nothing here waits for them as it does for a call.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub sessions: Map<(String, u64)>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct GrantCheck {
    pub binding_sha256: String,
    pub interval_seconds: u64,
    pub checked_at: u64,
    pub status: GrantStatus,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GrantStatus {
    Observed,
    Inactive,
    Unavailable,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub struct MeterFailure {
    pub at: u64,
    pub passive: bool,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Reservation {
    pub groups: Vec<String>,
    pub step: u8,
    pub role: String,
    pub total_units: u64,
    /// By then its agents have stopped, even if nobody hears from them again.
    /// Up to version 0.1.8 this was not written down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
    /// Whether the leader asks. It takes no place away from the jobs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first: bool,
}

#[cfg(test)]
thread_local! {
    pub(crate) static LEDGER_CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static RESERVATION_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct CloneCounter;

#[cfg(test)]
impl Clone for CloneCounter {
    fn clone(&self) -> Self {
        LEDGER_CLONES.set(LEDGER_CLONES.get() + 1);
        Self
    }
}

/// A month and some days. A provider that names a later time is not believed.
const LONGEST_LIMIT: u64 = 35 * 24 * 3600;
/// How many seconds a refusal counts if nobody knows its end.
const ASKS_AGAIN: u64 = 300;

/// No call takes longer, and this leaves a minute for its last words.
pub(crate) const LONGEST: u64 = 3660;
/// How long a worker may take to end all that it started, in seconds.
pub(crate) const LAST_WORDS: u64 = 60;

impl Reservation {
    /// When its agents have stopped, whatever happened to them.
    pub(crate) fn end(&self, rec: &Record) -> u64 {
        let told = rec.events.last().and_then(|e| e["at"].as_u64());
        self.until.unwrap_or(told.unwrap_or(0) + LONGEST)
    }

    /// Whether an agent may still work on this call of a run.
    fn holds(&self, state: &Path, run: &str) -> bool {
        let Ok(dir) = run_dir(state, run) else {
            return true;
        };
        let local = LOCAL_RUNS.read().expect("local runs").contains_key(&dir);
        let works = local || {
            #[cfg(test)]
            LIVENESS_PROBES.set(LIVENESS_PROBES.get() + 1);
            crate::activity::alive(&dir)
        };
        let late = self.until.is_some_and(|end| end <= now());
        if works && !late {
            return true;
        }
        match own_record(&dir, run) {
            // While a computer sleeps its calls stand still, so the Spool that
            // waits for one knows better than the clock.
            Ok(rec) if works => rec.unclear(),
            Ok(rec) => !self.over(&rec, &dir),
            // Nothing here tells about this call, so only its end can free it.
            Err(_) => works || !late,
        }
    }

    /// Whether the agents of a call have stopped. Ask only about a run that no
    /// other Spool works on.
    fn over(&self, rec: &Record, dir: &Path) -> bool {
        let Some(call) = rec.open_end() else {
            // It has joined, or nothing was sent.
            return true;
        };
        let mut notes = workers(&rec.events[call])
            .map(|id| crate::trace::path(dir, call, id).with_extension("group"));
        // Nobody else ends one here that goes on, and the next one would work beside it.
        if self.end(rec) <= now() {
            return notes.all(|note| crate::transport::overdue(&note));
        }
        // An agent on this computer can be looked for, unless somebody waited
        // for its answer and still could not tell how it went.
        let mut since = rec.events[call..].iter();
        since.all(|e| e["event"] != "unknown") && notes.all(|note| crate::transport::ended(&note))
    }

    pub(crate) fn wait(&self, rec: &Record) -> String {
        let left = self.end(rec).saturating_sub(now()).div_ceil(60);
        format!(
            "a call broke off and its agent may still work. This run can go on in {} at the latest. If you know that it stopped, spool settle {} --workers-stopped gives the run up now",
            crate::trace::many(left, "minute"),
            rec.id
        )
    }
}

#[cfg(test)]
thread_local! {
    static LIVENESS_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Only these windows wait for a collector. A failed poll says nothing about
/// a local cap that the operator has since put in the place of one.
fn observed(pool: &Pool, id: &str) -> bool {
    matches!(
        pool.windows.get(id),
        Some(crate::quota::Window::Observed { .. })
    )
}

fn workers(call: &Value) -> impl Iterator<Item = &str> {
    let ids = call["detail"]["workers"].as_array().into_iter().flatten();
    ids.filter_map(Value::as_str)
}

/// A call on another computer whose shift is gone, and whose workers end once
/// the connection does. The `ssh` here can live on after a SIGKILL, so whoever
/// first sees the call ends that group, then gives the worker a minute. One that
/// is gone already says nothing: after a power cut nobody told the worker, and
/// it goes on. Then the call keeps its time.
fn left(state: &Path, ledger: &mut Ledger) {
    let runs: Vec<String> = ledger.pending.keys().cloned().collect();
    for run in runs {
        let Ok(dir) = run_dir(state, &run) else {
            continue;
        };
        if crate::activity::alive(&dir) {
            continue;
        }
        let Ok(rec) = own_record(&dir, &run) else {
            continue;
        };
        let Some(call) = rec.open_end() else {
            continue;
        };
        let steps = |id: &str| crate::trace::path(&dir, call, id);
        // A `.group` file is the agent on this computer. Elsewhere the agent is
        // not that group, and a missing `.group` is how a remote worker is known.
        let (here, there): (Vec<_>, Vec<_>) = workers(&rec.events[call])
            .map(steps)
            .partition(|steps| steps.with_extension("group").exists());
        // With all of them here, their groups say it all. One that somebody waited for in
        // vain keeps its time.
        let vain = || rec.events[call..].iter().any(|e| e["event"] == "unknown");
        let stopped = |steps: &PathBuf| crate::transport::ended(&steps.with_extension("group"));
        if there.is_empty()
            || !here.is_empty() && (vain() || !here.iter().all(stopped))
            || !there.iter().all(|steps| crate::trace::ends(steps))
        {
            continue;
        }
        let goes_on = |steps: &&PathBuf| {
            let link = steps.with_extension("link");
            crate::transport::ended(&link) || !crate::transport::end(&link)
        };
        if there.iter().filter(goes_on).count() > 0 {
            continue;
        }
        if let Some(pending) = ledger.pending.get_mut(&run) {
            pending.until = pending.until.map(|until| until.min(now() + LAST_WORDS));
        }
    }
}

impl Ledger {
    pub fn paused_until(&self, group: &str, at: u64) -> Option<u64> {
        let claim = self.claude_offer.as_ref().and_then(|o| o.hold(group, at));
        self.cooldowns
            .get(group)
            .copied()
            .filter(|end| *end > at && !self.cooled.get(group).is_some_and(|said| *said > at))
            .max(claim)
    }

    /// When its limits let this worker take a call again. None if they do now, or if only
    /// something else than a clock can tell.
    pub(crate) fn back_at(&self, pool: &Pool, key: &str, at: u64) -> Option<u64> {
        let r = pool.resources.get(key)?;
        let rest = crate::rests::until(self, key, at).map(|rest| rest.until);
        let mut back = self.paused_until(&r.group, at).max(rest);
        for id in self.usage.windows(pool, key).ok()? {
            let (left, end) = self.usage.left_and_end(pool, id, at);
            if left < u64::from(r.units) + self.kept(pool, id, at) {
                let again = !matches!(pool.windows[id], crate::quota::Window::Expires { .. });
                back = back.max(Some(end.filter(|_| again)?));
            }
        }
        back
    }

    /// Nobody was asked after all, so a call takes nothing of what its account may do.
    pub(crate) fn give_back(&mut self, group: &str, debit: crate::quota::Debit) -> bool {
        let Some(spent) = self.spent.get_mut(group) else {
            return false;
        };
        let Some(left) = spent.checked_sub(debit.units) else {
            return false;
        };
        *spent = left;
        self.usage.refund(debit, &self.unavailable, now());
        true
    }

    /// The model of this worker has reached a limit of its own.
    pub fn pause_worker(&mut self, key: &str, named: Option<u64>, at: u64) {
        let named = named.filter(|end| (at + 1..at + LONGEST_LIMIT).contains(end));
        crate::rests::limited(self, key, named.unwrap_or(at + ASKS_AGAIN), at);
    }

    /// Pause every alias of an account after a confirmed quota stop, until its
    /// provider said that the limit starts over. A shorter deadline from a
    /// concurrent completion cannot undo a pause.
    pub fn pause_group(&mut self, pool: &Pool, key: &str, named: Option<u64>, at: u64) {
        let Ok(windows) = self.usage.windows(pool, key) else {
            return;
        };
        let group = &pool.resources[key].group;
        // A short meter can expire in flight. Give each unknown deadline
        // the usual fallback so a longer sibling cannot mask it. Admission
        // still requires all the readings to be fresh after this pause.
        let fallback = at.saturating_add(ASKS_AGAIN);
        // A reading of the same limit knows the time to the second. An early return
        // of the limit ends only a pause until that.
        let named = named
            .filter(|end| (at + 1..at + LONGEST_LIMIT).contains(end))
            .map(|end| {
                let resets = windows.iter();
                resets
                    .filter_map(|id| self.usage.window_deadline(pool, id, at, 0))
                    .find(|reset| reset.abs_diff(end) <= 300)
                    .unwrap_or(end)
            });
        // A limit with something left is not what the provider meant. That may be the
        // number of calls in a minute, so its week or month does not have to end first.
        let until = windows
            .into_iter()
            .map(|id| {
                if self.unavailable.contains(id) && observed(pool, id) {
                    return fallback;
                }
                // On its last day a credit is gone. Nothing comes back then.
                if self.usage.credit(id).is_some() {
                    return fallback;
                }
                let end = self
                    .usage
                    .window_deadline(pool, id, at, 0)
                    .filter(|end| *end > at)
                    .unwrap_or(fallback);
                match self.usage.used_up(pool, id, key, at) {
                    true => end,
                    false => end.min(fallback),
                }
            })
            .chain(pool.groups[group].expires_at.filter(|end| *end > at))
            .min();
        let until = named.or(until).unwrap_or(fallback);
        let pause = self.cooldowns.entry(group.clone()).or_default();
        // One from a clock that was ahead says nothing.
        let ahead = self.cooled.insert(group.clone(), at);
        *pause = match ahead.is_some_and(|said| said > at) {
            true => until,
            false => (*pause).max(until),
        };
    }

    pub fn block_window(&mut self, id: &str, failure: MeterFailure) {
        self.grant_checks.remove(id);
        self.unavailable.insert(id.to_owned());
        self.failures.insert(id.to_owned(), failure);
    }

    /// The last failure to read a window. One that is dated later than now was noted while
    /// the clock was wrong, so nothing that comes after it has to be newer.
    pub(crate) fn failure(&self, id: &str, at: u64) -> Option<&MeterFailure> {
        self.failures.get(id).filter(|failure| failure.at <= at)
    }

    pub fn clear_window(&mut self, id: &str) {
        self.grant_checks.remove(id);
        self.unavailable.remove(id);
        self.failures.remove(id);
    }

    pub fn balances(&self, pool: &Pool, at: u64) -> Value {
        self.balances_with(pool, at, None)
    }

    pub(crate) fn balances_with(
        &self,
        pool: &Pool,
        at: u64,
        trial: Option<&crate::quota::Usage>,
    ) -> Value {
        let mut rows = self.usage.report_with(pool, at, trial);
        if let Some(offer) = &self.claude_offer {
            for id in ["claude-week", "claude-short", "fable"] {
                if pool.windows.contains_key(id)
                    && let Some(end) = offer.deadline(pool, id, at)
                {
                    rows[id]["benefit_until"] = json!(end);
                }
            }
        }
        for id in pool.windows.keys() {
            let kept = self.kept(pool, id, at);
            if kept > 0 {
                rows[id]["kept"] = json!(kept);
            }
        }
        for key in &self.unavailable {
            if observed(pool, key) {
                rows[key]["remaining"] = json!(0);
                rows[key]["error"] = json!(if self.failures.get(key).is_some_and(|f| f.disabled) {
                    "disabled by provider"
                } else {
                    "collector unavailable"
                });
                rows[key]["unavailable_at"] = json!(self.failures.get(key).map(|f| f.at));
            }
        }
        // What a limit takes jobs with while nobody can read it.
        for id in pool.windows.keys() {
            let stopped = self.failures.get(id).is_some_and(|f| f.disabled);
            if crate::quota::estimates(pool, id) && !stopped && !rows[id]["error"].is_null() {
                let left = self.usage.remaining(pool, id, at);
                rows[id]["goes_on"] = json!(left.unwrap_or(0));
            }
        }
        for (id, check) in &self.grant_checks {
            if observed(pool, id) {
                rows[id]["grant_check"] = json!(check);
                if check.status == GrantStatus::Inactive
                    && self.unavailable.contains(id)
                    && self
                        .failures
                        .get(id)
                        .is_some_and(|f| f.passive && !f.disabled && f.at == check.checked_at)
                {
                    rows[id]["error"] = json!(if at
                        < check.checked_at.saturating_add(check.interval_seconds)
                    {
                        "no eligible grant"
                    } else {
                        "grant check due"
                    });
                }
            }
        }
        rows
    }

    /// A best-effort operator-switch snapshot for optional history packing.
    /// No waiting, pending-call checks, or changes to admission state.
    pub(crate) fn off_snapshot(state: &Path) -> Option<std::collections::BTreeSet<String>> {
        read::<Self>(&state.join(LEDGER))
            .ok()
            .map(|ledger| ledger.off)
    }

    pub fn load(state: &Path) -> Result<Self> {
        loop {
            match Self::look(state) {
                Err(err) if waits(state, &err) => {}
                done => return done,
            }
        }
    }

    fn look(state: &Path) -> Result<Self> {
        let path = state.join(LEDGER);
        let mut ledger = if path.try_exists()? {
            read(&path)?
        } else {
            Self::default()
        };
        ledger.lost.state = Some(state.to_owned());
        // An agent that nobody hears from again gives its place back once it has
        // ended.
        ledger.pending.retain(|run, call| call.holds(state, run));
        ledger.sessions.retain(|_, (_, until)| *until > now());
        Ok(ledger)
    }

    /// Whether another version wrote something that this one does not know.
    pub fn newer(state: &Path) -> bool {
        let known = || {
            let all: Value = read(&state.join(LEDGER)).ok()?;
            let known = json!(Self::deserialize(&all).ok()?);
            Some(keep(&all, &known, &mut known.clone()))
        };
        known().unwrap_or(false)
    }

    fn save(&self, state: &Path) -> Result<()> {
        let path = state.join(LEDGER);
        if path.try_exists()? {
            let raw = fs::read(&path)?;
            crate::io_counts::read(raw.len());
            let before: Self = serde_json::from_slice(&raw)?;
            if serde_json::to_vec_pretty(&before)? != raw {
                let mut new = json!(self);
                keep(&serde_json::from_slice(&raw)?, &json!(before), &mut new);
                return save(&path, &new);
            }
        }
        save(&path, self)
    }

    fn reservations(&self) -> impl Iterator<Item = &Reservation> {
        self.pending.values().inspect(|_| {
            #[cfg(test)]
            RESERVATION_VISITS.set(RESERVATION_VISITS.get() + 1);
        })
    }

    /// The account of each place that is taken.
    pub fn taken(&self) -> impl Iterator<Item = &String> {
        let calls = self.reservations().flat_map(|call| &call.groups);
        calls.chain(self.sessions.values().map(|(group, _)| group))
    }

    /// Check only permanent limits on an unfinished route. Renewable meters,
    /// health, slots and cooldowns may recover and still gate actual admission.
    /// Multiple readers and the writer may draw from a single grant or group.
    pub fn can_recover(&self, pool: &Pool, keys: &[&str], at: u64) -> Result<bool> {
        let mut groups = Map::<u64>::new();
        let mut grants = Map::<u64>::new();
        for &key in keys {
            let resource = &pool.resources[key];
            let group = &pool.groups[&resource.group];
            let units = u64::from(resource.units);
            let needed = groups.entry(resource.group.clone()).or_default();
            *needed += units;
            let spent = self.spent.get(&resource.group).copied().unwrap_or(0);
            if group.expires_at.is_some_and(|end| end <= at)
                || *needed > group.limit.saturating_sub(spent)
            {
                return Ok(false);
            }
            for id in self.usage.windows(pool, key)? {
                if matches!(pool.windows[id], crate::quota::Window::Expires { .. }) {
                    let grant = grants.entry(id.clone()).or_default();
                    *grant += units;
                    if *grant > self.usage.remaining(pool, id, at)? {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    /// How many places of this account stand in the way of who asks. The leader has one of
    /// its own, but not on a computer of one's own, which has room for so many models only.
    pub(crate) fn busy(&self, pool: &Pool, group: &str) -> usize {
        let leads =
            |p: &&Reservation| p.first && !self.first && p.groups.iter().any(|g| g == group);
        let beside = match pool.groups[group].billing.as_str() {
            "local" => 0,
            _ => self.pending.values().filter(leads).count(),
        };
        self.taken().filter(|g| *g == group).count() - beside
    }

    pub(crate) fn occupancy(&self, reservations: bool) -> Occupancy {
        let mut active = Occupancy::default();
        for (group, _) in self.sessions.values() {
            *active.all.entry(group.clone()).or_default() += 1;
        }
        if reservations {
            for call in self.reservations() {
                for group in &call.groups {
                    *active.all.entry(group.clone()).or_default() += 1;
                }
                if call.first && !self.first {
                    for group in call
                        .groups
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                    {
                        *active.beside.entry(group.clone()).or_default() += 1;
                    }
                }
            }
        }
        active
    }

    pub fn stage_at(&mut self, pool: &Pool, keys: &[String], at: u64) -> Result<Vec<String>> {
        let others = self.occupancy(true);
        let mut staged = std::collections::BTreeMap::new();
        let mut groups = vec![];
        for key in keys {
            let r = &pool.resources[key];
            let count = staged.entry(&r.group).or_insert(0u32);
            let active = others.busy(&r.group, &pool.groups[&r.group]) + *count;
            let used = self.spent.get(&r.group).copied().unwrap_or(0);
            self.check_stage(pool, key, at, &others, (active, used), None)?;
            if let Err(kept) = self.check_last(pool, key) {
                // What is used up says so. Nothing of it is kept for anybody.
                self.clone().charge(pool, key, at)?;
                return Err(kept);
            }
            self.charge(pool, key, at)?;
            *count += 1;
            self.spent
                .insert(r.group.clone(), used + u64::from(r.units));
            groups.push(r.group.clone());
        }
        Ok(groups)
    }

    fn check_last(&self, pool: &Pool, key: &str) -> Result<()> {
        let group = &pool.resources[key].group;
        ensure!(
            !self.leaves_last || !self.last.contains(group),
            "the last tenth of the plan of {group} is for judges and second tries"
        );
        Ok(())
    }

    fn check_stage(
        &self,
        pool: &Pool,
        key: &str,
        at: u64,
        others: &Occupancy,
        (active, used): (u32, u64),
        trial: Option<&crate::quota::Usage>,
    ) -> Result<()> {
        let r = &pool.resources[key];
        let g = &pool.groups[&r.group];
        ensure!(self.first || !self.off.contains(key), "{key} is turned off");
        self.may_use(pool, key, at, trial)?;
        if let Some(why) = crate::rehearsal::outgrown(self, pool, key) {
            anyhow::bail!(why);
        }
        ensure!(
            crate::sign_ins::may(self, pool, key, at),
            "nobody is signed in for {key}"
        );
        if let Some(rest) = crate::rests::until(self, key, at) {
            let until = crate::leftover::named(rest.until, at);
            anyhow::bail!("{key} rests until {until}, {}", rest.why());
        }
        ensure!(
            r.computer().is_none_or(|host| !self.full.contains(host)),
            "the disk is full where {key} works"
        );
        ensure!(
            g.expires_at.is_none_or(|expiry| expiry > at),
            "expired group {}",
            r.group
        );
        if let Some(until) = self.paused_until(&r.group, at) {
            let until = crate::leftover::named(until, at);
            anyhow::bail!("group {} paused until {until}", r.group);
        }
        ensure!(
            !self.given.contains(&r.group),
            "the credit of {} gave its share for today",
            r.group
        );
        ensure!(
            !others.waits(pool, key),
            "another model works on the computer of {key}"
        );
        let places = crate::extra::places(self, pool, &r.group, at)
            + u32::from(self.first && g.billing != "local");
        ensure!(active < places, "no free slots in {}", r.group);
        ensure!(
            g.limit.saturating_sub(used) >= u64::from(r.units),
            "quota exhausted in {}, a limit that does not start over; raise it in the pool, or \
             use another worker",
            r.group
        );
        for id in pool.limits(r) {
            ensure!(
                !self.unavailable.contains(id)
                    || !observed(pool, id)
                    || crate::quota::estimates(pool, id)
                        && self.failures.get(id).is_none_or(|f| !f.disabled),
                "collector unavailable for {id}"
            );
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Occupancy {
    all: Map<u32>,
    beside: Map<u32>,
    /// The same for every worker that is looked at.
    at_work: OnceLock<BTreeSet<String>>,
}

impl Occupancy {
    /// Whether this worker waits for another spare model on its computer.
    fn waits(&self, pool: &Pool, key: &str) -> bool {
        let own = &pool.resources[key];
        let hosts = || pool.at_work(&self.all).into_iter().map(str::to_owned);
        let there = |host| {
            let at_work = self.at_work.get_or_init(|| hosts().collect());
            pool.stands_in(&own.group) && at_work.contains(host)
        };
        own.computer().is_some_and(there)
    }

    pub(crate) fn busy(&self, id: &str, group: &Group) -> u32 {
        let total = self.all.get(id).copied().unwrap_or(0);
        match group.billing.as_str() {
            "local" => total,
            _ => total - self.beside.get(id).copied().unwrap_or(0),
        }
    }
}

/// A candidate pays for readers and writer, but their slots are never held together.
#[derive(Default)]
pub(crate) struct Staging {
    spent: Map<u64>,
    usage: crate::quota::Usage,
}

impl Staging {
    pub(crate) fn stage(
        &mut self,
        ledger: &Ledger,
        pool: &Pool,
        keys: &[String],
        at: u64,
        others: &Occupancy,
    ) -> Result<()> {
        let mut staged = std::collections::BTreeMap::new();
        for key in keys {
            let r = &pool.resources[key];
            let count = staged.entry(&r.group).or_insert(0u32);
            let active = others.busy(&r.group, &pool.groups[&r.group]) + *count;
            let used = self
                .spent
                .entry(r.group.clone())
                .or_insert_with(|| ledger.spent.get(&r.group).copied().unwrap_or(0));
            ledger.check_stage(pool, key, at, others, (active, *used), Some(&self.usage))?;
            self.usage.charge_from(&ledger.usage, pool, key, at)?;
            ledger.check_kept(&self.usage, pool, key, at)?;
            ledger.check_last(pool, key)?;
            *count += 1;
            *used += u64::from(r.units);
        }
        Ok(())
    }
}

pub(crate) const LEDGER: &str = "capacity.json";

/// Put into `new` what stands in `all` and not in `known`, which is as much of it as
/// this version understands. True if that is more than an empty field.
fn keep(all: &Value, known: &Value, new: &mut Value) -> bool {
    let (Some(all), Some(new)) = (all.as_object(), new.as_object_mut()) else {
        return false;
    };
    let mut found = false;
    for (key, value) in all {
        if known.get(key).is_some() {
            found |= new
                .get_mut(key)
                .is_some_and(|new| keep(value, &known[key], new));
        } else {
            // A known field without anything in it is not written, either.
            found |= ![json!(null), json!(false), json!(0), json!([]), json!({})].contains(value);
            new.entry(key).or_insert_with(|| value.clone());
        }
    }
    found
}

/// Until when this process waits for a ledger that it cannot read, or for room on a disk.
static PATIENT: AtomicU64 = AtomicU64::new(0);
/// The state of the shift or the loop that this process is.
static OWN: OnceLock<PathBuf> = OnceLock::new();

/// A shift goes on with what it has until then. One file that another version wrote, or a
/// disk that is full for a moment, would otherwise end it, with all the calls that it waits
/// for.
pub(crate) fn patient(state: &Path, seconds: u64) {
    let _ = OWN.set(state.to_owned());
    PATIENT.fetch_max(now().saturating_add(seconds), Ordering::AcqRel);
}

/// How many calls of this process are open, and when the last one that is over ended.
static OPEN: AtomicU64 = AtomicU64::new(0);
static ANSWERED: AtomicU64 = AtomicU64::new(0);

/// An agent works for this process as long as this is there.
pub(crate) struct Call;

impl Call {
    pub(crate) fn begin() -> Self {
        OPEN.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        ANSWERED.store(now(), Ordering::Release);
        OPEN.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Whether an agent still works for this shift, or answered so lately that its answer may not
/// be written down yet. What it did is paid, so whatever asked the shift to end waits for
/// that. Only a further `stop` does not.
fn answers_come(queue: &Path) -> bool {
    const RECEIPT: u64 = 300;
    static STOPPED: OnceLock<Option<u64>> = OnceLock::new();
    let stops = || read::<u64>(&queue.join("stop-generation.json")).ok();
    let again = queue.join("stop").exists() && *STOPPED.get_or_init(stops) != stops();
    let open = OPEN.load(Ordering::Acquire) > 0;
    OWN.get().is_some()
        && !again
        && (open || !went_by(ANSWERED.load(Ordering::Acquire), RECEIPT, now()))
}

fn waits(state: &Path, err: &anyhow::Error) -> bool {
    static SAID: AtomicU64 = AtomicU64::new(0);
    let queue = state.join("queue");
    let ends = now() >= PATIENT.load(Ordering::Acquire)
        || crate::queue::ENDED.load(Ordering::Acquire) > 0
        || queue.join("stop").exists();
    if ends && !answers_come(&queue) {
        return false;
    }
    // Every thread comes here every few seconds.
    if SAID.fetch_max(now() + 60, Ordering::AcqRel) < now() {
        // Its log can be on the same disk, and a program that cannot print would end.
        use std::io::Write;
        let said = format!("spool: {err:#}. Everything waits here until that works again");
        let _ = writeln!(std::io::stderr(), "{said}");
    }
    std::thread::sleep(Duration::from_secs(2));
    true
}

pub fn change(state: &Path, f: impl FnOnce(&mut Ledger) -> Result<()>) -> Result<()> {
    change_authorized(state, None, f)
}

pub(crate) type TurnAuthorization<'a> = &'a dyn Fn() -> Result<File>;

pub(crate) fn change_authorized(
    state: &Path,
    authorize: Option<TurnAuthorization<'_>>,
    f: impl FnOnce(&mut Ledger) -> Result<()>,
) -> Result<()> {
    let guard = lock_file(&state.join("capacity.lock"))?;
    let (_sharing, mut ledger) = loop {
        let sharing = if let Some(check) = authorize {
            // Team before capacity. Do not block an operator revoking sharing
            // while the ledger is busy. Wait alone, then recheck in order.
            loop {
                let sharing = check()?;
                match guard.try_lock() {
                    Ok(()) => break Some(sharing),
                    Err(fs::TryLockError::WouldBlock) => {
                        drop(sharing);
                        guard.lock()?;
                        guard.unlock()?;
                    }
                    Err(fs::TryLockError::Error(e)) => return Err(e.into()),
                }
            }
        } else {
            guard.lock()?;
            None
        };
        match Ledger::look(state) {
            Ok(ledger) => break (sharing, ledger),
            Err(err) => {
                // Whoever can repair it needs the lock.
                guard.unlock()?;
                drop(sharing);
                if !waits(state, &err) {
                    return Err(err);
                }
            }
        }
    };
    crate::io_counts::locked();
    left(state, &mut ledger);
    ledger.usage.by_clock(now());
    let known = ledger.usage.credited();
    f(&mut ledger)?;
    // A shift of 0.1.12 or older refuses the whole file for one new field, and ends.
    // It leaves no `worker.json`.
    let queue = crate::queue::Queue::new(state);
    ensure!(
        known || !ledger.usage.credited() || queue.speaks() || !queue.consumer_active()?,
        "the shift that runs here is from another version of Spool, and what this writes could \
         end it. Stop it with `spool queue stop`, start it again with this version, then repeat this"
    );
    ledger.save(state)?;
    // Work can go on without knowing how it was before.
    let _ = crate::leftover::keep(state, &ledger);
    Ok(())
}

/// Remove a reservation without refunding what it cost.
fn release(state: &Path, id: &str) -> Result<()> {
    change(state, |ledger| {
        ledger.pending.remove(id);
        Ok(())
    })
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Record {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_sha256: Option<String>,
    pub id: String,
    pub input_sha256: String,
    pub pool_sha256: String,
    pub policy_sha256: String,
    pub action: String,
    #[serde(default)]
    pub live: bool,
    pub status: String,
    pub units: u64,
    pub events: Vec<Value>,
    pub candidate_sha256: Option<String>,
    /// Reports stop reading here, so what one of them needs stands above.
    pub replies: Map<Reply>,
    // Stage zero is the baseline. Keep selected IDs in the private
    // checkpoint, separate from metadata-only trace events.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub hint_ids: std::collections::BTreeMap<u8, Vec<String>>,
    /// What the map told a leader after each round. A resumed one reads the same.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub looked: std::collections::BTreeMap<u8, Value>,
    /// What writers had changed when their plan or their time ran out, the last one at the end.
    /// Whoever finishes the work empties this. No check saw it, and it is nobody's proposal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unfinished: Vec<crate::spec::Map<Option<String>>>,
}

/// A record up to its replies. They are most of it and come after all that a
/// report needs, so the rest of the file is not even read.
pub(crate) fn record_head<T: serde::de::DeserializeOwned>(path: &Path, most: u64) -> Result<T> {
    use std::io::Read;
    // JSON has no line breaks inside a text, so only the field looks like this.
    const REPLIES: &[u8] = b"\n  \"replies\": ";
    let mut file = crate::queue::open_receipt(path)?.take(most + 1);
    let (mut raw, mut end) = (vec![0; 16 * 1024], 0);
    loop {
        let got = file.read(&mut raw[end..])?;
        let from = end.saturating_sub(REPLIES.len());
        end += got;
        let mut places = raw[from..end].windows(REPLIES.len());
        // One that somebody wrote in another order is read whole.
        if let Some(at) = places.position(|text| text == REPLIES)
            && let head = [&raw[..from + at], b"\"replies\": {}}"].concat()
            && let Ok(record) = serde_json::from_slice(&head)
        {
            crate::io_counts::read(end);
            return Ok(record);
        }
        if got == 0 {
            crate::io_counts::read(end);
            ensure!(end as u64 <= most, "run is too large");
            return Ok(serde_json::from_slice(&raw[..end])?);
        }
        if end == raw.len() {
            raw.resize(end * 2, 0);
        }
    }
}

// Use the same allowlist when ingesting adapter diagnostics and when
// projecting a stored run into public status. Never relay arbitrary text.
pub fn valid_stage(stage: &str) -> bool {
    matches!(
        stage,
        "deadline"
            | "setup"
            | "transport"
            | "signed_out"
            | "no_model"
            | "no_connection"
            | "no_answer"
            | "stream_decode"
            | "session"
            | "init_policy"
            | "event_shape"
            | "event_kind"
            | "event_system_status"
            | "event_system_other"
            | "event_retry"
            | "event_rate_status"
            | "event_parent_missing"
            | "event_parent"
            | "event_error_flags"
            | "event_message_id"
            | "event_message_shape"
            | "event_block_kind"
            | "event_block_payload"
            | "event_empty_text"
            | "terminal"
            | "text_mismatch"
            | "usage"
            | "proposal_json"
            | "proposal_shape"
            | "reply_size"
            | "context"
            | "refused"
    )
}

impl Record {
    /// The agents on a call right now, for a job whose consumer is alive.
    /// Nothing is recorded between a dispatch and its results, including those
    /// of parallel reviewers, so an open call is always the last event.
    pub(crate) fn open_call(&self) -> Option<Value> {
        let call = self.events.last().filter(|e| e["event"] == "dispatch")?;
        let detail = &call["detail"];
        let mut open = json!({
            "workers":detail["workers"], "role":detail["role"],
            "step":detail["step"], "at":call["at"]
        });
        let ids = detail["workers"].as_array().into_iter().flatten();
        let uses: Map<_> = ids
            .filter_map(|id| Some((id.as_str()?.to_owned(), name::sent(detail, id.as_str()?)?)))
            .collect();
        if !uses.is_empty() {
            open["uses"] = json!(uses);
        }
        Some(open)
    }

    /// Which event sent the last call, if nobody knows how it ended.
    fn open_end(&self) -> Option<usize> {
        let kind = |e: &Value| e["event"] == "dispatch" || e["event"] == "joined";
        let last = self.events.iter().rposition(kind)?;
        let open = self.status != "abandoned" && self.events[last]["event"] == "dispatch";
        open.then_some(last)
    }

    /// Whether it has an open call with a worker on another computer than the one that asked.
    pub(crate) fn elsewhere(&self, pool: &Pool) -> bool {
        let far = |id: &str| pool.resources.get(id).is_none_or(|r| r.host.is_some());
        self.open_end()
            .is_some_and(|call| workers(&self.events[call]).any(far))
    }

    /// The units of the calls that a provider refused at once because a limit was used up, and of
    /// those that never came to it.
    /// Nobody worked on them. An agent that came to the limit in the middle of its work used
    /// that much of the plan, and each further try from the start would do so again.
    pub(crate) fn refused(&self) -> u64 {
        let (mut call, mut units) = (None, 0);
        for e in &self.events {
            let detail = &e["detail"];
            match e["event"].as_str() {
                Some("dispatch") => call = Some(&detail["worker_units"]),
                Some(event)
                    if detail["used"].is_null()
                        && (event == "quota_paused"
                            || event == "worker_stopped"
                                && crate::credit::unasked(detail["stage"].as_str())) =>
                {
                    let each = call.zip(detail["worker"].as_str());
                    units += each.and_then(|(each, id)| each[id].as_u64()).unwrap_or(0);
                }
                _ => {}
            }
        }
        units
    }

    /// What counts on the budget of its job.
    pub(crate) fn counted(&self) -> u64 {
        self.units.saturating_sub(self.refused())
    }

    /// Whether nobody knows how its last call ended.
    pub(crate) fn unclear(&self) -> bool {
        self.open_end().is_some()
    }

    /// Nobody will hear how the last call went. What it cost stays spent, and
    /// the run goes on with what is left.
    fn give_up_call(&mut self, dir: &Path) -> Result<()> {
        let Some(call) = self.open_end() else {
            return Ok(());
        };
        self.status = "running".into();
        let sent = self.events[call]["detail"].clone();
        let told = |id: &str| {
            self.events[call..]
                .iter()
                .any(|e| e["detail"]["worker"] == id)
        };
        let silent: Vec<_> = workers(&self.events[call])
            .filter(|id| !told(id))
            .map(str::to_owned)
            .collect();
        for id in silent {
            let mut detail = json!({"worker":id,"step":sent["step"],"role":sent["role"]});
            crate::trace::note_used(&mut detail, dir, call, &id);
            self.event(dir, "unknown", detail)?;
        }
        self.event(
            dir,
            "joined",
            json!({"step":sent["step"],"role":sent["role"]}),
        )
    }

    pub fn uncertain_stage(&self) -> Option<&str> {
        if !matches!(self.status.as_str(), "running" | "uncertain") {
            return None;
        }
        self.events
            .iter()
            .rev()
            .take_while(|e| !matches!(e["event"].as_str(), Some("dispatch" | "joined")))
            .filter(|e| e["event"] == "unknown")
            .find_map(|e| e["detail"]["stage"].as_str().filter(|s| valid_stage(s)))
    }

    pub fn all_in(&self) -> bool {
        self.events
            .first()
            .is_some_and(|e| e["event"] == "plan" && e["detail"]["all_in"] == true)
    }

    pub fn event(&mut self, dir: &Path, kind: &str, detail: Value) -> Result<()> {
        self.note(kind, detail);
        // Unchecked drafts are for a writer that can still take this run over.
        // Keep them while it can go on, but not in a finished checkpoint.
        if !self.open() {
            self.unfinished.clear();
        } else if !self.unfinished.is_empty() {
            self.bound_unfinished()?;
        }
        save(&dir.join("record.json"), self)?;
        if !self.open() {
            crate::trace::remember_finished(dir, self);
        }
        Ok(())
    }

    /// Keep the newest consecutive unfinished drafts that can fit in one wire's
    /// worth of compact JSON. The actual request has other fields, so it may use less.
    fn bound_unfinished(&mut self) -> Result<()> {
        let (mut bytes, mut keep) = (2usize, 0usize); // Array brackets.
        for edits in self.unfinished.iter().rev() {
            let comma = if keep == 0 { 0 } else { 1 };
            let next = bytes
                .saturating_add(serde_json::to_vec(edits)?.len())
                .saturating_add(comma);
            if next > MAX {
                break;
            }
            bytes = next;
            keep += 1;
        }
        let old = self.unfinished.len() - keep;
        if old > 0 {
            drop(self.unfinished.drain(..old));
        }
        Ok(())
    }

    /// An event that is saved together with the next one.
    pub(crate) fn note(&mut self, kind: &str, detail: Value) {
        self.events.push(
            json!({"seq":self.events.len(),"run":self.id,"at":now(),"event":kind,"detail":detail}),
        );
    }

    /// Whether something can still become of it.
    pub(crate) fn open(&self) -> bool {
        matches!(
            self.status.as_str(),
            "running" | "paused" | "uncertain" | "held"
        )
    }

    /// Whether a run that is held, because its calls broke off, can go on.
    pub(crate) fn worker_recovered(&self, ledger: &Ledger) -> bool {
        self.worker_answers(ledger) || self.again_at().is_some_and(|at| at <= now())
    }

    /// When it stopped last, if it was for this reason, and which worker that was.
    pub(crate) fn stopped_for(&self, stage: &str) -> Option<(u64, &str)> {
        let over = |e: &&Value| {
            let what = e["event"].as_str();
            what.is_some_and(|what| ["held", "joined", "pool_changed"].contains(&what))
        };
        let last = self.events.iter().rev().find(|e| !over(e))?;
        let detail = (last["event"] == "worker_stopped").then_some(&last["detail"])?;
        let worker = detail["worker"]
            .as_str()
            .filter(|_| detail["stage"] == stage)?;
        Some((last["at"].as_u64()?, worker))
    }

    /// Who was signed out or out of reach when they were asked last, if nobody has gone on
    /// with the run since.
    pub(crate) fn away(&self) -> BTreeSet<String> {
        let since = |e: &&Value| {
            let what = e["event"].as_str();
            what.is_some_and(|what| ["probe", "unavailable", "paused"].contains(&what))
        };
        let seen = self.events.iter().rev().take_while(since);
        let seen = seen.filter_map(|e| e["detail"]["observations"].as_object());
        let mut asked = Map::new();
        for (id, seen) in seen.flatten() {
            asked
                .entry(id.clone())
                .or_insert(seen["state"] == "available");
        }
        asked.retain(|_, ready| !*ready);
        asked.into_keys().collect()
    }

    /// Whether an agent has answered since, or a person wants it tried again.
    pub(crate) fn worker_answers(&self, ledger: &Ledger) -> bool {
        let last = self.events.iter().rfind(|e| e["event"] != "pool_changed");
        last.is_some_and(|e| {
            e["event"] == RETRY
                || e["event"] == "held"
                    && e["detail"]["answers"]
                        .as_u64()
                        .is_some_and(|n| ledger.calls.answers > n)
        })
    }

    /// Whom it waits for since it last stopped, and until when at the latest.
    pub(crate) fn waits_for(&self) -> Option<&Value> {
        let last = self.events.iter().rfind(|e| e["event"] != "pool_changed")?;
        let detail = (last["event"] == "paused").then_some(&last["detail"])?;
        detail["waiting_for"].is_array().then_some(detail)
    }

    /// Each time that it was held because calls broke off, the latest first.
    pub(crate) fn holds(&self) -> impl Iterator<Item = &Value> {
        let events = self.events.iter().rev();
        events.filter(|e| e["event"] == "held" && e["detail"]["reason"] == "lost_calls")
    }

    /// When such a run is tried again if no agent answers before. Without that, one that
    /// nobody else could answer for would wait for good. Each wait is longer.
    pub(crate) fn again_at(&self) -> Option<u64> {
        let mut held = self.holds();
        let last = held.next().filter(|_| self.status == "held")?;
        let waited = last["detail"]["waited"].as_u64().unwrap_or(0);
        let at = last["at"].as_u64()?;
        // It was held while the clock was ahead, and nobody knows for how long by now.
        if at > now() {
            return Some(now());
        }
        Some((at + crate::rests::pause(held.count())).saturating_sub(waited))
    }

    /// What became of it, given whether a Spool works on it.
    pub(crate) fn state(&self, alive: bool) -> &str {
        match self.status.as_str() {
            "running" if !alive && self.unclear() => "uncertain",
            "running" if !alive => "interrupted",
            status => status,
        }
    }

    /// Give up a run whose lock the caller holds. What it cost stays spent, also of a call
    /// that broke off.
    pub(crate) fn abandon(&mut self, state: &Path, dir: &Path) -> Result<()> {
        self.give_up_call(dir)?;
        self.status = "abandoned".into();
        self.event(dir, "abandoned", json!({"refunded":false}))?;
        release(state, &self.id)
    }

    pub(crate) fn check_candidate(&self, dir: &Path) -> Result<()> {
        if self.candidate_sha256.is_some() {
            let candidate = dir.join("candidate");
            let (mut there, mut gone) = (Map::new(), vec![]);
            for (name, text) in self.checked()? {
                match text {
                    Some(text) => _ = there.insert(name.clone(), text.clone()),
                    None => gone.push(name),
                }
            }
            let back = |name: &&String| candidate.join(name).symlink_metadata().is_ok();
            let all = holds(&candidate, &there).and_then(|()| match gone.into_iter().find(back) {
                Some(name) => bail!("{name} is there again"),
                None => Ok(()),
            });
            all.context("verified candidate has changed")?;
        }
        Ok(())
    }

    /// What the answer changed that the last check saw.
    pub(crate) fn checked(&self) -> Result<&Map<Option<String>>> {
        let check = self.events.iter().rev().find(|e| e["event"] == "check");
        let step = check.context("missing check")?["detail"]["step"].as_u64();
        let prefix = format!("{}-writer-", step.context("missing attempt")?);
        let mut writers = self.replies.iter().filter(|(k, _)| k.starts_with(&prefix));
        let (_, writer) = writers.next().context("missing writer reply")?;
        ensure!(writers.next().is_none(), "ambiguous writer reply");
        Ok(&writer.edits)
    }

    pub fn summary(&self, dir: &Path) -> Result<Value> {
        self.check_candidate(dir)?;
        Ok(self.metadata(dir))
    }

    // A reserved successor counts as a handoff, but becomes the responding
    // writer only when its reply has been committed to the run.
    pub(crate) fn route(&self) -> (Option<&str>, u64) {
        let writer = self
            .events
            .iter()
            .rev()
            .find(|e| e["event"] == "reply" && e["detail"]["role"] == "writer")
            .and_then(|e| e["detail"]["worker"].as_str())
            .filter(|id| identifier(id).is_ok());
        let handoffs = self
            .events
            .iter()
            .filter(|e| e["event"] == "handoff")
            .count();
        (writer, handoffs as u64)
    }

    /// What this writer worked with when it answered last. Its worker can have moved on
    /// to another model since, and one call can get another one than the next.
    pub(crate) fn worked_with(&self, writer: &str) -> Option<name::Use> {
        let own = |e: &&Value| {
            e["detail"]["role"] == "writer" && e["detail"]["worker"].as_str() == Some(writer)
        };
        let mut said = self.events.iter().rev().filter(own);
        said.find_map(|e| name::used(&e["detail"]))
    }

    fn metadata(&self, dir: &Path) -> Value {
        let (writer, handoffs) = self.route();
        let mut out = json!({"run":self.id, "status":self.status,"all_in":self.all_in(),"writer":writer,"handoffs":handoffs, "units":self.units, "action":self.action, "live":self.live,
            "input_sha256":self.input_sha256,"policy_sha256":self.policy_sha256,"pool_sha256":self.pool_sha256,
            "candidate_sha256":self.candidate_sha256,
            "candidate":self.candidate_sha256.as_ref().map(|_|dir.join("candidate"))});
        if let Some(stage) = self.uncertain_stage() {
            out["stage"] = json!(stage);
        }
        if let Some(at) = self.again_at().filter(|at| *at > now()) {
            out["until"] = json!(at);
        }
        if self.status == "failed" {
            // Only its log says what went wrong.
            out["more"] = json!(format!("spool trace {}", self.id));
        }
        out
    }
}

/// Refuse a folder in which one of these files is missing, a link or not the same. What
/// else is there came later, as when a person runs the check in it, and is never read.
pub(crate) fn holds(dir: &Path, files: &Map<String>) -> Result<()> {
    for (name, text) in files {
        let mut path = dir.to_path_buf();
        let mut real = path.symlink_metadata().is_ok_and(|meta| meta.is_dir());
        for part in Path::new(name) {
            path.push(part);
            real &= path.symlink_metadata().is_ok_and(|m| !m.is_symlink());
        }
        let same = real && path.is_file() && fs::read(&path)? == text.as_bytes();
        ensure!(same, "{name} is not what was checked");
    }
    Ok(())
}

pub fn tree_hash(dir: &Path) -> Result<String> {
    fn visit(root: &Path, dir: &Path, files: &mut Map<String>) -> Result<()> {
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "candidate directory replaced"
        );
        for item in fs::read_dir(dir)? {
            let item = item?;
            let path = item.path();
            if item.file_type()?.is_dir() {
                visit(root, &path, files)?;
            } else {
                ensure!(item.file_type()?.is_file(), "unexpected entry in candidate");
                let name = path
                    .strip_prefix(root)?
                    .to_str()
                    .context("invalid file name")?;
                // Mission keys and patch paths always use forward slashes.
                #[cfg(windows)]
                let name = name.replace('\\', "/");
                files.insert(name.to_owned(), fs::read_to_string(path)?);
            }
        }
        Ok(())
    }
    let mut files = Map::new();
    visit(dir, dir, &mut files)?;
    hash(&files)
}

/// The record in the folder of a run. In a copied folder it names another run,
/// whose reservation is not covered by the lock of this one.
fn own_record(dir: &Path, id: &str) -> Result<Record> {
    let path = dir.join("record.json");
    ensure!(
        path.symlink_metadata()?.is_file(),
        "the record of {id} is not a regular file"
    );
    let rec: Record = read(&path)?;
    ensure!(rec.id == id, "the record of {id} belongs to another run");
    Ok(rec)
}

/// The record of a run to go on with, whose lock the caller holds. If nobody
/// heard how its last call went, that has to be over first.
pub(crate) fn reopen(state: &Path, dir: &Path, id: &str) -> Result<Record> {
    let mut rec = own_record(dir, id)?;
    let call = Ledger::load(state)?.pending.remove(id);
    if let Some(call) = &call {
        ensure!(call.over(&rec, dir), call.wait(&rec));
    }
    rec.give_up_call(dir)?;
    if call.is_some() {
        release(state, id)?;
    }
    Ok(rec)
}

pub fn settle(state: &Path, id: &str) -> Result<()> {
    // The record was deleted or damaged, so none is left to mark.
    // The units stay spent, but the reservation must not hold its slot forever.
    let dir = run_dir(state, id)?;
    // Lock first. A coordinator may save the record just before it lets go.
    let guard = dir.is_dir().then(|| lock(&dir.join("lock"))).transpose()?;
    let record = own_record(&dir, id);
    if record.is_err() && Ledger::load(state)?.pending.contains_key(id) {
        return release(state, id);
    }
    ensure!(guard.is_some(), "there is no run called {id}");
    let mut record = record?;
    ensure!(record.open(), "{id} is over");
    record.abandon(state, &dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::Window;
    use std::cell::Cell;

    #[test]
    fn operator_off_snapshot_is_optional_and_does_not_change_the_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LEDGER);
        assert_eq!(Ledger::off_snapshot(dir.path()), None);
        for bytes in [b"{".as_slice(), br#"{"off":42}"#.as_slice()] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(Ledger::off_snapshot(dir.path()), None);
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        let mut ledger = Ledger::default();
        for off in [
            std::collections::BTreeSet::new(),
            std::collections::BTreeSet::from(["wide".into()]),
        ] {
            ledger.off = off.clone();
            let bytes = serde_json::to_vec(&ledger).unwrap();
            fs::write(&path, &bytes).unwrap();
            assert_eq!(Ledger::off_snapshot(dir.path()), Some(off));
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn a_run_is_found_by_the_name_of_its_job() {
        let state = tempfile::tempdir().unwrap();
        let state = state.path();
        for run in ["q-mean", "q-both", "both"] {
            fs::create_dir_all(run_dir(state, run).unwrap()).unwrap();
        }
        let found = |id| past_run(state, id).map(|dir| dir.file_name().unwrap().to_owned());
        assert_eq!(found("mean").unwrap(), "q-mean");
        assert_eq!(found("q-mean").unwrap(), "q-mean");
        // Its own name comes first.
        assert_eq!(found("both").unwrap(), "both");
        let why = found("mode").unwrap_err().to_string();
        assert_eq!(why, "there is no run called mode");
    }

    #[test]
    fn a_lock_given_back_a_moment_later_is_not_busy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        let (writer, file) = (lock(&path).unwrap(), File::open(&path).unwrap());
        // Both ways to take it look again for a while before they give up.
        let began = std::time::Instant::now();
        assert!(share(&file).is_err() && lock(&path).is_err());
        assert!(began.elapsed() >= Duration::from_millis(80));
        // It is given back between two looks, however busy the computer is.
        let (looks, writer) = (Cell::new(0), Cell::new(Some(writer)));
        let look = || {
            if looks.replace(looks.get() + 1) == 2 {
                drop(writer.take());
            }
            file.try_lock()
        };
        patiently(look).unwrap();
        assert!(looks.get() > 2);
    }

    #[test]
    fn work_on_several_threads_keeps_the_order() {
        for n in [0, 1, 33, 1000] {
            let all: Vec<_> = (0..n).collect();
            assert_eq!(spread(&all, |n| n + 1), (1..=n).collect::<Vec<_>>());
        }
    }

    #[test]
    fn unchecked_drafts_wait_only_with_a_run_that_can_go_on() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("record.json");
        let drafts = json!([{"code":"unfinished text"}, {"code":null}]);
        let mut rec: Record = serde_json::from_value(json!({
            "id":"fixture","input_sha256":"","pool_sha256":"","policy_sha256":"",
            "action":"fixture","status":"running","units":3,"events":[],
            "candidate_sha256":null,
            "replies":{"1-reader-fixture":{"brief":"review","edits":{}}},
            "unfinished":drafts
        }))?;
        for status in ["running", "paused", "uncertain", "held"] {
            rec.status = status.into();
            rec.event(dir.path(), status, json!({}))?;
            let saved: Value = read(&path)?;
            assert_eq!(saved["unfinished"], drafts, "{status}");
            rec = serde_json::from_value(saved)?;
        }
        let pending = serde_json::to_value(rec)?;
        for status in ["failed", "abandoned", "already_passing", "verified"] {
            let mut finished: Record = serde_json::from_value(pending.clone())?;
            finished.status = status.into();
            finished.event(dir.path(), status, json!({}))?;
            let saved: Value = read(&path)?;
            assert!(saved.get("unfinished").is_none(), "{status}");
            assert!(finished.unfinished.is_empty(), "{status}");
            assert_eq!(saved["status"], status);
            assert_eq!(saved["units"], pending["units"]);
            assert_eq!(saved["replies"], pending["replies"]);
            assert_eq!(saved["candidate_sha256"], pending["candidate_sha256"]);
            let events = saved["events"].as_array().unwrap();
            let previous = pending["events"].as_array().unwrap();
            assert_eq!(&events[..previous.len()], previous.as_slice());
            assert_eq!(events.len(), previous.len() + 1);
            assert_eq!(events.last().unwrap()["event"], status);
        }
        Ok(())
    }

    #[test]
    fn pending_drafts_keep_the_newest_consecutive_wire_sized_history() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("record.json");
        let mut exact: Vec<Map<Option<String>>> = vec![
            Map::from([("code".into(), Some("older".into()))]),
            Map::from([
                ("code".into(), Some("\\\"\n🙂".into())),
                ("gone".into(), None),
            ]),
        ];
        let fill = MAX - serde_json::to_vec(&exact)?.len();
        let older = exact[0].get_mut("code").unwrap().as_mut().unwrap();
        older.push_str(&"a".repeat(fill));
        assert_eq!(serde_json::to_vec(&exact)?.len(), MAX);
        let mut overflow = exact.clone();
        overflow[0]
            .get_mut("code")
            .unwrap()
            .as_mut()
            .unwrap()
            .push('a');
        assert_eq!(serde_json::to_vec(&overflow)?.len(), MAX + 1);
        let newest = vec![overflow[1].clone()];
        let tightest = vec![overflow[0].clone()];
        assert!(serde_json::to_vec(&tightest)?.len() <= MAX);
        let mut cannot_skip = vec![Map::from([("code".into(), Some("tiny prior".into()))])];
        cannot_skip.extend(overflow.clone());
        let repeated = vec![newest[0].clone(), newest[0].clone()];
        for status in ["running", "paused", "uncertain", "held"] {
            for (before, expected) in [
                (&exact, &exact),
                (&overflow, &newest),
                (&cannot_skip, &newest),
                (&tightest, &tightest),
                (&repeated, &repeated),
            ] {
                let mut rec: Record = serde_json::from_value(json!({
                    "id":"fixture","input_sha256":"","pool_sha256":"","policy_sha256":"",
                    "action":"fixture","status":status,"units":3,"events":[],
                    "candidate_sha256":null,
                    "replies":{"1-reader-fixture":{"brief":"review","edits":{}}}
                }))?;
                rec.unfinished = before.to_vec();
                // A synthetic older checkpoint may still contain more than the limit.
                save(&path, &rec)?;
                let mut resumed: Record = read(&path)?;
                assert_eq!(&resumed.unfinished, before);
                resumed.event(dir.path(), status, json!({}))?;
                let saved: Record = read(&path)?;
                assert_eq!(&saved.unfinished, expected, "{status}");
                assert_eq!(&resumed.unfinished, expected);
                assert!(serde_json::to_vec(&saved.unfinished)?.len() <= MAX);
                assert_eq!(saved.status, status);
                assert_eq!(saved.units, rec.units);
                assert_eq!(
                    serde_json::to_value(&saved.replies)?,
                    serde_json::to_value(&rec.replies)?
                );
                assert_eq!(saved.candidate_sha256, rec.candidate_sha256);
                assert_eq!(saved.events.len(), 1);
                assert_eq!(saved.events[0]["event"], status);
            }
        }
        Ok(())
    }

    #[test]
    fn the_head_of_a_record_is_all_before_its_replies() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("record.json");
        let head = |most| record_head::<Value>(&path, most).ok();
        // More than one read takes, and it only looks as if the replies came.
        let text = "\n  \"replies\": {}}".repeat(3000);
        let full = json!({"action":text, "id":"q-job", "replies":{"ann":"done"}});
        save(&path, &full).unwrap();
        let mut bare = full.clone();
        bare["replies"] = json!({});
        assert_eq!(head(1 << 20), Some(bare));
        assert_eq!(head(1000), None);
        // On one line it cannot be told apart, so all of it is read.
        fs::write(&path, full.to_string()).unwrap();
        assert_eq!(head(1 << 20), Some(full));
        assert_eq!(head(1000), None);
        fs::write(&path, "{\"id\": \"q-job\"").unwrap();
        assert_eq!(head(1 << 20), None);
    }

    #[test]
    fn what_someone_looks_at_for_a_moment_can_still_be_moved() {
        let dir = tempfile::tempdir().unwrap();
        let [file, folder] = ["state.json", "folder"].map(|n| dir.path().join(n));
        save(&file, &0).unwrap();
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("inside"), "").unwrap();
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1);
        let open = [&file, &folder.join("inside")].map(|p| options.open(p).unwrap());
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                drop(open);
            });
            save(&file, &1).unwrap();
            rename(&folder, &dir.path().join("moved")).unwrap();
        });
        assert_eq!(read::<u8>(&file).unwrap(), 1);
        assert!(dir.path().join("moved/inside").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn what_passed_is_on_the_drive_before_a_record_can_name_it() -> Result<()> {
        use std::{cell::RefCell, os::unix::fs::MetadataExt};
        let mission: Mission = serde_json::from_value(json!({
            "version":1,"family":"repair","goal":"Finish the job.","root":".",
            "files":["code"],"writable":["code"],"verify":["unused"],"budget":1
        }))?;
        let names = ["code", "src/one", "src/deep/two"];
        let files: Map<_> = names.map(|name| (name.into(), format!("{name}\n"))).into();
        let dir = tempfile::tempdir()?;
        let dest = dir.path().join("candidate");
        // A drive that is full or gone leaves no candidate.
        let gone = |_: &File| bail!("the drive is gone");
        assert!(keep_candidate_with(dir.path(), &mission, &files, gone).is_err());
        assert!(!dest.exists());

        let flushed = RefCell::new(BTreeSet::new());
        let flush = |file: &File| {
            assert!(!dest.exists(), "it has its name before it is flushed");
            assert!(flushed.borrow_mut().insert(file.metadata()?.ino()), "once");
            Ok(())
        };
        keep_candidate_with(dir.path(), &mission, &files, flush)?;
        let all = names.into_iter().chain(["", "src", "src/deep"]);
        let all = all.map(|name| Ok(fs::metadata(dest.join(name))?.ino()));
        assert_eq!(*flushed.borrow(), all.collect::<Result<_>>()?);
        assert_eq!(tree_hash(&dest)?, hash(&files)?);
        Ok(())
    }

    #[test]
    fn nested_candidate_paths_use_mission_separators() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let files = Map::from([("src/nested/code.txt".into(), "line\n".to_string())]);
        let tree = dir.path().join("candidate");
        materialize(&tree, &files)?;
        assert_eq!(tree_hash(&tree)?, hash(&files)?);
        save(&dir.path().join("state.json"), &0)?;
        save(&dir.path().join("state.json"), &1)?;
        assert_eq!(read::<u8>(&dir.path().join("state.json"))?, 1);
        Ok(())
    }

    #[test]
    fn a_waiting_reservation_allows_revocation_and_rechecks_before_spending() -> Result<()> {
        use std::{
            sync::mpsc,
            thread,
            time::{Duration, Instant},
        };
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let team = path.join("team.lock");
        File::create(&team)?;
        let capacity = lock(&path.join("capacity.lock"))?;
        let (tx, rx) = mpsc::channel();
        thread::scope(|scope| -> Result<()> {
            let writer = scope.spawn(|| {
                let check = || {
                    let guard = File::open(&team)?;
                    guard.try_lock_shared()?;
                    ensure!(!path.join("revoked").try_exists()?, "revoked");
                    tx.send(())?;
                    Ok(guard)
                };
                change_authorized(path, Some(&check), |_| Ok(()))
            });
            let timeout = Duration::from_secs(5);
            let signaled = rx.recv_timeout(timeout);
            // The writer must release its shared team lock while waiting.
            // Release capacity even on a broken implementation.
            let end = Instant::now() + timeout;
            let mut revoked = false;
            while signaled.is_ok() && Instant::now() < end {
                if let Ok(_guard) = lock(&team) {
                    revoked = File::create(path.join("revoked")).is_ok();
                    break;
                }
                thread::sleep(Duration::from_millis(2));
            }
            drop(capacity);
            let result = writer.join().unwrap();
            assert!(revoked);
            assert_eq!(result.unwrap_err().to_string(), "revoked");
            assert!(!path.join("capacity.json").exists());
            Ok(())
        })
    }

    /// A run in a call that somebody elsewhere works on, or did.
    fn called(state: &Path, at: u64, until: Option<u64>) -> PathBuf {
        let dir = state.join("runs/job");
        fs::create_dir_all(&dir).unwrap();
        let sent = json!({"event":"dispatch","at":at,
            "detail":{"step":1,"role":"writer","workers":["far"]}});
        let record = json!({"id":"job","input_sha256":"","pool_sha256":"","policy_sha256":"",
            "action":"","status":"running","units":1,"events":[sent],"candidate_sha256":null,
            "replies":{}});
        fs::write(dir.join("record.json"), record.to_string()).unwrap();
        let call = json!({"groups":["account"],"step":1,"role":"writer","total_units":1,
            "until":until});
        let ledger = json!({"spent":{"account":1},"pending":{"job":call}});
        fs::write(state.join("capacity.json"), ledger.to_string()).unwrap();
        dir
    }

    #[test]
    fn capacity_liveness_at_scale() -> Result<()> {
        for total in [10, 100, 1_000] {
            let state = tempfile::tempdir()?;
            let state = state.path();
            let call = || Reservation {
                groups: vec!["account".into()],
                step: 1,
                role: "writer".into(),
                total_units: 1,
                until: Some(now() + LONGEST),
                first: false,
            };
            let mut ledger = Ledger::default();
            let mut guards = vec![];
            for n in 0..=total {
                let id = format!("run-{n}");
                let dir = run_dir(state, &id)?;
                fs::create_dir_all(&dir)?;
                guards.push(lock_run(&dir)?);
                if n != total {
                    ledger.pending.insert(id, call());
                }
            }
            ledger.save(state)?;
            LIVENESS_PROBES.set(0);
            let id = format!("run-{total}");
            change(state, |ledger| {
                assert_eq!(ledger.pending.len(), total);
                ledger.pending.insert(id.clone(), call());
                Ok(())
            })?;
            let reserve = LIVENESS_PROBES.replace(0);
            release(state, &id)?;
            let settle = LIVENESS_PROBES.get();
            println!("{total} pending reservations: reserve={reserve}, settle={settle}");
            assert_eq!((reserve, settle), (0, 0));
        }
        Ok(())
    }

    #[test]
    fn a_call_keeps_its_place_as_long_as_its_agent_may_work() -> Result<()> {
        let state = tempfile::tempdir()?;
        let state = state.path();
        let held = || Ledger::load(state).map(|l| l.pending.contains_key("job"));
        called(state, now(), Some(now() + 60));
        assert!(held()?);
        let dir = called(state, now(), Some(1));
        assert!(!held()?);
        // Whoever still waits for the answer knows better. The computer slept, and
        // its call did so too.
        let waits = lock(&dir.join("lock"))?;
        assert!(held()?);
        waits.unlock()?;
        assert!(!held()?);
        // Versions up to 0.1.8 did not write down when a call ends.
        called(state, now() + 60 - LONGEST, None);
        assert!(held()?);
        called(state, now() - LONGEST, None);
        assert!(!held()?);
        Ok(())
    }

    #[test]
    fn a_dropped_run_lock_goes_through_recovery_on_the_next_load() -> Result<()> {
        let state = tempfile::tempdir()?;
        let state = state.path();
        let dir = called(state, now(), Some(1));
        let waits = lock_run(&dir)?;
        LIVENESS_PROBES.set(0);
        assert!(Ledger::load(state)?.pending.contains_key("job"));
        assert_eq!(LIVENESS_PROBES.get(), 0);
        let _copy = waits.file.try_clone()?;
        drop(waits);
        assert!(!Ledger::load(state)?.pending.contains_key("job"));
        assert_eq!(LIVENESS_PROBES.get(), 1);
        assert_eq!(Ledger::load(state)?.spent["account"], 1);
        Ok(())
    }

    #[test]
    fn a_session_elsewhere_has_a_place_until_its_time_is_up() -> Result<()> {
        let (p, state) = (pool(), tempfile::tempdir()?);
        let path = state.path().join("capacity.json");
        for (until, free) in [(now() + 60, false), (now(), true)] {
            let sessions = json!({"job":["account", until]});
            save(&path, &json!({"spent":{},"pending":{},"sessions":sessions}))?;
            let mut ledger = Ledger::load(state.path())?;
            let report = crate::meter::usage(&p, state.path(), false, &[])?;
            assert_eq!(report["groups"]["account"]["active"], u8::from(!free));
            let mut fits = |id: &str| ledger.stage_at(&p, &[id.into()], now()).is_ok();
            assert_eq!((fits("alias"), fits("backup")), (free, true));
        }
        Ok(())
    }

    fn pool() -> Pool {
        let pool: Pool = serde_json::from_value(json!({
            "version":1,"default":"solo",
            "windows":{"meter":{"kind":"observed","limit":1,"max_age_seconds":30}},
            "groups":{"account":{"billing":"subscription","slots":1,"limit":10},
                      "other":{"billing":"local","slots":1,"limit":10}},
            "resources":{
                "primary":{"group":"account","units":1,"context_bytes":100,"command":["unused"],"windows":["meter"]},
                "alias":{"group":"account","units":1,"context_bytes":100,"command":["unused"]},
                "backup":{"group":"other","units":1,"context_bytes":100,"command":["unused"]}
            },
            "actions":{"solo":{"writer":"primary"}}
        })).unwrap();
        pool.validate().unwrap();
        pool
    }

    #[test]
    fn occupancy_matches_busy_for_leader_reservations() {
        let pool = pool();
        for first in [false, true] {
            let mut ledger = Ledger {
                first,
                ..Ledger::default()
            };
            ledger.pending.insert(
                "leader".into(),
                Reservation {
                    groups: vec!["account".into(), "account".into(), "other".into()],
                    step: 1,
                    role: "readers".into(),
                    total_units: 3,
                    until: None,
                    first: true,
                },
            );
            ledger
                .sessions
                .insert("session".into(), ("account".into(), 10));
            let occupancy = ledger.occupancy(true);
            for (id, group) in &pool.groups {
                assert_eq!(occupancy.busy(id, group) as usize, ledger.busy(&pool, id));
            }
        }
    }

    #[test]
    fn a_leader_has_a_place_beside_the_jobs_and_takes_none_from_them() {
        let (pool, call) = (pool(), |first| Reservation {
            groups: vec!["account".into(), "other".into()],
            step: 1,
            role: "writer".into(),
            total_units: 1,
            until: None,
            first,
        });
        let fits = |running: &[bool], first: bool, key: &str| {
            let mut ledger = Ledger {
                first,
                ..Ledger::default()
            };
            for (n, first) in running.iter().enumerate() {
                ledger.pending.insert(n.to_string(), call(*first));
            }
            ledger.off.insert("alias".into());
            ledger.stage_at(&pool, &[key.to_owned()], 1).is_ok()
        };
        // It never waits for a job, also where jobs get no work. One question at a time.
        assert!(fits(&[false], true, "alias"));
        assert!(!fits(&[], false, "alias"));
        assert!(!fits(&[false, true], true, "alias"));
        // A job finds its place free, although the leader works there.
        let mut roomy = pool.clone();
        roomy.resources.get_mut("primary").unwrap().windows.clear();
        let mut ledger = Ledger::default();
        ledger.pending.insert("lead".into(), call(true));
        let keys = ["primary".to_owned()];
        assert!(ledger.clone().stage_at(&roomy, &keys, 1).is_ok());
        ledger.pending.insert("job".into(), call(false));
        assert!(ledger.stage_at(&roomy, &keys, 1).is_err());
        // A computer of one's own only has room for so many models.
        assert!(!fits(&[false], true, "backup"));
        assert!(!fits(&[true], false, "backup"));
    }

    #[test]
    fn recovery_checks_shared_grants_without_debiting_or_assuming_a_meter_reset() -> Result<()> {
        let mut p = pool();
        p.windows.insert(
            "grant".into(),
            Window::Expires {
                limit: 2,
                expires_at: 300,
            },
        );
        for key in ["account", "other"] {
            p.groups.get_mut(key).unwrap().windows.push("grant".into());
        }
        p.groups.get_mut("account").unwrap().expires_at = Some(200);
        p.validate()?;
        let mut l = Ledger::default();
        // A missing observed reading can recover, and the two groups can
        // exactly cover the whole route. No change to live admission.
        assert!(l.can_recover(&p, &["primary", "backup"], 100)?);
        assert!(l.clone().stage_at(&p, &["primary".into()], 100).is_err());
        l.stage_at(&p, &["backup".into()], 101)?;
        assert!(!l.can_recover(&p, &["primary", "backup"], 102)?);
        assert!(l.can_recover(&p, &["primary"], 199)?);
        assert!(!l.can_recover(&p, &["primary"], 200)?);
        assert!(l.can_recover(&p, &["backup"], 299)?);
        assert!(!l.can_recover(&p, &["backup"], 300)?);
        assert_eq!(l.usage.remaining(&p, "grant", 299)?, 1);
        Ok(())
    }

    #[test]
    fn quota_stop_pauses_aliases_across_restart_without_refunding_spend() -> Result<()> {
        let p = pool();
        let mut l = Ledger::default();
        l.usage.observe(&p, "meter", 10_000, 900, 100, 100)?;
        l.stage_at(&p, &["primary".into()], 100)?;
        // Even the last available unit has a known provider reset.
        assert_eq!(l.usage.priority(&p, "primary", 101), None);
        l.pause_group(&p, "primary", None, 101);
        l.pause_group(&p, "alias", None, 105);
        let mut l: Ledger = serde_json::from_slice(&serde_json::to_vec(&l)?)?;
        assert_eq!(l.paused_until("account", 899), Some(900));
        // People read this, also with a job that waits.
        for until in [900, 900 + 2 * 86_400] {
            let said = crate::leftover::named(until, 899);
            let mut l = l.clone();
            l.cooldowns.insert("account".into(), until);
            let refused = l.stage_at(&p, &["alias".into()], 899).unwrap_err();
            assert_eq!(
                refused.to_string(),
                format!("group account paused until {said}")
            );
        }
        l.stage_at(&p, &["backup".into()], 899)?;
        assert_eq!(l.spent["account"], 1);
        assert_eq!(l.paused_until("account", 900), None);
        // Finishing a pause cannot restore an expired reading.
        assert!(l.stage_at(&p, &["primary".into()], 900).is_err());
        l.stage_at(&p, &["alias".into()], 900)?;
        assert_eq!(l.spent["account"], 2);
        Ok(())
    }

    #[test]
    fn missing_stale_and_withdrawn_readings_cannot_set_a_long_pause() -> Result<()> {
        let p = pool();
        let mut l = Ledger::default();
        l.pause_group(&p, "primary", None, 99);
        assert_eq!(l.paused_until("account", 99), Some(399));
        l.usage.observe(&p, "meter", 10_000, 900, 100, 100)?;
        l.block_window(
            "meter",
            MeterFailure {
                at: 110,
                passive: true,
                disabled: false,
            },
        );
        l.pause_group(&p, "primary", None, 110);
        assert_eq!(l.paused_until("account", 110), Some(410));
        l.clear_window("meter");
        l.pause_group(&p, "primary", None, 130);
        assert_eq!(l.paused_until("account", 130), Some(430));
        Ok(())
    }

    fn two_window_pool() -> Pool {
        let mut p = pool();
        p.windows.insert(
            "week".into(),
            Window::Observed {
                limit: 5,
                max_age_seconds: 600,
                estimate: false,
            },
        );
        p.groups.get_mut("account").unwrap().windows = vec!["week".into()];
        p.validate().unwrap();
        p
    }

    #[test]
    fn short_reset_during_dispatch_does_not_pause_aliases_for_a_week() -> Result<()> {
        let p = two_window_pool();
        let mut l = Ledger::default();
        l.usage.observe(&p, "week", 10_000, 604_900, 100, 100)?;
        l.usage.observe(&p, "meter", 10_000, 110, 100, 100)?;
        l.stage_at(&p, &["primary".into()], 108)?;
        // The short window was current at reservation but expired before
        // the provider's terminal quota response reached the coordinator.
        l.pause_group(&p, "primary", None, 110);
        let mut l: Ledger = serde_json::from_slice(&serde_json::to_vec(&l)?)?;
        assert_eq!(l.paused_until("account", 110), Some(410));
        l.stage_at(&p, &["backup".into()], 111)?;
        assert!(l.stage_at(&p, &["alias".into()], 409).is_err());
        assert_eq!(l.paused_until("account", 410), None);
        assert!(l.stage_at(&p, &["primary".into()], 410).is_err());
        assert_eq!(l.spent["account"], 1);
        l.usage.observe(&p, "meter", 10_000, 500, 410, 410)?;
        l.stage_at(&p, &["primary".into()], 410)?;
        assert_eq!(l.spent["account"], 2);
        Ok(())
    }

    #[test]
    fn unknown_sibling_deadlines_do_not_displace_earlier_resets_or_prior_pauses() -> Result<()> {
        let p = two_window_pool();
        let mut l = Ledger::default();
        l.usage.observe(&p, "week", 0, 604_900, 100, 100)?;
        l.pause_group(&p, "primary", None, 100); // missing
        assert_eq!(l.paused_until("account", 100), Some(400));
        l.usage.observe(&p, "meter", 10_000, 900, 100, 100)?;
        l.block_window(
            "meter",
            MeterFailure {
                at: 110,
                passive: false,
                disabled: true,
            },
        );
        l.pause_group(&p, "primary", None, 110);
        assert_eq!(l.paused_until("account", 110), Some(410));
        l.clear_window("meter");
        l.pause_group(&p, "primary", None, 130); // short stale, weekly still fresh
        assert_eq!(l.paused_until("account", 130), Some(430));
        l.pause_group(&p, "alias", None, 131);
        l.pause_group(&p, "primary", None, 132);
        assert_eq!(l.paused_until("account", 132), Some(604_900));

        let mut early = Ledger::default();
        early.usage.observe(&p, "week", 10_000, 200, 100, 100)?;
        early.pause_group(&p, "primary", None, 100);
        assert_eq!(early.paused_until("account", 100), Some(200));
        Ok(())
    }

    /// The clock was a month ahead for one refused call.
    #[test]
    fn a_pause_from_a_clock_that_was_ahead_is_over() -> Result<()> {
        let p = two_window_pool();
        let (at, ahead) = (1_000_000, 4_000_000);
        let mut l = Ledger::default();
        l.pause_group(&p, "alias", Some(ahead + 9000), ahead);
        assert_eq!(l.paused_until("account", ahead + 1), Some(ahead + 9000));
        let mut l: Ledger = serde_json::from_slice(&serde_json::to_vec(&l)?)?;
        assert_eq!(l.paused_until("account", at), None);
        // The next one counts by the clock of now, and a shorter one does not end it.
        l.pause_group(&p, "alias", Some(at + 900), at);
        assert_eq!(l.paused_until("account", at), Some(at + 900));
        l.pause_group(&p, "alias", Some(at + 600), at + 1);
        assert_eq!(l.paused_until("account", at + 1), Some(at + 900));
        Ok(())
    }

    #[test]
    fn a_limit_of_one_model_leaves_the_others_of_its_account() -> Result<()> {
        let p = pool();
        let mut l = Ledger::default();
        l.usage.observe(&p, "meter", 10_000, 900, 100, 100)?;
        l.pause_worker("primary", Some(700), 101);
        let mut l: Ledger = serde_json::from_slice(&serde_json::to_vec(&l)?)?;
        let refused = l.stage_at(&p, &["primary".into()], 102).unwrap_err();
        assert_eq!(
            refused.to_string(),
            format!(
                "primary rests until {}, its model has reached a limit of its own",
                crate::leftover::named(700, 102)
            )
        );
        l.stage_at(&p, &["alias".into()], 103)?;
        l.usage.observe(&p, "meter", 10_000, 900, 690, 690)?;
        l.stage_at(&p, &["primary".into()], 700)?;
        // Without a time, or with one that cannot be, it is asked again soon.
        for named in [None, Some(90), Some(100 + 2 * LONGEST_LIMIT)] {
            let mut l = Ledger::default();
            l.pause_worker("primary", named, 100);
            assert_eq!(l.rests["primary"].until, 400);
        }
        Ok(())
    }

    #[test]
    fn a_refusal_without_a_time_waits_only_for_a_limit_that_is_used_up() -> Result<()> {
        let p = two_window_pool();
        // `alias` has only the week, which has five units and ends in seven days.
        for (left, until) in [(10_000, 400), (7_000, 400), (100, 604_900), (0, 604_900)] {
            let mut l = Ledger::default();
            l.usage.observe(&p, "week", left, 604_900, 100, 100)?;
            l.pause_group(&p, "alias", None, 100);
            assert_eq!(l.paused_until("account", 100), Some(until), "{left}");
            // A provider that names a time knows better.
            l.pause_group(&p, "alias", Some(90_000), 100);
            assert_eq!(l.paused_until("account", 100), Some(until.max(90_000)));
        }
        Ok(())
    }

    #[test]
    fn earliest_future_deadline_can_be_a_group_expiry_or_a_rolling_release() -> Result<()> {
        let mut p = pool();
        p.windows.insert(
            "meter".into(),
            Window::Rolling {
                seconds: 600,
                limit: 1,
            },
        );
        p.windows.insert(
            "promo".into(),
            Window::Expires {
                expires_at: 710,
                limit: 1,
            },
        );
        p.groups.get_mut("account").unwrap().windows = vec!["promo".into()];
        let mut l = Ledger::default();
        l.stage_at(&p, &["primary".into()], 90)?;
        let mut expiring = l.clone();
        let mut promo = l.clone();
        promo.pause_group(&p, "alias", None, 100);
        assert_eq!(promo.paused_until("account", 100), Some(710));
        l.pause_group(&p, "primary", None, 100);
        assert_eq!(l.paused_until("account", 100), Some(690));
        p.groups.get_mut("account").unwrap().expires_at = Some(650);
        expiring.pause_group(&p, "primary", None, 100);
        assert_eq!(expiring.paused_until("account", 100), Some(650));
        assert!(expiring.stage_at(&p, &["alias".into()], 650).is_err());
        Ok(())
    }

    #[test]
    fn legacy_ledger_and_group_report_preserve_balances_and_pending_work() -> Result<()> {
        let p = pool();
        let legacy = json!({"spent":{"account":2},"pending":{
            "prior":{"groups":["other"],"step":1,"role":"writer","total_units":1}
        }});
        let mut l: Ledger = serde_json::from_value(legacy.clone())?;
        assert_eq!(json!(l), legacy);
        let at = now();
        l.pause_group(&p, "alias", None, at);
        let dir = tempfile::tempdir()?;
        save(&dir.path().join("capacity.json"), &l)?;
        let report = crate::meter::usage(&p, dir.path(), false, &[])?;
        assert_eq!(report["groups"]["account"]["paused_until"], at + 300);
        assert_eq!(report["groups"]["account"]["remaining"], 8);
        assert!(report["groups"]["other"]["paused_until"].is_null());
        assert_eq!(report["pending"], legacy["pending"]);
        Ok(())
    }
}
