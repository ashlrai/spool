//! What a leader does, beside what it says. Each step is a command that exists
//! anyway, so it can do nothing that a person could not type, and what it may do
//! stands in one table. A file keeps who did what and why, and takes nothing out.
use super::*;
use crate::{
    queue::{self, open_receipt},
    store::lock_within,
};
use std::{io::Write as _, path::PathBuf, time::Duration};

/// Where the name of a job, an agent or an area goes.
const TO: &str = "TO";
const MOST: usize = 8;
/// After that, nobody wants an old step any more.
const DAY: u64 = 24 * HOUR;
const HOUR: u64 = 3600;
/// So many steps stand in a later turn, of those without a result and of those that
/// went otherwise. And so long somebody still learns from them.
const LEARNS: usize = 8;
const WEEK: u64 = 7 * DAY;
/// Whoever writes down a step takes some milliseconds for it.
const PATIENCE: Duration = Duration::from_secs(5);

const LOOP_PAUSE: &str = "loop_pause";
const LOOP_CONTINUE: &str = "loop_continue";

const IDEA: &str = "idea";

/// Whether an improvement loop has worked here, which reads ideas.
pub(super) fn looped(state: &Path) -> bool {
    state.join("improve/main/progress.json").is_file()
}

/// The ways for work that no step can hand in. A person has to say its files, check and budget.
const WORK: &str = " No step adds a job. When the person wants work done and nothing does it yet, say which way fits, \
     with its command. One job: spool queue add mission.json --id NAME. Steps that build on each other: \
     spool queue advance plan.json --id NAME --enqueue. A big task, such as a new feature or a rename in many files: up to 32 \
     jobs that depend on each other and run side by side, spool queue add plan.json --limits limits.json --id NAME, see \
     spool docs advance#a-big-task-as-jobs-that-depend-on-each-other.";

struct Can {
    what: &'static str,
    /// What it is about: a job, an agent or an area. Nothing, if it is about all.
    of: &'static str,
    /// Whether it needs words, which the command reads from stdin.
    text: bool,
    run: &'static [&'static str],
    /// What it does, for the model.
    does: &'static str,
    /// The same for people, before and after.
    says: [&'static str; 2],
    /// The step that takes it back.
    back: Option<&'static str>,
}

