//! What can wait for a person. Each source looks at what Spool knows already and
//! contacts nobody.
use super::*;
use crate::{
    access, agents,
    contribute::{receive, turned_away, waiting},
    engine,
    fleet::LOCAL,
    hands, holdings, kit, lead, offers,
    queue::{self, after},
    rehearsal,
    report::countdown,
    requests, service,
    show::usd,
    sign_ins,
    store::Ledger,
    team, teammates, topology,
    trace::{long, many},
    upkeep,
};
use std::{cell::OnceCell, collections::BTreeMap, time::UNIX_EPOCH};

/// Whether Spool itself reads Claude's usage page here. Elsewhere Chrome's extension does.
pub(super) fn has_page(pool: &Pool) -> bool {
    cfg!(target_os = "macos") && offers::tracks_duet(pool)
}

/// Why none of the agents may do a job.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Bar<'a> {
    /// No agent of this pool can.
    Nobody,
    /// Somebody can, once the agents start again.
    Start,
    /// Those who can are switched off.
    Off(Vec<&'a str>),
    /// Those who can are paid for each call, as far as Spool knows. No start allows that by itself.
    Costs(Vec<&'a str>),
}

struct See<'a> {
    pool: &'a Pool,
    state: &'a Path,
    book: &'a Book,
    data: &'a Value,
    at: u64,
    jobs: Vec<&'a Value>,
    loops: Vec<Value>,
    /// The plans that do not go on by themselves.
    plans: BTreeMap<String, Value>,
    /// The missions of the jobs that wait for an agent.
    stuck: OnceCell<Vec<(&'a Value, Mission)>>,
}

pub(super) fn all(pool: &Pool, state: &Path, book: &Book, data: &Value) -> Vec<Entry> {
    let jobs = data["queue"]["jobs"].as_array();
    let see = See {
        pool,
        state,
        book,
        data,
        at: data["as_of"].as_u64().unwrap_or(0),
        jobs: jobs.into_iter().flatten().collect(),
        loops: improve::loops(state),
        plans: queue::stopped_plans(state, data["pool_sha256"].as_str()),
        stuck: OnceCell::new(),
    };
    [
        See::ended,
        See::plans,
        See::questions,
        See::requests,
        See::passing,
        See::decisions,
        See::steps,
        See::queue,
        See::unread,
        See::oversized,
        See::computers,
        See::sign_ins,
        See::outgrown_tools,
        See::strays,
        See::credits,
        See::page,
        See::endings,
        See::agents,
        See::team,
        See::mates,
        See::deliveries,
        See::strangers,
        See::maintainers,
        See::software,
    ]
    .iter()
    .flat_map(|source| source(&see))
    .map(Entry::dress)
    .collect()
}

const DAY: u64 = 24 * HOUR;

/// One teammate does not bury what all others ask. Its next one follows once these are answered.
fn oldest(entries: impl Iterator<Item = Entry>) -> Vec<Entry> {
    let mut rows = BTreeMap::<_, Vec<_>>::new();
    for entry in entries {
        let mine = rows.entry((entry.from.clone(), entry.kind));
        mine.or_default().push(entry);
    }
    for mine in rows.values_mut().filter(|mine| mine.len() > MAX_OPEN) {
        let more = mine.len() - MAX_OPEN;
        mine.truncate(MAX_OPEN);
        let last = &mut mine[MAX_OPEN - 1].why;
        write!(last, " More from it that wait after this one: {more}.").expect("a string");
    }
    rows.into_values().flatten().collect()
}
/// What the agent hears that starts over on work that failed.
const AGAIN: &str =
    "Nobody could finish this so far. Find out why first, and then take another way.";
const REQUESTS: &str = "https://spoolsf.com/docs/requests#the-check-has-to-be-able-to-fail";
const SANDBOX: &str = "https://spoolsf.com/docs/sandbox#what-spool-tries-first";
/// How a person gives work to an agent with a computer of its own.
const DUET: &str = "https://spoolsf.com/docs/persistent-agents";
const ELSEWHERE: &str = "It goes on with something else until you answer.";

pub(super) fn said<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

/// Its beginning, in at most so many characters.
pub(super) fn excerpt(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.into(),
    }
}

/// This computer needs no name.
fn on(host: &str) -> String {
    match host {
        LOCAL => "this computer".into(),
        host => host.into(),
    }
}

/// That this one may work although it can cost money. Nobody says that from a phone.
fn may_cost(agent: &agents::Agent) -> Answer {
    let run = ["pool", "--connect", &agent.id, "--may-cost-money"];
    let label = format!("Let {} work", agent.name);
    let answer = Answer {
        id: agent.id.clone(),
        ..Answer::new("", &label, &run)
    };
    answer.here()
}

/// A person signs in in a terminal, which Spool opens where it can. A second account of a tool
/// has a name of its own.
fn sign_in(tool: &str, host: &str, done: String) -> Answer {
    if !sign_ins::opens(tool) {
        return Answer::open(
            "Sign in",
            "signin",
            &["access", "--refresh", "--host", host],
        );
    }
    let run = ["access", "--sign-in", tool, "--host", host];
    let doing = "Sign in in the window that opened. Spool goes on when you are done.";
    let press = Answer::new(SIGN_IN, "Sign in", &run).slow(doing, done);
    if sign_ins::by_code(tool) {
        press
    } else {
        press.here()
    }
}

impl<'a> See<'a> {
    /// It was approved for the pool as it was, so no shift takes it.
    fn old(&self, row: &Value) -> bool {
        let pins = ["plan", "grant_sha256", "team_sha256"];
        row["pool_sha256"] != self.data["pool_sha256"] && pins.iter().any(|pin| !row[pin].is_null())
    }

    /// One that goes on until somebody stops it also counts between two shifts.
    fn working(&self) -> bool {
        let q = &self.data["queue"];
        q["consumer_active"] == true || q["kept"].is_object()
    }

    /// Its checks did not even begin, since the sandbox of the pool does not start.
    fn unfenced(&self, job: &str) -> bool {
        let path = self.state.join("queue/jobs").join(job).join("receipt.json");
        let receipt: Option<Value> = read(&path).ok();
        receipt.is_some_and(|receipt| said(&receipt, "why").starts_with(crate::sandbox::BROKEN))
    }

    /// Whether the first check of a job ran. A split job does without one, and others work on it.
    fn checked(&self, job: &str) -> bool {
        let split = self.state.join("queue/jobs").join(job).join("split.json");
        let record = run_dir(self.state, &format!("q-{job}")).ok();
        let record: Option<Record> = record.and_then(|dir| read(&dir.join("record.json")).ok());
        split.is_file()
            || record.is_some_and(|record| record.events.iter().any(|e| e["event"] == "baseline"))
    }

    fn mission(&self, job: &str) -> Option<Mission> {
        let path = self.state.join("queue/jobs").join(job);
        read(&path.join("mission.json")).ok()
    }

