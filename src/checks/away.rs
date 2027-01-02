//! Checks on another computer of the same person, where that is sooner.
//!
//! A check that has not begun here can go to a computer that the pool names under
//! `checks`. It gets the files by content, in Spool's own folder there, and says how
//! each check went. While this computer has room it waits for nobody: what the
//! other one has not finished begins here as well. A pass counts for the tools it
//! was made with. What fails there runs here, because something can be missing there.
//!
//! The other side is this same program, started over SSH. It lives as long as it
//! hears something, so a broken connection leaves nothing at work there.
use super::*;
use crate::{
    compute,
    prove::{self, Proof},
    spec::digest,
    storage::Folder,
    store::{self, lock_file},
};
use std::{
    io::{BufRead, BufReader, Read, Write, stdin, stdout},
    process::Child,
    sync::{
        MutexGuard,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

/// How long the first answer of a computer is waited for before its work begins here.
const CALL: Duration = Duration::from_secs(6);
/// One that is awake has said something by then. From one that is asleep nothing is
/// heard until ssh gives up, so others are called meanwhile.
const AWAKE: Duration = Duration::from_secs(3);
/// Each side says something this often, and is given up after so much silence.
const BEAT: Duration = Duration::from_secs(2);
const SILENCE: Duration = Duration::from_secs(12);
/// More than the names of all files in a large project. A line that never ends would take
/// all memory.
const LINE: u64 = 64 << 20;
/// A computer with nothing to do for this long is free for other runs.
const REST: Duration = Duration::from_secs(3);
/// Contents there are sent anew when they take more than this, and stored anew here.
pub(super) const CONTENTS: u64 = 1 << 30;
/// Runs of this computer on one other at once, even if that says it has room for more.
const MOST: usize = 16;
/// For how many seconds it is known here what another computer did.
const HOUR: u64 = 3600;
/// Disk that a first build takes, where nobody knows better.
pub(super) const BUILD: u64 = 3 << 30;
/// Below the home folder there.
pub(super) const FOLDER: &str = "spool-home/checks";

/// How a check went on one other computer.
#[derive(Clone, Deserialize, Serialize)]
struct Row {
    seconds: f64,
    at: u64,
    failed: bool,
}

/// What this repository knows about one other computer.
#[derive(Default, Deserialize, Serialize)]
struct Known {
    tools: Vec<String>,
    rows: Map<Row>,
}

enum State {
    Calling(Instant),
    Ready,
    Working(Instant),
    /// Not there, busy with other work or in the hands of another Spool here.
    Gone,
}

pub(super) struct Peer {
    host: String,
    file: PathBuf,
    known: Known,
    cores: usize,
    /// Groups with a build that is still there, and the disk that others may take.
    warm: BTreeSet<String>,
    room: u64,
    state: State,
    /// This run has begun a call, or still holds the line.
    calling: bool,
    /// It has said something in that call.
    answers: bool,
    passed: usize,
    seconds: f64,
    why: Option<String>,
}

fn name_of(host: &str) -> String {
    digest(host.as_bytes())[..16].into()
}

pub(super) fn peers(memory: &Path, hosts: &[String]) -> Vec<Peer> {
    let mut hosts: Vec<_> = hosts.iter().collect();
    hosts.sort_by_key(|host| Place::of(host).is_ok_and(|place| place.silent()));
    let each = hosts.into_iter().map(|host| {
        let file = memory.join("away").join(name_of(host) + ".json");
        Peer {
            host: host.clone(),
            known: read(&file).unwrap_or_default(),
            file,
            cores: 1,
            warm: BTreeSet::new(),
            room: u64::MAX,
            state: State::Calling(Instant::now()),
            calling: false,
            answers: false,
            passed: 0,
            seconds: 0.0,
            why: None,
        }
    });
    each.collect()
}

impl Peer {
    pub(super) fn tools(&self) -> Option<&[String]> {
        (!self.known.tools.is_empty()).then_some(&self.known.tools)
    }

    /// Seconds it took there, as long as that says something about today.
    fn time(&self, id: &str) -> Option<f64> {
        let row = self.known.rows.get(id)?;
        (!row.failed && now().saturating_sub(row.at) < DAY).then_some(row.seconds)
    }

    /// It cannot do this one, unless something changed since yesterday.
    fn fails(&self, id: &str) -> bool {
        let row = self.known.rows.get(id);
        row.is_some_and(|row| row.failed && now().saturating_sub(row.at) < DAY)
    }

    fn note(&mut self, id: &str, seconds: f64, failed: bool) {
        let row = Row {
            seconds,
            at: now(),
            failed,
        };
        self.known.rows.insert(id.into(), row);
    }

    /// Runs at the same time learn about it too.
    fn keep(&self) -> Result<()> {
        fs::create_dir_all(self.file.parent().context("missing parent")?)?;
        let _guard = store::wait(&self.file.with_extension("lock"))?;
        let mut all: Known = read(&self.file).unwrap_or_default();
        if all.tools != self.known.tools {
            all = Known::default();
        }
        all.tools.clone_from(&self.known.tools);
        for (id, row) in &self.known.rows {
            if all.rows.get(id).is_none_or(|other| other.at <= row.at) {
                all.rows.insert(id.clone(), row.clone());
            }
        }
        save(&self.file, &all)
    }

    /// Seconds until it has done what it works on now.
    fn left(&self) -> f64 {
        match self.state {
            State::Working(until) => until
                .saturating_duration_since(Instant::now())
                .as_secs_f64(),
            _ => 0.0,
        }
    }
}

/// Until something changed. What other computers do also changes with time.
pub(super) fn wait<'g, 'a, 'b>(
    changed: &Condvar,
    board: MutexGuard<'g, Board<'a, 'b>>,
) -> MutexGuard<'g, Board<'a, 'b>> {
    if board.away.peers.is_empty() {
        return changed.wait(board).expect("checks");
    }
    let brief = Duration::from_millis(200);
    changed.wait_timeout(board, brief).expect("checks").0
}

/// The group whose build a task needs or makes.
fn builds<'a>(task: &Task<'a, '_>) -> Option<&'a Group> {
    let group = match task {
        Task::Build(group, _) => *group,
        Task::Check(check, _) | Task::Again(check, ..) => check.group,
    };
    group.built().then_some(group)
}

/// The checks of a task that has not begun.
fn ids<'t>(task: &'t Task) -> Vec<&'t str> {
    match task {
        Task::Build(_, own) => own.iter().map(|c| c.id.as_str()).collect(),
        Task::Check(check, _) | Task::Again(check, ..) => vec![&check.id],
    }
}

/// How long a task takes with so many cores, if each part of it is known.
fn cost(task: &Task, time: impl Fn(&str) -> Option<f64>, all: usize) -> Option<f64> {
    let Task::Build(group, own) = task else {
        return time(ids(task)[0]);
    };
    let build = if group.first.is_empty() {
        0.0
    } else {
        time(&first(group))?
    };
    let (mut sum, mut longest) = (0.0, 0.0_f64);
    for check in own {
        let seconds = time(&check.id)?;
        sum += seconds * check.group.cores.min(all) as f64 / all as f64;
        longest = longest.max(seconds);
    }
    Some(build + longest.max(sum))
}

struct Lent<'a, 'b> {
    peer: usize,
    task: Task<'a, 'b>,
    since: Instant,
    /// After that it begins here as well.
    most: Duration,
}

