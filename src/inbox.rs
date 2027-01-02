//! Everything that waits for a person, in one list. The command line, the app
//! and the phone show what is made here. An answer runs a command that exists
//! anyway, so it can do nothing that a person could not type.
//!
//! # An entry
//!
//! What has no value is left out.
//!
//! ```text
//! id        the same for as long as it waits: its kind, a dash and a key
//! kind      what it is. All of one kind can get the same answer at once.
//! ask       what to do or to decide, in one sentence
//! why       the reason, in one sentence
//! from      who asks, unless it is Spool: a worker, a teammate, "leader"
//! job       the job it is about
//! account   the account it is about, by its ID
//! provider  whose mark stands beside it: "claude", "codex", "grok"
//! host      the computer it is about. "local" is this one.
//! waiting   how many jobs wait for it
//! since     when it began
//! due       when it is too late, such as the end of a sign-in or of an offer
//! doing     {says, since} while an answer that takes a while is carried out
//! failed    why the last answer did not work
//! answers   one for each button, the best first
//! text      {label, then, run} where words of a person are an answer, too
//! best      why the first answer is the first
//! nothing   what happens without an answer
//! all       {ask, why, nothing, answers} for a question about all that are like it
//! ```
//!
//! What is due within the hour comes first, then what stops the whole factory, and
//! then what most jobs wait for.
//!
//! # An answer
//!
//! It has an `id`, a `label`, `then` for what follows from it, `away` if it needs
//! nobody at the computer, and one of these:
//!
//! - `run`, the arguments of a command of this program.
//! - `open`, a page of the app or a link. Only a person can do it there.
//! - Neither. There is nothing to do, and the entry goes for good.
//!
//! A command that takes a while has `doing` and `done`, the words for meanwhile
//! and for afterwards. Spool looks again once it is over. An entry that is still
//! there has `failed` then. For one that is gone, `done` of the list says so for
//! some minutes. To sign in is
//! `Answer::new("signin", "Sign in", &[…]).here().slow("Signing in…", "Grok works again.")`
//! with a command that returns when the person is done or gave up.
//!
//! # A source
//!
//! Each is a method in `inbox/sources.rs`. It reads what Spool knows already,
//! contacts nobody, and returns nothing once a thing is settled, however that
//! came about. Nobody has to take an entry away. What a person reads about its kind
//! stands in `inbox/words.rs`.
mod sources;
pub(crate) mod tell;
mod words;
use crate::{
    activity, kit, lead, overview,
    queue::{self, improve, notes},
    report, show,
    spec::{Map, Mission, Pool, digest, read},
    still,
    store::{Record, now, run_dir, save, wait, went_by},
    teammates, transport,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sources::said;
use std::{
    cmp::Reverse,
    collections::BTreeSet,
    fmt::Write as _,
    fs::{self, File},
    io::{self, IsTerminal, Write as _},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Set for every worker and all it starts. An agent must not answer for a person.
pub(crate) const WORKER: &str = "SPOOL_WORKER";

/// Refuses what only a person decides to a program that an agent started.
pub(crate) fn by_a_person(what: &str) -> Result<()> {
    ensure!(
        std::env::var_os(WORKER).is_none(),
        "an agent cannot {what} for a person"
    );
    Ok(())
}
/// How an agent starts a question in an answer that has other text too.
/// `adapters/worker.py` and `adapters/team_mcp.py` tell agents about it.
pub(crate) const MARK: &str = "Ask the operator:";
/// How a note begins that brings an answer.
pub(crate) const ASKED: &str = "An agent asked: ";
/// A question and its answer have to fit into one note.
const MAX_QUESTION: usize = 800;
const MAX_ANSWER: usize = 1000;
const MAX_CHOICES: usize = 4;
const MAX_CHOICE: usize = 80;
/// How many questions of one asker can wait.
const MAX_OPEN: usize = 3;
pub(crate) const WEEK: u64 = 7 * 24 * 3600;
/// How long Spool waits before it gives the same answer by itself once more.
const PAUSES: [u64; 3] = [0, 600, 3600];
const HOUR: u64 = 3600;
/// A sign-in can take a person some minutes. What broke off meanwhile shows its
/// answers again after that.
const PATIENCE: u64 = 900;
/// How long the list says that something worked.
const NEWS: u64 = 300;

const SIGN_IN: &str = "signin";
/// Before what the system or a program said of an error.
const BROKE: &str = " What broke: ";
/// Before the place of a mission, which ends what is said of it.
const MISSION: &str = " Its mission is ";
const CODE: &str = "Asking for a code…";
const HELD: &str = "held";
const FAILED: &str = "failed";
const REVIEW: &str = "review";
const QUESTION: &str = "question";
const DECISION: &str = "decision";
/// Tries of the leader to answer what agents ask, while a shift runs all-in.
const CLOSED: &str = "closed";
const SCRIPT: &str = "script";
const PAGE: &str = "page";
const MESSAGE: &str = "message";
const FAILING: &str = "failing";
const STEP: &str = "step";
const MATE: &str = "mate";
const STILL: &str = "still";
/// What somebody else wrote is in these. Nobody rewords that.
const QUOTES: [&str; 9] = [
    QUESTION,
    DECISION,
    MESSAGE,
    STEP,
    MATE,
    "request",
    "passing",
    "stranger",
    "maintainer",
];
/// Nothing begins or lands before a person takes care of one of these.
const STOPS: [&str; 6] = ["red", "loop", "disk", "moved", "paused", "start"];
/// Before when the leader spoke first.
const TURNS: &str = "spoke-";
/// The kinds that a person can leave to Spool, and what it does then. With all-in
/// that is how it begins, but not for `PAGE`: that uses the browser of a person, so
/// they say so first. Nothing that signs in, spends, sends, cancels or permits
/// something is in here.
const SAFE: [(&str, &str); 8] = [
    (HELD, "Try a job that broke off again, up to three times."),
    (
        QUESTION,
        "Let the leader answer questions of agents, or tell them to decide themselves.",
    ),
    (
        STILL,
        "Let the leader act when something stands still, at most three times an hour.",
    ),
    (FAILED, "Let failed jobs go."),
    (REVIEW, "Let changes go that came back as you asked."),
    (CLOSED, "Let closed pull requests go."),
    (SCRIPT, "Keep the scripts that you changed."),
    (
        PAGE,
        "Read Duet's credit on Claude's usage page, once an hour, behind your other windows.",
    ),
];

#[derive(clap::Args)]
pub struct Options {
    #[command(subcommand)]
    action: Option<Action>,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Give an answer: its number, its name or words of your own.
    ///
    /// Without ANSWER, read {"text":"…"} from stdin to keep it out of the process list.
    Answer {
        /// What it is for. Several that get the same answer are comma-separated.
        id: String,
        answer: Option<String>,
    },
    /// See what Spool answers by itself, or leave one kind to it.
    Always {
        /// One of the kinds in the list.
        kind: Option<String>,
        /// Ask a person again.
        #[arg(long, requires = "kind")]
        off: bool,
    },
    /// See or choose when you are told that something waits.
    Tell(tell::Choice),
}

#[derive(clap::Args)]
pub struct Asked {
    /// What you need, and what you would do yourself.
    ///
    /// Without TEXT, read {"text":"…"} from stdin to keep it out of the process list.
    text: Option<String>,
    /// An answer to choose from. Repeat for up to four.
    #[arg(long)]
    choice: Vec<String>,
    /// Who asks.
    #[arg(long, default_value = "agent")]
    from: String,
}

/// One thing that only a person can do or decide.
#[derive(Serialize)]
pub(crate) struct Entry {
    /// The same for as long as this waits.
    id: String,
    kind: &'static str,
    ask: String,
    why: String,
    /// Who asks, unless it is Spool.
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    job: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<String>,
    waiting: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    since: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    due: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    doing: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
    answers: Vec<Answer>,
    /// Where words are an answer, too.
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<Field>,
    #[serde(skip_serializing_if = "str::is_empty")]
    best: &'static str,
    nothing: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    all: Option<Value>,
    /// Its row in the table of words, for a kind that has several.
    #[serde(skip)]
    case: &'static str,
    /// What it is about, unless that is a job.
    #[serde(skip)]
    about: Option<String>,
    /// How many tokens the last tries took.
    #[serde(skip)]
    cost: Option<u64>,
    /// What broke, as whoever ran it said.
    #[serde(skip)]
    cause: Option<String>,
}

#[derive(Clone, Serialize)]
struct Answer {
    /// What to type instead of its number.
    id: String,
    label: String,
    /// What follows from it.
    then: String,
    /// The command for it. Without one there is nothing to do.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    run: Vec<String>,
    /// The words that stand for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    says: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    doing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    done: Option<String>,
    /// Where a person does this, a page of the app or on the web. Spool cannot.
    #[serde(skip_serializing_if = "Option::is_none")]
    open: Option<String>,
    /// Whether it needs nobody at the computer.
    away: bool,
}

#[derive(Clone, Serialize)]
struct Field {
    label: &'static str,
    #[serde(skip_serializing_if = "str::is_empty")]
    then: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    run: Vec<String>,
}

fn words(run: &[&str]) -> Vec<String> {
    run.iter().map(|word| (*word).into()).collect()
}

impl Answer {
    fn new(id: &str, label: &str, run: &[&str]) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            then: String::new(),
            run: words(run),
            says: None,
            doing: None,
            done: None,
            open: None,
            away: true,
        }
    }

    /// Only somebody at this computer can do or know that.
    fn here(self) -> Self {
        Self {
            away: false,
            ..self
        }
    }

    /// What to say while it goes on, and once it helped.
    fn slow(self, doing: &str, done: impl Into<String>) -> Self {
        Self {
            doing: Some(doing.into()),
            done: Some(done.into()),
            ..self
        }
    }

    /// A person looks at it there, or with this command.
    fn open(label: &str, place: &str, run: &[&str]) -> Self {
        Self {
            open: Some(place.into()),
            away: place.starts_with("https://"),
            ..Self::new("open", label, run)
        }
    }

    /// Nothing to do. The entry just goes.
    fn go(label: &str) -> Self {
        Self::new("go", label, &[])
    }

    /// The same from a phone. A window would open where nobody is, so a tool that can
    /// shows a code there.
    fn afar(&self) -> Self {
        let mut answer = self.clone();
        if self.id == SIGN_IN {
            answer.run.push("--code".into());
            answer.doing = Some(CODE.into());
        }
        answer
    }

    fn goes(&self) -> bool {
        self.run.is_empty() && self.says.is_none()
    }

    /// What an agent hears when nobody wants to be asked.
    fn yourself(field: &Field) -> Self {
        Self {
            run: field.run.clone(),
            says: Some(
                "Decide this yourself, within what you may already do, and say how you decided."
                    .into(),
            ),
            ..Self::new("yourself", "You decide", &[])
        }
    }
}