    fn stuck(&self) -> &[(&'a Value, Mission)] {
        self.stuck.get_or_init(|| {
            let waits = |row: &&&Value| {
                !self.old(row)
                    && matches!(said(row, "status"), "blocked" | "paused")
                    && !after::explains(said(row, "reason"))
            };
            let load = |row: &&'a Value| Some((*row, self.mission(said(row, "id"))?));
            self.jobs.iter().filter(waits).filter_map(load).collect()
        })
    }

    /// Jobs that a person has to decide about, and those that ended without what
    /// they were for.
    fn ended(&self) -> Vec<Entry> {
        let mut out = vec![];
        for row in &self.jobs {
            let (id, status, reason) = (said(row, "id"), said(row, "status"), said(row, "reason"));
            // The loop takes care of its own jobs and tries something else.
            let whole = row["piece"]["of"].as_str();
            if improve::origin(&self.loops, whole.unwrap_or(id)).is_some() {
                continue;
            }
            let entry = |kind, answers: Vec<Answer>| Entry {
                job: Some(id.into()),
                waiting: (kind != FAILED && kind != REVIEW).into(),
                since: row["updated_at"].as_u64(),
                answers,
                ..Entry::new(kind, id, "", "")
            };
            let cancel = Answer::new("cancel", "", &["queue", "cancel", id]);
            let retry = Answer::new("retry", "", &["queue", "retry", id]);
            let run = format!("q-{id}");
            out.push(match (status, reason) {
                ("held", "lost_calls") => continue,
                // It goes on by itself in any case.
                ("uncertain", _) if self.book.all_in => continue,
                ("uncertain", _) if row["until"].as_u64().is_some_and(|end| end > self.at) => {
                    let settle = ["settle", &run, "--workers-stopped"];
                    entry("unclear", vec![Answer::new("stopped", "", &settle).here()])
                }
                ("queued" | "blocked" | "paused" | "interrupted" | "held", _) if self.old(row) => {
                    // Its plan says what would bring both back.
                    let plan = self.plans.get(said(row, "plan"));
                    if plan.is_some_and(|plan| plan["changed"].is_array()) {
                        continue;
                    }
                    Entry {
                        waiting: 0,
                        ..entry("stale", vec![cancel, Answer::go("")])
                    }
                }
                ("held", "input_changed") => {
                    let which = Answer::open("", "job", &["queue", "describe", id]);
                    entry("changed", vec![retry, cancel, which])
                }
                // Its question is an entry of its own.
                ("held", "asked") if self.asks(id) => continue,
                ("held", "asked") => Entry {
                    case: "held.asked",
                    ..entry(HELD, vec![retry, cancel])
                },
                ("held", _) if self.unfenced(id) => Entry {
                    case: "held.sandbox",
                    ..entry(HELD, vec![retry, cancel, Answer::open("", SANDBOX, &[])])
                },
                ("held", _) => {
                    let broke = reason == "execution_error";
                    let begun = row["units"].as_u64() != Some(0) || broke && self.checked(id);
                    let why = row["why"].as_str().filter(|_| broke);
                    Entry {
                        case: if broke && !begun { "held.start" } else { HELD },
                        cause: why.map(Into::into),
                        ..entry(HELD, vec![retry, cancel])
                    }
                }
                ("paused", "requires_original_mode") => {
                    let first = queue::first_options(self.state, id);
                    let first = first.unwrap_or_else(|| words(&["--help"]));
                    let run = [words(&["queue", "work"]), first].concat();
                    let run: Vec<_> = run.iter().map(String::as_str).collect();
                    entry("mode", vec![Answer::open("", "work", &run), cancel])
                }
                ("failed" | "verified", _) if self.over(row) => continue,
                // The whole job says what came of it.
                ("failed" | "verified", _) if whole.is_some() => continue,
                // Its plan stands still for it, and says so.
                ("failed", _) if self.stopped(row) => continue,
                ("blocked", after::CLASH) => {
                    let look = Answer::open("", "job", &["queue", "status", id]);
                    Entry {
                        case: "plan.clash",
                        ask: format!("Look at why {} cannot begin.", words::work(id)),
                        why: format!("{} No agent works on it before.", said(row, "why")),
                        ..entry("plan", vec![look, cancel])
                    }
                }
                ("failed", _) => {
                    let (text, answers) = self.another(row);
                    let text = Some(text);
                    match self.behind(id) {
                        0 => Entry {
                            text,
                            ..entry(FAILED, answers)
                        },
                        // Failed jobs can be let go one by one, but not one that others need.
                        waiting => {
                            let wait = if waiting == 1 { "waits" } else { "wait" };
                            let jobs = crate::trace::many(waiting as u64, "job");
                            Entry {
                                case: "plan.behind",
                                ask: format!(
                                    "No agent could finish {}, and others need it. Try again?",
                                    words::work(id)
                                ),
                                waiting,
                                text,
                                why: format!(
                                    "Every try failed its check or used up its budget. {jobs} \
                                     {wait} behind it and cannot begin before it has passed."
                                ),
                                ..entry("plan", answers)
                            }
                        }
                    }
                }
                ("verified", _) => Entry {
                    text: Some(self.again(row, "")),
                    ..entry(
                        REVIEW,
                        vec![
                            Answer::go(""),
                            Answer::open("", "change", &["queue", "patch", id]),
                        ],
                    )
                },
                _ => continue,
            });
        }
        out
    }

    /// How many jobs wait for this one, also behind others that do.
    fn behind(&self, id: &'a str) -> usize {
        let (mut all, mut next) = (BTreeSet::new(), vec![id]);
        while let Some(id) = next.pop() {
            for row in &self.jobs {
                let mut ahead = row["after"].as_array().into_iter().flatten();
                if ahead.any(|job| job == id) && all.insert(said(row, "id")) {
                    next.push(said(row, "id"));
                }
            }
        }
        all.len()
    }

    /// Whether a plan waits for this job, which failed.
    fn stopped(&self, row: &Value) -> bool {
        let plan = self.plans.get(said(row, "plan"));
        plan.is_some_and(|plan| plan["status"] == "stopped" && plan["job"] == row["id"])
    }

    /// Plans that do not go on by themselves. Failed jobs can be let go one by one, but behind
    /// such a step waits all that was meant to come after it.
    fn plans(&self) -> Vec<Entry> {
        let mut out = vec![];
        for (id, plan) in &self.plans {
            let (job, passed) = (said(plan, "job"), plan["passed"].as_u64().unwrap_or(0));
            let entry = |case, key: &str, ask: &str, why: &str, answers| Entry {
                case,
                answers,
                ..Entry::new("plan", &format!("{id}-{key}"), ask, why)
            };
            let look = || Answer::open("See how far it is", "queue", &["queue", "status"]);
            match said(plan, "status") {
                "stopped" if plan["changed"].is_null() => {
                    let Some(row) = self.jobs.iter().find(|row| row["id"] == job) else {
                        continue;
                    };
                    if said(row, "status") != "failed" || self.over(row) {
                        continue;
                    }
                    let (text, answers) = self.another(row);
                    let ask = format!("A step of the plan {id} failed. Try it again?");
                    let why = format!(
                        "{passed} of its {} checks pass. Nothing that comes after {job} begins \
                         before that has passed.",
                        plan["checks"]
                    );
                    out.push(Entry {
                        job: Some(job.into()),
                        since: row["updated_at"].as_u64(),
                        text: Some(text),
                        ..entry("plan", job, &ask, &why, answers)
                    });
                }
                _ if plan["changed"].is_array() => {
                    let names = plan["changed"].as_array().into_iter().flatten();
                    let names: Vec<_> = names.filter_map(Value::as_str).collect();
                    let what = match &names[..] {
                        [] => "a file".to_owned(),
                        names => names.join(", "),
                    };
                    let ask = format!("Put {what} back as it was for the plan {id}.");
                    let why = "That changed since the plan began, and no agent works for a plan \
                               with anything else than you gave it. It goes on by itself after \
                               that. To keep the change, give what is left to a new plan.";
                    let drop = Answer::new("cancel", "", &["queue", "cancel-plan", id]);
                    let key = &digest(names.join("\n").as_bytes())[..12];
                    out.push(entry("plan.files", key, &ask, why, vec![look(), drop]));
                }
                status => {
                    let why = match status {
                        "budget_exhausted" => {
                            "What is left of its budget does not pay for the next step."
                        }
                        "no_matching_action" => {
                            "No agent that is switched on may do its next step."
                        }
                        _ => {
                            "A file or a check of it changed, or a result does not fit what was \
                             there before."
                        }
                    };
                    let ask = format!("Look at why the plan {id} ended early.");
                    let answers = vec![look(), Answer::go("")];
                    out.push(entry("plan.over", status, &ask, why, answers));
                }
            }
        }
        out
    }

    fn asks(&self, job: &str) -> bool {
        let mut questions = self.book.questions.values();
        questions.any(|q| q.answer.is_none() && q.job.as_deref() == Some(job))
    }

    /// Whether a job that ended needs nobody. Somebody may look at one that failed
    /// and at one that a person sent back, for a week and until there is another.
    fn over(&self, row: &Value) -> bool {
        let (id, first) = (said(row, "id"), &row["revises"]);
        let later = |other: &&Value| {
            // A cancelled try is as if it had not been made.
            said(other, "status") != "cancelled"
                && (other["revises"] == *id
                    || !first.is_null()
                        && other["revises"] == *first
                        && other["submitted_ns"].as_u64() > row["submitted_ns"].as_u64())
        };
        first.is_null() && said(row, "status") == "verified"
            || row["updated_at"].as_u64().unwrap_or(0) + WEEK < self.at
            || self.asks(id)
            || self.jobs.iter().any(later)
    }

    /// What to do about one that failed, and the words for another try.
    fn another(&self, row: &Value) -> (Field, Vec<Answer>) {
        let text = self.again(row, "");
        let again = Answer {
            run: text.run.clone(),
            says: Some(AGAIN.into()),
            ..Answer::new("again", "", &[])
        };
        let run = format!("q-{}", said(row, "id"));
        let look = Answer::open("", "job", &["trace", &run]);
        (text, vec![again, Answer::go(""), look])
    }

    /// Words that make a new job of one that ended.
    fn again(&self, row: &Value, label: &'static str) -> Field {
        // One that failed has no change to start from. The first of them has.
        let first = row["revises"].as_str();
        let first = first.filter(|_| said(row, "status") == "failed");
        let id = first.unwrap_or(said(row, "id"));
        let new = queue::next_name(self.state, said(row, "id"));
        Field {
            label,
            then: "",
            run: words(&["queue", "revise", id, "--id", &new]),
        }
    }

    fn questions(&self) -> Vec<Entry> {
        let open = self.book.questions.iter();
        let open = open.filter(|(_, q)| q.answer.is_none() && q.passed.is_none());
        open.filter_map(|(id, q)| self.question(id, q)).collect()
    }

    fn decisions(&self) -> Vec<Entry> {
        let open = self.book.questions.iter();
        open.filter_map(|(id, q)| self.decision(id, q)).collect()
    }

    /// A question that the leader passed on, in its own words.
    fn decision(&self, id: &str, q: &Question) -> Option<Entry> {
        let passed = q.passed.as_ref()?;
        if q.answer.is_some() {
            return None;
        }
        let mut entry = self.question(id, q)?;
        entry.kind = DECISION;
        entry.ask = passed.ask.clone();
        entry.from = Some(crate::lead::LEADER.into());
        if entry.case == "question.ended" {
            // No choice of the leader begins a whole job again. The person's own words can.
            entry.why = format!("{} {}", passed.why, entry.why);
            entry.answers.drain(..entry.answers.len() - 1);
            return Some(entry);
        }
        entry.why = passed.why.clone();
        // What waits for it says so. All else goes on meanwhile.
        if entry.waiting > 0 {
            entry.case = DECISION;
        }
        let field = entry.text.clone().unwrap_or(Field {
            label: "Say something else",
            then: "",
            run: vec![],
        });
        let last = entry
            .answers
            .last()
            .cloned()
            .unwrap_or_else(|| Answer::yourself(&field));
        let choice = |(at, label): (usize, &String)| Answer {
            run: field.run.clone(),
            says: Some(label.clone()),
            ..Answer::new(&format!("choice-{}", at + 1), label, &[])
        };
        entry.answers = passed
            .choices
            .iter()
            .enumerate()
            .map(choice)
            .chain([last])
            .collect();
        if passed.choices.is_empty()
            && let Some(text) = &mut entry.text
        {
            text.label = "Answer";
        }
        Some(entry)
    }

    /// None once it is settled another way.
    fn question(&self, id: &str, q: &Question) -> Option<Entry> {
        let mut field = Field {
            label: "Say something else",
            then: "",
            run: vec![],
        };
        let (mut waiting, mut ended, mut case) = (0, false, "question.elsewhere");
        let mut kept = false;
        let why = if let Some(job) = &q.job {
            let receipt = |job: &str| {
                let path = self.state.join("queue/jobs").join(job);
                read::<Value>(&path.join("receipt.json")).ok()
            };
            let mut row = receipt(job)?;
            // A piece that has ended hears nothing any more, and only the whole can go back.
            if matches!(said(&row, "status"), "verified" | "failed")
                && let Some(whole) = row["piece"]["of"].as_str()
            {
                row = receipt(whole)?;
            }
            let job = said(&row, "id");
            let (status, reason) = (said(&row, "status"), said(&row, "reason"));
            if let Some((id, area)) = improve::origin(&self.loops, job) {
                case = "question.loop";
                field.run = words(&["improve", "idea", "--id", &id, &area]);
                "The improvement loop goes on meanwhile. Your answer comes first in the next \
                 request."
            } else if matches!(status, "verified" | "failed") {
                (ended, case) = (true, "question.ended");
                kept = status == "verified";
                field = self.again(&row, field.label);
                "Its job has ended. With an answer, an agent does it again."
            } else if matches!(status, "cancelled" | "abandoned" | "already_passing")
                // Somebody else let it go on.
                || q.waits && (status, reason) != ("held", "asked")
            {
                return None;
            } else {
                field.run = words(&["queue", "note", job]);
                waiting = q.waits.into();
                case = match q.waits {
                    true => "question.waits",
                    false => "question.meanwhile",
                };
                match q.waits {
                    true => "Its job waits for your answer.",
                    false => "Its job goes on until you answer.",
                }
            }
        } else if let Some(mate) = &q.mate {
            field.run = words(&["teammates", "--write", mate, "--answer", id]);
            case = "question.mate";
            "It waits for this on its own computer. Spool sends it your answer in Messages."
        } else {
            ELSEWHERE
        };
        let last = match ended {
            // Another job could ask the same again.
            true => Answer::go("Leave it as it is"),
            false => Answer::yourself(&field),
        };
        let mut answers = q.answers(&field, last);
        // What it wanted to do is in its change, so nobody has to do that again.
        let took = |a: &&mut Answer| a.says.as_deref().is_some_and(|choice| q.takes(choice));
        if let Some(taken) = answers.iter_mut().find(took).filter(|_| kept) {
            (taken.id, taken.run) = ("agreed".into(), vec![]);
        }
        if q.choices.is_empty() {
            field.label = "Answer";
        }
        Some(Entry {
            id: id.into(),
            from: Some(q.from.clone()),
            job: q.job.clone(),
            waiting,
            since: Some(q.at),
            answers,
            text: Some(field),
            case,
            ..Entry::new(QUESTION, "", &*q.text, why)
        })
    }

    /// What people asked for where they work, until it is a job.
    fn requests(&self) -> Vec<Entry> {
        let entry = |draft: requests::Draft| {
            let whole = draft
                .request
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let title = excerpt(&whole, 100);
            let mut why = match &*draft.by {
                "" => format!("It is {} and has the label that you chose.", draft.place),
                by => format!("{by} asked for it in {}.", draft.place),
            };
            let linked = draft.link.starts_with("https://");
            // A yes is for all of the words, so whatever is not shown here is named.
            let rest = match (linked, draft.more > 0) {
                (true, _) => "Read all of it there first.",
                (false, true) => "Read the request for the rest.",
                (false, false) => "The job has the rest.",
            };
            let shown = excerpt(&whole, 1000);
            if shown != whole {
                let words = many(whole.split(' ').count() as u64, "word");
                write!(why, " The beginning of {words}: “{shown}” {rest}").expect("a string");
            } else if title != whole {
                write!(why, " All of it: “{whole}”").expect("a string");
            }
            if draft.more > 0 {
                let words = many(draft.more as u64, "word");
                write!(why, " It also has {words} of text. {rest}").expect("a string");
            }
            if !draft.note.is_empty() {
                write!(why, " {}", draft.note).expect("a string");
            }
            let mission = draft.mission.to_str()?;
            let add = ["queue", "add", mission, "--id", &draft.id];
            let mut answers = vec![Answer::new("yes", "", &add), Answer::go("")];
            if linked {
                answers.push(Answer::open("", &draft.link, &[]));
            }
            let key = draft.key();
            Some(Entry {
                since: draft.at,
                from: Some(draft.by).filter(|by| !by.is_empty()),
                answers,
                ..Entry::new("request", &key, format!("Give “{title}” to an agent?"), why)
            })
        };
        let drafts = requests::waiting(self.state).into_iter();
        let drafts = drafts.filter(|draft| !draft.declined(self.book.gone.keys()));
        let mut all: Vec<_> = drafts.filter_map(entry).collect();
        all.extend(requests::gaps(self.state).into_iter().map(|gap| {
            let there = format!("https://github.com/{}/issues", gap.repo);
            let about = digest(format!("{} {}", gap.repo, gap.why).as_bytes());
            let ask = format!("Look at what people asked for in {}.", gap.repo);
            Entry {
                since: Some(gap.at),
                answers: vec![Answer::open("", &there, &[]), Answer::go("")],
                ..Entry::new("gap", &about[..12], ask, gap.why)
            }
        }));
        all
    }

    /// What somebody asked for and nobody did, since its check passed before anybody began.
    fn passing(&self) -> Vec<Entry> {
        let recent = |row: &&&Value| {
            said(row, "status") == "already_passing"
                && row["updated_at"].as_u64().unwrap_or(0) + WEEK > self.at
        };
        let rows: Vec<_> = self.jobs.iter().filter(recent).collect();
        if rows.is_empty() {
            return Vec::new();
        }
        let drafts = requests::drafts(self.state);
        let entry = |row: &&Value| {
            let id = said(row, "id");
            let draft = drafts
                .iter()
                .find(|draft| queue::first_name(id) == draft.id)?;
            let mission = draft.mission.to_str()?;
            // It is about the last try alone, whatever became of it.
            let tries = id.strip_prefix(&draft.id)?.strip_prefix("-r");
            let tries: u32 = tries.map_or(Some(1), |n| n.parse().ok())?;
            let next = queue::next_name(self.state, id);
            if next != format!("{}-r{}", draft.id, tries + 1) {
                return None;
            }
            let words: Vec<_> = draft.request.split_whitespace().collect();
            let mut why =
                "Its check passed before anybody began, so Spool took it as done.".to_owned();
            write!(why, "{MISSION}{mission}.").expect("a string");
            Some(Entry {
                job: Some(id.into()),
                since: row["updated_at"].as_u64(),
                from: Some(draft.by.clone()).filter(|by| !by.is_empty()),
                answers: vec![
                    Answer::new("again", "", &["queue", "add", mission, "--id", &next]),
                    Answer::go(""),
                    Answer::open("", REQUESTS, &[]),
                ],
                ..Entry::new(
                    "passing",
                    id,
                    format!(
                        "No agent did “{}”. Try again?",
                        excerpt(&words.join(" "), 100)
                    ),
                    why,
                )
            })
        };
        rows.iter().filter_map(|row| entry(row)).collect()
    }

    /// What the leader wants to do and may not decide.
    fn steps(&self) -> Vec<Entry> {
        let entry = |row: lead::acts::Row| {
            let (turn, _) = row.id.rsplit_once('.')?;
            let run = ["lead", "--id", turn, "--do", &row.n.to_string()];
            // With a note, an idea or an answer, its words are what a person says yes to. They
            // have at most 2,000 bytes, so all of them fit below a question that is short.
            let text = show::line(&row.step.text);
            let title = excerpt(&text, 100);
            let ask = match &*title {
                "" => format!("{}?", row.says),
                title => format!("{}: “{title}”?", row.says),
            };
            let mut why = vec![show::line(&row.step.why)];
            why.extend(row.asks.clone());
            if title != text {
                why.push(format!("All of it: “{text}”"));
            }
            let job = row.map_target().filter(|(kind, _)| *kind == "job");
            Some(Entry {
                from: Some(lead::LEADER.into()),
                // A phone leaves out the names of its files.
                job: job.map(|(_, id)| id.into()),
                since: Some(row.at),
                answers: vec![Answer::new("yes", "Do it", &run), Answer::go("No")],
                ..Entry::new(STEP, &digest(row.id.as_bytes())[..12], ask, why.join(" "))
            })
        };
        let rows = lead::acts::waiting(self.state).into_iter();
        rows.filter_map(entry).collect()
    }

    /// Jobs that nobody may take as things are, by those who could if they were on.
    fn barred(&self) -> BTreeMap<Bar<'a>, Vec<&'a Value>> {
        let mut out = BTreeMap::<_, Vec<_>>::new();
        let off = |id: &&str| self.data["workers"][*id]["off"] == true;
        let costs = |id: &&str| {
            let group = &self.pool.resources[*id].group;
            self.pool.groups[group].billing == "api"
        };
        for (row, mission) in self.stuck() {
            if row["reason"] == "no_agent_allowed" {
                let able = self.pool.resources.iter();
                let able = able.filter(|(id, r)| !r.disabled && mission.permits(id, r));
                let able: Vec<_> = able.map(|(id, _)| id.as_str()).collect();
                let ids: Vec<_> = able.iter().copied().filter(off).collect();
                let bar = if able.is_empty() {
                    Bar::Nobody
                } else if !ids.is_empty() {
                    Bar::Off(ids)
                } else if able.iter().all(costs) {
                    Bar::Costs(able)
                } else {
                    Bar::Start
                };
                out.entry(bar).or_default().push(*row);
            }
        }
        out
    }

    /// What Spool takes care of without a person, but only while a shift runs. Nobody
    /// sees these in the list, so they count as work that waits for the agents.
    fn left(&self) -> Vec<Entry> {
        let all = self.ended().into_iter().chain(self.questions());
        all.filter(|entry| {
            let own = entry.own().is_some_and(|answer| !answer.goes());
            own && self.book.covers(entry)
        })
        .collect()
    }

    fn queue(&self) -> Vec<Entry> {
        let q = &self.data["queue"];
        let mut out = vec![];
        let working = self.working();
        let ready = |row: &&Value| {
            let reason = said(row, "reason");
            !self.old(row)
                && match said(row, "status") {
                    "queued" | "interrupted" => true,
                    "blocked" => reason != "no_agent_allowed" && !after::explains(reason),
                    "paused" => reason != "requires_original_mode",
                    // These go on by themselves, but only while a shift runs.
                    "held" => reason == "lost_calls",
                    "uncertain" => row["until"].as_u64().is_none_or(|end| end <= self.at),
                    _ => false,
                }
        };
        let added = self.jobs.iter().copied().filter(|row| ready(row));
        // Somebody turned an agent on since the last shift tried them.
        let barred = if working {
            None
        } else {
            self.barred().remove(&Bar::Start)
        };
        let added: Vec<_> = added.chain(barred.into_iter().flatten()).collect();
        let plans = q["ready_plans"].as_u64().unwrap_or(0) as usize;
        let left = if working { vec![] } else { self.left() };
        let left_only = plans == 0 && added.is_empty();
        let some = !left_only || !left.is_empty();
        // A question that no job asked keeps none waiting, and one job can have several.
        let of_left = left.iter().filter(|entry| entry.waiting > 0);
        let jobs: BTreeSet<_> = added
            .iter()
            .map(|row| said(row, "id"))
            .chain(of_left.filter_map(|entry| entry.job.as_deref()))
            .collect();
        let waiting = jobs.len() + plans;
        let blocked_only =
            plans == 0 && left.is_empty() && added.iter().all(|row| row["status"] == "blocked");
        // "Not now" to what is left says nothing of jobs that somebody adds later.
        let first = added
            .iter()
            .map(|row| row["submitted_ns"].as_u64().unwrap_or(0) / 1_000_000_000)
            .min()
            .or_else(|| left.iter().filter_map(|entry| entry.since).min());
        let run = ["queue", "work", "--all-in", "--live"];
        if kit::all_stay(self.pool).is_err() {
            // No agent can begin before that, so nobody is asked to start or to allow one.
            let write = Answer::new("write", "", &["pool", "--moved"]);
            out.push(Entry {
                waiting,
                answers: vec![write.here()],
                ..Entry::new("moved", "factory", "", "")
            });
        } else if some && q["paused"] == true {
            let flag = fs::metadata(self.state.join("queue/paused"));
            let since = flag.and_then(|flag| flag.modified()).ok();
            let since = since.and_then(|at| Some(at.duration_since(UNIX_EPOCH).ok()?.as_secs()));
            out.push(Entry {
                waiting,
                since,
                answers: vec![
                    Answer::new("resume", "Allow new jobs", &["queue", "resume"]),
                    Answer::go("Not now"),
                ],
                ..Entry::new(
                    "paused",
                    &since.unwrap_or(0).to_string(),
                    "Allow new jobs again?",
                    "You paused the queue, so nobody begins what waits.",
                )
            });
        } else if some && !working {
            let (ask, why) = if blocked_only {
                (
                    "Start the agents to look at blocked jobs again?",
                    "When they stopped, nobody could take these jobs. They look again whether \
                     somebody can. The queue says what each one waits for.",
                )
            } else if left_only {
                (
                    "Start the agents?",
                    "Spool tries again what broke off and has the questions of agents answered, \
                     but only while they work.",
                )
            } else {
                ("Start the agents?", "Jobs wait, and nobody works on them.")
            };
            let about = first.unwrap_or(0).to_string();
            let about = match left_only {
                true => format!("left-{about}"),
                false => about,
            };
            out.push(Entry {
                waiting,
                since: first,
                answers: vec![
                    Answer::open("Start them", "work", &run),
                    Answer::go("Not now"),
                ],
                ..Entry::new("start", &about, ask, why)
            });
        }
        for (name, why, queue, since) in service::failing(self.state) {
            let what = if queue { "the queue" } else { &name };
            out.push(Entry {
                since,
                waiting: if queue { waiting } else { 0 },
                answers: vec![
                    Answer::open("See what runs", "queue", &["service", "status"]),
                    Answer::new("stop", "Stop it for good", &["service", "stop", &name]),
                ],
                ..Entry::new(
                    FAILING,
                    &name,
                    format!("Look at why {what} cannot run."),
                    format!(
                        "It failed, and Spool keeps trying.{BROKE}{}",
                        show::plain(&why)
                    ),
                )
            });
        }
        if let Some((name, queue, path)) = service::lost(self.state) {
            let what = if queue { "the queue" } else { &name };
            out.push(Entry {
                case: "failing.off",
                waiting: if queue { waiting } else { 0 },
                answers: vec![
                    Answer::open("See what runs", "queue", &["service", "status"]),
                    Answer::new("stop", "Stop it for good", &["service", "stop"]),
                ],
                ..Entry::new(
                    FAILING,
                    &name,
                    format!("Look at why {what} cannot run."),
                    format!(
                        "It does not start any more, also not when you sign in.{BROKE}{} is gone.",
                        path.display()
                    ),
                )
            });
        }
        let stuck = service::stuck_schedules(self.state).into_iter();
        for (_, name, stuck) in stuck.filter(|(_, _, stuck)| stuck.asks()) {
            let why = show::plain(&stuck.why);
            out.push(Entry {
                since: Some(stuck.since),
                answers: vec![
                    Answer::open("See what runs", "queue", &["service", "status"]),
                    Answer::go("Not now"),
                ],
                ..Entry::new(
                    "schedule",
                    &format!("{name}-{}", &digest(why.as_bytes())[..8]),
                    format!("Look at why the schedule {name} adds no job."),
                    why,
                )
            });
        }
        for (name, lost, again) in service::blind(self.state, self.pool) {
            let what = if name == "queue" { "the queue" } else { &name };
            out.push(Entry {
                waiting,
                answers: vec![
                    Answer::open("See what runs", "queue", &["service", "status"]),
                    Answer::go("Not now"),
                ],
                ..Entry::new(
                    "blind",
                    &format!("{name}-{}", lost.join("-")),
                    format!("Tell {what} where {} is now.", lost.join(" and ")),
                    format!(
                        "It looks where your terminal looked when you began it. This terminal \
                         finds that in another folder. To let it look there too, type: {again}"
                    ),
                )
            });
        }
        // Nobody waits for a proxy that is gone while all goes well.
        let lost = self.jobs.iter().any(|row| row["reason"] == "lost_calls");
        let gone = lost.then(|| service::cut_off(self.state));
        for (name, proxy, again) in gone.into_iter().flatten() {
            let what = if name == "queue" { "the queue" } else { &name };
            out.push(Entry {
                waiting,
                answers: vec![
                    Answer::open("See what runs", "queue", &["service", "status"]),
                    Answer::go("Not now"),
                ],
                ..Entry::new(
                    "proxy",
                    &format!("{name}-{proxy}"),
                    format!("Tell {what} how to reach the internet here."),
                    format!(
                        "It goes through the proxy {proxy}, as your terminal did when you began \
                         it, and that gives no answer. Calls to agents broke off. If a terminal \
                         reaches the internet now, type there: {again}"
                    ),
                )
            });
        }
        let damaged = q["unreadable"].as_u64().unwrap_or(0);
        if damaged > 0 {
            out.push(Entry {
                answers: vec![
                    Answer::open("See the queue", "queue", &["queue", "status"]),
                    Answer::go("Leave it"),
                ],
                ..Entry::new(
                    "unreadable",
                    &damaged.to_string(),
                    match damaged {
                        1 => "Look at a job that nobody can read.".into(),
                        n => format!("Look at {n} jobs that nobody can read."),
                    },
                    "Its files are damaged or its folder is closed, so no agent takes it.",
                )
            });
        }
        out
    }

    /// Nobody can read what is left of the accounts, so all jobs wait.
    fn unread(&self) -> Vec<Entry> {
        let mut events = still::events(self.state);
        events.retain(|event| event.kind == still::UNREAD);
        let entry = |event: still::Event| {
            let why = event.said.map_or(event.why, |said| said.text);
            Entry {
                since: Some(event.since),
                waiting: event.evidence["jobs"].as_u64().unwrap_or(0) as usize,
                answers: vec![Answer::open("", "usage", &["usage", "--refresh"])],
                cause: Some(why),
                ..Entry::new("unread", "accounts", "", "")
            }
        };
        events.into_iter().map(entry).collect()
    }

    /// Jobs that were too large for every allowed route a day ago and still are. One
    /// that Spool could split goes on as smaller jobs, and the loop looks after its own.
    fn oversized(&self) -> Vec<Entry> {
        let entry = |row: &&Value| {
            let (id, since) = (said(row, "id"), row["updated_at"].as_u64()?);
            let path = self.state.join("queue/jobs").join(id);
            let stays = said(row, "status") == "blocked"
                && said(row, "reason") == "no_eligible_route"
                // Nobody has looked yet whether an edited pool has room for it.
                && row["pool_sha256"] == self.data["pool_sha256"]
                && since + DAY <= self.at
                && improve::origin(&self.loops, id).is_none()
                && !path.join("split.json").is_file();
            if !stays {
                return None;
            }
            // Only the numbers. The other lines can name workers.
            let sizes = engine::compact_input_size(said(row, "why"))?;
            let pair = |part: &str| {
                let words = part.split(|c: char| !c.is_ascii_digit());
                let mut numbers = words.filter_map(|word| word.parse::<u64>().ok());
                Some((numbers.next()?, numbers.next()?))
            };
            let pairs = sizes.split("; ").filter_map(pair);
            let (bytes, room) = pairs.max_by_key(|(_, room)| *room)?;
            Some(Entry {
                job: Some(id.into()),
                waiting: 1,
                since: Some(since),
                answers: vec![
                    Answer::open("", "job", &["queue", "status", id]),
                    Answer::new("cancel", "", &["queue", "cancel", id]),
                    Answer::go(""),
                ],
                ..Entry::new(
                    "oversized",
                    id,
                    format!(
                        "Split {}, or give it a route with more room.",
                        words::work(id)
                    ),
                    format!("It needs {bytes} bytes, and the largest allowed route takes {room}."),
                )
            })
        };
        self.jobs.iter().filter_map(entry).collect()
    }

    fn computers(&self) -> Vec<Entry> {
        let mut out = vec![];
        let disks = self.data["queue"]["storage"].as_object();
        // While Spool still makes room, nobody has to do anything.
        for (host, row) in disks
            .into_iter()
            .flatten()
            .filter(|(_, row)| row["status"] == "full")
        {
            let waits = self.jobs.iter().filter(|row| row["reason"] == "disk_full");
            let run = ["storage", "--host", host];
            out.push(Entry {
                host: Some(host.clone()),
                waiting: waits.count(),
                since: row["since"].as_u64(),
                answers: vec![Answer::open("See what takes the space", "disk", &run)],
                ..Entry::new(
                    "disk",
                    host,
                    format!("Make room on the disk of {}.", on(host)),
                    said(row, "words"),
                )
            });
        }
        let mut workers = self.pool.resources.values();
        if workers.any(|r| !r.disabled && !r.apps.is_empty())
            && let Some(why) = hands::refused()
        {
            // What it says is where to allow it. Then the entry goes by itself.
            out.push(Entry {
                answers: vec![Answer::go("Do without it")],
                ..Entry::new("mac", "apps", "Let agents use other apps on this Mac.", why)
            });
        }
        out
    }

    /// One entry for all workers of a tool, or of a key, on a computer.
    fn sign_ins(&self) -> Vec<Entry> {
        let ledger = Ledger::load(self.state).unwrap_or_default();
        let keys = crate::vault::names();
        let mut out = BTreeMap::<_, Vec<_>>::new();
        for id in sign_ins::needed(self.pool, &ledger) {
            // Those that are off need no sign-in.
            if self.data["workers"][&id]["off"] == false
                && let Some((host, kept)) = sign_ins::kept(self.pool, &id)
            {
                let tool = sign_ins::place(self.pool, &id).map_or("", |(_, tool)| tool);
                out.entry((host, tool, kept)).or_default().push(id);
            }
        }
        let entry = |((host, tool, kept), ids): ((&str, &str, String), Vec<String>)| {
            let waits = self.stuck().iter().filter(|(_, mission)| {
                let mut ids = ids.iter();
                ids.any(|id| mission.permits(id, &self.pool.resources[id]))
            });
            let ended = ledger.signed_out[host][&kept];
            let check = ["access", "--refresh", "--host", host];
            let key = holdings::key_from(tool).filter(|_| !sign_ins::signs_in(tool));
            let name = key.map_or(topology::title(tool), |(_, maker)| maker);
            let (name, place) = match kept.split_once(':') {
                _ if tool.is_empty() => (ids[0].clone(), on(host)),
                Some((_, own)) => (format!("{name} ({own})"), on(host)),
                None => (name.to_owned(), on(host)),
            };
            let replacement = sign_ins::vault_key(self.pool, host, &kept)
                .filter(|name| keys.iter().any(|kept| kept == name));
            let account = replacement.and_then(|_| {
                self.data["accounts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|row| {
                        row["workers"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|worker| {
                                worker
                                    .as_str()
                                    .is_some_and(|id| ids.iter().any(|found| found == id))
                            })
                    })
            });
            // Only some tools can say that somebody is signed in.
            let done = if ended.told {
                format!("{name} works again on {place}.")
            } else {
                format!("The next call shows whether {name} works on {place}.")
            };
            let (ask, why, label) = if key.is_some() {
                (
                    format!("Replace the key of {name} on {place}."),
                    if replacement.is_some() {
                        "The provider refused the key in Spool's vault, so its agents cannot work."
                    } else {
                        "The provider refused the key. Replace it where the tool gets it, outside Spool's vault."
                    },
                    "I replaced it",
                )
            } else {
                (
                    format!("Sign in to {name} on {place}."),
                    "Nobody is signed in there, so its agents cannot work.",
                    "I signed in",
                )
            };
            let mut answers = Vec::from_iter(
                (key.is_none() && !tool.is_empty()).then(|| sign_in(&kept, host, done.clone())),
            );
            if let Some(key) = replacement {
                answers.push(Answer::open(
                    "Enter the new key",
                    "key",
                    &["vault", "set", "--replace", key],
                ));
            } else {
                answers.push(Answer::new("done", label, &check).slow("Checking…", done));
            }
            let off = ["pool", "--off", &ids.join(",")];
            answers.push(Answer::new("off", "Do without it", &off));
            Entry {
                case: if key.is_some() { "signin.key" } else { SIGN_IN },
                waiting: waits.count(),
                since: Some(ended.since),
                answers,
                provider: (!tool.is_empty()).then(|| tool.into()),
                host: Some(host.into()),
                account: account
                    .and_then(|row| row["id"].as_str())
                    .map(str::to_owned),
                key: replacement.map(str::to_owned),
                ..Entry::new(
                    "signin",
                    &format!("{}-{host}", kept.replace(':', "-")),
                    ask,
                    why,
                )
            }
        };
        let ended = out.keys().map(|(host, _, kept)| (*host, kept.clone()));
        let ended = ended.collect();
        let soon = self.sign_ins_that_end(&ended);
        out.into_iter().map(entry).chain(soon).collect()
    }