/// What of a run may happen on other computers. The board holds it.
#[derive(Default)]
pub(super) struct Away<'a, 'b> {
    peers: Vec<Peer>,
    /// These wait for their turn here. Until it comes, another computer can have them.
    waiting: Vec<(usize, Task<'a, 'b>)>,
    tickets: usize,
    lent: Vec<Lent<'a, 'b>>,
    /// Checks and builds that failed on one of them, so they need to run here.
    failed: Map<usize>,
    /// Seconds each check took here.
    here: Map<f64>,
    /// Bytes that the build of each group takes.
    sizes: Map<u64>,
    jobs: usize,
    /// Somebody asked to leave all they can do to them.
    asked: bool,
}

impl<'a, 'b> Away<'a, 'b> {
    pub(super) fn new(
        peers: Vec<Peer>,
        habits: &Map<Habit>,
        room: &Room,
        plan: &Plan,
        jobs: usize,
        asked: bool,
    ) -> Self {
        let size = |g: &Group| (g.id.clone(), room.size(g));
        let time = |(id, h): (&String, &Habit)| (id.clone(), h.seconds);
        Self {
            peers,
            here: habits.iter().map(time).collect(),
            sizes: plan.groups.iter().map(size).collect(),
            jobs,
            asked,
            ..Self::default()
        }
    }

    pub(super) fn works(&self) -> bool {
        !self.lent.is_empty()
    }

    /// Whether this computer has enough to do without it.
    fn full(&self) -> bool {
        self.asked || cores::crowded()
    }

    /// Whether another computer would be done with it sooner. Nobody knows the
    /// first time, so it is tried.
    fn suits(&self, task: &Task, n: usize) -> bool {
        let peer = &self.peers[n];
        let group = match task {
            Task::Build(group, _) => group,
            // It uses what was built here.
            Task::Check(_, Some(_)) | Task::Again(..) => return false,
            Task::Check(check, None) => check.group,
        };
        let able = |id: &str| !self.failed.contains_key(id) && !peer.fails(id);
        // What this computer has set would be missing there.
        let own = |g: &Group| g.env.iter().any(|name| std::env::var_os(name).is_some());
        let sets = match task {
            Task::Build(_, checks) => own(group) || checks.iter().any(|c| own(c.group)),
            _ => own(group),
        };
        let fits = builds(task).is_none_or(|g| self.takes(g, n) <= peer.room);
        if sets || !fits || !able(&first(group)) || !ids(task).into_iter().all(able) {
            return false;
        }
        let there = cost(task, |id| peer.time(id), peer.cores);
        let here = cost(task, |id| self.here.get(id).copied(), self.jobs);
        match there.zip(here) {
            Some((there, here)) => self.asked || peer.left() + there <= here,
            None => self.asked || peer.left() == 0.0,
        }
    }

    /// The disk that a build still needs there.
    fn takes(&self, group: &Group, n: usize) -> u64 {
        if self.peers[n].warm.contains(&group.id) {
            return 0;
        }
        self.sizes.get(&group.id).copied().unwrap_or_default()
    }

    /// Whether this computer should let it lie for another one.
    pub(super) fn leaves(&self, task: &Task) -> bool {
        let soon = |peer: &Peer| match peer.state {
            State::Calling(since) => self.asked || since.elapsed() < CALL,
            State::Ready => true,
            State::Working(until) => Instant::now() < until,
            State::Gone => false,
        };
        let mut peers = self.peers.iter().enumerate().filter(|(_, p)| soon(p));
        self.full() && peers.any(|(n, _)| self.suits(task, n))
    }

    /// A task that another computer has, for one that has nothing else to do.
    pub(super) fn back(&mut self, fits: impl Fn(&Task) -> bool) -> Option<Task<'a, 'b>> {
        let full = self.lent.is_empty() || self.full();
        // With room here, it need not wait for the slowest the other one can be.
        let late = |l: &Lent| {
            let left = l.most.saturating_sub(l.since.elapsed()).as_secs_f64();
            let here = || cost(&l.task, |id| self.here.get(id).copied(), self.jobs);
            left == 0.0 || !full && here().is_some_and(|here| here < left)
        };
        let n = (self.lent.iter()).position(|l| late(l) && fits(&l.task))?;
        let lent = self.lent.remove(n);
        let past = lent.since.elapsed();
        // It was wrong about that computer, which counts the next time.
        if past >= lent.most && !lent.most.is_zero() {
            for id in ids(&lent.task) {
                self.peers[lent.peer].note(id, 2.0 * past.as_secs_f64(), false);
            }
        }
        Some(lent.task)
    }

    /// This worked here at once. If it failed on another computer, that one cannot do it.
    pub(super) fn works_here(&mut self, id: &str) {
        if let Some(n) = self.failed.get(id) {
            self.peers[*n].note(id, 0.0, true);
        }
    }

    /// Nobody needs what other computers still work on.
    pub(super) fn end(&mut self) {
        self.lent.clear();
    }

    /// What was done elsewhere, and why no more.
    pub(super) fn report(&self) -> Result<Vec<Value>> {
        let mut rows = vec![];
        for peer in &self.peers {
            if !peer.known.rows.is_empty() || !peer.known.tools.is_empty() {
                peer.keep()?;
            }
            if peer.passed > 0 || peer.why.is_some() {
                rows.push(json!({"computer":peer.host,"passed":peer.passed,
                    "seconds":peer.seconds.round(),"ended":peer.why}));
            }
        }
        Ok(rows)
    }
}

impl<'a, 'b> Board<'a, 'b> {
    /// Give a computer as much as it has cores for, and what fits beside the longest
    /// of these. What waits for a turn here is next.
    fn lend(&mut self, n: usize) -> bool {
        let all = self.away.peers[n].cores;
        let (since, mut used, mut sum, mut longest) = (Instant::now(), 0, 0.0, 0.0_f64);
        let mut given = vec![];
        loop {
            let time = |t: &Task| cost(t, |id| self.away.peers[n].time(id), all);
            let share = |t: &Task| t.cores(all) as f64 / all as f64;
            let fits = |t: &Task| {
                let room = used == 0 || used + t.cores(all) <= all;
                let beside = || time(t).is_some_and(|time| sum + time * share(t) <= longest);
                (room || beside()) && self.away.suits(t, n)
            };
            let waiting = self.away.waiting.iter().rposition(|(_, t)| fits(t));
            let open = || self.open.iter().rposition(fits);
            let task = match waiting {
                Some(at) => self.away.waiting.remove(at).1,
                None => match open() {
                    Some(at) => self.open.remove(at),
                    None => break,
                },
            };
            let takes = builds(&task).map_or(0, |g| self.away.takes(g, n));
            // Where nobody knows how long it takes, such as for a first build, its
            // place in the line here is kept.
            let time = time(&task).filter(|_| takes == 0);
            used += task.cores(all);
            sum += time.unwrap_or_default() * share(&task);
            longest = longest.max(time.unwrap_or_default());
            self.away.peers[n].room -= takes;
            given.push((task, time.is_some()));
        }
        if given.is_empty() {
            return false;
        }
        let most = match self.away.asked {
            true => Duration::from_secs(3600),
            false => Duration::from_secs_f64(1.5 * longest.max(sum) + 2.0),
        };
        for (task, known) in given {
            let most = match known || self.away.asked {
                true => most,
                false => Duration::ZERO,
            };
            self.away.lent.push(Lent {
                peer: n,
                task,
                since,
                most,
            });
        }
        self.away.peers[n].state = State::Working(since + most);
        true
    }