#[rustfmt::skip]
const CAN: [Can; 17] = [
    Can { what: "pause", of: "", text: false, run: &["queue", "pause"], back: Some("resume"),
        does: "start no new jobs, those that run may finish", says: ["Pause the queue", "Paused the queue"] },
    Can { what: "resume", of: "", text: false, run: &["queue", "resume"], back: Some("pause"),
        does: "allow new jobs again", says: ["Allow new jobs again", "Allowed new jobs again"] },
    Can { what: "stop", of: "", text: false, run: &["queue", "stop"], back: None,
        does: "end the shift once the jobs that run are done", says: ["End the shift after the jobs that run", "The shift ends after the jobs that run"] },
    Can { what: "off", of: "agent", text: false, run: &["pool", "--off", TO], back: Some("on"),
        does: "give this agent no new jobs", says: ["Turn TO off", "Turned TO off"] },
    Can { what: "on", of: "agent", text: false, run: &["pool", "--on", TO], back: Some("off"),
        does: "give this agent jobs again", says: ["Turn TO on", "Turned TO on"] },
    Can { what: "retry", of: "job", text: false, run: &["queue", "retry", TO], back: None,
        does: "put a held job back in line, or a cancelled one that had not begun", says: ["Put TO back in line", "Put TO back in line"] },
    Can { what: "cancel", of: "job", text: false, run: &["queue", "cancel", TO], back: Some("retry"),
        does: "cancel a job, also while its agent works", says: ["Cancel TO", "Cancelled TO"] },
    Can { what: "first", of: "job", text: false, run: &["queue", "first", TO], back: Some("not_first"),
        does: "put a job that waits before all others", says: ["Put TO first in line", "Put TO first in line"] },
    Can { what: "not_first", of: "job", text: false, run: &["queue", "first", TO, "--back"], back: Some("first"),
        does: "put such a job back where it was in line", says: ["Put TO back where it was in line", "Put TO back where it was in line"] },
    Can { what: "again", of: "", text: false, run: &["queue", "again"], back: None,
        does: "start a shift or an improvement loop again that ended without being told to", says: ["Start again what ended by itself", "Started again what ended by itself"] },
    Can { what: LOOP_PAUSE, of: "", text: false, run: &["improve", "pause"], back: Some(LOOP_CONTINUE),
        does: "let the improvement loop begin nothing new, what it has begun is finished", says: ["Pause the improvement loop", "Paused the improvement loop"] },
    Can { what: LOOP_CONTINUE, of: "", text: false, run: &["improve", "continue"], back: Some(LOOP_PAUSE),
        does: "let the improvement loop begin new work again", says: ["Let the improvement loop go on", "The improvement loop goes on"] },
    Can { what: "note", of: "job", text: true, run: &["queue", "note", TO], back: None,
        does: "send text to an unfinished job, all its later calls get it", says: ["Tell TO", "Told TO"] },
    Can { what: IDEA, of: "area", text: true, run: &["improve", "idea", TO], back: None,
        does: "put text first in line as work for this area of the improvement loop. Leave to out if you do not know the area or if it needs several, and an agent finds or splits it", says: ["Give TO an idea", "Gave TO an idea"] },
    Can { what: "refresh", of: "", text: false, run: &["status", "--refresh", "--live"], back: None,
        does: "read all limits and check all agents again", says: ["Read all limits and check all agents", "Read all limits and checked all agents"] },
    Can { what: "answer", of: "question", text: true, run: &[], back: Some("reopen"),
        does: "answer the question that this job asked, as the note it gets today", says: ["Answer TO", "Answered TO"] },
    Can { what: "reopen", of: "question", text: false, run: &[], back: None,
        does: "ask the person that question again, and tell the job that the answer no longer holds", says: ["Ask again about TO", "Asked again about TO"] },
];

fn can(what: &str) -> Option<&'static Can> {
    CAN.iter().find(|can| can.what == what)
}

/// One thing to do, as a model writes it.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Step {
    #[serde(rename = "do")]
    pub what: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    pub why: String,
    /// What it should bring, to compare with later.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    expect: String,
}

impl Step {
    /// The map names a job `job:fix`, so a model writes that here too.
    fn plain(mut self) -> Self {
        let of = can(&self.what).map_or("", |can| can.of);
        let name = self.to.strip_prefix(of).and_then(|to| to.strip_prefix(':'));
        if let Some(name) = name.filter(|_| !of.is_empty()) {
            self.to = name.into();
        }
        self
    }

    pub fn fits(&self) -> bool {
        let short = |text: &str, most| text.len() <= most && !text.chars().any(char::is_control);
        let about = self.what.len() + self.to.len();
        about <= 200 && short(&self.why, 600) && short(&self.expect, 600) && self.text.len() <= 2000
    }

    /// The command for it, or why there is none.
    fn command(&self, pool: &Pool, state: &Path) -> Result<(Vec<String>, Option<String>)> {
        let can = can(&self.what).with_context(|| format!("there is no step {}", self.what))?;
        if can.of.is_empty() {
            ensure!(
                self.to.is_empty(),
                "{} is about nothing of its own",
                self.what
            );
        } else if !(can.what == IDEA && self.to.is_empty()) {
            identifier(&self.to)?;
            ensure!(!self.to.starts_with('-'), "this is no name");
        }
        if can.of == "agent" {
            ensure!(
                pool.resources.contains_key(&self.to),
                "there is no agent {}",
                self.to
            );
        }
        ensure!(
            can.text != self.text.trim().is_empty(),
            "a note, an idea and an answer need text, and nothing else has some"
        );
        if can.what == IDEA {
            // `improve idea` keeps one for a loop to come. Nobody would hear that none comes.
            ensure!(
                looped(state),
                "there is no improvement loop here, so nobody would read it. Make a job of it \
                 with `spool queue add`"
            );
        }
        if [LOOP_PAUSE, LOOP_CONTINUE].contains(&can.what) {
            ensure!(
                state.join("improve").join("main").is_dir(),
                "there is no improvement loop here"
            );
        }
        if matches!(self.what.as_str(), "answer" | "reopen") {
            return Ok((vec![], can.text.then(|| self.text.clone())));
        }
        let run = can.run.iter().map(|word| word.replace(TO, &self.to));
        // An idea can do without the name of an area.
        let run = run.filter(|word| !word.is_empty());
        Ok((run.collect(), can.text.then(|| self.text.clone())))
    }

