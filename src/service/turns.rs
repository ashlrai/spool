//! Two computers with one queue. A lease in the cloud, or on the standby, says whose turn it is:
//! the laptop works as long as it is there, and the standby goes on once it is quiet. Whoever
//! begins takes over what the other one did first, and whoever ends finishes what it began.
use super::log;
use crate::{
    cloud::{Lease, Line, heard},
    lease::{HOSTS, OFFLINE, pace},
    peer::checkpoint::{self, HEAD, Parts},
    spec::digest,
    store::{LAST_WORDS, Ledger, change, now, save},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

/// How often each computer says that it is there.
const BEAT: u64 = 5;
/// Without a word from the lease for this long, nothing starts. The other computer waits longer.
const TRUST: u64 = OFFLINE - 5;
/// Whoever spoke within this time is there.
const THERE: u64 = 15;
/// A laptop that sleeps can wake up for a moment to look for news. Only one that is there for this
/// long gets its work back.
const BACK: u64 = 30;
/// About how much is sent at once. The site takes 4.5 MB, and a text can get longer on its way.
const MUCH: usize = 2_000_000;
/// What the lease says when a factory has more than it keeps for one, and how long until it is
/// asked again. Each time all that is new goes there, and there is no more room in a moment.
const FULL: &str = " keeps up to 200 MB of one factory";
const AGAIN: Duration = Duration::from_secs(300);
/// How long the end of the work here waits until the lease has the last of it.
const LAST: Duration = Duration::from_secs(60);
/// The other computer takes over once this one is quiet for `OFFLINE`, and does what it had under
/// way again after its last words. Shortly before that no call may run here any more.
const OVER: u64 = OFFLINE + LAST_WORDS - 5;
/// So much of that time this computer has to be awake for. After a sleep it asks the lease first.
const ASKS: u64 = 15;
const FILE: &str = "turns.json";
/// How often the turn was lost here, for commands that began before that.
const LOST: &str = "turn-lost.json";

/// What stays when the supervisor ends.
#[derive(Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Kept {
    /// The lease that all of this is about.
    factory: String,
    /// The turn whose checkpoint is in this queue.
    epoch: u64,
    /// A second computer was there once. Without one, nobody has to wait for the lease.
    shared: bool,
    pub works: bool,
    /// The same for a person.
    pub says: String,
}

impl Kept {
    fn path(state: &Path) -> PathBuf {
        state.join(FILE)
    }
    pub fn load(state: &Path) -> Self {
        let raw = fs::read(Self::path(state)).unwrap_or_default();
        serde_json::from_slice(&raw).unwrap_or_default()
    }
}

/// What a job here may still do.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub(super) enum Calls {
    #[default]
    Free,
    /// The other computer can take over, so a job makes no further call.
    Last,
    /// It can do again what is under way here, so nobody waits for these calls any more.
    Over,
}

/// How often each of them was said here. It only grows, so a command that began after that is not
/// meant, and one that ends slowly does not miss it.
#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Lost {
    last: u64,
    over: u64,
}

impl Lost {
    /// None if nobody can read it. To take that for none would make all that was ever said new.
    pub fn load(state: &Path) -> Option<Self> {
        match fs::read(state.join(LOST)) {
            Ok(raw) => serde_json::from_slice(&raw).ok(),
            Err(err) => (err.kind() == std::io::ErrorKind::NotFound).then(Self::default),
        }
    }
    /// What was said since then.
    pub fn since(self, before: Self) -> Calls {
        match (self.last > before.last, self.over > before.over) {
            (_, true) => Calls::Over,
            (true, _) => Calls::Last,
            _ => Calls::Free,
        }
    }
    pub fn say(state: &Path, calls: Calls) -> Result<()> {
        let mut lost = Self::load(state).unwrap_or_default();
        lost.last += u64::from(calls >= Calls::Last);
        lost.over += u64::from(calls == Calls::Over);
        save(&state.join(LOST), &lost)
    }
}

/// The last answer that said that this computer has the turn.
struct Word {
    /// When it was asked for, by both clocks. See `Shared`.
    at: u64,
    since: Instant,
    /// The other computer can take over while this one hears nothing of it and still works.
    unheard: bool,
    /// Since when this computer is awake and hardly waits for an answer any more.
    late: Option<Instant>,
}

impl Word {
    fn older(&self, seconds: u64) -> bool {
        now() > self.at + seconds / u64::from(pace())
            || self.since.elapsed() >= Duration::from_secs(seconds) / pace()
    }
}

