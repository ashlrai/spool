//! Two computers with one queue. The lease in the cloud says whose turn it is: the laptop works
//! as long as it is there, and the standby goes on once it is quiet. Whoever begins takes over
//! what the other one did first, and whoever ends finishes what it began.
use super::log;
use crate::{
    cloud::Lease,
    lease::{HOSTS, OFFLINE},
    peer::checkpoint::{self, HEAD},
    spec::digest,
    store::{now, save},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::Duration,
};

/// How often each computer says that it is there.
const BEAT: Duration = Duration::from_secs(5);
/// Without a word from the lease for this long, nothing starts. The other computer waits longer.
const TRUST: u64 = OFFLINE - 5;
/// Whoever spoke within this time is there.
const THERE: u64 = 15;
/// About how much is sent at once.
const MUCH: usize = 4_000_000;
const FILE: &str = "turns.json";

/// What stays when the supervisor ends.
#[derive(Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Kept {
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
    /// Somebody wants this computer to work.
    wanted: bool,
    /// Nothing works here, and nothing will start before this side says so.
    idle: bool,
    ended: bool,
}

#[derive(Clone)]
pub(super) struct Turns {
    shared: Arc<Mutex<Shared>>,
    lease: Lease,
}

impl Turns {
    /// Nothing starts before the lease has answered.
    pub fn begin(state: &Path, lease: Lease) -> Self {
        let turns = Self {
            shared: Arc::default(),
            lease,
        };
        let mut side = Side {
            state: state.to_owned(),
            turns: turns.clone(),
            kept: Kept::load(state),
            sent: BTreeMap::new(),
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
        let mine = (shared.from..=shared.until).contains(&now());
        shared.wanted = wanted;
        shared.idle = !mine && !busy();
        mine
    }

    /// The last word of this side.
    pub fn end(&self) {
        self.lock().ended = true;
    }

    /// Somebody ended the work here, so nobody has to go on with it.
    pub fn leave(&self) {
        self.end();
        let _ = self.beat(false);
    }

    fn beat(&self, works: bool) -> Result<Value> {
        self.lease
            .ask(&json!({"op": "beat", "host": self.lease.host, "works": works}))
    }
}

/// This computer, as the lease knows it.
struct Side {
    state: PathBuf,
    turns: Turns,
    kept: Kept,
    /// What the lease has of this queue, each part with its hash.
    sent: BTreeMap<String, String>,
}

impl Side {
    fn run(&mut self) {
        while !self.turns.lock().ended {
            if let Err(err) = self.step() {
                if !self.kept.shared {
                    // Nobody else is there as far as this computer knows.
                    self.allow();
                }
                self.say(self.kept.works, format!("{err:#}"));
            }
            thread::sleep(BEAT);
        }
    }

    fn laptop(&self) -> bool {
        self.turns.lease.host == HOSTS[0]
    }

