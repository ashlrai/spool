mod handoff;
mod refresh;

use crate::{
    cores, credit, feedback,
    flow::places::{STANDS_BACK, WAITS_FOR_QUICKER},
    hands, health,
    inbox::Question,
    models::{
        name,
        pick::{self, Pick},
    },
    outcomes::Costs,
    pace,
    queue::{
        Queue,
        notes::{MAX_NOTES, Note},
    },
    rests, sandbox, sign_ins,
    spec::*,
    storage::{self, NO_ROOM},
    store::*,
    trace::{long, many},
    transport::{invoke, worker},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    path::Path,
    sync::{Arc, Mutex, PoisonError, Weak, mpsc},
    thread,
    time::{Duration, Instant},
};

/// What a worker says when it has no answer, and where it got stuck.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    version: u8,
    status: String,
    #[serde(default)]
    pub(crate) stage: Option<String>,
    /// When the limit that stopped it starts over.
    #[serde(default)]
    pub(crate) resets_at: Option<u64>,
    /// Whether only its model is at that limit, and not its account.
    #[serde(default)]
    pub(crate) of: Option<Of>,
    /// The files as its agent left them, if Spool asked for that.
    #[serde(default, deserialize_with = "crate::spec::unique_map")]
    unfinished: Edits,
}

type Edits = Map<Option<String>>;

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Of {
    Model,
}

enum Dispatch<'a> {
    Readers {
        writer: &'a String,
        checked: &'a mut Map<health::Observation>,
    },
    Writer {
        action: &'a str,
        handoff: Option<serde_json::Value>,
    },
}

#[derive(Clone, Copy)]
pub(crate) struct Attempt<'a> {
    pub(crate) dir: &'a Path,
    pub(crate) step: u8,
    // Only an active queue consumer can pause a dispatch. Direct runs and
    // batches in the same pool are independent, even with similar run IDs.
    queue: Option<&'a Queue<'a>>,
    // Only an explicitly focused leader turn has revocable mailbox input.
    authorize: Option<TurnAuthorization<'a>>,
}

impl Attempt<'_> {
    fn recheck(&self) -> Result<()> {
        if let Some(check) = self.authorize {
            check()?;
        }
        Ok(())
    }

    /// Whether the last tenth of a plan is not for this job.
    fn leaves_last(&self, rec: &Record) -> bool {
        let job = self.queue.zip(rec.id.strip_prefix("q-"));
        rec.units == 0
            && job.is_some_and(|(queue, id)| queue.get(id).is_ok_and(|job| job.leaves_last()))
    }

    /// Read these right before building a request, so a note written during
    /// one call reaches the next. Only queue jobs can receive them.
    fn notes(&self, rec: &Record) -> Result<Vec<Note>> {
        match (self.queue, rec.id.strip_prefix("q-")) {
            (Some(queue), Some(job)) => queue.notes(job),
            _ => Ok(vec![]),
        }
    }

    fn checkpoint_requested(&self) -> Result<bool> {
        let Some(queue) = self.queue else {
            return Ok(false);
        };
        let run = self.dir.file_name().and_then(|name| name.to_str());
        let dropped = run
            .and_then(|run| queue.wish(run))
            .is_some_and(|w| w.exists());
        Ok(dropped || queue.checkpoint_requested()?)
    }

    /// Before an agent is asked. Outside of a shift nothing else counts how many are.
    fn take_turn(&self, run: &str) -> Result<()> {
        match self.queue {
            Some(queue) => queue.take_turn(run, || self.checkpoint_requested()),
            None => Ok(()),
        }
    }

    /// How long to wait for a writer that has no place just now. Another job
    /// can take it while an answer of this one is checked. Its next place is
    /// worth about as much time as that answer took.
    fn patience(&self, rec: &Record, writer: &str) -> Duration {
        let mut answers = rec
            .events
            .iter()
            .rev()
            .filter(|e| e["event"] == "reply" && e["detail"]["worker"] == writer);
        let last = self.queue.and(answers.next());
        let ms = last.and_then(|e| e["detail"]["elapsed_ms"].as_u64());
        Duration::from_millis(ms.unwrap_or(0))
    }

    fn pause_if_requested(&self, rec: &mut Record, role: &str) -> Result<bool> {
        if !self.checkpoint_requested()? {
            return Ok(false);
        }
        rec.status = "paused".into();
        rec.event(
            self.dir,
            "paused",
            json!({"step":self.step,"role":role,"reason":"checkpoint_requested"}),
        )?;
        Ok(true)
    }
}

/// What one request carries when it fits.
#[derive(Clone, Copy, Default)]
struct Extra<'a> {
    notes: &'a [Note],
    /// The change that was sent back.
    patch: bool,
}

/// Which of these one request carries. Kept with the dispatch it describes.
#[derive(Default)]
struct Delivery {
    sent: Vec<u8>,
    omitted: Vec<u8>,
    // None when no change was sent back.
    patch: Option<bool>,
}

/// None of it may cost a job its only usable agent. Send all that fits and
/// record the rest. The oldest notes go first, then the earlier change.
fn with_extra<T>(
    mission: &Mission,
    notes: &[Note],
    build: impl Fn(Extra) -> Result<T>,
) -> Result<(T, Delivery)> {
    let ids = |notes: &[Note]| notes.iter().map(|note| note.id).collect();
    let earlier = mission.revision.as_ref();
    let patch = earlier.is_some_and(|revision| !revision.patch.is_empty());
    let mut extra = Extra { notes, patch };
    loop {
        match build(extra) {
            Ok(request) => {
                let delivery = Delivery {
                    sent: ids(extra.notes),
                    omitted: ids(&notes[..notes.len() - extra.notes.len()]),
                    patch: patch.then_some(extra.patch),
                };
                return Ok((request, delivery));
            }
            Err(_) if !extra.notes.is_empty() => extra.notes = &extra.notes[1..],
            Err(_) if extra.patch => {
                extra = Extra {
                    notes,
                    patch: false,
                }
            }
            Err(error) => return Err(error),
        }
    }
}

/// Notes extend the goal because both are the operator's own words. Adapters
/// show models the goal as the task but label feedback and briefs as data, and
/// a starter kit's older adapter would drop a field it does not know.
fn goal<'a>(mission: &'a Mission, last_time: &str, extra: Extra) -> Cow<'a, str> {
    let asked = mission.asked(extra.patch);
    if extra.notes.is_empty() && last_time.is_empty() {
        return asked;
    }
    let mut goal = format!("{asked}{last_time}");
    if !extra.notes.is_empty() {
        goal.push_str(
            "\n\nNotes the operator added after this job was queued, oldest first. \
             Follow them within the goal, writable files and reply format:",
        );
    }
    for note in extra.notes {
        goal.push_str("\n- ");
        goal.push_str(&note.text.replace('\n', "\n  "));
    }
    Cow::Owned(goal)
}

const NO_PROPOSAL: &str = "The worker did not return a usable proposal.";
const NO_EDITS: &str = "The proposal did not include any edits.";
const CUT: &str = "The answer was cut off, because it was longer than --max-tokens allows.";
const FULL: &str = "The files and the answer together did not fit into the context of this model. \
                    Its server needs a larger one, or the job fewer files.";
const REFUSED: &str = "The model refused to answer.";
const GIVEN_UP: &str = "The other computer that shares this queue can be at this job by now, so \
                        the call was ended.";

enum Outcome {
    /// What it did, and maybe a question with what it wrote before that.
    Reply(Reply, Option<(Question, String)>),
    /// It did nothing yet, because it needs a person first.
    Asked(Question),
    /// Its limit is reached, and maybe until when, or only the one of its model.
    QuotaPaused(Option<u64>, Option<Of>),
    /// It ended without an answer, and how. Another agent can go on.
    Rejected(&'static str, Option<(&'static str, String)>),
    /// Its agent may still work, and where it got stuck.
    Unknown(anyhow::Error, Option<String>),
}

impl Outcome {
    /// Whether its provider took the sign-in, if this shows it. Text that is no
    /// proposal does not, because it can be the tool that asks to sign in.
    fn signed_in(&self) -> Option<bool> {
        match self {
            Self::Reply(..)
            | Self::Asked(_)
            | Self::QuotaPaused(..)
            | Self::Rejected("edit_rejected", _) => Some(true),
            Self::Rejected(_, Some(("stage", stage))) if stage == "signed_out" => Some(false),
            // It read the files and changed none.
            Self::Rejected(_, Some(("said", _))) => Some(true),
            _ => None,
        }
    }

    /// Whether its worker gave an answer. None if this says nothing about it.
    fn answered(&self) -> Option<bool> {
        match self {
            Self::Reply(..) | Self::Asked(_) | Self::Rejected("edit_rejected", _) => Some(true),
            Self::Rejected(_, Some(("said", _))) => Some(true),
            // Somebody has to sign in, see `sign_ins`.
            Self::Rejected(..) if self.signed_in() == Some(false) => None,
            // This computer had no place for it.
            Self::Rejected("worker_stopped", Some(("not_started", _))) => None,
            Self::Rejected("worker_stopped", _) | Self::Unknown(..) => Some(false),
            _ => None,
        }
    }

    /// Whether it stopped and nobody knows why, or its answer could not be read.
    fn unexplained(&self) -> bool {
        match self {
            Self::Rejected("worker_stopped", Some(("not_started", _))) => false,
            Self::Rejected("worker_stopped", Some(("stage", stage))) => !matches!(
                stage.as_str(),
                "deadline"
                    | "silent"
                    | "setup"
                    | "reply_size"
                    | "no_answer"
                    | "no_model"
                    | "no_connection"
                    | "signed_out"
            ),
            Self::Rejected("worker_stopped" | "dispatch_declined", _) => true,
            _ => false,
        }
    }
}

pub(crate) fn confirmed_pause(code: Option<i32>, raw: &[u8]) -> Option<Receipt> {
    receipt(raw, "quota_paused").filter(|_| code == Some(75))
}

fn accepts_decline(worker: &Resource, account: &Group) -> bool {
    // Only the enrolled subscription launcher implements this preflight.
    let flags = [
        "devin",
        "--allow-remote",
        "--devin-included",
        "--decline-events",
    ];
    account.billing == "subscription"
        && flags
            .iter()
            .all(|flag| worker.command.iter().any(|arg| arg == flag))
}

pub(crate) fn receipt(raw: &[u8], status: &str) -> Option<Receipt> {
    let said: Receipt = crate::transport::object(raw)?;
    let ended = matches!(status, "quota_paused" | "worker_stopped");
    let short = raw.len() <= 256 || ended && !said.unfinished.is_empty();
    let known = said.stage.as_deref().is_none_or(valid_stage);
    let paused = status == "quota_paused";
    let known = known && (paused || said.resets_at.is_none() && said.of.is_none());
    (said.version == 1 && said.status == status && known && short).then_some(said)
}

/// What the check of a mission said about some files.
pub(crate) struct Verdict {
    pub passed: bool,
    /// The hints that fit what it printed.
    pub hints: Vec<String>,
    /// How its program crashed, even if it passed when it ran again.
    pub crash: Option<&'static str>,
    /// The other computer that proved it.
    pub computer: Option<String>,
    /// The tests from before that fail with the change, though its proof passed.
    pub old: Vec<String>,
    /// What the check printed when it failed, for the person whose check it is. When a guard
    /// failed there is nothing here.
    pub said: Option<Vec<u8>>,
}

/// How one command of a check went, and what a `Verdict` says about it.
struct Tested {
    out: crate::transport::Output,
    crash: Option<&'static str>,
    computer: Option<String>,
}

impl Verdict {
    fn new(passed: bool, crash: Option<&'static str>) -> Self {
        Self {
            passed,
            hints: vec![],
            crash,
            computer: None,
            old: vec![],
            said: None,
        }
    }
}

pub struct Engine<'a> {
    pub pool: &'a Pool,
    pub state: &'a Path,
    pub permissions: &'a crate::Permissions,
    pub mission: &'a Mission,
    pub files: Map<String>,
    pub verifier: Map<String>,
    /// Whether any plan may take this job, once somebody has asked.
    pub plans: std::sync::OnceLock<bool>,
}

#[derive(Clone, Copy)]
struct Routing<'a> {
    ledger: &'a Ledger,
    active: Option<&'a Occupancy>,
    at: u64,
}

impl Routing<'_> {
    fn pace(self, pool: &Pool, action: &Action) -> pace::Pace {
        pace::action_with_occupancy(pool, self.ledger, self.at, action, self.active)
    }
}

/// An action that needs more than this many times as long as the best one goes
/// after the others. Closer than that, the usual order decides.
pub(crate) const SLOW: u64 = 2;

/// A call of this consumer: the accounts it holds, how long it runs and how
/// long such a call usually takes if that is known, in milliseconds.
pub(crate) struct Running {
    pub(crate) groups: Vec<String>,
    pub(crate) past: u64,
    pub(crate) usual: Option<u64>,
}

impl Running {
    /// A call that already took longer than usual may well take as long
    /// again, so nothing waits forever for one that hangs.
    fn left(&self) -> Option<u64> {
        self.usual
            .map(|usual| match usual.saturating_sub(self.past) {
                0 => self.past,
                left => left,
            })
    }
}

/// What a consumer knows about its own calls, and how many milliseconds of
/// work already wait for each account.
#[derive(Default)]
pub(crate) struct Desk {
    pub(crate) running: Vec<Running>,
    pub(crate) waiting: Map<u64>,
}

/// What `Engine::order` compares, the smallest first: what a plan would lose, whether the
/// computer is full, when the plan starts over and whether it costs extra. Then whether it
/// is another than the default, its units, and the time such work took there.
type Order = ((u8, bool, u64, bool), bool, u64, u64);

/// A job that waits for this account: the milliseconds of work it adds to it,
/// when to decide again at the latest, and why. And what that is for a place that stays empty.
pub(crate) struct Waits {
    pub(crate) group: String,
    pub(crate) work: u64,
    pub(crate) until: u64,
    pub(crate) why: String,
    pub(crate) idle: &'static str,
}

pub struct Choice {
    /// Why this action, in one sentence for the person who asks.
    pub why: String,
    pub learning: Option<serde_json::Value>,
    pub placement: Option<serde_json::Value>,
    /// Who does best at this kind of job alone. Each try after a failed check goes
    /// there first. Kept with the plan, so that a resume decides the same.
    pub best: Option<String>,
    /// And who comes next in that, for a job at which the best one failed.
    pub second: Option<String>,
    /// Nobody did this kind of job well yet, so such a try goes to who had none.
    pub unproven: bool,
    pub next_reset: Option<u64>,
    pub pace: Option<pace::Pace>,
    pub action: String,
    pub policy: String,
    pub excluded: Map<String>,
    pub observations: Map<health::Observation>,
}

/// Everyone an action asks, the writer last.
pub(crate) fn workers(action: &Action) -> impl Iterator<Item = &String> {
    action.readers.iter().chain([&action.writer])
}