    /// One failure was enough.
    pub(super) fn end(&mut self) {
        self.over = true;
        self.open.retain(|t| matches!(t, Task::Again(..)));
        self.away.end();
    }

    /// Take a check that passed on a computer off the board. False when it began here
    /// meanwhile.
    fn take(&mut self, n: usize, id: &str) -> bool {
        let mut found = false;
        let mut rest = |task: &mut Task| {
            let (had, left) = match task {
                Task::Build(_, own) => {
                    let had = own.iter().any(|c| c.id == id);
                    own.retain(|c| c.id != id);
                    (had, own.len())
                }
                Task::Check(check, None) => (check.id == id, 0),
                // It uses what was built here.
                _ => (false, 1),
            };
            found |= had;
            !had || left > 0
        };
        (self.away.lent).retain_mut(|l| l.peer != n || rest(&mut l.task));
        self.away.waiting.retain_mut(|(_, task)| rest(task));
        self.open.retain_mut(rest);
        found
    }

    /// Whether there is something for a computer.
    fn has(&self, n: usize) -> bool {
        let waiting = self.away.waiting.iter().map(|(_, t)| t);
        (waiting.chain(&self.open)).any(|t| self.away.suits(t, n))
    }

    /// Call no more computers than there is work. Extra ones would send the
    /// program and ask for files again, and that would grow with the pool.
    fn may_call(&self, n: usize) -> bool {
        if !self.has(n) {
            return false;
        }
        let peer = &self.away.peers[n];
        if peer.calling {
            return true;
        }
        let mut load = 0;
        for (at, peer) in self.away.peers.iter().enumerate() {
            match peer.state {
                // Its turn comes first.
                State::Calling(_) if !peer.calling => {
                    if at < n && self.has(at) {
                        return false;
                    }
                }
                // It may still say that it has more cores.
                State::Calling(since) if since.elapsed() < AWAKE => return false,
                State::Calling(_) if !peer.answers => {}
                State::Calling(_) | State::Ready => load += peer.cores.max(1),
                // It took what it has room for, and no more before that is done.
                State::Working(_) | State::Gone => {}
            }
        }
        let waiting = self.away.waiting.iter().map(|(_, t)| t);
        let work = waiting
            .chain(&self.open)
            .filter(|t| (0..self.away.peers.len()).any(|i| self.away.suits(t, i)))
            .count();
        load < work
    }

    /// Move what a computer has not done back into the open, or only what failed
    /// there. Those that need one build come back together, so it is made only once.
    fn take_back(&mut self, n: usize, failed: bool) {
        let mut at = 0;
        while let Some(lent) = self.away.lent.get(at) {
            let known = |id: &str| self.away.failed.contains_key(id);
            let build = builds(&lent.task).is_some_and(|group| known(&first(group)));
            let all = || ids(&lent.task).into_iter().all(known);
            if lent.peer == n && (!failed || build || all()) {
                self.open.push(self.away.lent.remove(at).task);
            } else {
                at += 1;
            }
        }
    }
}

/// What one computer asks of another, with the content of files under Git's names.
#[derive(Default, Deserialize, Serialize)]
struct Work {
    plan: String,
    only: Vec<String>,
    /// Those that failed with only the files they name.
    wide: Vec<String>,
    files: Files,
    again: bool,
    /// Or this, and no checks.
    proof: Option<Proof>,
}

impl Work {
    fn contents(&self) -> BTreeSet<&str> {
        let proof = self.proof.iter().flat_map(Proof::trees);
        let files = proof.chain([&self.files]);
        let files = files.flat_map(|f| f.values());
        files.filter(|f| f.1 != MODULE).map(|f| &*f.0).collect()
    }
}

/// What the other one answers first.
#[derive(Deserialize, Serialize)]
struct Hello {
    cores: usize,
    tools: Vec<String>,
    warm: BTreeSet<String>,
    room: u64,
    /// How many seconds the last proof took there.
    proof: Option<f64>,
}

/// A computer that works for this one. It takes as many runs at once as it has room for,
/// which it says to each. They call one after the other, so that each finds there what the
/// one before began. When it did not answer or had no room, it gets no more than it has
/// for a minute. One that did not answer is asked after all others for an hour.
struct Place {
    host: String,
    file: PathBuf,
}

/// The place of one run on another computer, until this is dropped.
struct Held {
    n: usize,
    _place: File,
    /// Closed until the other computer has answered.
    door: Option<File>,
}

impl Place {
    fn of(host: &str) -> Result<Self> {
        let dir = cache()?.join("away");
        fs::create_dir_all(&dir)?;
        Ok(Self {
            host: host.into(),
            file: dir.join(name_of(host)),
        })
    }

    fn at(&self, n: usize, of: &str) -> PathBuf {
        self.file.with_extension(format!("{n}.{of}"))
    }

    fn hold(&self) -> Option<Held> {
        let door = lock(&self.file.with_extension("door")).ok()?;
        for n in 0..MOST {
            let until = read::<u64>(&self.at(n, "json"));
            if until.is_ok_and(|until| now() < until) {
                return None;
            }
            if let Ok(place) = lock(&self.at(n, "lock")) {
                return Some(Held {
                    n,
                    _place: place,
                    door: Some(door),
                });
            }
        }
        None
    }

    /// Remember for an hour that something was done there in place of here.
    fn did(&self, what: What, seconds: f64) {
        let file = self.file.with_extension("hour");
        // Nothing depends on it, so what cannot be written down is left out.
        let Ok(_alone) = store::wait(&file.with_extension("counts")) else {
            return;
        };
        let mut done: Vec<Done> = read(&file).unwrap_or_default();
        done.retain(|d| now().saturating_sub(d.at) < HOUR);
        done.push(Done {
            at: now(),
            what,
            seconds,
        });
        let _ = save(&file, &done);
    }

    /// Remember how a call went, so that a computer that is asleep keeps the next one no
    /// more waiting. Nobody knows when the call was over before an answer could be there.
    fn called(&self, since: Instant, answers: bool, failed: bool) {
        let file = self.file.with_extension("silent");
        // Only the order depends on it.
        if answers {
            let _ = fs::remove_file(file);
        } else if failed || since.elapsed() > AWAKE {
            let _ = save(&file, &now());
        }
    }

    /// It did not answer the last time.
    fn silent(&self) -> bool {
        let at = read::<u64>(&self.file.with_extension("silent"));
        at.is_ok_and(|at| now().saturating_sub(at) < HOUR)
    }

