//! A loop that improves Spool runs its own newest version. It builds a green commit and
//! tries it on a copy of the state. Then the shift goes on as that program, and the loop,
//! still the former one, looks after it. After a good hour the loop follows. So one of
//! the two is always proven, and both go back if less gets done than before.
use super::{Round, ship::Hub, still};
use crate::{
    activity, cores,
    queue::{Entry, Queue},
    spec::{Pool, read},
    still::{CLOSED, ENDED, Event, NEWEST, RELEASE, REQUEST, known, started},
    store::{self, Ledger, now, save, saved},
    transport, upkeep,
};
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    thread::JoinHandle,
    time::UNIX_EPOCH,
};

const FOLDER: &str = "newest";
/// What the program is made of. A change to anything else needs no new one.
const PARTS: [&str; 6] = [
    "src",
    "adapters",
    "Cargo.toml",
    "Cargo.lock",
    "release/install.py",
    "release/source_build.py",
];
const HOUR: u64 = 3600;
/// The first half hour goes to calls that begin again, and the hour after it counts.
const PROOF: u64 = HOUR + HOUR / 2;
/// How soon to look again if no commit is green or a build or trial fails.
const SOON: u64 = 600;
const BUILD_MS: u64 = 3_600_000;
const COMMAND_MS: u64 = 120_000;
/// So many times that it went back stay in the record.
const RETURNS: usize = 20;
/// More than this is no record that a program has to read.
const LARGEST: u64 = 64 << 20;

/// Run the newest version of this project, because it is Spool itself.
#[derive(Clone, schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Newest {
    /// Change to a newer version at most this often. Each time the shift first lets its
    /// calls end.
    #[serde(default = "hours")]
    #[schemars(range(min = 1, max = 720))]
    every_hours: u64,
    /// Builds it, in a clean copy of a commit whose checks have all passed.
    #[serde(default = "build")]
    build: Vec<String>,
    /// Where the program is then, from the top of that copy.
    #[serde(default = "program")]
    program: PathBuf,
}
fn hours() -> u64 {
    6
}
fn build() -> Vec<String> {
    let words = "cargo build --release --locked --bin spool";
    words.split(' ').map(str::to_owned).collect()
}
fn program() -> PathBuf {
    "target/release/spool".into()
}

impl Newest {
    pub(super) fn check(&self) -> Result<()> {
        let inside = self.program.to_str().is_some_and(crate::spec::source_path);
        ensure!(
            (1..=720).contains(&self.every_hours) && crate::spec::command_ok(&self.build) && inside,
            "`newest` needs 1–720 hours, a command that builds and a program inside the project"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    #[default]
    Rest,
    /// Built and tried. The shift changes to it once its calls have ended.
    Ready,
    /// The shift proves it.
    Shift,
    /// The shift proved it. The loop changes when it can.
    LoopReady,
    /// The loop runs it as well, and proves itself.
    Loop,
    Kept,
    /// It was not good enough, so both run the former one.
    Back,
}

/// The rules that count against a new version.
const LANDINGS: &str = "fewer_landings";
const CALLS: &str = "more_failed_calls";
const ENDS: &str = "ended";

/// One time that it went back.
#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Return {
    at: u64,
    commit: String,
    /// In words, so that a former program can read a rule that it does not have.
    rule: String,
    why: String,
}

/// What an hour gave.
#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(default)]
struct Hour {
    landed: usize,
    calls: usize,
    failed: usize,
    /// Accounts that could take a call at its end.
    accounts: usize,
}

impl Hour {
    fn now(pool: &Pool, state: &Path) -> Result<Self> {
        let since = now() - HOUR;
        let read = |dir: &Path, record, alive| activity::calls(&record, dir, alive).0;
        let (runs, ..) = activity::scan(state, since, usize::MAX, read)?;
        let ended = |call: &activity::Call| call.end.is_some_and(|end| end >= since);
        let calls: Vec<_> = runs.into_iter().flatten().filter(ended).collect();
        let ledger = Ledger::load(state)?;
        let open = |group: &&String| ledger.paused_until(group, now()).is_none();
        Ok(Self {
            landed: still::landed(state, since),
            calls: calls.len(),
            failed: calls.iter().filter(|call| Self::failed(call)).count(),
            accounts: pool.groups.keys().filter(open).count(),
        })
    }

