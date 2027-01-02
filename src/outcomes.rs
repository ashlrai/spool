//! What agents needed for earlier jobs decides which of them gets the next one.
//! Only the engine supplies candidates. A result cannot add a route or authorize
//! a call.
use crate::{
    activity::calls,
    engine::{Engine, SLOW, called, workers},
    models::{
        name,
        pick::{self, Way},
    },
    spec::{Map, Pool, digest, hash},
    store::{Ledger, Record, now},
    trace::long,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    time::SystemTime,
};

// Require a clean sequence of completed attempts. In particular, the initial
// action is not evidence for a substitute writer, and a quota stop is not a
// verifier rejection. Reconstruct each checked snapshot from the saved reply.
pub(crate) fn proof(pool: &Pool, engine: &Engine<'_>, rec: &Record) -> Option<u8> {
    fn take<'a>(events: &mut impl Iterator<Item = &'a Value>, name: &str) -> Option<&'a Value> {
        let e = events.next()?;
        (e["event"] == name).then_some(&e["detail"])
    }
    let initial = pool.actions.get(&rec.action)?;
    let last = rec.events.last()?;
    let attempts = u8::try_from(last["detail"]["step"].as_u64()?).ok()?;
    let verified = rec.status == "verified";
    let ceiling = initial.attempts(engine.mission);
    if attempts == 0
        || attempts > ceiling
        || (!verified && attempts != ceiling)
        || last["event"] != "check"
        || last["detail"]["changed"] != true
        || rec.units > u64::from(engine.mission.budget)
        || rec.replies.len() != usize::from(attempts) * (initial.readers.len() + 1)
        || rec
            .events
            .iter()
            .enumerate()
            .any(|(i, e)| e["seq"] != i || e["run"] != rec.id)
    {
        return None;
    }
    let mut events = rec.events.iter().filter(|e| e["event"] != "probe");
    let plan = take(&mut events, "plan")?;
    let baseline = take(&mut events, "baseline")?;
    if plan["action"] != rec.action
        || plan["live"] != rec.live
        || plan["policy_sha256"] != rec.policy_sha256
        || plan["pool_sha256"] != rec.pool_sha256
        || plan["input_sha256"] != rec.input_sha256
        || baseline["passed"] != false
        || baseline["snapshot_sha256"] != hash(&engine.files).ok()?
    {
        return None;
    }
    for step in 1..=attempts {
        for (role, workers) in [
            ("reader", initial.readers.as_slice()),
            ("writer", std::slice::from_ref(&initial.writer)),
        ] {
            if workers.is_empty() {
                continue;
            }
            let dispatch = take(&mut events, "dispatch")?;
            if helped(dispatch) {
                return None;
            }
            let cost: u64 = workers
                .iter()
                .map(|k| u64::from(pool.resources[k].units))
                .sum();
            if dispatch["role"] != role
                || dispatch["step"] != step
                || dispatch["workers"] != json!(workers)
                || dispatch["units"] != cost
            {
                return None;
            }
            for worker in workers {
                let event = take(&mut events, "reply")?;
                let reply = rec.replies.get(&format!("{step}-{role}-{worker}"))?;
                if event["role"] != role
                    || event["step"] != step
                    || event["worker"] != *worker
                    || event["reply_sha256"] != hash(reply).ok()?
                    || (role == "reader" && !reply.edits.is_empty())
                {
                    return None;
                }
            }
            let joined = take(&mut events, "joined")?;
            if joined["role"] != role || joined["step"] != step {
                return None;
            }
        }
        let edits = &rec
            .replies
            .get(&format!("{step}-writer-{}", initial.writer))?
            .edits;
        if edits.is_empty() || edits.keys().any(|k| !engine.mission.writable.contains(k)) {
            return None;
        }
        let files = crate::spec::with_edits(&engine.files, edits);
        let check = take(&mut events, "check")?;
        let passed = verified && step == attempts;
        let sha = hash(&files).ok()?;
        if check["step"] != step
            || check["changed"] != (files != engine.files)
            || check["passed"] != passed
            || check["snapshot_sha256"] != sha
            || (passed && rec.candidate_sha256.as_ref() != Some(&sha))
        {
            return None;
        }
    }
    (events.next().is_none() && rec.units == u64::from(attempts) * initial.units(pool))
        .then_some(attempts)
}

/// An operator's note or comment helped this agent. Its result says nothing
/// about how the route does with the frozen mission alone.
fn helped(dispatch: &Value) -> bool {
    !dispatch["notes"].is_null() || !dispatch["earlier_patch"].is_null()
}

/// Beside the jobs, with a line for each agent that a job asked. A run takes a
/// hundred times as much room and is kept as well, so nothing cuts this file.
const FILE: &str = "queue/results.jsonl";
/// The most a start reads of it.
const MOST: u64 = 8 * 1024 * 1024;
/// Older results say little about how an agent does now. Leaving them out also
/// gives one that kept failing another chance without anybody asking.
const WEEKS: u64 = 14 * 86_400;
const LATEST: usize = 200;
/// So many of them say how an agent does now. It can get worse from one day to the next, and
/// a hundred good results from before would hide that for as many jobs.
const LATELY: usize = 40;
/// A few failures can be bad luck, and whoever goes last gets few jobs to show
/// it. An agent that failed counts as untried until it had this many.
const ENOUGH: u64 = 5;
/// One job in so many tries something that is not known well yet.
const LOT: u64 = 20;
/// What had this many jobs is known, and no job is for trying it any more.
const TRIED: u64 = 20;
/// A call ends that takes so many times as long as a good job of its worker usually
/// does, but never before so many milliseconds. A worker stops itself after nine
/// tenths of that, so that it can still say how it went.
const FAR: u64 = 5;
const SHORTEST: u64 = 10 * 60 * 1000;

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Line {
    Try(Try),
    /// The change of this job passed its check and was still no good.
    Lost {
        lost: String,
    },
}

/// What one agent needed for one job.
#[derive(Serialize, Deserialize)]
pub(crate) struct Try {
    job: String,
    family: String,
    way: String,
    at: u64,
    pub(crate) ms: u64,
    passed: bool,
    /// When its last call was over. `at` is after the check, which can take longer than the
    /// agent did and takes nothing of a plan. An older Spool did not write it down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended: Option<u64>,
    /// At API prices, whoever pays. Missing where a call of it has no price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) micro_usd: Option<u64>,
}

impl Try {
    /// When its agent was done, and for how many milliseconds it had worked.
    pub(crate) fn worked(&self) -> (u64, u64) {
        (self.ended.unwrap_or(self.at), self.ms)
    }

    /// When its week began.
    fn week(&self) -> u64 {
        const WEEK: u64 = 7 * 86_400;
        self.at / WEEK * WEEK
    }
}

/// Whom each action asks, by worker, model and effort. What is known about them
/// outlives a change of the pool file, and ends when one gets another model.
pub(crate) fn ways(pool: &Pool, ledger: &Ledger) -> Map<String> {
    let fleet = name::fleet(pool, ledger);
    let actions = pool.actions.iter();
    let ways = actions.map(|(id, action)| {
        let names = workers(action).map(|id| name::way(id, &fleet[id]));
        (id.clone(), names.collect::<Vec<_>>().join(", "))
    });
    ways.collect()
}

/// What each action needed that had its turn before the first check: the time of
/// all its calls in this job, whether the job ended well with its change, and when
/// the last of these calls was over. Who was asked only later had the help of that
/// check, and a job with a note or an earlier change that of the operator, so neither
/// counts. A quota pause, a missing sign-in, a question, a declined call and one whose end
/// is unknown say nothing about an agent.
fn needed(rec: &Record) -> Vec<(&str, u64, bool, Option<u64>)> {
    let mut found: Vec<(&str, u64, bool, Option<u64>)> = vec![];
    let (mut step, mut action) = (None, rec.action.as_str());
    let (mut calls, mut checked) = (false, false);
    for e in &rec.events {
        let d = &e["detail"];
        match e["event"].as_str().unwrap_or("") {
            "handoff" => (step, action) = (d["step"].as_u64(), d["action"].as_str().unwrap_or("")),
            "dispatch" if helped(d) => return vec![],
            // Its first agent left the pool, so the record names another one.
            "pool_changed" if !d["original_action"].is_null() => return vec![],
            "dispatch" => {
                if let Some(own) = d["action"].as_str() {
                    (step, action) = (d["step"].as_u64(), own);
                } else if d["step"].as_u64() != step {
                    (step, action) = (d["step"].as_u64(), &rec.action);
                }
                calls = true;
            }
            "quota_paused" | "dispatch_declined" | "unknown" | "asked" => calls = false,
            "worker_stopped" if crate::credit::unasked(d["stage"].as_str()) => calls = false,
            "joined" if std::mem::take(&mut calls) => {
                let (ms, at) = (d["elapsed_ms"].as_u64().unwrap_or(0), e["at"].as_u64());
                match found.iter_mut().find(|(id, ..)| *id == action) {
                    Some((_, all, _, ended)) => (*all, *ended) = (all.saturating_add(ms), at),
                    None if !checked => found.push((action, ms, false, at)),
                    None => {}
                }
            }
            "check" => {
                checked = true;
                for (id, _, passed, _) in &mut found {
                    *passed = *id == action && d["passed"] == true;
                }
            }
            _ => {}
        }
    }
    found
}

/// One write, so that the lines of two processes never mix.
fn add(state: &Path, lines: &[Line]) -> Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let mut text = String::new();
    for line in lines {
        text += &serde_json::to_string(line)?;
        text.push('\n');
    }
    let mut file = File::options()
        .read(true)
        .create(true)
        .append(true)
        .open(state.join(FILE))?;
    if file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        let read = file.read(&mut last)?;
        crate::io_counts::read(read);
        if read == 1 && last[0] != b'\n' {
            text.insert(0, '\n');
        }
    }
    file.write_all(text.as_bytes())?;
    crate::io_counts::written(text.len());
    Ok(())
}

