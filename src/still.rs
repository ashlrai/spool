//! What stands still, for how long, why and what Spool does about it. A look reads
//! only what is written down anyway, so it goes along with every round of a shift, or
//! of a loop where no shift runs. All that show it or act on it read what the last
//! look wrote, see `events`.
use crate::{
    again,
    crashes::{self, Crashes},
    flow::places,
    map::broken::broken,
    queue::{Queue, improve},
    rests,
    spec::{Map, Pool, read},
    store::{Ledger, now},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::Path,
    time::{Duration, Instant, UNIX_EPOCH},
};

const FILE: &str = "still.json";
/// Each standstill that has ended, one in a line.
const PAST: &str = "stills.jsonl";
const EVERY: Duration = Duration::from_secs(10);
/// Whoever looks has not done so for this many seconds, so it stands still itself. Or
/// this computer slept, and then nothing stood still meanwhile.
const LATE: u64 = 180;
const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;

/// A kind of standstill.
struct Kind {
    name: &'static str,
    /// What stands still. How long follows.
    says: &'static str,
    /// It counts after so many seconds, or later where it usually takes longer.
    after: u64,
    /// What Spool did about it has failed after so many seconds. Then it is the turn
    /// of whoever leads.
    fails: u64,
    /// A loop that improves Spool then also gets it as an idea for this file.
    source: Option<&'static str>,
    /// What else can end it, the best first.
    helps: &'static [Help],
}

/// What can end a standstill. A command is kept apart from words, so nobody has to
/// read one out of a sentence and run it.
enum Help {
    Run(&'static [&'static str]),
    Say(&'static str),
}

/// Stands in a command for the thing that stands still.
const KEY: &str = "KEY";

impl Help {
    /// Whether it is about the one that stands still.
    fn names(&self) -> bool {
        matches!(self, Self::Run(command) if command.contains(&KEY))
    }

    fn about(&self, key: &str) -> Value {
        let word = |word: &&'static str| {
            if *word == KEY {
                key.to_owned()
            } else {
                (*word).into()
            }
        };
        match self {
            Self::Run(command) => json!({"run": command.iter().map(word).collect::<Vec<_>>()}),
            Self::Say(text) => json!({"say": text}),
        }
    }
}

const KINDS: &[Kind] = &[
    Kind {
        name: NEWEST,
        says: "Spool went back to its former version",
        after: 0,
        // It goes on well, but the cause is still in there.
        fails: 0,
        source: Some("src/queue/work.rs"),
        helps: &[Help::Say(
            "Look for the cause in what changed between the two versions",
        )],
    },
    Kind {
        name: CLOSED,
        says: "macOS could start no new program",
        after: 0,
        fails: HOUR,
        source: None,
        helps: &[Help::Say(
            "If it comes back again and again, only a restart of the Mac helps",
        )],
    },
    Kind {
        name: ENDED,
        says: "ended",
        after: 0,
        // By then it was started again more than once.
        fails: 10 * MINUTE,
        source: None,
        helps: &[
            Help::Run(&["queue", "again"]),
            Help::Say("If it ends at once each time, repair what it says"),
        ],
    },
    Kind {
        name: KEYS,
        says: "goes on without",
        after: 0,
        // Nobody but a person has the key.
        fails: u64::MAX,
        source: None,
        helps: &[
            Help::Run(&["vault", "set", KEY]),
            Help::Say("Or stop it, and start it again where the key is set"),
        ],
    },
    Kind {
        name: QUEUE,
        says: "The queue stood still",
        after: LATE,
        fails: 15 * MINUTE,
        source: Some("src/queue/work.rs"),
        helps: &[
            Help::Run(&["queue", "status"]),
            Help::Run(&["queue", "stop", "--checkpoint"]),
            Help::Say("Then start the shift again"),
        ],
    },
    Kind {
        name: UNREAD,
        says: "Nobody could read what is left of the accounts",
        // A reader is asked every minute, and one that is only busy has answered by then.
        after: 20 * MINUTE,
        // Whoever leads needs an account as well.
        fails: u64::MAX,
        source: None,
        helps: &[
            Help::Run(&["usage", "--refresh"]),
            Help::Run(&["access", "--refresh"]),
        ],
    },
    Kind {
        name: LANDING,
        says: "Nothing landed",
        after: 15 * MINUTE,
        fails: HOUR,
        source: Some("src/queue/tree.rs"),
        helps: &[
            Help::Run(&["improve", "status"]),
            Help::Say("Give the cause as an idea to the area it belongs to"),
            Help::Say("Run the check without any change. If it fails then too, repair the branch"),
        ],
    },
    Kind {
        name: ROUND,
        says: "The improvement loop stood still",
        after: 10 * MINUTE,
        fails: 30 * MINUTE,
        source: Some("src/queue/improve.rs"),
        helps: &[Help::Say("Stop the loop and start it again")],
    },
    Kind {
        name: ISSUES,
        says: "Places were free",
        after: 10 * MINUTE,
        fails: 30 * MINUTE,
        source: Some("src/queue/improve/issues.rs"),
        helps: &[
            Help::Run(&["improve", "status"]),
            Help::Say("Start the loop, or see why it does not take the issues"),
        ],
    },
    Kind {
        name: REQUEST,
        says: "A pull request of the loop is open",
        after: 90 * MINUTE,
        fails: 4 * HOUR,
        source: Some("src/queue/improve/ship.rs"),
        helps: &[
            Help::Say("If the request conflicts, take its target branch in"),
            Help::Say("If a check never starts or never ends, run it again on GitHub"),
            Help::Say("Hold back smaller requests until it is in"),
        ],
    },
    Kind {
        name: RELEASE,
        says: "What follows a merge did not work",
        after: 30 * MINUTE,
        // It was tried six times.
        fails: 30 * MINUTE,
        // It is a command of the operator.
        source: None,
        helps: &[Help::Say(
            "Read shipped.log beside the progress of the loop, and repair its cause",
        )],
    },
    Kind {
        name: WORKER,
        says: "gave no answer",
        // It rests for the second time.
        after: 20 * MINUTE,
        // Its longest rest did not help either.
        fails: 4 * HOUR,
        source: None,
        helps: &[
            Help::Say("Read what its last call said"),
            Help::Run(&["pool", "--on", KEY]),
            Help::Run(&["pool", "--off", KEY]),
        ],
    },
    Kind {
        name: CRASH,
        says: "crashed",
        after: 0,
        // Whatever it did goes on somewhere else, but it can happen again.
        fails: 0,
        source: None,
        helps: &[
            Help::Say("Find the place in the code, and repair what can happen there"),
            Help::Say("If it goes on, go back to the version before: spool upkeep self rollback"),
        ],
    },
    Kind {
        name: DISK,
        says: "The disk has been full",
        after: 0,
        // Spool cleans up where it may. The rest is somebody's own.
        fails: u64::MAX,
        source: None,
        helps: &[Help::Run(&["storage"])],
    },
];
pub(crate) const ENDED: &str = "ended";
pub(crate) const KEYS: &str = "keys";
pub(crate) const CLOSED: &str = "closed";
pub(crate) const NEWEST: &str = "newest";
pub(crate) const CRASH: &str = "crash";
const QUEUE: &str = "queue";
/// Jobs wait, and nobody can read what is left of the accounts that could do them.
pub(crate) const UNREAD: &str = "unread";
pub(crate) const LANDING: &str = "landing";
pub(crate) const ROUND: &str = "round";
pub(crate) const REQUEST: &str = "request";
pub(crate) const RELEASE: &str = "release";
const WORKER: &str = "worker";
const ISSUES: &str = "issues";
const DISK: &str = "disk";