impl Entry {
    fn new(kind: &'static str, key: &str, ask: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            id: format!("{kind}-{key}"),
            kind,
            ask: ask.into(),
            why: why.into(),
            from: None,
            job: None,
            account: None,
            key: None,
            provider: None,
            host: None,
            waiting: 0,
            since: None,
            due: None,
            doing: None,
            failed: None,
            answers: vec![],
            text: None,
            best: "",
            nothing: "",
            all: None,
            case: kind,
            about: None,
            cost: None,
            cause: None,
        }
    }

    /// Say it in the words of the table: about this one, or about so many like it.
    fn say(&self, many: Option<usize>, cost: Option<u64>) -> (String, String, Vec<[String; 3]>) {
        let words = words::of(self.case);
        let one = self.about.clone();
        let one = one.or_else(|| self.job.as_deref().map(words::work));
        let work = match many {
            Some(n) => format!("{n} {}", words.several),
            None => one.unwrap_or_default(),
        };
        let (it, is) = if many.is_some() {
            ("them", "are")
        } else {
            ("it", "is")
        };
        let cost = cost.map_or(String::new(), |n| {
            format!(" The last tries took {} tokens.", show::tokens(n))
        });
        // Each of several broke in its own way.
        let cause = self.cause.as_ref().filter(|_| many.is_none());
        let cause = cause.map_or(String::new(), |said| {
            let end = if said.ends_with(['.', '…', '!', '?']) {
                ""
            } else {
                "."
            };
            format!("{BROKE}{said}{end}")
        });
        let with = [
            ("work", &*work),
            ("it", it),
            ("is", is),
            ("cost", &*cost),
            ("cause", &*cause),
        ];
        let or = |text: &str, own: &str| match text {
            "" => own.to_owned(),
            text => words::fill(text, &with),
        };
        let answer = |answer: &Answer| match words.way(&answer.id) {
            Some(way) => [
                or(way.label, &answer.label),
                or(way.then, ""),
                or(way.done, answer.done.as_deref().unwrap_or_default()),
            ],
            None => [answer.label.clone(), String::new(), String::new()],
        };
        // Words of a person are the last of them.
        let own = self
            .text
            .as_ref()
            .map(|text| Answer::new("text", text.label, &[]));
        (
            or(words.ask, &self.ask),
            or(words.why, &self.why),
            self.answers.iter().chain(&own).map(answer).collect(),
        )
    }

    /// What to say after this answer. Nothing after one in words means the last.
    fn after(&self, picked: Option<&Answer>, many: Option<usize>) -> Option<String> {
        let (_, _, mut said) = self.say(many, None);
        let at = picked.and_then(|a| self.answers.iter().position(|b| b.id == a.id));
        let [_, _, done] = said.swap_remove(at.unwrap_or(said.len() - 1));
        (!done.is_empty()).then_some(done)
    }

    fn dress(mut self) -> Self {
        let words = words::of(self.case);
        let (ask, why, answers) = self.say(None, self.cost);
        (self.ask, self.why) = (ask, why);
        for (answer, [label, then, _]) in self.answers.iter_mut().zip(answers) {
            (answer.label, answer.then) = (label, then);
        }
        if let (Some(text), Some(way)) = (&mut self.text, words.way("text")) {
            text.then = way.then;
            if !way.label.is_empty() {
                text.label = way.label;
            }
        }
        (self.best, self.nothing) = (words.best, words.nothing);
        self
    }

    fn order(&self, now: u64) -> impl Ord + use<> {
        let due = self.due.unwrap_or(u64::MAX);
        let calm = due > now + HOUR;
        // Of what is kept going, jobs wait only for the queue.
        let stops = STOPS.contains(&self.kind) || self.kind == FAILING && self.waiting > 0;
        (
            calm,
            !stops,
            Reverse(self.waiting),
            due,
            self.since.unwrap_or(u64::MAX),
        )
    }

    /// An answer by its name, what it says, or its number.
    fn answer(&self, said: &str) -> Option<&Answer> {
        let said = said.trim().to_lowercase();
        let named = |a: &&Answer| a.id == said || a.label.to_lowercase() == said;
        let number = said.parse().ok().and_then(|n: usize| n.checked_sub(1));
        let place = number.filter(|_| !self.counts());
        let named = self.answers.iter().find(named);
        named.or_else(|| self.answers.get(place?))
    }

    fn counts(&self) -> bool {
        let labels = self.answers.iter().map(|a| &*a.label);
        self.text.is_some() && counts(&self.ask, labels)
    }

    /// What a person can type, in the words of the list.
    fn choices(&self) -> String {
        let answers = self.answers.iter().zip(1..);
        let mut ways: Vec<_> = answers
            .map(|(a, n)| match self.counts() {
                true => format!("\"{}\"", a.label),
                false => format!("{n} ({})", a.label),
            })
            .collect();
        if self.text.is_some() {
            ways.push("your own words in quotes".into());
        }
        format!("choose an answer: {}", ways.join(", "))
    }

    /// What Spool answers where it may.
    fn own(&self) -> Option<&Answer> {
        match self.kind {
            // No choice of an agent is taken for it. The last answer leaves it to the
            // agent, or lets it go when its job has ended.
            QUESTION => self.answers.last(),
            // To try it again costs something, and that can go on without end.
            FAILED | REVIEW | CLOSED => self.answer("go"),
            _ => self.answers.iter().find(|a| a.open.is_none()),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Question {
    /// A worker, a teammate or any other name.
    pub(crate) from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) job: Option<String>,
    /// The persistent agent that waits for the answer, by its name in the pool. It gets
    /// it in Messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mate: Option<String>,
    /// Where it asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
    /// Its job does nothing before the answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) waits: bool,
    text: String,
    choices: Vec<String>,
    at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<(u64, String)>,
    /// Whether it was asked after reading what others wrote.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) quoted: bool,
    /// Undo asked a person. All-in neither hides this nor answers it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) person: bool,
    /// The leader passed this on, in its own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) passed: Option<Passed>,
}

/// What the leader asks a person, never the raw text of the agent.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Passed {
    pub ask: String,
    pub why: String,
    pub choices: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Doing,
    Done,
    Failed,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Book {
    questions: Map<Question>,
    /// The kinds that Spool answers by itself.
    always: BTreeSet<String>,
    /// Whether the last shift was all-in. Then Spool answers all that it safely can.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    all_in: bool,
    /// The kinds that a person wants to be asked about even so.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    never: BTreeSet<String>,
    /// What a person let go, and when.
    gone: Map<u64>,
    /// How often Spool gave an answer by itself, and when it last did.
    tries: Map<(usize, u64)>,
    /// How the last answer goes or went, what to say about it, and since when.
    runs: Map<(State, String, u64)>,
    /// How one press can be taken back. Older versions never wrote this.
    #[serde(skip_serializing_if = "Map::is_empty")]
    undo: Map<Taken>,
    tell: tell::Tell,
}

/// What one press did, so that Undo can take all of it back.
#[derive(Clone, Serialize, Deserialize)]
struct Taken {
    /// Every ID that the press answered.
    ids: Vec<String>,
    how: Back,
    at: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    undone: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Back {
    /// Take these IDs out of `gone`.
    Gone,
    /// Pause the queue again.
    Pause,
    /// Turn these agents on again.
    On(Vec<String>),
    /// Put a cancelled job back, while it can return.
    Retry(String),
    /// Cancel a new job, until an agent has it.
    Cancel(String),
}

impl Book {
    fn load(state: &Path) -> Result<Self> {
        let path = state.join("inbox.json");
        let mut book: Self = if path.try_exists()? {
            read(&path)?
        } else {
            Self::default()
        };
        // A crash can come after its job has the answer and before it is in here.
        for (id, question) in &mut book.questions {
            if question.answer.is_none() {
                question.answer = question.noted(state, id);
            }
        }
        Ok(book)
    }

    fn edit<T>(state: &Path, change: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        fs::create_dir_all(state)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(state.join("inbox.lock"))?;
        lock.lock()?;
        let mut book = Self::load(state)?;
        let done = change(&mut book)?;
        let at = now();
        book.questions.retain(|_, q| match q.answer {
            Some((answered, _)) => at < answered + WEEK,
            None => at < q.at + 4 * WEEK || q.holds(state),
        });
        book.gone.retain(|_, went| at < *went + 52 * WEEK);
        book.tries.retain(|_, (_, last)| at < *last + WEEK);
        book.runs.retain(|_, (_, _, last)| at < *last + WEEK);
        book.undo.retain(|_, taken| at < taken.at + WEEK);
        save(&state.join("inbox.json"), &book)?;
        Ok(done)
    }

    fn tried(&self, id: &str) -> (usize, u64) {
        self.tries.get(id).copied().unwrap_or_default()
    }

    /// What goes on for it right now, and since when.
    fn doing(&self, id: &str) -> Option<(&str, u64)> {
        match self.runs.get(id) {
            Some((State::Doing, says, at)) if now() < at + PATIENCE => Some((says, *at)),
            _ => None,
        }
    }

    /// Whether this question has just this answer already. One that has another is settled.
    fn settled(&self, id: &str, text: Option<&str>) -> Result<bool> {
        let answer = self.questions.get(id).and_then(|q| q.answer.as_ref());
        let same = match answer {
            Some((_, given)) => text == Some(given),
            None if self.gone.contains_key(id) => text.is_none(),
            None => return Ok(false),
        };
        ensure!(same, SETTLED);
        Ok(true)
    }

    /// The name of this answer, if it is the one that this got already.
    fn given(&self, id: &str, said: &Said) -> Option<String> {
        let Some(question) = self.questions.get(id) else {
            let go = matches!(said, Said::Answer(name) if name == "go");
            return (go && self.gone.contains_key(id)).then(|| "go".into());
        };
        let (Said::Answer(own) | Said::Words(own)) = said;
        let own = || (own.trim().into(), own.trim().into());
        let (sent, text) = question.means(said).unwrap_or_else(own);
        self.settled(id, Some(&text)).ok()?.then_some(sent)
    }

    /// Whether Spool answers this kind by itself.
    fn owns(&self, kind: &str) -> bool {
        let safe = || kind != PAGE && SAFE.iter().any(|(safe, _)| *safe == kind);
        self.always.contains(kind) || self.all_in && !self.never.contains(kind) && safe()
    }

    /// Whether Spool still takes care of it without a person.
    fn covers(&self, entry: &Entry) -> bool {
        if entry.kind == QUESTION {
            // With all-in the leader answers, but it hears of no message to the operator.
            let asked = self.questions.get(&entry.id);
            if asked.map_or(self.all_in, |q| q.person) {
                return false;
            }
        }
        self.owns(entry.kind) && self.tried(&entry.id).0 < PAUSES.len()
    }

    fn kinds(&self, pool: &Pool) -> Vec<Value> {
        let row = |(kind, says)| json!({"kind":kind,"says":says,"on":self.owns(kind)});
        // The leader acts only in an all-in shift.
        let has = |(kind, _): &(&str, _)| match *kind {
            PAGE => sources::has_page(pool),
            STILL => self.all_in,
            _ => true,
        };
        SAFE.into_iter().filter(has).map(row).collect()
    }
}

fn tried_itself() -> String {
    format!(" Spool tried {} times by itself.", PAUSES.len())
}

/// What a person let go.
pub(crate) fn gone(state: &Path) -> BTreeSet<String> {
    let book = Book::load(state).unwrap_or_default();
    book.gone.into_keys().collect()
}

/// What waits for a person, as a part of the status.
pub(crate) fn list(pool: &Pool, state: &Path, data: &Value) -> Value {
    // A damaged file must not hide the status.
    let book = Book::load(state).unwrap_or_default();
    let mut entries = sources::all(pool, state, &book, data);
    entries.retain(|e| !book.covers(e) && !book.gone.contains_key(&e.id));
    for entry in &mut entries {
        // A question to the person gets there at once.
        if book.owns(entry.kind) && book.tried(&entry.id).0 >= PAUSES.len() {
            entry.why += &tried_itself();
        }
        let doing = book.doing(&entry.id);
        entry.doing = doing.map(|(says, since)| json!({"says":says,"since":since}));
        // The same can come back later. What failed before it began says nothing.
        if let Some((State::Failed, why, at)) = book.runs.get(&entry.id)
            && entry.since.is_none_or(|since| since <= *at)
        {
            entry.failed = Some(why.clone());
        }
    }
    for entry in entries.iter_mut().filter(|e| e.kind == FAILED) {
        let run = entry.job.as_deref().map(|job| format!("q-{job}"));
        entry.cost = run.and_then(|run| took(state, &run));
        let (_, _, answers) = entry.say(None, entry.cost);
        for (answer, [_, then, _]) in entry.answers.iter_mut().zip(answers) {
            answer.then = then;
        }
    }
    let at = now();
    entries.sort_by_key(|e| e.order(at));
    // One answer can be for all of a kind. Then there is one question about them.
    let mut like = Map::<Vec<usize>>::new();
    for (n, entry) in entries.iter().enumerate() {
        if !words::of(entry.case).several.is_empty() {
            let ways: Vec<_> = entry.answers.iter().map(|a| &*a.id).collect();
            let key = format!("{} {}", entry.case, ways.join(" "));
            like.entry(key).or_default().push(n);
        }
    }
    for these in like.into_values().filter(|these| these.len() > 1) {
        let costs = these.iter().filter_map(|n| entries[*n].cost);
        let cost = costs.reduce(u64::saturating_add);
        let (ask, why, answers) = entries[these[0]].say(Some(these.len()), cost);
        let answer = |[label, then, _]: &[String; 3]| json!({"label":label,"then":then});
        let own = entries[these[0]].answers.len();
        let answers: Vec<_> = answers.iter().take(own).map(answer).collect();
        let all = json!({"ask":ask,"why":why,"answers":answers});
        for n in these {
            entries[n].all = Some(all.clone());
        }
    }
    let fresh = |(state, _, last): &(State, String, u64)| *state == State::Done && at < last + NEWS;
    let done = book.runs.iter().filter(|(_, run)| fresh(run));
    let mut done: Vec<_> = done.map(|(id, (_, says, at))| (at, says, id)).collect();
    // Whoever answers ten questions in a row does not need ten lines about it.
    done.sort_by_key(|(at, ..)| Reverse(**at));
    let mut told = BTreeSet::new();
    let done = done.into_iter().filter_map(|(at, says, id)| {
        let mut row = json!({"id":id,"says":says,"at":at});
        let undo = can_undo(state, &book, id);
        if undo {
            row["undo"] = json!(true);
        }
        (told.insert(says) || undo).then_some(row)
    });
    let done = done.take(3);
    let done: Vec<_> = done.collect();
    let entries: Vec<_> = entries.iter().map(|entry| json!(entry)).collect();
    let tell = book.tell.report(&entries);
    let decided = decided(state);
    json!({"entries":entries,"done":done,"always":book.kinds(pool),"tell":tell,"decided":decided})
}

/// What the leader decided, from the steps it took. Home reads this list alone.
fn decided(state: &Path) -> Vec<Value> {
    crate::lead::acts::answered(state)
}

/// How many tokens the calls of a run took, as far as its agents said it.
fn took(state: &Path, run: &str) -> Option<u64> {
    let dir = run_dir(state, run).ok()?;
    let record: Record = read(&dir.join("record.json")).ok()?;
    let (calls, _) = activity::calls(&record, &dir, false);
    let tokens = calls.iter().filter_map(|call| call.bill.tokens);
    tokens.reduce(u64::saturating_add).filter(|n| *n > 0)
}

fn everything(pool: &Pool, state: &Path) -> Result<(Book, Vec<Entry>)> {
    let data = overview::run(pool, state, overview::Options::waiting())?;
    let book = Book::load(state)?;
    let entries = sources::all(pool, state, &book, &data);
    Ok((book, entries))
}

/// Whether a number can be the answer itself. Then it does not stand for the place of one.
fn counts<'a>(ask: &str, mut labels: impl Iterator<Item = &'a str>) -> bool {
    const HOW: [&str; 6] = [
        "how many",
        "how much",
        "how often",
        "how long",
        "what number",
        "which number",
    ];
    let ask = ask.to_lowercase();
    HOW.iter().any(|how| ask.contains(how)) || labels.any(|label| label.parse::<f64>().is_ok())
}

const SETTLED: &str = "this is settled already";
/// The names of the answers can change while somebody looks at them.
const CHANGED: &str = "this has changed since, so nothing was done. Look at it again";

/// The name of an answer, or a person's own words.
pub(crate) enum Said {
    Answer(String),
    Words(String),
}

/// Give one answer to these entries. Somebody away from the computer can give
/// only what needs nobody there.
pub(crate) fn answer(
    (pool, state, path): (&Pool, &Path, &Path),
    ids: &str,
    said: &Said,
    away: bool,
) -> Result<Value> {
    // Read behind the lock, so that whoever comes second sees what became of the first answer.
    let mut turn = Some(one_turn(state)?);
    if matches!(said, Said::Answer(name) if name.eq_ignore_ascii_case("undo")) {
        return undo((pool, state, path), ids);
    }
    let (book, mut wanted) = everything(pool, state)?;
    let ids: Vec<_> = ids.split(',').map(str::trim).collect();
    let other = |id: &&&str| wanted.iter().any(|e| crate::requests::reworded(id, &e.id));
    let other = ids.iter().find(other).copied();
    wanted.retain(|e| ids.contains(&e.id.as_str()) && !book.gone.contains_key(&e.id));
    // One of several can be settled another way meanwhile.
    if wanted.is_empty() {
        // The same button a second time is no other answer.
        let given = ids.iter().map(|id| book.given(id, said));
        if let Some(sent) = given.collect::<Option<Vec<_>>>() {
            let says = match book.runs.get(ids[0]) {
                Some((State::Done, says, _)) if ids.len() == 1 => Some(says),
                _ => None,
            };
            return Ok(json!({"version":1,"answered":ids,"sent":sent.first(),"says":says}));
        }
        let known = |id: &&str| {
            book.gone.contains_key(*id)
                || book.runs.contains_key(*id)
                || book.questions.contains_key(*id)
        };
        if let Some(id) = other {
            bail!("{id} has other words by now. `spool inbox` shows it with those");
        }
        ensure!(!away && !ids.iter().any(known), SETTLED);
        bail!(
            "nothing waits as {}. `spool inbox` shows what does",
            ids.join(", ")
        );
    }
    if matches!(said, Said::Words(text) if text.trim().is_empty()) {
        bail!("{}", wanted[0].choices());
    }
    let (mut done, mut failed, mut sent) = (vec![], vec![], None);
    for entry in &wanted {
        let asked = book.questions.get(&entry.id);
        let given = pick(entry, asked, said, away)
            .and_then(|picked| give((pool, state, path), entry, picked, said, away, &mut turn));
        match given {
            Ok(answer) => {
                done.push(&entry.id);
                sent = Some(answer);
            }
            Err(why) => failed.push(why),
        }
    }
    // One press is one line and one Undo, even when it answered several.
    if let [first, _, ..] = done[..] {
        let ids: Vec<_> = done.iter().map(|id| (*id).clone()).collect();
        let entry = wanted.iter().find(|e| e.id == *first);
        let entry = entry.filter(|e| !words::of(e.case).several.is_empty());
        let says = match said {
            Said::Answer(name) => entry.and_then(|e| e.after(e.answer(name), Some(ids.len()))),
            Said::Words(_) => None,
        };
        Book::edit(state, |book| {
            for id in &ids {
                if let Some(taken) = book.undo.get_mut(id) {
                    taken.ids = ids.clone();
                }
            }
            if let Some(says) = says {
                book.runs.retain(|id, _| !ids.contains(id));
                book.runs.insert(first.clone(), (State::Done, says, now()));
            }
            Ok(())
        })?;
    }
    let all = wanted.len();
    match (failed.len(), failed.pop()) {
        (_, None) => {
            let (sent, says) = sent.unzip();
            let says = says.flatten().filter(|_| all == 1);
            Ok(json!({"version":1,"answered":done,"sent":sent,"says":says}))
        }
        (1, Some(why)) if all == 1 => Err(why),
        (some, Some(why)) => bail!("{some} of {all} did not work: {why}"),
    }
}

/// The answer that a name stands for. Those of a question are others once its job has ended,
/// so one that is gone goes by its label. Only in a terminal can it be a person's own words.
fn pick(
    entry: &Entry,
    asked: Option<&Question>,
    said: &Said,
    away: bool,
) -> Result<Option<Answer>> {
    let Said::Answer(name) = said else {
        return Ok(None);
    };
    let before = asked.and_then(|q| q.means(said));
    let same = |label: &str| entry.answers.iter().find(|a| a.label == label);
    let found = entry.answer(name);
    let found = found.or_else(|| same(&before.as_ref()?.0));
    ensure!(found.is_some() || before.is_none() && !away, CHANGED);
    Ok(found.map(|answer| if away { answer.afar() } else { answer.clone() }))
}

/// Give one entry its answer, and say which one that was and what comes of it.
fn give(
    (pool, state, path): (&Pool, &Path, &Path),
    entry: &Entry,
    picked: Option<Answer>,
    said: &Said,
    away: bool,
    turn: &mut Option<File>,
) -> Result<(String, Option<String>)> {
    let picked = picked.as_ref();
    let (Said::Answer(text) | Said::Words(text)) = said;
    let (run, text) = match (picked, &entry.text) {
        (
            Some(Answer {
                open: Some(_), run, ..
            }),
            _,
        ) if !away && !run.is_empty() => {
            bail!("only you can do this, with `spool {}`", run.join(" "))
        }
        (Some(Answer { open: Some(_), .. }), _) => {
            bail!("only you can do this. `spool inbox` says where")
        }
        (Some(answer), _) => {
            ensure!(answer.away || !away, "do this on your computer");
            (&answer.run, answer.says.as_deref())
        }
        (None, Some(field)) => (&field.run, Some(text.trim())),
        (None, None) => bail!("{}", entry.choices()),
    };
    let id = &entry.id;
    let left = |entries: &[Entry]| entries.iter().any(|e| e.id == *id);
    if turn.is_none() {
        // The one before took long, and others had their turn.
        *turn = Some(one_turn(state)?);
        ensure!(left(&everything(pool, state)?.1), SETTLED);
    }
    Book::edit(state, |book| {
        ensure!(book.doing(id).is_none(), "somebody does this already");
        if let Some(doing) = picked.and_then(|a| a.doing.clone()) {
            book.runs.insert(id.clone(), (State::Doing, doing, now()));
        }
        Ok(())
    })?;
    let slow = picked.is_some_and(|a| a.doing.is_some());
    if slow {
        // That can take minutes. Nobody else can begin it meanwhile, and all others go on.
        drop(turn.take());
    }
    let back = back_of(picked, run);
    let result = act(state, path, entry, run, text).and_then(|()| {
        let helped = !slow || !left(&everything(pool, state)?.1);
        ensure!(helped, "it still does not work");
        Ok(())
    });
    let says = entry.after(picked, None);
    Book::edit(state, |book| {
        let said = match &result {
            Ok(()) => says.clone().map(|done| (State::Done, done, now())),
            Err(why) => Some((State::Failed, why.to_string(), now())),
        };
        book.runs.remove(id);
        book.runs.extend(said.map(|said| (id.clone(), said)));
        if result.is_ok() {
            book.tries.remove(id);
            if let Some(how) = back {
                book.undo.insert(
                    id.clone(),
                    Taken {
                        ids: vec![id.clone()],
                        how,
                        at: now(),
                        undone: false,
                    },
                );
            } else {
                book.undo.remove(id);
            }
        }
        Ok(())
    })?;
    let (Said::Answer(own) | Said::Words(own)) = said;
    let sent = picked.map_or(own.trim(), |answer| &answer.label);
    result.map(|()| (sent.to_owned(), says))
}

/// How this command can be taken back, if it can.
fn back_of(picked: Option<&Answer>, run: &[String]) -> Option<Back> {
    match run {
        // A choice or words of a person can also have no command. Only letting go does.
        [] if picked.is_some_and(Answer::goes) => Some(Back::Gone),
        [queue, resume] if queue == "queue" && resume == "resume" => Some(Back::Pause),
        [pool, off, ids] if pool == "pool" && off == "--off" => {
            Some(Back::On(ids.split(',').map(str::to_owned).collect()))
        }
        [queue, cancel, id] if queue == "queue" && cancel == "cancel" => {
            Some(Back::Retry(id.clone()))
        }
        [queue, revise, _, flag, id]
            if queue == "queue" && revise == "revise" && flag == "--id" =>
        {
            Some(Back::Cancel(id.clone()))
        }
        _ => None,
    }
}

fn can_undo(state: &Path, book: &Book, id: &str) -> bool {
    whole(state, book, id).is_ok()
}

/// Whether a person said that GitHub is enough where Messages cannot be read.
pub(crate) fn enough(state: &Path) -> bool {
    Book::load(state).is_ok_and(|book| book.gone.contains_key("mate-answers"))
}

/// All that one press answered, if each of it can still come back.
fn whole<'a>(state: &Path, book: &'a Book, id: &str) -> Result<Vec<(&'a String, &'a Taken)>> {
    let none = || format!("{id} cannot be undone");
    let taken = book.undo.get(id).with_context(none)?;
    let each = |id: &'a String| {
        let taken = book.undo.get(id).with_context(none)?;
        still(state, taken).map(|()| (id, taken))
    };
    taken.ids.iter().map(each).collect()
}

