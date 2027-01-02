//! What every agent is doing and just did, one row per call. This is the feed
//! behind the live view. It carries IDs, times, outcomes and costs only, never a
//! goal, a reply, a source file or the text of a note.
use crate::{
    analytics, credit, hands,
    models::name,
    prices::{Bill, Used},
    queue, show,
    spec::Map,
    store::{Record, now, record_head, spread},
    trace,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

pub(crate) const MAX_RUNS: usize = 500;
const MAX_BODY: u64 = 8 * 1024 * 1024;
const MAX_SCAN: u64 = 64 * 1024 * 1024;

#[derive(clap::Args)]
pub struct Options {
    /// How far back to look.
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u32).range(1..=10080))]
    pub(crate) minutes: u32,
    /// List every call of that time, not only open ones and the last 20 that ended.
    #[arg(long)]
    pub(crate) all: bool,
    /// Print one picture of right now, in characters.
    #[arg(long, conflicts_with = "all")]
    pub(crate) still: bool,
}

#[derive(Default, Serialize)]
pub(crate) struct Call {
    /// Which event of the record sent it. Its steps are kept by this number.
    #[serde(skip)]
    pub(crate) event: usize,
    pub(crate) worker: String,
    pub(crate) role: String,
    /// The model that did it, how hard it thought and how fast it was. While it works, what it
    /// began with, or what its tool said since.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) uses: Option<String>,
    /// The same for programs, as `name::way` writes it.
    #[serde(skip)]
    pub(crate) way: String,
    pub(crate) step: u64,
    pub(crate) start: u64,
    /// Absent while the agent is still working.
    pub(crate) end: Option<u64>,
    pub(crate) elapsed_ms: Option<u64>,
    pub(crate) outcome: &'static str,
    #[serde(skip)]
    pub(crate) cancelled: bool,
    /// Whether nobody took it, so that it cost nothing.
    #[serde(skip)]
    pub(crate) refused: bool,
    /// Why it ended without an answer, in Spool's own words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) why: Option<String>,
    /// How many of the operator's notes this call carried.
    notes: usize,
    /// While it works, what its tool told until now.
    #[serde(flatten)]
    pub(crate) bill: Bill,
}

#[derive(Serialize)]
pub(crate) struct Mark {
    at: u64,
    pub(crate) kind: &'static str,
    pub(crate) step: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    worker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
}

/// A session on a maker's own computers.
#[derive(Serialize)]
struct Session {
    provider: Option<String>,
    worker: String,
    start: u64,
    end: Option<u64>,
    /// That of its call. Without a sign that it worked there is no call, and this is
    /// `started` where its maker accepted the start and `unknown` where nobody can tell.
    outcome: &'static str,
}

#[derive(Serialize)]
struct Run {
    run: String,
    job: Option<String>,
    status: String,
    /// A turn of the leader is no job.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    lead: bool,
    /// The job that this one is a smaller piece of.
    #[serde(skip_serializing_if = "Option::is_none")]
    piece_of: Option<String>,
    units: u64,
    calls: Vec<Call>,
    marks: Vec<Mark>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<Session>,
    /// The app an agent used last, when, and how often it used one.
    #[serde(skip_serializing_if = "Option::is_none")]
    hands: Option<Value>,
}

fn last_app(dir: &Path) -> Option<Value> {
    let done = hands::record(dir);
    let done: Vec<_> = done
        .iter()
        .filter(|e| e["detail"]["failed"].is_null())
        .collect();
    let last = done.last()?;
    Some(json!({"app":last["detail"]["app"],"at":last["at"],"actions":done.len()}))
}

/// Only the process running a job holds its lock. An old open call without one
/// belongs to a Spool that stopped, and nobody is working on it.
pub(crate) fn alive(dir: &Path) -> bool {
    let path = dir.join("lock");
    path.symlink_metadata().is_ok_and(|m| m.is_file())
        && fs::File::open(path)
            .is_ok_and(|f| matches!(f.try_lock_shared(), Err(fs::TryLockError::WouldBlock)))
}

pub(crate) fn outcome(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "reply" | "asked" => "replied",
        "quota_paused" => "quota",
        "dispatch_declined" => "declined",
        "edit_rejected" | "proposal_rejected" => "rejected",
        "worker_stopped" => "stopped",
        "unknown" => "lost",
        _ => return None,
    })
}

fn why(kind: &str, detail: &Value) -> Option<String> {
    let words = match (detail["stage"].as_str(), kind) {
        (None, _) => detail["why"].as_str()?,
        (Some("dropped"), _) => "its job was cancelled",
        (Some("not_started"), _) => detail["why"].as_str()?,
        // Its agent may still work.
        (Some("deadline"), "unknown") => "it did not answer in time",
        (Some("transport"), "unknown") => "the connection to it broke",
        (Some(_), "unknown") => "its answer could not be read",
        (Some("deadline"), _) => "it ran out of time",
        (Some("silent"), _) => "it showed no step",
        (Some("setup"), _) => "its setup command failed",
        (Some("signed_out"), _) => "nobody is signed in to it",
        (Some("no_model"), _) => "its maker does not offer this model to your account",
        (Some("no_connection"), _) => "it got no connection to its server, so nothing was sent",
        (Some("no_answer"), _) => "its model gave no answer",
        (Some("transport"), _) => "it stopped before it was done",
        (Some(_), _) => "its answer broke off or contradicts itself",
    };
    Some(words.to_owned())
}

