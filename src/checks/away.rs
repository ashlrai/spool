//! Checks on another computer of the same person, where that is sooner.
//!
//! A check that has not begun here can go to a computer that the pool names under
//! `checks`. It gets the files by content, in Spool's own folder there, and says how
//! each check went. While this computer has room it waits for nobody: what the
//! other one has not finished begins here as well. A pass counts for the tools it
//! was made with. A failure counts only if they are the same as here.
//!
//! The other side is this same program, started over SSH. It lives as long as it
//! hears something, so a broken connection leaves nothing at work there.
use super::*;
use crate::{compute, spec::digest};
use std::{
    io::{BufRead, BufReader, Read, Write, stdin, stdout},
    process::{Child, Stdio},
    sync::{
        MutexGuard,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

/// How long the first answer of a computer is waited for before its work begins here.
const CALL: Duration = Duration::from_secs(6);
/// Each side says something this often, and is given up after so much silence.
const BEAT: Duration = Duration::from_secs(2);
const SILENCE: Duration = Duration::from_secs(12);
/// Contents there are sent anew when they take more than this.
const CONTENTS: u64 = 1 << 30;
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
    /// Groups with a build that is still there.
    warm: BTreeSet<String>,
    state: State,
    passed: usize,
    seconds: f64,
    why: Option<String>,
}

fn name_of(host: &str) -> String {
    digest(host.as_bytes())[..16].into()
}

pub(super) fn peers(memory: &Path, hosts: &[String]) -> Vec<Peer> {
    let each = hosts.iter().map(|host| {
        let file = memory.join("away").join(name_of(host) + ".json");
        Peer {
            host: host.clone(),
            known: read(&file).unwrap_or_default(),
            file,
            cores: 1,
            warm: BTreeSet::new(),
            state: State::Calling(Instant::now()),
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

    /// Seconds until it has done what it works on now.
    fn left(&self) -> f64 {
        match self.state {
            State::Working(until) => until.saturating_duration_since(Instant::now()).as_secs_f64(),
            _ => 0.0,
        }
    }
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
    /// Checks that failed there, so they need to run here.
    stay: BTreeSet<String>,
    /// Seconds each check took here.
    here: Map<f64>,
    jobs: usize,
    /// Somebody asked to leave all they can do to them.
    asked: bool,
}

impl<'a, 'b> Away<'a, 'b> {
    pub(super) fn new(peers: Vec<Peer>, habits: &Map<Habit>, jobs: usize, asked: bool) -> Self {
        Self {
            peers,
            here: habits
                .iter()
                .map(|(id, h)| (id.clone(), h.seconds))
                .collect(),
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
        let able = |id: &str| !self.stay.contains(id) && !peer.fails(id);
        // What this computer has set would be missing there.
        let own = |g: &Group| g.env.iter().any(|name| std::env::var_os(name).is_some());
        let sets = match task {
            Task::Build(_, checks) => own(group) || checks.iter().any(|c| own(c.group)),
            _ => own(group),
        };
        if sets || !able(&first(group)) || !ids(task).into_iter().all(able) {
            return false;
        }
        let there = cost(task, |id| peer.time(id), peer.cores);
        let here = cost(task, |id| self.here.get(id).copied(), self.jobs);
        match there.zip(here) {
            Some((there, here)) => self.asked || peer.left() + there <= here,
            None => self.asked || peer.left() == 0.0,
        }
    }

    /// Whether this computer should let it lie for another one.
    pub(super) fn leaves(&self, task: &Task) -> bool {
        let soon = |peer: &Peer| match peer.state {
            State::Calling(since) => since.elapsed() < CALL,
            State::Ready => true,
            State::Working(until) => Instant::now() < until,
            State::Gone => false,
        };
        let mut peers = self.peers.iter().enumerate().filter(|(_, p)| soon(p));
        self.full() && peers.any(|(n, _)| self.suits(task, n))
    }

    /// A task that another computer has, for one that has nothing else to do.
    pub(super) fn back(&mut self, fits: impl Fn(&Task) -> bool) -> Option<Task<'a, 'b>> {
        let full = !self.lent.is_empty() && self.full();
        let late = |l: &Lent| l.since.elapsed() >= l.most || !full;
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

    pub(super) fn wait<'g>(
        &self,
        changed: &Condvar,
        board: MutexGuard<'g, Board<'a, 'b>>,
    ) -> MutexGuard<'g, Board<'a, 'b>> {
        if self.peers.is_empty() {
            return changed.wait(board).expect("checks");
        }
        let brief = Duration::from_millis(200);
        changed.wait_timeout(board, brief).expect("checks").0
    }

    /// Take what a computer said something about from it: one check, or all that
    /// need a build. None when that began here meanwhile.
    fn part(&mut self, n: usize, id: &str) -> Option<Task<'a, 'b>> {
        for at in 0..self.lent.len() {
            let lent = &mut self.lent[at];
            if lent.peer != n {
                continue;
            }
            if let Task::Build(group, own) = &mut lent.task
                && own.len() > 1
                && let Some(one) = own.iter().position(|c| c.id == id)
            {
                return Some(Task::Build(group, vec![own.remove(one)]));
            }
            let build = matches!(&lent.task, Task::Build(group, _) if first(group) == id);
            if build || ids(&lent.task).contains(&id) {
                return Some(self.lent.remove(at).task);
            }
        }
        None
    }

    /// What was done elsewhere, and why no more.
    pub(super) fn report(&self) -> Result<Vec<Value>> {
        let mut rows = vec![];
        for peer in &self.peers {
            if !peer.known.rows.is_empty() || !peer.known.tools.is_empty() {
                fs::create_dir_all(peer.file.parent().context("missing parent")?)?;
                save(&peer.file, &peer.known)?;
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
    /// Give a computer as much as it has cores for. What waits for a turn here is next.
    fn lend(&mut self, n: usize) -> bool {
        let all = self.away.peers[n].cores;
        let (mut used, mut until) = (0, 0.0_f64);
        loop {
            let fits = |t: &Task| {
                (used == 0 || used + t.cores(all) <= all) && self.away.suits(t, n)
            };
            let waiting = self.away.waiting.iter().rposition(|(_, t)| fits(t));
            let task = if let Some(at) = waiting {
                self.away.waiting.remove(at).1
            } else if let Some(at) = self.open.iter().rposition(fits) {
                self.open.remove(at)
            } else {
                break;
            };
            used += task.cores(all);
            let peer = &self.away.peers[n];
            let there = cost(&task, |id| peer.time(id), all);
            let here = cost(&task, |id| self.away.here.get(id).copied(), self.away.jobs);
            let cold = matches!(&task, Task::Build(group, _) if !peer.warm.contains(&group.id));
            let guess = there.or(here).unwrap_or(60.0);
            let most = if self.away.asked {
                3600.0
            } else if cold {
                // A first build can take long, and is there for the next time.
                0.0
            } else {
                1.5 * guess + 2.0
            };
            until = until.max(most);
            self.away.lent.push(Lent {
                peer: n,
                task,
                since: Instant::now(),
                most: Duration::from_secs_f64(most),
            });
        }
        if used > 0 {
            let until = Instant::now() + Duration::from_secs_f64(until);
            self.away.peers[n].state = State::Working(until);
        }
        used > 0
    }

    /// One failure was enough.
    pub(super) fn end(&mut self) {
        self.over = true;
        self.open.retain(|t| matches!(t, Task::Again(..)));
        self.away.lent.clear();
    }

    /// Whether there is something for a computer.
    fn has(&self, n: usize) -> bool {
        let waiting = self.away.waiting.iter().map(|(_, t)| t);
        (waiting.chain(&self.open)).any(|t| self.away.suits(t, n))
    }

    /// Move what a computer has not done back into the open.
    fn take_back(&mut self, n: usize) {
        let mut at = 0;
        while at < self.away.lent.len() {
            if self.away.lent[at].peer == n {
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
    once: bool,
    /// Room that new builds take.
    bytes: u64,
    #[serde(skip)]
    builds: BTreeSet<String>,
}

/// What the other one answers first.
#[derive(Deserialize, Serialize)]
struct Hello {
    cores: usize,
    tools: Vec<String>,
    warm: BTreeSet<String>,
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
            let log = (!o.passed).then(|| fs::read(&o.log).unwrap_or_default());
            // The end has how many failed, and it is enough for a person.
            let log = log.map(|raw| {
                let end = raw.len().saturating_sub(200_000);
                String::from_utf8_lossy(&raw[end..]).into_owned()
            });
            hear(json!({"id":o.id,"passed":o.passed,"wide":o.wide,"seconds":o.seconds,"log":log}));
        }
    }

    pub(super) fn built(&self, group: &Group, seconds: f64) {
        let id = first(group);
        if let Some(hear) = self.choice.hear {
            hear(json!({"id":id,"passed":true,"seconds":seconds}));
        }
        let habit = Habit {
            seconds,
            wide: false,
        };
        self.habits.lock().expect("habits").insert(id, habit);
    }

    /// Let one other computer work for this run, for as long as there is something for it.
    pub(super) fn lend(&self, n: usize) {
        if n >= self.board().away.peers.len() {
            return;
        }
        let ended = self.attend(n);
        let mut board = self.board();
        board.away.peers[n].state = State::Gone;
        board.away.peers[n].why = ended.err().map(|why| format!("{why:#}"));
        board.take_back(n);
        drop(board);
        self.changed.notify_all();
    }

    /// Wait until a computer can begin something. False when the run is over.
    fn wanted(&self, n: usize, mut begin: impl FnMut(&mut Board<'a, 'b>) -> bool) -> bool {
        let mut board = self.board();
        loop {
            if board.finished() {
                return false;
            }
            if board.has(n) && begin(&mut board) {
                return true;
            }
            board = board.away.wait(self.changed, board);
        }
    }

    fn attend(&self, n: usize) -> Result<()> {
        let host = self.board().away.peers[n].host.clone();
        let dir = cache()?.join("away");
        fs::create_dir_all(&dir)?;
        let [mine, rest] = ["lock", "json"].map(|end| dir.join(name_of(&host)).with_extension(end));
        // One Spool here at a time, so that its builds stay warm and it is not overrun.
        // One that did not answer or had no room is left alone for a minute.
        let mut held = None;
        let free = |board: &mut Board| {
            let rests = read::<u64>(&rest).is_ok_and(|until| now() < until);
            held = if rests { None } else { lock(&mine).ok() };
            board.away.peers[n].state = match held {
                Some(_) => State::Calling(Instant::now()),
                None => State::Gone,
            };
            held.is_some()
        };
        if !self.wanted(n, free) {
            return Ok(());
        }
        let ended = self.speak(n, &host);
        if ended.is_err() {
            save(&rest, &(now() + 60))?;
        }
        ended
    }

    fn speak(&self, n: usize, host: &str) -> Result<()> {
        let over = || self.board().finished();
        let mut line = Line::open(host)?;
        let Some(mut hello) = line.answer(over)? else {
            return Ok(());
        };
        if hello == "missing" {
            line.program()?;
            let Some(up) = line.answer(over)? else {
                return Ok(());
            };
            hello = up;
        }
        ensure!(hello["up"] == true, "unexpected answer");
        let name = hash(&self.room.memory.to_string_lossy())?;
        line.say(&json!({"name":name[..16],"tools":self.plan.tools}))?;
        let Some(hello) = line.answer(over)? else {
            return Ok(());
        };
        let hello: Hello = serde_json::from_value(hello).context("unexpected answer")?;
        let mut board = self.board();
        let peer = &mut board.away.peers[n];
        if peer.known.tools != hello.tools {
            // What it could do with other tools says nothing now.
            peer.known = Known {
                tools: hello.tools,
                rows: Map::new(),
            };
        }
        let same = peer.known.tools == self.room.tools;
        (peer.cores, peer.warm) = (hello.cores.max(1), hello.warm);
        peer.state = State::Ready;
        drop(board);
        self.changed.notify_all();
        while self.wanted(n, |board| board.lend(n)) {
            // Whoever waited for a turn with one of these does something else.
            self.changed.notify_all();
            let work = self.work(n, !same)?;
            line.say(&serde_json::to_value(&work)?)?;
            let Some(answer) = line.answer(over)? else {
                return Ok(());
            };
            let ids: BTreeSet<&str> = work.files.values().map(|f| f.0.as_str()).collect();
            let missing: Vec<String> = serde_json::from_value(answer["missing"].clone())?;
            ensure!(
                missing.iter().all(|id| ids.contains(id.as_str())),
                "it asked for a file that it does not need"
            );
            let pack = self.room.source.pack(&missing)?;
            line.say(&json!({"pack":pack.len()}))?;
            line.send(pack, true)?;
            loop {
                let Some(said) = line.answer(over)? else {
                    return Ok(());
                };
                if said["done"] == true {
                    break;
                }
                self.heard(n, &said, same)?;
            }
            let mut board = self.board();
            board.take_back(n);
            let peer = &mut board.away.peers[n];
            peer.state = State::Ready;
            peer.warm.extend(work.builds);
        }
        Ok(())
    }

    /// What a computer was given just now, with the files it needs for that.
    fn work(&self, n: usize, once: bool) -> Result<Work> {
        let mut work = Work {
            plan: String::from_utf8(self.text.to_vec())?,
            again: self.choice.again,
            once,
            ..Work::default()
        };
        let board = self.board();
        for lent in board.away.lent.iter().filter(|l| l.peer == n) {
            let one;
            let own = match &lent.task {
                Task::Build(group, own) => {
                    if !board.away.peers[n].warm.contains(&group.id) {
                        work.bytes += self.room.size(group);
                    }
                    work.builds.insert(group.id.clone());
                    own
                }
                Task::Check(check, _) | Task::Again(check, ..) => {
                    one = vec![*check];
                    &one
                }
            };
            for check in own {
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
        Ok(work)
    }

    /// Take in how a check or a build went there.
    fn heard(&self, n: usize, said: &Value, same: bool) -> Result<()> {
        let id = said["id"].as_str().context("unexpected answer")?;
        let (passed, wide) = (said["passed"] == true, said["wide"] == true);
        let seconds = said["seconds"].as_f64();
        // Without one, it is about a build.
        let check = self.checks.iter().find(|c| c.id == id);
        let mut board = self.board();
        let peer = &mut board.away.peers[n];
        // How long a first build took says nothing about the next one.
        let counts = check.is_some() || !passed || {
            let groups = self.plan.groups.iter();
            let mut warm = groups.filter(|g| peer.warm.contains(&g.id));
            warm.any(|g| first(g) == id)
        };
        if let Some(seconds) = seconds.filter(|_| counts) {
            peer.note(id, seconds, !passed && !same);
        }
        if let Some(check) = check.filter(|_| passed) {
            // It counts also when the check began here meanwhile.
            let files = check.all.as_ref().filter(|_| wide).unwrap_or(&check.files);
            let key = self.room.key_of(&peer.known.tools, check, files)?;
            fs::write(self.room.pass(&key), format!("{id}\n"))?;
            if wide && check.all.is_some() {
                let habit = Habit {
                    seconds: seconds.unwrap_or(check.group.seconds as f64),
                    wide,
                };
                let mut habits = self.habits.lock().expect("habits");
                habits.entry(id.into()).or_insert(habit).wide = true;
            }
        }
        if passed && check.is_none() {
            return Ok(());
        }
        let Some(task) = board.away.part(n, id) else {
            return Ok(());
        };
        let (mark, seconds) = (if passed { "✓" } else { "✗" }, seconds.unwrap_or_default());
        let host = &board.away.peers[n].host;
        eprintln!("{host} {mark} {id} {seconds:.1} s");
        if passed || same {
            let log = self.room.log(id);
            if let Some(text) = said["log"].as_str() {
                fs::write(&log, text)?;
            }
            board.away.peers[n].passed += usize::from(passed);
            board.away.peers[n].seconds += seconds;
            board.done.push(Outcome {
                id: id.into(),
                seconds,
                passed,
                wide,
                late: false,
                first: None,
                log,
            });
            if !passed && self.choice.quick {
                board.end();
            }
        } else {
            // With other tools, it can be the tools. This computer finds out.
            let stay = ids(&task).into_iter().map(str::to_owned);
            board.away.stay.extend(stay);
            board.open.push(task);
        }
        drop(board);
        self.changed.notify_all();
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
        include_str!("../transport.rs"),
        include_str!("../transport/unix.rs"),
        include_str!("../../adapters/compute.py"),
    ];
    digest(parts.concat().as_bytes())[..16].into()
}

/// What the other computer runs. It starts this program there, and asks for it
/// first if it is not there or the system is another one.
fn script(bytes: u64) -> String {
    let system = if cfg!(target_os = "macos") {
        "Darwin"
    } else {
        "Linux"
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" if cfg!(target_os = "macos") => "arm64",
        arch => arch,
    };
    format!(
        r#"umask 077; export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
[ "$(uname -sm)" = "{system} {arch}" ] || {{ echo "{{"no":"it has another system"}}"; exit; }}
p="$HOME/{FOLDER}/bin/{id}"; t="$p.$$"
if [ ! -x "$p" ]; then
mkdir -p "$HOME/{FOLDER}/bin" && echo ""missing"" && head -c {bytes} > "$t" && [ "$(wc -c < "$t")" -eq {bytes} ] && chmod 700 "$t" && mv "$t" "$p" || {{ rm -f "$t"; exit; }}
fi
exec "$p" away 2> /dev/null"#,
        id = program()
    )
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
        let program = std::env::current_exe()?;
        let mut argv = transport::ssh(host);
        argv.insert(1, "-C".into());
        argv.push(format!("exec /bin/sh -c '{}'", script(program.metadata()?.len())));
        let env = transport::SSH_ENV.map(String::from);
        let mut command = transport::command(&argv, &std::env::temp_dir(), &env)?;
        let mut child = transport::spawn(&mut command).context("cannot start ssh")?;
        let mut input = child.stdin.take().context("missing pipe")?;
        let output = BufReader::new(child.stdout.take().context("missing pipe")?);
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
                if input.write_all(&bytes).and_then(|()| input.flush()).is_err() {
                    return;
                }
            }
        });
        let (tell, hear) = mpsc::channel();
        thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                let value = serde_json::from_str(&line).unwrap_or(Value::Null);
                if tell.send(value).is_err() {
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
        self.say.send((bytes, beat)).ok().context("the connection broke")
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

    /// The next thing it says, or nothing once the run is over.
    fn answer(&mut self, over: impl Fn() -> bool) -> Result<Option<Value>> {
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
    if out.write_all(text.as_bytes()).and_then(|()| out.flush()).is_err() {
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
            let mut line = String::new();
            ensure!(input.read_line(&mut line)? > 0, "the connection ended");
            *alive.lock().expect("time") = Instant::now();
            let said: Value = serde_json::from_str(&line).unwrap_or_default();
            let Some(mut left) = said["pack"].as_u64() else {
                return Ok(Heard::Line(said));
            };
            let mut pack = vec![];
            while left > 0 {
                let part = input.by_ref().take(left.min(1 << 16)).read_to_end(&mut pack)?;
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
    thread::spawn(move || {
        let mut looked = Instant::now();
        loop {
            thread::sleep(BEAT);
            say(&Value::Null);
            let silent = last.lock().expect("time").elapsed() > SILENCE;
            let mut why = None;
            if looked.elapsed() > Duration::from_secs(15) {
                looked = Instant::now();
                why = compute::here().and_then(|now| now.refuses(0, true));
            }
            if let Some(why) = why {
                say(&json!({"no":why}));
            }
            if silent || why.is_some() {
                transport::stop();
                // Each program gets its end, and its folder is removed.
                thread::sleep(Duration::from_secs(5));
                std::process::exit(1);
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
    old.sort_by_key(|at| std::cmp::Reverse(store::saved(at)));
    for at in old.iter().skip(4) {
        let _ = fs::remove_file(at);
    }
    cores::own(cores::all());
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
        let tools = versions(&tools, &memory);
        (sample.join().expect("sample"), tools)
    });
    let sample = sample.context("it does not say how busy it is")?;
    if let Some(why) = sample.refuses(0, false) {
        anyhow::bail!("{why}");
    }
    let tools = tools.map_err(|missing| anyhow::anyhow!(Vec::from_iter(missing).join(" ")))?;
    let built = fs::read_dir(memory.join("built"))?.flatten();
    let warm = built.filter(|item| item.path().join("0.json").exists());
    let warm = warm.map(|item| item.file_name().to_string_lossy().into_owned());
    say(&serde_json::to_value(Hello {
        cores: cores::all(),
        tools,
        warm: warm.collect(),
    })?);
    while let Some(said) = line() {
        let work: Work = serde_json::from_value(said)?;
        if let Some(why) = sample.refuses(work.bytes, true) {
            anyhow::bail!("{why}");
        }
        let objects = memory.join("objects");
        if weight(&objects) > CONTENTS {
            fs::remove_dir_all(&objects)?;
        }
        fs::create_dir_all(&objects)?;
        let bare = memory.join("empty.git");
        if !bare.exists() {
            let init = ["init", "-q", "--bare", "empty.git"];
            let init = transport::project_command(&memory, &init)?;
            ensure!(transport::run(init, &[], 10_000, 1 << 16)?.success, "git failed");
        }
        let source = Source {
            objects: bare.join("objects"),
            repo: bare,
            memory: &memory,
        };
        let ids = work.files.values().map(|f| f.0.as_str()).collect();
        say(&json!({"missing":source.missing(&ids)?}));
        match heard.recv() {
            Ok(Heard::Pack(pack)) if !pack.is_empty() => source.unpack(&pack)?,
            _ => return Ok(()),
        }
        let at = memory.join("habits.json");
        let mut habits: Map<Habit> = read(&at).unwrap_or_default();
        for id in work.wide {
            let habit = habits.entry(id).or_insert(Habit {
                seconds: 7200.0,
                wide: true,
            });
            habit.wide = true;
        }
        save(&at, &habits)?;
        for dir in ["passed", "logs"] {
            fs::create_dir_all(memory.join(dir))?;
        }
        let choice = Choice {
            only: &work.only,
            again: work.again,
            once: work.once,
            hear: Some(&|said| say(&said)),
            ..Choice::default()
        };
        run_on(source, &work.files, work.plan.as_bytes(), cores::jobs(), choice)?;
        say(&json!({"done":true}));
    }
    Ok(())
}