    /// Whether that is so already. Then the step changes nothing, and a way back would take away
    /// what somebody else wanted.
    fn stands(&self, state: &Path) -> bool {
        let paused = |of: &str| state.join(of).join("paused").exists();
        let off = || Ledger::load(state).is_ok_and(|ledger| ledger.off.contains(&self.to));
        match self.what.as_str() {
            "off" => off(),
            "on" => !off(),
            "pause" => paused("queue"),
            "resume" => !paused("queue"),
            LOOP_PAUSE => paused("improve/main"),
            LOOP_CONTINUE => !paused("improve/main"),
            "first" => queue::is_first(state, &self.to),
            "again" => crate::again::none(state),
            _ => false,
        }
    }

    /// Why only a person decides it: it can cost money, or nobody can take it back. Or
    /// nobody is there, and then all work would wait until somebody is.
    fn asks(&self, pool: &Pool, state: &Path, alone: bool) -> Option<&'static str> {
        let agent = pool.resources.get(&self.to);
        match self.what.as_str() {
            "on" if agent.is_some_and(|r| pool.groups[&r.group].billing == "api") => {
                Some("Each of its calls costs money.")
            }
            "pause" | "stop" if alone => Some("Then nothing works until you start it again."),
            "cancel" if !queue::can_return(state, &self.to) => Some("It cannot be put back."),
            _ => None,
        }
    }

    /// Whether its way back still leads anywhere. An agent can begin the job at any time.
    fn returns(&self, state: &Path) -> bool {
        match self.what.as_str() {
            "cancel" => queue::can_return(state, &self.to),
            "first" | "not_first" => queue::in_line(state, &self.to),
            _ => true,
        }
    }
}

/// What a later turn says about a step.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Seen {
    step: String,
    as_expected: bool,
    says: String,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    /// Waits for a person.
    Offered,
    /// It began. When this is all, Spool ended before it knew more.
    Began,
    Done,
    Failed,
    Undone,
}

impl Seen {
    pub fn fits(&self) -> bool {
        self.step.len() <= 200
            && !self.says.trim().is_empty()
            && self.says.len() <= 600
            && !self.says.chars().any(char::is_control)
    }
}

/// What came of a step, as a later turn saw it.
#[derive(Clone, Deserialize, Serialize)]
struct Came {
    at: u64,
    as_expected: bool,
    says: String,
    /// Whether others' words were in what that turn read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    quoted: bool,
}

/// A step and what became of it. The last line of a step counts.
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Row {
    /// The turn and its number in it.
    pub id: String,
    pub n: usize,
    pub at: u64,
    /// Who wanted it: the model, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by: Option<String>,
    #[serde(flatten)]
    pub step: Step,
    pub says: String,
    state: State,
    /// Why it waits for a person, although the leader may act.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<String>,
    /// Whether others' words were in what the model read, so they can be in its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    quoted: bool,
    /// Why it did not work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
    /// Whether it can be taken back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    undo: bool,
    /// Whether it was so before, and the step changed nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    already: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    came: Option<Came>,
}