fn words(uses: Option<Value>) -> Option<String> {
    Some(uses?["words"].as_str()?.to_owned())
}

pub(crate) fn calls(record: &Record, dir: &Path, alive: bool) -> (Vec<Call>, Vec<Mark>) {
    let mut calls: Vec<Call> = Vec::new();
    let mut marks = Vec::new();
    let mut open = 0;
    for (index, event) in record.events.iter().enumerate() {
        let detail = &event["detail"];
        let at = event["at"].as_u64().unwrap_or(0);
        let step = detail["step"].as_u64().unwrap_or(0);
        let text = |key: &str| detail[key].as_str().map(str::to_owned);
        let mut mark = |kind, worker, from| {
            marks.push(Mark {
                at,
                kind,
                step,
                worker,
                from,
            });
        };
        let kind = event["event"].as_str().unwrap_or("");
        if let Some(outcome) = outcome(kind) {
            // Results follow their own dispatch, one for each of its workers.
            if let Some(call) = calls[open..]
                .iter_mut()
                .find(|c| c.end.is_none() && detail["worker"] == c.worker)
            {
                call.outcome = outcome;
                call.cancelled = detail["stage"] == "dropped";
                call.refused = credit::refused(kind, detail["stage"].as_str());
                call.why = why(kind, detail);
                if let Some(uses) = words(name::noted(detail)) {
                    call.uses = Some(uses);
                    call.way = name::way(&call.worker, detail);
                }
                let used = Vec::<Used>::deserialize(&detail["used"]).unwrap_or_default();
                call.bill
                    .add_up(used, detail["tokens"].as_u64(), call.start);
                call.elapsed_ms = detail["elapsed_ms"].as_u64();
                call.end = Some(match call.elapsed_ms {
                    // Parallel results are recorded together, after the last.
                    Some(ms) => (call.start + ms.div_ceil(1000)).min(at.max(call.start)),
                    // Whoever went on after a crash gave it up, maybe days later.
                    None if kind == "unknown" => call.start,
                    None => at,
                });
            }
            continue;
        }
        match kind {
            "dispatch" => {
                for call in calls[open..].iter_mut().filter(|c| c.end.is_none()) {
                    let used = trace::used(dir, call.event, &call.worker);
                    call.bill.add_up(used.unwrap_or_default(), None, call.start);
                    call.outcome = "lost";
                    call.end = Some(call.start);
                    call.why = Some("Spool went on without its answer".into());
                }
                open = calls.len();
                for worker in detail["workers"].as_array().into_iter().flatten() {
                    let id = worker.as_str().unwrap_or("");
                    let of = |key: &str| detail[key][id].as_str().map(str::to_owned);
                    let picked = &detail["picked"][id];
                    calls.push(Call {
                        event: index,
                        bill: Bill {
                            billing: of("billing"),
                            model: of("models"),
                            ..Bill::default()
                        },
                        worker: id.into(),
                        role: text("role").unwrap_or_default(),
                        uses: words(name::sent(detail, id)),
                        way: name::way(id, picked),
                        step,
                        start: at,
                        end: None,
                        elapsed_ms: None,
                        outcome: "working",
                        cancelled: false,
                        refused: false,
                        why: None,
                        notes: detail["notes"].as_array().map_or(0, Vec::len),
                    });
                }
            }
            // A call without a reply has no time of its own. Alone, it took as
            // long as the wait for it.
            "joined" => {
                if let [call] = &mut calls[open..] {
                    call.elapsed_ms = call.elapsed_ms.or(detail["elapsed_ms"].as_u64());
                }
            }
            "check" if detail["passed"] == true => mark("passed", None, None),
            "check" => mark("failed", None, None),
            "handoff" => mark("handoff", text("writer"), text("original_writer")),
            "paused" => mark("paused", None, None),
            _ => {}
        }
    }
    for call in calls.iter_mut().filter(|c| c.end.is_none()) {
        let used = trace::used(dir, call.event, &call.worker);
        call.bill.add_up(used.unwrap_or_default(), None, call.start);
        if !alive {
            call.outcome = "lost";
            call.end = Some(call.start);
            call.why = Some("nobody is working on it".into());
        }
    }
    (calls, marks)
}

/// What the calls of one job took of one agent with one model.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Spent {
    pub(crate) calls: u64,
    pub(crate) ms: u64,
    pub(crate) tokens: u64,
    pub(crate) micro_usd: u64,
    /// Calls whose cost nobody knows, so that a sum never looks complete.
    #[serde(default)]
    pub(crate) unpriced: u64,
}

/// Every call of a run that ended, by `name::way`.
pub(crate) fn spent(calls: &[Call]) -> Map<Spent> {
    let mut all = Map::<Spent>::new();
    for call in calls.iter().filter(|c| c.end.is_some()) {
        let sum = all.entry(call.way.clone()).or_default();
        // A computer of your own takes no money.
        let free = call.refused || call.bill.billing.as_deref() == Some("local");
        sum.calls += 1;
        sum.ms += call.elapsed_ms.unwrap_or(0);
        sum.tokens += call.bill.tokens.unwrap_or(0);
        sum.micro_usd += call.bill.micro_usd.unwrap_or(0);
        sum.unpriced += u64::from(call.bill.micro_usd.is_none() && !free);
    }
    all
}