    /// Those that work there go on, and one of them can be followed by another.
    fn rest(&self, held: &Held) -> Result<()> {
        save(&self.at(held.n, "json"), &(now() + 60))
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum What {
    Check,
    Proof,
}

/// Something that another computer did, and when that was known here.
#[derive(Deserialize, Serialize)]
struct Done {
    at: u64,
    what: What,
    seconds: f64,
}

/// What another computer does for this one, for everybody who uses Spool here.
#[derive(Default)]
pub(crate) struct There {
    /// Runs of checks and proofs that have a place there now.
    pub runs: usize,
    /// In the last hour, and only what counted.
    pub checks: usize,
    pub proofs: usize,
    pub seconds: f64,
    /// It did not answer or had no room, so it is left alone for a moment.
    pub rests: bool,
}

/// Never asks that computer.
pub(crate) fn there(host: &str) -> There {
    let Ok(place) = Place::of(host) else {
        return There::default();
    };
    let taken = |n: &usize| store::held(&place.at(*n, "lock"));
    let rests = |n: usize| read::<u64>(&place.at(n, "json")).is_ok_and(|until| now() < until);
    let done: Vec<Done> = read(&place.file.with_extension("hour")).unwrap_or_default();
    let mut there = There {
        runs: (0..MOST).filter(taken).count(),
        rests: (0..MOST).any(rests),
        ..There::default()
    };
    for done in done.iter().filter(|d| now().saturating_sub(d.at) < HOUR) {
        match done.what {
            What::Check => there.checks += 1,
            What::Proof => there.proofs += 1,
        }
        there.seconds += done.seconds;
    }
    there
}

/// Start Spool on another computer, and hear what that has. Nothing once it is over.
/// `answers` is told as soon as it says something.
fn call(
    host: &str,
    source: &Source,
    tools: &[Vec<String>],
    over: &dyn Fn() -> bool,
    answers: &mut dyn FnMut(),
) -> Result<Option<(Line, Hello)>> {
    let mut line = Line::open(host)?;
    let Some(mut up) = line.answer(over)? else {
        return Ok(None);
    };
    answers();
    if up == "missing" {
        line.program()?;
        let Some(now) = line.answer(over)? else {
            return Ok(None);
        };
        up = now;
    }
    ensure!(up["up"] == true, "unexpected answer");
    // All copies of a project here share what is built there.
    let root = source.git(&["rev-list", "--max-parents=0", "HEAD"], &[], 1 << 16);
    let name = root.unwrap_or_else(|_| source.memory.to_string_lossy().as_bytes().into());
    line.say(&json!({"name":hash(&name)?[..16],"tools":tools}))?;
    let Some(hello) = line.answer(over)? else {
        return Ok(None);
    };
    let hello = serde_json::from_value(hello).context("unexpected answer")?;
    Ok(Some((line, hello)))
}

/// How a proof ended on another computer: which older tests fail with the change if it
/// passed, or why it did not.
pub(crate) type Said = std::result::Result<Vec<String>, String>;

/// What is known about a proof on its way to another computer.
#[derive(Default)]
struct News {
    said: Option<(String, Said)>,
    over: bool,
    /// It should have ended there by then.
    until: Option<Instant>,
}

/// Let another computer prove a change while this one has no room for it. Gives the
/// turn to do it here, or which computer proved it and how it ended there.
pub(crate) fn elsewhere(
    hosts: Vec<String>,
    command: &[String],
    files: &Map<String>,
) -> Result<cores::Turn, (String, Said)> {
    let parallel = prove::parallel_requested(command);
    if hosts.is_empty() || !cores::crowded() {
        return Ok(cores::take_proof(parallel));
    }
    let news = Arc::new(Mutex::new(News::default()));
    let (tell, command, files) = (news.clone(), command.to_vec(), files.clone());
    thread::spawn(move || {
        // Without an answer it is proven here, as always.
        let said = ask(&hosts, &command, &files, &tell).unwrap_or(None);
        let mut news = tell.lock().expect("news");
        (news.said, news.until) = (said, None);
    });
    let news = || news.lock().expect("news");
    let soon = || news().until.is_some_and(|until| Instant::now() < until);
    loop {
        let need = cores::proof_cores(parallel).unwrap_or_else(|| cores::all() / 4);
        let turn = cores::take_unless(need, || news().said.is_some());
        let Some(turn) = turn else {
            return Err(news().said.clone().expect("an answer"));
        };
        if !soon() {
            let mut news = news();
            news.over = true;
            return news.said.clone().map_or(Ok(turn), Err);
        }
        // To wait for its end takes less time than to do it again. Others can have
        // the cores until then.
        drop(turn);
        while soon() {
            thread::sleep(Duration::from_millis(100));
        }
    }
}

/// What counts of an answer. A failure does once the same tests have passed there, because
/// before that a program can be missing. That is for the other side to say, and one that is
/// older says nothing.
fn heard(said: &Value) -> Option<Said> {
    if said["passed"] == true {
        let old = said[prove::old::KEY].as_array().into_iter().flatten();
        let old = old.filter_map(Value::as_str).map(str::to_owned);
        return Some(Ok(old.collect()));
    }
    let why = said["why"].as_str().filter(|_| said["known"] == true)?;
    // A computer that is busy can be the reason that something takes too long.
    let counts = why != "tests-hang" && prove::hints().contains_key(why);
    counts.then(|| Err(why.to_owned()))
}

fn ask(
    hosts: &[String],
    command: &[String],
    files: &Map<String>,
    news: &Mutex<News>,
) -> Result<Option<(String, Said)>> {
    let here = Folder::new()?;
    crate::spec::materialize(here.path(), files)?;
    let options = prove::asked(command, here.path()).context("no proof with a project")?;
    let place = options.project.as_ref().zip(options.memory.as_ref());
    let (project, memory) = place.context("no project")?;
    let source = source(project, memory)?;
    let proof = Proof::new(&source, &options, here.path())?;
    let tools = proof.tools.clone();
    let work = Work {
        proof: Some(proof),
        ..Work::default()
    };
    let over = || news.lock().expect("news").over;
    let mut hosts: Vec<_> = hosts
        .iter()
        .map(|host| Place::of(host))
        .collect::<Result<_>>()?;
    while !over() && !hosts.is_empty() {
        let mut full = None;
        hosts.sort_by_key(Place::silent);
        for (n, place) in hosts.iter().enumerate() {
            let Some(mut held) = place.hold() else {
                continue;
            };
            let (since, mut answers) = (Instant::now(), false);
            let mut first = || -> Result<Option<Value>> {
                let mut hears = || answers = true;
                let called = call(&place.host, &source, &tools, &over, &mut hears)?;
                let Some((mut line, hello)) = called else {
                    return Ok(None);
                };
                held.door = None;
                if !hello.warm.contains(prove::KEPT) && hello.room < BUILD {
                    full = Some(n);
                    return Ok(None);
                }
                if !line.give(&source, &work, &over)? {
                    return Ok(None);
                }
                let most = hello
                    .proof
                    .map(|took| Duration::from_secs_f64(1.5 * took + 2.0));
                news.lock().expect("news").until = most.map(|most| Instant::now() + most);
                line.answer(&over)
            };
            let said = first();
            place.called(since, answers, said.is_err());
            match said {
                Ok(Some(said)) => {
                    let said = heard(&said);
                    // Whoever asked can have proven it here meanwhile.
                    if said.is_some() && !over() {
                        place.did(What::Proof, since.elapsed().as_secs_f64());
                    }
                    return Ok(said.map(|said| (place.host.clone(), said)));
                }
                Ok(None) => {}
                Err(_) => place.rest(&held)?,
            }
            news.lock().expect("news").until = None;
            break;
        }
        if let Some(n) = full {
            hosts.remove(n);
        }
        thread::sleep(Duration::from_millis(500));
    }
    Ok(None)
}

/// What the threads of one run share with those that speak to other computers.
pub(super) struct Loan<'x, 'a, 'b> {
    pub(super) board: &'x Mutex<Board<'a, 'b>>,
    pub(super) changed: &'x Condvar,
    pub(super) room: &'x Room<'x>,
    pub(super) habits: &'x Mutex<Map<Habit>>,
    pub(super) checks: &'b [Check<'a>],
    pub(super) text: &'x [u8],
    pub(super) plan: &'x Plan,
    pub(super) choice: Choice<'x>,
}