    fn outgrown_tools(&self) -> Vec<Entry> {
        let ledger = Ledger::load(self.state).unwrap_or_default();
        let mut tools = BTreeMap::<_, (_, Vec<_>)>::new();
        for (id, worker) in &self.pool.resources {
            if !worker.disabled
                && !ledger.off.contains(id)
                && let Some((host, tool)) = sign_ins::place(self.pool, id)
                && let Some(why) = rehearsal::outgrown(&ledger, self.pool, id)
            {
                tools
                    .entry((host, tool))
                    .or_insert((why, vec![]))
                    .1
                    .push(id);
            }
        }
        tools
            .into_iter()
            .map(|((host, tool), (why, ids))| {
                let waiting = self
                    .stuck()
                    .iter()
                    .filter(|(row, mission)| {
                        row["reason"] == "no_eligible_route"
                            && ids
                                .iter()
                                .any(|id| mission.permits(id, &self.pool.resources[*id]))
                    })
                    .count();
                Entry {
                    provider: Some(tool.into()),
                    host: Some(host.into()),
                    waiting,
                    answers: vec![Answer::open(
                        "See updates",
                        "updates",
                        &["upkeep", "status"],
                    )],
                    ..Entry::new(
                        "outgrown",
                        &format!("{tool}-{host}"),
                        format!("{} is too new on {}.", topology::title(tool), on(host)),
                        format!("{why}. Update Spool or use a version of the tool it understands."),
                    )
                }
            })
            .collect()
    }