fn still(state: &Path, taken: &Taken) -> Result<()> {
    ensure!(!taken.undone, "this is undone already");
    ensure!(now() < taken.at + NEWS, "this can no longer be undone");
    match &taken.how {
        Back::Gone => {
            let book = Book::load(state)?;
            ensure!(
                taken.ids.iter().any(|id| book.gone.contains_key(id)),
                SETTLED
            );
        }
        Back::Pause | Back::On(_) => {}
        Back::Retry(id) => ensure!(
            queue::can_return(state, id),
            "this job cannot go back in line"
        ),
        Back::Cancel(id) => ensure!(
            queue::can_return(state, id),
            "an agent has this job already"
        ),
    }
    Ok(())
}

/// Take back all that one press answered.
fn undo((_, state, path): (&Pool, &Path, &Path), ids: &str) -> Result<Value> {
    let id = ids.split(',').map(str::trim).find(|id| !id.is_empty());
    let id = id.context("this cannot be undone")?;
    let book = Book::load(state)?;
    let all = whole(state, &book, id)?;
    for (id, taken) in &all {
        match &taken.how {
            Back::Gone => {}
            Back::Pause => spool(path, &words(&["queue", "pause"]), None)?,
            Back::On(agents) => {
                let run = ["pool".into(), "--on".into(), agents.join(",")];
                spool(path, &run, None)?;
            }
            Back::Retry(job) => spool(path, &words(&["queue", "retry", job]), None)?,
            Back::Cancel(job) => spool(path, &words(&["queue", "cancel", job]), None)?,
        }
        Book::edit(state, |book| {
            book.gone.remove(*id);
            book.runs.remove(*id);
            if let Some(row) = book.undo.get_mut(*id) {
                row.undone = true;
            }
            Ok(())
        })?;
    }
    let ids: Vec<_> = all.iter().map(|(id, _)| id).collect();
    Ok(json!({"version":1,"undone":ids}))
}

/// Say more about what goes on for this, for example what a person has to do now.
pub(crate) fn says(state: &Path, id: &str, what: &str) -> Result<()> {
    Book::edit(state, |book| {
        // One that ends soon has its end behind that.
        let end = |rest: &str| rest.chars().all(|c| c == '-' || c.is_ascii_digit());
        for (key, (doing, says, _)) in &mut book.runs {
            let same = key.strip_prefix(id).is_some_and(end);
            if same && *doing == State::Doing {
                *says = what.into();
            }
        }
        Ok(())
    })
}

/// Somebody else can answer the same at this moment. Whoever comes second waits here, and
/// then sees that it is settled.
fn one_turn(state: &Path) -> Result<File> {
    fs::create_dir_all(state)?;
    wait(&state.join("turns.lock"))
}

/// The same for a question, which the leader can answer too. What another answer starts can
/// do that while the turn lasts, so this is a lock of its own.
fn one_answer(state: &Path) -> Result<File> {
    wait(&state.join("answers.lock"))
}

/// How a note begins that brings the answer to this.
fn opening(ask: &str) -> String {
    format!("{ASKED}{ask}\nThe operator answers: ")
}

/// Do what an answer says. Its command gets the words on stdin.
fn act(state: &Path, path: &Path, entry: &Entry, run: &[String], text: Option<&str>) -> Result<()> {
    let question = entry.kind == QUESTION || entry.kind == DECISION;
    if let Some(text) = text {
        ensure!(!text.is_empty(), "an answer needs some text");
        ensure!(
            !question || text.len() <= MAX_ANSWER,
            "an answer can have {MAX_ANSWER} bytes, this one has {}",
            text.len()
        );
    }
    let _one = question.then(|| one_answer(state)).transpose()?;
    if question && Book::load(state)?.settled(&entry.id, text)? {
        return Ok(());
    }
    if !run.is_empty() {
        let asked = Book::load(state)?.questions.remove(&entry.id);
        let mate = asked.filter(|q| q.mate.is_some());
        let text = text.map(|text| match (&mate, question && entry.job.is_some()) {
            (Some(asked), _) => asked.told(text),
            // Every call starts without memory, so the answer brings the question.
            (_, true) => opening(&entry.ask) + text,
            _ => text.into(),
        });
        spool(path, run, text)?;
    }
    Book::edit(state, |book| {
        match (book.questions.get_mut(&entry.id), text) {
            (Some(question), Some(text)) => question.answer = Some((now(), text.into())),
            _ if run.is_empty() => drop(book.gone.insert(entry.id.clone(), now())),
            _ => {}
        }
        Ok(())
    })
}

/// This program again, just as a person would start it.
pub(crate) fn spool(path: &Path, run: &[String], text: Option<String>) -> Result<()> {
    let mut command = Command::new(crate::upkeep::spool()?);
    command
        .current_dir(path.parent().context("pool folder")?)
        .arg("--pool")
        .arg(path)
        .args(run)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = transport::spawn(&mut command)?;
    if let (Some(mut stdin), Some(text)) = (child.stdin.take(), text) {
        // One that stops before it reads says why below.
        let _ = stdin.write_all(json!({"text":text}).to_string().as_bytes());
    }
    let out = child.wait_with_output()?;
    if out.status.success() {
        return Ok(());
    }
    let said: Value = serde_json::from_slice(&out.stderr).unwrap_or_default();
    bail!("{}", said["error"].as_str().unwrap_or("this did not work"))
}