impl Row {
    pub(crate) fn map_facts(&self) -> Value {
        let said = json!({"text":self.step.text,"why":self.step.why,"expect":self.step.expect});
        let mut facts = json!({
            "at":self.at,"state":self.state,"action":can(&self.step.what).map(|c| c.what),
            "failed":self.failed,
        });
        if let Some(came) = &self.came {
            facts["as_expected"] = json!(came.as_expected);
            if !came.quoted {
                facts["came"] = json!(came.says);
            }
        }
        if self.quoted {
            facts["said"] = said;
        } else {
            facts
                .as_object_mut()
                .expect("facts")
                .extend(said.as_object().expect("words").clone());
        }
        facts
    }

    pub(crate) fn map_target(&self) -> Option<(&'static str, &str)> {
        let kind = can(&self.step.what)?.of;
        matches!(kind, "agent" | "job").then_some((kind, self.step.to.as_str()))
    }
}

fn file(state: &Path) -> PathBuf {
    state.join("leader").join("decisions.jsonl")
}

fn note(state: &Path, row: &mut Row, now_is: State) -> Result<()> {
    mark(state, row, now_is);
    keep(state, row)
}

fn mark(state: &Path, row: &mut Row, now_is: State) {
    row.state = now_is;
    row.at = now();
    let can = can(&row.step.what);
    let done = matches!(now_is, State::Done | State::Undone);
    row.says = can.map_or("", |can| can.says[usize::from(done)]).replace(
        TO,
        if row.step.to.is_empty() {
            "the loop"
        } else {
            &row.step.to
        },
    );
    // What a person said yes to can be final, and then nothing offers to undo it.
    row.undo = now_is == State::Done
        && row.asks.is_none()
        && !row.already
        && can.is_some_and(|can| can.back.is_some())
        && row.step.returns(state);
    if now_is == State::Done && row.already {
        match row.step.what.as_str() {
            "again" => row.says = "Started nothing, because nothing ended by itself".into(),
            _ => row.says += ", as it was already",
        }
    }
}

/// Nobody else writes down a step meanwhile. Whoever has this takes no other lock and
/// starts nothing, so nobody waits for it for long.
fn hold(state: &Path) -> Result<fs::File> {
    let file = file(state);
    fs::create_dir_all(file.parent().context("state folder")?)?;
    lock_within(&file.with_extension("lock"), PATIENCE)
}

fn keep(state: &Path, row: &Row) -> Result<()> {
    let _guard = hold(state)?;
    write(state, row)
}

/// The caller has the lock.
fn write(state: &Path, row: &Row) -> Result<()> {
    let mut out = fs::File::options()
        .create(true)
        .append(true)
        .open(file(state))?;
    // One write, so a reader never sees half a line of it.
    out.write_all(format!("{}\n", serde_json::to_string(row)?).as_bytes())?;
    Ok(out.sync_all()?)
}

/// Every step of these turns, as it stands now.
pub(crate) fn rows(state: &Path) -> Map<Row> {
    let Ok(text) = open_receipt(&file(state)).and_then(|f| Ok(std::io::read_to_string(f)?)) else {
        return Map::new();
    };
    let rows = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Row>(line).ok());
    rows.map(|row| (row.id.clone(), row)).collect()
}

pub(super) fn of<'a>(rows: &'a Map<Row>, turn: &str) -> Vec<&'a Row> {
    let own = |n: usize| rows.get(&format!("{turn}.{n}"));
    (1..=MOST).map_while(own).collect()
}

/// The same for a person who looks at them later, with a way back only where there still is one.
pub(super) fn shown(state: &Path, rows: &Map<Row>, turn: &str) -> Vec<Row> {
    let own = of(rows, turn).into_iter().cloned();
    own.map(|row| Row {
        undo: row.undo && row.step.returns(state),
        ..row
    })
    .collect()
}

fn carry_out(pool: &Pool, state: &Path, path: &Path, row: &mut Row) -> Result<()> {
    row.already = row.step.stands(state);
    note(state, row, State::Began)?;
    finish(pool, state, path, row)
}