/// What a person calls an action: the model of who works alone and how hard it thinks.
/// Its own name where nobody knows that, or where several work together.
pub(crate) fn called(pool: &Pool, id: &str, ledger: &Ledger) -> String {
    titled(pool, id, &name::fleet(pool, ledger))
}

fn titled(pool: &Pool, id: &str, fleet: &Map<serde_json::Value>) -> String {
    let action = &pool.actions[id];
    let row = &fleet[&action.writer];
    let known = action.readers.is_empty() && row["exact"] == true;
    let title = row["title"].as_str().filter(|_| known);
    title.unwrap_or(id).to_owned()
}

fn goes_before(who: &str, early: &str) -> String {
    format!("{who} goes first because the plan of {early} is used up before its reset anyway.")
}

/// The pool as the plan of a run has it, so that a resume asks the same models. One
/// that can no longer be asked is left out, and its worker goes on as the pool says.
pub(crate) fn planned<'a>(
    pool: &'a Pool,
    ledger: &Ledger,
    state: &Path,
    run: &str,
) -> Cow<'a, Pool> {
    let file = run_dir(state, run).map(|dir| dir.join("record.json"));
    let plan = file.and_then(|file| read::<Record>(&file)).ok();
    let picks = plan.and_then(|rec| rec.events.first().map(|e| e["detail"]["picks"].clone()));
    let picks = picks.and_then(|picks| serde_json::from_value::<Map<Pick>>(picks).ok());
    let mut planned = Cow::Borrowed(pool);
    if let Some(picks) = picks {
        for way in pick::open(pool, ledger, now()) {
            if way.pick.as_ref() == picks.get(way.worker) {
                way.take(planned.to_mut());
            }
        }
    }
    planned
}

/// Those who cannot take a job, without the ones that the pool has switched
/// off, unless the job asks for them by name.
pub fn left_out(pool: &Pool, m: &Mission, mut excluded: Map<String>) -> Map<String> {
    let counts = |key: &String| !pool.resources[key].disabled || m.allow_resources.contains(key);
    excluded.retain(|id, _| workers(&pool.actions[id]).all(counts));
    excluded
}

/// Why nobody can take a job, for the person who added it.
#[derive(Debug)]
pub(crate) struct NoEligibleAction(pub(crate) String);

impl std::fmt::Display for NoEligibleAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NoEligibleAction {}

// Only the required minimum request failed, before any dispatch. Optional
// history packing and later provider responses have their own paths.
#[derive(Clone, Debug)]
struct InputTooLarge {
    worker: String,
    role: &'static str,
    bytes: usize,
    limit: usize,
}

impl std::fmt::Display for InputTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "input too large for {}: {} requires {} bytes, limit {} bytes",
            self.worker, self.role, self.bytes, self.limit
        )
    }
}

impl std::error::Error for InputTooLarge {}

const INPUT_NOTE: &str = "Input too large on every considered route: ";
const INPUT_SPLIT: &str = ". Split into smaller jobs with the same checks.";

fn input_note(parts: &[(&str, usize, usize)]) -> String {
    let text = parts
        .iter()
        .map(|(role, bytes, limit)| {
            format!("{role} minimum request {bytes} bytes, largest rejected limit {limit} bytes")
        })
        .collect::<Vec<_>>()
        .join("; ");
    format!("{INPUT_NOTE}{text}{INPUT_SPLIT}")
}

/// All considered exclusions must be the typed size check. A limit at the
/// first rejecting worker is not a claim that the rest of its route is eligible.
fn size_note(on: &Map<String>, sizes: &Map<InputTooLarge>) -> Option<String> {
    if on.is_empty() || on.keys().any(|id| !sizes.contains_key(id)) {
        return None;
    }
    let parts: Vec<_> = ["reader", "writer"]
        .into_iter()
        .filter_map(|role| {
            on.keys()
                .map(|id| &sizes[id])
                .filter(|size| size.role == role)
                .max_by_key(|size| size.limit)
                .map(|size| (role, size.bytes, size.limit))
        })
        .collect();
    (!parts.is_empty()).then(|| input_note(&parts))
}

/// How the reasons of a job begin that waits for an agent.
pub(crate) const NOBODY: &str = "Nobody can take this job now.";

/// A compact status row exposes only the fixed diagnostic and numbers from
/// the existing receipt, never arbitrary worker names or other error text.
pub(crate) fn compact_input_size(why: &str) -> Option<String> {
    let mut lines = why.lines();
    if lines.next()? != NOBODY {
        return None;
    }
    let line = lines
        .next()?
        .strip_prefix(INPUT_NOTE)?
        .strip_suffix(INPUT_SPLIT)?;
    let mut parts: Vec<(&str, usize, usize)> = Vec::new();
    for part in line.split("; ") {
        let (role, rest) = part.split_once(" minimum request ")?;
        let (bytes, limit) = rest.split_once(" bytes, largest rejected limit ")?;
        let limit = limit.strip_suffix(" bytes")?;
        let bytes: usize = bytes.parse().ok()?;
        let limit: usize = limit.parse().ok()?;
        if !matches!(role, "reader" | "writer")
            || limit == 0
            || bytes <= limit
            || parts.iter().any(|(old, _, _)| *old == role)
        {
            return None;
        }
        parts.push((role, bytes, limit));
    }
    (!parts.is_empty() && parts.len() <= 2).then(|| input_note(&parts))
}

fn nobody(
    pool: &Pool,
    ledger: &Ledger,
    m: &Mission,
    files: &Map<String>,
    excluded: Map<String>,
    sizes: &Map<InputTooLarge>,
) -> String {
    let switch = "To switch one on, name it with spool pool --connect, or take \"disabled\" from \
                  it in pool.json.";
    if pool.resources.values().all(|r| r.disabled) {
        return format!("Every worker in the pool is switched off. {switch}");
    }
    let mut on = left_out(pool, m, excluded.clone());
    if on.is_empty() {
        on = excluded;
    }
    let mut text = NOBODY.to_owned();
    // A worker that is not among those that the job names says nothing about its size.
    let named = |key: &String| m.allow_resources.is_empty() || m.allow_resources.contains(key);
    let mut asked = on.clone();
    asked.retain(|id, _| workers(&pool.actions[id]).all(named));
    if let Some(note) = size_note(&asked, sizes) {
        text.push('\n');
        text.push_str(&note);
        if let Ok(Some(reason)) = InputSizes::too_large(pool, m, files) {
            text.push('\n');
            text.push_str(&reason);
        }
    }
    let (mut unread, mut paid) = (false, std::collections::BTreeSet::new());
    for (id, why) in &on {
        if crate::meter::asks(why).is_some_and(|asks| asks.ends_with(crate::meter::COSTS)) {
            paid.extend(workers(&pool.actions[id]).filter(|id| crate::agents::may_cost(pool, id)));
        }
        // The app knows them by these names.
        let why = crate::meter::plain(pool, ledger, why);
        unread |= (why.contains("nobody has read yet") || why.ends_with("could not be read"))
            && !why.contains("spool credit ");
        text += &format!("\n  {id}: {why}");
    }
    if text.contains("resource disabled") {
        text += &format!("\n{switch}");
    }
    if !paid.is_empty() {
        let paid: Vec<_> = paid.into_iter().map(String::as_str).collect();
        text += &format!(
            "\nTo allow that for good: spool pool --connect {} --may-cost-money",
            paid.join(",")
        );
    }
    // A reason that is known follows right behind.
    if unread
        || text.contains("observation for")
        || text.lines().any(|why| why.ends_with("could not be read"))
    {
        text += "\nspool usage --refresh says why a reading is missing.";
    }
    text
}

/// How the account of this worker is paid.
pub(crate) fn billing<'a>(pool: &'a Pool, key: &str) -> &'a str {
    &pool.groups[&pool.resources[key].group].billing
}

/// How many lines a change adds and how many it takes away. One that only moves
/// within its file counts as neither.
pub(crate) fn lines(before: &Map<String>, after: &Map<String>) -> (u64, u64) {
    let mut more = HashMap::<_, i64>::new();
    for (files, n) in [(before, -1), (after, 1)] {
        for (name, text) in files {
            for line in text.lines() {
                *more.entry((name, line)).or_default() += n;
            }
        }
    }
    let sum = |sign: i64| more.values().map(|n| (n * sign).max(0) as u64).sum();
    (sum(1), sum(-1))
}

// Called inside change(). Project the handoff at the reader reservation's
// instant, so a rollover cannot split this check. Only the current stage pays.
fn stage_dispatch(
    ledger: &mut Ledger,
    pool: &Pool,
    keys: &[String],
    handoff: Option<&String>,
    at: u64,
) -> Result<Vec<String>> {
    let groups = ledger.stage_at(pool, keys, at)?;
    if let Some(writer) = handoff {
        ledger
            .clone()
            .stage_at(pool, std::slice::from_ref(writer), at)?;
    }
    Ok(groups)
}