/// When an agent of this run last told what it did.
fn stepped(dir: &Path) -> Option<SystemTime> {
    let steps = fs::read_dir(dir.join("steps")).ok()?.flatten();
    steps
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .max()
}

/// The last sign of a call that nobody ended. It counts as ended at its start,
/// and would be out of sight although it broke off just now.
fn last_sign(call: &Call, dir: &Path) -> u64 {
    let path = trace::path(dir, call.event, &call.worker);
    let told = path.metadata().and_then(|m| m.modified()).ok();
    told.and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(call.start, |at| at.as_secs().max(call.start))
}

/// Read the runs that changed since then, newest first and within fixed
/// limits. Returns what was made of them, how many could not be read, and
/// whether a limit left some out.
pub(crate) fn scan<T: Send>(
    state: &Path,
    since: u64,
    most: usize,
    read: impl Fn(&Path, Record, bool) -> T + Sync,
) -> Result<(Vec<T>, usize, bool)> {
    Ok(scan_dirs(&run_dirs(state)?, since, most, read))
}

pub(crate) fn run_dirs(state: &Path) -> Result<Vec<PathBuf>> {
    let runs = state.join("runs");
    let mut dirs = Vec::new();
    if runs.try_exists()? {
        for entry in fs::read_dir(&runs)? {
            dirs.push(entry?.path());
            crate::io_counts::entry(false, true);
        }
    }
    Ok(dirs)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    Recent,
    IncludeLive,
    LiveFirst,
}

fn record_paths(
    dirs: &[PathBuf],
    since: u64,
    selection: Selection,
) -> Vec<(Reverse<bool>, Reverse<SystemTime>, PathBuf, u64)> {
    let floor = SystemTime::UNIX_EPOCH + Duration::from_secs(since);
    // The longest time that a job gives a call.
    let hour = Duration::from_secs(3600);
    let found = spread(dirs, |dir| {
        let path = dir.join("record.json");
        // Leftover files and half-made runs are not worth an error here.
        let meta = path.symlink_metadata().ok().filter(|m| m.is_file())?;
        let modified = meta.modified().ok()?;
        // Nothing is written while an agent works, so ask who still does.
        let older = modified < floor;
        // One that broke off meanwhile left at least its steps.
        let broke = || selection == Selection::LiveFirst && stepped(dir) >= Some(floor);
        if older
            && (selection == Selection::Recent
                || modified + hour < floor
                || !alive(dir) && !broke())
        {
            return None;
        }
        let first = selection == Selection::LiveFirst && (older || alive(dir));
        Some((Reverse(first), Reverse(modified), path, meta.len()))
    });
    let mut found: Vec<_> = found.into_iter().flatten().collect();
    found.sort_unstable();
    found
}

pub(crate) fn select_recent<T>(
    dirs: &[PathBuf],
    since: u64,
    most: usize,
    mut select: impl FnMut(&Path, Record, SystemTime) -> Option<T>,
) -> Vec<T> {
    record_paths(dirs, since, Selection::Recent)
        .into_iter()
        .filter(|(_, _, _, size)| *size <= MAX_BODY)
        .filter_map(|(_, Reverse(modified), path, _)| {
            let record = record_head(&path, MAX_BODY).ok()?;
            select(path.parent()?, record, modified)
        })
        .take(most)
        .collect()
}

pub(crate) fn scan_dirs<T: Send>(
    dirs: &[PathBuf],
    since: u64,
    most: usize,
    read: impl Fn(&Path, Record, bool) -> T + Sync,
) -> (Vec<T>, usize, bool) {
    scan_records(dirs, since, most, Selection::IncludeLive, read)
}

fn scan_records<T: Send>(
    dirs: &[PathBuf],
    since: u64,
    most: usize,
    selection: Selection,
    read: impl Fn(&Path, Record, bool) -> T + Sync,
) -> (Vec<T>, usize, bool) {
    let found = record_paths(dirs, since, selection);
    let mut truncated = false;
    let mut unreadable = 0;
    let mut left = MAX_SCAN;
    let mut paths = Vec::new();
    let mut counted = 0;
    for (_, modified, path, size) in found {
        // Its size alone refuses it, so it costs no read and no limit.
        let oversized = size > MAX_BODY;
        if !oversized {
            if counted == most {
                truncated = true;
                continue;
            }
            counted += 1;
        }
        if size > left {
            truncated = true;
            unreadable += usize::from(oversized);
            continue;
        }
        if oversized {
            unreadable += 1;
            continue;
        }
        left -= size;
        paths.push((modified, path));
    }
    // Live runs get room in the scan, but the report stays newest first.
    if selection == Selection::LiveFirst {
        paths.sort_unstable();
    }
    let rows = spread(&paths, |(_, path)| -> Option<T> {
        let record: Record = record_head(path, MAX_BODY).ok()?;
        let dir = path.parent()?;
        let live = record.open() && alive(dir);
        Some(read(dir, record, live))
    });
    let rows: Vec<_> = rows.into_iter().flatten().collect();
    unreadable += paths.len() - rows.len();
    (rows, unreadable, truncated)
}