/// Do what was written down as begun, and write down how it ended.
fn finish(pool: &Pool, state: &Path, path: &Path, row: &mut Row) -> Result<()> {
    let done = row
        .step
        .command(pool, state)
        .and_then(|(_, text)| match row.step.what.as_str() {
            "answer" => inbox::answered(state, path, &row.step.to, text.as_deref().unwrap_or("")),
            "reopen" => inbox::reopen(state, path, &row.step.to),
            _ => {
                let (run, text) = row.step.command(pool, state)?;
                inbox::spool(path, &run, text)
            }
        });
    row.failed = done.as_ref().err().map(ToString::to_string);
    note(
        state,
        row,
        if done.is_ok() {
            State::Done
        } else {
            State::Failed
        },
    )
}

/// What may happen without a person.
#[derive(Clone, Copy, Default)]
pub(super) struct May {
    /// Whether steps happen at once.
    pub act: bool,
    /// Whether it read what others wrote. Then they do not.
    pub quoted: bool,
    /// Whether nobody asked, so perhaps nobody is there.
    pub alone: bool,
}

/// Do these steps, or offer them to a person. A turn that goes on after a crash does
/// nothing twice, and one that read what others wrote does nothing by itself. Nor does
/// one with a step that nobody can read, because the others can depend on that.
pub(super) fn take(
    (pool, state, path): (&Pool, &Path, &Path),
    turn: &str,
    by: Option<&str>,
    steps: Vec<Option<Step>>,
    May { act, quoted, alone }: May,
) -> Result<()> {
    let known = rows(state);
    let act = act && steps.iter().all(Option::is_some);
    for (n, step) in steps.into_iter().take(MOST).enumerate() {
        let id = format!("{turn}.{}", n + 1);
        if known.contains_key(&id) {
            continue;
        }
        let read = step.is_some();
        let step = step.unwrap_or_default().plain();
        let mut row = Row {
            id,
            n: n + 1,
            at: 0,
            by: by.map(str::to_owned),
            says: String::new(),
            state: State::Offered,
            asks: step.asks(pool, state, alone).map(str::to_owned),
            quoted,
            failed: None,
            undo: false,
            already: false,
            came: None,
            step,
        };
        match row.step.command(pool, state) {
            Err(why) => {
                row.failed = Some(match read {
                    true => why.to_string(),
                    false => "Spool could not read this step".into(),
                });
                note(state, &mut row, State::Failed)?;
            }
            // An answer to the job that asked happens at once, even after reading
            // what others wrote. Every other step of that turn stays an offer.
            Ok(_) if row.step.what == "answer" && act && row.asks.is_none() => {
                carry_out(pool, state, path, &mut row)?
            }
            Ok(_) if !act || quoted || row.asks.is_some() => note(state, &mut row, State::Offered)?,
            Ok(_) => carry_out(pool, state, path, &mut row)?,
        }
    }
    Ok(())
}

/// What waits for a person: what the leader may not decide, and what it proposed in a turn
/// that nobody asked for. That one is not in the conversation, so nobody sees it there.
pub(crate) fn waiting(state: &Path) -> Vec<Row> {
    let mut rows: Vec<_> = rows(state).into_values().collect();
    rows.retain(|row| row.state == State::Offered && row.at + DAY > now());
    rows.retain(|row| row.asks.is_some() || apart(&row.id));
    rows
}

/// A turn that nobody asked for. It is a mission of its own, without a `lead.json`.
pub(crate) fn apart(id: &str) -> bool {
    [super::REPEATS, super::ASKS].iter().any(|f| of_turn(id, f))
}

fn of_turn(id: &str, family: &str) -> bool {
    id.strip_prefix(family)
        .is_some_and(|rest| rest.starts_with('-'))
}