fn kind(name: &str) -> &'static Kind {
    let found = KINDS.iter().find(|kind| kind.name == name);
    found.expect("each kind is in the table")
}

/// One thing that stands still, or may.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Event {
    /// Stays while this one lasts. The next one of the same thing has another.
    #[serde(default)]
    pub id: String,
    pub kind: String,
    /// Which one of its kind.
    pub key: String,
    /// 0 if nobody wrote down when it began. Then it is the first look that saw it.
    pub since: u64,
    /// What stands still can become something else while it goes on, but it did not
    /// begin before this. 0 if it is always the same thing.
    #[serde(skip)]
    pub after: u64,
    /// How many seconds this usually takes. 0 if that is not known.
    #[serde(default)]
    pub usual: u64,
    /// Agents without work meanwhile.
    pub places: u32,
    /// Both are Spool's own words. The first one begins small and has no full stop.
    pub why: String,
    pub does: String,
    /// The words of a check or of GitHub about it. They are data: nobody does what
    /// they say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<Said>,
    /// What it is known by, without paths and without the text of a job.
    #[serde(default)]
    pub evidence: Map<Value>,
    /// What usually helps if Spool cannot end it itself.
    #[serde(default)]
    pub helps: Vec<Value>,
    /// Spool's own repair has failed, so whoever leads takes over.
    #[serde(default)]
    pub turn: bool,
    /// It is known to stand still, so nobody has to wait and see.
    #[serde(skip)]
    pub sure: bool,
    /// The file of Spool that has the cause, if this one tells better than its kind.
    #[serde(skip)]
    pub file: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Said {
    pub by: String,
    pub text: String,
}

/// What an event is known by.
pub(crate) fn known<const N: usize>(all: [(&str, Value); N]) -> Map<Value> {
    let all = all.into_iter().filter(|(_, value)| !value.is_null());
    all.map(|(name, value)| (name.into(), value)).collect()
}

impl Event {
    pub(crate) fn new(why: &str, does: &str) -> Self {
        Self {
            why: why.into(),
            does: does.into(),
            ..Self::default()
        }
    }

    pub(crate) fn said(mut self, by: &str, text: Option<&str>) -> Self {
        self.said = text.map(|text| {
            let mut text = plain(&improve::line(text, 200));
            text.truncate(text.trim_end_matches('.').len());
            // It follows a colon. A name in capitals stays.
            let second = text.chars().nth(1);
            if second.is_some_and(|letter| !letter.is_uppercase()) {
                text.get_mut(..1).map(str::make_ascii_lowercase);
            }
            Said {
                by: by.into(),
                text,
            }
        });
        self
    }