impl<'x, 'a, 'b> Loan<'x, 'a, 'b> {
    fn board(&self) -> MutexGuard<'x, Board<'a, 'b>> {
        self.board.lock().expect("checks")
    }

    /// Wait for a turn here. None when another computer took the task meanwhile.
    pub(super) fn turn(
        &self,
        mut board: MutexGuard<Board<'a, 'b>>,
        task: Task<'a, 'b>,
        cores: usize,
    ) -> Option<(Task<'a, 'b>, cores::Turn)> {
        if board.away.peers.is_empty() {
            drop(board);
            return Some((task, cores::take(Some(cores))));
        }
        let ticket = board.away.tickets;
        board.away.tickets += 1;
        board.away.waiting.push((ticket, task));
        drop(board);
        let at = |b: &Board| b.away.waiting.iter().position(|(n, _)| *n == ticket);
        let turn = cores::take_unless(cores, || at(&self.board()).is_none());
        let mut board = self.board();
        if let (Some(turn), Some(n)) = (turn, at(&board)) {
            return Some((board.away.waiting.remove(n).1, turn));
        }
        board.running -= 1;
        board.busy -= cores;
        drop(board);
        self.changed.notify_all();
        None
    }

    /// For the computer this one works for.
    pub(super) fn tell(&self, o: &Outcome) {
        if let Some(hear) = self.choice.hear {
            hear(json!({"id":o.id,"passed":o.passed,"wide":o.wide,"seconds":o.seconds}));
        }
    }

    pub(super) fn built(&self, group: &Group, seconds: f64) {
        let id = first(group);
        if let Some(hear) = self.choice.hear {
            hear(json!({"id":id,"passed":true,"seconds":seconds}));
        }
        self.board().away.works_here(&id);
        let habit = Habit {
            seconds,
            ..Habit::default()
        };
        self.habits.lock().expect("habits").insert(id, habit);
    }

    /// Let one other computer work for this run, for as long as there is something for it.
    pub(super) fn lend(&self, n: usize) {
        if n >= self.board().away.peers.len() {
            return;
        }
        // Nothing that goes wrong with it stops a run that can go on here.
        if let Err(why) = self.attend(n) {
            self.gone(n, Some(why));
        }
    }

    fn gone(&self, n: usize, why: Option<anyhow::Error>) {
        let mut board = self.board();
        board.take_back(n, false);
        let peer = &mut board.away.peers[n];
        peer.state = State::Gone;
        peer.calling = false;
        peer.why = why.map(|why| format!("{why:#}")).or(peer.why.take());
        drop(board);
        self.changed.notify_all();
    }

    /// Wait until a computer can begin something. False when the run is over, or
    /// after some time without any.
    fn wanted(
        &self,
        n: usize,
        most: Duration,
        mut begin: impl FnMut(&mut Board<'a, 'b>) -> bool,
    ) -> bool {
        let since = Instant::now();
        let mut board = self.board();
        loop {
            if board.finished() || since.elapsed() > most {
                return false;
            }
            if board.may_call(n) && begin(&mut board) {
                return true;
            }
            board = wait(self.changed, board);
        }
    }

    fn attend(&self, n: usize) -> Result<()> {
        let place = Place::of(&self.board().away.peers[n].host)?;
        loop {
            let mut held = None;
            let free = |board: &mut Board| {
                held = place.hold();
                let peer = &mut board.away.peers[n];
                (peer.calling, peer.answers) = (held.is_some(), false);
                peer.state = match held {
                    Some(_) => State::Calling(Instant::now()),
                    None => State::Gone,
                };
                held.is_some()
            };
            if !self.wanted(n, Duration::MAX, free) {
                return Ok(());
            }
            let Some(mut held) = held else { continue };
            let since = Instant::now();
            let ended = self.speak(n, &place.host, &mut held).err();
            let answers = self.board().away.peers[n].answers;
            place.called(since, answers, ended.is_some());
            if ended.is_some() {
                place.rest(&held)?;
            }
            self.gone(n, ended);
        }
    }

    fn speak(&self, n: usize, host: &str, held: &mut Held) -> Result<()> {
        let over = || self.board().finished();
        let source = &self.room.source;
        let mut answers = || self.board().away.peers[n].answers = true;
        let called = call(host, source, &self.plan.tools, &over, &mut answers)?;
        let Some((mut line, hello)) = called else {
            return Ok(());
        };
        held.door = None;
        let mut board = self.board();
        let peer = &mut board.away.peers[n];
        if peer.known.tools != hello.tools {
            // What it could do with other tools says nothing now.
            peer.known = Known {
                tools: hello.tools,
                rows: Map::new(),
            };
        }
        (peer.cores, peer.warm) = (hello.cores.max(1), hello.warm);
        peer.room = hello.room;
        peer.state = State::Ready;
        drop(board);
        self.changed.notify_all();
        loop {
            // Written down before anything of it can begin here after all.
            let mut order = None;
            let lend = |board: &mut Board<'a, 'b>| {
                let lent = board.lend(n);
                order = lent.then(|| self.work(board, n));
                lent
            };
            if !self.wanted(n, REST, lend) {
                return Ok(());
            }
            // Whoever waited for a turn with one of these does something else.
            self.changed.notify_all();
            let (work, builds) = order.context("missing order")??;
            if !line.give(source, &work, &over)? {
                return Ok(());
            }
            loop {
                let Some(said) = line.answer(&over)? else {
                    return Ok(());
                };
                if said["done"] == true {
                    break;
                }
                self.heard(n, &said)?;
            }
            let mut board = self.board();
            board.take_back(n, false);
            let peer = &mut board.away.peers[n];
            peer.state = State::Ready;
            peer.warm.extend(builds);
        }
    }

    /// What a computer was given just now, with the files it needs for that, and the
    /// groups that it builds.
    fn work(&self, board: &Board, n: usize) -> Result<(Work, BTreeSet<String>)> {
        let mut work = Work {
            plan: String::from_utf8(self.text.to_vec())?,
            again: self.choice.again,
            ..Work::default()
        };
        let mut built = BTreeSet::new();
        let lent = board.away.lent.iter().filter(|l| l.peer == n);
        for task in lent.map(|l| &l.task) {
            built.extend(builds(task).map(|group| group.id.clone()));
            let ids = ids(task);
            for check in self.checks.iter().filter(|c| ids.contains(&c.id.as_str())) {
                work.only.push(check.id.clone());
                if check.all.is_none() {
                    work.wide.push(check.id.clone());
                }
                let files = [Some(&check.files), check.all.as_ref(), check.base.as_ref()];
                for files in files.into_iter().flatten() {
                    work.files.extend(files.clone());
                }
            }
        }
        Ok((work, built))
    }

    /// Take in how a check or a build went there.
    fn heard(&self, n: usize, said: &Value) -> Result<()> {
        let id = said["id"].as_str().context("unexpected answer")?;
        let (passed, wide) = (said["passed"] == true, said["wide"] == true);
        let seconds = said["seconds"].as_f64();
        // Without a check, it is about a build.
        let check = self.checks.iter().find(|c| c.id == id);
        let group = match check {
            Some(check) => Some(check.group),
            None => self.plan.groups.iter().find(|g| first(g) == id),
        };
        let mut counts = None;
        let mut board = self.board();
        let here = board.away.here.get(id).copied().unwrap_or_default();
        let peer = &mut board.away.peers[n];
        // The next time is shorter than the one with a first build. So that one counts
        // only if it was already sooner than here.
        let new = group.is_none_or(|g| g.built() && !peer.warm.contains(&g.id));
        if let Some(seconds) = seconds.filter(|s| passed && (!new || *s <= here)) {
            peer.note(id, seconds, false);
        }
        if let Some(check) = check.filter(|_| passed) {
            // It counts also when the check began here meanwhile.
            let files = check.all.as_ref().filter(|_| wide).unwrap_or(&check.files);
            let key = self.room.key_of(&peer.known.tools, check, files)?;
            self.room.passed(&key, id, &peer.known.tools)?;
            if wide && !check.group.built() {
                let mut habits = self.habits.lock().expect("habits");
                if let Some(habit) = habits.get_mut(id) {
                    habit.wide = true;
                }
            }
        }
        if !passed {
            eprintln!("{} ✗ {id}. It runs here too", peer.host);
            board.away.failed.insert(id.into(), n);
            board.take_back(n, true);
        } else if check.is_some() && board.take(n, id) {
            let seconds = seconds.unwrap_or_default();
            let peer = &mut board.away.peers[n];
            peer.passed += 1;
            peer.seconds += seconds;
            counts = Some((peer.host.clone(), seconds));
            eprintln!("{} ✓ {id} {seconds:.1} s", peer.host);
            board.done.push(Outcome {
                id: id.into(),
                seconds,
                passed,
                wide,
                late: false,
                first: None,
                error: None,
                log: self.room.log(id),
            });
            board.take_back(n, true);
        }
        drop(board);
        self.changed.notify_all();
        if let Some((host, seconds)) = counts {
            Place::of(&host)?.did(What::Check, seconds);
        }
        Ok(())
    }
}