/// Each try of the agents who wrote in one run, the first one first, and whether its check
/// passed. Nobody knows that where the agent `asked` something, or where the check still `runs`,
/// `broke` or was `cut` off, as when the shift ends while it runs.
pub(crate) fn tries(dir: &Path) -> Vec<Value> {
    let read = |dir: &Path, record: Record, live: bool| tries_of(&record, dir, live);
    let (rows, ..) = scan_dirs(&[dir.to_owned()], 0, 1, read);
    rows.into_iter().flatten().collect()
}

fn tries_of(record: &Record, dir: &Path, live: bool) -> Vec<Value> {
    let (calls, marks) = calls(record, dir, live);
    let writers: Vec<_> = calls.iter().filter(|call| call.role == "writer").collect();
    let row = |call: &&Call| {
        // Who asked something is called again in the same step. The check is of the last reply.
        let replied = |c: &&&Call| c.step == call.step && c.outcome == "replied";
        let last = writers.iter().rfind(replied);
        let last = last.is_some_and(|last| last.event == call.event);
        let checked =
            |mark: &&Mark| mark.step == call.step && ["passed", "failed"].contains(&mark.kind);
        let checked = marks.iter().rfind(checked).filter(|_| last);
        let broke = |e: &Value| e["event"] == "check_broke" && e["detail"]["step"] == call.step;
        let ends = |e: &&Value| {
            e["detail"]["worker"] == call.worker && e["event"].as_str().and_then(outcome).is_some()
        };
        let end = record.events.iter().skip(call.event).find(ends);
        let check = if end.is_some_and(|end| end["event"] == "asked") {
            Some("asked")
        } else if !last || checked.is_some() {
            None
        } else if record.events.iter().any(broke) {
            Some("broke")
        } else if live && record.status == "running" {
            Some("runs")
        } else {
            Some("cut")
        };
        json!({"worker":call.worker, "at":call.end.unwrap_or(call.start), "outcome":call.outcome,
            "passed":checked.map(|mark| mark.kind == "passed"), "check":check, "why":call.why})
    };
    writers.iter().map(row).collect()
}

pub fn run(state: &Path, options: &Options) -> Result<Value> {
    let as_of = now();
    let since = as_of.saturating_sub(u64::from(options.minutes) * 60);
    let read = |dir: &Path, record: Record, live: bool| {
        let (mut calls, mut marks) = calls(&record, dir, live);
        calls.retain(|c| {
            c.end.is_none_or(|end| end >= since)
                || c.outcome == "lost" && last_sign(c, dir) >= since
        });
        marks.retain(|m| m.at >= since);
        let status = match record.status.as_str() {
            "running" if !live => "interrupted",
            status => status,
        };
        let first = |key: &str| {
            let mut told = record.events.iter().map(|e| &e["detail"][key]);
            told.find_map(|value| value.as_str().map(str::to_owned))
        };
        let family = first("family");
        Run {
            lead: analytics::leads(dir, &record.id, family.as_deref()).unwrap_or(false),
            piece_of: first("piece_of"),
            job: record.id.strip_prefix("q-").map(str::to_owned),
            status: status.into(),
            units: record.units,
            calls,
            marks,
            session: None,
            hands: if live { last_app(dir) } else { None },
            run: record.id,
        }
    };
    let (mut rows, unreadable, truncated) = scan_records(
        &run_dirs(state)?,
        since,
        MAX_RUNS,
        Selection::LiveFirst,
        read,
    );
    let away = queue::improve::away(state).into_iter();
    rows.extend(away.filter(|a| a.open() || a.at() >= since).map(|a| {
        let mark = |at| Mark {
            at,
            kind: "passed",
            step: 1,
            worker: None,
            from: None,
        };
        let session = Session {
            provider: a.maker,
            worker: a.worker.clone(),
            start: a.start,
            end: a.end,
            outcome: match a.outcome {
                Some("working") if !a.worked => "started",
                Some("lost") if !a.worked => "unknown",
                outcome => outcome.unwrap_or("unknown"),
            },
        };
        // A start that was asked for or accepted is no work, so it is no call.
        let call = a.outcome.filter(|_| a.worked).map(|outcome| Call {
            way: a.worker.clone(),
            worker: a.worker,
            role: "writer".into(),
            step: 1,
            start: a.start,
            end: a.end,
            elapsed_ms: a.end.map(|end| (end - a.start) * 1000).filter(|ms| *ms > 0),
            outcome,
            ..Call::default()
        });
        Run {
            run: a.job,
            job: None,
            lead: false,
            piece_of: None,
            status: match session.outcome {
                "started" => "started".into(),
                _ => a.status.into(),
            },
            units: a.units,
            marks: a.passed.into_iter().map(mark).collect(),
            calls: call.into_iter().collect(),
            session: Some(session),
            hands: None,
        }
    }));
    let mut report = json!({
        "version":1, "as_of":as_of, "since":since,
        "unreadable":unreadable, "truncated":truncated
    });
    if options.all {
        report["runs"] = json!(rows);
        return Ok(report);
    }
    // The latest of all runs together, then back to the run of each.
    let mut calls = vec![];
    for (index, run) in rows.iter_mut().enumerate() {
        calls.extend(run.calls.drain(..).map(|call| (index, call)));
    }
    let older = show::latest(&mut calls, |(_, call)| call.end);
    for (index, call) in calls {
        rows[index].calls.push(call);
    }
    if older > 0 {
        // A run goes on while its check does, however long ago its call ended.
        let waits = |run: &Run| run.session.as_ref().is_some_and(|s| s.end.is_none());
        rows.retain(|run| run.status == "running" || waits(run) || !run.calls.is_empty());
        report["older"] = json!(older);
        let more = format!("spool activity --minutes {} --all", options.minutes);
        report["more"] = json!(more);
    }
    report["runs"] = json!(rows);
    show::trim(&mut report);
    Ok(report)
}