/// What the supervisor and the thread that speaks to the lease tell each other.
#[derive(Default)]
struct Shared {
    /// By the clock on the wall, because the other one stands still while a computer sleeps.
    from: u64,
    until: u64,
    /// When this computer asked for that, by the clock that nobody can set. None means for good.
    since: Option<Instant>,
    /// None without a second computer, or before the lease has spoken.
    word: Option<Word>,
    /// The lease said since then that the other computer has the turn.
    theirs: bool,
    /// This one was back before that, and is still there. So the other one waits for its calls.
    spared: bool,
    /// Calls were ended here since then.
    ended_calls: bool,
    /// Somebody wants this computer to work.
    wanted: bool,
    /// Nothing works here, and nothing will start before this side says so.
    idle: bool,
    /// Somebody ended the work here. The other computer still gets what was done.
    leaves: bool,
    ended: bool,
}

impl Shared {
    /// Whether the last word of the lease still counts.
    fn mine(&self) -> bool {
        let fresh = |since: Instant| since.elapsed() < Duration::from_secs(TRUST) / pace();
        (self.from..=self.until).contains(&now()) && self.since.is_none_or(fresh)
    }

    fn calls(&mut self) -> Calls {
        let Some(word) = self.word.as_mut().filter(|word| word.older(TRUST)) else {
            return Calls::Free;
        };
        let over = if self.theirs {
            !self.spared && word.older(OVER)
        } else {
            word.unheard && word.older(OVER - ASKS) && {
                let awake = word.late.get_or_insert_with(Instant::now);
                awake.elapsed() >= Duration::from_secs(ASKS) / pace()
            }
        };
        if over { Calls::Over } else { Calls::Last }
    }
}

#[derive(Clone)]
pub(super) struct Turns {
    shared: Arc<Mutex<Shared>>,
    lease: Lease,
}

impl Turns {
    /// Nothing starts before the lease has answered. Somebody who only signed in, and never had
    /// a second computer, waits just a moment for it.
    pub fn begin(state: &Path, pool: &Path, lease: Lease, wanted: bool) -> Self {
        let mut kept = Kept::load(state);
        if kept.factory != lease.factory {
            kept = Kept {
                factory: lease.factory.clone(),
                ..Kept::default()
            };
        }
        // Somebody ended this here, and only the other computer does not know yet.
        kept.shared &= !lease.ended;
        // A standby that keeps the lease does so for a laptop, also when it cannot read it any more.
        kept.shared |= lease.at_home() && lease.host == HOSTS[1];
        let alone = lease.ended || lease.site && !kept.shared;
        let shared = Shared {
            wanted,
            from: now() + 3,
            until: if alone { u64::MAX } else { 0 },
            ..Shared::default()
        };
        let turns = Self {
            shared: Arc::new(Mutex::new(shared)),
            lease,
        };
        let mut side = Side {
            state: state.to_owned(),
            pool: pool.to_owned(),
            turns: turns.clone(),
            kept,
            line: Line::default(),
            parts: Parts::default(),
            back: None,
            sent: None,
            full: None,
            asked: (0, Instant::now()),
            there: false,
            word: None,
            open: vec![],
        };
        crate::transport::apart(move || side.run());
        turns
    }

    pub fn with(&self, lease: &Lease) -> bool {
        self.lease == *lease
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|err| err.into_inner())
    }

    /// Whether work may start here. Asked again and again, with what is wanted and what still runs.
    pub fn mine(&self, wanted: bool, busy: impl FnOnce() -> bool) -> bool {
        let mut shared = self.lock();
        let mine = shared.mine();
        shared.wanted = wanted;
        shared.idle = !mine && !busy();
        mine
    }

    /// What the jobs that still run here may do. Asked right after `mine`.
    pub fn calls(&self) -> Calls {
        let mut shared = self.lock();
        if shared.idle {
            return Calls::Free;
        }
        let calls = shared.calls();
        shared.ended_calls |= calls == Calls::Over;
        calls
    }

    /// The last word of this side.
    pub fn end(&self) {
        self.lock().ended = true;
    }

    /// Somebody ended the work here, so nobody has to go on with it. What was done last is only
    /// here until the lease has it.
    pub fn leave(&self) {
        self.lock().leaves = true;
        let began = Instant::now();
        while !self.lock().ended && began.elapsed() < LAST {
            thread::sleep(Duration::from_millis(50));
        }
        self.end();
    }

    fn beat(&self, works: bool) -> Value {
        let mut asked = self.lease.word("beat");
        asked["works"] = works.into();
        asked
    }
}

/// How many seconds ago that was, by the clock of the lease.
fn ago(book: &Value, key: &str) -> u64 {
    let at = |key: &str| book[key].as_u64().unwrap_or(0);
    at("at").saturating_sub(at(key))
}