    /// Those that nobody has to renew yet, once, and early enough that no job waits.
    fn sign_ins_that_end(&self, ended: &BTreeSet<(&str, String)>) -> Vec<Entry> {
        let ids = self.pool.resources.keys();
        let used = ids.filter(|id| self.data["workers"][id]["off"] == false);
        let places = used.filter_map(|id| {
            let (_, tool) = sign_ins::place(self.pool, id)?;
            Some((sign_ins::kept(self.pool, id)?, tool))
        });
        let entry = |(of, tool): ((&str, String), &str)| {
            let (host, kept) = &of;
            let ends = access::ends_at(self.pool, self.state, host, kept)?;
            if ended.contains(&of) || ends > self.at + WEEK {
                return None;
            }
            let (name, place) = (sign_ins::title(kept), on(host));
            let when = match ends.saturating_sub(self.at) {
                0 => "at any moment".into(),
                left => format!("in {}", countdown(left)),
            };
            let done = format!("The sign-in to {name} on {place} is new.");
            Some(Entry {
                case: "signin.soon",
                due: Some(ends),
                answers: vec![sign_in(kept, host, done), Answer::go("Later")],
                provider: Some(tool.into()),
                host: Some((*host).into()),
                ..Entry::new(
                    "signin",
                    &format!("{}-{host}-{ends}", kept.replace(':', "-")),
                    format!("Sign in to {name} on {place} again."),
                    format!("The sign-in there can end {when}. Then its agents could not work."),
                )
            })
        };
        let places: BTreeSet<_> = places.collect();
        places.into_iter().filter_map(entry).collect()
    }

