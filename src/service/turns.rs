//! Two computers with one queue. A lease in the cloud, or on the standby, says whose turn it is:
//! the laptop works as long as it is there, and the standby goes on once it is quiet. Whoever
//! begins takes over what the other one did first, and whoever ends finishes what it began.
use super::log;
use crate::{
    cloud::{Lease, Line, heard},
    lease::{HOSTS, OFFLINE, pace},
    peer::checkpoint::{self, HEAD, Parts},
    spec::digest,
    store::{LAST_WORDS, now, save},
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
/// How long the end of the work here waits until the lease has the last of it.
const LAST: Duration = Duration::from_secs(60);
const FILE: &str = "turns.json";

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

/// What the supervisor and the thread that speaks to the lease tell each other.
#[derive(Default)]
struct Shared {
    /// By the clock on the wall, because the other one stands still while a computer sleeps.
    from: u64,
    until: u64,
    /// When this computer asked for that, by the clock that nobody can set. None means for good.
    since: Option<Instant>,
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
}

#[derive(Clone)]
pub(super) struct Turns {
    shared: Arc<Mutex<Shared>>,
    lease: Lease,
}

impl Turns {
    /// Nothing starts before the lease has answered. Somebody who only signed in, and never had
    /// a second computer, waits just a moment for it.
    pub fn begin(state: &Path, lease: Lease, wanted: bool) -> Self {
        let mut kept = Kept::load(state);
        if kept.factory != lease.factory {
            kept = Kept {
                factory: lease.factory.clone(),
                ..Kept::default()
            };
        }
        // Somebody ended this here, and only the other computer does not know yet.
        kept.shared &= !lease.ended;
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
            turns: turns.clone(),
            kept,
            line: Line::default(),
            parts: Parts::default(),
            back: None,
            sent: None,
            asked: (0, Instant::now()),
            word: None,
        };
        thread::spawn(move || side.run());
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
        json!({"op": "beat", "host": self.lease.host, "works": works})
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
    turns: Turns,
    kept: Kept,
    line: Line,
    parts: Parts,
    /// Since when the laptop is there again.
    back: Option<Instant>,
    /// The parts that the lease has, and their head without its time.
    sent: Option<(BTreeMap<String, String>, String)>,
    /// When it last asked the lease for more time, by both clocks.
    asked: (u64, Instant),
    /// The last word of whoever has the lease, and when this computer first saw it.
    word: Option<(Value, Instant)>,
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
                let mut works = self.kept.works;
                let mut says = format!("{err:#}");
                if !self.kept.shared {
                    // Nobody else is there as far as this computer knows.
                    self.allow();
                    works = self.turns.lock().wanted;
                } else if !self.turns.lock().mine() {
                    works = false;
                    // From here a computer that is off looks like one behind a broken network.
                    // Only a person can tell.
                    if self.turns.lease.ssh().is_some() {
                        says += ". It may be at work on this queue, so nothing new starts here. If \
                                 you know that it is not, go on alone: spool cloud standby --off";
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
        self.line.ask(lease, &more)
    }

    fn beat(&mut self) -> Result<(Value, bool)> {
        let wanted = self.turns.lock().wanted;
        let beat = self.turns.beat(wanted);
        // The other computer counts from when the lease hears this, and the answer can take long.
        self.asked = (now(), Instant::now());
        Ok((self.line.ask(&self.turns.lease, &beat)?, wanted))
    }

    /// Work may start here for a while.
    fn allow(&self) {
        let mut shared = self.turns.lock();
        let (at, since) = self.asked;
        (shared.from, shared.until, shared.since) = if self.kept.shared {
            // The clock can be set right by a second or two in between.
            let until = at + TRUST / u64::from(pace());
            (at.saturating_sub(TRUST), until, Some(since))
        } else {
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
            shared.until = self.asked.0 + TRUST / u64::from(pace());
            shared.since = Some(self.asked.1);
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
        if self.ask("leave", &Value::Null, json!({})).is_ok() {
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
        if !self.kept.shared && (!self.laptop() || book["other"].as_u64() > Some(0)) {
            self.kept.shared = true;
            save(&Kept::path(&self.state), &self.kept)?;
        }
        let mut left = !self.laptop();
        if book["holder"] != self.turns.lease.host.as_str() {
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
        let long = Duration::from_secs(BACK) / pace();
        let stopped = !self.laptop() && book["other_works"] == false;
        if stopped || self.back.is_some_and(|since| since.elapsed() >= long) {
            return self.give_back(&book, &epoch, stopped);
        }
        if epoch != self.kept.epoch {
            if !self.rest() {
                self.say(false, "This computer finishes what it began.".into());
                return Ok(());
            }
            self.take(&epoch, left)?;
        }
        if book["checkpoint"] == true {
            // It left again before it took over.
            self.ask("claim", &epoch, json!({}))?;
        }
        self.allow();
        if self.state.join("queue").exists() {
            self.parts.read(&self.state)?;
            self.send(&epoch)?;
        }
        let says = match (self.laptop(), self.kept.shared) {
            _ if !wanted => "Nothing is kept going here that works on the queue.",
            (true, false) => "This computer works. No second one was there yet.",
            (true, true) => "This computer works. The standby goes on once it is quiet.",
            (false, _) => "The laptop is away, so this computer works.",
        };
        self.say(wanted, says.into());
        Ok(())
    }

    /// The laptop is there again, or somebody ended the work on it. So this computer ends its work
    /// and says when that is done.
    fn give_back(&mut self, book: &Value, epoch: &Value, stopped: bool) -> Result<()> {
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
                match self.parts.read(&self.state) {
                    Ok(()) => self.send(epoch)?,
                    // It would never get better, and the laptop must not wait for that.
                    Err(err) => {
                        log(
                            &self.state,
                            json!({"event": "turn", "error": format!("{err:#}")}),
                        );
                    }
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
        let checkpoint = self.ask("load_checkpoint", epoch, json!({}))?["checkpoint"].take();
        let names: BTreeMap<String, String> =
            serde_json::from_value(checkpoint["records"].clone()).unwrap_or_default();
        let own = checkpoint["host"] == self.turns.lease.host.as_str();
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
            let took = checkpoint::take(&self.state, &checkpoint::joined(&parts)?, over)
                .context("cannot take over the queue of the other computer")?;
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
                    let parts = json!({"parts": std::mem::take(&mut some)});
                    self.ask("put_parts", epoch, parts)?;
                    self.still(epoch)?;
                    much = 0;
                }
            }
            self.ask("put_parts", epoch, json!({"parts": some}))?;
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

    /// The standby waits 25 seconds from when it heard a beat. An answer that was long on its way
    /// must not keep the laptop at work until after that.
    #[test]
    fn a_late_answer_counts_from_when_it_was_asked_for() {
        let lease = json!({"url": "ssh:desk", "token": "", "factory": "one", "host": "laptop"});
        let turns = Turns {
            shared: Arc::default(),
            lease: serde_json::from_value(lease).unwrap(),
        };
        let mut side = Side {
            state: PathBuf::new(),
            turns: turns.clone(),
            kept: Kept {
                shared: true,
                ..Kept::default()
            },
            line: Line::default(),
            parts: Parts::default(),
            back: None,
            sent: None,
            asked: (0, Instant::now()),
            word: None,
        };
        let mine = |side: &mut Side, wall: u64, steady: u64| {
            let steady = Instant::now().checked_sub(Duration::from_secs(steady));
            side.asked = (now() - wall, steady.unwrap());
            side.allow();
            turns.mine(true, || false)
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
}