/// Give the answers that a person left to Spool. A shift does this again and
/// again, so a factory goes on without anybody.
pub(crate) fn by_itself(pool: &Pool, state: &Path, path: &Path) -> Result<()> {
    let book = Book::load(state)?;
    let of = |job, answered| {
        let mut all = book.questions.values();
        all.any(|q| q.job.as_ref() == Some(job) && q.answer.is_some() == answered)
    };
    let waited = book.questions.values().filter(|q| q.waits);
    let waited: BTreeSet<_> = waited.filter_map(|q| q.job.as_ref()).collect();
    for job in waited
        .into_iter()
        .filter(|job| of(job, true) && !of(job, false))
    {
        let _ = queue::answered(state, job);
    }
    if !book.all_in && book.always.is_empty() {
        return Ok(());
    }
    if book.all_in && book.owns(QUESTION) {
        answer_asks(pool, state, path)?;
    }
    let (book, entries) = everything(pool, state)?;
    for entry in entries.iter().filter(|e| book.covers(e)) {
        // With all-in the leader answers questions. The rest still go as before.
        if entry.kind == QUESTION && book.all_in {
            continue;
        }
        let Some(answer) = entry.own() else { continue };
        let (count, last) = book.tried(&entry.id);
        let busy = book.doing(&entry.id).is_some();
        // What would only go is not in the list anyway.
        if answer.goes() || busy || !went_by(last, PAUSES[count], now()) {
            continue;
        }
        let mut run = answer.run.clone();
        if entry.kind == PAGE {
            // That is no failed try. It just waits.
            if crate::hands::may_use_apps().is_err() || !crate::browser::access::behind() {
                continue;
            }
            run = words(&["offers", "--refresh", "--behind"]);
        }
        let turn = one_turn(state)?;
        let (book, left) = everything(pool, state)?;
        let waits = left.iter().any(|e| e.id == entry.id) && book.covers(entry);
        if !waits || book.doing(&entry.id).is_some() {
            continue;
        }
        // Counted first, so what breaks off here does not go on without end.
        Book::edit(state, |book| {
            Ok(book.tries.insert(entry.id.clone(), (count + 1, now())))
        })?;
        let _turn = answer.doing.is_none().then_some(turn);
        // What does not work comes to a person once the tries are used up.
        let _ = act(state, path, entry, &run, answer.says.as_deref());
    }
    Ok(())
}

/// Answer questions asked in this pass, without retrying jobs that just held.
pub(crate) fn answer_asks_now(pool: &Pool, state: &Path, path: &Path) -> Result<()> {
    let book = Book::load(state)?;
    if book.all_in && book.owns(QUESTION) {
        answer_asks(pool, state, path)?;
    }
    Ok(())
}

/// What a persistent agent needs that no leader can give.
const NEEDS: [&str; 8] = [
    "access",
    "permission",
    "permissions",
    "rights",
    "invite",
    "invitation",
    "approval",
    "login",
];

/// Questions of persistent agents wait for the leader like those of jobs. One whose
/// agent went on by itself is over.
fn mates(pool: &Pool, state: &Path) -> Result<()> {
    let asking = teammates::asking(pool, state);
    let id = |of: &teammates::Asking| format!("{MATE}-{}-{}", of.name, of.at);
    let book = Book::load(state)?;
    let ids: Vec<_> = asking.iter().map(id).collect();
    let over =
        |(id, q): (&String, &Question)| q.mate.is_some() && q.answer.is_none() && !ids.contains(id);
    let new = |id: &String| !book.questions.contains_key(id) && !book.gone.contains_key(id);
    if !ids.iter().any(new) && !book.questions.iter().any(over) {
        return Ok(());
    }
    Book::edit(state, |book| {
        book.questions.retain(|id, q| !over((id, q)));
        for (of, id) in asking.into_iter().zip(&ids).filter(|(_, id)| new(id)) {
            let text = of.text.to_ascii_lowercase();
            let mut words = text.split(|c: char| !c.is_ascii_alphanumeric());
            let person = words.any(|word| NEEDS.contains(&word));
            let asked = Question {
                mate: Some(of.name),
                url: of.url,
                at: of.at,
                quoted: true,
                person: person || person_only(&of.text).is_some(),
                ..Question::new(&of.title, &of.text, &[""; 0])
            };
            book.questions.insert(id.clone(), asked);
        }
        Ok(())
    })
}

/// Whether what somebody says to this job still changes what it does. A loop goes on
/// with the next one.
fn hears(state: &Path, question: &Question) -> bool {
    question.job.as_ref().is_none_or(|job| {
        notes::heard(state, job) || improve::origin(&improve::loops(state), job).is_some()
    })
}

/// What an agent asked beside its work is settled when that has ended, because it went on
/// without an answer. Only what a person decides is still asked.
fn settle(state: &Path, open: &mut Vec<(String, Question)>) -> Result<()> {
    let over: Vec<_> = open.extract_if(.., |(_, q)| !hears(state, q)).collect();
    for (id, question) in over {
        match person_only(question.text()) {
            Some(about) => pass_on(state, &id, theirs(&question, about))?,
            None => Book::edit(state, |book| {
                book.gone.insert(id, now());
                Ok(())
            })?,
        }
    }
    Ok(())
}

/// One leader turn for all open questions. Whoever has none after three tries decides
/// itself, and what is asked later has its own three.
fn answer_asks(pool: &Pool, state: &Path, path: &Path) -> Result<()> {
    mates(pool, state)?;
    let mut open = open_asks(state)?;
    settle(state, &mut open)?;
    if open.is_empty() {
        return Ok(());
    }
    let book = Book::load(state)?;
    let due = |id: &String| {
        let (count, last) = book.tried(id);
        PAUSES
            .get(count)
            .is_none_or(|pause| went_by(last, *pause, now()))
    };
    open.retain(|(id, _)| due(id));
    let tries = |id: &String| book.tried(id).0;
    let asks = open.iter().map(|(id, _)| id);
    let asks: Vec<_> = asks
        .filter(|id| tries(id) < PAUSES.len())
        .cloned()
        .collect();
    if !asks.is_empty() {
        // Counted first, so what breaks off here does not go on without end.
        Book::edit(state, |book| {
            let count = |id: &String| (id.clone(), (tries(id) + 1, now()));
            book.tries.extend(asks.iter().map(count));
            Ok(())
        })?;
        let _ = lead::ask_agents(pool, state, path, &asks);
    }
    let left = open_asks(state)?;
    let still = |id: &String| left.iter().any(|(there, _)| there == id);
    Book::edit(state, |book| {
        book.tries.retain(|id, _| !asks.contains(id) || still(id));
        Ok(())
    })?;
    open.retain(|(id, _)| still(id) && tries(id) + 1 >= PAUSES.len());
    decide_asks(state, path, &open)
}

fn decide_asks(state: &Path, path: &Path, open: &[(String, Question)]) -> Result<()> {
    let told = Answer::yourself(&Field {
        label: "",
        then: "",
        run: vec![],
    })
    .says
    .unwrap_or_default();
    for (id, question) in open {
        if question.person || question.passed.is_some() {
            continue;
        }
        // Nobody tells one far away to decide what it asked a person about.
        if question.mate.is_some() {
            Book::edit(state, |book| {
                if let Some(question) = book.questions.get_mut(id) {
                    question.person = true;
                }
                Ok(())
            })?;
            continue;
        }
        if let Some(about) = person_only(question.text()) {
            let _ = pass_on(state, id, theirs(question, about));
            continue;
        }
        let _ = answered(state, path, id, &told);
    }
    Ok(())
}

/// Open questions that the leader still has to answer.
pub(crate) fn open_asks(state: &Path) -> Result<Vec<(String, Question)>> {
    let book = Book::load(state)?;
    Ok(book
        .questions
        .into_iter()
        .filter(|(id, q)| {
            let gone = book.gone.contains_key(id);
            q.answer.is_none() && !q.person && q.passed.is_none() && !gone
        })
        .collect())
}

/// What a person decides, by the words that ask for it.
const THEIRS: [(&str, &[&str]); 6] = [
    (
        "money",
        &[
            "money", "pay", "paid", "buy", "spend", "cost", "costs", "invoice", "budget",
        ],
    ),
    (
        "an account",
        &["account", "accounts", "sign in", "signin", "password"],
    ),
    (
        "a key",
        &[
            "key",
            "keys",
            "secret",
            "secrets",
            "token",
            "tokens",
            "credential",
            "credentials",
        ],
    ),
    (
        "somebody outside",
        &[
            "email",
            "e-mail",
            "slack",
            "message to",
            "tell them",
            "publish",
        ],
    ),
    ("the direction of the work", &["direction", "roadmap"]),
    (
        "what nobody can take back",
        &[
            "irreversible",
            "cannot take back",
            "can't take back",
            "delete forever",
            "wipe",
        ],
    ),
];

/// What this asks for that only a person can decide. Agents write code about keys and
/// accounts all day, so only a sentence that asks counts, and no name of the code.
pub(crate) fn person_only(text: &str) -> Option<&'static str> {
    const ASKS: &[&str] = &["i need", "please", "give me", "waiting for", "wait for"];
    let text = text.to_ascii_lowercase();
    let said: Vec<_> = text.split('`').step_by(2).collect();
    let said = said.join(" ");
    // The dot in a name or a price ends no sentence.
    let mut rest = said.char_indices().peekable();
    let mut parts = vec![];
    let mut from = 0;
    while let Some((at, c)) = rest.next() {
        let last = match c {
            '.' => rest.peek().is_none_or(|(_, next)| next.is_whitespace()),
            c => ['?', ';', '!', '\n'].contains(&c),
        };
        if last || rest.peek().is_none() {
            let end = at + c.len_utf8();
            parts.push(&said[from..end]);
            from = end;
        }
    }
    let asks = |part: &&str| part.ends_with('?') || ASKS.iter().any(|ask| part.contains(ask));
    let asked = parts.into_iter().filter(asks);
    let words = |part: &str| {
        let own = |c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '\'';
        let all: Vec<_> = part.split(own).filter(|word| !word.is_empty()).collect();
        format!(" {} ", all.join(" "))
    };
    let asked: Vec<_> = asked.map(words).collect();
    let has = |word: &&str| asked.iter().any(|part| part.contains(&format!(" {word} ")));
    let found = THEIRS.iter().find(|(_, words)| words.iter().any(has));
    found.map(|(about, _)| *about)
}

/// What a person hears about it if the leader found no words of its own.
pub(crate) fn theirs(question: &Question, about: &str) -> Passed {
    let said = fit(&question.text, 400);
    let more = if said.len() < question.text.trim().len() {
        "…"
    } else {
        ""
    };
    Passed {
        ask: format!("An agent asks about {about}. What should it do?"),
        why: format!("It wrote: “{said}{more}”"),
        choices: vec!["Go on without it".into()],
    }
}

/// The leader answers a question. The job hears it as the note it gets today.
pub(crate) fn answered(state: &Path, path: &Path, id: &str, text: &str) -> Result<()> {
    let text = text.trim();
    ensure!(!text.is_empty(), "an answer needs some text");
    ensure!(
        text.len() <= MAX_ANSWER,
        "an answer can have {MAX_ANSWER} bytes, this one has {}",
        text.len()
    );
    let _one = one_answer(state)?;
    let book = Book::load(state)?;
    let question = book
        .questions
        .get(id)
        .with_context(|| format!("there is no question {id}"))?;
    if book.settled(id, Some(text))? {
        return Ok(());
    }
    let yourself = Answer::yourself(&Field {
        label: "",
        then: "",
        run: vec![],
    })
    .says
    .as_deref()
        == Some(text);
    if person_only(question.text()).is_some() && !question.person && !yourself {
        bail!("only a person decides this");
    }
    let note = opening(&question.text) + text;
    if let Some(job) = &question.job {
        let next = improve::origin(&improve::loops(state), job);
        let run = match next.filter(|_| !notes::heard(state, job)) {
            Some((id, area)) => words(&["improve", "idea", "--id", &id, &area]),
            None => words(&["queue", "note", job]),
        };
        spool(path, &run, Some(note))?;
    }
    if let Some(mate) = &question.mate {
        let run = ["teammates", "--write", mate, "--answer", id];
        spool(path, &words(&run), Some(question.told(text)))?;
    }
    Book::edit(state, |book| {
        if let Some(question) = book.questions.get_mut(id) {
            question.answer = Some((now(), text.into()));
        }
        Ok(())
    })
}

/// The leader passes a question on, in its own words.
pub(crate) fn pass_on(state: &Path, id: &str, passed: Passed) -> Result<()> {
    let ask = fit(&passed.ask, MAX_QUESTION);
    let why = fit(&passed.why, MAX_QUESTION);
    ensure!(!ask.is_empty() && !why.is_empty(), "a decision needs words");
    let choices: Vec<_> = passed
        .choices
        .iter()
        .map(|c| fit(c, MAX_CHOICE))
        .filter(|c| !c.is_empty())
        .take(3)
        .collect();
    Book::edit(state, |book| {
        let question = book
            .questions
            .get_mut(id)
            .with_context(|| format!("there is no question {id}"))?;
        ensure!(question.answer.is_none(), SETTLED);
        ensure!(
            ask != question.text,
            "a decision is in the leader's own words"
        );
        question.passed = Some(Passed { ask, why, choices });
        Ok(())
    })
}