    /// A choice for an account or a worker that has another name now. It was made to keep
    /// something from Spool, so whoever made it has to hear that it does so no longer.
    fn strays(&self) -> Vec<Entry> {
        let ledger = Ledger::load(self.state).unwrap_or_default();
        let entry = |strays: String| Entry {
            answers: vec![
                Answer::open("Choose again", "factory", &["pool"]),
                Answer::go("That is fine"),
            ],
            ..Entry::new(
                "strays",
                &crate::spec::digest(strays.as_bytes())[..12],
                "What you chose counts for nobody now.",
                format!(
                    "You chose this for names that are no longer in the pool: {strays}. \
                     Choose it again for the names they have now."
                ),
            )
        };
        let strays = ledger.strays(self.pool, self.at);
        strays.into_iter().map(entry).collect()
    }

    /// A monthly credit that is over asks for the next one, once a day.
    fn credits(&self) -> Vec<Entry> {
        let ledger = Ledger::load(self.state).unwrap_or_default();
        let entry = |id: &String| {
            let (next, comes) = ledger.usage.credit(id)?.next()?;
            let mut workers = self.pool.resources.iter();
            let used = workers.any(|(name, worker)| {
                self.data["workers"][name]["off"] == false
                    && self.pool.limits(worker).any(|limit| limit == id)
            });
            if comes > self.at || !used {
                return None;
            }
            let account = holdings::parts(id).0;
            let yes = format!("Yes, {}", usd(next));
            Some(Entry {
                since: Some(comes),
                account: Some(account.into()),
                provider: Some(account.into()),
                answers: vec![
                    Answer::new("came", &yes, &["credit", id, "--came"]),
                    Answer::open("Enter what is left", "credit", &["credit", "--help"]),
                    Answer::go("Not yet"),
                ],
                ..Entry::new(
                    "credit",
                    &format!("{id}-{}", crate::leftover::wall(self.at) / (24 * HOUR)),
                    format!("Is {} there again?", holdings::called(self.pool, id)),
                    "The last one is over, so its agents rest. The billing page says it.",
                )
            })
        };
        self.pool.windows.keys().filter_map(entry).collect()
    }

    /// Only Claude's usage page says what Duet has left. A day later the last
    /// number says little, and where Spool may read it alone, an hour later.
    fn page(&self) -> Vec<Entry> {
        let read = self.data["windows"]["duet-week"]["observed_at"].as_u64();
        let hours = if self.book.always.contains(PAGE) {
            1
        } else {
            24
        };
        let fresh = read.is_some_and(|read| self.at < read + hours * HOUR);
        if fresh || !has_page(self.pool) {
            return vec![];
        }
        let missed = Ledger::load(self.state).unwrap_or_default().claude_page;
        let mut answers = vec![
            Answer::new(
                "read",
                "Read it now",
                &["offers", "--refresh", "--open-usage"],
            )
            .here()
            .slow("Reading Claude's usage page…", "Duet's credit is read."),
            Answer::go("Do without it"),
        ];
        if missed.is_some() {
            answers.insert(
                1,
                Answer::open("See what it needs", "offers", &["browser", "access"]),
            );
        }
        vec![Entry {
            account: Some("claude-duet".into()),
            provider: Some("claude".into()),
            answers,
            ..Entry::new(
                PAGE,
                &format!("duet-{}", read.unwrap_or(0)),
                "Read what Claude Duet has left.",
                missed.map_or_else(
                    || "Only Claude's usage page says it. Spool opens it in Google Chrome.".into(),
                    |missed| missed.why,
                ),
            )
        }]
    }

    /// What ends for good soon and only a person can use. The end is in the ID, so
    /// each is there once. Of the limits that start over only the credit of Claude Duet is
    /// among them, because no agent here can use what it leaves.
    fn endings(&self) -> Vec<Entry> {
        let mut out = vec![];
        let accounts = self.data["accounts"].as_array();
        for account in accounts.into_iter().flatten() {
            let (id, name) = (said(account, "id"), said(account, "name"));
            let entry = |what: &str, end: u64, ask: String, why: String, answers| Entry {
                case: match what {
                    "reset" => "ends.reset",
                    "credit" => "ends.credit",
                    "unused" => "ends.unused",
                    _ => "ends.duet",
                },
                account: Some(id.into()),
                provider: account["mark"].as_str().map(str::to_owned),
                due: Some(end),
                answers,
                ..Entry::new("ends", &format!("{id}-{what}-{end}"), ask, why)
            };
            let (reset, empty) = (&account["free_reset"], account["state"] == "used_up");
            // One that was seen long ago can be used by now.
            if let Some(end) = reset["use_by"].as_u64()
                && reset["read_at"].as_u64().unwrap_or(0) + DAY > self.at
                && (empty || end < self.at + 2 * DAY)
                && !offers::by_itself(self.state)
            {
                let page = "https://claude.ai/settings/usage";
                let why = match empty {
                    true => "The plan is used up, and the reset fills its week again.",
                    false => "It fills the week again. After this time it is gone.",
                };
                out.push(entry(
                    "reset",
                    end,
                    format!("Use the free reset of {name}?"),
                    why.into(),
                    vec![
                        Answer::open("Open its usage page", page, &["offers"]),
                        Answer::go("Used or not needed"),
                    ],
                ));
            }
            let credit = account["limits"].as_array().into_iter().flatten();
            let left = |row: &Value| row["percent_left"].as_f64().filter(|left| *left > 0.0);
            let credit = credit.filter_map(|row| Some((row["ends_at"].as_u64()?, left(row)?)));
            let soon = credit.filter(|(end, _)| (self.at..self.at + WEEK).contains(end));
            let soon = soon.min_by_key(|(end, _)| *end);
            let ask = format!("Use the credit of {name} before it ends?");
            if let Some(key) = account["needs_key"].as_str()
                && let Some((end, left)) = soon
            {
                out.push(entry(
                    "credit",
                    end,
                    ask,
                    format!(
                        "{left:.0}% of it is left, and no agent can use it before it is connected."
                    ),
                    vec![
                        Answer::open("Connect it", "key", &["vault", "set", key]),
                        Answer::go("Let it end"),
                    ],
                ));
            } else if let Some((end, left)) = soon.filter(|_| self.nobody(account)) {
                out.push(entry(
                    "unused",
                    end,
                    ask,
                    format!("{left:.0}% of it is left, and no agent here draws on it."),
                    vec![
                        Answer::open("Add an agent", "factory", &["providers"]),
                        Answer::go("Let it end"),
                    ],
                ));
            }
            if let Some((end, left)) = self.duet(account) {
                let who = match self.supplied() {
                    Some(label) => format!("Duet takes the issues with the label {label}."),
                    None => "Duet can work on issues of your project.".into(),
                };
                out.push(entry(
                    "duet",
                    end,
                    "Give Claude Duet more to do?".into(),
                    format!("About {left:.0}% of this week's credit would be left over, and none of it is carried over. {who}"),
                    vec![
                        Answer::open("See how to give it work", DUET, &["teammates", "--help"]),
                        Answer::go("Let it end"),
                    ],
                ));
            }
        }
        out
    }