/// Remember how a finished job went.
pub(crate) fn keep(engine: &Engine<'_>, job: &str, rec: &Record) -> Result<()> {
    let (asked, _) = calls(rec, &engine.state.join("runs").join(&rec.id), false);
    let found = needed(rec).into_iter();
    let tries = found.filter_map(|(action, ms, passed, ended)| {
        let action = engine.pool.actions.get(action)?;
        let own = asked
            .iter()
            .filter(|call| workers(action).any(|id| *id == call.worker));
        // What was picked for a call counts for just that, whatever the tool says it did, or
        // somebody would try it for ever. Without a pick it counts for what really answered.
        // Some tools do not say which one. Then its effort is a part of its name all the same.
        let names = workers(action).map(|id| {
            let calls = rec.events.iter().rev().map(|e| &e["detail"]);
            let to = |d: &&Value| {
                let to = d["workers"].as_array();
                to.is_some_and(|to| to.contains(&json!(id)))
            };
            let picked = calls.clone().find(to).map(|d| &d["picked"][id]);
            let mut own = calls.filter(|d| d["worker"] == **id);
            let any = |d: &&Value| !d["effort"].is_null() || !d["fast"].is_null();
            let call = picked
                .filter(|picked| !picked.is_null())
                .or_else(|| own.clone().find(|d| !d["model"].is_null()))
                .or_else(|| own.find(any));
            name::way(id, call.unwrap_or(&Value::Null))
        });
        Some(Line::Try(Try {
            job: job.into(),
            family: engine.mission.family.clone(),
            way: names.collect::<Vec<_>>().join(", "),
            at: now(),
            ms,
            passed,
            ended,
            micro_usd: own
                .map(|call| call.bill.micro_usd.or(call.refused.then_some(0)))
                .reduce(|sum, more| Some(sum? + more?))
                .flatten(),
        }))
    });
    add(engine.state, &tries.collect::<Vec<_>>())
}

/// The change of this job passed its check and was still no good.
pub(crate) fn lost(state: &Path, job: &str) -> Result<()> {
    add(state, &[Line::Lost { lost: job.into() }])
}

/// The latest results of each kind of job and way. Only new lines are read again.
#[derive(Default)]
pub(crate) struct History {
    tries: BTreeMap<(String, String), Vec<Try>>,
    /// How many were tried in each week and how many passed. `tries` has only the latest,
    /// and a week that is over keeps its numbers. A line takes no room here.
    weeks: BTreeMap<(String, String), BTreeMap<u64, (u64, u64)>>,
    /// In which week each of these jobs is, and whether it passed, for a line that comes later
    /// and says that it did not.
    counted: BTreeMap<(String, String), HashMap<String, (u64, bool)>>,
    /// A long file is not read from its beginning, so of this week some may be missing.
    cut: Option<u64>,
    read: u64,
    file: Option<HistoryFile>,
}

#[derive(PartialEq, Eq)]
struct HistoryFile {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl HistoryFile {
    fn new(meta: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino()),
        }
    }

    fn replaced(&self, old: &Self) -> bool {
        #[cfg(unix)]
        if self.identity != old.identity {
            return true;
        }
        self.len < old.len || self.len == old.len && self.modified != old.modified
    }
}

/// What one way lately did of one kind: how many jobs, how many of them went well,
/// and the time of all of them.
#[derive(Clone, Copy, Default, Serialize)]
struct Sum {
    jobs: u64,
    #[serde(rename = "succeeded")]
    passed: u64,
    ms: u64,
}

impl Sum {
    /// Milliseconds for each good result. Everybody starts with one average result, so
    /// that one lucky or unlucky try decides nothing. A failed try costs one more,
    /// because somebody has to do the job again. Giving up at once is not quick.
    fn cost(self, average: u64) -> u64 {
        (average * (1 + self.jobs - self.passed) + self.ms) / (1 + self.passed)
    }

    /// For a person: how many jobs went well, and the usual time.
    fn told(self) -> (String, String) {
        let usual = self.ms.checked_div(self.jobs).unwrap_or(0);
        (format!("{} of {}", self.passed, self.jobs), long(usual))
    }

    fn known(self) -> bool {
        self.jobs >= ENOUGH && self.passed > 0
    }

    /// Whether most of its jobs went wrong.
    fn fails(self) -> bool {
        2 * self.passed < self.jobs
    }
}

pub(crate) struct Costs {
    /// Milliseconds an action needs for each good result, its failures included.
    /// One that is untried counts as quick as the best, so that it gets a chance. Until
    /// anybody had a good result it counts as nothing, so that it goes first.
    pub(crate) ms: Map<u64>,
    sums: Map<Sum>,
    pub(crate) evidence: Value,
}

impl Costs {
    /// Whether nobody lately had a good result of this kind.
    pub(crate) fn unproven(&self) -> bool {
        self.sums.values().all(|sum| sum.passed == 0)
    }

    /// Whether an action lately had a good result of this kind.
    pub(crate) fn delivers(&self, action: &str) -> bool {
        self.sums.get(action).is_some_and(|sum| sum.passed > 0)
    }

    /// Whether at least half of its results of this kind were good lately. One without
    /// any gets the chance.
    pub(crate) fn mostly_good(&self, action: &str) -> bool {
        let sum = self.sums.get(action);
        sum.is_none_or(|sum| 2 * sum.passed >= sum.jobs)
    }

    pub(crate) fn told(&self, action: &str) -> (String, String) {
        self.sums.get(action).copied().unwrap_or_default().told()
    }
}

/// A job that is free to try something new, by a lot from its ID alone.
fn drawn(job: &str) -> bool {
    u64::from_str_radix(&digest(job.as_bytes())[..8], 16).is_ok_and(|n| n % LOT == 0)
}

impl History {
    /// As if each action had done so many jobs well that took this long.
    pub(crate) fn passed<'a>(
        ways: &Map<String>,
        family: &str,
        at: u64,
        actions: impl IntoIterator<Item = (&'a str, u64, u8)>,
    ) -> Self {
        let mut history = Self::default();
        for (action, ms, count) in actions {
            for n in 0..count {
                history.take(Line::Try(Try {
                    job: format!("{action}-{n}"),
                    family: family.into(),
                    way: ways[action].clone(),
                    at,
                    ms,
                    passed: true,
                    ended: None,
                    micro_usd: None,
                }));
            }
        }
        history
    }

    fn take(&mut self, line: Line) {
        match line {
            // More is a damaged number.
            Line::Try(t) if t.ms > WEEKS * 1000 => {}
            Line::Try(t) => {
                let key = (t.family.clone(), t.way.clone());
                let weeks = self.weeks.entry(key.clone()).or_default();
                let counted = self.counted.entry(key.clone()).or_default();
                let tries = self.tries.entry(key).or_default();
                // A crash can have a job counted twice.
                let old = counted.insert(t.job.clone(), (t.week(), t.passed));
                if let Some((week, passed)) = old {
                    tries.retain(|old| old.job != t.job);
                    if let Some(sum) = weeks.get_mut(&week) {
                        *sum = (sum.0 - 1, sum.1 - u64::from(passed));
                    }
                }
                let sum = weeks.entry(t.week()).or_default();
                *sum = (sum.0 + 1, sum.1 + u64::from(t.passed));
                if tries.len() == LATEST {
                    tries.remove(0);
                }
                tries.push(t);
            }
            Line::Lost { lost } => {
                for (key, counted) in &mut self.counted {
                    let Some((week, passed @ true)) = counted.get_mut(&lost) else {
                        continue;
                    };
                    *passed = false;
                    let weeks = self.weeks.get_mut(key);
                    if let Some(sum) = weeks.and_then(|weeks| weeks.get_mut(week)) {
                        sum.1 -= 1;
                    }
                    let tries = self.tries.get_mut(key).into_iter().flatten();
                    for t in tries.filter(|t| t.job == lost) {
                        t.passed = false;
                    }
                }
            }
        }
    }