/// For a person: who is at work, then how the calls ended.
pub fn table(report: &Value) -> String {
    let (mut work, mut done, mut sessions) = (vec![], vec![], vec![]);
    let mut failed = None;
    let as_of = report["as_of"].as_u64().unwrap_or_default();
    for run in report["runs"].as_array().into_iter().flatten() {
        let job = run["job"].as_str().or(run["run"].as_str());
        let session = &run["session"];
        if session.is_object() && run["calls"].as_array().is_none_or(Vec::is_empty) {
            sessions.push(json!({"agent":session["worker"], "job":job,
                "provider":session["provider"], "outcome":session["outcome"],
                "started_at":session["start"], "ended_at":session["end"]}));
        }
        for call in run["calls"].as_array().into_iter().flatten() {
            if call["end"].is_null() {
                let start = call["start"].as_u64().unwrap_or(as_of);
                let seconds = as_of.saturating_sub(start);
                work.push(
                    json!({"agent":call["worker"], "job":job, "for_seconds":seconds,
                    "provider":session["provider"],
                    "tokens":call["tokens"], "cost_micro_usd":call["micro_usd"]}),
                );
            } else {
                let mut row = json!({"agent":call["worker"], "job":job, "ended_at":call["end"],
                    "provider":session["provider"],
                    "outcome":call["outcome"], "took_ms":call["elapsed_ms"],
                    "tokens":call["tokens"], "cost_micro_usd":call["micro_usd"]});
                if let Some(why) = call["why"].as_str() {
                    row["why"] = json!(why);
                    let agent = call["worker"].as_str().unwrap_or_default();
                    let id = run["run"].as_str().unwrap_or_default();
                    let told = format!("{agent}: {why} (see spool status {id})");
                    failed = failed.max(Some((call["end"].as_u64(), told)));
                }
                done.push(row);
            }
        }
    }
    done.sort_by_key(|row| Reverse(row["ended_at"].as_u64()));
    let mut shown = json!({"at_work":work, "sessions_without_a_sign_of_work":sessions,
        "done_lately":done,
        "older":report["older"], "more":report["more"]});
    if report["unreadable"].as_u64() > Some(0) {
        shown["unreadable_runs"] = report["unreadable"].clone();
    }
    if let Some((_, told)) = failed {
        shown["last_failure"] = json!(told);
    }
    if report["truncated"] == true {
        shown["older_runs"] = json!("left out at the scan limit");
    }
    // Without `--all` there are few.
    show::all(&shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(events: Value) -> Record {
        serde_json::from_value(json!({
            "id":"q-job","input_sha256":"","pool_sha256":"","policy_sha256":"","action":"",
            "status":"running","units":1,"events":events,"candidate_sha256":null,"replies":{}
        }))
        .unwrap()
    }

    #[test]
    fn a_call_that_is_open_says_what_it_was_sent_off_with() {
        let detail = json!({"step":1,"role":"writer","workers":["g","h","i"],
            "models":{"g":"gemini-4-neon-high","h":"gemini-4-neon-high"},
            "picked":{"g":{"model":"gemini-4-neon-low"}}});
        let open = record(json!([{"event":"dispatch","at":5,"detail":detail}])).open_call();
        let uses = open.unwrap()["uses"].take();
        // One was picked for this call, one follows its worker, and of one nobody knows.
        assert_eq!(uses["g"]["words"], "Gemini 4 Neon low");
        assert_eq!(uses["h"]["words"], "Gemini 4 Neon high");
        assert_eq!(uses.as_object().unwrap().len(), 2);
    }

    #[test]
    fn a_call_that_the_plan_refused_has_a_known_cost() {
        let sent = json!({"step":1,"role":"writer","workers":["a"],"billing":{"a":"subscription"}});
        for (event, more, unpriced) in [
            ("quota_paused", json!({}), 0),
            ("dispatch_declined", json!({}), 0),
            ("worker_stopped", json!({"stage":"signed_out"}), 0),
            ("worker_stopped", json!({"stage":"not_started"}), 0),
            ("worker_stopped", json!({"stage":"no_model"}), 0),
            ("worker_stopped", json!({"stage":"no_connection"}), 0),
            ("worker_stopped", json!({"stage":"silent"}), 1),
            ("reply", json!({"tokens":7}), 1),
        ] {
            let mut ended = json!({"step":1,"worker":"a"});
            let more = more.as_object().unwrap().clone();
            ended.as_object_mut().unwrap().extend(more);
            let events = json!([{"event":"dispatch","at":5,"detail":sent},
                {"event":event,"at":6,"detail":ended}]);
            let (calls, _) = calls(&record(events), Path::new("none"), false);
            let sum = &spent(&calls)["a"];
            assert_eq!((sum.calls, sum.unpriced), (1, unpriced), "{event} {ended}");
        }
    }

    #[test]
    fn a_try_says_whether_its_check_passed_still_runs_or_broke() {
        let call = |step: u64, at: u64, event: &str| {
            [
                json!({"event":"dispatch","at":at,"detail":{"step":step,"role":"writer","workers":["a"]}}),
                json!({"event":event,"at":at + 1,"detail":{"step":step,"worker":"a"}}),
            ]
        };
        let tries = |more: Vec<Value>, live| {
            // It asked something, and went on with the same step after the answer.
            let events = call(1, 10, "asked").into_iter().chain(call(1, 20, "reply"));
            let record = record(events.chain(more).collect());
            let rows = tries_of(&record, Path::new("none"), live).into_iter();
            let rows = rows.map(|row| (row["passed"].clone(), row["check"].clone()));
            rows.collect::<Vec<_>>()
        };
        let asked = (Value::Null, json!("asked"));
        assert_eq!(
            tries(vec![], true),
            [asked.clone(), (Value::Null, json!("runs"))]
        );
        // The shift ended while it ran. The agent did hand in a change.
        assert_eq!(
            tries(vec![], false),
            [asked.clone(), (Value::Null, json!("cut"))]
        );
        let broke = json!({"event":"check_broke","at":22,"detail":{"step":1,"why":"no room"}});
        assert_eq!(
            tries(vec![broke.clone()], false)[1],
            (Value::Null, json!("broke"))
        );
        // Then it ran after all, and the next step begins.
        let failed = json!({"event":"check","at":23,"detail":{"step":1,"passed":false}});
        let mut more = vec![broke, failed];
        more.extend(call(2, 30, "reply"));
        assert_eq!(
            tries(more, true),
            [
                asked,
                (json!(false), Value::Null),
                (Value::Null, json!("runs"))
            ]
        );
    }

    #[test]
    fn a_run_names_the_app_that_was_really_used_last() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(last_app(dir.path()), None);
        let line = |at: u64, app: &str, failed: Option<&str>| {
            let detail = json!({"worker":"a","did":"press","app":app,"failed":failed});
            json!({"at":at,"event":"hands","detail":detail}).to_string()
        };
        let lines = [
            line(5, "Notes", None),
            line(7, "Demo", None),
            line(9, "Mail", Some("not yours")),
        ];
        fs::write(dir.path().join("hands.jsonl"), lines.join("\n")).unwrap();
        let used = json!({"app":"Demo","at":7,"actions":2});
        assert_eq!(last_app(dir.path()), Some(used));
    }

    #[test]
    fn a_trace_becomes_calls_that_name_who_worked_and_how_it_ended() {
        let events = json!([
            {"event":"dispatch","at":10,"detail":{"step":1,"role":"reader","workers":["a","b"]}},
            {"event":"reply","at":19,"detail":{"step":1,"worker":"a","elapsed_ms":2100}},
            {"event":"reply","at":19,"detail":{"step":1,"worker":"b","elapsed_ms":8800}},
            {"event":"joined","at":19,"detail":{"step":1}},
            {"event":"dispatch","at":20,"detail":{"step":1,"role":"writer","workers":["a"],"notes":[1,2]}},
            {"event":"quota_paused","at":21,"detail":{"step":1,"worker":"a"}},
            {"event":"handoff","at":22,"detail":{"step":1,"writer":"b","original_writer":"a"}},
            {"event":"dispatch","at":22,"detail":{"step":1,"role":"writer","workers":["b"]}},
        ]);
        let (calls, marks) = calls(&record(events.clone()), Path::new("none"), true);
        let seen: Vec<_> = calls
            .iter()
            .map(|c| (c.worker.as_str(), c.outcome, c.start, c.end, c.notes))
            .collect();
        assert_eq!(
            seen,
            [
                ("a", "replied", 10, Some(13), 0),
                ("b", "replied", 10, Some(19), 0),
                ("a", "quota", 20, Some(21), 2),
                ("b", "working", 22, None, 0),
            ]
        );
        assert_eq!(marks[0].kind, "handoff");
        assert_eq!(marks[0].from.as_deref(), Some("a"));
        // Without a live process, nobody is working on that last call.
        let (calls, _) = super::calls(&record(events), Path::new("none"), false);
        assert_eq!((calls[3].outcome, calls[3].end), ("lost", Some(22)));
    }

    #[test]
    fn a_call_tells_its_tokens_and_what_they_cost_also_while_it_works() {
        let dir = tempfile::tempdir().unwrap();
        let who = json!(["plan", "home", "total", "odd", "key", "new"]);
        let detail = json!({"step":1,"role":"reader","workers":who,
            "billing":{"plan":"subscription","home":"local","total":"credit","odd":"subscription","key":"api"},
            "models":{"key":"claude-haiku-4-5"}});
        let ended = |worker: &str, used: Value| {
            let detail = json!({"step":1,"worker":worker,"tokens":7,"used":used});
            json!({"event":"reply","at":19,"detail":detail})
        };
        let haiku = json!({"model":"claude-haiku-4-5","input":900_000,"cached":1_000_000});
        let events = json!([
            {"event":"dispatch","at":10,"detail":detail},
            ended("plan", json!([haiku, haiku])),
            ended("home", json!([haiku])),
            ended("total", Value::Null),
            ended("odd", json!([haiku, {"input":1}])),
        ]);
        // The tool of this one does not say its model, but the pool does.
        let told = trace::path(dir.path(), 0, "key").with_extension("used");
        fs::create_dir_all(told.parent().unwrap()).unwrap();
        fs::write(told, r#"[{"input":500000}]"#).unwrap();
        let (calls, _) = calls(&record(events), dir.path(), true);
        let bill = |c: &Call| (c.bill.tokens, c.bill.micro_usd);
        assert_eq!(
            calls.iter().map(bill).collect::<Vec<_>>(),
            [
                (Some(3_800_000), Some(2_000_000)),
                (Some(1_900_000), None),
                (Some(7), None),
                (Some(1_900_001), None),
                (Some(500_000), Some(500_000)),
                (None, None),
            ]
        );
        let call = json!(calls[4]);
        assert_eq!(
            (&call["billing"], &call["model"]),
            (&json!("api"), &Value::Null)
        );
        let shown = table(&json!({"as_of":70,"runs":[{"run":"q-a","job":"a","calls":calls}]}));
        assert!(
            shown.contains("500.0k") && shown.contains("$0.50"),
            "{shown}"
        );
        assert!(shown.contains("3.8M") && shown.contains("$2.00"), "{shown}");
    }

    #[test]
    fn a_session_that_only_started_is_not_listed_as_work() {
        let session = |outcome: &str, end: Value| json!({"provider":"claude","worker":"sky","start":10,"end":end,"outcome":outcome});
        let call = |outcome: &str, end: Value| json!([{"worker":"sky","start":10,"end":end,"outcome":outcome}]);
        let text = table(&json!({"as_of":70,"runs":[
            {"run":"asked","calls":[],"session":session("unknown", Value::Null)},
            {"run":"accepted","calls":[],"session":session("started", Value::Null)},
            {"run":"seen","calls":call("working", Value::Null),"session":session("working", Value::Null)},
            {"run":"done","calls":call("replied", json!(60)),"session":session("replied", json!(60))},
        ]}));
        let jobs = |heading: &str| -> Vec<&str> {
            let part = text.split("\n\n").find(|part| part.starts_with(heading));
            let part = part.unwrap_or_else(|| panic!("no {heading} in {text}"));
            assert!(part.contains("claude"), "{text}");
            let all = ["asked", "accepted", "seen", "done"];
            all.into_iter().filter(|job| part.contains(job)).collect()
        };
        assert_eq!(jobs("At work"), ["seen"]);
        assert_eq!(jobs("Done lately"), ["done"]);
        assert_eq!(jobs("Sessions without"), ["asked", "accepted"]);
    }

    #[test]
    fn a_short_report_has_what_goes_on_and_the_latest_calls_of_all_runs() {
        let state = tempfile::tempdir().unwrap();
        let start = now() - 600;
        let event = |kind, n, worker: Value| {
            let detail = json!({"step":n,"role":"writer","worker":"a","workers":worker});
            json!({"event":kind,"at":start + n,"detail":detail})
        };
        let sent = |n| event("dispatch", n, json!(["a"]));
        let call = |n| [sent(n), event("reply", n, Value::Null)];
        let save = |run: &str, status: &str, events: Vec<Value>| {
            let mut record = json!(record(events.into()));
            record["id"] = json!(run);
            record["status"] = json!(status);
            let dir = state.path().join("runs").join(run);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("record.json"), record.to_string()).unwrap();
            let lock = fs::File::create(dir.join("lock")).unwrap();
            if status == "running" {
                lock.lock().unwrap();
            }
            lock
        };
        let _works = save("works", "running", vec![sent(0)]);
        save("gone", "verified", (1..=2).flat_map(call).collect());
        let _checks = save("checks", "running", call(3).into());
        save("both", "verified", (4..=7).flat_map(call).collect());
        save("late", "verified", (8..=26).flat_map(call).collect());
        let show = |all| {
            run(
                state.path(),
                &Options {
                    minutes: 15,
                    all,
                    still: false,
                },
            )
            .unwrap()
        };
        let calls = |report: &Value| {
            let runs = report["runs"].as_array().unwrap().iter();
            let mut runs: Vec<_> = runs
                .map(|run| {
                    (
                        run["run"].to_string(),
                        run["calls"].as_array().unwrap().len(),
                    )
                })
                .collect();
            runs.sort();
            runs
        };
        let short = show(false);
        let left = [("both", 1), ("checks", 0), ("late", 19), ("works", 1)];
        assert_eq!(
            calls(&short),
            left.map(|(run, n)| (json!(run).to_string(), n))
        );
        assert_eq!(short["older"], 6);
        assert_eq!(short["more"], "spool activity --minutes 15 --all");
        assert!(!short.to_string().contains("null"), "{short}");
        assert!(table(&short).ends_with("\n\n6 older with spool activity --minutes 15 --all"));
        let all = show(true);
        assert_eq!(calls(&all).iter().map(|run| run.1).sum::<usize>(), 27);
        assert!(all.get("older").is_none() && all["runs"][0].get("job").is_some());
    }

    #[test]
    fn a_call_that_a_later_one_replaced_keeps_what_it_used() {
        let dir = tempfile::tempdir().unwrap();
        let detail = json!({"step":1,"role":"writer","workers":["a"]});
        let sent = json!({"event":"dispatch","at":10,"detail":detail});
        let told = trace::path(dir.path(), 0, "a").with_extension("used");
        fs::create_dir_all(told.parent().unwrap()).unwrap();
        fs::write(told, r#"[{"input":500000}]"#).unwrap();
        let (calls, _) = calls(&record(json!([sent, sent])), dir.path(), true);
        assert_eq!(calls[0].bill.tokens, Some(500_000));
    }

    #[test]
    fn a_lost_call_says_what_is_known_and_no_time_that_nobody_measured() {
        let mut events = json!([
            {"event":"dispatch","at":10,"detail":{"step":1,"role":"writer","workers":["a"]}},
            {"event":"unknown","at":7210,"detail":{"step":1,"worker":"a"}},
            {"event":"joined","at":7210,"detail":{"step":1}},
        ]);
        let told = |events: &Value| {
            let (calls, _) = calls(&record(events.clone()), Path::new("none"), true);
            (calls[0].end, calls[0].why.clone())
        };
        // Spool crashed, and somebody went on hours later.
        assert_eq!(told(&events), (Some(10), None));
        for (stage, words) in [
            ("transport", "the connection to it broke"),
            ("deadline", "it did not answer in time"),
            ("proposal_json", "its answer could not be read"),
        ] {
            let detail = json!({"step":1,"worker":"a","elapsed_ms":9500,"stage":stage});
            events[1] = json!({"event":"unknown","at":20,"detail":detail});
            assert_eq!(told(&events), (Some(20), Some(words.into())));
        }
        for (stage, words) in [
            ("not_started", "could not start command x"),
            ("signed_out", "nobody is signed in to it"),
            (
                "no_model",
                "its maker does not offer this model to your account",
            ),
            (
                "no_connection",
                "it got no connection to its server, so nothing was sent",
            ),
            ("no_answer", "its model gave no answer"),
            ("silent", "it showed no step"),
        ] {
            let detail = json!({"step":1,"worker":"a","elapsed_ms":9500,"stage":stage,
                "why":"could not start command x"});
            events[1] = json!({"event":"worker_stopped","at":20,"detail":detail});
            assert_eq!(told(&events), (Some(20), Some(words.into())));
        }
    }

    fn long_run(state: &Path) -> fs::File {
        let dir = state.join("runs/long");
        fs::create_dir_all(&dir).unwrap();
        let at = now() - 40 * 60;
        let events = json!([
            {"event":"dispatch","at":at,"detail":{"step":1,"role":"writer","workers":["a"]}}
        ]);
        let mut live = record(events);
        live.id = "long".into();
        let path = dir.join("record.json");
        fs::write(&path, serde_json::to_vec(&live).unwrap()).unwrap();
        let since = SystemTime::UNIX_EPOCH + Duration::from_secs(at);
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(since).unwrap();
        let lock = fs::File::create(dir.join("lock")).unwrap();
        lock.lock().unwrap();
        lock
    }

    #[test]
    fn a_call_from_before_the_chosen_time_shows_for_as_long_as_somebody_works() {
        let state = tempfile::tempdir().unwrap();
        let lock = long_run(state.path());
        let options = Options {
            minutes: 15,
            all: false,
            still: false,
        };
        let shown = || run(state.path(), &options).unwrap()["runs"].clone();
        assert_eq!(shown()[0]["calls"][0]["outcome"], "working");
        // A program that starts in another test can still have a copy of it.
        lock.unlock().unwrap();
        assert_eq!(shown(), json!([]));
        // Its agent told a step since then, so it broke off after that.
        let steps = state.path().join("runs/long/steps");
        fs::create_dir(&steps).unwrap();
        fs::write(steps.join("0-b.jsonl"), "").unwrap();
        assert_eq!(shown()[0]["calls"], json!([]));
        fs::write(steps.join("0-a.jsonl"), "").unwrap();
        assert_eq!(shown()[0]["calls"][0]["outcome"], "lost");
        assert_eq!(shown()[0]["status"], "interrupted");
    }

    #[test]
    fn live_runs_stay_visible_after_five_hundred_newer_runs() {
        let state = tempfile::tempdir().unwrap();
        let lock = long_run(state.path());
        let mut finished = record(json!([]));
        finished.status = "verified".into();
        for i in 0..500 {
            finished.id = format!("done-{i}");
            let dir = state.path().join("runs").join(&finished.id);
            fs::create_dir(&dir).unwrap();
            fs::write(
                dir.join("record.json"),
                serde_json::to_vec(&finished).unwrap(),
            )
            .unwrap();
        }
        let options = Options {
            minutes: 60,
            all: true,
            still: false,
        };
        let report = run(state.path(), &options).unwrap();
        let runs = report["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 500);
        assert_eq!(report["truncated"], true);
        // The oldest run keeps its place at the end of the report.
        assert_eq!(runs.last().unwrap()["run"], "long");
        assert_eq!(runs.last().unwrap()["calls"][0]["outcome"], "working");

        lock.unlock().unwrap();
        let report = run(state.path(), &options).unwrap();
        let runs = report["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 500);
        assert!(runs.iter().all(|r| r["run"] != "long"));
    }
}