    fn failed(call: &activity::Call) -> bool {
        !call.cancelled && matches!(call.outcome, "lost" | "stopped")
    }

    /// Why this one was so much worse that chance is no reason.
    fn worse(&self, before: &Self) -> Option<(&'static str, String)> {
        let share = |hour: &Self| hour.failed * 100 / hour.calls.max(1);
        if before.landed >= 4 && self.landed * 2 < before.landed {
            let (now, then) = (self.landed, before.landed);
            let why = format!("{now} changes landed in an hour, and {then} before");
            return Some((LANDINGS, why));
        }
        (self.calls >= 8 && share(self) >= 50 && share(before) < 25).then(|| {
            let (now, then) = (share(self), share(before));
            let why = format!("{now} % of the calls of an hour broke off, and {then} % before");
            (CALLS, why)
        })
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Record {
    stage: Stage,
    /// When this stage began.
    since: u64,
    /// When to compare again, if something else spoiled the last hour.
    not_before: u64,
    /// When the shift began to run the new program.
    shift_since: u64,
    /// When the loop began to run it as well.
    loop_since: u64,
    /// When somebody last looked for a newer commit.
    looked: u64,
    /// What the newest program was built from.
    commit: String,
    to: PathBuf,
    /// The programs whose place it takes, and when each file was last changed. A release
    /// that somebody put there since is another one. It goes back to the last of them.
    former: Vec<(PathBuf, u64)>,
    former_commit: String,
    before: Hour,
    after: Hour,
    measured: bool,
    why: Option<String>,
    /// The loop that builds it.
    id: String,
    /// Commits that were not good enough.
    bad: BTreeSet<String>,
    /// The commit that could not be built or tried the last time. A download can break off,
    /// so only the second time counts.
    failed: String,
    /// Why the last look for a newer commit came to nothing.
    trouble: Option<String>,
    /// Each time that it went back, the last one at the end.
    returns: Vec<Return>,
}

fn folder(state: &Path) -> PathBuf {
    state.join(FOLDER)
}

fn stamp(path: &Path) -> u64 {
    let time = saved(path).and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    time.unwrap_or_default().as_secs()
}

fn own() -> Result<PathBuf> {
    Ok(upkeep::program()?.canonicalize()?)
}

fn load(state: &Path) -> Record {
    read(&folder(state).join("record.json")).unwrap_or_default()
}

fn change<T>(state: &Path, change: impl FnOnce(&mut Record) -> T) -> Result<T> {
    fs::create_dir_all(folder(state))?;
    let _one = store::wait(&folder(state).join("lock"))?;
    let mut record = load(state);
    let out = change(&mut record);
    save(&folder(state).join("record.json"), &record)?;
    Ok(out)
}

impl Record {
    fn turn(&mut self, stage: Stage) {
        (self.stage, self.since) = (stage, now());
        self.not_before = 0;
        match stage {
            Stage::Shift => self.shift_since = self.since,
            Stage::Loop => self.loop_since = self.since,
            _ => {}
        }
    }

    fn back(&mut self, rule: &str, why: String) {
        self.turn(Stage::Back);
        self.bad.insert(self.commit.clone());
        self.why = Some(why.clone());
        self.returns.push(Return {
            at: self.since,
            commit: self.commit.clone(),
            rule: rule.into(),
            why,
        });
        let old = self.returns.len().saturating_sub(RETURNS);
        self.returns.drain(..old);
    }

    /// What this process should go on as.
    fn aim(&self, own: &Path, shift: bool) -> Option<&Path> {
        let to = match self.stage {
            Stage::Rest => return None,
            Stage::Ready | Stage::Shift if !shift => return None,
            Stage::Back => &self.former.last()?.0,
            _ if cfg!(windows) || upkeep::off() => return None,
            _ => &self.to,
        };
        let same = |(path, time): &(PathBuf, u64)| path == own && stamp(path) == *time;
        let known = own == self.to || self.former.iter().any(same);
        (known && own != to && to.is_file()).then_some(to)
    }
}

/// The program that the shift or the loop should go on as, if that is another one.
pub(crate) fn aim(state: &Path, shift: bool) -> Option<PathBuf> {
    let record = load(state);
    record.aim(&own().ok()?, shift).map(Path::to_owned)
}

/// The same for one that has let go of everything and changes now.
pub(crate) fn change_over(state: &Path, shift: bool) -> Option<PathBuf> {
    let to = aim(state, shift)?;
    let turn = |record: &mut Record| match (record.stage, shift) {
        (Stage::Ready, true) => record.turn(Stage::Shift),
        (Stage::LoopReady, false) => record.turn(Stage::Loop),
        _ => {}
    };
    change(state, turn).ok().map(|()| to)
}

/// Whether the shift works with a version that the loop built, and this is another one.
/// Then the scripts beside the pool are those of that version.
pub(crate) fn leads(state: &Path) -> bool {
    let works = crate::again::at_work(state).and_then(|works| works.canonicalize().ok());
    works.is_some_and(|works| works == load(state).to && own().is_ok_and(|own| own != works))
}

/// The shift or the loop ended without being told to. If its program is not proven yet,
/// it goes on as the former one. What was over when the computer started has no fault in that.
pub(crate) fn fell(
    state: &Path,
    shift: bool,
    program: &Path,
    ended: Option<u64>,
) -> Option<PathBuf> {
    let record = load(state);
    let program = program.canonicalize().ok()?;
    let new = program == record.to;
    // One that ended at once had no time to write down that it is the new one.
    let ours = new || record.former.iter().any(|(path, _)| *path == program);
    let unproven = match record.stage {
        Stage::Shift => shift && ours,
        Stage::Loop => !shift && ours,
        Stage::Back if new => return Some(record.former.last()?.0.clone()),
        _ => false,
    };
    if !unproven || ended.is_some_and(|at| at < started()) {
        return None;
    }
    let who = if shift { "shift" } else { "loop" };
    let back = |record: &mut Record| {
        let why = format!("its {who} ended without being told to");
        record.back(ENDS, why);
        record.former.last().map(|(path, _)| path.clone())
    };
    change(state, back).ok().flatten()
}

/// Whether the last hour can be a bad one without any fault of the program.
fn excused(state: &Path, id: &str, before: &Hour, after: &Hour) -> bool {
    let queue = Queue::new(state);
    let runs = queue.consumer_active().unwrap_or(false) && still::any(state);
    let elsewhere =
        |event: &Event| [CLOSED, ENDED, RELEASE, REQUEST].contains(&event.kind.as_str());
    !runs
        || queue.paused().unwrap_or(true)
        || still::idle(state, id, now() - HOUR)
        || started() + PROOF > now()
        || after.accounts * 2 < before.accounts
        || crate::still::events(state).iter().any(elsewhere)
}

/// Compare the two hours when it is time. The shift and the loop both ask for it, so a new
/// version is never the only one that judges itself.
pub(crate) fn look(pool: &Pool, state: &Path) -> Result<()> {
    let record = load(state);
    let next = match record.stage {
        Stage::Shift => Stage::LoopReady,
        Stage::Loop => Stage::Kept,
        _ => return Ok(()),
    };
    if (record.since + PROOF).max(record.not_before) > now() {
        return Ok(());
    }
    let after = Hour::now(pool, state)?;
    let worse = after.worse(&record.before);
    let excused = worse.is_some() && excused(state, &record.id, &record.before, &after);
    let was = (record.stage, record.since, record.not_before);
    change(state, |record| {
        // The other one was faster.
        if (record.stage, record.since, record.not_before) != was {
            return;
        }
        record.after = after;
        record.measured = true;
        match worse {
            // The next hour says more.
            Some(_) if excused => record.not_before = now() + HOUR,
            Some((rule, why)) => record.back(rule, why),
            None => record.turn(next),
        }
    })
}

/// Going back is news for an hour.
pub(crate) fn event(state: &Path) -> Option<Event> {
    let record = load(state);
    if record.stage != Stage::Back || record.since + HOUR < now() {
        return None;
    }
    // Somebody who turns it off needs no news of that.
    let why = record.why.as_deref()?;
    let does = "What it did goes on, and Spool leaves that version out.";
    Some(Event {
        kind: NEWEST.into(),
        key: record.commit.chars().take(8).collect(),
        since: record.since,
        evidence: known([
            ("commit", json!(record.commit)),
            ("before", json!(record.before)),
            ("after", json!(record.after)),
        ]),
        ..Event::new(why, does)
    })
}

/// For `spool improve status`.
pub(super) fn view(state: &Path) -> Option<Value> {
    let record = load(state);
    (record.looked > 0).then(|| {
        json!({"stage":record.stage, "since":record.since, "looked":record.looked,
            "commit":record.commit, "before":record.before, "after":record.after,
            "why":record.why, "trouble":record.trouble, "measured":record.measured, "former_commit":record.former_commit,
            "shift_since":record.shift_since, "loop_since":record.loop_since,
            "returns":record.returns})
    })
}

pub(crate) fn text(report: &Value) -> String {
    let mut rest = report.clone();
    let Some(record) = rest.as_object_mut().and_then(|row| row.remove("newest")) else {
        return crate::show::text(report);
    };
    let commit = record["commit"].as_str().unwrap_or_default();
    let former = match record["former_commit"].as_str() {
        Some(commit) if !commit.is_empty() => format!("commit {commit}"),
        _ => "the former program".into(),
    };
    let ago = |at: u64| match now().saturating_sub(at) {
        0..60 => "less than a minute ago".into(),
        seconds => format!("{} ago", crate::report::countdown(seconds)),
    };
    let since = |key: &str| {
        let at = record[key].as_u64().filter(|&at| at > 0);
        ago(at.or_else(|| record["since"].as_u64()).unwrap_or_default())
    };
    let stage = record["stage"].as_str();
    let mut out = match stage {
        Some("ready") => {
            format!(
                "Commit {commit} is ready. The loop still runs {former}, and the shift changes once its calls have ended."
            )
        }
        Some("shift" | "loop_ready") => format!(
            "The shift began running commit {commit} {}. The loop still runs {former}.",
            since("shift_since")
        ),
        Some("loop" | "kept") => format!(
            "The shift began running commit {commit} {}. The loop joined it {}.",
            since("shift_since"),
            since("loop_since")
        ),
        Some("back") => format!(
            "Spool went back from commit {commit} to {former} {}.",
            since("since")
        ),
        _ if !commit.is_empty() => format!("Spool runs commit {commit}. The build was the same."),
        _ => "Spool found no new program to run.".into(),
    };
    if let Some(why) = record["why"].as_str() {
        out += &format!("\nReason: {why}.");
    }
    if let Some(trouble) = record["trouble"].as_str() {
        out += &format!(
            "\nThe last look for a newer commit failed: {trouble}. Spool looks again within ten minutes."
        );
    }
    let hour = |key: &str| {
        let count = |name| record[key][name].as_u64().unwrap_or_default();
        let (landed, calls, failed) = (count("landed"), count("calls"), count("failed"));
        format!(
            "{} landed, {} ended and {} failed.",
            crate::trace::many(landed, "change"),
            crate::trace::many(calls, "call"),
            crate::trace::many(failed, "call")
        )
    };
    if matches!(
        stage,
        Some("ready" | "shift" | "loop_ready" | "loop" | "kept" | "back")
    ) {
        out += &format!("\nHour before: {}", hour("before"));
        if record["measured"] == true || matches!(stage, Some("loop_ready" | "loop" | "kept")) {
            out += &format!("\nHour after: {}", hour("after"));
        } else {
            out += "\nHour after: Not measured yet.";
        }
    }
    // The first lines are about the last time, as long as the former one still runs.
    let mut earlier = record["returns"].as_array().map_or(&[][..], Vec::as_slice);
    if let [rest @ .., last] = earlier
        && stage == Some("back")
        && last["at"] == record["since"]
    {
        earlier = rest;
    }
    if !earlier.is_empty() {
        out += "\n\nEarlier versions that Spool went back from:";
    }
    for row in earlier.iter().rev() {
        let rule = match row["rule"].as_str() {
            Some(LANDINGS) => "Fewer landings",
            Some(CALLS) => "More failed calls",
            _ => "Unexpected end",
        };
        out += &format!(
            "\nCommit {}, {}. {rule}: {}.",
            row["commit"].as_str().unwrap_or_default(),
            ago(row["at"].as_u64().unwrap_or_default()),
            row["why"].as_str().unwrap_or_default()
        );
    }
    format!(
        "{}\n\n{}",
        crate::show::wrap(&out).trim_end(),
        crate::show::text(&rest)
    )
}

/// The build that runs beside the loop, and its commit.
#[derive(Default)]
pub(super) struct Watch(Option<(String, JoinHandle<Result<Option<PathBuf>>>)>);

impl Watch {
    pub(super) fn busy(&self) -> bool {
        self.0.is_some()
    }
}

pub(super) fn step(p: &Round, watch: &mut Watch) -> Result<()> {
    let state = p.q.state;
    let name = p.dir.file_name().unwrap_or_default().to_string_lossy();
    let (Some(switch), Some(ship)) = (&p.program.newest, &p.program.ship) else {
        let record = load(state);
        // Somebody took it out of the program of this loop.
        if record.id == name && !matches!(record.stage, Stage::Rest | Stage::Back) {
            change(state, |record| {
                record.why = None;
                record.turn(Stage::Back);
            })?;
        }
        return Ok(());
    };
    look(p.pool, state)?;
    let every = switch.every_hours * HOUR;
    // Move the last look back so at most SOON seconds remain.
    let soon = |every: u64| now().saturating_sub(every.saturating_sub(SOON));
    if let Some((commit, run)) = watch.0.take_if(|(_, run)| run.is_finished()) {
        let built = run.join().unwrap_or_else(|_| Err(anyhow!("it broke off")));
        let (own, before) = (own()?, Hour::now(p.pool, state)?);
        return change(state, |record| {
            record.id = name.into();
            record.looked = if built.is_err() { soon(every) } else { now() };
            record.built(built, commit, own, before);
        });
    }
    let record = load(state);
    let open = matches!(record.stage, Stage::Rest | Stage::Kept | Stage::Back);
    // Something else spoiled its last hour, and that can go on for long. A newer commit can
    // be the one that repairs it.
    let stuck = matches!(record.stage, Stage::Shift | Stage::Loop) && record.not_before > 0;
    let every = if stuck { SOON } else { every };
    // On Windows no shift makes a pause.
    let off = cfg!(windows) || upkeep::off();
    if watch.0.is_some() || !(open || stuck) || off || !store::went_by(record.looked, every, now())
    {
        return Ok(());
    }
    // The shift still ends its calls in the version that Spool went back from. It goes back
    // itself before there is another one.
    let left = || crate::again::at_work(state)?.canonicalize().ok();
    if record.stage == Stage::Back && left().is_some_and(|works| works == record.to) {
        return Ok(());
    }
    // Whatever goes wrong now is tried again soon.
    let mut looked = soon(every);
    change(state, |record| record.looked = looked)?;
    let find = || {
        let own = own()?;
        let runs = if stuck || own == record.to {
            &*record.commit
        } else {
            ""
        };
        let hub = Hub::new(ship, &p.tree, &p.dir);
        hub.fetch_target()?;
        let new = |commit: &str| commit != runs && !record.bad.contains(commit);
        let Some(commit) = hub.green(new)? else {
            return Ok(None);
        };
        if !runs.is_empty() {
            let compare = ["diff", "--quiet", runs, &commit, "--"];
            let compare = p.tree.git(&[&compare[..], &PARTS].concat(), &[])?;
            if compare.success {
                looked = now();
                return Ok(None);
            }
        }
        let work = Work {
            copy: hub.copy(&commit, FOLDER)?,
            log: p.dir.join("newest.log"),
            switch: switch.clone(),
            to: folder(state).join(format!("spool-{}", &commit[..8])),
            own,
            pool: serde_json::to_value(p.pool)?,
            state: state.to_owned(),
            id: name.into(),
        };
        // It counts once this is built.
        looked = record.looked;
        Ok(Some((commit, work)))
    };
    let found = find();
    change(state, |record| {
        let why = |error: &anyhow::Error| super::line(&format!("{error:#}"), 400);
        (record.looked, record.trouble) = (looked, found.as_ref().err().map(why));
    })?;
    if let Some((commit, work)) = found? {
        watch.0 = Some((commit, crate::transport::apart(move || work.run())));
    }
    Ok(())
}

impl Record {
    fn built(
        &mut self,
        built: Result<Option<PathBuf>>,
        commit: String,
        own: PathBuf,
        before: Hour,
    ) {
        // Something else spoiled the hours of this one, so the new one takes its place.
        let trial = matches!(self.stage, Stage::Shift | Stage::LoopReady | Stage::Loop);
        match built {
            Ok(Some(to)) => {
                // Whoever still runs an older one follows as well.
                let left = (self.to.clone(), stamp(&self.to));
                self.former.push(left);
                self.former
                    .retain(|(path, time)| *path != own && *time > 0 && stamp(path) == *time);
                self.former.push((own.clone(), stamp(&own)));
                if own == self.to {
                    self.former_commit.clone_from(&self.commit);
                } else if !trial && self.stage != Stage::Back {
                    self.former_commit.clear();
                }
                // The last hour that nothing spoiled still says what is usual.
                self.before = if trial { self.before } else { before };
                (self.commit, self.to) = (commit, to);
                (self.after, self.measured) = (Hour::default(), false);
                (self.shift_since, self.loop_since) = (0, 0);
                self.why = None;
                self.turn(Stage::Ready);
            }
            // It is the program that the loop runs, and the shift goes back to that.
            Ok(None) if trial => self.turn(Stage::Back),
            // It is the program that runs already.
            Ok(None) => (self.commit, self.to) = (commit, own),
            Err(why) => {
                if self.failed == commit {
                    self.bad.insert(commit);
                } else {
                    self.failed = commit;
                }
                self.why = Some(format!("{why:#}"));
            }
        }
    }
}

struct Work {
    switch: Newest,
    /// A clean copy of the commit.
    copy: PathBuf,
    log: PathBuf,
    to: PathBuf,
    own: PathBuf,
    pool: Value,
    state: PathBuf,
    id: String,
}

impl Work {
    /// The new program, or None if it is the one that runs.
    fn run(&self) -> Result<Option<PathBuf>> {
        let turn = cores::take(None);
        let keep: Vec<String> = std::env::vars().map(|(name, _)| name).collect();
        let mut command = transport::command(&self.switch.build, &self.copy, &keep)?;
        command.env("CARGO_BUILD_JOBS", cores::jobs().to_string());
        command.envs(cores::given());
        let built = transport::run_logged(command, BUILD_MS, File::create(&self.log)?)?;
        ensure!(
            built,
            "its build failed: see newest.log beside the progress of the loop"
        );
        drop(turn);
        let made = self.copy.join(&self.switch.program);
        let made = fs::read(&made).context("its build left no program")?;
        if made == fs::read(&self.own)? {
            return Ok(None);
        }
        let folder = folder(&self.state);
        fs::create_dir_all(&folder)?;
        // macOS ends a program whose file changes while it runs, so each has its own.
        let new = self.to.with_extension("new");
        fs::copy(self.copy.join(&self.switch.program), &new)?;
        fs::rename(&new, &self.to)?;
        let trial = folder.join("trial");
        let tried = self.tried(&trial);
        let _ = fs::remove_dir_all(&trial);
        tried?;
        // Besides this one only two are needed: what the loop runs, and what the shift can
        // still be ending its calls in.
        let used = [&self.to, &self.own, &load(&self.state).to];
        let used: Vec<_> = used
            .iter()
            .filter_map(|path| path.canonicalize().ok())
            .collect();
        for file in fs::read_dir(&folder)?.flatten() {
            let old = file.file_name().to_string_lossy().starts_with("spool-");
            let path = file.path();
            if old && !path.canonicalize().is_ok_and(|path| used.contains(&path)) {
                fs::remove_file(path)?;
            }
        }
        Ok(Some(self.to.canonicalize()?))
    }

    /// Try it on a copy of all that Spool wrote down. The two work side by side for a while,
    /// so the former one also has to read what the new one writes.
    fn tried(&self, room: &Path) -> Result<()> {
        if room.exists() {
            fs::remove_dir_all(room)?;
        }
        fs::create_dir_all(room)?;
        copy(&self.state, &room.join(".spool"))?;
        save(&room.join("pool.json"), &self.pool)?;
        let reads = [
            &["doctor"][..],
            &["status"],
            &["queue", "status"],
            &["improve", "status", "--id", &self.id],
            &["inbox"],
            &["activity"],
        ];
        // What the former one cannot do either says nothing about this one.
        let known = |args: &&&[&str]| ask(&self.own, room, args).is_ok();
        let known: Vec<_> = reads.iter().filter(known).collect();
        let read = |program: &Path| known.iter().try_for_each(|args| ask(program, room, args));
        read(&self.to)?;
        let worker = self.pool["resources"].as_object();
        for worker in worker.into_iter().flat_map(|all| all.keys()).take(1) {
            ask(&self.to, room, &["pool", "--off", worker])?;
            ask(&self.to, room, &["pool", "--on", worker])?;
        }
        read(&self.own).context("the former version cannot read what it writes")?;
        // The small example goes through all that a job goes through.
        ask(&self.to, room, &["up", "example"])?;
        let example = room.join("example");
        ask(&self.own, &example, &["activity"])
            .and_then(|()| ask(&self.own, &example, &["status"]))
            .context("the former version cannot read its jobs")
    }
}

fn ask(program: &Path, dir: &Path, args: &[&str]) -> Result<()> {
    let mut command = Command::new(program);
    // Spool looks for updates with each command that a person types. This is none.
    command
        .args(args)
        .current_dir(dir)
        .env("SPOOL_FROM_APP", "1");
    let log = dir.join("said");
    let went = transport::run_logged(command, COMMAND_MS, File::create(&log)?)?;
    let said = fs::read_to_string(&log).unwrap_or_default();
    let last = super::line(said.lines().last().unwrap_or("it left no word"), 200);
    ensure!(went, "`spool {}` failed: {last}", args.join(" "));
    Ok(())
}

/// Only what somebody reads, and no job that is at work.
fn copy(state: &Path, to: &Path) -> Result<()> {
    let file = |from: &Path, to: &Path| -> Result<()> {
        let fits = fs::metadata(from).is_ok_and(|data| data.is_file() && data.len() <= LARGEST);
        if fits {
            fs::create_dir_all(to.parent().context("no folder")?)?;
            fs::copy(from, to)?;
        }
        Ok(())
    };
    let all = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten();
    for from in all(state).filter(|from| from.path().extension().is_none_or(|e| e != "lock")) {
        file(&from.path(), &to.join(from.file_name()))?;
    }
    let mut open_runs = BTreeSet::new();
    for (folder, name) in [("queue/jobs", "receipt.json"), ("improve", "progress.json")] {
        for from in all(&state.join(folder)) {
            let path = from.path().join(name);
            if name == "receipt.json"
                && let Ok(entry) = read::<Entry>(&path)
                && entry.open()
            {
                open_runs.insert(entry.run);
                continue;
            }
            file(&path, &to.join(folder).join(from.file_name()).join(name))?;
        }
    }
    for run in activity::run_dirs(state)? {
        let Some(id) = run.file_name() else { continue };
        if open_runs.contains(id.to_string_lossy().as_ref()) {
            continue;
        }
        let _finished = match File::open(run.join("lock")) {
            Ok(lock) if lock.try_lock_shared().is_ok() => Some(lock),
            Ok(_) => continue,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
        };
        file(
            &run.join("record.json"),
            &to.join("runs").join(id).join("record.json"),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_calls_do_not_count_as_failures() {
        let record = serde_json::from_value(json!({
            "id":"job","input_sha256":"","pool_sha256":"","policy_sha256":"","action":"",
            "status":"ended","units":1,"replies":{},"events":[
                {"at":10,"event":"dispatch","detail":{"workers":["a","b","c"]}},
                {"at":11,"event":"worker_stopped","detail":{"worker":"a","stage":"dropped"}},
                {"at":12,"event":"worker_stopped","detail":{"worker":"b"}}
            ]
        }))
        .unwrap();
        let room = tempfile::tempdir().unwrap();
        let (calls, _) = activity::calls(&record, room.path(), false);
        assert_eq!(
            calls.iter().map(Hour::failed).collect::<Vec<_>>(),
            [false, true, true]
        );
    }

    #[test]
    fn a_trial_that_is_cut_short_leaves_nobody_behind_and_nothing_bad() {
        let room = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            fs::write(room.path().join(name), name).unwrap();
            room.path().join(name)
        };
        let (old, first, second) = (file("old"), file("first"), file("second"));
        let trial = || Record {
            stage: Stage::Shift,
            commit: "a".into(),
            to: first.clone(),
            former: vec![(old.clone(), stamp(&old))],
            former_commit: "o".into(),
            before: Hour {
                landed: 9,
                ..Hour::default()
            },
            ..Record::default()
        };
        let mut record = trial();
        let built = Ok(Some(second.clone()));
        record.built(built, "b".into(), old.clone(), Hour::default());
        assert_eq!(record.stage, Stage::Ready);
        assert_eq!((&*record.former_commit, record.before.landed), ("o", 9));
        // The shift runs the one that was cut short, and the loop the former one. On Windows
        // no shift makes a pause, so there none turns to a new one.
        let next = (!cfg!(windows)).then_some(&*second);
        assert_eq!(record.aim(&first, true), next);
        record.turn(Stage::Shift);
        record.turn(Stage::Back);
        assert_eq!(record.aim(&second, true), Some(&*old));
        // Built again, the newest commit gives the program that the loop runs.
        let mut record = trial();
        record.built(Ok(None), "b".into(), old.clone(), Hour::default());
        assert_eq!(record.aim(&first, true), Some(&*old));
        assert!(record.bad.is_empty() && record.why.is_none());
    }

    #[test]
    fn an_hour_is_worse_only_if_chance_is_no_reason() {
        let hour = |landed, calls, failed| Hour {
            landed,
            calls,
            failed,
            accounts: 3,
        };
        let worse = |now: Hour, before: Hour| now.worse(&before).map_or("".into(), |(_, why)| why);
        let all = "2 changes landed in an hour, and 9 before";
        assert_eq!(worse(hour(2, 30, 0), hour(9, 30, 0)), all);
        assert_eq!(worse(hour(5, 30, 0), hour(9, 30, 0)), "");
        // Few changes come and go by themselves.
        assert_eq!(worse(hour(0, 30, 0), hour(3, 30, 0)), "");
        let broke = "60 % of the calls of an hour broke off, and 10 % before";
        assert_eq!(worse(hour(5, 10, 6), hour(5, 10, 1)), broke);
        assert_eq!(worse(hour(5, 10, 6), hour(5, 10, 4)), "");
        assert_eq!(worse(hour(5, 4, 4), hour(5, 10, 0)), "");
    }

    #[test]
    fn the_record_keeps_the_latest_times_that_it_went_back() {
        let mut record = Record::default();
        for commit in 0..RETURNS + 5 {
            record.commit = commit.to_string();
            record.back(ENDS, "it ended".into());
        }
        let kept: Vec<_> = record.returns.iter().map(|row| &*row.commit).collect();
        assert_eq!((kept.len(), kept[0]), (RETURNS, "5"));
        assert_eq!(kept.last(), Some(&"24"));
    }

    // Windows never changes the program of what runs.
    #[cfg(not(windows))]
    #[test]
    fn only_the_programs_whose_place_it_takes_change_and_the_shift_is_first() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            let path = dir.path().join(name);
            fs::write(&path, name).unwrap();
            path
        };
        let [first, old, new, own] = ["first", "old", "new", "own"].map(file);
        let mut record = Record {
            to: new.clone(),
            former: vec![(first.clone(), stamp(&first)), (old.clone(), stamp(&old))],
            ..Record::default()
        };
        let mut aims = |stage: Stage, program: &Path| {
            record.stage = stage;
            [true, false].map(|shift| record.aim(program, shift).map(Path::to_owned))
        };
        let to = |path: &PathBuf| Some(path.clone());
        assert_eq!(aims(Stage::Rest, &old), [None, None]);
        assert_eq!(aims(Stage::Ready, &old), [to(&new), None]);
        assert_eq!(aims(Stage::Shift, &old), [to(&new), None]);
        assert_eq!(aims(Stage::Loop, &old), [to(&new), to(&new)]);
        assert_eq!(aims(Stage::Kept, &first), [to(&new), to(&new)]);
        assert_eq!(aims(Stage::Kept, &new), [None, None]);
        assert_eq!(aims(Stage::Back, &new), [to(&old), to(&old)]);
        assert_eq!(aims(Stage::Back, &old), [None, None]);
        // Somebody started another build by hand, or put a release in the place of one.
        assert_eq!(aims(Stage::Kept, &own), [None, None]);
        let release = File::options().write(true).open(&first).unwrap();
        release.set_modified(UNIX_EPOCH).unwrap();
        assert_eq!(aims(Stage::Kept, &first), [None, None]);
    }
}