/// Everything that decides how a check is run there. While that stays the same,
/// any Spool does, and it is sent only once.
fn program() -> String {
    let parts = [
        include_str!("../checks.rs"),
        include_str!("away.rs"),
        include_str!("../compute.rs"),
        include_str!("../cores.rs"),
        include_str!("../crashes.rs"),
        include_str!("../prove.rs"),
        include_str!("../prove/old.rs"),
        include_str!("../show.rs"),
        include_str!("../spec.rs"),
        include_str!("../spec/names.rs"),
        include_str!("../storage/folder.rs"),
        include_str!("../store.rs"),
        include_str!("../transport.rs"),
        include_str!("../transport/unix.rs"),
        include_str!("../vault.rs"),
        include_str!("../../adapters/compute.py"),
        include_str!("../../adapters/runtime.py"),
    ];
    digest(parts.concat().as_bytes())[..16].into()
}

/// What the other computer runs. It starts this program there, and asks for it
/// first if it is not there or the system is another one.
fn script(bytes: u64) -> String {
    let system = match std::env::consts::OS {
        "macos" => "Darwin",
        "linux" => "Linux",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" if cfg!(target_os = "macos") => "arm64",
        arch => arch,
    };
    format!(
        r#"umask 077; export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH"
[ "$(uname -sm)" = "{system} {arch}" ] || {{ echo "{{\"no\":\"it has another system\"}}"; exit; }}
p="$HOME/{FOLDER}/bin/{id}"; t="$p.$$"
if [ ! -x "$p" ]; then
mkdir -p "$HOME/{FOLDER}/bin" && echo "\"missing\"" && head -c {bytes} > "$t" && [ "$(wc -c < "$t")" -eq {bytes} ] && chmod 700 "$t" && mv "$t" "$p" || {{ rm -f "$t"; exit; }}
fi
exec "$p" away 2> /dev/null"#,
        id = program()
    )
}

/// The next line that another computer sends, or nothing once it is gone.
fn next(input: &mut impl BufRead) -> Result<Option<Value>> {
    let mut line = vec![];
    if input.take(LINE).read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    ensure!((line.len() as u64) < LINE, "it sends a line without an end");
    Ok(Some(serde_json::from_slice(&line).unwrap_or_default()))
}

/// The connection to another computer. It ends with this.
struct Line {
    child: Child,
    /// Bytes to send, and whether a sign of life may follow them.
    say: Sender<(Vec<u8>, bool)>,
    hear: Receiver<Value>,
    heard: Instant,
    program: PathBuf,
}