impl Engine<'_> {
    /// A person waits for this answer, so it has a place of its own.
    fn waits_for_leader(&self) -> bool {
        self.mission.family == crate::lead::LEADER
    }

    /// A leader answers, or speaks first. Its later attempts are for what it looked up
    /// in between, not to try a bad answer again.
    fn leads(&self) -> bool {
        self.waits_for_leader() || self.mission.family == crate::lead::SPEAKS
    }

    pub(crate) fn allowed(&self, id: &str) -> Result<()> {
        let r = &self.pool.resources[id];
        health::authorize(self.pool, self.permissions, id)?;
        let m = self.mission;
        ensure!(
            m.allow_resources.is_empty() || m.allow_resources.iter().any(|x| x == id),
            "outside mission allowlist: {id}"
        );
        ensure!(
            m.requires.iter().all(|need| r.capabilities.contains(need)),
            "capability missing: {id}"
        );
        ensure!(
            !self.pool.groups[&r.group].shared || m.shareable(),
            "{id} shares what it gets with its maker, and {}",
            if m.source.closed() {
                "GitHub does not say anymore that this repository is public"
            } else {
                "this job is not public"
            }
        );
        Ok(())
    }

    /// Whether it may get this job now. For an account that is shared that is up to
    /// GitHub, because a repository can become private while its jobs wait.
    pub(crate) fn may_get(&self, id: &str) -> Result<()> {
        self.allowed(id)?;
        if self.pool.groups[&self.pool.resources[id].group].shared {
            self.mission.shareable_now();
        }
        self.allowed(id)
    }

    fn request(
        &self,
        role: &str,
        briefs: &[String],
        feedback: &str,
        timeout_ms: u64,
        extra: Extra,
    ) -> Result<Vec<u8>> {
        let request = |last_time: &str| {
            let goal = goal(self.mission, last_time, extra);
            let (mission, files) = (self.mission, &self.files);
            serde_json::to_vec(&Request {
                timeout_ms,
                ..Request::new(mission, &goal, files, role, briefs, feedback)
            })
        };
        let plain = request("")?;
        if self.mission.last_time.is_empty() {
            return Ok(plain);
        }
        let told = request(&self.mission.last_time)?;
        // Good to know, but never worth an agent that has no room for it.
        let text = InputSizes::text(&self.files);
        let fits = |r: &Resource| r.room(text) < plain.len() || told.len() <= r.room(text);
        Ok(if self.pool.resources.values().all(fits) {
            told
        } else {
            plain
        })
    }

    /// How large a request may be that this worker gets.
    fn takes(&self, id: &str) -> usize {
        self.pool.resources[id].room(InputSizes::text(&self.files))
    }

    fn writer_request(
        &self,
        writer: &str,
        briefs: &[String],
        feedback: &feedback::Feedback,
        extra: Extra,
    ) -> Result<Vec<u8>> {
        let limit = self.takes(writer);
        let most = self.most(&[writer]);
        // It gets the attempts themselves, so its words need not show them.
        let own = self.pool.resources[writer].opens_files() && !feedback.attempts.is_empty();
        let told = if own {
            &feedback.reader
        } else {
            &feedback.writer
        };
        let mut request = self.request("writer", briefs, told, most, extra)?;
        // A retry can drop previous edits while retaining every approved hint.
        // Never cut a JSON string to meet a byte ceiling.
        if request.len() > limit && feedback.writer != feedback.reader {
            request = self.request("writer", briefs, &feedback.reader, most, extra)?;
        }
        ensure!(request.len() <= limit, "handoff exceeds {writer} context");
        Ok(request)
    }

    /// Whoever opens the files itself also gets all that the attempts before changed, and what
    /// was done when one was broken off, which takes no room in its context. The oldest stay out
    /// if it is more than both sides can send.
    fn with_attempts(
        &self,
        writer: &str,
        mut request: Vec<u8>,
        attempts: &[Edits],
        unfinished: &[Edits],
    ) -> Result<Vec<u8>> {
        if !self.pool.resources[writer].opens_files() {
            return Ok(request);
        }
        let mut room = MAX.saturating_sub(request.len() + 32);
        let mut newest = |all: &[Edits]| -> Result<Vec<String>> {
            let mut those = vec![];
            for edits in all.iter().rev() {
                let edits = serde_json::to_string(edits)?;
                if edits.len() >= room {
                    break;
                }
                room -= edits.len() + 1;
                those.insert(0, edits);
            }
            Ok(those)
        };
        let unfinished = newest(unfinished)?;
        let attempts = newest(attempts)?;
        // They are more fields of the object that `Request` made.
        let mut tell = |field: &str, all: Vec<String>| {
            let more = format!(",\"{field}\":[{}]}}", all.join(","));
            if request.len() + more.len() <= MAX + 1 && request.pop() == Some(b'}') {
                request.extend(more.bytes());
            }
        };
        if !attempts.is_empty() {
            tell("attempts", attempts);
        }
        // Even an empty one says that Spool takes what the worker has done when it has to stop.
        // A leader's words are of no use to another before they are complete.
        if !self.leads() {
            tell("unfinished", unfinished);
        }
        Ok(request)
    }

    /// What a writer had done when its plan or its time ran out. That is no answer, so whatever
    /// is wrong with it, it only goes missing.
    fn unfinished(&self, id: &str, role: &str, out: &crate::transport::Output) -> Option<Edits> {
        let r = &self.pool.resources[id];
        if role != "writer" || !r.opens_files() || self.leads() {
            return None;
        }
        let status = match out.code? {
            75 => "quota_paused",
            68 => "worker_stopped",
            _ => return None,
        };
        let mut work = Reply {
            brief: String::new(),
            edits: receipt(&out.stdout, status)?.unfinished,
            tokens: None,
        };
        let had = |path: &str, key: &str| self.files.get(path).is_some_and(|old| old.contains(key));
        let fits = !work.edits.is_empty()
            && work
                .edits
                .keys()
                .all(|path| self.mission.writable.contains(path))
            && crate::patch::room(&with_edits(&self.files, &work.edits))
            && work.keep_keys(r, had).is_none();
        fits.then_some(work.edits)
    }

    fn eligible(
        &self,
        name: &str,
        ledger: &Ledger,
        active: &Occupancy,
        at: u64,
        sizes: InputSizes,
    ) -> Result<()> {
        let action = self.pool.actions.get(name).context("unknown action")?;
        let mut staged = Staging::default();
        for (role, bytes, keys) in [
            ("reader", sizes.reader, action.readers.as_slice()),
            ("writer", sizes.writer, std::slice::from_ref(&action.writer)),
        ] {
            for key in keys {
                let r = &self.pool.resources[key];
                self.allowed(key)?;
                let (bytes, limit) = sizes.told(r, bytes);
                if limit < bytes {
                    return Err(InputTooLarge {
                        worker: key.clone(),
                        role,
                        bytes,
                        limit,
                    }
                    .into());
                }
            }
            staged.stage(ledger, self.pool, keys, at, active)?;
        }
        ensure!(
            action.units(self.pool) <= u64::from(self.mission.budget),
            "mission budget too low"
        );
        Ok(())
    }

    // Keep the first clock change distinct from the all-in routing deadline.
    // The forecast and meter wakeups still care about every reset.
    pub(crate) fn deadline(&self, action: &Action, ledger: &Ledger, at: u64) -> Option<u64> {
        workers(action)
            .filter_map(|key| ledger.usage.priority(self.pool, key, at))
            .min()
    }

    /// When something that a paid API was given is lost. Its other limits only keep down
    /// what it costs: nothing is lost when one of them starts over.
    fn grant_ends(&self, action: &Action, at: u64) -> Option<u64> {
        let resource = &self.pool.resources[&action.writer];
        let grants = self.pool.limits(resource).filter_map(|id| {
            let crate::quota::Window::Expires { expires_at, .. } = self.pool.windows[id] else {
                return None;
            };
            Some(expires_at)
        });
        let account = self.pool.groups[&resource.group].expires_at;
        grants.chain(account).filter(|end| *end > at).min()
    }

    pub(crate) fn update_choice(
        &self,
        choice: &mut Choice,
        name: String,
        ledger: &Ledger,
        at: u64,
    ) {
        let action = &self.pool.actions[&name];
        choice.next_reset = self.deadline(action, ledger, at);
        choice.pace = self
            .permissions
            .all_in
            .then(|| pace::action(self.pool, ledger, at, action));
        choice.action = name;
    }

    /// With all plans in use, first what would be lost at a reset, then plans that nobody
    /// has a number for, and then what is used up before its reset anyway. Among those of
    /// one kind a computer that has room goes first, except before what is lost within the
    /// hour. A paid API counts as full then, so that it takes no work off a plan.
    fn priority(&self, action: &Action, route: Routing<'_>) -> (u8, bool, u64, bool) {
        let deadline = if self.permissions.all_in {
            route.pace(self.pool, action).spend_by
        } else {
            self.deadline(action, route.ledger, route.at)
        };
        let deadline = match billing(self.pool, &action.writer) {
            "api" => self.grant_ends(action, route.at),
            _ => deadline,
        };
        let included = self.included(action);
        let all_in = self.permissions.all_in;
        let rank = match deadline {
            _ if self.early(action, route.ledger) => 2,
            Some(_) => 0,
            None if all_in && included => 1,
            None => 3,
        };
        let deadline = deadline.unwrap_or(u64::MAX);
        let soon = rank == 0 && deadline <= route.at + 3600;
        let paid = self.paid(action) && !route.ledger.crowded.is_empty();
        let full = !soon && (paid || self.crowded(action, route.ledger));
        (rank, full, deadline, all_in && !included)
    }

    /// The ledger, as it stands for who asks here.
    pub(crate) fn books(&self) -> Result<Ledger> {
        let mut ledger = Ledger::load(self.state)?;
        ledger.first = self.waits_for_leader();
        Ok(ledger)
    }

    /// The ledger and, when all plans are to be used up, which of them end too early.
    pub(crate) fn ledger(&self, at: u64) -> Result<Ledger> {
        let mut ledger = self.books()?;
        ledger.crowded = crate::compute::History::all_crowded(self.state, self.pool, at);
        if self.permissions.all_in {
            let standing = crate::leftover::standing(self.pool, self.state, &ledger, at);
            (ledger.early, ledger.given) = (standing.early, standing.given);
            (ledger.last, ledger.unbegun) = (standing.last, standing.unbegun);
            ledger.holds_back = standing.holds_back;
        }
        Ok(ledger)
    }

    /// Whether it needs a plan that is used up before its reset anyway.
    fn early(&self, action: &Action, ledger: &Ledger) -> bool {
        workers(action).any(|key| ledger.early.contains(&self.pool.resources[key].group))
    }

    /// Whether a job that nobody waits for is in good hands there: it draws on a plan or a
    /// credit that is there anyway, and does this kind of work well enough.
    pub(crate) fn suits(&self, id: &str, costs: &Costs) -> bool {
        self.included(&self.pool.actions[id]) && costs.mostly_good(id)
    }

    /// Whether it draws on a plan or a credit that is there anyway.
    fn included(&self, action: &Action) -> bool {
        let plan = |key: &String| matches!(billing(self.pool, key), "subscription" | "credit");
        workers(action).any(plan)
    }

    pub(crate) fn paid(&self, action: &Action) -> bool {
        workers(action).any(|key| billing(self.pool, key) == "api")
    }

    /// Whether only models of one's own would work on it, and they are there for
    /// what the plans of this job cannot take.
    fn spare(&self, action: &Action) -> bool {
        let own = |key: &String| self.pool.stands_in(&self.pool.resources[key].group);
        let plan = |key: &String| {
            matches!(billing(self.pool, key), "subscription" | "credit")
                && self.allowed(key).is_ok()
        };
        let any = || {
            crate::io_counts::walked(self.pool.resources.len());
            self.pool.resources.keys().any(plan)
        };
        workers(action).all(own) && *self.plans.get_or_init(any)
    }

    /// Whether it goes before the models that are spare. A paid API does not.
    pub(crate) fn plan(&self, action: &Action) -> bool {
        !self.spare(action) && !self.paid(action)
    }

    /// Whether a plan can take it now.
    fn planned(&self, excluded: &Map<String>) -> bool {
        let mut free = self.pool.actions.iter();
        free.any(|(id, a)| !excluded.contains_key(id) && self.plan(a))
    }

    /// Whether what was learned may move a job there. It never costs more for that, and
    /// never goes between a plan and a model of one's own.
    fn open(&self, from: &str, action: &Action) -> bool {
        !self.paid(action) && self.spare(&self.pool.actions[from]) == self.spare(action)
    }

    // The one place that says who goes first among those that can take a job. The time is
    // what such work took there before, once that is known. A pin outranks all of it.
    fn order(&self, id: &String, costs: Option<&Costs>, route: Routing<'_>) -> Order {
        let a = &self.pool.actions[id];
        let other = *id != self.pool.default;
        let ms = costs.map_or(0, |costs| costs.ms[id]);
        (self.priority(a, route), other, a.units(self.pool), ms)
    }

    fn next(
        &self,
        excluded: &Map<String>,
        costs: Option<&Costs>,
        route: Routing<'_>,
    ) -> Option<&String> {
        let planned = self.planned(excluded);
        let free = self.pool.actions.iter();
        let free = free
            .filter(|(id, a)| !(excluded.contains_key(*id) || planned && self.spare(a)))
            .min_by_key(|(id, _)| self.order(id, costs, route));
        free.map(|(id, _)| id)
    }

    fn first(&self, excluded: &Map<String>, costs: Option<&Costs>, route: Routing<'_>) -> &String {
        let id = self.next(excluded, costs, route);
        self.pace_tie(id.unwrap_or(&self.pool.default), excluded, route)
    }

    // What sets this action apart from the one that would be next.
    fn reason(&self, id: &String, excluded: &Map<String>, route: Routing<'_>) -> String {
        let ledger = route.ledger;
        let fleet = name::fleet(self.pool, ledger);
        let called = |id: &String| titled(self.pool, id, &fleet);
        let who = called(id);
        let spare = |id: &String| self.spare(&self.pool.actions[id]);
        if spare(id) {
            return format!("{who} steps in because no plan can take this job now.");
        }
        let first = self.next(excluded, None, route);
        if let Some(first) = first.filter(|first| *first != id) {
            let first = called(first);
            return format!("{who} has more allowance to use up soon than {first}.");
        }
        let mut others = excluded.clone();
        others.insert(id.clone(), String::new());
        let Some(next) = self.next(&others, None, route) else {
            return format!("Only {who} can start this job now.");
        };
        let ((rank, full, end, extra), other, units, _) = self.order(id, None, route);
        let ((next_rank, next_full, next_end, next_extra), _, next_units, _) =
            self.order(next, None, route);
        let spare = spare(next);
        let room = |id: &String| !self.crowded(&self.pool.actions[id], ledger);
        let moved = full != next_full && room(id) && !room(next);
        let (id, next) = (who, called(next));
        if rank < 2 && next_rank == 2 {
            goes_before(&id, &next)
        } else if rank == next_rank && moved {
            format!("{id} goes first because its computer has room, and that of {next} is busy.")
        } else if end < next_end && !spare {
            format!("{id} goes first because its allowance resets soonest.")
        } else if extra != next_extra || spare || end > next_end {
            format!("{id} draws on a plan that is already paid for, {next} does not.")
        } else if !other {
            format!("{id} is the usual first choice.")
        } else if units != next_units {
            format!(
                "{id} costs {}, {next} costs {next_units}.",
                many(units, "unit")
            )
        } else {
            format!("{id} and {next} suit this job equally, and {id} comes first by name.")
        }
    }

    /// Who needs the least time for each good result of this kind of job, alone, and who
    /// comes after that. Neither is a paid API or a model that is spare.
    pub(crate) fn best(&self, costs: &Costs) -> [Option<String>; 2] {
        let solo = self.pool.actions.iter().filter(|(id, a)| {
            a.readers.is_empty()
                && self.plan(a)
                && costs.delivers(id)
                && self.allowed(&a.writer).is_ok()
        });
        let mut solo: Vec<_> = solo.map(|(id, _)| (costs.ms[id], id)).collect();
        solo.sort_unstable();
        let mut solo = solo.into_iter().map(|(_, id)| id.clone());
        [solo.next(), solo.next()]
    }

    /// An action that lately needed more than twice as long as the best for
    /// each good result of this kind of job goes after the others. Among the
    /// rest the usual order decides. While nobody had one, whoever failed least
    /// goes first.
    ///
    /// If the quick ones are all used up before their reset anyway, a job that nobody
    /// waits for goes to one that would have something left, and they can do more later.
    pub(crate) fn rank_queue_choice(
        &self,
        choice: &mut Choice,
        costs: &Costs,
        unhurried: bool,
        ledger: &Ledger,
        at: u64,
    ) -> Result<()> {
        let pool = self.pool;
        let mut out = choice.excluded.clone();
        let others = pool.actions.iter().filter(|(id, _)| **id != choice.action);
        let closed = others.filter(|(_, a)| !self.open(&choice.action, a));
        out.extend(closed.map(|(id, _)| (id.clone(), String::new())));
        let free = pool.actions.keys().filter(|id| !out.contains_key(*id));
        let free: Vec<_> = free.collect();
        let best = free.iter().map(|id| costs.ms[*id]).min().unwrap_or(0);
        let most = if costs.unproven() { best } else { best * SLOW };
        let early = |id: &String| self.early(&pool.actions[id], ledger);
        let (mut slow, quick): (Vec<_>, Vec<_>) =
            free.into_iter().partition(|id| costs.ms[*id] > most);
        if unhurried && quick.iter().all(|id| early(id)) {
            let saves = |id: &String| !early(id) && self.suits(id, costs);
            if saves(&choice.action) {
                let who = called(pool, &choice.action, ledger);
                choice.why = goes_before(&who, &called(pool, quick[0], ledger));
                return Ok(());
            }
            slow.retain(|id| !saves(id));
        }
        let slowest = slow.iter().max_by_key(|id| (costs.ms[**id], **id));
        out.extend(slow.iter().map(|id| ((*id).clone(), String::new())));
        let active = self.permissions.all_in.then(|| ledger.occupancy(true));
        let route = Routing {
            ledger,
            active: active.as_ref(),
            at,
        };
        let id = self.first(&out, Some(costs), route).clone();
        let usual = choice.action.clone();
        let other = match slowest {
            _ if usual != id => &usual,
            Some(slowest) => slowest,
            None => return Ok(()),
        };
        let ((good, quick), (other_good, slow)) = (costs.told(&id), costs.told(other));
        let (who, other) = (called(pool, &id, ledger), called(pool, other, ledger));
        choice.why = if costs.delivers(&id) {
            format!(
                "{who} goes first: {good} such jobs succeeded at about {quick} each, {other} {other_good} at about {slow}."
            )
        } else {
            format!(
                "{who} gets a try first: with {other}, {other_good} such jobs succeeded at about {slow} each."
            )
        };
        choice.policy = hash(&("queue-results-v1", &choice.policy, &costs.evidence, &id))?;
        choice.learning = Some(json!({"evidence":costs.evidence, "default_action":usual,
            "preferred":id}));
        self.update_choice(choice, id, ledger, at);
        Ok(())
    }

    /// A busy agent that would still deliver before the chosen one, although
    /// its current call and what already waits for it come first. Needs a
    /// call of this consumer to end, so that nothing waits on a stranger.
    pub(crate) fn worth_waiting(
        &self,
        choice: &Choice,
        costs: &Costs,
        ledger: &Ledger,
        at: u64,
        desk: &Desk,
    ) -> Result<Option<Waits>> {
        let pool = self.pool;
        let sizes = InputSizes::minimum(self.mission, &self.files)?;
        let idle = ledger.occupancy(false);
        let free = &choice.action;
        let now = costs.ms[free];
        let best = pool
            .actions
            .iter()
            .filter(|(id, a)| {
                choice.excluded.contains_key(*id) && self.open(free, a) && costs.delivers(id)
            })
            .filter_map(|(id, a)| {
                let group = &pool.resources[&a.writer].group;
                let queued = desk.waiting.get(group).copied().unwrap_or(0);
                let after = queued / u64::from(pool.groups[group].slots) + costs.ms[id];
                let calls = desk.running.iter().filter(|r| r.groups.contains(group));
                let known = calls.filter_map(|r| Some((r.left()?, r.usual?, r.past)));
                let (left, usual, past) = known.min_by_key(|(left, ..)| *left)?;
                // Until then nothing changes, unless a call ends.
                let turn = now.saturating_sub(after).max(usual);
                Some((left + after, id, group, turn.saturating_sub(past)))
            })
            .filter(|(done, id, ..)| {
                // Only a taken slot may stand in the way.
                *done < now && self.eligible(id, ledger, &idle, at, sizes).is_ok()
            })
            .min();
        let (good, slow) = costs.told(free);
        Ok(best.map(|(done, id, group, still)| Waits {
            group: group.clone(),
            work: costs.ms[id],
            until: at + still.div_ceil(1000),
            idle: WAITS_FOR_QUICKER,
            why: format!(
                "Waits for {}, which is busy but should deliver in about {}, sooner than {}, which has room: {good} such jobs succeeded at about {slow} each.",
                called(self.pool, id, ledger),
                long(done),
                called(pool, free, ledger)
            ),
        }))
    }

    /// What a model of one's own lets go first, if it was chosen: a plan that is only
    /// busy, whoever keeps it so, and whatever else its computer does.
    pub(crate) fn stands_back(
        &self,
        choice: &Choice,
        costs: Option<&Costs>,
        ledger: &Ledger,
        at: u64,
    ) -> Result<Option<Waits>> {
        let pool = self.pool;
        let own = &pool.actions[&choice.action];
        if !self.spare(own) {
            return Ok(None);
        }
        let who = called(pool, &choice.action, ledger);
        let group = |key: &String| &pool.resources[key].group;
        let waits = |key: &String, work, why| {
            Ok(Some(Waits {
                group: group(key).clone(),
                work,
                until: at + 30,
                why,
                idle: STANDS_BACK,
            }))
        };
        let sizes = InputSizes::minimum(self.mission, &self.files)?;
        let active = ledger.occupancy(true);
        let idle = ledger.occupancy(false);
        let route = Routing {
            ledger,
            active: Some(&active),
            at,
        };
        let can = |id: &String, occupancy| self.eligible(id, ledger, occupancy, at, sizes).is_ok();
        let busy = |id: &String| !can(id, &active) && can(id, &idle);
        let plans = pool.actions.iter();
        let plans = plans.filter(|(id, a)| self.plan(a) && busy(id));
        if let Some((plan, a)) = plans.min_by_key(|(id, _)| self.order(id, costs, route)) {
            let work = costs.map_or(0, |costs| costs.ms[plan]);
            let why = format!(
                "Waits for {}, which is only busy. {who} steps in when no plan can take it.",
                called(pool, plan, ledger)
            );
            return waits(&a.writer, work, why);
        }
        if self.crowded(own, ledger) {
            let why = format!("Waits until the computer of {who} has room for it.");
            return waits(&own.writer, 0, why);
        }
        Ok(None)
    }

    /// Whether a computer that it works on has no room for more.
    fn crowded(&self, action: &Action, ledger: &Ledger) -> bool {
        let mut hosts = workers(action).filter_map(|key| self.pool.resources[key].computer());
        hosts.any(|host| ledger.crowded.contains(host))
    }

    // Within the same billing class, effective deadline and cost, put
    // useful work on the route with the largest target for this hour. A
    // scoped model can also draw down a second allowance ending then.
    // Learned preferences and peer scarcity can still displace this choice.
    fn pace_tie<'a>(
        &'a self,
        default: &'a String,
        excluded: &Map<String>,
        route: Routing<'_>,
    ) -> &'a String {
        let pool = self.pool;
        let Some(first) = pool
            .actions
            .get(default)
            .filter(|_| !excluded.contains_key(default))
        else {
            return default;
        };
        if !self.permissions.all_in
            || !first.readers.is_empty()
            || !matches!(billing(pool, &first.writer), "subscription" | "credit")
        {
            return default;
        }
        let start = route.pace(pool, first);
        if start.spend_by.is_none() {
            return default;
        }
        let same = self.priority(first, route);
        let mut best = default;
        let mut score = (start.next_hour, start.expiring_windows);
        for (id, a) in &pool.actions {
            if id == default
                || excluded.contains_key(id)
                || !a.readers.is_empty()
                || billing(pool, &a.writer) != billing(pool, &first.writer)
                || a.units(pool) != first.units(pool)
                || a.attempts(self.mission) != first.attempts(self.mission)
            {
                continue;
            }
            let candidate = route.pace(pool, a);
            let other = (candidate.next_hour, candidate.expiring_windows);
            if self.priority(a, route) == same && other > score {
                score = other;
                best = id;
            }
        }
        best
    }

    pub fn choose(
        &self,
        forced: Option<&str>,
        policy: Option<&Policy>,
        planner: bool,
    ) -> Result<Choice> {
        let at = now();
        let ledger = self.ledger(at)?;
        self.choose_on(forced, policy, planner, &ledger, &mut Map::new(), at)
    }

    pub fn choose_on(
        &self,
        forced: Option<&str>,
        policy: Option<&Policy>,
        planner: bool,
        ledger: &Ledger,
        cache: &mut Map<health::Observation>,
        at: u64,
    ) -> Result<Choice> {
        self.route(forced, policy, planner, ledger, (cache, true), at)
    }

    /// Who would get the job. With `probe`, one whose calls broke off is asked first, as a
    /// shift does before it sends a job there again.
    pub(crate) fn preview(
        &self,
        forced: Option<&str>,
        policy: Option<&Policy>,
        planner: bool,
        (ledger, at): (&Ledger, u64),
        probe: bool,
    ) -> Result<Choice> {
        let mut cache = Map::new();
        let mut route =
            |ledger: &Ledger| self.route(forced, policy, planner, ledger, (&mut cache, probe), at);
        if ledger.last.is_empty() {
            return route(ledger);
        }
        // As a job in the queue finds it, if nobody puts that first.
        let mut kept = ledger.clone();
        kept.leaves_last = true;
        route(&kept).or_else(|_| {
            let mut choice = route(ledger)?;
            choice.why += " In a queue only a job with a `--priority` gets it now, because the \
                last tenth of a plan is for judges and second tries.";
            Ok(choice)
        })
    }

    pub(crate) fn preview_on(
        &self,
        forced: Option<&str>,
        policy: Option<&Policy>,
        planner: bool,
        ledger: &Ledger,
        cache: &mut Map<health::Observation>,
        at: u64,
    ) -> Result<Choice> {
        self.route(forced, policy, planner, ledger, (cache, false), at)
    }

    fn route(
        &self,
        forced: Option<&str>,
        policy: Option<&Policy>,
        planner: bool,
        ledger: &Ledger,
        (cache, recover): (&mut Map<health::Observation>, bool),
        at: u64,
    ) -> Result<Choice> {
        let pool = self.pool;
        ensure!(
            !self.permissions.all_in || (forced.is_none() && policy.is_none() && !planner),
            "--all-in needs automatic routing"
        );
        let mut excluded = Map::new();
        let mut input_rejections = Map::new();
        let sizes = InputSizes::minimum(self.mission, &self.files)?;
        let active = ledger.occupancy(true);
        let route = Routing {
            ledger,
            active: Some(&active),
            at,
        };
        for name in pool.actions.keys() {
            if let Err(err) = self.eligible(name, ledger, &active, at, sizes) {
                if let Some(size) = err.downcast_ref::<InputTooLarge>() {
                    input_rejections.insert(name.clone(), size.clone());
                }
                let mut why = err.to_string();
                // Where nobody is signed in, nobody reads the limits either. Only a sign-in helps.
                if why.contains("observation for ") {
                    let out = crate::sign_ins::needed(pool, ledger);
                    if let Some(id) = workers(&pool.actions[name]).find(|id| out.contains(*id)) {
                        why = format!("nobody is signed in for {id}");
                    }
                }
                excluded.insert(name.clone(), why);
            } else if !recover
                && let Some(key) = workers(&pool.actions[name])
                    .find(|id| rests::needs_probe(self.pool, ledger, id))
            {
                excluded.insert(name.clone(), format!("{key} needs a recovery probe"));
            }
        }
        let pinned = if let Some(id) = forced {
            Some((id.to_owned(), hash(&("fixed", id))?))
        } else if planner {
            ensure!(!pool.planner.is_empty(), "pool has no planner");
            let input = serde_json::to_vec(
                &json!({"family":self.mission.family,"goal":self.mission.goal}),
            )?;
            let wd = tempfile::tempdir_in(crate::storage::temp())?;
            let out = invoke(&pool.planner, wd.path(), &input, 30_000, 4096, &[])?;
            ensure!(out.success, "external planner failed");
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Decision {
                action: String,
            }
            let decision: Decision =
                crate::transport::object(&out.stdout).context("invalid planner decision")?;
            Some((decision.action, hash(&pool.planner)?))
        } else if let Some(p) = policy {
            ensure!(
                p.version == 1 && p.pool_sha256 == hash(pool)?,
                "policy belongs to another pool revision"
            );
            Some((
                p.routes
                    .get(&self.mission.family)
                    .unwrap_or(&pool.default)
                    .clone(),
                hash(p)?,
            ))
        } else {
            None
        };
        // Only automatic routing may consider an alternate action. A pinned
        // policy, model planner or explicit action never expands its scope.
        let candidates: Vec<_> = pool
            .actions
            .iter()
            .filter(|(id, _)| {
                !excluded.contains_key(*id) && pinned.as_ref().is_none_or(|(name, _)| name == *id)
            })
            .collect();
        let keys: std::collections::BTreeSet<_> =
            candidates.iter().flat_map(|(_, a)| workers(a)).collect();
        let fresh = if recover {
            health::inspect_dispatch(
                pool,
                self.state,
                self.permissions,
                keys.iter().copied(),
                ledger,
                cache,
            )
        } else {
            health::inspect(
                pool,
                self.state,
                self.permissions,
                keys.iter().copied().filter(|id| !cache.contains_key(*id)),
            )
        };
        cache.extend(fresh);
        let observations = keys
            .into_iter()
            .filter_map(|id| cache.get(id).map(|value| (id.clone(), value.clone())))
            .collect();
        for (id, a) in candidates {
            let ready = health::require_recovery(self.pool, &observations, ledger, workers(a))
                .and_then(|_| health::require(&observations, self.permissions, workers(a)));
            if let Err(err) = ready {
                excluded.insert(id.clone(), err.to_string());
            }
        }
        let pin = match (forced, planner, policy) {
            (Some(_), ..) => Some("was asked for by name"),
            (_, true, _) => Some("is what the planner chose"),
            (.., Some(_)) => Some("is where the policy sends this kind of job"),
            _ => None,
        };
        let (name, revision) = if let Some(selection) = pinned {
            selection
        } else {
            let id = self.first(&excluded, None, route);
            (
                id.clone(),
                hash(&if self.permissions.all_in {
                    "all-in-v4"
                } else {
                    "earliest-reset-v2"
                })?,
            )
        };
        ensure!(pool.actions.contains_key(&name), "unknown proposed action");
        if let Some(reason) = excluded.get(&name) {
            let asks = crate::meter::asks(reason);
            let reason = asks.as_ref().unwrap_or(reason);
            ensure!(pin.is_none(), "{name} cannot take this job now: {reason}");
            bail!(NoEligibleAction(nobody(
                pool,
                ledger,
                self.mission,
                &self.files,
                excluded,
                &input_rejections
            )));
        }
        Ok(Choice {
            why: match pin {
                Some(pin) => format!("{name} {pin}."),
                None => self.reason(&name, &excluded, route),
            },
            policy: revision,
            placement: None,
            learning: None,
            best: None,
            second: None,
            unproven: false,
            next_reset: self.deadline(&pool.actions[&name], ledger, at),
            pace: self
                .permissions
                .all_in
                .then(|| route.pace(pool, &pool.actions[&name])),
            action: name,
            excluded,
            observations,
        })
    }

    fn call(
        &self,
        run: &str,
        id: &str,
        request: (&[u8], u64),
        role: &str,
        ear: crate::trace::Ear,
    ) -> (Outcome, Option<Edits>) {
        let mut r = self.pool.resources[id].clone();
        let ledger = Ledger::load(self.state).ok();
        if let Some(old) = ledger.and_then(|all| crate::rehearsal::fits(&all, self.pool, id)) {
            r.command.extend(["--release".into(), old]);
        }
        let out = hands::offer(self.pool, id, run)
            .and_then(|hands| worker(&r, Some(request), Some(ear), hands));
        // A worker here has ended by now, and all it started with it. One
        // elsewhere has if its own exit code arrived. ssh says 255 when the
        // connection broke, a shell more than 128 when somebody killed the worker,
        // and 1 is what every script says that crashed, maybe before its agent.
        let own = |code: i32| matches!(code, 0 | 2..=127);
        let over = r.computer() == Some(crate::fleet::LOCAL)
            || matches!(&out, Ok(out) if out.code.is_some_and(own));
        let left = (out.as_ref().ok()).and_then(|out| self.unfinished(id, role, out));
        let ended = match out.and_then(|out| self.outcome(id, role, &out)) {
            Ok(outcome) => outcome,
            Err(why) if why.is::<crate::transport::Silent>() => {
                Outcome::Rejected("worker_stopped", Some(("stage", "silent".into())))
            }
            Err(why) if over && why.is::<crate::transport::NotStarted>() => {
                Outcome::Rejected("worker_stopped", Some(("not_started", format!("{why:#}"))))
            }
            Err(why) if over => Outcome::Rejected("worker_stopped", Some(("why", why.to_string()))),
            Err(why) => Outcome::Unknown(why, None),
        };
        (ended, left)
    }

    /// Keep what a worker says about its model, for its call and for the next look
    /// at the fleet. Nothing depends on it, so a failure here is no error. Whoever waits for the
    /// call gets the `news` as well, but a pipe that stays open does not keep them waiting.
    fn hear(
        &self,
        id: &str,
        said: &Arc<Mutex<Vec<name::Said>>>,
        news: Weak<mpsc::Sender<(String, Vec<name::Said>)>>,
    ) -> crate::trace::Hear {
        let (state, id, said) = (self.state.to_owned(), id.to_owned(), said.clone());
        let r = &self.pool.resources[&id];
        let (asked, picked) = (name::asked(r), r.pick.is_some());
        Box::new(move |all| {
            said.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone_from(&all.to_vec());
            if let Some(news) = news.upgrade() {
                let _ = news.send((id.clone(), all.to_vec()));
            }
            if picked {
                return; // It says nothing about the worker's next call.
            }
            let last = name::Last {
                at: now(),
                asked: asked.clone(),
                said: all.to_vec(),
            };
            let _ = change(&state, |l| {
                l.models.insert(id.clone(), last);
                Ok(())
            });
        })
    }

    fn outcome(&self, id: &str, role: &str, out: &crate::transport::Output) -> Result<Outcome> {
        let r = &self.pool.resources[id];
        if let Some(said) = confirmed_pause(out.code, &out.stdout) {
            return Ok(Outcome::QuotaPaused(said.resets_at, said.of));
        }
        let rejection = match out.code {
            Some(65) => Some("edit_rejected"),
            Some(66) => Some("proposal_rejected"),
            Some(67) if role == "writer" && accepts_decline(r, &self.pool.groups[&r.group]) => {
                Some("dispatch_declined")
            }
            Some(68) => Some("worker_stopped"),
            _ => None,
        };
        if let Some(kind) = rejection
            && let Some(said) = receipt(&out.stdout, kind)
        {
            let how = said.stage.map(|stage| match (kind, stage.as_str()) {
                // The next attempt hears it too, see `proposal_rejections`.
                ("proposal_rejected", "reply_size") => ("why", CUT.to_owned()),
                ("proposal_rejected", "context") => ("why", FULL.to_owned()),
                ("proposal_rejected", "refused") => ("why", REFUSED.to_owned()),
                _ => ("stage", stage),
            });
            return Ok(Outcome::Rejected(kind, how));
        }
        if out.code == Some(70) {
            let stage = receipt(&out.stdout, "uncertain").and_then(|said| said.stage);
            let why = anyhow::anyhow!("worker {id} cannot tell whether its agent still works");
            return Ok(Outcome::Unknown(why, stage));
        }
        match out.code {
            _ if out.success => {}
            Some(code) => bail!("exit code {code}"),
            None => bail!("it was killed"),
        }
        let unusable = |why: &str| {
            let why = Some(("why", why.to_owned()));
            Ok(Outcome::Rejected("proposal_rejected", why))
        };
        let Some(mut reply) = crate::transport::object::<Reply>(&out.stdout) else {
            let mut why = "The answer is not in the format of a reply.".to_owned();
            if let Some(host) = &r.host {
                why += &format!(" {}", crate::transport::hidden(host));
            }
            return unusable(&why);
        };
        let had = |path: &str, key: &str| self.files.get(path).is_some_and(|old| old.contains(key));
        if let Some((name, path)) = reply.keep_keys(r, had) {
            return unusable(&format!(
                "It wrote the value of {name} into {path}. A file must name the variable instead."
            ));
        }
        let found = Question::find(id, &reply.brief);
        let question = found.map(|(question, before)| (question, compact(before.into())));
        reply.brief = compact(reply.brief);
        let allowed = |path: &String| self.mission.writable.contains(path);
        if role == "reader" {
            if reply.brief.is_empty() || !reply.edits.is_empty() {
                return unusable("A reader must send a brief and no edits.");
            }
        } else if reply.edits.is_empty() {
            return match question {
                Some((question, _)) => Ok(Outcome::Asked(question)),
                None if reply.brief.is_empty() => unusable(NO_EDITS),
                // Often there is nothing to do, and it says why.
                None => {
                    let said = ("said", crate::queue::improve::line(&reply.brief, 400));
                    Ok(Outcome::Rejected("proposal_rejected", Some(said)))
                }
            };
        } else if !reply.edits.keys().all(allowed) {
            return unusable("The proposal edits a file that is not writable.");
        } else {
            // Nobody could ever take it, however well it does in the check.
            if !crate::patch::room(&with_edits(&self.files, &reply.edits)) {
                return unusable("The files would be larger than 2 MiB together.");
            }
            let gone = reply.edits.iter().find(|(_, text)| text.is_none());
            if let Some(((name, _), why)) = gone.zip(self.needs_all()) {
                return unusable(&format!("It deleted {name}. {why}"));
            }
        }
        Ok(Outcome::Reply(reply, question))
    }

    /// The hard deadline in milliseconds for these workers.
    fn most(&self, keys: &[impl AsRef<str>]) -> u64 {
        let (all, limits) = (self.mission.timeout_ms, &self.mission.limits);
        let own = |key: &_| {
            limits
                .get(AsRef::as_ref(key))
                .map_or(all, |&ms| ms.min(all))
        };
        keys.iter().map(own).max().unwrap_or(all)
    }

    /// How many seconds these workers may take. One elsewhere can still be of
    /// version 0.1.8 or older. That knows only the limit in its own command, and
    /// goes on when the connection breaks.
    fn longest(&self, keys: &[String]) -> u64 {
        let own = |key| {
            let r: &Resource = &self.pool.resources[key];
            let limit = r.argument(|a| a == "--timeout").map(str::parse);
            let elsewhere = r.computer() != Some(crate::fleet::LOCAL);
            elsewhere.then(|| limit.and_then(Result::ok).unwrap_or(90).min(3600))
        };
        let asked = self.most(keys).div_ceil(1000);
        keys.iter().filter_map(own).fold(asked, u64::max)
    }

    // None means the whole job paused. An empty reply list still lets the
    // caller try a handoff after a confirmed refusal or a preflight decline.
    fn dispatch(
        &self,
        attempt: Attempt,
        rec: &mut Record,
        dispatch: Dispatch<'_>,
        keys: &[String],
        (input, delivery): (&[u8], &Delivery),
    ) -> Result<Option<Vec<Reply>>> {
        let Attempt {
            dir, step, queue, ..
        } = attempt;
        let mut fresh = Map::new();
        let (role, projected_writer, (action, transfer), checked) = match dispatch {
            Dispatch::Readers { writer, checked } => {
                ("reader", Some(writer), (None, None), checked)
            }
            Dispatch::Writer { action, handoff } => {
                ("writer", None, (Some(action), handoff), &mut fresh)
            }
        };
        if keys.is_empty() {
            return Ok(Some(vec![]));
        }
        let tag = format!("{step}-{role}");
        let ids: Vec<_> = keys.iter().map(|key| format!("{tag}-{key}")).collect();
        if ids.iter().all(|id| rec.replies.contains_key(id)) {
            return Ok(Some(ids.iter().map(|id| rec.replies[id].clone()).collect()));
        }
        if attempt.pause_if_requested(rec, role)? {
            return Ok(None);
        }
        let mut units = 0;
        for key in keys {
            self.may_get(key)?;
            let r = &self.pool.resources[key];
            // What a writer is told was measured before the other attempts were put beside it.
            let own = role == "writer" && r.opens_files();
            let most = if own { MAX } else { self.takes(key) };
            ensure!(input.len() <= most, "handoff exceeds {key} context");
            units += u64::from(r.units);
        }
        ensure!(
            rec.counted() + units <= u64::from(self.mission.budget),
            "mission budget exhausted"
        );
        // Recheck the writer before paying for readers and again at handoff.
        // Never wait for a process while holding the shared capacity lock.
        if let Some(writer) = projected_writer {
            self.may_get(writer)?;
        }
        let required = || keys.iter().chain(projected_writer);
        // In a queue, somebody else can take the place right before this.
        let waits = self.permissions.all_in || queue.is_some();
        let ledger = self.books()?;
        if self.permissions.live
            || required().any(|key| rests::needs_probe(self.pool, &ledger, key))
        {
            attempt.recheck()?;
            // A probe starts a program, maybe on another computer. Do not ask
            // a worker whose account cannot take the call anyway.
            if !waits {
                let mut ledger = ledger.clone();
                stage_dispatch(&mut ledger, self.pool, keys, projected_writer, now())?;
            }
        }
        let observations = health::inspect_dispatch(
            self.pool,
            self.state,
            self.permissions,
            required(),
            &ledger,
            checked,
        );
        if self.permissions.live {
            rec.event(
                dir,
                "probe",
                json!({"role":role,"step":step,"observations":observations}),
            )?;
        }
        checked.extend(observations);
        // A stop might have arrived during a probe. Order the final check
        // and reservation with stop publication. No subprocess holds this lock.
        let admission = queue.map(Queue::edit).transpose()?;
        if attempt.pause_if_requested(rec, role)? {
            return Ok(None);
        }
        let mut blocked = false;
        let mut taken = vec![];
        change_authorized(self.state, attempt.authorize, |l| {
            let at = now();
            ensure!(
                !l.pending.contains_key(&rec.id),
                "dispatch outcome unknown, do not replay"
            );
            // Stage against a clone so a declined handoff cannot commit
            // half a reader group or bill a worker that never started.
            let mut trial = l.clone();
            trial.first = self.waits_for_leader();
            let admission = health::require(checked, self.permissions, required())
                .and_then(|_| {
                    for key in required() {
                        ensure!(
                            !rests::needs_probe(self.pool, l, key),
                            "{key} needs a recovery probe"
                        );
                    }
                    Ok(())
                })
                .and_then(|_| stage_dispatch(&mut trial, self.pool, keys, projected_writer, at));
            let groups = match admission {
                Ok(groups) => groups,
                Err(_) if waits => {
                    blocked = true;
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            *l = trial;
            taken.extend(keys.iter().map(|key| l.usage.debit(self.pool, key, at)));
            let until = at + self.longest(keys) + 60;
            rests::sent(l, &rec.pool_sha256);
            l.pending.insert(
                rec.id.clone(),
                Reservation {
                    groups,
                    step,
                    role: role.to_string(),
                    total_units: rec.units + units,
                    until: Some(until),
                    first: self.waits_for_leader(),
                },
            );
            Ok(())
        })?;
        if !blocked && let (Some(queue), Some(writer)) = (queue, projected_writer) {
            queue.project_writer(&rec.id, writer);
        }
        drop(admission);
        if blocked {
            rec.event(
                dir,
                "unavailable",
                json!({"step":step,"role":role,"workers":keys}),
            )?;
            return Ok(Some(vec![]));
        }
        // Only a reservation transfers work. A failed probe or a slot lost
        // to a concurrent claim leaves this attempt with its current owner.
        if let Some(detail) = transfer {
            rec.note("handoff", detail);
        }
        rec.units += units;
        let mut detail = json!({"step":step,"role":role,"workers":keys,"units":units,"input_bytes":input.len(),"request_sha256":digest(input)});
        // A job that comes back to its first agent hands nothing over, so say whose turn it is.
        if let Some(action) = action {
            detail["action"] = json!(action);
        }
        // Keep attribution intact when a later pool changes a worker's account or cost.
        detail["family"] = json!(self.mission.family);
        detail["groups"] = json!(
            keys.iter()
                .map(|key| (key.clone(), &self.pool.resources[key].group))
                .collect::<Map<_>>()
        );
        detail["billing"] = json!(
            keys.iter()
                .map(|key| (key.clone(), billing(self.pool, key)))
                .collect::<Map<_>>()
        );
        detail["worker_units"] = json!(
            keys.iter()
                .map(|key| (key.clone(), self.pool.resources[key].units))
                .collect::<Map<_>>()
        );
        // IDs only. The text stays in the job's private notes file.
        for (key, ids) in [
            ("notes", &delivery.sent),
            ("notes_omitted", &delivery.omitted),
        ] {
            if !ids.is_empty() {
                detail[key] = json!(ids);
            }
        }
        if let Some(sent) = delivery.patch {
            detail["earlier_patch"] = json!(sent);
        }
        crate::models::annotate(self.pool, keys.iter(), &mut detail);
        // The worker can get another model while this call is open.
        let uses = |key: &str, said: &[name::Said]| {
            let used = name::open(key, &self.pool.resources[key], said, &ledger);
            Some(used).filter(|used| !used["model"].is_null())
        };
        for key in keys {
            if let Some(used) = uses(key, &[]) {
                detail["uses"][key] = used;
            }
        }
        rec.event(dir, "dispatch", detail)?;
        let event = rec.events.len() - 1;
        let sent = rec.events[event]["at"].as_u64().unwrap_or(0);
        let start = Instant::now();
        let run = &rec.id.clone();
        let request = (input, self.most(keys));
        let wish = queue.and_then(|queue| queue.wish(run));
        // Another computer makes this call again only if the budget is enough for that. If not,
        // this is the only one.
        let again = queue.is_some() && rec.counted() + units <= u64::from(self.mission.budget);
        let history = Ledger::load(self.state).ok();
        let results = thread::scope(|scope| {
            let (news, heard) = mpsc::channel();
            let (news, wish, history) = (Arc::new(news), &wish, &history);
            let jobs: Vec<_> = keys
                .iter()
                .map(|key| {
                    let news = news.clone();
                    crate::transport::beside(scope, move || {
                        // Time each call separately, including parallel readers.
                        let started = Instant::now();
                        let said = Arc::default();
                        let first = crate::trace::FirstStep::default();
                        let revision = hash(&self.pool.resources[key]).ok();
                        let ear = crate::trace::Ear {
                            path: crate::trace::path(dir, event, key),
                            hear: self.hear(key, &said, Arc::downgrade(&news)),
                            words: self.leads(),
                            wish: wish.clone(),
                            again,
                            silence_ms: revision.as_deref().and_then(|revision| {
                                history.as_ref()?.calls.silence_ms(key, revision)
                            }),
                            first: first.clone(),
                        };
                        let result = self.call(run, key, request, role, ear);
                        let said = said.lock().unwrap_or_else(PoisonError::into_inner).clone();
                        (
                            result,
                            started.elapsed().as_millis(),
                            said,
                            revision.zip(first.ms()),
                        )
                    })
                })
                .collect();
            drop(news);
            // Its settings can have changed since its last call. Then its first word says so, and
            // the record too, because that is what everybody sees until the call ends.
            for (key, said) in heard {
                let sent = &mut rec.events[event]["detail"];
                if let Some(used) = uses(&key, &said).filter(|used| *used != sent["uses"][&key]) {
                    sent["uses"][key] = used;
                    let _ = save(&dir.join("record.json"), rec);
                }
            }
            jobs.into_iter()
                .map(|h| h.join().expect("worker thread"))
                .collect::<Vec<_>>()
        });
        // Somebody dropped the job meanwhile, so how it ended says nothing about
        // its worker.
        let dropped = wish.is_some_and(|wish| wish.exists());
        let given_up = again && crate::service::calls_over();
        let (mut lost, mut asked) = (None, false);
        let job = queue.and(run.strip_prefix("q-")).map(str::to_owned);
        let (mut told, mut unexplained, mut costs) = (vec![], vec![], vec![]);
        let mut unsent = vec![];
        let mut heard = vec![];
        let ledger = Ledger::load(self.state)?;
        let calls = ids.iter().zip(keys).zip(taken).zip(results);
        for (((id, key), debit), ((result, left), elapsed_ms, said, first)) in calls {
            told.extend(result.signed_in().map(|works| (key, works)));
            let cut = given_up && result.answered() == Some(false);
            if !dropped && !cut {
                unexplained.extend(result.unexplained().then_some(key));
                heard.push((key, result.answered(), elapsed_ms as u64, first));
            }
            // However it ended, it cost something, and the price needs the model.
            let used = |mut detail: serde_json::Value| {
                name::note(&mut detail, &self.pool.resources[key], &said, &ledger);
                crate::trace::note_used(&mut detail, dir, event, key);
                detail
            };
            // What one took that still works stays taken.
            let over = !matches!(result, Outcome::Unknown(..));
            // The next event saves it.
            if let Some(left) = left {
                rec.unfinished.retain(|older| *older != left);
                rec.unfinished.push(left);
            }
            match result {
                // As after a crash: it says nothing about the worker, and the job goes on.
                Outcome::Rejected(..) if cut => {
                    let detail = json!({"worker":key,"step":step,"role":role,"why":GIVEN_UP});
                    rec.event(dir, "unknown", used(detail))?;
                }
                Outcome::Asked(question) => {
                    // Waiting makes no sense if nothing is left for the next call, or no
                    // place for the answer.
                    let full = |(queue, job): (&Queue, &str)| {
                        queue.notes(job).is_ok_and(|all| all.len() >= MAX_NOTES)
                    };
                    let left = rec.counted() + units <= u64::from(self.mission.budget)
                        && !queue.zip(job.as_deref()).is_some_and(full);
                    let put = job
                        .as_deref()
                        .filter(|_| !self.mission.background_answer())
                        .map(|job| question.of(self.state, job, left));
                    asked = matches!(put, Some(Ok(true)));
                    let mut detail = json!({"worker":key,"step":step,"role":role});
                    let kind = if asked {
                        "asked"
                    } else {
                        detail["why"] = json!(
                            "The worker asked a question instead of proposing edits, and this job cannot wait for an answer."
                        );
                        "proposal_rejected"
                    };
                    rec.event(dir, kind, used(detail))?;
                }
                Outcome::Rejected(kind, mut how) => {
                    if dropped && kind == "worker_stopped" {
                        how = Some(("stage", "dropped".into()));
                    }
                    if matches!(&how, Some(("stage", stage)) if stage == "no_connection") {
                        unsent.push((&self.pool.resources[key].group, debit));
                    }
                    // No usable proposal, including a confirmed preflight stop.
                    // Keep the local attempt charge without pausing an account.
                    let mut detail = json!({"worker":key,"step":step,"role":role});
                    if let Some((name, text)) = how {
                        if name == "not_started" {
                            detail["stage"] = json!(name);
                        }
                        let name = if name == "not_started" { "why" } else { name };
                        detail[name] = json!(text);
                    }
                    if kind == "proposal_rejected" && detail["why"].is_null() {
                        let nothing = !detail["said"].is_null();
                        detail["why"] = json!(if nothing { NO_EDITS } else { NO_PROPOSAL });
                    }
                    rec.event(dir, kind, used(detail))?;
                }
                Outcome::QuotaPaused(until, of) => {
                    // Keep the reservation charged. Record the group pause
                    // before joining so a crash can only leave a held call.
                    change(self.state, |l| {
                        if of.is_some() {
                            l.pause_worker(key, until, now());
                            return Ok(());
                        }
                        let group = &self.pool.resources[key].group;
                        crate::extra::refused(l, self.pool, group, until, now());
                        l.pause_group(self.pool, key, until, now());
                        Ok(())
                    })?;
                    rec.event(
                        dir,
                        "quota_paused",
                        used(json!({"worker":key,"step":step,"role":role})),
                    )?;
                }
                Outcome::Reply(mut reply, question) => {
                    if let (Some((question, before)), Some(job)) = (question, job.as_deref()) {
                        // The work goes on without the answer, and without the question.
                        if !self.mission.background_answer() {
                            let _ = question.of(self.state, job, false);
                        }
                        if !before.is_empty() {
                            reply.brief = before;
                        }
                    }
                    let detail = json!({"worker":key,"step":step,"role":role,"tokens":reply.tokens,"elapsed_ms":elapsed_ms,"brief_bytes":reply.brief.len(),"reply_sha256":hash(&reply)?});
                    rec.replies.insert(id.clone(), reply);
                    if role == "writer" {
                        rec.unfinished.clear();
                    }
                    rec.event(dir, "reply", used(detail))?;
                }
                Outcome::Unknown(why, stage) => {
                    // Hold the whole reservation until its agent has surely stopped.
                    lost = Some(why);
                    let mut detail = json!({"worker":key,"step":step,"role":role});
                    if cut {
                        detail["why"] = json!(GIVEN_UP);
                    } else {
                        detail["elapsed_ms"] = json!(elapsed_ms);
                    }
                    if let Some(stage) = stage.filter(|_| !cut) {
                        detail["stage"] = json!(stage);
                    }
                    rec.event(dir, "unknown", used(detail))?;
                }
            }
            if over {
                costs.push((key, rec.events.last().and_then(credit::spent)));
            }
        }
        let with = rec.pool_sha256.clone();
        let hear = |l: &mut Ledger| {
            for (key, answered, ms, first) in heard {
                rests::heard(l, &with, key, &self.mission.family, answered, ms);
                if answered == Some(true) {
                    let group = &self.pool.resources[key].group;
                    crate::extra::worked(l, self.pool, group, now());
                }
                if let Some((worker, first_ms)) = first {
                    l.calls.first_step(key, worker, first_ms);
                }
            }
        };
        let settle = |l: &mut Ledger| {
            for (key, cost) in costs {
                l.usage.settle(self.pool, key, sent, cost, now())?;
            }
            for (group, debit) in unsent {
                l.give_back(group, debit);
            }
            anyhow::Ok(())
        };
        if let Some(why) = lost {
            rec.status = "uncertain".into();
            rec.event(dir, "held", json!({"step":step}))?;
            // Spool closed the connection itself, and such a worker ends without it.
            let ends = |key: &String| {
                let here = self.pool.resources[key].computer() == Some(crate::fleet::LOCAL);
                here || crate::trace::ends(&crate::trace::path(dir, event, key))
            };
            let soon = (dropped || given_up) && keys.iter().all(ends);
            change(self.state, |l| {
                hear(l);
                if soon && let Some(call) = l.pending.get_mut(&rec.id) {
                    call.until = call.until.map(|until| until.min(now() + LAST_WORDS));
                }
                settle(l)
            })?;
            let call = Ledger::load(self.state)?.pending.remove(&rec.id);
            return Err(why.context(call.context("lost reservation")?.wait(rec)));
        }
        rec.event(
            dir,
            "joined",
            json!({"step":step,"role":role,"elapsed_ms":start.elapsed().as_millis()}),
        )?;
        change(self.state, |l| {
            for (key, works) in told {
                sign_ins::heard(l, self.pool, key, works);
            }
            // This also asks how many calls ran at once, and this one is among them.
            hear(l);
            l.pending.remove(&rec.id);
            settle(l)
        })?;
        sign_ins::look(self.pool, self.state, unexplained.into_iter());
        if asked {
            rec.status = "paused".into();
            let why = json!({"step":step,"role":role,"reason":"asked"});
            rec.event(dir, "paused", why)?;
            return Ok(None);
        }
        if given_up
            && ids.iter().any(|id| !rec.replies.contains_key(id))
            && attempt.pause_if_requested(rec, role)?
        {
            return Ok(None);
        }
        if self.too_many_lost(attempt, rec)? {
            return Ok(None);
        }
        if (role == "reader" || ids.iter().all(|id| !rec.replies.contains_key(id)))
            && !attempt.checkpoint_requested()?
        {
            attempt.recheck()?;
            self.refresh_shared(rec, step, keys)?;
        }
        Ok(Some(
            ids.iter()
                .filter_map(|id| rec.replies.get(id).cloned())
                .collect(),
        ))
    }

    fn verify_inputs(&self) -> Result<()> {
        for (path, expected) in &self.verifier {
            let meta = fs::symlink_metadata(path)
                .with_context(|| format!("cannot read verifier input {path}"))?;
            ensure!(meta.is_file(), "verifier input is a link: {path}");
            let bytes =
                fs::read(path).with_context(|| format!("cannot read verifier input {path}"))?;
            ensure!(
                digest(&bytes) == *expected,
                "verifier input changed: {path}"
            );
        }
        Ok(())
    }

    pub fn check(&self, files: &Map<String>) -> Result<bool> {
        Ok(self.assess(files)?.passed)
    }

    pub(crate) fn assess(&self, files: &Map<String>) -> Result<Verdict> {
        self.assess_while(files, &|| Ok(()))
    }

    /// A long verification may outlive the assignment that authorized it.
    /// Check again at each command boundary without locking the team mailbox.
    pub(crate) fn assess_while(
        &self,
        files: &Map<String>,
        admitted: &dyn Fn() -> Result<()>,
    ) -> Result<Verdict> {
        let Tested {
            out,
            crash,
            computer,
        } = self.test_command(
            files,
            &self.mission.verify,
            self.mission.timeout_ms,
            admitted,
        )?;
        if !out.success {
            if let Some(expected) = &self.mission.verify_failure_line {
                // A different failure can indicate a broken test environment.
                // Never treat arbitrary exit-1 output as an approved finding.
                ensure!(
                    out.stdout.split(|byte| *byte == b'\n').any(|line| {
                        line.strip_suffix(b"\r").unwrap_or(line) == expected.as_bytes()
                    }),
                    "expected failure line missing"
                );
                return Ok(Verdict {
                    hints: self.mission.verify_hints.keys().cloned().collect(),
                    computer,
                    said: Some(out.stdout),
                    ..Verdict::new(false, crash)
                });
            }
            return Ok(Verdict {
                hints: feedback::select(&self.mission.verify_hints, &out.stdout),
                computer,
                said: Some(out.stdout),
                ..Verdict::new(false, crash)
            });
        }
        // Run guards in independent directories. Never relay a regression
        // check's diagnostics or interpret them as the current goal's hints.
        let old = crate::prove::old::told(&self.mission.verify, &out.stdout);
        let mut verdict = Verdict {
            computer,
            old,
            ..Verdict::new(true, crash)
        };
        for guard in &self.mission.guards {
            let guard = self.test_command(files, &guard.verify, guard.timeout_ms, admitted)?;
            verdict = Verdict {
                computer: guard.computer.or(verdict.computer),
                old: verdict.old,
                ..Verdict::new(guard.out.success, guard.crash.or(verdict.crash))
            };
            if !verdict.passed {
                break;
            }
        }
        Ok(verdict)
    }

    /// What the check says before anybody is asked. What the last piece of a split job begins with
    /// was written by agents, so that can be why its check says nothing. `came` is what was there
    /// before they wrote it.
    pub(crate) fn look(
        &self,
        files: &Map<String>,
        came: impl FnOnce() -> Option<Map<String>>,
    ) -> Result<Verdict> {
        let said = self.assess(files);
        let Err(why) = &said else { return said };
        match came() {
            Some(came) => self.judge(files, Some(&format!("{why:#}")), &came),
            None => said,
        }
    }

    /// What the check says about an answer, also when the answer is why it says nothing.
    /// Otherwise the same answer would be checked again each time somebody tries again.
    /// `broke` is what broke this check before that. The computer can be the reason once.
    fn judge(
        &self,
        files: &Map<String>,
        broke: Option<&str>,
        came: &Map<String>,
    ) -> Result<Verdict> {
        // Nobody has to repair anything before these are tried again.
        let endless = |said: &Result<Verdict>| {
            let why = said.as_ref().err()?.root_cause().to_string();
            match why.as_str() {
                "command timed out" => Some("did not end in time"),
                "command output exceeds limit" => Some("printed too much"),
                _ => None,
            }
        };
        let mut said = self.assess(files);
        if let Some(how) = endless(&said) {
            said = self.assess(files).map(|verdict| Verdict {
                crash: verdict.crash.or(Some(how)),
                ..verdict
            });
        }
        let how = match (&said, endless(&said)) {
            (Err(_), Some(how)) => how,
            (Err(why), None) if broke == Some(&*format!("{why:#}")) => "broke its check again",
            _ => return said,
        };
        // It is not the answer if a check does not work without it either. No guard has
        // run before there was an answer.
        self.assess(came)?;
        for guard in &self.mission.guards {
            self.test_command(came, &guard.verify, guard.timeout_ms, &|| Ok(()))?;
        }
        Ok(Verdict::new(false, Some(how)))
    }

    /// Whether this is Spool's own command, and whether it runs tests for a proof. Inside a
    /// project it runs none before there is a change.
    fn proves(&self, files: &Map<String>, command: &[String]) -> (bool, bool) {
        let own = crate::upkeep::ours(&command[0]);
        let proof = command.get(1).is_some_and(|name| name == "prove");
        let project = command.iter().any(|arg| arg == "--project");
        (own, own && proof && (!project || *files != self.files))
    }

    /// Why no file of this job can go, or nothing.
    pub(crate) fn needs_all(&self) -> Option<&'static str> {
        let guards = self.mission.guards.iter().map(|guard| &guard.verify);
        let mut all = std::iter::once(&self.mission.verify).chain(guards);
        let own = |command: &&Vec<String>| crate::upkeep::ours(&command[0]);
        let proof = |command: &Vec<String>| command.get(1).is_some_and(|name| name == "prove");
        if all.clone().filter(own).any(|command| !proof(command)) {
            return Some("The check reads all files of this job, so each has to stay.");
        }
        self.pool.check_inside.as_ref()?;
        // The Spool in there can be an older one, and would take the file for one that stays.
        let asks = |command: &Vec<String>| {
            let ask = [&*command[0], "prove", "--gone=it", "--help"].map(str::to_owned);
            let dir = crate::storage::Folder::new()?;
            sandbox::run(self.pool, &ask, dir.path(), 30_000, &[])
        };
        let old = |command| !asks(command).is_ok_and(|out| out.success);
        all.find(own).filter(|command| old(command)).map(|_| {
            "The check runs in a sandbox with an older Spool, which cannot tell that a file is \
             gone. So leave it in its place."
        })
    }

    /// The files of this job that are not there any more.
    fn gone<'a>(&'a self, files: &'a Map<String>) -> impl Iterator<Item = &'a String> {
        let all = self.files.keys().chain(&self.mission.gone);
        all.filter(|name| !files.contains_key(*name))
    }

    /// Room for a check on this computer. Those of Spool only read the answer,
    /// except for the proof of a change, which runs tests. A factory in a temp folder leaves
    /// all others alone.
    fn turn(&self, files: &Map<String>, command: &[String]) -> Option<cores::Turn> {
        let (own, proof) = self.proves(files, command);
        ((!own || proof) && !crate::storage::trial(self.state))
            .then(|| cores::take_proof(proof && crate::prove::parallel_requested(command)))
    }

    /// The same, or how the proof of the change ended on another computer meanwhile. A
    /// sandbox is set up for this computer alone, so its checks stay here.
    fn room(
        &self,
        files: &Map<String>,
        command: &[String],
    ) -> Result<Option<cores::Turn>, (String, crate::checks::Said)> {
        let hosts = crate::fleet::checkers(self.pool);
        let whole = self.gone(files).next().is_none();
        let alone = hosts.is_empty() || self.pool.check_inside.is_some() || !whole;
        if alone || self.mission.began.is_some() || !self.proves(files, command).1 {
            return Ok(self.turn(files, command));
        }
        crate::checks::elsewhere(hosts, command, files).map(Some)
    }

    fn test_command(
        &self,
        files: &Map<String>,
        command: &[String],
        timeout_ms: u64,
        admitted: &dyn Fn() -> Result<()>,
    ) -> Result<Tested> {
        // It can take a while, so it is no part of the time for the check.
        let room = self.room(files, command);
        self.verify_inputs()?;
        let _turn = match room {
            Ok(turn) => turn,
            Err((computer, said)) => {
                admitted()?;
                // As `spool prove` answers here.
                let stdout = match &said {
                    Ok(old) => crate::prove::proven(old),
                    Err(why) => json!({"version":1,"failed":[why]}),
                };
                let proven = crate::transport::Output {
                    success: said.is_ok(),
                    code: Some(said.is_err().into()),
                    signal: None,
                    stdout: stdout.to_string().into_bytes(),
                };
                return Ok(Tested {
                    out: proven,
                    crash: None,
                    computer: Some(computer),
                });
            }
        };
        // The folder has the files of the job and not all of the project.
        let mut own = command.to_vec();
        let proves = self.proves(files, command).1;
        // The Spool in a sandbox can be an older one.
        if proves && self.pool.check_inside.is_none() {
            own.insert(2, format!("--within={}", timeout_ms / 1000));
        }
        // Without it, what an earlier job made would count as proof of this one.
        let began = self.mission.began.as_ref().filter(|_| proves);
        let began = began.map(|files| {
            let dir = crate::storage::Folder::new()?;
            self.mission.place(dir.path(), files)?;
            Ok::<_, anyhow::Error>(dir)
        });
        let began = began.transpose()?;
        if let Some(dir) = &began {
            own.insert(2, "--began".into());
            let dir = dir.path().to_str().context("expected a UTF-8 path")?;
            own.insert(3, dir.into());
        }
        if proves
            && !own
                .iter()
                .any(|arg| matches!(&**arg, "--project" | "--shorter" | "--part"))
        {
            own.insert(2, "--part".into());
        }
        // The project has these still, and the folder alone does not say that they were here.
        if proves {
            for name in self.gone(files) {
                own.insert(2, format!("--gone={name}"));
            }
        }
        // What the project's checks get, its tests need here too.
        let project = crate::prove::project(command).filter(|_| proves);
        let env = project.map_or_else(Vec::new, |project| {
            crate::checks::variables(&project, &self.mission.writable)
        });
        let once = || {
            let dir = crate::storage::Folder::new()?;
            self.mission.place(dir.path(), files)?;
            admitted()?;
            let out = sandbox::run(self.pool, &own, dir.path(), timeout_ms, &env)?;
            Ok::<_, anyhow::Error>((dir, out))
        };
        let (mut dir, mut out) = once()?;
        let crash = out.crash();
        // The computer can be the reason that a program crashes. The second time
        // in a row it is the change, and that is an answer.
        if crash.is_some() {
            (dir, out) = once()?;
        }
        // Exit 2 stays held. Only this program's own proof may name a stage.
        let held = crate::queue::proof_stage(command, &out.stdout);
        ensure!(
            matches!(out.code, Some(0 | 1)) || out.crash().is_some(),
            "{}",
            crate::queue::held_why(out.code, held)
        );
        self.verify_inputs()?;
        for (name, body) in files {
            let rel = Path::new(name);
            ensure!(
                rel.is_relative()
                    && !rel.components().any(|part| {
                        matches!(
                            part,
                            std::path::Component::ParentDir
                                | std::path::Component::RootDir
                                | std::path::Component::Prefix(_)
                        )
                    }),
                "verifier replaced its input with a link: {name}"
            );
            let mut path = dir.path().to_path_buf();
            let parts: Vec<_> = rel.iter().collect();
            for (index, part) in parts.iter().enumerate() {
                path.push(part);
                let meta = fs::symlink_metadata(&path)
                    .with_context(|| format!("cannot read {name} after the check"))?;
                let intact = if index + 1 == parts.len() {
                    meta.is_file()
                } else {
                    meta.is_dir()
                };
                ensure!(intact, "verifier replaced its input with a link: {name}");
            }
            let after =
                fs::read(&path).with_context(|| format!("cannot read {name} after the check"))?;
            ensure!(
                after == body.as_bytes(),
                "verifier modified its inputs: {name}"
            );
        }
        Ok(Tested {
            out,
            crash,
            computer: None,
        })
    }

    pub fn execute(&self, id: &str, choice: Option<Choice>) -> Result<Record> {
        self.execute_bound(id, choice, None)
    }

    pub fn input_hash(&self) -> Result<String> {
        hash(&(self.mission, &self.files, &self.verifier))
    }

    pub fn write_plan(
        &self,
        dir: &Path,
        id: &str,
        c: Choice,
        batch: Option<&str>,
    ) -> Result<Record> {
        let mut record = Record {
            batch_sha256: batch.map(str::to_owned),
            id: id.to_string(),
            input_sha256: self.input_hash()?,
            pool_sha256: hash(self.pool)?,
            policy_sha256: c.policy,
            action: c.action,
            live: self.permissions.live,
            status: "running".into(),
            units: 0,
            events: vec![],
            candidate_sha256: None,
            replies: Map::new(),
            hint_ids: Default::default(),
            looked: Default::default(),
            unfinished: vec![],
        };
        let mut plan = json!({
            "action":record.action, "why":c.why, "learning":c.learning,
            "all_in":self.permissions.all_in, "next_reset":c.next_reset,
            "policy_sha256":record.policy_sha256, "pool_sha256":record.pool_sha256,
            "input_sha256":record.input_sha256, "excluded":c.excluded,
            "live":record.live, "observations":c.observations
        });
        if let Some(pace) = c.pace {
            plan["pace"] = json!(pace);
        }
        if let Some(placement) = c.placement {
            plan["placement"] = placement;
        }
        if let Some(best) = c.best {
            plan["best"] = json!(best);
        }
        if let Some(second) = c.second {
            plan["second"] = json!(second);
        }
        if c.unproven {
            plan["unproven"] = json!(true);
        }
        if let Some(whole) = &self.mission.piece_of {
            plan["piece_of"] = json!(whole);
        }
        let workers = self.pool.resources.iter();
        let picks: Map<_> = workers
            .filter_map(|(id, r)| Some((id.clone(), r.pick.as_ref()?)))
            .collect();
        if !picks.is_empty() {
            plan["picks"] = json!(picks);
        }
        record.event(dir, "plan", plan)?;
        Ok(record)
    }

    pub fn execute_bound(
        &self,
        id: &str,
        choice: Option<Choice>,
        batch: Option<&str>,
    ) -> Result<Record> {
        self.with_run(id, choice.is_some(), true, |dir| {
            self.execute_locked(dir, id, choice, batch, None, None)
        })
    }

    /// Keep a single lock from snapshot publication or resume preflight through
    /// execution. Fresh turns use the same bound checkpoint checks as resumes.
    pub(crate) fn execute_turn(
        &self,
        id: &str,
        choice: Option<Choice>,
        binding: &str,
        authorize: Option<TurnAuthorization<'_>>,
        prepare: impl FnOnce() -> Result<()>,
    ) -> Result<Record> {
        self.with_run(id, choice.is_some(), true, |dir| {
            prepare()?;
            if let Some(c) = choice {
                self.write_plan(dir, id, c, Some(binding))?;
            }
            match self.execute_locked(dir, id, None, Some(binding), None, authorize) {
                Ok(record) => Ok(record),
                Err(err) => {
                    // A lost reply is a held charge, never an invitation to retry.
                    let saved: Record = read(&dir.join("record.json"))?;
                    if saved.status != "uncertain" || saved.batch_sha256.as_deref() != Some(binding)
                    {
                        return Err(err);
                    }
                    Ok(saved)
                }
            }
        })
    }

    /// The shift has the lease for its jobs, and can let go of it before they end.
    pub(crate) fn resume_queued(
        &self,
        queue: &Queue,
        id: &str,
        binding: Option<&str>,
    ) -> Result<Record> {
        self.with_run(id, false, false, |dir| {
            self.execute_locked(dir, id, None, binding, Some(queue), None)
        })
    }

    fn with_run(
        &self,
        id: &str,
        fresh: bool,
        lease: bool,
        run: impl FnOnce(&Path) -> Result<Record>,
    ) -> Result<Record> {
        let dir = run_dir(self.state, id)?;
        let lease = lease.then(|| crate::upkeep::using_tools(self.state));
        let _lease = lease.transpose()?;
        // The plan is recorded before any call. A folder without a record was
        // left by a crash and holds no work, so a fresh run can take it over.
        let unused = || -> Result<()> {
            let planned = dir.join("record.json").try_exists()?;
            ensure!(!planned, "run directory exists, inspect status or resume");
            Ok(())
        };
        if fresh {
            unused()?;
            fs::create_dir_all(&dir)?;
        } else {
            ensure!(dir.is_dir(), "there is no run called {id}");
        }
        let _guard = lock_run(&dir)?;
        if fresh {
            // Another process may have planned this run before the lock.
            unused()?;
        }
        run(&dir)
    }

    fn execute_locked(
        &self,
        dir: &Path,
        id: &str,
        choice: Option<Choice>,
        batch: Option<&str>,
        queue: Option<&Queue>,
        authorize: Option<TurnAuthorization<'_>>,
    ) -> Result<Record> {
        let mut rec = if let Some(c) = choice {
            self.write_plan(dir, id, c, batch)?
        } else {
            let previous = reopen(self.state, dir, id)?;
            let mut changed = vec![];
            if previous.pool_sha256 != hash(self.pool)? {
                changed.push("the pool");
            }
            if previous.input_sha256 != self.input_hash()? {
                // Only the baseline recorded the files apart from the mission.
                let files = hash(&self.files)?;
                let baseline = previous.events.iter().find(|e| e["event"] == "baseline");
                changed.push(match baseline {
                    Some(e) if e["detail"]["snapshot_sha256"] != files => "a file of the mission",
                    Some(_) => "the mission or a file its check reads",
                    None => "the mission or one of its files",
                });
            }
            ensure!(
                changed.is_empty(),
                "checkpoint inputs changed: {}. Start again with a new --id",
                changed.join(" and ")
            );
            ensure!(
                previous.id == id && previous.batch_sha256.as_deref() == batch,
                "checkpoint inputs changed"
            );
            ensure!(
                previous.all_in() == self.permissions.all_in,
                "resume requires the original --all-in mode"
            );
            if previous.status == "held" {
                if !previous.worker_recovered(&Ledger::load(self.state)?) {
                    return Ok(previous);
                }
            } else if previous.status != "running" && previous.status != "paused" {
                return Ok(previous);
            }
            ensure!(
                !previous.live || self.permissions.live,
                "resume requires --live"
            );
            let recovered = previous.status == "held";
            let mut record = Record {
                live: self.permissions.live,
                status: "running".into(),
                ..previous
            };
            if recovered {
                record.event(dir, "worker_recovered", json!({}))?;
            }
            record
        };
        // A resume may come after a restart, so its sandbox is tried again too.
        sandbox::prove(self.pool)?;
        let sandboxed = self.pool.check_inside.is_some();
        if !rec.events.iter().any(|e| e["event"] == "baseline") {
            // Until then its agent has nothing to do. In all-in mode another one
            // can take over later, so its place is free while this waits.
            let turn = || self.turn(&self.files, &self.mission.verify);
            let _turn = match queue.filter(|_| self.permissions.all_in) {
                Some(queue) => queue.between_calls(&rec.id, turn),
                None => turn(),
            };
            let Verdict {
                passed,
                hints,
                crash,
                ..
            } = self.look(&self.files, || queue?.came(&rec.id))?;
            let mut detail = json!({"passed":passed,"snapshot_sha256":hash(&self.files)?,
                "hint_count":hints.len(),"sandboxed":sandboxed});
            if let Some(how) = crash {
                detail["crashed"] = json!(how);
            }
            if !hints.is_empty() {
                rec.hint_ids.insert(0, hints);
            }
            if passed {
                rec.status = "already_passing".into();
            }
            rec.event(dir, "baseline", detail)?;
            if passed {
                return Ok(rec);
            }
        }
        let action = &self.pool.actions[&rec.action];
        let attempts = action.attempts(self.mission);
        // A committed rejection and its selected hints are one checkpoint.
        let over = |rec: &Record, step| {
            rec.events.iter().any(|e| {
                matches!(
                    e["event"].as_str(),
                    Some("check" | "no_valid_edit" | "looked")
                ) && e["detail"]["step"] == step
            })
        };
        for step in 1..=attempts {
            if over(&rec, step) {
                continue;
            }
            self.verify_inputs()?;
            let units_before = rec.units;
            let attempt = Attempt {
                dir,
                step,
                queue,
                authorize,
            };
            attempt.take_turn(&rec.id)?;
            let Some(reply) = self.attempt(attempt, &mut rec)? else {
                if over(&rec, step) {
                    continue;
                }
                break;
            };
            if self.leads()
                && step < attempts
                && let Some(asked) = crate::lead::asks(&reply)
            {
                crate::lead::look(self, &mut rec, attempt, &asked)?;
                continue;
            }
            let files = with_edits(&self.files, &reply.edits);
            let sha = hash(&files)?;
            // The change that was sent back passes the checks. It is still not
            // what the operator asked for, whichever agent makes it again.
            let revision = self.mission.revision.as_ref();
            let same = revision.is_some_and(|r| r.candidate_sha256 == sha && !r.answers());
            let changed = files != self.files && !same;
            let broke = rec
                .events
                .iter()
                .rev()
                .find(|e| e["event"] == "check_broke" && e["detail"]["step"] == step);
            let broke = broke.and_then(|e| e["detail"]["why"].as_str());
            let check = || {
                let came = queue.and_then(|queue| queue.came(&rec.id));
                self.judge(&files, broke, came.as_ref().unwrap_or(&self.files))
            };
            // While a disk is full, a check that fails says nothing about the answer. That
            // stays, and is judged once there is room. After three such waits a failure counts,
            // since the check may fill the disk by itself.
            let full = || storage::full(self.state);
            let no_room =
                |e: &&serde_json::Value| e["event"] == "paused" && e["detail"]["reason"] == NO_ROOM;
            let waited = rec.events.iter().filter(no_room);
            let waited = waited.filter(|e| e["detail"]["step"] == step).count();
            if changed && rec.events.last().is_some_and(|e| no_room(&e)) && full() {
                rec.status = "paused".into();
                save(&dir.join("record.json"), &rec)?;
                return Ok(rec);
            }
            let Verdict {
                passed,
                hints,
                crash,
                computer,
                old,
                ..
            } = if changed {
                let said = queue.map_or_else(check, |queue| queue.between_calls(&rec.id, check));
                let failed = said.as_ref().map_or(true, |verdict| !verdict.passed);
                if failed && waited < 3 && full() {
                    rec.status = "paused".into();
                    rec.event(dir, "paused", json!({"step":step,"reason":NO_ROOM}))?;
                    return Ok(rec);
                }
                if let Err(why) = &said {
                    let detail = json!({"step":step,"why":format!("{why:#}")});
                    rec.event(dir, "check_broke", detail)?;
                }
                said?
            } else {
                // Exact original bytes already failed the frozen baseline.
                let known = rec.hint_ids.get(&0).filter(|_| !same);
                Verdict {
                    hints: known.cloned().unwrap_or_default(),
                    ..Verdict::new(false, None)
                }
            };
            let hint_count = hints.len();
            if hint_count > 0 {
                rec.hint_ids.insert(step, hints);
            }
            if passed {
                keep_candidate(dir, self.mission, &files)?;
                rec.candidate_sha256 = Some(sha.clone());
                rec.status = "verified".into();
            } else if step == attempts || self.leads() {
                rec.status = "failed".into();
            }
            let mut detail = json!({"step":step,"changed":changed,"passed":passed,
                "snapshot_sha256":sha,"hint_count":hint_count});
            // Unchanged files are not checked again.
            if changed {
                detail["sandboxed"] = json!(sandboxed);
                let (added, removed) = lines(&self.files, &files);
                detail["added"] = json!(added);
                detail["removed"] = json!(removed);
            }
            if same {
                detail["sent_back"] = json!(true);
            }
            if let Some(how) = crash {
                detail["crashed"] = json!(how);
            }
            if let Some(computer) = computer {
                detail["computer"] = json!(computer);
            }
            if !old.is_empty() {
                detail[crate::prove::old::KEY] = json!(old);
            }
            rec.event(dir, "check", detail)?;
            if passed || self.leads() {
                break;
            }
            if step < attempts && rec.units > units_before && !attempt.checkpoint_requested()? {
                self.refresh_after_check(&rec, step)?;
            }
        }
        Ok(rec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_routes_name_wire_bytes_without_admitting() -> Result<()> {
        let state = tempfile::tempdir()?;
        let mission: Mission = serde_json::from_value(json!({
            "version":1,"family":"repair","goal":"Finish the job.","root":".",
            "files":["code"],"writable":["code"],"verify":["unused"],"budget":1
        }))?;
        let pool: Pool = serde_json::from_value(json!({
            "version":1,"default":"a",
            "resources":{
                "a":{"group":"first","command":["unused"],"units":1,"context_bytes":512},
                "b":{"group":"second","command":["unused"],"units":1,"context_bytes":1024}
            },
            "groups":{
                "first":{"slots":1,"limit":10,"billing":"local"},
                "second":{"slots":1,"limit":10,"billing":"local"}
            },
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}
        }))?;
        for body in ["\\".repeat(700), "🙂".repeat(350)] {
            assert!(body.chars().count() < 1024);
            let files = Map::from([("code".into(), body)]);
            let needed = InputSizes::minimum(&mission, &files)?.writer;
            assert!(needed > 1024);
            let engine = Engine {
                pool: &pool,
                state: state.path(),
                permissions: &crate::Permissions::default(),
                mission: &mission,
                files,
                verifier: Map::new(),
                plans: Default::default(),
            };
            let ledger = Ledger::default();
            let result = engine.choose_on(None, None, false, &ledger, &mut Map::new(), 100);
            let Err(error) = result else {
                panic!("an oversized job was admitted");
            };
            let why = error.to_string();
            assert_eq!(
                compact_input_size(&why),
                Some(input_note(&[("writer", needed, 1024)]))
            );
            assert!(ledger.pending.is_empty());
            let mut fits = pool.clone();
            fits.resources.get_mut("b").unwrap().context_bytes = needed;
            let engine = Engine {
                pool: &fits,
                ..engine
            };
            let choice = engine.choose_on(None, None, false, &ledger, &mut Map::new(), 100)?;
            assert_eq!(choice.action, "b");
            assert!(ledger.pending.is_empty());
        }
        Ok(())
    }

    #[test]
    fn mixed_exclusions_and_malformed_receipts_have_no_size_summary() {
        let size = InputTooLarge {
            worker: "private-worker".into(),
            role: "reader",
            bytes: 201,
            limit: 200,
        };
        let mut on = Map::from([("a".into(), size.to_string())]);
        let sizes = Map::from([("a".into(), size)]);
        let note = size_note(&on, &sizes).unwrap();
        let why = format!("Nobody can take this job now.\n{note}\n  private-worker");
        assert_eq!(compact_input_size(&why), Some(note));
        on.insert("b".into(), "quota exhausted".into());
        assert!(size_note(&on, &sizes).is_none());
        for bad in [
            "reader minimum request private bytes, largest rejected limit 200 bytes",
            "writer minimum request 100 bytes, largest rejected limit 200 bytes",
            "unknown minimum request 201 bytes, largest rejected limit 200 bytes",
            "reader minimum request 201 bytes, largest rejected limit 200 bytes; reader minimum request 202 bytes, largest rejected limit 200 bytes",
        ] {
            let why = format!("Nobody can take this job now.\n{INPUT_NOTE}{bad}{INPUT_SPLIT}");
            assert!(compact_input_size(&why).is_none());
        }
    }

    #[test]
    fn routing_occupancy_at_scale() -> Result<()> {
        let state = tempfile::tempdir()?;
        let mission: Mission = serde_json::from_value(json!({
            "version":1,"family":"repair","goal":"Finish the job.","root":".",
            "files":["code"],"writable":["code"],"verify":["unused"],"budget":1,"timeout_ms":2000
        }))?;
        for all_in in [false, true] {
            for total in [10, 100, 1_000] {
                let mut pool = json!({
                    "version":1,"default":"agent-0000","resources":{},"groups":{},"actions":{}
                });
                let mut ledger = Ledger::default();
                for n in 0..total {
                    let id = format!("agent-{n:04}");
                    let group = format!("group-{n:04}");
                    pool["resources"][&id] =
                        json!({"group":group,"command":["unused"],"units":1,"context_bytes":4096});
                    pool["groups"][&group] = json!({"slots":2,"limit":10,"billing":if all_in {"subscription"} else {"local"}});
                    pool["actions"][&id] = json!({"writer":id});
                    ledger.pending.insert(
                        id,
                        Reservation {
                            groups: vec![group],
                            step: 0,
                            role: "writer".into(),
                            total_units: 1,
                            until: None,
                            first: false,
                        },
                    );
                }
                let pool: Pool = serde_json::from_value(pool)?;
                let engine = Engine {
                    pool: &pool,
                    state: state.path(),
                    permissions: &crate::Permissions {
                        all_in,
                        ..Default::default()
                    },
                    mission: &mission,
                    files: Map::new(),
                    verifier: Map::new(),
                    plans: Default::default(),
                };
                LEDGER_CLONES.set(0);
                RESERVATION_VISITS.set(0);
                let choice = engine.choose_on(None, None, false, &ledger, &mut Map::new(), 100)?;
                assert_eq!(choice.action, "agent-0000");
                assert!(choice.excluded.is_empty(), "{:?}", choice.excluded);
                println!(
                    "{total} actions and reservations, all_in={all_in}: ledger_clones={}, reservation_visits={}",
                    LEDGER_CLONES.get(),
                    RESERVATION_VISITS.get()
                );
                assert_eq!(LEDGER_CLONES.get(), 0);
                assert_eq!(RESERVATION_VISITS.get(), total);
            }
        }
        Ok(())
    }

    #[test]
    fn a_line_that_only_moved_is_no_new_line() {
        let files = |files: &[(&str, &str)]| -> Map<String> {
            let own = |(name, text): &(&str, &str)| (name.to_string(), text.to_string());
            files.iter().map(own).collect()
        };
        let before = files(&[("a", "one\ntwo\ntwo\nthree\n"), ("b", "same\n")]);
        let after = files(&[("a", "three\none\ntwo\nfour\nfive\n"), ("b", "same\n")]);
        assert_eq!(lines(&before, &after), (2, 1));
        // In another file it is new.
        let moved = files(&[("a", "same\n"), ("b", "")]);
        let from = files(&[("a", ""), ("b", "same\n")]);
        assert_eq!(lines(&from, &moved), (1, 1));
    }

    #[test]
    fn quota_receipts_require_a_bounded_unambiguous_object_and_terminal_code() {
        let code = Some(75);
        let good = br#"{ "status": "quota_paused", "version": 1 }"#;
        assert!(confirmed_pause(code, good).is_some());
        for other in [None, Some(0), Some(1)] {
            assert!(confirmed_pause(other, good).is_none());
        }
        for bad in [
            r#"[1,"quota_paused"]"#,
            r#"{"version":1,"status":"quota_paused","edits":{}}"#,
            r#"{"version":1,"version":1,"status":"quota_paused"}"#,
            r#"{"version":1,"status":"success","status":"quota_paused"}"#,
            r#"{"version":2,"status":"quota_paused"}"#,
            r#"{"version":1,"status":"quota_paused"}{}"#,
        ] {
            assert!(confirmed_pause(code, bad.as_bytes()).is_none());
        }
        assert!(confirmed_pause(code, &[&[b' '; 256][..], good].concat()).is_none());
    }

    #[test]
    fn only_a_receipt_with_unfinished_work_is_long() {
        let long = "x".repeat(1000);
        let said = |status: &str, more: &str| {
            let raw = format!(r#"{{"version":1,"status":"{status}",{more}}}"#);
            receipt(raw.as_bytes(), status).map(|said| said.unfinished)
        };
        let work = format!(r#""unfinished":{{"a":"{long}","b":null}}"#);
        for status in ["quota_paused", "worker_stopped"] {
            let edits = said(status, &work).unwrap();
            assert_eq!(edits["a"].as_ref(), Some(&long));
            assert_eq!(edits["b"], None);
        }
        for (status, more) in [
            ("edit_rejected", work.as_str()),
            ("uncertain", &work),
            (
                "quota_paused",
                &format!(r#""unfinished":{{}}{}"#, " ".repeat(300)),
            ),
            (
                "quota_paused",
                &format!(r#""unfinished":{{"a":"{long}","a":"x"}}"#),
            ),
            (
                "quota_paused",
                &format!(r#""unfinished":{{"a":1,"b":"{long}"}}"#),
            ),
            ("worker_stopped", &format!(r#"{work},"edits":{{}}"#)),
        ] {
            assert!(said(status, more).is_none(), "{status} {more}");
        }
    }

    #[test]
    fn a_stage_is_taken_only_from_a_short_exact_receipt() {
        let told = |raw: &[u8]| receipt(raw, "uncertain").and_then(|said| said.stage);
        for stage in [
            "deadline",
            "transport",
            "signed_out",
            "no_model",
            "no_connection",
            "no_answer",
            "stream_decode",
            "session",
            "init_policy",
            "event_shape",
            "terminal",
            "text_mismatch",
            "usage",
            "proposal_json",
            "proposal_shape",
            "reply_size",
            "context",
            "refused",
        ] {
            let raw = serde_json::to_vec(&json!({"version":1,"status":"uncertain","stage":stage}))
                .unwrap();
            assert_eq!(told(&raw).as_deref(), Some(stage));
            assert!(receipt(&raw, "worker_stopped").is_none());
            assert!(told(&[&[b' '; 256][..], &raw].concat()).is_none());
        }
        for bad in [
            r#"[1,"uncertain","deadline"]"#,
            r#"{"version":1,"status":"uncertain"}"#,
            r#"{"version":1,"status":"uncertain","stage":"private"}"#,
            r#"{"version":1,"status":"uncertain","stage":{"deadline":null}}"#,
            r#"{"version":1,"status":"uncertain","stage":"deadline","stage":"terminal"}"#,
            r#"{"version":1,"status":"uncertain","stage":"deadline","error":"private"}"#,
            r#"{"version":1,"status":"uncertain","stage":"deadline"}{}"#,
            r#"{"version":2,"status":"uncertain","stage":"deadline"}"#,
            r#"{"version":1,"status":"success","stage":"deadline"}"#,
        ] {
            assert!(told(bad.as_bytes()).is_none());
        }
    }

    #[test]
    fn handoff_shares_the_reservation_instant_and_only_debits_readers() -> Result<()> {
        let pool: Pool = serde_json::from_value(json!({
            "version":1,"default":"pair",
            "groups":{"shared":{"slots":1,"limit":10,"billing":"local","windows":["cap"]}},
            "windows":{"cap":{"kind":"periodic","limit":2,"seconds":10}},
            "resources":{
                "r":{"group":"shared","command":["unused"],"units":1,"context_bytes":4096},
                "w":{"group":"shared","command":["unused"],"units":1,"context_bytes":4096}
            },
            "actions":{"pair":{"readers":["r"],"writer":"w"}}
        }))?;
        let dir = tempfile::tempdir()?;
        let state = dir.path();
        let action = &pool.actions["pair"];
        change(state, |ledger| {
            ledger.stage_at(&pool, &action.readers, 8)?;
            Ok(())
        })?;
        let reserve = |at| {
            change(state, |ledger| {
                stage_dispatch(ledger, &pool, &action.readers, Some(&action.writer), at)?;
                Ok(())
            })
        };
        // At second 9 the reader fits alone. Its writer must fit before any
        // debit can be committed. At second 10 the complete pair fits.
        assert!(reserve(9).is_err());
        assert_eq!(Ledger::load(state)?.spent["shared"], 1);
        reserve(10)?;
        let ledger = Ledger::load(state)?;
        assert_eq!(ledger.spent["shared"], 2);
        assert_eq!(ledger.usage.remaining(&pool, "cap", 10)?, 1);
        Ok(())
    }

    #[test]
    fn routing_trials_share_quota_between_stages_but_not_between_candidates() -> Result<()> {
        let pool: Pool = serde_json::from_value(json!({
            "version":1,"default":"pair",
            "groups":{"shared":{"slots":2,"limit":10,"billing":"local","windows":["cap"]}},
            "windows":{"cap":{"kind":"periodic","limit":2,"seconds":10}},
            "resources":{
                "r":{"group":"shared","command":["unused"],"units":1,"context_bytes":4096},
                "w":{"group":"shared","command":["unused"],"units":1,"context_bytes":4096}
            },
            "actions":{"pair":{"readers":["r"],"writer":"w"},"solo":{"writer":"w"},
                       "crowd":{"readers":["r","w"],"writer":"w"}}
        }))?;
        let mission: Mission = serde_json::from_value(json!({
            "version":1,"family":"repair","goal":"Finish the job.","root":".",
            "files":["code"],"writable":["code"],"verify":["unused"],"budget":3,"timeout_ms":2000
        }))?;
        let dir = tempfile::tempdir()?;
        let mut ledger = Ledger::default();
        ledger.stage_at(&pool, &["r".into()], 8)?;
        ledger.sessions.insert("kept".into(), ("shared".into(), 20));
        let engine = Engine {
            pool: &pool,
            state: dir.path(),
            permissions: &crate::Permissions::default(),
            mission: &mission,
            files: Map::new(),
            verifier: Map::new(),
            plans: Default::default(),
        };
        let choose = |at| engine.choose_on(None, None, false, &ledger, &mut Map::new(), at);
        let before = choose(9)?;
        assert_eq!(before.action, "solo");
        assert_eq!(before.excluded["pair"], "quota exhausted in window cap");
        assert_eq!(before.excluded["crowd"], "no free slots in shared");
        let after = choose(10)?;
        assert_eq!(after.action, "pair");
        assert_eq!(after.excluded["crowd"], "no free slots in shared");
        assert_eq!(ledger.spent["shared"], 1);
        assert_eq!(ledger.usage.remaining(&pool, "cap", 9)?, 1);
        Ok(())
    }
}