/// A person does what was offered, or takes back what was done.
pub(super) fn press(
    (pool, state, path): (&Pool, &Path, &Path),
    turn: &str,
    n: usize,
    undo: bool,
) -> Result<Value> {
    let id = format!("{turn}.{n}");
    let find = || rows(state).remove(&id).context("there is no such step");
    let mut row = find()?;
    if undo {
        ensure!(row.undo, "this cannot be taken back");
        ensure!(
            row.step.returns(state),
            "its job has begun or ended meanwhile, so this cannot be taken back"
        );
        let back = can(&row.step.what)
            .and_then(|can| can.back)
            .context("no way back")?;
        let step = Step {
            what: back.into(),
            text: String::new(),
            ..row.step.clone()
        };
        if back == "reopen" {
            inbox::reopen(state, path, &step.to)?;
        } else {
            let (run, text) = step.command(pool, state)?;
            inbox::spool(path, &run, text)?;
        }
        note(state, &mut row, State::Undone)?;
    } else {
        // What a step says never changes, so all that looks elsewhere comes before the lock.
        let asks = row.step.asks(pool, state, false);
        let already = row.step.stands(state);
        // Somebody can press the same on another device right now. Only one of them finds
        // it open here, and the others see that it began.
        let held = hold(state)?;
        row = find()?;
        ensure!(
            row.state != State::Began,
            "this began already, and nobody knows yet how it ended"
        );
        ensure!(
            matches!(row.state, State::Offered | State::Failed),
            "this was done already"
        );
        // An offer can be old. A yes is only for what stood beside it.
        if let Some(asks) = asks.filter(|asks| row.asks.as_deref() != Some(asks)) {
            (row.asks, row.failed) = (Some(asks.into()), None);
            mark(state, &mut row, State::Offered);
            write(state, &row)?;
            anyhow::bail!(
                "nothing is done yet, because this has changed since it was offered: {asks} \
                 Do it once more if you still want it"
            );
        }
        row.already = already;
        mark(state, &mut row, State::Began);
        write(state, &row)?;
        drop(held);
        finish(pool, state, path, &mut row)?;
        if let Some(why) = &row.failed {
            anyhow::bail!("{why}");
        }
    }
    Ok(json!({"version":1,"step":row}))
}

/// What a turn hears of earlier steps: those done an hour ago or more whose result nobody
/// told yet, with what the map says now about what they touched, and those that went
/// otherwise. Words that others wrote, or that come from them, are not in it.
pub(super) fn earlier(pool: &Pool, state: &Path) -> Option<Value> {
    let at = now();
    let mut rows: Vec<_> = rows(state).into_values().collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.at));
    let told = |row: &Row| {
        let step = &row.step;
        let words = |text: &String| (!text.is_empty()).then(|| json!(text));
        let own = |text| words(text).filter(|_| !row.quoted);
        json!({"step":row.id,"do":step.what,"to":words(&step.to),"at":row.at,
            "why":own(&step.why),"expect":own(&step.expect)})
    };
    let open = rows.iter().filter(|row| {
        row.state == State::Done
            && row.came.is_none()
            && (HOUR..WEEK).contains(&(at - row.at.min(at)))
    });
    let open: Vec<_> = open.take(LEARNS).collect();
    let about = |row: &&Row| {
        let of = can(&row.step.what).map_or("", |can| can.of);
        let of = if of == "question" { "job" } else { of };
        (!of.is_empty()).then(|| format!("{of}:{}", row.step.to))
    };
    let questions: BTreeSet<_> = open.iter().filter_map(about).collect();
    let questions: Vec<_> = questions.into_iter().collect();
    let mut map = map::answer(pool, state, &questions, questions.len() * 1500);
    super::unquote(&mut map);
    let says = |question: String| {
        let answers = map["answers"].as_array().into_iter().flatten();
        let mut answers = answers.filter(|row| row["asked"] == *question);
        let mut thing = answers.next()?["things"][0].clone();
        // The step says what it is about, and that is no news.
        let known = ["id", "kind", "from", "links", "added_at"];
        thing
            .as_object_mut()?
            .retain(|key, _| !known.contains(&&**key));
        Some(thing)
    };
    let open = open.iter().map(|row| {
        let mut told = told(row);
        if let Some(now) = about(row).and_then(says) {
            told["now"] = now;
        }
        told
    });
    let otherwise = rows.iter().filter(|row| {
        let other = row.came.as_ref().is_some_and(|came| !came.as_expected);
        row.at + 4 * WEEK > at && (other || row.state == State::Undone)
    });
    let otherwise = otherwise.take(LEARNS).map(|row| {
        let mut told = told(row);
        let came = row.came.as_ref().filter(|came| !came.quoted);
        told["came"] = match (row.state, came) {
            (State::Undone, _) => json!("A person took it back."),
            (_, Some(came)) => json!(came.says),
            _ => json!("It went otherwise."),
        };
        told
    });
    let (open, otherwise): (Vec<_>, Vec<_>) = (open.collect(), otherwise.collect());
    let some = !open.is_empty() || !otherwise.is_empty();
    some.then(|| {
        let mut told = json!({"open":open,"otherwise":otherwise});
        show::trim(&mut told);
        told
    })
}