/// Undo of an answer: the person is asked, and the job hears that it no longer holds.
pub(crate) fn reopen(state: &Path, path: &Path, id: &str) -> Result<()> {
    let _one = one_answer(state)?;
    let book = Book::load(state)?;
    let question = book
        .questions
        .get(id)
        .with_context(|| format!("there is no question {id}"))?;
    ensure!(question.answer.is_some(), "this is not answered");
    if let Some(job) = &question.job {
        let asked = question.text.split_whitespace().collect::<Vec<_>>();
        let asked = sources::excerpt(&asked.join(" "), 200);
        let note = format!("{} It was asked: “{asked}”", notes::TAKEN_BACK);
        let _ = spool(path, &words(&["queue", "note", job]), Some(note));
        let _ = queue::wait_asked(state, job);
    }
    if let Some(mate) = &question.mate {
        let note = Some(teammates::TAKEN_BACK.into());
        let run = ["teammates", "--write", mate, "--answer", id];
        // Without a line in the talk the answer goes on to count.
        if let Err(why) = spool(path, &words(&run), note)
            && question.noted(state, id).is_some()
        {
            return Err(why);
        }
    }
    Book::edit(state, |book| {
        if let Some(question) = book.questions.get_mut(id) {
            question.answer = None;
            question.person = true;
            question.passed = None;
        }
        book.gone.remove(id);
        Ok(())
    })
}

/// A shift begins, and whoever started it said how much Spool may do.
pub(crate) fn begin(state: &Path, all_in: bool) -> Result<()> {
    if Book::load(state)?.all_in == all_in {
        return Ok(());
    }
    Book::edit(state, |book| {
        book.all_in = all_in;
        Ok(())
    })
}