/// This computer, as the lease knows it.
struct Side {
    state: PathBuf,
    pool: PathBuf,
    turns: Turns,
    kept: Kept,
    line: Line,
    parts: Parts,
    /// Since when the laptop is there again.
    back: Option<Instant>,
    /// The parts that the lease has, and their head without its time.
    sent: Option<(BTreeMap<String, String>, String)>,
    /// When the lease had no room, and what it said.
    full: Option<(Instant, String)>,
    /// When the last question was asked that has an answer, by both clocks. This computer can sleep
    /// in between, so the answer says nothing about the moment at which it is read.
    asked: (u64, Instant),
    /// Whether the other computer was there then and wants to work.
    there: bool,
    /// The last word of whoever has the lease, and when this computer first saw it.
    word: Option<(Value, Instant)>,
    /// The runs in which the laptop had a call under way when it left, and until when each counts.
    open: Vec<(String, u64)>,
}

impl Side {
    fn run(&mut self) {
        while !self.turns.lock().ended {
            if self.turns.lock().leaves {
                // Whoever goes on alone leaves nothing to the other one.
                if !self.turns.lease.ended
                    && let Err(err) = self.last()
                {
                    let error = format!("{err:#}");
                    log(&self.state, json!({"event": "turn", "error": error}));
                }
                return self.turns.end();
            }
            if let Err(err) = self.step() {
                let mut says = format!("{err:#}");
                let mut shared = self.turns.lock();
                shared.spared = false;
                // Then that computer has nothing of this queue to do again.
                if says == self.turns.lease.unshared()
                    && let Some(word) = &mut shared.word
                {
                    word.unheard = false;
                }
                drop(shared);
                let mut works = self.kept.works;
                if says == self.turns.lease.taken() {
                    self.theirs(false);
                    self.rest();
                    works = false;
                } else if !self.kept.shared {
                    // Nobody else is there as far as this computer knows.
                    self.allow();
                    works = self.turns.lock().wanted;
                } else if !self.turns.lock().mine() {
                    works = false;
                    // From here a computer that is off looks like one behind a broken network.
                    // Only a person can tell.
                    if self.turns.lease.ssh().is_some() {
                        says += ". It may be at work on this queue, so nothing new starts here";
                        if self.turns.lock().ended_calls {
                            says += ", and the calls that still ran have ended. Their jobs wait \
                                     with what they had";
                        }
                        says += ". If you know that it is not, go on alone: spool cloud standby \
                                 --off";
                    }
                }
                self.say(works, says);
            }
            let next = Instant::now() + Duration::from_secs(BEAT) / pace();
            let over = || {
                let shared = self.turns.lock();
                shared.leaves || shared.ended
            };
            while Instant::now() < next && !over() {
                thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// Nobody goes on with the work that ends here. The lease gets what is new in it, so whoever
    /// begins again does not pay for that a second time.
    fn last(&mut self) -> Result<()> {
        self.turns.lock().wanted = false;
        let (book, _) = self.beat()?;
        let epoch = book["epoch"].clone();
        let mine = book["holder"] == self.turns.lease.host.as_str();
        if mine && epoch == self.kept.epoch && self.state.join("queue").exists() {
            self.parts.read(&self.state)?;
            self.send(&epoch)?;
            if !self.laptop() {
                self.ask("checkpoint", &epoch, json!({}))?;
            }
        }
        Ok(())
    }

    fn laptop(&self) -> bool {
        self.turns.lease.host == HOSTS[0]
    }

    fn ask(&mut self, op: &str, epoch: &Value, mut more: Value) -> Result<Value> {
        let lease = &self.turns.lease;
        (more["op"], more["host"], more["epoch"]) = (op.into(), json!(lease.host), epoch.clone());
        more["computer"] = json!(lease.computer);
        self.line.ask(lease, &more)
    }

    fn beat(&mut self) -> Result<(Value, bool)> {
        let wanted = self.turns.lock().wanted;
        let beat = self.turns.beat(wanted);
        let at = (now(), Instant::now());
        let book = self.line.ask(&self.turns.lease, &beat)?;
        self.asked = at;
        self.there = ago(&book, "other") < THERE && book["other_works"] != false;
        Ok((book, wanted))
    }

    /// The last answer said that this computer has the turn.
    fn ours(&self, shared: &mut Shared) {
        let (at, since) = self.asked;
        shared.word = Some(Word {
            at,
            since,
            // In the cloud the answer comes back with the network, and without that the agents here
            // stand still too. A computer that is only out of reach over SSH can work meanwhile.
            unheard: self.there && self.turns.lease.ssh().is_some(),
            late: None,
        });
        (shared.theirs, shared.spared, shared.ended_calls) = (false, false, false);
    }

    /// The last answer said that another computer has the turn. With `back` that one gives it back
    /// once this one is there for a while, and until then does nothing again. See `wait_for_open`.
    fn theirs(&self, back: bool) {
        let mut shared = self.turns.lock();
        let soon = |word: &Word| !word.older(OVER);
        if !std::mem::replace(&mut shared.theirs, true) {
            shared.spared = back && shared.word.as_ref().is_some_and(soon);
        }
    }

    /// Work may start here for a while.
    fn allow(&self) {
        let mut shared = self.turns.lock();
        let (at, since) = self.asked;
        (shared.from, shared.until, shared.since) = if self.kept.shared {
            // The clock can be set right by a second or two in between.
            let until = at + TRUST / u64::from(pace());
            self.ours(&mut shared);
            (at.saturating_sub(TRUST), until, Some(since))
        } else {
            shared.word = None;
            (0, u64::MAX, None)
        };
    }

    /// Nothing starts here any more. Says whether nothing works either.
    fn rest(&self) -> bool {
        let mut shared = self.turns.lock();
        shared.until = 0;
        shared.idle
    }

    /// The other computer must not take over only because much is on its way.
    fn still(&mut self, epoch: &Value) -> Result<()> {
        let (book, _) = self.beat()?;
        ensure!(book["epoch"] == *epoch, "the other computer took over");
        let mut shared = self.turns.lock();
        if shared.until > 0 && shared.since.is_some() {
            let (at, since) = self.asked;
            shared.until = at + TRUST / u64::from(pace());
            shared.since = Some(since);
            self.ours(&mut shared);
        }
        Ok(())
    }

    /// Whether the last word of whoever has the lease is old. The clock of a lease at home can be
    /// set, or stand still with its computer. So this one also has to wait as long itself, which
    /// gives the other one time to speak first.
    fn gone(&mut self, book: &Value) -> bool {
        let word = &book["last_beat"];
        if self.word.as_ref().is_none_or(|(last, _)| last != word) {
            self.word = Some((word.clone(), Instant::now()));
        }
        let waited = |(_, since): &(Value, Instant)| {
            since.elapsed() >= Duration::from_secs(OFFLINE) / pace()
        };
        ago(book, "last_beat") >= OFFLINE
            && (!self.turns.lease.at_home() || self.word.as_ref().is_some_and(waited))
    }

    /// Somebody said that this computer goes on alone. The other one was off then or out of reach,
    /// and it must not take over once it is back.
    fn part(&mut self) -> Result<()> {
        self.allow();
        let wanted = self.turns.lock().wanted;
        let host = self.turns.lease.ssh().unwrap_or("the other computer");
        let says = format!("This computer goes on alone. It tells {host} as soon as that answers.");
        self.say(wanted, says);
        let told = self.ask("forget", &Value::Null, json!({}));
        // Where another computer has this place by now, the lease goes on for that one.
        if told.map_or_else(|err| err.to_string() == self.turns.lease.taken(), |_| true) {
            heard(&self.state, &self.turns.lease)?;
        }
        Ok(())
    }

    fn step(&mut self) -> Result<()> {
        if self.turns.lease.ended {
            return self.part();
        }
        let (mut book, wanted) = self.beat()?;
        ensure!(
            book["at"].is_u64(),
            "the cloud lease runs an older program. Deploy it again"
        );
        // One in the cloud begins with the first turn, and a later one means that somebody else had
        // this queue. One at home begins with any, and it knows who was there.
        let met = match self.turns.lease.at_home() {
            true => book["computers"][HOSTS[1]].is_object(),
            false => book["epoch"].as_u64() > Some(1),
        };
        if !self.kept.shared && (!self.laptop() || met || book["other"].as_u64() > Some(0)) {
            self.kept.shared = true;
            save(&Kept::path(&self.state), &self.kept)?;
        }
        let mut left = !self.laptop();
        if book["holder"] != self.turns.lease.host.as_str() {
            self.theirs(self.laptop());
            let idle = self.rest();
            let gone = self.gone(&book);
            let ready = self.laptop() && book["checkpoint"] == true;
            if !(gone || ready) || !wanted || !idle {
                let says = match (idle, self.laptop()) {
                    (false, _) => "This computer finishes what it began. The other one works now.",
                    _ if !wanted => "Nothing is kept going here that works on the queue.",
                    (_, true) => "The standby finishes what it began. Then this computer goes on.",
                    (_, false) => "The laptop works. This computer goes on once it is quiet.",
                };
                self.say(false, says.into());
                return Ok(());
            }
            let next = if gone { "claim" } else { "handback" };
            book = self.ask(next, &book["epoch"], json!({}))?;
            left = gone;
        }
        let epoch = book["epoch"].clone();
        let there = !self.laptop() && ago(&book, "other") < THERE;
        self.back = there.then(|| self.back.unwrap_or_else(Instant::now));
        if there {
            self.wait_for_open()?;
        }
        let long = Duration::from_secs(BACK) / pace();
        let stopped = !self.laptop() && book["other_works"] == false;
        // A laptop that starts again is there before it takes over. Whoever begins again here
        // in between does its jobs a second time.
        let gave = there && book["checkpoint"] == true;
        if stopped || gave || self.back.is_some_and(|since| since.elapsed() >= long) {
            return self.give_back(&book, &epoch, stopped);
        }
        if epoch != self.kept.epoch {
            self.theirs(false);
            if !self.rest() {
                self.say(false, "This computer finishes what it began.".into());
                return Ok(());
            }
            // Nothing runs here by now. To take over holds the queue for a moment, as a shift does.
            self.turns.lock().word = None;
            self.take(&epoch, left)?;
        }
        if book["checkpoint"] == true {
            // It left again before it took over.
            self.ask("claim", &epoch, json!({}))?;
        }
        self.allow();
        if self.state.join("queue").exists() {
            if let Some((_, full)) = self.full.as_ref().filter(|(at, _)| at.elapsed() < AGAIN) {
                bail!("{full}");
            }
            self.parts.read(&self.state)?;
            self.send(&epoch)?;
        }
        let says = match (self.laptop(), self.kept.shared) {
            _ if !wanted => "Nothing is kept going here that works on the queue.",
            (true, false) => "This computer works. No second one was there yet.",
            (true, true) => "This computer works. The standby goes on once it is quiet.",
            (false, _) => "The laptop is away, so this computer works.",
        };
        let paused = self.state.join("queue/paused").exists();
        let more = match wanted && paused {
            true => " The queue is paused, so nothing new begins until you say spool queue resume.",
            false => "",
        };
        self.say(wanted, format!("{says}{more}"));
        Ok(())
    }

    /// The laptop is there again, so what it had under way still runs there. It ends that itself
    /// if it is back too late, see `OVER`.
    fn wait_for_open(&mut self) -> Result<()> {
        let end = now() + THERE / u64::from(pace());
        let open = &mut self.open;
        if open.is_empty() {
            return Ok(());
        }
        change(&self.state, |ledger| {
            open.retain_mut(|(run, until)| {
                // One with another end is a call of this computer.
                let call = ledger.pending.get_mut(run);
                let Some(call) = call.filter(|call| call.until == Some(*until)) else {
                    return false;
                };
                *until = end.max(*until);
                call.until = Some(*until);
                true
            });
            Ok(())
        })
    }

    /// The laptop is there again, or somebody ended the work on it. So this computer ends its work
    /// and says when that is done.
    fn give_back(&mut self, book: &Value, epoch: &Value, stopped: bool) -> Result<()> {
        // Nobody else begins before this side says so, so what runs can end by itself.
        self.ours(&mut self.turns.lock());
        if !self.rest() {
            let says = match stopped {
                true => {
                    "Somebody ended the work on the laptop. This computer finishes what it began."
                }
                false => "The laptop is back. This computer finishes what it began.",
            };
            self.say(false, says.into());
            return Ok(());
        }
        if book["checkpoint"] != true {
            // One that could not take over did nothing, and what the laptop left is still there.
            if *epoch == self.kept.epoch {
                let read = self.parts.read(&self.state);
                let readable = read.is_ok();
                let done = read.and_then(|()| self.send(epoch));
                // Some errors never get better, and the laptop must not wait for that.
                match done {
                    Err(err) if !readable || self.full.is_some() => {
                        let error = format!("{err:#}");
                        log(&self.state, json!({"event": "turn", "error": error}));
                    }
                    done => done?,
                }
            }
            self.ask("checkpoint", epoch, json!({}))?;
        }
        let says = match stopped {
            true => "Somebody ended the work on the laptop, so this computer leaves it alone, too.",
            false => "The laptop is back and goes on with the queue.",
        };
        self.say(false, says.into());
        Ok(())
    }

    /// Takes over what the other computer did. One that left without a word sleeps or has no
    /// network, and so do the agents it had at work.
    fn take(&mut self, epoch: &Value, left: bool) -> Result<()> {
        self.open.clear();
        let checkpoint = self.ask("load_checkpoint", epoch, json!({}))?["checkpoint"].take();
        let names: BTreeMap<String, String> =
            serde_json::from_value(checkpoint["records"].clone()).unwrap_or_default();
        let Lease { host, computer, .. } = &self.turns.lease;
        // An older program does not say which computer it was.
        let same = checkpoint["computer"].is_null() || checkpoint["computer"] == json!(computer);
        let own = checkpoint["host"] == host.as_str() && same;
        let some = names.keys().any(|name| name.starts_with("jobs/"));
        let jobs = fs::read_dir(self.state.join("queue/jobs"));
        let here = jobs.is_ok_and(|mut jobs| jobs.next().is_some());
        // Nothing is new in what this computer left itself, or in a queue without a job.
        if !names.is_empty() && !(here && (own || !some)) {
            let mut texts: BTreeMap<String, String> = BTreeMap::new();
            loop {
                let missing: Vec<_> = names
                    .values()
                    .filter(|hash| !texts.contains_key(*hash))
                    .collect();
                if missing.is_empty() {
                    break;
                }
                let mut some = self.ask("get_parts", epoch, json!({"hashes": missing}))?;
                let some: BTreeMap<String, String> = serde_json::from_value(some["parts"].take())?;
                ensure!(!some.is_empty(), "the lease lost a part of the checkpoint");
                for (hash, text) in some {
                    ensure!(digest(text.as_bytes()) == hash, "the lease changed a part");
                    texts.insert(hash, text);
                }
                self.still(epoch)?;
            }
            let parts = names
                .into_iter()
                .map(|(name, hash)| (name, texts[&hash].clone()))
                .collect();
            let over = left.then(|| LAST_WORDS / u64::from(pace()));
            let whole = checkpoint::joined(&parts)?;
            // The turn says which one is the last. A clock can be set right in between.
            let took = checkpoint::take(&self.state, &self.pool, &whole, over, true)
                .context("cannot take over the queue of the other computer")?;
            if left {
                let open = Ledger::load(&self.state)?.pending.into_iter();
                self.open = open
                    .filter_map(|(run, call)| Some((run, call.until?)))
                    .collect();
            }
            log(
                &self.state,
                json!({"event": "took_over", "jobs": took["jobs"]}),
            );
        }
        self.sent = None;
        self.kept.epoch = epoch.as_u64().context("the lease names no turn")?;
        save(&Kept::path(&self.state), &self.kept)
    }

    /// Sends what is new in the parts that were read.
    fn send(&mut self, epoch: &Value) -> Result<()> {
        let hashes = &self.parts.hashes;
        let same = |(sent, head): &(BTreeMap<String, String>, String)| {
            let rest = |all: &BTreeMap<String, String>| {
                let mut all = all.clone();
                all.remove(HEAD);
                all
            };
            *head == self.parts.head && rest(sent) == rest(hashes)
        };
        if self.sent.as_ref().is_some_and(same) {
            self.parts.texts.clear();
            return Ok(());
        }
        let records = json!({"records": hashes});
        let mut answer = self.ask("save_checkpoint", epoch, records.clone())?;
        if answer["stored"] != true {
            let missing: Vec<String> = serde_json::from_value(answer["missing"].take())
                .context("the lease did not take the checkpoint")?;
            let mut some = BTreeMap::new();
            let mut much = 0;
            for hash in missing {
                let Some(text) = self.parts.texts.get(&hash) else {
                    // It had this once. All of it is read again the next time.
                    self.parts = Parts::default();
                    bail!("the lease lost a part of the checkpoint");
                };
                much += text.len();
                some.insert(hash, text.clone());
                if much > MUCH {
                    self.put(epoch, std::mem::take(&mut some))?;
                    self.still(epoch)?;
                    much = 0;
                }
            }
            self.put(epoch, some)?;
            answer = self.ask("save_checkpoint", epoch, records)?;
        }
        ensure!(
            answer["stored"] == true,
            "the lease did not take the checkpoint"
        );
        self.parts.texts.clear();
        self.sent = Some((self.parts.hashes.clone(), self.parts.head.clone()));
        Ok(())
    }

    fn put(&mut self, epoch: &Value, some: BTreeMap<String, String>) -> Result<()> {
        let done = self.ask("put_parts", epoch, json!({"parts": some}));
        let said = done.as_ref().err().map(ToString::to_string);
        let full = said.filter(|said| said.contains(FULL));
        self.full = full.map(|said| (Instant::now(), said));
        done.map(drop)
    }

    /// For whoever asks how it goes. Written only when it is new.
    fn say(&mut self, works: bool, says: String) {
        if (self.kept.works, &self.kept.says) != (works, &says) {
            log(
                &self.state,
                json!({"event": "turn", "works": works, "says": says}),
            );
            (self.kept.works, self.kept.says) = (works, says);
            let _ = save(&Kept::path(&self.state), &self.kept);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::{Shutdown, TcpListener},
    };

    type Heard = Arc<Mutex<Vec<String>>>;

    /// A lease that `host` has. It answers after so many seconds, and can be without room. With it
    /// comes what it was asked.
    fn lease(host: &'static str, seconds: u64, full: bool) -> (String, Heard) {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", door.local_addr().unwrap());
        let heard = Heard::default();
        let asked_for = heard.clone();
        thread::spawn(move || {
            for stream in door.incoming() {
                let mut stream = stream.unwrap();
                let mut asked = BufReader::new(stream.try_clone().unwrap());
                let (mut line, mut long) = (String::new(), 0);
                while asked.read_line(&mut line).unwrap() > 2 {
                    if let Some(size) = line.strip_prefix("Content-Length: ") {
                        long = size.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let mut body = vec![0; long];
                asked.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                let op = body["op"].as_str().unwrap().to_owned();
                let answer = match op.as_str() {
                    "save_checkpoint" => {
                        let hashes = body["records"].as_object().unwrap().values();
                        json!({"stored": !full, "missing": hashes.collect::<Vec<_>>()})
                    }
                    "put_parts" => json!({"error": format!("{FULL} so much")}),
                    _ => json!({"holder": host, "epoch": 1, "at": 9, "last_beat": 9, "other": 9}),
                };
                asked_for.lock().unwrap().push(op);
                thread::sleep(Duration::from_secs(seconds));
                let (answer, head) = (answer.to_string(), "HTTP/1.1 200 OK\r\nContent-Length:");
                write!(stream, "{head} {}\r\n\r\n{answer}", answer.len()).unwrap();
                // The asker closes first: Windows can reset a connection that is closed here.
                let _ = stream.shutdown(Shutdown::Write);
                let _ = stream.read_to_end(&mut Vec::new());
            }
        });
        (url, heard)
    }

    /// One of two that were both there once.
    fn side(state: &Path, host: &str, url: &str) -> Side {
        let lease = json!({"url": url, "token": "made-up", "factory": "one", "host": host});
        let shared = Shared {
            wanted: true,
            idle: true,
            ..Shared::default()
        };
        Side {
            state: state.to_owned(),
            pool: PathBuf::new(),
            turns: Turns {
                shared: Arc::new(Mutex::new(shared)),
                lease: serde_json::from_value(lease).unwrap(),
            },
            kept: Kept {
                epoch: 1,
                shared: true,
                ..Kept::default()
            },
            line: Line::default(),
            parts: Parts::default(),
            back: None,
            sent: None,
            full: None,
            asked: (0, Instant::now()),
            there: false,
            word: None,
            open: vec![],
        }
    }

    /// A computer can sleep while an answer is on its way, and by then the other one works.
    #[test]
    fn an_answer_that_comes_late_allows_no_work_beyond_what_was_asked() {
        let state = tempfile::tempdir().unwrap();
        let (url, _) = lease("laptop", 3, false);
        let mut side = side(state.path(), "laptop", &url);
        let asked = now();
        side.step().unwrap();
        let until = side.turns.lock().until;
        assert!((asked + TRUST..asked + TRUST + 2).contains(&until));
        let asked = now();
        side.still(&json!(1)).unwrap();
        let until = side.turns.lock().until;
        assert!((asked + TRUST..asked + TRUST + 2).contains(&until));
    }

    /// The other computer waits 25 seconds from when it heard a beat, whatever either clock does.
    #[test]
    fn a_late_answer_counts_from_when_it_was_asked_for() {
        let state = tempfile::tempdir().unwrap();
        let mut side = side(state.path(), "laptop", "ssh:desk");
        let mine = |side: &mut Side, wall: u64, steady: u64| {
            let steady = Instant::now().checked_sub(Duration::from_secs(steady));
            side.asked = (now() - wall, steady.unwrap());
            side.allow();
            side.turns.mine(true, || false)
        };
        assert!(mine(&mut side, 0, 0));
        assert!(mine(&mut side, TRUST - 5, TRUST - 5));
        // It came after all of its time.
        assert!(!mine(&mut side, TRUST + 1, TRUST + 1));
        // This computer slept in between, which only the clock on the wall knows.
        assert!(!mine(&mut side, TRUST + 1, 1));
        // Somebody set that clock back.
        assert!(!mine(&mut side, 1, TRUST));
    }

    /// What still runs here is paid for twice once the other computer does it again, and it is lost
    /// for nothing if that one never does.
    #[test]
    fn calls_end_only_when_the_other_computer_can_make_them_again() {
        let state = tempfile::tempdir().unwrap();
        // How a laptop is that had its last answer so many seconds ago, by the clock on the wall.
        let since = |shared: &mut Shared, seconds: u64| {
            shared.word.as_mut().unwrap().at = now() - seconds;
        };
        let begin = |url: &str, there: bool| {
            let mut side = side(state.path(), "laptop", url);
            (side.asked, side.there) = ((now(), Instant::now()), there);
            side.allow();
            side
        };
        // Without an answer. The first look can be right after a sleep, so it ends nothing yet.
        let quiet = |url: &str, there: bool, seconds: u64| {
            let side = begin(url, there);
            let mut shared = side.turns.lock();
            since(&mut shared, seconds);
            let first = shared.calls();
            if let Some(late) = &mut shared.word.as_mut().unwrap().late {
                *late = late.checked_sub(Duration::from_secs(ASKS)).unwrap();
            }
            (first, shared.calls())
        };
        assert_eq!(quiet("ssh:desk", true, 15), (Calls::Free, Calls::Free));
        assert_eq!(quiet("ssh:desk", true, 60), (Calls::Last, Calls::Last));
        assert_eq!(quiet("ssh:desk", true, 900), (Calls::Last, Calls::Over));
        // Nobody was there to take over.
        assert_eq!(quiet("ssh:desk", false, 900), (Calls::Last, Calls::Last));
        // Without a network the agents here stand still, and with it comes the answer.
        let cloud = "https://lease.test";
        assert_eq!(quiet(cloud, true, 900), (Calls::Last, Calls::Last));

        // The other one has the turn, and this one hears that so long after its last answer.
        let theirs = |heard: u64, then: u64, back: bool| {
            let side = begin(cloud, false);
            since(&mut side.turns.lock(), heard);
            side.theirs(back);
            let mut shared = side.turns.lock();
            since(&mut shared, then);
            shared.calls()
        };
        assert_eq!(theirs(60, 60, false), Calls::Last);
        assert_eq!(theirs(90, 90, true), Calls::Over);
        // While this one is there, that one does none of it again and gives the queue back. Another
        // laptop does not.
        assert_eq!(theirs(60, 90, true), Calls::Last);
        assert_eq!(theirs(60, 90, false), Calls::Over);

        // The next answer that this computer has the turn ends all of that.
        let mut side = begin(cloud, true);
        since(&mut side.turns.lock(), 60);
        side.theirs(true);
        side.asked = (now(), Instant::now());
        side.allow();
        assert_eq!(side.turns.lock().calls(), Calls::Free);
    }

    #[test]
    fn a_command_hears_only_what_was_said_after_it_began() {
        let state = tempfile::tempdir().unwrap();
        let told = |before: Lost| Lost::load(state.path()).unwrap().since(before);
        let first = Lost::load(state.path()).unwrap();
        assert_eq!(told(first), Calls::Free);
        Lost::say(state.path(), Calls::Last).unwrap();
        let second = Lost::load(state.path()).unwrap();
        assert_eq!((told(first), told(second)), (Calls::Last, Calls::Free));
        Lost::say(state.path(), Calls::Over).unwrap();
        assert_eq!((told(first), told(second)), (Calls::Over, Calls::Over));
        assert_eq!(told(Lost::load(state.path()).unwrap()), Calls::Free);
        fs::write(state.path().join(LOST), "{\"last\":").unwrap();
        assert!(Lost::load(state.path()).is_none());
    }

    #[test]
    fn a_lease_without_room_is_not_asked_every_few_seconds_and_keeps_nobody_out() {
        let state = tempfile::tempdir().unwrap();
        fs::create_dir(state.path().join("queue")).unwrap();
        let (url, heard) = lease("standby", 0, true);
        let mut side = side(state.path(), "standby", &url);
        for _ in 0..3 {
            let said = side.step().unwrap_err().to_string();
            assert_eq!(said, format!("{FULL} so much"));
            assert!(side.turns.lock().until > 0, "its work goes on");
        }
        let asked = |op: &str| heard.lock().unwrap().iter().filter(|o| *o == op).count();
        assert_eq!((asked("beat"), asked("put_parts")), (3, 1));

        // The laptop goes on with what the lease has, and does not wait for good.
        side.turns.lock().idle = true;
        side.give_back(&json!({}), &json!(1), false).unwrap();
        assert_eq!(asked("checkpoint"), 1);
    }
}