    fn ask(&self, op: &str, epoch: &Value, more: Value) -> Result<Value> {
        let mut action = json!({"op": op, "host": self.turns.lease.host, "epoch": epoch});
        action.as_object_mut().unwrap().extend(
            more.as_object()
                .into_iter()
                .flatten()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        self.turns.lease.ask(&action)
    }

    /// Work may start here for a while.
    fn allow(&self) {
        let mut shared = self.turns.lock();
        let at = now();
        (shared.from, shared.until) = if self.kept.shared {
            (at, at + TRUST)
        } else {
            (0, u64::MAX)
        };
    }

    /// Nothing starts here any more. Says whether nothing works either.
    fn rest(&self) -> bool {
        let mut shared = self.turns.lock();
        shared.until = 0;
        shared.idle
    }

    /// The other computer must not take over only because much is on its way.
    fn still(&self, epoch: &Value) -> Result<()> {
        let wanted = self.turns.lock().wanted;
        let book = self.turns.beat(wanted)?;
        ensure!(book["epoch"] == *epoch, "the other computer took over");
        let mut shared = self.turns.lock();
        if shared.until > 0 {
            shared.until = shared.until.max(now() + TRUST);
        }
        Ok(())
    }

    fn step(&mut self) -> Result<()> {
        let wanted = self.turns.lock().wanted;
        let mut book = self.turns.beat(wanted)?;
        let ago = |book: &Value, key: &str| {
            let at = |key: &str| book[key].as_u64().unwrap_or(0);
            at("at").saturating_sub(at(key))
        };
        if !self.kept.shared && (!self.laptop() || book["other"].as_u64() > Some(0)) {
            self.kept.shared = true;
            save(&Kept::path(&self.state), &self.kept)?;
        }
        if book["holder"] != self.turns.lease.host.as_str() {
            let idle = self.rest();
            let gone = ago(&book, "last_beat") >= OFFLINE;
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
        }
        let epoch = book["epoch"].clone();
        if epoch != self.kept.epoch {
            if !self.rest() {
                self.say(false, "This computer finishes what it began.".into());
                return Ok(());
            }
            self.take(&epoch)?;
        }
        if !self.laptop() && ago(&book, "other") < THERE {
            // The laptop is back.
            if !self.rest() {
                self.say(false, "The laptop is back. This computer finishes what it began.".into());
                return Ok(());
            }
            if book["checkpoint"] != true {
                self.send(&epoch)?;
                self.ask("checkpoint", &epoch, json!({}))?;
            }
            self.say(false, "The laptop is back and goes on with the queue.".into());
            return Ok(());
        }
        if book["checkpoint"] == true {
            // It left again before it took over.
            self.ask("claim", &epoch, json!({}))?;
        }
        self.allow();
        let says = match (self.laptop(), self.kept.shared) {
            _ if !wanted => "Nothing is kept going here that works on the queue.",
            (true, false) => "This computer works. No second one was there yet.",
            (true, true) => "This computer works. The standby goes on once it is quiet.",
            (false, _) => "The laptop is away, so this computer works.",
        };
        self.say(wanted, says.into());
        self.send(&epoch)
    }

    /// Takes over what the other computer did.
    fn take(&mut self, epoch: &Value) -> Result<()> {
        let checkpoint = self.ask("load_checkpoint", epoch, json!({}))?["checkpoint"].take();
        let own = checkpoint["host"] == self.turns.lease.host.as_str()
            && fs::read_dir(self.state.join("queue/jobs")).is_ok_and(|mut jobs| jobs.next().is_some());
        if !checkpoint.is_null() && !own {
            let names: BTreeMap<String, String> =
                serde_json::from_value(checkpoint["records"].clone())?;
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
                ensure!(!some.is_empty(), "the cloud lease lost a part of the checkpoint");
                for (hash, text) in some {
                    ensure!(digest(text.as_bytes()) == hash, "the cloud lease changed a part");
                    texts.insert(hash, text);
                }
                self.still(epoch)?;
            }
            let parts = names
                .into_iter()
                .map(|(name, hash)| (name, texts[&hash].clone()))
                .collect();
            let took = checkpoint::take(&self.state, &checkpoint::joined(&parts)?)
                .context("cannot take over the queue of the other computer")?;
            log(&self.state, json!({"event": "took_over", "jobs": took["jobs"]}));
        }
        self.sent.clear();
        self.kept.epoch = epoch.as_u64().context("the cloud lease names no turn")?;
        save(&Kept::path(&self.state), &self.kept)
    }

    /// Sends what is new in this queue.
    fn send(&mut self, epoch: &Value) -> Result<()> {
        if !self.state.join("queue").exists() {
            return Ok(());
        }
        let parts = checkpoint::parts(&self.state)?;
        let mut hashes: BTreeMap<_, _> = parts
            .iter()
            .map(|(name, text)| (name.clone(), digest(text.as_bytes())))
            .collect();
        // The time in it is always new.
        let mut head: Value = serde_json::from_str(&parts[HEAD])?;
        head["made_at"] = Value::Null;
        let same = |sent: &BTreeMap<String, String>| {
            sent.len() == hashes.len()
                && sent.get(HEAD) == Some(&digest(head.to_string().as_bytes()))
                && hashes.iter().all(|(name, hash)| name == HEAD || sent.get(name) == Some(hash))
        };
        if same(&self.sent) {
            return Ok(());
        }
        let save = || self.ask("save_checkpoint", epoch, json!({"records": hashes}));
        let mut answer = save()?;
        if answer["stored"] != true {
            let missing: Vec<String> = serde_json::from_value(answer["missing"].take())
                .context("the cloud lease did not take the checkpoint")?;
            let mut some = serde_json::Map::new();
            let mut much = 0;
            for (name, hash) in hashes.iter().filter(|(_, hash)| missing.contains(hash)) {
                much += parts[name].len();
                some.insert(hash.clone(), parts[name].clone().into());
                if much > MUCH {
                    self.ask("put_parts", epoch, json!({"parts": std::mem::take(&mut some)}))?;
                    self.still(epoch)?;
                    much = 0;
                }
            }
            self.ask("put_parts", epoch, json!({"parts": some}))?;
            ensure!(
                save()?["stored"] == true,
                "the cloud lease did not take the checkpoint"
            );
        }
        hashes.insert(HEAD.into(), digest(head.to_string().as_bytes()));
        self.sent = hashes;
        Ok(())
    }

    /// For whoever asks how it goes. Written only when it is new.
    fn say(&mut self, works: bool, says: String) {
        if (self.kept.works, &self.kept.says) != (works, &says) {
            log(&self.state, json!({"event": "turn", "works": works, "says": says}));
            (self.kept.works, self.kept.says) = (works, says);
            let _ = save(&Kept::path(&self.state), &self.kept);
        }
    }
}