/// Do that for as long as a shift goes on.
pub(crate) fn follow(pool: &Mutex<&Pool>, state: &Path, path: &Path, over: &AtomicBool) {
    let mut next = Instant::now();
    while !over.load(Ordering::Acquire) {
        if Instant::now() >= next {
            // No reason to end the shift. What went wrong stays in the list.
            let now = *pool.lock().expect("pool of the shift");
            let _ = by_itself(now, state, path);
            let _ = speak(now, state, path);
            next = Instant::now() + Duration::from_secs(30);
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// The leader takes over what stands still although Spool did something about it. It
/// hears of each of them once, of all new ones together, and at most three times an hour.
fn speak(pool: &Pool, state: &Path, path: &Path) -> Result<()> {
    let book = Book::load(state)?;
    if !book.all_in || !book.owns(STILL) {
        return Ok(());
    }
    let mut events = still::events(state);
    let name = |event: &still::Event| format!("{STILL}-{}", event.id);
    events.retain(|event| event.turn && !book.tries.contains_key(&name(event)));
    let recent = |at: &u64| !went_by(*at, 3600, now());
    // The number counts turns, so those of one turn count once.
    let own = book.tries.iter().filter(|(id, _)| id.starts_with(TURNS));
    let turns = own.filter(|(_, (_, at))| recent(at)).count();
    if events.is_empty() || turns >= 3 || !went_by(book.tried(STILL).1, 120, now()) {
        return Ok(());
    }
    let turn = format!("{TURNS}{}", now());
    let names: Vec<_> = events.iter().map(name).chain([turn]).collect();
    // Written first, so what breaks off here is not asked again without end.
    Book::edit(state, |book| {
        let told = names.iter().map(|id| (id.clone(), (1, now())));
        book.tries.extend(told);
        Ok(())
    })?;
    if let Err(error) = lead::speak((pool, state, path), &events) {
        // Nobody could, so nobody heard of it. The next one tries in a moment.
        if error.is::<crate::engine::NoEligibleAction>() {
            Book::edit(state, |book| {
                book.tries.retain(|id, _| !names.contains(id));
                book.tries.insert(STILL.into(), (0, now()));
                Ok(())
            })?;
        }
        return Err(error);
    }
    Ok(())
}

/// Text from an agent, safe to show and short enough for a note.
fn fit(text: &str, most: usize) -> String {
    let text = show::plain(text.trim());
    let mut end = text.len().min(most);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim_end().into()
}

/// Whether an agent only filled in the line, as in "None." or "N/A - all is done". A real
/// question can begin like that too, as in "None of the names fit". So up to the first stop
/// there may be no other words, and no question after it. `adapters/worker.py` does the same.
fn asks_nothing(text: &str) -> bool {
    let text = text.to_lowercase().replace(" -", ". ");
    let text = text.trim_start_matches(|c: char| !c.is_alphanumeric());
    let stops = ['.', '!', ';', ':', '(', '\n', '–', '—'];
    let (first, rest) = text.split_once(stops).unwrap_or((text, ""));
    let words = first.split(|c: char| !c.is_alphanumeric());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    let among = |all: &str| {
        let is = |word: &&&str| all.split(' ').any(|one| one == **word);
        words.iter().filter(is).count()
    };
    let enough =
        among("none nothing n na question questions need needed required necessary applicable");
    let more = among(
        "no not a input action change further more other open at this the time moment for now so far from you operator to ask is are thanks",
    );
    match words[..] {
        [] | ["no"] => !rest.contains(char::is_alphanumeric),
        ["no" | "not" | "none" | "nothing" | "n" | "na", ..] => {
            enough > 0 && enough + more == words.len() && !text.contains('?')
        }
        _ => false,
    }
}

impl Question {
    fn new(from: &str, text: &str, choices: &[impl AsRef<str>]) -> Self {
        let choices = choices.iter().map(|c| fit(c.as_ref(), MAX_CHOICE));
        Self {
            from: fit(from, MAX_CHOICE),
            job: None,
            mate: None,
            url: None,
            waits: false,
            text: fit(text, MAX_QUESTION),
            choices: choices
                .filter(|c| !c.is_empty())
                .take(MAX_CHOICES)
                .collect(),
            at: now(),
            answer: None,
            quoted: false,
            person: false,
            passed: None,
        }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// Whether its job does nothing before the answer.
    fn holds(&self, state: &Path) -> bool {
        let job = self.job.as_ref().filter(|_| self.waits);
        let path = job.map(|job| state.join("queue/jobs").join(job).join("receipt.json"));
        let row = path.and_then(|path| read::<Value>(&path).ok());
        row.is_some_and(|row| (said(&row, "status"), said(&row, "reason")) == (HELD, "asked"))
    }

    /// Whether it said that it would take this one of its choices.
    fn takes(&self, choice: &str) -> bool {
        let said = self.text.to_lowercase();
        let taken = format!("i would take {}", choice.to_lowercase());
        let ends = |rest: &str| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '-');
        said.match_indices(&taken)
            .any(|(at, _)| ends(&said[at + taken.len()..]))
    }

    /// What a persistent agent reads. It wrote its question hours ago, perhaps.
    fn told(&self, answer: &str) -> String {
        let read = match &self.passed {
            Some(passed) => format!("The operator read: “{}”\n", passed.ask),
            None => String::new(),
        };
        format!(
            "This is Spool. You wrote: “{}”\n\n{read}The answer: {answer}\n\nGo on with that. If you \
             need more, write \"Waiting for\" and what you need in the issue again.",
            self.text
        )
    }

    /// An answer for whoever asked. A yes to what the leader made of a question can be a no
    /// to the question itself, so what the person read goes along.
    fn reply(&self, answer: &str) -> String {
        match &self.passed {
            Some(passed) => format!("{answer} (the operator read “{}”)", passed.ask),
            None => answer.into(),
        }
    }

    pub(crate) fn choices(&self) -> &[String] {
        &self.choices
    }

    /// The label of an answer to this and what it says, also once it has one.
    fn means(&self, said: &Said) -> Option<(String, String)> {
        let name = match said {
            Said::Words(text) => return Some((text.trim().into(), text.trim().into())),
            Said::Answer(name) => name,
        };
        let mut read = self.clone();
        if let Some(passed) = &self.passed {
            (read.text, read.choices) = (passed.ask.clone(), passed.choices.clone());
        }
        let field = Field {
            label: "",
            then: "",
            run: vec![],
        };
        let entry = Entry {
            answers: read.answers(&field, Answer::yourself(&field)),
            text: Some(field),
            ..Entry::new(QUESTION, "", read.text, "")
        };
        let answer = entry.answer(name)?;
        Some((answer.label.clone(), answer.says.clone()?))
    }

    /// The answer that its job has as a note, since it asked this and since the last Undo. A
    /// persistent agent has it in the talk.
    fn noted(&self, state: &Path, id: &str) -> Option<(u64, String)> {
        if let Some(mate) = &self.mate {
            let (at, text) = teammates::sent_to(state, mate, id)?;
            let told = self.told("\0");
            let (before, after) = told.split_once('\0')?;
            let answer = text.strip_prefix(before);
            let answer = answer.and_then(|rest| rest.strip_suffix(after));
            return Some((at, answer.unwrap_or(&text).into()));
        }
        let notes = notes::said(state, self.job.as_deref()?, self.at);
        let passed = self.passed.as_ref().map(|passed| &passed.ask);
        let asks = [Some(&self.text), passed].into_iter().flatten();
        // A note has the names as this project writes them.
        let asks: Vec<_> = asks
            .filter(|_| !notes.is_empty())
            .map(|ask| crate::words::heard(&opening(ask), state))
            .collect();
        notes.into_iter().find_map(|note| {
            let answer = asks.iter().find_map(|ask| note.text.strip_prefix(ask))?;
            Some((note.at, answer.into()))
        })
    }

    /// The question in what an agent wrote, and the text before it. It starts in a
    /// line with the mark. A choice in each line with a dash can follow it.
    pub(crate) fn find<'t>(from: &str, text: &'t str) -> Option<(Self, &'t str)> {
        let (mut at, mut found) = (0, None);
        for line in text.split_inclusive('\n') {
            let said = line.trim_start_matches([' ', '\t', '*', '_', '#', '>']);
            let mark = said.get(..MARK.len());
            if mark.is_some_and(|mark| mark.eq_ignore_ascii_case(MARK)) {
                found = Some((at, at + line.len() - said.len() + MARK.len()));
            }
            at += line.len();
        }
        let (start, end) = found?;
        let (mut words, mut choices, mut over) = (vec![], vec![], false);
        for line in text[end..].lines().map(str::trim) {
            match line.strip_prefix("- ") {
                Some(choice) => choices.push(choice),
                None if line.is_empty() => over = !words.is_empty(),
                None if over || !choices.is_empty() => break,
                None => words.push(line.trim_matches(['*', ' '])),
            }
        }
        let found = Self::new(from, &words.join("\n"), &choices);
        let asks = !found.text.is_empty() && (!choices.is_empty() || !asks_nothing(&found.text));
        asks.then(|| (found, text[..start].trim_end()))
    }

    /// Its choices, and one more. A choice has its number for a name. What it says
    /// can be the number of another one, or private.
    fn answers(&self, field: &Field, last: Answer) -> Vec<Answer> {
        let choice = |(at, label): (usize, &String)| Answer {
            run: field.run.clone(),
            says: Some(label.clone()),
            ..Answer::new(&format!("choice-{}", at + 1), label, &[])
        };
        let choices = self.choices.iter().enumerate().map(choice);
        choices.chain([last]).collect()
    }

    fn id(&self) -> String {
        let key = json!([self.from, self.job, self.text, self.choices]).to_string();
        format!("{QUESTION}-{}", &digest(key.as_bytes())[..12])
    }

    /// Put it in for a job, and say whether that waits for the answer. The
    /// improvement loop never does. It has something else to go on with.
    pub(crate) fn of(mut self, state: &Path, job: &str, waits: bool) -> Result<bool> {
        self.waits = waits && improve::origin(&improve::loops(state), job).is_none();
        self.job = Some(job.into());
        let waits = self.waits;
        self.put(state)?;
        Ok(waits)
    }

    /// Put it in the inbox. An agent forgets what it asked before, so of a job
    /// only the last question counts. Others find their answer with it.
    pub(crate) fn put(self, state: &Path) -> Result<(String, Option<String>)> {
        let id = self.id();
        Book::edit(state, |book| {
            let mine = |q: &Question| q.answer.is_none() && q.from == self.from;
            // Asked again, it is open again.
            book.gone.remove(&id);
            if self.job.is_some() {
                book.questions
                    .retain(|_, q| q.job != self.job || q.answer.is_some());
                book.questions.insert(id.clone(), self);
            } else if !book.questions.contains_key(&id) {
                ensure!(
                    book.questions.values().filter(|q| mine(q)).count() < MAX_OPEN,
                    "{MAX_OPEN} of your questions wait already. Go on without this one"
                );
                // With all-in the leader answers. Without it, leaving questions to
                // Spool still tells the asker to decide itself.
                let own = book.owns(QUESTION) && !book.all_in;
                let own = own.then(|| {
                    Answer::yourself(&Field {
                        label: "",
                        then: "",
                        run: vec![],
                    })
                    .says
                });
                let answer = own.flatten().map(|text| (now(), text));
                book.questions
                    .insert(id.clone(), Question { answer, ..self });
            }
            let asked = &book.questions[&id];
            let answer = asked.answer.as_ref().map(|(_, text)| asked.reply(text));
            Ok((id, answer))
        })
    }
}

/// What the agent of this job asked, while nobody has answered.
pub(crate) fn asks(state: &Path, job: &str) -> Option<String> {
    let questions = Book::load(state).ok()?.questions.into_values();
    let mut open = questions.filter(|q| q.answer.is_none() && q.job.as_deref() == Some(job));
    Some(fit(&open.next()?.text, 300))
}

/// What was asked with this ID.
pub(crate) fn asked(state: &Path, id: &str) -> Option<String> {
    let question = Book::load(state).ok()?.questions.remove(id)?;
    Some(fit(&question.text, 300))
}

/// The last answers this asker got, the newest first.
pub(crate) fn answers(state: &Path, from: &str) -> Vec<Value> {
    let book = Book::load(state).unwrap_or_default();
    let mine = book.questions.into_values().filter(|q| q.from == from);
    let answered = mine.filter_map(|q| {
        let (at, answer) = q.answer.as_ref()?;
        Some((*at, q.text.clone(), q.reply(answer), q.quoted))
    });
    let mut answered: Vec<_> = answered.collect();
    answered.sort_unstable_by(|a, b| b.cmp(a));
    let row = |(at, asked, answer, quoted)| match quoted {
        true => json!({"asked":asked,"answer":answer,"at":at,"quoted":true}),
        false => json!({"asked":asked,"answer":answer,"at":at}),
    };
    answered.into_iter().take(MAX_OPEN).map(row).collect()
}

/// The list for a phone or a chat. Commands stay here, and nothing can be
/// answered from away for a version of the pool that nobody reviewed.
pub(crate) fn away(state: &Path, inbox: &Value, reviewed: bool) -> Value {
    let entry = |entry: &Value| {
        let keys = [
            "id", "kind", "from", "job", "account", "provider", "host", "waiting", "since", "due",
            "doing",
        ];
        let mut out = show::pick(entry, &keys);
        let kind = said(entry, "kind");
        // Spool says those of the table itself. Whatever else is asked can name a file.
        let (own, quotes) = (words::own(kind), QUOTES.contains(&kind));
        let project = project(entry);
        let clean = |row: &Value, key: &str| {
            let mut text = said(row, key).to_owned();
            // What the system said can name any file or program.
            if !quotes && text.contains(BROKE) {
                let own = text.split(BROKE).next().unwrap_or_default();
                let tried = tried_itself();
                let tried = Some(&*tried).filter(|tried| text.ends_with(tried));
                let tried = tried.unwrap_or_default();
                text = format!("{own} Your computer says what broke.{tried}");
            }
            // A path with a space in it is several words, so nobody can take out only that.
            if kind == "passing"
                && key == "why"
                && let Some(at) = text.find(MISSION)
            {
                text.truncate(at);
            }
            if !own {
                text = nameless(state, entry["job"].as_str(), project, &text);
            }
            json!(if quotes { text } else { yours(&text) })
        };
        let answer = |answer: &Value| {
            let mut out = show::pick(answer, &["id", "open", "doing"]);
            if answer["id"] == SIGN_IN {
                out["doing"] = json!(CODE);
            }
            out["label"] = clean(answer, "label");
            out["then"] = clean(answer, "then");
            out["away"] = json!(reviewed && answer["away"] == true);
            out
        };
        out["ask"] = clean(entry, "ask");
        out["why"] = clean(entry, "why");
        // A phone leaves out the names of files, so it cannot say which one changed.
        let shows = |a: &&Value| entry["kind"] != "changed" || a["id"] != "open";
        let all = rows(entry, "answers");
        let all: Vec<_> = all.iter().filter(shows).collect();
        let mut answers: Vec<_> = all.iter().map(|a| answer(a)).collect();
        // Several files are "a file" here, and nobody can choose between those from away.
        let alike = |label: &Value, at: usize| {
            let other = |(n, one): (usize, &Value)| {
                n != at && one["label"] == *label && all[n]["label"] != all[at]["label"]
            };
            answers.iter().enumerate().any(other)
        };
        let alike: Vec<_> = (0..answers.len())
            .filter(|&at| alike(&answers[at]["label"], at))
            .collect();
        for at in alike {
            answers[at]["away"] = json!(false);
        }
        out["answers"] = json!(answers);
        if reviewed && entry["text"].is_object() {
            out["text"] = show::pick(&entry["text"], &["label", "then"]);
        }
        for key in ["best", "nothing"] {
            out[key] = json!(yours(said(entry, key)));
        }
        if entry["all"].is_object() {
            out["all"] = entry["all"].clone();
        }
        // What a command says can name a file as well, and nobody can tell where a path with
        // a space in it ends.
        if let Some(why) = entry["failed"].as_str() {
            let names = unnamed(state, None, why) != why;
            out["failed"] = json!(if names { "your computer says why" } else { why });
        }
        out
    };
    let changed = (!reviewed).then(|| Entry {
        answers: vec![Answer::open("Allow this version", "pool", &[])],
        ..Entry::new(
            "pool",
            "changed",
            "Allow the new version of your pool file?",
            "It changed since you allowed it, so nothing starts from here.",
        )
    });
    let changed = changed.iter().map(|entry| json!(entry));
    let rest = rows(inbox, "entries");
    let entries: Vec<_> = changed.chain(rest.iter().map(entry)).collect();
    let mut done = rows(inbox, "done");
    for row in &mut done {
        row["says"] = json!(yours(said(row, "says")));
        // Nothing is answered from away for a pool that nobody reviewed.
        if !reviewed {
            row["undo"] = json!(false);
        }
    }
    json!({"entries":entries,"done":done,"always":inbox["always"]})
}

fn rows(row: &Value, key: &str) -> Vec<Value> {
    row[key].as_array().cloned().unwrap_or_default()
}

/// Spool's own words for somebody who reads them elsewhere.
fn yours(text: &str) -> String {
    let text = text.replace("this computer", "your computer");
    text.replace("this Mac", "your Mac")
}

/// The folders at the top of a computer, also of another one than this.
const ROOTS: &[&str] = &[
    "afs",
    "Applications",
    "Library",
    "System",
    "Users",
    "Volumes",
    "app",
    "bin",
    "build",
    "builds",
    "code",
    "cygdrive",
    "data",
    "dev",
    "etc",
    "exports",
    "github",
    "home",
    "lib",
    "media",
    "mnt",
    "nas",
    "net",
    "nfs",
    "nix",
    "opt",
    "private",
    "proc",
    "projects",
    "repo",
    "root",
    "run",
    "sbin",
    "scratch",
    "snap",
    "src",
    "srv",
    "sys",
    "tmp",
    "usr",
    "var",
    "vol",
    "volume",
    "work",
    "workspace",
    "workspaces",
];

/// Endings of files that hold code, settings or text.
const FILES: [&str; 53] = [
    "bat", "c", "cc", "cfg", "cjs", "conf", "cpp", "cs", "css", "csv", "cts", "go", "gradle", "h",
    "hpp", "html", "ini", "ipynb", "java", "js", "json", "jsonl", "jsx", "kt", "lock", "log",
    "lua", "md", "mdx", "mjs", "mts", "patch", "php", "pl", "proto", "ps1", "py", "rb", "rs",
    "rst", "scss", "sh", "sql", "svelte", "swift", "toml", "ts", "tsx", "txt", "vue", "xml",
    "yaml", "yml",
];

/// What people call by a name that ends like one.
const PACKAGES: [&str; 12] = [
    "alpine", "chart", "d3", "discord", "ember", "express", "next", "node", "nuxt", "react",
    "three", "vue",
];
/// The project whose page an answer opens, such as `vercel/next.js`, which is no file.
fn project(entry: &Value) -> Option<&str> {
    let mut answers = entry["answers"].as_array()?.iter();
    answers.find_map(|answer| {
        let (_, page) = said(answer, "open")
            .strip_prefix("https://")?
            .split_once('/')?;
        let (name, _) = page
            .match_indices('/')
            .nth(1)
            .map(|(end, _)| page.split_at(end))?;
        Some(name)
    })
}

/// What an agent wrote, without the names of files. A phone and a chat show none.
pub(crate) fn unnamed(state: &Path, job: Option<&str>, text: &str) -> String {
    nameless(state, job, None, text)
}

/// The same for what is about a project, which keeps its name.
fn nameless(state: &Path, job: Option<&str>, project: Option<&str>, text: &str) -> String {
    let path = |job| state.join("queue/jobs").join(job).join("mission.json");
    let mission = job.and_then(|job| read::<Mission>(&path(job)).ok());
    let files = mission.map(|mission| mission.files).unwrap_or_default();
    let named = |word: &str| {
        // The number of an issue can follow it.
        if project.is_some() && word.split('#').next() == project {
            return false;
        }
        let word = word.replace('\\', "/");
        let mut word = word.as_str();
        // A line or a column can follow it.
        while let Some((name, at)) = word.rsplit_once(':')
            && at.parse::<u32>().is_ok()
        {
            word = name;
        }
        let below = |long: &str, short: &str| {
            let rest = long.strip_suffix(short);
            rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
        };
        // A file can be called "code". Not each word like that means it.
        let plain = word.bytes().all(|b| b.is_ascii_lowercase());
        let known = |file: &String| !plain && (below(file, word) || below(word, file));
        let folder = |file: &String| {
            let rest = file.strip_prefix(word.trim_start_matches('/'));
            rest.is_some_and(|rest| rest.starts_with('/'))
        };
        // `/login` is a page of a website. Only what begins like a folder of a computer, here
        // or elsewhere, is a file.
        let root = word
            .strip_prefix('/')
            .map(|rest| rest.split('/').next().unwrap_or_default());
        // `//nas/x` and `/c/x` are how Windows and its shells write one.
        let root = root.is_some_and(|top| {
            // Some count them, as in `/volume1` and `/data2`.
            let kind = top.trim_end_matches(|c: char| c.is_ascii_digit());
            top.len() < 2 && word.len() > 2 || ROOTS.contains(&kind) || {
                !top.is_empty() && Path::new("/").join(top).exists()
            }
        });
        let (_, last) = word.rsplit_once('/').unwrap_or_default();
        let (_, kind) = last.rsplit_once('.').unwrap_or_default();
        // One that no job has yet shows by its ending alone.
        let looks = word.rsplit_once('.').is_some_and(|(name, kind)| {
            let small = name.to_ascii_lowercase();
            FILES.contains(&&*kind.to_ascii_lowercase())
                && name.contains(char::is_alphanumeric)
                && !(kind == "js" && PACKAGES.contains(&&*small))
        });
        files.iter().any(known)
            || looks && !word.contains(['/', '@'])
            || kit::SCRIPTS.iter().any(|(script, _)| *script == word)
            || word.contains('/')
                && !word.contains("://")
                && (root
                    || word.len() > 1 && word.starts_with(['~', '.'])
                    || word.get(1..3) == Some(":/")
                    || kind.contains(char::is_alphabetic)
                    || files.iter().any(folder))
    };
    let ends = |c: char| c.is_whitespace() || "\"'`“”‘’()[]{}<>,;|*".contains(c);
    let mut out = String::new();
    for part in text.split_inclusive(ends) {
        let word = part
            .trim_end_matches(ends)
            .trim_end_matches(['.', ':', '!', '?']);
        out += match !word.is_empty() && named(word) {
            true if out.ends_with(" own ") => "file",
            true => "a file",
            false => word,
        };
        out += &part[word.len()..];
    }
    out
}

/// Ask from outside of a job.
pub fn ask(state: &Path, asked: Asked) -> Result<Value> {
    ensure!(
        std::env::var_os(WORKER).is_none(),
        "end your answer with a line that starts with \"{MARK}\" instead"
    );
    let text = asked.text.map_or_else(notes::stdin, Ok)?;
    let question = Question::new(&asked.from, &text, &asked.choice);
    // Half a question could mean something else.
    ensure!(
        !question.text.is_empty() && text.trim().len() <= MAX_QUESTION,
        "a question needs 1 to {MAX_QUESTION} bytes"
    );
    ensure!(
        question.choices.len() == asked.choice.len()
            && asked.choice.iter().all(|c| c.trim().len() <= MAX_CHOICE),
        "a question can have {MAX_CHOICES} choices of up to {MAX_CHOICE} bytes"
    );
    let (id, answer) = question.put(state)?;
    let message = match &answer {
        Some(answer) => format!("The answer is: {answer}"),
        None => "Your question is in the inbox. Go on with something else, and run the same \
                 command again later to read the answer."
            .into(),
    };
    Ok(json!({"version":1,"id":id,"answer":answer,"summary":message}))
}

impl Options {
    /// Whether the app asks what it has to show now.
    pub(crate) fn shows_next(&self) -> bool {
        matches!(&self.action, Some(Action::Tell(choice)) if choice.shows_next())
    }

    /// The same while the pool file cannot be read. Nothing else can be listed then.
    pub(crate) fn without_pool(self, state: &Path) -> Result<Value> {
        by_a_person("answer")?;
        match self.action {
            Some(Action::Tell(choice)) => tell::choose(state, &Value::Null, choice),
            _ => bail!("the pool file cannot be read"),
        }
    }
}

pub fn run(pool: &Pool, state: &Path, path: &Path, options: Options) -> Result<Value> {
    let by_a_person = || by_a_person("answer");
    let look = || {
        let mut data = overview::run(pool, state, overview::Options::waiting())?;
        let mut inbox = data["inbox"].take();
        inbox["version"] = json!(1);
        inbox["as_of"] = data["as_of"].take();
        anyhow::Ok(inbox)
    };
    match options.action {
        None => look(),
        Some(Action::Answer { id, answer: said }) => {
            by_a_person()?;
            let said = match said {
                Some(name) => Said::Answer(name),
                // Nobody types JSON here. Say what the answers are instead of waiting for it.
                None if io::stdin().is_terminal() => Said::Words(String::new()),
                None => Said::Words(notes::stdin()?),
            };
            answer((pool, state, path), &id, &said, false)
        }
        Some(Action::Always { kind: None, .. }) => {
            Ok(json!({"version":1,"always":Book::load(state)?.kinds(pool)}))
        }
        Some(Action::Always {
            kind: Some(kind),
            off,
        }) => {
            by_a_person()?;
            always((pool, state, path), &kind, !off)
        }
        Some(Action::Tell(choice)) => {
            if !choice.looks() {
                by_a_person()?;
            }
            tell::choose(state, &look()?, choice)
        }
    }
}

/// Leave a kind to Spool from now on, with all of it that waits, or take it back.
pub(crate) fn always(
    (pool, state, path): (&Pool, &Path, &Path),
    kind: &str,
    on: bool,
) -> Result<Value> {
    let safe = SAFE.map(|(kind, _)| kind);
    ensure!(
        safe.contains(&kind),
        "Spool can answer only these by itself: {}",
        safe.join(", ")
    );
    // What Spool let go meanwhile does not come back with the question.
    let gone: Vec<_> = if on {
        vec![]
    } else {
        let (book, entries) = everything(pool, state)?;
        let went =
            |e: &Entry| e.kind == kind && book.covers(e) && e.own().is_some_and(Answer::goes);
        entries.into_iter().filter(went).map(|e| e.id).collect()
    };
    let kinds = Book::edit(state, |book| {
        if on {
            book.never.remove(kind);
            book.always.insert(kind.into());
        } else {
            book.always.remove(kind);
            book.never.insert(kind.into());
            book.gone.extend(gone.into_iter().map(|id| (id, now())));
        }
        Ok(book.kinds(pool))
    })?;
    if on {
        by_itself(pool, state, path)?;
    }
    Ok(json!({"version":1,"always":kinds}))
}

/// The list for a person in a terminal.
pub fn text(data: &Value) -> String {
    let time = |from: u64, to: u64| report::countdown(to.saturating_sub(from));
    let mut out = String::new();
    if let Some(done) = data["answered"].as_array() {
        // A number is the place of an answer in the list, and that is easy to mistake.
        let _ = match data["sent"].as_str() {
            Some(sent) if done.len() == 1 => writeln!(out, "Your answer: “{sent}”"),
            _ => writeln!(out, "Answered: {}.", done.len()),
        };
        if let Some(says) = data["says"].as_str() {
            let _ = writeln!(out, "{says}");
        }
    }
    if let Some(about) = data["about"].as_str() {
        let about = match about {
            "stops" => "only what a job waits for",
            _ => "everything that waits for you",
        };
        let quiet = data["quiet"].as_str().unwrap_or("none");
        let app = if data["app"] == true { "yes" } else { "no" };
        let _ = writeln!(
            out,
            "You are told {about}.\n  Quiet hours  {quiet}\n  In the app   {app}\n"
        );
    }
    let entries = rows(data, "entries");
    for done in rows(data, "done") {
        let _ = writeln!(out, "{}", said(&done, "says"));
        if done["undo"] == true {
            let _ = writeln!(
                out,
                "    Undo  spool inbox answer {} undo",
                said(&done, "id")
            );
        }
        out.push('\n');
    }
    for row in rows(data, "decided") {
        let _ = writeln!(out, "{}", said(&row, "says"));
        if let Some(text) = row["text"].as_str() {
            let _ = writeln!(out, "  “{}”", text.replace('\n', "\n  "));
        }
        if let Some(why) = row["why"].as_str() {
            let _ = writeln!(out, "  {why}");
        }
        if row["undo"] == true {
            let id = said(&row, "id");
            if let Some((turn, n)) = id.rsplit_once('.') {
                let _ = writeln!(out, "    Undo  spool lead --id {turn} --undo {n}");
            }
        }
        out.push('\n');
    }
    if data["entries"].is_array() && entries.is_empty() && rows(data, "decided").is_empty() {
        out += "Nothing needs you.\n\n";
    }
    for entry in &entries {
        let ask = said(entry, "ask").replace('\n', "\n  ");
        let _ = writeln!(out, "{ask}\n  {}", said(entry, "why"));
        let at = |key: &str| entry[key].as_u64().zip(data["as_of"].as_u64());
        let facts = [
            entry["from"].as_str().map(|id| format!("from {id}")),
            entry["job"].as_str().map(|id| format!("job {id}")),
            at("since")
                .filter(|(at, now)| now > at)
                .map(|(at, now)| format!("for {}", time(at, now))),
            at("due").map(|(at, now)| format!("due in {}", time(now, at))),
            match entry["waiting"].as_u64() {
                None | Some(0) => None,
                Some(1) => Some("1 job waits".into()),
                Some(n) => Some(format!("{n} jobs wait")),
            },
        ];
        let facts: Vec<_> = facts.into_iter().flatten().collect();
        if !facts.is_empty() {
            let _ = writeln!(out, "  {}", facts.join(", "));
        }
        if let Some(doing) = entry["doing"]["says"].as_str() {
            let _ = writeln!(out, "    {doing}\n");
            continue;
        }
        if let Some(why) = entry["failed"].as_str() {
            let _ = writeln!(out, "  Last try: {why}");
        }
        let id = said(entry, "id");
        let answers = rows(entry, "answers");
        let labels = answers.iter().map(|answer| said(answer, "label"));
        let counts = entry["text"].is_object() && counts(said(entry, "ask"), labels);
        let mut ways: Vec<_> = answers
            .iter()
            .zip(1..)
            .map(|(answer, at)| {
                let run = rows(answer, "run");
                let run = run.iter().filter_map(Value::as_str).collect::<Vec<_>>();
                let how = match answer["open"].as_str() {
                    Some(page) if run.is_empty() => page.to_owned(),
                    Some(_) => format!("spool {}", run.join(" ")),
                    None if counts => {
                        format!("spool inbox answer {id} \"{}\"", said(answer, "label"))
                    }
                    None => format!("spool inbox answer {id} {at}"),
                };
                (
                    said(answer, "label").to_owned(),
                    how,
                    said(answer, "then").to_owned(),
                )
            })
            .collect();
        if let Some(label) = entry["text"]["label"].as_str() {
            let then = said(&entry["text"], "then").to_owned();
            ways.push((label.into(), format!("spool inbox answer {id} \"…\""), then));
        }
        let wide = ways.iter().map(|(label, ..)| label.chars().count());
        let wide = wide.max().unwrap_or(0);
        for (label, how, then) in ways {
            let _ = writeln!(out, "    {label:wide$}  {how}");
            if !then.is_empty() {
                let _ = writeln!(out, "    {:wide$}  {then}", "");
            }
        }
        if let Some(nothing) = entry["nothing"].as_str() {
            let _ = writeln!(out, "  {nothing}");
        }
        out.push('\n');
    }
    let (taken, asked): (Vec<_>, Vec<_>) = rows(data, "always")
        .into_iter()
        .partition(|row| row["on"] == true);
    // The list of what waits is long enough without what Spool could do.
    let asked = if data["entries"].is_array() {
        vec![]
    } else {
        asked
    };
    for (title, off, kinds) in [
        ("Spool does this by itself, until you say:", " --off", taken),
        ("You are asked about this, until you say:", "", asked),
    ] {
        if kinds.is_empty() {
            continue;
        }
        if out.contains("until you say:") {
            out.push('\n');
        }
        let _ = writeln!(out, "{title}");
        let wide = kinds.iter().map(|row| said(row, "kind").len()).max();
        let wide = wide.unwrap_or(0) + off.len();
        for row in kinds {
            let how = format!("{}{off}", said(&row, "kind"));
            let _ = writeln!(
                out,
                "  spool inbox always {how:wide$}  {}",
                said(&row, "says")
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_says_what_each_answer_does_and_what_happens_without_one() {
        // These take a while, and then the source says what came of it.
        let slow = ["signin", "done", "restart", "install", "read"];
        for words in words::WORDS {
            let of = words.of;
            assert_eq!(words.ask.is_empty(), words.why.is_empty(), "{of}");
            assert!(!words.nothing.is_empty(), "{of} needs a line for no answer");
            assert!(!words.answers.is_empty(), "{of} needs an answer");
            for way in words.answers {
                assert!(!way.then.is_empty(), "{of}: what does {} do?", way.id);
                let looks = way.id == "open" || slow.contains(&way.id);
                assert!(
                    looks || !way.done.is_empty(),
                    "{of}: what did {} do?",
                    way.id
                );
            }
            if !words.several.is_empty() {
                assert!(words.ask.contains("{work}"), "{of}: how many?");
            }
        }
        // No source has a kind without a row.
        let named = [
            ("QUESTION", "question.waits"),
            ("STEP", STEP),
            ("FAILING", FAILING),
            ("PAGE", PAGE),
            ("MESSAGE", MESSAGE),
            ("CLOSED", CLOSED),
            ("SCRIPT", SCRIPT),
            ("SIGN_IN", SIGN_IN),
        ];
        let source = include_str!("inbox/sources.rs");
        let made = source.split("Entry::new(").skip(1);
        let made = made.filter_map(|rest| rest.split([',', ')']).next());
        let made = made.map(|kind| kind.trim().trim_matches('"'));
        let kinds = made.filter(|kind| *kind != "kind");
        let kinds: Vec<_> = kinds
            .chain(["held", "failed", "review", "stale", "off", "allow"])
            .collect();
        assert!(kinds.len() > 25, "{kinds:?}");
        for kind in kinds {
            let known = named.iter().find(|(name, _)| *name == kind);
            let kind = known.map_or(kind, |(_, kind)| kind);
            let of = |words: &&words::Words| {
                words.of == kind || words.of.starts_with(&format!("{kind}."))
            };
            assert!(
                words::WORDS.iter().any(|words| of(&words)),
                "{kind} has no words"
            );
        }
    }

    #[test]
    fn work_has_the_name_that_a_person_gave_it() {
        assert_eq!(words::work("review-awake-r3"), "“Review awake”");
        assert_eq!(words::work("fix_the_parser"), "“Fix the parser”");
        assert_eq!(
            words::work("find-0123456789abcdef"),
            "a repair that Spool found"
        );
    }

    #[test]
    fn all_in_never_uses_the_browser_of_a_person_unasked() {
        let mut book = Book {
            all_in: true,
            ..Book::default()
        };
        let own = |book: &Book| {
            SAFE.map(|(kind, _)| kind)
                .into_iter()
                .filter(|kind| book.owns(kind))
                .count()
        };
        assert_eq!(own(&book), SAFE.len() - 1);
        assert!(!book.owns(PAGE));
        book.always.insert(PAGE.into());
        assert!(book.owns(PAGE));
    }

    #[test]
    fn a_number_is_the_answer_where_one_is_asked_for() {
        let field = Field {
            label: "Answer",
            then: "",
            run: vec![],
        };
        let answered = |ask: &str, choices: &[&str], said: &str| {
            let choices = choices.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>();
            let q = Question::new("a", ask, &choices);
            let entry = Entry {
                answers: q.answers(&field, Answer::yourself(&field)),
                text: Some(field.clone()),
                ..Entry::new(QUESTION, "", ask, "")
            };
            entry.answer(said).map(|answer| answer.label.clone())
        };
        let copies = "How many copies should run at once?";
        assert_eq!(answered(copies, &["4", "2", "1"], "1").unwrap(), "1");
        assert_eq!(answered(copies, &["4", "2", "1"], "3"), None);
        assert_eq!(answered(copies, &[], "1"), None);
        assert_eq!(answered("Which port?", &["80", "443"], "1"), None);
        assert_eq!(answered("Which name?", &["quiet"], "1").unwrap(), "quiet");
        assert_eq!(
            answered("Which name?", &["quiet"], "2").unwrap(),
            "You decide"
        );
    }

    #[test]
    fn a_dot_in_a_name_or_a_price_ends_no_question() {
        for (ask, about) in [
            ("May I buy a domain for 480 dollars a year?", "money"),
            ("May I buy shop.example for 480 dollars a year?", "money"),
            ("May I pay $4.99 a month for this?", "money"),
            (
                "I looked. May I put the token into config.json now?",
                "a key",
            ),
        ] {
            assert_eq!(person_only(ask), Some(about), "{ask}");
        }
        let told = "The key is read in main.rs. May I use a match there?";
        assert_eq!(person_only(told), None);
    }

    #[test]
    fn a_question_is_found_wherever_an_agent_puts_it() {
        let find = |text| {
            let (q, before) = Question::find("a", text)?;
            Some((q.text, q.choices.join("|"), before.to_owned()))
        };
        let some = |text: &str, choices: &str, before: &str| {
            Some((text.to_owned(), choices.to_owned(), before.to_owned()))
        };
        assert_eq!(find("Ask the operator: Why?"), some("Why?", "", ""));
        assert_eq!(
            find("Done.\n\n> **ask the operator:** Which?\n\n- one\n- two\n\nThanks."),
            some("Which?", "one|two", "Done.")
        );
        // It can begin on the next line and have several.
        assert_eq!(
            find("Ask the operator:\nWhich?\nI would take one.\n\nThat is all."),
            some("Which?\nI would take one.", "", "")
        );
        // The last one counts, and only at the start of a line.
        assert_eq!(
            find("Ask the operator: One?\nAsk the operator: Two?"),
            some("Two?", "", "Ask the operator: One?")
        );
        for text in [
            "",
            "Ask the operator:",
            "I would ask the operator: no.",
            "Ask",
        ] {
            assert_eq!(find(text), None, "{text}");
        }
        let long = format!(
            "Ask the operator: {}\n{}",
            "é".repeat(500),
            "- x\n".repeat(9)
        );
        let (question, _) = Question::find("a", &long).unwrap();
        assert_eq!(question.text, "é".repeat(400));
        assert_eq!(question.choices.len(), MAX_CHOICES);
        // It is shown in a terminal, too.
        let (question, _) =
            Question::find("a\u{1b}[2J", "Ask the operator: \u{1b}[31mRed?").unwrap();
        assert!(!question.text.contains('\u{1b}') && !question.from.contains('\u{1b}'));
    }

    #[test]
    fn an_agent_that_needs_nothing_asks_nothing() {
        let asks = |text: &str| {
            let text = format!("Done.\n\n**Ask the operator:** {text}");
            Question::find("a", &text).map(|(question, _)| question.text)
        };
        // The same lines are in `adapters/test_worker.py`.
        for text in [
            "None",
            "none.",
            "N/A",
            "n/a.",
            "Nothing",
            "no",
            "No.",
            "-",
            "...",
            "None at this time.",
            "None at the moment",
            "None needed.",
            "No questions",
            "No questions at this time.",
            "No further input needed from the operator.",
            "No need to ask.",
            "Not applicable.",
            "**None.**",
            "\"None.\"",
            "(none)",
            "`N/A`",
            "None, thanks!",
            "**None.** The change is complete.",
            "None. I would merge it as it is.",
            "N/A - the fix is complete",
            "Nothing — all tests pass.",
            "No questions: the names are clear.",
        ] {
            assert_eq!(asks(text), None, "{text}");
        }
        for text in [
            "None of the names fit. I would take quiet.",
            "None. Or should I drop the old name?",
            "Nothing says which name to use. I would take quiet.",
            "No test covers this. I would add one.",
            "No. 5 is broken. I would leave it out.",
            "No input for this task. I would skip it.",
            "No key is set, so I need one.",
            "No? I would keep it.",
            "No further action needed, but I need a key.",
            "Not sure which name. I would take quiet.",
            "N of the names is free. I would take it.",
        ] {
            assert_eq!(asks(text).as_deref(), Some(text));
        }
        assert!(asks("None of them?\n- yes\n- no").is_some());
        assert!(asks("Nothing\n- one\n- two").is_some());
        assert!(asks("None.\n\nWhich file did you mean by it?").is_none());
    }

    #[test]
    fn a_phone_signs_in_with_a_code_and_opens_no_window() {
        let press = Answer::new(SIGN_IN, "Sign in", &["access", "--sign-in", "a"]);
        let press = press.slow("Sign in in the window that opened.", "A works again.");
        let afar = press.afar();
        assert_eq!(afar.run, ["access", "--sign-in", "a", "--code"]);
        let list = json!({"entries":[{"id":"signin-a","kind":"signin","answers":[press]}]});
        let shown = away(Path::new("nowhere"), &list, true);
        let answer = &shown["entries"][0]["answers"][0];
        assert_eq!(answer["doing"], json!(afar.doing));
        assert_eq!(answer["away"], true);
        let other = Answer::new("done", "I signed in", &["access"]).afar();
        assert_eq!(other.run, ["access"]);
    }

    #[test]
    fn what_an_agent_wrote_names_no_file_on_a_phone() {
        let dir = tempfile::tempdir().unwrap();
        let job = dir.path().join("queue/jobs/one");
        fs::create_dir_all(&job).unwrap();
        let mission = json!({"version":1,"family":"a","goal":"b","root":".","verify":["c"],
            "files":["src/parse.rs","lib/a/b.rs","Makefile","code"],"writable":["code"],"budget":1,
            "timeout_ms":1});
        fs::write(job.join("mission.json"), mission.to_string()).unwrap();
        let shown = |text| unnamed(dir.path(), Some("one"), text);
        assert_eq!(
            shown("May I change `src/parse.rs`, parse.rs:12:5 and the Makefile?"),
            "May I change `a file`, a file and the a file?"
        );
        assert_eq!(
            shown("It is in /etc/hosts, ~/notes, C:\\Users\\me and ./tests/new.py."),
            "It is in a file, a file, a file and a file."
        );
        assert_eq!(
            shown("https://example.test/app/src/parse.rs or lib/a?"),
            "a file or a file?"
        );
        // An address on a website is none, but a script or a page that lies there is.
        assert_eq!(
            shown("Is it /login, /api/v2/users or /signin? See /Users/me/app and /app/page.tsx."),
            "Is it /login, /api/v2/users or /signin? See a file and a file."
        );
        for path in [
            r"\\?\C:\Users\me\app",
            r"\\nas\clients\acme",
            "//home/me/app",
            "/c/Users/me/app",
            "/scratch/me/app",
            "/src",
            "/net/team/checkouts/service",
            "/volume1/git/acme",
        ] {
            assert_eq!(shown(path), "a file", "{path}");
        }
        // A file that the job does not have yet.
        assert_eq!(
            shown("May I add billing_acme.py, README.md and check.test.ts:3?"),
            "May I add a file, a file and a file?"
        );
        // Words stay as they are.
        for text in [
            "Should the code use Node.js 20.1 and/or 1.5/2?\n\n- (yes)  - \"no\"",
            "See https://example.test/pull/7.",
            "Next.js or next.js, e.g. in example.com?",
            "Is it ok: yes / no?",
            "",
        ] {
            assert_eq!(shown(text), text);
        }
        assert_eq!(unnamed(dir.path(), None, "the Makefile"), "the Makefile");
        assert_eq!(unnamed(dir.path(), None, "in a/b.rs"), "in a file");
    }

    #[test]
    fn what_broke_names_no_file_on_a_phone() {
        let entry = json!({"id":"held-a","kind":"held","job":"fix-readme.md","answers":[],
            "ask":"The check of “Fix readme.md” cannot run.",
            "why":"Nobody has begun. What broke: could not start command check_acme.py. \
                Spool tried 3 times by itself."});
        let shown = away(Path::new("nowhere"), &json!({"entries":[entry]}), true);
        let entry = &shown["entries"][0];
        assert_eq!(entry["ask"], "The check of “Fix readme.md” cannot run.");
        let why = "Nobody has begun. Your computer says what broke. Spool tried 3 times by itself.";
        assert_eq!(entry["why"], why);
    }

    #[test]
    fn no_kind_of_what_waits_names_a_file_on_a_phone() {
        // Whoever makes another kind gives it words in the table, so it is in here as well.
        let theirs = "Is src/acme.py, see /home/zoe/acme and acme/notes.md:3, or worker.py right";
        let broke = "cannot open /home/zoe/My acme notes/acme.py, says acme_check";
        for words in words::WORDS {
            let kind = words.of.split('.').next().unwrap();
            let why = match kind {
                "passing" => format!("{theirs}?{MISSION}/home/zoe/My acme notes/.spool/acme.json."),
                FAILING => format!("{theirs}?{BROKE}{broke}."),
                _ => format!("{theirs}?"),
            };
            let ways = words.answers.iter().map(|way| Answer {
                doing: Some("Working…".into()),
                ..Answer::new(way.id, theirs, &["cat", "acme.py"])
            });
            let entry = Entry {
                case: words.of,
                job: Some("fix-login".into()),
                cause: Some(broke.into()),
                failed: Some("cannot read /home/zoe/My acme notes/list".into()),
                answers: ways.collect(),
                text: Some(Field {
                    label: "Say something else",
                    then: "",
                    run: vec!["acme.py".into()],
                }),
                ..Entry::new(kind, "1", theirs, why)
            };
            let entry = entry.dress();
            let one_for_all = json!({"entries":[entry]});
            for reviewed in [true, false] {
                let shown = away(Path::new("nowhere"), &one_for_all, reviewed).to_string();
                for part in ["acme", "/home", "zoe", ".py", ".md", "\"run\""] {
                    assert!(!shown.contains(part), "{} says {part}: {shown}", words.of);
                }
            }
            // One question for several has only the words of the table.
            assert!(words.several.is_empty() || words::own(kind), "{}", words.of);
        }
    }

    #[test]
    fn a_phone_reads_which_project_it_is_about() {
        let shown = |kind: &str, ask: &str, page: &str| {
            let answers = [json!({"id":"open","label":"Open it","open":page})];
            let entry = json!({"id":"a","kind":kind,"ask":ask,"answers":answers});
            let shown = away(Path::new("nowhere"), &json!({"entries":[entry]}), true);
            shown["entries"][0]["ask"].as_str().unwrap().to_owned()
        };
        let page = "https://github.com/vercel/next.js/pull/7";
        assert_eq!(
            shown(
                "maintainer",
                "Go on with “Fix a/b.ts”, your request to vercel/next.js.",
                page
            ),
            "Go on with “Fix a file”, your request to vercel/next.js."
        );
        assert_eq!(
            shown("request", "@ada asked for it in vercel/next.js#7.", page),
            "@ada asked for it in vercel/next.js#7."
        );
        assert_eq!(
            shown(
                "request",
                "See vercel/next.js.",
                "https://github.com/a/b/issues/7"
            ),
            "See a file."
        );
        // What somebody else wrote is theirs, and Spool speaks of the computer it is on.
        let mac = |kind| shown(kind, "Does it start on this Mac?", page);
        assert_eq!(mac("maintainer"), "Does it start on this Mac?");
        assert_eq!(mac("mac"), "Does it start on your Mac?");
        assert_eq!(
            shown(SCRIPT, "Keep your own usage.py?", ""),
            "Keep your own file?"
        );
    }

    #[test]
    fn choices_that_name_files_are_left_to_the_computer() {
        let choose = |labels: [&str; 3]| {
            let answer = |(n, label): (usize, &&str)| Answer::new(&n.to_string(), label, &["a"]);
            let answers: Vec<_> = labels.iter().enumerate().map(answer).collect();
            let entry =
                json!({"id":"question-a","kind":"question","ask":"Which one?","answers":answers});
            let shown = away(Path::new("nowhere"), &json!({"entries":[entry]}), true);
            let answers = shown["entries"][0]["answers"].as_array().unwrap().clone();
            let row = |answer: Value| {
                (
                    answer["label"].as_str().unwrap().to_owned(),
                    answer["away"] == true,
                )
            };
            answers.into_iter().map(row).collect::<Vec<_>>()
        };
        let row = |label: &str, away| (label.to_owned(), away);
        let pages = ["/login", "/signin", "Neither"];
        assert_eq!(choose(pages), pages.map(|page| row(page, true)));
        // Who reads "a file" twice cannot tell which is which.
        assert_eq!(
            choose(["src/a.rs", "src/b.rs", "Neither"]),
            [
                row("a file", false),
                row("a file", false),
                row("Neither", true)
            ]
        );
        assert_eq!(
            choose(["src/a.rs", "Both", "Neither"]),
            [row("a file", true), row("Both", true), row("Neither", true)]
        );
    }

    #[test]
    fn whoever_is_elsewhere_reads_of_their_own_computer() {
        let entry = json!({"id":"signin-a","kind":"signin","ask":"Sign in to A on this computer.",
            "why":"Allow it on this Mac.","answers":[]});
        let mut question = entry.clone();
        question["kind"] = json!("question");
        let done = json!([{"id":"b","says":"B works again on this computer.","at":1}]);
        let list = json!({"entries":[entry,question],"done":done,"always":[]});
        let shown = away(Path::new("nowhere"), &list, true);
        let [entry, question] = [0, 1].map(|n| &shown["entries"][n]);
        assert_eq!(entry["ask"], "Sign in to A on your computer.");
        assert_eq!(entry["why"], "Allow it on your Mac.");
        assert_eq!(shown["done"][0]["says"], "B works again on your computer.");
        // An agent's words stay its own.
        assert_eq!(question["ask"], "Sign in to A on this computer.");
    }

    #[test]
    fn what_is_due_within_the_hour_comes_before_what_most_jobs_wait_for() {
        let entry = |key: &str, waiting, since, due| Entry {
            waiting,
            since,
            due,
            ..Entry::new(HELD, key, "", "")
        };
        let at = 100_000;
        let mut all = [
            entry("late", 0, Some(1), Some(at + 2 * HOUR)),
            entry("new", 1, Some(9), None),
            entry("old", 1, Some(2), None),
            entry("soon", 0, Some(9), Some(at + HOUR)),
            entry("over", 0, Some(9), Some(at - 5)),
            entry("many", 7, Some(9), None),
        ];
        all.sort_by_key(|entry| entry.order(at));
        let order = all.map(|entry| entry.id.trim_start_matches("held-").to_owned());
        assert_eq!(order, ["over", "soon", "many", "old", "new", "late"]);
    }

    #[test]
    fn a_person_reads_what_to_type_for_each_answer() {
        let report = json!({"as_of":1000,"entries":[
            {"id":"held-one","kind":"held","job":"one","ask":"Try this job again?","why":"It broke.",
                "waiting":1,"since":400,"answers":[
                    {"id":"retry","label":"Try again","run":["queue","retry","one"],"away":true},
                    {"id":"open","label":"Look","open":"job","run":["trace","q-one"],"away":false}]},
            {"id":"question-1","kind":"question","from":"builder","ask":"Which?\nI like one.",
                "why":"It goes on.","waiting":0,"since":1000,"answers":[],
                "text":{"label":"Answer"}},
            {"id":"signin-a","kind":"signin","ask":"Sign in to A.","why":"It ends.","waiting":0,
                "due":4600,"failed":"it still does not work","answers":[{"id":"done",
                    "label":"I did","run":["access"],"away":true}]},
            {"id":"signin-b","kind":"signin","ask":"Sign in to B.","why":"It ended.","waiting":0,
                "doing":{"says":"Checking…","since":990},"answers":[{"id":"done",
                    "label":"I did","run":["access"],"away":true}]}],
            "done":[{"id":"signin-c","says":"C works again.","at":990}],
            "always":[{"kind":"held","says":"Try again.","on":false},
                {"kind":"script","says":"Keep the scripts.","on":true}]});
        let told = "\
C works again.

Try this job again?
  It broke.
  job one, for 10m 0s, 1 job waits
    Try again  spool inbox answer held-one 1
    Look       spool trace q-one

Which?
  I like one.
  It goes on.
  from builder
    Answer  spool inbox answer question-1 \"…\"

Sign in to A.
  It ends.
  due in 1h 0m
  Last try: it still does not work
    I did  spool inbox answer signin-a 1

Sign in to B.
  It ended.
    Checking…

Spool does this by itself, until you say:
  spool inbox always script --off  Keep the scripts.
";
        assert_eq!(text(&report), told);
        // Asked for alone, the list has what a person turned off, too.
        let told = "\
Spool does this by itself, until you say:
  spool inbox always script --off  Keep the scripts.

You are asked about this, until you say:
  spool inbox always held  Try again.
";
        assert_eq!(text(&json!({"always":report["always"]})), told);
        let none = json!({"entries":[],"always":[]});
        assert_eq!(text(&none), "Nothing needs you.\n\n");
        assert_eq!(text(&json!({"answered":["a","b"]})), "Answered: 2.\n");
        let one = json!({"answered":["a"],"sent":"No","says":"You left it."});
        assert_eq!(text(&one), "Your answer: “No”\nYou left it.\n");
    }

    #[test]
    fn an_older_book_without_undo_still_loads() {
        let book: Book = serde_json::from_value(json!({
            "questions":{},
            "always":[],
            "gone":{},
            "tries":{},
            "runs":{"signin-c":["done","C works again.",1]}
        }))
        .unwrap();
        assert!(book.undo.is_empty());
        assert_eq!(book.runs["signin-c"].1, "C works again.");
        let saved = serde_json::to_value(&book).unwrap();
        assert!(saved.get("undo").is_none(), "{saved}");
        assert_eq!(saved["runs"]["signin-c"][0], "done");
    }
}