impl Drop for Line {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Line {
    fn open(host: &str) -> Result<Self> {
        // Its file can be another one by now. Linux still has the one that works here.
        let program = match cfg!(target_os = "linux") {
            true => "/proc/self/exe".into(),
            false => std::env::current_exe()?,
        };
        let mut argv = transport::ssh(host);
        argv.insert(1, "-C".into());
        argv.push(format!(
            "exec /bin/sh -c '{}'",
            script(program.metadata()?.len())
        ));
        let env = transport::SSH_ENV.map(String::from);
        let mut command = transport::command(&argv, &std::env::temp_dir(), &env)?;
        let mut child = transport::spawn(&mut command).context("cannot start ssh")?;
        let mut input = child.stdin.take().context("missing pipe")?;
        let mut output = BufReader::new(child.stdout.take().context("missing pipe")?);
        let (say, said) = mpsc::channel::<(Vec<u8>, bool)>();
        thread::spawn(move || {
            let mut beats = false;
            loop {
                let bytes = match said.recv_timeout(BEAT) {
                    Ok((bytes, beat)) => {
                        beats = beat;
                        bytes
                    }
                    Err(RecvTimeoutError::Timeout) if beats => b"\n".to_vec(),
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                if input
                    .write_all(&bytes)
                    .and_then(|()| input.flush())
                    .is_err()
                {
                    return;
                }
            }
        });
        // It is read no faster than somebody listens, or many lines would take all memory too.
        let (tell, hear) = mpsc::sync_channel(1);
        thread::spawn(move || {
            loop {
                let said = match next(&mut output) {
                    Ok(Some(said)) => said,
                    Ok(None) => return,
                    Err(why) => json!({"no":format!("{why:#}")}),
                };
                if tell.send(said).is_err() {
                    return;
                }
            }
        });
        Ok(Self {
            child,
            say,
            hear,
            heard: Instant::now(),
            program,
        })
    }

    fn send(&self, bytes: Vec<u8>, beat: bool) -> Result<()> {
        self.say
            .send((bytes, beat))
            .ok()
            .context("the connection broke")
    }

    fn say(&self, value: &Value) -> Result<()> {
        self.send(format!("{value}\n").into_bytes(), true)
    }

    /// Send this program. It can take minutes, in which nothing is heard.
    fn program(&mut self) -> Result<()> {
        self.send(fs::read(&self.program)?, false)?;
        self.heard = Instant::now() + Duration::from_secs(600);
        Ok(())
    }

    /// Hand over work with the files that are missing there. False once it is over.
    fn give(&mut self, source: &Source, work: &Work, over: &dyn Fn() -> bool) -> Result<bool> {
        self.say(&serde_json::to_value(work)?)?;
        let Some(answer) = self.answer(over)? else {
            return Ok(false);
        };
        let missing: Vec<String> = serde_json::from_value(answer["missing"].clone())?;
        let all = work.contents();
        ensure!(
            missing.iter().all(|id| all.contains(id.as_str())),
            "it asked for a file that it does not need"
        );
        let pack = source.pack(&missing)?;
        self.say(&json!({"pack":pack.len()}))?;
        self.send(pack, true)?;
        Ok(true)
    }

    /// The next thing it says, or nothing once the run is over.
    fn answer(&mut self, over: &dyn Fn() -> bool) -> Result<Option<Value>> {
        loop {
            match self.hear.recv_timeout(Duration::from_millis(100)) {
                Ok(said) => {
                    self.heard = Instant::now();
                    if let Some(why) = said["no"].as_str() {
                        anyhow::bail!("{why}");
                    }
                    if !said.is_null() {
                        return Ok(Some(said));
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    ensure!(self.heard.elapsed() < SILENCE, "it does not answer");
                }
                Err(RecvTimeoutError::Disconnected) => anyhow::bail!("the connection broke"),
            }
            if over() {
                return Ok(None);
            }
        }
    }
}

/// To the computer this one works for. Without it, nothing here goes on.
fn say(value: &Value) {
    let text = if value.is_null() {
        "\n".into()
    } else {
        format!("{value}\n")
    };
    let mut out = stdout().lock();
    if out
        .write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .is_err()
    {
        transport::stop();
    }
}

/// What comes in: a line, or the pack that a line announced.
enum Heard {
    Line(Value),
    Pack(Vec<u8>),
}

/// Read all that comes in, and end everything when nothing does.
fn listen() -> Receiver<Heard> {
    let (tell, hear) = mpsc::channel();
    let last = Arc::new(Mutex::new(Instant::now()));
    let alive = last.clone();
    thread::spawn(move || {
        let mut input = BufReader::new(stdin());
        let mut read = || -> Result<Heard> {
            let said = next(&mut input)?.context("the connection ended")?;
            *alive.lock().expect("time") = Instant::now();
            let Some(mut left) = said["pack"].as_u64() else {
                return Ok(Heard::Line(said));
            };
            let mut pack = vec![];
            while left > 0 {
                let part = input
                    .by_ref()
                    .take(left.min(1 << 16))
                    .read_to_end(&mut pack)?;
                ensure!(part > 0, "the connection ended");
                left -= part as u64;
                *alive.lock().expect("time") = Instant::now();
            }
            Ok(Heard::Pack(pack))
        };
        while let Ok(said) = read() {
            let _ = tell.send(said);
        }
        transport::stop();
    });
    let end = || {
        transport::stop();
        // Each program gets its end, and its folder is removed.
        thread::sleep(Duration::from_secs(5));
        std::process::exit(1);
    };
    thread::spawn(move || {
        loop {
            thread::sleep(BEAT);
            say(&Value::Null);
            if last.lock().expect("time").elapsed() > SILENCE {
                // What this ends has not failed.
                say(&json!({"no":"it heard nothing for too long"}));
                end();
            }
        }
    });
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(15));
            if let Some(why) = compute::here().and_then(|now| now.refuses(true)) {
                say(&json!({"no":why}));
                end();
            }
        }
    });
    hear
}

/// Work for the Spool on another computer that started this one over SSH.
pub(crate) fn serve() -> Result<Value> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let top = home.join(FOLDER).canonicalize()?;
    let me = std::env::current_exe()?.canonicalize()?;
    let programs = top.join("bin");
    ensure!(
        me.starts_with(&programs),
        "only another Spool starts this, over SSH"
    );
    if me.file_name().and_then(|name| name.to_str()) != Some(&program()) {
        fs::remove_file(&me)?;
        anyhow::bail!("this program is another one than its name says");
    }
    let mut old: Vec<_> = fs::read_dir(&programs)?
        .flatten()
        .map(|item| item.path())
        .filter(|at| *at != me)
        .collect();
    old.sort_by_key(|at| std::cmp::Reverse(crate::store::saved(at)));
    for at in old.iter().skip(4) {
        let _ = fs::remove_file(at);
    }
    // Nothing that a check or a tool keeps for itself lands in the person's own folders.
    let own = top.join("home");
    fs::create_dir_all(&own)?;
    let rust = std::env::var_os("RUSTUP_HOME").map_or(home.join(".rustup"), PathBuf::from);
    transport::lend(vec![("HOME", own), ("RUSTUP_HOME", rust)]);
    say(&json!({"up":true}));
    let heard = listen();
    if let Err(why) = answer(&top, &heard) {
        say(&json!({"no":format!("{why:#}")}));
    }
    Ok(Value::Null)
}

/// How often tests failed here since they last passed, by their command and the versions of
/// its tools. After a few in a row this computer can be the reason.
struct Trust;

impl Trust {
    const MOST: u32 = 5;

    /// Whether a failure of these tests counts. A pass does in any case.
    fn note(memory: &Path, tests: &str, passed: bool) -> Result<bool> {
        let _guard = store::wait(&memory.join("proofs.lock"))?;
        let at = memory.join("proofs.json");
        let mut all: Map<u32> = read(&at).unwrap_or_default();
        let failed = if passed {
            Some(0)
        } else {
            all.get(tests).map(|n| n.saturating_add(1))
        };
        if let Some(failed) = failed {
            all.insert(tests.to_owned(), failed);
            save(&at, &all)?;
        }
        Ok(failed.is_some_and(|n| n <= Self::MOST))
    }
}