    /// Whether an account was set up, but without an agent. One that is off is off because
    /// somebody wanted that.
    fn nobody(&self, account: &Value) -> bool {
        let groups = account["groups"].as_array().into_iter().flatten();
        let mut groups = groups.filter_map(Value::as_str).peekable();
        let used = |id: &str| self.pool.resources.values().any(|r| r.group == id);
        account["workers"].as_array().is_some_and(Vec::is_empty)
            && account["kind"] != "Persistent agent"
            && !groups.any(used)
    }

    /// How much of its credit Claude Duet leaves in the last two days of its week, and when
    /// that is over.
    fn duet(&self, account: &Value) -> Option<(u64, f64)> {
        let mut limits = account["limits"].as_array()?.iter();
        let week = limits.find(|row| row["id"] == "duet-week")?;
        let end = week["resets_at"].as_u64()?;
        // Without a forecast the last reading says it. What it does until then comes off.
        let ahead = self.data["windows"]["duet-week"]["forecast"]["left_bps"].as_f64();
        let left = ahead.map(|bps| bps / 100.0);
        let left = left.or(week["percent_left"].as_f64())?;
        let soon = (self.at..self.at + 2 * DAY).contains(&end);
        (soon && left >= 10.0).then_some((end, left))
    }

    /// The label whose issues Spool hands to Claude Duet by itself.
    fn supplied(&self) -> Option<&'a str> {
        let mut mates = self.pool.teammates.values();
        mates
            .find(|mate| mate.kind == "claude-duet")?
            .work
            .as_deref()
    }

    /// One entry for all jobs that the same would help.
    fn agents(&self) -> Vec<Entry> {
        let mut out = vec![];
        for (bar, mut rows) in self.barred() {
            if bar == Bar::Nobody {
                out.extend(rows.into_iter().map(|row| Entry {
                    job: Some(said(row, "id").into()),
                    waiting: 1,
                    since: row["updated_at"].as_u64(),
                    answers: vec![
                        Answer::open("", "factory", &["providers"]),
                        Answer::new("cancel", "", &["queue", "cancel", said(row, "id")]),
                    ],
                    ..Entry::new("nobody", said(row, "id"), "", "")
                }));
                continue;
            }
            if bar == Bar::Start && !self.working() {
                continue;
            }
            rows.sort_by_key(|row| row["submitted_ns"].as_u64());
            // Not now means these jobs, and not the next ones.
            let ids = match &bar {
                Bar::Off(ids) | Bar::Costs(ids) => &ids[..],
                _ => &[],
            };
            let key = digest(format!("{ids:?}{}", said(rows[0], "id")).as_bytes());
            let turn_on = |id: &&str| Answer {
                id: (*id).into(),
                ..Answer::new("", &format!("Turn on {id}"), &["pool", "--on", id])
            };
            let run = ["queue", "work", "--all-in", "--live"];
            let choose = |run: &[&str]| Answer::open("Choose who may work", "work", run);
            let (kind, ask, why, mut answers) = match bar {
                Bar::Off(_) => (
                    "off",
                    "Turn an agent on again?",
                    "Those who could do what waits are off.",
                    ids.iter().map(turn_on).collect(),
                ),
                Bar::Costs(_) => {
                    // Nobody sees who pays for these, and a person can say that they may.
                    let own = ids.iter().filter_map(|id| agents::get(id));
                    let own = own.filter(|agent| agent.kind.is_some());
                    let mut answers: Vec<_> = own.map(may_cost).collect();
                    let run = ["queue", "work", "--all-in", "--allow", "api", "--live"];
                    answers.push(choose(&run));
                    (
                        "allow",
                        "Let an agent work that can cost money?",
                        "Nobody else may do what waits. These are paid for each call, or Spool \
                         cannot see who pays, so they only work if you say so.",
                        answers,
                    )
                }
                _ => (
                    "allow",
                    "Allow an agent for what waits?",
                    "Those who could do it were not allowed when the agents started.",
                    vec![choose(&run)],
                ),
            };
            answers.push(Answer::go("Not now"));
            out.push(Entry {
                waiting: rows.len(),
                since: rows
                    .iter()
                    .filter_map(|row| row["updated_at"].as_u64())
                    .min(),
                answers,
                ..Entry::new(kind, &key[..12], ask, why)
            });
        }
        out
    }

    fn team(&self) -> Vec<Entry> {
        let mail = team::mail(self.pool, self.state).unwrap_or_default();
        let rows = |key: &str| mail[key].as_array().into_iter().flatten();
        let message = |row| self.message(row);
        let mut out = oldest(rows("messages").filter_map(message));
        for row in rows("proposals") {
            let id = said(row, "id");
            let run = ["team", "proposal", "review", "--id", id];
            out.push(Entry {
                from: Some(said(row, "from").into()),
                since: row["at"].as_u64(),
                answers: vec![Answer::open("Read it", "proposal", &run)],
                ..Entry::new(
                    "proposal",
                    id,
                    "Read a change that somebody proposed.",
                    "Nothing of it runs here before you looked at it.",
                )
            });
        }
        for row in rows("drafts") {
            let id = said(row, "id");
            let run = ["bus", "preview", "--id", id];
            out.push(Entry {
                since: row["at"].as_u64(),
                answers: vec![
                    Answer::open("Read and send it", "outbox", &run),
                    Answer::go("Do not send it"),
                ],
                ..Entry::new(
                    "outbox",
                    id,
                    format!("Send your message to {}?", said(row, "to")),
                    "It goes to another service, so it waits until you read it once more.",
                )
            });
        }
        out
    }

    fn message(&self, row: &Value) -> Option<Entry> {
        let (id, from, text) = (said(row, "id"), said(row, "from"), said(row, "text"));
        let found = Question::find(from, text);
        // What answers the operator is only told, unless it asks for more.
        if row["reply"] == true && found.is_none() {
            return None;
        }
        let key = &digest(id.as_bytes())[..12];
        let new = format!("answer-{key}");
        let send = ["team", "send", "--from", "operator", "--to", from];
        let field = Field {
            label: "Answer",
            then: "",
            run: words(&[&send[..], &["--id", &new, "--reply-to", id]].concat()),
        };
        let ack = ["team", "ack", "--agent", "operator", "--id", id];
        let entry = match found {
            Some((q, _)) => Entry {
                answers: q.answers(&field, Answer::yourself(&field)),
                case: "question.elsewhere",
                ..Entry::new(QUESTION, &format!("m-{key}"), q.text, ELSEWHERE)
            },
            None => Entry {
                answers: vec![Answer::new("done", "Done", &ack)],
                ..Entry::new(
                    MESSAGE,
                    id,
                    fit(text, 4096),
                    "It wrote to you and has no answer yet.",
                )
            },
        };
        Some(Entry {
            from: Some(from.into()),
            since: row["at"].as_u64(),
            text: Some(field),
            ..entry
        })
    }

    /// Sessions on a maker's own computers that wait for a person.
    fn sessions(&self, row: &Value) -> impl Iterator<Item = Entry> {
        let all = row["sessions"].as_array().into_iter().flatten();
        all.map(|session| {
            let (issue, worker) = (&session["issue"], said(session, "worker"));
            let (loop_id, number) = (said(row, "id"), issue.to_string());
            let mut answers = vec![Answer::go("")];
            if said(session, "need") != "answer" {
                let over = ["improve", "ended", &number, "--id", loop_id];
                answers.insert(0, Answer::new("ended", "", &over));
            }
            if let Some(url) = session["url"]
                .as_str()
                .filter(|url| url.starts_with("https://"))
            {
                let run = ["improve", "status", "--id", loop_id];
                answers.insert(0, Answer::open("", url, &run));
            }
            let (what, ask, why) = match said(session, "need") {
                "answer" => (
                    "session",
                    format!("Answer the cloud session for issue {issue}."),
                    format!(
                        "{worker} asked you something there. Spool ends it six hours after it \
                         began, and then what it has not handed in is lost."
                    ),
                ),
                "unneeded" => (
                    "session.stop",
                    format!("Stop the cloud session for issue {issue}."),
                    format!(
                        "Nobody needs its work any more, and Spool cannot stop {worker}. While it \
                         runs it uses your plan and keeps a place."
                    ),
                ),
                _ => (
                    "session.stop",
                    format!("Stop the cloud session for issue {issue}."),
                    format!("Spool told {worker} to stop, and nobody said that it did."),
                ),
            };
            Entry {
                case: what,
                since: session["at"].as_u64(),
                due: session["until"].as_u64().filter(|_| what == "session"),
                answers,
                ..Entry::new(
                    "session",
                    &format!("{loop_id}-{issue}-{}", said(session, "need")),
                    ask,
                    why,
                )
            }
        })
    }

    /// Ideas of the person that no agent can begin with, or not with all of it.
    fn ideas(&self, row: &Value) -> impl Iterator<Item = Entry> {
        // More than a few names are a list that nobody reads on a phone.
        const FEW: usize = 6;
        let name = said(row, "id");
        let areas = row["areas"].as_array().filter(|all| all.len() <= FEW);
        let areas: Vec<_> = areas
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let all = row["ideas"].as_array().into_iter().flatten();
        all.filter(|idea| idea["asks"] == true).map(move |idea| {
            let (of, text, why) = (said(idea, "of"), said(idea, "text"), said(idea, "status"));
            let run = ["improve", "idea", "--id", name, "--of", of];
            let lost = idea["split"] != true;
            let mut answers: Vec<_> = match lost {
                true => areas
                    .iter()
                    .map(|area| Answer::new(area, area, &[&run[..], &[area]].concat()))
                    .collect(),
                false => vec![Answer::open(
                    "",
                    "improve",
                    &["improve", "status", "--id", name],
                )],
            };
            answers.push(Answer::new("drop", "", &[&run[..], &["--drop"]].concat()));
            let ask = match lost {
                true => format!("Where does your idea belong? “{text}”"),
                false => format!("Not all of your idea could be done. “{text}”"),
            };
            Entry {
                case: if lost { "idea" } else { "idea.part" },
                since: idea["at"].as_u64(),
                answers,
                text: lost.then(|| Field {
                    label: "",
                    then: "",
                    run: words(&run),
                }),
                ..Entry::new("idea", &format!("{name}-{of}"), ask, why)
            }
        })
    }

    fn deliveries(&self) -> Vec<Entry> {
        let mut out = vec![];
        for row in &self.loops {
            out.extend(self.ideas(row));
            out.extend(self.sessions(row));
            let (name, d) = (said(row, "id"), &row["delivery"]);
            let run = ["improve", "status", "--id", name];
            let look = |label| vec![Answer::open(label, "improve", &run), Answer::go("Leave it")];
            let key = |text: &str| format!("{name}-{}", &digest(text.as_bytes())[..12]);
            // Before the first request there is no such time.
            let sent = d["at"].as_u64().filter(|at| *at > 0);
            let since = d["failed"][0].as_u64().or(sent);
            if d["stage"] == "closed" {
                let mut answers = vec![Answer::go("")];
                if let Some(url) = d["url"].as_str().filter(|url| url.starts_with("https://")) {
                    answers.push(Answer::open("", url, &run));
                }
                out.push(Entry {
                    since,
                    answers,
                    about: Some(format!("pull request {}", d["number"])),
                    ..Entry::new(CLOSED, &format!("{name}-{}", d["number"]), "", "")
                });
            // Agents repair what fails in an open one.
            } else if d["stage"] == "idle" && d["why"].is_string() && d["held"].is_null() {
                let (then, sent) = (said(d, "then"), said(d, "commit"));
                out.push(Entry {
                    since,
                    case: if then.is_empty() {
                        "release.out"
                    } else {
                        "release"
                    },
                    answers: look("See why"),
                    ..Entry::new(
                        "release",
                        &key(&[then, sent].concat()),
                        match then {
                            "" => "Look at why nothing goes out to GitHub.",
                            _ => "Look at why a release failed.",
                        },
                        "Spool tries again every five minutes, and it did not work so far.",
                    )
                });
            }
            for part in row["longest"].as_array().into_iter().flatten() {
                let what = said(part, "what");
                let mean = long(part["ms"].as_u64().unwrap_or(0));
                out.push(Entry {
                    since: part["at"].as_u64(),
                    answers: vec![
                        Answer::open("See the numbers", "analytics", &["analytics"]),
                        Answer::go("Leave it"),
                    ],
                    ..Entry::new(
                        "slow",
                        &format!("{name}-{}", said(part, "part")),
                        "Look at what keeps your changes waiting.",
                        format!(
                            "{mean} of the way of a change is {what}. {}",
                            match (part["because"].as_str(), part["nobody"] == true) {
                                (Some(why), _) => format!(
                                    "No code can shorten that, because {why}. {}.",
                                    said(part, "help")
                                ),
                                (_, true) => "No area of the loop owns it.".into(),
                                _ => "Three changes of the loop did not make that shorter.".into(),
                            }
                        ),
                    )
                });
            }
            if let Some(spent) = row["spent"].as_str() {
                out.push(Entry {
                    case: "slow.budget",
                    answers: look("See what waits"),
                    ..Entry::new(
                        "slow",
                        &key(spent),
                        "Look at what keeps your changes waiting.",
                        format!("{spent}."),
                    )
                });
            }
            // It does not matter how far the request is. None goes out now.
            if let Some(titles) = d["held"]["titles"].as_array() {
                let titles: Vec<_> = titles.iter().filter_map(Value::as_str).collect();
                let there = said(d, "there").trim_start_matches("refs/remotes/");
                let more = titles.len().saturating_sub(3);
                let more = if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                };
                out.push(Entry {
                    since: d["held"]["since"].as_u64(),
                    case: "release.rewritten",
                    answers: vec![
                        Answer::new("anew", "", &["improve", "anew", "--id", name]),
                        Answer::go(""),
                    ],
                    ..Entry::new(
                        "release",
                        &key(&titles.concat()),
                        "Begin Spool's branch anew?",
                        format!(
                            "Somebody rewrote {there}, and Spool's branch still has what was \
                             taken out: {}{more}. So nothing goes out.{}",
                            titles[..titles.len().min(3)].join(", "),
                            if d["held"]["here"] == true {
                                " Your own folder has it too, so bring that up to date first."
                            } else {
                                ""
                            }
                        ),
                    )
                });
            }
            if let Some(trouble) = row["trouble"].as_str() {
                out.push(Entry {
                    answers: look("See which"),
                    ..Entry::new(
                        "loop",
                        &key(trouble),
                        "Repair the checks of your project.",
                        "Some fail without any new change, so no improvement can land.",
                    )
                });
            }
            if let Some(failing) = row["left_aside"][1].as_str() {
                out.push(Entry {
                    case: "loop.aside",
                    answers: look("See which"),
                    ..Entry::new(
                        "loop",
                        &key(&row["left_aside"].to_string()),
                        "Repair the last commit of your project.",
                        format!("It fails {failing}. The loop {name} goes on without it."),
                    )
                });
            }
            // With `trouble` it is mostly the same, and where changes go out to GitHub, `main`
            // itself gets one more repair in this time.
            let ships = !said(d, "there").is_empty();
            let parts = row["broken"].as_array().into_iter().flatten();
            for part in parts.filter(|_| row["trouble"].is_null()) {
                let (area, at) = (said(part, "area"), part["at"].as_u64());
                if ships && self.at.saturating_sub(at.unwrap_or(0)) < 30 * 60 {
                    continue;
                }
                out.push(Entry {
                    since: at,
                    case: "loop.part",
                    answers: look("See why"),
                    ..Entry::new(
                        "loop",
                        &format!("{name}-{}", said(part, "job")),
                        format!("Repair the tests of {area}."),
                        format!(
                            "They passed before and fail now, and the repair of an agent did not \
                             land. Nothing else is done in {area} until they pass."
                        ),
                    )
                });
            }
            // The loop writes `red` while the checks of its own request fail, with the time it
            // began. That says nothing about the branch that the request goes to.
            let listed = |list: &Value, between: &str| {
                let names = list.as_array().into_iter().flatten();
                let names = names.filter_map(Value::as_str).collect::<Vec<_>>();
                Some(names.join(between)).filter(|names| !names.is_empty())
            };
            if let Some(since) = d["red"]["since"].as_u64()
                && self.at.saturating_sub(since) >= 30 * 60
            {
                let request = match d["number"].as_u64() {
                    Some(number) => format!("pull request {number}"),
                    None => "the open pull request".into(),
                };
                let checks = listed(&d["red"]["names"], ", ");
                let checks = checks.or_else(|| listed(&d["red"]["ids"], ", "));
                let checks = checks.unwrap_or_else(|| "A check".into());
                let mut why = format!(
                    "Last recorded GitHub failures on this request: {checks}. \
                     This does not establish the current state of its target branch. \
                     The loop {name} merges nothing before that is repaired."
                );
                if let Some(ids) = listed(&row["repeats"], ",") {
                    write!(why, " Repeat it here with `spool check --only {ids}`.")
                        .expect("a string");
                }
                out.push(Entry {
                    since: Some(since),
                    case: if row["works"] == true {
                        "red"
                    } else {
                        "red.stopped"
                    },
                    answers: look("See why"),
                    ..Entry::new(
                        "red",
                        &format!("{name}-{since}"),
                        format!("Review the recorded failure on {request}."),
                        why,
                    )
                });
            }
            // The branch that requests go to, once no agent tries to repair that any more.
            let theirs = &d["theirs"];
            let over = theirs["repair"]["done"] == true && theirs["repair"]["why"].is_string();
            if let Some(since) = theirs["since"].as_u64().filter(|_| over) {
                let branch = said(d, "there").splitn(4, '/').nth(3).unwrap_or("main");
                let checks = listed(&theirs["names"], ", ").unwrap_or_else(|| "A check".into());
                out.push(Entry {
                    since: Some(since),
                    answers: look("See why"),
                    ..Entry::new(
                        "branch",
                        &format!("{name}-{since}"),
                        format!("Look at why {branch} fails."),
                        format!(
                            "{checks} failed on GitHub without any change of the loop {name}, and an agent could not repair it."
                        ),
                    )
                });
            }
        }
        out
    }

    /// Changes from outside that no program and no agent may decide about. Whoever lets one
    /// land does that on GitHub, where the change itself is in front of them.
    /// What only a person can do for an agent with a computer of its own.
    fn mates(&self) -> Vec<Entry> {
        let of = &self.data["teammates"];
        let title = |name: &str| self.pool.teammates[name].title(name);
        let resume = |label: &str, doing: &str, names: &[&str]| Answer {
            doing: Some(doing.into()),
            ..Answer::new(
                "resume",
                label,
                &["teammates", "--resume", &names.join(",")],
            )
        };
        let (refused, silent): (Vec<_>, Vec<_>) = teammates::stops(self.pool, self.state)
            .into_iter()
            .partition(|stop| stop.why.is_some());
        let stopped: Vec<_> = refused.iter().map(|stop| stop.name.clone()).collect();
        let mut out = vec![];
        // It is one Messages, whoever it is for. In an app or on a page each has a chat of its own.
        let mut places = BTreeMap::<_, Vec<_>>::new();
        for stop in &refused {
            let own = (stop.place != teammates::MESSAGES).then_some(&*stop.name);
            places.entry((own, stop.place)).or_default().push(stop);
        }
        for ((own, place), refused) in places {
            let names: Vec<_> = refused.iter().map(|stop| &*stop.name).collect();
            let titles: Vec<_> = names.iter().map(|name| title(name)).collect();
            let send = resume("Send it now", "Sending…", &names);
            out.push(Entry {
                case: "mate.refused",
                since: refused.iter().map(|stop| stop.at).min(),
                answers: vec![send.here()],
                ..Entry::new(
                    "mate",
                    &own.map_or("messages".into(), |name| format!("{name}-refused")),
                    format!("Let Spool write to {} in {place}.", titles.join(" and ")),
                    refused[0].why.as_deref().unwrap_or_default(),
                )
            });
        }
        for stop in silent {
            // It is there again.
            if of[&stop.name]["seen_at"].as_u64() > Some(stop.at) {
                continue;
            }
            let who = title(&stop.name);
            let issue = stop.issue.map_or(String::new(), |n| format!(" #{n}"));
            let doing = "Looking for its next issue…";
            let answer = resume("Give it work again", doing, &[&stop.name]);
            out.push(Entry {
                case: "mate.silent",
                since: Some(stop.at),
                answers: vec![answer],
                ..Entry::new(
                    "mate",
                    &format!("{}-{}", stop.name, stop.at),
                    format!("See what is wrong with {who}."),
                    format!(
                        "It gave no answer about issue{issue}, so others may take that now. Open its \
                         app or chat and see whether it still works."
                    ),
                )
            });
        }
        let rows = || of.as_object().into_iter().flatten();
        let closed = rows().filter(|(_, row)| row["closed"] == true);
        let closed: Vec<_> = closed.map(|(name, _)| title(name)).collect();
        if !closed.is_empty() {
            let look = Answer::new("look", "Retry from here", &["teammates", "--refresh"]);
            out.push(Entry {
                case: "mate.closed",
                answers: vec![look.here(), Answer::go("GitHub is enough")],
                ..Entry::new(
                    "mate",
                    "answers",
                    format!(
                        "The last Messages check was blocked (configured: {}).",
                        closed.join(" and ")
                    ),
                    "The launcher that checked Messages could not read it. A successful check in \
                     Terminal or another app does not establish access in this one. Retry here to \
                     check again, or keep using GitHub without Messages. Spool reads only the \
                     configured talks, and only since it first wrote there.",
                )
            });
        }
        for (name, row) in rows() {
            let url = Some(said(row, "url")).filter(|url| url.starts_with("https://"));
            let ("waits", Some(at)) = (said(row, "state"), row["seen_at"].as_u64()) else {
                continue;
            };
            // With all-in the leader hears it first. What did not go out is asked about above.
            let key = format!("{name}-{at}");
            if self.book.questions.contains_key(&format!("mate-{key}"))
                || stopped.contains(name)
                || teammates::written_since(self.state, name, at)
            {
                continue;
            }
            let open = url.map(|url| Answer::open("Answer it on GitHub", url, &["teammates"]));
            let went = Answer::go("I answered it");
            out.push(Entry {
                case: if open.is_some() {
                    "mate.asks"
                } else {
                    "mate.writes"
                },
                since: Some(at),
                from: Some(title(name)),
                answers: open.into_iter().chain([went]).collect(),
                ..Entry::new(
                    "mate",
                    &key,
                    format!("Answer {}.", title(name)),
                    said(row, "asks"),
                )
            });
        }
        out
    }

    fn strangers(&self) -> Vec<Entry> {
        let asks = receive::asking(self.state);
        let entry = |row: &Value| {
            let (repo, head, title) = (said(row, "repo"), said(row, "head"), said(row, "title"));
            // Where it landed is news, also to somebody who answered before.
            let (case, more, ask) = if row["stage"] == "astray" {
                let ask = format!("Take back “{title}”, a change from outside.");
                ("stranger.astray", " astray", ask)
            } else {
                let ask = format!("Look at “{title}”, a change from outside.");
                ("stranger", "", ask)
            };
            let key = digest(format!("{repo}#{}@{head}{more}", row["number"]).as_bytes());
            let url = Some(said(row, "url")).filter(|url| url.starts_with("https://"))?;
            let run = ["receive", repo, "--list"];
            Some(Entry {
                case,
                since: row["at"].as_u64(),
                from: Some(said(row, "by").into()).filter(|by: &String| !by.is_empty()),
                answers: vec![Answer::open("Open it", url, &run), Answer::go("Leave it")],
                ..Entry::new(
                    "stranger",
                    &key[..12],
                    ask,
                    said(row, "why").replace('\n', " "),
                )
            })
        };
        asks.iter().filter_map(entry).collect()
    }

    /// What people say to a request that Spool opened in their project.
    fn maintainers(&self) -> Vec<Entry> {
        let entry = |row: &Value| {
            let url = Some(said(row, "url")).filter(|url| url.starts_with("https://"))?;
            let key = digest(format!("{url} {}", said(row, "key")).as_bytes());
            Some(Entry {
                since: row["at"].as_u64(),
                answers: vec![
                    Answer::open("Open it", url, &["contribute", "--results"]),
                    Answer::go("Leave it"),
                ],
                ..Entry::new(
                    "maintainer",
                    &key[..12],
                    format!(
                        "Go on with “{}”, your request to {}.",
                        said(row, "title"),
                        said(row, "repo")
                    ),
                    said(row, "why"),
                )
            })
        };
        let away = |row: &Value| {
            let (repo, url) = (said(row, "repo"), said(row, "url"));
            let key = digest(format!("{repo} {url} {}", row["at"]).as_bytes());
            Entry {
                case: "maintainer.no",
                since: row["at"].as_u64(),
                answers: vec![
                    Answer::new("on", "Go on there", &["contribute", repo, "--go-on"]),
                    Answer::new("leave", "Leave it alone", &["contribute", repo, "--leave"]),
                ],
                ..Entry::new(
                    "maintainer",
                    &key[..12],
                    format!("Say whether {repo} still gets changes from you."),
                    format!("{} See {url}.", said(row, "why")),
                )
            }
        };
        let turned = turned_away(self.state);
        let turned = turned.iter().map(away);
        waiting(self.state)
            .iter()
            .filter_map(entry)
            .chain(turned)
            .collect()
    }

    fn software(&self) -> Vec<Entry> {
        let mut out = vec![];
        if let Some(to) = upkeep::asks() {
            let install = Answer::new("install", "Install it", &["upkeep", "self", "update"]);
            let done = "The new version starts once nobody needs the old one.";
            out.push(Entry {
                answers: vec![install.here().slow("Installing…", done)],
                ..Entry::new(
                    "install",
                    &to,
                    format!("Install Spool {to} while you are at this computer."),
                    "macOS asks once more what Spool may read, and the new version waits for your answer.",
                )
            });
        }
        let seen = upkeep::seen(self.state, self.pool);
        for app in upkeep::stalled(&seen) {
            let (name, to) = (crate::topology::title(&app.tool), &app.to);
            out.push(Entry {
                answers: vec![
                    Answer::open("Look at it", "updates", &["upkeep", "status"]),
                    Answer::go("Leave it"),
                ],
                ..Entry::new(
                    "updater",
                    &format!("{}-{to}", app.tool),
                    format!("Update {name}, which has been behind for a day with nothing fetched."),
                    format!(
                        "It is {} and {to} is out. Its own updater has not brought that version.",
                        app.from
                    ),
                )
            });
        }
        for tool in upkeep::broken(self.state, &seen) {
            let (name, to) = (crate::topology::title(&tool.tool), &tool.to);
            let (id, at) = match tool.host.as_str() {
                "local" => (format!("{}-{to}", tool.tool), String::new()),
                host => (format!("{}-{to}-{host}", tool.tool), format!(" on {host}")),
            };
            out.push(Entry {
                answers: vec![
                    Answer::open("Look at it", "updates", &["upkeep", "status"]),
                    Answer::go("Leave it"),
                ],
                ..Entry::new(
                    "updater",
                    &id,
                    format!("Update {name}{at} by hand, because an update by Spool broke off."),
                    format!(
                        "It is still {}, and {to} is out. Spool tries no version twice, and goes on with the next one.",
                        tool.from
                    ),
                )
            });
        }
        for tool in upkeep::hindered(self.state, self.pool, &seen) {
            let name = crate::topology::title(&tool.tool);
            let (key, at) = match tool.host.as_str() {
                "local" => (String::new(), String::new()),
                host => (format!("-{host}"), format!(" on {host}")),
            };
            let out_now = format!("{name} is {}, and {} is out.", tool.from, tool.to);
            let (ask, why) = match tool.detail.as_str() {
                "npm_too_old" => (
                    format!("Update npm{at}, so that Spool can update {name}."),
                    format!(
                        "{out_now} Spool needs npm 11 or newer for that. This brings it: npm install --global npm@11"
                    ),
                ),
                "npm_not_found" => (
                    format!("Update {name}{at} by hand, because Spool finds no npm there."),
                    format!(
                        "{out_now} It came with npm, and the PATH that Spool has leads to none."
                    ),
                ),
                "not_writable" => (
                    format!("Update {name}{at} by hand, because Spool may not write there."),
                    format!(
                        "{out_now} npm put it there with more rights than Spool has, as with sudo."
                    ),
                ),
                _ => (
                    format!("Install {name}{at} again, because it does not start."),
                    format!(
                        "npm put {} there, and it does not even tell its version.",
                        tool.from
                    ),
                ),
            };
            out.push(Entry {
                answers: vec![
                    Answer::open("Look at it", "updates", &["upkeep", "status"]),
                    Answer::go("Leave it"),
                ],
                ..Entry::new(
                    "updater",
                    // The same with each new version, so it asks once.
                    &format!("{}-{}{key}", tool.tool, tool.detail.replace('_', "-")),
                    ask,
                    why,
                )
            });
        }
        for app in upkeep::stuck(self.state, &seen) {
            let (name, to) = (crate::topology::title(&app.tool), &app.to);
            let run = [
                "upkeep",
                "apply",
                "--now",
                "--tool",
                &app.tool,
                "--expect-current",
                &app.from,
                "--expect-available",
                to,
            ];
            let restart = Answer::new("restart", "Restart it", &run);
            out.push(Entry {
                case: if app.tried { "restart.tried" } else { "restart" },
                answers: vec![restart.here().slow("Restarting…", format!("{name} is {to} now."))],
                ..Entry::new(
                    "restart",
                    &format!("{}-{to}", app.tool),
                    format!("Restart {name}, so that its update to {to} goes in."),
                    if app.tried {
                        "Spool tried it without success. Something in it may not be saved, so look at it first."
                    } else {
                        "It waited a day for a moment in which nothing works in it. A restart ends what works in it."
                    },
                )
            });
        }
        if let Ok(Some(lapsed)) = upkeep::lapsed(self.state, self.pool) {
            let mut answers = vec![
                Answer::open("Look at it", "updates", &["upkeep", "status"]),
                Answer::go("Leave it off"),
            ];
            if !lapsed.again.is_empty() {
                let run: Vec<_> = lapsed.again.iter().map(String::as_str).collect();
                // The app keeps what a person approved, so this happens there.
                let again = Answer::new("approve", "Approve it again", &run).here();
                answers.insert(0, again);
            }
            out.push(Entry {
                answers,
                ..Entry::new("policy", &lapsed.key, lapsed.ask, lapsed.why)
            });
        }
        for (name, new) in self.state.parent().map(kit::changed).unwrap_or_default() {
            out.push(Entry {
                answers: vec![Answer::go("Keep mine")],
                ..Entry::new(
                    SCRIPT,
                    &new[..12],
                    format!("Keep your own {name}?"),
                    "You changed it, so updates leave it alone. Delete it to get the new one.",
                )
            });
        }
        out
    }
}