/// Keep what a turn says about the steps it was asked about.
pub(super) fn came(state: &Path, asked: &Value, seen: Vec<Seen>, quoted: bool) -> Result<()> {
    let asked = |id: &str| {
        let open = asked["open"].as_array().into_iter().flatten();
        open.into_iter().any(|row| row["step"] == *id)
    };
    let mut rows = rows(state);
    for seen in seen {
        let Some(row) = rows.get_mut(&seen.step).filter(|_| asked(&seen.step)) else {
            continue;
        };
        // Somebody may have said it or taken it back meanwhile.
        if row.came.is_none() && row.state == State::Done {
            row.came = Some(Came {
                at: now(),
                as_expected: seen.as_expected,
                says: seen.says,
                quoted,
            });
            keep(state, row)?;
        }
    }
    Ok(())
}

/// How a turn says what came of earlier steps.
pub(super) const LEARN: &str = " steps.open in fleet.json holds what you did an hour ago or more, what it should bring, and in now \
     what Spool's map says today about what it touched. For each whose result you can tell from fleet.json, add to answer.json \
     came: a list of {\"step\":ID, \"as_expected\":true or false, \"says\":WHAT CAME OF IT IN ONE SENTENCE}. Leave out one that is \
     too early to tell. steps.otherwise holds what went otherwise or was taken back, so do not repeat it without a new reason.";

/// Answers that still stand, newest first. The list on Home comes from here alone.
pub(crate) fn answered(state: &Path) -> Vec<Value> {
    let mut rows: Vec<_> = rows(state).into_values().collect();
    rows.retain(|row| row.step.what == "answer" && row.state == State::Done);
    rows.sort_by_key(|row| std::cmp::Reverse(row.at));
    rows.into_iter()
        .take(8)
        .map(|row| {
            // Whoever may take it back has to see what was asked.
            let asked = inbox::asked(state, &row.step.to);
            json!({
                "id": row.id,
                "n": row.n,
                "says": asked.map_or(row.says, |asked| format!("Answered “{asked}”")),
                "text": row.step.text,
                "why": row.step.why,
                "undo": row.undo,
                "at": row.at,
            })
        })
        .collect()
}

/// What it may do, for the model. `free` is whether Spool does it at once, and `looped`
/// whether there is an improvement loop.
pub(super) fn told(free: bool, looped: bool) -> String {
    let mut text = String::from(
        " To do something, add do: a list of up to 8 steps, each {\"do\":NAME, \"to\":ID, \"text\":WORDS, \"why\":REASON, \
         \"expect\":WHAT IT SHOULD BRING}. to and text only where the step names them.",
    );
    text += if free {
        " Spool does them at once, in this order, right after your answer. So say in answer what you do, not that it is done. \
         Act when the person asks for it, or when the facts of Spool call for it and it is easy to take back."
    } else {
        " A person sees each as a button."
    };
    let has = |can: &&Can| looped || ![IDEA, LOOP_PAUSE, LOOP_CONTINUE].contains(&can.what);
    for can in CAN.iter().filter(has) {
        let of = if can.of.is_empty() {
            String::new()
        } else {
            format!(" to a {}", can.of)
        };
        let words = if can.text { " with text" } else { "" };
        text += &format!("\n- {}{of}{words}: {}", can.what, can.does);
    }
    text + "\n" + WORK.trim_start()
}