fn answer(top: &Path, heard: &Receiver<Heard>) -> Result<()> {
    let line = || {
        loop {
            match heard.recv().ok()? {
                Heard::Line(Value::Null) => {}
                Heard::Line(said) => return Some(said),
                Heard::Pack(_) => return None,
            }
        }
    };
    let Some(first) = line() else { return Ok(()) };
    let name = first["name"].as_str().unwrap_or_default();
    ensure!(
        name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit()),
        "unexpected name"
    );
    let tools: Vec<Vec<String>> = serde_json::from_value(first["tools"].clone())?;
    ensure!(tools.iter().all(|t| command_ok(t)), "unexpected tools");
    let memory = top.join(name);
    fs::create_dir_all(memory.join("built"))?;
    let (sample, tools) = thread::scope(|scope| {
        let sample = scope.spawn(compute::here);
        // What is missing has an empty version, and the checks that need it fail here.
        let tools = tools
            .iter()
            .map(|t| version(t, &memory).unwrap_or_default());
        let tools: Vec<_> = tools.collect();
        (sample.join().expect("sample"), tools)
    });
    let sample = sample.context("it does not say how busy it is")?;
    if let Some(why) = sample.refuses(false) {
        anyhow::bail!("{why}");
    }
    // It works for others too, and what these began just now is not in the sample yet.
    let cores = cores::left();
    ensure!(cores > 0, "it is busy");
    // A group has a time once its build was finished.
    let habits: Map<Habit> = read(&memory.join("habits.json")).unwrap_or_default();
    let groups = habits.keys().filter_map(|id| id.split(['/', ':']).next());
    let built = |id: &str| {
        let name = if id == prove::KEPT { PROOF_BUILD } else { id };
        Kept::ready(&memory, name)
    };
    let proof = habits.get(prove::KEPT).filter(|_| built(prove::KEPT));
    say(&serde_json::to_value(Hello {
        cores,
        tools: tools.clone(),
        proof: proof.map(|h| h.seconds),
        warm: groups.filter(|id| built(id)).map(str::to_owned).collect(),
        room: sample.room(),
    })?);
    while let Some(said) = line() {
        let mut work: Work = serde_json::from_value(said)?;
        let objects = memory.join("objects");
        let uses = memory.join("objects.lock");
        if weight(&objects) > CONTENTS
            && let Ok(_alone) = lock(&uses)
        {
            fs::remove_dir_all(&objects)?;
        }
        let uses = lock_file(&uses)?;
        uses.lock_shared()?;
        fs::create_dir_all(&objects)?;
        let bare = memory.join("empty.git");
        let first = store::wait(&memory.join("empty.lock"))?;
        if !bare.exists() {
            let init = ["init", "-q", "--bare", "empty.git"];
            let init = transport::project_command(&memory, &init)?;
            ensure!(
                transport::run(init, &[], 10_000, 1 << 16)?.success,
                "git failed"
            );
        }
        drop(first);
        let source = Source {
            objects: bare.join("objects"),
            repo: bare,
            memory: &memory,
            filtered: Files::new(),
            _uses: uses,
        };
        say(&json!({"missing":source.missing(&work.contents())?}));
        let pack = loop {
            match heard.recv() {
                // A sign of life, while it packs.
                Ok(Heard::Line(Value::Null)) => {}
                Ok(Heard::Pack(pack)) => break pack,
                _ => return Ok(()),
            }
        };
        if !pack.is_empty() {
            source.unpack(&pack)?;
        }
        if let Some(mut proof) = work.proof {
            // So everything that the tests start ends with them.
            proof.seconds = proof.seconds.or(Some(3600));
            let (_turn, began) = (cores::take_proof(proof.parallel), Instant::now());
            let found = proof.run(&source, &memory)?;
            let (passed, why) = (found.is_ok(), found.as_ref().err());
            let habit = Habit {
                seconds: began.elapsed().as_secs_f64(),
                ..Habit::default()
            };
            learn(&memory, [(prove::KEPT.into(), habit)].into())?;
            let known = Trust::note(&memory, &hash(&(&proof.command, &tools))?, passed)?;
            let mut said = json!({"passed":passed,"why":why,"known":known});
            said[prove::old::KEY] = json!(found.unwrap_or_default());
            say(&said);
            continue;
        }
        let habits: Map<Habit> = read(&memory.join("habits.json")).unwrap_or_default();
        let wide = work.wide.into_iter().map(|id| {
            let seconds = habits.get(&id).map_or(7200.0, |h| h.seconds);
            (
                id,
                Habit {
                    seconds,
                    wide: true,
                    failed: None,
                },
            )
        });
        learn(&memory, wide.collect())?;
        for dir in ["passed", "logs"] {
            fs::create_dir_all(memory.join(dir))?;
        }
        // One missing program would keep all others from running too.
        let plan = Plan::parse(work.plan.as_bytes())?;
        work.only.retain(|id| {
            let group = plan
                .groups
                .iter()
                .find(|g| id.split('/').next() == Some(&g.id));
            let runs = group.map(|g| [Some(&g.run), plan.builder(g).map(|b| &b.first)]);
            let runs = runs
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|run| run.first());
            let lacks = runs.filter(|program| !found(program)).count() > 0;
            if lacks {
                say(&json!({"id":id,"passed":false}));
            }
            !lacks
        });
        let choice = Choice {
            only: &work.only,
            again: work.again,
            hear: Some(&|said| say(&said)),
            ..Choice::default()
        };
        if !work.only.is_empty() {
            run_on(
                source,
                &work.files,
                work.plan.as_bytes(),
                cores::jobs(),
                choice,
            )?;
        }
        say(&json!({"done":true}));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One that is left out keeps an older program in use there after a repair in it.
    #[test]
    fn the_name_of_the_program_covers_every_file_that_decides_how_a_check_runs() {
        let own = include_str!("away.rs");
        let names = own.split("fn program()").nth(1).unwrap();
        let names = names.split("concat()").next().unwrap();
        let (mut used, mut left_out) = (BTreeSet::new(), BTreeSet::new());
        for text in [
            own,
            include_str!("../checks.rs"),
            include_str!("../cores.rs"),
            include_str!("../prove.rs"),
        ] {
            let text = text.split("#[cfg(test)]").next().unwrap();
            let all = text.split("use crate::{").nth(1).unwrap();
            let all = all.split("\n};").next().unwrap();
            let all = all.lines().filter_map(|line| line.strip_prefix("    "));
            // Such as `crate::store::replace` in the middle of the text.
            for name in all.chain(text.split("crate::").skip(1)) {
                let end = name.find(|c: char| !c.is_ascii_lowercase() && c != '_');
                used.insert(&name[..end.unwrap_or(name.len())]);
            }
        }
        for name in used.into_iter().filter(|name| !name.is_empty()) {
            let file = match name {
                // Only the folder in which a program works.
                "storage" => "../storage/folder.rs".into(),
                name => format!("../{name}.rs"),
            };
            if !names.contains(&format!("\"{file}\"")) {
                left_out.insert(name);
            }
        }
        // They say which computers may help and what a person reads. The mask is the one
        // that `script` sets.
        assert_eq!(left_out, BTreeSet::from(["factories", "fleet", "umask"]));
    }

    #[test]
    fn a_line_has_an_end_on_both_sides() -> Result<()> {
        let mut said = &b"{\"up\":true}\n\xff\n{\"id\":1}"[..];
        assert_eq!(next(&mut said)?, Some(json!({"up":true})));
        assert_eq!(next(&mut said)?, Some(Value::Null));
        assert_eq!(next(&mut said)?, Some(json!({"id":1})));
        assert_eq!(next(&mut said)?, None);
        assert!(next(&mut BufReader::new(std::io::repeat(b' '))).is_err());
        Ok(())
    }

    #[test]
    fn a_failure_counts_after_a_pass_and_not_too_often_in_a_row() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let note = |tests, passed| Trust::note(dir.path(), tests, passed);
        // A program can be missing there.
        assert!(!note("a", false)?);
        assert!(note("a", true)?);
        for _ in 0..Trust::MOST {
            assert!(note("a", false)?);
        }
        // Now the computer can be the reason, until the tests pass there again.
        assert!(!note("a", false)?);
        assert!(!note("b", false)?);
        assert!(note("a", true)? && note("a", false)?);

        let said = |why, known| heard(&json!({"passed":false,"why":why,"known":known}));
        assert_eq!(said("tests-fail", true), Some(Err("tests-fail".into())));
        assert_eq!(said("tests-fail", false), None);
        assert_eq!(said("tests-hang", true), None);
        assert_eq!(said("PRIVATE", true), None);
        // An older Spool there gives no reason.
        assert_eq!(heard(&json!({"passed":false})), None);
        assert_eq!(heard(&json!({"passed":true})), Some(Ok(vec![])));
        let old = json!({"passed":true,"old_tests_that_fail":["test_two"]});
        assert_eq!(heard(&old), Some(Ok(vec!["test_two".into()])));
        Ok(())
    }
}