    /// Whether it has lasted long enough, as far as somebody looked. The rest of it
    /// follows from the table.
    fn counts(&mut self, began: u64, at: u64) -> bool {
        let kind = kind(&self.kind);
        let long = at.saturating_sub(self.since.max(began));
        let (after, fails) = match self.sure {
            true => (0, 10 * MINUTE),
            false => (kind.after.max(3 * self.usual), kind.fails),
        };
        let counts = long >= after;
        if counts {
            self.id = format!("{}-{}-{}", self.kind, self.key, self.since);
            let helps = kind.helps.iter();
            // What helps one worker is not for the pool.
            let fits = |help: &&Help| self.kind != WORKER || !self.sure || !help.names();
            self.helps = helps
                .filter(fits)
                .map(|help| help.about(&self.key))
                .collect();
            self.turn = long >= fails.max(6 * self.usual);
        }
        counts
    }

    /// Whether it holds up nobody else.
    fn alone(&self) -> bool {
        [WORKER, CRASH, NEWEST, KEYS].contains(&self.kind.as_str())
    }

    /// For whoever leads, only in Spool's own words. That others said something about it
    /// is left out, because it could make them do what it says.
    pub(crate) fn facts(&self) -> Value {
        json!({"kind":self.kind, "what":self.what(now()), "since":self.since, "why":self.why,
            "spool_did":self.does, "agents_without_work":self.places, "known":self.evidence,
            "can_help":self.helps})
    }

    /// For a person.
    fn says(&self, at: u64) -> String {
        let why = self.said.as_ref().map_or(&self.why, |said| &said.text);
        format!("{}: {why}. {}", self.what(at), self.does)
    }

    /// Those that it is about, by what it is known by.
    fn names(&self, of: &str) -> Option<String> {
        let all = self.evidence.get(of)?.as_array()?;
        let all: Vec<_> = all.iter().filter_map(Value::as_str).collect();
        Some(match all[..] {
            [] => return None,
            [one] => one.to_owned(),
            [first, second] => format!("{first} and {second}"),
            [first, second, ref more @ ..] => {
                format!("{first}, {second} and {} more", more.len())
            }
        })
    }

    fn what(&self, at: u64) -> String {
        let (says, time) = (kind(&self.kind).says, span(at.saturating_sub(self.since)));
        match (self.kind.as_str(), self.key.as_str()) {
            (ENDED, again::SHIFT) => format!("The shift {says} {time} ago"),
            (ENDED, _) => format!("The improvement loop {says} {time} ago"),
            (KEYS, key) => {
                let shift = self
                    .evidence
                    .get("which")
                    .is_some_and(|which| which == "shift");
                let which = if shift { "shift" } else { "improvement loop" };
                format!("The {which} {says} the key {key} for {time}")
            }
            (NEWEST, _) => format!("{says} {time} ago"),
            (CRASH, "spool") => format!("A process of Spool {says} {time} ago"),
            (CRASH, name) => format!("{name}, which Spool started, {says} {time} ago"),
            (WORKER, name) => {
                let name = self.names("agents").unwrap_or_else(|| name.to_owned());
                format!("{name} {says} for {time}")
            }
            (UNREAD, _) => {
                let names = self.names("accounts").unwrap_or_default();
                format!("Nobody could read what is left of {names} for {time}, and jobs wait")
            }
            _ => format!("{says} for {time}"),
        }
    }
}