    pub(crate) fn refresh(&mut self, state: &Path) -> Result<()> {
        let mut file = match File::open(state.join(FILE)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                *self = Self::default();
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        let stamp = HistoryFile::new(&file.metadata()?);
        if self.file.as_ref() == Some(&stamp) {
            return Ok(());
        }
        if self.file.as_ref().is_some_and(|old| stamp.replaced(old)) {
            *self = Self::default();
        }
        let from = self.read.max(stamp.len.saturating_sub(MOST));
        let mut cut = from > self.read;
        file.seek(SeekFrom::Start(from))?;
        let mut raw = vec![];
        file.take(stamp.len - from).read_to_end(&mut raw)?;
        crate::io_counts::read(raw.len());
        self.file = Some(stamp);
        let whole = raw.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
        self.read = from + whole as u64;
        // A damaged line costs only what it said.
        for line in raw[..whole].split(|b| *b == b'\n') {
            if let Ok(line) = serde_json::from_slice(line) {
                if let Line::Try(t) = &line
                    && std::mem::take(&mut cut)
                {
                    self.cut = Some(t.week());
                }
                self.take(line);
            }
        }
        Ok(())
    }

    /// Timeout of a worker from its own recent jobs, or those in the same family.
    pub(crate) fn limits(&self, pool: &Pool, family: &str) -> Map<u64> {
        let at = now();
        let first = |family: &str| family.split('-').next().map(str::to_owned);
        let usual = |id: &str, same: &dyn Fn(&str) -> bool| {
            let all = self.tries.iter().filter(|((kind, way), _)| {
                // The time of a team is that of all its workers.
                same(kind) && way.split(' ').next() == Some(id) && !way.contains(", ")
            });
            let good = all.flat_map(|(_, tries)| tries).filter(|t| t.passed);
            let recent = good.filter(|t| t.at.saturating_add(WEEKS) > at);
            let (jobs, ms) = recent.fold((0, 0), |(jobs, ms), t| (jobs + 1, ms + t.ms));
            (jobs >= ENOUGH).then(|| ms / jobs)
        };
        let limit = |id: &String| {
            let own = usual(id, &|kind| kind == family);
            let ms = own.or_else(|| usual(id, &|kind| first(kind) == first(family)))?;
            Some((id.clone(), (FAR * ms).max(SHORTEST)))
        };
        pool.resources.keys().filter_map(limit).collect()
    }

    fn recent(&self, family: &str, way: &str, at: u64) -> Sum {
        let tries = self.tries.get(&(family.into(), way.into()));
        let recent = tries.into_iter().flatten().rev();
        let recent = recent.filter(|t| t.at.saturating_add(WEEKS) > at);
        let (mut sum, mut lately) = (Sum::default(), Sum::default());
        for t in recent.take(LATELY) {
            sum.jobs += 1;
            sum.passed += u64::from(t.passed);
            sum.ms += t.ms;
            if sum.jobs >= ENOUGH && 6 * sum.passed >= 5 * sum.jobs {
                lately = sum;
            }
        }
        // Whoever failed most of the time and then did well for a while got better. It gets
        // few jobs until this counts, so what was before that is left out.
        let better = lately.jobs > 0 && sum.fails();
        if better { lately } else { sum }
    }

    /// The recent jobs that only these workers did, and since when none is missing.
    pub(crate) fn of(&self, ids: &[&str], at: u64) -> (Vec<&Try>, u64) {
        let own = |way: &str| {
            let mut each = way.split(", ").map(|one| one.split(' ').next());
            each.all(|id| id.is_some_and(|id| ids.contains(&id)))
        };
        let tries = self.tries.iter().filter(|((_, way), _)| own(way));
        let tries: Vec<_> = tries.map(|(_, tries)| tries).collect();
        let full = tries.iter().filter(|tries| tries.len() == LATEST);
        let full = full.map(|tries| tries[0].at).max().unwrap_or(0);
        let since = full.max(at.saturating_sub(WEEKS));
        let recent = tries.into_iter().flatten().filter(|t| t.at > since);
        (recent.collect(), since)
    }

    /// How long this way usually takes for such a job. None without a recent one.
    pub(crate) fn usual(&self, family: &str, way: &str, at: u64) -> Option<u64> {
        let sum = self.recent(family, way, at);
        sum.ms.checked_div(sum.jobs)
    }

    /// None until some action lately did a job of this kind.
    pub(crate) fn costs(&self, ways: &Map<String>, family: &str, at: u64) -> Option<Costs> {
        let sums = ways
            .iter()
            .map(|(id, way)| (id.clone(), self.recent(family, way, at)));
        let sums: Map<_> = sums.filter(|(_, sum)| sum.jobs > 0).collect();
        if sums.is_empty() {
            return None;
        }
        let total_ms: u64 = sums.values().map(|sum| sum.ms).sum();
        let total_passed: u64 = sums.values().map(|sum| sum.passed).sum();
        // A few failures can be bad luck, but only where somebody else did better.
        let average = total_ms.checked_div(total_passed);
        let settled = |sum: &Sum| average.is_none() || sum.passed == sum.jobs || sum.jobs >= ENOUGH;
        let known = sums.iter().filter(|(_, sum)| settled(sum));
        let mut costs: Map<_> = known
            .map(|(id, sum)| (id.clone(), sum.cost(average.unwrap_or(total_ms + 1))))
            .collect();
        let best = average.map_or(Some(0), |_| costs.values().min().copied())?;
        for id in ways.keys() {
            costs.entry(id.clone()).or_insert(best);
        }
        Some(Costs {
            ms: costs,
            evidence: json!({"average_ms":average,"actions":sums}),
            sums,
        })
    }

    /// What a good result of this kind lately took, with all that was tried for it.
    fn average(&self, family: &str, at: u64) -> Option<u64> {
        let kind = self.tries.keys().filter(|(kind, _)| kind == family);
        let all = kind.map(|(_, way)| self.recent(family, way, at));
        let (ms, passed) = all.fold((0, 0), |(ms, n), sum| (ms + sum.ms, n + sum.passed));
        ms.checked_div(passed)
    }

    /// The pool in which each worker that leaves it open works as it did this kind of
    /// job best. It works as the pool says until something else is known to be better.
    ///
    /// For an `ordinary` job, one whose plan runs out early does with less. A judge and
    /// what came back get the best that is known.
    pub(crate) fn picked<'a>(
        &self,
        pool: &'a Pool,
        open: &[Way],
        ledger: &Ledger,
        family: &str,
        (at, ordinary): (u64, bool),
    ) -> Cow<'a, Pool> {
        let mut picked = Cow::Borrowed(pool);
        let average = self.average(family, at);
        for (id, row) in &name::fleet(pool, ledger) {
            let now = name::way(id, row);
            let Some(average) = average else {
                // Nobody did such a job well. What failed gives way to what failed less.
                let failed = |name: &str| self.recent(family, name, at).jobs;
                let near = open
                    .iter()
                    .filter(|way| way.worker == id && way.near(row, open));
                let least = near.min_by_key(|way| (failed(&way.id()), way.eases(row)));
                if let Some(way) = least.filter(|way| failed(&way.id()) < failed(&now)) {
                    way.take(picked.to_mut());
                }
                continue;
            };
            let new = !self.recent(family, &now, at).known();
            let offered = |name: &str| open.iter().find(|way| way.id() == name);
            let own = self.tries.keys().filter(|(kind, name)| {
                // One whose tool has a new model by itself goes on with the last one. If
                // that is gone, others that were worse do not take its place.
                let usable = new || *name == now || offered(name).is_some();
                kind == family && name.split(' ').next() == Some(id) && usable
            });
            let sums = own.map(|(_, name)| (self.recent(family, name, at), name));
            let known = sums.filter(|(sum, _)| sum.known());
            let best = known.min_by_key(|(sum, _)| sum.cost(average));
            let mut best = best.map_or(&now, |(_, name)| name);
            if ordinary && ledger.early.contains(&pool.resources[id].group) {
                let usable = |name: &str| name == now || offered(name).is_some();
                best = self.cheaper(family, best, usable, at).unwrap_or(best);
            }
            if let Some(way) = offered(best).filter(|_| *best != now) {
                way.take(picked.to_mut());
            }
        }
        picked
    }

    /// The way of the same worker that costs least of those that do such jobs well as
    /// often as `than`. None while too little is known.
    fn cheaper(
        &self,
        family: &str,
        than: &str,
        usable: impl Fn(&str) -> bool,
        at: u64,
    ) -> Option<&String> {
        let worker = |name: &str| name.split(' ').next().map(str::to_owned);
        let (usual, price) = (self.recent(family, than, at), self.price(family, than, at)?);
        let own = self
            .tries
            .keys()
            .filter(|(kind, name)| kind == family && worker(name) == worker(than) && usable(name));
        let priced = own.filter_map(|(_, name)| Some((self.price(family, name, at)?, name)));
        let good = priced.filter(|(other, name)| {
            let sum = self.recent(family, name, at);
            *other < price && sum.passed * usual.jobs >= usual.passed * sum.jobs
        });
        Some(good.min()?.1)
    }

    /// What one such job lately took of the plan, at API prices. That is not what anybody
    /// paid, but a plan counts a dear model about as much faster.
    fn price(&self, family: &str, way: &str, at: u64) -> Option<u64> {
        let tries = self.tries.get(&(family.into(), way.into()))?;
        let recent = tries.iter().filter(|t| t.at.saturating_add(WEEKS) > at);
        let prices: Vec<_> = recent.filter_map(|t| t.micro_usd).collect();
        let sum = self.recent(family, way, at);
        (sum.known() && prices.len() as u64 >= ENOUGH)
            .then(|| prices.iter().sum::<u64>() / prices.len() as u64)
    }

    /// Something new for one job in a few, from who has room and needs no more money: the
    /// action, the pool in which its worker does it that way, and why.
    pub(crate) fn untried(
        &self,
        engine: &Engine,
        open: &[Way],
        busy: &Map<String>,
        ledger: &Ledger,
        job: &str,
        at: u64,
    ) -> Option<(String, Pool, String)> {
        let (pool, family) = (engine.pool, engine.mission.family.as_str());
        let average = self.average(family, at).filter(|_| drawn(job))?;
        let ways = ways(pool, ledger);
        let known = ways.values().map(|name| self.recent(family, name, at));
        let known = known.filter(|sum| sum.known());
        let best = known.map(|sum| sum.cost(average)).min()?;
        let fleet = name::fleet(pool, ledger);
        let free = pool.actions.iter().filter(|(id, action)| {
            action.readers.is_empty() && !busy.contains_key(*id) && engine.plan(action)
        });
        let free: Vec<_> = free.collect();
        // Half of these jobs go to one that goes last because it failed. Only with a job it can
        // show that it got better.
        let last = free.iter().filter(|(id, _)| {
            let sum = self.recent(family, &ways[*id], at);
            sum.jobs >= ENOUGH && sum.fails() && sum.cost(average) > best * SLOW
        });
        let turn = |id: &str| digest(format!("{job} again {id}").as_bytes());
        let last = last.map(|(id, _)| *id).max_by_key(|id| turn(id));
        let new = free.into_iter().flat_map(|(id, action)| {
            let own = open.iter().filter(|way| *way.worker == action.writer);
            let near = own.filter(|way| way.near(&fleet[way.worker], open));
            near.map(move |way| (self.recent(family, &way.id(), at), id, way))
        });
        let new = new.filter(|(sum, ..)| {
            sum.jobs < ENOUGH || sum.jobs < TRIED && sum.cost(average) <= best * SLOW
        });
        // Finish one before the next. Between equals the job decides, so that one whose
        // results never count does not take the turn of the others.
        let new = new.max_by_key(|(sum, _, way)| {
            let turn = digest(format!("{job} {}", way.id()).as_bytes());
            (sum.jobs, turn)
        });
        if let Some(id) = last.filter(|id| new.is_none() || turn(id).as_str() < "8") {
            let why = format!(
                "{} gets another try, like one such job in {LOT}. So far {} went well.",
                called(pool, id, ledger),
                self.recent(family, &ways[id], at).told().0
            );
            return Some((id.clone(), pool.clone(), why));
        }
        let (sum, action, way) = new?;
        let mut tried = pool.clone();
        way.take(&mut tried);
        let so_far = match sum.jobs {
            0 => "This is its first.".into(),
            _ => format!("So far {} went well.", sum.told().0),
        };
        let why = format!(
            "{} gets a try, like one such job in {LOT}. {so_far}",
            called(&tried, action, ledger)
        );
        Some((action.clone(), tried, why))
    }

    /// How the agents lately did each kind of job alone, a row for each model and effort
    /// they did it with: the one they go on with, those they try and those they left.
    pub(crate) fn work(&self, pool: &Pool, ledger: &Ledger, at: u64) -> Vec<Value> {
        let open = pick::open(pool, ledger, at);
        let kinds: BTreeSet<_> = self.tries.keys().map(|(kind, _)| kind).collect();
        let mut rows = vec![];
        for kind in kinds {
            let fleet = name::fleet(&self.picked(pool, &open, ledger, kind, (at, false)), ledger);
            // Two that did a job together say nothing about one of them.
            let alone = |(of, way): &&(String, String)| of == kind && !way.contains(", ");
            for (_, way) in self.tries.keys().filter(alone) {
                let sum = self.recent(kind, way, at);
                let (worker, with) = name::told(way);
                let (Some(now), Some(usual_ms)) = (fleet.get(worker), sum.ms.checked_div(sum.jobs))
                else {
                    continue;
                };
                let state = match name::way(worker, now) == *way {
                    true => "used",
                    false if sum.jobs < TRIED && open.iter().any(|new| new.id() == *way) => "tried",
                    false => "left",
                };
                rows.push(json!({
                    "kind":kind, "worker":worker, "model":with, "state":state,
                    "jobs":sum.jobs, "succeeded":sum.passed, "usual_ms":usual_ms,
                }));
            }
        }
        rows
    }

    /// For each week, worker and kind of job: how many passed and how many were tried.
    /// A week without jobs is left out. This changes no choice.
    pub(crate) fn weeks(&self) -> Vec<Value> {
        let mut sums: BTreeMap<(u64, &str, &str), (u64, u64)> = BTreeMap::new();
        for ((kind, way), weeks) in &self.weeks {
            // Two that did a job together say nothing about one of them.
            if way.contains(", ") {
                continue;
            }
            let worker = way.split(' ').next().unwrap_or(way);
            let whole = |week| self.cut.is_none_or(|cut| week > cut);
            for (week, (tried, passed)) in weeks {
                if *tried > 0 && whole(*week) {
                    let sum = sums.entry((*week, worker, kind)).or_default();
                    *sum = (sum.0 + tried, sum.1 + passed);
                }
            }
        }
        sums.into_iter()
            .map(|((week, worker, kind), (tried, passed))| {
                json!({
                    "week": week, "worker": worker, "kind": kind,
                    "tried": tried, "passed": passed,
                })
            })
            .collect()
    }

    /// Why somebody does not work as the pool has it, for a person.
    pub(crate) fn took_over(
        &self,
        (pool, picked): (&Pool, &Pool),
        action: &str,
        ledger: &Ledger,
        family: &str,
        at: u64,
    ) -> Option<String> {
        picked.resources[&pool.actions[action].writer]
            .pick
            .as_ref()?;
        let sum = |pool| self.recent(family, &ways(pool, ledger)[action], at);
        let (old, before, now) = (called(pool, action, ledger), sum(pool), sum(picked));
        let price = |pool| self.price(family, &ways(pool, ledger)[action], at);
        let early = ledger
            .early
            .contains(&pool.resources[&pool.actions[action].writer].group);
        if early
            && let (Some(usual), Some(less)) = (price(pool), price(picked))
            && less < usual
            && now.passed * before.jobs >= before.passed * now.jobs
        {
            return Some(format!(
                " Its plan runs out early, so it steps in for {old}: {} such jobs succeeded, at {}% of the price.",
                now.told().0,
                (100 * less / usual).max(1)
            ));
        }
        Some(if before.jobs > 0 && now.passed == 0 {
            format!(" With {old}, {} such jobs succeeded.", before.told().0)
        } else if before.known() {
            let ((good, quick), (less, slow)) = (now.told(), before.told());
            format!(
                " It took over from {old}: {good} such jobs succeeded at about {quick} each, before that {less} at about {slow}."
            )
        } else {
            format!(" {old} is new here and gets one such job in {LOT} until more is known.")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Permissions,
        engine::{Desk, Running},
        models::pick,
        spec::{Mission, digest},
        store::{Ledger, Reservation},
        transport::PYTHON,
    };
    use std::fs;

    const FAMILY: &str = "PRIVATE_FAMILY";
    const GOOD: &str = "PRIVATE_TEAM";
    const BAD: &str = "PRIVATE_SOLO";

    fn fixtures() -> Result<(Pool, Mission)> {
        let worker = |edits: Value| {
            let reply = json!({"brief":"PRIVATE_REPLY", "edits":edits});
            json!({"group":"g","units":1,"context_bytes":8192,
                   "command":[PYTHON,"-I","-S","-c",
                       "import sys; sys.stdin.buffer.read(); sys.stdout.write(sys.argv[1])",
                       reply.to_string()]})
        };
        let pool: Pool = serde_json::from_value(json!({
            "version":1,"default":BAD,
            "groups":{"g":{"slots":1,"billing":"local","limit":100}},
            "resources":{"reader":worker(json!({})), "good":worker(json!({"code":"fixed\n"})),
                         "bad":worker(json!({"code":"PRIVATE_BAD_EDIT\n"}))},
            "actions":{(GOOD):{"readers":["reader"],"writer":"good"},
                       (BAD):{"writer":"bad"},"cold":{"writer":"good"}}
        }))?;
        pool.validate()?;
        let mission: Mission = serde_json::from_value(json!({
            "version":1,"root":".","family":FAMILY,"goal":"PRIVATE_GOAL",
            "files":["code"],"writable":["code"],
            "verify":[PYTHON,"-I","-S","-c",
                "import pathlib,sys; sys.exit(pathlib.Path('code').read_bytes() != b'fixed\\n')"],
            "budget":4,"timeout_ms":3000,"attempts":2
        }))?;
        Ok((pool, mission))
    }

    fn event(kind: &str, at: u64, detail: Value) -> Value {
        json!({"event":kind,"at":at,"detail":detail})
    }

    fn run(action: &str, events: Value) -> Record {
        serde_json::from_value(json!({
            "id":"q-job","input_sha256":"","pool_sha256":"","policy_sha256":"","action":action,
            "status":"running","units":1,"events":events,"candidate_sha256":null,"replies":{}
        }))
        .unwrap()
    }

    /// Its maker refused the model, or the sign-in was over. No agent worked.
    #[test]
    fn a_call_that_nobody_took_is_no_job_of_its_agent() {
        for (stage, counts) in [
            ("no_model", 0),
            ("signed_out", 0),
            ("no_connection", 0),
            ("invalid_json", 1),
        ] {
            let events = json!([
                event("dispatch", 1, json!({"step":1})),
                event("worker_stopped", 1, json!({"worker":"fast","stage":stage})),
                event("joined", 1, json!({"elapsed_ms":40})),
            ]);
            assert_eq!(needed(&run("fast", events)).len(), counts, "{stage}");
        }
    }

    #[test]
    fn a_job_counts_for_whoever_it_asked_before_its_first_check() {
        let dispatch = |step: u8, role: &str| {
            event(
                "dispatch",
                1,
                json!({"step":step,"role":role,"workers":["x"]}),
            )
        };
        let joined = |ms: u64| event("joined", 1, json!({"elapsed_ms":ms}));
        let to = |step: u8, id: &str| event("handoff", 1, json!({"step":step,"action":id}));
        let check = |passed: bool| event("check", 1, json!({"passed":passed}));
        let stopped = || event("worker_stopped", 1, json!({"worker":"x"}));
        let first = [
            event("plan", 1, json!({"action":"a"})),
            dispatch(1, "writer"),
            event("quota_paused", 1, json!({"worker":"x"})),
            joined(1000),
            dispatch(1, "writer"),
            event("asked", 1, json!({"worker":"x"})),
            joined(500),
            dispatch(1, "writer"),
            stopped(),
            joined(7000),
            to(1, "b"),
            // Readers and the writer of a team belong together.
            dispatch(1, "reader"),
            joined(3000),
            dispatch(1, "writer"),
            joined(2000),
            check(false),
        ];
        let needed = |more: &[Value]| -> Vec<(String, u64, bool)> {
            let rec = run("a", json!([&first, more].concat()));
            let found = needed(&rec).into_iter();
            found
                .map(|(id, ms, passed, _)| (id.into(), ms, passed))
                .collect()
        };
        let both = |a: (u64, bool), b: (u64, bool)| {
            vec![("a".to_owned(), a.0, a.1), ("b".to_owned(), b.0, b.1)]
        };
        assert_eq!(needed(&[]), both((7000, false), (5000, false)));
        // The next attempt begins with the first one again, and its change passes.
        let second = [dispatch(2, "writer"), joined(4000), check(true)];
        assert_eq!(needed(&second), both((11_000, true), (5000, false)));
        // One that is asked only after a failed check had help.
        let other = [to(2, "c"), dispatch(2, "writer"), joined(4000), check(true)];
        assert_eq!(needed(&other), both((7000, false), (5000, false)));
        // Back at the first one within the same step, which hands nothing over.
        let back = json!({"step":2,"role":"writer","workers":["x"],"action":"a"});
        let back = [
            to(2, "b"),
            dispatch(2, "writer"),
            event("quota_paused", 1, json!({"worker":"x"})),
            joined(300),
            event("dispatch", 1, back),
            joined(4000),
            check(true),
        ];
        assert_eq!(needed(&back), both((11_000, true), (5000, false)));
        // A note, or a change that was sent back with a comment.
        for help in [json!({"notes":[1]}), json!({"earlier_patch":false})] {
            let help = event("dispatch", 1, help);
            assert_eq!(needed(&[help, joined(4000), check(true)]), []);
        }
    }

    /// Each with its own job, in this order.
    fn history(pool: &Pool, tries: &[(&str, u64, u64, bool)]) -> History {
        let mut history = History::default();
        for (n, (action, at, ms, passed)) in tries.iter().enumerate() {
            history.take(Line::Try(Try {
                job: format!("job-{n}"),
                family: "fix".into(),
                way: ways(pool, &Ledger::default())[*action].clone(),
                at: *at,
                ms: *ms,
                passed: *passed,
                ended: None,
                micro_usd: None,
            }));
        }
        history
    }

    fn costing(pool: &Pool, tries: &[(&str, u64, u64, bool)], at: u64) -> Option<Costs> {
        history(pool, tries).costs(&ways(pool, &Ledger::default()), "fix", at)
    }

    #[test]
    fn timeout_history_tracks_appends_and_drops_removed_results() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join("queue"))?;
        let pool = accounts();
        let mut history = History::default();
        history.refresh(temp.path())?;
        assert!(history.limits(&pool, "repair-lint").is_empty());

        let at = now();
        let line = |n| {
            Line::Try(Try {
                job: format!("job-{n}"),
                family: "repair-check".into(),
                way: "fast".into(),
                at,
                ms: 180_000,
                passed: true,
                ended: None,
                micro_usd: None,
            })
        };
        add(temp.path(), &(0..4).map(line).collect::<Vec<_>>())?;
        history.refresh(temp.path())?;
        assert!(history.limits(&pool, "repair-lint").is_empty());
        add(temp.path(), &[line(4)])?;
        history.refresh(temp.path())?;
        assert_eq!(history.limits(&pool, "repair-lint")["fast"], 900_000);
        assert!(history.limits(&pool, "review").is_empty());

        lost(temp.path(), "job-4")?;
        history.refresh(temp.path())?;
        assert!(history.limits(&pool, "repair-lint").is_empty());
        add(temp.path(), &[line(5)])?;
        history.refresh(temp.path())?;
        assert_eq!(history.limits(&pool, "repair-lint")["fast"], 900_000);
        fs::remove_file(temp.path().join(FILE))?;
        history.refresh(temp.path())?;
        assert!(history.limits(&pool, "repair-lint").is_empty());
        Ok(())
    }

    #[test]
    fn results_outlive_the_pool_file_but_not_the_model() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join("queue"))?;
        let mut pool = accounts();
        let done = |ms: u64, passed: bool, model: Value| {
            let events = json!([
                event("dispatch", 1, json!({"step":1})),
                event("reply", 1, json!({"worker":"fast","model":model})),
                event("joined", 1, json!({"elapsed_ms":ms})),
                event("check", 1, json!({"passed":passed})),
            ]);
            run("fast", events)
        };
        let old = |ms: u64| done(ms, true, Value::Null);
        let mut history = History::default();
        let mut seen = |pool: &Pool| {
            history.refresh(temp.path()).unwrap();
            let way = &ways(pool, &Ledger::default())["fast"];
            let sum = history.recent(FAMILY, way, now());
            (sum.jobs, sum.passed, sum.ms)
        };
        assert_eq!(seen(&pool), (0, 0, 0), "nothing is kept yet");
        deciding_in(temp.path(), &pool, |engine| {
            keep(engine, "one", &old(1000))?;
            keep(engine, "two", &old(2000))?;
            // The same job once more, after a crash.
            keep(engine, "two", &old(3000))
        })?;
        assert_eq!(seen(&pool), (2, 2, 4000));
        // Its change was refused later. Nobody knows the other job.
        lost(temp.path(), "one")?;
        lost(temp.path(), "stranger")?;
        assert_eq!(seen(&pool), (2, 1, 4000));

        pool.groups.get_mut("fast").unwrap().slots = 7;
        assert_eq!(seen(&pool), (2, 1, 4000), "it is still the same agent");
        let fast = pool.resources.get_mut("fast").unwrap();
        fast.command.extend(["--model".into(), "newer".into()]);
        assert_eq!(seen(&pool), (0, 0, 0), "a new model has done nothing yet");
        deciding_in(temp.path(), &pool, |engine| {
            // It counts for what answered, whatever the pool asks for.
            keep(engine, "other", &done(5000, true, json!("another")))?;
            keep(engine, "three", &done(9000, true, json!("newer")))
        })?;
        assert_eq!(seen(&pool), (1, 1, 9000));

        // Neither what is damaged nor half a line counts, and only the end is new.
        let path = temp.path().join(FILE);
        let text = fs::read_to_string(&path)?;
        let line = text.lines().last().unwrap();
        let old = " ".repeat(text.len() - 1) + "\n";
        let absurd = line
            .replace("three", "four")
            .replace("9000", &u64::MAX.to_string());
        let next = line.replace("three", "five");
        fs::write(&path, format!("{old}{{\n{absurd}\n{next}"))?;
        assert_eq!(seen(&pool), (1, 1, 9000));
        fs::write(&path, format!("{old}{{\n{absurd}\n{next}\n"))?;
        assert_eq!(seen(&pool), (2, 2, 18_000));
        fs::write(&path, format!("{next}\n"))?;
        assert_eq!(seen(&pool), (1, 1, 9000), "another file starts again");
        Ok(())
    }

    #[test]
    fn an_agent_whose_model_nobody_knows_is_found_by_its_effort() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join("queue"))?;
        let mut pool = accounts();
        let fast = pool.resources.get_mut("fast").unwrap();
        fast.command.extend(["--effort".into(), "high".into()]);
        let mut said = json!({"worker":"fast"});
        name::note(&mut said, fast, &[], &Ledger::default());
        assert_eq!(
            (&said["model"], &said["effort"]),
            (&json!(null), &json!("high"))
        );
        let events = json!([
            event("dispatch", 1, json!({"step":1})),
            event("reply", 1, said),
            event("joined", 1, json!({"elapsed_ms":1000})),
            event("check", 1, json!({"passed":false})),
        ]);
        deciding_in(temp.path(), &pool, |engine| {
            keep(engine, "one", &run("fast", events))
        })?;
        let mut history = History::default();
        history.refresh(temp.path())?;
        let way = &ways(&pool, &Ledger::default())["fast"];
        assert_eq!(way, "fast high");
        assert_eq!(history.recent(FAMILY, way, now()).jobs, 1);
        Ok(())
    }

    #[test]
    fn a_job_keeps_what_all_calls_of_an_agent_cost() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join("queue"))?;
        let pool = accounts();
        let call = |worker: &str, used: Value| {
            let billing = json!({"fast":"subscription","api":"api"});
            let asked = json!({"step":1,"workers":[worker],"billing":billing});
            [
                event("dispatch", 1, asked),
                event("reply", 1, json!({"worker":worker,"used":used})),
                event("joined", 1, json!({"elapsed_ms":1000})),
            ]
        };
        // A dollar for a million tokens of input.
        let told = |input: u64| json!([{"model":"claude-haiku-4-5","input":input}]);
        let checked = |calls: Vec<[Value; 3]>| {
            let end = event("check", 1, json!({"passed":true}));
            json!(calls.concat().into_iter().chain([end]).collect::<Vec<_>>())
        };
        deciding_in(temp.path(), &pool, |engine| {
            let keep =
                |id: &str, action: &str, calls| keep(engine, id, &run(action, checked(calls)));
            keep(
                "two",
                "fast",
                vec![call("fast", told(300_000)), call("fast", told(200_000))],
            )?;
            // Somebody else's call is not on its bill.
            keep(
                "other",
                "fast",
                vec![call("fast", told(7)), call("api", told(1000))],
            )?;
            // With a call that has no price, nobody knows the sum.
            keep(
                "half",
                "fast",
                vec![call("fast", told(7)), call("fast", json!([]))],
            )?;
            keep("none", "fast", vec![])
        })?;
        let mut history = History::default();
        history.refresh(temp.path())?;
        let (jobs, since) = history.of(&["fast"], now());
        let cost: Vec<_> = jobs.iter().map(|job| (&*job.job, job.micro_usd)).collect();
        assert_eq!(
            cost,
            [("two", Some(500_000)), ("other", Some(7)), ("half", None)]
        );
        assert_eq!(since, now() - WEEKS);
        Ok(())
    }

    #[test]
    fn a_job_keeps_when_its_agent_was_done_and_not_only_its_check() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join("queue"))?;
        let joined = |at: u64| event("joined", at, json!({"elapsed_ms":4000}));
        let dispatch = |at: u64, step: u8| event("dispatch", at, json!({"step":step}));
        let check = |at: u64, passed: bool| event("check", at, json!({"passed":passed}));
        let once = json!([dispatch(6, 1), joined(10), check(30, true)]);
        let twice = [
            [dispatch(6, 1), joined(10), check(30, false)],
            [dispatch(31, 2), joined(35), check(55, true)],
        ];
        deciding_in(temp.path(), &accounts(), |engine| {
            keep(engine, "once", &run("fast", once))?;
            keep(engine, "twice", &run("fast", json!(twice.concat())))
        })?;
        let text = fs::read_to_string(temp.path().join(FILE))?;
        let lines = text.lines().map(serde_json::from_str::<Value>);
        let ended: Vec<_> = lines.map(|line| line.unwrap()["ended"].as_u64()).collect();
        assert_eq!(ended, [Some(10), Some(35)]);
        Ok(())
    }

    #[test]
    fn the_jobs_of_an_account_are_whole_since_the_time_it_says() {
        let job = |way: &str, n: usize, at: u64| {
            Line::Try(Try {
                job: format!("{way}-{n}"),
                family: FAMILY.into(),
                way: way.into(),
                at,
                ms: 1,
                passed: true,
                ended: None,
                micro_usd: None,
            })
        };
        let mut history = History::default();
        for n in 0..=LATEST {
            history.take(job("a new-1 high", n, WEEKS + n as u64));
        }
        history.take(job("b", 0, WEEKS + 9));
        history.take(job("a, b", 0, WEEKS + 9));
        history.take(job("a, c", 0, WEEKS + 9));
        let of = |ids: &[&str], at| {
            let (jobs, since) = history.of(ids, at);
            (jobs.len(), since)
        };
        assert_eq!(of(&["b"], WEEKS + 8), (1, 8));
        assert_eq!(
            of(&["b"], 2 * WEEKS + 9),
            (0, WEEKS + 9),
            "that was long ago"
        );
        // The oldest one that is kept can have had others in its second.
        assert_eq!(of(&["a", "b"], WEEKS), (LATEST - 1 + 2, WEEKS + 1));
        assert_eq!(of(&[], WEEKS), (0, 0));
    }

    /// Three plans and a paid API with two slots each. A paid reader can also
    /// help the writer of a plan.
    fn accounts() -> Pool {
        let command = json!([PYTHON, "-c", ""]);
        let (mut groups, mut resources) = (json!({}), json!({}));
        let mut actions = json!({"helped":{"readers":["api"],"writer":"fast"}});
        for (id, billing) in [
            ("api", "api"),
            ("fast", "subscription"),
            ("slow", "subscription"),
            ("slowest", "subscription"),
        ] {
            groups[id] = json!({"slots":2,"billing":billing,"limit":100});
            resources[id] = json!({"group":id,"units":1,"context_bytes":8192,"command":command});
            actions[id] = json!({"writer":id});
        }
        serde_json::from_value(json!({"version":1,"default":"slow","groups":groups,
            "resources":resources,"actions":actions}))
        .unwrap()
    }

    fn deciding(pool: &Pool, test: impl FnOnce(&Engine) -> Result<()>) -> Result<()> {
        deciding_in(tempfile::tempdir()?.path(), pool, test)
    }

    fn deciding_in(
        state: &Path,
        pool: &Pool,
        test: impl FnOnce(&Engine) -> Result<()>,
    ) -> Result<()> {
        let permissions = Permissions {
            allow: vec!["subscription".into(), "api".into()],
            ..Default::default()
        };
        test(&Engine {
            pool,
            state,
            permissions: &permissions,
            mission: &fixtures()?.1,
            files: Map::from([("code".into(), "x".into())]),
            verifier: Map::new(),
            plans: Default::default(),
        })
    }

    const AT: u64 = 10_000;

    /// Fast delivers in 10 seconds and the slow ones in 100 and 500. With the
    /// API it takes 1.
    fn known() -> Vec<(&'static str, u64, u64, bool)> {
        [
            ("fast", 10),
            ("slow", 100),
            ("slowest", 500),
            ("api", 1),
            ("helped", 1),
        ]
        .map(|(id, seconds)| (id, AT, seconds * 1000, true))
        .repeat(4)
    }

    #[test]
    fn an_action_costs_the_time_its_recent_jobs_took() {
        let pool = accounts();
        let at = WEEKS + 1000;
        // Slow never did well, and what fast did two weeks ago is old.
        let mut tries = vec![("fast", 1, 900_000, false)];
        tries.extend((0..ENOUGH).map(|n| ("slow", 5000 + n, 60_000, false)));
        tries.extend((0..3).map(|n| ("fast", 6000 + n, 10_000, true)));
        let costs = costing(&pool, &tries, at).unwrap();
        // The average is 330 seconds of work over three results.
        assert_eq!(costs.ms["fast"], (110_000 + 30_000) / 4);
        // A failed try costs one more average result than the time it took.
        assert_eq!(costs.ms["slow"], 6 * 110_000 + 300_000);
        assert_eq!(
            costs.ms["api"], costs.ms["fast"],
            "an untried agent gets a chance"
        );
        assert_eq!(costs.told("fast"), ("3 of 3".into(), "10 s".into()));
        assert_eq!(costs.told("slow"), ("0 of 5".into(), "60 s".into()));
        assert_eq!(
            costs.evidence["actions"],
            json!({"fast":{"jobs":3,"succeeded":3,"ms":30_000},
                "slow":{"jobs":5,"succeeded":0,"ms":300_000}})
        );
        // Fewer failures can be bad luck.
        tries.remove(1);
        let costs = costing(&pool, &tries, at).unwrap();
        assert_eq!(costs.ms["slow"], costs.ms["fast"]);

        // Until somebody does one well, whoever failed least goes first, however quick.
        assert!(!costs.unproven());
        let tries = [("slow", at, 0, false), ("fast", at, 0, false)];
        let costs = costing(&pool, &[tries[0], tries[1], tries[0]], at).unwrap();
        assert!(costs.unproven() && costs.ms["api"] == 0);
        assert!(0 < costs.ms["fast"] && costs.ms["fast"] < costs.ms["slow"]);

        // Only the latest jobs count.
        let many: Vec<_> = (0..LATEST as u64 + 5)
            .map(|n| ("fast", at + n, if n < 5 { 1_000_000 } else { 1000 }, true))
            .collect();
        let many = history(&pool, &many);
        assert_eq!(many.usual("fix", "fast", at), Some(1000));
        assert_eq!(many.usual("fix", "fast", at + 2 * WEEKS), None);
        let ways = ways(&pool, &Ledger::default());
        assert!(many.costs(&ways, "other", at).is_none());
    }

    #[test]
    fn whoever_got_worse_goes_last_after_a_dozen_jobs_and_comes_back_after_a_few_good_ones() {
        let pool = accounts();
        // Both did 150 such jobs well, in as much time.
        let old = |id| (0..150).map(move |_| (id, AT, 60_000, true));
        let mut tries: Vec<_> = old("fast").chain(old("slow")).collect();
        let goes_last = |tries: &[_]| {
            let costs = costing(&pool, tries, AT).unwrap();
            costs.ms["fast"] > costs.ms["slow"] * SLOW
        };
        // Then an update makes one of them fail at four of five jobs.
        let mut jobs = 0;
        while !goes_last(&tries) {
            tries.push(("fast", AT, 60_000, jobs % 5 == 4));
            jobs += 1;
        }
        assert_eq!(jobs, 16, "of which 13 failed");
        // One bad day does not do that: four failures among many good ones.
        let mut day: Vec<_> = old("fast").chain(old("slow")).collect();
        day.extend([("fast", AT, 60_000, false); 4]);
        assert!(!goes_last(&day));

        // It goes on like that for a while, and the next update repairs it.
        tries.extend((0..30).map(|n| ("fast", AT, 60_000, n % 5 == 4)));
        tries.extend([("fast", AT, 60_000, false); 2]);
        assert!(goes_last(&tries));
        let mut jobs = 0;
        while goes_last(&tries) {
            tries.push(("fast", AT, 60_000, true));
            jobs += 1;
        }
        assert_eq!(jobs, ENOUGH);
        // One more failure is bad luck again, and three say that nothing was repaired.
        tries.push(("fast", AT, 60_000, false));
        assert!(!goes_last(&tries));
        tries.extend([("fast", AT, 60_000, false); 2]);
        assert!(goes_last(&tries));
    }

    #[test]
    fn one_job_in_twenty_shows_whether_whoever_failed_got_better() -> Result<()> {
        let pool = accounts();
        let jobs: Vec<_> = (0..4000).map(|n| format!("job-{n}")).collect();
        let again = |rows: &[_], busy: &[&str]| {
            let busy = busy.iter().map(|id| ((*id).to_owned(), String::new()));
            let (busy, ledger) = (busy.collect(), Ledger::default());
            let mut found = vec![];
            deciding(&pool, |engine| {
                let history = results(rows);
                let new = |job| history.untried(engine, &[], &busy, &ledger, job, AT);
                found = jobs.iter().filter_map(|job| new(job)).collect();
                Ok(())
            })
            .unwrap();
            found
        };
        let (good, bad) = (("fast", 30, 30, 60), ("slow", 30, 6, 60));
        let found = again(&[good, bad], &[]);
        assert!((150..250).contains(&found.len()), "{}", found.len());
        assert!(found.iter().all(|(id, ..)| id == "slow"));
        let why = &found[0].2;
        let said = " gets another try, like one such job in 20. So far 6 of 30 went well.";
        assert!(why.ends_with(said), "{why}");
        assert!(again(&[good, bad], &["slow"]).is_empty(), "it has no room");
        // One that is only slow would not get quicker, and a good one needs no more tries.
        assert!(again(&[good, ("slow", 30, 30, 600)], &[]).is_empty());
        assert!(again(&[good, ("slow", 30, 20, 60)], &[]).is_empty());
        Ok(())
    }

    /// Codex without a model in the pool, and Claude Code with a family.
    fn tools() -> (Pool, Ledger) {
        let mut pool = accounts();
        let mut command = |id: &str, command: &str| {
            let words = command.split(' ').map(str::to_owned).collect();
            pool.resources.get_mut(id).unwrap().command = words;
        };
        command("fast", "worker.py codex");
        command("slow", "worker.py claude --model opus");
        let sol = json!({"model":"gpt-6.2-sol","effort":"low","efforts":["low","high"]});
        let listed = json!({
            "codex":{"at":1,"models":{"gpt-6.2-sol":sol,"default":sol,
                "gpt-6.3-astra":{"model":"gpt-6.3-astra","effort":"high","efforts":["high"]}}},
            "claude":{"at":1,"models":{"opus":{"model":"claude-opus-5-6"}}},
        });
        let ledger = Ledger {
            listed: serde_json::from_value(listed).unwrap(),
            ..Default::default()
        };
        (pool, ledger)
    }

    /// So many jobs of each way, how many of them went well, and the seconds of each.
    fn results(rows: &[(&str, u64, u64, u64)]) -> History {
        let rows = rows.iter().map(|r| (r.0, r.1, r.2, r.3, 0));
        priced(&rows.collect::<Vec<_>>())
    }

    /// The same with what each job cost, or 0 where nobody knows.
    fn priced(rows: &[(&str, u64, u64, u64, u64)]) -> History {
        let mut history = History::default();
        for (way, jobs, good, seconds, price) in rows {
            for n in 0..*jobs {
                history.take(Line::Try(Try {
                    job: format!("{way}-{n}"),
                    family: FAMILY.into(),
                    way: (*way).into(),
                    at: AT,
                    ms: seconds * 1000,
                    passed: n < *good,
                    ended: None,
                    micro_usd: Some(*price).filter(|n| *n > 0),
                }));
            }
        }
        history
    }

    #[test]
    fn a_worker_goes_on_with_what_it_did_best() {
        let (pool, ledger) = tools();
        let open = pick::open(&pool, &ledger, AT);
        let (sol, astra) = ("fast gpt-6.2-sol low", "fast gpt-6.3-astra high");
        let gone = "fast gpt-6.1 low";
        for (rows, works, why) in [
            (&[][..], sol, None),
            (&[(sol, 9, 9, 30), (astra, 4, 4, 10)], sol, None),
            (&[(sol, 9, 9, 10), (astra, 5, 5, 30)], sol, None),
            (
                &[(sol, 9, 8, 30), (astra, 5, 5, 10)],
                astra,
                Some(
                    " It took over from GPT-6.2-Sol low: 5 of 5 such jobs succeeded at about \
                     10 s each, before that 8 of 9 at about 30 s.",
                ),
            ),
            // The tool has another model by itself since today.
            (
                &[(sol, 2, 2, 10), (astra, 5, 4, 10)],
                astra,
                Some(
                    " GPT-6.2-Sol low is new here and gets one such job in 20 until more is known.",
                ),
            ),
            // Its last one is gone, and the other one was no good.
            (&[(gone, 9, 9, 10), (astra, 5, 1, 10)], sol, None),
            // Once the new one is known, only what is there counts.
            (
                &[(gone, 9, 9, 10), (sol, 5, 5, 30), (astra, 5, 5, 20)],
                astra,
                Some(
                    " It took over from GPT-6.2-Sol low: 5 of 5 such jobs succeeded at about \
                     20 s each, before that 5 of 5 at about 30 s.",
                ),
            ),
        ] {
            let history = results(rows);
            let picked = history.picked(&pool, &open, &ledger, FAMILY, (AT, true));
            assert_eq!(ways(&picked, &ledger)["fast"], works, "{rows:?}");
            assert_eq!(
                ways(&picked, &ledger)["slow"],
                "slow claude-opus-5-6 medium"
            );
            let told = history.took_over((&pool, &picked), "fast", &ledger, FAMILY, AT);
            assert_eq!(told.as_deref(), why, "{rows:?}");
        }
    }

    #[test]
    fn a_plan_that_runs_out_early_does_with_a_cheaper_way_that_passes_as_often() {
        let (pool, mut ledger) = tools();
        let group = pool.resources["fast"].group.clone();
        let open = pick::open(&pool, &ledger, AT);
        let (low, high) = ("fast gpt-6.2-sol low", "fast gpt-6.2-sol high");
        let astra = "fast gpt-6.3-astra high";
        // So many jobs, how many of them went well, and the price of each.
        let known = |rows: &[(&str, u64, u64, u64)]| {
            let quick = |way: &str| if way == astra { 10 } else { 30 };
            let rows: Vec<_> = rows
                .iter()
                .map(|r| (r.0, r.1, r.2, quick(r.0), r.3))
                .collect();
            priced(&rows)
        };
        let works = |history: &History, ledger: &Ledger, ordinary| {
            let picked = history.picked(&pool, &open, ledger, FAMILY, (AT, ordinary));
            let told = history.took_over((&pool, &picked), "fast", ledger, FAMILY, AT);
            (ways(&picked, ledger)["fast"].clone(), told)
        };
        // The quickest is the dearest too.
        let rows = [(low, 6, 6, 300), (high, 6, 6, 100), (astra, 6, 6, 900)];
        let history = known(&rows);
        let plenty = ledger.clone();
        ledger.early.insert(group);
        assert_eq!(
            works(&history, &plenty, true).0,
            astra,
            "it would lose something"
        );
        assert_eq!(
            works(&history, &ledger, false).0,
            astra,
            "a judge, or what came back"
        );
        let (way, why) = works(&history, &ledger, true);
        assert_eq!(way, high);
        assert_eq!(
            why.as_deref(),
            Some(
                " Its plan runs out early, so it steps in for GPT-6.2-Sol low: 6 of 6 such \
                 jobs succeeded, at 33% of the price."
            )
        );
        // Neither what fails more often nor what is hardly known takes the place.
        let fails = known(&[(low, 6, 6, 300), (high, 6, 5, 100), (astra, 6, 6, 900)]);
        assert_eq!(works(&fails, &ledger, true).0, low);
        let new = known(&[(low, 6, 6, 300), (high, 4, 4, 100), (astra, 6, 6, 900)]);
        assert_eq!(works(&new, &ledger, true).0, low);
        // Nobody knows what the best one costs.
        assert_eq!(
            works(
                &results(&[(astra, 6, 6, 10), (low, 6, 6, 30)]),
                &ledger,
                true
            )
            .0,
            astra
        );
    }

    #[test]
    fn a_person_sees_what_each_agent_uses_tries_and_left() {
        let (pool, ledger) = tools();
        let rows = results(&[
            ("fast gpt-6.2-sol low", 9, 8, 30),
            ("fast gpt-6.3-astra high", 3, 2, 40),
            ("fast gpt-6.1 low", 9, 9, 10),
            ("fast gpt-6.2-sol low, slow claude-opus-5-6", 4, 4, 10),
            ("gone gpt-6.2-sol", 4, 4, 10),
        ])
        .work(&pool, &ledger, AT);
        let row = |model: &str, state: &str, (jobs, succeeded, usual_ms): (u64, u64, u64)| {
            json!({"kind":FAMILY, "worker":"fast", "model":model, "state":state,
                "jobs":jobs, "succeeded":succeeded, "usual_ms":usual_ms})
        };
        assert_eq!(
            rows,
            [
                row("GPT-6.1 low", "left", (9, 9, 10_000)),
                row("GPT-6.2-Sol low", "used", (9, 8, 30_000)),
                row("GPT-6.3-Astra high", "tried", (3, 2, 40_000)),
            ]
        );
        let offered = pick::offered(&pool, &ledger);
        let models: Vec<_> = offered
            .iter()
            .filter(|row| row["account"] == json!(pool.resources["fast"].group))
            .map(|row| (&row["model"], &row["efforts"]))
            .collect();
        assert_eq!(
            models,
            [
                (&json!("GPT-6.2-Sol"), &json!(["low", "high"])),
                (&json!("GPT-6.3-Astra"), &json!(["high"])),
            ]
        );
    }

    #[test]
    fn a_made_up_history_shows_who_passed_which_kind_by_week() {
        const WEEK: u64 = 7 * 86_400;
        let job = |family: &str, way: &str, n: usize, at: u64, passed: bool| {
            Line::Try(Try {
                job: format!("{family}-{way}-{n}"),
                family: family.into(),
                way: way.into(),
                at,
                ms: 1,
                passed,
                ended: None,
                micro_usd: None,
            })
        };
        let mut history = History::default();
        // Two models of one worker count as that worker. A later week is separate.
        history.take(job("fix", "fast gpt-6.2-sol low", 0, 10 * WEEK + 100, true));
        history.take(job(
            "fix",
            "fast gpt-6.3-astra high",
            1,
            10 * WEEK + 200,
            false,
        ));
        history.take(job("fix", "slow", 0, 10 * WEEK + 300, true));
        history.take(job("review", "fast", 0, 10 * WEEK + 400, false));
        // A week with no jobs is left out. The next week has its own counts.
        history.take(job("fix", "fast", 2, 12 * WEEK + 50, true));
        history.take(job("fix", "fast", 3, 12 * WEEK + 60, true));
        // Two that did a job together say nothing about one of them.
        history.take(job("fix", "fast, slow", 0, 12 * WEEK + 70, true));
        let row = |week: u64, worker: &str, kind: &str, tried: u64, passed: u64| json!({"week": week, "worker": worker, "kind": kind, "tried": tried, "passed": passed});
        assert_eq!(
            history.weeks(),
            [
                row(10 * WEEK, "fast", "fix", 2, 1),
                row(10 * WEEK, "fast", "review", 1, 0),
                row(10 * WEEK, "slow", "fix", 1, 1),
                row(12 * WEEK, "fast", "fix", 2, 2),
            ]
        );
        assert!(History::default().weeks().is_empty());
        // Reading the weeks changes no later choice.
        let (pool, ledger) = tools();
        let open = pick::open(&pool, &ledger, AT);
        let before = history.picked(&pool, &open, &ledger, FAMILY, (AT, true));
        let _ = history.weeks();
        let after = history.picked(&pool, &open, &ledger, FAMILY, (AT, true));
        assert_eq!(ways(&before, &ledger), ways(&after, &ledger));
    }

    #[test]
    fn a_week_that_is_over_keeps_its_numbers() -> Result<()> {
        const WEEK: u64 = 7 * 86_400;
        let line = |job: String, at: u64, passed: bool| {
            let way = "fast gpt-6.2-sol low";
            json!({"job":job, "family":"fix", "way":way, "at":at, "ms":1, "passed":passed})
        };
        let told = |lines: &[Value]| -> Result<_> {
            let temp = tempfile::tempdir()?;
            fs::create_dir(temp.path().join("queue"))?;
            let lines: Vec<_> = lines.iter().map(|line| format!("{line}\n")).collect();
            fs::write(temp.path().join(FILE), lines.concat())?;
            let mut history = History::default();
            history.refresh(temp.path())?;
            let weeks = history.weeks();
            let sums = weeks.iter().map(|row| {
                let n = |key| row[key].as_u64().unwrap();
                (n("week") / WEEK, n("tried"), n("passed"))
            });
            Ok(sums.collect::<Vec<_>>())
        };
        // More than an agent is judged by, in each of three weeks.
        let mut lines = vec![];
        for (week, jobs) in [(10, 180), (11, 250), (12, 220)] {
            let job = |n| line(format!("{week}-{n}"), week * WEEK + n, n > 0);
            lines.extend((0..jobs).map(job));
        }
        assert_eq!(
            told(&lines)?,
            [(10, 180, 179), (11, 250, 249), (12, 220, 219)]
        );
        // A crash had one counted twice, and a change was taken back.
        lines.push(line("12-219".into(), 12 * WEEK + 300, true));
        lines.push(json!({"lost":"12-218"}));
        assert_eq!(
            told(&lines)?,
            [(10, 180, 179), (11, 250, 249), (12, 220, 218)]
        );
        // The same for jobs that the same agent did long before its latest ones.
        lines.push(line("11-7".into(), 11 * WEEK + 300, true));
        lines.push(json!({"lost":"11-8"}));
        assert_eq!(
            told(&lines)?,
            [(10, 180, 179), (11, 250, 248), (12, 220, 218)]
        );
        // The beginning of a long file is not read, so nobody knows all of that week.
        let long = |n: u64| {
            let job = format!("{n}{}", "x".repeat(MOST as usize / 40));
            line(job, (10 + n / 25) * WEEK, true)
        };
        assert_eq!(
            told(&(0..50).map(long).collect::<Vec<_>>())?,
            [(11, 25, 25)]
        );
        Ok(())
    }

    #[test]
    fn one_job_in_twenty_tries_something_new() -> Result<()> {
        let jobs = || (0..4000).map(|n| format!("job-{n}"));
        let some = jobs().filter(|job| drawn(job)).count();
        assert!((150..250).contains(&some), "{some}");
        let job = &jobs().find(|job| drawn(job)).unwrap();
        let other = &jobs().find(|job| !drawn(job)).unwrap();
        let (mut pool, ledger) = tools();
        let (sol, high) = ("fast gpt-6.2-sol low", "fast gpt-6.2-sol high");
        let astra = "fast gpt-6.3-astra high";
        let none = Map::new();
        let tries = |pool: &Pool, rows: &[_], busy: &Map<String>, job: &str| {
            let (open, mut found) = (pick::open(pool, &ledger, AT), None);
            deciding(pool, |engine| {
                let new = results(rows).untried(engine, &open, busy, &ledger, job, AT);
                found = new.map(|(id, pool, why)| (ways(&pool, &ledger)[&id].clone(), why));
                Ok(())
            })
            .unwrap();
            found
        };
        let known = (sol, 9, 9, 30);
        assert_eq!(
            tries(&pool, &[], &none, job),
            None,
            "nothing to compare with"
        );
        assert_eq!(tries(&pool, &[known], &none, other), None);
        // One is finished before the next begins.
        for (rows, way, why) in [
            (
                [known, (astra, 4, 3, 90)],
                astra,
                "GPT-6.3-Astra high gets a try, like one such job in 20. So far 3 of 4 went well.",
            ),
            (
                [known, (astra, 19, 19, 40)],
                astra,
                "GPT-6.3-Astra high gets a try, like one such job in 20. So far 19 of 19 went well.",
            ),
            (
                [known, (astra, 20, 20, 40)],
                high,
                "GPT-6.2-Sol high gets a try, like one such job in 20. This is its first.",
            ),
            // More than twice as slow as the best is enough to know.
            (
                [known, (astra, 5, 5, 90)],
                high,
                "GPT-6.2-Sol high gets a try, like one such job in 20. This is its first.",
            ),
        ] {
            let found = tries(&pool, &rows, &none, job);
            assert_eq!(found, Some((way.into(), why.into())), "{rows:?}");
        }
        // Between two that nobody tried, the job decides.
        let first = |job: String| Some(tries(&pool, &[known], &none, &job)?.0);
        let first: std::collections::BTreeSet<_> = jobs().take(400).filter_map(first).collect();
        assert_eq!(first, [high.to_owned(), astra.to_owned()].into());

        let busy = Map::from([("fast".into(), "no free slots".into())]);
        assert_eq!(tries(&pool, &[known], &busy, job), None);
        pool.groups.get_mut("fast").unwrap().billing = "api".into();
        assert_eq!(tries(&pool, &[known], &none, job), None, "that costs extra");
        pool.groups.get_mut("fast").unwrap().billing = "local".into();
        assert_eq!(tries(&pool, &[known], &none, job), None, "a plan goes on");
        Ok(())
    }

    #[test]
    fn a_new_model_is_left_or_taken_after_its_tries_whatever_the_tool_says() -> Result<()> {
        let mut pool = accounts();
        pool.resources.get_mut("fast").unwrap().command =
            ["worker.py", "grok"].map(str::to_owned).to_vec();
        // This list names no efforts, so a call asks for the model alone.
        let model = |id: &str| json!({"model":id});
        let listed = json!({"grok":{"at":1,"models":{"grok-4.7":model("grok-4.7"),
            "grok-4.6":model("grok-4.6"),"default":model("grok-4.7")}}});
        let ledger = Ledger {
            listed: serde_json::from_value(listed)?,
            ..Default::default()
        };
        let own = |effort: &str| json!([{"from":"settings","effort":effort}]);
        let other = json!([{"from":"tool","model":"grok-4.7"}]);
        for said in [json!([]), own("high"), own("low"), other] {
            let said: Vec<name::Said> = serde_json::from_value(said)?;
            for passed in [false, true] {
                let temp = tempfile::tempdir()?;
                fs::create_dir(temp.path().join("queue"))?;
                let mut history = results(&[("fast grok-4.7 high", 9, 9, 30)]);
                let open = pick::open(&pool, &ledger, AT);
                let mut tries = 0;
                deciding_in(temp.path(), &pool, |engine| {
                    for job in (0..2000)
                        .map(|n| format!("job-{n}"))
                        .filter(|job| drawn(job))
                    {
                        let new = history.untried(engine, &open, &Map::new(), &ledger, &job, AT);
                        let Some((action, tried, _)) = new else {
                            continue;
                        };
                        let mut sent = json!({"step":1,"workers":[&action]});
                        crate::models::annotate(&tried, [&action].into_iter(), &mut sent);
                        let mut reply = json!({"worker":&action});
                        name::note(&mut reply, &tried.resources[&action], &said, &ledger);
                        let events = json!([
                            event("dispatch", 1, sent),
                            event("reply", 1, reply),
                            event("joined", 1, json!({"elapsed_ms":10_000})),
                            event("check", 1, json!({"passed":passed})),
                        ]);
                        keep(engine, &job, &run(&action, events))?;
                        tries += 1;
                        history.refresh(temp.path())?;
                    }
                    Ok(())
                })?;
                assert_eq!(tries, if passed { TRIED } else { ENOUGH }, "{said:?}");
                let picked = history.picked(&pool, &open, &ledger, FAMILY, (AT, true));
                let model = if passed { "grok-4.6" } else { "grok-4.7" };
                let way = &ways(&picked, &ledger)["fast"];
                assert_eq!(way, &format!("fast {model} high"), "{said:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_job_leaves_a_slow_agent_but_never_for_a_paid_api() -> Result<()> {
        let mut pool = accounts();
        let costs = costing(&pool, &known(), AT).unwrap();
        let mut tries = known();
        tries.retain(|(id, ..)| *id != "fast");
        let untried = costing(&pool, &tries, AT).unwrap();
        let slow = ("slow", "100 s");
        let slowest = ("slowest", "8 min");
        for (usual, billing, other) in [
            ("slow", "subscription", slow),
            // It may also leave a paid API, but not for another one.
            ("slow", "api", slow),
            ("fast", "subscription", slowest),
        ] {
            pool.default = usual.into();
            pool.groups.get_mut("slow").unwrap().billing = billing.into();
            let (other, time) = other;
            let sooner = format!(
                "fast goes first: 4 of 4 such jobs succeeded at about 10 s each, \
                 {other} 4 of 4 at about {time}."
            );
            let first = format!(
                "fast gets a try first: with {other}, 4 of 4 such jobs succeeded at about \
                 {time} each."
            );
            deciding(&pool, |engine| {
                let ledger = Ledger::default();
                for (costs, why) in [(&costs, &sooner), (&untried, &first)] {
                    let mut choice =
                        engine.choose_on(None, None, false, &ledger, &mut Map::new(), AT)?;
                    assert_eq!(choice.why, format!("{usual} is the usual first choice."));
                    engine.rank_queue_choice(&mut choice, costs, false, &ledger, AT)?;
                    assert_eq!(choice.action, "fast");
                    assert_eq!(choice.why, *why);
                    assert_eq!(choice.learning.unwrap()["default_action"], usual);
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn a_job_waits_for_a_busy_agent_only_while_that_is_quicker() -> Result<()> {
        let pool = accounts();
        let costs = costing(&pool, &known(), AT).unwrap();
        deciding(&pool, |engine| {
            let mut ledger = Ledger::default();
            // This consumer has a call that runs for `past` of its usual 10
            // seconds, and so many milliseconds of work wait for fast already.
            let wait = |costs: &Costs, ledger: &Ledger, past: Option<u64>, ahead| {
                let choice = engine.choose_on(None, None, false, ledger, &mut Map::new(), AT)?;
                assert_eq!(choice.action, "slow");
                let running = past.map(|past| Running {
                    groups: vec!["api".into(), "fast".into()],
                    past,
                    usual: Some(10_000),
                });
                let desk = Desk {
                    running: running.into_iter().collect(),
                    waiting: Map::from([("fast".into(), ahead)]),
                };
                engine.worth_waiting(&choice, costs, ledger, AT, &desk)
            };
            let hold = |ledger: &mut Ledger, run: &str| {
                let call = Reservation {
                    groups: vec!["api".into(), "fast".into()],
                    step: 1,
                    role: "writer".into(),
                    total_units: 1,
                    until: None,
                    first: false,
                };
                ledger.pending.insert(run.into(), call);
            };
            hold(&mut ledger, "q-one");
            let free = wait(&costs, &ledger, Some(5000), 0)?;
            assert!(free.is_none(), "fast can still take another job");
            hold(&mut ledger, "q-two");
            let found = wait(&costs, &ledger, Some(5000), 0)?.unwrap();
            assert_eq!(
                (&*found.group, found.work),
                ("fast", costs.ms["fast"]),
                "never for the paid API, however quick"
            );
            assert_eq!(
                found.why,
                "Waits for fast, which is busy but should deliver in about 37 s, sooner than \
                 slow, which has room: 4 of 4 such jobs succeeded at about 100 s each."
            );
            // It decides again once that call took so long that slow would win.
            let spare = costs.ms["slow"] - costs.ms["fast"];
            assert_eq!(found.until, AT + (spare - 5000).div_ceil(1000));
            for (past, ahead, waits) in [
                (Some(spare - 1), 0, true),
                // Such a call may hang.
                (Some(spare), 0, false),
                (Some(spare * 9), 0, false),
                // Nobody knows when a stranger's call ends.
                (None, 0, false),
                // Both slots work off what waits for them.
                (Some(5000), spare, true),
                (Some(5000), spare * 2, false),
            ] {
                let found = wait(&costs, &ledger, past, ahead)?;
                assert_eq!(found.is_some(), waits, "{past:?} {ahead}");
            }
            let mut tries = known();
            tries.retain(|(id, ..)| *id != "fast");
            let untried = costing(&pool, &tries, AT).unwrap();
            let found = wait(&untried, &ledger, Some(5000), 0)?;
            assert!(found.is_none(), "it delivered nothing lately");
            ledger.spent.insert("fast".into(), 100);
            let found = wait(&costs, &ledger, Some(5000), 0)?;
            assert!(found.is_none(), "its allowance is used up");
            Ok(())
        })
    }

    #[test]
    fn ambiguous_or_incomplete_checks_prove_nothing() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let state = temp.path();
        let (mut pool, mission) = fixtures()?;
        pool.default = GOOD.into();
        let permissions = Permissions {
            all_in: true,
            ..Default::default()
        };
        let engine = Engine {
            pool: &pool,
            state,
            permissions: &permissions,
            mission: &mission,
            files: Map::from([("code".into(), "PRIVATE_ONE".into())]),
            verifier: Map::new(),
            plans: Default::default(),
        };
        let choice = engine.choose(None, None, false)?;
        let rec = engine.execute_bound("proof", Some(choice), Some(&digest(b"queue")))?;
        assert_eq!(rec.status, "verified");
        assert_eq!(proof(&pool, &engine, &rec), Some(1));
        for mutation in [
            "passed",
            "wrong_sha",
            "handoff",
            "unjoined",
            "edited",
            "extra_charge",
            "paused",
        ] {
            let mut bad: Record = serde_json::from_value(json!(rec))?;
            match mutation {
                "passed" => bad.events[1]["detail"]["passed"] = json!(true),
                "wrong_sha" => {
                    bad.events.last_mut().unwrap()["detail"]["snapshot_sha256"] = json!("other")
                }
                "handoff" => bad.events[2]["event"] = json!("handoff"),
                "unjoined" => bad.events[4]["event"] = json!("unknown"),
                "edited" => bad.replies.values_mut().next().unwrap().brief.clear(),
                "extra_charge" => bad.units += 1,
                "paused" => bad.status = "paused".into(),
                _ => unreachable!(),
            }
            assert_eq!(proof(&pool, &engine, &bad), None, "{mutation}");
        }
        Ok(())
    }
}