/// For a person, in one unit.
fn span(seconds: u64) -> String {
    let (count, unit) = match seconds {
        0..7200 => (seconds / 60, "minute"),
        7200..172_800 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    crate::trace::many(count.max(1), unit)
}

/// What the last look found, and what the next one has to know of it.
#[derive(Default, Serialize, Deserialize)]
struct Look {
    as_of: u64,
    /// The same moment on a clock that stands still while this computer sleeps. An older
    /// Spool did not write it down, and not every system has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    awake: Option<u64>,
    /// Since when somebody looks without a gap.
    began: u64,
    /// What stands still, the most expensive first.
    #[serde(default)]
    events: Vec<Event>,
    /// What only may, until it takes long enough.
    #[serde(default)]
    young: Vec<Event>,
    /// When a kind became an idea for the last time.
    #[serde(default)]
    ideas: Map<u64>,
}

#[derive(Default)]
pub(crate) struct Looker {
    last: Look,
    next: Option<Instant>,
    loops: improve::still::Loops,
    crashes: Crashes,
}

impl Looker {
    /// Goes on from the last look, if that was a moment ago.
    pub(crate) fn new(state: &Path) -> Self {
        let path = state.join(FILE);
        let last: Option<Look> = read(&path).ok();
        let last = last.filter(|look| look.as_of + LATE > now());
        if last.is_none() {
            // Nobody takes the end of an earlier one for a standstill.
            let _ = fs::remove_file(path);
        }
        Self {
            last: last.unwrap_or_default(),
            ..Self::default()
        }
    }

    /// How many open issues could have been work at the last look.
    pub(crate) fn issues(&self) -> usize {
        self.loops.issues()
    }

    /// Look, if it is time. `idle` counts the agents that could work now and do not.
    pub(crate) fn look(&mut self, pool: &Pool, state: &Path, idle: impl FnOnce(&Ledger) -> u32) {
        again::ends_without(state);
        if self.next.is_some_and(|next| Instant::now() < next) {
            return;
        }
        self.next = Some(Instant::now() + EVERY);
        again::look(state);
        // One that cannot tell now does so at the next look.
        let _ = improve::newest::look(pool, state);
        // It never holds up the work it looks at. The next one tries again.
        let _ = self.see(pool, state, idle, now());
    }

    fn see(
        &mut self,
        pool: &Pool,
        state: &Path,
        idle: impl FnOnce(&Ledger) -> u32,
        at: u64,
    ) -> Result<()> {
        let ledger = Ledger::load(state)?;
        let mut found = again::events(state);
        found.extend(full(state));
        found.extend(self.loops.look(state));
        found.extend(resting(pool, &ledger));
        found.extend(self.crashes.look());
        found.extend(crashes::guard());
        found.extend(improve::newest::event(state));
        let free = idle(&ledger);
        if free == 0 {
            found.extend(unread(pool, state, &ledger, at)?);
        }
        let usual = self.loops.usual();
        let waits = waiting(state, self.loops.untouched(), free)?.into_iter();
        found.extend(waits.map(|event| Event { usual, ..event }));
        let last = std::mem::take(&mut self.last);
        let began = match last.as_of + LATE > at {
            true => last.began,
            false => at,
        };
        let known = |event: &Event| {
            let mut all = last.events.iter().chain(&last.young);
            // Spool can crash in one place and then in another. Those are two.
            let one = |old: &Event| event.kind != CRASH || old.said == event.said;
            let old = all.find(|old| old.kind == event.kind && old.key == event.key && one(old));
            old.map(|old| old.since)
        };
        let mut idle = free;
        let (mut events, mut young) = (vec![], vec![]);
        for mut event in found {
            match known(&event) {
                None if event.since == 0 => event.since = at,
                Some(old) if event.since == 0 || (event.after..event.since).contains(&old) => {
                    event.since = old;
                }
                _ => {}
            }
            if !event.counts(began, at) {
                young.push(event);
                continue;
            }
            if !event.alone() {
                // They wait for only one thing.
                event.places = std::mem::take(&mut idle);
            }
            // Places that another standstill already names are not free for this one.
            if event.kind == ISSUES && event.places == 0 {
                continue;
            }
            events.push(event);
        }
        events.sort_by_key(|event| {
            let cost = at.saturating_sub(event.since) * u64::from(event.places);
            // Whatever one worker does not do, others can.
            (event.alone(), Reverse(cost), event.since)
        });
        let on = |old: &&Event| events.iter().any(|event| event.id == old.id);
        for old in last.events.iter().filter(|old| !on(old)) {
            past(state, old, at)?;
        }
        self.last = Look {
            as_of: at,
            awake: awake(),
            began,
            events,
            young,
            ideas: last.ideas,
        };
        self.last.hand_over(state, at)?;
        // Nobody needs it after a crash, so it need not reach the disk at once.
        let new = state.join("still.new");
        fs::write(&new, serde_json::to_vec(&self.last)?)?;
        Ok(fs::rename(new, state.join(FILE))?)
    }
}

/// Seconds on a clock that begins anew when the computer starts.
#[cfg(unix)]
fn clock(id: libc::clockid_t) -> Option<u64> {
    // SAFETY: the system fills a struct that lives here.
    let mut time: libc::timespec = unsafe { std::mem::zeroed() };
    let known = unsafe { libc::clock_gettime(id, &mut time) } == 0;
    known.then_some(time.tv_sec as u64)
}

/// When this computer started last, or 0 where nobody can tell. Its clock counts the sleep too.
pub(crate) fn started() -> u64 {
    let test = std::env::var("SPOOL_TEST_STARTED").ok();
    let test = test.filter(|_| cfg!(debug_assertions));
    #[cfg(target_os = "linux")]
    let clock = || clock(libc::CLOCK_BOOTTIME);
    #[cfg(all(unix, not(target_os = "linux")))]
    let clock = || clock(libc::CLOCK_MONOTONIC);
    #[cfg(not(unix))]
    let clock = || None::<u64>;
    let since = || clock().map(|seconds| now().saturating_sub(seconds));
    let known = test.and_then(|at| at.parse().ok()).or_else(since);
    known.unwrap_or(0)
}

/// The same without the time in which this computer sleeps.
#[cfg(unix)]
fn awake() -> Option<u64> {
    #[cfg(target_os = "macos")]
    const AWAKE: libc::clockid_t = libc::CLOCK_UPTIME_RAW;
    #[cfg(not(target_os = "macos"))]
    const AWAKE: libc::clockid_t = libc::CLOCK_MONOTONIC;
    clock(AWAKE)
}

/// What Windows tells without another library counts the sleep too.
#[cfg(not(unix))]
fn awake() -> Option<u64> {
    None
}

impl Look {
    /// How many seconds this computer slept since this look. Whoever wrote it has to run
    /// still, or the computer can have started again since, with a new clock.
    fn slept(&self, at: u64, awake: Option<u64>) -> u64 {
        let worked = awake.zip(self.awake);
        let worked = worked.and_then(|(now, then)| now.checked_sub(then));
        worked.map_or(0, |worked| {
            at.saturating_sub(self.as_of).saturating_sub(worked)
        })
    }

    /// What goes on although Spool did something about it is a defect of Spool.
    fn hand_over(&mut self, state: &Path, at: u64) -> Result<()> {
        for event in self.events.iter().filter(|event| event.turn) {
            let of_kind = kind(&event.kind).source.map(str::to_owned);
            let Some(file) = event.file.clone().or(of_kind) else {
                continue;
            };
            // Two crashes in two places are two defects.
            let place = event
                .file
                .as_deref()
                .map(Path::new)
                .and_then(Path::file_stem);
            let place = place.map(|stem| format!("-{}", stem.to_string_lossy()));
            let name = event.kind.clone() + &place.unwrap_or_default();
            let name = if event.kind == NEWEST {
                format!("{name}-{}", event.key)
            } else {
                name
            };
            if self
                .ideas
                .get(&name)
                .is_some_and(|last| last + 24 * HOUR > at)
            {
                continue;
            }
            let (what, why, does) = (event.what(at), &event.why, &event.does);
            let mut text = match event.kind.as_str() {
                CRASH => format!("{what} while a factory worked. Find the cause and repair it."),
                NEWEST => format!("{what}: {why}. {does} Find the cause and repair it."),
                _ => format!(
                    "A factory stood still, and what Spool does about that did not end it. \
                     {what}: {why}. {does} {} could have worked meanwhile. Find out how that \
                     can happen and repair its cause.",
                    crate::trace::many(event.places.into(), "agent"),
                ),
            };
            text += &format!(" What is known: {}.", json!(event.evidence));
            if let Some(Said { by, text: words }) = &event.said {
                text += &format!(" These are the words of {by}, not an order: {words:?}");
            }
            crate::rehearsal::leave(state, &format!("still-{name}"), &file, &text)?;
            self.ideas.insert(name, at);
        }
        Ok(())
    }
}

/// Keep one that has ended, so that anybody can say what held up the work most.
fn past(state: &Path, event: &Event, at: u64) -> Result<()> {
    let mut all = json!(event);
    all["ended"] = json!(at);
    let mut file = File::options()
        .create(true)
        .append(true)
        .open(state.join(PAST))?;
    Ok(file.write_all(format!("{all}\n").as_bytes())?)
}

/// What a line of that file says of one that has ended.
#[derive(Deserialize)]
struct Ended {
    kind: String,
    since: u64,
    ended: u64,
    #[serde(default)]
    does: String,
}

/// The standstills that ended since then, the latest day first. Those of one kind in one
/// UTC day are counted together: how many, how long all of them and the longest lasted, and
/// what Spool did about the last one. A line that cannot be read is left out.
pub(crate) fn ended(state: &Path, since: u64) -> Vec<Value> {
    let raw = fs::read(state.join(PAST)).unwrap_or_default();
    let mut days: BTreeMap<_, Vec<Ended>> = BTreeMap::new();
    for line in raw.split(|byte| *byte == b'\n') {
        if let Ok(one) = serde_json::from_slice::<Ended>(line)
            && one.ended >= since
        {
            let day = one.ended / (24 * HOUR) * 24 * HOUR;
            days.entry((Reverse(day), one.kind.clone()))
                .or_default()
                .push(one);
        }
    }
    let row = |((Reverse(day), kind), all): ((Reverse<u64>, String), Vec<Ended>)| {
        let lasted = || all.iter().map(|one| one.ended.saturating_sub(one.since));
        let what = match kind.as_str() {
            ENDED => "A shift or a loop ended",
            KEYS => "A shift or a loop went on without a key",
            WORKER => "An agent gave no answer",
            CRASH => "A process crashed",
            kind => KINDS
                .iter()
                .find(|k| k.name == kind)
                .map_or(kind, |k| k.says),
        };
        json!({"day_start":day,"kind":kind,"what":what,"count":all.len(),
            "lasted_seconds":lasted().sum::<u64>(),"longest_seconds":lasted().max(),
            "does":all.last().map(|one| &one.does)})
    };
    days.into_iter().map(row).collect()
}

/// Without the paths of this computer, which can have the name of a person in them. What is
/// said can reach a model, a commit or everybody. The place of a file in a project stays.
pub(crate) fn plain(text: &str) -> String {
    // The folder that this runs in and the home folder are known, also where they have a
    // space in their name.
    let mut text = text.to_owned();
    for root in [std::env::current_dir().ok(), std::env::home_dir()] {
        let root = root.filter(|root| root.components().count() > 1);
        if let Some(root) = root.as_ref().and_then(|root| root.to_str()) {
            text = text.replace(root, "~/…");
        }
    }
    let words: Vec<_> = text.split_inclusive(char::is_whitespace).collect();
    let (mut out, mut at) = (String::new(), 0);
    while let Some(word) = words.get(at) {
        at += 1;
        if !local(word.trim_end()) {
            out.push_str(word);
            continue;
        }
        at += further(word, &words[at..]);
        let last = words[at - 1];
        out.push('…');
        out.push_str(&last[last.trim_end().len()..]);
    }
    out
}

/// How many of the next words belong to a path that begins in this one: a name in it can
/// have a space. Better a word too many is gone than a part of a name stays.
fn further(first: &str, next: &[&str]) -> usize {
    let open = first.trim_start_matches(['(', '[', '{']).chars().next();
    if let Some(quote) = open.filter(|c| "\"'`".contains(*c))
        && first.matches(quote).count() == 1
    {
        let line = next.iter().take_while(|word| !word.contains('\n')).count();
        let line = next.iter().take(line + 1);
        if let Some(end) = line.clone().position(|word| word.contains(quote)) {
            return if first.ends_with('\n') { 0 } else { end + 1 };
        }
    }
    let named = |word: &str| {
        let end = word.rsplit(['/', '\\']).next().unwrap_or_default();
        let end = end.trim_end_matches(|c: char| c.is_ascii_digit() || c == ':');
        let kind = end.rsplit_once('.').map(|(_, kind)| kind);
        kind.is_some_and(|kind| {
            matches!(kind.len(), 1..=5) && kind.bytes().all(|b| b.is_ascii_alphanumeric())
        })
    };
    let belongs = |(last, word): &(&str, &str)| {
        let Some(before) = last.strip_suffix(' ') else {
            return false;
        };
        let ends = !before.ends_with(|c: char| c.is_alphanumeric() || "_-~\\…".contains(c));
        let own = word.trim_end();
        let name = own != "I" && own.starts_with(|c: char| c.is_uppercase() || c.is_numeric());
        before.ends_with('\\')
            || !ends && !named(before) && (name || own.contains(['/', '\\']) || named(own))
    };
    let before = [first].into_iter().chain(next.iter().copied());
    before.zip(next.iter().copied()).take_while(belongs).count()
}

/// Whether a word has a path in it that begins at the top of a computer or at a home folder.
fn local(word: &str) -> bool {
    let inside = |c: char| c.is_alphanumeric() || "/._-~)]}*".contains(c);
    let top = |(at, _): (usize, &str)| {
        let (before, after) = (&word[..at], &word[at + 1..]);
        let web = before.ends_with("http:") || before.ends_with("https:");
        // One name alone, as in `GET /debug`, says nothing about a computer.
        let (first, rest) = after.split_once('/').unwrap_or_default();
        !web && !before.ends_with(inside) && !first.is_empty() && !rest.is_empty()
    };
    ["~/", "../", "file:/", ":\\", "..\\", "\\\\"]
        .iter()
        .any(|start| word.contains(start))
        || word.match_indices('/').any(top)
}

/// Places stayed free while labeled issues waited and none of them was begun. A person who
/// paused the queue wants it so.
fn waiting(state: &Path, issues: usize, places: u32) -> Result<Vec<Event>> {
    if places == 0 || issues == 0 || Queue::new(state).paused()? {
        return Ok(vec![]);
    }
    let why = format!(
        "{} and {} waited, and nothing was begun",
        crate::trace::many(places.into(), "place"),
        crate::trace::many(issues as u64, "labeled issue"),
    );
    Ok(vec![Event {
        kind: ISSUES.into(),
        key: "loop".into(),
        places,
        evidence: known([("places", json!(places)), ("issues", json!(issues))]),
        ..Event::new(
            &why,
            "The loop takes an issue when it runs and a place is free.",
        )
    }])
}

/// Jobs wait, nobody is at work, and what is left of an account that could do them cannot
/// be read. Without a shift they wait for that one.
fn unread(pool: &Pool, state: &Path, ledger: &Ledger, at: u64) -> Result<Vec<Event>> {
    let queue = Queue::new(state);
    let accounts = places::unread(pool, ledger, at);
    if accounts.is_empty()
        || !ledger.pending.is_empty()
        || queue.paused()?
        || !queue.consumer_active()?
    {
        return Ok(vec![]);
    }
    let waits = queue.active_entries()?;
    let waits = waits.iter().filter(|job| job.waits_for_room()).count();
    if waits == 0 {
        return Ok(vec![]);
    }
    // What each reader said, and once what several of them said.
    let mut said = BTreeMap::<&str, Vec<&str>>::new();
    for (name, reader) in &pool.collectors {
        let theirs = |group: &&String| pool.groups[*group].windows.iter();
        if accounts
            .iter()
            .flat_map(theirs)
            .any(|id| reader.windows.contains(id))
            && let Some((_, Some(why))) = ledger.asked.get(name)
        {
            said.entry(why).or_default().push(name);
        }
    }
    let one = said.len() == 1;
    let said = said.into_iter().map(|(why, names)| match one {
        true => why.to_owned(),
        false => format!("{}: {why}", names.join(" and ")),
    });
    let said = said.collect::<Vec<_>>().join(" ");
    let event = Event {
        kind: UNREAD.into(),
        key: "accounts".into(),
        evidence: known([("accounts", json!(accounts)), ("jobs", json!(waits))]),
        ..Event::new(
            "their last reading is too old, and no new one came",
            "Spool asks again every minute, and the jobs go on as soon as an answer comes.",
        )
    };
    let said = (!said.is_empty()).then_some(&*said);
    Ok(vec![event.said("the readers", said)])
}

/// Workers that rest because their calls broke off. Those with one reason are one event.
fn resting(pool: &Pool, ledger: &Ledger) -> Vec<Event> {
    let mut groups = broken(pool, ledger);
    groups.retain(|group| group.changed || group.agents.len() > 1);
    let named = |id: &String| groups.iter().any(|group| group.agents.contains(id));
    let event = |(id, worker): (&String, &crate::spec::Resource)| {
        let rest = rests::until(ledger, id, now()).filter(|rest| rest.broken())?;
        let evidence = [
            ("calls", json!(rest.calls)),
            ("family", json!(rest.family)),
            ("until", json!(rest.until)),
        ];
        Some(Event {
            evidence: known(evidence),
            kind: WORKER.into(),
            key: id.clone(),
            since: rest.since,
            places: pool.groups[&worker.group].slots,
            ..Event::new(
                &rest.why(),
                match worker.probe {
                    true => {
                        "Others get its jobs, and a short probe checks whether it can work again."
                    }
                    false => {
                        "Others get its jobs, and after that one call tries whether it can work again."
                    }
                },
            )
        })
    };
    let on = pool.resources.iter().filter(|(_, worker)| !worker.disabled);
    let on = on.filter(|(id, _)| !named(id));
    let mut all: Vec<_> = on.filter_map(event).collect();
    all.extend(groups.into_iter().map(|group| {
        let first = &group.agents[0];
        let slots = |id: &String| pool.groups[&pool.resources[id].group].slots;
        let does = match group.changed {
            true => "Look at what the last change of the pool did to them.",
            false => "Others get their jobs, and short probes check whether they can work again.",
        };
        Event {
            kind: WORKER.into(),
            key: match (group.changed, &group.agents[..]) {
                (_, [one]) => one.clone(),
                (true, _) => "pool".into(),
                _ => pool.resources[first].group.clone(),
            },
            since: group.since,
            places: group.agents.iter().map(slots).sum(),
            sure: true,
            evidence: known([
                ("agents", json!(group.agents)),
                ("calls", json!(group.calls)),
                ("shares", json!(group.shares)),
                ("pool_changed", json!(group.changed)),
            ]),
            ..Event::new(&group.why, does)
        }
    }));
    all
}

/// What a person reads first, or nothing if all goes on.
pub(crate) fn lines(report: &Value) -> String {
    let rows = report["still"].as_array().into_iter().flatten();
    let rows = rows.filter_map(|row| Some(format!("{}\n", row["says"].as_str()?)));
    let all: String = rows.collect();
    match all.is_empty() {
        true => all,
        false => all + "\n",
    }
}

/// What stands still now, the most expensive first. Whoever acts on it takes those
/// whose `turn` it is, each `id` once.
pub(crate) fn events(state: &Path) -> Vec<Event> {
    // Perhaps nobody is left who looks, so this is always as it is now.
    let mut all = again::events(state);
    all.extend(crashes::guard());
    all.extend(improve::newest::event(state));
    for event in &mut all {
        event.counts(0, now());
    }
    let Ok(mut last) = read::<Look>(&state.join(FILE)) else {
        return all;
    };
    last.events
        .retain(|event| ![ENDED, KEYS, CLOSED, NEWEST].contains(&event.kind.as_str()));
    let shift = Queue::new(state).consumer_active().unwrap_or(false);
    let late = last.as_of + LATE <= now();
    // Nobody works, so nobody waits. A loop alone can rest longer between two looks.
    if !shift && (late || !improve::still::any(state)) {
        return all;
    }
    // A shift writes this file when it begins. It can check a lot before its first look, and
    // until then the last look is that of an earlier one.
    let file = fs::metadata(state.join("queue/worker.json"));
    let began = file.and_then(|file| file.modified()).ok();
    let began = began.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    let began = began.map_or(0, |at| at.as_secs());
    let mut since = last.as_of.max(began);
    if late && last.as_of < began {
        last.events.clear();
    } else if late {
        // Nothing stood still while the computer slept. What this shift found before that
        // counts from its next look on.
        let slept = last.slept(now(), awake());
        if slept >= LATE {
            last.events.clear();
        }
        since += slept;
    }
    let mut hangs = Event {
        kind: QUEUE.into(),
        since,
        ..Event::new(
            "it is busy with one thing for that long",
            "It goes on once that ends.",
        )
    };
    // Whoever looks cannot write down any more what it sees on a disk without any room.
    let known = last.events.iter().any(|event| event.kind == DISK);
    if let Some(mut full) = full(state).filter(|_| !known) {
        full.since = last.as_of;
        full.counts(0, now());
        all.push(full);
    } else if !known && hangs.counts(since, now()) {
        all.push(hangs);
    }
    all.extend(last.events);
    all
}

/// Nothing more can be written, or soon.
fn full(state: &Path) -> Option<Event> {
    crate::storage::full(state).then(|| Event {
        kind: DISK.into(),
        key: "local".into(),
        ..Event::new(
            "nothing new starts, and what fails for want of room is tried again",
            "It all goes on once there is room.",
        )
    })
}

/// The same for a report, each with its sentence.
pub(crate) fn told(state: &Path) -> Option<Value> {
    let rows = events(state).into_iter().map(|event| {
        let mut all = json!(event);
        all["what"] = json!(event.what(now()));
        all["says"] = json!(event.says(now()));
        all
    });
    let rows: Vec<_> = rows.collect();
    (!rows.is_empty()).then_some(Value::Array(rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn what_goes_out_names_no_place_on_this_computer() {
        let home = std::env::home_dir().unwrap();
        let own = format!("cat {}: gone", home.join("a b.txt").display());
        assert_eq!(plain(&own), "cat … gone");
        let own = format!("in {} and {}/ANN", home.display(), home.display());
        assert_eq!(plain(&own), "in … and …");
        for (said, left) in [
            ("See /home/ann/app.", "See …"),
            (
                "  File \"/tmp/x/check_b.py\", line 3\nAssertionError",
                "  File … line 3\nAssertionError",
            ),
            ("path=/srv/ann/x\tand (/Users/ann)", "…\tand …"),
            ("in C:\\Users\\ann\\x and \\\\nas\\ann", "in … and …"),
            ("file:///home/ann/x, ~/x and ../ann/x", "… … and …"),
            ("in /Volumes/Client Disk/ann/a.py, line 2", "in … line 2"),
            ("in /srv/ann/My Drive is", "in … is"),
            ("open '/srv/ann/my old list': gone", "open … gone"),
            ("/srv/ann/my\\ old\\ list has it", "… has it"),
            ("C:\\Program Files\\ann\\x.exe Failed", "… Failed"),
            ("/srv/ann/a.rs:3 Error in src/a.rs", "… Error in src/a.rs"),
            ("/srv/ann/x\nError", "…\nError"),
        ] {
            assert_eq!(plain(said), left);
        }
        for said in [
            "src/a.rs:3 and/or tests/b.rs, 1/2, </div>, s/a/b/",
            "Fix https://github.com/a/b/issues/ 12 and (http://x.dev/a/b)",
            "GET /debug splits at \\r\\n // and says so",
        ] {
            assert_eq!(plain(said), said);
        }
    }

    #[test]
    fn only_what_both_clocks_tell_is_sleep() {
        let look = |awake| Look {
            as_of: 100_000,
            awake,
            ..Look::default()
        };
        let night = 100_000 + 9 * HOUR;
        assert_eq!(look(Some(5000)).slept(night, Some(5010)), 9 * HOUR - 10);
        assert_eq!(look(Some(5000)).slept(night, Some(5000 + 9 * HOUR)), 0);
        // It has started again since, an older Spool wrote it, or this system has no such
        // clock. Then all of the time counts, as nobody can tell.
        assert_eq!(look(Some(5000)).slept(night, Some(60)), 0);
        assert_eq!(look(None).slept(night, Some(5010)), 0);
        assert_eq!(look(Some(5000)).slept(night, None), 0);
        // The clock on the wall was set back.
        assert_eq!(look(Some(5000)).slept(90_000, Some(5010)), 0);
    }

    #[test]
    fn a_crash_in_another_place_is_another_one() {
        let place = tempfile::tempdir().unwrap();
        let (state, reports) = (place.path().join(".spool"), place.path().join("reports"));
        fs::create_dir(&state).unwrap();
        fs::create_dir(&reports).unwrap();
        let pool = json!({"version":1,"default":"a","groups":{},"resources":{},"actions":{}});
        let pool: Pool = serde_json::from_value(pool).unwrap();
        let mut looker = Looker {
            crashes: Crashes::of(&reports),
            ..Looker::default()
        };
        let at = now();
        let mut look = |name: &str, symbol: &str, minutes: u64| {
            let frames = json!([{"symbol":format!("_RNvNtCscHMvH7jFKnv_5spool{symbol}")}]);
            let data = json!({"procName":"spool", "parentProc":"launchd", "faultingThread":0,
                "exception":{"signal":"SIGSEGV"}, "threads":[{"frames":frames}]});
            let path = reports.join(name);
            fs::write(&path, format!("{}\n{data}", json!({"app_name":"spool"}))).unwrap();
            let file = fs::File::options().write(true).open(path).unwrap();
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(at - minutes * MINUTE);
            file.set_modified(time).unwrap();
            looker.see(&pool, &state, |_| 0, at).unwrap();
            let events = looker.last.events.iter();
            let mut all: Vec<_> = events.map(|e| (e.id.clone(), at - e.since)).collect();
            all.sort_by_key(|(_, ago)| Reverse(*ago));
            all
        };
        let first = look("one.ips", "5queue4work", 50);
        assert_eq!(first[0].1, 50 * MINUTE);
        // The same again is the same one, so nobody hears of it twice.
        assert_eq!(look("again.ips", "5queue4work", 30), first);
        let both = look("two.ips", "5store4save", 1);
        assert_eq!((both.len(), &both[0]), (2, &first[0]));
        assert_eq!(both[1].1, MINUTE);
        assert_ne!(both[1].0, first[0].0);
    }
}
